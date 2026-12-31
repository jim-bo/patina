//! Cell outlines drawn by the GPU from buffers kept between frames.
//!
//! Building every outline's quads each frame cost tens of milliseconds at
//! cell-level zooms (up to [`crate::analysis`]'s 10,000 cells in view), and
//! egui then sent all of them to the GPU again. Here the slide is cut into
//! fixed squares ([`CHUNK`] slide pixels a side); a square's outlines are
//! built once, in slide coordinates, into GPU buffers, and a frame only
//! sets the view (centre and zoom) for the shader. Squares come into view
//! a few per frame ([`BUILD_BUDGET`]), nearest the centre first, so moving
//! never waits on them: a square shows when it is ready.
//!
//! Each line segment is one instance, widened to a quad on the GPU (one
//! point wide whatever the zoom); fills are fans from the centroid.

use std::collections::HashMap;
use std::sync::Mutex;

use egui_wgpu::wgpu;
use egui_wgpu::wgpu::util::DeviceExt;
use patina_api::{Detections, PathClass};
use patina_core::{Rect, Viewport};

use crate::analysis::{ClassColors, DetectionFilter, bent_fill, cell_look, detection_sources};

/// Side of a square of the slide whose outlines are built together.
const CHUNK: f32 = 1024.0;
/// Line segments built per frame, at most (whole squares; at least one).
const BUILD_BUDGET: usize = 120_000;
/// GPU memory kept for squares out of view.
const MAX_BYTES: u64 = 96 << 20;
/// Detection sets kept (compare panes each show their own).
const MAX_SETS: usize = 3;

const SHADER: &str = r#"
struct View {
    center: vec2<f32>,
    zoom: f32,
    opacity: f32,
    screen_center: vec2<f32>,
    origin: vec2<f32>,
    size: vec2<f32>,
    srgb: f32,
    half_width: f32,
};
@group(0) @binding(0) var<uniform> view: View;

struct Out {
    @builtin(position) pos: vec4<f32>,
    @location(0) col: vec4<f32>,
};

fn to_screen(p: vec2<f32>) -> vec2<f32> {
    return view.screen_center + (p - view.center) * view.zoom;
}

fn to_ndc(q: vec2<f32>) -> vec4<f32> {
    let n = (q - view.origin) / view.size * 2.0 - vec2<f32>(1.0, 1.0);
    return vec4<f32>(n.x, -n.y, 0.0, 1.0);
}

fn to_linear(c: vec3<f32>) -> vec3<f32> {
    let lo = c / 12.92;
    let hi = pow((c + 0.055) / 1.055, vec3<f32>(2.4));
    return select(hi, lo, c <= vec3<f32>(0.04045));
}

// Premultiplied, as egui blends.
fn colour(c: vec4<f32>) -> vec4<f32> {
    var rgb = c.rgb;
    if (view.srgb > 0.5) {
        rgb = to_linear(rgb);
    }
    let a = c.a * view.opacity;
    return vec4<f32>(rgb * a, a);
}

@vertex
fn vs_segment(@builtin(vertex_index) vi: u32, @location(0) a: vec2<f32>, @location(1) b: vec2<f32>, @location(2) c: vec4<f32>) -> Out {
    let sa = to_screen(a);
    let sb = to_screen(b);
    let d = sb - sa;
    let len = max(length(d), 1e-4);
    let along = d / len * view.half_width;
    let across = vec2<f32>(-along.y, along.x);
    // Two triangles; each end runs a half width on so corners close.
    var ts = array<f32, 6>(0.0, 0.0, 1.0, 0.0, 1.0, 1.0);
    var ss = array<f32, 6>(1.0, -1.0, -1.0, 1.0, -1.0, 1.0);
    let t = ts[vi];
    let end = select(sa - along, sb + along, t > 0.5);
    var out: Out;
    out.pos = to_ndc(end + across * ss[vi]);
    out.col = colour(c);
    return out;
}

@vertex
fn vs_fill(@location(0) p: vec2<f32>, @location(1) c: vec4<f32>) -> Out {
    var out: Out;
    out.pos = to_ndc(to_screen(p));
    out.col = colour(c);
    return out;
}

@fragment
fn fs_main(in: Out) -> @location(0) vec4<f32> {
    return in.col;
}
"#;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Segment {
    a: [f32; 2],
    b: [f32; 2],
    colour: [u8; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct FillVertex {
    pos: [f32; 2],
    colour: [u8; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct ViewUniform {
    center: [f32; 2],
    zoom: f32,
    opacity: f32,
    screen_center: [f32; 2],
    origin: [f32; 2],
    size: [f32; 2],
    srgb: f32,
    half_width: f32,
}

/// One square's outlines on the GPU.
struct Chunk {
    segments: Option<wgpu::Buffer>,
    segment_count: u32,
    fills: Option<wgpu::Buffer>,
    fill_count: u32,
    bytes: u64,
    last_used: u64,
}

/// What a set's squares were built from; any change builds them again.
#[derive(Clone, PartialEq)]
struct SetKey {
    dets: usize,
    generation: u64,
    len: usize,
    filter: u64,
    fill: bool,
    brightfield: bool,
}

/// The squares built for one detection set.
struct ChunkSet {
    key: SetKey,
    chunks: HashMap<(i32, i32), Chunk>,
    /// The colour each class was built in, to notice a change.
    colours: Vec<(Option<String>, [u8; 3])>,
    last_used: u64,
}

/// Draws cell outlines from buffers kept on the GPU.
pub struct OutlineGpu {
    device: wgpu::Device,
    segment_pipeline: wgpu::RenderPipeline,
    fill_pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    srgb: bool,
    sets: Vec<ChunkSet>,
    frame: u64,
}

impl OutlineGpu {
    pub fn new(rs: &egui_wgpu::RenderState) -> Self {
        let device = rs.device.clone();
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("patina_outlines"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("patina_outlines_view"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("patina_outlines"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let target = [Some(wgpu::ColorTargetState {
            format: rs.target_format,
            blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let pipeline = |label: &str, vs: &str, buffer: wgpu::VertexBufferLayout<'_>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pl),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(vs),
                    buffers: &[Some(buffer)],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs_main"),
                    targets: &target,
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let segment_pipeline = pipeline(
            "patina_outline_segments",
            "vs_segment",
            wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<Segment>() as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Unorm8x4],
            },
        );
        let fill_pipeline = pipeline(
            "patina_outline_fills",
            "vs_fill",
            wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<FillVertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Unorm8x4],
            },
        );
        Self {
            device,
            segment_pipeline,
            fill_pipeline,
            layout,
            srgb: rs.target_format.is_srgb(),
            sets: Vec::new(),
            frame: 0,
        }
    }

    /// Draw the outlines (and fills) of the detections in view. Squares not
    /// built yet are built within this frame's budget, the rest on later
    /// frames, for which a repaint is asked.
    #[allow(clippy::too_many_arguments)]
    pub fn paint(
        &mut self,
        painter: &egui::Painter,
        dets: &Detections,
        classes: &[PathClass],
        vp: &Viewport,
        screen: Rect,
        fill: bool,
        brightfield: bool,
        opacity: f32,
        filter: &DetectionFilter,
    ) {
        self.frame += 1;
        let frame = self.frame;
        let key = SetKey {
            dets: std::ptr::from_ref(dets) as usize,
            generation: dets.generation(),
            len: dets.len(),
            filter: hash_of(&(&filter.hidden_sources, &filter.hidden_classes)),
            fill,
            brightfield,
        };
        let device = self.device.clone();
        let set = self.set_for(&key, dets, classes);
        set.last_used = frame;

        let vis = vp.visible_slide_rect(screen);
        let (c0, r0) = chunk_of(vis.min.x as f32, vis.min.y as f32);
        let (c1, r1) = chunk_of(vis.max.x as f32, vis.max.y as f32);
        let mid = (
            (vis.min.x + vis.max.x) as f32 / 2.0 / CHUNK,
            (vis.min.y + vis.max.y) as f32 / 2.0 / CHUNK,
        );
        let mut want: Vec<(i32, i32)> = (r0..=r1)
            .flat_map(|r| (c0..=c1).map(move |c| (c, r)))
            .collect();
        let dist = |&(c, r): &(i32, i32)| {
            let (dx, dy) = (c as f32 + 0.5 - mid.0, r as f32 + 0.5 - mid.1);
            dx * dx + dy * dy
        };
        want.sort_by(|a, b| dist(a).total_cmp(&dist(b)));

        let sources = (!filter.is_empty()).then(|| detection_sources(dets));
        let mut built = 0usize;
        let mut waiting = false;
        for k in &want {
            if set.chunks.contains_key(k) {
                continue;
            }
            if built >= BUILD_BUDGET {
                waiting = true;
                break;
            }
            let (chunk, n) = build_chunk(
                &device,
                dets,
                classes,
                filter,
                sources.as_deref(),
                fill,
                brightfield,
                *k,
                &mut set.colours,
            );
            built += n.max(1);
            set.chunks.insert(*k, chunk);
        }
        if waiting {
            painter.ctx().request_repaint();
        }

        let mut fills = Vec::new();
        let mut segments = Vec::new();
        for k in &want {
            if let Some(ch) = set.chunks.get_mut(k) {
                ch.last_used = frame;
                if let Some(b) = &ch.fills {
                    fills.push((b.clone(), ch.fill_count));
                }
                if let Some(b) = &ch.segments {
                    segments.push((b.clone(), ch.segment_count));
                }
            }
        }
        self.evict(frame);

        let rect = painter.clip_rect();
        if fills.is_empty() && segments.is_empty() || rect.width() <= 0.0 || rect.height() <= 0.0 {
            return;
        }
        let c = screen.center();
        let view = ViewUniform {
            center: [vp.center.x as f32, vp.center.y as f32],
            zoom: vp.zoom as f32,
            opacity,
            screen_center: [c.x as f32, c.y as f32],
            origin: [rect.min.x, rect.min.y],
            size: [rect.width(), rect.height()],
            srgb: if self.srgb { 1.0 } else { 0.0 },
            half_width: 0.5,
        };
        painter.add(egui_wgpu::Callback::new_paint_callback(
            rect,
            OutlineFrame {
                segment_pipeline: self.segment_pipeline.clone(),
                fill_pipeline: self.fill_pipeline.clone(),
                layout: self.layout.clone(),
                view,
                fills,
                segments,
                bind_group: Mutex::new(None),
            },
        ));
    }

    /// The set for `key`, emptied if what it was built from changed.
    fn set_for(&mut self, key: &SetKey, dets: &Detections, classes: &[PathClass]) -> &mut ChunkSet {
        let i = match self.sets.iter().position(|s| s.key.dets == key.dets) {
            Some(i) => i,
            None => {
                if self.sets.len() >= MAX_SETS
                    && let Some(old) = self
                        .sets
                        .iter()
                        .enumerate()
                        .min_by_key(|(_, s)| s.last_used)
                        .map(|(i, _)| i)
                {
                    self.sets.remove(old);
                }
                self.sets.push(ChunkSet {
                    key: key.clone(),
                    chunks: HashMap::new(),
                    colours: Vec::new(),
                    last_used: 0,
                });
                self.sets.len() - 1
            }
        };
        let set = &mut self.sets[i];
        let palette = ClassColors::of(dets, classes);
        let recoloured = set
            .colours
            .iter()
            .any(|(c, rgb)| palette.color(c.as_deref()) != *rgb);
        if set.key != *key || recoloured {
            set.key = key.clone();
            set.chunks.clear();
            set.colours.clear();
        }
        set
    }

    /// Free squares not drawn this frame, oldest first, past the budget.
    fn evict(&mut self, frame: u64) {
        let total: u64 = self
            .sets
            .iter()
            .flat_map(|s| s.chunks.values())
            .map(|c| c.bytes)
            .sum();
        if total <= MAX_BYTES {
            return;
        }
        let mut old: Vec<(u64, usize, (i32, i32), u64)> = self
            .sets
            .iter()
            .enumerate()
            .flat_map(|(si, s)| {
                s.chunks
                    .iter()
                    .filter(|(_, c)| c.last_used != frame)
                    .map(move |(k, c)| (c.last_used, si, *k, c.bytes))
            })
            .collect();
        old.sort_unstable_by_key(|o| o.0);
        let mut over = total - MAX_BYTES;
        for (_, si, k, bytes) in old {
            if over == 0 {
                break;
            }
            self.sets[si].chunks.remove(&k);
            over = over.saturating_sub(bytes);
        }
    }
}

fn chunk_of(x: f32, y: f32) -> (i32, i32) {
    ((x / CHUNK).floor() as i32, (y / CHUNK).floor() as i32)
}

fn hash_of(v: &impl std::hash::Hash) -> u64 {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

fn rgba(c: [u8; 3], a: f32) -> [u8; 4] {
    [c[0], c[1], c[2], (a * 255.0) as u8]
}

fn middle(ring: &[[f32; 2]]) -> [f32; 2] {
    let n = ring.len().max(1) as f32;
    [0, 1].map(|k| ring.iter().map(|p| p[k]).sum::<f32>() / n)
}

/// The segments and fill triangles of the detections whose centroid lies in
/// square `k` (each detection belongs to one square).
#[allow(clippy::too_many_arguments)]
fn chunk_geometry(
    dets: &Detections,
    classes: &[PathClass],
    filter: &DetectionFilter,
    sources: Option<&[String]>,
    fill: bool,
    brightfield: bool,
    k: (i32, i32),
    colours: &mut Vec<(Option<String>, [u8; 3])>,
) -> (Vec<Segment>, Vec<FillVertex>) {
    let (x0, y0) = (k.0 as f32 * CHUNK, k.1 as f32 * CHUNK);
    let (x1, y1) = (x0 + CHUNK, y0 + CHUNK);
    let measured = dets.colored_by().is_some();
    let together = dets.colored_by().is_some_and(|(by, _)| !by.with.is_empty());
    let palette = ClassColors::of(dets, classes);
    let mut segs = Vec::new();
    let mut fills = Vec::new();
    for i in dets.in_rect([x0, y0, x1, y1]) {
        let c = dets.centroid(i);
        if !(c[0] >= x0 && c[0] < x1 && c[1] >= y0 && c[1] < y1) {
            continue;
        }
        if let Some(src) = sources
            && !filter.shows(dets, src, i)
        {
            continue;
        }
        let d = &dets.items()[i];
        let class = d.class.as_deref();
        let mut filled = 0.3;
        let rgb = if measured {
            // A change of the scale is a change of the detections, which
            // builds the squares again.
            let (rgb, f) = cell_look(dets, &palette, i, brightfield);
            filled = f;
            rgb
        } else {
            match colours.iter().find(|(n, _)| n.as_deref() == class) {
                Some((_, rgb)) => *rgb,
                None => {
                    let rgb = palette.color(class);
                    colours.push((d.class.clone(), rgb));
                    rgb
                }
            }
        };
        // Several genes at once: the cell in their colour with its nucleus
        // brighter, so that cells side by side are told apart.
        let mut coats = [Some((d.outline(), rgba(rgb, filled))), None];
        if together {
            let bright = rgb.map(|v| (f32::from(v) * 1.15 + 18.0).min(255.0) as u8);
            coats[0] = Some((
                d.outline(),
                rgba(rgb.map(|v| (f32::from(v) * 0.82) as u8), filled),
            ));
            if d.is_cell() && d.nucleus.len() >= 3 {
                coats[1] = Some((&d.nucleus, rgba(bright, filled)));
            }
        }
        for (ring, col) in coats.into_iter().flatten().filter(|_| fill && filled > 0.0) {
            let c = if std::ptr::eq(ring, d.outline()) {
                c
            } else {
                middle(ring)
            };
            let n = ring.len();
            let bent = bent_fill(ring, c);
            for k in bent.iter().flatten().flatten() {
                fills.push(FillVertex {
                    pos: ring[*k],
                    colour: col,
                });
            }
            for j in 0..if bent.is_some() { 0 } else { n } {
                fills.push(FillVertex {
                    pos: c,
                    colour: col,
                });
                fills.push(FillVertex {
                    pos: ring[j],
                    colour: col,
                });
                fills.push(FillVertex {
                    pos: ring[(j + 1) % n],
                    colour: col,
                });
            }
        }
        let mut ring = |r: &[[f32; 2]], col: [u8; 4]| {
            let n = r.len();
            if n < 2 {
                return;
            }
            for j in 0..n {
                let (a, b) = (r[j], r[(j + 1) % n]);
                if (a[0] - b[0]).abs() + (a[1] - b[1]).abs() < 1e-6 {
                    continue;
                }
                segs.push(Segment { a, b, colour: col });
            }
        };
        if together && fill && filled > 0.0 {
            ring(d.outline(), [8, 10, 20, 230]);
        } else if d.is_cell() {
            ring(&d.cell, rgba(rgb, 0.9));
            ring(&d.nucleus, rgba(rgb, 0.5));
        } else {
            ring(&d.nucleus, rgba(rgb, 0.9));
        }
    }
    (segs, fills)
}

#[allow(clippy::too_many_arguments)]
fn build_chunk(
    device: &wgpu::Device,
    dets: &Detections,
    classes: &[PathClass],
    filter: &DetectionFilter,
    sources: Option<&[String]>,
    fill: bool,
    brightfield: bool,
    k: (i32, i32),
    colours: &mut Vec<(Option<String>, [u8; 3])>,
) -> (Chunk, usize) {
    let (segs, fills) = chunk_geometry(
        dets,
        classes,
        filter,
        sources,
        fill,
        brightfield,
        k,
        colours,
    );
    let upload = |label: &str, bytes: &[u8]| {
        (!bytes.is_empty()).then(|| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents: bytes,
                usage: wgpu::BufferUsages::VERTEX,
            })
        })
    };
    let seg_bytes: &[u8] = bytemuck::cast_slice(&segs);
    let fill_bytes: &[u8] = bytemuck::cast_slice(&fills);
    let chunk = Chunk {
        segments: upload("patina_outline_segments", seg_bytes),
        segment_count: segs.len() as u32,
        fills: upload("patina_outline_fills", fill_bytes),
        fill_count: fills.len() as u32,
        bytes: (seg_bytes.len() + fill_bytes.len()) as u64,
        last_used: 0,
    };
    (chunk, segs.len() + fills.len() / 3)
}

struct OutlineFrame {
    segment_pipeline: wgpu::RenderPipeline,
    fill_pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    view: ViewUniform,
    fills: Vec<(wgpu::Buffer, u32)>,
    segments: Vec<(wgpu::Buffer, u32)>,
    bind_group: Mutex<Option<wgpu::BindGroup>>,
}

impl egui_wgpu::CallbackTrait for OutlineFrame {
    fn prepare(
        &self,
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
        _screen: &egui_wgpu::ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        _resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("patina_outline_view"),
            contents: bytemuck::bytes_of(&self.view),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("patina_outline_view"),
            layout: &self.layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buf.as_entire_binding(),
            }],
        });
        *self.bind_group.lock().expect("outline bind group") = Some(bg);
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        _resources: &egui_wgpu::CallbackResources,
    ) {
        let guard = self.bind_group.lock().expect("outline bind group");
        let Some(bg) = guard.as_ref() else { return };
        pass.set_bind_group(0, bg, &[]);
        if !self.fills.is_empty() {
            pass.set_pipeline(&self.fill_pipeline);
            for (b, n) in &self.fills {
                pass.set_vertex_buffer(0, b.slice(..));
                pass.draw(0..*n, 0..1);
            }
        }
        if !self.segments.is_empty() {
            pass.set_pipeline(&self.segment_pipeline);
            for (b, n) in &self.segments {
                pass.set_vertex_buffer(0, b.slice(..));
                pass.draw(0..6, 0..*n);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use patina_api::Detection;

    fn grid_of_cells(n: usize, step: f32) -> Detections {
        let mut d = Detections::new();
        let side = (n as f32).sqrt().ceil() as usize;
        let mut items = Vec::new();
        for k in 0..n {
            let (x, y) = (
                (k % side) as f32 * step + 5.0,
                (k / side) as f32 * step + 5.0,
            );
            let ring = |r: f32| -> Vec<[f32; 2]> {
                (0..16)
                    .map(|j| {
                        let a = j as f32 / 16.0 * std::f32::consts::TAU;
                        [x + r * a.cos(), y + r * a.sin()]
                    })
                    .collect()
            };
            items.push((
                Detection {
                    nucleus: ring(3.0),
                    cell: ring(6.0),
                    class: Some("Tumor".into()),
                    ..Default::default()
                },
                Vec::new(),
            ));
        }
        d.append(&[], items);
        d
    }

    #[test]
    fn every_detection_lands_in_one_square() {
        let dets = grid_of_cells(2500, 20.0);
        let filter = DetectionFilter::default();
        let mut colours = Vec::new();
        let mut segs = 0;
        // The cells span 1000 px: squares (0,0) and around it.
        for r in -1..=1 {
            for c in -1..=1 {
                let (s, f) =
                    chunk_geometry(&dets, &[], &filter, None, true, false, (c, r), &mut colours);
                segs += s.len();
                assert_eq!(f.len() % 3, 0);
            }
        }
        // 16 segments for each ring, two rings a cell.
        assert_eq!(segs, 2500 * 32);
        assert_eq!(colours.len(), 1);
    }

    #[test]
    fn a_hidden_class_is_left_out() {
        let dets = grid_of_cells(100, 20.0);
        let mut filter = DetectionFilter::default();
        filter.hidden_classes.insert("Tumor".into());
        let sources = detection_sources(&dets);
        let mut colours = Vec::new();
        let (s, f) = chunk_geometry(
            &dets,
            &[],
            &filter,
            Some(&sources),
            true,
            false,
            (0, 0),
            &mut colours,
        );
        assert!(s.is_empty() && f.is_empty());
    }

    #[test]
    fn view_uniform_is_48_bytes() {
        assert_eq!(std::mem::size_of::<ViewUniform>(), 48);
    }
}

//! Draws slide tiles with wgpu, inside egui's render pass.
//!
//! Each tile is a texture with a full mip chain. Brightness, contrast and
//! gamma are applied per pixel in the fragment shader, so moving a slider
//! never re-reads or re-uploads a tile. The formula matches
//! [`patina_core::DisplayAdjust::apply`].

use std::collections::HashMap;
use std::sync::Mutex;

use egui_wgpu::wgpu;
use egui_wgpu::wgpu::util::DeviceExt;
use patina_core::{DisplayAdjust, TileKey};

use crate::decode::Decoded;

const SHADER: &str = r#"
struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) adj: vec4<f32>,
};

@vertex
fn vs_main(@location(0) pos: vec2<f32>, @location(1) uv: vec2<f32>, @location(2) adj: vec4<f32>) -> VsOut {
    var out: VsOut;
    out.pos = vec4<f32>(pos, 0.0, 1.0);
    out.uv = uv;
    out.adj = adj;
    return out;
}

@group(0) @binding(0) var tile_tex: texture_2d<f32>;
@group(0) @binding(1) var tile_sampler: sampler;

// adj = (brightness, contrast, gamma, unused). Same as DisplayAdjust::apply.
fn adjust(c: vec3<f32>, adj: vec4<f32>) -> vec3<f32> {
    let v = clamp((c - vec3<f32>(0.5)) * adj.y + vec3<f32>(0.5 + adj.x), vec3<f32>(0.0), vec3<f32>(1.0));
    // pow(0, y) is undefined in WGSL, so black stays black explicitly.
    let p = pow(max(v, vec3<f32>(1e-6)), vec3<f32>(1.0 / max(adj.z, 0.001)));
    return select(p, vec3<f32>(0.0), v <= vec3<f32>(0.0));
}

// Tiles hold display (sRGB-encoded) values and egui prefers a non-sRGB
// framebuffer, so values pass straight through.
@fragment
fn fs_gamma_framebuffer(in: VsOut) -> @location(0) vec4<f32> {
    let c = textureSample(tile_tex, tile_sampler, in.uv);
    return vec4<f32>(adjust(c.rgb, in.adj), 1.0);
}

fn to_linear(c: vec3<f32>) -> vec3<f32> {
    let lo = c / 12.92;
    let hi = pow((c + 0.055) / 1.055, vec3<f32>(2.4));
    return select(hi, lo, c <= vec3<f32>(0.04045));
}

// An sRGB framebuffer re-encodes on write, so hand it linear values.
@fragment
fn fs_linear_framebuffer(in: VsOut) -> @location(0) vec4<f32> {
    let c = textureSample(tile_tex, tile_sampler, in.uv);
    return vec4<f32>(to_linear(adjust(c.rgb, in.adj)), 1.0);
}
"#;

/// Tiles drawn as warped meshes (registered overlays) with an opacity and
/// an optional circular clip (the lens). Same colour handling as
/// [`SHADER`].
const MESH_SHADER: &str = r#"
struct MeshOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) adj: vec4<f32>,
    @location(2) clip: vec4<f32>,
};

@vertex
fn vs_mesh(@location(0) pos: vec2<f32>, @location(1) uv: vec2<f32>, @location(2) adj: vec4<f32>, @location(3) clip: vec4<f32>) -> MeshOut {
    var out: MeshOut;
    out.pos = vec4<f32>(pos, 0.0, 1.0);
    out.uv = uv;
    out.adj = adj;
    out.clip = clip;
    return out;
}

@group(0) @binding(0) var tile_tex: texture_2d<f32>;
@group(0) @binding(1) var tile_sampler: sampler;

fn adjust(c: vec3<f32>, adj: vec4<f32>) -> vec3<f32> {
    let v = clamp((c - vec3<f32>(0.5)) * adj.y + vec3<f32>(0.5 + adj.x), vec3<f32>(0.0), vec3<f32>(1.0));
    let p = pow(max(v, vec3<f32>(1e-6)), vec3<f32>(1.0 / max(adj.z, 0.001)));
    return select(p, vec3<f32>(0.0), v <= vec3<f32>(0.0));
}

// clip = (centre x, centre y, radius) in framebuffer pixels, and a mode:
// 0 none, 1 inside the circle, 2 its right half, 3 its left half.
fn clipped(p: vec2<f32>, clip: vec4<f32>) -> bool {
    if (clip.w < 0.5) {
        return false;
    }
    let d = p - clip.xy;
    if (dot(d, d) > clip.z * clip.z) {
        return true;
    }
    if (clip.w > 1.5 && clip.w < 2.5 && d.x < 0.0) {
        return true;
    }
    if (clip.w > 2.5 && d.x > 0.0) {
        return true;
    }
    return false;
}

fn to_linear(c: vec3<f32>) -> vec3<f32> {
    let lo = c / 12.92;
    let hi = pow((c + 0.055) / 1.055, vec3<f32>(2.4));
    return select(hi, lo, c <= vec3<f32>(0.04045));
}

@fragment
fn fs_mesh_gamma(in: MeshOut) -> @location(0) vec4<f32> {
    if (clipped(in.pos.xy, in.clip)) {
        discard;
    }
    let c = textureSample(tile_tex, tile_sampler, in.uv);
    return vec4<f32>(adjust(c.rgb, in.adj), in.adj.w);
}

@fragment
fn fs_mesh_linear(in: MeshOut) -> @location(0) vec4<f32> {
    if (clipped(in.pos.xy, in.clip)) {
        discard;
    }
    let c = textureSample(tile_tex, tile_sampler, in.uv);
    return vec4<f32>(to_linear(adjust(c.rgb, in.adj)), in.adj.w);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct MeshVertex {
    pos: [f32; 2],
    uv: [f32; 2],
    adj: [f32; 4],
    clip: [f32; 4],
}

/// One tile drawn as triangles: `verts` are (screen point, texture uv)
/// triples, three per triangle.
pub struct MeshTile {
    pub key: TileKey,
    pub verts: Vec<([f32; 2], [f32; 2])>,
}

/// Where a mesh draw is clipped, in screen points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MeshClip {
    None,
    Circle {
        center: egui::Pos2,
        radius: f32,
    },
    /// The right half of the circle (left of the split stays as it was).
    RightHalf {
        center: egui::Pos2,
        radius: f32,
    },
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Vertex {
    pos: [f32; 2],
    uv: [f32; 2],
    adj: [f32; 4],
}

struct GpuTile {
    _texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    last_used: u64,
    /// The channel-display generation the tile was blended with.
    generation: u64,
}

/// GPU textures for one open slide, plus the pipeline that draws them.
pub struct TileRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    tiles: HashMap<TileKey, GpuTile>,
    /// Draws warped, translucent or clipped tiles (registered overlays and
    /// the lens).
    mesh_pipeline: wgpu::RenderPipeline,
    /// Kept so more renderers (one per pane) can be made on the same GPU.
    render_state: egui_wgpu::RenderState,
}

impl TileRenderer {
    /// Build the pipeline. Assumes eframe's defaults of no MSAA and no depth
    /// buffer, which `main.rs` keeps.
    pub fn new(rs: &egui_wgpu::RenderState) -> Self {
        let device = rs.device.clone();
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("patina_tiles"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("patina_tile_layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("patina_tile_pipeline_layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let fs = if rs.target_format.is_srgb() {
            "fs_linear_framebuffer"
        } else {
            "fs_gamma_framebuffer"
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("patina_tile_pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Vertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4],
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some(fs),
                targets: &[Some(wgpu::ColorTargetState {
                    format: rs.target_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            multiview_mask: None,
            cache: None,
        });
        let mesh_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("patina_mesh"),
            source: wgpu::ShaderSource::Wgsl(MESH_SHADER.into()),
        });
        let mesh_fs = if rs.target_format.is_srgb() {
            "fs_mesh_linear"
        } else {
            "fs_mesh_gamma"
        };
        let mesh_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("patina_mesh_pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &mesh_module,
                entry_point: Some("vs_mesh"),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<MeshVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4, 3 => Float32x4],
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &mesh_module,
                entry_point: Some(mesh_fs),
                targets: &[Some(wgpu::ColorTargetState {
                    format: rs.target_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("patina_tile_sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        Self {
            device,
            queue: rs.queue.clone(),
            pipeline,
            layout,
            sampler,
            tiles: HashMap::new(),
            mesh_pipeline,
            render_state: rs.clone(),
        }
    }

    /// Another renderer on the same GPU, with its own tile textures (for
    /// another pane or a registered overlay).
    pub fn sibling(&self) -> Self {
        Self::new(&self.render_state)
    }

    /// Drop every texture, for a newly opened slide.
    pub fn clear(&mut self) {
        self.tiles.clear();
    }

    pub fn contains(&self, key: &TileKey) -> bool {
        self.tiles.contains_key(key)
    }

    /// True if the tile is on the GPU and was blended with display
    /// generation `generation` or later.
    pub fn is_current(&self, key: &TileKey, generation: u64) -> bool {
        self.tiles
            .get(key)
            .is_some_and(|t| t.generation >= generation)
    }

    pub fn len(&self) -> usize {
        self.tiles.len()
    }

    /// Mark a tile as drawn this frame. Returns false if it is not on the GPU.
    pub fn touch(&mut self, key: &TileKey, frame: u64) -> bool {
        match self.tiles.get_mut(key) {
            Some(t) => {
                t.last_used = frame;
                true
            }
            None => false,
        }
    }

    /// Upload a tile blended with display generation `generation`, unless a
    /// newer one is already there.
    pub fn upload(&mut self, key: TileKey, tile: &Decoded, frame: u64, generation: u64) {
        if self
            .tiles
            .get(&key)
            .is_some_and(|t| t.generation > generation)
        {
            return;
        }
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("patina_tile"),
            size: wgpu::Extent3d {
                width: tile.width,
                height: tile.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: tile.mips.len() as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        for (i, px) in tile.mips.iter().enumerate() {
            let (w, h) = tile.mip_size(i);
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: i as u32,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                px,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(4 * w),
                    rows_per_image: Some(h),
                },
                wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
            );
        }
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("patina_tile_bind_group"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        self.tiles.insert(
            key,
            GpuTile {
                _texture: texture,
                bind_group,
                last_used: frame,
                generation,
            },
        );
    }

    /// Drop the least recently drawn tiles beyond `max`, never dropping
    /// tiles for which `keep` is true.
    pub fn evict(&mut self, max: usize, keep: impl Fn(&TileKey) -> bool) {
        if self.tiles.len() <= max {
            return;
        }
        let mut old: Vec<(u64, TileKey)> = self
            .tiles
            .iter()
            .filter(|(k, _)| !keep(k))
            .map(|(k, t)| (t.last_used, *k))
            .collect();
        old.sort_unstable();
        let excess = self.tiles.len() - max;
        for (_, k) in old.into_iter().take(excess) {
            self.tiles.remove(&k);
        }
    }

    /// A paint callback that draws `quads` (tile, screen rect in points) in
    /// order, back to front, inside `canvas`.
    pub fn paint_callback(
        &self,
        canvas: egui::Rect,
        quads: &[(TileKey, egui::Rect)],
        adjust: DisplayAdjust,
    ) -> egui::PaintCallback {
        self.paint_callback_clipped(canvas, quads, adjust, None)
    }

    /// The same, clipped to a circle (centre and radius in points) when
    /// given: the channel lens draws its tiles this way.
    pub fn paint_callback_clipped(
        &self,
        canvas: egui::Rect,
        quads: &[(TileKey, egui::Rect)],
        adjust: DisplayAdjust,
        circle: Option<(egui::Pos2, f32)>,
    ) -> egui::PaintCallback {
        let adj = [adjust.brightness, adjust.contrast, adjust.gamma, 0.0];
        let ndc = |p: egui::Pos2| {
            [
                (p.x - canvas.min.x) / canvas.width() * 2.0 - 1.0,
                1.0 - (p.y - canvas.min.y) / canvas.height() * 2.0,
            ]
        };
        let clip = circle.map(|(c, r)| circle_polygon(c, r, 96));
        let mut verts = Vec::with_capacity(quads.len() * 6);
        let mut draws = Vec::with_capacity(quads.len());
        for (key, r) in quads {
            let Some(t) = self.tiles.get(key) else {
                continue;
            };
            let uv = |p: egui::Pos2| {
                [
                    (p.x - r.min.x) / r.width().max(f32::MIN_POSITIVE),
                    (p.y - r.min.y) / r.height().max(f32::MIN_POSITIVE),
                ]
            };
            let v = |p: egui::Pos2| Vertex {
                pos: ndc(p),
                uv: uv(p),
                adj,
            };
            let start = verts.len() as u32;
            match &clip {
                None => verts.extend([
                    v(r.left_top()),
                    v(r.left_bottom()),
                    v(r.right_top()),
                    v(r.right_top()),
                    v(r.left_bottom()),
                    v(r.right_bottom()),
                ]),
                Some(c) => {
                    let poly = clip_convex(
                        &[
                            r.left_top(),
                            r.right_top(),
                            r.right_bottom(),
                            r.left_bottom(),
                        ],
                        c,
                    );
                    for k in 1..poly.len().saturating_sub(1) {
                        verts.extend([v(poly[0]), v(poly[k]), v(poly[k + 1])]);
                    }
                }
            }
            let end = verts.len() as u32;
            if end > start {
                draws.push((t.bind_group.clone(), start..end));
            }
        }
        egui_wgpu::Callback::new_paint_callback(
            canvas,
            TileFrame {
                pipeline: self.pipeline.clone(),
                verts,
                draws,
                buffer: Mutex::new(None),
            },
        )
    }
}

impl TileRenderer {
    /// A paint callback that draws `tiles` as triangle meshes inside
    /// `canvas`, blended at `opacity` and clipped by `clip`. `ppp` is the
    /// display scale (physical pixels per point), for the clip.
    pub fn paint_mesh_callback(
        &self,
        canvas: egui::Rect,
        tiles: &[MeshTile],
        adjust: DisplayAdjust,
        opacity: f32,
        clip: MeshClip,
        ppp: f32,
    ) -> egui::PaintCallback {
        let adj = [adjust.brightness, adjust.contrast, adjust.gamma, opacity];
        let clip = match clip {
            MeshClip::None => [0.0; 4],
            MeshClip::Circle { center, radius } => {
                [center.x * ppp, center.y * ppp, radius * ppp, 1.0]
            }
            MeshClip::RightHalf { center, radius } => {
                [center.x * ppp, center.y * ppp, radius * ppp, 2.0]
            }
        };
        let ndc = |p: [f32; 2]| {
            [
                (p[0] - canvas.min.x) / canvas.width() * 2.0 - 1.0,
                1.0 - (p[1] - canvas.min.y) / canvas.height() * 2.0,
            ]
        };
        let mut verts = Vec::new();
        let mut draws = Vec::with_capacity(tiles.len());
        for t in tiles {
            let Some(g) = self.tiles.get(&t.key) else {
                continue;
            };
            let start = verts.len() as u32;
            verts.extend(t.verts.iter().map(|(p, uv)| MeshVertex {
                pos: ndc(*p),
                uv: *uv,
                adj,
                clip,
            }));
            draws.push((g.bind_group.clone(), start..verts.len() as u32));
        }
        egui_wgpu::Callback::new_paint_callback(
            canvas,
            MeshFrame {
                pipeline: self.mesh_pipeline.clone(),
                verts,
                draws,
                buffer: Mutex::new(None),
            },
        )
    }
}

struct MeshFrame {
    pipeline: wgpu::RenderPipeline,
    verts: Vec<MeshVertex>,
    draws: Vec<(wgpu::BindGroup, std::ops::Range<u32>)>,
    buffer: Mutex<Option<wgpu::Buffer>>,
}

impl egui_wgpu::CallbackTrait for MeshFrame {
    fn prepare(
        &self,
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
        _screen: &egui_wgpu::ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        _resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if !self.verts.is_empty() {
            let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("patina_mesh_vertices"),
                contents: bytemuck::cast_slice(&self.verts),
                usage: wgpu::BufferUsages::VERTEX,
            });
            *self.buffer.lock().expect("vertex buffer lock") = Some(buf);
        }
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        _resources: &egui_wgpu::CallbackResources,
    ) {
        let guard = self.buffer.lock().expect("vertex buffer lock");
        let Some(buf) = guard.as_ref() else { return };
        pass.set_pipeline(&self.pipeline);
        pass.set_vertex_buffer(0, buf.slice(..));
        for (bg, range) in &self.draws {
            pass.set_bind_group(0, bg, &[]);
            pass.draw(range.clone(), 0..1);
        }
    }
}

/// A regular polygon approximating a circle, counter-clockwise on screen
/// (y down), as the clip region of the lens.
pub fn circle_polygon(c: egui::Pos2, r: f32, n: usize) -> Vec<egui::Pos2> {
    (0..n)
        .map(|i| {
            let t = i as f32 / n as f32 * std::f32::consts::TAU;
            egui::pos2(c.x + r * t.cos(), c.y + r * t.sin())
        })
        .collect()
}

/// Clip a convex polygon to another convex polygon (Sutherland-Hodgman).
/// Both wind the same way.
pub fn clip_convex(subject: &[egui::Pos2], clip: &[egui::Pos2]) -> Vec<egui::Pos2> {
    // Which side is inside depends on the clip polygon's winding.
    let area: f32 = (0..clip.len())
        .map(|i| {
            let (a, b) = (clip[i], clip[(i + 1) % clip.len()]);
            a.x * b.y - b.x * a.y
        })
        .sum();
    let sign = area.signum();
    let mut out: Vec<egui::Pos2> = subject.to_vec();
    for i in 0..clip.len() {
        if out.is_empty() {
            break;
        }
        let (a, b) = (clip[i], clip[(i + 1) % clip.len()]);
        let side = |p: egui::Pos2| sign * ((b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x));
        let input = std::mem::take(&mut out);
        for j in 0..input.len() {
            let (p, q) = (input[j], input[(j + 1) % input.len()]);
            let (sp, sq) = (side(p), side(q));
            if sp >= 0.0 {
                out.push(p);
            }
            if (sp >= 0.0) != (sq >= 0.0) {
                let t = sp / (sp - sq);
                out.push(p + (q - p) * t);
            }
        }
    }
    out
}

struct TileFrame {
    pipeline: wgpu::RenderPipeline,
    verts: Vec<Vertex>,
    draws: Vec<(wgpu::BindGroup, std::ops::Range<u32>)>,
    buffer: Mutex<Option<wgpu::Buffer>>,
}

impl egui_wgpu::CallbackTrait for TileFrame {
    fn prepare(
        &self,
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
        _screen: &egui_wgpu::ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        _resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if !self.verts.is_empty() {
            let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("patina_tile_vertices"),
                contents: bytemuck::cast_slice(&self.verts),
                usage: wgpu::BufferUsages::VERTEX,
            });
            *self.buffer.lock().expect("vertex buffer lock") = Some(buf);
        }
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        _resources: &egui_wgpu::CallbackResources,
    ) {
        let guard = self.buffer.lock().expect("vertex buffer lock");
        let Some(buf) = guard.as_ref() else { return };
        pass.set_pipeline(&self.pipeline);
        pass.set_vertex_buffer(0, buf.slice(..));
        for (bg, range) in &self.draws {
            pass.set_bind_group(0, bg, &[]);
            pass.draw(range.clone(), 0..1);
        }
    }
}

#[cfg(test)]
mod tests {
    use patina_core::DisplayAdjust;

    /// The shader's formula, transcribed, against the reference.
    fn shader_adjust(v: f32, b: f32, c: f32, g: f32) -> f32 {
        let v = ((v - 0.5) * c + (0.5 + b)).clamp(0.0, 1.0);
        if v <= 0.0 {
            0.0
        } else {
            v.max(1e-6).powf(1.0 / g.max(0.001))
        }
    }

    #[test]
    fn clipping_a_tile_to_the_lens_circle() {
        use super::{circle_polygon, clip_convex};
        let tile = [
            egui::pos2(0.0, 0.0),
            egui::pos2(100.0, 0.0),
            egui::pos2(100.0, 100.0),
            egui::pos2(0.0, 100.0),
        ];
        let area = |p: &[egui::Pos2]| {
            (0..p.len())
                .map(|i| {
                    let (a, b) = (p[i], p[(i + 1) % p.len()]);
                    a.x * b.y - b.x * a.y
                })
                .sum::<f32>()
                .abs()
                / 2.0
        };
        // A circle inside the tile: the clip is the circle.
        let c = circle_polygon(egui::pos2(50.0, 50.0), 20.0, 96);
        let a = area(&clip_convex(&tile, &c));
        assert!((a - std::f32::consts::PI * 400.0).abs() < 5.0, "{a}");
        // Centred on a corner: a quarter of it.
        let c = circle_polygon(egui::pos2(0.0, 0.0), 20.0, 96);
        let a = area(&clip_convex(&tile, &c));
        assert!((a - std::f32::consts::PI * 100.0).abs() < 3.0, "{a}");
        // Outside: nothing.
        let c = circle_polygon(egui::pos2(300.0, 300.0), 20.0, 96);
        assert!(clip_convex(&tile, &c).is_empty());
    }

    #[test]
    fn shader_matches_reference() {
        for a in [
            DisplayAdjust::IDENTITY,
            DisplayAdjust {
                brightness: 0.1,
                contrast: 1.6,
                gamma: 0.7,
            },
            DisplayAdjust {
                brightness: -0.3,
                contrast: 0.5,
                gamma: 2.2,
            },
        ] {
            for i in 0..=255 {
                let v = i as f32 / 255.0;
                let d = (shader_adjust(v, a.brightness, a.contrast, a.gamma) - a.apply(v)).abs();
                assert!(d < 1e-3, "{a:?} at {v}: {d}");
            }
        }
        assert!(super::SHADER.contains("(c - vec3<f32>(0.5)) * adj.y + vec3<f32>(0.5 + adj.x)"));
    }
}

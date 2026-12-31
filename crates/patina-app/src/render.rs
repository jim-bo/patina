//! Draws slide tiles with wgpu, inside egui's render pass.
//!
//! Each tile is a texture with a full mip chain. Brightness, contrast and
//! gamma are applied per pixel in the fragment shader, so moving a slider
//! never re-reads or re-uploads a tile. The formula matches
//! [`patina_core::DisplayAdjust::apply`].
//!
//! Multichannel tiles arrive as raw channel planes ([`RawTile`]) and stay on
//! the GPU as a texture array, one layer per channel. A blend pass turns
//! them into the tile's RGBA texture with each channel's colour, range and
//! gamma (the same formula as [`patina_core::composite`]), then builds the
//! mips. A display change re-runs that pass for the tiles on the GPU instead
//! of reading and blending every tile again, so 40 to 60-channel panels
//! stay smooth. Every draw path (plain, lens, Compare meshes) samples the
//! RGBA texture as before.

use std::collections::HashMap;
use std::sync::Mutex;

use egui_wgpu::wgpu;
use egui_wgpu::wgpu::util::DeviceExt;
use patina_core::{ChannelDisplay, DisplayAdjust, TileKey};

use crate::decode::{Decoded, MAX_GPU_CHANNELS, RawFormat, RawTile, TileImage};

/// Channel planes kept on the GPU, in bytes, unless `PATINA_GPU_CHANNEL_MB`
/// says otherwise. Past it the least recently drawn tiles keep only their
/// blended RGBA, and are read again after a display change.
const DEFAULT_RAW_BUDGET: u64 = 1536 << 20;

/// Blends a tile's channel layers into RGBA. `{TEX}` is the sample type of
/// the layer texture: `u32` for 8/16-bit data, `f32` for 32-bit.
const BLEND_SHADER: &str = r#"
struct Layer {
    // rgb colour (0..1) and gamma
    color: vec4<f32>,
    // min, max, layer index, unused
    range: vec4<f32>,
};

struct Params {
    count: vec4<u32>,
    layers: array<Layer, {MAX}>,
};

@group(0) @binding(0) var raw: texture_2d_array<{TEX}>;
@group(0) @binding(1) var<uniform> params: Params;

@vertex
fn vs_full(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(uv * 2.0 - vec2<f32>(1.0), 0.0, 1.0);
}

// Same as ChannelDisplay::level and patina_core::composite.
@fragment
fn fs_blend(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let xy = vec2<i32>(p.xy);
    var acc = vec3<f32>(0.0);
    for (var i = 0u; i < params.count.x; i = i + 1u) {
        let l = params.layers[i];
        let v = f32(textureLoad(raw, xy, i32(l.range.z), 0).r);
        let t = clamp((v - l.range.x) / max(l.range.y - l.range.x, 1.1920929e-7), 0.0, 1.0);
        let lv = select(pow(max(t, 1e-30), 1.0 / max(l.color.w, 0.001)), 0.0, t <= 0.0);
        acc = acc + lv * l.color.rgb;
    }
    return vec4<f32>(clamp(acc, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
"#;

/// Box-filters one mip level of a blended tile into the next, as
/// [`crate::decode::half`] does on the CPU.
const DOWN_SHADER: &str = r#"
@group(0) @binding(0) var src: texture_2d<f32>;

@vertex
fn vs_full(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(uv * 2.0 - vec2<f32>(1.0), 0.0, 1.0);
}

@fragment
fn fs_down(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let d = vec2<i32>(textureDimensions(src)) - vec2<i32>(1);
    let o = vec2<i32>(p.xy) * 2;
    let a = textureLoad(src, min(o, d), 0)
        + textureLoad(src, min(o + vec2<i32>(1, 0), d), 0)
        + textureLoad(src, min(o + vec2<i32>(0, 1), d), 0)
        + textureLoad(src, min(o + vec2<i32>(1, 1), d), 0);
    return a * 0.25;
}
"#;

/// Bytes of the blend shader's uniform block.
const PARAMS_SIZE: u64 = 16 + 32 * MAX_GPU_CHANNELS as u64;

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
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    last_used: u64,
    /// The channel-display generation the tile was blended with.
    generation: u64,
    /// The channel planes, for multichannel tiles that kept them.
    raw: Option<RawGpu>,
    /// Blended with older displays; re-blended when next drawn.
    dirty: bool,
}

/// A tile's channel layers and what blending them needs.
struct RawGpu {
    texture: wgpu::Texture,
    width: u32,
    height: u32,
    channels: Vec<u32>,
    format: RawFormat,
    params: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    bytes: u64,
}

impl RawGpu {
    /// True if every visible channel is among the layers.
    fn covers(&self, displays: &[ChannelDisplay]) -> bool {
        covers(&self.channels, displays)
    }
}

fn covers(channels: &[u32], displays: &[ChannelDisplay]) -> bool {
    displays
        .iter()
        .enumerate()
        .all(|(i, d)| !d.visible || channels.contains(&(i as u32)))
}

/// True if any of `channels` is visible.
fn shows_any(channels: &[u32], displays: &[ChannelDisplay]) -> bool {
    channels
        .iter()
        .any(|c| displays.get(*c as usize).is_some_and(|d| d.visible))
}

/// The pipelines that blend channel layers and build mips.
struct BlendPipelines {
    u16_layout: wgpu::BindGroupLayout,
    u16_pipeline: wgpu::RenderPipeline,
    f32_layout: wgpu::BindGroupLayout,
    f32_pipeline: wgpu::RenderPipeline,
    down_layout: wgpu::BindGroupLayout,
    down_pipeline: wgpu::RenderPipeline,
}

impl BlendPipelines {
    fn new(device: &wgpu::Device) -> Self {
        let target = [Some(wgpu::ColorTargetState {
            format: wgpu::TextureFormat::Rgba8Unorm,
            blend: None,
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let pipeline = |label: &str, src: String, layout: &wgpu::BindGroupLayout, fs: &str| {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(src.into()),
            });
            let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(layout)],
                immediate_size: 0,
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pl),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_full"),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fs),
                    targets: &target,
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let raw_layout = |label: &str, sample_type| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            multisampled: false,
                            sample_type,
                            view_dimension: wgpu::TextureViewDimension::D2Array,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: wgpu::BufferSize::new(PARAMS_SIZE),
                        },
                        count: None,
                    },
                ],
            })
        };
        let shader = |tex: &str| {
            BLEND_SHADER
                .replace("{TEX}", tex)
                .replace("{MAX}", &MAX_GPU_CHANNELS.to_string())
        };
        let u16_layout = raw_layout("patina_blend_u16", wgpu::TextureSampleType::Uint);
        let u16_pipeline = pipeline("patina_blend_u16", shader("u32"), &u16_layout, "fs_blend");
        let f32_layout = raw_layout(
            "patina_blend_f32",
            wgpu::TextureSampleType::Float { filterable: false },
        );
        let f32_pipeline = pipeline("patina_blend_f32", shader("f32"), &f32_layout, "fs_blend");
        let down_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("patina_mip_down"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    multisampled: false,
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                },
                count: None,
            }],
        });
        let down_pipeline = pipeline(
            "patina_mip_down",
            DOWN_SHADER.to_owned(),
            &down_layout,
            "fs_down",
        );
        Self {
            u16_layout,
            u16_pipeline,
            f32_layout,
            f32_pipeline,
            down_layout,
            down_pipeline,
        }
    }
}

/// The blend shader's uniform block for `channels` (the tile's layers)
/// under `displays`: the visible layers, in channel order.
fn blend_params(channels: &[u32], displays: &[ChannelDisplay]) -> Vec<u8> {
    let mut out = vec![0u8; PARAMS_SIZE as usize];
    let mut n = 0u32;
    let mut order: Vec<(usize, u32)> = channels.iter().copied().enumerate().collect();
    order.sort_by_key(|(_, c)| *c);
    for (layer, ch) in order {
        let Some(d) = displays.get(ch as usize).filter(|d| d.visible) else {
            continue;
        };
        let c = d.color.map(|v| f32::from(v) / 255.0);
        let vals = [c[0], c[1], c[2], d.gamma, d.min, d.max, layer as f32, 0.0];
        let at = 16 + 32 * n as usize;
        out[at..at + 32].copy_from_slice(bytemuck::cast_slice(&vals));
        n += 1;
    }
    out[..4].copy_from_slice(&n.to_le_bytes());
    out
}

/// GPU textures for one open slide, plus the pipeline that draws them.
pub struct TileRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    target_format: wgpu::TextureFormat,
    blend: BlendPipelines,
    /// The channel displays multichannel tiles are blended with, and their
    /// generation (see [`TileRenderer::set_displays`]).
    displays: Vec<ChannelDisplay>,
    display_generation: u64,
    raw_bytes: u64,
    raw_budget: u64,
    /// Blend passes run since the renderer was made.
    blends: u64,
    /// The latest frame a tile was drawn or uploaded in.
    frame: u64,
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    tiles: HashMap<TileKey, GpuTile>,
    /// Draws warped, translucent or clipped tiles (registered overlays and
    /// the lens).
    mesh_pipeline: wgpu::RenderPipeline,
}

impl TileRenderer {
    /// Build the pipeline. Assumes eframe's defaults of no MSAA and no depth
    /// buffer, which `main.rs` keeps.
    pub fn new(rs: &egui_wgpu::RenderState) -> Self {
        Self::with_device(rs.device.clone(), rs.queue.clone(), rs.target_format)
    }

    /// The same from a device, queue and framebuffer format.
    pub fn with_device(
        device: wgpu::Device,
        queue: wgpu::Queue,
        target_format: wgpu::TextureFormat,
    ) -> Self {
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
        let fs = if target_format.is_srgb() {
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
                    format: target_format,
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
        let mesh_fs = if target_format.is_srgb() {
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
                    format: target_format,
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
        let raw_budget = std::env::var("PATINA_GPU_CHANNEL_MB")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .map_or(DEFAULT_RAW_BUDGET, |mb| mb << 20);
        Self {
            blend: BlendPipelines::new(&device),
            device,
            queue,
            target_format,
            displays: Vec::new(),
            display_generation: 0,
            raw_bytes: 0,
            raw_budget,
            blends: 0,
            frame: 0,
            pipeline,
            layout,
            sampler,
            tiles: HashMap::new(),
            mesh_pipeline,
        }
    }

    /// Another renderer on the same GPU, with its own tile textures (for
    /// another pane or a registered overlay).
    pub fn sibling(&self) -> Self {
        Self::with_device(self.device.clone(), self.queue.clone(), self.target_format)
    }

    /// Drop every texture, for a newly opened slide.
    pub fn clear(&mut self) {
        self.tiles.clear();
        self.raw_bytes = 0;
        self.displays.clear();
        self.display_generation = 0;
        self.frame = 0;
    }

    /// Blend multichannel tiles with `displays`, tagged `generation` (which
    /// goes up on every change). Tiles whose channel planes are on the GPU
    /// and hold every visible channel count as current: those drawn in the
    /// last frame are re-blended at once, the rest when next drawn. Tiles
    /// that hold only some of the visible channels are re-blended with those
    /// too, so the picture follows the channel list at once, but stay out of
    /// date until the loader has read the others. Tiles that hold none keep
    /// their picture until then, rather than go black. Cheap to call every
    /// frame: nothing happens unless the displays changed.
    pub fn set_displays(&mut self, generation: u64, displays: &[ChannelDisplay]) {
        if generation == self.display_generation && displays == self.displays.as_slice() {
            return;
        }
        self.display_generation = generation;
        self.displays = displays.to_vec();
        let keys: Vec<TileKey> = self
            .tiles
            .iter()
            .filter(|(_, t)| t.raw.is_some())
            .map(|(k, _)| *k)
            .collect();
        if keys.is_empty() {
            return;
        }
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("patina_reblend"),
            });
        let recent = self.frame.saturating_sub(1);
        for k in keys {
            let t = self.tiles.get_mut(&k).expect("listed above");
            let raw = t.raw.as_ref().expect("listed above");
            if raw.covers(displays) {
                t.generation = t.generation.max(generation);
            } else if !shows_any(&raw.channels, displays) {
                t.dirty = false;
                continue;
            }
            if t.last_used < recent {
                t.dirty = true;
                continue;
            }
            t.dirty = false;
            blend_tile(
                &self.device,
                &self.queue,
                &self.blend,
                &mut encoder,
                t,
                &self.displays,
            );
            self.blends += 1;
        }
        self.queue.submit([encoder.finish()]);
    }

    /// Blend passes run so far (for tests and diagnostics).
    pub fn blends(&self) -> u64 {
        self.blends
    }

    /// Bytes of channel planes on the GPU.
    pub fn raw_bytes(&self) -> u64 {
        self.raw_bytes
    }

    pub fn contains(&self, key: &TileKey) -> bool {
        self.tiles.contains_key(key)
    }

    /// True if the tile is on the GPU and was blended with display
    /// generation `generation` or later, with every visible channel.
    pub fn is_current(&self, key: &TileKey, generation: u64) -> bool {
        self.tiles.get(key).is_some_and(|t| {
            t.generation >= generation && t.raw.as_ref().is_none_or(|r| r.covers(&self.displays))
        })
    }

    pub fn len(&self) -> usize {
        self.tiles.len()
    }

    /// Mark a tile as drawn this frame. Returns false if it is not on the GPU.
    pub fn touch(&mut self, key: &TileKey, frame: u64) -> bool {
        self.frame = self.frame.max(frame);
        match self.tiles.get_mut(key) {
            Some(t) => {
                t.last_used = frame;
                if t.dirty {
                    t.dirty = false;
                    let mut encoder =
                        self.device
                            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                                label: Some("patina_reblend"),
                            });
                    blend_tile(
                        &self.device,
                        &self.queue,
                        &self.blend,
                        &mut encoder,
                        t,
                        &self.displays,
                    );
                    self.queue.submit([encoder.finish()]);
                    self.blends += 1;
                }
                true
            }
            None => false,
        }
    }

    /// Upload a tile read for display generation `generation`, unless a
    /// newer one is already there. Channel planes are blended here with the
    /// current displays, and count as current if they hold every visible
    /// channel, whatever generation they were read for. Planes the tile
    /// lacks are added to those it has, also when they were read for
    /// channels that have since been hidden: showing them again is free.
    pub fn upload(&mut self, key: TileKey, tile: &TileImage, frame: u64, generation: u64) {
        match tile {
            TileImage::Rgba(d) => self.upload_rgba(key, d, frame, generation),
            TileImage::Channels(raw) => self.upload_raw(key, raw, frame, generation),
        }
    }

    /// The visible channels a tile's GPU planes lack, when it has planes
    /// and lacks some: the loader then reads only those, and
    /// [`TileRenderer::upload`] adds them to the planes already there.
    pub fn missing_channels(&self, key: &TileKey) -> Option<Vec<u32>> {
        let raw = self.tiles.get(key)?.raw.as_ref()?;
        let missing: Vec<u32> = (0..self.displays.len() as u32)
            .filter(|c| self.displays[*c as usize].visible && !raw.channels.contains(c))
            .collect();
        (!missing.is_empty() && raw.channels.len() + missing.len() <= MAX_GPU_CHANNELS)
            .then_some(missing)
    }

    fn upload_raw(&mut self, key: TileKey, raw: &RawTile, frame: u64, generation: u64) {
        self.frame = self.frame.max(frame);
        let (w, h) = (raw.width, raw.height);
        // Planes already on the GPU that this read adds to.
        let keep = self
            .tiles
            .get(&key)
            .and_then(|t| t.raw.as_ref())
            .filter(|r| {
                r.format == raw.format
                    && r.width == w
                    && r.height == h
                    && r.channels.len() + raw.channels.len() <= MAX_GPU_CHANNELS
            });
        let mut channels = keep.map_or_else(Vec::new, |r| r.channels.clone());
        let kept = channels.len();
        // The planes read that the tile does not have yet: (index in `raw`,
        // channel).
        let new: Vec<(usize, u32)> = raw
            .channels
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, c)| !channels.contains(c))
            .collect();
        channels.extend(new.iter().map(|(_, c)| *c));
        if keep.is_some() && new.is_empty() {
            return;
        }
        let generation = if covers(&channels, &self.displays) {
            generation.max(self.display_generation)
        } else if self.tiles.contains_key(&key)
            && (keep.is_none() || !shows_any(&channels, &self.displays))
        {
            // Nothing the screen needs: keep what is drawn until a read
            // with it arrives.
            return;
        } else {
            // Some of what the screen needs: draw it, and read the rest.
            generation.min(self.display_generation.saturating_sub(1))
        };
        let mips = 1 + w.max(h).max(1).ilog2();
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("patina_tile"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: mips,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let layers = gl_safe_layers(channels.len() as u32);
        let raw_texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("patina_tile_channels"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: layers,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: match raw.format {
                RawFormat::U16 => wgpu::TextureFormat::R16Uint,
                RawFormat::F32 => wgpu::TextureFormat::R32Float,
            },
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("patina_blend"),
            });
        if let Some(old) = keep {
            encoder.copy_texture_to_texture(
                old.texture.as_image_copy(),
                raw_texture.as_image_copy(),
                wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: kept as u32,
                },
            );
        }
        let plane = w as usize * h as usize * raw.format.bytes();
        for (layer, (i, _)) in new.iter().enumerate() {
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &raw_texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: 0,
                        z: (kept + layer) as u32,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &raw.data[i * plane..(i + 1) * plane],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(w * raw.format.bytes() as u32),
                    rows_per_image: Some(h),
                },
                wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
            );
        }
        let params = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("patina_blend_params"),
            size: PARAMS_SIZE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let raw_view = raw_texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let raw_bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("patina_blend_bind_group"),
            layout: match raw.format {
                RawFormat::U16 => &self.blend.u16_layout,
                RawFormat::F32 => &self.blend.f32_layout,
            },
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&raw_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: params.as_entire_binding(),
                },
            ],
        });
        let bind_group = self.draw_bind_group(&texture);
        let bytes = u64::from(w) * u64::from(h) * u64::from(layers) * raw.format.bytes() as u64;
        let mut tile = GpuTile {
            texture,
            bind_group,
            last_used: frame,
            generation,
            dirty: false,
            raw: Some(RawGpu {
                texture: raw_texture,
                width: w,
                height: h,
                channels,
                format: raw.format,
                params,
                bind_group: raw_bind_group,
                bytes,
            }),
        };
        blend_tile(
            &self.device,
            &self.queue,
            &self.blend,
            &mut encoder,
            &mut tile,
            &self.displays,
        );
        self.queue.submit([encoder.finish()]);
        self.blends += 1;
        if let Some(old) = self.tiles.insert(key, tile) {
            self.raw_bytes -= old.raw.map_or(0, |r| r.bytes);
        }
        self.raw_bytes += bytes;
        self.trim_raw(key);
    }

    /// Drop channel planes of the least recently drawn tiles (never `keep`)
    /// until they fit the budget. The tiles stay, blended as they are.
    fn trim_raw(&mut self, keep: TileKey) {
        if self.raw_bytes <= self.raw_budget {
            return;
        }
        let mut old: Vec<(u64, TileKey)> = self
            .tiles
            .iter()
            .filter(|(k, t)| **k != keep && t.raw.is_some())
            .map(|(k, t)| (t.last_used, *k))
            .collect();
        old.sort_unstable();
        for (_, k) in old {
            if self.raw_bytes <= self.raw_budget {
                break;
            }
            if let Some(t) = self.tiles.get_mut(&k)
                && let Some(r) = t.raw.take()
            {
                self.raw_bytes -= r.bytes;
                // Never blended with the current displays: read it again.
                if t.dirty {
                    t.dirty = false;
                    t.generation = 0;
                }
            }
        }
    }

    fn draw_bind_group(&self, texture: &wgpu::Texture) -> wgpu::BindGroup {
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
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
        })
    }

    /// Read back a tile's full-size RGBA pixels, for tests
    /// (waits for the GPU).
    #[cfg(test)]
    pub fn tile_pixels(&self, key: &TileKey) -> Option<Vec<u8>> {
        let t = self.tiles.get(key)?;
        let (w, h) = (t.texture.width(), t.texture.height());
        if !t.texture.usage().contains(wgpu::TextureUsages::COPY_SRC) {
            return None;
        }
        let row = (4 * w).div_ceil(256) * 256;
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("patina_tile_readback"),
            size: u64::from(row * h),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("patina_tile_readback"),
            });
        encoder.copy_texture_to_buffer(
            t.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit([encoder.finish()]);
        let slice = buf.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        self.device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
        let data = slice.get_mapped_range().ok()?;
        let mut out = Vec::with_capacity((4 * w * h) as usize);
        for y in 0..h as usize {
            let at = y * row as usize;
            out.extend_from_slice(&data[at..at + 4 * w as usize]);
        }
        Some(out)
    }

    fn upload_rgba(&mut self, key: TileKey, tile: &Decoded, frame: u64, generation: u64) {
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
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC,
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
        let bind_group = self.draw_bind_group(&texture);
        if let Some(old) = self.tiles.insert(
            key,
            GpuTile {
                texture,
                bind_group,
                last_used: frame,
                generation,
                raw: None,
                dirty: false,
            },
        ) {
            self.raw_bytes -= old.raw.map_or(0, |r| r.bytes);
        }
    }

    /// Tiles worth loading before they are needed, as many as `max` leaves
    /// room for beside the `shown` ones. Those already here are kept this
    /// frame as if drawn: dropped, they would be read again at once, and so
    /// on without end (#891).
    pub fn prefetch(
        &mut self,
        mut ahead: Vec<TileKey>,
        shown: usize,
        max: usize,
        frame: u64,
    ) -> Vec<TileKey> {
        ahead.truncate(max.saturating_sub(shown));
        for k in &ahead {
            if let Some(t) = self.tiles.get_mut(k) {
                t.last_used = frame;
            }
        }
        ahead
    }

    /// Hand the GPU what was uploaded and free what it is done with. Drawing
    /// a frame does that; without a window most frames are not drawn (#891).
    #[cfg(feature = "headless")]
    pub fn flush(&self) {
        self.queue.submit([]);
        if let Err(e) = self.device.poll(wgpu::PollType::Poll) {
            log::debug!("polling the GPU: {e}");
        }
    }

    /// Drop the least recently drawn tiles beyond `max`, never dropping
    /// one drawn this frame or for which `keep` is true.
    pub fn evict(&mut self, max: usize, keep: impl Fn(&TileKey) -> bool) {
        if self.tiles.len() <= max {
            return;
        }
        let mut old: Vec<(u64, TileKey)> = self
            .tiles
            .iter()
            .filter(|(k, t)| t.last_used < self.frame && !keep(k))
            .map(|(k, t)| (t.last_used, *k))
            .collect();
        old.sort_unstable();
        let excess = self.tiles.len() - max;
        for (_, k) in old.into_iter().take(excess) {
            if let Some(t) = self.tiles.remove(&k) {
                self.raw_bytes -= t.raw.map_or(0, |r| r.bytes);
            }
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

/// Encode the passes that blend `tile`'s channel layers with `displays`
/// into its RGBA texture, then build each mip from the one above.
fn blend_tile(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    p: &BlendPipelines,
    encoder: &mut wgpu::CommandEncoder,
    tile: &mut GpuTile,
    displays: &[ChannelDisplay],
) {
    let Some(raw) = &tile.raw else { return };
    queue.write_buffer(&raw.params, 0, &blend_params(&raw.channels, displays));
    let mips = tile.texture.mip_level_count();
    let level = |i: u32| {
        tile.texture.create_view(&wgpu::TextureViewDescriptor {
            base_mip_level: i,
            mip_level_count: Some(1),
            ..Default::default()
        })
    };
    let pass = |encoder: &mut wgpu::CommandEncoder,
                target: &wgpu::TextureView,
                pipeline: &wgpu::RenderPipeline,
                bg: &wgpu::BindGroup| {
        let mut rp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("patina_blend_pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        rp.set_pipeline(pipeline);
        rp.set_bind_group(0, bg, &[]);
        rp.draw(0..3, 0..1);
    };
    let pipeline = match raw.format {
        RawFormat::U16 => &p.u16_pipeline,
        RawFormat::F32 => &p.f32_pipeline,
    };
    let mut above = level(0);
    pass(encoder, &above, pipeline, &raw.bind_group);
    for i in 1..mips {
        let target = level(i);
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("patina_mip_down"),
            layout: &p.down_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&above),
            }],
        });
        pass(encoder, &target, &p.down_pipeline, &bg);
        above = target;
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
mod gpu_tests {
    //! The GPU blend against the CPU reference, on one device per test
    //! process (the `shared_gpu()` rule from `tests/common`).
    use std::sync::{Mutex, OnceLock};

    use patina_core::{ChannelDisplay, PixelType, TileKey, composite};

    use super::TileRenderer;
    use crate::decode::{RawTile, TileImage};

    fn renderer() -> std::sync::MutexGuard<'static, TileRenderer> {
        static GPU: OnceLock<Mutex<TileRenderer>> = OnceLock::new();
        let r = GPU.get_or_init(|| {
            let rs = egui_kittest::wgpu::create_render_state(
                egui_kittest::wgpu::default_wgpu_setup(),
                egui_wgpu::RendererOptions::PREDICTABLE,
            );
            Mutex::new(TileRenderer::new(&rs))
        });
        let mut g = r.lock().unwrap_or_else(|e| e.into_inner());
        g.clear();
        g.raw_budget = super::DEFAULT_RAW_BUDGET;
        g
    }

    fn key(col: u64) -> TileKey {
        TileKey {
            level: 0,
            col,
            row: 0,
        }
    }

    /// Deterministic noise planes covering the whole sample range.
    fn planes(t: PixelType, n: usize, w: u32, h: u32) -> Vec<Vec<u8>> {
        let px = (w * h) as usize;
        (0..n)
            .map(|c| {
                (0..px)
                    .flat_map(|i| {
                        let x = ((i * 2654435761 + c * 40503) % 65536) as u32;
                        match t {
                            PixelType::U8 => vec![(x >> 8) as u8],
                            PixelType::U16 => (x as u16).to_le_bytes().to_vec(),
                            PixelType::U32 => (x * 3).to_le_bytes().to_vec(),
                            PixelType::F32 => (x as f32 / 65535.0).to_le_bytes().to_vec(),
                        }
                    })
                    .collect()
            })
            .collect()
    }

    fn displays(t: PixelType) -> Vec<ChannelDisplay> {
        let m = match t {
            PixelType::U8 => 255.0,
            PixelType::U16 => 65535.0,
            PixelType::U32 => 196_605.0,
            PixelType::F32 => 1.0,
        };
        let d = |color, lo: f32, hi: f32, gamma, visible| ChannelDisplay {
            color,
            min: lo * m,
            max: hi * m,
            gamma,
            visible,
        };
        vec![
            d([0, 0, 255], 0.0, 1.0, 1.0, true),
            d([0, 255, 0], 0.1, 0.6, 0.5, true),
            d([255, 0, 0], 0.2, 0.9, 2.2, false),
            d([255, 224, 0], 0.05, 0.4, 1.0, true),
            d([0, 224, 224], 0.0, 0.3, 1.0, true),
        ]
    }

    fn max_diff(a: &[u8], b: &[u8]) -> u8 {
        assert_eq!(a.len(), b.len());
        a.iter()
            .zip(b)
            .map(|(x, y)| x.abs_diff(*y))
            .max()
            .unwrap_or(0)
    }

    #[test]
    fn gpu_blend_matches_cpu_composite() {
        let mut r = renderer();
        let (w, h) = (37, 23);
        for (i, t) in [
            PixelType::U8,
            PixelType::U16,
            PixelType::U32,
            PixelType::F32,
        ]
        .into_iter()
        .enumerate()
        {
            let ds = displays(t);
            r.set_displays(1, &ds);
            // Channel 4 is visible but not in this tile: it drops out, as it
            // does on the CPU.
            let channels = vec![0u32, 1, 2, 3];
            let p = planes(t, channels.len(), w, h);
            let raw = RawTile::new(w, h, t, channels.clone(), &p);
            r.upload(key(i as u64), &TileImage::Channels(raw), 0, 1);
            let gpu = r.tile_pixels(&key(i as u64)).expect("readback");
            let cpu = composite(t, &channels, &p, (w * h) as usize, &ds);
            assert!(
                max_diff(&gpu, &cpu) <= 1,
                "{t:?}: off by {}",
                max_diff(&gpu, &cpu)
            );
        }
    }

    #[test]
    fn display_changes_reblend_without_reading() {
        let mut r = renderer();
        let (w, h) = (64, 64);
        let t = PixelType::U16;
        let mut ds = displays(t);
        ds[4].visible = false;
        r.set_displays(1, &ds);
        let channels = vec![0u32, 1, 2, 3];
        let p = planes(t, 4, w, h);
        r.upload(
            key(0),
            &TileImage::Channels(RawTile::new(w, h, t, channels.clone(), &p)),
            0,
            1,
        );
        assert!(r.is_current(&key(0), 1));
        let before = r.blends();

        // New colour, range and gamma, and a hidden layer shown: re-blended
        // on the GPU, still current, pixels follow.
        ds[0].color = [255, 0, 255];
        ds[1].max /= 2.0;
        ds[3].gamma = 0.4;
        ds[2].visible = true;
        r.set_displays(2, &ds);
        assert_eq!(r.blends(), before + 1);
        assert!(r.is_current(&key(0), 2));
        let gpu = r.tile_pixels(&key(0)).unwrap();
        let cpu = composite(t, &channels, &p, (w * h) as usize, &ds);
        assert!(max_diff(&gpu, &cpu) <= 1);

        // A channel the tile does not hold: only that one is read again.
        ds[4].visible = true;
        r.set_displays(3, &ds);
        assert!(!r.is_current(&key(0), 3));
        assert_eq!(r.missing_channels(&key(0)), Some(vec![4]));
        // An in-flight read from before the change still lands, but only a
        // read with every visible channel counts as current.
        r.upload(
            key(0),
            &TileImage::Channels(RawTile::new(w, h, t, channels.clone(), &p)),
            1,
            2,
        );
        assert!(!r.is_current(&key(0), 3));
        let all = vec![0u32, 1, 2, 3, 4];
        let p5 = planes(t, 5, w, h);
        r.upload(
            key(0),
            &TileImage::Channels(RawTile::new(w, h, t, all.clone(), &p5)),
            2,
            2,
        );
        assert!(r.is_current(&key(0), 3));
        let gpu = r.tile_pixels(&key(0)).unwrap();
        let cpu = composite(t, &all, &p5, (w * h) as usize, &ds);
        assert!(max_diff(&gpu, &cpu) <= 1);

        // The same through a partial read of channel 4 merged with the
        // planes already there.
        r.clear();
        r.set_displays(3, &ds);
        let mut ds4 = ds.clone();
        ds4[4].visible = false;
        r.set_displays(4, &ds4);
        r.upload(
            key(0),
            &TileImage::Channels(RawTile::new(w, h, t, channels.clone(), &p)),
            3,
            4,
        );
        r.set_displays(5, &ds);
        assert_eq!(r.missing_channels(&key(0)), Some(vec![4]));
        r.upload(
            key(0),
            &TileImage::Channels(RawTile::new(w, h, t, vec![4], &p5[4..])),
            4,
            5,
        );
        assert!(r.is_current(&key(0), 5));
        assert_eq!(r.missing_channels(&key(0)), None);
        let gpu = r.tile_pixels(&key(0)).unwrap();
        assert!(max_diff(&gpu, &cpu) <= 1);
    }

    /// Switching to another group of channels changes the picture at once,
    /// with the channels the tile holds, and reads that arrive for a group
    /// already switched away from are kept rather than thrown away.
    #[test]
    fn switching_channel_groups_draws_what_is_there() {
        let mut r = renderer();
        let (w, h) = (32, 32);
        let t = PixelType::U16;
        let p = planes(t, 5, w, h);
        let n = (w * h) as usize;
        let group = |on: &[usize]| {
            let mut ds = displays(t);
            for (i, d) in ds.iter_mut().enumerate() {
                d.visible = on.contains(&i);
            }
            ds
        };
        let read = |chs: &[u32]| {
            let ps: Vec<Vec<u8>> = chs.iter().map(|c| p[*c as usize].clone()).collect();
            TileImage::Channels(RawTile::new(w, h, t, chs.to_vec(), &ps))
        };
        let shows = |r: &TileRenderer, chs: &[u32], ds: &[ChannelDisplay]| {
            let ps: Vec<Vec<u8>> = chs.iter().map(|c| p[*c as usize].clone()).collect();
            let gpu = r.tile_pixels(&key(0)).unwrap();
            max_diff(&gpu, &composite(t, chs, &ps, n, ds)) <= 1
        };

        let a = group(&[0, 1]);
        r.set_displays(1, &a);
        r.upload(key(0), &read(&[0, 1]), 0, 1);
        assert!(shows(&r, &[0, 1], &a));

        // Group B shares channel 0: drawn alone at once, 2 still to read.
        let b = group(&[0, 2]);
        r.set_displays(2, &b);
        assert!(shows(&r, &[0], &b));
        assert!(!r.is_current(&key(0), 2));
        assert_eq!(r.missing_channels(&key(0)), Some(vec![2]));

        // On to group C before B's read lands. B's plane is kept, the tile
        // still lacks 3 and 4.
        let c = group(&[0, 3, 4]);
        r.set_displays(3, &c);
        r.upload(key(0), &read(&[2]), 1, 2);
        assert!(shows(&r, &[0], &c));
        assert!(!r.is_current(&key(0), 3));
        assert_eq!(r.missing_channels(&key(0)), Some(vec![3, 4]));

        // One of C's channels is drawn as it lands; a read that repeats a
        // plane already there adds only the other.
        r.upload(key(0), &read(&[3]), 2, 3);
        assert!(shows(&r, &[0, 3], &c));
        assert!(!r.is_current(&key(0), 3));
        r.upload(key(0), &read(&[3, 4]), 3, 3);
        assert!(shows(&r, &[0, 3, 4], &c));
        assert!(r.is_current(&key(0), 3));

        // Back to B: everything is there, nothing to read.
        r.set_displays(4, &b);
        assert!(r.is_current(&key(0), 4));
        assert!(shows(&r, &[0, 2], &b));
    }

    /// A tile with none of the channels switched to keeps its picture until
    /// one arrives, rather than go black.
    #[test]
    fn a_tile_with_no_visible_channel_keeps_its_picture() {
        let mut r = renderer();
        let (w, h) = (16, 16);
        let t = PixelType::U16;
        let p = planes(t, 5, w, h);
        let mut ds = displays(t);
        for (i, d) in ds.iter_mut().enumerate() {
            d.visible = i < 2;
        }
        r.set_displays(1, &ds);
        let raw = RawTile::new(w, h, t, vec![0, 1], &p[..2]);
        r.upload(key(0), &TileImage::Channels(raw), 0, 1);
        let before = r.tile_pixels(&key(0)).unwrap();
        for (i, d) in ds.iter_mut().enumerate() {
            d.visible = i == 4;
        }
        r.set_displays(2, &ds);
        assert_eq!(r.tile_pixels(&key(0)).unwrap(), before);
        assert_eq!(r.missing_channels(&key(0)), Some(vec![4]));
        let raw = RawTile::new(w, h, t, vec![4], &p[4..]);
        r.upload(key(0), &TileImage::Channels(raw), 1, 2);
        assert!(r.is_current(&key(0), 2));
        assert_ne!(r.tile_pixels(&key(0)).unwrap(), before);
    }

    #[test]
    fn channel_planes_beyond_the_budget_are_dropped() {
        let mut r = renderer();
        let (w, h) = (32, 32);
        let t = PixelType::U16;
        let ds = displays(t);
        r.set_displays(1, &ds);
        let one = (w * h * 2 * 5) as u64;
        r.raw_budget = one * 2;
        for i in 0..3 {
            let raw = RawTile::new(w, h, t, vec![0, 1, 2, 3, 4], &planes(t, 5, w, h));
            r.upload(key(i), &TileImage::Channels(raw), i, 1);
        }
        assert_eq!(r.raw_bytes(), one * 2);
        // The least recently drawn tile kept only its RGBA, so a display
        // change leaves it stale and the other two current.
        let mut ds2 = ds.clone();
        ds2[0].color = [255, 255, 255];
        r.set_displays(2, &ds2);
        assert!(!r.is_current(&key(0), 2));
        assert!(r.is_current(&key(1), 2) && r.is_current(&key(2), 2));
        assert_eq!(r.len(), 3);
    }

    #[test]
    fn tiles_off_screen_reblend_when_drawn() {
        let mut r = renderer();
        let (w, h) = (16, 16);
        let t = PixelType::U16;
        let mut ds = displays(t);
        r.set_displays(1, &ds);
        let ch = vec![0u32, 1, 2, 3, 4];
        let p = planes(t, 5, w, h);
        for i in 0..2 {
            let raw = RawTile::new(w, h, t, ch.clone(), &p);
            r.upload(key(i), &TileImage::Channels(raw), 0, 1);
        }
        // Tile 1 is drawn in frames 1 to 5, tile 0 is not.
        for f in 1..=5 {
            r.touch(&key(1), f);
        }
        let before = r.blends();
        ds[0].color = [255, 255, 255];
        r.set_displays(2, &ds);
        assert_eq!(r.blends(), before + 1, "only the tile on screen");
        assert!(r.is_current(&key(0), 2) && r.is_current(&key(1), 2));
        r.touch(&key(0), 6);
        assert_eq!(r.blends(), before + 2);
        let gpu = r.tile_pixels(&key(0)).unwrap();
        let cpu = composite(t, &ch, &p, (w * h) as usize, &ds);
        assert!(max_diff(&gpu, &cpu) <= 1);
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

/// Array layers for a channel texture that the GL backend (WebGL in the
/// browser) reads as a 2D array. wgpu-hal's GL backend fixes a texture's
/// view dimension when it is created, from its layer count alone: 1 layer
/// is a plain 2D texture, 6 a cube map and a multiple of 6 a cube array, so
/// such counts are padded with unused layers.
fn gl_safe_layers(channels: u32) -> u32 {
    let mut n = channels.max(2);
    while n == 6 || (n > 6 && n.is_multiple_of(6)) {
        n += 1;
    }
    n
}

#[cfg(test)]
mod layer_tests {
    #[test]
    fn layer_counts_avoid_gl_cube_heuristics() {
        let got: Vec<u32> = [0, 1, 2, 5, 6, 7, 12, 13, 18]
            .map(super::gl_safe_layers)
            .to_vec();
        assert_eq!(got, [2, 2, 2, 5, 7, 7, 13, 13, 19]);
    }
}

//! The networks on a graphics card, through wgpu: Vulkan on Linux and
//! Windows, Metal on a Mac.
//!
//! A map is kept four channels to a value, so that a card's vectors hold what
//! belongs together, and with a rim of zeros one voxel wide, so that a
//! convolution reads past the edge without asking where it is. Values are
//! kept in 16 bits where the card can, as nnU-Net does, and added up in 32.
//!
//! Every program is written for the sizes it runs on, and kept.

mod scan;
mod winograd;

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex, PoisonError};

use half::f16;
use wgpu::util::DeviceExt;

use crate::net::{Layer, Machine, Net, Processor, Up, both, numbers};
use crate::ops::{Map, Winograd};

/// Voxels along a row, and rows, that one thread works out together in a
/// plain convolution. This and the numbers below are the fastest of those
/// tried on an NVIDIA L4 on 27 December 2026.
const TILE: [usize; 2] = [2, 1];
/// Threads in a group there, along columns, rows and slices.
const GROUP: [usize; 3] = [8, 4, 2];

/// How a card is made to work. Tests try other ways than the default.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Tuning {
    tile: [usize; 2],
    /// Use Winograd's method where it can be.
    winograd: bool,
    /// Maps are kept in 16 bits, if the card can.
    half: bool,
    /// Multiplications in one piece of work. A card that also draws the
    /// screen has to get a turn in between.
    piece: f64,
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            tile: TILE,
            winograd: true,
            half: true,
            piece: 2e10,
        }
    }
}

/// A graphics card, open.
pub struct Card {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pub name: String,
    tuning: Tuning,
    programs: Mutex<HashMap<String, wgpu::ComputePipeline>>,
    /// Buffers of maps no longer needed, by their channels and size. Only the
    /// inside of a map is ever written, so its rim stays zero for the next.
    spare: Spare,
    /// Where Winograd's method works, kept for the next layer.
    room: Mutex<[Option<wgpu::Buffer>; 2]>,
    failed: Arc<Mutex<Option<String>>>,
    /// Most threads in a group, and bytes they can share.
    threads: usize,
    group_bytes: usize,
}

type Shape = (usize, [usize; 3]);
type Spare = Arc<Mutex<HashMap<Shape, Vec<wgpu::Buffer>>>>;

/// A map on the card.
pub struct CardMap {
    channels: usize,
    size: [usize; 3],
    /// Some until it is dropped.
    buffer: Option<wgpu::Buffer>,
    spare: Spare,
}

impl CardMap {
    fn buffer(&self) -> &wgpu::Buffer {
        self.buffer.as_ref().expect("taken only when dropped")
    }

    fn fours(&self) -> usize {
        self.channels.div_ceil(4)
    }
}

impl Drop for CardMap {
    fn drop(&mut self) {
        if let Some(b) = self.buffer.take() {
            let mut spare = self.spare.lock().unwrap_or_else(PoisonError::into_inner);
            spare.entry((self.channels, self.size)).or_default().push(b);
        }
    }
}

struct Weighed {
    /// Turned for Winograd's method, if so; which way depends on the map.
    weight: wgpu::Buffer,
    way: Option<&'static Winograd>,
    bias: wgpu::Buffer,
    /// What the normalised channels are multiplied by, then what is added.
    norm: wgpu::Buffer,
}

/// A network with its weights on a card.
pub struct OnCard<'a> {
    card: &'a Card,
    layers: Vec<Weighed>,
    ups: Vec<[wgpu::Buffer; 2]>,
}

fn round_up(n: usize, to: usize) -> u32 {
    u32::try_from(n.div_ceil(to)).unwrap_or(u32::MAX)
}

/// How a shader finds a voxel of a map with its rim: `name(c, z, y, x)`, all
/// but c counted from the rim.
fn index(name: &str, [d, h, w]: [usize; 3]) -> String {
    format!(
        "fn {name}(c: u32, z: u32, y: u32, x: u32) -> u32 {{
  return (((c * {}u + z) * {}u) + y) * {}u + x;
}}\n",
        d + 2,
        h + 2,
        w + 2
    )
}

impl Card {
    /// Open the fastest card of this computer.
    pub fn open() -> Result<Self, String> {
        let card = Self::open_as(false, Tuning::default())?;
        card.try_out()?;
        Ok(card)
    }

    /// `software` also takes a driver that only imitates a card, which is
    /// slower than [`crate::net::Processor`] and there for tests.
    fn open_as(software: bool, tuning: Tuning) -> Result<Self, String> {
        let mut about = wgpu::InstanceDescriptor::new_without_display_handle();
        about.backends = wgpu::Backends::VULKAN | wgpu::Backends::METAL;
        let instance = wgpu::Instance::new(about);
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .map_err(|e| format!("no graphics card: {e}"))?;
        let info = adapter.get_info();
        if info.device_type == wgpu::DeviceType::Cpu && !software {
            return Err(format!("no graphics card, only {}", info.name));
        }
        let half = tuning.half && adapter.features().contains(wgpu::Features::SHADER_F16);
        let limits = adapter.limits();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: None,
            required_features: if half {
                wgpu::Features::SHADER_F16 | wgpu::Features::IMMEDIATES
            } else {
                wgpu::Features::IMMEDIATES
            },
            required_limits: limits.clone(),
            ..Default::default()
        }))
        .map_err(|e| format!("{}: {e}", info.name))?;
        let failed = Arc::new(Mutex::new(None));
        let at = failed.clone();
        device.on_uncaptured_error(Arc::new(move |e: wgpu::Error| {
            let mut at = at.lock().unwrap_or_else(PoisonError::into_inner);
            at.get_or_insert(e.to_string());
        }));
        Ok(Self {
            device,
            queue,
            name: info.name,
            tuning: Tuning { half, ..tuning },
            programs: Mutex::default(),
            spare: Spare::default(),
            room: Mutex::default(),
            failed,
            threads: limits.max_compute_invocations_per_workgroup.min(256) as usize,
            group_bytes: limits.max_compute_workgroup_storage_size as usize,
        })
    }

    fn check(&self) -> Result<(), String> {
        let failed = self.failed.lock().unwrap_or_else(PoisonError::into_inner);
        match &*failed {
            Some(e) => Err(format!("{}: {e}", self.name)),
            None => Ok(()),
        }
    }

    fn map(&self, channels: usize, size: [usize; 3]) -> CardMap {
        let mut spare = self.spare.lock().unwrap_or_else(PoisonError::into_inner);
        let was = spare.get_mut(&(channels, size)).and_then(Vec::pop);
        let buffer = was.unwrap_or_else(|| {
            let values: usize = size.iter().map(|n| n + 2).product();
            let bytes = channels.div_ceil(4) * values * if self.tuning.half { 8 } else { 16 };
            self.empty(bytes as u64, wgpu::BufferUsages::STORAGE)
        });
        CardMap {
            channels,
            size,
            buffer: Some(buffer),
            spare: self.spare.clone(),
        }
    }

    fn empty(&self, size: u64, usage: wgpu::BufferUsages) -> wgpu::Buffer {
        self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size,
            usage,
            mapped_at_creation: false,
        })
    }

    fn filled(&self, contents: &[u8]) -> wgpu::Buffer {
        self.device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents,
                usage: wgpu::BufferUsages::STORAGE,
            })
    }

    fn numbers(&self, values: &[f32]) -> wgpu::Buffer {
        let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        self.filled(&bytes)
    }

    /// Values in the precision maps are kept in.
    fn stored(&self, values: &[f32]) -> wgpu::Buffer {
        if !self.tuning.half {
            return self.numbers(values);
        }
        let halves = values.iter().map(|v| f16::from_f32(*v));
        let bytes: Vec<u8> = halves.flat_map(|v| v.to_le_bytes()).collect();
        self.filled(&bytes)
    }

    /// The first lines of a shader: `S` is how values are kept.
    fn head(&self) -> String {
        if self.tuning.half {
            "enable f16;\nalias S = f16;\n".into()
        } else {
            "alias S = f32;\n".into()
        }
    }

    /// Run `source` with `buffers` as its bindings, in order, on `groups`
    /// groups. `pieces` splits them along the last direction: the shader then
    /// has one more binding, a vec4<u32> with the first group's place.
    fn run(
        &self,
        source: String,
        buffers: &[&wgpu::Buffer],
        groups: [u32; 3],
        pieces: Option<u32>,
    ) {
        let each = pieces.map_or(groups[2], |n| groups[2].div_ceil(n.max(1)).max(1));
        let mut from = 0;
        while from < groups[2] {
            let here = [groups[0], groups[1], each.min(groups[2] - from)];
            self.piece(&source, buffers, here, pieces.map(|_| from));
            from += each;
        }
    }

    /// `source`, ready to run.
    fn program(&self, source: &str) -> wgpu::ComputePipeline {
        let mut programs = self.programs.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(program) = programs.get(source) {
            return program.clone();
        }
        let module = self
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: None,
                source: wgpu::ShaderSource::Wgsl(source.into()),
            });
        let program = self
            .device
            .create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: None,
                layout: None,
                module: &module,
                entry_point: None,
                // Every shader here fills what its threads share before it
                // reads it.
                compilation_options: wgpu::PipelineCompilationOptions {
                    zero_initialize_workgroup_memory: false,
                    ..Default::default()
                },
                cache: None,
            });
        programs.insert(source.to_owned(), program.clone());
        program
    }

    /// `buffers` as the bindings of `program`, in order.
    fn bind(&self, program: &wgpu::ComputePipeline, buffers: &[&wgpu::Buffer]) -> wgpu::BindGroup {
        let entries: Vec<_> = buffers
            .iter()
            .zip(0..)
            .map(|(b, binding)| wgpu::BindGroupEntry {
                binding,
                resource: b.as_entire_binding(),
            })
            .collect();
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &program.get_bind_group_layout(0),
            entries: &entries,
        })
    }

    /// Two buffers of at least these sizes, with whatever is in them.
    fn room(&self, sizes: [u64; 2]) -> [wgpu::Buffer; 2] {
        let mut room = self.room.lock().unwrap_or_else(PoisonError::into_inner);
        std::array::from_fn(|i| match &room[i] {
            Some(b) if b.size() >= sizes[i] => b.clone(),
            _ => {
                let b = self.empty(sizes[i], wgpu::BufferUsages::STORAGE);
                room[i].insert(b).clone()
            }
        })
    }

    /// One piece of work; `first` is for the shader's last binding.
    fn piece(
        &self,
        source: &str,
        buffers: &[&wgpu::Buffer],
        groups: [u32; 3],
        first: Option<u32>,
    ) -> wgpu::SubmissionIndex {
        let program = self.program(source);
        let first = first.map(|first| {
            let bytes = [first, 0, 0, 0].into_iter().flat_map(|v| v.to_le_bytes());
            self.device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: None,
                    contents: &bytes.collect::<Vec<u8>>(),
                    usage: wgpu::BufferUsages::UNIFORM,
                })
        });
        let all: Vec<_> = buffers.iter().copied().chain(&first).collect();
        let group = self.bind(&program, &all);
        let mut work = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = work.begin_compute_pass(&Default::default());
            pass.set_pipeline(&program);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(groups[0], groups[1], groups[2]);
        }
        self.queue.submit([work.finish()])
    }

    /// Start copying the first `size` bytes of `from` to where the processor
    /// can read them, once [`Card::wait`] is over.
    fn fetch(&self, from: &wgpu::Buffer, size: u64) -> wgpu::Buffer {
        let to = self.empty(
            size,
            wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        );
        let mut work = self.device.create_command_encoder(&Default::default());
        work.copy_buffer_to_buffer(from, 0, &to, 0, size);
        self.queue.submit([work.finish()]);
        to.map_async(wgpu::MapMode::Read, .., |_| ());
        to
    }

    /// Wait until the card has done all it was given, or all up to `work`.
    fn wait(&self, work: Option<wgpu::SubmissionIndex>) -> Result<(), String> {
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: work,
                timeout: None,
            })
            .map_err(|e| format!("{}: {e}", self.name))?;
        self.check()
    }

    /// Put a map of one channel on the card.
    fn put(&self, map: &Map) -> CardMap {
        assert_eq!(map.channels, 1);
        let out = self.map(1, map.size);
        let [d, h, w] = map.size;
        let source = format!(
            "{}{}@group(0) @binding(0) var<storage, read> values: array<f32>;
@group(0) @binding(1) var<storage, read_write> out: array<vec4<S>>;
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {{
  if id.x >= {w}u {{ return; }}
  let v = values[(id.z * {h}u + id.y) * {w}u + id.x];
  out[at(0u, id.z + 1u, id.y + 1u, id.x + 1u)] = vec4<S>(S(v), S(), S(), S());
}}",
            self.head(),
            index("at", map.size)
        );
        let values = self.numbers(&map.values);
        self.run(
            source,
            &[&values, out.buffer()],
            [round_up(w, 64), h as u32, d as u32],
            None,
        );
        out
    }

    /// Bring a map back from the self.
    fn get(&self, map: &CardMap) -> Result<Map, String> {
        let [d, h, w] = map.size;
        let n = map.channels.next_multiple_of(4) * d * h * w;
        let source = format!(
            "{}{}@group(0) @binding(0) var<storage, read> map: array<vec4<S>>;
@group(0) @binding(1) var<storage, read_write> out: array<f32>;
@compute @workgroup_size(1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {{
  let v = vec4<f32>(map[at(id.z / {d}u, id.z % {d}u + 1u, id.y + 1u, id.x + 1u)]);
  for (var k = 0u; k < 4u; k++) {{
    let c = id.z / {d}u * 4u + k;
    out[((c * {d}u + id.z % {d}u) * {h}u + id.y) * {w}u + id.x] = v[k];
  }}
}}",
            self.head(),
            index("at", map.size)
        );
        let bytes = (n * 4) as u64;
        let usage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC;
        let out = self.empty(bytes, usage);
        let groups = [w as u32, h as u32, (map.fours() * d) as u32];
        self.piece(&source, &[map.buffer(), &out], groups, None);
        let here = self.fetch(&out, bytes);
        self.wait(None)?;
        let view = here.get_mapped_range(..).map_err(|e| e.to_string())?;
        let (values, _) = view.as_chunks::<4>();
        let values = values.iter().map(|b| f32::from_le_bytes(*b));
        Ok(Map::new(
            map.channels,
            map.size,
            values.take(map.channels * d * h * w).collect(),
        ))
    }

    /// Run two small networks on the card and on the processor, and compare.
    /// A card or a driver that calculates wrongly says nothing about it, and
    /// wrong outlines can look right.
    fn try_out(&self) -> Result<(), String> {
        let size = [20, 22, 26];
        let block = Map::new(1, size, numbers(size.iter().product(), 3));
        for net in both() {
            let on = OnCard::new(self, &net, size)?;
            let never = || false;
            let here = net.features(&on, self.put(&block), &never);
            let right = net.features(&Processor, block.clone(), &never);
            let (Some(here), Some(right)) = (here, right) else {
                continue;
            };
            let far = furthest(&self.get(&here)?, &right);
            if far > if self.tuning.half { 5e-2 } else { 1e-3 } {
                return Err(format!("{} gives wrong numbers (off by {far})", self.name));
            }
        }
        Ok(())
    }

    /// Weights for a shader: for every four outputs, every four inputs and
    /// every place in the kernel, a matrix from those inputs to those
    /// outputs. `of(output, input, place)` is one weight.
    fn matrices(
        &self,
        [outputs, inputs, places]: [usize; 3],
        of: impl Fn(usize, usize, usize) -> f32,
    ) -> wgpu::Buffer {
        let mut out = Vec::new();
        for o in (0..outputs).step_by(4) {
            for i in (0..inputs).step_by(4) {
                for p in 0..places {
                    for i in i..i + 4 {
                        for o in o..o + 4 {
                            out.push(if o < outputs && i < inputs {
                                of(o, i, p)
                            } else {
                                0.0
                            });
                        }
                    }
                }
            }
        }
        self.stored(&out)
    }

    fn convolve(&self, maps: &[&CardMap], layer: &Layer, w: &Weighed, stride: usize) -> CardMap {
        let from = maps[0].size;
        let size = from.map(|n| n.div_ceil(stride));
        let k = layer.conv.kernel;
        let out = self.map(layer.conv.outputs, size);
        if let Some(way) = w.way {
            self.winograd(way, maps, &out, &w.weight, &w.bias);
            return out;
        }
        // The rim must stay zero, so tiles have to fit.
        let fit = |want: usize, n: usize| (1..=want).rev().find(|t| n.is_multiple_of(*t));
        let tile = [
            fit(self.tuning.tile[0], size[2]).unwrap_or(1),
            fit(self.tuning.tile[1], size[1]).unwrap_or(1),
        ];
        let source = self.convolution(maps, size, k, stride, tile);
        let [gx, gy, gz] = GROUP;
        let products = (layer.conv.outputs * layer.conv.inputs * k * k * k) as f64
            * size.iter().product::<usize>() as f64;
        let mut buffers: Vec<&wgpu::Buffer> = maps.iter().map(|m| m.buffer()).collect();
        buffers.extend([&w.weight, &w.bias, out.buffer()]);
        self.run(
            source,
            &buffers,
            [
                round_up(size[2], tile[0] * gx),
                round_up(size[1], tile[1] * gy),
                round_up(out.fours() * size[0], gz),
            ],
            Some((products / self.tuning.piece).ceil() as u32),
        );
        out
    }

    fn convolution(
        &self,
        maps: &[&CardMap],
        size: [usize; 3],
        k: usize,
        stride: usize,
        [across, down]: [usize; 2],
    ) -> String {
        let from = maps[0].size;
        let [gx, gy, gz] = GROUP;
        let mut s = self.head();
        s += &index("read_at", from);
        s += &index("write_at", size);
        for i in 0..maps.len() {
            let _ = writeln!(
                s,
                "@group(0) @binding({i}) var<storage, read> map{i}: array<vec4<S>>;"
            );
        }
        let n = maps.len();
        let inputs: usize = maps.iter().map(|m| m.fours()).sum();
        let places = k * k * k;
        let fours_deep = size[0];
        let _ = write!(
            s,
            "@group(0) @binding({n}) var<storage, read> weights: array<mat4x4<S>>;
@group(0) @binding({}) var<storage, read> bias: array<vec4<f32>>;
@group(0) @binding({}) var<storage, read_write> out: array<vec4<S>>;
@group(0) @binding({}) var<uniform> first: vec4<u32>;
@compute @workgroup_size({gx}, {gy}, {gz})
fn main(@builtin(global_invocation_id) id: vec3<u32>) {{
  let x = id.x * {across}u;
  let y = id.y * {down}u;
  let deep = id.z + first.x * {gz}u;
  let c = deep / {fours_deep}u;
  let z = deep % {fours_deep}u;
  if x >= {}u || y >= {}u || deep >= arrayLength(&bias) * {fours_deep}u {{ return; }}
",
            n + 1,
            n + 2,
            n + 3,
            size[2],
            size[1]
        );
        for r in 0..down {
            for t in 0..across {
                let _ = writeln!(s, "  var s{r}{t} = bias[c];");
            }
        }
        let corner = 1 - k / 2;
        let rows = (down - 1) * stride + k;
        let cols = (across - 1) * stride + k;
        let mut before = 0;
        for (m, map) in maps.iter().enumerate() {
            let _ = writeln!(s, "  for (var i = 0u; i < {}u; i++) {{", map.fours());
            let _ = writeln!(
                s,
                "    let w = (c * {inputs}u + i + {before}u) * {places}u;
    let a = read_at(i, z * {stride}u + {corner}u, y * {stride}u + {corner}u, x * {stride}u + {corner}u);"
            );
            before += map.fours();
            for kz in 0..k {
                s += "    {\n";
                for p in 0..k * k {
                    let _ = writeln!(
                        s,
                        "      let m{p} = mat4x4<f32>(weights[w + {}u]);",
                        kz * k * k + p
                    );
                }
                for iy in 0..rows {
                    s += "      {\n";
                    let row = (kz * (from[1] + 2) + iy) * (from[2] + 2);
                    for ix in 0..cols {
                        // A stride can leave a column nobody reads.
                        if (0..across).any(|t| (t * stride..t * stride + k).contains(&ix)) {
                            let _ = writeln!(
                                s,
                                "        let v{ix} = vec4<f32>(map{m}[a + {}u]);",
                                row + ix
                            );
                        }
                    }
                    for r in 0..down {
                        if !(r * stride..r * stride + k).contains(&iy) {
                            continue;
                        }
                        let ky = iy - r * stride;
                        for t in 0..across {
                            for kx in 0..k {
                                let _ = writeln!(
                                    s,
                                    "        s{r}{t} += m{} * v{};",
                                    ky * k + kx,
                                    t * stride + kx
                                );
                            }
                        }
                    }
                    s += "      }\n";
                }
                s += "    }\n";
            }
            s += "  }\n";
        }
        s += "  let o = write_at(c, z + 1u, y + 1u, x + 1u);\n";
        for r in 0..down {
            for t in 0..across {
                let _ = writeln!(
                    s,
                    "  out[o + {}u] = vec4<S>(s{r}{t});",
                    r * (size[2] + 2) + t
                );
            }
        }
        s += "}\n";
        s
    }

    /// Bring every channel to a mean of 0 and a variance of 1, scale and
    /// shift it, add `beside`, and shrink values below 0 if `leaky`.
    fn normalise(&self, map: &CardMap, norm: &wgpu::Buffer, beside: Option<&CardMap>, leaky: bool) {
        let [d, h, w] = map.size;
        let fours = map.fours();
        // The sum and the sum of squares: of rows, then of slices, then of
        // channels, so that no sum has many terms.
        let sums = |n: usize| self.empty((n * 32) as u64, wgpu::BufferUsages::STORAGE);
        let (of_rows, of_slices, of_channels) = (sums(fours * d * h), sums(fours * d), sums(fours));
        let rows = format!(
            "{}{}@group(0) @binding(0) var<storage, read> map: array<vec4<S>>;
@group(0) @binding(1) var<storage, read_write> out: array<array<vec4<f32>, 2>>;
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {{
  if id.x >= {h}u {{ return; }}
  let first = at(id.z, id.y + 1u, id.x + 1u, 1u);
  var sum = vec4<f32>();
  var squares = vec4<f32>();
  for (var x = 0u; x < {w}u; x++) {{
    let v = vec4<f32>(map[first + x]);
    sum += v;
    squares += v * v;
  }}
  out[(id.z * {d}u + id.y) * {h}u + id.x] = array(sum, squares);
}}",
            self.head(),
            index("at", map.size)
        );
        self.run(
            rows,
            &[map.buffer(), &of_rows],
            [round_up(h, 64), d as u32, fours as u32],
            None,
        );
        for (from, to, each, n) in [
            (&of_rows, &of_slices, h, fours * d),
            (&of_slices, &of_channels, d, fours),
        ] {
            let sum = format!(
                "@group(0) @binding(0) var<storage, read> parts: array<array<vec4<f32>, 2>>;
@group(0) @binding(1) var<storage, read_write> out: array<array<vec4<f32>, 2>>;
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {{
  if id.x >= {n}u {{ return; }}
  var sum = array<vec4<f32>, 2>();
  for (var i = 0u; i < {each}u; i++) {{
    sum[0] += parts[id.x * {each}u + i][0];
    sum[1] += parts[id.x * {each}u + i][1];
  }}
  out[id.x] = sum;
}}"
            );
            self.run(sum, &[from, to], [round_up(n, 64), 1, 1], None);
        }
        let mut s = self.head() + &index("at", map.size);
        if beside.is_some() {
            s += "@group(0) @binding(3) var<storage, read> beside: array<vec4<S>>;\n";
        }
        let _ = write!(
            s,
            "@group(0) @binding(0) var<storage, read_write> map: array<vec4<S>>;
@group(0) @binding(1) var<storage, read> sums: array<array<vec4<f32>, 2>>;
@group(0) @binding(2) var<storage, read> norm: array<array<vec4<f32>, 2>>;
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {{
  if id.x >= {w}u || id.y >= {h}u {{ return; }}
  let c = id.z / {d}u;
  let mean = sums[c][0] / {n}.0;
  let variance = sums[c][1] / {n}.0 - mean * mean;
  let scale = norm[c][0] * inverseSqrt(max(variance, vec4<f32>()) + 1e-5);
  let i = at(c, id.z % {d}u + 1u, id.y + 1u, id.x + 1u);
  var v = (vec4<f32>(map[i]) - mean) * scale + norm[c][1];
{}{}  map[i] = vec4<S>(v);
}}",
            if beside.is_some() {
                "  v += vec4<f32>(beside[i]);\n"
            } else {
                ""
            },
            if leaky {
                "  v = select(v * 0.01, v, v >= vec4<f32>());\n"
            } else {
                ""
            },
            n = d * h * w,
        );
        let mut buffers = vec![map.buffer(), &of_channels, norm];
        buffers.extend(beside.map(CardMap::buffer));
        self.run(
            s,
            &buffers,
            [round_up(w, 64), h as u32, (fours * d) as u32],
            None,
        );
    }
}

/// The largest difference; not a number counts as one.
fn furthest(a: &Map, b: &Map) -> f32 {
    assert_eq!((a.channels, a.size), (b.channels, b.size));
    let far = a.values.iter().zip(&b.values).map(|(a, b)| (a - b).abs());
    far.fold(
        0.0,
        |m, d| {
            if d.is_nan() { f32::INFINITY } else { m.max(d) }
        },
    )
}

impl<'a> OnCard<'a> {
    /// Put the weights of `net` on `card`.
    /// `block` is the size of the maps it will be given.
    pub fn new(card: &'a Card, net: &Net, block: [usize; 3]) -> Result<Self, String> {
        // What comes up is followed by another map, which has to start at a
        // vector of its own.
        if net.ups().iter().any(|u| !u.outputs.is_multiple_of(4)) {
            return Err("the network's channels don't come in fours".into());
        }
        let norm = |l: &Layer| {
            let mut out = Vec::new();
            for (w, b) in l.weight.chunks(4).zip(l.bias.chunks(4)) {
                for part in [w, b] {
                    out.extend((0..4).map(|i| part.get(i).copied().unwrap_or(0.0)));
                }
            }
            card.numbers(&out)
        };
        let bias = |b: &[f32], n: usize| {
            let mut out = b.to_vec();
            out.resize(n.next_multiple_of(4), 0.0);
            card.numbers(&out)
        };
        let on = Self {
            card,
            layers: net
                .layers()
                .into_iter()
                .zip(net.strides())
                .map(|(l, (depth, stride))| {
                    let c = &l.conv;
                    let places = c.kernel.pow(3);
                    let way = (card.tuning.winograd && c.kernel == 3 && stride == 1)
                        .then(|| winograd::way(block.map(|n| n >> depth)));
                    Weighed {
                        weight: match way {
                            Some(way) => card.turned_weights(c, way),
                            None => card.matrices([c.outputs, c.inputs, places], |o, i, p| {
                                c.weight[(o * c.inputs + i) * places + p]
                            }),
                        },
                        way,
                        bias: bias(&c.bias, c.outputs),
                        norm: norm(l),
                    }
                })
                .collect(),
            ups: net
                .ups()
                .iter()
                .map(|u| {
                    let weight = card.matrices([u.outputs, u.inputs, 8], |o, i, p| {
                        u.weight[(i * u.outputs + o) * 8 + p]
                    });
                    [weight, bias(&u.bias, u.outputs)]
                })
                .collect(),
        };
        card.check()?;
        Ok(on)
    }
}

impl Machine for OnCard<'_> {
    type Map = CardMap;

    fn layer(
        &self,
        maps: &[&CardMap],
        layer: &Layer,
        stride: usize,
        beside: Option<&CardMap>,
    ) -> CardMap {
        let w = &self.layers[layer.index];
        let out = self.card.convolve(maps, layer, w, stride);
        let leaky = layer.leaky || beside.is_some();
        self.card.normalise(&out, &w.norm, beside, leaky);
        out
    }

    fn halve(&self, map: &CardMap) -> CardMap {
        let size = map.size.map(|n| n / 2);
        let out = self.card.map(map.channels, size);
        let mut s = self.card.head() + &index("read_at", map.size) + &index("write_at", size);
        let [d, h, w] = size;
        let _ = write!(
            s,
            "@group(0) @binding(0) var<storage, read> map: array<vec4<S>>;
@group(0) @binding(1) var<storage, read_write> out: array<vec4<S>>;
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {{
  if id.x >= {w}u || id.y >= {h}u {{ return; }}
  let c = id.z / {d}u;
  let z = id.z % {d}u;
  var sum = vec4<f32>();
  for (var i = 0u; i < 8u; i++) {{
    let v = map[read_at(c, z * 2u + 1u + (i >> 2u), id.y * 2u + 1u + (i >> 1u & 1u), id.x * 2u + 1u + (i & 1u))];
    sum += vec4<f32>(v);
  }}
  out[write_at(c, z + 1u, id.y + 1u, id.x + 1u)] = vec4<S>(sum * 0.125);
}}"
        );
        self.card.run(
            s,
            &[map.buffer(), out.buffer()],
            [round_up(w, 64), h as u32, (out.fours() * d) as u32],
            None,
        );
        out
    }

    fn double(&self, map: &CardMap, up: &Up) -> CardMap {
        let size = map.size.map(|n| n * 2);
        let out = self.card.map(up.outputs, size);
        let mut s = self.card.head() + &index("read_at", map.size) + &index("write_at", size);
        let [d, h, w] = size;
        let _ = write!(
            s,
            "@group(0) @binding(0) var<storage, read> map: array<vec4<S>>;
@group(0) @binding(1) var<storage, read> weights: array<mat4x4<S>>;
@group(0) @binding(2) var<storage, read> bias: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read_write> out: array<vec4<S>>;
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {{
  if id.x >= {w}u || id.y >= {h}u {{ return; }}
  let c = id.z / {d}u;
  let z = id.z % {d}u;
  let place = (z & 1u) * 4u + (id.y & 1u) * 2u + (id.x & 1u);
  let first = read_at(0u, z / 2u + 1u, id.y / 2u + 1u, id.x / 2u + 1u);
  var sum = bias[c];
  for (var i = 0u; i < {fours}u; i++) {{
    let m = mat4x4<f32>(weights[(c * {fours}u + i) * 8u + place]);
    sum += m * vec4<f32>(map[first + i * {apart}u]);
  }}
  out[write_at(c, z + 1u, id.y + 1u, id.x + 1u)] = vec4<S>(sum);
}}",
            fours = map.fours(),
            apart = map.size.iter().map(|n| n + 2).product::<usize>(),
        );
        let [weight, bias] = &self.ups[up.index];
        self.card.run(
            s,
            &[map.buffer(), weight, bias, out.buffer()],
            [round_up(w, 64), h as u32, (out.fours() * d) as u32],
            None,
        );
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn features(net: &Net, on: &OnCard, block: &Map) -> Map {
        let out = net.features(on, on.card.put(block), &|| false).unwrap();
        on.card.get(&out).unwrap()
    }

    /// Any driver will do. Without one, only PATINA_TEST_CARD makes a test
    /// fail.
    fn card(tuning: Tuning) -> Option<Card> {
        match Card::open_as(true, tuning) {
            Ok(card) => Some(card),
            Err(e) if std::env::var_os("PATINA_TEST_CARD").is_none() => {
                eprintln!("not tested: {e}");
                None
            }
            Err(e) => panic!("{e}"),
        }
    }

    /// A whole scan, larger than a block in one direction and smaller in
    /// another.
    fn on_a_scan(net: &Net, on: &OnCard) {
        use crate::engine::{Plan, Volume, outline};
        let plan = Plan {
            voxel_mm: 1.5,
            block: [4, 6, 12],
            range: [-900.0, 900.0],
            mean: 20.0,
            deviation: 400.0,
        };
        let size = [13, 5, 15];
        let volume = Volume {
            size,
            spacing: [1.2, 1.1, 1.3],
            values: numbers(13 * 5 * 15, 5).iter().map(|v| v * 1500.0).collect(),
        };
        let right = outline(net, &plan, volume.clone(), 0.5, &()).unwrap();
        let out = on.outline(net, &plan, &volume, 0.5, &()).unwrap().unwrap();
        assert!((1..4).any(|s| right.contains(&s)));
        let wrong = right.iter().zip(&out).filter(|(a, b)| a != b).count();
        assert_eq!(out.len(), right.len());
        // In 16 bits a voxel between two structures can go either way.
        let most = if on.card.tuning.half { 10 } else { 0 };
        assert!(wrong <= most, "{wrong} of {} voxels", out.len());
    }

    #[test]
    fn a_card_is_tried_out_first() {
        // The block is large enough for the larger tiles, with sides they
        // don't divide.
        for half in [false, true] {
            let tuning = Tuning {
                half,
                ..Tuning::default()
            };
            let Some(card) = card(tuning) else { return };
            card.try_out().unwrap();
        }
    }

    #[test]
    fn a_card_agrees_with_the_processor() {
        // Sides that no tile of 4 × 2 fits at every stage.
        let size = [4, 6, 12];
        let block = Map::new(1, size, numbers(4 * 6 * 12, 9));
        let plain = Tuning::default();
        for (tuning, apart) in [
            (
                Tuning {
                    half: false,
                    winograd: false,
                    ..plain
                },
                2e-5,
            ),
            (
                Tuning {
                    half: false,
                    ..plain
                },
                2e-5,
            ),
            (
                Tuning {
                    half: false,
                    tile: [1, 1],
                    piece: 1e4,
                    ..plain
                },
                2e-5,
            ),
            // One voxel at a time: a tile in 16 bits takes an imitated card
            // most of a minute to prepare.
            (
                Tuning {
                    tile: [1, 1],
                    ..plain
                },
                2e-2,
            ),
        ] {
            let Some(card) = card(tuning) else { return };
            for net in both() {
                let right = net.features(&Processor, block.clone(), &|| false).unwrap();
                let on = OnCard::new(&card, &net, size).unwrap();
                // Twice, so that the second works in used buffers.
                for _ in 0..2 {
                    let out = features(&net, &on, &block);
                    let most = furthest(&out, &right);
                    assert!(most < apart, "{tuning:?}: {most}");
                }
                on_a_scan(&net, &on);
            }
        }
    }
}

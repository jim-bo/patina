//! Convolutions of 3 × 3 × 3 on a graphics card by Winograd's method, the
//! same as [`crate::ops`] uses on the processor.
//!
//! The map is cut into tiles. Each tile is turned into another form, the
//! turned tiles are multiplied with the turned weights, and what comes out is
//! turned back. That is done for so many tiles at a time that everything in
//! between stays in the card's cache.

use std::fmt::Write as _;

use rayon::prelude::*;

use super::{Card, CardMap, round_up};
use crate::ops::{Conv, FOUR, TWO, Winograd};

/// Bytes of tiles worked on at once, going in and coming out each: what the
/// cache of a card holds, and still enough to keep it busy.
const ROOM: usize = 12 << 20;
/// Tiles, and vectors of outputs, that one thread multiplies together.
const TOGETHER: [usize; 2] = [8, 2];
/// Maps of at least this many voxels are cut into the larger tiles.
const LARGE: usize = 20 * 20 * 20;

/// Which way to turn a map of `size`. Larger tiles take fewer
/// multiplications but more room for weights, which only pays on a map with
/// many of them.
pub(super) fn way(size: [usize; 3]) -> &'static Winograd {
    if size.iter().product::<usize>() >= LARGE {
        &FOUR
    } else {
        &TWO
    }
}

/// `row · names`, as a shader writes it.
fn sum(row: &[f32], name: impl Fn(usize) -> String) -> String {
    let mut out = String::new();
    for (i, k) in row.iter().enumerate().filter(|(_, k)| **k != 0.0) {
        let sign = if *k < 0.0 { "-" } else { "+" };
        if !out.is_empty() || *k < 0.0 {
            let _ = write!(out, " {sign} ");
        }
        if k.abs() == 1.0 {
            out += &name(i);
        } else {
            let _ = write!(out, "{:?} * {}", k.abs(), name(i));
        }
    }
    out
}

/// What the three shaders are told about their work.
const ABOUT: &str = "struct About {
  size: vec3<u32>,
  // Vectors of four channels in the map at hand, and where they start among
  // all that go in.
  fours: u32,
  // Tiles along rows, tiles along columns.
  tiles: vec2<u32>,
  // The first tile, how many, how many the room is laid out for.
  first: u32,
  count: u32,
  padded: u32,
  base: u32,
  into: u32,
  out: u32,
}
var<immediate> about: About;
";

struct About {
    size: [usize; 3],
    fours: usize,
    tiles: [usize; 2],
    first: usize,
    count: usize,
    padded: usize,
    base: usize,
    into: usize,
    out: usize,
}

impl About {
    fn bytes(&self) -> Vec<u8> {
        let [d, h, w] = self.size;
        let [down, across] = self.tiles;
        [
            d,
            h,
            w,
            self.fours,
            down,
            across,
            self.first,
            self.count,
            self.padded,
            self.base,
            self.into,
            self.out,
        ]
        .iter()
        .flat_map(|v| (*v as u32).to_le_bytes())
        .collect()
    }
}

impl Card {
    /// The weights turned: for every point, every four outputs and every four
    /// inputs, a matrix.
    pub(super) fn turned_weights(&self, conv: &Conv, w: &Winograd) -> wgpu::Buffer {
        let a = w.m + 2;
        let (inputs, outputs) = (conv.inputs, conv.outputs);
        let (into, out) = (inputs.div_ceil(4), outputs.div_ceil(4));
        // By output, input and point first.
        let mut turned = vec![0.0f32; outputs * inputs * a * a * a];
        turned
            .par_chunks_exact_mut(a * a * a)
            .zip(conv.weight.par_chunks_exact(27))
            .for_each(|(to, from)| {
                let dot = |ks: &[f32; 3], v: [f32; 3]| ks[0] * v[0] + ks[1] * v[1] + ks[2] * v[2];
                for (p, along_z) in w.of_weight.iter().enumerate() {
                    let plane: [f32; 9] =
                        std::array::from_fn(|i| dot(along_z, [from[i], from[9 + i], from[18 + i]]));
                    for (q, along_y) in w.of_weight.iter().enumerate() {
                        let line: [f32; 3] = std::array::from_fn(|i| {
                            dot(along_y, [plane[i], plane[3 + i], plane[6 + i]])
                        });
                        for (r, along_x) in w.of_weight.iter().enumerate() {
                            to[(p * a + q) * a + r] = dot(along_x, line);
                        }
                    }
                }
            });
        let mut by_point = vec![0.0f32; a * a * a * out * into * 16];
        by_point
            .par_chunks_exact_mut(out * into * 16)
            .enumerate()
            .for_each(|(p, to)| {
                for (n, v) in to.iter_mut().enumerate() {
                    let (o, i) = (n / 16 / into * 4 + n % 4, n / 16 % into * 4 + n / 4 % 4);
                    if o < outputs && i < inputs {
                        *v = turned[(o * inputs + i) * a * a * a + p];
                    }
                }
            });
        // In 16 bits the result would be ten times less exact.
        self.numbers(&by_point)
    }

    pub(super) fn winograd(
        &self,
        w: &Winograd,
        maps: &[&CardMap],
        out: &CardMap,
        weights: &wgpu::Buffer,
        bias: &wgpu::Buffer,
    ) {
        let (m, a) = (w.m, w.m + 2);
        let points = a * a * a;
        let size = out.size;
        let tiles = size.map(|n| n.div_ceil(m));
        let total: usize = tiles.iter().product();
        let into: usize = maps.iter().map(|m| m.fours()).sum();
        let [together, outs] = TOGETHER;
        let outs = if out.fours().is_multiple_of(outs) {
            outs
        } else {
            1
        };
        let each = (ROOM / (points * 16 * into.max(out.fours()))).max(together);
        // Whole groups, so that no thread reads another point's tiles.
        let each = each / together * together;
        let room = |fours: usize| {
            (each.min(total.next_multiple_of(together)) * fours * points * 16) as u64
        };
        let [going, coming] = self.room([room(into), room(out.fours())]);

        // Tiles by channels a group turns: as many as its threads and its
        // memory hold.
        let jobs = (self.threads / (a * a))
            .min(self.group_bytes / (points * 16))
            .max(1);
        let turn = self.program(&self.turn_source(w, jobs));
        let product = self.program(&self.product_source(points, together, outs));
        let back = self.program(&self.back_source(w, jobs));
        let turns: Vec<_> = maps
            .iter()
            .map(|map| self.bind(&turn, &[map.buffer(), &going]))
            .collect();
        let products = self.bind(&product, &[&going, weights, &coming]);
        let backs = self.bind(&back, &[&coming, bias, out.buffer()]);

        let cost = (points * into * out.fours() * 16) as f64;
        let mut work = None;
        let mut given = 0.0;
        for first in (0..total).step_by(each) {
            let count = each.min(total - first);
            let mut about = About {
                size,
                fours: 0,
                tiles: [tiles[1], tiles[2]],
                first,
                count,
                padded: count.next_multiple_of(together),
                base: 0,
                into,
                out: out.fours(),
            };
            let encoder: &mut wgpu::CommandEncoder =
                work.get_or_insert_with(|| self.device.create_command_encoder(&Default::default()));
            {
                let mut pass = encoder.begin_compute_pass(&Default::default());
                pass.set_pipeline(&turn);
                for (map, group) in maps.iter().zip(&turns) {
                    about.fours = map.fours();
                    pass.set_bind_group(0, group, &[]);
                    pass.set_immediates(0, &about.bytes());
                    pass.dispatch_workgroups(round_up(count * about.fours, jobs), 1, 1);
                    about.base += about.fours;
                }
                pass.set_pipeline(&product);
                pass.set_bind_group(0, &products, &[]);
                pass.set_immediates(0, &about.bytes());
                pass.dispatch_workgroups(
                    round_up(count, together * 16),
                    round_up(out.fours(), outs * 4),
                    points as u32,
                );
                about.fours = out.fours();
                pass.set_pipeline(&back);
                pass.set_bind_group(0, &backs, &[]);
                pass.set_immediates(0, &about.bytes());
                pass.dispatch_workgroups(round_up(count * about.fours, jobs), 1, 1);
            }
            given += cost * count as f64;
            if given >= self.tuning.piece || first + each >= total {
                self.queue
                    .submit(work.take().map(wgpu::CommandEncoder::finish));
                given = 0.0;
            }
        }
    }

    fn turn_source(&self, w: &Winograd, jobs: usize) -> String {
        let (m, a) = (w.m, w.m + 2);
        let mut s = self.head() + ABOUT;
        let _ = write!(
            s,
            "@group(0) @binding(0) var<storage, read> map: array<vec4<S>>;
@group(0) @binding(1) var<storage, read_write> going: array<vec4<f32>>;
var<workgroup> t: array<vec4<f32>, {}>;
@compute @workgroup_size({}, {jobs})
fn main(@builtin(local_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>) {{
  let job = group.x * {jobs}u + id.y;
  let live = job < about.count * about.fours;
  let u = id.x / {a}u;
  let v = id.x % {a}u;
  let s = id.y * {}u;
  let c = job % about.fours;
  let tile = job / about.fours;
  if live {{
    let n = tile + about.first;
    let x = n % about.tiles.y * {m}u;
    let y = n / about.tiles.y % about.tiles.x * {m}u + v;
    let z = n / about.tiles.y / about.tiles.x * {m}u + u;
    let inside = z < about.size.x + 2u && y < about.size.y + 2u;
    let at = ((c * (about.size.x + 2u) + z) * (about.size.y + 2u) + y) * (about.size.z + 2u) + x;
",
            jobs * a * a * a,
            a * a,
            a * a * a,
        );
        for i in 0..a {
            let _ = writeln!(
                s,
                "    let r{i} = select(vec4<f32>(), vec4<f32>(map[at + {i}u]), inside && x + {i}u < about.size.z + 2u);"
            );
        }
        for (k, row) in w.of_map.iter().enumerate() {
            let _ = writeln!(
                s,
                "    t[s + (u * {a}u + v) * {a}u + {k}u] = {};",
                sum(row, |i| format!("r{i}"))
            );
        }
        s += "  }\n  workgroupBarrier();\n  if live {\n";
        for i in 0..a {
            let _ = writeln!(s, "    let r{i} = t[s + (u * {a}u + {i}u) * {a}u + v];");
        }
        for (k, row) in w.of_map.iter().enumerate() {
            let _ = writeln!(
                s,
                "    t[s + (u * {a}u + {k}u) * {a}u + v] = {};",
                sum(row, |i| format!("r{i}"))
            );
        }
        s += "  }\n  workgroupBarrier();\n  if live {\n";
        for i in 0..a {
            let _ = writeln!(s, "    let r{i} = t[s + ({i}u * {a}u + u) * {a}u + v];");
        }
        s += "    let each = about.padded * about.into;
    let to = tile * about.into + about.base + c;\n";
        for (k, row) in w.of_map.iter().enumerate() {
            let _ = writeln!(
                s,
                "    going[(({k}u * {a}u + u) * {a}u + v) * each + to] = {};",
                sum(row, |i| format!("r{i}"))
            );
        }
        s + "  }\n}\n"
    }

    fn product_source(&self, points: usize, together: usize, outs: usize) -> String {
        let mut s = self.head() + ABOUT;
        let _ = write!(
            s,
            "@group(0) @binding(0) var<storage, read> going: array<vec4<f32>>;
@group(0) @binding(1) var<storage, read> weights: array<mat4x4<f32>>;
@group(0) @binding(2) var<storage, read_write> coming: array<vec4<f32>>;
@compute @workgroup_size(16, 4)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {{
  let tile = id.x * {together}u;
  let o = id.y * {outs}u;
  if tile >= about.count || o >= about.out || id.z >= {points}u {{ return; }}
  let start = (id.z * about.padded + tile) * about.into;
  let w = (id.z * about.out + o) * about.into;
"
        );
        for t in 0..together {
            for o in 0..outs {
                let _ = writeln!(s, "  var s{t}{o} = vec4<f32>();");
            }
        }
        s += "  for (var i = 0u; i < about.into; i++) {\n";
        for o in 0..outs {
            let _ = writeln!(s, "    let m{o} = weights[w + {o}u * about.into + i];");
        }
        for t in 0..together {
            let _ = writeln!(s, "    let v{t} = going[start + {t}u * about.into + i];");
        }
        for t in 0..together {
            for o in 0..outs {
                let _ = writeln!(s, "    s{t}{o} += m{o} * v{t};");
            }
        }
        s += "  }\n  let to = (id.z * about.padded + tile) * about.out + o;\n";
        for t in 0..together {
            for o in 0..outs {
                let _ = writeln!(s, "  coming[to + {t}u * about.out + {o}u] = s{t}{o};");
            }
        }
        s + "}\n"
    }

    fn back_source(&self, w: &Winograd, jobs: usize) -> String {
        let (m, a) = (w.m, w.m + 2);
        let mut s = self.head() + ABOUT;
        let _ = write!(
            s,
            "@group(0) @binding(0) var<storage, read> coming: array<vec4<f32>>;
@group(0) @binding(1) var<storage, read> bias: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read_write> out: array<vec4<S>>;
var<workgroup> t: array<vec4<f32>, {}>;
@compute @workgroup_size({}, {jobs})
fn main(@builtin(local_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>) {{
  let job = group.x * {jobs}u + id.y;
  let live = job < about.count * about.out;
  let u = id.x / {a}u;
  let v = id.x % {a}u;
  let s = id.y * {}u;
  let c = job % about.out;
  let tile = job / about.out;
  if live {{
    let each = about.padded * about.out;
",
            jobs * m * a * a,
            a * a,
            m * a * a,
        );
        // Along the slices, then the rows, then the columns: each time a
        // point fewer is left in one direction.
        for i in 0..a {
            let _ = writeln!(
                s,
                "    let r{i} = coming[(({i}u * {a}u + u) * {a}u + v) * each + job];"
            );
        }
        for (k, row) in w.back.iter().enumerate() {
            let _ = writeln!(
                s,
                "    t[s + ({k}u * {a}u + u) * {a}u + v] = {};",
                sum(row, |i| format!("r{i}"))
            );
        }
        let _ = writeln!(s, "  }}\n  workgroupBarrier();\n  if live && u < {m}u {{");
        for i in 0..a {
            let _ = writeln!(s, "    let r{i} = t[s + (u * {a}u + {i}u) * {a}u + v];");
        }
        for (k, row) in w.back.iter().enumerate() {
            let _ = writeln!(
                s,
                "    t[s + (u * {a}u + {k}u) * {a}u + v] = {};",
                sum(row, |i| format!("r{i}"))
            );
        }
        let _ = writeln!(
            s,
            "  }}\n  workgroupBarrier();
  let n = tile + about.first;
  let x = n % about.tiles.y * {m}u;
  let y = n / about.tiles.y % about.tiles.x * {m}u + v;
  let z = n / about.tiles.y / about.tiles.x * {m}u + u;
  if live && u < {m}u && v < {m}u && z < about.size.x && y < about.size.y {{
    let to = ((c * (about.size.x + 2u) + z + 1u) * (about.size.y + 2u) + y + 1u) * (about.size.z + 2u) + x + 1u;"
        );
        for i in 0..a {
            let _ = writeln!(s, "    let r{i} = t[s + (u * {a}u + v) * {a}u + {i}u];");
        }
        for (k, row) in w.back.iter().enumerate() {
            let _ = writeln!(
                s,
                "    if x + {k}u < about.size.z {{ out[to + {k}u] = vec4<S>(bias[c] + {}); }}",
                sum(row, |i| format!("r{i}"))
            );
        }
        s + "  }\n}\n"
    }
}

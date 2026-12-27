//! Outlining a whole scan on a graphics card, the way [`crate::engine`] does
//! on the processor. Only the scan goes to the card, and only the outlines
//! come back.
//!
//! The features between voxels are worked out before the scores rather than
//! after: scores are a weighted sum of features, so the order changes
//! nothing, and there are 32 features for 118 scores.

use std::fmt::Write as _;

use super::{Card, CardMap, OnCard, round_up};
use crate::engine::{Between, Grid, Plan, Volume, Watch, between, cut, prepare, within};
use crate::net::Net;
use crate::ops::Map;

/// Slices of outlines worked out in one piece.
const SLICES: usize = 32;

/// Features of the blocks so far, averaged, for the slices still in use.
/// Slice z is kept at z modulo `slices`.
struct Ring {
    buffer: wgpu::Buffer,
    /// Slices, rows and columns.
    size: [usize; 3],
    fours: usize,
    /// Bytes of a slice.
    slice: u64,
}

impl OnCard<'_> {
    /// As [`crate::engine::outline`].
    pub fn outline(
        &self,
        net: &Net,
        plan: &Plan,
        volume: &Volume,
        step: f64,
        watch: &dyn Watch,
    ) -> Result<Option<Vec<u8>>, String> {
        let card = self.card;
        let to = volume.size;
        let size = plan.working(volume);
        let scan = prepare(volume, plan, size);
        let grid = Grid::new(size, plan.block, step);
        let fours = net.head.inputs.div_ceil(4);
        let value = if card.tuning.half { 8 } else { 16 };
        let slice = (fours * size[1] * size[2] * value) as u64;
        // One more than a block has: the last slice of one round lies next to
        // the first of the following.
        let slices = plan.block[0] + 1;
        let ring = Ring {
            buffer: card.empty(
                slice * slices as u64,
                wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            ),
            size: [slices, size[1], size[2]],
            fours,
            slice,
        };
        card.check()
            .map_err(|e| format!("the scan doesn't fit on the graphics card. {e}"))?;
        let at: [Vec<Between>; 3] = std::array::from_fn(|i| between(size[i], to[i]));
        let across = [&at[1], &at[2]].map(|a| card.places(a));
        let head = card.matrices([net.head.outputs, net.head.inputs, 1], |o, i, _| {
            net.head.weight[o * net.head.inputs + i]
        });
        let mut bias = net.head.bias.clone();
        // There is no structure behind these: they must never be highest.
        bias.resize(bias.len().next_multiple_of(4), f32::MIN);
        let bias = card.numbers(&bias);

        let total = grid.at.iter().map(Vec::len).product();
        let (mut done, mut cleared) = (0, 0);
        let mut labels = Vec::with_capacity(to.iter().product());
        let mut before = None;
        watch.blocks(done, total);
        for (i, &z) in grid.at[0].iter().enumerate() {
            for &y in &grid.at[1] {
                for &x in &grid.at[2] {
                    let start = [z, y, x];
                    let part = cut(&scan, size, grid.rim, start, plan.block);
                    let part = card.put(&Map::new(1, plan.block, part));
                    let Some(part) = net.features(self, part, &|| watch.stop()) else {
                        return Ok(None);
                    };
                    let last = card.add(&ring, &part, &grid, start, size);
                    // The card always has the next block waiting, and no more.
                    if let Some(before) = before.replace(last) {
                        card.wait(Some(before))?;
                        done += 1;
                        watch.blocks(done, total);
                    }
                }
            }
            // No later block reaches the slices before the next one's first.
            let ready = match grid.at[0].get(i + 1) {
                Some(next) => next.saturating_sub(grid.rim[0]).min(size[0]),
                None => size[0],
            };
            let first = labels.len() / (to[1] * to[2]);
            let n = at[0][first..].iter().take_while(|p| p.high < ready).count();
            for part in at[0][first..][..n].chunks(SLICES) {
                if watch.stop() {
                    return Ok(None);
                }
                card.label(&ring, part, &across, [&head, &bias], to, &mut labels)?;
            }
            if i + 1 < grid.at[0].len() {
                let last = ready.saturating_sub(1);
                card.clear(&ring, cleared..last);
                cleared = last;
            }
        }
        watch.blocks(total, total);
        Ok(Some(labels))
    }
}

impl Card {
    /// Where voxels lie among others, for a shader: the one before, the one
    /// after, and how far along.
    fn places(&self, at: &[Between]) -> wgpu::Buffer {
        let words = at
            .iter()
            .flat_map(|b| [b.low as u32, b.high as u32, b.share.to_bits(), 0]);
        self.filled(&words.flat_map(u32::to_le_bytes).collect::<Vec<u8>>())
    }

    fn clear(&self, ring: &Ring, slices: std::ops::Range<usize>) {
        let mut work = self.device.create_command_encoder(&Default::default());
        for z in slices {
            let from = (z % ring.size[0]) as u64 * ring.slice;
            work.clear_buffer(&ring.buffer, from, Some(ring.slice));
        }
        self.queue.submit([work.finish()]);
    }

    /// Add the features of the block at `start` to those kept.
    fn add(
        &self,
        ring: &Ring,
        part: &CardMap,
        grid: &Grid,
        start: [usize; 3],
        size: [usize; 3],
    ) -> wgpu::SubmissionIndex {
        // For every voxel along a block: where it goes, if anywhere, and what
        // share it has in the average there.
        let along: [wgpu::Buffer; 3] = std::array::from_fn(|i| {
            let (into, from, n) = within(start[i], part.size[i], grid.rim[i], size[i]);
            let words = (0..part.size[i]).flat_map(|k| {
                if !(into..into + n).contains(&k) {
                    return [u32::MAX, 0];
                }
                let share = grid.count[i][k] / grid.sum[i][start[i] + k];
                let to = from + k - into;
                [(to % ring.size[i]) as u32, share.to_bits()]
            });
            self.filled(&words.flat_map(u32::to_le_bytes).collect::<Vec<u8>>())
        });
        let [d, h, w] = part.size;
        let mut s = self.head() + &super::index("read_at", part.size);
        let _ = write!(
            s,
            "@group(0) @binding(0) var<storage, read> part: array<vec4<S>>;
@group(0) @binding(1) var<storage, read_write> ring: array<vec4<S>>;
@group(0) @binding(2) var<storage, read> slices: array<vec2<u32>>;
@group(0) @binding(3) var<storage, read> rows: array<vec2<u32>>;
@group(0) @binding(4) var<storage, read> columns: array<vec2<u32>>;
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {{
  if id.x >= {w}u || id.y >= {h}u {{ return; }}
  let c = id.z / {d}u;
  let z = slices[id.z % {d}u];
  let y = rows[id.y];
  let x = columns[id.x];
  if z.x == 0xffffffffu || y.x == 0xffffffffu || x.x == 0xffffffffu {{ return; }}
  let share = bitcast<f32>(z.y) * bitcast<f32>(y.y) * bitcast<f32>(x.y);
  let v = vec4<f32>(part[read_at(c, id.z % {d}u + 1u, id.y + 1u, id.x + 1u)]);
  let i = ((z.x * {fours}u + c) * {rows}u + y.x) * {columns}u + x.x;
  ring[i] = vec4<S>(vec4<f32>(ring[i]) + v * share);
}}",
            fours = ring.fours,
            rows = ring.size[1],
            columns = ring.size[2],
        );
        let [z, y, x] = &along;
        self.piece(
            &s,
            &[part.buffer(), &ring.buffer, z, y, x],
            [round_up(w, 64), h as u32, (ring.fours * d) as u32],
            None,
        )
    }

    /// The structure of every voxel of the scan's slices at `slices`, put at
    /// the end of `labels`.
    fn label(
        &self,
        ring: &Ring,
        slices: &[Between],
        [rows, columns]: &[wgpu::Buffer; 2],
        [head, bias]: [&wgpu::Buffer; 2],
        to: [usize; 3],
        labels: &mut Vec<u8>,
    ) -> Result<(), String> {
        let voxels = to[1] * to[2];
        let words = voxels.div_ceil(4);
        let kept: Vec<Between> = slices
            .iter()
            .map(|b| Between {
                low: b.low % ring.size[0],
                high: b.high % ring.size[0],
                share: b.share,
            })
            .collect();
        // Four voxels go into one number, so one thread does four.
        let source = format!(
            "{}@group(0) @binding(0) var<storage, read> ring: array<vec4<S>>;
@group(0) @binding(1) var<storage, read> slices: array<vec4<u32>>;
@group(0) @binding(2) var<storage, read> rows: array<vec4<u32>>;
@group(0) @binding(3) var<storage, read> columns: array<vec4<u32>>;
@group(0) @binding(4) var<storage, read> weights: array<mat4x4<S>>;
@group(0) @binding(5) var<storage, read> bias: array<vec4<f32>>;
@group(0) @binding(6) var<storage, read_write> out: array<u32>;
fn value(z: u32, c: u32, y: u32, x: u32) -> vec4<f32> {{
  return vec4<f32>(ring[((z * {fours}u + c) * {in_rows}u + y) * {in_columns}u + x]);
}}
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {{
  if id.x >= {words}u {{ return; }}
  let z = slices[id.z];
  var four = 0u;
  for (var n = 0u; n < 4u; n++) {{
    let voxel = id.x * 4u + n;
    if voxel >= {voxels}u {{ break; }}
    let y = rows[voxel / {columns}u];
    let x = columns[voxel % {columns}u];
    var features: array<vec4<f32>, {fours}>;
    for (var c = 0u; c < {fours}u; c++) {{
      let a = mix(value(z.x, c, y.x, x.x), value(z.y, c, y.x, x.x), bitcast<f32>(z.z));
      let b = mix(value(z.x, c, y.x, x.y), value(z.y, c, y.x, x.y), bitcast<f32>(z.z));
      let d = mix(value(z.x, c, y.y, x.x), value(z.y, c, y.y, x.x), bitcast<f32>(z.z));
      let e = mix(value(z.x, c, y.y, x.y), value(z.y, c, y.y, x.y), bitcast<f32>(z.z));
      features[c] = mix(mix(a, d, bitcast<f32>(y.z)), mix(b, e, bitcast<f32>(y.z)), bitcast<f32>(x.z));
    }}
    var most = -1e38;
    var best = 0u;
    for (var o = 0u; o < {structures}u; o++) {{
      var v = bias[o];
      for (var c = 0u; c < {fours}u; c++) {{
        v += mat4x4<f32>(weights[o * {fours}u + c]) * features[c];
      }}
      for (var k = 0u; k < 4u; k++) {{
        if v[k] > most {{
          most = v[k];
          best = o * 4u + k;
        }}
      }}
    }}
    four |= best << (n * 8u);
  }}
  out[id.z * {words}u + id.x] = four;
}}",
            self.head(),
            fours = ring.fours,
            in_rows = ring.size[1],
            in_columns = ring.size[2],
            columns = to[2],
            structures = bias.size() / 16,
        );
        let size = (words * slices.len() * 4) as u64;
        let out = self.empty(
            size,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        );
        self.piece(
            &source,
            &[
                &ring.buffer,
                &self.places(&kept),
                rows,
                columns,
                head,
                bias,
                &out,
            ],
            [round_up(words, 64), 1, slices.len() as u32],
            None,
        );
        let here = self.fetch(&out, size);
        self.wait(None)?;
        let view = here.get_mapped_range(..).map_err(|e| e.to_string())?;
        for slice in view.chunks_exact(words * 4) {
            labels.extend_from_slice(&slice[..voxels]);
        }
        Ok(())
    }
}

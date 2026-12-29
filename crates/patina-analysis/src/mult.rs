//! The matrix product the convolutions Patina does itself come down to: those
//! of [`crate::kongnet`], and of `patina-anatomy`'s networks.

use pulp::{Arch, Simd, WithSimd};

/// Places are kept this many side by side.
pub const WIDE: usize = 32;
/// Output channels are worked out this many at a time.
pub const HIGH: usize = 8;

/// Weights in the order [`multiply`] reads them: for each group of [`HIGH`]
/// output channels, the group's weights for input 0, for input 1 and so on.
/// The last group is filled up with zeros. `weight` is by output, then input.
pub fn packed_len(outputs: usize, inputs: usize) -> usize {
    outputs.next_multiple_of(HIGH) * inputs
}

/// Where the weight of an output for an input goes in packed weights.
pub fn packed_at(output: usize, input: usize, inputs: usize) -> usize {
    (output / HIGH * inputs + input) * HIGH + output % HIGH
}

/// Weigh and add up: `out = weights × values`. `values` holds blocks of
/// `inputs` rows of [`WIDE`] numbers; `out` gets as many blocks, of the output
/// channels, rounded up to a multiple of [`HIGH`].
pub fn multiply(arch: Arch, weights: &[f32], values: &[f32], inputs: usize, out: &mut [f32]) {
    arch.dispatch(Multiply {
        weights,
        values,
        inputs,
        out,
    });
}

struct Multiply<'a> {
    weights: &'a [f32],
    values: &'a [f32],
    inputs: usize,
    out: &'a mut [f32],
}

impl WithSimd for Multiply<'_> {
    type Output = ();

    #[inline(always)]
    fn with_simd<S: Simd>(self, simd: S) {
        let high = self.weights.len() / self.inputs;
        let blocks = self.values.chunks_exact(self.inputs * WIDE);
        for (values, out) in blocks.zip(self.out.chunks_exact_mut(high * WIDE)) {
            let groups = self.weights.chunks_exact(self.inputs * HIGH);
            for (weights, out) in groups.zip(out.as_chunks_mut::<{ HIGH * WIDE }>().0) {
                // Two registers side by side, and as many rows as leave
                // some free for the values and the weight.
                if S::REGISTER_COUNT >= 32 {
                    kernel::<S, HIGH>(simd, weights, values, 0, out);
                } else {
                    kernel::<S, 4>(simd, weights, values, 0, out);
                    kernel::<S, 4>(simd, weights, values, 4, out);
                }
            }
        }
    }
}

/// `ROWS` output channels, from the group's row `first`, for one block.
#[inline(always)]
fn kernel<S: Simd, const ROWS: usize>(
    simd: S,
    weights: &[f32],
    values: &[f32],
    first: usize,
    out: &mut [f32],
) {
    let lanes = S::F32_LANES;
    let (values, _) = S::as_simd_f32s(values);
    let (out, _) = S::as_mut_simd_f32s(out);
    let wide = WIDE / lanes;
    for at in (0..wide).step_by(2) {
        let mut sums = [[simd.splat_f32s(0.0); 2]; ROWS];
        for (w, v) in weights
            .as_chunks::<HIGH>()
            .0
            .iter()
            .zip(values.chunks_exact(wide))
        {
            let (a, b) = (v[at], v[at + 1]);
            for (sum, w) in sums.iter_mut().zip(&w[first..first + ROWS]) {
                let w = simd.splat_f32s(*w);
                sum[0] = simd.mul_add_e_f32s(w, a, sum[0]);
                sum[1] = simd.mul_add_e_f32s(w, b, sum[1]);
            }
        }
        for (r, sum) in sums.iter().enumerate() {
            let row = (first + r) * wide + at;
            out[row] = sum[0];
            out[row + 1] = sum[1];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiplies_as_the_plain_sum_does() {
        let (outputs, inputs, blocks) = (11, 5, 2);
        let weight = |o: usize, i: usize| ((o * 7 + i * 3) % 11) as f32 - 5.0;
        let value = |b: usize, i: usize, t: usize| ((b * 5 + i * 13 + t * 3) % 17) as f32 - 8.0;
        let mut weights = vec![0.0; packed_len(outputs, inputs)];
        for o in 0..outputs {
            for i in 0..inputs {
                weights[packed_at(o, i, inputs)] = weight(o, i);
            }
        }
        let mut values = Vec::new();
        for b in 0..blocks {
            for i in 0..inputs {
                values.extend((0..WIDE).map(|t| value(b, i, t)));
            }
        }
        let high = outputs.next_multiple_of(HIGH);
        let mut out = vec![f32::NAN; blocks * high * WIDE];
        // With the processor's widest registers, and without any.
        for arch in [Arch::new(), Arch::Scalar] {
            multiply(arch, &weights, &values, inputs, &mut out);
            for b in 0..blocks {
                for o in 0..outputs {
                    for t in 0..WIDE {
                        let want: f32 = (0..inputs).map(|i| weight(o, i) * value(b, i, t)).sum();
                        assert_eq!(out[(b * high + o) * WIDE + t], want);
                    }
                }
            }
        }
    }
}

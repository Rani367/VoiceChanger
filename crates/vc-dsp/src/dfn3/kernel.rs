//! The three loops where the time goes. They work on groups of 16 numbers, which the compiler turns into vector
//! code, and are compiled twice on x86: for any processor, and for those with AVX2 and FMA.

use super::weights::Mat;

pub const LANES: usize = 16;
pub const GRU: usize = 256;

type Lanes = [f32; LANES];

/// Defines `$name`, which runs `$body::<FUSED>` in the best version this processor has. `FUSED` says whether a
/// multiply-add is one instruction; where it is not, `mul_add` would be a slow library call.
macro_rules! fastest {
    ($(#[$doc:meta])* $name:ident = $body:ident($($arg:ident: $type:ty),*)) => {
        $(#[$doc])*
        pub fn $name($($arg: $type),*) {
            #[cfg(target_arch = "x86_64")]
            {
                #[target_feature(enable = "avx2,fma")]
                fn avx2($($arg: $type),*) {
                    $body::<true>($($arg),*)
                }
                if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
                    // SAFETY: the processor has both features.
                    return unsafe { avx2($($arg),*) };
                }
            }
            $body::<{ cfg!(target_arch = "aarch64") }>($($arg),*)
        }
    };
}

/// What to do with a product before it is stored.
#[derive(Clone, Copy, Default)]
pub struct Then<'a> {
    pub bias: Option<&'a [f32]>,
    /// Add to what `out` holds.
    pub add: bool,
    pub relu: bool,
}

fastest! {
    /// `out[r] = x[r] * w` for each row `r` of `x`. Rows start `x.1` and `out.1` numbers apart.
    multiply = multiply_body(rows: usize, x: (&[f32], usize), w: &Mat, out: (&mut [f32], usize), then: Then)
}
fastest! {
    /// One step of a gated recurrent unit from its two projections, gates in the order update, reset, new.
    gates = gates_body(input: &[f32; 3 * GRU], recurrent: &[f32; 3 * GRU], state: &mut [f32; GRU])
}
fastest! { tanh = tanh_body(x: &mut [f32]) }

#[inline(always)]
fn fused<const FUSED: bool>(a: f32, b: f32, c: f32) -> f32 {
    if FUSED { a.mul_add(b, c) } else { a * b + c }
}

#[inline(always)]
fn multiply_body<const FUSED: bool>(
    rows: usize,
    x: (&[f32], usize),
    w: &Mat,
    (out, step): (&mut [f32], usize),
    then: Then,
) {
    // As many running sums as fit the registers: four rows at a time, or four columns of the matrix.
    if rows == 1 {
        let columns = w.outputs / LANES;
        let mut c = 0;
        while c + 4 <= columns {
            tile::<FUSED, 1, 4>(x, w, c, (&mut out[c * LANES..], step), then);
            c += 4;
        }
        while c < columns {
            tile::<FUSED, 1, 1>(x, w, c, (&mut out[c * LANES..], step), then);
            c += 1;
        }
        return;
    }
    assert!(rows.is_multiple_of(4));
    for c in 0..w.outputs / LANES {
        for r in (0..rows).step_by(4) {
            let x = (&x.0[r * x.1..], x.1);
            tile::<FUSED, 4, 1>(x, w, c, (&mut out[r * step + c * LANES..], step), then);
        }
    }
}

/// `R` rows times `C` columns of 16.
#[inline(always)]
fn tile<const FUSED: bool, const R: usize, const C: usize>(
    (x, stride): (&[f32], usize),
    w: &Mat,
    column: usize,
    (out, step): (&mut [f32], usize),
    then: Then,
) {
    let n = w.inputs;
    let rows: [&[f32]; R] = std::array::from_fn(|r| &x[r * stride..][..n]);
    let columns: [&[Lanes]; C] = std::array::from_fn(|c| &w.w[(column + c) * n..][..n]);
    let mut sums = [[[0.0f32; LANES]; C]; R];
    for i in 0..n {
        for r in 0..R {
            let x = rows[r][i];
            for c in 0..C {
                let (sum, w) = (&mut sums[r][c], &columns[c][i]);
                for l in 0..LANES {
                    sum[l] = fused::<FUSED>(x, w[l], sum[l]);
                }
            }
        }
    }
    for (r, row) in sums.iter().enumerate() {
        for (c, sum) in row.iter().enumerate() {
            let out: &mut Lanes = out[r * step + c * LANES..].first_chunk_mut().unwrap();
            let mut y = *sum;
            if let Some(bias) = then.bias {
                let bias: &Lanes = bias[(column + c) * LANES..].first_chunk().unwrap();
                (0..LANES).for_each(|l| y[l] += bias[l]);
            }
            if then.add {
                (0..LANES).for_each(|l| y[l] += out[l]);
            }
            if then.relu {
                (0..LANES).for_each(|l| y[l] = y[l].max(0.0));
            }
            *out = y;
        }
    }
}

/// Cephes' polynomial; exact to a few units in the last place.
#[inline(always)]
fn exp<const FUSED: bool>(x: f32) -> f32 {
    // Adding this rounds to a whole number and leaves it in the lowest bits.
    const ROUND: f32 = 12_582_912.0;
    let x = x.clamp(-87.0, 88.0);
    let shifted = fused::<FUSED>(x, std::f32::consts::LOG2_E, ROUND);
    let n = shifted - ROUND;
    let x = fused::<FUSED>(n, -0.693_359_4, x);
    let x = fused::<FUSED>(n, 2.121_944_4e-4, x);
    let mut p = 1.987_569_1e-4;
    p = fused::<FUSED>(p, x, 1.398_199_9e-3);
    p = fused::<FUSED>(p, x, 8.333_452e-3);
    p = fused::<FUSED>(p, x, 4.166_579_6e-2);
    p = fused::<FUSED>(p, x, 1.666_666_5e-1);
    p = fused::<FUSED>(p, x, 0.5);
    let y = fused::<FUSED>(p, x * x, x + 1.0);
    y * f32::from_bits((shifted.to_bits() << 23).wrapping_add(127 << 23))
}

#[inline(always)]
pub fn sigmoid<const FUSED: bool>(x: f32) -> f32 {
    1.0 / (1.0 + exp::<FUSED>(-x))
}

#[inline(always)]
fn tanh_one<const FUSED: bool>(x: f32) -> f32 {
    2.0 * sigmoid::<FUSED>(2.0 * x) - 1.0
}

#[inline(always)]
fn tanh_body<const FUSED: bool>(x: &mut [f32]) {
    for x in x.as_chunks_mut::<LANES>().0 {
        x.iter_mut().for_each(|x| *x = tanh_one::<FUSED>(*x));
    }
}

#[inline(always)]
fn gates_body<const FUSED: bool>(
    input: &[f32; 3 * GRU],
    recurrent: &[f32; 3 * GRU],
    state: &mut [f32; GRU],
) {
    let (iz, rest) = input.split_first_chunk::<GRU>().unwrap();
    let (ir, inew) = rest.split_first_chunk::<GRU>().unwrap();
    let (rz, rest) = recurrent.split_first_chunk::<GRU>().unwrap();
    let (rr, rnew) = rest.split_first_chunk::<GRU>().unwrap();
    for i in 0..GRU {
        let keep = sigmoid::<FUSED>(iz[i] + rz[i]);
        let reset = sigmoid::<FUSED>(ir[i] + rr[i]);
        let new = tanh_one::<FUSED>(fused::<FUSED>(reset, rnew[i], inew[i]));
        state[i] = fused::<FUSED>(keep, state[i] - new, new);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exp_and_tanh_are_accurate() {
        for i in -870..880 {
            let x = i as f32 * 0.1;
            for y in [exp::<true>(x), exp::<false>(x)] {
                assert!((y / x.exp() - 1.0).abs() < 1e-6, "{x}: {y}");
            }
            let mut y = [x; LANES];
            tanh(&mut y);
            assert!((y[3] - x.tanh()).abs() < 1e-6, "{x}: {}", y[3]);
        }
    }

    #[test]
    fn multiply_agrees_with_the_definition() {
        let (inputs, outputs) = (7, 96);
        let mut noise = crate::fx::parts::Noise::new(3);
        let w: Vec<Lanes> = (0..inputs * outputs / LANES)
            .map(|_| std::array::from_fn(|_| noise.step()))
            .collect();
        let w = Mat {
            inputs,
            outputs,
            w: w.into(),
        };
        let bias: Vec<f32> = (0..outputs).map(|_| noise.step()).collect();
        for rows in [1, 4, 8] {
            for bits in 0..8 {
                let x: Vec<f32> = (0..rows * 9).map(|_| noise.step()).collect();
                let old: Vec<f32> = (0..rows * 100).map(|_| noise.step()).collect();
                let then = Then {
                    bias: (bits & 1 != 0).then_some(&bias),
                    add: bits & 2 != 0,
                    relu: bits & 4 != 0,
                };
                let mut out = old.clone();
                multiply(rows, (&x, 9), &w, (&mut out, 100), then);
                for r in 0..rows {
                    for c in 0..outputs {
                        let column = &w.w[c / LANES * inputs..];
                        let mut want: f32 = (0..inputs)
                            .map(|i| x[r * 9 + i] * column[i][c % LANES])
                            .sum();
                        want += then.bias.map_or(0.0, |b| b[c]);
                        want += if then.add { old[r * 100 + c] } else { 0.0 };
                        if then.relu {
                            want = want.max(0.0);
                        }
                        assert!((out[r * 100 + c] - want).abs() < 1e-5);
                    }
                }
            }
        }
    }
}

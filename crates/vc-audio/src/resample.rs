//! Position-driven windowed-sinc interpolation.
//!
//! The caller says "give me the signal at position p, p+step, p+2*step ...", so the clock control
//! loop owns the exact fractional read position, any callback size works, and the filter adds no
//! delay of its own: it only needs [`Kernel::half`] frames beyond the last position.

const PHASES: usize = 512;
/// Kaiser window shape: about 80 dB of stop-band attenuation.
const BETA: f64 = 8.0;

pub struct Kernel {
    taps: usize,
    table: Vec<f32>,
}

fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
    while term > 1e-12 * sum {
        term *= (x / (2.0 * k)).powi(2);
        sum += term;
        k += 1.0;
    }
    sum
}

impl Kernel {
    /// `ratio` = input rate / output rate (nominal). Above 1 the filter also removes what the output
    /// rate cannot carry. `base_taps` is the length for ratios up to 1; 32 gives 0.33 ms at 48 kHz.
    pub fn new(ratio: f64, base_taps: usize) -> Self {
        let scale = ratio.max(1.0);
        let taps = ((base_taps as f64 * scale / 8.0).ceil() as usize) * 8;
        let (half, cutoff) = (taps as f64 / 2.0, 0.92 / scale);
        let mut table = Vec::with_capacity((PHASES + 1) * taps);
        for p in 0..=PHASES {
            let frac = p as f64 / PHASES as f64;
            let row: Vec<f64> = (0..taps)
                .map(|i| {
                    let x = i as f64 - (half - 1.0) - frac;
                    let sinc = if x.abs() < 1e-9 { 1.0 } else { (std::f64::consts::PI * cutoff * x).sin() / (std::f64::consts::PI * cutoff * x) };
                    let w = 1.0 - (x / half).powi(2);
                    if w <= 0.0 { 0.0 } else { sinc * bessel_i0(BETA * w.sqrt()) }
                })
                .collect();
            // Unity gain at DC for every phase, so the fractional position never modulates level.
            let g = 1.0 / row.iter().sum::<f64>();
            table.extend(row.iter().map(|c| (c * g) as f32));
        }
        Self { taps, table }
    }

    /// Frames needed after (and, minus one, before) a position.
    pub fn half(&self) -> usize {
        self.taps / 2
    }

    /// Input frames to load for `n` outputs: `(first_position, count)`.
    pub fn span(&self, pos: f64, step: f64, n: usize) -> (u64, usize) {
        let first = pos.floor() as u64 + 1 - self.half() as u64;
        let last = (pos + step * n.saturating_sub(1) as f64).floor() as u64 + self.half() as u64;
        (first, (last - first + 1) as usize)
    }

    /// `x[0]` is the frame at `first` from [`Kernel::span`] for the same arguments.
    pub fn render(&self, x: &[f32], first: u64, pos: f64, step: f64, out: &mut [f32]) {
        let origin = pos - (first + self.half() as u64 - 1) as f64;
        for (k, o) in out.iter_mut().enumerate() {
            let p = origin + step * k as f64;
            let i = p as usize;
            let ph = (p - i as f64) * PHASES as f64;
            let row = (ph as usize).min(PHASES - 1);
            let t = (ph - row as f64) as f32;
            let c = &self.table[row * self.taps..(row + 2) * self.taps];
            let (c0, c1) = c.split_at(self.taps);
            let win = &x[i..i + self.taps];
            let (mut a, mut b) = ([0.0f32; 8], [0.0f32; 8]);
            for ((w, c0), c1) in win.as_chunks::<8>().0.iter().zip(c0.as_chunks::<8>().0).zip(c1.as_chunks::<8>().0) {
                for j in 0..8 {
                    a[j] += w[j] * c0[j];
                    b[j] += w[j] * c1[j];
                }
            }
            let (a, b) = (a.iter().sum::<f32>(), b.iter().sum::<f32>());
            *o = a + t * (b - a);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    /// Signal-to-error ratio of a resampled sine against the exact sine at the read positions.
    fn sine_snr(fi: f64, fo: f64, hz: f64) -> f64 {
        let ratio = fi / fo;
        let k = Kernel::new(ratio, 32);
        let step = ratio * (1.0 + 137e-6);
        let w = 2.0 * PI * hz / fi;
        let x: Vec<f32> = (0..200_000).map(|i| (0.5 * (w * i as f64).sin()) as f32).collect();
        let (mut pos, mut sig, mut err) = (1000.25f64, 0.0, 0.0);
        let mut out = [0.0f32; 128];
        while (pos as usize) < 150_000 {
            let (first, n) = k.span(pos, step, out.len());
            k.render(&x[first as usize..first as usize + n], first, pos, step, &mut out);
            for (j, o) in out.iter().enumerate() {
                let want = 0.5 * (w * (pos + step * j as f64)).sin();
                sig += want * want;
                err += (*o as f64 - want).powi(2);
            }
            pos += step * out.len() as f64;
        }
        10.0 * (sig / err).log10()
    }

    #[test]
    fn speech_band_is_transparent() {
        for (fi, fo) in [(48000.0, 48000.0), (48000.0, 44100.0), (44100.0, 48000.0), (48000.0, 24000.0), (16000.0, 48000.0)] {
            for hz in [100.0, 1000.0, 3000.0, 0.3 * f64::min(fi, fo)] {
                let snr = sine_snr(fi, fo, hz);
                assert!(snr > 70.0, "{fi}->{fo} at {hz} Hz: {snr:.1} dB");
            }
        }
    }
}

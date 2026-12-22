//! The steps around the networks that are not networks: resampling, spectra, the silence gate and noise.
//! The same formulas as `tools/ml/chatterbox/`; the tests compare them with its results.

use super::{MELS, TOKEN};
use realfft::{RealFftPlanner, RealToComplex, num_complex::Complex};
use std::{f64::consts::PI, sync::Arc};

// ---- resampling -----------------------------------------------------------------------------------

/// How sharp a resampler is: zero crossings on each side, and the share of the band that passes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sharpness {
    pub crossings: f64,
    pub pass: f64,
}

/// What the networks were checked with.
pub const PLAIN: Sharpness = Sharpness { crossings: 24.0, pass: 0.94 };
/// Keeps the result up to 11.6 of its 12 kHz, and lets nothing through above 12.2 kHz.
pub const SHARP: Sharpness = Sharpness { crossings: 128.0, pass: 0.985 };

/// A windowed sinc between two whole sample rates. Output sample 0 is input sample 0.
pub struct Resampler {
    up: usize,
    down: usize,
    half: usize,
    /// One filter of `2 half + 1` weights per output phase.
    bank: Vec<Vec<f32>>,
    /// Input that is still needed. Starts as `half` zeros: silence before the signal.
    recent: Vec<f32>,
    /// Index of the first sample of `recent` in the input, plus `half`.
    first: usize,
    given: usize,
    taken: usize,
}

impl Resampler {
    pub fn new(from: u32, to: u32, s: Sharpness) -> Self {
        let common = (1..=from.min(to)).rev().find(|d| from.is_multiple_of(*d) && to.is_multiple_of(*d)).unwrap_or(1);
        let (up, down) = ((to / common) as usize, (from / common) as usize);
        let cut = s.pass * (up as f64 / down as f64).min(1.0);
        let half = (s.crossings / cut).ceil() as usize;
        let filter = |phase: usize| {
            let late = (phase * down % up) as f64 / up as f64;
            let weight = |k: usize| {
                let d = k as f64 - half as f64 - late;
                let window = if (d * cut / s.crossings).abs() < 1.0 { (PI * d * cut / s.crossings / 2.0).cos().powi(2) } else { 0.0 };
                window * if d == 0.0 { 1.0 } else { (PI * cut * d).sin() / (PI * cut * d) }
            };
            let h: Vec<f64> = (0..=2 * half).map(weight).collect();
            let sum: f64 = h.iter().sum();
            h.iter().map(|v| (v / sum) as f32).collect()
        };
        Self { up, down, half, bank: (0..up).map(filter).collect(), recent: vec![0.0; half], first: 0, given: 0, taken: 0 }
    }

    /// Appends to `out` all samples that `x` completes.
    pub fn push(&mut self, x: &[f32], out: &mut Vec<f32>) {
        self.taken += x.len();
        self.recent.extend_from_slice(x);
        self.give(out);
    }

    fn give(&mut self, out: &mut Vec<f32>) {
        loop {
            let at = self.given * self.down / self.up - self.first;
            let Some(x) = self.recent.get(at..at + 2 * self.half + 1) else { break };
            // Sixteen sums side by side, which the compiler turns into vector instructions.
            let (h, mut sum) = (&self.bank[self.given % self.up], [0.0; 16]);
            let ((a, a_rest), (b, b_rest)) = (x.as_chunks::<16>(), h.as_chunks::<16>());
            for (a, b) in a.iter().zip(b) {
                (0..16).for_each(|i| sum[i] += a[i] * b[i]);
            }
            out.push(sum.iter().sum::<f32>() + a_rest.iter().zip(b_rest).map(|(a, b)| a * b).sum::<f32>());
            self.given += 1;
        }
        let done = (self.given * self.down / self.up - self.first).min(self.recent.len());
        self.recent.drain(..done);
        self.first += done;
    }

    /// The rest: together with all earlier samples `ceil(input * to / from)`.
    pub fn finish(mut self, out: &mut Vec<f32>) {
        let missing = (self.taken * self.up).div_ceil(self.down) - self.given;
        let end = out.len() + missing;
        self.recent.resize(self.recent.len() + 2 * self.half + self.down, 0.0);
        self.give(out);
        out.truncate(end);
    }
}

/// A whole signal. Nothing for a rate of 0.
pub fn resample(x: &[f32], from: u32, to: u32, s: Sharpness) -> Vec<f32> {
    if from == 0 || to == 0 {
        return Vec::new();
    }
    if from == to {
        return x.to_vec();
    }
    let mut out = Vec::with_capacity((x.len() as u64 * to as u64 / from as u64) as usize + 1);
    let mut r = Resampler::new(from, to, s);
    // Small pieces, so that the resampler does not copy the whole signal.
    x.chunks(1 << 16).for_each(|part| r.push(part, &mut out));
    r.finish(&mut out);
    out
}

// ---- spectra --------------------------------------------------------------------------------------

fn mel_of(hz: f64) -> f64 {
    if hz < 1000.0 { hz * 3.0 / 200.0 } else { 15.0 + (hz / 1000.0).ln() * 27.0 / 6.4f64.ln() }
}
fn hz_of(mel: f64) -> f64 {
    if mel < 15.0 { mel * 200.0 / 3.0 } else { 1000.0 * ((mel - 15.0) * 6.4f64.ln() / 27.0).exp() }
}

/// Mel spectra as `librosa` computes them: Slaney's scale up to 8 kHz, triangles of unit area, a periodic Hann window.
struct Spectra {
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    /// First bin and weights of each band.
    filters: Vec<(usize, Vec<f32>)>,
    frame: Vec<f32>,
    bins: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
}

impl Spectra {
    fn new(rate: f64, size: usize, bands: usize) -> Self {
        let fft = RealFftPlanner::new().plan_fft_forward(size);
        let edge = |i: usize| hz_of(mel_of(8000.0) * i as f64 / (bands + 1) as f64);
        let filter = |i: usize| {
            let (a, b, c) = (edge(i), edge(i + 1), edge(i + 2));
            let weight = |k: usize| {
                let f = k as f64 * rate / size as f64;
                (((f - a) / (b - a)).min((c - f) / (c - b)).max(0.0) * 2.0 / (c - a)) as f32
            };
            let first = (0..=size / 2).find(|k| weight(*k) > 0.0).unwrap_or(0);
            (first, (first..=size / 2).map(weight).take_while(|w| *w > 0.0).collect())
        };
        Self {
            window: (0..size).map(|i| (0.5 - 0.5 * (2.0 * PI * i as f64 / size as f64).cos()) as f32).collect(),
            filters: (0..bands).map(filter).collect(),
            frame: fft.make_input_vec(),
            bins: fft.make_output_vec(),
            scratch: fft.make_scratch_vec(),
            fft,
        }
    }

    /// The bands of the frame of `x` that starts at `at`. The signal is mirrored at both ends.
    /// `strength` makes a number out of the power of a bin.
    fn frame(&mut self, x: &[f32], at: isize, strength: impl Fn(f32) -> f32) -> impl Iterator<Item = f32> {
        let mirrored = |i: isize| {
            let last = x.len() as isize - 1;
            let i = if i > last { 2 * last - i } else { i.abs() };
            x[i.clamp(0, last) as usize]
        };
        for (i, (y, w)) in self.frame.iter_mut().zip(&self.window).enumerate() {
            *y = mirrored(at + i as isize) * w;
        }
        // Fails only for buffers of a wrong size, and these come from the plan itself.
        let _ = self.fft.process_with_scratch(&mut self.frame, &mut self.bins, &mut self.scratch);
        let strengths: Vec<f32> = self.bins.iter().map(|c| strength(c.norm_sqr())).collect();
        self.filters.iter().map(move |(first, w)| w.iter().zip(&strengths[*first..]).map(|(a, b)| a * b).sum())
    }
}

/// The spectrum the voice networks speak in: natural logarithm of the magnitude, one row of [`MELS`] bands per
/// 480 samples at 24 kHz.
pub fn voice_mel(x: &[f32]) -> Vec<f32> {
    let mut s = Spectra::new(24000.0, 1920, MELS);
    (0..x.len() / 480).flat_map(|i| s.frame(x, 480 * i as isize - 720, |p| (p + 1e-9).sqrt()).map(|m: f32| m.max(1e-5).ln()).collect::<Vec<_>>()).collect()
}

/// The loudest band of the whole recording at 16 kHz, in log10 of its power. The tokenizer ignores what lies 80 dB below.
pub fn loudest(x: &[f32]) -> f32 {
    let mut s = Spectra::new(16000.0, 400, 128);
    let frames = (0..x.len() / 160).map(|i| s.frame(x, 160 * i as isize - 200, |p| p).fold(0.0, f32::max));
    frames.fold(1e-10, f32::max).log10()
}

// ---- the silence gate -----------------------------------------------------------------------------

/// Level in dBFS of each token of 640 samples.
pub fn levels(x: &[f32]) -> Vec<f64> {
    x.chunks(TOKEN).map(|c| 10.0 * (c.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / TOKEN as f64 + 1e-18).log10()).collect()
}

/// Removes hum and rumble below 150 Hz from a signal at 16 kHz (12 dB per octave), so that the gate hears speech and
/// not the desk. Only for measuring.
pub fn without_rumble(x: &[f32]) -> Vec<f32> {
    let w = 2.0 * PI * 150.0 / 16000.0;
    let (cos, alpha) = (w.cos(), w.sin() / std::f64::consts::SQRT_2);
    let (gain, a1, a2) = ((1.0 + cos) / 2.0 / (1.0 + alpha), -2.0 * cos / (1.0 + alpha), (1.0 - alpha) / (1.0 + alpha));
    let (mut s1, mut s2) = (0.0, 0.0);
    x.iter()
        .map(|v| {
            let (v, y) = (*v as f64, gain * *v as f64 + s1);
            (s1, s2) = (s2 - 2.0 * gain * v - a1 * y, gain * v - a2 * y);
            y as f32
        })
        .collect()
}

/// True for tokens without speech: two tokens away from everything that stands out of the noise floor. `history` holds
/// the levels to learn from. The tokens do not say how loud a frame is, so without this the networks turn the
/// noise in a pause into loud noise.
pub fn quiet(level: &[f64], history: &[f64]) -> Vec<bool> {
    let least = |v: &mut dyn Iterator<Item = f64>| v.fold(f64::MAX, f64::min);
    let floor = if history.len() < 5 { least(&mut history.iter().copied()) } else { least(&mut history.windows(5).map(|w| w.iter().sum::<f64>() / 5.0)) };
    let top = history.iter().copied().fold(-28.0, f64::max);
    let threshold = (floor + 9.0).min(top - 22.0).max(-65.0);
    (0..level.len()).map(|i| !level[i.saturating_sub(2)..level.len().min(i + 3)].iter().any(|l| *l > threshold)).collect()
}

// ---- noise ----------------------------------------------------------------------------------------

/// Normally distributed numbers without end, always the same for one seed.
pub struct Normal {
    state: u64,
    spare: Option<f32>,
}

impl Normal {
    pub fn new(seed: u64) -> Self {
        Self { state: seed.wrapping_mul(0xA076_1D64_78BD_642F), spare: None }
    }
    /// SplitMix64, 0..1.
    pub fn uniform(&mut self) -> f64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let z = (self.state ^ (self.state >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }
}

impl Iterator for Normal {
    type Item = f32;
    /// Box and Muller, two at a time.
    fn next(&mut self) -> Option<f32> {
        self.spare.take().or_else(|| {
            let (radius, angle) = ((-2.0 * (1.0 - self.uniform()).ln()).sqrt(), 2.0 * PI * self.uniform());
            self.spare = Some((radius * angle.sin()) as f32);
            Some((radius * angle.cos()) as f32)
        })
    }
}

/// Noise for one mel frame. It depends only on the frame, so two passes that compute the same moment start from
/// the same noise.
pub fn noise(frame: u64) -> [f32; MELS] {
    let mut normal = Normal::new(frame);
    std::array::from_fn(|_| normal.next().unwrap_or_default())
}

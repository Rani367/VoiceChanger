//! Every step around the networks, the same as `tools/ml/rvc/dsp.py`. Nothing here allocates after `new`.

use super::spec::{BINS, HOP16, HOP48, MELS};
use realfft::{RealFftPlanner, RealToComplex, num_complex::Complex};
use std::{f64::consts::PI, sync::Arc};

// ---- 48 to 16 kHz ---------------------------------------------------------------------------------

const TAPS: usize = 97;
/// In samples at 48 kHz.
pub const DECIMATOR_DELAY: usize = (TAPS - 1) / 2;

/// Modified Bessel function of the first kind, for the Kaiser window.
fn bessel(x: f64) -> f64 {
    let (mut sum, mut term) = (1.0, 1.0);
    for k in 1..60 {
        term *= (x / (2.0 * k as f64)).powi(2);
        sum += term;
    }
    sum
}

/// Low-pass at 7600 Hz for 48 kHz: a sinc under a Kaiser window, unit gain at 0 Hz.
pub fn fir() -> [f32; TAPS] {
    let (cut, half) = (2.0 * 7600.0 / 48000.0, DECIMATOR_DELAY as f64);
    let h: [f64; TAPS] = std::array::from_fn(|i| {
        let n = i as f64 - half;
        let sinc = if n == 0.0 { 1.0 } else { (PI * cut * n).sin() / (PI * cut * n) };
        cut * sinc * bessel(8.0 * (1.0 - (n / half).powi(2)).sqrt()) / bessel(8.0)
    });
    let sum: f64 = h.iter().sum();
    h.map(|v| (v / sum) as f32)
}

/// Takes three samples for every one it gives. Delay: [`DECIMATOR_DELAY`].
pub struct Decimator {
    taps: [f32; TAPS],
    /// The last 96 samples and room for one block.
    recent: Vec<f32>,
}

impl Decimator {
    pub fn new(block: usize) -> Self {
        Self { taps: fir(), recent: vec![0.0; TAPS - 1 + block] }
    }
    pub fn push(&mut self, x: &[f32], y: &mut [f32]) {
        self.recent[TAPS - 1..].copy_from_slice(x);
        for (at, y) in self.recent.windows(TAPS).step_by(3).zip(y) {
            // The filter is symmetric, so it needs no reversing.
            *y = at.iter().zip(&self.taps).map(|(a, b)| a * b).sum();
        }
        self.recent.copy_within(x.len().., 0);
    }
    pub fn reset(&mut self) {
        self.recent.fill(0.0);
    }
}

// ---- pitch ----------------------------------------------------------------------------------------

const FFT: usize = 1024;

fn mel_of(hz: f64) -> f64 {
    2595.0 * (1.0 + hz / 700.0).log10()
}
fn hz_of(mel: f64) -> f64 {
    700.0 * (10f64.powf(mel / 2595.0) - 1.0)
}

/// Triangles of unit area between 30 and 8000 Hz, evenly spaced on the HTK mel scale: first bin and weights.
pub fn mel_filters() -> Vec<(usize, Vec<f32>)> {
    let (lo, hi) = (mel_of(30.0), mel_of(8000.0));
    let edge = |i: usize| hz_of(lo + (hi - lo) * i as f64 / (MELS + 1) as f64);
    (0..MELS)
        .map(|i| {
            let (a, b, c) = (edge(i), edge(i + 1), edge(i + 2));
            let weight = |k: usize| {
                let f = k as f64 * 16000.0 / FFT as f64;
                ((f - a) / (b - a)).min((c - f) / (c - b)).max(0.0) * 2.0 / (c - a)
            };
            let inside = |k: &usize| weight(*k) > 0.0;
            let first = (0..=FFT / 2).find(inside).unwrap_or(0);
            let last = (0..=FFT / 2).rev().find(inside).unwrap_or(0);
            (first, (first..=last).map(|k| weight(k) as f32).collect())
        })
        .collect()
}

/// Logarithmic mel spectrum, the input of the pitch network.
pub struct LogMel {
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    filters: Vec<(usize, Vec<f32>)>,
    frame: Vec<f32>,
    spectrum: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
    magnitude: Vec<f32>,
}

impl LogMel {
    pub fn new() -> Self {
        let fft = RealFftPlanner::new().plan_fft_forward(FFT);
        Self {
            window: (0..FFT).map(|i| (0.5 - 0.5 * (2.0 * PI * i as f64 / FFT as f64).cos()) as f32).collect(),
            filters: mel_filters(),
            frame: fft.make_input_vec(),
            spectrum: fft.make_output_vec(),
            scratch: fft.make_scratch_vec(),
            magnitude: vec![0.0; FFT / 2 + 1],
            fft,
        }
    }

    /// Samples needed for `frames` frames.
    pub const fn samples(frames: usize) -> usize {
        HOP16 * (frames - 1) + FFT
    }

    /// Frame `k` covers the 1024 samples from `160 k`. Writes `mel` as [band, frame].
    pub fn run(&mut self, audio: &[f32], mel: &mut [f32]) {
        let frames = mel.len() / MELS;
        for (k, x) in audio.windows(FFT).step_by(HOP16).take(frames).enumerate() {
            self.frame.iter_mut().zip(x).zip(&self.window).for_each(|((y, x), w)| *y = x * w);
            self.fft.process_with_scratch(&mut self.frame, &mut self.spectrum, &mut self.scratch).expect("buffers made for this transform");
            self.magnitude.iter_mut().zip(&self.spectrum).for_each(|(m, c)| *m = c.norm());
            for (band, (first, weights)) in self.filters.iter().enumerate() {
                let sum: f32 = weights.iter().zip(&self.magnitude[*first..]).map(|(w, m)| w * m).sum();
                mel[band * frames + k] = sum.max(1e-5).ln();
            }
        }
    }
}

/// Frequencies from the pitch network's answer [frame, class]: the mean of the nine classes around the
/// strongest one, or 0 where nothing is voiced.
pub fn decode_pitch(salience: &[f32], hz: &mut [f32]) {
    const VOICED: f32 = 0.03;
    for (row, hz) in salience.as_chunks::<BINS>().0.iter().zip(hz) {
        let (peak, top) = row.iter().enumerate().fold((0, f32::MIN), |best, (i, v)| if *v > best.1 { (i, *v) } else { best });
        let (mut sum, mut weights) = (0.0, 0.0);
        for (i, w) in row.iter().enumerate().take(peak + 5).skip(peak.saturating_sub(4)) {
            sum += f64::from(*w) * (20.0 * i as f64 + 1_997.379_408_437_619);
            weights += f64::from(*w);
        }
        *hz = if top > VOICED { (10.0 * 2f64.powf(sum / weights / 1200.0)) as f32 } else { 0.0 };
    }
}

/// Pitch token of the text encoder: 1 for unvoiced and everything up to 50 Hz, 255 from 1100 Hz.
pub fn coarse(hz: f32) -> i64 {
    let mel = |hz: f64| 1127.0 * (hz / 700.0).ln_1p();
    let (m0, m1) = (mel(50.0), mel(1100.0));
    ((mel(hz.into()) - m0) * 254.0 / (m1 - m0) + 1.0).clamp(1.0, 255.0).round_ties_even() as i64
}

// ---- sound that drives the decoder ----------------------------------------------------------------

/// A sine with a little noise where voiced, noise elsewhere. `phase` is in cycles at the start; returns the
/// phase after `keep` frames.
pub fn excitation(hz: &[f32], phase: f64, noise: &[f32], out: &mut [f32], keep: usize) -> f64 {
    let (mut p, mut kept) = (phase, phase);
    for (i, ((hz, noise), out)) in hz.iter().zip(noise.as_chunks::<HOP48>().0.iter()).zip(out.as_chunks_mut::<HOP48>().0.iter_mut()).enumerate() {
        let step = f64::from(*hz) / 48000.0;
        if *hz > 0.0 {
            for (n, (y, w)) in out.iter_mut().zip(noise).enumerate() {
                let at = p + step * (n + 1) as f64;
                *y = (0.1 * (2.0 * PI * (at - at.floor())).sin() + f64::from(0.003 * w)) as f32;
            }
        } else {
            out.iter_mut().zip(noise).for_each(|(y, w)| *y = 0.1 / 3.0 * w);
        }
        p += step * HOP48 as f64;
        if i + 1 == keep {
            kept = p;
        }
    }
    kept.rem_euclid(1.0)
}

/// Rising half of a pair of ramps for signals that are alike; the falling half is one minus this.
pub fn fade_in(n: usize) -> Vec<f32> {
    (0..n).map(|i| (0.5 * PI * (i as f64 + 0.5) / n as f64).sin().powi(2) as f32).collect()
}

// ---- noise ----------------------------------------------------------------------------------------

/// Normally distributed numbers: from a generator, or a recording that a test plays back.
pub enum Noise {
    Generated { state: u64, spare: Option<f32> },
    Recorded { values: Vec<f32>, at: usize },
}

impl Noise {
    pub fn new(seed: u64) -> Self {
        Self::Generated { state: seed, spare: None }
    }

    pub fn fill(&mut self, out: &mut [f32]) {
        match self {
            Self::Generated { state, spare } => out.iter_mut().for_each(|y| *y = spare.take().unwrap_or_else(|| pair(state, spare))),
            Self::Recorded { values, at } => {
                let rest = values.get(*at..).unwrap_or_default();
                let n = rest.len().min(out.len());
                out[..n].copy_from_slice(&rest[..n]);
                out[n..].fill(0.0);
                *at += n;
            }
        }
    }
}

/// Uniform in -1..1. The generator is SplitMix64.
fn uniform(state: &mut u64) -> f32 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let z = (*state ^ (*state >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    ((z ^ (z >> 31)) >> 40) as f32 / (1 << 23) as f32 - 1.0
}

/// Marsaglia's polar method: returns one number and leaves the other in `spare`.
fn pair(state: &mut u64, spare: &mut Option<f32>) -> f32 {
    loop {
        let (u, v) = (uniform(state), uniform(state));
        let s = u * u + v * v;
        if s > 0.0 && s < 1.0 {
            let k = (-2.0 * s.ln() / s).sqrt();
            *spare = Some(v * k);
            return u * k;
        }
    }
}

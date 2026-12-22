//! Every step around the networks, the same as `tools/ml/rvc/dsp.py` and `tools/ml/fast/fcpe.py`. Nothing here allocates after `new`.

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
#[derive(Clone)]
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
    /// Without allocating.
    pub fn copy_from(&mut self, other: &Self) {
        self.recent.copy_from_slice(&other.recent);
    }
}

// ---- pitch ----------------------------------------------------------------------------------------

const FFT: usize = 1024;

/// How a mel spectrum spreads its 128 bands: each pitch network was trained with its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scale {
    /// RMVPE: 30 to 8000 Hz.
    Htk,
    /// FCPE: 0 to 8000 Hz, even below 1000 Hz.
    Slaney,
}

/// In steps of the Slaney scale: 200/3 Hz each below 1000 Hz, 27 per factor of 6.4 above.
const SLANEY_KNEE: f64 = 15.0;

impl Scale {
    fn mel_of(self, hz: f64) -> f64 {
        match self {
            Self::Htk => 2595.0 * (1.0 + hz / 700.0).log10(),
            Self::Slaney if hz < 1000.0 => hz * 3.0 / 200.0,
            Self::Slaney => SLANEY_KNEE + (hz / 1000.0).ln() * 27.0 / 6.4f64.ln(),
        }
    }
    fn hz_of(self, mel: f64) -> f64 {
        match self {
            Self::Htk => 700.0 * (10f64.powf(mel / 2595.0) - 1.0),
            Self::Slaney if mel < SLANEY_KNEE => mel * 200.0 / 3.0,
            Self::Slaney => 1000.0 * ((mel - SLANEY_KNEE) * 6.4f64.ln() / 27.0).exp(),
        }
    }

    /// Triangles of unit area, evenly spaced on the scale: first bin and weights of each band.
    pub fn filters(self) -> Vec<(usize, Vec<f32>)> {
        let lowest = if self == Self::Htk { 30.0 } else { 0.0 };
        let (lo, hi) = (self.mel_of(lowest), self.mel_of(8000.0));
        let edge = |i: usize| self.hz_of(lo + (hi - lo) * i as f64 / (MELS + 1) as f64);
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
}

/// Logarithmic mel spectrum, the input of a pitch network.
pub struct LogMel {
    scale: Scale,
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    filters: Vec<(usize, Vec<f32>)>,
    /// What pink noise with an rms of 1 adds to every band, on average.
    pub pink: Vec<f32>,
    frame: Vec<f32>,
    spectrum: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
    magnitude: Vec<f32>,
}

impl LogMel {
    pub fn new(scale: Scale) -> Self {
        let fft = RealFftPlanner::new().plan_fft_forward(FFT);
        let window: Vec<f32> = (0..FFT).map(|i| (0.5 - 0.5 * (2.0 * PI * i as f64 / FFT as f64).cos()) as f32).collect();
        let filters = scale.filters();
        let shape: Vec<f64> = (0..=FFT / 2).map(|k| (k as f64 * 16000.0 / FFT as f64).max(30.0).sqrt().recip()).collect();
        let energy: f64 = window.iter().map(|w| f64::from(*w).powi(2)).sum();
        let gain = (energy * FFT as f64 / (2.0 * shape.iter().map(|p| p * p).sum::<f64>())).sqrt();
        let pink = filters.iter().map(|(first, w)| (w.iter().zip(&shape[*first..]).map(|(w, p)| f64::from(*w) * p).sum::<f64>() * gain) as f32).collect();
        Self {
            scale, window, filters, pink,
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

    /// Frame `k` covers the 1024 samples from `160 k`. `floor` is the rms of pink noise that is added in effect.
    /// Writes `mel` as its network wants it: [band, frame] for `Htk`, [frame, band] for `Slaney`.
    pub fn run(&mut self, audio: &[f32], floor: f32, mel: &mut [f32]) {
        let frames = mel.len() / MELS;
        let tiny = if self.scale == Scale::Htk { 0.0 } else { 1e-9 };
        for (k, x) in audio.windows(FFT).step_by(HOP16).take(frames).enumerate() {
            self.frame.iter_mut().zip(x).zip(&self.window).for_each(|((y, x), w)| *y = x * w);
            self.fft.process_with_scratch(&mut self.frame, &mut self.spectrum, &mut self.scratch).expect("buffers made for this transform");
            self.magnitude.iter_mut().zip(&self.spectrum).for_each(|(m, c)| *m = (c.norm_sqr() + tiny).sqrt());
            for (band, ((first, weights), pink)) in self.filters.iter().zip(&self.pink).enumerate() {
                let sum: f32 = weights.iter().zip(&self.magnitude[*first..]).map(|(w, m)| w * m).sum();
                let sum = if floor > 0.0 { (sum * sum + (floor * pink).powi(2)).sqrt() } else { sum };
                mel[if self.scale == Scale::Htk { band * frames + k } else { k * MELS + band }] = sum.max(1e-5).ln();
            }
        }
    }
}

/// Class with the highest value, and that value.
fn peak(row: &[f32]) -> (usize, f32) {
    row.iter().enumerate().fold((0, f32::MIN), |best, (i, v)| if *v > best.1 { (i, *v) } else { best })
}

/// Frequency from classes with their weights and their pitch in cents above 10 Hz.
fn mean_pitch(classes: impl Iterator<Item = (f32, f64)>) -> f32 {
    let (sum, weights) = classes.fold((0.0, 0.0), |(s, n), (w, cents)| (s + f64::from(w) * cents, n + f64::from(w)));
    (10.0 * 2f64.powf(sum / weights / 1200.0)) as f32
}

/// Frequencies from RMVPE's answer [frame, class]: the mean of the nine classes around the strongest one, or 0
/// where nothing is voiced.
pub fn decode_rmvpe(salience: &[f32], hz: &mut [f32]) {
    for (row, hz) in salience.as_chunks::<BINS>().0.iter().zip(hz) {
        let (at, top) = peak(row);
        let around = row.iter().enumerate().take(at + 5).skip(at.saturating_sub(4));
        *hz = if top > 0.03 { mean_pitch(around.map(|(i, w)| (*w, 20.0 * i as f64 + 1_997.379_408_437_619))) } else { 0.0 };
    }
}

/// The same for FCPE, whose classes lie between 32.7 and 1975.5 Hz. The classes at the edges count again for those
/// beyond them.
pub fn decode_fcpe(salience: &[f32], hz: &mut [f32]) {
    let cents = |hz: f64| 1200.0 * (hz / 10.0).log2();
    let (low, high) = (cents(32.7), cents(1975.5));
    for (row, hz) in salience.as_chunks::<BINS>().0.iter().zip(hz) {
        let (at, top) = peak(row);
        let around = (0..9).map(|i| (at + i).saturating_sub(4).min(BINS - 1));
        *hz = if top > 0.05 { mean_pitch(around.map(|i| (row[i], low + (high - low) * i as f64 / (BINS - 1) as f64))) } else { 0.0 };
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

/// See [`Noise::place`].
pub type Place = (u64, Option<f32>);

impl Noise {
    pub fn new(seed: u64) -> Self {
        Self::Generated { state: seed, spare: None }
    }

    /// Where it stands, to go back there: the same stream then gets the same noise.
    pub fn place(&self) -> Place {
        match self {
            Self::Generated { state, spare } => (*state, *spare),
            Self::Recorded { at, .. } => (*at as u64, None),
        }
    }
    pub fn go_to(&mut self, place: Place) {
        match self {
            Self::Generated { state, spare } => (*state, *spare) = place,
            Self::Recorded { at, .. } => *at = place.0 as usize,
        }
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

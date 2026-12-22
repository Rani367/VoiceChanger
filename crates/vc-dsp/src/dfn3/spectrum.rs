//! From sound to spectrum and back, and what the network wants to know about a spectrum.

use super::net::{BANDS, FINE};
use realfft::num_complex::Complex32;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};
use std::f64::consts::PI;
use std::sync::Arc;

pub const HOP: usize = 480;
const SIZE: usize = 2 * HOP;
pub const BINS: usize = HOP + 1;

pub type Spectrum = [Complex32; BINS];

/// Overlapping frames of 20 ms, Vorbis window on both sides.
pub struct Frames {
    forward: Arc<dyn RealToComplex<f32>>,
    inverse: Arc<dyn ComplexToReal<f32>>,
    scratch: Box<[Complex32]>,
    window: [f32; SIZE],
    time: [f32; SIZE],
    last_in: [f32; HOP],
    last_out: [f32; HOP],
}

impl Frames {
    pub fn new() -> Self {
        let mut planner = RealFftPlanner::new();
        let (forward, inverse) = (
            planner.plan_fft_forward(SIZE),
            planner.plan_fft_inverse(SIZE),
        );
        let scratch = forward.get_scratch_len().max(inverse.get_scratch_len());
        Self {
            forward,
            inverse,
            scratch: vec![Complex32::default(); scratch].into(),
            window: std::array::from_fn(|i| {
                let s = (PI * (i as f64 + 0.5) / SIZE as f64).sin();
                (0.5 * PI * s * s).sin() as f32
            }),
            time: [0.0; SIZE],
            last_in: [0.0; HOP],
            last_out: [0.0; HOP],
        }
    }

    pub fn reset(&mut self) {
        self.last_in.fill(0.0);
        self.last_out.fill(0.0);
    }

    pub fn analyse(&mut self, audio: &[f32; HOP], spectrum: &mut Spectrum) {
        self.time[..HOP].copy_from_slice(&self.last_in);
        self.time[HOP..].copy_from_slice(audio);
        self.last_in = *audio;
        self.time
            .iter_mut()
            .zip(&self.window)
            .for_each(|(x, w)| *x *= w);
        self.forward
            .process_with_scratch(&mut self.time, spectrum, &mut self.scratch)
            .expect("sizes are fixed");
        spectrum.iter_mut().for_each(|x| *x /= SIZE as f32);
    }

    /// Uses `spectrum` as scratch.
    pub fn synthesise(&mut self, spectrum: &mut Spectrum, audio: &mut [f32; HOP]) {
        spectrum[0].im = 0.0;
        spectrum[BINS - 1].im = 0.0;
        self.inverse
            .process_with_scratch(spectrum, &mut self.time, &mut self.scratch)
            .expect("sizes are fixed");
        self.time
            .iter_mut()
            .zip(&self.window)
            .for_each(|(x, w)| *x *= w);
        for i in 0..HOP {
            audio[i] = self.last_out[i] + self.time[i];
            self.last_out[i] = self.time[HOP + i];
        }
    }
}

/// Bins in each band.
fn band_widths() -> [usize; BANDS] {
    let to_erb = |hz: f32| 9.265 * (hz / (24.7 * 9.265)).ln_1p();
    let to_hz = |erb: f32| 24.7 * 9.265 * ((erb / 9.265).exp() - 1.0);
    let step = to_erb(24_000.0) / BANDS as f32;
    let mut widths = [0usize; BANDS];
    // At least two bins each; what the low bands take too much, the next ones give back.
    let (mut previous, mut owed) = (0, 0);
    for (i, width) in widths.iter_mut().enumerate() {
        let end = (to_hz((i + 1) as f32 * step) / 50.0).round() as i32;
        let wanted = end - previous - owed;
        *width = wanted.max(2) as usize;
        owed = (2 - wanted).max(0);
        previous = end;
    }
    let others: usize = widths[..BANDS - 1].iter().sum();
    widths[BANDS - 1] = BINS - others;
    widths
}

/// Band levels and low bins, each relative to its own running average.
pub struct Features {
    pub widths: [usize; BANDS],
    band_mean: [f32; BANDS],
    fine_mean: [f32; FINE],
    pub bands: [f32; BANDS],
    pub re: [f32; FINE],
    pub im: [f32; FINE],
}

impl Features {
    pub fn new() -> Self {
        let mut features = Self {
            widths: band_widths(),
            band_mean: [0.0; BANDS],
            fine_mean: [0.0; FINE],
            bands: [0.0; BANDS],
            re: [0.0; FINE],
            im: [0.0; FINE],
        };
        features.reset();
        features
    }

    pub fn reset(&mut self) {
        // The averages the network was trained to start from.
        let between = |a: f32, b: f32, n: usize, i: usize| a + (b - a) * i as f32 / (n - 1) as f32;
        self.band_mean = std::array::from_fn(|i| between(-60.0, -90.0, BANDS, i));
        self.fine_mean = std::array::from_fn(|i| between(0.001, 0.0001, FINE, i));
    }

    pub fn update(&mut self, spectrum: &Spectrum) {
        const KEEP: f32 = 0.99;
        let mut rest = &spectrum[..];
        for i in 0..BANDS {
            let (band, others) = rest.split_at(self.widths[i]);
            rest = others;
            let power = band.iter().map(|x| x.norm_sqr()).sum::<f32>() / band.len() as f32;
            let db = 10.0 * (power + 1e-10).log10();
            self.band_mean[i] = KEEP * self.band_mean[i] + (1.0 - KEEP) * db;
            self.bands[i] = (db - self.band_mean[i]) / 40.0;
        }
        for i in 0..FINE {
            let x = spectrum[i];
            // The floor keeps silence finite, also where tiny numbers are flushed to zero.
            let mean = KEEP * self.fine_mean[i] + (1.0 - KEEP) * x.norm();
            self.fine_mean[i] = mean.max(2.0 * f32::MIN_POSITIVE);
            let scale = 1.0 / self.fine_mean[i].sqrt();
            (self.re[i], self.im[i]) = (x.re * scale, x.im * scale);
        }
    }
}

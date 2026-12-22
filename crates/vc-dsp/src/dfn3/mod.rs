//! DeepFilterNet3: removes everything that is not a voice, from 48 kHz audio in frames of 10 ms, 30 ms late.
//! See `NOTICE.md` for its origin.

mod kernel;
mod net;
mod spectrum;
mod weights;

use net::{BANDS, Network, ORDER};
use realfft::num_complex::Complex32;
pub use spectrum::HOP;
use spectrum::{BINS, Features, Frames, Spectrum};

/// Frames the network sees beyond the one it returns.
const AHEAD: usize = 2;
/// One frame of overlap plus the frames ahead.
pub const DELAY: usize = (1 + AHEAD) * HOP;

pub struct Enhancer {
    frames: Frames,
    features: Features,
    net: Box<Network>,
    /// Oldest first.
    past: Box<[Spectrum; ORDER]>,
    clean: Box<Spectrum>,
    gains: [f32; BANDS],
}

impl Enhancer {
    pub fn new() -> Self {
        Self {
            frames: Frames::new(),
            features: Features::new(),
            net: Network::new(),
            past: Box::new([[Complex32::default(); BINS]; ORDER]),
            clean: Box::new([Complex32::default(); BINS]),
            gains: [0.0; BANDS],
        }
    }

    pub fn reset(&mut self) {
        self.frames.reset();
        self.features.reset();
        self.net.reset();
        self.past.fill([Complex32::default(); BINS]);
    }

    /// Replaces a frame by the clean voice of [`DELAY`] samples ago. Returns the signal-to-noise ratio of the
    /// newest frame in dB, -15 to 35.
    pub fn process(&mut self, audio: &mut [f32; HOP]) -> f32 {
        self.past.rotate_left(1);
        let newest = &mut self.past[ORDER - 1];
        self.frames.analyse(audio, newest);
        self.features.update(newest);
        let snr = self
            .net
            .encode(&self.features.bands, &self.features.re, &self.features.im);

        // Below -10 dB there is only noise, above 30 dB there is none. (The original also skips the filter from 20
        // to 30 dB. The gains it would replace were never trained to stand alone: that dims loud speech by 12 dB.)
        let noisy = &self.past[ORDER - 1 - AHEAD];
        if snr < -10.0 {
            self.clean.fill(Complex32::default());
        } else if snr > 30.0 {
            *self.clean = *noisy;
        } else {
            self.net.gains(&mut self.gains);
            let mut bins = self.clean.iter_mut().zip(noisy);
            for (&width, &gain) in self.features.widths.iter().zip(&self.gains) {
                bins.by_ref()
                    .take(width)
                    .for_each(|(clean, x)| *clean = x * gain);
            }
            for (bin, taps) in self.net.filter().iter().enumerate() {
                let frames = self.past.iter().zip(taps.as_chunks::<2>().0);
                self.clean[bin] = frames
                    .map(|(frame, &[re, im])| frame[bin] * Complex32::new(re, im))
                    .sum();
            }
        }
        self.frames.synthesise(&mut self.clean, audio);
        snr
    }
}

//! What the visualiser shows, measured on the audio thread and read by the user interface at any time.

use crate::RATE;
use crate::fx::parts::sane;
use crate::fx::pitch::Pitch;
use realfft::num_complex::Complex32;
use realfft::{RealFftPlanner, RealToComplex};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

pub const BANDS: usize = 32;

/// One look at the sound.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Features {
    /// RMS level in dBFS, quick up and slow down. -100 is silence.
    pub level_db: f32,
    /// Highest sample of the last 10 ms in dBFS. At 0 the microphone clips.
    pub peak_db: f32,
    /// 80 Hz to 12 kHz in equal musical steps, 0..1, smoothed, treble lifted so that speech fills the picture.
    pub bands: [f32; BANDS],
    /// In Hz; keeps its last value while nothing is voiced. 0 before the first voice.
    pub pitch: f32,
    pub voiced: bool,
    /// Grows by one whenever a syllable starts.
    pub onsets: u32,
}

#[derive(Default)]
struct Shared {
    level: AtomicU32,
    peak: AtomicU32,
    bands: [AtomicU32; BANDS],
    pitch: AtomicU32,
    voiced: AtomicU32,
    onsets: AtomicU32,
}

/// The reading side. Never blocks, cheap to clone. A look may mix two moments 10 ms apart, which nobody can see.
#[derive(Clone)]
pub struct MeterReader(Arc<Shared>);

impl MeterReader {
    pub fn read(&self) -> Features {
        let float = |x: &AtomicU32| f32::from_bits(x.load(Relaxed));
        let s = &self.0;
        Features {
            level_db: float(&s.level),
            peak_db: float(&s.peak),
            bands: std::array::from_fn(|b| float(&s.bands[b])),
            pitch: float(&s.pitch),
            voiced: s.voiced.load(Relaxed) != 0,
            onsets: s.onsets.load(Relaxed),
        }
    }
}

/// The measuring side. Works every 10 ms, so feed it where blocks are short: of a long block only the end shows.
pub struct Meter {
    shared: Arc<Shared>,
    pitch: Pitch,
    fft: Arc<dyn RealToComplex<f32>>,
    window: Box<[f32]>,
    recent: Box<[f32]>,
    time: Box<[f32]>,
    spectrum: Box<[Complex32]>,
    scratch: Box<[Complex32]>,
    filled: usize,
    /// First and last FFT bin of each band, in fractions, and the lift of the treble in dB.
    edges: [(f32, f32, f32); BANDS],
    power: f32,
    last: [f32; BANDS],
    smooth: [f32; BANDS],
    /// Usual change of the bands between two looks, to tell a start from a flutter.
    flutter: f32,
    since_onset: u32,
}

const SIZE: usize = 1024;
const HOP: usize = 480;

fn db(power: f32) -> f32 {
    10.0 * (power + 1e-10).log10()
}

impl Meter {
    pub fn new() -> Self {
        let fft = RealFftPlanner::new().plan_fft_forward(SIZE);
        let hann =
            |i: usize| 0.5 - 0.5 * (std::f32::consts::TAU * (i as f32 + 0.5) / SIZE as f32).cos();
        let hz = |step: f32| 80.0 * (12_000.0f32 / 80.0).powf(step / BANDS as f32);
        let edges = std::array::from_fn(|b| {
            let (from, to) = (hz(b as f32), hz(b as f32 + 1.0));
            let lift = 4.0 * (hz(b as f32 + 0.5) / 500.0).log2().max(0.0);
            (from * SIZE as f32 / RATE, to * SIZE as f32 / RATE, lift)
        });
        let meter = Self {
            shared: Arc::default(),
            pitch: Pitch::new(60.0),
            window: (0..SIZE).map(hann).collect(),
            recent: vec![0.0; SIZE].into(),
            time: vec![0.0; SIZE].into(),
            spectrum: fft.make_output_vec().into(),
            scratch: fft.make_scratch_vec().into(),
            fft,
            filled: 0,
            edges,
            power: 0.0,
            last: [0.0; BANDS],
            smooth: [0.0; BANDS],
            flutter: 0.0,
            since_onset: 100,
        };
        meter.publish_level(0.0);
        meter
    }

    pub fn reader(&self) -> MeterReader {
        MeterReader(self.shared.clone())
    }

    pub fn measure(&mut self, mut audio: &[f32]) {
        while !audio.is_empty() {
            let (now, later) = audio.split_at(audio.len().min(HOP - self.filled));
            let from = SIZE - HOP + self.filled;
            for (recent, &x) in self.recent[from..].iter_mut().zip(now) {
                *recent = sane(x);
                self.pitch.push(*recent);
            }
            self.filled += now.len();
            audio = later;
            if self.filled == HOP {
                self.filled = 0;
                self.look();
                self.recent.copy_within(HOP.., 0);
            }
        }
    }

    fn look(&mut self) {
        let new = &self.recent[SIZE - HOP..];
        let power = new.iter().map(|x| x * x).sum::<f32>() / HOP as f32;
        self.power += (power - self.power) * if power > self.power { 0.6 } else { 0.08 };
        self.publish_level(new.iter().fold(0.0, |m, x| m.max(x.abs())));
        let hz = self.pitch.hz();
        self.shared.voiced.store(hz.is_some() as u32, Relaxed);
        if let Some(hz) = hz {
            self.shared.pitch.store(hz.to_bits(), Relaxed);
        }

        for ((t, x), w) in self.time.iter_mut().zip(&self.recent).zip(&self.window) {
            *t = x * w;
        }
        self.fft
            .process_with_scratch(&mut self.time, &mut self.spectrum, &mut self.scratch)
            .expect("sizes are fixed");
        let mut rise = 0.0;
        for (b, &(from, to, lift)) in self.edges.iter().enumerate() {
            // Whole bins inside the band; the low bands are narrower than a bin and take the nearest.
            let first = (from + 0.5) as usize;
            let last = ((to - 0.5) as usize).max(first);
            let sum: f32 = self.spectrum[first..=last]
                .iter()
                .map(|x| x.norm_sqr())
                .sum();
            // -70 dBFS is the floor of the picture, -10 its top.
            let level = db(sum / (0.1875 * (SIZE as f32).powi(2))) + lift;
            let height = ((level + 70.0) / 60.0).clamp(0.0, 1.0);
            rise += (height - self.last[b]).max(0.0) / BANDS as f32;
            self.last[b] = height;
            self.smooth[b] +=
                (height - self.smooth[b]) * if height > self.smooth[b] { 0.55 } else { 0.1 };
            self.shared.bands[b].store(self.smooth[b].to_bits(), Relaxed);
        }

        self.since_onset += 1;
        if rise > 0.04 && rise > 2.5 * self.flutter && self.since_onset > 10 {
            self.since_onset = 0;
            self.shared.onsets.fetch_add(1, Relaxed);
        }
        self.flutter += (rise - self.flutter) * 0.05;
    }

    fn publish_level(&self, peak: f32) {
        self.shared.level.store(db(self.power).to_bits(), Relaxed);
        self.shared.peak.store(db(peak * peak).to_bits(), Relaxed);
    }
}

impl Default for Meter {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::testing::{glide, sine, vowel};

    fn at(level_db: f32, audio: Vec<f32>) -> Vec<f32> {
        audio
            .into_iter()
            .map(|x| x * crate::fx::parts::gain(level_db))
            .collect()
    }

    fn look(audio: &[f32]) -> Features {
        let mut meter = Meter::new();
        audio.chunks(256).for_each(|b| meter.measure(b));
        meter.reader().read()
    }

    #[test]
    fn silence_is_empty() {
        for f in [Meter::new().reader().read(), look(&[0.0; 48_000])] {
            assert_eq!(
                (f.level_db, f.peak_db, f.onsets, f.voiced, f.pitch),
                (-100.0, -100.0, 0, false, 0.0)
            );
            assert_eq!(f.bands, [0.0; BANDS]);
        }
    }

    #[test]
    fn levels_are_calibrated() {
        let f = look(&at(-20.0, sine(1000.0, 48_000)));
        assert!(
            (f.level_db + 23.01).abs() < 0.1 && (f.peak_db + 20.0).abs() < 0.1,
            "{f:?}"
        );
    }

    #[test]
    fn a_tone_lights_its_own_band() {
        for hz in [100.0, 200.0, 440.0, 1000.0, 3000.0, 9000.0f32] {
            let f = look(&at(-20.0, sine(hz, 48_000)));
            let want = BANDS as f32 * (hz / 80.0).ln() / (12_000.0f32 / 80.0).ln();
            let top = (0..BANDS)
                .max_by(|&a, &b| f.bands[a].total_cmp(&f.bands[b]))
                .unwrap();
            assert!(
                (top as f32 + 0.5 - want).abs() < 2.0,
                "{hz} Hz lights band {top}, not {want}"
            );
            let lit = f.bands.iter().filter(|&&b| b > f.bands[top] - 0.2).count();
            assert!(
                lit <= if hz < 300.0 { 9 } else { 3 },
                "{hz} Hz lights {lit} bands"
            );
        }
    }

    #[test]
    fn pitch_and_voice_are_reported() {
        let f = look(&vowel(180.0, [600.0, 1300.0, 2500.0], 24_000));
        assert!(f.voiced && (f.pitch - 180.0).abs() < 2.0, "{f:?}");
        let f = look(&crate::fx::testing::noise(24_000));
        assert!(!f.voiced);
    }

    #[test]
    fn every_syllable_is_one_onset() {
        let mut syllable = glide(150.0, 120.0, 9600).0;
        syllable
            .iter_mut()
            .enumerate()
            .for_each(|(i, x)| *x *= (i.min(9600 - i) as f32 / 480.0).min(1.0));
        syllable.resize(14_400, 0.0);
        let f = look(&syllable.repeat(12));
        assert!((12..=13).contains(&f.onsets), "{}", f.onsets);
    }

    #[test]
    fn block_size_does_not_matter_and_other_threads_can_read() {
        let audio = glide(120.0, 200.0, 48_000).0;
        let mut meter = Meter::new();
        let reader = meter.reader();
        audio.chunks(1000).for_each(|b| meter.measure(b));
        let seen = std::thread::spawn(move || reader.read()).join().unwrap();
        assert_eq!(seen, look(&audio));
    }
}

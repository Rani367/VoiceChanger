//! How high a person speaks: pitch of voiced frames, and its distribution over time.
//!
//! Runs on the control thread or in jobs, never on the audio path.

use crate::level::{RATE, db, rms};
use vc_voice::PitchRange;

/// Pitch is measured at 16 kHz.
const DOWN: usize = 3;
const LOW_RATE: f32 = RATE as f32 / DOWN as f32;
/// 20 ms between frames, 32 ms looked at, 55 to 600 Hz.
const HOP: usize = 320;
const WINDOW: usize = 512;
const LAGS: (usize, usize) = (26, 290);
/// Similarity of neighbouring periods from which a frame counts as voiced.
const CLEAR: f32 = 0.7;

pub const FRAME_SECONDS: f32 = HOP as f32 / LOW_RATE;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    /// `None` for silence, noise and unvoiced sounds.
    pub hz: Option<f32>,
}

pub struct Meter {
    taps: Vec<f32>,
    /// Input at [`RATE`] not yet decimated, starting with the filter's history.
    raw: Vec<f32>,
    low: Vec<f32>,
    last: Option<f32>,
}

impl Default for Meter {
    fn default() -> Self {
        // Windowed sinc, 1.5 kHz: keeps the first harmonics and drops what confuses the comparison.
        let (n, fc) = (61usize, 1500.0 / RATE as f32);
        let mid = (n / 2) as f32;
        let mut taps: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f32 - mid;
                let sinc = if t == 0.0 { 2.0 * fc } else { (std::f32::consts::TAU * fc * t).sin() / (std::f32::consts::PI * t) };
                sinc * (0.5 + 0.5 * (std::f32::consts::PI * t / (mid + 1.0)).cos())
            })
            .collect();
        let sum: f32 = taps.iter().sum();
        taps.iter_mut().for_each(|t| *t /= sum);
        Self { taps, raw: Vec::new(), low: Vec::new(), last: None }
    }
}

impl Meter {
    /// Takes audio at [`RATE`] and reports every finished frame.
    pub fn feed(&mut self, x: &[f32], mut each: impl FnMut(Frame)) {
        self.raw.extend_from_slice(x);
        let mut at = 0;
        while at + self.taps.len() <= self.raw.len() {
            self.low.push(self.raw[at..at + self.taps.len()].iter().zip(&self.taps).map(|(a, b)| a * b).sum());
            at += DOWN;
        }
        self.raw.drain(..at);
        let need = WINDOW + LAGS.1 + 1;
        let mut at = 0;
        while at + need <= self.low.len() {
            let hz = period(&self.low[at..at + need]).map(|p| LOW_RATE / p);
            // An isolated jump is a wrong octave, not a person: believe a pitch when the next agrees.
            let steady = matches!((hz, self.last), (Some(a), Some(b)) if (a / b).log2().abs() < 0.2);
            self.last = hz;
            each(Frame { hz: hz.filter(|_| steady) });
            at += HOP;
        }
        self.low.drain(..at);
    }
}

/// Period in samples, after McLeod and Wyvill: normalised square difference, first strong peak.
fn period(x: &[f32]) -> Option<f32> {
    if db(rms(&x[..WINDOW])) < -60.0 {
        return None;
    }
    let similarity = |lag: usize| {
        let (mut ab, mut aa) = (0.0f32, 1e-9f32);
        for (a, b) in x[..WINDOW].iter().zip(&x[lag..lag + WINDOW]) {
            ab += a * b;
            aa += a * a + b * b;
        }
        2.0 * ab / aa
    };
    // Start where the peak around lag zero has ended.
    let start = (1..LAGS.1).find(|l| similarity(*l) < 0.0)?.max(LAGS.0);
    let n: Vec<f32> = (start - 1..=LAGS.1 + 1).map(similarity).collect();
    let peaks: Vec<usize> = (1..n.len() - 1).filter(|&i| n[i] > n[i - 1] && n[i] >= n[i + 1] && n[i] > 0.0).collect();
    let best = peaks.iter().map(|&i| n[i]).fold(0.0, f32::max);
    if best < CLEAR {
        return None;
    }
    let i = *peaks.iter().find(|&&i| n[i] > 0.9 * best)?;
    let (a, b, c) = (n[i - 1], n[i], n[i + 1]);
    Some((start - 1 + i) as f32 + 0.5 * (a - c) / (a - 2.0 * b + c).min(-1e-9))
}

/// Quarter-semitone bins from 50 Hz.
const BINS: usize = 192;
const PER_OCTAVE: f32 = 48.0;
const BOTTOM: f32 = 50.0;
/// Voiced speech after which old speech counts half, seconds.
const HALF_LIFE: f32 = 60.0;
/// Voiced speech needed before the numbers mean anything, seconds. A read sentence has one to three:
/// asking for three would leave every fifth reader without a match (measured on 116 speakers).
pub const ENOUGH: f32 = 1.0;

/// Where a speaker's pitch lies. Slowly forgets, so it follows a voice that changes over the day.
#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    bins: Vec<f32>,
    keep: f32,
}

impl Default for Profile {
    fn default() -> Self {
        Self { bins: vec![0.0; BINS], keep: 0.5f32.powf(FRAME_SECONDS / HALF_LIFE) }
    }
}

impl Profile {
    /// Continues from a remembered result, worth ten seconds of speech.
    pub fn remembered(r: PitchRange) -> Self {
        let mut p = Self::default();
        for (hz, share) in [(r.low, 0.15), (r.median, 0.7), (r.high, 0.15)] {
            p.bins[bin(hz)] += 10.0 * share;
        }
        p
    }
    pub fn add(&mut self, hz: f32) {
        self.bins.iter_mut().for_each(|b| *b *= self.keep);
        self.bins[bin(hz)] += FRAME_SECONDS;
    }
    /// Voiced speech behind the numbers.
    pub fn seconds(&self) -> f32 {
        self.bins.iter().sum()
    }
    fn at(&self, share: f32) -> f32 {
        let mut left = share * self.seconds();
        for (i, b) in self.bins.iter().enumerate() {
            if *b > 0.0 && left <= *b {
                return BOTTOM * 2f32.powf((i as f32 + left / b) / PER_OCTAVE);
            }
            left -= b;
        }
        BOTTOM
    }
    pub fn range(&self) -> Option<PitchRange> {
        (self.seconds() >= ENOUGH).then(|| PitchRange { low: self.at(0.1), median: self.at(0.5), high: self.at(0.9) })
    }
}

fn bin(hz: f32) -> usize {
    ((hz / BOTTOM).log2() * PER_OCTAVE).clamp(0.0, BINS as f32 - 1.0) as usize
}

/// Pitch of a recording that comes in pieces at [`RATE`].
pub struct Listener {
    meter: Meter,
    profile: Profile,
}

impl Default for Listener {
    fn default() -> Self {
        // Nothing is forgotten: the beginning counts as much as the end.
        Self { meter: Meter::default(), profile: Profile { keep: 1.0, ..Default::default() } }
    }
}

impl Listener {
    pub fn feed(&mut self, x: &[f32]) {
        let profile = &mut self.profile;
        self.meter.feed(x, |f| f.hz.into_iter().for_each(|hz| profile.add(hz)));
    }
    pub fn range(&self) -> Option<PitchRange> {
        self.profile.range()
    }
}

/// Pitch of a whole recording at [`RATE`].
pub fn of(x: &[f32]) -> Option<PitchRange> {
    while_on(x, |_| true)
}

/// The same for as long as `go_on` allows. It gets 0..1.
pub fn while_on(x: &[f32], mut go_on: impl FnMut(f32) -> bool) -> Option<PitchRange> {
    let mut l = Listener::default();
    for (i, part) in x.chunks(RATE as usize).enumerate() {
        if !go_on((i * RATE as usize) as f32 / x.len() as f32) {
            break;
        }
        l.feed(part);
    }
    l.range()
}

/// Whether these numbers can be a person's. Files may contain anything.
pub fn sane(r: &PitchRange) -> bool {
    40.0 <= r.low && r.low <= r.median && r.median <= r.high && r.high <= 1000.0
}

/// Largest shift ever applied, and the one from which a voice stops being a good match. With 14 at most, deep speakers
/// got high voices up to five semitones too low, which were less like the voice they had chosen (`docs/proof.md`).
pub const MOST: f32 = 24.0;
pub const FAR: f32 = 12.0;

/// Semitones from the user's pitch to the voice's.
pub fn shift(user: PitchRange, voice: PitchRange) -> f32 {
    (12.0 * (voice.median / user.median).log2()).clamp(-MOST, MOST)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::speech;

    #[test]
    fn measures_speech_of_any_height() {
        for hz in [75.0, 110.0, 165.0, 220.0, 330.0] {
            let r = of(&speech(hz, 8.0, 0.2, 1)).expect("voiced");
            let off = 12.0 * (r.median / hz).log2();
            assert!(off.abs() < 0.5, "{hz} Hz measured as {} ({off:.2} semitones)", r.median);
            assert!(r.low < r.median && r.median < r.high && r.high / r.low < 1.8, "{r:?}");
        }
    }

    #[test]
    fn noise_silence_and_short_speech_give_no_pitch() {
        let mut rng = vc_audio::sim::Rng::new(3);
        assert_eq!(of(&(0..480_000).map(|_| 0.1 * rng.gauss() as f32).collect::<Vec<_>>()), None);
        assert_eq!(of(&vec![0.0; 480_000]), None);
        assert_eq!(of(&speech(150.0, 0.8, 0.2, 1)), None, "too little to tell");
    }

    #[test]
    fn shift_is_the_distance_between_medians() {
        let r = |m| PitchRange { low: m * 0.8, median: m, high: m * 1.3 };
        assert!((shift(r(120.0), r(210.0)) - 9.69).abs() < 0.01);
        // A deep man reaches the highest voice of the library, and nobody goes through the roof.
        assert!((shift(r(77.0), r(260.0)) - 21.1).abs() < 0.1 && (shift(r(260.0), r(70.0)) + 22.7).abs() < 0.1);
        assert_eq!(shift(r(50.0), r(400.0)), MOST);
        assert!((Profile::remembered(r(120.0)).range().unwrap().median / 120.0 - 1.0).abs() < 0.02);
    }
}

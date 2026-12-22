//! Listens while the user reads a line: helps with the level, notices the end, measures the voice.

use crate::{
    level::{RATE, db, peak, rms},
    pitch,
};
use vc_voice::PitchRange;

/// 10 ms.
const FRAME: usize = RATE as usize / 100;
const SECONDS: f32 = 0.01;
/// Digital silence for this long means that the system does not let us hear the microphone.
pub const DEAD_SECONDS: f32 = 1.5;
/// A pause this long after enough speech is the end.
const PAUSE: f32 = 1.0;
/// Without any speech, say so after this time and give up after the other.
const PATIENCE: f32 = 5.0;
const GIVE_UP: f32 = 25.0;
/// Speech below this level (dBFS, RMS) is hard to clean.
const QUIET: f32 = -42.0;
/// Speech less than this far above the noise is hard to convert.
const NOISY: f32 = 15.0;

/// What would help the recording most right now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Hint {
    #[default]
    Good,
    /// Exact zeros: a missing permission or a hardware mute switch.
    Dead,
    /// The microphone works, but nobody speaks.
    Waiting,
    TooQuiet,
    Clipping,
    Noisy,
}

/// Measurements of a finished recording.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Report {
    pub hint: Hint,
    /// dBFS.
    pub speech_level: f32,
    pub noise_level: f32,
    pub peak: f32,
    pub speech_seconds: f32,
    /// `None` when too little was voiced, see [`pitch::ENOUGH`].
    pub pitch: Option<PitchRange>,
}

pub struct Coach {
    /// How long the text should take, seconds.
    expected: f32,
    rest: Vec<f32>,
    /// Level of every frame, dBFS.
    levels: Vec<f32>,
    zeros: f32,
    speech: f32,
    /// Since the last speech.
    pause: f32,
    clipped: usize,
    peak: f32,
    meter: pitch::Meter,
    profile: pitch::Profile,
}

impl Coach {
    pub fn new(expected: f32) -> Self {
        Self {
            expected, rest: Vec::new(), levels: Vec::new(), zeros: 0.0, speech: 0.0, pause: 0.0, clipped: 0, peak: 0.0,
            meter: Default::default(), profile: Default::default(),
        }
    }

    pub fn feed(&mut self, x: &[f32]) {
        self.rest.extend_from_slice(x);
        let whole = self.rest.len() / FRAME * FRAME;
        let before = self.levels.len();
        for f in self.rest[..whole].as_chunks::<FRAME>().0 {
            let p = peak(f);
            self.peak = self.peak.max(p);
            self.zeros = if p == 0.0 { self.zeros + SECONDS } else { 0.0 };
            if p == 0.0 {
                continue;
            }
            // One loud sample is no distortion; flat tops are.
            self.clipped += f.windows(3).filter(|w| w.iter().all(|v| v.abs() > 0.985)).count();
            self.levels.push(db(rms(f)));
        }
        let profile = &mut self.profile;
        self.meter.feed(&self.rest[..whole], |f| f.hz.into_iter().for_each(|hz| profile.add(hz)));
        self.rest.drain(..whole);
        let floor = self.noise();
        for &l in &self.levels[before..] {
            if l > (floor + 10.0).max(-58.0) {
                self.speech += SECONDS;
                self.pause = 0.0;
            } else {
                self.pause += SECONDS;
            }
        }
    }

    /// Level that is exceeded nine tenths of the time: people pause between words.
    fn noise(&self) -> f32 {
        let mut l = self.levels.clone();
        if l.len() < 30 {
            // The first moments are before the first word.
            return l.iter().copied().fold(-60.0, f32::min);
        }
        let n = l.len() / 10;
        *l.select_nth_unstable_by(n, f32::total_cmp).1
    }

    fn speech_level(&self) -> f32 {
        let gate = (self.noise() + 10.0).max(-58.0);
        let (sum, n) = self.levels.iter().filter(|l| **l > gate).fold((0.0, 0), |(s, n), l| (s + 10f32.powf(l / 10.0), n + 1));
        if n == 0 { -120.0 } else { 10.0 * (sum / n as f32).log10() }
    }

    /// 0..1: how much of the text has been read, judged by time spent speaking.
    pub fn progress(&self) -> f32 {
        (self.speech / (self.expected * 0.85)).min(1.0)
    }

    pub fn hint(&self) -> Hint {
        let heard = self.levels.len() as f32 * SECONDS;
        if self.zeros >= DEAD_SECONDS {
            Hint::Dead
        } else if self.clipped > 20 {
            Hint::Clipping
        } else if self.speech < 0.5 {
            if heard > PATIENCE { Hint::Waiting } else { Hint::Good }
        } else if self.speech_level() < QUIET {
            Hint::TooQuiet
        } else if self.speech_level() - self.noise() < NOISY && heard > 2.0 {
            Hint::Noisy
        } else {
            Hint::Good
        }
    }

    /// The reader has finished, or never began.
    pub fn done(&self) -> bool {
        let heard = self.levels.len() as f32 * SECONDS + self.zeros;
        let enough = self.speech >= 1.5 && self.pause >= if self.progress() > 0.6 { PAUSE } else { 2.5 * PAUSE };
        enough || heard > GIVE_UP.max(3.0 * self.expected)
    }

    pub fn report(&self) -> Report {
        Report {
            hint: match self.hint() {
                Hint::Good if self.speech < 1.5 => Hint::Waiting,
                h => h,
            },
            speech_level: self.speech_level(), noise_level: self.noise(), peak: db(self.peak), speech_seconds: self.speech,
            pitch: self.profile.range(),
        }
    }
}

/// The part from just before the first word to just after the last one.
pub fn trim(x: &[f32]) -> std::ops::Range<usize> {
    let levels: Vec<f32> = x.chunks(FRAME).map(|f| db(rms(f))).collect();
    let mut sorted = levels.clone();
    sorted.sort_by(f32::total_cmp);
    let Some(floor) = sorted.get(sorted.len() / 10) else { return 0..0 };
    let gate = (floor + 10.0).max(-58.0);
    let loud = |l: &f32| *l > gate;
    let (Some(a), Some(b)) = (levels.iter().position(loud), levels.iter().rposition(loud)) else { return 0..x.len() };
    a.saturating_sub(15) * FRAME..((b + 30) * FRAME).min(x.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::speech;
    use vc_audio::sim::Rng;

    /// Half a second of room, speech, then the room again; fed in pieces as from a live microphone.
    fn listen(speech: &[f32], noise: f32, expected: f32) -> (Coach, Option<f32>) {
        let mut rng = Rng::new(11);
        let mut x = vec![0.0; 24_000];
        x.extend_from_slice(speech);
        x.extend(vec![0.0; 48_000 * 30]);
        let mut c = Coach::new(expected);
        for (i, part) in x.chunks(960).enumerate() {
            c.feed(&part.iter().map(|v| (v + noise * rng.gauss() as f32).clamp(-1.0, 1.0)).collect::<Vec<_>>());
            if c.done() {
                return (c, Some(i as f32 * 0.02));
            }
        }
        (c, None)
    }

    #[test]
    fn a_good_reading_ends_by_itself_and_is_measured() {
        let (c, end) = listen(&speech(118.0, 6.0, 0.3, 2), 3e-4, 6.0);
        let r = c.report();
        assert_eq!(r.hint, Hint::Good, "{r:?}");
        let end = end.expect("stops by itself");
        assert!((7.0..8.6).contains(&end), "stopped after {end} s, speech ended at 6.5 s");
        assert!((12.0 * (r.pitch.unwrap().median / 118.0).log2()).abs() < 0.7, "{r:?}");
        assert!((r.noise_level + 70.0).abs() < 3.0, "{r:?}");
        assert!(c.progress() > 0.9);
    }

    #[test]
    fn every_problem_gets_its_own_hint() {
        let said = speech(150.0, 6.0, 0.3, 3);
        let times = |g: f32| said.iter().map(|x| x * g).collect::<Vec<_>>();
        assert_eq!(listen(&times(0.05), 3e-5, 6.0).0.report().hint, Hint::TooQuiet);
        assert_eq!(listen(&times(8.0), 3e-4, 6.0).0.report().hint, Hint::Clipping);
        assert_eq!(listen(&times(1.0), 0.02, 6.0).0.report().hint, Hint::Noisy);
        let (c, end) = listen(&[], 3e-4, 6.0);
        assert_eq!((c.report().hint, end.is_some()), (Hint::Waiting, true), "nobody speaks: give up in the end");
        let (c, _) = listen(&[], 0.0, 6.0);
        assert_eq!(c.report().hint, Hint::Dead);
    }

    /// A slow reader who stops to think is not cut off after the first words.
    #[test]
    fn a_pause_in_the_middle_is_not_the_end() {
        let mut x = speech(200.0, 1.8, 0.3, 4);
        x.extend(vec![0.0; 72_000]);
        x.extend(speech(200.0, 4.0, 0.3, 5));
        let end = listen(&x, 3e-4, 6.0).1.unwrap();
        assert!(end > 7.8, "stopped at {end} s");
    }

    #[test]
    fn trimming_keeps_the_speech() {
        let mut x = vec![1e-4; 96_000];
        x.extend(speech(150.0, 3.0, 0.3, 6));
        x.extend(vec![1e-4; 96_000]);
        let r = trim(&x);
        assert!(r.start > 80_000 && r.start <= 96_000 && r.end >= 235_000 && r.end < 260_000, "{r:?}");
    }
}

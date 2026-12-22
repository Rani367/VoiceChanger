//! Streaming pitch detector: normalised correlation of the newest speech with itself one period earlier.

use super::parts::dot;
use super::resample::Down;
use crate::RATE;

/// Works at 12 kHz: enough for pitch, cheap to correlate.
const FACTOR: usize = 4;
const SLOW_RATE: f32 = RATE / FACTOR as f32;
/// A new estimate every 2.7 ms.
const HOP: usize = 32;
const HIGHEST_HZ: f32 = 550.0;
const SHORTEST_WINDOW: usize = 150;
/// Below this level (about -70 dBFS) nothing is voiced.
const QUIET: f32 = 1e-7;

#[derive(Clone)]
pub struct Pitch {
    down: Down,
    /// Newest last.
    past: Box<[f32]>,
    /// Running sum of squares of `past`, one longer.
    energy: Box<[f64]>,
    /// Correlation per lag, from `shortest - 1`.
    score: Box<[f32]>,
    fresh: usize,
    shortest: usize,
    longest: usize,
    period: f32,
    voiced: bool,
}

impl Pitch {
    /// `floor_hz` is the lowest pitch it can see. A higher floor also makes octave errors rarer.
    pub fn new(floor_hz: f32) -> Self {
        let longest = (SLOW_RATE / floor_hz).ceil() as usize;
        let len = longest + longest.max(SHORTEST_WINDOW) + 2 + HOP;
        Self {
            down: Down::new(FACTOR, 8, 0.3),
            past: vec![0.0; len].into(),
            energy: vec![0.0; len + 1].into(),
            score: vec![0.0; longest + 2].into(),
            fresh: 0,
            shortest: (SLOW_RATE / HIGHEST_HZ) as usize,
            longest,
            period: 0.0,
            voiced: false,
        }
    }

    /// Period in samples at 48 kHz while the voice has a pitch.
    pub fn period(&self) -> Option<f32> {
        self.voiced.then_some(self.period * FACTOR as f32)
    }

    pub fn hz(&self) -> Option<f32> {
        self.period().map(|p| RATE / p)
    }

    /// Returns true when there is a new estimate.
    pub fn push(&mut self, x: f32) -> bool {
        let Some(y) = self.down.push(x) else {
            return false;
        };
        let len = self.past.len();
        self.past[len - HOP + self.fresh] = y;
        self.fresh += 1;
        if self.fresh < HOP {
            return false;
        }
        self.estimate();
        self.past.copy_within(HOP.., 0);
        self.fresh = 0;
        true
    }

    pub fn clear(&mut self) {
        self.down.clear();
        self.past.fill(0.0);
        self.fresh = 0;
        self.voiced = false;
    }

    fn estimate(&mut self) {
        let len = self.past.len();
        let mut sum = 0.0;
        for (e, x) in self.energy[1..].iter_mut().zip(&self.past) {
            sum += (x * x) as f64;
            *e = sum;
        }
        // One and a half periods, but at least 12 ms: less fits inside one period of a low voice, where the ringing
        // of a formant looks like a pitch of its own.
        let window = |lag: usize| (lag + lag / 2).clamp(SHORTEST_WINDOW, len - self.longest - 2);
        let first = self.shortest - 1;
        for lag in first..=self.longest + 1 {
            let n = window(lag);
            let from = len - n;
            let now = self.energy[len] - self.energy[from];
            let before = self.energy[len - lag] - self.energy[from - lag];
            let both = dot(&self.past[from..], &self.past[from - lag..len - lag]);
            self.score[lag - first] = both / ((now * before).sqrt() as f32 + n as f32 * QUIET);
        }

        // Strong peaks also sit at multiples of the period, so length costs a little. A jump costs too, most of all
        // a jump to a longer period, but a jump back from a multiple must stay cheaper than the length it saves.
        let score = &self.score[..self.longest + 3 - self.shortest];
        let mut best = (0.0f32, 0.0f32, 0.0f32); // worth, height, lag
        for i in 1..score.len() - 1 {
            let (a, b, c) = (score[i - 1], score[i], score[i + 1]);
            if b < 0.3 || b < a || b <= c {
                continue;
            }
            let bend = a - 2.0 * b + c;
            let shift = if bend < 0.0 {
                0.5 * (a - c) / bend
            } else {
                0.0
            };
            let height = b - 0.25 * (a - c) * shift;
            let lag = (first + i) as f32 + shift;
            let mut worth = height - 0.08 * (lag / self.shortest as f32).log2();
            if self.voiced {
                let jump = (lag / self.period).log2().clamp(-1.0, 1.0);
                worth -= jump * if jump > 0.0 { 0.15 } else { -0.05 };
            }
            if worth > best.0 {
                best = (worth, height, lag);
            }
        }
        // Harder to start than to go on, so that the decision does not flicker.
        self.voiced = best.1 > if self.voiced { 0.55 } else { 0.75 };
        if self.voiced {
            self.period = best.2;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::testing::{glide, noise, vowel};

    fn cents(hz: f32, truth: f32) -> f32 {
        1200.0 * (hz / truth).log2()
    }

    #[test]
    fn finds_the_pitch_of_vowels() {
        for hz in [70.0, 82.0, 110.0, 146.0, 195.0, 260.0, 350.0, 480.0] {
            for formants in [
                [300.0, 870.0, 2240.0],
                [730.0, 1090.0, 2440.0],
                [270.0, 2290.0, 3010.0],
            ] {
                let mut pitch = Pitch::new(60.0);
                let mut wrong = 0;
                let mut seen = 0;
                for (i, x) in vowel(hz, formants, 24_000).into_iter().enumerate() {
                    if pitch.push(x) && i > 4800 {
                        seen += 1;
                        wrong += pitch.hz().is_none_or(|h| cents(h, hz).abs() > 25.0) as usize;
                    }
                }
                assert!(
                    wrong * 100 <= seen,
                    "{hz} Hz {formants:?}: {wrong} of {seen} wrong, last {:?}",
                    pitch.hz()
                );
            }
        }
    }

    #[test]
    fn follows_a_glide() {
        let (audio, truth) = glide(120.0, 240.0, 48_000);
        let mut pitch = Pitch::new(60.0);
        for (i, x) in audio.into_iter().enumerate() {
            if pitch.push(x) && i > 4800 {
                let off = cents(pitch.hz().expect("voiced"), truth[i - 480]);
                assert!(off.abs() < 45.0, "{off} cents at {i}");
            }
        }
    }

    #[test]
    fn noise_and_silence_have_no_pitch() {
        for audio in [noise(48_000), vec![0.0; 48_000]] {
            let mut pitch = Pitch::new(60.0);
            let (mut voiced, mut seen) = (0, 0);
            for x in audio {
                if pitch.push(x) {
                    seen += 1;
                    voiced += pitch.hz().is_some() as usize;
                }
            }
            assert!(voiced * 50 < seen, "{voiced} of {seen}");
        }
    }

    #[test]
    fn notices_a_vowel_quickly() {
        for hz in [90.0, 200.0] {
            let mut pitch = Pitch::new(60.0);
            let start = 4800;
            let audio = [vec![0.0; start], vowel(hz, [500.0, 1500.0, 2500.0], 9600)].concat();
            let at = audio
                .into_iter()
                .position(|x| pitch.push(x) && pitch.hz().is_some())
                .unwrap();
            let ms = (at - start) as f32 / 48.0;
            let periods = ms / 1000.0 * hz;
            assert!(periods < 3.5, "{hz} Hz: {ms} ms, {periods} periods");
        }
    }
}

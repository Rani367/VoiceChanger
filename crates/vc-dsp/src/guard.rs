//! Keeps the new voice silent unless somebody spoke. A voice engine makes voice-like sounds of every key press, breath
//! and knock. But its answer comes a fifth of a second late, and by then it is known what the sound was.
//!
//! Three signs decide, for every hop of 10 ms. The pitch network of the engine is the surest: speech always has a
//! pitch close by, noise hardly ever. It lags, so a light pitch detector stands in for it where a word is just beginning.
//! And the listener of the clean-up must agree. Whispering has no pitch: there the listener alone has to be certain for
//! a while. Thresholds were set with synthetic noises and real speech, see `docs/proof.md`.

use crate::clean::SURE;
use crate::fx::pitch::Pitch;

/// Hops that are remembered: more than any engine is late, and what is looked at before that.
const KEPT: usize = 256;
/// A hop before all others.
const NEVER: i64 = i64::MIN / 2;

/// The listener is certain. Between [`SURE`] and this it may also be a creaking chair.
const CERTAIN: f32 = 0.8;
/// Hops that the listener needs to notice something, and that it may lag.
const LEAD: i64 = 5;
/// Strength from which the pitch network means a voice, and below which it hears none.
const VOICED: f32 = 0.2;
const UNVOICED: f32 = 0.05;
/// Speech is this many frames with a pitch within a short time. Where the listener is not certain, a frame counts less:
/// a voice sings on, but what was knocked on dies away.
const ENOUGH: f32 = 4.0;
const WITHIN: i64 = 16;
const DOUBTFUL: f32 = 0.33;
/// Hops that stay open after the last pitch, and at most while the listener is certain: "strengths".
const HOLD: i64 = 22;
const LONGEST: i64 = 80;
/// Hops without a sign of speech that do not end an utterance. It may last for hours beside a fan that the listener takes for
/// a voice, so only its last hops are looked at.
const GAP: i64 = 8;
const RECENT: i64 = 120;
/// Hops that the pitch network has not judged yet, with a pitch for the light detector and a certain listener: then the
/// consonant before them is let through.
const SOON: usize = 4;
/// Not if the light detector was wrong so often before in the same utterance: it takes ringing things for voices.
const MISTAKES: usize = 4;
/// Whispering has no pitch. It is known by certain hops, a third of a second of them, which a breath rarely has.
const WHISPER: u32 = 32;
/// After so many somebody does whisper, and then fewer are enough, for 8 s.
const WHISPERS: u32 = 45;
const NEXT_WHISPER: u32 = 12;
const REMEMBERED: i64 = 800;
/// The least power that can be speech (-62 dBFS). A whisper also rises out of the background within a syllable, by this
/// factor (8 dB): the listener takes some fans for one.
const LEAST: f32 = 6.3e-7;
const RISE: f32 = 6.3;
/// Closing: 2 dB per hop, down to -60.
const FALL: f32 = 0.794;
const SHUT: f32 = 0.001;

/// What is known about 10 ms.
#[derive(Clone, Copy)]
struct Hop {
    /// Probability that this is a voice, and whether the light detector finds a pitch.
    voice: f32,
    ringing: bool,
    /// What the pitch network of the engine says, once it is known.
    pitch: f32,
    /// First hop of the utterance that this one belongs to, the number of certain hops so far, and the last of them.
    begun: Option<i64>,
    certain: u32,
    latest: i64,
}

const NOTHING: Hop = Hop {
    voice: 0.0,
    ringing: false,
    pitch: 0.0,
    begun: None,
    certain: 0,
    latest: NEVER,
};

/// Hears what the engine hears, and lets its answer pass where that was speech. Costs no delay.
pub struct Guard {
    light: Pitch,
    hops: Box<[Hop; KEPT]>,
    /// The newest hop, counted from 0.
    now: i64,
    /// The newest hop that the pitch network has judged.
    judged: i64,
    /// The last hop that may be speech, the last one with a pitch that was let through, and the last certain whisper.
    heard: i64,
    sung: i64,
    whispered: i64,
    /// Where the utterance began that is a whisper.
    whisper: Option<i64>,
    /// Power of the last hops, and the lowest and the highest in each of the last stretches of 200 ms, newest last.
    power: f32,
    lows: [f32; 8],
    highs: [f32; 2],
    gain: f32,
}

impl Guard {
    pub fn new() -> Self {
        Self {
            light: Pitch::new(60.0),
            hops: Box::new([NOTHING; KEPT]),
            now: -1,
            judged: -1,
            heard: NEVER,
            sung: NEVER,
            whispered: NEVER,
            whisper: None,
            power: 0.0,
            lows: [f32::INFINITY; 8],
            highs: [0.0; 2],
            gain: 0.0,
        }
    }

    /// Nothing was heard yet, and nothing passes.
    pub fn reset(&mut self) {
        self.light.clear();
        self.hops.fill(NOTHING);
        (self.now, self.judged) = (-1, -1);
        (self.heard, self.sung, self.whispered, self.whisper) = (NEVER, NEVER, NEVER, None);
        (self.power, self.lows, self.highs, self.gain) = (0.0, [f32::INFINITY; 8], [0.0; 2], 0.0);
    }

    fn at(&self, hop: i64) -> &Hop {
        if hop < 0 || hop > self.now || self.now - hop >= KEPT as i64 {
            &NOTHING
        } else {
            &self.hops[hop as usize % KEPT]
        }
    }

    /// The next 10 ms that the engine gets, and how probable the listener of the clean-up finds a voice in them.
    pub fn hear(&mut self, x: &[f32], voice: f32) {
        self.now += 1;
        let found = |x: &&f32| self.light.push(**x) && self.light.hz().is_some();
        let ringing = x.iter().filter(found).count() > 0;
        let power = x.iter().map(|x| x * x).sum::<f32>() / x.len().max(1) as f32;
        self.power += (power - self.power) * 0.35;
        if self.now % 20 == 0 {
            self.lows.rotate_left(1);
            self.lows[7] = f32::INFINITY;
            self.highs = [self.highs[1], 0.0];
        }
        self.lows[7] = self.lows[7].min(self.power);
        self.highs[1] = self.highs[1].max(self.power);
        let background = self.lows.iter().fold(f32::INFINITY, |a, b| a.min(*b));

        let before = *self.at(self.now - 1);
        let mut hop = Hop {
            voice,
            ringing,
            pitch: 0.0,
            begun: before.begun,
            certain: before.certain,
            latest: before.latest,
        };
        let rises = self.highs[0].max(self.highs[1]) > RISE * background;
        if voice > SURE && self.power > LEAST {
            hop.begun = hop.begun.or(Some(self.now));
            self.heard = self.now;
            if voice > CERTAIN && rises {
                (hop.certain, hop.latest) = (hop.certain + 1, self.now);
            }
        } else if self.now - self.heard > GAP {
            hop.begun = None;
        }
        self.hops[self.now as usize % KEPT] = hop;
    }

    /// What the pitch network of the engine says about some hops, 0 to 1 each. The last of them was heard `age` hops ago.
    pub fn learn(&mut self, pitch: &[f32], age: usize) {
        self.judged = self.now - age as i64;
        for (i, p) in pitch.iter().rev().enumerate().take(KEPT) {
            let hop = self.judged - i as i64;
            if hop >= 0 && self.now - hop < KEPT as i64 {
                self.hops[hop as usize % KEPT].pitch = *p;
            }
        }
    }

    /// The highest probability of a voice around a hop, because the listener lags.
    fn voice(&self, hop: i64) -> f32 {
        (hop - 2..=hop + LEAD).fold(0.0, |most, h| most.max(self.at(h).voice))
    }

    /// Whether a frame has a pitch, and how much that says.
    fn worth(&self, hop: i64) -> f32 {
        if self.at(hop).pitch <= VOICED {
            return 0.0;
        }
        match self.voice(hop) {
            v if v > CERTAIN => 1.0,
            v if v > SURE => DOUBTFUL,
            _ => 0.0,
        }
    }

    /// Where the next certain pitch begins, at `hop` or later, or already before.
    fn next_pitch(&self, hop: i64) -> Option<i64> {
        let mut sum: f32 = (hop - WITHIN..hop).map(|h| self.worth(h)).sum();
        for h in hop..=self.judged {
            let now = self.worth(h);
            sum += now - self.worth(h - WITHIN);
            if now > 0.0 && sum > ENOUGH - 0.1 {
                return (h - WITHIN + 1..=h).find(|h| self.worth(*h) > 0.0);
            }
        }
        None
    }

    /// The hops in which the light detector finds a pitch, and the listener something like a voice.
    fn ringing(&self, from: i64, to: i64) -> impl Iterator<Item = &Hop> {
        (from..=to)
            .map(|h| self.at(h))
            .filter(|h| h.ringing && h.voice > SURE)
    }

    /// Whether what was heard then belongs to speech.
    fn spoken(&mut self, hop: i64) -> bool {
        let next = self.next_pitch(hop);
        let pitch = self.at(hop).pitch > VOICED;
        // What has begun may go on more quietly.
        if pitch
            && (hop - self.sung <= HOLD || next.is_some_and(|n| n <= hop) && self.worth(hop) > 0.0)
        {
            self.sung = hop;
        }
        let since = hop - self.sung;
        if since <= HOLD {
            return true;
        }
        let begun = self.at(hop).begun;
        if since <= LONGEST
            && begun.is_some_and(|b| b <= self.sung + HOLD)
            && self.voice(hop) > CERTAIN
        {
            return true;
        }
        if let Some(next) = next {
            let begun = self.at((next + LEAD - 1).min(self.now)).begun;
            if hop >= next - LEAD - 1 || begun.is_some_and(|b| hop >= b - LEAD) {
                return true;
            }
        }

        // No pitch so far. Is it a whisper? Then it is heard as long as it goes on.
        let newest = *self.at(self.now);
        let oldest = self.now - RECENT;
        let quiet = |from: &i64| next.is_none() && self.sung < from - LEAD;
        if let Some(from) = newest.begun.map(|b| b.max(oldest)).filter(quiet) {
            let enough = if self.now - self.whispered < REMEMBERED {
                NEXT_WHISPER
            } else {
                WHISPER
            };
            let certain = newest.certain - self.at(from - 1).certain;
            let rings = 2 * self.ringing(from, self.judged).count() as i64
                >= (self.judged + 1 - from).max(1);
            if certain >= enough && !rings {
                self.whisper = newest.begun;
                if certain >= WHISPERS {
                    self.whispered = self.now;
                }
            }
        }
        let goes_on = self.at((hop + LEAD).min(self.now)).latest >= hop - HOLD;
        if begun.is_some() && begun == self.whisper && goes_on {
            return true;
        }
        // Or a consonant, and the light detector has just found the vowel behind it?
        let Some(from) = newest.begun.filter(|b| hop >= b - LEAD) else {
            return false;
        };
        let from = from.max(oldest);
        let mistakes = self
            .ringing(from, self.judged)
            .filter(|h| h.pitch < UNVOICED)
            .count();
        let soon = self
            .ringing(from.max(self.judged + 1), self.now)
            .filter(|h| h.voice > CERTAIN)
            .count();
        newest.begun == self.whisper && goes_on || mistakes < MISTAKES && soon >= SOON
    }

    /// 10 ms of the engine's answer to what it got `late` hops ago. Opens within them, and closes in 0.3 s, as a sound dies
    /// away in a room.
    pub fn pass(&mut self, y: &mut [f32], late: usize) {
        let hop = self.now - late as i64;
        let open = hop >= 0 && self.spoken(hop);
        let to = if open {
            1.0
        } else if self.gain > SHUT {
            FALL * self.gain
        } else {
            0.0
        };
        let (from, n) = (self.gain, y.len() as f32);
        if from != 1.0 || to != 1.0 {
            y.iter_mut()
                .enumerate()
                .for_each(|(i, y)| *y *= from + (to - from) * (i + 1) as f32 / n);
        }
        self.gain = to;
    }
}

impl Default for Guard {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Block;
    use crate::clean::Listener;
    use crate::dfn3::HOP;
    use crate::fx::filter::{Shape, Svf, in_series};
    use crate::fx::parts::{Noise, gain};
    use crate::fx::testing::{db, noise, vowel};
    use crate::fx::{Effect, whisper};

    /// Blocks of 80 ms, 60 ms to look ahead and 60 to compute, as "Best" has them.
    const BLOCK: usize = 8;
    const LOOK: usize = 6;
    const LATE: usize = BLOCK - 1 + 6 + LOOK;

    /// What an engine that changes nothing gives, without the delay. `pitch` is what its network says about a hop.
    fn engine(guard: &mut Guard, x: &[f32], pitch: impl Fn(usize) -> f32) -> Vec<f32> {
        let mut y = [vec![0.0; LATE * HOP], x.to_vec()].concat();
        let (mut listener, silence) = (Listener::new(), [0.0; HOP]);
        for (t, y) in y.chunks_mut(HOP).enumerate() {
            let x = x.get(t * HOP..(t + 1) * HOP).unwrap_or(&silence);
            guard.hear(x, listener.hear(x));
            if let Some(due) = t.checked_sub(LATE - LOOK) {
                // The newest hop of the block that is played.
                let newest = due / BLOCK * BLOCK + BLOCK - 1;
                let known: Vec<f32> = (0..BLOCK + LOOK)
                    .rev()
                    .map(|i| newest.checked_sub(i).map_or(0.0, &pitch))
                    .collect();
                guard.learn(&known, t - newest);
            }
            guard.pass(y, LATE);
        }
        y.split_off(LATE * HOP)
    }

    fn fade(x: &mut [f32], over: usize) {
        let n = x.len();
        x.iter_mut()
            .enumerate()
            .for_each(|(i, x)| *x *= (i.min(n - i) as f32 / over as f32).min(1.0));
    }

    /// An s of 140 ms and a vowel, then 1.2 s of a quiet room, and the hops of the vowels.
    fn words(count: usize, vowel_ms: usize, level: f32) -> (Vec<f32>, Vec<std::ops::Range<usize>>) {
        let (mut random, mut hiss) = (
            Noise::new(5),
            [
                Svf::new(Shape::HighPass, 4500.0, 0.7, 0.0),
                Svf::new(Shape::LowPass, 9000.0, 0.7, 0.0),
            ],
        );
        let (mut x, mut vowels) = (vec![0.0; 100 * HOP], Vec::new());
        for i in 0..count {
            let mut s: Vec<f32> = (0..14 * HOP)
                .map(|_| 0.06 * in_series(&mut hiss, random.step()))
                .collect();
            fade(&mut s, 960);
            x.extend(s);
            let from = x.len() / HOP;
            let mut v = vowel(
                [140.0, 210.0, 180.0][i % 3],
                [600.0, 1400.0, 2500.0],
                vowel_ms * 48,
            );
            fade(&mut v, 720);
            x.extend(v);
            vowels.push(from..x.len() / HOP);
            x.extend(vec![0.0; 120 * HOP]);
        }
        let room = noise(x.len());
        x.iter_mut()
            .zip(room)
            .for_each(|(x, r)| *x = *x * gain(level) + 0.004 * r);
        (x, vowels)
    }

    #[test]
    fn words_pass_untouched_from_the_first_consonant_on() {
        for (ms, level) in [(300, 0.0), (80, 0.0), (300, -20.0)] {
            let (x, vowels) = words(6, ms, level);
            let y = engine(&mut Guard::new(), &x, |h| {
                if vowels.iter().any(|v| v.contains(&h)) {
                    0.8
                } else {
                    0.0
                }
            });
            for v in &vowels {
                let word = (v.start - 11) * HOP..(v.end + 5) * HOP;
                assert!(
                    x[word.clone()] == y[word.clone()],
                    "{ms} ms, {level} dB: the word at {v:?} was changed"
                );
                let pause = (v.end + 60) * HOP..(v.end + 100) * HOP;
                assert!(
                    y[pause].iter().all(|y| *y == 0.0),
                    "{ms} ms, {level} dB: a room is heard after {v:?}"
                );
            }
            // Opening and closing are ramps.
            let steps = |x: &[f32]| {
                x.windows(2)
                    .map(|w| (w[1] - w[0]).abs())
                    .fold(0.0, f32::max)
            };
            assert!(steps(&y) <= steps(&x));
        }
    }

    /// Sounds of `n` hops each, a moment apart, the loudest as loud as speech.
    fn repeated(n: usize, mut sound: impl FnMut(usize, &mut Noise) -> f32) -> Vec<f32> {
        let (mut random, mut x) = (Noise::new(9), vec![0.0; 100 * HOP]);
        for _ in 0..8 {
            x.extend((0..n * HOP).map(|i| sound(i, &mut random)));
            x.extend(vec![0.0; 40 * HOP]);
        }
        let most = x.chunks(HOP).map(db).fold(-100.0, f32::max);
        x.iter()
            .map(|x| x * gain(-20.0 - most) + 0.0005 * random.step())
            .collect()
    }

    fn rings(i: usize, hz: f32, seconds: f32) -> f32 {
        let t = i as f32 / 48_000.0;
        (std::f32::consts::TAU * hz * t).sin() * (-t / seconds).exp()
    }

    #[test]
    fn what_is_not_speech_never_comes_out() {
        let key = |i: usize, r: &mut Noise| {
            rings(i, 310.0, 0.02) + rings(i, 2200.0, 0.004) + r.step() * rings(i + 1, 5000.0, 0.002)
        };
        let knock = |i: usize, r: &mut Noise| {
            rings(i, 140.0, 0.05) + rings(i, 390.0, 0.03) + 0.3 * r.step() * rings(i, 900.0, 0.01)
        };
        let mut low = Svf::new(Shape::BandPass, 1500.0, 0.8, 0.0);
        let breath = move |i: usize, r: &mut Noise| {
            low.step(r.step()) * (std::f32::consts::PI * i as f32 / (60 * HOP) as f32).sin()
        };
        let click = |i: usize, r: &mut Noise| r.step() * rings(i + 3, 3000.0, 0.001);
        let keys = repeated(12, key);
        let fan = noise(keys.len());
        let beside_a_fan = keys.iter().zip(fan).map(|(k, f)| k + 0.3 * f).collect();
        let sounds = [
            ("keys", keys, 0.0),
            ("keys beside a fan", beside_a_fan, 0.0),
            ("clicks", repeated(4, click), 0.0),
            ("breath", repeated(60, breath), 0.0),
            ("knocks", repeated(30, knock), 0.0),
            ("knocks with a pitch", repeated(30, knock), 0.7),
        ];
        for (name, x, pitch) in sounds {
            // The network finds a pitch for 60 ms after every knock.
            let y = engine(&mut Guard::new(), &x, |h| {
                if h >= 100 && (h - 100) % 70 < 6 {
                    pitch
                } else {
                    0.0
                }
            });
            let heard = y.chunks(HOP).filter(|y| db(y) > -60.0).count();
            assert_eq!(
                heard,
                0,
                "{name}: {heard} of {} hops come out",
                y.len() / HOP
            );
        }
    }

    #[test]
    fn whispers_are_heard() {
        let mut x = crate::fx::testing::speech(480 * HOP);
        let mut whisper = whisper::Whisperer::new(whisper::Whisper { mix: 1.0 });
        whisper.set_amount(1.0);
        x.chunks_mut(HOP).for_each(|x| whisper.process(x));
        let y = engine(&mut Guard::new(), &x, |_| 0.0);
        let loud = |x: &[f32]| x.chunks(HOP).skip(40).filter(|x| db(x) > -40.0).count();
        assert!(
            loud(&y) * 10 > loud(&x) * 9,
            "{} of {} hops",
            loud(&y),
            loud(&x)
        );
    }

    #[test]
    fn a_long_note_does_not_end_early() {
        // The listener takes a note of 3 s for music after a while, and the background catches up with it.
        let mut x = vowel(220.0, [600.0, 1000.0, 2600.0], 300 * HOP);
        fade(&mut x, 2400);
        let x = [vec![0.0; 60 * HOP], x, vec![0.0; 60 * HOP]].concat();
        let y = engine(&mut Guard::new(), &x, |h| {
            if (60..360).contains(&h) { 0.9 } else { 0.0 }
        });
        assert!(x[60 * HOP..380 * HOP] == y[60 * HOP..380 * HOP]);
    }

    #[test]
    fn nothing_is_left_after_a_reset() {
        let (x, vowels) = words(2, 300, 0.0);
        let pitch = |h: usize| {
            if vowels.iter().any(|v| v.contains(&h)) {
                0.8
            } else {
                0.0
            }
        };
        let mut guard = Guard::new();
        let first = engine(&mut guard, &x, pitch);
        guard.reset();
        assert!(
            engine(&mut guard, &[0.0; 100 * HOP], |_| 0.0)
                .iter()
                .all(|y| *y == 0.0)
        );
        guard.reset();
        assert!(engine(&mut guard, &x, pitch) == first);
    }
}

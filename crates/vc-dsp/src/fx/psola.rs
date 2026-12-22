//! Pitch and formants, moved separately, a few milliseconds late: pitch-synchronous overlap-add.
//!
//! Voiced speech is a row of pulses, each ringing through the throat and mouth. A mark is placed on every
//! pulse. The output is rebuilt from one grain per output pulse: the spacing of the grains is the new pitch, the
//! speed at which a grain is read is the new size of the throat. Grains are rendered sample by sample, so the
//! tail of a grain never has to exist before it is heard; that is what keeps the delay near half a period.
//! Speech without pitch goes through the same machine with evenly spaced grains, so nothing is ever tuned
//! that has no tune, which is the usual reason for a cheap sound.

use super::Effect;
use super::parts::{Noise, Smooth, dot};
use super::pitch::Pitch;
use crate::{Block, RATE};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shift {
    /// Pitch, in semitones.
    pub semitones: f32,
    /// Resonances of the throat and mouth, in semitones. Up is a smaller body.
    pub formant: f32,
    /// Puts the centre of the melody here, whoever speaks. `semitones` comes on top.
    pub centre_hz: Option<f32>,
    /// How far the melody of speech swings around its centre: 1 as spoken, 0 one steady note.
    pub melody: f32,
    /// Pull towards the notes of the piano, 0..1.
    pub snap: f32,
    /// The lowest pitch that must be handled well. Sets the delay: 140 Hz costs 6.2 ms, 75 Hz 9.7 ms.
    /// 50 Hz costs 13.4 ms and makes upward shifts of every voice a little cleaner.
    pub floor_hz: f32,
}

impl Shift {
    /// Pitch and formants only, for a voice as low as `floor_hz`.
    pub fn new(semitones: f32, formant: f32, floor_hz: f32) -> Self {
        Self {
            semitones,
            formant,
            centre_hz: None,
            melody: 1.0,
            snap: 0.0,
            floor_hz,
        }
    }
}

/// Speech that must have arrived after a pulse before the pulse can be matched with the one before it.
const LOOK: i64 = 96;
/// Grain spacing where there is no pitch.
const UNPITCHED: f32 = 192.0;
const LINE: usize = 8192;
const TAPS: usize = 8;
const PHASES: usize = 128;
const MARKS: usize = 32;

/// The input with absolute sample positions.
struct Line {
    data: Box<[f32]>,
    end: i64,
}

impl Line {
    fn push(&mut self, x: f32) {
        let at = self.end as usize & (LINE - 1);
        // Written twice, so that a window never wraps.
        self.data[at] = x;
        self.data[at + LINE] = x;
        self.end += 1;
    }
    fn window(&self, from: i64, len: usize) -> &[f32] {
        let at = from as usize & (LINE - 1);
        &self.data[at..at + len]
    }
}

/// One pulse of the voice.
#[derive(Clone, Copy, Default)]
struct Mark {
    at: f64,
    /// Distance to the pulse before it; 0 marks an unused slot.
    period: f32,
}

#[derive(Clone, Copy)]
struct Grain {
    /// Where its centre is heard, and where its centre is read, both in input positions.
    at: f64,
    from: f64,
    speed: f32,
    rise: f32,
    fall: f32,
    /// 1 when neighbouring grains add up in step, 0 when they add up like noise.
    together: f32,
}

pub struct Psola {
    set: Shift,
    amount: f32,
    semitones: Smooth,
    formant: Smooth,
    delay: i64,
    line: Line,
    kernel: Box<[[f32; TAPS]]>,
    pitch: Pitch,
    /// The newest pulse, while there is a pitch to follow.
    follow: Option<Mark>,
    weak: u8,
    marks: [Mark; MARKS],
    newest: usize,
    grains: [Option<Grain>; 8],
    /// Centre of the last grain and of the next one, and when the next one starts.
    last: f64,
    next: f64,
    start: f64,
    was_voiced: bool,
    /// Centre of the melody, log2 of Hz, and how many pulses it was learned from.
    centre: f32,
    learned: f32,
    noise: Noise,
}

impl Psola {
    pub fn new(set: Shift) -> Self {
        let set = Shift {
            floor_hz: set.floor_hz.clamp(50.0, 300.0),
            ..set
        };
        let longest = RATE / set.floor_hz;
        let mut p = Self {
            set,
            amount: 1.0,
            semitones: Smooth::new(0.0, 15.0),
            formant: Smooth::new(0.0, 15.0),
            delay: (0.5 * longest + reach(longest) as f32) as i64 + LOOK + 5,
            line: Line {
                data: vec![0.0; 2 * LINE].into(),
                end: 0,
            },
            kernel: kernel(),
            // Room below the floor, so that a creak at the end of a sentence is still followed.
            pitch: Pitch::new((0.8 * set.floor_hz).max(50.0)),
            follow: None,
            weak: 0,
            marks: [Mark::default(); MARKS],
            newest: 0,
            grains: [None; 8],
            last: 0.0,
            next: 0.0,
            start: 0.0,
            was_voiced: false,
            centre: 0.0,
            learned: 0.0,
            noise: Noise::new(11),
        };
        p.aim();
        p.reset();
        p
    }

    /// Glides to the new values. `floor_hz` stays as built.
    pub fn set(&mut self, set: Shift) {
        self.set = Shift {
            floor_hz: self.set.floor_hz,
            ..set
        };
        self.aim();
    }

    fn aim(&mut self) {
        // Two octaves of pitch and one of throat: beyond that nothing is left of a voice.
        self.semitones
            .set(self.set.semitones.clamp(-24.0, 24.0) * self.amount);
        self.formant
            .set(self.set.formant.clamp(-12.0, 12.0) * self.amount);
    }

    /// Finds the shift around `lag` at which the speech around `at` looks most like itself.
    fn match_lag(&self, at: i64, lag: i64, period: f32) -> (f32, f32) {
        let back = (0.6 * period) as i64;
        let len = (back + LOOK) as usize;
        let here = self.line.window(at - back, len);
        let energy = dot(here, here);
        let score = |lag: i64| {
            let there = self.line.window(at + lag - back, len);
            dot(here, there) / ((energy * dot(there, there)).sqrt() + 1e-9)
        };
        let (from, to) = (lag - reach(period), lag + reach(period));
        let (mut best, mut top) = (lag, f32::MIN);
        for l in from..=to {
            let s = score(l);
            if s > top {
                (best, top) = (l, s);
            }
        }
        let (a, c) = (score(best - 1), score(best + 1));
        let bend = a - 2.0 * top + c;
        let part = if bend < -1e-6 {
            (0.5 * (a - c) / bend).clamp(-0.5, 0.5)
        } else {
            0.0
        };
        (best as f32 + part, top)
    }

    /// The strongest moment in a stretch of speech: just after the vocal folds close.
    fn strongest(&self, from: i64, len: usize) -> i64 {
        let (mut level, mut best, mut top) = (0.0, 0, -1.0);
        for (i, x) in self.line.window(from, len).iter().enumerate() {
            level += 0.05 * (x * x - level);
            if level > top {
                (best, top) = (i as i64, level);
            }
        }
        from + best
    }

    fn mark(&mut self, mark: Mark) {
        self.newest = (self.newest + 1) % MARKS;
        self.marks[self.newest] = mark;
        // The centre settles in about a second of speech, then drifts with the speaker.
        let height = (RATE / mark.period).log2();
        self.learned = (self.learned + 1.0).min(400.0);
        self.centre += (height - self.centre) / self.learned;
    }

    /// A pitch has just been noticed: mark the pulses that are already here but not yet heard.
    fn find_first_marks(&mut self, period: f32) {
        let end = self.line.end;
        let first = self.strongest(end - LOOK - period as i64, period as usize);
        let oldest = (end - self.delay) as f64 - period as f64;
        let mut found = [Mark {
            at: first as f64,
            period,
        }; 16];
        let mut n = 1;
        while n < found.len() {
            let after = found[n - 1];
            let (lag, alike) = self.match_lag(
                after.at.round() as i64,
                -after.period.round() as i64,
                after.period,
            );
            let at = after.at + lag as f64;
            if alike < 0.5 || at < oldest {
                break;
            }
            found[n - 1].period = -lag;
            found[n] = Mark { at, period: -lag };
            n += 1;
        }
        let last = self.marks[self.newest];
        for m in found[..n].iter().rev() {
            if last.period == 0.0 || m.at > last.at + 0.5 * m.period as f64 {
                self.mark(*m);
            }
        }
        self.follow = Some(found[0]);
        self.weak = 0;
    }

    fn find_next_mark(&mut self, last: Mark) {
        let (lag, alike) = self.match_lag(
            last.at.round() as i64,
            last.period.round() as i64,
            last.period,
        );
        self.weak = if alike < 0.45 { self.weak + 1 } else { 0 };
        if self.weak > 1 {
            self.follow = None;
            return;
        }
        // Matching alone would slowly slide off the pulse; lean back towards it, too gently to hear.
        let half = (0.5 * last.period) as i64;
        let at = last.at + lag as f64;
        let from = at as i64 - half;
        let peak = self.strongest(from, (self.line.end - from).min(2 * half) as usize);
        let lean = (0.05 * (peak as f64 - at)).clamp(-1.0, 1.0);
        let mark = Mark {
            at: at + lean,
            period: lag + lean as f32,
        };
        self.mark(mark);
        self.follow = Some(mark);
    }

    fn follow_voice(&mut self, fresh: bool) {
        if fresh {
            match (self.pitch.period(), self.follow) {
                (Some(p), None) => self.find_first_marks(p),
                (None, _) => self.follow = None,
                // The detector sees two periods and the marks only one, so on an octave the detector is right.
                (Some(p), Some(m)) if (p / m.period).log2().abs() > 0.4 => self.follow = None,
                _ => {}
            }
        }
        while let Some(m) = self.follow {
            if self.line.end as f64 <= m.at + (m.period as i64 + reach(m.period) + LOOK + 2) as f64
            {
                break;
            }
            self.find_next_mark(m);
        }
    }

    /// Output period for a voice whose pulses are `period` apart.
    fn new_period(&self, period: f32) -> f32 {
        let height = (RATE / period).log2();
        let melody = 1.0 + (self.set.melody - 1.0) * self.amount;
        let centre = self.set.centre_hz.map_or(self.centre, f32::log2);
        let mut to = self.centre
            + (centre - self.centre) * self.amount
            + (height - self.centre) * melody
            + self.semitones.now() / 12.0;
        let note = ((to - A440) * 12.0).round() / 12.0 + A440;
        to += (note - to) * self.set.snap * self.amount;
        RATE / to.exp2().clamp(20.0, 1500.0)
    }

    fn start_grain(&mut self, now: i64) {
        let speed = (self.formant.now() / 12.0).exp2();
        let nearest = self.marks.iter().filter(|m| m.period > 0.0).min_by(|a, b| {
            let far = |m: &Mark| (m.at - self.next).abs();
            far(a).total_cmp(&far(b))
        });
        // The next pulse may not be known yet; once the voice has stopped there is none to wait for.
        let oldest = if self.follow.is_some() { -1.3 } else { -0.6 };
        let voiced = nearest
            .copied()
            .filter(|m| (oldest..0.8).contains(&((m.at - self.next) as f32 / m.period)));
        let (spacing, period, from, together) = match voiced {
            Some(m) => {
                let spacing = self.new_period(m.period);
                let same = (spacing / m.period - 1.0).abs() < 1e-4;
                // A grain needs this long to fade in.
                let soonest = now as f64 + (0.2 * m.period / speed) as f64;
                if (same || !self.was_voiced) && m.at > soonest {
                    // Begin exactly on a pulse.
                    self.next = m.at;
                } else if self.was_voiced {
                    // By now the distance between these two pulses is known, not just expected.
                    self.next = (self.last + spacing as f64).max(soonest);
                }
                // While the pitch is not moved every grain is read where it is heard, so nothing else changes either.
                let from = if same { self.next } else { m.at };
                (spacing, m.period, from, 1.0)
            }
            None => {
                // Uneven spacing: an even one would hum.
                let uneven = if speed == 1.0 {
                    0.0
                } else {
                    0.25 * self.noise.step()
                };
                let apart = (speed - 1.0) * 25.0;
                (
                    UNPITCHED * (1.0 + uneven),
                    UNPITCHED,
                    self.next,
                    1.0 / (1.0 + apart * apart),
                )
            }
        };
        self.was_voiced = voiced.is_some();
        // From the last pulse to the next one at best. A little further where the new pulses are far apart, since a
        // gap sounds more broken than a trace of the following pulse.
        let own = period / speed;
        let grain = Grain {
            at: self.next,
            from,
            speed,
            rise: ((self.next - now as f64) as f32).max(1.0),
            fall: spacing.clamp(own, 1.25 * own),
            together,
        };
        let slot = self.grains.iter().position(Option::is_none).unwrap_or(0);
        self.grains[slot] = Some(grain);
        self.last = self.next;
        self.next += spacing as f64;
        // Starting earlier than this would mean choosing a pulse before it has arrived.
        let known = (self.delay - LOOK - reach(period) - 5) as f32;
        self.start = self.next - own.min(spacing).min(known) as f64;
    }

    fn render(&mut self, now: i64) -> f32 {
        let (mut sum, mut weight, mut power, mut together) = (0.0, 0.0, 0.0, 0.0);
        for slot in &mut self.grains {
            let Some(g) = slot else { continue };
            let u = (now as f64 - g.at) as f32;
            if u >= g.fall {
                *slot = None;
                continue;
            }
            let t = if u < 0.0 {
                (1.0 + u / g.rise).max(0.0)
            } else {
                1.0 - u / g.fall
            };
            let w = t * t * (3.0 - 2.0 * t);
            sum += w * read(&self.line, &self.kernel, g.from + (g.speed * u) as f64);
            weight += w;
            power += w * w;
            together += w * g.together;
        }
        if weight == 0.0 {
            return 0.0;
        }
        together /= weight;
        let norm = together * weight + (1.0 - together) * power.sqrt();
        // Where a low voice leaves a gap between pulses it stays a gap.
        sum / norm.max(0.6)
    }
}

const A440: f32 = 8.781_36;

/// How far from the expected place the next pulse is searched, in samples.
fn reach(period: f32) -> i64 {
    (period / 16.0) as i64 + 3
}

/// Interpolation filters for 128 positions between two samples, and one more to blend towards.
fn kernel() -> Box<[[f32; TAPS]]> {
    let row = |p: usize| {
        let mut h = [0.0f64; TAPS];
        for (i, h) in h.iter_mut().enumerate() {
            let t = i as f64 - (TAPS / 2 - 1) as f64 - p as f64 / PHASES as f64;
            let x = std::f64::consts::PI * t;
            let window = (0.5 * x / (TAPS / 2) as f64).cos().max(0.0);
            *h = if t == 0.0 { 1.0 } else { x.sin() / x * window };
        }
        let sum: f64 = h.iter().sum();
        h.map(|h| (h / sum) as f32)
    };
    (0..=PHASES).map(row).collect()
}

fn read(line: &Line, kernel: &[[f32; TAPS]], at: f64) -> f32 {
    let whole = at.floor();
    let place = (at - whole) as f32 * PHASES as f32;
    let row = (place as usize).min(PHASES - 1);
    let t = place - row as f32;
    let (a, b) = (&kernel[row], &kernel[row + 1]);
    let x: &[f32; TAPS] = line
        .window(whole as i64 - (TAPS / 2 - 1) as i64, TAPS)
        .try_into()
        .unwrap_or(&[0.0; TAPS]);
    let mut lanes = [0.0; TAPS];
    for i in 0..TAPS {
        lanes[i] = x[i] * (a[i] + (b[i] - a[i]) * t);
    }
    lanes.iter().sum()
}

impl Effect for Psola {
    fn set_amount(&mut self, amount: f32) {
        self.amount = amount;
        self.aim();
    }
}

impl Block for Psola {
    fn process(&mut self, audio: &mut [f32]) {
        for x in audio {
            // One broken sample must not live on in the memory of the pitch.
            let x_in = if x.is_finite() { *x } else { 0.0 };
            self.line.push(x_in);
            self.semitones.step();
            self.formant.step();
            let fresh = self.pitch.push(x_in);
            self.follow_voice(fresh);
            let now = self.line.end - 1 - self.delay;
            while now as f64 >= self.start {
                self.start_grain(now);
            }
            *x = self.render(now);
        }
    }

    fn latency(&self) -> usize {
        self.delay as usize
    }

    fn reset(&mut self) {
        self.line.data.fill(0.0);
        self.semitones.jump();
        self.formant.jump();
        // Far enough from zero that no window ever starts before the beginning.
        self.line.end = LINE as i64;
        self.pitch.clear();
        self.follow = None;
        self.marks = [Mark::default(); MARKS];
        self.grains = [None; 8];
        self.next = (self.line.end - self.delay) as f64;
        self.last = self.next;
        self.start = self.next;
        self.was_voiced = false;
        self.learned = 0.0;
        self.centre = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::testing::{db, glide, noise, peak_near, sine, vowel};

    const FORMANTS: [f32; 3] = [700.0, 1200.0, 2600.0];

    fn run(set: Shift, audio: &[f32]) -> Vec<f32> {
        let mut out = audio.to_vec();
        Psola::new(set).process(&mut out);
        out
    }

    fn pitch_of(audio: &[f32]) -> Vec<f32> {
        let mut pitch = Pitch::new(50.0);
        let mut found = vec![];
        for &x in audio {
            if pitch.push(x) {
                found.extend(pitch.hz());
            }
        }
        found
    }

    fn median(mut v: Vec<f32>) -> f32 {
        v.sort_by(f32::total_cmp);
        v[v.len() / 2]
    }

    #[test]
    fn an_impulse_comes_out_after_the_latency() {
        for floor in [60.0, 75.0, 140.0] {
            for formant in [-4.0, 0.0, 4.0] {
                let mut p = Psola::new(Shift::new(5.0, formant, floor));
                let mut audio = vec![0.0; 9600];
                audio[4000] = 1.0;
                p.process(&mut audio);
                let peak = (0..9600)
                    .max_by(|&a, &b| audio[a].abs().total_cmp(&audio[b].abs()))
                    .unwrap();
                let off = peak as i64 - 4000 - p.latency() as i64;
                assert!(off.abs() <= 60, "{floor} Hz {formant}: off by {off}");
                assert!(formant != 0.0 || off == 0);
            }
        }
        assert!(Psola::new(Shift::new(0.0, 0.0, 75.0)).latency() < 480);
    }

    #[test]
    fn unchanged_settings_change_nothing() {
        let set = Shift::new(0.0, 0.0, 75.0);
        let all = [
            vowel(110.0, FORMANTS, 24_000),
            noise(9600),
            glide(200.0, 260.0, 24_000).0,
        ]
        .concat();
        let out = run(set, &all);
        let late = Psola::new(set).latency();
        let error: Vec<f32> = (late..all.len()).map(|i| out[i] - all[i - late]).collect();
        assert!(
            db(&error) < db(&all) - 45.0,
            "{} against {}",
            db(&error),
            db(&all)
        );
    }

    #[test]
    fn pitch_moves_by_what_was_asked() {
        for hz in [90.0, 130.0, 210.0] {
            for semitones in [-9.0, -4.0, 4.0, 8.0] {
                for formant in [-3.0, 0.0, 3.0] {
                    let out = run(
                        Shift::new(semitones, formant, 75.0),
                        &vowel(hz, FORMANTS, 48_000),
                    );
                    let got = median(pitch_of(&out[12_000..]));
                    let off = 1200.0 * (got / hz).log2() - 100.0 * semitones;
                    assert!(
                        off.abs() < 12.0,
                        "{hz} Hz {semitones} st formant {formant}: off by {off} cents"
                    );
                }
            }
        }
    }

    #[test]
    fn formants_move_alone() {
        let voice = vowel(110.0, FORMANTS, 48_000);
        for semitones in [-5.0, 0.0, 6.0] {
            for formant in [-3.0f32, 0.0, 4.0] {
                let out = run(Shift::new(semitones, formant, 75.0), &voice);
                let ratio = (formant / 12.0).exp2();
                let want = FORMANTS[2] * ratio;
                let got = peak_near(&out[12_000..], want * 0.8, want * 1.25);
                assert!(
                    (got / want - 1.0).abs() < 0.07,
                    "{semitones} st {formant}: {got} instead of {want}"
                );
            }
        }
    }

    #[test]
    fn a_smooth_tone_stays_smooth() {
        // Power outside the new pitch and its overtones, for a voice with no pulses at all.
        for semitones in [-3.0f32, 4.0] {
            let out = run(Shift::new(semitones, 0.0, 75.0), &sine(200.0, 48_000));
            let hz = 200.0 * (semitones / 12.0).exp2();
            let clean = crate::fx::testing::without_harmonics(&out[24_000..], hz);
            let rest = db(&clean) - db(&out[24_000..]);
            assert!(rest < -35.0, "{semitones} st: {rest} dB");
        }
    }

    #[test]
    fn hiss_is_not_tuned() {
        let audio = noise(96_000);
        for semitones in [-8.0, 8.0] {
            let out = run(Shift::new(semitones, 2.0, 75.0), &audio);
            assert!(pitch_of(&out).len() < 1500 / 50);
            assert!(
                (db(&out[9600..]) - db(&audio)).abs() < 1.0,
                "{}",
                db(&out[9600..]) - db(&audio)
            );
        }
    }

    #[test]
    fn melody_can_be_flattened_and_snapped() {
        let (audio, _) = glide(150.0, 220.0, 96_000);
        let flat = pitch_of(
            &run(
                Shift {
                    melody: 0.0,
                    ..Shift::new(0.0, 0.0, 75.0)
                },
                &audio,
            )[24_000..],
        );
        let mean = flat.iter().sum::<f32>() / flat.len() as f32;
        // The centre still learns while the glide goes on, so a little drift remains.
        assert!(
            flat.iter()
                .all(|h| (1200.0 * (h / mean).log2()).abs() < 200.0)
        );
        let notes = pitch_of(
            &run(
                Shift {
                    snap: 1.0,
                    ..Shift::new(0.0, 0.0, 75.0)
                },
                &audio,
            )[24_000..],
        );
        let near = notes.iter().filter(|h| {
            let semitone = 12.0 * (**h / 440.0).log2();
            (semitone - semitone.round()).abs() < 0.15
        });
        assert!(near.count() * 10 > notes.len() * 8);
    }

    #[test]
    fn survives_nonsense() {
        let mut p = Psola::new(Shift::new(1e9, -1e9, 0.0));
        let mut audio = vowel(120.0, FORMANTS, 48_000);
        audio[9000] = f32::NAN;
        audio[9001] = f32::INFINITY;
        p.process(&mut audio);
        assert!(audio.iter().all(|x| x.is_finite()));
        p.set(Shift::new(3.0, 0.0, 75.0));
        let mut audio = vowel(120.0, FORMANTS, 48_000);
        p.process(&mut audio);
        let got = median(pitch_of(&audio[24_000..]));
        assert!(
            (1200.0 * (got / 120.0).log2() - 300.0).abs() < 12.0,
            "{got}"
        );
    }

    #[test]
    fn any_voice_can_be_put_on_one_note() {
        let set = Shift {
            centre_hz: Some(110.0),
            melody: 0.0,
            ..Shift::new(0.0, 0.0, 75.0)
        };
        for hz in [95.0, 190.0] {
            let (audio, _) = glide(hz, hz * 1.2, 96_000);
            let got = pitch_of(&run(set, &audio)[24_000..]);
            let off = got
                .iter()
                .filter(|h| (1200.0 * (**h / 110.0).log2()).abs() > 25.0)
                .count();
            assert!(
                off * 50 < got.len(),
                "{hz} Hz: {off} of {} off the note",
                got.len()
            );
        }
    }

    #[test]
    fn moving_the_controls_makes_no_click() {
        let voice = vowel(120.0, FORMANTS, 48_000);
        let sharpest = |a: &[f32]| {
            a[9600..]
                .windows(3)
                .map(|w| (w[0] - 2.0 * w[1] + w[2]).abs())
                .fold(0.0, f32::max)
        };
        let steady = [-6.0, 0.0, 6.0]
            .map(|semitones| sharpest(&run(Shift::new(semitones, 3.0, 75.0), &voice)))
            .into_iter()
            .fold(0.0, f32::max);
        let mut p = Psola::new(Shift::new(0.0, 0.0, 75.0));
        let mut out = voice.clone();
        for (i, block) in out.chunks_mut(480).enumerate() {
            p.set(Shift::new(
                (i * 5 % 13) as f32 - 6.0,
                (i % 7) as f32 - 3.0,
                75.0,
            ));
            p.process(block);
        }
        assert!(
            sharpest(&out) < 1.3 * steady,
            "{} against {steady}",
            sharpest(&out)
        );
    }
}

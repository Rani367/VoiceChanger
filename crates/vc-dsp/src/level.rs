//! After the voice: even loudness, no sharp s, never too loud. And the ear that notices when monitoring over
//! speakers starts to howl.

use crate::filter::Ear;
use crate::fx::filter::{Shape, Svf};
use crate::fx::parts::{Follower, gain, sane};
use crate::fx::resample::Up;
use crate::{Block, RATE};
use realfft::num_complex::Complex32;
use realfft::{RealFftPlanner, RealToComplex};
use std::sync::Arc;

/// The end of the chain: de-esser, loudness rider, limiter. 72 samples late.
///
/// To mix other sounds in, run `de_esser` and `rider` on the voice, mix, and give each output its own `Limiter`.
pub struct Finish {
    pub de_esser: DeEsser,
    pub rider: Rider,
    pub limiter: Limiter,
}

impl Finish {
    /// `lufs` is the loudness to reach: [`LIVE_LUFS`] or [`FILE_LUFS`].
    pub fn new(lufs: f32) -> Self {
        Self {
            de_esser: DeEsser::new(),
            rider: Rider::new(lufs),
            limiter: Limiter::new(),
        }
    }
}

impl Block for Finish {
    fn process(&mut self, audio: &mut [f32]) {
        self.de_esser.process(audio);
        self.rider.process(audio);
        self.limiter.process(audio);
    }
    fn latency(&self) -> usize {
        self.limiter.latency()
    }
    fn reset(&mut self) {
        self.de_esser.reset();
        self.rider.reset();
        self.limiter.reset();
    }
}

/// Speech level for calls and streams.
pub const LIVE_LUFS: f32 = -18.0;
/// Speech level for exported recordings.
pub const FILE_LUFS: f32 = -16.0;

/// 100 ms.
const STEP: usize = 4800;

fn lufs(power: f64) -> f32 {
    (-0.691 + 10.0 * (power + 1e-12).log10()) as f32
}

/// Loudness by ITU-R BS.1770-5 of a mono signal, live and over a whole recording.
pub struct Loudness {
    ear: Ear,
    /// Energy of the step being filled.
    energy: f64,
    filled: usize,
    /// Mean power of the last 3 s in steps, a ring.
    steps: [f64; 30],
    count: usize,
    /// Power and number of the 400 ms windows heard so far, in bins of 0.1 LU from -70 LUFS.
    history: Box<[(f64, u32)]>,
}

impl Loudness {
    pub fn new() -> Self {
        Self {
            ear: Ear::new(),
            energy: 0.0,
            filled: 0,
            steps: [0.0; 30],
            count: 0,
            history: vec![(0.0, 0); 900].into(),
        }
    }

    pub fn push(&mut self, mut audio: &[f32]) {
        while !audio.is_empty() {
            let (now, later) = audio.split_at(audio.len().min(STEP - self.filled));
            self.energy += self.ear.energy(now);
            self.filled += now.len();
            audio = later;
            if self.filled == STEP {
                self.steps[self.count % 30] = self.energy / STEP as f64;
                self.count += 1;
                (self.energy, self.filled) = (0.0, 0);
                if self.count >= 4 {
                    let power = self.mean(4);
                    let bin = (lufs(power) + 70.0) * 10.0;
                    if bin >= 0.0 {
                        let bin = &mut self.history[(bin as usize).min(899)];
                        *bin = (bin.0 + power, bin.1 + 1);
                    }
                }
            }
        }
    }

    fn mean(&self, steps: usize) -> f64 {
        let n = steps.min(self.count);
        (1..=n)
            .map(|i| self.steps[(self.count - i) % 30])
            .sum::<f64>()
            / n.max(1) as f64
    }

    /// Of the last 400 ms, in LUFS.
    pub fn momentary(&self) -> f32 {
        lufs(self.mean(4))
    }

    /// Of the last 3 s, in LUFS.
    pub fn short_term(&self) -> f32 {
        lufs(self.mean(30))
    }

    /// Of everything since the start, without the pauses. Nothing if there was no sound.
    pub fn integrated(&self) -> Option<f32> {
        let over = |bins: &[(f64, u32)]| {
            let (power, count) = bins
                .iter()
                .fold((0.0, 0), |sum, bin| (sum.0 + bin.0, sum.1 + bin.1));
            (count > 0).then(|| power / count as f64)
        };
        let gate = lufs(over(&self.history)?) - 10.0;
        let first = ((gate + 70.0) * 10.0).max(0.0) as usize;
        over(&self.history[first..]).map(lufs)
    }

    pub fn reset(&mut self) {
        self.ear.clear();
        self.history.fill((0.0, 0));
        (self.energy, self.filled, self.count) = (0.0, 0, 0);
    }
}

impl Default for Loudness {
    fn default() -> Self {
        Self::new()
    }
}

/// Integrated loudness of a recording at 48 kHz. Nothing if it is silent or shorter than 400 ms.
pub fn loudness(audio: &[f32]) -> Option<f32> {
    let mut meter = Loudness::new();
    meter.push(audio);
    meter.integrated()
}

/// Brings speech to one loudness, by at most 3 dB per second and only while someone speaks.
pub struct Rider {
    ear: Ear,
    target: f32,
    energy: f64,
    filled: usize,
    /// Power of the last four steps: the standard judges loudness in windows of 400 ms.
    steps: [f64; 4],
    /// Power of the voice as heard, without pauses: the mean of the first windows, later of about four seconds.
    voice: f64,
    windows: u32,
    db: f32,
    goal: f32,
    now: f32,
}

impl Rider {
    const SPEED: f32 = 3.0;
    const RANGE: f32 = 12.0;
    /// Quieter than this is a pause, whatever came before.
    const SILENCE: f32 = -50.0;

    pub fn new(lufs: f32) -> Self {
        Self {
            ear: Ear::new(),
            target: lufs,
            energy: 0.0,
            filled: 0,
            steps: [0.0; 4],
            voice: 0.0,
            windows: 0,
            db: 0.0,
            goal: 0.0,
            now: 1.0,
        }
    }

    pub fn gain_db(&self) -> f32 {
        self.db
    }

    /// Every 100 ms: how loud is the voice, and where should the gain go?
    fn listen(&mut self, step: f64) {
        self.steps.rotate_left(1);
        self.steps[3] = step;
        let power = self.steps.iter().sum::<f64>() / 4.0;
        let loud = lufs(power);
        if lufs(step) < Self::SILENCE {
            self.goal = self.db;
            return;
        }
        if loud > lufs(self.voice) - 10.0 {
            self.windows = (self.windows + 1).min(40);
            // A shout or a laugh is not the voice: it may pull, but only as much as 6 dB more would. The limiter
            // holds it, and the next sentence must not be quiet because of it.
            let power = if self.windows > 20 {
                power.min(4.0 * self.voice)
            } else {
                power
            };
            self.voice += (power - self.voice) / self.windows as f64;
        } else {
            // A pause, or a voice that became much quieter: come down until it counts again.
            self.voice *= 0.97;
        }
        let goal = (self.target - lufs(self.voice)).clamp(-Self::RANGE, Self::RANGE);
        self.goal = self.db + (goal - self.db).clamp(-0.1 * Self::SPEED, 0.1 * Self::SPEED);
    }
}

impl Block for Rider {
    fn process(&mut self, audio: &mut [f32]) {
        let mut rest = audio;
        while !rest.is_empty() {
            let (part, later) = rest.split_at_mut(rest.len().min(480 - self.filled % 480));
            rest = later;
            part.iter_mut().for_each(|x| *x = sane(*x));
            self.energy += self.ear.energy(part);
            self.filled += part.len();
            // The way to the goal takes the 100 ms until the next one.
            let left = (STEP - self.filled + part.len()) as f32;
            self.db += (self.goal - self.db) * part.len() as f32 / left;
            let target = gain(self.db);
            let step = (target - self.now) / part.len() as f32;
            for x in part {
                self.now += step;
                *x *= self.now;
            }
            self.now = target;
            if self.filled == STEP {
                self.listen(self.energy / STEP as f64);
                (self.energy, self.filled) = (0.0, 0);
            }
        }
    }

    fn reset(&mut self) {
        // The gain stays: the same voice is about to go on.
        self.ear.clear();
        (self.energy, self.filled, self.steps, self.goal) = (0.0, 0, [0.0; 4], self.db);
    }
}

/// Turns s and sh down when they stick out of the voice; leaves every other sound alone, bit for bit.
pub struct DeEsser {
    band: Svf,
    hiss: Follower,
    /// Level of the vowels, which an s must not disturb.
    body: Svf,
    voice: Follower,
    /// Splits off what is above 3.5 kHz; one pole, so that the two parts add up again.
    low: f32,
    pull: f32,
    count: usize,
    gain: f32,
    step: f32,
}

impl DeEsser {
    /// Samples between two decisions.
    const EVERY: usize = 16;
    /// Level of an s over that of the voice that is still natural: nine of ten recorded voices stay below it.
    const NATURAL_DB: f32 = -9.0;
    const MOST_DB: f32 = 10.0;
    /// Speech arrives here at about -20 dBFS; this keeps an s at the very beginning from looking sharp.
    const LEAST: f32 = 1e-3;

    pub fn new() -> Self {
        Self {
            band: Svf::new(Shape::HighPass, 5000.0, 0.7, 0.0),
            hiss: Follower::new(1.0, 30.0),
            body: Svf::new(Shape::LowPass, 3000.0, 0.7, 0.0),
            voice: Follower::new(20.0, 3000.0),
            low: 0.0,
            pull: 1.0 - (-std::f32::consts::TAU * 3500.0 / RATE).exp(),
            count: 0,
            gain: 1.0,
            step: 0.0,
        }
    }
}

impl Default for DeEsser {
    fn default() -> Self {
        Self::new()
    }
}

impl Block for DeEsser {
    fn process(&mut self, audio: &mut [f32]) {
        for x in audio {
            *x = sane(*x);
            let hiss = self.hiss.step(self.band.step(*x).powi(2));
            let voice = self.voice.step(self.body.step(*x).powi(2)).max(Self::LEAST);
            if self.count == 0 {
                self.count = Self::EVERY;
                let over = 10.0 * (hiss / voice + 1e-9).log10() - Self::NATURAL_DB;
                let target = if over > 0.0 {
                    gain(-(0.7 * over).min(Self::MOST_DB))
                } else {
                    1.0
                };
                self.step = (target - self.gain) / Self::EVERY as f32;
                if target == 1.0 && self.gain > 0.9999 {
                    (self.gain, self.step) = (1.0, 0.0);
                }
            }
            self.count -= 1;
            self.gain += self.step;
            self.low += (*x - self.low) * self.pull;
            if self.gain != 1.0 {
                *x -= (1.0 - self.gain) * (*x - self.low);
            }
        }
    }
    fn reset(&mut self) {
        *self = Self::new();
    }
}

/// Keeps the true peak, also between samples, at or below -1 dBTP as meters measure it. Noise with full energy up to
/// 24 kHz, where every converter draws the wave a little differently, may reach -0.4. Exact and transparent below that.
pub struct Limiter {
    past: [f32; Self::LATENCY],
    at: usize,
    up: Up,
    /// Gain each recent sample needs, a ring, and the least of them.
    needs: [u32; Self::HOLD],
    needs_at: usize,
    least: u32,
    released: u32,
    soft: [Average; 2],
}

/// Gains are whole numbers up to this, so that long sums stay exact and full gain is exactly 1.
const ONE: u32 = 1 << 30;

/// Moving average.
struct Average {
    values: [u32; Self::SPAN],
    at: usize,
    sum: u64,
}

impl Average {
    /// Two of them must fit between the moment a peak is seen and the moment it leaves.
    const SPAN: usize = (Limiter::LATENCY - Limiter::BETWEEN) / 2;

    fn new() -> Self {
        Self {
            values: [ONE; Self::SPAN],
            at: 0,
            sum: Self::SPAN as u64 * ONE as u64,
        }
    }
    fn step(&mut self, x: u32) -> u32 {
        self.sum = self.sum + x as u64 - self.values[self.at] as u64;
        self.values[self.at] = x;
        self.at = (self.at + 1) % Self::SPAN;
        (self.sum / Self::SPAN as u64) as u32
    }
}

impl Limiter {
    pub const LATENCY: usize = 72;
    /// Four points per sample can miss the very top of a wave, and meters differ by a quarter of a decibel.
    const CEILING_DB: f32 = -1.5;
    /// Delay of the interpolation that looks between the samples.
    const BETWEEN: usize = 16;
    /// Long enough that every value averaged for a sample, and for the one after, has seen its need.
    const HOLD: usize = Self::LATENCY - Self::BETWEEN + 2;
    /// Share of the way back that is made per sample: 80 ms.
    const RELEASE: u32 = 3840;

    pub fn new() -> Self {
        Self {
            past: [0.0; Self::LATENCY],
            at: 0,
            up: Up::new(4, 2 * Self::BETWEEN, 0.5),
            needs: [ONE; Self::HOLD],
            needs_at: 0,
            least: ONE,
            released: ONE,
            soft: [Average::new(), Average::new()],
        }
    }

    /// How much it holds back right now, in dB.
    pub fn reduction_db(&self) -> f32 {
        -20.0 * (self.released as f32 / ONE as f32).log10()
    }
}

impl Default for Limiter {
    fn default() -> Self {
        Self::new()
    }
}

impl Block for Limiter {
    fn process(&mut self, audio: &mut [f32]) {
        let ceiling = gain(Self::CEILING_DB);
        for x in audio {
            let new = sane(*x);
            self.up.push(new);
            let sample = self.past[(self.at + Self::LATENCY - Self::BETWEEN) % Self::LATENCY];
            let peak = (0..4).fold(sample.abs(), |peak, phase| {
                peak.max(self.up.at(phase).abs())
            });
            let need = if peak <= ceiling {
                ONE
            } else {
                (ceiling / peak * ONE as f32) as u32
            };

            let gone = std::mem::replace(&mut self.needs[self.needs_at], need);
            self.needs_at = (self.needs_at + 1) % Self::HOLD;
            self.least = if need <= self.least {
                need
            } else if gone == self.least && gone != ONE {
                self.needs.iter().fold(ONE, |a, &b| a.min(b))
            } else {
                self.least
            };
            self.released = if self.least <= self.released {
                self.least
            } else {
                // The constant part lets it arrive.
                let left = self.least - self.released;
                self.released + (left / Self::RELEASE + 256).min(left)
            };
            let [first, second] = &mut self.soft;
            let gain = second.step(first.step(self.released));

            let old = std::mem::replace(&mut self.past[self.at], new);
            self.at = (self.at + 1) % Self::LATENCY;
            *x = if gain == ONE {
                old
            } else {
                old * (gain as f32 / ONE as f32)
            };
        }
    }
    fn latency(&self) -> usize {
        Self::LATENCY
    }
    fn reset(&mut self) {
        self.past.fill(0.0);
        self.up.clear();
        self.needs.fill(ONE);
        (self.least, self.released) = (ONE, ONE);
        self.soft = [Average::new(), Average::new()];
    }
}

/// Notices a microphone that hears its own loudspeaker: one tone that rules over everything else and keeps
/// growing, or a loud sound that does not waver. Voices have overtones, syllables, and never hold still.
pub struct Howl {
    fft: Arc<dyn RealToComplex<f32>>,
    window: Box<[f32]>,
    recent: Box<[f32]>,
    time: Box<[f32]>,
    spectrum: Box<[Complex32]>,
    scratch: Box<[Complex32]>,
    filled: usize,
    /// The last frames of 10 ms, newest last.
    frames: [Frame; Self::STEADY],
}

#[derive(Clone, Copy)]
struct Frame {
    db: f32,
    /// Frequency of the tone that rules, in FFT bins.
    tone: Option<f32>,
}

impl Howl {
    const SIZE: usize = 1024;
    const HOP: usize = 480;
    const SILENT: Frame = Frame {
        db: -120.0,
        tone: None,
    };
    /// Frames of evidence for a tone, and how much it must grow in that time.
    const TONE: usize = 25;
    const GROWTH_DB: f32 = 5.0;
    /// This loud, it need not grow any more: something already holds it.
    const LOUD_DB: f32 = -15.0;
    /// Frames for which a loud sound must stay within 3 dB.
    const STEADY: usize = 50;
    /// Bin at 1 kHz. Below it a hummed note comes close to a tone, so the tone must be purer and stiller than any
    /// voice; above, voices have none, and long loops hesitate between neighbours.
    const HIGH: f32 = 21.0;
    /// Share of all energy that a tone has, and its largest drift in bins of 47 Hz: below and above 1 kHz.
    const SHARE: [f32; 2] = [0.97, 0.6];
    const DRIFT: [f32; 2] = [0.12, 2.0];

    pub fn new() -> Self {
        let fft = RealFftPlanner::new().plan_fft_forward(Self::SIZE);
        let hann = |i: usize| {
            0.5 - 0.5 * (std::f32::consts::TAU * (i as f32 + 0.5) / Self::SIZE as f32).cos()
        };
        Self {
            window: (0..Self::SIZE).map(hann).collect(),
            recent: vec![0.0; Self::SIZE].into(),
            time: vec![0.0; Self::SIZE].into(),
            spectrum: fft.make_output_vec().into(),
            scratch: fft.make_scratch_vec().into(),
            fft,
            filled: 0,
            frames: [Self::SILENT; Self::STEADY],
        }
    }

    /// Listens to the microphone. True from the moment it is sure for as long as the sound lasts. The caller then
    /// turns the loudspeaker off.
    pub fn hear(&mut self, mut audio: &[f32]) -> bool {
        while !audio.is_empty() {
            let (now, later) = audio.split_at(audio.len().min(Self::HOP - self.filled));
            let from = Self::SIZE - Self::HOP + self.filled;
            for (recent, &x) in self.recent[from..].iter_mut().zip(now) {
                *recent = sane(x);
            }
            self.filled += now.len();
            audio = later;
            if self.filled == Self::HOP {
                self.filled = 0;
                self.frames.rotate_left(1);
                self.frames[Self::STEADY - 1] = self.frame();
                self.recent.copy_within(Self::HOP.., 0);
            }
        }
        self.is_steady() || self.is_tone()
    }

    fn frame(&mut self) -> Frame {
        for ((t, x), w) in self.time.iter_mut().zip(&self.recent).zip(&self.window) {
            *t = x * w;
        }
        self.fft
            .process_with_scratch(&mut self.time, &mut self.spectrum, &mut self.scratch)
            .expect("sizes are fixed");
        // From 90 Hz to 12 kHz.
        let power = |bin: usize| self.spectrum[bin].norm_sqr();
        let total: f32 = (2..256).map(power).sum();
        // The squares under a Hann window add up to 3/8, half of them in the negative frequencies.
        let db = 10.0 * (total / (0.1875 * (Self::SIZE as f32).powi(2)) + 1e-12).log10();
        // Small loudspeakers cannot howl below 190 Hz.
        let top = (4..254).fold(
            4,
            |top, bin| if power(bin) > power(top) { bin } else { top },
        );
        let around: f32 = (top - 2..=top + 2).map(power).sum();
        let [a, b, c] = [top - 1, top, top + 1].map(|bin| (power(bin) + 1e-20).ln());
        let tone = top as f32 + 0.5 * (a - c) / (a - 2.0 * b + c - 1e-9);
        let rules = db > -60.0 && around > Self::SHARE[(tone > Self::HIGH) as usize] * total;
        Frame {
            db,
            tone: rules.then_some(tone),
        }
    }

    fn is_steady(&self) -> bool {
        let (low, high) = span(self.frames.iter().map(|f| f.db));
        low > Self::LOUD_DB && high - low < 3.0
    }

    fn is_tone(&self) -> bool {
        let frames = &self.frames[Self::STEADY - Self::TONE..];
        let (low, high) = span(frames.iter().filter_map(|f| f.tone));
        // A sound on top may spoil a frame or two.
        let missing = frames.iter().filter(|f| f.tone.is_none()).count();
        let mean =
            |frames: &[Frame]| frames.iter().map(|f| f.db).sum::<f32>() / frames.len() as f32;
        let (then, now) = (mean(&frames[..5]), mean(&frames[Self::TONE - 5..]));
        missing <= 2
            && high - low < Self::DRIFT[(low > Self::HIGH) as usize]
            && (now - then > Self::GROWTH_DB || now > Self::LOUD_DB)
    }

    pub fn reset(&mut self) {
        self.recent.fill(0.0);
        self.frames = [Self::SILENT; Self::STEADY];
        self.filled = 0;
    }
}

/// Least and greatest.
fn span(values: impl Iterator<Item = f32>) -> (f32, f32) {
    values.fold((f32::MAX, f32::MIN), |(low, high), x| {
        (low.min(x), high.max(x))
    })
}

impl Default for Howl {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::parts::Noise;
    use crate::fx::testing::{db, glide, noise, sine, vowel};
    use crate::resample::convert;

    fn scaled(audio: &[f32], by_db: f32) -> Vec<f32> {
        audio.iter().map(|x| x * gain(by_db)).collect()
    }

    /// Highest point of the wave between the samples too, in dBFS.
    fn true_peak(audio: &[f32]) -> f32 {
        20.0 * convert(audio, 48_000, 768_000)
            .iter()
            .fold(1e-9f32, |m, x| m.max(x.abs()))
            .log10()
    }

    /// Syllables with pitch and rests, about as loud as speech.
    fn speech(seconds: usize) -> Vec<f32> {
        let syllable = |i: usize| {
            let (from, to) = ([120.0, 150.0, 110.0][i % 3], [140.0, 100.0, 130.0][i % 3]);
            let mut s = glide(from, to, 14_400).0;
            let len = s.len();
            s.iter_mut()
                .enumerate()
                .for_each(|(i, x)| *x *= (i.min(len - i) as f32 / 960.0).min(1.0));
            s.resize(if i % 5 == 4 { 38_400 } else { 16_800 }, 0.0);
            s
        };
        (0..).flat_map(syllable).take(seconds * 48_000).collect()
    }

    #[test]
    fn loudness_follows_the_standard() {
        // BS.1770: a full-scale 997 Hz sine in one channel reads -3.01.
        let full = loudness(&sine(997.0, 5 * 48_000)).unwrap();
        assert!((full + 3.01).abs() < 0.03, "{full}");
        // EBU Tech 3341, cases 3 to 5 in one channel: quiet parts do not count, very quiet ones not at all.
        for (parts, want) in [
            (vec![(-36.0, 10), (-23.0, 60), (-36.0, 10)], -26.0),
            (
                vec![
                    (-72.0, 10),
                    (-36.0, 10),
                    (-23.0, 60),
                    (-36.0, 10),
                    (-72.0, 10),
                ],
                -26.0,
            ),
            (vec![(-26.0, 20), (-20.0, 20), (-26.0, 20)], -26.0),
        ] {
            let mut meter = Loudness::new();
            for (level, seconds) in parts {
                meter.push(&scaled(&sine(1000.0, seconds * 48_000), level));
            }
            let got = meter.integrated().unwrap();
            assert!((got - want).abs() < 0.1, "{got} instead of {want}");
        }
        assert_eq!(loudness(&[0.0; 96_000]), None);
    }

    #[test]
    fn momentary_and_short_term_forget() {
        let mut meter = Loudness::new();
        meter.push(&sine(997.0, 3 * 48_000));
        assert!((meter.short_term() + 3.01).abs() < 0.05);
        meter.push(&vec![0.0; 24_000]);
        assert!(meter.momentary() < -60.0 && meter.short_term() > -5.0);
        meter.push(&vec![0.0; 3 * 48_000]);
        assert!(meter.short_term() < -60.0);
    }

    #[test]
    fn rider_reaches_the_target_from_both_sides_and_rests_in_pauses() {
        let voice = speech(20);
        let own = loudness(&voice).unwrap();
        for start in [-28.0, -18.0, -9.0] {
            let mut audio = scaled(&voice, start - own);
            let mut rider = Rider::new(LIVE_LUFS);
            audio.chunks_mut(480).for_each(|b| rider.process(b));
            let end = loudness(&audio[10 * 48_000..]).unwrap();
            assert!((end - LIVE_LUFS).abs() < 1.0, "from {start}: {end}");
            // Quiet noise in a long pause is not pulled up.
            let before = rider.gain_db();
            rider.process(&mut scaled(&noise(10 * 48_000), -45.0));
            assert!(
                (rider.gain_db() - before).abs() < 0.35,
                "{} to {}",
                before,
                rider.gain_db()
            );
        }
    }

    #[test]
    fn rider_never_moves_faster_than_it_says() {
        let mut audio = scaled(&speech(8), -14.0);
        let dry = audio.clone();
        let mut rider = Rider::new(LIVE_LUFS);
        audio.chunks_mut(333).for_each(|b| rider.process(b));
        // Gain where there is sound, and when.
        let gains: Vec<(usize, f32)> = (0..audio.len())
            .filter(|&i| dry[i].abs() > 1e-3)
            .map(|i| (i, 20.0 * (audio[i] / dry[i]).log10()))
            .collect();
        for w in gains.windows(2) {
            let seconds = (w[1].0 - w[0].0) as f32 / RATE;
            assert!(
                (w[1].1 - w[0].1).abs() < 1.05 * Rider::SPEED * seconds + 1e-3,
                "{w:?}"
            );
        }
        assert!(rider.gain_db() > 5.0);
    }

    #[test]
    fn de_esser_lowers_sharp_s_and_nothing_else() {
        let voice = vowel(130.0, [600.0, 1300.0, 2600.0], 48_000);
        let mut same = voice.clone();
        DeEsser::new().process(&mut same);
        assert!(same == voice, "a vowel must pass bit for bit");

        let hiss = |level: f32| {
            let mut n = Noise::new(4);
            let mut band = Svf::new(Shape::HighPass, 5500.0, 0.7, 0.0);
            let s: Vec<f32> = (0..7200).map(|_| band.step(n.step())).collect();
            let by = level - db(&s);
            scaled(&s, by)
        };
        let after = |level: f32| {
            let mut audio = [voice.clone(), hiss(level), voice.clone()].concat();
            DeEsser::new().process(&mut audio);
            db(&audio[49_000..55_000]) - level
        };
        // The voice is at -20 dBFS: an s at -30 is natural, one at -16 is sharp.
        assert!(after(-30.0) > -0.3, "{}", after(-30.0));
        assert!((-8.0..-4.5).contains(&after(-16.0)), "{}", after(-16.0));
    }

    #[test]
    fn limiter_holds_the_true_peak() {
        let mut n = Noise::new(9);
        // Quarter-rate sine between the samples, dense noise, single clicks, a sudden tone, shouted speech.
        let quarter: Vec<f32> = (0..9600)
            .map(|i| 2.0 * (std::f32::consts::FRAC_PI_4 * (2 * i + 1) as f32).sin())
            .collect();
        let mut band = [
            Svf::new(Shape::LowPass, 15_000.0, 0.54, 0.0),
            Svf::new(Shape::LowPass, 15_000.0, 1.3, 0.0),
        ];
        let dense: Vec<f32> = (0..19_200)
            .map(|_| crate::fx::filter::in_series(&mut band, 3.0 * n.step()))
            .collect();
        let clicks: Vec<f32> = (0..19_200)
            .map(|i| if i % 1999 == 0 { 4.0 } else { 0.1 * n.step() })
            .collect();
        let sudden = [
            vec![0.0; 2400],
            scaled(&sine(7000.0, 9600), 12.0),
            vec![0.0; 2400],
        ]
        .concat();
        let shout = scaled(&speech(1), 24.0);
        for (name, audio) in [
            ("quarter", quarter),
            ("noise", dense),
            ("clicks", clicks),
            ("sudden", sudden),
            ("shout", shout),
        ] {
            let mut out = audio.clone();
            Limiter::new().process(&mut out);
            let peak = true_peak(&out);
            assert!((-3.0..=-1.0).contains(&peak), "{name}: {peak} dBTP");
        }
    }

    #[test]
    fn limiter_is_a_pure_delay_below_the_ceiling() {
        let mut loud = scaled(&sine(300.0, 9600), 10.0);
        let quiet = scaled(&speech(2), -6.0);
        let mut limiter = Limiter::new();
        limiter.process(&mut loud);
        // Also after it has worked: the gain comes back to exactly one.
        let mut out = quiet.clone();
        limiter.process(&mut out);
        assert!(out[48_000..] == quiet[48_000 - Limiter::LATENCY..quiet.len() - Limiter::LATENCY]);
        assert_eq!(limiter.reduction_db(), 0.0);
        let mut broken = [f32::NAN; 100];
        limiter.process(&mut broken);
        let mut after = quiet.clone();
        limiter.process(&mut after);
        assert!(after.iter().all(|x| x.is_finite()) && db(&after) > -40.0);
    }

    #[test]
    fn limiter_keeps_a_tone_clean() {
        // Distortion of a steady tone 6 dB over the ceiling.
        let mut audio = scaled(&sine(1000.0, 48_000), 5.0);
        Limiter::new().process(&mut audio);
        let tail = &audio[24_000..];
        let harmonics = [2000.0, 3000.0, 5000.0].map(|hz| crate::fx::testing::level_at(tail, hz));
        assert!(harmonics.iter().all(|&h| h < -58.0), "{harmonics:?}");
    }

    /// What the microphone hears in a room with a loudspeaker that plays it back `late` samples later. `loop_db`
    /// is the gain of the way round at the frequency that likes it most: above 0 it howls.
    fn room(voice: &[f32], loop_db: f32, late: usize) -> Vec<f32> {
        // The direct sound and 60 reflections that die away within 0.2 s.
        let mut n = Noise::new(late as u32);
        let echoes: Vec<(usize, f32)> = (0..60)
            .map(|i| {
                (
                    i * 160 + (n.step().abs() * 150.0) as usize,
                    n.step() * gain(i as f32 * -0.5),
                )
            })
            .collect();
        let answer = |hz: f32| {
            let turn = |at: usize| (std::f32::consts::TAU * hz * at as f32 / RATE).sin_cos();
            let (re, im) = echoes.iter().fold((0.0, 0.0), |(re, im), &(at, by)| {
                let (sin, cos) = turn(at);
                (re + by * cos, im + by * sin)
            });
            re.hypot(im)
        };
        // Small loudspeakers have no bass, soft furniture takes the treble.
        let mut sound = [
            Svf::new(Shape::HighPass, 400.0, 0.7, 0.0),
            Svf::new(Shape::LowPass, 5000.0, 0.7, 0.0),
        ];
        let most = (400..5000).map(|hz| answer(hz as f32)).fold(0.0, f32::max);
        let mut speaker = vec![0.0f32; voice.len()];
        let mut mic = vec![0.0f32; voice.len()];
        for i in 0..voice.len() {
            let back: f32 = echoes
                .iter()
                .filter(|e| i >= late + e.0)
                .map(|e| speaker[i - late - e.0] * e.1)
                .sum();
            mic[i] =
                voice[i] + sound.iter_mut().fold(back, |x, f| f.step(x)) * gain(loop_db) / most;
            speaker[i] = mic[i].clamp(-1.0, 1.0);
        }
        mic
    }

    #[test]
    fn howl_is_noticed_and_voices_are_not() {
        let voice = scaled(&speech(12), -6.0);
        for (late, loop_db) in [
            (1400, 1.5),
            (1400, 4.0),
            (4800, 3.0),
            (9600, 3.0),
            (9600, 6.0),
        ] {
            let mic = room(&voice, loop_db, late);
            let mut howl = Howl::new();
            let at = mic.chunks(480).position(|b| howl.hear(b)).map(|i| i * 480);
            let at = at.unwrap_or_else(|| panic!("a loop of {late} samples was not noticed"));
            // Before it is painful: soon after the moment when it drowns the voice.
            let quiet = |a: &[f32]| db(a).max(-30.0);
            let loud = |i: &usize| quiet(&mic[*i..i + 4800]) > quiet(&voice[*i..i + 4800]) + 6.0;
            let loud = (0..mic.len() - 4800).step_by(480).find(loud).unwrap();
            let (level, after) = (db(&mic[at - 480..at]), (at - loud) as f32 / RATE);
            println!(
                "late {late}, loop {loop_db} dB: noticed at {level:.0} dBFS, {after:.1} s after it drowned the voice"
            );
            // Slow howls are caught while still soft. Fast ones reach the limit first; then time is what counts.
            assert!(
                level < -12.0 || after < 3.0,
                "late {late}, loop {loop_db}: {level} dBFS after {after} s"
            );
            // A loop just below howling is left alone, and so is the voice.
            let mut howl = Howl::new();
            assert!(!room(&voice, -6.0, late).chunks(480).any(|b| howl.hear(b)));
        }
        for hz in [180.0, 260.0, 420.0] {
            // Someone sings and gets louder.
            let mut song = vowel(hz, [320.0, 900.0, 2300.0], 96_000);
            song.iter_mut()
                .enumerate()
                .for_each(|(i, x)| *x *= gain(i as f32 / 96_000.0 * 24.0 - 12.0));
            let mut howl = Howl::new();
            assert!(!song.chunks(480).any(|b| howl.hear(b)), "{hz} Hz");
        }
    }

    #[test]
    fn finish_reports_its_delay() {
        let mut chain = Finish::new(LIVE_LUFS);
        let mut audio = vec![0.0; 960];
        audio[300] = 0.1;
        chain.process(&mut audio);
        let peak = (0..960)
            .max_by(|&a, &b| audio[a].abs().total_cmp(&audio[b].abs()))
            .unwrap();
        assert_eq!(peak, 300 + chain.latency());
    }
}

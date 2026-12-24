//! From the microphone to the neural voice: takes away rumble, noise and pauses, and brings every speaker and
//! microphone to one level.

use crate::dfn3::{self, Enhancer, HOP};
use crate::filter::HighPass;
use crate::fx::filter::{Shape, Svf};
use crate::fx::parts::{Smooth, gain, pull, sane};
use crate::resample::{Quality, Resampler};
use crate::{Block, RATE};

/// The whole chain: high-pass, automatic gain, noise removal, gate. The gain comes first because the network
/// takes speech below about -40 dBFS for noise.
pub struct Clean {
    high_pass: HighPass,
    level: AutoGain,
    denoiser: Option<Denoiser>,
    gate: Gate,
}

impl Clean {
    /// With `denoise` the noise goes even while someone speaks, 30 ms late. Without, the chain adds no delay
    /// and only pauses become quiet. To change from one to the other, build a new chain. The strength starts
    /// at 0.6.
    pub fn new(denoise: bool) -> Self {
        let mut chain = Self {
            high_pass: HighPass::new(),
            level: AutoGain::new(),
            denoiser: denoise.then(Denoiser::new),
            gate: Gate::new(),
        };
        chain.set_strength(0.6);
        chain
    }

    /// 0 leaves the noise alone, 1 takes away all it can. 0.6 lowers noise by 24 dB, enough for most rooms, and
    /// changes the voice less.
    pub fn set_strength(&mut self, strength: f32) {
        let strength = sane(strength).clamp(0.0, 1.0);
        if let Some(denoiser) = &mut self.denoiser {
            denoiser.set_strength(strength);
        }
        self.gate.set_strength(strength);
    }

    /// Off keeps the present gain.
    pub fn set_auto_gain(&mut self, on: bool) {
        self.level.on = on;
    }

    /// Gain in dB that the automatic has found. Worth keeping per microphone, for a good start next time.
    pub fn gain_db(&self) -> f32 {
        self.level.db
    }

    /// Where the automatic starts from. A jump, so call it before the audio starts.
    pub fn set_gain_db(&mut self, db: f32) {
        self.level.set(db);
        self.level.now = gain(self.level.db);
    }

    /// How probable a voice was at the end of the last block, before the gate.
    pub fn voice(&self) -> f32 {
        self.gate.listener.voice
    }

    /// Whether the last block had speech in it, or the pause since is still short. While this is false the
    /// neural voice needs no input: noise would only make it babble.
    pub fn speaking(&self) -> bool {
        self.gate.open
    }
}

impl Block for Clean {
    fn prepare(&mut self, max_block: usize) {
        if let Some(denoiser) = &mut self.denoiser {
            denoiser.prepare(max_block);
        }
    }

    fn process(&mut self, audio: &mut [f32]) {
        self.high_pass.process(audio);
        self.level.process(audio);
        if let Some(denoiser) = &mut self.denoiser {
            denoiser.process(audio);
        }
        self.gate.process(audio);
    }

    fn latency(&self) -> usize {
        self.denoiser.as_ref().map_or(0, Block::latency)
    }

    fn reset(&mut self) {
        self.high_pass.reset();
        self.level.reset();
        if let Some(denoiser) = &mut self.denoiser {
            denoiser.reset();
        }
        self.gate.reset();
    }
}

/// Neural noise removal for blocks of any size. Expects speech around -20 dBFS.
pub struct Denoiser {
    net: Box<Enhancer>,
    /// The untouched input, as late as the clean output.
    dry: Box<[f32]>,
    dry_at: usize,
    strength: f32,
    wet: Smooth,
    /// Frames until the network has heard enough to be used, after a time when it was not needed.
    warming: usize,
    asleep: bool,
    input: Vec<f32>,
    output: Vec<f32>,
    /// Delay that makes blocks fit the network's frames.
    padding: usize,
}

const WARM_UP: usize = dfn3::DELAY / HOP;

/// Share of the clean signal that leaves noise `40 * strength` dB lower.
fn share(strength: f32) -> f32 {
    1.0 - gain(-40.0 * strength)
}

impl Denoiser {
    pub fn new() -> Self {
        let mut denoiser = Self {
            net: Box::new(Enhancer::new()),
            dry: vec![0.0; dfn3::DELAY].into(),
            dry_at: 0,
            strength: 1.0,
            wet: Smooth::new(share(1.0), 20.0),
            warming: 0,
            asleep: false,
            input: Vec::with_capacity(2 * HOP),
            output: Vec::with_capacity(2 * HOP),
            padding: 0,
        };
        denoiser.prepare(HOP);
        denoiser
    }

    /// 0 is the input, 1 lowers noise by 40 dB.
    pub fn set_strength(&mut self, strength: f32) {
        self.strength = strength.clamp(0.0, 1.0);
        self.wet.set(share(self.strength));
    }

    fn frame(&mut self, frame: &mut [f32; HOP]) {
        let off = self.strength == 0.0 && self.wet.now() == 0.0;
        if off && !self.asleep {
            self.net.reset();
        } else if self.asleep && !off {
            self.warming = WARM_UP;
        }
        self.asleep = off;
        let mut clean = *frame;
        if !off {
            self.net.process(&mut clean);
        }
        let ready = self.warming == 0;
        self.warming = self.warming.saturating_sub(1);
        for (x, clean) in frame.iter_mut().zip(clean) {
            let dry = std::mem::replace(&mut self.dry[self.dry_at], *x);
            self.dry_at = (self.dry_at + 1) % self.dry.len();
            *x = if ready {
                dry + (clean - dry) * self.wet.step()
            } else {
                dry
            };
        }
    }
}

impl Default for Denoiser {
    fn default() -> Self {
        Self::new()
    }
}

impl Block for Denoiser {
    /// Every block must have `max_block` samples, or a multiple of what `max_block` and 480 have in common.
    /// (Any other size costs one gap of silence, and up to 10 ms more delay from then on: ask `latency` again.)
    /// Blocks of whole 10 ms then need no more delay than the network itself.
    fn prepare(&mut self, max_block: usize) {
        let (mut a, mut b) = (HOP, max_block);
        while b > 0 {
            (a, b) = (b, a % b);
        }
        self.padding = HOP - a;
        self.input.clear();
        self.output.clear();
        self.output.resize(self.padding, 0.0);
    }

    fn process(&mut self, audio: &mut [f32]) {
        for part in audio.chunks_mut(HOP) {
            self.input.extend(part.iter().map(|&x| sane(x)));
            if let Some(&(mut frame)) = self.input.first_chunk::<HOP>() {
                self.frame(&mut frame);
                self.output.extend_from_slice(&frame);
                self.input.copy_within(HOP.., 0);
                self.input.truncate(self.input.len() - HOP);
            }
            // Too few only if the caller broke the rule above: then one gap, and from there on enough delay for blocks
            // of any size.
            let ready = self.output.len();
            if ready < part.len() {
                let gap = HOP - 1 - self.padding;
                self.output.resize(ready + gap, 0.0);
                self.output.copy_within(..ready, gap);
                self.output[..gap].fill(0.0);
                self.padding = HOP - 1;
            }
            part.copy_from_slice(&self.output[..part.len()]);
            self.output.copy_within(part.len().., 0);
            self.output.truncate(self.output.len() - part.len());
        }
    }

    fn latency(&self) -> usize {
        dfn3::DELAY + self.padding
    }

    fn reset(&mut self) {
        self.net.reset();
        self.dry.fill(0.0);
        self.wet.jump();
        self.warming = 0;
        self.input.clear();
        self.output.clear();
        self.output.resize(self.padding, 0.0);
    }
}

/// Probability above which something is certainly a voice.
pub(crate) const SURE: f32 = 0.5;

/// Tells voices from other sounds at any level. A new answer every 16 ms, usually within 40 ms of the first sound.
pub struct Listener {
    down: Resampler,
    detector: Box<earshot::Detector>,
    frame: [f32; earshot::FRAME_SIZE],
    filled: usize,
    voice: f32,
}

impl Listener {
    pub fn new() -> Self {
        Self {
            down: Resampler::new(48_000, 16_000, Quality::Live),
            detector: earshot::Detector::default_boxed(),
            frame: [0.0; earshot::FRAME_SIZE],
            filled: 0,
            voice: 0.0,
        }
    }

    /// Takes at most 480 samples and returns the probability that there is a voice now.
    pub fn hear(&mut self, audio: &[f32]) -> f32 {
        let mut low = [0.0; HOP / 3 + 2];
        let n = self.down.process(audio, &mut low);
        for &x in &low[..n] {
            self.frame[self.filled] = x;
            self.filled += 1;
            if self.filled == self.frame.len() {
                self.voice = self.detector.predict(&self.frame[..]).as_f32();
                self.filled = 0;
            }
        }
        self.voice
    }

    pub fn reset(&mut self) {
        self.down.reset();
        self.detector.reset();
        self.filled = 0;
        self.voice = 0.0;
    }
}

impl Default for Listener {
    fn default() -> Self {
        Self::new()
    }
}

/// 1 ms.
const SLICE: usize = 48;
const SLICES: usize = HOP / SLICE;

/// Makes pauses quiet. Any sound that rises out of the background opens it within the same millisecond, because
/// consonants come before anything can know that they are speech. The listener then decides whether it stays open.
pub struct Gate {
    listener: Listener,
    bands: [Riser; 2],
    /// Samples of the slice that the last block left unfinished.
    begun: usize,
    /// Samples for which the gate stays open without further sign of speech.
    hold: usize,
    /// Samples since the listener was last sure, counted while open.
    unsure: usize,
    /// Samples since the last rise.
    calm: usize,
    open: bool,
    gain: f32,
    floor: f32,
    attack: f32,
    release: f32,
}

impl Gate {
    /// A rise alone is trusted this long; the listener needs up to 200 ms to agree.
    const PROOF: usize = 400 * SLICE;
    const CALM: usize = 20 * SLICE;
    const HOLD_RISE: usize = 80 * SLICE;
    const HOLD_VOICE: usize = 200 * SLICE;
    /// Slices of the same block that are opened before the first loud one. Blocks shorter than this open later.
    const AHEAD: usize = 4;

    pub fn new() -> Self {
        Self {
            listener: Listener::new(),
            // Vowels and voiced consonants; then s, f, t, whose energy is where rooms are quiet.
            bands: [Riser::new(500.0, 3500.0), Riser::new(3500.0, 12_000.0)],
            begun: 0,
            hold: 0,
            unsure: 0,
            calm: 0,
            open: false,
            gain: 1.0,
            floor: gain(-40.0),
            attack: pull(0.7),
            release: pull(40.0),
        }
    }

    /// 0 changes nothing, 1 makes pauses 40 dB quieter.
    pub fn set_strength(&mut self, strength: f32) {
        self.floor = gain(-40.0 * strength.clamp(0.0, 1.0));
    }

    /// Whether any of the last block passed.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// At most 10 ms.
    fn part(&mut self, audio: &mut [f32]) {
        audio.iter_mut().for_each(|x| *x = sane(*x));
        let voice = self.listener.hear(audio);
        // The first piece ends the slice that the last block began.
        let first = (SLICE - self.begun).min(audio.len());
        let (head, tail) = audio.split_at_mut(first);
        let mut rises = [false; SLICES + 1];
        for (piece, rise) in std::iter::once(&*head)
            .chain(tail.chunks(SLICE))
            .zip(&mut rises)
        {
            self.begun = (self.begun + piece.len()) % SLICE;
            // Both bands must hear every piece.
            for band in &mut self.bands {
                *rise |= band.rises(piece, self.begun == 0);
            }
        }
        if voice > SURE {
            self.hold = self.hold.max(Self::HOLD_VOICE);
            self.unsure = 0;
        }
        for (i, piece) in std::iter::once(head)
            .chain(tail.chunks_mut(SLICE))
            .enumerate()
        {
            let rise = rises[i..rises.len().min(i + 1 + Self::AHEAD)].contains(&true);
            if rise && self.unsure < Self::PROOF {
                self.hold = self.hold.max(Self::HOLD_RISE);
            }
            // A sound that never turned into speech is let go. After a quiet moment the next one gets its own
            // chance: people breathe in before they speak.
            self.calm = if rise {
                0
            } else {
                self.calm.saturating_add(piece.len())
            };
            self.unsure = if self.calm < Self::CALM {
                self.unsure.saturating_add(piece.len())
            } else {
                0
            };
            let open = self.hold > 0;
            self.hold = self.hold.saturating_sub(piece.len());
            self.open |= open;

            let (target, pull) = if open {
                (1.0, self.attack)
            } else {
                (self.floor, self.release)
            };
            if (self.gain - target).abs() < 1e-4 {
                self.gain = target;
            }
            for x in piece {
                self.gain += (target - self.gain) * pull;
                *x *= self.gain;
            }
        }
    }
}

impl Default for Gate {
    fn default() -> Self {
        Self::new()
    }
}

impl Block for Gate {
    fn process(&mut self, audio: &mut [f32]) {
        self.open = false;
        for part in audio.chunks_mut(HOP) {
            self.part(part);
        }
    }
    fn reset(&mut self) {
        self.listener.reset();
        self.bands.iter_mut().for_each(Riser::reset);
        (self.begun, self.hold, self.unsure, self.calm) = (0, 0, 0, 0);
        (self.open, self.gain) = (false, 1.0);
    }
}

/// Notices when a frequency band rises out of its background.
struct Riser {
    low: Svf,
    high: Svf,
    /// Power over the last few milliseconds, and over some more to judge the background by.
    now: f32,
    steady: f32,
    /// Energy of the slice being heard.
    sum: f32,
    rising: bool,
    /// Lowest steady power in each of the last stretches of 200 ms, newest last. The least is the background.
    lows: [f32; 8],
    slices: usize,
}

impl Riser {
    /// 6 dB above the background is a rise.
    const RISE: f32 = 4.0;
    /// Nothing below about -78 dBFS counts as a background.
    const LEAST: f32 = 1e-7;

    fn new(from_hz: f32, to_hz: f32) -> Self {
        Self {
            low: Svf::new(Shape::HighPass, from_hz, 0.7, 0.0),
            high: Svf::new(Shape::LowPass, to_hz, 0.7, 0.0),
            now: 0.0,
            steady: 0.0,
            sum: 0.0,
            rising: false,
            lows: [f32::INFINITY; 8],
            slices: 0,
        }
    }

    fn reset(&mut self) {
        self.low.clear();
        self.high.clear();
        (self.now, self.steady, self.sum, self.rising) = (0.0, 0.0, 0.0, false);
        (self.lows, self.slices) = ([f32::INFINITY; 8], 0);
    }

    /// Hears a slice or a piece of one. Judges when the slice is `full`.
    fn rises(&mut self, piece: &[f32], full: bool) -> bool {
        self.sum += piece
            .iter()
            .map(|&x| self.high.step(self.low.step(x)).powi(2))
            .sum::<f32>();
        if !full {
            return self.rising;
        }
        let power = std::mem::take(&mut self.sum) / SLICE as f32 + 1e-20;
        if self.steady == 0.0 {
            (self.now, self.steady) = (power, power);
        }
        self.now += (power - self.now) * 0.4;
        self.steady += (power - self.steady) * 0.05;
        let background = self.lows.iter().fold(f32::INFINITY, |a, &b| a.min(b));
        self.slices += 1;
        if self.slices == 200 {
            self.slices = 0;
            self.lows.rotate_left(1);
            self.lows[7] = f32::INFINITY;
        }
        self.lows[7] = self.lows[7].min(self.steady);
        self.rising = self.now > Self::RISE * background.max(Self::LEAST);
        self.rising
    }
}

/// Brings speech to -20 dBFS, slowly, listening only while someone speaks.
pub struct AutoGain {
    listener: Listener,
    on: bool,
    /// Energy of the 10 ms being heard, and its samples so far.
    energy: f32,
    filled: usize,
    /// Power of speech at the input over about half a second.
    speech: f32,
    db: f32,
    now: f32,
    /// Holds sudden shouts below full scale without upsetting the slow gain.
    guard: f32,
}

impl AutoGain {
    const TARGET_DB: f32 = -20.0;
    const LOWEST_DB: f32 = -12.0;
    const HIGHEST_DB: f32 = 24.0;
    const PEAK: f32 = 0.9;

    pub fn new() -> Self {
        Self {
            listener: Listener::new(),
            on: true,
            energy: 0.0,
            filled: 0,
            speech: 0.0,
            db: 0.0,
            now: 1.0,
            guard: 1.0,
        }
    }

    /// At most the rest of 10 ms. Looks for peaks as far ahead as the block reaches, so long blocks bend less.
    fn part(&mut self, audio: &mut [f32]) {
        audio.iter_mut().for_each(|x| *x = sane(*x));
        let speech = self.listener.hear(audio) > SURE;
        self.energy += audio.iter().map(|x| x * x).sum::<f32>();
        self.filled += audio.len();
        if self.filled == HOP {
            self.filled = 0;
            let power = std::mem::take(&mut self.energy) / HOP as f32;
            if speech && self.on {
                self.learn(power);
            }
        }
        let peak = audio.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        let wanted = gain(self.db);
        let allowed = (Self::PEAK / (peak * wanted).max(1e-9)).min(1.0);
        self.guard += (1.0 - self.guard) * audio.len() as f32 / (0.2 * RATE);
        self.guard = self.guard.min(allowed);

        let target = wanted * self.guard;
        // Down within a millisecond, up over the block.
        let ramp = if target < self.now {
            SLICE
        } else {
            audio.len().max(SLICE)
        };
        let step = (target - self.now) / ramp as f32;
        for (i, x) in audio.iter_mut().enumerate() {
            if i < ramp {
                self.now += step;
            }
            *x = round_off(*x * self.now);
        }
        if audio.len() >= ramp {
            self.now = target;
        }
    }

    /// Takes in the power of 10 ms of speech and moves the gain.
    fn learn(&mut self, power: f32) {
        const SECONDS: f32 = HOP as f32 / RATE;
        let share = if self.speech == 0.0 {
            1.0
        } else {
            1.0 - (-SECONDS / 0.4).exp()
        };
        self.speech += (power - self.speech) * share;
        // Far from the target it hurries, near it hardly moves: 24 dB off is 40 dB/s, 3 dB off is 1.3 dB/s.
        // Down is slower, because the guard already holds what is too loud.
        let off = Self::TARGET_DB - 10.0 * (self.speech + 1e-12).log10() - self.db;
        let rate = (off * (off.abs() + 4.0) / 16.0).clamp(-20.0, 40.0);
        self.set(self.db + rate * SECONDS);
    }

    fn set(&mut self, db: f32) {
        if db.is_finite() {
            self.db = db.clamp(Self::LOWEST_DB, Self::HIGHEST_DB);
        }
    }
}

impl Default for AutoGain {
    fn default() -> Self {
        Self::new()
    }
}

impl Block for AutoGain {
    fn process(&mut self, audio: &mut [f32]) {
        let mut rest = audio;
        while !rest.is_empty() {
            let (part, later) = rest.split_at_mut(rest.len().min(HOP - self.filled));
            self.part(part);
            rest = later;
        }
    }
    fn reset(&mut self) {
        self.listener.reset();
        (self.energy, self.filled) = (0.0, 0);
        (self.speech, self.now, self.guard) = (0.0, gain(self.db), 1.0);
    }
}

/// Bends what is above 0.9 so that it stays below 1; for the first millisecond of a shout.
fn round_off(x: f32) -> f32 {
    let over = x.abs() - AutoGain::PEAK;
    if over <= 0.0 {
        x
    } else {
        (AutoGain::PEAK + 0.1 * (over / 0.1).tanh()).copysign(x)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::parts::Noise;
    use crate::fx::testing::{db, glide, noise, sine};

    fn scaled(audio: &[f32], by_db: f32) -> Vec<f32> {
        audio.iter().map(|x| x * gain(by_db)).collect()
    }

    /// Words of an s and a gliding vowel, each followed by a pause. Returns the sound and where the words start.
    fn words(count: usize) -> (Vec<f32>, Vec<usize>) {
        let mut n = Noise::new(5);
        let mut hiss = [
            Svf::new(Shape::HighPass, 4500.0, 0.7, 0.0),
            Svf::new(Shape::LowPass, 9000.0, 0.7, 0.0),
        ];
        let (mut audio, mut starts) = (vec![0.0; 24_000], Vec::new());
        for i in 0..count {
            starts.push(audio.len());
            // An s of 90 ms, 18 dB below the vowel.
            audio.extend((0..4320).map(|i| {
                let rise = (i as f32 / 960.0).min(1.0).min((4320 - i) as f32 / 480.0);
                0.045 * rise * crate::fx::filter::in_series(&mut hiss, n.step())
            }));
            let (from, to) = ([180.0, 130.0, 150.0][i % 3], [140.0, 170.0, 110.0][i % 3]);
            let vowel = glide(from, to, 19_200).0;
            audio.extend(
                vowel
                    .iter()
                    .enumerate()
                    .map(|(i, x)| x * (i.min(19_200 - i) as f32 / 720.0).min(1.0)),
            );
            audio.extend([0.0; 43_200]);
        }
        (audio, starts)
    }

    fn run(chain: &mut dyn Block, audio: &[f32], block: usize) -> Vec<f32> {
        chain.prepare(block);
        let mut out = audio.to_vec();
        out.chunks_mut(block).for_each(|b| chain.process(b));
        out
    }

    /// How many samples `out` is behind `audio`, from the peak of their correlation.
    fn delay(audio: &[f32], out: &[f32]) -> usize {
        let from = 24_000;
        let score = |late: usize| {
            crate::fx::parts::dot(
                &audio[from..from + 19_200],
                &out[from + late..from + late + 19_200],
            )
        };
        (0..4800)
            .max_by(|&a, &b| score(a).total_cmp(&score(b)))
            .unwrap()
    }

    #[test]
    fn delays_are_what_they_say() {
        let (audio, _) = words(2);
        for block in [480, 960, 7680, 128, 441, 333] {
            let mut denoiser = Denoiser::new();
            let out = run(&mut denoiser, &audio, block);
            assert_eq!(delay(&audio, &out), denoiser.latency(), "blocks of {block}");
        }
        let latency = |block| {
            let mut chain = Clean::new(true);
            chain.prepare(block);
            chain.latency()
        };
        assert_eq!([480, 7680, 240, 128].map(latency), [1440, 1440, 1680, 1888]);
        assert_eq!(Clean::new(false).latency(), 0);
    }

    #[test]
    fn denoiser_at_zero_is_a_pure_delay() {
        let audio = noise(48_000);
        let mut denoiser = Denoiser::new();
        denoiser.set_strength(0.0);
        denoiser.reset();
        let out = run(&mut denoiser, &audio, 480);
        assert!(out[1440..] == audio[..48_000 - 1440]);
    }

    #[test]
    fn denoiser_removes_noise_and_keeps_the_voice() {
        let (voice, starts) = words(4);
        let hiss = scaled(&noise(voice.len()), -20.0);
        let noisy: Vec<f32> = voice.iter().zip(&hiss).map(|(a, b)| a + b).collect();
        for (strength, least, most) in [(0.5, 17.0, 22.0), (1.0, 34.0, 60.0)] {
            let mut denoiser = Denoiser::new();
            denoiser.set_strength(strength);
            let out = run(&mut denoiser, &noisy, 480);
            let pause = starts[2] - 24_000..starts[2] - 4800;
            let cut = db(&hiss[pause.clone()]) - db(&out[pause]);
            assert!(
                (least..most).contains(&cut),
                "strength {strength}: noise {cut} dB down"
            );
            let vowel = starts[2] + 7200..starts[2] + 19_200;
            let change = db(&out[vowel.start + 1440..vowel.end + 1440]) - db(&voice[vowel]);
            assert!(
                change.abs() < 1.5,
                "strength {strength}: voice changed by {change} dB"
            );
        }
    }

    #[test]
    fn changing_the_strength_makes_no_click() {
        let audio = scaled(&sine(200.0, 192_000), -12.0);
        let mut denoiser = Denoiser::new();
        let mut out = audio.clone();
        for (i, block) in out.chunks_mut(480).enumerate() {
            denoiser.set_strength(if i % 40 < 20 { 1.0 } else { 0.0 });
            denoiser.process(block);
        }
        let mut high = [Svf::new(Shape::HighPass, 4000.0, 0.7, 0.0); 3];
        let clicks: Vec<f32> = out
            .iter()
            .map(|&x| crate::fx::filter::in_series(&mut high, x))
            .collect();
        let worst = clicks[9600..].iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!(worst < 2e-3, "{worst}");
    }

    #[test]
    fn gate_never_clips_a_first_consonant() {
        let (voice, starts) = words(8);
        for noise_db in [-60.0, -45.0] {
            let hiss = scaled(&noise(voice.len()), noise_db + 20.0);
            let audio: Vec<f32> = voice.iter().zip(&hiss).map(|(a, b)| a + b).collect();
            for block in [128, 480, 4800] {
                let out = run(&mut Gate::new(), &audio, block);
                for &start in &starts {
                    let first = start + 240..start + 1440;
                    let lost = db(&audio[first.clone()]) - db(&out[first]);
                    // Short blocks cannot look as far ahead.
                    assert!(
                        lost < if block < 480 { 1.2 } else { 1.0 },
                        "noise {noise_db}, blocks of {block}: {lost} dB lost at {start}"
                    );
                    let word = start + 1440..start + 23_000;
                    assert!(out[word.clone()] == audio[word], "open means untouched");
                    let pause = start + 57_000..start + 66_000;
                    let quiet = db(&audio[pause.clone()]) - db(&out[pause]);
                    assert!(
                        quiet > 30.0,
                        "noise {noise_db}: a pause is only {quiet} dB quieter"
                    );
                }
            }
        }
    }

    #[test]
    fn gate_lets_go_of_a_noise_that_starts() {
        // A fan is switched on: open at first, for it might be a voice, then closed.
        let audio = [vec![0.0; 24_000], scaled(&noise(96_000), -10.0)].concat();
        let mut gate = Gate::new();
        let open: Vec<bool> = audio
            .to_vec()
            .chunks_mut(480)
            .map(|b| {
                gate.process(b);
                gate.is_open()
            })
            .collect();
        assert!(!open[40] && open[52] && open[110..].iter().all(|&o| !o));
    }

    #[test]
    fn auto_gain_brings_every_microphone_to_one_level() {
        let (voice, starts) = words(10);
        for level in [-24.0, -12.0, 0.0, 10.0] {
            let audio = scaled(&voice, level);
            let mut auto = AutoGain::new();
            let out = run(&mut auto, &audio, 480);
            // Vowels are at -20 dBFS; so should they be after a few words, whatever they came in as.
            let last = starts[9] + 7200..starts[9] + 20_000;
            assert!(
                (db(&out[last.clone()]) + 20.0).abs() < 2.5,
                "{level}: {}",
                db(&out[last])
            );
            // It does not listen to the pauses.
            let before = auto.db;
            auto.process(&mut scaled(&noise(96_000), -25.0));
            assert!((auto.db - before).abs() < 0.1);
            assert!(out.iter().all(|x| x.abs() < 1.0));
        }
    }

    #[test]
    fn a_shout_is_held_without_losing_the_gain() {
        let (voice, starts) = words(8);
        let mut audio = scaled(&voice, -20.0);
        let mut auto = AutoGain::new();
        run(&mut auto, &audio, 480);
        let found = auto.db;
        audio[starts[1]..starts[1] + 9600]
            .iter_mut()
            .for_each(|x| *x *= 30.0);
        let out = run(&mut auto, &audio[..starts[2]], 480);
        assert!(out.iter().all(|x| x.abs() < 1.0));
        assert!(found - auto.db < 6.0, "{found} to {}", auto.db);
    }

    #[test]
    fn the_chain_cleans_a_quiet_microphone() {
        let (voice, starts) = words(6);
        let hiss = noise(voice.len());
        let audio: Vec<f32> = voice
            .iter()
            .zip(&hiss)
            .map(|(v, n)| 0.1 * (v + 0.05 * n) + 0.05)
            .collect();
        for denoise in [false, true] {
            let mut chain = Clean::new(denoise);
            chain.set_strength(1.0);
            chain.prepare(480);
            let mut out = audio.clone();
            let speaking: Vec<bool> = out
                .chunks_mut(480)
                .map(|b| {
                    chain.process(b);
                    chain.speaking()
                })
                .collect();
            let late = chain.latency();
            let vowel = starts[5] + 7200 + late..starts[5] + 20_000 + late;
            assert!(
                (db(&out[vowel.clone()]) + 20.0).abs() < 3.0,
                "{denoise}: {}",
                db(&out[vowel.clone()])
            );
            assert!(
                speaking[vowel.start / 480..vowel.end / 480]
                    .iter()
                    .all(|&s| s)
            );
            let pause = starts[5] - 12_000..starts[5] - 2400;
            assert!(
                db(&out[pause.clone()]) < -65.0,
                "{denoise}: {}",
                db(&out[pause.clone()])
            );
            assert!(
                speaking[pause.start / 480..pause.end / 480]
                    .iter()
                    .all(|&s| !s)
            );
            chain.reset();
            assert!(!chain.speaking() && chain.gain_db() > 10.0);
        }
    }
}

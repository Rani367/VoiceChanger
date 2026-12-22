//! Characters: presets built from the blocks in `fx`, for use after a human voice that suits them.
//!
//! What keeps them from sounding cheap, and what every preset here follows:
//! the realism comes from the voice underneath, so each names the voice it wants; pitch and formants never move
//! together by themselves; something always keeps 1-4 kHz clear, because that is where words live; nothing
//! nonlinear runs without oversampling; movement is random, not a sine; added noise stops when speech stops.

use crate::filter::Ear;
use crate::fx::drive::{Drive, Growl, Squash};
use crate::fx::filter::{Band, Murk, Shape, Tone};
use crate::fx::modulation::{Chorus, Comb, Wobble};
use crate::fx::parts::{Delay, Noise, Smooth, gain, sane};
use crate::fx::psola::Shift;
use crate::fx::reverb::{Echoes, Reverb};
use crate::fx::ring::{Ring, Slide};
use crate::fx::texture::{Bubbles, Codec, Static};
use crate::fx::vocoder::Vocoder;
use crate::fx::whisper::Whisper;
use crate::fx::{Effect, Fx};
use crate::{Block, RATE};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    /// Stable identity, saved in settings.
    pub id: String,
    pub name: String,
    /// Two or three words.
    pub tagline: String,
    /// One sentence.
    pub about: String,
    pub base: Base,
    /// Where the amount control starts, 0..1.
    pub amount: f32,
    /// Side by side, then added up.
    pub layers: Vec<Layer>,
    /// One after another, on the sum.
    pub after: Vec<Fx>,
    /// Loudness that the effects add, measured on speech at `amount`. Only a starting point: `Character`
    /// measures and corrects while it runs.
    pub adds_db: f32,
}

/// The human voice a character should be put on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Base {
    /// Range of its median pitch, in Hz.
    pub low_hz: f32,
    pub high_hz: f32,
    /// "a deep, calm voice"
    pub about: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    /// Level at amount 0 and at amount 1, linear. The levels at 0 add up to 1, all of it untouched voice.
    pub level: (f32, f32),
    pub late_ms: f32,
    pub chain: Vec<Fx>,
}

impl Preset {
    /// Delay in samples, the same at every amount.
    pub fn latency(&self) -> usize {
        Character::new(self).latency()
    }
}

/// Samples handled at once.
const STEP: usize = 32;
/// While the amount moves, every effect is retuned this often. Coarser steps can be heard as a buzz.
const FINE_STEP: usize = 8;
const AMOUNT_MS: f32 = 30.0;

struct LiveLayer {
    from: f32,
    to: f32,
    level: Smooth,
    delay: Delay,
    late: usize,
    chain: Vec<Box<dyn Effect>>,
}

/// A preset at work.
pub struct Character {
    layers: Vec<LiveLayer>,
    after: Vec<Box<dyn Effect>>,
    latency: usize,
    /// The voice underneath, just late. Takes over at the very end, so that 0 is exactly that voice; half-way
    /// the two would cancel in part.
    dry: Delay,
    wet: Smooth,
    amount: f32,
    target: f32,
    /// From the preset: the amount it was measured at, and what it then adds.
    usual: f32,
    adds_db: f32,
    level: Level,
    /// Far below hearing. Keeps the memory of the filters out of the range where processors get slow.
    dither: Noise,
    position: usize,
}

impl Character {
    pub fn new(preset: &Preset) -> Self {
        let build = |chain: &[Fx]| chain.iter().map(Fx::build).collect::<Vec<_>>();
        let latency = |chain: &[Box<dyn Effect>]| chain.iter().map(|e| e.latency()).sum::<usize>();
        let chains: Vec<_> = preset.layers.iter().map(|l| build(&l.chain)).collect();
        let slowest = chains.iter().map(|c| latency(c)).max().unwrap_or(0);
        let layers = preset.layers.iter().zip(chains).map(|(l, chain)| {
            let late = slowest - latency(&chain) + (l.late_ms * RATE / 1000.0) as usize;
            LiveLayer {
                from: l.level.0,
                to: l.level.1,
                level: Smooth::new(0.0, 5.0),
                delay: Delay::new(late),
                late,
                chain,
            }
        });
        let after = build(&preset.after);
        let mut c = Self {
            layers: layers.collect(),
            dry: Delay::new(slowest + latency(&after) + STEP),
            wet: Smooth::new(1.0, 10.0),
            latency: slowest + latency(&after),
            after,
            amount: 0.0,
            target: preset.amount,
            usual: preset.amount.max(0.1),
            adds_db: preset.adds_db,
            level: Level::new(),
            dither: Noise::new(101),
            position: 0,
        };
        c.reset();
        c
    }

    /// 0 is the voice underneath, 1 the most of the character. Glides there in 30 ms.
    pub fn set_amount(&mut self, amount: f32) {
        self.target = sane(amount).clamp(0.0, 1.0);
    }

    /// What `Preset::adds_db` should say, going by the speech heard so far.
    pub fn adds_db(&self) -> f32 {
        10.0 * (self.level.wet / self.level.dry).log10()
    }

    fn apply_amount(&mut self) {
        for l in &mut self.layers {
            l.level.set(l.from + (l.to - l.from) * self.amount);
            l.chain.iter_mut().for_each(|e| e.set_amount(self.amount));
        }
        self.after
            .iter_mut()
            .for_each(|e| e.set_amount(self.amount));
        self.wet.set((50.0 * self.amount).min(1.0));
        self.level
            .expect(gain(self.adds_db * self.amount / self.usual));
    }

    fn run(&mut self, audio: &mut [f32]) {
        let n = audio.len();
        for x in audio.iter_mut() {
            let x_in = sane(*x);
            self.dry.push(x_in);
            *x = x_in + 1e-15 * self.dither.step();
        }
        self.level.before(audio);
        let mut sum = [0.0; STEP];
        for l in &mut self.layers {
            let mut part = [0.0; STEP];
            let part = &mut part[..n];
            part.copy_from_slice(audio);
            l.chain.iter_mut().for_each(|e| e.process(part));
            for (sum, x) in sum.iter_mut().zip(part) {
                l.delay.push(*x);
                *sum += l.delay.back(l.late) * l.level.step();
            }
        }
        audio.copy_from_slice(&sum[..n]);
        self.after.iter_mut().for_each(|e| e.process(audio));
        self.level.after(audio);
        for (i, x) in audio.iter_mut().enumerate() {
            let dry = self.dry.back(self.latency + n - 1 - i);
            *x = dry + (*x - dry) * self.wet.step();
        }
        if audio.iter().any(|x| !x.is_finite()) {
            audio.fill(0.0);
            self.reset();
        }
    }
}

impl Block for Character {
    fn process(&mut self, audio: &mut [f32]) {
        let mut rest = audio;
        while !rest.is_empty() {
            // Steps stay on a grid of their own, so the block size of the caller changes nothing.
            let step = if self.amount == self.target {
                STEP
            } else {
                FINE_STEP
            };
            if self.amount != self.target && self.position.is_multiple_of(FINE_STEP) {
                let most = FINE_STEP as f32 * 1000.0 / (AMOUNT_MS * RATE);
                self.amount += (self.target - self.amount).clamp(-most, most);
                self.apply_amount();
            }
            let (now, later) = rest.split_at_mut(rest.len().min(step - self.position % step));
            self.position = (self.position + now.len()) % STEP;
            self.run(now);
            rest = later;
        }
    }

    fn latency(&self) -> usize {
        self.latency
    }

    fn reset(&mut self) {
        self.amount = self.target;
        self.apply_amount();
        for l in &mut self.layers {
            l.level.jump();
            l.delay.clear();
            l.chain.iter_mut().for_each(|e| e.reset());
        }
        self.after.iter_mut().for_each(|e| e.reset());
        self.level.reset();
        self.dry.clear();
        self.wet.jump();
        self.position = 0;
    }
}

/// Gives the effects speech at the level they were tuned for, and gives back the loudness that came in.
/// Both are slow averages over speech (K-weighted, as loudness is measured), so nothing pumps.
struct Level {
    ears: [Ear; 2],
    /// Power of the current tenth of a second: as it came, and as the effects left it.
    sum: [f64; 2],
    count: usize,
    /// Averages over speech: the voice as it came, the voice going into the effects, and coming out.
    raw: f32,
    dry: f32,
    wet: f32,
    heard: f32,
    /// Tenths of a second in a row that were too quiet to count.
    quiet: u32,
    adds: f32,
    push: Smooth,
    pull: Smooth,
}

/// -20 LUFS, the level the presets are tuned at.
const TUNED_AT: f32 = 0.011_7;
const TENTH: usize = 4800;

impl Level {
    fn new() -> Self {
        Self {
            ears: [Ear::new(); 2],
            sum: [0.0; 2],
            count: 0,
            raw: 0.0,
            dry: TUNED_AT,
            wet: TUNED_AT,
            heard: 0.0,
            quiet: 0,
            adds: 1.0,
            push: Smooth::new(1.0, 30.0),
            pull: Smooth::new(1.0, 30.0),
        }
    }

    fn before(&mut self, audio: &mut [f32]) {
        self.sum[0] += self.ears[0].energy(audio);
        audio.iter_mut().for_each(|x| *x *= self.push.step());
    }

    fn after(&mut self, audio: &mut [f32]) {
        self.sum[1] += self.ears[1].energy(audio);
        audio.iter_mut().for_each(|x| *x *= self.pull.step());
        self.count += audio.len();
        if self.count >= TENTH {
            self.learn();
        }
    }

    fn learn(&mut self) {
        let [raw, wet] = self.sum.map(|s| (s / self.count as f64) as f32);
        self.sum = [0.0; 2];
        self.count = 0;
        // Only speech counts: above -50 LUFS and at most 10 dB below the average, much as in the loudness standard.
        if raw < 1.2e-5 {
            return;
        }
        if self.heard > 0.0 && raw < 0.1 * self.raw {
            // A pause, or a voice that became much quieter: after a shout all speech looks like a pause. No pause
            // sounds for this long, so what is heard now is the voice, and learning starts again.
            self.quiet += 1;
            if self.quiet < 15 {
                return;
            }
            self.heard = 0.0;
            self.dry = raw * self.push.now().powi(2);
            self.wet = self.dry * self.adds * self.adds;
        }
        self.quiet = 0;
        // The first words count fully. The level of the voice is learned over eight seconds, what the effects add over
        // one, because a compressor adds something else as soon as the level going in moves.
        self.heard = (self.heard + 1.0).min(80.0);
        self.raw += (raw - self.raw) / self.heard;
        let push = self.push.now();
        let share = 1.0 / (self.heard.min(8.0) + 2.0);
        self.dry += (raw * push * push - self.dry) * share;
        self.wet += (wet - self.wet) * share;

        // At most 1 dB per second of speech: a sentence often starts quietly, and that is not the level to tune to.
        let wanted = (TUNED_AT / self.raw).sqrt().clamp(0.1, 10.0);
        self.push.set(push * (wanted / push).clamp(0.988, 1.012));
        self.aim();
    }

    /// The amount has moved: do not wait for speech to tell what that does to the loudness.
    fn expect(&mut self, adds: f32) {
        self.wet *= (adds / self.adds).powi(2);
        self.adds = adds;
        self.aim();
    }

    fn aim(&mut self) {
        // Never far from what the preset says, whatever the microphone hears.
        let measured = (self.wet / self.dry).sqrt() / self.adds;
        self.pull
            .set(1.0 / (measured.clamp(0.4, 2.5) * self.adds * self.push.target()));
    }

    fn reset(&mut self) {
        self.ears.iter_mut().for_each(Ear::clear);
        self.sum = [0.0; 2];
        self.count = 0;
        (self.raw, self.heard, self.quiet) = (0.0, 0.0, 0);
        self.dry = TUNED_AT;
        self.wet = TUNED_AT * self.adds * self.adds;
        self.push.set(1.0);
        self.push.jump();
        self.aim();
        self.pull.jump();
    }
}

fn whole(chain: Vec<Fx>) -> Layer {
    Layer {
        level: (1.0, 1.0),
        late_ms: 0.0,
        chain,
    }
}

fn extra(db: f32, late_ms: f32, chain: Vec<Fx>) -> Layer {
    Layer {
        level: (0.0, gain(db)),
        late_ms,
        chain,
    }
}

fn band(low_hz: f32, high_hz: f32, sections: usize) -> Fx {
    Fx::Band(Band {
        low_hz,
        high_hz,
        sections,
    })
}

fn tone(shape: Shape, hz: f32, q: f32, db: f32) -> Fx {
    Fx::Tone(Tone { shape, hz, q, db })
}

fn squash(threshold_db: f32, ratio: f32, attack_ms: f32, release_ms: f32) -> Fx {
    Fx::Squash(Squash {
        threshold_db,
        ratio,
        attack_ms,
        release_ms,
    })
}

fn drive(db: f32, bias: f32) -> Fx {
    Fx::Drive(Drive { db, bias })
}

/// A plain room; the presets change what they need.
const ROOM: Reverb = Reverb {
    mix: 0.1,
    decay_s: 0.4,
    decay_4k_s: 0.3,
    size: 0.4,
    before_ms: 5.0,
    low_cut_hz: 150.0,
    duck_db: 0.0,
    shimmer: 0.0,
};

struct Words(&'static str, &'static str, &'static str, &'static str);

fn preset(
    words: Words,
    base: (f32, f32, &str),
    amount: f32,
    adds_db: f32,
    layers: Vec<Layer>,
    after: Vec<Fx>,
) -> Preset {
    Preset {
        id: words.0.into(),
        name: words.1.into(),
        tagline: words.2.into(),
        about: words.3.into(),
        base: Base {
            low_hz: base.0,
            high_hz: base.1,
            about: base.2.into(),
        },
        amount,
        layers,
        after,
        adds_db,
    }
}

/// The built-in characters, in the order to show them.
#[rustfmt::skip] // A table reads better than a tower.
pub fn presets() -> Vec<Preset> {
    vec![
        preset(
            Words("robot", "Robot", "One note, no pulse", "A machine tone shaped by your mouth, so every word comes out on the same cold note."),
            (90.0, 160.0, "an even, clear voice"), 1.0, -0.4,
            vec![
                whole(vec![Fx::Vocoder(Vocoder { notes_hz: vec![110.0, 165.0], breath: 0.08, mix: 1.0 })]),
                // The same note from the real throat. This is what makes the words clear.
                extra(-2.0, 0.0, vec![Fx::Shift(Shift { centre_hz: Some(110.0), melody: 0.0, ..Shift::new(0.0, 0.0, 75.0) })]),
            ],
            vec![
                Fx::Chorus(Chorus { mix: 0.12, depth_ms: 1.0, rate_hz: 0.6 }),
                Fx::Reverb(Reverb { mix: 0.08, ..ROOM }),
            ],
        ),
        preset(
            Words("android", "Android", "Almost human", "Speaks like a person until you notice that every syllable lands exactly on a note."),
            (150.0, 240.0, "a calm, bright voice"), 0.8, -2.7,
            vec![whole(vec![
                Fx::Shift(Shift { melody: 0.5, snap: 1.0, ..Shift::new(0.0, 0.8, 100.0) }),
                Fx::Slide(Slide { hz: 4.0, mix: 0.35 }),
            ])],
            vec![
                Fx::Comb(Comb { ms: 2.7, feedback: 0.45, drift: 0.04, rate_hz: 0.2, mix: 0.3 }),
                Fx::Reverb(Reverb { mix: 0.08, ..ROOM }),
            ],
        ),
        preset(
            Words("radio", "Field radio", "Over and out", "A two-way radio in the field: narrow, pushed hard, with a click of static when you start and stop."),
            (90.0, 200.0, "any clear voice"), 0.8, -6.9,
            vec![whole(vec![
                band(400.0, 3000.0, 2),
                squash(-29.0, 4.0, 2.0, 80.0),
                Fx::Static(Static { hiss_db: -50.0, click_db: -30.0, crackle: 0.0, crackle_db: -120.0 }),
                drive(10.0, 0.15),
                tone(Shape::Bell, 1800.0, 1.2, 5.0),
                band(300.0, 3400.0, 1),
            ])],
            vec![],
        ),
        preset(
            Words("telephone", "Telephone", "Long distance", "An old land line, sampled and squeezed exactly as the phone network did it."),
            (90.0, 260.0, "any voice"), 1.0, -7.2,
            vec![whole(vec![
                Fx::Static(Static { hiss_db: -58.0, click_db: -120.0, crackle: 0.0, crackle_db: -120.0 }),
                band(300.0, 3400.0, 3),
                squash(-26.0, 3.0, 5.0, 120.0),
                Fx::Codec(Codec { divide: 6, bits: 8 }),
            ])],
            vec![],
        ),
        preset(
            Words("demon", "Demon", "Two voices, one throat", "A huge growling voice with a second one an octave below it, half a step behind."),
            (75.0, 120.0, "a deep, slow voice"), 0.8, 0.7,
            vec![
                whole(vec![Fx::Shift(Shift::new(-3.5, -2.6, 75.0)), Fx::Growl(Growl { depth: 0.75, divide: 3.0 })]),
                extra(-8.0, 14.0, vec![Fx::Shift(Shift::new(-12.0, -3.9, 75.0)), band(40.0, 2500.0, 1), drive(8.0, 0.1)]),
                extra(-12.0, 19.0, vec![Fx::Shift(Shift::new(-3.35, -2.0, 75.0))]),
            ],
            vec![
                tone(Shape::HighShelf, 2000.0, 0.7, 4.0),
                Fx::Reverb(Reverb { mix: 0.16, decay_s: 1.4, decay_4k_s: 0.5, size: 1.0, before_ms: 20.0, low_cut_hz: 400.0, duck_db: 8.0, ..ROOM }),
            ],
        ),
        preset(
            Words("giant", "Giant", "Ten metres tall", "A chest the size of a house. You feel the lowest notes before you hear the word."),
            (75.0, 120.0, "a deep, warm voice"), 0.8, 0.6,
            vec![
                whole(vec![Fx::Shift(Shift::new(-4.0, -4.5, 75.0)), tone(Shape::LowShelf, 110.0, 0.7, 4.0)]),
                extra(-10.0, 0.0, vec![Fx::Shift(Shift::new(-12.0, -4.5, 75.0)), band(45.0, 140.0, 1), drive(8.0, 0.2)]),
            ],
            vec![
                tone(Shape::HighShelf, 2000.0, 0.7, 4.0),
                // The hall is heard after the words, not under them.
                Fx::Reverb(Reverb { mix: 0.14, decay_s: 1.8, decay_4k_s: 0.7, size: 1.3, before_ms: 30.0, low_cut_hz: 400.0, duck_db: 9.0, ..ROOM }),
            ],
        ),
        preset(
            Words("helium", "Helium", "Party balloon", "What the gas really does: the voice stays on its note while the throat seems to shrink."),
            (90.0, 220.0, "any lively voice"), 0.8, -0.6,
            vec![whole(vec![Fx::Shift(Shift::new(0.8, 6.5, 75.0))])],
            vec![],
        ),
        preset(
            Words("alien", "Alien", "Not from here", "Three throats that do not agree, with overtones no human voice can make."),
            (100.0, 200.0, "a light, precise voice"), 0.8, -0.9,
            vec![
                whole(vec![Fx::Slide(Slide { hz: 35.0, mix: 0.4 })]),
                extra(-6.0, 0.0, vec![Fx::Shift(Shift::new(3.0, 3.9, 75.0))]),
                extra(-10.0, 9.0, vec![Fx::Shift(Shift::new(-5.0, -1.8, 75.0)), Fx::Ring(Ring { hz: 47.0, mix: 0.5 })]),
            ],
            vec![
                Fx::Comb(Comb { ms: 4.0, feedback: 0.35, drift: 0.3, rate_hz: 0.3, mix: 0.4 }),
                Fx::Reverb(Reverb { mix: 0.14, decay_s: 0.9, decay_4k_s: 0.8, size: 0.6, duck_db: 4.0, ..ROOM }),
            ],
        ),
        preset(
            Words("ghost", "Ghost", "Behind the wall", "A whisper with a trace of voice left in it, and a long cold room that keeps humming after you stop."),
            (150.0, 260.0, "a soft, breathy voice"), 0.8, -2.0,
            vec![
                Layer { level: (1.0, 0.35), late_ms: 0.0, chain: vec![band(250.0, 16_000.0, 1), Fx::Wobble(Wobble { cents: 8.0, rate_hz: 0.6 })] },
                extra(0.0, 0.0, vec![Fx::Whisper(Whisper { mix: 1.0 }), band(300.0, 12_000.0, 1), tone(Shape::HighShelf, 2500.0, 0.7, 5.0)]),
            ],
            vec![Fx::Reverb(Reverb {
                mix: 0.5, decay_s: 5.0, decay_4k_s: 2.2, size: 1.6, before_ms: 90.0, low_cut_hz: 500.0, duck_db: 9.0, shimmer: 0.2,
            })],
        ),
        preset(
            Words("underwater", "Underwater", "Two fathoms down", "Heard through moving water, with a few bubbles whenever you begin a word."),
            (90.0, 260.0, "any voice"), 0.9, 0.3,
            vec![
                whole(vec![
                    Fx::Murk(Murk { low_hz: 500.0, high_hz: 950.0, q: 1.2, rate_hz: 0.8 }),
                    Fx::Wobble(Wobble { cents: 15.0, rate_hz: 1.2 }),
                ]),
                extra(-14.0, 0.0, vec![band(1000.0, 3200.0, 1)]),
            ],
            vec![
                tone(Shape::Bell, 180.0, 0.8, 3.0),
                Fx::Bubbles(Bubbles { db: -26.0 }),
                Fx::Reverb(Reverb { mix: 0.15, decay_s: 1.0, decay_4k_s: 0.3, size: 0.8, ..ROOM }),
            ],
        ),
        preset(
            Words("cave", "Cave", "Deep underground", "Wet rock all around: a few close walls, one far one, and a tail that takes its time."),
            (80.0, 260.0, "any voice"), 0.8, 0.3,
            vec![whole(vec![])],
            vec![
                Fx::Echoes(Echoes {
                    taps: vec![(23.0, -15.0), (37.0, -16.0), (52.0, -18.0), (71.0, -19.0), (89.0, -21.0), (320.0, -22.0)],
                    low_pass_hz: 2000.0,
                }),
                Fx::Reverb(Reverb { mix: 0.5, decay_s: 3.5, decay_4k_s: 1.2, size: 1.4, before_ms: 45.0, low_cut_hz: 400.0, duck_db: 9.0, ..ROOM }),
            ],
        ),
        preset(
            Words("stadium", "Stadium", "Forty thousand seats", "The announcer's microphone, the big speakers, and the far stand answering."),
            (90.0, 200.0, "a confident voice"), 0.8, -6.0,
            vec![whole(vec![squash(-28.0, 4.0, 5.0, 120.0), band(140.0, 7500.0, 1), tone(Shape::Bell, 2500.0, 0.8, 3.0), drive(4.0, 0.0)])],
            vec![
                Fx::Echoes(Echoes { taps: vec![(131.0, -13.0), (277.0, -16.0), (433.0, -20.0)], low_pass_hz: 2600.0 }),
                Fx::Reverb(Reverb { mix: 0.3, decay_s: 2.6, decay_4k_s: 1.0, size: 2.0, before_ms: 70.0, low_cut_hz: 300.0, duck_db: 7.0, ..ROOM }),
            ],
        ),
        preset(
            Words("megaphone", "Megaphone", "Step back, please", "A horn speaker pushed past its limit, aimed at the whole street."),
            (90.0, 220.0, "a firm voice"), 0.8, -6.3,
            vec![whole(vec![
                band(500.0, 4500.0, 2),
                squash(-30.0, 5.0, 3.0, 80.0),
                drive(16.0, 0.25),
                tone(Shape::Bell, 2200.0, 1.4, 6.0),
                band(450.0, 5500.0, 1),
            ])],
            vec![Fx::Echoes(Echoes { taps: vec![(68.0, -20.0), (149.0, -24.0)], low_pass_hz: 2500.0 })],
        ),
        preset(
            Words("trailer", "Trailer voice", "In a world", "The deep, close, larger-than-life voice that sells films. For streams, intros and dramatic groceries."),
            (80.0, 130.0, "a deep, close voice"), 0.8, -5.8,
            vec![
                whole(vec![Fx::Shift(Shift::new(-2.5, -1.2, 75.0))]),
                extra(-14.0, 0.0, vec![Fx::Shift(Shift::new(-12.0, -1.5, 75.0)), band(40.0, 220.0, 1)]),
            ],
            vec![
                tone(Shape::LowShelf, 130.0, 0.7, 4.0),
                squash(-28.0, 4.0, 8.0, 120.0),
                drive(5.0, 0.12),
                tone(Shape::HighShelf, 5500.0, 0.7, 4.0),
                Fx::Reverb(Reverb { mix: 0.12, decay_s: 1.6, decay_4k_s: 0.9, size: 1.2, before_ms: 35.0, low_cut_hz: 400.0, duck_db: 8.0, ..ROOM }),
            ],
        ),
        preset(
            Words("goblin", "Goblin", "Small, rude, quick", "A little creature with a scratchy throat and far too much enthusiasm."),
            (100.0, 180.0, "a quick, expressive voice"), 0.8, 0.1,
            vec![whole(vec![
                Fx::Shift(Shift { melody: 1.3, ..Shift::new(4.5, 4.5, 75.0) }),
                Fx::Growl(Growl { depth: 0.8, divide: 2.0 }),
                drive(6.0, 0.1),
            ])],
            vec![tone(Shape::Bell, 1500.0, 1.0, 3.0), Fx::Reverb(Reverb { mix: 0.06, ..ROOM })],
        ),
        preset(
            Words("gramophone", "Gramophone", "Shellac, 1928", "A worn record on a wind-up player: horn, dust, and a motor that never quite holds its speed."),
            (90.0, 260.0, "an old-fashioned, clear voice"), 0.8, -5.2,
            vec![whole(vec![
                squash(-28.0, 3.0, 5.0, 150.0),
                band(260.0, 4200.0, 2),
                drive(8.0, 0.25),
                tone(Shape::Bell, 1100.0, 1.0, 4.0),
                Fx::Static(Static { hiss_db: -46.0, click_db: -120.0, crackle: 14.0, crackle_db: -16.0 }),
                Fx::Wobble(Wobble { cents: 12.0, rate_hz: 1.3 }),
                band(200.0, 5200.0, 1),
            ])],
            vec![Fx::Reverb(Reverb { mix: 0.08, decay_s: 0.5, ..ROOM })],
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::testing::{db, speech};
    use std::collections::HashSet;

    fn run(preset: &Preset, amount: f32, audio: &[f32]) -> Vec<f32> {
        let mut c = Character::new(preset);
        c.set_amount(amount);
        c.reset();
        let mut out = audio.to_vec();
        c.process(&mut out);
        out
    }

    fn lufs(audio: &[f32]) -> f64 {
        let mut meter = ebur128::EbuR128::new(1, 48_000, ebur128::Mode::I).unwrap();
        meter.add_frames_f32(audio).unwrap();
        meter.loudness_global().unwrap()
    }

    #[test]
    fn every_preset_is_complete() {
        let all = presets();
        assert_eq!(all.len(), 16);
        assert_eq!(all.iter().map(|p| &p.id).collect::<HashSet<_>>().len(), 16);
        for p in &all {
            assert!(
                !p.name.is_empty() && p.tagline.split_whitespace().count() <= 4,
                "{}",
                p.id
            );
            assert!(p.about.ends_with('.') && p.about.len() < 120, "{}", p.id);
            assert!(
                p.base.low_hz < p.base.high_hz && !p.base.about.is_empty(),
                "{}",
                p.id
            );
            assert!((0.5..=1.0).contains(&p.amount), "{}", p.id);
            // At 0 all of it is the untouched voice.
            assert_eq!(
                p.layers.iter().map(|l| l.level.0).sum::<f32>(),
                1.0,
                "{}",
                p.id
            );
            assert!(p.latency() <= 720, "{}: {} samples", p.id, p.latency());
        }
        let text = serde_json::to_string(&all).unwrap();
        assert_eq!(serde_json::from_str::<Vec<Preset>>(&text).unwrap(), all);
    }

    #[test]
    fn at_zero_only_time_passes() {
        let audio = speech(96_000);
        for p in presets() {
            let out = run(&p, 0.0, &audio);
            let late = p.latency();
            let error: Vec<f32> = (24_000..96_000).map(|i| out[i] - audio[i - late]).collect();
            let off = db(&error) - db(&audio);
            assert!(
                off < -100.0,
                "{}: {off} dB away from the input {late} samples ago",
                p.id
            );
        }
    }

    #[test]
    fn at_full_amount_the_words_keep_their_place() {
        // Loudness curves of input and output, compared at every shift from -30 to 30 ms.
        let curve =
            |a: &[f32]| -> Vec<f32> { a.chunks(48).map(db).map(|v| v.max(-60.0)).collect() };
        let audio = speech(192_000);
        let dry = curve(&audio);
        for p in presets() {
            let wet = curve(&run(&p, p.amount, &audio));
            let late = p.latency() as i32 / 48;
            let alike = |shift: i32| -> f32 {
                let pairs: Vec<(f32, f32)> = (500..3500)
                    .map(|i| (dry[i], wet[(i as i32 + late + shift) as usize]))
                    .collect();
                let n = pairs.len() as f32;
                let (a, b) = pairs
                    .iter()
                    .fold((0.0, 0.0), |(a, b), p| (a + p.0 / n, b + p.1 / n));
                pairs.iter().map(|p| (p.0 - a) * (p.1 - b)).sum()
            };
            let best = (-30..=30)
                .max_by(|&a, &b| alike(a).total_cmp(&alike(b)))
                .unwrap();
            assert!((-6..=12).contains(&best), "{}: {best} ms off", p.id);
        }
    }

    #[test]
    fn as_loud_as_before() {
        // Quiet and loud speakers alike, once five seconds of speech have been heard.
        for level in [0.4, 2.0] {
            let audio: Vec<f32> = speech(600_000).iter().map(|x| x * level).collect();
            let before = lufs(&audio[240_000..]);
            std::thread::scope(|threads| {
                for p in presets() {
                    let audio = &audio;
                    threads.spawn(move || {
                        let off = lufs(&run(&p, p.amount, audio)[240_000..]) - before;
                        assert!(off.abs() <= 0.5, "{} at {level}: {off:.2} LU", p.id);
                    });
                }
            });
        }
    }

    #[test]
    fn moving_the_amount_makes_no_click() {
        // A click is a corner in the wave much sharper than any in the steady sound on either side.
        let audio = crate::fx::testing::vowel(130.0, [600.0, 1100.0, 2500.0], 144_000);
        let sharpest = |a: &[f32]| {
            let corners = a[48_000..]
                .windows(4)
                .map(|w| (w[0] - 3.0 * w[1] + 3.0 * w[2] - w[3]).abs());
            corners.fold(0.0, f32::max)
        };
        for p in presets() {
            // Dust on a record is clicks.
            if p.id == "gramophone" {
                continue;
            }
            let steady = [0.0, 0.5, 1.0]
                .map(|a| sharpest(&run(&p, a, &audio)))
                .into_iter()
                .fold(0.0, f32::max);
            let mut c = Character::new(&p);
            let mut out = audio.clone();
            for (i, block) in out.chunks_mut(2400).enumerate() {
                c.set_amount([0.0, 1.0, 0.4, 0.9][i % 4]);
                c.process(block);
            }
            let moving = sharpest(&out);
            // What a click at -60 dBFS would add, 40 dB below this voice.
            let faint = 0.003;
            assert!(
                moving < 1.4 * steady + faint,
                "{}: {moving} against {steady}",
                p.id
            );
        }
    }

    #[test]
    fn silence_follows_speech() {
        let mut audio = speech(960_000);
        audio[96_000..].fill(0.0);
        for p in presets() {
            let out = run(&p, 1.0, &audio);
            assert!(
                db(&out[912_000..]) < -100.0,
                "{}: {} dB",
                p.id,
                db(&out[912_000..])
            );
        }
    }

    #[test]
    fn a_fault_upstream_does_not_stay() {
        for p in presets() {
            let mut c = Character::new(&p);
            let mut audio = speech(96_000);
            audio[20_000] = f32::NAN;
            audio[20_001] = f32::INFINITY;
            audio[20_002] = 1e30;
            c.process(&mut audio);
            assert!(audio.iter().all(|x| x.abs() < 20.0), "{}", p.id);
            assert!(db(&audio[72_000..]) > -40.0, "{} went silent", p.id);
        }
    }

    #[test]
    fn block_size_changes_nothing() {
        let audio = speech(48_000);
        for p in presets() {
            let whole = run(&p, p.amount, &audio);
            let mut c = Character::new(&p);
            let mut pieces = audio.clone();
            let mut rest = &mut pieces[..];
            for size in [1, 7, 64, 480, 33, 1000].into_iter().cycle() {
                let (now, later) = rest.split_at_mut(size.min(rest.len()));
                c.process(now);
                rest = later;
                if rest.is_empty() {
                    break;
                }
            }
            let error: Vec<f32> = pieces.iter().zip(&whole).map(|(a, b)| a - b).collect();
            assert!(db(&error) < -120.0, "{}: {} dB", p.id, db(&error));
        }
    }
}

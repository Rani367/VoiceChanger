//! The seam to `vc-dsp`: which blocks run before and after the voice, by the names the user knows.

use serde::{Deserialize, Serialize};
use vc_dsp::{
    Block, character,
    clean::Clean,
    fx::{
        Effect,
        psola::{Psola, Shift},
    },
    shape::Shaper,
};
use vc_voice::VoiceId;

/// What is done about noise before the voice. The level of the microphone is evened out in every case, and in every case the
/// changed voice is silent while nobody speaks ([`vc_dsp::guard`]). "Speak as me" gets only what is chosen here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Cleanup {
    Off,
    /// Only pauses become quiet. No delay.
    Pauses,
    /// Noise goes even while someone speaks. 30 ms.
    #[default]
    Normal,
    /// As much as possible, at some cost to the voice. 30 ms.
    Strong,
}

/// The user's sliders for a voice. All at 0 is the voice as it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shape {
    /// -1 to 1: smaller to larger body. Anything but 0 costs 10 ms.
    pub size: f32,
    /// 0 to 1.
    pub breath: f32,
    pub grit: f32,
    /// -1 to 1: darker to brighter.
    pub brightness: f32,
}

/// A character effect on top of a human voice.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Character {
    pub id: String,
    /// 0..1.
    pub amount: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CharacterInfo {
    pub id: String,
    pub name: String,
    /// Two or three words, and one sentence.
    pub tagline: String,
    pub about: String,
    /// Where the amount starts.
    pub amount: f32,
    /// Pitch of the human voices that suit it, Hz.
    pub range: (f32, f32),
    /// The voice from the library that suits it best.
    pub voice: Option<VoiceId>,
}

/// `gain_db` is where the automatic level starts: what it had found for this microphone last time.
pub fn clean(c: Cleanup, gain_db: f32, max_block: usize) -> Clean {
    let mut clean = Clean::new(matches!(c, Cleanup::Normal | Cleanup::Strong));
    clean.set_strength(match c {
        Cleanup::Off => 0.0,
        Cleanup::Pauses | Cleanup::Normal => 0.6,
        Cleanup::Strong => 0.9,
    });
    clean.prepare(max_block);
    clean.set_gain_db(gain_db);
    clean
}

/// Shape and character: what comes after a voice and belongs to it.
pub struct Colour {
    /// Changes the size of the body, if that is wanted.
    size: Option<Psola>,
    shape: Shaper,
    character: Option<character::Character>,
}

impl Colour {
    pub fn new(s: Shape, c: Option<&Character>, max_block: usize) -> Self {
        let size = (s.size != 0.0).then(|| {
            // A larger body has lower resonances. Four semitones are the width of human adults.
            let mut p = Psola::new(Shift::new(0.0, -4.0 * s.size.clamp(-1.0, 1.0), 75.0));
            p.set_amount(1.0);
            p.prepare(max_block);
            p.reset();
            p
        });
        let mut shape = Shaper::new();
        shape.prepare(max_block);
        shape.set(sliders(s));
        shape.reset();
        let character = c.and_then(|c| {
            let mut made = character::Character::new(&character::presets().into_iter().find(|p| p.id == c.id)?);
            made.set_amount(c.amount);
            made.prepare(max_block);
            made.reset();
            Some(made)
        });
        Self { size, shape, character }
    }

    /// Glides to sliders and an amount that need no other blocks.
    pub fn adjust(&mut self, s: Shape, amount: f32) {
        self.shape.set(sliders(s));
        if let Some(c) = &mut self.character {
            c.set_amount(amount);
        }
    }
}

impl Block for Colour {
    fn process(&mut self, audio: &mut [f32]) {
        self.size.iter_mut().for_each(|p| p.process(audio));
        self.shape.process(audio);
        self.character.iter_mut().for_each(|c| c.process(audio));
    }
    fn latency(&self) -> usize {
        self.size.as_ref().map_or(0, |p| p.latency()) + self.character.as_ref().map_or(0, |c| c.latency())
    }
    fn reset(&mut self) {
        self.size.iter_mut().for_each(|p| p.reset());
        self.shape.reset();
        self.character.iter_mut().for_each(|c| c.reset());
    }
}

fn sliders(s: Shape) -> vc_dsp::shape::Shape {
    vc_dsp::shape::Shape { breath: s.breath, grit: s.grit, brightness: s.brightness }
}

pub fn characters() -> Vec<CharacterInfo> {
    let info = |p: character::Preset| CharacterInfo {
        id: p.id, name: p.name, tagline: p.tagline, about: p.about, amount: p.amount, range: (p.base.low_hz, p.base.high_hz), voice: None,
    };
    character::presets().into_iter().map(info).collect()
}

/// A whole recording, without the delay: the result has the same length and start.
pub fn run_all(block: &mut dyn Block, x: &mut Vec<f32>, max_block: usize) {
    run_while(block, x, max_block, |_| true);
}

/// The same for slow blocks. `go_on` gets 0..1 and may stop it, then the result is false.
pub fn run_while(block: &mut dyn Block, x: &mut Vec<f32>, max_block: usize, mut go_on: impl FnMut(f32) -> bool) -> bool {
    let (len, late) = (x.len(), block.latency());
    x.resize(len + late, 0.0);
    let all = x.len() as f32;
    for (i, c) in x.chunks_mut(max_block).enumerate() {
        if !go_on((i * max_block) as f32 / all) {
            return false;
        }
        block.process(c);
    }
    x.drain(..late);
    true
}

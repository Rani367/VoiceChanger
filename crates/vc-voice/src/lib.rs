//! Voices, and the engines that speak with them.
//!
//! `vc-core` depends only on the types and traits here, never on a concrete engine.

pub mod chatterbox;
pub mod clone;
pub mod library;
pub mod mock;
pub mod runtime;
pub mod rvc;
mod studio;

pub use studio::NeuralStudio;

use serde::{Deserialize, Serialize};
use std::{fmt, ops::ControlFlow, sync::Arc};

/// A sample that no broken device or file can hurt the networks with: their memory would keep a number that is none, or
/// a huge one, for good.
fn sane(x: f32, most: f32) -> f32 {
    if x.is_finite() { x.clamp(-most, most) } else { 0.0 }
}

/// Stable identity of a voice. Saved in settings, never shown.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct VoiceId(pub Arc<str>);

/// One of the few voices that are offered first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Best {
    /// Its kind in plain words: "Woman", "Deep man".
    pub label: String,
    pub voice: VoiceId,
}

/// What the library, the cards and the search know about a voice.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VoiceInfo {
    pub id: VoiceId,
    /// Invented display name, never the speaker's.
    pub name: String,
    /// Two or three words: "Dry, wry".
    pub tagline: String,
    /// One sentence.
    pub about: String,
    pub presents: Presents,
    pub accent: String,
    pub kind: Kind,
    /// Measured from the voice's own speech.
    pub pitch: PitchRange,
    pub traits: Traits,
    pub provenance: Provenance,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Presents {
    Feminine,
    Masculine,
    Between,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    /// Meant to pass as a person.
    Human,
    /// A human voice plus a character effect.
    Character,
    /// Made by the user from a recording.
    Cloned,
    /// Blended from other voices by the user.
    Blended,
}

/// Fundamental frequency in Hz over voiced speech.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PitchRange {
    pub low: f32,
    pub median: f32,
    pub high: f32,
}

/// 0..1 each, relative to the whole library. Drives the look of a card and the default shape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Traits {
    pub breath: f32,
    pub grit: f32,
    pub brightness: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Provenance {
    pub source: String,
    pub license: String,
    pub attribution: String,
    /// What is known about the speaker's agreement, in plain words.
    pub consent: String,
}

/// Engine-specific conditioning, opaque to everyone else.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VoiceData {
    pub engine: String,
    pub vectors: Vec<Arc<[f32]>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Voice {
    pub info: VoiceInfo,
    pub data: VoiceData,
}

/// Trade between delay and quality, in the user's words.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Quality {
    Fastest,
    #[default]
    Balanced,
    Best,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Params {
    /// Pitch shift applied to the speaker, in semitones: automatic match plus the user's offset.
    pub semitones: f32,
    /// How much the melody of speech is exaggerated (above 0) or flattened (below 0), -1..1.
    pub expression: f32,
}

/// Converts a live stream. Lives on one worker thread.
pub trait LiveEngine: Send {
    /// Samples per call at 48 kHz. Constant for one engine instance.
    fn block(&self) -> usize;
    /// Samples at 48 kHz by which output content lags input content, not counting the block itself.
    fn latency(&self) -> usize;
    /// Runs dummy audio until timing is steady. Slow, off the audio path, and at the priority of any other work: only
    /// an engine that is asked for sound may take the computer from one that speaks.
    fn warm_up(&mut self) -> Result<()>;
    /// Takes effect smoothly within the next block. Must not allocate or stall noticeably.
    fn set_voice(&mut self, voice: &Arc<Voice>) -> Result<()>;
    /// The same while sound flows, without a gap, an allocation or a lock. The answer is the number of samples from
    /// the start of the next output of [`LiveEngine::process`] to the first one of the new voice, for changing what
    /// belongs to the voice at the same moment. `None`: this engine cannot do it, or not with this voice, and
    /// nothing has changed. Then the caller builds another engine.
    fn change_voice(&mut self, _voice: &Arc<Voice>) -> Option<usize> {
        None
    }
    /// The delay of another step of [`Studio::live_larger`], while sound flows and without an allocation or a lock:
    /// silence of the difference for more, a jump over it for less, both without a click. [`LiveEngine::latency`]
    /// tells the new delay at once. False: that step needs another engine, and nothing has changed.
    fn change_step(&mut self, _step: usize) -> bool {
        false
    }
    fn set_params(&mut self, params: Params);
    /// `output` arrives zeroed. On any internal fault leave it silent; never copy `input` to it. An engine that
    /// cannot go on panics: the caller drops it and builds a new one.
    fn process(&mut self, input: &[f32], output: &mut [f32]);
    fn reset(&mut self);
    /// How sure the engine is that there was a pitch, 0 to 1 for each 10 ms of the input that it has judged by the last
    /// [`LiveEngine::process`], newest last, and how many 10 ms ago the newest was heard. Who has an engine that tells
    /// this keeps its answers to noise away from the listener ([`vc_dsp::guard`]). `None`: every answer is let through.
    fn pitched(&self) -> Option<(&[f32], usize)> {
        None
    }
    /// Computing time per block over the length of the block, smoothed: 1 is all there is. `None` if the engine
    /// computes inside `process`, where the caller can measure it.
    fn load(&self) -> Option<f32> {
        None
    }
    /// Blocks so far that were not ready in time, so that silence was played instead.
    fn misses(&self) -> u64 {
        0
    }
}

/// Converts a whole recording at the best quality, in bounded memory.
pub trait FileEngine: Send {
    /// Opens the networks that [`FileEngine::convert`] needs, so that the next recording is done sooner.
    fn warm_up(&mut self) -> Result<()> {
        Ok(())
    }
    /// Whether somebody looks at the screen and waits, while no voice is live: then the next recordings are computed
    /// at the priority of a live voice, otherwise at the one of any program.
    fn hurry(&mut self, _on: bool) {}
    /// Mono in, mono out, same length and start. `progress` gets 0..1 and may stop the job.
    fn convert(
        &mut self,
        audio: &[f32],
        rate: u32,
        voice: &Voice,
        params: Params,
        progress: &mut dyn FnMut(f32) -> ControlFlow<()>,
    ) -> Result<Converted>;
}

#[derive(Clone, Debug, PartialEq)]
pub struct Converted {
    pub audio: Vec<f32>,
    pub rate: u32,
}

/// Builds engines and new voices. Shared, thread-safe, cheap to clone behind an `Arc`.
pub trait Studio: Send + Sync {
    fn voices(&self) -> Arc<[Arc<Voice>]>;
    /// The best voice of a few kinds, to choose from without looking further: they work for anyone, and they differ.
    /// Empty: the caller chooses.
    fn best(&self) -> Vec<Best> {
        Vec::new()
    }
    fn live(&self, quality: Quality) -> Result<Box<dyn LiveEngine>>;
    /// The same quality with more time to compute (`step` is 1, 2, ...), later with larger blocks: more delay, less
    /// load, for a machine that cannot keep up. `None` when there is no such step.
    fn live_larger(&self, _quality: Quality, _step: usize) -> Result<Option<Box<dyn LiveEngine>>> {
        Ok(None)
    }
    /// Finds out what this computer can do and remembers it, so that `live` gives engines that keep up. Takes half a
    /// minute or more the first time and nothing after that; run it in the background while nobody speaks. The
    /// result is the load of [`Quality`] in its order, as in [`LiveEngine::load`]. `None`: the caller measures.
    fn tune(&self, _progress: &mut dyn FnMut(f32) -> ControlFlow<()>) -> Result<Option<[f32; 3]>> {
        Ok(None)
    }
    /// The same although there is an answer already. That one stays if this is stopped or fails.
    fn tune_again(&self, progress: &mut dyn FnMut(f32) -> ControlFlow<()>) -> Result<Option<[f32; 3]>> {
        self.tune(progress)
    }
    /// 3 to 5 s of the user's own clean speech at 48 kHz. Engines made afterwards start better, but take longer to get
    /// ready. Nothing: they do without again.
    fn know_speaker(&self, _speech: &[f32]) {}
    fn file(&self) -> Result<Box<dyn FileEngine>>;
    /// Converts a recording with the engine of the live voice: it sounds like the user does live, and it follows
    /// [`Params`]. [`Studio::file`] sounds more natural but moves to the voice's own pitch.
    fn file_as_live(&self) -> Result<Box<dyn FileEngine>> {
        self.file()
    }
    /// Conditioning for a new voice from 5 to 30 s of clean speech.
    fn clone_voice(&self, audio: &[f32], rate: u32, info: VoiceInfo) -> Result<Voice>;
    /// The same for somebody who waits for it, up to a minute: `progress` gets 0..1 and may stop it, which ends in
    /// [`VoiceError::Cancelled`].
    fn clone_voice_while(&self, audio: &[f32], rate: u32, info: VoiceInfo, progress: &mut dyn FnMut(f32) -> ControlFlow<()>) -> Result<Voice> {
        if progress(0.0).is_break() {
            return Err(VoiceError::Cancelled);
        }
        self.clone_voice(audio, rate, info)
    }
    /// A voice between others. Weights are normalised.
    fn blend(&self, parts: &[(Arc<Voice>, f32)], info: VoiceInfo) -> Result<Voice>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VoiceError {
    /// A model file is missing or damaged; reinstalling fixes it.
    Model(String),
    /// This recording cannot be used; the text says why, for the user.
    Recording(String),
    /// The voice belongs to another engine.
    Unsupported(String),
    Cancelled,
    Internal(String),
}

impl fmt::Display for VoiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Model(s) => write!(f, "voice model problem: {s}"),
            Self::Recording(s) => write!(f, "{s}"),
            Self::Unsupported(s) => write!(f, "unsupported voice: {s}"),
            Self::Cancelled => write!(f, "cancelled"),
            Self::Internal(s) => write!(f, "voice engine error: {s}"),
        }
    }
}

impl std::error::Error for VoiceError {}

pub type Result<T> = std::result::Result<T, VoiceError>;

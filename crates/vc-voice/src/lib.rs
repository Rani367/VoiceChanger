//! Voices, and the engines that speak with them.
//!
//! `vc-core` depends only on the types and traits here, never on a concrete engine.

pub mod chatterbox;
pub mod clone;
pub mod library;
pub mod mock;
pub mod runtime;
pub mod rvc;

use serde::{Deserialize, Serialize};
use std::{fmt, ops::ControlFlow, sync::Arc};

/// Stable identity of a voice. Saved in settings, never shown.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct VoiceId(pub Arc<str>);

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
    /// Runs dummy audio until timing is steady. Slow, off the audio path.
    fn warm_up(&mut self) -> Result<()>;
    /// Takes effect smoothly within the next block. Must not allocate or stall noticeably.
    fn set_voice(&mut self, voice: &Arc<Voice>) -> Result<()>;
    fn set_params(&mut self, params: Params);
    /// `output` arrives zeroed. On any internal fault leave it silent; never copy `input` to it. An engine that
    /// cannot go on panics: the caller drops it and builds a new one.
    fn process(&mut self, input: &[f32], output: &mut [f32]);
    fn reset(&mut self);
}

/// Converts a whole recording at the best quality, in bounded memory.
pub trait FileEngine: Send {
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
    fn live(&self, quality: Quality) -> Result<Box<dyn LiveEngine>>;
    /// The same quality with a block `step` sizes larger (1, 2, ...): more delay, less load, for a
    /// machine that cannot keep up. `None` when there is no such size.
    fn live_larger(&self, _quality: Quality, _step: usize) -> Result<Option<Box<dyn LiveEngine>>> {
        Ok(None)
    }
    fn file(&self) -> Result<Box<dyn FileEngine>>;
    /// Conditioning for a new voice from 5 to 30 s of clean speech.
    fn clone_voice(&self, audio: &[f32], rate: u32, info: VoiceInfo) -> Result<Voice>;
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

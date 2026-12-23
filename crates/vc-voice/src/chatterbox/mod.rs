//! The file engine: the speech half of Chatterbox (S3Gen), in two steps. `docs/engines/chatterbox.md` describes
//! the networks and why each step is there; `tools/ml/chatterbox/engine.py` is the reference.
//!
//! ```text
//!  recording, 16 kHz -> tokenizer -> silence gate -> encoder -> flow, 2 steps -> vocoder, 24 kHz -> 48 kHz
//!  voice (tokens, mel, timbre) -> encoder, prompt, 2 steps -> what the flow remembers of the voice
//! ```
//! Every network has one fixed size. The start of a file needs no lookback, so its first pass looks further ahead
//! instead; behind the end there is silence.

mod convert;
mod dsp;
pub mod spec;
#[cfg(test)]
mod tests;
mod voice;

pub use convert::{Ear, FileConverter};
pub use dsp::{Normal, SHARP, levels, quiet, resample};
pub use spec::{Role, Spec};
pub use voice::{FileVoice, Library, TIMBRE};

use crate::{
    Result, VoiceError,
    runtime::{Device, Graph, GraphSpec, Runtime},
};
use std::sync::Arc;

/// Folder below [`crate::runtime::Places::models`].
pub const FOLDER: &str = "files";

/// Samples at 16 kHz per token of 40 ms. A token is also two mel frames and 960 samples at 24 kHz.
pub const TOKEN: usize = 640;
/// Largest sample that a recording may have. Files of 32-bit floats go above 1, but not by 20 dB.
pub(crate) const LARGEST: f32 = 10.0;
/// Mel bands.
pub const MELS: usize = 80;
/// Tokens of the voice's own speech: ten seconds.
pub const PROMPT: usize = 250;
const SECOND_24K: usize = 24000;
/// The token for silence.
const SILENCE: i64 = 4299;

/// One pass in tokens: finished speech that it sees again, new speech, and speech that it only looks at.
const BACK: usize = 25;
const NEW: usize = 50;
const AHEAD: usize = 25;
const SEEN: usize = BACK + NEW + AHEAD;
/// The encoder also sees the end of the voice's clip.
const CLIP: usize = 25;
const ENCODED: usize = CLIP + SEEN;
/// Mel frames of a pass. The encoder looks three tokens ahead, so the last three tokens give none.
const FRAMES: usize = 2 * (SEEN - 3);
/// The vocoder reaches 12 frames to each side; it gets 16, and 100 new ones.
const MARGIN: usize = 16;
const VOCODED: usize = 100 + 2 * MARGIN;
/// The two steps of the flow, from noise to speech.
const STEPS: [(f32, f32); 2] = [(0.0, 0.5), (0.5, 1.0)];

/// The model folder: opens networks and knows the library's voices.
pub struct Files {
    runtime: Arc<Runtime>,
    spec: Spec,
    library: Library,
}

impl Files {
    pub fn open(runtime: Arc<Runtime>) -> Result<Self> {
        let spec = Spec::of_folder(&runtime.models().join(FOLDER))?;
        let path = runtime.verified(FOLDER, &spec.voices)?;
        let file = std::fs::read(&path).map_err(|e| VoiceError::Model(format!("{}: {e}", path.display())))?;
        let library = Library::read(&file).ok_or_else(|| VoiceError::Model(format!("{} is not the file it should be", path.display())))?;
        Self::with(runtime, spec, library)
    }

    /// Without the library's voices, for the tool that makes their file.
    pub fn open_without_voices(runtime: Arc<Runtime>) -> Result<Self> {
        let spec = Spec::of_folder(&runtime.models().join(FOLDER))?;
        Self::with(runtime, spec, Library::default())
    }

    fn with(runtime: Arc<Runtime>, spec: Spec, library: Library) -> Result<Self> {
        runtime.verified(FOLDER, &spec.weights)?;
        Ok(Self { runtime, spec, library })
    }

    /// Voices by VCTK speaker, like `p227`. The same speakers as in the live engine's table.
    pub fn library(&self) -> &Library {
        &self.library
    }
    pub fn spec(&self) -> &Spec {
        &self.spec
    }

    /// Compiles the networks that are meant for the graphics processor, which can take a minute the first time, and
    /// compares their answers with the processor's. Until that is done, or if one is wrong, [`Files::engine`] uses
    /// the processor.
    pub fn compile(&self) -> Result<()> {
        for r in [Role::Tokenizer, Role::Encoder, Role::Flow, Role::Vocoder] {
            self.runtime.trust(FOLDER, self.spec.graph(r), &spec::shape(r))?;
        }
        Ok(())
    }

    /// Whether [`Files::compile`] has nothing left to do.
    pub fn is_ready(&self) -> bool {
        [Role::Tokenizer, Role::Encoder, Role::Flow, Role::Vocoder].into_iter().all(|r| self.runtime.is_trusted(FOLDER, self.spec.graph(r), &spec::shape(r)))
    }

    pub fn engine(self: &Arc<Self>) -> Result<FileConverter> {
        FileConverter::new(self.clone())
    }

    /// A network on its device, or on the processor if it is not ready there yet or the device refuses it.
    /// The result is the same to about 1e-4, so this only costs time.
    pub(crate) fn graph(&self, r: Role) -> Result<Graph> {
        let (g, shape) = (self.spec.graph(r), spec::shape(r));
        if g.device != Device::Cpu && self.runtime.is_trusted(FOLDER, g, &shape) && let Ok(g) = self.runtime.graph(FOLDER, g, &shape) {
            return Ok(g);
        }
        self.runtime.graph(FOLDER, &GraphSpec { device: Device::Cpu, ..g.clone() }, &shape)
    }
}

//! The networks' files, checksums, devices and thread counts: `engine.json` beside this file, or the file of the
//! same name in the model folder.

use super::{ENCODED, FRAMES, MELS, PROMPT, SEEN, TOKEN, VOCODED};
use crate::{
    Result, VoiceError,
    runtime::{GraphSpec, ModelFile, Shape},
};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Attention layers and heads of the flow, numbers per head, and channels of its convolutions.
const LAYERS: usize = 56;
const HEADS: usize = 8;
const HEAD: usize = 64;
const TAILS: usize = 8256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Tokenizer,
    Timbre,
    Encoder,
    Prompt,
    Flow,
    Vocoder,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    /// Weights of all networks. They find it by its name, beside them.
    pub weights: ModelFile,
    /// See [`super::Library`].
    pub voices: ModelFile,
    pub tokenizer: GraphSpec,
    pub timbre: GraphSpec,
    pub encoder: GraphSpec,
    pub prompt: GraphSpec,
    pub flow: GraphSpec,
    pub vocoder: GraphSpec,
}

impl Spec {
    pub fn built_in() -> Self {
        serde_json::from_str(include_str!("engine.json")).expect("a test reads this file")
    }

    /// `engine.json` of the model folder if there is one, otherwise the built-in data.
    pub fn of_folder(folder: &Path) -> Result<Self> {
        let path = folder.join("engine.json");
        match std::fs::read(&path) {
            Ok(text) => serde_json::from_slice(&text).map_err(|e| VoiceError::Model(format!("{}: {e}", path.display()))),
            Err(_) => Ok(Self::built_in()),
        }
    }

    pub fn graph(&self, r: Role) -> &GraphSpec {
        match r {
            Role::Tokenizer => &self.tokenizer,
            Role::Timbre => &self.timbre,
            Role::Encoder => &self.encoder,
            Role::Prompt => &self.prompt,
            Role::Flow => &self.flow,
            Role::Vocoder => &self.vocoder,
        }
    }
}

/// Every network has one size, so it is opened once, serves every voice and file, and suits a graphics processor.
pub fn shape(r: Role) -> Shape {
    let mel = |frames: usize| vec![1, MELS, frames];
    let state = [vec![LAYERS, HEADS, 2 * PROMPT, HEAD], vec![LAYERS, HEADS, HEAD, 2 * PROMPT], vec![1, TAILS, 2]];
    let flow = |frames: usize| vec![mel(frames), mel(frames), vec![1, MELS], mel(frames), vec![1], vec![1]];
    match r {
        Role::Tokenizer => Shape { inputs: vec![vec![1, PROMPT * TOKEN], vec![1]], outputs: vec![vec![1, PROMPT]], free: vec![PROMPT * TOKEN] },
        Role::Timbre => Shape { inputs: vec![vec![1, PROMPT * TOKEN]], outputs: vec![vec![1, super::voice::TIMBRE]], free: vec![PROMPT * TOKEN] },
        Role::Encoder => Shape { inputs: vec![vec![1, ENCODED], vec![1, super::voice::TIMBRE]], outputs: vec![mel(2 * ENCODED), vec![1, MELS]], free: vec![ENCODED] },
        Role::Prompt => Shape { inputs: flow(2 * PROMPT), outputs: [vec![mel(2 * PROMPT)], state.to_vec()].concat(), free: vec![2 * PROMPT] },
        Role::Flow => Shape { inputs: [flow(FRAMES), state.to_vec()].concat(), outputs: vec![mel(FRAMES)], free: vec![FRAMES, 2 * PROMPT] },
        Role::Vocoder => Shape { inputs: vec![mel(VOCODED)], outputs: vec![vec![1, 480 * VOCODED]], free: vec![VOCODED] },
    }
}

const _: () = assert!(FRAMES == 2 * (SEEN - 3));

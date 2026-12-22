//! Everything about the networks that can change without a change of code: files, names, checksums, devices,
//! sizes and block lengths. [`Spec::built_in`] is `engine.json` beside this file; a file `engine.json` in the
//! model folder replaces it.

use crate::{
    Quality, Result, VoiceError,
    runtime::{GraphSpec, ModelFile, Shape},
};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// 16 kHz and 48 kHz samples per frame of 10 ms, the unit of every setting.
pub const HOP16: usize = 160;
pub const HOP48: usize = 480;
/// The newest feature needs this many 16 kHz samples more than its hop.
pub const TAIL: usize = 80;
/// Exact left context of the flow, in frames.
pub const WARM: usize = 24;
/// Silent 20 ms frames after the newest one: the networks take the end of their input for the end of the utterance.
pub const PAD: usize = 10;
/// Numbers per speaker vector, convolution feature, content feature and latent frame.
pub const VOICE: usize = 256;
pub const FEATURE: usize = 512;
pub const CONTENT: usize = 768;
pub const LATENT: usize = 192;
/// Mel bands into the pitch network, pitch classes out of it.
pub const MELS: usize = 128;
pub const BINS: usize = 360;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Front,
    Content,
    Pitch,
    Latent,
    Decoder,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Graphs {
    pub front: GraphSpec,
    pub content: GraphSpec,
    pub pitch: GraphSpec,
    pub latent: GraphSpec,
    pub decoder: GraphSpec,
}

/// One trade between delay and quality. Lengths are in frames of 10 ms.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Setting {
    /// New audio per step.
    pub block: usize,
    /// Newest frames that are computed but not played yet.
    pub look: usize,
    /// History that the content network sees.
    pub window: usize,
    /// Newest content features taken over at each step. Older ones keep the value they have.
    pub fresh: usize,
    /// History that the text encoder sees.
    pub text: usize,
    /// Frames that the pitch network sees.
    pub pitch_frames: usize,
    /// Overlap of two blocks. Lies in the lookahead, so it costs no delay.
    pub fade: usize,
    /// Time that a change of voice, pitch or expression takes. 0 changes at once, softened only by `fade`.
    pub glide: usize,
    /// Scale of the latent noise.
    pub noise: f32,
    /// Seconds that the input normalisation remembers.
    pub memory: f64,
    /// Deliver a block one step later, so that two steps are computed at the same time. Then only the slower half
    /// of the work has to fit into a block, instead of all of it. The gain is small while both halves need the
    /// same unit, as on Apple processors without the graphics processor: there both halves get slower.
    pub pipeline: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    pub graphs: Graphs,
    /// Mean and mean square of the first layer on average speech, and the table of speakers.
    pub prior: ModelFile,
    pub speakers: ModelFile,
    /// Numbers that the decoder carries from block to block.
    pub context: usize,
    pub fastest: Setting,
    pub balanced: Setting,
    pub best: Setting,
    /// Block lengths to step up to when a computer cannot keep up. They run without a pipeline: work per second
    /// falls with the block length, and the pipeline would add a whole block of delay.
    pub larger: Vec<usize>,
}

impl Spec {
    pub fn built_in() -> Self {
        serde_json::from_str(include_str!("engine.json")).expect("a test reads this file")
    }

    /// `engine.json` of the model folder if there is one, otherwise the built-in data.
    pub fn of_folder(folder: &Path) -> Result<Self> {
        let path = folder.join("engine.json");
        let spec = match std::fs::read(&path) {
            Ok(text) => serde_json::from_slice(&text).map_err(|e| VoiceError::Model(format!("{}: {e}", path.display())))?,
            Err(_) => Self::built_in(),
        };
        for s in [&spec.fastest, &spec.balanced, &spec.best] {
            s.check()?;
        }
        Ok(spec)
    }

    pub fn setting(&self, q: Quality) -> Setting {
        match q {
            Quality::Fastest => self.fastest,
            Quality::Balanced => self.balanced,
            Quality::Best => self.best,
        }
    }

    /// The same quality with the `step`-th larger block.
    pub fn larger(&self, q: Quality, step: usize) -> Option<Setting> {
        let s = self.setting(q);
        match step {
            0 => Some(s),
            _ => self.larger.iter().filter(|b| **b > s.block).nth(step - 1).map(|b| Setting { block: *b, pipeline: false, ..s }),
        }
    }

    pub fn graph(&self, r: Role) -> &GraphSpec {
        match r {
            Role::Front => &self.graphs.front,
            Role::Content => &self.graphs.content,
            Role::Pitch => &self.graphs.pitch,
            Role::Latent => &self.graphs.latent,
            Role::Decoder => &self.graphs.decoder,
        }
    }

    /// The sizes of a network under a setting, in the order of the names in its [`GraphSpec`].
    pub fn shape(&self, r: Role, s: &Setting) -> Shape {
        let (samples, features, played) = (HOP16 * s.block + TAIL, s.window / 2 + PAD, s.block + s.look);
        let (frames, flow) = (s.text + 2 * PAD, WARM + played + 2 * PAD);
        match r {
            Role::Front => Shape { inputs: vec![vec![1, samples], vec![1, 2, FEATURE], vec![]], outputs: vec![vec![1, s.block / 2 + 2, FEATURE], vec![1, 2, FEATURE]], free: vec![samples] },
            Role::Content => Shape { inputs: vec![vec![1, features, FEATURE]], outputs: vec![vec![1, features, CONTENT]], free: vec![features] },
            Role::Pitch => Shape { inputs: vec![vec![1, MELS, s.pitch_frames]], outputs: vec![vec![1, s.pitch_frames, BINS]], free: vec![s.pitch_frames] },
            Role::Latent => Shape {
                inputs: vec![vec![1, frames, CONTENT], vec![1, frames], vec![1, VOICE, 1], vec![1, LATENT, flow], vec![]],
                outputs: vec![vec![1, played + 2 * PAD, LATENT]],
                free: vec![frames, flow],
            },
            Role::Decoder => Shape {
                inputs: vec![vec![1, played, LATENT], vec![1, HOP48 * played], vec![1, VOICE, 1], vec![1, self.context], vec![]],
                outputs: vec![vec![1, HOP48 * s.decoded()], vec![1, self.context]],
                free: vec![played],
            },
        }
    }
}

impl Setting {
    /// Frames of audio that the decoder returns: the block, one to blend, one that only gave context.
    pub fn decoded(&self) -> usize {
        self.block + self.look.min(2)
    }
    /// Samples at 48 kHz per step.
    pub fn samples(&self) -> usize {
        HOP48 * self.block
    }
    /// Samples at 48 kHz by which the output lags the input, without the block: lookahead, the tail of the
    /// newest feature, the decimator, and one step if there is a pipeline.
    pub fn latency(&self) -> usize {
        HOP48 * self.look + 3 * TAIL + super::dsp::DECIMATOR_DELAY + if self.pipeline { self.samples() } else { 0 }
    }

    pub fn check(&self) -> Result<()> {
        let rules = [
            (self.block >= 2 && self.block.is_multiple_of(2), "block is even"),
            (self.look >= 1, "look is at least 1"),
            (self.window.is_multiple_of(2) && self.fresh.is_multiple_of(2) && self.text.is_multiple_of(2), "window, fresh and text are even"),
            (self.window >= self.fresh && self.fresh >= self.block, "fresh lies between block and window"),
            (self.text >= self.window && self.text >= self.block + self.look + WARM, "text covers window, block, lookahead and flow"),
            (self.pitch_frames.is_multiple_of(32) && self.pitch_frames >= self.block + 4, "pitch_frames is a multiple of 32 and longer than the block"),
            (self.fade >= 1 && self.fade <= self.look.min(2), "fade fits into the lookahead"),
        ];
        match rules.iter().find(|r| !r.0) {
            Some((_, rule)) => Err(VoiceError::Model(format!("engine.json breaks the rule: {rule}"))),
            None => Ok(()),
        }
    }
}

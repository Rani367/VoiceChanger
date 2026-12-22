//! Files, sizes and settings of the live engine: `engine.json` beside this file, written by `tools/ml/app/assemble.py`.

use crate::{
    Quality, Result, VoiceError,
    runtime::{Device, GraphSpec, ModelFile, Shape},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path};

/// 16 kHz and 48 kHz samples per frame of 10 ms, the unit of every setting.
pub const HOP16: usize = 160;
pub const HOP48: usize = 480;
/// The newest feature needs this many 16 kHz samples more than its hop.
pub const TAIL: usize = 80;
/// Numbers per speaker vector, convolution feature, content feature and latent frame.
pub const VOICE: usize = 256;
pub const FEATURE: usize = 512;
pub const CONTENT: usize = 768;
pub const LATENT: usize = 192;
/// Mel bands into the pitch network, pitch classes out of it.
pub const MELS: usize = 128;
pub const BINS: usize = 360;
/// Attention layers of the content network and of the text encoder; each keeps keys and values.
pub const LAYERS: usize = 12;
pub const TEXT_LAYERS: usize = 6;
/// Numbers that the flow carries from block to block.
const FLOW: usize = 10_368;
/// First-layer features before the tokens that are computed, because of a wide filter.
pub const REACH: usize = 64;
/// Exact left context of the flow, in frames.
pub const WARM: usize = 24;
/// Tensors that the graph for graphics processors carries from block to block.
const STATES: usize = 174;

/// Which files compute the voice. The result differs by rounding only, except for `Approved`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Networks {
    /// For processors with a matrix unit: Apple M4 and newer.
    Matrix,
    /// For every other processor.
    Plain,
    /// With 8-bit products, faster where the processor has instructions for them.
    Eight,
    /// One 16-bit graph on the graphics processor.
    Graphics,
    /// The networks that the user first listened to: twice the work, 900 MB. Not installed by default.
    Approved,
}

/// How long and how wide the networks look. Frames of 10 ms and tokens of 20 ms; `docs/engines/speed.md` explains them.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Size {
    /// Frames of new audio per step (B), and newest frames that are computed but not played yet (R).
    pub block: usize,
    pub look: usize,
    /// Newest tokens, computed at every step (N), and the age at which a token is computed a last time (A).
    pub newest: usize,
    pub second: usize,
    /// Silent tokens after the newest one (P), and finished ones that are only looked at (C).
    pub silent: usize,
    pub finished: usize,
    /// Frames that the text encoder only looks at (D).
    pub text: usize,
    /// Silent frames after the lookahead in the flow (Q).
    pub quiet: usize,
    /// Frames that the pitch network sees (F).
    pub pitch: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    /// Weights of all networks. They find it by its name, beside them.
    pub weights: ModelFile,
    /// Mean and mean square of the first layer on average speech, and the table of speakers.
    pub prior: ModelFile,
    pub speakers: ModelFile,
    /// What the caches hold before the first sound.
    pub quiet: ModelFile,
    /// Speech and what the engine makes of it, for the self-test.
    pub check: ModelFile,
    /// By name: `front_8`, `content_8_6_q8`, ...
    pub graphs: BTreeMap<String, ModelFile>,
    /// By name: `8_6` is 80 ms of new audio and 60 ms of lookahead.
    pub sizes: BTreeMap<String, Size>,
    /// Sizes for each quality, best first: the first one that a computer can keep up with is taken.
    pub fastest: Vec<String>,
    pub balanced: Vec<String>,
    pub best: Vec<String>,
    /// Numbers that the decoder carries from block to block.
    pub context: usize,
    /// Frames that a change of voice, pitch or expression takes.
    pub glide: usize,
    /// Scale of the latent noise.
    pub noise: f32,
    /// Seconds that the input normalisation remembers.
    pub memory: f64,
    /// Frames of silence after which the engine stands still.
    pub hold: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Front,
    Pitch,
    Content,
    Latent,
    Decoder,
    /// Content, latent and decoder in one graph.
    Whole,
}

impl Spec {
    pub fn built_in() -> Self {
        serde_json::from_str(include_str!("engine.json")).expect("a test reads this file")
    }

    /// `engine.json` of the model folder if there is one, for work on the models, otherwise the built-in data.
    pub fn of_folder(folder: &Path) -> Result<Self> {
        let path = folder.join("engine.json");
        match std::fs::read(&path) {
            Ok(text) => serde_json::from_slice(&text).map_err(|e| VoiceError::Model(format!("{}: {e}", path.display()))),
            Err(_) => Ok(Self::built_in()),
        }
    }

    /// Changes with every change of the models.
    pub fn version(&self) -> String {
        let text = serde_json::to_vec(self).unwrap_or_default();
        Sha256::digest(&text)[..8].iter().map(|b| format!("{b:02x}")).collect()
    }

    pub fn sizes_for(&self, q: Quality) -> &[String] {
        match q {
            Quality::Fastest => &self.fastest,
            Quality::Balanced => &self.balanced,
            Quality::Best => &self.best,
        }
    }

    pub fn size(&self, name: &str) -> Result<Size> {
        let s = *self.sizes.get(name).ok_or_else(|| VoiceError::Internal(format!("there is no size {name}")))?;
        let step = s.block / 2;
        let fits = s.block >= 2 && s.block % 2 == 0 && s.look >= 1 && 2 * s.newest >= s.block + s.look && s.pitch >= s.block + s.look + 4;
        let rings = s.second > s.newest + step && (s.second - s.newest).is_multiple_of(step) && s.finished.is_multiple_of(step) && 2 * s.second + 4 >= s.pitch;
        if fits && rings { Ok(s) } else { Err(VoiceError::Model(format!("engine.json: the size {name} cannot work"))) }
    }

    /// The file, the names of its ends and the sizes of a network.
    pub fn graph(&self, r: Role, name: &str, n: Networks, threads: usize) -> Result<(GraphSpec, Shape)> {
        let s = self.size(name)?;
        let eight = if n == Networks::Eight { "_q8" } else { "" };
        let matrix = if n == Networks::Matrix { "_sme" } else { "" };
        let (step, seen, frames, played) = (s.block / 2, REACH + s.second + s.silent, 2 * (s.second + s.silent), s.block + s.look);
        let (voice, noise) = (vec![1, VOICE, 1], vec![1, LATENT, played + s.quiet]);
        type Ends = &'static [&'static str];
        let (file, inputs, outputs, i, o): (String, Ends, Ends, Vec<Vec<usize>>, Vec<Vec<usize>>) = match r {
            Role::Front => {
                let edges = vec![1, 2, FEATURE];
                (format!("front_{}", s.block), &["audio", "acc", "count"], &["feats", "acc_out"], vec![vec![1, HOP16 * s.block + TAIL], edges.clone(), vec![]], vec![vec![1, step + 2, FEATURE], edges])
            }
            Role::Pitch => ("fcpe".into(), &["mel"], &["salience"], vec![vec![1, s.pitch, MELS]], vec![vec![1, s.pitch, BINS]]),
            Role::Content => {
                let kept = |tokens| vec![LAYERS, 2, tokens, CONTENT];
                let inputs = vec![vec![1, seen, FEATURE], kept(s.finished), kept(s.second - s.newest - step)];
                (format!("content_{name}{eight}"), &["feats", "old", "mid"], &["phone", "fresh"], inputs, vec![vec![1, step + s.newest + s.silent, CONTENT], kept(2 * step)])
            }
            Role::Latent => {
                let (cache, flow) = (vec![TEXT_LAYERS, 2, s.text, LATENT], vec![1, FLOW]);
                let inputs = vec![vec![1, frames, CONTENT], vec![1, frames], voice, noise, cache.clone(), flow.clone(), vec![]];
                (format!("latent_{name}{eight}"), &["phone", "pitch", "g", "noise", "cache", "ctx", "seen"], &["z", "cache_out", "ctx_out"], inputs, vec![vec![1, played, LATENT], cache, flow])
            }
            Role::Decoder => {
                let context = vec![1, self.context];
                let inputs = vec![vec![1, played, LATENT], vec![1, HOP48 * played], voice, context.clone()];
                (format!("decoder_{name}{matrix}"), &["z", "source", "g", "ctx"], &["audio", "ctx_out"], inputs, vec![vec![1, HOP48 * s.block], context])
            }
            Role::Whole => {
                let inputs = vec![vec![1, seen, FEATURE], vec![1, frames], voice, noise, vec![1, 1, HOP48 * played], vec![1]];
                (format!("voice_{name}"), &["feats", "pitch", "g", "noise", "source", "seen"], &["audio"], inputs, vec![vec![1, HOP48 * s.block]])
            }
        };
        let model = self.graphs.get(&file).ok_or_else(|| VoiceError::Model(format!("engine.json names no file {file}")))?.clone();
        let text = |v: Ends| v.iter().map(|n| (*n).to_owned()).collect();
        let (device, states) = if r == Role::Whole { (Device::Gpu, STATES) } else { (Device::Cpu, 0) };
        Ok((GraphSpec { model, device, threads, inputs: text(inputs), outputs: text(outputs), free: vec![], states }, Shape { inputs: i, outputs: o, free: vec![] }))
    }
}

impl Size {
    /// Samples at 48 kHz per step.
    pub fn samples(&self) -> usize {
        HOP48 * self.block
    }
    /// Frames of pitch that are remembered, and that the text encoder computes.
    pub fn remembered(&self) -> usize {
        2 * self.second
    }
}

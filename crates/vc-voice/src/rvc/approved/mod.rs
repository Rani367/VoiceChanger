//! The engine whose recordings the user approved first (`out/rvc-stream`). It computes most of its past again at
//! every step, so it takes twice the time and 900 MB of files. It stays as the measure for the faster one, and runs
//! as "Best" where its folder is installed and the computer keeps up. `tools/ml/rvc/stream.py` is its reference.

mod listen;
mod speak;
pub mod spec;

use super::{
    Options, VOICE,
    controls::Controls,
    live::{Format, Job, Meeting, RvcLive},
    spec::{CONTENT, FEATURE},
    stage::Work,
    table,
};
use crate::{
    Result, VoiceError,
    runtime::{Device, Graph, Runtime},
};
use listen::Listener;
use spec::{PAD, Role, Setting, Spec};
use speak::Speaker;
use std::sync::Arc;

pub struct Approved {
    pub runtime: Arc<Runtime>,
    pub folder: &'static str,
    pub spec: Spec,
    prior: Arc<[f32]>,
}

impl Approved {
    pub fn open(runtime: Arc<Runtime>, folder: &'static str) -> Result<Self> {
        let spec = Spec::built_in();
        let prior = table(&runtime, folder, &spec.prior, 2 * FEATURE)?.into();
        table(&runtime, folder, &spec.speakers, VOICE)?;
        Ok(Self { runtime, folder, spec, prior })
    }

    /// `size` is one of `4_3`, `4_6` and `8_6`, as for the faster engine.
    pub fn live(&self, size: &str, meeting: Meeting, o: Options, controls: Controls) -> Result<RvcLive> {
        let setting = [self.spec.fastest, self.spec.balanced, self.spec.best].into_iter().find(|s| format!("{}_{}", s.block, s.look) == size);
        let setting = setting.ok_or_else(|| VoiceError::Internal(format!("the approved engine has no size {size}")))?;
        self.live_with(Setting { glide: o.glide.unwrap_or(setting.glide), ..setting }, meeting, o, controls)
    }

    pub fn live_with(&self, s: Setting, meeting: Meeting, o: Options, controls: Controls) -> Result<RvcLive> {
        s.check()?;
        let open = |r: Role| -> Result<Graph> { self.runtime.graph(self.folder, self.spec.graph(r), &self.spec.shape(r, &s)) };
        let mut listener = Listener::new(s, open(Role::Front)?, open(Role::Content)?, open(Role::Pitch)?, self.prior.clone(), self.runtime.on_thread)?;
        let mut speaker = Speaker::new(s, open(Role::Latent)?, open(Role::Decoder)?, o.noise, o.gate);
        let stages: Vec<(&str, Work<Job>)> = vec![("voice-listen", Box::new(move |j| listener.run(j))), ("voice-speak", Box::new(move |j| speaker.run(j)))];
        let format = Format { block: s.block, look: s.look, said: (s.text / 2 + PAD) * CONTENT, hz: s.text };
        RvcLive::new(format, meeting, self.runtime.on_thread, stages, vec![("voice", Device::Cpu)], controls, None)
    }
}

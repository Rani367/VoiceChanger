//! The live engine: RVC v2 with a table of speakers. `docs/engines/rvc.md` describes every step and why it is
//! there; `tools/ml/rvc/stream.py` is the reference that the tests compare with.
//!
//! ```text
//!  process -> [ voice-listen: decimate, content ] -> [ voice-speak: latent, decode, blend, gate ] -> process
//!                      \-> [ voice-pitch ] -/
//! ```
//! `process` only waits. It returns the block it was given, or with a pipeline the one before.

mod dsp;
mod gate;
mod listen;
mod npy;
mod speak;
pub mod spec;
mod stage;
#[cfg(test)]
mod tests;

pub use gate::Threshold;
pub use spec::{Role, Setting, Spec};

use crate::{
    LiveEngine, Params, PitchRange, Quality, Result, Voice, VoiceData, VoiceError, VoiceInfo,
    runtime::{Device, Graph, GraphSpec, ModelFile, Runtime},
};
use dsp::Noise;
use listen::Listener;
use speak::Speaker;
use spec::{CONTENT, PAD, VOICE};
use stage::Chain;
use std::{sync::Arc, time::Instant};

/// Value of [`crate::VoiceData::engine`] for voices of this engine: one vector of 256 numbers.
pub const ENGINE: &str = "rvc";
/// Folder below [`crate::runtime::Places::models`].
const FOLDER: &str = "rvc";

/// How the pitch of the speaker becomes the pitch of the voice.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Melody {
    /// Natural logarithm of the pitch factor.
    shift: f32,
    /// Factor on the distance from the middle of the speaker's melody.
    range: f32,
}

impl Melody {
    fn of(p: Params) -> Self {
        Self { shift: p.semitones / 12.0 * std::f32::consts::LN_2, range: 1.0 + p.expression.clamp(-1.0, 1.0) }
    }
    fn toward(&self, to: &Self, share: f32) -> Self {
        Self { shift: self.shift + (to.shift - self.shift) * share, range: self.range + (to.range - self.range) * share }
    }
    /// `middle` is the logarithm of a pitch, if one is known. Unvoiced stays 0.
    fn apply(&self, hz: f32, middle: Option<f32>) -> f32 {
        match middle {
            _ if hz <= 0.0 => 0.0,
            Some(m) if self.range != 1.0 => (m + (hz.ln() - m) * self.range + self.shift).exp().clamp(20.0, 2000.0),
            _ => hz * self.shift.exp(),
        }
    }
}

/// Everything a user can change while speaking.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Controls {
    voice: [f32; VOICE],
    melody: Melody,
}

impl Default for Controls {
    fn default() -> Self {
        Self { voice: [0.0; VOICE], melody: Melody::of(Params::default()) }
    }
}

impl Controls {
    fn approach(&mut self, to: &Self, share: f32) {
        self.voice.iter_mut().zip(&to.voice).for_each(|(a, b)| *a += (b - *a) * share);
        self.melody = self.melody.toward(&to.melody, share);
    }
}

/// Seconds spent on one block.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Times {
    pub pitch: f32,
    pub content: f32,
    pub latent: f32,
    pub decoder: f32,
    /// From handing the block in until it is converted.
    pub whole: f32,
}

/// One block on its way through the threads.
struct Job {
    started: Instant,
    /// The first block of a new stream.
    restart: bool,
    controls: Controls,
    input: Vec<f32>,
    /// Content features, one row per 20 ms, silence at the end.
    phone: Vec<f32>,
    /// Pitch of the speaker, one value per frame.
    hz: Vec<f32>,
    /// Mean square of the input frames before, in and after the block that leaves.
    power: Vec<f32>,
    output: Vec<f32>,
    /// Level in dBFS below which the gate closes.
    threshold: f32,
    times: Times,
}

impl Job {
    fn new(s: &Setting) -> Self {
        Self {
            started: Instant::now(),
            restart: false,
            controls: Controls::default(),
            input: vec![0.0; s.samples()],
            phone: vec![0.0; (s.text / 2 + PAD) * CONTENT],
            hz: vec![0.0; s.text],
            power: vec![0.0; s.block + 2],
            output: vec![0.0; s.samples()],
            threshold: 0.0,
            times: Times::default(),
        }
    }
}

/// The content of a voice of this engine.
fn vector(v: &Voice) -> Result<&[f32]> {
    match v.data.vectors.first() {
        Some(x) if v.data.engine == ENGINE && x.len() == VOICE => Ok(x),
        _ => Err(VoiceError::Unsupported(v.info.name.clone())),
    }
}

/// A voice between others, as [`crate::Studio::blend`] wants it: the weighted mean of the vectors, and in
/// `info.pitch` the geometric mean of the pitches.
pub fn blend(parts: &[(Arc<Voice>, f32)], mut info: VoiceInfo) -> Result<Voice> {
    let sum: f32 = parts.iter().map(|p| p.1).sum();
    if parts.iter().any(|p| p.1 < 0.0) || sum <= 0.0 {
        return Err(VoiceError::Unsupported("nothing to blend".into()));
    }
    let mut mean = vec![0.0; VOICE];
    for (v, weight) in parts {
        mean.iter_mut().zip(vector(v)?).for_each(|(m, x)| *m += x * weight / sum);
    }
    let pitch = |f: fn(&PitchRange) -> f32| parts.iter().map(|(v, w)| f(&v.info.pitch).ln() * w / sum).sum::<f32>().exp();
    info.pitch = PitchRange { low: pitch(|p| p.low), median: pitch(|p| p.median), high: pitch(|p| p.high) };
    Ok(Voice { info, data: VoiceData { engine: ENGINE.into(), vectors: vec![mean.into()] } })
}

/// The model folder: builds engines and knows the speakers.
pub struct Rvc {
    runtime: Arc<Runtime>,
    spec: Spec,
    prior: Arc<[f32]>,
    speakers: Vec<Arc<[f32]>>,
}

impl Rvc {
    pub fn open(runtime: Arc<Runtime>) -> Result<Self> {
        let spec = Spec::of_folder(&runtime.models().join(FOLDER))?;
        let table = |f: &ModelFile, row: usize| {
            let path = runtime.verified(FOLDER, f)?;
            let bytes = std::fs::read(&path).map_err(|e| VoiceError::Model(format!("{}: {e}", path.display())))?;
            let values = npy::parse(&bytes).and_then(|a| a.f32()).filter(|v| !v.is_empty() && v.len().is_multiple_of(row));
            values.ok_or_else(|| VoiceError::Model(format!("{} is not the table it should be", path.display())))
        };
        let prior = table(&spec.prior, 2 * spec::FEATURE)?.into();
        let speakers = table(&spec.speakers, VOICE)?.as_chunks::<VOICE>().0.iter().map(|v| Arc::from(&v[..])).collect();
        Ok(Self { runtime, spec, prior, speakers })
    }

    pub fn spec(&self) -> &Spec {
        &self.spec
    }
    /// The vector of a row of the speaker table, the content of [`crate::VoiceData::vectors`].
    pub fn speaker(&self, row: usize) -> Option<&Arc<[f32]>> {
        self.speakers.get(row)
    }

    /// Opens all networks for a quality, compiling them for the graphics processor where the data asks for it.
    /// That can take minutes the first time; until it is done, [`Rvc::live`] uses the processor instead. An
    /// error here says why a network will stay on the processor.
    pub fn compile(&self, q: Quality) -> Result<()> {
        let s = self.spec.setting(q);
        for r in [Role::Front, Role::Content, Role::Pitch, Role::Latent, Role::Decoder] {
            let (g, shape) = (self.spec.graph(r), self.spec.shape(r, &s));
            if !self.runtime.is_compiled(g, &shape) {
                self.runtime.graph(FOLDER, g, &shape)?;
            }
        }
        Ok(())
    }

    pub fn live(&self, q: Quality) -> Result<RvcLive> {
        self.live_with(self.spec.setting(q), Threshold::Automatic, Noise::new(1))
    }
    /// See [`crate::Studio::live_larger`].
    pub fn live_larger(&self, q: Quality, step: usize) -> Result<Option<RvcLive>> {
        self.spec.larger(q, step).map(|s| self.live_with(s, Threshold::Automatic, Noise::new(1))).transpose()
    }
    /// An engine with chosen sizes, a chosen gate, and the noise it is given (`None`: its own).
    /// For measuring; `noise` lists the values in the order the engine asks for them.
    pub fn live_for_test(&self, s: Setting, gate: Threshold, noise: Option<Vec<f32>>) -> Result<RvcLive> {
        self.live_with(s, gate, noise.map_or_else(|| Noise::new(1), |values| Noise::Recorded { values, at: 0 }))
    }

    fn live_with(&self, s: Setting, gate: Threshold, noise: Noise) -> Result<RvcLive> {
        s.check()?;
        let mut devices = Vec::new();
        let mut open = |r| -> Result<Graph> {
            let (graph, device) = self.graph(r, &s)?;
            devices.push((r, device));
            Ok(graph)
        };
        let mut listener = Listener::new(s, open(Role::Front)?, open(Role::Content)?, open(Role::Pitch)?, self.prior.clone(), self.runtime.on_thread)?;
        let mut speaker = Speaker::new(s, open(Role::Latent)?, open(Role::Decoder)?, noise, gate);
        let stages: Vec<(&str, stage::Work<Job>)> = vec![("voice-listen", Box::new(move |j| listener.run(j))), ("voice-speak", Box::new(move |j| speaker.run(j)))];
        Ok(RvcLive {
            chain: Chain::new(self.runtime.on_thread, stages)?,
            controls: Controls::default(),
            restart: true,
            ready: (0..=s.pipeline as usize).map(|_| Job::new(&s)).collect(),
            under_way: 0,
            times: Times::default(),
            threshold: 0.0,
            devices,
            s,
        })
    }

    /// On the device the data asks for if that works and is compiled, otherwise on the processor.
    fn graph(&self, r: Role, s: &Setting) -> Result<(Graph, Device)> {
        let (g, shape) = (self.spec.graph(r), self.spec.shape(r, s));
        if g.device != Device::Cpu && self.runtime.is_compiled(g, &shape) && let Ok(graph) = self.runtime.graph(FOLDER, g, &shape) {
            return Ok((graph, g.device));
        }
        let on_cpu = GraphSpec { device: Device::Cpu, ..g.clone() };
        Ok((self.runtime.graph(FOLDER, &on_cpu, &shape)?, Device::Cpu))
    }
}

pub struct RvcLive {
    s: Setting,
    chain: Chain<Job>,
    controls: Controls,
    /// The next block starts a new stream.
    restart: bool,
    /// Jobs that nobody works on.
    ready: Vec<Job>,
    under_way: usize,
    times: Times,
    threshold: f32,
    devices: Vec<(Role, Device)>,
}

impl RvcLive {
    pub fn setting(&self) -> &Setting {
        &self.s
    }
    /// Where the networks really run.
    pub fn devices(&self) -> &[(Role, Device)] {
        &self.devices
    }
    /// Of the last finished block.
    pub fn times(&self) -> Times {
        self.times
    }
    /// Input level in dBFS below which the output is faded out.
    pub fn gate_threshold(&self) -> f32 {
        self.threshold
    }

    fn convert(&mut self, input: &[f32], output: &mut [f32]) -> Result<()> {
        let mut job = self.ready.pop().ok_or_else(|| VoiceError::Internal("no free block".into()))?;
        // One broken sample would stay in the networks' memory for good.
        job.input.iter_mut().zip(input).for_each(|(y, x)| *y = if x.is_finite() { *x } else { 0.0 });
        job.controls = self.controls;
        job.restart = std::mem::take(&mut self.restart);
        job.started = Instant::now();
        self.chain.start(job)?;
        self.under_way += 1;
        if self.under_way > self.s.pipeline as usize {
            let job = self.collect()?;
            output.copy_from_slice(&job.output);
            (self.times, self.threshold) = (job.times, job.threshold);
            self.ready.push(job);
        }
        Ok(())
    }

    fn collect(&mut self) -> Result<Job> {
        let job = self.chain.finish()?;
        self.under_way -= 1;
        Ok(job)
    }
}

impl LiveEngine for RvcLive {
    fn block(&self) -> usize {
        self.s.samples()
    }
    fn latency(&self) -> usize {
        self.s.latency()
    }

    /// Runs until three blocks in a row take about as long as the fastest one.
    fn warm_up(&mut self) -> Result<()> {
        let (mut output, mut steady, mut best) = (vec![0.0; self.block()], 0, f32::MAX);
        // Pulses at 140 Hz: voiced, so nothing takes a shortcut.
        let input: Vec<f32> = (0..self.block()).map(|i| if i % 343 == 0 { 0.5 } else { 0.0 }).collect();
        for _ in 0..20 {
            self.convert(&input, &mut output)?;
            let t = self.times.whole;
            steady = if t > 0.0 && t < 1.25 * best { steady + 1 } else { 0 };
            best = if t > 0.0 { best.min(t) } else { best };
            if steady == 3 {
                break;
            }
        }
        self.reset();
        Ok(())
    }

    fn set_voice(&mut self, voice: &Arc<Voice>) -> Result<()> {
        self.controls.voice.copy_from_slice(vector(voice)?);
        Ok(())
    }
    fn set_params(&mut self, p: Params) {
        self.controls.melody = Melody::of(p);
    }

    /// Panics if a thread of the engine has stopped, because then only a new engine helps.
    fn process(&mut self, input: &[f32], output: &mut [f32]) {
        if let Err(e) = self.convert(input, output) {
            panic!("{e}");
        }
    }

    fn reset(&mut self) {
        // What is still under way belongs to the old stream.
        while self.under_way > 0 {
            match self.collect() {
                Ok(job) => self.ready.push(job),
                Err(_) => return,
            }
        }
        self.restart = true;
    }
}

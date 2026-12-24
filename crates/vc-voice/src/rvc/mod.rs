//! The live engine: RVC v2 with a table of speakers, in the form that computes little again. `docs/engines/rvc.md`
//! and `docs/engines/speed.md` describe every step and why it is there.
//!
//! [`Rvc`] is the model folder, [`Plan`] says how to run it, [`RvcLive`] is a running engine, and [`tune`] finds the
//! plans that suit a computer.

mod approved;
mod controls;
mod dsp;
mod gate;
mod listen;
mod live;
mod npy;
mod speak;
pub mod spec;
mod stage;
#[cfg(test)]
mod tests;
pub mod tune;

pub use dsp::Noise;
pub use gate::Threshold;
pub use live::{Format, Meeting, RvcLive, Times};
pub use spec::{Networks, Spec};

use crate::{
    PitchRange, Quality, Result, Voice, VoiceData, VoiceError, VoiceInfo,
    runtime::{Graph, GraphSpec, ModelFile, Runtime, Shape},
};
use approved::Approved;
use controls::Controls;
use listen::{Content, Listener, Nets, Quiet};
use serde::{Deserialize, Serialize};
use speak::{Body, Speaker};
use spec::{Role, VOICE};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering::Relaxed},
};

/// Value of [`crate::VoiceData::engine`] for voices of this engine: one vector of 256 numbers.
pub const ENGINE: &str = "rvc";
/// Folder below [`crate::runtime::Places::models`].
const FOLDER: &str = "rvc";
/// The same for the networks that the user approved first. They are optional.
const APPROVED: &str = "rvc-approved";

/// The live vector of a voice, if it belongs to this engine.
fn vector_of(v: &Voice) -> Option<&[f32]> {
    v.data.vectors.first().map(|x| &**x).filter(|x| v.data.engine == ENGINE && x.len() == VOICE && x.iter().all(|x| x.is_finite()))
}
fn vector(v: &Voice) -> Result<&[f32]> {
    vector_of(v).ok_or_else(|| VoiceError::Unsupported(v.info.name.clone()))
}

/// A voice between others, as [`crate::Studio::blend`] wants it: the weighted mean of the vectors, and in
/// `info.pitch` the geometric mean of the pitches.
pub fn blend(parts: &[(Arc<Voice>, f32)], mut info: VoiceInfo) -> Result<Voice> {
    let sum: f32 = parts.iter().map(|p| p.1).sum();
    if !parts.iter().all(|p| p.1 >= 0.0) || !(sum > 0.0 && sum.is_finite()) {
        return Err(VoiceError::Unsupported("nothing to blend".into()));
    }
    // What has no weight has no say, not even about a pitch that nobody knows.
    let parts: Vec<_> = parts.iter().filter(|p| p.1 > 0.0).collect();
    let mut mean = vec![0.0; VOICE];
    for (v, weight) in &parts {
        mean.iter_mut().zip(vector(v)?).for_each(|(m, x)| *m += x * weight / sum);
    }
    let pitch = |f: fn(&PitchRange) -> f32| parts.iter().map(|(v, w)| f(&v.info.pitch).ln() * w / sum).sum::<f32>().exp();
    info.pitch = PitchRange { low: pitch(|p| p.low), median: pitch(|p| p.median), high: pitch(|p| p.high) };
    Ok(Voice { info, data: VoiceData { engine: ENGINE.into(), vectors: vec![mean.into()] } })
}

/// How to run the engine on a computer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub networks: Networks,
    /// A name in [`Spec::sizes`].
    pub size: String,
    /// Processor threads per network.
    pub threads: usize,
    /// Frames of 10 ms from the end of a block until its result is played.
    pub wait: usize,
}

/// Everything that only measuring and testing need to change.
pub struct Options {
    pub gate: Threshold,
    /// Silence unless somebody speaks, see [`crate::LiveEngine::pitched`]. Off only for comparisons.
    pub guard: bool,
    pub noise: Noise,
    pub patient: bool,
    /// A patient engine computes at the priority of the live voice, because somebody waits.
    pub hurry: bool,
    /// Frames that a change of the controls takes, instead of what the data says.
    pub glide: Option<usize>,
}

impl Default for Options {
    fn default() -> Self {
        Self { gate: Threshold::Automatic, guard: true, noise: Noise::new(1), patient: false, hurry: false, glide: None }
    }
}

/// The model folder: builds engines and knows the speakers.
pub struct Rvc {
    runtime: Arc<Runtime>,
    folder: &'static str,
    spec: Spec,
    prior: Arc<[f32]>,
    speakers: Vec<Arc<[f32]>>,
    quiet: Quiet,
    approved: Option<Approved>,
    /// The user's own speech at 48 kHz, for new engines.
    speech: Mutex<Option<Arc<[f32]>>>,
    /// The graphics processor gave an error or broken sound while somebody spoke.
    graphics_failed: Arc<AtomicBool>,
}

fn read(runtime: &Runtime, folder: &str, f: &ModelFile) -> Result<Vec<u8>> {
    let path = runtime.verified(folder, f)?;
    std::fs::read(&path).map_err(|e| VoiceError::Model(format!("{}: {e}", path.display())))
}

/// A table of rows with `row` numbers each.
fn table(runtime: &Runtime, folder: &str, f: &ModelFile, row: usize) -> Result<Vec<f32>> {
    let bytes = read(runtime, folder, f)?;
    let values = npy::parse(&bytes).and_then(|a| a.f32()).filter(|v| !v.is_empty() && v.len().is_multiple_of(row));
    values.ok_or_else(|| not_what_it_should_be(f))
}

fn not_what_it_should_be(f: &ModelFile) -> VoiceError {
    VoiceError::Model(format!("{} is not the file it should be", f.file))
}

impl Rvc {
    pub fn open(runtime: Arc<Runtime>) -> Result<Self> {
        let approved = runtime.models().join(APPROVED).is_dir().then(|| Approved::open(runtime.clone(), APPROVED)).transpose()?;
        let spec = Spec::of_folder(&runtime.models().join(FOLDER))?;
        Self::with(runtime, FOLDER, spec, approved)
    }

    fn with(runtime: Arc<Runtime>, folder: &'static str, spec: Spec, approved: Option<Approved>) -> Result<Self> {
        runtime.verified(folder, &spec.weights)?;
        let prior = table(&runtime, folder, &spec.prior, 2 * spec::FEATURE)?.into();
        let speakers = table(&runtime, folder, &spec.speakers, VOICE)?.as_chunks::<VOICE>().0.iter().map(|v| Arc::from(&v[..])).collect();
        let quiet = quiet(&read(&runtime, folder, &spec.quiet)?).ok_or_else(|| not_what_it_should_be(&spec.quiet))?;
        Ok(Self { runtime, folder, spec, prior, speakers, quiet, approved, speech: Mutex::default(), graphics_failed: Arc::default() })
    }

    pub fn spec(&self) -> &Spec {
        &self.spec
    }
    pub fn runtime(&self) -> &Arc<Runtime> {
        &self.runtime
    }
    /// The vector of a row of the speaker table, the content of [`crate::VoiceData::vectors`].
    pub fn speaker(&self, row: usize) -> Option<&Arc<[f32]>> {
        self.speakers.get(row)
    }
    pub fn graphics_failed(&self) -> bool {
        self.graphics_failed.load(Relaxed)
    }
    pub fn distrust_graphics(&self) {
        self.graphics_failed.store(true, Relaxed);
    }
    pub fn has_approved(&self) -> bool {
        self.approved.is_some()
    }

    /// The middle pitch of the voiced parts of a recording at 48 kHz, in Hz.
    pub fn median_pitch(&self, x: &[f32]) -> Result<Option<f32>> {
        let size = &self.spec.best[0];
        let (frames, mut hz) = (self.spec.sizes[size].pitch, Vec::new());
        let mut net = self.graph(Role::Pitch, &Plan { networks: Networks::Plain, size: size.clone(), threads: 1, wait: 0 })?;
        let x: Vec<f32> = x.iter().map(|x| crate::sane(*x, 1.0)).collect();
        let mut low = vec![0.0; x.len() / 3];
        dsp::Decimator::new(3 * low.len()).push(&x[..3 * low.len()], &mut low);
        let (mut spectrum, mut found) = (dsp::LogMel::new(dsp::Scale::Slaney), vec![0.0; frames]);
        for x in low.chunks_exact(dsp::LogMel::samples(frames)) {
            let rms = (x.iter().map(|x| x * x).sum::<f32>() / x.len() as f32).sqrt();
            spectrum.run(x, rms * listen::NOISE_FLOOR, net.input(0));
            net.run()?;
            dsp::decode_fcpe(net.output(0), &mut found);
            // The first and last frames of a window are poor.
            hz.extend(found[3..frames - 1].iter().filter(|hz| **hz > 0.0));
        }
        hz.sort_by(f32::total_cmp);
        // Less than a third of a second says nothing.
        Ok((hz.len() > 30).then(|| hz[hz.len() / 2]))
    }

    /// The user's own clean speech at 48 kHz, 3 to 5 s of it. Engines hear it once in [`crate::LiveEngine::warm_up`]: then
    /// their first seconds are as good as the rest.
    pub fn know_speaker(&self, speech: &[f32]) {
        // The end counts most, and every second costs time.
        let from = speech.len().saturating_sub(5 * 48_000);
        *self.speech.lock().unwrap_or_else(|e| e.into_inner()) = (speech.len() >= 48_000).then(|| speech[from..].into());
    }

    fn graph(&self, r: Role, p: &Plan) -> Result<Graph> {
        let (g, shape) = self.spec.graph(r, &p.size, p.networks, p.threads)?;
        self.runtime.graph(self.folder, &g, &shape)
    }

    /// Whether [`Rvc::live`] would first compile networks for the graphics processor, which can take a minute.
    pub fn is_compiled(&self, p: &Plan) -> bool {
        let whole = |(g, s): (GraphSpec, Shape)| self.runtime.is_compiled(self.folder, &g, &s);
        p.networks != Networks::Graphics || self.spec.graph(Role::Whole, &p.size, p.networks, 1).is_ok_and(whole)
    }

    pub fn live(&self, p: &Plan) -> Result<RvcLive> {
        self.live_with(p, Options::default())
    }

    pub fn live_with(&self, p: &Plan, o: Options) -> Result<RvcLive> {
        let speech = self.speech.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let meeting = Meeting { wait: if o.patient { p.wait } else { p.wait.max(1) }, patient: o.patient };
        // Something like a voice, until the user's choice is known.
        let mut controls = Controls::default();
        let count = self.speakers.len() as f32;
        self.speakers.iter().for_each(|s| controls.voice.iter_mut().zip(&**s).for_each(|(y, x)| *y += x / count));

        if p.networks == Networks::Approved {
            let nets = self.approved.as_ref().ok_or_else(|| VoiceError::Model(format!("the folder {APPROVED} is missing")))?;
            let guarded = o.guard;
            let mut engine = nets.live(&p.size, meeting, o, controls)?;
            engine.guarded = guarded;
            return Ok(engine);
        }
        let s = self.spec.size(&p.size)?;
        let mut spec = self.spec.clone();
        spec.glide = o.glide.unwrap_or(spec.glide);
        let on_graphics = p.networks == Networks::Graphics;
        let content = if on_graphics { None } else { Some(Content::new(self.graph(Role::Content, p)?, &s, &self.quiet)) };
        let nets = Nets { front: self.graph(Role::Front, p)?, pitch: self.graph(Role::Pitch, p)?, content };
        let body = if on_graphics { Body { first: self.graph(Role::Whole, p)?, decoder: None } } else { Body { first: self.graph(Role::Latent, p)?, decoder: Some(self.graph(Role::Decoder, p)?) } };
        let silence = match o.gate {
            Threshold::Fixed(db) => db,
            Threshold::Automatic => gate::LOWEST,
        };
        let mut listener = Listener::new(s, &spec, nets, &self.quiet, &self.prior, silence);
        let mut speaker = Speaker::new(s, &spec, body, &self.quiet, o.noise, o.gate);
        let failed = self.graphics_failed.clone();
        let speak = move |j: &mut live::Job| speaker.run(j).inspect_err(|_| failed.store(on_graphics | failed.load(Relaxed), Relaxed));
        let stages: Vec<(&str, stage::Work<live::Job>)> = vec![("voice-listen", Box::new(move |j| listener.run(j))), ("voice-speak", Box::new(speak))];
        let said = if on_graphics { (spec::REACH + s.second + s.silent) * spec::FEATURE } else { (s.second + s.silent) * spec::CONTENT };
        let format = Format { block: s.block, look: s.look, said, hz: s.remembered() };
        let device = |on| if on { crate::runtime::Device::Gpu } else { crate::runtime::Device::Cpu };
        let devices = vec![("pitch", device(false)), ("voice", device(on_graphics))];
        // A recording can wait: at the priority of the live voice it would slow the whole computer down.
        let on_thread: fn() = if meeting.patient && !o.hurry { || {} } else { self.runtime.on_thread };
        let mut engine = RvcLive::new(format, meeting, on_thread, stages, devices, controls, speech)?;
        engine.guarded = o.guard;
        engine.device_failed = on_graphics.then(|| self.graphics_failed.clone());
        Ok(engine)
    }

    /// A plan that needs no measurement, for the time before the start-up test. A stutter in the first minute is worse
    /// than 30 ms more delay: beside a game editor and other programs, 99 of 100 blocks took less than 75 ms on an M5,
    /// whatever their length, and 36 ms when it was quiet.
    pub fn guess(&self, q: Quality) -> Plan {
        let size = |i: usize| self.spec.sizes_for(q)[i.min(self.spec.sizes_for(q).len() - 1)].clone();
        if crate::runtime::has_matrix_unit() {
            return Plan { networks: Networks::Matrix, size: size(0), threads: 1, wait: 8 };
        }
        let last = size(usize::MAX);
        let wait = 2 * self.spec.sizes[&last].block;
        Plan { networks: Networks::Eight, size: last, threads: tune::threads(), wait }
    }
}

/// Reads `quiet.npz`.
fn quiet(file: &[u8]) -> Option<Quiet> {
    let all = npy::unpack(file)?;
    let get = |k: &str| all.get(k)?.f32();
    let states = (0..).map_while(|i| all.get(&format!("s{i}"))).map(|a| Some((a.shape.clone(), a.f32()?))).collect::<Option<_>>()?;
    Some(Quiet { feats: get("feats")?, phone: get("phone")?, kv: get("kv")?, text: get("text")?, flow: get("ctx")?, states })
}

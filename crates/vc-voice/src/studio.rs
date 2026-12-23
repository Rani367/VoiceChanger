//! Everything this crate can do, joined: the voices that come with the program, the live engine, the file engine,
//! cloning and blending.

use crate::{
    Converted, FileEngine, LiveEngine, Params, Quality, Result, Studio, Voice, VoiceError, VoiceId, VoiceInfo,
    chatterbox::{FileVoice, Files, resample, SHARP},
    library::Library,
    runtime::{Places, Runtime},
    rvc::{self, Networks, Options, Plan, Rvc},
};
use std::{
    borrow::Cow,
    ops::ControlFlow,
    sync::{Arc, Mutex, MutexGuard},
};

pub struct NeuralStudio {
    rvc: Arc<Rvc>,
    files: Arc<Files>,
    voices: Arc<[Arc<Voice>]>,
    /// What the start-up test found.
    tuning: Mutex<Option<rvc::tune::Tuning>>,
}

impl NeuralStudio {
    /// Checks the model folder. `on_thread` runs first on every thread that computes and raises its priority.
    pub fn open(places: Places, on_thread: fn()) -> Result<Self> {
        let runtime = Runtime::open(places, on_thread)?;
        let (rvc, files) = (Arc::new(Rvc::open(runtime.clone())?), Arc::new(Files::open(runtime)?));
        let library = Library::built_in();
        let live = library.voices(|row| rvc.speaker(row).cloned())?;
        let join = |(e, v): (&crate::library::Entry, Arc<Voice>)| {
            let file = files.library().voice(&e.parts).ok_or_else(|| VoiceError::Model(format!("the file engine does not know {}", v.info.name)))?;
            Ok(Arc::new(Voice { info: v.info.clone(), data: file.join(v.data.vectors[0].clone()) }))
        };
        let voices = library.entries.iter().zip(live).map(join).collect::<Result<_>>()?;
        Ok(Self { tuning: Mutex::new(rvc.tuning()), rvc, files, voices })
    }

    pub fn rvc(&self) -> &Arc<Rvc> {
        &self.rvc
    }
    pub fn files(&self) -> &Arc<Files> {
        &self.files
    }

    /// How a quality runs on this computer: as the start-up test found, or a careful guess before that.
    pub fn plan(&self, q: Quality) -> Plan {
        let plan = self.tuning().as_ref().and_then(|t| t.plan(q)).cloned().unwrap_or_else(|| self.rvc.guess(q));
        // If the graphics processor failed, everything runs on the processor until the next start.
        if self.works(&plan) { plan } else { self.on_processor(q) }
    }

    fn on_processor(&self, q: Quality) -> Plan {
        self.tuning().as_ref().and_then(|t| t.processor.clone()).unwrap_or_else(|| self.rvc.guess(q))
    }

    fn tuning(&self) -> MutexGuard<'_, Option<rvc::tune::Tuning>> {
        self.tuning.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn works(&self, p: &Plan) -> bool {
        p.networks != Networks::Graphics || (self.rvc.is_compiled(p) && !self.rvc.graphics_failed())
    }

    /// The engine of a step. It can go to every other step that runs the same networks with another delay.
    fn open_step(&self, q: Quality, step: usize) -> Result<Option<rvc::RvcLive>> {
        let steps = self.rvc.steps(&self.plan(q));
        let Some(p) = steps.get(step) else { return Ok(None) };
        let mut engine = match self.rvc.live(p) {
            // The plans are other ones from now on.
            Err(_) if p.networks == Networks::Graphics => {
                self.rvc.distrust_graphics();
                return self.rvc.live(&self.plan(q)).map(Some);
            }
            engine => engine?,
        };
        engine.may_wait(steps.iter().map(|s| (Plan { wait: p.wait, ..s.clone() } == *p).then_some(s.wait)).collect());
        Ok(Some(engine))
    }
}

impl Studio for NeuralStudio {
    fn voices(&self) -> Arc<[Arc<Voice>]> {
        self.voices.clone()
    }
    fn starters(&self) -> Vec<VoiceId> {
        Library::built_in().starters().cloned().collect()
    }

    fn live(&self, q: Quality) -> Result<Box<dyn LiveEngine>> {
        let engine = self.open_step(q, 0)?.ok_or_else(|| VoiceError::Internal("no plan for this quality".into()))?;
        Ok(Box::new(engine))
    }
    fn live_larger(&self, q: Quality, step: usize) -> Result<Option<Box<dyn LiveEngine>>> {
        Ok(self.open_step(q, step)?.map(|e| Box::new(e) as Box<dyn LiveEngine>))
    }

    fn tune(&self, progress: &mut dyn FnMut(f32) -> ControlFlow<()>) -> Result<Option<[f32; 3]>> {
        let found = self.rvc.tune(progress)?;
        let loads = found.loads;
        // Files wait for nobody, so a failure here only makes them slower. Somebody who speaks by now comes first. Without
        // anything to do there is no progress either: the caller takes it for news.
        if !self.files.is_ready() && progress(0.97).is_continue() {
            let _ = self.files.compile();
        }
        *self.tuning() = Some(found);
        Ok(Some(loads))
    }
    fn tune_again(&self, progress: &mut dyn FnMut(f32) -> ControlFlow<()>) -> Result<Option<[f32; 3]>> {
        let found = self.rvc.tune_again(progress)?;
        let loads = found.loads;
        *self.tuning() = Some(found);
        Ok(Some(loads))
    }
    fn know_speaker(&self, speech: &[f32]) {
        self.rvc.know_speaker(speech);
    }

    fn file(&self) -> Result<Box<dyn FileEngine>> {
        Ok(Box::new(self.files.engine()?))
    }
    fn file_as_live(&self) -> Result<Box<dyn FileEngine>> {
        // The longest look ahead, because nobody waits for it. One block of waiting, so that both threads of the engine
        // have work: that takes a quarter less time and gives the same sound.
        let spec = self.rvc.spec();
        let size = spec.best.last().cloned().unwrap_or_default();
        let wait = spec.sizes.get(&size).map_or(0, |s| s.block);
        let largest = |p: Plan| Plan { size: size.clone(), wait, ..p };
        let plan = largest(self.plan(Quality::Best));
        // The approved networks have no such size, and nobody should wait for a compiler here.
        let plan = if plan.networks != Networks::Approved && self.works(&plan) { plan } else { largest(self.on_processor(Quality::Best)) };
        Ok(Box::new(LiveOnFile { rvc: self.rvc.clone(), plan, last: None, hurry: false }))
    }

    fn clone_voice(&self, audio: &[f32], rate: u32, info: VoiceInfo) -> Result<Voice> {
        self.files.clone_voice(audio, rate, info, |_| Ok(()))
    }
    fn clone_voice_while(&self, audio: &[f32], rate: u32, info: VoiceInfo, progress: &mut dyn FnMut(f32) -> ControlFlow<()>) -> Result<Voice> {
        self.files.clone_voice(audio, rate, info, |p| if progress(p).is_break() { Err(VoiceError::Cancelled) } else { Ok(()) })
    }

    fn blend(&self, parts: &[(Arc<Voice>, f32)], info: VoiceInfo) -> Result<Voice> {
        let mut voice = rvc::blend(parts, info)?;
        let files = parts.iter().filter(|p| p.1 > 0.0).map(|(v, w)| Ok((FileVoice::of(v)?, *w))).collect::<Result<Vec<_>>>()?;
        let file = FileVoice::blend(&files).ok_or_else(|| VoiceError::Unsupported("nothing to blend".into()))?;
        voice.data = file.join(voice.data.vectors[0].clone());
        Ok(voice)
    }
}

/// The live engine on a recording, without hurry.
struct LiveOnFile {
    rvc: Arc<Rvc>,
    plan: Plan,
    /// The one that made the last recording. Every recording gets a new engine, because an old one remembers its
    /// speaker, but as long as one lives its networks stay open for the next: otherwise that takes 1.5 s.
    last: Option<rvc::RvcLive>,
    hurry: bool,
}

impl FileEngine for LiveOnFile {
    fn warm_up(&mut self) -> Result<()> {
        if self.last.is_none() {
            let mut engine = self.rvc.live_with(&self.plan, Options { patient: true, ..Options::default() })?;
            // The first block takes much longer than the others.
            engine.prime(&vec![0.0; 24_000])?;
            self.last = Some(engine);
        }
        Ok(())
    }
    fn hurry(&mut self, on: bool) {
        self.hurry = on;
    }
    fn convert(&mut self, audio: &[f32], rate: u32, voice: &Voice, params: Params, progress: &mut dyn FnMut(f32) -> ControlFlow<()>) -> Result<Converted> {
        if rate == 0 {
            return Err(VoiceError::Recording("The recording has no sample rate.".into()));
        }
        if progress(0.0).is_break() {
            return Err(VoiceError::Cancelled);
        }
        // An hour is 700 MB, so it is not copied without need.
        let x = if rate == 48_000 { Cow::Borrowed(audio) } else { Cow::Owned(resample(audio, rate, 48_000, SHARP)) };
        let mut engine = self.rvc.live_with(&self.plan, Options { patient: true, hurry: self.hurry, ..Options::default() })?;
        self.last = None;
        // Also while it hears the start of the recording.
        engine.hurry();
        engine.set_voice(&Arc::new(voice.clone()))?;
        engine.set_params(params);
        // What the engine learns from the first seconds serves them as well. Five instead of three sound the same to the scorers.
        let start = &x[..x.len().min(3 * 48_000)];
        let heard = start.len() as f32 / (start.len() + x.len()).max(1) as f32;
        if !engine.prime_while(start, |p| progress(heard * p).is_continue())? {
            return Err(VoiceError::Cancelled);
        }
        let y = engine.convert_all(&x, |p| progress(heard + (1.0 - heard) * p).is_continue()).ok_or(VoiceError::Cancelled)?;
        self.last = Some(engine);
        Ok(Converted { audio: y, rate: 48_000 })
    }
}

//! Converts a whole recording at the best quality: the same steps as the live graph, without hurry.

use crate::{
    chain::{self, Cleanup, Colour},
    codec::Audio,
    jobs::{Job, JobError},
    level::{RATE, to_loudness},
    melody, pitch,
    state::{Sound, Way},
    turns::Turns,
};
use std::{
    ops::ControlFlow,
    sync::{Arc, Mutex, MutexGuard},
};
use vc_dsp::{
    level::{DeEsser, FILE_LUFS},
    resample::convert,
};
use vc_voice::{FileEngine, Params, PitchRange, Studio, Voice};

const BLOCK: usize = 4800;

/// Engines for files that are not in use, at most one of each kind: opening one takes as long as converting a
/// sentence, but the natural one fills two gigabytes. And whose turn it is to compute.
#[derive(Clone, Default)]
pub struct Pool {
    idle: Arc<Mutex<Idle>>,
    pub turns: Turns,
}

type Idle = Vec<(Way, Box<dyn FileEngine>)>;

impl Pool {
    fn idle(&self) -> MutexGuard<'_, Idle> {
        self.idle.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Takes out an engine that nobody uses. Dropping it gives its memory back.
    pub fn free(&self, way: Way) -> Option<Box<dyn FileEngine>> {
        let mut l = self.idle();
        l.iter().position(|(w, _)| *w == way).map(|i| l.swap_remove(i).1)
    }
    fn take(&self, way: Way, studio: &dyn Studio) -> Result<Box<dyn FileEngine>, JobError> {
        Ok(match (self.free(way), way) {
            (Some(e), _) => e,
            (None, Way::Natural) => studio.file()?,
            (None, Way::AsLive) => studio.file_as_live()?,
        })
    }
    /// Opens an engine before it is needed. A conversion that comes meanwhile waits for it instead of opening another.
    pub fn prepare(&self, way: Way, studio: &dyn Studio, job: &Job) -> Result<(), JobError> {
        let _turn = self.turns.wait(true, job).ok_or(JobError::Cancelled)?;
        let mut engine = self.take(way, studio)?;
        engine.warm_up()?;
        self.keep(way, engine);
        Ok(())
    }
    fn keep(&self, way: Way, engine: Box<dyn FileEngine>) {
        let mut l = self.idle();
        let extra = if l.iter().any(|(w, _)| *w == way) { Some(engine) } else { l.push((way, engine)); None };
        drop(l);
        // Freeing its memory can take a moment.
        drop(extra);
    }
    /// Frees the memory of all, which can take a moment.
    pub fn clear(&self) {
        let all = std::mem::take(&mut *self.idle());
        drop(all);
    }
}

/// Pitch and expression for a speaker, a voice and the user's adjustments.
pub fn params(speaker: Option<PitchRange>, voice: &Voice, sound: &Sound) -> Params {
    let auto = speaker.map_or(0.0, |p| pitch::shift(p, voice.info.pitch));
    Params { semitones: auto + sound.tuning.offset, expression: sound.tuning.expression }
}

/// What to make of a recording.
pub struct Order {
    pub voice: Arc<Voice>,
    pub sound: Sound,
    pub way: Way,
    pub cleanup: Cleanup,
    /// The pitch to assume when the recording is too short to tell.
    pub user: Option<PitchRange>,
    /// Somebody waits for this one, so it goes before the queue of files.
    pub first: bool,
    /// And no voice is live that needs the computer more.
    pub hurry: bool,
}

/// Returns mono audio at [`RATE`] with the length of the input.
pub fn render(studio: &dyn Studio, pool: &Pool, audio: &Audio, o: &Order, job: &Job) -> Result<Vec<f32>, JobError> {
    let mut turn = pool.turns.wait(o.first, job).ok_or(JobError::Cancelled)?;
    // Every step can take minutes for a long recording, so every step can be stopped, and lets others go first.
    let mut step = |from: f32, to: f32, p: f32| job.go_on(from + (to - from) * p) && turn.go_on(job);
    let on = |ok: bool| if ok { Ok(()) } else { Err(JobError::Cancelled) };
    let (voice, sound, tuning) = (&*o.voice, &o.sound, &o.sound.tuning);
    let mut x = convert(&audio.samples, audio.rate, RATE);
    let len = x.len();
    // The natural engine finds the voice's own pitch by itself.
    let params = match o.way {
        Way::Natural => Params::default(),
        Way::AsLive => params(pitch::while_on(&x, |p| step(0.05, 0.1, p)).or(o.user), voice, sound),
    };
    on(chain::run_while(&mut chain::clean(o.cleanup, 0.0, BLOCK), &mut x, BLOCK, |p| step(0.1, 0.3, p)))?;
    let mut progress = |p: f32| if step(0.3, 0.85, p) { ControlFlow::Continue(()) } else { ControlFlow::Break(()) };
    // After an error the engine may be in any state, so it is not used again.
    let mut engine = pool.take(o.way, studio)?;
    engine.hurry(o.hurry);
    let made = engine.convert(&x, RATE, voice, params, &mut progress)?;
    pool.keep(o.way, engine);
    let mut y = convert(&made.audio, made.rate, RATE);
    // Resampling back and forth may round to one sample more or less.
    y.resize(len, 0.0);
    if o.way == Way::Natural {
        on(melody::adjust(&mut y, tuning.offset, tuning.expression, |p| step(0.85, 0.9, p)))?;
    }
    on(chain::run_while(&mut Colour::new(tuning.shape, tuning.character.as_ref(), BLOCK), &mut y, BLOCK, |p| step(0.9, 0.95, p)))?;
    chain::run_all(&mut DeEsser::new(), &mut y, BLOCK);
    to_loudness(&mut y, FILE_LUFS);
    on(job.go_on(1.0))?;
    Ok(y)
}

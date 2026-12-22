//! Converts a whole recording at the best quality: the same steps as the live graph, without hurry.

use crate::{
    chain::{self, Cleanup, Colour},
    codec::Audio,
    jobs::{Job, JobError},
    level::{RATE, to_loudness},
    pitch,
    state::Sound,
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

/// Engines for files that are not in use. Loading one takes far longer than converting a sentence.
#[derive(Clone, Default)]
pub struct Pool(Arc<Mutex<Vec<Box<dyn FileEngine>>>>);

impl Pool {
    fn idle(&self) -> MutexGuard<'_, Vec<Box<dyn FileEngine>>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Has one ready before it is needed.
    pub fn warm(&self, studio: &dyn Studio) -> Result<(), JobError> {
        let e = studio.file()?;
        self.idle().push(e);
        Ok(())
    }
    pub fn is_empty(&self) -> bool {
        self.idle().is_empty()
    }
    /// Frees their memory, which can take a moment.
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

/// Returns mono audio at [`RATE`] with the length of the input. `user` is the pitch to assume when
/// the recording is too short to tell.
#[allow(clippy::too_many_arguments)]
pub fn render(studio: &dyn Studio, pool: &Pool, audio: &Audio, voice: &Voice, sound: &Sound, cleanup: Cleanup, user: Option<PitchRange>, job: &Job) -> Result<Vec<f32>, JobError> {
    let mut x = convert(&audio.samples, audio.rate, RATE);
    let len = x.len();
    let speaker = pitch::of(&x).or(user);
    chain::run_all(&mut chain::clean(cleanup, 0.0, BLOCK), &mut x, BLOCK);
    let mut progress = |p: f32| if job.go_on(0.05 + 0.9 * p) { ControlFlow::Continue(()) } else { ControlFlow::Break(()) };
    let spare = pool.idle().pop();
    let mut engine = spare.map_or_else(|| studio.file(), Ok)?;
    // After an error the engine may be in any state, so it is not used again.
    let made = engine.convert(&x, RATE, voice, params(speaker, voice, sound), &mut progress)?;
    pool.idle().push(engine);
    let mut y = convert(&made.audio, made.rate, RATE);
    // Resampling back and forth may round to one sample more or less.
    y.resize(len, 0.0);
    chain::run_all(&mut Colour::new(sound.tuning.shape, sound.tuning.character.as_ref(), BLOCK), &mut y, BLOCK);
    chain::run_all(&mut DeEsser::new(), &mut y, BLOCK);
    to_loudness(&mut y, FILE_LUFS);
    if !job.go_on(1.0) {
        return Err(JobError::Cancelled);
    }
    Ok(y)
}

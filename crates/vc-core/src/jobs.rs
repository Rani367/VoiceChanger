//! Slow work on its own threads. Results come back to the control thread as closures.

use crate::{app::App, codec::FileError, handle::Msg};
use std::{
    fmt,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering::*},
    },
};
use vc_voice::VoiceError;

#[derive(Clone, Debug, PartialEq)]
pub enum JobError {
    Cancelled,
    Voice(VoiceError),
    File(FileError),
    /// A bug. The app goes on without the result.
    Crashed,
}

impl From<VoiceError> for JobError {
    fn from(e: VoiceError) -> Self {
        if e == VoiceError::Cancelled { Self::Cancelled } else { Self::Voice(e) }
    }
}
impl From<FileError> for JobError {
    fn from(e: FileError) -> Self {
        if e == FileError::Cancelled { Self::Cancelled } else { Self::File(e) }
    }
}
impl From<std::io::Error> for JobError {
    fn from(e: std::io::Error) -> Self {
        Self::File(e.into())
    }
}
impl fmt::Display for JobError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => write!(f, "Cancelled."),
            Self::Voice(e) => write!(f, "{e}"),
            Self::File(e) => write!(f, "{e}"),
            Self::Crashed => write!(f, "Something went wrong inside the app."),
        }
    }
}

/// The view from outside: progress and a way to stop.
#[derive(Clone, Default)]
pub(crate) struct Job {
    cancelled: Arc<AtomicBool>,
    progress: Arc<AtomicU32>,
}

impl Job {
    pub fn cancel(&self) {
        self.cancelled.store(true, Relaxed);
    }
    /// 0..1 in steps of a hundredth, so that watching it does not publish endless new states.
    pub fn progress(&self) -> f32 {
        self.progress.load(Relaxed) as f32 / 100.0
    }
    /// Called by the work. False: stop.
    pub fn go_on(&self, done: f32) -> bool {
        self.progress.store((done.clamp(0.0, 1.0) * 100.0) as u32, Relaxed);
        !self.cancelled.load(Relaxed)
    }
}

impl App {
    /// Runs `work` on a thread of its own, then `done` on the control thread.
    pub(crate) fn spawn<T: Send + 'static>(
        &mut self,
        name: &str,
        work: impl FnOnce(&Job) -> Result<T, JobError> + Send + 'static,
        done: impl FnOnce(&mut App, Result<T, JobError>) + Send + 'static,
    ) -> Job {
        let job = Job::default();
        let (inside, tx) = (job.clone(), self.tx.clone());
        self.running += 1;
        let body = move || {
            let result = catch_unwind(AssertUnwindSafe(|| work(&inside))).unwrap_or(Err(JobError::Crashed));
            // Nobody listens any more when the app is quitting.
            let _ = tx.send(Msg::Done(Box::new(move |app| {
                app.running -= 1;
                done(app, result);
            })));
        };
        if std::thread::Builder::new().name(name.into()).spawn(body).is_err() {
            // Out of threads: `done` went with the closure, so only the count can be repaired.
            self.running -= 1;
        }
        job
    }
}

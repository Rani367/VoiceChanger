//! Slow work on its own threads. Results come back to the control thread as closures.
//!
//! What changes files runs in order on one thread: a new name typed letter by letter must not end with
//! an older one, and nothing deleted may come back.

use crate::{app::App, codec::FileError, handle::Msg};
use std::{
    fmt,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering::*},
        mpsc::{Receiver, Sender, channel},
    },
    time::Duration,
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
        // People read why in plain words, see `Display`. What the engine said is for whoever repairs it.
        if let VoiceError::Model(why) | VoiceError::Internal(why) = &e {
            log::warn!("the voice engine: {why}");
        }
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
            Self::Voice(VoiceError::Model(_)) => write!(f, "The voice models are missing or damaged. Install the app again."),
            Self::Voice(VoiceError::Unsupported(_)) => write!(f, "This version of the app cannot speak with this voice."),
            Self::Voice(VoiceError::Internal(_)) => write!(f, "The voice engine stopped."),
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
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Relaxed)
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

/// Work ready to run on another thread.
pub type Work = Box<dyn FnOnce() + Send>;
/// Runs work: name, whether it must wait for all earlier work of this kind, and the work.
pub type Launch = Box<dyn Fn(&str, bool, Work) + Send>;

/// The way of the real app.
pub(crate) fn threads() -> Launch {
    let (in_order, queue) = channel::<Work>();
    // Without this thread nothing could be saved, and the app says so when it tries.
    let _ = std::thread::Builder::new().name("files".into()).spawn(move || queue.into_iter().for_each(|w| w()));
    Box::new(move |name, ordered, work| {
        if ordered {
            let _ = in_order.send(work);
            return;
        }
        let work = Arc::new(Mutex::new(Some(work)));
        let inside = work.clone();
        let take = |w: &Mutex<Option<Work>>| w.lock().unwrap_or_else(|e| e.into_inner()).take();
        let started = std::thread::Builder::new().name(name.into()).spawn(move || take(&inside).map(|w| w()));
        // Out of threads: it waits for its turn on the one there is.
        if started.is_err() && let Some(w) = take(&work) {
            let _ = in_order.send(w);
        }
    })
}

/// How a job ends when the app quits.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Kind {
    /// Is left alone.
    Loose,
    /// Is waited for.
    Kept,
    /// Is waited for, and runs after all earlier ones of this kind.
    InOrder,
}

/// Quitting waits this long for a slow disk.
const PATIENCE: Duration = Duration::from_secs(5);

/// Knows when the last job that has to finish is done: every one holds a copy of the sender.
pub(crate) struct Unfinished {
    token: Sender<()>,
    done: Receiver<()>,
}

impl Default for Unfinished {
    fn default() -> Self {
        let (token, done) = channel();
        Self { token, done }
    }
}

impl Unfinished {
    pub fn wait(self) {
        drop(self.token);
        let _ = self.done.recv_timeout(PATIENCE);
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
        self.start(name, Kind::Loose, work, done)
    }

    /// The same for work that changes files.
    pub(crate) fn store<T: Send + 'static>(
        &mut self,
        name: &str,
        work: impl FnOnce(&Job) -> Result<T, JobError> + Send + 'static,
        done: impl FnOnce(&mut App, Result<T, JobError>) + Send + 'static,
    ) {
        self.start(name, Kind::InOrder, work, done);
    }

    pub(crate) fn start<T: Send + 'static>(
        &mut self,
        name: &str,
        kind: Kind,
        work: impl FnOnce(&Job) -> Result<T, JobError> + Send + 'static,
        done: impl FnOnce(&mut App, Result<T, JobError>) + Send + 'static,
    ) -> Job {
        let job = Job::default();
        let (inside, tx) = (job.clone(), self.tx.clone());
        self.running += 1;
        let token = (kind != Kind::Loose).then(|| self.unfinished.token.clone());
        let body = move || {
            let result = catch_unwind(AssertUnwindSafe(|| work(&inside))).unwrap_or(Err(JobError::Crashed));
            drop(token);
            // Nobody listens any more when the app is quitting.
            let _ = tx.send(Msg::Done(Box::new(move |app| {
                app.running -= 1;
                done(app, result);
            })));
        };
        (self.launch)(name, kind == Kind::InOrder, Box::new(body));
        job
    }
}

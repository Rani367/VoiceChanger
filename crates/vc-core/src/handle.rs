//! The handle the user interface holds, and the control thread behind it.

use crate::{
    app::App,
    command::{Command, Fact},
    graph::Meters,
    jobs::{Launch, threads},
    notice::{Notice, Problem},
    state::State,
};
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread::JoinHandle,
    time::{Duration, SystemTime},
};
use vc_audio::Backend;
use vc_voice::Studio;

pub struct Config {
    pub backend: Arc<dyn Backend>,
    pub studio: Arc<dyn Studio>,
    /// Date and time, for naming takes.
    pub clock: Arc<dyn Fn() -> SystemTime + Send + Sync>,
    /// Folder for settings, takes, voices and sounds. Created if needed.
    pub data: PathBuf,
    /// Called on the control thread whenever [`Core::state`] has something new. Must return quickly.
    pub wake: Arc<dyn Fn() + Send + Sync>,
}

pub(crate) enum Msg {
    Command(Command),
    /// A job has finished.
    Done(Box<dyn FnOnce(&mut App) + Send>),
    Quit,
}

pub(crate) type Published = Arc<Mutex<Arc<State>>>;

/// The running application. Dropping it fades the sound out, closes the devices and saves. That waits for
/// files that are being written, at most five seconds.
pub struct Core {
    tx: Sender<Msg>,
    published: Published,
    meters: Arc<Meters>,
    sent: AtomicU64,
    thread: Option<JoinHandle<()>>,
}

/// Time between two looks at devices, streams and jobs, while sound flows and otherwise.
const BUSY: Duration = Duration::from_millis(20);
const IDLE: Duration = Duration::from_millis(200);

impl Core {
    /// Returns at once; everything happens on a new thread.
    pub fn start(cfg: Config) -> Self {
        Self::start_as(cfg, true)
    }

    /// The same for an app whose window is not shown yet, see [`Fact::InSight`].
    pub fn start_hidden(cfg: Config) -> Self {
        Self::start_as(cfg, false)
    }

    fn start_as(cfg: Config, in_sight: bool) -> Self {
        let wake = cfg.wake.clone();
        let (mut core, stepper) = Self::prepare(cfg, threads());
        let published = core.published.clone();
        let run = move || {
            let Stepper { start, rx } = stepper;
            let mut app = start();
            if !in_sight {
                app.receive(Msg::Command(Command::Tell(Fact::InSight(false))));
            }
            app.step();
            loop {
                match rx.recv_timeout(if app.busy() { BUSY } else { IDLE }) {
                    Ok(Msg::Quit) | Err(RecvTimeoutError::Disconnected) => break,
                    Ok(m) => app.receive(m),
                    Err(RecvTimeoutError::Timeout) => {}
                }
                // Take what has queued up, but not forever.
                for m in rx.try_iter().take(100).collect::<Vec<_>>() {
                    match m {
                        Msg::Quit => return app.quit(),
                        m => app.receive(m),
                    }
                }
                app.step();
            }
            app.quit();
        };
        // A bug in here has ended the sound, because everything was dropped. Say so.
        let body = move || {
            if catch_unwind(AssertUnwindSafe(run)).is_err() {
                let mut slot = published.lock().unwrap_or_else(|e| e.into_inner());
                *slot = Arc::new(slot.crashed());
                drop(slot);
                wake();
            }
        };
        core.thread = std::thread::Builder::new().name("vc-core".into()).spawn(body).ok();
        core
    }

    /// For tests with simulated time: nothing happens until [`Manual::step`].
    pub fn manual(cfg: Config) -> (Self, Manual) {
        Self::manual_with(cfg, threads())
    }

    /// The same, with jobs run by the test: in a chosen order, for example.
    pub fn manual_with(cfg: Config, jobs: Launch) -> (Self, Manual) {
        let (core, Stepper { start, rx }) = Self::prepare(cfg, jobs);
        (core, Manual { app: Some(start()), rx })
    }

    fn prepare(cfg: Config, jobs: Launch) -> (Self, Stepper) {
        let (tx, rx) = channel();
        let (published, meters) = (Published::default(), Arc::new(Meters::default()));
        let core = Self { tx: tx.clone(), published: published.clone(), meters: meters.clone(), sent: AtomicU64::new(0), thread: None };
        (core, Stepper { start: Box::new(move || App::new(cfg, tx, published, meters, jobs)), rx })
    }

    pub fn send(&self, c: Command) {
        self.sent.fetch_add(1, Relaxed);
        // Fails only while quitting.
        let _ = self.tx.send(Msg::Command(c));
    }

    /// Commands so far. An interface that is left alone must not send any.
    pub fn sent(&self) -> u64 {
        self.sent.load(Relaxed)
    }

    /// The newest snapshot. Cheap enough for every frame.
    pub fn state(&self) -> Arc<State> {
        self.published.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn meters(&self) -> &Arc<Meters> {
        &self.meters
    }
}

impl State {
    /// What remains after a crash of the control thread.
    fn crashed(&self) -> Self {
        let mut s = Self { revision: self.revision + 1, live: Default::default(), strip: Default::default(), reading: None, recording: None, checking: false, cloning: None, ..self.clone() };
        s.player.playing = false;
        s.devices.microphone_now = None;
        s.notices = vec![Notice { id: u64::MAX, problem: Problem::Crashed }].into();
        s
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        let _ = self.tx.send(Msg::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Stepper {
    start: Box<dyn FnOnce() -> App + Send>,
    rx: Receiver<Msg>,
}

/// Runs a [`Core`] step by step on the caller's thread.
pub struct Manual {
    app: Option<App>,
    rx: Receiver<Msg>,
}

impl Manual {
    /// Handles commands and finished jobs, then looks after everything once. Call it every 20 ms of
    /// the backend's time.
    pub fn step(&mut self) {
        let Some(app) = &mut self.app else { return };
        self.rx.try_iter().collect::<Vec<_>>().into_iter().for_each(|m| app.receive(m));
        app.step();
    }
    /// Jobs still running.
    pub fn jobs(&self) -> usize {
        self.app.as_ref().map_or(0, |a| a.running)
    }
    /// As closing the app does.
    pub fn quit(&mut self) {
        if let Some(mut a) = self.app.take() {
            self.rx.try_iter().collect::<Vec<_>>().into_iter().for_each(|m| a.receive(m));
            a.quit();
        }
    }
}

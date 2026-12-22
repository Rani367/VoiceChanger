//! The handle the user interface holds, and the control thread behind it.

use crate::{app::App, command::Command, graph::Meters, state::State};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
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

/// The running application. Dropping it fades the sound out, closes the devices and saves.
pub struct Core {
    tx: Sender<Msg>,
    published: Published,
    meters: Arc<Meters>,
    thread: Option<JoinHandle<()>>,
}

/// Time between two looks at devices, streams and jobs, while sound flows and otherwise.
const BUSY: Duration = Duration::from_millis(20);
const IDLE: Duration = Duration::from_millis(200);

impl Core {
    /// Returns at once; everything happens on a new thread.
    pub fn start(cfg: Config) -> Self {
        let (mut core, stepper) = Self::prepare(cfg);
        let body = move || {
            let Stepper { start, rx } = stepper;
            let mut app = start();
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
        core.thread = std::thread::Builder::new().name("vc-core".into()).spawn(body).ok();
        core
    }

    /// For tests with simulated time: nothing happens until [`Manual::step`].
    pub fn manual(cfg: Config) -> (Self, Manual) {
        let (core, Stepper { start, rx }) = Self::prepare(cfg);
        (core, Manual { app: Some(start()), rx })
    }

    fn prepare(cfg: Config) -> (Self, Stepper) {
        let (tx, rx) = channel();
        let (published, meters) = (Published::default(), Arc::new(Meters::default()));
        let core = Self { tx: tx.clone(), published: published.clone(), meters: meters.clone(), thread: None };
        (core, Stepper { start: Box::new(move || App::new(cfg, tx, published, meters)), rx })
    }

    pub fn send(&self, c: Command) {
        // Fails only while quitting.
        let _ = self.tx.send(Msg::Command(c));
    }

    /// The newest snapshot. Cheap enough for every frame.
    pub fn state(&self) -> Arc<State> {
        self.published.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn meters(&self) -> &Arc<Meters> {
        &self.meters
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
            a.quit();
        }
    }
}

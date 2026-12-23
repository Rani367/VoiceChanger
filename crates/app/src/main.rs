//! Starts the core and opens the window.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::{rc::Rc, sync::Arc, time::SystemTime};
use vc_core::{Config, Core};
use vc_ui::{
    app::{self, Options},
    voice::VoiceArt,
};
use vc_voice::{NeuralStudio, Studio};
use voice_changer::{
    platform::{self, Args},
    shell::Shell,
    silent::SilentStudio,
};

/// The voice engine. Without its files the app still opens, shows the voices and says what is wrong.
fn studio(folders: &platform::Folders) -> Arc<dyn Studio> {
    match NeuralStudio::open(folders.places(), platform::compute_thread) {
        Ok(s) => Arc::new(s),
        Err(e) => {
            log::error!("the voice engine does not open: {e}");
            Arc::new(SilentStudio(e))
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::of_process();
    if args.self_test {
        std::process::exit(platform::self_test(&args));
    }
    // Another one runs already: it shows its window.
    let Some(begun) = platform::begin(args) else { return Ok(()) };
    let options = Options {
        title: platform::NAME.into(), size: (1180.0, 760.0), min_size: (820.0, 560.0), hidden: platform::in_background,
        quiet: std::env::args().any(|a| a == "--quiet"), ..Default::default()
    };
    let ended = app::run(options, VoiceArt::new, move |shaders, _, waker| {
        let backend = Arc::new(vc_audio::NativeBackend::new());
        let wake = waker.clone();
        let start = if platform::in_background() { Core::start_hidden } else { Core::start };
        let core = Arc::new(start(Config {
            backend: backend.clone(), studio: studio(&begun.folders), clock: Arc::new(SystemTime::now), data: begun.folders.data.clone(), wake: Arc::new(move || wake.wake()),
        }));
        // The window alone keeps the core: when it closes, the sound fades out and all is saved.
        let (to_core, hide) = (Arc::downgrade(&core), waker.clone());
        let send = move |c| _ = to_core.upgrade().map(|core| core.send(c));
        let exports = begun.folders.exports.clone();
        let platform = begun.start(backend, send, waker);
        Shell::new(core, shaders, Rc::new(platform)).hides_with(move || hide.hide()).exports_to(exports)
    });
    log::info!("ends");
    if let Err(e) = &ended {
        eprintln!("{e}");
    }
    platform::leave(ended.is_err() as i32)
}

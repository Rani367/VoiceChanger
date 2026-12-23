//! The core on its own thread, with a system that is slow or stuck: the caller never waits for it.

mod common;

use common::*;
use std::{
    sync::{Arc, OnceLock, atomic::{AtomicUsize, Ordering::*}},
    time::{Duration, Instant, SystemTime},
};
use vc_audio::{sim::*, *};
use vc_core::{Command::*, Config, Core, Problem, codec::{self, Format}, store::Scratch, testing::{ToneStudio, speech}};

/// Opening a device takes 150 ms of real time, as with some drivers.
struct Slow(SimBackend, Arc<AtomicUsize>);

impl Backend for Slow {
    fn now(&self) -> f64 {
        self.0.now()
    }
    fn sleep(&self, d: Duration) {
        self.0.sleep(d)
    }
    fn devices(&self) -> Result<Vec<DeviceInfo>> {
        self.0.devices()
    }
    fn device(&self, uid: &str) -> Result<DeviceInfo> {
        self.0.device(uid)
    }
    fn default_device(&self, d: Direction) -> Result<Option<String>> {
        self.0.default_device(d)
    }
    fn open_input(&self, cfg: &StreamConfig, make: MakeInput<'_>) -> Result<Box<dyn Stream>> {
        self.1.fetch_add(1, Relaxed);
        std::thread::sleep(Duration::from_millis(150));
        self.0.open_input(cfg, make)
    }
    fn open_output(&self, cfg: &StreamConfig, make: MakeOutput<'_>) -> Result<Box<dyn Stream>> {
        std::thread::sleep(Duration::from_millis(150));
        self.0.open_output(cfg, make)
    }
    fn spawn_worker(&self, name: &str, period: f64, work: Box<dyn Work>) -> Result<Box<dyn Worker>> {
        self.0.spawn_worker(name, period, work)
    }
    fn events(&self) -> Result<std::sync::mpsc::Receiver<DeviceEvent>> {
        self.0.events()
    }
}

#[test]
fn the_caller_never_waits() {
    let (dir, opened) = (Scratch::new("slow"), Arc::new(AtomicUsize::new(0)));
    let sim = SimBackend::new(1);
    for d in [SimDevice::new(MIC, Direction::Input, 48_000.0), sink(), output(PHONES)] {
        sim.plug(d);
    }
    let core: Arc<OnceLock<Core>> = Arc::default();
    let inside = core.clone();
    let started = Core::start(Config {
        backend: Arc::new(Slow(sim, opened.clone())), studio: Arc::new(ToneStudio::default()), clock: Arc::new(SystemTime::now), data: dir.path().join("data"),
        // An interface may look at once.
        wake: Arc::new(move || _ = inside.get().map(|c: &Core| (c.state().revision, c.meters().mic()))),
    });
    assert!(core.set(started).is_ok());
    let mut waits = Vec::new();
    std::thread::scope(|t| {
        let callers: Vec<_> = (0..2)
            .map(|k| {
                let core = core.get().unwrap();
                t.spawn(move || {
                    let (mut waits, end) = (Vec::new(), Instant::now() + Duration::from_millis(2500));
                    let mut i = 0;
                    while Instant::now() < end {
                        i += 1;
                        let t = Instant::now();
                        // Often enough even where the system stretches 2 ms to 40, as it does in the background.
                        core.send(if i % 8 == 0 { Power(i % 16 == 0) } else { Offset((i % 24) as f32) });
                        core.send(Choose(voice((i / 20 + k) % 12)));
                        let s = core.state();
                        let _ = (core.meters().others(), s.live.on);
                        waits.push(t.elapsed());
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    waits
                })
            })
            .collect();
        callers.into_iter().for_each(|c| waits.extend(c.join().unwrap()));
    });
    waits.sort();
    let (typical, late) = (waits[waits.len() / 2], waits[waits.len() * 99 / 100]);
    println!("{} calls while devices opened {} times: median {typical:?}, 99 % {late:?}, slowest {:?}", waits.len(), opened.load(Relaxed), waits[waits.len() - 1]);
    assert!(opened.load(Relaxed) >= 3);
    assert!(late < Duration::from_millis(20), "{late:?}");
}

/// Before the first look at anything it is known that nobody sees the window.
#[test]
fn a_hidden_start_builds_nothing() {
    let dir = Scratch::new("hidden");
    let studio = ToneStudio::default();
    let knobs = studio.knobs.clone();
    let config = Config { backend: Arc::new(SimBackend::new(1)), studio: Arc::new(studio), clock: Arc::new(SystemTime::now), data: dir.path().to_path_buf(), wake: Arc::new(|| ()) };
    let core = Core::start_hidden(config);
    core.send(Choose(voice(5)));
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!((knobs.built.load(Relaxed), core.state().sound.is_some()), (0, true));
    core.send(Tell(vc_core::Fact::InSight(true)));
    let begun = Instant::now();
    while knobs.built.load(Relaxed) == 0 {
        assert!(begun.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Quitting waits for a take that is being written, but not for an engine that is stuck.
#[test]
fn quitting_with_everything_under_way() {
    let dir = Scratch::new("busy");
    let studio = ToneStudio::default();
    let knobs = studio.knobs.clone();
    std::fs::create_dir_all(dir.path()).unwrap();
    codec::write(&dir.path().join("talk.wav"), &speech(140.0, 30.0, 0.3, 1), Format::Wav, false).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let config = |tx: std::sync::mpsc::Sender<()>, studio| Config {
        backend: Arc::new(SimBackend::new(1)), studio, clock: Arc::new(SystemTime::now), data: dir.path().join("data"), wake: Arc::new(move || _ = tx.send(())),
    };
    let core = Core::start(config(tx, Arc::new(studio)));
    while core.state().library.voices.is_empty() {
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
    }
    knobs.hold(true);
    knobs.slow.store(true, Relaxed);
    core.send(Choose(voice(5)));
    core.send(AddTake(dir.path().join("talk.wav")));
    core.send(ConvertFiles(vec![dir.path().join("talk.wav")], vc_core::state::Sound { voice: voice(1), tuning: Default::default() }, Format::Wav));
    core.send(Favourite(voice(7), true));
    std::thread::sleep(Duration::from_millis(100));
    let t = Instant::now();
    drop(core);
    let took = t.elapsed();
    knobs.hold(false);
    println!("quit in {took:?}");
    assert!(took < Duration::from_secs(4), "{took:?}");

    let (tx, rx) = std::sync::mpsc::channel();
    let core = Core::start(config(tx, Arc::new(ToneStudio::default())));
    while core.state().takes.is_empty() {
        rx.recv_timeout(Duration::from_secs(5)).expect("the take was written");
    }
    let s = core.state();
    assert_eq!((s.takes.len(), s.takes[0].name.as_str(), s.library.favourites.len(), s.sound.as_ref().map(|s| s.voice.clone())), (1, "talk", 1, Some(voice(5))));
    assert!(!s.notices.iter().any(|n| matches!(n.problem, Problem::TakeUnreadable(_))));
}

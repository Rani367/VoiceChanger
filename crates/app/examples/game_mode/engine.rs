//! The program behind the game: the live voice engine of the app at the pace of a microphone, one way after the other.
//! It is an app of its own, because macOS treats a part of the game better than another app.

use crate::{
    mac::{self, Band},
    plan::{self, Found, Way},
};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use objc2_foundation::{NSActivityOptions, NSProcessInfo, ns_string};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, Instant},
};
use vc_audio::{Backend, BlockTime, Direction, NativeBackend, OutputSource, StreamConfig, StreamInfo};
use vc_voice::{
    LiveEngine, Params,
    runtime::{Places, Runtime},
    rvc::{Networks, Rvc, RvcLive},
};

pub type Fallible<T> = Result<T, Box<dyn std::error::Error>>;

/// Digital silence. That the device is open is what counts.
struct Silence;
impl OutputSource for Silence {
    fn render(&mut self, _: &BlockTime, mono: &mut [f32]) {
        mono.fill(0.0);
    }
}

pub struct Bench {
    rvc: Rvc,
    ready: BTreeMap<&'static str, RvcLive>,
    speech: Vec<f32>,
}

/// Threads with a deadline that miss so many blocks in a row have failed: nothing more to learn, and no reason to go on.
const HOPELESS: u32 = 12;
/// The program ends by itself after so many seconds, whatever happens.
pub const LIMIT: u64 = 150;
const SETTLE: Duration = Duration::from_millis(400);

impl Bench {
    pub fn open(places: Places) -> Fallible<Self> {
        let rvc = Rvc::open(Runtime::open(places, mac::voice_thread)?)?;
        Ok(Self { rvc, ready: BTreeMap::new(), speech: vc_core::testing::speech(140.0, 20.0, 0.4, 1) })
    }

    /// Loads the networks of a way and lets them run until they are warm. Not while a game is on.
    pub fn prepare(&mut self, way: &Way, may_compile: bool) -> Fallible<()> {
        if way.plan.networks == Networks::Graphics && !may_compile && !self.rvc.is_compiled(&way.plan) {
            return Err("its networks were not compiled in advance".into());
        }
        let mut engine = self.rvc.live(&way.plan)?;
        engine.set_params(Params { semitones: 5.0, expression: 0.0 });
        engine.warm_up()?;
        self.ready.insert(way.key, engine);
        Ok(())
    }

    /// Runs one way for so many seconds. `beat` is called for every block.
    pub fn run(&mut self, way: &Way, seconds: f32, beat: impl Fn() + Sync) -> Fallible<Found> {
        let mut engine = self.ready.remove(way.key).ok_or("it is not ready")?;
        // Without this, App Nap would hold a program without sound and windows down even when no game is there.
        let _busy = voice_changer_is_busy();
        let open = if way.sound { Some(headphones()?) } else { None };
        // macOS may change the role when a sound device is opened, or was closed by the way before.
        std::thread::sleep(SETTLE);
        let role = mac::role();
        mac::next_threads(way.band, engine.format().block);
        let speech = &self.speech;
        let found = std::thread::scope(|scope| {
            let run = std::thread::Builder::new().name("pace".into()).spawn_scoped(scope, || pace(&mut engine, way, seconds, speech, &beat));
            run.map_err(|e| e.to_string())?.join().unwrap_or_else(|_| Err("the engine stopped".into()))
        });
        // The threads of the engine leave their work group and end.
        drop(engine);
        drop(open);
        // The next way starts where this one did.
        if way.asks && role == mac::BACKGROUND {
            mac::go_to_background();
        }
        Ok(found?)
    }
}

/// The usual output device, open and silent, as in the app while somebody speaks.
fn headphones() -> Fallible<Box<dyn vc_audio::Stream>> {
    let native = NativeBackend::new();
    let uid = native.default_device(Direction::Output)?.ok_or("this Mac has no headphones and no speakers")?;
    Ok(native.open_output(&StreamConfig { uid, buffer_frames: 480, channel: 0 }, Box::new(|_: &StreamInfo| Box::new(Silence)))?)
}

/// What the app tells the system while the voice is on, see `FullSpeed` in `platform/macos.rs`. Ends when it is dropped.
fn voice_changer_is_busy() -> impl Drop {
    struct Busy(objc2::rc::Retained<objc2::runtime::ProtocolObject<dyn objc2::runtime::NSObjectProtocol>>);
    impl Drop for Busy {
        fn drop(&mut self) {
            // SAFETY: the token came from the call below and is ended once.
            unsafe { NSProcessInfo::processInfo().endActivity(&self.0) }
        }
    }
    let options = NSActivityOptions::UserInitiatedAllowingIdleSystemSleep | NSActivityOptions::LatencyCritical;
    Busy(NSProcessInfo::processInfo().beginActivityWithOptions_reason(options, ns_string!("Changing the voice live")))
}

fn pace(engine: &mut RvcLive, way: &Way, seconds: f32, speech: &[f32], beat: &(dyn Fn() + Sync)) -> Result<Found, String> {
    let block = engine.format().block;
    // As the thread of the app that takes sound from the microphone: a little work, always on time.
    mac::real_time(0.01, 0.002, 0.01)?;
    let mut group = if way.band == Band::WithEachOther { Some(mac::Pace::join()?) } else { None };
    let (before, mut y) = (mac::cycles(), [0.0; 480]);
    let (mut times, mut last, mut found) = (Vec::with_capacity(1000), engine.times(), Found::default());
    let (mut in_a_row, mut looked) = (0, false);
    let start = Instant::now();
    for i in 0..(100.0 * seconds) as usize {
        // Again and again, because macOS gives roles anew whenever something changes.
        if way.asks && i % block == 0 && mac::role() == mac::BACKGROUND && !mac::take_role(mac::BEHIND) {
            return Err("macOS did not give the role back".into());
        }
        std::thread::sleep((start + Duration::from_millis(10 * i as u64)).saturating_duration_since(Instant::now()));
        engine.process(&speech[480 * (i % (speech.len() / 480))..][..480], &mut y);
        let now = engine.times();
        if now != last {
            times.push(1000.0 * now.whole);
            last = now;
        }
        if (i + 1) % block != 0 {
            continue;
        }
        if let Some(g) = &mut group {
            g.begin(0.0085 * block as f64);
        }
        found.blocks += 1;
        let missed = engine.misses() as u32;
        in_a_row = if missed > found.missed { in_a_row + 1 } else { 0 };
        found.missed = missed;
        let hopeless = way.band != Band::Steady && in_a_row >= HOPELESS;
        // In the middle, when everything has settled.
        if !looked && (hopeless || i as f32 > 50.0 * seconds) {
            (found.priority, found.role, found.game_mode) = (mac::voice_priority().unwrap_or(0), mac::role(), mac::game_mode());
            looked = true;
        }
        beat();
        if hopeless {
            break;
        }
    }
    drop(group);
    let after = mac::cycles();
    found.fast = (after.1 - before.1) as f32 / (after.0 - before.0).max(1) as f32;
    times.sort_by(f32::total_cmp);
    let at = |q: f32| times.get(((times.len() as f32 - 1.0) * q).round() as usize).copied().unwrap_or(f32::INFINITY);
    (found.p50, found.p95) = (at(0.5), at(0.95));
    match mac::REFUSED.get() {
        Some(e) if way.band != Band::Steady => Err(e.clone()),
        _ => Ok(found),
    }
}

/// The folders inside the app, or those of the project for a program that cargo made.
pub fn places(cache: Option<&Path>) -> Fallible<Places> {
    let program = std::env::current_exe()?;
    let inside = program.parent().and_then(Path::parent).unwrap_or(Path::new("/"));
    let library = inside.join("Frameworks/libonnxruntime.dylib");
    let mut places = if library.is_file() { Places { library, models: inside.join("Resources/models"), cache: std::env::temp_dir() } } else { Places::of_project()? };
    if let Some(cache) = cache {
        places.cache = cache.to_path_buf();
    }
    Ok(places)
}

/// Started by the window, which says what to do over `link`. When the window is gone, this program ends at once.
/// `rehearse` gives it the role that it would have in Game Mode.
pub fn serve(link: &Path, cache: PathBuf, rehearse: bool) -> Fallible<()> {
    let link = UnixStream::connect(link)?;
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(LIMIT));
        voice_changer::platform::leave(3)
    });
    let (tell, orders) = mpsc::channel();
    let ear = BufReader::new(link.try_clone()?);
    std::thread::spawn(move || {
        for line in ear.lines().map_while(Result::ok) {
            let _ = tell.send(line);
        }
        // The window has closed, was stopped or has crashed.
        voice_changer::platform::leave(0)
    });
    std::thread::spawn(move || {
        if let Err(e) = obey(&link, &orders, &cache, rehearse) {
            say(&link, format_args!("broken {e}"));
        }
        voice_changer::platform::leave(0)
    });
    // An app like ours: with a place in the Dock, but no window in sight.
    let app = NSApplication::sharedApplication(MainThreadMarker::new().ok_or("not on the main thread")?);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    app.run();
    Ok(())
}

fn say(mut link: &UnixStream, line: std::fmt::Arguments<'_>) {
    // Nobody listens any more: the other thread ends the program.
    let _ = link.write_all(format!("{line}\n").as_bytes());
}

fn obey(link: &UnixStream, orders: &mpsc::Receiver<String>, cache: &Path, rehearse: bool) -> Fallible<()> {
    say(link, format_args!("hello {}", std::process::id()));
    let mut bench = Bench::open(places(Some(cache))?)?;
    let ways = plan::all();
    for w in &ways {
        match bench.prepare(w, false) {
            Ok(()) => say(link, format_args!("ready\t{}", w.key)),
            Err(e) => say(link, format_args!("failed\t{}\t{e}", w.key)),
        }
    }
    say(link, format_args!("all"));
    for order in orders {
        let (key, seconds) = order.split_once('\t').ok_or("an order without a time")?;
        let way = ways.iter().find(|w| w.key == key).ok_or("an unknown way")?;
        // In Game Mode, macOS spares a program whose headphones are open (`docs/games.md`).
        if rehearse && !way.sound {
            mac::go_to_background();
        }
        match bench.run(way, seconds.parse()?, || say(link, format_args!("beat"))) {
            Ok(mut f) => {
                if rehearse && key != plan::BEFORE {
                    f.game_mode = Some(true);
                }
                say(link, format_args!("found\t{key}\t{}", f.to_words()))
            }
            Err(e) => say(link, format_args!("failed\t{key}\t{e}")),
        }
        if rehearse && !way.sound {
            mac::take_role(mac::BEHIND);
        }
    }
    Ok(())
}

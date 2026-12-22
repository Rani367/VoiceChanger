//! The whole app without a window, a microphone or a voice engine: the real screens on the real
//! core, over simulated hardware and a clock that only moves when told.
//!
//! ```no_run
//! let mut app = voice_changer::testing::Bench::new(1180.0, 760.0, 2.0);
//! app.click("Start");
//! app.until("live", |s| s.live.on && s.live.silent.is_none());
//! app.shot("out/live.png");
//! ```

mod cast;
pub mod noises;

use crate::{platform::fake::Fake, shell::Shell};
pub use cast::ShowStudio;
use std::{
    path::Path,
    rc::Rc,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};
use vc_audio::{Backend, Direction, VIRTUAL_SINK_UID, sim::*};
use vc_core::{Command, Config, Core, Manual, State, Work, store::Scratch, testing::Knobs};
use vc_ui::{
    input::{Event, KeyPress, NamedKey},
    prelude::*,
    testing::Harness,
    voice::VoiceArt,
};

pub const MIC: &str = "MacBook Microphone";
pub const SPEAKERS: &str = "MacBook Speakers";
pub const PHONES: &str = "Headphones";

/// The core's own rhythm.
const STEP: f64 = 0.02;

/// Hardware that is there when the app starts.
#[derive(Clone, Copy, Debug)]
pub struct Plugged {
    pub mic: bool,
    pub virtual_mic: bool,
    pub phones: bool,
}

pub struct Bench {
    pub h: Harness,
    pub shell: Shell,
    pub core: Arc<Core>,
    pub manual: Manual,
    pub sim: SimBackend,
    pub knobs: Arc<Knobs>,
    pub platform: Rc<Fake>,
    said: Arc<Mutex<(f64, Vec<f32>)>>,
    /// Time the core has not lived through yet.
    owed: f64,
    _dir: Scratch,
}

/// Jobs of the core that wait until the test runs them, so that a test with random input can be repeated.
#[derive(Clone, Default)]
pub struct Jobs(Arc<Mutex<Vec<(String, bool, Work)>>>);

impl Jobs {
    /// Runs one job that could end now and returns its name. `pick`, 0..1, says which.
    pub fn run_one(&self, pick: f64, recording: bool) -> Option<String> {
        let mut q = self.0.lock().unwrap();
        // One that writes a recording ends when the recording does, so the newest has to wait for that.
        let last = q.iter().rposition(|j| j.0 == "record").filter(|_| recording);
        // Those that write files run in their order.
        let first = q.iter().position(|j| j.1);
        let ready: Vec<usize> = (0..q.len()).filter(|i| Some(*i) != last && (!q[*i].1 || Some(*i) == first)).collect();
        let (name, _, work) = q.remove(*ready.get((pick * ready.len() as f64) as usize)?);
        drop(q);
        work();
        Some(name)
    }
}

fn output(name: &str, hidden: bool) -> SimDevice {
    let mut d = SimDevice::new(name, Direction::Output, 48_000.0);
    d.info.hidden = hidden;
    d
}

impl Bench {
    /// Forty voices and everything plugged in; the welcome is over and no voice is chosen.
    pub fn new(w: f32, h: f32, scale: f32) -> Self {
        Self::with(w, h, scale, 40, Plugged { mic: true, virtual_mic: true, phones: true })
    }

    pub fn with(w: f32, h: f32, scale: f32, voices: usize, plugged: Plugged) -> Self {
        Self::cast(w, h, scale, ShowStudio::new(voices), plugged)
    }

    pub fn cast(w: f32, h: f32, scale: f32, studio: ShowStudio, plugged: Plugged) -> Self {
        let mut b = Self::unopened(w, h, scale, studio, plugged, Core::manual);
        b.send(Command::FinishFirstRun);
        b.settle();
        b
    }

    /// The very first start, with jobs that the test runs.
    pub fn by_hand(w: f32, h: f32, scale: f32, studio: ShowStudio, plugged: Plugged) -> (Self, Jobs) {
        let jobs = Jobs::default();
        let q = jobs.clone();
        let start = move |c| Core::manual_with(c, Box::new(move |name, ordered, work| q.0.lock().unwrap().push((name.into(), ordered, work))));
        (Self::unopened(w, h, scale, studio, plugged, start), jobs)
    }

    /// The very first start, with the welcome on the screen.
    pub fn first(w: f32, h: f32, scale: f32, studio: ShowStudio, plugged: Plugged) -> Self {
        let mut b = Self::unopened(w, h, scale, studio, plugged, Core::manual);
        b.settle();
        b
    }

    fn settle(&mut self) {
        // Tests are about what happens, not about which quality this computer gets.
        self.send(Command::SetQuality(Some(vc_voice::Quality::Balanced)));
        self.run(0.1);
        self.finish_jobs();
        self.run(1.2);
    }

    fn unopened(w: f32, h: f32, scale: f32, studio: ShowStudio, plugged: Plugged, start: impl FnOnce(Config) -> (Core, Manual)) -> Self {
        let dir = Scratch::new("app");
        let sim = SimBackend::new(7);
        sim.set_cost(Box::new(|_| 0.001));
        let said: Arc<Mutex<(f64, Vec<f32>)>> = Arc::default();
        if plugged.mic {
            sim.plug(SimDevice::new(MIC, Direction::Input, 48_000.0));
        }
        if plugged.virtual_mic {
            sim.plug(output(VIRTUAL_SINK_UID, true));
        }
        if plugged.phones {
            sim.plug(output(PHONES, false));
        }
        sim.plug(output(SPEAKERS, false));
        let s = said.clone();
        sim.set_signal(MIC, Arc::new(move |t| {
            let s = s.lock().unwrap();
            let word = s.1.get(((t - s.0) * 48_000.0).max(0.0) as usize).copied().unwrap_or(0.0);
            // A quiet room. Exact zeros would mean that the microphone is dead.
            word + ((t * 91_457.3).sin() * 43_758.547).fract() as f32 * 2e-4
        }));
        let knobs = studio.knobs();
        let (core, manual) = start(Config {
            backend: Arc::new(sim.clone()), studio: Arc::new(studio), clock: Arc::new(|| SystemTime::UNIX_EPOCH + Duration::from_secs(1_798_000_000)),
            data: dir.path().to_path_buf(), wake: Arc::new(|| ()),
        });
        let mut gpu = Gpu::headless().expect("a graphics device");
        let shaders = VoiceArt::new(&mut gpu);
        let core = Arc::new(core);
        let to_core = Arc::downgrade(&core);
        let platform = Rc::new(Fake::new(move |c| _ = to_core.upgrade().map(|core| core.send(c)), |_| ()));
        let shell = Shell::new(core.clone(), shaders, platform.clone());
        Self { h: Harness::new(gpu, w, h, scale), shell, core, manual, sim, knobs, platform, said, owed: 0.0, _dir: dir }
    }

    pub fn state(&self) -> Arc<State> {
        self.core.state()
    }
    pub fn send(&self, c: Command) {
        self.core.send(c)
    }
    pub fn voice(&self, name: &str) -> vc_voice::VoiceId {
        self.state().library.voices.iter().find(|v| v.info.name == name).expect("a voice with this name").info.id.clone()
    }

    /// One picture, and as much of the core as belongs to it.
    pub fn frame(&mut self) -> bool {
        self.core_step();
        self.h.frame(&mut self.shell).frame
    }
    /// The core's share of one picture.
    pub fn core_step(&mut self) {
        self.owed += self.h.step;
        while self.owed >= STEP {
            self.owed -= STEP;
            self.manual.step();
            self.sim.sleep(Duration::from_secs_f64(STEP));
        }
    }
    pub fn run(&mut self, seconds: f64) {
        for _ in 0..(seconds / self.h.step).round() as usize {
            self.frame();
        }
    }
    /// Jobs run on real threads: waits for them without drawing.
    pub fn finish_jobs(&mut self) {
        let start = Instant::now();
        self.manual.step();
        while self.manual.jobs() > 0 {
            assert!(start.elapsed() < Duration::from_secs(60), "a job never ends");
            std::thread::sleep(Duration::from_millis(1));
            self.manual.step();
        }
    }
    /// Draws until something is so.
    pub fn until(&mut self, what: &str, so: impl Fn(&State) -> bool) {
        let start = Instant::now();
        while !so(&self.state()) {
            let s = self.state();
            assert!(start.elapsed() < Duration::from_secs(60), "never happened: {what}\n{:?}\n{:?}", s.live, s.notices);
            self.frame();
            if self.manual.jobs() > 0 {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
    /// Draws until nothing moves. Fails if something keeps moving for more than `seconds`.
    pub fn rest(&mut self, seconds: f64) {
        let n = (seconds / self.h.step) as usize;
        let mut quiet = 0;
        for _ in 0..n {
            quiet = if self.frame() { 0 } else { quiet + 1 };
            if quiet > 4 {
                return;
            }
        }
        panic!("something still moves after {seconds} s");
    }

    /// The person at the microphone starts to speak now, at about this loudness.
    pub fn say(&self, x: Vec<f32>) {
        *self.said.lock().unwrap() = (self.sim.now(), x);
    }

    pub fn click(&mut self, label: &str) {
        let p = self.h.rect(label).center();
        self.press_at(p);
        self.release();
    }
    pub fn press_at(&mut self, p: Vec2) {
        self.h.move_to(p.x, p.y);
        self.h.event(Event::Down(vc_ui::input::Button::Primary));
        self.frame();
    }
    pub fn release(&mut self) {
        self.h.event(Event::Up(vc_ui::input::Button::Primary));
        self.frame();
        self.frame();
    }
    pub fn point(&mut self, label: &str) {
        let p = self.h.rect(label).center();
        self.h.move_to(p.x, p.y);
    }
    pub fn key(&mut self, k: NamedKey) {
        self.h.event(Event::Key(KeyPress::named(k)));
        self.h.event(Event::KeyUp(KeyPress::named(k)));
        self.frame();
        self.frame();
    }
    /// A letter that nobody has the focus to take, or text for the field that has it.
    pub fn text(&mut self, s: &str) {
        for c in s.chars() {
            let k = if c == ' ' { KeyPress::named(NamedKey::Space) } else { KeyPress::typed(c) };
            self.h.event(Event::Key(k.clone()));
            self.h.event(Event::KeyUp(k));
        }
        self.frame();
        self.frame();
    }
    /// Whether something with this accessible name is on the screen.
    pub fn sees(&self, label: &str) -> bool {
        self.h.ui.find(label).is_some()
    }
    /// The accessible name of whatever has the focus.
    pub fn names(&self) -> Vec<String> {
        self.h.ui.names().into_iter().map(String::from).collect()
    }

    /// Every line of text on the screen with its contrast against what is really behind it, lowest first.
    /// 4.5 is what small text needs. Draw at scale 2: thin letters do not reach their full colour at 1.
    pub fn contrasts(&mut self) -> Vec<(f32, String)> {
        let p = self.h.capture().expect("a picture");
        let k = self.h.ui.scale;
        let linear = |v: u8| (v as f32 / 255.0).powf(2.2);
        let mut out: Vec<(f32, String)> = Vec::new();
        for (text, r) in self.h.ui.texts() {
            let (x0, y0) = ((r.x * k).max(0.0) as u32, (r.y * k).max(0.0) as u32);
            let (x1, y1) = (((r.right() * k) as u32).min(p.width()), ((r.bottom() * k) as u32).min(p.height()));
            let mut l: Vec<f32> = (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).map(|(x, y)| p.get_pixel(x, y).0).map(|c| 0.2126 * linear(c[0]) + 0.7152 * linear(c[1]) + 0.0722 * linear(c[2])).collect();
            if l.len() < 60 || text.trim().is_empty() {
                continue;
            }
            l.sort_by(f32::total_cmp);
            let at = |q: f32| l[((l.len() - 1) as f32 * q) as usize] + 0.05;
            out.push(((at(0.985) / at(0.5)).max(at(0.5) / at(0.015)), text.clone()));
        }
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out
    }

    /// With `CONTRAST=1` it also says which words are hard to read.
    pub fn shot(&mut self, path: impl AsRef<Path>) {
        let path = path.as_ref();
        if std::env::var_os("CONTRAST").is_some() {
            for (c, text) in self.contrasts().into_iter().take_while(|c| c.0 < 4.5) {
                println!("{c:.2} {text:?} in {}", path.display())
            }
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).expect("the folder for pictures");
        }
        self.h.capture().expect("a picture").save(path).expect("a file");
    }
}

//! How smooth the real window of the app is, and what it costs at rest: a fixed script on simulated
//! hardware. `cargo run --release -p voice-changer --example window -- [display name] [seconds per part]`
//!
//! It opens behind other windows, does not take the keyboard and closes by itself. No sound, no microphone.

#[path = "../../vc-ui/examples/measure/mod.rs"]
mod measure;

use measure::Part;
use std::time::{Duration, Instant};
use vc_core::{Command, testing::speech};
use vc_ui::{
    app::{self, App, FrameInfo, Options, Waker},
    geom::vec2,
    input::Event,
    motion::ScrollPhase,
    prelude::*,
    ui::WindowCommand,
    voice::VoiceArt,
};
use voice_changer::{screens::Place, shell::Shell, testing::Bench};

const PARTS: [&str; 7] = ["settle", "idle", "choosing", "places", "scrolling", "sound panel", "speaking"];

struct Script {
    /// The core on simulated hardware. Its own window is never drawn.
    b: Bench,
    shell: Shell,
    last: Instant,
    part: usize,
    now: Option<Part>,
    each: Duration,
    /// What was done last in this part, by number, and when the next one is due.
    n: usize,
    next: f64,
    waker: Waker,
    started: Instant,
    /// The longest step of the simulated core in this part. The real one has a thread of its own.
    core: Duration,
    talk: Vec<f32>,
}

impl Script {
    fn begin(&mut self, part: usize, gpu_from: usize) {
        (self.part, self.n) = (part, 0);
        // A form takes a few seconds to come to rest.
        let each = if part == 0 { self.each.max(Duration::from_secs(6)) } else { self.each };
        self.now = Some(Part::begin(PARTS[part], each, &self.waker, gpu_from));
    }

    /// True once every `seconds`.
    fn due(&mut self, ui: &mut Ui, seconds: f64) -> bool {
        ui.animate();
        let due = ui.time >= self.next || self.n == 0;
        if due {
            (self.n, self.next) = (self.n + 1, ui.time + seconds)
        }
        due
    }

    fn act(&mut self, ui: &mut Ui) {
        match PARTS[self.part] {
            "choosing" if self.due(ui, 0.8) => {
                let voices = self.b.state().library.voices.clone();
                self.b.send(Command::Choose(voices[(self.n * 7 + 3) % voices.len()].info.id.clone()))
            }
            "places" if self.due(ui, 0.9) => self.shell.view.go(Place::ALL[self.n % 5]),
            "scrolling" => {
                self.shell.view.go(Place::Voices);
                if self.n == 0 {
                    self.n = 1;
                    ui.event(Event::Move(vec2(ui.size.x * 0.6, ui.size.y * 0.5)));
                    ui.event(Event::Scroll(vec2(0.0, 0.0), ScrollPhase::Begin));
                }
                let up = (ui.time * 0.9).sin() as f32;
                ui.event(Event::Scroll(vec2(0.0, 2200.0 * up * ui.dt), ScrollPhase::Move));
                ui.animate()
            }
            "sound panel" if self.due(ui, 0.8) => self.shell.view.sound.open = !self.shell.view.sound.open,
            "speaking" if self.n == 0 => {
                self.n = 1;
                self.shell.view.sound.open = false;
                self.b.say(std::mem::take(&mut self.talk));
                self.b.send(Command::Power(true))
            }
            _ => {}
        }
    }
}

impl App for Script {
    fn frame_done(&mut self, info: &FrameInfo) {
        measure::frame_done(info);
        if self.now.is_none() {
            println!("first frame     {:.0} ms after main began, refresh {:.2} ms", self.started.elapsed().as_secs_f64() * 1e3, info.refresh);
            measure::watch();
            self.begin(0, 0)
        }
    }

    fn ui(&mut self, ui: &mut Ui, gfx: &mut Renderer) {
        if self.now.is_none() {
            println!("window          {:?} at scale {}", ui.size, ui.scale)
        }
        if let Some(now) = self.now.as_ref().filter(|p| p.over()) {
            now.report(gfx);
            println!("    of this the simulated core took {:.1} ms at most", self.core.as_secs_f64() * 1e3);
            self.core = Duration::ZERO;
            if self.part + 1 == PARTS.len() {
                println!("load {:.0}; picture memory {:.0} MB, {} portraits", measure::load(), gfx.target_bytes() as f64 / 1e6, self.shell.portraits());
                ui.command(WindowCommand::Close);
                self.begin(self.part, 0)
            } else {
                self.begin(self.part + 1, gfx.gpu_times.len())
            }
        }
        self.act(ui);
        // As much of the core as belongs to the time since the last picture.
        self.b.h.step = self.last.elapsed().as_secs_f64().min(0.25);
        self.last = Instant::now();
        self.b.core_step();
        self.core = self.core.max(self.last.elapsed());
        self.shell.ui(ui, gfx)
    }

    fn closing(&mut self) -> bool {
        true
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let started = Instant::now();
    let mut args = std::env::args().skip(1);
    let display = args.next().filter(|s| s != "-");
    let each = Duration::from_secs_f64(args.next().and_then(|s| s.parse().ok()).unwrap_or(4.0));
    let options = Options { title: "Voice Changer, measured".into(), size: (1180.0, 760.0), display, quiet: true, ..Default::default() };
    app::run(options, VoiceArt::new, move |art, _, waker| {
        let mut b = Bench::new(1180.0, 760.0, 1.0);
        b.send(Command::Choose(b.voice("Saoirse")));
        // The voice gets ready here and not during the script, because the core shares this thread.
        b.send(Command::Power(true));
        b.until("live", |s| s.live.on && s.live.silent.is_none());
        b.send(Command::Power(false));
        let shell = Shell::new(b.core.clone(), art, b.platform.clone());
        Script { b, shell, last: Instant::now(), part: 0, now: None, each, n: 0, next: 0.0, waker, started, core: Duration::ZERO, talk: speech(150.0, 60.0, 0.4, 3) }
    })
}

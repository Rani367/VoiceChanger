//! Runs the gallery through a fixed script in a real window and reports how smooth it was.
//! `cargo run --release -p vc-ui --example bench -- [display name] [seconds per part]`
//!
//! It opens in the background and does not take the keyboard. On macOS the times are when each
//! picture actually reached the display, as Core Animation reports them.
mod demo;
mod measure;
use demo::{Demo, voices::VOICES};
use measure::Part;
use std::time::{Duration, Instant};
use vc_ui::{
    app::{self, FrameInfo},
    geom::vec2,
    input::Event,
    motion::ScrollPhase,
    prelude::*,
    voice::VoiceArt,
};

const PARTS: [&str; 6] = ["settle", "idle", "change voice", "side panel", "scroll", "speaking"];

struct Bench {
    demo: Demo,
    part: usize,
    now: Option<Part>,
    each: Duration,
    next: f64,
    waker: Waker,
    started: Instant,
    /// Throw the graphics device away once, to see it come back.
    lose: bool,
}

impl Bench {
    fn begin(&mut self, part: usize, gpu_from: usize) {
        self.part = part;
        self.now = Some(Part::begin(PARTS[part], self.each, &self.waker, gpu_from));
    }
}

impl App for Bench {
    fn graphics_reset(&mut self, gfx: &mut Renderer) {
        println!("the graphics were started again");
        self.demo.graphics_reset(gfx)
    }

    fn frame_done(&mut self, info: &FrameInfo) {
        measure::frame_done(info);
        if self.now.is_none() {
            println!("first frame     {:.0} ms after main began", self.started.elapsed().as_secs_f64() * 1e3);
            println!("refresh         {:.2} ms", info.refresh);
            measure::watch();
            self.begin(0, 0);
        }
    }

    fn ui(&mut self, ui: &mut Ui, gfx: &mut Renderer) {
        if self.now.is_none() {
            println!("window          {:?} at scale {}", ui.size, ui.scale)
        }
        if let Some(now) = self.now.as_ref().filter(|p| p.over()) {
            now.report(gfx);
            if self.part + 1 == PARTS.len() {
                println!("picture memory   {:.0} MB", gfx.target_bytes() as f64 / 1e6);
                ui.command(vc_ui::ui::WindowCommand::Close);
                self.begin(self.part, 0);
            } else {
                (self.demo.panel, self.demo.live) = (false, false);
                self.next = ui.time;
                self.begin(self.part + 1, gfx.gpu_times.len());
            }
        }
        // What a driver update or a crash of the GPU looks like from here.
        if self.lose && PARTS[self.part] == "side panel" {
            self.lose = false;
            gfx.gpu.device.destroy();
        }
        let due = ui.time >= self.next;
        match PARTS[self.part] {
            "change voice" => {
                if due {
                    self.demo.select((self.demo.selected * 7 + 11) % VOICES.len(), ui);
                    self.next = ui.time + 0.7;
                }
                ui.animate()
            }
            "side panel" => {
                if due {
                    self.demo.panel = !self.demo.panel;
                    self.next = ui.time + 0.8;
                }
                ui.animate()
            }
            "scroll" => {
                let up = (ui.time * 0.9).sin() as f32;
                if due {
                    ui.event(Event::Move(vec2(ui.size.x * 0.6, ui.size.y * 0.5)));
                    ui.event(Event::Scroll(vec2(0.0, 0.0), ScrollPhase::Begin));
                    self.next = f64::MAX;
                }
                ui.event(Event::Scroll(vec2(0.0, 2200.0 * up * ui.dt), ScrollPhase::Move));
                ui.animate()
            }
            "speaking" => self.demo.live = true,
            _ => {}
        }
        self.demo.ui(ui, gfx);
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let started = Instant::now();
    let mut args = std::env::args().skip(1);
    let display = args.next().filter(|s| s != "-");
    let each = Duration::from_secs_f64(args.next().and_then(|s| s.parse().ok()).unwrap_or(5.0));
    let options = Options { title: "Bench".into(), display, quiet: true, ..Default::default() };
    app::run(options, VoiceArt::new, move |art, _, waker| Bench {
        demo: Demo::new(art),
        part: 0,
        now: None,
        each,
        next: 0.0,
        waker,
        started,
        lose: std::env::var_os("BENCH_LOSE").is_some(),
    })?;
    Ok(())
}

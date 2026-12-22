//! Runs the gallery through a fixed script in a real window and reports how smooth it was.
//! `cargo run --release -p vc-ui --example bench -- [display name] [seconds per part]`
//!
//! It opens in the background and does not take the keyboard. On macOS the times are when each
//! picture actually reached the display, as Core Animation reports them.
mod demo;
use demo::{Demo, voices::VOICES};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};
use vc_ui::{
    app::{self, FrameInfo},
    geom::vec2,
    input::Event,
    motion::ScrollPhase,
    prelude::*,
    voice::VoiceArt,
};

#[derive(Default)]
struct Log {
    frames: Vec<FrameInfo>,
    /// When pictures were shown, in seconds.
    shown: Vec<f64>,
}
static LOG: Mutex<Log> = Mutex::new(Log { frames: Vec::new(), shown: Vec::new() });

const PARTS: [&str; 6] = ["settle", "idle", "change voice", "side panel", "scroll", "speaking"];

struct Bench {
    demo: Demo,
    part: usize,
    until: Option<Instant>,
    each: Duration,
    next: f64,
    cpu: f64,
    waker: Waker,
    started: Instant,
    wall: Instant,
    gpu_from: usize,
    /// Throw the graphics device away once, to see it come back.
    lose: bool,
}

/// CPU seconds this process has used on all threads.
fn cpu_seconds() -> f64 {
    #[cfg(unix)]
    {
        // SAFETY: fills a plain struct.
        let u = unsafe {
            let mut u = std::mem::zeroed::<libc::rusage>();
            libc::getrusage(libc::RUSAGE_SELF, &mut u);
            u
        };
        let s = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
        s(u.ru_utime) + s(u.ru_stime)
    }
    #[cfg(not(unix))]
    0.0
}

fn load() -> f64 {
    #[cfg(unix)]
    {
        let mut l = [0.0; 3];
        // SAFETY: writes three doubles.
        unsafe { libc::getloadavg(l.as_mut_ptr(), 3) };
        l[0]
    }
    #[cfg(not(unix))]
    0.0
}

fn summary(mut v: Vec<f64>) -> String {
    if v.is_empty() {
        return "none".into();
    }
    v.sort_by(f64::total_cmp);
    let at = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
    format!("p50 {:.2}  p99 {:.2}  max {:.2}", at(0.5), at(0.99), at(1.0))
}

impl Bench {
    fn begin(&mut self, part: usize) {
        self.part = part;
        self.until = Some(Instant::now() + self.each);
        (self.wall, self.cpu) = (Instant::now(), cpu_seconds());
        *LOG.lock().unwrap() = Log::default();
        let (waker, each) = (self.waker.clone(), self.each);
        std::thread::spawn(move || {
            std::thread::sleep(each + Duration::from_millis(5));
            waker.wake()
        });
    }

    fn report(&self, gfx: &Renderer) {
        let log = LOG.lock().unwrap();
        let wall = self.wall.elapsed().as_secs_f64();
        let cpu = (cpu_seconds() - self.cpu) / wall * 100.0;
        // The last frame before a pause is not followed by one on purpose.
        let gaps: Vec<f64> = log.shown.windows(2).map(|w| (w[1] - w[0]) * 1e3).filter(|g| *g < 250.0).collect();
        let period = log.frames.iter().map(|f| f.refresh as f64).fold(f64::MAX, f64::min);
        let late = gaps.iter().filter(|g| **g > period * 1.5).count();
        let f = |g: fn(&FrameInfo) -> f32| summary(log.frames.iter().map(|x| g(x) as f64).collect());
        println!(
            "{:<13} {} frames in {wall:.1} s, load {:.0}, process CPU {cpu:.1}%",
            PARTS[self.part],
            log.frames.len(),
            load()
        );
        if !gaps.is_empty() {
            println!(
                "    on screen every  {} ms; {late} of {} late by a refresh or more ({period:.2} ms)",
                summary(gaps.clone()),
                gaps.len()
            );
        } else if log.frames.len() > 9 {
            println!("    this display does not report when pictures were shown");
        }
        if log.frames.len() > 9 {
            let steps = log.frames.windows(2).map(|w| (w[1].time - w[0].time) * 1e3).filter(|g| *g < 250.0).collect();
            println!("    clock steps      {} ms", summary(steps));
            println!("    CPU per frame    {} ms (describing and painting {})", f(|x| x.cpu), f(|x| x.ui));
            println!("    waiting for GPU  {} ms", f(|x| x.wait));
            let gpu = gfx.gpu_times.iter().skip(self.gpu_from.min(gfx.gpu_times.len())).map(|x| *x as f64).collect();
            println!("    GPU per frame    {} ms", summary(gpu));
        }
    }
}

impl App for Bench {
    fn graphics_reset(&mut self, gfx: &mut Renderer) {
        println!("the graphics were started again");
        self.gpu_from = 0;
        self.demo.graphics_reset(gfx)
    }

    fn frame_done(&mut self, info: &FrameInfo) {
        LOG.lock().unwrap().frames.push(*info);
        if self.until.is_none() {
            println!("first frame     {:.0} ms after main began", self.started.elapsed().as_secs_f64() * 1e3);
            println!("refresh         {:.2} ms", info.refresh);
            #[cfg(target_os = "macos")]
            shown::watch();
            self.begin(0);
        }
    }

    fn ui(&mut self, ui: &mut Ui, gfx: &mut Renderer) {
        if self.until.is_none() {
            println!("window          {:?} at scale {}", ui.size, ui.scale)
        }
        if self.until.is_some_and(|t| Instant::now() >= t) && self.part < PARTS.len() {
            self.report(gfx);
            self.gpu_from = gfx.gpu_times.len();
            if self.part + 1 == PARTS.len() {
                println!("picture memory   {:.0} MB", gfx.target_bytes() as f64 / 1e6);
                ui.command(vc_ui::ui::WindowCommand::Close);
                self.until = Some(Instant::now() + Duration::from_secs(9));
            } else {
                (self.demo.panel, self.demo.live) = (false, false);
                self.next = ui.time;
                self.begin(self.part + 1);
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

#[cfg(target_os = "macos")]
mod shown {
    //! Asks every drawable when it was shown, by overriding `nextDrawable` on the one layer class
    //! wgpu makes. For measuring only.
    use super::LOG;
    use objc2::{
        ffi::class_addMethod,
        msg_send,
        rc::Retained,
        runtime::{AnyClass, AnyObject, Imp, ProtocolObject, Sel},
        sel,
    };
    use objc2_metal::MTLDrawable;

    extern "C-unwind" fn next(this: *mut AnyObject, _: Sel) -> *mut AnyObject {
        let parent = AnyClass::get(c"CAMetalLayer").expect("CAMetalLayer");
        // SAFETY: `this` is a CAMetalLayer subclass; this is what the inherited method would do.
        let d: Option<Retained<ProtocolObject<dyn MTLDrawable>>> =
            unsafe { msg_send![super(&*this, parent), nextDrawable] };
        let Some(d) = d else { return std::ptr::null_mut() };
        let block = block2::RcBlock::new(|d: std::ptr::NonNull<ProtocolObject<dyn MTLDrawable>>| {
            // SAFETY: valid for the duration of the call.
            let t = unsafe { d.as_ref() }.presentedTime();
            if std::env::var("BENCH_DEBUG").is_ok() {
                eprintln!("presented {t}")
            }
            if t > 0.0 {
                LOG.lock().unwrap().shown.push(t)
            }
        });
        // SAFETY: the block is copied by the callee.
        unsafe { d.addPresentedHandler(block2::RcBlock::as_ptr(&block)) };
        Retained::autorelease_ptr(d).cast()
    }

    pub fn watch() {
        let Some(class) = AnyClass::get(c"RawWindowMetalLayer") else { return println!("no layer class to watch") };
        // SAFETY: adds an override with the signature of the original, on the main thread.
        unsafe {
            let imp: Imp = std::mem::transmute(next as extern "C-unwind" fn(*mut AnyObject, Sel) -> *mut AnyObject);
            class_addMethod(std::ptr::from_ref(class).cast_mut(), sel!(nextDrawable), imp, c"@@:".as_ptr());
        }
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
        until: None,
        each,
        next: 0.0,
        cpu: 0.0,
        waker,
        started,
        wall: started,
        gpu_from: 0,
        lose: std::env::var_os("BENCH_LOSE").is_some(),
    })?;
    Ok(())
}

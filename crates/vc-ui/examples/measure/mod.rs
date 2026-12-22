//! Measures a real window: when pictures were shown, and what they cost. On macOS the times are those at
//! which each picture reached the display, as Core Animation reports them.
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};
use vc_ui::{
    app::{FrameInfo, Waker},
    render::Renderer,
};

#[derive(Default)]
struct Log {
    frames: Vec<FrameInfo>,
    /// When pictures were shown, in seconds.
    shown: Vec<f64>,
}
static LOG: Mutex<Log> = Mutex::new(Log { frames: Vec::new(), shown: Vec::new() });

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

pub fn load() -> f64 {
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

/// One part of a script.
pub struct Part {
    pub name: &'static str,
    until: Instant,
    wall: Instant,
    cpu: f64,
    gpu_from: usize,
}

impl Part {
    /// Starts measuring, and wakes the window when `each` is over. `gpu_from` is how many times of the GPU
    /// are known already: [`Renderer::gpu_times`].
    pub fn begin(name: &'static str, each: Duration, waker: &Waker, gpu_from: usize) -> Self {
        *LOG.lock().unwrap() = Log::default();
        let waker = waker.clone();
        std::thread::spawn(move || {
            std::thread::sleep(each + Duration::from_millis(5));
            waker.wake()
        });
        Self { name, until: Instant::now() + each, wall: Instant::now(), cpu: cpu_seconds(), gpu_from }
    }
    pub fn over(&self) -> bool {
        Instant::now() >= self.until
    }

    pub fn report(&self, gfx: &Renderer) {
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
            self.name,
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

/// Call from [`vc_ui::app::App::frame_done`].
pub fn frame_done(info: &FrameInfo) {
    LOG.lock().unwrap().frames.push(*info)
}

/// Call once, when there is a window.
pub fn watch() {
    #[cfg(target_os = "macos")]
    shown::watch();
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

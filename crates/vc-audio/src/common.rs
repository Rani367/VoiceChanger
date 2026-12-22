//! What the hardware backends share: counters, event fan-out and the engine's worker thread.

use crate::backend::*;
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering::*},
        mpsc::Sender,
    },
    time::Duration,
};

pub type Subscribers = Arc<Mutex<Vec<Sender<DeviceEvent>>>>;

pub fn broadcast(subs: &Subscribers, e: DeviceEvent) {
    subs.lock().unwrap().retain(|s| s.send(e.clone()).is_ok());
}

/// Written by one IO thread, read by anyone.
#[derive(Default)]
pub struct Counters {
    pub callbacks: AtomicU64,
    pub frames: AtomicU64,
    pub overloads: AtomicU64,
    pub rejected: AtomicU64,
    pub max_callback: AtomicU64,
    pub max_jitter: AtomicU64,
    pub last_frames: AtomicU64,
}

/// Raises a maximum stored as the bits of an `f64`. Single writer.
pub fn raise(a: &AtomicU64, v: f64) {
    if v > f64::from_bits(a.load(Relaxed)) {
        a.store(v.to_bits(), Relaxed);
    }
}

impl Counters {
    pub fn stats(&self) -> StreamStats {
        StreamStats {
            callbacks: self.callbacks.load(Relaxed),
            frames: self.frames.load(Relaxed),
            overloads: self.overloads.load(Relaxed),
            rejected: self.rejected.load(Relaxed),
            max_callback_seconds: f64::from_bits(self.max_callback.load(Relaxed)),
            max_jitter_seconds: f64::from_bits(self.max_jitter.load(Relaxed)),
            last_block_frames: self.last_frames.load(Relaxed) as u32,
        }
    }
}

/// How the engine's worker thread is scheduled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WorkerPriority {
    /// macOS: real-time with the block length as its period. Windows: MMCSS "Pro Audio". Waiting for
    /// a GPU or Neural Engine inside `process` is fine; burning a core for more than half of the
    /// period is not.
    #[default]
    RealTime,
    /// The highest normal priority.
    UserInteractive,
}

/// Makes this thread treat numbers far too small to hear (below 1e-38) as zero. Filters that ring out
/// produce them for seconds, and many processors need a hundred times as long for each.
pub fn flush_tiny_numbers() {
    use std::arch::asm;
    // SAFETY: only the bits for flushing change, only in this thread, and every other rule of
    // arithmetic stays. Rust does not promise which tiny results come out then; nobody here asks.
    #[cfg(target_arch = "aarch64")]
    unsafe {
        asm!("mrs {v}, fpcr", "orr {v}, {v}, #0x1000000", "msr fpcr, {v}", v = out(reg) _, options(nomem, nostack));
    }
    #[cfg(target_arch = "x86_64")]
    unsafe {
        let mut v = 0u32;
        asm!("stmxcsr [{p}]", "or dword ptr [{p}], 0x8040", "ldmxcsr [{p}]", p = in(reg) &raw mut v, options(nostack));
    }
}

pub struct ThreadWorker {
    thread: Option<std::thread::JoinHandle<()>>,
    stop: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
}

impl ThreadWorker {
    /// `enter` runs on the new thread and sets its priority; what it returns lives as long as the
    /// thread works.
    pub fn spawn<G>(name: &str, now: fn() -> f64, enter: impl FnOnce() -> G + Send + 'static, mut work: Box<dyn Work>) -> Result<Self> {
        let (stop, failed) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (s, f) = (stop.clone(), failed.clone());
        let body = move || {
            flush_tiny_numbers();
            let _priority = enter();
            let r = catch_unwind(AssertUnwindSafe(|| {
                while !s.load(Relaxed) {
                    while !s.load(Relaxed) && work.prepare() {
                        work.publish(now());
                    }
                    std::thread::park_timeout(Duration::from_millis(100));
                }
            }));
            f.store(r.is_err(), Relaxed);
        };
        let thread = std::thread::Builder::new().name(name.into()).spawn(body).map_err(|e| AudioError::Os("thread", e.raw_os_error().unwrap_or(-1)))?;
        Ok(Self { thread: Some(thread), stop, failed })
    }
}

impl Worker for ThreadWorker {
    fn waker(&self) -> Waker {
        // An atomic swap, plus a wake-up call when the thread sleeps: a semaphore signal on macOS,
        // WakeByAddressSingle on Windows.
        let t = self.thread.as_ref().unwrap().thread().clone();
        Arc::new(move || t.unpark())
    }
    fn failed(&self) -> bool {
        self.failed.load(Relaxed)
    }
}

impl Drop for ThreadWorker {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(t) = self.thread.take() {
            t.thread().unpark();
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiny_numbers_become_zero() {
        use std::hint::black_box;
        let half = || (black_box(f32::MIN_POSITIVE) * black_box(0.5), black_box(f32::from_bits(1)) + black_box(0.0));
        let there = std::thread::spawn(move || {
            flush_tiny_numbers();
            half()
        });
        assert_eq!(there.join().unwrap(), (0.0, 0.0));
        assert_eq!(half(), (f32::MIN_POSITIVE / 2.0, f32::from_bits(1)), "other threads keep them");
    }

    #[test]
    fn a_dead_worker_is_reported() {
        struct Dies;
        impl Work for Dies {
            fn prepare(&mut self) -> bool {
                panic!("test")
            }
            fn publish(&mut self, _: f64) {}
        }
        let w = ThreadWorker::spawn("t", || 0.0, || (), Box::new(Dies)).unwrap();
        for _ in 0..200 {
            if w.failed() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("not reported");
    }
}

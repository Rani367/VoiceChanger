//! The WASAPI backend on a real Windows system. Real outputs receive digital silence only, and no
//! real microphone is opened; the last test sends a quiet tone through a virtual cable.
//!
//! ```text
//! cargo test --release -p vc-audio --test windows_live -- --ignored --test-threads=1 --nocapture
//! ```
//!
//! What the computer does not have is skipped with a message, or fails if VC_AUDIO_REQUIRE is set
//! to a list of "output" and "cable". `scripts/windows-check.ps1` runs this and more.
#![cfg(windows)]

use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    sync::{Arc, Mutex, atomic::{AtomicU64, Ordering::*}},
    time::Duration,
};
use vc_audio::{synthetic::*, wasapi::*, *};

// ---- allocations per thread ---------------------------------------------------------------------

struct Counting;
thread_local!(static ALLOCATIONS: Cell<u64> = const { Cell::new(0) });
fn count() {
    let _ = ALLOCATIONS.try_with(|a| a.set(a.get() + 1));
}
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        count();
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        count();
        unsafe { System.dealloc(p, l) }
    }
}
#[global_allocator]
static A: Counting = Counting;

// ---- helpers ------------------------------------------------------------------------------------

fn missing(what: &str) {
    let required = std::env::var("VC_AUDIO_REQUIRE").unwrap_or_default();
    assert!(!required.contains(what), "this computer has no {what}");
    eprintln!("SKIPPED: this computer has no {what}");
}

fn output(b: &Wasapi) -> Option<DeviceInfo> {
    let d = b.default_device(Direction::Output).unwrap().map(|u| b.device(&u).unwrap());
    if d.is_none() {
        missing("output");
    }
    d
}

fn cfg(uid: &str, frames: u32) -> StreamConfig {
    StreamConfig { uid: uid.into(), buffer_frames: frames, channel: 0 }
}

type Stamps = Vec<(BlockTime, usize)>;

/// Plays zeros and keeps the time stamps. Reserves room first: IO threads must not allocate.
struct Silence {
    stamps: Stamps,
    /// Allocations of the IO thread when block 20 began, and now.
    allocations: [u64; 2],
    home: Arc<Mutex<Option<(Stamps, u64)>>>,
}
impl OutputSource for Silence {
    fn render(&mut self, t: &BlockTime, x: &mut [f32]) {
        x.fill(0.0);
        let a = ALLOCATIONS.with(Cell::get);
        if self.stamps.len() <= 20 {
            self.allocations[0] = a;
        }
        self.allocations[1] = a;
        if self.stamps.len() < self.stamps.capacity() {
            self.stamps.push((*t, x.len()));
        }
    }
}
impl Drop for Silence {
    fn drop(&mut self) {
        *self.home.lock().unwrap() = Some((std::mem::take(&mut self.stamps), self.allocations[1] - self.allocations[0]));
    }
}

/// Opens an output, plays silence, checks everything that can be checked without ears.
fn play(b: &Wasapi, uid: &str, frames: u32, seconds: f64) {
    let home = Arc::new(Mutex::new(None));
    let h = home.clone();
    let s = b.open_output(&cfg(uid, frames), Box::new(move |_| Box::new(Silence { stamps: Vec::with_capacity(100_000), allocations: [0; 2], home: h }))).unwrap();
    // A shared test machine can sleep much longer than asked, so compare with the time that passed.
    let t = b.now();
    b.sleep(Duration::from_secs_f64(seconds));
    let seconds = b.now() - t;
    let (i, st) = (s.info().clone(), s.stats());
    let t = b.now();
    drop(s);
    let closing = b.now() - t;
    let (stamps, allocations) = home.lock().unwrap().take().expect("the callback was not freed on close");
    println!("asked {frames}: {}\n  {st:?}, closed in {:.0} ms", i.detail, closing * 1e3);

    let expected = seconds * i.rate;
    assert!((st.frames as f64 / expected - 1.0).abs() < 0.1, "{} frames instead of {expected}", st.frames);
    assert_eq!((st.rejected, allocations), (0, 0), "rejected blocks, allocations on the IO thread");
    assert!(closing < 0.5);

    // After half a second the stamps must follow the device clock: one straight line.
    let first = stamps[0].0.now;
    let v: Vec<_> = stamps.iter().filter(|s| s.0.now > first + 0.5).collect();
    let (a, z) = (v[0].0, v[v.len() - 1].0);
    let spf = (z.host_time - a.host_time) / (z.sample_time - a.sample_time);
    let worst = v.iter().map(|(t, _)| (t.host_time - a.host_time - (t.sample_time - a.sample_time) * spf).abs()).fold(0.0, f64::max);
    let lead = v.iter().fold((f64::MAX, f64::MIN), |l, (t, _)| (l.0.min(t.host_time - t.now), l.1.max(t.host_time - t.now)));
    let breaks = v.windows(2).filter(|w| w[1].0.sample_time - w[0].0.sample_time != w[0].1 as f64).count();
    println!("  clock {:+.0} ppm, stamps within {:.3} ms of a line, played {:.1} to {:.1} ms after writing, {breaks} breaks", (1.0 / (spf * i.rate) - 1.0) * 1e6, worst * 1e3, lead.0 * 1e3, lead.1 * 1e3);
    assert!((spf * i.rate - 1.0).abs() < 2e-3 && worst < 0.003 && lead.0 > 0.0 && lead.1 < 0.5 && breaks == 0);
}

// ---- tests --------------------------------------------------------------------------------------

#[test]
#[ignore = "needs Windows audio"]
fn devices_are_listed_and_found_again() {
    let b = Wasapi::new();
    let all = b.devices().unwrap();
    for d in &all {
        println!("{d:?}");
        assert_eq!(b.device(&d.uid).unwrap(), *d);
        assert!(!d.name.is_empty() && (8000.0..=768_000.0).contains(&d.rate) && d.input.is_some() != d.output.is_some());
        let e = d.input.as_ref().or(d.output.as_ref()).unwrap();
        assert!(e.channels > 0 && e.buffer_frames > 0 && e.buffer_range.0 <= e.buffer_frames, "{e:?}");
    }
    if all.is_empty() {
        missing("output");
    }
    for bad in ["", "{0.0.0.00000000}.{00000000-0000-0000-0000-000000000000}", VIRTUAL_MIC_UID] {
        assert_eq!(b.device(bad), Err(AudioError::NoSuchDevice(bad.into())));
    }
    println!("cables: {:#?}", b.cables().unwrap());
}

#[test]
#[ignore = "needs Windows audio"]
fn callers_may_live_in_any_apartment() {
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    // A window's thread is a single-threaded apartment.
    std::thread::spawn(|| {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.unwrap();
        let b = Wasapi::new();
        b.devices().unwrap();
        let _events = b.events().unwrap();
        if let Some(d) = output(&b) {
            play(&b, &d.uid, 128, 1.0);
        }
        drop(b);
        unsafe { CoUninitialize() };
    })
    .join()
    .unwrap();
}

#[test]
#[ignore = "needs Windows audio"]
fn silence_keeps_time_in_every_mode() {
    let b = Wasapi::new();
    let Some(d) = output(&b) else { return };
    for frames in [0, 128, 256, 100_000] {
        play(&b, &d.uid, frames, 4.0);
    }
    b.set_options(&d.uid, Options { raw: true, exclusive: false });
    play(&b, &d.uid, 0, 3.0);
    // Interrupts other programs for three seconds, or falls back and says why.
    b.set_options(&d.uid, Options { raw: false, exclusive: true });
    play(&b, &d.uid, 0, 3.0);
}

#[test]
#[ignore = "needs Windows audio"]
fn opening_and_closing_leaves_nothing_behind() {
    struct Canary(Arc<AtomicU64>);
    impl OutputSource for Canary {
        fn render(&mut self, _: &BlockTime, x: &mut [f32]) {
            x.fill(0.0);
        }
    }
    impl Drop for Canary {
        fn drop(&mut self) {
            self.0.fetch_add(1, Relaxed);
        }
    }
    let b = Wasapi::new();
    let Some(d) = output(&b) else { return };
    let freed = Arc::new(AtomicU64::new(0));
    for k in 0..25u64 {
        let open = || b.open_output(&cfg(&d.uid, 128), Box::new(|_| Box::new(Canary(freed.clone())))).unwrap();
        let two = [open(), open()];
        b.sleep(Duration::from_millis(k * 7 % 40));
        drop(two);
        assert_eq!(freed.load(Relaxed), 2 * (k + 1));
    }
    // The other direction does not exist on a playback endpoint.
    assert_eq!(b.open_input(&cfg(&d.uid, 128), Box::new(|_| unreachable!())).err(), Some(AudioError::NoSuchDirection(d.uid.clone(), Direction::Input)));
}

#[test]
#[ignore = "needs Windows audio"]
fn a_session_runs_on_a_real_clock() {
    struct Through;
    impl Processor for Through {
        fn block_frames(&self) -> usize {
            480
        }
        fn process(&mut self, x: &[f32], y: &mut [f32]) {
            y.copy_from_slice(x);
        }
    }
    let native = Wasapi::new();
    if output(&native).is_none() {
        return;
    }
    // Everything sent to the real output is replaced by zeros.
    let b = Arc::new(Synthetic::new(native, 50.0, Arc::new(|t| (t * 3000.0).sin() as f32 * 0.5), None));
    let mut s = Session::new(b.clone(), Box::new(Through), SessionConfig::default()).unwrap();
    s.set_input(Route::Uid(SYNTHETIC_MIC_UID.into()));
    s.set_output(Slot::VirtualMic, Route::Off);
    s.set_output(Slot::Monitor, Route::Default);
    s.start();
    for _ in 0..500 {
        b.sleep(Duration::from_millis(20));
        for n in s.tick() {
            println!("{n:?}");
        }
    }
    let (p, l) = (s.playout(Slot::Monitor), s.latency(Slot::Monitor));
    println!("{p:?}\n{l:?}\n{:?}", s.output_stream(Slot::Monitor));
    assert_eq!(p.state, PlayoutState::Playing);
    assert!(l.unwrap().total() < 0.2 && p.underruns <= 2 && p.ppm.abs() < 1500.0);
}

#[test]
#[ignore = "needs a virtual cable"]
fn a_virtual_cable_carries_a_tone() {
    let b = Wasapi::new();
    let Some(c) = b.cables().unwrap().into_iter().find(|c| c.known) else { return missing("cable") };
    let r = match probe::test_cable(&b, &c, 5.0, 128) {
        Err(AudioError::MicrophoneDenied) => panic!("Windows blocks the microphone: Settings > Privacy & security > Microphone > Let desktop apps access your microphone"),
        r => r.unwrap(),
    };
    println!("{r:#?}");
    assert!(r.is_clean() && r.latency.is_some_and(|l| (0.0..0.1).contains(&l)), "the tone was damaged or late");
    // The test before this one ended on silence too, so nothing old may come out.
    let again = probe::test_cable(&b, &c, 1.0, 128).unwrap();
    assert_eq!(again.leftover, 0.0, "the cable played something old");
    assert_eq!((r.played.rejected, r.captured.rejected), (0, 0));
}

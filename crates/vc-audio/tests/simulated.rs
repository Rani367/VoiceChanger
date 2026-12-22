//! The whole session against simulated hardware with drifting clocks. No sound, no microphone.
//!
//! The microphone hears two sines. The converter passes them through (as any converter it only sees
//! blocks), and a meter at the ear end checks three things sample by sample:
//! * glitches: a filter that cancels both sines leaves only clicks, gaps and pitch errors;
//! * latency: the phase of both sines gives the true mouth-to-ear delay to a few microseconds, to be
//!   compared with what the session reports;
//! * silence whenever nothing valid can be played.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    f64::consts::TAU,
    sync::{Arc, Mutex, atomic::{AtomicU64, Ordering::*}},
    time::Duration,
};
use vc_audio::{sim::*, *};

// ---- no allocation in audio callbacks -----------------------------------------------------------

struct Checked;
thread_local!(static IN_CALLBACK: Cell<bool> = const { Cell::new(false) });
thread_local!(static ALLOCATIONS: Cell<u64> = const { Cell::new(0) });
fn count() {
    if IN_CALLBACK.try_with(|c| c.get()).unwrap_or(false) {
        ALLOCATIONS.with(|a| a.set(a.get() + 1));
    }
}
unsafe impl GlobalAlloc for Checked {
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
static A: Checked = Checked;

// ---- signal and meter ---------------------------------------------------------------------------

const F: [f64; 2] = [313.0, 997.0];
const AMP: f64 = 0.4;

fn voice(t: f64) -> f32 {
    (F.iter().map(|f| (TAU * f * t).sin()).sum::<f64>() * AMP) as f32
}

/// Passes audio through unchanged.
struct Through(usize);
impl Processor for Through {
    fn block_frames(&self) -> usize {
        self.0
    }
    fn process(&mut self, x: &[f32], y: &mut [f32]) {
        y.copy_from_slice(x);
    }
}

#[derive(Clone, Copy, Debug)]
struct Window {
    /// Start of the window, simulated host time.
    time: f64,
    /// True delay minus `Meter::expected`, seconds.
    error: f64,
    /// Level of the signal against full level.
    level: f64,
    /// Largest output of the cancelling filter in this window, full scale = 1.
    residual: f64,
}

#[derive(Default)]
struct Meter {
    rate: f64,
    hist: [f64; 5],
    seen: u64,
    /// Normal equations of the sine fit.
    ata: [[f64; 4]; 4],
    atb: [f64; 4],
    n: usize,
    start: f64,
    worst: f64,
    expected: f64,
    /// Takes effect with the next window.
    next_expected: f64,
    windows: Vec<Window>,
    first_sound: Option<f64>,
    max_step: f64,
    last: f64,
    peak: f64,
}

fn solve(mut a: [[f64; 4]; 4], mut b: [f64; 4]) -> [f64; 4] {
    for i in 0..4 {
        let p = a[i][i];
        a[i][i..].iter_mut().for_each(|x| *x /= p);
        b[i] /= p;
        for k in 0..4 {
            if k != i {
                let f = a[k][i];
                for j in i..4 {
                    a[k][j] -= f * a[i][j];
                }
                b[k] -= f * b[i];
            }
        }
    }
    b
}

impl Meter {
    fn new(rate: f64, expected: f64) -> Self {
        Self { rate, expected, next_expected: expected, ..Default::default() }
    }

    fn feed(&mut self, p: &Played) {
        let c: Vec<f64> = F.iter().map(|f| 2.0 * (TAU * f / self.rate).cos()).collect();
        // (1 - c0 z + z^2)(1 - c1 z + z^2)
        let h = [1.0, -(c[0] + c[1]), 2.0 + c[0] * c[1], -(c[0] + c[1]), 1.0];
        for (i, &s) in p.samples.iter().enumerate() {
            let (t, s) = (p.time + i as f64 * p.seconds_per_frame, s as f64);
            if s != 0.0 && self.first_sound.is_none() {
                self.first_sound = Some(t);
            }
            self.max_step = self.max_step.max((s - self.last).abs());
            self.last = s;
            self.peak = self.peak.max(s.abs());
            self.hist.rotate_right(1);
            self.hist[0] = s;
            self.seen += 1;
            if self.seen > 4 {
                self.worst = self.worst.max(self.hist.iter().zip(h).map(|(a, b)| a * b).sum::<f64>().abs());
            }
            if self.n == 0 {
                self.start = t;
                self.expected = self.next_expected;
            }
            let r = t - self.expected;
            let v = [(TAU * F[0] * r).sin(), (TAU * F[0] * r).cos(), (TAU * F[1] * r).sin(), (TAU * F[1] * r).cos()];
            for a in 0..4 {
                for b in 0..4 {
                    self.ata[a][b] += v[a] * v[b];
                }
                self.atb[a] += v[a] * s;
            }
            self.n += 1;
            if self.n as f64 >= 0.1 * self.rate {
                let x = solve(self.ata, self.atb);
                // sin(w(t - expected - extra)): phase = -w*extra
                let extra = [-x[1].atan2(x[0]) / (TAU * F[0]), -x[3].atan2(x[2]) / (TAU * F[1])];
                // One sine alone cannot tell errors of whole periods apart; both agreeing leaves
                // only multiples of one second.
                let error = if extra[0].abs() > extra[1].abs() { extra[0] } else { extra[1] };
                let level = (x[2] * x[2] + x[3] * x[3]).sqrt() / AMP;
                self.windows.push(Window { time: self.start, error, level, residual: self.worst });
                (self.ata, self.atb, self.n, self.worst) = ([[0.0; 4]; 4], [0.0; 4], 0, 0.0);
            }
        }
    }
}

/// A failed assertion elsewhere must not hide itself behind a poisoned lock.
fn lock(m: &Mutex<Meter>) -> std::sync::MutexGuard<'_, Meter> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn meter(sim: &SimBackend, uid: &str, rate: f64, expected: f64) -> Arc<Mutex<Meter>> {
    let m = Arc::new(Mutex::new(Meter::new(rate, expected)));
    let c = m.clone();
    sim.listen(uid, Box::new(move |p| lock(&c).feed(p)));
    m
}

fn rig(seed: u64, mic: SimDevice, sink: SimDevice, monitor: Option<SimDevice>) -> SimBackend {
    set_real_time_hook(|on| IN_CALLBACK.with(|c| c.set(on)));
    let sim = SimBackend::new(seed);
    sim.set_signal(&mic.info.uid, Arc::new(voice));
    sim.plug(mic);
    sim.plug(sink);
    if let Some(m) = monitor {
        sim.plug(m);
    }
    sim
}

fn sink() -> SimDevice {
    let mut d = SimDevice::new(VIRTUAL_SINK_UID, Direction::Output, 48000.0);
    d.info.hidden = true;
    d.info.transport = Transport::Virtual;
    let e = d.info.output.as_mut().unwrap();
    (e.device_latency, e.safety_offset, e.stream_latency) = (0, 0, 0);
    d
}

fn run(sim: &SimBackend, s: &mut Session, seconds: f64) -> Vec<Notice> {
    let mut n = Vec::new();
    for _ in 0..(seconds / 0.05).round() as usize {
        sim.sleep(Duration::from_millis(50));
        n.extend(s.tick());
    }
    n
}

const DB: fn(f64) -> f64 = |x| 20.0 * x.max(1e-12).log10();

struct Case {
    name: &'static str,
    mic_ppm: f64,
    out_ppm: f64,
    wander: f64,
    rate: f64,
    block: usize,
    /// Computing time per block: mean and random extra, seconds.
    cost: (f64, f64),
}

/// Ten simulated minutes. Returns a line for the report.
fn long_run(c: &Case) -> String {
    let mut mic = SimDevice::new("mic", Direction::Input, 48000.0).ppm(c.mic_ppm);
    mic.info.input.as_mut().unwrap().stream_latency = 1439;
    let mut speaker = SimDevice::new("speaker", Direction::Output, c.rate).ppm(c.out_ppm);
    mic.wander = (c.wander, 97.0);
    speaker.wander = (c.wander, 61.0);
    for d in [&mut mic, &mut speaker] {
        d.timestamp_noise = 3e-6;
        d.jitter = Jitter { mean: 60e-6, spike_p: 0.001, spike_max: 0.7e-3 };
    }
    let sim = rig(7, mic, sink(), Some(speaker));
    let mut rng = Rng::new(99);
    let (a, b) = c.cost;
    sim.set_cost(Box::new(move |_| a + b * rng.uniform()));
    let mut s = Session::new(Arc::new(sim.clone()), Box::new(Through(c.block)), SessionConfig::default()).unwrap();
    s.set_output(Slot::Monitor, Route::Uid("speaker".into()));
    s.start();
    run(&sim, &mut s, 3.0);

    let meters: Vec<_> = SLOTS
        .into_iter()
        .map(|slot| {
            let (info, _) = s.output_stream(slot).unwrap();
            let (uid, rate) = (info.uid.clone(), info.rate);
            let l = s.latency(slot).expect("playing").total();
            (slot, meter(&sim, &uid, rate, l))
        })
        .collect();

    // Compare true and reported latency every simulated second.
    let (mut line, mut compared) = (String::new(), 0);
    let mut worst_report = [0.0f64; 2];
    let mut delays = [(f64::MAX, 0.0f64); 2];
    let mut headroom = [(f64::MAX, f64::MIN); 2];
    let mut fill = [(f64::MAX, f64::MIN); 2];
    for _ in 0..597 {
        run(&sim, &mut s, 1.0);
        for (i, (slot, m)) in meters.iter().enumerate() {
            let l = s.latency(*slot).unwrap_or_else(|| panic!("{}: {slot:?} stopped playing: {:?}", c.name, s.playout(*slot)));
            let w = *lock(m).windows.last().unwrap();
            // The report is a moment, the window lasts 0.1 s: compare while the delay stands still.
            if (lock(m).expected - l.total()).abs() < 20e-6 {
                compared += 1;
                worst_report[i] = worst_report[i].max(w.error.abs());
            }
            lock(m).next_expected = l.total();
            delays[i] = (delays[i].0.min(l.total()), delays[i].1.max(l.total()));
            let p = s.playout(*slot);
            let h = p.delay - p.required;
            headroom[i] = (headroom[i].0.min(h), headroom[i].1.max(h));
            fill[i] = (fill[i].0.min(p.fill), fill[i].1.max(p.fill));
        }
    }
    for (i, (slot, m)) in meters.iter().enumerate() {
        let m = lock(m);
        let (p, l) = (s.playout(*slot), s.latency(*slot).unwrap());
        let glitch = m.windows.iter().skip(1).map(|w| w.residual).fold(0.0, f64::max);
        let level = m.windows.iter().skip(1).map(|w| w.level).fold(f64::MAX, f64::min);
        assert_eq!((p.underruns, p.resyncs), (0, 0), "{} {slot:?} {:?}", c.name, m.windows.iter().filter(|w| w.level < 0.98).map(|w| (w.time, w.level)).collect::<Vec<_>>());
        assert!(m.windows.len() > 5900, "{}", m.windows.len());
        assert!(glitch < 1e-3, "{} {slot:?}: click of {:.1} dBFS", c.name, DB(glitch));
        // A delay change of 1 ms/s inside a 0.1 s window blurs the fit by up to 2 %.
        assert!(level > 0.98, "{} {slot:?}: level {level}", c.name);
        assert!(worst_report[i] < 60e-6, "{} {slot:?}: latency report off by {} us", c.name, worst_report[i] * 1e6);
        assert!(headroom[i].1 - headroom[i].0 < 0.004, "{} {slot:?}: headroom {:?}", c.name, headroom[i]);
        // One engine block, its computing time and one output buffer is all that may pile up.
        let most = c.block as f64 / 48000.0 + c.cost.0 + c.cost.1 + 0.012;
        assert!(fill[i].0 > 0.0 && fill[i].1 < most, "{} {slot:?}: fill {:?}", c.name, fill[i]);
        line += &format!(
            "{:<28} {:<10} total {:6.2} ms (min {:.2} max {:.2})  engine part {:5.2} ms  report error {:4.1} us  residual {:6.1} dBFS  ring {:.1}..{:.1} ms\n",
            c.name, format!("{slot:?}"), l.total() * 1e3, delays[i].0 * 1e3, delays[i].1 * 1e3, l.engine * 1e3, worst_report[i] * 1e6, DB(glitch), fill[i].0 * 1e3, fill[i].1 * 1e3
        );
    }
    assert!(compared > 100, "{compared}");
    let (_, st) = s.input_stream().unwrap();
    assert!(st.callbacks as f64 > 590.0 * 48000.0 / 128.0);
    assert_eq!(s.engine().skips.load(Relaxed), 0);
    assert_eq!(ALLOCATIONS.get(), 0, "allocation in an audio callback");
    line
}

#[test]
fn ten_minutes_with_drift_and_jitter() {
    let cases = [
        Case { name: "+200/-200 ppm, 10 ms block", mic_ppm: 200.0, out_ppm: -200.0, wander: 0.0, rate: 48000.0, block: 480, cost: (0.003, 0.002) },
        Case { name: "-200/+200 ppm, 40 ms block", mic_ppm: -200.0, out_ppm: 200.0, wander: 0.0, rate: 48000.0, block: 1920, cost: (0.015, 0.006) },
        Case { name: "wander 20 ppm, 44.1k monitor", mic_ppm: 50.0, out_ppm: -80.0, wander: 20.0, rate: 44100.0, block: 960, cost: (0.006, 0.004) },
    ];
    let lines: Vec<String> = std::thread::scope(|sc| cases.iter().map(|c| sc.spawn(move || long_run(c))).collect::<Vec<_>>().into_iter().map(|h| h.join().unwrap()).collect());
    println!("{}", lines.concat());
}

/// The instruments must be able to fail.
#[test]
fn instruments_notice_faults() {
    let play = |cut: usize, late: f64, gain: f64| {
        let mut m = Meter::new(48000.0, 0.05);
        let mut x: Vec<f32> = (0..48000).map(|i| (gain * voice(i as f64 / 48000.0 - 0.05 - late) as f64) as f32).collect();
        x.drain(24000..24000 + cut);
        m.feed(&Played { time: 0.0, seconds_per_frame: 1.0 / 48000.0, samples: &x });
        (m.windows.iter().map(|w| w.residual).fold(0.0, f64::max), m.windows[0].error)
    };
    let (clean, e) = play(0, 0.0, 1.0);
    assert!(clean < 1e-5 && e.abs() < 1e-7, "{clean} {e}");
    assert!(play(1, 0.0, 1.0).0 > 1e-3, "one lost sample: {:.1} dBFS", DB(play(1, 0.0, 1.0).0));
    for late in [100e-6, 1e-3, 1.0 / F[0], 1.0 / F[1]] {
        assert!(play(0, late, 1.0).1.abs() > 60e-6, "{late}");
    }
    IN_CALLBACK.set(true);
    drop(std::hint::black_box(vec![1u8; 100]));
    IN_CALLBACK.set(false);
    assert_eq!(ALLOCATIONS.get(), 2);
}

// ---- trouble ------------------------------------------------------------------------------------

/// Largest honest sample-to-sample step of the test signal, plus 10 %.
const SMOOTH: f64 = 1.1 * AMP * TAU * (F[0] + F[1]) / 48000.0;

fn session(sim: &SimBackend, p: Box<dyn Processor>) -> Session {
    let mut s = Session::new(Arc::new(sim.clone()), p, SessionConfig::default()).unwrap();
    s.set_output(Slot::Monitor, Route::Default);
    s.start();
    s
}

fn usual(seed: u64) -> SimBackend {
    rig(seed, SimDevice::new("mic", Direction::Input, 48000.0).ppm(40.0), sink(), Some(SimDevice::new("speaker", Direction::Output, 48000.0).ppm(-30.0)))
}

/// A stalled engine makes a gap, never a click. One long stall must not raise the latency for good;
/// a stall that keeps coming back must.
#[test]
fn engine_stalls_are_silent_gaps() {
    let sim = usual(1);
    let stall = Arc::new(AtomicU64::new(0));
    let k = stall.clone();
    sim.set_cost(Box::new(move |_| if k.swap(0, Relaxed) != 0 { 0.2 } else { 0.002 }));
    let mut s = session(&sim, Box::new(Through(480)));
    let m = meter(&sim, VIRTUAL_SINK_UID, 48000.0, 0.05);
    run(&sim, &mut s, 3.0);
    let before = s.playout(Slot::VirtualMic);
    assert_eq!((before.state, before.underruns), (PlayoutState::Playing, 0));

    stall.store(1, Relaxed);
    run(&sim, &mut s, 1.0);
    let once = s.playout(Slot::VirtualMic);
    assert_eq!((once.state, once.underruns), (PlayoutState::Playing, 1));
    assert!((once.delay - before.delay).abs() < 0.003, "{} -> {}", before.delay, once.delay);

    for _ in 0..3 {
        stall.store(1, Relaxed);
        run(&sim, &mut s, 2.0);
    }
    let grown = s.playout(Slot::VirtualMic);
    assert!(grown.delay > 0.2, "{}", grown.delay);
    stall.store(1, Relaxed);
    run(&sim, &mut s, 2.0);
    assert_eq!(s.playout(Slot::VirtualMic).underruns, grown.underruns, "the grown delay covers the stall");

    // Pauses in the speech give the latency back once the stalls are over.
    sim.set_signal("mic", Arc::new(|t| if t.rem_euclid(3.0) < 0.5 { 0.0 } else { voice(t) }));
    run(&sim, &mut s, 26.0);
    let end = s.playout(Slot::VirtualMic);
    assert!((end.delay - before.delay).abs() < 0.003, "{} -> {}", before.delay, end.delay);
    let m = lock(&m);
    assert!(m.max_step < SMOOTH, "click: step {:.3} against {SMOOTH:.3}", m.max_step);
    assert_eq!(ALLOCATIONS.get(), 0);
}

/// The converter outputs digital silence, so any other value heard would be the raw microphone.
#[test]
fn raw_microphone_never_reaches_an_output() {
    struct Mute;
    impl Processor for Mute {
        fn block_frames(&self) -> usize {
            256
        }
        fn process(&mut self, x: &[f32], _: &mut [f32]) {
            assert_eq!(x.len(), 256);
        }
    }
    let sim = usual(2);
    sim.plug(SimDevice::new("usb", Direction::Input, 44100.0));
    sim.set_signal("usb", Arc::new(voice));
    let mut rng = Rng::new(5);
    sim.set_cost(Box::new(move |_| if rng.uniform() < 0.01 { 0.15 * rng.uniform() } else { 0.001 }));
    let mut s = session(&sim, Box::new(Mute));
    let (a, b) = (meter(&sim, VIRTUAL_SINK_UID, 48000.0, 0.05), meter(&sim, "speaker", 48000.0, 0.05));
    for k in 0..20 {
        run(&sim, &mut s, 1.5);
        match k % 5 {
            0 => sim.set_default(Direction::Input, "usb"),
            1 => sim.crash_service(),
            2 => sim.unplug("usb"),
            3 => {
                s.stop();
                s.start();
            }
            _ => {
                sim.plug(SimDevice::new("usb", Direction::Input, 44100.0));
            }
        }
    }
    let (a, b) = (lock(&a), lock(&b));
    assert!(a.seen > 48000 * 20 && b.seen > 48000 * 20);
    assert_eq!((a.peak, b.peak), (0.0, 0.0));
    assert!(s.playout(Slot::VirtualMic).underruns > 0, "the test must have provoked underruns");
}

/// Plugging, unplugging, default changes, rate changes and a restarted audio server.
#[test]
fn devices_come_and_go() {
    let sim = usual(3);
    sim.set_cost(Box::new(|_| 0.002));
    let mut s = session(&sim, Box::new(Through(480)));
    let (mic, spk) = (meter(&sim, VIRTUAL_SINK_UID, 48000.0, 0.05), meter(&sim, "speaker", 48000.0, 0.05));
    let ok = |s: &Session, slot| assert_eq!(s.playout(slot).state, PlayoutState::Playing, "{slot:?} {:?}", s.playout(slot));
    let n = run(&sim, &mut s, 2.0);
    assert!(n.is_empty() || n.iter().all(|n| matches!(n, Notice::Input(Some(_)) | Notice::Output(_, Some(_)))), "{n:?}");
    ok(&s, Slot::VirtualMic);
    ok(&s, Slot::Monitor);

    // Another microphone with another rate becomes the default.
    let mut usb = SimDevice::new("usb", Direction::Input, 44100.0).ppm(-120.0);
    usb.info.transport = Transport::Usb;
    sim.plug(usb);
    sim.set_signal("usb", Arc::new(voice));
    run(&sim, &mut s, 1.0);
    assert_eq!(s.input_stream().unwrap().0.uid, "mic", "a new device alone changes nothing");
    sim.set_default(Direction::Input, "usb");
    let n = run(&sim, &mut s, 2.0);
    assert!(n.contains(&Notice::Input(Some("usb".into()))), "{n:?}");
    ok(&s, Slot::VirtualMic);
    ok(&s, Slot::Monitor);

    // It is pulled out while in use: fall back to the system's next choice.
    sim.unplug("usb");
    run(&sim, &mut s, 2.0);
    assert_eq!(s.input_stream().unwrap().0.uid, "mic");
    ok(&s, Slot::VirtualMic);

    // The system default becomes our own virtual mic: refuse the loop.
    let mut own = SimDevice::new(VIRTUAL_MIC_UID, Direction::Input, 48000.0);
    own.info.transport = Transport::Virtual;
    sim.plug(own);
    sim.set_default(Direction::Input, VIRTUAL_MIC_UID);
    run(&sim, &mut s, 1.0);
    assert_eq!(s.input_stream().unwrap().0.uid, "mic");
    s.set_input(Route::Uid(VIRTUAL_MIC_UID.into()));
    assert_ne!(s.input_stream().map(|i| i.0.uid.clone()), Some(VIRTUAL_MIC_UID.into()));
    s.set_input(Route::Uid("mic".into()));
    run(&sim, &mut s, 1.0);

    // Headphones: the monitor follows the default output, the virtual mic keeps playing.
    let resyncs = s.playout(Slot::VirtualMic).resyncs;
    sim.plug(SimDevice::new("headphones", Direction::Output, 44100.0));
    sim.set_default(Direction::Output, "headphones");
    run(&sim, &mut s, 2.0);
    assert_eq!(s.output_stream(Slot::Monitor).unwrap().0.uid, "headphones");
    ok(&s, Slot::Monitor);
    assert_eq!(s.playout(Slot::VirtualMic).resyncs, resyncs);

    // Another app changes the rate of the device in use.
    sim.set_rate("headphones", 48000.0);
    run(&sim, &mut s, 2.0);
    assert_eq!(s.output_stream(Slot::Monitor).unwrap().0.rate, 48000.0);
    ok(&s, Slot::Monitor);

    // The audio server restarts. That cuts sound off mid-wave and nobody can prevent it, so the
    // meters start over; what follows must be clean.
    sim.crash_service();
    lock(&mic).last = 0.0;
    lock(&spk).last = 0.0;
    run(&sim, &mut s, 2.0);
    ok(&s, Slot::VirtualMic);
    ok(&s, Slot::Monitor);

    // A fixed microphone disappears, then returns.
    sim.unplug("mic");
    let n = run(&sim, &mut s, 1.0);
    assert!(n.contains(&Notice::Input(None)), "{n:?}");
    assert_ne!(s.playout(Slot::VirtualMic).state, PlayoutState::Playing);
    sim.plug(SimDevice::new("mic", Direction::Input, 48000.0));
    run(&sim, &mut s, 2.0);
    ok(&s, Slot::VirtualMic);

    for (m, name) in [(&mic, "virtual mic"), (&spk, "speaker")] {
        let m = lock(m);
        assert!(m.max_step < SMOOTH, "{name}: click, step {:.3} against {SMOOTH:.3}", m.max_step);
    }
    assert_eq!(ALLOCATIONS.get(), 0);
}

/// The way it looks on Windows: the virtual microphone is a cable among ordinary devices, and
/// installing it may have made it the default for everything.
/// A cable plays the last thing it carried to the next listener, so it must end on silence.
#[test]
fn a_cable_is_left_empty() {
    for (transport, at_least) in [(Transport::Virtual, 0.2), (Transport::BuiltIn, 0.0)] {
        let sim = SimBackend::new(12);
        sim.plug(SimDevice::new("mic", Direction::Input, 48000.0));
        sim.set_signal("mic", Arc::new(voice));
        let mut out = SimDevice::new("out", Direction::Output, 48000.0);
        out.info.transport = transport;
        sim.plug(out);
        // Seconds of silence at the end of what the device got, and whether it ever got sound.
        let end = Arc::new(Mutex::new((0.0f64, false)));
        let e = end.clone();
        sim.listen("out", Box::new(move |p: &Played| {
            let mut e = e.lock().unwrap();
            match p.samples.iter().rposition(|x| *x != 0.0) {
                Some(i) => *e = ((p.samples.len() - 1 - i) as f64 * p.seconds_per_frame, true),
                None => e.0 += p.samples.len() as f64 * p.seconds_per_frame,
            }
        }));
        let mut s = Session::new(Arc::new(sim.clone()), Box::new(Through(480)), SessionConfig::default()).unwrap();
        s.set_output(Slot::VirtualMic, Route::Uid("out".into()));
        s.start();
        run(&sim, &mut s, 2.0);
        s.stop();
        let (silence, sounded) = *end.lock().unwrap();
        assert!(sounded && silence >= at_least && silence < at_least + 0.15, "{transport:?}: {silence} s of silence");
    }
}

#[test]
fn a_cable_is_used_and_never_listened_to() {
    let sim = SimBackend::new(11);
    let plug = |uid: &str, d, t| {
        let mut x = SimDevice::new(uid, d, 48000.0);
        x.info.transport = t;
        sim.plug(x);
    };
    plug("cable out", Direction::Input, Transport::Virtual);
    plug("cable in", Direction::Output, Transport::Virtual);
    let cable = |sink: &str, mic: &str, known| Cable { sink: sink.into(), mic: mic.into(), name: mic.into(), known };
    sim.set_cables(vec![cable("cable in", "cable out", true), cable("filter in", "filter out", false)]);
    plug("filter out", Direction::Input, Transport::Virtual);
    plug("filter in", Direction::Output, Transport::Virtual);
    plug("speaker", Direction::Output, Transport::BuiltIn);
    let mut s = Session::new(Arc::new(sim.clone()), Box::new(Through(480)), SessionConfig::default()).unwrap();
    s.set_output(Slot::Monitor, Route::Default);
    s.start();
    let using = |s: &Session| (s.input_stream().map(|x| x.0.uid.clone()), s.output_stream(Slot::VirtualMic).map(|x| x.0.uid.clone()), s.output_stream(Slot::Monitor).map(|x| x.0.uid.clone()));
    let n = run(&sim, &mut s, 1.0);
    // No real microphone yet: the filter is the only input that is not our own.
    assert_eq!(using(&s), (Some("filter out".into()), Some("cable in".into()), None), "{n:?}");
    assert!(n.contains(&Notice::OwnMicAvoided("filter out".into())) && n.iter().filter(|n| **n == Notice::CableIsDefaultOutput("cable out".into())).count() == 1, "{n:?}");
    // A real one arrives.
    plug("mic", Direction::Input, Transport::BuiltIn);
    run(&sim, &mut s, 1.0);
    assert_eq!(using(&s).0, Some("mic".into()));
    // The user repairs the default output: the monitor follows, and there is nothing to warn about.
    sim.set_default(Direction::Output, "speaker");
    let n = run(&sim, &mut s, 1.0);
    assert_eq!(using(&s).2, Some("speaker".into()));
    assert!(!n.iter().any(|n| matches!(n, Notice::CableIsDefaultOutput(_))));
    // Somebody else's virtual microphone is a fine input, unless we play into it ourselves.
    s.set_input(Route::Uid("filter out".into()));
    assert_eq!(using(&s).0, Some("filter out".into()));
    s.set_output(Slot::Monitor, Route::Uid("filter in".into()));
    assert_eq!(using(&s), (Some("mic".into()), Some("cable in".into()), Some("filter in".into())));
    // The monitor and the virtual microphone never share a device.
    s.set_output(Slot::Monitor, Route::Uid("cable in".into()));
    assert_eq!(using(&s).2, None);
    // Without a known cable the slot stays silent instead of guessing.
    sim.set_cables(vec![cable("filter in", "filter out", false)]);
    s.set_output(Slot::Monitor, Route::Off);
    assert_eq!(using(&s).1, None);
    // Our own driver's microphone is refused even while nothing feeds it.
    plug(VIRTUAL_MIC_UID, Direction::Input, Transport::Virtual);
    s.set_input(Route::Uid(VIRTUAL_MIC_UID.into()));
    assert_eq!(using(&s).0, Some("mic".into()));
}

#[test]
fn start_and_stop_without_clicks() {
    let sim = usual(4);
    sim.set_cost(Box::new(|_| 0.002));
    let mut s = session(&sim, Box::new(Through(480)));
    let m = meter(&sim, VIRTUAL_SINK_UID, 48000.0, 0.05);
    let mut waits = Vec::new();
    for _ in 0..20 {
        s.stop();
        assert!(s.output_stream(Slot::VirtualMic).is_none() && s.input_stream().is_none());
        lock(&m).first_sound = None;
        let t = sim.now();
        s.start();
        run(&sim, &mut s, 0.7);
        waits.push(lock(&m).first_sound.expect("sound after start") - t);
    }
    let worst = waits.iter().fold(0.0f64, |a, &b| a.max(b));
    println!("start to first sound: {:.0} ms at most", worst * 1e3);
    assert!(worst < 0.35);
    assert!(lock(&m).max_step < SMOOTH, "{}", lock(&m).max_step);
}

/// Values that are not numbers, and far too loud ones, must not reach other people's ears.
#[test]
fn broken_converter_output_is_contained() {
    struct Broken(u32);
    impl Processor for Broken {
        fn block_frames(&self) -> usize {
            480
        }
        fn process(&mut self, _: &[f32], y: &mut [f32]) {
            self.0 += 1;
            y.fill([f32::NAN, f32::INFINITY, 1e9, 0.0][self.0 as usize % 4]);
        }
    }
    let sim = usual(5);
    let mut s = session(&sim, Box::new(Broken(0)));
    let m = meter(&sim, VIRTUAL_SINK_UID, 48000.0, 0.05);
    run(&sim, &mut s, 3.0);
    let m = lock(&m);
    assert!(m.last.is_finite() && m.peak <= 1.0, "{}", m.peak);
    assert!(s.engine().bad_samples.load(Relaxed) > 0);
}

/// What others hear and what the user hears are separate, and stay in step.
#[test]
fn two_buses() {
    struct Split(Vec<f32>);
    impl Processor for Split {
        fn block_frames(&self) -> usize {
            480
        }
        fn process(&mut self, x: &[f32], y: &mut [f32]) {
            y.copy_from_slice(x);
            self.0.clear();
            self.0.extend(x.iter().map(|x| x * -0.5));
        }
        fn monitor(&mut self, y: &mut [f32]) -> bool {
            y.copy_from_slice(&self.0);
            true
        }
    }
    let sim = usual(8);
    let mut s = session(&sim, Box::new(Split(Vec::with_capacity(480))));
    run(&sim, &mut s, 3.0);
    let meters = SLOTS.map(|slot| {
        let l = s.latency(slot).unwrap().total();
        meter(&sim, &s.output_stream(slot).unwrap().0.uid, 48000.0, l)
    });
    run(&sim, &mut s, 3.0);
    let last = meters.map(|m| *lock(&m).windows.last().unwrap());
    assert!((last[0].level - 1.0).abs() < 0.01 && last[0].error.abs() < 60e-6, "{:?}", last[0]);
    // Turned upside down, so the phase says half a period of either sine; the level says one half.
    assert!((last[1].level - 0.5).abs() < 0.01, "{:?}", last[1]);
    assert_eq!(ALLOCATIONS.get(), 0);
}

/// Every buffer size a device may impose, engine blocks from 64 to 4096, late callbacks included.
#[test]
fn odd_sizes_and_late_callbacks() {
    for (buffer, block, late) in [(15, 64, false), (128, 4096, false), (4096, 64, false), (1000, 333, false), (128, 480, true)] {
        let mut out = SimDevice::new("speaker", Direction::Output, 48000.0).ppm(150.0);
        if late {
            out.jitter = Jitter { mean: 50e-6, spike_p: 0.002, spike_max: 0.012 };
        }
        let sim = rig(6, SimDevice::new("mic", Direction::Input, 48000.0), sink(), Some(out));
        sim.set_cost(Box::new(move |_| block as f64 / 48000.0 * 0.3));
        let cfg = SessionConfig { buffer_frames: buffer, ..Default::default() };
        let mut s = Session::new(Arc::new(sim.clone()), Box::new(Through(block)), cfg).unwrap();
        s.set_output(Slot::Monitor, Route::Default);
        s.start();
        run(&sim, &mut s, 5.0);
        let m = meter(&sim, "speaker", 48000.0, s.latency(Slot::Monitor).unwrap_or_else(|| panic!("{buffer}/{block}: {:?}", s.playout(Slot::Monitor))).total());
        run(&sim, &mut s, 30.0);
        let (p, st) = (s.playout(Slot::Monitor), s.output_stream(Slot::Monitor).unwrap().1);
        println!("buffer {buffer} block {block} late {late}: {:.1} ms, overloads {}, {p:?}", s.latency(Slot::Monitor).unwrap().total() * 1e3, st.overloads);
        assert_eq!(p.state, PlayoutState::Playing);
        if late {
            assert!(st.overloads > 0);
        } else {
            assert_eq!(p.underruns, 0);
            let m = lock(&m);
            let worst = m.windows.iter().map(|w| w.residual).fold(0.0, f64::max);
            assert!(worst < 1e-3, "{buffer}/{block}: {:.1} dBFS", DB(worst));
        }
    }
}

/// What the Windows IO threads do per event must not allocate either. Runs on every system.
#[test]
fn windows_io_passes_do_not_allocate() {
    use vc_audio::{common::Counters, winio::*, winlogic::*};
    struct Port {
        format: Format,
        data: Vec<u8>,
        now: f64,
        served: bool,
    }
    impl RenderPort for Port {
        fn queued(&mut self) -> Hr<u32> {
            Ok(128)
        }
        fn position(&mut self) -> Hr<(u64, u64)> {
            Ok(((self.now * 48000.0) as u64, (self.now * 1e7) as u64))
        }
        fn write(&mut self, n: u32, fill: &mut dyn FnMut(&mut [u8]) -> bool) -> Hr<()> {
            fill(&mut self.data[..n as usize * self.format.block()]);
            Ok(())
        }
    }
    impl CapturePort for Port {
        fn next(&mut self, take: &mut dyn FnMut(&Packet)) -> Hr<bool> {
            self.served = !self.served;
            if self.served {
                let position = (self.now * 48000.0) as u64;
                take(&Packet { data: &self.data[..128 * self.format.block()], frames: 128, flags: 0, position, qpc_hns: (self.now * 1e7) as u64 });
            }
            Ok(self.served)
        }
    }
    struct Quiet;
    impl OutputSource for Quiet {
        fn render(&mut self, _: &BlockTime, x: &mut [f32]) {
            x.fill(0.1);
        }
    }
    impl InputSink for Quiet {
        fn capture(&mut self, _: &BlockTime, _: &[f32]) {}
    }
    let before = ALLOCATIONS.get();
    for sample in [Sample::F32, Sample::I16, Sample::I24, Sample::I32 { valid: 24 }] {
        let format = Format::new(sample, 2, 48000);
        let cfg = IoConfig { format, period: 128, buffer: 512, exclusive: false };
        let mut port = Port { format, data: vec![0; 512 * format.block()], now: 1.0, served: false };
        let counters = [(); 2].map(|_| Arc::new(Counters::default()));
        let mut out = RenderIo::new(cfg, Box::new(Quiet), 48000, 0.0, counters[0].clone(), 1.0);
        let mut inp = CaptureIo::new(cfg, 0, Box::new(Quiet), counters[1].clone(), 1.0);
        for k in 1..2000 {
            // A gap now and then takes the less travelled paths, too.
            port.now += 128.0 / 48000.0 + if k % 500 == 0 { 0.02 } else { 0.0 };
            let now = port.now + 0.003;
            IN_CALLBACK.set(true);
            let r = (out.pass(&mut port, now, || 0.0), inp.pass(&mut port, now, || 0.0));
            IN_CALLBACK.set(false);
            assert_eq!(r, (Ok(Verdict::Fine), Ok(Verdict::Fine)));
        }
        assert!(counters.iter().all(|c| c.stats().callbacks > 1900), "{:?}", counters.each_ref().map(|c| c.stats()));
    }
    assert_eq!(ALLOCATIONS.get(), before);
}

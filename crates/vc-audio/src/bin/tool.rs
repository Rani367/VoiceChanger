//! Hardware checks for the audio layer, on macOS and Windows. Everything sent to a real output is
//! digital silence, and no command opens a real microphone. `cable` and `vmic` use virtual devices
//! only.

use std::{sync::Arc, time::Duration};
use vc_audio::{
    native::host_now,
    ring::ring,
    synthetic::{SYNTHETIC_MIC_UID, Synthetic},
    *,
};

type Res = std::result::Result<(), Box<dyn std::error::Error>>;

fn main() -> Res {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let num = |i: usize, d: f64| a.get(i).and_then(|s| s.parse().ok()).unwrap_or(d);
    match a.first().map(String::as_str) {
        Some("devices") => devices(),
        Some("silence") => silence(num(1, 2.0), num(2, 0.0) as u32),
        Some("session") => session(num(1, 20.0), num(2, 480.0) as usize, num(3, 0.0), a.get(4).is_some_and(|x| x == "normal")),
        Some("hotplug") => hotplug(num(1, 60.0), num(2, 1.0) as u32),
        Some("cycle") => cycle(num(1, 50.0) as usize),
        Some("watch") => watch(num(1, 60.0)),
        Some("cable") => cable(num(1, 10.0), num(2, 128.0) as u32, a.get(3)),
        Some("cable-sweep") => cable_sweep(num(1, 12.0) as usize, num(2, 6.0)),
        #[cfg(target_os = "macos")]
        Some("vmic") => vmic(num(1, 10.0)),
        _ => {
            eprintln!(
                "usage: vc-audio-tool <command>\n\
                 \x20 devices                      list devices and their latencies\n\
                 \x20 silence [seconds] [frames]   play digital silence, with several buffer sizes or just one\n\
                 \x20 session [seconds] [block] [ppm] [normal]  full session: synthetic mic -> engine -> silenced speakers\n\
                 \x20 hotplug [seconds] [losses]   react to devices that come and go (silent); Windows: fails if fewer losses are noticed\n\
                 \x20 cycle [count]                open and close two silent streams again and again\n\
                 \x20 watch [seconds]              print device events\n\
                 \x20 cable [seconds] [frames] [sink]  quiet tone through the virtual microphone or cable, measures it\n\
                 \x20 cable-sweep [rounds] [seconds]  opens the cable again and again with each buffer size, counts breaks\n\
                 \x20 vmic [seconds]               macOS, after driver/install.sh: checks every sample through 'Voice Changer Mic'"
            );
            std::process::exit(2);
        }
    }
}

fn describe(d: &DeviceInfo) {
    println!("{}  [{}]  {:?}  {} Hz  clock domain {}{}", d.name, d.uid, d.transport, d.rate, d.clock_domain, if d.hidden { "  hidden" } else { "" });
    for (n, e) in [("in ", &d.input), ("out", &d.output)] {
        if let Some(e) = e {
            let fixed = e.device_latency + e.safety_offset + e.stream_latency;
            println!(
                "  {n} {} ch  latency: device {} + safety {} + stream {} = {} frames ({:.1} ms)  buffer {} (range {}..{})",
                e.channels, e.device_latency, e.safety_offset, e.stream_latency, fixed, fixed as f64 / d.rate * 1e3, e.buffer_frames, e.buffer_range.0, e.buffer_range.1
            );
        }
    }
}

fn devices() -> Res {
    let b = NativeBackend::new();
    for d in b.devices()? {
        describe(&d);
    }
    println!("default input: {:?}\ndefault output: {:?}", b.default_device(Direction::Input)?, b.default_device(Direction::Output)?);
    let cables = b.cables()?;
    println!("virtual microphones: {}, usable without asking: {}", cables.len(), cables.iter().filter(|c| c.known).count());
    for c in cables {
        println!("  {}{}: play into {}, comes out of {}", c.name, if c.known { "" } else { " (not a known cable, may be something else)" }, c.sink, c.mic);
    }
    Ok(())
}

struct Zero {
    clock: clock::Dll,
    lead: Arc<std::sync::Mutex<(f64, f64, f64)>>,
}
impl OutputSource for Zero {
    fn render(&mut self, t: &BlockTime, mono: &mut [f32]) {
        mono.fill(0.0);
        self.clock.update(t.sample_time, t.host_time);
        // Test only: the reader never holds this lock while audio runs.
        if let Ok(mut l) = self.lead.try_lock() {
            let v = t.host_time - t.now;
            *l = (l.0.min(v), l.1.max(v), self.clock.spf());
        }
    }
}

fn silence(seconds: f64, only: u32) -> Res {
    let b = NativeBackend::new();
    let uid = b.default_device(Direction::Output)?.ok_or("no output device")?;
    println!("digital silence to {} for {seconds} s per size", b.device(&uid)?.name);
    println!("asked  got  block  callbacks  overloads  rejected  worst callback  worst jitter  lead before playback (ms)  clock");
    for frames in [15, 32, 64, 128, 256, 512].into_iter().filter(|f| only == 0 || *f == only) {
        let lead = Arc::new(std::sync::Mutex::new((f64::MAX, f64::MIN, 0.0)));
        let l = lead.clone();
        let s = b.open_output(&StreamConfig { uid: uid.clone(), buffer_frames: frames, channel: 0 }, Box::new(move |i| Box::new(Zero { clock: clock::Dll::new(i.rate), lead: l })))?;
        b.sleep(Duration::from_secs_f64(seconds));
        let (st, i) = (s.stats(), s.info().clone());
        drop(s);
        if frames == 15 || only != 0 {
            println!("{}", i.detail);
        }
        let l = *lead.lock().unwrap();
        println!(
            "{frames:5} {:4} {:6} {:10} {:10} {:9} {:12.3} ms {:10.3} ms   {:.2} .. {:.2} (buffer+safety {:.2})   {:+.1} ppm",
            i.endpoint.buffer_frames, st.last_block_frames, st.callbacks, st.overloads, st.rejected, st.max_callback_seconds * 1e3, st.max_jitter_seconds * 1e3,
            l.0 * 1e3, l.1 * 1e3, i.seconds(i.endpoint.buffer_frames + i.endpoint.safety_offset) * 1e3, (1.0 / (l.2 * i.rate) - 1.0) * 1e6
        );
        if frames > 15 && (st.callbacks as f64) < 0.8 * seconds * i.rate / i.endpoint.buffer_frames as f64 {
            return Err("too few callbacks".into());
        }
    }
    Ok(())
}

/// Copies its input after burning CPU for a realistic, varying time.
struct Busy {
    block: usize,
    seconds: f64,
    n: u64,
}
impl Processor for Busy {
    fn block_frames(&self) -> usize {
        self.block
    }
    fn process(&mut self, x: &[f32], y: &mut [f32]) {
        self.n += 1;
        let until = host_now() + self.seconds * (1.0 + 0.3 * ((self.n * 7919 % 101) as f64 / 101.0));
        while host_now() < until {
            std::hint::spin_loop();
        }
        y.copy_from_slice(x);
    }
}

const HZ: f64 = 500.0;

/// The complete path on real hardware clocks. The audio that would have been played is analysed in
/// memory; the speakers receive zeros.
fn session(seconds: f64, block: usize, ppm: f64, normal_priority: bool) -> Res {
    let (tap, heard) = ring(1 << 23);
    let origin = tap.end();
    let tone = Arc::new(|t: f64| (0.5 * (std::f64::consts::TAU * HZ * t).sin()) as f32);
    let mut hal = NativeBackend::new();
    if normal_priority {
        hal.worker_priority = WorkerPriority::UserInteractive;
    }
    println!("block {block}, worker {:?}", hal.worker_priority);
    let b = Arc::new(Synthetic::new(hal, ppm, tone, Some(tap)));
    let p = Busy { block, seconds: block as f64 / 48000.0 * 0.3, n: 0 };
    let mut s = Session::new(b.clone(), Box::new(p), SessionConfig::default())?;
    s.set_input(Route::Uid(SYNTHETIC_MIC_UID.into()));
    s.set_output(Slot::VirtualMic, Route::Off);
    s.set_output(Slot::Monitor, Route::Default);
    s.start();
    let (mut fill, mut delay) = ((f64::MAX, 0.0f64), (f64::MAX, 0.0f64));
    let mut ppms = Vec::new();
    for k in 0..(seconds / 0.02) as usize {
        b.sleep(Duration::from_millis(20));
        for n in s.tick() {
            println!("{n:?}");
        }
        let p = s.playout(Slot::Monitor);
        if k as f64 * 0.02 > 2.0 && p.state == PlayoutState::Playing {
            fill = (fill.0.min(p.fill), fill.1.max(p.fill));
            delay = (delay.0.min(p.delay), delay.1.max(p.delay));
            ppms.push(p.ppm);
        }
    }
    let (p, l) = (s.playout(Slot::Monitor), s.latency(Slot::Monitor).ok_or("not playing at the end")?);
    let (i, st) = s.output_stream(Slot::Monitor).map(|(i, s)| (i.clone(), s)).unwrap();
    println!("{}", i.detail);
    println!("{}: {} frames, callbacks {}, overloads {}, rejected {}, worst callback {:.3} ms, worst jitter {:.3} ms", i.name, st.last_block_frames, st.callbacks, st.overloads, st.rejected, st.max_callback_seconds * 1e3, st.max_jitter_seconds * 1e3);
    println!("underruns {}, resyncs {}, engine skips {}", p.underruns, p.resyncs, s.engine().skips.load(std::sync::atomic::Ordering::Relaxed));
    ppms.sort_by(f64::total_cmp);
    println!("drift correction median {:+.1} ppm (synthetic mic {ppm:+.1} ppm against the host clock)", ppms[ppms.len() / 2]);
    println!("ring {:.1} .. {:.1} ms, delay {:.2} .. {:.2} ms", fill.0 * 1e3, fill.1 * 1e3, delay.0 * 1e3, delay.1 * 1e3);
    println!("latency {:.2} ms = {l:.4?}", l.total() * 1e3);
    s.stop();

    // A sine satisfies x[n] = 2cos(w)x[n-1] - x[n-2]; clicks and gaps do not.
    let n = (heard.end() - origin) as usize;
    let mut x = vec![0.0f32; n];
    heard.read(origin, &mut x);
    let c = 2.0 * (std::f64::consts::TAU * HZ / i.rate).cos();
    let start = x.iter().position(|v| v.abs() > 0.0).ok_or("nothing was rendered")? + 4800;
    let body = &x[start..n.saturating_sub(4800)];
    let worst = body.windows(3).map(|w| (w[2] as f64 - c * w[1] as f64 + w[0] as f64).abs()).fold(0.0, f64::max);
    println!("{:.1} s analysed, largest discontinuity {:.1} dBFS", body.len() as f64 / i.rate, 20.0 * worst.max(1e-12).log10());
    if worst > 1e-3 || p.underruns > 0 {
        return Err("glitches".into());
    }
    Ok(())
}

/// Windows offers no private test device, so a person has to provide the events.
#[cfg(windows)]
fn hotplug(seconds: f64, expected: u32) -> Res {
    // UTC, to compare with the log of whoever disturbs us.
    let clock_time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs() % 86400;
    println!("started at {:02}:{:02}:{:02}", clock_time / 3600, clock_time / 60 % 60, clock_time % 60);
    let b = Arc::new(Synthetic::new(NativeBackend::new(), 0.0, Arc::new(|_| 0.1), None));
    let events = b.events()?;
    let mut s = Session::new(b.clone(), Box::new(Busy { block: 480, seconds: 0.001, n: 0 }), SessionConfig::default())?;
    s.set_input(Route::Uid(SYNTHETIC_MIC_UID.into()));
    s.set_output(Slot::VirtualMic, Route::Off);
    s.set_output(Slot::Monitor, Route::Default);
    s.start();
    let begin = b.now();
    let mut callbacks = 0;
    println!("Within {seconds} s: unplug and replug headphones, change the default output, change the format of the device in Sound settings. Silence follows the default output.");
    let (mut losses, mut playing) = (0, None);
    for _ in 0..(seconds / 0.02) as usize {
        b.sleep(Duration::from_millis(20));
        let t = b.now() - begin;
        for e in events.try_iter() {
            println!("  {t:6.2} s  system: {e:?}");
        }
        for n in s.tick() {
            if let Notice::Output(_, now) = &n {
                losses += (playing.is_some() && *now != playing) as u32;
                playing.clone_from(now);
            }
            println!("  {t:6.2} s  notice {n:?}, now {:?}", s.output_stream(Slot::Monitor).map(|x| x.0.detail.clone()));
        }
        // A counter that starts again is a new stream, even when nothing had to be announced.
        let c = s.output_stream(Slot::Monitor).map_or(0, |x| x.1.callbacks);
        if c < callbacks {
            println!("  {t:6.2} s  stream {}", if c == 0 { "closed" } else { "replaced" });
        }
        callbacks = c;
    }
    let plays = s.playout(Slot::Monitor).state == PlayoutState::Playing;
    println!("lost the playing device {losses} times (expected {expected}), playing at the end: {plays}");
    if losses >= expected && plays { Ok(()) } else { Err("a loss went unnoticed, or there was no recovery".into()) }
}

#[cfg(target_os = "macos")]
fn hotplug(_seconds: f64, _losses: u32) -> Res {
    let b = Arc::new(Synthetic::new(NativeBackend::new(), 0.0, Arc::new(|_| 0.1), None));
    let speakers = b.default_device(Direction::Output)?.ok_or("no output device")?;
    let events = b.events()?;
    let mut s = Session::new(b.clone(), Box::new(Busy { block: 480, seconds: 0.001, n: 0 }), SessionConfig::default())?;
    s.set_input(Route::Uid(SYNTHETIC_MIC_UID.into()));
    s.set_output(Slot::VirtualMic, Route::Off);
    let uid = "dev.voicechanger.test.private-aggregate";
    s.set_output(Slot::Monitor, Route::Uid(uid.into()));
    s.start();
    let run = |s: &mut Session, seconds: f64| {
        for _ in 0..(seconds / 0.02) as usize {
            b.sleep(Duration::from_millis(20));
            for n in s.tick() {
                println!("  notice {n:?}");
            }
        }
    };
    println!("the chosen device does not exist yet");
    run(&mut s, 0.5);
    let t = host_now();
    let dev = coreaudio::PrivateAggregate::new(uid, &speakers)?;
    println!("device created in {:.0} ms", (host_now() - t) * 1e3);
    run(&mut s, 2.0);
    let st = s.output_stream(Slot::Monitor).map(|x| x.1);
    println!("playing silence: {:?} {:?}", s.playout(Slot::Monitor).state, st);
    let first = s.playout(Slot::Monitor).state == PlayoutState::Playing && st.is_some_and(|x| x.callbacks > 100);
    let t = host_now();
    drop(dev);
    println!("device removed in {:.0} ms", (host_now() - t) * 1e3);
    run(&mut s, 1.0);
    let gone = s.output_stream(Slot::Monitor).is_none();
    let t = host_now();
    s.set_output(Slot::Monitor, Route::Default);
    println!("switched to the default output in {:.0} ms", (host_now() - t) * 1e3);
    run(&mut s, 1.5);
    let second = s.playout(Slot::Monitor).state == PlayoutState::Playing;
    s.stop();
    let seen: Vec<_> = events.try_iter().collect();
    println!("events: {seen:?}");
    let died = seen.contains(&DeviceEvent::Died(uid.into()));
    println!("opened on arrival: {first}; closed on removal: {gone}; death reported: {died}; default device plays: {second}");
    if first && gone && second && seen.contains(&DeviceEvent::DevicesChanged) { Ok(()) } else { Err("hotplug check failed".into()) }
}

/// Closing must wait for the callback and free it exactly once, whatever the HAL is doing.
fn cycle(count: usize) -> Res {
    struct Canary(u64, Arc<std::sync::atomic::AtomicU64>);
    impl OutputSource for Canary {
        fn render(&mut self, _: &BlockTime, mono: &mut [f32]) {
            assert_eq!(self.0, 0x5AFE);
            mono.fill(0.0);
        }
    }
    impl Drop for Canary {
        fn drop(&mut self) {
            self.0 = 0;
            self.1.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
    let b = NativeBackend::new();
    let uid = b.default_device(Direction::Output)?.ok_or("no output device")?;
    let freed = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let (mut callbacks, mut rejected, mut slowest) = (0, 0, [0.0f64; 2]);
    for k in 0..count {
        let open = |frames| b.open_output(&StreamConfig { uid: uid.clone(), buffer_frames: frames, channel: 0 }, Box::new(|_| Box::new(Canary(0x5AFE, freed.clone()))));
        let t = host_now();
        let two = [open(64)?, open(64)?];
        slowest[0] = slowest[0].max(host_now() - t);
        b.sleep(Duration::from_millis(k as u64 % 40));
        callbacks += two.iter().map(|s| s.stats().callbacks).sum::<u64>();
        rejected += two.iter().map(|s| s.stats().rejected).sum::<u64>();
        let t = host_now();
        drop(two);
        slowest[1] = slowest[1].max(host_now() - t);
    }
    let freed = freed.load(std::sync::atomic::Ordering::Relaxed);
    println!("{count} rounds of two streams: {callbacks} callbacks, {rejected} rejected, {freed} freed, slowest open {:.0} ms, close {:.0} ms", slowest[0] * 1e3, slowest[1] * 1e3);
    if freed == 2 * count as u64 && rejected == 0 { Ok(()) } else { Err("streams were not closed cleanly".into()) }
}

fn watch(seconds: f64) -> Res {
    let b = NativeBackend::new();
    let rx = b.events()?;
    let end = host_now() + seconds;
    while host_now() < end {
        if let Ok(e) = rx.recv_timeout(Duration::from_millis(200)) {
            println!("{e:?}");
        }
    }
    Ok(())
}

fn cable(seconds: f64, frames: u32, sink: Option<&String>) -> Res {
    let b = NativeBackend::new();
    let all = b.cables()?;
    let c = match sink {
        Some(u) => all.iter().find(|c| c.sink == *u),
        None => all.iter().find(|c| c.known),
    };
    let c = c.ok_or("no virtual microphone found; see 'devices' for what is installed")?;
    println!("{}: the system may ask for microphone access. No real microphone is used.", c.name);
    let r = probe::test_cable(&b, c, seconds, frames)?;
    println!("into  {}: {:?}\nout of {}: {:?}", r.sink.detail, r.played, r.mic.detail, r.captured);
    match r.latency {
        Some(l) => println!("time in the cable {:.2} ms, volume {:.3}, largest deviation from the tone {:.4}", l * 1e3, r.gain, r.distortion),
        None => println!("nothing arrived; is the volume of either end at zero, or microphone access denied?"),
    }
    println!("{} breaks in {seconds} s: {:.2?}", r.breaks.len(), &r.breaks[..r.breaks.len().min(20)]);
    if r.is_clean() { Ok(()) } else { Err("the cable does not deliver the tone unharmed".into()) }
}

/// Which buffer size is safe for listeners. The sizes take turns, so a bad moment hits all alike.
fn cable_sweep(rounds: usize, seconds: f64) -> Res {
    let b = NativeBackend::new();
    let c = b.cables()?.into_iter().find(|c| c.known).ok_or("no virtual microphone found")?;
    let sizes = [128, 192, 256, 480];
    let mut sum: [(usize, Vec<f64>, f64, f64); 4] = Default::default();
    for _ in 0..rounds {
        for (s, &frames) in sum.iter_mut().zip(&sizes) {
            let r = probe::test_cable(&b, &c, seconds, frames)?;
            s.0 += (r.latency.is_none() || !r.breaks.is_empty()) as usize;
            s.1.extend(r.breaks);
            s.2 += r.latency.unwrap_or(0.0) / rounds as f64;
            s.3 = s.3.max(r.leftover);
        }
    }
    println!("frames  openings with a break  breaks  time in the cable  longest leftover  when they broke (s after the start)");
    for (s, frames) in sum.iter().zip(&sizes) {
        println!("{frames:6} {:12} of {rounds:4} {:11} {:15.1} ms {:14.0} ms   {:.2?}", s.0, s.1.len(), s.2 * 1e3, s.3 * 1e3, &s.1[..s.1.len().min(12)]);
    }
    Ok(())
}

/// Numbered frames: every sample says when it was sent.
#[cfg(target_os = "macos")]
struct Count(u64);
/// Exact in f32 and quiet enough if it ever reached a loudspeaker by mistake.
#[cfg(target_os = "macos")]
fn code(n: u64) -> f32 {
    ((n % 65521) as f32 + 1.0) / 16_777_216.0
}
#[cfg(target_os = "macos")]
impl OutputSource for Count {
    fn render(&mut self, t: &BlockTime, mono: &mut [f32]) {
        for (i, x) in mono.iter_mut().enumerate() {
            *x = code(t.sample_time as u64 + i as u64);
        }
        self.0 += mono.len() as u64;
    }
}
#[cfg(target_os = "macos")]
struct Record(ring::RingWriter, Arc<clock::ClockCell>, bool);
#[cfg(target_os = "macos")]
impl InputSink for Record {
    fn capture(&mut self, t: &BlockTime, x: &[f32]) {
        if !self.2 {
            self.2 = true;
            self.1.publish(clock::ClockPoint { epoch: 1, start: t.sample_time, pos: self.0.end() as f64, ..Default::default() });
        }
        self.0.write(x);
    }
}

#[cfg(target_os = "macos")]
fn vmic(seconds: f64) -> Res {
    let b = NativeBackend::new();
    let (mic, sink) = (b.device(VIRTUAL_MIC_UID), b.device(VIRTUAL_SINK_UID));
    let (Ok(mic), Ok(sink)) = (mic, sink) else {
        return Err("'Voice Changer Mic' is not installed (or the Mac needs a restart). See driver/install.sh".into());
    };
    describe(&mic);
    describe(&sink);
    if b.devices()?.iter().any(|d| d.uid == VIRTUAL_SINK_UID) {
        return Err("the sink should be hidden".into());
    }
    println!("macOS asks for microphone access now: it treats the virtual mic like any microphone. No real microphone is used.");
    let (w, r) = ring((48000.0 * (seconds + 2.0)) as usize);
    let start = Arc::new(clock::ClockCell::default());
    let c = start.clone();
    let cfg = |u: &str| StreamConfig { uid: u.into(), buffer_frames: 128, channel: 0 };
    let i = b.open_input(&cfg(VIRTUAL_MIC_UID), Box::new(move |_| Box::new(Record(w, c, false))))?;
    let o = b.open_output(&cfg(VIRTUAL_SINK_UID), Box::new(|_| Box::new(Count(0))))?;
    b.sleep(Duration::from_secs_f64(seconds));
    let (si, so) = (i.stats(), o.stats());
    drop(o);
    b.sleep(Duration::from_millis(200));
    drop(i);
    println!("sink {so:?}\nmic  {si:?}");
    let p = start.read().filter(|p| p.epoch == 1).ok_or("no audio arrived; is microphone access allowed for this terminal?")?;
    let n = (r.end() - p.pos as u64) as usize;
    let mut x = vec![0.0f32; n];
    r.read(p.pos as u64, &mut x);
    let first = x.iter().position(|v| *v != 0.0).ok_or("only silence arrived; is microphone access allowed for this terminal?")?;
    let last = x.iter().rposition(|v| *v != 0.0).unwrap();
    // Both devices share one timeline, so a frame should come back with its own number.
    let number = |v: f32| (v * 16_777_216.0) as u64 - 1;
    let shift = (number(x[first]) + 65521 - (p.start as u64 + first as u64) % 65521) % 65521;
    let wrong = (first..=last).filter(|&k| x[k] != code(p.start as u64 + k as u64 + shift)).count();
    println!("{} frames looped back, {wrong} wrong, timeline shift {shift} frames, silence after the sender stopped: {}", last - first + 1, last + 1 < n);
    if wrong == 0 { Ok(()) } else { Err("the loopback is not exact".into()) }
}

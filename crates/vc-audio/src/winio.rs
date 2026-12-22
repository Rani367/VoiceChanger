//! What a Windows IO thread does each time its event fires, written against two small traits instead
//! of COM. `wasapi.rs` implements the traits with WASAPI calls; the tests below implement them with
//! a model of the audio engine, so this code runs on every system.
//!
//! Real-time rules as in [`crate::backend`]: no locks, no allocation.

use crate::{
    backend::{BlockTime, InputSink, OutputSource},
    common::{Counters, raise},
    winlogic::*,
};
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, atomic::Ordering::Relaxed},
};

/// An HRESULT on failure.
pub type Hr<T> = Result<T, i32>;

pub trait RenderPort {
    /// IAudioClient::GetCurrentPadding.
    fn queued(&mut self) -> Hr<u32>;
    /// IAudioClock::GetPosition: position in clock units, time in 100 ns.
    fn position(&mut self) -> Hr<(u64, u64)>;
    /// GetBuffer and ReleaseBuffer around `fill`, which gets exactly the bytes of `frames` and
    /// returns false to have silence played instead.
    fn write(&mut self, frames: u32, fill: &mut dyn FnMut(&mut [u8]) -> bool) -> Hr<()>;
}

/// One packet from IAudioCaptureClient::GetBuffer.
pub struct Packet<'a> {
    pub data: &'a [u8],
    pub frames: u32,
    pub flags: u32,
    pub position: u64,
    pub qpc_hns: u64,
}

pub trait CapturePort {
    /// GetBuffer and ReleaseBuffer around `take`. Returns false, without calling it, when there is
    /// no packet.
    fn next(&mut self, take: &mut dyn FnMut(&Packet)) -> Hr<bool>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub enum Verdict {
    Fine,
    /// The device cannot keep this period up. Open it again with a longer one.
    Unstable,
}

#[derive(Clone, Copy, Debug)]
pub struct IoConfig {
    pub format: Format,
    /// Frames between two events.
    pub period: u32,
    /// IAudioClient::GetBufferSize.
    pub buffer: u32,
    /// Exclusive event-driven streams move one whole buffer per event.
    pub exclusive: bool,
}

/// Runs a callback, and never again after it panicked: its state is unknown then. The session
/// notices that blocks stopped counting and opens a new stream.
struct Guarded<T: ?Sized> {
    inner: Box<T>,
    dead: bool,
}

impl<T: ?Sized> Guarded<T> {
    fn new(inner: Box<T>) -> Self {
        Self { inner, dead: false }
    }
    fn run(&mut self, f: impl FnOnce(&mut T)) -> bool {
        if !self.dead {
            let x = &mut self.inner;
            self.dead = catch_unwind(AssertUnwindSafe(|| f(x))).is_err();
        }
        !self.dead
    }
}

struct Meter {
    counters: Arc<Counters>,
    period: f64,
    last: f64,
}

impl Meter {
    /// Time since the previous event, 0 at the first.
    fn begin(&mut self, now: f64) -> f64 {
        let elapsed = if self.last == 0.0 { 0.0 } else { now - self.last };
        self.last = now;
        if elapsed > 0.0 {
            raise(&self.counters.max_jitter, (elapsed - self.period).abs());
        }
        elapsed
    }
    fn block(&self, ok: bool, frames: u32, seconds: f64) {
        let c = &self.counters;
        if ok {
            c.callbacks.fetch_add(1, Relaxed);
            c.frames.fetch_add(frames as u64, Relaxed);
            c.last_frames.store(frames as u64, Relaxed);
            raise(&c.max_callback, seconds);
        } else {
            c.rejected.fetch_add(1, Relaxed);
        }
    }
}

pub struct RenderIo {
    cfg: IoConfig,
    pair: [usize; 2],
    source: Guarded<dyn OutputSource>,
    mono: Vec<f32>,
    timeline: PlaybackTimeline,
    queue: Queue,
    written: u64,
    /// One interruption shows itself in several ways, one after the other. Count it once.
    ignore_until: f64,
    /// When the buffer was last found empty.
    empty_at: f64,
    health: Health,
    meter: Meter,
}

const ONE_INTERRUPTION: f64 = 0.05;

impl RenderIo {
    /// `clock_frequency` is IAudioClock::GetFrequency, `latency` what the system reports beyond one
    /// period, in seconds.
    pub fn new(cfg: IoConfig, source: Box<dyn OutputSource>, clock_frequency: u64, latency: f64, counters: Arc<Counters>, now: f64) -> Self {
        let rate = cfg.format.rate as f64;
        let period = cfg.period as f64 / rate;
        // In shared mode one missed period must be noticed. An exclusive stream has a whole buffer
        // in reserve, so there is room for clocks that move in steps.
        let stall = if cfg.exclusive { 1.5 * period + 0.002 } else { 0.75 * period + 0.001 };
        Self {
            cfg,
            pair: cfg.format.stereo_pair(),
            source: Guarded::new(source),
            mono: vec![0.0; cfg.buffer as usize],
            timeline: PlaybackTimeline::new(rate, clock_frequency, period + latency, stall),
            queue: Queue::new(cfg.period, cfg.buffer, rate),
            written: 0,
            ignore_until: 0.0,
            empty_at: 0.0,
            health: Health::new(rate, now),
            meter: Meter { counters, period, last: 0.0 },
        }
    }

    /// Frames of silence to write before the stream starts.
    pub fn preroll(&self) -> u32 {
        if self.cfg.exclusive { self.cfg.buffer } else { self.queue.target() }
    }

    /// Call once, before IAudioClient::Start.
    pub fn prepare(&mut self, port: &mut impl RenderPort) -> Hr<()> {
        let n = self.preroll();
        port.write(n, &mut |_| false)?;
        self.written = n as u64;
        Ok(())
    }

    /// `now` is the time of the event, `clock` tells the time again at the end.
    pub fn pass(&mut self, port: &mut impl RenderPort, now: f64, clock: fn() -> f64) -> Hr<Verdict> {
        let elapsed = self.meter.begin(now);
        let queued = if self.cfg.exclusive { 0 } else { port.queued()? };
        let reading = match port.position() {
            Ok(r) => Some(r),
            // A failed reading costs accuracy, not the stream.
            Err(e) if matches!(classify(e), Fault::Transient | Fault::Other) => None,
            Err(e) => return Err(e),
        };
        let t = self.timeline.place(reading, queued, self.written, now);
        // The buffer ran out if the device says so, or if we came so late that it must have.
        let reserve = if self.cfg.exclusive { 2.0 } else { self.queue.target() as f64 / self.cfg.period as f64 + 0.5 };
        if queued == 0 {
            self.empty_at = now;
        }
        // Without an empty buffer shortly before, a pause of the position is only an uneven clock.
        let paused = t.gap && now - self.empty_at < 2.5 * self.meter.period;
        let underrun = now > self.ignore_until && (paused || (queued == 0 && elapsed > reserve * self.meter.period));
        let mut unstable = false;
        if underrun {
            self.ignore_until = now + ONE_INTERRUPTION;
            self.meter.counters.overloads.fetch_add(1, Relaxed);
            unstable |= self.health.gap(now);
        }
        let n = if self.cfg.exclusive { self.cfg.buffer } else { self.queue.frames(queued, underrun, elapsed) };
        unstable |= self.health.speed(n, now);
        if n > 0 {
            let (source, mono, format, pair) = (&mut self.source, &mut self.mono[..n as usize], &self.cfg.format, self.pair);
            let time = BlockTime { sample_time: t.sample_time, host_time: t.host_time, now };
            let mut ok = false;
            port.write(n, &mut |bytes| {
                ok = source.run(|s| s.render(&time, mono));
                if ok {
                    put_pair(format, mono, pair, bytes);
                }
                ok
            })?;
            self.written += n as u64;
            self.meter.block(ok, n, clock() - now);
        }
        Ok(if unstable { Verdict::Unstable } else { Verdict::Fine })
    }
}

pub struct CaptureIo {
    cfg: IoConfig,
    channel: usize,
    sink: Guarded<dyn InputSink>,
    mono: Vec<f32>,
    timeline: CaptureTimeline,
    health: Health,
    meter: Meter,
}

/// More packets than this in one pass means the device never runs dry; let the thread breathe.
const MAX_PACKETS: usize = 64;

impl CaptureIo {
    pub fn new(cfg: IoConfig, channel: u32, sink: Box<dyn InputSink>, counters: Arc<Counters>, now: f64) -> Self {
        let rate = cfg.format.rate as f64;
        Self {
            cfg,
            channel: channel as usize,
            sink: Guarded::new(sink),
            mono: vec![0.0; cfg.buffer as usize],
            timeline: CaptureTimeline::new(rate),
            health: Health::new(rate, now),
            meter: Meter { counters, period: cfg.period as f64 / rate, last: 0.0 },
        }
    }

    /// Takes every waiting packet.
    pub fn pass(&mut self, port: &mut impl CapturePort, now: f64, clock: fn() -> f64) -> Hr<Verdict> {
        self.meter.begin(now);
        let mut unstable = false;
        for k in 0..MAX_PACKETS {
            let (mono, format, channel) = (&mut self.mono, &self.cfg.format, self.channel);
            let mut head = None;
            // Only copy while the packet is held; the engine wants it back quickly.
            let more = match port.next(&mut |p| {
                let fits = mono.get_mut(..p.frames as usize);
                let usable = fits.is_some();
                if let Some(m) = fits {
                    if p.flags & FLAG_SILENT != 0 { m.fill(0.0) } else { take_channel(format, p.data, channel, m) }
                }
                head = Some((p.frames, p.flags, p.position, p.qpc_hns, usable));
            }) {
                // In exclusive mode "nothing more" can arrive as an error.
                Err(e) if k > 0 && classify(e) == Fault::Transient => break,
                r => r?,
            };
            let Some((frames, flags, position, qpc, usable)) = head.filter(|_| more) else { break };
            if frames == 0 {
                continue;
            }
            let t = self.timeline.place(frames, flags, position, qpc, now);
            if t.gap {
                self.meter.counters.overloads.fetch_add(1, Relaxed);
                unstable |= self.health.gap(now);
            }
            unstable |= self.health.speed(frames, now);
            let time = BlockTime { sample_time: t.sample_time, host_time: t.host_time, now };
            let ok = usable && self.sink.run(|s| s.capture(&time, &self.mono[..frames as usize]));
            self.meter.block(ok, frames, clock() - now);
        }
        Ok(if unstable { Verdict::Unstable } else { Verdict::Fine })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        capture::{Capture, CaptureCallback, CaptureShared},
        clock::ClockCell,
        engine::{EngineShared, EngineWork, Processor},
        playout::{Playout, PlayoutConfig, PlayoutShared, PlayoutState},
        ring::ring,
        sim::Rng,
        *,
    };
    use std::sync::Mutex;

    fn hns(t: f64) -> u64 {
        (t * 1e7).round() as u64
    }
    const START: f64 = 5000.0;

    #[derive(Clone, Copy, PartialEq)]
    enum ClockStyle {
        /// Position and time belong together.
        Exact,
        /// The position moves every 10 ms only; the time is always the current one.
        Coarse,
        /// Fails every time.
        Broken,
    }

    /// A model of the shared-mode engine as the documentation describes it: every period it takes
    /// one period from the buffer and plays it `latency` later. It refuses calls that break the
    /// GetBuffer rules.
    struct Speaker {
        format: Format,
        true_rate: f64,
        period: u32,
        buffer: u32,
        latency: f64,
        /// Time from the event to the moment the engine really takes the audio.
        read_delay: f64,
        clock: ClockStyle,
        now: f64,
        last_pass: f64,
        queue: std::collections::VecDeque<f32>,
        /// (time heard, first frame, frames)
        heard: Vec<(f64, u64, u32)>,
        sound: Vec<(f64, f32)>,
        taken: u64,
        glitches: u32,
        fail: Option<i32>,
    }

    impl Speaker {
        fn new(rate: u32, ppm: f64, period: u32, buffer: u32) -> Self {
            Self {
                format: Format::new(Sample::F32, 2, rate), true_rate: rate as f64 * (1.0 + ppm * 1e-6), period, buffer, latency: 0.004, read_delay: 0.0, clock: ClockStyle::Exact,
                now: START, last_pass: START, queue: Default::default(), heard: Vec::new(), sound: Vec::new(), taken: 0, glitches: 0, fail: None,
            }
        }
        fn engine_pass(&mut self, t: f64) {
            let n = (self.period as usize).min(self.queue.len());
            self.glitches += (n < self.period as usize) as u32;
            self.heard.push((t + self.latency, self.taken, n as u32));
            for (i, x) in self.queue.drain(..n).enumerate() {
                self.sound.push((t + self.latency + i as f64 / self.true_rate, x));
            }
            self.taken += n as u64;
            self.last_pass = t;
        }
        fn heard_at(&self, frame: u64) -> Option<f64> {
            let s = self.heard.iter().find(|s| (s.1..s.1 + s.2 as u64).contains(&frame))?;
            Some(s.0 + (frame - s.1) as f64 / self.true_rate)
        }
        fn position_at(&self, t: f64) -> u64 {
            let Some(s) = self.heard.iter().rev().find(|s| s.0 <= t) else { return 0 };
            s.1 + (((t - s.0) * self.true_rate) as u64).min(s.2 as u64)
        }
        fn io(&self, source: Box<dyn OutputSource>, exclusive: bool) -> (RenderIo, Arc<Counters>) {
            let c = Arc::new(Counters::default());
            let cfg = IoConfig { format: self.format, period: self.period, buffer: self.buffer, exclusive };
            (RenderIo::new(cfg, source, self.format.rate as u64 * self.format.block() as u64, 0.0, c.clone(), START), c)
        }
    }

    impl RenderPort for Speaker {
        fn queued(&mut self) -> Hr<u32> {
            self.fail.map_or(Ok(self.queue.len() as u32), Err)
        }
        fn position(&mut self) -> Hr<(u64, u64)> {
            let at = match self.clock {
                ClockStyle::Exact => self.now,
                ClockStyle::Coarse => ((self.now - START) * 100.0).floor() / 100.0 + START,
                ClockStyle::Broken => return Err(-1),
            };
            Ok((self.position_at(at) * self.format.block() as u64, hns(self.now)))
        }
        fn write(&mut self, frames: u32, fill: &mut dyn FnMut(&mut [u8]) -> bool) -> Hr<()> {
            if self.queue.len() as u32 + frames > self.buffer {
                return Err(hr::BUFFER_TOO_LARGE);
            }
            // Garbage first: whatever is not filled must not be heard.
            let mut b = vec![0x7F; frames as usize * self.format.block()];
            let ok = fill(&mut b);
            let mut x = vec![0.0; frames as usize];
            if ok {
                take_channel(&self.format, &b, 0, &mut x);
            }
            self.queue.extend(x);
            Ok(())
        }
    }

    /// Remembers the time stamps it was given.
    #[derive(Clone, Default)]
    struct Stamps(Arc<Mutex<Vec<(BlockTime, u32)>>>);
    impl OutputSource for Stamps {
        fn render(&mut self, t: &BlockTime, m: &mut [f32]) {
            m.fill(0.25);
            self.0.lock().unwrap().push((*t, m.len() as u32));
        }
    }

    /// Runs engine passes and, `wake(k)` after each, the client. Returns the first frame of each
    /// block with its stamp.
    fn play(s: &mut Speaker, io: &mut RenderIo, stamps: &Stamps, seconds: f64, mut wake: impl FnMut(u64) -> f64) -> Vec<(u64, BlockTime)> {
        if io.written == 0 {
            io.prepare(s).unwrap();
        }
        let mut frame = io.written;
        stamps.0.lock().unwrap().clear();
        let first = s.last_pass - s.read_delay;
        let step = s.period as f64 / s.true_rate;
        let mut wakes = std::collections::VecDeque::new();
        for k in 1..=(seconds / step) as u64 {
            let t = first + k as f64 * step;
            let mut serve = |s: &mut Speaker, wakes: &mut std::collections::VecDeque<f64>, until: f64| {
                while wakes.front().is_some_and(|w| *w < until) {
                    s.now = wakes.pop_front().unwrap();
                    let _ = io.pass(s, s.now, || 0.0).unwrap();
                }
            };
            // The event is one flag: a client that is late serves several passes with one wake-up.
            serve(s, &mut wakes, t);
            let w = t + wake(k);
            if wakes.is_empty() {
                wakes.push_back(w);
            }
            let read = t + s.read_delay;
            serve(s, &mut wakes, read);
            s.engine_pass(read);
        }
        let list = stamps.0.lock().unwrap();
        list.iter()
            .map(|(t, n)| {
                frame += *n as u64;
                (frame - *n as u64, *t)
            })
            .collect()
    }

    #[test]
    fn playback_stamps_say_when_a_frame_is_heard() {
        let mut rng = Rng::new(5);
        for (rate, ppm, period, buffer) in [(48000, 200.0, 128, 400), (48000, -200.0, 480, 1056), (44100, 60.0, 441, 882)] {
            for (clock, limit) in [(ClockStyle::Exact, 25e-6), (ClockStyle::Coarse, period as f64 / rate as f64 + 1e-3), (ClockStyle::Broken, 0.006)] {
                let (mut s, stamps) = (Speaker::new(rate, ppm, period, buffer), Stamps::default());
                s.clock = clock;
                let (mut io, c) = s.io(Box::new(stamps.clone()), false);
                let blocks = play(&mut s, &mut io, &stamps, 10.0, |_| 1e-3 * rng.uniform());
                let mut worst: f64 = 0.0;
                for (frame, t) in blocks.iter().filter(|b| b.1.now > START + 0.1) {
                    if let Some(truth) = s.heard_at(*frame) {
                        worst = worst.max((t.host_time - truth).abs());
                    }
                }
                assert!(worst < limit, "{rate} {period}: {:.1} us off", worst * 1e6);
                // A clock that moves in steps as long as the period looks like a pause now and then.
                // That costs one period of latency, not more.
                let doubt = clock == ClockStyle::Coarse && period > 240;
                assert_eq!(s.glitches, 0);
                assert!(c.stats().overloads <= doubt as u64);
                // One break: from the estimate to the measured clock.
                let breaks = blocks.windows(2).filter(|w| w[1].1.sample_time - w[0].1.sample_time != (w[1].0 - w[0].0) as f64).count();
                assert_eq!(breaks, (clock != ClockStyle::Broken) as usize);
                assert!(s.queue.len() as u32 <= if period < 240 || doubt { 2 * period } else { period });
            }
        }
    }

    #[test]
    fn a_late_wake_up_is_counted_and_answered_with_more_reserve() {
        let (mut s, stamps) = (Speaker::new(48000, 0.0, 128, 640), Stamps::default());
        let (mut io, c) = s.io(Box::new(stamps.clone()), false);
        // Two periods late: covered by the reserve.
        play(&mut s, &mut io, &stamps, 1.0, |k| if k == 200 { 0.004 } else { 1e-5 });
        assert_eq!((s.glitches, c.stats().overloads, io.queue.target()), (0, 0, 256));
        // Ten milliseconds late: nobody could cover that.
        let blocks = play(&mut s, &mut io, &stamps, 1.0, |k| if k == 200 { 0.010 } else { 1e-5 });
        assert!(s.glitches > 0);
        assert_eq!((c.stats().overloads, io.queue.target()), (1, 384));
        // Until the clock moves again the estimate holds, and it is a good one.
        for (frame, t) in &blocks {
            if let Some(truth) = s.heard_at(*frame) {
                assert!((t.host_time - truth).abs() < 0.003, "{} at {}", t.host_time - truth, t.now - START);
            }
        }
        let blocks = play(&mut s, &mut io, &stamps, 1.0, |_| 1e-5);
        for (frame, t) in &blocks[20..] {
            if let Some(truth) = s.heard_at(*frame) {
                assert!((t.host_time - truth).abs() < 25e-6);
            }
        }
        // And the reserve is returned after a calm minute.
        play(&mut s, &mut io, &stamps, 62.0, |_| 1e-5);
        assert_eq!((c.stats().overloads, io.queue.target()), (1, 256));
    }

    /// Nothing says that the engine has taken its share when it signals. If it takes it a little
    /// later, writing "just in time" becomes a race that only the position reveals.
    #[test]
    fn an_engine_that_signals_early_is_noticed_and_outrun() {
        let mut rng = Rng::new(2);
        let (mut s, stamps) = (Speaker::new(48000, 0.0, 480, 1056), Stamps::default());
        s.read_delay = 3e-4;
        let (mut io, c) = s.io(Box::new(stamps.clone()), false);
        play(&mut s, &mut io, &stamps, 1.0, |_| 6e-4 * rng.uniform());
        let early = s.glitches;
        assert!(early > 0 && early < 8 && c.stats().overloads > 0, "{early} glitches, {:?}", c.stats());
        play(&mut s, &mut io, &stamps, 20.0, |_| 6e-4 * rng.uniform());
        assert_eq!((s.glitches, io.queue.target()), (early, 960));
    }

    #[test]
    fn an_exclusive_stream_always_moves_whole_buffers() {
        let (mut s, stamps) = (Speaker::new(48000, 30.0, 144, 288), Stamps::default());
        let c = Arc::new(Counters::default());
        let cfg = IoConfig { format: s.format, period: 144, buffer: 144, exclusive: true };
        let mut io = RenderIo::new(cfg, Box::new(stamps.clone()), 48000 * 8, 0.0, c.clone(), START);
        let blocks = play(&mut s, &mut io, &stamps, 3.0, |_| 1e-4);
        assert!(blocks.len() > 900 && stamps.0.lock().unwrap().iter().all(|b| b.1 == 144));
        assert_eq!((s.glitches, c.stats().overloads), (0, 0));
        let worst = blocks[50..].iter().filter_map(|(f, t)| Some((t.host_time - s.heard_at(*f)?).abs())).fold(0.0, f64::max);
        assert!(worst < 25e-6, "{worst}");
    }

    #[test]
    fn a_panicking_source_becomes_silence() {
        struct Bomb;
        impl OutputSource for Bomb {
            fn render(&mut self, _: &BlockTime, m: &mut [f32]) {
                m.fill(1.0);
                panic!("test");
            }
        }
        let mut s = Speaker::new(48000, 0.0, 480, 1056);
        let (mut io, c) = s.io(Box::new(Bomb), false);
        play(&mut s, &mut io, &Stamps::default(), 0.1, |_| 1e-4);
        assert!(s.sound.len() > 3000 && s.sound.iter().all(|x| x.1 == 0.0));
        assert!(c.stats().callbacks == 0 && c.stats().rejected > 5);
    }

    #[test]
    fn a_dead_device_ends_the_stream() {
        let mut s = Speaker::new(48000, 0.0, 480, 1056);
        let (mut io, _) = s.io(Box::new(Stamps::default()), false);
        io.prepare(&mut s).unwrap();
        s.fail = Some(hr::DEVICE_INVALIDATED);
        assert_eq!(io.pass(&mut s, START, || 0.0), Err(hr::DEVICE_INVALIDATED));
    }

    #[test]
    fn a_device_that_keeps_failing_is_called_unstable() {
        let mut s = Speaker::new(48000, 0.0, 128, 256);
        let (mut io, _) = s.io(Box::new(Stamps::default()), false);
        io.prepare(&mut s).unwrap();
        let mut verdicts = Vec::new();
        for k in 1..=40 {
            // The engine asks once in 100 ms only.
            let t = START + k as f64 * 0.1;
            while !s.queue.is_empty() {
                s.engine_pass(t - 0.05);
            }
            s.now = t;
            verdicts.push(io.pass(&mut s, t, || 0.0).unwrap());
        }
        assert!(verdicts.contains(&Verdict::Unstable));
        assert!(verdicts[..10].iter().all(|v| *v == Verdict::Fine), "starting up is allowed to be rough");
    }

    /// Waiting packets, oldest first: data, flags, position, time.
    #[derive(Default)]
    struct Mic(std::collections::VecDeque<(Vec<u8>, u32, u64, u64)>, Option<Format>);
    /// Says that it is empty the way an exclusive stream does.
    struct Exclusive(Mic);
    impl CapturePort for Exclusive {
        fn next(&mut self, take: &mut dyn FnMut(&Packet)) -> Hr<bool> {
            if self.0.next(take)? { Ok(true) } else { Err(hr::BUFFER_ERROR) }
        }
    }
    impl CapturePort for Mic {
        fn next(&mut self, take: &mut dyn FnMut(&Packet)) -> Hr<bool> {
            let Some((data, flags, position, qpc_hns)) = self.0.pop_front() else { return Ok(false) };
            take(&Packet { frames: (data.len() / self.1.unwrap().block()) as u32, data: &data, flags, position, qpc_hns });
            Ok(true)
        }
    }

    type Blocks = Vec<(BlockTime, Vec<f32>)>;
    #[derive(Clone, Default)]
    struct Heard(Arc<Mutex<Blocks>>);
    impl InputSink for Heard {
        fn capture(&mut self, t: &BlockTime, x: &[f32]) {
            self.0.lock().unwrap().push((*t, x.to_vec()));
        }
    }

    /// Records 480-frame packets, one per pass. `edit` may spoil (flags, position, time) of packet
    /// `k` or drop it. Returns the stamps next to the true (frame, time) of each packet.
    fn record(packets: u64, ppm: f64, mut edit: impl FnMut(u64, &mut (u32, u64, f64)) -> bool) -> (Vec<(BlockTime, f64, f64)>, StreamStats) {
        let (f, rate) = (Format::new(Sample::I16, 2, 48000), 48000.0 * (1.0 + ppm * 1e-6));
        let (heard, c) = (Heard::default(), Arc::new(Counters::default()));
        let cfg = IoConfig { format: f, period: 480, buffer: 960, exclusive: false };
        let mut io = CaptureIo::new(cfg, 1, Box::new(heard.clone()), c.clone(), START);
        let mut mic = Mic(Default::default(), Some(f));
        let mut truth = Vec::new();
        for k in 0..packets {
            let (frame, t) = (k as f64 * 480.0, START + k as f64 * 480.0 / rate);
            let mut p = (if k == 0 { FLAG_DISCONTINUITY } else { 0 }, frame as u64, t);
            if edit(k, &mut p) {
                mic.0.push_back((vec![0u8; 480 * 4], p.0, p.1, hns(p.2)));
                truth.push((frame, t));
            }
            assert_eq!(io.pass(&mut mic, t + 480.0 / rate + 3e-4, || 0.0), Ok(Verdict::Fine));
        }
        let h = heard.0.lock().unwrap();
        assert_eq!(h.len(), truth.len());
        (h.iter().zip(truth).map(|(h, t)| (h.0, t.0, t.1)).collect(), c.stats())
    }

    fn check(v: &[(BlockTime, f64, f64)], limit: f64) {
        for (t, frame, time) in v {
            assert_eq!(t.sample_time, *frame);
            assert!((t.host_time - time).abs() < limit, "{} against {time}", t.host_time);
        }
    }

    #[test]
    fn capture_stamps_survive_drivers_that_count_or_time_badly() {
        let (v, s) = record(500, 80.0, |_, _| true);
        check(&v, 1e-6);
        assert_eq!((s.overloads, s.callbacks, s.frames), (0, 500, 240_000));
        // Two packets lost: position and time agree.
        let (v, s) = record(500, 80.0, |k, _| !(200..202).contains(&k));
        check(&v, 1e-6);
        assert_eq!(s.overloads, 1);
        // The position never moves (some virtual devices), and packets are lost.
        let (v, s) = record(500, 0.0, |k, p| { p.1 = 0; k != 300 });
        check(&v, 1e-6);
        assert_eq!(s.overloads, 1);
        // The position jumps for no reason while sound keeps flowing: do not invent a gap.
        let (v, s) = record(500, 0.0, |k, p| { p.1 += if k > 100 { 48000 } else { 0 }; true });
        check(&v, 1e-6);
        assert_eq!(s.overloads, 0);
        // Time stamps marked as wrong: carry on from the last good one.
        let (v, s) = record(500, 0.0, |k, p| { if k % 7 == 3 { (p.0, p.2) = (FLAG_TIMESTAMP_ERROR, p.2 - 0.1); } true });
        check(&v, 1e-6);
        assert_eq!(s.overloads, 0);
        // Marked as wrong, and a packet is missing: the position still counts.
        let (v, s) = record(500, 0.0, |k, p| { if k >= 50 { p.0 = FLAG_TIMESTAMP_ERROR; } k != 60 });
        check(&v, 1e-6);
        assert_eq!(s.overloads, 1);
        // Time stamps from another clock altogether: fall back to arrival, 0.3 ms late here.
        let (v, s) = record(500, 0.0, |_, p| { p.2 -= 900.0; true });
        check(&v, 4e-4);
        assert_eq!(s.overloads, 0);
    }

    #[test]
    fn a_packet_marked_silent_is_silent_whatever_it_contains() {
        let f = Format::new(Sample::F32, 1, 48000);
        let (heard, c) = (Heard::default(), Arc::new(Counters::default()));
        let mut io = CaptureIo::new(IoConfig { format: f, period: 4, buffer: 8, exclusive: false }, 0, Box::new(heard.clone()), c.clone(), START);
        let ones: Vec<u8> = [1.0f32; 4].iter().flat_map(|x| x.to_le_bytes()).collect();
        let mut mic = Mic([(ones.clone(), FLAG_SILENT, 0, hns(START)), (ones, 0, 4, hns(START))].into(), Some(f));
        // Larger than the buffer the system announced: refused, not truncated.
        mic.0.push_back((vec![0; 9 * 4], 0, 8, hns(START)));
        assert_eq!(io.pass(&mut mic, START, || 0.0), Ok(Verdict::Fine));
        assert_eq!(io.pass(&mut Exclusive(Mic([(vec![0; 16], 0, 17, hns(START))].into(), Some(f))), START, || 0.0), Ok(Verdict::Fine));
        assert_eq!(io.pass(&mut Exclusive(Mic(Default::default(), Some(f))), START, || 0.0), Err(hr::BUFFER_ERROR), "nothing at all is worth counting");
        let h = heard.0.lock().unwrap();
        assert_eq!((h.len(), h[0].1.as_slice(), h[1].1.as_slice()), (3, &[0.0; 4][..], &[1.0; 4][..]));
        assert_eq!(c.stats().rejected, 1);
    }

    #[test]
    fn a_microphone_at_the_wrong_speed_is_unstable() {
        // Firefox saw 44.1 kHz microphones deliver 48 kHz worth of audio in low-latency mode.
        let f = Format::new(Sample::I16, 1, 44100);
        let run = |per_second: f64| {
            let mut io = CaptureIo::new(IoConfig { format: f, period: 441, buffer: 882, exclusive: false }, 0, Box::new(Heard::default()), Default::default(), START);
            let mut mic = Mic(Default::default(), Some(f));
            (0..800u64).any(|k| {
                let t = START + k as f64 * 441.0 / per_second;
                mic.0.push_back((vec![0; 882], 0, k * 441, hns(t)));
                io.pass(&mut mic, t + 0.01, || 0.0).unwrap() == Verdict::Unstable
            })
        };
        assert!(run(48000.0) && !run(44100.0 * 1.0003));
    }

    struct Through;
    impl Processor for Through {
        fn block_frames(&self) -> usize {
            480
        }
        fn process(&mut self, x: &[f32], y: &mut [f32]) {
            y.copy_from_slice(x);
        }
    }

    /// Both loops, the real rings, engine and drift correction between them, and two modelled
    /// devices with different clocks, rates and periods: what is heard must be what was said,
    /// exactly the reported delay earlier.
    #[test]
    fn microphone_to_speaker_through_both_loops() {
        let said = |t: f64| 0.4 * (std::f64::consts::TAU * 500.0 * (t - START)).sin();
        let info = |d, rate: u32, n| StreamInfo {
            uid: "x".into(), name: "x".into(), direction: d, transport: Transport::Other(0), rate: rate as f64, clock_domain: 0, detail: String::new(),
            endpoint: Endpoint { channels: 2, device_latency: 0, safety_offset: 0, stream_latency: 0, buffer_frames: n, buffer_range: (n, n) },
        };
        let mut rng = Rng::new(9);
        for (mic_ppm, spk_ppm, mic_period, clock) in [(150.0, -100.0, 128, ClockStyle::Exact), (-80.0, 120.0, 480, ClockStyle::Exact), (-80.0, 120.0, 480, ClockStyle::Broken)] {
            let (iw, ir) = ring(1 << 15);
            let (ow, or) = ring(1 << 16);
            let (ic, oc) = (Arc::new(ClockCell::default()), Arc::new(ClockCell::default()));
            let slot = Arc::new(Mutex::new(Some(Capture { writer: iw, clock: ic.clone(), shared: Arc::new(CaptureShared::default()), epoch: 0, start: 0.0 })));
            let mut work = EngineWork::new(Box::new(Through), 48000.0, 0.3, ir, ic, [ow, ring(1).0], oc.clone(), Arc::new(EngineShared::default()));
            let shared = PlayoutShared::new(1.0);
            let cfg = PlayoutConfig { prime: 0.2, ..Default::default() };
            let playout = Playout::new(or, oc, shared.clone(), cfg, &info(Direction::Output, 44100, 132), 48000.0);
            let mut spk = Speaker::new(44100, spk_ppm, 132, 400);
            spk.clock = clock;
            let (mut out, oc_) = spk.io(Box::new(playout), false);
            out.prepare(&mut spk).unwrap();
            let f = Format::new(Sample::I24, 2, 48000);
            let sink = CaptureCallback::new(&slot, &info(Direction::Input, 48000, mic_period), Arc::new(|| ())).unwrap();
            let icnt = Arc::new(Counters::default());
            let mut inp = CaptureIo::new(IoConfig { format: f, period: mic_period, buffer: 960, exclusive: false }, 0, Box::new(sink), icnt.clone(), START);
            let mut mic = Mic(Default::default(), Some(f));

            let (mic_rate, step) = (48000.0 * (1.0 + mic_ppm * 1e-6), 132.0 / spk.true_rate);
            let (mut packet, mut pass) = (0u64, 0u64);
            let mut delay = 0.0;
            while pass < (15.0 / step) as u64 {
                let t_mic = START + (packet + 1) as f64 * mic_period as f64 / mic_rate + 2e-4;
                let t_spk = START + pass as f64 * step;
                if t_mic < t_spk {
                    let first = packet as f64 * mic_period as f64;
                    let x: Vec<f32> = (0..mic_period).map(|i| said(START + (first + i as f64) / mic_rate) as f32).collect();
                    let mut b = vec![0; x.len() * f.block()];
                    put_pair(&f, &x, [0, 1], &mut b);
                    mic.0.push_back((b, 0, first as u64, hns(START + first / mic_rate)));
                    let _ = inp.pass(&mut mic, t_mic, || 0.0).unwrap();
                    while work.prepare() {
                        work.publish(t_mic);
                    }
                    packet += 1;
                } else {
                    spk.engine_pass(t_spk);
                    let now = t_spk + 5e-5 * rng.uniform();
                    spk.now = now;
                    let _ = out.pass(&mut spk, now, || 0.0).unwrap();
                    let s = shared.stats();
                    delay = s.delay;
                    pass += 1;
                }
            }
            let s = shared.stats();
            assert_eq!((s.state, s.underruns, spk.glitches, oc_.stats().overloads, icnt.stats().overloads), (PlayoutState::Playing, 0, 0, 0, 0));
            let mut worst = 0.0f64;
            for (t, x) in spk.sound.iter().filter(|x| x.0 > START + 12.0) {
                worst = worst.max((*x as f64 - said(t - delay)).abs());
            }
            // The clock counts whole frames, so stamps are half a frame (11 us) early on average. With a
            // broken clock the delay is off by some milliseconds, but the sound is just as clean.
            if clock == ClockStyle::Exact {
                assert!(worst < 0.02, "sound differs by {worst:.4}, delay {:.2} ms", delay * 1e3);
            }
            let c = 2.0 * (std::f64::consts::TAU * 500.0 / spk.true_rate).cos();
            let late: Vec<f64> = spk.sound.iter().filter(|x| x.0 > START + 8.0).map(|x| x.1 as f64).collect();
            let click = late.windows(3).map(|w| (w[2] - c * w[1] + w[0]).abs()).fold(0.0, f64::max);
            assert!(click < 5e-4, "click {click:.5}");
            println!("mic {mic_ppm:+} ppm / {mic_period}, speaker {spk_ppm:+} ppm: delay {:.2} ms, worst difference {worst:.4}, click {:.1} dBFS", delay * 1e3, 20.0 * click.log10());
        }
    }
}

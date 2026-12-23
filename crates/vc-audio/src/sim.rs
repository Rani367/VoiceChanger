//! A deterministic backend for tests: every device has its own drifting clock, noisy timestamps and
//! late callbacks, and the worker needs simulated computing time. Time only moves inside
//! [`Backend::sleep`], as fast as the machine can compute.
//!
//! Single threaded by design: drive it from one thread.

use crate::backend::*;
use std::{
    collections::HashMap,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::*},
        mpsc::{Receiver, Sender, channel},
    },
    time::Duration,
};

/// xorshift64*: small, seedable, good enough for jitter.
#[derive(Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    pub fn uniform(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    }
    pub fn gauss(&mut self) -> f64 {
        (-2.0 * (1.0 - self.uniform()).ln()).sqrt() * (std::f64::consts::TAU * self.uniform()).cos()
    }
}

/// Lateness of a wake-up: exponential with mean `mean`, plus with probability `spike_p` a uniform
/// extra delay of up to `spike_max`. Seconds.
#[derive(Clone, Copy, Debug, Default)]
pub struct Jitter {
    pub mean: f64,
    pub spike_p: f64,
    pub spike_max: f64,
}

impl Jitter {
    pub fn draw(&self, r: &mut Rng) -> f64 {
        let spike = if r.uniform() < self.spike_p { r.uniform() * self.spike_max } else { 0.0 };
        -self.mean * (1.0 - r.uniform()).ln() + spike
    }
}

#[derive(Clone, Debug)]
pub struct SimDevice {
    pub info: DeviceInfo,
    /// Constant clock error.
    pub ppm: f64,
    /// Slow sinusoidal clock wander: amplitude in ppm and period in seconds.
    pub wander: (f64, f64),
    /// Standard deviation of timestamp noise, seconds.
    pub timestamp_noise: f64,
    pub jitter: Jitter,
}

impl SimDevice {
    /// A device with one direction and typical numbers.
    pub fn new(uid: &str, d: Direction, rate: f64) -> Self {
        let e = Endpoint { channels: 2, device_latency: 30, safety_offset: 48, stream_latency: 100, buffer_frames: 512, buffer_range: (15, 4096) };
        let (input, output) = match d {
            Direction::Input => (Some(e), None),
            Direction::Output => (None, Some(e)),
        };
        Self {
            info: DeviceInfo {
                uid: uid.into(), name: uid.into(), manufacturer: "sim".into(), transport: Transport::BuiltIn, hidden: false,
                rate, clock_domain: 0, input, output,
            },
            ppm: 0.0,
            wander: (0.0, 60.0),
            timestamp_noise: 1e-6,
            jitter: Jitter { mean: 30e-6, spike_p: 0.0, spike_max: 0.0 },
        }
    }
    pub fn ppm(mut self, ppm: f64) -> Self {
        self.ppm = ppm;
        self
    }
}

/// Audio as it leaves a loudspeaker or arrives in another app.
pub struct Played<'a> {
    /// True time the first sample is heard, hardware latency included.
    pub time: f64,
    pub seconds_per_frame: f64,
    pub samples: &'a [f32],
}

pub type Signal = Arc<dyn Fn(f64) -> f32 + Send + Sync>;
pub type Listener = Box<dyn FnMut(&Played) + Send>;
/// Computing time of the next block, given the true time.
pub type Cost = Box<dyn FnMut(f64) -> f64 + Send>;

enum Callback {
    In(Box<dyn InputSink>),
    Out(Box<dyn OutputSource>),
}

struct SimStream {
    id: u64,
    uid: String,
    info: StreamInfo,
    dev: SimDevice,
    callback: Option<Callback>,
    /// True time and device sample time of the next block's first frame.
    t: f64,
    sample: f64,
    fire: f64,
    stats: Arc<Mutex<StreamStats>>,
}

struct SimWorker {
    work: Option<Box<dyn Work>>,
    pending: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
    /// Start or finish of a computation.
    at: Option<(f64, bool)>,
    jitter: Jitter,
}

#[derive(Default)]
struct State {
    now: f64,
    devices: Vec<SimDevice>,
    default: [Option<String>; 2],
    cables: Option<Vec<Cable>>,
    signals: HashMap<String, Signal>,
    listeners: HashMap<String, Option<Listener>>,
    streams: Vec<SimStream>,
    workers: HashMap<u64, SimWorker>,
    crashed: usize,
    cost: Option<Cost>,
    subscribers: Vec<Sender<DeviceEvent>>,
    next_id: u64,
    rng: Option<Rng>,
}

#[derive(Clone)]
pub struct SimBackend(Arc<Mutex<State>>);

/// Hook called around every audio callback, for real-time safety checks (see `tests/`).
pub type RealTimeHook = fn(entering: bool);
static HOOK: std::sync::OnceLock<RealTimeHook> = std::sync::OnceLock::new();
pub fn set_real_time_hook(h: RealTimeHook) {
    let _ = HOOK.set(h);
}
fn hook(entering: bool) {
    if let Some(h) = HOOK.get() {
        h(entering)
    }
}

impl SimBackend {
    pub fn new(seed: u64) -> Self {
        // A large start value finds code that is careless with floating-point time.
        let s = State { now: 1.0e6, rng: Some(Rng::new(seed)), next_id: 1, ..Default::default() };
        Self(Arc::new(Mutex::new(s)))
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap()
    }

    /// Adds a device; the first one of each direction becomes the default.
    pub fn plug(&self, d: SimDevice) {
        let mut s = self.state();
        for (i, has) in [d.info.input.is_some(), d.info.output.is_some()].into_iter().enumerate() {
            if has && !d.info.hidden && s.default[i].is_none() {
                s.default[i] = Some(d.info.uid.clone());
            }
        }
        s.devices.push(d);
        s.send(DeviceEvent::DevicesChanged);
    }

    /// Removes a device. Its streams stop calling back.
    pub fn unplug(&self, uid: &str) {
        let mut s = self.state();
        s.devices.retain(|d| d.info.uid != uid);
        let mut died = false;
        for st in s.streams.iter_mut().filter(|x| x.uid == uid) {
            st.fire = f64::INFINITY;
            died = true;
        }
        for i in 0..2 {
            if s.default[i].as_deref() == Some(uid) {
                let d = [Direction::Input, Direction::Output][i];
                s.default[i] = s.devices.iter().find(|x| !x.info.hidden && x.info.endpoint(d).is_some()).map(|x| x.info.uid.clone());
                s.send(DeviceEvent::DefaultChanged(d));
            }
        }
        if died {
            s.send(DeviceEvent::Died(uid.into()));
        }
        s.send(DeviceEvent::DevicesChanged);
    }

    pub fn set_default(&self, d: Direction, uid: &str) {
        let mut s = self.state();
        s.default[d as usize] = Some(uid.into());
        s.send(DeviceEvent::DefaultChanged(d));
    }

    /// Changes a device's rate. Running streams die, as with real hardware.
    pub fn set_rate(&self, uid: &str, rate: f64) {
        let mut s = self.state();
        for d in s.devices.iter_mut().filter(|d| d.info.uid == uid) {
            d.info.rate = rate;
        }
        for st in s.streams.iter_mut().filter(|x| x.uid == uid) {
            st.fire = f64::INFINITY;
        }
        s.send(DeviceEvent::FormatChanged(uid.into()));
    }

    /// Emulates a crash of the system audio server.
    pub fn crash_service(&self) {
        let mut s = self.state();
        s.streams.iter_mut().for_each(|x| x.fire = f64::INFINITY);
        s.send(DeviceEvent::ServiceRestarted);
    }

    /// Replaces the default answer of [`Backend::cables`].
    pub fn set_cables(&self, c: Vec<Cable>) {
        self.state().cables = Some(c);
    }

    /// What a microphone hears, as a function of true time.
    pub fn set_signal(&self, uid: &str, f: Signal) {
        self.state().signals.insert(uid.into(), f);
    }
    /// Receives everything a device plays.
    pub fn listen(&self, uid: &str, f: Listener) {
        self.state().listeners.insert(uid.into(), Some(f));
    }
    pub fn set_cost(&self, f: Cost) {
        self.state().cost = Some(f);
    }

    /// Runs the next event if it is due by `until`.
    fn step(&self, until: f64) -> bool {
        let mut s = self.state();
        let stream = s.streams.iter().enumerate().map(|(i, x)| (x.fire, i)).min_by(|a, b| a.0.total_cmp(&b.0));
        let worker = s.workers.iter().filter_map(|(id, w)| w.at.map(|a| (a.0, *id))).min_by(|a, b| a.0.total_cmp(&b.0));
        let ts = stream.map_or(f64::INFINITY, |x| x.0);
        let tw = worker.map_or(f64::INFINITY, |x| x.0);
        if ts.min(tw) > until {
            s.now = until;
            return false;
        }
        if tw <= ts {
            s.now = tw;
            drop(s);
            self.run_worker(worker.unwrap().1);
        } else {
            s.now = ts;
            drop(s);
            self.run_stream(stream.unwrap().1);
        }
        self.wake_workers();
        true
    }

    fn wake_workers(&self) {
        let mut s = self.state();
        let now = s.now;
        let mut rng = s.rng.take().unwrap();
        for w in s.workers.values_mut() {
            if w.work.is_some() && w.at.is_none() && w.pending.swap(false, Relaxed) {
                w.at = Some((now + w.jitter.draw(&mut rng), false));
            }
        }
        s.rng = Some(rng);
    }

    /// Workers whose work panicked. A test that does not expect one should look here.
    pub fn crashed_workers(&self) -> usize {
        self.state().crashed
    }

    fn run_worker(&self, id: u64) {
        let (mut work, finished) = {
            let mut s = self.state();
            let w = s.workers.get_mut(&id).unwrap();
            let f = w.at.take().unwrap().1;
            (w.work.take().unwrap(), f.then_some(s.now))
        };
        let result = catch_unwind(AssertUnwindSafe(|| {
            if let Some(now) = finished {
                work.publish(now);
            }
            work.prepare()
        }));
        // As on real systems, a worker that panicked never runs again.
        let Ok(more) = result else {
            let mut s = self.state();
            s.crashed += 1;
            s.workers.get(&id).inspect(|w| w.failed.store(true, Relaxed));
            return;
        };
        let mut s = self.state();
        let now = s.now;
        let cost = if more { s.cost.as_mut().map_or(0.0, |c| c(now)) } else { 0.0 };
        if let Some(w) = s.workers.get_mut(&id) {
            w.work = Some(work);
            w.at = more.then_some((now + cost, true));
        }
    }

    fn run_stream(&self, i: usize) {
        let mut s = self.state();
        let now = s.now;
        let mut rng = s.rng.take().unwrap();
        let st = &mut s.streams[i];
        let n = st.info.endpoint.buffer_frames as usize;
        let rate = st.info.rate;
        let drift = |t: f64| 1.0 + 1e-6 * (st.dev.ppm + st.dev.wander.0 * (std::f64::consts::TAU * t / st.dev.wander.1).sin());
        let spf = 1.0 / (rate * drift(st.t));
        let time = BlockTime { sample_time: st.sample, host_time: st.t + rng.gauss() * st.dev.timestamp_noise, now };
        let (first, id, uid) = (st.t, st.id, st.uid.clone());
        let hw = st.info.hardware_latency();
        let safety = st.info.endpoint.safety_offset as f64 * spf;
        let mut cb = st.callback.take().unwrap();

        // Next block.
        st.t += n as f64 * spf;
        st.sample += n as f64;
        let late = st.dev.jitter.draw(&mut rng);
        st.fire = match cb {
            Callback::In(_) => st.t + n as f64 * spf + safety,
            Callback::Out(_) => st.t - n as f64 * spf - safety,
        }
        .max(now)
            + late;
        {
            let mut stats = st.stats.lock().unwrap();
            stats.callbacks += 1;
            stats.frames += n as u64;
            stats.last_block_frames = n as u32;
        }
        let stats = st.stats.clone();
        s.rng = Some(rng);

        let mut buf = vec![0.0f32; n];
        match &mut cb {
            Callback::In(c) => {
                let sig = s.signals.get(&uid).cloned();
                drop(s);
                if let Some(f) = sig {
                    for (k, x) in buf.iter_mut().enumerate() {
                        *x = f(first + k as f64 * spf - hw);
                    }
                }
                hook(true);
                c.capture(&time, &buf);
                hook(false);
            }
            Callback::Out(c) => {
                let mut listener = s.listeners.get_mut(&uid).and_then(|l| l.take());
                drop(s);
                hook(true);
                c.render(&time, &mut buf);
                hook(false);
                if now > first {
                    // The deadline passed before the callback ran: the device played nothing.
                    stats.lock().unwrap().overloads += 1;
                    buf.fill(0.0);
                }
                if let Some(l) = &mut listener {
                    l(&Played { time: first + hw, seconds_per_frame: spf, samples: &buf });
                }
                if let Some(slot) = self.state().listeners.get_mut(&uid) {
                    *slot = listener;
                }
            }
        }
        // The stream may have been closed only from outside `sleep`, so it is still there.
        if let Some(st) = self.state().streams.iter_mut().find(|x| x.id == id) {
            st.callback = Some(cb);
        }
    }

    fn open(&self, cfg: &StreamConfig, d: Direction, make: impl FnOnce(&StreamInfo) -> Callback) -> Result<Box<dyn Stream>> {
        let mut s = self.state();
        let dev = s.devices.iter().find(|x| x.info.uid == cfg.uid).cloned().ok_or_else(|| AudioError::NoSuchDevice(cfg.uid.clone()))?;
        let mut endpoint = dev.info.endpoint(d).cloned().ok_or_else(|| AudioError::NoSuchDirection(cfg.uid.clone(), d))?;
        endpoint.buffer_frames = cfg.buffer_frames.clamp(endpoint.buffer_range.0, endpoint.buffer_range.1);
        let info = StreamInfo {
            uid: cfg.uid.clone(), name: dev.info.name.clone(), direction: d, transport: dev.info.transport, rate: dev.info.rate,
            clock_domain: dev.info.clock_domain, endpoint, detail: "simulated".into(),
        };
        let id = s.next_id;
        s.next_id += 1;
        // Devices do not start in phase with each other.
        let t = s.now + 0.02 + 0.01 * s.rng.as_mut().unwrap().uniform();
        drop(s);
        let callback = make(&info);
        let stats = Arc::new(Mutex::new(StreamStats::default()));
        let block = info.seconds(info.endpoint.buffer_frames);
        let fire = if d == Direction::Input { t + block } else { t - block };
        self.state().streams.push(SimStream {
            id, uid: cfg.uid.clone(), info: info.clone(), dev, callback: Some(callback), t, sample: 5000.0 + t.fract() * 1e5, fire, stats: stats.clone(),
        });
        Ok(Box::new(Handle { sim: self.clone(), id, info, stats }))
    }
}

impl State {
    fn send(&mut self, e: DeviceEvent) {
        self.subscribers.retain(|s| s.send(e.clone()).is_ok());
    }
}

struct Handle {
    sim: SimBackend,
    id: u64,
    info: StreamInfo,
    stats: Arc<Mutex<StreamStats>>,
}

impl Stream for Handle {
    fn info(&self) -> &StreamInfo {
        &self.info
    }
    fn stats(&self) -> StreamStats {
        *self.stats.lock().unwrap()
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        let mut s = self.sim.state();
        let i = s.streams.iter().position(|x| x.id == self.id);
        let dead = i.map(|i| s.streams.remove(i));
        drop(s);
        drop(dead); // runs the callback's destructor without the lock
    }
}

struct WorkerHandle {
    sim: SimBackend,
    id: u64,
    pending: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
}

impl Worker for WorkerHandle {
    fn waker(&self) -> Waker {
        let p = self.pending.clone();
        Arc::new(move || p.store(true, Relaxed))
    }
    fn failed(&self) -> bool {
        self.failed.load(Relaxed)
    }
}

impl Drop for WorkerHandle {
    fn drop(&mut self) {
        let w = self.sim.state().workers.remove(&self.id);
        drop(w);
    }
}

impl Backend for SimBackend {
    fn now(&self) -> f64 {
        self.state().now
    }
    fn sleep(&self, d: Duration) {
        let until = self.now() + d.as_secs_f64();
        let mut s = self.state();
        // Without a stream nobody wakes the workers. Real ones look around ten times a second all the same.
        if s.streams.is_empty() {
            let now = s.now;
            s.workers.values_mut().filter(|w| w.work.is_some() && w.at.is_none()).for_each(|w| w.at = Some((now, false)));
        }
        drop(s);
        while self.step(until) {}
    }
    fn devices(&self) -> Result<Vec<DeviceInfo>> {
        Ok(self.state().devices.iter().filter(|d| !d.info.hidden).map(|d| d.info.clone()).collect())
    }
    fn device(&self, uid: &str) -> Result<DeviceInfo> {
        self.state().devices.iter().find(|d| d.info.uid == uid).map(|d| d.info.clone()).ok_or_else(|| AudioError::NoSuchDevice(uid.into()))
    }
    fn default_device(&self, d: Direction) -> Result<Option<String>> {
        Ok(self.state().default[d as usize].clone())
    }
    fn cables(&self) -> Result<Vec<Cable>> {
        let given = self.state().cables.clone();
        Ok(given.unwrap_or_else(|| own_driver(self)))
    }
    fn open_input(&self, cfg: &StreamConfig, make: MakeInput<'_>) -> Result<Box<dyn Stream>> {
        self.open(cfg, Direction::Input, |i| Callback::In(make(i)))
    }
    fn open_output(&self, cfg: &StreamConfig, make: MakeOutput<'_>) -> Result<Box<dyn Stream>> {
        self.open(cfg, Direction::Output, |i| Callback::Out(make(i)))
    }
    fn spawn_worker(&self, _name: &str, _period: f64, work: Box<dyn Work>) -> Result<Box<dyn Worker>> {
        let mut s = self.state();
        let id = s.next_id;
        s.next_id += 1;
        let (pending, failed) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let jitter = Jitter { mean: 50e-6, spike_p: 0.0, spike_max: 0.0 };
        s.workers.insert(id, SimWorker { work: Some(work), pending: pending.clone(), failed: failed.clone(), at: None, jitter });
        drop(s);
        Ok(Box::new(WorkerHandle { sim: self.clone(), id, pending, failed }))
    }
    fn events(&self) -> Result<Receiver<DeviceEvent>> {
        let (tx, rx) = channel();
        self.state().subscribers.push(tx);
        Ok(rx)
    }
}

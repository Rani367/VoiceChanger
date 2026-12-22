//! Puts microphone, engine and outputs together and keeps them together while devices come and go.
//!
//! All methods run on one control thread (not the UI thread: opening a device can block). Call
//! [`Session::tick`] every 20 to 50 ms.

use crate::{
    VIRTUAL_MIC_UID, VIRTUAL_SINK_UID,
    backend::*,
    capture::{Capture, CaptureCallback, CaptureShared, CaptureSlot},
    clock::ClockCell,
    engine::{EngineShared, EngineWork, Processor},
    playout::{Playout, PlayoutConfig, PlayoutShared, PlayoutState, PlayoutStats},
    ring::{RingReader, ring},
};
use std::{
    sync::{Arc, Mutex, atomic::Ordering::*, mpsc::Receiver},
    time::Duration,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    Off,
    /// Follow the system default device.
    Default,
    /// One device by UID. While it is unplugged the route is silent, and it resumes on return.
    Uid(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    /// The hidden output behind "Voice Changer Mic".
    VirtualMic = 0,
    /// What the user hears of themselves.
    Monitor = 1,
}

pub const SLOTS: [Slot; 2] = [Slot::VirtualMic, Slot::Monitor];

#[derive(Clone, Debug)]
pub struct SessionConfig {
    pub buffer_frames: u32,
    pub input_channel: u32,
    pub engine_rate: f64,
    pub playout: PlayoutConfig,
    /// Input the engine may lag behind before it drops audio to catch up, seconds.
    pub max_backlog: f64,
    /// Device changes come in bursts; act when they have been quiet this long, seconds.
    pub debounce: f64,
    /// A stream that has not called back for this long is reopened, seconds.
    pub stall: f64,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self { buffer_frames: 128, input_channel: 0, engine_rate: 48000.0, playout: PlayoutConfig::default(), max_backlog: 0.3, debounce: 0.15, stall: 1.0 }
    }
}

/// Things worth telling the user, returned by [`Session::tick`].
#[derive(Clone, Debug, PartialEq)]
pub enum Notice {
    /// The device now in use, if any.
    Input(Option<String>),
    Output(Slot, Option<String>),
    /// The system default input is our own virtual mic; this device is used instead.
    OwnMicAvoided(String),
    /// A Bluetooth microphone forces the headset into its low-quality call mode.
    BluetoothInput(String),
    Failed(AudioError),
    /// The converter crashed. Outputs are silent; build a new session.
    EngineFailed,
}

/// Where the time goes between the mouth and a listener's ear, in seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LatencyReport {
    /// Input device latency plus stream latency (converter and built-in DSP).
    pub input_hardware: f64,
    /// Input buffer plus safety offset.
    pub input_buffer: f64,
    /// Block accumulation, computing time and jitter margin.
    pub engine: f64,
    /// Lookahead the converter declares.
    pub algorithm: f64,
    pub output_buffer: f64,
    pub output_hardware: f64,
}

impl LatencyReport {
    pub fn total(&self) -> f64 {
        self.input_hardware + self.input_buffer + self.engine + self.algorithm + self.output_buffer + self.output_hardware
    }
}

struct Open {
    stream: Box<dyn Stream>,
    callbacks: u64,
    progress_at: f64,
}

struct Output {
    route: Route,
    shared: Arc<PlayoutShared>,
    open: Option<Open>,
}

pub struct Session {
    backend: Arc<dyn Backend>,
    cfg: SessionConfig,
    algorithm: f64,
    capture: CaptureSlot,
    capture_shared: Arc<CaptureShared>,
    engine_shared: Arc<EngineShared>,
    worker: Box<dyn Worker>,
    engine_failed: bool,
    ring: RingReader,
    clock: Arc<ClockCell>,
    input_route: Route,
    input: Option<Open>,
    outputs: [Output; 2],
    events: Receiver<DeviceEvent>,
    running: bool,
    dirty_since: Option<f64>,
    retry_at: f64,
    notices: Vec<Notice>,
    /// Device names last reported: input, then outputs.
    told: [Option<String>; 3],
}

fn is_ours(uid: &str) -> bool {
    uid == VIRTUAL_MIC_UID || uid == VIRTUAL_SINK_UID
}

impl Session {
    pub fn new(backend: Arc<dyn Backend>, processor: Box<dyn Processor>, mut cfg: SessionConfig) -> Result<Self> {
        // See enough blocks before the first sound to know how much their computing time varies.
        cfg.playout.prime = cfg.playout.prime.max(8.0 * processor.block_frames() as f64 / cfg.engine_rate);
        let period = processor.block_frames() as f64 / cfg.engine_rate;
        let algorithm = processor.latency_frames() as f64 / cfg.engine_rate;
        // 0.7 s at 192 kHz, 2.7 s at 48 kHz.
        let (in_writer, in_reader) = ring(1 << 17);
        let (out_writer, out_reader) = ring((2.0 * cfg.engine_rate) as usize);
        let (in_clock, out_clock) = (Arc::new(ClockCell::default()), Arc::new(ClockCell::default()));
        let (capture_shared, engine_shared) = (Arc::new(CaptureShared::default()), Arc::new(EngineShared::default()));
        let capture = Capture { writer: in_writer, clock: in_clock.clone(), shared: capture_shared.clone(), epoch: 0, start: 0.0 };
        let work = EngineWork::new(processor, cfg.engine_rate, cfg.max_backlog, in_reader, in_clock, out_writer, out_clock.clone(), engine_shared.clone());
        let output = |route| Output { route, shared: PlayoutShared::new(1.0), open: None };
        Ok(Self {
            events: backend.events()?,
            worker: backend.spawn_worker("voice-engine", period, Box::new(work))?,
            backend, cfg, algorithm,
            capture: Arc::new(Mutex::new(Some(capture))),
            capture_shared, engine_shared, engine_failed: false,
            ring: out_reader, clock: out_clock,
            input_route: Route::Default, input: None,
            outputs: [output(Route::Uid(VIRTUAL_SINK_UID.into())), output(Route::Off)],
            running: false, dirty_since: None, retry_at: f64::INFINITY, notices: Vec::new(), told: [None, None, None],
        })
    }

    pub fn set_input(&mut self, r: Route) {
        self.input_route = r;
        self.reconcile();
    }
    pub fn set_output(&mut self, slot: Slot, r: Route) {
        self.outputs[slot as usize].route = r;
        self.reconcile();
    }
    pub fn set_gain(&self, slot: Slot, gain: f32) {
        self.outputs[slot as usize].shared.set_gain(gain);
    }

    pub fn start(&mut self) {
        self.running = true;
        self.reconcile();
    }

    /// Fades out, then closes every device.
    pub fn stop(&mut self) {
        self.running = false;
        self.reconcile();
        self.dirty_since = None;
    }

    pub fn is_running(&self) -> bool {
        self.running
    }
    pub fn capture(&self) -> &CaptureShared {
        &self.capture_shared
    }
    pub fn engine(&self) -> &EngineShared {
        &self.engine_shared
    }
    pub fn playout(&self, slot: Slot) -> PlayoutStats {
        self.outputs[slot as usize].shared.stats()
    }
    pub fn take_peak(&self, slot: Slot) -> f32 {
        self.outputs[slot as usize].shared.take_peak()
    }
    pub fn input_stream(&self) -> Option<(&StreamInfo, StreamStats)> {
        self.input.as_ref().map(|o| (o.stream.info(), o.stream.stats()))
    }
    pub fn output_stream(&self, slot: Slot) -> Option<(&StreamInfo, StreamStats)> {
        self.outputs[slot as usize].open.as_ref().map(|o| (o.stream.info(), o.stream.stats()))
    }

    /// `None` until sound flows. For [`Slot::VirtualMic`] add the receiving app's own buffering,
    /// which nobody outside that app can see.
    pub fn latency(&self, slot: Slot) -> Option<LatencyReport> {
        let (i, o) = (self.input.as_ref()?.stream.info(), self.outputs[slot as usize].open.as_ref()?.stream.info());
        let p = self.playout(slot);
        if p.state != PlayoutState::Playing {
            return None;
        }
        let buffer = |s: &StreamInfo| s.seconds(s.endpoint.buffer_frames + s.endpoint.safety_offset);
        let (input_buffer, output_buffer) = (buffer(i), buffer(o));
        Some(LatencyReport {
            input_hardware: i.hardware_latency(),
            input_buffer,
            engine: p.delay - input_buffer - output_buffer,
            algorithm: self.algorithm,
            output_buffer,
            output_hardware: o.hardware_latency(),
        })
    }

    /// Handles device changes and stalled streams. Returns news for the user interface.
    pub fn tick(&mut self) -> Vec<Notice> {
        let now = self.backend.now();
        let mut touched = false;
        while let Ok(e) = self.events.try_recv() {
            touched = true;
            match e {
                DeviceEvent::Died(u) | DeviceEvent::FormatChanged(u) => self.drop_streams(|x| x == u),
                DeviceEvent::ServiceRestarted => self.drop_streams(|_| true),
                DeviceEvent::DevicesChanged | DeviceEvent::DefaultChanged(_) => {}
            }
        }
        if touched {
            self.dirty_since = Some(now);
        }
        let stall = self.cfg.stall;
        let stalled = |o: &mut Option<Open>| {
            let Some(x) = o else { return false };
            let c = x.stream.stats().callbacks;
            if c != x.callbacks {
                (x.callbacks, x.progress_at) = (c, now);
            }
            let dead = now - x.progress_at > stall;
            if dead {
                *o = None;
            }
            dead
        };
        let mut any = stalled(&mut self.input);
        for o in &mut self.outputs {
            any |= stalled(&mut o.open);
        }
        if any {
            self.dirty_since.get_or_insert(now);
        }
        if self.worker.failed() && !self.engine_failed {
            self.engine_failed = true;
            self.notices.push(Notice::EngineFailed);
        }
        if self.dirty_since.is_some_and(|t| now - t >= self.cfg.debounce) || now >= self.retry_at {
            self.reconcile();
        }
        if self.dirty_since.is_none() {
            self.tell_changes();
        }
        std::mem::take(&mut self.notices)
    }

    /// Reports which devices are in use once things have settled.
    fn tell_changes(&mut self) {
        let name = |o: &Option<Open>| o.as_ref().map(|o| o.stream.info().name.clone());
        let now = [name(&self.input), name(&self.outputs[0].open), name(&self.outputs[1].open)];
        if now[0] != self.told[0] {
            self.notices.push(Notice::Input(now[0].clone()));
        }
        for s in SLOTS {
            if now[s as usize + 1] != self.told[s as usize + 1] {
                self.notices.push(Notice::Output(s, now[s as usize + 1].clone()));
            }
        }
        self.told = now;
    }

    /// For devices that are already gone: no fade is possible.
    fn drop_streams(&mut self, which: impl Fn(&str) -> bool) {
        let hit = |o: &mut Option<Open>| {
            if o.as_ref().is_some_and(|x| which(&x.stream.info().uid)) {
                *o = None;
            }
        };
        hit(&mut self.input);
        for o in &mut self.outputs {
            hit(&mut o.open);
        }
    }

    /// Fades the given outputs to silence and waits until that silence has been played.
    fn quiet(&self, slots: &[Slot]) {
        let live = || slots.iter().map(|s| &self.outputs[*s as usize]).filter(|o| o.open.is_some());
        let mut rest: f64 = 0.0;
        for o in live() {
            o.shared.enabled.store(false, Relaxed);
            let i = o.open.as_ref().unwrap().stream.info();
            rest = rest.max(i.seconds(2 * i.endpoint.buffer_frames + i.endpoint.safety_offset));
        }
        if rest == 0.0 {
            return;
        }
        // A device that stopped calling back must not hold us up.
        for _ in 0..50 {
            if live().all(|o| o.shared.stats().state == PlayoutState::Silent) {
                break;
            }
            self.backend.sleep(Duration::from_millis(2));
        }
        self.backend.sleep(Duration::from_secs_f64(rest));
    }

    fn wanted_input(&mut self) -> Option<DeviceInfo> {
        let uid = match &self.input_route {
            Route::Off => return None,
            Route::Uid(u) => u.clone(),
            Route::Default => self.backend.default_device(Direction::Input).ok()??,
        };
        if !is_ours(&uid) {
            return self.backend.device(&uid).ok().filter(|d| d.input.is_some());
        }
        // Listening to our own output would be a loop. Prefer the built-in microphone.
        let all = self.backend.devices().ok()?;
        let mut others: Vec<_> = all.into_iter().filter(|d| d.input.is_some() && !is_ours(&d.uid)).collect();
        others.sort_by_key(|d| match d.transport {
            Transport::BuiltIn => 0,
            Transport::Usb => 1,
            _ => 2,
        });
        others.into_iter().next()
    }

    fn wanted_output(&self, slot: Slot) -> Option<DeviceInfo> {
        let uid = match &self.outputs[slot as usize].route {
            Route::Off => return None,
            Route::Uid(u) => u.clone(),
            Route::Default => self.backend.default_device(Direction::Output).ok()??,
        };
        // The monitor must never feed the virtual mic a second copy.
        if slot == Slot::Monitor && is_ours(&uid) {
            return None;
        }
        self.backend.device(&uid).ok().filter(|d| d.output.is_some())
    }

    /// Makes the open streams match the routes.
    fn reconcile(&mut self) {
        self.dirty_since = None;
        self.retry_at = f64::INFINITY;
        let fits = |o: &Option<Open>, want: &Option<DeviceInfo>| match (o, want) {
            (None, None) => true,
            (Some(o), Some(w)) => o.stream.info().uid == w.uid && o.stream.info().rate == w.rate,
            _ => false,
        };
        let want_in = if self.running { self.wanted_input() } else { None };
        let want_out = SLOTS.map(|s| if self.running { self.wanted_output(s) } else { None });
        let change_in = !fits(&self.input, &want_in);
        let change_out = SLOTS.map(|s| !fits(&self.outputs[s as usize].open, &want_out[s as usize]));

        // Fade whatever is affected, all at once.
        let affected: Vec<Slot> = SLOTS.into_iter().filter(|s| change_in || change_out[*s as usize]).collect();
        self.quiet(&affected);

        if change_in {
            self.input = None;
            if let Some(w) = want_in {
                match self.open_input(&w) {
                    Ok(o) => {
                        self.input = Some(o);
                        if matches!(self.input_route, Route::Default) && self.backend.default_device(Direction::Input).ok().flatten().is_some_and(|u| is_ours(&u)) {
                            self.notices.push(Notice::OwnMicAvoided(w.name.clone()));
                        }
                        if w.transport == Transport::Bluetooth {
                            self.notices.push(Notice::BluetoothInput(w.name.clone()));
                        }
                    }
                    Err(e) => self.failed(e),
                }
            }
        }
        for (s, want) in SLOTS.into_iter().zip(want_out) {
            let i = s as usize;
            if change_out[i] {
                self.outputs[i].open = None;
                if let Some(w) = want {
                    match self.open_output(s, &w) {
                        Ok(o) => self.outputs[i].open = Some(o),
                        Err(e) => self.failed(e),
                    }
                }
            }
            self.outputs[i].shared.enabled.store(true, Relaxed);
        }
    }

    fn failed(&mut self, e: AudioError) {
        self.notices.push(Notice::Failed(e));
        self.retry_at = self.backend.now() + 1.0;
    }

    fn opened(&self, stream: Box<dyn Stream>) -> Open {
        Open { stream, callbacks: 0, progress_at: self.backend.now() }
    }

    fn open_input(&self, d: &DeviceInfo) -> Result<Open> {
        let cfg = StreamConfig { uid: d.uid.clone(), buffer_frames: self.cfg.buffer_frames, channel: self.cfg.input_channel };
        let waker = self.worker.waker();
        let slot = &self.capture;
        let make: MakeInput<'_> = Box::new(move |i| match CaptureCallback::new(slot, i, waker) {
            Some(c) => Box::new(c),
            // Unreachable while `self.input` is dropped first; stay silent rather than panic.
            None => Box::new(Ignore),
        });
        Ok(self.opened(self.backend.open_input(&cfg, make)?))
    }

    fn open_output(&self, slot: Slot, d: &DeviceInfo) -> Result<Open> {
        let cfg = StreamConfig { uid: d.uid.clone(), buffer_frames: self.cfg.buffer_frames, channel: 0 };
        let shared = self.outputs[slot as usize].shared.clone();
        shared.enabled.store(true, Relaxed);
        let make: MakeOutput<'_> =
            Box::new(|i| Box::new(Playout::new(self.ring.clone(), self.clock.clone(), shared, self.cfg.playout, i, self.cfg.engine_rate)));
        Ok(self.opened(self.backend.open_output(&cfg, make)?))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Ignore;
impl InputSink for Ignore {
    fn capture(&mut self, _: &BlockTime, _: &[f32]) {}
}

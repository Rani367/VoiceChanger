//! Tests the real hardware path without a microphone and without a sound: wraps a backend, adds an
//! input device made of a real-time thread, and replaces everything sent to real outputs by digital
//! silence after handing a copy to the test.
#![cfg(any(target_os = "macos", windows))]

use crate::{
    backend::*,
    native::{enter_real_time, host_now},
    ring::RingWriter,
};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering::*},
        mpsc::Receiver,
    },
    time::Duration,
};

pub const SYNTHETIC_MIC_UID: &str = "dev.voicechanger.test.synthetic-mic";

pub struct Synthetic<B> {
    inner: B,
    info: DeviceInfo,
    ppm: f64,
    signal: Arc<dyn Fn(f64) -> f32 + Send + Sync>,
    tap: Mutex<Option<RingWriter>>,
}

impl<B: Backend> Synthetic<B> {
    /// The microphone runs `ppm` off the host clock and hears `signal(capture host time)`. The
    /// first output opened hands its audio to `tap`.
    pub fn new(inner: B, ppm: f64, signal: Arc<dyn Fn(f64) -> f32 + Send + Sync>, tap: Option<RingWriter>) -> Self {
        let mut info = crate::sim::SimDevice::new(SYNTHETIC_MIC_UID, Direction::Input, 48000.0).info;
        info.name = "Synthetic microphone".into();
        info.input = Some(Endpoint { channels: 1, device_latency: 0, safety_offset: 0, stream_latency: 0, buffer_frames: 128, buffer_range: (32, 4096) });
        Self { inner, info, ppm, signal, tap: Mutex::new(tap) }
    }
}

/// Renders, copies to the tap, then writes zeros.
struct Muted {
    inner: Box<dyn OutputSource>,
    tap: Option<RingWriter>,
}

impl OutputSource for Muted {
    fn render(&mut self, t: &BlockTime, mono: &mut [f32]) {
        self.inner.render(t, mono);
        if let Some(w) = &mut self.tap {
            w.write(mono);
        }
        mono.fill(0.0);
    }
}

struct Thread {
    info: StreamInfo,
    stop: Arc<AtomicBool>,
    callbacks: Arc<AtomicU64>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Stream for Thread {
    fn info(&self) -> &StreamInfo {
        &self.info
    }
    fn stats(&self) -> StreamStats {
        let callbacks = self.callbacks.load(Relaxed);
        let n = self.info.endpoint.buffer_frames;
        StreamStats { callbacks, frames: callbacks * n as u64, last_block_frames: n, ..Default::default() }
    }
}

impl Drop for Thread {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl<B: Backend> Backend for Synthetic<B> {
    fn now(&self) -> f64 {
        self.inner.now()
    }
    fn sleep(&self, d: Duration) {
        self.inner.sleep(d)
    }
    fn devices(&self) -> Result<Vec<DeviceInfo>> {
        let mut v = self.inner.devices()?;
        v.push(self.info.clone());
        Ok(v)
    }
    fn device(&self, uid: &str) -> Result<DeviceInfo> {
        if uid == SYNTHETIC_MIC_UID { Ok(self.info.clone()) } else { self.inner.device(uid) }
    }
    fn default_device(&self, d: Direction) -> Result<Option<String>> {
        match d {
            Direction::Input => Ok(Some(SYNTHETIC_MIC_UID.into())),
            Direction::Output => self.inner.default_device(d),
        }
    }
    fn cables(&self) -> Result<Vec<Cable>> {
        self.inner.cables()
    }
    /// Only the synthetic device can be opened: this wrapper never touches a real microphone.
    fn open_input(&self, cfg: &StreamConfig, make: MakeInput<'_>) -> Result<Box<dyn Stream>> {
        if cfg.uid != SYNTHETIC_MIC_UID {
            return Err(AudioError::Unsupported("real inputs are disabled in this test".into()));
        }
        let mut endpoint = self.info.input.clone().unwrap();
        endpoint.buffer_frames = cfg.buffer_frames.clamp(endpoint.buffer_range.0, endpoint.buffer_range.1);
        let n = endpoint.buffer_frames as usize;
        let info = StreamInfo {
            uid: cfg.uid.clone(), name: self.info.name.clone(), direction: Direction::Input, transport: Transport::Virtual, rate: self.info.rate, clock_domain: 0, endpoint, detail: "synthetic".into(),
        };
        let mut sink = make(&info);
        let (stop, callbacks) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU64::new(0)));
        let (s, c, signal) = (stop.clone(), callbacks.clone(), self.signal.clone());
        let spf = 1.0 / (self.info.rate * (1.0 + self.ppm * 1e-6));
        let handle = std::thread::spawn(move || {
            let _priority = enter_real_time(n as f64 * spf, 0.2 * n as f64 * spf);
            let start = host_now() + 0.01;
            let mut buf = vec![0.0f32; n];
            let mut k = 0u64;
            while !s.load(Relaxed) {
                let first = start + k as f64 * spf;
                let due = first + n as f64 * spf;
                while host_now() < due {
                    std::thread::sleep(Duration::from_secs_f64((due - host_now()).max(1e-6)));
                }
                for (i, x) in buf.iter_mut().enumerate() {
                    *x = signal(first + i as f64 * spf);
                }
                sink.capture(&BlockTime { sample_time: k as f64, host_time: first, now: host_now() }, &buf);
                k += n as u64;
                c.fetch_add(1, Relaxed);
            }
        });
        Ok(Box::new(Thread { info, stop, callbacks, handle: Some(handle) }))
    }
    fn open_output(&self, cfg: &StreamConfig, make: MakeOutput<'_>) -> Result<Box<dyn Stream>> {
        let tap = self.tap.lock().unwrap().take();
        self.inner.open_output(cfg, Box::new(move |i| Box::new(Muted { inner: make(i), tap })))
    }
    fn spawn_worker(&self, name: &str, period: f64, work: Box<dyn Work>) -> Result<Box<dyn Worker>> {
        self.inner.spawn_worker(name, period, work)
    }
    fn events(&self) -> Result<Receiver<DeviceEvent>> {
        self.inner.events()
    }
}

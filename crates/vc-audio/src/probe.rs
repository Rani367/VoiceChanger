//! Proves that a virtual cable works: plays a quiet tone into one end and listens at the other.
//! For the setup screen, the command line tool and the tests. No real microphone is involved, but
//! the system asks for microphone permission because a cable's end is one to it.

use crate::{
    backend::*,
    clock::{ClockCell, ClockPoint, Dll},
    ring::{RingWriter, ring},
};
use std::{
    f64::consts::TAU,
    sync::{Arc, atomic::{AtomicBool, AtomicU64, Ordering::*}},
    time::Duration,
};

const HZ: f64 = 500.0;
/// -40 dBFS. Nothing is heard from a cable unless the user has switched "listen to this device" on.
const LEVEL: f64 = 0.01;
/// Silence before the tone, so that both clocks are known when it starts.
const LEAD_IN: f64 = 1.0;
/// Deviation from a pure tone that still counts as whole: half of what a lost sample gives.
const CLEAN: f64 = 0.03;
/// VB-CABLE sometimes skips once while it settles: in 7 of 60 openings on Windows Server 2025, at
/// any buffer size, never later than 2.8 s. Nothing we do prevents it, and it is over before a call
/// has begun.
const SETTLE: f64 = 3.0;

#[derive(Clone, Debug, PartialEq)]
pub struct CableReport {
    /// From the time stamp of a played frame to the time stamp of the same frame when captured,
    /// seconds. `None` if nothing arrived.
    pub latency: Option<f64>,
    /// Level of the tone at the other end, 1 = unchanged. Volume settings of both ends count.
    pub gain: f64,
    /// Largest deviation from a pure tone, 1 = as large as the tone. A lost sample gives about 0.06.
    pub distortion: f64,
    /// Where the tone broke, seconds after its start. Breaks closer than 20 ms count as one.
    pub breaks: Vec<f64>,
    /// Seconds of older sound that came out before anything was sent. Cables keep the last thing
    /// they carried and play it to the next listener.
    pub leftover: f64,
    pub played: StreamStats,
    pub captured: StreamStats,
    pub sink: StreamInfo,
    pub mic: StreamInfo,
}

impl CableReport {
    /// The tone arrived, and arrived whole once the cable had settled.
    pub fn is_clean(&self) -> bool {
        self.latency.is_some() && self.breaks.iter().all(|t| *t < SETTLE)
    }
}

/// Silence, then a tone that starts at a known time. From then on it counts samples: following the
/// clock would turn every correction of the clock into a break that no listener would hear.
struct Tone {
    clock: Dll,
    start: Arc<AtomicU64>,
    over: Arc<AtomicBool>,
    /// Time since the start at the next block, and per frame.
    running: Option<(f64, f64)>,
}
impl OutputSource for Tone {
    fn render(&mut self, t: &BlockTime, x: &mut [f32]) {
        if self.over.load(Relaxed) {
            return x.fill(0.0);
        }
        self.clock.update(t.sample_time, t.host_time);
        let (at, spf) = self.running.unwrap_or_else(|| (self.clock.host() - f64::from_bits(self.start.load(Relaxed)), self.clock.spf()));
        for (i, x) in x.iter_mut().enumerate() {
            let at = at + i as f64 * spf;
            *x = if at > 0.0 { (LEVEL * (TAU * HZ * at).sin()) as f32 } else { 0.0 };
        }
        let next = at + x.len() as f64 * spf;
        if next > 0.0 {
            self.running = Some((next, spf));
        }
    }
}

struct Record {
    clock: Dll,
    ring: RingWriter,
    at: Arc<ClockCell>,
}
impl InputSink for Record {
    fn capture(&mut self, t: &BlockTime, x: &[f32]) {
        self.clock.update(t.sample_time, t.host_time);
        self.at.publish(ClockPoint { epoch: 1, pos: self.ring.end() as f64, host: self.clock.host(), spf: self.clock.spf(), ..Default::default() });
        self.ring.write(x);
    }
}

/// Takes `seconds` plus about two. Run it on a control thread. `frames` is the buffer size of both
/// ends; what listeners hear is made with [`crate::SessionConfig::buffer_frames`].
pub fn test_cable(b: &dyn Backend, c: &Cable, seconds: f64, frames: u32) -> Result<CableReport> {
    let cfg = |u: &str| StreamConfig { uid: u.into(), buffer_frames: frames, channel: 0 };
    let (start, at) = (Arc::new(AtomicU64::new(f64::MAX.to_bits())), Arc::new(ClockCell::default()));
    let mut heard = None;
    let mic = b.open_input(&cfg(&c.mic), Box::new(|i| {
        let (w, r) = ring((i.rate * (seconds + LEAD_IN + 3.0)) as usize);
        heard = Some((w.end(), r));
        Box::new(Record { clock: Dll::new(i.rate), ring: w, at: at.clone() })
    }))?;
    let over = Arc::new(AtomicBool::new(false));
    let (s, o) = (start.clone(), over.clone());
    let sink = b.open_output(&cfg(&c.sink), Box::new(move |i| Box::new(Tone { clock: Dll::new(i.rate), start: s, over: o, running: None })))?;
    b.sleep(Duration::from_secs_f64(LEAD_IN));
    let t0 = b.now() + 0.2;
    start.store(t0.to_bits(), Relaxed);
    b.sleep(Duration::from_secs_f64(0.2 + seconds));
    let (played, captured) = (sink.stats(), mic.stats());
    let (sink_info, mic_info) = (sink.info().clone(), mic.info().clone());
    // Close the microphone first: the end of the tone is not part of the test.
    drop(mic);
    over.store(true, Relaxed);
    b.sleep(crate::session::CABLE_FLUSH);
    drop(sink);

    let (origin, r) = heard.unwrap();
    let mut x = vec![0.0f32; (r.end() - origin) as usize];
    r.read(origin, &mut x);
    // The tone may arrive at any volume; its loudest part tells which.
    let gain = x.iter().fold(0.0f32, |m, v| m.max(v.abs())) as f64 / LEVEL;
    let mut report = CableReport { latency: None, gain, distortion: 0.0, breaks: Vec::new(), leftover: 0.0, played, captured, sink: sink_info, mic: mic_info };
    let Some(clock) = at.read().filter(|p| p.epoch == 1 && gain > 1e-3) else { return Ok(report) };
    let loud = |v: &f32| v.abs() as f64 > 0.1 * gain * LEVEL;
    // Nothing we sent can arrive before it was sent. Allow 5 ms for the error of both clocks.
    let sent = (clock.pos + (t0 - 0.005 - clock.host) / clock.spf - origin as f64).clamp(0.0, x.len() as f64) as usize;
    report.leftover = x[..sent].iter().rposition(loud).map_or(0.0, |i| (i + 1) as f64 * clock.spf);
    let Some(onset) = x[sent..].iter().position(loud).map(|i| sent + i) else { return Ok(report) };
    // The first sample above a tenth of the level is 32 us into a sine.
    let into = 0.1f64.asin() / (TAU * HZ);
    report.latency = Some(clock.host_at((origin + onset as u64) as f64) - into - t0);
    // A sine satisfies x[n] = 2cos(w) x[n-1] - x[n-2]; clicks and gaps do not.
    let k = 2.0 * (TAU * HZ * clock.spf).cos();
    let body = &x[(onset + 480).min(x.len())..];
    for (i, w) in body.windows(3).enumerate() {
        let off = (w[2] as f64 - k * w[1] as f64 + w[0] as f64).abs() / (gain * LEVEL);
        report.distortion = report.distortion.max(off);
        let at = (i + 480) as f64 * clock.spf;
        if off >= CLEAN && report.breaks.last().is_none_or(|b| at - b > 0.02) {
            report.breaks.push(at);
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::*;
    use std::sync::Mutex;

    /// A simulated cable that delivers 12.5 ms later at half the volume, with or without a hole.
    fn run(hole: Option<f64>, connected: bool) -> CableReport {
        let sim = SimBackend::new(4);
        for (u, d, ppm) in [("sink", Direction::Output, 30.0), ("mic", Direction::Input, -20.0)] {
            let mut v = SimDevice::new(u, d, 48000.0).ppm(ppm);
            let e = v.info.input.as_mut().or(v.info.output.as_mut()).unwrap();
            (e.device_latency, e.stream_latency) = (0, 0);
            sim.plug(v);
        }
        let wire = Arc::new(Mutex::new(std::collections::VecDeque::<(f64, f32)>::new()));
        let w = wire.clone();
        sim.listen("sink", Box::new(move |p: &Played| {
            let mut w = w.lock().unwrap();
            w.extend(p.samples.iter().enumerate().map(|(i, x)| (p.time + i as f64 * p.seconds_per_frame, *x)));
            let extra = w.len().saturating_sub(48000);
            w.drain(..extra);
        }));
        sim.set_signal("mic", Arc::new(move |t| {
            let (w, t) = (wire.lock().unwrap(), t - 0.0125);
            let i = w.partition_point(|x| x.0 <= t);
            if !connected || i == 0 || i == w.len() {
                return 0.0;
            }
            let (a, b) = (w[i - 1], w[i]);
            let x = a.1 + (b.1 - a.1) * ((t - a.0) / (b.0 - a.0)) as f32;
            // The tone starts 1.2 s after the test does.
            if hole.is_some_and(|h| (0.0..0.001).contains(&(t - 1.0e6 - 1.2 - h))) { 0.0 } else { 0.5 * x }
        }));
        let c = Cable { sink: "sink".into(), mic: "mic".into(), name: "x".into(), known: true };
        test_cable(&sim, &c, 5.0, 128).unwrap()
    }

    #[test]
    fn a_cable_is_measured() {
        let r = run(None, true);
        assert!(r.is_clean() && (r.latency.unwrap() - 0.0125).abs() < 5e-5 && (r.gain - 0.5).abs() < 0.01, "{r:?}");
        assert!(r.breaks.is_empty());
        for (hole, clean) in [(0.8, true), (4.0, false)] {
            let r = run(Some(hole), true);
            assert!(r.is_clean() == clean && r.breaks.len() == 1 && (r.breaks[0] - hole).abs() < 0.02, "{:?}", r.breaks);
        }
        let r = run(None, false);
        assert!(!r.is_clean() && r.latency.is_none());
    }
}

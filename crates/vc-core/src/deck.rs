//! Plays recordings to the user, on its own stream: it works without a microphone and never touches
//! what others hear. All sides of a take run in step, so switching between them keeps the position.

use crate::{
    graph::Meters,
    level::{RATE, from_db},
};
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::*},
};
use vc_audio::{AudioError, Backend, BlockTime, OutputSource, Stream, StreamConfig, StreamInfo, resample::Kernel};
use vc_dsp::{
    Block,
    level::{Limiter, loudness},
};

/// The original and its versions.
pub const SIDES: usize = 256;
/// Every side is brought to this loudness: quiet enough that peaks of speech fit.
const LEVEL: f32 = -20.0;
/// Largest piece rendered at once.
const CHUNK: usize = 512;
/// Silence in front of the audio, so the interpolation may look back.
const PAD: usize = 256;

pub struct Track {
    audio: Arc<[f32]>,
    gain: f32,
}

impl Track {
    pub fn new(audio: Vec<f32>) -> Self {
        // Not limited by the peak: that would make this side quieter than the others.
        let gain = loudness(&audio).map_or(1.0, |l| from_db((LEVEL - l).clamp(-40.0, 40.0)));
        Self { audio: audio.into(), gain }
    }
    /// Without matching the loudness.
    pub fn as_is(audio: Arc<[f32]>) -> Self {
        Self { audio, gain: 1.0 }
    }
}

struct Shared {
    tracks: [OnceLock<Track>; SIDES],
    side: AtomicUsize,
    playing: AtomicBool,
    looping: AtomicBool,
    /// Next sample at [`RATE`], as `f64` bits.
    position: AtomicU64,
    /// Where to go next, 0..1, or not a number. It waits until there is something to play.
    seek: AtomicU64,
    /// The part that is played, 0..1, as `f64` bits.
    range: [AtomicU64; 2],
    /// Nothing is audible any more after the end or a pause.
    resting: AtomicBool,
    volume: AtomicU32,
}

pub struct Deck {
    shared: Arc<Shared>,
    meters: Option<Arc<Meters>>,
    stream: Option<Box<dyn Stream>>,
}

impl Deck {
    /// `meters` shows the position, for the one deck that is the player.
    pub fn new(meters: Option<Arc<Meters>>) -> Self {
        let shared = Shared {
            tracks: [const { OnceLock::new() }; SIDES], side: AtomicUsize::new(0), playing: AtomicBool::new(false), looping: AtomicBool::new(false),
            position: AtomicU64::new(0), seek: AtomicU64::new(f64::NAN.to_bits()), range: [0f64, 1.0].map(|x| AtomicU64::new(x.to_bits())), resting: AtomicBool::new(true), volume: AtomicU32::new(1f32.to_bits()),
        };
        Self { shared: Arc::new(shared), meters, stream: None }
    }

    pub fn has(&self, side: usize) -> bool {
        self.shared.tracks.get(side).is_some_and(|t| t.get().is_some())
    }
    /// Adds a side, even while others play.
    pub fn load(&self, side: usize, t: Track) {
        if let Some(slot) = self.shared.tracks.get(side) {
            let _ = slot.set(t);
        }
    }

    /// Plays `side` through the device `uid`, from where the last side was. After an error it is paused.
    pub fn play(&mut self, backend: &dyn Backend, uid: &str, side: usize) -> Result<(), AudioError> {
        self.shared.side.store(side, Relaxed);
        self.shared.resting.store(false, Relaxed);
        self.shared.playing.store(true, Relaxed);
        if self.device() != Some(uid) {
            self.stream = None;
            let (shared, meters) = (self.shared.clone(), self.meters.clone());
            let cfg = StreamConfig { uid: uid.into(), buffer_frames: 256, channel: 0 };
            let opened = backend.open_output(&cfg, Box::new(move |info| Box::new(Source::new(shared, meters, info))));
            self.stream = Some(opened.inspect_err(|_| self.pause())?);
        }
        Ok(())
    }

    /// Call it regularly. Goes on through `uid` when that is another device than before, or when the
    /// stream was lost, and gives the device back once everything has faded out.
    pub fn look_after(&mut self, backend: &dyn Backend, uid: Option<&str>) -> Result<(), AudioError> {
        if !self.playing() {
            self.rest(false);
            return Ok(());
        }
        if self.device() == uid && uid.is_some() {
            return Ok(());
        }
        self.stream = None;
        match uid {
            Some(uid) => self.play(backend, uid, self.shared.side.load(Relaxed)),
            None => {
                self.pause();
                Ok(())
            }
        }
    }

    pub fn pause(&self) {
        self.shared.playing.store(false, Relaxed);
    }
    pub fn seek(&self, to: f32) {
        let [from, end] = self.shared.range.each_ref().map(|r| f64::from_bits(r.load(Relaxed)) as f32);
        let to = if to.is_nan() { 0.0 } else { to }.clamp(from, end.max(from));
        self.shared.seek.store((to.clamp(0.0, 1.0) as f64).to_bits(), Relaxed);
        if let Some(m) = &self.meters {
            m.position.store(to.clamp(0.0, 1.0).to_bits(), Relaxed);
        }
    }
    /// Plays only this part, 0..1.
    pub fn set_range(&self, range: [f32; 2]) {
        self.shared.range.iter().zip(range).for_each(|(r, x)| r.store((x as f64).to_bits(), Relaxed));
    }
    pub fn set_looping(&self, on: bool) {
        self.shared.looping.store(on, Relaxed);
    }
    pub fn set_volume(&self, v: f32) {
        self.shared.volume.store(v.to_bits(), Relaxed);
    }
    pub fn playing(&self) -> bool {
        self.shared.playing.load(Relaxed)
    }
    /// The device it plays to, while it is open.
    pub fn device(&self) -> Option<&str> {
        self.stream.as_ref().map(|s| s.info().uid.as_str())
    }
    /// Closes the device once everything has faded out, or at once when the device is gone.
    pub fn rest(&mut self, now: bool) {
        if now || self.shared.resting.load(Relaxed) {
            self.stream = None;
        }
    }
}

struct Source {
    shared: Arc<Shared>,
    meters: Option<Arc<Meters>>,
    kernel: Kernel,
    /// Samples at [`RATE`] per frame of the device.
    step: f64,
    /// Heard now, and the one that fades out.
    side: usize,
    before: usize,
    cross: f32,
    fade: f32,
    /// Change of a fade per frame: 8 ms.
    slope: f32,
    limiter: Limiter,
    scratch: Vec<f32>,
    old: Vec<f32>,
}

impl Source {
    fn new(shared: Arc<Shared>, meters: Option<Arc<Meters>>, info: &StreamInfo) -> Self {
        let step = RATE as f64 / info.rate;
        let kernel = Kernel::new(step, 32);
        let room = (CHUNK as f64 * step) as usize + 2 * kernel.half() + 8;
        let side = shared.side.load(Relaxed);
        Self { shared, meters, kernel, step, side, before: side, cross: 1.0, fade: 0.0, slope: (1.0 / (0.008 * info.rate)) as f32, limiter: Limiter::new(), scratch: vec![0.0; room], old: vec![0.0; CHUNK] }
    }

    fn read(&mut self, side: usize, pos: f64, out: &mut [f32]) {
        let Some(t) = self.shared.tracks[side].get() else { return out.fill(0.0) };
        let at = pos + PAD as f64;
        let (first, n) = self.kernel.span(at, self.step, out.len());
        let scratch = &mut self.scratch[..n];
        for (i, s) in scratch.iter_mut().enumerate() {
            *s = (first as usize + i).checked_sub(PAD).and_then(|k| t.audio.get(k)).copied().unwrap_or(0.0);
        }
        self.kernel.render(scratch, first, at, self.step, out);
        out.iter_mut().for_each(|v| *v *= t.gain);
    }

    fn chunk(&mut self, out: &mut [f32]) {
        let s = self.shared.clone();
        let mut pos = f64::from_bits(s.position.load(Relaxed));
        let seek = f64::from_bits(s.seek.load(Relaxed));
        let len = s.tracks[self.side].get().map_or(0, |t| t.audio.len()) as f64;
        let sought = self.fade == 0.0 && !seek.is_nan();
        if sought {
            pos = seek * len;
            s.seek.store(f64::NAN.to_bits(), Relaxed);
        }
        let [from, to] = s.range.each_ref().map(|r| f64::from_bits(r.load(Relaxed)) * len);
        if s.playing.load(Relaxed) && !(from..to).contains(&pos) {
            let ended = pos >= to && (self.fade > 0.0 || sought || len == 0.0);
            if ended && !(s.looping.load(Relaxed) && len > 0.0) {
                s.playing.store(false, Relaxed);
            }
            if self.fade > 0.0 && (pos < from || to < len) {
                // In the middle of a sound: it fades out before it goes to the start.
                s.seek.store(s.range[0].load(Relaxed), Relaxed);
            } else {
                pos = from;
                self.fade = if s.playing.load(Relaxed) { self.fade } else { 0.0 };
            }
        }
        let on = s.playing.load(Relaxed) && f64::from_bits(s.seek.load(Relaxed)).is_nan();
        if !on && self.fade == 0.0 {
            out.fill(0.0);
            s.resting.store(!s.playing.load(Relaxed), Relaxed);
        } else {
            let wanted = s.side.load(Relaxed);
            if wanted != self.side && self.cross >= 1.0 && s.tracks[wanted].get().is_some() {
                (self.before, self.side, self.cross) = (self.side, wanted, 0.0);
            }
            self.read(self.side, pos, out);
            let mut old = std::mem::take(&mut self.old);
            let crossing = self.cross < 1.0;
            if crossing {
                self.read(self.before, pos, &mut old[..out.len()]);
            }
            let volume = f32::from_bits(s.volume.load(Relaxed));
            for (o, b) in out.iter_mut().zip(&old) {
                if crossing {
                    self.cross = (self.cross + self.slope).min(1.0);
                    *o = b + (*o - b) * self.cross;
                }
                self.fade = (self.fade + if on { self.slope } else { -self.slope }).clamp(0.0, 1.0);
                *o *= self.fade * volume;
            }
            self.limiter.process(out);
            self.old = old;
            pos += out.len() as f64 * self.step;
        }
        s.position.store(pos.to_bits(), Relaxed);
        if let Some(m) = &self.meters {
            m.position.store(if len > 0.0 { (pos / len).min(1.0) as f32 } else { 0.0 }.to_bits(), Relaxed);
        }
    }
}

impl OutputSource for Source {
    fn render(&mut self, _: &BlockTime, mono: &mut [f32]) {
        mono.chunks_mut(CHUNK).for_each(|c| self.chunk(c));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::speech;
    use std::{sync::Mutex, time::Duration};
    use vc_audio::{Direction, sim::*};

    fn rig(rate: f64) -> (SimBackend, Arc<Mutex<Vec<f32>>>) {
        let sim = SimBackend::new(1);
        sim.plug(SimDevice::new("phones", Direction::Output, rate));
        let heard = Arc::new(Mutex::new(Vec::new()));
        let h = heard.clone();
        sim.listen("phones", Box::new(move |p| h.lock().unwrap().extend_from_slice(p.samples)));
        (sim, heard)
    }

    fn tone(hz: f64, amp: f64) -> Vec<f32> {
        (0..240_000).map(|i| (amp * (std::f64::consts::TAU * hz * i as f64 / 48_000.0).sin()) as f32).collect()
    }

    /// Two sides of different loudness carry the same melody. Switching must not jump in time or level.
    #[test]
    fn sides_are_in_step_and_equally_loud() {
        for rate in [48_000.0, 44_100.0] {
            let (sim, heard) = rig(rate);
            let mut d = Deck::new(None);
            d.load(0, Track::new(tone(500.0, 0.4)));
            d.load(1, Track::new(tone(500.0, 0.02)));
            for side in [0, 1, 0, 1] {
                d.play(&sim, "phones", side).unwrap();
                sim.sleep(Duration::from_millis(400));
            }
            let x = heard.lock().unwrap().clone();
            let from = x.iter().position(|v| v.abs() > 0.01).unwrap() + 2000;
            // The same sine all the way: what remains after cancelling it is nothing.
            let c = 2.0 * (std::f64::consts::TAU * 500.0 / rate).cos() as f32;
            let rest = x[from..].windows(3).map(|w| (w[0] - c * w[1] + w[2]).abs()).fold(0.0, f32::max);
            assert!(rest < 1e-4, "{rate}: {rest}");
        }
    }

    /// Only the chosen part is heard, and cutting into the middle of a tone makes no click.
    #[test]
    fn plays_a_part() {
        let (sim, heard) = rig(48_000.0);
        let meters = Arc::new(Meters::default());
        let mut d = Deck::new(Some(meters.clone()));
        d.load(0, Track::new(tone(300.0, 0.4)));
        d.set_range([0.4, 0.6]);
        d.play(&sim, "phones", 0).unwrap();
        sim.sleep(Duration::from_millis(500));
        assert!((0.48..0.52).contains(&meters.position()), "{}", meters.position());
        sim.sleep(Duration::from_millis(700));
        assert!(!d.playing(), "ends with the part");
        assert!((meters.position() - 0.4).abs() < 1e-3, "ready to play it again");
        let loud = |x: &[f32]| x.iter().filter(|v| v.abs() > 0.01).count() as f32 / 48_000.0;
        let once = loud(&heard.lock().unwrap());
        assert!((0.9..1.1).contains(&once), "{once} s");
        d.seek(0.9);
        d.seek(0.1);
        assert!((meters.position() - 0.4).abs() < 1e-3, "nobody gets out of it");
        d.set_looping(true);
        d.play(&sim, "phones", 0).unwrap();
        sim.sleep(Duration::from_millis(3300));
        assert!(d.playing() && (0.4..=0.61).contains(&meters.position()));
        let steepest = heard.lock().unwrap().windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(steepest < 0.02, "{steepest}");
    }

    #[test]
    fn plays_to_the_end_pauses_seeks_and_loops() {
        let (sim, heard) = rig(48_000.0);
        let meters = Arc::new(Meters::default());
        let mut d = Deck::new(Some(meters.clone()));
        d.load(0, Track::new(speech(150.0, 2.0, 0.3, 1)));
        d.play(&sim, "phones", 0).unwrap();
        sim.sleep(Duration::from_millis(1000));
        d.pause();
        sim.sleep(Duration::from_millis(100));
        let at = meters.position();
        assert!((0.45..0.52).contains(&at), "{at}");
        sim.sleep(Duration::from_millis(300));
        assert_eq!(meters.position(), at, "a pause keeps the position");
        d.rest(false);
        assert_eq!(d.device(), None, "the device is given back");
        d.seek(0.75);
        d.play(&sim, "phones", 0).unwrap();
        sim.sleep(Duration::from_millis(800));
        assert!(!d.playing(), "ended by itself");
        assert_eq!(meters.position(), 0.0, "ready to play again");
        d.set_looping(true);
        d.play(&sim, "phones", 0).unwrap();
        sim.sleep(Duration::from_millis(5000));
        assert!(d.playing());
        let steepest = heard.lock().unwrap().windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(steepest < 0.2, "{steepest}");
    }
}

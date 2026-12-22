//! A complete app on simulated hardware. Time moves only in [`Rig::run`]; jobs run on real threads.
#![allow(dead_code)]

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering::*},
    },
    time::{Duration, Instant, SystemTime},
};
use vc_audio::{Backend, Direction, VIRTUAL_MIC_UID, VIRTUAL_SINK_UID, sim::*};
use vc_core::{
    Command, Config, Core, Fact, Manual, Permission, Problem, State,
    chain::Cleanup,
    store::Scratch,
    testing::{Knobs, ToneStudio},
};
use vc_voice::{Studio, VoiceId};

pub const MIC: &str = "Built-in Microphone";
pub const SPEAKERS: &str = "MacBook Speakers";
pub const PHONES: &str = "Headphones";
/// A tone in the microphone that no voice contains. Where it is heard, the real voice is. Two others
/// go with it: alone it would be taken for feedback.
pub const MARKER: f64 = 3137.0;
pub const MARKER_LEVEL: f64 = 0.08;

type Tape = Arc<Mutex<Vec<f32>>>;

/// What the simulated person says, from a point in time on.
type Said = Arc<Mutex<(f64, Vec<f32>)>>;

pub struct Rig {
    pub sim: SimBackend,
    pub core: Core,
    pub manual: Manual,
    pub dir: Arc<Scratch>,
    pub knobs: Arc<Knobs>,
    pub wakes: Arc<AtomicUsize>,
    /// Whether the marker is in the microphone.
    pub marker: Arc<AtomicBool>,
    /// Whether the microphone delivers exact zeros.
    pub dead: Arc<AtomicBool>,
    said: Said,
    others: Tape,
    phones: Tape,
    speakers: Tape,
}

pub fn output(name: &str) -> SimDevice {
    SimDevice::new(name, Direction::Output, 48_000.0)
}

pub fn sink() -> SimDevice {
    let mut d = output(VIRTUAL_SINK_UID);
    d.info.hidden = true;
    d
}

pub fn voice(i: usize) -> VoiceId {
    VoiceId(format!("mock{i}").into())
}

impl Rig {
    /// Everything is there: microphone, virtual microphone, headphones as the default output.
    pub fn new() -> Self {
        let r = Self::bare(Arc::new(Scratch::new("rig")), ToneStudio::default());
        r.sim.plug(sink());
        r.sim.plug(output(PHONES));
        r.sim.plug(output(SPEAKERS));
        r
    }

    /// Only a microphone.
    pub fn bare(dir: Arc<Scratch>, studio: ToneStudio) -> Self {
        let knobs = studio.knobs.clone();
        Self::build(dir, Arc::new(studio), knobs)
    }

    pub fn build(dir: Arc<Scratch>, studio: Arc<dyn Studio>, knobs: Arc<Knobs>) -> Self {
        Self::on(dir, studio, knobs, |sim| Arc::new(sim))
    }

    /// `backend` may put something between the app and the simulated hardware.
    pub fn on(dir: Arc<Scratch>, studio: Arc<dyn Studio>, knobs: Arc<Knobs>, backend: impl FnOnce(SimBackend) -> Arc<dyn Backend>) -> Self {
        let sim = SimBackend::new(5);
        sim.set_cost(Box::new(|_| 0.001));
        sim.plug(SimDevice::new(MIC, Direction::Input, 48_000.0));
        let (marker, dead) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let said: Said = Default::default();
        let tapes = [VIRTUAL_SINK_UID, PHONES, SPEAKERS].map(|uid| {
            let tape = Tape::default();
            let t = tape.clone();
            sim.listen(uid, Box::new(move |p| t.lock().unwrap().extend_from_slice(p.samples)));
            tape
        });
        let wakes = Arc::new(AtomicUsize::new(0));
        let w = wakes.clone();
        let (core, manual) = Core::manual(Config {
            backend: backend(sim.clone()), studio,
            clock: Arc::new(|| SystemTime::UNIX_EPOCH + Duration::from_secs(1_798_000_000)),
            data: dir.path().to_path_buf(),
            wake: Arc::new(move || _ = w.fetch_add(1, Relaxed)),
        });
        let [others, phones, speakers] = tapes;
        let r = Self { sim, core, manual, dir, knobs, wakes, marker, dead, said, others, phones, speakers };
        r.connect(MIC);
        // Tests measure steady tones, which noise removal takes for noise. Those about it turn it on.
        r.send(Command::SetCleanup(Cleanup::Off));
        r
    }

    /// Lets a microphone hear the room.
    pub fn connect(&self, uid: &str) {
        let (said, marker, dead) = (self.said.clone(), self.marker.clone(), self.dead.clone());
        self.sim.set_signal(uid, Arc::new(move |t| {
            if dead.load(Relaxed) {
                return 0.0;
            }
            let s = said.lock().unwrap();
            let at = ((t - s.0) * 48_000.0).max(0.0) as usize;
            let word = s.1.get(at).copied().unwrap_or(0.0);
            // A quiet room: noise at about -75 dBFS.
            let noise = ((t * 91_457.3).sin() * 43_758.547).fract() as f32 * 3e-4;
            let tone = |hz: f64| (MARKER_LEVEL * (std::f64::consts::TAU * hz * t).sin()) as f32;
            let mark = if marker.load(Relaxed) { tone(MARKER - 1000.0) + tone(MARKER) + tone(MARKER + 1000.0) } else { 0.0 };
            word + noise + mark
        }));
    }

    /// The person starts to speak in 0.1 s.
    pub fn say(&self, x: Vec<f32>) {
        *self.said.lock().unwrap() = (self.sim.now() + 0.1, x);
    }

    pub fn send(&self, c: Command) {
        self.core.send(c);
    }
    pub fn state(&self) -> Arc<State> {
        self.core.state()
    }

    pub fn run(&mut self, seconds: f64) {
        for _ in 0..(seconds / 0.02).round() as usize {
            self.manual.step();
            self.sim.sleep(Duration::from_millis(20));
        }
    }

    /// Runs until something is so. Fails after 60 simulated seconds in which no job was running, or
    /// after 60 real ones.
    pub fn until(&mut self, what: &str, so: impl Fn(&State) -> bool) -> Arc<State> {
        let (started, mut idle) = (Instant::now(), 0);
        while idle < 3000 && started.elapsed() < Duration::from_secs(60) {
            self.run(0.02);
            let s = self.state();
            if so(&s) {
                return s;
            }
            if self.manual.jobs() > 0 {
                std::thread::sleep(Duration::from_millis(1));
            } else {
                idle += 1;
            }
        }
        let s = self.state();
        panic!("never happened: {what}\n{:?}\n{:?}\n{:?}", s.live, s.notices, s.setup);
    }

    /// Lets every job finish.
    pub fn settle(&mut self) {
        self.run(0.02);
        for _ in 0..20_000 {
            if self.manual.jobs() == 0 {
                self.run(0.04);
                if self.manual.jobs() == 0 {
                    return;
                }
            }
            std::thread::sleep(Duration::from_micros(500));
            self.manual.step();
        }
        panic!("jobs never end");
    }

    /// Voice `i` is live and heard by others.
    pub fn go_live(&mut self, i: usize) {
        self.send(Command::Choose(voice(i)));
        self.send(Command::Power(true));
        self.until("live", |s| s.live.on && s.live.silent.is_none() && s.live.voice == Some(voice(i)) && s.live.loading.is_none());
        self.run(0.3);
    }

    pub fn notice(&self, which: impl Fn(&Problem) -> bool) -> Option<Problem> {
        self.state().notices.iter().map(|n| n.problem.clone()).find(which)
    }

    /// Presses the button of a notice.
    pub fn fix(&mut self, which: impl Fn(&Problem) -> bool) {
        let id = self.state().notices.iter().find(|n| which(&n.problem)).expect("this notice is shown").id;
        self.send(Command::Fix(id));
        self.run(0.04);
    }

    pub fn allow_microphone(&self, p: Permission) {
        self.send(Command::Tell(Fact::Microphone(p)));
    }

    /// What came out since the last call.
    pub fn others(&self) -> Vec<f32> {
        std::mem::take(&mut self.others.lock().unwrap())
    }
    pub fn phones(&self) -> Vec<f32> {
        std::mem::take(&mut self.phones.lock().unwrap())
    }
    pub fn speakers(&self) -> Vec<f32> {
        std::mem::take(&mut self.speakers.lock().unwrap())
    }
    pub fn forget(&self) {
        _ = (self.others(), self.phones(), self.speakers());
    }

    pub fn data(&self, path: &str) -> PathBuf {
        self.dir.path().join(path)
    }
}

/// Amplitude of a frequency in a stretch of audio.
pub fn amplitude(x: &[f32], hz: f64) -> f64 {
    let (mut re, mut im, mut sum) = (0.0, 0.0, 0.0);
    for (i, v) in x.iter().enumerate() {
        let w = 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / x.len() as f64).cos();
        let (s, c) = (std::f64::consts::TAU * hz * i as f64 / 48_000.0).sin_cos();
        (re, im, sum) = (re + w * c * *v as f64, im + w * s * *v as f64, sum + w);
    }
    2.0 * (re * re + im * im).sqrt() / sum
}

/// Which voice of the [`ToneStudio`] is heard, if any.
pub fn who(x: &[f32]) -> Option<usize> {
    let a = |i: usize| amplitude(x, ToneStudio::tone(i));
    let best = (0..12).max_by(|i, j| a(*i).total_cmp(&a(*j)))?;
    (a(best) > 1e-3).then_some(best)
}

/// 20 ms.
pub const WINDOW: usize = 960;

/// Largest amplitude of the marker in any window. Beginnings and ends of other sounds spread over all
/// frequencies, so only what stands out from both sides counts.
pub fn leak(x: &[f32]) -> f64 {
    let sides = |c: &[f32]| amplitude(c, MARKER - 250.0).max(amplitude(c, MARKER + 250.0));
    x.as_chunks::<WINDOW>().0.iter().map(|c| amplitude(c, MARKER) - 1.5 * sides(c)).fold(0.0, f64::max)
}

/// Somebody humming: steady, so that levels can be compared. Too steady for "hear myself", which takes
/// it for feedback.
pub fn hum(seconds: usize) -> Vec<f32> {
    (0..48_000 * seconds).map(|i| 0.3 * (std::f64::consts::TAU * 200.0 * i as f64 / 48_000.0).sin() as f32).collect()
}

/// Longest stretch of silence, seconds.
pub fn longest_silence(x: &[f32]) -> f64 {
    x.split(|v| v.abs() > 1e-4).map(<[f32]>::len).max().unwrap_or(0) as f64 / 48_000.0
}

pub fn steepest(x: &[f32]) -> f32 {
    x.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max)
}

/// The microphone end of the virtual microphone.
pub const OWN_MIC: &str = VIRTUAL_MIC_UID;

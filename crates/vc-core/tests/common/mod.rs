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
use vc_audio::{sim::*, *};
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

pub type Tape = Arc<Mutex<Vec<f32>>>;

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
    /// Samples taken from any microphone so far.
    pub listened: Arc<AtomicUsize>,
    /// The simulated clock waits for jobs. Off in a test that runs the jobs itself.
    pub patient: bool,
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
        Self::with(dir, studio, knobs, backend, Core::manual)
    }

    /// `start` decides who runs the jobs.
    pub fn with(
        dir: Arc<Scratch>, studio: Arc<dyn Studio>, knobs: Arc<Knobs>, backend: impl FnOnce(SimBackend) -> Arc<dyn Backend>,
        start: impl FnOnce(Config) -> (Core, Manual),
    ) -> Self {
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
        let (core, manual) = start(Config {
            backend: backend(sim.clone()), studio,
            clock: Arc::new(|| SystemTime::UNIX_EPOCH + Duration::from_secs(4_000_000_000)),
            data: dir.path().to_path_buf(),
            wake: Arc::new(move || _ = w.fetch_add(1, Relaxed)),
        });
        let [others, phones, speakers] = tapes;
        let r = Self { sim, core, manual, dir, knobs, wakes, marker, dead, listened: Arc::default(), patient: true, said, others, phones, speakers };
        r.connect(MIC);
        // Tests measure steady tones, which noise removal takes for noise. Those about it turn it on.
        r.send(Command::SetCleanup(Cleanup::Off));
        r
    }

    /// Hardware that can fail, from the start if `missing`.
    pub fn fragile(missing: bool) -> (Self, Faults) {
        Self::fragile_with(Arc::new(Scratch::new("fragile")), missing, Core::manual)
    }

    pub fn fragile_with(dir: Arc<Scratch>, missing: bool, start: impl FnOnce(Config) -> (Core, Manual)) -> (Self, Faults) {
        let faults = Faults::default();
        faults.missing.store(missing, Relaxed);
        let (studio, f) = (ToneStudio::default(), faults.clone());
        let knobs = studio.knobs.clone();
        let r = Self::with(dir, Arc::new(studio), knobs, |sim| Arc::new(Fragile { sim, faults: f }), start);
        r.sim.plug(sink());
        r.sim.plug(output(PHONES));
        (r, faults)
    }

    /// Everything that another output plays from now on.
    pub fn tape(&self, uid: &str) -> Tape {
        let tape = Tape::default();
        let t = tape.clone();
        self.sim.listen(uid, Box::new(move |p| t.lock().unwrap().extend_from_slice(p.samples)));
        tape
    }

    /// Lets a microphone hear the room.
    pub fn connect(&self, uid: &str) {
        let (said, marker, dead, listened) = (self.said.clone(), self.marker.clone(), self.dead.clone(), self.listened.clone());
        self.sim.set_signal(uid, Arc::new(move |t| {
            listened.fetch_add(1, Relaxed);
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

    /// Lets time pass. Jobs run on real threads, so the simulated clock waits for them: otherwise the
    /// speed of the computer would decide what a test sees. It does not wait for jobs that a test
    /// holds back or slows down on purpose, nor longer than half a second for long ones.
    pub fn run(&mut self, seconds: f64) {
        let started = Instant::now();
        for _ in 0..(seconds / 0.02).round() as usize {
            self.manual.step();
            let on_purpose = !self.patient || self.knobs.held() || self.knobs.slow.load(Relaxed);
            while !on_purpose && self.manual.jobs() > 0 && started.elapsed() < Duration::from_millis(500) {
                std::thread::sleep(Duration::from_micros(200));
                self.manual.step();
            }
            self.sim.sleep(Duration::from_millis(20));
            // A bug of ours: on a real system the app would go on with a new thread, so say it here.
            assert_eq!(self.sim.crashed_workers(), 0, "the audio thread panicked");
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
        let takes: Vec<_> = s.takes.iter().map(|t| (t.seconds, t.versions.iter().map(|v| &v.progress).collect::<Vec<_>>())).collect();
        let (jobs, real) = (self.manual.jobs(), started.elapsed().as_secs_f32());
        panic!("never happened: {what}\nafter {real:.1} s and {idle} rounds without a job, {jobs} jobs open\nreading {:?}, takes {takes:?}\n{:?}\n{:?}\n{:?}", s.reading, s.live, s.notices, s.setup);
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

/// Hardware whose audio worker can die, and that can be missing altogether.
#[derive(Clone, Default)]
pub struct Faults {
    pub dead: Arc<AtomicBool>,
    pub missing: Arc<AtomicBool>,
}

struct Fragile {
    sim: SimBackend,
    faults: Faults,
}

struct FragileWorker(Box<dyn Worker>, Arc<AtomicBool>);

impl Worker for FragileWorker {
    fn waker(&self) -> Waker {
        self.0.waker()
    }
    fn failed(&self) -> bool {
        self.1.load(Relaxed) || self.0.failed()
    }
}

impl Backend for Fragile {
    fn now(&self) -> f64 {
        self.sim.now()
    }
    fn sleep(&self, d: Duration) {
        self.sim.sleep(d)
    }
    fn devices(&self) -> Result<Vec<DeviceInfo>> {
        self.sim.devices()
    }
    fn device(&self, uid: &str) -> Result<DeviceInfo> {
        self.sim.device(uid)
    }
    fn default_device(&self, d: Direction) -> Result<Option<String>> {
        self.sim.default_device(d)
    }
    fn cables(&self) -> Result<Vec<Cable>> {
        self.sim.cables()
    }
    fn open_input(&self, cfg: &StreamConfig, make: MakeInput<'_>) -> Result<Box<dyn Stream>> {
        self.sim.open_input(cfg, make)
    }
    fn open_output(&self, cfg: &StreamConfig, make: MakeOutput<'_>) -> Result<Box<dyn Stream>> {
        self.sim.open_output(cfg, make)
    }
    fn spawn_worker(&self, name: &str, period: f64, work: Box<dyn Work>) -> Result<Box<dyn Worker>> {
        if self.faults.missing.load(Relaxed) {
            return Err(AudioError::Os("audio service", -1));
        }
        self.faults.dead.store(false, Relaxed);
        Ok(Box::new(FragileWorker(self.sim.spawn_worker(name, period, work)?, self.faults.dead.clone())))
    }
    fn events(&self) -> Result<std::sync::mpsc::Receiver<DeviceEvent>> {
        if self.faults.missing.load(Relaxed) {
            return Err(AudioError::Os("audio service", -1));
        }
        self.sim.events()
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
/// frequencies, so only what stands out from its surroundings counts, and only if all three tones do:
/// noise or speech may hit one.
pub fn leak(x: &[f32]) -> f64 {
    let around = |c: &[f32], hz: f64| [-350.0, -250.0, -150.0, 150.0, 250.0, 350.0].iter().map(|d| amplitude(c, hz + d)).fold(0.0, f64::max);
    let stands_out = |c: &[f32], hz: f64| amplitude(c, hz) - 1.5 * around(c, hz);
    let weakest = |c: &[f32]| [MARKER, MARKER - 1000.0, MARKER + 1000.0].iter().try_fold(f64::MAX, |least, hz| Some(stands_out(c, *hz).min(least)).filter(|l| *l > 0.0));
    x.as_chunks::<WINDOW>().0.iter().filter(|c| c.iter().any(|v| *v != 0.0)).filter_map(|c| weakest(c)).fold(0.0, f64::max)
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

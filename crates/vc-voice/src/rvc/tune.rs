//! The start-up test: which networks and sizes this computer keeps up with.
//!
//! It runs the real engine on real speech. First as fast as it can, to compare the sound with a stored one; then at
//! the pace of a microphone, because processors slow down between blocks. The answer is kept in the cache folder for
//! this computer, this library and these models. Whatever a device does wrong (fail, hang, give wrong sound, be slow)
//! only means that it is not chosen; if it takes the program down, it is not tried again.

use super::{Networks, Noise, Options, Plan, Rvc, Spec, Threshold, npy, not_what_it_should_be, read};
use crate::{LiveEngine, Params, Quality, Result, Voice, VoiceData, VoiceError, runtime::{has_matrix_unit, nearness}};
use serde::{Deserialize, Serialize};
use std::{
    cell::{Cell, RefCell},
    ops::ControlFlow,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc,
    },
    time::{Duration, Instant},
};

#[cfg(test)]
#[path = "tune_tests.rs"]
mod tests;

/// The size that decides which networks to use.
const TYPICAL: &str = "8_6";
/// Speech of each test at the pace of a microphone.
const SECONDS: f32 = 3.0;
/// Time that is kept free between the end of the computation and the moment its result is due.
const MARGIN: f32 = 5.0;
/// How much longer a block takes beside other programs that work, because the processor runs slower then (`docs/proof.md`).
const BESIDE: f32 = 1.4;
/// Networks that need more threads must be this much faster: the threads cost more altogether, and are late as soon as
/// other programs want the same cores.
const WORTH: f32 = 0.7;
/// Share of a block that the computation may take.
const ENOUGH: f32 = 0.9;
/// A computer that seemed slow or was busy during the test is tested again at later starts, up to this many times.
const TRIES: u32 = 6;

/// Milliseconds per block at the pace of a microphone, and how near the sound came to the stored one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Measured {
    pub networks: Networks,
    pub size: String,
    pub threads: usize,
    /// Length of a block.
    pub block: f32,
    /// One block in five takes less, half of them take less, and 19 of 20.
    pub p20: f32,
    pub p50: f32,
    pub p95: f32,
}

impl Measured {
    /// Other programs hardly got in the way. A processor with a matrix unit keeps up by itself: if it does not, a game in
    /// full screen has taken the fast cores (macOS calls that game mode), and every block takes four to six times as long.
    fn steady(&self) -> bool {
        self.p95 <= BESIDE * self.p20 && (self.networks != Networks::Matrix || self.fits())
    }
    /// What 19 of 20 blocks need. Other programs make blocks slower for a while, and the test asks what the computer
    /// can do: if they were busy, the undisturbed blocks count. While somebody speaks, `live_larger` answers to load.
    fn needs(&self) -> f32 {
        self.p95.min(BESIDE * self.p20)
    }
    /// Share of the block that is needed.
    fn load(&self) -> f32 {
        self.needs() / self.block
    }
    fn fits(&self) -> bool {
        self.load() <= ENOUGH
    }
    fn plan(&self) -> Plan {
        // The test runs while nobody else does much, and people speak beside a game, a browser and a call. Without room to
        // spare, one block is computed while the next one is heard.
        let most = 2 * (self.block / 10.0) as usize;
        let wait = if self.fits() { (((BESIDE * self.p20 + MARGIN) / 10.0).ceil() as usize).min(most) } else { most };
        Plan { networks: self.networks, size: self.size.clone(), threads: self.threads, wait: wait.max(2) }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tuning {
    /// For [`Quality`] in its order.
    pub plans: [Plan; 3],
    pub loads: [f32; 3],
    /// Other programs hardly got in the way.
    pub steady: bool,
    /// For when the graphics processor fails later.
    pub processor: Option<Plan>,
    pub measured: Vec<Measured>,
    /// What was not chosen because it did not work, in plain words.
    pub refused: Vec<String>,
}

impl Tuning {
    /// `None` where nothing was good enough while the computer was busy with other things: that is no answer.
    pub fn plan(&self, q: Quality) -> Option<&Plan> {
        (self.steady || self.loads[q as usize] <= ENOUGH).then_some(&self.plans[q as usize])
    }
    /// Before 23 December four threads were chosen for a small advantage on a computer `with_matrix_unit`.
    fn is_wasteful(&self, with_matrix_unit: bool) -> bool {
        let many = |p: &Plan| p.networks == Networks::Plain && p.threads > 1;
        with_matrix_unit && self.plans.iter().any(many) && !self.refused.iter().any(|r| r.starts_with("Matrix"))
    }
    /// An answer from an earlier version, with the time that today's rule gives for what was measured then.
    fn of_today(mut self) -> Self {
        for p in self.plans.iter_mut().chain(&mut self.processor) {
            if let Some(m) = self.measured.iter().find(|m| (m.networks, &m.size) == (p.networks, &p.size)) {
                p.wait = m.plan().wait;
            }
        }
        self
    }
    /// Nothing better can be found by another test. Work that another program does all the time looks like a slow
    /// computer: every block is late by the same amount.
    fn is_final(&self, spec: &Spec) -> bool {
        let own = |q: Quality| self.plans[q as usize].networks == Networks::Approved || self.plans[q as usize].size == spec.sizes_for(q)[0];
        self.steady && [Quality::Fastest, Quality::Balanced, Quality::Best].into_iter().all(own) && self.loads[Quality::Best as usize] < 0.6
    }
    /// The answer to somebody who asked for another test. One that was disturbed is worth less than a lighter one from before.
    fn instead_of(self, old: Option<Self>) -> Result<Self> {
        let steady = self.steady;
        let best = self.clone().or_lighter(old);
        if steady || best == self { Ok(self) } else { Err(VoiceError::Internal("other programs disturbed the test".into())) }
    }
    /// Other programs only make it slower, so the lighter answer is the truer one.
    fn or_lighter(self, old: Option<Self>) -> Self {
        let sum = |t: &Self| t.loads.iter().sum::<f32>();
        old.filter(|old| sum(old) <= sum(&self)).unwrap_or(self)
    }
}

/// What is kept between starts.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Stored {
    /// Computer, library and models it belongs to.
    key: String,
    tuning: Option<Tuning>,
    tries: u32,
    /// Set while a device is tried. If it is there at a start, the program did not survive, or the user quit it.
    trying: Option<Networks>,
    /// How often that happened.
    falls: u32,
    banned: Vec<Networks>,
}

impl Stored {
    /// What the last start left behind. Compiling takes minutes, and somebody who quits meanwhile must not lose the
    /// graphics processor for good. So only the second time counts as a crash.
    fn look_back(&mut self) {
        if let Some(n) = self.trying.take() {
            self.falls += 1;
            if self.falls >= 2 {
                self.banned.push(n);
            }
        }
    }
}

/// What the test needs from an engine. Tests put a broken computer here.
pub(super) trait Bench {
    /// Networks for the processor.
    fn processor(&self) -> Vec<Networks>;
    /// The load of the processor above which the graphics processor is worth a try. `None`: never.
    fn graphics(&self) -> Option<f32>;
    fn approved(&self) -> bool;
    /// Distance between the sound and the stored one in dB, and milliseconds per block.
    fn check(&mut self, p: &Plan) -> Result<(f32, f32)>;
    /// Milliseconds of every block at the pace of a microphone.
    fn pace(&mut self, p: &Plan) -> Result<Vec<f32>>;
}

/// How near the sound of these networks comes to the stored one at least, in dB: well below what working ones
/// reach (see `docs/engines/README.md`), and far above the -3 dB of an unrelated sound.
pub(super) fn limit(n: Networks) -> f32 {
    match n {
        Networks::Matrix | Networks::Plain => 25.0,
        Networks::Eight | Networks::Graphics => 15.0,
        // Another way to compute the same voice, so its waves differ.
        Networks::Approved => f32::NEG_INFINITY,
    }
}

/// Threads per network on a processor without a matrix unit: one for each real core, up to four.
pub(super) fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).clamp(1, 4))
}

struct Test<'a> {
    bench: &'a mut dyn Bench,
    spec: &'a Spec,
    measured: Vec<Measured>,
    refused: Vec<String>,
}

impl Test<'_> {
    fn plan(&self, n: Networks, size: &str) -> Plan {
        Plan { networks: n, size: size.into(), threads: if matches!(n, Networks::Plain | Networks::Eight) { threads() } else { 1 }, wait: 0 }
    }

    /// Milliseconds per block if the sound is right.
    fn check(&mut self, p: &Plan) -> Option<f32> {
        let why = match self.bench.check(p) {
            Ok((near, ms)) if near >= limit(p.networks) => return Some(ms),
            Ok((near, _)) => format!("its sound is wrong ({near:.0} dB from the stored one)"),
            Err(e) => e.to_string(),
        };
        self.refused.push(format!("{:?} {}: {why}", p.networks, p.size));
        None
    }

    fn pace(&mut self, p: &Plan) -> Option<Measured> {
        if let Some(m) = self.measured.iter().find(|m| (m.networks, &m.size) == (p.networks, &p.size)) {
            return Some(m.clone());
        }
        match self.bench.pace(p) {
            Ok(mut ms) if ms.len() >= 4 => {
                ms.sort_by(f32::total_cmp);
                let at = |part: f32| ms[((ms.len() - 1) as f32 * part).round() as usize];
                let m = Measured { networks: p.networks, size: p.size.clone(), threads: p.threads, block: 10.0 * self.spec.sizes[&p.size].block as f32, p20: at(0.2), p50: at(0.5), p95: at(0.95) };
                self.measured.push(m.clone());
                Some(m)
            }
            Ok(_) => {
                self.refused.push(format!("{:?} {}: too few blocks were finished", p.networks, p.size));
                None
            }
            Err(e) => {
                self.refused.push(format!("{:?} {}: {e}", p.networks, p.size));
                None
            }
        }
    }
}

/// The whole test. `trying` is told before a device is used that might take the program down.
pub(super) fn find(bench: &mut dyn Bench, spec: &Spec, trying: &mut dyn FnMut(Option<Networks>), progress: &mut dyn FnMut(f32) -> ControlFlow<()>) -> Result<Tuning> {
    let go_on = |share: f32, progress: &mut dyn FnMut(f32) -> ControlFlow<()>| if progress(share).is_break() { Err(VoiceError::Cancelled) } else { Ok(()) };
    let mut t = Test { bench, spec, measured: Vec::new(), refused: Vec::new() };

    // The processor: the fastest of the networks that sound right, see [`WORTH`].
    let mut best: Option<(f32, Plan)> = None;
    for (i, n) in t.bench.processor().into_iter().enumerate() {
        go_on(0.05 + 0.1 * i as f32, progress)?;
        let p = t.plan(n, TYPICAL);
        if let Some(ms) = t.check(&p)
            && best.as_ref().is_none_or(|b| ms < if p.threads > b.1.threads { WORTH * b.0 } else { b.0 })
        {
            best = Some((ms, p));
        }
    }
    go_on(0.3, progress)?;
    let processor = best.and_then(|(_, p)| t.pace(&p));

    // The graphics processor, if the processor would have too much to do.
    let mut chosen = processor.clone();
    if let Some(busy) = t.bench.graphics()
        && processor.as_ref().is_none_or(|p| p.load() > busy)
    {
        go_on(0.4, progress)?;
        let p = t.plan(Networks::Graphics, TYPICAL);
        trying(Some(Networks::Graphics));
        if t.check(&p).is_some()
            && let Some(m) = t.pace(&p)
            && processor.as_ref().is_none_or(|p| m.load() < 0.8 * p.load())
        {
            chosen = Some(m);
        }
        trying(None);
    }
    let Some(chosen) = chosen else {
        return Err(VoiceError::Model(format!("no voice engine works on this computer: {}", t.refused.join("; "))));
    };

    // Every quality gets its best size that keeps up, or the lightest one.
    let mut found: Vec<Measured> = Vec::new();
    for (i, q) in [Quality::Fastest, Quality::Balanced, Quality::Best].into_iter().enumerate() {
        go_on(0.5 + 0.15 * i as f32, progress)?;
        let approved = (q == Quality::Best && t.bench.approved()).then_some((Networks::Approved, TYPICAL));
        let mut lightest = chosen.clone();
        for (n, size) in approved.into_iter().chain(spec.sizes_for(q).iter().map(|s| (chosen.networks, s.as_str()))) {
            let Some(m) = t.pace(&t.plan(n, size)) else { continue };
            if m.fits() {
                lightest = m;
                break;
            }
            // Nothing fits so far.
            if n != Networks::Approved && m.load() < lightest.load() {
                lightest = m;
            }
        }
        found.push(lightest);
    }
    // A step that was stopped looks like networks that do not work.
    go_on(0.95, progress)?;
    let [a, b, c] = &found[..] else { unreachable!("three qualities") };
    let (processor, steady) = (processor.map(|p| p.plan()), t.measured.iter().all(Measured::steady));
    Ok(Tuning { steady, plans: [a.plan(), b.plan(), c.plan()], loads: [a.load(), b.load(), c.load()], processor, measured: t.measured, refused: t.refused })
}

/// How often a test looks whether somebody wants to speak.
const LOOK: Duration = Duration::from_millis(20);

/// Tells the threads of the test that nobody wants their answer any more.
type Stop = Arc<AtomicBool>;

/// Runs `f` on a thread of its own. After a panic, or when it takes too long, there is an error instead of an answer;
/// a thread that hangs in a driver is left behind. As soon as `go_on` says no, `f` is told to stop.
fn guarded<T: Send + 'static>(limit: Duration, go_on: &dyn Fn() -> bool, f: impl FnOnce(&Stop) -> Result<T> + Send + 'static) -> Result<T> {
    let (tell, hear) = mpsc::sync_channel(1);
    let (stop, started) = (Stop::default(), Instant::now());
    let inside = stop.clone();
    std::thread::Builder::new().name("voice-test".into()).spawn(move || drop(tell.send(f(&inside)))).map_err(|e| VoiceError::Internal(e.to_string()))?;
    loop {
        match hear.recv_timeout(LOOK) {
            Ok(answer) => return answer,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(VoiceError::Internal("it crashed".into())),
            Err(_) if started.elapsed() > limit => return Err(VoiceError::Internal(format!("no answer within {} s", limit.as_secs()))),
            Err(_) if !go_on() => {
                stop.store(true, Relaxed);
                return Err(VoiceError::Cancelled);
            }
            Err(_) => {}
        }
    }
}

/// This computer.
struct Real<'a> {
    /// Somebody may want to speak in the middle of a test, and then it must not take a second more.
    go_on: &'a dyn Fn() -> bool,
    rvc: Arc<Rvc>,
    speech: Arc<[f32]>,
    file: Vec<u8>,
    no_graphics: bool,
}

/// The voice and the pitch of the stored sound.
const ROW: usize = 80;
const SEMITONES: f32 = 7.0;

/// The engine as it must run for the stored sound.
fn engine(rvc: &Rvc, p: &Plan, patient: bool) -> Result<super::RvcLive> {
    let mut e = rvc.live_with(p, Options { gate: Threshold::Fixed(-60.0), guard: false, noise: Noise::new(1), patient, hurry: false, glide: None })?;
    let vector = rvc.speaker(ROW).ok_or_else(|| VoiceError::Model("the table of speakers is too short".into()))?;
    e.set_voice(&Arc::new(Voice { info: crate::mock::MockStudio::voice("test", 1.0, 100.0).info.clone(), data: VoiceData { engine: super::ENGINE.into(), vectors: vec![vector.clone()] } }))?;
    e.set_params(Params { semitones: SEMITONES, expression: 0.0 });
    Ok(e)
}

/// Speech of the test through an engine that waits for its results: the sound, and milliseconds per block.
pub fn convert_check(rvc: &Rvc, p: &Plan, speech: &[f32]) -> Result<(Vec<f32>, f32)> {
    check(rvc, p, speech, &Stop::default())
}

fn check(rvc: &Rvc, p: &Plan, speech: &[f32], stop: &Stop) -> Result<(Vec<f32>, f32)> {
    let mut e = engine(rvc, &Plan { wait: 0, ..p.clone() }, true)?;
    let (n, block, started) = (e.block(), e.format().block, Instant::now());
    let mut y = vec![0.0; speech.len()];
    let mut ms = Vec::new();
    for (i, (x, y)) in speech.chunks_exact(n).zip(y.chunks_exact_mut(n)).enumerate() {
        if started.elapsed() > Duration::from_secs(60) {
            return Err(VoiceError::Internal("much too slow".into()));
        }
        if stop.load(Relaxed) {
            return Err(VoiceError::Cancelled);
        }
        e.process(x, y);
        if (i + 1) % block == 0 {
            ms.push(1000.0 * e.times().whole);
        }
    }
    ms.sort_by(f32::total_cmp);
    Ok((y, ms[ms.len() / 2]))
}

impl Bench for Real<'_> {
    fn processor(&self) -> Vec<Networks> {
        if has_matrix_unit() { vec![Networks::Matrix, Networks::Plain] } else { vec![Networks::Eight, Networks::Plain] }
    }
    fn graphics(&self) -> Option<f32> {
        // With a matrix unit the processor is as fast, and nothing has to be compiled. But when other programs keep it
        // busy, the graphics processor is the steadier one.
        (!self.no_graphics).then_some(if has_matrix_unit() { ENOUGH } else { 0.5 })
    }
    fn approved(&self) -> bool {
        self.rvc.has_approved()
    }
    fn check(&mut self, p: &Plan) -> Result<(f32, f32)> {
        let right = npy::unpack(&self.file).and_then(|a| a.get(&p.size)?.sound()).ok_or_else(|| not_what_it_should_be(&self.rvc.spec().check))?;
        let (rvc, speech, plan) = (self.rvc.clone(), self.speech.clone(), p.clone());
        let limit = Duration::from_secs(if rvc.is_compiled(p) { 120 } else { 900 });
        let (y, ms) = guarded(limit, self.go_on, move |stop| check(&rvc, &plan, &speech, stop))?;
        Ok((nearness(&right, &y), ms))
    }
    fn pace(&mut self, p: &Plan) -> Result<Vec<f32>> {
        let (rvc, speech) = (self.rvc.clone(), self.speech.clone());
        let limit = Duration::from_secs(if rvc.is_compiled(p) { 120 } else { 900 });
        // Two blocks of time, so that a slow block does not disturb the count.
        let plan = Plan { wait: 2 * rvc.spec().size(&p.size)?.block, ..p.clone() };
        guarded(limit, self.go_on, move |stop| {
            let mut e = engine(&rvc, &plan, false)?;
            e.warm_up()?;
            let (n, block, start) = (e.block(), e.format().block, Instant::now());
            let (mut y, mut ms) = (vec![0.0; n], Vec::new());
            for i in 0..(100.0 * SECONDS) as usize {
                if stop.load(Relaxed) {
                    return Err(VoiceError::Cancelled);
                }
                std::thread::sleep((start + Duration::from_millis(10 * i as u64)).saturating_duration_since(Instant::now()));
                e.process(&speech[i * n % (speech.len() / n * n)..][..n], &mut y);
                // The first results are those of the warm-up. Waiting for an earlier block does not count.
                if i >= 4 * block && (i + 1) % block == 0 {
                    ms.push(1000.0 * e.times().work());
                }
            }
            Ok(ms)
        })
    }
}

impl Rvc {
    fn stored(&self) -> (std::path::PathBuf, Stored) {
        let path = self.runtime().cache().join("tuning.json");
        let key = format!("{}; models {}", self.runtime().computer(), self.spec().version());
        let old = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice::<Stored>(&b).ok()).filter(|s| s.key == key);
        let mut stored = old.unwrap_or(Stored { key, ..Stored::default() });
        let tries = stored.tries;
        let again = |t: &Tuning| t.is_wasteful(has_matrix_unit()) && tries < TRIES;
        stored.tuning = stored.tuning.take().filter(|t| !again(t)).map(Tuning::of_today);
        (path, stored)
    }

    /// The answer of an earlier test on this computer.
    pub fn tuning(&self) -> Option<Tuning> {
        self.stored().1.tuning
    }

    /// Tests this computer unless that has been done, or the last time was disturbed by other programs.
    pub fn tune(self: &Arc<Self>, progress: &mut dyn FnMut(f32) -> ControlFlow<()>) -> Result<Tuning> {
        self.test(false, progress)
    }

    /// Tests this computer in any case, because somebody asks for it. The old answer stays if that is stopped, fails, or was
    /// disturbed by other programs and found nothing better.
    pub fn tune_again(self: &Arc<Self>, progress: &mut dyn FnMut(f32) -> ControlFlow<()>) -> Result<Tuning> {
        self.test(true, progress)
    }

    fn test(self: &Arc<Self>, asked: bool, progress: &mut dyn FnMut(f32) -> ControlFlow<()>) -> Result<Tuning> {
        let (path, mut stored) = self.stored();
        stored.look_back();
        if let Some(t) = stored.tuning.clone().filter(|t| !asked && (t.is_final(self.spec()) || stored.tries >= TRIES)) {
            return Ok(t);
        }
        // Without the file the test only runs again next time.
        let save = |s: &Stored| {
            let _ = std::fs::create_dir_all(self.runtime().cache()).and_then(|()| std::fs::write(&path, serde_json::to_vec_pretty(s)?));
        };
        let file = read(self.runtime(), super::FOLDER, &self.spec().check)?;
        let speech = npy::unpack(&file).and_then(|a| a.get("input")?.sound()).ok_or_else(|| not_what_it_should_be(&self.spec().check))?;
        // Between two steps the test tells how far it is; during a step it only asks.
        let (progress, far) = (RefCell::new(progress), Cell::new(0.0));
        let mut report = |share| {
            far.set(share);
            (progress.borrow_mut())(share)
        };
        let go_on = || (progress.borrow_mut())(far.get()).is_continue();
        let mut bench = Real { go_on: &go_on, rvc: self.clone(), speech: speech.into(), file, no_graphics: stored.banned.contains(&Networks::Graphics) };
        let mut trying = stored.clone();
        let new = find(
            &mut bench,
            self.spec(),
            &mut |n| {
                trying.trying = n;
                save(&trying);
            },
            &mut report,
        )?;
        // Nobody should wait for a compiler later, when the computer falls behind.
        for p in new.plans.iter().filter(|p| p.networks == Networks::Graphics).flat_map(|p| self.steps(p)) {
            if !self.is_compiled(&p) {
                let _ = self.graph(super::Role::Whole, &p);
            }
        }
        let best = if asked { new.instead_of(stored.tuning.take())? } else { new.or_lighter(stored.tuning.take()) };
        // The tests at the start are counted, not the others.
        stored.tries += !asked as u32;
        stored.tuning = Some(best.clone());
        save(&stored);
        Ok(best)
    }

    /// The plan and what comes after it on a computer that falls behind, each with more delay than the one before. First
    /// only more time, a little at a time: networks whose block is late now and then keep up, up to two blocks at once.
    pub fn steps(&self, from: &Plan) -> Vec<Plan> {
        let block = |size: &str| self.spec().sizes[size].block;
        let more = [0, 2, 5, 9].map(|more| from.wait + more);
        let mut plans: Vec<Plan> = more.into_iter().filter(|w| *w == from.wait || *w <= 2 * block(&from.size)).map(|wait| Plan { wait, ..from.clone() }).collect();
        // The approved networks have no larger block.
        let networks = if from.networks == Networks::Approved { self.guess(Quality::Best).networks } else { from.networks };
        let mut sizes: Vec<&String> = self.spec().sizes.keys().filter(|s| block(s) > block(&from.size)).collect();
        sizes.sort_by_key(|s| block(s));
        plans.extend(sizes.iter().map(|s| Plan { networks, size: (*s).clone(), threads: from.threads, wait: block(s) }));
        // The largest block, two of them at once.
        if let Some(last) = plans.last().filter(|p| p.wait < 2 * block(&p.size)).cloned() {
            plans.push(Plan { wait: 2 * block(&last.size), ..last });
        }
        plans
    }
}

/// For the tool that makes `check.npz`: a plan for the stored sound.
pub fn reference_plan(size: &str) -> Plan {
    Plan { networks: if has_matrix_unit() { Networks::Matrix } else { Networks::Plain }, size: size.into(), threads: 1, wait: 0 }
}

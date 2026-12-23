//! The live path: power, voice exchange, "hear myself", overload, and everything that can go wrong.

use super::{App, strain::{Advice, Strain}};
use crate::{
    chain::{self, Cleanup, Colour},
    codec,
    command::Permission,
    handle::Config,
    graph::{
        FromGraph, Fx, Graph, HOP, Link, Meters, ToGraph,
        path::{EngineHealth, Path, Spec},
        slot::Stage,
    },
    jobs::{Job, JobError, Kind},
    level::from_db,
    notice::Problem,
    pitch,
    render::params,
    state::{Again, Blocked, Choice, Hear, Light, MicSetup, ReadFor, Shift, Silent, Tuning},
};
use std::{
    collections::{BTreeMap, VecDeque},
    ops::ControlFlow,
    path::PathBuf,
    sync::{Arc, atomic::{AtomicBool, Ordering::*}},
    time::Instant,
};
use vc_audio::{AudioError, Backend, Direction, Notice, PlayoutState, Route, Session, SessionConfig, Slot, Transport};
use vc_dsp::clean::Clean;
use vc_voice::{Params, Quality, Studio, Voice, VoiceError, VoiceId};

/// The user's own speech, in the data folder.
pub const SPEAKER: &str = "speaker.wav";
/// Hearing oneself: comfortable up to the first limit, with a note up to the second, then refused.
const COMFORTABLE_MS: u32 = 50;
const TOO_LATE_MS: u32 = 120;
/// Dropouts right after a start or an exchange are part of it.
const SETTLE: f64 = 1.5;
/// Somebody who was heard this recently still speaks, seconds.
const SPEECH: f64 = 1.0;
/// Below this load the old and the new engine can run together on the audio thread.
const ROOM_FOR_TWO: f32 = 0.42;
/// Speech without a hiccup after which a warning is out of date, seconds.
const FINE: f64 = 10.0;
/// Crashes within a minute before the core stops trying.
const CRASHES: usize = 3;
/// The automatic match follows the user's pitch in steps of at least this, during pauses.
const FOLLOW: f32 = 0.5;
const PAUSE: f64 = 0.3;

/// What a new session starts with.
const ROUTES: [Route; 3] = [Route::Default, Route::VirtualMic, Route::Off];

pub const QUALITIES: [Quality; 3] = [Quality::Fastest, Quality::Balanced, Quality::Best];
/// Before the computer has been measured. The longest block is the least work.
pub const UNMEASURED: Quality = Quality::Best;
/// The computer is measured this long after the last thing that happened, seconds.
const REST: f64 = 3.0;
/// The engines are given back when nobody has seen the window or used the microphone for so long, seconds.
const AWAY: f64 = 180.0;
/// The best quality below this load is the automatic choice.
const COMFORTABLE_LOAD: u32 = 45;

/// A voice in an engine: what the audio path contains or should contain.
#[derive(Clone, Debug, PartialEq)]
struct Cast {
    voice: VoiceId,
    spec: Spec,
}

fn cast_of(p: &Path) -> Cast {
    Cast { voice: p.voice.info.id.clone(), spec: p.spec }
}

/// The kind, and the uid of the microphone, because each needs another gain.
type Cleaning = (Cleanup, Option<String>);

pub(super) struct Engine {
    backend: Arc<dyn Backend>,
    session: Option<Session>,
    pub link: Link,
    health: Arc<EngineHealth>,
    routes: [Route; 3],
    /// The input is meant to be open.
    running: bool,
    /// It is, and it delivers nothing but zeros.
    silence: bool,
    /// When the sound last started or changed on purpose.
    settled: f64,

    /// What the graph contains, once it has taken in everything sent.
    playing: Option<Cast>,
    /// Whether that engine has failed.
    playing_failed: Arc<AtomicBool>,
    /// It can change its voice while it speaks, and its delay.
    agile: bool,
    elastic: bool,
    /// The voice before a change that the graph has not confirmed yet.
    before: Option<VoiceId>,
    /// The same for a change of the delay, and the step that this engine could not take.
    stepping: bool,
    refused: Option<usize>,
    /// The graph has a voice at all, so the next exchange gives one back.
    occupied: bool,
    /// Sent, and the old one has not come back yet.
    exchanging: bool,
    preparing: Option<(Cast, Job)>,
    ready: Option<Box<Path>>,
    /// The previous engine, warm: makes the next exchange quick for engines that cannot change their voice.
    spare: Option<Box<Path>>,
    /// The window is there, as far as the app has told.
    pub in_sight: bool,
    /// The computer is slower than when it was measured.
    pub saves_power: bool,
    /// When it was there last, or the microphone was wanted.
    used: f64,
    /// Too long ago: no engine is kept or built.
    resting: bool,
    /// A job frees the engines. The input stays closed until it is done.
    freeing: bool,
    /// Grows with everything new about the computer and the user. While nobody speaks, an engine that does not
    /// know it is replaced.
    pub round: u32,
    /// The user's own speech from an earlier start, until the studio knows it.
    pub speaker: Option<PathBuf>,
    /// The start-up test: when it may begin, and while it runs.
    test_at: Option<f64>,
    test: Option<Job>,
    /// The voice that failed last, so that it is not tried again and again.
    failed: Option<Cast>,
    /// Largest step there is for this quality, once it is known.
    most_steps: Option<usize>,
    params: Params,
    /// Shape and character in the graph, and whether the next exchange has to wait.
    colour: Tuning,
    colour_busy: bool,
    /// Clean-up in the graph with the microphone it is for, and the next one from a job: its network
    /// takes a while to load.
    cleanup: Option<Cleaning>,
    clean_ready: Option<(Cleaning, Box<Fx<Clean>>)>,
    clean_busy: bool,
    pub gains: BTreeMap<String, f32>,

    pub wants_hear: bool,
    /// The user wants to hear it in spite of the guard, through the device that was used then.
    anyway: bool,
    listens_to: Option<String>,
    howled: bool,
    had_private: Option<String>,

    strain: Strain,
    counted: u64,
    crashes: VecDeque<f64>,
    broken: bool,
    denied: bool,
    /// The system's audio failed and switched the power off.
    interrupted: bool,

    pitch: pitch::Meter,
    profile: pitch::Profile,
    heard_to: u64,
    spoke: f64,
}

/// A graph without a voice. What the user has set comes as soon as it is ready.
fn build(meters: Arc<Meters>) -> (Graph, Link) {
    Graph::new(chain::clean(Cleanup::Off, 0.0, HOP), meters)
}

fn open(backend: &Arc<dyn Backend>, graph: Graph) -> Result<Session, AudioError> {
    Session::new(backend.clone(), Box::new(graph), SessionConfig::default())
}

fn colour(t: &Tuning) -> Box<Fx<Colour>> {
    Box::new(Fx(Colour::new(t.shape, t.character.as_ref(), HOP)))
}

/// The same blocks, at most with other settings.
fn same_blocks(a: &Tuning, b: &Tuning) -> bool {
    let id = |t: &Tuning| t.character.as_ref().map(|c| c.id.clone());
    a.shape.size == b.shape.size && id(a) == id(b)
}

impl Engine {
    pub fn new(cfg: &Config, gains: BTreeMap<String, f32>, meters: Arc<Meters>) -> Self {
        let health = meters.health.clone();
        let (graph, link) = build(meters);
        Self {
            session: open(&cfg.backend, graph).ok(), backend: cfg.backend.clone(), link, health, routes: ROUTES,
            running: false, silence: false, settled: 0.0, playing: None, playing_failed: Arc::default(), agile: false, elastic: false, before: None, stepping: false, refused: None, occupied: false, exchanging: false, preparing: None, ready: None, spare: None, failed: None, most_steps: None,
            in_sight: true, saves_power: false, used: f64::NEG_INFINITY, resting: false, freeing: false,
            round: 0, speaker: Some(cfg.data.join(SPEAKER)), test_at: None, test: None,
            params: Params::default(), colour: Tuning::default(), colour_busy: false, cleanup: None, clean_ready: None, clean_busy: false, gains, wants_hear: false, anyway: false, listens_to: None,
            howled: false, had_private: None, strain: Strain::default(), counted: 0, crashes: VecDeque::new(), broken: false, denied: false, interrupted: false,
            pitch: Default::default(), profile: Default::default(), heard_to: 0, spoke: 0.0,
        }
    }

    pub fn is_running(&self) -> bool {
        self.running
    }
    /// Sound really goes through the graph.
    pub fn flows(&self) -> bool {
        self.running && self.session.as_ref().is_some_and(|s| s.input_stream().is_some())
    }
    pub fn shut_down(&mut self) {
        // Fades out first.
        self.session = None;
        self.preparing.iter().map(|p| &p.1).chain(&self.test).for_each(Job::cancel);
    }
    pub fn know_pitch(&mut self, r: vc_voice::PitchRange) {
        self.profile = pitch::Profile::remembered(r);
    }
    fn send(&self, m: ToGraph) -> bool {
        self.link.to.try_send(m).is_ok()
    }
    /// Whether the engine in the graph can go from one cast to the other by itself.
    fn can_become(&self, from: &Cast, to: &Cast) -> bool {
        let (a, b) = (from.spec, to.spec);
        let step = a.step == b.step || (self.elastic && self.refused != Some(b.step));
        let same = a.quality == b.quality && a.round == b.round;
        same && step && (from.voice == to.voice || self.agile) && !self.playing_failed.load(Relaxed)
    }
}

/// Builds an engine for `cast`, or reuses `spare`. Runs in a job: everything here may be slow.
fn prepare(studio: &dyn Studio, spare: Option<Box<Path>>, cast: &Cast, voice: &Arc<Voice>, params: Params, health: Arc<EngineHealth>) -> Result<Option<Box<Path>>, VoiceError> {
    let same = spare.filter(|p| p.spec == cast.spec).and_then(|p| p.into_engine());
    let mut engine = match (same, cast.spec.step) {
        (Some(e), _) => e,
        (None, step) => {
            let mut e = match step {
                0 => studio.live(cast.spec.quality)?,
                _ => match studio.live_larger(cast.spec.quality, step)? {
                    Some(e) => e,
                    None => return Ok(None),
                },
            };
            // The voice first: warming up, an engine may already learn how this voice follows the user.
            e.set_voice(voice)?;
            e.set_params(params);
            e.warm_up()?;
            e
        }
    };
    engine.reset();
    engine.set_voice(voice)?;
    engine.set_params(params);
    Ok(Some(Box::new(Path::new(engine, cast.spec, voice.clone(), HOP, health))))
}

/// Percent of real time that each quality needs on this computer, and whether new engines will be other ones. The
/// progress of the job stays 0 as long as an earlier answer is good enough. It never is for somebody who has `asked`.
fn measure(studio: &dyn Studio, voice: &Arc<Voice>, known: Option<[u32; 3]>, asked: bool, job: &Job) -> Result<([u32; 3], bool), JobError> {
    let mut begun = false;
    let mut go_on = |share: f32| {
        begun = true;
        if job.go_on(share.max(0.02)) { ControlFlow::Continue(()) } else { ControlFlow::Break(()) }
    };
    if let Some(loads) = if asked { studio.tune_again(&mut go_on)? } else { studio.tune(&mut go_on)? } {
        return Ok((loads.map(|l| (100.0 * l).ceil() as u32), begun));
    }
    if let Some(known) = known.filter(|_| !asked) {
        return Ok((known, false));
    }
    let mut loads = [0; 3];
    for (i, q) in QUALITIES.into_iter().enumerate() {
        if !job.go_on(0.1 + i as f32 / 3.0) {
            return Err(JobError::Cancelled);
        }
        let mut e = studio.live(q)?;
        e.warm_up()?;
        e.set_voice(voice)?;
        let n = e.block();
        // Pulses, 140 per second: enough to keep an engine from taking a shortcut for silence.
        let x: Vec<f32> = (0..n).map(|i| if i % 343 == 0 { 0.5 } else { 0.0 }).collect();
        let mut y = vec![0.0; n];
        // The slowest of a few blocks, without the two worst: other programs run as well.
        let mut times: Vec<f64> = (0..12)
            .map(|_| {
                let t = Instant::now();
                e.process(&x, &mut y);
                t.elapsed().as_secs_f64()
            })
            .collect();
        times.sort_by(f64::total_cmp);
        loads[i] = (100.0 * times[9] * 48_000.0 / n as f64).ceil() as u32;
    }
    Ok((loads, false))
}

/// The best one that leaves room for other programs, otherwise the lightest.
fn best_quality(loads: [u32; 3]) -> Quality {
    let comfortable = (0..3).rev().find(|i| loads[*i] < COMFORTABLE_LOAD);
    // Qualities with the same load are the same engine: that is no reason to call it "Fastest".
    let lightest = (0..3).rev().min_by_key(|i| loads[*i]);
    QUALITIES[comfortable.or(lightest).unwrap_or(1)]
}

impl App {
    // ---- commands ---------------------------------------------------------------------------------

    pub(super) fn power(&mut self, on: bool) {
        self.state.live.on = on;
        self.live.interrupted = false;
        if !on {
            // Speaking as oneself has to be asked for every time.
            self.state.live.as_me = false;
            self.state.live.comparing = false;
            return;
        }
        self.recover();
    }

    pub(super) fn try_again(&mut self) {
        if self.live.interrupted {
            return self.power(true);
        }
        self.recover();
    }

    fn recover(&mut self) {
        self.ask_for_microphone();
        if self.live.session.is_none() {
            // The system's audio was not there when the app started.
            self.rebuild();
            self.look_at_devices();
        }
        if self.live.broken || self.live.failed.is_some() {
            self.live.crashes.clear();
            (self.live.broken, self.live.failed) = (false, None);
            self.notices.clear(|p| matches!(p, Problem::EngineCrashed | Problem::VoiceFailed { .. }));
        }
        self.live.strain.start_over();
    }

    /// Without permission nothing opens until the app reports that it was given.
    pub(super) fn ask_for_microphone(&mut self) {
        match self.devices.permission {
            Permission::NotAsked => self.raise(Problem::MicNotAsked),
            Permission::Denied => self.raise(Problem::MicDenied),
            Permission::Unknown | Permission::Granted => self.reopen(),
        }
    }

    pub(super) fn speak_as_me(&mut self, on: bool) {
        self.state.live.as_me = on && self.state.live.on;
    }

    pub(super) fn hear_myself(&mut self, on: bool, anyway: bool) {
        (self.live.wants_hear, self.live.anyway, self.live.howled) = (on, on && anyway, false);
        self.state.live.hear = Hear::Off;
        self.notices.clear(|p| matches!(p, Problem::HearNeedsHeadphones { .. } | Problem::HearTooLate { .. } | Problem::Howl | Problem::HeadphonesLost(_)));
    }

    pub(super) fn less_delay(&mut self) {
        self.state.live.step = self.state.live.step.saturating_sub(1);
        self.live.strain.went_back();
        self.notices.clear(|p| matches!(p, Problem::Overloaded | Problem::TooSlow { .. }));
    }

    pub(super) fn set_quality(&mut self, q: Option<Quality>) {
        (self.state.quality.automatic, self.state.quality.again) = (q.is_none(), None);
        (self.state.live.step, self.live.most_steps, self.live.strain) = (0, None, Strain::default());
        self.notices.clear(|p| matches!(p, Problem::Overloaded | Problem::TooSlow { .. }));
        match q {
            Some(q) => self.state.quality.now = q,
            None => {
                // What is known counts until the test has looked again. That may take a while: a call, or a computer that saves power.
                self.set_loads(self.state.quality.loads);
                self.live.test_at = Some(self.now);
            }
        }
    }

    pub(super) fn measure_again(&mut self) {
        // Pressed twice, it is still one test.
        if self.state.quality.again.replace(Again::Waiting) != Some(Again::Waiting) {
            self.live.test_at = Some(self.now);
        }
    }

    /// Uses what an earlier start has found out about this computer. The test still comes, once: the studio knows
    /// whether its answer was good enough.
    pub(super) fn set_loads(&mut self, loads: Option<[u32; 3]>) {
        self.state.quality.loads = loads;
        if let Some(l) = loads.filter(|_| self.state.quality.automatic) {
            self.state.quality.now = best_quality(l);
        }
    }

    pub(super) fn test_later(&mut self) {
        self.live.test_at = Some(self.now + REST);
    }

    /// The start-up test. It has the computer for itself, or its answer would be wrong, and a voice would stutter: it
    /// begins when nothing else is going on, and stops as soon as somebody wants to speak.
    fn step_test(&mut self) {
        let wanted = self.live.running || self.live.preparing.is_some() || self.somebody_waits();
        // The answer would be about a slower computer, for good. Somebody who asks for it gets it.
        let slow = self.live.saves_power && self.state.quality.again != Some(Again::Waiting);
        self.state.quality.measuring = false;
        if wanted {
            self.live.test_at = self.live.test_at.map(|t| t.max(self.now + REST));
        }
        if let Some(job) = &self.live.test {
            if wanted || slow {
                job.cancel();
            } else {
                self.state.quality.measuring = job.progress() > 0.0;
            }
            return;
        }
        if wanted || slow || self.running > 0 || self.live.test_at.is_none_or(|t| self.now < t) {
            return;
        }
        let Some(voice) = self.state.library.voices.first().cloned() else { return };
        self.live.test_at = None;
        self.state.quality.failed = false;
        let (studio, known, asked) = (self.cfg.studio.clone(), self.state.quality.loads, self.state.quality.again == Some(Again::Waiting));
        // Quitting waits until the test has stopped, which takes a moment only: a program that ends in the middle of it
        // looks like one that a driver took down.
        let work = move |job: &Job| {
            let r = measure(&*studio, &voice, known, asked, job);
            // Its engines are gone. Whoever has stopped it speaks now.
            if !job.is_cancelled() {
                vc_audio::memory::trim();
            }
            r
        };
        let job = self.start("measure", Kind::Kept, work, move |app, r| {
            let stopped = app.live.test.take().is_some_and(|j| j.is_cancelled());
            let (before, failed) = (app.state.quality.now, r.is_err());
            match r {
                Ok((loads, new)) => {
                    // The same answer as last time changes nothing, however long it took.
                    if new && app.state.quality.loads != Some(loads) {
                        // The steps begin somewhere else now.
                        app.live.round += 1;
                        (app.state.live.step, app.live.most_steps) = (0, None);
                    }
                    app.set_loads(Some(loads));
                }
                Err(_) if stopped => return app.test_later(),
                // The reason shows up again when a voice is loaded, with a name.
                Err(_) => app.state.quality.failed = known.is_none() || !asked,
            }
            if asked {
                let other = app.state.quality.now != before;
                app.state.quality.again = Some(if failed { Again::Failed } else { Again::Done { other } });
            }
        });
        self.live.test = Some(job);
    }

    /// Forgets that a device was refused. The session tries again by itself.
    pub(super) fn reopen(&mut self) {
        self.live.denied = false;
        self.notices.clear(|p| matches!(p, Problem::MicDenied | Problem::MicNotAsked | Problem::MicBusy(_) | Problem::OutputFailed(_)));
    }

    // ---- every step -------------------------------------------------------------------------------

    pub(super) fn step_live(&mut self) {
        self.listen_to_session();
        self.watch_devices();
        self.listen_to_graph();
        self.step_rest();
        self.exchange_voice();
        self.remember_speaker();
        self.exchange_clean();
        self.exchange_colour();
        self.step_test();
        self.judge_hearing();
        self.route();
        self.set_controls();
        self.follow_pitch();
        self.watch_health();
        self.describe();
    }

    fn listen_to_session(&mut self) {
        let news = self.live.session.as_mut().map(|s| s.tick()).unwrap_or_default();
        for n in news {
            match n {
                Notice::Input(_) | Notice::Output(..) => self.live.settled = self.now,
                Notice::OwnMicAvoided(_) => self.raise(Problem::MicIsOurs),
                Notice::CableIsDefaultOutput(name) => self.raise(Problem::CableIsDefaultOutput(name)),
                Notice::BluetoothInput(name) => {
                    let good = |d: &&vc_audio::DeviceInfo| d.input.is_some() && matches!(d.transport, Transport::BuiltIn | Transport::Usb);
                    let better = self.devices.all.iter().find(good).map(|d| Choice::Device { uid: d.uid.clone(), name: d.name.clone() });
                    self.raise(Problem::BluetoothMic { name, better });
                }
                Notice::Failed(AudioError::MicrophoneDenied) => {
                    self.live.denied = true;
                    self.raise(Problem::MicDenied);
                }
                Notice::Failed(AudioError::InUse(uid)) => {
                    let name = self.devices.find(&uid).map_or(uid, |d| d.name.clone());
                    self.raise(Problem::MicBusy(name));
                }
                Notice::Failed(e) => self.raise(Problem::OutputFailed(format!("The system reported: {e}."))),
                Notice::EngineFailed => self.rebuild(),
            }
        }
    }

    /// The audio worker died, which only a bug in our own processing can cause. Outputs are silent.
    fn rebuild(&mut self) {
        let (graph, link) = build(self.live.link.meters.clone());
        let was_running = std::mem::take(&mut self.live.running);
        let e = &mut self.live;
        e.session = None;
        e.session = open(&e.backend, graph).ok();
        e.link = link;
        e.routes = ROUTES;
        (e.playing, e.before, e.stepping, e.occupied, e.exchanging, e.colour_busy, e.clean_busy) = (None, None, false, false, false, false, false);
        (e.colour, e.cleanup, e.heard_to) = (Tuning::default(), None, 0);
        self.board.graph_lost();
        if was_running {
            self.crashed();
        }
    }

    fn crashed(&mut self) {
        let e = &mut self.live;
        e.crashes.retain(|t| self.now - t < 60.0);
        e.crashes.push_back(self.now);
        e.playing = None;
        e.broken = e.crashes.len() >= CRASHES;
        self.raise(Problem::EngineCrashed);
    }

    fn listen_to_graph(&mut self) {
        while let Ok(m) = self.live.link.from.try_recv() {
            match m {
                FromGraph::Path(p) => {
                    self.live.exchanging = false;
                    self.live.settled = self.now;
                    // What was missing was missing from the engine that has just left.
                    self.live.strain.start_over();
                    self.keep_or_free(p);
                }
                FromGraph::Changed(_, done) => {
                    let before = self.live.before.take();
                    if !done && let (Some(p), Some(v)) = (&mut self.live.playing, before) {
                        // Not this voice, or not any more. An exchange of engines will show what is wrong with it.
                        (p.voice, self.live.agile) = (v, false);
                    }
                }
                FromGraph::Stepped(step, done) => {
                    self.live.stepping = false;
                    self.live.strain.start_over();
                    match &mut self.live.playing {
                        Some(p) if done => p.spec.step = step,
                        _ => self.live.refused = Some(step),
                    }
                }
                FromGraph::Clean(f) => {
                    self.live.clean_busy = false;
                    drop(f);
                }
                FromGraph::Colour(f) => {
                    self.live.colour_busy = false;
                    drop(f);
                }
                FromGraph::Shot(s) => self.shot_ended(s.pad),
                FromGraph::Howl => {
                    self.live.wants_hear = false;
                    self.live.howled = true;
                    self.raise(Problem::Howl);
                }
                FromGraph::Rested(all) => {
                    let e = &mut self.live;
                    (e.playing, e.before, e.stepping, e.occupied, e.exchanging) = (None, None, false, false, false);
                    for mut p in all.into_iter().flatten() {
                        // Somebody may have pressed Start at this moment. Then it goes back there, without its old sound.
                        p.reset();
                        let old = if p.failed.load(Relaxed) { Some(p) } else { self.live.ready.replace(p) };
                        old.into_iter().for_each(|p| self.keep_or_free(p));
                    }
                }
            }
        }
    }

    /// An engine takes hundreds of megabytes, perhaps beside a game that needs them, and is built again in two seconds. So
    /// nobody gets one who has been away for a while, and an app that starts hidden has none. The memory is freed by a job,
    /// and only while no sound flows.
    fn step_rest(&mut self) {
        let e = &mut self.live;
        if e.in_sight || e.running || self.state.live.on {
            e.used = self.now;
        }
        let rest = self.now - e.used > AWAY;
        if rest != e.resting {
            e.resting = rest;
            e.link.controls.rest.store(rest && e.occupied, Relaxed);
            // At login many programs start, and would disturb the test.
            e.test_at = e.test_at.map(|t| if rest { t.max(self.now + AWAY) } else { t.min(self.now + REST) });
        }
        if e.freeing {
            e.settled = self.now;
        }
        // The graph gives its engine back within a tenth of a second.
        if !e.resting || (e.ready.is_none() && e.spare.is_none()) || e.occupied || e.freeing {
            return;
        }
        let old = [e.ready.take(), e.spare.take()];
        e.freeing = true;
        // The next engine is for somebody in a hurry, see `remember_speaker`.
        e.speaker = Some(self.cfg.data.join(SPEAKER));
        let studio = self.cfg.studio.clone();
        let work = move |_: &Job| {
            drop(old);
            studio.know_speaker(&[]);
            vc_audio::memory::trim();
            Ok(())
        };
        self.spawn("rest", work, |app, _| app.live.freeing = false);
    }

    /// Keeps an engine that fits the current settings and cannot change its voice for the next exchange. Freeing one
    /// can take long, so a job does it.
    fn keep_or_free(&mut self, p: Box<Path>) {
        let old = if p.spec == self.spec() && !p.agile && !p.failed.load(Relaxed) { self.live.spare.replace(p) } else { Some(p) };
        if let Some(old) = old {
            let free = move |_: &Job| {
                drop(old);
                Ok(())
            };
            self.spawn("free", free, |_, _| ());
        }
    }

    /// The step that the engine works with. A computer that saves power needs 72 instead of 41 % of the time for a block (an M5
    /// in Low Power Mode), so what the test has found out is too little, and one step is enough. Before the test the engines
    /// have that time anyway.
    fn step_now(&self) -> usize {
        let least = (self.live.saves_power && self.state.quality.loads.is_some()) as usize;
        self.state.live.step.max(least).min(self.live.most_steps.unwrap_or(usize::MAX))
    }

    /// The engine that is wanted. One that has begun to speak is not replaced because something new is known.
    fn spec(&self) -> Spec {
        let e = &self.live;
        let there = e.ready.as_ref().map(|p| p.spec).or(e.playing.as_ref().map(|c| c.spec)).filter(|_| e.running);
        Spec { quality: self.state.quality.now, step: self.step_now(), round: there.map_or(e.round, |s| s.round) }
    }

    /// Brings the voice that the user has chosen into the audio path. An engine of the same kind takes it over while it
    /// speaks. Otherwise another engine is prepared, while the old one goes on, and the graph exchanges them: for a
    /// new quality or step, after a fault, and for engines that cannot change their voice.
    fn exchange_voice(&mut self) {
        let chosen = self.state.sound.as_ref().map(|s| Cast { voice: s.voice.clone(), spec: self.spec() });
        // Nobody has chosen yet: an engine with any voice makes the first start quick.
        let any = || Some(Cast { voice: self.state.library.starters.first()?.clone(), spec: self.spec() });
        let wanted = chosen.clone().or_else(|| any().filter(|_| !self.live.running));
        let unwanted = self.turn_ready(wanted.as_ref());

        // Without input the graph sleeps, so everything can wait.
        let e = &self.live;
        if e.running && !e.exchanging && !e.stepping && e.before.is_none() && let Some(c) = &chosen {
            if e.ready.as_deref().is_some_and(|p| cast_of(p) == *c) {
                self.hand_over();
            } else if let Some(p) = e.playing.as_ref().filter(|_| !e.playing_failed.load(Relaxed)) {
                // The voice does not wait for an engine of another quality.
                if p.voice != c.voice && e.agile {
                    self.change_voice(&c.voice);
                } else if p != c && e.can_become(p, c) && e.send(ToGraph::Step(c.spec.step)) {
                    self.live.stepping = true;
                }
            }
        }

        let e = &self.live;
        // In the graph, or as soon as sound flows. Another delay for the same voice is nothing to wait for.
        let there = |c: &Cast| {
            let Some(p) = &e.playing else { return false };
            let c = Cast { spec: Spec { round: p.spec.round, ..c.spec }, ..c.clone() };
            *p == c || (e.can_become(p, &c) && (!e.running || p.voice == c.voice))
        };
        let waits = !e.broken && (e.running || (e.ready.is_none() && !e.resting));
        self.state.live.loading = chosen.filter(|w| waits && !there(w) && e.failed.as_ref() != Some(w)).map(|w| w.voice);
        self.state.live.voice = e.playing.as_ref().map(|c| c.voice.clone());

        // On its way already, or a change that only waits for its turn.
        let coming = |c: &Cast| match (&e.preparing, &e.ready) {
            (Some(p), _) => p.0 == *c,
            (_, Some(p)) => cast_of(p) == *c,
            _ => e.playing.as_ref().is_some_and(|p| p == c || e.can_become(p, c)),
        };
        // An engine that only knows less than a new one would is good enough for the moment.
        let later = !e.running && e.ready.is_some() && self.somebody_waits();
        let next = wanted.filter(|c| !coming(c) && e.preparing.is_none() && e.failed.as_ref() != Some(c) && !e.broken && !later && !e.resting && !e.freeing);
        let Some((cast, voice)) = next.and_then(|c| self.voice(&c.voice).map(|v| (c, v))) else {
            unwanted.into_iter().for_each(|p| self.keep_or_free(p));
            return;
        };
        let spare = unwanted.or_else(|| self.live.spare.take());
        let (studio, health, params, key, c) = (self.cfg.studio.clone(), self.live.health.clone(), self.wanted_params(), cast.clone(), cast.clone());
        let job = self.spawn("prepare voice", move |_| Ok(prepare(&*studio, spare, &c, &voice, params, health)?), move |app, r| app.prepared(cast, r));
        self.live.preparing = Some((key, job));
    }

    /// Lets the studio know how the user spoke at an earlier start. An engine that has heard it takes three times as long
    /// to get ready, so the first one does without, for somebody who presses Start at once, and is replaced.
    fn remember_speaker(&mut self) {
        let e = &mut self.live;
        if e.preparing.is_some() || (e.ready.is_none() && e.playing.is_none()) {
            return;
        }
        if let Some(file) = e.speaker.take().filter(|f| f.exists()) {
            let studio = self.cfg.studio.clone();
            let work = move |_: &Job| {
                studio.know_speaker(&codec::read(&file, |_| true)?.samples);
                Ok(())
            };
            self.spawn("know the user", work, |app, r| app.live.round += r.is_ok() as u32);
        }
    }

    /// The user has changed their mind since an engine was prepared: it gets the other voice, or it is given back.
    fn turn_ready(&mut self, wanted: Option<&Cast>) -> Option<Box<Path>> {
        self.live.ready.as_ref()?;
        let (w, params) = (wanted?, self.wanted_params());
        let voice = self.voice(&w.voice);
        let p = self.live.ready.as_mut()?;
        let fits = p.spec.quality == w.spec.quality
            && (p.spec.step == w.spec.step || p.change_step(w.spec.step))
            && (p.voice.info.id == w.voice || voice.is_some_and(|v| p.change(v, params).1.is_some()));
        if fits { None } else { self.live.ready.take() }
    }

    /// Another engine for the graph, with its voice and what belongs to it.
    fn hand_over(&mut self) {
        // The graph crossfades one colour at a time.
        let Some(mut path) = self.live.ready.take_if(|_| !self.live.colour_busy) else { return };
        let (cast, failed, able) = (cast_of(&path), path.failed.clone(), (path.agile, path.elastic));
        let tuning = self.state.sound.as_ref().map(|s| s.tuning.clone()).unwrap_or_default();
        // Sliders may have moved since it was prepared.
        let params = self.wanted_params();
        path.set_params(params);
        // On threads of their own both speak for a moment, on every computer: a block that comes late then is a shorter
        // silence than the time in between.
        let overlap = path.aside || self.live.health.load() < ROOM_FOR_TWO;
        if self.live.send(ToGraph::Voice { path, colour: colour(&tuning), overlap }) {
            let e = &mut self.live;
            (e.exchanging, e.occupied, e.playing, e.playing_failed) = (e.occupied, true, Some(cast), failed);
            ((e.agile, e.elastic), e.refused) = (able, None);
            (e.colour, e.colour_busy, e.params) = (tuning, true, params);
            e.settled = self.now;
            self.notices.clear(|p| matches!(p, Problem::EngineCrashed));
        }
    }

    /// Another voice for the engine that speaks: heard within its delay, without a gap.
    fn change_voice(&mut self, id: &VoiceId) {
        let Some(voice) = self.voice(id) else { return };
        let tuning = self.state.sound.as_ref().map(|s| s.tuning.clone()).unwrap_or_default();
        let same = tuning == self.live.colour;
        if !same && self.live.colour_busy {
            return;
        }
        let params = self.wanted_params();
        if self.live.send(ToGraph::Change { voice, params, colour: (!same).then(|| colour(&tuning)) }) {
            let e = &mut self.live;
            e.before = e.playing.as_mut().map(|p| std::mem::replace(&mut p.voice, id.clone()));
            (e.colour, e.colour_busy, e.params) = (tuning, e.colour_busy || !same, params);
            self.notices.clear(|p| matches!(p, Problem::VoiceFailed { .. } | Problem::ModelDamaged(_)));
        }
    }

    fn prepared(&mut self, cast: Cast, r: Result<Option<Box<Path>>, JobError>) {
        self.live.preparing = None;
        // Without a choice it may be any voice.
        let wanted = self.state.sound.as_ref().is_none_or(|s| s.voice == cast.voice) && self.spec() == cast.spec;
        match r {
            Ok(Some(path)) => {
                self.notices.clear(|p| matches!(p, Problem::VoiceFailed { .. } | Problem::ModelDamaged(_)));
                self.live.failed = None;
                // Somebody has begun to speak with the engine that was there. If this one does not fit, `turn_ready` sees it.
                let (e, spec) = (&self.live, self.spec());
                let late = e.running && !e.playing_failed.load(Relaxed) && e.playing.as_ref().is_some_and(|p| e.agile && p.spec == spec);
                let old = if late { Some(path) } else { self.live.ready.replace(path) };
                old.into_iter().for_each(|p| self.keep_or_free(p));
            }
            // No larger block: stay with the largest one.
            Ok(None) => {
                let most = cast.spec.step.saturating_sub(1);
                // A step from the last start may not exist any more, or the one for a computer that saves power. That is no news.
                let late = self.live.running && self.state.live.step >= cast.spec.step;
                (self.live.most_steps, self.state.live.step) = (Some(most), most);
                if late {
                    self.too_slow();
                }
            }
            Err(JobError::Cancelled) => {}
            // Nobody has asked for it yet, so nobody has to hear of it.
            Err(_) if wanted && self.state.sound.is_none() => self.live.failed = Some(cast),
            Err(e) if wanted => {
                let name = self.voice(&cast.voice).map_or(String::new(), |v| v.info.name.clone());
                let stays = if self.live.playing.is_some() { " The previous voice stays." } else { "" };
                self.raise(match e {
                    JobError::Voice(VoiceError::Model(why)) => Problem::ModelDamaged(why),
                    e => Problem::VoiceFailed { voice: cast.voice.clone(), name, why: format!("{e}{stays}") },
                });
                if cast.spec.step > 0 {
                    // Not again at the next dropout.
                    self.live.most_steps = Some(cast.spec.step - 1);
                }
                self.live.failed = Some(cast);
                // The previous voice goes on as it was; show it as the chosen one again.
                if let Some(c) = self.live.playing.clone() {
                    (self.state.quality.now, self.state.live.step) = (c.spec.quality, c.spec.step);
                    if self.voice(&c.voice).is_some() {
                        self.set_sound(c.voice);
                    }
                }
            }
            Err(_) => {}
        }
    }

    pub(super) fn retry_voice(&mut self) {
        self.live.failed = None;
    }

    fn wanted_params(&self) -> Params {
        let Some((s, v)) = self.state.sound.as_ref().and_then(|s| Some((s, self.voice(&s.voice)?))) else { return Params::default() };
        params(self.state.own_pitch, &v, s)
    }

    /// Notes what the automatic level has found, for the next time with this microphone.
    pub(super) fn keep_gain(&mut self) {
        let gain = f32::from_bits(self.live.link.meters.gain.load(Relaxed)).round();
        if self.live.running && let Some((_, Some(mic))) = &self.live.cleanup {
            self.live.gains.insert(mic.clone(), gain);
        }
    }

    fn exchange_clean(&mut self) {
        let mic = self.devices.behind(&self.state.devices.microphone, Direction::Input).map(|d| d.uid.clone());
        let wanted: Cleaning = (self.state.cleanup, mic);
        if self.live.clean_busy || self.live.cleanup.as_ref() == Some(&wanted) {
            return;
        }
        let gain = wanted.1.as_ref().and_then(|m| self.live.gains.get(m)).copied();
        match self.live.clean_ready.take() {
            Some((c, chain)) if c == wanted => {
                self.keep_gain();
                if !self.live.running {
                    self.live.clean_ready = Some((c, chain));
                } else if self.live.send(ToGraph::Clean(chain)) {
                    (self.live.cleanup, self.live.clean_busy) = (Some(c), true);
                }
            }
            _ => {
                self.live.clean_busy = true;
                // The same microphone goes on with the gain it has now.
                let now = f32::from_bits(self.live.link.meters.gain.load(Relaxed));
                let same = self.live.running && self.live.cleanup.as_ref().is_some_and(|c| c.1 == wanted.1);
                let gain = if same { now } else { gain.unwrap_or(0.0) };
                let kind = wanted.0;
                self.spawn("clean-up", move |_| Ok(Box::new(Fx(chain::clean(kind, gain, HOP)))), move |app, r| {
                    app.live.clean_busy = false;
                    match r {
                        Ok(c) => app.live.clean_ready = Some((wanted, c)),
                        Err(_) => {
                            app.state.cleanup = app.live.cleanup.as_ref().map_or(Cleanup::Off, |c| c.0);
                            app.raise(Problem::CannotDo("Noise removal could not be started".into()));
                        }
                    }
                });
            }
        }
    }

    /// Shape and character. The graph crossfades one exchange at a time; the newest wish wins, so a
    /// slider can be dragged freely.
    fn exchange_colour(&mut self) {
        if !self.live.running {
            return;
        }
        // While another voice loads, its adjustments must not reach the one that still speaks. They
        // come with it.
        let Some(s) = self.state.sound.as_ref().filter(|s| self.live.playing.as_ref().is_some_and(|p| p.voice == s.voice)) else { return };
        let t = &s.tuning;
        if !self.live.colour_busy {
            let old = &self.live.colour;
            let sent = if !same_blocks(t, old) {
                self.live.colour_busy = self.live.send(ToGraph::Colour(colour(t)));
                self.live.colour_busy
            } else if t.shape != old.shape || t.character != old.character {
                self.live.send(ToGraph::Adjust(t.shape, t.character.as_ref().map_or(0.0, |c| c.amount)))
            } else {
                true
            };
            if sent {
                self.live.colour = t.clone();
            }
        }
        // The user's adjustments apply at once. The automatic part changes only between phrases, see
        // `follow_pitch`.
        let p = self.wanted_params();
        if p != self.live.params && self.live.send(ToGraph::Params(p)) {
            self.live.params = p;
        }
    }

    // ---- hearing oneself --------------------------------------------------------------------------

    fn judge_hearing(&mut self) {
        let device = self.devices.listening(&self.state.devices.headphones).ok().map(|d| (d.uid.clone(), d.name.clone(), self.devices.is_private(d)));
        let uid = device.as_ref().map(|d| d.0.clone());
        if self.live.listens_to != uid {
            self.live.listens_to = uid;
            self.live.anyway = false;
        }
        self.state.devices.headphones_now = device.as_ref().map(|d| d.1.clone());
        let private = device.as_ref().filter(|d| d.2).map(|d| d.1.clone());
        // Headphones that disappear must not hand the sound to the speakers.
        if self.live.had_private != private {
            if let Some(name) = self.live.had_private.take()
                && self.live.wants_hear
                && !self.live.anyway
                && private.is_none()
            {
                self.raise(Problem::HeadphonesLost(name));
            }
            if private.is_some() {
                self.notices.clear(|p| matches!(p, Problem::HeadphonesLost(_) | Problem::HearNeedsHeadphones { .. }));
            }
            self.live.had_private = private;
        }
        self.state.live.hear = match device {
            _ if self.live.howled => Hear::Blocked(Blocked::Howl),
            _ if !self.live.wants_hear => match &self.state.live.hear {
                Hear::Blocked(Blocked::TooLate(ms)) => Hear::Blocked(Blocked::TooLate(*ms)),
                _ => Hear::Off,
            },
            None => Hear::Blocked(Blocked::NoDevice),
            Some((uid, name, false)) if !self.live.anyway => {
                if !self.notices.has(|p| matches!(p, Problem::HeadphonesLost(_))) {
                    self.raise(Problem::HearNeedsHeadphones { name: name.clone(), uid });
                }
                Hear::Blocked(Blocked::Speakers(name))
            }
            Some(_) => match self.state.live.hear_ms {
                None => Hear::Checking,
                Some(ms) if ms > TOO_LATE_MS && !self.live.anyway => {
                    self.live.wants_hear = false;
                    self.raise(Problem::HearTooLate { ms });
                    Hear::Blocked(Blocked::TooLate(ms))
                }
                Some(ms) if ms > COMFORTABLE_MS => Hear::Late,
                Some(_) => Hear::On,
            },
        };
    }

    // ---- devices and switches ---------------------------------------------------------------------

    fn route(&mut self) {
        let reading = self.state.reading.is_some();
        let sending = self.state.live.on && !reading;
        let allowed = !self.live.denied && !matches!(self.devices.permission, Permission::NotAsked | Permission::Denied);
        let input = (self.state.live.on || reading || self.state.recording.is_some() || self.state.checking) && allowed && !self.live.freeing;
        let hears = matches!(self.state.live.hear, Hear::Checking | Hear::On | Hear::Late);
        // Pads need the headphones too. Keeping them open saves the wait at every pad.
        let monitor = !reading && (hears || (sending && !self.state.board.pads.is_empty() && self.state.board.volumes.me > 0.0));
        let headphones = match (&self.state.devices.headphones, self.devices.listening(&self.state.devices.headphones)) {
            (_, Err(_)) => Route::Off,
            (Choice::Device { uid, .. }, Ok(d)) if d.uid == *uid => Route::Uid(uid.clone()),
            _ => Route::Default,
        };
        let routes = [self.microphone_route(), if sending { self.cable_route() } else { Route::Off }, if monitor { headphones } else { Route::Off }];
        self.judge_setup(sending);

        if !input {
            self.keep_gain();
        }
        if self.live.session.is_none() {
            if input {
                self.raise(Problem::OutputFailed("The system's audio could not be reached.".into()));
                let was_on = self.state.live.on;
                self.power(false);
                self.live.interrupted = was_on;
                // Without the system's audio neither can go on.
                self.record(false);
                if let Some(r) = self.state.reading.as_ref().map(|r| r.purpose) {
                    if r == ReadFor::Welcome { self.stop_reading() } else { self.clone_cancel() }
                }
            }
            return;
        }
        let e = &mut self.live;
        let Some(s) = &mut e.session else { return };
        if input && !e.running {
            // The switches must be right before the first sound.
            let c = &e.link.controls;
            c.as_me.store(self.state.live.as_me, Relaxed);
            c.hear.store(false, Relaxed);
            c.muted.store(self.state.live.muted, Relaxed);
        }
        // While stopped this only notes the route; while running it fades and reopens.
        if routes[0] != e.routes[0] {
            s.set_input(routes[0].clone());
        }
        for (slot, r) in [(Slot::VirtualMic, &routes[1]), (Slot::Monitor, &routes[2])] {
            if *r != e.routes[slot as usize + 1] {
                s.set_output(slot, r.clone());
            }
        }
        e.routes = routes;
        if input != e.running {
            e.running = input;
            e.settled = self.now;
            if input {
                e.heard_to = e.link.tapes.original.end();
                e.pitch = Default::default();
                // Voice, clean-up and colour are there before the first sound.
                self.exchange_voice();
                self.exchange_clean();
                self.exchange_colour();
                if let Some(s) = &mut self.live.session {
                    s.start();
                }
            } else {
                s.stop();
                self.notices.clear(|p| matches!(p, Problem::MicDead(_) | Problem::NoMicrophone | Problem::BluetoothMic { .. } | Problem::NoVoice | Problem::MicLost { .. }));
            }
        }
    }

    fn set_controls(&mut self) {
        let (l, c, v) = (&self.state.live, &self.live.link.controls, self.state.board.volumes);
        c.muted.store(l.muted, Relaxed);
        c.as_me.store(l.as_me, Relaxed);
        c.compare.store(l.comparing, Relaxed);
        c.hear.store(matches!(l.hear, Hear::On | Hear::Late), Relaxed);
        c.set_volumes(v.others, v.me, from_db(-v.duck_db.clamp(0.0, 60.0)));
    }

    /// Learns the user's pitch from the microphone and moves the match along, between phrases.
    fn follow_pitch(&mut self) {
        let e = &mut self.live;
        if !e.running {
            return;
        }
        let end = e.link.tapes.original.end();
        let from = e.heard_to.max(end.saturating_sub(48_000));
        let mut x = vec![0.0; (end - from) as usize];
        e.link.tapes.original.read(from, &mut x);
        e.heard_to = end;
        // Somebody else may be reading the consent for a clone.
        let mine = self.state.reading.as_ref().is_none_or(|r| r.purpose == ReadFor::Welcome);
        let (profile, spoke, now) = (&mut e.profile, &mut e.spoke, self.now);
        e.pitch.feed(&x, |f| {
            if let Some(hz) = f.hz.filter(|_| mine) {
                profile.add(hz);
                *spoke = now;
            }
        });
        // The first match cannot wait: until then the voice has the wrong height anyway.
        if self.state.own_pitch.is_some() && self.now - e.spoke < PAUSE {
            return;
        }
        let Some(r) = e.profile.range() else { return };
        let moved = self.state.own_pitch.map_or(f32::MAX, |p| 12.0 * (r.median / p.median).log2().abs());
        if moved > FOLLOW {
            self.state.own_pitch = Some(r);
            self.show_shift();
        }
    }

    pub(super) fn show_shift(&mut self) {
        self.state.shift = self.state.sound.as_ref().and_then(|s| {
            let auto = pitch::shift(self.state.own_pitch?, self.voice(&s.voice)?.info.pitch);
            Some(Shift { auto, total: auto + s.tuning.offset, far: auto.abs() > pitch::FAR })
        });
        self.refresh_library();
    }

    // ---- health -----------------------------------------------------------------------------------

    fn watch_health(&mut self) {
        if self.live.playing.is_some() && self.live.playing_failed.load(Relaxed) {
            // The engine is silent now. Replace it.
            self.crashed();
        }
        let e = &mut self.live;
        let Some(s) = e.session.as_ref().filter(|_| e.running) else { return };

        // Digital silence, no device, or a stand-in.
        let zeros = s.capture().zero_run.load(Relaxed) as f64;
        let input = s.input_stream().map(|(i, _)| (i.name.clone(), i.rate));
        let dead = input.as_ref().is_some_and(|(_, rate)| zeros / rate > crate::coach::DEAD_SECONDS as f64);
        e.silence = dead;
        let no_input = input.is_none() && !e.denied && self.now - e.settled > 0.5;
        let name = input.map(|i| i.0);
        self.state.devices.microphone_now.clone_from(&name);

        // Dropouts and dropped input.
        let count = s.engine().skips.load(Relaxed) + e.health.misses() + [Slot::VirtualMic, Slot::Monitor].map(|x| s.playout(x).underruns).iter().sum::<u64>();
        let missing = count > std::mem::replace(&mut e.counted, count) && self.now - e.settled > SETTLE;
        let speaks = self.now - e.spoke < SPEECH;
        let advice = e.strain.look(self.now, missing, speaks, e.health.load());

        let now = self.now;
        self.notices.set(dead, Problem::MicDead(name.unwrap_or_default()), now);
        self.notices.set(no_input, Problem::NoMicrophone, now);
        if let Some(lost) = self.devices.lost.clone() {
            let using = self.state.devices.microphone_now.clone();
            self.raise(Problem::MicLost { name: lost, using });
        }
        // Somebody who speaks as themselves is heard without one.
        let no_voice = self.state.sound.is_none() && self.state.live.on && !self.state.live.as_me;
        self.notices.set(no_voice, Problem::NoVoice, now);
        if self.state.live.step == 0 && self.live.strain.calm() > FINE {
            self.notices.clear(|p| matches!(p, Problem::Overloaded | Problem::TooSlow { .. }));
        }
        let step = self.step_now();
        let e = &mut self.live;
        if e.preparing.is_some() || e.ready.is_some() || e.exchanging || e.stepping || e.playing.is_none() {
            return;
        }
        match advice {
            Advice::More => {
                if e.most_steps.is_some_and(|m| step >= m) {
                    self.too_slow();
                } else {
                    self.state.live.step = step + 1;
                    self.raise(Problem::Overloaded);
                }
            }
            Advice::Hopeless => self.too_slow(),
            // In a pause if there is one, because the sound jumps.
            Advice::Less if self.state.live.step > 0 && (self.now - e.spoke > PAUSE || e.strain.overdue()) => {
                e.strain.went_back();
                self.state.live.step -= 1;
            }
            _ => {}
        }
    }

    fn too_slow(&mut self) {
        self.notices.clear(|p| matches!(p, Problem::Overloaded));
        let lighter = self.state.quality.loads.and_then(|l| {
            let now = QUALITIES.iter().position(|q| *q == self.state.quality.now)?;
            let i = (0..3).min_by_key(|i| l[*i])?;
            (l[i] < l[now]).then_some(QUALITIES[i])
        });
        self.raise(Problem::TooSlow { lighter });
    }

    fn describe(&mut self) {
        let e = &self.live;
        let Some(s) = e.session.as_ref() else {
            let l = &mut self.state.live;
            (l.silent, l.delay_ms, l.hear_ms, l.load) = (None, None, None, 0);
            self.state.devices.microphone_now = None;
            return;
        };
        let inside = e.link.meters.latency.load(Relaxed) as f64 / 48_000.0;
        // The number wanders by fractions of a millisecond; show steady ones.
        let ms = |slot, shown: Option<u32>| {
            let x = (s.latency(slot)?.total() + inside) * 1e3;
            Some(shown.filter(|old| (*old as f64 - x).abs() < 2.0).unwrap_or(x.round() as u32))
        };
        let l = &mut self.state.live;
        let playing = |slot| s.playout(slot).state == PlayoutState::Playing;
        // Between two sounds the last number stays; it is gone when the route is closed.
        let keep = |slot, old: Option<u32>| if s.output_stream(slot).is_none() || !e.running { None } else { ms(slot, old).or(old) };
        l.delay_ms = keep(Slot::VirtualMic, l.delay_ms);
        l.hear_ms = keep(Slot::Monitor, l.hear_ms);
        let load = if e.running { 100.0 * e.health.load() } else { 0.0 };
        if (load - l.load as f32).abs() > 2.0 || load == 0.0 {
            l.load = load.round() as u32;
        }
        // The user's own voice needs no engine.
        let needs = !l.as_me;
        l.silent = if !l.on {
            None
        } else if needs && (e.broken || (e.playing.is_none() && e.failed.is_some())) {
            Some(Silent::Fault)
        } else if e.silence {
            Some(Silent::DeadMicrophone)
        } else if s.input_stream().is_none() && (e.denied || self.now - e.settled > 0.5) {
            Some(Silent::NoMicrophone)
        } else if needs && self.state.sound.is_none() {
            Some(Silent::NoVoice)
        } else if !matches!(self.state.setup, MicSetup::Ready { .. } | MicSetup::Outdated { .. }) {
            Some(Silent::NoVirtualMic)
        } else if l.muted {
            Some(Silent::Muted)
        } else if (needs && e.playing.is_none()) || !playing(Slot::VirtualMic) {
            Some(Silent::Starting)
        } else {
            None
        };
        if !e.running {
            self.state.devices.microphone_now = None;
        }
    }

    pub(super) fn mic_light(&self) -> Light {
        if self.live.running || self.state.live.on { Light::Green } else { Light::Dark }
    }
    pub(super) fn voice_light(&self) -> Light {
        match (self.live.running, self.live.playing.is_some()) {
            (false, _) => Light::Dark,
            (true, true) => Light::Green,
            (true, false) => Light::Amber,
        }
    }
    pub(super) fn output_light(&self) -> Light {
        if self.state.live.on { Light::Green } else { Light::Dark }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_quality_fits_the_computer() {
        assert_eq!(best_quality([5, 9, 20]), Quality::Best);
        assert_eq!(best_quality([10, 30, 60]), Quality::Balanced);
        assert_eq!(best_quality([60, 50, 90]), Quality::Balanced);
        assert_eq!(best_quality([70, 95, 150]), Quality::Fastest);
        assert_eq!((best_quality([80, 63, 63]), best_quality([65; 3])), (Quality::Best, Quality::Best));
    }
}

//! Random commands, device events, faults and jobs that finish in any order. After every step the state
//! is compared with what really came out of the speakers and into the virtual microphone.
//!
//! A seed decides everything, jobs included, because they run here and not on threads. (Only the load
//! of the engine is measured in real time.) To repeat or to go further:
//! `VC_FUZZ=17..18 cargo test -p vc-core --test fuzz -- --nocapture`

mod common;

use common::*;
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, Mutex, atomic::Ordering::*},
};
use vc_audio::{sim::{Rng, SimDevice}, *};
use vc_core::{
    Command::{self, *},
    Core, Fact, Permission, Problem, State, Work,
    chain::{Character, Cleanup, Shape},
    codec::{self, Format},
    keys::HotAction,
    state::{Choice, CloneStage, Progress, Side, Volumes, Way, Whose},
    store::Scratch,
    testing::{ToneStudio, speech},
};
use vc_voice::Quality;

/// Jobs that wait until the test runs them.
#[derive(Clone, Default)]
struct Jobs(Arc<Mutex<VecDeque<(String, bool, Work)>>>);

impl Jobs {
    fn start(&self) -> impl FnOnce(vc_core::Config) -> (Core, vc_core::Manual) + use<> {
        let q = self.0.clone();
        move |cfg| Core::manual_with(cfg, Box::new(move |name, ordered, work| q.lock().unwrap().push_back((name.into(), ordered, work))))
    }

    /// Runs one job that could end now, or says that there is none.
    fn run_one(&self, rng: &mut Rng, recording: bool) -> Option<String> {
        let mut q = self.0.lock().unwrap();
        // One that writes a recording ends when the recording does, so the newest has to wait for that.
        let mut busy = q.iter().filter(|j| j.0 == "record").count().min(recording as usize);
        let mut ready = Vec::new();
        for (i, j) in q.iter().enumerate().rev() {
            if j.0 == "record" && busy > 0 {
                busy -= 1;
            } else if !j.1 {
                ready.push(i);
            }
        }
        ready.extend(q.iter().position(|j| j.1));
        if ready.is_empty() {
            return None;
        }
        let (name, _, work) = q.remove(ready[(rng.uniform() * ready.len() as f64) as usize])?;
        drop(q);
        work();
        Some(name)
    }
}

/// What came out where during a stretch in which the state did not change.
#[derive(Default)]
struct Steady {
    since: f64,
    key: String,
    others: Vec<f32>,
}

struct Fuzz {
    r: Rig,
    faults: Faults,
    jobs: Jobs,
    rng: Rng,
    /// Everything but the first pair is only for the report.
    log: Vec<String>,
    cable: Tape,
    speaks: bool,
    plugged: [bool; 3],
    /// Until then these may contain the real voice, because it was asked for.
    as_me_until: f64,
    compare_until: f64,
    off_since: f64,
    closed_since: f64,
    heard_before: usize,
    rest: [Vec<f32>; 4],
    steady: Steady,
    checked: [usize; 3],
}

const USB: &str = "USB Mic";
const CABLE: &str = "CABLE Input";

impl Fuzz {
    fn new(seed: u64) -> Self {
        let jobs = Jobs::default();
        let (mut r, faults) = Rig::fragile_with(Arc::new(Scratch::new("fuzz")), false, jobs.start());
        r.patient = false;
        r.sim.plug(output(SPEAKERS));
        r.sim.set_cables(vec![
            Cable { sink: VIRTUAL_SINK_UID.into(), mic: VIRTUAL_MIC_UID.into(), name: "Voice Changer Mic".into(), known: true },
            Cable { sink: CABLE.into(), mic: "CABLE Output".into(), name: "CABLE Output".into(), known: false },
        ]);
        let mut d = output(CABLE);
        d.info.transport = Transport::Virtual;
        r.sim.plug(d);
        r.connect(USB);
        r.marker.store(true, Relaxed);
        r.say(speech(140.0, 200.0, 0.2, seed));
        // Nothing near the marker, and nothing that a voice makes.
        let tone: Vec<f32> = (0..34_000).map(|i| 0.2 * (i as f32 * std::f32::consts::TAU * 1950.0 / 48_000.0).sin()).collect();
        codec::write(&r.data("pad.wav"), &tone, Format::Wav, false).unwrap();
        codec::write(&r.data("talk.wav"), &speech(200.0, 2.0, 0.2, 3), Format::Wav, false).unwrap();
        std::fs::write(r.data("bad.mp3"), "no").unwrap();
        let cable = r.tape(CABLE);
        let now = r.sim.now();
        Self {
            r, faults, jobs, rng: Rng::new(seed), log: Vec::new(), cable, speaks: true, plugged: [true, false, true], as_me_until: 0.0, compare_until: 0.0,
            off_since: now, closed_since: now, heard_before: 0, rest: Default::default(), steady: Default::default(), checked: [0; 3],
        }
    }

    fn below(&mut self, n: usize) -> usize {
        (self.rng.uniform() * n as f64) as usize % n.max(1)
    }
    fn coin(&mut self) -> bool {
        self.rng.uniform() < 0.5
    }
    fn send(&mut self, c: Command) {
        self.log.push(format!("{:.2} {c:?}", self.r.sim.now() - 1e6));
        self.r.send(c);
    }
    fn note(&mut self, what: &str) {
        self.log.push(format!("{:.2} -- {what}", self.r.sim.now() - 1e6));
    }

    /// A random thing that a user can do.
    fn command(&mut self) -> Option<Command> {
        let s = self.r.state();
        let i = self.below(12);
        let any = |n: usize, i: usize| (n > 0).then(|| i % n);
        let take = any(s.takes.len(), i).map(|k| s.takes[k].clone());
        let own = s.library.voices.iter().skip(12).map(|v| v.info.id.clone()).next();
        let path = |f: &str| -> PathBuf { self.r.data(f) };
        let (talk, bad, pad) = (path("talk.wav"), path("bad.mp3"), path("pad.wav"));
        let (a, b) = (self.coin(), self.coin());
        let x = self.rng.uniform() as f32;
        Some(match self.below(70) {
            0..=6 => Choose(voice(i)),
            7..=11 => Power(true),
            12..=13 => Power(false),
            14 => Mute(a),
            15..=16 => HearMyself { on: a, anyway: b },
            17 => SpeakAsMe(a),
            18 => Compare(a),
            19 => if a { LessDelay } else { TryAgain },
            20 => if a { Offset(24.0 * x - 12.0) } else { Expression(2.0 * x - 1.0) },
            21 => SetShape(Shape { size: if a { 0.0 } else { x }, breath: x, ..Default::default() }),
            22 => SetCharacter(if a { None } else { Some(Character { id: s.characters.get(i % s.characters.len().max(1))?.id.clone(), amount: x }) }),
            23 => UseCharacter(s.characters.get(i % s.characters.len().max(1))?.id.clone()),
            24 => ResetTuning,
            25 => SetQuality([Some(Quality::Fastest), Some(Quality::Balanced), Some(Quality::Best), None][i % 4]),
            26 => SetCleanup([Cleanup::Off, Cleanup::Pauses, Cleanup::Normal, Cleanup::Strong][i % 4]),
            27 => SavePreset(format!("P{i}")),
            28 => UsePreset(1 + i as u32 % 3),
            29 => DeletePreset(1 + i as u32 % 3),
            30 => Favourite(voice(i), a),
            31 => if a { Preview(voice(i)) } else { PreviewAs(voice(i), if b { Way::Natural } else { Way::AsLive }) },
            32 => Blend { parts: vec![(voice(i), x), (voice((i + 1) % 12), 1.0)], name: "Mix".into() },
            33 => DeleteVoice(own?),
            34 => RenameVoice(own?, format!("Name {i}")),
            35 => Choose(own?),
            36 => CloneStart { name: "Me".into(), whose: Whose::Mine },
            37 => if a { CloneMore } else { CloneAddFile(talk) },
            38 => [CloneFinish, CloneCancel, CloneStop][i % 3].clone(),
            39..=40 => ReadLine,
            41..=42 => StopReading,
            43..=45 => Record(a),
            46 => SaveLast30,
            47 => AddTake(if a { talk } else { bad }),
            48 => if a { Revoice(take?.id.clone(), s.sound.clone()?) } else { CancelVersion(take?.id.clone(), i % 3) },
            49 => DeleteTake(take?.id.clone()),
            50 => {
                let t = take?;
                let side = if t.versions.is_empty() { Side::Original } else { Side::Version(i % t.versions.len()) };
                Play(t.id.clone(), side)
            }
            51 => if a { Pause } else { Seek(x) },
            52 => ConvertFiles(vec![talk, bad], s.sound.clone()?, if a { Format::Wav } else { Format::Flac }),
            53 => if a { CancelFile(1 + i as u32) } else { ForgetFile(1 + i as u32) },
            54 => AddPad(pad),
            55..=56 => PlayPad(s.board.pads.get(i % s.board.pads.len().max(1))?.id),
            57 => if a { StopSounds } else { DeletePad(s.board.pads.first()?.id) },
            58 => SetVolumes(Volumes { others: x, me: x, duck_db: 6.0 }),
            59 => Hotkey { action: [HotAction::SpeakAsMe, HotAction::Power, HotAction::Mute][i % 3], pressed: a },
            60 => EnableHotkeys(a),
            61 => CheckMicrophone(a),
            62 => if a { RestorePad } else { MovePad { id: s.board.pads.last()?.id, to: i } },
            63 => DeleteVersion(take?.id.clone(), i % 3),
            64 => TrimTake(take?.id.clone(), Some([0.7 * x, if a { 0.8 } else { f32::NAN }])),
            65 => SetWay(if a { Way::Natural } else { Way::AsLive }),
            66 => Tell(Fact::InSight(a)),
            67 => MeasureAgain,
            68 => Tell(Fact::SavesPower(a)),
            _ => {
                let n = s.notices.get(i % s.notices.len().max(1))?.id;
                if a { Fix(n) } else { Dismiss(n) }
            }
        })
    }

    /// A random thing that happens to the user.
    fn event(&mut self) {
        let sim = self.r.sim.clone();
        match self.below(18) {
            0..=2 => {
                let (i, uid) = [(0, MIC), (1, USB), (2, PHONES)][self.below(3)];
                self.plugged[i] = !self.plugged[i];
                if !self.plugged[i] {
                    sim.unplug(uid);
                } else {
                    sim.plug(SimDevice::new(uid, if i < 2 { Direction::Input } else { Direction::Output }, if i == 1 { 44_100.0 } else { 48_000.0 }));
                }
                self.note(&format!("{uid} plugged: {}", self.plugged[i]));
            }
            3 => {
                sim.crash_service();
                self.note("service crashes");
            }
            4 => {
                self.faults.dead.store(true, Relaxed);
                self.note("audio thread dies");
            }
            5 => {
                let on = self.coin();
                self.faults.missing.store(on, Relaxed);
                self.note(&format!("audio system missing: {on}"));
            }
            6 => {
                self.r.knobs.panic.store(true, Relaxed);
                self.note("engine panics");
            }
            7 => {
                self.r.knobs.not_a_number.store(true, Relaxed);
                self.note("engine makes NaN");
            }
            8 => {
                let on = self.coin();
                self.r.knobs.fail.store(on, Relaxed);
                self.note(&format!("engines cannot be loaded: {on}"));
            }
            9 | 10 => {
                let uid = [PHONES, SPEAKERS, CABLE][self.below(3)];
                if uid != PHONES || self.plugged[2] {
                    sim.set_default(Direction::Output, uid);
                    self.note(&format!("default output {uid}"));
                }
            }
            11 | 12 => {
                self.speaks = self.coin();
                let x = if self.speaks { speech(140.0, 200.0, 0.2, 7) } else { Vec::new() };
                self.r.say(x);
                self.note(&format!("speaks: {}", self.speaks));
            }
            13 => {
                let p = [Permission::Granted, Permission::Unknown, Permission::Denied][self.below(3)];
                self.send(Tell(Fact::Microphone(p)));
            }
            14 => {
                let c = if self.coin() { Choice::System } else { Choice::Device { uid: USB.into(), name: USB.into() } };
                self.send(Microphone(c));
            }
            15 => {
                let c = [None, None, Some(CABLE.to_owned())][self.below(3)].clone();
                self.send(UseCable(c));
            }
            16 => {
                self.send(Tell(Fact::InSight(false)));
                (0..30).for_each(|_| self.step());
                // Long enough for the engines to go, or almost.
                let seconds = 176 + self.below(12);
                // Whoever still reads a line or records something now needs the microphone for longer.
                let nobody = |s: &State| !s.live.on && s.recording.is_none() && s.reading.is_none() && !s.checking;
                let alone = seconds > 182 && nobody(&self.r.state());
                for _ in 0..seconds {
                    self.r.manual.step();
                    let recording = self.r.state().recording.is_some();
                    while self.jobs.run_one(&mut self.rng, recording).is_some() {}
                    self.r.sim.sleep(std::time::Duration::from_secs(1));
                }
                // The steps were too long to compare the sound with the state.
                self.r.forget();
                self.cable.lock().unwrap().clear();
                (self.heard_before, self.steady) = (self.r.listened.load(Relaxed), Steady::default());
                self.r.say(if self.speaks { speech(140.0, 200.0, 0.2, 9) } else { Vec::new() });
                assert!(!alone || self.r.knobs.live.load(Relaxed) == 0, "an engine is kept for nobody");
                self.note("away for three minutes");
            }
            _ => {
                let (p, ms) = (0.1 * self.rng.uniform(), self.rng.uniform() * 0.1);
                let mut r = Rng::new((ms * 1e6) as u64);
                sim.set_cost(Box::new(move |_| if r.uniform() < p { ms * r.uniform() } else { 0.002 }));
                self.note(&format!("stalls: {:.0} % up to {:.0} ms", 100.0 * p, 1e3 * ms));
            }
        }
    }

    fn step(&mut self) {
        self.r.run(0.02);
        for _ in 0..self.below(3) {
            let recording = self.r.state().recording.is_some();
            if let Some(name) = self.jobs.run_one(&mut self.rng, recording) {
                self.note(&format!("job done: {name}"));
            }
        }
        self.check();
    }

    fn check(&mut self) {
        let (s, now) = (self.r.state(), self.r.sim.now());
        let l = &s.live;
        self.believable(&s);

        // The real voice goes only where it was asked for.
        if l.as_me {
            self.as_me_until = now + 0.5;
        }
        // Takes recorded while speaking as oneself contain it, and only the user hears them.
        if l.comparing || s.player.playing {
            self.compare_until = now + 0.5;
        }
        let new = [self.r.others(), self.cable.lock().unwrap().split_off(0), self.r.phones(), self.r.speakers()];
        let sent = [new[0].clone(), new[1].clone()];
        for (i, x) in new.into_iter().enumerate() {
            let allowed = now < self.as_me_until || (i >= 2 && now < self.compare_until);
            self.rest[i].extend(x);
            if allowed {
                self.rest[i].clear();
                continue;
            }
            let whole = self.rest[i].len() / WINDOW * WINDOW;
            let found = leak(&self.rest[i][..whole]);
            self.rest[i].drain(..whole);
            self.checked[0] += 1;
            assert!(found < 1.5e-3, "the real voice reached the {} at {found:.4}", ["virtual microphone", "cable", "headphones", "speakers"][i]);
        }

        // Switched off means that others hear nothing, and that nobody listens to the microphone.
        if l.on {
            self.off_since = now;
        }
        if now - self.off_since > 0.4 {
            let loud = sent.each_ref().map(|x| vc_core::level::peak(x));
            assert_eq!(loud, [0.0; 2], "switched off, but others hear something: {:?} {:?} {:?} {:?}", s.player, s.devices, s.setup, s.board.pads);
        }
        let heard = self.r.listened.load(Relaxed);
        if l.on || s.recording.is_some() || s.reading.is_some() || s.checking {
            self.closed_since = now;
        }
        if now - self.closed_since > 0.4 {
            assert_eq!(heard, self.heard_before, "the microphone is open for no reason");
            self.checked[1] += 1;
        }
        self.heard_before = heard;

        // What the state says about the sound is true. Only while nothing changes, because the
        // snapshot is a moment older than the sound.
        let voice = l.voice.as_ref().map(|v| v.0.to_string());
        let plain = s.sound.as_ref().is_some_and(|t| t.tuning.character.is_none() && t.tuning.shape == Default::default());
        let sounds = s.board.pads.iter().any(|p| p.playing);
        let key = format!("{} {:?} {:?} {:?} {} {} {} {:?} {}", l.on, l.silent, voice, l.loading, l.as_me, plain, sounds, s.devices.microphone_now, self.speaks);
        if key != self.steady.key {
            self.steady = Steady { since: now, key, others: Vec::new() };
        } else if now - self.steady.since > 1.0 {
            self.steady.others.extend(sent.iter().flatten());
            if self.steady.others.len() > 48_000 {
                let x = std::mem::take(&mut self.steady.others);
                let loud = vc_core::level::rms(&x);
                if l.silent.is_some() && !sounds {
                    // Some effects hum or hiss at -73 dBFS by themselves. A voice is above -30.
                    assert!(loud < 1e-3, "others hear something ({loud}), but the state says {:?}, step {}", l.silent, l.step);
                }
                if l.on && l.silent.is_none() && self.speaks && !l.as_me {
                    assert!(loud > 1e-3, "others hear nothing, but the state says that all is well: {l:?}");
                    let i = voice.as_ref().and_then(|v| v.strip_prefix("mock")).and_then(|v| v.parse::<usize>().ok());
                    // A single word at the end of the second is too little to tell a voice by.
                    if let Some(i) = i.filter(|_| plain && !sounds && loud > 0.01) {
                        assert_eq!(who(&x), Some(i), "another voice is heard than the state says");
                    }
                }
                self.checked[2] += 1;
            }
        }
    }

    /// Things that contradict each other or make no sense.
    fn believable(&self, s: &State) {
        let l = &s.live;
        if !l.on {
            assert!(!l.as_me && l.silent.is_none(), "{l:?}");
        }
        let numbers = s.sound.iter().flat_map(|x| [x.tuning.offset, x.tuning.expression, x.tuning.shape.size]).chain(s.shift.iter().map(|x| x.total));
        assert!(numbers.into_iter().all(f32::is_finite));
        if let Some(v) = &s.sound {
            assert!(s.library.voices.iter().any(|x| x.info.id == v.voice), "a voice that does not exist is chosen");
        }
        if let Some(c) = &s.cloning {
            assert!(c.speech == 0.0 || !matches!(c.stage, CloneStage::Consent { .. }), "speech for a clone before the consent: {c:?}");
            assert!((0.0..=1.0).contains(&c.made), "{c:?}");
        }
        assert!(s.notices.len() < 25);
        for (i, t) in s.takes.iter().enumerate() {
            assert!(s.takes[..i].iter().all(|o| o.id != t.id), "a take twice");
        }
    }

    /// Everything is switched off and has time to end. Then nothing may hang, and the next start finds
    /// what was there.
    fn finish(mut self) -> [usize; 3] {
        self.note("the end");
        self.r.knobs.fail.store(false, Relaxed);
        for c in [Power(false), Record(false), CheckMicrophone(false), StopReading, CloneCancel, Pause, StopSounds] {
            self.send(c);
        }
        for _ in 0..60 {
            self.r.run(0.04);
            while self.jobs.run_one(&mut self.rng, false).is_some() {}
            self.check();
        }
        let s = self.r.state();
        assert_eq!(self.r.manual.jobs(), 0, "jobs are left");
        assert!(s.recording.is_none() && s.reading.is_none() && s.cloning.is_none() && !s.player.playing && s.live.loading.is_none(), "{:?}", s.live);
        let ended = |p: &Progress| matches!(p, Progress::Done | Progress::Failed(_));
        assert!(s.files.iter().all(|f| ended(&f.progress)) && s.takes.iter().flat_map(|t| &t.versions).all(|v| ended(&v.progress)), "a conversion hangs");
        assert!(s.board.pads.iter().all(|p| !p.playing), "a pad plays for ever");

        let (dir, jobs) = (self.r.dir.clone(), self.jobs.clone());
        // Quitting waits for the jobs, so somebody has to run them.
        let running = std::sync::atomic::AtomicBool::new(true);
        let end = std::thread::scope(|t| {
            let worker = t.spawn(|| {
                let mut rng = Rng::new(1);
                while running.load(Relaxed) {
                    if jobs.run_one(&mut rng, false).is_none() {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                }
            });
            self.r.manual.quit();
            running.store(false, Relaxed);
            worker.join()
        });
        end.expect("no job panics");
        drop(self.r);
        let mut r = Rig::bare(dir, ToneStudio::default());
        r.settle();
        let n = r.state();
        let names = |s: &State| s.library.voices.iter().map(|v| (v.info.id.clone(), v.info.name.clone())).collect::<std::collections::BTreeSet<_>>();
        assert_eq!(names(&n), names(&s), "voices");
        let takes = |s: &State| {
            let done = |t: &Arc<vc_core::state::Take>| t.versions.iter().filter(|v| v.progress == Progress::Done).count();
            let mut l: Vec<_> = s.takes.iter().map(|t| (t.id.clone(), t.name.clone(), done(t))).collect();
            l.sort();
            l
        };
        assert_eq!(takes(&n), takes(&s), "takes");
        assert_eq!((n.sound.clone(), n.quality.automatic), (s.sound.clone(), s.quality.automatic));
        assert_eq!(n.presets.to_vec(), s.presets.to_vec());
        assert_eq!(n.board.pads.iter().map(|p| (p.id, p.broken)).collect::<Vec<_>>(), s.board.pads.iter().map(|p| (p.id, false)).collect::<Vec<_>>(), "pads");
        assert!(r.notice(|p| matches!(p, Problem::SettingsRepaired(_) | Problem::TakeUnreadable(_) | Problem::Unusable { .. })).is_none(), "{:?}", n.notices);
        self.checked
    }
}

/// `Err` is the report.
fn play(seed: u64) -> std::result::Result<[usize; 3], String> {
    let mut f = Fuzz::new(seed);
    f.send(Choose(voice(1)));
    f.send(Power(true));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        for _ in 0..160 {
            for _ in 0..f.below(3) {
                if let Some(c) = f.command() {
                    f.send(c);
                }
            }
            if f.below(6) == 0 {
                f.event();
            }
            // Mostly quick, sometimes long enough for things to settle.
            let steps = if f.below(8) == 0 { 130 } else { 1 + f.below(12) };
            (0..steps).for_each(|_| f.step());
        }
    }));
    let log = f.log.clone();
    let result = result.and_then(|()| std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f.finish())));
    result.map_err(|e| {
        let why = e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
        format!("seed {seed}: {why}\n  {}", log[log.len().saturating_sub(std::env::var("VC_LOG").map_or(45, |n| n.parse().unwrap()))..].join("\n  "))
    })
}

#[test]
fn random_use_never_makes_the_state_lie() {
    let range = std::env::var("VC_FUZZ").unwrap_or("0..6".into());
    let (a, b) = range.split_once("..").expect("VC_FUZZ=from..to");
    let seeds: Vec<u64> = (a.parse().unwrap()..b.parse().unwrap()).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let reports = Mutex::new((Vec::new(), [0; 3]));
    std::thread::scope(|t| {
        for _ in 0..4 {
            t.spawn(|| {
                while let Some(seed) = seeds.get(next.fetch_add(1, Relaxed)) {
                    let r = play(*seed);
                    let mut all = reports.lock().unwrap();
                    match r {
                        Ok(n) => (0..3).for_each(|i| all.1[i] += n[i]),
                        Err(e) => all.0.push(e),
                    }
                }
            });
        }
    });
    let (bad, checked) = reports.into_inner().unwrap();
    println!("{} seeds: {} searches for the real voice, {} looks at a closed microphone, {} seconds of sound compared with the state", seeds.len(), checked[0], checked[1], checked[2]);
    for b in &bad {
        println!("{b}\n");
    }
    assert!(bad.is_empty(), "{} of {} seeds failed: {:?}", bad.len(), seeds.len(), bad.iter().map(|b| b.lines().next().unwrap_or("")).collect::<Vec<_>>());
}

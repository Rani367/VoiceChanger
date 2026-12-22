//! Everything that can happen while the voice is on, on simulated hardware.

mod common;

use common::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering::*},
};
use vc_audio::{sim::SimDevice, *};
use vc_core::{
    AppAction, Command::*, Fact, Fix, InstallStep, Permission, Problem,
    chain::Cleanup,
    keys::HotAction,
    level,
    state::{Blocked, Choice, Hear, Light, MicSetup, Silent},
    store::Scratch,
    testing::{ToneStudio, speech},
};

fn device(uid: &str) -> Choice {
    Choice::Device { uid: uid.into(), name: uid.into() }
}

#[test]
fn going_live_and_stopping() {
    let mut r = Rig::new();
    r.run(0.5);
    assert_eq!(r.state().strip, [Light::Dark; 3]);
    assert!(r.others().is_empty(), "the microphone is never opened by itself");
    r.say(speech(140.0, 60.0, 0.3, 1));
    r.go_live(3);
    let s = r.state();
    assert_eq!(s.strip, [Light::Green; 3], "{:?}", s.notices);
    // Input buffer, engine block and lookahead, output buffer: 40 + 20 ms and a few for the rest.
    let ms = s.live.delay_ms.unwrap();
    assert!((60..85).contains(&ms), "{ms} ms");
    r.forget();
    r.run(1.0);
    assert_eq!(who(&r.others()), Some(3));
    assert!(r.phones().is_empty(), "hearing oneself is off by default");
    let (mic, others) = (r.core.meters().mic(), r.core.meters().others());
    assert!(mic.level_db > -60.0 && others.level_db > -60.0 && mic.pitch > 100.0 && mic.onsets > 3, "{mic:?} {others:?}");

    r.send(Mute(true));
    r.run(0.2);
    r.forget();
    r.run(0.5);
    assert!(r.others().iter().all(|v| *v == 0.0));
    assert_eq!(r.state().live.silent, Some(Silent::Muted));
    r.send(Mute(false));
    r.send(Power(false));
    r.run(0.2);
    r.forget();
    r.run(0.5);
    assert!(r.others().is_empty(), "the devices are closed");
    let s = r.state();
    assert_eq!((s.live.silent, s.live.delay_ms, s.strip), (None, None, [Light::Dark; 3]));
}

/// The old voice speaks while the new one loads, and the change has neither a gap nor a click.
#[test]
fn changing_the_voice_is_seamless() {
    let mut r = Rig::new();
    r.say(hum(60));
    r.go_live(3);
    r.knobs.hold(true);
    r.send(SetQuality(Some(vc_voice::Quality::Best)));
    r.send(Choose(voice(7)));
    r.run(0.5);
    let s = r.state();
    assert_eq!((s.live.voice.clone(), s.live.loading.clone(), s.live.silent), (Some(voice(3)), Some(voice(7)), None));
    r.forget();
    r.run(1.0);
    assert_eq!(who(&r.others()), Some(3), "still the old one");
    r.knobs.hold(false);
    r.until("exchanged", |s| s.live.voice == Some(voice(7)) && s.live.loading.is_none());
    r.run(0.5);
    let x = r.others();
    assert!(longest_silence(&x) < 0.002, "{}", longest_silence(&x));
    assert_eq!(who(&x[x.len() - 9600..]), Some(7));
    // Not steeper than the higher tone alone.
    let honest = steepest(&x[x.len() - 9600..]);
    assert!(steepest(&x) < 1.15 * honest, "{} against {honest}", steepest(&x));

    // What belongs to a voice that is still loading does not touch the one that speaks.
    r.knobs.hold(true);
    r.send(SetQuality(Some(vc_voice::Quality::Fastest)));
    r.send(Choose(voice(6)));
    r.send(SetCharacter(Some(vc_core::chain::Character { id: "robot".into(), amount: 1.0 })));
    r.send(SetShape(vc_core::chain::Shape { brightness: 1.0, ..Default::default() }));
    r.run(0.3);
    r.forget();
    r.run(0.5);
    let x = r.others();
    let pure = amplitude(&x, ToneStudio::tone(7)) / (level::rms(&x) as f64 * 2f64.sqrt());
    assert!(pure > 0.99, "{pure}");
    r.knobs.hold(false);
    r.send(ResetTuning);
    r.until("arrived", |s| s.live.voice == Some(voice(6)));

    // Trying one after the other quickly ends with the last one, and engines are used again.
    let built = r.knobs.built.load(Relaxed);
    for i in [1, 2, 4, 5, 6, 8] {
        r.send(Choose(voice(i)));
        r.run(0.06);
    }
    r.until("the last one", |s| s.live.voice == Some(voice(8)) && s.live.loading.is_none());
    r.run(0.4);
    r.forget();
    r.run(0.5);
    assert_eq!(who(&r.others()), Some(8));
    assert!(r.knobs.built.load(Relaxed) <= built + 2, "{} engines built", r.knobs.built.load(Relaxed) - built);
    assert_eq!(r.state().library.recents[0], voice(8));
}

#[test]
fn a_voice_that_cannot_load_changes_nothing() {
    let mut r = Rig::new();
    r.say(hum(60));
    r.go_live(3);
    r.knobs.fail.store(true, Relaxed);
    // The spare engine may still serve one change; a new quality needs a new engine.
    r.send(SetQuality(Some(vc_voice::Quality::Fastest)));
    r.until("reported", |s| s.notices.iter().any(|n| matches!(n.problem, Problem::ModelDamaged(_))));
    r.forget();
    r.run(1.0);
    assert_eq!(who(&r.others()), Some(3));
    let s = r.state();
    assert_eq!((s.live.voice.clone(), s.live.silent, s.live.loading.clone()), (Some(voice(3)), None, None));
    assert!(matches!(s.notices[0].problem.fix(), (_, Fix::App(AppAction::Reinstall))));
    r.knobs.fail.store(false, Relaxed);
    r.send(Choose(voice(4)));
    r.until("recovered", |s| s.live.voice == Some(voice(4)));
    assert!(r.notice(|p| matches!(p, Problem::ModelDamaged(_))).is_none());
}

/// Without a voice others hear nothing, and the app says what to do.
#[test]
fn no_voice_is_silence() {
    let mut r = Rig::new();
    r.say(hum(60));
    r.send(Power(true));
    r.run(1.0);
    assert!(r.others().iter().all(|v| *v == 0.0));
    assert_eq!(r.state().live.silent, Some(Silent::NoVoice));
    assert!(matches!(r.notice(|p| *p == Problem::NoVoice).unwrap().fix(), (_, Fix::App(AppAction::ShowVoices))));
    assert_eq!(r.state().strip[1], Light::Red);
    r.go_live(2);
    assert!(r.notice(|p| *p == Problem::NoVoice).is_none());
}

/// A crash inside the engine: silence, a notice, a new engine by itself.
#[test]
fn a_crashed_engine_is_replaced() {
    let mut r = Rig::new();
    r.say(hum(60));
    r.go_live(3);
    r.forget();
    r.knobs.panic.store(true, Relaxed);
    r.run(0.1);
    r.until("back", |s| s.live.voice == Some(voice(3)) && s.live.silent.is_none());
    r.run(0.5);
    let x = r.others();
    assert_eq!(who(&x[x.len() - 9600..]), Some(3));
    assert!(longest_silence(&x) < 1.0);
    assert!(steepest(&x) < 0.05, "{}", steepest(&x));

    // One that crashes again and again is left alone until the user asks.
    for _ in 0..3 {
        r.knobs.panic.store(true, Relaxed);
        r.run(1.0);
    }
    let s = r.state();
    assert_eq!((s.live.silent, s.strip[1]), (Some(Silent::Fault), Light::Red));
    r.fix(|p| *p == Problem::EngineCrashed);
    r.knobs.panic.store(false, Relaxed);
    r.until("asked for", |s| s.live.silent.is_none());
}

/// Hardware whose audio worker can die, and that can be missing altogether.
struct Fragile {
    sim: vc_audio::sim::SimBackend,
    dead: Arc<AtomicBool>,
    missing: Arc<AtomicBool>,
}

struct FragileWorker(Box<dyn Worker>, Arc<AtomicBool>);

impl Worker for FragileWorker {
    fn waker(&self) -> Waker {
        self.0.waker()
    }
    fn failed(&self) -> bool {
        self.1.load(Relaxed)
    }
}

impl Backend for Fragile {
    fn now(&self) -> f64 {
        self.sim.now()
    }
    fn sleep(&self, d: std::time::Duration) {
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
    fn open_input(&self, cfg: &StreamConfig, make: MakeInput<'_>) -> Result<Box<dyn Stream>> {
        self.sim.open_input(cfg, make)
    }
    fn open_output(&self, cfg: &StreamConfig, make: MakeOutput<'_>) -> Result<Box<dyn Stream>> {
        self.sim.open_output(cfg, make)
    }
    fn spawn_worker(&self, name: &str, period: f64, work: Box<dyn Work>) -> Result<Box<dyn Worker>> {
        if self.missing.load(Relaxed) {
            return Err(AudioError::Os("audio service", -1));
        }
        self.dead.store(false, Relaxed);
        Ok(Box::new(FragileWorker(self.sim.spawn_worker(name, period, work)?, self.dead.clone())))
    }
    fn events(&self) -> Result<std::sync::mpsc::Receiver<DeviceEvent>> {
        self.sim.events()
    }
}

/// The audio thread itself dies, or the system's audio is not there when the app starts.
#[test]
fn the_audio_thread_is_replaced() {
    let (dead, missing) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(true)));
    let studio = ToneStudio::default();
    let knobs = studio.knobs.clone();
    let (d, m) = (dead.clone(), missing.clone());
    let mut r = Rig::on(Arc::new(Scratch::new("fragile")), Arc::new(studio), knobs, |sim| Arc::new(Fragile { sim, dead: d, missing: m }));
    r.sim.plug(sink());
    r.sim.plug(output(PHONES));
    r.say(hum(60));
    r.send(Choose(voice(3)));
    r.send(Power(true));
    r.run(0.1);
    assert!(!r.state().live.on && r.notice(|p| matches!(p, Problem::OutputFailed(_))).is_some());
    missing.store(false, Relaxed);
    r.fix(|p| matches!(p, Problem::OutputFailed(_)));
    r.until("tried again", |s| s.live.silent.is_none() && s.live.voice.is_some());

    r.send(Record(true));
    r.run(1.0);
    dead.store(true, Relaxed);
    r.run(0.1);
    r.until("a new thread", |s| s.live.silent.is_none() && s.live.voice == Some(voice(3)));
    r.run(1.0);
    r.forget();
    r.run(0.5);
    assert_eq!(who(&r.others()), Some(3));
    r.send(Record(false));
    r.until("the recording goes on", |s| s.takes.first().is_some_and(|t| t.seconds > 2.0));
}

/// The computer cannot keep up with small blocks: the block grows by one step, the user is told, and
/// may go back.
#[test]
fn overload_raises_the_block_size() {
    let mut r = Rig::new();
    r.say(hum(90));
    r.go_live(3);
    let before = r.state().live.delay_ms.unwrap();
    // Every hop costs 11 ms of its 10 with the usual block, and 4 ms with a larger one.
    let knobs = r.knobs.clone();
    let heavy = Arc::new(AtomicBool::new(true));
    let h = heavy.clone();
    r.sim.set_cost(Box::new(move |_| if h.load(Relaxed) && knobs.block.load(Relaxed) <= 1920 { 0.0115 } else { 0.004 }));
    r.until("larger block", |s| s.live.step == 1 && s.live.loading.is_none() && s.live.voice.is_some());
    assert!(r.notice(|p| *p == Problem::Overloaded).is_some());
    r.run(3.0);
    r.forget();
    r.run(2.0);
    let (x, s) = (r.others(), r.state());
    assert_eq!((who(&x), s.live.step), (Some(3), 1));
    assert!(longest_silence(&x) < 0.002, "no dropouts any more");
    let after = s.live.delay_ms.unwrap();
    assert!(after > before + 30, "{before} -> {after} ms");

    heavy.store(false, Relaxed);
    r.send(LessDelay);
    r.until("small block again", |s| s.live.step == 0 && s.live.loading.is_none());
    r.run(5.0);
    assert_eq!(r.state().live.step, 0);
    assert!(r.notice(|p| *p == Problem::Overloaded).is_none());

    // Too heavy at any size: say so instead of trying for ever.
    r.sim.set_cost(Box::new(|_| 0.0115));
    r.until("no larger one", |s| s.notices.iter().any(|n| matches!(n.problem, Problem::TooSlow { .. })));
    assert_eq!(r.state().live.step, 2);
}

// ---- microphone ---------------------------------------------------------------------------------

#[test]
fn microphone_permission() {
    let mut r = Rig::new();
    r.say(hum(60));
    r.allow_microphone(Permission::NotAsked);
    r.send(Choose(voice(1)));
    r.send(Power(true));
    r.run(0.5);
    assert!(matches!(r.notice(|p| *p == Problem::MicNotAsked).unwrap().fix(), (_, Fix::App(AppAction::AskForMicrophone))));
    assert_eq!((r.state().live.silent, r.state().strip[0]), (Some(Silent::NoMicrophone), Light::Red));
    r.allow_microphone(Permission::Denied);
    r.send(Power(true));
    r.run(0.5);
    assert!(matches!(r.notice(|p| *p == Problem::MicDenied).unwrap().fix(), (_, Fix::App(AppAction::OpenMicrophoneSettings))));
    // Granted in the system's settings: goes on without another click.
    r.allow_microphone(Permission::Granted);
    r.until("live", |s| s.live.silent.is_none());
    assert_eq!(r.state().strip[0], Light::Green);
}

/// macOS answers a missing permission with zeros. That must not look like a working microphone.
#[test]
fn a_dead_microphone_is_not_green() {
    let mut r = Rig::new();
    r.dead.store(true, Relaxed);
    r.send(Choose(voice(1)));
    r.send(Power(true));
    r.run(1.2);
    assert!(r.notice(|p| matches!(p, Problem::MicDead(_))).is_none(), "wait 1.5 s before saying so");
    r.run(1.0);
    assert_eq!(r.notice(|p| matches!(p, Problem::MicDead(_))), Some(Problem::MicDead(MIC.into())));
    assert_eq!((r.state().strip[0], r.state().live.silent), (Light::Red, Some(Silent::DeadMicrophone)));
    r.dead.store(false, Relaxed);
    r.run(0.5);
    assert_eq!(r.state().strip[0], Light::Green, "solved by itself");
}

/// The chosen microphone is pulled out: the default one steps in, and the chosen one comes back.
#[test]
fn a_microphone_comes_and_goes() {
    let mut r = Rig::new();
    let usb = || SimDevice::new("USB Mic", Direction::Input, 44_100.0);
    r.sim.plug(usb());
    r.connect("USB Mic");
    r.say(hum(90));
    r.send(Microphone(device("USB Mic")));
    r.go_live(3);
    assert_eq!(r.state().devices.microphone_now.as_deref(), Some("USB Mic"));
    r.sim.unplug("USB Mic");
    r.until("stand-in", |s| s.devices.microphone_now.as_deref() == Some(MIC) && s.live.silent.is_none());
    assert_eq!(r.notice(|p| matches!(p, Problem::MicLost { .. })), Some(Problem::MicLost { name: "USB Mic".into(), using: Some(MIC.into()) }));
    assert_eq!(r.state().strip[0], Light::Amber);
    r.run(0.5);
    r.forget();
    r.run(0.5);
    assert_eq!(who(&r.others()), Some(3));

    r.sim.plug(usb());
    r.until("back", |s| s.devices.microphone_now.as_deref() == Some("USB Mic") && s.live.silent.is_none());
    r.run(0.1);
    assert!(r.notice(|p| matches!(p, Problem::MicLost { .. })).is_none());

    // Without any microphone: silence, red, and on again by itself.
    r.sim.unplug("USB Mic");
    r.sim.unplug(MIC);
    r.until("none", |s| s.live.silent == Some(Silent::NoMicrophone));
    r.until("said", |s| s.strip[0] == Light::Red);
    r.sim.plug(SimDevice::new(MIC, Direction::Input, 48_000.0));
    r.until("again", |s| s.live.silent.is_none());
}

#[test]
fn our_own_microphone_is_refused() {
    let mut r = Rig::new();
    let mut own = SimDevice::new(OWN_MIC, Direction::Input, 48_000.0);
    own.info.transport = Transport::Virtual;
    r.sim.plug(own);
    r.run(0.1);
    assert!(r.state().devices.inputs.iter().all(|d| d.uid != OWN_MIC), "not even offered");
    r.send(Microphone(device(OWN_MIC)));
    r.run(0.1);
    assert!(r.notice(|p| *p == Problem::MicIsOurs).is_some());
    assert_eq!(r.state().devices.microphone, Choice::System);
}

#[test]
fn a_bluetooth_microphone_is_discouraged() {
    let mut r = Rig::new();
    let mut pods = SimDevice::new("AirPods", Direction::Input, 24_000.0);
    pods.info.transport = Transport::Bluetooth;
    r.sim.plug(pods);
    r.connect("AirPods");
    r.send(Microphone(device("AirPods")));
    r.go_live(1);
    assert_eq!(r.notice(|p| matches!(p, Problem::BluetoothMic { .. })), Some(Problem::BluetoothMic { name: "AirPods".into(), better: Some(device(MIC)) }));
    r.fix(|p| matches!(p, Problem::BluetoothMic { .. }));
    r.until("switched", |s| s.devices.microphone_now.as_deref() == Some(MIC));
    assert!(r.notice(|p| matches!(p, Problem::BluetoothMic { .. })).is_none());
}

// ---- virtual microphone ---------------------------------------------------------------------------

/// From nothing installed to an app that listens. The rest works all the time.
#[test]
fn installing_the_virtual_microphone() {
    let mut r = Rig::bare(Arc::new(Scratch::new("setup")), ToneStudio::default());
    r.sim.plug(output(PHONES));
    r.say(speech(140.0, 90.0, 0.3, 1));
    r.send(Choose(voice(1)));
    r.send(HearMyself { on: true, anyway: false });
    r.send(Power(true));
    r.until("hearing works", |s| s.live.hear == Hear::Late);
    let s = r.state();
    assert_eq!((s.setup.clone(), s.live.silent, s.strip[2]), (MicSetup::Missing, Some(Silent::NoVirtualMic), Light::Red));
    assert!(matches!(r.notice(|p| *p == Problem::NoVirtualMic).unwrap().fix(), (_, Fix::App(AppAction::InstallVirtualMic))));

    let step = |r: &mut Rig, x| {
        r.send(Tell(Fact::Install(x)));
        r.run(0.04);
        r.state()
    };
    assert_eq!(step(&mut r, InstallStep::Started).setup, MicSetup::Installing);
    assert_eq!(step(&mut r, InstallStep::Cancelled).setup, MicSetup::Cancelled);
    assert_eq!(step(&mut r, InstallStep::Failed("No password.".into())).setup, MicSetup::Failed("No password.".into()));
    assert!(r.notice(|p| matches!(p, Problem::InstallFailed(_))).is_some());
    assert_eq!(step(&mut r, InstallStep::Finished).setup, MicSetup::NotLoaded);
    assert!(matches!(r.notice(|p| *p == Problem::NotLoaded).unwrap().fix(), (_, Fix::App(AppAction::RestartAudio))));

    r.sim.plug(sink());
    r.until("ready", |s| matches!(s.setup, MicSetup::Ready { .. }) && s.live.silent.is_none());
    assert_eq!(r.state().strip[2], Light::Green);
    r.send(Tell(Fact::Heard(false)));
    r.run(0.04);
    let p = r.notice(|p| matches!(p, Problem::NobodyListens { .. })).unwrap();
    assert!(p.detail().contains("Voice Changer Mic") && matches!(p.fix(), (_, Fix::App(AppAction::ShowAppGuide))));
    r.send(Tell(Fact::Heard(true)));
    r.run(0.04);
    assert_eq!((r.state().strip[2], r.notice(|p| matches!(p, Problem::NobodyListens { .. }))), (Light::Green, None));
    r.forget();
    r.run(0.5);
    assert_eq!(who(&r.others()), Some(1));

    r.send(Tell(Fact::Driver { installed: Some(1), bundled: 2 }));
    r.run(0.04);
    assert!(r.notice(|p| *p == Problem::Outdated).is_some());
    assert_eq!(r.state().live.silent, None, "an old one still works");
}

/// Without rights to install ours, a cable that is already there will do.
#[test]
fn another_cable_can_carry_the_voice() {
    let mut r = Rig::bare(Arc::new(Scratch::new("cable")), ToneStudio::default());
    let mut hole = output("BlackHole 2ch");
    hole.info.transport = Transport::Virtual;
    r.sim.plug(output(PHONES));
    r.sim.plug(hole);
    let heard = Arc::new(std::sync::Mutex::new(Vec::new()));
    let h = heard.clone();
    r.sim.listen("BlackHole 2ch", Box::new(move |p| h.lock().unwrap().extend_from_slice(p.samples)));
    r.say(hum(60));
    r.send(Choose(voice(6)));
    r.send(Power(true));
    r.run(0.3);
    assert!(matches!(r.state().setup, MicSetup::Other { .. }));
    r.fix(|p| matches!(p, Problem::OtherCable { .. }));
    r.until("carried", |s| s.live.silent.is_none());
    assert_eq!(r.state().setup, MicSetup::Ready { name: "BlackHole 2ch".into(), heard: None });
    heard.lock().unwrap().clear();
    r.run(0.5);
    assert_eq!(who(&heard.lock().unwrap()), Some(6));
}

#[test]
fn everything_going_into_the_cable_is_noticed() {
    let mut r = Rig::new();
    r.sim.set_cables(vec![Cable { sink: VIRTUAL_SINK_UID.into(), mic: OWN_MIC.into(), name: "CABLE Output".into(), known: true }]);
    r.sim.set_default(Direction::Output, VIRTUAL_SINK_UID);
    r.go_live(1);
    let p = r.notice(|p| matches!(p, Problem::CableIsDefaultOutput(_))).unwrap();
    assert!(matches!(p.fix(), (_, Fix::App(AppAction::OpenSoundSettings))));
}

// ---- hearing oneself --------------------------------------------------------------------------------

#[test]
fn hearing_myself_needs_headphones() {
    let mut r = Rig::new();
    r.say(speech(140.0, 90.0, 0.3, 1));
    r.sim.set_default(Direction::Output, SPEAKERS);
    r.go_live(3);
    r.send(HearMyself { on: true, anyway: false });
    r.run(1.0);
    assert_eq!(r.state().live.hear, Hear::Blocked(Blocked::Speakers(SPEAKERS.into())));
    assert!(r.speakers().iter().all(|v| *v == 0.0));
    assert!(r.notice(|p| matches!(p, Problem::HearNeedsHeadphones { .. })).is_some());

    // Plugging headphones in is all it takes.
    r.sim.set_default(Direction::Output, PHONES);
    r.until("heard", |s| s.live.hear == Hear::Late);
    assert!((50..120).contains(&r.state().live.hear_ms.unwrap()), "{:?}", r.state().live.hear_ms);
    r.run(0.3);
    r.forget();
    r.run(0.5);
    assert_eq!((who(&r.phones()), who(&r.others())), (Some(3), Some(3)));

    // They disappear: the speakers stay silent, others hear no difference.
    r.forget();
    r.sim.unplug(PHONES);
    r.run(1.5);
    assert!(matches!(r.state().live.hear, Hear::Blocked(Blocked::Speakers(_))), "{:?}", r.state().live.hear);
    assert!(r.notice(|p| matches!(p, Problem::HeadphonesLost(_))).is_some());
    let loud = r.speakers().iter().fold(0.0f32, |m, v| m.max(v.abs()));
    assert_eq!(loud, 0.0);
    assert!(longest_silence(&r.others()) < 0.002);
    r.sim.plug(output(PHONES));
    r.sim.set_default(Direction::Output, PHONES);
    r.until("heard again", |s| s.live.hear == Hear::Late);
    assert!(r.notice(|p| matches!(p, Problem::HeadphonesLost(_))).is_none());

    // The user may know better.
    r.sim.set_default(Direction::Output, SPEAKERS);
    r.run(0.5);
    r.send(HearMyself { on: true, anyway: true });
    r.until("on purpose", |s| s.live.hear == Hear::Late);
    r.send(HearMyself { on: false, anyway: false });
    r.run(0.1);
    r.send(HearMyself { on: true, anyway: false });
    r.run(0.1);
    r.fix(|p| matches!(p, Problem::HearNeedsHeadphones { .. }));
    r.until("they are headphones", |s| s.live.hear == Hear::Late);
}

/// Far too late to speak with: refused, with a better idea.
#[test]
fn hearing_myself_too_late_is_refused() {
    let studio = ToneStudio { block: 4800, latency: 2400, ..Default::default() };
    let mut r = Rig::bare(Arc::new(Scratch::new("late")), studio);
    r.sim.plug(sink());
    r.sim.plug(output(PHONES));
    r.say(speech(140.0, 60.0, 0.3, 1));
    r.go_live(1);
    r.forget();
    r.send(HearMyself { on: true, anyway: false });
    let s = r.until("refused", |s| matches!(s.live.hear, Hear::Blocked(Blocked::TooLate(_))));
    assert!(r.phones().iter().all(|v| *v == 0.0), "nothing was audible while measuring");
    assert!(matches!(s.live.hear, Hear::Blocked(Blocked::TooLate(ms)) if ms > 120));
    let p = r.notice(|p| matches!(p, Problem::HearTooLate { .. })).unwrap();
    assert!(matches!(p.fix(), (_, Fix::Do(c)) if *c == Record(true)));
    r.send(HearMyself { on: true, anyway: true });
    r.until("on purpose", |s| s.live.hear == Hear::Late);
}

/// Comparing is for the headphones only.
#[test]
fn comparing_never_reaches_others() {
    let mut r = Rig::new();
    r.marker.store(true, Relaxed);
    r.say(speech(140.0, 60.0, 0.2, 1));
    r.send(HearMyself { on: true, anyway: false });
    r.go_live(2);
    r.until("heard", |s| s.live.hear == Hear::Late);
    r.send(Compare(true));
    r.run(0.5);
    r.forget();
    r.run(1.0);
    assert!(leak(&r.phones()) > 0.02, "the user hears the original");
    let x = r.others();
    assert_eq!(who(&x), Some(2));
    assert!(leak(&x) < 2e-3, "{}", leak(&x));
}

// ---- other rules --------------------------------------------------------------------------------------

#[test]
fn speaking_as_me_is_explicit_and_ends_with_the_power() {
    let mut r = Rig::new();
    r.marker.store(true, Relaxed);
    r.send(SpeakAsMe(true));
    r.run(0.1);
    assert!(!r.state().live.as_me, "only while live");
    r.go_live(2);
    r.send(EnableHotkeys(true));
    r.send(Hotkey { action: HotAction::SpeakAsMe, pressed: true });
    r.run(0.4);
    r.forget();
    r.run(0.4);
    assert!(r.state().live.as_me);
    assert!(leak(&r.others()) > 0.03);
    r.send(Hotkey { action: HotAction::SpeakAsMe, pressed: false });
    r.run(0.4);
    r.forget();
    r.run(0.4);
    assert!(!r.state().live.as_me);
    assert!(leak(&r.others()) < 2e-3);
    r.send(SpeakAsMe(true));
    r.run(0.1);
    r.send(Power(false));
    r.send(Power(true));
    r.run(0.1);
    assert!(!r.state().live.as_me);
}

/// The snapshot changes only when something is different, and every change wakes the interface.
#[test]
fn a_quiet_app_publishes_nothing() {
    let mut r = Rig::new();
    r.say(speech(140.0, 90.0, 0.3, 1));
    r.go_live(3);
    r.run(5.0);
    let (before, wakes) = (r.state(), r.wakes.load(Relaxed));
    r.run(5.0);
    let after = r.state();
    assert!(after.revision - before.revision <= 5, "{} changes in five steady seconds", after.revision - before.revision);
    assert_eq!((after.revision - before.revision) as usize, r.wakes.load(Relaxed) - wakes);
    r.send(Offset(2.0));
    r.run(0.02);
    assert_eq!(r.state().sound.as_ref().unwrap().tuning.offset, 2.0);
}

/// The match follows the user's measured pitch; the slider is an offset on top.
#[test]
fn pitch_matches_itself() {
    let mut r = Rig::new();
    r.say(speech(112.0, 60.0, 0.3, 1));
    r.go_live(7); // 190 Hz
    r.send(Offset(-1.0));
    let s = r.until("measured", |s| s.own_pitch.is_some() && s.shift.is_some());
    let (own, shift) = (s.own_pitch.unwrap().median, s.shift.unwrap());
    assert!((own / 114.0 - 1.0).abs() < 0.04, "{own} Hz");
    assert!((shift.auto - 12.0 * (190.0 / own).log2()).abs() < 1e-3);
    r.run(0.1);
    let shift = r.state().shift.unwrap();
    assert!((shift.total - (shift.auto - 1.0)).abs() < 1e-6 && !shift.far, "{shift:?}");
    // The nearest voice is the best match.
    assert_eq!(r.state().library.shown[0], voice(2));
}

/// Characters come with a fitting voice, their amount can be dragged, and nothing of it clicks.
#[test]
fn characters() {
    let mut r = Rig::new();
    r.say(hum(90));
    r.go_live(3);
    r.run(3.0);
    let list = r.state().characters.clone();
    assert!(list.len() >= 5 && list.iter().all(|c| c.voice.is_some()), "{list:?}");
    r.forget();
    r.run(0.5);
    let honest = steepest(&r.others());
    // The gentlest one: loud effects have steep waves of their own.
    let c = list.iter().find(|c| c.id == "android").unwrap();
    r.send(UseCharacter(c.id.clone()));
    let v = c.voice.clone().unwrap();
    r.until("in character", |s| s.live.voice == Some(v.clone()) && s.live.loading.is_none());
    for k in 0..30 {
        r.send(SetCharacter(Some(vc_core::chain::Character { id: c.id.clone(), amount: 1.0 - k as f32 / 30.0 })));
        r.run(0.02);
    }
    r.send(SetCharacter(None));
    r.run(1.0);
    let x = r.others();
    assert!(longest_silence(&x) < 0.01, "{}", longest_silence(&x));
    assert!(steepest(&x) < 3.0 * honest, "{} against {honest}", steepest(&x));
    let delay = r.state().live.delay_ms.unwrap();
    r.send(SetShape(vc_core::chain::Shape { size: 0.5, ..Default::default() }));
    r.run(1.0);
    let slower = r.state().live.delay_ms.unwrap() - delay;
    assert!((8..12).contains(&slower), "the shape's own delay is in the number: {slower} ms");
}

/// Noise removal is on for a new user, can be changed while speaking, and its delay is in the number.
/// The level found for a microphone is there again at the next start.
#[test]
fn clean_up() {
    let dir = Arc::new(Scratch::new("clean"));
    let mut r = Rig::bare(dir.clone(), ToneStudio::default());
    assert_eq!(r.state().cleanup, vc_core::State::default().cleanup);
    r.sim.plug(sink());
    // A quiet microphone.
    r.say(speech(140.0, 90.0, 0.03, 1));
    let first_second = |r: &mut Rig| {
        r.go_live(3);
        r.forget();
        r.run(1.0);
        level::db(level::rms(&r.others()))
    };
    let unknown = first_second(&mut r);
    let delay = r.state().live.delay_ms.unwrap();
    r.send(SetCleanup(Cleanup::Normal));
    r.run(1.0);
    r.settle();
    r.run(1.0);
    let more = r.state().live.delay_ms.unwrap() - delay;
    assert!((28..=32).contains(&more), "{more} ms");
    assert!(steepest(&r.others()) < 0.05);
    r.run(10.0);
    r.manual.quit();
    let settings = std::fs::read_to_string(dir.path().join("settings.json")).unwrap();
    let found: f64 = settings.split(&format!("\"{MIC}\": ")).nth(1).unwrap().split([',', '\n', '}']).next().unwrap().trim().parse().unwrap();
    assert!((6.0..30.0).contains(&found), "{found} dB");

    let mut r = Rig::bare(dir, ToneStudio::default());
    r.sim.plug(sink());
    r.say(speech(140.0, 90.0, 0.03, 1));
    let known = first_second(&mut r);
    assert!(known > unknown + 6.0, "the first second is {unknown} dB loud the first time, {known} dB the next");
}

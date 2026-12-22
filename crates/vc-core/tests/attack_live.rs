//! Attacks on the live path. Nearly every test here failed once.

mod common;

use common::*;
use std::sync::{Arc, atomic::Ordering::*};
use vc_audio::{sim::SimDevice, *};
use vc_core::{
    Command::*, Problem,
    codec::{self, Format},
    keys::{Binding, Chord, HotAction, HotMode},
    level,
    state::{Blocked, Choice, Hear, Light, Progress, Side, Silent},
    testing::speech,
};
use vc_voice::Quality;

fn device(uid: &str) -> Choice {
    Choice::Device { uid: uid.into(), name: uid.into() }
}

/// A virtual cable as on Windows: its playback end is an ordinary output that anybody can choose.
fn cable(r: &Rig, name: &str) -> (Cable, Tape) {
    let mut d = output(name);
    d.info.transport = Transport::Virtual;
    r.sim.plug(d);
    (Cable { sink: name.into(), mic: format!("{name} mic"), name: format!("{name} mic"), known: true }, r.tape(name))
}

fn pad(r: &mut Rig, hz: f64, seconds: usize) {
    let tone: Vec<f32> = (0..48_000 * seconds).map(|i| (0.2 * (std::f64::consts::TAU * hz * i as f64 / 48_000.0).sin()) as f32).collect();
    codec::write(&r.data("pad.wav"), &tone, Format::Wav, false).unwrap();
    r.send(AddPad(r.data("pad.wav")));
    r.settle();
}

// ---- the real voice ---------------------------------------------------------------------------------

/// The audio thread dies and cannot be replaced while "speak as me" is on. That switches the power off,
/// and the next start must not begin with the real voice.
#[test]
fn losing_the_audio_system_ends_speaking_as_me() {
    let (mut r, f) = Rig::fragile(false);
    r.marker.store(true, Relaxed);
    r.go_live(2);
    r.send(SpeakAsMe(true));
    r.run(0.3);
    f.missing.store(true, Relaxed);
    f.dead.store(true, Relaxed);
    r.run(0.3);
    let l = &r.state().live;
    assert!(!l.on && !l.as_me, "{l:?}");
    assert_eq!((l.silent, l.delay_ms, l.voice.clone()), (None, None, None), "nothing runs, and nothing is claimed to");
    f.missing.store(false, Relaxed);
    r.forget();
    r.send(Power(true));
    r.until("live again", |s| s.live.silent.is_none() && s.live.on);
    r.run(1.0);
    let found = leak(&r.others());
    assert!(found < 1e-3, "the real voice left at {found}");
}

/// A shortcut that is held to speak as oneself ends when it is changed or switched off: the system may
/// never report the key as released.
#[test]
fn a_held_shortcut_never_gets_stuck() {
    let press = Binding { chord: Chord::parse("F7").unwrap(), action: HotAction::SpeakAsMe, mode: HotMode::Press };
    for change in [EnableHotkeys(false), Unbind(HotAction::SpeakAsMe), Bind(press)] {
        let mut r = Rig::new();
        r.marker.store(true, Relaxed);
        r.go_live(2);
        r.send(EnableHotkeys(true));
        r.send(Hotkey { action: HotAction::SpeakAsMe, pressed: true });
        r.run(0.2);
        assert!(r.state().live.as_me);
        r.send(change.clone());
        r.run(0.4);
        r.forget();
        r.run(0.5);
        assert!(!r.state().live.as_me && leak(&r.others()) < 1e-3, "after {change:?}");
    }
}

/// Windows makes a new virtual cable the default output. Playing one's own recording must not send
/// it into the call.
#[test]
fn takes_are_never_played_into_the_virtual_microphone() {
    let mut r = Rig::new();
    let (c, heard) = cable(&r, "CABLE Input");
    r.sim.set_cables(vec![c]);
    r.marker.store(true, Relaxed);
    r.say(speech(140.0, 30.0, 0.2, 1));
    r.go_live(3);
    r.send(Record(true));
    r.run(3.0);
    r.send(Record(false));
    let id = r.until("stored", |s| s.takes.len() == 1).takes[0].id.clone();
    r.send(Power(false));
    r.run(0.5);
    r.sim.set_default(Direction::Output, "CABLE Input");
    r.run(0.5);
    heard.lock().unwrap().clear();
    r.send(Play(id, Side::Original));
    r.run(0.1);
    r.settle();
    r.run(1.0);
    assert!(heard.lock().unwrap().iter().all(|v| *v == 0.0), "others heard the recording");
    assert!(r.notice(|p| matches!(p, Problem::CannotDo(_))).is_some(), "and the user is told why it is quiet");
    assert!(!r.state().player.playing);
}

/// Two cables, and the one that is not in use is the default output: hearing oneself, even on purpose
/// and while comparing, does not go there.
#[test]
fn hearing_myself_never_goes_into_a_cable() {
    let mut r = Rig::new();
    let ((a, _), (b, heard)) = (cable(&r, "CABLE-A Input"), cable(&r, "CABLE-B Input"));
    r.sim.set_cables(vec![a, b]);
    r.sim.set_default(Direction::Output, "CABLE-B Input");
    r.marker.store(true, Relaxed);
    r.go_live(3);
    r.send(HearMyself { on: true, anyway: true });
    r.send(Compare(true));
    r.run(2.0);
    let found = leak(&heard.lock().unwrap());
    assert!(found < 1e-3, "the real voice went into the other cable at {found}");
    assert_eq!(r.state().live.hear, Hear::Blocked(Blocked::NoDevice));
}

/// "Anyway" was about one device. Another one that others can hear needs another decision.
#[test]
fn hearing_myself_anyway_ends_with_the_device() {
    let mut r = Rig::new();
    r.sim.plug(output("Studio Monitors"));
    r.sim.set_default(Direction::Output, "Studio Monitors");
    r.say(speech(140.0, 60.0, 0.3, 1));
    r.go_live(3);
    r.send(HearMyself { on: true, anyway: true });
    r.until("heard", |s| s.live.hear == Hear::Late);
    r.forget();
    r.sim.set_default(Direction::Output, SPEAKERS);
    r.run(2.0);
    assert_eq!(r.state().live.hear, Hear::Blocked(Blocked::Speakers(SPEAKERS.into())));
    assert!(r.speakers().iter().all(|v| *v == 0.0));
}

// ---- the audio thread is replaced ---------------------------------------------------------------------

/// The new audio thread uses the devices the user chose, and an app that is switched off stays unheard.
#[test]
fn a_new_audio_thread_keeps_the_devices() {
    let (mut r, f) = Rig::fragile(false);
    r.sim.plug(SimDevice::new("USB Mic", Direction::Input, 48_000.0));
    r.connect("USB Mic");
    r.say(hum(60));
    r.send(Microphone(device("USB Mic")));
    r.go_live(3);
    f.dead.store(true, Relaxed);
    r.run(0.1);
    r.until("a new thread", |s| s.live.silent.is_none() && s.live.voice == Some(voice(3)));
    r.run(0.5);
    assert_eq!(r.state().devices.microphone_now.as_deref(), Some("USB Mic"));

    // Recording needs the microphone, not the others.
    r.send(Record(true));
    r.send(Power(false));
    r.run(0.5);
    r.forget();
    f.dead.store(true, Relaxed);
    r.run(2.0);
    let x = r.others();
    assert!(x.iter().all(|v| *v == 0.0), "switched off, but others heard {:?}", who(&x));
}

/// Pads that played when the audio thread died are not shown as playing for ever.
#[test]
fn pads_end_with_the_audio_thread() {
    let (mut r, f) = Rig::fragile(false);
    pad(&mut r, 1950.0, 2);
    r.go_live(3);
    r.send(PlayPad(1));
    r.run(0.3);
    assert!(r.state().board.pads[0].playing);
    f.dead.store(true, Relaxed);
    r.run(0.1);
    r.until("a new thread", |s| s.live.silent.is_none() && s.live.voice.is_some());
    r.run(4.0);
    assert!(!r.state().board.pads[0].playing);
}

/// Without a microphone nothing flows to others. A pad pressed then must not burst out minutes later,
/// when the microphone is back.
#[test]
fn pads_do_not_wait_for_the_microphone() {
    let mut r = Rig::new();
    pad(&mut r, 1950.0, 2);
    r.go_live(3);
    r.sim.unplug(MIC);
    r.run(1.0);
    r.forget();
    r.send(PlayPad(1));
    r.run(1.0);
    assert!(level::rms(&r.phones()) > 0.01, "the user hears it");
    r.run(4.0);
    r.sim.plug(SimDevice::new(MIC, Direction::Input, 48_000.0));
    r.until("back", |s| s.live.silent.is_none());
    r.forget();
    r.run(0.5);
    assert!(amplitude(&r.others(), 1950.0) < 1e-3, "it came out late");
}

// ---- what the state says --------------------------------------------------------------------------------

/// After three failures the core reports a fault, so others must really hear nothing.
#[test]
fn a_reported_fault_is_silence() {
    let mut r = Rig::new();
    r.say(hum(60));
    r.go_live(3);
    for _ in 0..3 {
        r.knobs.not_a_number.store(true, Relaxed);
        r.run(1.0);
    }
    assert_eq!((r.state().live.silent, r.state().live.loading.clone()), (Some(Silent::Fault), None), "nothing is tried until the user asks");
    r.forget();
    r.run(1.0);
    assert_eq!(who(&r.others()), None, "a fault is shown, but others hear a voice");
}

/// "Speak as me" works without a voice. Then others do hear something, and the state must say so.
#[test]
fn speaking_as_me_without_a_voice_is_heard_and_shown() {
    let mut r = Rig::new();
    r.marker.store(true, Relaxed);
    r.send(Power(true));
    r.run(1.0);
    assert_eq!(r.state().live.silent, Some(Silent::NoVoice));
    r.send(SpeakAsMe(true));
    r.run(0.5);
    r.forget();
    r.run(0.5);
    assert!(leak(&r.others()) > 0.03);
    assert_eq!(r.state().live.silent, None, "others hear the real voice, but the state says that they hear nothing");
    r.send(Mute(true));
    r.run(0.2);
    assert_eq!(r.state().live.silent, Some(Silent::Muted));
}

/// Closing a message does not solve the problem: the light stays red.
#[test]
fn lights_do_not_lie_after_a_dismissal() {
    let mut r = Rig::new();
    r.send(Choose(voice(1)));
    r.dead.store(true, Relaxed);
    r.sim.unplug(VIRTUAL_SINK_UID);
    r.send(Power(true));
    // The voice loads on a real thread, which takes its time on a busy computer.
    r.until("the voice is ready", |s| s.strip[1] == Light::Green);
    r.run(2.5);
    assert_eq!(r.state().strip, [Light::Red, Light::Green, Light::Red]);
    for n in r.state().notices.iter() {
        r.send(Dismiss(n.id));
    }
    r.run(0.5);
    let s = r.state();
    assert!(s.notices.is_empty(), "{:?}", s.notices);
    assert_eq!(s.strip, [Light::Red, Light::Green, Light::Red]);
}

/// Our own cable steps in while the chosen one is unplugged, as the setup says.
#[test]
fn a_missing_cable_is_replaced_as_shown() {
    let mut r = Rig::new();
    r.sim.plug(output("BlackHole 2ch"));
    r.run(0.1);
    r.send(UseCable(Some("BlackHole 2ch".into())));
    r.say(hum(60));
    r.go_live(4);
    r.sim.unplug("BlackHole 2ch");
    r.run(2.0);
    r.forget();
    r.run(0.5);
    assert!(matches!(&r.state().setup, vc_core::state::MicSetup::Ready { name, .. } if name == "Voice Changer Mic"));
    assert_eq!((r.state().live.silent, who(&r.others())), (None, Some(4)));
}

/// The number belongs to the running engine.
#[test]
fn load_is_zero_while_nothing_runs() {
    let mut r = Rig::new();
    r.say(hum(20));
    r.knobs.spin_us.store(4000, Relaxed);
    r.go_live(1);
    r.run(2.0);
    let load = r.state().live.load;
    assert!(load >= 8, "4 of 40 ms, but {load} % is shown");
    r.send(Power(false));
    r.run(0.3);
    assert_eq!(r.state().live.load, 0);
}

/// "Try again" after a failed playback or a crash while only recording must not put the user on air.
#[test]
fn trying_again_never_goes_live_by_itself() {
    let (mut r, f) = Rig::fragile(false);
    r.say(hum(90));
    r.send(Choose(voice(3)));
    codec::write(&r.data("talk.wav"), &speech(140.0, 3.0, 0.3, 1), Format::Wav, false).unwrap();
    r.send(AddTake(r.data("talk.wav")));
    let id = r.until("imported", |s| s.takes.len() == 1).takes[0].id.clone();
    let press_all = |r: &mut Rig| {
        for n in r.state().notices.iter() {
            r.send(Fix(n.id));
        }
        r.run(0.3);
        assert!(!r.state().live.on, "a button switched the voice on");
    };
    r.sim.unplug(PHONES);
    r.run(0.2);
    r.send(Play(id, Side::Original));
    r.settle();
    assert!(!r.state().notices.is_empty() && !r.state().player.playing);
    press_all(&mut r);

    r.send(Record(true));
    for _ in 0..3 {
        r.knobs.panic.store(true, Relaxed);
        r.run(1.0);
    }
    assert!(r.notice(|p| *p == Problem::EngineCrashed).is_some());
    press_all(&mut r);
    r.knobs.panic.store(false, Relaxed);
    r.until("the engine is back", |s| s.live.voice == Some(voice(3)));

    // The whole audio system goes: recording ends, and says so.
    f.missing.store(true, Relaxed);
    f.dead.store(true, Relaxed);
    r.run(0.3);
    assert!(r.notice(|p| matches!(p, Problem::OutputFailed(_))).is_some());
    f.missing.store(false, Relaxed);
    press_all(&mut r);
}

/// A quality that cannot be loaded is not shown as the one in use.
#[test]
fn a_quality_that_cannot_load_is_not_shown() {
    let mut r = Rig::new();
    r.say(hum(60));
    r.send(SetQuality(Some(Quality::Balanced)));
    r.go_live(3);
    r.settle();
    r.knobs.fail.store(true, Relaxed);
    r.send(SetQuality(Some(Quality::Best)));
    r.until("reported", |s| s.notices.iter().any(|n| matches!(n.problem, Problem::ModelDamaged(_))));
    r.run(0.5);
    let s = r.state();
    assert_eq!((s.quality.now, s.live.voice.clone(), s.live.loading.clone(), s.live.silent), (Quality::Balanced, Some(voice(3)), None, None));
}

// ---- changes in quick succession ------------------------------------------------------------------------

/// Another voice is on its way, but the user goes back to the one that speaks: the other one is never
/// heard. Tried at every moment of the exchange before.
#[test]
fn going_back_to_the_voice_that_speaks() {
    let mut r = Rig::new();
    r.say(hum(60));
    r.go_live(3);
    for (k, steps) in (0..12).enumerate() {
        let (now, other) = ([8, 3][k % 2], 11);
        r.send(Choose(voice(now)));
        r.until("handed over", |s| s.live.voice == Some(voice(now)));
        r.forget();
        r.send(Choose(voice(other)));
        r.manual.step();
        while r.manual.jobs() > 0 {
            std::thread::sleep(std::time::Duration::from_micros(200));
            r.sim.sleep(std::time::Duration::ZERO);
            r.manual.step();
        }
        if r.state().live.voice == Some(voice(other)) {
            continue; // It was handed over already.
        }
        for _ in 0..steps {
            r.sim.sleep(std::time::Duration::from_millis(20));
        }
        r.send(Choose(voice(now)));
        r.run(1.0);
        let x = r.others();
        let heard = x.as_chunks::<4800>().0.iter().filter(|c| who(*c) == Some(other)).count();
        assert_eq!(heard, 0, "a voice nobody wants any more was heard, going back after {steps} steps");
        assert_eq!((r.state().live.voice.clone(), who(&x[x.len() - 9600..])), (Some(voice(now)), Some(now)));
    }
}

/// An engine crashes in the middle of an exchange. When it is the one that is leaving, nothing is lost.
/// In every case the state says what others hear.
#[test]
fn a_crash_during_an_exchange() {
    let mut survived = 0;
    for steps in 0..8 {
        let mut r = Rig::new();
        r.knobs.rigid.store(true, Relaxed);
        r.say(hum(60));
        r.go_live(3);
        r.run(0.02 * (steps / 4) as f64);
        r.send(Choose(voice(8)));
        r.until("handed over", |s| s.live.voice == Some(voice(8)));
        r.run(0.02 * (steps % 4) as f64);
        r.knobs.panic.store(true, Relaxed);
        r.knobs.fail.store(true, Relaxed);
        r.run(1.0);
        assert!(!r.knobs.panic.load(Relaxed), "it did crash");
        r.forget();
        r.run(0.5);
        let (s, heard) = (r.state(), who(&r.others()));
        match s.live.silent {
            None => assert_eq!((heard, s.live.voice.clone()), (Some(8), Some(voice(8)))),
            Some(why) => assert_eq!(heard, None, "{why:?}, but a voice is heard"),
        }
        survived += s.live.silent.is_none() as usize;
    }
    assert!(survived > 0, "the leaving engine was never hit");
}

/// An engine that changes its voice itself crashes around such a change: silence, then another engine with the voice
/// that was chosen last, and the state says all the time what others hear.
#[test]
fn a_crash_during_a_change_of_voice() {
    for steps in 0..8 {
        let mut r = Rig::new();
        r.say(hum(60));
        r.go_live(3);
        r.run(0.02 * (steps / 4) as f64);
        r.send(Choose(voice(8)));
        r.run(0.02 * (steps % 4) as f64);
        r.knobs.panic.store(true, Relaxed);
        r.run(0.1);
        r.send(Choose(voice(5)));
        r.until("back", |s| s.live.voice == Some(voice(5)) && s.live.silent.is_none() && s.live.loading.is_none());
        r.run(0.5);
        r.forget();
        r.run(0.3);
        assert_eq!(who(&r.others()), Some(5), "after {steps} steps");
    }
}

/// Another quality is on its way when the user picks another voice: the engine that speaks takes it at once, and the
/// next one has it too.
#[test]
fn a_voice_does_not_wait_for_a_quality() {
    let mut r = Rig::new();
    r.say(hum(60));
    r.go_live(3);
    r.settle();
    r.knobs.hold(true);
    r.send(SetQuality(Some(Quality::Fastest)));
    r.run(0.2);
    r.send(Choose(voice(8)));
    r.run(0.4);
    r.forget();
    r.run(0.3);
    assert_eq!((r.state().live.voice.clone(), who(&r.others())), (Some(voice(8)), Some(8)));
    r.knobs.hold(false);
    r.until("exchanged", |s| s.live.loading.is_none());
    r.run(0.5);
    let x = r.others();
    assert_eq!((who(&x[x.len() - 9600..]), longest_silence(&x) < 0.002), (Some(8), true));
}

/// The voice that speaks was deleted, and the next one cannot be loaded: the deleted one is not chosen
/// again.
#[test]
fn a_deleted_voice_is_not_chosen_again() {
    let mut r = Rig::new();
    r.say(hum(60));
    r.send(Blend { parts: vec![(voice(1), 1.0), (voice(2), 1.0)], name: "x".into() });
    let id = r.until("blended", |s| s.library.voices.len() == 13).library.voices[12].info.id.clone();
    r.send(Choose(id.clone()));
    r.send(Power(true));
    r.until("live", |s| s.live.silent.is_none() && s.live.voice.is_some());
    r.settle();
    r.knobs.fail.store(true, Relaxed);
    r.send(SetQuality(Some(Quality::Best)));
    r.send(DeleteVoice(id.clone()));
    r.run(0.5);
    r.settle();
    let s = r.state();
    assert!(s.sound.as_ref().is_some_and(|x| x.voice != id), "{:?}", s.sound);
}

/// The microphone is pulled in the middle of an exchange of voice, quality and clean-up at once.
#[test]
fn unplugged_during_an_exchange() {
    for wait in [0.02, 0.04, 0.06, 0.1, 0.14] {
        let mut r = Rig::new();
        r.marker.store(true, Relaxed);
        r.say(hum(60));
        r.go_live(3);
        r.forget();
        r.send(Choose(voice(8)));
        r.send(SetQuality(Some(Quality::Best)));
        r.send(SetCleanup(vc_core::chain::Cleanup::Pauses));
        r.run(wait);
        r.sim.unplug(MIC);
        r.run(0.3);
        r.send(Choose(voice(5)));
        r.run(0.3);
        r.sim.plug(SimDevice::new(MIC, Direction::Input, 48_000.0));
        r.until("the last voice", |s| s.live.voice == Some(voice(5)) && s.live.loading.is_none() && s.live.silent.is_none());
        r.run(1.0);
        let x = r.others();
        assert!(leak(&x) < 1e-3);
        assert_eq!(who(&x[x.len() - 9600..]), Some(5), "unplugged after {wait} s");
    }
}

// ---- bad input ------------------------------------------------------------------------------------------

/// A driver that delivers garbage for a moment silences the app for that moment, not for good.
#[test]
fn garbage_from_the_microphone_passes() {
    for bad in [f32::NAN, f32::INFINITY, 1e30] {
        let mut r = Rig::new();
        r.go_live(3);
        let from = r.sim.now() + 1.0;
        r.sim.set_signal(MIC, Arc::new(move |t| if (from..from + 0.05).contains(&t) { bad } else { 0.3 * (t * 1256.0).sin() as f32 }));
        r.run(6.0);
        r.forget();
        r.run(0.5);
        let x = r.others();
        assert_eq!(who(&x), Some(3), "after {bad}: peak {}", level::peak(&x));
        r.send(Power(false));
        r.run(1.0);
        r.settle();
        r.manual.quit();
        let settings = std::fs::read_to_string(r.data("settings.json")).unwrap();
        let gain = settings.split(&format!("\"{MIC}\": ")).nth(1).unwrap().split([',', '\n']).next().unwrap().to_owned();
        assert!(gain.trim().parse::<f32>().is_ok_and(|g| g.is_finite()), "after {bad}: the level is remembered as {gain}");
    }
}

/// Numbers from a slider that make no sense do not reach the sound or the settings.
#[test]
fn senseless_numbers_from_the_interface() {
    let mut r = Rig::new();
    pad(&mut r, 1950.0, 2);
    r.say(hum(60));
    r.go_live(3);
    let shape = vc_core::chain::Shape { size: f32::NAN, breath: f32::INFINITY, grit: -3.0, brightness: f32::NAN };
    for c in [
        Offset(f32::NAN), Expression(f32::NAN), SetShape(shape), Seek(f32::NAN),
        SetCharacter(Some(vc_core::chain::Character { id: "robot".into(), amount: f32::NAN })),
        SetVolumes(vc_core::state::Volumes { others: f32::NAN, me: f32::INFINITY, duck_db: f32::NAN }),
        EditPad { id: 1, name: "x".into(), folder: String::new(), volume: f32::NAN, looped: false },
        PlayPad(1),
    ] {
        r.send(c);
        r.run(0.3);
    }
    let s = r.state();
    let t = &s.sound.as_ref().unwrap().tuning;
    assert!(t.offset.is_finite() && t.expression.is_finite() && t.character.as_ref().unwrap().amount.is_finite(), "{t:?}");
    assert!([t.shape.size, t.shape.breath, t.shape.grit, t.shape.brightness].iter().all(|v| (-1.0..=1.0).contains(v)), "{t:?}");
    assert!([s.board.volumes.others, s.board.volumes.me].iter().all(|v| (0.0..=1.0).contains(v)) && s.board.volumes.duck_db.is_finite());
    r.send(ResetTuning);
    r.run(4.0);
    r.forget();
    r.run(0.5);
    assert_eq!(who(&r.others()), Some(3));
}

// ---- the player -------------------------------------------------------------------------------------------

/// The system's audio service restarts while a take or a sound plays: it goes on.
#[test]
fn playing_survives_the_audio_service() {
    let mut r = Rig::new();
    pad(&mut r, 1950.0, 6);
    codec::write(&r.data("talk.wav"), &speech(140.0, 8.0, 0.3, 1), Format::Wav, false).unwrap();
    r.send(AddTake(r.data("talk.wav")));
    let id = r.until("imported", |s| s.takes.len() == 1).takes[0].id.clone();
    r.send(Play(id, Side::Original));
    r.send(PlayPad(1));
    r.until("plays", |s| s.player.playing && s.board.pads[0].playing);
    r.run(1.0);
    r.sim.crash_service();
    r.run(0.5);
    r.forget();
    r.run(1.0);
    let x = r.phones();
    assert!(level::rms(&x) > 0.01, "shown as playing: {}, but silent", r.state().player.playing);
    r.run(9.0);
    assert!(!r.state().player.playing && !r.state().board.pads[0].playing, "and both end");
}

#[test]
fn a_take_with_a_failed_version_can_still_be_played() {
    let mut r = Rig::new();
    codec::write(&r.data("talk.wav"), &speech(140.0, 3.0, 0.3, 1), Format::Wav, false).unwrap();
    r.send(AddTake(r.data("talk.wav")));
    let id = r.until("imported", |s| s.takes.len() == 1).takes[0].id.clone();
    let sound = |i| vc_core::state::Sound { voice: voice(i), tuning: Default::default() };
    r.send(Revoice(id.clone(), sound(4)));
    r.until("converted", |s| s.takes[0].versions.first().is_some_and(|v| v.progress == Progress::Done));
    r.settle();
    std::fs::remove_file(r.data("takes").join(&id.0).join("voice-1.wav")).unwrap();
    r.send(Play(id.clone(), Side::Version(0)));
    r.settle();
    assert!(r.notice(|p| matches!(p, Problem::CannotDo(_))).is_some());
    r.send(Play(id, Side::Original));
    r.until("the original", |s| s.player.playing && s.player.side == Side::Original);
}

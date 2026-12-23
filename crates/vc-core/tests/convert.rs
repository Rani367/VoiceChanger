//! Converting recordings: the two ways, the user's own pitch, taking turns, memory, and making a voice.

mod common;

use common::*;
use std::sync::{Arc, atomic::Ordering::*};
use vc_core::{
    Command,
    Command::*,
    codec::{self, Format},
    pitch,
    state::{CloneStage, Progress, ReadFor, Side, Sound, TakeId, Tuning, Way, Whose},
    store::Scratch,
    testing::{ToneStudio, speech},
};
use vc_voice::{PitchRange, mock::MockStudio};

fn sound(i: usize) -> Sound {
    Sound { voice: voice(i), tuning: Tuning::default() }
}
fn tuned(i: usize, offset: f32, expression: f32) -> Sound {
    Sound { tuning: Tuning { offset, expression, ..Default::default() }, ..sound(i) }
}
fn talk(r: &Rig, name: &str, hz: f32, seconds: f32) -> std::path::PathBuf {
    let p = r.data(name);
    codec::write(&p, &speech(hz, seconds, 0.3, 1), Format::Wav, false).unwrap();
    p
}
fn converted(r: &mut Rig) {
    r.until("converted", |s| !s.files.is_empty() && s.files.iter().all(|f| f.progress == Progress::Done));
}
fn take(r: &mut Rig, seconds: f32) -> TakeId {
    let (p, n) = (talk(r, "Take.wav", 140.0, seconds), r.state().takes.len());
    r.send(AddTake(p));
    r.until("imported", |s| s.takes.len() > n).takes[0].id.clone()
}
fn height(p: &std::path::Path) -> PitchRange {
    pitch::of(&codec::read(p, |_| true).unwrap().samples).expect("speech")
}
fn semitones(a: f32, b: f32) -> f32 {
    12.0 * (b / a).log2()
}

/// The natural engine finds the pitch by itself, so it is asked for nothing. The live one is told all.
#[test]
fn each_way_has_its_own_engine() {
    let mut r = Rig::new();
    assert_eq!(r.state().way, Way::Natural, "without being asked");
    let file = talk(&r, "Talk.wav", 200.0, 6.0);
    r.send(ConvertFiles(vec![file.clone()], tuned(4, 3.0, 0.5), Format::Wav));
    converted(&mut r);
    let (kind, asked) = r.knobs.asked.lock().unwrap().unwrap();
    assert_eq!((kind, asked), (0, Default::default()));

    r.send(SetWay(Way::AsLive));
    r.send(ConvertFiles(vec![file.clone()], tuned(4, 3.0, 0.5), Format::Wav));
    r.run(0.04);
    // What waits keeps the way it was asked for.
    r.send(SetWay(Way::Natural));
    converted(&mut r);
    let (kind, asked) = r.knobs.asked.lock().unwrap().unwrap();
    // From 200 Hz to the voice's 145, and three semitones more.
    assert!(kind == 1 && (asked.semitones - semitones(200.0, 145.0) - 3.0).abs() < 0.6 && asked.expression == 0.5, "{asked:?}");
    let made: Vec<_> = r.state().files.iter().map(|f| f.result.clone().unwrap()).collect();
    assert_eq!(made, [r.data("Exports/Talk - Mock4.wav"), r.data("Exports/Talk - Mock4, as live.wav")]);

    // A take can have the same voice both ways.
    let id = take(&mut r, 4.0);
    r.send(Revoice(id.clone(), sound(2)));
    r.send(SetWay(Way::AsLive));
    r.send(Revoice(id.clone(), sound(2)));
    r.send(Revoice(id.clone(), sound(2)));
    r.until("both", |s| s.takes[0].versions.len() == 2 && s.takes[0].versions.iter().all(|v| v.progress == Progress::Done));
    r.run(1.0);
    r.settle();
    assert_eq!(r.state().takes[0].versions.iter().map(|v| v.way).collect::<Vec<_>>(), [Way::Natural, Way::AsLive]);

    // Both are remembered. Takes from before there was a choice were converted the natural way.
    let dir = r.dir.clone();
    r.manual.quit();
    let notes = r.data("takes").join(&id.0).join("take.json");
    let mut old: serde_json::Value = serde_json::from_slice(&std::fs::read(&notes).unwrap()).unwrap();
    assert_eq!(old["versions"][0].as_object_mut().unwrap().remove("way"), Some("Natural".into()));
    std::fs::write(&notes, old.to_string()).unwrap();
    let mut r = Rig::bare(dir, ToneStudio::default());
    r.settle();
    let s = r.state();
    assert_eq!((s.way, s.takes[0].versions.iter().map(|v| v.way).collect::<Vec<_>>()), (Way::AsLive, vec![Way::Natural, Way::AsLive]));
}

/// The mock engine changes no pitch, so what changes is ours: once for the natural way, and never twice.
#[test]
fn the_users_own_pitch_and_expression_reach_a_natural_file() {
    let mut r = Rig::build(Arc::new(Scratch::new("pitch")), Arc::new(MockStudio::default()), Default::default());
    let file = talk(&r, "Talk.wav", 160.0, 8.0);
    let before = height(&file);
    let mut make = |sound: Sound, way: Way| {
        r.send(SetWay(way));
        r.send(ConvertFiles(vec![file.clone()], sound, Format::Wav));
        converted(&mut r);
        height(r.state().files.last().unwrap().result.as_ref().unwrap())
    };
    let near = |a: f32, b: f32| (a - b).abs() < 0.4;
    assert!(near(semitones(before.median, make(sound(3), Way::Natural).median), 0.0), "never the automatic match");
    assert!(near(semitones(before.median, make(tuned(3, 4.0, 0.0), Way::Natural).median), 4.0));
    assert!(near(semitones(before.median, make(tuned(3, -3.0, 0.0), Way::Natural).median), -3.0));
    assert!(near(semitones(before.median, make(tuned(3, 4.0, 1.0), Way::AsLive).median), 0.0), "the engine does it itself");
    let width = |p: PitchRange| semitones(p.low, p.high);
    let (calm, lively) = (make(tuned(3, 0.0, -1.0), Way::Natural), make(tuned(3, 0.0, 1.0), Way::Natural));
    assert!(width(calm) < 0.7 * width(before) && width(lively) > 1.4 * width(before), "{calm:?} {before:?} {lively:?}");
}

/// What a voice is chosen for is speaking live, so trying one never opens the heavy engine.
#[test]
fn trying_voices_sounds_as_live() {
    let mut r = Rig::new();
    r.run(3.0);
    assert_eq!([0, 1].map(|i| r.knobs.files[i].load(Relaxed)), [0, 0], "nothing is loaded for files at the start");
    r.send(ReadLine);
    r.run(0.4);
    r.say(speech(140.0, 6.0, 0.3, 1));
    r.until("read and converted", |s| s.takes.first().is_some_and(|t| t.versions.len() == 6 && t.versions.iter().all(|v| v.progress == Progress::Done)));
    r.send(Preview(voice(11)));
    r.until("previewed", |s| s.player.playing && s.player.side == Side::Version(6));
    assert!(r.state().takes[0].versions.iter().all(|v| v.way == Way::AsLive));
    assert_eq!((r.knobs.files[0].load(Relaxed), r.knobs.asked.lock().unwrap().unwrap().0), (0, 1));
}

/// One at a time, and what somebody waits for goes before a long file.
#[test]
fn conversions_take_turns() {
    let mut r = Rig::new();
    let id = take(&mut r, 3.0);
    let long = talk(&r, "Long.wav", 180.0, 40.0);
    r.knobs.slow.store(true, Relaxed);
    r.send(ConvertFiles(vec![long.clone(), long], sound(1), Format::Wav));
    while r.knobs.busy[0].load(Relaxed) == 0 {
        r.run(0.02);
    }
    for i in 2..5 {
        r.send(Revoice(id.clone(), sound(i)));
    }
    r.run(0.1);
    assert_eq!(r.state().takes[0].versions.iter().filter(|v| matches!(v.progress, Progress::Working(_))).count(), 1);
    r.knobs.slow.store(false, Relaxed);
    r.until("the takes", |s| s.takes[0].versions.iter().all(|v| v.progress == Progress::Done) && s.takes[0].versions.len() == 3);
    converted(&mut r);
    let finished = r.knobs.finished.lock().unwrap().clone();
    assert!(finished.len() == 5 && finished[0] < 48_000 * 10, "a take was asked for last and is done first: {finished:?}");
    // The file has stood aside inside its engine, so there are two of them, but only one computes.
    assert!(r.knobs.busy[1].load(Relaxed) <= 2);
    r.settle();
    assert!(r.knobs.files[0].load(Relaxed) <= 1, "one is enough to keep");
}

/// Somebody who waits for a take gets the whole computer, but never at the cost of a live voice, and files never do.
#[test]
fn only_what_somebody_waits_for_is_in_a_hurry() {
    let mut r = Rig::new();
    let (id, file) = (take(&mut r, 3.0), talk(&r, "Talk.wav", 200.0, 3.0));
    let hurried = |r: &mut Rig, live: bool, c: Command| {
        r.send(Power(live));
        r.run(0.1);
        let n = r.knobs.finished.lock().unwrap().len();
        r.send(c);
        let k = r.knobs.clone();
        r.until("converted", move |_| k.finished.lock().unwrap().len() > n);
        r.knobs.hurried.load(Relaxed)
    };
    assert!(hurried(&mut r, false, Revoice(id.clone(), sound(1))));
    assert!(!hurried(&mut r, true, Revoice(id, sound(2))));
    assert!(!hurried(&mut r, false, ConvertFiles(vec![file], sound(1), Format::Wav)));
}

/// Two gigabytes for something that nobody uses. A running recording is no reason to keep them.
#[test]
fn the_heavy_engine_goes_when_it_is_idle() {
    let mut r = Rig::new();
    let file = talk(&r, "Talk.wav", 200.0, 3.0);
    r.send(ConvertFiles(vec![file.clone()], sound(4), Format::Wav));
    converted(&mut r);
    assert_eq!(r.knobs.files[0].load(Relaxed), 1, "the next file follows soon, perhaps");
    r.send(Record(true));
    r.run(70.0);
    assert_eq!(r.knobs.files[0].load(Relaxed), 0);
    r.send(Record(false));
    r.settle();
}

/// Somebody tries voices for a while after converting a file: that needs the light engine only.
#[test]
fn the_heavy_engine_goes_while_the_other_one_works() {
    let mut r = Rig::new();
    let file = talk(&r, "Talk.wav", 200.0, 3.0);
    r.send(ConvertFiles(vec![file.clone()], sound(4), Format::Wav));
    converted(&mut r);
    r.send(SetWay(Way::AsLive));
    for i in 0..8 {
        r.send(ConvertFiles(vec![file.clone()], sound(i), Format::Wav));
        converted(&mut r);
        r.run(10.0);
    }
    r.settle();
    assert_eq!([0, 1].map(|i| r.knobs.files[i].load(Relaxed)), [0, 1]);
}

/// A person says the sentence, so that a voice can be made.
fn agreed(r: &mut Rig) {
    r.send(CloneStart { name: "Me".into(), whose: Whose::Mine });
    r.run(0.4);
    r.say(speech(120.0, 9.0, 0.3, 1));
    r.until("agreed", |s| s.cloning.as_ref().is_some_and(|c| c.stage == CloneStage::Samples));
}

#[test]
fn making_a_voice_shows_how_far_it_is_and_can_be_stopped() {
    let mut r = Rig::new();
    agreed(&mut r);
    let speech_before = r.state().cloning.as_ref().unwrap().speech;
    r.knobs.slow.store(true, Relaxed);
    r.send(CloneFinish);
    r.until("half way", |s| s.cloning.as_ref().is_some_and(|c| c.stage == CloneStage::Making && c.made == 0.25));
    r.send(CloneStop);
    // It stops although the engine would go on for ever.
    r.until("stopped", |s| s.cloning.as_ref().is_some_and(|c| c.stage == CloneStage::Samples));
    r.settle();
    assert_eq!(r.knobs.busy[0].load(Relaxed), 0);
    let s = r.state();
    assert_eq!((s.library.voices.len(), s.cloning.as_ref().unwrap().speech), (12, speech_before), "what was read is still there");
    r.send(CloneStop);
    r.run(0.1);
    assert_eq!(r.state().cloning.as_ref().unwrap().stage, CloneStage::Samples, "there is nothing to stop");

    // Again, this time to the end. It says how close such a voice comes.
    r.knobs.slow.store(false, Relaxed);
    r.send(CloneFinish);
    let s = r.until("made", |s| s.cloning.is_none());
    let about = &s.library.voices.last().unwrap().info.about;
    assert!(s.library.voices.len() == 13 && about.contains("files") && about.contains("live"), "{about}");
}

/// Turning away from a voice that is being made ends the work, too: it would go on for a minute.
#[test]
fn a_cancelled_voice_stops_computing() {
    for quit in [false, true] {
        let mut r = Rig::new();
        agreed(&mut r);
        r.knobs.slow.store(true, Relaxed);
        r.send(CloneFinish);
        while r.knobs.busy[0].load(Relaxed) == 0 {
            r.run(0.02);
        }
        if quit {
            r.manual.quit();
        } else {
            r.send(CloneCancel);
            r.run(0.04);
            assert!(r.state().cloning.is_none());
        }
        let t = std::time::Instant::now();
        while r.knobs.busy[0].load(Relaxed) > 0 {
            assert!(t.elapsed().as_secs() < 20, "it still computes, quit: {quit}");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
}

/// The reading for a copy is not a welcome: nothing of it stays open.
#[test]
fn starting_again_ends_what_was_there() {
    let mut r = Rig::new();
    agreed(&mut r);
    r.send(CloneStart { name: "Other".into(), whose: Whose::Mine });
    r.run(0.1);
    let s = r.state();
    assert_eq!((s.reading.as_ref().map(|r| r.purpose), s.cloning.as_ref().unwrap().speech), (Some(ReadFor::Consent), 0.0));
}

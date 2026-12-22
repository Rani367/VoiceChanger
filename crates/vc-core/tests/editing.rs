//! Trimming takes, removing versions, arranging pads, looking at the microphone, and erasing all.

mod common;

use common::*;
use std::{path::Path, sync::Arc};
use vc_core::{
    Command::*,
    codec::{self, Format},
    keys::{Binding, Chord, HotAction, HotMode},
    state::{Progress, Side, Sound, TakeId, Tuning},
    store::Scratch,
    testing::{ToneStudio, speech},
};

fn sound(i: usize) -> Sound {
    Sound { voice: voice(i), tuning: Tuning::default() }
}
fn length(p: &Path) -> f32 {
    codec::read(p, |_| true).unwrap().samples.len() as f32 / 48_000.0
}
fn take(r: &mut Rig, seconds: f32) -> TakeId {
    codec::write(&r.data("talk.wav"), &speech(140.0, seconds, 0.3, 1), Format::Wav, false).unwrap();
    r.send(AddTake(r.data("talk.wav")));
    r.run(0.02);
    let s = r.until("opened", |s| s.takes.len() == 1 && s.opening == 0);
    s.takes[0].id.clone()
}

#[test]
fn a_trimmed_take_plays_and_exports_only_its_part() {
    let mut r = Rig::new();
    let id = take(&mut r, 4.0);
    r.send(Revoice(id.clone(), sound(3)));
    r.until("converted", |s| s.takes[0].versions.first().is_some_and(|v| v.progress == Progress::Done));
    r.send(TrimTake(id.clone(), Some([0.25, 0.5])));
    r.run(0.1);
    assert!((r.state().takes[0].length() - 1.0).abs() < 0.01 && (r.state().takes[0].seconds - 4.0).abs() < 0.01);
    r.send(Play(id.clone(), Side::Version(0)));
    r.until("plays", |s| s.player.playing);
    r.run(0.3);
    assert!((0.25..0.36).contains(&r.core.meters().position()));
    // The other side takes over inside the part, and the end of the part is the end.
    r.send(Play(id.clone(), Side::Original));
    r.run(0.3);
    assert!((0.33..0.5).contains(&r.core.meters().position()));
    r.run(0.8);
    assert!(!r.state().player.playing);
    // Another part at once, whether the take is still loading or already plays.
    r.send(Play(id.clone(), Side::Original));
    r.send(TrimTake(id.clone(), Some([0.6, 2.0])));
    r.until("plays", |s| s.player.playing);
    r.run(0.2);
    assert!((0.6..0.7).contains(&r.core.meters().position()), "{}", r.core.meters().position());
    r.send(Pause);
    r.send(ExportTake(id.clone(), Side::Version(0)));
    r.until("exported", |s| s.notices.iter().any(|n| matches!(n.problem, vc_core::Problem::Saved { .. })));
    let file = std::fs::read_dir(r.data("Exports")).unwrap().next().unwrap().unwrap().path();
    assert!((length(&file) - 1.6).abs() < 0.02, "{}", length(&file));
    // It survives a restart, and can be taken back.
    r.settle();
    let dir = r.dir.clone();
    r.manual.quit();
    let mut r = Rig::bare(dir, ToneStudio::default());
    r.settle();
    assert_eq!(r.state().takes[0].trim, Some([0.6, 1.0]));
    for nonsense in [Some([0.5, 0.2]), Some([f32::NAN, f32::NAN]), Some([-1.0, 7.0]), None] {
        r.send(TrimTake(id.clone(), nonsense));
        r.run(0.1);
        assert_eq!(r.state().takes[0].trim, None);
    }
}

#[test]
fn removing_a_version() {
    let mut r = Rig::new();
    let id = take(&mut r, 2.0);
    for i in 1..=3 {
        r.send(Revoice(id.clone(), sound(i)));
    }
    r.until("converted", |s| s.takes[0].versions.len() == 3 && s.takes[0].versions.iter().all(|v| v.progress == Progress::Done));
    r.send(Play(id.clone(), Side::Version(2)));
    r.until("plays", |s| s.player.playing);
    let gone = r.data("takes").join(&id.0).join(&r.state().takes[0].versions[1].file);
    assert!(gone.exists());
    r.send(DeleteVersion(id.clone(), 1));
    r.settle();
    r.run(0.1);
    let s = r.state();
    assert_eq!(s.takes[0].versions.iter().map(|v| &v.sound.voice).collect::<Vec<_>>(), [&voice(1), &voice(3)]);
    assert!(!s.player.playing && !gone.exists());
    r.forget();
    r.send(Play(id.clone(), Side::Version(1)));
    r.until("plays", |s| s.player.playing);
    r.run(0.5);
    r.forget();
    r.run(0.4);
    assert_eq!(who(&r.phones()), Some(3), "the numbers have moved up");
    // In the middle of a conversion.
    r.knobs.slow.store(true, std::sync::atomic::Ordering::Relaxed);
    r.send(Revoice(id.clone(), sound(5)));
    r.until("works", |s| matches!(s.takes[0].versions.get(2).map(|v| &v.progress), Some(Progress::Working(_))));
    r.send(DeleteVersion(id.clone(), 2));
    r.send(DeleteVersion(id.clone(), 9));
    r.settle();
    assert_eq!(r.state().takes[0].versions.len(), 2);
}

#[test]
fn pads_move_and_come_back() {
    let mut r = Rig::new();
    for (name, seconds) in [("a", 0.3), ("b", 0.6), ("c", 0.9)] {
        codec::write(&r.data(&format!("{name}.wav")), &speech(140.0, seconds, 0.3, 1), Format::Wav, false).unwrap();
        r.send(AddPad(r.data(&format!("{name}.wav"))));
        r.settle();
        r.run(0.05);
    }
    let names = |r: &Rig| r.state().board.pads.iter().map(|p| p.name.clone()).collect::<Vec<_>>().join("");
    assert_eq!(names(&r), "abc");
    assert_eq!(r.state().board.pads[0].contour.len(), 48);
    r.send(MovePad { id: 3, to: 0 });
    r.send(MovePad { id: 1, to: 99 });
    r.send(MovePad { id: 77, to: 0 });
    r.run(0.1);
    assert_eq!(names(&r), "cba");
    let key = Binding { chord: Chord::parse("Ctrl+Alt+KeyB").unwrap(), action: HotAction::Pad(3), mode: HotMode::Press };
    r.send(Bind(key.clone()));
    r.send(DeletePad(3));
    r.settle();
    r.run(0.1);
    assert!(names(&r) == "ba" && !r.data("sounds/3.wav").exists());
    // Its number goes to another sound before it comes back.
    r.send(AddPad(r.data("a.wav")));
    r.settle();
    r.run(0.1);
    r.send(RestorePad);
    r.send(RestorePad);
    r.settle();
    r.run(0.1);
    assert_eq!(names(&r), "cbaa");
    let s = r.state();
    let back = &s.board.pads[0];
    assert!((back.seconds - 0.9).abs() < 0.01 && !back.broken && back.id == 4);
    assert!(s.hotkeys.bindings.iter().any(|b| b.chord == key.chord && b.action == HotAction::Pad(4)));
    r.send(PlayPad(4));
    r.run(0.1);
    assert!(r.state().board.pads[0].playing);
    assert_eq!(r.state().board.pads[0].plays, 1);
    let dir = r.dir.clone();
    r.manual.quit();
    let mut r = Rig::bare(dir, ToneStudio::default());
    r.settle();
    assert_eq!(names(&r), "cbaa", "the order is remembered");
    let s = r.state();
    assert!(s.board.pads.iter().all(|p| !p.broken && p.contour.len() == 48));
    assert!((length(&r.data("sounds/4.wav")) - 0.9).abs() < 0.01);
}

#[test]
fn looking_at_the_microphone() {
    let mut r = Rig::new();
    r.run(0.2);
    assert!(r.state().devices.microphone_now.is_none());
    r.send(CheckMicrophone(true));
    r.say(speech(140.0, 90.0, 0.3, 1));
    r.run(1.0);
    assert!(r.state().checking && r.state().devices.microphone_now.is_some());
    assert!(r.core.meters().mic().level_db > -40.0);
    assert!(r.others().is_empty() || level_of(&r.others()) == 0.0, "nobody else hears it");
    r.send(CheckMicrophone(false));
    r.run(0.3);
    assert!(!r.state().checking && r.state().devices.microphone_now.is_none());
    r.send(CheckMicrophone(true));
    r.run(61.0);
    assert!(!r.state().checking && r.state().devices.microphone_now.is_none(), "it ends by itself");
}

fn level_of(x: &[f32]) -> f32 {
    x.iter().fold(0.0, |m, v| m.max(v.abs()))
}

#[test]
fn erasing_everything() {
    let dir = Arc::new(Scratch::new("erase"));
    std::fs::write(dir.path().join("somebody else's.txt"), "keep").unwrap();
    let mut r = Rig::bare(dir.clone(), ToneStudio::default());
    r.sim.plug(output(SPEAKERS));
    take(&mut r, 1.0);
    r.send(AddPad(r.data("talk.wav")));
    r.send(FinishFirstRun);
    r.send(Choose(voice(2)));
    r.send(Blend { parts: vec![(voice(1), 1.0), (voice(5), 3.0)], name: "Mix".into() });
    r.settle();
    r.run(1.0);
    r.settle();
    assert!(r.data("settings.json").exists() && r.data("voices").exists());
    r.send(Record(true));
    r.run(0.5);
    r.send(Erase);
    r.run(0.1);
    assert!(!r.state().live.on && r.state().recording.is_none());
    r.manual.quit();
    let mut left: Vec<String> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    left.sort();
    assert_eq!(left, ["somebody else's.txt", "talk.wav"]);
    let mut r = Rig::bare(dir, ToneStudio::default());
    r.settle();
    assert!(r.state().first_run && r.state().takes.is_empty() && r.state().notices.is_empty());
}

//! First run, takes, files, soundboard, voices of one's own, and what is remembered.

mod common;

use common::*;
use std::{
    path::Path,
    sync::{Arc, atomic::Ordering::*},
};
use vc_core::{
    Command::{self, *},
    Problem,
    codec::{self, Format},
    coach::Hint,
    keys::{Binding, Chord, HotAction, HotMode, Hotkeys},
    level,
    library::{Query, is_draft},
    state::{CloneStage, Export, Hear, Pad, Progress, Side, Sound, TakeId, Tuning, Volumes, Whose},
    store::Scratch,
    testing::{ToneStudio, speech},
};
use vc_dsp::level::loudness;
use vc_voice::{Kind, PitchRange, mock::MockStudio};

fn sound(i: usize) -> Sound {
    Sound { voice: voice(i), tuning: Tuning::default() }
}

fn samples(p: &Path) -> Vec<f32> {
    codec::read(p, |_| true).unwrap().samples
}

/// Reads a line, as in the welcome, and returns the finished take.
fn welcome(r: &mut Rig, hz: f32) -> TakeId {
    r.send(ReadLine);
    r.run(0.4);
    r.say(speech(hz, 6.0, 0.3, 1));
    let s = r.until("read and converted", |s| s.takes.first().is_some_and(|t| t.versions.len() == 6 && t.versions.iter().all(|v| v.progress == Progress::Done)));
    s.takes[0].id.clone()
}

// ---- first run ------------------------------------------------------------------------------------

/// Only a microphone: read a line, hear it in six voices at the right height, switch while it plays.
#[test]
fn from_the_first_start_to_six_voices() {
    let mut r = Rig::bare(Arc::new(Scratch::new("welcome")), ToneStudio::default());
    r.sim.plug(output(SPEAKERS));
    r.run(0.2);
    assert!(r.state().first_run);
    r.send(ReadLine);
    r.run(0.3);
    let reading = r.state().reading.clone().unwrap();
    assert_eq!((reading.progress, reading.hint), (0.0, Hint::Good));
    assert!(reading.line.len() > 40);
    r.say(speech(118.0, 6.0, 0.3, 1));
    r.run(3.0);
    let middle = r.state().reading.clone().unwrap().progress;
    assert!((0.2..0.8).contains(&middle), "words light up: {middle}");
    let s = r.until("stops by itself", |s| s.reading.is_none());
    assert!(!s.live.on && r.speakers().is_empty(), "nothing went anywhere");
    let s = r.until("first card", |s| s.takes.first().is_some_and(|t| t.versions.iter().any(|v| v.progress == Progress::Done)));
    let t = s.takes[0].clone();
    assert_eq!(t.versions.len(), 6);
    assert!((6.0..7.2).contains(&t.seconds), "{} s, trimmed", t.seconds);
    assert_eq!(t.report.unwrap().hint, Hint::Good);
    let own = s.own_pitch.unwrap().median;
    assert!((12.0 * (own / 118.0).log2()).abs() < 0.8, "{own} Hz");
    // Starters lie around the user's own pitch: 85 Hz + 15 Hz per voice.
    assert!(s.library.starters.contains(&voice(2)) && !s.library.starters.contains(&voice(11)));
    r.settle();
    assert_eq!(r.state().devices.microphone_now, None, "the microphone is closed again");

    // The first version plays; another one takes over at the same place.
    let id = t.id.clone();
    let starter = |r: &Rig, i: usize| r.state().library.voices.iter().position(|v| v.info.id == r.state().takes[0].versions[i].sound.voice).unwrap();
    r.send(Play(id.clone(), Side::Version(0)));
    r.until("plays", |s| s.player.playing);
    r.run(1.0);
    r.forget();
    r.run(0.5);
    assert_eq!(who(&r.speakers()), Some(starter(&r, 0)));
    let before = r.core.meters().position();
    r.send(Play(id.clone(), Side::Version(3)));
    r.until("switched", |s| s.player.side == Side::Version(3));
    r.run(0.1);
    r.forget();
    r.run(0.5);
    let after = r.core.meters().position();
    assert_eq!(who(&r.speakers()), Some(starter(&r, 3)));
    assert!(after > before && after - before < 0.15, "goes on where it was: {before} -> {after}");

    r.send(FinishFirstRun);
    r.send(Choose(t.versions[3].sound.voice.clone()));
    r.run(1.0);
    r.settle();
    assert!(!r.state().first_run);
    // The next start remembers it, and stays silent.
    let dir = r.dir.clone();
    r.manual.quit();
    let mut r = Rig::bare(dir, ToneStudio::default());
    r.settle();
    let s = r.state();
    assert_eq!((s.first_run, s.takes.len(), s.sound.as_ref().map(|s| &s.voice)), (false, 1, Some(&t.versions[3].sound.voice)));
    assert_eq!(s.takes[0].versions.len(), 6);
    assert!(!s.live.on && s.devices.microphone_now.is_none());
    assert!((s.own_pitch.unwrap().median / own - 1.0).abs() < 0.03);
}

/// What the coach says while reading, and what stays as advice afterwards.
#[test]
fn coaching() {
    let hints = |x: Vec<f32>| {
        let mut r = Rig::new();
        r.send(ReadLine);
        r.run(0.4);
        r.say(x);
        r.run(4.0);
        let live = r.state().reading.as_ref().map(|r| r.hint);
        r.until("over", |s| s.reading.is_none());
        r.settle();
        (live, r.state().notices.iter().map(|n| n.problem.clone()).collect::<Vec<_>>(), r.state().takes.len())
    };
    let said = |g: f32| speech(150.0, 6.0, 0.3, 2).iter().map(|x| (x * g).clamp(-1.0, 1.0)).collect::<Vec<_>>();
    assert_eq!(hints(said(0.03)), (Some(Hint::TooQuiet), vec![Problem::TooQuiet], 1));
    assert_eq!(hints(said(8.0)), (Some(Hint::Clipping), vec![Problem::Clipping], 1));
    let mut rng = vc_audio::sim::Rng::new(1);
    let noisy = said(1.0).into_iter().chain(vec![0.0; 48_000 * 4]).map(|x| x + 0.03 * rng.gauss() as f32).collect();
    assert_eq!(hints(noisy).1, [Problem::Noisy]);
    let (_, nobody, takes) = hints(vec![]);
    assert!(matches!(nobody[..], [Problem::RecordingFailed(_)]) && takes == 0, "{nobody:?}");
}

/// Samples by which `b` is late: where the two are most alike. The treble decides, because it is sharp
/// in time and the high-pass leaves it alone.
fn shift_between(a: &[f32], b: &[f32]) -> i32 {
    let sharp = |x: &[f32]| x.windows(3).map(|w| w[0] - 2.0 * w[1] + w[2]).collect::<Vec<_>>();
    let (a, b) = (sharp(a), sharp(b));
    let alike = |lag: i32| (500..a.len() - 500).map(|i| a[i] * b[(i as i32 + lag) as usize]).sum::<f32>();
    (-300..=300).max_by(|x, y| alike(*x).total_cmp(&alike(*y))).unwrap()
}

// ---- takes ----------------------------------------------------------------------------------------

/// Original and voice are stored in step, sample by sample, with the sounds beside them.
#[test]
fn a_recording_keeps_everything_in_step() {
    let dir = Arc::new(Scratch::new("record"));
    // This voice is a gain, so its delay can be measured against the original.
    let mut r = Rig::build(dir, Arc::new(MockStudio::default()), Default::default());
    r.sim.plug(sink());
    r.sim.plug(output(PHONES));
    r.say(speech(140.0, 80.0, 0.3, 1));
    r.go_live(6);
    codec::write(&r.data("ding.wav"), &vec![0.1; 24_000], Format::Wav, false).unwrap();
    r.send(AddPad(r.data("ding.wav")));
    r.until("pad", |s| s.board.pads.len() == 1);
    r.send(Record(true));
    r.run(2.0);
    assert_eq!(r.state().recording, Some(1));
    r.send(PlayPad(1));
    // Longer than the 43 seconds that are kept in memory.
    r.run(50.0);
    r.send(Record(false));
    let s = r.until("stored", |s| s.takes.len() == 1);
    let t = &s.takes[0];
    assert!((51.0..53.0).contains(&t.seconds), "{}", t.seconds);
    assert!(t.sounds && t.versions.len() == 1 && t.versions[0].live && t.versions[0].sound == sound(6));
    let folder = r.data("takes").join(&t.id.0);
    let (a, b, c) = (samples(&folder.join("original.wav")), samples(&folder.join("live.wav")), samples(&folder.join("sounds.wav")));
    assert_eq!((a.len(), a.len()), (b.len(), c.len()));
    assert_eq!(shift_between(&a[48_000..240_000], &b[48_000..240_000]), 0, "samples");
    assert_eq!(shift_between(&a[2_000_000..2_200_000], &b[2_000_000..2_200_000]), 0, "still, 40 seconds later");
    assert!(level::peak(&c) > 0.05);
    assert!(codec::is_synthetic(&folder.join("live.wav")).unwrap() && !codec::is_synthetic(&folder.join("original.wav")).unwrap());
}

/// The last half minute, whenever it was worth keeping.
#[test]
fn saving_the_last_30_seconds() {
    let mut r = Rig::new();
    r.send(SaveLast30);
    r.run(0.1);
    assert!(r.notice(|p| matches!(p, Problem::CannotDo(_))).is_some(), "nothing was said yet");
    r.say(speech(140.0, 90.0, 0.3, 1));
    r.go_live(6);
    r.run(6.0);
    r.send(SaveLast30);
    r.until("short", |s| s.takes.len() == 1);
    let s = r.state();
    assert!((5.0..9.0).contains(&s.takes[0].seconds), "only what there is: {}", s.takes[0].seconds);
    assert!(matches!(r.notice(|p| matches!(p, Problem::Saved { .. })).unwrap(), Problem::Saved { path, .. } if path.join("original.wav").exists()));
    r.run(50.0);
    r.send(SaveLast30);
    let s = r.until("long", |s| s.takes.len() == 2);
    assert!(s.takes.iter().any(|t| (t.seconds - 30.0).abs() < 0.01 && t.versions.len() == 1));
    assert_ne!(s.takes[0].name, s.takes[1].name);
}

/// A take can become any voice later. Comparing is fair: in step and equally loud.
#[test]
fn revoicing_and_comparing() {
    let mut r = Rig::new();
    let id = welcome(&mut r, 140.0);
    let tuned = Sound { voice: voice(9), tuning: Tuning { offset: 2.0, ..Default::default() } };
    r.send(Revoice(id.clone(), tuned.clone()));
    r.send(Revoice(id.clone(), tuned.clone()));
    let s = r.until("converted", |s| s.takes[0].versions.get(6).is_some_and(|v| v.progress == Progress::Done));
    assert_eq!((s.takes[0].versions.len(), &s.takes[0].versions[6].sound), (7, &tuned), "asking twice converts once");

    let mut heard = Vec::new();
    for side in [Side::Original, Side::Version(6), Side::Version(1)] {
        r.send(Pause);
        r.run(0.2);
        r.send(Play(id.clone(), side));
        r.send(Seek(0.0));
        r.until("plays", |s| s.player.playing && s.player.side == side);
        r.forget();
        r.until("ends", |s| !s.player.playing);
        heard.push(loudness(&r.phones()).unwrap());
    }
    let spread = heard.iter().fold(f32::MIN, |a, b| a.max(*b)) - heard.iter().fold(f32::MAX, |a, b| a.min(*b));
    assert!(spread < 0.5, "{heard:?} LUFS");

    // Trying a voice from the library plays the first take in it.
    r.send(Preview(voice(11)));
    r.until("previewed", |s| s.player.playing && s.player.side == Side::Version(7));
    r.run(1.0);
    r.forget();
    r.run(0.5);
    assert_eq!(who(&r.phones()), Some(11));

    // Running through the library: only the last voice is waited for.
    let before = r.state().takes[0].versions.len();
    r.knobs.slow.store(true, Relaxed);
    for i in [0, 1, 2, 3, 4, 5, 6, 7, 8, 10] {
        r.send(Preview(voice(i)));
        r.run(0.06);
    }
    r.knobs.slow.store(false, Relaxed);
    r.until("the last one", |s| s.player.playing && matches!(s.player.side, Side::Version(i) if s.takes[0].versions[i].sound.voice == voice(10)));
    let more = r.state().takes[0].versions.len() - before;
    assert!((1..=4).contains(&more), "{more} conversions for ten voices in passing");

    // Export: named, tagged, complete.
    r.send(Pause);
    r.send(SetExport(Export { folder: Some(r.data("out")), format: Format::Flac }));
    r.send(ExportTake(id.clone(), Side::Version(6)));
    r.until("exported", |s| s.notices.iter().any(|n| matches!(n.problem, Problem::Saved { .. })));
    let file = r.data("out/Take 1 - Mock9.flac");
    assert!(codec::is_synthetic(&file).unwrap());
    let x = samples(&file);
    assert_eq!(x.len(), (r.state().takes[0].seconds * 48_000.0).round() as usize);
    assert!((loudness(&x).unwrap() + 16.0).abs() < 0.5 || level::peak(&x) > 0.88, "{:?}", loudness(&x));
}

#[test]
fn deleting_a_take_can_be_undone() {
    let mut r = Rig::new();
    let id = welcome(&mut r, 140.0);
    r.send(RenameTake(id.clone(), "Best one".into()));
    r.settle();
    r.send(DeleteTake(id.clone()));
    r.until("gone", |s| s.takes.is_empty());
    r.settle();
    r.fix(|p| matches!(p, Problem::TakeDeleted(_)));
    let s = r.until("back", |s| s.takes.len() == 1);
    assert_eq!((s.takes[0].name.as_str(), s.takes[0].versions.len()), ("Best one", 6));
    r.send(DeleteTake(id.clone()));
    r.settle();
    let dir = r.dir.clone();
    r.manual.quit();
    let mut r = Rig::bare(dir, ToneStudio::default());
    r.settle();
    assert!(r.state().takes.is_empty() && !r.data("trash").exists(), "for good at the next start");
}

/// The app dies while recording: the audio is found again.
#[test]
fn an_interrupted_recording_is_recovered() {
    let dir = Arc::new(Scratch::new("recover"));
    let broken = dir.path().join("takes/20260101-000000");
    std::fs::create_dir_all(&broken).unwrap();
    let mut w = codec::WavWriter::create(&broken.join("original.wav"), false).unwrap();
    w.write(&speech(140.0, 5.0, 0.3, 1)).unwrap();
    w.flush().unwrap();
    std::fs::create_dir_all(dir.path().join("takes/other")).unwrap();
    std::fs::write(dir.path().join("takes/other/notes.txt"), b"not a recording").unwrap();
    let mut r = Rig::bare(dir, ToneStudio::default());
    r.settle();
    let s = r.state();
    assert_eq!((s.takes.len(), s.takes[0].seconds), (1, 5.0));
    assert!(r.notice(|p| matches!(p, Problem::TakeUnreadable(_))).is_some(), "the other one is mentioned");
}

/// Trying out voices for months must not end in "too many versions".
#[test]
fn previews_start_over_when_there_are_too_many() {
    let dir = Arc::new(Scratch::new("many"));
    let folder = dir.path().join("takes/20260101-000000");
    std::fs::create_dir_all(&folder).unwrap();
    for f in ["original.wav", "x.wav"] {
        codec::write(&folder.join(f), &speech(140.0, 1.0, 0.3, 1), Format::Wav, false).unwrap();
    }
    let version = |i: i32| format!(r#"{{"sound": {{"voice": "mock1", "tuning": {{"offset": {i}}}}}, "file": "x.wav"}}"#);
    let versions = (1..=255).map(version).collect::<Vec<_>>().join(",");
    let notes = format!(r#"{{"name": "First", "created": 1, "seconds": 1.0, "pitch": null, "overview": [], "versions": [{versions}]}}"#);
    std::fs::write(folder.join("take.json"), notes).unwrap();
    std::fs::write(dir.path().join("settings.json"), r#"{"version": 1, "welcomed": true, "first_take": "20260101-000000"}"#).unwrap();
    let mut r = Rig::bare(dir, ToneStudio::default());
    r.sim.plug(output(PHONES));
    r.settle();
    assert_eq!(r.state().takes[0].versions.len(), 255);
    r.send(Preview(voice(4)));
    r.until("plays", |s| s.player.playing && s.player.side == Side::Version(0));
    assert_eq!(r.state().takes[0].versions.len(), 1);
}

// ---- files ----------------------------------------------------------------------------------------

#[test]
fn the_file_queue() {
    let mut r = Rig::new();
    let files = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/files");
    codec::write(&r.data("talk.wav"), &speech(200.0, 8.0, 0.3, 1), Format::Wav, false).unwrap();
    std::fs::write(r.data("notes.txt"), "not a sound").unwrap();
    let list = vec![files.join("tone.mp3"), r.data("talk.wav"), r.data("notes.txt"), files.join("tone.m4a"), files.join("tone.opus")];
    r.send(ConvertFiles(list, sound(4), Format::Flac));
    r.send(CancelFile(4));
    let done = |p: &Progress| matches!(p, Progress::Done | Progress::Failed(_));
    let s = r.until("queue is through", |s| s.files.len() == 5 && s.files.iter().all(|f| done(&f.progress)));
    let ok: Vec<bool> = s.files.iter().map(|f| f.progress == Progress::Done).collect();
    assert_eq!(ok, [true, true, false, false, true]);
    assert_eq!(s.files[3].progress, Progress::Failed("Cancelled.".into()));
    let talk = s.files[1].result.clone().unwrap();
    assert_eq!(talk, r.data("Exports/talk - Mock4.flac"));
    assert!(codec::is_synthetic(&talk).unwrap());
    let x = samples(&talk);
    assert_eq!((x.len(), who(&x[96_000..144_000])), (8 * 48_000, Some(4)));
    assert!(matches!(r.notice(|p| matches!(p, Problem::FileFailed { .. })), Some(Problem::FileFailed { id: 3, .. })));

    // The file was replaced by a good one: try again.
    std::fs::copy(r.data("talk.wav"), r.data("notes.txt")).unwrap();
    r.fix(|p| matches!(p, Problem::FileFailed { .. }));
    r.until("retried", |s| s.files[2].progress == Progress::Done);
    r.send(ForgetFile(1));
    r.run(0.04);
    assert_eq!(r.state().files.len(), 4);
    assert!(r.data("Exports/tone - Mock4.flac").exists(), "forgetting never deletes");
}

// ---- soundboard -------------------------------------------------------------------------------------

#[test]
fn soundboard() {
    let mut r = Rig::new();
    let tone = |hz: f64| (0..96_000).map(|i| (0.2 * (std::f64::consts::TAU * hz * i as f64 / 48_000.0).sin()) as f32).collect::<Vec<_>>();
    codec::write(&r.data("Horn.wav"), &tone(1950.0), Format::Wav, false).unwrap();
    codec::write(&r.data("Bell.wav"), &tone(2350.0), Format::Wav, false).unwrap();
    std::fs::write(r.data("bad.mp3"), [0; 100]).unwrap();
    for f in ["Horn.wav", "Bell.wav", "bad.mp3"] {
        r.send(AddPad(r.data(f)));
        r.settle();
    }
    let s = r.state();
    assert_eq!(s.board.pads.iter().map(|p| (p.id, p.name.as_str(), p.seconds)).collect::<Vec<_>>(), [(1, "Horn", 2.0), (2, "Bell", 2.0)]);
    assert!(matches!(r.notice(|p| matches!(p, Problem::Unusable { .. })), Some(Problem::Unusable { name, .. }) if name == "bad.mp3"));

    // Not live: only the user hears it.
    r.send(PlayPad(1));
    r.run(0.5);
    assert!(r.state().board.pads[0].playing && r.others().is_empty());
    assert!(amplitude(&r.phones()[12_000..], 1950.0) > 0.02);
    r.run(2.0);
    assert!(!r.state().board.pads[0].playing);

    // Live: others hear it beside the voice, which steps back. Separate volumes.
    r.say(hum(90));
    r.send(SetVolumes(Volumes { others: 1.0, me: 0.25, duck_db: 12.0 }));
    r.go_live(3);
    // Until the loudness has settled.
    r.run(6.0);
    r.forget();
    r.run(0.5);
    let voice_alone = amplitude(&r.others(), ToneStudio::tone(3));
    r.send(PlayPad(1));
    r.send(PlayPad(2));
    r.run(0.7);
    r.forget();
    r.run(0.5);
    let (others, me) = (r.others(), r.phones());
    let (horn, bell) = (amplitude(&others, 1950.0), amplitude(&others, 2350.0));
    assert!(horn > 0.05 && (bell / horn - 1.0).abs() < 0.1, "equally loud: {horn} {bell}");
    assert!((amplitude(&me, 1950.0) / horn - 0.25).abs() < 0.02);
    assert_eq!(amplitude(&me, ToneStudio::tone(3)).max(1e-3), 1e-3, "sounds, but not the own voice");
    let ducked = level::db((amplitude(&others, ToneStudio::tone(3)) / voice_alone) as f32);
    assert!((ducked + 12.0).abs() < 0.5, "{ducked} dB");
    assert!(r.state().board.pads.iter().all(|p| p.playing));

    r.send(StopSounds);
    r.run(0.6);
    r.forget();
    r.run(0.5);
    let x = r.others();
    assert!(amplitude(&x, 1950.0) < 1e-3 && (amplitude(&x, ToneStudio::tone(3)) / voice_alone - 1.0).abs() < 0.02);
    assert!(r.state().board.pads.iter().all(|p| !p.playing));

    // Loops until it is stopped.
    r.send(EditPad { id: 2, name: "Bell".into(), folder: "Fun".into(), volume: 0.5, looped: true });
    r.send(PlayPad(2));
    r.run(5.0);
    assert!(r.state().board.pads[1].playing);
    r.send(StopPad(2));
    r.run(0.5);
    assert!(!r.state().board.pads[1].playing);
    r.send(DeletePad(1));
    r.settle();
    r.run(1.0);
    r.settle();

    // Pads and their sounds are there again after a restart; a missing file is shown.
    std::fs::remove_file(r.data("sounds/2.wav")).unwrap();
    let dir = r.dir.clone();
    r.manual.quit();
    let mut r = Rig::bare(dir, ToneStudio::default());
    r.settle();
    let s = r.state();
    let Pad { id, folder, broken, .. } = &s.board.pads[0];
    assert_eq!((s.board.pads.len(), *id, folder.as_str(), *broken), (1, 2, "Fun", true));
}

// ---- voices of one's own ----------------------------------------------------------------------------

#[test]
fn blending_voices() {
    let mut r = Rig::new();
    r.send(Blend { parts: vec![(voice(2), 1.0)], name: "One".into() });
    r.run(0.1);
    assert!(r.notice(|p| matches!(p, Problem::CannotDo(_))).is_some());
    r.send(Blend { parts: vec![(voice(1), 1.0), (voice(5), 3.0)], name: "Mix".into() });
    let s = r.until("blended", |s| s.library.voices.len() == 13);
    let v = s.library.voices.last().unwrap().clone();
    assert_eq!((v.info.kind, v.info.name.as_str()), (Kind::Blended, "Mix"));
    // Between 100 and 160 Hz, three quarters of the way in octaves.
    assert!((v.info.pitch.median - 142.3).abs() < 0.1, "{:?}", v.info.pitch);
    r.settle();
    r.say(hum(60));
    r.send(Choose(v.info.id.clone()));
    r.send(Power(true));
    r.until("live", |s| s.live.silent.is_none());
    r.run(0.4);
    r.forget();
    r.run(0.5);
    let mix = 0.25 * ToneStudio::tone(1) + 0.75 * ToneStudio::tone(5);
    assert!(amplitude(&r.others(), mix) > 0.1);

    let dir = r.dir.clone();
    r.manual.quit();
    let mut r = Rig::bare(dir, ToneStudio::default());
    r.settle();
    assert_eq!(r.state().library.voices.len(), 13, "kept");
    r.send(DeleteVoice(voice(1)));
    r.send(DeleteVoice(v.info.id.clone()));
    r.settle();
    let s = r.state();
    assert_eq!(s.library.voices.len(), 12, "only one's own voices can be deleted");
    assert!(s.sound.is_some(), "another one takes over");
    assert!(std::fs::read_dir(r.data("voices")).unwrap().next().is_none());
}

/// A clone needs the person: the phrase is new every time, read live, and kept with the voice.
#[test]
fn cloning_needs_consent() {
    let mut r = Rig::new();
    r.send(CloneStart { name: "Me".into(), whose: Whose::Mine });
    r.run(0.4);
    let s = r.state();
    let CloneStage::Consent { phrase } = s.cloning.clone().unwrap().stage else { panic!("{:?}", s.cloning) };
    assert!(phrase.starts_with("I agree") && s.reading.as_ref().unwrap().line == phrase);
    // Not without the phrase.
    codec::write(&r.data("sample.wav"), &speech(120.0, 12.0, 0.3, 5), Format::Wav, false).unwrap();
    r.send(CloneAddFile(r.data("sample.wav")));
    r.send(CloneFinish);
    r.run(0.1);
    assert!(matches!(r.state().cloning.as_ref().unwrap().stage, CloneStage::Consent { .. }));
    // Two words are not the sentence.
    r.say(speech(120.0, 2.2, 0.3, 1));
    r.until("refused", |s| matches!(s.cloning.as_ref().unwrap().stage, CloneStage::Refused(_)));
    r.send(CloneMore);
    r.run(0.4);
    let CloneStage::Consent { phrase: again } = r.state().cloning.clone().unwrap().stage else { panic!() };
    assert_ne!(again, phrase, "new words");
    r.say(speech(120.0, 9.0, 0.3, 1));
    let s = r.until("agreed", |s| s.cloning.as_ref().unwrap().stage == CloneStage::Samples);
    assert!(s.cloning.as_ref().unwrap().speech > 8.0);

    // Somebody else's recording, and one that is a synthetic voice, are refused. One's own is added.
    codec::write(&r.data("other.wav"), &speech(230.0, 8.0, 0.3, 5), Format::Wav, false).unwrap();
    codec::write(&r.data("fake.wav"), &speech(120.0, 8.0, 0.3, 5), Format::Wav, true).unwrap();
    for f in ["other.wav", "fake.wav"] {
        r.send(CloneAddFile(r.data(f)));
        r.settle();
        assert!(matches!(r.notice(|p| matches!(p, Problem::Unusable { .. })), Some(Problem::Unusable { name, .. }) if name == f));
    }
    r.send(CloneAddFile(r.data("sample.wav")));
    r.settle();
    assert!((19.0..23.0).contains(&r.state().cloning.as_ref().unwrap().speech), "{:?}", r.state().cloning);
    r.send(CloneFinish);
    let s = r.until("made", |s| s.cloning.is_none());
    let v = s.library.voices.last().unwrap().clone();
    assert_eq!((v.info.kind, v.info.name.as_str()), (Kind::Cloned, "Me"));
    assert!((v.info.pitch.median / 120.0 - 1.0).abs() < 0.05);
    assert!(v.info.provenance.consent.contains(&again));
    r.settle();
    assert!(r.data("voices").join(&*v.info.id.0).join("consent.wav").exists());

    r.send(CloneStart { name: "No".into(), whose: Whose::TheirsWithConsent });
    r.run(0.2);
    r.send(CloneCancel);
    r.run(0.1);
    assert!(r.state().cloning.is_none() && r.state().reading.is_none());
}

// ---- presets, shortcuts, settings ---------------------------------------------------------------------

#[test]
fn presets_and_tunings() {
    let mut r = Rig::new();
    r.send(Choose(voice(3)));
    r.send(Offset(2.0));
    r.send(Expression(5.0));
    r.send(SavePreset("Lively".into()));
    r.send(Choose(voice(4)));
    r.run(0.04);
    assert_eq!(r.state().sound, Some(sound(4)), "every voice has its own adjustments");
    r.send(Choose(voice(3)));
    r.run(0.04);
    assert_eq!(r.state().sound.as_ref().unwrap().tuning.offset, 2.0);
    r.send(ResetTuning);
    r.run(0.04);
    assert_eq!(r.state().sound, Some(sound(3)));
    r.send(Choose(voice(5)));
    r.send(UsePreset(1));
    r.run(0.04);
    let s = r.state().sound.clone().unwrap();
    assert_eq!((s.voice, s.tuning.offset, s.tuning.expression), (voice(3), 2.0, 1.0));
    r.send(RenamePreset(1, "Calm".into()));
    r.run(0.04);
    assert_eq!(r.state().presets[0].name, "Calm");
    r.send(DeletePreset(1));
    r.run(0.04);
    assert!(r.state().presets.is_empty());
}

#[test]
fn shortcuts() {
    let mut r = Rig::new();
    let press = |r: &mut Rig, action, pressed| {
        r.send(Hotkey { action, pressed });
        r.run(0.1);
    };
    r.send(Favourite(voice(6), true));
    r.send(Favourite(voice(2), true));
    press(&mut r, HotAction::Power, true);
    assert!(!r.state().live.on, "off until the user agrees");
    r.send(EnableHotkeys(true));
    press(&mut r, HotAction::Power, true);
    press(&mut r, HotAction::Power, false);
    assert!(r.state().live.on, "the release of a switch does nothing");
    press(&mut r, HotAction::Favourite(2), true);
    assert_eq!(r.state().sound.as_ref().unwrap().voice, voice(2));
    press(&mut r, HotAction::Favourite(9), true);
    press(&mut r, HotAction::Mute, true);
    assert!(r.state().live.muted);
    press(&mut r, HotAction::Mute, true);
    assert!(!r.state().live.muted);
    press(&mut r, HotAction::HearMyself, true);
    assert_ne!(r.state().live.hear, Hear::Off);

    // Push to mute.
    let chord = |s| Chord::parse(s).unwrap();
    r.send(Bind(Binding { chord: chord("F6"), action: HotAction::Mute, mode: HotMode::Hold }));
    press(&mut r, HotAction::Mute, true);
    assert!(r.state().live.muted);
    press(&mut r, HotAction::Mute, false);
    assert!(!r.state().live.muted);
    let power = r.state().hotkeys.bindings.iter().find(|b| b.action == HotAction::Power).unwrap().chord.clone();
    r.send(Bind(Binding { chord: power, action: HotAction::StopSounds, mode: HotMode::Press }));
    r.run(0.04);
    assert_eq!(r.notice(|p| matches!(p, Problem::ShortcutTaken { .. })), Some(Problem::ShortcutTaken { with: "Voice on or off".into() }));
    r.send(ResetHotkeys);
    r.run(0.04);
    assert_eq!(*r.state().hotkeys, Hotkeys { enabled: true, ..Default::default() });
}

#[test]
fn settings_are_remembered_and_repaired() {
    let mut r = Rig::new();
    r.settle();
    for c in [Favourite(voice(5), true), Choose(voice(8)), Offset(-3.0), SetVolumes(Volumes { others: 0.3, ..Default::default() }), Private { uid: "x".into(), private: true }, AllVoices(true)] {
        r.send(c);
    }
    r.run(1.0);
    r.settle();
    assert!(r.data("settings.json").exists(), "saved without being asked");
    r.send(Favourite(voice(6), true));
    r.run(0.02);
    let dir = r.dir.clone();
    r.manual.quit();
    let mut r = Rig::bare(dir.clone(), ToneStudio::default());
    r.settle();
    let s = r.state();
    assert_eq!(*s.library.favourites, [voice(5), voice(6)], "the last change was saved while quitting");
    assert_eq!((s.sound.as_ref().unwrap().tuning.offset, s.board.volumes.others), (-3.0, 0.3));
    assert!(s.library.all, "the whole library stays open");
    assert!(s.notices.is_empty(), "{:?}", s.notices);
    r.manual.quit();

    // The version before the best voices knew nothing of them.
    let file = dir.path().join("settings.json");
    let now = std::fs::read_to_string(&file).unwrap();
    let old = now.replace("\"all_voices\": true,", "").replace("\"all_voices\":true,", "");
    assert!(old.len() < now.len());
    std::fs::write(&file, old).unwrap();
    let mut r = Rig::bare(dir.clone(), ToneStudio::default());
    r.settle();
    let s = r.state();
    assert_eq!((&s.sound.as_ref().unwrap().voice, s.library.favourites.len(), s.library.all), (&voice(8), 2, false));
    assert!(s.notices.is_empty(), "{:?}", s.notices);
    r.manual.quit();

    std::fs::write(dir.path().join("settings.json"), "{ \"voice\":").unwrap();
    let mut r = Rig::bare(dir.clone(), ToneStudio::default());
    r.settle();
    let Some(Problem::SettingsRepaired(kept)) = r.notice(|p| matches!(p, Problem::SettingsRepaired(_))) else { panic!("not mentioned") };
    assert!(kept.exists());
    assert_eq!(r.state().sound.as_ref().unwrap().voice, voice(8), "from the backup");

    r.send(Search(Query { favourites: true, ..Default::default() }));
    r.run(0.04);
    assert!(r.state().library.shown.iter().all(|v| r.state().library.favourites.contains(v)));
}

/// A folder that cannot be written: said once, and everything else works.
#[test]
fn nothing_can_be_saved() {
    let dir = Arc::new(Scratch::new("full"));
    std::fs::write(dir.path().join("takes"), "a file where the folder should be").unwrap();
    std::fs::create_dir(dir.path().join("settings.json")).unwrap();
    let mut r = Rig::bare(dir, ToneStudio::default());
    r.send(Favourite(voice(1), true));
    r.run(1.0);
    r.settle();
    assert!(r.notice(|p| matches!(p, Problem::CannotSave { .. })).is_some());
    r.send(Record(true));
    r.run(1.0);
    r.settle();
    assert!(r.notice(|p| matches!(p, Problem::RecordingFailed(_))).is_some());
    assert_eq!(r.state().recording, None);
}

/// The real thing with its own thread: commands in, snapshots and wake-ups out, saved on the way out.
#[test]
fn on_its_own_thread() {
    use std::time::{Duration, Instant, SystemTime};
    use vc_core::{Config, Core};
    let dir = Scratch::new("thread");
    let sim = vc_audio::sim::SimBackend::new(1);
    let (tx, rx) = std::sync::mpsc::channel();
    let started = Instant::now();
    let core = Core::start(Config {
        backend: Arc::new(sim), studio: Arc::new(MockStudio::default()), clock: Arc::new(SystemTime::now), data: dir.path().join("data"),
        wake: Arc::new(move || _ = tx.send(())),
    });
    assert!(started.elapsed() < Duration::from_millis(100));
    let wait = |what: &str, so: &dyn Fn(&vc_core::State) -> bool| {
        while !so(&core.state()) {
            rx.recv_timeout(Duration::from_secs(10)).unwrap_or_else(|_| panic!("no wake-up for {what}"));
        }
    };
    wait("the library", &|s| s.library.voices.len() == 12);
    let sent = Instant::now();
    core.send(Command::Favourite(voice(3), true));
    wait("a favourite", &|s| s.library.favourites.len() == 1);
    println!("command to snapshot: {:?}", sent.elapsed());
    let seen: Vec<u64> = (0..3).map(|_| core.state().revision).collect();
    assert!(seen.windows(2).all(|w| w[0] <= w[1]));
    drop(core);
    assert!(std::fs::read_to_string(dir.path().join("data/settings.json")).unwrap().contains("mock3"));
}

/// The user's pitch is the middle of what was read, whoever reads.
#[test]
fn own_pitch_is_remembered_as_a_range() {
    let mut r = Rig::new();
    welcome(&mut r, 210.0);
    let PitchRange { low, median, high } = r.state().own_pitch.unwrap();
    assert!(low < median && median < high && (median / 210.0 - 1.0).abs() < 0.05, "{low} {median} {high}");
}

/// A blend is heard before it is kept, follows its parts, and leaves nothing behind.
#[test]
fn trying_a_blend() {
    let mut r = Rig::new();
    r.send(ReadLine);
    r.run(0.4);
    r.say(speech(150.0, 6.0, 0.3, 2));
    r.until("read", |s| !s.takes.is_empty() && s.takes[0].versions.len() == 6);
    r.settle();
    let count = r.state().takes[0].versions.len();
    let half = |x: f32| TryBlend(vec![(voice(1), 1.0), (voice(5), x)]);
    let draft = |s: &vc_core::State| s.takes[0].versions.last().filter(|v| is_draft(&v.sound.voice)).cloned();
    r.send(Loop(true));
    r.send(half(1.0));
    r.until("heard", |s| s.player.playing && draft(s).is_some());
    let one = draft(&r.state()).unwrap().sound.voice;
    r.run(1.0);
    let at = r.core.meters().position();
    // Another mixture goes on at the same place, and only the last of several counts.
    r.send(half(2.0));
    r.send(half(3.0));
    r.until("the next one is heard", |s| draft(s).is_some_and(|v| v.sound.voice != one && v.progress == Progress::Done));
    r.settle();
    r.run(0.2);
    let s = r.state();
    assert!(s.player.playing && r.core.meters().position() > at, "{} after {at}", r.core.meters().position());
    assert_eq!(s.takes[0].versions.iter().filter(|v| is_draft(&v.sound.voice)).count(), 2);
    assert!(s.library.voices.iter().all(|v| !is_draft(&v.info.id)), "it is in no list");
    r.send(TryBlend(vec![]));
    r.run(0.1);
    r.settle();
    let s = r.state();
    assert_eq!((s.takes[0].versions.len(), s.player.playing), (count, false));
    // The other versions can still be played.
    r.send(Play(s.takes[0].id.clone(), Side::Version(3)));
    r.until("plays", |s| s.player.playing && s.player.side == Side::Version(3));
    let files = std::fs::read_dir(r.dir.path().join("takes").join(&s.takes[0].id.0)).unwrap().count();
    assert_eq!(files, count + 2, "the original, the notes and one file for every voice");
}

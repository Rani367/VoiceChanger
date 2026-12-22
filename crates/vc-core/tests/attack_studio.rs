//! Attacks on takes, files, cloning, settings and quitting. Nearly every test here failed once.

mod common;

use common::*;
use std::{
    path::Path,
    sync::{Arc, atomic::Ordering::*},
    time::{Duration, Instant},
};
use vc_audio::{Backend, sim::Rng};
use vc_core::{
    Command::*, Problem,
    chain::Cleanup,
    codec::{self, Format},
    keys::{Binding, Chord, HotAction, HotMode},
    state::{CloneStage, Progress, Side, Sound, TakeId, Whose},
    store::{Scratch, free_name},
    testing::{ToneStudio, speech},
};
use vc_voice::VoiceId;

fn sound(i: usize) -> Sound {
    Sound { voice: voice(i), tuning: Default::default() }
}

/// A WAV file by hand, to get what our own writer never makes. `kind` 1 is integer, 3 is float.
fn wav(kind: u16, bits: u16, channels: u16, rate: u32, data: &[u8]) -> Vec<u8> {
    let mut h = Vec::from(*b"RIFF");
    h.extend((36 + data.len() as u32).to_le_bytes());
    h.extend(b"WAVEfmt ");
    h.extend(16u32.to_le_bytes());
    h.extend(kind.to_le_bytes());
    h.extend(channels.to_le_bytes());
    h.extend(rate.to_le_bytes());
    h.extend(rate.wrapping_mul((channels * bits / 8) as u32).to_le_bytes());
    h.extend((channels * bits / 8).to_le_bytes());
    h.extend(bits.to_le_bytes());
    h.extend(b"data");
    h.extend((data.len() as u32).to_le_bytes());
    h.extend(data);
    h
}

fn floats(x: &[f32]) -> Vec<u8> {
    x.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn import(r: &mut Rig, name: &str, seconds: f32) -> TakeId {
    codec::write(&r.data(name), &speech(140.0, seconds, 0.3, 1), Format::Wav, false).unwrap();
    let before = r.state().takes.len();
    r.send(AddTake(r.data(name)));
    r.until("imported", |s| s.takes.len() == before + 1).takes[0].id.clone()
}

fn restart(mut r: Rig) -> Rig {
    let dir = r.dir.clone();
    r.manual.quit();
    drop(r);
    let mut r = Rig::bare(dir, ToneStudio::default());
    r.settle();
    r
}

/// How large the interface is drawn is remembered.
#[test]
fn the_size_of_the_interface_is_remembered() {
    let mut r = Rig::new();
    r.send(SetSize(vc_core::state::Size::Larger));
    r.run(0.1);
    assert_eq!(restart(r).state().size, vc_core::state::Size::Larger);
}

// ---- recording ----------------------------------------------------------------------------------------

/// Stop and start again at once: the end of the first recording must not end the second.
#[test]
fn a_second_recording_right_after_the_first() {
    let mut r = Rig::new();
    r.say(hum(60));
    r.go_live(3);
    r.send(Record(true));
    r.run(2.0);
    r.send(Record(false));
    r.send(Record(true));
    r.run(0.1);
    r.until("the first is stored", |s| s.takes.len() == 1);
    r.run(3.0);
    assert!(r.state().recording.is_some(), "the second recording was ended by the first");
    r.send(Record(false));
    let s = r.until("both", |s| s.takes.len() == 2);
    assert!(s.takes.iter().any(|t| (3.0..6.0).contains(&t.seconds)), "{:?}", s.takes.iter().map(|t| t.seconds).collect::<Vec<_>>());
}

/// Quitting in the middle of a recording keeps all of it, with its name and its voice.
#[test]
fn quitting_while_recording() {
    let mut r = Rig::new();
    r.say(hum(60));
    r.go_live(3);
    r.send(Record(true));
    r.run(3.5);
    let r = restart(r);
    let t = r.state().takes.first().expect("the recording is there").clone();
    assert_eq!((t.name.as_str(), t.versions.len()), ("Take 1", 1), "{t:?}");
    assert!((3.4..3.6).contains(&t.seconds), "{} s", t.seconds);
}

/// The notes of a long recording are made on the way, so that quitting does not have to wait for them.
#[test]
fn a_long_recording_ends_quickly() {
    let mut r = Rig::new();
    r.say(speech(120.0, 200.0, 0.3, 1));
    r.send(Record(true));
    // Four minutes in steps of 20 s, which is what is still on the tape.
    for _ in 0..12 {
        r.manual.step();
        r.sim.sleep(Duration::from_secs(20));
    }
    r.manual.step();
    // The writer catches up.
    std::thread::sleep(Duration::from_millis(1500));
    let t = Instant::now();
    r.send(Record(false));
    let s = r.until("stored", |s| s.takes.len() == 1);
    let took = t.elapsed();
    let x = codec::read(&r.data("takes").join(&s.takes[0].id.0).join("original.wav"), |_| true).unwrap().samples;
    let t = Instant::now();
    let whole = vc_core::pitch::of(&x).unwrap();
    println!("{} s stored in {took:?}, measuring them takes {:?}", s.takes[0].seconds, t.elapsed());
    assert!(took < t.elapsed() / 3, "{took:?}");
    let p = s.takes[0].pitch.unwrap();
    assert!((p.median / whole.median - 1.0).abs() < 0.01, "{p:?} {whole:?}");
    let (a, b) = (&s.takes[0].overview, vc_core::level::overview(&x, 400));
    assert!(a.len() == b.len() && a.iter().zip(&b).all(|(a, b)| (a - b).abs() < 0.12), "the picture is another one");
}

/// A recording in which nothing arrived leaves nothing behind, and nothing to complain about for ever.
#[test]
fn an_empty_recording_leaves_no_trace() {
    let mut r = Rig::new();
    r.send(Record(true));
    r.send(Record(false));
    r.settle();
    assert!(r.state().takes.is_empty());
    let folders = std::fs::read_dir(r.data("takes")).map_or(0, |d| d.count());
    let r = restart(r);
    assert!(r.notice(|p| matches!(p, Problem::TakeUnreadable(_))).is_none(), "a broken take is reported at every start");
    assert_eq!(folders, 0);
}

/// The same failure twice is said twice, even if the first message was closed.
#[test]
fn failures_are_reported_every_time() {
    let mut r = Rig::new();
    std::fs::write(r.data("bad.wav"), "no").unwrap();
    r.send(ConvertFiles(vec![r.data("bad.wav")], sound(1), Format::Wav));
    let failed = |p: &Problem| matches!(p, Problem::FileFailed { .. });
    for k in 0..2 {
        r.settle();
        assert!(r.notice(failed).is_some(), "time {k}");
        r.send(Dismiss(r.state().notices[0].id));
        r.send(RetryFile(1));
    }
    let nobody = |p: &Problem| matches!(p, Problem::RecordingFailed(_));
    for k in 0..2 {
        r.settle();
        r.send(ReadLine);
        r.run(0.1);
        r.until("given up", |s| s.reading.is_none());
        assert!(r.notice(nobody).is_some(), "reading {k}");
        let id = r.state().notices.iter().find(|n| nobody(&n.problem)).unwrap().id;
        r.send(Dismiss(id));
    }
}

/// A take that cannot be moved to the bin is still there, so it is still shown.
#[test]
fn a_take_that_cannot_be_deleted_stays() {
    let mut r = Rig::new();
    let id = import(&mut r, "talk.wav", 2.0);
    r.settle();
    std::fs::write(r.data("trash"), "a file where the bin should be").unwrap();
    r.send(DeleteTake(id.clone()));
    r.settle();
    assert_eq!(r.state().takes.iter().map(|t| t.id.clone()).collect::<Vec<_>>(), [id]);
    assert!(r.notice(|p| matches!(p, Problem::CannotSave { .. })).is_some());
}

/// Deleting twice deletes once, and an identifier that is no take touches nothing.
#[test]
fn deleting_what_is_not_there() {
    let mut r = Rig::new();
    let id = import(&mut r, "talk.wav", 2.0);
    r.send(DeleteTake(TakeId(String::new())));
    r.settle();
    assert!(r.data("takes").join(&id.0).join("take.json").exists(), "all takes went to the bin");
    r.send(DeleteTake(id.clone()));
    r.send(DeleteTake(id));
    r.settle();
    let problems: Vec<_> = r.state().notices.iter().map(|n| n.problem.clone()).collect();
    assert!(matches!(problems[..], [Problem::TakeDeleted(_)]), "{problems:?}");
}

// ---- voices of one's own ----------------------------------------------------------------------------------

/// Reads the consent phrase in a voice of `hz`.
fn agree(r: &mut Rig, hz: f32) {
    r.send(CloneStart { name: "Me".into(), whose: Whose::Mine });
    r.run(0.4);
    r.say(speech(hz, 9.0, 0.3, 1));
    r.until("agreed", |s| s.cloning.as_ref().is_some_and(|c| c.stage == CloneStage::Samples));
    r.run(0.1);
}

/// A sample added to a clone that was cancelled must not slip into the next one, before its phrase
/// was even read and without a comparison with the reader.
#[test]
fn samples_of_a_cancelled_clone_are_gone() {
    let mut r = Rig::new();
    agree(&mut r, 120.0);
    codec::write(&r.data("long.wav"), &speech(120.0, 60.0, 0.3, 5), Format::Wav, false).unwrap();
    r.send(CloneAddFile(r.data("long.wav")));
    r.manual.step();
    r.send(CloneCancel);
    r.send(CloneStart { name: "Her".into(), whose: Whose::Mine });
    r.settle();
    let c = r.state().cloning.clone().unwrap();
    assert!(matches!(c.stage, CloneStage::Consent { .. }) && c.speech == 0.0, "{c:?}");
}

/// A clone that was cancelled while it was made does not appear, and does not end the next one.
#[test]
fn a_cancelled_clone_is_not_kept() {
    let mut r = Rig::new();
    agree(&mut r, 120.0);
    let voices = r.state().library.voices.len();
    r.send(CloneFinish);
    r.manual.step();
    assert_eq!(r.state().cloning.as_ref().unwrap().stage, CloneStage::Making);
    r.send(CloneMore);
    r.send(CloneCancel);
    r.send(CloneStart { name: "Her".into(), whose: Whose::Mine });
    r.settle();
    assert_eq!(r.state().library.voices.len(), voices, "it was cancelled");
    assert_eq!(r.state().cloning.as_ref().map(|c| c.name.as_str()), Some("Her"), "the next one goes on");
}

/// A whispered phrase has no pitch, so nobody could say whether a file is by the same person. It
/// used to open the door for any file.
#[test]
fn a_whispered_consent_is_refused() {
    let mut r = Rig::new();
    r.send(CloneStart { name: "Me".into(), whose: Whose::Mine });
    r.run(0.4);
    // The loudness of speech on noise.
    let mut rng = Rng::new(4);
    let mut level = 0.0f32;
    let whisper = speech(120.0, 9.0, 0.3, 1).into_iter().map(|x| {
        level += (x.abs() - level) * 0.002;
        2.0 * level * rng.gauss() as f32
    });
    r.say(whisper.collect());
    let s = r.until("heard", |s| s.reading.is_none());
    r.settle();
    assert!(matches!(s.cloning.as_ref().unwrap().stage, CloneStage::Refused(_)), "{:?}", s.cloning);
    codec::write(&r.data("other.wav"), &speech(230.0, 8.0, 0.3, 5), Format::Wav, false).unwrap();
    r.send(CloneAddFile(r.data("other.wav")));
    r.settle();
    r.send(CloneFinish);
    r.settle();
    assert_eq!(r.state().library.voices.len(), 12, "somebody else was cloned");
}

/// Typing a new name sends many renames. The last one stays, also on disk.
#[test]
fn renaming_quickly_ends_with_the_last_name() {
    let mut r = Rig::new();
    r.send(Blend { parts: vec![(voice(1), 1.0), (voice(5), 1.0)], name: "x".into() });
    let id = r.until("blended", |s| s.library.voices.len() == 13).library.voices[12].info.id.clone();
    for k in 0..40 {
        r.send(RenameVoice(id.clone(), format!("Name {k}")));
    }
    r.settle();
    let r = restart(r);
    assert_eq!(r.state().library.voices[12].info.name, "Name 39");
}

/// Making and deleting at once: a deleted voice does not come back, and quitting loses nothing.
#[test]
fn a_deleted_voice_stays_deleted() {
    for _ in 0..5 {
        let mut r = Rig::new();
        for name in ["gone", "kept"] {
            r.send(Blend { parts: vec![(voice(1), 1.0), (voice(5), 1.0)], name: name.into() });
            r.until("blended", |s| s.library.voices.iter().any(|v| v.info.name == name));
        }
        let gone = r.state().library.voices[12].info.id.clone();
        r.send(RenameVoice(gone.clone(), "still gone".into()));
        r.send(DeleteVoice(gone));
        r.manual.step();
        let r = restart(r);
        let own: Vec<_> = r.state().library.voices[12..].iter().map(|v| v.info.name.clone()).collect();
        assert_eq!(own, ["kept"]);
        assert_eq!(std::fs::read_dir(r.data("voices")).unwrap().count(), 1, "nothing is left of it");
    }
}

/// A voice file from elsewhere claims to be another folder. Deleting that voice must not delete it.
#[test]
fn a_voice_cannot_point_outside_its_folder() {
    let dir = Arc::new(Scratch::new("outside"));
    let mut r = Rig::bare(dir, ToneStudio::default());
    r.send(Blend { parts: vec![(voice(1), 1.0), (voice(5), 1.0)], name: "x".into() });
    let id = r.until("blended", |s| s.library.voices.len() == 13).library.voices[12].info.id.0.to_string();
    r.settle();
    let text = std::fs::read_to_string(r.data("voices").join(&id).join("voice.json")).unwrap();
    std::fs::create_dir_all(r.data("precious")).unwrap();
    for (folder, claims) in [("a", "../precious"), ("b", ""), ("c", "mock1")] {
        std::fs::create_dir_all(r.data("voices").join(folder)).unwrap();
        std::fs::write(r.data("voices").join(folder).join("voice.json"), text.replace(&id, claims)).unwrap();
    }
    let mut r = restart(r);
    for claims in ["../precious", "", "mock1"] {
        r.send(DeleteVoice(VoiceId(claims.into())));
    }
    r.settle();
    assert!(r.data("precious").exists() && r.data("voices").join(&id).exists());
    assert_eq!(r.state().library.voices.len(), 13);
    assert!(r.notice(|p| matches!(p, Problem::Unusable { .. })).is_some());
}

// ---- files --------------------------------------------------------------------------------------------------

/// Conversions are cancelled at any moment, over and over. Each ends as finished or as cancelled, a
/// finished one has its file, and no pieces are left.
#[test]
fn cancelling_versions_at_any_moment() {
    let mut r = Rig::new();
    let id = import(&mut r, "talk.wav", 1.5);
    let mut rng = Rng::new(9);
    let mut finished = 0;
    for k in 0..60 {
        let mut s = sound(k % 12);
        s.tuning.offset = k as f32 / 10.0;
        r.send(Revoice(id.clone(), s));
        r.manual.step();
        std::thread::sleep(Duration::from_micros((rng.uniform() * 40_000.0) as u64));
        r.send(CancelVersion(id.clone(), k));
        r.settle();
        match &r.state().takes[0].versions[k].progress {
            Progress::Done => finished += 1,
            p => assert_eq!(*p, Progress::Failed("Cancelled.".into())),
        }
    }
    println!("{finished} of 60 were faster than the cancel");
    assert!(finished < 60);
    let t = r.state().takes[0].clone();
    let folder = r.data("takes").join(&id.0);
    let done: Vec<_> = t.versions.iter().filter(|v| v.progress == Progress::Done).map(|v| v.file.clone()).collect();
    assert!(done.iter().all(|f| codec::read(&folder.join(f), |_| true).is_ok()));
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), done.len() + 2, "the original, the notes, and one file for each");
}

/// A version is deleted while it is being made, and another one is asked for at once. The end of the
/// first must not touch the second.
#[test]
fn a_new_version_right_after_a_deleted_one() {
    let mut r = Rig::new();
    let id = import(&mut r, "talk.wav", 1.5);
    r.knobs.slow.store(true, Relaxed);
    r.send(Revoice(id.clone(), sound(4)));
    r.until("begun", |s| s.takes[0].versions.first().is_some_and(|v| matches!(v.progress, Progress::Working(_))));
    r.send(DeleteVersion(id.clone(), 0));
    r.send(Revoice(id.clone(), sound(5)));
    r.run(0.1);
    r.knobs.slow.store(false, Relaxed);
    r.settle();
    let v = r.state().takes[0].versions.to_vec();
    assert_eq!(v.iter().map(|v| (v.sound.clone(), v.progress.clone())).collect::<Vec<_>>(), [(sound(5), Progress::Done)]);
    let r = restart(r);
    assert_eq!(r.state().takes[0].versions.len(), 1, "its file was deleted");
}

/// Other programs move the notes of a file behind its sound. It is still a synthetic voice.
#[test]
fn a_synthetic_voice_is_recognised_wherever_the_note_is() {
    let dir = Scratch::new("note");
    let p = dir.path().join("fake.wav");
    codec::write(&p, &speech(120.0, 3.0, 0.3, 5), Format::Wav, true).unwrap();
    let mut x = std::fs::read(&p).unwrap();
    let at = x.windows(4).position(|w| w == b"LIST").unwrap();
    let len = 8 + u32::from_le_bytes(x[at + 4..at + 8].try_into().unwrap()) as usize;
    let note: Vec<u8> = x.drain(at..at + len).collect();
    x.extend(note);
    std::fs::write(&p, x).unwrap();
    assert!(codec::read(&p, |_| true).is_ok() && codec::is_synthetic(&p).unwrap());
}

/// The same export several times at once makes several complete files.
#[test]
fn exports_at_the_same_time() {
    let mut r = Rig::new();
    let id = import(&mut r, "talk.wav", 4.0);
    for _ in 0..6 {
        r.send(ExportTake(id.clone(), Side::Original));
    }
    r.settle();
    let files: Vec<_> = std::fs::read_dir(r.data("Exports")).unwrap().map(|e| e.unwrap().path()).collect();
    assert_eq!(files.len(), 6, "{files:?}");
    for f in &files {
        assert_eq!(codec::read(f, |_| true).map(|a| a.samples.len()), Ok(4 * 48_000), "{f:?}");
    }
    assert!(r.notice(|p| matches!(p, Problem::CannotSave { .. })).is_none());
}

/// Names that a file system refuses: too long in bytes, and devices of Windows.
#[test]
fn names_every_system_accepts() {
    let mut r = Rig::new();
    let id = import(&mut r, "talk.wav", 2.0);
    r.send(RenameTake(id.clone(), "🎤".repeat(100)));
    r.send(ExportTake(id, Side::Original));
    r.settle();
    assert!(r.notice(|p| matches!(p, Problem::Saved { .. })).is_some(), "{:?}", r.state().notices);
    let dir = Scratch::new("reserved");
    for (name, want) in [("CON", "CON_.wav"), ("aux", "aux_.wav"), ("Com1.x", "Com1_.x.wav"), ("Console", "Console.wav"), ("Come", "Come.wav")] {
        assert_eq!(free_name(dir.path(), name, "wav").unwrap().file_name().unwrap(), want);
    }
}

/// Files whose numbers make no sense are refused or read, but never bring the app down or poison it.
#[test]
fn senseless_audio_files() {
    let mut r = Rig::new();
    let tone: Vec<f32> = (0..48_000).map(|i| (i as f32 * 0.05).sin()).collect();
    let times = |g: f32| floats(&tone.iter().map(|v| v * g).collect::<Vec<_>>());
    let list = [
        ("rate 0", wav(1, 16, 1, 0, &[7; 20_000])),
        ("rate 1", wav(1, 16, 1, 1, &[7; 2_000_000])),
        ("rate 4 GHz", wav(1, 16, 1, u32::MAX, &[7; 20_000])),
        ("odd rate", wav(1, 16, 1, 44_099, &[7; 20_000])),
        ("no channels", wav(1, 16, 0, 48_000, &[7; 20_000])),
        ("3 bits", wav(1, 3, 1, 48_000, &[7; 20_000])),
        ("empty", wav(1, 16, 1, 48_000, &[])),
        ("one sample", wav(1, 16, 1, 48_000, &[7, 7])),
        ("one at 8 kHz", wav(1, 16, 1, 8_000, &[7, 7])),
        ("nothing at all", Vec::new()),
        ("not a number", wav(3, 32, 1, 48_000, &floats(&[f32::NAN; 48_000]))),
        ("enormous", wav(3, 32, 1, 48_000, &times(1e30))),
        ("the largest", wav(3, 32, 2, 48_000, &floats(&[f32::MAX; 48_000]))),
        ("tiny", wav(3, 32, 1, 48_000, &times(1e-30))),
    ];
    for (name, bytes) in &list {
        let p = r.data(&format!("{name}.wav"));
        std::fs::write(&p, bytes).unwrap();
        r.send(AddPad(p.clone()));
        r.send(AddTake(p.clone()));
        r.send(ConvertFiles(vec![p], sound(2), Format::Wav));
        let started = Instant::now();
        r.settle();
        r.until("converted or refused", |s| s.files.iter().all(|f| matches!(f.progress, Progress::Done | Progress::Failed(_))));
        assert!(started.elapsed() < Duration::from_secs(20), "{name} took {:?}", started.elapsed());
        assert!(r.notice(|p| p.detail().contains("inside the app")).is_none(), "{name}: {:?}", r.state().notices);
    }
    // Whatever was accepted is sound: played live, it leaves the voice intact.
    r.say(hum(60));
    r.go_live(3);
    for p in r.state().board.pads.iter() {
        let x = codec::read(&r.data(&format!("sounds/{}.wav", p.id)), |_| true).unwrap().samples;
        assert!(x.iter().all(|v| v.abs() <= 1.0), "{}: {}", p.name, vc_core::level::peak(&x));
        r.send(PlayPad(p.id));
        r.run(0.2);
    }
    r.send(StopSounds);
    r.run(3.0);
    r.forget();
    r.run(0.5);
    assert_eq!(who(&r.others()), Some(3));
}

/// Damaged files of every format: thousands of small wounds, and no crash, no hang, no nonsense.
#[test]
fn damaged_audio_files() {
    let files = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/files");
    let dir = Scratch::new("wounds");
    codec::write(&dir.path().join("tone.wav"), &speech(140.0, 0.5, 0.3, 1), Format::Wav, true).unwrap();
    let (mut rng, mut crashed, mut slowest) = (Rng::new(5), Vec::new(), (Duration::ZERO, String::new()));
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| ()));
    for name in ["tone.mp3", "tone.m4a", "tone.ogg", "tone.opus", "tone.flac", "tone.wav"] {
        let good = std::fs::read(if name == "tone.wav" { dir.path().join(name) } else { files.join(name) }).unwrap();
        for k in 0..250 {
            let mut x = good.clone();
            // Half of the wounds go to the head, where sizes and rates are.
            let reach = if k % 2 == 0 { x.len().min(300) } else { x.len() };
            for _ in 0..1 + k % 8 {
                let at = (rng.uniform() * reach as f64) as usize;
                x[at] = [0, 0xff, 0x7f, 0x80, (rng.uniform() * 256.0) as u8][(rng.uniform() * 5.0) as usize];
            }
            if k % 5 == 0 {
                x.truncate((rng.uniform() * x.len() as f64) as usize);
            }
            let p = dir.path().join(format!("wound.{}", name.rsplit('.').next().unwrap()));
            std::fs::write(&p, &x).unwrap();
            let t = Instant::now();
            match std::panic::catch_unwind(|| codec::read(&p, |_| true)) {
                Ok(Ok(a)) => {
                    let fine = (4_000..=768_000).contains(&a.rate) && a.samples.iter().all(|v| v.abs() <= 1.0);
                    if !fine {
                        crashed.push(format!("{name} {k}: rate {}, peak {}", a.rate, vc_core::level::peak(&a.samples)));
                    }
                }
                Ok(Err(_)) => {}
                Err(_) => crashed.push(format!("{name} {k}: the decoder panicked")),
            }
            if t.elapsed() > slowest.0 {
                slowest = (t.elapsed(), format!("{name} {k}"));
            }
        }
    }
    std::panic::set_hook(hook);
    println!("1500 damaged files, slowest {slowest:?}");
    assert!(slowest.0 < Duration::from_secs(5), "{slowest:?}");
    assert!(crashed.is_empty(), "{} of 1500: {:#?}", crashed.len(), &crashed[..crashed.len().min(12)]);
}

/// Cancelling a long file works at once at every stage, not only once the voice engine has begun. Only
/// changing the sample rate runs in one piece, and that is quick.
#[test]
fn cancelling_a_long_file_is_quick() {
    let mut r = Rig::new();
    r.send(SetCleanup(Cleanup::Normal));
    // Ten minutes of telephone quality.
    let x: Vec<u8> = speech(140.0, 100.0, 0.3, 1).iter().map(|v| (v * 30_000.0) as i16).flat_map(i16::to_le_bytes).collect();
    std::fs::write(r.data("long.wav"), wav(1, 16, 1, 8_000, &x)).unwrap();
    let t = Instant::now();
    vc_dsp::resample::convert(&vec![0.1; x.len() / 2], 8_000, 48_000);
    let (piece, mut slowest, mut id) = (t.elapsed(), Duration::ZERO, 0);
    for wait in [0, 20, 100, 300, 800] {
        id += 1;
        r.send(ConvertFiles(vec![r.data("long.wav")], sound(2), Format::Wav));
        r.manual.step();
        std::thread::sleep(Duration::from_millis(wait));
        r.manual.step();
        assert!(matches!(r.state().files[0].progress, Progress::Working(_)), "after {wait} ms: {:?}", r.state().files[0].progress);
        let t = Instant::now();
        r.send(CancelFile(id));
        while r.manual.jobs() > 0 {
            std::thread::sleep(Duration::from_millis(1));
            r.manual.step();
        }
        println!("cancelled after {wait} ms in {:?}", t.elapsed());
        slowest = slowest.max(t.elapsed());
        assert_eq!(r.state().files[0].progress, Progress::Failed("Cancelled.".into()));
        r.send(ForgetFile(id));
    }
    println!("slowest cancel {slowest:?}, of which one piece {piece:?}");
    assert!(slowest < 2 * piece + Duration::from_millis(500), "{slowest:?}, but one piece takes {piece:?}");
    assert!(std::fs::read_dir(r.data("Exports")).map_or(0, |d| d.count()) == 0);
}

// ---- settings -----------------------------------------------------------------------------------------------

/// A folder nobody may write to: everything works, and that nothing is saved is said once.
#[cfg(unix)]
#[test]
fn a_read_only_data_folder() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Arc::new(Scratch::new("readonly"));
    std::fs::write(dir.path().join("settings.json"), r#"{"version": 1, "welcomed": true, "voice": "mock3", "favourites": ["mock2"]}"#).unwrap();
    std::fs::create_dir(dir.path().join("takes")).unwrap();
    let allow = |mode| ["", "takes"].iter().for_each(|p| std::fs::set_permissions(dir.path().join(p), PermissionsExt::from_mode(mode)).unwrap());
    allow(0o555);
    let mut r = Rig::bare(dir.clone(), ToneStudio::default());
    r.sim.plug(sink());
    r.settle();
    r.say(hum(60));
    r.go_live(4);
    r.run(1.0);
    r.settle();
    for c in [Record(true), Record(false), SaveLast30, SavePreset("x".into()), Blend { parts: vec![(voice(1), 1.0), (voice(2), 1.0)], name: "x".into() }] {
        r.send(c);
        r.run(0.6);
        r.settle();
    }
    let s = r.state();
    allow(0o755);
    assert_eq!((s.live.silent, s.recording, s.takes.len(), s.presets.len()), (None, None, 0, 1));
    let kinds: Vec<_> = s.notices.iter().map(|n| n.problem.title()).collect();
    assert_eq!(kinds.iter().filter(|t| *t == "Your changes cannot be saved").count(), 1, "{kinds:?}");
    assert!(kinds.iter().any(|t| t == "The recording was not saved"), "{kinds:?}");
    // Written again: the last changes are saved when quitting.
    let r = restart(r);
    assert_eq!((r.state().presets.len(), &*r.state().library.favourites), (1, &[voice(2)][..]));
}

/// Settings of a later version of the app: what is understood is used, and the file is kept before
/// this version writes its own.
#[test]
fn settings_from_the_future() {
    let dir = Arc::new(Scratch::new("future"));
    let text = r#"{"version": 7, "welcomed": true, "voice": "mock3", "cleanup": "Telepathy", "tunings": 5, "hologram": {"on": true}}"#;
    std::fs::write(dir.path().join("settings.json"), text).unwrap();
    let r = Rig::bare(dir, ToneStudio::default());
    r.send(Favourite(voice(1), true));
    let r = restart(r);
    let s = r.state();
    assert_eq!((s.first_run, s.sound.clone(), &*s.library.favourites), (false, Some(sound(3)), &[voice(1)][..]));
    assert_eq!(std::fs::read_to_string(r.data("settings.newer.json")).unwrap(), text);
    assert!(s.notices.is_empty(), "{:?}", s.notices);
}

/// Numbers nobody could have set with the sliders, as a damaged or edited file may contain.
#[test]
fn settings_with_senseless_numbers() {
    let dir = Arc::new(Scratch::new("numbers"));
    let text = r#"{"version": 1, "welcomed": true, "voice": "mock3",
        "own_pitch": {"low": 0.0, "median": 0.0, "high": -5.0},
        "tunings": {"mock3": {"offset": 1e30, "expression": -900.0, "shape": {"size": 77.0, "breath": 1e20}}},
        "gains": {"Built-in Microphone": 1e30}, "volumes": {"others": 1e25, "me": -4.0, "duck_db": -300.0},
        "loads": [0, 4000000000, 7]}"#;
    std::fs::write(dir.path().join("settings.json"), text).unwrap();
    let mut r = Rig::bare(dir, ToneStudio::default());
    r.sim.plug(sink());
    r.sim.plug(output(PHONES));
    r.settle();
    let s = r.state();
    let (t, v) = (&s.sound.as_ref().unwrap().tuning, s.board.volumes);
    assert!(t.offset.abs() <= 24.0 && t.expression.abs() <= 1.0 && t.shape.size.abs() <= 1.0 && t.shape.breath <= 1.0, "{t:?}");
    assert!((0.0..=1.0).contains(&v.others) && (0.0..=1.0).contains(&v.me) && v.duck_db >= 0.0, "{v:?}");
    assert!(s.own_pitch.is_none_or(|p| p.median > 40.0) && s.shift.is_none_or(|x| x.total.is_finite()), "{:?}", s.own_pitch);
    r.say(hum(60));
    r.go_live(3);
    r.run(3.0);
    r.forget();
    r.run(0.5);
    let x = r.others();
    assert_eq!(who(&x), Some(3), "peak {}", vc_core::level::peak(&x));
}

/// The disk was full for a while. The change that could not be saved is saved when quitting.
#[test]
fn a_failed_save_is_tried_again_when_quitting() {
    let dir = Arc::new(Scratch::new("later"));
    let mut r = Rig::bare(dir, ToneStudio::default());
    r.settle();
    let id = import(&mut r, "talk.wav", 2.0);
    r.settle();
    // A folder in place of the file: writing fails.
    let (settings, notes) = (r.data("settings.json"), r.data("takes").join(&id.0).join("take.json"));
    for p in [&settings, &notes] {
        let _ = std::fs::remove_file(p);
        std::fs::create_dir(p).unwrap();
    }
    r.send(Favourite(voice(7), true));
    r.send(RenameTake(id, "Mine".into()));
    r.run(1.0);
    r.settle();
    assert!(r.notice(|p| matches!(p, Problem::CannotSave { .. })).is_some());
    for p in [&settings, &notes] {
        std::fs::remove_dir(p).unwrap();
    }
    let r = restart(r);
    assert_eq!(*r.state().library.favourites, [voice(7)]);
    assert_eq!(r.state().takes[0].name, "Mine");
}

/// Files that cannot be written completely leave no pieces behind. A limit on the size of files stands
/// in for a full disk; it holds for a whole process, so this test starts itself again.
#[cfg(unix)]
#[test]
fn a_full_disk_is_not_littered() {
    const INSIDE: &str = "VC_TEST_FULL_DISK";
    if let Ok(dir) = std::env::var(INSIDE) {
        let dir = Path::new(&dir);
        assert!(vc_core::store::write_atomic(&dir.join("a.json"), &[b'x'; 100_000]).is_err(), "the limit works");
        assert!(codec::write(&dir.join("a.wav"), &[0.1; 100_000], Format::Wav, false).is_err());
        assert!(codec::write(&dir.join("a.flac"), &speech(140.0, 3.0, 0.3, 1), Format::Flac, false).is_err());
        let mut r = Rig::bare(Arc::new(Scratch::new("inside")), ToneStudio::default());
        r.send(AddTake(dir.join("talk.wav")));
        r.settle();
        assert!(r.notice(|p| matches!(p, Problem::Unusable { .. })).is_some(), "{:?}", r.state().notices);
        assert_eq!(std::fs::read_dir(r.data("takes")).unwrap().count(), 0, "an empty take is left");
        return;
    }
    let dir = Scratch::new("disk");
    codec::write(&dir.path().join("talk.wav"), &speech(140.0, 3.0, 0.3, 1), Format::Wav, false).unwrap();
    let out = std::process::Command::new("/bin/sh")
        .args(["-c", "trap '' XFSZ; ulimit -f 20; exec \"$0\" --exact a_full_disk_is_not_littered --nocapture"])
        .arg(std::env::current_exe().unwrap())
        .env(INSIDE, dir.path())
        .output()
        .unwrap();
    assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(left, ["talk.wav"]);
}

/// The shortcut of a deleted preset must not start another one later.
#[test]
fn a_deleted_preset_takes_its_shortcut_along() {
    let mut r = Rig::new();
    r.send(EnableHotkeys(true));
    r.send(Choose(voice(3)));
    r.send(SavePreset("One".into()));
    r.send(Bind(Binding { chord: Chord::parse("F6").unwrap(), action: HotAction::Preset(1), mode: HotMode::Press }));
    r.send(DeletePreset(1));
    r.send(Choose(voice(4)));
    r.send(SavePreset("Two".into()));
    r.send(Choose(voice(5)));
    r.send(Hotkey { action: HotAction::Preset(1), pressed: true });
    r.run(0.1);
    assert_eq!(r.state().sound.as_ref().unwrap().voice, voice(5));
}

/// A sound that takes the number of one that was just deleted keeps its file.
#[test]
fn a_new_pad_after_a_deleted_one() {
    let mut r = Rig::new();
    codec::write(&r.data("a.wav"), &speech(140.0, 0.2, 0.3, 1), Format::Wav, false).unwrap();
    for _ in 0..20 {
        r.send(AddPad(r.data("a.wav")));
        r.until("added", |s| s.board.pads.len() == 1);
        r.send(DeletePad(r.state().board.pads[0].id));
        r.manual.step();
    }
    r.send(AddPad(r.data("a.wav")));
    r.until("added", |s| s.board.pads.len() == 1);
    let r = restart(r);
    assert!(!r.state().board.pads[0].broken, "its file was deleted");
    assert_eq!(std::fs::read_dir(r.data("sounds")).unwrap().count(), 1);
}

// ---- the control thread --------------------------------------------------------------------------------------

/// A bug on the control thread ends the sound. The state must not go on saying that all is well.
#[test]
fn a_crash_of_the_core_is_shown() {
    use std::{sync::atomic::AtomicBool, time::SystemTime};
    use vc_core::{Config, Core};
    let dir = Scratch::new("crash");
    let bad = Arc::new(AtomicBool::new(false));
    let b = bad.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    let core = Core::start(Config {
        backend: Arc::new(vc_audio::sim::SimBackend::new(1)), studio: Arc::new(ToneStudio::default()),
        clock: Arc::new(move || { assert!(!b.load(Relaxed), "the test asked for this"); SystemTime::now() }),
        data: dir.path().join("data"), wake: Arc::new(move || _ = tx.send(())),
    });
    let wait = |what: &str, so: &dyn Fn(&vc_core::State) -> bool| {
        while !so(&core.state()) {
            rx.recv_timeout(Duration::from_secs(5)).unwrap_or_else(|_| panic!("never shown: {what}"));
        }
    };
    core.send(Choose(voice(1)));
    core.send(Power(true));
    wait("on", &|s| s.live.on);
    bad.store(true, Relaxed);
    core.send(Record(true));
    wait("the crash", &|s| !s.live.on && !s.notices.is_empty());
    core.send(Power(true));
}

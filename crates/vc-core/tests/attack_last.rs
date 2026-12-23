//! The last review before the app is relied on: instant changes of the voice under every other command and fault, what the
//! app promises about recordings, first starts that end too early, and settings from an older version.

mod common;

use common::*;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::*},
    },
};
use vc_audio::{Backend, sim::Rng};
use vc_core::{
    Command::{self, *},
    Core, Problem, Work, codec, level,
    state::{Progress, Silent, TakeId},
    store::Scratch,
    testing::{ToneStudio, speech},
};
use vc_voice::{Quality, VoiceId};

fn restart(mut r: Rig) -> Rig {
    let dir = r.dir.clone();
    r.manual.quit();
    drop(r);
    let mut r = Rig::bare(dir, ToneStudio::default());
    r.settle();
    r
}

/// Reads the line of the first start until all six voices are there.
fn welcome(r: &mut Rig) -> TakeId {
    let n = r.state().takes.len();
    r.send(ReadLine);
    r.run(0.4);
    r.say(speech(140.0, 6.0, 0.3, 1));
    let s = r.until("read and converted", |s| s.takes.len() > n && s.takes[0].versions.len() == 6 && s.takes[0].versions.iter().all(|v| v.progress == Progress::Done));
    r.settle();
    s.takes[0].id.clone()
}

/// The number of a library voice, by which its tone is known.
fn number(id: &VoiceId) -> Option<usize> {
    id.0.strip_prefix("mock")?.parse().ok().filter(|i| *i < 12)
}

// ---- the real voice, and the voice that was promised ------------------------------------------------------

/// Everything at once, "Speak as me" included, on engines that take another voice and another delay while they speak.
/// Whenever that switch is off, no output has the real voice; muted is silence; and whenever things calm down, others
/// hear the voice that the state shows.
#[test]
fn anything_around_an_instant_change() {
    for seed in 0..6 {
        anything(seed);
    }
}

fn anything(seed: u64) {
    let mut r = Rig::new();
    r.marker.store(true, Relaxed);
    r.knobs.elastic.store(!seed.is_multiple_of(3), Relaxed);
    r.say(speech(140.0, 900.0, 0.2, seed));
    r.go_live(0);
    r.send(HearMyself { on: true, anyway: true });
    r.send(SavePreset("One".into()));
    r.run(0.1);
    let mut rng = Rng::new(900 + seed);
    let characters: Vec<String> = r.state().characters.iter().map(|c| c.id.to_string()).collect();
    let (mut open, mut quiet, mut checked, mut heard) = (f64::MIN, f64::MIN, 0, 0);
    let mut history = Vec::new();
    for k in 0..220 {
        let i = (rng.uniform() * 12.0) as usize;
        let event = (rng.uniform() * 24.0) as usize;
        let mut commands: Vec<Command> = Vec::new();
        match event {
            0..=4 => commands.push(Choose(voice(i))),
            // Two in one breath, and what else happens between them.
            5 => commands.extend([Choose(voice(i)), SpeakAsMe(false), Choose(voice((i + 5) % 12)), Mute(false)]),
            6 | 7 => commands.push(SpeakAsMe(true)),
            8 | 9 => commands.push(SpeakAsMe(false)),
            10 => commands.extend([SpeakAsMe(true), Choose(voice(i)), SpeakAsMe(false)]),
            11 => commands.push(Mute(true)),
            12 => commands.push(Mute(false)),
            13 => commands.push(Power(false)),
            14 | 15 => commands.push(Power(true)),
            16 => commands.push(SetQuality(Some([Quality::Fastest, Quality::Balanced, Quality::Best][i % 3]))),
            17 => _ = r.knobs.late.fetch_add(1, Relaxed),
            18 => commands.push(UseCharacter(characters[i % characters.len()].clone())),
            19 => commands.push(UsePreset(1)),
            20 => r.knobs.panic.store(true, Relaxed),
            21 => r.sim.crash_service(),
            22 => commands.push(if i < 8 { ReadLine } else { StopReading }),
            _ => commands.push(LessDelay),
        }
        history.push(format!("{event}: {commands:?}"));
        commands.into_iter().for_each(|c| r.send(c));
        let calm = k % 11 == 10;
        if calm {
            // The person wants to be heard as somebody else again.
            [StopReading, SpeakAsMe(false), Mute(false), Power(true)].into_iter().for_each(|c| r.send(c));
        }
        let steps = if calm { 130 } else { 1 + (14.0 * rng.uniform() * rng.uniform()) as usize };
        let mut last = Vec::new();
        for step in 0..steps {
            r.run(0.02);
            let (s, now) = (r.state(), r.sim.now());
            if s.live.as_me {
                open = now;
            }
            if !s.live.muted {
                quiet = now;
            }
            let (others, phones) = (r.others(), r.phones());
            if now - open > 0.3 {
                for (name, x) in [("others", &others), ("headphones", &phones)] {
                    checked += 1;
                    let found = leak(x);
                    assert!(found < 1e-3, "seed {seed}, step {k}.{step}: the real voice reached the {name} at {found:.4}\n{:#?}", &history[history.len().saturating_sub(6)..]);
                }
            }
            if now - quiet > 0.3 {
                assert!(others.iter().all(|v| v.abs() < 1e-4), "seed {seed}, step {k}: muted, but others hear something");
            }
            if calm && step >= 100 {
                last.extend(others);
            }
        }
        let s = r.state();
        let plain = s.sound.as_ref().filter(|x| x.tuning == Default::default()).and_then(|x| number(&x.voice));
        if let Some(i) = plain.filter(|_| calm && s.live.silent.is_none() && s.live.loading.is_none()) {
            heard += 1;
            assert_eq!((who(&last), s.live.voice.clone()), (Some(i), Some(voice(i))), "seed {seed}, step {k}\n{:#?}", &history[history.len().saturating_sub(12)..]);
        }
    }
    println!("seed {seed}: {checked} pieces of sound without the real voice, the right voice {heard} times");
    assert!(checked > 500 && heard >= 5, "{checked} {heard}");
}

/// Somebody who speaks as themselves is heard, whatever the engine does. No message may say otherwise.
#[test]
fn messages_do_not_deny_the_real_voice() {
    let mut r = Rig::new();
    r.marker.store(true, Relaxed);
    r.send(Power(true));
    r.send(SpeakAsMe(true));
    r.run(1.0);
    r.forget();
    r.run(0.3);
    assert!(leak(&r.others()) > 0.03);
    assert_eq!(r.notice(|p| *p == Problem::NoVoice), None, "it says that others hear silence");
    r.send(SpeakAsMe(false));
    r.run(0.5);
    assert_eq!((r.state().live.silent, r.notice(|p| *p == Problem::NoVoice)), (Some(Silent::NoVoice), Some(Problem::NoVoice)));

    r.go_live(3);
    r.send(SpeakAsMe(true));
    r.run(0.3);
    r.knobs.panic.store(true, Relaxed);
    r.run(0.1);
    r.forget();
    r.run(0.2);
    assert!(leak(&r.others()) > 0.03);
    if let Some(p) = r.notice(|p| *p == Problem::EngineCrashed) {
        let text = p.detail();
        assert!(!text.contains("hear silence") && !text.contains("was not sent"), "{text}");
    }
}

/// A sound from the board needs no voice, only a microphone that sets the pace. The state says whether one goes out to
/// others, so that no message denies it.
#[test]
fn a_sound_goes_out_without_the_voice() {
    let go = |name: &str, prepare: &dyn Fn(&mut Rig), why: Option<Silent>, goes: bool| {
        let mut r = Rig::new();
        codec::write(&r.data("pad.wav"), &[0.3; 48_000].iter().enumerate().map(|(i, a)| a * (i as f32 * 0.06).sin()).collect::<Vec<f32>>(), codec::Format::Wav, false).unwrap();
        r.send(AddPad(r.data("pad.wav")));
        r.settle();
        r.run(0.1);
        prepare(&mut r);
        r.forget();
        let id = r.state().board.pads[0].id;
        r.send(PlayPad(id));
        r.run(0.5);
        let s = r.state();
        let loud = level::peak(&r.others()) > 0.01;
        assert!(s.board.pads[0].playing, "{name}");
        assert_eq!((s.live.silent, s.board.out, loud), (why, goes, goes), "{name}");
        for n in s.notices.iter() {
            assert!(!goes || !n.problem.detail().contains("hear silence"), "{name}: {}", n.problem.detail());
        }
        r.run(1.5);
        assert!(!r.state().board.out, "{name}: it is over");
    };
    go("off", &|_| (), None, false);
    go("no voice", &|r| { r.send(Power(true)); r.run(1.0) }, Some(Silent::NoVoice), true);
    go("fault", &|r| { r.settle(); r.knobs.fail.store(true, Relaxed); r.send(SetQuality(Some(Quality::Fastest))); r.send(Choose(voice(2))); r.send(Power(true)); r.run(1.0) }, Some(Silent::Fault), true);
    go("dead microphone", &|r| { r.dead.store(true, Relaxed); r.go_live(3); r.run(2.0) }, Some(Silent::DeadMicrophone), true);
    go("muted", &|r| { r.go_live(3); r.send(Mute(true)); r.run(0.3) }, Some(Silent::Muted), true);
    go("no microphone", &|r| { r.go_live(3); r.sim.unplug(MIC); r.run(2.0) }, Some(Silent::NoMicrophone), false);
}

// ---- overload ---------------------------------------------------------------------------------------------

/// On a Mac the best quality is also the lightest, because its blocks are the longest. The button that promises a lighter
/// one led to the heaviest.
#[test]
fn a_lighter_quality_is_lighter() {
    let too_slow = |loads: &str, quality: Quality| {
        let dir = Arc::new(Scratch::new("lighter"));
        std::fs::write(dir.path().join("settings.json"), format!(r#"{{"version": 1, "welcomed": true, "loads": {loads}}}"#)).unwrap();
        let mut r = Rig::bare(dir, ToneStudio::default());
        r.sim.plug(sink());
        r.sim.plug(output(PHONES));
        r.knobs.load.store(400, Relaxed);
        r.settle();
        r.say(speech(140.0, 60.0, 0.3, 1));
        r.go_live(3);
        assert_eq!(r.state().quality.now, quality);
        for _ in 0..60 {
            r.knobs.late.fetch_add(1, Relaxed);
            r.run(0.08);
        }
        let p = r.notice(|p| matches!(p, Problem::TooSlow { .. })).expect("it is told");
        r.fix(|p| matches!(p, Problem::TooSlow { .. }));
        (p, r.state().quality.now)
    };
    // As measured on an M5.
    let (p, after) = too_slow("[71, 74, 46]", Quality::Best);
    assert_eq!(after, Quality::Best, "the button chose a heavier quality");
    assert!(!p.detail().contains("lighter") && !p.fix().0.contains("lighter"), "{} [{}]", p.detail(), p.fix().0);
    let (p, after) = too_slow("[10, 20, 30]", Quality::Best);
    assert_eq!(after, Quality::Fastest);
    assert!(p.fix().0.contains("lighter"));
}

// ---- recordings of the user -------------------------------------------------------------------------------

/// The app keeps some seconds of the line for the engines, which no list shows. They go with the take that they are from,
/// and whoever deletes something finds it gone when the app is closed.
#[test]
fn deleted_recordings_are_gone() {
    let mut r = Rig::new();
    let id = welcome(&mut r);
    let speaker = r.data("speaker.wav");
    assert!(speaker.exists());
    let mut r = restart(r);
    assert!(speaker.exists(), "it belongs to a take that is there");

    // Taken back: nothing has changed.
    r.send(DeleteTake(id.clone()));
    r.until("deleted", |s| s.takes.is_empty());
    r.settle();
    r.fix(|p| matches!(p, Problem::TakeDeleted(_)));
    r.settle();
    let mut r = restart(r);
    assert!(speaker.exists() && r.state().takes.len() == 1);

    r.send(DeleteTake(id));
    r.until("deleted", |s| s.takes.is_empty());
    r.settle();
    r.manual.quit();
    assert!(!r.data("trash").exists(), "a deleted take is still on the disk after the app was closed");
    assert!(!speaker.exists(), "some seconds of a deleted recording are still on the disk");
}

/// "Delete everything" while a conversion still writes its file: nothing of it may be left.
#[test]
fn everything_is_deleted_although_something_is_written() {
    let mut r = Rig::new();
    let id = welcome(&mut r);
    let folder = r.data("takes").join(&id.0);
    r.send(Erase);
    r.run(0.1);
    let writer = std::thread::spawn(move || {
        // Like the end of a conversion, which nobody can stop. In a folder that is gone it fails.
        for i in 0.. {
            if std::fs::write(folder.join(format!("voice-{i}.wav")), [0u8; 4000]).is_err() || i > 200_000 {
                return i;
            }
        }
        0
    });
    r.manual.quit();
    println!("{} files were written meanwhile", writer.join().unwrap());
    let left: Vec<_> = std::fs::read_dir(r.dir.path()).unwrap().map(|e| e.unwrap().path()).collect();
    assert!(left.is_empty(), "{left:?}");
}

/// The computer goes off while everything is being deleted, or a file cannot be deleted: the next start finishes it before
/// it shows anything. What is not from this app stays.
#[test]
fn deleting_everything_is_finished_at_the_next_start() {
    let mut r = Rig::new();
    welcome(&mut r);
    r.send(FinishFirstRun);
    r.settle();
    let r = restart(r);
    let dir = r.dir.clone();
    assert!(!r.state().first_run && dir.path().join("settings.json").exists());
    drop(r);
    std::fs::write(dir.path().join(NOTE), "").unwrap();
    std::fs::write(dir.path().join("letter.txt"), "not ours").unwrap();
    let mut r = Rig::bare(dir.clone(), ToneStudio::default());
    r.settle();
    let s = r.state();
    assert!(s.first_run && s.takes.is_empty() && s.notices.is_empty(), "{} takes, {:?}", s.takes.len(), s.notices);
    let there = |name: &str| dir.path().join(name).exists();
    assert!(there("letter.txt") && !there("speaker.wav") && !there(NOTE) && std::fs::read_dir(dir.path().join("takes")).into_iter().flatten().count() == 0);
}

/// Puts a file there that cannot be deleted: on Windows another program has it open as long as the answer lives, on a Mac its
/// folder is locked.
fn hold(folder: &Path) -> Vec<std::fs::File> {
    let folder = folder.join("held");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("x.wav"), "mine").unwrap();
    #[cfg(windows)]
    return vec![std::os::windows::fs::OpenOptionsExt::share_mode(std::fs::OpenOptions::new().read(true), 1).open(folder.join("x.wav")).unwrap()];
    #[cfg(unix)]
    {
        lock(&folder, true);
        Vec::new()
    }
}

#[cfg(unix)]
fn lock(folder: &Path, on: bool) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(folder, std::fs::Permissions::from_mode(if on { 0o500 } else { 0o700 })).unwrap();
}

/// Every file and folder below this one.
fn below(folder: &Path) -> Vec<std::path::PathBuf> {
    let here: Vec<_> = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()).collect();
    here.iter().flat_map(|p| below(p)).chain(here.iter().cloned()).collect()
}

/// What the app leaves in the data folder while it deletes everything.
const NOTE: &str = ".deleting-everything";

/// Somebody asked once for everything to go, and one file could not. What they record afterwards was never meant.
#[test]
fn deleting_everything_ends_with_the_next_start() {
    let mut r = Rig::new();
    welcome(&mut r);
    let held = hold(&r.data("takes"));
    r.send(Erase);
    r.run(0.1);
    r.manual.quit();
    let dir = r.dir.clone();
    drop(r);
    assert!(dir.path().join(NOTE).exists());
    // Still in the way at the next start, and nobody is told that it is gone.
    let mut r = Rig::bare(dir, ToneStudio::default());
    r.settle();
    assert!(r.state().first_run && r.state().takes.is_empty());
    assert!(r.notice(|p| *p == Problem::NotDeleted(r.dir.path().into())).is_some());
    welcome(&mut r);
    let r = restart(r);
    #[cfg(unix)]
    below(r.dir.path()).iter().filter(|p| p.ends_with("held")).for_each(|p| lock(p, false));
    drop(held);
    let r = restart(r);
    assert_eq!(r.state().takes.len(), 1, "a recording was deleted that nobody wanted to delete");
    assert_eq!(r.notice(|p| matches!(p, Problem::NotDeleted(_))), None, "it is told once");
}

/// A note that cannot go would meet every recording that is made later.
#[cfg(unix)]
#[test]
fn a_note_that_stays_deletes_nothing() {
    let mut r = Rig::new();
    welcome(&mut r);
    let dir = r.dir.clone();
    r.manual.quit();
    drop(r);
    std::fs::write(dir.path().join(NOTE), "").unwrap();
    lock(dir.path(), true);
    let mut r = Rig::bare(dir.clone(), ToneStudio::default());
    r.settle();
    let (takes, told) = (r.state().takes.len(), r.notice(|p| matches!(p, Problem::NotDeleted(_))));
    lock(dir.path(), false);
    assert!(takes == 1 && told.is_some(), "{takes} takes, {told:?}");
}

/// The user may have chosen a folder with things of their own, also with names like ours.
#[test]
fn deleting_everything_spares_what_is_not_ours() {
    let mut r = Rig::new();
    welcome(&mut r);
    let mine = ["deleting", "speaker.interview.wav", "speaker.old.tmp", "settings.work.json", "settings.old.tmp", "takes.wav"];
    for name in mine {
        std::fs::write(r.data(name), "mine").unwrap();
    }
    let ours = ["settings.0123456789abcdef.tmp", "settings.damaged.json", "settings.newer.json", "speaker.0123456789abcdef.tmp"];
    for name in ours {
        std::fs::write(r.data(name), "a rest").unwrap();
    }
    let mut r = restart(r);
    assert_eq!(r.state().takes.len(), 1, "a file of the user deleted the recordings");
    std::fs::remove_file(r.data("deleting")).unwrap();
    std::fs::create_dir(r.data("deleting")).unwrap();
    std::fs::create_dir(r.data(NOTE)).unwrap();
    r = restart(r);
    assert_eq!(r.state().takes.len(), 1, "a folder of the user deleted the recordings");
    r.send(Erase);
    r.run(0.1);
    r.manual.quit();
    let mut left: Vec<_> = below(r.dir.path()).iter().map(|p| p.file_name().unwrap().to_str().unwrap().to_owned()).collect();
    left.sort();
    let mut all: Vec<_> = mine.iter().chain([&NOTE]).map(|n| n.to_string()).collect();
    all.sort();
    assert_eq!(left, all);
}

/// Folders of ours that lead somewhere else, and links among the takes: the link goes, what is behind it stays.
#[cfg(unix)]
#[test]
fn deleting_everything_does_not_follow_links() {
    use std::os::unix::fs::symlink;
    let elsewhere = Scratch::new("elsewhere");
    for name in ["sounds", "voices", "trash", "music"] {
        std::fs::create_dir(elsewhere.path().join(name)).unwrap();
        std::fs::write(elsewhere.path().join(name).join("mine.wav"), "mine").unwrap();
    }
    let mut r = Rig::new();
    let id = welcome(&mut r);
    for name in ["sounds", "voices", "trash"] {
        symlink(elsewhere.path().join(name), r.data(name)).unwrap();
    }
    symlink(elsewhere.path().join("music"), r.data("takes").join(&id.0).join("music")).unwrap();
    symlink(elsewhere.path().join("nowhere"), r.data("speaker.0123456789abcdef.tmp")).unwrap();
    r.send(Erase);
    r.run(0.1);
    r.manual.quit();
    assert_eq!(below(r.dir.path()), [""; 0].map(std::path::PathBuf::from));
    assert_eq!(below(elsewhere.path()).len(), 8);
}

/// The program may be stopped while it waits for a slow disk, before it has deleted anything. The next start must know.
#[test]
fn a_wish_to_delete_is_noted_at_once() {
    let (dir, slow, noted) = (Arc::new(Scratch::new("slow")), Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let (note, is_slow, found) = (dir.path().join(NOTE), slow.clone(), noted.clone());
    let jobs = move |name: &str, _: bool, work: Work| {
        let (waits, note, found) = (name == "save" && is_slow.load(Relaxed), note.clone(), found.clone());
        std::thread::spawn(move || {
            for _ in (0..200).take_while(|_| waits && !found.load(Relaxed)) {
                std::thread::sleep(std::time::Duration::from_millis(10));
                found.fetch_or(note.exists(), Relaxed);
            }
            work()
        });
    };
    let studio = ToneStudio::default();
    let knobs = studio.knobs.clone();
    let mut r = Rig::with(dir, Arc::new(studio), knobs, |sim| Arc::new(sim), |cfg| Core::manual_with(cfg, Box::new(jobs)));
    r.settle();
    r.patient = false;
    slow.store(true, Relaxed);
    r.send(FinishFirstRun);
    r.run(0.7);
    r.send(Erase);
    r.manual.quit();
    assert!(noted.load(Relaxed));
    assert_eq!(below(r.dir.path()), [""; 0].map(std::path::PathBuf::from));
}

/// The first take has not arrived, and the app ends without a goodbye: what the user reads again is asked for again, and
/// nobody keeps a recording that no list shows.
#[test]
fn a_recording_without_its_take_is_not_kept() {
    let dir = Arc::new(Scratch::new("orphan"));
    codec::write(&dir.path().join("speaker.wav"), &speech(140.0, 5.0, 0.1, 1), codec::Format::Wav, false).unwrap();
    let mut r = Rig::bare(dir, ToneStudio::default());
    r.settle();
    assert!(r.state().first_run && r.state().takes.is_empty());
    assert!(!r.data("speaker.wav").exists());
}

// ---- starts and ends --------------------------------------------------------------------------------------

/// Whatever ends the program while a recording begins leaves a folder without any sound. It must not be reported at every
/// start for ever: there is nothing in it to save. What is not from this app stays, and is mentioned.
#[test]
fn a_recording_that_never_began_is_forgotten() {
    let dir = Arc::new(Scratch::new("nothing"));
    let takes = dir.path().join("takes");
    let make = |name: &str| {
        std::fs::create_dir_all(takes.join(name)).unwrap();
        takes.join(name)
    };
    make("20260101-000000");
    let begun = make("20260101-000001");
    for (name, synthetic) in [("original.wav", false), ("live.wav", true), ("sounds.wav", false)] {
        drop(codec::WavWriter::create(&begun.join(name), synthetic).unwrap());
    }
    std::fs::write(make("20260101-000002").join("original.0123456789abcdef.tmp"), b"RIFF").unwrap();
    let mut r = Rig::bare(dir.clone(), ToneStudio::default());
    r.settle();
    assert_eq!(r.notice(|_| true), None);
    assert_eq!(std::fs::read_dir(&takes).unwrap().count(), 0, "folders without sound are left");
    r.manual.quit();
    drop(r);

    std::fs::write(make("20260101-000003").join("letter.txt"), b"mine").unwrap();
    let mut r = Rig::bare(dir, ToneStudio::default());
    r.settle();
    assert!(r.notice(|p| matches!(p, Problem::TakeUnreadable(_))).is_some());
    assert!(takes.join("20260101-000003/letter.txt").exists());
}

/// The app ends at any moment of the first start, properly or not. The next start works, asks again if nothing was
/// chosen, and has every take that was there.
#[test]
fn the_first_start_ends_at_any_moment() {
    // Seconds after the button was pressed: before the first word, while reading, right after it, and while the six voices
    // are made.
    for (k, seconds) in [0.0, 0.3, 2.0, 5.0, 7.0, 7.4, 7.6, 8.0, 12.0].into_iter().enumerate() {
        for proper in [true, false] {
            let mut r = Rig::new();
            r.knobs.slow.store(k % 2 == 1, Relaxed);
            r.run(0.1);
            r.send(ReadLine);
            r.say(speech(140.0, 6.0, 0.3, 1));
            r.run(seconds);
            let takes = r.state().takes.len();
            let dir = Arc::new(Scratch::new("copy"));
            if proper {
                r.knobs.slow.store(false, Relaxed);
                r.manual.quit();
            }
            // Without a goodbye: what is on the disk now is all there is.
            copy(r.dir.path(), dir.path());
            r.knobs.slow.store(false, Relaxed);
            drop(r);
            let mut r = Rig::bare(dir, ToneStudio::default());
            r.sim.plug(output(PHONES));
            r.settle();
            let s = r.state();
            let bad: Vec<_> = s.notices.iter().map(|n| n.problem.title()).collect();
            assert!(s.first_run && s.takes.len() >= takes && bad.is_empty(), "{seconds} s, proper: {proper}: {} of {takes} takes, {bad:?}", s.takes.len());
            let waiting = |t: &vc_core::state::Take| t.versions.iter().any(|v| v.progress != Progress::Done);
            assert!(!s.takes.iter().any(|t| waiting(t)), "a version that nobody makes any more");
            welcome(&mut r);
        }
    }
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().map(|e| e.unwrap()) {
        let to = to.join(e.file_name());
        if e.path().is_dir() { copy(&e.path(), &to) } else { _ = std::fs::copy(e.path(), to) }
    }
}

/// Settings and takes as the versions of 22 December wrote them, with a voice that is no longer in the library.
#[test]
fn an_older_version_was_here() {
    let dir = Arc::new(Scratch::new("older"));
    let folder = dir.path().join("takes/20261222-190000");
    std::fs::create_dir_all(&folder).unwrap();
    let x = speech(140.0, 4.0, 0.2, 1);
    for f in ["original.wav", "voice-1.wav", "voice-2.wav"] {
        codec::write(&folder.join(f), &x, codec::Format::Wav, f != "original.wav").unwrap();
    }
    let version = |voice: &str, file: &str| format!(r#"{{"sound": {{"voice": "{voice}", "tuning": {{"offset": 2.0}}}}, "file": "{file}", "live": false, "progress": "Done"}}"#);
    let take = format!(r#"{{"id": "20261222-190000", "name": "Take 1", "created": 1797966000, "seconds": 4.0, "pitch": {{"low": 100.0, "median": 140.0, "high": 180.0}},
        "overview": [0.1, 0.2], "sounds": false, "versions": [{}, {}]}}"#, version("linen", "voice-1.wav"), version("mock3", "voice-2.wav"));
    std::fs::write(folder.join("take.json"), take).unwrap();
    std::fs::write(dir.path().join("settings.json"), r#"{"version": 1, "welcomed": true, "first_take": "20261222-190000", "voice": "linen", "favourites": ["linen", "mock4"], "recents": ["linen"],
        "own_pitch": {"low": 100.0, "median": 140.0, "high": 180.0}, "tunings": {"linen": {"offset": 3.0}}, "presets": [{"id": 1, "name": "Old", "sound": {"voice": "linen"}}],
        "cleanup": "Normal", "loads": [71, 74, 46], "step": 4, "export": {"folder": null, "format": "Wav"}, "something": {"nobody": "knows"}}"#).unwrap();
    let mut r = Rig::bare(dir, ToneStudio::default());
    r.sim.plug(sink());
    r.sim.plug(output(PHONES));
    r.settle();
    let s = r.state();
    assert!(s.notices.is_empty() && !s.first_run, "{:?}", s.notices);
    assert_eq!((s.takes.len(), s.takes[0].versions.len(), s.live.step), (1, 2, 2));
    // A shortcut for the first favourite would do nothing, without a word.
    assert_eq!((&*s.library.favourites, s.library.recents.len()), (&[voice(4)][..], 0));
    // The voice is gone, so nobody speaks with it, and Start says what to do. Not a word of the real voice.
    r.marker.store(true, Relaxed);
    r.say(speech(140.0, 60.0, 0.2, 1));
    r.send(Power(true));
    r.run(2.0);
    assert_eq!(r.state().live.silent, Some(Silent::NoVoice));
    assert_eq!(r.notice(|p| *p == Problem::NoVoice), Some(Problem::NoVoice));
    assert!(leak(&r.others()) < 1e-3);
    r.send(UsePreset(1));
    r.run(0.1);
    assert!(r.notice(|p| matches!(p, Problem::CannotDo(_))).is_some());
    r.go_live(4);
}

// ---- words ------------------------------------------------------------------------------------------------

/// Reasons are shown to people: no paths, no checksums, no words of the engine.
#[test]
fn reasons_are_for_people() {
    let mut r = Rig::new();
    r.knobs.fail.store(true, Relaxed);
    r.send(Choose(voice(3)));
    r.send(Power(true));
    r.until("told", |s| s.notices.iter().any(|n| matches!(n.problem, Problem::ModelDamaged(_))));
    for n in r.state().notices.iter() {
        let text = n.problem.detail();
        assert!(!text.contains(".onnx") && !text.contains("model problem"), "{text}");
    }
}

//! The studio, the soundboard and the settings, used as a person would: with a pointer, or with keys alone.

use std::sync::atomic::Ordering::Relaxed;
use vc_audio::{Direction, sim::SimDevice};
use vc_core::{
    Command, Fact, InstallStep, Problem,
    chain::Cleanup,
    codec::Format,
    keys::{Chord, HotAction, HotMode},
    state::{Again, Choice, MicSetup, Progress, Side, Take, Way},
    store::Scratch,
    testing::speech,
};
use vc_ui::{
    app::App,
    geom::{Vec2, vec2},
    input::{Event, KeyCode, KeyPress, Mods, NamedKey},
    ui::WindowCommand,
};
use vc_voice::Quality;
use voice_changer::{
    platform::{Pick, fake::Did},
    screens::Place,
    testing::{Bench, Plugged, noises},
};

const ALL: Plugged = Plugged { mic: true, virtual_mic: true, phones: true };

fn at(p: Place) -> Bench {
    let mut b = Bench::new(1180.0, 760.0, 1.0);
    b.send(Command::Choose(b.voice("Saoirse")));
    b.run(0.4);
    b.shell.view.go(p);
    b.run(1.2);
    b
}
fn take(b: &Bench) -> std::sync::Arc<Take> {
    b.state().takes[0].clone()
}
fn done(t: &Take) -> bool {
    t.versions.iter().all(|v| v.progress == Progress::Done)
}
fn drag(b: &mut Bench, from: Vec2, to: Vec2) {
    b.press_at(from);
    for i in 1..=12 {
        let p = from.lerp(to, i as f32 / 12.0);
        b.h.move_to(p.x, p.y);
        b.frame();
    }
    b.run(0.3);
    b.release();
    b.run(0.2);
}
fn chord(c: char, code: KeyCode) -> Event {
    let k = KeyPress { code: Some(code), ..KeyPress::typed(c) };
    Event::Key(k.with(Mods { ctrl: true, alt: true, ..Default::default() }))
}
/// The accessible name that begins with this. Values are part of some names.
fn named(b: &Bench, start: &str) -> String {
    b.names().into_iter().find(|n| n.starts_with(start)).unwrap_or_else(|| panic!("no {start:?} among {:?}", b.names()))
}
/// Presses Tab until the element with this name has the focus.
fn tab_to(b: &mut Bench, start: &str) {
    for _ in 0..80 {
        b.key(NamedKey::Tab);
        b.run(0.3);
        let name = named(b, start);
        if b.h.ui.focused().is_some_and(|f| b.h.ui.rects(&name).contains(&b.h.ui.rect(f))) {
            return;
        }
    }
    panic!("Tab never reaches {start:?}");
}
/// A recording of somebody else on the desk.
fn opened(b: &mut Bench, dir: &Scratch, seconds: f32) {
    let n = b.state().takes.len();
    b.send(Command::AddTake(noises::talk(dir.path(), &format!("Talk {n}"), 140.0, seconds, 3)));
    b.run(0.05);
    b.until("opened", |s| s.takes.len() == n + 1 && s.opening == 0);
    b.run(0.6);
}

// ---- studio ---------------------------------------------------------------------------------------

#[test]
fn record_then_hear_it_in_another_voice() {
    let mut b = at(Place::Studio);
    b.click("Record");
    b.run(0.3);
    assert!(b.state().recording.is_some());
    b.say(speech(140.0, 8.0, 0.4, 3));
    b.run(4.0);
    assert!(b.sees("Stop recording") && b.sees("What the microphone hears"));
    b.click("Stop");
    b.until("a take", |s| s.recording.is_none() && s.takes.len() == 1);
    b.run(0.8);
    assert!(b.state().devices.microphone_now.is_none(), "the microphone is closed again");

    // The chosen voice was recorded along. One press: it is made again at best quality, and plays as
    // soon as it is ready.
    assert!(take(&b).versions.len() == 1 && take(&b).versions[0].live && b.sees("Saoirse, live version"));
    b.click("Saoirse at best quality");
    b.until("plays", |s| s.player.playing && s.player.side == Side::Version(1));
    assert!(done(&take(&b)) && take(&b).versions[1].sound.voice == b.voice("Saoirse"));
    b.run(1.0);
    // The other voice goes on where this one was.
    let before = b.core.meters().position();
    b.click("You");
    b.run(0.2);
    let after = b.core.meters().position();
    assert_eq!(b.state().player.side, Side::Original);
    assert!(after > before && after - before < 0.15, "{before} -> {after}");
    // Holding C is the same for a moment only.
    b.click("Saoirse, version");
    b.run(0.1);
    b.h.event(Event::Key(KeyPress::typed('c')));
    b.run(0.2);
    assert_eq!(b.state().player.side, Side::Original);
    b.h.event(Event::KeyUp(KeyPress::typed('c')));
    b.run(0.2);
    assert_eq!(b.state().player.side, Side::Version(1));
    b.click("Pause");
    b.run(0.2);
    assert!(!b.state().player.playing);

    // Out into a file.
    b.click("Export");
    b.run(0.5);
    let r = b.h.rect("Kind of file");
    b.press_at(vec2(r.right() - 20.0, r.center().y));
    b.release();
    b.run(0.2);
    assert_eq!(b.state().export.format, Format::Flac);
    b.click("Every voice");
    b.run(0.2);
    b.click("Export 2 files");
    b.until("saved", |s| s.notices.iter().any(|n| matches!(&n.problem, Problem::Saved { path, .. } if path.extension().is_some_and(|e| e == "flac"))));
    // The second file moves the note about the first one.
    b.finish_jobs();
    b.run(0.6);
    b.click("Show");
    assert!(matches!(b.platform.did.borrow().last(), Some(Did::Reveal(p)) if p.exists()));
}

#[test]
fn trimming_a_take() {
    let (mut b, dir) = (at(Place::Studio), Scratch::new("trim"));
    opened(&mut b, &dir, 6.0);
    let wave = b.h.rect("Position");
    let (from, to) = (b.h.rect("End of the take").center(), vec2(wave.x + wave.w * 0.5, wave.center().y));
    drag(&mut b, from, to);
    let [a, end] = take(&b).trim.expect("a part");
    assert!(a == 0.0 && (end - 0.5).abs() < 0.03, "{end}");
    let from = b.h.rect("Start of the take").center();
    drag(&mut b, from, from + vec2(wave.w * 0.2, 0.0));
    let [a, _] = take(&b).trim.unwrap();
    assert!((a - 0.2).abs() < 0.03, "{a}");
    // It starts at the cut, and a click plays from there, but never outside.
    b.click("Play");
    b.until("plays", |s| s.player.playing);
    b.run(0.3);
    assert!((a..a + 0.12).contains(&b.core.meters().position()));
    b.press_at(vec2(wave.x + wave.w * 0.4, wave.center().y));
    b.release();
    b.run(0.2);
    assert!((0.38..0.46).contains(&b.core.meters().position()), "{}", b.core.meters().position());
    b.until("ends", |s| !s.player.playing);
    // The ends cannot pass each other.
    let (from, far) = (b.h.rect("End of the take").center(), wave.x - 50.0);
    drag(&mut b, from, vec2(far, from.y));
    let [a, end] = take(&b).trim.unwrap();
    assert!(end > a && (end - a) * 6.0 > 0.25, "{a} {end}");
    b.click("Use all of it");
    b.run(0.2);
    assert_eq!(take(&b).trim, None);
    // The brackets put the ends where it plays.
    b.press_at(vec2(wave.x + wave.w * 0.3, wave.center().y));
    b.release();
    b.until("plays", |s| s.player.playing);
    b.run(0.1);
    b.text("[");
    b.run(0.1);
    assert!((take(&b).trim.unwrap()[0] - 0.32).abs() < 0.05, "{:?}", take(&b).trim);
}

#[test]
fn many_voices_at_once() {
    let (mut b, dir) = (at(Place::Studio), Scratch::new("many"));
    opened(&mut b, &dir, 2.0);
    b.click("Pick more voices");
    b.run(0.6);
    b.click("Find a voice");
    b.text("bold");
    b.run(0.3);
    b.click("Juno, Bold");
    b.click("Find a voice");
    for _ in 0..4 {
        b.key(NamedKey::Backspace);
    }
    b.run(0.4);
    b.click("Osgood, Cavernous");
    b.run(0.2);
    b.click("Try 2 voices");
    // On a busy computer the first one may have ended before the second one is there.
    let played = std::cell::Cell::new(false);
    b.until("converted, and the first one plays", |s| {
        played.set(played.get() || (s.player.playing && s.player.side == Side::Version(0)));
        played.get() && s.takes[0].versions.len() == 2 && done(&s.takes[0])
    });
    assert_eq!(take(&b).versions[0].sound.voice, b.voice("Juno"));
    // Nothing picked, nothing done.
    b.click("Pick more voices");
    b.run(0.6);
    b.click("Lazlo, Smoky");
    b.click("Cancel");
    b.run(0.8);
    assert_eq!(take(&b).versions.len(), 2);

    // One that takes long can be stopped, and one that is not liked removed.
    b.knobs.slow.store(true, Relaxed);
    b.click("Hear it as Saoirse");
    b.until("works", |s| matches!(s.takes[0].versions.get(2).map(|v| &v.progress), Some(Progress::Working(_))));
    b.run(0.4);
    assert_eq!(b.state().player.side, Side::Version(0), "the last one is heard until then");
    b.click("Stop converting");
    b.run(0.3);
    b.knobs.slow.store(false, Relaxed);
    b.finish_jobs();
    b.run(0.4);
    assert_eq!(take(&b).versions.len(), 2);
    let tile = b.h.rect("Juno, version");
    b.h.move_to(tile.center().x, tile.center().y);
    b.run(0.4);
    b.click("Remove this voice");
    b.run(0.3);
    assert_eq!(take(&b).versions.iter().map(|v| v.sound.voice.clone()).collect::<Vec<_>>(), [b.voice("Osgood")]);
}

/// Whether these words are somewhere on the page.
fn says(b: &Bench, words: &str) -> bool {
    b.h.ui.texts().iter().any(|t| t.0.contains(words))
}
/// Presses the left or the right half of a control with two sides.
fn half(b: &mut Bench, name: &str, right: bool) {
    let r = b.h.rect(name);
    b.press_at(vec2(r.x + r.w * if right { 0.75 } else { 0.25 }, r.center().y));
    b.release();
    b.run(0.4);
}

/// The most natural way without being asked, the live one on request, and it is remembered everywhere.
#[test]
fn two_ways_to_convert() {
    let (mut b, dir) = (at(Place::Studio), Scratch::new("ways"));
    opened(&mut b, &dir, 2.0);
    b.click("Pick more voices");
    b.run(0.8);
    let (natural, live) = (voice_changer::words::way(Way::Natural), voice_changer::words::way(Way::AsLive));
    assert!(says(&b, natural.0) && says(&b, live.0) && says(&b, natural.1) && !says(&b, live.1));
    b.click("Osgood, Cavernous");
    b.click("Try it");
    b.until("natural", |s| s.takes[0].versions.len() == 1 && done(&s.takes[0]));
    assert_eq!(take(&b).versions[0].way, Way::Natural);
    b.run(0.8);
    assert!(says(&b, "Cavernous") && !says(&b, "Like your live voice"));

    b.click("Pick more voices");
    b.run(0.8);
    half(&mut b, "How to convert", true);
    assert!(says(&b, live.1) && !says(&b, natural.1) && b.state().way == Way::AsLive);
    b.click("Osgood, Cavernous");
    b.click("Try it");
    b.until("as live", |s| s.takes[0].versions.len() == 2 && done(&s.takes[0]));
    assert_eq!(take(&b).versions[1].way, Way::AsLive);
    b.until("the new one is heard", |s| s.player.side == Side::Version(1));
    b.run(0.8);
    assert!(says(&b, "Like your live voice"));

    // The settings show the same choice, and files follow it.
    b.shell.view.go(Place::Settings);
    b.run(0.8);
    b.click("Go to Quality");
    b.run(1.2);
    assert!(says(&b, live.1));
    b.send(Command::ConvertFiles(vec![noises::talk(dir.path(), "Part", 150.0, 1.0, 1)], b.state().takes[0].versions[0].sound.clone(), Format::Wav));
    b.until("converted", |s| s.files.len() == 1 && s.files[0].progress == Progress::Done);
    assert_eq!(b.state().files[0].way, Way::AsLive);
    half(&mut b, "How to convert", false);
    assert_eq!(b.state().way, Way::Natural);
    b.shell.view.go(Place::Studio);
    b.run(1.0);
    assert!(says(&b, "Osgood as live, WAV. Done"));

    // Raised very far, the natural way loses what it is chosen for.
    b.send(Command::Offset(7.0));
    b.run(0.2);
    b.click("Convert files");
    b.run(0.8);
    assert!(says(&b, "sounds better"));
    half(&mut b, "How to convert", true);
    assert!(!says(&b, "sounds better"));
}

#[test]
fn a_queue_of_files() {
    let (mut b, dir) = (at(Place::Studio), Scratch::new("queue"));
    let files: Vec<_> = (0..3).map(|i| noises::talk(dir.path(), &format!("Part {i}"), 150.0, 1.0, i)).collect();
    std::fs::write(dir.path().join("Notes.wav"), "no sound").unwrap();
    // The voices first, then the files: no need to know which ones beforehand.
    b.click("Convert files");
    b.run(0.6);
    *b.platform.files.borrow_mut() = vec![files[0].clone(), dir.path().join("Notes.wav")];
    b.click("Choose files");
    assert!(b.platform.did.borrow().contains(&Did::Pick(Pick::Recordings)));
    b.until("through", |s| s.files.len() == 2 && s.files.iter().all(|f| matches!(f.progress, Progress::Done | Progress::Failed(_))));
    b.run(1.0);
    assert!(b.sees("1 of 2 converted"));
    let made = b.state().files[0].result.clone().unwrap();
    assert!(made.exists() && made.file_name().unwrap().to_string_lossy().contains("Saoirse"));
    b.click("Show files");
    assert_eq!(b.platform.did.borrow().last(), Some(&Did::Reveal(made)));

    // Dropped on the right half: converted. Before that, one is taken off the list.
    b.click("Take it off the list");
    b.run(0.4);
    assert_eq!(b.state().files.len(), 1);
    b.knobs.slow.store(true, Relaxed);
    b.h.move_to(900.0, 300.0);
    b.h.event(Event::FilesOver(files[1..].to_vec()));
    b.run(0.6);
    assert!(b.sees("Open as takes. Trim them, try voices, compare"));
    files[1..].iter().for_each(|f| _ = b.h.event(Event::FileDrop(f.clone())));
    b.run(1.0);
    b.click("Make 2 files");
    b.until("works", |s| s.files.len() == 3 && s.files.iter().any(|f| matches!(f.progress, Progress::Working(_))));
    b.run(1.0);
    assert!(b.sees("Converting 3 files"));
    b.click("Stop all");
    b.finish_jobs();
    b.run(0.6);
    assert!(b.state().files.iter().skip(1).all(|f| matches!(f.progress, Progress::Failed(_))));
    b.knobs.slow.store(false, Relaxed);
    b.click("Clear the list");
    b.run(0.6);
    assert!(b.state().files.is_empty() && b.sees("Record yourself"));

    // Dropped on the left half: a take.
    b.h.move_to(200.0, 300.0);
    b.h.event(Event::FilesOver(vec![files[0].clone()]));
    b.run(0.6);
    b.h.event(Event::FileDrop(files[0].clone()));
    b.until("a take", |s| s.takes.len() == 1);
    b.run(0.6);
    assert!(b.sees("Rename Part 0"));
}

#[test]
fn the_studio_without_a_pointer() {
    let mut b = at(Place::Studio);
    b.text("r");
    b.run(0.2);
    b.say(speech(140.0, 9.0, 0.4, 3));
    b.run(3.0);
    b.text(" ");
    b.until("a take", |s| s.takes.len() == 1);
    b.run(0.8);
    assert!(!b.state().live.on, "Space belongs to the take here");
    b.text(" ");
    b.until("plays", |s| s.player.playing);
    b.text(" ");
    b.run(0.1);
    assert!(!b.state().player.playing);

    // Under a dialog the letters mean nothing.
    b.text("?");
    b.run(0.6);
    b.text("r");
    b.run(0.2);
    assert!(b.state().recording.is_none());
    b.key(NamedKey::Escape);
    b.run(0.6);

    // To the suggestion, and along the voices.
    tab_to(&mut b, "Saoirse at best quality");
    b.key(NamedKey::Enter);
    b.until("converted", |s| s.takes[0].versions.len() == 2 && done(&s.takes[0]));
    b.until("plays", |s| s.player.playing);
    tab_to(&mut b, "You");
    b.key(NamedKey::ArrowRight);
    b.run(0.2);
    assert_eq!(b.state().player.side, Side::Version(0));
    b.key(NamedKey::ArrowLeft);
    b.run(0.2);
    assert_eq!(b.state().player.side, Side::Original);

    // The end of the take, step by step.
    tab_to(&mut b, "End of the take");
    for _ in 0..5 {
        b.key(NamedKey::ArrowLeft);
    }
    // The core takes a step every 20 ms.
    b.run(0.05);
    let t = take(&b);
    assert!((t.seconds - t.length() - 0.5).abs() < 0.02, "{} of {}", t.length(), t.seconds);

    tab_to(&mut b, "Rename ");
    b.key(NamedKey::Enter);
    b.run(0.3);
    b.h.event(Event::Key(KeyPress::typed('a').with(Mods { logo: cfg!(target_os = "macos"), ctrl: !cfg!(target_os = "macos"), ..Default::default() })));
    b.text("Good morning");
    b.key(NamedKey::Enter);
    b.run(0.3);
    assert_eq!(take(&b).name, "Good morning");
    // The same with the pointer: a click elsewhere keeps the name, Escape does not.
    for (press, name) in [(None, "Good morning all"), (Some(NamedKey::Escape), "Good morning all")] {
        b.click(&named(&b, "Rename "));
        b.run(0.3);
        b.text(" all");
        match press {
            Some(k) => b.key(k),
            None => {
                b.press_at(vec2(600.0, 640.0));
                b.release()
            }
        }
        b.run(0.3);
        assert_eq!(take(&b).name, name);
    }
    b.h.ui.set_focus(None);
    b.key(NamedKey::Delete);
    b.until("gone", |s| s.takes.is_empty());
    b.run(0.8);
    b.click("Undo");
    b.until("back", |s| s.takes.len() == 1);
    b.run(0.5);
    assert!(b.sees("Rename Good morning all"), "and on the desk again");
}

#[test]
fn the_last_30_seconds() {
    let mut b = at(Place::Studio);
    b.click("Save the last 30 seconds");
    b.run(0.4);
    assert!(b.sees("Nothing has been said yet"));
    b.say(speech(150.0, 20.0, 0.4, 3));
    b.click("Start");
    b.until("live", |s| s.live.silent.is_none());
    b.run(5.0);
    b.click("Save the last 30 seconds");
    b.until("saved", |s| s.takes.len() == 1);
    b.run(1.0);
    assert!(take(&b).versions[0].live && b.sees("Saoirse, live version"));
    b.click("Save the last 30 seconds");
    b.until("saved again", |s| s.takes.len() == 2);
}

// ---- soundboard -----------------------------------------------------------------------------------

fn board(n: usize) -> (Bench, Scratch) {
    let (mut b, dir) = (at(Place::Soundboard), Scratch::new("board"));
    if n > 0 {
        *b.platform.files.borrow_mut() = noises::write(dir.path(), n);
        b.click("Add sounds");
        assert!(b.platform.did.borrow().contains(&Did::Pick(Pick::Sounds)));
        b.until("added", |s| s.board.pads.len() == n);
        // They are read at the same time, so the order is by chance.
        for (i, f) in noises::write(dir.path(), n).iter().enumerate() {
            let name = f.file_stem().unwrap().to_string_lossy().into_owned();
            let id = b.state().board.pads.iter().find(|p| p.name == name).unwrap().id;
            b.send(Command::MovePad { id, to: i });
            b.run(0.05);
        }
        b.run(1.0);
    }
    (b, dir)
}
fn names(b: &Bench) -> Vec<String> {
    b.state().board.pads.iter().map(|p| p.name.clone()).collect()
}
fn playing(b: &Bench) -> Vec<String> {
    b.state().board.pads.iter().filter(|p| p.playing).map(|p| p.name.clone()).collect()
}

#[test]
fn sounds_play_and_stop() {
    let (mut b, dir) = board(5);
    assert!(b.state().board.pads.iter().all(|p| p.contour.iter().any(|c| c[0] > 0.5)), "every sound has its picture");
    b.click("Applause");
    b.run(0.2);
    b.text("4");
    b.run(0.2);
    assert_eq!(playing(&b), ["Applause", "Sad trombone"]);
    b.key(NamedKey::Escape);
    b.run(0.4);
    assert!(playing(&b).is_empty());
    b.click("Laser");
    b.run(0.2);
    b.click("Stop all sounds");
    b.run(0.4);
    assert!(playing(&b).is_empty());
    // One that starts over is told from one that goes on.
    let plays = |b: &Bench| b.state().board.pads[2].plays;
    let before = plays(&b);
    b.click("Applause");
    b.run(0.3);
    b.click("Applause");
    b.run(0.3);
    assert_eq!(plays(&b), before + 2);

    // Dropped anywhere on the page.
    b.h.move_to(1000.0, 600.0);
    b.h.event(Event::FilesOver(vec!["x.wav".into()]));
    b.run(0.5);
    b.h.event(Event::FileDrop(noises::write(dir.path(), 6)[5].clone()));
    b.until("added", |s| s.board.pads.len() == 6);
    b.run(0.6);
    b.h.event(Event::FilesOver(vec!["x.wav".into()]));
    b.run(0.5);
    std::fs::write(dir.path().join("Text.wav"), "no sound").unwrap();
    b.h.event(Event::FileDrop(dir.path().join("Text.wav")));
    b.until("refused", |s| s.notices.iter().any(|n| matches!(n.problem, Problem::Unusable { .. })));
    b.run(0.5);
    assert!(b.sees("Text.wav cannot be used"));
}

#[test]
fn pads_are_arranged_by_hand() {
    let (mut b, _dir) = board(5);
    let start = ["Air horn", "Rim shot", "Applause", "Sad trombone", "Laser"];
    assert_eq!(names(&b), start);
    let (from, to) = (b.h.rect("Air horn").center(), b.h.rect("Applause").center());
    drag(&mut b, from, to);
    assert_eq!(names(&b), ["Rim shot", "Applause", "Air horn", "Sad trombone", "Laser"]);
    assert!(playing(&b).is_empty(), "moving is not playing");
    b.run(0.8);
    let now = b.h.rect("Air horn").center();
    assert!((now - to).length() < 3.0, "it lies where it was put: {now:?} {to:?}");
    // A small tremble is still a click.
    b.press_at(now);
    b.h.move_to(now.x + 3.0, now.y + 2.0);
    b.frame();
    b.release();
    b.run(0.1);
    assert_eq!(playing(&b), ["Air horn"]);

    // With keys: the arrows go from pad to pad, with Shift the pad comes along.
    tab_to(&mut b, "Rim shot");
    b.key(NamedKey::ArrowRight);
    b.key(NamedKey::ArrowRight);
    let shift = |k| KeyPress::named(k).with(Mods { shift: true, ..Default::default() });
    b.h.event(Event::Key(shift(NamedKey::ArrowRight)));
    b.run(0.4);
    assert_eq!(names(&b), ["Rim shot", "Applause", "Sad trombone", "Air horn", "Laser"]);
    b.h.event(Event::Mods(Mods::default()));
    b.key(NamedKey::Enter);
    b.run(0.2);
    assert_eq!(playing(&b), ["Air horn"]);
}

#[test]
fn everything_about_one_sound() {
    let (mut b, _dir) = board(4);
    let pad = |b: &Bench, i: usize| b.state().board.pads[i].clone();
    b.point("Rim shot");
    b.run(0.3);
    b.click("Change Rim shot");
    b.run(0.8);
    b.click("Name of the sound");
    b.text(" one");
    b.run(0.2);
    assert_eq!(pad(&b, 1).name, "Rim shot one");
    b.click("Play again and again");
    b.run(0.2);
    assert!(pad(&b, 1).looped);
    b.click("Group of the sound");
    b.text("Fun");
    b.run(0.3);
    assert_eq!(pad(&b, 1).folder, "Fun");
    let r = b.h.rect("Volume of this sound");
    b.press_at(vec2(r.center().x, r.center().y));
    b.release();
    b.run(0.2);
    assert!((pad(&b, 1).volume - 0.5).abs() < 0.03);

    // A shortcut. While keys are pressed for it, the old ones do nothing.
    b.click("Shortcut: none");
    b.run(0.2);
    assert!(matches!(b.platform.did.borrow().last(), Some(Did::Hotkeys(h)) if !h.enabled));
    b.h.event(chord('m', KeyCode::KeyM));
    b.run(0.5);
    assert!(b.sees("Leave it as it was"), "Mute has it");
    b.click(&named(&b, "Shortcut"));
    b.run(0.2);
    b.h.event(chord('j', KeyCode::KeyJ));
    b.run(0.5);
    let id = pad(&b, 1).id;
    let bound = b.state().hotkeys.bindings.iter().find(|x| x.action == HotAction::Pad(id)).cloned().unwrap();
    assert_eq!((bound.chord, bound.mode), (Chord::parse("Ctrl+Alt+KeyJ").unwrap(), HotMode::Press));
    b.click("Play while held");
    b.run(0.2);
    b.click("Switch on");
    b.run(0.2);
    b.send(Command::Hotkey { action: HotAction::Pad(id), pressed: true });
    b.run(0.2);
    assert_eq!(playing(&b), ["Rim shot one"]);
    b.send(Command::Hotkey { action: HotAction::Pad(id), pressed: false });
    b.run(0.4);
    assert!(playing(&b).is_empty());

    // A loop is stopped with the same click that starts it.
    b.click("Rim shot one");
    b.run(3.0);
    assert_eq!(playing(&b), ["Rim shot one"]);
    b.click("Rim shot one");
    b.run(0.4);
    assert!(playing(&b).is_empty());

    // Many groups go into a menu.
    let long = "A group with a long name";
    for (i, name) in ["Air horn", "Applause", "Sad trombone"].into_iter().enumerate() {
        let p = b.state().board.pads.iter().find(|p| p.name == name).cloned().unwrap();
        b.send(Command::EditPad { id: p.id, name: p.name, folder: format!("{long} {i}"), volume: 1.0, looped: false });
    }
    b.run(0.4);
    b.click("Group");
    b.run(0.4);
    // The panel at the side offers the same names for the sound that is open there.
    let r = b.h.ui.rects(&format!("{long} 1")).into_iter().min_by(|a, b| a.x.total_cmp(&b.x)).unwrap();
    b.press_at(r.center());
    b.release();
    b.run(0.6);
    assert!(b.sees("Applause") && !b.sees("Air horn"));
    for p in b.state().board.pads.iter().filter(|p| p.folder.starts_with(long)) {
        b.send(Command::EditPad { id: p.id, name: p.name.clone(), folder: String::new(), volume: 1.0, looped: false });
    }
    b.run(0.6);

    // Only this group, then deleted, then back at the same place with everything.
    b.click("Fun");
    b.run(0.6);
    assert!(!b.sees("Applause") && b.sees("Rim shot one"));
    b.click("Delete this sound");
    b.run(0.6);
    assert_eq!(names(&b), ["Air horn", "Applause", "Sad trombone"]);
    assert!(b.sees("Applause"), "an empty group is not shown");
    b.click("Undo delete sound");
    b.until("back", |s| s.board.pads.len() == 4);
    b.finish_jobs();
    b.run(0.4);
    let p = pad(&b, 1);
    assert_eq!((p.name.as_str(), p.looped, p.folder.as_str(), p.broken), ("Rim shot one", true, "Fun", false));
    assert!(b.state().hotkeys.bindings.iter().any(|x| x.action == HotAction::Pad(p.id)));
}

#[test]
fn volumes_for_others_and_for_me() {
    let (mut b, _dir) = board(2);
    let set = |b: &mut Bench, name: &str, x: f32| {
        let r = b.h.rect(name);
        b.press_at(vec2(r.x + 13.0 + (r.w - 26.0) * x, r.center().y));
        b.release();
        b.run(0.2);
    };
    set(&mut b, "For others", 0.3);
    set(&mut b, "For me", 1.0);
    set(&mut b, "My voice steps back", 0.0);
    let v = b.state().board.volumes;
    assert!((v.others - 0.3).abs() < 0.02 && v.me == 1.0 && v.duck_db == 0.0, "{v:?}");

    // In the smallest window the volumes are behind a button, and everything still fits.
    let mut b = Bench::with(820.0, 560.0, 1.0, 40, ALL);
    b.shell.view.go(Place::Soundboard);
    let dir = Scratch::new("small");
    noises::write(dir.path(), 3).into_iter().for_each(|f| b.send(Command::AddPad(f)));
    b.until("added", |s| s.board.pads.len() == 3);
    b.run(1.2);
    assert!(!b.sees("For others"));
    b.click("Volume");
    b.run(0.8);
    let r = b.h.rect("For others");
    assert!(r.x > 400.0 && r.right() < 820.0);
    b.key(NamedKey::Escape);
    b.run(0.8);
    assert!(!b.sees("For others"));
}

// ---- settings -------------------------------------------------------------------------------------

/// Turns to a part of the settings with the index.
fn part(b: &mut Bench, name: &str) {
    b.click(&format!("Go to {name}"));
    b.run(1.0);
    let y = b.h.rect(name).y;
    assert!((52.0..620.0).contains(&y), "{name} at {y}");
}

#[test]
fn devices_and_the_level() {
    let mut b = at(Place::Settings);
    b.sim.plug(SimDevice::new("Desk microphone", Direction::Input, 48_000.0));
    b.run(0.4);
    assert!(b.state().devices.microphone_now.is_none(), "looking at settings opens nothing");
    b.click("Check my level");
    b.say(speech(150.0, 30.0, 0.2, 3));
    b.run(1.0);
    assert!(b.state().checking && b.sees("Your level"));
    assert!(b.state().live.delay_ms.is_none() && !b.state().live.on, "nobody else hears it");
    // It ends with the page.
    b.shell.view.go(Place::Voices);
    b.run(0.6);
    assert!(!b.state().checking && b.state().devices.microphone_now.is_none());
    b.shell.view.go(Place::Settings);
    b.run(1.0);
    // The device itself, from the list.
    let r = b.h.ui.rects("Microphone").into_iter().find(|r| r.w > 400.0 && r.h == 38.0).expect("the choice");
    b.press_at(r.center());
    b.release();
    b.run(0.5);
    b.click("Desk microphone");
    b.run(0.4);
    assert_eq!(b.state().devices.microphone, Choice::Device { uid: "Desk microphone".into(), name: "Desk microphone".into() });
    let r = b.h.rect("Remove noise");
    b.press_at(vec2(r.right() - 20.0, r.center().y));
    b.release();
    b.run(0.2);
    assert_eq!(b.state().cleanup, Cleanup::Strong);
    let was = b.state().devices.outputs.iter().find(|o| o.name == "Headphones").unwrap().private;
    b.click("These are headphones");
    b.run(0.3);
    assert_ne!(b.state().devices.outputs.iter().find(|o| o.name == "Headphones").unwrap().private, was);
}

#[test]
fn the_microphone_for_other_apps() {
    let mut b = at(Place::Settings);
    part(&mut b, "Other apps");
    assert!(matches!(b.state().setup, MicSetup::Ready { .. }));
    b.click("Show me how");
    b.run(0.6);
    assert!(b.sees("Pick it in your app"));
    b.key(NamedKey::Escape);
    b.run(0.6);
    b.click("Remove it");
    b.run(0.6);
    assert!(!b.platform.did.borrow().contains(&Did::RemoveMic), "not before a question");
    b.click("Remove");
    b.run(0.6);
    assert!(b.platform.did.borrow().contains(&Did::RemoveMic));

    // Every other state says what it is and has one button.
    let mut b = Bench::with(1180.0, 760.0, 1.0, 40, Plugged { virtual_mic: false, ..ALL });
    b.shell.view.go(Place::Settings);
    b.run(1.0);
    part(&mut b, "Other apps");
    let steps = [(InstallStep::Failed("The disk is full.".into()), "Try again"), (InstallStep::Finished, "Restart sound"), (InstallStep::NeedsRestart, "Restart the computer"), (InstallStep::Cancelled, "Add microphone")];
    for (step, button) in steps {
        b.platform.out.tell(Fact::Install(step));
        b.run(0.5);
        assert!(b.sees(button), "{button}: {:?}", b.names());
    }
    b.click("Add microphone");
    b.run(0.6);
    assert!(b.sees("Use your voice in other apps"));
}

#[test]
fn quality_in_plain_words() {
    let mut b = at(Place::Settings);
    part(&mut b, "Quality");
    b.click("Best");
    b.run(0.2);
    assert_eq!((b.state().quality.now, b.state().quality.automatic), (Quality::Best, false));
    b.click("Pick for me");
    // It begins when everything else has ended, for example saving what was chosen before.
    b.until("measured", |s| s.quality.automatic && s.quality.loads.is_some());
    b.run(0.3);

    // The button measures, and says how it goes. While somebody speaks it has to wait.
    b.send(Command::Choose(b.voice("Saoirse")));
    b.send(Command::Power(true));
    b.until("live", |s| s.live.voice.is_some());
    b.click("Measure again");
    b.run(4.0);
    let page = |b: &Bench| b.h.ui.texts().iter().map(|(t, _)| format!("{t} ")).collect::<String>();
    assert!(page(&b).contains("as soon as your voice is off") && !b.sees("Measure again"), "{}", page(&b));
    assert!(b.state().quality.loads.is_some(), "the old result stays");
    b.send(Command::Power(false));
    b.until("measured again", |s| matches!(s.quality.again, Some(Again::Done { .. })));
    b.run(0.3);
    assert!(page(&b).contains("Measured again.") && b.sees("Measure again"), "{}", page(&b));
}

#[test]
fn shortcuts_and_what_stands_in_their_way() {
    let mut b = at(Place::Settings);
    part(&mut b, "Shortcuts");
    b.click("Shortcuts work everywhere");
    b.run(0.2);
    assert!(b.state().hotkeys.enabled);
    let of = |b: &Bench, a: HotAction| b.state().hotkeys.bindings.iter().find(|x| x.action == a).map(|x| x.chord.to_string());

    // Keys that something else has.
    b.click(&named(&b, "Hear myself:"));
    b.run(0.2);
    assert!(matches!(b.platform.did.borrow().last(), Some(Did::Hotkeys(h)) if !h.enabled), "the old ones are quiet meanwhile");
    b.h.event(chord('m', KeyCode::KeyM));
    b.run(0.5);
    assert!(matches!(b.platform.did.borrow().last(), Some(Did::Hotkeys(h)) if h.enabled), "and work again");
    assert_eq!(of(&b, HotAction::HearMyself).unwrap(), "Ctrl+Alt+KeyH", "nothing is taken without asking");
    b.click("Use them here");
    b.run(0.4);
    assert_eq!((of(&b, HotAction::HearMyself), of(&b, HotAction::Mute)), (Some("Ctrl+Alt+KeyM".into()), None));

    // Keys that another program has.
    b.platform.taken.borrow_mut().push(Chord::parse("Ctrl+Alt+KeyJ").unwrap());
    b.click(&named(&b, "Mute:"));
    b.run(0.2);
    b.h.event(chord('j', KeyCode::KeyJ));
    b.run(0.6);
    assert!(b.names().iter().any(|n| n.starts_with("Another program has these keys")), "{:?}", b.names());

    // None at all, and all of them back. With keys alone.
    b.click(&named(&b, "Stop all sounds:"));
    b.run(0.2);
    b.key(NamedKey::Backspace);
    b.run(0.2);
    assert_eq!(of(&b, HotAction::StopSounds), None);
    tab_to(&mut b, "Suggested keys again");
    b.key(NamedKey::Enter);
    b.run(0.3);
    assert_eq!(of(&b, HotAction::StopSounds).unwrap(), "Ctrl+Alt+KeyS");
    assert!(b.state().hotkeys.enabled);

    // A notice about shortcuts leads here.
    b.shell.view.go(Place::Voices);
    b.run(0.8);
    let taken = vc_core::keys::Binding { chord: Chord::parse("Ctrl+Alt+KeyV").unwrap(), action: HotAction::Mute, mode: HotMode::Press };
    b.send(Command::Bind(taken));
    b.run(0.8);
    let r = b.h.ui.rects("Shortcuts").into_iter().next().expect("the button of the notice");
    b.press_at(r.center());
    b.release();
    b.run(1.8);
    assert_eq!(b.shell.view.place, Place::Settings);
    let y = b.h.rect("Shortcuts").y;
    assert!((52.0..200.0).contains(&y), "{y}");
}

#[test]
fn the_app_opens_with_the_computer_and_goes_without_a_trace() {
    let mut b = at(Place::Settings);
    part(&mut b, "This app");
    b.click("Open when the computer starts");
    b.run(0.2);
    assert!(b.platform.at_login.get());

    b.send(Command::Power(true));
    b.until("live", |s| s.live.silent.is_none());
    part(&mut b, "Privacy");
    b.click("Delete");
    b.run(0.6);
    b.click("Keep everything");
    b.run(0.6);
    assert!(b.state().live.on && !b.h.ui.take_commands().contains(&WindowCommand::Close));
    b.click("Delete");
    b.run(0.6);
    b.click("Delete everything");
    b.run(0.2);
    assert!(b.h.ui.take_commands().contains(&WindowCommand::Close));
    assert!(b.shell.closing(), "it really ends, although the voice was on");
    assert!(!b.state().live.on);
    assert!(!b.platform.at_login.get(), "like new when you open it: a new app does not open by itself");

    let mut b = at(Place::Settings);
    b.platform.at_login.set(true);
    part(&mut b, "This app");
    b.click("Remove the app");
    b.run(0.6);
    b.click("Remove");
    assert!(b.platform.did.borrow().contains(&Did::RemoveMic));
    b.click("Close the app");
    b.run(0.2);
    assert!(b.platform.did.borrow().contains(&Did::Reveal("app".into())));
    assert!(b.h.ui.take_commands().contains(&WindowCommand::Close));
    assert!(!b.platform.at_login.get());
}

/// Until the user chooses a folder, exports go where the system keeps music, not into a hidden folder.
#[test]
fn where_exported_files_go() {
    let (mut b, music) = (at(Place::Settings), std::path::PathBuf::from("Music").join("Voice Changer"));
    b.shell = b.shell.exports_to(music.clone());
    b.send(Command::Mute(true));
    b.run(0.3);
    assert_eq!(b.state().export.folder, Some(music.clone()));
    part(&mut b, "Privacy");
    assert!(b.sees("Change"));
    *b.platform.files.borrow_mut() = vec!["Elsewhere".into()];
    b.click("Change");
    b.run(0.2);
    assert_eq!(b.state().export.folder, Some("Elsewhere".into()));
    // The choice stays.
    b.shell = b.shell.exports_to(music);
    b.send(Command::Mute(false));
    b.run(0.3);
    assert_eq!(b.state().export.folder, Some("Elsewhere".into()));
}

/// Every control of the page can be reached with Tab, in the order of the page, and comes into sight.
#[test]
fn settings_without_a_pointer() {
    let mut b = Bench::with(820.0, 560.0, 1.0, 40, ALL);
    b.shell.view.go(Place::Settings);
    b.run(1.0);
    for name in ["Go to Microphone", "Check my level", "Remove noise", "Hear myself in", "Show me how", "Balanced", "Shortcuts work everywhere", "Mute:", "Change", "Delete", "Open when the computer starts", "Models, type and code"] {
        tab_to(&mut b, name);
        b.run(0.5);
        let r = b.h.ui.rect(b.h.ui.focused().unwrap());
        assert!(r.y > 50.0 && r.bottom() < 480.0, "{name} is in sight: {r:?}");
    }
}

/// Nothing moves on these pages unless something plays or somebody touches them.
#[test]
fn quiet_when_nothing_happens() {
    let (mut b, dir) = board(5);
    b.rest(6.0);
    b.click("Laser");
    b.run(1.5);
    b.h.move_to(5.0, 60.0);
    b.rest(6.0);
    b.shell.view.go(Place::Studio);
    b.run(0.5);
    opened(&mut b, &dir, 1.5);
    b.rest(6.0);
    b.click("Play");
    b.until("plays", |s| s.player.playing);
    b.until("ends", |s| !s.player.playing);
    b.h.move_to(5.0, 60.0);
    b.rest(8.0);
    b.shell.view.go(Place::Settings);
    b.rest(6.0);
}

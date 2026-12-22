//! Pictures of the studio, the soundboard and the settings in every state.
//! `cargo run -p voice-changer --example shots_places -- <folder> [name...] [large|small] [@1|@2]`

use std::path::Path;
use vc_core::{
    Command,
    state::{Progress, Side, Sound, Tuning},
    store::Scratch,
};
use vc_ui::{geom::vec2, input::Event};
use voice_changer::{
    screens::Place,
    testing::{Bench, Plugged, noises},
};

type Act = fn(&mut Bench, &Path);

const ALL: Plugged = Plugged { mic: true, virtual_mic: true, phones: true };

const SHOTS: &[(&str, Plugged, Act)] = &[
    ("studio-empty", ALL, |b, _| go(b, Place::Studio)),
    ("studio-recording", ALL, |b, _| {
        go(b, Place::Studio);
        b.click("Record");
        b.run(0.3);
        b.say(vc_core::testing::speech(150.0, 30.0, 0.4, 3));
        b.run(7.4);
    }),
    ("studio-take", ALL, |b, d| {
        takes(b, d);
        b.run(1.0);
    }),
    ("studio-voices", ALL, |b, d| {
        voices(b, d);
        b.click("Bram, version");
        b.until("plays", |s| s.player.playing);
        b.run(1.7);
    }),
    ("studio-converting", ALL, |b, d| {
        voices(b, d);
        b.knobs.slow.store(true, std::sync::atomic::Ordering::Relaxed);
        let id = b.state().takes[0].id.clone();
        for name in ["Zuzu", "Marlow"] {
            b.send(Command::Revoice(id.clone(), plain(b, name)));
        }
        b.run(1.2);
    }),
    ("studio-trimmed", ALL, |b, d| {
        voices(b, d);
        let id = b.state().takes[0].id.clone();
        b.send(Command::TrimTake(id, Some([0.18, 0.71])));
        b.run(0.8);
        let r = b.h.rect("End of the take");
        b.h.move_to(r.center().x, r.center().y);
        b.run(1.0);
    }),
    ("studio-export", ALL, |b, d| {
        voices(b, d);
        b.click("Export");
        b.run(0.8);
    }),
    ("studio-pick", ALL, |b, d| {
        takes(b, d);
        b.click("Pick more voices");
        b.run(0.8);
        for name in ["Osgood", "Lumi", "Teo"] {
            let v = b.state().library.voices.iter().find(|v| v.info.name == name).unwrap().info.clone();
            let label = format!("{}, {}", v.name, v.tagline);
            if b.sees(&label) {
                b.click(&label);
            }
        }
        b.run(0.8);
    }),
    ("studio-drop", ALL, |b, d| {
        takes(b, d);
        b.h.move_to(b.h.ui.size.x * 0.72, 300.0);
        b.h.event(Event::FilesOver(vec!["a.wav".into(), "b.wav".into()]));
        b.run(0.8);
    }),
    ("studio-convert-files", ALL, |b, _| {
        choose(b, "Saoirse");
        go(b, Place::Studio);
        b.click("Convert files");
        b.run(1.0);
    }),
    ("studio-files", ALL, |b, d| {
        takes(b, d);
        let files: Vec<_> = (0..6).map(|i| noises::talk(d, ["Intro", "Chapter one", "Chapter two", "Interview", "Outro", "Trailer"][i], 110.0 + 20.0 * i as f32, 1.5, i as u64)).collect();
        std::fs::write(d.join("Notes.wav"), "no sound").unwrap();
        b.send(Command::ConvertFiles(vec![files[0].clone(), d.join("Notes.wav"), files[1].clone()], plain(b, "Saoirse"), Default::default()));
        b.until("done", |s| s.files.len() == 3 && s.files.iter().all(|f| matches!(f.progress, Progress::Done | Progress::Failed(_))));
        b.knobs.slow.store(true, std::sync::atomic::Ordering::Relaxed);
        b.send(Command::ConvertFiles(files[2..].to_vec(), plain(b, "Bram"), Default::default()));
        b.run(1.2);
        let id = b.state().notices.first().map(|n| n.id);
        id.into_iter().for_each(|id| b.send(Command::Dismiss(id)));
        b.run(0.8);
    }),
    ("board-empty", ALL, |b, _| go(b, Place::Soundboard)),
    ("board", ALL, |b, d| {
        pads(b, d, 11);
        b.run(1.0);
    }),
    ("board-playing", ALL, |b, d| {
        pads(b, d, 11);
        b.say(vc_core::testing::speech(150.0, 30.0, 0.4, 3));
        b.send(Command::Power(true));
        b.until("live", |s| s.live.silent.is_none());
        b.run(0.5);
        b.click("Applause");
        b.click("Air horn");
        b.run(0.8);
        b.point("Applause");
        b.run(0.4);
    }),
    ("board-drag", ALL, |b, d| {
        pads(b, d, 11);
        let (from, to) = (b.h.rect("Air horn").center(), b.h.rect("Sad trombone").center());
        b.press_at(from);
        for i in 1..=20 {
            let p = from.lerp(to, i as f32 / 20.0);
            b.h.move_to(p.x + 14.0, p.y + 40.0 * i as f32 / 20.0);
            b.frame();
        }
        b.run(0.5);
    }),
    ("board-edit", ALL, |b, d| {
        pads(b, d, 11);
        b.send(Command::EnableHotkeys(true));
        b.point("Door bell");
        b.run(0.3);
        b.click("Change Door bell");
        b.run(1.0);
    }),
    ("board-volume", ALL, |b, d| {
        pads(b, d, 7);
        if b.sees("Volume") && b.h.rect("Volume").h > 25.0 && b.h.ui.size.x < 1000.0 {
            b.click("Volume");
        }
        b.run(1.0);
    }),
    ("board-drop", ALL, |b, d| {
        pads(b, d, 7);
        b.h.move_to(b.h.ui.size.x * 0.5, 300.0);
        b.h.event(Event::FilesOver(vec!["a.wav".into()]));
        b.run(0.8);
    }),
    ("settings", ALL, |b, _| {
        choose(b, "Saoirse");
        go(b, Place::Settings);
        b.run(0.5);
    }),
    ("settings-level", ALL, |b, _| {
        choose(b, "Saoirse");
        go(b, Place::Settings);
        b.click("Check my level");
        b.say(vc_core::testing::speech(150.0, 30.0, 0.12, 3));
        b.run(2.0);
    }),
    ("settings-apps", ALL, |b, _| section(b, "Other apps")),
    ("settings-apps-missing", Plugged { virtual_mic: false, ..ALL }, |b, _| section(b, "Other apps")),
    ("settings-quality", ALL, |b, _| {
        b.send(Command::SetQuality(None));
        b.finish_jobs();
        section(b, "Quality");
    }),
    ("settings-shortcuts", ALL, |b, _| {
        b.send(Command::EnableHotkeys(true));
        section(b, "Shortcuts");
        b.click(&b.names().into_iter().find(|n| n.starts_with("Hear myself: ")).unwrap());
        let k = vc_ui::input::KeyPress { code: Some(vc_ui::input::KeyCode::KeyM), ..vc_ui::input::KeyPress::typed('m') };
        b.h.event(Event::Key(k.with(vc_ui::input::Mods { ctrl: true, alt: true, ..Default::default() })));
        b.run(1.0);
    }),
    ("settings-privacy", ALL, |b, _| section(b, "Privacy")),
    ("settings-erase", ALL, |b, d| {
        takes(b, d);
        section(b, "Privacy");
        b.click("Delete");
        b.run(1.0);
    }),
    ("settings-credits", ALL, |b, _| {
        section(b, "Credits");
        b.click("Models, type and code");
        b.run(0.6);
        b.h.move_to(b.h.ui.size.x * 0.6, 300.0);
        b.h.event(Event::Wheel(vec2(0.0, 60.0)));
        b.run(1.2);
    }),
    ("settings-remove", ALL, |b, _| {
        section(b, "This app");
        b.click("Remove the app");
        b.run(1.0);
    }),
];

fn section(b: &mut Bench, name: &str) {
    choose(b, "Saoirse");
    go(b, Place::Settings);
    b.click(&format!("Go to {name}"));
    b.run(1.2);
}

/// Sounds, some of them in groups, one looped, one with a shortcut.
fn pads(b: &mut Bench, d: &Path, n: usize) {
    choose(b, "Saoirse");
    go(b, Place::Soundboard);
    for (i, f) in noises::write(d, n).into_iter().enumerate() {
        b.send(Command::AddPad(f));
        b.until("added", |s| s.board.pads.len() > i);
    }
    let s = b.state();
    for p in s.board.pads.iter() {
        let folder = ["Stage", "", "Weather"][match p.name.as_str() { "Air horn" | "Rim shot" | "Applause" | "Sad trombone" | "Drum roll" => 0, "Rain" => 2, _ => 1 }];
        b.send(Command::EditPad { id: p.id, name: p.name.clone(), folder: folder.into(), volume: 1.0, looped: p.name == "Rain" });
    }
    let chord = vc_core::keys::Chord::parse("Ctrl+Alt+KeyD").unwrap();
    let door = s.board.pads.iter().find(|p| p.name == "Door bell").unwrap().id;
    b.send(Command::Bind(vc_core::keys::Binding { chord, action: vc_core::keys::HotAction::Pad(door), mode: Default::default() }));
    b.run(1.0);
    b.h.move_to(200.0, 300.0);
    b.h.event(Event::Wheel(vec2(0.0, -40.0)));
    b.run(1.0);
    b.h.move_to(4.0, 60.0);
    b.run(0.3);
}

fn plain(b: &Bench, name: &str) -> Sound {
    Sound { voice: b.voice(name), tuning: Tuning::default() }
}
fn choose(b: &mut Bench, name: &str) {
    let v = b.state().library.voices.iter().find(|v| v.info.name == name).or(b.state().library.voices.get(60)).map(|v| v.info.id.clone());
    b.send(Command::Choose(v.expect("a voice")));
    b.run(1.2);
}
fn go(b: &mut Bench, p: Place) {
    b.shell.view.go(p);
    b.run(1.4);
}

/// Three recordings of three people.
fn takes(b: &mut Bench, d: &Path) {
    choose(b, "Saoirse");
    go(b, Place::Studio);
    for (i, (name, hz, seconds)) in [("Voicemail for Mum", 210.0, 9.0), ("Podcast opener", 108.0, 31.0), ("Read aloud", 150.0, 12.0)].into_iter().enumerate() {
        b.send(Command::AddTake(noises::talk(d, name, hz, seconds, 2 + i as u64)));
        b.run(0.05);
        b.until("opened", |s| s.opening == 0 && s.takes.len() > i);
        b.run(0.1);
    }
    let id = b.state().takes[0].id.clone();
    b.send(Command::RenameTake(id, "Read aloud".into()));
    b.run(0.4);
}

/// The first take in a few voices.
fn voices(b: &mut Bench, d: &Path) {
    takes(b, d);
    let id = b.state().takes[0].id.clone();
    let robot = vc_core::chain::Character { id: "robot".into(), amount: 0.8 };
    let sounds = [plain(b, "Saoirse"), plain(b, "Juno"), plain(b, "Bram"), Sound { tuning: Tuning { character: Some(robot), ..Default::default() }, ..plain(b, "Ruben") }];
    sounds.into_iter().for_each(|s| b.send(Command::Revoice(id.clone(), s)));
    b.until("converted", |s| s.takes[0].versions.len() == 4 && s.takes[0].versions.iter().all(|v| v.progress == Progress::Done));
    b.send(Command::Play(id, Side::Version(0)));
    b.until("plays", |s| s.player.playing);
    b.send(Command::Pause);
    b.run(1.0);
}

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().unwrap_or_else(|| "out/shots/app".into());
    let wanted: Vec<String> = args.collect();
    let of = |what: &[&'static str]| {
        let named: Vec<&'static str> = what.iter().copied().filter(|w| wanted.iter().any(|x| x == w || (x.ends_with('*') && w.starts_with(x.trim_end_matches('*'))))).collect();
        if named.is_empty() { what.to_vec() } else { named }
    };
    let names: Vec<&'static str> = SHOTS.iter().map(|s| s.0).collect();
    for size in of(&["large", "small"]) {
        let (w, h) = if size == "large" { (1180.0, 760.0) } else { (820.0, 560.0) };
        for scale in of(&["@1", "@2"]) {
            for name in of(&names) {
                let Some((_, plugged, act)) = SHOTS.iter().find(|s| s.0 == name) else { continue };
                let files = Scratch::new("shots");
                let real = name == "settings-credits";
                let cast = if real { voice_changer::testing::ShowStudio::library() } else { voice_changer::testing::ShowStudio::new(40) };
                let mut b = Bench::cast(w, h, if scale == "@1" { 1.0 } else { 2.0 }, cast, *plugged);
                // Somewhere without anything to point at.
                b.h.event(Event::Move(vec2(4.0, 60.0)));
                act(&mut b, files.path());
                b.shot(Path::new(&dir).join(format!("{name}-{size}{scale}.png")));
                println!("{name} {size}{scale}");
            }
        }
    }
}

//! Every movement of the app as a strip of pictures, twelve to a sheet, drawn without a window.
//! `cargo run -p voice-changer --example films -- <folder> [name...] [large|small] [calm]`
//! A name may end in `*`. `calm` shows the same with less motion.

use image::{RgbaImage, imageops};
use std::path::Path;
use vc_core::{Command, Fact, InstallStep, state::{Progress, Side, Sound}, store::Scratch, testing::speech};
use vc_ui::{geom::vec2, input::{Event, NamedKey}};
use voice_changer::{
    screens::{Dialog, Place},
    testing::{Bench, Plugged, ShowStudio, noises},
};

type Act = fn(&mut Bench, &Path);

struct Film {
    name: &'static str,
    first: bool,
    plugged: Plugged,
    /// What is there before the first picture, and what sets things in motion.
    before: Act,
    then: Act,
    seconds: f64,
}

const ALL: Plugged = Plugged { mic: true, virtual_mic: true, phones: true };
const BARE: Plugged = Plugged { virtual_mic: false, ..ALL };

const fn film(name: &'static str, before: Act, then: Act, seconds: f64) -> Film {
    Film { name, first: false, plugged: ALL, before, then, seconds }
}
const fn first(name: &'static str, before: Act, then: Act, seconds: f64) -> Film {
    Film { name, first: true, plugged: BARE, before, then, seconds }
}

const FILMS: &[Film] = &[
    film("choose", |b, _| choose(b, "Saoirse"), |b, _| tap(b, "Priya, Polished"), 0.9),
    film("choose-back", |b, _| {
        choose(b, "Saoirse");
        tap(b, "Odile, Poised");
        b.run(0.14);
    }, |b, _| tap(b, "Saoirse, Lilting"), 0.9),
    film("start", |b, _| choose(b, "Saoirse"), |b, _| {
        b.say(speech(150.0, 60.0, 0.4, 3));
        tap(b, "Start")
    }, 1.4),
    film("mute", |b, _| live(b, "Saoirse"), |b, _| tap(b, "Mute"), 0.8),
    film("as-me", |b, _| live(b, "Saoirse"), |b, _| tap(b, "Speak as me"), 0.9),
    film("as-me-back", |b, _| {
        live(b, "Saoirse");
        tap(b, "Speak as me");
        b.run(1.4);
    }, |b, _| tap(b, "Back to the voice"), 0.9),
    film("sound", |b, _| choose(b, "Saoirse"), |b, _| tap(b, "Sound"), 0.8),
    film("sound-close", |b, _| {
        choose(b, "Saoirse");
        tap(b, "Sound");
        b.run(1.2);
    }, |b, _| b.text("s"), 0.8),
    film("about", |b, _| {
        choose(b, "Saoirse");
        b.point("Juno, Bold");
        b.run(0.4);
    }, |b, _| b.text("i"), 0.9),
    film("about-close", |b, _| {
        choose(b, "Saoirse");
        b.point("Juno, Bold");
        b.run(0.4);
        b.text("i");
        b.run(1.2);
    }, |b, _| b.key(NamedKey::Escape), 0.8),
    film("filter", |b, _| choose(b, "Saoirse"), |b, _| b.send(Command::Search(vc_core::library::Query { height: Some(vc_core::library::Height::High), ..Default::default() })), 0.8),
    film("search", |b, _| {
        choose(b, "Saoirse");
        tap(b, "Search voices");
    }, |b, _| b.text("br"), 0.9),
    film("light", |b, _| live(b, "Saoirse"), |b, _| tap(b, "Microphone"), 0.5),
    film("to-studio", |b, _| live(b, "Saoirse"), |b, _| tap(b, "Studio"), 1.0),
    film("to-voices", |b, _| {
        live(b, "Saoirse");
        tap(b, "Settings");
        b.run(1.4);
    }, |b, _| tap(b, "Voices"), 1.0),
    film("to-board", |b, _| {
        choose(b, "Bram");
        tap(b, "Studio");
        b.run(1.4);
    }, |b, _| tap(b, "Soundboard"), 0.9),
    film("dialog", |b, _| choose(b, "Saoirse"), |b, _| b.shell.view.dialogs.open(Dialog::Keys), 0.7),
    film("dialog-close", |b, _| {
        choose(b, "Saoirse");
        b.shell.view.dialogs.open(Dialog::Keys);
        b.run(1.0);
    }, |b, _| b.key(NamedKey::Escape), 0.7),
    film("mic-gone", |b, _| live(b, "Saoirse"), |b, _| b.sim.unplug(voice_changer::testing::MIC), 1.4),
    film("news", |b, _| choose(b, "Saoirse"), |b, _| b.send(Command::Preview(b.voice("Juno"))), 0.9),
    // ---- the first start
    first("first-open", |_, _| (), |_, _| (), 1.4),
    first("first-read", |b, _| b.run(1.5), |b, _| {
        tap(b, "Read a line");
        b.say(Vec::new())
    }, 1.2),
    first("first-split", |b, _| read(b), |_, _| (), 1.6),
    first("first-next", |b, _| six(b), |b, _| b.key(NamedKey::ArrowRight), 1.0),
    first("first-pick", |b, _| six(b), |b, _| b.key(NamedKey::Enter), 1.6),
    first("first-offer", |b, _| picked(b), |b, _| tap(b, "Go live"), 1.2),
    first("first-installed", |b, _| {
        picked(b);
        tap(b, "Go live");
        b.run(1.0);
        b.send(Command::Tell(Fact::Install(InstallStep::Started)));
        b.run(1.0);
    }, |b, _| {
        let mut d = vc_audio::sim::SimDevice::new(vc_audio::VIRTUAL_SINK_UID, vc_audio::Direction::Output, 48_000.0);
        d.info.hidden = true;
        b.sim.plug(d);
        b.send(Command::Tell(Fact::Install(InstallStep::Finished)));
    }, 1.6),
    first("first-leave", |b, _| picked(b), |b, _| tap(b, "Look around first"), 1.4),
    // ---- my voices
    film("mine-open", |b, _| {
        some(b);
        choose(b, "Saoirse");
    }, |b, _| tap(b, "My voices"), 1.0),
    film("blend-open", |b, _| mine(b), |b, _| tap(b, "Blend voices"), 1.0),
    film("blend-add", |b, _| {
        mine(b);
        tap(b, "Blend voices");
        b.run(1.2);
        put(b, "Saoirse");
        b.run(1.0);
    }, |b, _| put(b, "Bram"), 1.2),
    film("blend-keep", |b, _| {
        mine(b);
        tap(b, "Blend voices");
        b.run(1.2);
        put(b, "Saoirse");
        put(b, "Bram");
        b.run(1.2);
    }, |b, _| tap(b, "Keep this voice"), 1.6),
    film("blend-back", |b, _| {
        mine(b);
        tap(b, "Blend voices");
        b.run(1.2);
        put(b, "Saoirse");
        b.run(1.0);
    }, |b, _| b.key(NamedKey::Escape), 1.0),
    film("copy-open", |b, _| mine(b), |b, _| tap(b, "Copy a voice"), 1.0),
    film("copy-agreed", |b, _| {
        mine(b);
        tap(b, "Copy a voice");
        b.run(1.0);
        tap(b, "Start with the sentence");
        b.run(1.0);
        b.say(speech(190.0, 9.0, 0.4, 1));
        b.until("agreed", |s| s.reading.is_none());
    }, |_, _| (), 1.4),
    film("mine-page", |b, _| {
        some(b);
        mine(b);
    }, |b, _| b.text("i"), 0.8),
    // ---- studio
    film("record", |b, _| place(b, Place::Studio), |b, _| {
        b.say(speech(150.0, 30.0, 0.4, 3));
        tap(b, "Record")
    }, 1.4),
    film("record-stop", |b, _| {
        place(b, Place::Studio);
        tap(b, "Record");
        b.say(speech(150.0, 30.0, 0.4, 3));
        b.run(4.0);
    }, |b, _| b.text("r"), 1.4),
    film("take-voice", voices, |b, _| tap(b, "Bram, version"), 1.0),
    film("take-other", voices, |b, _| tap(b, "Podcast opener"), 1.0),
    film("take-new-voice", voices, |b, _| b.send(Command::Revoice(b.state().takes[0].id.clone(), plain(b, "Zuzu"))), 1.4),
    film("take-delete", voices, |b, _| b.send(Command::DeleteTake(b.state().takes[0].id.clone())), 1.0),
    film("studio-drop", takes, |b, _| {
        b.h.move_to(b.h.ui.size.x * 0.72, 300.0);
        b.h.event(Event::FilesOver(vec!["a.wav".into(), "b.wav".into()]));
    }, 0.6),
    film("drop-anywhere", |b, _| choose(b, "Saoirse"), |b, _| {
        let p = b.h.rect("Juno, Bold").center();
        b.h.move_to(p.x, p.y);
        b.h.event(Event::FilesOver(vec!["a.wav".into(), "b.wav".into()]));
    }, 0.8),
    // ---- soundboard
    film("pad-play", pads, |b, _| tap(b, "Applause"), 1.0),
    film("pad-add", pads, |b, d| b.send(Command::AddPad(noises::write(d, 9)[8].clone())), 1.2),
    film("pad-edit", |b, d| {
        pads(b, d);
        b.point("Door bell");
        b.run(0.3);
    }, |b, _| tap(b, "Change Door bell"), 0.8),
    film("pad-delete", pads, |b, _| b.send(Command::DeletePad(b.state().board.pads[2].id)), 1.0),
    // ---- settings
    film("settings-jump", |b, _| place(b, Place::Settings), |b, _| tap(b, "Go to Privacy"), 0.9),
    film("settings-ask", |b, _| {
        place(b, Place::Settings);
        tap(b, "Go to Privacy");
        b.run(1.2);
    }, |b, _| tap(b, "Delete"), 0.7),
];

/// A click whose pictures belong to the film: only the release is waited for.
fn tap(b: &mut Bench, label: &str) {
    b.click(label)
}
fn choose(b: &mut Bench, name: &str) {
    b.send(Command::Choose(b.voice(name)));
    b.run(1.2);
}
fn live(b: &mut Bench, name: &str) {
    choose(b, name);
    b.say(speech(150.0, 60.0, 0.4, 3));
    b.send(Command::Power(true));
    b.until("live", |s| s.live.on && s.live.silent.is_none());
    b.run(1.33);
}
fn place(b: &mut Bench, p: Place) {
    choose(b, "Saoirse");
    b.shell.view.go(p);
    b.run(1.4);
}
fn mine(b: &mut Bench) {
    place(b, Place::Mine)
}
fn some(b: &mut Bench) {
    for (name, x, y) in [("Saobram", "Saoirse", "Bram"), ("Gallery", "Sol", "Pip"), ("Night shift", "Vesper", "Ash")] {
        let n = b.state().library.voices.len();
        b.send(Command::Blend { parts: vec![(b.voice(x), 1.0), (b.voice(y), 0.8)], name: name.into() });
        b.until("blended", |s| s.library.voices.len() > n);
    }
}
fn put(b: &mut Bench, name: &str) {
    tap(b, "Find a voice");
    b.text(name);
    b.run(0.4);
    tap(b, name);
}
fn read(b: &mut Bench) {
    tap(b, "Read a line");
    b.run(0.4);
    b.say(speech(140.0, 6.0, 0.4, 1));
    b.until("read", |s| s.takes.first().is_some_and(|t| t.versions.len() == 6));
}
fn six(b: &mut Bench) {
    read(b);
    b.finish_jobs();
    b.run(1.6);
}
fn picked(b: &mut Bench) {
    six(b);
    b.key(NamedKey::Enter);
    b.run(1.6);
}
fn plain(b: &Bench, name: &str) -> Sound {
    Sound { voice: b.voice(name), tuning: Default::default() }
}
fn takes(b: &mut Bench, d: &Path) {
    place(b, Place::Studio);
    for (i, (name, hz, seconds)) in [("Podcast opener", 108.0, 31.0), ("Read aloud", 150.0, 12.0)].into_iter().enumerate() {
        b.send(Command::AddTake(noises::talk(d, name, hz, seconds, 2 + i as u64)));
        b.run(0.05);
        b.until("opened", |s| s.opening == 0 && s.takes.len() > i);
        b.run(0.1);
    }
    b.run(1.0);
}
fn voices(b: &mut Bench, d: &Path) {
    takes(b, d);
    let id = b.state().takes[0].id.clone();
    ["Saoirse", "Juno", "Bram"].iter().for_each(|n| b.send(Command::Revoice(id.clone(), plain(b, n))));
    b.until("converted", |s| s.takes[0].versions.len() == 3 && s.takes[0].versions.iter().all(|v| v.progress == Progress::Done));
    b.send(Command::Play(id, Side::Version(0)));
    b.until("plays", |s| s.player.playing);
    b.run(1.0);
}
fn pads(b: &mut Bench, d: &Path) {
    place(b, Place::Soundboard);
    noises::write(d, 8).into_iter().for_each(|f| b.send(Command::AddPad(f)));
    b.until("added", |s| s.board.pads.len() == 8);
    b.run(1.2);
}

const COLUMNS: u32 = 3;
const PICTURES: usize = 12;

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().unwrap_or_else(|| "out/films".into());
    let wanted: Vec<String> = args.collect();
    let small = wanted.iter().any(|w| w == "small");
    let calm = wanted.iter().any(|w| w == "calm");
    let names: Vec<&String> = wanted.iter().filter(|w| !["small", "large", "calm"].contains(&w.as_str())).collect();
    let (w, h) = if small { (820.0, 560.0) } else { (1180.0, 760.0) };
    std::fs::create_dir_all(&dir).expect("a folder");
    for f in FILMS {
        if !names.is_empty() && !names.iter().any(|n| *n == f.name || n.ends_with('*') && f.name.starts_with(n.trim_end_matches('*'))) {
            continue;
        }
        let files = Scratch::new("films");
        let studio = ShowStudio::new(40);
        let mut b = if f.first { Bench::first(w, h, 1.0, studio, f.plugged) } else { Bench::cast(w, h, 1.0, studio, f.plugged) };
        b.h.ui.reduced_motion = calm;
        if !f.first {
            b.h.event(Event::Move(vec2(4.0, 60.0)));
        }
        (f.before)(&mut b, files.path());
        let start = b.h.time;
        (f.then)(&mut b, files.path());
        let (tw, th) = (w as u32 * 2 / 3, h as u32 * 2 / 3);
        let mut sheet = RgbaImage::new(COLUMNS * (tw + 6), (PICTURES as u32).div_ceil(COLUMNS) * (th + 6));
        for i in 0..PICTURES {
            // Most of a movement is in its first half: the pictures are closer together there.
            let at = start + f.seconds * ((i + 1) as f64 / PICTURES as f64).powf(1.5);
            while b.h.time < at {
                b.frame();
            }
            let p = b.h.capture().expect("a picture");
            let p = imageops::resize(&p, tw, th, imageops::FilterType::Triangle);
            let (x, y) = (i as u32 % COLUMNS * (tw + 6), i as u32 / COLUMNS * (th + 6));
            imageops::replace(&mut sheet, &p, x as i64, y as i64);
        }
        let path = Path::new(&dir).join(format!("{}{}{}.png", f.name, if small { "-small" } else { "" }, if calm { "-calm" } else { "" }));
        sheet.save(&path).expect("a file");
        println!("{}", path.display());
    }
}

//! Pictures of the first start and of "My voices", drawn without a window. Used like `shots`.
//! `cargo run -p voice-changer --example shots_first -- <folder> [name or size...]`

use std::path::Path;
use vc_core::{Command, Fact, InstallStep, Permission, testing::speech};
use voice_changer::{
    platform::Event,
    testing::{Bench, Plugged, ShowStudio},
};

type Act = fn(&mut Bench);

const ALL: Plugged = Plugged { mic: true, virtual_mic: true, phones: true };
const BARE: Plugged = Plugged { virtual_mic: false, ..ALL };

/// Name, whether it is the first start, hardware, what happens before the picture.
const SHOTS: &[(&str, bool, Plugged, Act)] = &[
    ("welcome-arriving", true, ALL, |_| {}),
    ("welcome", true, ALL, |b| b.run(2.0)),
    ("welcome-wanting", true, ALL, |b| {
        b.point("Read a line");
        b.run(1.0);
    }),
    ("welcome-asking", true, ALL, |b| {
        b.platform.answer.set(Permission::NotAsked);
        b.send(Command::Tell(Fact::Microphone(Permission::NotAsked)));
        b.click("Read a line");
        b.run(2.0);
    }),
    ("welcome-blocked", true, ALL, |b| {
        b.platform.answer.set(Permission::Denied);
        b.send(Command::Tell(Fact::Microphone(Permission::Denied)));
        b.click("Read a line");
        b.run(2.0);
    }),
    ("welcome-line", true, ALL, |b| {
        b.click("Read a line");
        b.run(1.5);
    }),
    ("welcome-reading", true, ALL, |b| {
        b.click("Read a line");
        b.run(1.0);
        b.say(speech(140.0, 6.0, 0.4, 1));
        b.run(3.1);
    }),
    ("welcome-quiet", true, ALL, |b| {
        b.click("Read a line");
        b.run(1.0);
        b.say(speech(140.0, 6.0, 0.012, 1));
        b.run(3.4);
    }),
    ("welcome-unheard", true, ALL, |b| {
        b.click("Read a line");
        b.until("gives up", |s| !s.notices.is_empty() && s.reading.is_none());
        b.run(1.5);
    }),
    ("welcome-split-1", true, ALL, |b| split(b, 0.12)),
    ("welcome-split-2", true, ALL, |b| split(b, 0.24)),
    ("welcome-split-3", true, ALL, |b| split(b, 0.40)),
    ("welcome-six", true, ALL, |b| {
        six(b);
        b.run(2.4);
    }),
    ("welcome-six-other", true, ALL, |b| {
        six(b);
        b.key(vc_ui::input::NamedKey::ArrowRight);
        b.key(vc_ui::input::NamedKey::ArrowRight);
        b.run(2.0);
    }),
    ("welcome-six-own", true, ALL, |b| {
        six(b);
        let p = b.h.rect("Hold to hear yourself").center();
        b.press_at(p);
        b.run(1.6);
    }),
    ("welcome-pick-mid", true, BARE, |b| {
        picked(b);
        b.run(0.18);
    }),
    ("welcome-yours", true, BARE, |b| {
        picked(b);
        b.run(2.0);
    }),
    ("welcome-offer", true, BARE, |b| {
        picked(b);
        b.run(1.0);
        b.click("Go live");
        b.run(1.5);
    }),
    ("welcome-installing", true, BARE, |b| {
        picked(b);
        b.run(1.0);
        b.click("Go live");
        b.run(0.5);
        b.send(Command::Tell(Fact::Install(InstallStep::Started)));
        b.run(0.1);
        b.platform.out.event(Event::Step(voice_changer::platform::Step::YourTurn));
        b.run(1.5);
    }),
    ("welcome-cancelled", true, BARE, |b| {
        picked(b);
        b.run(1.0);
        b.click("Go live");
        b.run(0.5);
        b.send(Command::Tell(Fact::Install(InstallStep::Cancelled)));
        b.run(1.5);
    }),
    ("welcome-guide", true, ALL, |b| {
        picked(b);
        b.run(1.0);
        b.click("Go live");
        b.run(2.0);
    }),
    ("welcome-heard", true, ALL, |b| {
        picked(b);
        b.run(1.0);
        b.say(speech(150.0, 60.0, 0.4, 3));
        b.click("Go live");
        b.run(1.0);
        b.send(Command::Tell(Fact::Heard(true)));
        b.platform.out.event(Event::Listeners(vec!["Discord".into()]));
        b.run(1.8);
    }),
    ("welcome-leaving", true, ALL, |b| {
        picked(b);
        b.run(1.0);
        b.click("Look around first");
        b.run(0.25);
    }),
    ("welcome-done", true, ALL, |b| {
        picked(b);
        b.run(1.0);
        b.click("Look around first");
        b.run(2.0);
    }),
    ("mine-empty", false, ALL, |b| open(b)),
    ("mine-empty-hover", false, ALL, |b| {
        open(b);
        b.point("Copy a voice");
        b.run(1.0);
    }),
    ("mine", false, ALL, |b| {
        some(b);
        open(b);
    }),
    ("mine-page", false, ALL, |b| {
        some(b);
        open(b);
        b.h.move_to(5.0, 300.0);
        b.text("i");
        b.run(1.0);
    }),
    ("mine-delete", false, ALL, |b| {
        some(b);
        open(b);
        b.text("i");
        b.run(0.6);
        b.click("Delete");
        b.run(0.6);
    }),
    ("blend-empty", false, ALL, |b| {
        open(b);
        b.click("Blend voices");
        b.run(1.5);
    }),
    ("blend-one", false, ALL, |b| {
        table(b, &["Saoirse"]);
    }),
    ("blend-two", false, ALL, |b| {
        table(b, &["Saoirse", "Bram"]);
    }),
    ("blend-dragging", false, ALL, |b| {
        table(b, &["Saoirse", "Corin", "Pip"]);
        let (p, c) = (b.h.rect("Corin on the table").center(), middle(b));
        b.press_at(p);
        glide(b, p, p + (c - p) * 0.62);
        b.run(0.8);
    }),
    ("blend-out", false, ALL, |b| {
        table(b, &["Saoirse", "Bram", "Pip"]);
        let (p, c) = (b.h.rect("Bram on the table").center(), middle(b));
        b.press_at(p);
        glide(b, p, p + (p - c) * 1.1);
        b.run(0.6);
    }),
    ("blend-listening", false, ALL, |b| {
        b.send(Command::ReadLine);
        b.run(0.4);
        b.say(speech(140.0, 6.0, 0.4, 1));
        b.until("read", |s| s.takes.first().is_some_and(|t| t.versions.len() == 6));
        b.finish_jobs();
        table(b, &["Saoirse", "Lazlo", "Sol", "Pip"]);
        b.click("Listen");
        b.until("plays", |s| s.player.playing);
        b.run(2.0);
    }),
    ("blend-kept", false, ALL, |b| {
        some(b);
        table(b, &["Saoirse", "Bram"]);
        b.click("Keep this voice");
        b.run(0.34);
    }),
    ("copy-start", false, ALL, |b| {
        open(b);
        b.click("Copy a voice");
        b.run(1.5);
    }),
    ("copy-consent", false, ALL, |b| {
        copy(b);
        b.say(speech(190.0, 9.0, 0.4, 1));
        b.run(4.0);
    }),
    ("copy-samples", false, ALL, |b| {
        copied(b);
        b.run(1.2);
    }),
    ("copy-making", false, ALL, |b| {
        copied(b);
        b.run(1.0);
        b.knobs.slow.store(true, std::sync::atomic::Ordering::Relaxed);
        b.click("Make the voice");
        b.until("begun", |s| s.cloning.as_ref().is_some_and(|c| c.made > 0.0));
        b.run(1.6);
    }),
    ("copy-page", false, ALL, |b| {
        copied(b);
        b.run(1.0);
        b.click("Make the voice");
        b.until("made", |s| s.cloning.is_none());
        b.run(4.0);
    }),
    ("copy-refused", false, ALL, |b| {
        copy(b);
        b.say(speech(190.0, 2.0, 0.4, 1));
        b.until("refused", |s| s.reading.is_none());
        b.run(1.2);
    }),
    ("real-welcome-six", true, ALL, |b| {
        six(b);
        b.key(vc_ui::input::NamedKey::ArrowRight);
        b.run(2.0);
    }),
    ("real-mine-page", false, ALL, |b| {
        let parts = vec![(b.voice("Galleon"), 1.0), (b.voice("Canyon"), 0.6), (b.voice("Lullaby"), 0.6)];
        b.send(Command::Blend { parts, name: "Gallaby".into() });
        b.until("blended", |s| s.library.voices.len() == 115);
        open(b);
        b.text("i");
        b.run(1.0);
    }),
];

fn open(b: &mut Bench) {
    let first = b.state().library.shown[20].clone();
    let voice = b.state().library.voices.iter().find(|v| v.info.name == "Saoirse").map_or(first, |v| v.info.id.clone());
    b.send(Command::Choose(voice));
    b.run(0.5);
    b.click("My voices");
    b.run(1.5);
}
/// Three voices of one's own.
fn some(b: &mut Bench) {
    for (name, x, y) in [("Saobram", "Saoirse", "Bram"), ("Gallery", "Sol", "Pip"), ("Night shift", "Vesper", "Ash")] {
        let n = b.state().library.voices.len();
        b.send(Command::Blend { parts: vec![(b.voice(x), 1.0), (b.voice(y), 0.8)], name: name.into() });
        b.until("blended", |s| s.library.voices.len() > n);
    }
}
fn table(b: &mut Bench, voices: &[&str]) {
    open(b);
    b.click("Blend voices");
    b.run(1.0);
    for v in voices {
        b.click("Find a voice");
        b.text(v);
        b.run(0.4);
        b.click(v);
        b.run(0.3);
        b.click("Find a voice");
        for _ in 0..v.len() {
            b.key(vc_ui::input::NamedKey::Backspace);
        }
        b.run(0.2);
    }
    b.h.move_to(5.0, 5.0);
    b.run(1.6);
}
fn middle(b: &Bench) -> vc_ui::geom::Vec2 {
    b.shell.view.mine.blend.forms().next().expect("a table").center()
}
/// Moves the pointer as a hand does.
fn glide(b: &mut Bench, from: vc_ui::geom::Vec2, to: vc_ui::geom::Vec2) {
    for i in 1..=20 {
        let p = from + (to - from) * (i as f32 / 20.0);
        b.h.move_to(p.x, p.y);
        b.frame();
    }
}
fn copy(b: &mut Bench) {
    open(b);
    b.click("Copy a voice");
    b.run(1.0);
    b.click("Start with the sentence");
    b.run(1.0);
}
fn copied(b: &mut Bench) {
    copy(b);
    b.say(speech(190.0, 9.0, 0.4, 1));
    b.until("agreed", |s| s.reading.is_none());
}

/// The line is read and the voices have just come apart.
fn split(b: &mut Bench, after: f64) {
    read(b);
    b.run(after);
}
fn read(b: &mut Bench) {
    b.click("Read a line");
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
    b.key(vc_ui::input::NamedKey::Enter);
}

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().unwrap_or_else(|| "out/shots/app".into());
    let wanted: Vec<String> = args.collect();
    let of = |what: &[&'static str]| {
        let named: Vec<&'static str> = what.iter().copied().filter(|w| wanted.iter().any(|x| x == w)).collect();
        if named.is_empty() { what.to_vec() } else { named }
    };
    let names: Vec<&'static str> = SHOTS.iter().map(|s| s.0).collect();
    for size in of(&["large", "small"]) {
        let (w, h) = if size == "large" { (1180.0, 760.0) } else { (820.0, 560.0) };
        for scale in of(&["@1", "@2"]) {
            for name in of(&names) {
                let k = if scale == "@1" { 1.0 } else { 2.0 };
                let Some((_, first, plugged, act)) = SHOTS.iter().find(|s| s.0 == name) else { continue };
                // The voices that really come with the app.
                let studio = if name.starts_with("real-") { ShowStudio::library() } else { ShowStudio::new(40) };
                let mut b = if *first { Bench::first(w, h, k, studio, *plugged) } else { Bench::cast(w, h, k, studio, *plugged) };
                act(&mut b);
                b.shot(Path::new(&dir).join(format!("{name}-{size}{scale}.png")));
                println!("{name} {size}{scale}");
            }
        }
    }
}

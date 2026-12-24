//! Pictures of the app in every state, drawn without a window.
//! `cargo run -p voice-changer --example shots -- <folder> [name or size...]`
//! Sizes are `large` (1180 x 760), `small` (820 x 560), `largest` (1180 x 760 with the largest type), and the scales `@1` and `@2`.

use std::path::Path;
use vc_core::{Command, Fact, Permission, state::Choice};
use vc_ui::input::NamedKey;
use voice_changer::{
    screens::Dialog,
    testing::{Bench, MIC, PHONES, Plugged, ShowStudio},
};

type Act = fn(&mut Bench);

const ALL: Plugged = Plugged { mic: true, virtual_mic: true, phones: true };

/// Name, hardware, what happens before the picture.
const SHOTS: &[(&str, Plugged, Act)] = &[
    ("nobody-yet", ALL, |_| {}),
    ("rest", ALL, |b| choose(b, "Saoirse")),
    ("travel", ALL, |b| {
        choose(b, "Saoirse");
        b.click("Odile, Poised");
        b.run(0.17);
    }),
    ("hover", ALL, |b| {
        choose(b, "Saoirse");
        b.point("Juno, Bold");
        b.run(0.45);
    }),
    ("live", ALL, |b| live(b, "Saoirse")),
    ("long-name", ALL, |b| {
        long(b);
    }),
    ("long-name-elsewhere", ALL, |b| {
        long(b);
        b.click("Studio");
        b.run(1.5);
    }),
    ("live-deep", ALL, |b| {
        live(b, "Bram");
        b.send(Command::Favourite(b.voice("Bram"), true));
        b.send(Command::Favourite(b.voice("Marlow"), true));
        b.run(0.6);
    }),
    ("live-violet", ALL, |b| live(b, "Zuzu")),
    ("hear-myself", ALL, |b| {
        live(b, "Maren");
        b.click("Hear myself");
        b.run(1.6);
    }),
    ("comparing", ALL, |b| {
        live(b, "Maren");
        b.click("Hear myself");
        b.run(1.2);
        b.send(Command::Compare(true));
        b.run(0.9);
    }),
    ("speak-as-me", ALL, |b| {
        live(b, "Saoirse");
        b.click("Speak as me");
        b.run(1.7);
    }),
    ("speak-as-me-elsewhere", ALL, |b| {
        live(b, "Saoirse");
        b.click("Speak as me");
        b.click("Soundboard");
        b.run(1.7);
    }),
    ("speak-as-me-behind-a-sheet", ALL, |b| {
        live(b, "Saoirse");
        b.click("Speak as me");
        b.run(0.4);
        b.shell.view.dialogs.open(Dialog::Keys);
        b.run(1.5);
    }),
    ("recording-elsewhere", ALL, |b| {
        choose(b, "Saoirse");
        b.send(Command::Record(true));
        b.run(1.2);
        b.click("Microphone");
        b.run(0.8);
    }),
    ("listening-to-nothing", ALL, |b| {
        choose(b, "Saoirse");
        b.platform.out.tell(Fact::Heard(true));
        b.platform.out.event(voice_changer::platform::Event::Listeners(vec!["Discord".into()]));
        b.run(0.4);
        b.click("Output");
        b.run(0.8);
    }),
    ("muted", ALL, |b| {
        live(b, "Saoirse");
        b.click("Mute");
        b.run(1.2);
    }),
    ("loading-first", ALL, |b| {
        choose(b, "Saoirse");
        b.knobs.hold(true);
        b.send(Command::SetQuality(Some(vc_voice::Quality::Best)));
        b.click("Start");
        b.run(1.0);
    }),
    ("loading-next", ALL, |b| {
        live(b, "Saoirse");
        b.knobs.hold(true);
        b.send(Command::SetQuality(Some(vc_voice::Quality::Best)));
        b.click("Juno, Bold");
        b.run(1.0);
    }),
    ("no-microphone", Plugged { mic: false, ..ALL }, |b| {
        choose(b, "Saoirse");
        b.click("Start");
        b.run(2.0);
    }),
    ("microphone-blocked", ALL, |b| {
        choose(b, "Saoirse");
        b.send(Command::Tell(Fact::Microphone(Permission::Denied)));
        b.click("Start");
        b.run(2.0);
    }),
    ("microphone-silent", ALL, |b| {
        live(b, "Saoirse");
        b.sim.set_signal(MIC, std::sync::Arc::new(|_| 0.0));
        b.run(3.5);
    }),
    ("no-virtual-microphone", Plugged { virtual_mic: false, ..ALL }, |b| {
        choose(b, "Saoirse");
        b.click("Start");
        b.run(2.0);
    }),
    ("install", Plugged { virtual_mic: false, ..ALL }, |b| {
        choose(b, "Saoirse");
        b.shell.view.dialogs.open(Dialog::Install);
        b.run(1.0);
    }),
    ("guide", ALL, |b| {
        live(b, "Saoirse");
        b.shell.view.dialogs.open(Dialog::Guide);
        b.run(1.0);
    }),
    ("guide-keys-taken", ALL, |b| {
        live(b, "Saoirse");
        let mute = b.state().hotkeys.bindings.iter().find(|x| x.action == vc_core::keys::HotAction::Mute).expect("suggested keys").chord.clone();
        b.platform.taken.borrow_mut().push(mute);
        b.send(Command::EnableHotkeys(true));
        b.send(Command::Mute(true));
        b.platform.out.tell(Fact::Heard(true));
        b.platform.out.event(voice_changer::platform::Event::Listeners(vec!["Discord".into(), "Zoom".into()]));
        b.shell.view.dialogs.open(Dialog::Guide);
        b.run(1.2);
    }),
    ("read", ALL, |b| {
        choose(b, "Saoirse");
        b.shell.view.dialogs.open(Dialog::Read);
        b.send(Command::ReadLine);
        b.run(0.4);
        b.say(vc_core::testing::speech(140.0, 6.0, 0.3, 1));
        b.run(3.4);
    }),
    ("keys", ALL, |b| {
        choose(b, "Saoirse");
        b.text("?");
        b.run(1.0);
    }),
    ("microphone-lost", ALL, |b| {
        b.sim.plug(vc_audio::sim::SimDevice::new("Desk microphone", vc_audio::Direction::Input, 48_000.0));
        let name = "Desk microphone".to_string();
        b.send(Command::Microphone(Choice::Device { uid: name.clone(), name }));
        live(b, "Saoirse");
        b.sim.unplug("Desk microphone");
        b.run(2.0);
    }),
    ("headphones-lost", ALL, |b| {
        live(b, "Saoirse");
        b.click("Hear myself");
        b.run(1.5);
        b.sim.unplug(PHONES);
        b.run(1.6);
    }),
    ("feedback-risk", Plugged { phones: false, ..ALL }, |b| {
        live(b, "Saoirse");
        b.click("Hear myself");
        b.run(1.5);
    }),
    ("overloaded", ALL, |b| {
        live(b, "Saoirse");
        b.sim.set_cost(Box::new(|_| 0.055));
        b.run(4.0);
        b.sim.set_cost(Box::new(|_| 0.001));
        b.run(1.5);
    }),
    ("engine-failed", ALL, |b| {
        b.knobs.fail.store(true, std::sync::atomic::Ordering::Relaxed);
        choose(b, "Saoirse");
        b.click("Start");
        b.run(1.6);
    }),
    ("light-microphone", ALL, |b| {
        live(b, "Saoirse");
        b.click("Microphone");
        b.run(0.8);
    }),
    ("light-output", Plugged { virtual_mic: false, ..ALL }, |b| {
        choose(b, "Saoirse");
        b.click("Start");
        b.run(1.0);
        b.click("Output");
        b.run(0.8);
    }),
    ("sound", ALL, |b| {
        choose(b, "Saoirse");
        b.click("Sound");
        b.run(1.0);
    }),
    ("sound-tuned", ALL, |b| {
        choose(b, "Saoirse");
        b.send(Command::SavePreset("Stream".into()));
        b.click("Sound");
        b.send(Command::Offset(4.0));
        b.send(Command::SetShape(vc_core::chain::Shape { size: 0.0, breath: 0.6, grit: 0.0, brightness: -0.4 }));
        b.send(Command::SetCharacter(Some(vc_core::chain::Character { id: "robot".into(), amount: 0.8 })));
        b.send(Command::SavePreset("Late show robot".into()));
        b.run(1.2);
        b.h.move_to(1000.0_f32.min(b.h.ui.size.x - 100.0), 420.0);
        b.h.event(vc_ui::input::Event::Wheel(vc_ui::geom::vec2(0.0, 14.0)));
        b.run(1.0);
    }),
    ("about", ALL, |b| {
        choose(b, "Saoirse");
        speak_first(b);
        b.point("Juno, Bold");
        b.run(0.2);
        b.text("i");
        b.run(1.4);
    }),
    ("about-origin", ALL, |b| {
        choose(b, "Saoirse");
        b.point("Juno, Bold");
        b.run(0.2);
        b.text("i");
        b.run(1.0);
        b.click("Where it comes from");
        b.run(1.0);
    }),
    ("about-mid", ALL, |b| {
        choose(b, "Saoirse");
        b.point("Juno, Bold");
        b.run(0.2);
        b.text("i");
        b.run(0.16);
    }),
    ("preview", ALL, |b| {
        choose(b, "Saoirse");
        speak_first(b);
        b.point("Juno, Bold");
        b.run(0.7);
        b.until("plays", |s| s.player.playing);
        b.run(0.5);
    }),
    ("filters", ALL, |b| {
        choose(b, "Saoirse");
        b.click("Accent");
        b.run(0.8);
    }),
    ("filtered", ALL, |b| {
        choose(b, "Saoirse");
        high(b);
        b.click("Tone");
        b.run(0.4);
        b.click("Bright");
        b.run(1.2);
    }),
    ("filter-mid", ALL, |b| {
        choose(b, "Saoirse");
        high(b);
        b.run(0.14);
    }),
    ("nothing-found", ALL, |b| {
        choose(b, "Saoirse");
        b.click("Search voices");
        b.text("zzz");
        b.run(1.0);
    }),
    ("no-favourites", ALL, |b| {
        choose(b, "Saoirse");
        b.click("Favourites only");
        b.run(1.0);
    }),
    ("keyboard", ALL, |b| {
        choose(b, "Saoirse");
        b.click("Search voices");
        b.key(NamedKey::Enter);
        for _ in 0..12 {
            b.key(NamedKey::Tab);
            if b.h.ui.focused().is_some_and(|f| b.h.ui.rect(f).h > 120.0) {
                break;
            }
        }
        b.key(NamedKey::ArrowRight);
        b.key(NamedKey::ArrowDown);
        b.run(0.45);
    }),
    ("news", ALL, |b| {
        choose(b, "Saoirse");
        b.send(Command::Preview(b.voice("Juno")));
        b.send(Command::Tell(Fact::Microphone(Permission::Unknown)));
        b.run(1.2);
    }),
    ("elsewhere", ALL, |b| {
        live(b, "Saoirse");
        b.click("Studio");
        b.run(1.6);
    }),
    ("elsewhere-mid", ALL, |b| {
        live(b, "Saoirse");
        b.click("Studio");
        b.run(0.18);
    }),
    ("elsewhere-trouble", Plugged { virtual_mic: false, ..ALL }, |b| {
        choose(b, "Saoirse");
        b.click("Start");
        b.click("Settings");
        b.run(1.6);
    }),
];

/// The voices that really come with the app.
const REAL: &[(&str, Act)] = &[
    ("best", |b| {
        b.send(Command::Choose(b.state().library.best[0].voice.clone()));
        b.run(1.4);
    }),
    ("best-nobody-yet", |_| {}),
    ("best-live", |b| {
        let s = b.state();
        live(b, &voice_changer::words::name_of(&s, &s.library.best[1].voice));
        let at = b.h.ui.find("All 114 voices").expect("the button");
        b.h.move_to(at.x + 200.0, at.y - 60.0);
        b.run(0.5);
    }),
    ("best-and-yours", |b| {
        for v in ["Lullaby", "Serenade", "Canyon", "Kestrel"] {
            b.send(Command::Favourite(b.voice(v), true))
        }
        b.send(Command::Blend { parts: vec![(b.voice("Papaya"), 1.0), (b.voice("Canyon"), 1.0)], name: "Halfway".into() });
        b.until("blended", |s| s.library.voices.len() == 115);
        choose(b, "Banjo");
    }),
    ("best-sound", |b| {
        b.send(Command::Choose(b.state().library.best[3].voice.clone()));
        b.shell.view.sound.open = true;
        b.run(1.4);
    }),
    ("best-between", |b| {
        b.send(Command::Choose(b.state().library.best[0].voice.clone()));
        b.run(1.4);
        b.click("All 114 voices");
        b.run(0.14);
    }),
    ("library", |b| {
        b.send(Command::AllVoices(true));
        let s = b.state();
        b.send(Command::Choose(s.library.shown[60].clone()));
        b.run(1.4);
    }),
    ("library-origin", |b| {
        b.send(Command::AllVoices(true));
        let s = b.state();
        b.send(Command::Choose(s.library.shown[24].clone()));
        b.run(1.4);
        b.h.move_to(b.h.ui.size.x - 330.0, 330.0);
        b.run(0.1);
        b.text("i");
        b.run(1.0);
        b.click("Where it comes from");
        b.run(1.0);
    }),
];

fn choose(b: &mut Bench, name: &str) {
    b.send(Command::Choose(b.voice(name)));
    b.run(1.2);
}

/// A voice whose maker likes words.
fn long(b: &mut Bench) {
    let parts = vec![(b.voice("Saoirse"), 1.0), (b.voice("Bram"), 0.6)];
    let n = b.state().library.voices.len();
    b.send(Command::Blend { parts, name: "Grandfather Bartholomew from the lighthouse".into() });
    b.until("blended", |s| s.library.voices.len() > n);
    live(b, "Grandfather Bartholomew from the lighthouse");
}

/// In a small window the heights are in a menu.
fn high(b: &mut Bench) {
    if !b.sees("High") {
        b.click("Pitch");
        b.run(0.4);
    }
    b.click("High");
}

/// Live and in the middle of a word.
fn live(b: &mut Bench, name: &str) {
    choose(b, name);
    b.say(vc_core::testing::speech(150.0, 60.0, 0.4, 3));
    b.send(Command::Power(true));
    b.until("live", |s| s.live.on && s.live.silent.is_none());
    b.run(1.33);
}

/// The sentence that previews play.
fn speak_first(b: &mut Bench) {
    b.send(Command::ReadLine);
    b.run(0.4);
    b.say(vc_core::testing::speech(140.0, 6.0, 0.3, 1));
    b.until("read and converted", |s| s.reading.is_none() && s.takes.first().is_some_and(|t| t.versions.len() == 6));
    b.finish_jobs();
    b.run(0.2);
}

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().unwrap_or_else(|| "out/shots/app".into());
    let wanted: Vec<String> = args.collect();
    let of = |what: &[&'static str]| {
        let named: Vec<&'static str> = what.iter().copied().filter(|w| wanted.iter().any(|x| x == w)).collect();
        if named.is_empty() { what.to_vec() } else { named }
    };
    let names: Vec<&'static str> = SHOTS.iter().map(|s| s.0).chain(REAL.iter().map(|s| s.0)).collect();
    for size in of(&["large", "small", "largest"]) {
        let (w, h, zoom) = match size {
            "large" => (1180.0, 760.0, 1.0),
            "small" => (820.0, 560.0, 1.0),
            _ => (1180.0 / 1.3, 760.0 / 1.3, 1.3),
        };
        for scale in of(&["@1", "@2"]) {
            for name in of(&names) {
                let k = if scale == "@1" { zoom } else { 2.0 * zoom };
                let mut b;
                if let Some((_, plugged, act)) = SHOTS.iter().find(|s| s.0 == name) {
                    b = Bench::with(w, h, k, 40, *plugged);
                    act(&mut b);
                } else if let Some((_, act)) = REAL.iter().find(|s| s.0 == name) {
                    b = Bench::cast(w, h, k, ShowStudio::library(), ALL);
                    act(&mut b);
                } else {
                    continue;
                }
                b.shot(Path::new(&dir).join(format!("{name}-{size}{scale}.png")));
                println!("{name} {size}{scale}");
            }
        }
    }
}

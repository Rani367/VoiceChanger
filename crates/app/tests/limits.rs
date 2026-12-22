//! More of everything than anybody will have, the smallest and the largest window, every notice with its
//! button, and what a screen reader and a keyboard can reach.

use std::{collections::HashSet, sync::atomic::Ordering::Relaxed, time::Instant};
use vc_audio::{Direction, Transport, VIRTUAL_SINK_UID, sim::SimDevice};
use vc_core::{
    Command, Fact, InstallStep, Permission, State,
    codec::Format,
    state::{Choice, Hear, Side, Sound},
    store::Scratch,
    testing::speech,
};
use vc_ui::{
    geom::vec2,
    input::{Event, KeyPress, NamedKey},
};
use voice_changer::{
    platform::{Page, fake::Did},
    screens::{Dialog, Place, mine::Room},
    testing::{Bench, MIC, PHONES, Plugged, noises},
};

const ALL: Plugged = Plugged { mic: true, virtual_mic: true, phones: true };

/// Draws until all jobs are done.
fn wait(b: &mut Bench) {
    b.run(0.1);
    b.finish_jobs();
    b.run(0.4);
}
fn live(b: &mut Bench) {
    b.send(Command::Choose(b.voice("Saoirse")));
    b.say(speech(150.0, 120.0, 0.4, 3));
    b.send(Command::Power(true));
    b.run(1.5);
}

#[test]
fn hundreds_of_everything_at_every_size() {
    let dir = Scratch::new("many");
    let mut b = Bench::with(1180.0, 760.0, 1.0, 400, ALL);
    let (talk, horn) = (noises::talk(dir.path(), "Talk", 140.0, 0.4, 1), noises::write(dir.path(), 5).remove(4));
    for _ in 0..200 {
        b.send(Command::AddTake(talk.clone()));
        b.send(Command::AddPad(horn.clone()));
    }
    for v in b.state().library.voices.iter().skip(40).take(150) {
        b.send(Command::Favourite(v.info.id.clone(), true))
    }
    for i in 0..60 {
        b.send(Command::SavePreset(format!("Preset {i}")))
    }
    b.send(Command::Choose(b.voice("Saoirse")));
    wait(&mut b);
    for i in 0..60 {
        b.send(Command::SavePreset(format!("Preset {i}")))
    }
    let takes = b.state().takes.clone();
    for v in b.state().library.voices.iter().take(9) {
        b.send(Command::Revoice(takes[0].id.clone(), Sound { voice: v.info.id.clone(), tuning: Default::default() }));
    }
    b.send(Command::ConvertFiles(vec![talk; 120], Sound { voice: b.voice("Juno"), tuning: Default::default() }, Format::Wav));
    wait(&mut b);
    let s = b.state();
    assert_eq!((s.takes.len(), s.board.pads.len(), s.library.voices.len(), s.files.len()), (200, 200, 400, 120), "{:?}", s.notices);
    b.shell.view.sound.open = true;
    for (w, h, scale) in [(820.0, 560.0, 2.0), (631.0, 431.0, 1.3), (1180.0, 760.0, 1.0), (5120.0, 2880.0, 1.0), (2560.0, 1440.0, 2.0), (3840.0, 700.0, 1.0)] {
        (b.h.ui.size, b.h.ui.scale) = (vec2(w, h), scale);
        for p in Place::ALL.into_iter().rev() {
            b.shell.view.go(p);
            b.run(1.2);
            let start = Instant::now();
            b.run(0.25);
            let ms = start.elapsed().as_secs_f64() * 1e3 / 30.0;
            let shapes = b.h.scene.stats().0;
            println!("{w} by {h} at {scale}, {:<10} {shapes:>5} shapes, {ms:.1} ms", p.name());
            // The largest window shows some five hundred cards at once.
            assert!(shapes < if w > 4000.0 { 13_000 } else if w > 2000.0 { 8000 } else { 3000 }, "{p:?}: {shapes} shapes");
            // What does not scroll and can be pressed lies in the window.
            let bar = b.h.rect(p.name());
            assert!(bar.x >= 0.0 && bar.right() <= w, "{p:?} at {w}: {bar:?}");
            b.h.move_to(w * 0.7, h * 0.6);
            for _ in 0..20 {
                b.h.event(Event::Wheel(vec2(0.0, 9.0)));
                b.frame();
            }
        }
        // A picture of this size can be made at all.
        let picture = b.h.capture().expect("a picture");
        if let Ok(dir) = std::env::var("LIMITS") {
            picture.save(format!("{dir}/limits-{w}x{h}.png")).unwrap()
        }
    }
    assert!(b.shell.portraits() < 1500, "{}", b.shell.portraits());
}

// ---- notices --------------------------------------------------------------------------------------

type Setup = fn(&mut Bench, &Scratch);
type Check = fn(&Bench) -> bool;

fn did(b: &Bench, d: &Did) -> bool {
    b.platform.did.borrow().contains(d)
}

/// Every notice that can be brought about here: it is seen, and its button does what it says.
#[test]
fn every_notice_and_its_button() {
    let all: &[(&str, Setup, &str, Check)] = &[
        ("MicNotAsked", |b, _| { b.send(Command::Tell(Fact::Microphone(Permission::NotAsked))); live(b) }, "Allow", |b| did(b, &Did::AskMicrophone) && b.state().devices.microphone_now.is_some()),
        ("MicDenied", |b, _| { b.send(Command::Tell(Fact::Microphone(Permission::Denied))); live(b) }, "Open settings", |b| did(b, &Did::Open(Page::Microphone))),
        ("MicDead", |b, _| { b.sim.set_signal(MIC, std::sync::Arc::new(|_| 0.0)); live(b); b.run(3.0) }, "Open settings", |b| did(b, &Did::Open(Page::Microphone))),
        ("NoMicrophone", |b, _| { b.sim.unplug(MIC); live(b) }, "Open sound settings", |b| did(b, &Did::Open(Page::Sound))),
        ("MicLost", |b, _| {
            b.sim.plug(SimDevice::new("Desk", Direction::Input, 48_000.0));
            b.run(0.2);
            b.send(Command::Microphone(Choice::Device { uid: "Desk".into(), name: "Desk".into() }));
            live(b);
            b.sim.unplug("Desk");
            b.run(1.0)
        }, "Keep this one", |b| b.state().devices.microphone == Choice::System),
        ("BluetoothMic", |b, _| {
            let mut d = SimDevice::new("Buds", Direction::Input, 24_000.0);
            d.info.transport = Transport::Bluetooth;
            b.sim.plug(d);
            b.sim.set_signal("Buds", std::sync::Arc::new(|t| 0.1 * (t * 900.0).sin() as f32));
            b.run(0.2);
            b.send(Command::Microphone(Choice::Device { uid: "Buds".into(), name: "Buds".into() }));
            live(b)
        }, "Switch microphone", |b| b.state().devices.microphone != Choice::Device { uid: "Buds".into(), name: "Buds".into() }),
        ("NoVoice", |b, _| b.send(Command::Power(true)), "Show voices", |b| b.shell.view.place == Place::Voices),
        ("ModelDamaged", |b, _| { b.knobs.fail.store(true, Relaxed); b.send(Command::SetQuality(Some(vc_voice::Quality::Fastest))); live(b); b.finish_jobs(); b.run(0.6) }, "Install again", |b| b.platform.did.borrow().iter().any(|d| matches!(d, Did::Reveal(_)))),
        ("EngineCrashed", |b, _| {
            live(b);
            // Three times in a row: now the core waits for somebody to try again.
            for _ in 0..3 {
                b.knobs.panic.store(true, Relaxed);
                b.run(0.8);
                b.finish_jobs();
                b.run(0.8)
            }
        }, "Start again", |b| b.state().live.silent.is_none()),
        ("NoVirtualMic", |b, _| { b.sim.unplug(VIRTUAL_SINK_UID); live(b) }, "Add microphone", |b| b.sees("Not now")),
        ("InstallFailed", |b, _| { b.sim.unplug(VIRTUAL_SINK_UID); b.send(Command::Tell(Fact::Install(InstallStep::Failed("The installer stopped.".into())))); live(b) }, "Add microphone", |b| b.sees("Not now")),
        ("NeedsRestart", |b, _| { b.sim.unplug(VIRTUAL_SINK_UID); b.send(Command::Tell(Fact::Install(InstallStep::NeedsRestart))); live(b) }, "Restart", |b| b.sees("Restart the computer now?")),
        ("NotLoaded", |b, _| { b.sim.unplug(VIRTUAL_SINK_UID); b.send(Command::Tell(Fact::Install(InstallStep::Finished))); live(b) }, "Restart sound", |b| did(b, &Did::RestartAudio)),
        ("Outdated", |b, _| { b.send(Command::Tell(Fact::Driver { installed: Some(1), bundled: 2 })); live(b) }, "Update", |b| b.sees("Not now")),
        ("NobodyListens", |b, _| { b.send(Command::Tell(Fact::Heard(false))); live(b) }, "Show me how", |b| b.sees("Pick it in your app")),
        ("HearNeedsHeadphones", |b, _| { b.sim.unplug(PHONES); b.run(0.3); b.send(Command::HearMyself { on: true, anyway: false }); live(b) }, "These are headphones", |b| !matches!(b.state().live.hear, Hear::Blocked(_))),
        ("HeadphonesLost", |b, _| { b.send(Command::HearMyself { on: true, anyway: false }); live(b); b.sim.unplug(PHONES); b.run(0.8) }, "Use the default", |b| b.state().devices.headphones == Choice::System),
        ("Unusable", |b, d| { let p = d.path().join("no.mp3"); std::fs::write(&p, "no").unwrap(); b.send(Command::AddPad(p)); wait(b) }, "Choose another file", |b| b.shell.view.place == Place::Soundboard),
        ("TakeDeleted", |b, d| {
            b.send(Command::AddTake(noises::talk(d.path(), "Talk", 140.0, 0.5, 1)));
            wait(b);
            b.send(Command::DeleteTake(b.state().takes[0].id.clone()));
            wait(b)
        }, "Undo", |b| b.state().takes.len() == 1),
        ("Saved", |b, d| {
            b.send(Command::AddTake(noises::talk(d.path(), "Talk", 140.0, 0.5, 1)));
            wait(b);
            b.send(Command::ExportTake(b.state().takes[0].id.clone(), Side::Original));
            wait(b)
        }, "Show", |b| b.platform.did.borrow().iter().any(|d| matches!(d, Did::Reveal(_)))),
        ("FileFailed", |b, d| {
            let p = d.path().join("no.mp3");
            std::fs::write(&p, "no").unwrap();
            b.send(Command::ConvertFiles(vec![p], Sound { voice: b.voice("Juno"), tuning: Default::default() }, Format::Wav));
            wait(b)
        }, "Try again", |b| b.state().files.len() == 1),
        ("ShortcutTaken", |b, _| {
            let s = b.state();
            let (one, two) = (s.hotkeys.bindings[0].clone(), s.hotkeys.bindings[1].clone());
            b.send(Command::Bind(vc_core::keys::Binding { chord: one.chord, ..two }))
        }, "Shortcuts", |b| b.shell.view.place == Place::Settings),
        ("RecordingFailed", |b, _| { b.sim.unplug(MIC); b.send(Command::Record(true)); b.run(0.5); b.send(Command::Record(false)); wait(b) }, "Record again", |b| b.state().recording.is_some() && b.shell.view.place == Place::Studio),
        ("CannotDo", |b, _| b.send(Command::Preview(b.voice("Juno"))), "", |_| true),
    ];
    let only = std::env::var("ONLY").ok();
    let mut bad = Vec::new();
    for (name, setup, button, fixed) in all.iter().filter(|a| only.as_ref().is_none_or(|o| a.0 == o)) {
        let dir = Scratch::new("notice");
        let mut b = Bench::with(1180.0, 760.0, 1.0, 40, ALL);
        setup(&mut b, &dir);
        b.run(1.2);
        let find = |s: &State| s.notices.iter().find(|n| format!("{:?}", n.problem).starts_with(name)).cloned();
        let Some(n) = find(&b.state()) else {
            bad.push(format!("{name}: no such notice: {:?}", b.state().notices));
            continue;
        };
        if !b.sees(&n.problem.title()) {
            bad.push(format!("{name}: {:?} is not on the screen: {:?}", n.problem.title(), b.state().notices));
            continue;
        }
        if button.is_empty() {
            continue;
        }
        if !b.sees(button) {
            bad.push(format!("{name}: no button {button:?}"));
            continue;
        }
        b.click(button);
        // One button starts a recording, which is a job that does not end by itself.
        for _ in 0..200 {
            b.run(0.01);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        if !fixed(&b) {
            bad.push(format!("{name}: {button:?} did not help: {:?} {:?}", b.platform.did.borrow().last(), b.state().notices));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

// ---- without a mouse, without a picture -------------------------------------------------------------

/// Everything that can be pressed has a name and a role, and can be reached with the keyboard.
#[test]
fn names_for_everything_and_a_key_to_reach_it() {
    let dir = Scratch::new("names");
    let mut b = Bench::new(1180.0, 760.0, 1.0);
    b.send(Command::AddTake(noises::talk(dir.path(), "Talk", 140.0, 0.8, 1)));
    noises::write(dir.path(), 3).into_iter().for_each(|f| b.send(Command::AddPad(f)));
    b.send(Command::Blend { parts: vec![(b.voice("Juno"), 1.0), (b.voice("Odile"), 1.0)], name: "Mix".into() });
    live(&mut b);
    wait(&mut b);
    let t = b.state().takes[0].id.clone();
    b.send(Command::Revoice(t, Sound { voice: b.voice("Juno"), tuning: Default::default() }));
    wait(&mut b);

    let mut bad: Vec<String> = Vec::new();
    let mut look = |b: &mut Bench, page: &str| {
        // Once around with Tab.
        b.h.ui.set_focus(None);
        let mut reached = HashSet::new();
        let mut first = None;
        for _ in 0..400 {
            b.h.event(Event::Key(KeyPress::named(NamedKey::Tab)));
            b.frame();
            let now = b.h.ui.focused();
            if now.is_none() || now == first {
                break;
            }
            first = first.or(now);
            reached.insert(now.unwrap().0);
        }
        b.run(0.6);
        for (id, n) in &b.h.ui.access_tree("").nodes {
            let does = n.supports_action(accesskit::Action::Click) || n.supports_action(accesskit::Action::Focus);
            let name = n.label().unwrap_or_default();
            if does && name.trim().is_empty() {
                bad.push(format!("{page}: a {:?} without a name", n.role()));
            }
            // The arrows go through a list, a group only keeps clicks away from what is below, and the form has a
            // button with words beside it.
            let other = matches!(n.role(), accesskit::Role::ListBoxOption | accesskit::Role::RadioButton | accesskit::Role::Group | accesskit::Role::Image | accesskit::Role::ScrollBar | accesskit::Role::Dialog | accesskit::Role::Alert);
            if n.supports_action(accesskit::Action::Click) && !other && !reached.contains(&id.0) {
                bad.push(format!("{page}: Tab does not reach {:?} {name:?}", n.role()));
            }
        }
        // Whatever takes a click is in the tree.
        let k = b.h.ui.scale as f64;
        let known: Vec<_> = b.h.ui.access_tree("").nodes.iter().filter_map(|n| n.1.bounds()).collect();
        // Behind a sheet nothing can be pressed.
        for (r, s, _) in b.h.ui.hit_rects().filter(|_| !b.h.ui.covered()) {
            // One that is cut off by the edge of a list keeps its sides.
            let near = |a: f64, b: f32| (a - b as f64 * k).abs() < 1.5;
            let same = |a: &accesskit::Rect| near(a.x0, r.x) && (near(a.y0, r.y) || near(a.y1, r.bottom()));
            if s.has(vc_ui::ui::Sense::CLICK) && r.w > 1.0 && r.h > 24.0 && r.w < 260.0 && !known.iter().any(same) {
                bad.push(format!("{page}: nothing says what is at {r:?}"));
            }
        }
    };
    for p in Place::ALL {
        b.shell.view.go(p);
        b.run(1.2);
        look(&mut b, p.name());
    }
    b.shell.view.go(Place::Voices);
    b.shell.view.sound.open = true;
    b.run(1.2);
    look(&mut b, "Sound");
    b.shell.view.sound.open = false;
    for d in [Dialog::Keys, Dialog::Guide, Dialog::Install, Dialog::Restart, Dialog::Read] {
        b.shell.view.dialogs.open(d);
        b.run(0.8);
        look(&mut b, &format!("{d:?}"));
        b.shell.view.dialogs.close();
        b.run(0.8);
    }
    for light in ["Microphone", "Voice", "Output"] {
        b.click(light);
        b.run(0.8);
        look(&mut b, &format!("light {light}"));
        b.key(NamedKey::Escape);
        b.run(0.8);
    }
    b.shell.view.go(Place::Mine);
    b.run(1.0);
    for name in ["Blend voices", "Copy a voice"] {
        b.click(name);
        b.run(1.2);
        assert_ne!(b.shell.view.mine.room(), Room::Shelf);
        look(&mut b, name);
        b.key(NamedKey::Escape);
        b.run(1.0);
    }
    bad.sort();
    bad.dedup();
    // These have a key instead, which the list of keys tells: F, I and P for a voice, Space or Enter for a take.
    let letters = ["\"Favourite ", "\"About ", "\"Listen to ", "\"Play Talk"];
    bad.retain(|x| !letters.iter().any(|l| x.contains(l)));
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

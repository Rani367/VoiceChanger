//! The first start, as somebody who has never seen the app would go through it.

use vc_core::{Command, Fact, InstallStep, Permission, Problem, state::{MicSetup, Side}, testing::speech};
use vc_ui::input::{Event, KeyPress, NamedKey};
use voice_changer::{
    platform::{Event as News, Pick, Step as Install, fake::Did},
    screens::{Place, welcome::Step},
    testing::{Bench, Plugged, ShowStudio},
};

const ALL: Plugged = Plugged { mic: true, virtual_mic: true, phones: true };
const BARE: Plugged = Plugged { virtual_mic: false, ..ALL };

fn first(plugged: Plugged) -> Bench {
    Bench::first(1180.0, 760.0, 1.0, ShowStudio::new(40), plugged)
}
fn step(b: &Bench) -> Step {
    b.shell.view.welcome.step()
}
/// Reads the line and waits until every voice can be heard.
fn read(b: &mut Bench) {
    b.click("Read a line");
    b.run(0.6);
    b.say(speech(140.0, 6.0, 0.4, 1));
    b.until("the voices come apart", |s| s.takes.first().is_some_and(|t| t.versions.len() == 6));
    b.finish_jobs();
    b.run(0.4);
}
fn pick(b: &mut Bench) {
    read(b);
    b.key(NamedKey::Enter);
    b.run(1.2);
}
fn key(b: &mut Bench, k: NamedKey, down: bool) {
    let k = KeyPress::named(k);
    b.h.event(if down { Event::Key(k) } else { Event::KeyUp(k) });
    b.run(0.1);
}

#[test]
fn from_launch_to_another_voice_in_a_minute() {
    let mut b = first(ALL);
    let start = b.h.ui.time;
    assert!(b.sees("Hear yourself as someone else"));
    assert!(!b.sees("Voices") && !b.sees("Start"), "nothing else is there yet");
    assert_eq!(b.platform.did.borrow().iter().filter(|d| **d == Did::AskMicrophone).count(), 0, "nobody asks for the microphone at the start");
    b.rest(5.0);

    b.click("Read a line");
    b.run(0.5);
    assert_eq!(step(&b), Step::Read);
    assert_eq!(b.platform.did.borrow().iter().filter(|d| **d == Did::AskMicrophone).count(), 1);
    let line = b.state().reading.clone().expect("it listens").line;
    assert!(b.sees(&line) && b.sees("Start when you like. It stops by itself."));
    b.say(speech(140.0, 6.0, 0.4, 1));
    b.run(3.0);
    assert!(b.sees("Listening."));
    b.until("it stopped by itself and a voice speaks", |s| s.player.playing);
    let heard = b.h.ui.time - start;
    assert!(heard < 45.0, "another voice is heard after {heard:.0} s");
    assert_eq!(step(&b), Step::Six);

    // One after the other they speak, without a click, and then it is quiet.
    let mut said = Vec::new();
    while b.h.ui.time - start < 120.0 {
        b.frame();
        let s = b.state();
        if let (true, Side::Version(i)) = (s.player.playing, s.player.side)
            && said.last() != Some(&i)
        {
            said.push(i)
        }
        if said.len() == 6 && !s.player.playing {
            break;
        }
    }
    let mut all = said.clone();
    all.sort();
    assert_eq!((said[0], all), (0, vec![0, 1, 2, 3, 4, 5]), "{said:?}: the closest first, everybody once");
    b.rest(6.0);

    // Deep on the left, high on the right.
    let six = b.shell.view.welcome.six();
    let s = b.state();
    let hz: Vec<f32> = six.iter().map(|v| s.library.voices.iter().find(|x| x.info.id == *v).unwrap().info.pitch.median).collect();
    assert!(hz.is_sorted(), "{hz:?}");
    let right = six[5].clone();
    let info = s.library.voices.iter().find(|x| x.info.id == right).unwrap().info.clone();
    b.click(&format!("{}, {}", info.name, info.tagline));
    b.until("plays", |s| s.player.playing);
    b.run(1.0);
    assert_eq!(b.shell.view.welcome.current(), Some(&right));
    let from = b.h.rect(&format!("{}, {}", info.name, info.tagline)).center();
    b.click(&format!("Use {}", info.name));
    b.until("chosen", |s| s.sound.is_some());
    b.frame();
    // The picked form is the one that now flies to the stage.
    let forms = b.shell.view.stage.forms();
    assert_eq!((forms.len(), forms[0].0.clone()), (1, Some(right.clone())));
    assert!((forms[0].1 - from).length() < 60.0, "it leaves from where it was: {forms:?} {from:?}");
    b.run(1.5);
    assert!(b.sees(&format!("{} it is", info.name)));
    assert!(!b.state().player.playing);

    b.say(speech(150.0, 60.0, 0.4, 3));
    b.click("Go live");
    b.until("live", |s| s.live.on && s.live.silent.is_none());
    b.run(1.0);
    assert_eq!(step(&b), Step::Guide);
    assert!(b.state().first_run);
    b.click("OBS");
    b.run(0.2);
    assert!(b.sees("Do this later"));
    b.send(Command::Tell(Fact::Heard(false)));
    b.run(0.3);
    assert!(b.sees("No app is listening yet. This turns green as soon as one does."));
    b.send(Command::Tell(Fact::Heard(true)));
    b.platform.out.event(News::Listeners(vec!["Discord".into()]));
    b.run(0.8);
    assert!(b.sees("Discord can hear you."));
    b.click("Done");
    b.run(1.5);
    let s = b.state();
    assert!(!s.first_run && s.live.on, "the voice goes on");
    assert!(b.sees("Voices") && b.sees("Search voices"), "the app is there");
    assert_eq!(s.sound.as_ref().unwrap().voice, right);
}

/// With the voices of the app itself: the first ones are the best ones, called by their kind, and they are there again afterwards.
#[test]
fn the_first_voices_are_the_best_ones() {
    let mut b = Bench::first(1180.0, 760.0, 1.0, ShowStudio::library(), ALL);
    read(&mut b);
    let s = b.state();
    let six = b.shell.view.welcome.six();
    assert!(six.len() == s.library.best.len() && s.library.best.iter().all(|x| six.contains(&x.voice)));
    let named = |b: &Bench, start: &str| b.names().into_iter().find(|n| n.starts_with(start)).unwrap_or_else(|| panic!("no {start}: {:?}", b.names()));
    b.click(&named(&b, "Woman: "));
    b.run(1.0);
    b.click(&named(&b, "Use "));
    b.run(1.5);
    b.click("Look around first");
    b.run(1.5);
    assert_eq!(b.state().sound.as_ref().unwrap().voice, s.library.best[0].voice);
    assert!(b.sees("Best voices") && !b.sees("Search voices"));
}

#[test]
fn with_keys_alone() {
    let mut b = first(BARE);
    key(&mut b, NamedKey::Enter, true);
    key(&mut b, NamedKey::Enter, false);
    assert_eq!(step(&b), Step::Read);
    b.key(NamedKey::Escape);
    b.run(0.3);
    assert_eq!(step(&b), Step::Hello);
    assert!(b.state().reading.is_none(), "nobody listens after going back");
    b.key(NamedKey::Enter);
    b.run(0.6);
    b.say(speech(140.0, 6.0, 0.4, 1));
    b.until("the voices come apart", |s| s.takes.first().is_some_and(|t| t.versions.len() == 6));
    b.finish_jobs();
    b.until("speaks", |s| s.player.playing);
    b.run(1.2);
    let here = b.shell.view.welcome.current().cloned();
    b.key(NamedKey::ArrowRight);
    b.run(0.4);
    assert_ne!(b.shell.view.welcome.current().cloned(), here);
    let at = b.core.meters().position();
    assert!(at > 0.2, "it goes on in the middle of the sentence: {at}");

    // Space plays the original as long as it is down, from the same place.
    key(&mut b, NamedKey::Space, true);
    b.until("original", |s| s.player.side == Side::Original && s.player.playing);
    assert!(b.sees("You") && b.core.meters().position() >= at);
    assert!(!b.state().live.on, "Space does nothing else here");
    let accent = b.h.ui.theme.accent;
    b.run(1.0);
    let grey = b.h.ui.theme.accent;
    assert!((grey.r - grey.b).abs() < 0.03 && (accent.g - accent.b).abs() > (grey.g - grey.b).abs(), "the colour is gone: {grey:?}");
    key(&mut b, NamedKey::Space, false);
    b.until("back", |s| matches!(s.player.side, Side::Version(_)));

    b.key(NamedKey::Enter);
    b.run(1.5);
    assert_eq!(step(&b), Step::Yours);
    // Tab to "Go live".
    let live = b.h.rect("Go live");
    for _ in 0..6 {
        b.key(NamedKey::Tab);
        if b.h.ui.focused().is_some_and(|f| b.h.ui.rect(f) == live) {
            break;
        }
    }
    b.key(NamedKey::Enter);
    b.run(1.0);
    assert_eq!(step(&b), Step::Offer);
    b.key(NamedKey::Escape);
    b.run(1.0);
    assert_eq!(step(&b), Step::Yours);
}

#[test]
fn skipping_always_works() {
    let ways: [fn(&mut Bench); 4] = [
        |_| (),
        |b| {
            b.click("Read a line");
            b.run(1.0);
            assert!(b.state().reading.is_some());
        },
        |b| {
            read(b);
            b.until("plays", |s| s.player.playing);
        },
        |b| {
            b.platform.answer.set(Permission::Denied);
            b.send(Command::Tell(Fact::Microphone(Permission::Denied)));
            b.click("Read a line");
            b.run(1.0);
        },
    ];
    for before in ways {
        let mut b = first(ALL);
        before(&mut b);
        b.click("Skip");
        b.run(1.5);
        let s = b.state();
        assert!(!s.first_run && s.reading.is_none() && !s.player.playing);
        assert!(b.sees("Search voices") && !b.sees("Skip"));
        b.rest(6.0);
    }
    // And after a voice was picked.
    let mut b = first(BARE);
    pick(&mut b);
    b.click("Look around first");
    b.run(1.5);
    assert!(!b.state().first_run && !b.state().live.on);
    let mut b = first(BARE);
    pick(&mut b);
    b.click("Go live");
    b.run(1.0);
    b.click("Later");
    b.run(1.5);
    assert!(!b.state().first_run && !b.state().live.on, "nothing listens behind the user's back");
    assert!(b.sees("Search voices"));
}

#[test]
fn the_microphone_question() {
    let mut b = first(ALL);
    b.platform.answer.set(Permission::NotAsked);
    b.send(Command::Tell(Fact::Microphone(Permission::NotAsked)));
    b.click("Read a line");
    b.run(1.0);
    assert!(b.sees("Ask again"), "{:?}", b.names());
    // The user says no.
    b.platform.answer.set(Permission::Denied);
    b.click("Ask again");
    b.run(1.0);
    assert!(b.state().notices.iter().any(|n| n.problem == Problem::MicDenied));
    assert!(b.sees("The microphone is blocked"));
    b.click("Open settings");
    assert!(b.platform.did.borrow().iter().any(|d| matches!(d, Did::Open(_))));
    // Changed there: it goes on by itself, with the same line.
    b.send(Command::Tell(Fact::Microphone(Permission::Granted)));
    b.run(1.0);
    assert!(b.sees("Start when you like. It stops by itself."));
    b.say(speech(140.0, 6.0, 0.4, 1));
    b.until("read", |s| !s.takes.is_empty());
}

#[test]
fn coaching_and_trying_again() {
    // A good line, but too quiet, too loud, or with a fan beside the microphone.
    let mut rng = vc_audio::sim::Rng::new(1);
    let mut said = |gain: f32, noise: f32| -> Vec<f32> {
        speech(150.0, 6.0, 0.3, 2).into_iter().chain(vec![0.0; 48_000 * 4]).map(|x| (x * gain + noise * rng.gauss() as f32).clamp(-1.0, 1.0)).collect()
    };
    for (x, during, after) in [
        (said(0.03, 0.0), "A little louder, or come closer.", "The recording is quiet. Read it again a little louder for a better result."),
        (said(8.0, 0.0), "A little quieter, or move back.", "The recording was too loud for the microphone. Read it again a little quieter."),
        (said(1.0, 0.03), "", "There was noise around you. In a quieter place the voices sound better."),
    ] {
        let mut b = first(ALL);
        b.click("Read a line");
        b.run(0.6);
        b.say(x);
        let mut seen = during.is_empty();
        while b.state().takes.is_empty() {
            b.frame();
            seen |= b.sees(during);
        }
        assert!(seen, "{during}");
        b.run(1.5);
        assert!(b.sees(after), "{after}");
    }

    let mut b = first(ALL);
    b.click("Read a line");
    b.until("gives up", |s| s.reading.is_none() && !s.notices.is_empty());
    b.run(1.0);
    assert!(b.sees("We did not hear you"));
    b.click("Try again");
    b.run(1.0);
    assert!(b.state().reading.is_some() && !b.sees("We did not hear you"));
    b.say(speech(140.0, 6.0, 0.4, 1));
    b.until("the voices come apart", |s| s.takes.first().is_some_and(|t| t.versions.len() == 6));
    b.finish_jobs();
    b.run(1.0);
    assert_eq!(step(&b), Step::Six);
    b.click("Read again");
    b.run(0.5);
    assert_eq!(step(&b), Step::Read);
    assert!(b.state().reading.is_some());
}

#[test]
fn adding_the_microphone() {
    let mut b = first(BARE);
    pick(&mut b);
    b.click("Go live");
    b.run(1.0);
    assert!(b.sees("Use your voice in other apps"));
    *b.platform.install.borrow_mut() = InstallStep::Cancelled;
    b.click("Add microphone");
    b.run(0.5);
    assert!(b.sees("Nothing was changed."));
    *b.platform.install.borrow_mut() = InstallStep::Failed("The password was not right.".into());
    b.click("Add microphone");
    b.run(0.5);
    assert!(b.sees("The password was not right.") && b.sees("Try again"));
    b.send(Command::Tell(Fact::Install(InstallStep::Started)));
    b.platform.out.event(News::Step(Install::YourTurn));
    b.run(0.5);
    assert_eq!(b.state().setup, MicSetup::Installing);
    assert!(b.sees(Install::YourTurn.line()));
    // It is there: the next step comes by itself, and the voice is on.
    b.sim.plug({
        let mut d = vc_audio::sim::SimDevice::new(vc_audio::VIRTUAL_SINK_UID, vc_audio::Direction::Output, 48_000.0);
        d.info.hidden = true;
        d
    });
    b.send(Command::Tell(Fact::Install(InstallStep::Finished)));
    b.until("ready", |s| matches!(s.setup, MicSetup::Ready { .. }));
    b.run(1.0);
    assert_eq!(step(&b), Step::Guide);
    assert!(b.state().live.on);
}

#[test]
fn converting_a_file_first() {
    let mut b = first(BARE);
    pick(&mut b);
    b.click("Convert a file");
    b.run(1.2);
    assert!(b.platform.did.borrow().contains(&Did::Pick(Pick::Recordings)));
    assert_eq!(b.shell.view.place, Place::Studio);
    assert!(!b.state().first_run);
}

/// Somebody who asked the system for less motion gets the same way through, without the flights.
#[test]
fn with_less_motion() {
    let mut b = first(ALL);
    b.h.ui.reduced_motion = true;
    read(&mut b);
    b.until("speaks", |s| s.player.playing);
    b.key(NamedKey::Enter);
    b.run(1.0);
    assert_eq!(step(&b), Step::Yours);
    b.click("Look around first");
    b.run(1.0);
    assert!(b.sees("Search voices"));
    b.rest(4.0);
}

/// A copy of the app without its models, or with damaged ones. It opens, says what is wrong in words that people
/// understand, nobody gets stuck, and nobody hears anything.
#[test]
fn without_the_voice_models() {
    use vc_voice::VoiceError;
    let why = "/Applications/Voice Changer.app/Contents/Resources/models/rvc/content.onnx is damaged: its checksum is 528a8f00aa";
    let mut b = Bench::first(1180.0, 760.0, 1.0, ShowStudio::broken(VoiceError::Model(why.into())), ALL);
    let plain = |b: &Bench, when: &str| {
        for text in b.names() {
            assert!(!text.contains("onnx") && !text.contains("checksum") && !text.contains("model problem"), "{when}: {text}");
        }
    };
    read(&mut b);
    b.run(1.0);
    plain(&b, "six voices");
    assert!(b.names().iter().any(|t| t.contains("Install the app again")), "nobody says what to do: {:?}", b.names());
    if let Ok(to) = std::env::var("SHOTS") {
        b.shot(format!("{to}/no-models-six.png"));
    }
    b.click("Skip");
    b.run(1.5);
    let any = b.state().library.voices[3].info.id.clone();
    b.send(Command::Choose(any));
    b.send(Command::Power(true));
    b.run(1.5);
    plain(&b, "live");
    if let Ok(to) = std::env::var("SHOTS") {
        b.shot(format!("{to}/no-models-live.png"));
    }
    assert!(b.state().live.silent.is_some());
    assert!(b.sees("A voice model is damaged") && b.sees("Install again"), "{:?}", b.names());
    b.send(Command::PreviewAs(b.state().library.voices[4].info.id.clone(), vc_core::state::Way::Natural));
    b.run(1.0);
    b.finish_jobs();
    b.run(0.5);
    plain(&b, "a preview");
}

/// No microphone at all: the first step says so, goes on by itself when one is plugged in, and the way out works.
#[test]
fn without_a_microphone() {
    let mut b = first(Plugged { mic: false, ..ALL });
    b.click("Read a line");
    b.run(2.0);
    assert!(b.sees("No microphone found"), "{:?}", b.names());
    if let Ok(to) = std::env::var("SHOTS") {
        b.shot(format!("{to}/no-microphone.png"));
    }
    b.sim.plug(vc_audio::sim::SimDevice::new(voice_changer::testing::MIC, vc_audio::Direction::Input, 48_000.0));
    b.run(1.5);
    assert!(!b.sees("No microphone found"));
    b.say(speech(140.0, 6.0, 0.4, 1));
    b.until("the voices come apart", |s| s.takes.first().is_some_and(|t| t.versions.len() == 6));

    let mut b = first(Plugged { mic: false, ..ALL });
    b.click("Read a line");
    b.run(1.0);
    b.click("Skip");
    b.run(1.5);
    assert!(!b.state().first_run && b.state().reading.is_none());
}

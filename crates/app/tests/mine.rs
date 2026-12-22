//! "My voices" as somebody would use it: blending with the hands, with keys alone, and copying a voice.

use vc_core::{Command, library::is_draft, state::{CloneStage, ReadFor, Whose}, testing::speech};
use vc_ui::{
    geom::{Vec2, vec2},
    input::{Button, Event, NamedKey},
};
use vc_voice::Kind;
use voice_changer::{
    platform::{Pick, fake::Did},
    screens::{Place, mine::Room},
    testing::Bench,
};

fn mine() -> Bench {
    let mut b = Bench::new(1180.0, 760.0, 1.0);
    b.send(Command::Choose(b.voice("Saoirse")));
    b.click("My voices");
    b.run(1.0);
    b
}
fn table() -> Bench {
    let mut b = mine();
    b.click("Blend voices");
    b.run(1.0);
    assert_eq!(b.shell.view.mine.room(), Room::Blend);
    b
}
fn read(b: &mut Bench) {
    b.send(Command::ReadLine);
    b.run(0.4);
    b.say(speech(140.0, 6.0, 0.3, 1));
    b.until("read and converted", |s| s.reading.is_none() && s.takes.first().is_some_and(|t| t.versions.len() == 6));
    b.finish_jobs();
}
fn share(b: &Bench, name: &str) -> f32 {
    let v = b.voice(name);
    b.shell.view.mine.blend.mixture().iter().find(|m| m.0 == v).map_or(0.0, |m| m.1)
}
/// Moves as a hand does, with the button down.
fn drag(b: &mut Bench, from: Vec2, to: Vec2) {
    b.press_at(from);
    for i in 1..=12 {
        let p = from + (to - from) * (i as f32 / 12.0);
        b.h.move_to(p.x, p.y);
        b.frame();
    }
}
fn made(b: &Bench) -> usize {
    b.state().library.voices.iter().filter(|v| matches!(v.info.kind, Kind::Blended | Kind::Cloned)).count()
}

#[test]
fn blending_with_the_hands() {
    let mut b = table();
    assert!(b.sees("Drag a voice here, or click one in the list."));
    b.rest(5.0);
    // One is clicked, the other is dragged out of the list.
    b.click("Osgood");
    b.run(0.8);
    assert!(b.sees("Now add a second one."));
    let middle = b.shell.view.mine.blend.forms().next().unwrap().center();
    let row = b.h.rect("Marlow").center();
    drag(&mut b, row, middle + vec2(150.0, 90.0));
    b.run(0.3);
    let at = b.h.rect("Marlow on the table").center();
    assert!((at - middle - vec2(150.0, 90.0)).length() < 6.0, "it is under the hand: {at:?}");
    b.release();
    b.run(0.6);
    assert!((share(&b, "Osgood") + share(&b, "Marlow") - 1.0).abs() < 1e-4);

    // In for more, out for less. The other one moves aside instead of lying below it.
    let before = share(&b, "Marlow");
    let from = b.h.rect("Marlow on the table").center();
    drag(&mut b, from, middle + vec2(40.0, 20.0));
    b.release();
    b.run(0.6);
    let more = share(&b, "Marlow");
    assert!(more > before + 0.15, "{before} {more}");
    let (o, m) = (b.h.rect("Osgood on the table"), b.h.rect("Marlow on the table"));
    assert!((o.center() - m.center()).length() > o.w * 0.9);
    // The same form flows into the middle: the body leans and grows.
    let body = b.shell.view.mine.blend.forms().next().unwrap().radius();
    let from = m.center();
    drag(&mut b, from, middle + vec2(200.0, 60.0));
    b.release();
    b.run(0.8);
    assert!(share(&b, "Marlow") < before);
    assert!(b.shell.view.mine.blend.forms().next().unwrap().radius() < body);

    // Far out it lets go.
    let from = b.h.rect("Marlow on the table").center();
    drag(&mut b, from, middle + vec2(300.0, 160.0));
    b.run(0.1);
    assert!(b.sees("Marlow on the table") && share(&b, "Marlow") == 0.0);
    b.release();
    b.run(1.0);
    assert!(!b.sees("Marlow on the table"));

    for v in ["Marlow", "Ruben", "Dov"] {
        b.click(v);
        b.run(0.3);
    }
    let four = b.shell.view.mine.blend.mixture();
    assert_eq!(four.len(), 4);
    b.click("Lazlo");
    b.run(0.3);
    assert!(b.sees("Four voices are the most a blend can hold"));
    assert_eq!(b.shell.view.mine.blend.mixture().len(), 4);
    b.click("Take Dov out");
    b.run(0.8);
    let parts = b.shell.view.mine.blend.mixture();
    assert_eq!(parts.len(), 3);

    // Kept: the form flies to its card, and the voice sits where its parts put it.
    let name = b.shell.view.mine.blend.name().to_string();
    assert!(!name.is_empty(), "a name is proposed");
    b.click("Keep this voice");
    b.until("made", |s| s.library.voices.len() == 41);
    b.run(2.0);
    assert_eq!(b.shell.view.mine.room(), Room::Shelf);
    let s = b.state();
    let v = s.library.voices.last().unwrap();
    assert_eq!((v.info.kind, v.info.name.as_str()), (Kind::Blended, name.as_str()));
    let hz: f32 = parts.iter().map(|(id, w)| s.library.voices.iter().find(|v| v.info.id == *id).unwrap().info.pitch.median.log2() * w).sum();
    assert!((v.info.pitch.median / hz.exp2() - 1.0).abs() < 0.01);
    assert_eq!(s.sound.as_ref().unwrap().voice, b.voice("Saoirse"), "keeping is not choosing");
    b.rest(8.0);
    b.click(&format!("{name}, Your blend"));
    b.run(0.3);
    assert_eq!(b.state().sound.as_ref().unwrap().voice, v.info.id);
}

#[test]
fn blending_with_keys_alone() {
    let mut b = mine();
    let tab_to = |b: &mut Bench, label: &str| {
        for _ in 0..40 {
            b.key(NamedKey::Tab);
            let at = b.h.ui.focused().map(|f| b.h.ui.rect(f));
            if at.is_some() && b.h.ui.rects(label).into_iter().any(|r| at == Some(r)) {
                return;
            }
        }
        panic!("Tab never reaches {label}: {:?}", b.names())
    };
    tab_to(&mut b, "Blend voices");
    b.key(NamedKey::Enter);
    b.run(1.0);
    tab_to(&mut b, "Osgood");
    b.key(NamedKey::Enter);
    b.key(NamedKey::ArrowDown);
    b.key(NamedKey::ArrowDown);
    b.key(NamedKey::Enter);
    b.run(0.8);
    assert!((share(&b, "Osgood") - 0.5).abs() < 0.01 && (share(&b, "Thane") - 0.5).abs() < 0.01);
    tab_to(&mut b, "How much of Thane");
    for _ in 0..6 {
        b.key(NamedKey::ArrowRight);
    }
    b.run(0.3);
    let more = share(&b, "Thane");
    assert!(more > 0.55, "{more}");
    tab_to(&mut b, "Keep this voice");
    b.key(NamedKey::Enter);
    b.until("made", |s| s.library.voices.len() == 41);
    b.run(1.5);
    // Into its page with a letter, a new name, and Enter.
    b.h.ui.set_focus(None);
    b.text("i");
    b.run(0.6);
    assert!(b.sees("A blend you made"));
    tab_to(&mut b, "Name of this voice");
    b.key(NamedKey::End);
    for _ in 0..30 {
        b.key(NamedKey::Backspace);
    }
    b.text("Night train");
    tab_to(&mut b, "Save name");
    b.key(NamedKey::Enter);
    b.run(0.8);
    assert_eq!(b.state().library.voices.last().unwrap().info.name, "Night train");
    assert!(!b.sees("A blend you made"));
    // Back out of a room with Escape.
    b.click("Copy a voice");
    b.run(0.8);
    b.key(NamedKey::Escape);
    b.run(0.8);
    assert_eq!(b.shell.view.mine.room(), Room::Shelf);
}

#[test]
fn hearing_the_blend_change() {
    let mut b = table();
    b.click("Osgood");
    b.run(0.2);
    b.click("Marlow");
    b.run(0.6);
    // Without a sentence of one's own there is nothing to hear yet.
    b.click("Listen");
    b.run(0.6);
    assert!(b.sees("Hear yourself in every voice"));
    b.click("Not now");
    b.run(0.6);
    read(&mut b);
    b.click("Listen");
    b.until("heard", |s| s.player.playing);
    b.run(0.3);
    let draft = |b: &Bench| b.state().takes[0].versions.iter().filter(|v| is_draft(&v.sound.voice)).count();
    assert_eq!(draft(&b), 1);
    assert!(b.state().player.looping, "it goes round");
    let level = b.shell.view.mine.blend.forms().next().unwrap().level();
    b.run(0.4);
    assert!(level > 0.0 || b.shell.view.mine.blend.forms().next().unwrap().level() > 0.0, "the form speaks");
    // While a hand holds a voice nothing is converted; afterwards the new mixture is.
    let from = b.h.rect("Marlow on the table").center();
    let middle = b.shell.view.mine.blend.forms().next().unwrap().center();
    drag(&mut b, from, middle + (from - middle) * 0.5);
    b.run(1.0);
    assert_eq!(draft(&b), 1);
    b.release();
    b.run(1.0);
    b.finish_jobs();
    b.run(0.2);
    assert_eq!(draft(&b), 2);
    assert!(b.state().player.playing);
    // Turning to another place ends it and leaves nothing behind.
    b.click("Studio");
    b.run(0.6);
    let s = b.state();
    assert!(!s.player.playing && !s.player.looping && !b.shell.view.mine.blend.is_listening());
    assert_eq!((draft(&b), s.takes[0].versions.len()), (0, 6));
    // The table is as it was left.
    b.click("My voices");
    b.run(1.0);
    assert_eq!(b.shell.view.mine.blend.mixture().len(), 2);
}

#[test]
fn copying_a_voice() {
    let mut b = mine();
    b.click("Copy a voice");
    b.run(0.8);
    // What to expect is said before the work, and again on the page of the new voice.
    let honest = voice_changer::words::COPIES;
    assert!(b.sees(honest));
    b.click("Name of the voice");
    for _ in 0..12 {
        b.key(NamedKey::Backspace);
    }
    b.text("Attic");
    b.click("Someone here with me");
    b.click("Start with the sentence");
    b.run(0.6);
    let s = b.state();
    let c = s.cloning.clone().expect("begun");
    assert_eq!((c.name.as_str(), c.whose), ("Attic", Whose::TheirsWithConsent));
    let CloneStage::Consent { phrase } = &c.stage else { panic!("{c:?}") };
    assert!(b.sees(phrase) && b.sees("Let them read this aloud"));
    // Nobody can go on without the sentence: a mumble is not enough.
    b.say(speech(190.0, 2.0, 0.3, 1));
    b.until("refused", |s| s.reading.is_none());
    b.run(0.8);
    assert!(b.sees("That did not work") && !b.sees("Make the voice"));
    b.click("Try again");
    b.run(0.5);
    let again = b.state().cloning.clone().unwrap();
    assert_ne!(again.stage, c.stage, "the words are new");

    // The user looks at another place in the middle of it: the microphone closes.
    b.click("Voices");
    b.run(0.6);
    assert!(b.state().reading.is_none() && b.state().cloning.is_some());
    b.click("My voices");
    b.run(1.0);
    b.click("Read the sentence");
    b.run(0.5);
    b.say(speech(190.0, 9.0, 0.3, 1));
    b.until("agreed", |s| s.cloning.as_ref().is_some_and(|c| c.stage == CloneStage::Samples));
    b.run(0.8);
    assert!(b.sees("Make the voice") && b.sees("Read another line"));
    let speech_before = b.state().cloning.as_ref().unwrap().speech;

    b.click("Read another line");
    b.run(0.5);
    assert_eq!(b.state().reading.as_ref().unwrap().purpose, ReadFor::Clone);
    b.say(speech(190.0, 6.0, 0.3, 4));
    b.until("more", |s| s.cloning.as_ref().is_some_and(|c| c.speech > speech_before + 3.0));
    b.run(0.8);
    // A file that is no recording says so and changes nothing.
    let (now, bad) = (b.state().cloning.as_ref().unwrap().speech, std::env::temp_dir().join("not a recording.wav"));
    std::fs::write(&bad, b"nothing").unwrap();
    *b.platform.files.borrow_mut() = vec![bad.clone()];
    b.click("Add a recording. Drop files here or click. Only this person, without music.");
    b.run(0.3);
    b.finish_jobs();
    b.run(0.5);
    let _ = std::fs::remove_file(bad);
    assert!(b.platform.did.borrow().contains(&Did::Pick(Pick::Speech)));
    assert!(b.sees("not a recording.wav cannot be used"), "{:?}", b.names());
    assert_eq!(b.state().cloning.as_ref().unwrap().speech, now);

    // It takes a while, shows how far it is, and can be stopped without losing what was read.
    b.knobs.slow.store(true, std::sync::atomic::Ordering::Relaxed);
    b.click("Make the voice");
    b.until("begun", |s| s.cloning.as_ref().is_some_and(|c| c.made > 0.0));
    b.run(1.0);
    assert!(b.sees("Making Attic") && b.sees("Making the voice"));
    b.click("Stop");
    b.until("stopped", |s| s.cloning.as_ref().is_some_and(|c| c.stage == CloneStage::Samples));
    b.finish_jobs();
    b.run(1.0);
    assert_eq!((made(&b), b.state().cloning.as_ref().unwrap().speech), (0, now));
    b.knobs.slow.store(false, std::sync::atomic::Ordering::Relaxed);

    b.click("Make the voice");
    b.until("made", |s| s.cloning.is_none());
    b.run(3.0);
    assert!(b.sees("A copy you made") && b.sees(honest), "{:?}", b.names());
    // Both sides of it can be heard, but first there has to be a sentence.
    b.click("Hear it in a file");
    b.run(0.8);
    assert!(b.sees("Hear yourself in every voice") && !b.sees("A copy you made"));
    b.click("Not now");
    b.run(0.8);
    assert_eq!((b.shell.view.mine.room(), made(&b)), (Room::Shelf, 1));
    assert!(b.sees("Attic, Your copy"), "{:?}", b.names());
    // Where it comes from stays with it.
    b.h.ui.set_focus(None);
    b.text("i");
    b.run(0.8);
    assert!(b.sees("A copy you made") && b.sees(honest));
    let consent = b.state().library.voices.last().unwrap().info.provenance.consent.clone();
    assert!(consent.contains("I agree"));
    b.click("Delete");
    b.run(0.3);
    assert!(b.sees("Delete Attic? It cannot be brought back."), "{:?}", b.names());
    b.click("Keep it");
    b.run(0.3);
    assert_eq!(made(&b), 1);
    b.click("Delete");
    b.run(0.3);
    b.click("Delete it");
    b.run(1.5);
    assert_eq!(made(&b), 0);
    assert!(b.sees("Voices nobody else has"));
    b.rest(8.0);
}

/// The window loses the pointer in the middle of a drag: the voice stays on the table.
#[test]
fn letting_go_by_accident() {
    let mut b = table();
    b.click("Osgood");
    b.run(0.5);
    b.click("Marlow");
    b.run(0.8);
    let from = b.h.rect("Marlow on the table").center();
    drag(&mut b, from, from + vec2(10.0, 10.0));
    b.h.event(Event::WindowFocus(false));
    b.run(0.3);
    b.h.event(Event::WindowFocus(true));
    b.h.event(Event::Up(Button::Primary));
    b.run(0.8);
    assert_eq!(b.shell.view.mine.blend.mixture().len(), 2);
    b.shell.view.go(Place::Voices);
    b.rest(8.0);
}

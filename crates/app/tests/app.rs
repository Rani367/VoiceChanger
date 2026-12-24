//! The real screens on the real core, used as a person would: with a pointer, or with keys alone.

use std::{sync::atomic::Ordering::Relaxed, time::Duration};
use vc_audio::{Backend, Direction, sim::SimDevice};
use vc_core::{
    Command, Fact, InstallStep,
    keys::HotAction,
    library::{Height, Sort, Tone},
    state::{Choice, Hear, MicSetup, Silent},
    testing::speech,
};
use vc_ui::{
    app::App,
    geom::vec2,
    input::{Event, KeyPress, Mods, NamedKey},
};
use voice_changer::{
    platform::{Event as News, fake::Did},
    screens::{Place, voices::Heard, voices::heard},
    testing::{Bench, MIC, PHONES, Plugged, ShowStudio},
    words,
};

const ALL: Plugged = Plugged { mic: true, virtual_mic: true, phones: true };

fn bench() -> Bench {
    Bench::new(1180.0, 760.0, 1.0)
}
fn choose(b: &mut Bench, name: &str) {
    b.send(Command::Choose(b.voice(name)));
    b.run(1.2);
}
fn live(name: &str) -> Bench {
    let mut b = bench();
    choose(&mut b, name);
    b.say(speech(150.0, 60.0, 0.4, 3));
    b.click("Start");
    b.until("live", |s| s.live.on && s.live.silent.is_none());
    b.run(1.0);
    b
}
fn command(c: char) -> KeyPress {
    let mac = cfg!(target_os = "macos");
    KeyPress::typed(c).with(Mods { logo: mac, ctrl: !mac, ..Default::default() })
}
/// Reads a line, so that voices can be heard before they are chosen.
fn read(b: &mut Bench) {
    b.send(Command::ReadLine);
    b.run(0.4);
    b.say(speech(140.0, 6.0, 0.3, 1));
    b.until("read and converted", |s| s.reading.is_none() && s.takes.first().is_some_and(|t| t.versions.len() == 6));
    b.finish_jobs();
    b.run(0.2);
}

#[test]
fn a_card_goes_to_the_stage_and_speaks() {
    let mut b = bench();
    assert!(b.sees("Pick a voice"));
    assert!(b.state().sound.is_none());
    b.click("Start");
    assert!(!b.state().live.on, "there is nothing to start yet");

    choose(&mut b, "Saoirse");
    assert!(b.sees("Saoirse"));
    let card = b.h.rect("Odile, Poised");
    b.click("Odile, Poised");
    b.run(0.05);
    assert_eq!(b.state().sound.as_ref().unwrap().voice, b.voice("Odile"));
    let forms = b.shell.view.stage.forms();
    let (odile, at, _) = forms.last().unwrap().clone();
    assert_eq!(odile, Some(b.voice("Odile")));
    assert!(card.contains(at) || at.x < card.x, "it leaves from its card: {at:?} {card:?}");
    assert!(forms.len() == 2 && forms[0].0 == Some(b.voice("Saoirse")), "the old form is on its way back");
    b.run(1.5);
    let forms = b.shell.view.stage.forms();
    assert_eq!(forms.len(), 1);
    let stage = b.h.rect("Voice off. Click to start").center();
    assert!((forms[0].1 - stage).length() < 1.0, "it has arrived: {forms:?}");

    b.say(speech(150.0, 60.0, 0.4, 3));
    b.click("Start");
    b.until("live", |s| s.live.on && s.live.silent.is_none());
    b.run(0.6);
    assert!(b.shell.view.stage.pose().level > 0.1, "the form moves with the voice");
    assert!(words::status(&b.state()).starts_with("Others hear Odile, with "));
    b.click("Mute");
    b.run(0.7);
    assert_eq!(b.state().live.silent, Some(Silent::Muted));
    assert!(b.sees("Muted. Others hear nothing."));
    b.click("Unmute");
    b.run(0.1);
    b.click("Stop");
    b.run(0.2);
    assert!(!b.state().live.on);
}

/// Choosing again before the last form has arrived: everything goes on from where it is.
#[test]
fn running_through_the_cards() {
    let mut b = bench();
    choose(&mut b, "Saoirse");
    for name in ["Odile, Poised", "Juno, Bold", "Greta, Firm", "Maren, Sea-worn", "Noor, Warm, sure", "Saoirse, Lilting"] {
        let before = b.shell.view.stage.forms();
        b.click(name);
        b.run(0.06);
        let after = b.shell.view.stage.forms();
        assert!(after.len() <= 4, "no crowd");
        for (v, at, _) in &before {
            if let Some((_, now, _)) = after.iter().find(|a| a.0 == *v) {
                assert!((*now - *at).length() < 260.0, "nothing jumps");
            }
        }
    }
    b.run(1.6);
    assert_eq!(b.shell.view.stage.forms().len(), 1);
    assert_eq!(b.state().sound.as_ref().unwrap().voice, b.voice("Saoirse"));
}

#[test]
fn the_keyboard_alone_is_enough() {
    let mut b = bench();
    // To the cards, along them, and one of them is picked.
    let mut seen = Vec::new();
    for _ in 0..30 {
        b.key(NamedKey::Tab);
        let at = b.h.ui.focused().map(|f| b.h.ui.rect(f)).unwrap();
        seen.push(at);
        if at.h > 120.0 {
            break;
        }
    }
    assert!(seen.last().unwrap().h > 120.0, "Tab reaches the cards: {seen:?}");
    let first = b.state().library.shown[0].clone();
    b.key(NamedKey::Enter);
    b.run(0.4);
    assert_eq!(b.state().sound.as_ref().unwrap().voice, first);
    b.key(NamedKey::ArrowRight);
    b.key(NamedKey::ArrowDown);
    b.run(0.2);
    assert_eq!(b.state().sound.as_ref().unwrap().voice, first, "the arrows only look around");
    b.key(NamedKey::Enter);
    b.run(0.2);
    let second = b.state().sound.as_ref().unwrap().voice.clone();
    assert_ne!(second, first);
    b.text("f");
    b.run(0.1);
    assert!(b.state().library.favourites.contains(&second));

    // Letters work everywhere except while typing.
    b.h.ui.set_focus(None);
    b.text("m");
    b.run(0.1);
    assert!(b.state().live.muted);
    b.text("m");
    b.text("s");
    b.run(0.6);
    assert!(b.sees("Reset"));
    b.key(NamedKey::Escape);
    b.run(0.8);
    assert!(!b.sees("Reset"));
    b.text("/");
    b.run(0.1);
    b.text("poised m");
    b.run(0.2);
    assert_eq!(b.state().library.query.text, "poised m");
    assert!(!b.state().live.muted, "m was typed, not pressed");
    b.key(NamedKey::Enter);
    b.key(NamedKey::Escape);
    b.run(0.2);
    assert_eq!(b.state().library.query.text, "", "Escape clears the search");
    b.text(" ");
    b.run(0.1);
    assert!(b.state().live.on, "Space starts");

    for (i, p) in Place::ALL.into_iter().enumerate().rev() {
        b.h.event(Event::Key(command(char::from(b'1' + i as u8))));
        b.run(0.8);
        assert_eq!(b.shell.view.place, p);
    }
    b.text("?");
    b.run(0.6);
    assert!(b.sees("Keys in this window"));
    b.key(NamedKey::Escape);
    b.run(0.8);
    assert!(!b.sees("Keys in this window"));
}

/// Nobody can miss it: words, no colour, and a white frame around everything, in every place.
#[test]
fn the_real_voice_is_unmistakable() {
    let mut b = live("Saoirse");
    let edge = |b: &mut Bench| {
        let p = b.h.capture().unwrap();
        let (w, h) = p.dimensions();
        [(w / 2, h - 3), (2, h / 2), (w - 3, h / 2), (w / 2, 3)].map(|(x, y)| *p.get_pixel(x, y).0[..3].iter().min().unwrap())
    };
    assert!(edge(&mut b).iter().all(|v| *v < 60));
    let colourful = b.h.ui.theme.accent;
    assert!((colourful.r - colourful.b).abs() > 0.2);

    b.click("Speak as me");
    b.run(1.0);
    assert!(b.state().live.as_me);
    assert!(b.sees("Your real voice") && b.sees("Others hear your real voice."));
    assert!(edge(&mut b).iter().all(|v| *v > 225), "{:?}", edge(&mut b));
    let accent = b.h.ui.theme.accent;
    assert!((accent.r - accent.b).abs() < 0.02, "the colour is gone");
    for p in Place::ALL {
        b.shell.view.go(p);
        b.run(1.0);
        assert!(edge(&mut b).iter().all(|v| *v > 225) && b.sees("Your real voice"), "{p:?}");
        assert!(b.sees("Back to the voice"));
    }
    b.click("Back to the voice");
    b.run(1.2);
    assert!(!b.state().live.as_me);
    assert!(edge(&mut b).iter().all(|v| *v < 60), "{:?}", edge(&mut b));
}

#[test]
fn holding_and_clicking() {
    let mut b = live("Saoirse");
    // Held: only as long as the button is down.
    let at = b.h.rect("Speak as me").center();
    b.press_at(at);
    b.run(0.8);
    assert!(b.state().live.as_me);
    b.release();
    b.run(0.1);
    assert!(!b.state().live.as_me);
    // The window loses the pointer while the button is down: never stay on by accident.
    b.press_at(at);
    b.run(0.6);
    assert!(b.state().live.as_me);
    b.h.event(Event::WindowFocus(false));
    b.run(0.1);
    assert!(!b.state().live.as_me);
    b.h.event(Event::WindowFocus(true));
    // The same while the window gets covered: nothing is drawn any more, and still it ends.
    b.press_at(at);
    b.run(0.6);
    assert!(b.state().live.as_me);
    b.shell.focused(false);
    b.manual.step();
    assert!(!b.state().live.as_me);
    b.h.event(Event::WindowFocus(false));
    b.h.event(Event::WindowFocus(true));
    b.run(0.2);
    assert!(!b.state().live.as_me);
    // Hidden for a while with the voice off, the window has no engine behind it. When it comes back there is one.
    let engines = |b: &Bench| b.knobs.live.load(Relaxed);
    b.send(Command::Power(false));
    b.shell.in_sight(false);
    for _ in 0..200 {
        b.manual.step();
        b.sim.sleep(Duration::from_secs(1));
    }
    b.finish_jobs();
    assert_eq!(engines(&b), 0);
    b.shell.in_sight(true);
    b.finish_jobs();
    assert_eq!(engines(&b), 1);
    b.send(Command::Power(true));
    b.until("live again", |s| s.live.silent.is_none());
    b.run(0.5);
    // The key for comparing does nothing while nobody hears anything.
    b.h.event(Event::Key(KeyPress::typed('c')));
    b.run(0.1);
    assert!(!b.state().live.comparing);
    b.h.event(Event::KeyUp(KeyPress::typed('c')));

    b.click("Hear myself");
    b.until("heard", |s| matches!(s.live.hear, Hear::On | Hear::Late));
    b.run(0.4);
    let at = b.h.rect("Hold to compare").center();
    b.press_at(at);
    b.run(0.2);
    assert!(b.state().live.comparing && !b.state().live.as_me);
    assert!(words::status(&b.state()).contains("Others still hear Saoirse"));
    b.release();
    b.run(0.1);
    assert!(!b.state().live.comparing);
    b.h.event(Event::Key(KeyPress::typed('c')));
    b.run(0.1);
    assert!(b.state().live.comparing);
    b.h.event(Event::KeyUp(KeyPress::typed('c')));
    b.run(0.1);
    assert!(!b.state().live.comparing);
}

#[test]
fn searching_filtering_and_ordering() {
    let mut b = bench();
    choose(&mut b, "Saoirse");
    b.click("High");
    b.click("Tone");
    b.run(0.4);
    b.click("Breathy");
    b.run(0.3);
    let q = b.state().library.query.clone();
    assert_eq!((q.height, q.tone), (Some(Height::High), Some(Tone::Breathy)));
    assert!(b.sees("Ione, Airy") && !b.sees("Bram, Gravel, patient"));
    b.click("Order");
    b.run(0.4);
    b.click("Name");
    b.run(0.3);
    assert_eq!(b.state().library.query.sort, Sort::Name);
    b.click("Clear");
    b.run(0.3);
    let q = b.state().library.query.clone();
    assert_eq!((q.height, q.tone, q.sort), (None, None, Sort::Name), "the order is not a filter");

    b.click("Search voices");
    b.text("nobody");
    b.run(0.6);
    b.click("Show all voices");
    b.run(0.3);
    assert_eq!(b.state().library.shown.len(), 40);

    b.click("Favourites only");
    b.run(0.4);
    assert!(b.sees("No favourites yet"));
    b.click("Show all voices");
    b.run(0.6);
    b.point("Odile, Poised");
    b.run(0.2);
    b.click("Favourite Odile");
    b.run(0.2);
    assert_eq!(b.state().sound.as_ref().unwrap().voice, b.voice("Saoirse"), "a heart is not a choice");
    b.click("Favourites only");
    b.run(0.4);
    assert_eq!(&b.state().library.shown[..], &[b.voice("Odile")]);
}

/// The voices that come with the app, in a window of this size.
fn library(w: f32, h: f32) -> Bench {
    Bench::cast(w, h, 1.0, ShowStudio::library(), ALL)
}
/// The accessible name that begins like this.
fn named(b: &Bench, start: &str) -> String {
    b.names().into_iter().find(|n| n.starts_with(start)).unwrap_or_else(|| panic!("no {start}: {:?}", b.names()))
}
fn chosen(b: &Bench) -> Option<vc_voice::VoiceId> {
    b.state().sound.as_ref().map(|s| s.voice.clone())
}

/// One click for the best voice of a kind. The whole library is one more click away, and what was chosen there is found again.
#[test]
fn the_best_voices_come_first() {
    let mut b = library(1180.0, 760.0);
    let best = b.state().library.best.clone();
    assert!(best.len() > 3 && b.sees("Best voices") && !b.sees("Search voices") && !b.sees("Yours"));
    b.click(&named(&b, "Woman: "));
    b.run(0.2);
    assert_eq!(chosen(&b).as_ref(), Some(&best[0].voice));
    b.click(&named(&b, "Man: "));
    b.run(1.0);
    assert_eq!(chosen(&b).as_ref(), Some(&best[1].voice));
    assert!(!b.sees("Yours"), "everything that was used is there already");

    b.click("All 114 voices");
    b.run(1.0);
    assert!(b.sees("Search voices") && !b.sees("All 114 voices") && b.state().library.all);
    b.click("Search voices");
    b.text("canyon");
    b.run(0.6);
    b.click(&named(&b, "Canyon, "));
    b.run(0.6);
    b.click("Best voices");
    b.run(1.0);
    assert!(b.sees("Yours") && !b.sees("Search voices") && !b.state().library.all);
    let canyon = named(&b, "Canyon, ");
    b.click(&named(&b, "Woman: "));
    b.run(0.5);
    assert!(b.sees(&canyon), "the way back to it");

    // A heart keeps it there, whatever else is used, and it is no choice.
    b.point(&canyon);
    b.run(0.2);
    b.click("Favourite Canyon");
    b.run(0.2);
    assert_eq!(chosen(&b).as_ref(), Some(&best[0].voice));
    choose(&mut b, "Banjo");
    let lies = |b: &Bench, start: &str| b.h.rect(&named(b, start));
    assert!(lies(&b, "Canyon, ").x < lies(&b, "Banjo, ").x, "the last one comes behind the favourites");

    // Everything a card can do, it can do here.
    b.point(&named(&b, "Woman: "));
    b.text("i");
    b.run(1.0);
    assert!(b.sees("Use this voice"));
    b.key(NamedKey::Escape);
    b.run(1.2);
    assert!(!b.sees("Use this voice"));
    b.h.move_to(5.0, 300.0);
    read(&mut b);
    b.point(&named(&b, "Man: "));
    let man = best[1].voice.clone();
    b.until("plays", move |s| heard(s, &man) == Some(Heard::Playing));
    let woman = lies(&b, "Woman: ").center();
    b.h.move_to(woman.x, woman.y);
    b.h.event(Event::FilesOver(vec!["talk.wav".into()]));
    b.run(0.5);
    assert!(b.sees(&format!("Drop to convert it in {}", words::name_of(&b.state(), &best[0].voice))), "{:?}", b.names());
}

/// They were measured with deep and high speakers, so nobody is warned of them.
#[test]
fn the_best_voices_are_never_too_far() {
    let mut b = library(1180.0, 760.0);
    b.send(Command::ReadLine);
    b.run(0.4);
    b.say(speech(85.0, 6.0, 0.3, 1));
    b.until("read", |s| s.own_pitch.is_some());
    b.finish_jobs();
    let far = |b: &Bench| b.state().notices.iter().any(|n| matches!(n.problem, vc_core::Problem::FarPitch { .. }));
    for x in b.state().library.best.iter() {
        b.send(Command::Choose(x.voice.clone()));
        b.run(0.2);
        assert!(!far(&b), "{}", x.label);
    }
    choose(&mut b, "Banjo");
    assert!(far(&b) && b.state().shift.unwrap().far);
    b.click("Closer voices");
    b.run(1.0);
    assert!(b.sees("Search voices"), "the whole library, the closest first");
}

#[test]
fn the_best_voices_with_keys_alone() {
    let mut b = library(1180.0, 760.0);
    let best = b.state().library.best.clone();
    let focus = |b: &Bench| b.h.ui.focused().map(|f| b.h.ui.rect(f));
    let on = |b: &Bench, start: &str| focus(b) == Some(b.h.rect(&named(b, start)));
    for _ in 0..30 {
        b.key(NamedKey::Tab);
        if on(&b, "Woman: ") {
            break;
        }
    }
    b.key(NamedKey::ArrowRight);
    b.key(NamedKey::Enter);
    b.run(0.4);
    assert_eq!(chosen(&b).as_ref(), Some(&best[1].voice));
    b.key(NamedKey::Tab);
    assert!(on(&b, "All 114 voices"), "one stop for all the cards");
    b.key(NamedKey::Enter);
    b.run(1.0);
    b.text("canyon");
    b.run(0.6);
    assert_eq!(b.state().library.query.text, "canyon", "the search has the cursor");
    b.key(NamedKey::Escape);
    let back = KeyPress::named(NamedKey::Tab).with(Mods { shift: true, ..Default::default() });
    b.h.event(Event::Key(back));
    b.frame();
    assert!(on(&b, "Best voices"));
    b.key(NamedKey::Enter);
    b.run(1.0);
    assert!(on(&b, "All 114 voices"), "back where it began");
    // The search is asked for by its key from here too.
    b.text("/");
    b.run(1.0);
    assert!(b.sees("Search voices") && b.state().library.query.text.is_empty());
}

/// All of the best ones lie in the smallest window at once, and a long shelf of one's own scrolls to its end.
#[test]
fn the_best_voices_in_a_small_window() {
    let mut b = library(820.0, 560.0);
    for v in b.state().library.best.iter().map(|x| x.label.clone()) {
        let r = b.h.rect(&named(&b, &format!("{v}: ")));
        assert!(r.w >= 120.0 && r.x > 300.0 && r.right() < 800.0 && r.bottom() < 520.0, "{v}: {r:?}");
    }
    let r = b.h.rect("All 114 voices");
    assert!(r.bottom() < 550.0, "{r:?}");
    let some: Vec<_> = b.state().library.voices.iter().map(|v| v.info.clone()).filter(|v| b.state().library.best.iter().all(|x| x.voice != v.id)).take(20).collect();
    some.iter().for_each(|v| b.send(Command::Favourite(v.id.clone(), true)));
    b.run(1.0);
    b.h.move_to(600.0, 300.0);
    for _ in 0..40 {
        b.h.event(Event::Wheel(vec2(0.0, 9.0)));
        b.frame();
    }
    b.run(1.0);
    let last = some.last().unwrap();
    let r = b.h.rect(&format!("{}, {}", last.name, last.tagline));
    assert!(r.y > 60.0 && r.bottom() < 550.0, "{r:?}");
}

#[test]
fn hearing_a_voice_before_choosing_it() {
    let mut b = bench();
    choose(&mut b, "Saoirse");
    let juno = b.voice("Juno");
    b.point("Juno, Bold");
    b.run(1.0);
    assert!(b.state().notices.is_empty(), "without a recording, resting on a card asks for nothing");
    b.h.move_to(5.0, 300.0);
    read(&mut b);
    b.point("Juno, Bold");
    b.run(0.2);
    assert_eq!(heard(&b.state(), &juno), None, "not in passing");
    b.run(0.5);
    let id = juno.clone();
    b.until("plays", move |s| heard(s, &id) == Some(Heard::Playing));
    assert_eq!(b.state().sound.as_ref().unwrap().voice, b.voice("Saoirse"));
    b.h.move_to(5.0, 300.0);
    b.until("stops", |s| !s.player.playing);

    // While others listen, only on purpose.
    b.click("Start");
    b.until("on", |s| s.live.on);
    b.run(0.6);
    b.point("Juno, Bold");
    b.run(1.2);
    assert!(!b.state().player.playing);
    // Slowly: the button must not vanish under the finger.
    let at = b.h.rect("Listen to Juno").center();
    b.press_at(at);
    b.run(0.5);
    b.release();
    b.until("plays", |s| s.player.playing);
}

#[test]
fn a_page_about_a_voice() {
    let mut b = bench();
    choose(&mut b, "Saoirse");
    b.point("Juno, Bold");
    b.run(0.2);
    let card = b.h.rect("Juno, Bold");
    b.click("About Juno");
    b.frame();
    let start = b.h.rect("Details of Juno");
    assert!((start.w - card.w).abs() < 60.0, "it grows out of its card: {start:?} {card:?}");
    b.run(1.0);
    let page = b.h.rect("Details of Juno");
    assert!(page.w > 480.0 && page.h > 560.0, "{page:?}");
    b.key(NamedKey::Escape);
    b.run(1.2);
    assert!(b.h.ui.find("Use this voice").is_none());
    b.h.move_to(5.0, 300.0);
    b.run(0.2);
    b.point("Juno, Bold");
    b.text("i");
    b.run(1.0);
    b.click("Use this voice");
    b.run(1.2);
    assert_eq!(b.state().sound.as_ref().unwrap().voice, b.voice("Juno"));
    assert!(!b.sees("Use this voice"));
}

#[test]
fn shaping_a_voice_and_going_back() {
    let mut b = bench();
    choose(&mut b, "Saoirse");
    b.click("Sound");
    b.run(0.9);
    let pitch = b.h.rect("Pitch");
    // The slider in the panel, not the filter above the cards.
    let slider = b.h.ui.rects("Pitch").into_iter().max_by(|a, b| a.x.total_cmp(&b.x)).unwrap_or(pitch);
    b.press_at(slider.center());
    for i in 1..=10 {
        b.h.move_to(slider.center().x + 6.0 * i as f32, slider.center().y);
        b.frame();
    }
    b.release();
    b.run(0.2);
    let tuned = b.state().sound.clone().unwrap().tuning;
    assert!(tuned.offset > 2.0, "{tuned:?}");
    b.click("Robot");
    b.run(0.2);
    assert_eq!(b.state().sound.as_ref().unwrap().tuning.character.as_ref().unwrap().id, "robot");

    b.click("Save as a preset");
    b.run(0.4);
    b.text("Late show");
    b.key(NamedKey::Enter);
    b.run(0.4);
    let p = b.state().presets[0].clone();
    assert_eq!((p.name.as_str(), &p.sound), ("Late show", b.state().sound.as_ref().unwrap()));

    b.click("Reset");
    b.run(0.4);
    assert_eq!(b.state().sound.as_ref().unwrap().tuning, Default::default());
    b.click("Undo reset");
    b.run(0.3);
    assert_eq!(b.state().sound.as_ref().unwrap().tuning, p.sound.tuning, "nothing is lost by trying");
    // Also with the panel closed.
    b.key(NamedKey::Escape);
    b.run(0.8);
    b.text("r");
    b.run(0.4);
    assert_eq!(b.state().sound.as_ref().unwrap().tuning, Default::default());
    b.click("Undo reset");
    b.run(0.3);
    assert_eq!(b.state().sound.as_ref().unwrap().tuning, p.sound.tuning);
    b.text("s");
    b.run(0.9);
    choose(&mut b, "Bram");
    assert_eq!(b.state().sound.as_ref().unwrap().tuning, Default::default(), "every voice has its own");
    b.click("Late show");
    b.run(0.4);
    assert_eq!(b.state().sound.as_ref().unwrap(), &p.sound);
    b.click("Reset");
    b.run(0.2);
    assert_eq!(b.state().presets.len(), 1, "a reset leaves presets alone");
}

/// Every way in which nobody hears the voice says so, and has a button.
#[test]
fn trouble_has_a_way_out() {
    // Speakers would feed back.
    let mut b = Bench::with(1180.0, 760.0, 1.0, 40, Plugged { phones: false, ..ALL });
    choose(&mut b, "Saoirse");
    b.click("Hear myself");
    b.run(0.8);
    assert!(b.sees("Plug in headphones to hear yourself"));
    b.click("These are headphones");
    b.run(0.4);
    assert!(!matches!(b.state().live.hear, Hear::Blocked(_)));

    // No virtual microphone: what it means, then the installation, step by step.
    let mut b = Bench::with(1180.0, 760.0, 1.0, 40, Plugged { virtual_mic: false, ..ALL });
    choose(&mut b, "Saoirse");
    b.click("Start");
    b.run(1.5);
    assert!(b.sees("Other apps cannot hear you yet"));
    *b.platform.install.borrow_mut() = InstallStep::Started;
    b.click("Add microphone");
    b.run(0.8);
    assert!(!b.platform.did.borrow().contains(&Did::InstallMic), "not before it was explained");
    // The one in the question, not the one below it.
    let at = b.h.ui.rects("Add microphone").into_iter().min_by(|a, b| a.y.total_cmp(&b.y)).expect("a button");
    assert_eq!(b.h.ui.rects("Add microphone").len(), 2);
    b.press_at(at.center());
    b.release();
    b.run(0.4);
    assert!(b.platform.did.borrow().contains(&Did::InstallMic));
    assert_eq!(b.state().setup, MicSetup::Installing);
    b.click("Close");
    b.run(0.8);
    b.sim.plug({
        let mut d = SimDevice::new(vc_audio::VIRTUAL_SINK_UID, Direction::Output, 48_000.0);
        d.info.hidden = true;
        d
    });
    b.platform.out.tell(Fact::Install(InstallStep::Finished));
    b.until("others hear", |s| s.live.silent.is_none());

    // The microphone goes away and comes back.
    let mut b = live("Saoirse");
    b.sim.unplug(MIC);
    b.run(1.5);
    assert!(b.sees("No microphone found") && b.state().live.silent == Some(Silent::NoMicrophone));
    b.click("Open sound settings");
    assert!(matches!(b.platform.did.borrow().last(), Some(Did::Open(_))));
    b.sim.plug(SimDevice::new(MIC, Direction::Input, 48_000.0));
    b.until("back", |s| s.live.silent.is_none());

    // Headphones disappear: the sound must not go to the speakers.
    b.click("Hear myself");
    b.until("heard", |s| matches!(s.live.hear, Hear::On | Hear::Late));
    b.sim.unplug(PHONES);
    b.run(0.8);
    assert!(b.sees("Headphones disconnected"));

    // The engine does not start. One for the usual quality was ready before anybody asked.
    let mut b = bench();
    b.knobs.fail.store(true, Relaxed);
    b.send(Command::SetQuality(Some(vc_voice::Quality::Fastest)));
    choose(&mut b, "Saoirse");
    b.click("Start");
    b.run(1.5);
    assert_eq!(b.state().live.silent, Some(Silent::Fault));
    b.knobs.fail.store(false, Relaxed);
    let name = words::trouble(&b.state()).map(|n| n.problem.fix().0).expect("a button");
    assert!(b.sees(name), "{name}");
}

#[test]
fn every_other_place_keeps_the_voice_in_reach() {
    let mut b = live("Saoirse");
    let hero = b.h.rect("Saoirse");
    b.click("Studio");
    b.run(0.06);
    let form = b.shell.view.stage.forms()[0].clone();
    assert!(form.2 > 25.0, "it travels, it does not jump");
    b.run(1.5);
    let form = b.shell.view.stage.forms()[0].clone();
    assert!(form.1.y > 680.0 && form.2 < 25.0, "in the dock: {form:?}");
    assert!(b.h.rect("Saoirse").y > hero.y);
    b.click("Mute");
    b.run(0.1);
    assert!(b.state().live.muted);
    b.click("Stop");
    b.run(0.1);
    assert!(!b.state().live.on);
    b.click("Back to the stage");
    b.run(1.0);
    assert_eq!(b.shell.view.place, Place::Voices);
}

/// Nothing moves unless somebody makes it move, and a silent microphone costs next to nothing.
#[test]
fn quiet_when_idle() {
    let mut b = bench();
    b.rest(6.0);
    choose(&mut b, "Saoirse");
    b.rest(6.0);
    for p in [Place::Studio, Place::Settings, Place::Voices] {
        b.shell.view.go(p);
        b.rest(6.0);
    }
    b.click("Sound");
    b.rest(6.0);
    b.click("Start");
    b.until("live", |s| s.live.on && s.live.silent.is_none());
    b.rest(8.0);
    let frames = (0..240).filter(|_| b.frame()).count();
    assert_eq!(frames, 0, "a silent room moves nothing");
    let next = b.h.last.unwrap().at.expect("it goes on listening");
    assert!((next - b.h.time - 1.0 / 15.0).abs() < 0.02);
    b.say(speech(150.0, 3.0, 0.4, 3));
    b.run(0.4);
    assert!(b.h.last.unwrap().frame, "until somebody speaks");
    // Reduced motion: nothing travels.
    b.platform.out.event(News::Look(voice_changer::platform::Look { reduced_motion: true, accent: None }));
    b.frame();
    b.click("Odile, Poised");
    b.run(0.05);
    assert_eq!(b.shell.view.stage.forms().len(), 1);
}

#[test]
fn two_hundred_voices() {
    let mut b = Bench::with(1180.0, 760.0, 1.0, 200, ALL);
    choose(&mut b, "Saoirse");
    assert_eq!(b.state().library.shown.len(), 200);
    b.h.move_to(800.0, 400.0);
    let mut worst = 0;
    for _ in 0..240 {
        b.h.event(Event::Wheel(vec2(0.0, 0.8)));
        b.frame();
        worst = worst.max(b.h.scene.stats().0);
    }
    b.run(1.0);
    assert!(worst < 1200, "only what can be seen is described: {worst} shapes");
    assert!(b.shell.portraits() <= 170, "{} portraits are kept", b.shell.portraits());
    // The scroll bar reaches the end.
    let r = b.h.rect("Scroll through the voices");
    b.press_at(vec2(r.center().x, r.bottom() - 2.0));
    b.release();
    b.run(1.0);
    let last = b.state().library.shown.last().unwrap().clone();
    let name = b.state().library.voices.iter().find(|v| v.info.id == last).unwrap().info.clone();
    assert!(b.sees(&format!("{}, {}", name.name, name.tagline)));
}

#[test]
fn the_system_is_kept_up_to_date() {
    let mut b = live("Saoirse");
    assert!(b.platform.did.borrow().contains(&Did::Live(true)));
    assert_eq!(b.platform.tray.borrow().headline, words::status(&b.state()));
    // A shortcut changes something while the window is hidden and nothing is drawn.
    b.send(Command::EnableHotkeys(true));
    b.send(Command::Hotkey { action: HotAction::Mute, pressed: true });
    b.manual.step();
    b.shell.woken();
    assert!(b.platform.tray.borrow().muted);
    b.platform.out.event(News::Open(vec!["song.wav".into()]));
    b.run(0.2);
    assert_eq!(b.shell.view.place, Place::Studio);
    b.platform.out.event(News::Failed("The page could not be opened.".into()));
    b.run(0.4);
    assert!(b.sees("The page could not be opened."));
}

/// The microphone, the voice and the output say what is wrong and offer the choice that belongs to it.
#[test]
fn three_lights() {
    let mut b = bench();
    b.sim.plug(SimDevice::new("Desk microphone", Direction::Input, 48_000.0));
    choose(&mut b, "Saoirse");
    b.click("Microphone");
    b.run(0.5);
    b.click("Desk microphone");
    b.run(0.2);
    assert_eq!(b.state().devices.microphone, Choice::Device { uid: "Desk microphone".into(), name: "Desk microphone".into() });
    b.key(NamedKey::Escape);
    b.run(0.6);
    assert!(!b.sees("Desk microphone"));
    b.click("Output");
    b.run(0.5);
    b.click("Use it in my apps");
    b.run(0.8);
    assert!(b.sees("Pick it in your app"));
}

/// Loading a second voice while the first one speaks, with an engine that cannot change its voice.
#[test]
fn others_hear_the_old_voice_until_the_new_one_is_ready() {
    let mut b = live("Saoirse");
    b.knobs.rigid.store(true, Relaxed);
    b.knobs.hold(true);
    b.send(Command::SetQuality(Some(vc_voice::Quality::Best)));
    b.click("Juno, Bold");
    b.run(0.6);
    assert_eq!(words::status(&b.state()), "Juno is getting ready. Others still hear Saoirse.");
    assert!(b.sees("Getting ready"), "the card shows it");
    b.knobs.hold(false);
    b.until("there", |s| s.live.voice.as_ref().is_some_and(|v| &*v.0 == "juno"));
    b.run(0.2);
    assert!(words::status(&b.state()).starts_with("Others hear Juno"));
}

/// Before the core has said anything there are places for the cards, and nothing pretends to work.
#[test]
fn the_first_moment() {
    let b = &mut bench();
    let dir = vc_core::store::Scratch::new("first");
    let (core, mut manual) = vc_core::Core::manual(vc_core::Config {
        backend: std::sync::Arc::new(b.sim.clone()),
        studio: std::sync::Arc::new(ShowStudio::library()),
        clock: std::sync::Arc::new(std::time::SystemTime::now),
        data: dir.path().to_path_buf(),
        wake: std::sync::Arc::new(|| ()),
    });
    let shaders = vc_ui::voice::VoiceArt::new(&mut b.h.gfx.gpu);
    let core = std::sync::Arc::new(core);
    let mut shell = voice_changer::shell::Shell::new(core.clone(), shaders, b.platform.clone());
    b.h.run(&mut shell, 1.0);
    assert!(b.h.ui.find("Loading voices").is_some());
    if let Ok(path) = std::env::var("FIRST_MOMENT") {
        b.h.capture().unwrap().save(path).unwrap();
    }
    // The welcome has tests of its own.
    core.send(Command::FinishFirstRun);
    manual.step();
    b.h.run(&mut shell, 1.0);
    assert!(b.h.ui.find("Loading voices").is_none() && b.h.ui.find("Pick a voice").is_some());
    assert!(b.h.ui.names().iter().filter(|n| n.contains(", ")).count() > 5, "the cards are there");
}

/// The shortest way to a converted file: drop it on the voice.
#[test]
fn files_dropped_on_a_voice_are_converted_in_it() {
    let dir = vc_core::store::Scratch::new("drop");
    let files: Vec<_> = (0..2).map(|i| voice_changer::testing::noises::talk(dir.path(), ["One", "Two"][i], 130.0, 0.6, i as u64)).collect();
    let over = |b: &mut Bench, at: vc_ui::geom::Vec2, files: &[std::path::PathBuf]| {
        b.h.move_to(at.x, at.y);
        b.h.event(Event::FilesOver(files.to_vec()));
        b.run(0.5);
    };
    let mut b = bench();
    // Nothing is picked yet: only a card can take it.
    over(&mut b, vec2(200.0, 300.0), &files[..1]);
    assert!(b.sees("Drop it on a voice"));
    b.h.event(Event::FilesGone);
    b.run(0.8);
    choose(&mut b, "Saoirse");
    over(&mut b, vec2(200.0, 300.0), &files);
    assert!(b.sees("Drop to convert 2 files in Saoirse"), "{:?}", b.names());
    let juno = b.h.rect("Juno, Bold").center();
    b.h.move_to(juno.x, juno.y);
    b.run(0.3);
    assert!(b.sees("Drop to convert 2 files in Juno"));
    files.iter().for_each(|f| _ = b.h.event(Event::FileDrop(f.clone())));
    b.run(0.3);
    let s = b.state();
    assert_eq!(s.files.len(), 2);
    assert!(s.files.iter().all(|f| f.sound.voice == b.voice("Juno")));
    assert_eq!(s.sound.as_ref().unwrap().voice, b.voice("Saoirse"), "the voice in use stays");
    assert_eq!(b.shell.view.place, Place::Studio, "where one sees how far it is");
    // Over a sheet nothing is dropped by accident.
    b.shell.view.go(Place::Settings);
    b.run(1.0);
    b.text("?");
    b.run(0.6);
    over(&mut b, vec2(600.0, 300.0), &files);
    assert!(!b.sees("Drop to convert 2 files in Saoirse"));
}

#[test]
fn everything_can_be_larger() {
    let mut b = bench();
    let zoom = |b: &mut Bench| b.h.ui.take_commands().into_iter().filter_map(|c| if let vc_ui::ui::WindowCommand::Zoom(k) = c { Some(k) } else { None }).next_back();
    b.h.event(Event::Key(command('+')));
    b.run(0.1);
    assert_eq!((b.state().size, zoom(&mut b)), (vc_core::state::Size::Large, Some(1.15)));
    b.h.event(Event::Key(command('=')));
    b.h.event(Event::Key(command('=')));
    b.run(0.1);
    assert_eq!((b.state().size, zoom(&mut b)), (vc_core::state::Size::Larger, Some(1.3)));
    b.h.event(Event::Key(command('0')));
    b.run(0.1);
    assert_eq!(b.state().size, vc_core::state::Size::Normal);
}

/// A sheet takes the keyboard with it: what lies behind must not hear any keys, and gets them back later.
#[test]
fn keys_belong_to_the_sheet() {
    let mut b = bench();
    choose(&mut b, "Saoirse");
    for _ in 0..40 {
        b.key(NamedKey::Tab);
        if b.h.ui.focused().is_some_and(|f| b.h.ui.rect(f) == b.h.rect("Start")) {
            break;
        }
    }
    let start = b.h.ui.focused();
    b.shell.view.dialogs.open(voice_changer::screens::Dialog::Keys);
    b.run(0.6);
    b.key(NamedKey::Enter);
    b.run(0.1);
    assert!(!b.state().live.on, "the button behind the sheet was pressed");
    b.key(NamedKey::Tab);
    b.key(NamedKey::Enter);
    b.run(0.8);
    assert!(!b.sees("Keys in this window"), "its own button is the first one");
    assert_eq!(b.h.ui.focused(), start);
}

//! Attempts to make the window lie, get stuck or do something nobody asked for: a core that answers late
//! or never, changes in the middle of a movement, keys that are still down when everything else changes.

use std::sync::{Arc, atomic::Ordering::Relaxed};
use vc_core::{
    Command, Fact, InstallStep, Permission,
    keys::HotAction,
    state::{Again, Hear, Silent},
    testing::speech,
};
use vc_ui::{
    app::App,
    geom::{Rect, vec2},
    input::{Event, KeyPress, Mods, NamedKey},
    motion::ScrollPhase,
    ui::Sense,
};
use voice_changer::{
    platform::Event as News,
    screens::{Dialog, Place, mine::Room},
    testing::{Bench, Plugged, ShowStudio, noises},
    words,
};

const ALL: Plugged = Plugged { mic: true, virtual_mic: true, phones: true };

fn bench() -> Bench {
    Bench::new(1180.0, 760.0, 1.0)
}
fn live() -> Bench {
    let mut b = bench();
    go_live(&mut b);
    b
}
fn go_live(b: &mut Bench) {
    b.send(Command::Choose(b.voice("Saoirse")));
    b.say(speech(150.0, 60.0, 0.4, 3));
    b.send(Command::Power(true));
    b.until("live", |s| s.live.on && s.live.silent.is_none());
    b.run(1.0);
}
fn hears(b: &mut Bench) {
    b.send(Command::HearMyself { on: true, anyway: false });
    b.until("heard", |s| matches!(s.live.hear, Hear::On | Hear::Late));
    b.run(0.4);
}
/// The window goes on, but the core does not get to answer.
fn alone(b: &mut Bench, seconds: f64) {
    for _ in 0..(seconds / b.h.step) as usize {
        b.h.frame(&mut b.shell);
    }
}
fn command(c: char) -> KeyPress {
    let mac = cfg!(target_os = "macos");
    KeyPress::typed(c).with(Mods { logo: mac, ctrl: !mac, ..Default::default() })
}
fn down(b: &mut Bench, k: KeyPress) {
    b.h.event(Event::Key(k));
    b.run(0.05);
}
fn up(b: &mut Bench, k: KeyPress) {
    b.h.event(Event::KeyUp(k));
    b.run(0.05);
}
/// Every word that can be read.
fn page(b: &Bench) -> String {
    b.h.ui.texts().iter().map(|t| t.0.as_str()).collect::<Vec<_>>().join(" | ")
}

// ---- the real voice -------------------------------------------------------------------------------

/// The button is let go before the core has said that it is on.
#[test]
fn speaking_as_me_ends_with_the_finger_when_the_core_is_late() {
    let mut b = live();
    let at = b.h.rect("Speak as me").center();
    b.h.move_to(at.x, at.y);
    b.h.event(Event::Down(vc_ui::input::Button::Primary));
    alone(&mut b, 0.8);
    b.h.event(Event::Up(vc_ui::input::Button::Primary));
    alone(&mut b, 0.1);
    b.run(0.5);
    assert!(!b.state().live.as_me, "nobody holds the button, and others hear the real voice");

    hears(&mut b);
    let at = b.h.rect("Hold to compare").center();
    b.h.move_to(at.x, at.y);
    b.h.event(Event::Down(vc_ui::input::Button::Primary));
    alone(&mut b, 0.1);
    b.h.event(Event::Up(vc_ui::input::Button::Primary));
    alone(&mut b, 0.1);
    b.run(0.5);
    assert!(!b.state().live.comparing);
}

/// The button disappears while it is held, because a key or a file opens another place.
#[test]
fn speaking_as_me_ends_when_the_button_goes_away() {
    type Leave = fn(&mut Bench);
    let leave: [(&str, Leave); 4] = [
        ("a key", |b| _ = b.h.event(Event::Key(command('2')))),
        ("a file", |b| b.platform.out.event(News::Open(Vec::new()))),
        ("a list", |b| _ = b.h.event(Event::Key(KeyPress::typed('?')))),
        ("the voice ends", |b| b.send(Command::Power(false))),
    ];
    for (why, leave) in leave {
        let mut b = live();
        let at = b.h.rect("Speak as me").center();
        b.press_at(at);
        b.run(0.6);
        assert!(b.state().live.as_me);
        leave(&mut b);
        b.run(1.0);
        b.release();
        b.run(1.0);
        assert!(!b.state().live.as_me, "{why}: the button is up, and others hear the real voice");
    }
}

/// Whatever is on the screen, it says so while others hear the real voice, and never otherwise.
#[test]
fn every_page_tells_the_truth_about_the_real_voice() {
    let mut b = live();
    let white = |b: &mut Bench| {
        let p = b.h.capture().unwrap();
        let (w, h) = p.dimensions();
        [(w / 2, h - 3), (2, h / 2), (w - 3, h / 2)].map(|(x, y)| *p.get_pixel(x, y).0[..3].iter().min().unwrap()).iter().all(|v| *v > 200)
    };
    for d in [None, Some(Dialog::Guide), Some(Dialog::Keys), Some(Dialog::Install)] {
        b.shell.view.dialogs.close();
        if let Some(d) = d {
            b.shell.view.dialogs.open(d)
        }
        b.send(Command::SpeakAsMe(true));
        b.run(1.2);
        assert!(white(&mut b), "{d:?}: the frame is missing");
        b.send(Command::SpeakAsMe(false));
        b.run(1.2);
        assert!(!white(&mut b), "{d:?}: the frame stays");
    }
    b.shell.view.dialogs.close();
    b.run(0.8);

    // The panel behind the light of the voice.
    b.send(Command::SpeakAsMe(true));
    b.run(1.0);
    b.click("Voice");
    b.run(0.6);
    let p = page(&b);
    assert!(!p.contains("Saoirse is speaking"), "others hear the real voice: {p}");
    b.key(NamedKey::Escape);
    b.send(Command::SpeakAsMe(false));
    b.run(1.0);
}

/// What was true when the stage was left is not shown once more when somebody comes back.
#[test]
fn coming_back_shows_nothing_old() {
    let mut b = live();
    b.send(Command::SpeakAsMe(true));
    b.run(1.5);
    b.shell.view.go(Place::Studio);
    b.run(1.5);
    b.send(Command::SpeakAsMe(false));
    b.run(1.5);
    b.shell.view.go(Place::Voices);
    for i in 0..120 {
        b.frame();
        let p = page(&b);
        assert!(!p.contains("our real voice"), "picture {i}: {p}");
    }
}

// ---- what the words say ---------------------------------------------------------------------------

/// Nobody can hear anything while the voice is off, whichever app has opened the microphone.
#[test]
fn off_or_muted_nobody_can_hear_you() {
    let mut b = bench();
    b.send(Command::Choose(b.voice("Saoirse")));
    b.platform.out.tell(Fact::Heard(true));
    b.platform.out.event(News::Listeners(vec!["Discord".into()]));
    b.run(1.0);
    // The sign in the guide is green only if something is heard.
    let green = |b: &mut Bench| {
        let r = b.h.ui.texts().iter().find(|t| t.0.starts_with("Discord is listening") || t.0.starts_with("Discord can hear")).expect("a line about Discord").1;
        let p = b.h.capture().unwrap();
        let c = p.get_pixel((r.right() + 6.0) as u32, r.center().y as u32).0;
        c[1] > 180
    };
    let lies = |b: &mut Bench, when: &str| {
        for open in ["light", "guide", "settings"] {
            match open {
                "light" => {
                    b.shell.view.go(Place::Voices);
                    b.run(1.0);
                    b.click("Output")
                }
                "guide" => b.shell.view.dialogs.open(Dialog::Guide),
                _ => b.shell.view.go(Place::Settings),
            }
            b.run(1.2);
            let p = page(b);
            for lie in ["can hear you", "Other apps hear you", "Others hear Saoirse"] {
                assert!(!p.contains(lie), "{when}, {open}: {lie:?} in {p}");
            }
            assert!(open != "guide" || !green(b), "{when}: the guide says that all is well");
            b.key(NamedKey::Escape);
            b.shell.view.dialogs.close();
            b.run(0.8);
        }
    };
    lies(&mut b, "off");
    b.say(speech(150.0, 60.0, 0.4, 3));
    b.send(Command::Power(true));
    b.until("live", |s| s.live.on && s.live.silent.is_none());
    b.send(Command::Mute(true));
    b.run(0.5);
    lies(&mut b, "muted");
    b.send(Command::Mute(false));
    b.run(0.5);
    b.click("Output");
    b.run(0.6);
    assert!(page(&b).contains("Discord can hear you"), "{}", page(&b));
    b.key(NamedKey::Escape);
    b.shell.view.dialogs.open(Dialog::Guide);
    b.run(1.2);
    assert!(green(&mut b));
}

/// While a line is read, others hear nothing: neither the voice nor the real one.
#[test]
fn reading_a_line_during_a_call() {
    let mut b = live();
    b.shell.view.dialogs.open(Dialog::Read);
    b.run(0.6);
    b.send(Command::ReadLine);
    b.run(0.6);
    let s = b.state();
    assert!(s.reading.is_some());
    assert_eq!(words::status(&s), "Others hear nothing while you read.");
    b.send(Command::SpeakAsMe(true));
    b.run(0.2);
    assert_eq!(words::status(&b.state()), "Others hear nothing while you read.");
    b.send(Command::StopReading);
    b.run(0.6);
    assert_eq!(words::status(&b.state()), "Others hear your real voice.");
}

#[test]
fn sounds_go_nowhere_without_a_microphone_for_other_apps() {
    let dir = vc_core::store::Scratch::new("sounds");
    let mut b = Bench::with(1180.0, 760.0, 1.0, 40, Plugged { virtual_mic: false, ..ALL });
    b.send(Command::Choose(b.voice("Saoirse")));
    b.send(Command::AddPad(noises::write(dir.path(), 1).remove(0)));
    b.send(Command::Power(true));
    b.shell.view.go(Place::Soundboard);
    b.run(1.5);
    b.finish_jobs();
    b.run(0.5);
    assert_eq!(b.state().live.silent, Some(Silent::NoVirtualMic));
    assert!(!page(&b).contains("Others hear"), "{}", page(&b));
    // Without a microphone the sound of the app stands still, and with it what others hear.
    let mut b = live();
    b.sim.unplug(voice_changer::testing::MIC);
    b.send(Command::AddPad(noises::write(dir.path(), 1).remove(0)));
    b.shell.view.go(Place::Soundboard);
    b.run(1.5);
    b.finish_jobs();
    b.until("the lost microphone is noticed", |s| s.live.silent == Some(Silent::NoMicrophone));
    assert!(!page(&b).contains("Others hear the sounds"), "{}", page(&b));
}

// ---- keys -----------------------------------------------------------------------------------------

/// The key for comparing is let go while something else has the keyboard, or the window has not.
#[test]
fn comparing_ends_with_the_key() {
    let mut b = live();
    hears(&mut b);
    let c = || KeyPress::typed('c');
    down(&mut b, c());
    assert!(b.state().live.comparing);
    b.shell.view.dialogs.open(Dialog::Keys);
    b.run(0.4);
    up(&mut b, c());
    b.run(0.2);
    assert!(!b.state().live.comparing, "a dialog came in between");
    b.key(NamedKey::Escape);
    b.run(0.6);

    // The window gets covered: it is not drawn any more.
    down(&mut b, c());
    assert!(b.state().live.comparing);
    b.shell.focused(false);
    b.manual.step();
    assert!(!b.state().live.comparing, "nobody sees the window, and nobody holds the key");
    b.h.event(Event::WindowFocus(false));
    b.h.event(Event::WindowFocus(true));
    b.run(0.2);

    // Copying is not comparing.
    down(&mut b, command('c'));
    assert!(!b.state().live.comparing);
}

/// What lies in front of everything has the keyboard: the letters behind it do nothing.
#[test]
fn single_keys_do_nothing_behind_a_sheet() {
    let dir = vc_core::store::Scratch::new("sheet");
    let mut b = bench();
    b.send(Command::Choose(b.voice("Saoirse")));
    let quiet = |b: &mut Bench, what: &str| {
        let before = b.shell.view.place;
        let loved = b.state().library.favourites.len();
        for k in [' ', 'm', 's', 'r', 'h', 'f', 'p', 'i', '/'] {
            b.h.ui.set_focus(None);
            b.text(&k.to_string());
            b.run(0.05);
        }
        let l = b.state().live.clone();
        assert!(!l.on && !l.muted && l.hear == Hear::Off && b.state().recording.is_none(), "{what}: {l:?}");
        assert_eq!(b.shell.view.place, before, "{what}");
        assert_eq!(b.state().library.favourites.len(), loved, "{what}");
        assert!(!b.sees("Hear yourself in every voice"), "{what}");
    };
    b.shell.view.dialogs.open(Dialog::Keys);
    b.run(0.8);
    quiet(&mut b, "the list of keys");
    assert!(b.sees("Keys in this window"));
    b.key(NamedKey::Escape);
    b.run(0.8);
    b.shell.view.go(Place::Settings);
    b.run(1.0);
    b.click("Go to Privacy");
    b.run(1.2);
    b.click("Delete");
    b.run(0.8);
    assert!(b.sees("Delete everything?"));
    quiet(&mut b, "delete everything");
    b.key(NamedKey::Escape);
    b.run(0.8);
    assert!(!b.sees("Delete everything?"));

    b.shell.view.go(Place::Studio);
    b.run(1.0);
    b.click("Convert files");
    b.run(0.8);
    quiet(&mut b, "converting files");
    b.key(NamedKey::Escape);
    b.run(0.8);
    assert_eq!(b.shell.view.place, Place::Studio);

    b.send(Command::Blend { parts: vec![(b.voice("Juno"), 1.0), (b.voice("Odile"), 1.0)], name: "Mix".into() });
    b.run(0.2);
    b.finish_jobs();
    b.shell.view.go(Place::Mine);
    b.run(1.2);
    b.text("i");
    b.run(0.8);
    assert!(b.sees("A blend you made"), "{:?}", b.names());
    quiet(&mut b, "a voice of one's own");
    drop(dir);
}

/// Escape puts away what is in front, and nothing else.
#[test]
fn escape_closes_the_menu_and_leaves_the_filters() {
    let mut b = bench();
    b.click("High");
    b.run(0.4);
    b.click("Tone");
    b.run(0.4);
    assert!(b.sees("Breathy"));
    b.key(NamedKey::Escape);
    b.run(0.6);
    assert!(!b.sees("Breathy"), "the menu is closed");
    assert!(b.state().library.query.height.is_some(), "the filter is still there");
}

/// Somebody leans on the key.
#[test]
fn a_held_key_deletes_one_take() {
    let dir = vc_core::store::Scratch::new("held");
    let mut b = bench();
    for i in 0..4 {
        b.send(Command::AddTake(noises::talk(dir.path(), &format!("Talk {i}"), 140.0, 0.6, i)));
    }
    b.shell.view.go(Place::Studio);
    b.run(0.5);
    b.finish_jobs();
    b.run(0.5);
    assert_eq!(b.state().takes.len(), 4);
    b.h.ui.set_focus(None);
    b.h.event(Event::Key(KeyPress::named(NamedKey::Backspace)));
    for _ in 0..10 {
        b.run(0.04);
        b.h.event(Event::Key(KeyPress { repeat: true, ..KeyPress::named(NamedKey::Backspace) }));
    }
    b.run(0.3);
    assert_eq!(b.state().takes.len(), 3);
}

// ---- a core that is late, or gone -----------------------------------------------------------------

/// Two impatient clicks are not two wishes.
#[test]
fn removing_a_voice_twice_removes_one() {
    let dir = vc_core::store::Scratch::new("twice");
    let mut b = bench();
    b.send(Command::AddTake(noises::talk(dir.path(), "Talk", 140.0, 0.6, 1)));
    b.shell.view.go(Place::Studio);
    b.run(0.5);
    b.finish_jobs();
    b.run(0.3);
    let take = b.state().takes[0].id.clone();
    for v in ["Juno", "Odile", "Bram"] {
        b.send(Command::Revoice(take.clone(), vc_core::state::Sound { voice: b.voice(v), tuning: Default::default() }));
    }
    b.run(0.2);
    b.finish_jobs();
    b.run(0.6);
    b.point("Juno, version");
    b.run(0.4);
    let at = b.h.rect("Remove this voice").center();
    b.h.move_to(at.x, at.y);
    for _ in 0..2 {
        b.h.event(Event::Down(vc_ui::input::Button::Primary));
        alone(&mut b, 0.05);
        b.h.event(Event::Up(vc_ui::input::Button::Primary));
        alone(&mut b, 0.05);
    }
    b.run(0.5);
    let left: Vec<_> = b.state().takes[0].versions.iter().map(|v| v.sound.voice.clone()).collect();
    assert_eq!(left, [b.voice("Odile"), b.voice("Bram")]);
}

/// What somebody types stays, however long the core needs for each letter.
#[test]
fn typing_is_not_lost_when_the_core_is_late() {
    let dir = vc_core::store::Scratch::new("typing");
    let mut b = bench();
    b.send(Command::AddPad(noises::write(dir.path(), 1).remove(0)));
    b.shell.view.go(Place::Soundboard);
    b.run(1.0);
    b.finish_jobs();
    b.run(0.5);
    b.point("Air horn");
    b.run(0.3);
    b.click("Change Air horn");
    b.run(0.6);
    b.click("Name of the sound");
    b.key(NamedKey::End);
    for c in " two".chars() {
        let k = if c == ' ' { KeyPress::named(NamedKey::Space) } else { KeyPress::typed(c) };
        b.h.event(Event::Key(k.clone()));
        b.h.event(Event::KeyUp(k));
        alone(&mut b, 0.6);
    }
    b.run(1.0);
    assert_eq!(b.state().board.pads[0].name, "Air horn two");
}

/// The control thread has crashed. The window says so, and the one thing that helps is one click away.
#[test]
fn after_a_crash_of_the_core() {
    let b = &mut bench();
    let dir = vc_core::store::Scratch::new("crash");
    let bad = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let trap = bad.clone();
    let core = Arc::new(vc_core::Core::start(vc_core::Config {
        backend: Arc::new(b.sim.clone()),
        studio: Arc::new(ShowStudio::new(12)),
        clock: Arc::new(move || {
            assert!(!trap.load(Relaxed), "the test asked for this panic");
            std::time::SystemTime::now()
        }),
        data: dir.path().to_path_buf(),
        wake: Arc::new(|| ()),
    }));
    let shaders = vc_ui::voice::VoiceArt::new(&mut b.h.gfx.gpu);
    let mut shell = voice_changer::shell::Shell::new(core.clone(), shaders, b.platform.clone()).hides_with(|| panic!("nothing to go on with"));
    core.send(Command::FinishFirstRun);
    let wait = |what: &str, so: &dyn Fn(&vc_core::State) -> bool| {
        let start = std::time::Instant::now();
        while !so(&core.state()) {
            assert!(start.elapsed().as_secs() < 20, "never happened: {what}");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    wait("ready", &|s| s.revision > 0 && !s.first_run);
    bad.store(true, Relaxed);
    core.send(Command::Record(true));
    wait("the crash", &|s| s.notices.iter().any(|n| n.id == u64::MAX));
    b.h.run(&mut shell, 1.5);
    let names: Vec<String> = b.h.ui.names().into_iter().map(String::from).collect();
    assert!(names.iter().any(|n| n == "The app has to start again"), "{names:?}");
    assert!(!names.iter().any(|n| n == "OK"), "a button that does nothing: {names:?}");
    if let Ok(path) = std::env::var("CRASH") {
        b.h.capture().unwrap().save(path).unwrap();
    }
    b.h.click(&mut shell, "Close the app");
    b.h.run(&mut shell, 0.2);
    let asked = b.h.ui.take_commands();
    assert!(asked.contains(&vc_ui::ui::WindowCommand::Close), "{asked:?}");
    assert!(shell.closing(), "it does not hide: nothing works any more");
}

// ---- closing and opening --------------------------------------------------------------------------

/// The window goes away in the middle of a guided recording. Others must not wait for it to end.
#[test]
fn hiding_the_window_ends_what_needs_it() {
    let mut b = live();
    let mut shell = std::mem::replace(&mut b.shell, voice_changer::shell::Shell::new(b.core.clone(), vc_ui::voice::VoiceArt::new(&mut b.h.gfx.gpu), b.platform.clone()));
    shell = shell.hides_with(|| ());
    b.shell = shell;
    b.shell.view.dialogs.open(Dialog::Read);
    b.send(Command::ReadLine);
    b.run(0.5);
    assert!(b.state().reading.is_some());
    assert!(!b.shell.closing(), "the voice goes on without the window");
    b.manual.step();
    assert!(b.state().reading.is_none(), "nobody reads any more, and others hear nothing");
    b.run(0.6);
    assert_eq!(b.state().live.silent, None);
}

/// A file was opened with the app before anybody had seen it.
#[test]
fn a_file_opened_with_the_very_first_start() {
    let dir = vc_core::store::Scratch::new("first-file");
    let file = noises::talk(dir.path(), "Talk", 140.0, 0.8, 1);
    let mut b = Bench::first(1180.0, 760.0, 1.0, ShowStudio::new(40), ALL);
    b.platform.out.event(News::Open(vec![file]));
    b.run(0.5);
    b.finish_jobs();
    b.click("Read a line");
    b.run(0.4);
    b.say(speech(140.0, 6.0, 0.3, 1));
    b.until("six voices", |s| s.takes.iter().any(|t| t.versions.len() == 6));
    b.finish_jobs();
    b.run(1.5);
    let name = b.names().into_iter().find(|n| n.starts_with("Use ")).expect("a voice to use");
    b.click(&name);
    b.run(1.5);
    assert!(b.sees("Look around first"), "the way on: {:?}", b.names());
    b.click("Look around first");
    b.run(1.5);
    assert!(!b.state().first_run);
    assert_eq!(b.shell.view.place, Place::Studio, "there is the file");
}

/// Another place is open, and the page for copying a voice still wants the microphone.
#[test]
fn leaving_the_consent_closes_the_microphone() {
    let mut b = bench();
    b.shell.view.go(Place::Mine);
    b.run(1.0);
    b.click("Copy a voice");
    b.run(1.0);
    b.click("Start with the sentence");
    b.run(0.4);
    assert!(b.state().reading.is_some());
    assert_eq!(b.shell.view.mine.room(), Room::Copy);
    b.platform.out.tell(Fact::Microphone(Permission::Granted));
    b.h.event(Event::Key(command('1')));
    b.run(0.4);
    assert!(b.state().reading.is_none());
    b.platform.out.tell(Fact::Install(InstallStep::Cancelled));
    b.send(Command::Hotkey { action: HotAction::Mute, pressed: true });
    b.run(0.2);
    assert!(!b.state().live.muted, "shortcuts are off");
}

/// The shortcut for the real voice is held while somebody clicks a shortcut to change it. The system gives
/// the keys back at that moment and never tells that they were let go.
#[test]
fn changing_a_shortcut_lets_go_of_the_real_voice() {
    let mut b = live();
    b.send(Command::EnableHotkeys(true));
    b.shell.view.go(Place::Settings);
    b.run(1.0);
    b.click("Go to Shortcuts");
    b.run(1.2);
    b.send(Command::Hotkey { action: HotAction::SpeakAsMe, pressed: true });
    b.run(0.2);
    assert!(b.state().live.as_me);
    let row = b.names().into_iter().find(|n| n.starts_with("Mute: ")).expect("a row");
    b.click(&row);
    b.run(0.3);
    assert!(!b.state().live.as_me, "nobody will ever say that the key is up");
}

/// A recording goes on while another place is open, and some buttons start one from anywhere.
#[test]
fn a_recording_can_be_seen_from_everywhere() {
    let mut b = bench();
    b.send(Command::Record(true));
    b.run(1.0);
    for p in Place::ALL {
        b.shell.view.go(p);
        b.run(1.2);
        let said = b.h.ui.access_tree("").nodes.iter().any(|n| n.1.description() == Some("A recording is running"));
        assert!(said, "{p:?}: the microphone records, and nothing says so");
    }
}

// ---- a second look --------------------------------------------------------------------------------

/// One of the voices on the table is deleted before the blend is kept: then there is no new voice, and
/// nobody may say so.
#[test]
fn a_blend_that_fails_is_not_announced() {
    let mut b = bench();
    let blend = |b: &Bench, a: &str, c: &str, name: &str| b.send(Command::Blend { parts: vec![(b.voice(a), 1.0), (b.voice(c), 1.0)], name: name.into() });
    blend(&b, "Juno", "Odile", "Mix");
    b.run(0.2);
    b.finish_jobs();
    b.shell.view.go(Place::Mine);
    b.run(1.2);
    b.click("Blend voices");
    b.run(1.2);
    for v in ["Mix", "Bram"] {
        b.click("Find a voice");
        b.text(v);
        b.run(0.4);
        b.click(v);
        b.run(0.8);
    }
    assert_eq!(b.shell.view.mine.blend.mixture().len(), 2);
    // Deleted in the same moment: the window does not know yet.
    let at = b.h.rect("Keep this voice").center();
    b.h.move_to(at.x, at.y);
    b.h.event(Event::Down(vc_ui::input::Button::Primary));
    b.h.frame(&mut b.shell);
    b.send(Command::DeleteVoice(b.voice("Mix")));
    b.h.event(Event::Up(vc_ui::input::Button::Primary));
    b.h.frame(&mut b.shell);
    for _ in 0..200 {
        b.frame();
        assert!(!page(&b).contains("is yours"), "{}", page(&b));
    }
    b.finish_jobs();
    b.run(1.0);
    assert!(b.state().library.voices.iter().all(|v| v.info.kind == vc_voice::Kind::Human));
    b.run(10.0);
    b.rest(6.0);
    assert!(b.h.last.unwrap().at.is_none(), "nothing is on its way any more");
}

/// Two takes deleted one after the other: both can be brought back.
#[test]
fn every_deleted_take_can_be_brought_back() {
    let dir = vc_core::store::Scratch::new("undo");
    let mut b = bench();
    for i in 0..3 {
        b.send(Command::AddTake(noises::talk(dir.path(), &format!("Talk {i}"), 140.0, 0.6, i)));
    }
    b.shell.view.go(Place::Studio);
    b.run(0.5);
    b.finish_jobs();
    b.run(0.5);
    for _ in 0..2 {
        b.h.ui.set_focus(None);
        b.key(NamedKey::Backspace);
        b.run(0.1);
        b.finish_jobs();
        b.run(0.6);
    }
    assert_eq!(b.state().takes.len(), 1);
    for n in [2, 3] {
        b.click("Undo");
        b.run(0.1);
        b.finish_jobs();
        b.run(0.8);
        assert_eq!(b.state().takes.len(), n);
    }
}

/// The panel behind a light has room for a few devices. The one in use is always among them.
#[test]
fn the_chosen_microphone_is_in_the_list() {
    let mut b = bench();
    for i in 0..9 {
        b.sim.plug(vc_audio::sim::SimDevice::new(&format!("Mic {i}"), vc_audio::Direction::Input, 48_000.0));
    }
    b.run(0.3);
    b.send(Command::Microphone(vc_core::state::Choice::Device { uid: "Mic 8".into(), name: "Mic 8".into() }));
    b.run(0.3);
    b.click("Microphone");
    b.run(0.8);
    let on = b.h.ui.access_tree("").nodes.iter().any(|n| n.1.label() == Some("Mic 8") && n.1.toggled() == Some(accesskit::Toggled::True));
    assert!(on, "{:?}", b.names());
}

/// A panel for files is open while the app is quit. It must not keep the core from ending and saving.
#[test]
fn an_open_file_panel_does_not_hold_the_core() {
    let mut b = bench();
    *b.platform.panels.borrow_mut() = Some(Vec::new());
    let before = Arc::strong_count(&b.core);
    b.shell.view.go(Place::Studio);
    b.run(1.2);
    b.click("Open files");
    b.run(0.2);
    assert_eq!(b.platform.panels.borrow().as_ref().unwrap().len(), 1);
    assert_eq!(Arc::strong_count(&b.core), before);
}

#[test]
fn the_level_shows_while_a_recording_runs() {
    let mut b = bench();
    b.send(Command::Record(true));
    b.say(speech(150.0, 20.0, 0.4, 3));
    b.run(1.5);
    let loudest = (0..120).map(|_| { b.frame(); b.shell.view.stage.mic }).fold(0.0, f32::max);
    assert!(loudest > 0.2, "{loudest}");
}

/// Somebody without a mouse changes a sound and deletes it.
#[test]
fn a_sound_is_changed_with_keys_alone() {
    let dir = vc_core::store::Scratch::new("keys");
    let mut b = bench();
    noises::write(dir.path(), 2).into_iter().for_each(|f| b.send(Command::AddPad(f)));
    b.shell.view.go(Place::Soundboard);
    b.run(1.0);
    b.finish_jobs();
    b.run(0.5);
    let has = |b: &Bench, name: &str| b.h.ui.focused().is_some_and(|f| b.h.ui.rects(name).contains(&b.h.ui.rect(f)));
    let tab = |b: &mut Bench, name: &str| {
        for _ in 0..40 {
            b.key(NamedKey::Tab);
            b.run(0.3);
            if has(b, name) {
                return;
            }
        }
        panic!("Tab never reaches {name:?}: {:?}", b.names());
    };
    tab(&mut b, "Change Air horn");
    b.key(NamedKey::Enter);
    b.run(0.8);
    assert!(b.sees("This sound"));
    tab(&mut b, "Delete this sound");
    b.key(NamedKey::Enter);
    b.run(0.4);
    assert_eq!(b.state().board.pads.len(), 1);
}

/// The window closes in the middle of everything. Nothing is lost, and nobody waits long.
#[test]
fn quitting_while_recording_converting_and_live() {
    let dir = vc_core::store::Scratch::new("quit");
    let data = dir.path().join("data");
    let sim = vc_audio::sim::SimBackend::new(3);
    for (name, d) in [("Mic", vc_audio::Direction::Input), ("Phones", vc_audio::Direction::Output), (vc_audio::VIRTUAL_SINK_UID, vc_audio::Direction::Output)] {
        sim.plug(vc_audio::sim::SimDevice::new(name, d, 48_000.0));
    }
    sim.set_signal("Mic", Arc::new(|t| 0.2 * (t * 900.0).sin() as f32));
    let start = |studio: ShowStudio| {
        Arc::new(vc_core::Core::start(vc_core::Config { backend: Arc::new(sim.clone()), studio: Arc::new(studio), clock: Arc::new(std::time::SystemTime::now), data: data.clone(), wake: Arc::new(|| ()) }))
    };
    let wait = |core: &vc_core::Core, what: &str, so: &dyn Fn(&vc_core::State) -> bool| {
        let start = std::time::Instant::now();
        while !so(&core.state()) {
            assert!(start.elapsed().as_secs() < 20, "never happened: {what} {:?} {:?}", core.state().live, core.state().notices);
            vc_audio::Backend::sleep(&sim, std::time::Duration::from_millis(10));
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    };
    let studio = ShowStudio::new(12);
    let knobs = studio.knobs();
    let core = start(studio);
    wait(&core, "ready", &|s| s.revision > 0 && s.library.voices.len() == 12);
    let voice = core.state().library.voices[2].info.id.clone();
    core.send(Command::FinishFirstRun);
    core.send(Command::Choose(voice.clone()));
    core.send(Command::Power(true));
    core.send(Command::Record(true));
    core.send(Command::Offset(3.0));
    wait(&core, "recording", &|s| s.recording.is_some_and(|x| x >= 2) && s.live.on);
    knobs.slow.store(true, Relaxed);
    let sound = vc_core::state::Sound { voice, tuning: Default::default() };
    core.send(Command::ConvertFiles(vec![noises::talk(dir.path(), "Long", 140.0, 5.0, 1)], sound, vc_core::codec::Format::Wav));
    wait(&core, "converting", &|s| s.files.iter().any(|f| matches!(f.progress, vc_core::state::Progress::Working(_))));

    let b = &mut bench();
    let shell = voice_changer::shell::Shell::new(core.clone(), vc_ui::voice::VoiceArt::new(&mut b.h.gfx.gpu), b.platform.clone());
    drop(core);
    let began = std::time::Instant::now();
    drop(shell);
    let took = began.elapsed().as_secs_f32();
    assert!(took < 6.5, "{took} s");
    let core = start(ShowStudio::new(12));
    wait(&core, "the take is there", &|s| s.takes.len() == 1);
    let s = core.state();
    assert!(s.takes[0].seconds > 1.5 && !s.live.on && s.recording.is_none(), "{:?}", s.takes[0]);
    assert_eq!(s.sound.as_ref().unwrap().tuning.offset, 3.0);
    assert!(!s.notices.iter().any(|n| matches!(n.problem, vc_core::Problem::TakeUnreadable(_) | vc_core::Problem::SettingsRepaired(_))), "{:?}", s.notices);
}

/// Files are being converted, and somebody puts the window away. The work goes on without it.
#[test]
fn closing_the_window_does_not_lose_conversions() {
    let dir = vc_core::store::Scratch::new("closing");
    let mut b = bench();
    let shell = voice_changer::shell::Shell::new(b.core.clone(), vc_ui::voice::VoiceArt::new(&mut b.h.gfx.gpu), b.platform.clone());
    b.shell = shell.hides_with(|| ());
    assert!(b.shell.closing(), "nothing goes on: it ends");
    b.knobs.slow.store(true, Relaxed);
    let sound = vc_core::state::Sound { voice: b.voice("Juno"), tuning: Default::default() };
    b.send(Command::ConvertFiles(vec![noises::talk(dir.path(), "Long", 140.0, 2.0, 1)], sound, vc_core::codec::Format::Wav));
    b.run(0.3);
    assert!(!b.shell.closing(), "a file is being converted");
    b.knobs.slow.store(false, Relaxed);
    b.finish_jobs();
    b.run(0.2);
    assert!(b.state().files[0].result.is_some());
    assert!(b.shell.closing());
}

/// Another program has the keys for muting. The guide must not promise that they work.
#[test]
fn the_guide_knows_when_the_keys_are_taken() {
    let mut b = live();
    let mute = b.state().hotkeys.bindings.iter().find(|x| x.action == HotAction::Mute).expect("suggested keys").chord.clone();
    b.platform.taken.borrow_mut().push(mute);
    b.shell.view.dialogs.open(Dialog::Guide);
    b.run(0.8);
    assert!(page(&b).contains("works while you play or talk"));
    b.send(Command::EnableHotkeys(true));
    b.run(0.6);
    assert!(!page(&b).contains("works while you play or talk"), "{}", page(&b));
    assert!(page(&b).contains("Another program has"), "{}", page(&b));
    b.click("Choose other keys");
    b.run(1.5);
    assert!(b.shell.view.place == Place::Settings && !b.sees("Pick it in your app"));
}

/// The menu in the menu bar offers to stop only what goes on.
#[test]
fn the_menu_bar_tells_whether_you_hear_yourself() {
    let mut b = live();
    let hears = |b: &Bench| b.platform.tray.borrow().hearing_myself;
    assert!(!hears(&b));
    self::hears(&mut b);
    assert!(hears(&b));
    let mut s = (*b.state()).clone();
    for (hear, on) in [(vc_core::state::Blocked::Howl, false), (vc_core::state::Blocked::Speakers("Speakers".into()), true)] {
        s.live.hear = Hear::Blocked(hear);
        assert_eq!(voice_changer::platform::Tray::of(&s, String::new()).hearing_myself, on);
    }
}

/// A menu was open when something else took the user to another place. It does not wait for them.
#[test]
fn menus_do_not_open_again_by_themselves() {
    let dir = vc_core::store::Scratch::new("menus");
    let mut b = bench();
    b.send(Command::AddTake(noises::talk(dir.path(), "Talk", 140.0, 0.6, 1)));
    b.shell.view.go(Place::Studio);
    b.run(0.5);
    b.finish_jobs();
    b.run(0.8);
    b.click("Export");
    b.run(0.6);
    assert!(b.sees("Kind of file"));
    b.shell.view.go(Place::Voices);
    b.run(1.2);
    b.click("Tone");
    b.run(0.4);
    assert!(b.sees("Breathy"));
    // Long enough for the interface to forget what it does not show.
    b.shell.view.go(Place::Settings);
    b.run(9.0);
    b.shell.view.go(Place::Studio);
    b.run(1.2);
    assert!(!b.sees("Kind of file"), "nobody asked for it now");
    b.shell.view.go(Place::Voices);
    b.run(1.2);
    assert!(!b.sees("Breathy"));
}

/// A screen reader can send anything as a number.
#[test]
fn a_slider_takes_numbers_only() {
    let mut b = bench();
    b.send(Command::Choose(b.voice("Saoirse")));
    b.shell.view.sound.open = true;
    b.run(1.0);
    let nodes = b.h.ui.access_tree("").nodes;
    let slider = nodes.iter().find(|n| n.1.label() == Some("Breath") && n.1.role() == accesskit::Role::Slider).expect("a slider").0;
    let data = Some(accesskit::ActionData::NumericValue(f64::NAN));
    b.h.event(Event::Access(accesskit::ActionRequest { action: accesskit::Action::SetValue, target_tree: accesskit::TreeId::ROOT, target_node: slider, data }));
    let before = b.core.sent();
    b.run(0.5);
    assert_eq!(b.core.sent(), before, "it goes on sending");
}

/// The computer cannot be measured, because no engine starts. The page does not go on measuring for ever.
#[test]
fn measuring_ends_when_it_fails() {
    let mut b = bench();
    b.shell.view.go(Place::Settings);
    b.run(1.0);
    b.click("Go to Quality");
    b.run(1.0);
    b.click("Pick for me");
    b.run(0.3);
    b.finish_jobs();
    b.run(0.5);
    let again = |b: &mut Bench, fails| {
        b.knobs.fail.store(fails, Relaxed);
        b.click("Measure again");
        b.run(0.3);
        b.finish_jobs();
        b.run(0.5);
        assert!(!page(b).contains("Measuring again.") && !b.sees("Measuring this computer"), "{}", page(b));
        b.state().quality.again
    };
    assert_eq!(again(&mut b, true), Some(Again::Failed));
    b.rest(6.0);
    assert!(matches!(again(&mut b, false), Some(Again::Done { .. })));
    assert!(b.state().quality.loads.is_some());
}

/// How far the words in a part of the window have moved since then. `None` if none of them can be seen any more.
fn moved(b: &Bench, before: &[(String, Rect)], at: Rect) -> Option<f32> {
    let now = b.h.ui.texts();
    let same = |x: &(String, Rect)| now.iter().find(|n| n.0 == x.0 && (n.1.x - x.1.x).abs() < 1.0).map(|n| n.1.y - x.1.y);
    before.iter().filter(|x| at.contains(x.1.center())).find_map(same)
}

/// Whatever scrolls anywhere in the app, in either window, goes back at once from both of its ends: with a trackpad, with a
/// wheel that has notches, and with a mouse that sends pixels and never says that a movement begins or ends.
#[test]
fn everything_scrolls_back_from_its_ends() {
    let mut seen = 0;
    for (w, h) in [(820.0, 560.0), (1180.0, 760.0)] {
        let mut b = Bench::cast(w, h, 1.0, ShowStudio::library(), ALL);
        let some: Vec<_> = b.state().library.voices.iter().map(|v| v.info.id.clone()).take(30).collect();
        some.iter().for_each(|v| b.send(Command::Favourite(v.clone(), true)));
        b.send(Command::Choose(some[0].clone()));
        b.run(1.0);
        let pages = [(Place::Voices, false, false), (Place::Voices, true, false), (Place::Voices, true, true), (Place::Studio, true, false), (Place::Soundboard, true, false), (Place::Mine, true, false), (Place::Settings, true, false)];
        for (place, all, sound) in pages {
            b.shell.view.go(place);
            b.shell.view.sound.open = sound;
            b.send(Command::AllVoices(all));
            b.run(2.0);
            let wheels: Vec<Rect> = b.h.ui.hit_rects().filter(|x| x.1.has(Sense::WHEEL) && x.0.h > 80.0 && x.0.w > 80.0).map(|x| x.0).collect();
            for at in wheels {
                for device in 0..3 {
                    // Beside the cards, which would play.
                    b.h.move_to(at.x + 3.0, at.center().y);
                    let turn = |b: &mut Bench, n: usize, d: f32| {
                        let send = |b: &mut Bench, y: f32, phase| b.h.event(Event::Scroll(vec2(0.0, y), phase));
                        if device == 0 {
                            send(b, 0.0, ScrollPhase::Begin);
                        }
                        for i in 0..n {
                            if device == 0 && i == n / 2 {
                                send(b, 0.0, ScrollPhase::End);
                                send(b, 0.0, ScrollPhase::Begin);
                            }
                            if device == 1 { b.h.event(Event::Wheel(vec2(0.0, d / 64.0))) } else { send(b, d, ScrollPhase::Move) };
                            b.frame();
                        }
                        if device == 0 {
                            send(b, 0.0, ScrollPhase::End);
                        }
                    };
                    let start = b.h.ui.texts().to_vec();
                    turn(&mut b, 200, 60.0);
                    if moved(&b, &start, at).is_some_and(|d| d.abs() < 8.0) {
                        // Everything in it can be seen.
                        continue;
                    }
                    seen += 1;
                    for d in [-10.0, 10.0] {
                        let end = b.h.ui.texts().to_vec();
                        turn(&mut b, 12, d);
                        b.run(0.5);
                        let by = moved(&b, &end, at);
                        assert!(by.is_none_or(|by| by * d < -400.0), "{place:?} {all} {sound}, {w} wide, {at:?}, device {device}: it moved by {by:?}");
                        turn(&mut b, 200, -60.0);
                    }
                    b.run(0.6);
                }
            }
        }
    }
    assert!(seen >= 24, "{seen}");
}

/// Somebody looked through the whole library with the arrows and went back. A letter means the voice they can see.
#[test]
fn keys_never_mean_a_voice_that_cannot_be_seen() {
    let mut b = Bench::cast(1180.0, 760.0, 1.0, ShowStudio::library(), ALL);
    let best = b.state().library.best[0].voice.clone();
    b.send(Command::Choose(best.clone()));
    b.send(Command::AllVoices(true));
    b.run(1.5);
    let card = b.names().into_iter().find(|n| n.starts_with(&format!("{}, ", words::name_of(&b.state(), &best)))).expect("its card");
    b.click(&card);
    b.key(NamedKey::ArrowRight);
    b.key(NamedKey::ArrowRight);
    b.h.move_to(5.0, 300.0);
    b.click("Best voices");
    b.run(1.0);
    b.h.move_to(5.0, 300.0);
    b.frame();
    b.text("f");
    b.run(0.5);
    assert_eq!(*b.state().library.favourites, [best]);
}

/// A second row of one's own voices appears below the first. Nothing jumps, and one that is deleted leaves no hole.
#[test]
fn ones_own_voices_come_and_go() {
    let mut b = Bench::cast(820.0, 560.0, 1.0, ShowStudio::library(), ALL);
    let others: Vec<_> = b.state().library.voices.iter().map(|v| v.info.clone()).filter(|v| b.state().library.best.iter().all(|x| x.voice != v.id)).take(12).collect();
    let card = |i: usize| format!("{}, {}", others[i].name, others[i].tagline);
    b.send(Command::Choose(others[0].id.clone()));
    b.run(1.0);
    b.h.move_to(600.0, 300.0);
    b.h.event(Event::Wheel(vec2(0.0, 9.0)));
    b.run(1.0);
    for (i, v) in others.iter().enumerate().skip(1) {
        b.send(Command::Favourite(v.id.clone(), true));
        b.frame();
        let mut at = Vec::new();
        for _ in 0..90 {
            b.frame();
            at.extend(b.h.ui.find(&card(1)).map(|r| r.y - b.h.rect("Yours").y));
        }
        let (low, high) = at.iter().fold((f32::MAX, f32::MIN), |(l, h), y| (l.min(*y), h.max(*y)));
        assert!(i == 1 || high - low < 3.0, "with {i}, the first one jumps between {low} and {high}");
    }
    b.send(Command::Blend { parts: vec![(others[0].id.clone(), 1.0), (others[1].id.clone(), 1.0)], name: "Halfway".into() });
    b.until("blended", |s| s.library.voices.iter().any(|v| v.info.name == "Halfway"));
    let mine = b.voice("Halfway");
    b.send(Command::Choose(mine.clone()));
    b.run(1.0);
    let place = |b: &Bench, i: usize| { let (r, y) = (b.h.rect(&card(i)), b.h.rect("Yours")); vec2(r.x, r.y - y.y) };
    assert!(b.names().iter().any(|n| n.starts_with("Halfway, ")));
    let second = place(&b, 1);
    b.send(Command::DeleteVoice(mine));
    b.run(1.5);
    assert!(!b.names().iter().any(|n| n.starts_with("Halfway, ")));
    assert!(place(&b, 1).x < second.x || place(&b, 1).y < second.y, "the others move up: {second:?} {:?}", place(&b, 1));
}

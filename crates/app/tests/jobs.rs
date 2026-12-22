//! What the app is mostly used for, and how many steps each of these jobs takes. A change that adds one
//! has to be worth it. `cargo test -p voice-changer --test jobs -- --nocapture` prints the seconds, with
//! simulated hardware and 1.2 seconds for a person to find and press each thing.

use vc_audio::{Direction, sim::SimDevice};
use vc_core::{Command, Fact, InstallStep, state::{Progress, Silent}, store::Scratch, testing::speech};
use vc_ui::input::{Event, NamedKey};
use voice_changer::testing::{Bench, Plugged, ShowStudio, noises};

const ALL: Plugged = Plugged { mic: true, virtual_mic: true, phones: true };

struct Hand {
    b: Bench,
    steps: usize,
    began: f64,
}

impl Hand {
    fn new(b: Bench) -> Self {
        let began = b.h.ui.time;
        Self { b, steps: 0, began }
    }
    fn press(&mut self, what: &str) {
        self.b.run(1.2);
        self.b.click(what);
        self.steps += 1;
    }
    fn done(&self, job: &str, most: usize) {
        println!("{job:<44} {} steps, {:>4.1} s", self.steps, self.b.h.ui.time - self.began);
        assert!(self.steps <= most, "{job}: {} steps", self.steps);
    }
}

fn live() -> Bench {
    let mut b = Bench::new(1180.0, 760.0, 1.0);
    b.send(Command::Choose(b.voice("Saoirse")));
    b.say(speech(150.0, 60.0, 0.4, 3));
    b.send(Command::Power(true));
    b.until("live", |s| s.live.on && s.live.silent.is_none());
    b.run(1.0);
    b
}

#[test]
fn the_first_voice_and_then_discord() {
    let mut h = Hand::new(Bench::first(1180.0, 760.0, 1.0, ShowStudio::new(40), Plugged { virtual_mic: false, ..ALL }));
    h.press("Read a line");
    h.b.run(0.6);
    h.b.say(speech(140.0, 6.0, 0.4, 1));
    h.b.until("another voice speaks", |s| s.player.playing);
    h.done("The first voice, from the first start", 1);

    let name = h.b.names().into_iter().find(|n| n.starts_with("Use ")).expect("a voice to use");
    let mut h = Hand::new(h.b);
    h.press(&name);
    h.press("Go live");
    *h.b.platform.install.borrow_mut() = InstallStep::Started;
    h.press("Add microphone");
    let mut d = SimDevice::new(vc_audio::VIRTUAL_SINK_UID, Direction::Output, 48_000.0);
    d.info.hidden = true;
    h.b.sim.plug(d);
    h.b.platform.out.tell(Fact::Install(InstallStep::Finished));
    h.b.until("live", |s| s.live.on && s.live.silent.is_none());
    h.b.run(1.0);
    assert!(h.b.sees("Under Input Device, choose Voice Changer Mic.") || h.b.h.ui.texts().iter().any(|t| t.0.contains("Input Device")));
    h.done("Ready for Discord, apart from its settings", 3);
}

#[test]
fn another_voice_during_a_call() {
    let mut h = Hand::new(live());
    h.press("Juno, Bold");
    let juno = h.b.voice("Juno");
    h.b.until("heard", |s| s.live.voice.as_ref() == Some(&juno));
    h.done("Another voice during a call", 1);
    let mut h = Hand::new(live());
    h.b.click("Settings");
    h.b.run(1.0);
    h.press("Voices");
    h.press("Juno, Bold");
    h.done("The same from another place", 2);
}

#[test]
fn muting_in_panic() {
    for small in [false, true] {
        for place in ["Voices", "Soundboard", "Settings"] {
            let mut b = live();
            if small {
                b.h.ui.size = vc_ui::geom::vec2(820.0, 560.0);
            }
            b.click(place);
            b.run(1.0);
            let mut h = Hand::new(b);
            assert!(h.b.h.rect("Mute").w > 60.0, "it says its name");
            h.press("Mute");
            h.b.until("nobody hears anything", |s| s.live.silent == Some(Silent::Muted));
            h.done(&format!("Muting in {place}{}", if small { ", small window" } else { "" }), 1);
        }
    }
    let mut b = live();
    b.text("m");
    b.run(0.1);
    assert!(b.state().live.muted, "or one key");
}

#[test]
fn a_file_in_another_voice() {
    let dir = Scratch::new("jobs");
    let file = noises::talk(dir.path(), "Speech", 130.0, 1.0, 1);
    let done = |b: &mut Bench| b.until("converted", |s| s.files.len() == 1 && s.files[0].progress == Progress::Done);

    let mut b = Bench::new(1180.0, 760.0, 1.0);
    b.send(Command::Choose(b.voice("Saoirse")));
    b.run(1.0);
    let mut h = Hand::new(b);
    let at = h.b.h.rect("Juno, Bold").center();
    h.b.h.move_to(at.x, at.y);
    h.b.h.event(Event::FilesOver(vec![file.clone()]));
    h.b.run(1.2);
    h.b.h.event(Event::FileDrop(file.clone()));
    h.steps += 1;
    done(&mut h.b);
    h.done("Converting a file by dropping it on a voice", 1);

    let mut b = Bench::new(1180.0, 760.0, 1.0);
    b.send(Command::Choose(b.voice("Saoirse")));
    b.run(1.0);
    *b.platform.files.borrow_mut() = vec![file];
    let mut h = Hand::new(b);
    h.press("Studio");
    h.press("Convert files");
    h.b.run(1.2);
    h.b.key(NamedKey::Enter);
    h.steps += 1;
    done(&mut h.b);
    h.done("The same with buttons, and the file panel", 3);
}

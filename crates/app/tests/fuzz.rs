//! A person who presses anything, while devices come and go, jobs take their time and the core is late.
//! After every picture the window is compared with what the core says.
//!
//! A seed decides everything. To repeat or to go further:
//! `UI_FUZZ=17..18 cargo test -p voice-changer --test fuzz -- --nocapture`

use std::{
    path::PathBuf,
    sync::{Mutex, atomic::Ordering::Relaxed},
};
use vc_audio::{Direction, VIRTUAL_SINK_UID, sim::{Rng, SimDevice}};
use vc_core::{Command, Fact, InstallStep, Permission, keys::HotAction, state::{Light, Side}, store::Scratch, testing::speech};
use vc_ui::{
    geom::{Vec2, rect, vec2},
    input::{Button, Event, KeyPress, Mods, NamedKey},
    ui::Sense,
};
use voice_changer::{
    platform::{Event as News, Look, Step},
    screens::Place,
    testing::{Bench, Jobs, MIC, PHONES, Plugged, SPEAKERS, ShowStudio, noises},
    words,
};

const SIZES: [(f32, f32); 6] = [(820.0, 560.0), (1180.0, 760.0), (820.0, 1300.0), (2560.0, 1440.0), (1600.0, 560.0), (5120.0, 2880.0)];

struct Fuzz {
    b: Bench,
    jobs: Jobs,
    rng: Rng,
    log: Vec<String>,
    dir: Scratch,
    files: Vec<PathBuf>,
    /// Pictures without an answer from the core.
    late: usize,
    /// Since when others hear the real voice, or do not, and since when this place is open.
    real: (bool, f64),
    place: (Place, f64),
    /// Whether anything has been done since, and the commands until then.
    touched: f64,
    sent: u64,
    /// How often the button for the real voice was held, and how often a sheet or menu was open: for the report.
    seen: [usize; 2],
    /// Whether others hear anything, and since when.
    told: ((bool, Option<vc_core::state::Silent>, bool, bool), f64),
}

impl Fuzz {
    fn new(seed: u64) -> Self {
        let mut rng = Rng::new(seed);
        let dir = Scratch::new("ui-fuzz");
        let mut files = noises::write(dir.path(), 3);
        files.push(noises::talk(dir.path(), "Talk", 140.0, 1.5, seed));
        let bad = dir.path().join("Not a sound.mp3");
        std::fs::write(&bad, "no").unwrap();
        files.push(bad);
        let (w, h) = SIZES[(rng.uniform() * 5.0) as usize];
        let voices = [12, 40, 200][(rng.uniform() * 3.0) as usize];
        let plugged = Plugged { mic: rng.uniform() < 0.9, virtual_mic: rng.uniform() < 0.7, phones: rng.uniform() < 0.7 };
        let (b, jobs) = Bench::by_hand(w, h, 1.0, ShowStudio::new(voices), plugged);
        b.send(Command::SetQuality(Some(vc_voice::Quality::Balanced)));
        let mut f = Self { b, jobs, rng, log: Vec::new(), dir, files, late: 0, real: (false, 0.0), place: (Place::Voices, 0.0), touched: 0.0, sent: 0, seen: [0; 2], told: ((false, None, false, false), 0.0) };
        f.note(format!("{w} by {h}, {voices} voices, {plugged:?}"));
        // Three of four know the app already.
        if f.chance(0.75) {
            f.send(Command::FinishFirstRun);
            f.frames(60);
        }
        if f.chance(0.7) {
            f.b.say(speech(150.0, 200.0, 0.3, seed));
        }
        f
    }

    fn below(&mut self, n: usize) -> usize {
        ((self.rng.uniform() * n as f64) as usize).min(n.saturating_sub(1))
    }
    fn any_file(&mut self) -> PathBuf {
        let i = self.below(self.files.len());
        self.files[i].clone()
    }
    fn chance(&mut self, p: f64) -> bool {
        self.rng.uniform() < p
    }
    fn note(&mut self, what: impl Into<String>) {
        self.log.push(format!("{:7.2} {}", self.b.h.time, what.into()));
    }
    fn send(&mut self, c: Command) {
        self.note(format!("-> {c:?}"));
        self.touched = self.b.h.time;
        self.b.send(c)
    }
    fn event(&mut self, e: Event) {
        self.touched = self.b.h.time;
        self.b.h.event(e);
    }

    fn frame(&mut self) -> bool {
        if self.late > 0 {
            self.late -= 1
        } else {
            self.b.core_step();
            if self.chance(0.3) {
                let (pick, recording) = (self.rng.uniform(), self.b.state().recording.is_some());
                self.jobs.run_one(pick, recording);
            }
        }
        let moves = self.b.h.frame(&mut self.b.shell).frame;
        self.check();
        moves
    }
    fn frames(&mut self, n: usize) {
        (0..n).for_each(|_| _ = self.frame())
    }

    /// The window says what the core says.
    fn check(&mut self) {
        let (s, now) = (self.b.state(), self.b.h.time);
        let real = s.live.on && s.live.as_me;
        if real != self.real.0 {
            self.real = (real, now)
        }
        let view = &self.b.shell.view;
        if view.place != self.place.0 {
            self.place = (view.place, now)
        }
        let bare = view.stage.bare;
        assert!(bare.is_finite());
        if now - self.real.1 > 1.2 {
            assert!(if real { bare > 0.95 } else { bare < 0.05 }, "the real voice is audible: {real}, but the frame is at {bare}");
            let welcome = s.first_run && view.welcome.covers();
            if now - self.place.1 > 1.2 && !welcome {
                assert_eq!(self.b.sees("Your real voice"), real, "the words about the real voice in {:?}", view.place);
            }
        }
        if self.late == 0 && s.revision > 0 {
            let tray = self.b.platform.tray.borrow();
            assert_eq!(tray.headline, words::status(&s), "the menu bar");
        }
        for (r, _, _) in self.b.h.ui.hit_rects() {
            assert!(r.x.is_finite() && r.y.is_finite() && r.w.is_finite() && r.h.is_finite());
        }
        // Whoever reads this believes that somebody listens.
        let settled = now - self.told.1 > 1.5;
        let on = (s.live.on, s.live.silent, s.live.as_me, s.reading.is_some());
        if on != self.told.0 || self.late > 0 {
            self.told = (on, now)
        } else if settled {
            let heard = s.live.on && s.live.silent.is_none() && s.reading.is_none();
            for (text, _) in self.b.h.ui.texts() {
                let claims = ["can hear you", "Others hear the", "Others hear your", "Other apps hear you"].iter().any(|c| text.contains(c)) && !text.contains("cannot");
                // These say what a button would do.
                let explains = text.contains("Hold it") || text.contains("hear the room") || text == "Others hear your real voice";
                if text.contains("hear the sounds") {
                    use vc_core::state::Silent::*;
                    let there = matches!(s.setup, vc_core::state::MicSetup::Ready { .. } | vc_core::state::MicSetup::Outdated { .. });
                    let others = s.live.on && there && s.reading.is_none() && !matches!(s.live.silent, Some(NoMicrophone | NoVirtualMic));
                    assert_eq!(!text.contains("only you"), others, "{text:?}, but {on:?}");
                    continue;
                }
                assert!(heard || explains || !claims || s.live.as_me, "{text:?}, but {on:?}");
                assert!(!(s.live.as_me && text.contains(" is speaking. ")), "{text:?}, but others hear the real voice");
            }
        }
        // Everything that works is dark while the voice is off.
        if !s.live.on && s.reading.is_none() && s.recording.is_none() && !s.checking {
            assert_eq!(s.strip[2], Light::Dark);
        }
        // Left alone, the window sends nothing after a moment. The welcome plays its voices one after the other.
        let sent = self.b.core.sent();
        if now - self.touched > 1.0 && !s.first_run {
            assert!(sent - self.sent <= 3, "{} commands although nobody does anything", sent - self.sent);
        } else {
            self.sent = sent
        }
    }

    // ---- what a person does -----------------------------------------------------------------------

    /// Somewhere on something that can be pressed.
    fn target(&mut self) -> Vec2 {
        self.seen[1] += self.b.h.ui.covered() as usize;
        let window = rect(0.0, 0.0, self.b.h.ui.size.x, self.b.h.ui.size.y);
        let on: Vec<_> = self.b.h.ui.hit_rects().map(|(r, s, _)| (r.intersect(window), s)).filter(|(r, s)| r.w > 1.0 && r.h > 1.0 && (s.has(Sense::CLICK) || s.has(Sense::DRAG))).map(|x| x.0).collect();
        if on.is_empty() || self.chance(0.05) {
            return vec2(self.rng.uniform() as f32 * window.w, self.rng.uniform() as f32 * window.h);
        }
        // Small things as often as large ones.
        let i = self.below(on.len());
        let r = on[i];
        vec2(r.x + r.w * (0.2 + 0.6 * self.rng.uniform() as f32), r.y + r.h * (0.2 + 0.6 * self.rng.uniform() as f32))
    }

    fn press(&mut self) {
        let p = self.target();
        self.event(Event::Move(p));
        let n = 1 + self.below(6);
        self.frames(n);
        let before = self.names_at(p);
        self.note(format!("press {p:?} {before}"));
        self.event(Event::Down(Button::Primary));
        let n = if self.chance(0.2) { 60 } else { 1 + self.below(8) };
        self.frames(n);
        if self.chance(0.25) {
            let to = self.target();
            self.note(format!("drag to {to:?}"));
            for i in 1..=6 {
                self.event(Event::Move(p.lerp(to, i as f32 / 6.0)));
                self.frames(1);
            }
        }
        if self.chance(0.1) {
            // Something happens while the button is down.
            self.happen();
            self.frames(20);
        }
        self.event(Event::Up(Button::Primary));
        self.frames(1);
        if self.chance(0.1) {
            self.event(Event::Down(Button::Primary));
            self.event(Event::Up(Button::Primary));
            self.note("a second click");
        }
        if self.chance(0.05) {
            self.event(Event::Down(Button::Secondary));
            self.note("the other button");
        }
    }

    fn names_at(&self, p: Vec2) -> String {
        let t = self.b.h.ui.access_tree("");
        let k = self.b.h.ui.scale as f64;
        let inside = |r: accesskit::Rect| r.x0 <= p.x as f64 * k && p.x as f64 * k <= r.x1 && r.y0 <= p.y as f64 * k && p.y as f64 * k <= r.y1;
        let names: Vec<&str> = t.nodes.iter().filter(|n| n.1.bounds().is_some_and(inside)).filter_map(|n| n.1.label()).collect();
        names.into_iter().rev().take(3).collect::<Vec<_>>().join(" < ")
    }

    fn key(&mut self) {
        use NamedKey::*;
        const NAMED: [NamedKey; 16] = [Tab, Tab, Tab, Enter, Enter, Space, Escape, Escape, ArrowUp, ArrowDown, ArrowLeft, ArrowRight, Home, End, Backspace, Delete];
        const CHARS: [char; 24] = ['m', 'h', 's', 'c', 'r', 'p', 'f', 'i', '/', '?', '1', '2', '3', '4', '5', '9', ',', '+', '-', '0', '[', ']', 'a', 'ß'];
        let k = if self.chance(0.6) { let i = self.below(16); KeyPress::named(NAMED[i]) } else { let i = self.below(24); KeyPress::typed(CHARS[i]) };
        let mods = match self.below(8) {
            0 => Mods { logo: cfg!(target_os = "macos"), ctrl: !cfg!(target_os = "macos"), ..Default::default() },
            1 => Mods { shift: true, ..Default::default() },
            2 => Mods { alt: true, ..Default::default() },
            _ => Mods::default(),
        };
        let k = k.with(mods);
        self.note(format!("key {:?} {:?}", k.key, k.mods));
        self.event(Event::Key(k.clone()));
        if self.chance(0.1) {
            for _ in 0..5 {
                self.frames(4);
                self.event(Event::Key(KeyPress { repeat: true, ..k.clone() }));
            }
        }
        let n = if self.chance(0.1) { 80 } else { self.below(4) };
        self.frames(n);
        if self.chance(0.95) {
            self.event(Event::KeyUp(k));
        } else {
            self.note("it stays down");
        }
        self.frames(1);
    }

    fn write(&mut self) {
        let what = ["warm", "Ünïcode 🙂 ok", "a", "   ", "x\u{301}y", "long long long long long long long long long long long name that never ends"][self.below(6)];
        self.note(format!("types {what:?}"));
        for c in what.chars() {
            let k = if c == ' ' { KeyPress::named(NamedKey::Space) } else { KeyPress::typed(c) };
            self.event(Event::Key(k.clone()));
            self.event(Event::KeyUp(k));
            if self.chance(0.4) {
                self.frames(1);
            }
        }
    }

    /// What a screen reader can do.
    fn assist(&mut self) {
        use accesskit::{Action, ActionData, ActionRequest, TreeId};
        let nodes = self.b.h.ui.access_tree("").nodes;
        let i = self.below(nodes.len());
        let (id, node) = &nodes[i];
        let (action, data) = match self.below(6) {
            0 | 1 => (Action::Click, None),
            2 => (Action::Focus, None),
            3 => (Action::Increment, None),
            4 => (Action::SetValue, Some(ActionData::NumericValue([f64::NAN, 1e9, -3.0, 0.4][self.below(4)]))),
            _ => (Action::ScrollIntoView, None),
        };
        self.note(format!("screen reader: {action:?} {data:?} {:?}", node.label()));
        self.event(Event::Access(ActionRequest { action, target_tree: TreeId::ROOT, target_node: *id, data }));
    }

    fn drop(&mut self) {
        let n = 1 + self.below(3);
        let files: Vec<PathBuf> = (0..n).map(|_| self.any_file()).collect();
        let p = self.target();
        self.note(format!("{n} files over {p:?}"));
        self.event(Event::Move(p));
        self.event(Event::FilesOver(files.clone()));
        let n = self.below(50);
        self.frames(n);
        if self.chance(0.7) {
            self.note("dropped");
            files.into_iter().for_each(|f| self.event(Event::FileDrop(f)));
        } else {
            self.event(Event::FilesGone);
        }
    }

    // ---- what happens to them ---------------------------------------------------------------------

    fn happen(&mut self) {
        let s = self.b.state();
        let any = |i: usize| s.library.voices.get(i).map(|v| v.info.id.clone());
        match self.below(24) {
            0 => {
                self.late = 5 + self.below(150);
                self.note(format!("the core is late: {} pictures", self.late));
            }
            1 | 2 => {
                let (uid, d) = [(MIC, Direction::Input), (PHONES, Direction::Output), (VIRTUAL_SINK_UID, Direction::Output)][self.below(3)];
                if self.chance(0.4) {
                    self.b.sim.unplug(uid);
                    self.note(format!("{uid} is gone"));
                } else {
                    let mut x = SimDevice::new(uid, d, 48_000.0);
                    x.info.hidden = uid == VIRTUAL_SINK_UID;
                    self.b.sim.plug(x);
                    self.note(format!("{uid} is there"));
                }
            }
            3 => {
                let d = [PHONES, SPEAKERS][self.below(2)];
                self.b.sim.set_default(Direction::Output, d);
                self.note(format!("default output {d}"));
            }
            4 => {
                self.b.sim.crash_service();
                self.note("the system's audio crashes");
            }
            5 => {
                let on = self.chance(0.4);
                self.b.knobs.fail.store(on, Relaxed);
                self.note(format!("engines fail: {on}"));
            }
            6 => {
                self.b.knobs.panic.store(true, Relaxed);
                self.note("the engine panics");
            }
            7 => {
                let p = [Permission::Granted, Permission::Denied, Permission::NotAsked, Permission::Unknown][self.below(4)];
                self.b.platform.answer.set(p);
                self.send(Command::Tell(Fact::Microphone(p)));
            }
            8 | 9 => {
                let step = [InstallStep::Started, InstallStep::Cancelled, InstallStep::Failed("The installer stopped.".into()), InstallStep::Finished, InstallStep::NeedsRestart][self.below(5)].clone();
                *self.b.platform.install.borrow_mut() = step.clone();
                self.send(Command::Tell(Fact::Install(step)));
            }
            10 => {
                let on = self.chance(0.5);
                self.send(Command::Tell(Fact::Heard(on)));
                self.b.platform.out.event(News::Listeners(if on { vec!["Discord".into()] } else { Vec::new() }));
            }
            11 => {
                let e = [News::Failed("The page could not be opened.".into()), News::Step(Step::YourTurn), News::DefaultsMoved { speakers: Some("Desk".into()), microphone: None }][self.below(3)].clone();
                self.note(format!("{e:?}"));
                self.b.platform.out.event(e);
            }
            12 => {
                let calm = self.chance(0.3);
                self.note(format!("reduced motion: {calm}"));
                self.b.platform.out.event(News::Look(Look { reduced_motion: calm, accent: None }));
            }
            13 => {
                let f = self.any_file();
                self.note("a file is opened with the app");
                self.b.platform.out.event(News::Open(vec![f]));
            }
            14 | 15 => {
                let (w, h) = if self.chance(0.04) { SIZES[5] } else { SIZES[self.below(5)] };
                self.note(format!("{w} by {h}"));
                self.b.h.ui.size = vec2(w, h);
            }
            16 => {
                self.b.h.ui.scale = [1.0, 1.25, 1.5, 2.0][self.below(4)];
                self.note(format!("scale {}", self.b.h.ui.scale));
            }
            17 => {
                self.note("another window is in front");
                self.b.shell.view.stage.let_go(&self.b.core);
                self.event(Event::WindowFocus(false));
                let n = self.below(40);
                self.frames(n);
                self.event(Event::WindowFocus(true));
            }
            18 => {
                let c = [Command::Power(true), Command::Power(true), Command::Power(false), Command::Mute(true), Command::Mute(false), Command::SpeakAsMe(true), Command::SpeakAsMe(false), Command::EnableHotkeys(true)][self.below(8)].clone();
                self.send(c)
            }
            19 => {
                let i = self.below(12);
                if let Some(v) = any(i) {
                    self.send(Command::Choose(v))
                }
            }
            20 => {
                let a = [HotAction::SpeakAsMe, HotAction::Mute, HotAction::Power, HotAction::HearMyself, HotAction::SaveLast30][self.below(5)];
                let pressed = self.chance(0.5);
                self.send(Command::Hotkey { action: a, pressed })
            }
            21 => {
                let f = if self.chance(0.7) { self.any_file() } else { self.dir.path().to_path_buf() };
                self.b.platform.files.borrow_mut().push(f);
                self.note("the next panel gives a file");
            }
            22 => {
                if let Some(v) = s.library.voices.iter().rfind(|v| v.info.kind != vc_voice::Kind::Human) {
                    self.send(Command::DeleteVoice(v.info.id.clone()))
                } else if let (Some(a), Some(b)) = (any(1), any(5)) {
                    self.send(Command::Blend { parts: vec![(a, 0.5), (b, 0.5)], name: "Mix".into() })
                }
            }
            _ => {
                if let Some(t) = s.takes.first() {
                    let c = [Command::DeleteTake(t.id.clone()), Command::Play(t.id.clone(), Side::Original), Command::DeleteVersion(t.id.clone(), 0)][self.below(3)].clone();
                    self.send(c)
                } else {
                    self.send(Command::AddTake(self.files[3].clone()))
                }
            }
        }
        self.touched = self.b.h.time;
    }

    /// The button is held, whatever happens in between, and let go. After that nobody hears the real voice.
    fn speak_as_me(&mut self) {
        if self.chance(0.6) {
            // Without this it is hardly ever possible.
            let Some(v) = self.b.state().library.voices.get(1).map(|v| v.info.id.clone()) else { return };
            for c in [Command::FinishFirstRun, Command::Tell(Fact::Microphone(Permission::Granted)), Command::StopReading, Command::Choose(v), Command::SpeakAsMe(false), Command::Mute(false), Command::Power(true)] {
                self.send(c)
            }
            for _ in 0..3 {
                self.event(Event::Key(KeyPress::named(NamedKey::Escape)));
                self.event(Event::KeyUp(KeyPress::named(NamedKey::Escape)));
                self.frames(50);
            }
            self.b.shell.view.go(Place::Voices);
            self.frames(130);
        }
        let s = self.b.state();
        let Some(r) = self.b.h.ui.find("Speak as me").filter(|r| r.w > 1.0) else { return };
        if s.live.as_me || !s.live.on || self.b.h.ui.hit_rects().any(|h| h.2) {
            return;
        }
        let held = s.hotkeys.enabled;
        self.seen[0] += 1;
        self.note("holds \"Speak as me\"");
        self.event(Event::Move(r.center()));
        self.event(Event::Down(Button::Primary));
        self.frames(50);
        let mark = self.log.len();
        match self.below(4) {
            0 => self.happen(),
            1 => self.key(),
            2 => self.late = 10 + self.below(60),
            _ => {}
        }
        self.frames(20);
        self.event(Event::Up(Button::Primary));
        self.note("lets go");
        let others = self.log[mark..].iter().any(|l| l.contains("SpeakAsMe(true)") || l.contains("action: SpeakAsMe"));
        let n = self.late + 40;
        self.frames(n);
        assert!(!self.b.state().live.as_me || held || others, "nobody holds the button, and others hear the real voice");
    }

    fn act(&mut self) {
        match self.below(100) {
            0..=44 => self.press(),
            45..=64 => self.key(),
            65..=69 => self.write(),
            70..=73 => self.drop(),
            74..=77 => {
                let p = self.target();
                self.event(Event::Move(p));
                let y = (self.rng.uniform() as f32 - 0.4) * 12.0;
                self.event(Event::Wheel(vec2(0.0, y)));
            }
            78..=81 => self.assist(),
            82..=86 => self.speak_as_me(),
            _ => self.happen(),
        }
        let n = match self.below(12) {
            0 => 150,
            1..=3 => 40,
            _ => self.below(12),
        };
        self.frames(n);
    }

    /// Hands off. Everything comes to rest, and every place can be reached and used.
    fn finish(&mut self) {
        self.note("the end");
        self.late = 0;
        self.b.knobs.fail.store(false, Relaxed);
        self.b.h.ui.size = vec2(1180.0, 760.0);
        self.b.h.ui.scale = 1.0;
        for e in [Event::Up(Button::Primary), Event::FilesGone, Event::WindowFocus(false), Event::WindowFocus(true), Event::Leave] {
            self.event(e)
        }
        use Command::*;
        for c in [Tell(Fact::Microphone(Permission::Granted)), Tell(Fact::Install(InstallStep::Finished)), EnableHotkeys(false), Power(false), Mute(false), HearMyself { on: false, anyway: false }, Record(false), StopReading, CloneCancel, Pause, Loop(false), StopSounds, CheckMicrophone(false), FinishFirstRun] {
            self.send(c)
        }
        for _ in 0..8 {
            self.event(Event::Key(KeyPress::named(NamedKey::Escape)));
            self.event(Event::KeyUp(KeyPress::named(NamedKey::Escape)));
            self.frames(70);
        }
        self.note(format!("after Escape: covered {}, focus {:?}", self.b.h.ui.covered(), self.b.h.ui.focused()));
        for _ in 0..2000 {
            if self.b.manual.jobs() == 0 {
                break;
            }
            self.frame();
        }
        assert_eq!(self.b.manual.jobs(), 0, "jobs never end");
        // A welcome that has waited for the microphone goes live as soon as it is there.
        self.send(Power(false));
        for (i, p) in Place::ALL.into_iter().enumerate() {
            let k = KeyPress::typed(char::from(b'1' + i as u8)).with(Mods { logo: cfg!(target_os = "macos"), ctrl: !cfg!(target_os = "macos"), ..Default::default() });
            self.event(Event::Key(k.clone()));
            self.event(Event::KeyUp(k));
            self.frames(200);
            assert_eq!(self.b.shell.view.place, p, "a key leads to every place. In front: {:?}", self.b.names());
            // A question that was open here when something led away is still there. Its key closes it.
            if self.b.h.ui.covered() {
                self.event(Event::Key(KeyPress::named(NamedKey::Escape)));
                self.event(Event::KeyUp(KeyPress::named(NamedKey::Escape)));
                self.frames(70);
                assert!(!self.b.h.ui.covered(), "Escape does not close what is open in {p:?}: {:?}", self.b.names());
            }
            let mut quiet = 0;
            for _ in 0..2400 {
                quiet = if self.frame() { 0 } else { quiet + 1 };
                if quiet > 10 {
                    break;
                }
            }
            assert!(quiet > 10, "{p:?} never comes to rest: {:?} {:?}", self.b.state().player, self.b.names());
        }
        self.b.manual.quit();
    }
}

fn play(seed: u64) -> Result<[usize; 2], String> {
    let mut f = std::panic::catch_unwind(|| Fuzz::new(seed)).map_err(|_| format!("seed {seed}: it does not even start"))?;
    let mut result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (0..120).for_each(|_| f.act())));
    if result.is_ok() {
        result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f.finish()));
    }
    let log = &f.log;
    let seen = f.seen;
    result.map(|()| seen).map_err(|e| {
        let why = e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
        let n = std::env::var("UI_LOG").map_or(30, |n| n.parse().unwrap());
        format!("seed {seed}: {why}\n  {}", log[log.len().saturating_sub(n)..].join("\n  "))
    })
}

#[test]
fn random_use_never_breaks_the_window() {
    let range = std::env::var("UI_FUZZ").unwrap_or("0..6".into());
    let (a, b) = range.split_once("..").expect("UI_FUZZ=from..to");
    let seeds: Vec<u64> = (a.parse().unwrap()..b.parse().unwrap()).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let bad = Mutex::new(Vec::new());
    std::thread::scope(|t| {
        for _ in 0..3 {
            t.spawn(|| {
                while let Some(seed) = seeds.get(next.fetch_add(1, Relaxed)) {
                    let start = std::time::Instant::now();
                    let r = play(*seed);
                    let what = r.as_ref().map_or("FAILED".into(), |[held, front]| format!("fine, {held} times the real voice, {front} presses with something in front"));
                    println!("seed {seed}: {what}, {:.1} s", start.elapsed().as_secs_f32());
                    if let Err(e) = r {
                        bad.lock().unwrap().push(e)
                    }
                }
            });
        }
    });
    let bad = bad.into_inner().unwrap();
    bad.iter().for_each(|b| println!("{b}\n"));
    assert!(bad.is_empty(), "{} of {} seeds failed: {:?}", bad.len(), seeds.len(), bad.iter().map(|b| b.lines().next().unwrap_or("")).collect::<Vec<_>>());
}

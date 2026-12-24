//! The first start: one line read aloud comes back in six voices, and one of them is picked. Then the
//! app is there, with that voice on its stage, and beside it the way into calls, games and files.
//!
//! Your own voice is a pearl without colour. It splits into the six voices as light does in a prism,
//! deep ones red, high ones violet. The pearl stays: holding it plays the original.
//!
//! The first three steps cover the window. From [`Step::Yours`] on the picked form is the one on the real
//! stage, and the welcome fills the place where the cards will be. See [`crate::shell`].

use super::{
    Cx, Dialog, Place,
    flow::{self, Form, pearl},
    guide::{Guide, point},
    stage::loudness,
};
use crate::{
    art::Art,
    platform::{Page, Pick},
    widgets::{coaching, swap_text, trouble, unread, words_lit},
    words,
};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};
use vc_core::{
    Command, Notice, Part, Problem, State,
    coach::Hint,
    state::{Light, MicSetup, Progress as Work, Side, Take, TakeId, Version},
};
use vc_ui::{
    input::{Cursor, NamedKey as K},
    prelude::*,
    voice::Look,
};
use vc_voice::VoiceId;

/// How close the forms have to come to reach for each other, pixels: apart, and inside the pearl.
const PULL: f32 = 34.0;
const INSIDE: f32 = 78.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Step {
    #[default]
    Hello,
    /// The line is on the screen, or what is in the way of reading it.
    Read,
    /// Six voices say it.
    Six,
    /// One was picked. What now?
    Yours,
    /// Adding the virtual microphone.
    Offer,
    /// Picking it in other apps.
    Guide,
}

struct One {
    voice: VoiceId,
    form: Form,
    heard: bool,
}

/// Fills the whole window while [`State::first_run`] is true.
#[derive(Default)]
pub struct Welcome {
    step: Step,
    you: Option<Form>,
    /// Deep to high.
    six: Vec<One>,
    line: String,
    /// How much of it was read, 0..1.
    progress: f32,
    /// The recording that was there before this one.
    before: Option<TakeId>,
    take: Option<TakeId>,
    /// The voice that speaks, or will as soon as it can.
    current: usize,
    /// Every voice has its turn until the user takes over.
    tour: bool,
    /// The next one speaks as soon as it is ready.
    turn: bool,
    playing: bool,
    /// The original is heard as long as this is true.
    own: bool,
    picked: Option<VoiceId>,
    /// The same, for the words that are still leaving.
    taken: Option<VoiceId>,
    /// The pointer is on the button that starts it all.
    wanting: bool,
    guide: Guide,
    /// What the user picked in a file panel, which answers on another thread.
    package: Arc<Mutex<Option<PathBuf>>>,
}

fn lock(x: &Mutex<Option<PathBuf>>) -> std::sync::MutexGuard<'_, Option<PathBuf>> {
    x.lock().unwrap_or_else(|e| e.into_inner())
}

/// Where a form was when the stage takes it over.
pub struct Handover {
    pub voice: VoiceId,
    pub look: Look,
    pub center: Vec2,
    pub radius: f32,
}

impl Welcome {
    /// Whether nothing else of the app is to be seen.
    pub fn covers(&self) -> bool {
        self.step < Step::Yours || self.picked.is_some()
    }
    pub fn step(&self) -> Step {
        self.step
    }
    /// The voices from left to right, for tests.
    pub fn six(&self) -> Vec<VoiceId> {
        self.six.iter().map(|o| o.voice.clone()).collect()
    }
    pub fn current(&self) -> Option<&VoiceId> {
        self.six.get(self.current).map(|o| &o.voice)
    }

    /// The picked form, once the core has made it the current voice.
    pub fn hand_over(&mut self, s: &State) -> Option<Handover> {
        let picked = self.picked.take_if(|v| s.sound.as_ref().is_some_and(|x| x.voice == *v))?;
        let i = self.six.iter().position(|o| o.voice == picked)?;
        let f = self.six.remove(i).form;
        Some(Handover { voice: picked, look: f.look(), center: f.center(), radius: f.radius() })
    }

    /// Also when skipped: nothing goes on behind it.
    fn finish(&mut self, cx: &Cx) {
        (self.tour, self.turn) = (false, false);
        if cx.state.reading.is_some() {
            cx.send(Command::StopReading)
        }
        cx.send(Command::Pause);
        cx.send(Command::FinishFirstRun);
    }

    fn read(&mut self, cx: &Cx) {
        for n in cx.state.notices.iter().filter(|n| matches!(n.problem, Problem::RecordingFailed(_))) {
            cx.send(Command::Dismiss(n.id))
        }
        self.before = cx.state.library.sample.clone();
        (self.step, self.take, self.line, self.progress) = (Step::Read, None, String::new(), 0.0);
        (self.own, self.playing) = (false, false);
        // Asks only if the question was never answered.
        cx.platform.ask_microphone();
        cx.send(Command::ReadLine);
    }

    fn version<'a>(&self, s: &'a State, i: usize) -> Option<(usize, &'a Version)> {
        let voice = &self.six.get(i)?.voice;
        self.recording(s)?.versions.iter().enumerate().find(|(_, v)| v.sound.voice == *voice)
    }
    fn recording<'a>(&self, s: &'a State) -> Option<&'a Arc<Take>> {
        let id = self.take.as_ref()?;
        s.takes.iter().find(|t| t.id == *id)
    }
    fn ready(&self, s: &State, i: usize) -> bool {
        self.version(s, i).is_some_and(|(_, v)| v.progress == Work::Done)
    }

    fn play(&mut self, cx: &Cx, i: usize) {
        let (Some(take), Some((n, _))) = (&self.take, self.version(cx.state, i)) else { return };
        cx.send(Command::Play(take.clone(), Side::Version(n)));
        (self.current, self.playing) = (i, false);
        self.six[i].heard = true;
    }
    /// The user points at a voice.
    fn choose(&mut self, cx: &Cx, i: usize) {
        (self.tour, self.turn) = (false, false);
        self.play(cx, i)
    }

    fn pick(&mut self, cx: &Cx) {
        let Some(o) = self.six.get(self.current) else { return };
        cx.send(Command::Pause);
        cx.send(Command::Choose(o.voice.clone()));
        self.taken = Some(o.voice.clone());
        (self.picked, self.step) = (Some(o.voice.clone()), Step::Yours);
    }

    /// What has happened since the last picture: the line was read, a voice is ready, a voice has finished.
    fn follow(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let s = cx.state;
        if self.six.is_empty() && !s.library.starters.is_empty() {
            self.cast(ui, cx.art, s.library.starters.to_vec(), ui.size * 0.5);
        }
        if let Some(r) = &s.reading {
            self.line.clone_from(&r.line);
            self.progress = r.progress
        }
        if self.step == Step::Read && s.library.sample != self.before && s.reading.is_none() {
            self.take = s.library.sample.clone();
            if let Some(t) = self.recording(s).cloned() {
                let from = self.you.as_ref().map_or(ui.size * 0.5, Form::center);
                self.cast(ui, cx.art, t.versions.iter().map(|v| v.sound.voice.clone()).collect(), from);
                (self.step, self.tour, self.turn) = (Step::Six, true, true);
            }
        }
        if self.step != Step::Six {
            return;
        }
        let ended = self.playing && !s.player.playing && !self.own;
        self.playing = s.player.playing && s.player.take == self.take;
        self.turn |= ended && self.tour;
        if self.turn {
            // The closest voice begins; then it goes on towards the high ones and around.
            let n = self.six.len();
            let first = !self.six.iter().any(|o| o.heard);
            let failed = self.version(s, self.current).is_some_and(|(_, v)| matches!(v.progress, Work::Failed(_)));
            let some = if first && !failed { 1 } else { n };
            let next = (0..some).map(|k| (self.current + k + !first as usize) % n).find(|&i| !self.six[i].heard && self.ready(s, i));
            if let Some(i) = next {
                self.turn = false;
                self.play(cx, i)
            } else if self.six.iter().all(|o| o.heard) {
                (self.tour, self.turn) = (false, false)
            }
        }
    }

    /// Gives the six forms their voices, deep to high. The first in the list is the closest to the user.
    fn cast(&mut self, ui: &Ui, art: &Art, mut voices: Vec<VoiceId>, from: Vec2) {
        voices.truncate(6);
        let closest = voices.first().cloned();
        let hz = |v: &VoiceId| art.voice(v).map_or(0.0, |v| v.info.pitch.median);
        voices.sort_by(|a, b| hz(a).total_cmp(&hz(b)));
        self.current = closest.and_then(|v| voices.iter().position(|x| *x == v)).unwrap_or(0);
        self.six.truncate(voices.len());
        for (i, voice) in voices.into_iter().enumerate() {
            let look = art.form(&voice).map(|f| f.look).unwrap_or_default();
            match self.six.get_mut(i) {
                Some(o) => {
                    (o.voice, o.heard) = (voice, false);
                    o.form.become_(&look);
                    o.form.stir(ui.time);
                }
                None => self.six.push(One { voice, form: Form::new(&look, from, 10.0), heard: false }),
            }
        }
    }
}

/// Where voice `i` of `n` waits inside the pearl.
fn within(i: usize, n: usize, r: f32) -> Vec2 {
    let a = std::f32::consts::TAU * (i as f32 + 0.5) / n.max(1) as f32 + std::f32::consts::PI;
    vec2(a.cos(), a.sin()) * r
}

/// Before anybody has spoken every voice is possible: all colours are in there.
fn spectrum(i: usize, n: usize) -> Look {
    let hz = 84.0 * 3.2f32.powf((i as f32 + 0.5) / n.max(1) as f32);
    vc_ui::voice::look(&vc_ui::voice::Traits { hz, breath: 0.2, grit: 0.0, bright: 0.6 }, i as u32 + 3, 0.0)
}

/// How loud the recording is at `x`, 0..1, for the eye.
pub fn loud_at(t: &Take, x: f32) -> f32 {
    let top = t.overview.iter().fold(0.05f32, |m, v| m.max(*v));
    let i = (x * t.overview.len() as f32) as usize;
    t.overview.get(i).map_or(0.0, |v| (v / top).powf(0.8))
}

// ---- the first three steps ------------------------------------------------------------------------

impl Welcome {
    /// Everything before a voice is picked, over the whole window. `k` is 1 while it covers all.
    pub fn cover(&mut self, ui: &mut Ui, cx: &mut Cx, k: f32) {
        self.follow(ui, cx);
        self.keys(ui, cx);
        let (s, size) = (cx.state, ui.size);
        let own = self.step == Step::Six && self.own;

        // The light of the window: none, until a voice speaks.
        let base = pearl(self.six.get(self.current).map_or_else(Look::default, |o| o.form.look()));
        let lit = self.step >= Step::Six && !own;
        let look = self.six.get(self.current).filter(|_| lit).and_then(|o| cx.art.form(&o.voice)).map_or(base, |f| f.look);
        let look = Look::unpack(&ui.springs(Id::new("welcome-look"), look.pack(), look.pack(), Motion::new(0.6, 1.0).eps(0.0008)));
        if self.covers() {
            ui.theme = flow::theme(&look)
        }

        self.places(ui, cx, own);
        let lamp = match self.six.get(self.current) {
            Some(o) if lit => &o.form,
            _ => self.you.as_ref().expect("made above"),
        };
        let (at, mut pose) = ([lamp.center().x, lamp.center().y, lamp.radius().max(size.y * 0.13)], lamp.blob().pose);
        let [x, y, r] = ui.springs(Id::new("welcome-lamp"), at, at, Motion::new(0.8, 1.0).px());
        pose.live = 0.4;
        let art = cx.art.shaders;
        let pull = ui.spring(Id::new("welcome-pull"), if self.step < Step::Six { INSIDE } else { PULL }, Motion::new(0.5, 1.0).px());
        let el = El::col().key("welcome").cover().opacity(k).sense(if self.covers() { Sense::CLICK } else { Sense::NONE });
        ui.with(el.paint(move |p, area| art.paint_room(p, area, &look, &pose, vec2(x, y), r)), |ui| {
            let you = self.you.iter().map(Form::blob);
            flow::paint(ui, "forms", art, you.chain(self.six.iter().map(|o| o.form.blob())).collect(), pull);
            // Words first, so that the way out at the top is never covered.
            self.hello(ui, cx);
            self.reading(ui, cx, s);
            self.voices(ui, cx, s);
            self.top(ui, cx);
        });
    }

    /// Where every form belongs in this step, and one frame towards it.
    fn places(&mut self, ui: &mut Ui, cx: &Cx, own: bool) {
        let (s, w, h) = (cx.state, ui.size.x, ui.size.y);
        let mic = if s.reading.is_some() { loudness(cx.core.meters().mic().level_db) } else { 0.0 };
        let wanting = ui.ease(Id::new("wanting"), self.wanting, Motion::new(0.7, 0.7));
        let (mut center, mut r) = match self.step {
            // It swells with what is inside, and must not touch the words.
            Step::Hello => (vec2(w * 0.5, h * (0.335 - 0.012 * wanting)), h * (0.205 - 0.016 * wanting)),
            Step::Read => (vec2(w * 0.5, h * if h < 640.0 { 0.27 } else { 0.315 }), h * if h < 640.0 { 0.150 } else { 0.165 }),
            _ => (vec2(w * 0.5 - self.side(w), h - self.foot(h)), if own { 28.0 } else { 23.0 }),
        };
        // The line is read, and it gathers itself.
        if self.step == Step::Read && s.reading.is_none() && !self.line.is_empty() {
            r *= 0.8
        }
        if self.step >= Step::Yours {
            (center, r) = (center + vec2(0.0, 90.0), 10.0)
        }
        let start = vec2(w * 0.5, h * 0.42);
        let first = self.you.is_none();
        let you = self.you.get_or_insert_with(|| {
            let l = pearl(vc_ui::voice::look(&vc_ui::voice::Traits { hz: 165.0, breath: 0.25, grit: 0.0, bright: 0.7 }, 20, 0.0));
            Form::new(&l, start, h * 0.16).arriving()
        });
        if first {
            you.stir(ui.time)
        }
        you.go(center, r);
        you.show(self.step < Step::Yours);
        you.at.motion = Motion::new(0.85, 0.76).px();
        let speaks = self.playing && self.step == Step::Six;
        let at = cx.core.meters().position();
        let loud = self.take.as_ref().and_then(|id| s.takes.iter().find(|t| t.id == *id)).map_or(0.0, |t| loud_at(t, at));
        if speaks {
            ui.animate()
        } else if s.reading.is_some() {
            ui.wake_in(1.0 / 15.0)
        }
        you.step(ui, if self.step == Step::Six { if speaks && own { loud } else { 0.0 } } else { mic });
        let (c, r, level) = (you.center(), you.radius(), you.level());

        let n = self.six.len();
        let ready: Vec<bool> = (0..n).map(|i| self.ready(s, i)).collect();
        for (i, o) in self.six.iter_mut().enumerate() {
            let look = cx.art.form(&o.voice).map(|f| f.look).unwrap_or_default();
            match self.step {
                Step::Hello | Step::Read => {
                    // They wait inside, and come closer to the skin when somebody speaks, or is about to.
                    let out = 0.33 + 0.40 * level + 0.30 * wanting;
                    o.form.go(c + within(i, n, r * out), r * (0.50 + 0.04 * wanting));
                    o.form.at.motion = Motion::new(0.30, 0.7).px();
                }
                Step::Six => {
                    let (at, r) = arc(i, n, self.current, w, h);
                    o.form.go(at, r);
                    // The outer ones have farther to go.
                    let far = (i as f32 * 2.0 - n as f32 + 1.0).abs() as usize / 2;
                    o.form.at.motion = Motion::new(0.78, 0.70).px().stagger(far);
                }
                // The others make room for the one that was picked.
                _ => {
                    let side = if i < self.current { -1.0 } else { 1.0 };
                    let gone = Some(&o.voice) != self.picked.as_ref();
                    if gone {
                        o.form.go(o.form.center() + vec2(side * 140.0, 60.0), o.form.radius() * 0.5);
                        o.form.show(false)
                    }
                }
            }
            let look = match self.step {
                Step::Hello | Step::Read => spectrum(i, n),
                Step::Six if own => pearl(look),
                Step::Six if !ready[i] => flow::asleep(look),
                _ => look,
            };
            o.form.become_(&look);
            o.form.step(ui, if speaks && !own && i == self.current { loud } else { 0.0 });
        }
        self.six.retain(|o| !o.form.is_gone());
    }

    /// How far the pearl is from the middle, and the lowest row from the floor.
    fn side(&self, w: f32) -> f32 {
        if w < 1000.0 { 262.0 } else { 300.0 }
    }
    fn foot(&self, h: f32) -> f32 {
        if h < 640.0 { 54.0 } else { 88.0 }
    }

    fn keys(&mut self, ui: &mut Ui, cx: &mut Cx) {
        if !self.covers() {
            return;
        }
        let enter = ui.shortcut(|k| k.is(K::Enter) && !k.repeat);
        let back = ui.shortcut(|k| k.is(K::Escape));
        match self.step {
            Step::Hello if enter => self.read(cx),
            Step::Read if back => self.back(cx),
            Step::Six => {
                let n = self.six.len();
                let focused = (0..n).find(|&i| ui.focused() == Some(form_id(i)));
                if enter {
                    match focused.filter(|i| *i != self.current) {
                        Some(i) => self.choose(cx, i),
                        None => return self.pick(cx),
                    }
                }
                let left = ui.shortcut(|k| k.is(K::ArrowLeft));
                let right = ui.shortcut(|k| k.is(K::ArrowRight));
                let to = (self.current + right as usize).saturating_sub(left as usize).min(n.saturating_sub(1));
                if to != self.current {
                    if focused.is_some() {
                        ui.set_focus(Some(form_id(to)))
                    }
                    self.choose(cx, to)
                }
                // As long as the key, or the pearl, is down.
                ui.shortcut(|k| k.is(K::Space));
                let held = ui.holds_key(K::Space) || ui.response(pearl_id()).pressed;
                if held != self.own
                    && let Some(take) = self.take.clone()
                {
                    self.own = held;
                    let side = self.version(cx.state, self.current).filter(|_| !held).map_or(Side::Original, |(i, _)| Side::Version(i));
                    cx.send(Command::Play(take, side))
                }
            }
            _ => {}
        }
    }

    fn back(&mut self, cx: &Cx) {
        cx.send(Command::StopReading);
        (self.step, self.wanting) = (Step::Hello, false);
    }

    /// Skipping always works, and always the same way.
    fn top(&mut self, ui: &mut Ui, cx: &Cx) {
        let strip = El::row().key("welcome-top").at(0.0, 0.0).size(ui.size.x, crate::shell::top_line(ui)).sense(Sense::WINDOW);
        ui.with(strip.pads([0.0, ui.chrome.trailing + 14.0, 0.0, 0.0]), |ui| {
            ui.add(El::spacer());
            if self.covers() && Button::new("Skip").kind(Kind::Plain).height(34.0).show(ui).clicked() {
                self.finish(cx)
            }
        });
    }

    fn hello(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let (w, h) = (ui.size.x, ui.size.y);
        let small = h < 640.0;
        // The first words arrive after the pearl.
        let now = ui.time;
        let since = now - ui.state(Id::new("welcome-start"), || now, |_, start| *start);
        if since < 0.25 {
            ui.wake_in(0.26 - since)
        }
        let shown = self.step == Step::Hello && since >= 0.25;
        let mut go = false;
        block(ui, "hello", shown, h * if small { 0.595 } else { 0.60 }, |ui| {
            let t = ui.theme;
            let title = "Hear yourself as someone else";
            let hero = TextStyle { size: if small { 50.0 } else { 66.0 }, ..type_::HERO };
            let fit = ((w - 80.0) / ui.measure(title, &hero).x.max(1.0)).min(1.0);
            ui.add(El::text(title, TextStyle { size: hero.size * fit, ..hero }).access(Role::Heading, title));
            ui.add(El::text("Read one line aloud. Six voices say it back.", type_::BODY.weight(460.0)).color(t.soft));
            ui.with(El::row().pads([if small { 10.0 } else { 18.0 }, 0.0, 0.0, 0.0]), |ui| {
                let r = Button::new("Read a line").icon(icon::MIC).primary().height(48.0).show(ui);
                self.wanting = r.hovered || r.focus_visible;
                go = r.clicked();
            });
            ui.add(El::text("The recording stays on this computer.", type_::SMALL).color(t.soft));
        });
        if go {
            self.read(cx)
        }
    }

    fn reading(&mut self, ui: &mut Ui, cx: &mut Cx, s: &State) {
        let (w, h) = (ui.size.x, ui.size.y);
        let small = h < 640.0;
        let shown = self.step == Step::Read;
        let failed = s.notices.iter().find(|n| matches!(n.problem, Problem::RecordingFailed(_))).filter(|_| s.reading.is_none());
        let stop = s.notices.iter().find(|n| in_the_way(n));
        let progress = s.reading.as_ref().map_or(1.0, |r| r.progress);
        // It stays lit while it leaves.
        let read = ui.spring(Id::new("welcome-read"), if self.step == Step::Hello { 0.0 } else { progress }, Motion::new(0.35, 1.0).eps(0.0005));
        let (mut again, mut back) = (false, false);
        block(ui, "reading", shown, h * if small { 0.475 } else { 0.545 }, |ui| {
            let t = ui.theme;
            if let Some(n) = failed {
                // Nobody spoke, or the recording could not be written.
                let heard_nothing = self.progress < 0.3;
                let title = if heard_nothing { "We did not hear you" } else { "That did not work" };
                ui.add(El::text(title, TextStyle { size: if small { 40.0 } else { 52.0 }, ..type_::HERO }).access(Role::Alert, title));
                let why = if heard_nothing { "Read the line aloud at your normal volume. It stops by itself.".into() } else { n.problem.detail() };
                ui.add(El::text(why, type_::BODY.wrap().align(Align::Center)).color(t.soft).max_w(460.0));
                ui.with(El::row().gap(9.0).pads([14.0, 0.0, 0.0, 0.0]), |ui| {
                    back = Button::new("Back").height(44.0).show(ui).clicked();
                    again = Button::new("Try again").icon(icon::MIC).primary().height(44.0).show(ui).clicked();
                });
                return;
            }
            let ask = stop.is_some_and(|n| n.problem == Problem::MicNotAsked);
            let dim = ui.ease(Id::new("welcome-dim"), stop.is_some(), SMOOTH);
            ui.add(El::text(if ask { "First, let the app listen" } else { "Read this aloud" }, type_::LABEL).color(t.soft));
            let style = TextStyle::new(if small { 24.0 } else { 31.0 }).weight(640.0).tracking(-0.3).line_height(1.34);
            ui.with(El::col().w((w - 96.0).min(if small { 640.0 } else { 800.0 })).opacity(1.0 - 0.6 * dim), |ui| words_lit(ui, &self.line, read, style, unread(&t), true));
            ui.with(El::col().key("below").w(440.0).items(AlignItems::CENTER).gap(12.0).pads([10.0, 0.0, 0.0, 0.0]), |ui| match stop {
                Some(n) if ask => {
                    ui.add(El::text("Your computer asks whether this app may use the microphone. Choose Allow.", type_::BODY.wrap().align(Align::Center)).max_w(380.0));
                    if Button::new("Ask again").height(38.0).show(ui).clicked() {
                        cx.fix(n)
                    }
                }
                Some(n) => trouble(ui, cx, n, false),
                None => {
                    let (hint, calm) = match &s.reading {
                        Some(r) if r.hint == Hint::Good && r.progress < 0.02 => ("Start when you like. It stops by itself.", true),
                        Some(r) => coaching(r.hint),
                        None => ("One moment.", true),
                    };
                    swap_text(ui, "coach", hint.into(), type_::BODY.weight(500.0).align(Align::Center), if calm { t.soft } else { t.warn }, 440.0);
                }
            });
        });
        // Far from where the button to begin was: a second click there must not end it.
        if let Some(k) = ui.presence(Id::new("welcome-back"), shown && failed.is_none(), QUICK) {
            let el = El::row().key("way-back").at(w * 0.5 - 60.0, h - self.foot(h) - 17.0).size(120.0, 34.0).centered().opacity(k);
            ui.with(el, |ui| back |= Button::new("Back").kind(Kind::Plain).height(34.0).show(ui).clicked() && shown);
        }
        if back {
            self.back(cx)
        }
        if again {
            self.read(cx)
        }
    }

    /// The six voices in their arch, and everything about the one that speaks.
    fn voices(&mut self, ui: &mut Ui, cx: &mut Cx, s: &State) {
        let here = self.step == Step::Six;
        let (w, h) = (ui.size.x, ui.size.y);
        let small = h < 640.0;
        let Some(k) = ui.presence(Id::new("welcome-six"), here, Motion::new(0.7, 1.0)) else { return };
        let k = ((k - 0.5) / 0.5).clamp(0.0, 1.0);
        let n = self.six.len();
        let mut chosen = None;
        for i in 0..if here { n } else { 0 } {
            let o = &self.six[i];
            let Some(v) = cx.art.voice(&o.voice).cloned() else { continue };
            let (c, r) = (o.form.center(), o.form.radius());
            let id = form_id(i);
            let on = i == self.current;
            let press = ui.response(id);
            let label = words::label_of(s, &o.voice);
            let name = format!("{}{}, {}", label.map_or(String::new(), |l| format!("{l}: ")), v.info.name, v.info.tagline);
            let el = El::row().at(c.x - r, c.y - r).size(2.0 * r, 2.0 * r).radius(r).sense(Sense::CLICK).focusable(Takes::Nothing).ring(5.0).cursor(Cursor::Pointer);
            ui.add_as(id, el.access(Role::RadioButton, name).access_toggled(on));
            if press.clicked() {
                chosen = Some(i)
            }
            // The one that speaks has its name in large letters below.
            let small_name = ui.ease(id.with("name"), !on, SMOOTH) * k;
            let work = self.version(s, i).map(|(_, v)| &v.progress);
            let t = ui.theme;
            let el = El::row().key(("name", i)).at(c.x - 70.0, c.y + r * 1.12 + 7.0).size(140.0, 18.0).centered().gap(6.0).opacity(small_name);
            ui.with(el, |ui| {
                match work {
                    Some(Work::Working(x)) => Progress::new("Getting ready", *x).ring(ui, 13.0),
                    Some(Work::Failed(_)) => _ = ui.add(El::icon(icon::WARNING, 13.0, t.warn)),
                    _ => {}
                }
                ui.add(El::text(label.unwrap_or(&v.info.name).to_string(), type_::LABEL).color(t.soft));
            });
        }
        if let Some(i) = chosen {
            self.choose(cx, i)
        }

        // Its form is on the stage already, but its name leaves from here.
        let taken = self.taken.as_ref().filter(|_| !here);
        let speaks = taken.or(self.six.get(self.current).map(|o| &o.voice)).and_then(|v| cx.art.voice(v)).map(|v| v.info.clone());
        let Some(info) = speaks else { return };
        let work = if taken.is_some() { Some(Work::Done) } else { self.version(s, self.current).map(|(_, v)| v.progress.clone()) };
        let playing = self.playing;
        let at = ui.spring(Id::new("welcome-played"), if playing { cx.core.meters().position() } else { 0.0 }, Motion::new(if playing { 0.10 } else { 0.5 }, 1.0).eps(0.0008));
        let report = self.recording(s).and_then(|t| t.report).map(|r| r.hint);
        let el = El::col().key("about").at(0.0, h * if small { 0.455 } else { 0.485 }).w(w).items(AlignItems::CENTER).gap(if small { 5.0 } else { 9.0 }).opacity(k);
        ui.with(el, |ui| {
            let t = ui.theme;
            let hero = TextStyle { size: if small { 46.0 } else { 64.0 }, ..type_::HERO }.align(Align::Center);
            let (name, line) = match &work {
                _ if self.own => ("You".to_string(), "Your own voice, for comparison.".to_string()),
                Some(Work::Failed(why)) => (info.name.clone(), why.clone()),
                Some(Work::Done) => (info.name.clone(), format!("{}. {}.", words::label_of(s, &info.id).unwrap_or(&info.tagline), words::compared(info.pitch, s.own_pitch))),
                _ if self.six.iter().any(|o| o.heard) => (info.name.clone(), "Getting ready.".into()),
                _ => ("Six voices".into(), "They are learning your line.".into()),
            };
            swap_text(ui, "six-name", name, hero, t.text, 620.0);
            swap_text(ui, "six-line", line, type_::BODY.align(Align::Center), t.soft, 520.0);
            let style = TextStyle::new(if small { 16.0 } else { 21.0 }).weight(600.0).tracking(-0.1).line_height(1.4);
            ui.with(El::col().key("said").w((w - 140.0).min(if small { 560.0 } else { 660.0 })).pads([if small { 2.0 } else { 8.0 }, 0.0, 0.0, 0.0]), |ui| words_lit(ui, &self.line, at, style, unread(&t), true));
            let silent = s.notices.iter().find(|n| matches!(n.problem, Problem::CannotDo(_) | Problem::OutputFailed(_))).map(|n| n.problem.title());
            let advice = match report {
                _ if silent.is_some() => silent.as_deref().unwrap_or_default(),
                Some(Hint::TooQuiet) => "The recording is quiet. Read it again a little louder for a better result.",
                Some(Hint::Clipping) => "The recording was too loud for the microphone. Read it again a little quieter.",
                Some(Hint::Noisy) => "There was noise around you. In a quieter place the voices sound better.",
                _ => "",
            };
            if !advice.is_empty() {
                ui.add(El::text(advice.to_string(), type_::SMALL.wrap().align(Align::Center)).key("advice").color(t.warn).max_w(480.0).access(Role::Status, advice));
            }
        });

        // The lowest row: you, the voice, and once more.
        let (y, side) = (h - self.foot(h), self.side(w));
        let (mut pick, mut again, mut toggle) = (false, false, false);
        let c = vec2(w * 0.5 - side, y);
        let own = pearl_id();
        let el = El::row().at(c.x - 30.0, c.y - 30.0).size(212.0, 60.0).radius(30.0).sense(Sense::CLICK).cursor(Cursor::Pointer).opacity(k).pads([0.0, 0.0, 0.0, 66.0]);
        ui.with_as(own, el.access(Role::Button, "Hold to hear yourself"), |ui| {
            ui.with(El::col().gap(1.0), |ui| {
                let t = ui.theme;
                ui.add(El::text("Hold to hear yourself", type_::LABEL).color(if self.own { t.text } else { t.soft }));
                ui.add(El::text("or hold Space", type_::SMALL).color(t.soft));
            });
        });
        let el = El::row().key("pick").at(w * 0.5 - 130.0, y - 24.0).size(260.0, 48.0).centered().opacity(k);
        ui.with(el, |ui| pick = Button::new(format!("Use {}", info.name)).key("pick").primary().height(48.0).disabled(work != Some(Work::Done)).show(ui).clicked());
        let el = El::row().key("once-more").at(w * 0.5 + 100.0, y - 21.0).size(side - 74.0, 42.0).gap(6.0).opacity(k);
        ui.with(el, |ui| {
            ui.add(El::spacer());
            let (icon, label) = if playing { (icon::PAUSE, "Pause") } else { (icon::PLAY, "Play") };
            toggle = IconButton::new(icon, label).size(42.0).show(ui).clicked();
            again = Button::new("Read again").kind(Kind::Plain).height(38.0).show(ui).clicked();
        });
        if toggle {
            (self.tour, self.turn) = (false, false);
            if playing { cx.send(Command::Pause) } else { self.play(cx, self.current) }
        }
        if again {
            cx.send(Command::Pause);
            self.read(cx)
        }
        if pick {
            self.pick(cx)
        }
    }
}

fn form_id(i: usize) -> Id {
    Id::new("welcome-form").with(i)
}
fn pearl_id() -> Id {
    Id::new("welcome-pearl")
}

/// A place in the arch: the middle ones stand higher, and the one that speaks is larger and pushes the others aside.
fn arc(i: usize, n: usize, current: usize, w: f32, h: f32) -> (Vec2, f32) {
    let step = ((w - 90.0) / 6.1).min(168.0);
    let x = i as f32 - (n as f32 - 1.0) * 0.5;
    let aside = (i as f32 - current as f32).clamp(-1.0, 1.0) * step * 0.17;
    let on = i == current;
    let r = if on { (h * 0.128).min(step * 0.62) } else { step * 0.33 };
    let top = if h < 640.0 { h * 0.235 } else { h * 0.245 };
    (vec2(w * 0.5 + x * step + aside, top + x * x * step * 0.058 * if on { 0.6 } else { 1.0 }), r)
}

/// What keeps the line from being read. The coach talks about the rest.
pub fn in_the_way(n: &Notice) -> bool {
    n.problem.part() == Part::Microphone && !matches!(n.problem, Problem::TooQuiet | Problem::Clipping | Problem::Noisy) && n.problem.light() != Light::Green
}

/// Words of one step, centred. They leave upwards before the next ones arrive from below.
fn block(ui: &mut Ui, key: &'static str, shown: bool, y: f32, f: impl FnOnce(&mut Ui)) {
    let Some(k) = ui.presence(Id::new("welcome-block").with(key), shown, Motion::new(0.62, 1.0)) else { return };
    // They are gone before the forms pass where they were.
    let o = (if shown { (k - 0.42) / 0.58 } else { (k - 0.66) / 0.34 }).clamp(0.0, 1.0);
    let el = El::col().key(key).at(0.0, y).w(ui.size.x).items(AlignItems::CENTER).gap(10.0).opacity(o * o * (3.0 - 2.0 * o));
    ui.with(el.shift(0.0, if shown { 26.0 } else { -20.0 } * (1.0 - o)), f);
}

// ---- beside the stage -----------------------------------------------------------------------------

impl Welcome {
    /// The steps after a voice was picked, where the cards will be. The stage beside it is the real one.
    pub fn aside(&mut self, ui: &mut Ui, cx: &mut Cx, area: Rect, k: f32) {
        let s = cx.state;
        if let (Step::Offer, MicSetup::Ready { .. } | MicSetup::Outdated { .. }) = (self.step, &s.setup) {
            self.open_guide(cx)
        }
        let back = !ui.covered() && ui.shortcut(|key| key.is(K::Escape));
        if back && self.step != Step::Yours {
            self.step = Step::Yours
        }
        for step in [Step::Yours, Step::Offer, Step::Guide] {
            let Some(p) = ui.presence(Id::new("welcome-aside").with(step as usize), self.step == step, Motion::new(0.56, 1.0)) else { continue };
            let o = ((p - 0.4) / 0.6).clamp(0.0, 1.0) * k;
            let el = El::col().key(("aside", step as usize)).at(area.x, area.y).size(area.w, area.h).opacity(o);
            let el = el.shift(if self.step >= step { 44.0 } else { -44.0 } * (1.0 - o), 0.0);
            let el = el.centered().items(AlignItems::START).gap(11.0).pads([0.0, 0.0, if area.h > 560.0 { 40.0 } else { 0.0 }, 0.0]);
            ui.with(el, |ui| match step {
                Step::Yours => self.yours(ui, cx),
                Step::Offer => self.offer(ui, cx),
                _ => self.apps(ui, cx),
            });
        }
    }

    fn open_guide(&mut self, cx: &Cx) {
        self.step = Step::Guide;
        cx.send(Command::Power(true));
    }

    fn yours(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let s = cx.state;
        let name = s.sound.as_ref().map(|x| words::name_of(s, &x.voice)).unwrap_or_default();
        title(ui, format!("{name} it is"));
        ui.add(El::text("Where would you like to use this voice first?", type_::BODY).color(ui.theme.soft));
        let (mut live, mut file, mut look) = (false, false, false);
        ui.with(El::col().w_full().gap(10.0).pads([10.0, 0.0, 6.0, 0.0]), |ui| {
            live = option(ui, icon::MIC, "Go live", "Speak with it in calls, games and streams.");
            file = option(ui, icon::FILE_AUDIO, "Convert a file", "Turn a recording into this voice.");
        });
        ui.with(El::row(), |ui| look = Button::new("Look around first").kind(Kind::Plain).flush_start().height(36.0).show(ui).clicked());
        if live {
            if matches!(s.setup, MicSetup::Ready { .. } | MicSetup::Outdated { .. }) { self.open_guide(cx) } else { self.step = Step::Offer }
        }
        if file {
            self.finish(cx);
            if let Some(sound) = s.sound.clone() {
                let format = s.export.format;
                cx.pick(Pick::Recordings, move |files| vec![Command::ConvertFiles(files, sound, format)]);
            }
            cx.go(Place::Studio)
        }
        if look {
            self.finish(cx)
        }
    }

    /// What adding the microphone means, honestly, and how it goes.
    fn offer(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let (s, t) = (cx.state, ui.theme);
        let offer = cx.platform.offer();
        title(ui, offer.title.into());
        let (mut add, mut later, mut other) = (false, false, None);
        let note = |ui: &mut Ui, bad: bool, text: String| {
            ui.with(El::row().key("note").w_full().gap(10.0).pad_xy(14.0, 11.0).radius(16.0).bg(BLACK.alpha(0.26)), |ui| {
                ui.add(El::icon(if bad { icon::WARNING } else { icon::INFO }, 16.0, if bad { t.bad } else { t.soft }));
                ui.add(El::text(text.clone(), type_::BODY.wrap()).shrink().access(Role::Status, text));
            })
        };
        match &s.setup {
            MicSetup::Installing => {
                let line = cx.seen.step.map_or("Getting ready", |x| x.line());
                ui.add(El::text(line, type_::BODY).access(Role::Status, line));
                ui.with(El::col().w_full().pads([8.0, 0.0, 8.0, 0.0]), |ui| Progress::new("Adding the microphone", None).show(ui));
                ui.add(El::text("You can look around in the meantime.", type_::SMALL).color(t.soft));
                ui.with(El::row(), |ui| later = Button::new("Look around").show(ui).clicked());
            }
            MicSetup::NeedsRestart => {
                ui.add(El::text("It is installed. Your computer has to restart once before other apps can see it.", type_::BODY.wrap()).color(t.soft));
                ui.with(El::row().gap(9.0).pads([8.0, 0.0, 0.0, 0.0]), |ui| {
                    if Button::new("Restart now").primary().height(42.0).show(ui).clicked() {
                        cx.open(Dialog::Restart)
                    }
                    later = Button::new("Later").height(42.0).show(ui).clicked()
                });
            }
            MicSetup::NotLoaded => {
                ui.add(El::text("It is installed, but your computer has not noticed it yet. Restarting its sound helps. That takes a second.", type_::BODY.wrap()).color(t.soft));
                ui.with(El::row().gap(9.0).pads([8.0, 0.0, 0.0, 0.0]), |ui| {
                    if Button::new("Restart sound").primary().height(42.0).show(ui).clicked() {
                        cx.platform.restart_audio()
                    }
                    later = Button::new("Later").height(42.0).show(ui).clicked()
                });
            }
            now => {
                for (i, p) in offer.points.iter().enumerate() {
                    point(ui, i, p.clone())
                }
                match now {
                    MicSetup::Cancelled => _ = note(ui, false, "Nothing was changed.".into()),
                    MicSetup::Failed(why) => _ = note(ui, true, why.clone()),
                    MicSetup::Other { name, uid } => {
                        note(ui, false, format!("{name} is on this computer already and can do the same."));
                        other = Some(uid.clone())
                    }
                    _ if !offer.possible => _ = note(ui, true, "This copy of the app came without the microphone.".into()),
                    _ => {}
                }
                ui.with(El::row().w_full().gap(9.0).wrap().pads([8.0, 0.0, 0.0, 0.0]), |ui| {
                    if let Some(uid) = &other
                        && Button::new("Use it").primary().height(42.0).show(ui).clicked()
                    {
                        cx.send(Command::UseCable(Some(uid.clone())))
                    }
                    if offer.possible {
                        let b = Button::new(if matches!(now, MicSetup::Failed(_)) { "Try again" } else { offer.button }).key("add").height(42.0);
                        add = if other.is_some() { b } else { b.primary() }.show(ui).clicked();
                    }
                    // Loading the package failed, but the user may have it, or can fetch it.
                    if offer.from.is_some() && matches!(now, MicSetup::Failed(_)) {
                        if Button::new("Open its page").height(42.0).show(ui).clicked() {
                            cx.platform.open(Page::Cable)
                        }
                        if Button::new("I have the file").height(42.0).show(ui).clicked() {
                            let found = self.package.clone();
                            cx.platform.pick(Pick::Cable, Box::new(move |files| *lock(&found) = files.into_iter().next()))
                        }
                    }
                    later = Button::new("Later").height(42.0).show(ui).clicked()
                });
            }
        }
        if add {
            cx.platform.install_mic()
        }
        if let Some(package) = lock(&self.package).take() {
            cx.platform.install_mic_from(package)
        }
        if later {
            self.finish(cx)
        }
    }

    /// How to pick it elsewhere, and whether somebody listens.
    fn apps(&mut self, ui: &mut Ui, cx: &mut Cx) {
        title(ui, "Now pick it in your app".into());
        let on = self.guide.ui(ui, cx);
        ui.with(El::row().gap(9.0).pads([6.0, 0.0, 0.0, 0.0]), |ui| {
            let r = Button::new(if on { "Done" } else { "Do this later" }).key("done");
            if if on { r.primary() } else { r }.height(42.0).show(ui).clicked() {
                self.finish(cx)
            }
        });
    }
}

pub fn title(ui: &mut Ui, text: String) {
    let size = if ui.size.x < 1000.0 { 36.0 } else { 46.0 };
    ui.add(El::text(text.clone(), TextStyle { size, ..type_::HERO }.wrap()).access(Role::Heading, text));
}

/// A large button that explains itself.
pub fn option(ui: &mut Ui, icon: vc_ui::icon::Icon, name: &'static str, line: &'static str) -> bool {
    let id = ui.id(name);
    let r = ui.response(id);
    let hover = ui.ease(id.with("hover"), r.hovered || r.focus_visible, SNAPPY);
    let press = ui.spring(id.with("press"), r.pressed as u8 as f32, Motion::new(0.22, 0.6));
    let t = ui.theme;
    let el = El::row().key(name).w_full().h(76.0).radius(24.0).gap(16.0).pads([0.0, 20.0, 0.0, 16.0]).bg(ui.lift(hover)).scale(1.0 - 0.02 * press);
    let el = el.sense(Sense::CLICK).focusable(Takes::Activate).cursor(Cursor::Pointer).ring(3.0);
    ui.with(el.access(Role::Button, name), |ui| {
        let ink = t.accent.lerp(t.on_accent, hover);
        ui.with(El::row().size(44.0, 44.0).radius(22.0).centered().bg(t.accent.alpha(0.16).lerp(t.accent, hover)), |ui| ui.add(El::icon(icon, 20.0, ink)));
        ui.with(El::col().grow(1.0).gap(2.0), |ui| {
            ui.add(El::text(name, type_::TITLE));
            ui.add(El::text(line, type_::BODY).color(t.soft).truncate());
        });
        ui.add(El::icon(icon::CHEVRON_RIGHT, 18.0, t.soft.lerp(t.text, hover)).shift(5.0 * hover, 0.0));
    });
    r.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::words::tests::plain;

    #[test]
    fn everything_it_says_reads_well() {
        for h in [Hint::Good, Hint::Dead, Hint::Waiting, Hint::TooQuiet, Hint::Clipping, Hint::Noisy] {
            plain(coaching(h).0)
        }
        for o in [crate::platform::Offer::mac(true), crate::platform::Offer::windows()] {
            plain(o.title);
            o.points.iter().for_each(|p| plain(p));
        }
    }

    #[test]
    fn the_arch_has_room_for_all() {
        for (w, h) in [(820.0, 560.0), (1180.0, 760.0), (1800.0, 1100.0)] {
            for current in 0..6 {
                let all: Vec<_> = (0..6).map(|i| arc(i, 6, current, w, h)).collect();
                for (i, (c, r)) in all.iter().enumerate() {
                    assert!(c.x - r > 8.0 && c.x + r < w - 8.0 && c.y - r > 20.0, "{w}: {i} of {current}");
                    assert!(all[..i].iter().all(|(d, q)| (*c - *d).length() > r + q), "{w}: {i} of {current} touches its neighbour");
                }
            }
        }
    }
}

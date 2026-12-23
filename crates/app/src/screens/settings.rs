//! Settings: one page to scroll, with a short index beside it. Nothing is hidden behind a second page.

use super::{
    Cx, Dialog, Place, Screen,
    shortcut::Shortcuts,
    stage::loudness,
    studio::{folder_row, way_row},
};
use crate::{
    platform::{self, cable::OWN_MIC},
    widgets::Echo,
    words,
};
use std::path::PathBuf;
use vc_core::{
    AppAction, Command, State,
    chain::Cleanup,
    keys::HotAction,
    state::{Again, Choice, Device, MicSetup, Size, Way},
};
use vc_ui::{input::Cursor, prelude::*};
use vc_voice::Quality;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Microphone,
    Headphones,
    Apps,
    Quality,
    Shortcuts,
    Privacy,
    App,
    Credits,
}

impl Section {
    const ALL: [Section; 8] = [Section::Microphone, Section::Headphones, Section::Apps, Section::Quality, Section::Shortcuts, Section::Privacy, Section::App, Section::Credits];
    fn name(self) -> &'static str {
        ["Microphone", "Headphones", "Other apps", "Quality", "Shortcuts", "Privacy", "This app", "Credits"][self as usize]
    }
}

/// Questions of this page.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ask {
    /// Take the virtual microphone away?
    Microphone,
    /// Delete everything?
    Erase,
    /// Take the whole app away?
    App,
}

const QUALITIES: [Quality; 3] = [Quality::Fastest, Quality::Balanced, Quality::Best];
const CLEANUPS: [Cleanup; 4] = [Cleanup::Off, Cleanup::Pauses, Cleanup::Normal, Cleanup::Strong];

/// What the app is made of, besides its own code and the voices.
const CREDITS: [(&str, &str, &str); 7] = [
    ("RVC v2", "The model behind the live voices, by the RVC-Project", "MIT, for research"),
    ("Chatterbox", "The model behind converted recordings and voices of your own, by Resemble AI", "MIT"),
    ("DeepFilterNet 3", "Removes noise, by Hendrik Schröter", "MIT or Apache 2.0"),
    ("ONNX Runtime", "Runs the models, by Microsoft", "MIT"),
    ("Bricolage Grotesque", "The letters you read, by Mathieu Triay", "OFL 1.1"),
    ("Lucide", "The icons", "ISC"),
    ("Rust libraries", "Windows, graphics, text and audio files", "MIT, Apache 2.0 and MPL 2.0"),
];

#[derive(Default)]
pub struct Settings {
    /// Go here as soon as the page is laid out.
    target: Option<Section>,
    /// The part that was asked for, and where the page rests then: it stays lit until somebody scrolls,
    /// also when it is too close to the end to come up to the top.
    shown: Option<(Section, f32)>,
    ask: Option<Ask>,
    last: Option<Ask>,
    keys: Shortcuts,
    favourites: bool,
    credits: bool,
    /// Whether the app opens at login: asked once for every visit, because the system takes its time.
    login: bool,
    crash: Option<PathBuf>,
    /// With the app, its data goes too.
    also_data: bool,
    seen: u64,
    /// The loudest of the last moments, for the advice under the meter.
    loudest: f32,
    way: Echo<Way>,
}

impl Settings {
    pub fn show(&mut self, s: Section) {
        self.target = Some(s)
    }
}

impl Screen for Settings {
    fn ui(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let frame = ui.frame_number();
        if frame - self.seen > 2 {
            self.login = cx.platform.opens_at_login();
            self.loudest = -100.0;
            self.crash = self.crash.take().or_else(|| cx.platform.crash());
        }
        self.seen = frame;
        let (w, h) = (cx.area.w, cx.area.h);
        let small = w < 1000.0;
        let (index, gap) = if small { (138.0, 20.0) } else { (168.0, 44.0) };
        let page = (w - index - gap - 40.0).min(640.0);
        let left = ((w - index - gap - page) * 0.5).max(16.0);
        let list = ui.id("settings-page");
        let view = ui.rect(list);
        let offset = ui.scroll(list, |s| s.offset());
        let tops = Section::ALL.map(|s| ui.rect(list.with(s.name())).y - view.y + offset);
        let known = view.h > 0.0 && tops[7] > tops[1];

        if let Some(t) = self.target.filter(|_| known) {
            let to = tops[t as usize] - 18.0;
            let rest = ui.scroll(list, |s| {
                s.glide_to(to.clamp(0.0, s.max), Motion::new(0.55, 1.0));
                s.target()
            });
            (self.target, self.shown) = (None, Some((t, rest)));
            ui.animate()
        } else if self.target.is_some() {
            ui.animate()
        }
        // The section whose title has passed the upper third; at the very end the last one.
        let end = ui.scroll(list, |s| s.max > 0.0 && offset > s.max - 4.0);
        let going = ui.scroll(list, |s| s.target());
        self.shown = self.shown.filter(|(_, rest)| (rest - going).abs() < 2.0);
        let current = match self.shown {
            Some((s, _)) => s as usize,
            None if end => 7,
            None => tops.iter().rposition(|t| known && *t < offset + h * 0.30).unwrap_or(0),
        };
        self.index(ui, rect(left, 14.0, index, h - 14.0), current);

        let el = El::col().at(left + index + gap - 4.0, 0.0).size(page + 8.0, h).pads([14.0, 4.0, 40.0, 4.0]).gap(34.0).fade_edges([14.0, 0.0, 30.0, 0.0]);
        ui.scroll_y(el.key("settings-page"), |ui| {
            for s in Section::ALL {
                // Names of their own, so that the index can ask where they are.
                ui.with_as(list.with(s.name()), El::col().w_full().gap(12.0), |ui| {
                    ui.add(El::text(s.name(), TextStyle { size: 21.0, ..type_::TITLE }).access(Role::Heading, s.name()));
                    match s {
                        Section::Microphone => self.microphone(ui, cx),
                        Section::Headphones => self.headphones(ui, cx),
                        Section::Apps => self.apps(ui, cx),
                        Section::Quality => {
                            self.quality(ui, cx);
                            self.recordings(ui, cx)
                        }
                        Section::Shortcuts => self.shortcuts(ui, cx),
                        Section::Privacy => self.privacy(ui, cx),
                        Section::App => self.app(ui, cx),
                        Section::Credits => self.credits(ui, cx),
                    }
                });
            }
        });
        self.questions(ui, cx);
    }
}

/// A group of rows that belong together.
fn card(ui: &mut Ui, key: &'static str, f: impl FnOnce(&mut Ui)) {
    let el = El::col().key(key).w_full().radius(22.0).pads([16.0, 18.0, 16.0, 18.0]).gap(14.0).bg(WHITE.alpha(0.045)).edge(WHITE.alpha(0.10), WHITE.alpha(0.03));
    ui.with(el, f);
}

fn rule(ui: &mut Ui, key: &'static str) {
    ui.add(El::row().key(key).w_full().h(1.0).bg(WHITE.alpha(0.08)));
}

fn note(ui: &mut Ui, text: impl Into<std::borrow::Cow<'static, str>>) {
    ui.add(El::text(text, type_::SMALL.wrap()).color(ui.theme.soft));
}

/// A label with a line below it, and something to press at the right.
fn row(ui: &mut Ui, key: &'static str, label: &str, line: &str, f: impl FnOnce(&mut Ui)) {
    ui.with(El::row().key(key).w_full().gap(14.0), |ui| {
        ui.with(El::col().grow(1.0).gap(2.0), |ui| {
            ui.add(El::text(label.to_string(), type_::LABEL.wrap()));
            if !line.is_empty() {
                ui.add(El::text(line.to_string(), type_::SMALL.wrap()).color(ui.theme.soft));
            }
        });
        ui.with(El::row().gap(8.0), f);
    });
}

/// How hard a quality is for this computer, given the share of time it needs.
fn effort(load: u32) -> &'static str {
    match load {
        0..=40 => "Easy for this computer",
        41..=75 => "Some work for this computer",
        76..=95 => "Close to the limit of this computer",
        _ => "Too much for this computer",
    }
}

/// What the meter means, given the loudest moment lately.
fn advice(db: f32) -> &'static str {
    match db {
        d if d < -46.0 => "Say something.",
        d if d < -32.0 => "A little quiet. Come closer or speak up.",
        d if d < -4.0 => "That is a good level.",
        _ => "Too loud. Move back a little.",
    }
}

/// The devices to choose from, the system's choice first, and which one is chosen.
fn options(list: &[Device], chosen: &Choice, now: Option<&String>) -> (Vec<String>, usize) {
    let system = match now.filter(|_| *chosen == Choice::System) {
        Some(n) => format!("Same as the system ({n})"),
        None => "Same as the system".into(),
    };
    let mut names = vec![system];
    names.extend(list.iter().map(|d| d.name.clone()));
    let at = match chosen {
        Choice::System => 0,
        Choice::Device { uid, name } => list.iter().position(|d| d.uid == *uid).map_or_else(
            || {
                names.push(format!("{name} (not connected)"));
                names.len() - 1
            },
            |i| i + 1,
        ),
    };
    (names, at)
}

fn pick(ui: &mut Ui, label: &'static str, list: &[Device], chosen: &Choice, now: Option<&String>) -> Option<Choice> {
    let (names, mut i) = options(list, chosen, now);
    let changed = Dropdown::new(label, &names).show(ui, &mut i);
    changed.then(|| match i.checked_sub(1).and_then(|i| list.get(i)) {
        Some(d) => Choice::Device { uid: d.uid.clone(), name: d.name.clone() },
        None => Choice::System,
    })
}

impl Settings {
    fn index(&mut self, ui: &mut Ui, at: Rect, current: usize) {
        const ROW: f32 = 32.0;
        let t = ui.theme;
        let y = ui.spring(Id::new("settings-lit"), current as f32 * ROW, FLUID.px());
        let el = El::col().key("index").at(at.x, at.y).w(at.w).access(Role::TabList, "Parts of this page");
        let el = el.paint(move |p, r| p.quad(Quad::new(rect(r.x, r.y + y, r.w, ROW), WHITE.alpha(0.10)).radius(16.0)));
        ui.with(el, |ui| {
            for (i, s) in Section::ALL.into_iter().enumerate() {
                let id = ui.id(s.name());
                let r = ui.response(id);
                let k = ui.ease(id.with("on"), i == current || r.hovered, QUICK);
                let el = El::row().key(s.name()).w_full().h(ROW).radius(16.0).pad_xy(14.0, 0.0).sense(Sense::CLICK).cursor(Cursor::Pointer);
                let el = el.focusable(Takes::Activate).ring(1.0).access(Role::Tab, format!("Go to {}", s.name())).access_with(|n| n.set_selected(i == current));
                ui.with(el, |ui| ui.add(El::text(s.name(), type_::BUTTON).color(t.soft.lerp(t.text, k))));
                if r.clicked() {
                    self.target = Some(s)
                }
            }
        });
    }

    // ---- sound in and out -------------------------------------------------------------------------

    fn microphone(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let (s, t) = (cx.state, ui.theme);
        let d = &s.devices;
        card(ui, "device", |ui| {
            if let Some(c) = pick(ui, "Microphone", &d.inputs, &d.microphone, d.microphone_now.as_ref()) {
                cx.send(Command::Microphone(c))
            }
            // It is open while the voice is on, and otherwise only when asked.
            let open = d.microphone_now.is_some() && (s.live.on || s.checking || s.recording.is_some() || s.reading.is_some());
            let m = cx.core.meters().mic();
            let db = if open { m.level_db } else { -100.0 };
            if open {
                self.loudest = (self.loudest - 9.0 * ui.dt).max(if m.peak_db > -1.0 { 0.0 } else { m.level_db });
                ui.wake_in(1.0 / 30.0)
            } else {
                self.loudest = -100.0
            }
            ui.with(El::col().key("level").w_full().gap(10.0), |ui| {
                LevelMeter::new("Your level", loudness(db).min(1.0) * 0.86 + if m.peak_db > -1.0 && open { 0.14 } else { 0.0 }).height(14.0).show(ui);
                let line = if open { advice(self.loudest) } else { "The microphone is off." };
                row(ui, "check", line, if open { "" } else { "It opens when you start, record or check it here." }, |ui| {
                    if !s.live.on && Button::new(if s.checking { "Done" } else { "Check my level" }).key("check").height(34.0).selected(s.checking).show(ui).clicked() {
                        cx.send(Command::CheckMicrophone(!s.checking))
                    }
                });
            });
            rule(ui, "line");
            ui.with(El::col().key("noise").w_full().gap(9.0), |ui| {
                let mut i = CLEANUPS.iter().position(|x| *x == s.cleanup).unwrap_or(2);
                ui.add(El::text("Remove noise", type_::LABEL));
                if Segmented::new("Remove noise", &["Off", "Pauses", "Normal", "Strong"]).show(ui, &mut i) {
                    cx.send(Command::SetCleanup(CLEANUPS[i]))
                }
                ui.add(El::text(words::cleanup(CLEANUPS[i]).1, type_::SMALL.wrap()).color(t.soft));
            });
        });
    }

    fn headphones(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let d = &cx.state.devices;
        card(ui, "device", |ui| {
            if let Some(c) = pick(ui, "Hear myself in", &d.outputs, &d.headphones, d.headphones_now.as_ref()) {
                cx.send(Command::Headphones(c))
            }
            note(ui, "Recordings, sounds and your own voice play here. Others never hear this.");
            let device = match &d.headphones {
                Choice::Device { uid, .. } => d.outputs.iter().find(|o| o.uid == *uid),
                Choice::System => d.headphones_now.as_ref().and_then(|n| d.outputs.iter().find(|o| o.name == *n)),
            };
            if let Some(o) = device {
                rule(ui, "line");
                let mut on = o.private;
                let help = "Leave this off for speakers. The microphone would hear them, and you would get an echo.";
                if Toggle::new("These are headphones").help(help).show(ui, &mut on) {
                    cx.send(Command::Private { uid: o.uid.clone(), private: on })
                }
            }
        });
    }

    /// The virtual microphone: how it is, and what can be done about it.
    fn apps(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let (s, t) = (cx.state, ui.theme);
        let heard = |h: &Option<bool>| *h == Some(true);
        let (sign, color, title, line) = match &s.setup {
            MicSetup::Ready { name, heard: h } if heard(h) => {
                let line = words::listening(s, cx.seen);
                (icon::CHECK, t.good, line.trim_end_matches('.').to_string(), format!("Through {name}."))
            }
            MicSetup::Ready { name, .. } => (icon::CHECK, t.good, format!("{name} is ready"), "Choose it as the microphone in your call or game.".into()),
            MicSetup::Outdated { name } => (icon::INFO, t.warn, format!("{name} works, but there is a newer one"), "The update asks for your password. Sound stops for a few seconds.".into()),
            MicSetup::Missing | MicSetup::Cancelled => (icon::MIC, t.soft, "Other apps cannot hear you yet".into(), "They need a microphone that carries your new voice. You can add it here, and take it away again.".into()),
            MicSetup::Other { name, .. } => (icon::INFO, t.accent, format!("{name} can carry your voice"), "It is already installed, so you can start with it.".into()),
            MicSetup::Installing => (icon::INFO, t.accent, "Adding the microphone".into(), cx.seen.step.map_or("Getting ready".into(), |s| s.line().into())),
            MicSetup::Failed(why) => (icon::WARNING, t.bad, "The microphone was not added".into(), why.clone()),
            MicSetup::NotLoaded => (icon::WARNING, t.bad, "The microphone is there but does not work".into(), "Restarting the sound of your computer usually helps. Everything goes silent for a second.".into()),
            MicSetup::NeedsRestart => (icon::WARNING, t.warn, "Restart the computer to finish".into(), "The microphone appears after that.".into()),
        };
        card(ui, "state", |ui| {
            ui.with(El::row().key("state").w_full().gap(14.0).items(AlignItems::START), |ui| {
                ui.with(El::row().key("sign").size(38.0, 38.0).radius(19.0).centered().bg(color.alpha(0.16)), |ui| ui.add(El::icon(sign, 18.0, color)));
                ui.with(El::col().grow(1.0).gap(3.0), |ui| {
                    ui.add(El::text(title.clone(), type_::NAME.wrap()).access(Role::Status, title));
                    ui.add(El::text(line, type_::SMALL.wrap()).color(t.soft));
                });
            });
            if s.setup == MicSetup::Installing {
                return Progress::new("Adding the microphone", None).show(ui);
            }
            ui.with(El::row().key("actions").w_full().wrap().gap(8.0), |ui| {
                let main = |ui: &mut Ui, label: &'static str| Button::new(label).selected(true).height(36.0).show(ui).clicked();
                let there = matches!(s.setup, MicSetup::Ready { .. } | MicSetup::Outdated { .. } | MicSetup::NotLoaded | MicSetup::NeedsRestart);
                match &s.setup {
                    MicSetup::Ready { .. } if main(ui, "Show me how") => cx.open(Dialog::Guide),
                    MicSetup::Outdated { .. } if main(ui, "Update it") => cx.open(Dialog::Install),
                    MicSetup::Missing | MicSetup::Cancelled if main(ui, "Add microphone") => cx.open(Dialog::Install),
                    MicSetup::Failed(_) if main(ui, "Try again") => cx.open(Dialog::Install),
                    MicSetup::NotLoaded if main(ui, "Restart sound") => cx.act(&AppAction::RestartAudio),
                    MicSetup::NeedsRestart if main(ui, "Restart the computer") => cx.open(Dialog::Restart),
                    MicSetup::Other { uid, .. } if main(ui, "Use it") => cx.send(Command::UseCable(Some(uid.clone()))),
                    _ => {}
                }
                if matches!(s.setup, MicSetup::Other { .. }) && Button::new("Add our own instead").height(36.0).show(ui).clicked() {
                    cx.open(Dialog::Install)
                }
                // Another cable that the user has chosen is not ours to remove.
                let own = !matches!(&s.setup, MicSetup::Ready { name, .. } if cfg!(target_os = "macos") && name != OWN_MIC);
                if !own {
                    if Button::new("Stop using it").height(36.0).show(ui).clicked() {
                        cx.send(Command::UseCable(None))
                    }
                } else if there && Button::new("Remove it").height(36.0).show(ui).clicked() {
                    self.ask(Ask::Microphone)
                }
            });
        });
    }

    // ---- quality ----------------------------------------------------------------------------------

    fn quality(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let (s, t) = (cx.state, ui.theme);
        let q = s.quality;
        let measuring = q.automatic && q.measuring;
        card(ui, "levels", |ui| {
            ui.with(El::col().key("levels").w_full().gap(8.0).access(Role::RadioGroup, "Quality"), |ui| {
                for (i, x) in QUALITIES.into_iter().enumerate() {
                    let (name, line) = words::quality(x);
                    let on = q.now == x;
                    let id = ui.id(name);
                    let r = ui.response(id);
                    let k = ui.ease(id.with("on"), on, SNAPPY);
                    let hover = ui.ease(id.with("hover"), r.hovered, QUICK);
                    let el = El::row().key(name).w_full().h(58.0).radius(17.0).pad_xy(15.0, 0.0).gap(14.0).bg(WHITE.alpha(0.04 + 0.04 * hover).lerp(t.accent.alpha(0.15), k));
                    let el = el.border(1.0 + 0.6 * k, WHITE.alpha(0.06).lerp(t.accent, k)).sense(Sense::CLICK).focusable(Takes::Activate).ring(3.0).cursor(Cursor::Pointer);
                    ui.with(el.access(Role::RadioButton, name).access_toggled(on), |ui| {
                        ui.with(El::col().grow(1.0).gap(1.0), |ui| {
                            ui.add(El::text(name, type_::LABEL.weight(620.0)));
                            ui.add(El::text(line, type_::SMALL).color(t.soft).truncate());
                        });
                        let load = q.loads.map(|l| l[i]);
                        ui.with(El::col().w(196.0).gap(6.0).items(AlignItems::END), |ui| {
                            let words = load.map_or(if measuring { "Measuring" } else { "Not measured yet" }, effort);
                            ui.add(El::text(words, type_::SMALL).color(if load.is_some_and(|l| l > 95) { t.warn } else { t.soft }));
                            let full = ui.spring(id.with("load"), load.unwrap_or(0) as f32 / 100.0, Motion::new(0.6, 1.0));
                            let c = if load.is_some_and(|l| l > 95) { t.warn } else { t.accent };
                            ui.add(El::canvas(128.0, 5.0, move |p, r| {
                                p.quad(Quad::new(r, WHITE.alpha(0.12)).radius(2.5));
                                p.quad(Quad::new(rect(r.x, r.y, (r.w * full.min(1.0)).max(5.0 * (full > 0.0) as u8 as f32), r.h), c).radius(2.5));
                            }));
                        });
                    });
                    if r.clicked() && !on {
                        cx.send(Command::SetQuality(Some(x)))
                    }
                }
            });
            let (line, news) = words::choice(s);
            row(ui, "auto", line, &news, |ui| {
                if measuring {
                    Progress::new("Measuring this computer", None).ring(ui, 20.0)
                } else if q.again == Some(Again::Waiting) {
                    // Asked for. The line says what it waits for.
                } else if Button::new(if q.automatic { "Measure again" } else { "Pick for me" }).key("auto").height(34.0).show(ui).clicked() {
                    cx.send(if q.automatic { Command::MeasureAgain } else { Command::SetQuality(None) })
                }
            });
            if let Some(ms) = s.live.delay_ms.filter(|_| s.live.on) {
                rule(ui, "line");
                note(ui, format!("Right now your voice arrives {ms} ms after you speak. That is {}.", words::delay(ms)));
            }
        });
    }

    fn recordings(&mut self, ui: &mut Ui, cx: &mut Cx) {
        card(ui, "recordings", |ui| {
            ui.with(El::col().key("ways").w_full().gap(9.0), |ui| {
                ui.add(El::text("Takes and files that you convert", type_::LABEL));
                way_row(ui, cx, &mut self.way, false);
            });
        });
    }

    // ---- shortcuts --------------------------------------------------------------------------------

    fn shortcuts(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let s = cx.state;
        card(ui, "keys", |ui| {
            let mut on = s.hotkeys.enabled;
            let help = "Also while a call or a game is in front. Other apps then do not get these keys.";
            if Toggle::new("Shortcuts work everywhere").help(help).show(ui, &mut on) {
                cx.send(Command::EnableHotkeys(on))
            }
            rule(ui, "line");
            let dim = ui.ease(ui.id("dim"), !s.hotkeys.enabled, SMOOTH);
            ui.with(El::col().key("rows").w_full().gap(10.0).opacity(1.0 - 0.38 * dim), |ui| {
                self.keys.row(ui, cx, HotAction::Power, "Start or stop the voice");
                self.keys.row(ui, cx, HotAction::Mute, "Mute");
                self.keys.row(ui, cx, HotAction::HearMyself, "Hear myself");
                self.keys.row(ui, cx, HotAction::SpeakAsMe, "Speak as me");
                ui.with(El::row().key("speak").w_full().gap(12.0), |ui| {
                    ui.add(El::text("Others hear your real voice", type_::SMALL).color(ui.theme.soft).grow(1.0));
                    ui.with(El::row().w(300.0), |ui| self.keys.mode(ui, cx, HotAction::SpeakAsMe, "How speaking as me works", &["Until pressed again", "While held"]));
                });
                self.keys.row(ui, cx, HotAction::SaveLast30, "Save the last 30 seconds");
                self.keys.row(ui, cx, HotAction::StopSounds, "Stop all sounds");
                if let Some(k) = ui.presence(ui.id("favourites"), self.favourites, FLUID) {
                    ui.with(El::col().key("favourites").w_full().gap(10.0).opacity(k), |ui| {
                        for n in 1..=9u8 {
                            let name = s.library.favourites.get(n as usize - 1).map(|v| words::name_of(s, v));
                            let label = name.map_or_else(|| format!("Favourite voice {n}"), |v| format!("Favourite voice {n}, {v}"));
                            self.keys.row(ui, cx, HotAction::Favourite(n), label)
                        }
                    });
                }
                for p in s.presets.iter() {
                    self.keys.row(ui, cx, HotAction::Preset(p.id), format!("Preset {}", p.name))
                }
            });
            ui.with(El::row().key("more").w_full().wrap().gap(8.0), |ui| {
                let label = if self.favourites { "Hide favourite voices" } else { "Favourite voices" };
                if Button::new(label).key("favourites").height(34.0).show(ui).clicked() {
                    self.favourites = !self.favourites
                }
                if Button::new("Sounds").height(34.0).show(ui).clicked() {
                    cx.go(Place::Soundboard)
                }
                if Button::new("Suggested keys again").kind(Kind::Plain).height(34.0).show(ui).clicked() {
                    cx.send(Command::ResetHotkeys)
                }
            });
            rule(ui, "line2");
            row(ui, "window", "Keys in this window", "They always work while it is in front.", |ui| {
                if Button::new("Show them").height(34.0).show(ui).clicked() {
                    cx.open(Dialog::Keys)
                }
            });
        });
    }

    // ---- privacy ----------------------------------------------------------------------------------

    fn privacy(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let t = ui.theme;
        card(ui, "promise", |ui| {
            ui.with(El::row().key("promise").w_full().gap(14.0).items(AlignItems::START), |ui| {
                ui.with(El::row().size(38.0, 38.0).radius(19.0).centered().bg(t.good.alpha(0.16)), |ui| ui.add(El::icon(icon::SHIELD, 18.0, t.good)));
                ui.with(El::col().grow(1.0).gap(3.0), |ui| {
                    ui.add(El::text("Nothing leaves this computer", type_::NAME));
                    note(ui, "Your voice is changed right here. There is no account, and nothing is uploaded or counted.");
                    if cfg!(windows) {
                        note(ui, "One thing is loaded, and only when you ask for it: the microphone for other apps, from its maker.");
                    }
                });
            });
            rule(ui, "line");
            let data = cx.platform.folders().data.clone();
            row(ui, "data", "Takes, sounds and settings", &words::place(&data), |ui| {
                if Button::new("Show").key("show-data").height(34.0).show(ui).clicked() {
                    cx.act(&AppAction::Reveal(data.clone()))
                }
            });
            ui.with(El::col().key("exports").w_full().gap(2.0), |ui| {
                ui.add(El::text("Files you export", type_::LABEL));
                folder_row(ui, cx);
            });
            rule(ui, "line2");
            row(ui, "erase", "Delete everything", "Takes, sounds, your own voices, presets and settings.", |ui| {
                if Button::new("Delete").icon(icon::TRASH).height(34.0).show(ui).clicked() {
                    self.ask(Ask::Erase)
                }
            });
        });
    }

    // ---- the app ----------------------------------------------------------------------------------

    fn app(&mut self, ui: &mut Ui, cx: &mut Cx) {
        card(ui, "app", |ui| {
            let where_ = if cfg!(target_os = "macos") { "It waits in the menu bar. The microphone stays off until you start." } else { "It waits beside the clock. The microphone stays off until you start." };
            let mut on = self.login;
            if Toggle::new("Open when the computer starts").help(where_).show(ui, &mut on) {
                match cx.platform.open_at_login(on) {
                    Ok(()) => self.login = on,
                    Err(why) => ui.toast(Tone::Bad, why),
                }
            }
            rule(ui, "line");
            row(ui, "size", "Size of words and buttons", "", |ui| {
                const SIZES: [Size; 3] = [Size::Normal, Size::Large, Size::Larger];
                let mut i = SIZES.iter().position(|x| *x == cx.state.size).unwrap_or(0);
                ui.with(El::row().w(260.0), |ui| {
                    if Segmented::new("Size of words and buttons", &SIZES.map(|x| words::size(x).0)).show(ui, &mut i) {
                        cx.send(Command::SetSize(SIZES[i]))
                    }
                });
            });
            rule(ui, "line3");
            if let Some(p) = &self.crash {
                let p = p.clone();
                row(ui, "crash", "The app stopped by itself last time", "There is a note about what happened. It stays on this computer.", |ui| {
                    if Button::new("Show the note").height(34.0).show(ui).clicked() {
                        cx.act(&AppAction::Reveal(p))
                    }
                });
                rule(ui, "line2");
            }
            row(ui, "version", platform::NAME, &format!("Version {}", platform::VERSION), |ui| {
                if Button::new("Remove the app").height(34.0).show(ui).clicked() {
                    self.ask(Ask::App)
                }
            });
        });
    }

    fn credits(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let (s, t) = (cx.state, ui.theme);
        card(ui, "credits", |ui| {
            let entry = |ui: &mut Ui, key: usize, name: &str, what: &str, licence: &str| {
                ui.with(El::row().key(key).w_full().gap(16.0).items(AlignItems::START), |ui| {
                    ui.with(El::col().grow(1.0).gap(2.0), |ui| {
                        ui.add(El::text(name.to_string(), type_::LABEL));
                        ui.add(El::text(what.to_string(), type_::SMALL.wrap()).color(t.soft));
                    });
                    ui.add(El::text(licence.to_string(), type_::SMALL.weight(560.0)).color(t.soft));
                });
            };
            for (i, (n, attribution, licence)) in voices(s).into_iter().enumerate() {
                entry(ui, i, &words::count(n, "voice", "voices"), &attribution, &licence);
            }
            note(ui, "Every voice has an invented name. Its page says what it is made from.");
            if let Some(k) = ui.presence(ui.id("rest"), self.credits, FLUID) {
                ui.with(El::col().key("rest").w_full().gap(14.0).opacity(k), |ui| {
                    for (i, (name, what, licence)) in CREDITS.into_iter().enumerate() {
                        entry(ui, 100 + i, name, what, licence);
                    }
                });
            }
            ui.with(El::row().key("more"), |ui| {
                let label = if self.credits { "Hide the rest" } else { "Models, type and code" };
                if Button::new(label).key("more").height(34.0).show(ui).clicked() {
                    self.credits = !self.credits
                }
            });
        });
    }

    // ---- questions --------------------------------------------------------------------------------

    fn ask(&mut self, a: Ask) {
        (self.ask, self.last) = (Some(a), Some(a))
    }

    fn questions(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let Some(last) = self.last else { return };
        let mut open = self.ask == Some(last);
        match last {
            Ask::Microphone => remove_mic(ui, cx, &mut open),
            Ask::Erase => erase(ui, cx, &mut open),
            Ask::App => self.remove_app(ui, cx, &mut open),
        }
        if !open {
            self.ask = None
        }
    }

    fn remove_app(&mut self, ui: &mut Ui, cx: &mut Cx, open: &mut bool) {
        let s = cx.state;
        Sheet::new("Remove the app").width(500.0).show(ui, open, |ui, close| {
            let t = ui.theme;
            let there = !matches!(s.setup, MicSetup::Missing | MicSetup::Cancelled | MicSetup::Other { .. } | MicSetup::Failed(_));
            row(ui, "mic", "1. The microphone for other apps", if there { "Your computer asks before it goes." } else { "It is not installed." }, |ui| {
                if there {
                    if Button::new("Remove").height(34.0).show(ui).clicked() {
                        cx.platform.remove_mic()
                    }
                } else {
                    ui.add(El::icon(icon::CHECK, 18.0, t.good));
                }
            });
            ui.with(El::col().key("data").w_full(), |ui| {
                Toggle::new("2. Delete takes, sounds and settings too").help("Files you exported stay.").show(ui, &mut self.also_data);
            });
            let last = if cfg!(target_os = "macos") { "Drag the app to the Trash. Its folder opens when you go on." } else { "Remove it under Apps in the Windows settings." };
            row(ui, "app", "3. The app itself", last, |_| {});
            ui.with(El::row().key("buttons").w_full().gap(9.0).pads([8.0, 0.0, 0.0, 0.0]), |ui| {
                ui.add(El::spacer());
                *close |= Button::new("Keep the app").show(ui).clicked();
                if Button::new("Close the app").selected(true).show(ui).clicked() {
                    if cx.platform.opens_at_login() {
                        let _ = cx.platform.open_at_login(false);
                    }
                    if self.also_data {
                        cx.send(Command::Erase)
                    }
                    cx.act(&AppAction::Reveal(cx.platform.folders().program.clone()));
                    cx.quit();
                    *close = true
                }
            });
        });
    }
}

fn remove_mic(ui: &mut Ui, cx: &mut Cx, open: &mut bool) {
    Sheet::new("Remove the microphone?").width(440.0).show(ui, open, |ui, close| {
        let how = if cfg!(target_os = "macos") { "Your Mac asks for your password, and all sound stops for a few seconds." } else { "The setup of its maker opens. Choose \"Remove Driver\" there." };
        ui.paragraph(format!("Calls and games can no longer hear your new voice. {how}"));
        ui.with(El::row().w_full().gap(9.0).pads([8.0, 0.0, 0.0, 0.0]), |ui| {
            ui.add(El::spacer());
            *close |= Button::new("Keep it").show(ui).clicked();
            if Button::new("Remove").selected(true).show(ui).clicked() {
                cx.platform.remove_mic();
                *close = true
            }
        });
    });
}

fn erase(ui: &mut Ui, cx: &mut Cx, open: &mut bool) {
    let s = cx.state;
    Sheet::new("Delete everything?").width(460.0).show(ui, open, |ui, close| {
        ui.paragraph(format!("This deletes {}. It cannot be undone.", stored(s)));
        ui.paragraph("Files you exported stay where they are. The app closes, and is like new when you open it.");
        ui.with(El::row().w_full().gap(9.0).pads([8.0, 0.0, 0.0, 0.0]), |ui| {
            ui.add(El::spacer());
            *close |= Button::new("Keep everything").show(ui).clicked();
            if Button::new("Delete everything").icon(icon::TRASH).selected(true).show(ui).clicked() {
                // A new app does not open with the computer.
                if cx.platform.opens_at_login() {
                    let _ = cx.platform.open_at_login(false);
                }
                cx.send(Command::Erase);
                cx.quit();
                *close = true
            }
        });
    });
}

/// "3 takes, 2 sounds and all settings".
fn stored(s: &State) -> String {
    let own = s.library.voices.iter().filter(|v| matches!(v.info.kind, vc_voice::Kind::Cloned | vc_voice::Kind::Blended)).count();
    let all = [(s.takes.len(), "take", "takes"), (s.board.pads.len(), "sound", "sounds"), (own, "voice of your own", "voices of your own"), (s.presets.len(), "preset", "presets")];
    let some: Vec<String> = all.into_iter().filter(|x| x.0 > 0).map(|(n, one, many)| words::count(n, one, many)).collect();
    if some.is_empty() { "all settings".into() } else { format!("{} and all settings", some.join(", ")) }
}

/// How many voices share a source, what it asks to be named, and its licence. The most common first.
fn voices(s: &State) -> Vec<(usize, String, String)> {
    let mut out: Vec<(usize, String, String)> = Vec::new();
    for v in s.library.voices.iter() {
        let p = &v.info.provenance;
        let what = if p.attribution.trim().is_empty() { &p.source } else { &p.attribution };
        match out.iter_mut().find(|x| x.1 == *what && x.2 == p.license) {
            Some(x) => x.0 += 1,
            None => out.push((1, what.clone(), p.license.clone())),
        }
    }
    out.sort_by_key(|x| std::cmp::Reverse(x.0));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use vc_audio::Transport;

    fn device(name: &str) -> Device {
        Device { uid: name.to_lowercase(), name: name.into(), transport: Transport::Usb, private: false }
    }

    #[test]
    fn devices_to_choose_from() {
        let list = [device("Desk"), device("Lapel")];
        let now = "Desk".to_string();
        assert_eq!(options(&list, &Choice::System, Some(&now)), (vec!["Same as the system (Desk)".into(), "Desk".into(), "Lapel".into()], 0));
        let lapel = Choice::Device { uid: "lapel".into(), name: "Lapel".into() };
        assert_eq!(options(&list, &lapel, Some(&now)).1, 2);
        let gone = Choice::Device { uid: "x".into(), name: "Old one".into() };
        let (names, at) = options(&list, &gone, None);
        assert_eq!((names[at].as_str(), names.len()), ("Old one (not connected)", 4));
    }

    #[test]
    fn plain_words() {
        for line in [advice(-90.0), advice(-40.0), advice(-20.0), advice(-1.0), effort(10), effort(60), effort(90), effort(300)] {
            assert!(!line.contains(['!', '\u{2014}', '%']) && line.len() < 60, "{line}");
        }
        assert_eq!(stored(&State::default()), "all settings");
    }

    #[test]
    fn voices_with_the_same_source_are_named_once() {
        let mut s = State::default();
        s.library.voices = vc_voice::Studio::voices(&crate::testing::ShowStudio::library()).to_vec().into();
        let v = voices(&s);
        assert!(v.len() <= 3 && v.iter().map(|x| x.0).sum::<usize>() == s.library.voices.len(), "{v:?}");
        assert!(v[0].1.contains("VCTK") && v[0].2 == "CC BY 4.0");
    }
}

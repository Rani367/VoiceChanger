//! The window: what is behind and above every screen, and the way between them.
//!
//! From back to front: the room in the light of the voice, the open screen, the forms, the dock,
//! the white frame while the real voice is audible, news, dialogs.

use crate::{
    art::Art,
    news::News,
    platform::{Event, Platform, Tray},
    screens::{
        Cx, Dialog, Place, Screen, Seen,
        dialogs::Dialogs,
        drop::Drop,
        mine::{Mine, Room},
        settings::Settings,
        sound::{self, Sound},
        soundboard::Soundboard,
        stage::{Spot, Stage, hear_myself},
        studio::Studio,
        voices::{Voices, is_escape},
        welcome::{Step, Welcome},
    },
    widgets, words,
};
use std::{path::PathBuf, rc::Rc, sync::Arc};
use vc_core::{Command, Core, Fact, Problem, State, keys::{HotMode, Hotkeys}, state::{Choice, Export, Hear, Light, MicSetup, Progress, Size}};
use vc_ui::{
    app::App,
    input::{Cursor, Key},
    prelude::*,
    ui::WindowCommand,
    voice::VoiceArt,
};

/// Height of the line with the places and the lights. The system's own buttons are in its middle.
pub fn top_line(ui: &Ui) -> f32 {
    ui.chrome.height.max(52.0 / ui.zoom)
}
const DOCK: f32 = 62.0;

pub struct Shell {
    core: Arc<Core>,
    platform: Rc<dyn Platform>,
    art: Art,
    pub view: View,
    seen: Seen,
    /// The state that the menu bar, the shortcuts and the system know about.
    told: Arc<State>,
    hide: Option<Box<dyn Fn()>>,
    /// Where exported files go until the user chooses a folder.
    exports: Option<PathBuf>,
    /// The user presses a new shortcut, so the old ones are switched off.
    capturing: bool,
    quitting: bool,
    size: Size,
}

/// What is open, and the screens with their own state.
pub struct View {
    pub place: Place,
    /// Which way the pages move: towards the new place.
    ahead: bool,
    pub stage: Stage,
    pub voices: Voices,
    pub sound: Sound,
    pub studio: Studio,
    pub soundboard: Soundboard,
    pub mine: Mine,
    pub settings: Settings,
    pub welcome: Welcome,
    pub dialogs: Dialogs,
    drop: Drop,
    news: News,
    /// Which light has its panel open, and where the lights are.
    light: Option<usize>,
    anchors: [Rect; 3],
    /// The key for comparing is down.
    comparing: bool,
    /// Asked for during the welcome, by a file for example. It is shown when that is over.
    later: Option<Place>,
    /// The core has told its first state, and so whether this is the first start.
    known: bool,
}

impl Shell {
    pub fn new(core: Arc<Core>, shaders: VoiceArt, platform: Rc<dyn Platform>) -> Self {
        let view = View {
            place: Place::Voices, ahead: true, stage: Stage::default(), voices: Voices::default(), sound: Sound::default(),
            studio: Studio::default(), soundboard: Soundboard::default(), mine: Mine::default(), settings: Settings::default(), welcome: Welcome::default(), dialogs: Dialogs::default(), drop: Drop::default(),
            news: News::default(), light: None, anchors: [Rect::default(); 3], comparing: false, later: None, known: false,
        };
        Self { core, platform, art: Art::new(shaders), view, seen: Seen::default(), told: Arc::default(), hide: None, exports: None, capturing: false, quitting: false, size: Size::Normal }
    }

    /// Exported files go to this folder, unless the user has chosen another.
    pub fn exports_to(mut self, folder: PathBuf) -> Self {
        self.exports = Some(folder);
        self
    }

    /// How to put the window away while the voice, or the shortcuts, go on without it.
    pub fn hides_with(mut self, hide: impl Fn() + 'static) -> Self {
        self.hide = Some(Box::new(hide));
        self
    }

    /// Portraits in memory.
    pub fn portraits(&self) -> usize {
        self.art.kept()
    }

    /// Passes a new state on to the system. Also while nothing is drawn.
    fn tell(&mut self, s: &Arc<State>) {
        if s.revision == self.told.revision {
            return;
        }
        self.platform.set_tray(&Tray::of(s, words::status(s)));
        if s.export.folder.is_none()
            && let Some(f) = self.exports.take()
        {
            self.core.send(Command::SetExport(Export { folder: Some(f), format: s.export.format }))
        }
        if s.hotkeys != self.told.hotkeys && !self.capturing {
            self.seen.refused = self.platform.set_hotkeys(&s.hotkeys);
        }
        if s.live.on != self.told.live.on {
            self.platform.set_live(s.live.on)
        }
        self.told = s.clone();
    }

    /// News from the system that the interface has to show.
    fn listen(&mut self, ui: &mut Ui, s: &State) {
        for e in self.platform.events() {
            match e {
                Event::Open(files) => {
                    files.into_iter().for_each(|f| self.core.send(Command::AddTake(f)));
                    self.view.go(Place::Studio)
                }
                Event::Step(step) => self.seen.step = Some(step),
                Event::Listeners(names) => self.seen.listeners = names,
                Event::Look(look) => ui.reduced_motion = look.reduced_motion,
                Event::Failed(why) => ui.toast(Tone::Bad, why),
                Event::DefaultsMoved { speakers, microphone } => {
                    let names: Vec<String> = [speakers, microphone].into_iter().flatten().collect();
                    ui.toast(Tone::Warn, format!("Your computer now uses the new device for sound. Choose {} again.", words::list(&names)))
                }
            }
        }
        if s.setup != MicSetup::Installing {
            self.seen.step = None
        }
    }
}

impl std::ops::Drop for Shell {
    fn drop(&mut self) {
        // Before the core, which may take a moment to save.
        self.platform.ends()
    }
}

impl View {
    pub fn go(&mut self, p: Place) {
        if p != self.place {
            (self.ahead, self.place) = (p as u8 > self.place as u8, p);
            self.light = None;
        }
    }

    /// Whatever lasts only as long as somebody holds a button or a key ends now: the window is about to be
    /// out of sight, or the button is. The real voice must never stay on by accident.
    fn let_go(&mut self, core: &Core) {
        self.stage.let_go(core);
        if std::mem::take(&mut self.comparing) {
            core.send(Command::Compare(false))
        }
    }
}

impl App for Shell {
    fn graphics_reset(&mut self, gfx: &mut Renderer) {
        self.art.reset(gfx)
    }

    fn woken(&mut self) {
        self.tell(&self.core.state())
    }

    fn focused(&mut self, on: bool) {
        if !on {
            self.view.let_go(&self.core)
        }
    }

    fn in_sight(&mut self, on: bool) {
        self.core.send(Command::Tell(Fact::InSight(on)))
    }

    /// The voice goes on behind a call or a game, and so do the shortcuts and files that are being converted.
    /// Otherwise closing ends it.
    fn closing(&mut self) -> bool {
        let s = self.core.state();
        let dead = s.notices.iter().any(|n| n.problem == Problem::Crashed);
        let converts = s.files.iter().any(|f| matches!(f.progress, Progress::Waiting | Progress::Working(_)));
        match &self.hide {
            Some(hide) if !self.quitting && !dead && (s.live.on || s.hotkeys.enabled || converts) => {
                // Nobody looks at the level or reads a line any more, and nobody holds a button.
                self.view.let_go(&self.core);
                self.core.send(Command::CheckMicrophone(false));
                if s.reading.is_some() {
                    self.core.send(Command::StopReading)
                }
                hide();
                false
            }
            _ => true,
        }
    }

    fn ui(&mut self, ui: &mut Ui, gfx: &mut Renderer) {
        let state = self.core.state();
        self.tell(&state);
        self.listen(ui, &state);
        let s: &State = &state;
        if s.size != self.size {
            self.size = s.size;
            ui.command(WindowCommand::Zoom(words::size(s.size).1))
        }
        self.art.follow(&s.library.voices);
        let area = Rect::default();
        let mut cx = Cx { core: &self.core, state: s, art: &mut self.art, gfx, platform: &*self.platform, seen: &self.seen, area, go: None, open: None, show_all: false, capturing: false, covered: false, section: None, quit: false };
        self.view.ui(ui, &mut cx);
        let (capturing, quit) = (cx.capturing, cx.quit);
        if capturing != self.capturing {
            self.capturing = capturing;
            let now = self.core.state().hotkeys.clone();
            // The system never tells that a key was let go which it has given back while it was down.
            for b in now.bindings.iter().filter(|b| capturing && b.mode == HotMode::Hold) {
                self.core.send(Command::Hotkey { action: b.action, pressed: false })
            }
            self.seen.refused = self.platform.set_hotkeys(&if capturing { Hotkeys { enabled: false, ..(*now).clone() } } else { (*now).clone() });
        }
        if quit {
            self.quitting = true;
            ui.command(WindowCommand::Close)
        }
    }
}

impl View {
    fn ui(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let s = cx.state;
        // The way out of the welcome is beside the stage.
        if s.first_run && self.place != Place::Voices {
            self.later = Some(std::mem::take(&mut self.place))
        } else if !s.first_run && let Some(p) = self.later.take() {
            self.go(p)
        }
        // The button for the real voice is not there any more, whatever the finger does.
        if self.place != Place::Voices {
            self.stage.let_go(cx.core)
        }
        let place = self.place;
        let top = top_line(ui);

        // The form rests on the stage, or in the dock when another place is open.
        let on_stage = self.stage.spot(ui);
        if let Some(h) = self.welcome.hand_over(s)
            && let Some(form) = cx.art.form(&h.voice)
        {
            self.stage.adopt(ui, h.voice, form.seed, h.look, h.center, h.radius)
        }
        let dock = dock_at(ui);
        let spot = if place == Place::Voices { on_stage } else { Spot { center: vec2(dock.x + 32.0, dock.center().y), radius: 19.0 } };
        let look = self.stage.step(ui, s, cx.core.meters(), cx.art, spot, place == Place::Voices);
        ui.theme = look.theme();
        self.stage.room(ui, cx.art, &look, on_stage, place != Place::Voices);

        // Whether this is the first start shows only when the core has spoken. Until then there is the room alone,
        // unless it takes long.
        let alone = s.first_run && self.welcome.covers();
        let opening = !self.known;
        if opening && s.revision == 0 && ui.frame_number() < 30 {
            ui.animate();
            return caption_buttons(ui);
        }
        if opening && alone {
            ui.snap_spring(Id::new("welcome"), [1.0], FLUID)
        }
        self.known |= s.revision > 0;
        let cover = ui.presence(Id::new("welcome"), alone, Motion::new(0.8, 1.0));
        let covered = cover.is_some_and(|k| k > 0.999);

        let area = rect(0.0, top, ui.size.x, dock.y - 10.0 - top);
        cx.area = area;
        cx.covered = s.first_run || self.dialogs.is_open() || self.light.is_some() || ui.covered();
        self.compare(ui, cx);
        if !cx.covered {
            self.keys(ui, cx)
        }

        // The place that is left is gone before the other one arrives.
        let ahead = if self.ahead { 1.0 } else { -1.0 };
        for p in Place::ALL {
            let id = Id::new("page").with(p as usize);
            if opening && p == place {
                ui.snap_spring(id, [1.0], FLUID)
            }
            let Some(k) = ui.presence(id, p == place, Motion::new(0.52, 0.92)) else { continue };
            let k = ((k - 0.40) / 0.60).clamp(0.0, 1.0);
            let (k, from) = (k * k * (3.0 - 2.0 * k), if p == place { ahead } else { -ahead });
            if k <= 0.001 && p != place || covered {
                continue;
            }
            if p == Place::Voices {
                self.library(ui, cx, k);
                continue;
            }
            cx.area = area;
            let el = El::col().key(("page", p as usize)).at(area.x, area.y).size(area.w, area.h).opacity(k).shift(46.0 * from * (1.0 - k), 0.0);
            ui.with(el, |ui| match p {
                Place::Studio => self.studio.ui(ui, cx),
                Place::Soundboard => self.soundboard.ui(ui, cx),
                Place::Mine => self.mine.ui(ui, cx),
                _ => self.settings.ui(ui, cx),
            });
        }

        if place != Place::Mine {
            self.mine.away(cx)
        }
        // The microphone is open for its level only as long as somebody can see it.
        if place != Place::Settings && s.checking {
            cx.send(Command::CheckMicrophone(false))
        }

        // While the welcome is there, nothing leads away from it but its own ways out.
        let nav = ui.ease(Id::new("nav"), !s.first_run, FLUID);
        if nav > 0.01 {
            self.top(ui, cx, top, nav)
        }
        self.dock(ui, cx, dock);
        if let Some(k) = cover {
            self.welcome.cover(ui, cx, k)
        }
        if !alone {
            self.stage.bodies(ui, cx, spot, place);
        }

        // The studio, the soundboard and the page for copying a voice have places of their own for files.
        let free = match place {
            Place::Voices | Place::Settings => true,
            Place::Mine => self.mine.room() != Room::Copy,
            _ => false,
        };
        if free && !cx.covered {
            let cards = if place == Place::Voices { rect(Stage::width(ui.size.x) - 6.0, top + Voices::ceiling(cx.state), ui.size.x, ui.size.y) } else { Rect::default() };
            let floor = if place == Place::Voices { vec2((Stage::width(ui.size.x) + ui.size.x) * 0.5, ui.size.y - 26.0) } else { vec2(ui.size.x * 0.5, dock.y - 16.0) };
            self.drop.ui(ui, cx, &self.stage.homes, cards, floor)
        }

        // News and toasts gather over the page, not over the stage.
        let left = if place == Place::Voices { Stage::width(ui.size.x) } else { 0.0 };
        let floor = if place == Place::Voices { ui.size.y } else { dock.y };
        let mut free = rect(left, top, ui.size.x - left, floor - top);
        let used = if alone { 0.0 } else { self.news.ui(ui, cx, free) };
        free.h -= (used - 14.0).max(0.0);
        ui.toast_area = Some(free);
        self.dialogs.ui(ui, cx);
        self.lights(ui, cx, top);
        // Over everything: a sheet must not hide that the real voice is audible.
        if !alone {
            self.stage.frame(ui)
        }
        caption_buttons(ui);

        let (go, open, show_all) = (cx.go, cx.open, cx.show_all);
        if show_all {
            self.voices.show_all(cx)
        }
        if let Some(x) = cx.section.take() {
            self.settings.show(x)
        }
        if let Some(p) = go {
            self.go(p);
            ui.animate();
        }
        if let Some(d) = open {
            self.dialogs.open(d);
            ui.animate();
        }
    }
}

/// The dock's place in the window.
fn dock_at(ui: &Ui) -> Rect {
    let w = (ui.size.x - 32.0).min(640.0);
    rect((ui.size.x - w) * 0.5, ui.size.y - DOCK - 16.0, w, DOCK)
}

impl View {
    /// The stage, the cards, and the sound panel beside them.
    fn library(&mut self, ui: &mut Ui, cx: &mut Cx, k: f32) {
        let size = ui.size;
        let panel = ui.spring(Id::new("sound-panel"), self.sound.open as u8 as f32, Motion::new(0.46, 0.80).eps(0.0008));
        // The cards make room where there is some; in a small window the panel lies over them.
        let push = sound::WIDTH + sound::GAP;
        let push = if self.sound.open && size.x - Stage::width(size.x) - push > 330.0 { push } else { 0.0 };
        let mut open = self.sound.open;
        // During the first start the cards wait until the welcome gives them their place.
        let aside = ui.presence(Id::new("aside"), cx.state.first_run, Motion::new(0.6, 1.0)).unwrap_or(0.0).clamp(0.0, 1.0);
        if aside > 0.0 {
            let x = Stage::width(size.x) + if size.x < 1000.0 { 10.0 } else { 40.0 };
            self.welcome.aside(ui, cx, rect(x, cx.area.y, (size.x - x - 40.0).min(620.0), size.y - cx.area.y - 24.0), ((aside - 0.55) / 0.45).max(0.0) * k);
        }
        // One after the other: words over cards cannot be read.
        let cards = k * (1.0 - aside / 0.6).max(0.0);
        if !cx.state.first_run {
            ui.with(El::row().key("cards").cover().opacity(cards).shift(70.0 * (1.0 - cards), 0.0), |ui| {
                self.voices.ui(ui, cx, &mut self.stage, push, self.drop.over());
            });
        }
        // Its controls come with the first voice that goes live.
        let words = k * ui.ease(Id::new("stage-in"), !cx.state.first_run || self.welcome.step() == Step::Guide, FLUID);
        if words > 0.01 {
            self.stage.ui(ui, cx, words, self.place == Place::Voices, &mut open);
        }
        self.sound.open = open;
        let shown = panel * k;
        if shown > 0.001 {
            let y = cx.area.y + 2.0;
            let at = rect(size.x - sound::WIDTH - sound::GAP, y, sound::WIDTH, size.y - y - sound::GAP);
            self.sound.ui(ui, cx, at, shown, push == 0.0);
        }
    }

    // ---- the line at the top ----------------------------------------------------------------------

    fn top(&mut self, ui: &mut Ui, cx: &mut Cx, h: f32, k: f32) {
        let t = ui.theme;
        let bare = self.stage.bare;
        // While the real voice is audible this line is white, so its words are dark.
        let ink = |c: Color| c.lerp(Color::lch(0.22, 0.0, 0.0).alpha(c.a.max(0.75)), bare);
        let bar = El::row().key("top").at(0.0, 0.0).size(ui.size.x, h).sense(Sense::WINDOW).opacity(k).shift(0.0, 14.0 * (k - 1.0));
        let bar = bar.bg(WHITE.alpha(0.96 * bare)).pads([0.0, ui.chrome.trailing + 14.0, 0.0, ui.chrome.leading.max(18.0)]);
        let current = self.place;
        ui.with(bar, |ui| {
            // One lit field that slides from place to place; its sides move apart on the way.
            let pad = if ui.size.x < 960.0 { 10.0 } else { 13.0 };
            let widths = Place::ALL.map(|p| ui.measure(p.name(), &type_::BUTTON).x.ceil() + 2.0 * pad);
            let x0: f32 = widths[..current as usize].iter().sum();
            let id = Id::new("places");
            let (fast, slow) = (Motion::new(0.24, 0.92).px(), Motion::new(0.38, 0.86).px());
            let was = ui.spring(id.with("mid"), x0, SNAPPY.px());
            let right_going = x0 >= was;
            let a = ui.spring(id.with("a"), x0, if right_going { slow } else { fast });
            let b = ui.spring(id.with("b"), x0 + widths[current as usize], if right_going { fast } else { slow });
            let field = ink(WHITE.alpha(0.12)).fade(1.0 - 0.86 * bare);
            let row = El::row().key("places").h(32.0).access(Role::TabList, "Places");
            let row = row.paint(move |p, r| p.quad(Quad::new(rect(r.x + a, r.y, (b - a).max(8.0), r.h), field).radius(16.0)));
            ui.with(row, |ui| {
                for (p, w) in Place::ALL.into_iter().zip(widths) {
                    let id = ui.id(p.name());
                    let r = ui.response(id);
                    let hover = ui.ease(id.with("hover"), r.hovered, QUICK);
                    let on = ui.ease(id.with("on"), p == current, SMOOTH);
                    let el = El::row().key(p.name()).size(w, 32.0).centered().radius(16.0).sense(Sense::CLICK).cursor(Cursor::Pointer);
                    // Wherever one is: the microphone is being recorded, and here it can be stopped.
                    let records = p == Place::Studio && cx.state.recording.is_some();
                    let el = el.focusable(Takes::Activate).ring(1.0).access(Role::Tab, p.name()).access_with(|n| {
                        n.set_selected(p == current);
                        if records {
                            n.set_description("A recording is running")
                        }
                    });
                    let dot = ui.ease(id.with("records"), records, SNAPPY).clamp(0.0, 1.0);
                    ui.with(el, |ui| {
                        ui.add(El::text(p.name(), type_::BUTTON).color(ink(t.soft.lerp(t.text, hover.max(on)))));
                        if dot > 0.01 {
                            ui.add(El::row().key("dot").pin([Some(5.0), Some(3.0), None, None]).size(7.0, 7.0).radius(3.5).bg(t.bad).scale(dot).opacity(dot));
                        }
                    });
                    if r.clicked() {
                        self.go(p)
                    }
                }
            });
            ui.add(El::spacer());
            self.strip(ui, cx, &ink);
        });
    }

    /// Microphone, voice, output: three lights in the order in which the sound passes them.
    fn strip(&mut self, ui: &mut Ui, cx: &mut Cx, ink: &dyn Fn(Color) -> Color) {
        let (s, t) = (cx.state, ui.theme);
        let words = ui.size.x - ui.chrome.trailing > 940.0;
        let levels = [self.stage.mic, 0.0, self.stage.loud];
        ui.with(El::row().key("strip").h(32.0), |ui| {
            for part in 0..3 {
                let (name, _) = words::light(s, cx.seen, part);
                // Muted, the way out is closed, whatever its state.
                let l = if part == 2 && s.live.muted && s.strip[2] == Light::Green { Light::Dark } else { s.strip[part] };
                let id = ui.id(name);
                let r = ui.response(id);
                self.anchors[part] = r.rect;
                if part > 0 {
                    let on = s.live.on;
                    let k = ui.ease(id.with("link"), on, SMOOTH);
                    let c = ink(t.faint).fade(0.5 + 0.5 * k);
                    ui.add(El::canvas(18.0, 32.0, move |p, r| p.quad(Quad::new(rect(r.x + 4.0, r.center().y - 0.5, r.w - 8.0, 1.0), c))));
                }
                let hover = ui.ease(id.with("hover"), r.hovered || self.light == Some(part), QUICK);
                // Amber without a notice is only a voice that is getting ready.
                let trouble = l == Light::Red || l == Light::Amber && s.notices.iter().any(|n| n.problem.part() as usize == part);
                let bad = ui.ease(id.with("bad"), trouble, SNAPPY);
                let color = widgets::light_color(&t, l);
                let color = {
                    let [r, g, b, a] = ui.springs(id.with("color"), color.array(), color.array(), SMOOTH);
                    Color { r, g, b, a }
                };
                let level = levels[part];
                let el = El::row().key(name).h(32.0).radius(16.0).pad_xy(10.0, 0.0).gap(7.0);
                let el = el.bg(ink(WHITE).alpha(0.10 * hover).lerp(color.alpha(0.22), bad * 0.8)).sense(Sense::CLICK).cursor(Cursor::Pointer);
                let state = ["off", "working", "needs attention", "not working"][l as usize];
                let el = el.focusable(Takes::Activate).ring(1.0).access(Role::Button, name).access_with(|n| n.set_description(state));
                ui.with(el, |ui| {
                    // Colour is not the only sign. Off: a small dot. Getting ready: a ring. Working: a full dot that
                    // swells with the sound. Not as it should: a triangle. Not working: a disc with a cross.
                    let full = ui.ease(id.with("full"), l == Light::Green, SNAPPY);
                    let open = ui.ease(id.with("open"), l == Light::Amber && !trouble, SNAPPY);
                    let cross = l == Light::Red;
                    let sign = El::canvas(14.0, 14.0, move |p, r| {
                        let k = 1.0 - bad.clamp(0.0, 1.0);
                        if k > 0.02 {
                            let d = (5.0 + 3.0 * full + 4.5 * open + 3.0 * level) * k;
                            let at = rect(r.center().x - d * 0.5, r.center().y - d * 0.5, d, d);
                            p.quad(Quad::new(at, color.fade(1.0 - open.clamp(0.0, 1.0))).radius(d * 0.5).border(2.0, color));
                        }
                        if bad > 0.02 && cross {
                            let d = 14.5 * bad;
                            p.quad(Quad::new(rect(r.center().x - d * 0.5, r.center().y - d * 0.5, d, d), color).radius(d * 0.5));
                            p.icon(icon::CLOSE, r.center(), 10.5 * bad, 3.6, Color::lch(0.16, 0.05, 25.0))
                        } else if bad > 0.02 {
                            p.icon(icon::WARNING, r.center(), 14.0 * bad, 2.4, color)
                        }
                    });
                    ui.add(sign);
                    if words {
                        ui.add(El::text(name, type_::SMALL.weight(580.0)).color(ink(t.soft.lerp(t.text, hover.max(bad)))));
                    } else {
                        ui.add(El::icon([icon::MIC, icon::WAVES, icon::VOLUME][part], 14.5, ink(t.soft.lerp(t.text, hover.max(bad)))));
                    }
                });
                if !words {
                    ui.tooltip(&r, name)
                }
                if r.clicked() {
                    self.light = if self.light == Some(part) { None } else { Some(part) }
                }
            }
        });
    }

    /// What a light means right now, what fixes it, and the choice that belongs to it.
    fn lights(&mut self, ui: &mut Ui, cx: &mut Cx, _: f32) {
        for part in 0..3 {
            let (name, line) = words::light(cx.state, cx.seen, part);
            let key = ["light-microphone", "light-voice", "light-output"][part];
            let mut open = self.light == Some(part);
            let was = open;
            let anchor = self.anchors[part];
            widgets::drop_down(ui, key, anchor, 330.0, &mut open, |ui, close| {
                let s = cx.state;
                ui.with(El::col().w_full().pad(16.0).gap(13.0), |ui| {
                    let trouble = s.notices.iter().find(|n| n.problem.part() as usize == part);
                    ui.with(El::col().w_full().gap(3.0), |ui| {
                        ui.add(El::text(name, type_::TITLE).access(Role::Heading, name));
                        // What is wrong says itself.
                        if trouble.is_none_or(|n| n.problem.light() != Light::Red) {
                            ui.add(El::text(line, type_::BODY.wrap()).color(ui.theme.soft));
                        }
                    });
                    if let Some(n) = trouble {
                        let before = (cx.go, cx.open);
                        widgets::trouble(ui, cx, n, false);
                        *close |= before != (cx.go, cx.open);
                    }
                    match part {
                        0 => microphone(ui, cx, self.stage.mic),
                        1 => voice(ui, cx),
                        _ => output(ui, cx, close),
                    }
                });
            });
            if was && !open {
                self.light = None
            }
        }
    }

    // ---- the dock ---------------------------------------------------------------------------------

    /// Everywhere else the voice stays in reach: its form, what others hear, and the switches.
    fn dock(&mut self, ui: &mut Ui, cx: &mut Cx, at: Rect) {
        let away = self.place != Place::Voices;
        let Some(k) = ui.presence(Id::new("dock"), away, FLUID) else { return };
        let (s, t) = (cx.state, ui.theme);
        let l = &s.live;
        let el = El::row().key("dock").at(at.x, at.y).size(at.w, at.h).radius(at.h * 0.5).glass(t.glass(0.25));
        // It comes from below the window, and the name inside takes over from the one on the stage at once.
        let el = el.shadow(Shadow::new(BLACK.alpha(0.40), 20.0, 10.0)).shift(0.0, 90.0 * (1.0 - k));
        ui.with(el.pads([0.0, 11.0, 0.0, 64.0]).gap(8.0).sense(Sense::CLICK).access(Role::Group, "Your voice"), |ui| {
            ui.with(El::col().grow(1.0).gap(1.0), |ui| {
                let name = Stage::title(s);
                // As wide as the name: it grows out of the large one on the stage.
                ui.with(El::row().key("name").w_full().h(19.0), |ui| {
                    let el = El::row().key("own").h(19.0);
                    let el = if away { el.shared("voice-name", FLUID) } else { el };
                    ui.with(el, |ui| ui.add(El::text(name.clone(), type_::NAME).access(Role::Heading, name)));
                });
                let trouble = words::trouble(s);
                let (line, color) = match trouble {
                    Some(n) if n.problem.light() == Light::Red => (n.problem.title(), t.bad),
                    Some(n) => (n.problem.title(), t.warn),
                    None => (words::status(s), t.soft),
                };
                // It waits until the name has flown past.
                let came = ui.spring_from(Id::new("dock-line"), 0.0, 1.0, Motion::new(0.9, 1.0));
                ui.add(El::text(line, type_::SMALL).color(color).truncate().opacity(((came - 0.6) / 0.4).clamp(0.0, 1.0)));
            });
            if l.as_me {
                if Button::new("Back to the voice").height(38.0).selected(true).show(ui).clicked() {
                    cx.send(Command::SpeakAsMe(false))
                }
            } else if let Some(n) = words::trouble(s).filter(|n| words::acts(&n.problem))
                && Button::new(n.problem.fix().0).key("fix").height(38.0).show(ui).clicked()
            {
                cx.fix(n)
            }
            if l.on || l.muted {
                let (icon, label) = if l.muted { (icon::MIC_OFF, "Unmute") } else { (icon::MIC, "Mute") };
                if Button::new(label).key("mute").icon(icon).height(40.0).selected(l.muted).show(ui).clicked() {
                    cx.send(Command::Mute(!l.muted))
                }
            }
            if s.sound.is_none() && !l.on {
                if Button::new("Show voices").primary().height(40.0).show(ui).clicked() {
                    cx.go(Place::Voices)
                }
                return;
            }
            let (label, icon) = if l.on { ("Stop", icon::STOP) } else { ("Start", icon::PLAY) };
            if Button::new(label).icon(icon).primary().key("power").height(40.0).show(ui).clicked() {
                self.stage.power(cx, !l.on)
            }
        });
    }

    // ---- keys -------------------------------------------------------------------------------------

    /// Hears the original as long as C is down. It ends with the key, also if something has come in front since.
    fn compare(&mut self, ui: &mut Ui, cx: &Cx) {
        let l = &cx.state.live;
        let down = !cx.covered && ui.shortcut(|k| k.is_char('c') && k.mods.none() && !k.repeat);
        if down && l.on && matches!(l.hear, Hear::On | Hear::Late) {
            self.comparing = true;
            cx.send(Command::Compare(true))
        } else if self.comparing && !ui.holds('c') {
            self.comparing = false;
            cx.send(Command::Compare(false))
        }
    }

    fn keys(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let l = &cx.state.live;
        let plain = |c: char| move |k: &vc_ui::input::KeyPress| k.is_char(c) && k.mods.none() && !k.repeat;
        // In the studio Space plays the take, and R records.
        let studio = self.place == Place::Studio;
        if !(studio && self.studio.takes_keys(cx.state)) && ui.shortcut(|k| k.is(vc_ui::input::NamedKey::Space) && !k.repeat) && (l.on || cx.state.sound.is_some()) {
            self.stage.power(cx, !l.on)
        }
        if ui.shortcut(plain('m')) {
            cx.send(Command::Mute(!l.muted))
        }
        if ui.shortcut(plain('h')) {
            cx.send(hear_myself(cx.state))
        }
        if ui.shortcut(plain('s')) {
            self.go(Place::Voices);
            self.sound.open = !self.sound.open
        }
        if !studio && ui.shortcut(plain('r')) {
            self.sound.reset(ui, cx)
        }
        self.sound.undo(ui, cx);
        for (i, p) in Place::ALL.into_iter().enumerate() {
            let digit = char::from(b'1' + i as u8);
            if ui.shortcut(|k| k.is_char(digit) && k.mods.command()) {
                self.go(p)
            }
        }
        // As in every browser.
        let sizes = [Size::Normal, Size::Large, Size::Larger];
        let at = sizes.iter().position(|x| *x == cx.state.size).unwrap_or(0);
        let larger = ui.shortcut(|k| (k.is_char('+') || k.is_char('=')) && k.mods.command());
        let smaller = ui.shortcut(|k| k.is_char('-') && k.mods.command());
        let usual = ui.shortcut(|k| k.is_char('0') && k.mods.command());
        let to = if usual { 0 } else { (at + larger as usize).saturating_sub(smaller as usize).min(2) };
        if to != at {
            cx.send(Command::SetSize(sizes[to]))
        }
        if ui.shortcut(|k| k.is_char(',') && k.mods.command()) {
            self.go(Place::Settings)
        }
        if ui.shortcut(|k| matches!(&k.key, Key::Character(c) if c == "?")) {
            cx.open(Dialog::Keys)
        }
        if self.place != Place::Voices && ui.shortcut(|k| matches!(&k.key, Key::Character(c) if c == "/") || (k.is_char('f') && k.mods.command())) {
            self.go(Place::Voices);
            self.voices.find()
        }
        if self.place == Place::Voices && ui.shortcut(is_escape) && !(!self.voices.about_is_open() && self.sound.back()) {
            self.voices.back(cx);
        }
    }
}

// ---- what belongs to each light -------------------------------------------------------------------

/// A row in a list of devices.
fn row(ui: &mut Ui, key: usize, name: &str, note: &str, on: bool) -> bool {
    let id = ui.id(key);
    let r = ui.response(id);
    let hover = ui.ease(id.with("hover"), r.hovered, QUICK);
    let t = ui.theme;
    let el = El::row().key(key).w_full().h(if note.is_empty() { 34.0 } else { 44.0 }).radius(12.0).pad_xy(11.0, 0.0).gap(10.0).between();
    let el = el.bg(WHITE.alpha(0.05 + 0.07 * hover)).sense(Sense::CLICK).focusable(Takes::Activate).ring(2.0).cursor(Cursor::Pointer);
    ui.with(el.access(Role::RadioButton, name).access_toggled(on), |ui| {
        ui.with(El::col().grow(1.0), |ui| {
            ui.add(El::text(name.to_string(), type_::LABEL).truncate());
            if !note.is_empty() {
                ui.add(El::text(note.to_string(), type_::SMALL).color(t.text.alpha(0.82)).truncate());
            }
        });
        if on {
            ui.add(El::icon(icon::CHECK, 15.0, t.accent));
        }
    });
    r.clicked()
}

fn devices(ui: &mut Ui, label: &'static str, list: &[vc_core::state::Device], chosen: &Choice, now: Option<&String>) -> Option<Choice> {
    let mut pick = None;
    ui.with(El::col().key(label).w_full().gap(6.0).access(Role::RadioGroup, label), |ui| {
        ui.add(El::text(label, type_::SMALL.weight(600.0)).color(ui.theme.soft));
        let note = now.filter(|_| *chosen == Choice::System).map(|n| format!("Now {n}")).unwrap_or_default();
        if row(ui, 0, "Same as the system", &note, *chosen == Choice::System) {
            pick = Some(Choice::System)
        }
        for (i, d) in list.iter().enumerate() {
            let on = matches!(chosen, Choice::Device { uid, .. } if *uid == d.uid);
            // There is room for a few. The settings have all.
            if i >= 5 && !on {
                continue;
            }
            if row(ui, i + 1, &d.name, "", on) {
                pick = Some(Choice::Device { uid: d.uid.clone(), name: d.name.clone() })
            }
        }
    });
    pick
}

fn microphone(ui: &mut Ui, cx: &mut Cx, level: f32) {
    let d = &cx.state.devices;
    if d.microphone_now.is_some() {
        LevelMeter::new("Your voice comes in", level * 0.8).height(12.0).show(ui);
    }
    if let Some(c) = devices(ui, "Listen to", &d.inputs, &d.microphone, d.microphone_now.as_ref()) {
        cx.send(Command::Microphone(c))
    }
}

fn voice(ui: &mut Ui, cx: &mut Cx) {
    let l = &cx.state.live;
    if l.step > 0 && Button::new("Less delay").show(ui).clicked() {
        cx.send(Command::LessDelay)
    }
}

fn output(ui: &mut Ui, cx: &mut Cx, close: &mut bool) {
    let s = cx.state;
    if let Some(ms) = s.live.delay_ms {
        ui.add(El::text(format!("Your voice arrives {ms} ms after you speak: {}.", words::delay(ms)), type_::SMALL.wrap()).color(ui.theme.soft));
    }
    if matches!(s.setup, MicSetup::Ready { .. } | MicSetup::Outdated { .. }) && Button::new("Use it in my apps").show(ui).clicked() {
        cx.open(Dialog::Guide);
        *close = true
    }
    let d = &s.devices;
    if let Some(c) = devices(ui, "Hear myself in", &d.outputs, &d.headphones, d.headphones_now.as_ref()) {
        cx.send(Command::Headphones(c))
    }
}

//! My voices: what the user has made, and the two ways to make more.

use super::{
    Cx, Screen,
    blend::{Blend, Kept},
    clone::{Copy, honest},
    flow::{self, Form, pearl},
    voices::{Act, Card, Heard, is_escape, pitch_line, play, sentence},
};
use crate::words;
use std::sync::Arc;
use vc_core::{
    Command, Problem, State,
    state::{Progress as Work, Side, Way},
};
use vc_ui::{
    input::{Cursor, NamedKey as K},
    prelude::*,
    voice::{Blob, Look, Pose, Traits, look},
};
use vc_voice::{Kind as Origin, Voice, VoiceId};

/// The room for one's own voices, and what can be opened in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Room {
    #[default]
    Shelf,
    Blend,
    Copy,
}

#[derive(Default)]
pub struct Mine {
    room: Room,
    pub blend: Blend,
    copy: Copy,
    cursor: usize,
    /// The voice whose page is open, or was: it has to be seen leaving.
    page: Option<VoiceId>,
    open: bool,
    /// What is typed as its new name.
    name: String,
    /// Asked once more before it is gone.
    sure: bool,
    /// The last picture this was in.
    drawn: u64,
    /// A new voice whose form flies to its card.
    flight: Option<Flight>,
}

struct Flight {
    /// Unknown until the core has made it.
    voice: Option<VoiceId>,
    /// What it will be called, the user's voices before, and the newest notice: whichever comes next tells
    /// whether it has worked.
    name: String,
    before: Vec<VoiceId>,
    said: u64,
    form: Form,
    /// The voice is the copy of a person: its page opens when it has landed, and says how close it comes.
    copy: bool,
    /// Its card has been drawn, so it knows where to go.
    aimed: bool,
    landed: bool,
}

impl Mine {
    pub fn room(&self) -> Room {
        self.room
    }
    pub fn enter(&mut self, cx: &Cx, r: Room) {
        if r == Room::Copy && self.room != r {
            self.copy.start(cx.state)
        }
        self.room = r
    }

    /// Another place is open: nothing goes on here unseen.
    pub fn away(&mut self, cx: &Cx) {
        self.blend.away(cx);
        self.copy.away(cx);
    }

    fn back(&mut self, cx: &Cx) {
        match self.room {
            Room::Blend => self.blend.away(cx),
            // Also one that is being made: nobody should wonder later where it comes from.
            Room::Copy => cx.send(Command::CloneCancel),
            Room::Shelf => {}
        }
        self.room = Room::Shelf
    }
}

/// Whether the user's own sentence is being played, or prepared, in this voice and this way.
fn heard(s: &State, id: &VoiceId, way: Way) -> Option<Heard> {
    let sample = s.library.sample.as_ref()?;
    let take = s.takes.iter().find(|t| t.id == *sample)?;
    let mine = |i: usize| take.versions.get(i).filter(|v| v.sound.voice == *id && v.way == way);
    if s.player.playing && s.player.take.as_ref() == Some(sample) && matches!(s.player.side, Side::Version(i) if mine(i).is_some()) {
        return Some(Heard::Playing);
    }
    (0..take.versions.len()).filter_map(mine).find_map(|v| match v.progress {
        Work::Waiting => Some(Heard::Preparing(0.0)),
        Work::Working(x) => Some(Heard::Preparing(x)),
        _ => None,
    })
}

/// A copy is one person in files and another one live, so both can be heard.
fn both_ways(ui: &mut Ui, cx: &mut Cx, id: &VoiceId) -> bool {
    let mut asks = false;
    ui.with(El::row().key("both").w_full().gap(9.0), |ui| {
        for (way, label) in [(Way::Natural, "Hear it in a file"), (Way::AsLive, "Hear it live")] {
            let now = heard(cx.state, id, way);
            ui.with(El::row().key(label).grow(1.0), |ui| {
                let (words, icon) = match now {
                    Some(Heard::Playing) => ("Stop", icon::STOP),
                    Some(Heard::Preparing(_)) => ("One moment", icon::PLAY),
                    None => (label, icon::PLAY),
                };
                if !Button::new(words).key("go").icon(icon).wide().show(ui).clicked() {
                    return;
                }
                match now {
                    _ if cx.state.library.sample.is_none() => {
                        cx.open(super::Dialog::Read);
                        asks = true
                    }
                    Some(Heard::Playing) => cx.send(Command::Pause),
                    Some(Heard::Preparing(_)) => {}
                    None => cx.send(Command::PreviewAs(id.clone(), way)),
                }
            });
        }
    });
    asks
}

fn made_here(cx: &Cx) -> Vec<Arc<Voice>> {
    let mut v: Vec<_> = cx.state.library.voices.iter().filter(|v| matches!(v.info.kind, Origin::Cloned | Origin::Blended)).cloned().collect();
    // The newest first.
    v.reverse();
    v
}

impl Screen for Mine {
    fn ui(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let area = cx.area;
        if self.room != Room::Shelf && !cx.covered && ui.shortcut(is_escape) {
            self.back(cx)
        }
        // Coming from another place, everything is simply there.
        let fresh = ui.frame_number() > self.drawn + 1;
        self.drawn = ui.frame_number();
        // From here on positions are those of the window, for the forms and for the pointer.
        ui.with(El::col().key("mine").at(-area.x, -area.y).size(ui.size.x, ui.size.y), |ui| {
            for r in [Room::Shelf, Room::Blend, Room::Copy] {
                let id = Id::new("room").with(r as usize);
                if fresh && r == self.room {
                    ui.snap_spring(id, [1.0], FLUID)
                }
                let Some(p) = ui.presence(id, self.room == r, Motion::new(0.50, 1.0)) else { continue };
                let k = ((p - 0.36) / 0.64).clamp(0.0, 1.0);
                if k <= 0.001 && r != self.room {
                    continue;
                }
                // The shelf steps back while something lies in front of it.
                let zoom = if r == Room::Shelf { 1.0 - 0.03 * (1.0 - k) } else { 1.03 - 0.03 * k };
                ui.with(El::col().key(("room", r as usize)).cover().opacity(k).scale(zoom), |ui| match r {
                    Room::Shelf => self.shelf(ui, cx, area),
                    Room::Blend => {
                        if let Some(Kept { name, form }) = self.blend.ui(ui, cx, area, k) {
                            let before = made_here(cx).iter().map(|v| v.info.id.clone()).collect();
                            let said = cx.state.notices.iter().map(|n| n.id).max().unwrap_or(0);
                            self.flight = Some(Flight { voice: None, name, before, said, form, copy: false, aimed: false, landed: false });
                            self.room = Room::Shelf;
                        }
                    }
                    Room::Copy => {
                        if let Some((voice, form)) = self.copy.ui(ui, cx, area, k) {
                            self.flight = Some(Flight { voice: Some(voice), name: String::new(), before: Vec::new(), said: 0, form, copy: true, aimed: false, landed: false });
                            self.room = Room::Shelf
                        }
                    }
                });
            }
            self.header(ui, cx, area);
            self.fly(ui, cx);
        });
        self.details(ui, cx);
    }
}

impl Mine {
    /// The way back, and where we are.
    fn header(&mut self, ui: &mut Ui, cx: &mut Cx, area: Rect) {
        let inside = self.room != Room::Shelf;
        let Some(k) = ui.presence(Id::new("mine-back"), inside, FLUID) else { return };
        let title = match self.room {
            Room::Copy => "Copy a voice",
            _ => "Blend voices",
        };
        let mut back = false;
        ui.with(El::row().key("header").at(area.x + 16.0, area.y + 4.0).h(38.0).gap(6.0).opacity(k).shift(-14.0 * (1.0 - k), 0.0), |ui| {
            let r = Button::new("My voices").kind(Kind::Plain).icon(vc_ui::icon::Icon { path: "M15 18l-6-6l6-6", ..icon::CHEVRON_RIGHT }).height(34.0).show(ui);
            back = r.clicked();
            if inside {
                ui.add(El::text(title, type_::TITLE).access(Role::Heading, title));
            }
        });
        if back {
            self.back(cx)
        }
    }

    /// The two ways to make a voice, large while there is nothing else, and one's own voices.
    fn shelf(&mut self, ui: &mut Ui, cx: &mut Cx, area: Rect) {
        let own = made_here(cx);
        let small = area.w < 1000.0;
        let none = own.is_empty() && self.flight.is_none();
        // Large and side by side, or stacked at the left.
        let (pad, gap) = (24.0, 14.0);
        let top = area.y + 8.0;
        let wide = ((area.w - 2.0 * pad - gap) * 0.5).min(440.0);
        let high = (area.h - 110.0).min(430.0);
        let y0 = area.y + (area.h - high) * 0.5 + 34.0;
        let column = if small { 236.0 } else { 300.0 };
        let half = ((area.h - 20.0 - gap) * 0.5).min(250.0);
        let place = |i: usize| {
            if none { rect(area.center().x - wide - gap * 0.5 + i as f32 * (wide + gap), y0, wide, high) } else { rect(area.x + pad, top + i as f32 * (half + gap), column, half) }
        };
        let a4 = |r: Rect| [r.x, r.y, r.w, r.h];
        let tiles = [0, 1].map(|i| {
            let [x, y, w, h] = ui.springs(Id::new("maker").with(i), a4(place(i)), a4(place(i)), Motion::new(0.62, 0.86).px());
            rect(x, y, w, h)
        });
        let intro = ui.ease(Id::new("mine-intro"), none, SMOOTH);
        if intro > 0.01 {
            let title = "Voices nobody else has";
            let el = El::col().key("intro").at(area.x, y0 - if small { 58.0 } else { 78.0 }).w(area.w).items(AlignItems::CENTER).opacity(intro);
            let size = if small { 40.0 } else { 54.0 };
            ui.with(el, |ui| ui.add(El::text(title, TextStyle { size, ..type_::HERO }).access(Role::Heading, title)));
        }
        if maker(ui, cx, tiles[0], "Blend voices", "Push two or more together until you like what you hear.", true) {
            self.enter(cx, Room::Blend)
        }
        if maker(ui, cx, tiles[1], "Copy a voice", "Yours, or that of someone who is here and says yes.", false) {
            self.enter(cx, Room::Copy)
        }
        if !none {
            let x = area.x + pad + column + 22.0;
            let shown = ui.spring_from(Id::new("mine-grid"), 0.0, 1.0, FLUID);
            ui.with(El::col().key("own").at(x, area.y).size(area.right() - x - 14.0, area.h).opacity(shown), |ui| self.grid(ui, cx, &own));
        }
    }

    fn grid(&mut self, ui: &mut Ui, cx: &mut Cx, own: &[Arc<Voice>]) {
        let s = cx.state;
        self.cursor = self.cursor.min(own.len().saturating_sub(1));
        let chosen = s.sound.as_ref().map(|x| x.voice.clone());
        let names: Vec<String> = own.iter().map(|v| format!("{}, {}", v.info.name, v.info.tagline)).collect();
        let keys: Vec<usize> = own.iter().map(|v| cx.art.index(&v.info.id).unwrap_or(0)).collect();
        let scale = ui.scale;
        let mut act = None;
        let flying = self.flight.as_ref().filter(|f| !f.landed).and_then(|f| f.voice.clone());
        let grid = Grid::new("My voices", own.len()).columns(150.0, |w| w * 1.16).gap(14.0).pads([8.0, 10.0, 24.0, 8.0]).fade_edges([8.0, 0.0, 24.0, 0.0]);
        let event = grid.current(Some(self.cursor)).names(move |i| names[i].clone()).keys(move |i| keys[i]).show(ui, El::col().w_full().grow(1.0), |ui, cell| {
            let v = &own[cell.index];
            let id = &v.info.id;
            if flying.as_ref() == Some(id) {
                // Its form is on the way here.
                if let Some(f) = &mut self.flight {
                    let (c, r) = vc_ui::voice::VoiceArt::framing(cx.art.form(id).map_or(0, |f| f.seed), cell.w, cell.h);
                    if cell.response.rect.w > 0.0 {
                        f.form.go(cell.response.rect.origin() + c, r);
                        f.aimed = true
                    }
                }
            }
            let card = Card { id, voice: v, label: None, picked: chosen.as_ref() == Some(id), hidden: flying.as_ref() == Some(id), landing: false, pose: Pose::default(), scale };
            if let Some(a) = card.ui(ui, cx, cell) {
                act = Some(a)
            }
        });
        match act {
            Some(Act::Favourite(v, on)) => cx.send(Command::Favourite(v, on)),
            Some(Act::Play(v)) => play(cx, &v),
            Some(Act::About(v)) => self.show(cx, v),
            None => {
                if let Some(i) = event.clicked {
                    cx.send(Command::Choose(own[i].info.id.clone()))
                }
            }
        }
        if let Some(i) = event.moved.or(event.clicked) {
            self.cursor = i
        }
        // The same letters as in the library.
        let focused = own.get(self.cursor).filter(|_| self.room == Room::Shelf && !cx.covered).map(|v| v.info.id.clone());
        if let Some(v) = focused {
            if ui.shortcut(|k| k.is_char('i') && k.mods.none()) {
                self.show(cx, v.clone())
            }
            if ui.shortcut(|k| k.is_char('p') && k.mods.none()) {
                play(cx, &v)
            }
            if ui.shortcut(|k| k.is_char('f') && k.mods.none()) {
                cx.send(Command::Favourite(v.clone(), !s.library.favourites.contains(&v)))
            }
        }
    }

    fn show(&mut self, cx: &Cx, v: VoiceId) {
        self.name = words::name_of(cx.state, &v);
        (self.page, self.open, self.sure) = (Some(v), true, false)
    }

    /// A form that has just become a voice goes to its card.
    fn fly(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let Some(f) = &mut self.flight else { return };
        if f.voice.is_none() {
            f.voice = made_here(cx).iter().map(|v| &v.info.id).find(|v| !f.before.contains(v)).cloned();
            if f.voice.is_some() {
                ui.toast(Tone::Good, format!("{} is yours", f.name))
            } else {
                // It could not be made. A notice says why, and the form goes.
                f.landed |= cx.state.notices.iter().any(|n| n.id > f.said && matches!(n.problem, Problem::CannotDo(_)))
            }
        }
        let look = f.voice.as_ref().and_then(|v| cx.art.form(v)).map(|x| x.look);
        if let Some(l) = look {
            f.form.become_(&l)
        }
        f.form.at.motion = Motion::new(0.62, 0.82).px();
        f.form.step(ui, 0.0);
        let to = f.form.at.to;
        f.landed |= f.aimed && (f.form.center() - vec2(to[0], to[1])).length() < 3.0;
        // The card fades in below while the form goes out above it.
        f.form.show(!f.landed);
        flow::paint(ui, "flight", cx.art.shaders, vec![f.form.blob()], 1.0);
        if f.form.is_gone() {
            let new = self.flight.take().filter(|f| f.copy).and_then(|f| f.voice);
            if let Some(v) = new.filter(|_| self.room == Room::Shelf && !cx.covered) {
                self.show(cx, v)
            }
        } else if !f.aimed {
            ui.wake_in(0.1)
        }
    }

    /// Everything about one of the user's voices: its name to change, where it comes from, and the way out.
    fn details(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let Some(id) = self.page.clone() else { return };
        let Some(v) = cx.art.voice(&id).cloned() else {
            (self.page, self.open) = (None, false);
            return;
        };
        let mut open = self.open;
        let (mut rename, mut delete) = (false, false);
        let title = if v.info.kind == Origin::Cloned { "A copy you made" } else { "A blend you made" };
        Sheet::new(title).width(470.0).show(ui, &mut open, |ui, close| {
            let (s, t) = (cx.state, ui.theme);
            if self.sure {
                let ask = format!("Delete {}? It cannot be brought back.", v.info.name);
                ui.add(El::text(ask.clone(), type_::BODY.wrap()).color(t.soft).access(Role::Alert, ask));
                ui.with(El::row().w_full().gap(9.0).pads([8.0, 0.0, 0.0, 0.0]), |ui| {
                    ui.add(El::spacer());
                    if Button::new("Keep it").show(ui).clicked() {
                        self.sure = false
                    }
                    // Nothing else here is red, so nobody presses it by habit.
                    ui.theme.accent = t.bad;
                    delete = Button::new("Delete it").primary().show(ui).clicked();
                    ui.theme.accent = t.accent;
                });
                return;
            }
            ui.with(El::row().w_full().gap(14.0), |ui| {
                let chip = cx.art.chip(ui, cx.gfx, &id, 58.0);
                ui.add(chip);
                ui.with(El::col().grow(1.0).gap(5.0), |ui| {
                    ui.add(El::text("Name", type_::SMALL.weight(600.0)).color(t.soft));
                    TextField::new("Name of this voice").show(ui, &mut self.name);
                });
            });
            pitch_line(ui, v.info.pitch, s.own_pitch);
            let copy = v.info.kind == Origin::Cloned;
            // How close it comes follows below, in more words than its card has.
            let about = if copy { "Made on this computer from a recording.".into() } else { sentence(&v.info.about) };
            ui.add(El::text(format!("{about} {}.", words::compared(v.info.pitch, s.own_pitch)), type_::BODY.wrap()).color(t.soft));
            if copy {
                honest(ui);
                *close |= both_ways(ui, cx, &id)
            }
            let p = &v.info.provenance;
            ui.scroll_y(El::col().key("facts").w_full().max_h((ui.size.y - if copy { 540.0 } else { 440.0 }).clamp(if copy { 60.0 } else { 90.0 }, 230.0)).gap(6.0).pads([0.0, 0.0, 14.0, 0.0]).fade_edges([0.0, 0.0, 14.0, 0.0]), |ui| {
                for (k, text) in [("Source", &p.source), ("Consent", &p.consent), ("Licence", &p.license), ("Credit", &p.attribution)] {
                    if text.trim().is_empty() {
                        continue;
                    }
                    ui.with(El::row().key(k).w_full().gap(12.0).items(AlignItems::START), |ui| {
                        ui.add(El::text(k, type_::SMALL.weight(600.0)).color(t.soft).w(58.0));
                        ui.add(El::text(sentence(text), type_::SMALL.wrap()).grow(1.0));
                    });
                }
            });
            ui.with(El::row().w_full().gap(9.0).pads([6.0, 0.0, 0.0, 0.0]), |ui| {
                self.sure = Button::new("Delete").kind(Kind::Plain).flush_start().show(ui).clicked();
                ui.add(El::spacer());
                if !copy && Button::new("Listen").icon(icon::PLAY).show(ui).clicked() {
                    play(cx, &id);
                    *close |= s.library.sample.is_none()
                }
                let changed = !self.name.trim().is_empty() && self.name.trim() != v.info.name;
                if changed {
                    rename = Button::new("Save name").primary().key("main").show(ui).clicked();
                    *close |= rename
                } else if Button::new("Use this voice").primary().key("main").show(ui).clicked() {
                    cx.send(Command::Choose(id.clone()));
                    *close = true
                }
            });
            // Enter in the field saves, as everywhere.
            if ui.shortcut(|k| k.is(K::Enter)) && self.name.trim() != v.info.name && !self.name.trim().is_empty() {
                (rename, *close) = (true, true)
            }
        });
        if rename {
            cx.send(Command::RenameVoice(id.clone(), self.name.trim().into()))
        }
        if delete {
            cx.send(Command::DeleteVoice(id));
            ui.toast(Tone::Plain, format!("{} is gone", v.info.name));
            open = false
        }
        self.open = open
    }
}

/// A way to make a voice: a small stage with the forms acting out what will happen.
fn maker(ui: &mut Ui, cx: &mut Cx, at: Rect, name: &'static str, line: &'static str, blend: bool) -> bool {
    let id = ui.id(name);
    let r = ui.response(id);
    let hover = ui.spring(id.with("hover"), (r.hovered || r.focus_visible) as u8 as f32, Motion::new(0.75, 0.72));
    let press = ui.spring(id.with("press"), r.pressed as u8 as f32, Motion::new(0.22, 0.7));
    let t = ui.theme;
    let art = cx.art.shaders;
    let el = El::col().key(name).at(at.x, at.y).size(at.w, at.h).radius(28.0).bg(BLACK.alpha(0.20).lerp(WHITE.alpha(0.05), hover.clamp(0.0, 1.0)));
    let el = el.edge(WHITE.alpha(0.13 + 0.12 * hover), WHITE.alpha(0.03)).sense(Sense::CLICK).focusable(Takes::Activate).ring(3.0).cursor(Cursor::Pointer).scale(1.0 - 0.015 * press);
    let words = if at.h < 220.0 { 74.0 } else { 88.0 };
    ui.with(el.clip().access(Role::Button, name), |ui| {
        ui.add(El::row().key("forms").cover().paint(move |p, r| {
            let room = r.h - words;
            let c = vec2(r.center().x, r.y + 10.0 + room * 0.5);
            let size = (room * 0.30).min(r.w * 0.16);
            let form = |hz: f32, seed: u32, breath: f32| look(&Traits { hz, breath, grit: 0.0, bright: 0.65 }, seed, 0.0);
            let pose = |phase: f32| Pose { live: 0.6, slow: phase, wave: phase * 2.0 + 1.6 * hover, presence: 1.0, level: 0.10 * hover };
            let blob = |look: Look, at: Vec2, radius: f32, phase: f32| Blob { look, pose: pose(phase), center: at, radius };
            let blobs = if blend {
                // Apart by a neck; somebody comes near, and they become one.
                let d = size * (1.42 - 0.52 * hover);
                vec![blob(form(98.0, 7, 0.2), c + vec2(-d, 0.10 * d), size * 0.98, 1.0), blob(form(228.0, 12, 0.1), c + vec2(d, -0.12 * d), size * 0.90, 4.0), blob(form(150.0, 4, 0.3), c + vec2(0.05 * d, 0.30 * d - size * 0.2), size * 0.46, 2.5)]
            } else {
                // One without colour, and its copy, which takes on more of it.
                let own = form(196.0, 20, 0.2);
                let d = size * 1.02;
                let mut l = pearl(own).pack();
                l.iter_mut().zip(own.pack()).for_each(|(a, b)| *a += (b - *a) * (0.72 + 0.28 * hover));
                vec![blob(pearl(own), c - vec2(d, 0.0), size * 0.94, 3.0), blob(Look::unpack(&l), c + vec2(d * (1.0 + 0.22 * hover), 0.0), size * (0.88 + 0.10 * hover), 3.0)]
            };
            art.paint_flow(p, &blobs, size * 0.55);
        }));
        ui.with(El::col().pin([None, Some(20.0), Some(18.0), Some(20.0)]).gap(3.0), |ui| {
            ui.add(El::text(name, type_::TITLE));
            ui.add(El::text(line, type_::SMALL.wrap()).color(t.soft));
        });
    });
    r.clicked()
}

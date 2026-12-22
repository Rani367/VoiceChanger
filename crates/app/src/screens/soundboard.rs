//! Soundboard: sounds that others hear together with the voice. Every sound draws its own picture: its
//! course runs around a circle like a clock, loud parts reach far, and the colour is the pitch.

use super::{
    Cx, Screen,
    shortcut::{self, Shortcuts},
};
use crate::{
    platform::Pick,
    widgets::{Echo, chip, choose},
};
use std::{collections::HashMap, f32::consts::TAU, sync::Arc};
use vc_core::{
    Command, State,
    keys::HotAction,
    state::{Pad, Silent, Volumes},
};
use vc_ui::{
    color::hue_of_pitch,
    input::{Cursor, NamedKey},
    prelude::*,
};

/// The narrowest a pad may get, and the space between two.
const LEAST: f32 = 136.0;
const GAP: f32 = 12.0;
const PANEL: f32 = 284.0;
const UNDO: &str = "Undo delete sound";

/// A pad that follows the pointer.
struct Drag {
    id: u32,
    /// Where the pointer holds it.
    grip: Vec2,
    /// It has really been moved: letting go is not a click.
    moved: bool,
}

#[derive(Default)]
pub struct Soundboard {
    /// The group that is shown. `None`: all sounds.
    group: Option<String>,
    drag: Option<Drag>,
    /// The pad that was put down just now.
    dropped: Option<u32>,
    order: Echo<Vec<u32>>,
    /// The pad that is being edited, and its name while it is typed.
    edit: Option<u32>,
    /// The panel lies over the pads in a small window.
    panel: bool,
    volumes: Echo<Volumes>,
    details: Echo<Pad>,
    keys: Shortcuts,
    /// When each pad began to play, by how often it has.
    began: HashMap<u32, (u32, f64)>,
    known: usize,
}

/// The colour of a sound as a whole.
fn hue(p: &Pad) -> f32 {
    let (sum, all) = p.contour.iter().fold((0.0, 0.0), |(s, a), [loud, high]| (s + loud * high, a + loud));
    hue_of_pitch(if all > 0.0 { sum / all } else { 0.6 })
}

/// Pads in the order in which they are shown, and the place of `id` in the whole list if it lands before
/// or after its new neighbours.
fn place_in_all(all: &[u32], shown: &[u32], id: u32) -> usize {
    let rest: Vec<u32> = all.iter().copied().filter(|x| *x != id).collect();
    let at = |x: Option<&u32>| x.and_then(|x| rest.iter().position(|r| r == x));
    let i = shown.iter().position(|x| *x == id).unwrap_or(0);
    at(shown.get(i + 1)).or_else(|| at(i.checked_sub(1).and_then(|i| shown.get(i))).map(|i| i + 1)).unwrap_or(rest.len())
}

fn add(cx: &Cx) {
    cx.pick(Pick::Sounds, |files| files.into_iter().map(Command::AddPad).collect())
}

impl Screen for Soundboard {
    fn ui(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let s = cx.state;
        let (w, h) = (cx.area.w, cx.area.h);
        let small = w < 1000.0;
        let edge = if small { 16.0 } else { 24.0 };
        let region = ui.id("board");
        for f in ui.files(region) {
            cx.send(Command::AddPad(f))
        }
        // Everywhere on the page: there is nothing else to do with a sound here.
        let el = El::col().key("board").size(w, h).sense(Sense::FILES);
        ui.with(el, |ui| {
            let some = ui.ease(Id::new("board-some"), !s.board.pads.is_empty(), FLUID).clamp(0.0, 1.0);
            let aside = 1.0 - ui.ease(Id::new("board-aside"), !ui.files_over.is_empty(), SMOOTH);
            if some < 0.6 {
                let el = El::col().key("empty").at(0.0, 0.0).size(w, h).centered().opacity((1.0 - 1.6 * some) * aside).scale(1.0 - 0.05 * some);
                ui.with(el, |ui| nothing_yet(ui, cx));
            }
            if some > 0.001 {
                let beside = if small { 0.0 } else { PANEL + 26.0 };
                let at = rect(edge, 6.0, w - 2.0 * edge - beside, h - 6.0);
                let el = El::col().key("pads").at(at.x, at.y).size(at.w, at.h).opacity(some * aside);
                ui.with(el, |ui| {
                    self.bar(ui, cx, small, at.w);
                    self.pads(ui, cx, at.w, at.h - 44.0, edge);
                });
                self.side(ui, cx, small, rect(w - edge - PANEL, 6.0, PANEL, h - 12.0), some * aside);
            }
            self.drop(ui, cx);
        });
        self.keys(ui, cx);
        if ui.toast_action(UNDO) {
            cx.send(Command::RestorePad)
        }
    }
}

impl Soundboard {
    // ---- above the pads ---------------------------------------------------------------------------

    fn groups(&self, s: &State) -> Vec<String> {
        let mut all: Vec<String> = s.board.pads.iter().map(|p| p.folder.clone()).filter(|f| !f.is_empty()).collect();
        all.sort();
        all.dedup();
        all
    }

    fn bar(&mut self, ui: &mut Ui, cx: &mut Cx, small: bool, w: f32) {
        let s = cx.state;
        let groups = self.groups(s);
        if self.group.as_ref().is_some_and(|g| !groups.contains(g)) {
            self.group = None
        }
        let playing = s.board.pads.iter().filter(|p| p.playing).count();
        ui.with(El::row().key("bar").w_full().h(38.0).gap(7.0), |ui| {
            if groups.is_empty() {
                ui.add(El::text("Click to play, drag to arrange", type_::SMALL).color(ui.theme.soft).grow(1.0));
            } else if groups.iter().map(|g| ui.measure(g, &type_::BUTTON).x + 31.0).sum::<f32>() > w - 390.0 {
                // Too many to lie side by side.
                let mut i = self.group.as_ref().and_then(|g| groups.iter().position(|x| x == g));
                ui.with(El::row().key("groups").grow(1.0), |ui| {
                    if choose(ui, "Group", Some("All"), &groups, &mut i) {
                        self.group = i.map(|i| groups[i].clone())
                    }
                });
            } else {
                ui.with(El::row().key("groups").grow(1.0).gap(7.0), |ui| {
                    if chip(ui, "all sounds", "All", None, self.group.is_none()).clicked() {
                        self.group = None
                    }
                    for g in &groups {
                        if chip(ui, g, g, None, self.group.as_ref() == Some(g)).clicked() {
                            self.group = Some(g.clone())
                        }
                    }
                });
            }
            let k = ui.ease(Id::new("board-stop"), playing > 0, SNAPPY);
            if k > 0.01 {
                ui.with(El::row().key("stop").opacity(k).scale(0.9 + 0.1 * k), |ui| {
                    if Button::new("Stop all sounds").icon(icon::STOP).selected(true).height(34.0).show(ui).clicked() {
                        cx.send(Command::StopSounds)
                    }
                });
            }
            if small {
                // The panel opens over its button.
                let k = ui.ease(Id::new("board-volume"), self.panel, QUICK);
                ui.with(El::row().key("volume").opacity(1.0 - k), |ui| {
                    if Button::new("Volume").icon(icon::VOLUME).height(34.0).show(ui).clicked() {
                        (self.panel, self.edit) = (true, None)
                    }
                });
            }
        });
    }

    // ---- the pads ---------------------------------------------------------------------------------

    /// `rim` is the room around the pads for the light of those that play.
    fn pads(&mut self, ui: &mut Ui, cx: &mut Cx, w: f32, h: f32, rim: f32) {
        let s = cx.state;
        let all: Vec<u32> = s.board.pads.iter().map(|p| p.id).collect();
        let mut order = self.order.get(&all, ui.time);
        // A sound that has just come or gone counts more than an order that is on its way.
        if order.len() != all.len() || order.iter().any(|x| !all.contains(x)) {
            (order, self.order) = (all.clone(), Echo::default())
        }
        let pad = |id: u32| s.board.pads.iter().find(|p| p.id == id);
        let mut shown: Vec<u32> = order.iter().copied().filter(|id| self.group.is_none() || pad(*id).is_some_and(|p| Some(&p.folder) == self.group.as_ref())).collect();

        let cols = ((w + GAP) / (LEAST + GAP)).floor().max(1.0);
        let each = (w - GAP * (cols - 1.0)) / cols;
        let (dx, dy) = (each + GAP, each * 1.04 + GAP);
        let place = |i: usize| vec2(rim + (i % cols as usize) as f32 * dx, 12.0 + (i / cols as usize) as f32 * dy);
        let rows = (shown.len() + 1).div_ceil(cols as usize) as f32;
        let base = Id::new("pad");
        let list = ui.id("sounds");
        let view = ui.rect(list);
        if shown.len() > self.known && self.known > 0 {
            // The new one is at the end: show it.
            ui.scroll(list, |s| s.glide_to((12.0 + rows * dy + 16.0 - h).max(0.0), FLUID))
        }
        self.known = shown.len();

        let offset = ui.scroll(list, |s| s.offset());
        let mut held = None;
        // Letting go of a pad that was moved is not a click on it.
        self.dropped = None;
        if let Some(d) = &mut self.drag {
            let r = ui.response(base.with(d.id as usize));
            d.moved |= r.pressed && ui.pointer.is_some_and(|p| (p - view.origin() + vec2(0.0, offset) - d.grip - ui_place(&shown, d.id, &place)).length() > 7.0);
            if let Some(p) = ui.pointer.filter(|_| d.moved && r.pressed) {
                let at = p - view.origin() + vec2(0.0, offset) - d.grip;
                held = Some(at);
                // The others make room where it would land.
                let (c, l) = (((at.x - rim + dx * 0.5) / dx).floor().clamp(0.0, cols - 1.0), ((at.y - 12.0 + dy * 0.5) / dy).floor().max(0.0));
                let to = ((l * cols + c) as usize).min(shown.len().saturating_sub(1));
                if let Some(from) = shown.iter().position(|x| *x == d.id).filter(|f| *f != to) {
                    let x = shown.remove(from);
                    shown.insert(to, x);
                    let to = place_in_all(&order, &shown, d.id);
                    order.retain(|x| *x != d.id);
                    order.insert(to, d.id);
                    self.order.set(order.clone(), ui.time)
                }
                // Near an end the list follows.
                let push = (p.y - view.bottom() + 46.0).max(0.0) - (view.y + 46.0 - p.y).max(0.0);
                if push != 0.0 {
                    let by = push * 9.0 * ui.dt;
                    ui.scroll(list, |s| {
                        let to = (s.offset() + by).clamp(0.0, s.max);
                        s.jump(to)
                    });
                }
                self.order.set(order.clone(), ui.time);
                ui.animate()
            }
            if !r.pressed {
                if d.moved {
                    self.dropped = Some(d.id);
                    let to = place_in_all(&all, &shown, d.id);
                    cx.send(Command::MovePad { id: d.id, to });
                    self.order.set(order.clone(), ui.time)
                }
                self.drag = None
            }
        }

        let el = El::row().key("sounds").at(-rim, 44.0).size(w + 2.0 * rim, h).fade_edges([12.0, 0.0, 26.0, 0.0]).access(Role::ListBox, "Sounds");
        ui.scroll_y(el, |ui| {
            ui.add(El::row().key("all").at(0.0, 0.0).size(1.0, 12.0 + rows * dy + 16.0));
            for (i, id) in shown.iter().enumerate() {
                let Some(p) = pad(*id) else { continue };
                let home = place(i);
                let me = base.with(*id as usize);
                let mine = held.filter(|_| self.drag.as_ref().is_some_and(|d| d.id == *id));
                let to = mine.unwrap_or(home);
                let m = if mine.is_some() { Motion::new(0.05, 1.0).px() } else { FLUID.px() };
                let [x, y] = ui.springs(me.with("at"), [to.x, to.y], [to.x, to.y], m);
                if y + dy < offset - 20.0 || y > offset + h + 20.0 {
                    continue;
                }
                self.pad(ui, cx, p, me, rect(x, y, each, dy - GAP), mine.is_some(), (i, &shown, cols as usize));
            }
            let at = place(shown.len());
            let r = add_tile(ui, rect(at.x, at.y, each, dy - GAP));
            if r.clicked() {
                add(cx)
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn pad(&mut self, ui: &mut Ui, cx: &mut Cx, p: &Pad, id: Id, at: Rect, held: bool, (i, shown, cols): (usize, &[u32], usize)) {
        let r = ui.response(id);
        let edit = id.with("edit");
        let tool = ui.response(edit);
        if r.down
            && let Some(q) = ui.pointer
        {
            self.drag = Some(Drag { id: p.id, grip: q - r.rect.origin(), moved: false })
        }
        if r.clicked() && self.dropped != Some(p.id) {
            // A loop goes on until it is stopped; anything else starts over.
            cx.send(if p.playing && p.looped { Command::StopPad(p.id) } else { Command::PlayPad(p.id) })
        }
        if r.right_clicked() || tool.clicked() {
            (self.edit, self.panel) = (Some(p.id), true)
        }
        for k in ui.keys(id) {
            let to = match () {
                _ if k.is(NamedKey::ArrowLeft) => i.checked_sub(1),
                _ if k.is(NamedKey::ArrowRight) => Some(i + 1),
                _ if k.is(NamedKey::ArrowUp) => i.checked_sub(cols),
                _ if k.is(NamedKey::ArrowDown) => Some(i + cols),
                _ => None,
            };
            let Some(to) = to.filter(|t| *t < shown.len()) else { continue };
            if k.mods.shift {
                // With Shift the pad itself moves.
                let mut new = shown.to_vec();
                let x = new.remove(i);
                new.insert(to, x);
                let all: Vec<u32> = cx.state.board.pads.iter().map(|p| p.id).collect();
                cx.send(Command::MovePad { id: p.id, to: place_in_all(&all, &new, p.id) })
            } else {
                let next = Id::new("pad").with(shown[to] as usize);
                ui.set_focus(Some(next));
                ui.reveal(next)
            }
        }

        // How far it is: the core tells when it starts, the clock does the rest.
        let began = self.began.entry(p.id).or_insert((p.plays, ui.time));
        if began.0 != p.plays {
            *began = (p.plays, ui.time)
        }
        let gone = ((ui.time - began.1) / p.seconds.max(0.05) as f64) as f32;
        let far = if p.looped { gone.fract() } else { gone.min(1.0) };
        let on = ui.ease(id.with("on"), p.playing, SNAPPY);
        if p.playing {
            ui.animate()
        }
        let n = p.contour.len();
        let now = if p.playing && n > 0 { p.contour[((far * n as f32) as usize).min(n - 1)][0] } else { 0.0 };
        let beat = ui.spring(id.with("beat"), now, Motion::new(0.12, 0.8));
        let inside = r.hovered || tool.hovered || tool.pressed;
        let hover = ui.ease(id.with("hover"), inside && self.drag.as_ref().is_none_or(|d| !d.moved), QUICK);
        let press = ui.spring(id.with("press"), (r.pressed && !held) as u8 as f32, Motion::new(0.18, 0.5));
        let lift = ui.spring(id.with("lift"), held as u8 as f32, SNAPPY);
        let come = ui.spring_from(id.with("come"), 0.0, 1.0, BOUNCY);
        let chosen = ui.ease(id.with("chosen"), self.edit == Some(p.id), SNAPPY);
        let h = hue(p);
        let (light, broken) = (Color::lch(0.84, 0.13, h), p.broken);
        let grey = if broken { 0.12 } else { 1.0 };
        // One flat colour: gloss belongs to the voices. While it plays it is brighter, and framed.
        let ground = Color::lch(0.285 + 0.035 * hover + (0.035 + 0.03 * beat) * on, 0.068 * grey, h);
        let el = El::col().at(at.x, at.y).size(at.w, at.h).radius(24.0).bg(ground).border(2.0, light.alpha(on.max(chosen).clamp(0.0, 1.0))).border_over();
        let el = el.shadow(Shadow::new(BLACK.alpha(0.32 * lift), 9.0 + 16.0 * lift, 4.0 + 12.0 * lift));
        let el = el.scale(come.max(0.0) * (1.0 - 0.045 * press + 0.05 * lift)).z((held as i32) * 3).opacity(come.clamp(0.0, 1.0));
        let el = el.sense(Sense::CLICK.and(Sense::DRAG)).focusable(Takes::Arrows).ring(3.0).cursor(if held { Cursor::Grabbing } else { Cursor::Pointer });
        let seconds = p.seconds;
        let el = el.access(Role::ListBoxOption, p.name.as_str()).access_with(|n| {
            n.set_description(format!("{seconds:.1} seconds"));
            n.set_position_in_set(i + 1);
            n.set_size_of_set(shown.len());
            n.set_selected(on > 0.5);
        });
        let pad = Drawn { contour: p.contour.clone(), hue: h, on, far, beat, hover, broken, seed: p.id };
        let el = el.paint(move |p, r| pad.paint(p, rect(r.x, r.y, r.w, r.h - 34.0)));
        let key = cx.state.hotkeys.bindings.iter().find(|b| b.action == HotAction::Pad(p.id)).filter(|_| cx.state.hotkeys.enabled);
        // There is room for the key itself; the panel shows all of it.
        let key = key.and_then(|b| shortcut::caps(&b.chord).pop());
        ui.with_as(id, el, |ui| {
            ui.with(El::row().key("name").pin([None, Some(12.0), Some(11.0), Some(14.0)]).gap(6.0), |ui| {
                ui.add(El::text(p.name.clone(), type_::LABEL.weight(620.0)).color(WHITE).grow(1.0).truncate());
                if let Some(k) = key {
                    let cap = El::row().h(20.0).min_w(20.0).pad_xy(6.0, 0.0).centered().radius(6.0).bg(WHITE.alpha(0.15));
                    ui.with(cap, |ui| ui.add(El::text(k, type_::SMALL.weight(620.0)).color(WHITE)));
                }
            });
            if p.looped {
                ui.add(El::icon(icon::REPEAT, 14.0, WHITE.alpha(0.75)).pin([Some(12.0), None, None, Some(12.0)]));
            }
            if broken {
                ui.add(El::icon(icon::WARNING, 24.0, ui.theme.warn).at(at.w * 0.5 - 12.0, (at.h - 34.0) * 0.5 - 8.0));
            }
            let shows = hover.max(chosen).max(if r.focus_visible || tool.focus_visible { 1.0 } else { 0.0 });
            if shows > 0.01 {
                let el = El::canvas(30.0, 30.0, move |p, r| p.icon(icon::SLIDERS, r.center(), 15.0, 2.0, WHITE));
                let el = el.pin([Some(8.0), Some(8.0), None, None]).radius(15.0).bg(BLACK.alpha(0.24 + 0.16 * tool.hovered as u8 as f32)).opacity(shows);
                let el = el.sense(Sense::CLICK).focusable(Takes::Activate).ring(1.0).cursor(Cursor::Pointer).access(Role::Button, format!("Change {}", p.name));
                ui.add_as(edit, el);
            }
        });
    }

    // ---- the panel at the side --------------------------------------------------------------------

    fn side(&mut self, ui: &mut Ui, cx: &mut Cx, small: bool, at: Rect, shown: f32) {
        let s = cx.state;
        if self.edit.is_some_and(|id| !s.board.pads.iter().any(|p| p.id == id)) {
            self.edit = None
        }
        let k = ui.spring(Id::new("board-panel"), (!small || self.panel) as u8 as f32, Motion::new(0.46, 0.80).eps(0.0008));
        if k < 0.002 {
            return;
        }
        let t = ui.theme;
        // As high as what is in it. What does not fit scrolls.
        let tall = ui.rect(Id::new("board-side")).h;
        let el = El::col().key("panel").at(at.x + (at.w + 40.0) * (1.0 - k), at.y).w(at.w).radius(26.0).opacity(shown);
        let el = if small { el.glass(t.glass(0.78)).shadow(Shadow::new(BLACK.alpha(0.45 * k.clamp(0.0, 1.0)), 26.0, 12.0)) } else { el.glass(t.glass(0.10)) };
        ui.with(el.sense(Sense::CLICK), |ui| {
            let edit = self.edit.and_then(|id| s.board.pads.iter().find(|p| p.id == id));
            let key = edit.map_or(0, |p| p.id as usize);
            let come = ui.spring_from(Id::new("board-side").with(key), 0.0, 1.0, SMOOTH);
            let el = El::col().w_full().pads([16.0, 18.0, 18.0, 18.0]).gap(15.0).opacity(come).shift(if key == 0 { -10.0 } else { 10.0 } * (1.0 - come), 0.0);
            let page = |ui: &mut Ui| {
                ui.with_as(Id::new("board-side"), el, |ui| match edit {
                    Some(p) => self.details(ui, cx, p, small),
                    None => self.volume(ui, cx, small),
                });
            };
            if tall > at.h {
                ui.scroll_y(El::col().key(("scroll", key)).w_full().h(at.h).radius(26.0).fade_edges([0.0, 0.0, 22.0, 0.0]), page);
            } else {
                ui.with(El::col().key(("page", key)).w_full(), page);
            }
        });
    }

    fn volume(&mut self, ui: &mut Ui, cx: &mut Cx, small: bool) {
        let (s, t) = (cx.state, ui.theme);
        ui.with(El::row().key("head").w_full().h(30.0), |ui| {
            ui.add(El::text("Volume", type_::TITLE).grow(1.0).access(Role::Heading, "Volume"));
            if small && IconButton::new(icon::CLOSE, "Close").size(30.0).plain().show(ui).clicked() {
                self.panel = false
            }
        });
        let old = self.volumes.get(&s.board.volumes, ui.time);
        let mut v = old;
        let percent = |v: f32| if v < 0.005 { "Off".into() } else { format!("{:.0}%", v * 100.0) };
        Slider::new("For others", 0.0..=1.0).usual(0.8).format(percent).in_page().show(ui, &mut v.others);
        Slider::new("For me", 0.0..=1.0).usual(0.5).format(percent).in_page().show(ui, &mut v.me);
        Slider::new("My voice steps back", 0.0..=24.0).usual(6.0).step(1.0).format(|v| back(v).into()).in_page().show(ui, &mut v.duck_db);
        if v != old {
            self.volumes.set(v, ui.time);
            cx.send(Command::SetVolumes(v))
        }
        ui.add(El::row().key("line").w_full().h(1.0).bg(WHITE.alpha(0.09)));
        let line = if !s.live.on {
            "Your voice is off, so only you hear the sounds."
        } else if s.live.silent == Some(Silent::NoVirtualMic) {
            "Other apps cannot hear you yet, so only you hear the sounds."
        } else if s.live.silent == Some(Silent::NoMicrophone) {
            "There is no microphone, so only you hear the sounds."
        } else if matches!(s.live.silent, Some(Silent::NoVoice | Silent::Fault | Silent::DeadMicrophone)) {
            "Others hear the sounds, but not your voice."
        } else if s.live.muted {
            "You are muted. Others still hear the sounds."
        } else {
            "Others hear the sounds together with your voice."
        };
        ui.add(El::text(line, type_::SMALL.wrap()).color(t.soft));
        ui.add(El::text("The keys 1 to 9 play the first nine. Escape stops all.", type_::SMALL.wrap()).color(t.soft));
    }

    fn details(&mut self, ui: &mut Ui, cx: &mut Cx, p: &Pad, small: bool) {
        let s = cx.state;
        let old = self.details.get(p, ui.time);
        // The last one belonged to another pad.
        let old = if old.id == p.id { old } else { p.clone() };
        let mut new = old.clone();
        ui.with(El::row().key("head").w_full().h(30.0).gap(8.0), |ui| {
            ui.add(El::text("This sound", type_::TITLE).grow(1.0).access(Role::Heading, "This sound"));
            if IconButton::new(icon::CLOSE, "Done").size(30.0).plain().show(ui).clicked() {
                self.edit = None;
                self.panel &= !small
            }
        });
        ui.with(El::col().key("name").w_full(), |ui| TextField::new("Name of the sound").placeholder("Name").show(ui, &mut new.name));
        let percent = |v: f32| format!("{:.0}%", v * 100.0);
        Slider::new("Volume of this sound", 0.0..=1.0).usual(1.0).format(percent).in_page().show(ui, &mut new.volume);
        Toggle::new("Play again and again").show(ui, &mut new.looped);
        let action = HotAction::Pad(p.id);
        self.keys.row(ui, cx, action, "Shortcut");
        self.keys.mode(ui, cx, action, "What the shortcut does", &["Play", "Play while held"]);
        if s.hotkeys.bindings.iter().any(|b| b.action == action) && !s.hotkeys.enabled {
            ui.with(El::row().key("off").w_full().gap(8.0), |ui| {
                ui.add(El::text("Shortcuts are switched off.", type_::SMALL).color(ui.theme.soft).grow(1.0));
                if Button::new("Switch on").height(28.0).show(ui).clicked() {
                    cx.send(Command::EnableHotkeys(true))
                }
            });
        }
        ui.with(El::col().key("group").w_full().gap(7.0), |ui| {
            ui.add(El::text("Group", type_::LABEL));
            TextField::new("Group of the sound").placeholder("None").show(ui, &mut new.folder);
            let others: Vec<String> = self.groups(s).into_iter().filter(|g| *g != new.folder).take(4).collect();
            if !others.is_empty() {
                ui.with(El::row().w_full().wrap().gap(6.0), |ui| {
                    for g in others {
                        if chip(ui, &g, &g, None, false).clicked() {
                            new.folder = g
                        }
                    }
                });
            }
        });
        if (&new.name, &new.folder, new.volume, new.looped) != (&old.name, &old.folder, old.volume, old.looped) {
            let Pad { id, name, folder, volume, looped, .. } = new.clone();
            cx.send(Command::EditPad { id, name, folder, volume, looped });
            // What is typed is mine until the core has it; what plays is the core's.
            self.details.set(new, ui.time)
        }
        ui.with(El::row().key("end").w_full(), |ui| {
            if Button::new("Delete this sound").icon(icon::TRASH).height(34.0).wide().show(ui).clicked() {
                cx.send(Command::DeletePad(p.id));
                (self.edit, self.panel) = (None, self.panel && !small);
                ui.toast_with(Tone::Plain, format!("{} deleted", p.name), Some(UNDO));
            }
        });
    }

    // ---- keys and drops ---------------------------------------------------------------------------

    fn keys(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let s = cx.state;
        if cx.covered {
            return;
        }
        let escape = |k: &vc_ui::input::KeyPress| k.is(NamedKey::Escape);
        if (self.edit.is_some() || self.panel) && ui.shortcut(escape) {
            (self.edit, self.panel) = (None, false);
            return;
        }
        if s.board.pads.iter().any(|p| p.playing) && ui.shortcut(escape) {
            cx.send(Command::StopSounds)
        }
        for (i, p) in s.board.pads.iter().take(9).enumerate() {
            let digit = char::from(b'1' + i as u8);
            if ui.shortcut(|k| k.is_char(digit) && k.mods.none() && !k.repeat) {
                cx.send(Command::PlayPad(p.id))
            }
        }
    }

    fn drop(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let n = ui.files_over.len();
        let Some(k) = ui.presence(Id::new("board-drop"), n > 0, FLUID) else { return };
        let el = El::row().key("drop").at(0.0, 0.0).size(cx.area.w, cx.area.h).pads([10.0, 24.0, 16.0, 24.0]).opacity(k.clamp(0.0, 1.0)).z(5);
        let well = ui.theme.well;
        ui.with(el, |ui| {
            ui.with(El::row().grow(1.0).radius(22.0).bg(well).scale(0.96 + 0.04 * k), |ui| {
                let (_, files) = DropZone::new("Add to the soundboard", "Loudness is evened out, so nothing is too loud").height(cx.area.h - 26.0).show(ui);
                files.into_iter().for_each(|f| cx.send(Command::AddPad(f)));
            });
        });
    }
}

/// Where a pad belongs while nothing holds it.
fn ui_place(shown: &[u32], id: u32, place: &impl Fn(usize) -> Vec2) -> Vec2 {
    place(shown.iter().position(|x| *x == id).unwrap_or(0))
}

/// How far the voice steps back, as one hears it.
fn back(db: f32) -> &'static str {
    match db {
        d if d < 0.5 => "Not at all",
        d if d < 4.5 => "A little",
        d if d < 10.5 => "Clearly",
        d if d < 18.5 => "A lot",
        _ => "Almost silent",
    }
}

fn nothing_yet(ui: &mut Ui, cx: &mut Cx) {
    let t = ui.theme;
    // What a sound will look like, made from one that everybody can imagine: a bell.
    let bell: Vec<[f32; 2]> = (0..48).map(|i| [((-(i as f32) / 13.0).exp() * (0.8 + 0.2 * (i as f32 * 2.4).sin())).max(0.05), 0.30 + 0.45 * (i as f32 / 47.0)]).collect();
    let art = Drawn { contour: bell.into(), hue: t.hue, on: 0.0, far: 0.0, beat: 0.0, hover: 0.0, broken: false, seed: 3 };
    ui.add(El::canvas(170.0, 170.0, move |p, r| art.paint(p, r)));
    ui.add(El::row().h(18.0));
    let hero = TextStyle { size: if cx.area.h < 480.0 { 44.0 } else { 56.0 }, ..type_::HERO };
    ui.add(El::text("Play sounds to others", hero).access(Role::Heading, "Play sounds to others"));
    ui.add(El::row().h(10.0));
    ui.add(El::text("Applause, a horn, your own jingle. Your voice steps back while they play.", type_::BODY).color(t.soft));
    ui.add(El::row().h(22.0));
    if Button::new("Add sounds").icon(icon::PLUS).primary().height(42.0).show(ui).clicked() {
        add(cx)
    }
    ui.add(El::row().h(12.0));
    ui.add(El::text("You can also drop files here.", type_::SMALL).color(t.soft));
}

/// The place where the next sound will be.
fn add_tile(ui: &mut Ui, at: Rect) -> Response {
    let id = ui.id("Add sounds");
    let r = ui.response(id);
    let hover = ui.ease(id.with("hover"), r.hovered, QUICK);
    let press = ui.spring(id.with("press"), r.pressed as u8 as f32, Motion::new(0.22, 0.62));
    let [x, y] = ui.springs(id.with("at"), [at.x, at.y], [at.x, at.y], FLUID.px());
    let t = ui.theme;
    let el = El::col().key("Add sounds").at(x, y).size(at.w, at.h).radius(24.0).centered().gap(8.0).bg(WHITE.alpha(0.02 + 0.05 * hover));
    let el = el.border(1.0, WHITE.alpha(0.12 + 0.12 * hover)).scale(1.0 - 0.04 * press).cursor(Cursor::Pointer);
    let el = el.sense(Sense::CLICK).focusable(Takes::Activate).ring(3.0).access(Role::Button, "Add sounds");
    ui.with(el, |ui| {
        ui.add(El::icon(icon::PLUS, 22.0, t.soft.lerp(t.text, hover)));
        ui.add(El::text("Add sounds", type_::LABEL).color(t.soft.lerp(t.text, hover)));
    });
    r
}

/// The picture of a sound.
struct Drawn {
    contour: Arc<[[f32; 2]]>,
    hue: f32,
    /// 0..1 while it plays, how far it is, and how loud it is there.
    on: f32,
    far: f32,
    beat: f32,
    hover: f32,
    broken: bool,
    seed: u32,
}

impl Drawn {
    fn paint(&self, p: &mut Painter, r: Rect) {
        if self.broken {
            return;
        }
        let c = r.center() + vec2(0.0, 5.0);
        let size = r.w.min(r.h);
        let (inner, reach) = (size * (0.165 + 0.012 * self.beat), size * 0.245);
        // A different start for each, so that two short clicks do not look the same.
        let turn = vc_ui::voice::rand01(self.seed, 7) * 0.5 - 0.25;
        let n = self.contour.len().max(1);
        for (i, [loud, high]) in self.contour.iter().enumerate() {
            let f = (i as f32 + 0.5) / n as f32;
            let played = ((self.far - f) * n as f32 + 0.5).clamp(0.0, 1.0);
            // While it plays, light runs around the circle.
            let lit = 1.0 - 0.68 * self.on * (1.0 - played);
            let near = self.on * (-((self.far - f) * 22.0).powi(2)).exp();
            let len = 3.0 + loud * reach * (1.0 + 0.16 * near);
            let color = Color::lch(0.80 + 0.12 * near, 0.135 * (1.0 - 0.6 * near), hue_of_pitch(*high));
            let w = (TAU * inner / n as f32 * 0.62).clamp(1.6, 3.4);
            let m = Affine::rotate(TAU * f + turn * (1.0 - self.on)).around(c);
            p.with_transform(m, |p| {
                let bar = rect(c.x - w * 0.5, c.y - inner - 3.0 - len, w, len);
                p.quad(Quad::new(bar, color.fade(lit)).radius(w * 0.5).smooth(0.0));
            });
        }
        let d = inner * 2.0 - 5.0;
        let disc = rect(c.x - d * 0.5, c.y - d * 0.5, d, d);
        let fill = Color::lch(0.70 + 0.06 * self.hover + 0.10 * self.beat * self.on, 0.13, self.hue);
        p.quad(Quad::new(disc, fill).radius(d * 0.5).smooth(0.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pad_keeps_its_neighbours() {
        let all = [1, 2, 3, 4, 5];
        assert_eq!(place_in_all(&all, &[1, 2, 5, 3, 4], 5), 2);
        assert_eq!(place_in_all(&all, &[2, 3, 4, 5, 1], 1), 4);
        assert_eq!(place_in_all(&all, &[3, 1, 2, 4, 5], 3), 0);
        // Only 2, 4 and 5 are in the group that is shown.
        assert_eq!(place_in_all(&all, &[5, 2, 4], 5), 1, "right before 2");
        assert_eq!(place_in_all(&all, &[4, 5, 2], 2), 4, "right behind 5");
        assert_eq!(place_in_all(&[7], &[7], 7), 0);
    }

    #[test]
    fn stepping_back_in_words() {
        assert_eq!([0.0, 3.0, 6.0, 12.0, 24.0].map(back), ["Not at all", "A little", "Clearly", "A lot", "Almost silent"]);
    }
}

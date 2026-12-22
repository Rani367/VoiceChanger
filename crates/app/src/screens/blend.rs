//! The blending table. Voices lie around a form in the middle, which is what they make together. Pushing one in
//! gives more of it, pulling it out gives less, and pulled far enough it lets go. While the user listens,
//! their own sentence goes round and follows every change.

use super::{
    Cx, Dialog,
    flow::{self, Form, asleep, pearl},
    welcome::loud_at,
};
use crate::{art::Art, widgets::swap_text, words};
use vc_core::{
    Command, State,
    library::is_draft,
    state::{Progress as Work, Version},
};
use vc_ui::{
    input::{Cursor, NamedKey as K},
    prelude::*,
    voice::{Look, Traits, look},
};
use vc_voice::{PitchRange, VoiceId};

/// More than this is mud.
pub const MOST: usize = 4;
/// The hands have to be still this long before the sentence is converted again, seconds.
const STILL: f64 = 0.35;

struct Part {
    voice: VoiceId,
    form: Form,
    /// Where it was put, from the middle of the table, in units of [`Table::span`]. Longer than 1: out.
    at: Vec2,
    held: bool,
    leaving: bool,
}

/// Sizes of the table in this window.
#[derive(Clone, Copy)]
struct Table {
    middle: Vec2,
    /// Radius of the form in the middle, and of a voice.
    body: f32,
    voice: f32,
    /// From the middle to where a voice lets go.
    span: f32,
}

impl Table {
    fn of(r: Rect) -> Self {
        let small = r.w.min(r.h);
        let body = small * 0.185;
        let voice = body * 0.50;
        Self { middle: r.center(), body, voice, span: (small * 0.5 - voice - 14.0).max(body * 1.6) }
    }
    /// How close the skins come before they reach for each other.
    fn pull(&self) -> f32 {
        self.body * 0.48
    }
}

/// The share of a voice before all are brought to a sum of 1. `d` runs from 0, in the middle, to 1.
fn weight(d: f32) -> f32 {
    let near = 1.0 - ((d - 0.22) / 0.78).clamp(0.0, 1.0);
    0.04 + 0.96 * near.powf(1.5)
}
/// The distance that gives this much of [`weight`].
fn distance(w: f32) -> f32 {
    let near = ((w - 0.04) / 0.96).clamp(0.0, 1.0).powf(1.0 / 1.5);
    0.22 + 0.78 * (1.0 - near)
}

#[derive(Default)]
pub struct Blend {
    parts: Vec<Part>,
    body: Option<Form>,
    name: String,
    /// The user has typed a name; until then one is proposed.
    named: bool,
    search: String,
    cursor: usize,
    listening: bool,
    /// What is being heard, or prepared, and when the parts last moved.
    tried: Vec<(VoiceId, f32)>,
    moved: f64,
    /// The row of the list that is being dragged onto the table.
    carried: Option<Id>,
}

/// A finished blend on its way into the list.
pub struct Kept {
    pub name: String,
    pub form: Form,
}

impl Blend {
    /// The voices on the table with their shares. They add up to 1.
    pub fn mixture(&self) -> Vec<(VoiceId, f32)> {
        let on: Vec<(&VoiceId, f32)> = self.parts.iter().filter(|p| !p.leaving && p.at.length() <= 1.0).map(|p| (&p.voice, weight(p.at.length()))).collect();
        let sum: f32 = on.iter().map(|p| p.1).sum();
        on.into_iter().map(|(v, w)| (v.clone(), w / sum)).collect()
    }
    pub fn is_listening(&self) -> bool {
        self.listening
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    /// The forms on the table: the result first.
    pub fn forms(&self) -> impl Iterator<Item = &Form> {
        self.body.iter().chain(self.parts.iter().map(|p| &p.form))
    }

    /// Nobody looks at the table any more: it falls silent, and the voices stay where they are.
    pub fn away(&mut self, cx: &Cx) {
        if std::mem::take(&mut self.listening) {
            cx.send(Command::Pause);
            cx.send(Command::Loop(false));
        }
        if !self.tried.is_empty() {
            self.tried.clear();
            cx.send(Command::TryBlend(Vec::new()))
        }
        self.carried = None
    }

    /// Puts a voice on the table where there is most room, or takes it away.
    pub fn toggle(&mut self, ui: &mut Ui, art: &Art, voice: &VoiceId, from: Vec2) {
        if let Some(p) = self.parts.iter_mut().find(|p| p.voice == *voice && !p.leaving) {
            p.leaving = true;
            self.moved = ui.time;
            return;
        }
        let mut taken: Vec<f32> = self.parts.iter().filter(|p| !p.leaving).map(|p| p.at.y.atan2(p.at.x)).collect();
        taken.sort_by(f32::total_cmp);
        // The middle of the widest gap; the first one comes from the upper left.
        let gap = |i: usize| (taken[(i + 1) % taken.len()] - taken[i]).rem_euclid(std::f32::consts::TAU);
        let whole = |i: usize| if taken.len() == 1 { std::f32::consts::TAU } else { gap(i) };
        let widest = (0..taken.len()).max_by(|a, b| whole(*a).total_cmp(&whole(*b)));
        let angle = widest.map_or(-2.4, |i| taken[i] + whole(i) * 0.5);
        self.put(ui, art, voice, from, vec2(angle.cos(), angle.sin()) * 0.62);
    }

    fn put(&mut self, ui: &mut Ui, art: &Art, voice: &VoiceId, from: Vec2, at: Vec2) -> bool {
        if self.parts.iter().filter(|p| !p.leaving).count() >= MOST {
            ui.toast(Tone::Plain, "Four voices are the most a blend can hold");
            return false;
        }
        let Some(form) = art.form(voice) else { return false };
        let mut form = Form::new(&form.look, from, 12.0);
        form.stir(ui.time);
        self.parts.push(Part { voice: voice.clone(), form, at, held: false, leaving: false });
        self.moved = ui.time;
        true
    }

    /// Voices never lie on top of each other: whoever is in the way moves aside.
    fn make_room(&mut self, t: Table) {
        let near = 2.15 * t.voice / t.span;
        for _ in 0..6 {
            for i in 0..self.parts.len() {
                for j in 0..i {
                    let (a, b) = (self.parts[i].at, self.parts[j].at);
                    let (d, gap) = (a - b, (a - b).length());
                    if gap >= near || self.parts[i].leaving || self.parts[j].leaving {
                        continue;
                    }
                    let along = if gap > 1e-3 { d * (1.0 / gap) } else { vec2(1.0, 0.0) };
                    let push = along * ((near - gap) * 0.5);
                    let (hi, hj) = (self.parts[i].held, self.parts[j].held);
                    if !hi {
                        self.parts[i].at = a + push * if hj { 2.0 } else { 1.0 }
                    }
                    if !hj {
                        self.parts[j].at = b - push * if hi { 2.0 } else { 1.0 }
                    }
                }
            }
        }
    }

    /// The version of the user's sentence in the blend on the table.
    fn draft<'a>(&self, s: &'a State) -> Option<(usize, &'a Version)> {
        let take = s.library.sample.as_ref().and_then(|id| s.takes.iter().find(|t| t.id == *id))?;
        take.versions.iter().enumerate().rev().find(|(_, v)| is_draft(&v.sound.voice))
    }

    pub fn ui(&mut self, ui: &mut Ui, cx: &mut Cx, area: Rect, k: f32) -> Option<Kept> {
        let small = area.w < 1000.0;
        let (list, side) = if small { (188.0, 222.0) } else { (236.0, 290.0) };
        let (top, floor) = (area.y + 50.0, area.bottom() - 6.0);
        let middle = rect(area.x + list + 24.0, area.y + 8.0, area.w - list - side - 52.0, area.h - 16.0);
        let t = Table::of(middle);

        self.voices(ui, cx, rect(area.x + 20.0, top, list, floor - top), t);
        self.table(ui, cx, middle, t, k);
        self.hear(ui, cx);
        // What belongs to the blend has its colour.
        let before = ui.theme;
        if let Some(b) = self.body.as_ref().filter(|_| !self.parts.is_empty()) {
            ui.theme = b.look().theme()
        }
        let kept = self.panel(ui, cx, rect(area.right() - side - 20.0, top, side, floor - top));
        ui.theme = before;
        kept
    }

    /// Every voice there is, to click or to drag onto the table.
    fn voices(&mut self, ui: &mut Ui, cx: &mut Cx, at: Rect, t: Table) {
        let s = cx.state;
        let find = self.search.to_lowercase();
        let fits = |v: &vc_voice::VoiceInfo| find.is_empty() || v.name.to_lowercase().split(' ').any(|w| w.starts_with(&find)) || v.tagline.to_lowercase().contains(&find);
        let mut shown: Vec<_> = s.library.voices.iter().filter(|v| fits(&v.info)).cloned().collect();
        shown.sort_by(|a, b| a.info.pitch.median.total_cmp(&b.info.pitch.median));
        self.cursor = self.cursor.min(shown.len().saturating_sub(1));
        let mut act = None;
        ui.with(El::col().key("voices").at(at.x, at.y).size(at.w, at.h).gap(8.0), |ui| {
            if TextField::search("Find a voice").show(ui, &mut self.search) {
                self.cursor = 0
            }
            let on: Vec<VoiceId> = self.parts.iter().filter(|p| !p.leaving).map(|p| p.voice.clone()).collect();
            let names: Vec<String> = shown.iter().map(|v| v.info.name.clone()).collect();
            let keys: Vec<usize> = shown.iter().map(|v| cx.art.index(&v.info.id).unwrap_or(0)).collect();
            let grid = Grid::list("Voices to blend", shown.len(), 46.0).current(Some(self.cursor)).fade_edges([10.0, 0.0, 22.0, 0.0]);
            let grid = grid.names(move |i| names[i].clone()).keys(move |i| keys[i]).width(at.w);
            let mut carry = self.carried;
            let event = grid.show(ui, El::col().w_full().grow(1.0), |ui, cell| {
                let v = &shown[cell.index].info;
                let r = cell.response;
                let added = on.contains(&v.id);
                let hover = ui.ease(r.id.with("hover"), r.hovered || r.focus_visible, QUICK);
                let lit = ui.ease(r.id.with("on"), added, SNAPPY);
                let theme = ui.theme;
                ui.restyle(|el| el.radius(14.0).gap(10.0).pads([0.0, 10.0, 0.0, 5.0]).bg(WHITE.alpha(0.07 * hover + 0.08 * lit)).ring(-1.0));
                let chip = cx.art.chip(ui, cx.gfx, &v.id, 36.0);
                ui.add(chip);
                ui.with(El::col().grow(1.0), |ui| {
                    ui.add(El::text(v.name.clone(), type_::LABEL).truncate());
                    ui.add(El::text(v.tagline.clone(), type_::SMALL).color(theme.soft).truncate());
                });
                if lit > 0.02 {
                    ui.add(El::icon(icon::CHECK, 14.0, theme.accent).opacity(lit).scale(0.6 + 0.4 * lit));
                }
                // Dragged out of the list: from here on it is a form.
                if r.pressed && carry.is_none() && !added && ui.pointer.is_some_and(|p| p.x > at.right() + 6.0) {
                    carry = Some(r.id);
                    act = Some((v.id.clone(), ui.pointer, r.rect))
                }
                if r.clicked() && self.carried.is_none() {
                    act = Some((v.id.clone(), None, r.rect))
                }
            });
            if let Some(i) = event.moved.or(event.clicked) {
                self.cursor = i
            }
            self.carried = carry;
        });
        if let Some((voice, pointer, row)) = act {
            match pointer {
                Some(p) => {
                    if self.put(ui, cx.art, &voice, p, (p - t.middle) * (1.0 / t.span)) {
                        self.parts.last_mut().expect("just added").held = true
                    }
                }
                None => {
                    self.toggle(ui, cx.art, &voice, vec2(row.x + 23.0, row.center().y));
                    // The next search is for another one.
                    self.search.clear()
                }
            }
        }
    }

    /// The forms, and the hands that move them.
    fn table(&mut self, ui: &mut Ui, cx: &mut Cx, area: Rect, t: Table, k: f32) {
        let s = cx.state;
        let now = ui.time;
        // One that was dragged in from the list listens to its row until it is let go.
        let from_list = self.carried.map(|id| ui.response(id));
        let count = self.parts.len();
        for (i, p) in self.parts.iter_mut().enumerate() {
            let r = ui.response(part_id(&p.voice));
            let carried = from_list.filter(|_| i + 1 == count && p.held);
            let pressed = r.pressed || carried.is_some_and(|r| r.pressed);
            if pressed && let Some(pointer) = ui.pointer {
                p.at = (pointer - t.middle) * (1.0 / t.span);
                p.held = true;
                self.moved = now;
            } else if p.held {
                p.held = false;
                p.form.stir(now);
                // Far out it has let go.
                p.leaving = p.at.length() > 1.0;
                self.moved = now;
            }
        }
        if from_list.is_some_and(|r| !r.pressed) {
            self.carried = None
        }
        self.make_room(t);
        for p in self.parts.iter_mut().filter(|p| !p.held && !p.leaving) {
            // What was pushed over the edge by others stays on the table.
            let d = p.at.length();
            if d > 0.98 {
                p.at = p.at * (0.98 / d)
            }
        }

        let mixture = self.mixture();
        let share = |v: &VoiceId| mixture.iter().find(|m| m.0 == *v).map_or(0.0, |m| m.1);
        let playing = self.listening && s.player.playing;
        let take = s.library.sample.as_ref().and_then(|id| s.takes.iter().find(|t| t.id == *id));
        let loud = if playing { take.map_or(0.0, |t| loud_at(t, cx.core.meters().position())) } else { 0.0 };
        if playing {
            ui.animate()
        }

        // The form in the middle leans towards whoever gives the most.
        let mut lean = Vec2::ZERO;
        let mut grown = 0.0;
        for p in &self.parts {
            let w = share(&p.voice);
            lean += p.at * (w * t.span * 0.10);
            grown += (1.0 - p.at.length().min(1.0)) * 0.07;
        }
        let some = !mixture.is_empty();
        let want = if some { mixed(cx.art, &mixture) } else { asleep(pearl(look(&Traits { hz: 165.0, breath: 0.3, grit: 0.0, bright: 0.5 }, 20, 0.0))) };
        let body = self.body.get_or_insert_with(|| Form::new(&want, t.middle, t.body * 0.8));
        body.become_(&want);
        body.go(t.middle + lean, t.body * if some { 1.0 + grown } else { 0.72 });
        if now - self.moved < 0.05 {
            body.stir(now)
        }
        body.step(ui, loud);
        for p in &mut self.parts {
            let gone = p.leaving;
            let to = if gone { p.at * (1.25 / p.at.length().max(0.2)) } else { p.at };
            p.form.go(t.middle + to * t.span, t.voice * if gone { 0.5 } else if p.held { 1.12 } else { 1.0 });
            p.form.hold(p.held);
            p.form.show(!gone);
            p.form.step(ui, 0.0);
        }
        self.parts.retain(|p| !(p.leaving && p.form.is_gone()));

        // The edge of the table: beyond it a voice lets go.
        let held = self.parts.iter().any(|p| p.held);
        let ring = ui.ease(Id::new("blend-ring"), held, SMOOTH);
        let out = self.parts.iter().any(|p| p.held && p.at.length() > 1.0);
        let lost = ui.ease(Id::new("blend-lost"), out, SMOOTH);
        let line = ui.theme.faint.lerp(ui.theme.warn, lost).fade(0.18 + 0.5 * ring);
        let (c, span) = (t.middle, t.span + t.voice);
        // The middle lights the table around it.
        let glow = body.look().body.color().alpha(if some { 0.17 } else { 0.05 });
        let lit = body.center();
        ui.add(El::row().key("edge").cover().paint(move |p, _| {
            let far = span * 1.25;
            p.quad(Quad::new(rect(lit.x - far, lit.y - far, 2.0 * far, 2.0 * far), Fill::Radial(vec2(0.5, 0.5), far, glow, glow.alpha(0.0))).smooth(0.0));
            p.quad(Quad::new(rect(c.x - span, c.y - span, 2.0 * span, 2.0 * span), CLEAR).radius(span).smooth(0.0).border(1.0, line));
        }));
        let blobs = self.body.iter().map(|b| b.blob()).chain(self.parts.iter().map(|p| p.form.blob())).map(|mut b| {
            b.pose.presence *= k;
            b
        });
        flow::paint(ui, "blend-forms", cx.art.shaders, blobs.collect(), t.pull());

        // Names go around the outside, where no form covers them.
        for p in &self.parts {
            let (form, r) = (p.form.center(), p.form.radius());
            let away = form - t.middle;
            let d = away.length().max(1.0);
            let w = share(&p.voice);
            // On its way from the list it has its name there.
            let near = !p.leaving && d < t.span * 1.7;
            let shown = ui.ease(part_id(&p.voice).with("name"), near, SMOOTH) * k;
            let label = words::name_of(s, &p.voice);
            // Behind the voice, seen from the middle, or behind the whole body when it is deep inside. Words are
            // wider than high, so at the sides they need more room.
            let dir = away * (1.0 / d);
            let wide = ui.measure(&label, &type_::LABEL.weight(620.0)).x * 0.5;
            let far = (d + r * 1.14).max(t.body * 1.36) + 8.0 + dir.x.abs() * wide + dir.y.abs() * 17.0;
            let at = t.middle + dir * far;
            let el = El::col().key(("name", cx.art.index(&p.voice).unwrap_or(0))).at(at.x - 60.0, (at.y - 17.0).clamp(area.y, area.bottom() - 34.0)).size(120.0, 34.0).items(AlignItems::CENTER).opacity(shown);
            let theme = ui.theme;
            ui.with(el, |ui| {
                ui.add(El::text(label.clone(), type_::LABEL.weight(620.0)));
                ui.add(El::text(if p.at.length() > 1.0 { "Let go to remove".into() } else { percent(w) }, type_::SMALL.tabular()).color(if p.at.length() > 1.0 { theme.warn } else { theme.soft }));
            });
            let touch = El::row().at(form.x - r, form.y - r).size(2.0 * r, 2.0 * r).radius(r).sense(Sense::DRAG).cursor(if p.held { Cursor::Grabbing } else { Cursor::Grab });
            ui.add_as(part_id(&p.voice), touch.access(Role::Image, format!("{label} on the table")));
        }

        let theme = ui.theme;
        let line = match mixture.len() {
            0 => "Drag a voice here, or click one in the list.",
            1 => "Now add a second one.",
            _ if held => "",
            _ => "Push a voice in for more of it. Pull it out for less.",
        };
        let y = if some { area.bottom() - 30.0 } else { t.middle.y + t.body + 6.0 };
        let y = ui.spring(Id::new("blend-hint"), y, FLUID.px());
        ui.with(El::row().key("hint").at(area.x, y).size(area.w, 22.0).opacity(k), |ui| {
            swap_text(ui, "blend-hint", line.into(), type_::BODY.align(Align::Center), theme.soft, area.w)
        });
    }

    /// Keeps the sentence going in what lies on the table now.
    fn hear(&mut self, ui: &mut Ui, cx: &mut Cx) {
        if !self.listening {
            return;
        }
        let now = self.mixture();
        let same = now.len() == self.tried.len() && now.iter().zip(&self.tried).all(|(a, b)| a.0 == b.0 && (a.1 - b.1).abs() < 0.012);
        if same || now.len() < 2 {
            return;
        }
        let still = ui.time - self.moved;
        if still < STILL || self.parts.iter().any(|p| p.held) {
            return ui.wake_in((STILL - still).max(0.02));
        }
        self.tried.clone_from(&now);
        cx.send(Command::TryBlend(now));
    }

    /// Name, shares, listening and keeping.
    fn panel(&mut self, ui: &mut Ui, cx: &mut Cx, at: Rect) -> Option<Kept> {
        let s = cx.state;
        let mixture = self.mixture();
        let enough = mixture.len() >= 2;
        if !self.named {
            self.name = proposal(&mixture.iter().map(|m| (words::name_of(s, &m.0), m.1)).collect::<Vec<_>>())
        }
        let mut kept = None;
        let small = at.w < 250.0;
        let el = El::col().key("panel").at(at.x, at.y).w(at.w).gap(if small { 7.0 } else { 11.0 }).radius(26.0).pads([15.0, 16.0, 16.0, 16.0]);
        ui.with(el.bg(BLACK.alpha(0.22)).edge(WHITE.alpha(0.10), WHITE.alpha(0.03)), |ui| {
            let t = ui.theme;
            if TextField::new("Name of the blend").placeholder("Give it a name").show(ui, &mut self.name) {
                self.named = !self.name.trim().is_empty()
            }
            let mut away = None;
            for p in self.parts.iter_mut().filter(|p| !p.leaving) {
                let share = mixture.iter().find(|m| m.0 == p.voice).map_or(0.0, |m| m.1);
                let name = words::name_of(s, &p.voice);
                let chip = cx.art.chip(ui, cx.gfx, &p.voice, 30.0);
                let index = cx.art.index(&p.voice).unwrap_or(0);
                let color = p.form.look().accent.color();
                let out = ui.ease(part_id(&p.voice).with("out"), p.at.length() > 1.0, SMOOTH);
                ui.with(El::row().key(("part", index)).w_full().h(42.0).gap(10.0).flow(FLUID).opacity(1.0 - 0.6 * out), |ui| {
                    ui.add(chip);
                    ui.with(El::col().grow(1.0).gap(3.0), |ui| {
                        ui.with(El::row().w_full().between(), |ui| {
                            ui.add(El::text(name.clone(), type_::LABEL).truncate());
                            ui.add(El::text(percent(share), type_::SMALL.tabular()).color(t.soft));
                        });
                        let mut close = ((weight(p.at.length()) - 0.04) / 0.96).clamp(0.0, 1.0);
                        if share_bar(ui, &name, &mut close, share, color) {
                            let dir = if p.at.length() > 1e-3 { p.at * (1.0 / p.at.length()) } else { vec2(0.0, -1.0) };
                            p.at = dir * distance(0.04 + 0.96 * close);
                            p.form.stir(ui.time);
                            self.moved = ui.time;
                        }
                    });
                    if small_button(ui, icon::CLOSE, format!("Take {name} out")) {
                        away = Some(p.voice.clone())
                    }
                });
            }
            if let Some(v) = away {
                self.toggle(ui, cx.art, &v, Vec2::ZERO)
            }
            // One line says what is going on: the sentence is being mixed, or how the result will sound.
            let working = self.listening && enough && self.draft(s).is_none_or(|(_, v)| matches!(v.progress, Work::Waiting | Work::Working(_)));
            if enough {
                ui.with(El::row().key("line").w_full().h(20.0).gap(8.0), |ui| {
                    if working {
                        let x = self.draft(s).and_then(|(_, v)| if let Work::Working(x) = v.progress { Some(x) } else { None });
                        Progress::new("Mixing", x.filter(|x| *x > 0.0)).ring(ui, 14.0);
                        ui.add(El::text("Mixing your sentence", type_::SMALL).color(t.soft));
                    } else {
                        let hz = traits_of(cx.art, &mixture).hz;
                        let line = format!("{}.", words::compared(PitchRange { low: hz, median: hz, high: hz }, s.own_pitch));
                        ui.add(El::text(line, type_::SMALL).color(t.soft));
                    }
                });
            }
            ui.with(El::row().w_full().gap(9.0).pads([4.0, 0.0, 0.0, 0.0]), |ui| {
                let (icon, label) = if self.listening { (icon::STOP, "Stop") } else { (icon::PLAY, "Listen") };
                let r = if small {
                    IconButton::new(icon, label).size(42.0).selected(self.listening).show(ui)
                } else {
                    Button::new(label).key("listen").icon(icon).height(42.0).selected(self.listening).disabled(!enough).show(ui)
                };
                if r.clicked() && enough {
                    self.listen(cx)
                }
                if Button::new("Keep this voice").primary().height(42.0).disabled(!enough || self.name.trim().is_empty()).show(ui).clicked()
                    && let Some(form) = self.body.take()
                {
                    let name = self.name.trim().to_string();
                    cx.send(Command::Blend { parts: mixture.clone(), name: name.clone() });
                    kept = Some(Kept { name, form });
                }
            });
        });
        if kept.is_some() {
            self.away(cx);
            *self = Self::default()
        }
        kept
    }

    pub fn listen(&mut self, cx: &mut Cx) {
        if self.listening {
            return self.away(cx);
        }
        // Without a sentence there is nothing to hear.
        if cx.state.library.sample.is_none() {
            return cx.open(Dialog::Read);
        }
        self.listening = true;
        cx.send(Command::Loop(true));
    }

    pub fn clear(&mut self, cx: &Cx) {
        self.away(cx);
        *self = Self::default()
    }
}

fn part_id(v: &VoiceId) -> Id {
    Id::new("blend-part").with(&*v.0)
}

fn percent(w: f32) -> String {
    format!("{:.0}%", w * 100.0)
}

/// What is known about a mixture before it is made, as the core will work it out.
fn traits_of(art: &Art, parts: &[(VoiceId, f32)]) -> Traits {
    let mut t = Traits { hz: 0.0, breath: 0.0, grit: 0.0, bright: 0.0 };
    for (v, w) in parts.iter().filter_map(|(v, w)| Some((art.voice(v)?, w))) {
        let i = &v.info;
        t.hz += i.pitch.median.log2() * w;
        t.breath += i.traits.breath * w;
        t.grit += i.traits.grit * w;
        t.bright += i.traits.brightness * w;
    }
    Traits { hz: t.hz.exp2(), ..t }
}

/// Its colour is its pitch, and its build lies between those of its parts: pushing one in kneads it that way.
fn mixed(art: &Art, parts: &[(VoiceId, f32)]) -> Look {
    let mut l = look(&traits_of(art, parts), 0, 0.0);
    (l.form, l.seed) = ([0.0; 14], 0.0);
    for (f, w) in parts.iter().filter_map(|(v, w)| Some((art.form(v)?, w))) {
        l.form.iter_mut().zip(f.look.form).for_each(|(a, b)| *a += b * w);
        l.seed += f.look.seed * w;
    }
    l
}

/// The start of the strongest voice and the end of the next one, as people name their mixtures.
fn proposal(parts: &[(String, f32)]) -> String {
    let mut by: Vec<&(String, f32)> = parts.iter().collect();
    by.sort_by(|a, b| b.1.total_cmp(&a.1));
    let [a, b, ..] = by[..] else { return String::new() };
    let vowel = |c: char| "aeiouy".contains(c.to_ascii_lowercase());
    let (a, b): (Vec<char>, Vec<char>) = (a.0.chars().collect(), b.0.to_lowercase().chars().collect());
    // The first half, up to a consonant; then on from a vowel.
    let mut cut = a.len().div_ceil(2);
    while cut < a.len() && vowel(a[cut - 1]) {
        cut += 1
    }
    let from = (b.len() / 2..b.len()).find(|&i| vowel(b[i])).unwrap_or(b.len() / 2);
    a[..cut].iter().chain(&b[from..]).collect()
}

/// How much of a voice is in the blend, as a bar that can be dragged and moved with the arrows. It shows the
/// share, and moves the voice on the table.
fn share_bar(ui: &mut Ui, name: &str, close: &mut f32, share: f32, color: Color) -> bool {
    let id = ui.id("bar");
    let r = ui.response(id);
    let before = *close;
    if (r.down || r.pressed && r.drag.x != 0.0)
        && let Some(p) = ui.pointer
        && r.rect.w > 0.0
    {
        *close = ((p.x - r.rect.x) / r.rect.w).clamp(0.0, 1.0)
    }
    for key in ui.keys(id) {
        match () {
            _ if key.is(K::ArrowRight) || key.is(K::ArrowUp) => *close += 0.05,
            _ if key.is(K::ArrowLeft) || key.is(K::ArrowDown) => *close -= 0.05,
            _ if key.is(K::Home) => *close = 0.0,
            _ if key.is(K::End) => *close = 1.0,
            _ => {}
        }
    }
    *close = close.clamp(0.0, 1.0);
    let x = ui.spring(id.with("x"), share, SNAPPY);
    let hover = ui.ease(id.with("hover"), r.hovered || r.pressed, QUICK);
    let el = El::row().key("bar").w_full().h(16.0).radius(8.0).sense(Sense::CLICK.and(Sense::DRAG)).focusable(Takes::Arrows).ring(2.0).cursor(Cursor::EwResize);
    let el = el.access(Role::Slider, format!("How much of {name}")).access_with(|n| {
        n.set_numeric_value((share * 100.0) as f64);
        n.set_min_numeric_value(0.0);
        n.set_max_numeric_value(100.0);
    });
    ui.add(el.paint(move |p, r| {
        let h = 5.0 + 3.0 * hover;
        let line = rect(r.x, r.center().y - h * 0.5, r.w, h);
        p.quad(Quad::new(line, WHITE.alpha(0.12)).radius(h * 0.5));
        p.quad(Quad::new(rect(line.x, line.y, (line.w * x).max(h), h), color).radius(h * 0.5));
    }));
    *close != before
}

fn small_button(ui: &mut Ui, icon: vc_ui::icon::Icon, name: String) -> bool {
    let id = ui.id("small");
    let r = ui.response(id);
    let hover = ui.ease(id.with("hover"), r.hovered || r.focus_visible, QUICK);
    let ink = ui.theme.soft.lerp(ui.theme.text, hover);
    let el = El::canvas(26.0, 26.0, move |p, r| p.icon(icon, r.center(), 13.0, 2.2, ink)).key("small").radius(13.0).bg(WHITE.alpha(0.10 * hover));
    ui.add(el.sense(Sense::CLICK).focusable(Takes::Activate).ring(1.0).cursor(Cursor::Pointer).access(Role::Button, name));
    r.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closer_is_more() {
        let w: Vec<f32> = [0.0, 0.3, 0.5, 0.8, 1.0].map(weight).to_vec();
        assert!(w.is_sorted_by(|a, b| a >= b) && w[0] == 1.0 && w[4] > 0.0, "{w:?}");
        for d in [0.3, 0.5, 0.7, 0.95] {
            assert!((distance(weight(d)) - d).abs() < 1e-3);
        }
    }

    #[test]
    fn names_are_proposed() {
        let name = |a: &str, b: &str| proposal(&[(a.into(), 0.4), (b.into(), 0.6)]);
        assert_eq!(name("Lullaby", "Galleon"), "Gallaby");
        assert_eq!(name("Ellery", "Quill"), "Quilery");
        assert_eq!(proposal(&[("Ada".into(), 1.0)]), "");
        for (a, b) in [("Bo", "Io"), ("Pfft", "Hm"), ("A", "B"), ("Émile", "Zoë")] {
            assert!(!name(a, b).is_empty());
        }
    }
}

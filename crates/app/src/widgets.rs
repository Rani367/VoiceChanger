//! Controls that several screens share and that know the words and colours of this app.

use crate::{screens::Cx, words};
use vc_core::{Notice, coach::Hint, state::{Light, Reading}};
use vc_ui::{
    icon::Icon,
    input::{Cursor, NamedKey},
    prelude::*,
};

/// A value the user is changing: their change shows at once, and the core's value again as soon as
/// the core has caught up.
pub struct Echo<T>(Option<Mine<T>>);

struct Mine<T> {
    value: T,
    at: f64,
    /// What the core said then. As long as it says the same it has not answered yet.
    before: Option<T>,
}

/// The core has said something else than the user: that counts after this long, seconds. If it says nothing
/// at all, it has refused, or it is late.
const ANSWER: f64 = 0.4;
const SILENCE: f64 = 4.0;

impl<T> Default for Echo<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T: Clone + PartialEq> Echo<T> {
    pub fn set(&mut self, mine: T, now: f64) {
        self.0 = Some(Mine { value: mine, at: now, before: None });
    }
    pub fn get(&mut self, core: &T, now: f64) -> T {
        if let Some(m) = &mut self.0 {
            let same = m.before.get_or_insert_with(|| core.clone()) == core;
            if m.value == *core || now - m.at > if same { SILENCE } else { ANSWER } {
                self.0 = None
            }
        }
        self.0.as_ref().map_or_else(|| core.clone(), |m| m.value.clone())
    }
}

/// Something that lasts as long as a button is held. If it `latches`, a short click keeps it on.
#[derive(Default)]
pub struct Hold {
    /// Since when, and whether it was on before.
    press: Option<(f64, bool)>,
    /// This press has ended already, whatever the finger does.
    over: bool,
}

impl Hold {
    /// Ends the press. True if it had switched something on that must go off now.
    pub fn release(&mut self) -> bool {
        self.over |= self.press.is_some();
        self.press.take().is_some_and(|(_, was)| !was)
    }

    /// Returns what to switch to, if anything.
    pub fn follow(&mut self, r: &Response, on: bool, latches: bool, now: f64) -> Option<bool> {
        if r.down {
            (self.press, self.over) = (Some((now, on)), false);
            return (!on).then_some(true);
        }
        if self.over {
            self.over = r.pressed;
            return None;
        }
        match self.press {
            // Also when the window lost the pointer without a release.
            Some((since, was)) if !r.pressed => {
                self.press = None;
                let to = latches && now - since < 0.35 && !was;
                // What this press has switched on goes off, also if the core has not told yet that it is on.
                (to != on || !to && !was).then_some(to)
            }
            Some(_) => None,
            // The keyboard and screen readers switch it.
            None => r.clicked().then_some(!on),
        }
    }
}

/// The last picture that a menu could have been in.
struct Seen(u64);

/// A frosted panel below `anchor`, as high as what is in it. Closes on a click outside and on
/// Escape. Right-aligned with the anchor if it would leave the window otherwise.
pub fn drop_down(ui: &mut Ui, key: &'static str, anchor: Rect, w: f32, open: &mut bool, f: impl FnOnce(&mut Ui, &mut bool)) {
    let id = Id::new("drop").with(key);
    // It was open when its page was left. Nobody asks for it now.
    let frame = ui.frame_number();
    let seen = ui.state(id.with("seen"), || Seen(frame), |_, s| std::mem::replace(&mut s.0, frame));
    if frame - seen > 2 {
        *open = false
    }
    if *open && ui.shortcut(|k| k.is(NamedKey::Escape)) {
        *open = false
    }
    let Some(k) = ui.presence(id, *open, Motion::new(0.26, 0.82)) else { return };
    let (was, t) = (*open, ui.theme);
    let left = anchor.x + w <= ui.size.x - 12.0;
    let x = if left { anchor.x } else { (anchor.right() - w).clamp(12.0, (ui.size.x - w - 12.0).max(12.0)) };
    ui.overlay(key, was, |ui| {
        let outside = ui.add(El::row().key("outside").cover().sense(if was { Sense::CLICK } else { Sense::NONE }));
        let el = El::col().key("panel").at(x, anchor.bottom() + 8.0).w(w).radius(19.0).glass(t.glass(0.42)).clip();
        let el = el.shadow(Shadow::new(BLACK.alpha(0.42), 20.0, 12.0)).sense(Sense::CLICK);
        let el = el.opacity(k.clamp(0.0, 1.0)).scale(0.92 + 0.08 * k).origin(if left { 0.15 } else { 0.85 }, 0.0);
        let mut close = false;
        ui.with(el, |ui| f(ui, &mut close));
        if was && (close || outside.clicked()) {
            *open = false
        }
    });
}

/// A pill that opens a short list. It shows its name while nothing is chosen, and what is chosen
/// otherwise. `any` is the first row; without one, something is always chosen.
pub fn choose(ui: &mut Ui, name: &'static str, any: Option<&'static str>, options: &[String], value: &mut Option<usize>) -> bool {
    struct Menu {
        open: bool,
        lit: usize,
    }
    let id = ui.id(name);
    let r = ui.response(id);
    let before = *value;
    let first = any.is_some() as usize;
    let rows = options.len() + first;
    let row_of = |v: Option<usize>| v.map_or(0, |v| v + first);
    let (mut open, mut lit) = ui.state(id, || Menu { open: false, lit: 0 }, |_, m| (m.open, m.lit));
    let (keys, mut moved) = (ui.keys(id), false);
    let choice = |row: usize| row.checked_sub(first).filter(|v| *v < options.len());
    if r.clicked() {
        if open && !keys.is_empty() {
            *value = choice(lit)
        }
        (open, lit) = (!open, if open { lit } else { row_of(*value) });
    }
    for k in keys {
        let to = match () {
            _ if k.is(NamedKey::ArrowDown) => (lit + 1).min(rows.saturating_sub(1)),
            _ if k.is(NamedKey::ArrowUp) => lit.saturating_sub(1),
            _ if k.is(NamedKey::Home) => 0,
            _ if k.is(NamedKey::End) => rows.saturating_sub(1),
            _ => continue,
        };
        (open, lit, moved) = (true, if open { to } else { row_of(*value) }, true);
    }
    let t = ui.theme;
    // With an "any", a pill that is not on "any" is a filter in use: it must stand out.
    let used = any.is_some() && value.is_some();
    let on = ui.ease(id.with("on"), used, SNAPPY);
    let hover = ui.ease(id.with("hover"), r.hovered || open, QUICK);
    let press = ui.spring(id.with("press"), r.pressed as u8 as f32, Motion::new(0.22, 0.62));
    let turn = ui.ease(id.with("turn"), open, SNAPPY);
    let paper = Color::lch(0.95, 0.018, t.hue);
    let ink = t.soft.lerp(t.text, hover).lerp(t.on_accent, on);
    let shown = value.and_then(|v| options.get(v).cloned()).unwrap_or_else(|| name.to_string());
    let el = El::row().key(name).h(30.0).radius(15.0).pads([0.0, 9.0, 0.0, 12.0]).gap(4.0).bg(ui.lift(hover).lerp(paper, on));
    let el = el.scale(1.0 - 0.04 * press).cursor(Cursor::Pointer);
    let el = el.sense(Sense::CLICK).focusable(Takes::Arrows).ring(3.0).access(Role::ComboBox, name);
    let label = shown.clone();
    ui.with(el.access_with(|n| {
        n.set_value(label);
        n.set_expanded(open);
    }), |ui| {
        ui.add(El::text(shown, type_::BUTTON).color(ink));
        ui.add(El::icon(icon::CHEVRON_DOWN, 13.0, ink.fade(0.8)).rotate(turn * std::f32::consts::PI));
    });
    let wide = options.iter().map(|o| ui.measure(o, &type_::LABEL).x).fold(110.0, f32::max) + 62.0;
    const ROW: f32 = 34.0;
    let slide = ui.spring(id.with("lit"), lit as f32, Motion::new(0.18, 0.9));
    // A long list scrolls, and the row the keys are on stays in sight.
    let all = rows as f32 * ROW + 12.0;
    let high = all.min(ui.size.y - r.rect.bottom() - 24.0).max(4.0 * ROW);
    drop_down(ui, name, r.rect, wide, &mut open, |ui, close| {
        let list = ui.id("list");
        if moved {
            ui.scroll(list, |s| {
                let (top, bottom) = (lit as f32 * ROW, (lit + 1) as f32 * ROW + 12.0 - high);
                if !(bottom..=top).contains(&s.target()) {
                    s.glide_to(if s.target() > top { top } else { bottom }, FLUID)
                }
            });
        }
        ui.scroll_y(El::col().key("list").w_full().h(high), |ui| {
        let menu = El::col().pad(6.0).w_full().access(Role::ListBox, name).paint(move |p, r| {
            let at = rect(r.x + 6.0, r.y + 6.0 + slide * ROW, r.w - 12.0, ROW);
            p.quad(Quad::new(at, WHITE.alpha(0.13)).radius(13.0));
        });
        ui.with(menu, |ui| {
            for i in 0..rows {
                let words = choice(i).map_or_else(|| any.unwrap_or_default().to_string(), |v| options[v].clone());
                let rid = ui.id(i);
                let r = ui.response(rid);
                if r.hovered {
                    lit = i
                }
                if r.clicked() {
                    *value = choice(i);
                    *close = true
                }
                let el = El::row().key(i).h(ROW).w_full().pad_xy(11.0, 0.0).gap(12.0).between().sense(Sense::CLICK);
                ui.with(el.cursor(Cursor::Pointer).access(Role::ListBoxOption, words.as_str()), |ui| {
                    ui.add(El::text(words, type_::LABEL));
                    if i == row_of(*value) {
                        ui.add(El::icon(icon::CHECK, 14.0, t.accent));
                    }
                });
            }
        });
        });
    });
    ui.state(id, || Menu { open: false, lit: 0 }, |_, m| (m.open, m.lit) = (open, lit));
    *value != before
}

/// A small toggle in a row of filters.
pub fn chip(ui: &mut Ui, key: &str, label: &str, icon: Option<Icon>, on: bool) -> Response {
    let id = ui.id(key);
    let r = ui.response(id);
    let k = ui.ease(id.with("on"), on, SNAPPY);
    let hover = ui.ease(id.with("hover"), r.hovered, QUICK);
    let press = ui.spring(id.with("press"), r.pressed as u8 as f32, Motion::new(0.22, 0.62));
    let t = ui.theme;
    let ink = t.soft.lerp(t.text, hover).lerp(t.on_accent, k);
    let only = icon.is_some() && label.is_empty();
    let el = El::row().key(key).h(30.0).radius(15.0).gap(6.0).centered().bg(ui.lift(hover).lerp(Color::lch(0.95, 0.018, t.hue), k));
    let el = if only { el.w(34.0) } else { el.pad_xy(12.0, 0.0) };
    let el = el.scale(1.0 - 0.05 * press).cursor(Cursor::Pointer);
    let el = el.sense(Sense::CLICK).focusable(Takes::Activate).ring(3.0);
    ui.with(el.access(Role::Button, if only { key } else { label }).access_toggled(on), |ui| {
        if let Some(i) = icon {
            ui.add(El::icon(i, 14.5, ink));
        }
        if !label.is_empty() {
            ui.add(El::text(label.to_string(), type_::BUTTON).color(ink));
        }
    });
    r
}

pub fn light_color(t: &Theme, l: Light) -> Color {
    match l {
        Light::Dark => t.faint,
        Light::Green => t.good,
        Light::Amber => t.warn,
        Light::Red => t.bad,
    }
}

/// What went wrong, and the one button that fixes it.
pub fn trouble(ui: &mut Ui, cx: &mut Cx, n: &Notice, narrow: bool) {
    let acts = words::acts(&n.problem);
    let t = ui.theme;
    let color = light_color(&t, n.problem.light());
    let el = El::col().key(("trouble", n.id as usize)).w_full().radius(20.0).pads([13.0, 14.0, 13.0, 14.0]).gap(10.0);
    let el = el.bg(BLACK.alpha(0.26)).edge(color.alpha(0.55), color.alpha(0.20));
    ui.with(el.access(Role::Alert, n.problem.title()), |ui| {
        ui.with(El::row().w_full().gap(11.0).items(AlignItems::START), |ui| {
            ui.with(El::row().pads([1.0, 0.0, 0.0, 0.0]), |ui| ui.add(El::icon(icon::WARNING, 18.0, color)));
            ui.with(El::col().grow(1.0).gap(2.0), |ui| {
                ui.add(El::text(n.problem.title(), type_::LABEL.weight(640.0).wrap()));
                let detail = n.problem.detail();
                if !detail.is_empty() {
                    ui.add(El::text(detail, type_::SMALL.wrap()).color(t.soft));
                }
            });
            // Red stays until it is solved: nobody hears anything while it lasts.
            if n.problem.light() != Light::Red && IconButton::new(icon::CLOSE, "Not now").size(24.0).plain().show(ui).clicked() {
                cx.send(vc_core::Command::Dismiss(n.id))
            }
        });
        if acts {
            ui.with(El::row().w_full().pads([0.0, 0.0, 0.0, if narrow { 0.0 } else { 29.0 }]), |ui| {
                let (label, _) = n.problem.fix();
                if Button::new(label).key(("fix", n.id as usize)).height(32.0).selected(true).show(ui).clicked() {
                    cx.fix(n)
                }
            });
        }
    });
}

/// A line to read aloud. Its words light up as they are spoken, and a hint helps with the level.
pub fn reading(ui: &mut Ui, r: &Reading) {
    let t = ui.theme;
    let read = ui.spring(Id::new("reading"), r.progress, Motion::new(0.35, 1.0).eps(0.0005));
    words_lit(ui, &r.line, read, type_::TITLE.weight(560.0).line_height(1.35), unread(&t), false);
    let (hint, calm) = coaching(r.hint);
    ui.add(El::text(hint, type_::SMALL).color(if calm { t.soft } else { t.warn }).access(Role::Status, hint));
}

/// What helps the reader right now, and whether all is well.
pub fn coaching(h: Hint) -> (&'static str, bool) {
    match h {
        Hint::Good => ("Listening.", true),
        Hint::Waiting => ("Read the line above.", true),
        Hint::Dead => ("The microphone sends silence. Is it switched off?", false),
        Hint::TooQuiet => ("A little louder, or come closer.", false),
        Hint::Clipping => ("A little quieter, or move back.", false),
        Hint::Noisy => ("It is loud around you. A quieter place helps.", false),
    }
}

/// The words of a line that still has to be read: quieter, but easy to read.
pub fn unread(t: &Theme) -> Color {
    t.text.alpha(0.56)
}

/// A line whose words are lit up to `read`, 0..1: how far it was read, or how far it was played. The others
/// have the colour `rest`.
pub fn words_lit(ui: &mut Ui, line: &str, read: f32, style: TextStyle, rest: Color, centered: bool) {
    let t = ui.theme;
    let words: Vec<&str> = line.split_whitespace().collect();
    // A long word takes longer to say.
    let weight = |w: &str| w.len() as f32 + 2.0;
    let all: f32 = words.iter().map(|w| weight(w)).sum();
    let el = El::row().key("line").w_full().wrap().gap(0.0).access(Role::Paragraph, line);
    ui.with(if centered { el.centered() } else { el }, |ui| {
        let mut before = 0.0;
        for (i, w) in words.iter().enumerate() {
            let k = ((read * all - before) / weight(w)).clamp(0.0, 1.0);
            before += weight(w);
            ui.add(El::text(format!("{w} "), style).key(i).color(rest.lerp(t.text, k)));
        }
    });
}

/// Text that changes: the old line leaves upwards while the new one arrives from below.
pub fn swap_text(ui: &mut Ui, key: &'static str, text: String, style: TextStyle, color: Color, w: f32) {
    struct Lines {
        serial: usize,
        now: String,
        before: Option<String>,
        /// The last picture this was in.
        seen: u64,
    }
    let id = Id::new("swap").with(key);
    let new = text.clone();
    let frame = ui.frame_number();
    let (serial, before) = ui.state(id, || Lines { serial: 0, now: new.clone(), before: None, seen: frame }, |_, l| {
        // Seen again after a while: what it said then is long gone.
        if frame - std::mem::replace(&mut l.seen, frame) > 2 {
            (l.serial, l.before, l.now) = (0, None, new.clone())
        }
        if l.now != new {
            l.before = Some(std::mem::replace(&mut l.now, new.clone()));
            l.serial += 1;
        }
        (l.serial, l.before.clone())
    });
    ui.with(El::col().key(key).w(w), |ui| {
        let line = |s: String| El::text(s, style.wrap()).color(color).max_w(w);
        let k = if serial == 0 { 1.0 } else { ui.spring_from(id.with(serial), 0.0, 1.0, Motion::new(0.42, 0.95)) };
        let o = k.clamp(0.0, 1.0);
        if let Some(b) = before.filter(|_| o < 0.99) {
            let gone = (o * 2.2).min(1.0);
            ui.add(line(b).key("before").at(0.0, 0.0).w(w).layer(1.0 - gone, 5.0 * gone).shift(0.0, -12.0 * o));
        }
        let shown = ((o - 0.25) / 0.75).max(0.0);
        ui.add(line(text.clone()).key("now").w(w).opacity(shown).shift(0.0, 10.0 * (1.0 - o)).access(Role::Status, text));
    });
}

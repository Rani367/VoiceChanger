//! Buttons, switches, segments, progress and drop targets.
use crate::prelude::*;
use crate::{icon::Icon, input::Cursor, ui::Takes};
use std::{borrow::Cow, path::PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Filled with the accent, flat: no gradient, bevel or glow. One per screen.
    Primary,
    Soft,
    /// No background until the pointer is over it.
    Plain,
}

pub struct Button {
    label: Cow<'static, str>,
    icon: Option<Icon>,
    kind: Kind,
    selected: bool,
    disabled: bool,
    height: f32,
    key: Option<u64>,
    wide: bool,
    flush: [bool; 2],
}

impl Button {
    pub fn new(label: impl Into<Cow<'static, str>>) -> Self {
        let label = label.into();
        Self {
            label,
            icon: None,
            kind: Kind::Soft,
            selected: false,
            disabled: false,
            height: 38.0,
            key: None,
            wide: false,
            flush: [false; 2],
        }
    }
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }
    pub fn kind(mut self, kind: Kind) -> Self {
        self.kind = kind;
        self
    }
    pub fn primary(self) -> Self {
        self.kind(Kind::Primary)
    }
    /// On, for buttons that open or hold something.
    pub fn selected(mut self, on: bool) -> Self {
        self.selected = on;
        self
    }
    pub fn disabled(mut self, d: bool) -> Self {
        self.disabled = d;
        self
    }
    pub fn height(mut self, h: f32) -> Self {
        self.height = h;
        self
    }
    /// Needed when the label changes while the button stays the same button.
    pub fn key(mut self, key: impl crate::ui::Key) -> Self {
        self.key = Some(key.mix(1));
        self
    }
    /// The id to pass to [`Ui::set_focus`] from the same parent, for a button with this key.
    pub fn id(ui: &Ui, key: impl crate::ui::Key) -> Id {
        ui.id(key.mix(1) as usize)
    }
    pub fn wide(mut self) -> Self {
        self.wide = true;
        self
    }
    /// For a button without a box at the left end of a column: its words line up with the edge, not its box.
    pub fn flush_start(mut self) -> Self {
        self.flush[0] = true;
        self
    }
    /// The same at the right end.
    pub fn flush_end(mut self) -> Self {
        self.flush[1] = true;
        self
    }

    pub fn show(self, ui: &mut Ui) -> Response {
        let key = self.key.map_or_else(|| Id::ROOT.with(&*self.label).0 as usize, |k| k as usize);
        let id = ui.id(key);
        let r = ui.response(id);
        let hover = ui.ease(id.with("hover"), r.hovered && !self.disabled, QUICK);
        let press = ui.spring(id.with("press"), (r.pressed && r.hovered) as u8 as f32, Motion::new(0.22, 0.62));
        let on = ui.ease(id.with("on"), self.selected, SNAPPY);
        let dim = ui.ease(id.with("dim"), self.disabled, SMOOTH);
        let t = ui.theme;
        let paper = Color::lch(0.95, 0.018, t.hue);
        let (bg, ink) = match self.kind {
            // Out of use it is a quiet button that can still be read.
            Kind::Primary => (t.accent.lerp(WHITE, 0.25 * hover).lerp(t.surface, dim), t.on_accent.lerp(t.soft, dim)),
            Kind::Soft => (ui.lift(hover).lerp(paper, on), t.text.lerp(t.on_accent, on)),
            Kind::Plain => {
                (WHITE.alpha(0.09 * hover).lerp(paper, on), t.soft.lerp(t.text, hover).lerp(t.on_accent, on))
            }
        };
        let radius = self.height * 0.5;
        let mut el = El::row().key(key).h(self.height).centered().gap(8.0).radius(radius).bg(bg);
        let before = if self.icon.is_some() { 14.0 } else { 17.0 };
        el = el.pads([0.0, 17.0, 0.0, before]);
        let [start, end] = self.flush;
        el = el.margins([0.0, if end { -17.0 } else { 0.0 }, 0.0, if start { -before } else { 0.0 }]);
        if self.wide {
            el = el.w_full()
        }
        let el = el
            .scale(1.0 - 0.045 * press)
            .opacity(1.0 - if self.kind == Kind::Primary { 0.15 } else { 0.45 } * dim)
            .sense(Sense::CLICK)
            .focusable(Takes::Activate)
            .disabled(self.disabled)
            .cursor(if self.disabled { Cursor::Default } else { Cursor::Pointer })
            .ring(3.0)
            .access(Role::Button, &*self.label);
        ui.with(el, |ui| {
            if let Some(icon) = self.icon {
                ui.add(El::icon(icon, 16.5, ink));
            }
            ui.add(El::text(self.label, type_::BUTTON).color(ink));
        });
        r
    }
}

pub struct IconButton {
    icon: Icon,
    label: &'static str,
    size: f32,
    selected: bool,
    plain: bool,
    key: &'static str,
}

impl IconButton {
    /// The label is for the tooltip and for screen readers.
    pub fn new(icon: Icon, label: &'static str) -> Self {
        Self { icon, label, size: 34.0, selected: false, plain: false, key: label }
    }
    pub fn size(mut self, s: f32) -> Self {
        self.size = s;
        self
    }
    pub fn selected(mut self, on: bool) -> Self {
        self.selected = on;
        self
    }
    pub fn plain(mut self) -> Self {
        self.plain = true;
        self
    }
    /// Needed when the label changes while the button stays the same button.
    pub fn key(mut self, key: &'static str) -> Self {
        self.key = key;
        self
    }
    pub fn show(self, ui: &mut Ui) -> Response {
        let id = ui.id(self.key);
        let r = ui.response(id);
        let hover = ui.ease(id.with("hover"), r.hovered, QUICK);
        let press = ui.spring(id.with("press"), (r.pressed && r.hovered) as u8 as f32, Motion::new(0.22, 0.55));
        let on = ui.ease(id.with("on"), self.selected, SNAPPY);
        let t = ui.theme;
        let rest = if self.plain { WHITE.alpha(0.0) } else { t.surface };
        let bg = rest.lerp(t.surface_hover, hover).lerp(t.accent, on);
        let ink = t.soft.lerp(t.text, hover.max(0.4)).lerp(t.on_accent, on);
        let (size, icon) = (self.size, self.icon);
        let el = El::canvas(size, size, move |p, r| p.icon(icon, r.center(), size * 0.47, 2.0, ink));
        let el = el.key(self.key).bg(bg).radius(size * 0.5).scale(1.0 - 0.1 * press);
        let el = el.sense(Sense::CLICK).focusable(Takes::Activate).cursor(Cursor::Pointer).ring(3.0);
        ui.add(el.access(Role::Button, self.label));
        ui.tooltip(&r, self.label);
        r
    }
}

/// An on/off switch, with an optional label and explanation that also flip it.
pub struct Toggle {
    label: &'static str,
    help: Cow<'static, str>,
}

impl Toggle {
    pub fn new(label: &'static str) -> Self {
        Self { label, help: "".into() }
    }
    pub fn help(mut self, help: impl Into<Cow<'static, str>>) -> Self {
        self.help = help.into();
        self
    }
    /// Returns true when it was flipped.
    pub fn show(self, ui: &mut Ui, on: &mut bool) -> bool {
        let id = ui.id(self.label);
        let r = ui.response(id);
        if r.clicked() {
            *on = !*on
        }
        let m = Motion::new(0.28, 0.78);
        let t = ui.ease(id.with("on"), *on, m);
        let color = ui.ease(id.with("color"), *on, SMOOTH);
        let hold = ui.ease(id.with("hold"), r.pressed, QUICK);
        let hover = ui.ease(id.with("hover"), r.hovered, QUICK);
        let th = ui.theme;
        let el = El::row().key(self.label).w_full().gap(16.0).between();
        let el = el.sense(Sense::CLICK).focusable(Takes::Activate).cursor(Cursor::Pointer).ring(6.0).radius(10.0);
        ui.with(el.access(Role::Switch, self.label).access_toggled(*on), |ui| {
            ui.with(El::col().gap(2.0).shrink(), |ui| {
                ui.add(El::text(self.label, type_::LABEL));
                if !self.help.is_empty() {
                    ui.add(El::text(self.help, type_::SMALL.wrap()).color(th.soft));
                }
            });
            ui.add(El::canvas(42.0, 25.0, move |p, r| {
                let off = WHITE.alpha(0.14 + 0.06 * hover);
                let c = off.lerp(th.accent, color);
                p.quad(Quad::new(r, c).radius(12.5).border(1.0, WHITE.alpha(0.06)));
                // The knob leans into its move: held, it stretches towards where it will go.
                let w = 19.0 + 5.0 * hold;
                let x = r.x + 3.0 + (r.w - 6.0 - w) * t;
                let knob = rect(x, r.y + 3.0, w, 19.0);
                p.shadow(knob, 9.5.into(), Shadow::new(BLACK.alpha(0.35), 3.0, 1.5));
                p.quad(Quad::new(knob, Color::lch(0.985, 0.006, th.hue)).radius(9.5));
            }));
        });
        r.clicked()
    }
}

/// A row of choices with a thumb that slides between them.
pub struct Segmented<'a> {
    label: &'static str,
    options: &'a [&'static str],
}

impl<'a> Segmented<'a> {
    pub fn new(label: &'static str, options: &'a [&'static str]) -> Self {
        Self { label, options }
    }
    pub fn show(self, ui: &mut Ui, value: &mut usize) -> bool {
        let id = ui.id(self.label);
        let n = self.options.len().max(1);
        let before = *value;
        let r = ui.response(id);
        if r.down
            && let Some(p) = ui.pointer
        {
            *value = (((p.x - r.rect.x - 3.0) / (r.rect.w - 6.0).max(1.0) * n as f32).max(0.0) as usize).min(n - 1)
        }
        for k in ui.keys(id) {
            use crate::input::NamedKey as K;
            match () {
                _ if k.is(K::ArrowLeft) || k.is(K::ArrowUp) => *value = value.saturating_sub(1),
                _ if k.is(K::ArrowRight) || k.is(K::ArrowDown) => *value = (*value + 1).min(n - 1),
                _ if k.is(K::Home) => *value = 0,
                _ if k.is(K::End) => *value = n - 1,
                _ => {}
            }
        }
        // Two springs, one for each side: the thumb stretches as it goes.
        let v = *value as f32;
        let (fast, slow) = (Motion::new(0.24, 0.92), Motion::new(0.36, 0.86));
        let was = ui.spring(id.with("mid"), v, SNAPPY);
        let ahead = v >= was;
        let left = ui.spring(id.with("left"), v, if ahead { slow } else { fast });
        let right = ui.spring(id.with("right"), v + 1.0, if ahead { fast } else { slow });
        let press = ui.ease(id.with("press"), r.pressed, QUICK);
        let t = ui.theme;
        let el = El::row().key(self.label).w_full().h(36.0).radius(18.0).bg(t.well).pad(3.0);
        let el = el.sense(Sense::CLICK).focusable(Takes::Arrows).cursor(Cursor::Pointer).ring(3.0);
        let el = el.border(1.0, WHITE.alpha(0.05)).access(Role::RadioGroup, self.label);
        let el = el.paint(move |p, r| {
            let w = (r.w - 6.0) / n as f32;
            let thumb = rect(r.x + 3.0 + left * w, r.y + 3.0, (right - left).max(0.2) * w, r.h - 6.0).inset(press);
            p.shadow(thumb, 15.0.into(), Shadow::new(BLACK.alpha(0.35), 5.0, 2.0));
            p.quad(Quad::new(thumb, Color::lch(0.95, 0.018, t.hue)).radius(15.0));
        });
        ui.with(el, |ui| {
            for (i, option) in self.options.iter().enumerate() {
                let near = (1.0 - (i as f32 - was).abs()).clamp(0.0, 1.0);
                let el = El::row().grow(1.0).h_full().centered().access(Role::RadioButton, *option);
                ui.with(el.access_toggled(i == *value), |ui| {
                    ui.add(El::text(*option, type_::BUTTON).color(t.soft.lerp(t.on_accent, near)))
                });
            }
        });
        *value != before
    }
}

/// A bar for work with a known end, or a moving glint for work without.
pub struct Progress {
    label: &'static str,
    value: Option<f32>,
}

impl Progress {
    pub fn new(label: &'static str, value: impl Into<Option<f32>>) -> Self {
        Self { label, value: value.into() }
    }
    pub fn show(self, ui: &mut Ui) {
        let id = ui.id(self.label);
        let v = self.value.map(|v| v.clamp(0.0, 1.0));
        let x = ui.spring(id.with("x"), v.unwrap_or(0.0), Motion::new(0.5, 1.0));
        let time = ui.time as f32;
        if v.is_none() {
            ui.animate()
        }
        let t = ui.theme;
        let el = El::row().key(self.label).w_full().h(6.0).radius(3.0).bg(WHITE.alpha(0.12)).clip();
        let el = el.access(Role::ProgressIndicator, self.label).access_with(|n| {
            if let Some(v) = v {
                n.set_numeric_value(v as f64 * 100.0);
                n.set_min_numeric_value(0.0);
                n.set_max_numeric_value(100.0);
            }
        });
        ui.add(el.paint(move |p, r| {
            let bar = match v {
                Some(_) => rect(r.x, r.y, (r.w * x).max(if x > 0.002 { 6.0 } else { 0.0 }), r.h),
                None => {
                    let s = (time * 0.9).fract();
                    let e = |s: f32| s * s * (3.0 - 2.0 * s);
                    let (a, b) = (e((s * 1.6 - 0.6).clamp(0.0, 1.0)), e((s * 1.6).clamp(0.0, 1.0)));
                    rect(r.x + r.w * a, r.y, r.w * (b - a), r.h)
                }
            };
            let c = t.accent;
            p.quad(Quad::new(bar, c).radius(3.0));
        }));
    }
    /// A small ring, for inside buttons and cards.
    pub fn ring(self, ui: &mut Ui, size: f32) {
        let id = ui.id(self.label);
        let x = ui.spring(id.with("x"), self.value.unwrap_or(0.28).clamp(0.0, 1.0), Motion::new(0.5, 1.0));
        let turn = if self.value.is_none() { ui.time as f32 * 5.0 } else { 0.0 };
        if self.value.is_none() {
            ui.animate()
        }
        let t = ui.theme;
        let el = El::canvas(size, size, move |p, r| {
            let (c, radius, n) = (r.center(), size * 0.5 - 1.6, 40);
            for i in 0..n {
                let a = i as f32 / n as f32;
                let k = ((x - a) * n as f32).clamp(0.0, 1.0);
                let angle = turn + a * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
                let at = c + vec2(angle.cos(), angle.sin()) * radius;
                let dot = rect(at.x - 1.5, at.y - 1.5, 3.0, 3.0);
                p.quad(Quad::new(dot, WHITE.alpha(0.13).lerp(t.accent, k)).radius(1.5));
            }
        });
        ui.add(el.key(self.label).access(Role::ProgressIndicator, self.label));
    }
}

/// Where files can be dropped, or clicked to choose one.
pub struct DropZone {
    label: &'static str,
    help: &'static str,
    height: f32,
}

impl DropZone {
    pub fn new(label: &'static str, help: &'static str) -> Self {
        Self { label, help, height: 132.0 }
    }
    pub fn height(mut self, h: f32) -> Self {
        self.height = h;
        self
    }
    /// The response reports clicks; the list holds files that were just dropped.
    pub fn show(self, ui: &mut Ui) -> (Response, Vec<PathBuf>) {
        let id = ui.id(self.label);
        let r = ui.response(id);
        let files = ui.files(id);
        let dragging = !ui.files_over.is_empty();
        let over = dragging && ui.pointer.is_none_or(|p| r.rect.contains(p));
        let hot = ui.ease(id.with("hot"), over, BOUNCY);
        let near = ui.ease(id.with("near"), dragging || r.hovered, SNAPPY);
        let march = if dragging {
            ui.animate();
            ui.time as f32 * 22.0
        } else {
            0.0
        };
        let t = ui.theme;
        let el = El::col().key(self.label).w_full().h(self.height).centered().gap(4.0).radius(22.0);
        let el = el.bg(t.surface.lerp(t.accent.alpha(0.20), hot.clamp(0.0, 1.0)).fade(0.7 + 0.3 * near));
        let el = el.sense(Sense::CLICK.and(Sense::FILES)).focusable(Takes::Activate).cursor(Cursor::Pointer).ring(3.0);
        let el = el.scale(1.0 + 0.012 * hot).access(Role::Button, format!("{}. {}", self.label, self.help));
        let line = WHITE.alpha(0.26).lerp(t.accent, near.max(hot).clamp(0.0, 1.0));
        ui.with(el.paint(move |p, r| dashes(p, r.inset(1.0), 21.0, march, line)), |ui| {
            let icon = El::canvas(30.0, 30.0, move |p, r| {
                p.icon(icon::UPLOAD, r.center() - vec2(0.0, 5.0 * hot), 24.0, 1.8, t.text)
            });
            ui.add(icon);
            ui.add(El::text(self.label, type_::LABEL));
            ui.add(El::text(self.help, type_::SMALL).color(t.soft));
        });
        (r, files)
    }
}

/// A dashed rounded outline whose dashes can march.
fn dashes(p: &mut Painter, r: Rect, radius: f32, phase: f32, color: Color) {
    let (w, h) = (r.w - 2.0 * radius, r.h - 2.0 * radius);
    let arc = radius * std::f32::consts::FRAC_PI_2;
    let total = 2.0 * (w + h) + 4.0 * arc;
    let n = (total / 13.0).round();
    // Walks the outline clockwise from the top left.
    let point = |mut s: f32| -> (Vec2, f32) {
        let q = std::f32::consts::FRAC_PI_2;
        let corners = [vec2(r.right(), r.y), vec2(r.right(), r.bottom()), vec2(r.x, r.bottom()), vec2(r.x, r.y)];
        for (i, len) in [w, h, w, h].into_iter().enumerate() {
            let angle = i as f32 * q;
            let along = vec2(angle.cos(), angle.sin());
            let across = vec2(-along.y, along.x);
            if s < len {
                return (corners[i] - along * (radius + len - s), angle);
            }
            s -= len;
            if s < arc {
                let a = s / radius;
                let c = corners[i] - along * radius + across * radius;
                return (c + along * (a.sin() * radius) - across * (a.cos() * radius), angle + a);
            }
            s -= arc;
        }
        (vec2(r.x + radius, r.y), 0.0)
    };
    for i in 0..n as usize {
        let (at, angle) = point((i as f32 * total / n + phase).rem_euclid(total));
        p.with_transform(Affine::rotate(angle).around(at), |p| {
            p.quad(Quad::new(rect(at.x - 3.5, at.y - 0.8, 7.0, 1.6), color).radius(0.8));
        });
    }
}

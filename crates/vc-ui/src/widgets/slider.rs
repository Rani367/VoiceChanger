//! A slider that can be dragged, nudged, scrolled, typed at with the arrows, and reset.
use crate::input::{Cursor, NamedKey as K};
use crate::prelude::*;
use accesskit::{Action, ActionData};

pub struct Slider {
    label: &'static str,
    min: f32,
    max: f32,
    step: f32,
    home: f32,
    from_home: bool,
    ends: Option<(&'static str, &'static str)>,
    format: Box<dyn Fn(f32) -> String>,
    disabled: bool,
    still: bool,
}

impl Slider {
    pub fn new(label: &'static str, range: std::ops::RangeInclusive<f32>) -> Self {
        let (min, max) = range.into_inner();
        Self {
            label,
            min,
            max,
            step: (max - min) / 100.0,
            home: min,
            from_home: false,
            ends: None,
            format: Box::new(|v| format!("{v:.0}")),
            disabled: false,
            still: false,
        }
    }
    /// Leaves the wheel to the scrolling page it is on. Otherwise whoever scrolls past it changes it.
    pub fn in_page(mut self) -> Self {
        self.still = true;
        self
    }
    /// The value a double click goes back to. The bar grows from here, and the thumb sticks a little.
    pub fn home(mut self, v: f32) -> Self {
        (self.home, self.from_home) = (v, true);
        self
    }
    /// The value a double click goes back to, for a bar that still grows from the left.
    pub fn usual(mut self, v: f32) -> Self {
        self.home = v;
        self
    }
    /// How far an arrow key moves.
    pub fn step(mut self, step: f32) -> Self {
        self.step = step;
        self
    }
    pub fn ends(mut self, low: &'static str, high: &'static str) -> Self {
        self.ends = Some((low, high));
        self
    }
    pub fn format(mut self, f: impl Fn(f32) -> String + 'static) -> Self {
        self.format = Box::new(f);
        self
    }
    pub fn disabled(mut self, d: bool) -> Self {
        self.disabled = d;
        self
    }

    /// Returns true while the value changes.
    pub fn show(self, ui: &mut Ui, value: &mut f32) -> bool {
        const INSET: f32 = 13.0;
        /// Unrounded position while dragging.
        struct Raw(f32);
        let id = ui.id(self.label);
        let track = id.with("track");
        let r = ui.response(track);
        let before = *value;
        let span = self.max - self.min;
        let frac = |v: f32| ((v - self.min) / span).clamp(0.0, 1.0);
        let home = frac(self.home);
        let run = (r.rect.w - 2.0 * INSET).max(1.0);
        let fine = if ui.mods.shift { 0.12 } else { 1.0 };

        if r.double_clicked() {
            *value = self.home
        } else if r.down || r.pressed {
            let thumb = r.rect.x + INSET + frac(*value) * run;
            let jump =
                ui.pointer.filter(|p| r.down && (p.x - thumb).abs() > 12.0).map(|p| (p.x - r.rect.x - INSET) / run);
            let start = frac(*value);
            let raw = ui.state(
                track,
                || Raw(start),
                |_, raw| {
                    if r.down {
                        raw.0 = jump.unwrap_or(start)
                    }
                    raw.0 += r.drag.x / run * fine;
                    raw.0
                },
            );
            let near = self.from_home && (raw - home).abs() < 0.022 && fine == 1.0;
            *value = if near { self.home } else { self.min + raw.clamp(0.0, 1.0) * span };
        }
        let wheel = ui.wheel(track);
        if wheel != Vec2::ZERO {
            let d = if wheel.x.abs() > wheel.y.abs() { wheel.x } else { -wheel.y };
            *value += d / 420.0 * span * fine;
        }
        for k in ui.keys(track) {
            let step = self.step * if k.mods.shift { 10.0 } else { 1.0 };
            match () {
                _ if k.is(K::ArrowRight) || k.is(K::ArrowUp) => *value += step,
                _ if k.is(K::ArrowLeft) || k.is(K::ArrowDown) => *value -= step,
                _ if k.is(K::PageUp) => *value += self.step * 10.0,
                _ if k.is(K::PageDown) => *value -= self.step * 10.0,
                _ if k.is(K::Home) => *value = self.min,
                _ if k.is(K::End) => *value = self.max,
                _ => {}
            }
        }
        for (action, data) in ui.access_actions(track) {
            match (action, data) {
                (Action::Increment, _) => *value += self.step,
                (Action::Decrement, _) => *value -= self.step,
                (Action::SetValue, Some(ActionData::NumericValue(v))) if v.is_finite() => *value = v as f32,
                _ => {}
            }
        }
        *value = value.clamp(self.min, self.max);

        // Follow a finger exactly, glide after everything else.
        let x = frac(*value);
        let shown =
            if r.pressed && !r.down && r.drag != Vec2::ZERO { Motion::new(0.05, 1.0) } else { Motion::new(0.20, 0.92) };
        let x = ui.spring(track.with("x"), x, shown);
        let hover = ui.ease(track.with("hover"), r.hovered || r.pressed, QUICK);
        let hold = ui.spring(track.with("hold"), r.pressed as u8 as f32, Motion::new(0.26, 0.66));
        let talk = ui.ease(track.with("talk"), r.pressed || r.focus_visible, SNAPPY);
        let t = ui.theme;
        let text = (self.format)(*value);
        let (from_home, ends) = (self.from_home, self.ends);

        ui.with(El::col().key(self.label).w_full().gap(7.0).opacity(if self.disabled { 0.45 } else { 1.0 }), |ui| {
            ui.with(El::row().w_full().between(), |ui| {
                ui.add(El::text(self.label, type_::LABEL));
                let ink = t.soft.lerp(t.text, talk.max(hover * 0.6));
                ui.add(El::text(text.clone(), type_::SMALL.weight(560.0).tabular()).color(ink));
            });
            let el = El::row().w_full().h(28.0).radius(14.0).bg(t.well).border(1.0, WHITE.alpha(0.045 + 0.05 * hover));
            let wheel = if self.still { Sense::NONE } else { Sense::WHEEL };
            let el = el.sense(Sense::CLICK.and(Sense::DRAG).and(wheel)).focusable(Takes::Arrows).ring(3.0);
            let el = el.cursor(Cursor::EwResize).disabled(self.disabled).access(Role::Slider, self.label);
            let (min, max, step, now) = (self.min as f64, self.max as f64, self.step as f64, *value as f64);
            let el = el.access_with(|n| {
                n.set_numeric_value(now);
                n.set_min_numeric_value(min);
                n.set_max_numeric_value(max);
                n.set_numeric_value_step(step);
                n.set_value(text);
                n.add_action(Action::Increment);
                n.add_action(Action::Decrement);
                n.add_action(Action::SetValue);
            });
            // The track's own id is what everything above asked about.
            let el = el.paint(move |p, r| {
                let run = r.w - 2.0 * INSET;
                let at = |f: f32| r.x + INSET + f * run;
                let (cy, cx) = (r.center().y, at(x));
                if from_home {
                    p.quad(Quad::new(rect(at(home) - 0.75, cy - 6.0, 1.5, 12.0), WHITE.alpha(0.30)).radius(0.75));
                }
                let zero = if from_home { at(home) } else { r.x + 9.0 };
                let h = 5.0 + 1.5 * hover;
                let bar = rect(zero.min(cx), cy - h * 0.5, (cx - zero).abs(), h);
                p.quad(Quad::new(bar, t.accent).radius(h * 0.5));
                let (w, h) = (14.0 + 1.0 * hover + 3.0 * hold, 19.0 + 1.0 * hover - 1.5 * hold);
                let thumb = rect(cx - w * 0.5, cy - h * 0.5, w, h);
                p.shadow(thumb, (w * 0.5).into(), Shadow::new(BLACK.alpha(0.40), 3.5, 1.5));
                p.quad(Quad::new(thumb, Color::lch(0.985, 0.006, t.hue)).radius(w * 0.5));
            });
            ui.add_as(track, el);
            if let Some((low, high)) = ends {
                ui.with(El::row().w_full().between().pads([0.0, 2.0, 0.0, 2.0]), |ui| {
                    ui.add(El::text(low, type_::SMALL).color(t.soft));
                    ui.add(El::text(high, type_::SMALL).color(t.soft));
                });
            }
        });
        *value != before
    }
}

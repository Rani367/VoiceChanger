//! Things above the page: popovers, sheets and toasts.
use crate::icon::Icon;
use crate::input::{Cursor, NamedKey as K};
use crate::prelude::*;

/// A frosted panel next to something. Closes on a click outside, Escape, or when told to.
pub struct Popover {
    key: &'static str,
    anchor: Rect,
    w: f32,
    h: f32,
}

impl Popover {
    pub fn new(key: &'static str, anchor: Rect) -> Self {
        Self { key, anchor, w: 240.0, h: 200.0 }
    }
    pub fn width(mut self, w: f32) -> Self {
        self.w = w;
        self
    }
    pub fn height(mut self, h: f32) -> Self {
        self.h = h;
        self
    }
    pub fn show(self, ui: &mut Ui, open: &mut bool, f: impl FnOnce(&mut Ui, &mut bool)) {
        let id = Id::new("popover").with(self.key);
        if *open && ui.shortcut(|k| k.is(K::Escape)) {
            *open = false
        }
        let Some(k) = ui.presence(id, *open, Motion::new(0.26, 0.82)) else { return };
        let below = self.anchor.bottom() + 8.0 + self.h < ui.size.y - 8.0;
        let y = if below { self.anchor.bottom() + 8.0 } else { (self.anchor.y - 8.0 - self.h).max(8.0) };
        let x = self.anchor.x.clamp(8.0, (ui.size.x - self.w - 8.0).max(8.0));
        let glass = ui.theme.glass(0.35);
        let was = *open;
        ui.overlay(self.key, was, |ui| {
            let outside = ui.add(El::row().key("outside").cover().sense(if was { Sense::CLICK } else { Sense::NONE }));
            let el = El::col().key("panel").at(x, y).size(self.w, self.h).radius(17.0).glass(glass).clip();
            let el = el.shadow(Shadow::new(BLACK.alpha(0.42), 20.0, 12.0)).sense(Sense::CLICK);
            let el = el.opacity(k.clamp(0.0, 1.0)).scale(0.92 + 0.08 * k).origin(0.5, if below { 0.0 } else { 1.0 });
            let mut close = false;
            ui.with(el, |ui| f(ui, &mut close));
            if was && (close || outside.clicked()) {
                *open = false
            }
        });
    }
}

/// A question or a small task in the middle of the window, with everything else put aside.
pub struct Sheet {
    title: &'static str,
    w: f32,
}

impl Sheet {
    pub fn new(title: &'static str) -> Self {
        Self { title, w: 420.0 }
    }
    pub fn width(mut self, w: f32) -> Self {
        self.w = w;
        self
    }
    pub fn show(self, ui: &mut Ui, open: &mut bool, f: impl FnOnce(&mut Ui, &mut bool)) {
        let id = Id::new("sheet").with(self.title);
        // The keys belong to the sheet as long as it is open. Then they go back to where they were.
        struct Before(bool, Option<Id>);
        let (was, before) = ui.state(id.with("focus"), || Before(false, None), |ui, b| {
            let was = std::mem::replace(&mut b.0, *open);
            if *open && !was {
                b.1 = ui.focused()
            }
            (was, b.1)
        });
        if *open && !was {
            ui.set_focus(None)
        } else if was && !*open {
            ui.set_focus(before)
        }
        if *open && ui.shortcut(|k| k.is(K::Escape)) {
            *open = false
        }
        let Some(k) = ui.presence(id, *open, Motion::new(0.40, 0.82)) else {
            return;
        };
        let glass = Glass { blur: 34.0, ..ui.theme.glass(0.45) };
        let was = *open;
        ui.overlay(self.title, was, |ui| {
            let o = k.clamp(0.0, 1.0);
            let scrim = El::row().key("scrim").cover().bg(BLACK.alpha(0.46 * o));
            let outside = ui.add(scrim.sense(if was { Sense::CLICK } else { Sense::NONE }));
            ui.with(El::col().key("middle").cover().centered(), |ui| {
                let el =
                    El::col().key("sheet").w(self.w).radius(26.0).glass(glass).pads([24.0, 26.0, 22.0, 26.0]).gap(14.0);
                let el = el.shadow(Shadow::new(BLACK.alpha(0.5), 34.0, 22.0)).sense(Sense::CLICK);
                let el = el.layer(o, 6.0 * (1.0 - o)).scale(0.93 + 0.07 * k).shift(0.0, 26.0 * (1.0 - k));
                let mut close = false;
                ui.with(el.access(Role::Dialog, self.title).access_with(|n| n.set_modal()), |ui| {
                    ui.add(El::text(self.title, type_::TITLE));
                    f(ui, &mut close)
                });
                if was && (close || outside.clicked()) {
                    *open = false
                }
            });
        });
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Good,
    Warn,
    Bad,
}

pub(crate) struct ToastState {
    id: u64,
    text: String,
    icon: Icon,
    tone: Tone,
    action: Option<String>,
    until: f64,
    leaving: bool,
    drag: f32,
}

impl Ui {
    /// Says something briefly at the bottom of the window.
    pub fn toast(&mut self, tone: Tone, text: impl Into<String>) {
        self.toast_with(tone, text, None);
    }
    /// With a button; [`Ui::toast_action`] tells when it was pressed.
    pub fn toast_with(&mut self, tone: Tone, text: impl Into<String>, action: Option<&str>) {
        let text = text.into();
        let icon = match tone {
            Tone::Plain => icon::INFO,
            Tone::Good => icon::CHECK,
            Tone::Warn | Tone::Bad => icon::WARNING,
        };
        // Saying the same thing twice just keeps it up.
        let until = self.time + if action.is_some() { 8.0 } else { 3.6 };
        if let Some(t) = self.toasts.iter_mut().find(|t| t.text == text && !t.leaving) {
            t.until = until;
            return;
        }
        let id = self.toasts.last().map_or(1, |t| t.id + 1);
        let action = action.map(String::from);
        self.toasts.push(ToastState { id, text, icon, tone, action, until, leaving: false, drag: 0.0 });
        if self.toasts.len() > 4 {
            self.toasts[0].leaving = true
        }
        self.animate();
    }
    /// True once when the button of a toast with this action was pressed.
    pub fn toast_action(&mut self, action: &str) -> bool {
        let id = Id::new("toast-action").with(action);
        self.state(id, || false, |_, s: &mut bool| std::mem::take(s))
    }
}

pub(crate) fn toasts(ui: &mut Ui) {
    if ui.toasts.is_empty() {
        return;
    }
    let mut list = std::mem::take(&mut ui.toasts);
    let now = ui.time;
    let area = ui.toast_area.unwrap_or(rect(0.0, 0.0, ui.size.x, ui.size.y));
    let t = ui.theme;
    let glass = t.glass(0.3);
    let n = list.len();
    let base = Id::new("toasts");
    let any_hover = ui.rect(base).contains(ui.pointer.unwrap_or(vec2(-1.0, -1.0)));
    ui.overlay("toasts", false, |ui| {
        let mut gone = Vec::new();
        let mut depth = 0.0;
        for i in (0..n).rev() {
            let toast = &mut list[i];
            let id = base.with(toast.id as usize);
            if toast.leaving || now >= toast.until {
                toast.leaving = true;
            } else if any_hover {
                toast.until = toast.until.max(now + 1.2)
            } else {
                ui.wake_in(toast.until - now)
            }
            let Some(k) = ui.presence(id, !toast.leaving, Motion::new(0.42, 0.74)) else {
                gone.push(i);
                continue;
            };
            let up = ui.spring(id.with("up"), depth, FLUID.px());
            if !toast.leaving {
                depth += 54.0
            }
            let lead = ui.measure(&toast.text, &type_::LABEL).x;
            let extra = toast.action.as_ref().map_or(0.0, |a| ui.measure(a, &type_::BUTTON).x + 40.0);
            let w = (lead + 62.0 + extra).ceil();
            let r = ui.response(id);
            // Flick it away downwards.
            if r.pressed {
                toast.drag = (toast.drag + r.drag.y).max(-14.0)
            }
            if r.up {
                toast.leaving |= toast.drag > 16.0;
                toast.drag = 0.0;
            }
            let drag =
                ui.spring(id.with("drag"), toast.drag, if r.pressed { Motion::new(0.04, 1.0) } else { SNAPPY }.px());
            let y = area.bottom() - 66.0 - up + (1.0 - k) * 70.0 + drag;
            let color = match toast.tone {
                Tone::Plain => t.accent,
                Tone::Good => t.good,
                Tone::Warn => t.warn,
                Tone::Bad => t.bad,
            };
            let el = El::row().at(area.center().x - w * 0.5, y).size(w, 44.0).radius(22.0).glass(glass).gap(10.0);
            let el = el.pads([0.0, if extra > 0.0 { 6.0 } else { 18.0 }, 0.0, 15.0]).opacity(k.clamp(0.0, 1.0));
            let el = el.scale(0.9 + 0.1 * k).shadow(Shadow::new(BLACK.alpha(0.4), 16.0, 8.0)).cursor(Cursor::Grab);
            let el = el.sense(Sense::DRAG).access(Role::Status, toast.text.as_str());
            ui.with_as(id, el, |ui| {
                ui.add(El::icon(toast.icon, 17.0, color));
                ui.add(El::text(toast.text.clone(), type_::LABEL));
                if let Some(a) = &toast.action {
                    ui.add(El::spacer());
                    if Button::new(a.clone()).height(32.0).show(ui).clicked() {
                        toast.leaving = true;
                        let id = Id::new("toast-action").with(&**a);
                        ui.state(id, || false, |_, s: &mut bool| *s = true);
                    }
                }
            });
        }
        for i in gone {
            list.remove(i);
        }
    });
    list.append(&mut ui.toasts);
    ui.toasts = list;
}

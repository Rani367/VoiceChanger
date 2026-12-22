//! News that floats in at the bottom: what was saved, what did not work, and the one thing to do
//! about it. The list is the core's; this only lets each entry arrive, wait and leave.

use crate::{screens::Cx, widgets::light_color, words};
use vc_core::{Command, Notice, Problem, state::Light};
use vc_ui::{input::Cursor, prelude::*};

struct Entry {
    notice: Notice,
    leaving: bool,
    /// How far it has been pulled down.
    drag: f32,
}

#[derive(Default)]
pub struct News {
    entries: Vec<Entry>,
}

const W: f32 = 430.0;

impl News {
    /// Stacks upwards from the bottom of `area`. Returns the height it needs.
    pub fn ui(&mut self, ui: &mut Ui, cx: &mut Cx, area: Rect) -> f32 {
        let now: Vec<&Notice> = words::news(cx.state).take(3).collect();
        for e in &mut self.entries {
            e.leaving = !now.iter().any(|n| n.id == e.notice.id);
        }
        for n in now {
            if !self.entries.iter().any(|e| e.notice.id == n.id) {
                self.entries.push(Entry { notice: n.clone(), leaving: false, drag: 0.0 });
            }
        }
        if self.entries.is_empty() {
            return 0.0;
        }
        let t = ui.theme;
        let w = W.min(area.w - 24.0);
        let base = Id::new("news");
        let mut up = 14.0;
        let mut gone = Vec::new();
        ui.overlay("news", false, |ui| {
            for i in (0..self.entries.len()).rev() {
                let e = &mut self.entries[i];
                let id = base.with(e.notice.id as usize);
                let Some(k) = ui.presence(id, !e.leaving, Motion::new(0.42, 0.78)) else {
                    gone.push(i);
                    continue;
                };
                let r = ui.response(id);
                if r.pressed {
                    e.drag = (e.drag + r.drag.y).max(-10.0)
                }
                if r.up {
                    if e.drag > 18.0 {
                        cx.send(Command::Dismiss(e.notice.id))
                    }
                    e.drag = 0.0
                }
                let follow = if r.pressed { Motion::new(0.04, 1.0) } else { SNAPPY };
                let drag = ui.spring(id.with("drag"), e.drag, follow.px());
                let h = if r.rect.h > 0.0 { r.rect.h } else { 62.0 };
                let lift = ui.spring(id.with("up"), up, FLUID.px());
                if !e.leaving {
                    up += h + 9.0
                }
                let n = &e.notice;
                let color = light_color(&t, n.problem.light());
                let sign = if n.problem.light() == Light::Green { icon::CHECK } else { icon::WARNING };
                let y = area.bottom() - lift - h + (1.0 - k) * 60.0 + drag;
                let el = El::row().at(area.center().x - w * 0.5, y).w(w).radius(22.0).glass(t.glass(0.40)).gap(12.0).pads([11.0, 10.0, 12.0, 16.0]);
                let el = el.opacity(k.clamp(0.0, 1.0)).scale(0.94 + 0.06 * k).shadow(Shadow::new(BLACK.alpha(0.42), 18.0, 9.0));
                let el = el.sense(Sense::DRAG).cursor(Cursor::Grab).access(Role::Alert, n.problem.title());
                let n = n.clone();
                ui.with_as(id, el, |ui| {
                    ui.add(El::icon(sign, 18.0, color));
                    ui.with(El::col().grow(1.0).gap(1.0), |ui| {
                        ui.add(El::text(n.problem.title(), type_::LABEL.weight(620.0).wrap()));
                        let detail = n.problem.detail();
                        if !detail.is_empty() {
                            ui.add(El::text(detail, type_::SMALL.wrap()).color(t.soft));
                        }
                    });
                    if words::acts(&n.problem) && Button::new(n.problem.fix().0).key("fix").height(32.0).show(ui).clicked() {
                        cx.fix(&n)
                    }
                    // After a crash there is nobody who could put it away.
                    if n.problem != Problem::Crashed && IconButton::new(icon::CLOSE, "Dismiss").size(28.0).plain().show(ui).clicked() {
                        cx.send(Command::Dismiss(n.id))
                    }
                });
            }
        });
        for i in gone {
            self.entries.remove(i);
        }
        if self.entries.is_empty() { 0.0 } else { up }
    }
}

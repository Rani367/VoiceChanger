//! The sound panel: how the chosen voice is adjusted, and what is done for every voice.

use super::Cx;
use crate::{
    widgets::{Echo, chip},
    words,
};
use vc_core::{
    Command,
    chain::{Character, Cleanup},
    state::{Preset, Tuning},
};
use vc_ui::prelude::*;
use vc_voice::{Quality, VoiceId};

pub const WIDTH: f32 = 322.0;
pub const GAP: f32 = 14.0;

const QUALITIES: [Quality; 3] = [Quality::Fastest, Quality::Balanced, Quality::Best];
const CLEANUPS: [Cleanup; 4] = [Cleanup::Off, Cleanup::Pauses, Cleanup::Normal, Cleanup::Strong];

const UNDO_RESET: &str = "Undo reset";
const UNDO_DELETE: &str = "Undo delete";

#[derive(Default)]
pub struct Sound {
    pub open: bool,
    tuning: Echo<Tuning>,
    /// The voice `tuning` is about: another one brings its own.
    voice: Option<VoiceId>,
    /// Adjustments as they were before the last reset.
    before: Option<(VoiceId, Tuning)>,
    deleted: Option<Preset>,
    /// Name being typed for a preset, and which one gets it. `None`: a new one.
    naming: Option<(Option<u32>, String)>,
    /// Put the cursor into the name.
    focus: bool,
}

/// Sends what differs between two tunings.
fn send(cx: &Cx, old: &Tuning, new: &Tuning) {
    if old.offset != new.offset {
        cx.send(Command::Offset(new.offset))
    }
    if old.expression != new.expression {
        cx.send(Command::Expression(new.expression))
    }
    if old.shape != new.shape {
        cx.send(Command::SetShape(new.shape))
    }
    if old.character != new.character {
        cx.send(Command::SetCharacter(new.character.clone()))
    }
}

/// Nothing while the slider is at home: six times "as it is" would only be noise.
fn percent(v: f32) -> String {
    if v.abs() < 0.005 { String::new() } else { format!("{:+.0}", v * 100.0) }
}

impl Sound {
    /// `k` is 0 when closed and 1 when open; `at` is where the panel rests when open.
    /// `over` says that it lies on the cards instead of beside them.
    pub fn ui(&mut self, ui: &mut Ui, cx: &mut Cx, at: Rect, k: f32, over: bool) {
        let t = ui.theme;
        let x = at.x + (at.w + GAP) * (1.0 - k);
        let el = El::col().key("sound").at(x, at.y).size(at.w, at.h).radius(26.0).glass(t.glass(if over { 0.72 } else { 0.12 }));
        let el = el.shadow(Shadow::new(BLACK.alpha(0.42 * k.clamp(0.0, 1.0)), 26.0, 12.0)).sense(Sense::CLICK);
        ui.with(el.access(Role::Group, "Sound").pads([14.0, 0.0, 0.0, 0.0]), |ui| {
            let sound = cx.state.sound.clone();
            let mut old = Tuning::default();
            if let Some(s) = &sound {
                if self.voice.as_ref() != Some(&s.voice) {
                    (self.voice, self.tuning) = (Some(s.voice.clone()), Echo::default());
                }
                old = self.tuning.get(&s.tuning, ui.time);
            }
            self.head(ui, cx, &old, sound.is_none());
            let el = El::col().key("all").w_full().grow(1.0).pads([16.0, 20.0, 26.0, 20.0]).gap(15.0).fade_edges([16.0, 0.0, 26.0, 0.0]);
            ui.scroll_y(el, |ui| {
                self.presets(ui, cx, sound.is_none());
                let mut new = old.clone();
                ui.with(El::col().key("voice").w_full().gap(13.0).opacity(if sound.is_some() { 1.0 } else { 0.45 }), |ui| {
                    sliders(ui, cx, &mut new);
                    characters(ui, cx, &mut new);
                });
                if new != old && sound.is_some() {
                    send(cx, &old, &new);
                    self.tuning.set(new, ui.time);
                }
                ui.add(El::row().key("line").w_full().h(1.0).bg(WHITE.alpha(0.10)).margins([3.0, 0.0, 1.0, 0.0]));
                everywhere(ui, cx);
            });
        });
    }

    fn head(&mut self, ui: &mut Ui, cx: &mut Cx, now: &Tuning, none: bool) {
        ui.with(El::row().key("head").w_full().h(34.0).gap(4.0).pads([0.0, 14.0, 0.0, 20.0]), |ui| {
            ui.add(El::text("Sound", type_::TITLE).grow(1.0).access(Role::Heading, "Sound"));
            let same = *now == Tuning::default() || none;
            if Button::new("Reset").kind(Kind::Plain).icon(icon::RESET).height(32.0).disabled(same).show(ui).clicked() {
                self.reset(ui, cx)
            }
            if IconButton::new(icon::CLOSE, "Close").size(32.0).plain().show(ui).clicked() {
                self.open = false
            }
        });
    }

    /// The chosen voice as it was made. The panel need not be open.
    pub fn reset(&mut self, ui: &mut Ui, cx: &Cx) {
        let Some(s) = cx.state.sound.as_ref().filter(|s| s.tuning != Tuning::default()) else { return };
        self.before = Some((s.voice.clone(), s.tuning.clone()));
        self.tuning = Echo::default();
        cx.send(Command::ResetTuning);
        ui.toast_with(Tone::Plain, "The voice is as it was made", Some(UNDO_RESET));
    }

    pub fn undo(&mut self, ui: &mut Ui, cx: &Cx) {
        if ui.toast_action(UNDO_RESET)
            && let Some((v, t)) = self.before.take()
            && cx.state.sound.as_ref().is_some_and(|s| s.voice == v)
        {
            send(cx, &Tuning::default(), &t)
        }
        if ui.toast_action(UNDO_DELETE)
            && let Some(p) = self.deleted.take()
        {
            // A preset keeps the sound of the moment it is saved, so bring that sound back first.
            cx.send(Command::Choose(p.sound.voice.clone()));
            cx.send(Command::ResetTuning);
            send(cx, &Tuning::default(), &p.sound.tuning);
            cx.send(Command::SavePreset(p.name));
        }
    }

    fn presets(&mut self, ui: &mut Ui, cx: &mut Cx, none: bool) {
        let s = cx.state;
        ui.with(El::col().key("presets").w_full().gap(9.0), |ui| {
            ui.with(El::row().w_full().wrap().gap(7.0), |ui| {
                for p in s.presets.iter() {
                    let on = s.sound.as_ref() == Some(&p.sound);
                    ui.with(El::row().key(("preset", p.id as usize)), |ui| {
                        let r = chip(ui, "use", &p.name, None, on);
                        if r.double_clicked() || r.right_clicked() {
                            (self.naming, self.focus) = (Some((Some(p.id), p.name.clone())), true);
                        } else if r.clicked() {
                            cx.send(Command::UsePreset(p.id))
                        }
                    });
                }
                let add = chip(ui, "save", if s.presets.is_empty() { "Save as a preset" } else { "Save" }, Some(icon::PLUS), false);
                if add.clicked() && !none {
                    (self.naming, self.focus) = (Some((None, String::new())), true);
                }
            });
            self.naming(ui, cx);
        });
    }

    fn naming(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let Some(k) = ui.presence(Id::new("naming"), self.naming.is_some(), SNAPPY) else { return };
        let el = El::row().key("naming").w_full().h(38.0 * k.clamp(0.0, 1.0)).opacity(k).gap(8.0);
        ui.with(el, |ui| {
            // Still leaving: nothing to type into any more.
            let Some((id, mut name)) = self.naming.clone() else { return };
            let field = ui.id("name");
            let mut done = false;
            ui.with(El::row().key("name").grow(1.0), |ui| {
                let f = TextField::id(ui, "Name of the preset");
                if std::mem::take(&mut self.focus) {
                    ui.set_focus(Some(f))
                }
                let had = ui.focused() == Some(f);
                TextField::new("Name of the preset").placeholder("Name it").show(ui, &mut name);
                // Enter leaves the field: that means yes.
                done = had && ui.focused().is_none() && !name.trim().is_empty();
            });
            let _ = field;
            done |= Button::new("Save").key("keep").primary().height(36.0).disabled(name.trim().is_empty()).show(ui).clicked();
            let delete = id.is_some() && IconButton::new(icon::CLOSE, "Delete this preset").size(34.0).show(ui).clicked();
            self.naming = Some((id, name.clone()));
            if done {
                let name = name.trim().to_string();
                cx.send(match id {
                    Some(i) => Command::RenamePreset(i, name),
                    None => Command::SavePreset(name),
                });
            }
            if delete && let Some(i) = id {
                self.deleted = cx.state.presets.iter().find(|p| p.id == i).cloned();
                cx.send(Command::DeletePreset(i));
                ui.toast_with(Tone::Plain, "Preset deleted", Some(UNDO_DELETE));
            }
            if done || delete {
                self.naming = None
            }
        });
    }

    /// Escape: gives up naming first, then closes the panel.
    pub fn back(&mut self) -> bool {
        if self.naming.take().is_some() {
            return true;
        }
        std::mem::take(&mut self.open)
    }
}

fn sliders(ui: &mut Ui, cx: &Cx, t: &mut Tuning) {
    let known = cx.state.own_pitch.is_some();
    let matched = move |v: f32| match v {
        v if v.abs() < 0.05 && known => "Matched to you".into(),
        v if v.abs() < 0.05 => String::new(),
        v => format!("{v:+.1}").trim_end_matches(".0").to_string(),
    };
    Slider::new("Pitch", -12.0..=12.0).home(0.0).step(0.5).ends("Lower", "Higher").format(matched).in_page().show(ui, &mut t.offset);
    Slider::new("Expression", -1.0..=1.0).home(0.0).ends("Calm", "Lively").format(percent).in_page().show(ui, &mut t.expression);
    Slider::new("Breath", 0.0..=1.0).format(percent).in_page().show(ui, &mut t.shape.breath);
    Slider::new("Grit", 0.0..=1.0).format(percent).in_page().show(ui, &mut t.shape.grit);
    Slider::new("Brightness", -1.0..=1.0).home(0.0).ends("Darker", "Brighter").format(percent).in_page().show(ui, &mut t.shape.brightness);
    Slider::new("Size", -1.0..=1.0).home(0.0).ends("Smaller", "Larger").format(percent).in_page().show(ui, &mut t.shape.size);
}

fn characters(ui: &mut Ui, cx: &mut Cx, t: &mut Tuning) {
    let s = cx.state;
    ui.with(El::col().key("character").w_full().gap(9.0).margins([4.0, 0.0, 0.0, 0.0]), |ui| {
        ui.add(El::text("Character", type_::LABEL));
        ui.with(El::row().w_full().wrap().gap(6.0), |ui| {
            if chip(ui, "no character", "None", None, t.character.is_none()).clicked() {
                t.character = None
            }
            for c in s.characters.iter() {
                let on = t.character.as_ref().is_some_and(|x| x.id == c.id);
                let r = chip(ui, &c.id, &c.name, None, on);
                ui.tooltip(&r, c.tagline.clone());
                if r.clicked() {
                    t.character = (!on).then(|| Character { id: c.id.clone(), amount: c.amount })
                }
            }
        });
        let now = t.character.as_ref().and_then(|c| s.characters.iter().find(|x| x.id == c.id));
        let (Some(info), Some(c)) = (now, &mut t.character) else { return };
        ui.add(El::text(info.about.clone(), type_::SMALL.wrap()).color(ui.theme.soft));
        Slider::new("Amount", 0.0..=1.0).format(|v| format!("{:.0}", v * 100.0)).in_page().show(ui, &mut c.amount);
        let better = info.voice.as_ref().filter(|v| s.sound.as_ref().is_some_and(|x| x.voice != **v));
        if let Some(v) = better {
            let name = words::name_of(s, v);
            ui.with(El::row().key("suits"), |ui| {
                if Button::new(format!("Try it on {name}")).icon(icon::WAVES).height(32.0).show(ui).clicked() {
                    cx.send(Command::UseCharacter(info.id.clone()))
                }
            });
        }
    });
}

/// What does not belong to a voice.
fn everywhere(ui: &mut Ui, cx: &mut Cx) {
    let (s, t) = (cx.state, ui.theme);
    ui.with(El::col().key("everywhere").w_full().gap(16.0), |ui| {
        ui.with(El::col().key("quality").w_full().gap(8.0), |ui| {
            let q = s.quality;
            let mut i = QUALITIES.iter().position(|x| *x == q.now).unwrap_or(1);
            ui.with(El::row().w_full().h(20.0).between(), |ui| {
                ui.add(El::text("Quality", type_::LABEL));
                if q.automatic && (q.measuring || q.loads.is_some()) {
                    ui.add(El::text("Picked for this computer", type_::SMALL).color(t.soft));
                } else if Button::new("Pick for me").kind(Kind::Plain).flush_end().height(24.0).show(ui).clicked() {
                    cx.send(Command::SetQuality(None))
                }
            });
            if Segmented::new("Quality", &["Fastest", "Balanced", "Best"]).show(ui, &mut i) {
                cx.send(Command::SetQuality(Some(QUALITIES[i])))
            }
            let heavy = q.loads.is_some_and(|l| l[i] > 85);
            let line = if heavy { "This may be too much for this computer." } else { words::quality(QUALITIES[i]).1 };
            ui.add(El::text(line, type_::SMALL.wrap()).color(if heavy { t.warn } else { t.soft }));
        });
        ui.with(El::col().key("cleanup").w_full().gap(8.0), |ui| {
            let mut i = CLEANUPS.iter().position(|x| *x == s.cleanup).unwrap_or(2);
            ui.add(El::text("Remove noise", type_::LABEL));
            if Segmented::new("Remove noise", &["Off", "Pauses", "Normal", "Strong"]).show(ui, &mut i) {
                cx.send(Command::SetCleanup(CLEANUPS[i]))
            }
            ui.add(El::text(words::cleanup(CLEANUPS[i]).1, type_::SMALL.wrap()).color(t.soft));
        });
    });
}

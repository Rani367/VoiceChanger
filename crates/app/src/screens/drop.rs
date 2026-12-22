//! Files dropped where nothing else wants them are converted straight away: in the voice whose card they
//! land on, otherwise in the voice in use.

use super::{Cx, Place};
use crate::words;
use std::collections::HashMap;
use vc_core::{Command, state::Sound};
use vc_ui::prelude::*;
use vc_voice::VoiceId;

#[derive(Default)]
pub struct Drop {
    /// The card below the files in the air.
    over: Option<VoiceId>,
    /// What the sign said last, so that it can be seen leaving.
    said: (Option<VoiceId>, String),
}

impl Drop {
    /// The voice whose card would take the files.
    pub fn over(&self) -> Option<&VoiceId> {
        self.over.as_ref()
    }

    /// `cards` are where voices can be hit, inside `view`. The sign rests on `floor`.
    pub fn ui(&mut self, ui: &mut Ui, cx: &mut Cx, cards: &HashMap<VoiceId, Rect>, view: Rect, floor: Vec2) {
        let s = cx.state;
        let id = Id::new("drop-anywhere");
        let (air, landed) = (ui.files_over.len(), ui.files(id));
        let p = ui.pointer.filter(|p| view.contains(*p) && (air > 0 || !landed.is_empty()));
        self.over = p.and_then(|p| cards.iter().find(|c| c.1.contains(p))).map(|c| c.0.clone());
        let sound = match &self.over {
            Some(v) => s.sound.clone().filter(|x| x.voice == *v).or_else(|| Some(Sound { voice: v.clone(), tuning: Default::default() })),
            None => s.sound.clone(),
        };
        if !landed.is_empty() {
            match sound.clone() {
                Some(x) => {
                    cx.send(Command::ConvertFiles(landed, x, s.export.format));
                    cx.go(Place::Studio)
                }
                None => ui.toast(Tone::Warn, "Drop the file on a voice"),
            }
        }
        if air > 0 {
            let what = if air == 1 { "it".into() } else { words::count(air, "file", "files") };
            self.said = match sound {
                Some(x) => (Some(x.voice.clone()), format!("Drop to convert {what} in {}", words::name_of(s, &x.voice))),
                None => (None, format!("Drop {what} on a voice")),
            };
        }
        let Some(k) = ui.presence(id.with("in"), air > 0, FLUID) else { return };
        let (t, (voice, line)) = (ui.theme, self.said.clone());
        let chip = voice.map(|v| cx.art.chip(ui, cx.gfx, &v, 38.0));
        let to = ui.measure(&line, &type_::NAME).x.ceil() + 26.0 + if chip.is_some() { 50.0 } else { 26.0 };
        let w = ui.spring(id.with("wide"), to, SNAPPY.px());
        ui.overlay("drop-anywhere", false, |ui| {
            ui.add_as(id, El::row().cover().sense(Sense::FILES));
            let el = El::row().key("sign").at(floor.x - w * 0.5, floor.y - 56.0).size(w, 56.0).radius(28.0).glass(t.glass(0.45)).clip().gap(12.0);
            let el = el.pads([0.0, 0.0, 0.0, if chip.is_some() { 9.0 } else { 26.0 }]).border(1.5, t.accent);
            let el = el.opacity(k.clamp(0.0, 1.0)).scale(0.92 + 0.08 * k).shift(0.0, 40.0 * (1.0 - k));
            ui.with(el.access(Role::Status, line.as_str()), |ui| {
                if let Some(c) = chip {
                    ui.add(c);
                }
                ui.add(El::text(line.clone(), type_::NAME));
            });
        });
    }
}

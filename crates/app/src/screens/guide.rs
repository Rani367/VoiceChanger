//! How to pick our microphone in other apps, and whether one listens. The first start shows it beside the
//! stage, later it is a dialog.

use super::{Cx, shortcut::caps};
use crate::{platform::Page, words};
use vc_core::{AppAction, Command, keys::HotAction, state::MicSetup};
use vc_ui::prelude::*;

/// An app, the steps to our microphone in it, and what to do if it is not there. `{}` is its name.
const APPS: [(&str, &[&str], &str); 4] = [
    ("Discord", &["Open its settings, then Voice & Video.", "Under Input Device, choose {}."], "Not in the list? Quit Discord completely and open it again."),
    ("Zoom", &["Click the small arrow beside the microphone button.", "Under Select a Microphone, choose {}."], ""),
    ("OBS", &["Under Sources, click the plus and add Audio Input Capture.", "As its device, choose {}.", "Mute your real microphone in the mixer, so that nobody hears both."], ""),
    ("Games", &["Look for Voice Chat or Audio in the settings of the game.", "As microphone or input device, choose {}."], "No such choice? Make {} the microphone of your computer, then start the game."),
];

#[derive(Default)]
pub struct Guide {
    app: usize,
}

impl Guide {
    /// The apps, their steps, and a line that turns green as soon as somebody listens. Returns whether
    /// somebody does.
    pub fn ui(&mut self, ui: &mut Ui, cx: &mut Cx) -> bool {
        let (s, t) = (cx.state, ui.theme);
        let (name, heard) = match &s.setup {
            MicSetup::Ready { name, heard } => (name.clone(), *heard),
            MicSetup::Outdated { name } => (name.clone(), None),
            _ => ("the new microphone".into(), None),
        };
        ui.with(El::col().key("apps").w_full().max_w(448.0).pads([4.0, 0.0, 4.0, 0.0]), |ui| Segmented::new("Your app", &APPS.map(|a| a.0)).show(ui, &mut self.app));
        let (_, steps, otherwise) = APPS[self.app];
        for (i, step) in steps.iter().enumerate() {
            point(ui, i, step.replace("{}", &name))
        }
        if !otherwise.is_empty() {
            ui.with(El::row().key("otherwise").w_full().gap(12.0).pads([0.0, 0.0, 0.0, 35.0]), |ui| {
                ui.add(El::text(otherwise.replace("{}", &name), type_::BODY.wrap()).color(t.soft).shrink());
                if self.app == 3 && Button::new("Sound settings").height(34.0).show(ui).clicked() {
                    cx.platform.open(Page::Sound)
                }
            });
        }
        let on = heard == Some(true);
        let line = match () {
            _ if on => words::listening(s, cx.seen),
            _ if heard.is_none() => "Say something and watch the level in the other app.".into(),
            _ => "No app is listening yet. This turns green as soon as one does.".into(),
        };
        // Green only when they hear something.
        let k = ui.spring(Id::new("guide-heard"), (on && words::reaches_others(s)) as u8 as f32, Motion::new(0.45, 0.55));
        let o = k.clamp(0.0, 1.0);
        let ink = Color::lch(0.20, 0.05, 150.0);
        let el = El::row().key("heard").w_full().gap(12.0).pad_xy(16.0, 13.0).radius(20.0).bg(BLACK.alpha(0.26).lerp(t.good, o)).scale(1.0 + 0.03 * (k - o).abs() + 0.02 * o * (1.0 - o));
        let el = el.margins([5.0, 0.0, 0.0, 0.0]).border(1.0, WHITE.alpha(0.09 * (1.0 - o)));
        ui.with(el.access(Role::Status, line.as_str()), |ui| {
            let ring = t.soft;
            ui.add(El::canvas(20.0, 20.0, move |p, r| {
                p.quad(Quad::new(r.inset(3.0 * (1.0 - o)), CLEAR.lerp(ink, o)).radius(10.0).border(1.6 * (1.0 - o), ring));
                if o > 0.02 {
                    p.icon(icon::CHECK, r.center(), 13.0 * k, 3.0, WHITE)
                }
            }));
            ui.add(El::text(line, type_::BODY.weight(560.0).wrap()).color(t.text.lerp(ink, o)).shrink());
        });
        // Muting must work while the call or the game is in front. This is the moment to say so.
        let keys = |a: HotAction| s.hotkeys.bindings.iter().find(|b| b.action == a).map(|b| caps(&b.chord).join(" "));
        if let Some(mute) = keys(HotAction::Mute) {
            let mut on = s.hotkeys.enabled;
            ui.with(El::col().key("mute").w_full().pads([3.0, 0.0, 3.0, 0.0]), |ui| {
                let taken = on && cx.seen.refused.iter().any(|b| b.action == HotAction::Mute);
                let help = if taken { format!("Another program has {mute}, so nothing happens here.") } else { format!("{mute} works while you play or talk. Other apps then do not get these keys.") };
                if Toggle::new("Mute from anywhere").help(help).show(ui, &mut on) {
                    cx.send(Command::EnableHotkeys(on))
                }
                // The settings are out of reach until the welcome is over.
                if taken && !s.first_run {
                    ui.with(El::row().key("other").pads([8.0, 0.0, 0.0, 0.0]), |ui| {
                        if Button::new("Choose other keys").height(34.0).show(ui).clicked() {
                            cx.act(&AppAction::ShowHotkeys)
                        }
                    });
                }
            });
        }
        ui.add(El::text("Switch off noise removal in the other app. It can damage the voice.", type_::SMALL.wrap()).color(t.soft));
        on
    }
}

/// One step in a list of steps.
pub fn point(ui: &mut Ui, i: usize, text: String) {
    ui.with(El::row().key(("point", i)).w_full().gap(12.0).items(AlignItems::START), |ui| {
        let n = El::row().size(23.0, 23.0).centered().radius(11.5).bg(WHITE.alpha(0.12));
        ui.with(n, |ui| ui.add(El::text((i + 1).to_string(), type_::SMALL.weight(650.0))));
        ui.add(El::text(text, type_::BODY.wrap()).shrink().margins([1.0, 0.0, 0.0, 0.0]));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::words::tests::plain;

    #[test]
    fn the_steps_in_other_apps_read_well() {
        for (app, steps, otherwise) in APPS {
            assert!(steps.iter().any(|s| s.contains("{}")), "{app}: the name of the microphone is missing");
            steps.iter().chain([&otherwise]).filter(|s| !s.is_empty()).for_each(|s| plain(&s.replace("{}", "Voice Changer Mic")));
        }
    }
}

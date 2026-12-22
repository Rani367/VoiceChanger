//! Questions and explanations that can come up in any place.

use super::{
    Cx, Dialog,
    guide::{Guide, point},
};
use crate::widgets;
use vc_core::{Command, state::MicSetup};
use vc_ui::prelude::*;

/// Remembers the last dialog, so that it can be seen leaving.
#[derive(Default)]
pub struct Dialogs {
    now: Option<Dialog>,
    last: Option<Dialog>,
    guide: Guide,
}

impl Dialogs {
    pub fn open(&mut self, d: Dialog) {
        (self.now, self.last) = (Some(d), Some(d));
    }
    pub fn close(&mut self) {
        self.now = None
    }
    pub fn is_open(&self) -> bool {
        self.now.is_some()
    }

    pub fn ui(&mut self, ui: &mut Ui, cx: &mut Cx) {
        for d in [Dialog::Install, Dialog::Guide, Dialog::Restart, Dialog::Keys, Dialog::Read] {
            if self.last != Some(d) {
                continue;
            }
            let mut open = self.now == Some(d);
            match d {
                Dialog::Install => install(ui, cx, &mut open),
                Dialog::Guide => guide(ui, cx, &mut self.guide, &mut open),
                Dialog::Restart => restart(ui, cx, &mut open),
                Dialog::Keys => keys(ui, &mut open),
                Dialog::Read => read(ui, cx, &mut open),
            }
            if !open {
                self.now = None
            }
        }
    }
}

fn buttons(ui: &mut Ui, no: &'static str, yes: &'static str) -> (bool, bool) {
    ui.with(El::row().w_full().gap(9.0).pads([8.0, 0.0, 0.0, 0.0]), |ui| {
        ui.add(El::spacer());
        let no = !no.is_empty() && Button::new(no).show(ui).clicked();
        (no, Button::new(yes).primary().show(ui).clicked())
    })
    .1
}

/// What adding the virtual microphone means here, then how far it is, then how it ended.
fn install(ui: &mut Ui, cx: &mut Cx, open: &mut bool) {
    let offer = cx.platform.offer();
    Sheet::new(offer.title).width(470.0).show(ui, open, |ui, close| {
        let t = ui.theme;
        match &cx.state.setup {
            MicSetup::Installing => {
                let line = cx.seen.step.map_or("Getting ready", |s| s.line());
                ui.add(El::text(line, type_::BODY.wrap()).color(t.text).access(Role::Status, line));
                Progress::new("Installing", None).show(ui);
                *close |= buttons(ui, "", "Close").1
            }
            MicSetup::Ready { name, .. } | MicSetup::Outdated { name } => {
                ui.paragraph(format!("{name} is there. Pick it as the microphone in your call or game."));
                let (no, yes) = buttons(ui, "Done", "Show me how");
                if yes {
                    cx.open(Dialog::Guide)
                }
                *close |= no || yes
            }
            now => {
                if let MicSetup::Failed(why) = now {
                    ui.with(El::row().w_full().gap(10.0), |ui| {
                        ui.add(El::icon(icon::WARNING, 17.0, t.bad));
                        ui.add(El::text(why.clone(), type_::BODY.wrap()).color(t.text).shrink());
                    });
                }
                for (i, p) in offer.points.iter().enumerate() {
                    point(ui, i, p.clone())
                }
                let (no, yes) = buttons(ui, "Not now", offer.button);
                if yes {
                    cx.platform.install_mic()
                }
                *close |= no
            }
        }
    });
}

fn guide(ui: &mut Ui, cx: &mut Cx, guide: &mut Guide, open: &mut bool) {
    Sheet::new("Pick it in your app").width(520.0).show(ui, open, |ui, close| {
        guide.ui(ui, cx);
        // One of its buttons leads to the settings.
        *close |= buttons(ui, "", "Done").1 || cx.go.is_some()
    });
}

fn restart(ui: &mut Ui, cx: &mut Cx, open: &mut bool) {
    Sheet::new("Restart the computer now?").show(ui, open, |ui, close| {
        ui.paragraph("Save your work in other apps first. The new microphone is there after the restart.");
        let (no, yes) = buttons(ui, "Later", "Restart");
        if yes {
            cx.platform.restart_computer()
        }
        *close |= no || yes
    });
}

/// One sentence from the user, which previews then play in any voice.
fn read(ui: &mut Ui, cx: &mut Cx, open: &mut bool) {
    let (s, was) = (cx.state, *open);
    Sheet::new("Hear yourself in every voice").width(480.0).show(ui, open, |ui, close| {
        if let Some(r) = &s.reading {
            widgets::reading(ui, r);
            if buttons(ui, "", "Done reading").1 {
                cx.send(Command::StopReading)
            }
        } else if s.library.sample.is_some() {
            ui.paragraph("Rest on a card to hear your sentence in that voice.");
            *close |= buttons(ui, "", "Try it").1
        } else {
            ui.paragraph("Read one line aloud. Then every card can play it in its voice. The recording stays on this computer.");
            let (no, yes) = buttons(ui, "Not now", "Read a line");
            if yes {
                cx.send(Command::ReadLine)
            }
            *close |= no
        }
    });
    // Closed in the middle of the sentence: the microphone must not stay open.
    if was && !*open && s.reading.is_some() {
        cx.send(Command::StopReading)
    }
}

/// What the keys do while this window is in front: about the voice, and about everything else.
pub const KEYS: [[(&str, &str); 7]; 2] = [
    [
        ("Space", "Start or stop"),
        ("M", "Mute"),
        ("H", "Hear myself"),
        ("C", "Hold to hear your own voice"),
        ("S", "Sound"),
        ("R", "Reset the voice"),
        ("P", "Listen to a voice"),
    ],
    [
        ("/", "Search"),
        ("F", "Favourite"),
        ("I", "About a voice"),
        ("# 1 to 5", "Go to a place"),
        ("# + or -", "Larger or smaller words"),
        ("[ or ]", "In the studio: cut a take where it plays"),
        ("?", "This list"),
    ],
];

fn keys(ui: &mut Ui, open: &mut bool) {
    let wide = (ui.size.x - 60.0).min(720.0);
    Sheet::new("Keys in this window").width(wide).show(ui, open, |ui, close| {
        let t = ui.theme;
        ui.with(El::row().w_full().gap(36.0).items(AlignItems::START), |ui| {
            for (n, column) in KEYS.iter().enumerate() {
                ui.with(El::col().key(n).grow(1.0).gap(5.0), |ui| {
                    for (i, (key, what)) in column.iter().enumerate() {
                        let key = key.replace('#', if cfg!(target_os = "macos") { "Command" } else { "Ctrl" });
                        ui.with(El::row().key(i).w_full().min_h(28.0).gap(12.0).between(), |ui| {
                            ui.add(El::text(*what, type_::LABEL.wrap()).shrink());
                            let cap = El::row().h(23.0).min_w(27.0).pad_xy(8.0, 0.0).centered().radius(7.0).bg(WHITE.alpha(0.12));
                            ui.with(cap, |ui| ui.add(El::text(key, type_::SMALL.weight(600.0)).color(t.text)));
                        });
                    }
                });
            }
        });
        ui.add(El::text("In the studio, Space plays the take and R records.", type_::SMALL.wrap()).color(t.soft));
        *close |= buttons(ui, "", "Done").1
    });
}

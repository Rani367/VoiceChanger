//! Picks one or more voices: for a take, or for files that are converted straight away.

use super::{
    Cx,
    desk::{folder_row, format, way_row},
};
use crate::{platform::Pick, widgets::Echo, words};
use std::path::PathBuf;
use vc_core::{
    Command, State,
    state::{Export, Sound, TakeId, Tuning, Way},
};
use vc_ui::{
    input::NamedKey,
    prelude::*,
};
use vc_voice::VoiceId;

#[derive(Clone, Debug, PartialEq)]
pub enum For {
    Take(TakeId),
    /// None yet: they are chosen at the end.
    Files(Vec<PathBuf>),
}

#[derive(Default)]
pub struct Picker {
    open: bool,
    what: Option<For>,
    picked: Vec<Sound>,
    text: String,
    cursor: usize,
    settings: Echo<Export>,
    way: Echo<Way>,
    /// What was picked for a take: read it once.
    pub result: Option<(TakeId, Vec<Sound>, Way)>,
}

/// A voice, or a preset with its own name.
struct Entry {
    sound: Sound,
    name: String,
    line: String,
}

/// The voice in use and the presets first, then favourites, then all in the order of the library.
fn entries(s: &State, text: &str) -> Vec<Entry> {
    let voices = &s.library.voices;
    let info = |id: &VoiceId| voices.iter().find(|v| v.info.id == *id).map(|v| &v.info);
    let mut out: Vec<Entry> = Vec::new();
    if let Some(x) = &s.sound
        && let Some(v) = info(&x.voice)
    {
        let line = if x.tuning == Tuning::default() { "In use now" } else { "In use now, with your changes" };
        out.push(Entry { sound: x.clone(), name: v.name.clone(), line: line.into() })
    }
    for p in s.presets.iter().filter(|p| Some(&p.sound) != s.sound.as_ref()) {
        if let Some(v) = info(&p.sound.voice) {
            out.push(Entry { sound: p.sound.clone(), name: p.name.clone(), line: format!("Your preset with {}", v.name) })
        }
    }
    let hearts = s.library.favourites.iter();
    let rest = voices.iter().map(|v| &v.info.id).filter(|v| !s.library.favourites.contains(v));
    for id in hearts.chain(rest) {
        let sound = Sound { voice: id.clone(), tuning: Tuning::default() };
        if let Some(v) = info(id).filter(|_| s.sound.as_ref() != Some(&sound)) {
            out.push(Entry { sound, name: v.name.clone(), line: v.tagline.clone() })
        }
    }
    let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
    out.retain(|e| words.iter().all(|w| format!("{} {}", e.name, e.line).to_lowercase().split_whitespace().any(|x| x.starts_with(w.as_str()))));
    out
}

impl Picker {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self, s: &State, what: For) {
        // Files need a voice, so the one in use is a good start. A take has buttons for it already.
        let first = if matches!(what, For::Files(_)) { s.sound.iter().cloned().collect() } else { Vec::new() };
        *self = Self { open: true, what: Some(what), picked: first, ..Default::default() }
    }

    pub fn ui(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let Some(what) = self.what.clone() else { return };
        let title = match &what {
            For::Take(_) => "Pick voices to compare",
            For::Files(_) => "Convert files",
        };
        let mut open = self.open;
        let w = 640.0f32.min(ui.size.x - 40.0);
        Sheet::new(title).width(w).show(ui, &mut open, |ui, close| self.sheet(ui, cx, &what, w - 52.0, close));
        self.open = open;
    }

    fn sheet(&mut self, ui: &mut Ui, cx: &mut Cx, what: &For, w: f32, close: &mut bool) {
        let s = cx.state;
        let files = matches!(what, For::Files(_));
        if TextField::search("Find a voice").show(ui, &mut self.text) {
            self.cursor = 0
        }
        let list = entries(s, &self.text);
        self.cursor = self.cursor.min(list.len().saturating_sub(1));
        let used = if files { 340.0 } else { 290.0 };
        let h = (ui.size.y - used - 40.0).clamp(132.0, 312.0);
        let index = |i: usize| list.get(i).map_or(0, |e| Id::new(e.sound.voice.0.as_ref()).with(e.name.as_str()).0 as usize);
        let grid = Grid::new("Voices to pick from", list.len()).columns(176.0, |_| 54.0).gap(7.0).width(w);
        let grid = grid.pads([3.0, 3.0, 14.0, 3.0]).fade_edges([3.0, 0.0, 14.0, 0.0]).current(Some(self.cursor));
        let grid = grid.keys(index).names(|i| list.get(i).map_or_else(String::new, |e| format!("{}, {}", e.name, e.line)));
        let mut toggled = None;
        let event = grid.show(ui, El::row().w_full().h(h), |ui, cell| {
            if let Some(e) = list.get(cell.index) {
                let on = self.picked.contains(&e.sound);
                entry(ui, cx, cell, e, on)
            }
        });
        if let Some(i) = event.moved {
            self.cursor = i
        }
        if let Some(i) = event.clicked {
            (self.cursor, toggled) = (i, list.get(i).map(|e| e.sound.clone()))
        }
        if list.is_empty() {
            ui.with(El::row().key("none").w_full().h(0.0), |ui| {
                ui.add(El::text("No voice like that.", type_::BODY).color(ui.theme.soft).at(4.0, -h));
            });
        }
        if let Some(x) = toggled {
            match self.picked.iter().position(|p| *p == x) {
                Some(i) => _ = self.picked.remove(i),
                None => self.picked.push(x),
            }
        }
        let way = way_row(ui, cx, &mut self.way, self.picked.iter().any(|x| x.tuning.offset >= words::FAR_UP));
        if files {
            ui.with(El::row().key("settings").w_full().gap(18.0), |ui| {
                ui.with(El::row().key("format").w(172.0), |ui| format(ui, cx, &mut self.settings));
                ui.with(El::row().key("folder").grow(1.0), |ui| folder_row(ui, cx));
            });
        }
        ui.with(El::row().key("buttons").w_full().gap(9.0), |ui| {
            let n = self.picked.len();
            let line = match n {
                0 => "Pick at least one voice.".into(),
                n => words::count(n, "voice", "voices"),
            };
            ui.add(El::text(line, type_::SMALL).color(ui.theme.soft).grow(1.0));
            if Button::new("Cancel").show(ui).clicked() {
                *close = true
            }
            let label = match what {
                For::Files(f) if f.is_empty() => "Choose files".into(),
                For::Files(f) => format!("Make {}", words::count(f.len() * n.max(1), "file", "files")),
                For::Take(_) if n > 1 => format!("Try {n} voices"),
                For::Take(_) => "Try it".into(),
            };
            let enter = ui.shortcut(|k| k.is(NamedKey::Enter));
            if (Button::new(label).key("go").primary().disabled(n == 0).show(ui).clicked() || enter) && n > 0 {
                self.go(cx, what, way);
                *close = true
            }
        });
    }

    fn go(&mut self, cx: &mut Cx, what: &For, way: Way) {
        let picked = std::mem::take(&mut self.picked);
        match what {
            For::Files(files) => {
                let format = cx.state.export.format;
                let convert = move |files: Vec<PathBuf>| picked.iter().map(|x| Command::ConvertFiles(files.clone(), x.clone(), format)).collect::<Vec<_>>();
                if files.is_empty() { cx.pick(Pick::Recordings, convert) } else { convert(files.clone()).into_iter().for_each(|c| cx.send(c)) }
            }
            For::Take(id) => self.result = Some((id.clone(), picked, way)),
        }
    }
}

fn entry(ui: &mut Ui, cx: &mut Cx, cell: &Cell, e: &Entry, on: bool) {
    let (id, t) = (cell.response.id, ui.theme);
    let k = ui.ease(id.with("on"), on, SNAPPY);
    let hover = ui.ease(id.with("hover"), cell.response.hovered, QUICK);
    let color = cx.art.form(&e.sound.voice).map_or(t.accent, |x| x.look.accent.color());
    ui.restyle(|el| {
        let el = el.radius(17.0).bg(WHITE.alpha(0.05 + 0.05 * hover).lerp(color.alpha(0.22), k)).border(1.0 + 0.6 * k, WHITE.alpha(0.06).lerp(color, k));
        el.pads([0.0, 10.0, 0.0, 9.0]).gap(10.0).access_toggled(on)
    });
    let chip = cx.art.chip(ui, cx.gfx, &e.sound.voice, 34.0);
    ui.add(chip);
    ui.with(El::col().grow(1.0).gap(1.0), |ui| {
        ui.add(El::text(e.name.clone(), type_::LABEL.weight(620.0)).truncate());
        ui.add(El::text(e.line.clone(), type_::SMALL).color(t.soft).truncate());
    });
    if k > 0.01 {
        ui.add(El::icon(icon::CHECK, 15.0, color).opacity(k).scale(0.6 + 0.4 * k));
    }
}

//! Studio: record or open something, hear it in any voice at the same place and loudness, cut it, and
//! save it. On the left everything there is; on the right the desk with the take that is worked on,
//! the recording that runs, or the files that are being converted.

mod desk;
mod files;
mod picker;

use super::{Cx, Screen};
use crate::{platform::Pick, words};
use desk::Desk;
pub use desk::{folder_row, way_row};
use picker::{For, Picker};
use std::{path::PathBuf, sync::Arc};
use vc_core::{
    Command, State,
    state::{List, Progress as Work, Side, Take, TakeId},
};
use vc_ui::{
    color::{hue_of_pitch, pitch_of_hz},
    input::{Cursor, NamedKey},
    prelude::*,
};

/// Height of a take in the list.
const ROW: f32 = 60.0;

/// What lies on the desk.
#[derive(Clone, Debug, Default, PartialEq)]
enum Open {
    #[default]
    Nothing,
    Take(TakeId),
    /// The files that are being converted.
    Files,
}

#[derive(Default)]
pub struct Studio {
    open: Open,
    /// The takes of the last look, to see which one is new.
    known: List<Arc<Take>>,
    /// How many files were being converted at the last look.
    queued: usize,
    desk: Desk,
    picker: Picker,
    dropped: Vec<PathBuf>,
    /// The last picture this was in.
    drawn: u64,
}

/// The take on the player, if it plays.
fn plays<'a>(s: &'a State, id: &TakeId) -> Option<&'a Side> {
    (s.player.playing && s.player.take.as_ref() == Some(id)).then_some(&s.player.side)
}

/// The colour of a take is the height of the voice in it, like everywhere.
fn tint(t: &Take) -> Color {
    t.pitch.map_or(Color::lch(0.80, 0.02, 220.0), |p| Color::lch(0.80, 0.12, hue_of_pitch(pitch_of_hz(p.median))))
}

impl Studio {
    /// Space plays here instead of starting the voice, and R records.
    pub fn takes_keys(&self, s: &State) -> bool {
        s.recording.is_some() || matches!(self.open, Open::Take(_))
    }

    /// A new take comes to the desk, and so do files that somebody wants converted.
    fn follow(&mut self, s: &State) {
        if self.known != s.takes {
            let new = s.takes.iter().find(|t| !self.known.iter().any(|k| k.id == t.id));
            let gone = matches!(&self.open, Open::Take(id) if !s.takes.iter().any(|t| t.id == *id));
            if let Some(t) = new {
                self.open = Open::Take(if self.known.is_empty() { s.takes[0].id.clone() } else { t.id.clone() });
            } else if gone {
                self.open = s.takes.first().map_or(Open::Nothing, |t| Open::Take(t.id.clone()));
            }
            self.known = s.takes.clone();
        }
        if s.files.len() > self.queued {
            self.open = Open::Files
        } else if s.files.is_empty() && self.open == Open::Files {
            self.open = s.takes.first().map_or(Open::Nothing, |t| Open::Take(t.id.clone()));
        }
        self.queued = s.files.len();
    }
}

impl Screen for Studio {
    fn ui(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let s = cx.state;
        if ui.frame_number() > self.drawn + 1 {
            self.desk.put_away()
        }
        self.drawn = ui.frame_number();
        self.follow(s);
        let (w, h) = (cx.area.w, cx.area.h);
        let small = w < 1000.0;
        let edge = if small { 16.0 } else { 24.0 };
        let side = if small { 236.0 } else { 292.0 };
        let empty = s.takes.is_empty() && s.files.is_empty() && s.opening == 0;
        // Alone on an empty page the way in is large; it goes to its place when there is something.
        let full = ui.spring(Id::new("studio-full"), !(empty && s.recording.is_none()) as u8 as f32, FLUID).clamp(0.0, 1.0);
        // Files in the air: there is nothing else to look at now.
        let aside = 1.0 - ui.ease(Id::new("studio-aside"), !ui.files_over.is_empty(), SMOOTH);
        if full < 0.999 {
            let el = El::col().key("welcome").at(0.0, 0.0).size(w, h).centered().opacity((1.0 - 1.6 * full) * aside).scale(1.0 - 0.05 * full);
            if full < 0.6 {
                ui.with(el, |ui| self.nothing_yet(ui, cx));
            }
        }
        if full > 0.001 {
            let el = El::col().key("list").at(edge - 40.0 * (1.0 - full), 6.0).size(side, h - 6.0).opacity(full * aside);
            ui.with(el, |ui| self.list(ui, cx, side));
            let left = edge + side + if small { 18.0 } else { 30.0 };
            let at = rect(left, 6.0, w - left - edge, h - 6.0);
            let el = El::col().key("desk").at(at.x, at.y).size(at.w, at.h).opacity(full * aside);
            ui.with(el, |ui| self.desk_ui(ui, cx, at));
        }
        self.keys(ui, cx);
        self.drop(ui, cx);
        self.picker.ui(ui, cx);
        if let Some((id, sounds, way)) = self.picker.result.take()
            && let Some(t) = s.takes.iter().find(|t| t.id == id)
        {
            self.desk.way = Some(way);
            self.desk.convert(cx, t, sounds)
        }
    }
}

impl Studio {
    fn nothing_yet(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let t = ui.theme;
        record_ball(ui, cx, 118.0);
        ui.add(El::row().h(26.0));
        let hero = TextStyle { size: if cx.area.h < 480.0 { 44.0 } else { 56.0 }, ..type_::HERO };
        ui.add(El::text("Record yourself", hero).access(Role::Heading, "Record yourself"));
        ui.add(El::row().h(10.0));
        ui.add(El::text("Then hear it in any voice, side by side.", type_::BODY).color(t.soft));
        ui.add(El::row().h(24.0));
        ui.with(El::row().gap(9.0), |ui| {
            self.ways_in(ui, cx, false);
            if Button::new("Save the last 30 seconds").icon(icon::HISTORY).show(ui).clicked() {
                cx.send(Command::SaveLast30)
            }
        });
        ui.add(El::row().h(12.0));
        ui.add(El::text("You can also drop recordings here.", type_::SMALL).color(t.soft));
    }

    /// Files are opened to work on, or converted straight away.
    fn ways_in(&mut self, ui: &mut Ui, cx: &mut Cx, narrow: bool) {
        let half = |ui: &mut Ui, cx: &Cx, label: &'static str, icon| {
            let el = El::row().key(label);
            let button = Button::new(label).height(if narrow { 34.0 } else { 38.0 });
            let button = if narrow && cx.area.w < 1000.0 { button } else { button.icon(icon) };
            if narrow { ui.with(el.grow(1.0), |ui| button.wide().show(ui)).1 } else { ui.with(el, |ui| button.show(ui)).1 }
        };
        if half(ui, cx, "Open files", icon::UPLOAD).clicked() {
            cx.pick(Pick::Recordings, |files| files.into_iter().map(Command::AddTake).collect())
        }
        if half(ui, cx, "Convert files", icon::FILE_AUDIO).clicked() {
            self.picker.open(cx.state, For::Files(Vec::new()))
        }
    }

    // ---- the list ---------------------------------------------------------------------------------

    fn list(&mut self, ui: &mut Ui, cx: &mut Cx, w: f32) {
        let s = cx.state;
        ui.with(El::col().key("ways").w_full().gap(8.0), |ui| {
            record_pill(ui, cx);
            ui.with(El::row().key("files").w_full().gap(8.0), |ui| self.ways_in(ui, cx, true));
            let id = ui.id("last");
            let r = ui.response(id);
            let hover = ui.ease(id.with("hover"), r.hovered, QUICK);
            let ink = ui.theme.soft.lerp(ui.theme.text, hover);
            let el = El::row().key("last").w_full().h(32.0).radius(16.0).pads([0.0, 14.0, 0.0, 18.0]).gap(12.0).bg(WHITE.alpha(0.07 * hover)).ring(2.0);
            let el = el.sense(Sense::CLICK).focusable(Takes::Activate).cursor(Cursor::Pointer);
            ui.with(el.access(Role::Button, "Save the last 30 seconds"), |ui| {
                ui.add(El::icon(icon::HISTORY, 16.0, ink));
                ui.add(El::text("Save the last 30 seconds", type_::BUTTON).color(ink));
            });
            ui.tooltip(&r, "What the microphone heard just now becomes a take");
            if r.clicked() {
                cx.send(Command::SaveLast30)
            }
        });
        if let Some(k) = ui.presence(Id::new("studio-queue"), !s.files.is_empty(), FLUID) {
            let el = El::col().key("queue").w_full().h((ROW + 8.0) * k.clamp(0.0, 1.0)).opacity(k).clip();
            ui.with(el, |ui| {
                let on = self.open == Open::Files;
                if files::row(ui, s, on).clicked() {
                    self.open = Open::Files
                }
            });
        }
        if let Some(k) = ui.presence(Id::new("studio-opening"), s.opening > 0, SNAPPY) {
            let el = El::row().key("opening").w_full().h(34.0 * k.clamp(0.0, 1.0)).opacity(k).gap(10.0).pad_xy(12.0, 0.0);
            ui.with(el, |ui| {
                Progress::new("Opening", None).ring(ui, 16.0);
                ui.add(El::text(format!("Opening {}", words::count(s.opening.max(1) as usize, "file", "files")), type_::SMALL).color(ui.theme.soft));
            });
        }
        let current = match &self.open {
            Open::Take(id) => s.takes.iter().position(|t| t.id == *id),
            _ => None,
        };
        let lit = ui.ease(Id::new("studio-lit"), current.is_some(), QUICK);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let key = |i: usize| s.takes.get(i).map_or(0, |t| Id::new(t.id.0.as_str()).0 as usize);
        let grid = Grid::list("Takes", s.takes.len(), ROW).gap(4.0).width(w).pads([10.0, 0.0, 24.0, 0.0]).fade_edges([10.0, 0.0, 24.0, 0.0]);
        let grid = grid.current(current).keys(key).names(|i| s.takes.get(i).map_or_else(String::new, |t| t.name.clone()));
        let mut play = None;
        let event = grid.show(ui, El::row().w_full().grow(1.0).margins([6.0, 0.0, 0.0, 0.0]), |ui, cell| {
            let Some(t) = s.takes.get(cell.index) else { return };
            if take_row(ui, cx, cell, t, now, if current == Some(cell.index) { lit } else { 0.0 }) {
                play = Some(cell.index)
            }
        });
        if let Some(i) = event.moved.or(event.clicked).or(play)
            && let Some(t) = s.takes.get(i)
        {
            let again = self.open == Open::Take(t.id.clone());
            self.open = Open::Take(t.id.clone());
            // Enter on the take that is already open plays it.
            if play.is_some() || again && event.clicked.is_some() && ui.on_keyboard() {
                self.desk.toggle(cx, t)
            }
        }
    }

    // ---- the desk ---------------------------------------------------------------------------------

    fn desk_ui(&mut self, ui: &mut Ui, cx: &mut Cx, at: Rect) {
        let s = cx.state;
        let recording = ui.presence(Id::new("studio-recording"), s.recording.is_some(), FLUID);
        let covered = recording.unwrap_or(0.0).clamp(0.0, 1.0);
        if covered < 0.98 {
            // Whatever is on the desk changes places with what comes next.
            let key = match &self.open {
                Open::Nothing => 0,
                Open::Files => 1,
                Open::Take(id) => Id::new(id.0.as_str()).0 as usize,
            };
            let k = ui.spring_from(Id::new("studio-desk").with(key), 0.0, 1.0, SMOOTH);
            let el = El::col().key(("open", key)).at(0.0, 0.0).size(at.w, at.h).opacity(k * (1.0 - 1.9 * covered).max(0.0)).shift(0.0, 14.0 * (1.0 - k));
            ui.with(el, |ui| match self.open.clone() {
                Open::Nothing => {}
                Open::Files => files::desk(ui, cx, at),
                Open::Take(id) => {
                    if let Some(t) = s.takes.iter().find(|t| t.id == id)
                        && self.desk.ui(ui, cx, t, at)
                    {
                        self.picker.open(s, For::Take(id))
                    }
                }
            });
        }
        if let Some(k) = recording {
            // Neither is seen through the other.
            let el = El::col().key("recording").at(0.0, 0.0).size(at.w, at.h).opacity(((k - 0.5) * 2.0).clamp(0.0, 1.0)).scale(0.97 + 0.03 * k);
            ui.with(el, |ui| self.desk.recording(ui, cx, at));
        }
    }

    // ---- keys and drops ---------------------------------------------------------------------------

    fn keys(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let s = cx.state;
        if self.picker.is_open() || cx.covered {
            return;
        }
        let plain = |c: char| move |k: &vc_ui::input::KeyPress| k.is_char(c) && k.mods.none() && !k.repeat;
        if ui.shortcut(plain('r')) {
            cx.send(Command::Record(s.recording.is_none()))
        }
        let space = ui.shortcut(|k| k.is(NamedKey::Space) && !k.repeat);
        if space && s.recording.is_some() {
            return cx.send(Command::Record(false));
        }
        let Open::Take(id) = &self.open else { return };
        let Some(t) = s.takes.iter().find(|t| t.id == *id) else { return };
        if space {
            self.desk.toggle(cx, t)
        }
        // Held down it deletes one, not all of them.
        if ui.shortcut(|k| (k.is(NamedKey::Delete) || k.is(NamedKey::Backspace)) && !k.repeat) {
            cx.send(Command::DeleteTake(t.id.clone()))
        }
        self.desk.keys(ui, cx, t);
    }

    /// Two places to drop files on, while there are files in the air.
    fn drop(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let over = !ui.files_over.is_empty();
        let n = ui.files_over.len();
        let Some(k) = ui.presence(Id::new("studio-drop"), over, FLUID) else { return };
        let (o, well) = (k.clamp(0.0, 1.0), ui.theme.well);
        let el = El::row().key("drop").at(0.0, 0.0).size(cx.area.w, cx.area.h).pads([10.0, 24.0, 16.0, 24.0]).gap(18.0).opacity(o).z(5);
        let h = cx.area.h - 26.0;
        ui.with(el, |ui| {
            ui.with(El::row().key("open").grow(1.0).radius(22.0).bg(well).scale(0.96 + 0.04 * k), |ui| {
                let (_, files) = DropZone::new("Open as takes", "Trim them, try voices, compare").height(h).show(ui);
                files.into_iter().for_each(|f| cx.send(Command::AddTake(f)));
            });
            ui.with(El::row().key("convert").grow(1.0).radius(22.0).bg(well).scale(0.96 + 0.04 * k), |ui| {
                let help = if n == 1 { "Save it in another voice" } else { "Save them all in another voice" };
                let (_, files) = DropZone::new("Convert to files", help).height(h).show(ui);
                self.dropped.extend(files);
            });
        });
        if !over && !self.dropped.is_empty() {
            self.picker.open(cx.state, For::Files(std::mem::take(&mut self.dropped)))
        }
    }
}

// ---- pieces ---------------------------------------------------------------------------------------

/// The round button that starts a recording: the first thing on an empty page.
fn record_ball(ui: &mut Ui, cx: &mut Cx, size: f32) {
    let id = ui.id("Record");
    let r = ui.response(id);
    let hover = ui.ease(id.with("hover"), r.hovered, SNAPPY);
    let press = ui.spring(id.with("press"), r.pressed as u8 as f32, Motion::new(0.22, 0.55));
    let c = red();
    let el = El::canvas(size, size, move |p, r| {
        let inner = r.inset(size * (0.11 - 0.02 * hover));
        p.quad(Quad::new(r, CLEAR).radius(size * 0.5).smooth(0.0).border(2.0, WHITE.alpha(0.20 + 0.25 * hover)));
        p.quad(Quad::new(inner, c.lerp(WHITE, 0.16 * hover)).radius(inner.w * 0.5).smooth(0.0));
        p.icon(icon::MIC, r.center(), size * 0.30, 2.0, WHITE);
    });
    let el = el.key("Record").scale(1.0 - 0.06 * press).radius(size * 0.5).ring(4.0).cursor(Cursor::Pointer);
    ui.add(el.sense(Sense::CLICK).focusable(Takes::Activate).access(Role::Button, "Record"));
    if r.clicked() {
        cx.send(Command::Record(true))
    }
}

/// Everybody knows this colour on a recorder.
fn red() -> Color {
    Color::lch(0.64, 0.21, 22.0)
}

/// Starts and stops recording, always at the same place.
fn record_pill(ui: &mut Ui, cx: &mut Cx) {
    let on = cx.state.recording;
    let label = if on.is_some() { "Stop recording" } else { "Record" };
    let id = ui.id("record");
    let r = ui.response(id);
    let hover = ui.ease(id.with("hover"), r.hovered, QUICK);
    let press = ui.spring(id.with("press"), r.pressed as u8 as f32, Motion::new(0.22, 0.62));
    let k = ui.ease(id.with("on"), on.is_some(), SNAPPY);
    let (t, c) = (ui.theme, red());
    let el = El::row().key("record").w_full().h(46.0).radius(23.0).pads([0.0, 14.0, 0.0, 17.0]).gap(12.0).scale(1.0 - 0.03 * press);
    let el = el.bg(ui.lift(hover).lerp(c.alpha(0.34 + 0.08 * hover), k));
    let el = el.sense(Sense::CLICK).focusable(Takes::Activate).cursor(Cursor::Pointer).ring(3.0).access(Role::Button, label);
    ui.with(el, |ui| {
        // A dot turns into the square that stops it.
        ui.add(El::canvas(18.0, 18.0, move |p, r| {
            let d = 16.0 - 3.0 * k;
            let at = rect(r.center().x - d * 0.5, r.center().y - d * 0.5, d, d);
            p.quad(Quad::new(at, c.lerp(WHITE, 0.12 + 0.5 * k)).radius(d * (0.5 - 0.27 * k)).smooth(0.0));
        }));
        ui.add(El::text(label, type_::BUTTON).grow(1.0));
        match on {
            Some(s) => ui.add(El::text(words::clock(s as f32), type_::BUTTON.tabular())),
            None => ui.with(El::row().size(20.0, 20.0).centered().radius(6.0).bg(WHITE.alpha(0.10)), |ui| ui.add(El::text("R", type_::SMALL.weight(600.0)).color(t.soft))).0,
        };
    });
    if r.clicked() {
        cx.send(Command::Record(on.is_none()))
    }
}

/// A take: its waveform in the colour of its pitch, its name, and the voices it has. Returns true when
/// its play button was pressed.
fn take_row(ui: &mut Ui, cx: &mut Cx, cell: &Cell, t: &Take, now: u64, lit: f32) -> bool {
    let (id, theme) = (cell.response.id, ui.theme);
    let playing = plays(cx.state, &t.id).is_some();
    let button = id.with("play");
    let play = ui.response(button);
    let hovered = cell.response.hovered || play.hovered || play.pressed;
    let hover = ui.ease(id.with("hover"), hovered, QUICK);
    let shows = ui.ease(id.with("shows"), hovered || playing, QUICK);
    let k = cell.enter.clamp(0.0, 1.0);
    let bg = WHITE.alpha(0.055 * hover).lerp(WHITE.alpha(0.115), lit);
    ui.restyle(|el| el.radius(18.0).bg(bg).opacity(k).pads([0.0, 12.0, 0.0, 9.0]).gap(11.0));
    let color = tint(t);
    let peaks = t.overview.clone();
    let head = if playing { cx.core.meters().position() } else { 1.0 };
    let el = El::canvas(54.0, 42.0, move |p, r| {
        p.quad(Quad::new(r, color.alpha(0.13)).radius(13.0));
        const N: usize = 11;
        // Means differ more than peaks, so every take gets a shape of its own.
        let mean = |i: usize| {
            let part = &peaks[i * peaks.len() / N..(i + 1) * peaks.len() / N];
            part.iter().sum::<f32>() / part.len().max(1) as f32
        };
        let (low, high) = (0..N).map(mean).fold((f32::MAX, 0.0f32), |(a, b), v| (a.min(v), b.max(v)));
        for i in 0..N {
            let h = 6.0 + 22.0 * ((mean(i) - low) / (high - low).max(0.01)).clamp(0.0, 1.0);
            let x = r.x + 7.0 + i as f32 * 3.8;
            let on = if (i as f32 + 0.5) / N as f32 <= head { 1.0 } else { 0.35 };
            p.quad(Quad::new(rect(x, r.center().y - h * 0.5, 2.4, h), color.fade(on * (1.0 - 0.75 * shows))).radius(1.2).smooth(0.0));
        }
        p.icon(if playing { icon::PAUSE } else { icon::PLAY }, r.center(), 17.0, 2.0, WHITE.alpha(shows));
    });
    let el = el.radius(13.0).sense(Sense::CLICK).cursor(Cursor::Pointer);
    ui.add_as(button, el.access(Role::Button, if playing { format!("Pause {}", t.name) } else { format!("Play {}", t.name) }));
    ui.with(El::col().grow(1.0).gap(2.0), |ui| {
        ui.add(El::text(t.name.clone(), type_::LABEL.weight(620.0)).truncate());
        let line = format!("{}, {}", words::clock(t.length()), words::ago(t.created, now).to_lowercase());
        ui.add(El::text(line, type_::SMALL.tabular()).color(theme.soft).truncate());
    });
    // The voices it was tried in, newest on top.
    let mut voices: Vec<_> = t.versions.iter().rev().filter(|v| !matches!(v.progress, Work::Failed(_))).map(|v| v.sound.voice.clone()).collect();
    voices.dedup();
    let most = if cell.w < 250.0 { 2 } else { 3 };
    let more = voices.len().saturating_sub(most);
    ui.with(El::row(), |ui| {
        for (i, v) in voices.iter().take(most).enumerate() {
            let chip = cx.art.chip(ui, cx.gfx, v, 20.0);
            let ring = El::row().key(i).radius(11.0).bg(BLACK.alpha(0.35)).pad(1.0).margins([0.0, 0.0, 0.0, if i == 0 { 0.0 } else { -8.0 }]);
            ui.with(ring, |ui| ui.add(chip));
        }
        if more > 0 {
            ui.add(El::text(format!("+{more}"), type_::SMALL.weight(600.0)).color(theme.soft).margins([0.0, 0.0, 0.0, 4.0]));
        }
    });
    play.clicked()
}

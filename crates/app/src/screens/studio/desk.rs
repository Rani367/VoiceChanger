//! A take on the desk: the form of the voice that is heard is its play button, its waveform can be
//! cut at both ends, and below are all the voices it has. Changing the voice keeps the place.

use super::{Cx, plays, red};
use crate::{
    art::traits,
    platform::Pick,
    screens::stage,
    widgets::{self, Echo},
    words,
};
use std::path::PathBuf;
use vc_core::{
    Command, State,
    codec::Format,
    state::{Export, Progress as Work, Side, Sound, Take, TakeId, Tuning, Version, Way},
};
use vc_ui::{
    input::{Cursor, Key, NamedKey},
    prelude::*,
    voice::{Look, Pose, Traits, look},
};

const TILE: f32 = 54.0;
/// The shortest part that can be left over, seconds.
const LEAST: f32 = 0.3;
/// Room beside the waveform for the handles.
const RIM: f32 = 13.0;

#[derive(Default)]
pub struct Desk {
    /// The voice that is, or will be, heard for a take. Another take starts with its own.
    side: Option<(TakeId, Side)>,
    /// A name being typed.
    name: Option<(TakeId, String)>,
    focus: bool,
    /// The part that is left, while an end is moved and until the core has caught up.
    cut: Option<Cut>,
    /// Hears the original as long as C is down, then goes back to this.
    comparing: Option<Side>,
    /// The version that is on its way out, by its file, and since when. Versions are known by their number,
    /// so asking twice would take the next one too.
    gone: Option<(TakeId, String, f64)>,
    export: bool,
    /// What was just chosen, for the next [`Desk::convert`].
    pub way: Option<Way>,
    every: bool,
    settings: Echo<Export>,
    pose: Pose,
    /// Loudness of the recording so far, one value for every [`TICK`].
    heard: Vec<f32>,
    ticked: f64,
    /// The highest peak since the last bar.
    peak: f32,
    running: bool,
    /// How long it ran, for the moment in which it leaves.
    ran: u32,
    frame: u64,
}

/// Seconds of a bar in the waveform of a running recording.
const TICK: f64 = 0.05;

struct Cut {
    take: TakeId,
    part: [f32; 2],
    /// When it was sent. `None`: an end is still being dragged.
    sent: Option<f64>,
}

/// The look of a voice with the adjustments of a version.
fn look_of(cx: &Cx, t: &Take, side: Side) -> Look {
    let version = if let Side::Version(i) = side { t.versions.get(i) } else { None };
    if let Some(v) = version
        && let (Some(voice), Some(form)) = (cx.art.voice(&v.sound.voice), cx.art.form(&v.sound.voice))
    {
        let x = &v.sound.tuning;
        return look(&traits(&voice.info, [x.shape.breath, x.shape.grit, x.shape.brightness]), form.seed, x.offset);
    }
    let hz = t.pitch.map_or(150.0, |p| p.median);
    stage::bare(look(&Traits { hz, breath: 0.35, grit: 0.05, bright: 0.6 }, 11, 0.0))
}

impl Desk {
    /// The side of a take that is chosen.
    fn side(&self, s: &State, t: &Take) -> Side {
        let mine = self.side.as_ref().filter(|(id, _)| *id == t.id).map(|x| x.1);
        let played = (s.player.take.as_ref() == Some(&t.id)).then_some(s.player.side);
        // What was recorded in a voice is heard in that voice first.
        let first = if t.versions.first().is_some_and(|v| v.live) { Side::Version(0) } else { Side::Original };
        let side = mine.or(played).unwrap_or(first);
        if matches!(side, Side::Version(i) if i >= t.versions.len()) { Side::Original } else { side }
    }

    /// Somebody comes back from another place: a menu that was open then is not wanted now.
    pub fn put_away(&mut self) {
        self.export = false
    }

    /// Plays or pauses the chosen voice.
    pub fn toggle(&mut self, cx: &Cx, t: &Take) {
        if plays(cx.state, &t.id).is_some() {
            return cx.send(Command::Pause);
        }
        cx.send(Command::Play(t.id.clone(), self.side(cx.state, t)))
    }

    /// The part of a take that is left, 0..1.
    fn part(&mut self, t: &Take, now: f64) -> [f32; 2] {
        let core = t.trim.unwrap_or([0.0, 1.0]);
        let mine = self.cut.as_ref().filter(|c| c.take == t.id && c.sent.is_none_or(|at| c.part != core && now - at < 0.4)).map(|c| c.part);
        if mine.is_none() {
            self.cut = None
        }
        mine.unwrap_or(core)
    }

    fn trim(&mut self, ui: &Ui, cx: &Cx, t: &Take, part: [f32; 2]) {
        self.cut = Some(Cut { take: t.id.clone(), part, sent: Some(ui.time) });
        cx.send(Command::TrimTake(t.id.clone(), Some(part)))
    }

    fn hear(&mut self, cx: &Cx, t: &Take, side: Side) {
        self.side = Some((t.id.clone(), side));
        cx.send(Command::Play(t.id.clone(), side))
    }

    /// Converts a take and plays the first of the new voices as soon as it is ready.
    pub fn convert(&mut self, cx: &Cx, t: &Take, sounds: Vec<Sound>) {
        // The choice in the picker may still be on its way to the core.
        let way = self.way.take().unwrap_or(cx.state.way);
        let made = |v: &Version, s: &Sound| v.sound == *s && v.way == way && !v.live && !matches!(v.progress, Work::Failed(_));
        let first = sounds.first().map(|s| t.versions.iter().position(|v| made(v, s)).unwrap_or(t.versions.len()));
        sounds.into_iter().for_each(|s| cx.send(Command::Revoice(t.id.clone(), s)));
        if let Some(i) = first {
            // The core knows the new version already when it reads this.
            self.side = Some((t.id.clone(), Side::Version(i)));
            cx.send(Command::Play(t.id.clone(), Side::Version(i)));
        }
    }

    /// Removes a version once, however often it is asked. False if it was asked before, or a moment after another.
    fn remove(&mut self, cx: &Cx, t: &Take, i: usize, now: f64) -> bool {
        let file = &t.versions[i].file;
        if self.gone.as_ref().is_some_and(|(id, f, at)| *id == t.id && (f == file || now - at < 0.35)) {
            return false;
        }
        self.gone = Some((t.id.clone(), file.clone(), now));
        cx.send(Command::DeleteVersion(t.id.clone(), i));
        true
    }

    pub fn keys(&mut self, ui: &mut Ui, cx: &mut Cx, t: &Take) {
        let holds = ui.holds('c') && !ui.mods.command();
        let playing = plays(cx.state, &t.id).is_some();
        if holds && self.comparing.is_none() && playing && self.side(cx.state, t) != Side::Original {
            self.comparing = Some(self.side(cx.state, t));
            cx.send(Command::Play(t.id.clone(), Side::Original));
        } else if !holds
            && let Some(back) = self.comparing.take()
            && playing
        {
            cx.send(Command::Play(t.id.clone(), back))
        }
        // The ends go to where it plays, as in other editors.
        let bracket = |c: &'static str| move |k: &vc_ui::input::KeyPress| matches!(&k.key, Key::Character(x) if x == c);
        let (start, end) = (ui.shortcut(bracket("[")), ui.shortcut(bracket("]")));
        if (start || end) && cx.state.player.take.as_ref() == Some(&t.id) {
            let (head, [a, b]) = (cx.core.meters().position(), self.part(t, ui.time));
            let least = (LEAST / t.seconds.max(LEAST)).min(1.0);
            let part = if start { [head.min(b - least).max(0.0), b] } else { [a, head.max(a + least).min(1.0)] };
            self.trim(ui, cx, t, part)
        }
    }

    /// Returns true when the user wants to pick more voices.
    pub fn ui(&mut self, ui: &mut Ui, cx: &mut Cx, t: &Take, at: Rect) -> bool {
        let s = cx.state;
        if self.gone.as_ref().is_some_and(|(id, f, at)| ui.time - at > 0.35 && (*id != t.id || t.versions.iter().all(|v| v.file != *f))) {
            self.gone = None
        }
        let side = self.side(s, t);
        let playing = plays(s, &t.id).copied();
        let look = look_of(cx, t, if self.comparing.is_some() { Side::Original } else { side });
        let look = Look::unpack(&ui.springs(Id::new("desk-look"), look.pack(), look.pack(), Motion::new(0.5, 1.0).eps(0.0008)));
        let h = ((at.h - 280.0) * 0.52).clamp(88.0, 190.0);
        self.head(ui, cx, t, side);
        ui.with(El::row().key("play").w_full().h(h).gap(if h > 100.0 { 20.0 } else { 14.0 }).margins([if h > 100.0 { 14.0 } else { 8.0 }, 0.0, 0.0, 0.0]), |ui| {
            let ball = h * 0.86;
            self.ball(ui, cx, t, &look, playing.is_some(), ball);
            let w = at.w - ball - if h > 100.0 { 20.0 } else { 14.0 };
            self.wave(ui, cx, t, &look, playing.is_some(), vec2(w, h));
        });
        self.transport(ui, cx, t, playing.is_some(), h * 0.86 + if h > 100.0 { 20.0 } else { 14.0 });
        let mut more = false;
        let el = El::col().key("voices").w_full().grow(1.0).pads([10.0, 0.0, 24.0, 0.0]).fade_edges([10.0, 0.0, 24.0, 0.0]);
        ui.scroll_y(el, |ui| more = self.versions(ui, cx, t, side, playing, at.w));
        more
    }

    // ---- name and export --------------------------------------------------------------------------

    fn head(&mut self, ui: &mut Ui, cx: &mut Cx, t: &Take, side: Side) {
        let theme = ui.theme;
        ui.with(El::row().key("head").w_full().h(46.0).gap(10.0), |ui| {
            ui.with(El::col().grow(1.0).key("name").gap(1.0), |ui| {
                match self.name.clone().filter(|n| n.0 == t.id) {
                    Some((id, mut name)) => {
                        let escape = ui.shortcut(|k| k.is(NamedKey::Escape));
                        let (_, done) = ui.with(El::row().key("field").max_w(320.0), |ui| {
                            let f = TextField::id(ui, "Name of the take");
                            if std::mem::take(&mut self.focus) {
                                ui.set_focus(Some(f))
                            }
                            TextField::new("Name of the take").show(ui, &mut name);
                            // Enter, or a click elsewhere, keeps it.
                            ui.focused() != Some(f)
                        });
                        self.name = Some((id, name.clone()));
                        if done || escape {
                            if !escape && !name.trim().is_empty() && name.trim() != t.name {
                                cx.send(Command::RenameTake(t.id.clone(), name.trim().into()))
                            }
                            self.name = None
                        }
                    }
                    None => {
                        let id = ui.id("title");
                        let r = ui.response(id);
                        let hover = ui.ease(id.with("hover"), r.hovered || r.focus_visible, QUICK);
                        let style = TextStyle { size: 22.0, ..type_::TITLE };
                        let el = El::row().key("title").h(28.0).gap(9.0).max_w(at_most(ui, &t.name, &style)).radius(9.0).ring(4.0);
                        let el = el.sense(Sense::CLICK).focusable(Takes::Activate).cursor(Cursor::Text);
                        ui.with(el.access(Role::Button, format!("Rename {}", t.name)), |ui| {
                            ui.add(El::text(t.name.clone(), style).truncate().access(Role::Heading, t.name.as_str()));
                            ui.add(El::icon(icon::PENCIL, 14.0, theme.soft.fade(hover)));
                        });
                        if r.clicked() {
                            (self.name, self.focus) = (Some((t.id.clone(), t.name.clone())), true);
                            ui.animate()
                        }
                        let mut line = words::clock(t.length());
                        if !t.versions.is_empty() {
                            line += &format!(", in {}", words::count(t.versions.len(), "voice", "voices"));
                        }
                        if t.sounds {
                            line += ", with sounds from the board"
                        }
                        ui.add(El::text(line, type_::SMALL.tabular()).color(theme.soft));
                    }
                };
            });
            if IconButton::new(icon::TRASH, "Delete this take").size(38.0).show(ui).clicked() {
                cx.send(Command::DeleteTake(t.id.clone()))
            }
            let anchor = ui.with(El::row().key("export"), |ui| {
                let r = Button::new("Export").icon(icon::DOWNLOAD).primary().show(ui);
                if r.clicked() {
                    self.export = !self.export
                }
                r.rect
            });
            self.export_panel(ui, cx, t, side, anchor.1);
        });
    }

    fn export_panel(&mut self, ui: &mut Ui, cx: &mut Cx, t: &Take, side: Side, anchor: Rect) {
        let mut open = self.export;
        widgets::drop_down(ui, "export-take", anchor, 316.0, &mut open, |ui, close| {
            ui.with(El::col().w_full().pad(16.0).gap(12.0), |ui| {
                let done: Vec<usize> = (0..t.versions.len()).filter(|i| t.versions[*i].progress == Work::Done).collect();
                if !done.is_empty() {
                    let mut i = self.every as usize;
                    if Segmented::new("What to export", &["What you hear", "Every voice"]).show(ui, &mut i) {
                        self.every = i == 1
                    }
                }
                let all = self.every && !done.is_empty();
                let line = match format(ui, cx, &mut self.settings) {
                    Format::Wav => "Opens in every program.",
                    Format::Flac => "Half the size, exactly the same sound.",
                };
                ui.add(El::text(line, type_::SMALL.wrap()).color(ui.theme.soft));
                folder_row(ui, cx);
                let label = if all { format!("Export {}", words::count(done.len(), "file", "files")) } else { "Export".into() };
                // What is still being made cannot be written yet.
                let ready = all || matches!(side, Side::Original) || matches!(side, Side::Version(i) if done.contains(&i));
                if Button::new(label).key("go").primary().wide().disabled(!ready).show(ui).clicked() && ready {
                    let sides = if all { done.iter().map(|i| Side::Version(*i)).collect() } else { vec![side] };
                    sides.into_iter().for_each(|x| cx.send(Command::ExportTake(t.id.clone(), x)));
                    *close = true
                }
            });
        });
        self.export = open
    }

    // ---- playing ----------------------------------------------------------------------------------

    /// The form of the voice, which speaks while it plays.
    fn ball(&mut self, ui: &mut Ui, cx: &mut Cx, t: &Take, look: &Look, playing: bool, size: f32) {
        let id = ui.id("ball");
        let r = ui.response(id);
        let hover = ui.ease(id.with("hover"), r.hovered, SNAPPY);
        let press = ui.spring(id.with("press"), r.pressed as u8 as f32, Motion::new(0.22, 0.55));
        let live = ui.ease(id.with("live"), playing, SMOOTH);
        let energy = ui.spring(id.with("energy"), playing as u8 as f32, Motion::new(1.2, 1.0));
        let head = cx.core.meters().position();
        let n = t.overview.len();
        let now = t.overview.get((head * n as f32) as usize).copied().unwrap_or(0.0);
        if self.frame != ui.frame_number() {
            self.frame = ui.frame_number();
            let to = if playing { now.clamp(0.0, 1.0).powf(0.6) * 0.9 } else { 0.0 };
            let speed = if to > self.pose.level { 26.0 } else { 9.0 };
            self.pose.level += (to - self.pose.level) * (1.0 - (-ui.dt * speed).exp());
            if self.pose.level < 0.003 {
                self.pose.level = 0.0
            }
            (self.pose.live, self.pose.presence) = (live, 1.0);
            self.pose.advance(ui.dt, energy);
        }
        if playing || self.pose.level > 0.0 {
            ui.animate()
        }
        let (art, look, pose) = (cx.art.shaders, *look, self.pose);
        let el = El::canvas(size, size, move |p, r| {
            art.paint_body(p, &look, &pose, r.center(), size * 0.44 * (1.0 + 0.03 * hover));
            let c = r.center() + vec2(if playing { 0.0 } else { size * 0.012 }, 0.0);
            p.icon(if playing { icon::PAUSE } else { icon::PLAY }, c + vec2(0.0, 1.5), size * 0.30, 2.0, BLACK.alpha(0.28));
            p.icon(if playing { icon::PAUSE } else { icon::PLAY }, c, size * 0.30, 2.0, WHITE);
        });
        let el = el.key("ball").radius(size * 0.5).ring(2.0).scale(1.0 - 0.05 * press).cursor(Cursor::Pointer);
        ui.add(el.sense(Sense::CLICK).focusable(Takes::Activate).access(Role::Button, if playing { "Pause" } else { "Play" }));
        if r.clicked() {
            self.toggle(cx, t)
        }
    }

    fn wave(&mut self, ui: &mut Ui, cx: &mut Cx, t: &Take, look: &Look, playing: bool, size: Vec2) {
        let theme = ui.theme;
        let id = ui.id("wave");
        let r = ui.response(id);
        let part = self.part(t, ui.time);
        let dragged = self.cut.as_ref().is_some_and(|c| c.sent.is_none());
        let least = (LEAST / t.seconds.max(LEAST)).min(1.0);
        let at = |x: f32| ((x - r.rect.x - RIM) / (r.rect.w - 2.0 * RIM).max(1.0)).clamp(0.0, 1.0);

        // Click or drag: plays from there.
        if (r.down || r.pressed && r.drag != Vec2::ZERO)
            && let Some(p) = ui.pointer
        {
            if r.down && !playing {
                self.toggle(cx, t)
            }
            cx.send(Command::Seek(at(p.x)));
        }
        let loaded = cx.state.player.take.as_ref() == Some(&t.id);
        let head = if loaded { cx.core.meters().position().clamp(part[0], part[1]) } else { part[0] };
        for k in ui.keys(id) {
            let step = if k.mods.shift { 5.0 } else { 1.0 } / t.seconds.max(1.0);
            let to = match () {
                _ if k.is(NamedKey::ArrowLeft) => head - step,
                _ if k.is(NamedKey::ArrowRight) => head + step,
                _ if k.is(NamedKey::Home) => 0.0,
                _ => continue,
            };
            cx.send(Command::Seek(to.clamp(0.0, 1.0)))
        }

        let follow = if dragged { Motion::new(0.05, 1.0) } else { FLUID };
        let [a, b] = ui.springs(id.with("part").with(t.id.0.as_str()), part, part, follow);
        let rise = ui.spring_from(id.with("rise").with(t.id.0.as_str()), 0.0, 1.0, Motion::new(0.8, 0.9));
        let hover = ui.ease(id.with("hover"), r.hovered, QUICK);
        let pop = ui.ease(id.with("pop"), playing, SMOOTH);
        let (peaks, seconds) = (t.overview.clone(), t.seconds);
        let (light, accent) = (look.light.color(), look.accent.color());
        let pointer = ui.pointer.filter(|_| r.hovered && !r.pressed).map(|p| p.x);
        let el = El::row().key("wave").size(size.x, size.y).radius(24.0).bg(theme.well).edge(WHITE.alpha(0.05), WHITE.alpha(0.09));
        let el = el.sense(Sense::CLICK.and(Sense::DRAG)).focusable(Takes::Arrows).ring(3.0).cursor(Cursor::Text);
        let el = el.access(Role::Slider, "Position").access_with(|n| {
            n.set_numeric_value(head as f64);
            n.set_min_numeric_value(0.0);
            n.set_max_numeric_value(1.0);
        });
        let el = el.paint(move |p, r| {
            let run = r.w - 2.0 * RIM;
            let x = |f: f32| r.x + RIM + f * run;
            let (cy, tall) = (r.center().y, r.h - 30.0);
            const STEP: f32 = 4.5;
            let n = (run / STEP).floor().max(1.0) as usize;
            let loudest = peaks.iter().fold(0.05f32, |m, v| m.max(*v));
            // What is cut away sinks to a dotted line.
            let left = rect(x(a) - RIM, r.y, x(b) - x(a) + 2.0 * RIM, r.h);
            p.quad(Quad::new(left, accent.alpha(0.06)).radius(24.0));
            for i in 0..n {
                let f = (i as f32 + 0.5) / n as f32;
                let (from, to) = (i * peaks.len() / n, ((i + 1) * peaks.len()).div_ceil(n));
                let peak = peaks[from..to.min(peaks.len())].iter().fold(0.0f32, |m, v| m.max(*v)) / loudest;
                let edge = ((x(f) - x(a)).min(x(b) - x(f)) / 9.0 + 0.5).clamp(0.0, 1.0);
                let near = 1.0 + 0.22 * pop * (-((x(f) - x(head)) / 11.0).powi(2)).exp();
                let grown = (rise * 1.7 - f * 0.7).clamp(0.0, 1.15);
                let bar = (peak * tall * near * grown * edge).clamp(2.5, r.h - 10.0);
                let played = ((x(head) - x(f)) / STEP + 0.5).clamp(0.0, 1.0);
                let k = (0.34 + 0.66 * played) * (0.30 + 0.70 * edge);
                let fill = light.lerp(accent, 0.6).fade(k * 0.92);
                p.quad(Quad::new(rect(x(f) - 1.4, cy - bar * 0.5, 2.8, bar), fill).radius(1.4).smooth(0.0));
            }
            // At an end the pointer is there to cut.
            let cuts = |px: f32| [a, b].iter().any(|f| (px - x(*f)).abs() < 16.0);
            if let Some(px) = pointer.filter(|px| !cuts(*px)) {
                let time = words::clock(((px - x(0.0)) / run).clamp(0.0, 1.0) * seconds);
                p.quad(Quad::new(rect(px - 0.5, r.y + 6.0, 1.0, r.h - 12.0), WHITE.alpha(0.28 * hover)));
                let left = (px + 30.0 > r.right()) as u8 as f32 * 42.0;
                let at = rect(px + 6.0 - left, r.y + 7.0, 36.0, 19.0);
                p.quad(Quad::new(at, BLACK.alpha(0.62 * hover)).radius(9.5));
                p.text_centered(&time, &type_::SMALL.weight(600.0).tabular(), at, WHITE.alpha(hover));
            }
            let line = rect(x(head) - 1.0, r.y + 5.0, 2.0, r.h - 10.0);
            p.quad(Quad::new(line, WHITE).radius(1.0));
        });
        ui.with(el, |ui| {
            for (i, name) in ["Start of the take", "End of the take"].into_iter().enumerate() {
                self.handle(ui, cx, t, i, name, part, [a, b], least, size, accent);
            }
        });
    }

    /// One end of the part that is left.
    #[allow(clippy::too_many_arguments)]
    fn handle(&mut self, ui: &mut Ui, cx: &mut Cx, t: &Take, i: usize, name: &'static str, part: [f32; 2], shown: [f32; 2], least: f32, size: Vec2, color: Color) {
        let id = ui.id(name);
        let r = ui.response(id);
        let put = |part: [f32; 2], to: f32| if i == 0 { [to.clamp(0.0, (part[1] - least).max(0.0)), part[1]] } else { [part[0], to.clamp((part[0] + least).min(1.0), 1.0)] };
        if r.pressed && r.drag != Vec2::ZERO {
            let to = part[i] + r.drag.x / (size.x - 2.0 * RIM);
            self.cut = Some(Cut { take: t.id.clone(), part: put(part, to), sent: None })
        }
        if r.up && self.cut.as_ref().is_some_and(|c| c.sent.is_none()) {
            let part = self.part(t, ui.time);
            self.trim(ui, cx, t, part)
        }
        for k in ui.keys(id) {
            let step = if k.mods.shift { 1.0 } else { 0.1 } / t.seconds.max(0.1);
            let to = match () {
                _ if k.is(NamedKey::ArrowLeft) => part[i] - step,
                _ if k.is(NamedKey::ArrowRight) => part[i] + step,
                _ if k.is(NamedKey::Home) => 0.0,
                _ if k.is(NamedKey::End) => 1.0,
                _ => continue,
            };
            self.trim(ui, cx, t, put(part, to))
        }
        let hot = ui.ease(id.with("hot"), r.hovered || r.pressed || r.focus_visible, SNAPPY);
        let x = RIM + shown[i] * (size.x - 2.0 * RIM);
        let el = El::canvas(24.0, size.y, move |p, r| {
            let w = 5.0 + 3.0 * hot;
            // Just outside of what is left.
            let x = if i == 0 { r.x + 9.0 - w } else { r.right() - 9.0 };
            let bar = rect(x, r.y + 8.0 - 2.0 * hot, w, r.h - 16.0 + 4.0 * hot);
            let c = color.lerp(WHITE, 0.55 * hot);
            p.quad(Quad::new(bar, c).radius(w * 0.5));
            let grip = rect(bar.center().x - 0.75, bar.center().y - 9.0, 1.5, 18.0);
            p.quad(Quad::new(grip, BLACK.alpha(0.45)).radius(0.75));
        });
        let left = if i == 0 { x - RIM } else { x + RIM - 24.0 };
        let el = el.key(name).at(left, 0.0).radius(10.0).ring(-1.0).cursor(Cursor::EwResize);
        let el = el.sense(Sense::CLICK.and(Sense::DRAG)).focusable(Takes::Arrows).access(Role::Slider, name).access_with(|n| {
            n.set_value(words::clock(part[i] * t.seconds));
            n.set_numeric_value((part[i] * t.seconds) as f64);
        });
        ui.add(el);
    }

    /// `left` is where the waveform begins.
    fn transport(&mut self, ui: &mut Ui, cx: &mut Cx, t: &Take, playing: bool, left: f32) {
        let (s, theme) = (cx.state, ui.theme);
        let loaded = s.player.take.as_ref() == Some(&t.id);
        let [a, b] = self.part(t, ui.time);
        let head = if loaded { cx.core.meters().position().clamp(a, b) } else { a };
        ui.with(El::row().key("transport").w_full().h(40.0).gap(8.0).pads([0.0, 6.0, 0.0, left + 6.0]), |ui| {
            let now = format!("{} of {}", words::clock((head - a) * t.seconds), words::clock((b - a) * t.seconds));
            ui.add(El::text(now, type_::LABEL.tabular()).color(if playing { theme.text } else { theme.soft }).min_w(92.0));
            if IconButton::new(icon::REPEAT, if s.player.looping { "Play once" } else { "Play again and again" }).size(30.0).plain().selected(s.player.looping).show(ui).clicked() {
                cx.send(Command::Loop(!s.player.looping))
            }
            ui.add(El::spacer());
            if [a, b] != [0.0, 1.0] {
                ui.add(El::text(format!("Cut from {}", words::clock(t.seconds)), type_::SMALL.tabular()).color(theme.soft));
                if Button::new("Use all of it").kind(Kind::Plain).flush_end().height(30.0).show(ui).clicked() {
                    self.trim(ui, cx, t, [0.0, 1.0])
                }
            } else if self.side(s, t) != Side::Original && playing {
                ui.add(El::text("Hold C to hear yourself", type_::SMALL).color(theme.soft));
            } else {
                ui.add(El::text("Drag the ends to trim", type_::SMALL).color(theme.soft));
            }
        });
    }

    // ---- the voices -------------------------------------------------------------------------------

    fn versions(&mut self, ui: &mut Ui, cx: &mut Cx, t: &Take, side: Side, playing: Option<Side>, w: f32) -> bool {
        const GAP: f32 = 8.0;
        let cols = ((w + GAP) / (250.0 + GAP)).floor().clamp(1.0, 3.0);
        let each = ((w - 2.0) - GAP * (cols - 1.0)) / cols;
        let mut more = false;
        let sides = 1 + t.versions.len();
        let base = Id::new("versions").with(t.id.0.as_str());
        ui.with(El::row().key("tiles").w_full().wrap().gap(GAP).pad_xy(1.0, 0.0).access(Role::RadioGroup, "Voices of this take"), |ui| {
            for i in 0..sides {
                let this = if i == 0 { Side::Original } else { Side::Version(i - 1) };
                let id = base.with(if i == 0 { "you" } else { t.versions[i - 1].file.as_str() });
                let r = ui.response(id);
                if r.clicked() {
                    if playing == Some(this) { cx.send(Command::Pause) } else { self.hear(cx, t, this) }
                }
                for k in ui.keys(id) {
                    let to = match () {
                        _ if k.is(NamedKey::ArrowRight) => i + 1,
                        _ if k.is(NamedKey::ArrowLeft) => i.wrapping_sub(1),
                        _ if k.is(NamedKey::ArrowDown) => i + cols as usize,
                        _ if k.is(NamedKey::ArrowUp) => i.wrapping_sub(cols as usize),
                        _ => continue,
                    };
                    if to < sides {
                        let next = if to == 0 { Side::Original } else { Side::Version(to - 1) };
                        ui.set_focus(Some(base.with(if to == 0 { "you" } else { t.versions[to - 1].file.as_str() })));
                        self.hear(cx, t, next)
                    }
                }
                self.tile(ui, cx, t, this, id, r, side == this, playing == Some(this), each);
            }
            // Something new comes with a choice; later there are enough of them.
            let most = match t.versions.len() {
                _ if cx.area.h < 460.0 => 1,
                0 | 1 => 4 - t.versions.len(),
                _ => 2,
            };
            for x in suggestions(cx.state, t, most) {
                let v = cx.art.voice(&x.voice).cloned();
                let Some(v) = v else { continue };
                // It is there already, as it came out live.
                let again = t.versions.iter().any(|o| o.live && o.sound.voice == x.voice);
                let (label, line) = if again { (format!("{} at best quality", v.info.name), "Made again, without hurry".into()) } else { (format!("Hear it as {}", v.info.name), v.info.tagline.clone()) };
                let r = ghost(ui, &label, each, |ui| {
                    let chip = cx.art.chip(ui, cx.gfx, &x.voice, 32.0);
                    ui.add(chip.opacity(0.75));
                    ui.with(El::col().grow(1.0).gap(1.0), |ui| {
                        ui.add(El::text(label.clone(), type_::LABEL).truncate());
                        ui.add(El::text(line, type_::SMALL).color(ui.theme.soft).truncate());
                    });
                });
                if r.clicked() {
                    self.convert(cx, t, vec![x])
                }
            }
            let r = ghost(ui, "Pick more voices", each, |ui| {
                let c = ui.theme.text;
                ui.add(El::canvas(32.0, 32.0, move |p, r| p.icon(icon::PLUS, r.center(), 18.0, 2.0, c)));
                ui.add(El::text("Pick more voices", type_::LABEL).truncate());
            });
            more = r.clicked();
        });
        more
    }

    #[allow(clippy::too_many_arguments)]
    fn tile(&mut self, ui: &mut Ui, cx: &mut Cx, t: &Take, this: Side, id: Id, r: Response, on: bool, playing: bool, w: f32) {
        let theme = ui.theme;
        let version = if let Side::Version(i) = this { t.versions.get(i).cloned() } else { None };
        let color = look_of(cx, t, this).accent.color();
        let k = ui.ease(id.with("on"), on, SNAPPY);
        let come = ui.spring_from(id.with("come"), 0.0, 1.0, FLUID);
        let press = ui.spring(id.with("press"), r.pressed as u8 as f32, Motion::new(0.22, 0.62));
        let inside = r.hovered || ui.rect(id).contains(ui.pointer.unwrap_or(vec2(-1.0, -1.0)));
        let hover = ui.ease(id.with("hover"), inside, QUICK);
        let work = version.as_ref().map_or(Work::Done, |v| v.progress.clone());
        let done = match work {
            Work::Working(x) => x,
            Work::Waiting => 0.0,
            _ => 1.0,
        };
        let done = ui.spring(id.with("done"), done, Motion::new(0.5, 1.0));
        let busy = matches!(work, Work::Waiting | Work::Working(_));
        let voice = version.as_ref().and_then(|v| cx.art.voice(&v.sound.voice)).map(|v| v.info.clone());
        let name = match (&version, &voice) {
            (None, _) => "You".to_string(),
            (_, Some(v)) => v.name.clone(),
            _ => "A voice that is gone".into(),
        };
        let line = match (&version, &work) {
            (_, Work::Failed(why)) => why.clone(),
            (_, Work::Waiting) => "Waiting".into(),
            (_, Work::Working(x)) => format!("Converting, {:.0}%", x * 100.0),
            (None, _) => "As recorded".into(),
            (Some(v), _) if v.live => "Recorded live".into(),
            (Some(v), _) => {
                let x = &v.sound.tuning;
                let with = match x.character.as_ref().and_then(|c| cx.state.characters.iter().find(|i| i.id == c.id)) {
                    Some(c) => format!("with {}", c.name.to_lowercase()),
                    None => "with your changes".into(),
                };
                match (*x == Tuning::default(), v.way) {
                    (true, Way::Natural) => voice.as_ref().map(|v| v.tagline.clone()).unwrap_or_default(),
                    (true, Way::AsLive) => "Like your live voice".into(),
                    (false, Way::Natural) => with.replacen('w', "W", 1),
                    (false, Way::AsLive) => format!("As live, {with}"),
                }
            }
        };
        let failed = matches!(work, Work::Failed(_));
        // The voice of the dock has the same name, so this one says what it is.
        let label = match &version {
            Some(v) => format!("{name}, {}", if v.live { "live version" } else { "version" }),
            None => name.clone(),
        };
        let el = El::row().w(w).h(TILE).radius(18.0).pads([0.0, 8.0, 0.0, 10.0]).gap(11.0).clip();
        let el = el.bg(WHITE.alpha(0.05 + 0.03 * hover).lerp(color.alpha(0.20), k)).border(1.0 + 0.6 * k, WHITE.alpha(0.07).lerp(color, k));
        let el = el.paint(move |p, r| {
            if done < 0.999 && !failed {
                // It fills up while the voice is being made.
                p.with_clip(r, 18.0.into(), [0.0; 4], |p| p.quad(Quad::new(rect(r.x, r.y, r.w * done, r.h), color.alpha(0.16))));
            }
        });
        let el = el.opacity(come.clamp(0.0, 1.0)).scale((0.94 + 0.06 * come) * (1.0 - 0.025 * press)).sense(Sense::CLICK).cursor(Cursor::Pointer);
        let el = el.focusable(Takes::Arrows).ring(3.0).access(Role::RadioButton, label).access_toggled(on).access_with(|n| n.set_description(line.as_str()));
        ui.with_as(id, el, |ui| {
            match &version {
                Some(v) => {
                    let chip = cx.art.chip(ui, cx.gfx, &v.sound.voice, 34.0);
                    ui.add(chip.opacity(if busy { 0.55 } else { 1.0 }))
                }
                None => ui.add(El::canvas(34.0, 34.0, move |p, r| {
                    p.quad(Quad::new(r, WHITE.alpha(0.22)).radius(17.0).smooth(0.0));
                    p.icon(icon::PERSON, r.center(), 17.0, 2.0, WHITE);
                })),
            };
            ui.with(El::col().grow(1.0).gap(1.0), |ui| {
                ui.add(El::text(name.clone(), type_::LABEL.weight(620.0)).truncate());
                ui.add(El::text(line, type_::SMALL.tabular()).color(if failed { theme.warn } else { theme.soft }).truncate());
            });
            let Side::Version(i) = this else {
                sound_bars(ui, playing, color);
                return;
            };
            if failed {
                if Button::new("Try again").height(30.0).show(ui).clicked()
                    && let Some(v) = &version
                    && self.remove(cx, t, i, ui.time)
                {
                    cx.send(Command::Revoice(t.id.clone(), v.sound.clone()));
                }
            } else if !busy {
                sound_bars(ui, playing, color);
            }
            // Out of the way until somebody is near.
            let near = hover.max(k * 0.0).max(ui.on_keyboard() as u8 as f32 * k);
            if busy || failed || near > 0.02 {
                ui.with(El::row().key("tools").opacity(if busy || failed { 1.0 } else { near }), |ui| {
                    let live = version.as_ref().is_some_and(|v| v.live);
                    if busy {
                        if IconButton::new(icon::CLOSE, "Stop converting").size(30.0).plain().show(ui).clicked() {
                            self.remove(cx, t, i, ui.time);
                        }
                    } else {
                        if !failed && IconButton::new(icon::DOWNLOAD, "Export this voice").size(30.0).plain().show(ui).clicked() {
                            cx.send(Command::ExportTake(t.id.clone(), this))
                        }
                        // What was recorded live cannot be made again.
                        if !live && IconButton::new(icon::CLOSE, "Remove this voice").size(30.0).plain().show(ui).clicked() {
                            self.side = Some((t.id.clone(), Side::Original));
                            self.remove(cx, t, i, ui.time);
                        }
                    }
                });
            }
        });
    }

    // ---- recording --------------------------------------------------------------------------------

    /// While a recording runs: what the microphone hears, as it comes.
    pub fn recording(&mut self, ui: &mut Ui, cx: &mut Cx, at: Rect) {
        let (s, theme) = (cx.state, ui.theme);
        let on = s.recording.is_some();
        let ran = std::mem::replace(&mut self.running, on);
        if on && !ran {
            self.heard.clear()
        }
        self.ran = s.recording.unwrap_or(self.ran);
        let peak = 10f32.powf(cx.core.meters().mic().peak_db / 20.0);
        self.peak = self.peak.max(peak);
        if on && ui.time - self.ticked >= TICK {
            // One bar for every tick, also after a slow frame.
            self.ticked = if ui.time - self.ticked > 4.0 * TICK { ui.time } else { self.ticked + TICK };
            // As the waveform of the finished take shows it, only a little larger.
            self.heard.push((1.7 * std::mem::take(&mut self.peak)).clamp(0.0, 1.0));
            let extra = self.heard.len().saturating_sub(600);
            self.heard.drain(..extra);
        }
        if on {
            ui.animate()
        }
        let c = red();
        let small = at.h < 460.0;
        ui.with(El::col().key("run").w_full().h_full().centered().gap(if small { 14.0 } else { 24.0 }), |ui| {
            let time = TextStyle { size: if small { 52.0 } else { 76.0 }, ..type_::HERO }.tabular();
            ui.add(El::text(words::clock(self.ran as f32), time).access(Role::Timer, "Length of the recording"));
            let (heard, late) = (self.heard.clone(), ((ui.time - self.ticked) / TICK) as f32);
            let el = El::canvas(at.w, if small { 96.0 } else { 150.0 }, move |p, r| {
                const STEP: f32 = 5.0;
                p.with_clip(r, 0.0.into(), [0.0, 0.0, 0.0, 90.0], |p| {
                    for (i, v) in heard.iter().rev().enumerate() {
                        // The newest grows where the needle is and wanders off to the left.
                        let x = r.right() - 14.0 - (i as f32 + late) * STEP;
                        if x < r.x {
                            break;
                        }
                        let born = if i == 0 { late.clamp(0.0, 1.0) } else { 1.0 };
                        let h = (v * (r.h - 16.0) * born).max(2.5);
                        let fill = c.lerp(WHITE, 0.32);
                        p.quad(Quad::new(rect(x - 1.5, r.center().y - h * 0.5, 3.0, h), fill).radius(1.5).smooth(0.0));
                    }
                });
                let line = rect(r.right() - 12.0, r.y + 6.0, 2.0, r.h - 12.0);
                p.quad(Quad::new(line, WHITE).radius(1.0));
            });
            ui.add(el.access(Role::Meter, "What the microphone hears"));
            let live = s.live.voice.as_ref().map(|v| words::name_of(s, v));
            let line = match live {
                Some(v) => format!("You and {v} are recorded side by side."),
                None => "Speak as you like. You try voices on it afterwards.".into(),
            };
            ui.add(El::text(line, type_::BODY).color(theme.soft));
            if Button::new("Stop").key("stop").icon(icon::STOP).selected(true).height(42.0).show(ui).clicked() {
                cx.send(Command::Record(false))
            }
        });
    }
}

/// Wide enough for a name with the pencil behind it.
fn at_most(ui: &mut Ui, name: &str, style: &TextStyle) -> f32 {
    (ui.measure(name, style).x + 26.0).ceil().min(460.0)
}

/// Three bars that dance beside what is heard.
fn sound_bars(ui: &mut Ui, on: bool, color: Color) {
    let Some(k) = ui.presence(ui.id("bars").with("k"), on, SNAPPY) else { return };
    if on {
        ui.animate()
    }
    let time = ui.time as f32;
    ui.add(El::canvas(18.0 * k, 16.0, move |p, r| {
        for i in 0..3 {
            let h = 4.0 + 10.0 * (0.5 + 0.5 * (time * (7.0 + 1.9 * i as f32) + i as f32 * 2.1).sin());
            p.quad(Quad::new(rect(r.x + 2.0 + i as f32 * 5.0, r.center().y - h * 0.5, 3.0, h), color.fade(k)).radius(1.5).smooth(0.0));
        }
    }).key("bars"));
}

/// Something that could be there: an outline until it is pressed.
fn ghost(ui: &mut Ui, label: &str, w: f32, f: impl FnOnce(&mut Ui)) -> Response {
    let id = ui.id(label);
    let r = ui.response(id);
    let hover = ui.ease(id.with("hover"), r.hovered, QUICK);
    let press = ui.spring(id.with("press"), r.pressed as u8 as f32, Motion::new(0.22, 0.62));
    let el = El::row().key(label).w(w).h(TILE).radius(18.0).pads([0.0, 10.0, 0.0, 11.0]).gap(11.0).scale(1.0 - 0.025 * press);
    let el = el.bg(WHITE.alpha(0.045 * hover)).border(1.0, WHITE.alpha(0.09 + 0.10 * hover)).opacity(0.80 + 0.20 * hover);
    let el = el.sense(Sense::CLICK).focusable(Takes::Activate).ring(3.0).cursor(Cursor::Pointer).access(Role::Button, label);
    ui.with(el, f);
    r
}

/// Voices one press away: the one in use, then favourites, that this take does not have yet.
fn suggestions(s: &State, t: &Take, most: usize) -> Vec<Sound> {
    let plain = |v: &vc_voice::VoiceId| Sound { voice: v.clone(), tuning: Tuning::default() };
    let all = s.sound.iter().cloned().chain(s.library.favourites.iter().chain(s.library.starters.iter()).map(plain));
    let mut out: Vec<Sound> = Vec::new();
    for x in all {
        let has = t.versions.iter().any(|v| v.sound.voice == x.voice && !v.live && !matches!(v.progress, Work::Failed(_)));
        if !has && out.iter().all(|o| o.voice != x.voice) && out.len() < most {
            out.push(x)
        }
    }
    out
}

/// How files are written. The same for everything that is exported.
pub fn format(ui: &mut Ui, cx: &Cx, mine: &mut Echo<Export>) -> Format {
    let now = mine.get(&cx.state.export, ui.time);
    let mut i = (now.format == Format::Flac) as usize;
    if Segmented::new("Kind of file", &["WAV", "FLAC"]).show(ui, &mut i) {
        let new = Export { format: if i == 1 { Format::Flac } else { Format::Wav }, ..now };
        mine.set(new.clone(), ui.time);
        cx.send(Command::SetExport(new));
    }
    if i == 1 { Format::Flac } else { Format::Wav }
}

/// The two ways to convert, with a line about the chosen one. The choice is remembered. `high`: some voice in it
/// goes up so far that the natural way loses.
pub fn way_row(ui: &mut Ui, cx: &Cx, mine: &mut Echo<Way>, high: bool) -> Way {
    const WAYS: [Way; 2] = [Way::Natural, Way::AsLive];
    let now = mine.get(&cx.state.way, ui.time);
    let mut i = (now == Way::AsLive) as usize;
    ui.with(El::col().key("way").w_full().gap(8.0), |ui| {
        if Segmented::new("How to convert", &WAYS.map(|w| words::way(w).0)).show(ui, &mut i) {
            mine.set(WAYS[i], ui.time);
            cx.send(Command::SetWay(WAYS[i]));
        }
        let line = if high && WAYS[i] == Way::Natural { "Raised this much, \"Like my live voice\" sounds better." } else { words::way(WAYS[i]).1 };
        ui.add(El::text(line, type_::SMALL.wrap()).color(ui.theme.soft));
    });
    WAYS[i]
}

/// Where exported files go, and the way to change it.
pub fn folder_row(ui: &mut Ui, cx: &mut Cx) {
    let t = ui.theme;
    ui.with(El::row().key("folder").w_full().h(36.0).gap(9.0), |ui| {
        ui.add(El::icon(icon::FOLDER, 16.0, t.soft));
        ui.add(El::text(folder(cx), type_::SMALL).grow(1.0).truncate());
        if Button::new("Change").kind(Kind::Plain).flush_end().height(30.0).show(ui).clicked() {
            let format = cx.state.export.format;
            cx.pick(Pick::Folder, move |f: Vec<PathBuf>| f.into_iter().take(1).map(|f| Command::SetExport(Export { folder: Some(f), format })).collect())
        }
    });
}

/// Where exported files go, as people know it.
pub fn folder(cx: &Cx) -> String {
    cx.state.export.folder.as_ref().map_or_else(|| "Exports, beside your takes".into(), |f| words::place(f))
}

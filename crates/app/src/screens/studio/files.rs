//! Files that are converted one after the other.

use super::{Cx, ROW};
use crate::words;
use vc_core::{
    AppAction, Command, State,
    state::{FileItem, Progress as Work, Way},
};
use vc_ui::{input::Cursor, prelude::*};

/// How far the queue is: finished files, all files, and the share of the whole work.
fn far(s: &State) -> (usize, usize, f32) {
    let done = |f: &FileItem| match f.progress {
        Work::Waiting => 0.0,
        Work::Working(x) => x,
        _ => 1.0,
    };
    let n = s.files.len().max(1);
    (s.files.iter().filter(|f| f.progress == Work::Done).count(), s.files.len(), s.files.iter().map(done).sum::<f32>() / n as f32)
}

fn busy(s: &State) -> bool {
    s.files.iter().any(|f| matches!(f.progress, Work::Waiting | Work::Working(_)))
}

fn headline(s: &State) -> String {
    let (done, all, _) = far(s);
    if busy(s) {
        return format!("Converting {}", words::count(all, "file", "files"));
    }
    if done == all { format!("{} converted", words::count(all, "file", "files")) } else { format!("{done} of {all} converted") }
}

/// The queue as an entry above the takes.
pub fn row(ui: &mut Ui, s: &State, on: bool) -> Response {
    let id = ui.id("Converted files");
    let r = ui.response(id);
    let (t, k) = (ui.theme, ui.ease(id.with("on"), on, SNAPPY));
    let hover = ui.ease(id.with("hover"), r.hovered, QUICK);
    let (done, all, x) = far(s);
    let bg = WHITE.alpha(0.055 * hover).lerp(WHITE.alpha(0.115), k);
    let el = El::row().key("Converted files").w_full().h(ROW).radius(18.0).bg(bg).pads([0.0, 12.0, 0.0, 9.0]).gap(11.0).margins([8.0, 0.0, 0.0, 0.0]);
    let el = el.sense(Sense::CLICK).focusable(Takes::Activate).ring(2.0).cursor(Cursor::Pointer).access(Role::Button, "Converted files");
    ui.with(el, |ui| {
        ui.with(El::row().size(54.0, 42.0).radius(13.0).bg(t.accent.alpha(0.13)).centered(), |ui| {
            if busy(s) {
                Progress::new("All files", x).ring(ui, 25.0)
            } else {
                let sign = if done == all { icon::CHECK } else { icon::WARNING };
                ui.add(El::icon(sign, 18.0, if done == all { t.accent } else { t.warn }));
            }
        });
        ui.with(El::col().grow(1.0).gap(2.0), |ui| {
            ui.add(El::text(headline(s), type_::LABEL.weight(620.0)).truncate());
            let line = if busy(s) { format!("{done} of {all} done") } else { "Converted files".into() };
            ui.add(El::text(line, type_::SMALL.tabular()).color(t.soft));
        });
    });
    r
}

pub fn desk(ui: &mut Ui, cx: &mut Cx, at: Rect) {
    let (s, t) = (cx.state, ui.theme);
    let (_, _, x) = far(s);
    let works = busy(s);
    ui.with(El::row().key("head").w_full().h(46.0).gap(10.0), |ui| {
        ui.with(El::col().grow(1.0).gap(1.0), |ui| {
            let title = headline(s);
            ui.add(El::text(title.clone(), TextStyle { size: 22.0, ..type_::TITLE }).access(Role::Heading, title));
            ui.add(El::text(format!("They go to {}", super::desk::folder(cx)), type_::SMALL).color(t.soft).truncate());
        });
        if works {
            if Button::new("Stop all").show(ui).clicked() {
                let open = s.files.iter().filter(|f| matches!(f.progress, Work::Waiting | Work::Working(_)));
                open.for_each(|f| cx.send(Command::CancelFile(f.id)))
            }
        } else {
            if Button::new("Clear the list").kind(Kind::Plain).show(ui).clicked() {
                s.files.iter().for_each(|f| cx.send(Command::ForgetFile(f.id)))
            }
            if let Some(p) = s.files.iter().rev().find_map(|f| f.result.clone())
                && Button::new("Show files").icon(icon::FOLDER).primary().show(ui).clicked()
            {
                cx.act(&AppAction::Reveal(p))
            }
        }
    });
    if let Some(k) = ui.presence(Id::new("files-bar"), works, SMOOTH) {
        ui.with(El::col().key("bar").w_full().h(22.0 * k).opacity(k).pads([12.0, 0.0, 0.0, 0.0]), |ui| Progress::new("Converting", x).show(ui));
    }
    let files = s.files.clone();
    let key = |i: usize| files.get(i).map_or(0, |f| f.id as usize);
    let grid = Grid::list("Files", files.len(), 56.0).gap(6.0).width(at.w).pads([12.0, 1.0, 24.0, 1.0]).fade_edges([12.0, 0.0, 24.0, 0.0]);
    let grid = grid.keys(key).names(|i| files.get(i).map_or_else(String::new, name));
    grid.show(ui, El::row().w_full().grow(1.0), |ui, cell| {
        if let Some(f) = files.get(cell.index) {
            item(ui, cx, cell, f)
        }
    });
}

fn name(f: &FileItem) -> String {
    f.source.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

fn item(ui: &mut Ui, cx: &mut Cx, cell: &Cell, f: &FileItem) {
    let id = cell.response.id;
    let t = ui.theme;
    let color = cx.art.form(&f.sound.voice).map_or(t.accent, |x| x.look.accent.color());
    let inside = cell.response.rect.contains(ui.pointer.unwrap_or(vec2(-1.0, -1.0)));
    let hover = ui.ease(id.with("hover"), inside, QUICK);
    let done = match f.progress {
        Work::Working(x) => x,
        Work::Waiting => 0.0,
        _ => 1.0,
    };
    let done = ui.spring(id.with("done"), done, Motion::new(0.5, 1.0));
    let k = cell.enter.clamp(0.0, 1.0);
    ui.restyle(|el| {
        let el = el.radius(18.0).bg(WHITE.alpha(0.05 + 0.03 * hover)).border(1.0, WHITE.alpha(0.07)).opacity(k).clip().cursor(Cursor::Default);
        el.pads([0.0, 9.0, 0.0, 11.0]).gap(11.0).paint(move |p, r| {
            if done < 0.999 {
                p.with_clip(r, 18.0.into(), [0.0; 4], |p| p.quad(Quad::new(rect(r.x, r.y, r.w * done, r.h), color.alpha(0.17))));
            }
        })
    });
    let chip = cx.art.chip(ui, cx.gfx, &f.sound.voice, 32.0);
    ui.add(chip);
    let voice = words::name_of(cx.state, &f.sound.voice) + if f.way == Way::AsLive { " as live" } else { "" };
    let kind = f.format.extension().to_uppercase();
    let (line, ink) = match &f.progress {
        Work::Waiting => (format!("{voice}, {kind}. Waiting"), t.soft),
        Work::Working(x) => (format!("{voice}, {kind}. {:.0}% done", x * 100.0), t.soft),
        Work::Done => (format!("{voice}, {kind}. Done"), t.soft),
        Work::Failed(why) => (why.clone(), t.warn),
    };
    ui.with(El::col().grow(1.0).gap(1.0), |ui| {
        ui.add(El::text(name(f), type_::LABEL.weight(600.0)).truncate());
        ui.add(El::text(line, type_::SMALL.tabular()).color(ink).truncate());
    });
    if let Work::Failed(why) = &f.progress {
        ui.tooltip(&cell.response, why.clone())
    }
    match &f.progress {
        Work::Waiting | Work::Working(_) => {
            if IconButton::new(icon::CLOSE, "Do not convert this file").size(32.0).plain().show(ui).clicked() {
                cx.send(Command::CancelFile(f.id))
            }
        }
        Work::Done => {
            ui.add(El::icon(icon::CHECK, 16.0, t.good));
            if let Some(p) = &f.result
                && Button::new("Show").height(32.0).show(ui).clicked()
            {
                cx.act(&AppAction::Reveal(p.clone()))
            }
        }
        Work::Failed(_) => {
            if Button::new("Try again").height(32.0).show(ui).clicked() {
                cx.send(Command::RetryFile(f.id))
            }
            if IconButton::new(icon::CLOSE, "Take it off the list").size(32.0).plain().show(ui).clicked() {
                cx.send(Command::ForgetFile(f.id))
            }
        }
    }
}

//! Long grids and lists that only describe what can be seen, and a menu of choices.
use crate::input::{Cursor, NamedKey as K};
use crate::motion::SpringN;
use crate::prelude::*;
use std::collections::HashMap;

/// One visible cell of a [`Grid`], given to the closure that fills it. The cell itself already
/// listens for clicks and the keyboard; use [`Ui::restyle`] to change its look.
pub struct Cell {
    pub index: usize,
    pub w: f32,
    pub h: f32,
    pub response: Response,
    /// The one the arrows are on.
    pub current: bool,
    /// 0 to 1 while a cell that was filtered out comes back, or when the grid first appears.
    pub enter: f32,
}

/// What happened in a [`Grid`].
#[derive(Clone, Copy, Debug, Default)]
pub struct GridEvent {
    /// Clicked, or activated with Space or Enter.
    pub clicked: Option<usize>,
    /// Reached with the arrow keys.
    pub moved: Option<usize>,
    pub cols: usize,
    pub offset: f32,
    pub max: f32,
    pub scroll: Option<Id>,
}

/// Cells in columns. When the number of columns changes, cells glide to their new places.
pub struct Grid<'a> {
    count: usize,
    current: Option<usize>,
    min_w: f32,
    gap: f32,
    height: Box<dyn Fn(f32) -> f32>,
    pads: [f32; 4],
    width: Option<f32>,
    fade: [f32; 4],
    label: &'static str,
    names: Box<dyn Fn(usize) -> String + 'a>,
    keys: Box<dyn Fn(usize) -> usize + 'a>,
}

struct Memory {
    /// Which things were shown, by a hash of their keys, and when that last changed.
    set: u64,
    changed: f64,
    /// Which thing was selected, to bring it into view when that changes.
    held: Option<usize>,
    cells: HashMap<usize, (SpringN<3>, u64)>,
    cols: usize,
    w: f32,
    h: f32,
    seen: u64,
}

impl<'a> Grid<'a> {
    pub fn new(label: &'static str, count: usize) -> Self {
        Self {
            count,
            current: None,
            min_w: 146.0,
            gap: 12.0,
            height: Box::new(|w| w),
            pads: [0.0; 4],
            width: None,
            fade: [0.0; 4],
            label,
            names: Box::new(|i| format!("Item {}", i + 1)),
            keys: Box::new(|i| i),
        }
    }
    /// One column of rows.
    pub fn list(label: &'static str, count: usize, row: f32) -> Self {
        Self::new(label, count).columns(f32::MAX, move |_| row).gap(0.0)
    }
    /// The narrowest a column may get, and the height of a cell for its width.
    pub fn columns(mut self, min_w: f32, height: impl Fn(f32) -> f32 + 'static) -> Self {
        (self.min_w, self.height) = (min_w, Box::new(height));
        self
    }
    pub fn gap(mut self, gap: f32) -> Self {
        self.gap = gap;
        self
    }
    /// Space around the cells, inside the scroll region: top, right, bottom, left.
    pub fn pads(mut self, pads: [f32; 4]) -> Self {
        self.pads = pads;
        self
    }
    /// The selected cell: the one Tab reaches and the view holds on to when columns change.
    pub fn current(mut self, i: Option<usize>) -> Self {
        self.current = i.filter(|i| *i < self.count);
        self
    }
    /// The width to lay out for, if it is known better than from the last frame: pass where an
    /// animated region will end up, and cells start moving there at once.
    pub fn width(mut self, w: f32) -> Self {
        self.width = Some(w);
        self
    }
    pub fn fade_edges(mut self, fade: [f32; 4]) -> Self {
        self.fade = fade;
        self
    }
    /// Names cells for screen readers.
    pub fn names(mut self, f: impl Fn(usize) -> String + 'a) -> Self {
        self.names = Box::new(f);
        self
    }

    /// What the cell at a position stands for. When the order changes or things are filtered,
    /// cells travel with their key.
    pub fn keys(mut self, f: impl Fn(usize) -> usize + 'a) -> Self {
        self.keys = Box::new(f);
        self
    }

    pub fn show(self, ui: &mut Ui, el: El, mut fill: impl FnMut(&mut Ui, &Cell)) -> GridEvent {
        let id = ui.id(self.label);
        let view = ui.rect(id);
        let width = self.width.unwrap_or(if view.w > 0.0 { view.w } else { ui.size.x });
        // A height that is given counts at once: a grid as high as its content never scrolls, also when a row is added.
        let last = if view.h > 0.0 { view.h } else { ui.size.y };
        let view_h = el.style.size.height.into_option().unwrap_or(last);
        if view.w == 0.0 {
            ui.animate()
        }
        let [top, right, bottom, left] = self.pads;
        let room = (width - left - right).max(40.0);
        let cols = (((room + self.gap) / (self.min_w.min(1e6) + self.gap)).floor() as usize).max(1);
        let w = (room - self.gap * (cols - 1) as f32) / cols as f32;
        let h = (self.height)(w);
        let rows = self.count.div_ceil(cols);
        let content = top + rows as f32 * (h + self.gap) - self.gap.min(h) + bottom;
        let (dx, dy) = (w + self.gap, h + self.gap);
        let place =
            |i: usize, cols: usize, dx: f32, dy: f32| (left + (i % cols) as f32 * dx, top + (i / cols) as f32 * dy);

        let mut event = GridEvent { cols, scroll: Some(id), max: (content - view_h).max(0.0), ..Default::default() };
        let current = self.current.unwrap_or(0);
        // The arrows move the selection; the event says where to.
        let cell_id = |i: usize| id.with(("cell", if i < self.count { (self.keys)(i) } else { usize::MAX }));
        for k in ui.keys(cell_id(current)) {
            let page = ((view_h / dy).floor() as usize).max(1) * cols;
            let last = self.count.saturating_sub(1);
            let to = match () {
                _ if k.is(K::ArrowLeft) => current.saturating_sub(1),
                _ if k.is(K::ArrowRight) => (current + 1).min(last),
                _ if k.is(K::ArrowUp) => {
                    if current >= cols {
                        current - cols
                    } else {
                        current
                    }
                }
                _ if k.is(K::ArrowDown) => {
                    if current + cols <= last {
                        current + cols
                    } else {
                        current
                    }
                }
                _ if k.is(K::PageUp) => current.saturating_sub(page),
                _ if k.is(K::PageDown) => (current + page).min(last),
                _ if k.is(K::Home) => 0,
                _ if k.is(K::End) => last,
                _ => continue,
            };
            if to != current {
                event.moved = Some(to);
                ui.set_focus(Some(cell_id(to)));
                mem_held(ui, id, (self.keys)(to));
                let (_, y) = place(to, cols, dx, dy);
                let margin = self.fade[0].max(self.gap) + 8.0;
                ui.scroll(id, |s| {
                    let at = s.target();
                    let to = at.min(y - margin).max(y + h + self.fade[2].max(self.gap) + 8.0 - view_h);
                    if to != at {
                        s.glide_to(to, FLUID)
                    }
                });
            }
        }

        let (dt, frame, calm) = (ui.dt, ui.frame_number(), ui.reduced_motion);
        let set = (0..self.count).fold(self.count as u64, |h, i| crate::text::fnv(h, &(self.keys)(i).to_le_bytes()));
        let now = ui.time;
        let held = self.current.map(|i| (self.keys)(i));
        let new = || Memory { set, changed: now, held: None, cells: HashMap::new(), cols, w: dx, h: dy, seen: 0 };
        let mem_id = id.with("cells");
        let mut mem = ui.state(mem_id, || Some(new()), |_, m| m.take()).unwrap_or_else(new);
        // Seen again after a while: everything is simply where it belongs now.
        let back = mem.seen > 0 && frame - mem.seen > 2;
        if back {
            mem.cells.clear();
            (mem.cols, mem.w, mem.h) = (cols, dx, dy)
        }
        let resized = (mem.cols, mem.w, mem.h) != (cols, dx, dy);
        let old = (mem.cols, mem.w, mem.h);
        if resized && mem.cols != cols {
            // Hold on to the selected cell, or else to the one in the middle: shift everything by
            // as much as that cell moves, so that only the others seem to go anywhere.
            let offset = ui.scroll(id, |s| s.offset());
            let y_old = |i: usize| place(i, old.0, old.1, old.2).1;
            let seen = |i: usize| (offset - h * 0.5..offset + view_h - h * 0.5).contains(&y_old(i));
            let middle =
                (((offset + view_h * 0.4 - top) / old.2).max(0.0) as usize * old.0).min(self.count.saturating_sub(1));
            let anchor = if self.current.is_some() && seen(current) { current } else { middle };
            let want = offset + place(anchor, cols, dx, dy).1 - y_old(anchor);
            let to = want.clamp(0.0, event.max);
            for (s, _) in mem.cells.values_mut() {
                s.x[1] += to - offset;
            }
            ui.scroll(id, |s| {
                s.max = event.max;
                s.jump(to)
            });
            // Cells that were out of sight start from where they would have been.
            let first = ((offset - h) / old.2).max(0.0) as usize * old.0;
            let last = (((offset + view_h + h) / old.2).max(0.0) as usize * old.0 + old.0).min(self.count);
            for i in first..last {
                let (x, y) = place(i, old.0, old.1, old.2);
                let m = FLUID.stagger((i + 3 * (i / cols)) % 8).px();
                let from = [x, y + to - offset, old.1 - self.gap];
                mem.cells.entry((self.keys)(i)).or_insert_with(|| (SpringN::at(from, m), frame));
            }
        }
        (mem.cols, mem.w, mem.h) = (cols, dx, dy);
        if mem.set != set {
            (mem.set, mem.changed) = (set, if back { f64::MIN } else { now });
            // The view goes straight to where it will be, and the cells are moved along by as much:
            // for the eye they start from where they were.
            let offset = ui.scroll(id, |s| s.offset());
            let middle = place(current, cols, dx, dy).1 + h * 0.5 - view_h * 0.5;
            let to = if self.current.is_some() { middle.clamp(0.0, event.max) } else { 0.0 };
            for (s, _) in mem.cells.values_mut() {
                s.x[1] += to - offset;
            }
            ui.scroll(id, |s| {
                s.max = event.max;
                s.jump(to)
            });
            mem.held = held
        }
        let entering = now - mem.changed < 0.05;
        if mem.held != held {
            // Selected from somewhere else, or on the first frame: show where it is.
            let y = place(current, cols, dx, dy).1;
            let (above, below) = (self.fade[0] + 8.0, self.fade[2] + 8.0);
            let first = mem.held.is_none();
            ui.scroll(id, |s| {
                (s.max, s.view) = (event.max, view_h);
                let at = s.target();
                if held.is_some() && (y - at < above || y + h - at > view_h - below) {
                    // What can be seen a little already moves no farther than it must, so that it stays under
                    // the pointer that has just clicked it.
                    let seen = y + h - at > above + h * 0.3 && y - at < view_h - below - h * 0.3;
                    let near = at.min(y - above).max(y + h + below - view_h);
                    let to = if seen { near } else { y + h * 0.5 - view_h * 0.5 };
                    if first { s.jump(to) } else { s.glide_to(to, FLUID) }
                }
            });
            mem.held = held
        }
        let step = mem.seen != frame;
        mem.seen = frame;

        let el = el.key(self.label).fade_edges(self.fade).access(Role::ListBox, self.label);
        let mut moving = false;
        let (_, offset) = ui.scroll_y(el, |ui| {
            ui.add(El::row().key("all").at(0.0, 0.0).size(1.0, content));
            let offset = ui.scroll(id, |s| s.offset());
            let (lo, hi) = (offset - h * 0.35, offset + view_h + h * 0.35);
            let first = (((lo - top) / dy).floor().max(0.0) as usize * cols).min(self.count);
            let last = ((((hi - top) / dy).ceil().max(0.0) as usize) * cols).min(self.count);
            let mut show: Vec<usize> = (first..last).collect();
            // Cells still on their way through, and the selected one, which may have the focus.
            if mem.cells.values().any(|(s, _)| !s.settled()) {
                for i in (0..self.count).filter(|i| *i < first || *i >= last) {
                    let on_its_way = |(s, _): &(SpringN<3>, u64)| !s.settled() && s.x[1] + h > lo && s.x[1] < hi;
                    if mem.cells.get(&(self.keys)(i)).is_some_and(on_its_way) {
                        show.push(i)
                    }
                }
            }
            if self.count > 0 && !(first..last).contains(&current) && !show.contains(&current) {
                show.push(current)
            }
            show.sort_unstable();
            for i in show {
                let (x, y) = place(i, cols, dx, dy);
                let m = FLUID.stagger((i + 3 * (i / cols)) % 8).px();
                let (s, used) = mem.cells.entry((self.keys)(i)).or_insert_with(|| (SpringN::at([x, y, w], m), frame));
                *used = frame;
                s.to = [x, y, w];
                if calm || (resized && old.0 == cols && s.settled()) {
                    s.snap([x, y, w]);
                } else if step {
                    moving |= s.step(dt);
                } else {
                    moving |= !s.settled();
                }
                let [x, y, w] = s.x;
                let h = (self.height)(w);
                let cid = cell_id(i);
                let r = ui.response(cid);
                if r.clicked() {
                    event.clicked = Some(i)
                }
                let is_current = i == current;
                let order = i.saturating_sub(first);
                let m = Motion::new(0.42, 0.86).stagger(order % 24);
                let enter =
                    ui.spring_from(cid.with("enter"), if entering { -0.06 * order as f32 } else { 1.0 }, 1.0, m);
                let el = El::row().at(x, y).size(w, h).sense(Sense::CLICK).cursor(Cursor::Pointer);
                let el = el.access(Role::ListBoxOption, (self.names)(i)).access_with(|n| {
                    n.set_position_in_set(i + 1);
                    n.set_size_of_set(self.count);
                    n.set_selected(self.current == Some(i));
                });
                let el = if is_current { el.focusable(Takes::Arrows).ring(3.0) } else { el };
                let cell = Cell { index: i, w, h, response: r, current: is_current, enter: enter.max(0.0) };
                ui.with_as(cid, el, |ui| fill(ui, &cell));
            }
        });
        if moving {
            ui.animate()
        }
        mem.cells.retain(|_, c| frame - c.1 < 2);
        ui.state(mem_id, || None, |_, m| *m = Some(mem));
        event.offset = offset;
        event
    }
}

/// The arrows bring the cell into view themselves; do not centre it as well.
fn mem_held(ui: &mut Ui, grid: Id, key: usize) {
    ui.state(
        grid.with("cells"),
        || None,
        |_, m: &mut Option<Memory>| {
            if let Some(m) = m {
                m.held = Some(key)
            }
        },
    );
}

/// A button that opens a menu to choose one of several things.
pub struct Dropdown<'a> {
    label: &'static str,
    options: &'a [String],
}

impl<'a> Dropdown<'a> {
    pub fn new(label: &'static str, options: &'a [String]) -> Self {
        Self { label, options }
    }
    /// Returns true when the choice changed.
    pub fn show(self, ui: &mut Ui, value: &mut usize) -> bool {
        struct Open {
            open: bool,
            lit: usize,
        }
        let id = ui.id(self.label);
        let r = ui.response(id);
        let before = *value;
        let last = self.options.len().saturating_sub(1);
        let (mut open, mut lit) = ui.state(id, || Open { open: false, lit: 0 }, |_, s| (s.open, s.lit));
        let keys = ui.keys(id);
        if r.clicked() {
            open = !open;
            if open {
                lit = *value
            } else if !keys.is_empty() {
                *value = lit
            }
        }
        for k in keys {
            let to = match () {
                _ if k.is(K::ArrowDown) => (lit + 1).min(last),
                _ if k.is(K::ArrowUp) => lit.saturating_sub(1),
                _ if k.is(K::Home) => 0,
                _ if k.is(K::End) => last,
                _ => continue,
            };
            if open { lit = to } else { (open, lit) = (true, *value) }
        }
        let hover = ui.ease(id.with("hover"), r.hovered || open, QUICK);
        let turn = ui.ease(id.with("turn"), open, SNAPPY);
        let t = ui.theme;
        let current = self.options.get(*value).cloned().unwrap_or_default();
        let el =
            El::row().key(self.label).w_full().h(38.0).radius(19.0).pads([0.0, 12.0, 0.0, 16.0]).gap(8.0).between();
        let el = el.bg(ui.lift(hover)).edge(WHITE.alpha(0.12), WHITE.alpha(0.03)).cursor(Cursor::Pointer);
        let el = el.sense(Sense::CLICK).focusable(Takes::Arrows).ring(3.0);
        ui.with(
            el.access(Role::ComboBox, self.label).access_with(|n| {
                n.set_value(current.as_str());
                n.set_expanded(open);
            }),
            |ui| {
                ui.add(El::text(current, type_::LABEL).truncate());
                ui.add(El::icon(icon::CHEVRON_DOWN, 16.0, t.soft).rotate(turn * std::f32::consts::PI));
            },
        );
        let row = 34.0;
        let popup = Popover::new(self.label, r.rect).width(r.rect.w).height(self.options.len() as f32 * row + 12.0);
        popup.show(ui, &mut open, |ui, close| {
            let menu = El::col().pad(6.0).w_full().access(Role::ListBox, self.label);
            let slide = ui.spring(id.with("lit"), lit as f32, Motion::new(0.18, 0.9));
            let menu = menu.paint(move |p, r| {
                let at = rect(r.x + 6.0, r.y + 6.0 + slide * row, r.w - 12.0, row);
                p.quad(Quad::new(at, WHITE.alpha(0.13)).radius(11.0));
            });
            ui.with(menu, |ui| {
                for (i, option) in self.options.iter().enumerate() {
                    let rid = ui.id(i);
                    let r = ui.response(rid);
                    if r.hovered {
                        lit = i
                    }
                    if r.clicked() {
                        *value = i;
                        *close = true;
                    }
                    let el = El::row().key(i).h(row).w_full().pad_xy(11.0, 0.0).between().sense(Sense::CLICK);
                    let el = el.cursor(Cursor::Pointer).access(Role::ListBoxOption, option.as_str());
                    ui.with(el, |ui| {
                        ui.add(El::text(option.clone(), type_::LABEL).truncate());
                        if i == *value {
                            ui.add(El::icon(icon::CHECK, 15.0, t.accent));
                        }
                    });
                }
            });
        });
        ui.state(id, || Open { open: false, lit: 0 }, |_, s| (s.open, s.lit) = (open, lit));
        *value != before
    }
}

//! One line of editable text: selection, words, clipboard, undo, and input methods for languages
//! that compose their characters.
use crate::input::{Cursor, KeyPress, NamedKey as K};
use crate::prelude::*;
use crate::{
    icon::Icon,
    text::{editor, runs},
    ui::WindowCommand,
};
use accesskit::{Action, ActionData};
use parley::PlainEditor;

pub struct TextField {
    label: &'static str,
    placeholder: &'static str,
    icon: Option<Icon>,
    clear: bool,
    shortcut: Option<&'static str>,
}

struct Edit {
    editor: PlainEditor<()>,
    undo: Vec<String>,
    redo: Vec<String>,
    scroll: f32,
    edited: f64,
    /// When the caret last moved, so that it shows while typing.
    touched: f64,
    /// The app's value as of the last frame, to notice when the app changes it.
    seen: String,
    clicks: (f64, u32),
}

const STYLE: TextStyle = TextStyle::new(14.0).weight(480.0).line_height(1.3);

impl TextField {
    pub fn new(label: &'static str) -> Self {
        Self { label, placeholder: "", icon: None, clear: false, shortcut: None }
    }
    /// With a magnifier and a button that empties it.
    pub fn search(label: &'static str) -> Self {
        Self { label, placeholder: label, icon: Some(icon::SEARCH), clear: true, shortcut: None }
    }
    pub fn placeholder(mut self, s: &'static str) -> Self {
        self.placeholder = s;
        self
    }
    /// A key hint shown while the field is empty and unused. The app handles the key.
    pub fn hint(mut self, s: &'static str) -> Self {
        self.shortcut = Some(s);
        self
    }
    /// The id to pass to [`Ui::set_focus`] from the same parent.
    pub fn id(ui: &Ui, label: &'static str) -> Id {
        ui.id(label)
    }

    /// Returns true when the text changed.
    pub fn show(self, ui: &mut Ui, value: &mut String) -> bool {
        let id = ui.id(self.label);
        let r = ui.response(id);
        let signal = ui.take_signal(id).unwrap_or_default();
        let (now, mods, pointer) = (ui.time, ui.mods, ui.pointer);
        let lead = if self.icon.is_some() { 38.0 } else { 15.0 };
        let view = (r.rect.w - lead - 34.0).max(20.0);
        let new = || Edit {
            editor: editor(&STYLE),
            undo: Vec::new(),
            redo: Vec::new(),
            scroll: 0.0,
            edited: now,
            touched: now,
            seen: String::new(),
            clicks: (-1.0, 0),
        };
        let mut commands = Vec::new();
        let mut leave = false;
        let mut text = ui.text.take().unwrap_or_default();
        let (changed, line, caret, selection, area, preedit) = ui.state(id, new, |_, e: &mut Edit| {
            if e.seen != *value {
                e.editor.set_text(value);
                e.seen.clone_from(value);
            }
            let start = e.editor.text().to_string();
            let origin = r.rect.x + lead - e.scroll;
            let shift = mods.shift;
            text.edit(&mut e.editor, |d| {
                if signal.blurred {
                    d.finish_compose();
                    d.collapse_selection();
                }
                if let Some(p) = pointer {
                    let x = p.x - origin;
                    if signal.pressed {
                        let n = if now - e.clicks.0 < 0.4 { e.clicks.1 % 3 + 1 } else { 1 };
                        e.clicks = (now, n);
                        match n {
                            1 if shift => d.shift_click_extension(x, 4.0),
                            1 => d.move_to_point(x, 4.0),
                            2 => d.select_word_at_point(x, 4.0),
                            _ => d.select_all(),
                        }
                        e.touched = now;
                    } else if r.pressed && signal.drag != Vec2::ZERO {
                        d.extend_selection_to_point(x, 4.0);
                        e.touched = now;
                    }
                }
            });
            for (action, data) in signal.access {
                if let (Action::SetValue | Action::ReplaceSelectedText, Some(ActionData::Value(v))) = (action, data) {
                    text.edit(&mut e.editor, |d| {
                        if action == Action::SetValue {
                            d.select_all()
                        }
                        d.insert_or_replace_selection(&v)
                    });
                }
            }
            for k in &signal.keys {
                e.touched = now;
                e.key(k, &mut text, &mut commands, &mut leave);
            }
            for s in &signal.commits {
                e.touched = now;
                let s: String = s.chars().filter(|c| !c.is_control()).collect();
                text.edit(&mut e.editor, |d| {
                    d.clear_compose();
                    d.insert_or_replace_selection(&s)
                });
            }
            if let Some((s, cursor)) = &signal.preedit {
                e.touched = now;
                text.edit(&mut e.editor, |d| if s.is_empty() { d.clear_compose() } else { d.set_compose(s, *cursor) });
            }
            let after = e.editor.text().to_string();
            let changed = after != start;
            if changed {
                if !signal.keys.iter().any(|k| k.is_char('z') && k.mods.command()) {
                    // Runs of typing undo together: a new step starts at a pause or a word end.
                    if e.undo.is_empty() || now - e.edited > 0.8 || start.ends_with(' ') {
                        e.undo.push(start);
                    }
                    e.redo.clear();
                    e.edited = now;
                }
                e.seen.clone_from(&after);
                *value = after;
            }
            let preedit = e.editor.raw_compose().clone();
            let (line, width) = text.edit(&mut e.editor, |d| {
                let l = d.layout();
                (runs(l), l.full_width())
            });
            let caret = e.editor.cursor_geometry(1.5).map(|b| b.x0 as f32);
            if let Some(c) = caret {
                e.scroll = e.scroll.clamp(c - view + 2.0, c.max(0.0)).min((width + 3.0 - view).max(0.0)).max(0.0);
            }
            let selection: Vec<(f32, f32)> =
                e.editor.selection_geometry().iter().map(|(b, _)| (b.x0 as f32, b.x1 as f32)).collect();
            let a = e.editor.ime_cursor_area();
            (changed, (line, e.scroll, e.touched), caret, selection, (a.x0 as f32, a.x1 as f32), preedit)
        });
        let (line, scroll_to, touched) = line;
        // Text still being composed is underlined; it starts where the finished text before it ends.
        let under = preedit.map(|range| {
            let before = value.get(..range.start).unwrap_or(value);
            (text.layout(before, &STYLE, None).size.x, caret.unwrap_or(area.1))
        });
        ui.text = Some(text);
        for c in commands {
            ui.command(c)
        }
        if leave {
            ui.set_focus(None)
        }

        let focus = ui.ease(id.with("focus"), r.focused, SNAPPY);
        let hover = ui.ease(id.with("hover"), r.hovered, QUICK);
        let scroll = ui.spring(id.with("scroll"), scroll_to, Motion::new(0.16, 1.0).px());
        let caret_x = caret.map(|c| ui.spring(id.with("caret"), c, Motion::new(0.09, 1.0).px()));
        // Solid while typing, then a slow blink that gives up so an idle window stays idle.
        let since = now - touched;
        let lit = since < 0.5 || since > 12.0 || (since * 1.0).fract() < 0.55;
        if r.focused {
            ui.ime = Some(rect(r.rect.x + lead - scroll + area.0, r.rect.y, area.1 - area.0, r.rect.h));
            if since <= 12.0 {
                ui.wake_in(if since < 0.5 {
                    0.5 - since
                } else {
                    0.05 + (1.0 - since.fract()).min((0.55 - since.fract()).abs())
                })
            }
        }
        let t = ui.theme;
        let empty = value.is_empty() && under.is_none();
        let gone = ui.ease(id.with("empty"), empty, QUICK);
        let el = El::row().key(self.label).w_full().h(38.0).radius(19.0).bg(t.well.lerp(BLACK.alpha(0.42), focus));
        let el = el.border(1.0, WHITE.alpha(0.07 + 0.06 * hover).lerp(t.accent.alpha(0.85), focus));
        let el = el.shadow(Shadow::new(t.accent.alpha(0.22 * focus), 10.0, 0.0));
        let el = el.sense(Sense::CLICK.and(Sense::DRAG)).focusable(Takes::Text).ring(-1.0).cursor(Cursor::Text);
        let el = el.access(Role::TextInput, self.label).access_with(|n| {
            n.set_value(value.as_str());
            n.add_action(Action::SetValue);
            if !self.placeholder.is_empty() {
                n.set_placeholder(self.placeholder);
            }
        });
        let (icon, placeholder, focused) = (self.icon, self.placeholder, r.focused);
        let el = el.paint(move |p, r| {
            if let Some(icon) = icon {
                let at = vec2(r.x + 20.0, r.center().y);
                p.icon(icon, at, 16.0, 2.1, t.soft.lerp(t.accent, focus));
            }
            let height = STYLE.size * STYLE.line_height;
            let (x, y) = (r.x + lead, r.center().y - height * 0.5);
            let inner = rect(x - 1.0, r.y, r.w - lead - 33.0, r.h);
            p.with_clip(inner, 0.0.into(), [0.0, 10.0, 0.0, if scroll > 1.0 { 10.0 } else { 0.0 }], |p| {
                // Never below what is being typed.
                if gone > 0.01 && empty {
                    let slide = (1.0 - gone) * 8.0;
                    p.with_opacity(gone, |p| {
                        p.text(placeholder, &STYLE, vec2(x + slide, y), t.faint.fade(1.25));
                    });
                }
                let x = x - scroll;
                for (a, b) in &selection {
                    p.quad(Quad::new(rect(x + a, y - 1.0, b - a, height + 2.0), t.accent.alpha(0.35)).radius(4.0));
                }
                p.glyph_runs(&line, vec2(x, y), t.text.into(), inner);
                if let Some((a, b)) = under {
                    p.quad(Quad::new(rect(x + a, y + height, b - a, 1.5), t.accent));
                }
                if let (true, true, Some(c)) = (focused, lit, caret_x) {
                    p.quad(Quad::new(rect(x + c - 0.5, y - 0.5, 2.0, height + 1.0), t.accent).radius(1.0));
                }
            });
        });
        let mut cleared = false;
        ui.with(el, |ui| {
            let full = 1.0 - gone;
            if self.clear && full > 0.01 {
                let pin = El::row()
                    .key("clear-at")
                    .pin([Some(5.0), Some(5.0), None, None])
                    .opacity(full)
                    .scale(0.6 + 0.4 * full);
                ui.with(pin, |ui| {
                    cleared = IconButton::new(icon::CLOSE, "Clear").size(26.0).plain().show(ui).clicked()
                });
            }
            if let Some(hint) = self.shortcut.filter(|_| r.rect.w > 190.0) {
                let k = gone * (1.0 - focus);
                let el =
                    El::row().key("hint").pin([Some(8.0), Some(9.0), None, None]).h(20.0).pad_xy(7.0, 0.0).radius(6.0);
                ui.with(el.centered().bg(WHITE.alpha(0.08)).opacity(k), |ui| {
                    ui.add(El::text(hint, type_::SMALL.weight(560.0)).color(t.soft))
                });
            }
        });
        if cleared {
            value.clear();
            ui.set_focus(Some(id));
        }
        changed || cleared
    }
}

impl Edit {
    fn key(
        &mut self,
        k: &KeyPress,
        text: &mut crate::text::TextSystem,
        out: &mut Vec<WindowCommand>,
        leave: &mut bool,
    ) {
        let (shift, word, cmd) = (k.mods.shift, k.mods.word(), k.mods.command());
        let mac = cfg!(target_os = "macos");
        if cmd && k.is_char('z') {
            let (from, to) = if shift { (&mut self.redo, &mut self.undo) } else { (&mut self.undo, &mut self.redo) };
            if let Some(s) = from.pop() {
                to.push(self.editor.text().to_string());
                text.edit(&mut self.editor, |d| {
                    d.select_all();
                    if s.is_empty() {
                        d.delete_selection()
                    } else {
                        d.insert_or_replace_selection(&s)
                    }
                    d.move_to_text_end();
                });
            }
            return;
        }
        if cmd && (k.is_char('c') || k.is_char('x')) {
            if let Some(s) = self.editor.selected_text() {
                out.push(WindowCommand::Copy(s.to_string()));
                if k.is_char('x') {
                    text.edit(&mut self.editor, |d| d.delete_selection());
                }
            }
            return;
        }
        if cmd && k.is_char('v') {
            return out.push(WindowCommand::Paste);
        }
        let line = mac && cmd;
        text.edit(&mut self.editor, |d| match () {
            _ if cmd && k.is_char('a') => d.select_all(),
            _ if k.is(K::ArrowLeft) => match (shift, word, line) {
                (true, _, true) => d.select_to_line_start(),
                (false, _, true) => d.move_to_line_start(),
                (true, true, _) => d.select_word_left(),
                (false, true, _) => d.move_word_left(),
                (true, false, _) => d.select_left(),
                (false, false, _) => d.move_left(),
            },
            _ if k.is(K::ArrowRight) => match (shift, word, line) {
                (true, _, true) => d.select_to_line_end(),
                (false, _, true) => d.move_to_line_end(),
                (true, true, _) => d.select_word_right(),
                (false, true, _) => d.move_word_right(),
                (true, false, _) => d.select_right(),
                (false, false, _) => d.move_right(),
            },
            _ if k.is(K::Home) || k.is(K::ArrowUp) => {
                if shift {
                    d.select_to_line_start()
                } else {
                    d.move_to_line_start()
                }
            }
            _ if k.is(K::End) || k.is(K::ArrowDown) => {
                if shift {
                    d.select_to_line_end()
                } else {
                    d.move_to_line_end()
                }
            }
            _ if k.is(K::Backspace) && line => {
                d.select_to_line_start();
                d.delete_selection()
            }
            _ if k.is(K::Backspace) && word => d.backdelete_word(),
            _ if k.is(K::Backspace) => d.backdelete(),
            _ if k.is(K::Delete) && word => d.delete_word(),
            _ if k.is(K::Delete) => d.delete(),
            _ if k.is(K::Enter) => *leave = true,
            _ => {
                if let Some(s) = k.text.as_ref().filter(|s| !cmd && !s.chars().any(char::is_control)) {
                    d.insert_or_replace_selection(s)
                }
            }
        });
    }
}

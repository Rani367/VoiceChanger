//! Shortcuts: how they are written on each system, and a field that records one.
use crate::input::{Cursor, Key, KeyCode, KeyPress, Mods, NamedKey};
use crate::prelude::*;
use std::borrow::Cow;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Shortcut {
    pub mods: Mods,
    pub code: KeyCode,
}

impl Shortcut {
    /// One label per key cap, in the order each system writes them.
    pub fn caps(&self) -> Vec<String> {
        let mac = cfg!(target_os = "macos");
        let mut out = mod_caps(self.mods, mac);
        out.push(code_cap(self.code));
        out
    }
}

fn mod_caps(m: Mods, mac: bool) -> Vec<String> {
    let names = if mac {
        [(m.ctrl, "Control"), (m.alt, "Option"), (m.shift, "Shift"), (m.logo, "Command")]
    } else {
        [(m.ctrl, "Ctrl"), (m.alt, "Alt"), (m.shift, "Shift"), (m.logo, "Win")]
    };
    names.into_iter().filter(|n| n.0).map(|n| n.1.to_string()).collect()
}

fn code_cap(code: KeyCode) -> String {
    let s = format!("{code:?}");
    let s = s.strip_prefix("Key").or(s.strip_prefix("Digit")).or(s.strip_prefix("Arrow")).unwrap_or(&s);
    match s {
        "Backquote" => "`",
        "Minus" => "-",
        "Equal" => "=",
        "BracketLeft" => "[",
        "BracketRight" => "]",
        "Backslash" => "\\",
        "Semicolon" => ";",
        "Quote" => "'",
        "Comma" => ",",
        "Period" => ".",
        "Slash" => "/",
        s => s,
    }
    .to_string()
}

struct Recording(bool);

/// Shows a shortcut and records a new one when clicked. Escape gives up, Backspace removes it.
pub struct KeyCapture {
    label: Cow<'static, str>,
}

impl KeyCapture {
    pub fn new(label: impl Into<Cow<'static, str>>) -> Self {
        Self { label: label.into() }
    }
    /// Whether it waits for keys now. Ask from the same parent.
    pub fn waits(ui: &mut Ui, label: &str) -> bool {
        let id = ui.id(label);
        ui.state(id, || Recording(false), |_, s| s.0)
    }
    /// Returns true when the shortcut changed.
    pub fn show(self, ui: &mut Ui, value: &mut Option<Shortcut>) -> bool {
        let id = ui.id(&*self.label);
        let r = ui.response(id);
        let mut on = ui.state(id, || Recording(false), |_, s| s.0);
        let mut changed = false;
        let keys = ui.keys(id);
        if on {
            for k in &keys {
                let bare = k.mods.none();
                if bare && k.is(NamedKey::Escape) {
                    on = false
                } else if bare && (k.is(NamedKey::Backspace) || k.is(NamedKey::Delete)) {
                    (*value, on, changed) = (None, false, true)
                } else if let Some(code) = k.code.filter(|_| !is_modifier(k)) {
                    // A plain letter would fire while typing, so ask for a modifier or an F key.
                    let alone = !(k.mods.ctrl || k.mods.alt || k.mods.logo) && !format!("{code:?}").starts_with('F');
                    if !alone {
                        (*value, on, changed) = (Some(Shortcut { mods: k.mods, code }), false, true)
                    }
                }
            }
            on &= r.focused;
        } else {
            on = r.clicked() || keys.iter().any(|k| k.is(NamedKey::Enter) || k.is(NamedKey::Space));
        }
        ui.state(id, || Recording(false), |_, s| s.0 = on);

        let glow = ui.ease(id.with("on"), on, SNAPPY);
        let hover = ui.ease(id.with("hover"), r.hovered, QUICK);
        if on {
            ui.animate()
        }
        let pulse = 0.5 + 0.5 * (ui.time as f32 * 5.0).sin();
        let t = ui.theme;
        let mods = ui.mods;
        let caps = match (on, *value) {
            (true, _) => mod_caps(mods, cfg!(target_os = "macos")),
            (false, Some(s)) => s.caps(),
            (false, None) => Vec::new(),
        };
        let el = El::row().key(&*self.label).w_full().between();
        let el = el.access(
            Role::Button,
            format!("{}: {}", self.label, if caps.is_empty() { "none".into() } else { caps.join(" ") }),
        );
        let el =
            el.sense(Sense::CLICK).focusable(if on { Takes::All } else { Takes::Activate }).cursor(Cursor::Pointer);
        ui.with(el.ring(5.0).radius(12.0), |ui| {
            ui.add(El::text(self.label.clone(), type_::LABEL));
            let well = El::row().h(34.0).pad_xy(5.0, 0.0).gap(4.0).radius(11.0).min_w(96.0).centered();
            let well = well.bg(t.well.lerp(t.accent.alpha(0.16), glow));
            let line = WHITE.alpha(0.06 + 0.08 * hover).lerp(t.accent.alpha(0.55 + 0.45 * pulse), glow);
            ui.with(well.border(1.0, line), |ui| {
                if caps.is_empty() {
                    let s = if on { "Press keys" } else { "Not set" };
                    let c = if on { t.accent } else { t.soft };
                    ui.add(El::text(s, type_::SMALL.weight(560.0)).color(c).margins([0.0, 7.0, 0.0, 7.0]));
                }
                for (i, cap) in caps.into_iter().enumerate() {
                    let pop = ui.id(("cap", i)).with(&*cap);
                    let k = ui.spring_from(pop, 0.0, 1.0, BOUNCY);
                    let el = El::row().key(("cap", i)).h(24.0).min_w(24.0).pad_xy(7.0, 0.0).centered().radius(7.0);
                    let el = el
                        .bg(WHITE.alpha(0.15))
                        .edge(WHITE.alpha(0.25), WHITE.alpha(0.05));
                    let el = el.shadow(Shadow::new(BLACK.alpha(0.35), 1.5, 1.5)).scale(0.8 + 0.2 * k);
                    ui.with(el, |ui| ui.add(El::text(cap, type_::SMALL.weight(620.0))));
                }
            });
        });
        changed
    }
}

fn is_modifier(k: &KeyPress) -> bool {
    use NamedKey as N;
    matches!(
        k.key,
        Key::Named(N::Shift | N::Control | N::Alt | N::AltGraph | N::Super | N::Meta | N::Hyper | N::Fn | N::CapsLock)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_read_like_the_system_writes_them() {
        let m = Mods { ctrl: true, alt: true, ..Default::default() };
        assert_eq!(mod_caps(m, true), ["Control", "Option"]);
        assert_eq!(mod_caps(m, false), ["Ctrl", "Alt"]);
        assert_eq!(code_cap(KeyCode::KeyV), "V");
        assert_eq!(code_cap(KeyCode::Digit1), "1");
        assert_eq!(code_cap(KeyCode::F13), "F13");
    }
}

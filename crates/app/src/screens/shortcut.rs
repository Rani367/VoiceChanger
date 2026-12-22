//! One shortcut that works in every app: shows it, records a new one, and says at once when the keys
//! belong to something else. Used by the settings and by every pad of the soundboard.

use super::Cx;
use crate::words;
use vc_core::{
    Command, State,
    keys::{Binding, Chord, HotAction, HotMode, KeyProblem},
};
use vc_ui::{
    input::{KeyCode, Mods},
    prelude::*,
};

const MAC: bool = cfg!(target_os = "macos");

/// Keys that were pressed for something but cannot have it yet.
#[derive(Clone, Debug, PartialEq)]
struct Clash {
    action: HotAction,
    chord: Chord,
    problem: KeyProblem,
}

#[derive(Default)]
pub struct Shortcuts {
    clash: Option<Clash>,
}

/// Every key that people use for shortcuts, to find it by its name.
const KEYS: &[KeyCode] = {
    use KeyCode::*;
    &[
        KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM, KeyN, KeyO, KeyP, KeyQ, KeyR, KeyS, KeyT, KeyU, KeyV, KeyW, KeyX, KeyY, KeyZ, Digit0, Digit1, Digit2, Digit3, Digit4,
        Digit5, Digit6, Digit7, Digit8, Digit9, F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12, F13, F14, F15, F16, F17, F18, F19, F20, F21, F22, F23, F24, ArrowUp, ArrowDown, ArrowLeft, ArrowRight,
        Space, Enter, Tab, Escape, Backspace, Delete, Insert, Home, End, PageUp, PageDown, Minus, Equal, BracketLeft, BracketRight, Backslash, Semicolon, Quote, Backquote, Comma, Period, Slash,
        IntlBackslash, Numpad0, Numpad1, Numpad2, Numpad3, Numpad4, Numpad5, Numpad6, Numpad7, Numpad8, Numpad9, NumpadAdd, NumpadSubtract, NumpadMultiply, NumpadDivide, NumpadDecimal, NumpadEnter,
    ]
};

fn shown(c: &Chord) -> Option<Shortcut> {
    let code = *KEYS.iter().find(|k| format!("{k:?}") == c.key)?;
    Some(Shortcut { mods: Mods { shift: c.shift, ctrl: c.ctrl, alt: c.alt, logo: c.meta }, code })
}

/// One label for every key, as people read them on their keyboard.
pub fn caps(c: &Chord) -> Vec<String> {
    shown(c).map_or_else(|| vec![c.label(MAC)], |s| s.caps())
}

fn chord(s: Shortcut) -> Chord {
    let m = s.mods;
    Chord { ctrl: m.ctrl, alt: m.alt, shift: m.shift, meta: m.logo, key: format!("{:?}", s.code) }
}

/// What a shortcut does, as its row is called.
pub fn name(s: &State, a: HotAction) -> String {
    match a {
        HotAction::Power => "Start or stop the voice".into(),
        HotAction::Mute => "Mute".into(),
        HotAction::HearMyself => "Hear myself".into(),
        HotAction::SpeakAsMe => "Speak as me".into(),
        HotAction::StopSounds => "Stop all sounds".into(),
        HotAction::SaveLast30 => "Save the last 30 seconds".into(),
        HotAction::Favourite(n) => match s.library.favourites.get((n as usize).wrapping_sub(1)) {
            Some(v) => words::name_of(s, v),
            None => format!("Favourite {n}"),
        },
        HotAction::Pad(id) => s.board.pads.iter().find(|p| p.id == id).map_or("A sound".into(), |p| p.name.clone()),
        HotAction::Preset(id) => s.presets.iter().find(|p| p.id == id).map_or("A preset".into(), |p| p.name.clone()),
    }
}

/// Why the keys cannot be used, in one sentence.
pub fn problem(s: &State, c: &Chord, p: &KeyProblem) -> String {
    let keys = caps(c).join(" ");
    match p {
        KeyProblem::TakenBy(a) => format!("{keys} is for \"{}\" now.", name(s, *a)),
        KeyProblem::Reserved(why) => format!("{keys} means \"{why}\" everywhere. Press other keys."),
        KeyProblem::NeedsModifier => format!("{keys} alone is needed for typing. Press more keys together."),
    }
}

impl Shortcuts {
    /// `label` names the row. The control beside it can be reached with Tab.
    pub fn row(&mut self, ui: &mut Ui, cx: &mut Cx, action: HotAction, label: impl Into<std::borrow::Cow<'static, str>>) {
        let label = label.into();
        let s = cx.state;
        let now = s.hotkeys.bindings.iter().find(|b| b.action == action).cloned();
        let t = ui.theme;
        ui.with(El::col().key(&*label).w_full().gap(5.0), |ui| {
            let mut value = now.as_ref().and_then(|b| shown(&b.chord));
            let was = value;
            let changed = KeyCapture::new(label.clone()).show(ui, &mut value);
            cx.capturing |= KeyCapture::waits(ui, &label);
            if changed && value != was {
                self.clash = None;
                match value.map(chord) {
                    None => cx.send(Command::Unbind(action)),
                    Some(chord) => match s.hotkeys.check(&chord, action, MAC) {
                        Ok(()) => bind(cx, chord, action, now.as_ref()),
                        Err(problem) => self.clash = Some(Clash { action, chord, problem }),
                    },
                }
            }
            let clash = self.clash.clone().filter(|c| c.action == action);
            let refused = now.as_ref().is_some_and(|b| cx.seen.refused.iter().any(|r| r.chord == b.chord));
            let line = match &clash {
                Some(c) => Some(problem(s, &c.chord, &c.problem)),
                None if refused => Some("Another program has these keys, so they do nothing here. Press other ones.".into()),
                None => None,
            };
            let Some(k) = ui.presence(ui.id("line"), line.is_some(), SNAPPY) else { return };
            let Some(line) = line else { return };
            ui.with(El::row().key("problem").w_full().gap(8.0).opacity(k).items(AlignItems::CENTER), |ui| {
                ui.add(El::icon(icon::WARNING, 14.0, t.warn));
                ui.add(El::text(line.clone(), type_::SMALL.wrap()).color(t.warn).grow(1.0).access(Role::Alert, line));
                let Some(c) = clash else { return };
                if let KeyProblem::TakenBy(other) = c.problem
                    && Button::new("Use them here").height(28.0).show(ui).clicked()
                {
                    cx.send(Command::Unbind(other));
                    bind(cx, c.chord, action, now.as_ref());
                    self.clash = None
                }
                if IconButton::new(icon::CLOSE, "Leave it as it was").size(28.0).plain().show(ui).clicked() {
                    self.clash = None
                }
            });
        });
    }

    /// Whether the keys switch something, or only work while they are down.
    pub fn mode(&mut self, ui: &mut Ui, cx: &mut Cx, action: HotAction, label: &'static str, options: &[&'static str; 2]) {
        let Some(b) = cx.state.hotkeys.bindings.iter().find(|b| b.action == action) else { return };
        let mut i = (b.mode == HotMode::Hold) as usize;
        if Segmented::new(label, options).show(ui, &mut i) {
            cx.send(Command::Bind(Binding { mode: if i == 1 { HotMode::Hold } else { HotMode::Press }, ..b.clone() }))
        }
    }
}

fn bind(cx: &Cx, chord: Chord, action: HotAction, before: Option<&Binding>) {
    // Speaking as oneself by accident would be the worst that can happen: it starts as "hold".
    let usual = if action == HotAction::SpeakAsMe { HotMode::Hold } else { HotMode::Press };
    cx.send(Command::Bind(Binding { chord, action, mode: before.map_or(usual, |b| b.mode) }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use vc_core::keys::Hotkeys;

    #[test]
    fn every_suggested_key_can_be_shown() {
        for mac in [true, false] {
            for b in Hotkeys::suggested(mac).bindings {
                let s = shown(&b.chord).unwrap_or_else(|| panic!("{}", b.chord));
                assert_eq!(chord(s), b.chord);
            }
        }
        assert_eq!(shown(&Chord::parse("Ctrl+Hyperspace").unwrap()), None);
    }

    #[test]
    fn problems_are_sentences() {
        let (s, c) = (State::default(), Chord::parse("Ctrl+Alt+KeyV").unwrap());
        for p in [KeyProblem::TakenBy(HotAction::Mute), KeyProblem::TakenBy(HotAction::Favourite(3)), KeyProblem::Reserved("quit"), KeyProblem::NeedsModifier] {
            let line = problem(&s, &c, &p);
            assert!(line.ends_with('.') && line.len() < 90 && !line.contains(['!', '\u{2014}']), "{line}");
        }
    }
}

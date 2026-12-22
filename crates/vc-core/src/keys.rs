//! Global shortcuts as data: which keys do what, and which choices collide. The app registers them
//! with the system and reports presses.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

/// A key with modifiers. `key` is the physical key's W3C code, for example `KeyV` or `F5`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Chord {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Command on macOS, the Windows key on Windows.
    pub meta: bool,
    pub key: String,
}

impl Chord {
    /// Reads `Ctrl+Alt+KeyV`.
    pub fn parse(s: &str) -> Option<Self> {
        let mut c = Self { ctrl: false, alt: false, shift: false, meta: false, key: String::new() };
        for part in s.split('+') {
            match part {
                "Ctrl" => c.ctrl = true,
                "Alt" => c.alt = true,
                "Shift" => c.shift = true,
                "Meta" => c.meta = true,
                key if c.key.is_empty() && !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric()) => c.key = key.into(),
                _ => return None,
            }
        }
        (!c.key.is_empty()).then_some(c)
    }

    /// As the user knows it: `⌃⌥V` on a Mac, `Ctrl+Alt+V` elsewhere.
    pub fn label(&self, mac: bool) -> String {
        let key = self.key.strip_prefix("Key").or(self.key.strip_prefix("Digit")).unwrap_or(&self.key);
        let names = if mac { ["⌃", "⌥", "⇧", "⌘"] } else { ["Ctrl+", "Alt+", "Shift+", "Win+"] };
        let mods: String = [self.ctrl, self.alt, self.shift, self.meta].into_iter().zip(names).filter(|m| m.0).map(|m| m.1).collect();
        mods + key
    }
}

impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (on, name) in [(self.ctrl, "Ctrl+"), (self.alt, "Alt+"), (self.shift, "Shift+"), (self.meta, "Meta+")] {
            f.write_str(if on { name } else { "" })?;
        }
        f.write_str(&self.key)
    }
}

impl Serialize for Chord {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}
impl<'de> Deserialize<'de> for Chord {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Self::parse(&s).ok_or_else(|| serde::de::Error::custom(format!("not a shortcut: {s}")))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HotAction {
    Power,
    Mute,
    HearMyself,
    SpeakAsMe,
    StopSounds,
    SaveLast30,
    /// Counted from 1.
    Favourite(u8),
    Pad(u32),
    Preset(u32),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum HotMode {
    /// Every press switches.
    #[default]
    Press,
    /// On while the key is down.
    Hold,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Binding {
    pub chord: Chord,
    pub action: HotAction,
    #[serde(default)]
    pub mode: HotMode,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hotkeys {
    /// Off until the user agrees: global shortcuts take keys away from other apps.
    pub enabled: bool,
    pub bindings: Vec<Binding>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyProblem {
    TakenBy(HotAction),
    /// The system or nearly every app uses it; the text says for what.
    Reserved(&'static str),
    /// Without Ctrl, Alt or Command the key would stop working for typing.
    NeedsModifier,
}

impl Default for Hotkeys {
    fn default() -> Self {
        Self::suggested(cfg!(target_os = "macos"))
    }
}

impl Hotkeys {
    pub fn suggested(mac: bool) -> Self {
        use HotAction::*;
        // Ctrl+Alt is AltGr on Windows, where many keyboards need it with digits to type brackets.
        let number = |n: u8| if mac { format!("Digit{}", n % 10) } else { format!("F{n}") };
        let mut list = vec![
            ("KeyV".to_owned(), Power, HotMode::Press),
            ("KeyM".into(), Mute, HotMode::Press),
            ("KeyH".into(), HearMyself, HotMode::Press),
            ("KeyS".into(), StopSounds, HotMode::Press),
            ("KeyR".into(), SaveLast30, HotMode::Press),
            (number(10), SpeakAsMe, HotMode::Hold),
        ];
        list.extend((1..=9).map(|n| (number(n), Favourite(n), HotMode::Press)));
        let chord = |key| Chord { ctrl: true, alt: true, shift: false, meta: false, key };
        Self { enabled: false, bindings: list.into_iter().map(|(k, action, mode)| Binding { chord: chord(k), action, mode }).collect() }
    }

    /// Whether `chord` can do `action`.
    pub fn check(&self, chord: &Chord, action: HotAction, mac: bool) -> Result<(), KeyProblem> {
        let function_key = chord.key.strip_prefix('F').is_some_and(|n| n.parse::<u8>().is_ok());
        if !(chord.ctrl || chord.alt || chord.meta || function_key) {
            return Err(KeyProblem::NeedsModifier);
        }
        if let Some(why) = reserved(chord, mac) {
            return Err(KeyProblem::Reserved(why));
        }
        match self.bindings.iter().find(|b| b.chord == *chord && b.action != action) {
            Some(b) => Err(KeyProblem::TakenBy(b.action)),
            None => Ok(()),
        }
    }

    pub fn bind(&mut self, b: Binding, mac: bool) -> Result<(), KeyProblem> {
        self.check(&b.chord, b.action, mac)?;
        self.unbind(b.action);
        self.bindings.push(b);
        Ok(())
    }
    pub fn unbind(&mut self, action: HotAction) {
        self.bindings.retain(|x| x.action != action);
    }
}

fn reserved(c: &Chord, mac: bool) -> Option<&'static str> {
    let list: &[(&str, &str)] = if mac {
        &[
            ("Meta+KeyQ", "quit"), ("Meta+KeyW", "close the window"), ("Meta+KeyC", "copy"), ("Meta+KeyV", "paste"), ("Meta+KeyX", "cut"),
            ("Meta+KeyZ", "undo"), ("Meta+KeyA", "select all"), ("Meta+KeyS", "save"), ("Meta+KeyH", "hide the app"), ("Meta+KeyM", "minimise"),
            ("Meta+Tab", "switch apps"), ("Meta+Space", "Spotlight"), ("Ctrl+Space", "switch keyboards"), ("Alt+Meta+Escape", "force quit"),
            ("Ctrl+Meta+KeyQ", "lock the screen"), ("Shift+Meta+Digit3", "take a screenshot"), ("Shift+Meta+Digit4", "take a screenshot"),
            ("Shift+Meta+Digit5", "take a screenshot"),
        ]
    } else {
        &[
            ("Alt+F4", "close the window"), ("Alt+Tab", "switch apps"), ("Alt+Escape", "switch apps"), ("Alt+Space", "the window menu"),
            ("Ctrl+Escape", "the Start menu"), ("Ctrl+Shift+Escape", "Task Manager"), ("Ctrl+Alt+Delete", "the security screen"), ("Ctrl+KeyC", "copy"),
            ("Ctrl+KeyV", "paste"), ("Ctrl+KeyX", "cut"), ("Ctrl+KeyZ", "undo"), ("Ctrl+KeyA", "select all"), ("Ctrl+KeyS", "save"), ("F12", "debuggers"),
        ]
    };
    if !mac && c.meta {
        return Some("Windows itself");
    }
    let name = c.to_string();
    list.iter().find(|(k, _)| *k == name).map(|(_, why)| *why)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chord(s: &str) -> Chord {
        Chord::parse(s).unwrap()
    }

    #[test]
    fn suggestions_do_not_collide() {
        for mac in [true, false] {
            let h = Hotkeys::suggested(mac);
            assert!(!h.enabled);
            for b in &h.bindings {
                assert_eq!(h.check(&b.chord, b.action, mac), Ok(()), "{b:?}");
            }
            assert_eq!(h.bindings.iter().filter(|b| b.mode == HotMode::Hold).map(|b| b.action).collect::<Vec<_>>(), [HotAction::SpeakAsMe]);
        }
    }

    #[test]
    fn conflicts_are_found() {
        let mut h = Hotkeys::suggested(true);
        let bind = |h: &mut Hotkeys, c, action| h.bind(Binding { chord: chord(c), action, mode: HotMode::Press }, true);
        assert_eq!(bind(&mut h, "Ctrl+Alt+KeyV", HotAction::Pad(1)), Err(KeyProblem::TakenBy(HotAction::Power)));
        assert_eq!(bind(&mut h, "Meta+KeyQ", HotAction::Pad(1)), Err(KeyProblem::Reserved("quit")));
        assert_eq!(bind(&mut h, "Shift+KeyA", HotAction::Pad(1)), Err(KeyProblem::NeedsModifier));
        assert_eq!(bind(&mut h, "F6", HotAction::Pad(1)), Ok(()));
        // Moving an action frees its old key.
        assert_eq!(bind(&mut h, "Ctrl+Alt+KeyP", HotAction::Power), Ok(()));
        assert_eq!(bind(&mut h, "Ctrl+Alt+KeyV", HotAction::Pad(1)), Ok(()));
        assert!(!h.bindings.iter().any(|b| b.chord == chord("F6")));
        assert_eq!(h.check(&chord("Meta+KeyK"), HotAction::Mute, false), Err(KeyProblem::Reserved("Windows itself")));
    }

    #[test]
    fn text_forms() {
        let c = chord("Ctrl+Alt+KeyV");
        assert_eq!((c.label(true), c.label(false)), ("⌃⌥V".into(), "Ctrl+Alt+V".into()));
        assert_eq!(serde_json::from_str::<Chord>(&serde_json::to_string(&c).unwrap()).unwrap(), c);
        for bad in ["", "Ctrl+", "Ctrl", "KeyA+KeyB", "Hyper+KeyA"] {
            assert_eq!(Chord::parse(bad), None, "{bad}");
        }
    }
}

//! Shortcuts that work in every app. The core decides what they do; this registers the keys.

use global_hotkey::{
    GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState,
    hotkey::{Code, HotKey, Modifiers},
};
use std::sync::{Arc, Mutex};
use vc_core::keys::{Binding, Chord, HotAction, Hotkeys};

/// `None` for keys that this system cannot register.
pub fn hotkey(c: &Chord) -> Option<HotKey> {
    let mut m = Modifiers::empty();
    for (on, flag) in [(c.ctrl, Modifiers::CONTROL), (c.alt, Modifiers::ALT), (c.shift, Modifiers::SHIFT), (c.meta, Modifiers::META)] {
        m.set(flag, on);
    }
    Some(HotKey::new(Some(m), c.key.parse::<Code>().ok()?))
}

/// Which key means what, shared with the callback of the system.
type Meanings = Arc<Mutex<Vec<(HotKey, HotAction)>>>;

pub struct Keys {
    manager: Option<GlobalHotKeyManager>,
    registered: Meanings,
}

impl Keys {
    /// On the main thread, while its event loop runs. `pressed` gets every press and every release.
    pub fn new(pressed: impl Fn(HotAction, bool) + Send + Sync + 'static) -> Self {
        let manager = GlobalHotKeyManager::new().inspect_err(|e| log::warn!("no global shortcuts: {e}")).ok();
        let registered = Meanings::default();
        let find = registered.clone();
        GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
            let action = find.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(k, _)| k.id() == e.id()).map(|(_, a)| *a);
            if let Some(a) = action {
                pressed(a, e.state() == HotKeyState::Pressed);
            }
        }));
        Self { manager, registered }
    }

    /// Registers what is wanted, gives back the rest, and returns what the system refused.
    pub fn set(&mut self, want: &Hotkeys) -> Vec<Binding> {
        let Some(manager) = &self.manager else { return if want.enabled { want.bindings.clone() } else { Vec::new() } };
        let mut now = self.registered.lock().unwrap_or_else(|e| e.into_inner());
        let wanted = plan(want);
        now.retain(|(k, _)| {
            let keep = wanted.iter().any(|(_, w)| *w == Some(*k));
            if !keep && let Err(e) = manager.unregister(*k) {
                log::warn!("a shortcut was not given back: {e}");
            }
            keep
        });
        let mut refused = Vec::new();
        for (b, key) in wanted {
            let had = now.iter_mut().find(|(k, _)| Some(*k) == key);
            match (key, had) {
                (_, Some(entry)) => entry.1 = b.action,
                (Some(k), None) if manager.register(k).is_ok() => now.push((k, b.action)),
                _ => refused.push(b.clone()),
            }
        }
        refused
    }
}

impl Drop for Keys {
    fn drop(&mut self) {
        self.set(&Hotkeys { enabled: false, bindings: Vec::new() });
    }
}

fn plan(h: &Hotkeys) -> Vec<(&Binding, Option<HotKey>)> {
    h.bindings.iter().filter(|_| h.enabled).map(|b| (b, hotkey(&b.chord))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every key the suggestions use exists on both systems, and no two are the same.
    #[test]
    fn suggestions_can_be_registered() {
        for mac in [true, false] {
            let h = Hotkeys { enabled: true, ..Hotkeys::suggested(mac) };
            let mut ids: Vec<u32> = plan(&h).iter().map(|(b, k)| k.unwrap_or_else(|| panic!("{}", b.chord)).id()).collect();
            ids.sort_unstable();
            ids.dedup();
            assert_eq!(ids.len(), h.bindings.len());
            assert!(plan(&Hotkeys::suggested(mac)).is_empty(), "off until the user agrees");
        }
    }

    #[test]
    fn keys_translate() {
        let key = |s: &str| hotkey(&Chord::parse(s).unwrap());
        assert_eq!(key("Ctrl+Alt+KeyV"), Some(HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyV)));
        assert_eq!(key("Shift+Meta+F5"), Some(HotKey::new(Some(Modifiers::SHIFT | Modifiers::META), Code::F5)));
        assert_eq!(key("F6"), Some(HotKey::new(None, Code::F6)));
        assert_eq!(key("Ctrl+Wrong"), None);
    }
}

//! What reaches the interface from outside, independent of the window system so tests can script it.
use crate::{geom::Vec2, motion::ScrollPhase};
use std::path::PathBuf;
pub use winit::{
    keyboard::{Key, KeyCode, NamedKey},
    window::CursorIcon as Cursor,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    /// Command on macOS, the Windows key on Windows.
    pub logo: bool,
}

impl Mods {
    /// The key that means "do it": Command on macOS, Control on Windows.
    pub fn command(self) -> bool {
        if cfg!(target_os = "macos") { self.logo } else { self.ctrl }
    }
    /// Moves by word: Option on macOS, Control on Windows.
    pub fn word(self) -> bool {
        if cfg!(target_os = "macos") { self.alt } else { self.ctrl }
    }
    pub fn none(self) -> bool {
        self == Mods::default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Primary,
    Secondary,
    Middle,
}

#[derive(Clone, Debug, PartialEq)]
pub struct KeyPress {
    pub key: Key,
    /// Which key it is on the board, whatever is printed on it.
    pub code: Option<KeyCode>,
    pub mods: Mods,
    pub repeat: bool,
    /// What it types, if anything.
    pub text: Option<String>,
}

impl KeyPress {
    pub fn named(key: NamedKey) -> Self {
        let text = (key == NamedKey::Space).then(|| " ".to_string());
        Self { key: Key::Named(key), code: None, mods: Mods::default(), repeat: false, text }
    }
    pub fn typed(c: char) -> Self {
        let s = c.to_string();
        Self { key: Key::Character(s.as_str().into()), code: None, mods: Mods::default(), repeat: false, text: Some(s) }
    }
    pub fn with(self, mods: Mods) -> Self {
        Self { mods, ..self }
    }
    pub fn is(&self, key: NamedKey) -> bool {
        self.key == Key::Named(key)
    }
    pub fn is_char(&self, c: char) -> bool {
        matches!(&self.key, Key::Character(s) if s.chars().flat_map(char::to_lowercase).eq([c]))
    }
}

/// Positions are logical pixels from the window's top left.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Move(Vec2),
    Leave,
    Down(Button),
    Up(Button),
    /// Trackpad, in logical pixels; positive scrolls towards the end.
    Scroll(Vec2, ScrollPhase),
    /// Wheel notches; positive scrolls towards the end.
    Wheel(Vec2),
    Mods(Mods),
    Key(KeyPress),
    KeyUp(KeyPress),
    Preedit(String, Option<(usize, usize)>),
    Commit(String),
    FilesOver(Vec<PathBuf>),
    FilesGone,
    FileDrop(PathBuf),
    WindowFocus(bool),
    Access(accesskit::ActionRequest),
}

//! What only the operating system can do: permissions, the virtual microphone, shortcuts, the menu bar
//! or tray, folders. One interface, [`Platform`]; [`Native`] implements it on macOS and Windows, and
//! [`fake::Fake`] in tests.
//!
//! Calls return at once. What happens later goes one of two ways. Facts, shortcuts and choices in the
//! menu bar are [`Command`]s and go straight to the core: while the window is hidden, nobody draws, so
//! nobody could pass them on. What the interface has to show arrives as an [`Event`].
//!
//! ```text
//! let args = Args::of_process();
//! if args.self_test { std::process::exit(platform::self_test(&args)) }
//! let Some(begun) = platform::begin(args) else { return };        // another one runs already
//! let options = Options { hidden: platform::in_background, ..Default::default() };
//! // in the closure that builds the app, with its `Waker`:
//! let core = Arc::new(Core::start(config));                       // or start_hidden; config.data = begun.folders.data
//! let platform = begun.start(backend, { let c = core.clone(); move |x| c.send(x) }, waker);
//! // whenever the interface is drawn:
//! for e in platform.events() { ... }
//! // in `App::closing`: hide the window and return false; the app stays in the menu bar.
//! ```

pub mod cable;
pub mod fake;
mod folders;
pub mod glyph;
pub mod hotkeys;
pub mod instance;
pub mod logs;
mod native;
#[cfg(test)]
mod packaging;
pub mod setup;
pub mod tray;

#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod os;
#[cfg(windows)]
#[path = "windows.rs"]
mod os;

pub use folders::Folders;
pub use native::{Args, Begun, Native, begin, in_background, self_test};
pub use os::{compute_thread, leave};
pub use setup::{Offer, Step};
pub use tray::Tray;

use std::{
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};
use vc_core::{
    AppAction, Command, Fact,
    keys::{Binding, Hotkeys},
};

const ENV: &str = include_str!("../../../../packaging/app.env");
/// What people read.
pub const NAME: &str = setting(ENV, "NAME");
/// The bundle identifier on macOS, the app's identity in the Windows taskbar.
pub const ID: &str = setting(ENV, "ID");
/// Name of our folders. Stays when the app is renamed.
pub const FOLDER: &str = setting(ENV, "FOLDER");
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The value of `KEY="value"` in `text`. Runs while compiling, where most of the library cannot.
const fn setting<'a>(text: &'a str, key: &str) -> &'a str {
    let (t, k) = (text.as_bytes(), key.as_bytes());
    let mut at = 0;
    while at < t.len() {
        // `at` is the start of a line.
        let mut n = 0;
        while n < k.len() && at + n < t.len() && t[at + n] == k[n] {
            n += 1;
        }
        if n == k.len() && at + n + 1 < t.len() && t[at + n] == b'=' && t[at + n + 1] == b'"' {
            let from = at + n + 2;
            let mut to = from;
            while t[to] != b'"' {
                to += 1;
            }
            return text.split_at(to).0.split_at(from).1;
        }
        while at < t.len() && t[at] != b'\n' {
            at += 1;
        }
        at += 1;
    }
    panic!("packaging/app.env lacks a setting")
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Files opened with the app, or dropped on its icon. The window has come to the front.
    Open(Vec<PathBuf>),
    /// How far the installation of the microphone is. [`Step::line`] says it in words.
    Step(Step),
    /// After the installation the computer plays or records through the new device. The names are the
    /// ones from before, so that the user can choose them again.
    DefaultsMoved { speakers: Option<String>, microphone: Option<String> },
    /// The apps that listen to our microphone now, by name.
    Listeners(Vec<String>),
    /// Comes first of all, and again when the user changes the settings.
    Look(Look),
    /// Something the user asked for did not work. A sentence to show.
    Failed(String),
}

/// What the platform wants from the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Window {
    /// There are events: draw.
    Wake,
    /// Come to the front, also when hidden.
    Show,
    /// The user chose to quit, in a menu.
    Quit,
}

/// Where news goes. Usable from any thread. What arrives before the app is built waits.
#[derive(Default)]
pub struct Outlet {
    events: Mutex<Vec<Event>>,
    ends: OnceLock<Ends>,
}

struct Ends {
    core: Box<dyn Fn(Command) + Send + Sync>,
    window: Box<dyn Fn(Window) + Send + Sync>,
}

impl Outlet {
    pub fn connect(&self, core: impl Fn(Command) + Send + Sync + 'static, window: impl Fn(Window) + Send + Sync + 'static) {
        let _ = self.ends.set(Ends { core: Box::new(core), window: Box::new(window) });
    }
    pub fn core(&self, c: Command) {
        if let Some(e) = self.ends.get() {
            (e.core)(c)
        }
    }
    pub fn tell(&self, f: Fact) {
        self.core(Command::Tell(f))
    }
    pub fn window(&self, w: Window) {
        if let Some(e) = self.ends.get() {
            (e.window)(w)
        }
    }
    pub fn event(&self, e: Event) {
        self.events.lock().unwrap_or_else(|e| e.into_inner()).push(e);
        self.window(Window::Wake);
    }
    pub fn take(&self) -> Vec<Event> {
        std::mem::take(&mut self.events.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

/// The parts of the system's appearance that the interface follows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Look {
    pub reduced_motion: bool,
    /// The user's highlight colour, sRGB. `None`: many colours, or unknown.
    pub accent: Option<[u8; 3]>,
}

/// Pages that belong to others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    /// Which apps may use the microphone.
    Microphone,
    /// Speakers and input level.
    Sound,
    /// Apps that open at login.
    Login,
    /// The makers of the cable that Windows needs.
    Cable,
}

/// What a file panel is opened for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    /// One or more sounds for the soundboard.
    Sounds,
    /// One or more recordings to convert or add as takes.
    Recordings,
    /// Speech for a voice of the user's own.
    Speech,
    /// Where converted files go.
    Folder,
    /// Windows: the package of the cable, if the app could not load it. For [`Platform::install_mic_from`].
    Cable,
}

/// Gets what the user picked, on any thread. Not called when they close the panel.
pub type Then = Box<dyn FnOnce(Vec<PathBuf>) + Send>;

pub trait Platform {
    /// What happened since the last call, oldest first. The window is woken when there is something.
    fn events(&self) -> Vec<Event>;
    fn folders(&self) -> &Folders;

    /// Shows the system's question, if it was never answered. The answer comes as an event.
    fn ask_microphone(&self);

    /// What adding the microphone means on this system. Show it before [`Platform::install_mic`].
    fn offer(&self) -> Offer;
    /// Adds the virtual microphone, or updates it. Only after the user agreed to the [`Offer`].
    fn install_mic(&self);
    /// Windows: the same with a package the user has already.
    fn install_mic_from(&self, package: PathBuf);
    fn remove_mic(&self);
    fn restart_audio(&self);
    /// Only after asking: programs with unsaved work may be open.
    fn restart_computer(&self);

    fn open(&self, page: Page);
    /// Shows a file or folder in Finder or Explorer.
    fn reveal(&self, path: &Path);
    fn pick(&self, what: Pick, then: Then);

    /// Makes these the shortcuts that work in every app, and returns those the system refused, usually
    /// because another program has them. While the user presses a new one, pass a disabled set.
    fn set_hotkeys(&self, keys: &Hotkeys) -> Vec<Binding>;
    /// Cheap when nothing changed, so it can be called with every new state.
    fn set_tray(&self, tray: &Tray);
    /// While the voice is on: full speed, also behind a game or minimised.
    fn set_live(&self, live: bool);

    fn opens_at_login(&self) -> bool;
    /// Off until the user wants it.
    fn open_at_login(&self, on: bool) -> Result<(), String>;

    /// The window is gone, and the program ends as soon as everything is saved.
    fn ends(&self) {}

    /// The note about a crash of the last run. Only the first call returns it.
    fn crash(&self) -> Option<PathBuf>;

    /// Does what the button of a notice promises, if that is up to the system. False: the interface
    /// itself has to show something. Before `InstallVirtualMic` show the offer, before
    /// `RestartComputer` ask.
    fn act(&self, action: &AppAction) -> bool {
        match action {
            AppAction::AskForMicrophone => self.ask_microphone(),
            AppAction::OpenMicrophoneSettings => self.open(Page::Microphone),
            AppAction::OpenSoundSettings => self.open(Page::Sound),
            AppAction::InstallVirtualMic => self.install_mic(),
            AppAction::RestartAudio => self.restart_audio(),
            AppAction::RestartComputer => self.restart_computer(),
            AppAction::Reveal(path) => self.reveal(path),
            // There is no download page: whoever has the app got it as a file.
            AppAction::Reinstall => self.reveal(&self.folders().program),
            AppAction::ShowAppGuide | AppAction::ShowVoices | AppAction::ShowHotkeys | AppAction::ChooseSoundFile | AppAction::Quit => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_come_from_one_place() {
        assert_eq!((NAME, ID, FOLDER), ("Voice Changer", "dev.voicechanger.app", "Voice Changer"));
        assert_eq!(setting("# NAME=\"no\"\nMY_NAME=\"no\"\nNAME=\"Two words\"\n", "NAME"), "Two words");
        // Scripts read the same file as shell assignments, so nothing in it may be expanded.
        for line in ENV.lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let (key, value) = line.split_once('=').expect("KEY=\"value\"");
            assert!(key.bytes().all(|b| b.is_ascii_uppercase()), "{line}");
            let inner = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).expect("quotes");
            assert!(!inner.contains(['"', '$', '`', '\\']), "{line}");
        }
    }
}

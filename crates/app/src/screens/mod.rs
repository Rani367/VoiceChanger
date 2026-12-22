//! The screens, and what every screen is given.
//!
//! To build one: write a struct with the screen's own state (what is open, what is being typed),
//! implement [`Screen`], and keep it in [`crate::shell::Shell`]. Read [`Cx::state`], send
//! commands with [`Cx::send`], and never keep a copy of something the state already says.
//!
//! * The shell calls `ui` inside an element that is exactly as large as [`Cx::area`], and moves
//!   and fades it when the place changes. Nothing below or beside it needs to be avoided.
//! * Never act because `ui` ran; act on `clicked()` and the like.
//! * A question that belongs to one screen is a [`vc_ui::widgets::Sheet`] in that screen. One that
//!   can come up anywhere is a [`Dialog`].

pub mod blend;
pub mod clone;
pub mod dialogs;
pub mod drop;
pub mod flow;
pub mod guide;
pub mod mine;
pub mod settings;
pub mod shortcut;
pub mod sound;
pub mod soundboard;
pub mod stage;
pub mod studio;
pub mod voices;
pub mod welcome;

use crate::{
    art::Art,
    platform::{Pick, Platform, Step},
};
use std::{path::PathBuf, sync::Arc};
use vc_core::{AppAction, Command, Core, Fix, Notice, State, keys::Binding};
use vc_ui::prelude::*;

/// The five places, in the order of the navigation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Place {
    #[default]
    Voices,
    Studio,
    Soundboard,
    Mine,
    Settings,
}

impl Place {
    pub const ALL: [Place; 5] = [Place::Voices, Place::Studio, Place::Soundboard, Place::Mine, Place::Settings];
    pub fn name(self) -> &'static str {
        ["Voices", "Studio", "Soundboard", "My voices", "Settings"][self as usize]
    }
}

/// Questions that can come up in any place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialog {
    /// What installing the virtual microphone means, and the button for it.
    Install,
    /// How to pick the virtual microphone in other apps.
    Guide,
    /// Restart the computer?
    Restart,
    /// What the keys do in this window.
    Keys,
    /// Read a line, to hear it in every voice.
    Read,
}

/// A page of the app.
pub trait Screen {
    /// Describes the page. Called only while some of it can be seen.
    fn ui(&mut self, ui: &mut Ui, cx: &mut Cx);
}

/// What the system told us that is not in the state.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seen {
    /// How far the installation of the virtual microphone is.
    pub step: Option<Step>,
    /// Apps that listen to our microphone now, by name.
    pub listeners: Vec<String>,
    /// Shortcuts that the system did not give us, usually because another program has them.
    pub refused: Vec<Binding>,
}

/// Everything a screen works with.
pub struct Cx<'a> {
    pub core: &'a Arc<Core>,
    pub state: &'a State,
    pub art: &'a mut Art,
    pub gfx: &'a mut Renderer,
    pub platform: &'a dyn Platform,
    pub seen: &'a Seen,
    /// The part of the window this screen fills.
    pub area: Rect,
    pub(crate) go: Option<Place>,
    pub(crate) open: Option<Dialog>,
    pub(crate) show_all: bool,
    /// Set while the user presses a new shortcut: until then the old ones must not act.
    pub capturing: bool,
    /// A dialog, a sheet or a menu is open: single keys belong to it.
    pub covered: bool,
    /// The part of the settings to show.
    pub(crate) section: Option<settings::Section>,
    pub(crate) quit: bool,
}

impl Cx<'_> {
    pub fn send(&self, c: Command) {
        self.core.send(c)
    }
    /// Turns to another place.
    pub fn go(&mut self, p: Place) {
        self.go = Some(p)
    }
    pub fn open(&mut self, d: Dialog) {
        self.open = Some(d)
    }
    /// Ends the app, also while the voice is on.
    pub fn quit(&mut self) {
        self.quit = true
    }
    /// Opens the system's file dialog; the files become commands.
    ///
    /// ```ignore
    /// cx.pick(Pick::Sounds, |files| files.into_iter().map(Command::AddPad).collect());
    /// ```
    pub fn pick(&self, what: Pick, commands: impl FnOnce(Vec<PathBuf>) -> Vec<Command> + Send + 'static) {
        // A panel that is still open while the app quits must not keep the core from ending and saving.
        let core = Arc::downgrade(self.core);
        self.platform.pick(what, Box::new(move |files| {
            if let Some(core) = core.upgrade() {
                commands(files).into_iter().for_each(|c| core.send(c))
            }
        }))
    }

    /// Presses the button of a notice.
    pub fn fix(&mut self, n: &Notice) {
        match n.problem.fix().1 {
            Fix::Do(c) => {
                self.send(Command::Fix(n.id));
                // The microphone opens: go where that can be seen.
                if *c == Command::Record(true) {
                    self.go(Place::Studio)
                }
            }
            Fix::Close => self.send(Command::Dismiss(n.id)),
            Fix::App(a) => {
                self.act(&a);
                // News has served its purpose; a problem stays until it is solved.
                if n.problem.expires().is_some() {
                    self.send(Command::Dismiss(n.id))
                }
            }
        }
    }

    /// Does what only the app can do: here if it is about the interface, otherwise in the system.
    pub fn act(&mut self, a: &AppAction) {
        match a {
            AppAction::ShowVoices => (self.go, self.show_all) = (Some(Place::Voices), true),
            AppAction::ShowHotkeys => (self.go, self.section) = (Some(Place::Settings), Some(settings::Section::Shortcuts)),
            AppAction::ShowAppGuide => self.open(Dialog::Guide),
            AppAction::InstallVirtualMic => self.open(Dialog::Install),
            AppAction::RestartComputer => self.open(Dialog::Restart),
            AppAction::Quit => self.quit(),
            // The file was meant for the voice that is being copied.
            AppAction::ChooseSoundFile if self.state.cloning.is_some() => self.pick(Pick::Speech, |files| files.into_iter().map(Command::CloneAddFile).collect()),
            AppAction::ChooseSoundFile => {
                self.go(Place::Soundboard);
                self.pick(Pick::Sounds, |files| files.into_iter().map(Command::AddPad).collect())
            }
            _ => _ = self.platform.act(a),
        }
    }
}

//! A platform that touches nothing: it writes down what it was asked and answers as told.

use super::{Event, Folders, Offer, Outlet, Page, Pick, Platform, Step, Then, Tray, Window};
use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    sync::Arc,
};
use vc_core::{
    Command, Fact, InstallStep, Permission,
    keys::{Binding, Chord, Hotkeys},
};

#[derive(Clone, Debug, PartialEq)]
pub enum Did {
    AskMicrophone,
    InstallMic,
    InstallMicFrom(PathBuf),
    RemoveMic,
    RestartAudio,
    RestartComputer,
    Open(Page),
    Reveal(PathBuf),
    Pick(Pick),
    Hotkeys(Hotkeys),
    Live(bool),
}

pub struct Fake {
    /// Everything that was asked, in order.
    pub did: RefCell<Vec<Did>>,
    /// What the user answers when asked for the microphone.
    pub answer: Cell<Permission>,
    /// How the next installation ends.
    pub install: RefCell<InstallStep>,
    /// What the user picks in the next panel. Empty: they close it.
    pub files: RefCell<Vec<PathBuf>>,
    /// Panels that nobody has answered yet, if they stay open.
    pub panels: RefCell<Option<Vec<Then>>>,
    /// Shortcuts that another program has.
    pub taken: RefCell<Vec<Chord>>,
    pub at_login: Cell<bool>,
    pub crash: RefCell<Option<PathBuf>>,
    pub tray: RefCell<Tray>,
    /// Send news through this, as the system would.
    pub out: Arc<Outlet>,
    folders: Folders,
}

impl Fake {
    pub fn new(core: impl Fn(Command) + Send + Sync + 'static, window: impl Fn(Window) + Send + Sync + 'static) -> Self {
        let out = Arc::new(Outlet::default());
        out.connect(core, window);
        let folders = Folders {
            program: "app".into(), data: "data".into(), exports: "exports".into(), models: "models".into(), library: "library".into(), cache: "cache".into(), logs: "logs".into(),
            driver: None,
        };
        Self {
            did: RefCell::default(), answer: Cell::new(Permission::Granted), install: RefCell::new(InstallStep::Finished), files: RefCell::default(), panels: RefCell::default(), taken: RefCell::default(),
            at_login: Cell::new(false), crash: RefCell::default(), tray: RefCell::default(), out, folders,
        }
    }
    fn note(&self, d: Did) {
        self.did.borrow_mut().push(d)
    }
}

impl Platform for Fake {
    fn events(&self) -> Vec<Event> {
        self.out.take()
    }
    fn folders(&self) -> &Folders {
        &self.folders
    }
    fn ask_microphone(&self) {
        self.note(Did::AskMicrophone);
        self.out.tell(Fact::Microphone(self.answer.get()));
    }
    fn offer(&self) -> Offer {
        Offer::mac(true)
    }
    fn install_mic(&self) {
        self.note(Did::InstallMic);
        self.out.tell(Fact::Install(InstallStep::Started));
        self.out.event(Event::Step(Step::YourTurn));
        self.out.tell(Fact::Install(self.install.borrow().clone()));
    }
    fn install_mic_from(&self, package: PathBuf) {
        self.note(Did::InstallMicFrom(package));
    }
    fn remove_mic(&self) {
        self.note(Did::RemoveMic);
    }
    fn restart_audio(&self) {
        self.note(Did::RestartAudio);
    }
    fn restart_computer(&self) {
        self.note(Did::RestartComputer);
    }
    fn open(&self, page: Page) {
        self.note(Did::Open(page));
    }
    fn reveal(&self, path: &Path) {
        self.note(Did::Reveal(path.into()));
    }
    fn pick(&self, what: Pick, then: Then) {
        self.note(Did::Pick(what));
        if let Some(open) = &mut *self.panels.borrow_mut() {
            return open.push(then);
        }
        let files = self.files.take();
        if !files.is_empty() {
            then(files);
        }
    }
    fn set_hotkeys(&self, keys: &Hotkeys) -> Vec<Binding> {
        self.note(Did::Hotkeys(keys.clone()));
        keys.bindings.iter().filter(|b| keys.enabled && self.taken.borrow().contains(&b.chord)).cloned().collect()
    }
    fn set_tray(&self, tray: &Tray) {
        *self.tray.borrow_mut() = tray.clone();
    }
    fn set_live(&self, live: bool) {
        self.note(Did::Live(live));
    }
    fn opens_at_login(&self) -> bool {
        self.at_login.get()
    }
    fn open_at_login(&self, on: bool) -> Result<(), String> {
        self.at_login.set(on);
        Ok(())
    }
    fn crash(&self) -> Option<PathBuf> {
        self.crash.take()
    }
}

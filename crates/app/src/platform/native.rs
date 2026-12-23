//! [`Platform`] for macOS and Windows. What differs between them is in `os`, one file each with the same
//! functions.

use super::{
    Event, Folders, Look, Offer, Outlet, Page, Pick, Platform, Then, Tray, Window,
    hotkeys::Keys,
    instance::{self, Claim},
    logs, os,
    setup::{self, System},
    tray::Shown,
};
use rfd::AsyncFileDialog;
use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering::*},
    },
    thread,
    time::{Duration, Instant},
};
use vc_audio::Backend;
use vc_core::{
    Command, Fact, Permission,
    codec::READABLE,
    keys::{Binding, Hotkeys},
};
use vc_ui::app::Waker;

/// How the app was started.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Args {
    /// Started with the computer: stay in the menu bar.
    pub background: bool,
    pub self_test: bool,
    /// Work in this folder instead of the user's.
    pub data: Option<PathBuf>,
    pub files: Vec<PathBuf>,
}

impl Args {
    pub fn of_process() -> Self {
        Self::parse(std::env::args_os().skip(1).map(PathBuf::from), &std::env::current_dir().unwrap_or_default())
    }
    /// Unknown options are left alone: both systems add some of their own.
    fn parse(args: impl IntoIterator<Item = PathBuf>, here: &Path) -> Self {
        let (mut a, mut args) = (Self::default(), args.into_iter());
        while let Some(x) = args.next() {
            match x.to_str() {
                Some("--background") => a.background = true,
                Some("--self-test") => a.self_test = true,
                Some("--data") => a.data = args.next().map(|d| here.join(d)),
                Some(o) if o.starts_with('-') => {}
                // Absolute, because the app that gets it may work somewhere else.
                _ => a.files.push(here.join(x)),
            }
        }
        a
    }
}

/// Checks this copy of the app without a window, sound or other people's programs. Prints what is
/// wrong and returns the exit code.
pub fn self_test(args: &Args) -> i32 {
    let folders = Folders::find(args.data.clone());
    println!("{} {}, {}", super::NAME, super::VERSION, os::version());
    println!("models: {}\nlibrary: {}", folders.models.display(), folders.library.display());
    let problems = folders.problems();
    problems.iter().for_each(|p| println!("problem: {p}"));
    println!("{}", if problems.is_empty() { "all is well" } else { "not ready" });
    i32::from(!problems.is_empty())
}

/// Between the start of the program and its first window.
pub struct Begun {
    pub args: Args,
    pub folders: Folders,
    crash: Option<PathBuf>,
    out: Arc<Outlet>,
}

static BACKGROUND: AtomicBool = AtomicBool::new(false);

/// For [`vc_ui::app::Options::hidden`]: whether the app was started with the computer, not by the user.
pub fn in_background() -> bool {
    BACKGROUND.load(Relaxed) || os::started_at_login()
}

/// First of all in `main`. `None`: the app runs already, shows its window and has the files.
pub fn begin(args: Args) -> Option<Begun> {
    let folders = Folders::find(args.data.clone());
    let out = Arc::new(Outlet::default());
    BACKGROUND.store(args.background, Relaxed);
    let listener = match instance::claim(&folders.data, &args.files, args.background) {
        Claim::Second => return None,
        Claim::First(l) => l,
    };
    if let Some(l) = listener {
        let out = out.clone();
        instance::listen(l, move |files| opened(&out, files));
    }
    let crash = logs::start(&folders.logs);
    os::prepare(&out, &folders);
    if !args.files.is_empty() {
        out.event(Event::Open(args.files.clone()));
    }
    Some(Begun { args, folders, crash, out })
}

/// Somebody opened the app, perhaps with files.
pub(super) fn opened(out: &Outlet, files: Vec<PathBuf>) {
    out.window(Window::Show);
    if !files.is_empty() {
        out.event(Event::Open(files));
    }
}

impl Begun {
    /// On the main thread, when the window is made. `backend` is the one the core uses, `core` hands a
    /// command to the core.
    pub fn start(self, backend: Arc<dyn Backend>, core: impl Fn(Command) + Send + Sync + 'static, waker: Waker) -> Native {
        let Self { folders, crash, out, .. } = self;
        out.connect(core, move |w| match w {
            Window::Wake => waker.wake(),
            Window::Show => waker.show(),
            Window::Quit => waker.quit(),
        });
        let (keys, look) = (out.clone(), os::look());
        out.event(Event::Look(look));
        if let Some(fact) = (os::Installer { backend: backend.clone(), driver: folders.driver.clone(), package: None }).driver() {
            out.tell(fact);
        }
        let watched = (Arc::downgrade(&out), backend.clone());
        let _ = thread::Builder::new().name("watch".into()).spawn(move || watch(watched.0, &*watched.1));
        Native {
            keys: RefCell::new(Keys::new(move |action, pressed| keys.core(Command::Hotkey { action, pressed }))),
            tray: RefCell::new(Shown::new(out.clone())),
            crash: Cell::new(crash), live: RefCell::default(), busy: Arc::default(), look: Cell::new((Instant::now(), look)), _menu: os::main_menu(), out, folders, backend,
        }
    }
}

pub struct Native {
    out: Arc<Outlet>,
    folders: Folders,
    backend: Arc<dyn Backend>,
    keys: RefCell<Keys>,
    tray: RefCell<Shown>,
    crash: Cell<Option<PathBuf>>,
    live: RefCell<Option<os::FullSpeed>>,
    /// An installation, a removal or a restart is on its way.
    busy: Arc<AtomicBool>,
    look: Cell<(Instant, Look)>,
    _menu: os::MainMenu,
}

impl Native {
    /// Runs something slow about the virtual microphone, one at a time.
    fn setup(&self, package: Option<PathBuf>, run: fn(&mut dyn System, &Outlet)) {
        if self.busy.swap(true, AcqRel) {
            return;
        }
        let (mut installer, out, busy) = (os::Installer { backend: self.backend.clone(), driver: self.folders.driver.clone(), package }, self.out.clone(), self.busy.clone());
        let work = move || {
            run(&mut installer, &out);
            busy.store(false, Release);
        };
        if thread::Builder::new().name("setup".into()).spawn(work).is_err() {
            self.busy.store(false, Release);
        }
    }

    /// Opening something can take a moment, so it happens beside the interface.
    fn launch(&self, failed: String, f: impl FnOnce() -> Result<(), opener::OpenError> + Send + 'static) {
        let out = self.out.clone();
        thread::spawn(move || {
            if let Err(e) = f() {
                log::warn!("{failed} {e}");
                out.event(Event::Failed(failed));
            }
        });
    }
}

impl Platform for Native {
    fn events(&self) -> Vec<Event> {
        // Cheap, but not so cheap that every frame of an animation should do it.
        let (asked, before) = self.look.get();
        if asked.elapsed() > Duration::from_secs(1) {
            let now = os::look();
            self.look.set((Instant::now(), now));
            if now != before {
                self.out.event(Event::Look(now));
            }
        }
        self.out.take()
    }
    fn folders(&self) -> &Folders {
        &self.folders
    }

    fn ask_microphone(&self) {
        match os::microphone() {
            // The system asks only once in the life of an app. After that, only its settings help.
            Permission::Denied => self.open(Page::Microphone),
            Permission::NotAsked => os::ask_microphone(self.out.clone()),
            p => self.out.tell(Fact::Microphone(p)),
        }
    }

    fn offer(&self) -> Offer {
        if cfg!(windows) { Offer::windows() } else { Offer::mac(self.folders.driver.is_some()) }
    }
    fn install_mic(&self) {
        self.setup(None, setup::install)
    }
    fn install_mic_from(&self, package: PathBuf) {
        self.setup(Some(package), setup::install)
    }
    fn remove_mic(&self) {
        self.setup(None, setup::remove)
    }
    fn restart_audio(&self) {
        self.setup(None, setup::restart_audio)
    }
    fn restart_computer(&self) {
        if let Err(why) = os::restart_computer() {
            self.out.event(Event::Failed(why));
        }
    }

    fn open(&self, page: Page) {
        self.launch("The page could not be opened.".into(), move || opener::open(os::page(page)))
    }
    fn reveal(&self, path: &Path) {
        // A path that is gone still has a folder worth showing.
        let Some(path) = path.ancestors().find(|p| p.exists()).map(Path::to_path_buf) else { return };
        self.launch("The folder could not be shown.".into(), move || opener::reveal(path))
    }
    fn pick(&self, what: Pick, then: Then) {
        let d = AsyncFileDialog::new();
        let sounds = || AsyncFileDialog::new().add_filter("Sound", &READABLE);
        type Answer = std::pin::Pin<Box<dyn Future<Output = Option<Vec<rfd::FileHandle>>> + Send>>;
        // The panel opens here, on the main thread; the answer is awaited beside it.
        let answer: Answer = match what {
            Pick::Sounds => Box::pin(sounds().set_title("Choose sounds").pick_files()),
            Pick::Recordings => Box::pin(sounds().set_title("Choose recordings").pick_files()),
            Pick::Speech => {
                let f = sounds().set_title("Choose a recording of the voice").pick_file();
                Box::pin(async { f.await.map(|f| vec![f]) })
            }
            Pick::Folder => {
                let f = d.set_title("Choose a folder").pick_folder();
                Box::pin(async { f.await.map(|f| vec![f]) })
            }
            Pick::Cable => {
                let f = d.set_title("Choose the VB-CABLE package").add_filter("VB-CABLE", &["zip", "exe"]).pick_file();
                Box::pin(async { f.await.map(|f| vec![f]) })
            }
        };
        thread::spawn(move || {
            if let Some(files) = wait_for(answer) {
                then(files.into_iter().map(PathBuf::from).collect());
            }
        });
    }

    fn set_hotkeys(&self, keys: &Hotkeys) -> Vec<Binding> {
        self.keys.borrow_mut().set(keys)
    }
    fn set_tray(&self, tray: &Tray) {
        self.tray.borrow_mut().set(tray)
    }
    fn set_live(&self, live: bool) {
        let mut now = self.live.borrow_mut();
        if now.is_some() != live {
            *now = live.then(os::FullSpeed::begin);
        }
    }

    fn opens_at_login(&self) -> bool {
        os::opens_at_login()
    }
    fn open_at_login(&self, on: bool) -> Result<(), String> {
        os::open_at_login(on, &self.folders.program).inspect_err(|e| log::warn!("open at login: {e}"))
    }
    fn ends(&self) {
        instance::ends()
    }
    fn crash(&self) -> Option<PathBuf> {
        self.crash.take()
    }
}

/// Runs a future on this thread.
fn wait_for<T>(mut f: std::pin::Pin<Box<dyn Future<Output = T> + Send>>) -> T {
    struct Unpark(thread::Thread);
    impl std::task::Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark()
        }
    }
    let waker = Arc::new(Unpark(thread::current())).into();
    loop {
        if let std::task::Poll::Ready(x) = f.as_mut().poll(&mut std::task::Context::from_waker(&waker)) {
            return x;
        }
        thread::park();
    }
}

/// What the watching thread saw last.
#[derive(Default)]
struct Watch {
    microphone: Option<Permission>,
    /// `None` while there is no microphone of ours, or the system does not tell.
    listeners: Option<Vec<String>>,
    saves_power: bool,
}

impl Watch {
    /// Passes on what changed.
    fn see(&mut self, microphone: Permission, listeners: Option<Vec<String>>, saves_power: bool, out: &Outlet) {
        if self.saves_power != saves_power {
            self.saves_power = saves_power;
            out.tell(Fact::SavesPower(saves_power));
        }
        if self.microphone != Some(microphone) {
            self.microphone = Some(microphone);
            out.tell(Fact::Microphone(microphone));
        }
        if self.listeners != listeners {
            if let Some(now) = &listeners {
                let heard = |l: &Vec<String>| !l.is_empty();
                if self.listeners.as_ref().map(heard) != Some(heard(now)) {
                    out.tell(Fact::Heard(heard(now)));
                }
                out.event(Event::Listeners(now.clone()));
            }
            self.listeners = listeners;
        }
    }
}

/// Neither system reports these changes reliably, so a thread looks once a second. It ends with the app.
fn watch(out: Weak<Outlet>, backend: &dyn Backend) {
    let (mut seen, mut mic) = (Watch::default(), None);
    for i in 0u64.. {
        // Our microphone comes and goes rarely, and on Windows finding it means asking every device.
        if i.is_multiple_of(5) {
            mic = backend.cables().ok().into_iter().flatten().find(|c| c.known).map(|c| c.mic);
        }
        let listeners = mic.as_deref().and_then(os::listeners);
        let Some(out) = out.upgrade() else { return };
        seen.see(os::microphone(), listeners, os::saves_power(), &out);
        drop(out);
        thread::sleep(Duration::from_secs(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn arguments() {
        let here = if cfg!(windows) { Path::new("C:\\here") } else { Path::new("/here") };
        let a = |list: &[&str]| Args::parse(list.iter().map(PathBuf::from), here);
        assert_eq!(a(&[]), Args::default());
        let all = a(&["--background", "-psn_0_1", "a b.wav", "--data", "d", "--self-test", "--new-option"]);
        assert_eq!(all, Args { background: true, self_test: true, data: Some(here.join("d")), files: vec![here.join("a b.wav")] });
        assert_eq!(a(&["--data"]).data, None);
    }

    #[test]
    fn only_changes_are_passed_on() {
        let (got, out) = (Arc::new(Mutex::new(Vec::new())), Outlet::default());
        let g = got.clone();
        out.connect(move |c| g.lock().unwrap().push(c), |_| {});
        use Permission::*;
        let tell = Command::Tell;
        let mut w = Watch::default();
        let mut look = |p, l: Option<&[&str]>, saves| {
            w.see(p, l.map(|l| l.iter().map(|s| s.to_string()).collect()), saves, &out);
            (std::mem::take(&mut *got.lock().unwrap()), out.take())
        };
        assert_eq!(look(Unknown, None, true).0, [tell(Fact::SavesPower(true)), tell(Fact::Microphone(Unknown))]);
        assert_eq!(look(Unknown, None, false).0, [tell(Fact::SavesPower(false))]);
        let mut see = |p, l| look(p, l, false);
        assert_eq!(see(NotAsked, None), (vec![tell(Fact::Microphone(NotAsked))], vec![]));
        assert_eq!(see(NotAsked, None), (vec![], vec![]));
        // Our microphone appears, nobody listens.
        assert_eq!(see(Granted, Some(&[])), (vec![tell(Fact::Microphone(Granted)), tell(Fact::Heard(false))], vec![Event::Listeners(vec![])]));
        assert_eq!(see(Granted, Some(&["Discord"])), (vec![tell(Fact::Heard(true))], vec![Event::Listeners(vec!["Discord".into()])]));
        // Another one joins: news for the screen, not for the core.
        assert_eq!(see(Granted, Some(&["Discord", "Zoom"])), (vec![], vec![Event::Listeners(vec!["Discord".into(), "Zoom".into()])]));
        // Removed: the core sees that by itself.
        assert_eq!(see(Granted, None), (vec![], vec![]));
        assert_eq!(see(Granted, Some(&[])).0, [tell(Fact::Heard(false))]);
    }

    #[test]
    fn news_before_the_window_exists_waits() {
        let out = Outlet::default();
        opened(&out, vec!["a.wav".into()]);
        let shows = Arc::new(Mutex::new(Vec::new()));
        let s = shows.clone();
        out.connect(|_| {}, move |w| s.lock().unwrap().push(w));
        assert_eq!(out.take(), [Event::Open(vec!["a.wav".into()])]);
        opened(&out, vec![]);
        assert_eq!((out.take(), &*shows.lock().unwrap()), (vec![], &vec![Window::Show]));
    }

    #[test]
    fn waiting_for_an_answer() {
        let (tx, rx) = std::sync::mpsc::channel();
        let slow = std::future::poll_fn(move |cx| match rx.try_recv() {
            Ok(x) => std::task::Poll::Ready(x),
            Err(_) => {
                let (w, tx): (_, std::sync::mpsc::Sender<i32>) = (cx.waker().clone(), tx.clone());
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(20));
                    tx.send(7).unwrap();
                    w.wake();
                });
                std::task::Poll::Pending
            }
        });
        assert_eq!(wait_for(Box::pin(slow)), 7);
    }
}

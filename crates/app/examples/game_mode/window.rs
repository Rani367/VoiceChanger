//! The game: a window that fills the screen with moving pictures, says what goes on, and keeps an eye on the program behind it.

use crate::{
    engine::{Fallible, LIMIT},
    plan::{self, BEFORE, Report},
};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSEvent, NSEventModifierFlags, NSEventType, NSWindowStyleMask, NSWorkspace, NSWorkspaceOpenConfiguration};
use objc2_foundation::{NSArray, NSBundle, NSPoint, NSString, NSURL};
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI32, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};
use vc_ui::{
    app::{self, FrameInfo},
    input::{KeyPress, NamedKey},
    prelude::*,
    render::Draws,
    scene::{PARAMS, ShaderId},
    ui::WindowCommand,
};

const TITLE: &str = "Game Mode Test";
/// Seconds for each way, for the run before the game, and for the last words on the screen.
const EACH: f32 = 7.0;
const FIRST: f32 = 5.0;
const LAST_WORDS: f32 = 15.0;
/// So long may the program behind the game say nothing while it measures.
const PATIENCE: Duration = Duration::from_secs(6);

#[derive(Clone, Debug, Default)]
pub struct Options {
    /// For trying the test while somebody works: a small window behind the others, no full screen and no heavy
    /// pictures, and the program behind it gets the role that Game Mode would give it.
    pub rehearse: bool,
    /// Keys that press themselves after so many seconds: "escape" or "quit".
    pub press: Option<(String, f32)>,
}

/// What the window shows. The director writes it, the window reads it.
#[derive(Clone, Default)]
struct Shown {
    now: String,
    /// When everything is over.
    ends: Option<Instant>,
    /// The picture fills the screen, and the graphics processor has work.
    game: bool,
    last_words: Option<String>,
    /// Pictures so far, and what they cost the graphics processor.
    pictures: (u32, f64),
}
type Board = Arc<Mutex<Shown>>;

/// The program behind the game, 0 if there is none.
static BEHIND: AtomicI32 = AtomicI32::new(0);

/// Ends the program behind the game. It has nothing to save.
extern "C" fn end_the_other() {
    let pid = BEHIND.swap(0, Relaxed);
    if pid > 0 {
        // SAFETY: only a signal, to a program that we have started and that has not ended yet.
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
}

pub fn run(o: Options) -> Fallible<()> {
    let bundle = PathBuf::from(NSBundle::mainBundle().bundlePath().to_string());
    if bundle.extension().is_none_or(|e| e != "app") {
        return Err("start the app that packaging/macos/game-test/build.sh makes".into());
    }
    // SAFETY: the function may run at any time.
    unsafe { libc::atexit(end_the_other) };
    // The last guard: whatever hangs, nothing lives longer than this.
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(LIMIT));
        end_the_other();
        voice_changer::platform::leave(3)
    });
    let board = Board::default();
    let options = app::Options { title: TITLE.into(), size: (900.0, 600.0), min_size: (600.0, 400.0), quiet: o.rehearse, ..Default::default() };
    app::run(options, |gpu| gpu.add_shader("game", include_str!("game.wgsl"), Draws::Direct), move |shader, _, waker| {
        let (for_director, rehearse) = (board.clone(), o.rehearse);
        std::thread::spawn(move || {
            direct(&for_director, &bundle, rehearse);
            // Not over the board: a window that somebody has covered is not drawn and would not read it.
            waker.quit();
        });
        Game { board, shader, o, steps: 8.0, full: false, began: Instant::now(), work: Arc::default() }
    })?;
    end_the_other();
    Ok(())
}

// ---- the picture ---------------------------------------------------------------------------------

struct Game {
    board: Board,
    shader: ShaderId,
    o: Options,
    /// Work per pixel, so that a picture costs the graphics processor what one of a game does.
    steps: f32,
    full: bool,
    began: Instant,
    /// The rest of a game: two threads that compute for a part of every picture.
    work: Arc<AtomicBool>,
}

impl Game {
    /// In full screen and back, where the system does it for every window.
    fn fill_the_screen(&mut self, on: bool) {
        self.full = on;
        if self.o.rehearse {
            return;
        }
        self.work.store(on, Relaxed);
        if on {
            for _ in 0..2 {
                let go_on = self.work.clone();
                std::thread::spawn(move || {
                    // SAFETY: affects only this thread.
                    unsafe { libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0) };
                    while go_on.load(Relaxed) {
                        let begin = Instant::now();
                        while begin.elapsed() < Duration::from_micros(3000) {
                            std::hint::spin_loop();
                        }
                        std::thread::sleep(Duration::from_micros(5300));
                    }
                });
            }
        }
        let Some(mtm) = MainThreadMarker::new() else { return };
        for w in NSApplication::sharedApplication(mtm).windows() {
            // The system may add windows of its own.
            if w.title().to_string() == TITLE && w.styleMask().contains(NSWindowStyleMask::FullScreen) != on {
                w.toggleFullScreen(None);
            }
        }
    }

    /// Puts the key into the queue of the system, as the keyboard does.
    fn press(name: &str) {
        let Some(mtm) = MainThreadMarker::new() else { return };
        let app = NSApplication::sharedApplication(mtm);
        let Some(window) = app.windows().into_iter().find(|w| w.isVisible()) else { return };
        let (letter, code, held) = if name == "quit" { ("q", 12, NSEventModifierFlags::Command) } else { ("\u{1b}", 53, NSEventModifierFlags::empty()) };
        let letter = NSString::from_str(letter);
        let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            NSEventType::KeyDown, NSPoint::new(0.0, 0.0), held, 0.0, window.windowNumber(), None, &letter, &letter, false, code,
        );
        if let Some(event) = event {
            app.postEvent_atStart(&event, false);
        }
    }
}

impl App for Game {
    fn ui(&mut self, ui: &mut Ui, gfx: &mut Renderer) {
        let s = self.board.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if ui.shortcut(|k: &KeyPress| k.is(NamedKey::Escape)) {
            end_the_other();
            return ui.command(WindowCommand::Close);
        }
        if let Some((name, _)) = self.o.press.take_if(|(_, at)| self.began.elapsed().as_secs_f32() > *at) {
            Self::press(&name);
        }
        if s.game != self.full {
            self.fill_the_screen(s.game);
        }
        ui.animate();
        // Six tenths of the time between two pictures: a game that this computer can just play well.
        let heavy = s.game && !self.o.rehearse;
        if let Some(took) = gfx.gpu_times.last().filter(|_| heavy) {
            let wanted = 600.0 * ui.period.min(1.0 / 60.0);
            self.steps = (self.steps * (wanted / took.max(0.1)).clamp(0.9, 1.1)).clamp(4.0, 400.0);
            self.board.lock().unwrap_or_else(|e| e.into_inner()).pictures.1 += f64::from(*took);
        }
        let (size, shader) = (ui.size, self.shader);
        let mut numbers = [[0.0; 4]; PARAMS];
        numbers[0] = [if heavy { self.steps } else { 8.0 }, 0.0, 0.0, 0.0];
        ui.add(El::canvas(size.x, size.y, move |p, r| p.shader(shader, r, Default::default(), &numbers)).at(0.0, 0.0));

        let k = (size.x / 1300.0).clamp(0.6, 1.6);
        let style = |size: f32, weight: f32| TextStyle::new(size * k).weight(weight).line_height(1.25).wrap();
        let wide = (size.x * 0.72).min(1200.0);
        let panel = El::col().pad(44.0 * k).gap(18.0 * k).w(wide).at((size.x - wide) * 0.5, size.y * 0.2).radius(28.0).bg(BLACK.alpha(0.66));
        ui.with(panel, |ui| match &s.last_words {
            Some(words) => {
                ui.add(El::text("Done", style(56.0, 720.0)).color(WHITE));
                ui.add(El::text(words.clone(), style(24.0, 520.0)).color(WHITE));
                ui.add(El::text("The whole table is in \u{201c}Game Mode Test result.txt\u{201d}, next to the app. This window closes by itself, or with Escape.", style(20.0, 450.0)).color(WHITE.alpha(0.85)));
            }
            None => {
                ui.add(El::text("Does the changed voice survive behind a game?", style(46.0, 720.0)).color(WHITE));
                ui.add(El::text(s.now.clone(), style(26.0, 520.0)).color(WHITE));
                let left = s.ends.map(|t| t.saturating_duration_since(Instant::now()).as_secs() + 1);
                ui.add(El::text(left.map_or("Please wait".into(), |n| format!("{n} seconds left")), style(40.0, 680.0).tabular()).color(WHITE));
                ui.add(El::text("Press Escape to stop at any time. There is nothing else to do, no sound is played, and the microphone stays off.", style(20.0, 450.0)).color(WHITE.alpha(0.85)));
            }
        });
    }

    fn frame_done(&mut self, _: &FrameInfo) {
        let mut s = self.board.lock().unwrap_or_else(|e| e.into_inner());
        if s.game {
            s.pictures.0 += 1;
        }
    }
}

// ---- the director --------------------------------------------------------------------------------

/// Goes through the ways, writes the file after each of them, and ends the program behind the game if it hangs.
fn direct(board: &Board, bundle: &Path, rehearse: bool) {
    let show = |f: &dyn Fn(&mut Shown)| f(&mut board.lock().unwrap_or_else(|e| e.into_inner()));
    let mut report = Report { head: head(rehearse), ..Report::default() };
    let file = bundle.with_file_name(if rehearse { "Game Mode Test rehearsal.txt" } else { "Game Mode Test result.txt" });
    // Earlier results stay above.
    let earlier = std::fs::read_to_string(&file).map(|t| t + "\n").unwrap_or_default();
    let save = |r: &Report| std::fs::write(&file, format!("{earlier}{}", r.text()));
    let done = go_through(&show, board, &mut report, &save, bundle, rehearse);
    end_the_other();
    report.early = done.err().map(|e| e.to_string());
    let mut words = report.verdict().replace("RESULT: ", "");
    if let Err(e) = save(&report) {
        words += &format!(" The file could not be written: {e}.");
    }
    show(&|s| (s.game, s.last_words) = (false, Some(words.clone())));
    std::thread::sleep(Duration::from_secs_f32(LAST_WORDS));
}

type Show<'a> = &'a dyn Fn(&dyn Fn(&mut Shown));

fn go_through(show: Show, board: &Board, report: &mut Report, save: &dyn Fn(&Report) -> std::io::Result<()>, bundle: &Path, rehearse: bool) -> Fallible<()> {
    show(&|s| s.now = "Getting ready. The picture will fill the screen in a few seconds.".into());
    let mut other = Other::start(bundle, rehearse)?;
    loop {
        match other.hear(Duration::from_secs(40))?.split('\t').collect::<Vec<_>>()[..] {
            ["all"] => break,
            ["failed", key, why] => {
                if let Some(w) = plan::all().into_iter().find(|w| w.key == key) {
                    report.rows.push((w.key, Err(why.into())));
                }
            }
            _ => {}
        }
    }
    let ways: Vec<_> = plan::all().into_iter().filter(|w| report.rows.iter().all(|(k, _)| *k != w.key)).collect();
    let mut on_screen = Instant::now();
    for (i, w) in ways.iter().enumerate() {
        if w.key != BEFORE && !board.lock().unwrap_or_else(|e| e.into_inner()).game {
            show(&|s| (s.game, s.now) = (true, "Now as a game, on the whole screen.".into()));
            on_screen = Instant::now();
            // The way into full screen takes about a second, and then macOS turns Game Mode on.
            while !rehearse && crate::mac::game_mode() == Some(false) {
                match on_screen.elapsed().as_secs() {
                    0..6 => {}
                    6..30 => show(&|s| s.now = "Please click the green button at the top left, so that the picture fills the screen.".into()),
                    _ => return Err("Game Mode did not come on".into()),
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            std::thread::sleep(Duration::from_secs(1));
            show(&|s| s.pictures = (0, 0.0));
            on_screen = on_screen.max(Instant::now());
        }
        let seconds = if w.key == BEFORE { FIRST } else { EACH };
        let left = Duration::from_secs_f32(seconds + (ways.len() - i - 1) as f32 * (EACH + 0.7) + if w.key == BEFORE { 3.0 } else { 0.0 });
        show(&|s| (s.now, s.ends) = (format!("{} of {}. {}.", i + 1, ways.len(), w.name), Some(Instant::now() + left)));
        let found = other.measure(w.key, seconds);
        let broken = found.as_ref().is_err_and(|(_, broken)| *broken);
        report.rows.push((w.key, found.map_err(|(why, _)| why)));
        let (pictures, gpu) = board.lock().unwrap_or_else(|e| e.into_inner()).pictures;
        if pictures > 0 && !rehearse {
            report.game = Some((pictures as f32 / on_screen.elapsed().as_secs_f32(), (gpu / f64::from(pictures)) as f32));
        }
        save(report)?;
        if broken {
            return Err(format!("\"{}\" hung and was stopped, and the ways after it were not tried", w.name).into());
        }
    }
    report.head.push(format!("load average at the end {:.1}", load()));
    Ok(())
}

/// The program behind the game, seen from here.
struct Other {
    link: UnixStream,
    ear: BufReader<UnixStream>,
}

impl Other {
    fn start(bundle: &Path, rehearse: bool) -> Fallible<Self> {
        let at = std::env::temp_dir().join(format!("game-mode-test.{}", std::process::id()));
        let _ = std::fs::remove_file(&at);
        let door = UnixListener::bind(&at)?;
        door.set_nonblocking(true)?;
        let app = bundle.join("Contents/Helpers/Voice Behind Game.app");
        let mut words = vec!["--link".to_owned(), at.display().to_string(), "--cache".into(), bundle.with_file_name("cache").display().to_string()];
        words.extend(rehearse.then(|| "--rehearse".into()));
        let c = NSWorkspaceOpenConfiguration::configuration();
        c.setActivates(false);
        c.setAddsToRecentItems(false);
        c.setCreatesNewApplicationInstance(true);
        c.setArguments(&NSArray::from_retained_slice(&words.iter().map(|w| NSString::from_str(w)).collect::<Vec<_>>()));
        NSWorkspace::sharedWorkspace().openApplicationAtURL_configuration_completionHandler(&NSURL::fileURLWithPath(&NSString::from_str(&app.display().to_string())), &c, None);
        let asked = Instant::now();
        let link = loop {
            match door.accept() {
                Ok((link, _)) => break link,
                Err(_) if asked.elapsed() < Duration::from_secs(20) => std::thread::sleep(Duration::from_millis(20)),
                Err(e) => return Err(format!("the program with the voice did not start: {e}").into()),
            }
        };
        let _ = std::fs::remove_file(&at);
        link.set_nonblocking(false)?;
        let mut other = Self { ear: BufReader::new(link.try_clone()?), link };
        let hello = other.hear(Duration::from_secs(10))?;
        BEHIND.store(hello.strip_prefix("hello ").ok_or("the program with the voice said something odd")?.parse()?, Relaxed);
        Ok(other)
    }

    /// The next line. An error if nothing comes in time or the program has ended.
    fn hear(&mut self, patience: Duration) -> Fallible<String> {
        self.link.set_read_timeout(Some(patience))?;
        let mut line = String::new();
        match self.ear.read_line(&mut line) {
            Ok(0) => {
                BEHIND.store(0, Relaxed);
                Err("the program with the voice has ended".into())
            }
            Ok(_) => match line.trim_end().strip_prefix("broken ") {
                Some(why) => Err(why.into()),
                None => Ok(line.trim_end().into()),
            },
            Err(_) => {
                end_the_other();
                Err(format!("no sign of life for {} s", patience.as_secs()).into())
            }
        }
    }

    /// Runs one way. After an error with `true` there is nobody left to ask.
    fn measure(&mut self, key: &str, seconds: f32) -> Result<plan::Found, (String, bool)> {
        let gone = |e: Box<dyn std::error::Error>| (e.to_string(), true);
        self.link.write_all(format!("{key}\t{seconds}\n").as_bytes()).map_err(|e| gone(e.into()))?;
        let began = Instant::now();
        loop {
            let line = self.hear(PATIENCE).map_err(gone)?;
            match line.split('\t').collect::<Vec<_>>()[..] {
                ["found", _, words] => return plan::Found::of_words(words).ok_or(("an odd answer".into(), false)),
                ["failed", _, why] => return Err((why.into(), false)),
                _ if began.elapsed().as_secs_f32() > seconds + 8.0 => {
                    end_the_other();
                    return Err(("it did not come to an end".into(), true));
                }
                _ => {}
            }
        }
    }
}

fn load() -> f64 {
    let mut load = [0.0];
    // SAFETY: writes one number into the array.
    unsafe { libc::getloadavg(load.as_mut_ptr(), 1) };
    load[0]
}

fn head(rehearse: bool) -> Vec<String> {
    let said = |program: &str, words: &[&str]| std::process::Command::new(program).args(words).output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned()).unwrap_or_default();
    let mut lines = vec![
        format!("Game Mode Test, {}", said("/bin/date", &["+%Y-%m-%d %H:%M"])),
        format!("{}, macOS {}", said("/usr/sbin/sysctl", &["-n", "machdep.cpu.brand_string"]), said("/usr/bin/sw_vers", &["-productVersion"])),
        format!("load average at the start {:.1}", load()),
    ];
    if rehearse {
        lines.push("REHEARSAL without a game and without full screen: only the role is the one of Game Mode.".into());
    }
    lines
}

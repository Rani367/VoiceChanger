//! A log that stays small, and a note when the app crashed. Both stay on this computer, in one folder,
//! and hold no sound, no names of people and no paths into the user's home.
//!
//! Rules for whoever logs: never from audio threads, never what was said or typed, never names of
//! devices, voices or files. "The microphone was unplugged" is enough.

use super::{NAME, VERSION, os};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

const LARGEST: u64 = 512 * 1024;
/// Older logs that are kept: `log.1.txt` is the newest of them.
const OLD: usize = 3;
const NOTES: usize = 10;
/// Threads whose end is the end of the app. A panic elsewhere is caught, as in the voice engine, and
/// the app goes on.
const VITAL: [&str; 2] = ["main", "vc-core"];

/// Takes out what could tell who the user is.
#[derive(Clone, Default)]
pub struct Discreet {
    home: String,
    user: String,
}

impl Discreet {
    pub fn of_user() -> Self {
        Self::new(&dirs::home_dir().unwrap_or_default())
    }
    fn new(home: &Path) -> Self {
        let user = home.file_name().unwrap_or_default().to_string_lossy().into_owned();
        Self { home: home.to_string_lossy().into_owned(), user }
    }
    pub fn clean(&self, text: &str) -> String {
        // Shorter names appear inside ordinary words.
        let mut out = if self.home.len() > 1 { text.replace(&self.home, "~") } else { text.to_owned() };
        if self.user.len() > 2 {
            out = out.replace(&self.user, "<user>");
        }
        out
    }
}

/// UTC, as `2026-12-22 14:03:59`.
pub fn date(t: SystemTime) -> String {
    let s = t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    // Days to a date, after Howard Hinnant's "chrono-compatible low-level date algorithms".
    let z = s / 86_400 + 719_468;
    let (era, day) = (z / 146_097, z % 146_097);
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let m = (5 * day + 2) / 153;
    let (month, day) = (if m < 10 { m + 3 } else { m - 9 }, day - (153 * m + 2) / 5 + 1);
    let year = year + era * 400 + u64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}", s / 3600 % 24, s / 60 % 60, s % 60)
}

struct Log {
    folder: PathBuf,
    discreet: Discreet,
    /// The open file and its size.
    file: Mutex<Option<(fs::File, u64)>>,
}

impl Log {
    fn path(&self, i: usize) -> PathBuf {
        self.folder.join(if i == 0 { "log.txt".into() } else { format!("log.{i}.txt") })
    }

    fn write(&self, line: &str) {
        let mut slot = self.file.lock().unwrap_or_else(|e| e.into_inner());
        if slot.as_ref().is_some_and(|(_, size)| *size > LARGEST) {
            *slot = None;
            for i in (0..OLD).rev() {
                let _ = fs::rename(self.path(i), self.path(i + 1));
            }
        }
        if slot.is_none() {
            let file = fs::OpenOptions::new().create(true).append(true).open(self.path(0));
            *slot = file.and_then(|f| f.metadata().map(|m| (f, m.len()))).ok();
        }
        if let Some((file, size)) = slot.as_mut() {
            // A full disk is no reason to disturb anyone.
            let _ = file.write_all(line.as_bytes());
            *size += line.len() as u64;
        }
    }
}

impl log::Log for Log {
    fn enabled(&self, m: &log::Metadata<'_>) -> bool {
        let ours = m.target().starts_with("vc_") || m.target().starts_with("voice_changer");
        m.level() <= if ours { log::Level::Info } else { log::Level::Warn }
    }
    fn log(&self, r: &log::Record<'_>) {
        if self.enabled(r.metadata()) {
            let text = self.discreet.clean(&r.args().to_string());
            self.write(&format!("{} {:5} {}: {text}\n", date(SystemTime::now()), r.level(), r.target()));
        }
    }
    fn flush(&self) {}
}

/// Starts the log and the notes about crashes. Returns the note about a crash of the last run.
pub fn start(folder: &Path) -> Option<PathBuf> {
    let _ = fs::create_dir_all(folder);
    let found = last_crash(folder);
    let log = Log { folder: folder.into(), discreet: Discreet::of_user(), file: Mutex::default() };
    if log::set_logger(Box::leak(Box::new(log))).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
        log::info!("{NAME} {VERSION} starts on {}", os::version());
    }
    let (folder, before) = (folder.to_owned(), std::panic::take_hook());
    std::panic::set_hook(Box::new(move |info| {
        before(info);
        let thread = std::thread::current().name().unwrap_or("unnamed").to_owned();
        let what = info.payload_as_str().unwrap_or("unknown");
        let place = info.location().map(|l| l.to_string()).unwrap_or_default();
        let trace = std::backtrace::Backtrace::force_capture();
        note(&folder, VITAL.contains(&thread.as_str()), &format!("Thread: {thread}\nWhat: {what}\nWhere: {place}\n\n{trace}\n"));
    }));
    found
}

/// Writes down what went wrong. `fatal`: the app ends with it, so the next start mentions it.
pub fn note(folder: &Path, fatal: bool, text: &str) {
    let discreet = Discreet::of_user();
    let when = date(SystemTime::now());
    let kind = if fatal { "crash" } else { "fault" };
    let name = format!("{kind} {}.txt", when.replace(':', "."));
    let recent = fs::read_to_string(folder.join("log.txt")).unwrap_or_default();
    let recent: Vec<&str> = recent.lines().rev().take(30).collect();
    let recent: String = recent.into_iter().rev().map(|l| format!("{l}\n")).collect();
    let head = format!("{NAME} {VERSION}, {}\n{when} UTC\n", os::version());
    let _ = fs::write(folder.join(name), discreet.clean(&format!("{head}{text}\nThe last lines of the log:\n{recent}")));
    let mut notes = notes(folder);
    notes.sort();
    for (_, old) in notes.iter().rev().skip(NOTES) {
        let _ = fs::remove_file(old);
    }
}

/// Our notes with the time they were written.
fn notes(folder: &Path) -> Vec<(SystemTime, PathBuf)> {
    let files = fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path());
    files.filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("crash ") || n.to_string_lossy().starts_with("fault "))).filter_map(|p| Some((p.metadata().ok()?.modified().ok()?, p))).collect()
}

/// The newest note, ours or the system's, about a crash since the app started last. Only evidence
/// counts: a missing goodbye also happens when the computer is switched off.
fn last_crash(folder: &Path) -> Option<PathBuf> {
    let mark = folder.join("last-start");
    let since = mark.metadata().and_then(|m| m.modified()).ok();
    // Not empty: Windows does not call it a change when nothing replaces nothing, and the same crash would be told at every start.
    let _ = fs::write(&mark, date(SystemTime::now()));
    let since = since?;
    let ours = notes(folder).into_iter().filter(|(_, p)| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("crash ")));
    ours.chain(os::crash_reports()).filter(|(t, _)| *t >= since).max().map(|(_, p)| p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::folders::Temp;
    use std::time::Duration;

    #[test]
    fn dates() {
        let at = |s| date(UNIX_EPOCH + Duration::from_secs(s));
        assert_eq!(at(0), "1970-01-01 00:00:00");
        assert_eq!(at(951_782_399), "2000-02-28 23:59:59");
        assert_eq!(at(951_782_400), "2000-02-29 00:00:00");
        assert_eq!(at(1_798_675_199), "2026-12-30 23:59:59");
        assert_eq!(at(4_107_542_400), "2100-03-01 00:00:00");
    }

    #[test]
    fn nobody_is_named() {
        let d = Discreet::new(Path::new("/Users/sam.doe"));
        assert_eq!(d.clean("cannot open /Users/sam.doe/Music/a.wav for sam.doe"), "cannot open ~/Music/a.wav for <user>");
        assert_eq!(Discreet::new(Path::new("/")).clean("a/b"), "a/b");
        assert_eq!(Discreet::new(Path::new("/home/al")).clean("total /home/al/x"), "total ~/x");
    }

    #[test]
    fn logs_rotate_and_stay_small() {
        let t = Temp::new("logs");
        let log = Log { folder: t.0.clone(), discreet: Discreet::default(), file: Mutex::default() };
        let line = format!("{}\n", "x".repeat(9_999));
        for _ in 0..400 {
            log.write(&line);
        }
        let mut files: Vec<_> = fs::read_dir(&t.0).unwrap().map(|e| e.unwrap()).collect();
        files.sort_by_key(|f| f.file_name());
        assert_eq!(files.iter().map(|f| f.file_name().into_string().unwrap()).collect::<Vec<_>>(), ["log.1.txt", "log.2.txt", "log.3.txt", "log.txt"]);
        assert!(files.iter().all(|f| f.metadata().unwrap().len() <= LARGEST + 10_000));
    }

    #[test]
    fn a_crash_is_mentioned_once() {
        let t = Temp::new("crash");
        assert_eq!(last_crash(&t.0), None, "the first start ever");
        note(&t.0, false, "caught");
        assert_eq!(last_crash(&t.0), None, "the app went on after that one");
        note(&t.0, true, "What: test");
        // Files on Windows get their time from a clock that ticks 64 times a second. Nobody starts the app again that soon.
        std::thread::sleep(Duration::from_millis(40));
        let found = last_crash(&t.0).unwrap();
        let text = fs::read_to_string(&found).unwrap();
        assert!(text.contains(NAME) && text.contains("What: test"), "{text}");
        assert_eq!(last_crash(&t.0), None);
        for i in 0..NOTES + 5 {
            fs::write(t.0.join(format!("crash {i}.txt")), "").unwrap();
        }
        note(&t.0, true, "one more");
        assert_eq!(notes(&t.0).len(), NOTES);
    }
}

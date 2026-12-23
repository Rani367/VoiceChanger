//! One app at a time. A second start hands its files to the first one, which shows its window.
//!
//! Who is the first is decided by a lock on a file, which the system gives back however the program ends. The address by
//! itself does not tell: on macOS it stays on the disk when a program ends, and then two starts at the same moment would
//! both take it over. A program that is about to end answers no more, so whoever opens the app in that moment gets a new one.

use super::ID;
use interprocess::local_socket::{Listener, ListenerOptions, Name, Stream, prelude::*};
use std::{
    fs::{File, TryLockError},
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering::Relaxed},
    time::{Duration, Instant},
};

/// Ends a message. Never part of UTF-8 text.
const END: u8 = 0xFF;

/// Saving takes five seconds at most, see [`vc_core::Core`], and then the program is gone.
const PATIENCE: Duration = Duration::from_secs(8);

/// This program is about to end.
static ENDS: AtomicBool = AtomicBool::new(false);

/// From now on no other start is told that the app is here.
pub fn ends() {
    ENDS.store(true, Relaxed);
}

/// Names the app that works with this data folder, however its path is written.
fn key(data: &Path) -> String {
    let data = data.canonicalize().unwrap_or(data.into());
    let hash = data.to_string_lossy().bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3));
    format!("{ID}-{hash:x}")
}

/// Its address.
fn name(data: &Path) -> io::Result<Name<'static>> {
    #[cfg(unix)]
    // A folder only this user can enter; addresses may have about 100 characters.
    return std::env::temp_dir().join(key(data)).to_fs_name::<interprocess::local_socket::GenericFilePath>();
    #[cfg(not(unix))]
    key(data).to_ns_name::<interprocess::local_socket::GenericNamespaced>()
}

/// The right to be the only one, for as long as this lives or the program runs. `None`: another one has it.
fn lock(data: &Path) -> io::Result<Option<File>> {
    // Not beside the address: the system tidies up its folder for temporary files.
    std::fs::create_dir_all(data)?;
    // Windows refuses to lock a file that is open for appending only.
    let file = File::options().read(true).append(true).create(true).open(data.join(".in-use"))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

/// Where later starts call, and the lock that makes us the first.
pub struct Post {
    listener: Listener,
    _lock: Option<File>,
}

pub enum Claim {
    /// We are the first. Without a listener if the system refuses one: then we run, but alone.
    First(Option<Post>),
    /// Another one took the files over.
    Second,
}

/// `quiet`: if another one runs, leave it alone, also its window.
pub fn claim(data: &Path, files: &[PathBuf], quiet: bool) -> Claim {
    let started = Instant::now();
    loop {
        if hand_over(data, files, quiet).is_ok() {
            return Claim::Second;
        }
        let lock = match lock(data) {
            // Another start is a moment ahead of us, or the app is just ending.
            Ok(None) if started.elapsed() < PATIENCE => {
                std::thread::sleep(Duration::from_millis(30));
                continue;
            }
            Ok(lock) => lock,
            Err(e) => {
                log::warn!("two starts at the same moment will not find each other: {e}");
                None
            }
        };
        // Whatever is at the address was left behind.
        let listener = name(data).and_then(|n| ListenerOptions::new().name(n).try_overwrite(true).create_sync());
        let listener = listener.inspect_err(|e| log::warn!("starts will not find each other: {e}")).ok();
        return Claim::First(listener.map(|listener| Post { listener, _lock: lock }));
    }
}

fn hand_over(data: &Path, files: &[PathBuf], quiet: bool) -> io::Result<()> {
    let mut s = BufReader::new(Stream::connect(name(data)?)?);
    if quiet {
        // Somebody answered. A call without a message means nothing.
        return Ok(());
    }
    let text = files.iter().map(|f| f.to_string_lossy()).collect::<Vec<_>>().join("\0");
    s.get_mut().write_all(&[text.as_bytes(), &[END]].concat())?;
    let mut answer = String::new();
    s.take(32).read_line(&mut answer)?;
    // Windows lets a program come to the front only if the one in front allows it. That is us.
    super::os::allow_front(answer.trim().parse().map_err(io::Error::other)?);
    // Now it may.
    Ok(())
}

/// Calls `opened` with the files of every later start, for as long as the app runs.
pub fn listen(post: Post, opened: impl Fn(Vec<PathBuf>) + Send + 'static) {
    listen_until(&ENDS, post, opened)
}

fn listen_until(ends: &'static AtomicBool, post: Post, opened: impl Fn(Vec<PathBuf>) + Send + 'static) {
    let serve = move || {
        // All of it, or the lock would be given back here.
        let Post { listener, _lock } = post;
        for s in listener.incoming().flatten() {
            if ends.load(Relaxed) {
                // Whoever calls hears nothing and tries again.
                continue;
            }
            if let Ok(files) = receive(s) {
                opened(files);
            }
        }
    };
    let _ = std::thread::Builder::new().name("instance".into()).spawn(serve);
}

fn receive(s: Stream) -> io::Result<Vec<PathBuf>> {
    let mut s = BufReader::new(s);
    let mut text = Vec::new();
    s.by_ref().take(1 << 20).read_until(END, &mut text)?;
    if text.pop() != Some(END) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    writeln!(s.get_mut(), "{}", std::process::id())?;
    let text = String::from_utf8(text).map_err(io::Error::other)?;
    Ok(text.split('\0').filter(|f| !f.is_empty()).map(PathBuf::from).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::folders::Temp;
    use std::sync::mpsc::channel;

    #[test]
    fn the_second_start_hands_over_its_files() {
        let t = Temp::new("instance");
        let Claim::First(Some(l)) = claim(&t.0, &[], false) else { panic!("not the first") };
        let (tx, rx) = channel();
        listen(l, move |f| tx.send(f).unwrap());
        for files in [vec![], vec![PathBuf::from("/a b/ä.wav"), PathBuf::from("/c\nd.flac")]] {
            assert!(matches!(claim(&t.0, &files, false), Claim::Second));
            assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), files);
        }
        assert!(matches!(claim(&t.0, &[], true), Claim::Second));
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err(), "a quiet start says nothing");
        // Another data folder is another app.
        assert!(matches!(claim(&t.0.join("other"), &[], false), Claim::First(Some(_))));
    }

    /// Two copies would empty each other's bin and overwrite each other's settings.
    #[test]
    fn the_same_folder_under_another_name_is_the_same_app() {
        let t = Temp::new("names");
        std::fs::create_dir(t.0.join("a")).unwrap();
        let Claim::First(Some(l)) = claim(&t.0, &[], false) else { panic!("not the first") };
        listen(l, |_| ());
        assert!(matches!(claim(&t.0.join("a/.."), &[], true), Claim::Second));
    }

    /// Whoever cannot lock is not kept waiting, and still finds the first one.
    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_locked() {
        use std::os::unix::fs::PermissionsExt;
        for (name, file) in [("without a lock", false), ("with the lock of somebody else", true)] {
            let t = Temp::new(name);
            let mode = |p: &Path, m| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
            if file {
                std::fs::write(t.0.join(".in-use"), "").unwrap();
                mode(&t.0.join(".in-use"), 0o000);
            }
            mode(&t.0, 0o500);
            let started = Instant::now();
            let first = claim(&t.0, &[], false);
            let took = started.elapsed();
            mode(&t.0, 0o700);
            let Claim::First(Some(l)) = first else { panic!("{name}: not the first") };
            assert!(took < Duration::from_millis(500), "{name}: {took:?}");
            listen(l, |_| ());
            assert!(matches!(claim(&t.0, &[], false), Claim::Second), "{name}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_crash_does_not_block_the_next_start() {
        let t = Temp::new("corpse");
        let Claim::First(Some(mut l)) = claim(&t.0, &[], false) else { panic!("not the first") };
        // As if the process had died, or had ended in its own way: the address stays, nobody answers.
        l.listener.do_not_reclaim_name_on_drop();
        drop(l);
        assert!(name(&t.0).is_ok() && std::env::temp_dir().join(key(&t.0)).exists());
        let started = Instant::now();
        assert!(matches!(claim(&t.0, &[], false), Claim::First(Some(_))));
        // It used to wait a second for an answer, at every single start.
        assert!(started.elapsed() < Duration::from_millis(500), "{:?}", started.elapsed());
    }

    /// Opened again while the old one still saves: it must not vanish into a program that is about to end.
    #[test]
    fn a_program_that_ends_does_not_answer() {
        static LEAVES: AtomicBool = AtomicBool::new(false);
        let t = Temp::new("leaving");
        let Claim::First(Some(l)) = claim(&t.0, &[], false) else { panic!("not the first") };
        let (tx, rx) = channel();
        listen_until(&LEAVES, l, move |f| tx.send(f).unwrap());
        assert!(matches!(claim(&t.0, &[], false), Claim::Second));
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        LEAVES.store(true, Relaxed);
        for _ in 0..3 {
            assert!(hand_over(&t.0, &["/a.wav".into()], false).is_err());
        }
        assert!(rx.try_recv().is_err());
        assert!(matches!(lock(&t.0), Ok(None)), "it is still there, so the next one waits");
    }

    /// Whatever is left behind, only one of many starts at the same moment is the first.
    #[cfg(unix)]
    #[test]
    fn many_starts_at_once() {
        for round in 0..20 {
            let t = Temp::new(&format!("many-{round}"));
            let Claim::First(Some(mut l)) = claim(&t.0, &[], false) else { panic!("not the first") };
            l.listener.do_not_reclaim_name_on_drop();
            drop(l);
            let go = std::sync::Barrier::new(6);
            let firsts = std::thread::scope(|s| {
                let one = || {
                    go.wait();
                    match claim(&t.0, &[], false) {
                        Claim::First(post) => {
                            listen(post.expect("an address"), |_| ());
                            1
                        }
                        Claim::Second => 0,
                    }
                };
                let all: Vec<_> = (0..6).map(|_| s.spawn(one)).collect();
                all.into_iter().map(|t| t.join().unwrap()).sum::<usize>()
            });
            assert_eq!(firsts, 1, "round {round}");
        }
    }
}

//! One app at a time. A second start hands its files to the first one, which shows its window.

use super::ID;
use interprocess::local_socket::{Listener, ListenerOptions, Name, Stream, prelude::*};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

/// Ends a message. Never part of UTF-8 text.
const END: u8 = 0xFF;

/// The address of the app that works with this data folder.
fn name(data: &Path) -> io::Result<Name<'static>> {
    let hash = data.to_string_lossy().bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3));
    #[cfg(unix)]
    // A folder only this user can enter; addresses may have about 100 characters.
    return std::env::temp_dir().join(format!("{ID}-{hash:x}")).to_fs_name::<interprocess::local_socket::GenericFilePath>();
    #[cfg(not(unix))]
    format!("{ID}-{hash:x}").to_ns_name::<interprocess::local_socket::GenericNamespaced>()
}

pub enum Claim {
    /// We are the first. Without a listener if the system refuses one: then we run, but alone.
    First(Option<Listener>),
    /// Another one took the files over.
    Second,
}

/// `quiet`: if another one runs, leave it alone, also its window.
pub fn claim(data: &Path, files: &[PathBuf], quiet: bool) -> Claim {
    let listen = |over: bool| ListenerOptions::new().name(name(data)?).try_overwrite(over).create_sync();
    for _ in 0..20 {
        if hand_over(data, files, quiet).is_ok() {
            return Claim::Second;
        }
        match listen(false) {
            Ok(l) => return Claim::First(Some(l)),
            // Left behind by a crash, or another start is a moment ahead of us.
            Err(e) if e.kind() == io::ErrorKind::AddrInUse => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => {
                log::warn!("starts will not find each other: {e}");
                return Claim::First(None);
            }
        }
    }
    Claim::First(listen(true).inspect_err(|e| log::warn!("starts will not find each other: {e}")).ok())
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
pub fn listen(l: Listener, opened: impl Fn(Vec<PathBuf>) + Send + 'static) {
    let serve = move || {
        for s in l.incoming().flatten() {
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

    #[cfg(unix)]
    #[test]
    fn a_crash_does_not_block_the_next_start() {
        let t = Temp::new("corpse");
        let Claim::First(Some(mut l)) = claim(&t.0, &[], false) else { panic!("not the first") };
        // As if the process had died: the address stays, nobody answers.
        l.do_not_reclaim_name_on_drop();
        drop(l);
        assert!(matches!(claim(&t.0, &[], false), Claim::First(Some(_))));
    }
}

//! VB-CABLE on Windows as plain data: where it comes from, the commands that fetch it, how its files
//! and its publisher are recognised, how errors read. Nothing here calls Windows, so it is tested on
//! every system.

use std::path::{Path, PathBuf};

/// Our own microphone on macOS, as `driver/` names it.
pub const OWN_MIC: &str = "Voice Changer Mic";

/// Its page: explanation, licence, donation, download.
pub const PAGE: &str = "https://vb-audio.com/Cable/";
/// The current package according to that page on 22 December 2026, 1.3 MB. When VB-Audio replaces it,
/// loading fails with a message that leads to the page, and a package from there can be used.
pub const PACKAGE: &str = "https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack46.zip";
/// Many times the size today. Something larger is not what we asked for.
const LARGEST: u32 = 20_000_000;

/// A program with its arguments.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub program: PathBuf,
    pub args: Vec<String>,
}

impl Line {
    fn new(program: PathBuf, args: &[&str]) -> Self {
        Self { program, args: args.iter().map(|a| a.to_string()).collect() }
    }
}

/// `system` is the folder System32: with full paths nobody can slip in a program of the same name.
/// Both programs have been part of Windows since 2018.
pub fn fetch(system: &Path, to: &Path) -> Line {
    let (to, largest) = (to.to_string_lossy(), LARGEST.to_string());
    Line::new(
        system.join("curl.exe"),
        &[
            // No settings from the user's home folder.
            "--disable", "--silent", "--show-error", "--fail", "--location", "--max-redirs", "3", "--proto", "=https", "--proto-redir", "=https", "--connect-timeout",
            "20", "--max-time", "300", "--max-filesize", &largest, "--output", &to, PACKAGE,
        ],
    )
}
pub fn unpack(system: &Path, package: &Path, to: &Path) -> Line {
    Line::new(system.join("tar.exe"), &["-x", "-f", &package.to_string_lossy(), "-C", &to.to_string_lossy()])
}

/// What to say when `curl` ended with this code.
pub fn fetch_error(code: Option<i32>) -> String {
    match code {
        // The server answered with an error.
        Some(22) => "VB-Audio no longer offers this file. Get VB-CABLE from its page, then choose the file here.".into(),
        Some(5 | 6 | 7 | 28 | 35 | 52 | 56) => "vb-audio.com cannot be reached. Check your internet connection and try again.".into(),
        Some(23) => "The file could not be saved. Is the disk full?".into(),
        _ => "VB-CABLE could not be loaded. Get it from its page, then choose the file here.".into(),
    }
}

/// The setup program among the files of the package. Pack46 also serves ARM computers; how it names
/// that file is not documented, so a name with "arm" is preferred there and avoided elsewhere.
pub fn setup_among<'a>(files: impl IntoIterator<Item = &'a str>, arm: bool) -> Option<&'a str> {
    let rank = |f: &str| {
        let f = f.to_ascii_lowercase();
        let setup = f.starts_with("vbcable_setup") && f.ends_with(".exe");
        match (f.contains("arm"), f.contains("x64")) {
            _ if !setup => 0,
            (true, _) => if arm { 3 } else { 0 },
            (_, true) => 2,
            _ => 1,
        }
    };
    files.into_iter().map(|f| (rank(f), f)).filter(|(r, _)| *r > 0).max_by_key(|(r, _)| *r).map(|(_, f)| f)
}

/// Whether a certificate that Windows trusts belongs to VB-Audio. That is one man: the setup of 2015 (Pack43) is signed by
/// "Vincent Burel", and that of Pack46 by "BUREL VINCENT Entrepreneur individuel", as read on 22 December 2026. With
/// another name nothing is started, and the message shows it.
pub fn is_genuine(publisher: &str) -> bool {
    let name = publisher.to_lowercase();
    // French for a business of one person, which its owner has to add since 2022.
    let mut words: Vec<&str> = name.split(|c: char| !c.is_alphanumeric()).filter(|w| !["", "entrepreneur", "individuel", "ei"].contains(w)).collect();
    words.sort_unstable();
    words == ["burel", "vincent"] || name.starts_with("vb-audio") || name.starts_with("vb audio")
}

/// Names of devices that belong to a cable rather than to a room.
pub fn is_cable(name: &str) -> bool {
    name == OWN_MIC || name.contains("VB-Audio Virtual Cable") || name.starts_with("CABLE ")
}

/// Whether the entry of a program in the list of installed apps is VB-CABLE, by its key or its name.
/// Several uninstaller guides list the key as `VB:VBCABLE {87459874-1236-4469}`.
pub fn is_installed_entry(key: &str, name: &str) -> bool {
    let is = |s: &str| s.to_uppercase().contains("VBCABLE");
    is(key) || is(name)
}

/// The setup of VB-CABLE in the command that Windows keeps for removing it: a path, perhaps in quotes, perhaps with options.
pub fn setup_in(command: &str) -> Option<PathBuf> {
    let command = command.trim();
    let path = match command.strip_prefix('"') {
        Some(rest) => rest.split('"').next()?,
        None => &command[..command.to_ascii_lowercase().find(".exe")? + 4],
    };
    let name = path.rsplit(['\\', '/']).next()?;
    setup_among([name], false)?;
    Some(path.into())
}

/// What Windows' switches for the microphone add up to: the whole computer, this user, this user's
/// desktop programs. Not documented; everybody reads them, and Settings writes them.
pub fn microphone_allowed(switches: [Option<&str>; 3]) -> vc_core::Permission {
    if switches.contains(&Some("Deny")) {
        vc_core::Permission::Denied
    } else if switches[1..].iter().all(|s| *s == Some("Allow")) {
        vc_core::Permission::Granted
    } else {
        vc_core::Permission::Unknown
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vc_core::Permission::*;

    #[test]
    fn command_lines() {
        let system = Path::new("C:/Windows/System32");
        let l = fetch(system, Path::new("C:/Temp/a b/cable.zip"));
        assert_eq!(l.program, system.join("curl.exe"));
        assert_eq!(l.args.first().unwrap(), "--disable", "only works in the first place");
        assert_eq!(l.args.last().unwrap(), PACKAGE);
        let after = |name: &str| &l.args[l.args.iter().position(|a| a == name).unwrap() + 1];
        assert_eq!((after("--output"), after("--proto"), after("--proto-redir")), (&"C:/Temp/a b/cable.zip".to_string(), &"=https".to_string(), &"=https".to_string()));
        assert!(PACKAGE.starts_with("https://download.vb-audio.com/"));
        let l = unpack(system, Path::new("a.zip"), Path::new("out"));
        assert_eq!((l.program, l.args), (system.join("tar.exe"), ["-x", "-f", "a.zip", "-C", "out"].map(String::from).to_vec()));
    }

    /// The options exist: curl reads them, then refuses the address before it opens a connection.
    #[cfg(target_os = "macos")]
    #[test]
    fn curl_understands_the_options() {
        let mut l = fetch(Path::new("/usr/bin"), Path::new("/dev/null"));
        *l.args.last_mut().unwrap() = "http://localhost:1/".into();
        let out = std::process::Command::new("/usr/bin/curl").args(&l.args).output().unwrap();
        assert_eq!(out.status.code(), Some(1), "unsupported protocol: {}", String::from_utf8_lossy(&out.stderr));
    }

    #[test]
    fn the_right_setup() {
        let old = ["readme.txt", "VBCABLE_ControlPanel.exe", "VBCABLE_Setup.exe", "VBCABLE_Setup_x64.exe", "vbMmeCable64_win10.inf"];
        assert_eq!(setup_among(old, false), Some("VBCABLE_Setup_x64.exe"));
        assert_eq!(setup_among(old, true), Some("VBCABLE_Setup_x64.exe"));
        let new = ["VBCABLE_Setup.exe", "VBCABLE_Setup_ARM64.exe", "VBCABLE_Setup_x64.exe"];
        assert_eq!(setup_among(new, false), Some("VBCABLE_Setup_x64.exe"));
        assert_eq!(setup_among(new, true), Some("VBCABLE_Setup_ARM64.exe"));
        assert_eq!(setup_among(["setup.exe", "VBCABLE_Setup_x64.exe.txt"], false), None);
    }

    #[test]
    fn publishers() {
        // The second one is what Windows says about the setup of Pack46.
        for ok in ["Vincent Burel", "BUREL VINCENT Entrepreneur individuel", "VB-Audio Software"] {
            assert!(is_genuine(ok), "{ok}");
        }
        for no in ["", "Vincent", "Vincent Burel Fans Ltd", "Entrepreneur individuel", "Vincent Dupont Entrepreneur individuel", "Not VB-Audio", "Microsoft Windows"] {
            assert!(!is_genuine(no), "{no}");
        }
    }

    #[test]
    fn names() {
        assert!(is_cable("CABLE Input (VB-Audio Virtual Cable)") && is_cable("CABLE Output (VB-Audio Virtual Cable)") && is_cable(OWN_MIC));
        assert!(!is_cable("Speakers (Realtek(R) Audio)"));
        assert!(is_installed_entry("VB:VBCABLE {87459874-1236-4469}", "") && is_installed_entry("x", "VBCABLE, The Virtual Audio Cable"));
        assert!(!is_installed_entry("VB:VBHIFI {87459874-1236-4469}", "VB-Audio Hi-Fi Cable"));
    }

    #[test]
    fn the_setup_that_removes_it() {
        let path = Some(PathBuf::from(r"C:\Program Files\VB\CABLE\VBCABLE_Setup_x64.exe"));
        for command in [r"C:\Program Files\VB\CABLE\VBCABLE_Setup_x64.exe", r#""C:\Program Files\VB\CABLE\VBCABLE_Setup_x64.exe" -u"#, r"C:\Program Files\VB\CABLE\VBCABLE_Setup_x64.exe -u "] {
            assert_eq!(setup_in(command), path, "{command}");
        }
        for other in ["", "\"", r"MsiExec.exe /X{87459874}", r#"C:\Windows\System32\cmd.exe /c "VBCABLE_Setup_x64.exe""#] {
            assert_eq!(setup_in(other), None, "{other}");
        }
    }

    #[test]
    fn microphone_switches() {
        let (yes, no) = (Some("Allow"), Some("Deny"));
        assert_eq!(microphone_allowed([yes, yes, yes]), Granted);
        assert_eq!(microphone_allowed([None, yes, yes]), Granted);
        for denied in [[no, yes, yes], [yes, no, yes], [yes, yes, no], [None, None, no]] {
            assert_eq!(microphone_allowed(denied), Denied);
        }
        assert_eq!(microphone_allowed([None, None, None]), Unknown);
        assert_eq!(microphone_allowed([yes, yes, None]), Unknown);
    }
}

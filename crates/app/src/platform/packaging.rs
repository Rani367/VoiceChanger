//! What can be checked about the files in packaging/ without building an app or an installer.

use super::*;
use vc_core::codec::READABLE;

const PLIST: &str = include_str!("../../../../packaging/macos/Info.plist");
const MANIFEST: &str = include_str!("../../../../packaging/windows/app.manifest");
const SETUP: &str = include_str!("../../../../packaging/windows/setup.iss");
const BUNDLE: &str = include_str!("../../../../packaging/macos/bundle.sh");
const ICO: &[u8] = include_bytes!("../../../../packaging/windows/app.ico");
const ICNS: &[u8] = include_bytes!("../../../../packaging/macos/AppIcon.icns");
const DRIVER: &str = include_str!("../../../../driver/Info.plist");

/// The words between `@` signs, or whatever else encloses them.
fn between<'a>(text: &'a str, open: &str, close: &str) -> Vec<&'a str> {
    text.split(open).skip(1).filter_map(|t| t.split_once(close)).map(|(t, _)| t).collect()
}

/// Text after `<key>`, up to the end of the next string.
fn plist<'a>(text: &'a str, key: &str) -> &'a str {
    let after = text.split_once(&format!("<key>{key}</key>")).unwrap_or_else(|| panic!("no {key}")).1;
    between(after, "<string>", "</string>")[0]
}

/// Every tag that opens also closes, in the right order.
fn well_formed(xml: &str) {
    let mut open = Vec::new();
    for t in between(&xml.replace("<!--", "<!").replace("-->", ">"), "<", ">") {
        match t.as_bytes()[0] {
            b'?' | b'!' => {}
            b'/' => assert_eq!(open.pop(), Some(t[1..].to_owned()), "{t}"),
            _ if t.ends_with('/') => {}
            _ => open.push(t.split_whitespace().next().unwrap().to_owned()),
        }
    }
    assert_eq!(open, [""; 0]);
}

#[test]
fn info_plist() {
    well_formed(PLIST);
    let mut filled: Vec<&str> = PLIST.split('@').filter(|w| !w.is_empty() && w.bytes().all(|b| b.is_ascii_uppercase())).collect();
    filled.sort_unstable();
    filled.dedup();
    assert_eq!(filled, ["COPYRIGHT", "ID", "NAME", "PROGRAM", "VERSION"]);
    assert!(filled.iter().all(|w| BUNDLE.contains(&format!("@{w}@"))), "bundle.sh fills in every one");
    for (key, value) in [("CFBundleDisplayName", "@NAME@"), ("CFBundleIdentifier", "@ID@"), ("CFBundleExecutable", "@PROGRAM@"), ("CFBundleIconFile", "AppIcon"), ("LSHandlerRank", "Alternate")] {
        assert_eq!(plist(PLIST, key), value);
    }
    // The user reads this in the system's question.
    let why = plist(PLIST, "NSMicrophoneUsageDescription");
    assert!(why.ends_with('.') && why.len() < 100 && !why.contains('!'), "{why}");
    // `NSView.displayLink` in vc-ui, and what bundle.sh compiles for.
    assert_eq!(plist(PLIST, "LSMinimumSystemVersion"), "14.0");
    assert!(BUNDLE.contains("MACOSX_DEPLOYMENT_TARGET=14.0"));
}

#[test]
fn manifest() {
    well_formed(MANIFEST);
    for (tag, value) in [("dpiAwareness", "PerMonitorV2, PerMonitor"), ("dpiAware", "true/pm"), ("longPathAware", "true"), ("activeCodePage", "UTF-8")] {
        let found = between(MANIFEST, &format!("<{tag} "), &format!("</{tag}>"));
        assert_eq!(found.first().and_then(|t| t.split_once('>')).map(|t| t.1), Some(value), "{tag}");
    }
    assert!(MANIFEST.contains("level=\"asInvoker\""), "never as administrator");
    assert!(MANIFEST.contains("Microsoft.Windows.Common-Controls"));
}

#[test]
fn installer() {
    // It reads the names from app.env instead of repeating them.
    for key in ["NAME", "MAKER", "ID", "FOLDER", "PROGRAM"] {
        assert!(!setting(ENV, key).is_empty());
        let line = format!("#if Copy(Line, 1, {}) == '{key}=\"'", key.len() + 2);
        assert!(SETUP.contains(&line), "{line}");
        let cut = format!("Copy(Line, {}, Len(Line) - {})", key.len() + 3, key.len() + 3);
        assert!(SETUP.contains(&cut), "{cut}");
    }
    assert_eq!(SETUP.lines().filter(|l| !l.starts_with(';') && l.contains(NAME)).count(), 0, "a name that is written twice");
    assert!(SETUP.contains("PrivilegesRequired=lowest"));
    // What the app may leave in the registry is what the installer takes away: see windows.rs.
    assert!(SETUP.contains(r#"Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "{#Folder}"; Flags: dontcreatekey uninsdeletevalue"#));
    let types = between(SETUP, r#"\SupportedTypes"; ValueType: string; ValueName: "."#, "\"");
    assert!(types.len() > 5 && types.iter().all(|t| READABLE.contains(t)), "{types:?}");
}

#[test]
fn icons() {
    assert_eq!(&ICNS[..4], b"icns");
    let u16_at = |i: usize| u16::from_le_bytes([ICO[i], ICO[i + 1]]) as usize;
    let u32_at = |i: usize| u32::from_le_bytes([ICO[i], ICO[i + 1], ICO[i + 2], ICO[i + 3]]) as usize;
    assert_eq!((u16_at(0), u16_at(2)), (0, 1), "an icon file");
    let sizes: Vec<usize> = (0..u16_at(4))
        .map(|i| {
            let entry = 6 + 16 * i;
            let (bytes, at) = (u32_at(entry + 8), u32_at(entry + 12));
            assert!(at + bytes <= ICO.len());
            let side = if ICO[entry] == 0 { 256 } else { ICO[entry] as usize };
            if side < 256 {
                assert_eq!((u32_at(at), u32_at(at + 4), u32_at(at + 8), u16_at(at + 14)), (40, side, side * 2, 32));
                assert_eq!(bytes, 40 + side * side * 4 + side.div_ceil(32) * 4 * side);
            } else {
                assert_eq!(&ICO[at + 1..at + 4], b"PNG");
            }
            side
        })
        .collect();
    // Taskbar, tray, desktop and Explorer at 100 to 250 %.
    assert_eq!(sizes, [16, 20, 24, 32, 40, 48, 64, 128, 256]);
}

#[test]
fn the_driver_is_the_one_we_look_for() {
    assert_eq!(plist(DRIVER, "CFBundleName"), cable::OWN_MIC);
    assert!(plist(DRIVER, "CFBundleVersion").parse::<u32>().is_ok(), "compared as a number");
    for script in [include_str!("driver_install.sh"), include_str!("driver_remove.sh")] {
        assert!(script.contains(plist(DRIVER, "CFBundleIdentifier")));
    }
}

//! Where everything is: next to the program when it is installed, in the project while it is built.

use super::FOLDER;
use std::path::{Path, PathBuf};
use vc_voice::runtime::Places;

/// Set by the scripts in packaging/. A packed app must not contain paths of the computer that built it.
const PACKED: bool = option_env!("VC_PACKED").is_some();

#[derive(Clone, Debug, PartialEq)]
pub struct Folders {
    /// The app as people see it: `Voice Changer.app` or `voice-changer.exe`.
    pub program: PathBuf,
    /// Settings, takes, voices and sounds: [`vc_core::Config::data`].
    pub data: PathBuf,
    /// Suggested place for converted files, where people find it: in their Music folder.
    pub exports: PathBuf,
    /// Voice models, one folder per engine.
    pub models: PathBuf,
    /// The library that runs them.
    pub library: PathBuf,
    /// May be deleted at any time.
    pub cache: PathBuf,
    pub logs: PathBuf,
    /// macOS: the virtual microphone this copy of the app brings.
    pub driver: Option<PathBuf>,
}

/// The path as other programs understand it. Windows puts `\\?\` in front when it looks up where a file really is, and what
/// starts programs at login, for one, does not find them that way.
fn plain(p: PathBuf) -> PathBuf {
    match p.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest.into(),
        _ => p,
    }
}

/// The user's folders, as the system names them.
struct Home {
    data: PathBuf,
    music: PathBuf,
    cache: PathBuf,
    logs: PathBuf,
}

impl Home {
    fn of_user() -> Self {
        let home = dirs::home_dir().unwrap_or_else(std::env::temp_dir);
        // Not the roaming folder on Windows: some networks copy it at every sign-in, and takes are large.
        let data = dirs::data_local_dir().unwrap_or_else(|| home.clone()).join(FOLDER);
        let music = dirs::audio_dir().unwrap_or_else(|| home.join("Music")).join(FOLDER);
        if cfg!(target_os = "macos") {
            Self { cache: home.join("Library/Caches").join(FOLDER), logs: home.join("Library/Logs").join(FOLDER), data, music }
        } else {
            Self { cache: data.join("cache"), logs: data.join("logs"), data, music }
        }
    }
    /// Everything in one place, for tests and for trying things out.
    fn within(data: PathBuf) -> Self {
        Self { music: data.join("Exports"), cache: data.join("cache"), logs: data.join("logs"), data }
    }
}

impl Folders {
    /// `data` replaces the user's folders.
    pub fn find(data: Option<PathBuf>) -> Self {
        let exe = std::env::current_exe().and_then(|p| p.canonicalize()).map(plain).unwrap_or_default();
        Self::of(&exe, data.map_or_else(Home::of_user, Home::within))
    }

    fn of(exe: &Path, home: Home) -> Self {
        let Home { data, music: exports, cache, logs } = home;
        let beside = exe.parent().unwrap_or(Path::new("")).to_path_buf();
        // Voice Changer.app/Contents/MacOS/voice-changer
        if let Some(contents) = beside.parent().filter(|c| c.ends_with("Contents") && c.join("Info.plist").is_file()) {
            let inside = |p: &str| contents.join(p);
            return Self {
                program: contents.parent().unwrap_or(contents).to_path_buf(), models: inside("Resources/models"), library: inside("Frameworks/libonnxruntime.dylib"),
                driver: Some(inside("Resources/VoiceChangerMic.driver")).filter(|d| d.is_dir()), data, exports, cache, logs,
            };
        }
        if beside.join("models").is_dir() {
            let library = beside.join(if cfg!(windows) { "onnxruntime.dll" } else { "libonnxruntime.dylib" });
            return Self { program: exe.into(), models: beside.join("models"), library, driver: None, data, exports, cache, logs };
        }
        // Started with cargo, in the project.
        let (places, driver) = if PACKED { (None, None) } else { (Places::of_project().ok(), Some(concat!(env!("CARGO_MANIFEST_DIR"), "/../../driver/build/VoiceChangerMic.driver"))) };
        // Without them the paths lead nowhere, and the core says what is missing.
        let places = places.unwrap_or_else(|| Places { library: beside.join("onnxruntime"), models: beside.join("models"), cache });
        let driver = driver.map(PathBuf::from).filter(|d| cfg!(target_os = "macos") && d.is_dir());
        Self { program: exe.into(), models: places.models, library: places.library, driver, data, exports, cache: places.cache, logs }
    }

    /// For [`vc_voice::runtime::Runtime::open`].
    pub fn places(&self) -> Places {
        Places { library: self.library.clone(), models: self.models.clone(), cache: self.cache.clone() }
    }

    /// What is missing from this copy of the app, for `--self-test`. Empty when all is well.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        for dir in [&self.data, &self.cache, &self.logs] {
            let probe = dir.join(".write-test");
            if let Err(e) = std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&probe, b"")).and_then(|()| std::fs::remove_file(&probe)) {
                out.push(format!("cannot write to {}: {e}", dir.display()));
            }
        }
        if !self.library.is_file() {
            out.push(format!("no voice library at {}", self.library.display()));
        }
        if std::fs::read_dir(&self.models).map_or(0, |d| d.count()) == 0 {
            out.push(format!("no voice models in {}", self.models.display()));
        }
        if cfg!(target_os = "macos") && self.driver.is_none() {
            out.push("no virtual microphone in this copy".into());
        }
        out
    }
}

#[cfg(test)]
pub use tests::Temp;

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// An empty folder that disappears with the test.
    pub struct Temp(pub PathBuf);
    impl Temp {
        pub fn new(name: &str) -> Self {
            let p = std::env::temp_dir().join(format!("vc-platform-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Self(p.canonicalize().unwrap())
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn inside_an_app_bundle() {
        let t = Temp::new("bundle");
        let contents = t.0.join("Voice Changer.app/Contents");
        fs::create_dir_all(contents.join("Resources/models/rvc")).unwrap();
        fs::create_dir_all(contents.join("Resources/VoiceChangerMic.driver")).unwrap();
        fs::write(contents.join("Info.plist"), "").unwrap();
        let f = Folders::of(&contents.join("MacOS/voice-changer"), Home::within(t.0.join("data")));
        assert_eq!(f.program, t.0.join("Voice Changer.app"));
        assert_eq!((f.models, f.library), (contents.join("Resources/models"), contents.join("Frameworks/libonnxruntime.dylib")));
        assert_eq!(f.driver, Some(contents.join("Resources/VoiceChangerMic.driver")));
    }

    #[test]
    fn paths_are_the_ones_that_people_write() {
        for (found, wanted) in [(r"\\?\C:\a b\x.exe", r"C:\a b\x.exe"), (r"\\?\UNC\server\x.exe", r"\\?\UNC\server\x.exe"), (r"C:\x.exe", r"C:\x.exe"), ("/a/x", "/a/x")] {
            assert_eq!(plain(found.into()), Path::new(wanted));
        }
        let program = Folders::find(None).program;
        assert!(program.is_file() && !program.to_string_lossy().contains('?'), "{}", program.display());
    }

    #[test]
    fn beside_the_program() {
        let t = Temp::new("beside");
        fs::create_dir_all(t.0.join("models")).unwrap();
        let exe = t.0.join("voice-changer.exe");
        let f = Folders::of(&exe, Home::within(t.0.join("data")));
        assert_eq!((f.program, f.models, f.library.parent()), (exe, t.0.join("models"), Some(t.0.as_path())));
    }

    #[test]
    fn problems_are_found() {
        let t = Temp::new("problems");
        let mut f = Folders::of(&t.0.join("voice-changer"), Home::within(t.0.join("data")));
        (f.models, f.library, f.driver) = (t.0.join("models"), t.0.join("lib"), Some(t.0.clone()));
        assert_eq!(f.problems().len(), 2, "{:?}", f.problems());
        fs::create_dir_all(t.0.join("models/rvc")).unwrap();
        fs::write(t.0.join("lib"), "").unwrap();
        assert_eq!(f.problems(), [""; 0]);
        fs::write(t.0.join("file"), "").unwrap();
        f.data = t.0.join("file");
        assert_eq!(f.problems().len(), 1);
    }

    #[test]
    fn the_users_folders_are_ours_alone() {
        let h = Home::of_user();
        for p in [&h.data, &h.music, &h.cache, &h.logs] {
            assert!(p.is_absolute() && p.iter().any(|c| c == FOLDER), "{}", p.display());
        }
    }
}

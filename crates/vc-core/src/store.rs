//! Small files that must survive a crash: settings, voices, takes' notes.

use crate::codec::FileError;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};
use std::{
    fs::{self, File},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// Replaces a file as a whole: after a crash either the old or the new content is there.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), FileError> {
    into_place(path, |part| {
        let mut f = File::create(part)?;
        f.write_all(bytes)?;
        Ok(f.sync_all()?)
    })
}

/// Lets `write` make a temporary file beside `path` and moves it there. Nothing is left of it when
/// that fails.
pub fn into_place(path: &Path, write: impl FnOnce(&Path) -> Result<(), FileError>) -> Result<(), FileError> {
    let part = path.with_extension(format!("{:016x}.tmp", random()));
    // On Windows a virus scanner or the search index may hold the old file for a moment.
    let settle = |tries: u32| match fs::rename(&part, path) {
        Err(e) if tries < 5 && cfg!(windows) && e.kind() == ErrorKind::PermissionDenied => {
            std::thread::sleep(std::time::Duration::from_millis(20 << tries));
            None
        }
        r => Some(r),
    };
    let moved = write(&part).and_then(|()| Ok((0..=5).find_map(settle).unwrap_or(Ok(()))?));
    moved.inspect_err(|_| _ = fs::remove_file(&part))
}

pub fn save_json<T: Serialize>(path: &Path, value: &T) -> Result<(), FileError> {
    write_atomic(path, &serde_json::to_vec_pretty(value).map_err(|e| FileError::Io(e.to_string()))?)
}

pub fn load_json<T: DeserializeOwned>(path: &Path) -> Result<T, FileError> {
    serde_json::from_slice(&fs::read(path)?).map_err(|e| FileError::Unreadable(e.to_string()))
}

/// What had to be done to get usable settings.
#[derive(Clone, Debug, PartialEq)]
pub enum Recovery {
    /// Some entries were unreadable and were reset. The damaged file is kept.
    Partly { kept: PathBuf },
    /// The file was unreadable; the previous version was used.
    Backup { kept: PathBuf },
    /// Nothing was readable.
    Reset { kept: PathBuf },
    /// Written by a newer version of the app. What is understood is used, the file is kept.
    Newer { kept: PathBuf },
}

/// Settings with a version, a backup and patience. `T` must have a default for every field.
#[derive(Clone)]
pub struct Versioned {
    path: PathBuf,
    version: u64,
}

impl Versioned {
    pub fn new(path: PathBuf, version: u64) -> Self {
        Self { path, version }
    }
    fn backup(&self) -> PathBuf {
        self.path.with_extension("backup.json")
    }

    pub fn save<T: Serialize>(&self, value: &T) -> Result<(), FileError> {
        let mut v = serde_json::to_value(value).map_err(|e| FileError::Io(e.to_string()))?;
        v["version"] = self.version.into();
        // Only a readable file may replace the backup.
        if object(&self.path).is_ok() {
            fs::copy(&self.path, self.backup())?;
        }
        save_json(&self.path, &v)
    }

    pub fn load<T: DeserializeOwned + Default>(&self) -> (T, Option<Recovery>) {
        let keep = |name: &str| {
            let kept = self.path.with_extension(name);
            let _ = fs::copy(&self.path, &kept);
            kept
        };
        match object(&self.path) {
            Ok(map) if map.get("version").and_then(Value::as_u64) > Some(self.version) => {
                (understood(map).0, Some(Recovery::Newer { kept: keep("newer.json") }))
            }
            Ok(map) => match understood(map) {
                (value, true) => (value, None),
                (value, false) => (value, Some(Recovery::Partly { kept: keep("damaged.json") })),
            },
            Err(FileError::Missing) if !self.backup().exists() => (T::default(), None),
            Err(_) => {
                let kept = keep("damaged.json");
                match object(&self.backup()) {
                    Ok(map) => (understood(map).0, Some(Recovery::Backup { kept })),
                    Err(_) => (T::default(), Some(Recovery::Reset { kept })),
                }
            }
        }
    }
}

fn object(path: &Path) -> Result<Map<String, Value>, FileError> {
    load_json(path)
}

/// Every top-level entry that makes sense, and whether all did.
fn understood<T: DeserializeOwned + Default>(map: Map<String, Value>) -> (T, bool) {
    if let Ok(all) = serde_json::from_value(Value::Object(map.clone())) {
        return (all, true);
    }
    let good = |(k, v): &(String, Value)| serde_json::from_value::<T>(Value::Object(Map::from_iter([(k.clone(), v.clone())]))).is_ok();
    let kept = map.into_iter().filter(|e| good(e)).collect();
    (serde_json::from_value(Value::Object(kept)).unwrap_or_default(), false)
}

pub fn unix(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// `20261222-174403` in UTC: sorts by time and is a valid file name everywhere.
pub fn stamp(unix: u64) -> String {
    let (days, s) = ((unix / 86_400) as i64, unix % 86_400);
    // Civil date from a day count, after Howard Hinnant. Years start in March.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let m = (5 * day_of_year + 2) / 153;
    let (day, month) = (day_of_year - (153 * m + 2) / 5 + 1, if m < 10 { m + 3 } else { m - 9 });
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year:04}{month:02}{day:02}-{:02}{:02}{:02}", s / 3600, s / 60 % 60, s % 60)
}

/// Creates `parent/name`, or `parent/name-2` and so on when that exists.
pub fn new_folder(parent: &Path, name: &str) -> Result<PathBuf, FileError> {
    fs::create_dir_all(parent)?;
    for n in 1.. {
        let p = parent.join(if n == 1 { name.to_owned() } else { format!("{name}-{n}") });
        match fs::create_dir(&p) {
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            r => return r.map(|()| p).map_err(Into::into),
        }
    }
    unreachable!("folder numbers never end")
}

/// Creates an empty file with a name that is safe on both systems and was not taken yet, so that no one
/// else can take it before it is written.
pub fn free_name(folder: &Path, name: &str, extension: &str) -> Result<PathBuf, FileError> {
    let safe = |c: char| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '-' } else { c };
    let clean: String = name.chars().map(safe).collect();
    // File systems allow 255 bytes. An emoji has four or more.
    let end = clean.char_indices().map(|(i, c)| i + c.len_utf8()).take_while(|e| *e <= 200).last().unwrap_or(0);
    let clean = clean[..end].trim_matches([' ', '.']);
    let (stem, rest) = clean.split_at(clean.find('.').unwrap_or(clean.len()));
    let clean = match stem.trim_end().to_uppercase().as_str() {
        "" => "Voice".into(),
        // Devices of Windows, whatever comes behind the dot.
        "CON" | "PRN" | "AUX" | "NUL" => format!("{stem}_{rest}"),
        s if s.len() == 4 && (s.starts_with("COM") || s.starts_with("LPT")) && s.ends_with(|c: char| c.is_ascii_digit()) => format!("{stem}_{rest}"),
        _ => clean.to_owned(),
    };
    for n in 1.. {
        let p = folder.join(if n == 1 { format!("{clean}.{extension}") } else { format!("{clean} {n}.{extension}") });
        match File::create_new(&p) {
            // On Windows a folder with that name is a refusal.
            Err(e) if e.kind() == ErrorKind::AlreadyExists || p.exists() => {}
            r => return r.map(|_| p).map_err(Into::into),
        }
    }
    unreachable!("file numbers never end")
}

/// A folder for one test, removed at its end.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!("vc-core-{name}-{}-{:x}", std::process::id(), random()));
        fs::create_dir_all(&p).expect("the temporary folder is writable");
        Self(p)
    }
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Unpredictable enough for phrases and names: the seed the standard library uses for hash maps.
pub fn random() -> u64 {
    use std::hash::{BuildHasher, Hasher, RandomState};
    RandomState::new().build_hasher().finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    struct S {
        a: u32,
        b: Vec<String>,
    }

    fn set(a: u32) -> S {
        S { a, b: vec!["x".into()] }
    }

    #[test]
    fn settings_survive_every_kind_of_damage() {
        let dir = Scratch::new("store");
        let p = dir.path().join("settings.json");
        let v = Versioned::new(p.clone(), 1);
        assert_eq!(v.load::<S>(), (S::default(), None), "first start");
        v.save(&set(1)).unwrap();
        v.save(&set(2)).unwrap();
        assert_eq!(v.load::<S>(), (set(2), None));

        fs::write(&p, "{\"a\": 5, \"b\"").unwrap();
        let kept = p.with_extension("damaged.json");
        assert_eq!(v.load::<S>(), (set(1), Some(Recovery::Backup { kept: kept.clone() })));
        assert_eq!(fs::read(&kept).unwrap(), b"{\"a\": 5, \"b\"");
        v.save(&set(3)).unwrap();
        assert_eq!(object(&v.backup()).unwrap()["a"], 1, "a damaged file never replaces the backup");

        fs::write(&p, r#"{"version": 1, "a": "many", "b": ["y"]}"#).unwrap();
        assert_eq!(v.load::<S>(), (S { a: 0, b: vec!["y".into()] }, Some(Recovery::Partly { kept: kept.clone() })));

        fs::write(&p, r#"{"version": 9, "a": 7, "new": true}"#).unwrap();
        assert_eq!(v.load::<S>(), (S { a: 7, b: vec![] }, Some(Recovery::Newer { kept: p.with_extension("newer.json") })));

        fs::write(&p, "").unwrap();
        fs::write(v.backup(), "").unwrap();
        assert_eq!(v.load::<S>(), (S::default(), Some(Recovery::Reset { kept })));
    }

    #[test]
    fn stamps_are_dates() {
        assert_eq!(stamp(0), "19700101-000000");
        assert_eq!(stamp(951_782_399), "20000228-235959");
        assert_eq!(stamp(951_782_400), "20000229-000000");
        assert_eq!(stamp(1_798_761_600), "20270101-000000");
    }

    #[test]
    fn names_are_safe_and_free() {
        let dir = Scratch::new("names");
        let free = |name| free_name(dir.path(), name, "wav").unwrap().file_name().unwrap().to_owned();
        assert_eq!(free("a/b: c?"), "a-b- c-.wav");
        assert_eq!(free("a/b: c?"), "a-b- c- 2.wav");
        assert_eq!(free(" .. "), "Voice.wav");
        assert_ne!(new_folder(dir.path(), "x").unwrap(), new_folder(dir.path(), "x").unwrap());
    }
}

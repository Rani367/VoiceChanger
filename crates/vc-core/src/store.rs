//! Small files that must survive a crash: settings, voices, takes' notes.

use crate::codec::FileError;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};
use std::{
    fs::{self, File},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

/// Replaces a file as a whole: after a crash either the old or the new content is there.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), FileError> {
    // Its own name, in case two threads write at once.
    let part = path.with_extension(format!("{:016x}.tmp", random()));
    let mut f = File::create(&part)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    fs::rename(&part, path).inspect_err(|_| _ = fs::remove_file(&part))?;
    Ok(())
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
    /// Saves run on job threads and may overtake each other; the newest has to win.
    newest: Arc<Mutex<u64>>,
}

impl Versioned {
    pub fn new(path: PathBuf, version: u64) -> Self {
        Self { path, version, newest: Arc::default() }
    }
    fn backup(&self) -> PathBuf {
        self.path.with_extension("backup.json")
    }

    /// `order` grows with every call; an older value than the one on disk is not written.
    pub fn save<T: Serialize>(&self, order: u64, value: &T) -> Result<(), FileError> {
        let mut newest = self.newest.lock().unwrap_or_else(|e| e.into_inner());
        if order < *newest {
            return Ok(());
        }
        *newest = order;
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

/// A name that is safe on both systems and not taken yet.
pub fn free_name(folder: &Path, name: &str, extension: &str) -> PathBuf {
    let clean: String = name.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '-' } else { c }).take(80).collect();
    let clean = clean.trim_matches([' ', '.']);
    let clean = if clean.is_empty() { "Voice" } else { clean };
    let path = |n: usize| folder.join(if n == 1 { format!("{clean}.{extension}") } else { format!("{clean} {n}.{extension}") });
    (1..).map(path).find(|p| !p.exists()).expect("numbers never end")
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
        v.save(1, &set(1)).unwrap();
        v.save(3, &set(2)).unwrap();
        v.save(2, &set(9)).unwrap();
        assert_eq!(v.load::<S>(), (set(2), None));

        fs::write(&p, "{\"a\": 5, \"b\"").unwrap();
        let kept = p.with_extension("damaged.json");
        assert_eq!(v.load::<S>(), (set(1), Some(Recovery::Backup { kept: kept.clone() })));
        assert_eq!(fs::read(&kept).unwrap(), b"{\"a\": 5, \"b\"");
        v.save(4, &set(3)).unwrap();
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
        let first = free_name(dir.path(), "a/b: c?", "wav");
        assert_eq!(first.file_name().unwrap(), "a-b- c-.wav");
        fs::write(&first, "").unwrap();
        assert_eq!(free_name(dir.path(), "a/b: c?", "wav").file_name().unwrap(), "a-b- c- 2.wav");
        assert_eq!(free_name(dir.path(), " .. ", "wav").file_name().unwrap(), "Voice.wav");
        assert_ne!(new_folder(dir.path(), "x").unwrap(), new_folder(dir.path(), "x").unwrap());
    }
}

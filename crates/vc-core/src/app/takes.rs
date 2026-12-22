//! Recordings: guided reading, free recording, the last 30 seconds, converting them to voices later,
//! and playing them. Every take is a folder with the original and its versions in step.

use super::App;
use crate::{
    codec::{self, Audio, WavWriter},
    coach::{self, Coach, Hint},
    handle::Config,
    deck::{Deck, SIDES, Track},
    graph::Meters,
    jobs::{Job, JobError},
    level::{RATE, overview, to_loudness},
    notice::Problem,
    phrases, pitch,
    render::render,
    state::{Progress, ReadFor, Reading, Side, Sound, Take, TakeId, Tuning, Version},
    store,
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{Receiver, Sender, channel},
    },
};
use vc_audio::Direction;
use vc_dsp::{level::FILE_LUFS, resample::convert};
use vc_voice::VoiceId;

const ORIGINAL: &str = "original.wav";
const LIVE: &str = "live.wav";
const SOUNDS: &str = "sounds.wav";
const NOTES: &str = "take.json";
/// Conversions at the same time. The first of the six starter voices has to be there quickly, so
/// they do not all share the computer.
const RENDERS: usize = 2;
/// "Save the last 30 seconds".
const LAST: u64 = 30 * RATE as u64;
const PEAKS: usize = 400;

struct ReadRun {
    coach: Coach,
    from: u64,
    audio: Vec<f32>,
}

struct Recording {
    /// Pieces of the three tracks for the thread that writes. Closing it ends the take.
    out: Sender<[Vec<f32>; 3]>,
    from: u64,
    start: u64,
}

struct Render {
    take: TakeId,
    file: String,
    job: Job,
}

pub(super) struct Takes {
    folder: PathBuf,
    trash: PathBuf,
    pub first: Option<TakeId>,
    reading: Option<ReadRun>,
    recording: Option<Recording>,
    renders: Vec<Render>,
    /// Takes whose notes on disk are older than the list. One job writes them, so the newest wins.
    unsaved: Vec<TakeId>,
    saving: bool,
    meters: Arc<Meters>,
    deck: Option<(TakeId, Deck)>,
    /// Sides on their way from disk.
    loading: Vec<usize>,
    /// Files of versions that exist only because a voice was tried out.
    previews: Vec<String>,
    /// Play this as soon as it is converted and loaded.
    wanted: Option<(TakeId, Side)>,
}

impl Takes {
    pub fn new(cfg: &Config, first: Option<TakeId>, meters: Arc<Meters>) -> Self {
        Self {
            folder: cfg.data.join("takes"), trash: cfg.data.join("trash"), first, reading: None, recording: None, renders: Vec::new(), unsaved: Vec::new(), saving: false, meters,
            deck: None, loading: Vec::new(), previews: Vec::new(), wanted: None,
        }
    }
    /// A running recording is completed by its own thread.
    pub fn shut_down(&mut self) {
        self.recording = None;
        self.deck = None;
        self.renders.iter().for_each(|r| r.job.cancel());
    }
    fn path(&self, id: &TakeId) -> PathBuf {
        self.folder.join(&id.0)
    }
}

fn newest_first(l: &mut [Arc<Take>]) {
    l.sort_by(|a, b| (b.created, &b.id).cmp(&(a.created, &a.id)));
}

pub(super) fn file_name(p: &Path) -> String {
    p.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

fn save(folder: &Path, t: &Take) -> Result<(), JobError> {
    // Versions that are not finished would point to files that do not exist.
    let versions = t.versions.iter().filter(|v| v.progress == Progress::Done).cloned().collect();
    Ok(store::save_json(&folder.join(NOTES), &Take { versions, ..t.clone() })?)
}

fn load(folder: &Path) -> Result<Take, JobError> {
    let mut t: Take = store::load_json(&folder.join(NOTES))?;
    t.id = TakeId(file_name(folder));
    t.versions.retain(|v| folder.join(&v.file).exists());
    if !folder.join(ORIGINAL).exists() {
        return Err(codec::FileError::Missing.into());
    }
    Ok(t)
}

/// A recording that a crash interrupted: the audio is there, the notes are not.
fn recover(folder: &Path) -> Result<Take, JobError> {
    let original = codec::read(&folder.join(ORIGINAL), |_| true)?;
    let created = store::unix(std::fs::metadata(folder.join(ORIGINAL))?.modified()?);
    complete(folder, &original.samples, "Recovered take".into(), created, Vec::new(), folder.join(SOUNDS).exists())
}

/// Finishes a folder that contains the original: measures it and writes the notes.
fn complete(folder: &Path, original: &[f32], name: String, created: u64, versions: Vec<Version>, sounds: bool) -> Result<Take, JobError> {
    let t = Take {
        id: TakeId(file_name(folder)), name, created, seconds: original.len() as f32 / RATE as f32,
        pitch: pitch::of(original), overview: overview(original, PEAKS).into(), sounds, report: None, versions,
    };
    save(folder, &t)?;
    Ok(t)
}

fn version(sound: Sound, file: String, live: bool, progress: Progress) -> Version {
    Version { sound, file, live, progress }
}

/// Everything the notes need from tracks that are in memory.
fn store_tracks(folder: &Path, [original, voice, sounds]: [&[f32]; 3], name: String, created: u64, sound: Option<Sound>) -> Result<Take, JobError> {
    codec::write(&folder.join(ORIGINAL), original, codec::Format::Wav, false)?;
    let heard = |x: &[f32]| x.iter().any(|v| *v != 0.0);
    let mut versions = Vec::new();
    if let Some(s) = sound.filter(|_| heard(voice)) {
        codec::write(&folder.join(LIVE), voice, codec::Format::Wav, true)?;
        versions.push(version(s, LIVE.into(), true, Progress::Done));
    }
    if heard(sounds) {
        codec::write(&folder.join(SOUNDS), sounds, codec::Format::Wav, false)?;
    }
    complete(folder, original, name, created, versions, heard(sounds))
}

/// Writes a running recording to disk as it comes, so its length has no limit and a crash loses
/// at most a second.
fn write_recording(folder: &Path, pieces: Receiver<[Vec<f32>; 3]>, name: String, created: u64, sound: Option<Sound>) -> Result<Take, JobError> {
    let mut files = [(ORIGINAL, false), (LIVE, true), (SOUNDS, false)].map(|(f, synthetic)| WavWriter::create(&folder.join(f), synthetic));
    let (mut heard, mut since) = ([false; 3], 0);
    while let Ok(piece) = pieces.recv() {
        since += piece[0].len();
        let flush = since >= RATE as usize;
        for ((w, x), h) in files.iter_mut().zip(&piece).zip(&mut heard) {
            let w = w.as_mut().map_err(|e| e.clone())?;
            w.write(x)?;
            *h |= x.iter().any(|v| *v != 0.0);
            if flush {
                w.flush()?;
            }
        }
        since = if flush { 0 } else { since };
    }
    for f in files {
        f?.finish()?;
    }
    let mut versions = Vec::new();
    match sound.filter(|_| heard[1]) {
        Some(s) => versions.push(version(s, LIVE.into(), true, Progress::Done)),
        None => std::fs::remove_file(folder.join(LIVE))?,
    }
    if !heard[2] {
        std::fs::remove_file(folder.join(SOUNDS))?;
    }
    let original = codec::read(&folder.join(ORIGINAL), |_| true)?;
    complete(folder, &original.samples, name, created, versions, heard[2])
}

impl App {
    // ---- reading a line ---------------------------------------------------------------------------

    pub(super) fn read_line(&mut self) {
        let line = phrases::line(self.state.takes.len());
        self.start_reading(ReadFor::Welcome, line.into());
    }

    pub(super) fn start_reading(&mut self, purpose: ReadFor, line: String) {
        self.pause();
        self.notices.clear(|p| matches!(p, Problem::TooQuiet | Problem::Clipping | Problem::Noisy));
        self.ask_for_microphone();
        // Everything recorded before this moment is not part of it.
        let from = self.live.link.tapes.original.end();
        self.takes.reading = Some(ReadRun { coach: Coach::new(phrases::seconds(&line)), from, audio: Vec::new() });
        self.state.reading = Some(Reading { purpose, line, progress: 0.0, hint: Hint::Good });
    }

    pub(super) fn stop_reading(&mut self) {
        self.takes.reading = None;
        self.state.reading = None;
    }

    fn step_reading(&mut self) {
        let (Some(run), Some(shown)) = (&mut self.takes.reading, &mut self.state.reading) else { return };
        let end = self.live.link.tapes.original.end();
        // A rebuilt graph starts new tapes.
        run.from = run.from.min(end);
        if end == run.from {
            return;
        }
        let mut x = vec![0.0; (end - run.from) as usize];
        self.live.link.tapes.original.read(run.from, &mut x);
        run.from = end;
        run.coach.feed(&x);
        run.audio.extend(x);
        shown.progress = (run.coach.progress() * 100.0).round() / 100.0;
        shown.hint = run.coach.hint();
        // Digital silence has its own notice, see `watch_health`.
        if !run.coach.done() {
            return;
        }
        let (Some(run), Some(shown)) = (self.takes.reading.take(), self.state.reading.take()) else { return };
        let report = run.coach.report();
        match report.hint {
            Hint::TooQuiet => self.raise(Problem::TooQuiet),
            Hint::Clipping => self.raise(Problem::Clipping),
            Hint::Noisy => self.raise(Problem::Noisy),
            _ => {}
        }
        let audio = run.audio[coach::trim(&run.audio)].to_vec();
        if shown.purpose != ReadFor::Welcome {
            return self.clone_heard(shown.purpose, &shown.line, audio, report);
        }
        if report.speech_seconds < 1.0 {
            return self.raise(Problem::RecordingFailed("Nobody was heard. Read the line aloud when it lights up.".into()));
        }
        if let Some(p) = report.pitch {
            self.live.know_pitch(p);
            self.state.own_pitch = Some(p);
            self.show_shift();
        }
        let (folder, created, name) = (self.takes.folder.clone(), self.created(), self.next_name());
        self.spawn(
            "store take",
            move |_| {
                let folder = store::new_folder(&folder, &store::stamp(created))?;
                store_tracks(&folder, [&audio, &[], &[]], name, created, None)
            },
            move |app, r| {
                if let Some(id) = app.took(r.map(|t| Take { report: Some(report), ..t })) {
                    app.takes.first = Some(id.clone());
                    for v in app.state.library.starters.clone().iter() {
                        app.revoice(&id, Sound { voice: v.clone(), tuning: Tuning::default() });
                    }
                }
            },
        );
    }

    // ---- recording --------------------------------------------------------------------------------

    fn created(&self) -> u64 {
        store::unix((self.cfg.clock)())
    }
    fn next_name(&self) -> String {
        let used = |n: usize| self.state.takes.iter().any(|t| t.name == format!("Take {n}"));
        let n = (self.state.takes.len() + 1..).find(|n| !used(*n)).unwrap_or(1);
        format!("Take {n}")
    }

    pub(super) fn record(&mut self, on: bool) {
        if !on {
            self.takes.recording = None;
            self.state.recording = None;
            return;
        }
        if self.takes.recording.is_some() {
            return;
        }
        self.ask_for_microphone();
        self.pause();
        self.notices.clear(|p| matches!(p, Problem::RecordingFailed(_)));
        let from = self.live.link.tapes.original.end();
        let (out, pieces) = channel();
        self.takes.recording = Some(Recording { out, from, start: from });
        self.state.recording = Some(0);
        let (folder, created, name, sound) = (self.takes.folder.clone(), self.created(), self.next_name(), self.state.sound.clone());
        self.spawn(
            "record",
            move |_| {
                let folder = store::new_folder(&folder, &store::stamp(created))?;
                write_recording(&folder, pieces, name, created, sound)
            },
            |app, r| {
                // Ended early: the disk is full, for example.
                app.takes.recording = None;
                app.state.recording = None;
                app.took(r);
            },
        );
    }

    fn step_recording(&mut self) {
        let Some(r) = &mut self.takes.recording else { return };
        let t = &self.live.link.tapes;
        let end = t.sounds.end();
        // A rebuilt graph starts new tapes.
        r.from = r.from.min(end);
        r.start = r.start.min(r.from);
        if end == r.from {
            return;
        }
        let piece = [&t.original, &t.voice, &t.sounds].map(|tape| {
            let mut x = vec![0.0; (end - r.from) as usize];
            tape.read(r.from, &mut x);
            x
        });
        r.from = end;
        // Fails only when the writer has given up; its message is on the way.
        let _ = r.out.send(piece);
        self.state.recording = Some(((end - r.start) / RATE as u64) as u32);
    }

    pub(super) fn save_last_30(&mut self) {
        let t = &self.live.link.tapes;
        let end = t.sounds.end();
        let n = LAST.min(end - (t.sounds.capacity() as u64).min(end)) as usize;
        let tracks = [&t.original, &t.voice, &t.sounds].map(|tape| {
            let mut x = vec![0.0; n];
            tape.read(end - n as u64, &mut x);
            x
        });
        // The tape is empty in front of the first sound after the start.
        let from = tracks[0].iter().position(|v| *v != 0.0).unwrap_or(n);
        if n - from < RATE as usize {
            return self.raise(Problem::CannotDo("Nothing has been said yet".into()));
        }
        let (folder, created, name, sound) = (self.takes.folder.clone(), self.created(), self.next_name(), self.state.sound.clone());
        self.spawn(
            "save last 30 s",
            move |_| {
                let folder = store::new_folder(&folder, &store::stamp(created))?;
                store_tracks(&folder, [&tracks[0][from..], &tracks[1][from..], &tracks[2][from..]], name, created, sound)
            },
            |app, r| {
                if let Some(id) = app.took(r) {
                    let path = app.takes.path(&id);
                    app.raise(Problem::Saved { name: "the last 30 seconds".into(), path });
                }
            },
        );
    }

    pub(super) fn add_take(&mut self, source: PathBuf) {
        let (folder, created) = (self.takes.folder.clone(), self.created());
        let shown = file_name(&source);
        self.spawn(
            "import",
            move |job| {
                let a = codec::read(&source, |p| job.go_on(p))?;
                let x = convert(&a.samples, a.rate, RATE);
                let folder = store::new_folder(&folder, &store::stamp(created))?;
                let name = source.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                store_tracks(&folder, [&x, &[], &[]], name, created, None)
            },
            move |app, r| match r {
                Err(e) if e != JobError::Cancelled => app.raise(Problem::Unusable { name: shown, why: e.to_string() }),
                r => _ = app.took(r),
            },
        );
    }

    /// Adds a new take to the list.
    fn took(&mut self, r: Result<Take, JobError>) -> Option<TakeId> {
        match r {
            Ok(t) => {
                let id = t.id.clone();
                self.state.takes.edit(|l| {
                    l.insert(0, Arc::new(t));
                    newest_first(l);
                });
                Some(id)
            }
            Err(JobError::Cancelled) => None,
            Err(e) => {
                self.raise(Problem::RecordingFailed(e.to_string()));
                None
            }
        }
    }

    // ---- the list ---------------------------------------------------------------------------------

    pub(super) fn load_takes(&mut self) {
        let trash = self.takes.trash.clone();
        // Listed now: a folder that appears later belongs to a new recording.
        let folders: Vec<PathBuf> = std::fs::read_dir(&self.takes.folder).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        self.spawn(
            "load takes",
            move |_| {
                // What was deleted last time could have been restored until now.
                // Failing at that is no reason to hide the others.
                let _ = std::fs::remove_dir_all(&trash);
                let (mut good, mut bad) = (Vec::new(), None);
                for folder in folders {
                    let take = if folder.join(NOTES).exists() { load(&folder) } else { recover(&folder) };
                    match take {
                        Ok(t) => good.push(Arc::new(t)),
                        Err(_) => bad = Some(folder),
                    }
                }
                Ok((good, bad))
            },
            |app, r| {
                if let Ok((good, bad)) = r {
                    app.state.takes.edit(|l| {
                        l.extend(good);
                        newest_first(l);
                    });
                    if let Some(p) = bad {
                        app.raise(Problem::TakeUnreadable(p));
                    }
                }
            },
        );
    }

    fn take(&self, id: &TakeId) -> Option<&Arc<Take>> {
        self.state.takes.iter().find(|t| t.id == *id)
    }

    pub(super) fn edit_take(&mut self, id: &TakeId, f: impl FnOnce(&mut Take)) {
        self.state.takes.edit(|l| {
            if let Some(t) = l.iter_mut().find(|t| t.id == *id) {
                f(Arc::make_mut(t));
            }
        });
        if !self.takes.unsaved.contains(id) {
            self.takes.unsaved.push(id.clone());
        }
    }

    /// The takes to write, with their folders.
    fn unsaved_takes(&mut self) -> Vec<(PathBuf, Arc<Take>)> {
        let ids = std::mem::take(&mut self.takes.unsaved);
        ids.iter().filter_map(|id| Some((self.takes.path(id), self.take(id)?.clone()))).collect()
    }

    fn save_takes(&mut self) {
        if self.takes.saving || self.takes.unsaved.is_empty() {
            return;
        }
        let list = self.unsaved_takes();
        self.takes.saving = true;
        self.spawn("save takes", move |_| list.iter().try_for_each(|(folder, t)| save(folder, t)), |app, r| {
            app.takes.saving = false;
            app.saved_or(r.err());
        });
    }

    /// While quitting there is no later.
    pub(super) fn save_takes_now(&mut self) {
        self.unsaved_takes().iter().for_each(|(folder, t)| _ = save(folder, t));
    }

    pub(super) fn delete_take(&mut self, id: TakeId) {
        if self.takes.deck.as_ref().is_some_and(|(t, _)| *t == id) {
            self.takes.deck = None;
            self.state.player = Default::default();
        }
        self.takes.renders.iter().filter(|r| r.take == id).for_each(|r| r.job.cancel());
        self.state.takes.edit(|l| l.retain(|t| t.id != id));
        let (from, to) = (self.takes.path(&id), self.takes.trash.join(&id.0));
        self.spawn(
            "delete take",
            move |_| {
                std::fs::create_dir_all(to.parent().unwrap_or(&to))?;
                Ok(std::fs::rename(from, to)?)
            },
            move |app, r| match r {
                Ok(()) => app.raise(Problem::TakeDeleted(id)),
                Err(e) => app.saved_or(Some(e)),
            },
        );
    }

    pub(super) fn restore_take(&mut self, id: TakeId) {
        let (from, to) = (self.takes.trash.join(&id.0), self.takes.path(&id));
        self.spawn(
            "restore take",
            move |_| {
                std::fs::rename(from, &to)?;
                load(&to)
            },
            |app, r| _ = app.took(r),
        );
    }

    // ---- other voices -----------------------------------------------------------------------------

    /// Adds a version in another voice, unless there is one, and returns its index.
    pub(super) fn revoice(&mut self, id: &TakeId, sound: Sound) -> Option<usize> {
        let t = self.take(id)?;
        let usable = |v: &Version| v.sound == sound && !v.live && !matches!(v.progress, Progress::Failed(_));
        if let Some(i) = t.versions.iter().position(usable) {
            return Some(i);
        }
        if t.versions.len() + 1 >= SIDES {
            self.raise(Problem::CannotDo("This take has too many versions".into()));
            return None;
        }
        let file = (1..).map(|n| format!("voice-{n}.wav")).find(|f| t.versions.iter().all(|v| v.file != *f))?;
        self.state.takes.edit(|l| {
            let t = Arc::make_mut(l.iter_mut().find(|t| t.id == *id)?);
            t.versions.push(version(sound, file, false, Progress::Waiting));
            Some(t.versions.len() - 1)
        })
    }

    fn edit_version(&mut self, id: &TakeId, file: &str, progress: Progress) {
        let changed = |v: &&Version| v.file == file && v.progress != progress;
        if self.take(id).is_none_or(|t| !t.versions.iter().any(|v| changed(&v))) {
            return;
        }
        self.state.takes.edit(|l| {
            let versions = l.iter_mut().filter(|t| t.id == *id).flat_map(|t| &mut Arc::make_mut(t).versions);
            versions.filter(|v| v.file == file).for_each(|v| v.progress = progress.clone());
        });
    }

    pub(super) fn cancel_version(&mut self, id: &TakeId, i: usize) {
        let Some(file) = self.take(id).and_then(|t| t.versions.get(i)).map(|v| v.file.clone()) else { return };
        match self.takes.renders.iter().find(|r| r.take == *id && r.file == file) {
            Some(r) => r.job.cancel(),
            None => self.edit_version(id, &file, Progress::Failed(JobError::Cancelled.to_string())),
        }
    }

    fn step_renders(&mut self) {
        let news: Vec<_> = self.takes.renders.iter().map(|r| (r.take.clone(), r.file.clone(), r.job.progress())).collect();
        for (take, file, p) in news {
            self.edit_version(&take, &file, Progress::Working(p));
        }
        while self.takes.renders.len() < RENDERS {
            // What the user waits for comes first, then in order.
            let waiting = |t: &Arc<Take>| t.versions.iter().enumerate().filter(|(_, v)| v.progress == Progress::Waiting).map(|(i, v)| (t.id.clone(), i, v.clone())).collect::<Vec<_>>();
            let mut all: Vec<_> = self.state.takes.iter().flat_map(waiting).collect();
            all.sort_by_key(|(t, i, _)| self.takes.wanted != Some((t.clone(), Side::Version(*i))));
            let Some((id, _, v)) = all.into_iter().next() else { return };
            let Some(voice) = self.voice(&v.sound.voice) else {
                self.edit_version(&id, &v.file, Progress::Failed("This voice is no longer there.".into()));
                continue;
            };
            let (studio, engines, folder, cleanup, user) = (self.cfg.studio.clone(), self.files.engines.clone(), self.takes.path(&id), self.state.cleanup, self.state.own_pitch);
            let (sound, file, take, name) = (v.sound.clone(), v.file.clone(), id.clone(), v.file.clone());
            let job = self.spawn(
                "convert take",
                move |job| {
                    let original: Audio = codec::read(&folder.join(ORIGINAL), |p| job.go_on(0.05 * p))?;
                    let y = render(&*studio, &engines, &original, &voice, &sound, cleanup, user, job)?;
                    Ok(codec::write(&folder.join(&file), &y, codec::Format::Wav, true)?)
                },
                move |app, r| {
                    app.takes.renders.retain(|r| (&r.take, &r.file) != (&take, &name));
                    app.edit_version(&take, &name, r.map_or_else(|e| Progress::Failed(e.to_string()), |()| Progress::Done));
                    app.edit_take(&take, |_| ());
                },
            );
            self.edit_version(&id, &v.file, Progress::Working(0.0));
            self.takes.renders.push(Render { take: id, file: v.file, job });
        }
    }

    pub(super) fn export_take(&mut self, id: &TakeId, side: Side) {
        let Some(t) = self.take(id).cloned() else { return };
        let (file, name) = match side {
            Side::Original => (ORIGINAL.to_owned(), t.name.clone()),
            Side::Version(i) => {
                let Some(v) = t.versions.get(i) else { return };
                let voice = self.voice(&v.sound.voice).map_or("voice".into(), |v| v.info.name.clone());
                (v.file.clone(), format!("{} - {voice}", t.name))
            }
        };
        let (folder, out, format) = (self.takes.path(id), self.export_folder(), self.state.export.format);
        self.spawn(
            "export",
            move |job| {
                let mut x = codec::read(&folder.join(file), |p| job.go_on(0.5 * p))?.samples;
                if t.sounds {
                    let sounds = codec::read(&folder.join(SOUNDS), |_| true)?.samples;
                    x.iter_mut().zip(sounds).for_each(|(x, s)| *x += s);
                }
                to_loudness(&mut x, FILE_LUFS);
                std::fs::create_dir_all(&out)?;
                let path = store::free_name(&out, &name, format.extension());
                codec::write(&path, &x, format, side != Side::Original)?;
                Ok(path)
            },
            |app, r| app.exported(r),
        );
    }

    pub(super) fn exported(&mut self, r: Result<PathBuf, JobError>) {
        match r {
            Ok(path) => {
                let name = file_name(&path);
                self.raise(Problem::Saved { name, path });
            }
            Err(e) => self.saved_or(Some(e)),
        }
    }

    pub(super) fn export_folder(&self) -> PathBuf {
        self.state.export.folder.clone().unwrap_or_else(|| self.cfg.data.join("Exports"))
    }

    // ---- playing ----------------------------------------------------------------------------------

    pub(super) fn preview(&mut self, voice: VoiceId) {
        let Some(id) = self.takes.first.clone().filter(|id| self.take(id).is_some()) else {
            return self.raise(Problem::CannotDo("Record yourself once to hear voices".into()));
        };
        self.forget_previews(&id);
        let tuning = self.tunings.get(&voice).cloned().unwrap_or_default();
        let sound = Sound { voice, tuning };
        let known = self.take(&id).is_some_and(|t| t.versions.iter().any(|v| v.sound == sound));
        if let Some(i) = self.revoice(&id, sound) {
            if !known && let Some(v) = self.take(&id).and_then(|t| t.versions.get(i)) {
                self.takes.previews.push(v.file.clone());
            }
            self.play(id, Side::Version(i));
        }
    }

    /// Someone who runs through the library waits only for the last voice. Versions at the end that
    /// were asked for in passing and have not begun are dropped; the others keep their numbers.
    fn forget_previews(&mut self, id: &TakeId) {
        let passing = |v: &Version| v.progress == Progress::Waiting && self.takes.previews.contains(&v.file);
        if self.take(id).is_some_and(|t| t.versions.last().is_some_and(passing)) {
            let previews = &self.takes.previews;
            self.state.takes.edit(|l| {
                let Some(t) = l.iter_mut().find(|t| t.id == *id) else { return };
                let versions = &mut Arc::make_mut(t).versions;
                while versions.last().is_some_and(|v| v.progress == Progress::Waiting && previews.contains(&v.file)) {
                    versions.pop();
                }
            });
        }
        // Every voice with every adjustment ever tried would pile up: start over.
        if self.take(id).is_some_and(|t| t.versions.len() + 1 >= SIDES) {
            self.takes.deck = None;
            self.state.player = Default::default();
            self.takes.renders.iter().filter(|r| r.take == *id).for_each(|r| r.job.cancel());
            self.edit_take(id, |t| t.versions.clear());
        }
    }

    pub(super) fn play(&mut self, id: TakeId, side: Side) {
        let Some(t) = self.take(&id) else { return };
        if let Side::Version(i) = side
            && t.versions.get(i).is_none_or(|v| matches!(v.progress, Progress::Failed(_)))
        {
            return;
        }
        if self.takes.deck.as_ref().is_none_or(|(t, _)| *t != id) {
            let d = Deck::new(Some(self.takes.meters.clone()));
            d.set_looping(self.state.player.looping);
            self.takes.deck = Some((id.clone(), d));
            self.takes.loading.clear();
        }
        self.takes.wanted = Some((id, side));
        self.step_player();
    }

    pub(super) fn pause(&mut self) {
        self.takes.wanted = None;
        if let Some((_, d)) = &self.takes.deck {
            d.pause();
        }
    }
    pub(super) fn seek(&mut self, x: f32) {
        if let Some((_, d)) = &self.takes.deck {
            d.seek(x);
        }
    }
    pub(super) fn set_looping(&mut self, on: bool) {
        self.state.player.looping = on;
        if let Some((_, d)) = &self.takes.deck {
            d.set_looping(on);
        }
    }

    fn step_player(&mut self) {
        let wanted = self.takes.wanted.clone().filter(|(id, _)| self.takes.deck.as_ref().is_some_and(|(t, _)| t == id));
        if let Some((id, side)) = wanted {
            let slot = match side {
                Side::Original => 0,
                Side::Version(i) => i + 1,
            };
            let file = match side {
                Side::Original => Some(ORIGINAL.to_owned()),
                Side::Version(i) => self.take(&id).and_then(|t| t.versions.get(i)).filter(|v| v.progress == Progress::Done).map(|v| v.file.clone()),
            };
            // The original comes along, so that comparing is instant.
            for (slot, file) in [(slot, file), (0, Some(ORIGINAL.to_owned()))] {
                self.load_side(&id, slot, file);
            }
            let output = self.devices.behind(&self.state.devices.headphones, Direction::Output).map(|d| d.uid.clone());
            if let Some((_, d)) = &mut self.takes.deck
                && d.has(slot)
            {
                let played = match &output {
                    Some(uid) => d.play(&*self.cfg.backend, uid, slot).map_err(|e| format!("The system reported: {e}.")),
                    None => Err("There are no speakers or headphones.".into()),
                };
                self.takes.wanted = None;
                self.state.player.side = side;
                self.state.player.take = Some(id);
                if let Err(why) = played {
                    self.raise(Problem::OutputFailed(why));
                }
            }
        }
        if let Some((_, d)) = &mut self.takes.deck {
            self.state.player.playing = d.playing() && d.device().is_some();
            // The device it plays to has gone, or the default has moved: go on there.
            let output = self.devices.behind(&self.state.devices.headphones, Direction::Output).map(|d| d.uid.clone());
            if d.device().is_some() && d.device() != output.as_deref() {
                d.rest(true);
                if self.state.player.playing && let Some((id, side)) = self.state.player.take.clone().map(|t| (t, self.state.player.side)) {
                    self.takes.wanted = Some((id, side));
                }
            } else if !d.playing() {
                d.rest(false);
            }
        }
    }

    fn load_side(&mut self, id: &TakeId, slot: usize, file: Option<String>) {
        let (Some(file), Some((_, d))) = (file, &self.takes.deck) else { return };
        if d.has(slot) || self.takes.loading.contains(&slot) {
            return;
        }
        self.takes.loading.push(slot);
        let (path, id) = (self.takes.path(id).join(file), id.clone());
        self.spawn("load side", move |job| Ok(Track::new(codec::read(&path, |p| job.go_on(p))?.samples)), move |app, r| {
            app.takes.loading.retain(|s| *s != slot);
            match (r, &app.takes.deck) {
                (Ok(t), Some((now, d))) if *now == id => d.load(slot, t),
                (Err(_), _) => {
                    app.takes.wanted = None;
                    app.raise(Problem::CannotDo("This recording cannot be played".into()));
                }
                _ => {}
            }
        });
    }

    pub(super) fn step_takes(&mut self) {
        self.step_reading();
        self.step_recording();
        self.step_renders();
        self.step_player();
        self.save_takes();
    }
}

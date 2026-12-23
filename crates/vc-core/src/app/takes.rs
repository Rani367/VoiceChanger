//! Recordings: guided reading, free recording, the last 30 seconds, converting them to voices later,
//! and playing them. Every take is a folder with the original and its versions in step.

use super::{App, live};
use crate::{
    chain,
    codec::{self, Audio, WavWriter},
    coach::{self, Coach, Hint},
    handle::Config,
    deck::{Deck, SIDES, Track},
    graph::Meters,
    jobs::{Job, JobError, Kind},
    level::{RATE, overview, peak, to_loudness},
    library::is_draft,
    notice::Problem,
    phrases, pitch,
    render::{Order, render},
    state::{Player, Progress, ReadFor, Reading, Side, Sound, Take, TakeId, Tuning, Version, Way, sane_trim},
    store,
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{Receiver, Sender, channel},
    },
};
use vc_dsp::{level::FILE_LUFS, resample::convert};
use vc_voice::VoiceId;

const ORIGINAL: &str = "original.wav";
const LIVE: &str = "live.wav";
const SOUNDS: &str = "sounds.wav";
const NOTES: &str = "take.json";
/// "Save the last 30 seconds".
const LAST: u64 = 30 * RATE as u64;
const PEAKS: usize = 400;
/// Speech of the user that engines hear in advance, at least and at most.
const KNOWN: [usize; 2] = [3 * RATE as usize, 5 * RATE as usize];

struct ReadRun {
    coach: Coach,
    from: u64,
    audio: Vec<f32>,
}

struct Recording {
    number: u64,
    /// Pieces of the three tracks for the thread that writes. Closing it ends the take.
    out: Sender<[Vec<f32>; 3]>,
    from: u64,
    written: u64,
}

/// The conversion that runs: one after the other, so that the first of the six starter voices is there quickly.
struct Render {
    take: TakeId,
    file: String,
    way: Way,
    job: Job,
}

pub(super) struct Takes {
    folder: PathBuf,
    trash: PathBuf,
    pub first: Option<TakeId>,
    /// The line has been read, and its take is not in the list yet.
    arriving: bool,
    reading: Option<ReadRun>,
    recording: Option<Recording>,
    /// Recordings so far.
    recorded: u64,
    render: Option<Render>,
    /// Takes whose notes on disk are older than the list. One job writes them, so the newest wins.
    unsaved: Vec<TakeId>,
    /// Those that could not be written. They are tried again with the next change and when quitting.
    failed: Vec<TakeId>,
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
            folder: cfg.data.join("takes"), trash: cfg.data.join("trash"), first, arriving: false, reading: None, recording: None, recorded: 0, render: None, unsaved: Vec::new(), failed: Vec::new(), saving: false, meters,
            deck: None, loading: Vec::new(), previews: Vec::new(), wanted: None,
        }
    }
    /// A running recording is completed by its own thread.
    pub fn shut_down(&mut self) {
        self.recording = None;
        self.deck = None;
        self.render.iter().for_each(|r| r.job.cancel());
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
    let versions = t.versions.iter().filter(|v| v.progress == Progress::Done && !is_draft(&v.sound.voice)).cloned().collect();
    Ok(store::save_json(&folder.join(NOTES), &Take { versions, ..t.clone() })?)
}

fn load(folder: &Path) -> Result<Take, JobError> {
    let mut t: Take = store::load_json(&folder.join(NOTES))?;
    t.id = TakeId(file_name(folder));
    t.versions.retain(|v| folder.join(&v.file).exists());
    t.trim = sane_trim(t.trim);
    if !folder.join(ORIGINAL).exists() {
        return Err(codec::FileError::Missing.into());
    }
    Ok(t)
}

/// Whatever ended the app here did so before anything was recorded: there are only pieces of ours without a sound.
fn is_hollow(folder: &Path) -> bool {
    // The beginning of a WAV file with our notes in it is shorter than this, and so are three samples more.
    const HOLLOW: u64 = 1024;
    let ours = |e: std::fs::DirEntry| {
        let name = file_name(&e.path());
        name.ends_with(".tmp") || ([ORIGINAL, LIVE, SOUNDS].contains(&&*name) && e.metadata().is_ok_and(|m| m.is_file() && m.len() < HOLLOW))
    };
    std::fs::read_dir(folder).is_ok_and(|mut l| l.all(|e| e.is_ok_and(ours)))
}

/// A recording that a crash interrupted: the audio is there, the notes are not.
fn recover(folder: &Path) -> Result<Take, JobError> {
    let mut m = Measured::default();
    m.feed(&codec::read(&folder.join(ORIGINAL), |_| true)?.samples);
    let created = store::unix(std::fs::metadata(folder.join(ORIGINAL))?.modified()?);
    complete(folder, m, "Recovered take".into(), created, Vec::new(), folder.join(SOUNDS).exists())
}

/// What the notes say about the original. Measured on the way, because a long recording would take too
/// long at its end, when the app may be quitting.
#[derive(Default)]
struct Measured {
    len: usize,
    pitch: pitch::Listener,
    /// Peaks of 10 ms, and what is left for the next one.
    peaks: Vec<f32>,
    rest: Vec<f32>,
}

impl Measured {
    const FRAME: usize = RATE as usize / 100;

    fn feed(&mut self, x: &[f32]) {
        self.len += x.len();
        self.pitch.feed(x);
        self.rest.extend_from_slice(x);
        let whole = self.rest.len() / Self::FRAME * Self::FRAME;
        self.peaks.extend(self.rest[..whole].chunks(Self::FRAME).map(peak));
        self.rest.drain(..whole);
    }
}

/// A part of a recording, 0..1, with short fades where it was cut.
fn cut(x: &[f32], [a, b]: [f32; 2]) -> Vec<f32> {
    let at = |f: f32| ((f as f64 * x.len() as f64) as usize).min(x.len());
    let mut y = x[at(a)..at(b).max(at(a))].to_vec();
    let (n, fade) = (y.len(), y.len().min(RATE as usize / 100) / 2);
    for i in 0..fade {
        let k = i as f32 / fade as f32;
        y[i] *= k;
        y[n - 1 - i] *= k;
    }
    y
}

/// Finishes a folder that contains the original: writes the notes.
fn complete(folder: &Path, mut m: Measured, name: String, created: u64, versions: Vec<Version>, sounds: bool) -> Result<Take, JobError> {
    m.peaks.push(peak(&m.rest));
    let t = Take {
        id: TakeId(file_name(folder)), name, created, seconds: m.len as f32 / RATE as f32,
        pitch: m.pitch.range(), overview: overview(&m.peaks, PEAKS).into(), sounds, report: None, versions, trim: None,
    };
    save(folder, &t)?;
    Ok(t)
}

/// What was heard live.
fn heard_live(sound: Sound) -> Version {
    Version { sound, file: LIVE.into(), live: true, way: Way::AsLive, progress: Progress::Done }
}

/// Makes a folder for a new take and lets `fill` work in it. A failure without any audio leaves nothing.
fn new_take(parent: &Path, created: u64, fill: impl FnOnce(&Path) -> Result<Take, JobError>) -> Result<Take, JobError> {
    let folder = store::new_folder(parent, &store::stamp(created))?;
    fill(&folder).inspect_err(|_| {
        if !folder.join(ORIGINAL).exists() {
            let _ = std::fs::remove_dir_all(&folder);
        }
    })
}

/// Everything the notes need from tracks that are in memory.
fn store_tracks(folder: &Path, [original, voice, sounds]: [&[f32]; 3], name: String, created: u64, sound: Option<Sound>) -> Result<Take, JobError> {
    codec::write(&folder.join(ORIGINAL), original, codec::Format::Wav, false)?;
    let heard = |x: &[f32]| x.iter().any(|v| *v != 0.0);
    let mut versions = Vec::new();
    if let Some(s) = sound.filter(|_| heard(voice)) {
        codec::write(&folder.join(LIVE), voice, codec::Format::Wav, true)?;
        versions.push(heard_live(s));
    }
    if heard(sounds) {
        codec::write(&folder.join(SOUNDS), sounds, codec::Format::Wav, false)?;
    }
    let mut m = Measured::default();
    m.feed(original);
    complete(folder, m, name, created, versions, heard(sounds))
}

/// Writes a running recording to disk as it comes, so its length has no limit and a crash loses
/// at most a second.
fn write_recording(folder: &Path, pieces: Receiver<[Vec<f32>; 3]>, name: String, created: u64, sound: Option<Sound>) -> Result<Take, JobError> {
    let mut files = [(ORIGINAL, false), (LIVE, true), (SOUNDS, false)].map(|(f, synthetic)| WavWriter::create(&folder.join(f), synthetic));
    let (mut heard, mut since, mut safe, mut measured) = ([false; 3], 0, false, Measured::default());
    let mut write = || {
        while let Ok(piece) = pieces.recv() {
            since += piece[0].len();
            measured.feed(&piece[0]);
            let flush = since >= RATE as usize;
            for ((w, x), h) in files.iter_mut().zip(&piece).zip(&mut heard) {
                let w = w.as_mut().map_err(|e| e.clone())?;
                w.write(x)?;
                *h |= x.iter().any(|v| *v != 0.0);
                if flush {
                    w.flush()?;
                    safe = true;
                }
            }
            since = if flush { 0 } else { since };
        }
        // Without a microphone nothing arrives.
        if since == 0 && !safe { Err(codec::FileError::Empty) } else { Ok(()) }
    };
    if let Err(e) = write() {
        if !safe {
            let _ = std::fs::remove_file(folder.join(ORIGINAL));
        }
        return Err(e.into());
    }
    for f in files {
        f?.finish()?;
    }
    let mut versions = Vec::new();
    match sound.filter(|_| heard[1]) {
        Some(s) => versions.push(heard_live(s)),
        None => std::fs::remove_file(folder.join(LIVE))?,
    }
    if !heard[2] {
        std::fs::remove_file(folder.join(SOUNDS))?;
    }
    complete(folder, measured, name, created, versions, heard[2])
}

impl App {
    // ---- reading a line ---------------------------------------------------------------------------

    pub(super) fn read_line(&mut self) {
        let line = phrases::line(self.state.takes.len());
        self.start_reading(ReadFor::Welcome, line.into());
        // The six voices are wanted as soon as the line is read. A failure will show when they are made.
        let (studio, engines) = (self.cfg.studio.clone(), self.files.engines.clone());
        self.spawn("get voices ready", move |job| engines.prepare(Way::AsLive, &*studio, job), |_, _| ());
    }

    pub(super) fn reads_first_line(&self) -> bool {
        self.state.reading.as_ref().is_some_and(|r| r.purpose == ReadFor::Welcome)
    }

    /// Somebody waits for a take in another voice. Whatever can wait does, because it would take them twice as long.
    pub(super) fn somebody_waits(&self) -> bool {
        self.takes.arriving || self.takes.render.is_some() || self.state.takes.iter().any(|t| t.versions.iter().any(|v| v.progress == Progress::Waiting))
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
        self.introduce(audio.clone());
        self.takes.arriving = true;
        let (folder, created, name) = (self.takes.folder.clone(), self.created(), self.next_name());
        self.start(
            "store take",
            Kind::Kept,
            move |_| new_take(&folder, created, |f| store_tracks(f, [&audio, &[], &[]], name, created, None)),
            move |app, r| {
                app.takes.arriving = false;
                if let Some(id) = app.took(r.map(|t| Take { report: Some(report), ..t })) {
                    app.takes.first = Some(id.clone());
                    for v in app.state.library.starters.clone().iter() {
                        app.revoice(&id, Sound { voice: v.clone(), tuning: Tuning::default() }, Way::AsLive);
                    }
                }
            },
        );
    }

    /// Lets the live engines know how the user speaks, now and after every start: the end of a line, as clean as the
    /// voice gets it live. Then their first words are as good as the rest.
    fn introduce(&mut self, line: Vec<f32>) {
        self.live.speaker = None;
        let (studio, file, kind) = (self.cfg.studio.clone(), self.cfg.data.join(live::SPEAKER), self.state.cleanup);
        let work = move |_: &Job| {
            const BLOCK: usize = 4800;
            // Once to find the level, and once with that level from the start.
            let mut gain = 0.0;
            let mut x = Vec::new();
            for _ in 0..2 {
                x.clone_from(&line);
                let mut clean = chain::clean(kind, gain, BLOCK);
                chain::run_all(&mut clean, &mut x, BLOCK);
                gain = clean.gain_db();
            }
            let x = &x[x.len().saturating_sub(KNOWN[1])..];
            if x.len() < KNOWN[0] {
                return Ok(false);
            }
            studio.know_speaker(x);
            // If this fails, the next start knows less. The take that is stored at the same time tells about a full disk.
            let _ = codec::write(&file, x, codec::Format::Wav, false);
            Ok(true)
        };
        self.start("know the user", Kind::Kept, work, |app, r| app.live.round += (r == Ok(true)) as u32);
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
        self.takes.recorded += 1;
        let number = self.takes.recorded;
        self.takes.recording = Some(Recording { number, out, from, written: 0 });
        self.state.recording = Some(0);
        let (folder, created, name, sound) = (self.takes.folder.clone(), self.created(), self.next_name(), self.state.sound.clone());
        self.start(
            "record",
            Kind::Kept,
            move |_| new_take(&folder, created, |f| write_recording(f, pieces, name, created, sound)),
            move |app, r| {
                // Still this one: it ended early, because the disk is full, for example.
                if app.takes.recording.as_ref().is_some_and(|r| r.number == number) {
                    app.record(false);
                }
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
        if end == r.from {
            return;
        }
        let piece = [&t.original, &t.voice, &t.sounds].map(|tape| {
            let mut x = vec![0.0; (end - r.from) as usize];
            tape.read(r.from, &mut x);
            x
        });
        r.written += end - r.from;
        r.from = end;
        // Fails only when the writer has given up; its message is on the way.
        let _ = r.out.send(piece);
        self.state.recording = Some((r.written / RATE as u64) as u32);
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
        self.start(
            "save last 30 s",
            Kind::Kept,
            move |_| new_take(&folder, created, |f| store_tracks(f, [&tracks[0][from..], &tracks[1][from..], &tracks[2][from..]], name, created, sound)),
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
        self.state.opening += 1;
        self.start(
            "import",
            Kind::Kept,
            move |job| {
                let a = codec::read(&source, |p| job.go_on(p))?;
                let x = convert(&a.samples, a.rate, RATE);
                let name = source.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                new_take(&folder, created, |f| store_tracks(f, [&x, &[], &[]], name, created, None))
            },
            move |app, r| {
                app.state.opening -= 1;
                match r {
                    Err(e) if e != JobError::Cancelled => app.raise(Problem::Unusable { name: shown, why: e.to_string() }),
                    r => _ = app.took(r),
                }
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
        // Listed now: a folder that appears later belongs to a new recording.
        let folders: Vec<PathBuf> = std::fs::read_dir(&self.takes.folder).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        if !self.takes.first.as_ref().is_some_and(|id| self.takes.path(id).is_dir()) {
            self.live.speaker = None;
        }
        self.tidy();
        self.spawn(
            "load takes",
            move |_| {
                let (mut good, mut bad) = (Vec::new(), None);
                for folder in folders {
                    let take = if folder.join(NOTES).exists() { load(&folder) } else { recover(&folder) };
                    match take {
                        Ok(t) => good.push(Arc::new(t)),
                        Err(_) if is_hollow(&folder) => _ = std::fs::remove_dir_all(&folder),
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

    /// What was deleted could have been restored until now, when the app closes or, if it could not do this then, starts
    /// again. The seconds that the engines know the user from are part of the first take and go with it: no list shows
    /// them, so nobody would think of deleting them.
    pub(super) fn tidy(&mut self) {
        let (trash, speaker, first) = (self.takes.trash.clone(), self.cfg.data.join(live::SPEAKER), self.takes.first.as_ref().map(|id| self.takes.path(id)));
        let work = move |_: &Job| {
            let _ = std::fs::remove_dir_all(&trash);
            if !first.is_some_and(|f| f.is_dir()) {
                let _ = std::fs::remove_file(&speaker);
            }
            Ok(())
        };
        self.store("empty the bin", work, |_, _| ());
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

    /// Writes the notes that have changed; the last time also those that failed before.
    pub(super) fn save_takes(&mut self, last: bool) {
        if self.takes.unsaved.is_empty() && !(last && !self.takes.failed.is_empty()) || self.takes.saving && !last {
            return;
        }
        let mut ids = std::mem::take(&mut self.takes.unsaved);
        ids.append(&mut self.takes.failed);
        ids.sort();
        ids.dedup();
        let list: Vec<_> = ids.iter().filter_map(|id| Some((self.takes.path(id), self.take(id)?.clone()))).collect();
        self.takes.saving = true;
        // One that fails is no reason to give up the others.
        let work = move |_: &Job| {
            let results: Vec<_> = list.iter().map(|(folder, t)| save(folder, t)).collect();
            results.into_iter().collect::<Result<(), _>>()
        };
        self.store("save takes", work, |app, r| {
            app.takes.saving = false;
            if r.is_err() {
                app.takes.failed.extend(ids);
            }
            app.saved_or(r.err());
        });
    }

    pub(super) fn delete_take(&mut self, id: TakeId) {
        let Some(take) = self.take(&id).cloned() else { return };
        if self.takes.deck.as_ref().is_some_and(|(t, _)| *t == id) {
            self.takes.deck = None;
            self.state.player = Default::default();
        }
        self.takes.render.iter().filter(|r| r.take == id).for_each(|r| r.job.cancel());
        self.state.takes.edit(|l| l.retain(|t| t.id != id));
        let (from, to) = (self.takes.path(&id), self.takes.trash.join(&id.0));
        self.store(
            "delete take",
            move |_| {
                std::fs::create_dir_all(to.parent().unwrap_or(&to))?;
                // An older one with the same name can no longer be restored.
                let _ = std::fs::remove_dir_all(&to);
                Ok(std::fs::rename(from, to)?)
            },
            move |app, r| match r {
                Ok(()) => app.raise(Problem::TakeDeleted(id)),
                Err(e) => {
                    app.saved_or(Some(e));
                    app.took(Ok((*take).clone()));
                }
            },
        );
    }

    pub(super) fn restore_take(&mut self, id: TakeId) {
        let (from, to) = (self.takes.trash.join(&id.0), self.takes.path(&id));
        self.store(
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
    pub(super) fn revoice(&mut self, id: &TakeId, sound: Sound, way: Way) -> Option<usize> {
        let t = self.take(id)?;
        let usable = |v: &Version| v.sound == sound && v.way == way && !v.live && !matches!(v.progress, Progress::Failed(_));
        if let Some(i) = t.versions.iter().position(usable) {
            return Some(i);
        }
        if t.versions.len() + 1 >= SIDES {
            self.raise(Problem::CannotDo("This take has too many versions".into()));
            return None;
        }
        // A conversion that was given up may still be writing its file.
        let free = |f: &String| t.versions.iter().all(|v| v.file != *f) && !self.takes.render.iter().any(|r| r.take == *id && r.file == *f);
        let file = (1..).map(|n| format!("voice-{n}.wav")).find(free)?;
        self.state.takes.edit(|l| {
            let t = Arc::make_mut(l.iter_mut().find(|t| t.id == *id)?);
            t.versions.push(Version { sound, file, live: false, way, progress: Progress::Waiting });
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
        let Some(v) = self.take(id).and_then(|t| t.versions.get(i)).cloned() else { return };
        match self.takes.render.iter().find(|r| r.take == *id && r.file == v.file) {
            Some(r) => r.job.cancel(),
            // It may have finished in this moment.
            None if v.progress == Progress::Waiting => self.edit_version(id, &v.file, Progress::Failed(JobError::Cancelled.to_string())),
            None => {}
        }
    }

    pub(super) fn delete_version(&mut self, id: &TakeId, i: usize) {
        let Some(file) = self.take(id).and_then(|t| t.versions.get(i)).map(|v| v.file.clone()) else { return };
        self.takes.render.iter().filter(|r| r.take == *id && r.file == file).for_each(|r| r.job.cancel());
        self.takes.previews.retain(|f| *f != file);
        if self.takes.deck.as_ref().is_some_and(|(t, _)| t == id) {
            // Its sides are numbered like the versions.
            self.takes.deck = None;
            self.state.player = Player { looping: self.state.player.looping, ..Default::default() };
        }
        self.edit_take(id, |t| _ = t.versions.remove(i));
        let path = self.takes.path(id).join(file);
        self.store("delete version", move |_| Ok(std::fs::remove_file(path)?), |_, _| ());
    }

    pub(super) fn trim_take(&mut self, id: &TakeId, part: Option<[f32; 2]>) {
        let part = sane_trim(part);
        if self.take(id).is_none_or(|t| t.trim == part) {
            return;
        }
        self.edit_take(id, |t| t.trim = part);
        if let Some((_, d)) = self.takes.deck.as_ref().filter(|(t, _)| t == id) {
            d.set_range(part.unwrap_or([0.0, 1.0]));
        }
    }

    /// Which engine is at work for a take.
    pub(super) fn converting(&self) -> Option<Way> {
        self.takes.render.as_ref().map(|r| r.way)
    }

    fn step_renders(&mut self) {
        if let Some((take, file, p)) = self.takes.render.as_ref().map(|r| (r.take.clone(), r.file.clone(), r.job.progress())) {
            self.edit_version(&take, &file, Progress::Working(p));
        }
        while self.takes.render.is_none() {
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
            let (order, file, take, name) = (Order { voice, sound: v.sound.clone(), way: v.way, cleanup, user, first: true, hurry: !self.live.is_running() }, v.file.clone(), id.clone(), v.file.clone());
            let job = self.spawn(
                "convert take",
                move |job| {
                    let original: Audio = codec::read(&folder.join(ORIGINAL), |p| job.go_on(0.05 * p))?;
                    let y = render(&*studio, &engines, &original, &order, job)?;
                    Ok(codec::write(&folder.join(&file), &y, codec::Format::Wav, true)?)
                },
                move |app, r| {
                    app.takes.render = None;
                    app.edit_version(&take, &name, r.map_or_else(|e| Progress::Failed(e.to_string()), |()| Progress::Done));
                    app.edit_take(&take, |_| ());
                },
            );
            self.edit_version(&id, &v.file, Progress::Working(0.0));
            self.takes.render = Some(Render { take: id, file: v.file, way: v.way, job });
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
        self.start(
            "export",
            Kind::Kept,
            move |job| {
                let mut x = codec::read(&folder.join(file), |p| job.go_on(0.5 * p))?.samples;
                if t.sounds {
                    let sounds = codec::read(&folder.join(SOUNDS), |_| true)?.samples;
                    x.iter_mut().zip(sounds).for_each(|(x, s)| *x += s);
                }
                if let Some(part) = t.trim {
                    x = cut(&x, part);
                }
                to_loudness(&mut x, FILE_LUFS);
                Ok(codec::export(&out, &name, &x, format, side != Side::Original)?)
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

    pub(super) fn preview(&mut self, voice: VoiceId, way: Way) {
        let Some(id) = self.takes.first.clone().filter(|id| self.take(id).is_some()) else {
            return self.raise(Problem::CannotDo("Record yourself once to hear voices".into()));
        };
        self.forget_previews(&id);
        let tuning = self.tunings.get(&voice).cloned().unwrap_or_default();
        let sound = Sound { voice, tuning };
        let known = self.take(&id).is_some_and(|t| t.versions.iter().any(|v| v.sound == sound && v.way == way));
        if let Some(i) = self.revoice(&id, sound, way) {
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
            self.takes.render.iter().filter(|r| r.take == *id).for_each(|r| r.job.cancel());
            self.edit_take(id, |t| t.versions.clear());
        }
    }

    /// Nobody waits for these any more.
    pub(super) fn cancel_drafts(&mut self) {
        let Some(t) = self.takes.first.as_ref().and_then(|id| self.take(id)) else { return };
        let draft = |file: &str| t.versions.iter().any(|v| v.file == file && is_draft(&v.sound.voice));
        self.takes.render.iter().filter(|r| r.take == t.id && draft(&r.file)).for_each(|r| r.job.cancel());
    }

    /// Removes the first take's versions in blends that were only tried. The others move up, so the player
    /// starts over.
    pub(super) fn forget_drafts(&mut self) {
        self.cancel_drafts();
        let Some(id) = self.takes.first.clone() else { return };
        let gone: Vec<PathBuf> = self.take(&id).into_iter().flat_map(|t| &t.versions).filter(|v| is_draft(&v.sound.voice)).map(|v| self.takes.path(&id).join(&v.file)).collect();
        if gone.is_empty() {
            return;
        }
        if self.takes.deck.as_ref().is_some_and(|(t, _)| *t == id) {
            (self.takes.deck, self.takes.wanted) = (None, None);
            self.takes.loading.clear();
            self.state.player = Default::default();
        }
        self.edit_take(&id, |t| t.versions.retain(|v| !is_draft(&v.sound.voice)));
        self.store(
            "delete drafts",
            move |_| {
                gone.iter().for_each(|f| _ = std::fs::remove_file(f));
                Ok(())
            },
            |_, _| (),
        );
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
            d.set_range(t.trim.unwrap_or([0.0, 1.0]));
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
            let output = self.devices.listening(&self.state.devices.headphones).map(|d| d.uid.clone());
            if let Some((_, d)) = &mut self.takes.deck
                && d.has(slot)
            {
                let played = output.and_then(|uid| d.play(&*self.cfg.backend, &uid, slot).map_err(|e| format!("Sound cannot be played: {e}")));
                self.takes.wanted = None;
                self.state.player.side = side;
                self.state.player.take = Some(id);
                if let Err(why) = played {
                    self.raise(Problem::CannotDo(why));
                }
            }
        }
        if let Some((_, d)) = &mut self.takes.deck {
            let output = self.devices.listening(&self.state.devices.headphones).ok().map(|d| d.uid.clone());
            let went_on = d.look_after(&*self.cfg.backend, output.as_deref());
            self.state.player.playing = d.playing();
            if let Err(e) = went_on {
                self.raise(Problem::CannotDo(format!("Sound cannot be played: {e}")));
            }
        }
    }

    /// All streams to this output are gone, or all there are.
    pub(super) fn players_lost(&mut self, uid: Option<&str>) {
        if let Some((_, d)) = self.takes.deck.as_mut().filter(|(_, d)| uid.is_none() || d.device() == uid) {
            d.rest(true);
        }
        self.board.device_lost(uid);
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
        self.save_takes(false);
    }
}

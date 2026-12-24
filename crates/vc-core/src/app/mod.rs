//! The control thread: takes commands, looks after everything every few milliseconds, publishes
//! snapshots. The working state is the published one, so there is no second truth to keep in step.

mod board;
mod devices;
mod files;
mod live;
mod shortcuts;
mod strain;
mod takes;
mod voices;

use crate::{
    chain,
    command::{Command, Fact, Permission},
    handle::{Config, Msg, Published},
    graph::Meters,
    keys::HotAction,
    jobs::{Launch, Unfinished},
    notice::{self, Notices, Part, Problem},
    pitch,
    settings::{self, Settings},
    state::{Light, List, Pad, Silent, State, Tuning, Way},
    store::{Recovery, Versioned},
};
use std::{collections::BTreeMap, sync::Arc, sync::mpsc::Sender};
use vc_voice::VoiceId;

/// Changes come in bursts; the file is written when they pause, seconds.
const SAVE_AFTER: f64 = 0.5;

pub(crate) struct App {
    cfg: Config,
    pub(crate) tx: Sender<Msg>,
    pub(crate) launch: Launch,
    pub(crate) unfinished: Unfinished,
    /// Jobs in flight.
    pub(crate) running: usize,
    /// Seconds on the backend's clock.
    now: f64,
    state: State,
    published: Published,
    notices: Notices,
    file: Versioned,
    saved: Settings,
    /// When unsaved changes were first seen. `None`: all is saved.
    unsaved: Option<f64>,
    saving: bool,
    /// The last save did not work.
    save_failed: bool,
    tunings: BTreeMap<VoiceId, Tuning>,
    live: live::Engine,
    devices: devices::Devices,
    takes: takes::Takes,
    files: files::Files,
    board: board::Sounds,
    clone: Option<voices::CloneRun>,
    /// The blend that is being tried, and how many were.
    draft: (usize, Option<Arc<vc_voice::Voice>>),
    /// Shortcuts whose keys are down and that end when they are released.
    held: Vec<HotAction>,
    /// When the look at the microphone's level ends by itself.
    check_until: f64,
    /// The user wants everything gone.
    erase: bool,
}

/// Nobody should forget an open microphone, seconds.
const CHECK: f64 = 60.0;
/// An empty file in the data folder while everything is being deleted. If a start finds it, something was left. The folder may
/// have been chosen by hand, so the file has a name that nobody else uses.
const DELETING: &str = ".deleting-everything";

impl App {
    pub(crate) fn new(cfg: Config, tx: Sender<Msg>, published: Published, meters: Arc<Meters>, launch: Launch) -> Self {
        let created = std::fs::create_dir_all(&cfg.data);
        // Once more, and only if the note can go: it must never meet what is recorded after this start.
        let note = cfg.data.join(DELETING);
        let asked = note.is_file();
        let gone = asked && std::fs::remove_file(&note).is_ok() && delete_all(&cfg.data);
        let _ = std::fs::remove_file(&note);
        let file = Versioned::new(cfg.data.join("settings.json"), settings::VERSION);
        let (saved, recovery) = file.load::<Settings>();
        let saved = sane(saved);
        let mut app = Self {
            now: cfg.backend.now(), live: live::Engine::new(&cfg, saved.gains.clone(), meters.clone()), devices: devices::Devices::new(&cfg, &saved),
            takes: takes::Takes::new(&cfg, saved.first_take.clone(), meters), files: Default::default(), board: Default::default(), clone: None, draft: (0, None), held: Vec::new(), check_until: 0.0, erase: false,
            tunings: saved.tunings.clone(), running: 0, state: State::default(), published, notices: Notices::default(), file, unsaved: None,
            saving: false, save_failed: false, saved, cfg, tx, launch, unfinished: Default::default(),
        };
        if let Err(e) = created {
            app.raise(Problem::CannotSave { why: e.into(), folder: app.cfg.data.clone() });
        }
        if asked && !gone {
            app.raise(Problem::NotDeleted(app.cfg.data.clone()));
        }
        if let Some(Recovery::Partly { kept } | Recovery::Backup { kept } | Recovery::Reset { kept }) = recovery {
            app.raise(Problem::SettingsRepaired(kept));
        }
        app.restore();
        app
    }

    /// Builds the first state from the settings. Never opens the microphone.
    fn restore(&mut self) {
        let s = self.saved.clone();
        let st = &mut self.state;
        st.first_run = !s.welcomed;
        st.own_pitch = s.own_pitch;
        st.cleanup = s.cleanup;
        st.quality.automatic = s.quality.is_none();
        st.quality.now = s.quality.unwrap_or(live::UNMEASURED);
        // It goes back by itself where it is not needed any more. Every engine has two steps.
        st.live.step = s.step.min(2);
        st.presets = s.presets.into();
        st.characters = chain::characters().into();
        st.board.volumes = s.volumes;
        (st.export, st.way) = (s.export, s.way);
        st.size = s.size;
        st.library.all = s.all_voices;
        st.hotkeys = Arc::new(s.hotkeys);
        (st.devices.microphone, st.devices.headphones) = (s.microphone, s.headphones);
        self.load_library();
        // A voice may have left the library since. Its shortcut would do nothing.
        let there = |l: Vec<VoiceId>| -> List<VoiceId> { l.into_iter().filter(|id| self.voice(id).is_some()).collect::<Vec<_>>().into() };
        (self.state.library.favourites, self.state.library.recents) = (there(s.favourites), there(s.recents));
        self.refresh_library();
        if let Some(v) = s.voice {
            self.choose(v, false);
        }
        self.set_loads(s.loads);
        self.test_later();
        self.load_pads(s.pads);
        self.load_takes();
        self.look_at_devices();
    }

    fn remembered(&self) -> Settings {
        let st = &self.state;
        Settings {
            welcomed: !st.first_run, first_take: self.takes.first.clone(), own_pitch: st.own_pitch, voice: st.sound.as_ref().map(|s| s.voice.clone()),
            tunings: self.tunings.clone(), favourites: st.library.favourites.to_vec(), all_voices: st.library.all, recents: st.library.recents.to_vec(), presets: st.presets.to_vec(),
            quality: (!st.quality.automatic).then_some(st.quality.now), loads: st.quality.loads, step: st.live.step, cleanup: st.cleanup, gains: self.live.gains.clone(),
            microphone: st.devices.microphone.clone(), headphones: st.devices.headphones.clone(), cable: self.devices.cable.clone(),
            private: self.devices.private.clone(), pads: st.board.pads.to_vec(), volumes: st.board.volumes, hotkeys: (*st.hotkeys).clone(), export: st.export.clone(), way: st.way, size: st.size,
        }
    }

    pub(crate) fn receive(&mut self, m: Msg) {
        match m {
            Msg::Command(c) => self.run(c),
            Msg::Done(f) => f(self),
            Msg::Quit => {}
        }
    }

    fn run(&mut self, c: Command) {
        use Command::*;
        match c {
            Power(on) => self.power(on),
            TryAgain => self.try_again(),
            Mute(on) => self.state.live.muted = on,
            HearMyself { on, anyway } => self.hear_myself(on, anyway),
            SpeakAsMe(on) => self.speak_as_me(on),
            Compare(on) => self.state.live.comparing = on,
            LessDelay => self.less_delay(),

            Choose(v) => self.choose(v, true),
            Offset(x) => self.tune(|t| t.offset = x),
            Expression(x) => self.tune(|t| t.expression = x),
            SetShape(x) => self.tune(|t| t.shape = x),
            SetCharacter(x) => self.tune(|t| t.character = x),
            UseCharacter(id) => self.use_character(&id),
            ResetTuning => self.tune(|t| *t = Tuning::default()),
            SetQuality(q) => self.set_quality(q),
            MeasureAgain => self.measure_again(),
            SetCleanup(c) => {
                self.state.cleanup = c;
                self.notices.clear(|p| matches!(p, Problem::Noisy));
            }
            SavePreset(name) => self.save_preset(name),
            UsePreset(id) => self.use_preset(id),
            RenamePreset(id, name) => self.state.presets.edit(|l| l.iter_mut().filter(|p| p.id == id).for_each(|p| p.name.clone_from(&name))),
            DeletePreset(id) => {
                self.state.presets.edit(|l| l.retain(|p| p.id != id));
                self.edit_hotkeys(|h| h.unbind(HotAction::Preset(id)));
            }

            Search(q) => {
                self.state.library.query = q;
                self.refresh_library();
            }
            AllVoices(on) => self.state.library.all = on,
            Favourite(v, on) => self.favourite(v, on),
            Preview(v) => self.preview(v, Way::AsLive),
            PreviewAs(v, way) => self.preview(v, way),
            Blend { parts, name } => self.blend(parts, name),
            TryBlend(parts) => self.try_blend(parts),
            RenameVoice(v, name) => self.rename_voice(v, name),
            DeleteVoice(v) => self.delete_voice(v),

            CloneStart { name, whose } => self.clone_start(name, whose),
            CloneMore => self.clone_more(),
            CloneAddFile(p) => self.clone_add_file(p),
            CloneFinish => self.clone_finish(),
            CloneStop => self.clone_stop(),
            CloneCancel => self.clone_cancel(),

            ReadLine => self.read_line(),
            StopReading => self.stop_reading(),
            FinishFirstRun => self.state.first_run = false,
            Record(on) => self.record(on),
            SaveLast30 => self.save_last_30(),
            AddTake(p) => self.add_take(p),
            Revoice(t, s) => _ = self.revoice(&t, s, self.state.way),
            CancelVersion(t, i) => self.cancel_version(&t, i),
            DeleteVersion(t, i) => self.delete_version(&t, i),
            TrimTake(t, part) => self.trim_take(&t, part),
            RenameTake(t, name) => self.edit_take(&t, |t| t.name = name),
            DeleteTake(t) => self.delete_take(t),
            RestoreTake(t) => self.restore_take(t),
            ExportTake(t, side) => self.export_take(&t, side),
            Play(t, side) => self.play(t, side),
            Pause => self.pause(),
            Seek(x) => self.seek(x),
            Loop(on) => self.set_looping(on),

            ConvertFiles(paths, sound, format) => self.convert_files(paths, sound, format),
            CancelFile(id) => self.cancel_file(id),
            RetryFile(id) => self.retry_file(id),
            ForgetFile(id) => self.forget_file(id),
            SetExport(e) => self.state.export = e,
            SetWay(w) => self.state.way = w,
            SetSize(x) => self.state.size = x,

            AddPad(p) => self.add_pad(p),
            PlayPad(id) => self.play_pad(id),
            StopPad(id) => self.stop_pads(Some(id)),
            StopSounds => self.stop_pads(None),
            EditPad { id, name, folder, volume, looped } => self.edit_pad(id, |p| {
                *p = Pad { name, folder, volume, looped, ..p.clone() }.sane();
            }),
            DeletePad(id) => self.delete_pad(id),
            RestorePad => self.restore_pad(),
            MovePad { id, to } => self.move_pad(id, to),
            SetVolumes(v) => self.state.board.volumes = v.sane(),

            Microphone(c) => self.choose_microphone(c),
            Headphones(c) => self.choose_headphones(c),
            CheckMicrophone(on) => self.check_microphone(on),
            Private { uid, private } => self.set_private(uid, private),
            UseCable(uid) => self.use_cable(uid),
            Tell(f) => self.told(f),

            EnableHotkeys(on) => self.edit_hotkeys(|h| h.enabled = on),
            Bind(b) => self.bind(b),
            Unbind(a) => self.edit_hotkeys(|h| h.unbind(a)),
            ResetHotkeys => self.edit_hotkeys(|h| *h = crate::keys::Hotkeys { enabled: h.enabled, ..Default::default() }),
            Hotkey { action, pressed } => self.hotkey(action, pressed),

            Erase => self.erase(),

            Fix(id) => {
                if let Some(n) = self.notices.remove(id)
                    && let (_, notice::Fix::Do(c)) = n.problem.fix()
                {
                    self.run(*c);
                }
            }
            Dismiss(id) => self.notices.dismiss(id),
        }
    }

    fn told(&mut self, f: Fact) {
        match f {
            Fact::Microphone(p) => {
                let before = std::mem::replace(&mut self.devices.permission, p);
                if p == Permission::Granted && before != p {
                    self.notices.clear(|p| matches!(p, Problem::MicNotAsked | Problem::MicDenied | Problem::MicDead(_)));
                    self.reopen();
                }
                // The answer to the question was no.
                if p == Permission::Denied && self.notices.has(|p| matches!(p, Problem::MicNotAsked)) {
                    self.notices.clear(|p| matches!(p, Problem::MicNotAsked));
                    self.raise(Problem::MicDenied);
                }
            }
            Fact::Driver { installed, bundled } => self.devices.driver = Some((installed, bundled)),
            Fact::Install(step) => self.devices.install = Some(step),
            Fact::Heard(h) => self.devices.heard = Some(h),
            Fact::InSight(on) => self.live.in_sight = on,
            Fact::SavesPower(on) => self.live.saves_power = on,
        }
        self.look_at_devices();
    }

    fn check_microphone(&mut self, on: bool) {
        if on {
            self.ask_for_microphone();
        }
        (self.state.checking, self.check_until) = (on, self.now + CHECK);
    }

    fn erase(&mut self) {
        self.erase = true;
        self.power(false);
        self.check_microphone(false);
        self.record(false);
        self.stop_reading();
        self.pause();
        self.stop_pads(None);
        // They would start the app's work again while it closes.
        self.edit_hotkeys(|h| h.enabled = false);
    }

    fn raise(&mut self, p: Problem) {
        self.notices.raise(p, self.now);
    }

    /// Everything that needs looking after, then a new snapshot if something changed.
    pub(crate) fn step(&mut self) {
        self.now = self.cfg.backend.now();
        self.state.checking &= self.now < self.check_until;
        self.step_live();
        self.step_takes();
        self.step_files();
        self.step_clone();
        self.step_board();
        self.notices.expire(self.now);
        self.publish();
        self.save_when_due();
    }

    /// Sound flows or something moves on the screen.
    pub(crate) fn busy(&self) -> bool {
        self.live.is_running() || self.running > 0 || self.state.player.playing || self.unsaved.is_some() || self.board.busy()
    }

    fn publish(&mut self) {
        if std::mem::take(&mut self.notices.changed) {
            self.state.notices = self.notices.list().into();
        }
        for (part, idle) in [(Part::Microphone, self.mic_light()), (Part::Voice, self.voice_light()), (Part::Output, self.output_light())] {
            let trouble = self.notices.light(part).filter(|_| idle != Light::Dark);
            self.state.strip[part as usize] = trouble.map_or(idle, |t| t.max(idle));
        }
        let culprit = match self.state.live.silent {
            Some(Silent::NoMicrophone | Silent::DeadMicrophone) => Some(Part::Microphone),
            Some(Silent::NoVoice | Silent::Fault) => Some(Part::Voice),
            Some(Silent::NoVirtualMic) => Some(Part::Output),
            Some(Silent::Starting | Silent::Muted) | None => None,
        };
        if let Some(p) = culprit {
            self.state.strip[p as usize] = Light::Red;
        }
        let sample = self.takes.first.as_ref().filter(|id| self.state.takes.iter().any(|t| t.id == **id));
        if self.state.library.sample.as_ref() != sample {
            self.state.library.sample = sample.cloned();
        }
        let mut slot = self.published.lock().unwrap_or_else(|e| e.into_inner());
        if **slot == self.state && self.state.revision > 0 {
            return;
        }
        self.state.revision += 1;
        *slot = Arc::new(self.state.clone());
        drop(slot);
        if self.unsaved.is_none() && self.remembered() != self.saved {
            self.unsaved = Some(self.now);
        }
        (self.cfg.wake)();
    }

    fn save_when_due(&mut self) {
        if self.saving || self.unsaved.is_none_or(|t| self.now - t < SAVE_AFTER) {
            return;
        }
        let settings = self.remembered();
        self.unsaved = None;
        if settings == self.saved {
            return;
        }
        self.saving = true;
        let (file, copy) = (self.file.clone(), settings.clone());
        self.store("save", move |_| Ok(file.save(&copy)?), move |app, r| {
            app.saving = false;
            // Not saved again until something changes or the app quits: a full disk would not get
            // better by trying.
            app.saved = settings;
            app.save_failed = r.is_err();
            app.saved_or(r.err());
        });
    }

    fn saved_or(&mut self, e: Option<crate::jobs::JobError>) {
        match e {
            None => self.notices.clear(|p| matches!(p, Problem::CannotSave { .. })),
            Some(crate::jobs::JobError::File(why)) => self.raise(Problem::CannotSave { why, folder: self.cfg.data.clone() }),
            Some(_) => {}
        }
    }

    /// Fades out, closes the devices, stops the jobs and saves.
    pub(crate) fn quit(mut self) {
        self.keep_gain();
        self.live.shut_down();
        self.takes.shut_down();
        self.files.shut_down();
        self.clone.iter_mut().for_each(voices::CloneRun::stop);
        if self.erase {
            // Whatever happens from here on, the next start finishes it before it loads anything.
            let _ = std::fs::write(self.cfg.data.join(DELETING), "");
            std::mem::take(&mut self.unfinished).wait();
            delete_all(&self.cfg.data);
            return;
        }
        self.save_takes(true);
        self.tidy();
        let settings = self.remembered();
        if settings != self.saved || self.saving || self.save_failed {
            let file = self.file.clone();
            self.store("save", move |_| Ok(file.save(&settings)?), |_, _| ());
        }
        self.unfinished.wait();
    }
}

/// Only what this app has made: the folder may have been chosen by hand and hold other things. Whether nothing is left.
fn delete_all(data: &std::path::Path) -> bool {
    let ours = |p: &std::path::Path| {
        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        // What an interrupted save has left behind, see `store::into_place`.
        let rest = |of: &str| name.strip_prefix(of).and_then(|n| n.strip_suffix(".tmp")).is_some_and(|n| n.len() == 16);
        ["takes", "trash", "sounds", "voices", live::SPEAKER, "settings.json", "settings.backup.json", "settings.damaged.json", "settings.newer.json"].contains(&&*name)
            || rest("settings.")
            || rest("speaker.")
    };
    let left = || std::fs::read_dir(data).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| ours(p)).collect::<Vec<_>>();
    let delete = |p: &std::path::Path| _ = if p.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
    let note = data.join(DELETING);
    let _ = std::fs::write(&note, "");
    // Folders go to the bin first. A conversion that cannot stop at once may still write a file, and a folder that gets
    // one while it is being deleted stays. In a folder that has moved away it cannot. Windows moves no folder with an open
    // file in it, so there it takes more than one try.
    let (bin, started) = (data.join("trash"), std::time::Instant::now());
    while started.elapsed() < std::time::Duration::from_secs(2) {
        let _ = std::fs::create_dir_all(&bin);
        for p in left().into_iter().filter(|p| *p != bin) {
            let binned = bin.join(format!("{:016x}", crate::store::random()));
            delete(if std::fs::rename(&p, &binned).is_ok() { &binned } else { &p });
        }
        delete(&bin);
        if left().is_empty() {
            let _ = std::fs::remove_file(&note);
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    false
}

/// Settings may come from a damaged or edited file.
fn sane(s: Settings) -> Settings {
    let preset = |mut p: crate::state::Preset| {
        p.sound.tuning = p.sound.tuning.sane();
        p
    };
    Settings {
        own_pitch: s.own_pitch.filter(pitch::sane), tunings: s.tunings.into_iter().map(|(v, t)| (v, t.sane())).collect(), presets: s.presets.into_iter().map(preset).collect(),
        gains: s.gains.into_iter().filter(|(_, g)| g.abs() <= 60.0).collect(), pads: s.pads.into_iter().map(Pad::sane).collect(), volumes: s.volumes.sane(), ..s
    }
}

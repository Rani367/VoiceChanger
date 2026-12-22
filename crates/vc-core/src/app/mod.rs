//! The control thread: takes commands, looks after everything every few milliseconds, publishes
//! snapshots. The working state is the published one, so there is no second truth to keep in step.

mod board;
mod devices;
mod files;
mod live;
mod shortcuts;
mod takes;
mod voices;

use crate::{
    chain,
    command::{Command, Fact, Permission},
    handle::{Config, Msg, Published},
    graph::Meters,
    notice::{self, Notices, Part, Problem},
    settings::{self, Settings},
    state::{Light, State, Tuning},
    store::{Recovery, Versioned},
};
use std::{collections::BTreeMap, sync::Arc, sync::mpsc::Sender};
use vc_voice::VoiceId;

/// Changes come in bursts; the file is written when they pause, seconds.
const SAVE_AFTER: f64 = 0.5;

pub(crate) struct App {
    cfg: Config,
    pub(crate) tx: Sender<Msg>,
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
    tunings: BTreeMap<VoiceId, Tuning>,
    live: live::Engine,
    devices: devices::Devices,
    takes: takes::Takes,
    files: files::Files,
    board: board::Sounds,
    clone: Option<voices::CloneRun>,
}

impl App {
    pub(crate) fn new(cfg: Config, tx: Sender<Msg>, published: Published, meters: Arc<Meters>) -> Self {
        let created = std::fs::create_dir_all(&cfg.data);
        let file = Versioned::new(cfg.data.join("settings.json"), settings::VERSION);
        let (saved, recovery) = file.load::<Settings>();
        let mut app = Self {
            now: cfg.backend.now(), live: live::Engine::new(&cfg, saved.gains.clone(), meters.clone()), devices: devices::Devices::new(&cfg, &saved),
            takes: takes::Takes::new(&cfg, saved.first_take.clone(), meters), files: Default::default(), board: Default::default(), clone: None,
            tunings: saved.tunings.clone(), running: 0, state: State::default(), published, notices: Notices::default(), file, unsaved: None,
            saving: false, saved, cfg, tx,
        };
        if let Err(e) = created {
            app.raise(Problem::CannotSave { why: e.into(), folder: app.cfg.data.clone() });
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
        st.quality.now = s.quality.unwrap_or_default();
        st.library.favourites = s.favourites.into();
        st.library.recents = s.recents.into();
        st.presets = s.presets.into();
        st.characters = chain::characters().into();
        st.board.volumes = s.volumes;
        st.export = s.export;
        st.hotkeys = Arc::new(s.hotkeys);
        (st.devices.microphone, st.devices.headphones) = (s.microphone, s.headphones);
        self.load_library();
        if let Some(v) = s.voice {
            self.choose(v, false);
        }
        if self.state.first_run {
            // The welcome converts a sentence at once.
            let (studio, engines) = (self.cfg.studio.clone(), self.files.engines.clone());
            self.spawn("warm up", move |_| engines.warm(&*studio), |_, _| ());
        }
        self.set_loads(s.loads);
        self.load_pads(s.pads);
        self.load_takes();
        self.look_at_devices();
    }

    fn remembered(&self) -> Settings {
        let st = &self.state;
        Settings {
            welcomed: !st.first_run, first_take: self.takes.first.clone(), own_pitch: st.own_pitch, voice: st.sound.as_ref().map(|s| s.voice.clone()),
            tunings: self.tunings.clone(), favourites: st.library.favourites.to_vec(), recents: st.library.recents.to_vec(), presets: st.presets.to_vec(),
            quality: (!st.quality.automatic).then_some(st.quality.now), loads: st.quality.loads, cleanup: st.cleanup, gains: self.live.gains.clone(),
            microphone: st.devices.microphone.clone(), headphones: st.devices.headphones.clone(), cable: self.devices.cable.clone(),
            private: self.devices.private.clone(), pads: st.board.pads.to_vec(), volumes: st.board.volumes, hotkeys: (*st.hotkeys).clone(), export: st.export.clone(),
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
            Mute(on) => self.state.live.muted = on,
            HearMyself { on, anyway } => self.hear_myself(on, anyway),
            SpeakAsMe(on) => self.speak_as_me(on),
            Compare(on) => self.state.live.comparing = on,
            LessDelay => self.less_delay(),

            Choose(v) => self.choose(v, true),
            Offset(x) => self.tune(|t| t.offset = x.clamp(-24.0, 24.0)),
            Expression(x) => self.tune(|t| t.expression = x.clamp(-1.0, 1.0)),
            SetShape(x) => self.tune(|t| t.shape = x),
            SetCharacter(x) => self.tune(|t| t.character = x),
            UseCharacter(id) => self.use_character(&id),
            ResetTuning => self.tune(|t| *t = Tuning::default()),
            SetQuality(q) => self.set_quality(q),
            SetCleanup(c) => {
                self.state.cleanup = c;
                self.notices.clear(|p| matches!(p, Problem::Noisy));
            }
            SavePreset(name) => self.save_preset(name),
            UsePreset(id) => self.use_preset(id),
            RenamePreset(id, name) => self.state.presets.edit(|l| l.iter_mut().filter(|p| p.id == id).for_each(|p| p.name.clone_from(&name))),
            DeletePreset(id) => self.state.presets.edit(|l| l.retain(|p| p.id != id)),

            Search(q) => {
                self.state.library.query = q;
                self.refresh_library();
            }
            Favourite(v, on) => self.favourite(v, on),
            Preview(v) => self.preview(v),
            Blend { parts, name } => self.blend(parts, name),
            RenameVoice(v, name) => self.rename_voice(v, name),
            DeleteVoice(v) => self.delete_voice(v),

            CloneStart { name, whose } => self.clone_start(name, whose),
            CloneMore => self.clone_more(),
            CloneAddFile(p) => self.clone_add_file(p),
            CloneFinish => self.clone_finish(),
            CloneCancel => self.clone_cancel(),

            ReadLine => self.read_line(),
            StopReading => self.stop_reading(),
            FinishFirstRun => self.state.first_run = false,
            Record(on) => self.record(on),
            SaveLast30 => self.save_last_30(),
            AddTake(p) => self.add_take(p),
            Revoice(t, s) => _ = self.revoice(&t, s),
            CancelVersion(t, i) => self.cancel_version(&t, i),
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

            AddPad(p) => self.add_pad(p),
            PlayPad(id) => self.play_pad(id),
            StopPad(id) => self.stop_pads(Some(id)),
            StopSounds => self.stop_pads(None),
            EditPad { id, name, folder, volume, looped } => self.edit_pad(id, |p| {
                (p.name, p.folder, p.volume, p.looped) = (name, folder, volume.clamp(0.0, 1.0), looped);
            }),
            DeletePad(id) => self.delete_pad(id),
            SetVolumes(v) => self.state.board.volumes = v,

            Microphone(c) => self.choose_microphone(c),
            Headphones(c) => self.choose_headphones(c),
            Private { uid, private } => self.set_private(uid, private),
            UseCable(uid) => self.use_cable(uid),
            Tell(f) => self.told(f),

            EnableHotkeys(on) => self.edit_hotkeys(|h| h.enabled = on),
            Bind(b) => self.bind(b),
            Unbind(a) => self.edit_hotkeys(|h| h.unbind(a)),
            ResetHotkeys => self.edit_hotkeys(|h| *h = crate::keys::Hotkeys { enabled: h.enabled, ..Default::default() }),
            Hotkey { action, pressed } => self.hotkey(action, pressed),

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
            }
            Fact::Driver { installed, bundled } => self.devices.driver = Some((installed, bundled)),
            Fact::Install(step) => self.devices.install = Some(step),
            Fact::Heard(h) => self.devices.heard = Some(h),
        }
        self.look_at_devices();
    }

    fn raise(&mut self, p: Problem) {
        self.notices.raise(p, self.now);
    }

    /// Everything that needs looking after, then a new snapshot if something changed.
    pub(crate) fn step(&mut self) {
        self.now = self.cfg.backend.now();
        self.step_live();
        self.step_takes();
        self.step_files();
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
        let (file, copy, order) = (self.file.clone(), settings.clone(), self.state.revision);
        self.spawn("save", move |_| Ok(file.save(order, &copy)?), move |app, r| {
            app.saving = false;
            // Not saved again until something changes: a full disk would not get better by trying.
            app.saved = settings;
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
    pub(crate) fn quit(&mut self) {
        self.keep_gain();
        self.live.shut_down();
        self.takes.shut_down();
        self.files.shut_down();
        self.save_takes_now();
        let settings = self.remembered();
        if settings != self.saved || self.saving {
            let _ = self.file.save(u64::MAX, &settings);
        }
    }
}

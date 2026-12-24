//! Voices and sounds: choosing, tuning, presets, and voices the user makes.

use super::{App, takes::file_name};
use crate::{
    chain::Character,
    coach::{Hint, Report},
    codec,
    jobs::{Job, JobError},
    level::RATE,
    library::{self, Personal, Query, Sort},
    notice::Problem,
    phrases, pitch,
    state::{CloneStage, Cloning, Preset, ReadFor, Sound, Tuning, Way, Whose},
    store,
};
use std::{ops::ControlFlow, path::PathBuf, sync::Arc};
use vc_dsp::resample::convert;
use vc_voice::{Kind, PitchRange, Presents, Provenance, Traits, Voice, VoiceId, VoiceInfo};

const RECENTS: usize = 12;
/// Speech a clone needs at least, and what more of it no longer improves, seconds.
const LEAST: f32 = 5.0;
const MOST: f32 = 30.0;
/// The recordings and the person who agreed must have about the same pitch, semitones.
const SAME_PERSON: f32 = 5.0;

/// Voices of a blend with their weights.
type Weighted = Vec<(Arc<Voice>, f32)>;

/// The part of a clone in progress that nobody needs to see.
pub(super) struct CloneRun {
    /// Jobs of a clone that was cancelled must not reach the next one.
    id: u64,
    /// Speech for the voice at [`RATE`]. The consent comes first.
    audio: Vec<f32>,
    consent: Vec<f32>,
    pitch: Option<PitchRange>,
    phrase: String,
    /// The voice is being made. A number of its own, because it can be stopped and made again.
    making: Option<(u64, Job)>,
}

impl CloneRun {
    /// Computes for up to a minute, so nobody should forget to stop it.
    pub fn stop(&mut self) {
        self.making.take().into_iter().for_each(|(_, job)| job.cancel());
    }
}

impl App {
    // ---- library ----------------------------------------------------------------------------------

    pub(super) fn voice(&self, id: &VoiceId) -> Option<Arc<Voice>> {
        self.state.library.voices.iter().chain(&self.draft.1).find(|v| v.info.id == *id).cloned()
    }

    fn own_voices(&self) -> PathBuf {
        self.cfg.data.join("voices")
    }

    pub(super) fn load_library(&mut self) {
        let mut all = self.cfg.studio.voices().to_vec();
        for entry in std::fs::read_dir(self.own_voices()).into_iter().flatten().flatten() {
            let folder = file_name(&entry.path());
            // A voice is deleted with its folder, so it must not name another one.
            let own = |v: &Voice| *v.info.id.0 == *folder && library::is_own(v) && pitch::sane(&v.info.pitch) && all.iter().all(|o| o.info.id != v.info.id);
            match store::load_json::<Voice>(&entry.path().join("voice.json")) {
                Ok(v) if own(&v) => all.push(Arc::new(v)),
                Ok(_) => self.raise(Problem::Unusable { name: folder, why: "It is not a voice made in this app.".into() }),
                Err(e) => self.raise(Problem::Unusable { name: folder, why: e.to_string() }),
            }
        }
        self.state.library.best = self.cfg.studio.best().into_iter().filter(|b| all.iter().any(|v| v.info.id == b.voice)).collect::<Vec<_>>().into();
        self.state.library.voices = all.into();
        self.refresh_library();
    }

    pub(super) fn refresh_library(&mut self) {
        let l = &mut self.state.library;
        let me = Personal { pitch: self.state.own_pitch, favourites: &l.favourites, recents: &l.recents };
        let shown = l.query.run(&l.voices, &me);
        let mut starters = library::nearest(&l.voices, &me, &l.best.iter().map(|b| b.voice.clone()).collect::<Vec<_>>());
        if starters.is_empty() {
            starters = library::starters(&l.voices, &me, 6)
        }
        if *l.shown != *shown {
            l.shown = shown.into();
        }
        let cast: Vec<_> = self.state.characters.iter().map(|c| library::cast(&l.voices, c.range, &me)).collect();
        if *l.starters != *starters {
            l.starters = starters.into();
        }
        if self.state.characters.iter().zip(&cast).any(|(c, v)| c.voice != *v) {
            self.state.characters.edit(|l| l.iter_mut().zip(cast).for_each(|(c, v)| c.voice = v));
        }
    }

    pub(super) fn favourite(&mut self, v: VoiceId, on: bool) {
        self.state.library.favourites.edit(|l| {
            l.retain(|x| *x != v);
            if on {
                l.push(v);
            }
        });
        self.refresh_library();
    }

    // ---- the current sound ------------------------------------------------------------------------

    /// `by_user`: counts as recently used and may be commented on.
    pub(super) fn choose(&mut self, id: VoiceId, by_user: bool) {
        if self.voice(&id).is_none() {
            return;
        }
        self.retry_voice();
        self.notices.clear(|p| matches!(p, Problem::VoiceFailed { .. } | Problem::FarPitch { .. }));
        self.set_sound(id.clone());
        if by_user {
            // The best voices were chosen because they work for everybody: a warning would be wrong.
            let best = self.state.library.best.iter().any(|b| b.voice == id);
            self.state.library.recents.edit(|l| {
                l.retain(|x| *x != id);
                l.insert(0, id);
                l.truncate(RECENTS);
            });
            if let Some(s) = self.state.shift.filter(|s| s.far && !best) {
                self.raise(Problem::FarPitch { semitones: s.auto });
            }
        }
        self.refresh_library();
    }

    pub(super) fn set_sound(&mut self, voice: VoiceId) {
        let tuning = self.tunings.get(&voice).cloned().unwrap_or_default();
        self.state.sound = Some(Sound { voice, tuning });
        self.show_shift();
    }

    pub(super) fn tune(&mut self, f: impl FnOnce(&mut Tuning)) {
        let Some(s) = &mut self.state.sound else { return };
        f(&mut s.tuning);
        s.tuning = s.tuning.clone().sane();
        if s.tuning == Tuning::default() {
            self.tunings.remove(&s.voice);
        } else {
            self.tunings.insert(s.voice.clone(), s.tuning.clone());
        }
        self.show_shift();
    }

    pub(super) fn use_character(&mut self, id: &str) {
        let Some(c) = self.state.characters.iter().find(|c| c.id == id).cloned() else { return };
        if let Some(v) = c.voice {
            self.choose(v, true);
            self.tune(|t| t.character = Some(Character { id: c.id, amount: c.amount }));
        }
    }

    pub(super) fn save_preset(&mut self, name: String) {
        let Some(sound) = self.state.sound.clone() else { return };
        let id = self.state.presets.iter().map(|p| p.id).max().unwrap_or(0) + 1;
        self.state.presets.edit(|l| l.push(Preset { id, name, sound }));
    }

    pub(super) fn use_preset(&mut self, id: u32) {
        let Some(sound) = self.state.presets.iter().find(|p| p.id == id).map(|p| p.sound.clone()) else { return };
        if self.voice(&sound.voice).is_none() {
            return self.raise(Problem::CannotDo("The voice of this preset is no longer there".into()));
        }
        self.choose(sound.voice.clone(), true);
        self.tune(|t| *t = sound.tuning);
    }

    // ---- voices the user made ---------------------------------------------------------------------

    fn new_id(kind: &str) -> VoiceId {
        VoiceId(format!("{kind}-{:016x}", store::random()).into())
    }

    /// Stores a finished voice and shows it.
    fn keep_voice(&mut self, v: Voice, consent: Option<Vec<f32>>) {
        let folder = self.own_voices().join(&*v.info.id.0);
        let v = Arc::new(v);
        let copy = v.clone();
        self.store(
            "store voice",
            move |_| {
                std::fs::create_dir_all(&folder)?;
                if let Some(x) = consent {
                    codec::write(&folder.join("consent.wav"), &x, codec::Format::Wav, false)?;
                }
                Ok(store::save_json(&folder.join("voice.json"), &*copy)?)
            },
            |app, r| app.saved_or(r.err()),
        );
        self.state.library.voices.edit(|l| l.push(v));
        self.refresh_library();
    }

    /// The voices of a blend with their weights, and what is known about the result.
    fn mix(&mut self, parts: Vec<(VoiceId, f32)>, name: String, kind: &str) -> Option<(Weighted, VoiceInfo)> {
        let parts: Weighted = parts.into_iter().filter(|p| p.1 > 0.0).filter_map(|(id, w)| Some((self.voice(&id)?, w))).collect();
        let sum: f32 = parts.iter().map(|p| p.1).sum();
        if parts.len() < 2 || !sum.is_finite() {
            self.raise(Problem::CannotDo("Pick at least two voices to blend".into()));
            return None;
        }
        // Pitch is heard in octaves, so it blends there.
        let mix = |f: fn(PitchRange) -> f32| parts.iter().map(|(v, w)| f(v.info.pitch).log2() * w / sum).sum::<f32>().exp2();
        let mean = |f: fn(Traits) -> f32| parts.iter().map(|(v, w)| f(v.info.traits) * w / sum).sum::<f32>();
        let names: Vec<&str> = parts.iter().map(|p| p.0.info.name.as_str()).collect();
        // "Ada", "Ada and Bo", "Ada, Bo and Cleo".
        let names = names.split_last().map_or(String::new(), |(last, rest)| if rest.is_empty() { (*last).into() } else { format!("{} and {last}", rest.join(", ")) });
        let main = parts.iter().max_by(|a, b| a.1.total_cmp(&b.1)).map(|p| &p.0.info);
        let same = parts.iter().all(|p| Some(p.0.info.presents) == main.map(|m| m.presents));
        let every = |f: fn(&Provenance) -> &str| {
            let mut all: Vec<&str> = Vec::new();
            for text in parts.iter().map(|p| f(&p.0.info.provenance).trim_end_matches('.')) {
                if !text.is_empty() && !all.contains(&text) {
                    all.push(text)
                }
            }
            all.join("; ")
        };
        let info = VoiceInfo {
            id: Self::new_id(kind), name, tagline: "Your blend".into(), about: format!("A blend of {names}."),
            presents: main.filter(|_| same).map_or(Presents::Between, |m| m.presents), accent: main.map_or(String::new(), |m| m.accent.clone()), kind: Kind::Blended,
            pitch: PitchRange { low: mix(|p| p.low), median: mix(|p| p.median), high: mix(|p| p.high) },
            traits: Traits { breath: mean(|t| t.breath), grit: mean(|t| t.grit), brightness: mean(|t| t.brightness) },
            provenance: Provenance { source: every(|p| &p.source), license: every(|p| &p.license), attribution: every(|p| &p.attribution), consent: every(|p| &p.consent) },
        };
        Some((parts, info))
    }

    /// Converts the first take to a blend that is in no list, and plays it from where the last one is.
    pub(super) fn try_blend(&mut self, parts: Vec<(VoiceId, f32)>) {
        self.draft.0 += 1;
        if parts.is_empty() {
            self.draft.1 = None;
            return self.forget_drafts();
        }
        let Some((parts, info)) = self.mix(parts, String::new(), library::DRAFT) else { return };
        let (studio, number) = (self.cfg.studio.clone(), self.draft.0);
        self.spawn("try blend", move |_| Ok(studio.blend(&parts, info)?), move |app, r| {
            // Only the newest one counts.
            if app.draft.0 != number {
                return;
            }
            match r {
                Ok(v) => {
                    let id = v.info.id.clone();
                    app.cancel_drafts();
                    app.draft.1 = Some(Arc::new(v));
                    app.preview(id, Way::AsLive);
                }
                Err(e) => app.raise(Problem::CannotDo(format!("These voices cannot be blended: {e}"))),
            }
        });
    }

    pub(super) fn blend(&mut self, parts: Vec<(VoiceId, f32)>, name: String) {
        let Some((parts, info)) = self.mix(parts, name, "blend") else { return };
        let studio = self.cfg.studio.clone();
        self.spawn("blend", move |_| Ok(studio.blend(&parts, info)?), |app, r| match r {
            Ok(v) => app.keep_voice(v, None),
            Err(e) => app.raise(Problem::CannotDo(format!("These voices cannot be blended: {e}"))),
        });
    }

    pub(super) fn rename_voice(&mut self, id: VoiceId, name: String) {
        let Some(old) = self.voice(&id).filter(|v| library::is_own(v)) else { return };
        let mut new = (*old).clone();
        new.info.name = name;
        self.state.library.voices.edit(|l| l.retain(|v| v.info.id != id));
        self.keep_voice(new, None);
    }

    pub(super) fn delete_voice(&mut self, id: VoiceId) {
        if !self.voice(&id).is_some_and(|v| library::is_own(&v)) {
            return;
        }
        self.state.library.voices.edit(|l| l.retain(|v| v.info.id != id));
        self.state.library.favourites.edit(|l| l.retain(|v| *v != id));
        self.state.library.recents.edit(|l| l.retain(|v| *v != id));
        self.tunings.remove(&id);
        self.refresh_library();
        if self.state.sound.as_ref().is_some_and(|s| s.voice == id) {
            // Nobody should fall silent because of housekeeping: the best match takes over.
            let me = Personal { pitch: self.state.own_pitch, favourites: &[], recents: &[] };
            let near = Query { sort: Sort::BestMatch, ..Default::default() }.run(&self.state.library.voices, &me);
            match near.into_iter().next() {
                Some(v) => self.choose(v, false),
                None => self.state.sound = None,
            }
        }
        let folder = self.own_voices().join(&*id.0);
        self.store("delete voice", move |_| Ok(std::fs::remove_dir_all(folder)?), |app, r| app.saved_or(r.err()));
    }

    // ---- cloning ----------------------------------------------------------------------------------

    pub(super) fn clone_start(&mut self, name: String, whose: Whose) {
        let phrase = phrases::consent();
        self.clone_cancel();
        self.clone = Some(CloneRun { id: store::random(), audio: Vec::new(), consent: Vec::new(), pitch: None, phrase: phrase.clone(), making: None });
        self.state.cloning = Some(Cloning { name, whose, stage: CloneStage::Consent { phrase: phrase.clone() }, speech: 0.0, needed: LEAST, made: 0.0 });
        self.start_reading(ReadFor::Consent, phrase);
    }

    pub(super) fn clone_cancel(&mut self) {
        self.clone.iter_mut().for_each(CloneRun::stop);
        self.clone = None;
        self.state.cloning = None;
        if self.state.reading.as_ref().is_some_and(|r| r.purpose != ReadFor::Welcome) {
            self.stop_reading();
        }
    }

    /// The voice is not made, but everything that was read is still there.
    pub(super) fn clone_stop(&mut self) {
        if self.making() {
            self.clone.iter_mut().for_each(CloneRun::stop);
            self.stage(CloneStage::Samples);
        }
    }

    pub(super) fn step_clone(&mut self) {
        let done = self.clone.as_ref().and_then(|c| c.making.as_ref()).map(|(_, job)| job.progress());
        if let (Some(p), Some(c)) = (done, &mut self.state.cloning) {
            c.made = p;
        }
    }

    fn making(&self) -> bool {
        self.state.cloning.as_ref().is_some_and(|c| c.stage == CloneStage::Making)
    }

    pub(super) fn clone_more(&mut self) {
        if self.making() {
            return;
        }
        match &self.clone {
            // A refused phrase is read again, with new words.
            Some(c) if c.consent.is_empty() => {
                let Some(s) = self.state.cloning.as_ref() else { return };
                self.clone_start(s.name.clone(), s.whose);
            }
            Some(c) => {
                let n = (c.audio.len() / RATE as usize) / 5;
                self.start_reading(ReadFor::Clone, phrases::line(n).into());
            }
            None => {}
        }
    }

    fn stage(&mut self, s: CloneStage) {
        if let Some(c) = &mut self.state.cloning {
            c.stage = s;
        }
    }

    /// A line was read for a clone.
    pub(super) fn clone_heard(&mut self, purpose: ReadFor, line: &str, audio: Vec<f32>, report: Report) {
        let expected = phrases::seconds(line);
        // Without speech recognition this is what can be checked: somebody spoke, live, for as long
        // as this sentence takes.
        let plausible = (0.45 * expected..2.5 * expected).contains(&report.speech_seconds);
        let usable = !matches!(report.hint, Hint::Dead | Hint::Waiting | Hint::Clipping | Hint::Noisy);
        let Some(run) = &mut self.clone else { return };
        if !plausible || !usable {
            let why = if usable { "Read the whole sentence aloud, at a normal pace." } else { "The recording is not clear enough. Try again in a quieter place." };
            return self.stage(CloneStage::Refused(why.into()));
        }
        if purpose == ReadFor::Consent {
            run.pitch = pitch::of(&audio);
            if run.pitch.is_none() {
                // Other recordings could not be compared with it.
                return self.stage(CloneStage::Refused("Read the sentence in your normal voice, not in a whisper.".into()));
            }
            run.consent.clone_from(&audio);
        }
        self.clone_add(audio);
    }

    fn clone_add(&mut self, audio: Vec<f32>) {
        if self.making() {
            return;
        }
        let Some(run) = &mut self.clone else { return };
        run.audio.extend(audio);
        run.audio.truncate((MOST * RATE as f32) as usize);
        let speech = run.audio.len() as f32 / RATE as f32;
        if let Some(c) = &mut self.state.cloning {
            (c.speech, c.stage) = ((speech * 10.0).round() / 10.0, CloneStage::Samples);
        }
    }

    pub(super) fn clone_add_file(&mut self, path: PathBuf) {
        let Some(id) = self.clone.as_ref().filter(|c| !c.consent.is_empty()).map(|c| c.id) else { return };
        let name = file_name(&path);
        let work = move |job: &Job| {
            if codec::is_synthetic(&path)? {
                return Ok(Err("This recording is already a synthetic voice."));
            }
            let a = codec::read(&path, |p| job.go_on(p))?;
            let x = convert(&a.samples, a.rate, RATE);
            let x = x[crate::coach::trim(&x)].to_vec();
            let speaker = pitch::of(&x);
            Ok(Ok((x, speaker)))
        };
        self.spawn("read sample", work, move |app, r| {
            let unusable = |app: &mut App, why: String| app.raise(Problem::Unusable { name, why });
            let (x, speaker) = match r {
                Ok(Ok(x)) => x,
                Ok(Err(why)) => return unusable(app, why.into()),
                Err(JobError::Cancelled) => return,
                Err(e) => return unusable(app, e.to_string()),
            };
            let Some(consent) = app.clone.as_ref().filter(|c| c.id == id).and_then(|c| c.pitch) else { return };
            match speaker {
                None => unusable(app, "It needs at least three seconds of clear speech.".into()),
                Some(b) if (12.0 * (consent.median / b.median).log2()).abs() > SAME_PERSON => {
                    unusable(app, "It sounds like another person than the one who read the phrase.".into());
                }
                Some(_) => app.clone_add(x),
            }
        });
    }

    pub(super) fn clone_finish(&mut self) {
        let (Some(run), Some(c)) = (&self.clone, &self.state.cloning) else { return };
        if run.consent.is_empty() || c.speech < c.needed || c.stage == CloneStage::Making {
            return;
        }
        let whose = match c.whose {
            Whose::Mine => "The user's own voice",
            Whose::TheirsWithConsent => "Someone who agreed in person",
        };
        let (audio, consent) = (run.audio.clone(), run.consent.clone());
        let info = VoiceInfo {
            id: Self::new_id("clone"), name: c.name.clone(), tagline: "Your copy".into(), about: "Made from a recording. Close to it in converted files, and only a little like it live.".into(),
            presents: Presents::Between, accent: String::new(), kind: Kind::Cloned, pitch: PitchRange { low: 100.0, median: 130.0, high: 180.0 },
            traits: Traits { breath: 0.5, grit: 0.5, brightness: 0.5 },
            provenance: Provenance {
                source: whose.into(), license: "Private".into(), attribution: String::new(),
                consent: format!("Read aloud before cloning: \"{}\" The recording is kept beside the voice.", run.phrase),
            },
        };
        self.stage(CloneStage::Making);
        if self.state.reading.as_ref().is_some_and(|r| r.purpose != ReadFor::Welcome) {
            self.stop_reading();
        }
        let (studio, engines, number) = (self.cfg.studio.clone(), self.files.engines.clone(), store::random());
        let work = move |job: &Job| {
            // It needs as much memory as the engine for files, and all of the computer's attention.
            let _turn = engines.turns.wait(true, job).ok_or(JobError::Cancelled)?;
            engines.clear();
            let mut info = info;
            if let Some(p) = pitch::of(&audio) {
                info.pitch = p;
                info.presents = match p.median {
                    m if m < 145.0 => Presents::Masculine,
                    m if m > 175.0 => Presents::Feminine,
                    _ => Presents::Between,
                };
            }
            Ok(studio.clone_voice_while(&audio, RATE, info, &mut |p| if job.go_on(p) { ControlFlow::Continue(()) } else { ControlFlow::Break(()) })?)
        };
        let job = self.spawn("clone", work, move |app, r| {
            // Stopped, or cancelled, and perhaps there is another one by now.
            let Some(run) = app.clone.as_mut().filter(|c| c.making.as_ref().is_some_and(|m| m.0 == number)) else { return };
            run.making = None;
            match r {
                Ok(v) => {
                    app.keep_voice(v, Some(consent));
                    app.clone_cancel();
                }
                Err(e) => app.stage(CloneStage::Refused(e.to_string())),
            }
        });
        if let (Some(run), Some(c)) = (&mut self.clone, &mut self.state.cloning) {
            (run.making, c.made) = (Some((number, job)), 0.0);
        }
    }
}

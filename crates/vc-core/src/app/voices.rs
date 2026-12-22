//! Voices and sounds: choosing, tuning, presets, and voices the user makes.

use super::{App, takes::file_name};
use crate::{
    chain::Character,
    coach::{Hint, Report},
    codec,
    jobs::JobError,
    level::RATE,
    library::{self, Personal, Query, Sort},
    notice::Problem,
    phrases, pitch,
    state::{CloneStage, Cloning, Preset, ReadFor, Sound, Tuning, Whose},
    store,
};
use std::{path::PathBuf, sync::Arc};
use vc_dsp::resample::convert;
use vc_voice::{Kind, PitchRange, Presents, Provenance, Traits, Voice, VoiceId, VoiceInfo};

const RECENTS: usize = 12;
/// Speech a clone needs at least, and what more of it no longer improves, seconds.
const LEAST: f32 = 5.0;
const MOST: f32 = 30.0;
/// The recordings and the person who agreed must have about the same pitch, semitones.
const SAME_PERSON: f32 = 5.0;

/// The part of a clone in progress that nobody needs to see.
pub(super) struct CloneRun {
    /// Speech for the voice at [`RATE`]. The consent comes first.
    audio: Vec<f32>,
    consent: Vec<f32>,
    pitch: Option<PitchRange>,
    phrase: String,
}

impl App {
    // ---- library ----------------------------------------------------------------------------------

    pub(super) fn voice(&self, id: &VoiceId) -> Option<Arc<Voice>> {
        self.state.library.voices.iter().find(|v| v.info.id == *id).cloned()
    }

    fn own_voices(&self) -> PathBuf {
        self.cfg.data.join("voices")
    }

    pub(super) fn load_library(&mut self) {
        let mut all = self.cfg.studio.voices().to_vec();
        for entry in std::fs::read_dir(self.own_voices()).into_iter().flatten().flatten() {
            let path = entry.path().join("voice.json");
            match store::load_json::<Voice>(&path) {
                Ok(v) => all.push(Arc::new(v)),
                Err(e) => self.raise(Problem::Unusable { name: file_name(&entry.path()), why: e.to_string() }),
            }
        }
        self.state.library.voices = all.into();
        self.refresh_library();
    }

    pub(super) fn refresh_library(&mut self) {
        let l = &mut self.state.library;
        let me = Personal { pitch: self.state.own_pitch, favourites: &l.favourites, recents: &l.recents };
        let (shown, starters) = (l.query.run(&l.voices, &me), library::starters(&l.voices, &me, 6));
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
            self.state.library.recents.edit(|l| {
                l.retain(|x| *x != id);
                l.insert(0, id);
                l.truncate(RECENTS);
            });
            if let Some(s) = self.state.shift.filter(|s| s.far) {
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
        if let Some(Character { amount, .. }) = &mut s.tuning.character {
            *amount = amount.clamp(0.0, 1.0);
        }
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
        self.spawn(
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

    pub(super) fn blend(&mut self, parts: Vec<(VoiceId, f32)>, name: String) {
        let parts: Vec<(Arc<Voice>, f32)> = parts.into_iter().filter(|p| p.1 > 0.0).filter_map(|(id, w)| Some((self.voice(&id)?, w))).collect();
        let sum: f32 = parts.iter().map(|p| p.1).sum();
        if parts.len() < 2 || !sum.is_finite() {
            return self.raise(Problem::CannotDo("Pick at least two voices to blend".into()));
        }
        // Pitch is heard in octaves, so it blends there.
        let mix = |f: fn(PitchRange) -> f32| parts.iter().map(|(v, w)| f(v.info.pitch).log2() * w / sum).sum::<f32>().exp2();
        let mean = |f: fn(Traits) -> f32| parts.iter().map(|(v, w)| f(v.info.traits) * w / sum).sum::<f32>();
        let names: Vec<&str> = parts.iter().map(|p| p.0.info.name.as_str()).collect();
        let main = parts.iter().max_by(|a, b| a.1.total_cmp(&b.1)).map(|p| &p.0.info);
        let same = parts.iter().all(|p| Some(p.0.info.presents) == main.map(|m| m.presents));
        let every = |f: fn(&Provenance) -> &str| {
            let mut all: Vec<&str> = parts.iter().map(|p| f(&p.0.info.provenance)).filter(|s| !s.is_empty()).collect();
            all.dedup();
            all.join("; ")
        };
        let info = VoiceInfo {
            id: Self::new_id("blend"), name, tagline: "Your blend".into(), about: format!("A blend of {}.", names.join(" and ")),
            presents: main.filter(|_| same).map_or(Presents::Between, |m| m.presents), accent: main.map_or(String::new(), |m| m.accent.clone()), kind: Kind::Blended,
            pitch: PitchRange { low: mix(|p| p.low), median: mix(|p| p.median), high: mix(|p| p.high) },
            traits: Traits { breath: mean(|t| t.breath), grit: mean(|t| t.grit), brightness: mean(|t| t.brightness) },
            provenance: Provenance { source: every(|p| &p.source), license: every(|p| &p.license), attribution: every(|p| &p.attribution), consent: every(|p| &p.consent) },
        };
        let studio = self.cfg.studio.clone();
        self.spawn("blend", move |_| Ok(studio.blend(&parts, info)?), |app, r| match r {
            Ok(v) => app.keep_voice(v, None),
            Err(e) => app.raise(Problem::CannotDo(format!("These voices cannot be blended: {e}"))),
        });
    }

    fn is_own(v: &Voice) -> bool {
        matches!(v.info.kind, Kind::Cloned | Kind::Blended)
    }

    pub(super) fn rename_voice(&mut self, id: VoiceId, name: String) {
        let Some(old) = self.voice(&id).filter(|v| Self::is_own(v)) else { return };
        let mut new = (*old).clone();
        new.info.name = name;
        self.state.library.voices.edit(|l| l.retain(|v| v.info.id != id));
        self.keep_voice(new, None);
    }

    pub(super) fn delete_voice(&mut self, id: VoiceId) {
        if !self.voice(&id).is_some_and(|v| Self::is_own(&v)) {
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
        self.spawn("delete voice", move |_| Ok(std::fs::remove_dir_all(folder)?), |app, r| app.saved_or(r.err()));
    }

    // ---- cloning ----------------------------------------------------------------------------------

    pub(super) fn clone_start(&mut self, name: String, whose: Whose) {
        let phrase = phrases::consent();
        self.clone = Some(CloneRun { audio: Vec::new(), consent: Vec::new(), pitch: None, phrase: phrase.clone() });
        self.state.cloning = Some(Cloning { name, whose, stage: CloneStage::Consent { phrase: phrase.clone() }, speech: 0.0, needed: LEAST });
        self.start_reading(ReadFor::Consent, phrase);
    }

    pub(super) fn clone_cancel(&mut self) {
        self.clone = None;
        self.state.cloning = None;
        if self.state.reading.as_ref().is_some_and(|r| r.purpose != ReadFor::Welcome) {
            self.stop_reading();
        }
    }

    fn agreed(&self) -> bool {
        self.clone.as_ref().is_some_and(|c| !c.consent.is_empty())
    }

    pub(super) fn clone_more(&mut self) {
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
            run.consent.clone_from(&audio);
            run.pitch = pitch::of(&audio);
        }
        self.clone_add(audio);
    }

    fn clone_add(&mut self, audio: Vec<f32>) {
        let Some(run) = &mut self.clone else { return };
        run.audio.extend(audio);
        run.audio.truncate((MOST * RATE as f32) as usize);
        let speech = run.audio.len() as f32 / RATE as f32;
        if let Some(c) = &mut self.state.cloning {
            (c.speech, c.stage) = ((speech * 10.0).round() / 10.0, CloneStage::Samples);
        }
    }

    pub(super) fn clone_add_file(&mut self, path: PathBuf) {
        if !self.agreed() {
            return;
        }
        let name = file_name(&path);
        let work = move |job: &crate::jobs::Job| {
            if codec::is_synthetic(&path)? {
                return Ok(Err("This recording is already a synthetic voice."));
            }
            let a = codec::read(&path, |p| job.go_on(p))?;
            let x = convert(&a.samples, a.rate, RATE);
            Ok(Ok(x[crate::coach::trim(&x)].to_vec()))
        };
        self.spawn("read sample", work, move |app, r| {
            let unusable = |app: &mut App, why: String| app.raise(Problem::Unusable { name, why });
            let x = match r {
                Ok(Ok(x)) => x,
                Ok(Err(why)) => return unusable(app, why.into()),
                Err(JobError::Cancelled) => return,
                Err(e) => return unusable(app, e.to_string()),
            };
            let Some(consent) = app.clone.as_ref().map(|c| c.pitch) else { return };
            match (consent, pitch::of(&x)) {
                (_, None) => unusable(app, "It needs at least three seconds of clear speech.".into()),
                (Some(a), Some(b)) if (12.0 * (a.median / b.median).log2()).abs() > SAME_PERSON => {
                    unusable(app, "It sounds like another person than the one who read the phrase.".into());
                }
                _ => app.clone_add(x),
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
            id: Self::new_id("clone"), name: c.name.clone(), tagline: "Your clone".into(), about: "Made on this computer from a recording.".into(),
            presents: Presents::Between, accent: String::new(), kind: Kind::Cloned, pitch: PitchRange { low: 100.0, median: 130.0, high: 180.0 },
            traits: Traits { breath: 0.5, grit: 0.5, brightness: 0.5 },
            provenance: Provenance {
                source: whose.into(), license: "Private".into(), attribution: String::new(),
                consent: format!("Read aloud before cloning: \"{}\" The recording is kept beside the voice.", run.phrase),
            },
        };
        self.stage(CloneStage::Making);
        let studio = self.cfg.studio.clone();
        let work = move |_: &crate::jobs::Job| {
            let mut info = info;
            if let Some(p) = pitch::of(&audio) {
                info.pitch = p;
                info.presents = match p.median {
                    m if m < 145.0 => Presents::Masculine,
                    m if m > 175.0 => Presents::Feminine,
                    _ => Presents::Between,
                };
            }
            Ok(studio.clone_voice(&audio, RATE, info)?)
        };
        self.spawn("clone", work, move |app, r| {
            if app.clone.is_none() {
                return;
            }
            match r {
                Ok(v) => {
                    app.keep_voice(v, Some(consent));
                    app.clone_cancel();
                }
                Err(e) => app.stage(CloneStage::Refused(e.to_string())),
            }
        });
    }
}

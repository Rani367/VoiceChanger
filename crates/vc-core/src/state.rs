//! What the user interface shows. The core publishes a new immutable [`State`] whenever something
//! changed; numbers that move all the time are in [`crate::Meters`].

use crate::{
    chain::{Character, Cleanup, Shape},
    codec::Format,
    coach::{Hint, Report},
    keys::Hotkeys,
    library::Query,
    notice::Notice,
};
use serde::{Deserialize, Serialize};
use std::{ops::Deref, path::PathBuf, sync::Arc};
use vc_audio::Transport;
use vc_voice::{Best, PitchRange, Quality, Voice, VoiceId};

/// A list that costs nothing to copy or compare: two lists are equal when they are the same one.
pub struct List<T>(Arc<[T]>);

impl<T> Deref for List<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.0
    }
}
impl<T> Clone for List<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl<T> PartialEq for List<T> {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl<T> Default for List<T> {
    fn default() -> Self {
        Self(Arc::new([]))
    }
}
impl<T: std::fmt::Debug> std::fmt::Debug for List<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}
impl<T> From<Vec<T>> for List<T> {
    fn from(v: Vec<T>) -> Self {
        Self(v.into())
    }
}
impl<T: Clone> List<T> {
    /// Changes a copy, then becomes that copy.
    pub(crate) fn edit<R>(&mut self, f: impl FnOnce(&mut Vec<T>) -> R) -> R {
        let mut v = self.0.to_vec();
        let r = f(&mut v);
        self.0 = v.into();
        r
    }
}

/// Everything that decides how the user sounds. Presets, takes and file jobs carry one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sound {
    pub voice: VoiceId,
    #[serde(default)]
    pub tuning: Tuning,
}

/// How a recording gets its new voice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Way {
    /// [`vc_voice::Studio::file`]: sounds most like a real person, at the voice's own pitch.
    #[default]
    Natural,
    /// [`vc_voice::Studio::file_as_live`]: what others hear live, without the hurry.
    AsLive,
}

/// Adjustments to a voice, remembered for every voice separately.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tuning {
    /// Semitones on top of the automatic match. "Lower / Higher" for the user.
    pub offset: f32,
    /// -1 flat to 1 lively.
    pub expression: f32,
    pub shape: Shape,
    pub character: Option<Character>,
}

/// `x` within its limits. Sliders and files can produce anything, and one value that is not a number
/// would silence every filter behind it for good.
fn within(x: f32, low: f32, high: f32, otherwise: f32) -> f32 {
    if x.is_nan() { otherwise } else { x.clamp(low, high) }
}

impl Tuning {
    pub fn sane(mut self) -> Self {
        let s = self.shape;
        self.offset = within(self.offset, -24.0, 24.0, 0.0);
        self.expression = within(self.expression, -1.0, 1.0, 0.0);
        self.shape = Shape {
            size: within(s.size, -1.0, 1.0, 0.0), breath: within(s.breath, 0.0, 1.0, 0.0), grit: within(s.grit, 0.0, 1.0, 0.0),
            brightness: within(s.brightness, -1.0, 1.0, 0.0),
        };
        if let Some(c) = &mut self.character {
            c.amount = within(c.amount, 0.0, 1.0, 0.0);
        }
        self
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// Grows with every published change.
    pub revision: u64,
    /// The welcome has not been finished yet.
    pub first_run: bool,
    pub live: Live,
    /// Microphone, voice, output: what the status strip shows.
    pub strip: [Light; 3],
    /// Chosen by the user. [`Live::voice`] is what is heard.
    pub sound: Option<Sound>,
    /// How far the user's pitch is moved for that sound.
    pub shift: Option<Shift>,
    /// The user's own pitch, once measured.
    pub own_pitch: Option<PitchRange>,
    pub quality: QualityChoice,
    pub cleanup: Cleanup,
    pub devices: Devices,
    pub setup: MicSetup,
    pub library: Library,
    /// Character effects by name, for [`Tuning::character`].
    pub characters: List<crate::chain::CharacterInfo>,
    pub presets: List<Preset>,
    pub reading: Option<Reading>,
    /// Length of the running recording, whole seconds.
    pub recording: Option<u32>,
    /// Files on their way into the list of takes.
    pub opening: u32,
    /// The microphone is open because the user looks at its level.
    pub checking: bool,
    /// Newest first.
    pub takes: List<Arc<Take>>,
    pub player: Player,
    pub files: List<FileItem>,
    /// Where converted files and exports go, and as what.
    pub export: Export,
    /// How takes and files are converted from now on.
    pub way: Way,
    pub size: Size,
    pub board: Board,
    pub cloning: Option<Cloning>,
    pub hotkeys: Arc<Hotkeys>,
    /// Most urgent first.
    pub notices: List<Notice>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Light {
    /// Not in use.
    #[default]
    Dark,
    Green,
    Amber,
    Red,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Live {
    pub on: bool,
    /// The voice in the audio path now.
    pub voice: Option<VoiceId>,
    /// Being prepared in the background; [`Live::voice`] keeps speaking until it is ready.
    pub loading: Option<VoiceId>,
    /// Why others hear nothing although the power is on.
    pub silent: Option<Silent>,
    pub muted: bool,
    /// Others hear the user's real voice. Show this unmistakably.
    pub as_me: bool,
    /// The headphones play the original for comparison. Others still hear the voice.
    pub comparing: bool,
    pub hear: Hear,
    /// Mouth to virtual microphone, without the receiving app's own delay.
    pub delay_ms: Option<u32>,
    /// Mouth to headphones.
    pub hear_ms: Option<u32>,
    /// Computing time in percent of real time.
    pub load: u32,
    /// Block sizes above the usual one, after the computer could not keep up.
    pub step: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Silent {
    Starting,
    NoVoice,
    NoMicrophone,
    /// The microphone delivers digital silence.
    DeadMicrophone,
    Muted,
    /// Nothing carries the voice to other apps yet.
    NoVirtualMic,
    Fault,
}

/// "Hear myself".
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Hear {
    #[default]
    Off,
    /// Wanted, not audible yet: the delay is being measured.
    Checking,
    On,
    /// Audible, but late enough to disturb some people while they speak.
    Late,
    Blocked(Blocked),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Blocked {
    /// These would feed back into the microphone.
    Speakers(String),
    NoDevice,
    /// Feedback was heard and cut off.
    Howl,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shift {
    /// Automatic match, semitones.
    pub auto: f32,
    pub total: f32,
    /// So far that it will sound less natural.
    pub far: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct QualityChoice {
    pub now: Quality,
    /// Chosen by measuring this computer.
    pub automatic: bool,
    /// That is going on now.
    pub measuring: bool,
    /// It was tried and gave no answer. Otherwise no `loads` mean that it waits for a quiet moment.
    pub failed: bool,
    /// Computing time in percent of real time, by quality (Fastest, Balanced, Best), once measured.
    pub loads: Option<[u32; 3]>,
    /// What became of the last [`crate::Command::MeasureAgain`].
    pub again: Option<Again>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Again {
    /// It begins, or begins anew, as soon as nobody speaks or waits for something.
    Waiting,
    /// There is a new answer. Whether it leads to another quality.
    Done { other: bool },
    /// There is none, and the old one stays.
    Failed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[derive(Default)]
pub enum Choice {
    /// Follow the system's default device.
    #[default]
    System,
    /// Remembered with its name, so it can be mentioned while unplugged.
    Device { uid: String, name: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub uid: String,
    pub name: String,
    pub transport: Transport,
    /// For outputs: only the user hears it.
    pub private: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Devices {
    pub inputs: List<Device>,
    pub outputs: List<Device>,
    pub microphone: Choice,
    pub headphones: Choice,
    /// Names of the devices in use.
    pub microphone_now: Option<String>,
    pub headphones_now: Option<String>,
}

/// The virtual microphone, from "never heard of it" to "Discord is listening".
#[derive(Clone, Debug, Default, PartialEq)]
pub enum MicSetup {
    /// Nothing installed.
    #[default]
    Missing,
    /// Not ours, but another cable is installed that could carry the voice.
    Other { name: String, uid: String },
    Installing,
    /// The user closed the password prompt.
    Cancelled,
    Failed(String),
    /// Installed, but the system does not show it: restart its audio service, or it was blocked.
    NotLoaded,
    NeedsRestart,
    /// Works, but this app brings a newer one.
    Outdated { name: String },
    Ready {
        /// What to pick in other apps.
        name: String,
        /// Whether another app listens to it now. `None` where the system does not tell.
        heard: Option<bool>,
    },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Library {
    pub voices: List<Arc<Voice>>,
    /// Result of `query`, in order.
    pub shown: List<VoiceId>,
    pub query: Query,
    pub favourites: List<VoiceId>,
    /// Newest first.
    pub recents: List<VoiceId>,
    /// The best voice of a few kinds. Empty if nobody has chosen any: then there is only the whole library.
    pub best: List<Best>,
    /// The user has opened the whole library instead of the best voices and their own.
    pub all: bool,
    /// Voices for the first listening, the closest to the user first: the best ones, or six others.
    pub starters: List<VoiceId>,
    /// The take that previews play. `None`: there is nothing to hear yet.
    pub sample: Option<TakeId>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub id: u32,
    pub name: String,
    pub sound: Sound,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadFor {
    /// The first take, which also measures the user's pitch.
    Welcome,
    Consent,
    /// More speech for a clone.
    Clone,
}

/// A guided recording in progress.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub purpose: ReadFor,
    pub line: String,
    /// 0..1 in steps of a hundredth: light up the words up to here.
    pub progress: f32,
    pub hint: Hint,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TakeId(pub String);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Take {
    #[serde(skip, default = "no_id")]
    pub id: TakeId,
    pub name: String,
    /// Seconds since 1970, UTC.
    pub created: u64,
    pub seconds: f32,
    pub pitch: Option<PitchRange>,
    /// Peaks of the original, for drawing.
    pub overview: Arc<[f32]>,
    /// Sounds were played during the recording and are stored beside it.
    #[serde(default)]
    pub sounds: bool,
    /// How well the guided recording went.
    #[serde(skip)]
    pub report: Option<Report>,
    pub versions: Vec<Version>,
    /// The part that is played and exported, 0..1. `None`: all of it.
    #[serde(default)]
    pub trim: Option<[f32; 2]>,
}

impl Take {
    /// Seconds that are left after trimming.
    pub fn length(&self) -> f32 {
        self.trim.map_or(self.seconds, |[a, b]| (b - a) * self.seconds)
    }
}

/// A part of a recording that can be used. `None` for all of it, and for what makes no sense.
pub fn sane_trim(t: Option<[f32; 2]>) -> Option<[f32; 2]> {
    let [a, b] = t?.map(|x| within(x, 0.0, 1.0, 0.0));
    (b - a >= 0.002 && b - a < 0.9999).then_some([a, b])
}

fn no_id() -> TakeId {
    TakeId(String::new())
}

/// A take in some voice.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Version {
    pub sound: Sound,
    /// File name inside the take's folder.
    pub file: String,
    /// Converted while recording, not afterwards at best quality.
    #[serde(default)]
    pub live: bool,
    /// How it was converted afterwards.
    #[serde(default)]
    pub way: Way,
    #[serde(skip, default = "ready")]
    pub progress: Progress,
}

fn ready() -> Progress {
    Progress::Done
}

#[derive(Clone, Debug, PartialEq)]
pub enum Progress {
    Waiting,
    /// 0..1 in steps of a hundredth.
    Working(f32),
    Done,
    Failed(String),
}

/// Which side of a take is heard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Side {
    #[default]
    Original,
    /// Index into [`Take::versions`].
    Version(usize),
}

/// Plays takes to the user. Sides are aligned and equally loud, and switching keeps the position.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Player {
    pub take: Option<TakeId>,
    pub side: Side,
    pub playing: bool,
    pub looping: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FileItem {
    pub id: u32,
    pub source: PathBuf,
    pub sound: Sound,
    pub way: Way,
    pub format: Format,
    pub progress: Progress,
    pub result: Option<PathBuf>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Export {
    /// `None`: the folder "Exports" in the data folder.
    pub folder: Option<PathBuf>,
    pub format: Format,
}

/// How large the interface is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Size {
    #[default]
    Normal,
    Large,
    Larger,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pad {
    pub id: u32,
    pub name: String,
    pub folder: String,
    /// 0..1.
    pub volume: f32,
    pub looped: bool,
    pub seconds: f32,
    #[serde(skip)]
    pub playing: bool,
    /// The sound file is gone or damaged.
    #[serde(skip)]
    pub broken: bool,
    /// Grows with every start, so that a pad that starts over can be told from one that goes on.
    #[serde(skip)]
    pub plays: u32,
    /// Loudness and height of the sound, piece by piece, for drawing: see [`crate::level::contour`].
    #[serde(skip, default = "no_contour")]
    pub contour: Arc<[[f32; 2]]>,
}

fn no_contour() -> Arc<[[f32; 2]]> {
    Arc::new([])
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Board {
    pub pads: List<Pad>,
    pub volumes: Volumes,
    /// A sound goes the way of the voice now, to others. Otherwise only the user hears it.
    pub out: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Volumes {
    /// 0..1, for others and for the user's headphones.
    pub others: f32,
    pub me: f32,
    /// How far the voice steps back while a sound plays, in dB.
    pub duck_db: f32,
}

impl Volumes {
    pub fn sane(self) -> Self {
        let d = Self::default();
        Self { others: within(self.others, 0.0, 1.0, d.others), me: within(self.me, 0.0, 1.0, d.me), duck_db: within(self.duck_db, 0.0, 60.0, d.duck_db) }
    }
}

impl Pad {
    pub fn sane(mut self) -> Self {
        self.volume = within(self.volume, 0.0, 1.0, 1.0);
        self
    }
}

impl Default for Volumes {
    fn default() -> Self {
        Self { others: 0.8, me: 0.5, duck_db: 6.0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Whose {
    Mine,
    /// Someone who agreed and is here to say so.
    TheirsWithConsent,
}

/// Making a voice from a recording.
#[derive(Clone, Debug, PartialEq)]
pub struct Cloning {
    pub name: String,
    pub whose: Whose,
    pub stage: CloneStage,
    /// Usable speech so far, and the least that is needed, in seconds.
    pub speech: f32,
    pub needed: f32,
    /// While it is made: 0..1 in steps of a hundredth. It takes up to a minute.
    pub made: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CloneStage {
    /// Read this phrase aloud. [`State::reading`] shows how it goes.
    Consent { phrase: String },
    /// Consent is there. Add more speech, or finish.
    Samples,
    Making,
    /// The text says why and what to do.
    Refused(String),
}

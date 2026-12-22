//! Everything the user can do. Commands never fail at the call: problems come back as notices.

use crate::{
    chain::{Character, Cleanup, Shape},
    codec::Format,
    keys::{Binding, HotAction},
    library::Query,
    state::{Choice, Export, Side, Sound, TakeId, Volumes, Whose},
};
use std::path::PathBuf;
use vc_voice::{Quality, VoiceId};

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    // ---- live ----
    Power(bool),
    Mute(bool),
    /// `anyway` overrides the guard for speakers and long delays until the device changes.
    HearMyself { on: bool, anyway: bool },
    /// Others hear the real voice while this is on. The only way the real voice ever leaves.
    SpeakAsMe(bool),
    /// The headphones play the original voice, aligned and equally loud. Others keep hearing the voice.
    Compare(bool),
    /// Back to the usual block size after the core had to raise it.
    LessDelay,

    // ---- sound ----
    Choose(VoiceId),
    Offset(f32),
    Expression(f32),
    SetShape(Shape),
    SetCharacter(Option<Character>),
    /// A character with the voice that suits it best.
    UseCharacter(String),
    /// Forgets the adjustments of the current voice.
    ResetTuning,
    /// `None`: measure this computer and decide.
    SetQuality(Option<Quality>),
    SetCleanup(Cleanup),
    SavePreset(String),
    UsePreset(u32),
    RenamePreset(u32, String),
    DeletePreset(u32),

    // ---- library ----
    Search(Query),
    Favourite(VoiceId, bool),
    /// Plays the user's first take in this voice.
    Preview(VoiceId),
    Blend { parts: Vec<(VoiceId, f32)>, name: String },
    RenameVoice(VoiceId, String),
    /// Only voices the user made.
    DeleteVoice(VoiceId),

    // ---- cloning ----
    CloneStart { name: String, whose: Whose },
    /// Reads another line for more speech.
    CloneMore,
    CloneAddFile(PathBuf),
    CloneFinish,
    CloneCancel,

    // ---- first run, takes and player ----
    /// Records the user reading a line, then converts it to the six starter voices.
    ReadLine,
    StopReading,
    FinishFirstRun,
    Record(bool),
    SaveLast30,
    AddTake(PathBuf),
    Revoice(TakeId, Sound),
    CancelVersion(TakeId, usize),
    RenameTake(TakeId, String),
    DeleteTake(TakeId),
    RestoreTake(TakeId),
    ExportTake(TakeId, Side),
    /// Plays a take, or switches the side of the one that plays, at the same position.
    Play(TakeId, Side),
    Pause,
    /// 0..1.
    Seek(f32),
    Loop(bool),

    // ---- files ----
    ConvertFiles(Vec<PathBuf>, Sound, Format),
    CancelFile(u32),
    RetryFile(u32),
    /// Removes an entry from the list, never the file.
    ForgetFile(u32),
    SetExport(Export),

    // ---- soundboard ----
    AddPad(PathBuf),
    /// Plays from the start.
    PlayPad(u32),
    StopPad(u32),
    StopSounds,
    EditPad { id: u32, name: String, folder: String, volume: f32, looped: bool },
    DeletePad(u32),
    SetVolumes(Volumes),

    // ---- devices ----
    Microphone(Choice),
    Headphones(Choice),
    /// The user says that nobody else hears this output, or takes that back.
    Private { uid: String, private: bool },
    /// Sends the voice into this output instead of our own virtual microphone. `None`: back to ours.
    UseCable(Option<String>),
    /// What only the operating system layer of the app knows.
    Tell(Fact),

    // ---- shortcuts ----
    EnableHotkeys(bool),
    Bind(Binding),
    Unbind(HotAction),
    ResetHotkeys,
    /// The system reports a global shortcut.
    Hotkey { action: HotAction, pressed: bool },

    // ---- notices ----
    /// Runs the action of a notice, unless it is a [`crate::Fix::App`].
    Fix(u64),
    Dismiss(u64),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Fact {
    Microphone(Permission),
    /// Version of the installed driver files, if there are any, and of the one this app brings.
    Driver { installed: Option<u32>, bundled: u32 },
    Install(InstallStep),
    /// Whether another app has our virtual microphone open.
    Heard(bool),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Permission {
    /// The app cannot tell, for example on Windows.
    #[default]
    Unknown,
    NotAsked,
    Denied,
    Granted,
}

#[derive(Clone, Debug, PartialEq)]
pub enum InstallStep {
    Started,
    Cancelled,
    Failed(String),
    Finished,
    NeedsRestart,
}

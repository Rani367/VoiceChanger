//! Everything the user can do. Commands never fail at the call: problems come back as notices.

use crate::{
    chain::{Character, Cleanup, Shape},
    codec::Format,
    keys::{Binding, HotAction},
    library::Query,
    state::{Choice, Export, Side, Size, Sound, TakeId, Volumes, Way, Whose},
};
use std::path::PathBuf;
use vc_voice::{Quality, VoiceId};

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    // ---- live ----
    Power(bool),
    /// Tries what failed once more: the microphone, the engine, the system's audio. Switches the power
    /// on only when the failure had switched it off.
    TryAgain,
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
    /// `None`: measure this computer, unless that has been done, and decide.
    SetQuality(Option<Quality>),
    /// Measures this computer again as soon as nobody speaks. Until it has an answer, the old one stays.
    MeasureAgain,
    SetCleanup(Cleanup),
    SavePreset(String),
    UsePreset(u32),
    RenamePreset(u32, String),
    DeletePreset(u32),

    // ---- library ----
    Search(Query),
    /// Opens the whole library, or goes back to the best voices and one's own. Remembered.
    AllVoices(bool),
    Favourite(VoiceId, bool),
    /// Plays the user's first take in this voice.
    Preview(VoiceId),
    /// The same in one of the two ways. [`Command::Preview`] sounds as live, because a voice is chosen for that.
    PreviewAs(VoiceId, Way),
    Blend { parts: Vec<(VoiceId, f32)>, name: String },
    /// Plays the user's first take in a blend that nobody has kept yet. The next one replaces it, going on at
    /// the same place; an empty list forgets it. See [`crate::library::is_draft`].
    TryBlend(Vec<(VoiceId, f32)>),
    RenameVoice(VoiceId, String),
    /// Only voices the user made.
    DeleteVoice(VoiceId),

    // ---- cloning ----
    CloneStart { name: String, whose: Whose },
    /// Reads another line for more speech.
    CloneMore,
    CloneAddFile(PathBuf),
    CloneFinish,
    /// Stops making the voice. What was read stays, so it can be made again.
    CloneStop,
    CloneCancel,

    // ---- first run, takes and player ----
    /// Records the user reading a line, then converts it to the starter voices.
    ReadLine,
    StopReading,
    FinishFirstRun,
    Record(bool),
    SaveLast30,
    AddTake(PathBuf),
    Revoice(TakeId, Sound),
    CancelVersion(TakeId, usize),
    /// Later versions move up by one.
    DeleteVersion(TakeId, usize),
    /// Plays and exports only this part, 0..1 of the whole. The recording itself stays as it is.
    TrimTake(TakeId, Option<[f32; 2]>),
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
    /// For everything that is converted from now on.
    SetWay(Way),

    // ---- soundboard ----
    AddPad(PathBuf),
    /// Plays from the start.
    PlayPad(u32),
    StopPad(u32),
    StopSounds,
    EditPad { id: u32, name: String, folder: String, volume: f32, looped: bool },
    DeletePad(u32),
    /// Brings the pad back that was deleted last.
    RestorePad,
    /// To this place in the list.
    MovePad { id: u32, to: usize },
    SetVolumes(Volumes),

    // ---- devices ----
    Microphone(Choice),
    Headphones(Choice),
    /// Opens the microphone only to look at its level. Ends by itself after a minute.
    CheckMicrophone(bool),
    /// The user says that nobody else hears this output, or takes that back.
    Private { uid: String, private: bool },
    /// Sends the voice into this output instead of our own virtual microphone. `None`: back to ours.
    UseCable(Option<String>),
    /// What only the operating system layer of the app knows.
    Tell(Fact),

    // ---- interface ----
    SetSize(Size),

    // ---- shortcuts ----
    EnableHotkeys(bool),
    Bind(Binding),
    Unbind(HotAction),
    ResetHotkeys,
    /// The system reports a global shortcut.
    Hotkey { action: HotAction, pressed: bool },

    /// Switches everything off. When the app quits, it deletes takes, sounds, voices of one's own and
    /// settings instead of saving them. Exported files stay.
    Erase,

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
    /// Whether the window is there: not hidden, and not minimised. One that is covered counts as seen.
    InSight(bool),
    /// The computer works slower to make its battery last: Low Power Mode, Battery Saver.
    SavesPower(bool),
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

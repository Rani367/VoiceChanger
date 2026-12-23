//! What went wrong or needs attention, in the user's words, each with one action that helps.

use crate::{
    codec::FileError,
    command::Command,
    state::{Choice, Light, TakeId},
};
use std::path::PathBuf;
use vc_voice::{Quality, VoiceId};

#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub id: u64,
    pub problem: Problem,
}

/// The one action of a notice.
#[derive(Clone, Debug, PartialEq)]
pub enum Fix {
    /// The core can do it: send [`Command::Fix`].
    Do(Box<Command>),
    /// Only the app can do it.
    App(AppAction),
    /// Nothing to do but to know it.
    Close,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AppAction {
    AskForMicrophone,
    OpenMicrophoneSettings,
    OpenSoundSettings,
    InstallVirtualMic,
    RestartAudio,
    RestartComputer,
    /// How to pick the virtual microphone in Discord, Zoom and others.
    ShowAppGuide,
    ShowVoices,
    ShowHotkeys,
    /// Show a file or folder in Finder or Explorer.
    Reveal(PathBuf),
    ChooseSoundFile,
    Reinstall,
    /// End the app, whatever is on.
    Quit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Microphone = 0,
    Voice = 1,
    Output = 2,
    /// Not part of the live path.
    Other = 3,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Problem {
    // Microphone
    MicNotAsked,
    MicDenied,
    /// Digital silence from this microphone.
    MicDead(String),
    NoMicrophone,
    MicBusy(String),
    /// Our own virtual microphone cannot be the input.
    MicIsOurs,
    BluetoothMic { name: String, better: Option<Choice> },
    /// The chosen microphone is gone; `using` steps in until it is back.
    MicLost { name: String, using: Option<String> },
    TooQuiet,
    Clipping,
    Noisy,
    // Voice
    NoVoice,
    VoiceFailed { voice: VoiceId, name: String, why: String },
    ModelDamaged(String),
    /// The computer could not keep up; the block is larger now.
    Overloaded,
    /// The same, but there is no larger block. `lighter` needs less computing. On some computers the best quality is the
    /// lightest one already, because its blocks are the longest.
    TooSlow { lighter: Option<Quality> },
    EngineCrashed,
    FarPitch { semitones: f32 },
    // Output
    NoVirtualMic,
    InstallFailed(String),
    NotLoaded,
    NeedsRestart,
    OtherCable { name: String, uid: String },
    Outdated,
    NobodyListens { name: String },
    /// All sound of the computer goes into the virtual microphone.
    CableIsDefaultOutput(String),
    OutputFailed(String),
    HeadphonesLost(String),
    HearNeedsHeadphones { name: String, uid: String },
    HearLate { ms: u32 },
    Howl,
    // Rest
    SettingsRepaired(PathBuf),
    CannotSave { why: FileError, folder: PathBuf },
    TakeUnreadable(PathBuf),
    /// "Delete everything" has left something in this folder, also at the next start.
    NotDeleted(PathBuf),
    RecordingFailed(String),
    FileFailed { id: u32, name: String, why: String },
    Saved { name: String, path: PathBuf },
    TakeDeleted(TakeId),
    /// A file the user picked: a sound, a take or a sample.
    Unusable { name: String, why: String },
    ShortcutTaken { with: String },
    CannotDo(String),
    /// The control thread is gone: nothing works any more until the app starts again.
    Crashed,
}

impl Problem {
    pub fn part(&self) -> Part {
        use Problem::*;
        match self {
            MicNotAsked | MicDenied | MicDead(_) | NoMicrophone | MicBusy(_) | MicIsOurs | BluetoothMic { .. } | MicLost { .. } | TooQuiet | Clipping | Noisy => Part::Microphone,
            NoVoice | VoiceFailed { .. } | ModelDamaged(_) | Overloaded | TooSlow { .. } | EngineCrashed | FarPitch { .. } => Part::Voice,
            NoVirtualMic | InstallFailed(_) | NotLoaded | NeedsRestart | OtherCable { .. } | Outdated | NobodyListens { .. } | CableIsDefaultOutput(_)
            | OutputFailed(_) | HeadphonesLost(_) | HearNeedsHeadphones { .. } | HearLate { .. } | Howl => Part::Output,
            SettingsRepaired(_) | CannotSave { .. } | TakeUnreadable(_) | NotDeleted(_) | RecordingFailed(_) | FileFailed { .. } | Saved { .. } | TakeDeleted(_) | Unusable { .. }
            | ShortcutTaken { .. } | CannotDo(_) | Crashed => Part::Other,
        }
    }

    /// Red: nobody hears the voice. Amber: it works, but not as it should. Green: good news.
    pub fn light(&self) -> Light {
        use Problem::*;
        match self {
            MicNotAsked | MicDenied | MicDead(_) | NoMicrophone | MicBusy(_) | NoVoice | ModelDamaged(_) | EngineCrashed | NoVirtualMic | InstallFailed(_)
            | NotLoaded | NeedsRestart | OtherCable { .. } | CableIsDefaultOutput(_) | OutputFailed(_) | CannotSave { .. } | RecordingFailed(_) | Crashed => Light::Red,
            Saved { .. } | TakeDeleted(_) | HearLate { .. } => Light::Green,
            _ => Light::Amber,
        }
    }

    /// A condition that is looked at all the time, not an event. Closed once, it stays closed until it
    /// was solved in between. An event is told every time it happens.
    fn lasts(&self) -> bool {
        use Problem::*;
        matches!(
            self,
            MicDead(_) | NoMicrophone | MicLost { .. } | NoVoice | TooSlow { .. } | NoVirtualMic | InstallFailed(_) | NotLoaded | NeedsRestart | OtherCable { .. }
                | Outdated | NobodyListens { .. } | HearNeedsHeadphones { .. }
        )
    }

    /// Seconds until news disappears by itself. `None`: stays until it is solved or dismissed.
    pub fn expires(&self) -> Option<f64> {
        use Problem::*;
        match self {
            Saved { .. } | TakeDeleted(_) | ShortcutTaken { .. } | CannotDo(_) | FarPitch { .. } | MicIsOurs | Unusable { .. } => Some(8.0),
            HearLate { .. } => Some(15.0),
            Howl | Overloaded => Some(20.0),
            _ => None,
        }
    }

    pub fn title(&self) -> String {
        use Problem::*;
        match self {
            MicNotAsked => "Allow the microphone".into(),
            MicDenied => "The microphone is blocked".into(),
            MicDead(m) => format!("We are getting silence from {m}"),
            NoMicrophone => "No microphone found".into(),
            MicBusy(m) => format!("Another program keeps {m} to itself"),
            MicIsOurs => "That is the microphone for other apps".into(),
            BluetoothMic { name, .. } => format!("{name} sounds better as headphones only"),
            MicLost { name, .. } => format!("{name} was unplugged"),
            TooQuiet => "You are very quiet".into(),
            Clipping => "You are too loud for the microphone".into(),
            Noisy => "There is a lot of noise around you".into(),
            NoVoice => "Pick a voice first".into(),
            VoiceFailed { name, .. } => format!("{name} could not be loaded"),
            ModelDamaged(_) => "A voice model is damaged".into(),
            Overloaded => "Your computer could not keep up".into(),
            TooSlow { .. } => "This quality is too much for your computer right now".into(),
            EngineCrashed => "The voice stopped working".into(),
            FarPitch { semitones } => format!("This voice is {} than yours", if *semitones > 0.0 { "much higher" } else { "much deeper" }),
            NoVirtualMic => "Other apps cannot hear you yet".into(),
            InstallFailed(_) => "The microphone for other apps was not added".into(),
            NotLoaded => "The microphone for other apps is not running".into(),
            NeedsRestart => "Restart the computer to finish".into(),
            OtherCable { name, .. } => format!("{name} can carry your voice"),
            Outdated => "The microphone for other apps needs an update".into(),
            NobodyListens { name } => format!("No app is using {name} yet"),
            CableIsDefaultOutput(name) => format!("Everything your computer plays goes into {name}"),
            OutputFailed(_) => "Sound cannot be played".into(),
            HeadphonesLost(name) => format!("{name} disconnected"),
            HearNeedsHeadphones { .. } => "Plug in headphones to hear yourself".into(),
            HearLate { ms } => format!("You hear yourself {ms} ms late"),
            Howl => "Feedback was stopped".into(),
            SettingsRepaired(_) => "Your settings were damaged and have been repaired".into(),
            CannotSave { .. } => "Your changes cannot be saved".into(),
            TakeUnreadable(_) => "A take cannot be read".into(),
            NotDeleted(_) => "Not everything could be deleted".into(),
            RecordingFailed(_) => "The recording was not saved".into(),
            FileFailed { name, .. } => format!("{name} was not converted"),
            Saved { name, .. } => format!("Saved {name}"),
            TakeDeleted(_) => "Take deleted".into(),
            Unusable { name, .. } => format!("{name} cannot be used"),
            ShortcutTaken { with } => format!("That shortcut is taken: {with}"),
            CannotDo(what) => what.clone(),
            Crashed => "The app has to start again".into(),
        }
    }

    pub fn detail(&self) -> String {
        use Problem::*;
        match self {
            MicNotAsked => "Your voice stays on this computer.".into(),
            MicDenied => "The system does not let this app use the microphone.".into(),
            MicDead(_) => "It may be switched off, or the system blocks it for this app.".into(),
            NoMicrophone => "Plug one in. It is used as soon as it appears.".into(),
            MicBusy(_) => "Close that program or pick another microphone.".into(),
            MicIsOurs => "Listening to it would make a loop.".into(),
            BluetoothMic { better: Some(Choice::Device { name, .. }), .. } => format!("Its microphone switches to telephone quality and adds delay. {name} is better."),
            BluetoothMic { .. } => "Its microphone switches to telephone quality and adds delay.".into(),
            MicLost { using: Some(u), .. } => format!("Using {u} until it is back."),
            MicLost { .. } => "Others cannot hear you until it is back.".into(),
            TooQuiet => "Come closer to the microphone or raise its level.".into(),
            Clipping => "Lower the input level or move back a little.".into(),
            Noisy => "Strong noise removal helps the voice stay clear.".into(),
            // They may hear a sound from the board.
            NoVoice => "Others cannot hear you until you do.".into(),
            VoiceFailed { why, .. } => why.clone(),
            ModelDamaged(_) => "Install the app again to repair it.".into(),
            Overloaded => "The delay is a little longer now, so nothing crackles.".into(),
            TooSlow { lighter: Some(_) } => "Close heavy programs or use a lighter quality.".into(),
            TooSlow { .. } => "Close heavy programs. A game in full screen can take what the voice needs.".into(),
            // Also true for somebody who speaks as themselves at this moment.
            EngineCrashed => "The changed voice is silent. Your real voice is never sent in its place.".into(),
            FarPitch { .. } => "Such a big change may sound less natural.".into(),
            NoVirtualMic => "Add a microphone that carries your new voice into calls and games.".into(),
            InstallFailed(why) => why.clone(),
            NotLoaded => "Restarting the sound of your computer usually helps. Everything goes silent for a second.".into(),
            NeedsRestart => "The microphone for other apps appears after that.".into(),
            OtherCable { .. } => "It is already installed, so you can start without our own.".into(),
            Outdated => "The installed one still works, but this version brings a newer one.".into(),
            NobodyListens { name } => format!("Choose {name} as the microphone in your call or game."),
            CableIsDefaultOutput(_) => "Others would hear it all. Choose your speakers as the system's output.".into(),
            OutputFailed(why) => why.clone(),
            HeadphonesLost(_) => "You no longer hear yourself, so nothing feeds back.".into(),
            HearNeedsHeadphones { name, .. } => format!("{name} would feed back into the microphone."),
            HearLate { .. } => "That makes speaking hard. Say one sentence, then listen. Or record something and play it back.".into(),
            Howl => "Your headphones reached the microphone, so \"Hear myself\" was switched off.".into(),
            SettingsRepaired(_) => "The damaged file was kept.".into(),
            CannotSave { why, .. } => why.to_string(),
            TakeUnreadable(p) => format!("{} was left as it is.", p.display()),
            NotDeleted(_) => "Something is locked, or another program has it open. Look into the folder and delete what is left.".into(),
            RecordingFailed(why) | FileFailed { why, .. } | Unusable { why, .. } => why.clone(),
            Saved { path, .. } => path.display().to_string(),
            TakeDeleted(_) => String::new(),
            ShortcutTaken { .. } => "Choose another one.".into(),
            CannotDo(_) => String::new(),
            Crashed => "Something went wrong inside it, and all sound is off. Close it and open it again.".into(),
        }
    }

    /// Text of the button, and what it does.
    pub fn fix(&self) -> (&'static str, Fix) {
        use AppAction::*;
        use Problem::*;
        let run = |label, c| (label, Fix::Do(Box::new(c)));
        let app = |label, a| (label, Fix::App(a));
        match self {
            MicNotAsked => app("Allow", AskForMicrophone),
            MicDenied | MicDead(_) => app("Open settings", OpenMicrophoneSettings),
            NoMicrophone => app("Open sound settings", OpenSoundSettings),
            MicBusy(_) => run("Try again", Command::TryAgain),
            MicIsOurs => run("Use the default", Command::Microphone(Choice::System)),
            BluetoothMic { better, .. } => run("Switch microphone", Command::Microphone(better.clone().unwrap_or_default())),
            MicLost { .. } => run("Keep this one", Command::Microphone(Choice::System)),
            TooQuiet | Clipping => app("Open sound settings", OpenSoundSettings),
            Noisy => run("Remove noise", Command::SetCleanup(crate::chain::Cleanup::Strong)),
            NoVoice => app("Show voices", ShowVoices),
            VoiceFailed { voice, .. } => run("Try again", Command::Choose(voice.clone())),
            ModelDamaged(_) => app("Install again", Reinstall),
            Overloaded => run("Less delay", Command::LessDelay),
            TooSlow { lighter: Some(q) } => run("Use a lighter quality", Command::SetQuality(Some(*q))),
            TooSlow { .. } => ("OK", Fix::Close),
            EngineCrashed => run("Start again", Command::TryAgain),
            FarPitch { .. } => app("Closer voices", ShowVoices),
            NoVirtualMic | InstallFailed(_) => app("Add microphone", InstallVirtualMic),
            NotLoaded => app("Restart sound", RestartAudio),
            NeedsRestart => app("Restart", RestartComputer),
            OtherCable { uid, .. } => run("Use it", Command::UseCable(Some(uid.clone()))),
            Outdated => app("Update", InstallVirtualMic),
            NobodyListens { .. } => app("Show me how", ShowAppGuide),
            CableIsDefaultOutput(_) => app("Open sound settings", OpenSoundSettings),
            OutputFailed(_) => run("Try again", Command::TryAgain),
            HeadphonesLost(_) => run("Use the default", Command::Headphones(Choice::System)),
            HearNeedsHeadphones { uid, .. } => run("These are headphones", Command::Private { uid: uid.clone(), private: true }),
            HearLate { .. } => run("Record", Command::Record(true)),
            Howl => run("Turn on again", Command::HearMyself { on: true, anyway: false }),
            SettingsRepaired(p) | TakeUnreadable(p) => app("Show file", Reveal(p.clone())),
            CannotSave { folder, .. } | NotDeleted(folder) => app("Show folder", Reveal(folder.clone())),
            RecordingFailed(_) => run("Record again", Command::Record(true)),
            FileFailed { id, .. } => run("Try again", Command::RetryFile(*id)),
            Saved { path, .. } => app("Show", Reveal(path.clone())),
            TakeDeleted(id) => run("Undo", Command::RestoreTake(id.clone())),
            Unusable { .. } => app("Choose another file", ChooseSoundFile),
            ShortcutTaken { .. } => app("Shortcuts", ShowHotkeys),
            CannotDo(_) => ("OK", Fix::Close),
            Crashed => app("Close the app", Quit),
        }
    }
}

/// The list in [`crate::State::notices`], kept short: one notice of each kind, except for deleted takes.
#[derive(Default)]
pub(crate) struct Notices {
    entries: Vec<(Notice, f64)>,
    /// The user has read these, see [`Problem::lasts`].
    dismissed: Vec<Problem>,
    next: u64,
    pub changed: bool,
}

impl Notices {
    pub fn raise(&mut self, problem: Problem, now: f64) {
        let until = now + problem.expires().unwrap_or(f64::INFINITY);
        if self.dismissed.contains(&problem) {
            return;
        }
        // One of each kind, but every deleted take can be brought back.
        let same = |p: &Problem| std::mem::discriminant(p) == std::mem::discriminant(&problem) && (*p == problem || !matches!(p, Problem::TakeDeleted(_)));
        match self.entries.iter_mut().find(|(n, _)| same(&n.problem)) {
            Some((n, end)) if n.problem == problem => *end = until,
            Some(entry) => {
                self.next += 1;
                *entry = (Notice { id: self.next, problem }, until);
                self.changed = true;
            }
            None => {
                self.next += 1;
                self.entries.push((Notice { id: self.next, problem }, until));
                self.changed = true;
            }
        }
    }

    pub fn clear(&mut self, which: impl Fn(&Problem) -> bool) {
        self.dismissed.retain(|p| !which(p));
        let before = self.entries.len();
        self.entries.retain(|(n, _)| !which(&n.problem));
        self.changed |= self.entries.len() != before;
    }

    /// Raises or clears a condition.
    pub fn set(&mut self, on: bool, problem: Problem, now: f64) {
        if on {
            self.raise(problem, now);
        } else {
            self.clear(|p| std::mem::discriminant(p) == std::mem::discriminant(&problem));
        }
    }

    pub fn has(&self, which: impl Fn(&Problem) -> bool) -> bool {
        self.entries.iter().any(|(n, _)| which(&n.problem))
    }

    pub fn remove(&mut self, id: u64) -> Option<Notice> {
        let i = self.entries.iter().position(|(n, _)| n.id == id)?;
        self.changed = true;
        Some(self.entries.remove(i).0)
    }

    pub fn dismiss(&mut self, id: u64) {
        if let Some(n) = self.remove(id)
            && n.problem.lasts()
        {
            self.dismissed.push(n.problem);
        }
    }

    pub fn expire(&mut self, now: f64) {
        let before = self.entries.len();
        self.entries.retain(|(_, until)| *until > now);
        self.changed |= self.entries.len() != before;
    }

    /// Worst light of a part of the live path. Closing a notice does not solve the problem.
    pub fn light(&self, part: Part) -> Option<Light> {
        let all = self.entries.iter().map(|(n, _)| &n.problem).chain(&self.dismissed);
        all.filter(|p| p.part() == part).map(Problem::light).max()
    }

    pub fn list(&self) -> Vec<Notice> {
        let mut v: Vec<Notice> = self.entries.iter().map(|(n, _)| n.clone()).collect();
        v.sort_by_key(|n| std::cmp::Reverse((n.problem.light(), n.id)));
        v
    }
}

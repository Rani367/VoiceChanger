//! What is going on, in plain words. Everything here is a function of the state alone, so every
//! screen, the menu bar and the tests say the same.

use crate::screens::Seen;
use vc_core::{
    Fix, Notice, Part, Problem, State,
    chain::Cleanup,
    library::{Height, Sort, Tone},
    state::{Again, Blocked, Hear, Light, MicSetup, Silent, Size, Way},
};
use vc_voice::{Kind, PitchRange, Presents, Quality, VoiceId};

/// "Woman", "Deep man": what kind of voice it is, if it is one of the best.
pub fn label_of<'a>(s: &'a State, id: &VoiceId) -> Option<&'a str> {
    s.library.best.iter().find(|b| b.voice == *id).map(|b| b.label.as_str())
}

pub fn name_of(s: &State, id: &VoiceId) -> String {
    s.library.voices.iter().find(|v| v.info.id == *id).map_or_else(|| "this voice".into(), |v| v.info.name.clone())
}

/// The delay as people feel it. The number is for those who look closer.
pub fn delay(ms: u32) -> &'static str {
    match ms {
        0..=60 => "hardly any delay",
        61..=120 => "a slight delay",
        121..=220 => "a short delay",
        _ => "a long delay",
    }
}

/// What others hear right now. One sentence.
pub fn status(s: &State) -> String {
    let l = &s.live;
    let chosen = s.sound.as_ref().map(|x| &x.voice);
    let name = chosen.map(|v| name_of(s, v));
    if !l.on {
        return match name {
            None => "No voice is picked yet.".into(),
            Some(_) => "Others hear nothing yet.".into(),
        };
    }
    if s.reading.is_some() {
        return "Others hear nothing while you read.".into();
    }
    if real_voice(s) {
        return "Others hear your real voice.".into();
    }
    let what = without_voice(s);
    match l.silent {
        Some(Silent::Muted) => return format!("Muted. Others hear {what}."),
        Some(Silent::NoVoice) => return format!("Others hear {what} until you pick a voice."),
        Some(Silent::Fault) => return format!("Others hear {what}. Your real voice was not sent."),
        Some(Silent::NoMicrophone | Silent::DeadMicrophone) => return format!("Others hear {what} until the microphone works."),
        Some(Silent::Starting) => return format!("{} is getting ready.", name.unwrap_or_else(|| "The voice".into())),
        Some(Silent::NoVirtualMic) if matches!(l.hear, Hear::On | Hear::Late) => return "Only you can hear this.".into(),
        Some(Silent::NoVirtualMic) => return "Nobody can hear this yet.".into(),
        None => {}
    }
    let heard = l.voice.as_ref().map(|v| name_of(s, v)).unwrap_or_default();
    if let Some(next) = &l.loading
        && l.voice.as_ref() != Some(next)
    {
        return format!("{} is getting ready. Others still hear {heard}.", name_of(s, next));
    }
    if l.comparing {
        return format!("You hear your own voice. Others still hear {heard}.");
    }
    match l.delay_ms {
        Some(ms) => format!("Others hear {heard}, with {}.", delay(ms)),
        None => format!("Others hear {heard}."),
    }
}

/// What others hear while they do not hear the voice. A sound from the board goes on without it, and that must be said.
fn without_voice(s: &State) -> &'static str {
    if sounds_reach_others(s) && s.board.out && s.board.volumes.others > 0.0 { "only the sounds" } else { "nothing" }
}

/// Whether others hear what is played on the board. It goes at the pace of the microphone: a silent one will do, none will
/// not.
pub fn sounds_reach_others(s: &State) -> bool {
    let there = matches!(s.setup, MicSetup::Ready { .. } | MicSetup::Outdated { .. });
    s.live.on && there && s.reading.is_none() && s.live.silent != Some(Silent::NoMicrophone)
}

/// Whether others hear the user's real voice, and not only would if something worked.
pub fn real_voice(s: &State) -> bool {
    let l = &s.live;
    l.on && l.as_me && !l.muted && s.reading.is_none() && !matches!(l.silent, Some(Silent::Muted | Silent::NoMicrophone | Silent::DeadMicrophone | Silent::NoVirtualMic))
}

/// Whether anything that is said now reaches other apps.
pub fn reaches_others(s: &State) -> bool {
    s.live.on && s.live.silent.is_none() && s.reading.is_none()
}

/// Which apps have our microphone open, and whether they hear anything.
pub fn listening(s: &State, seen: &Seen) -> String {
    let who = if seen.listeners.is_empty() { "An app".into() } else { list(&seen.listeners) };
    if reaches_others(s) {
        return format!("{who} can hear you.");
    }
    let (is, hears) = if seen.listeners.len() > 1 { ("are", "hear") } else { ("is", "hears") };
    let what = without_voice(s);
    if what != "nothing" {
        return format!("{who} {is} listening, and {hears} {what}.");
    }
    let until = match () {
        _ if !s.live.on => "until you start",
        _ if s.live.muted => "while you are muted",
        _ => "yet",
    };
    format!("{who} {is} listening, but {hears} nothing {until}.")
}

/// What stands in the way, if anything: the most urgent notice about the microphone, the voice or
/// the output. News that passes by itself is not a problem to solve.
pub fn trouble(s: &State) -> Option<&Notice> {
    s.notices.iter().find(|n| n.problem.part() != Part::Other && n.problem.expires().is_none())
}

/// News and everything that is not about the live path: shown as cards that float in.
pub fn news(s: &State) -> impl Iterator<Item = &Notice> {
    s.notices.iter().filter(|n| n.problem.part() == Part::Other || n.problem.expires().is_some())
}

/// The names of the three lights, and what each stands for right now.
pub fn light(s: &State, seen: &Seen, part: usize) -> (&'static str, String) {
    let l = &s.live;
    let dark = s.strip[part] == Light::Dark;
    match part {
        0 => ("Microphone", match &s.devices.microphone_now {
            Some(m) if s.recording.is_some() => format!("Recording from {m}."),
            Some(m) => format!("Listening to {m}."),
            None if dark => "Off. It opens when you start.".into(),
            None => "Nothing comes in.".into(),
        }),
        1 => ("Voice", match (&l.voice, dark) {
            (_, true) => "Off until you start.".into(),
            (Some(v), _) if l.on && l.as_me => format!("{} waits while you speak as yourself.", name_of(s, v)),
            (Some(v), _) if l.silent.is_some() || !l.on => format!("{} is ready.", name_of(s, v)),
            (Some(v), _) if l.step > 0 => format!("{} is speaking, with a longer delay so that nothing crackles.", name_of(s, v)),
            (Some(v), _) => format!("{} is speaking. {}", name_of(s, v), effort(l.load)),
            (None, _) => "Getting ready.".into(),
        }),
        _ => ("Output", match &s.setup {
            _ if l.on && l.muted => format!("Muted. Others hear {}.", without_voice(s)),
            MicSetup::Ready { heard: Some(true), .. } => listening(s, seen),
            MicSetup::Ready { .. } | MicSetup::Outdated { .. } if !l.on => "Others hear nothing until you start.".into(),
            MicSetup::Ready { .. } | MicSetup::Outdated { .. } if l.silent.is_some() || s.reading.is_some() => status(s),
            MicSetup::Ready { name, .. } | MicSetup::Outdated { name } => format!("Other apps hear you through {name}."),
            MicSetup::Installing => seen.step.map_or("Getting ready to install.".into(), |s| format!("{}.", s.line())),
            _ => "Other apps cannot hear you yet.".into(),
        }),
    }
}

/// "Discord", "Discord and Zoom", "Discord, Zoom and one more".
pub fn list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [a] => a.clone(),
        [a, b] => format!("{a} and {b}"),
        [a, b, _] => format!("{a}, {b} and one more"),
        [a, b, rest @ ..] => format!("{a}, {b} and {} more", rest.len()),
    }
}

fn effort(load: u32) -> &'static str {
    match load {
        0..=40 => "That is easy for this computer.",
        41..=75 => "This computer is working for it.",
        _ => "This computer is close to its limit.",
    }
}

/// Why "Hear myself" is on but nothing is heard.
pub fn blocked(b: &Blocked) -> String {
    match b {
        Blocked::Speakers(name) => format!("{name} would feed back. Plug in headphones."),
        Blocked::NoDevice => "Plug in headphones first.".into(),
        Blocked::Howl => "Switched off because of feedback.".into(),
    }
}

/// How two pitches compare, from the point of view of the user.
pub fn compared(voice: PitchRange, own: Option<PitchRange>) -> String {
    let height = match Height::of(voice) {
        Height::Deep => "Deep",
        Height::Middle => "Middle",
        Height::High => "High",
    };
    let Some(own) = own else { return height.into() };
    let far = 12.0 * (voice.median / own.median).log2();
    let words = match far.abs() {
        d if d < 1.5 => "about like your own voice",
        d if d < 5.0 && far > 0.0 => "a little higher than yours",
        d if d < 5.0 => "a little deeper than yours",
        _ if far > 0.0 => "much higher than yours",
        _ => "much deeper than yours",
    };
    format!("{height}, {words}")
}

pub fn presents(p: Presents) -> &'static str {
    match p {
        Presents::Feminine => "Feminine",
        Presents::Masculine => "Masculine",
        Presents::Between => "In between",
    }
}
pub fn kind(k: Kind) -> &'static str {
    match k {
        Kind::Human => "Human",
        Kind::Character => "Character",
        Kind::Cloned => "Made from a recording",
        Kind::Blended => "Blended",
    }
}
pub fn height(h: Height) -> &'static str {
    match h {
        Height::Deep => "Deep",
        Height::Middle => "Middle",
        Height::High => "High",
    }
}
pub fn tone(t: Tone) -> &'static str {
    match t {
        Tone::Breathy => "Breathy",
        Tone::Gritty => "Gritty",
        Tone::Bright => "Bright",
        Tone::Warm => "Warm",
    }
}
pub fn sort(s: Sort) -> &'static str {
    match s {
        Sort::BestMatch => "Best match",
        Sort::Name => "Name",
        Sort::Pitch => "Deep to high",
        Sort::Recent => "Recently used",
    }
}
pub fn quality(q: Quality) -> (&'static str, &'static str) {
    match q {
        Quality::Fastest => ("Fastest", "The least delay."),
        Quality::Balanced => ("Balanced", "Good sound, little delay."),
        Quality::Best => ("Best", "The best sound, a little more delay."),
    }
}
/// Who has chosen the quality, and what becomes of measuring the computer again.
pub fn choice(s: &State) -> (&'static str, String) {
    let q = &s.quality;
    let line = match q.loads {
        _ if !q.automatic => "Picked by you.",
        None if q.failed => "This computer could not be measured.",
        None if !q.measuring => "This computer is measured as soon as it has a quiet moment and does not save power.",
        _ => "Picked for this computer, so that other programs have room.",
    };
    let news = match q.again.filter(|_| q.automatic) {
        Some(Again::Waiting) if q.measuring => "Measuring again. That takes up to a minute.".into(),
        Some(Again::Waiting) if s.live.on => "It is measured again as soon as your voice is off.".into(),
        Some(Again::Waiting) => "It is measured again in a moment.".into(),
        Some(Again::Done { other: true }) => format!("Measured again. {} fits this computer now.", quality(q.now).0),
        Some(Again::Done { .. }) => "Measured again. The choice stays the same.".into(),
        Some(Again::Failed) if q.loads.is_some() => "Measuring again did not work, perhaps because other programs were busy. The old result stays.".into(),
        Some(Again::Failed) | None => String::new(),
    };
    (line, news)
}
pub fn cleanup(c: Cleanup) -> (&'static str, &'static str) {
    match c {
        Cleanup::Off => ("Off", "Noise stays under your words and stops when you do."),
        Cleanup::Pauses => ("Pauses", "Quiet in the short gaps between your words, too."),
        Cleanup::Normal => ("Normal", "Noise goes even while you speak."),
        Cleanup::Strong => ("Strong", "For loud rooms. Costs a little of the voice."),
    }
}

/// The two ways to convert a recording: the name, and what to expect.
pub fn way(w: Way) -> (&'static str, &'static str) {
    match w {
        Way::Natural => ("Most natural", "Sounds most like a real person, and a little different from your live voice."),
        Way::AsLive => ("Like my live voice", "Sounds the way others hear you when you speak live."),
    }
}
/// Raised by this many semitones, a natural file scored lower than one made like the live voice.
pub const FAR_UP: f32 = 6.0;

/// How close the copy of a person comes. Measured, see `docs/engines/README.md`: live copies go 35 to 50 % of the way.
pub const COPIES: &str = "Converted files come close to the person. Live, a copy only leans towards them, about halfway at best.";

/// How large the interface is: its name, and how much larger than usual.
pub fn size(s: Size) -> (&'static str, f32) {
    match s {
        Size::Normal => ("Normal", 1.0),
        Size::Large => ("Large", 1.15),
        Size::Larger => ("Larger", 1.3),
    }
}

/// Length of a recording: "0:24", "1:02:07".
pub fn clock(seconds: f32) -> String {
    let s = seconds.max(0.0) as u32;
    match s / 3600 {
        0 => format!("{}:{:02}", s / 60, s % 60),
        h => format!("{h}:{:02}:{:02}", s / 60 % 60, s % 60),
    }
}

/// How long ago something was, both in seconds since 1970.
pub fn ago(then: u64, now: u64) -> String {
    let some = |n: u64, one: &str, many: &str| if n == 1 { one.to_string() } else { format!("{n} {many} ago") };
    match now.saturating_sub(then) / 60 {
        0..=1 => "Just now".into(),
        m @ 2..=59 => format!("{m} minutes ago"),
        m @ 60..=1439 => some(m / 60, "An hour ago", "hours"),
        m @ 1440..=43_199 => some(m / 1440, "Yesterday", "days"),
        m @ 43_200..=525_599 => some(m / 43_200, "A month ago", "months"),
        m => some(m / 525_600, "A year ago", "years"),
    }
}

/// "1 voice", "3 voices".
pub fn count(n: usize, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

/// The end of a path, which is the part that people know.
pub fn place(p: &std::path::Path) -> String {
    let parts: Vec<_> = p.iter().map(|c| c.to_string_lossy()).collect();
    parts[parts.len().saturating_sub(2)..].join(std::path::MAIN_SEPARATOR_STR)
}

/// Whether the button of a notice does something. `Close` only puts it away.
pub fn acts(p: &Problem) -> bool {
    p.fix().1 != Fix::Close
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Arc;
    use vc_core::state::{Live, Sound};
    use vc_voice::{Studio, Voice};

    fn state(live: Live) -> State {
        let voices: Vec<Arc<Voice>> = crate::testing::ShowStudio::new(40).voices().to_vec();
        let mut s = State { live, ..Default::default() };
        s.sound = Some(Sound { voice: voices[25].info.id.clone(), tuning: Default::default() });
        s.library.voices = voices.into();
        s
    }

    /// Short sentences in everyday words.
    pub(crate) fn plain(text: &str) {
        for no in ["!", "\u{2014}", "\u{2013}", "F0", "semitone", "latency", "buffer", "index", "threshold", "Error", "error:", "  "] {
            assert!(!text.contains(no), "{text:?} contains {no:?}");
        }
        assert!(text.chars().next().is_some_and(|c| c.is_uppercase() || c.is_numeric()), "{text:?}");
        for sentence in text.split(". ") {
            assert!(sentence.split_whitespace().count() <= 26, "too long: {sentence:?}");
        }
    }

    #[test]
    fn every_situation_has_its_sentence() {
        let on = || Live { on: true, voice: Some(VoiceId("saoirse".into())), delay_ms: Some(43), ..Default::default() };
        let say = |l: Live| status(&state(l));
        assert_eq!(say(Live::default()), "Others hear nothing yet.");
        assert_eq!(say(on()), "Others hear Saoirse, with hardly any delay.");
        assert_eq!(say(Live { delay_ms: Some(180), ..on() }), "Others hear Saoirse, with a short delay.");
        assert_eq!(say(Live { silent: Some(Silent::Muted), muted: true, ..on() }), "Muted. Others hear nothing.");
        assert_eq!(say(Live { loading: Some(VoiceId("juno".into())), ..on() }), "Juno is getting ready. Others still hear Saoirse.");
        assert_eq!(say(Live { comparing: true, ..on() }), "You hear your own voice. Others still hear Saoirse.");
        assert_eq!(say(Live { as_me: true, ..on() }), "Others hear your real voice.");
        // Nobody hears the real voice while the microphone is muted, gone, or leads nowhere.
        for why in [Silent::Muted, Silent::NoMicrophone, Silent::DeadMicrophone, Silent::NoVirtualMic] {
            let l = Live { as_me: true, muted: why == Silent::Muted, silent: Some(why), ..on() };
            assert_ne!(say(l), "Others hear your real voice.", "{why:?}");
        }
        for why in [Silent::Starting, Silent::NoVoice, Silent::NoMicrophone, Silent::DeadMicrophone, Silent::Muted, Silent::NoVirtualMic, Silent::Fault] {
            for hear in [Hear::Off, Hear::On, Hear::Late] {
                plain(&say(Live { silent: Some(why), hear, ..on() }));
            }
        }
        // A sound from the board goes out all the same.
        for (why, sounds, otherwise) in [
            (Silent::Muted, "Muted. Others hear only the sounds.", "Muted. Others hear nothing."),
            (Silent::NoVoice, "Others hear only the sounds until you pick a voice.", "Others hear nothing until you pick a voice."),
            (Silent::Fault, "Others hear only the sounds. Your real voice was not sent.", "Others hear nothing. Your real voice was not sent."),
            (Silent::DeadMicrophone, "Others hear only the sounds until the microphone works.", "Others hear nothing until the microphone works."),
        ] {
            let mut m = state(Live { silent: Some(why), muted: why == Silent::Muted, ..on() });
            m.board.out = true;
            for heard in [None, Some(false), Some(true)] {
                m.setup = MicSetup::Ready { name: "Voice Changer Mic".into(), heard };
                assert_eq!(status(&m), sounds);
                let text = light(&m, &Seen::default(), 2).1;
                assert!(!text.contains("nothing") && text.contains("only the sounds"), "{text}");
                plain(&text);
            }
            plain(&listening(&m, &Seen::default()));
            // Nothing goes out: too quiet, over, without a microphone for other apps, or without one that sets the pace.
            let not = |f: fn(&mut State)| {
                let mut m = m.clone();
                f(&mut m);
                status(&m)
            };
            assert_eq!([not(|m| m.board.volumes.others = 0.0), not(|m| m.board.out = false), not(|m| m.setup = MicSetup::Missing)], [otherwise; 3]);
        }
        let mut m = state(Live { silent: Some(Silent::NoMicrophone), ..on() });
        (m.board.out, m.setup) = (true, MicSetup::Ready { name: "Voice Changer Mic".into(), heard: None });
        assert_eq!(status(&m), "Others hear nothing until the microphone works.");
        let mut none = state(Live::default());
        none.sound = None;
        plain(&status(&none));
        for part in 0..3 {
            for l in [Live::default(), on(), Live { step: 1, ..on() }] {
                plain(&light(&state(l), &Seen::default(), part).1);
            }
        }
    }

    #[test]
    fn every_problem_reads_well_and_has_a_button() {
        use Problem::*;
        let (n, w) = (|| "Desk microphone".to_string(), || "The file is empty.".to_string());
        let file = || std::path::PathBuf::from("song.wav");
        let all = [
            MicNotAsked, MicDenied, MicDead(n()), NoMicrophone, MicBusy(n()), MicIsOurs, BluetoothMic { name: n(), better: None }, MicLost { name: n(), using: Some(n()) }, TooQuiet, Clipping, Noisy, NoVoice,
            VoiceFailed { voice: VoiceId("a".into()), name: n(), why: w() }, ModelDamaged("a.onnx".into()), Overloaded, TooSlow { lighter: None }, EngineCrashed, FarPitch { semitones: 13.0 }, NoVirtualMic,
            InstallFailed(w()), NotLoaded, NeedsRestart, OtherCable { name: n(), uid: n() }, Outdated, NobodyListens { name: n() }, CableIsDefaultOutput(n()), OutputFailed(w()), HeadphonesLost(n()),
            HearNeedsHeadphones { name: n(), uid: n() }, HearLate { ms: 140 }, Howl, SettingsRepaired(file()), TakeUnreadable(file()), NotDeleted(file()), RecordingFailed(w()), FileFailed { id: 1, name: n(), why: w() },
            Saved { name: n(), path: file() }, Unusable { name: n(), why: w() }, ShortcutTaken { with: "Mute".into() }, Crashed, CannotDo("Record yourself once to hear voices".into()),
        ];
        for p in all {
            plain(&p.title());
            assert!(!p.title().ends_with('.'), "{}", p.title());
            if !matches!(p, Saved { .. } | TakeUnreadable(_) | CannotDo(_)) {
                plain(&p.detail());
            }
            let (label, _) = p.fix();
            assert!((2..=24).contains(&label.len()), "{label}");
        }
    }

    #[test]
    fn measuring_again_is_told_from_the_start_to_the_end() {
        use vc_core::state::QualityChoice;
        let mut s = state(Live::default());
        s.quality = QualityChoice { automatic: true, loads: Some([60, 50, 40]), now: Quality::Best, ..Default::default() };
        assert_eq!(choice(&s).1, "");
        let mut told = Vec::new();
        for (on, measuring, again) in [
            (true, false, Again::Waiting), (false, false, Again::Waiting), (false, true, Again::Waiting), (false, false, Again::Done { other: true }), (false, false, Again::Done { other: false }),
            (false, false, Again::Failed),
        ] {
            (s.live.on, s.quality.measuring, s.quality.again) = (on, measuring, Some(again));
            let (line, news) = choice(&s);
            plain(line);
            plain(&news);
            assert!(!told.contains(&news), "{news}");
            told.push(news);
        }
        assert!(told[3].contains("Best"));
        // There is no old result, or nobody asks for one any more.
        s.quality.loads = None;
        assert_eq!(choice(&s).1, "");
        (s.quality.loads, s.quality.automatic) = (Some([1, 2, 3]), false);
        assert_eq!(choice(&s), ("Picked by you.", String::new()));
    }

    #[test]
    fn what_to_expect_of_files_and_copies() {
        for w in [Way::Natural, Way::AsLive] {
            let (name, line) = way(w);
            plain(name);
            plain(line);
            assert!(name.len() <= 20 && line.len() <= 80 && line.ends_with('.'), "{line}");
        }
        plain(COPIES);
    }

    #[test]
    fn times_and_counts() {
        assert_eq!([0.0, 24.9, 61.0, 3727.0].map(clock), ["0:00", "0:24", "1:01", "1:02:07"]);
        let day = 86_400;
        let past = [0, 90, 600, 3600, 5 * 3600, day, 3 * day, 40 * day, 800 * day].map(|s| ago(10_000_000_000 - s, 10_000_000_000));
        assert_eq!(past, ["Just now", "Just now", "10 minutes ago", "An hour ago", "5 hours ago", "Yesterday", "3 days ago", "A month ago", "2 years ago"]);
        assert_eq!(ago(5, 0), "Just now", "a clock that was set back");
        assert_eq!((count(1, "voice", "voices"), count(3, "voice", "voices")), ("1 voice".into(), "3 voices".into()));
        let p: std::path::PathBuf = ["home", "Music", "Voice Changer"].iter().collect();
        assert_eq!(place(&p), format!("Music{}Voice Changer", std::path::MAIN_SEPARATOR));
    }

    #[test]
    fn heights_are_compared_with_the_user() {
        let hz = |median: f32| PitchRange { low: median * 0.8, median, high: median * 1.3 };
        assert_eq!(compared(hz(95.0), None), "Deep");
        assert_eq!(compared(hz(120.0), Some(hz(118.0))), "Deep, about like your own voice");
        assert_eq!(compared(hz(200.0), Some(hz(118.0))), "High, much higher than yours");
        assert_eq!(compared(hz(95.0), Some(hz(118.0))), "Deep, a little deeper than yours");
        let names = ["Discord", "Zoom", "OBS", "Steam"].map(String::from);
        assert_eq!((list(&names[..1]), list(&names[..3])), ("Discord".into(), "Discord, Zoom and one more".into()));
        assert_eq!(list(&names), "Discord, Zoom and 2 more");
    }
}

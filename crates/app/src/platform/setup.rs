//! Adding and removing the virtual microphone: the order of things, the same on both systems. What
//! each step does is in [`System`], so tests can play every way it can end.

use super::{Event, NAME, Outlet, cable};
use std::time::Duration;
use vc_core::{Fact, InstallStep};

/// What the user agrees to. Texts for the screen that comes before [`super::Platform::install_mic`].
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub title: &'static str,
    /// One sentence or two each, in this order.
    pub points: Vec<String>,
    pub button: &'static str,
    /// Whether this copy of the app can do it at all.
    pub possible: bool,
    /// Somebody else's program is needed: its name, for the button that opens [`super::Page::Cable`].
    pub from: Option<&'static str>,
}

impl Offer {
    pub fn mac(possible: bool) -> Self {
        Self {
            title: "Use your voice in other apps",
            points: vec![
                format!("This adds a microphone called {}. Choose it in your call or game.", cable::OWN_MIC),
                "Your Mac asks for your password, because every app will see the new microphone.".into(),
                "All sound stops for a few seconds. Finish calls and recordings first.".into(),
            ],
            button: "Add microphone",
            possible,
            from: None,
        }
    }

    pub fn windows() -> Self {
        Self {
            title: "Use your voice in other apps",
            points: vec![
                "Windows needs a small program for this: VB-CABLE by VB-Audio. It is free to use, and its maker is happy about a donation.".into(),
                format!("{NAME} loads it from vb-audio.com (1.3 MB) and checks that it is genuine. Nothing about you is sent."),
                "Then its own setup opens. Choose \"Install Driver\" there. Windows may want a restart afterwards.".into(),
            ],
            button: "Load and open setup",
            possible: true,
            from: Some("VB-CABLE"),
        }
    }
}

/// How far an installation is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Download,
    Check,
    /// The system's question, or the other program's setup, is open and waits for the user.
    YourTurn,
    /// Waiting for the new microphone.
    Appear,
}

impl Step {
    pub fn line(self) -> &'static str {
        match self {
            Self::Download => "Loading VB-CABLE",
            Self::Check => "Checking that it is genuine",
            Self::YourTurn if cfg!(target_os = "macos") => "Waiting for your password",
            Self::YourTurn => "Choose \"Install Driver\" in the setup window",
            Self::Appear => "Waiting for the new microphone",
        }
    }
}

/// Why nothing was installed.
#[derive(Clone, Debug, PartialEq)]
pub enum Stop {
    /// The user said no.
    Cancelled,
    /// A sentence or two for the user.
    Failed(String),
}

/// What the order below needs from the system. Calls may take minutes.
pub trait System {
    /// Shows the system's questions and returns when the work is done.
    fn install(&mut self, step: &mut dyn FnMut(Step)) -> Result<(), Stop>;
    fn remove(&mut self) -> Result<(), Stop>;
    /// Starts the system's sound service again.
    fn restart_audio(&mut self) -> Result<(), Stop>;
    /// Whether apps can see the microphone.
    fn present(&mut self) -> bool;
    /// Names of the speakers and the microphone that the system uses by default.
    fn defaults(&mut self) -> [Option<String>; 2];
    /// Version of the installed driver and of ours, where we have one.
    fn driver(&mut self) -> Option<Fact>;
    fn wait(&mut self, d: Duration);
}

/// A new microphone may take a while: the sound service starts again and looks at every device.
const PATIENCE: Duration = Duration::from_secs(20);
const POLL: Duration = Duration::from_millis(500);

/// Waits until the microphone is, or is not, there. Twice in a row, because the old one may still be
/// seen for a moment while the sound service stops.
fn settles(s: &mut dyn System, there: bool) -> bool {
    let mut same = 0;
    for _ in 0..PATIENCE.as_millis() / POLL.as_millis() {
        same = if s.present() == there { same + 1 } else { 0 };
        if same == 2 {
            return true;
        }
        s.wait(POLL);
    }
    false
}

pub fn install(s: &mut dyn System, out: &Outlet) {
    out.tell(Fact::Install(InstallStep::Started));
    let before = s.defaults();
    let end = match s.install(&mut |step| out.event(Event::Step(step))) {
        Err(Stop::Cancelled) => InstallStep::Cancelled,
        Err(Stop::Failed(why)) => InstallStep::Failed(why),
        Ok(()) => {
            out.event(Event::Step(Step::Appear));
            if settles(s, true) { InstallStep::Finished } else { InstallStep::NeedsRestart }
        }
    };
    if end == InstallStep::Finished {
        let after = s.defaults();
        // Only what now goes through the new device: the user may have changed something else meanwhile.
        let moved = |i: usize| before[i].clone().filter(|b| after[i].as_ref().is_some_and(|a| a != b && cable::is_cable(a)));
        let (speakers, microphone) = (moved(0), moved(1));
        if speakers.is_some() || microphone.is_some() {
            out.event(Event::DefaultsMoved { speakers, microphone });
        }
    }
    s.driver().into_iter().for_each(|f| out.tell(f));
    out.tell(Fact::Install(end));
}

pub fn remove(s: &mut dyn System, out: &Outlet) {
    match s.remove() {
        Ok(()) => {
            settles(s, false);
            s.driver().into_iter().for_each(|f| out.tell(f));
            // Nothing of an earlier installation counts any more.
            out.tell(Fact::Install(InstallStep::Cancelled));
        }
        Err(Stop::Cancelled) => {}
        Err(Stop::Failed(why)) => out.event(Event::Failed(why)),
    }
}

/// The core looks for the microphone by itself; it only has to know when that is hopeless.
pub fn restart_audio(s: &mut dyn System, out: &Outlet) {
    match s.restart_audio() {
        Ok(()) if settles(s, true) => {}
        Ok(()) => out.tell(Fact::Install(InstallStep::NeedsRestart)),
        Err(Stop::Cancelled) => {}
        Err(Stop::Failed(why)) => out.event(Event::Failed(why)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use vc_core::Command;

    /// A computer on which the microphone appears a while after the installation.
    struct Pretend {
        end: Result<(), Stop>,
        appears_after: Duration,
        now: Duration,
        since: Option<Duration>,
        steals_speakers: bool,
        flickers: bool,
    }

    impl Default for Pretend {
        fn default() -> Self {
            Self { end: Ok(()), appears_after: Duration::from_secs(3), now: Duration::ZERO, since: None, steals_speakers: false, flickers: false }
        }
    }

    impl System for Pretend {
        fn install(&mut self, step: &mut dyn FnMut(Step)) -> Result<(), Stop> {
            step(Step::YourTurn);
            self.end.clone()?;
            self.since = Some(self.now);
            Ok(())
        }
        fn remove(&mut self) -> Result<(), Stop> {
            self.end.clone()?;
            self.since = None;
            Ok(())
        }
        fn restart_audio(&mut self) -> Result<(), Stop> {
            self.end.clone()
        }
        fn present(&mut self) -> bool {
            std::mem::take(&mut self.flickers) || self.since.is_some_and(|t| self.now - t >= self.appears_after)
        }
        fn defaults(&mut self) -> [Option<String>; 2] {
            let speakers = if self.steals_speakers && self.since.is_some() { "CABLE Input (VB-Audio Virtual Cable)" } else { "Speakers" };
            [Some(speakers.into()), Some("Desk microphone".into())]
        }
        fn driver(&mut self) -> Option<Fact> {
            Some(Fact::Driver { installed: self.since.map(|_| 1), bundled: 1 })
        }
        fn wait(&mut self, d: Duration) {
            self.now += d;
        }
    }

    /// What arrived, in order.
    #[derive(Clone, Debug, PartialEq)]
    enum Got {
        Core(Command),
        Ui(Event),
    }

    fn all(run: fn(&mut dyn System, &Outlet), mut s: Pretend) -> Vec<Got> {
        let (got, out) = (Arc::new(Mutex::new(Vec::new())), Arc::new(Outlet::default()));
        let (g, g2, o) = (got.clone(), got.clone(), Arc::downgrade(&out));
        // Every event wakes the window, which takes it at once.
        let window = move |_| g2.lock().unwrap().extend(o.upgrade().unwrap().take().into_iter().map(Got::Ui));
        out.connect(move |c| g.lock().unwrap().push(Got::Core(c)), window);
        run(&mut s, &out);
        std::mem::take(&mut *got.lock().unwrap())
    }
    fn tell(f: Fact) -> Got {
        Got::Core(Command::Tell(f))
    }
    fn driver(installed: Option<u32>) -> Got {
        tell(Fact::Driver { installed, bundled: 1 })
    }
    fn told(x: InstallStep) -> Got {
        tell(Fact::Install(x))
    }
    fn step(s: Step) -> Got {
        Got::Ui(Event::Step(s))
    }

    #[test]
    fn works() {
        let want = [told(InstallStep::Started), step(Step::YourTurn), step(Step::Appear), driver(Some(1)), told(InstallStep::Finished)];
        assert_eq!(all(install, Pretend::default()), want);
    }

    #[test]
    fn the_old_microphone_does_not_count() {
        // Seen once, then gone with the old sound service, and never back.
        let s = Pretend { flickers: true, appears_after: Duration::MAX, ..Default::default() };
        assert_eq!(all(install, s).last(), Some(&told(InstallStep::NeedsRestart)));
    }

    #[test]
    fn every_other_end() {
        let no = Pretend { end: Err(Stop::Cancelled), ..Default::default() };
        assert_eq!(all(install, no), [told(InstallStep::Started), step(Step::YourTurn), driver(None), told(InstallStep::Cancelled)]);
        let broken = Pretend { end: Err(Stop::Failed("Why.".into())), ..Default::default() };
        assert_eq!(all(install, broken).last(), Some(&told(InstallStep::Failed("Why.".into()))));
        let late = Pretend { appears_after: Duration::from_secs(60), ..Default::default() };
        assert_eq!(all(install, late).last(), Some(&told(InstallStep::NeedsRestart)));
    }

    #[test]
    fn a_stolen_default_is_named() {
        let list = all(install, Pretend { steals_speakers: true, ..Default::default() });
        assert!(list.contains(&Got::Ui(Event::DefaultsMoved { speakers: Some("Speakers".into()), microphone: None })), "{list:?}");
    }

    #[test]
    fn removal() {
        let there = || Pretend { since: Some(Duration::ZERO), appears_after: Duration::ZERO, ..Default::default() };
        assert_eq!(all(remove, there()), [driver(None), told(InstallStep::Cancelled)]);
        assert_eq!(all(remove, Pretend { end: Err(Stop::Cancelled), ..there() }), []);
        assert_eq!(all(remove, Pretend { end: Err(Stop::Failed("Why.".into())), ..there() }), [Got::Ui(Event::Failed("Why.".into()))]);
    }

    #[test]
    fn restarting_audio() {
        let there = |after| Pretend { since: Some(Duration::ZERO), appears_after: Duration::from_secs(after), ..Default::default() };
        assert_eq!(all(restart_audio, there(3)), []);
        assert_eq!(all(restart_audio, there(60)), [told(InstallStep::NeedsRestart)]);
    }

    #[test]
    fn words() {
        for offer in [Offer::mac(true), Offer::windows()] {
            for text in offer.points.iter().map(String::as_str).chain([offer.title, offer.button]) {
                assert!(!text.contains(['!', '\u{2014}']), "{text}");
                assert!(!["driver.", "buffer", "latency"].iter().any(|w| text.contains(w)), "{text}");
            }
        }
    }
}

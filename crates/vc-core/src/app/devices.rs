//! Microphones, headphones and the virtual microphone: what is there, what is used, what is wrong.

use super::App;
use crate::{
    command::{InstallStep, Permission},
    handle::Config,
    notice::Problem,
    settings::Settings,
    state::{Choice, Device, List, MicSetup},
};
use std::{
    collections::BTreeMap,
    sync::mpsc::Receiver,
};
use vc_audio::{Cable, DeviceEvent, DeviceInfo, Direction, Route, Transport};

/// Time between looks at the devices while an installation may finish any moment, seconds.
const WATCH: f64 = 2.0;

pub(super) struct Devices {
    events: Option<Receiver<DeviceEvent>>,
    pub all: Vec<DeviceInfo>,
    default: [Option<String>; 2],
    pub cables: Vec<Cable>,
    pub cable: Option<String>,
    pub private: BTreeMap<String, bool>,
    pub permission: Permission,
    pub driver: Option<(Option<u32>, u32)>,
    pub install: Option<InstallStep>,
    pub heard: Option<bool>,
    looked: f64,
    /// Name of the chosen microphone while another one stands in.
    pub lost: Option<String>,
}

impl Devices {
    pub fn new(cfg: &Config, s: &Settings) -> Self {
        Self {
            events: cfg.backend.events().ok(), all: Vec::new(), default: [None, None], cables: Vec::new(), cable: s.cable.clone(), private: s.private.clone(),
            permission: Permission::Unknown, driver: None, install: None, heard: None, looked: f64::NEG_INFINITY, lost: None,
        }
    }

    /// Whether only the user hears this output. Names are all a system tells about what is plugged in.
    pub fn is_private(&self, d: &DeviceInfo) -> bool {
        let name = d.name.to_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| name.contains(w));
        let ears = has(&["headphone", "headset", "earphone", "earbud", "airpods", "buds", "kopfhörer", "casque", "auriculares", "cuffie"]);
        let speaker = has(&["speaker", "soundbar", "soundlink", "boom", "homepod", "lautsprecher", "tv"]);
        self.private.get(&d.uid).copied().unwrap_or(ears || (d.transport == Transport::Bluetooth && !speaker))
    }

    pub fn find(&self, uid: &str) -> Option<&DeviceInfo> {
        self.all.iter().find(|d| d.uid == uid)
    }

    /// The device behind a choice: itself, or the system's default while it is unplugged.
    pub fn behind(&self, c: &Choice, d: Direction) -> Option<&DeviceInfo> {
        let chosen = match c {
            Choice::Device { uid, .. } => self.find(uid).filter(|x| x.endpoint(d).is_some()),
            Choice::System => None,
        };
        chosen.or_else(|| self.find(self.default[d as usize].as_deref()?))
    }

    /// Whether this output carries the voice to other apps.
    fn carries_us(&self, uid: &str) -> bool {
        self.cables.iter().any(|c| c.sink == uid || c.mic == uid) || self.cable.as_deref() == Some(uid)
    }

    /// The output that the user listens to. Never a virtual cable, even when the system plays
    /// everything into it: others would hear the user's own recordings.
    pub fn listening(&self, c: &Choice) -> Result<&DeviceInfo, String> {
        match self.behind(c, Direction::Output) {
            Some(d) if self.carries_us(&d.uid) => Err(format!("Your computer plays into {}, where others would hear this. Choose your headphones or speakers.", d.name)),
            Some(d) => Ok(d),
            None => Err("There are no speakers or headphones.".into()),
        }
    }
}

/// What the user has to do for other apps to hear the voice.
fn setup(cables: &[Cable], chosen: Option<&str>, all: &[DeviceInfo], driver: Option<(Option<u32>, u32)>, install: Option<&InstallStep>, heard: Option<bool>) -> MicSetup {
    let ready = |name: &str| MicSetup::Ready { name: name.into(), heard };
    if let Some(uid) = chosen
        && let Some(d) = all.iter().find(|d| d.uid == *uid)
    {
        // A cable's other end has its own name where the system tells it.
        return ready(cables.iter().find(|c| c.sink == d.uid).map_or(&d.name, |c| &c.name));
    }
    match (install, cables.iter().find(|c| c.known)) {
        (Some(InstallStep::Started), _) => MicSetup::Installing,
        (_, Some(c)) => match driver {
            Some((Some(installed), bundled)) if installed < bundled => MicSetup::Outdated { name: c.name.clone() },
            _ => ready(&c.name),
        },
        (Some(InstallStep::Failed(why)), _) => MicSetup::Failed(why.clone()),
        (Some(InstallStep::NeedsRestart), _) => MicSetup::NeedsRestart,
        (Some(InstallStep::Finished), _) => MicSetup::NotLoaded,
        _ if matches!(driver, Some((Some(_), _))) => MicSetup::NotLoaded,
        (Some(InstallStep::Cancelled), _) => MicSetup::Cancelled,
        _ => {
            let other = cables.iter().map(|c| (&c.name, &c.sink)).next().or_else(|| {
                let cable = |d: &&DeviceInfo| d.output.is_some() && d.transport == Transport::Virtual && ["blackhole", "loopback", "cable"].iter().any(|w| d.name.to_lowercase().contains(w));
                all.iter().find(cable).map(|d| (&d.name, &d.uid))
            });
            other.map_or(MicSetup::Missing, |(name, uid)| MicSetup::Other { name: name.clone(), uid: uid.clone() })
        }
    }
}

impl App {
    /// Reacts to news from the system. Returns whether there was any.
    pub(super) fn watch_devices(&mut self) -> bool {
        let events: Vec<_> = self.devices.events.iter().flat_map(|e| e.try_iter()).collect();
        for e in &events {
            match e {
                DeviceEvent::Died(uid) | DeviceEvent::FormatChanged(uid) => self.players_lost(Some(uid)),
                DeviceEvent::ServiceRestarted => self.players_lost(None),
                DeviceEvent::DevicesChanged | DeviceEvent::DefaultChanged(_) => {}
            }
        }
        let news = !events.is_empty();
        let waiting = matches!(self.state.setup, MicSetup::Installing | MicSetup::NotLoaded | MicSetup::NeedsRestart) && self.now - self.devices.looked > WATCH;
        if news || waiting {
            self.look_at_devices();
        }
        news
    }

    pub(super) fn look_at_devices(&mut self) {
        let b = self.cfg.backend.clone();
        let d = &mut self.devices;
        if d.events.is_none() {
            // The system's audio was not there when the app started.
            d.events = b.events().ok();
        }
        d.looked = self.now;
        d.all = b.devices().unwrap_or_default();
        d.default = [Direction::Input, Direction::Output].map(|x| b.default_device(x).ok().flatten());
        d.cables = b.cables().unwrap_or_default();
        let list = |dir| {
            let shown = d.all.iter().filter(|x| x.endpoint(dir).is_some() && !d.carries_us(&x.uid));
            shown.map(|x| Device { uid: x.uid.clone(), name: x.name.clone(), transport: x.transport, private: d.is_private(x) }).collect::<Vec<_>>()
        };
        let update = |now: &mut List<Device>, new: Vec<Device>| {
            if **now != *new {
                *now = new.into();
            }
        };
        update(&mut self.state.devices.inputs, list(Direction::Input));
        update(&mut self.state.devices.outputs, list(Direction::Output));

        let now = setup(&d.cables, d.cable.as_deref(), &d.all, d.driver, d.install.as_ref(), d.heard);
        if now != self.state.setup {
            if matches!(now, MicSetup::Ready { .. }) {
                self.devices.install = None;
            }
            self.state.setup = now;
        }

        // The chosen microphone is gone, or back.
        let lost = match &self.state.devices.microphone {
            Choice::Device { uid, name } if self.devices.find(uid).is_none() => Some(name.clone()),
            _ => None,
        };
        if lost != self.devices.lost {
            self.devices.lost = lost;
            if self.devices.lost.is_none() {
                self.notices.clear(|p| matches!(p, Problem::MicLost { .. }));
            }
        }
    }

    pub(super) fn choose_microphone(&mut self, c: Choice) {
        if let Choice::Device { uid, .. } = &c
            && self.devices.carries_us(uid)
        {
            return self.raise(Problem::MicIsOurs);
        }
        self.state.devices.microphone = c;
        self.notices.clear(|p| matches!(p, Problem::MicIsOurs | Problem::MicLost { .. } | Problem::BluetoothMic { .. } | Problem::MicDead(_) | Problem::MicBusy(_)));
        self.look_at_devices();
    }

    pub(super) fn choose_headphones(&mut self, c: Choice) {
        self.state.devices.headphones = c;
        self.notices.clear(|p| matches!(p, Problem::HeadphonesLost(_) | Problem::HearNeedsHeadphones { .. }));
    }

    pub(super) fn set_private(&mut self, uid: String, private: bool) {
        self.devices.private.insert(uid, private);
        self.look_at_devices();
    }

    pub(super) fn use_cable(&mut self, uid: Option<String>) {
        self.devices.cable = uid;
        self.look_at_devices();
    }

    /// Where the microphone's sound comes from.
    pub(super) fn microphone_route(&self) -> Route {
        match &self.state.devices.microphone {
            Choice::Device { uid, .. } if self.devices.lost.is_none() => Route::Uid(uid.clone()),
            _ => Route::Default,
        }
    }

    /// While the chosen cable is gone our own steps in, as [`setup`] says.
    pub(super) fn cable_route(&self) -> Route {
        let there = |uid: &&String| self.devices.find(uid).is_some();
        self.devices.cable.as_ref().filter(there).map_or(Route::VirtualMic, |uid| Route::Uid(uid.clone()))
    }

    /// Notices about the virtual microphone. They matter only while the voice is meant to go there.
    pub(super) fn judge_setup(&mut self, sending: bool) {
        let problem = match &self.state.setup {
            MicSetup::Missing | MicSetup::Cancelled => Some(Problem::NoVirtualMic),
            MicSetup::Other { name, uid } => Some(Problem::OtherCable { name: name.clone(), uid: uid.clone() }),
            MicSetup::Failed(why) => Some(Problem::InstallFailed(why.clone())),
            MicSetup::NotLoaded => Some(Problem::NotLoaded),
            MicSetup::NeedsRestart => Some(Problem::NeedsRestart),
            MicSetup::Outdated { .. } => Some(Problem::Outdated),
            MicSetup::Ready { name, heard: Some(false) } => Some(Problem::NobodyListens { name: name.clone() }),
            MicSetup::Installing | MicSetup::Ready { .. } => None,
        }
        .filter(|_| sending);
        let same = |p: &Problem| problem.as_ref().is_some_and(|q| std::mem::discriminant(p) == std::mem::discriminant(q));
        self.notices.clear(|p| {
            use Problem::*;
            matches!(p, NoVirtualMic | OtherCable { .. } | InstallFailed(_) | NotLoaded | NeedsRestart | Outdated | NobodyListens { .. }) && !same(p)
        });
        if let Some(p) = problem {
            self.raise(p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vc_audio::sim::SimDevice;

    fn cable(known: bool) -> Cable {
        Cable { sink: "sink".into(), mic: "mic".into(), name: "Voice Changer Mic".into(), known }
    }

    /// Every state of the virtual microphone, on both systems.
    #[test]
    fn setup_states() {
        use InstallStep::*;
        let mut hole = SimDevice::new("BlackHole 2ch", Direction::Output, 48_000.0).info;
        hole.transport = Transport::Virtual;
        let ready = |heard| MicSetup::Ready { name: "Voice Changer Mic".into(), heard };
        let old = Some((Some(1), 2));
        let cases: Vec<(MicSetup, MicSetup)> = vec![
            (setup(&[], None, &[], None, None, None), MicSetup::Missing),
            (setup(&[], None, &[], Some((None, 2)), Some(&Started), None), MicSetup::Installing),
            (setup(&[], None, &[], Some((None, 2)), Some(&Cancelled), None), MicSetup::Cancelled),
            (setup(&[], None, &[], None, Some(&Failed("No.".into())), None), MicSetup::Failed("No.".into())),
            (setup(&[], None, &[], None, Some(&NeedsRestart), None), MicSetup::NeedsRestart),
            (setup(&[], None, &[], None, Some(&Finished), None), MicSetup::NotLoaded),
            // Files are there, the device is not: blocked, or broken by a system update.
            (setup(&[], None, &[], Some((Some(2), 2)), None, None), MicSetup::NotLoaded),
            (setup(&[cable(true)], None, &[], old, None, None), MicSetup::Outdated { name: "Voice Changer Mic".into() }),
            (setup(&[cable(true)], None, &[], Some((Some(2), 2)), Some(&Finished), Some(false)), ready(Some(false))),
            (setup(&[cable(true)], None, &[], None, None, Some(true)), ready(Some(true))),
            (setup(&[], None, std::slice::from_ref(&hole), None, None, None), MicSetup::Other { name: "BlackHole 2ch".into(), uid: "BlackHole 2ch".into() }),
            (setup(&[cable(false)], None, &[], None, None, None), MicSetup::Other { name: "Voice Changer Mic".into(), uid: "sink".into() }),
            (setup(&[], Some("BlackHole 2ch"), &[hole], None, None, None), MicSetup::Ready { name: "BlackHole 2ch".into(), heard: None }),
        ];
        for (i, (got, want)) in cases.into_iter().enumerate() {
            assert_eq!(got, want, "case {i}");
        }
    }

    #[test]
    fn who_hears_an_output() {
        let mut d = Devices { events: None, all: vec![], default: [None, None], cables: vec![], cable: None, private: BTreeMap::new(), permission: Permission::Unknown, driver: None, install: None, heard: None, looked: 0.0, lost: None };
        let dev = |name: &str, t| {
            let mut i = SimDevice::new(name, Direction::Output, 48_000.0).info;
            i.transport = t;
            i
        };
        for (name, t, private) in [
            ("MacBook Pro Speakers", Transport::BuiltIn, false), ("External Headphones", Transport::BuiltIn, true), ("Headphones (Realtek(R) Audio)", Transport::BuiltIn, true),
            ("Sam's AirPods Pro", Transport::Bluetooth, true), ("WH-1000XM6", Transport::Bluetooth, true), ("JBL Boombox", Transport::Bluetooth, false),
            ("Scarlett 2i2 USB", Transport::Usb, false), ("LG TV SSCR2", Transport::Other(1), false),
        ] {
            assert_eq!(d.is_private(&dev(name, t)), private, "{name}");
        }
        d.private.insert("Scarlett 2i2 USB".into(), true);
        assert!(d.is_private(&dev("Scarlett 2i2 USB", Transport::Usb)), "the user knows better");
    }
}

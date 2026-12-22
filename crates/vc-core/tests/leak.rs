//! The real voice must never leave, whatever happens, except through "speak as me".
//!
//! The microphone contains a tone that no voice contains. Every output is recorded the whole time and
//! searched for it, 20 ms by 20 ms.

mod common;

use common::*;
use std::sync::{Arc, atomic::Ordering::*};
use vc_audio::{Direction, VIRTUAL_SINK_UID, sim::{Rng, SimDevice}};
use vc_core::{
    Command::{self, *},
    Fact, Permission,
    chain::{Cleanup, Shape},
    state::{Choice, Volumes},
    testing::speech,
};
use vc_voice::Quality;

/// The marker is 0.08 in the microphone. This is 38 dB less, and more than the voices leave there.
const NOTHING: f64 = 1e-3;

struct Watch {
    rig: Rig,
    /// Audio of the three outputs that did not fill a window yet.
    rest: [Vec<f32>; 3],
    worst: Vec<(String, f64)>,
}

impl Watch {
    fn new() -> Self {
        let rig = Rig::new();
        rig.marker.store(true, Relaxed);
        rig.say(speech(140.0, 600.0, 0.2, 1));
        Self { rig, rest: Default::default(), worst: Vec::new() }
    }

    /// Lets time pass and searches all outputs.
    fn check(&mut self, what: &str, seconds: f64) {
        self.rig.run(seconds);
        let new = [("others", self.rig.others()), ("headphones", self.rig.phones()), ("speakers", self.rig.speakers())];
        for ((name, x), rest) in new.into_iter().zip(&mut self.rest) {
            rest.extend(x);
            let whole = rest.len() / WINDOW * WINDOW;
            let found = leak(&rest[..whole]);
            rest.drain(..whole);
            self.worst.push((format!("{what}: {name}"), found));
            assert!(found < NOTHING, "{what}: the real voice reached the {name} at {found:.4}");
        }
    }

    fn send(&mut self, what: &str, c: Command, seconds: f64) {
        self.rig.send(c);
        self.check(what, seconds);
    }

    fn report(mut self) {
        self.worst.sort_by(|a, b| b.1.total_cmp(&a.1));
        println!("{} checks, highest marker {:.2e} ({}), limit {NOTHING:.0e}, in the microphone {MARKER_LEVEL}", self.worst.len(), self.worst[0].1, self.worst[0].0);
    }
}

/// The search finds the marker where it is allowed, so it would find it elsewhere.
#[test]
fn the_search_works() {
    let mut r = Rig::new();
    r.marker.store(true, Relaxed);
    r.go_live(2);
    r.forget();
    r.send(SpeakAsMe(true));
    r.run(0.5);
    assert!(leak(&r.others()) > 0.03);
    r.send(SpeakAsMe(false));
    r.run(0.3);
    r.forget();
    r.run(0.5);
    assert!(leak(&r.others()) < NOTHING);
}

#[test]
fn switches_starts_and_stops() {
    let mut w = Watch::new();
    w.send("on without a voice", Power(true), 1.0);
    w.rig.knobs.hold(true);
    w.send("first voice loading", Choose(voice(1)), 1.0);
    w.rig.knobs.hold(false);
    w.check("first voice arrives", 1.0);
    w.send("hearing myself", HearMyself { on: true, anyway: false }, 1.0);
    for i in 2..8 {
        w.send("voice change", Choose(voice(i)), 0.1);
    }
    w.check("after voice changes", 1.0);
    for q in [Quality::Fastest, Quality::Best, Quality::Balanced] {
        w.send("quality change", SetQuality(Some(q)), 0.7);
    }
    for c in [Cleanup::Pauses, Cleanup::Strong, Cleanup::Normal, Cleanup::Off] {
        w.send("clean-up change", SetCleanup(c), 0.5);
    }
    w.send("shape", SetShape(Shape { size: 0.5, ..Default::default() }), 0.5);
    w.send("pitch", Offset(5.0), 0.5);
    w.send("mute", Mute(true), 0.5);
    w.send("unmute", Mute(false), 0.5);
    for _ in 0..5 {
        w.send("stop", Power(false), 0.1);
        w.send("start", Power(true), 0.4);
    }
    w.send("reading a line while live", ReadLine, 2.0);
    w.send("reading stopped", StopReading, 1.0);
    w.send("recording", Record(true), 1.0);
    w.send("recorded", Record(false), 1.0);
    w.send("last 30 seconds", SaveLast30, 0.5);
    w.send("volumes", SetVolumes(Volumes { others: 1.0, me: 1.0, duck_db: 0.0 }), 0.3);
    // Off in the moment in which "speak as me" is on, and on again: it has to be asked for again.
    w.rig.send(SpeakAsMe(true));
    w.rig.run(0.3);
    w.rig.send(Power(false));
    w.rig.run(0.3);
    w.rig.forget();
    w.send("start after speaking as me", Power(true), 1.0);
    w.rig.send(Power(true));
    w.rig.manual.quit();
    w.check("quit", 0.5);
    w.report();
}

#[test]
fn faults_and_overload() {
    let mut w = Watch::new();
    w.rig.go_live(3);
    w.rig.send(HearMyself { on: true, anyway: false });
    w.check("live", 1.0);
    for _ in 0..2 {
        w.rig.knobs.not_a_number.store(true, Relaxed);
        w.check("invalid numbers", 1.0);
        w.rig.knobs.panic.store(true, Relaxed);
        w.check("engine crash", 1.0);
    }
    w.rig.knobs.fail.store(true, Relaxed);
    w.rig.knobs.panic.store(true, Relaxed);
    w.check("crash and no new engine", 1.0);
    w.rig.knobs.fail.store(false, Relaxed);
    w.send("voice again", Choose(voice(4)), 1.0);
    w.send("start again", Power(true), 1.0);
    w.rig.knobs.mute.store(true, Relaxed);
    w.check("silent engine", 0.5);
    w.rig.knobs.mute.store(false, Relaxed);
    let mut rng = Rng::new(3);
    w.rig.sim.set_cost(Box::new(move |_| if rng.uniform() < 0.05 { 0.15 * rng.uniform() } else { 0.003 }));
    w.check("stalls", 5.0);
    w.rig.sim.set_cost(Box::new(|_| 0.012));
    w.check("overload", 12.0);
    w.rig.sim.set_cost(Box::new(|_| 0.4));
    w.check("hopeless", 3.0);
    w.report();
}

#[test]
fn devices_and_permissions() {
    let mut w = Watch::new();
    w.rig.go_live(3);
    w.rig.send(HearMyself { on: true, anyway: false });
    w.check("live", 1.0);
    let sim = w.rig.sim.clone();
    for _ in 0..2 {
        sim.plug(SimDevice::new("USB Mic", Direction::Input, 44_100.0));
        w.rig.connect("USB Mic");
        w.send("other microphone", Microphone(Choice::Device { uid: "USB Mic".into(), name: "USB Mic".into() }), 1.0);
        sim.unplug("USB Mic");
        w.check("microphone unplugged", 1.0);
        sim.set_default(Direction::Output, SPEAKERS);
        w.check("speakers instead of headphones", 1.0);
        sim.set_default(Direction::Output, PHONES);
        w.check("headphones back", 1.0);
        sim.unplug(PHONES);
        w.check("headphones unplugged", 1.0);
        sim.plug(output(PHONES));
        sim.set_default(Direction::Output, PHONES);
        w.check("headphones plugged", 1.0);
        sim.crash_service();
        w.check("audio service restarts", 1.5);
        sim.set_rate(MIC, 44_100.0);
        w.check("sample rate changes", 1.0);
        sim.set_rate(MIC, 48_000.0);
        w.check("and back", 1.0);
        sim.unplug(VIRTUAL_SINK_UID);
        w.check("virtual microphone gone", 1.0);
        sim.plug(sink());
        w.check("virtual microphone back", 1.0);
    }
    w.send("permission lost", Tell(Fact::Microphone(Permission::Denied)), 1.0);
    w.send("permission given", Tell(Fact::Microphone(Permission::Granted)), 1.0);
    w.rig.dead.store(true, Relaxed);
    w.check("dead microphone", 2.0);
    w.rig.dead.store(false, Relaxed);
    w.check("alive again", 1.0);
    w.report();
}

/// Many of these at once, in random order and with random pauses.
#[test]
fn chaos() {
    chaos_with(false, 77);
}

/// The same with engines that have to be exchanged for every voice.
#[test]
fn chaos_with_exchanges() {
    chaos_with(true, 78);
}

fn chaos_with(rigid: bool, seed: u64) {
    let mut w = Watch::new();
    w.rig.knobs.rigid.store(rigid, Relaxed);
    w.rig.knobs.elastic.store(!rigid, Relaxed);
    w.rig.go_live(0);
    let mut rng = Rng::new(seed);
    let sim = w.rig.sim.clone();
    let knobs = Arc::clone(&w.rig.knobs);
    let mut plugged = true;
    for k in 0..150 {
        let what = (rng.uniform() * 15.0) as usize;
        let i = (rng.uniform() * 12.0) as usize;
        match what {
            0..=2 => w.rig.send(Choose(voice(i))),
            3 => w.rig.send(Power(!i.is_multiple_of(3))),
            4 => w.rig.send(Power(true)),
            5 => w.rig.send(SetQuality(Some([Quality::Fastest, Quality::Balanced, Quality::Best][i % 3]))),
            6 => knobs.panic.store(true, Relaxed),
            7 => knobs.not_a_number.store(true, Relaxed),
            8 => w.rig.send(HearMyself { on: i.is_multiple_of(2), anyway: i.is_multiple_of(3) }),
            9 => sim.crash_service(),
            10 => {
                if plugged { sim.unplug(MIC) } else { sim.plug(SimDevice::new(MIC, Direction::Input, 48_000.0)) }
                plugged = !plugged;
            }
            11 => w.rig.send(Compare(false)),
            12 => w.rig.send(Record(i.is_multiple_of(2))),
            13 => _ = knobs.late.fetch_add(1, Relaxed),
            _ => w.rig.send(SetCleanup([Cleanup::Off, Cleanup::Pauses, Cleanup::Off, Cleanup::Strong][i % 4])),
        }
        let pause = 0.02 + 0.5 * rng.uniform() * rng.uniform();
        w.check(&format!("step {k}, event {what}"), pause);
    }
    w.report();
}

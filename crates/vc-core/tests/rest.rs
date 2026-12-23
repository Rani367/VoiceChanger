//! An engine takes hundreds of megabytes. Nobody keeps one who does not see the window and does not speak.

mod common;

use common::*;
use std::{
    sync::{Arc, atomic::Ordering::*},
    time::{Duration, Instant},
};
use vc_audio::Backend;
use vc_core::{Command::*, Fact::InSight, keys::HotAction, store::Scratch, testing::ToneStudio};

/// Longer than the engines are kept.
const LONG: f64 = 200.0;

/// On a computer that has been measured.
fn rig(name: &str) -> Rig {
    let dir = Arc::new(Scratch::new(name));
    std::fs::write(dir.path().join("settings.json"), r#"{"version": 1, "welcomed": true, "loads": [25, 38, 75]}"#).unwrap();
    let r = Rig::bare(dir, ToneStudio::default());
    r.sim.plug(sink());
    r.sim.plug(output(PHONES));
    r
}

fn engines(r: &Rig) -> [usize; 2] {
    [&r.knobs.live, &r.knobs.built].map(|n| n.load(Relaxed))
}

/// Time passes without sound, a second at a time: small steps would only take longer.
fn wait(r: &mut Rig, seconds: f64) {
    for _ in 0..seconds as usize {
        r.manual.step();
        r.sim.sleep(Duration::from_secs(1));
    }
    r.run(0.2);
}

/// Speaks as voice `i`, and tells after how many milliseconds others hear it.
fn speaks(r: &mut Rig, i: usize) -> usize {
    r.say(hum(10));
    r.forget();
    r.run(1.0);
    let x = r.others();
    assert_eq!(who(&x[x.len() - 9600..]), Some(i), "{:?}", r.state().live);
    x.iter().position(|v| v.abs() > 1e-3).unwrap() / 48
}

/// Started with the computer: nothing is built until the window comes, or until somebody presses the shortcut for Start.
#[test]
fn an_app_that_starts_hidden_has_no_engine() {
    let mut r = rig("hidden");
    r.send(Tell(InSight(false)));
    r.send(Choose(voice(3)));
    r.settle();
    wait(&mut r, LONG);
    r.settle();
    assert_eq!((engines(&r), r.state().live.loading.clone()), ([0, 0], None));

    r.send(Tell(InSight(true)));
    r.settle();
    assert_eq!(engines(&r), [1, 1], "built at once");

    let mut r = rig("hidden-start");
    r.send(Tell(InSight(false)));
    r.send(Choose(voice(3)));
    r.send(EnableHotkeys(true));
    r.run(5.0);
    r.knobs.hold(true);
    r.send(Hotkey { action: HotAction::Power, pressed: true });
    r.run(0.04);
    assert_eq!((r.state().live.on, r.state().live.loading.clone()), (true, Some(voice(3))));
    r.knobs.hold(false);
    speaks(&mut r, 3);
    assert_eq!(engines(&r), [1, 1]);
}

/// The one that rests in the audio path goes as well, and comes back with Start or with the window.
#[test]
fn engines_are_given_back_after_a_while() {
    for rigid in [false, true] {
        let mut r = rig("away");
        r.knobs.rigid.store(rigid, Relaxed);
        r.go_live(3);
        // Two of them: the other one waits for the next exchange.
        r.send(Choose(voice(4)));
        r.run(1.0);
        r.settle();
        r.send(Power(false));
        r.run(1.0);
        r.settle();
        let before = engines(&r);
        assert_eq!(before[0], if rigid { 2 } else { 1 });

        // Away, but not for long.
        for _ in 0..3 {
            r.send(Tell(InSight(false)));
            wait(&mut r, 120.0);
            r.send(Tell(InSight(true)));
            r.run(1.0);
        }
        assert_eq!(engines(&r), before);
        r.send(Tell(InSight(false)));
        wait(&mut r, LONG);
        r.settle();
        assert_eq!(engines(&r), [0, before[1]]);
        assert_eq!((r.state().live.voice.clone(), r.state().live.loading.clone(), r.state().notices.len()), (None, None, 0));

        // It speaks again, with the voice that was chosen last.
        r.send(Power(true));
        let late = speaks(&mut r, 4);
        println!("the first sound comes {late} ms after the output has opened");
        assert_eq!(engines(&r), [1, before[1] + 1]);

        r.send(Power(false));
        wait(&mut r, LONG);
        r.settle();
        assert_eq!(engines(&r)[0], 0);
        r.send(Tell(InSight(true)));
        r.settle();
        assert_eq!(engines(&r), [1, before[1] + 2]);
    }
}

/// With the window open, or while the microphone is, nothing changes.
#[test]
fn whoever_sees_the_window_or_speaks_keeps_the_engine() {
    let mut r = rig("here");
    r.settle();
    wait(&mut r, 4.0 * LONG);
    assert_eq!(engines(&r), [1, 1]);
    r.go_live(3);
    r.send(Tell(InSight(false)));
    r.run(LONG);
    assert_eq!(engines(&r), [1, 1]);
    speaks(&mut r, 3);
    // The time counts from when the voice was switched off.
    r.send(Power(false));
    wait(&mut r, 120.0);
    assert_eq!(engines(&r), [1, 1]);
    wait(&mut r, LONG - 120.0);
    r.settle();
    assert_eq!(engines(&r), [0, 1]);
}

/// Start in the middle of it: the microphone opens when the memory is free, and the voice comes as always.
#[test]
fn start_waits_until_the_memory_is_free() {
    let mut r = rig("meanwhile");
    r.go_live(3);
    r.send(Power(false));
    r.send(Tell(InSight(false)));
    r.run(1.0);
    r.settle();
    r.knobs.sticky.store(true, Relaxed);
    r.patient = false;
    wait(&mut r, LONG);
    // On a busy computer another job, one that saves, may end later than this one begins.
    let begun = Instant::now();
    while r.manual.jobs() > 1 && begun.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(1));
        r.manual.step();
    }
    assert_eq!((engines(&r), r.manual.jobs()), ([1, 1], 1), "it is being freed");
    r.send(Power(true));
    let listened = r.listened.load(Relaxed);
    r.run(3.0);
    assert_eq!((r.listened.load(Relaxed), engines(&r)), (listened, [1, 1]), "the microphone opened too early");
    assert!(r.state().notices.is_empty(), "{:?}", r.state().notices);
    r.knobs.sticky.store(false, Relaxed);
    r.until("live", |s| s.live.silent.is_none());
    r.patient = true;
    speaks(&mut r, 3);
    assert_eq!(engines(&r), [1, 2]);
}

/// Anything at any moment around the one at which the engines go: whatever is on its way then, the voice comes, and never
/// two of them stay.
#[test]
fn something_happens_at_the_same_moment() {
    for i in 0..80 {
        let mut r = rig("moment");
        r.go_live(3);
        r.send(Power(false));
        r.run(0.02);
        r.send(Tell(InSight(false)));
        wait(&mut r, 179.0);
        r.run(0.4 + 0.04 * (i / 4) as f64);
        let (does, chosen) = match i % 4 {
            0 => (vec![Power(true)], 3),
            1 => (vec![Tell(InSight(true)), Choose(voice(5))], 5),
            2 => (vec![CheckMicrophone(true)], 3),
            _ => (vec![Choose(voice(6)), Power(true), Power(false), CheckMicrophone(true)], 6),
        };
        does.into_iter().for_each(|c| r.send(c));
        r.run(0.02 * (i % 7) as f64);
        r.send(Power(true));
        speaks(&mut r, chosen);
        r.settle();
        assert_eq!(engines(&r)[0], 1, "{i}");
        assert!(r.state().notices.is_empty(), "{i}: {:?}", r.state().notices);
    }
}

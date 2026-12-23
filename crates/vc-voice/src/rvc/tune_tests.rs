//! The start-up test on computers that only exist here.

use super::{super::Spec, *};

/// Milliseconds per block of 80 ms for each set of networks, and what is wrong with it.
#[derive(Clone, Default)]
struct Fake {
    processor: Vec<(Networks, Outcome)>,
    graphics: Option<Outcome>,
    approved: Option<Outcome>,
    asked: Vec<String>,
}

#[derive(Clone)]
enum Outcome {
    Works(f32),
    /// Fast, but the sound is another one.
    Wrong,
    /// Right at first and then too slow, as graphics processors that clock down.
    SlowWhenPaced(f32),
    Fails,
}

impl Fake {
    fn outcome(&self, n: Networks) -> Outcome {
        let found = match n {
            Networks::Graphics => self.graphics.clone(),
            Networks::Approved => self.approved.clone(),
            _ => self.processor.iter().find(|p| p.0 == n).map(|p| p.1.clone()),
        };
        found.unwrap_or(Outcome::Fails)
    }
}

impl Bench for Fake {
    fn processor(&self) -> Vec<Networks> {
        self.processor.iter().map(|p| p.0).collect()
    }
    fn graphics(&self) -> Option<f32> {
        self.graphics.as_ref().map(|_| 0.5)
    }
    fn approved(&self) -> bool {
        self.approved.is_some()
    }
    fn check(&mut self, p: &Plan) -> Result<(f32, f32)> {
        self.asked.push(format!("check {:?} {}", p.networks, p.size));
        match self.outcome(p.networks) {
            Outcome::Works(ms) => Ok((60.0, ms)),
            Outcome::SlowWhenPaced(_) => Ok((60.0, 1.0)),
            Outcome::Wrong => Ok((-3.0, 1.0)),
            Outcome::Fails => Err(VoiceError::Internal("device removed".into())),
        }
    }
    fn pace(&mut self, p: &Plan) -> Result<Vec<f32>> {
        self.asked.push(format!("pace {:?} {}", p.networks, p.size));
        let block = Spec::built_in().sizes[&p.size].block as f32;
        // Half of the work does not depend on the length of a block, as measured.
        let share = 0.5 + 0.5 * block / 8.0;
        match self.outcome(p.networks) {
            Outcome::Works(ms) | Outcome::SlowWhenPaced(ms) => Ok((0..40).map(|i| share * ms * if i == 7 { 3.0 } else { 1.0 }).collect()),
            _ => Err(VoiceError::Internal("device removed".into())),
        }
    }
}

fn found(mut bench: Fake) -> (Tuning, Fake) {
    let t = find(&mut bench, &Spec::built_in(), &mut |_| {}, &mut |_| ControlFlow::Continue(())).unwrap();
    println!("{:?} at {:?}, refused {:?}", t.plans.each_ref().map(|p| format!("{:?} {} wait {}", p.networks, p.size, p.wait)), t.loads, t.refused);
    (t, bench)
}
fn sizes(t: &Tuning) -> [&str; 3] {
    t.plans.each_ref().map(|p| p.size.as_str())
}

#[test]
fn a_fast_processor_gets_what_was_asked_for() {
    let (t, bench) = found(Fake { processor: vec![(Networks::Matrix, Outcome::Works(35.0)), (Networks::Plain, Outcome::Works(70.0))], graphics: Some(Outcome::Works(5.0)), ..Fake::default() });
    assert_eq!(sizes(&t), ["4_3", "4_6", "8_6"]);
    assert!(t.plans.iter().all(|p| p.networks == Networks::Matrix));
    // 35 ms, half as much again for the time when other programs work too, and a shorter block has less to compute.
    assert_eq!(t.plans.each_ref().map(|p| p.wait), [5, 5, 6]);
    assert!(!bench.asked.iter().any(|a| a.contains("Graphics")), "nothing is compiled for no reason");
}

/// Four threads for each network are a little faster than one on the matrix unit of a quiet Mac. They cost 2.5 times as much,
/// and beside four busy programs 152 of 183 blocks were missing instead of 7.
#[test]
fn more_threads_have_to_be_worth_it() {
    let with = |plain| found(Fake { processor: vec![(Networks::Matrix, Outcome::Works(35.0)), (Networks::Plain, Outcome::Works(plain))], ..Fake::default() }).0;
    // A computer with two cores has no more threads to give.
    assert!(threads() == 1 || with(30.0).plans.iter().all(|p| (p.networks, p.threads) == (Networks::Matrix, 1)));
    assert!(with(20.0).plans.iter().all(|p| p.networks == Networks::Plain));
    // An answer of a version that chose them for a small advantage is no answer.
    let m = |networks, threads| Measured { networks, size: "8_6".into(), threads, block: 80.0, p20: 33.0, p50: 33.0, p95: 34.0 };
    let old = |m: Measured, refused: &[&str]| Tuning { plans: [1, 2, 3].map(|_| m.plan()), loads: [0.4; 3], steady: true, processor: None, measured: vec![m], refused: refused.iter().map(|r| r.to_string()).collect() };
    assert!(old(m(Networks::Plain, 4), &[]).is_wasteful(true) && !old(m(Networks::Plain, 4), &[]).is_wasteful(false));
    assert!(!old(m(Networks::Matrix, 1), &[]).is_wasteful(true) && !old(m(Networks::Plain, 4), &["Matrix 8_6: its sound is wrong"]).is_wasteful(true));
}

#[test]
fn a_slow_processor_leaves_it_to_the_graphics_processor() {
    let (t, _) = found(Fake { processor: vec![(Networks::Eight, Outcome::Works(60.0)), (Networks::Plain, Outcome::Works(75.0))], graphics: Some(Outcome::Works(20.0)), ..Fake::default() });
    assert_eq!(sizes(&t), ["4_3", "4_6", "8_6"]);
    assert!(t.plans.iter().all(|p| p.networks == Networks::Graphics));
    assert_eq!(t.processor.unwrap().networks, Networks::Eight);
}

#[test]
fn a_bad_graphics_processor_is_not_used() {
    for bad in [Outcome::Wrong, Outcome::Fails, Outcome::SlowWhenPaced(90.0)] {
        let (t, _) = found(Fake { processor: vec![(Networks::Eight, Outcome::Works(60.0))], graphics: Some(bad), ..Fake::default() });
        assert!(t.plans.iter().all(|p| p.networks == Networks::Eight));
        // 45 ms do not fit into a block of 40 ms, but 60 ms fit into 80.
        assert_eq!(sizes(&t), ["8_6", "8_6", "8_6"]);
    }
}

#[test]
fn a_very_slow_computer_gets_the_largest_block_and_two_of_them_at_once() {
    let (t, _) = found(Fake { processor: vec![(Networks::Eight, Outcome::Works(110.0))], ..Fake::default() });
    assert_eq!(sizes(&t), ["12_6", "12_6", "12_6"]);
    assert!(t.loads[2] > 1.0 && t.plans[2].wait == 24);
}

#[test]
fn a_busy_computer_is_judged_by_its_undisturbed_blocks() {
    let m = |p20, p50, p95| Measured { networks: Networks::Matrix, size: "8_6".into(), threads: 1, block: 80.0, p20, p50, p95 };
    assert!(m(34.0, 35.0, 36.0).steady() && !m(36.0, 90.0, 260.0).steady());
    // On a quiet M5 a block takes 34 ms, beside two busy programs 44 and beside four of them up to 58, because the
    // processor runs slower then. With 40 ms every second block was missing beside two.
    assert_eq!(m(33.3, 33.6, 34.3).plan().wait, 6);
    // 36 ms and what other programs add to it, not the 260 of this moment.
    assert!(m(36.0, 90.0, 260.0).fits() && m(36.0, 90.0, 260.0).plan().wait == 6);
    // What is not good enough while others are busy is no answer; what is good enough counts.
    let t = |steady, load| Tuning { plans: [1, 2, 3].map(|_| m(34.0, 35.0, 36.0).plan()), loads: [load; 3], steady, processor: None, measured: vec![], refused: vec![] };
    assert!(t(false, 1.5).plan(Quality::Best).is_none() && t(true, 1.5).plan(Quality::Best).is_some() && t(false, 0.8).plan(Quality::Best).is_some());
    // Busy or not, this one is too slow.
    assert!(!m(75.0, 90.0, 260.0).fits() && m(75.0, 90.0, 260.0).plan().wait == 16);
}

/// Answers from before that rule get its time without another test.
#[test]
fn an_older_answer_gets_the_time_of_today() {
    let m = Measured { networks: Networks::Matrix, size: "8_6".into(), threads: 1, block: 80.0, p20: 33.3, p50: 33.6, p95: 34.3 };
    let plan = |size: &str, wait| Plan { size: size.into(), wait, ..m.plan() };
    let old = Tuning { plans: [plan("4_3", 4), plan("8_6", 4), plan("8_6", 4)], loads: [0.7; 3], steady: true, processor: Some(plan("8_6", 4)), measured: vec![m.clone()], refused: vec![] };
    let new = old.of_today();
    assert_eq!(new.plans.each_ref().map(|p| p.wait), [4, 6, 6], "what was not measured stays");
    assert_eq!(new.processor.unwrap().wait, 6);
}

/// Another program that computes all the time makes every block slower by the same amount. That is no slow computer, so
/// the test comes again, and the best answer stays.
#[test]
fn an_answer_that_could_be_better_is_not_final() {
    let spec = Spec::built_in();
    let with = |ms| found(Fake { processor: vec![(Networks::Matrix, Outcome::Works(ms))], ..Fake::default() }).0;
    // As measured beside another voice engine, alone, and behind a game in full screen.
    let (busy, quiet, game) = (with(60.0), with(35.0), with(200.0));
    assert!(!busy.is_final(&spec) && quiet.is_final(&spec) && !game.is_final(&spec));
    assert!(busy.plan(Quality::Best).is_some() && game.plan(Quality::Best).is_none(), "half a second of delay for ever, because of one game");
    // The same slowness on a processor without a matrix unit may well be the truth.
    let slow = found(Fake { processor: vec![(Networks::Eight, Outcome::Works(200.0))], ..Fake::default() }).0;
    assert!(slow.steady && slow.plan(Quality::Best).is_some());
    assert_eq!(quiet.clone().or_lighter(Some(busy.clone())), quiet);
    assert_eq!(busy.or_lighter(Some(quiet.clone())), quiet);
}

/// Whoever asks for another test gets its answer, also a heavier one. Only one that was disturbed is worth less than before.
#[test]
fn another_test_replaces_the_answer_unless_it_was_disturbed() {
    let with = |n, ms| found(Fake { processor: vec![(n, Outcome::Works(ms))], ..Fake::default() }).0;
    let (light, heavy, game) = (with(Networks::Eight, 35.0), with(Networks::Eight, 60.0), with(Networks::Matrix, 200.0));
    assert!(light.steady && heavy.steady && !game.steady);
    assert_eq!(heavy.clone().instead_of(Some(light.clone())), Ok(heavy.clone()));
    assert!(game.clone().instead_of(Some(light.clone())).unwrap_err().to_string().contains("disturbed"));
    assert_eq!(game.clone().instead_of(None), Ok(game));
    let better = Tuning { steady: false, ..light };
    assert_eq!(better.clone().instead_of(Some(heavy)), Ok(better));
}

#[test]
fn wrong_sound_from_the_processor_is_noticed_too() {
    let (t, _) = found(Fake { processor: vec![(Networks::Eight, Outcome::Wrong), (Networks::Plain, Outcome::Works(50.0))], ..Fake::default() });
    assert!(t.plans.iter().all(|p| p.networks == Networks::Plain) && t.refused[0].contains("sound is wrong"));
    let mut nothing = Fake { processor: vec![(Networks::Eight, Outcome::Fails)], graphics: Some(Outcome::Wrong), ..Fake::default() };
    let e = find(&mut nothing, &Spec::built_in(), &mut |_| {}, &mut |_| ControlFlow::Continue(())).unwrap_err();
    assert!(e.to_string().contains("no voice engine works") && e.to_string().contains("device removed"));
}

#[test]
fn the_approved_networks_are_the_best_where_they_keep_up() {
    let fake = |ms| Fake { processor: vec![(Networks::Matrix, Outcome::Works(35.0))], approved: Some(Outcome::Works(ms)), ..Fake::default() };
    assert_eq!(found(fake(55.0)).0.plans.map(|p| p.networks), [Networks::Matrix, Networks::Matrix, Networks::Approved]);
    assert_eq!(found(fake(75.0)).0.plans.map(|p| p.networks), [Networks::Matrix; 3]);
}

#[test]
fn a_test_can_be_stopped_and_the_device_on_trial_is_noted() {
    let bench = Fake { processor: vec![(Networks::Eight, Outcome::Works(60.0))], graphics: Some(Outcome::Works(20.0)), ..Fake::default() };
    let stopped = find(&mut bench.clone(), &Spec::built_in(), &mut |_| {}, &mut |p| if p > 0.2 { ControlFlow::Break(()) } else { ControlFlow::Continue(()) });
    assert_eq!(stopped, Err(VoiceError::Cancelled));
    let mut noted = Vec::new();
    find(&mut bench.clone(), &Spec::built_in(), &mut |n| noted.push(n), &mut |_| ControlFlow::Continue(())).unwrap();
    assert_eq!(noted, [Some(Networks::Graphics), None]);
}

#[test]
fn hanging_and_crashing_become_errors() {
    let on = || true;
    let e = guarded(Duration::from_millis(50), &on, |_| -> Result<()> {
        std::thread::sleep(Duration::from_secs(2));
        Ok(())
    });
    assert!(e.unwrap_err().to_string().contains("no answer"));
    assert!(guarded(Duration::from_secs(5), &on, |_| -> Result<()> { panic!("expected by this test") }).unwrap_err().to_string().contains("crashed"));
    assert_eq!(guarded(Duration::from_secs(5), &on, |_| Ok(3)), Ok(3));
}

/// Somebody presses Start in the middle of a step: the test ends at once, not after the step.
#[test]
fn a_step_of_the_test_can_be_stopped() {
    let (tell, hear) = mpsc::channel();
    let asked = Cell::new(0);
    let go_on = || {
        asked.set(asked.get() + 1);
        asked.get() < 3
    };
    let e = guarded(Duration::from_secs(60), &go_on, move |stop| {
        while !stop.load(Relaxed) {
            std::thread::sleep(Duration::from_millis(1));
        }
        tell.send(()).unwrap();
        Ok(())
    });
    assert_eq!((e, asked.get()), (Err(VoiceError::Cancelled), 3));
    assert!(hear.recv_timeout(Duration::from_secs(30)).is_ok(), "the thread was not told");
}

#[test]
fn distances_between_sounds() {
    let x: Vec<f32> = (0..1000).map(|i| (i as f32 * 0.1).sin()).collect();
    assert!((nearness(&x, &x.iter().map(|v| v * 0.99).collect::<Vec<_>>()) - 40.0).abs() < 0.1);
    assert!(nearness(&x, &x.iter().rev().copied().collect::<Vec<_>>()) < 3.0);
    assert_eq!(nearness(&x, &[f32::NAN; 1000]), f32::NEG_INFINITY);
}

#[test]
fn quitting_during_the_test_is_not_a_crash_but_twice_is() {
    // Compiling for a graphics processor takes up to minutes at the first start, and people quit programs.
    let mut s = Stored { trying: Some(Networks::Graphics), ..Stored::default() };
    s.look_back();
    assert!(s.banned.is_empty() && s.trying.is_none(), "{s:?}");
    s.trying = Some(Networks::Graphics);
    s.look_back();
    assert_eq!(s.banned, [Networks::Graphics]);
    s.look_back();
    assert_eq!(s.banned, [Networks::Graphics]);
    // A note of an older version is still understood.
    let old: Stored = serde_json::from_str(r#"{"key": "a", "tuning": null, "tries": 2, "trying": "graphics", "banned": []}"#).unwrap();
    assert_eq!((old.tries, old.falls), (2, 0));
}

/// The answer would be kept for good, without the networks that were stopped.
#[test]
fn stopping_the_last_step_leaves_no_answer() {
    let mut bench = Fake { processor: vec![(Networks::Matrix, Outcome::Works(35.0))], approved: Some(Outcome::Fails), ..Fake::default() };
    let last = Cell::new(0.0);
    find(&mut bench, &Spec::built_in(), &mut |_| {}, &mut |p| { last.set(p); ControlFlow::Continue(()) }).unwrap();
    let after = bench.asked.iter().position(|a| a.contains("Approved")).unwrap();
    assert!(after > 0 && last.get() > 0.9, "nobody was asked after the last step, only at {}", last.get());
}

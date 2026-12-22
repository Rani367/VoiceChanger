//! What happens before somebody speaks: the first engine, the start-up test, and the user's own speech.

mod common;

use common::*;
use std::{
    ops::ControlFlow,
    sync::{Arc, Mutex, atomic::{AtomicBool, AtomicUsize, Ordering::*}},
    time::Duration,
};
use vc_core::{Command::*, codec, level, state::Progress, store::Scratch, testing::{Knobs, ToneStudio, speech}};
use vc_voice::*;

/// A studio with a start-up test of its own, which takes as long as the test wants.
#[derive(Default)]
struct Slow {
    tones: ToneStudio,
    /// The start-up test does not end by itself.
    endless: AtomicBool,
    /// It has an answer from an earlier start.
    known: AtomicBool,
    fails: AtomicBool,
    begun: AtomicUsize,
    /// Tests that run now.
    runs: AtomicUsize,
    speaker: Mutex<Vec<f32>>,
}

impl Studio for Slow {
    fn voices(&self) -> Arc<[Arc<Voice>]> {
        self.tones.voices()
    }
    fn live(&self, q: Quality) -> Result<Box<dyn LiveEngine>> {
        self.tones.live(q)
    }
    fn live_larger(&self, q: Quality, step: usize) -> Result<Option<Box<dyn LiveEngine>>> {
        self.tones.live_larger(q, step)
    }
    fn tune(&self, progress: &mut dyn FnMut(f32) -> ControlFlow<()>) -> Result<Option<[f32; 3]>> {
        if self.known.load(Relaxed) {
            return Ok(Some([0.25, 0.375, 0.75]));
        }
        self.begun.fetch_add(1, Relaxed);
        self.runs.fetch_add(1, Relaxed);
        let mut stopped = progress(0.0).is_break();
        while self.endless.load(Relaxed) && !stopped {
            std::thread::sleep(Duration::from_micros(200));
            stopped = progress(0.5).is_break();
        }
        self.runs.fetch_sub(1, Relaxed);
        match stopped {
            true => Err(VoiceError::Cancelled),
            false if self.fails.load(Relaxed) => Err(VoiceError::Internal("no engine works".into())),
            false => {
                self.known.store(true, Relaxed);
                Ok(Some([0.25, 0.375, 0.75]))
            }
        }
    }
    fn know_speaker(&self, speech: &[f32]) {
        *self.speaker.lock().unwrap() = speech.to_vec();
    }
    fn file(&self) -> Result<Box<dyn FileEngine>> {
        self.tones.file()
    }
    fn clone_voice(&self, audio: &[f32], rate: u32, info: VoiceInfo) -> Result<Voice> {
        self.tones.clone_voice(audio, rate, info)
    }
    fn blend(&self, parts: &[(Arc<Voice>, f32)], info: VoiceInfo) -> Result<Voice> {
        self.tones.blend(parts, info)
    }
}

fn rig(dir: &Arc<Scratch>, studio: &Arc<Slow>) -> Rig {
    let knobs: Arc<Knobs> = studio.tones.knobs.clone();
    let r = Rig::build(dir.clone(), studio.clone(), knobs);
    r.sim.plug(sink());
    r.sim.plug(output(PHONES));
    r
}

/// The engine is ready before anybody presses Start, with the voice of last time or without any.
#[test]
fn start_answers_at_once() {
    let (dir, studio) = (Arc::new(Scratch::new("ready")), Arc::new(Slow::default()));
    let mut r = rig(&dir, &studio);
    r.say(hum(60));
    r.settle();
    let built = r.knobs.built.load(Relaxed);
    assert!(built >= 1 && !r.state().live.on && r.state().live.loading.is_none(), "{:?}", r.state().live);
    // Nothing more can be loaded, and nothing more has to be.
    r.knobs.fail.store(true, Relaxed);
    r.send(Choose(voice(4)));
    r.run(0.04);
    assert_eq!(r.state().live.loading, None);
    r.send(Power(true));
    r.run(0.04);
    assert_eq!((r.state().live.voice.clone(), r.state().live.loading.clone()), (Some(voice(4)), None));
    r.run(0.46);
    let (x, delay) = (r.others(), r.state().live.delay_ms.unwrap() as usize);
    let first = x.iter().position(|v| v.abs() > 1e-3).unwrap() / 48;
    println!("the first sound comes {first} ms after the output has opened, the delay is {delay} ms");
    assert!(first < delay + 100, "{first} ms");
    assert_eq!((who(&x[x.len() - 9600..]), r.knobs.built.load(Relaxed)), (Some(4), built));
    r.knobs.fail.store(false, Relaxed);
    r.send(FinishFirstRun);
    r.send(Power(false));
    r.run(1.0);
    r.settle();
    r.manual.quit();

    // The voice of last time.
    let mut r = rig(&dir, &studio);
    r.say(hum(60));
    r.settle();
    r.send(Power(true));
    r.run(0.04);
    assert_eq!(r.state().live.voice, Some(voice(4)));
}

/// Without a choice there is an engine, but no voice: others hear nothing.
#[test]
fn an_engine_without_a_choice_stays_silent() {
    let (dir, studio) = (Arc::new(Scratch::new("nobody")), Arc::new(Slow::default()));
    let mut r = rig(&dir, &studio);
    r.say(hum(60));
    r.settle();
    r.send(Power(true));
    r.run(1.0);
    assert!(r.others().iter().all(|v| *v == 0.0));
    assert_eq!((r.state().live.voice.clone(), r.state().live.loading.clone()), (None, None));
    let built = r.knobs.built.load(Relaxed);
    r.send(Choose(voice(6)));
    r.run(0.5);
    let x = r.others();
    assert_eq!((who(&x[x.len() - 9600..]), r.knobs.built.load(Relaxed)), (Some(6), built));
}

/// The start-up test runs while nobody speaks and is shown only while it runs. It stops when somebody wants to
/// speak, and comes back when it is quiet again.
#[test]
fn the_computer_is_measured_in_a_quiet_moment() {
    let (dir, studio) = (Arc::new(Scratch::new("quiet")), Arc::new(Slow::default()));
    studio.endless.store(true, Relaxed);
    let mut r = rig(&dir, &studio);
    r.patient = false;
    r.say(hum(300));
    let measuring = |r: &Rig| r.state().quality.measuring;
    r.run(1.0);
    assert!(!measuring(&r) && studio.begun.load(Relaxed) == 0, "the first engine comes first");
    let s = r.until("measuring", |s| s.quality.measuring);
    assert!(s.quality.loads.is_none() && !s.quality.failed);
    assert_eq!((s.quality.now, s.quality.automatic), (Quality::Best, true), "the careful choice until then");

    r.send(Choose(voice(2)));
    r.send(Power(true));
    r.run(0.04);
    assert!(!measuring(&r));
    r.until("stopped", |_| studio.runs.load(Relaxed) == 0);
    r.until("live", |s| s.live.silent.is_none());
    let begun = studio.begun.load(Relaxed);
    r.run(30.0);
    assert_eq!((studio.begun.load(Relaxed), measuring(&r)), (begun, false), "measured while a voice is live");
    // Asking for it does not change that.
    r.send(SetQuality(None));
    r.run(5.0);
    assert_eq!((studio.begun.load(Relaxed), measuring(&r), r.state().quality.failed), (begun, false, false));

    r.send(Power(false));
    r.until("again", |s| s.quality.measuring);
    // Counted before the answer: the next engine may be there before this thread looks.
    let built = r.knobs.built.load(Relaxed);
    studio.endless.store(false, Relaxed);
    let s = r.until("measured", |s| s.quality.loads.is_some());
    assert_eq!((s.quality.loads, s.quality.now, s.quality.measuring), (Some([25, 38, 75]), Quality::Balanced, false));
    // The engine that was ready did not know the answer yet.
    r.settle();
    r.run(1.0);
    r.settle();
    assert!(r.knobs.built.load(Relaxed) > built);
    r.send(FinishFirstRun);
    r.run(1.0);
    r.settle();
    r.manual.quit();

    // At the next start the answer is there: nothing is measured or shown, and no engine is built twice.
    let (begun, built) = (studio.begun.load(Relaxed), r.knobs.built.load(Relaxed));
    let mut r = rig(&dir, &studio);
    for _ in 0..300 {
        r.run(0.02);
        assert!(!measuring(&r));
    }
    r.settle();
    assert_eq!((studio.begun.load(Relaxed), r.knobs.built.load(Relaxed)), (begun, built + 1));
    assert_eq!((r.state().quality.now, r.state().quality.loads), (Quality::Balanced, Some([25, 38, 75])));
}

#[test]
fn a_test_that_fails_is_not_repeated_for_ever() {
    let (dir, studio) = (Arc::new(Scratch::new("no-answer")), Arc::new(Slow::default()));
    studio.fails.store(true, Relaxed);
    let mut r = rig(&dir, &studio);
    r.until("failed", |s| s.quality.failed);
    r.run(30.0);
    assert_eq!((studio.begun.load(Relaxed), r.state().quality.measuring, r.state().quality.loads), (1, false, None));
    studio.fails.store(false, Relaxed);
    r.send(SetQuality(None));
    r.until("asked for", |s| s.quality.loads.is_some() && !s.quality.failed);
}

/// Engines hear how the user speaks before the first sound: from the line that was read last, cleaned, at this start
/// and at every later one. "Delete everything" takes it away.
#[test]
fn the_engine_knows_the_user() {
    let (dir, studio) = (Arc::new(Scratch::new("know")), Arc::new(Slow::default()));
    let mut r = rig(&dir, &studio);
    r.settle();
    assert!(studio.speaker.lock().unwrap().is_empty());
    let read = |r: &mut Rig, hz: f32, seconds: f32| {
        let (n, noise) = (r.state().takes.len(), vc_audio::sim::Rng::new(3));
        let mut noise = noise;
        r.send(ReadLine);
        r.run(0.4);
        // Quiet, and in a noisy room.
        r.say(speech(hz, seconds, 0.05, 1).into_iter().chain(vec![0.0; 96_000]).map(|x| x + 0.0008 * noise.gauss() as f32).collect());
        r.until("read", |s| s.takes.len() > n && s.takes[0].versions.iter().all(|v| v.progress == Progress::Done));
        r.settle();
    };
    let built = r.knobs.built.load(Relaxed);
    read(&mut r, 120.0, 7.0);
    let known = studio.speaker.lock().unwrap().clone();
    let seconds = known.len() as f32 / 48_000.0;
    let speaks = level::db(level::rms(&known));
    println!("{seconds:.1} s at {speaks:.0} dBFS");
    assert!((3.0..=5.0).contains(&seconds) && (-29.0..-19.0).contains(&speaks), "{seconds} s at {speaks} dBFS");
    assert!(r.knobs.built.load(Relaxed) > built, "the engine that was ready had not heard it");
    let file = r.data("speaker.wav");
    let kept = codec::read(&file, |_| true).unwrap();
    assert_eq!((kept.rate, kept.samples.len()), (48_000, known.len()));

    // The latest line counts.
    read(&mut r, 200.0, 6.0);
    let newer = studio.speaker.lock().unwrap().clone();
    assert_ne!(newer, known);
    r.send(FinishFirstRun);
    r.run(1.0);
    r.settle();
    r.manual.quit();

    studio.speaker.lock().unwrap().clear();
    let built = studio.tones.knobs.built.load(Relaxed);
    let mut r = rig(&dir, &studio);
    r.settle();
    let again = studio.speaker.lock().unwrap().clone();
    assert!(again.len() == newer.len() && again.iter().zip(&newer).all(|(a, b)| (a - b).abs() < 1e-3));
    assert_eq!(studio.tones.knobs.built.load(Relaxed), built + 2, "one for somebody in a hurry, and one that knows the user");

    std::fs::write(r.data("speaker.0123456789abcdef.tmp"), b"left by a crash").unwrap();
    r.send(Erase);
    r.run(0.5);
    r.settle();
    r.manual.quit();
    assert!(!file.exists() && std::fs::read_dir(dir.path()).unwrap().next().is_none(), "something is left");
}

/// What the voice needed beside the user's other programs is there from the first word on at the next start, and it goes
/// back when it is not needed any more.
#[test]
fn the_next_start_remembers_the_step() {
    let (dir, studio) = (Arc::new(Scratch::new("step")), Arc::new(Slow::default()));
    studio.known.store(true, Relaxed);
    let mut r = rig(&dir, &studio);
    r.knobs.elastic.store(true, Relaxed);
    r.say(speech(140.0, 200.0, 0.3, 1));
    r.go_live(3);
    let usual = r.state().live.delay_ms.unwrap();
    for _ in 0..40 {
        r.knobs.late.fetch_add(1, Relaxed);
        r.run(0.08);
    }
    assert_eq!(r.state().live.step, 1);
    r.send(FinishFirstRun);
    r.send(Power(false));
    r.run(1.0);
    r.settle();
    r.manual.quit();

    let mut r = rig(&dir, &studio);
    r.say(speech(140.0, 200.0, 0.3, 1));
    r.settle();
    r.send(Power(true));
    r.run(1.0);
    assert_eq!((r.state().live.step, r.state().live.delay_ms), (1, Some(usual + 40)));
    r.run(75.0);
    assert_eq!((r.state().live.step, r.state().live.delay_ms), (0, Some(usual)));
    assert!(r.state().notices.is_empty(), "{:?}", r.state().notices);
}

/// Reading a line while the voice is live must not take the engine away from it.
#[test]
fn reading_while_live_goes_on_with_the_same_engine() {
    let (dir, studio) = (Arc::new(Scratch::new("both")), Arc::new(Slow::default()));
    studio.known.store(true, Relaxed);
    let mut r = rig(&dir, &studio);
    r.settle();
    r.run(4.0);
    r.settle();
    r.go_live(3);
    let built = r.knobs.built.load(Relaxed);
    r.send(ReadLine);
    r.run(0.4);
    r.say(speech(130.0, 6.0, 0.3, 1).into_iter().chain(vec![0.0; 96_000]).chain(hum(30)).collect());
    r.until("read", |s| s.takes.first().is_some_and(|t| t.versions.len() == 6 && t.versions.iter().all(|v| v.progress == Progress::Done)));
    r.run(2.0);
    assert!(!studio.speaker.lock().unwrap().is_empty());
    r.forget();
    r.run(0.5);
    assert_eq!((who(&r.others()), r.knobs.built.load(Relaxed)), (Some(3), built));
    // Now somebody who is off gets one that has heard the line.
    r.send(Power(false));
    r.run(0.5);
    r.settle();
    assert_eq!(r.knobs.built.load(Relaxed), built + 1);
    r.send(Power(true));
    r.run(1.0);
    r.forget();
    r.run(0.3);
    assert_eq!((who(&r.others()), r.knobs.built.load(Relaxed)), (Some(3), built + 1));
}

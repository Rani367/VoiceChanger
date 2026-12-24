//! The live engine from outside: no allocation while it runs, honest delay, smooth changes, no way out for
//! the original voice. Needs the model folder; without it the tests say so and pass.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    path::PathBuf,
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering::*},
    },
};
use vc_voice::{
    LiveEngine, Params, Quality, Studio, Voice, VoiceData, VoiceError,
    mock::MockStudio,
    runtime::{Places, Runtime},
    rvc::{ENGINE, Options, Plan, Rvc, RvcLive, Threshold},
};

/// Counts what the whole process allocates while `WATCH` is set. ONNX Runtime uses its own allocator.
struct Counter;
static WATCH: AtomicBool = AtomicBool::new(false);
static COUNT: AtomicUsize = AtomicUsize::new(0);

// SAFETY: passes everything on to the system's allocator.
unsafe impl GlobalAlloc for Counter {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        COUNT.fetch_add(WATCH.load(Relaxed) as usize, Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        COUNT.fetch_add(WATCH.load(Relaxed) as usize, Relaxed);
        unsafe { System.dealloc(p, l) }
    }
}
#[global_allocator]
static ALLOCATOR: Counter = Counter;

/// One test at a time: they share the computer's matrix unit and the counter.
static TURN: Mutex<()> = Mutex::new(());

static RVC: LazyLock<Option<Rvc>> = LazyLock::new(|| {
    let places = Places::of_project().ok()?;
    if !places.models.join("rvc/weights.bin").exists() {
        return None;
    }
    Some(Rvc::open(Runtime::open(places, || {}).unwrap()).unwrap())
});

/// Every test that cannot run says so.
fn no_models() -> bool {
    if RVC.is_none() {
        println!("SKIPPED: no models");
    }
    RVC.is_none()
}

fn voice(row: usize) -> Arc<Voice> {
    let info = MockStudio::default().voices()[0].info.clone();
    let vector = RVC.as_ref().unwrap().speaker(row).unwrap().clone();
    Arc::new(Voice { info, data: VoiceData { engine: ENGINE.into(), vectors: vec![vector] } })
}

/// 1.2 s of real speech at 48 kHz: the input of the recorded stream.
fn speech() -> Vec<f32> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/golden/rvc/stream.npz");
    let file = std::fs::read(path).unwrap();
    let at = file.windows(9).position(|w| w == b"input.npy").unwrap() + 9;
    let header = at + file[at..].windows(6).position(|w| w == b"\x93NUMPY").unwrap();
    let data = header + 10 + u16::from_le_bytes([file[header + 8], file[header + 9]]) as usize;
    file[data..data + 4 * 57_600].as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect()
}

/// `wait` is in frames of 10 ms; a patient engine waits for its results.
fn engine(q: Quality, wait: usize, patient: bool) -> RvcLive {
    let rvc = RVC.as_ref().unwrap();
    let mut e = rvc.live_with(&Plan { wait, ..rvc.guess(q) }, Options { gate: Threshold::Fixed(-60.0), patient, ..Options::default() }).unwrap();
    e.set_voice(&voice(80)).unwrap();
    e.may_wait(vec![Some(wait), Some(wait + 4)]);
    e
}

/// 10 ms.
const HOP: usize = 480;
const QUALITIES: [Quality; 3] = [Quality::Fastest, Quality::Balanced, Quality::Best];

fn run(e: &mut RvcLive, x: &[f32]) -> Vec<f32> {
    let mut y = vec![0.0; x.len() / e.block() * e.block()];
    x.chunks_exact(e.block()).zip(y.chunks_exact_mut(e.block())).for_each(|(x, y)| e.process(x, y));
    y
}

fn level(x: &[f32]) -> f32 {
    10.0 * (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).max(1e-20).log10()
}

#[test]
fn nothing_is_allocated_after_warm_up() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    if no_models() {
        return;
    }
    let (a, b, x) = (voice(80), voice(50), speech());
    // In time, and hopelessly late.
    for patient in [true, false] {
        let mut e = engine(Quality::Best, 5, patient);
        e.warm_up().unwrap();
        e.set_voice(&a).unwrap();
        let mut y = vec![0.0; e.block()];
        WATCH.store(true, SeqCst);
        for (i, x) in x.chunks_exact(e.block()).enumerate() {
            if i == 60 {
                e.set_voice(&b).unwrap();
                e.set_params(Params { semitones: 5.0, expression: 0.5 });
            }
            if i == 70 {
                assert!(e.change_step(1));
            }
            if i == 90 {
                assert!(e.change_step(0));
            }
            if i == 80 {
                assert!(e.change_voice(&a).is_some());
            }
            if i == 100 {
                e.reset();
            }
            e.process(x, &mut y);
        }
        WATCH.store(false, SeqCst);
        let n = COUNT.swap(0, SeqCst);
        println!("{n} allocations in 1.2 s of sound, patient {patient}, {} misses", e.misses());
        assert_eq!(n, 0);
    }
}

#[test]
fn overload_gives_silence_and_never_a_wait_or_the_original() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    if no_models() {
        return;
    }
    let mut e = engine(Quality::Best, 5, false);
    e.warm_up().unwrap();
    let x = speech();
    // 1.2 s of sound at once: impossible.
    let started = std::time::Instant::now();
    let y = run(&mut e, &x);
    let took = started.elapsed().as_secs_f32();
    println!("{:.1} ms for 1.2 s of sound, {} blocks missed, level {:.0} dBFS", 1000.0 * took, e.misses(), level(&y));
    assert!(took < 0.3 && e.misses() >= 10 && level(&y) < level(&x) - 20.0);

    // The same at the right pace afterwards: the engine recovers, and its delay has not changed.
    e.reset();
    let before = e.misses();
    let mut z = vec![0.0; x.len()];
    let start = std::time::Instant::now();
    for (i, (x, z)) in x.as_chunks::<480>().0.iter().zip(z.as_chunks_mut::<480>().0).enumerate() {
        // Slower than real time, so that a busy computer does not matter.
        std::thread::sleep((start + std::time::Duration::from_millis(40 * i as u64)).saturating_duration_since(std::time::Instant::now()));
        e.process(x, z);
    }
    let right = run(&mut engine(Quality::Best, 5, true), &x);
    let error = level(&z.iter().zip(&right).map(|(a, b)| a - b).collect::<Vec<_>>());
    println!("afterwards {} missed, level {:.0} dBFS, {error:.0} dBFS from the patient engine", e.misses() - before, level(&z));
    if e.misses() == before {
        // The noise is another one, because the lost blocks drew some.
        assert!(level(&z) > level(&right) - 1.0 && error < level(&right) - 3.0);
    }
}

#[test]
fn silence_costs_nothing_and_speech_comes_back() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    if no_models() {
        return;
    }
    let mut e = engine(Quality::Best, 0, true);
    let x = speech();
    run(&mut e, &x);
    let pause = run(&mut e, &[0.0; 48_000]);
    assert!(pause[43_200..].iter().all(|v| *v == 0.0) && e.times().work() == 0.0);
    let again = run(&mut e, &x);
    println!("before the pause {:.1} dBFS, after it {:.1} dBFS", level(&x), level(&again));
    assert!(level(&again) > -35.0 && e.times().work() > 0.0);
}

#[test]
fn the_users_own_speech_is_only_the_start() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    if no_models() {
        return;
    }
    let mut e = engine(Quality::Best, 0, true);
    let x = speech();
    let plain = run(&mut e, &x);
    e.prime(&[&x[..], &x[..]].concat()).unwrap();
    let silence = run(&mut e, &[0.0; 24_000]);
    assert!(level(&silence) < -90.0, "nothing of it can be heard: {:.0} dBFS", level(&silence));
    // Every new stream starts from the same state.
    let mut same = [0.0; 2];
    for s in &mut same {
        e.reset();
        *s = level(&run(&mut e, &x));
    }
    println!("level without {:.1} dBFS, with earlier speech {same:.1?} dBFS", level(&plain));
    assert!((same[0] - same[1]).abs() < 1.0 && (same[0] - level(&plain)).abs() < 3.0);
}

#[test]
fn delay_is_what_it_says() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    if no_models() {
        return;
    }
    // Loudness per millisecond, smoothed over 20 ms, in a logarithm that ignores the noise floor.
    let contour = |x: &[f32]| -> Vec<f32> {
        let p: Vec<f32> = x.chunks(48).map(|c| c.iter().map(|v| v * v).sum::<f32>() / 48.0).collect();
        p.windows(20).map(|w| (w.iter().sum::<f32>() / 20.0 + 1e-5).ln()).collect()
    };
    for (q, wait) in QUALITIES.into_iter().zip([0, 3, 9]) {
        let mut e = engine(q, wait, true);
        let n = e.block();
        let mut x = [speech(), vec![0.0; e.latency()]].concat();
        x.resize(x.len().next_multiple_of(n), 0.0);
        let y = run(&mut e, &x);
        let (a, b) = (contour(&x), contour(&y));
        let alike = |lag: usize| {
            let (a, b) = (&a[..a.len() - lag], &b[lag..]);
            let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len() as f32;
            let (ma, mb) = (mean(a), mean(b));
            let (mut ab, mut aa, mut bb) = (0.0, 0.0, 0.0);
            a.iter().zip(b).for_each(|(x, y)| (ab, aa, bb) = (ab + (x - ma) * (y - mb), aa + (x - ma).powi(2), bb + (y - mb).powi(2)));
            ab / (aa * bb).sqrt()
        };
        let best = (0..260).max_by(|a, b| alike(*a).total_cmp(&alike(*b))).unwrap();
        println!("{q:?}: says {} ms, loudness fits best at {best} ms, correlation {:.3}", e.latency() / 48, alike(best));
        assert!(alike(best) > 0.85 && best.abs_diff(e.latency() / 48) <= 8);
    }
}

#[test]
fn a_new_stream_starts_from_nothing() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    if no_models() {
        return;
    }
    for q in [Quality::Balanced, Quality::Best] {
        let mut e = engine(q, 5, true);
        let x = speech();
        run(&mut e, &x);
        e.reset();
        // Silence after loud speech: nothing of the old stream may come out.
        let silence = vec![0.0; 60 * e.block()];
        let quiet = run(&mut e, &silence);
        println!("{q:?}: {:.0} dBFS after a restart into silence", level(&quiet));
        assert!(level(&quiet) < -90.0);
    }
}

#[test]
fn broken_samples_do_not_stay() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    if no_models() {
        return;
    }
    let mut e = engine(Quality::Best, 0, true);
    let mut x = speech();
    (x[5000], x[5001], x[9000]) = (f32::NAN, f32::INFINITY, f32::NEG_INFINITY);
    let y = run(&mut e, &x);
    assert!(y.iter().all(|v| v.is_finite() && v.abs() < 1.5));
    assert!(level(&y[28_800..]) > -40.0);
}

/// Key presses while nobody speaks: the networks make a voice of them, and nobody hears it. Speech stays as it was.
#[test]
fn only_speech_comes_out() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    if no_models() {
        return;
    }
    // A stroke is a click and a short ring at 310 and 1900 Hz, five times a second, as loud as speech.
    let ring = |t: f32, hz: f32, seconds: f32| (std::f32::consts::TAU * hz * t).sin() * (-t / seconds).exp();
    let keys: Vec<f32> = (0..3 * 48_000).map(|i| (i % 9_600) as f32 / 48_000.0).map(|t| 0.25 * ring(t, 310.0, 0.02) + 0.2 * ring(t, 1900.0, 0.004)).collect();
    let (speech, pause) = (speech(), vec![0.0; 28_800]);
    let mut x = [&pause[..], &speech, &pause, &keys, &pause, &speech, &pause].concat();
    x.iter_mut().enumerate().for_each(|(i, x)| *x += 3e-4 * (i as f32 * 12.9898).sin());
    let from = 2 * pause.len() + speech.len();
    let to = from + keys.len();
    for q in QUALITIES {
        let [with, without] = [true, false].map(|guard| {
            let rvc = RVC.as_ref().unwrap();
            let mut e = rvc.live_with(&Plan { wait: 5, ..rvc.guess(q) }, Options { guard, patient: true, ..Options::default() }).unwrap();
            e.set_voice(&voice(80)).unwrap();
            e.convert_all(&x, |_| true).unwrap()
        });
        println!("{q:?}: keys come out at {:.0} dBFS, with the guard at {:.0}", level(&without[from..to]), level(&with[from..to]));
        assert!(level(&without[from..to]) > -40.0, "the networks are quiet by themselves, so this shows nothing");
        assert!(with[from..to].iter().all(|y| *y == 0.0));
        // Both times it is spoken. The recording begins with the rest of a consonant, and its first word 160 ms later.
        for at in [pause.len(), to + pause.len()] {
            let softer: Vec<usize> = (16..speech.len() / HOP).filter(|i| level(&x[at + i * HOP..][..HOP]) > -40.0 && level(&with[at + i * HOP..][..HOP]) < level(&without[at + i * HOP..][..HOP]) - 6.0).collect();
            println!("{q:?}: hops of the word at {at} that are lost: {softer:?}");
            assert!(softer.is_empty());
        }
    }
}

/// How much rougher the first millisecond of a block is than the middle one of all its milliseconds: about 1
/// without clicks. Roughness is the largest second difference, averaged over all blocks as a logarithm.
fn clicks(y: &[f32], block: usize) -> f32 {
    let rough = |at: usize| y[at.max(2) - 2..at + 48].windows(3).map(|w| (w[2] - 2.0 * w[1] + w[0]).abs()).fold(1e-4, f32::max).ln();
    let mut slots: Vec<f32> = (0..block / 48).map(|s| (0..y.len() / block).map(|b| rough(b * block + s * 48)).sum::<f32>() / (y.len() / block) as f32).collect();
    let first = slots[0];
    slots.sort_by(f32::total_cmp);
    (first - slots[slots.len() / 2]).exp()
}

#[test]
fn changing_voice_pitch_and_expression_does_not_click() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    if no_models() {
        return;
    }
    let voices = [(voice(80), 0.0, 0.0), (voice(50), 12.0, 1.0), (voice(2), -5.0, -1.0)];
    let x = [speech(), speech(), speech()].concat();
    for q in [Quality::Balanced, Quality::Best] {
        let mut e = engine(q, 0, true);
        let (hop, n) = (e.block(), e.format().block * e.block());
        let mut y = vec![0.0; x.len()];
        // Another voice, pitch and expression at every block.
        for (i, (x, y)) in x.chunks_exact(hop).zip(y.chunks_exact_mut(hop)).enumerate() {
            let (voice, semitones, expression) = &voices[i / e.format().block % 3];
            e.set_voice(voice).unwrap();
            e.set_params(Params { semitones: *semitones, expression: *expression });
            e.process(x, y);
        }
        // The first block comes out with the last frame of the first input.
        y.drain(..n - hop);
        y.truncate(y.len() / n * n);
        let changing = clicks(&y, n);
        // The same sound with a small jump at every border, to show that the measure sees one.
        y.chunks_exact_mut(2 * n).for_each(|two| two[..n].iter_mut().for_each(|v| *v += 0.02));
        println!("{q:?}: roughness at the borders {changing:.2}, with jumps of 0.02 {:.2}", clicks(&y, n));
        assert!(changing < 1.4 && clicks(&y, n) > 2.0);
    }
}

/// A voice that changes while sound flows is heard from the sample on that the engine names, and not before.
#[test]
fn a_change_of_voice_is_heard_when_it_says() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    if no_models() {
        return;
    }
    let (x, other) = (speech(), voice(50));
    for (q, wait) in [(Quality::Best, 5), (Quality::Balanced, 0), (Quality::Best, 0)] {
        let same = run(&mut engine(q, wait, true), &x);
        // At the start of a block, in the middle, and just before the end.
        for at in [32, 35, 39] {
            let mut e = engine(q, wait, true);
            let mut y = run(&mut e, &x[..at * HOP]);
            let lag = e.change_voice(&other).unwrap();
            y.extend(run(&mut e, &x[at * HOP..]));
            let first = same.iter().zip(&y).position(|(a, b)| a != b).unwrap();
            println!("{q:?}, wait {wait}: changed at {at}, heard after {} ms, as said: {} ms", (first - at * HOP) as f32 / 48.0, lag as f32 / 48.0);
            assert!(lag <= e.latency() && (at * HOP + lag..at * HOP + lag + HOP).contains(&first));
        }
    }
}

#[test]
fn a_voice_of_another_engine_is_refused() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    if no_models() {
        return;
    }
    let mut e = engine(Quality::Best, 0, true);
    assert!(matches!(e.set_voice(&MockStudio::default().voices()[0]), Err(VoiceError::Unsupported(_))));
    assert!(e.change_voice(&MockStudio::default().voices()[0]).is_none());
}

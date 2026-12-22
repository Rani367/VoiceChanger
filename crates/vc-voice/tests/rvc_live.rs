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
    rvc::{ENGINE, Rvc, RvcLive, Setting, Threshold},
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
    if !places.models.join("rvc/content.onnx").exists() {
        println!("SKIPPED: no models in {}", places.models.display());
        return None;
    }
    Some(Rvc::open(Runtime::open(places, || {}).unwrap()).unwrap())
});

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

fn engine(s: Setting) -> RvcLive {
    let mut e = RVC.as_ref().unwrap().live_for_test(s, Threshold::Fixed(-60.0), None).unwrap();
    e.set_voice(&voice(80)).unwrap();
    e
}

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
    let Some(rvc) = RVC.as_ref() else { return };
    let (a, b, x) = (voice(80), voice(50), speech());
    let best = rvc.spec().best;
    for s in [Setting { pipeline: true, ..rvc.spec().fastest }, Setting { pipeline: false, ..best }] {
        let mut e = rvc.live_for_test(s, Threshold::Automatic, None).unwrap();
        e.warm_up().unwrap();
        e.set_voice(&a).unwrap();
        let mut y = vec![0.0; e.block()];
        WATCH.store(true, SeqCst);
        for (i, x) in x.chunks_exact(e.block()).take(12).enumerate() {
            if i == 6 {
                e.set_voice(&b).unwrap();
                e.set_params(Params { semitones: 5.0, expression: 0.5 });
            }
            e.process(x, &mut y);
        }
        e.reset();
        e.process(&x[..e.block()], &mut y);
        WATCH.store(false, SeqCst);
        let n = COUNT.swap(0, SeqCst);
        println!("{n} allocations in 13 blocks, pipeline {}", s.pipeline);
        assert_eq!(n, 0);
    }
}

#[test]
fn delay_is_what_it_says() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let Some(rvc) = RVC.as_ref() else { return };
    // Loudness per millisecond, smoothed over 20 ms, in a logarithm that ignores the noise floor.
    let contour = |x: &[f32]| -> Vec<f32> {
        let p: Vec<f32> = x.chunks(48).map(|c| c.iter().map(|v| v * v).sum::<f32>() / 48.0).collect();
        p.windows(20).map(|w| (w.iter().sum::<f32>() / 20.0 + 1e-5).ln()).collect()
    };
    for q in [Quality::Fastest, Quality::Balanced, Quality::Best] {
        let mut e = engine(rvc.spec().setting(q));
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
        let best = (0..200).max_by(|a, b| alike(*a).total_cmp(&alike(*b))).unwrap();
        println!("{q:?}: says {} ms, loudness fits best at {best} ms, correlation {:.3}", e.latency() / 48, alike(best));
        assert!(alike(best) > 0.85 && best.abs_diff(e.latency() / 48) <= 8);
    }
}

#[test]
fn a_new_stream_starts_from_nothing() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let Some(rvc) = RVC.as_ref() else { return };
    for q in [Quality::Balanced, Quality::Best] {
        let mut e = engine(rvc.spec().setting(q));
        let x = speech();
        run(&mut e, &x);
        e.reset();
        // Silence after loud speech: nothing of the old stream may come out.
        let silence = vec![0.0; 6 * e.block()];
        let quiet = run(&mut e, &silence);
        println!("{q:?}: {:.0} dBFS after a restart into silence", level(&quiet));
        assert!(level(&quiet) < -90.0);
    }
}

#[test]
fn broken_samples_do_not_stay() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let Some(rvc) = RVC.as_ref() else { return };
    let mut e = engine(rvc.spec().best);
    let mut x = speech();
    (x[5000], x[5001], x[9000]) = (f32::NAN, f32::INFINITY, f32::NEG_INFINITY);
    let y = run(&mut e, &x);
    assert!(y.iter().all(|v| v.is_finite() && v.abs() < 1.5));
    assert!(level(&y[28_800..]) > -40.0);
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
    let Some(rvc) = RVC.as_ref() else { return };
    let voices = [(voice(80), 0.0, 0.0), (voice(50), 12.0, 1.0), (voice(2), -5.0, -1.0)];
    let x = [speech(), speech(), speech()].concat();
    for q in [Quality::Balanced, Quality::Best] {
        let mut e = engine(rvc.spec().setting(q));
        let n = e.block();
        let mut y = vec![0.0; x.len()];
        // Another voice, pitch and expression at every block.
        for (i, (x, y)) in x.chunks_exact(n).zip(y.chunks_exact_mut(n)).enumerate() {
            let (voice, semitones, expression) = &voices[i % 3];
            e.set_voice(voice).unwrap();
            e.set_params(Params { semitones: *semitones, expression: *expression });
            e.process(x, y);
        }
        let changing = clicks(&y, n);
        // The same sound with a small jump at every border, to show that the measure sees one.
        y.chunks_exact_mut(2 * n).for_each(|two| two[..n].iter_mut().for_each(|v| *v += 0.02));
        println!("{q:?}: roughness at the borders {changing:.2}, with jumps of 0.02 {:.2}", clicks(&y, n));
        assert!(changing < 1.4 && clicks(&y, n) > 2.0);
    }
}

#[test]
fn a_voice_of_another_engine_is_refused() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let Some(rvc) = RVC.as_ref() else { return };
    let mut e = engine(rvc.spec().best);
    assert!(matches!(e.set_voice(&MockStudio::default().voices()[0]), Err(VoiceError::Unsupported(_))));
}

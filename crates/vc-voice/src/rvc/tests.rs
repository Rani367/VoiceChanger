//! Every step against vectors that the Python references recorded, and whole engines against their recorded streams:
//! the approved engine (`tools/ml/rvc/golden.py`) and the fast one (`tools/ml/fast/golden_fast.py`). Each test prints
//! the largest error and fails above a limit.
//!
//! Tests that need the networks pass without testing anything where the model folders are missing, and say so.

use super::{
    approved::spec::{Role as OldRole, Setting},
    controls::{Glide, Melody},
    dsp::*,
    gate::*,
    spec::{BINS, HOP48, MELS},
    stage::Chain,
    *,
};
use crate::{LiveEngine, Params, Studio, mock::MockStudio, runtime::Places};
use std::{path::{Path, PathBuf}, sync::LazyLock};

/// Arrays of one `.npz` file, as `f64`.
struct Golden(std::collections::HashMap<String, (Vec<usize>, Vec<f64>)>);

fn golden_file(path: &Path) -> Golden {
    let file = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let values = |a: &npy::Array| match a.kind {
        "<f4" => a.f32().unwrap().into_iter().map(f64::from).collect(),
        "<f8" => a.data.as_chunks::<8>().0.iter().map(|b| f64::from_le_bytes(*b)).collect(),
        "<i8" => a.data.as_chunks::<8>().0.iter().map(|b| i64::from_le_bytes(*b) as f64).collect(),
        "|b1" => a.data.iter().map(|b| f64::from(*b)).collect(),
        other => panic!("{other}"),
    };
    Golden(npy::unpack(&file).unwrap().into_iter().map(|(k, a)| (k, (a.shape.clone(), values(&a)))).collect())
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}
fn golden(name: &str) -> Golden {
    golden_file(&root().join("testdata/golden/rvc").join(name).with_extension("npz"))
}

impl Golden {
    fn shape(&self, k: &str) -> Vec<usize> {
        self.0[k].0.clone()
    }
    fn f64(&self, k: &str) -> &[f64] {
        &self.0[k].1
    }
    fn f32(&self, k: &str) -> Vec<f32> {
        self.f64(k).iter().map(|v| *v as f32).collect()
    }
}

/// Fails if any value is further away than `limit`; prints the largest distance.
fn close(what: &str, got: &[f32], want: &[f32], limit: f32) {
    assert_eq!(got.len(), want.len(), "{what}");
    let worst = got.iter().zip(want).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
    let peak = want.iter().fold(0f32, |m, v| m.max(v.abs()));
    println!("{what:28} largest error {worst:.2e}, largest value {peak:.3}");
    assert!(worst <= limit, "{what}: {worst:.2e} is more than {limit:.0e}");
}

#[test]
fn decimator() {
    let g = golden("decimator");
    close("decimator taps", &fir(), &g.f32("fir"), 1e-8);
    let x = g.f32("input");
    let mut y = vec![0.0; x.len() / 3];
    // Two blocks of unequal length, as recorded.
    let mut first = Decimator::new(1920);
    first.push(&x[..1920], &mut y[..640]);
    let mut second = Decimator::new(2880);
    second.push(&[vec![0.0; 960], x[..1920].to_vec()].concat(), &mut vec![0.0; 960]);
    second.push(&x[1920..], &mut y[640..]);
    close("decimator", &y, &g.f32("output"), 2e-7);
}

#[test]
fn mel() {
    let g = golden("mel");
    let mut dense = vec![0.0; MELS * 513];
    for (band, (first, weights)) in Scale::Htk.filters().into_iter().enumerate() {
        dense[band * 513 + first..][..weights.len()].copy_from_slice(&weights);
    }
    close("mel filters", &dense, &g.f32("filters"), 1e-8);
    let mut mel = vec![0.0; g.f64("log_mel").len()];
    LogMel::new(Scale::Htk).run(&g.f32("audio"), 0.0, &mut mel);
    close("log mel", &mel, &g.f32("log_mel"), 1e-3);
}

#[test]
fn pitch_from_salience() {
    let g = golden("rmvpe");
    let mut hz = vec![0.0; g.f64("f0").len()];
    decode_rmvpe(&g.f32("salience"), &mut hz);
    assert!(hz.iter().any(|v| *v > 0.0));
    close("decoded pitch, Hz", &hz, &g.f32("f0"), 1e-4);
    // A peak at either end of the range uses the classes that exist.
    let mut edge = vec![0.0; BINS];
    edge[0] = 1.0;
    decode_rmvpe(&edge, &mut hz[..1]);
    assert!((hz[0] - 31.7).abs() < 0.1, "{}", hz[0]);
    edge.reverse();
    decode_rmvpe(&edge, &mut hz[..1]);
    assert!((hz[0] - 2005.5).abs() < 1.0, "{}", hz[0]);
}

#[test]
fn pitch_tokens() {
    let g = golden("coarse");
    let got: Vec<f64> = g.f32("f0").iter().map(|hz| coarse(*hz) as f64).collect();
    assert_eq!(got, g.f64("pitch"));
}

#[test]
fn excitation_and_phase() {
    let g = golden("excitation");
    let (hz, noise, phases) = (g.f32("f0"), g.f32("noise"), g.f64("phase"));
    let mut out = vec![0.0; noise.len()];
    for (keep, want) in phases.iter().enumerate().skip(1) {
        let phase = excitation(&hz, g.f64("phase0")[0], &noise, &mut out, keep);
        assert!((phase - want).abs() < 1e-9, "phase after {keep} frames");
    }
    close("excitation", &out, &g.f32("source"), 1e-7);
}

#[test]
fn ramps() {
    let g = golden("fade");
    let up = fade_in(HOP48);
    close("fade", &up, &g.f32("up"), 1e-7);
    close("fade, falling", &up.iter().map(|v| 1.0 - v).collect::<Vec<_>>(), &g.f32("down"), 1e-7);
}

#[test]
fn gate_as_recorded() {
    let g = golden("gate");
    let (power, mut y) = (g.f32("energy"), g.f32("input"));
    let mut gate = Gate::new(Threshold::Fixed(g.f64("threshold_db")[0] as f32));
    for (i, y) in y.as_chunks_mut::<{ 8 * HOP48 }>().0.iter_mut().enumerate() {
        gate.run(&power[8 * i..8 * i + 10], y);
    }
    close("gate", &y, &g.f32("output"), 1e-6);
}

#[test]
fn noise_is_normal() {
    let mut x = vec![0.0; 400_000];
    Noise::new(3).fill(&mut x);
    let moment = |p: i32| x.iter().map(|v| f64::from(*v).powi(p)).sum::<f64>() / x.len() as f64;
    println!("moments {:.4} {:.4} {:.4} {:.4}", moment(1), moment(2), moment(3), moment(4));
    assert!(moment(1).abs() < 0.01 && (moment(2) - 1.0).abs() < 0.01 && moment(3).abs() < 0.03 && (moment(4) - 3.0).abs() < 0.06);
    // Neighbours are independent.
    let lag = x.windows(2).map(|w| f64::from(w[0] * w[1])).sum::<f64>() / x.len() as f64;
    assert!(lag.abs() < 0.01, "{lag}");
}

#[test]
fn built_in_data_is_valid() {
    let spec = Spec::built_in();
    for q in [Quality::Fastest, Quality::Balanced, Quality::Best] {
        let ms: Vec<usize> = spec.sizes_for(q).iter().map(|s| spec.size(s).map(|s| 10 * (s.block + s.look) + 6).unwrap()).collect();
        assert!(ms.is_sorted(), "{q:?}: {ms:?}");
        assert_eq!(ms[0], [76, 106, 146][q as usize]);
    }
    for size in spec.sizes.keys() {
        for n in [Networks::Matrix, Networks::Plain, Networks::Eight] {
            for r in [Role::Front, Role::Pitch, Role::Content, Role::Latent, Role::Decoder] {
                spec.graph(r, size, n, 1).unwrap();
            }
        }
        spec.graph(Role::Whole, size, Networks::Graphics, 1).unwrap();
    }
    assert!(spec.graph(Role::Front, "9_9", Networks::Plain, 1).is_err());
}

#[test]
fn a_chain_keeps_the_order_and_reports_why_it_stopped() {
    let double: stage::Work<i32> = Box::new(|j| {
        *j *= 2;
        Ok(())
    });
    let check: stage::Work<i32> = Box::new(|j| if *j == 6 { Err(VoiceError::Internal("six".into())) } else { Ok(()) });
    let chain = Chain::new(|| {}, vec![("double", double), ("check", check)]).unwrap();
    [1, 2, 3].iter().for_each(|j| chain.start(*j).unwrap());
    assert_eq!((chain.finish(), chain.finish()), (Ok(2), Ok(4)));
    assert_eq!(chain.finish(), Err(VoiceError::Internal("six".into())));
    // A panic ends it as well, and nobody waits for ever.
    let broken: stage::Work<i32> = Box::new(|_| panic!("expected by this test"));
    let chain = Chain::new(|| {}, vec![("broken", broken)]).unwrap();
    chain.start(1).unwrap();
    assert!(chain.finish().is_err() && chain.start(1).is_err());
}

/// An engine that gets ready must not take the computer from one that speaks: its threads are raised when somebody
/// asks for sound, and only once.
#[test]
fn the_priority_is_raised_when_sound_is_wanted() {
    static RAISED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    fn raise() {
        RAISED.fetch_add(1, Relaxed);
    }
    let idle = || -> stage::Work<live::Job> { Box::new(|_| Ok(())) };
    let format = Format { block: 8, look: 6, said: 1, hz: 1 };
    let mut e = RvcLive::new(format, Meeting { wait: 0, patient: true }, raise, vec![("one", idle()), ("two", idle())], vec![], Controls::default(), Some(vec![0.1; 48_000].into())).unwrap();
    e.warm_up().unwrap();
    assert_eq!(RAISED.load(Relaxed), 0, "while it warms up");
    (0..80).for_each(|_| e.process(&[0.1; HOP48], &mut [0.0; HOP48]));
    assert_eq!(RAISED.load(Relaxed), 2, "once for each of its threads");
}

/// Somebody waits for a recording: while the second thread speaks a block, the first one listens to the next.
#[test]
fn a_recording_keeps_both_threads_at_work() {
    use std::sync::atomic::AtomicUsize;
    for prime in [true, false] {
        let (heard, together) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)));
        let (h, h2, t) = (heard.clone(), heard.clone(), together.clone());
        let listen: stage::Work<live::Job> = Box::new(move |_| {
            h.fetch_add(1, Relaxed);
            Ok(())
        });
        // The first block is not finished before the second one has arrived, or after a long time.
        let speak: stage::Work<live::Job> = Box::new(move |j| {
            let began = std::time::Instant::now();
            while !t.load(Relaxed) && began.elapsed().as_secs() < 2 {
                t.fetch_or(h2.load(Relaxed) > 1, Relaxed);
                std::thread::yield_now();
            }
            j.output.copy_from_slice(&j.input);
            Ok(())
        });
        let format = Format { block: 12, look: 0, said: 1, hz: 1 };
        let mut e = RvcLive::new(format, Meeting { wait: 12, patient: true }, || {}, vec![("listen", listen), ("speak", speak)], vec![], Controls::default(), None).unwrap();
        let x = vec![0.1; 12 * HOP48 * 4];
        if prime {
            e.prime(&x).unwrap();
        } else {
            assert_eq!(e.convert_all(&x, |_| true).unwrap().len(), x.len());
        }
        assert!(together.load(Relaxed), "prime {prime}");
    }
}

/// More time is a moment of silence, less time is a jump, and neither loses anything else or clicks.
#[test]
fn the_delay_changes_while_sound_flows() {
    let copy: stage::Work<live::Job> = Box::new(|j| {
        j.output.copy_from_slice(&j.input);
        Ok(())
    });
    let format = Format { block: 8, look: 0, said: 1, hz: 1 };
    let mut e = RvcLive::new(format, Meeting { wait: 5, patient: true }, || {}, vec![("copy", copy)], vec![], Controls::default(), None).unwrap();
    e.may_wait(vec![Some(5), Some(7), Some(16), None]);
    // Slow enough that a jump of one frame would be seen, and never the same twice.
    let wave = |i: usize| 0.5 * (i as f32 * 0.003).sin() + 1e-6 * i as f32;
    let (x, mut y): (Vec<f32>, Vec<f32>) = ((0..HOP48 * 300).map(wave).collect(), vec![0.0; HOP48 * 300]);
    let mut delays = Vec::new();
    for (i, (x, y)) in x.as_chunks::<HOP48>().0.iter().zip(y.as_chunks_mut::<HOP48>().0).enumerate() {
        // Also twice in a row, right after the start, and to the step that is there already.
        match i {
            14 | 60 | 61 => assert!(e.change_step(1)),
            101 => assert!(e.change_step(2)),
            163 | 240 => assert!(e.change_step(0)),
            241 => assert!(e.change_step(2)),
            200 => assert!(!e.change_step(3) && !e.change_step(9)),
            _ => {}
        }
        delays.push((e.latency() - 3 * spec::TAIL - DECIMATOR_DELAY) / HOP48);
        e.process(x, y);
    }
    assert_eq!([delays[13], delays[14], delays[100], delays[101], delays[162], delays[163], delays[299]], [12, 14, 14, 23, 23, 12, 23]);
    // Every frame is silent, or what its delay says, or a ramp between the two.
    let (y, ramp) = (y.as_chunks::<HOP48>().0, 240);
    let mut silent = 0;
    for (i, y) in y.iter().enumerate() {
        let right = |k: usize| i.checked_sub(delays[i]).map_or(0.0, |f| x[f * HOP48 + k]);
        let there = (ramp..HOP48).all(|k| y[k] == right(k));
        silent += (y[ramp..].iter().all(|v| *v == 0.0) && i >= delays[i]) as usize;
        assert!(there || y[ramp..].iter().all(|v| *v == 0.0), "frame {i}");
    }
    assert_eq!(silent, 2 + 9 + 11, "silence of the difference and no more");
    let steepest = y.as_flattened().windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
    assert!(steepest < 0.01, "{steepest}");
    assert_eq!(e.misses(), 0);
}

/// Whether `f` ends within `seconds`, on a thread of its own.
fn ends_within(seconds: u64, f: impl FnOnce() + Send + 'static) -> bool {
    let (tell, hear) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        f();
        let _ = tell.send(());
    });
    hear.recv_timeout(std::time::Duration::from_secs(seconds)).is_ok()
}

#[test]
fn a_device_that_hangs_is_noticed_and_left_behind() {
    let format = Format { block: 8, look: 6, said: 1, hz: 1 };
    let meeting = Meeting { wait: 5, patient: false };
    let hangs: stage::Work<live::Job> = Box::new(|_| {
        std::thread::sleep(std::time::Duration::from_secs(600));
        Ok(())
    });
    let mut e = RvcLive::new(format, meeting, || {}, vec![("hangs", hangs)], vec![], Controls::default(), None).unwrap();
    let failed = Arc::new(AtomicBool::new(false));
    e.device_failed = Some(failed.clone());
    let started = std::time::Instant::now();
    let mut y = [0.0; HOP48];
    for _ in 0..200 {
        y.fill(1.0);
        e.process(&[0.1; HOP48], &mut y);
    }
    println!("{} misses, load {:?}, {:.1} ms for 200 calls", e.misses(), e.load(), 1000.0 * started.elapsed().as_secs_f32());
    assert!(started.elapsed().as_secs_f32() < 0.5 && e.misses() >= 20);
    // Nobody can keep up with less than nothing, and the caller must hear of it.
    assert!(e.load().unwrap() >= 1.0);
    assert!(ends_within(15, move || drop(e)), "dropping the engine waits for ever");
    assert!(failed.load(Relaxed), "the next engine would use the same device");
}

#[test]
fn a_pause_does_not_look_like_a_fast_computer() {
    let slow: stage::Work<live::Job> = Box::new(|j| {
        j.times = Times { pitch: if j.input[0] == 0.0 { 0.0 } else { 0.06 }, ..Times::default() };
        Ok(())
    });
    let format = Format { block: 8, look: 6, said: 1, hz: 1 };
    let mut e = RvcLive::new(format, Meeting { wait: 0, patient: true }, || {}, vec![("slow", slow)], vec![], Controls::default(), None).unwrap();
    let mut feed = |x: f32| {
        (0..800).for_each(|_| e.process(&[x; HOP48], &mut [0.0; HOP48]));
        e.load().unwrap()
    };
    let (speech, pause) = (feed(0.1), feed(0.0));
    println!("load {speech:.2} in speech, {pause:.2} after 8 s of silence");
    assert!((speech - 0.75).abs() < 0.01 && (pause - speech).abs() < 0.01);
}

#[test]
fn broken_sound_is_told_from_loud_sound() {
    let mut job = live::Job::new(&Format { block: 8, look: 6, said: 1, hz: 1 });
    let mut with = |f: &dyn Fn(usize) -> f32| {
        job.output.iter_mut().enumerate().for_each(|(i, y)| *y = f(i));
        job.check_sound()
    };
    assert!(with(&|_| 0.0).is_ok());
    // The loudest sine there is, and one with its peaks cut off.
    assert!(with(&|i| (i as f32 * 0.02).sin()).is_ok() && with(&|i| (1.5 * (i as f32 * 0.02).sin()).clamp(-1.0, 1.0)).is_ok());
    assert!(with(&|i| if i == 77 { f32::NAN } else { 0.0 }).is_err());
    // What the decoder makes of a broken number in its memory: full volume.
    assert!(with(&|i| if i / 7 % 2 == 0 { 0.97 } else { -0.97 }).is_err());
}

// ---- with the networks ----------------------------------------------------------------------------

/// `models/onnx`, where the references keep their files, or `None`.
fn references() -> Option<Arc<Runtime>> {
    static RUNTIME: LazyLock<Option<Arc<Runtime>>> = LazyLock::new(|| {
        let places = Places { models: root().join("models/onnx"), ..Places::of_project().ok()? };
        if !places.models.join("rvc/content.onnx").exists() || !places.models.join("rvc-fast/weights.bin").exists() {
            return None;
        }
        Some(Runtime::open(places, || {}).unwrap())
    });
    RUNTIME.clone().or_else(skipped)
}
/// Every test that cannot run says so.
fn skipped<T>() -> Option<T> {
    println!("SKIPPED: no models");
    None
}
fn approved() -> Option<Approved> {
    Some(Approved::open(references()?, "rvc").unwrap())
}
/// The engine with the files that its golden vectors were made with, before `tools/ml/app/shrink.py` rounded them.
fn exact() -> Option<Arc<Rvc>> {
    static RVC: LazyLock<Option<Arc<Rvc>>> = LazyLock::new(|| {
        let spec = serde_json::from_str(include_str!("golden.json")).unwrap();
        Some(Arc::new(Rvc::with(references()?, "rvc-fast", spec, None).unwrap()))
    });
    RVC.clone().or_else(skipped)
}

/// Runs one network on recorded inputs and compares its outputs, each with its own limit.
fn network(runtime: &Runtime, folder: &str, spec: &GraphSpec, name: &str, g: &Golden, limits: &[f32]) {
    // NumPy stored some single numbers as arrays of one.
    let size = |n: &String| if matches!(n.as_str(), "count" | "flow_head" | "advance" | "seen") { vec![] } else { g.shape(n) };
    let sizes = |names: &[String]| names.iter().map(size).collect::<Vec<_>>();
    // Sizes of the recording, not of a setting; the names of free dimensions are only for those.
    let shape = Shape { inputs: sizes(&spec.inputs), outputs: sizes(&spec.outputs), free: vec![] };
    let mut graph = runtime.graph(folder, spec, &shape).unwrap();
    for (i, name) in spec.inputs.iter().enumerate() {
        match name.as_str() {
            "pitch" | "flow_head" | "advance" => graph.input_i64(i).iter_mut().zip(g.f64(name)).for_each(|(a, b)| *a = *b as i64),
            _ => graph.input(i).copy_from_slice(&g.f32(name)),
        }
    }
    // Twice, because a run must not depend on the one before.
    for _ in 0..2 {
        graph.run().unwrap();
        for ((i, end), limit) in spec.outputs.iter().enumerate().zip(limits) {
            close(&format!("{name}: {end}"), graph.output(i), &g.f32(end), *limit);
        }
    }
}

#[test]
fn approved_networks() {
    let Some(a) = approved() else { return };
    let cases: [(OldRole, &str, &[f32]); 5] = [(OldRole::Front, "front", &[2e-5, 2e-1]), (OldRole::Content, "content", &[1e-3]), (OldRole::Pitch, "rmvpe", &[1e-4]), (OldRole::Latent, "latent", &[1e-3]), (OldRole::Decoder, "decoder", &[1e-4, 1e-3])];
    for (role, file, limits) in cases {
        network(&a.runtime, a.folder, a.spec.graph(role), file, &golden(file), limits);
    }
}

fn fast(name: &str) -> Golden {
    golden_file(&root().join("models/onnx/rvc-fast/golden").join(name).with_extension("npz"))
}

#[test]
fn fast_networks() {
    let Some(rvc) = exact() else { return };
    let cases: [(Role, &str, &[f32]); 3] = [(Role::Content, "content", &[1e-3, 1e-3]), (Role::Latent, "latent", &[1e-3, 1e-3, 1e-3]), (Role::Decoder, "decoder", &[1e-4, 1e-3])];
    for (role, file, limits) in cases {
        let (spec, _) = rvc.spec.graph(role, "8_6", Networks::Plain, 1).unwrap();
        network(&rvc.runtime, rvc.folder, &spec, file, &fast(file), limits);
    }
}

#[test]
fn pitch_of_the_fast_engine() {
    let Some(rvc) = exact() else { return };
    let g = fast("fcpe");
    let mut dense = vec![0.0; MELS * 513];
    for (band, (first, weights)) in Scale::Slaney.filters().into_iter().enumerate() {
        dense[band * 513 + first..][..weights.len()].copy_from_slice(&weights);
    }
    close("mel filters", &dense, &g.f32("filters"), 1e-8);
    let mut spectrum = LogMel::new(Scale::Slaney);
    close("pink noise", &spectrum.pink, &g.f32("pink"), 1e-5);
    let mut mel = vec![0.0; g.f64("log_mel").len()];
    spectrum.run(&g.f32("audio"), (g.f64("level")[0] * 10f64.powf(g.f64("floor_db")[0] / 20.0)) as f32, &mut mel);
    close("log mel", &mel, &g.f32("log_mel"), 1e-3);
    let p = Plan { networks: Networks::Plain, size: "8_6".into(), threads: 1, wait: 0 };
    let mut net = rvc.graph(Role::Pitch, &p).unwrap();
    net.input(0).copy_from_slice(&g.f32("log_mel"));
    net.run().unwrap();
    close("salience", net.output(0), &g.f32("salience"), 1e-4);
    let mut hz = vec![0.0; g.f64("f0").len()];
    decode_fcpe(net.output(0), &mut hz);
    close("pitch, Hz", &hz, &g.f32("f0"), 1e-2);
}

fn voice(vector: Vec<f32>) -> Arc<Voice> {
    let info = MockStudio::default().voices()[0].info.clone();
    Arc::new(Voice { info, data: VoiceData { engine: ENGINE.into(), vectors: vec![vector.into()] } })
}

#[test]
fn blends_lie_between_their_parts() {
    let named = |x: f32, median: f32| {
        let mut v = Voice::clone(&voice(vec![x; VOICE]));
        v.info.pitch = PitchRange { low: median / 2.0, median, high: median * 2.0 };
        Arc::new(v)
    };
    let (a, b) = (named(1.0, 100.0), named(4.0, 400.0));
    let info = a.info.clone();
    let half = blend(&[(a.clone(), 2.0), (b.clone(), 2.0)], info.clone()).unwrap();
    assert!(half.data.vectors[0].iter().all(|v| (v - 2.5).abs() < 1e-6));
    assert!((half.info.pitch.median - 200.0).abs() < 0.01 && (half.info.pitch.high - 400.0).abs() < 0.01);
    assert!(blend(&[], info.clone()).is_err() && blend(&[(a, 1.0), (b, -1.0)], info).is_err());
}

/// Recorded noise in the order an engine draws it: the latent noise of a block, row by row, then its breath noise.
fn noise_of(g: &Golden, block: usize) -> Noise {
    let (z, w) = (g.f32("znoise"), g.f32("wnoise"));
    let columns = g.shape("znoise")[1];
    let mut values = Vec::new();
    for b in 0..columns / block {
        z.chunks_exact(columns).for_each(|row| values.extend(&row[b * block..(b + 1) * block]));
        values.extend(&w[b * block * HOP48..(b + 1) * block * HOP48]);
    }
    Noise::Recorded { values, at: 0 }
}

/// Runs the recorded input, with another voice and pitch factor from the recorded block on, and compares.
fn stream(name: &str, g: &Golden, mut engine: RvcLive, limit: f32) {
    let params = |ratio: f64| Params { semitones: 12.0 * ratio.log2() as f32, expression: 0.0 };
    engine.set_voice(&voice(g.f32("g0"))).unwrap();
    engine.set_params(params(g.f64("ratio")[0]));
    if g.0.contains_key("prime") {
        engine.prime(&g.f32("prime")).unwrap();
    }
    let format = *engine.format();
    // The first output belongs to the call that brings the last frame of the first block, or a few later.
    let late = (format.block - 1 + engine.meeting().wait) * HOP48;
    let x = [g.f32("input"), vec![0.0; late]].concat();
    let mut out = vec![0.0; x.len()];
    for (i, (x, y)) in x.as_chunks::<HOP48>().0.iter().zip(out.as_chunks_mut::<HOP48>().0).enumerate() {
        if i as f64 == g.f64("switch_block")[0] * format.block as f64 {
            engine.set_voice(&voice(g.f32("g1"))).unwrap();
            engine.set_params(params(g.f64("ratio")[1]));
        }
        engine.process(x, y);
    }
    assert!(out[..late].iter().all(|v| *v == 0.0));
    close(name, &out[late..], &g.f32("output"), limit);
    assert_eq!(engine.misses(), 0);
    let ms = (engine.latency() + engine.block()) / 48;
    assert_eq!(ms, 10 * (format.block + format.look + engine.meeting().wait) + 6, "the delay it tells");
}

fn as_recorded(g: &Golden, block: usize) -> Options {
    Options { gate: Threshold::Fixed(g.f64("gate_db")[0] as f32), guard: false, noise: noise_of(g, block), patient: true, hurry: false, glide: Some(0) }
}

/// 1.2 s in 30 blocks.
fn approved_stream(wait: usize) {
    let Some(a) = approved() else { return };
    let g = golden("stream");
    let settings: Vec<usize> = g.f64("settings").iter().map(|v| *v as usize).collect();
    let [block, look, fade, window, fresh, text, pitch_frames] = settings[..] else { panic!("{settings:?}") };
    let s = Setting { block, look, window, fresh, text, pitch_frames, fade, glide: 0, noise: g.f64("noise_scale")[0] as f32, memory: g.f64("norm_seconds")[0] };
    let engine = a.live_with(s, Meeting { wait, patient: true }, as_recorded(&g, block), Controls::default()).unwrap();
    stream(&format!("approved, wait {wait}"), &g, engine, 1e-3);
}

fn fast_stream(name: &str, size: &str, networks: Networks, wait: usize, limit: f32) {
    let Some(rvc) = exact() else { return };
    let g = fast(name);
    let block = rvc.spec.sizes[size].block;
    let engine = rvc.live_with(&Plan { networks, size: size.into(), threads: 1, wait }, as_recorded(&g, block)).unwrap();
    stream(&format!("{name}, {networks:?}, wait {wait}"), &g, engine, limit);
}

#[test]
fn approved_stream_as_recorded() {
    approved_stream(0);
}
#[test]
fn approved_stream_with_two_blocks_under_way() {
    approved_stream(7);
}
#[test]
fn fast_stream_as_recorded() {
    fast_stream("stream_8_6", "8_6", Networks::Matrix, 0, 1e-3);
}
#[test]
fn fast_stream_with_the_other_decoder_and_two_blocks_under_way() {
    fast_stream("stream_8_6", "8_6", Networks::Plain, 13, 1e-3);
}
#[test]
fn primed_stream_as_recorded() {
    fast_stream("stream_primed_8_6", "8_6", Networks::Matrix, 0, 1e-3);
}
#[test]
fn fastest_stream_as_recorded() {
    fast_stream("stream_4_3", "4_3", Networks::Matrix, 3, 1e-3);
}

/// What the gate does to steady noise after some seconds of speech with pauses, in dB.
fn pause_after_speech(room: f32) -> (f32, f32) {
    let power = |db: f32| 10f32.powf(db / 10.0);
    let mut gate = Gate::new(Threshold::Automatic);
    let (mut speech, mut pause) = (1.0, 1.0);
    for block in 0..100 {
        // 1.2 s of speech with gaps, 0.8 s of the room alone.
        let talking = block % 25 < 15;
        let level = |i: usize| if talking && (block * 8 + i) % 30 < 24 { -24.0 } else { room };
        let mut y = vec![1.0; 8 * HOP48];
        gate.run(&std::array::from_fn::<_, 10, _>(|i| power(level(i).max(room))), &mut y);
        if block >= 50 && block % 25 == 10 {
            speech = y[y.len() / 2];
        }
        if block >= 50 && block % 25 == 24 {
            pause = y[y.len() - 1];
        }
    }
    (20.0 * speech.log10(), 20.0 * pause.log10())
}

#[test]
fn gate_finds_the_level_of_the_room() {
    for (room, at_most) in [(-90.0, -40.0), (-70.0, -10.0), (-60.0, -15.0), (-50.0, -10.0)] {
        let (speech, pause) = pause_after_speech(room);
        println!("room {room} dBFS: speech {speech:.1} dB, pause {pause:.1} dB");
        assert!(speech > -0.1 && pause <= at_most);
    }
}

#[test]
fn gate_does_not_take_soft_steady_speech_for_noise() {
    // Ten seconds at -45 dBFS without a pause.
    let mut gate = Gate::new(Threshold::Automatic);
    let mut y = vec![0.0; 8 * HOP48];
    for _ in 0..125 {
        y.fill(1.0);
        gate.run(&[10f32.powf(-4.5); 10], &mut y);
    }
    assert!(y[y.len() - 1] > 0.99, "{}", y[y.len() - 1]);
}

#[test]
fn changes_glide_and_arrive() {
    let to = |x: f32| Controls { voice: [x; VOICE], melody: Melody { shift: x, range: 1.0 } };
    let state = |g: &Glide, frames| {
        let mut voice = [0.0; VOICE];
        g.write_voice(frames, &mut voice);
        assert_eq!(voice[0], g.melody(frames).shift);
        voice[0]
    };
    let mut g = Glide::new(6);
    // The first block of a stream has nothing to glide from.
    g.aim(&to(6.0), true);
    assert_eq!(state(&g, 0), 6.0);
    // Blocks of 4 frames towards 0: one step per frame, across the border of the blocks.
    g.aim(&to(0.0), false);
    assert_eq!([1, 2, 3, 4, 5, 6, 7].map(|f| state(&g, f)), [5.0, 4.0, 3.0, 2.0, 1.0, 0.0, 0.0]);
    g.advance(4);
    g.aim(&to(0.0), false);
    assert_eq!([0, 1, 2, 3].map(|f| state(&g, f)), [2.0, 1.0, 0.0, 0.0]);
    // Another change on the way starts from where it is.
    g.aim(&to(8.0), false);
    assert_eq!([0, 3, 6].map(|f| state(&g, f)), [2.0, 5.0, 8.0]);
    let mut at_once = Glide::new(0);
    at_once.aim(&to(3.0), false);
    assert_eq!(state(&at_once, 1), 3.0);
}

#[test]
fn melody_can_be_flat_plain_or_wide() {
    let middle = 120f32.ln();
    let at = |expression, semitones, hz| Melody::of(Params { semitones, expression }).apply(hz, Some(middle));
    let near = |a: f32, b: f32| assert!((a / b - 1.0).abs() < 1e-3, "{a} {b}");
    near(at(0.0, 12.0, 150.0), 300.0);
    near(at(-1.0, 12.0, 150.0), 240.0);
    near(at(1.0, 0.0, 150.0), 187.5);
    near(at(-0.5, 0.0, 480.0), 240.0);
    assert_eq!(at(1.0, 5.0, 0.0), 0.0);
    // Until a middle is known, only the shift counts.
    near(Melody::of(Params { semitones: 0.0, expression: 1.0 }).apply(150.0, None), 150.0);
}

#[test]
fn the_library_is_told_to_report_nothing() {
    // Checked by hand on macOS: without this the process opens a connection to Microsoft, with it none.
    if references().is_some() {
        assert_eq!(std::env::var("ORT_DISABLE_TELEMETRY").as_deref(), Ok("1"));
    }
}

#[test]
fn broken_files_are_named() {
    let Some(a) = approved() else { return };
    let error = |g: &crate::runtime::GraphSpec, s: &Shape| a.runtime.graph(a.folder, g, s).err().expect("an error").to_string();
    let (good, shape) = (a.spec.graph(OldRole::Front).clone(), a.spec.shape(OldRole::Front, &a.spec.best));
    let with = |f: fn(&mut crate::runtime::GraphSpec)| {
        let mut g = good.clone();
        f(&mut g);
        error(&g, &shape)
    };
    assert!(with(|g| g.model.file = "none.onnx".into()).contains("none.onnx"));
    assert!(with(|g| g.model.bytes = 5).contains("16820933 bytes instead of 5"));
    assert!(with(|g| g.model.sha256 = "00".into()).contains("damaged"));
    assert!(with(|g| g.inputs[0] = "sound".into()).contains("no input `sound`"));
    let wide = Shape { inputs: vec![vec![1, 1360], vec![1, 3, 512], vec![]], ..shape.clone() };
    assert!(error(&good, &wide).contains("`acc` has the size [1, 2, 512], the engine uses [1, 3, 512]"));
}

/// The engine as it ships.
fn shipped() -> Option<Rvc> {
    let places = Places::of_project().ok()?;
    if !places.models.join("rvc/weights.bin").exists() {
        println!("SKIPPED: no models in {}", places.models.display());
        return None;
    }
    Some(Rvc::open(Runtime::open(places, || {}).unwrap()).unwrap())
}

fn near(rvc: &Rvc, networks: Networks, size: &str) {
    let file = read(&rvc.runtime, FOLDER, &rvc.spec.check).unwrap();
    let all = npy::unpack(&file).unwrap();
    let plan = Plan { networks, size: size.into(), threads: 1, wait: 0 };
    let (y, _) = tune::convert_check(rvc, &plan, &all["input"].sound().unwrap()).unwrap();
    let near = crate::runtime::nearness(&all[size].sound().unwrap(), &y);
    println!("{networks:?} {size}: {near:.0} dB from the stored sound, at least {} wanted", tune::limit(networks));
    assert!(near > tune::limit(networks) + 3.0);
}

#[test]
fn shipped_networks_make_the_stored_sound() {
    let Some(rvc) = shipped() else { return };
    for size in ["4_3", "4_6", "8_6", "12_6"] {
        near(&rvc, Networks::Matrix, size);
        near(&rvc, Networks::Eight, size);
    }
    near(&rvc, Networks::Plain, "8_6");
}

/// Compiles for up to a minute the first time.
#[test]
#[ignore = "needs a graphics processor"]
fn graphics_processor_makes_the_stored_sound() {
    let Some(rvc) = shipped() else { return };
    near(&rvc, Networks::Graphics, "8_6");
}

#[test]
fn pitch_of_a_recording() {
    let Some(rvc) = shipped() else { return };
    // A sawtooth-like tone of 130 Hz, and nothing.
    let x: Vec<f32> = (0..96_000).map(|i| (1..12).map(|h| (std::f32::consts::TAU * 130.0 * (h * i) as f32 / 48_000.0 % std::f32::consts::TAU).sin() / h as f32).sum::<f32>() * 0.1).collect();
    let hz = rvc.median_pitch(&x).unwrap().unwrap();
    println!("130 Hz heard as {hz:.1} Hz");
    assert!((hz - 130.0).abs() < 2.0);
    assert_eq!(rvc.median_pitch(&[0.0; 96_000]).unwrap(), None);
}

#[test]
fn engines_share_networks_and_do_not_disturb_each_other() {
    // Both run at the same time and must still give the recorded stream.
    std::thread::scope(|s| {
        s.spawn(|| fast_stream("stream_8_6", "8_6", Networks::Matrix, 0, 1e-3));
        s.spawn(|| fast_stream("stream_8_6", "8_6", Networks::Matrix, 4, 1e-3));
    });
}

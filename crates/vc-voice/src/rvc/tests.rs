//! Every step against the vectors that `tools/ml/rvc/golden.py` recorded, and the whole engine against its
//! recorded stream. Each test prints the largest error and fails above a limit. Reached on an Apple M5 with the
//! library that made the recordings: networks 0, decimator 1.5e-8, log mel 5.3e-5, gate 5.6e-9, stream 7.9e-6.
//!
//! Tests that need the networks pass without testing anything where the model folder is missing, and say so.

use super::{
    dsp::*,
    gate::*,
    spec::{BINS, HOP48, MELS},
    *,
};
use crate::runtime::{Places, Shape};
use std::{collections::HashMap, path::PathBuf, sync::LazyLock};

/// Arrays of one `.npz` file (a zip without compression).
struct Golden(HashMap<String, (Vec<usize>, Vec<f64>)>);

fn golden(name: &str) -> Golden {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/golden/rvc").join(name).with_extension("npz");
    let file = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let int = |at: usize, n: usize| file[at..at + n].iter().rev().fold(0, |v, b| v << 8 | *b as usize);
    let end = (0..=file.len() - 22).rev().find(|i| file[*i..].starts_with(b"PK\x05\x06")).unwrap();
    let (count, mut at) = (int(end + 10, 2), int(end + 16, 4));
    let mut arrays = HashMap::new();
    for _ in 0..count {
        let (method, size, name, extra, comment, local) = (int(at + 10, 2), int(at + 24, 4), int(at + 28, 2), int(at + 30, 2), int(at + 32, 2), int(at + 42, 4));
        assert_eq!(method, 0, "stored without compression");
        let key = std::str::from_utf8(&file[at + 46..at + 46 + name]).unwrap().trim_end_matches(".npy").to_owned();
        let from = local + 30 + int(local + 26, 2) + int(local + 28, 2);
        let a = npy::parse(&file[from..from + size]).unwrap();
        let data = match a.kind {
            "<f4" => a.f32().unwrap().into_iter().map(f64::from).collect(),
            "<f8" => a.data.as_chunks::<8>().0.iter().map(|b| f64::from_le_bytes(*b)).collect(),
            "<i8" => a.data.as_chunks::<8>().0.iter().map(|b| i64::from_le_bytes(*b) as f64).collect(),
            other => panic!("{other}"),
        };
        arrays.insert(key, (a.shape, data));
        at += 46 + name + extra + comment;
    }
    Golden(arrays)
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
    for (band, (first, weights)) in mel_filters().into_iter().enumerate() {
        dense[band * 513 + first..][..weights.len()].copy_from_slice(&weights);
    }
    close("mel filters", &dense, &g.f32("filters"), 1e-8);
    let mut mel = vec![0.0; g.f64("log_mel").len()];
    LogMel::new().run(&g.f32("audio"), &mut mel);
    close("log mel", &mel, &g.f32("log_mel"), 1e-3);
}

#[test]
fn pitch_from_salience() {
    let g = golden("rmvpe");
    let mut hz = vec![0.0; g.f64("f0").len()];
    decode_pitch(&g.f32("salience"), &mut hz);
    assert!(hz.iter().any(|v| *v > 0.0));
    close("decoded pitch, Hz", &hz, &g.f32("f0"), 1e-4);
    // A peak at either end of the range uses the classes that exist.
    let mut edge = vec![0.0; BINS];
    edge[0] = 1.0;
    decode_pitch(&edge, &mut hz[..1]);
    assert!((hz[0] - 31.7).abs() < 0.1, "{}", hz[0]);
    edge.reverse();
    decode_pitch(&edge, &mut hz[..1]);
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
    for (q, ms) in [(Quality::Fastest, 76), (Quality::Balanced, 106), (Quality::Best, 146)] {
        let s = Setting { pipeline: false, ..spec.setting(q) };
        s.check().unwrap();
        assert_eq!((s.latency() + s.samples()) / 48, ms);
        for step in 1..4 {
            let Some(larger) = spec.larger(q, step) else { continue };
            larger.check().unwrap();
            assert!(larger.block > spec.larger(q, step - 1).unwrap().block);
        }
        assert_eq!(spec.larger(q, 9), None);
    }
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

// ---- with the networks ----------------------------------------------------------------------------

/// `None` where the models are not installed.
fn rvc() -> Option<&'static Rvc> {
    static RVC: LazyLock<Option<Rvc>> = LazyLock::new(|| {
        let places = Places::of_project().ok()?;
        if !places.models.join(FOLDER).join("content.onnx").exists() {
            println!("SKIPPED: no models in {}", places.models.display());
            return None;
        }
        Some(Rvc::open(Runtime::open(places, || {}).unwrap()).unwrap())
    });
    RVC.as_ref()
}

/// Runs one network on recorded inputs and compares its outputs, each with its own limit.
fn network(role: Role, file: &str, limits: &[f32]) {
    let Some(rvc) = rvc() else { return };
    let (g, spec) = (golden(file), rvc.spec.graph(role));
    // NumPy stored the single numbers as arrays of one.
    let size = |n: &String| if matches!(n.as_str(), "count" | "flow_head" | "advance") { vec![] } else { g.shape(n) };
    let sizes = |names: &[String]| names.iter().map(size).collect::<Vec<_>>();
    // Sizes of the recording, not of a setting; the names of free dimensions are only for those.
    let shape = Shape { inputs: sizes(&spec.inputs), outputs: sizes(&spec.outputs), free: vec![] };
    let mut graph = rvc.runtime.graph(FOLDER, spec, &shape).unwrap();
    for (i, name) in spec.inputs.iter().enumerate() {
        match name.as_str() {
            "pitch" | "flow_head" | "advance" => graph.input_i64(i).iter_mut().zip(g.f64(name)).for_each(|(a, b)| *a = *b as i64),
            _ => graph.input(i).copy_from_slice(&g.f32(name)),
        }
    }
    // Twice, because a run must not depend on the one before.
    for _ in 0..2 {
        graph.run().unwrap();
        for ((i, name), limit) in spec.outputs.iter().enumerate().zip(limits) {
            close(&format!("{file}: {name}"), graph.output(i), &g.f32(name), *limit);
        }
    }
}

#[test]
fn front_network() {
    network(Role::Front, "front", &[2e-5, 2e-1]);
}
#[test]
fn content_network() {
    network(Role::Content, "content", &[1e-3]);
}
#[test]
fn pitch_network() {
    network(Role::Pitch, "rmvpe", &[1e-4]);
}
#[test]
fn latent_network() {
    network(Role::Latent, "latent", &[1e-3]);
}
#[test]
fn decoder_network() {
    network(Role::Decoder, "decoder", &[1e-4, 1e-3]);
}

fn voice(vector: Vec<f32>) -> Arc<Voice> {
    use crate::{Studio, mock::MockStudio};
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

/// The whole recorded stream: 1.2 s in 30 blocks, another voice and pitch factor from block 20.
fn stream(pipeline: bool) {
    let Some(rvc) = rvc() else { return };
    let g = golden("stream");
    let settings: Vec<usize> = g.f64("settings").iter().map(|v| *v as usize).collect();
    let [block, look, fade, window, fresh, text, pitch_frames] = settings[..] else { panic!("{settings:?}") };
    let s = Setting { block, look, window, fresh, text, pitch_frames, fade, glide: 0, noise: g.f64("noise_scale")[0] as f32, memory: g.f64("norm_seconds")[0], pipeline };
    // The reference draws the latent noise of a block, row by row, then its breath noise.
    let (z, w) = (g.f32("znoise"), g.f32("wnoise"));
    let (blocks, columns) = (g.shape("output")[0], g.shape("znoise")[1]);
    let mut noise = Vec::new();
    for b in 0..blocks {
        z.chunks_exact(columns).for_each(|row| noise.extend(&row[b * block..(b + 1) * block]));
        noise.extend(&w[b * s.samples()..(b + 1) * s.samples()]);
    }
    let mut engine = rvc.live_for_test(s, Threshold::Fixed(g.f64("gate_db")[0] as f32), Some(noise)).unwrap();
    let params = |ratio: f64| Params { semitones: 12.0 * ratio.log2() as f32, expression: 0.0 };
    engine.set_voice(&voice(g.f32("g0"))).unwrap();
    engine.set_params(params(g.f64("ratio")[0]));
    let (x, mut out) = (g.f32("input"), Vec::new());
    for (b, x) in x.chunks_exact(engine.block()).chain(pipeline.then_some(&vec![0.0; s.samples()][..])).enumerate() {
        if b == g.f64("switch_block")[0] as usize {
            engine.set_voice(&voice(g.f32("g1"))).unwrap();
            engine.set_params(params(g.f64("ratio")[1]));
        }
        let mut y = vec![0.0; x.len()];
        engine.process(x, &mut y);
        out.extend(y);
    }
    let late = if pipeline { s.samples() } else { 0 };
    assert!(out[..late].iter().all(|v| *v == 0.0));
    close(if pipeline { "stream, pipeline" } else { "stream" }, &out[late..], &g.f32("output"), 1e-3);
}

#[test]
fn stream_as_recorded() {
    stream(false);
}
#[test]
fn stream_with_a_pipeline_is_the_same_one_block_later() {
    stream(true);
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
    let state = |g: &speak::Glide, frames| {
        let mut voice = [0.0; VOICE];
        g.write_voice(frames, &mut voice);
        assert_eq!(voice[0], g.melody(frames).shift);
        voice[0]
    };
    let mut g = speak::Glide::new(6);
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
    let mut at_once = speak::Glide::new(0);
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
    if rvc().is_some() {
        assert_eq!(std::env::var("ORT_DISABLE_TELEMETRY").as_deref(), Ok("1"));
    }
}

#[test]
fn broken_files_are_named() {
    let Some(rvc) = rvc() else { return };
    let error = |g: &crate::runtime::GraphSpec, s: &Shape| rvc.runtime.graph(FOLDER, g, s).err().expect("an error").to_string();
    let (good, shape) = (rvc.spec.graph(Role::Front).clone(), rvc.spec.shape(Role::Front, &rvc.spec.best));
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

#[test]
fn engines_share_networks_and_do_not_disturb_each_other() {
    // Both run at the same time and must still give the recorded stream.
    std::thread::scope(|s| {
        s.spawn(|| stream(false));
        s.spawn(|| stream(true));
    });
}

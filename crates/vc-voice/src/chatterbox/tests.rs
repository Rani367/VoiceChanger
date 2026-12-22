use super::{dsp::*, spec::shape, *};
use crate::{
    FileEngine, Params, Voice, VoiceData,
    mock::MockStudio,
    runtime::{ModelFile, Places, Shape},
};
use std::{
    collections::HashMap,
    ops::ControlFlow,
    path::PathBuf,
    sync::{LazyLock, Mutex},
};

// ---- golden vectors -------------------------------------------------------------------------------

/// Arrays of one `.npz` file (a zip without compression), all as `f64`.
fn golden(name: &str) -> HashMap<String, (Vec<usize>, Vec<f64>)> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/golden/chatterbox").join(name).with_extension("npz");
    let file = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let int = |at: usize, n: usize| file[at..at + n].iter().rev().fold(0, |v, b| v << 8 | *b as usize);
    let end = (0..=file.len() - 22).rev().find(|i| file[*i..].starts_with(b"PK\x05\x06")).unwrap();
    let mut at = int(end + 16, 4);
    let entries = (0..int(end + 10, 2)).map(|_| {
        let (size, name, local) = (int(at + 24, 4), int(at + 28, 2), int(at + 42, 4));
        let key = std::str::from_utf8(&file[at + 46..at + 46 + name]).unwrap().trim_end_matches(".npy").to_owned();
        at += 46 + name + int(at + 30, 2) + int(at + 32, 2);
        let from = local + 30 + int(local + 26, 2) + int(local + 28, 2);
        // `.npy`, version 1: a header of text, then the numbers.
        let start = from + 10 + int(from + 8, 2);
        let (header, data) = (std::str::from_utf8(&file[from + 10..start]).unwrap(), &file[start..from + size]);
        let after = |key: &str| header.split_once(key).unwrap().1;
        let shape: Vec<usize> = after("'shape': (").split(')').next().unwrap().split(',').filter_map(|n| n.trim().parse().ok()).collect();
        let data: Vec<f64> = match &after("'descr': '")[..3] {
            "<f4" => data.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b) as f64).collect(),
            "<f8" => data.as_chunks::<8>().0.iter().map(|b| f64::from_le_bytes(*b)).collect(),
            "<i8" => data.as_chunks::<8>().0.iter().map(|b| i64::from_le_bytes(*b) as f64).collect(),
            "|b1" => data.iter().map(|b| *b as f64).collect(),
            other => panic!("{other}"),
        };
        (key, (shape, data))
    });
    entries.collect()
}

fn f32s(v: &(Vec<usize>, Vec<f64>)) -> Vec<f32> {
    v.1.iter().map(|x| *x as f32).collect()
}

/// Root of the mean squared difference, relative to the size of the expected values.
fn error(found: &[f32], expected: &(Vec<usize>, Vec<f64>)) -> f64 {
    assert_eq!(found.len(), expected.1.len());
    let (d, s) = found.iter().zip(&expected.1).fold((0.0, 0.0), |(d, s), (a, b)| (d + (*a as f64 - b).powi(2), s + b * b));
    (d / s.max(1e-30)).sqrt()
}

#[test]
fn resampler_matches_the_reference() {
    let g = golden("resample");
    let x = f32s(&g["in_48k"]);
    for (name, y) in [
        ("out_16k", resample(&x, 48000, 16000, PLAIN)),
        ("out_24k", resample(&x, 48000, 24000, PLAIN)),
        ("back_48k", resample(&resample(&x, 48000, 24000, PLAIN), 24000, 48000, PLAIN)),
        ("from24_16k", resample(&resample(&x, 48000, 24000, PLAIN), 24000, 16000, PLAIN)),
    ] {
        let e = error(&y, &g[name]);
        println!("{name}: {e:.1e}");
        assert!(e < 1e-5);
    }
}

#[test]
fn resampler_keeps_length_place_and_band() {
    // Pieces of any size give the same as the whole, and lengths are rounded up.
    let x: Vec<f32> = (0..9000).map(|i| (i as f32 * 0.21).sin() * (i as f32 * 0.0013).cos()).collect();
    for (from, to) in [(44100, 16000), (24000, 48000), (8000, 48000), (48000, 48000)] {
        let whole = resample(&x, from, to, SHARP);
        assert_eq!(whole.len(), (x.len() * to as usize).div_ceil(from as usize));
        if from != to {
            let (mut r, mut pieces) = (Resampler::new(from, to, SHARP), Vec::new());
            x.chunks(77).for_each(|c| r.push(c, &mut pieces));
            r.finish(&mut pieces);
            assert_eq!(whole, pieces);
        }
    }
    let level = |hz: f64| {
        let x: Vec<f32> = (0..24000).map(|i| (2.0 * std::f64::consts::PI * hz * i as f64 / 24000.0).sin() as f32).collect();
        let y = resample(&x, 24000, 48000, SHARP);
        // The tone itself by correlation over whole periods, and everything else.
        let (mut s, mut c, mut all) = (0.0, 0.0, 0.0);
        for (i, v) in y.iter().enumerate().skip(8000).take(28800) {
            let a = 2.0 * std::f64::consts::PI * hz * i as f64 / 48000.0;
            (s, c, all) = (s + *v as f64 * a.sin(), c + *v as f64 * a.cos(), all + (*v as f64).powi(2));
        }
        let tone = (s * s + c * c) / 14400f64.powi(2);
        (10.0 * tone.log10(), 10.0 * ((all / 14400.0 - tone).max(1e-12) / tone).log10())
    };
    for hz in [100.0, 8000.0, 11000.0, 11600.0] {
        let (tone, rest) = level(hz);
        println!("{hz} Hz: {tone:.2} dB, everything else {rest:.0} dB below");
        assert!(tone.abs() < 0.1 && rest < -70.0, "{hz}");
    }
}

#[test]
fn spectra_match_the_networks_own() {
    let g = golden("prompt_mel");
    let mel = voice_mel(&f32s(&g["in_wav24"]));
    // Rows here, columns there.
    let frames = mel.len() / MELS;
    let turned: Vec<f32> = (0..MELS * frames).map(|i| mel[i % frames * MELS + i / frames]).collect();
    let g_tok = golden("tokenizer");
    let (e, top) = (error(&turned, &g["out_mel"]), loudest(&f32s(&g_tok["in_wav16"])) as f64);
    println!("mel {e:.1e}, loudest {top} against {}", g_tok["out_top"].1[0]);
    assert!(e < 1e-4 && (top - g_tok["out_top"].1[0]).abs() < 1e-3);
}

#[test]
fn silence_gate_matches_the_reference() {
    let g = golden("quiet");
    let level = levels(&f32s(&g["in_wav16"]));
    assert!(level.iter().zip(&g["in_levels"].1).all(|(a, b)| (a - b).abs() < 1e-3));
    let same = |mask: Vec<bool>, name: &str| assert!(mask.iter().map(|m| *m as u8 as f64).eq(g[name].1.iter().copied()), "{name}");
    same(quiet(&level, &level), "out_file");
    same(quiet(&level[10..60], &level[..60]), "out_live_60");
}

#[test]
fn rumble_does_not_count_as_speech() {
    let level = |hz: f64| {
        let x: Vec<f32> = (0..16000).map(|i| (2.0 * std::f64::consts::PI * hz * i as f64 / 16000.0).sin() as f32).collect();
        decibels(&without_rumble(&x)[4000..]) + 3.01
    };
    println!("50 Hz {:.1} dB, 150 Hz {:.1} dB, 400 Hz {:.1} dB", level(50.0), level(150.0), level(400.0));
    assert!((level(50.0) + 19.1).abs() < 0.3 && (level(150.0) + 3.0).abs() < 0.1 && level(400.0).abs() < 0.2);
}

#[test]
fn noise_is_normal_and_belongs_to_its_frame() {
    let x: Vec<f64> = (0..4000).flat_map(noise).map(f64::from).collect();
    let n = x.len() as f64;
    let moment = |p: i32| x.iter().map(|v| v.powi(p)).sum::<f64>() / n;
    // Neighbouring frames and neighbouring bands have nothing to do with each other.
    let tied = |lag: usize| x.iter().zip(&x[lag..]).map(|(a, b)| a * b).sum::<f64>() / n;
    println!("mean {:.4}, variance {:.4}, kurtosis {:.3}, lags {:.4} {:.4}", moment(1), moment(2), moment(4), tied(1), tied(MELS));
    assert!(moment(1).abs() < 0.01 && (moment(2) - 1.0).abs() < 0.02 && (moment(4) - 3.0).abs() < 0.08);
    assert!(tied(1).abs() < 0.01 && tied(MELS).abs() < 0.01 && noise(7) == noise(7));
}

// ---- voices ---------------------------------------------------------------------------------------

fn made_up(seed: f32) -> FileVoice {
    let mel = (0..2 * PROMPT * MELS).map(|i| ((i as f32 * 0.01 + seed).sin() * 4.0) - 5.0).collect();
    let tokens = (0..PROMPT).map(|i| ((i * 37 + seed as usize) % 6561) as f32).collect();
    FileVoice { tokens, mel, timbre: (0..TIMBRE).map(|i| (i as f32 + seed).cos()).collect() }
}

fn as_voice(v: &FileVoice) -> Voice {
    Voice { info: MockStudio::default().voices()[0].info.clone(), data: v.join([0.5; 256].into()) }
}

use crate::Studio;

#[test]
fn voices_survive_storage() {
    let (a, b) = (made_up(1.0), made_up(2.0));
    let voice = as_voice(&a);
    assert_eq!(FileVoice::of(&voice).unwrap(), a);
    assert_eq!(voice.data.vectors[0].len(), 256, "the live engine finds its vector first");
    let text = serde_json::to_string(&voice).unwrap();
    assert_eq!(FileVoice::of(&serde_json::from_str(&text).unwrap()).unwrap(), a);
    let file = Library::write(&[("p001".into(), a.clone()), ("p002".into(), b)]);
    let library = Library::read(&file).unwrap();
    assert_eq!(library.speakers().collect::<Vec<_>>(), ["p001", "p002"]);
    let back = library.get("p001").unwrap();
    assert_eq!(back.tokens, a.tokens);
    assert!(back.mel.iter().zip(&*a.mel).all(|(x, y)| (x - y).abs() < 0.005));
    println!("{} kB per voice in the library, {} kB as text", file.len() / 2000, text.len() / 1000);
    assert!(Library::read(&file[..file.len() - 1]).is_none() && library.get("p003").is_none());
}

#[test]
fn voices_of_other_engines_and_broken_ones_are_refused() {
    let good = made_up(1.0);
    let refuse = |change: &dyn Fn(&mut VoiceData)| {
        let mut v = as_voice(&good);
        change(&mut v.data);
        assert!(FileVoice::of(&v).is_err());
    };
    refuse(&|d| d.vectors.truncate(1));
    refuse(&|d| d.vectors[1] = [9000.0; PROMPT].into());
    refuse(&|d| d.vectors[2] = d.vectors[2][1..].into());
    refuse(&|d| d.vectors[3] = [f32::NAN; TIMBRE].into());
    refuse(&|d| d.vectors[3] = [0.0; TIMBRE].into());
}

#[test]
fn blends_lie_between() {
    let (a, b) = (made_up(1.0), made_up(2.0));
    let v = FileVoice::blend(&[(a.clone(), 1.0), (b.clone(), 3.0)]).unwrap();
    // Three quarters of the clip and of the timbre come from the second voice.
    assert_eq!((&v.tokens[..188], &v.tokens[188..]), (&b.tokens[..188], &a.tokens[..62]));
    let like = |x: &FileVoice| {
        let dot = |p: &[f32], q: &[f32]| p.iter().zip(q).map(|(a, b)| a * b).sum::<f32>();
        dot(&v.timbre, &x.timbre) / (dot(&v.timbre, &v.timbre) * dot(&x.timbre, &x.timbre)).sqrt()
    };
    assert!(like(&b) > like(&a));
    assert!(FileVoice::blend(&[]).is_none() && FileVoice::blend(&[(a, 0.0)]).is_none());
}

// ---- the networks ---------------------------------------------------------------------------------

/// One test at a time: each uses more than a gigabyte.
static TURN: Mutex<()> = Mutex::new(());

static FILES: LazyLock<Option<Arc<Files>>> = LazyLock::new(|| {
    let places = Places::of_project().ok()?;
    if !places.models.join(FOLDER).join("weights.bin").exists() {
        return None;
    }
    Some(Arc::new(Files::open(Runtime::open(places, || {}).unwrap()).unwrap()))
});

/// Every test that cannot run says so.
fn the_files() -> Option<&'static Arc<Files>> {
    if FILES.is_none() {
        println!("SKIPPED: no models");
    }
    FILES.as_ref()
}

#[test]
fn built_in_data_is_complete() {
    let spec = Spec::built_in();
    for r in [Role::Tokenizer, Role::Timbre, Role::Encoder, Role::Prompt, Role::Flow, Role::Vocoder, Role::Speech, Role::SecondEar, Role::Fit] {
        let (g, s) = (spec.graph(r), shape(r));
        assert_eq!((g.inputs.len(), g.outputs.len().min(s.outputs.len()), g.free.len()), (s.inputs.len(), s.outputs.len(), s.free.len()), "{r:?}");
        assert!(g.model.bytes > 0 && g.model.sha256.len() == 64);
    }
    let whole = |f: &ModelFile| f.bytes > 0 && f.sha256.len() == 64;
    assert!(whole(&spec.weights) && whole(&spec.voices));
}

/// Runs a network on the inputs of its golden vectors and compares the outputs.
#[test]
fn networks_match_the_reference() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let Some(files) = the_files() else { return };
    // The weights are stored in 8 or 16 bits, so the results differ a little.
    for (role, name, limit) in [
        (Role::Timbre, "speaker", 0.005),
        (Role::Encoder, "encoder_mf", 0.02),
        (Role::Prompt, "prompt_mf", 0.06),
        (Role::Flow, "cached_mf", 0.03),
        (Role::Vocoder, "vocoder", 0.005),
    ] {
        let (g, spec) = (golden(name), files.spec().graph(role));
        let part = |kind: &str, names: &[String]| names.iter().map(|n| g[&format!("{kind}_{n}")].0.clone()).collect::<Vec<_>>();
        let (inputs, outputs) = (part("in", &spec.inputs), part("out", &spec.outputs));
        let free = match role {
            Role::Encoder | Role::Timbre => vec![inputs[0][1]],
            Role::Flow => vec![inputs[0][2], inputs[6][2]],
            _ => vec![inputs[0][2]],
        };
        let on_cpu = GraphSpec { device: Device::Cpu, ..spec.clone() };
        let mut net = files.runtime.graph(FOLDER, &on_cpu, &Shape { inputs, outputs, free }).unwrap();
        for (i, n) in spec.inputs.iter().enumerate() {
            let x = &g[&format!("in_{n}")];
            if n == "tokens" {
                net.input_i64(i).iter_mut().zip(&x.1).for_each(|(a, b)| *a = *b as i64);
            } else {
                net.input(i).copy_from_slice(&f32s(x));
            }
        }
        net.run().unwrap();
        for (i, n) in spec.outputs.iter().enumerate() {
            let e = error(net.output(i), &g[&format!("out_{n}")]);
            println!("{name}.{n}: {e:.1e}");
            assert!(e < limit, "{name}.{n}: {e}");
        }
    }
}

#[test]
fn every_library_voice_can_speak_in_files() {
    let Some(files) = the_files() else { return };
    let entries = &crate::library::Library::built_in().entries;
    let missing: Vec<_> = entries.iter().filter(|e| files.library().voice(&e.parts).is_none()).map(|e| &e.info.name).collect();
    println!("{} voices, {} clips", entries.len(), files.library().speakers().count());
    assert!(missing.is_empty(), "{missing:?}");
}

#[test]
fn a_clip_becomes_the_reference_voice() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let Some(files) = the_files() else { return };
    let g = golden("voice_p276");
    let v = files.ear().unwrap().voice(&f32s(&g["in_wav24"]), 24000).unwrap();
    let same = v.tokens.iter().zip(&g["tokens"].1).filter(|(a, b)| **a as f64 == **b).count();
    let along = |a: &[f32], b: &[f64]| {
        let dot = |x: &dyn Fn(usize) -> f64, y: &dyn Fn(usize) -> f64| (0..b.len()).map(|i| x(i) * y(i)).sum::<f64>();
        let (a, b) = (|i: usize| a[i] as f64, |i: usize| b[i]);
        dot(&a, &b) / (dot(&a, &a) * dot(&b, &b)).sqrt()
    };
    let alike = along(&v.timbre, &g["xvector"].1);
    println!("{same} of {} tokens are the same, timbre {alike:.4}", v.tokens.len());
    assert!(same >= 225 && alike > 0.995);
}

// ---- whole files ----------------------------------------------------------------------------------

fn decibels(x: &[f32]) -> f32 {
    10.0 * (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32 + 1e-12).log10()
}

/// Level of each 10 ms at 48 kHz, smoothed over 50 ms, without the noise floor.
fn contour(x: &[f32]) -> Vec<f32> {
    let p: Vec<f32> = x.chunks(480).map(|c| c.iter().map(|v| v * v).sum::<f32>() / 480.0).collect();
    p.windows(5).map(|w| (w.iter().sum::<f32>() / 5.0 + 1e-5).ln()).collect()
}

fn correlation(a: &[f32], b: &[f32]) -> f32 {
    let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len() as f32;
    let (ma, mb) = (mean(a), mean(b));
    let (mut ab, mut aa, mut bb) = (0.0, 0.0, 0.0);
    a.iter().zip(b).for_each(|(x, y)| (ab, aa, bb) = (ab + (x - ma) * (y - mb), aa + (x - ma).powi(2), bb + (y - mb).powi(2)));
    ab / (aa * bb).sqrt()
}

#[test]
fn files_keep_length_start_and_silence() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let Some(files) = the_files() else { return };
    let voice = as_voice(files.library().get("p311").unwrap());
    let mut engine = files.engine().unwrap();
    let mut convert = |x: &[f32], rate: u32| engine.convert(x, rate, &voice, Params::default(), &mut |_| ControlFlow::Continue(())).unwrap();
    // A woman's voice into a man's.
    let speech = f32s(&golden("voice_p276")["in_wav24"])[12_000..72_000].to_vec();

    for (rate, x) in [(24_000, speech.clone()), (44_100, resample(&speech, 24_000, 44_100, SHARP)), (48_000, resample(&speech, 24_000, 48_000, SHARP))] {
        let y = convert(&x, rate);
        assert_eq!((y.rate, y.audio.len()), (48_000, (x.len() * 48_000).div_ceil(rate as usize)));
        let (a, b) = (contour(&resample(&x, rate, 48_000, SHARP)), contour(&y.audio));
        let n = a.len().min(b.len()) - 20;
        // The input moved by -100 to +100 ms against the output.
        let fit = |lag: usize| if lag < 10 { correlation(&a[10 - lag..n], &b[..n + lag - 10]) } else { correlation(&a[..n], &b[lag - 10..][..n]) };
        let best = (0..21).max_by(|a, b| fit(*a).total_cmp(&fit(*b))).unwrap();
        println!("{rate} Hz: loudness fits best at {} ms, correlation {:.2}, level {:.1} dBFS", 10 * best as i32 - 100, fit(best), decibels(&y.audio));
        assert!(fit(best) > 0.8 && best.abs_diff(10) <= 2);
        // Honest about the band: nothing above 12 kHz.
        let low = resample(&y.audio, 48_000, 24_000, SHARP);
        let back = resample(&low, 24_000, 48_000, SHARP);
        let above: Vec<f32> = y.audio.iter().zip(&back).map(|(a, b)| a - b).collect();
        println!("  above 12 kHz: {:.0} dBFS", decibels(&above[4800..above.len() - 4800]));
        assert!(decibels(&above[4800..above.len() - 4800]) < -75.0);
    }

    let quiet = convert(&vec![0.0; 48_000], 48_000);
    assert!(quiet.audio.len() == 48_000 && decibels(&quiet.audio) < -100.0);
    assert!(convert(&[], 48_000).audio.is_empty() && resample(&[0.5; 9], 0, 48_000, SHARP).is_empty());
    assert_eq!(convert(&[0.1; 7], 48_000).audio.len(), 7);

    // A pause with room noise stays quiet, and one broken sample breaks nothing.
    let hiss = |i: usize| noise(1_000_000 + (i / MELS) as u64)[i % MELS] * 10f32.powf(-45.0 / 20.0);
    let mut x: Vec<f32> = speech.iter().copied().chain(std::iter::repeat_n(0.0, 72_000)).enumerate().map(|(i, v)| v + hiss(i)).collect();
    x[100] = f32::NAN;
    let y = convert(&x, 24_000).audio;
    let pause = &y[2 * speech.len() + 14_400..];
    println!("a pause with noise at -45 dBFS comes out at {:.0} dBFS, the loudest 50 ms at {:.0}", decibels(pause), pause.chunks(2400).map(decibels).fold(-200.0, f32::max));
    assert!(y.iter().all(|v| v.is_finite()) && pause.chunks(2400).all(|c| decibels(c) < -60.0));
}

#[test]
fn jobs_report_progress_and_stop() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let Some(files) = the_files() else { return };
    let voice = as_voice(files.library().get("p276").unwrap());
    let mut engine = files.engine().unwrap();
    let speech = f32s(&golden("voice_p276")["in_wav24"])[..96_000].to_vec();
    let mut run = |stop: f32| {
        let mut seen = Vec::new();
        let y = engine.convert(&speech, 24_000, &voice, Params::default(), &mut |p| {
            seen.push(p);
            if p >= stop { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
        });
        (y, seen)
    };
    let (whole, seen) = run(2.0);
    println!("{seen:.2?}");
    assert!(seen.is_sorted() && seen[0] == 0.0 && seen.last() == Some(&1.0) && seen.len() >= 4);
    let (stopped, seen) = run(0.5);
    assert_eq!(stopped, Err(VoiceError::Cancelled));
    assert!(*seen.last().unwrap() < 0.99);
    // A stopped job leaves nothing behind, and the same input gives the same output.
    assert!(run(2.0).0 == whole);
    let nobody = Voice { data: VoiceData { engine: "mock".into(), vectors: vec![] }, ..voice.clone() };
    assert!(matches!(engine.convert(&speech, 24_000, &nobody, Params::default(), &mut |_| ControlFlow::Continue(())), Err(VoiceError::Unsupported(_))));
}

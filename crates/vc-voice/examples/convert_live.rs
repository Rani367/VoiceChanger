//! Runs recordings through the live engine block by block, the way a microphone would, so that
//! `tools/ml/score.py` can judge the result and `out/rvc-stream` can be compared with it.
//!
//! ```text
//! cargo run --release -p vc-voice --example convert_live -- OUT [--quality best] [--sources A,B] [--targets p227,p311]
//!   --in DIR      recordings SOURCE.wav (testdata/sources)     --gate DB     fixed gate threshold instead of automatic
//!   --noise FILE  raw f32 noise in the order the engine asks   --paced       blocks arrive in real time; prints times
//!   --pipeline on|off                                          --seconds N   use only the start of each recording
//!   --expression X   --semitones X (added to the automatic match)            --plain-threads  no raised priority
//!   --compile        first compile what the data wants on the graphics processor
//! ```

use serde_json::Value;
use std::{collections::HashMap, error::Error, fs, path::PathBuf, sync::Arc, time::{Duration, Instant}};
use vc_voice::{
    LiveEngine, Params, Quality, Studio, Voice, VoiceData, mock::MockStudio, runtime::{Places, Runtime}, rvc::{ENGINE, Rvc, Threshold},
};

/// Any WAV file as mono at 48 kHz.
fn load(path: &PathBuf) -> Result<Vec<f32>, Box<dyn Error>> {
    let mut r = hound::WavReader::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let spec = r.spec();
    let all: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => r.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => r.samples::<i32>().map(|s| s.map(|v| v as f32 / (1u32 << (spec.bits_per_sample - 1)) as f32)).collect::<Result<_, _>>()?,
    };
    let x: Vec<f32> = all.chunks_exact(spec.channels.into()).map(|c| c.iter().sum::<f32>() / c.len() as f32).collect();
    if spec.sample_rate == 48_000 {
        return Ok(x);
    }
    // Band-limited interpolation with a Hann window, 32 samples to either side.
    let (step, n) = (f64::from(spec.sample_rate) / 48_000.0, x.len());
    let cut = 0.96 * step.recip().min(1.0);
    let at = |t: f64| {
        let near = (t.floor() as i64 - 31).max(0) as usize..(t.floor() as i64 + 33).min(n as i64) as usize;
        near.map(|i| {
            let d = t - i as f64;
            let sinc = if d == 0.0 { cut } else { (std::f64::consts::PI * cut * d).sin() / (std::f64::consts::PI * d) };
            f64::from(x[i]) * sinc * (std::f64::consts::PI * d / 66.0).cos().powi(2)
        })
        .sum::<f64>() as f32
    };
    Ok((0..(n as f64 / step) as usize).map(|i| at(i as f64 * step)).collect())
}

fn save(path: PathBuf, y: &[f32]) -> Result<(), Box<dyn Error>> {
    let spec = hound::WavSpec { channels: 1, sample_rate: 48_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(path, spec)?;
    y.iter().try_for_each(|v| w.write_sample((v * 32767.0).round_ties_even().clamp(-32768.0, 32767.0) as i16))?;
    Ok(w.finalize()?)
}

fn raise_priority() {
    #[cfg(target_os = "macos")]
    // SAFETY: affects only this thread.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0);
    }
}

fn percentile(v: &mut [f32], p: f32) -> f32 {
    v.sort_by(f32::total_cmp);
    v.get(((v.len() as f32 - 1.0) * p).round() as usize).copied().unwrap_or(f32::NAN)
}

fn main() -> Result<(), Box<dyn Error>> {
    let (mut options, mut out) = (HashMap::new(), None);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.strip_prefix("--") {
            Some(flag @ ("paced" | "plain-threads" | "compile")) => drop(options.insert(flag.to_owned(), String::new())),
            Some(key) => drop(options.insert(key.to_owned(), args.next().ok_or("an option lacks its value")?)),
            None => out = Some(PathBuf::from(a)),
        }
    }
    let get = |k: &str, default: &str| options.get(k).cloned().unwrap_or_else(|| default.into());
    let out = out.ok_or("name an output folder")?;
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let paced = options.contains_key("paced");

    let places = Places::of_project()?;
    let read = |name: &str| -> Result<Value, Box<dyn Error>> { Ok(serde_json::from_slice(&fs::read(places.models.join("rvc").join(name))?)?) };
    let (table, medians) = (read("speakers.json")?, read("source_f0.json")?);
    let opened = Instant::now();
    let rvc = Rvc::open(Runtime::open(places.clone(), if options.contains_key("plain-threads") { || {} } else { raise_priority })?)?;
    let quality = match get("quality", "best").as_str() {
        "fastest" => Quality::Fastest,
        "balanced" => Quality::Balanced,
        "best" => Quality::Best,
        q => return Err(format!("{q} is not a quality").into()),
    };
    let mut setting = rvc.spec().setting(quality);
    if let Some(p) = options.get("pipeline") {
        setting.pipeline = p == "on";
    }
    if options.contains_key("compile") {
        let started = Instant::now();
        rvc.compile(quality)?;
        println!("compiled in {:.1} s", started.elapsed().as_secs_f32());
    }
    let gate = options.get("gate").map(|db| db.parse().map(Threshold::Fixed)).transpose()?.unwrap_or(Threshold::Automatic);
    let noise = options.get("noise").map(fs::read).transpose()?.map(|b| b.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect::<Vec<_>>());
    let build = || rvc.live_for_test(setting, gate, noise.clone());
    let mut engine = build()?;
    let loaded = opened.elapsed();
    if paced {
        engine.warm_up()?;
        println!("loaded in {:.1} s, warm after {:.1} s", loaded.as_secs_f32(), opened.elapsed().as_secs_f32());
    }
    fs::create_dir_all(&out)?;
    let info = MockStudio::default().voices()[0].info.clone();
    let n = engine.block();
    let mut times: [Vec<f32>; 7] = Default::default();
    let mut late = 0;

    for source in get("sources", "Butter,Antoni,Andrea,Blake").split(',') {
        let mut x = load(&PathBuf::from(get("in", &root.join("testdata/sources").to_string_lossy())).join(format!("{source}.wav")))?;
        x.truncate((48_000.0 * get("seconds", "1e6").parse::<f32>()?) as usize);
        let length = x.len();
        // Silence after the end flushes the last words out.
        x.resize((length + engine.latency()).next_multiple_of(n), 0.0);
        for target in get("targets", "p227,p311,p276,p300").split(',') {
            let row = table["voices"].as_array().and_then(|v| v.iter().find(|v| v["speaker"] == target)).ok_or("no such speaker")?;
            let vector = rvc.speaker(row["id"].as_u64().ok_or("no row")? as usize).ok_or("no vector")?.clone();
            let semitones = 12.0 * (row["median_f0"].as_f64().ok_or("no pitch")? / medians[source].as_f64().ok_or("the source's pitch is unknown")?).log2() as f32;
            if noise.is_some() {
                // The recorded noise starts again with every file.
                engine = build()?;
            }
            engine.reset();
            engine.set_voice(&Arc::new(Voice { info: info.clone(), data: VoiceData { engine: ENGINE.into(), vectors: vec![vector] } }))?;
            engine.set_params(Params { semitones: semitones + get("semitones", "0").parse::<f32>()?, expression: get("expression", "0").parse()? });
            let mut y = vec![0.0; x.len()];
            let start = Instant::now();
            for (i, (x, y)) in x.chunks_exact(n).zip(y.chunks_exact_mut(n)).enumerate() {
                if paced {
                    let due = start + Duration::from_secs_f64((i + 1) as f64 * n as f64 / 48_000.0);
                    std::thread::sleep(due.saturating_duration_since(Instant::now()));
                }
                let called = Instant::now();
                engine.process(x, y);
                let waited = called.elapsed().as_secs_f32();
                let t = engine.times();
                if i > 1 {
                    times.iter_mut().zip([t.pitch, t.content, t.latent, t.decoder, t.whole - t.pitch.max(t.content) - t.latent - t.decoder, t.whole, waited]).for_each(|(v, t)| v.push(1000.0 * t));
                    late += (t.whole > n as f32 / 48_000.0 * if setting.pipeline { 2.0 } else { 1.0 }) as usize;
                }
            }
            save(out.join(format!("{source}__{target}.wav")), &y[engine.latency()..][..length])?;
        }
    }
    println!(
        "{quality:?}: delay {} ms and one block of {} ms, pipeline {}, gate at {:.0} dBFS, {} blocks, {late} late, {:?}",
        engine.latency() / 48, n / 48, setting.pipeline, engine.gate_threshold(), times[0].len(), engine.devices()
    );
    for (name, v) in ["pitch", "content", "latent", "decoder", "all the rest", "whole", "process waits"].into_iter().zip(&mut times) {
        println!("  {name:14} p5 {:5.1}  p50 {:5.1}  p95 {:5.1}  p99 {:5.1}  max {:5.1} ms", percentile(v, 0.05), percentile(v, 0.5), percentile(v, 0.95), percentile(v, 0.99), percentile(v, 1.0));
    }
    Ok(())
}

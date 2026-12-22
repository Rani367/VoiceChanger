//! Runs recordings through the file engine, for `tools/ml/score.py`, and makes the library's voices for it.
//!
//! ```text
//! cargo run --release -p vc-voice --example convert_files -- OUT [--sources A,B] [--targets p227,p311] [--seconds N (repeats the recording)]
//!     [--clip FILE.wav (a new voice from this file instead of --targets)] [--gpu (compiles first)] [--quiet DB (sets the level)]
//! cargo run --release -p vc-voice --example convert_files -- --make-voices      writes models/onnx/files/voices.bin
//! ```

use std::{collections::HashMap, error::Error, fs, ops::ControlFlow, path::Path, sync::Arc, time::Instant};
use vc_voice::{
    FileEngine, Params, Studio, Voice,
    chatterbox::{FOLDER, FileVoice, Files, Library},
    mock::MockStudio,
    runtime::{Places, Runtime},
};

type Fallible<T> = Result<T, Box<dyn Error>>;

/// Any WAV file as mono, with its rate.
fn load(path: &Path) -> Fallible<(Vec<f32>, u32)> {
    let mut r = hound::WavReader::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let spec = r.spec();
    let all: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => r.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => r.samples::<i32>().map(|s| s.map(|v| v as f32 / (1u32 << (spec.bits_per_sample - 1)) as f32)).collect::<Result<_, _>>()?,
    };
    Ok((all.chunks_exact(spec.channels.into()).map(|c| c.iter().sum::<f32>() / c.len() as f32).collect(), spec.sample_rate))
}

fn save(path: &Path, y: &[f32], rate: u32) -> Fallible<()> {
    let spec = hound::WavSpec { channels: 1, sample_rate: rate, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(path, spec)?;
    // Dither of one step: otherwise pauses become exact zeros, which the speaker score takes for a trait of the voice.
    let mut state = 1u32;
    let mut random = || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 8) as f32 / (1 << 24) as f32
    };
    y.iter().try_for_each(|v| w.write_sample((v * 32767.0 + random() - random()).round().clamp(-32768.0, 32767.0) as i16))?;
    Ok(w.finalize()?)
}

fn make_voices(files: &Files, clips: &Path, to: &Path) -> Fallible<()> {
    let mut ear = files.ear()?;
    let mut paths: Vec<_> = fs::read_dir(clips)?.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "wav")).collect();
    paths.sort();
    let mut voices = Vec::new();
    for p in &paths {
        let (x, rate) = load(p)?;
        let name = p.file_stem().unwrap_or_default().to_string_lossy();
        voices.push((name.split('_').next().unwrap_or(&name).to_owned(), ear.voice(&x[..x.len().min(10 * rate as usize)], rate)?));
    }
    let bytes = Library::write(&voices);
    fs::write(to, &bytes)?;
    println!("{} voices, {} kB in {}", voices.len(), bytes.len() / 1000, to.display());
    Ok(())
}

fn main() -> Fallible<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let options: HashMap<&str, &str> = args.windows(2).filter(|w| w[0].starts_with("--")).map(|w| (&w[0][2..], w[1].as_str())).collect();
    let flag = |name: &str| args.iter().any(|a| a.strip_prefix("--") == Some(name));
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let places = Places::of_project()?;
    let started = Instant::now();
    let runtime = Runtime::open(places.clone(), || {})?;
    if flag("make-voices") {
        return make_voices(&Files::open_without_voices(runtime)?, &root.join("models/voices/vctk"), &places.models.join(FOLDER).join("voices.bin"));
    }
    let files = Arc::new(if options.contains_key("clip") { Files::open_without_voices(runtime)? } else { Files::open(runtime)? });
    if flag("gpu") {
        files.compile()?;
        println!("compiled after {:.1} s", started.elapsed().as_secs_f32());
    }
    let out = Path::new(args.first().filter(|a| !a.starts_with("--")).ok_or("name a folder for the results")?);
    fs::create_dir_all(out)?;
    let list = |name: &str, all: &'static str| options.get(name).copied().unwrap_or(all).split(',').map(str::to_owned).collect::<Vec<_>>();
    let info = MockStudio::default().voices()[0].info.clone();
    let voice = |v: &FileVoice| Voice { info: info.clone(), data: v.join(Arc::from([0.0; 256])) };
    let targets: Vec<(String, Voice)> = match options.get("clip") {
        Some(path) => {
            let (x, rate) = load(Path::new(path))?;
            vec![(Path::new(path).file_stem().unwrap_or_default().to_string_lossy().into(), voice(&files.ear()?.voice(&x, rate)?))]
        }
        None => {
            let known = |t: &String| files.library().get(t).map(|v| (t.clone(), voice(v))).ok_or_else(|| format!("no voice {t}"));
            list("targets", "p227,p311,p276,p300").iter().map(known).collect::<Result<_, _>>()?
        }
    };
    let mut engine = files.engine()?;
    println!("ready after {:.1} s", started.elapsed().as_secs_f32());
    for (name, voice) in &targets {
        for source in list("sources", "Butter,Antoni,Andrea,Blake") {
            let (mut x, rate) = load(&root.join(format!("testdata/sources/{source}.wav")))?;
            if let Some(s) = options.get("seconds") {
                x = x.iter().copied().cycle().take(s.parse::<usize>()? * rate as usize).collect();
            }
            if let Some(db) = options.get("quiet") {
                let gain = 10f32.powf(db.parse::<f32>()? / 20.0);
                x.iter_mut().for_each(|v| *v *= gain);
            }
            let (from, mut first) = (Instant::now(), 0.0);
            let watch = &mut |p: f32| {
                first = if p > 0.0 && first == 0.0 { from.elapsed().as_secs_f32() } else { first };
                ControlFlow::Continue(())
            };
            let y = engine.convert(&x, rate, voice, Params::default(), watch)?;
            save(&out.join(format!("{source}__{name}.wav")), &y.audio, y.rate)?;
            let (took, long) = (from.elapsed().as_secs_f32(), x.len() as f32 / rate as f32);
            println!("{source}__{name}: {long:.1} s in {took:.1} s, {:.1} times as fast as it plays (first progress after {first:.1} s)", long / took);
        }
    }
    Ok(())
}

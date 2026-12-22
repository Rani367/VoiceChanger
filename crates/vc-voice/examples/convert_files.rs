//! Runs recordings through the file engine, for `tools/ml/score.py`, and makes the library's voices for it.
//!
//! ```text
//! cargo run --release -p vc-voice --example convert_files -- OUT [--in DIR (testdata/sources)] [--sources A,B] [--targets p227,p311] [--seconds N (repeats the recording)]
//!     [--clip FILE.wav --pitch HZ (a new voice from this file instead of --targets, and its median pitch; also through the live engine)] [--gpu (compiles first)] [--quiet DB (sets the level)]
//! cargo run --release -p vc-voice --example convert_files -- --make-voices      writes files/voices.bin in the model folder (VC_MODELS=models/onnx)
//! ```

mod shared;

use shared::{Fallible, load, save};
use std::{collections::HashMap, fs, ops::ControlFlow, path::Path, sync::Arc, time::Instant};
use vc_voice::{
    FileEngine, LiveEngine, Params, Quality, Studio, Voice,
    chatterbox::{FOLDER, FileVoice, Files, Library, SHARP, resample},
    mock::MockStudio,
    runtime::{Places, Runtime},
    rvc::{Options as Tweaks, Plan, Rvc, RvcLive},
};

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

/// The same voice in the live engine at its best quality, block by block, with the delay removed.
fn live(engine: &mut RvcLive, root: &Path, source: &str, voice: &Voice, x: &[f32], rate: u32, to: &Path) -> Fallible<()> {
    let medians: serde_json::Value = serde_json::from_slice(&fs::read(root.join("models/onnx/rvc/source_f0.json"))?)?;
    let own = medians[source].as_f64().ok_or("the source's pitch is unknown")? as f32;
    engine.set_voice(&Arc::new(voice.clone()))?;
    engine.set_params(Params { semitones: 12.0 * (voice.info.pitch.median / own).log2(), expression: 0.0 });
    let y = engine.convert_all(&resample(x, rate, 48_000, SHARP), |_| true).ok_or("stopped")?;
    save(to, &y, 48_000)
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
    let files = Arc::new(Files::open(runtime.clone())?);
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
            let (from, mut info) = (Instant::now(), info.clone());
            info.pitch.median = options.get("pitch").ok_or("--pitch is missing")?.parse()?;
            let voice = files.clone_voice(&x, rate, info, |_| Ok(()))?;
            println!("cloned in {:.0} s", from.elapsed().as_secs_f32());
            vec![(Path::new(path).file_stem().unwrap_or_default().to_string_lossy().into(), voice)]
        }
        None => {
            let known = |t: &String| files.library().get(t).map(|v| (t.clone(), voice(v))).ok_or_else(|| format!("no voice {t}"));
            list("targets", "p227,p311,p276,p300").iter().map(known).collect::<Result<_, _>>()?
        }
    };
    let mut engine = files.engine()?;
    let live_of = |rvc: Rvc| rvc.live_with(&Plan { wait: 0, ..rvc.guess(Quality::Best) }, Tweaks { patient: true, ..Tweaks::default() });
    let mut live_engine = options.get("clip").map(|_| Rvc::open(runtime.clone()).and_then(live_of)).transpose()?;
    println!("ready after {:.1} s", started.elapsed().as_secs_f32());
    for (name, voice) in &targets {
        for source in list("sources", "Butter,Antoni,Andrea,Blake") {
            let (mut x, rate) = load(&options.get("in").map_or(root.join("testdata/sources"), |d| d.into()).join(format!("{source}.wav")))?;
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
            if let Some(live_engine) = &mut live_engine {
                live(live_engine, &root, &source, voice, &x, rate, &out.join("live").join(format!("{source}__{name}.wav")))?;
            }
            let (took, long) = (from.elapsed().as_secs_f32(), x.len() as f32 / rate as f32);
            println!("{source}__{name}: {long:.1} s in {took:.1} s, {:.1} times as fast as it plays (first progress after {first:.1} s)", long / took);
        }
    }
    Ok(())
}

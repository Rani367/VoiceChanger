//! Runs recordings through the live engine 10 ms at a time, the way a microphone would, so that `tools/ml/score.py`
//! can judge the result, or measures how long it takes.
//!
//! ```text
//! cargo run --release -p vc-voice --example convert_live -- OUT [--sources A,B] [--targets p227,p311 | all]
//!   --plan NETWORKS:SIZE[:THREADS[:WAIT]]   matrix:8_6, eight:8_6:4, graphics:4_6, approved:8_6, ... (default: a guess for this computer)
//!   --in DIR      recordings SOURCE.wav (testdata/sources)     --gate DB     fixed gate threshold instead of automatic
//!   --prime S     the engine has heard the last S seconds of the speaker before (0)    --seconds N   only the start of each recording
//!   --expression X   --semitones X (added to the automatic match)     --gain DB   level of the input
//!   --unguarded   also what the networks make of noise while nobody speaks
//! cargo run --release -p vc-voice --example convert_live -- --paced 20 --plan matrix:8_6 [--plain-threads]
//!                                           no files: blocks at the pace of a microphone for 20 s, and how long they took
//! cargo run --release -p vc-voice --example convert_live -- --make-check SPEECH.wav --to DIR      raw sound for check.npz
//! ```

mod shared;

use serde_json::Value;
use shared::*;
use std::{fs, path::{Path, PathBuf}, sync::Arc, time::{Duration, Instant}};
use vc_voice::{
    LiveEngine, Params, Quality, Voice, VoiceData,
    mock::MockStudio,
    runtime::{Places, Runtime},
    rvc::{ENGINE, Networks, Options as Tweaks, Plan, Rvc, Threshold, tune},
};

fn plan(rvc: &Rvc, o: &Options) -> Fallible<Plan> {
    let mut plan = rvc.guess(Quality::Best);
    if let Some(text) = o.get("plan") {
        let mut parts = text.split(':');
        let networks: Networks = serde_json::from_value(Value::String(parts.next().unwrap_or_default().into()))?;
        let size = parts.next().ok_or("a plan is NETWORKS:SIZE")?.to_owned();
        let threads = parts.next().map_or(Ok(1), str::parse)?;
        let block: usize = size.split('_').next().unwrap_or_default().parse()?;
        plan = Plan { networks, size, threads, wait: parts.next().map_or(Ok(2 * block), str::parse)? };
    }
    Ok(plan)
}

fn main() -> Fallible<()> {
    let o = Options::read();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let opened = Instant::now();
    let runtime = Runtime::open(Places::of_project()?, if o.flag("plain-threads") { || {} } else { raise_priority })?;
    let rvc = Rvc::open(runtime)?;
    if let Some(speech) = o.get("make-check") {
        // Whole blocks of every size.
        let speech = load48(Path::new(speech))?;
        let speech = &speech[..speech.len().min(92_160)];
        let to = Path::new(o.get("to").ok_or("--to is missing")?);
        let write = |name: &str, y: &[f32]| fs::write(to.join(format!("{name}.f32")), y.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>());
        write("input", speech)?;
        for size in rvc.spec().sizes.keys() {
            write(size, &tune::convert_check(&rvc, &tune::reference_plan(size), speech)?.0)?;
        }
        return Ok(());
    }
    let mut plan = plan(&rvc, &o)?;
    let tweaks = || -> Fallible<Tweaks> { Ok(Tweaks { gate: o.get("gate").map(str::parse).transpose()?.map_or(Threshold::Automatic, Threshold::Fixed), guard: !o.flag("unguarded"), patient: !o.flag("paced"), ..Tweaks::default() }) };
    if o.flag("paced") {
        return paced(&rvc, &plan, tweaks()?, o.get("paced").unwrap_or("20").parse()?, &root);
    }

    let out = PathBuf::from(o.first().ok_or("name an output folder")?);
    let read = |name: &str| -> Fallible<Value> { Ok(serde_json::from_slice(&fs::read(root.join("models/onnx/rvc").join(name))?)?) };
    let (table, medians) = (read("speakers.json")?, read("source_f0.json")?);
    let speakers = table["voices"].as_array().ok_or("no list of speakers")?;
    let mut targets = o.list("targets", "p227,p311,p276,p300");
    if targets == ["all"] {
        let library = &vc_voice::library::Library::built_in().entries;
        targets = library.iter().filter(|e| e.parts.len() == 1).map(|e| e.parts[0].speaker.clone()).collect();
        targets.sort();
    }
    plan.wait = 0;
    let mut engine = rvc.live_with(&plan, tweaks()?)?;
    println!("{plan:?}, ready after {:.1} s", opened.elapsed().as_secs_f32());
    let info = MockStudio::voice("test", 1.0, 100.0).info.clone();
    let folder = o.get("in").map_or(root.join("testdata/sources"), PathBuf::from);
    for source in o.list("sources", "Butter,Antoni,Andrea,Blake") {
        let mut x = load48(&folder.join(format!("{source}.wav")))?;
        let gain = 10f32.powf(o.get("gain").unwrap_or("0").parse::<f32>()? / 20.0);
        x.iter_mut().for_each(|v| *v *= gain);
        let heard = (48_000.0 * o.get("prime").unwrap_or("0").parse::<f32>()?) as usize;
        let before = x[x.len() - heard.min(x.len())..].to_vec();
        x.truncate((48_000.0 * o.get("seconds").unwrap_or("1e6").parse::<f32>()?) as usize);
        for target in &targets {
            let row = speakers.iter().find(|v| v["speaker"] == target.as_str()).ok_or_else(|| format!("no speaker {target}"))?;
            let vector = rvc.speaker(row["id"].as_u64().ok_or("no row")? as usize).ok_or("no vector")?.clone();
            let semitones = 12.0 * (row["median_f0"].as_f64().ok_or("no pitch")? / medians[&source].as_f64().ok_or("the source's pitch is unknown")?).log2() as f32;
            engine.set_voice(&Arc::new(Voice { info: info.clone(), data: VoiceData { engine: ENGINE.into(), vectors: vec![vector] } }))?;
            engine.set_params(Params { semitones: semitones + o.get("semitones").unwrap_or("0").parse::<f32>()?, expression: o.get("expression").unwrap_or("0").parse()? });
            if !before.is_empty() {
                engine.prime(&before)?;
            }
            let y = engine.convert_all(&x, |_| true).ok_or("stopped")?;
            save(&out.join(format!("{source}__{target}.wav")), &y, 48_000)?;
        }
        println!("{source}: {:.0} s after the start, {}", opened.elapsed().as_secs_f32(), busy());
    }
    Ok(())
}

/// Runs in real time and prints how long the blocks took.
fn paced(rvc: &Rvc, plan: &Plan, tweaks: Tweaks, seconds: f32, root: &Path) -> Fallible<()> {
    let mut engine = rvc.live_with(plan, tweaks)?;
    engine.set_params(Params { semitones: 5.0, expression: 0.0 });
    engine.warm_up()?;
    let mut x = Vec::new();
    for s in ["Antoni", "Andrea", "english_with_german_accent"] {
        x.extend(load48(&root.join(format!("testdata/sources/{s}.wav")))?);
    }
    let (block, start) = (engine.format().block, Instant::now());
    let mut times: [Vec<f32>; 5] = Default::default();
    let (mut y, mut longest) = ([0.0; 480], 0f32);
    for i in 0..(100.0 * seconds) as usize {
        std::thread::sleep((start + Duration::from_millis(10 * i as u64)).saturating_duration_since(Instant::now()));
        let x = &x.as_chunks::<480>().0[i % (x.len() / 480)];
        let called = Instant::now();
        engine.process(x, &mut y);
        longest = longest.max(called.elapsed().as_secs_f32());
        let t = engine.times();
        // Blocks in which nobody speaks cost nothing and say nothing.
        if i >= 4 * block && (i + 1) % block == 0 && t.work() > 0.0 {
            times.iter_mut().zip([t.pitch, t.content, t.latent, t.decoder, t.whole]).for_each(|(v, t)| v.push(1000.0 * t));
        }
    }
    let ms = 10.0 * block as f32;
    println!("{plan:?}: delay {} ms, {} blocks of {ms} ms, {} missed, process took at most {:.2} ms, {}", (engine.latency() + 480) / 48, times[4].len(), engine.misses(), 1000.0 * longest, busy());
    for (name, v) in ["pitch", "content", "latent", "decoder or whole graph", "hand-over to result"].into_iter().zip(&mut times) {
        println!("  {name:28} p50 {:5.1}  p95 {:5.1}  p99 {:5.1}  max {:5.1} ms", percentile(v, 0.5), percentile(v, 0.95), percentile(v, 0.99), percentile(v, 1.0));
    }
    Ok(())
}

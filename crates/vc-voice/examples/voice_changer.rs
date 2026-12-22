//! The whole way of a voice without the app: a recording through clean-up and the live engine, and through
//! the file engine, with the plans that the start-up test finds for this computer.
//!
//! ```text
//! cargo run --release -p vc-voice --example voice_changer -- IN.wav OUT [--voice Serenade or vctk-p237]
//!   --quality fastest|balanced|best (best)     --no-clean     --live-only     --own LINE.wav   earlier speech of the same person
//!   --offset X    semitones added to the automatic match     --no-hurry   wait for the live engine, on a busy computer
//! cargo run --release -p vc-voice --example voice_changer -- --test       only the start-up test: run this on a new computer
//! ```
//! Writes OUT/clean.wav, which the engines hear, OUT/live.wav, OUT/file.wav, and OUT/live-as-file.wav, the live voice with
//! the longest look ahead.

mod shared;

use shared::*;
use std::{ops::ControlFlow, path::Path, sync::Arc, time::{Duration, Instant}};
use vc_dsp::{Block, clean::Clean};
use vc_voice::{LiveEngine, NeuralStudio, Params, Quality, Studio, Voice, runtime::Places, rvc::Options as Tweaks};

fn test(studio: &NeuralStudio) -> Fallible<()> {
    println!("{}", studio.rvc().runtime().computer());
    println!("before the test: {:?}", studio.plan(Quality::Best));
    let started = Instant::now();
    studio.tune(&mut |p| {
        println!("  {:3.0} %, {}", 100.0 * p, busy());
        ControlFlow::Continue(())
    })?;
    let t = studio.rvc().tuning().ok_or("the answer was not kept")?;
    println!("tested in {:.0} s, {}", started.elapsed().as_secs_f32(), busy());
    for m in &t.measured {
        println!("  {:?} {:5} {} threads: p20 {:5.1}, p50 {:5.1}, p95 {:5.1} ms of {} ms", m.networks, m.size, m.threads, m.p20, m.p50, m.p95, m.block);
    }
    for why in &t.refused {
        println!("  not used: {why}");
    }
    if !t.steady {
        println!("  other programs were busy: the test runs again at a later start, and answers above 90 % do not count");
    }
    for (q, (p, load)) in ["Fastest", "Balanced", "Best"].iter().zip(t.plans.iter().zip(t.loads)) {
        let s = studio.rvc().spec().sizes[&p.size];
        println!("  {q:8} {:?} {}, delay {} ms, load {:.0} %", p.networks, p.size, 10 * (s.block + s.look + p.wait) + 6, 100.0 * load);
    }
    Ok(())
}

fn main() -> Fallible<()> {
    let o = Options::read();
    let opened = Instant::now();
    let studio = NeuralStudio::open(Places::of_project()?, raise_priority)?;
    println!("opened in {:.1} s: {} voices", opened.elapsed().as_secs_f32(), studio.voices().len());
    if o.flag("test") {
        return test(&studio);
    }
    let mut names = std::env::args().skip(1);
    let (input, out) = (names.next().ok_or("name a recording")?, names.next().filter(|n| !n.starts_with("--")).ok_or("name a folder for the results")?);
    let mut x = load48(Path::new(&input))?;
    let length = x.len();
    let wanted = o.get("voice").unwrap_or("Serenade");
    let voice: Arc<Voice> = studio.voices().iter().find(|v| v.info.name == wanted || &*v.info.id.0 == wanted).ok_or("no such voice")?.clone();
    let quality = match o.get("quality").unwrap_or("best") {
        "fastest" => Quality::Fastest,
        "balanced" => Quality::Balanced,
        _ => Quality::Best,
    };

    // Clean-up brings speech to about -23 dBFS. Its delay is taken off, as the live graph accounts for it.
    if !o.flag("no-clean") {
        let mut clean = Clean::new(true);
        clean.prepare(480);
        clean.set_strength(0.6);
        x.resize((length + clean.latency()).next_multiple_of(480), 0.0);
        x.chunks_mut(480).for_each(|c| clean.process(c));
        x.drain(..clean.latency());
        x.truncate(length);
    }
    save(&Path::new(&out).join("clean.wav"), &x, 48_000)?;
    let own = studio.rvc().median_pitch(&x)?.ok_or("nobody speaks in this recording")?;
    let params = Params { semitones: 12.0 * (voice.info.pitch.median / own).log2() + o.get("offset").unwrap_or("0").parse::<f32>()?, expression: 0.0 };
    println!("{own:.0} Hz becomes {} at {:.0} Hz", voice.info.name, voice.info.pitch.median);
    if let Some(line) = o.get("own") {
        studio.know_speaker(&load48(Path::new(line))?);
    }

    // The app calls `studio.live`. Its engines never wait, so on a computer that is busy with other things they miss
    // blocks; that says nothing about the voice.
    let patient = o.flag("no-hurry");
    let mut engine: Box<dyn LiveEngine> = if patient { Box::new(studio.rvc().live_with(&studio.plan(quality), Tweaks { patient, ..Tweaks::default() })?) } else { studio.live(quality)? };
    engine.set_voice(&voice)?;
    engine.set_params(params);
    let warming = Instant::now();
    engine.warm_up()?;
    println!("{:?}, delay {} ms, warm after {:.1} s", studio.plan(quality), (engine.latency() + engine.block()) / 48, warming.elapsed().as_secs_f32());
    let late = engine.latency();
    let mut y = x.clone();
    y.resize((length + late).next_multiple_of(480), 0.0);
    let start = Instant::now();
    for (i, hop) in y.as_chunks_mut::<480>().0.iter_mut().enumerate() {
        if !patient {
            std::thread::sleep((start + Duration::from_millis(10 * i as u64)).saturating_duration_since(Instant::now()));
        }
        let mut heard = [0.0; 480];
        engine.process(hop, &mut heard);
        *hop = heard;
    }
    println!("live: {} blocks missed, load {:.0} %, {}", engine.misses(), 100.0 * engine.load().unwrap_or(0.0), busy());
    save(&Path::new(&out).join("live.wav"), &y[late..][..length], 48_000)?;
    drop(engine);
    if o.flag("live-only") {
        return Ok(());
    }

    for (name, mut engine) in [("live-as-file", studio.file_as_live()?), ("file", studio.file()?)] {
        let from = Instant::now();
        let made = engine.convert(&x, 48_000, &voice, params, &mut |_| ControlFlow::Continue(()))?;
        save(&Path::new(&out).join(name).with_extension("wav"), &made.audio, made.rate)?;
        println!("{name}: {:.1} s of sound in {:.1} s", length as f32 / 48_000.0, from.elapsed().as_secs_f32());
    }
    Ok(())
}

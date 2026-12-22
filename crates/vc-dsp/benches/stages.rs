//! What each stage costs per block of 10 ms: `cargo bench -p vc-dsp --bench stages`.

use std::time::Instant;
use vc_dsp::Block;
use vc_dsp::clean::{AutoGain, Clean, Denoiser, Gate};
use vc_dsp::filter::HighPass;
use vc_dsp::fx::parts::Noise;
use vc_dsp::level::{DeEsser, Finish, Howl, LIVE_LUFS, Limiter, Loudness, Rider};
use vc_dsp::meter::Meter;
use vc_dsp::resample::{Quality, Resampler, convert};
use vc_dsp::shape::{Shape, Shaper};

const BLOCK: usize = 480;

/// A buzz with a moving pitch in light noise: every stage has something to do.
fn voice(seconds: usize) -> Vec<f32> {
    let mut noise = Noise::new(1);
    let mut phase = 0.0f32;
    let sample = |i: usize| {
        let t = i as f32 / 48_000.0;
        phase = (phase + (140.0 + 30.0 * (3.0 * t).sin()) / 48_000.0).fract();
        let syllable = (8.0 * t).sin().max(0.0);
        (0.3 * (1.0 - phase).powi(6) - 0.04) * syllable + 0.01 * noise.step()
    };
    (0..seconds * 48_000).map(sample).collect()
}

fn time(name: &str, audio: &[f32], mut stage: impl FnMut(&mut [f32])) {
    let mut audio = audio.to_vec();
    let mut times: Vec<f64> = audio
        .as_chunks_mut::<BLOCK>()
        .0
        .iter_mut()
        .map(|block| {
            let start = Instant::now();
            stage(block);
            start.elapsed().as_secs_f64() * 1e6
        })
        .collect();
    times.sort_by(f64::total_cmp);
    // The least is what the code costs, the middle what this machine gave it while others were working too.
    let (least, middle) = (times[times.len() / 50], times[times.len() / 2]);
    println!(
        "{name:<34}{least:>9.1}{middle:>9.1}{:>9.2} %",
        least / 100.0
    );
}

fn main() {
    let audio = voice(10);
    println!(
        "{:<34}{:>9}{:>9}{:>11}",
        "stage, per 10 ms", "best us", "mid us", "of a core"
    );
    let block = |name: &str, mut stage: Box<dyn Block>| {
        stage.prepare(BLOCK);
        time(name, &audio, |b| stage.process(b));
    };
    block("high-pass", Box::new(HighPass::new()));
    block("automatic gain", Box::new(AutoGain::new()));
    block("denoiser", Box::new(Denoiser::new()));
    block("gate", Box::new(Gate::new()));
    block("CLEAN with denoiser", Box::new(Clean::new(true)));
    block("CLEAN without", Box::new(Clean::new(false)));
    block("de-esser", Box::new(DeEsser::new()));
    block("rider", Box::new(Rider::new(LIVE_LUFS)));
    block("limiter", Box::new(Limiter::new()));
    block("FINISH", Box::new(Finish::new(LIVE_LUFS)));
    block("shape, all at 0", Box::new(Shaper::new()));
    let mut shaper = Shaper::new();
    shaper.set(Shape {
        breath: 1.0,
        grit: 1.0,
        brightness: 1.0,
    });
    block("shape, all at 1", Box::new(shaper));

    let mut loudness = Loudness::new();
    time("loudness", &audio, |b| loudness.push(b));
    let mut howl = Howl::new();
    time("howl", &audio, |b| _ = howl.hear(b));
    let mut meter = Meter::new();
    time("meter", &audio, |b| meter.measure(b));
    for rate in [16_000, 24_000, 40_000, 44_100] {
        let mut down = Resampler::new(48_000, rate, Quality::Live);
        let mut up = Resampler::new(rate, 48_000, Quality::Live);
        let (mut low, mut high) = ([0.0; BLOCK], [0.0; BLOCK + 2]);
        time(&format!("48 kHz to {rate} Hz and back"), &audio, |b| {
            let n = down.process(b, &mut low);
            up.process(&low[..n], &mut high);
        });
    }
    let start = Instant::now();
    let samples = convert(&audio, 44_100, 48_000).len();
    let speed = samples as f64 / 48_000.0 / start.elapsed().as_secs_f64();
    println!("file conversion, 44.1 to 48 kHz: {speed:.0} times as fast as real time");
}

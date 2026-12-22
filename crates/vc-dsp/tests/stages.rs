//! The chains on real speech, which is not part of the repository: without it these tests pass and say so.

use std::fs;
use std::path::{Path, PathBuf};
use vc_dsp::Block;
use vc_dsp::clean::{Clean, Denoiser};
use vc_dsp::filter::HighPass;
use vc_dsp::fx::filter::{Shape as Kind, Svf, in_series};
use vc_dsp::fx::parts::{Noise, gain};
use vc_dsp::level::{DeEsser, FILE_LUFS, Finish, Howl, LIVE_LUFS, loudness};
use vc_dsp::resample::convert;
use vc_dsp::shape::{Shape, Shaper};

fn db(audio: &[f32]) -> f32 {
    10.0 * (audio.iter().map(|x| x * x).sum::<f32>() / audio.len() as f32 + 1e-12).log10()
}

fn load(path: &Path) -> Vec<f32> {
    let mut wav = hound::WavReader::open(path).unwrap();
    let rate = wav.spec().sample_rate;
    let audio: Vec<f32> = wav
        .samples::<i16>()
        .map(|s| s.unwrap() as f32 / 32_768.0)
        .collect();
    convert(&audio, rate, 48_000)
}

/// Every `step`th studio recording, trimmed to whole blocks.
fn studio(step: usize) -> Vec<(String, Vec<f32>)> {
    recordings("models/voices/vctk", step)
}

fn recordings(folder: &str, step: usize) -> Vec<(String, Vec<f32>)> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(folder);
    let files = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|f| f.path());
    let mut files: Vec<PathBuf> = files
        .filter(|p| p.extension().is_some_and(|e| e == "wav"))
        .collect();
    files.sort();
    if files.is_empty() {
        println!("no recordings on this computer: nothing tested");
    }
    let one = |path: &PathBuf| {
        let mut audio = load(path);
        audio.truncate(audio.len() / 480 * 480);
        (
            path.file_stem().unwrap().to_string_lossy().into_owned(),
            audio,
        )
    };
    files.iter().step_by(step).map(one).collect()
}

fn run(chain: &mut dyn Block, audio: &[f32]) -> Vec<f32> {
    chain.prepare(480);
    let mut out = audio.to_vec();
    out.chunks_mut(480).for_each(|b| chain.process(b));
    out
}

/// Every syllable must come through. (Run as its authors ship it, the network dims one loud moment in ten by 12 dB;
/// see `dfn3/mod.rs`.)
#[test]
fn denoiser_leaves_clean_voices_alone() {
    for (name, mut audio) in studio(17) {
        HighPass::new().process(&mut audio);
        for noise in [0.0, 0.003] {
            let mut n = Noise::new(3);
            let noisy: Vec<f32> = audio.iter().map(|x| x + noise * n.step()).collect();
            let mut denoiser = Denoiser::new();
            let out = run(&mut denoiser, &noisy);
            let pairs = noisy.chunks(480).zip(out[denoiser.latency()..].chunks(480));
            let loud: Vec<f32> = pairs
                .skip(50)
                .filter(|p| db(p.0) > -30.0)
                .map(|p| db(p.0) - db(p.1))
                .collect();
            let dimmed = loud.iter().filter(|&&d| d > 6.0).count() as f32 / loud.len() as f32;
            assert!(
                dimmed < 0.01,
                "{name}, noise {noise}: {:.0}% of the speech dimmed",
                100.0 * dimmed
            );
        }
    }
}

#[test]
fn clean_chain_keeps_the_start_of_every_phrase() {
    let (mut phrases, mut clipped) = (0, 0);
    for (_, mut audio) in recordings("testdata/sources", 2) {
        HighPass::new().process(&mut audio);
        let levels: Vec<f32> = audio.chunks(240).map(db).collect();
        // A phrase starts where 200 ms of quiet end.
        let is_start = |&i: &usize| {
            levels[i - 40..i].iter().all(|&l| l < -50.0)
                && levels[i..i + 4].iter().all(|&l| l > -48.0)
        };
        let starts: Vec<usize> = (40..levels.len() - 40)
            .filter(is_start)
            .map(|i| i * 240)
            .collect();
        let without = audio.clone();
        let mut chain = Clean::new(false);
        chain.set_auto_gain(false);
        chain.set_strength(1.0);
        let out = run(&mut chain, &audio);
        for start in starts {
            phrases += 1;
            let first = start..start + 960;
            clipped += (db(&without[first.clone()]) - db(&out[first]) > 1.0) as usize;
        }
    }
    println!("{clipped} of {phrases} phrases clipped");
    assert_eq!(clipped, 0, "of {phrases}");
}

/// No hole in the middle of the speech either: nothing louder than 10 dB below a quiet speaker's average is dimmed.
#[test]
fn gate_leaves_no_hole_in_speech() {
    let (mut heard, mut holes) = (0, Vec::new());
    for (name, audio) in studio(3)
        .into_iter()
        .chain(recordings("testdata/sources", 2))
    {
        let level = gain(-30.0 - loudness(&audio).unwrap());
        let audio: Vec<f32> = audio.iter().map(|x| x * level).collect();
        let through = |strength: f32| {
            let mut chain = Clean::new(false);
            chain.set_strength(strength);
            run(&mut chain, &audio)
        };
        let (open, gated) = (through(0.0), through(1.0));
        let mut voice = audio.clone();
        HighPass::new().process(&mut voice);
        let frames = open.chunks(480).zip(gated.chunks(480));
        for (i, (frame, (open, gated))) in voice.chunks(480).zip(frames).enumerate() {
            if db(frame) > -40.0 {
                heard += 1;
                if db(open) - db(gated) > 3.0 {
                    holes.push(format!("{name} at {:.2} s", i as f32 / 100.0));
                }
            }
        }
    }
    println!("{} of {heard} frames dimmed", holes.len());
    assert!(holes.is_empty(), "{holes:?}");
}

#[test]
fn finish_gives_every_voice_the_same_loudness() {
    let mut errors = Vec::new();
    for (target, off, step) in [
        (LIVE_LUFS, -10.0, 19),
        (LIVE_LUFS, 8.0, 23),
        (FILE_LUFS, 0.0, 29),
    ] {
        for (name, audio) in studio(step) {
            let level = gain(target + off - loudness(&audio).unwrap());
            // Twice, and judged the second time: within a recording voices rise and fall, which is theirs to do.
            let audio: Vec<f32> = audio.iter().chain(&audio).map(|x| x * level).collect();
            let out = run(&mut Finish::new(target), &audio);
            let end = loudness(&out[out.len() / 2..]).unwrap();
            errors.push((end - target).abs());
            assert!(
                (end - target).abs() < 1.5,
                "{name}, {off:+} LU at first: {end} LUFS"
            );
            let mut meter = ebur128::EbuR128::new(1, 48_000, ebur128::Mode::TRUE_PEAK).unwrap();
            meter.add_frames_f32(&out).unwrap();
            let peak = 20.0 * meter.true_peak(0).unwrap().log10();
            assert!(peak <= -1.0, "{name}: {peak} dBTP");
        }
    }
    if !errors.is_empty() {
        let mean = errors.iter().sum::<f32>() / errors.len() as f32;
        println!(
            "off by {mean:.2} LU on average, at most {:.2}",
            errors.iter().fold(0.0f32, |a, &b| a.max(b))
        );
        assert!(mean < 0.7);
    }
}

#[test]
fn loudness_agrees_with_another_implementation() {
    for (name, audio) in studio(29) {
        let mut meter = ebur128::EbuR128::new(1, 48_000, ebur128::Mode::I).unwrap();
        meter.add_frames_f32(&audio).unwrap();
        let theirs = meter.loudness_global().unwrap() as f32;
        let ours = loudness(&audio).unwrap();
        assert!((ours - theirs).abs() < 0.05, "{name}: {ours} and {theirs}");
    }
}

#[test]
fn shape_never_changes_the_loudness() {
    for (name, audio) in studio(29) {
        let before = loudness(&audio).unwrap();
        for (breath, grit, brightness) in [
            (1.0, 0.0, 0.0),
            (0.0, 1.0, 0.0),
            (0.0, 0.0, 1.0),
            (0.0, 0.0, -1.0),
            (1.0, 1.0, 1.0),
            (0.5, 0.5, -0.5),
        ] {
            let shape = Shape {
                breath,
                grit,
                brightness,
            };
            let mut shaper = Shaper::new();
            shaper.set(shape);
            let change = loudness(&run(&mut shaper, &audio)).unwrap() - before;
            assert!(change.abs() < 0.5, "{name}, {shape:?}: {change} LU");
        }
    }
}

#[test]
fn de_esser_spares_natural_voices_and_tames_sharp_ones() {
    // Level of the loudest twentieth of what is above 6 kHz: the s sounds.
    let hiss = |audio: &[f32]| {
        let mut high = [Svf::new(Kind::HighPass, 6000.0, 0.7, 0.0); 2];
        let band: Vec<f32> = audio.iter().map(|&x| in_series(&mut high, x)).collect();
        let mut levels: Vec<f32> = band.chunks(480).map(db).collect();
        levels.sort_by(f32::total_cmp);
        levels[levels.len() * 19 / 20..].iter().sum::<f32>() / levels.len().div_ceil(20) as f32
    };
    let (mut natural, mut sharp) = (Vec::new(), Vec::new());
    for (_, audio) in studio(11) {
        let level = gain(-20.0 - loudness(&audio).unwrap());
        let audio: Vec<f32> = audio.iter().map(|x| x * level).collect();
        natural.push(hiss(&audio) - hiss(&run(&mut DeEsser::new(), &audio)));
        let mut shelf = Svf::new(Kind::HighShelf, 5000.0, 0.7, 12.0);
        let audio: Vec<f32> = audio.iter().map(|&x| shelf.step(x)).collect();
        sharp.push(hiss(&audio) - hiss(&run(&mut DeEsser::new(), &audio)));
    }
    if !natural.is_empty() {
        let mean = |x: &[f32]| x.iter().sum::<f32>() / x.len() as f32;
        println!(
            "s lowered by {:.1} dB, sharpened by 12 dB before: {:.1} dB",
            mean(&natural),
            mean(&sharp)
        );
        assert!(mean(&natural) < 0.7 && mean(&sharp) > 1.5);
    }
}

#[test]
fn speech_is_not_a_howl() {
    for (name, audio) in studio(5)
        .into_iter()
        .chain(recordings("testdata/sources", 1))
    {
        let mut howl = Howl::new();
        assert!(!audio.chunks(480).any(|b| howl.hear(b)), "{name}");
    }
}

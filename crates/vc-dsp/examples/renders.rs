//! Before and after, for the ear:
//!
//!   cargo run -p vc-dsp --release --example renders -- out/dsp/stages <clip.wav>...
//!
//! Writes `<clip>__<what>.wav` for the clean-up in a noisy room, the shape sliders, and the de-esser. All are at
//! -18 LUFS, so that loudness decides nothing.

use std::error::Error;
use std::path::{Path, PathBuf};
use vc_dsp::Block;
use vc_dsp::clean::Clean;
use vc_dsp::fx::filter::{Shape as Kind, Svf};
use vc_dsp::fx::parts::{Noise, gain};
use vc_dsp::level::{DeEsser, LIVE_LUFS, Limiter, loudness};
use vc_dsp::resample::convert;
use vc_dsp::shape::{Shape, Shaper};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn load(path: &Path) -> Result<Vec<f32>> {
    let mut wav = hound::WavReader::open(path)?;
    let samples: std::result::Result<Vec<i16>, _> = wav.samples::<i16>().collect();
    let audio: Vec<f32> = samples?.iter().map(|&s| s as f32 / 32_768.0).collect();
    Ok(convert(&audio, wav.spec().sample_rate, 48_000))
}

fn save(path: PathBuf, audio: &[f32]) -> Result<()> {
    let level = gain(LIVE_LUFS - loudness(audio).unwrap_or(LIVE_LUFS));
    let mut audio: Vec<f32> = audio.iter().map(|x| x * level).collect();
    Limiter::new().process(&mut audio);
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut wav = hound::WavWriter::create(&path, spec)?;
    audio
        .iter()
        .try_for_each(|x| wav.write_sample((x * 32_767.0) as i16))?;
    println!("{}", path.display());
    Ok(wav.finalize()?)
}

fn through(mut chain: impl Block, audio: &[f32]) -> Vec<f32> {
    chain.prepare(480);
    let mut out = audio.to_vec();
    out.chunks_mut(480).for_each(|b| chain.process(b));
    out.split_off(chain.latency().min(out.len()))
}

/// A soft microphone in a room with a fan (15 dB below the voice) and someone typing.
fn noisy(voice: &[f32]) -> Vec<f32> {
    let mut noise = Noise::new(7);
    let level = gain(loudness(voice).unwrap_or(-20.0) - 15.0);
    let (mut fan, mut key, mut next) = (0.0f32, 0.0f32, 0);
    let sample = |(i, x): (usize, &f32)| {
        fan += (noise.step() - fan) * 0.05;
        if i == next {
            key = 1.0;
            next += 5000 + (noise.step().abs() * 9000.0) as usize;
        }
        key *= 0.997;
        0.2 * (x + level * (8.0 * fan + 3.0 * key * noise.step()))
    };
    voice.iter().enumerate().map(sample).collect()
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1).map(PathBuf::from);
    let out = args
        .next()
        .ok_or("usage: renders <out dir> <clip.wav>...")?;
    std::fs::create_dir_all(&out)?;
    for clip in args {
        let voice = load(&clip)?;
        let name = clip
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let save = |what: &str, audio: &[f32]| save(out.join(format!("{name}__{what}.wav")), audio);
        save("0-original", &voice)?;

        let room = noisy(&voice);
        save("1-room", &room)?;
        for (what, denoise, strength) in [
            ("1-room-gate-only", false, 1.0),
            ("1-room-clean-0.6", true, 0.6),
            ("1-room-clean-1.0", true, 1.0),
        ] {
            let mut chain = Clean::new(denoise);
            chain.set_strength(strength);
            save(what, &through(chain, &room))?;
        }

        for (what, breath, grit, brightness) in [
            ("2-breath-0.5", 0.5, 0.0, 0.0),
            ("2-breath-1.0", 1.0, 0.0, 0.0),
            ("2-grit-0.5", 0.0, 0.5, 0.0),
            ("2-grit-1.0", 0.0, 1.0, 0.0),
            ("2-bright-1.0", 0.0, 0.0, 1.0),
            ("2-dark-1.0", 0.0, 0.0, -1.0),
        ] {
            let mut shaper = Shaper::new();
            shaper.set(Shape {
                breath,
                grit,
                brightness,
            });
            save(what, &through(shaper, &voice))?;
        }

        let mut shelf = Svf::new(Kind::HighShelf, 5000.0, 0.7, 10.0);
        let level = gain(-20.0 - loudness(&voice).unwrap_or(-20.0));
        let sharp: Vec<f32> = voice.iter().map(|&x| shelf.step(x * level)).collect();
        save("3-sharp", &sharp)?;
        save("3-sharp-de-essed", &through(DeEsser::new(), &sharp))?;
    }
    Ok(())
}

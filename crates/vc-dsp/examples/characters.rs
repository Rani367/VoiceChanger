//! Workbench for the character presets, on real speech.
//!
//!   characters render <out dir> <clip.wav>...   every preset on every clip, as <clip>__<preset>.wav. Prints how far
//!                                               the loudness is off, from a cold start and once the voice is
//!                                               known; what the preset should say in `adds_db`; peak; delay
//!   characters instant <out dir> <clip.wav>...  the changer without a neural voice: four shifts of pitch and throat
//!   characters words <clip.wav>...              word errors that each preset adds, by whisper-cli
//!   characters cost <clip.wav>                  share of one processor core
//!   characters list                             the presets as JSON
//!
//! `ONLY=robot,demon` limits the presets, `PRESETS=mine.json` uses others, `AMOUNT=0.5` overrides their amount,
//! `SHOW=1` prints what was heard.

use std::{
    collections::HashMap, env, error::Error, fs, path::Path, process::Command, time::Instant,
};
use vc_dsp::character::{Character, Preset, presets};
use vc_dsp::fx::psola::{Psola, Shift};
use vc_dsp::fx::resample::{Down, Up};
use vc_dsp::{Block, RATE};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn load(path: &str) -> Result<Vec<f32>> {
    let mut wav = hound::WavReader::open(path)?;
    let audio: Vec<f32> = wav
        .samples::<i16>()
        .map(|s| s.map(|s| s as f32 / 32_768.0))
        .collect::<std::result::Result<_, _>>()?;
    Ok(match wav.spec().sample_rate {
        48_000 => audio,
        24_000 => {
            let mut up = Up::new(2, 48, 0.48);
            let doubled = audio.iter().flat_map(|&x| {
                up.push(x);
                [up.at(0), up.at(1)]
            });
            doubled.collect()
        }
        other => return Err(format!("{path}: {other} Hz is not supported").into()),
    })
}

fn save(path: &Path, audio: &[f32], rate: u32) -> Result<()> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut wav = hound::WavWriter::create(path, spec)?;
    for x in audio {
        wav.write_sample((x.clamp(-1.0, 1.0) * 32_767.0) as i16)?;
    }
    Ok(wav.finalize()?)
}

/// Integrated loudness by the standard, from an implementation that is not ours.
fn lufs(audio: &[f32]) -> Result<f64> {
    let mut meter = ebur128::EbuR128::new(1, RATE as u32, ebur128::Mode::I)?;
    meter.add_frames_f32(audio)?;
    Ok(meter.loudness_global()?)
}

/// Every clip starts at the same loudness, as speech in the app does.
fn level(audio: &mut [f32], target: f64) -> Result<()> {
    let gain = 10f64.powf((target - lufs(audio)?) / 20.0) as f32;
    audio.iter_mut().for_each(|x| *x *= gain);
    Ok(())
}

/// The output without its delay, and the character, which has now heard this voice.
fn play(preset: &Preset, audio: &[f32]) -> (Vec<f32>, Character) {
    let mut c = Character::new(preset);
    if let Some(a) = env::var("AMOUNT").ok().and_then(|a| a.parse().ok()) {
        c.set_amount(a);
        c.reset();
    }
    let out = feed(&mut c, audio);
    (out, c)
}

fn feed(c: &mut Character, audio: &[f32]) -> Vec<f32> {
    let mut out = [audio, &vec![0.0; c.latency()]].concat();
    out.chunks_mut(480).for_each(|b| c.process(b));
    out.drain(..c.latency());
    out
}

fn chosen() -> Result<Vec<Preset>> {
    if let Ok(file) = env::var("PRESETS") {
        return Ok(serde_json::from_str(&fs::read_to_string(file)?)?);
    }
    let only = env::var("ONLY").unwrap_or_default();
    Ok(presets()
        .into_iter()
        .filter(|p| only.is_empty() || only.split(',').any(|o| o == p.id))
        .collect())
}

fn stem(path: &str) -> String {
    Path::new(path)
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn render(dir: &Path, clips: &[String]) -> Result<()> {
    fs::create_dir_all(dir)?;
    println!(
        "{:28}{:>9}{:>9}{:>8}{:>10}",
        "", "LU off", "adds dB", "peak", "delay ms"
    );
    for clip in clips {
        let mut dry = load(clip)?;
        level(&mut dry, -23.0)?;
        save(&dir.join(format!("{}__dry.wav", stem(clip))), &dry, 48_000)?;
        for p in chosen()? {
            let (out, mut c) = play(&p, &dry);
            let (off, again) = (
                lufs(&out)? - lufs(&dry)?,
                lufs(&feed(&mut c, &dry))? - lufs(&dry)?,
            );
            let adds = c.adds_db();
            let peak = out.iter().fold(0.0f32, |m, x| m.max(x.abs()));
            let name = format!("{}__{}", stem(clip), p.id);
            println!(
                "{name:28}{off:9.2}{again:9.2}{adds:9.2}{peak:8.2}{:10.1}",
                p.latency() as f32 / 48.0
            );
            save(&dir.join(name + ".wav"), &out, 48_000)?;
        }
    }
    Ok(())
}

/// The changer without a neural voice: pitch and throat only.
fn instant(dir: &Path, clips: &[String]) -> Result<()> {
    fs::create_dir_all(dir)?;
    let settings = [
        ("much-higher", 8.0, 2.5),
        ("higher", 4.0, 1.2),
        ("lower", -4.0, -1.5),
        ("much-lower", -8.0, -2.5),
    ];
    for clip in clips {
        let dry = load(clip)?;
        for (name, semitones, formant) in settings {
            let mut psola = Psola::new(Shift::new(semitones, formant, 75.0));
            let late = psola.latency();
            let mut out = [&dry[..], &vec![0.0; late]].concat();
            out.chunks_mut(128).for_each(|b| psola.process(b));
            save(
                &dir.join(format!("{}__{name}.wav", stem(clip))),
                &out[late..],
                48_000,
            )?;
        }
    }
    Ok(())
}

fn words(text: &str) -> Vec<String> {
    let mut depth = 0;
    let spoken: String = text
        .chars()
        .filter(|c| {
            depth += matches!(c, '[' | '(') as i32;
            let keep = depth == 0;
            depth -= matches!(c, ']' | ')') as i32;
            keep
        })
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '\'' {
                c.to_ascii_lowercase()
            } else {
                ' '
            }
        })
        .collect();
    spoken.split_whitespace().map(str::to_owned).collect()
}

/// Words replaced, lost or added.
fn errors(truth: &[String], heard: &[String]) -> usize {
    let mut row: Vec<usize> = (0..=heard.len()).collect();
    for (i, a) in truth.iter().enumerate() {
        let mut corner = std::mem::replace(&mut row[0], i + 1);
        for (j, b) in heard.iter().enumerate() {
            let best = (row[j + 1] + 1)
                .min(row[j] + 1)
                .min(corner + (a != b) as usize);
            corner = std::mem::replace(&mut row[j + 1], best);
        }
    }
    row[heard.len()]
}

/// The reference is what whisper hears in the dry clip, so its own mistakes do not count (as in tools/ml/score.py).
fn intelligibility(clips: &[String]) -> Result<()> {
    let dir = env::temp_dir().join(format!("characters-{}", std::process::id()));
    fs::create_dir_all(&dir)?;
    let presets = chosen()?;
    let mut files = vec![];
    for (c, clip) in clips.iter().enumerate() {
        let mut dry = load(clip)?;
        level(&mut dry, -23.0)?;
        let mut write = |name: String, audio: &[f32]| -> Result<()> {
            let mut down = Down::new(3, 32, 0.47);
            let low: Vec<f32> = audio.iter().filter_map(|&x| down.push(x)).collect();
            let path = dir.join(format!("{name}-{c}.wav"));
            save(&path, &low, 16_000)?;
            files.push(path);
            Ok(())
        };
        write("dry".into(), &dry)?;
        for p in &presets {
            write(p.id.clone(), &play(p, &dry).0)?;
        }
    }
    let model =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models/eval/ggml-small.en-q5_1.bin");
    let mut whisper = Command::new("whisper-cli");
    // -sns: a robot is not "[music]"; make it write down words.
    whisper
        .arg("-m")
        .arg(model)
        .args(["-t", "2", "-np", "-nt", "-sns", "-otxt", "-l", "en"]);
    files.iter().for_each(|f| {
        whisper.arg("-f").arg(f);
    });
    let out = whisper.output()?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned().into());
    }
    let mut heard = HashMap::new();
    for f in &files {
        let name = f
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        heard.insert(name, fs::read_to_string(f.with_extension("wav.txt"))?);
    }
    fs::remove_dir_all(&dir)?;
    println!("{:14}{:>7}   per clip", "", "WER %");
    for p in &presets {
        let (mut wrong, mut total, mut each) = (0, 0, String::new());
        for c in 0..clips.len() {
            let (truth, got) = (
                &heard[&format!("dry-{c}")],
                &heard[&format!("{}-{c}", p.id)],
            );
            let (e, n) = (errors(&words(truth), &words(got)), words(truth).len());
            (wrong, total) = (wrong + e, total + n);
            each += &format!("{:4.0}", 100.0 * e as f32 / n.max(1) as f32);
            if env::var("SHOW").is_ok() {
                println!("  {}: {}", p.id, got.trim());
            }
        }
        println!(
            "{:14}{:7.1}  {each}",
            p.id,
            100.0 * wrong as f32 / total.max(1) as f32
        );
    }
    Ok(())
}

fn cost(clip: &str) -> Result<()> {
    let audio = load(clip)?;
    println!("{:14}{:>8}{:>16}", "", "% core", "slowest block");
    for p in chosen()? {
        let mut c = Character::new(&p);
        // The best of several runs: the machine is shared, and other work can only make a run slower.
        let (mut best, mut slowest) = (f64::MAX, f64::MAX);
        for _ in 0..5 {
            c.reset();
            let mut out = audio.clone();
            let start = Instant::now();
            let mut worst = 0.0f64;
            for b in out.chunks_mut(128) {
                let t = Instant::now();
                c.process(b);
                worst = worst.max(t.elapsed().as_secs_f64());
            }
            best = best.min(start.elapsed().as_secs_f64());
            slowest = slowest.min(worst);
        }
        let seconds = audio.len() as f64 / RATE as f64;
        println!(
            "{:14}{:8.2}{:13.0} us",
            p.id,
            100.0 * best / seconds,
            slowest * 1e6
        );
    }
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["render", dir, _, ..] => render(Path::new(dir), &args[2..]),
        ["words", _, ..] => intelligibility(&args[1..]),
        ["cost", clip] => cost(clip),
        ["list"] => {
            println!("{}", serde_json::to_string_pretty(&chosen()?)?);
            Ok(())
        }
        ["instant", dir, _, ..] => instant(Path::new(dir), &args[2..]),
        _ => Err(
            "usage: characters render <dir> <clips> | instant <dir> <clips> | words <clips> | cost <clip> | list".into(),
        ),
    }
}

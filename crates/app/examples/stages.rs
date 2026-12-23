//! One stage of the live path on whole recordings, to find out which one costs quality. The engine by itself is
//! `convert_live` in `vc-voice`, and `tools/ml/score.py` judges the results.
//!
//! `cargo run --release -p voice-changer --example stages -- off|pauses|normal|strong|after OUT IN.wav ...`
//!
//! The first four are the ways to clean the microphone, `after` is what follows the engine: hiss, loudness and limiter.
//! Every recording is heard twice, and the second time is kept: by then the automatic level has found the speaker.

use std::path::PathBuf;
use vc_core::{chain::{self, Cleanup}, codec};
use vc_dsp::{Block, level::{DeEsser, LIVE_LUFS, Limiter, Rider}};

const HOP: usize = 480;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let [stage, out, files @ ..] = &words[..] else { return Err("name a stage, a folder and recordings".into()) };
    std::fs::create_dir_all(out)?;
    for f in files.iter().map(PathBuf::from) {
        let a = codec::read(&f, |_| true).map_err(|e| e.to_string())?;
        let once = vc_dsp::resample::convert(&a.samples, a.rate, 48_000);
        let mut blocks: Vec<Box<dyn Block>> = match stage.as_str() {
            "off" => vec![Box::new(chain::clean(Cleanup::Off, 0.0, HOP))],
            "pauses" => vec![Box::new(chain::clean(Cleanup::Pauses, 0.0, HOP))],
            "normal" => vec![Box::new(chain::clean(Cleanup::Normal, 0.0, HOP))],
            "strong" => vec![Box::new(chain::clean(Cleanup::Strong, 0.0, HOP))],
            "after" => vec![Box::new(DeEsser::new()), Box::new(Rider::new(LIVE_LUFS)), Box::new(Limiter::new())],
            s => return Err(format!("no stage called {s}").into()),
        };
        let mut x = [&once[..], &once[..]].concat();
        for b in &mut blocks {
            chain::run_all(&mut **b, &mut x, HOP);
        }
        codec::write(&PathBuf::from(out).join(f.file_name().ok_or("no name")?), &x[once.len()..], codec::Format::Wav, false).map_err(|e| e.to_string())?;
    }
    Ok(())
}

//! The gallery in a window: `cargo run --release -p vc-ui --example gallery`.
//! Space starts and stops the voice, S opens the side panel, / searches, arrows move.
//! `--quiet` keeps it in the background, `--display "scale 2"` picks a display.
mod demo;
use demo::Demo;
use vc_ui::{app, prelude::*, voice::VoiceArt};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let after = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let options = Options {
        title: "Voice Changer gallery".into(),
        quiet: args.iter().any(|a| a == "--quiet"),
        display: after("--display"),
        ..Default::default()
    };
    app::run(options, VoiceArt::new, |art, _, _| Demo::new(art))
}

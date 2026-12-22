//! Renders the live graph for listening: real speech, changes of character, a sound with ducking.
//! `cargo run --release --example graph_demo -- speech.wav out.wav`
//!
//! The "neural voice" only passes the speech on, so what can be judged is everything around it: the
//! crossfades, the characters, the loudness, the ducking.

use std::{path::Path as File, sync::Arc};
use vc_audio::Processor;
use vc_core::{
    chain::{self, Character, Cleanup, Colour},
    codec::{self, Format},
    graph::{Fx, Graph, HOP, ToGraph, board::Shot, path::*},
};
use vc_voice::{Quality, Studio, mock::MockStudio};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, from, to] = &args[..] else { return eprintln!("graph_demo <speech.wav> <out.wav>") };
    let speech = match codec::read(File::new(from), |_| true) {
        Ok(a) => vc_dsp::resample::convert(&a.samples, a.rate, 48_000),
        Err(e) => return eprintln!("{e}"),
    };
    let studio = MockStudio { block: 1920, latency: 960 };
    let (mut graph, link) = Graph::new(chain::clean(Cleanup::Normal, 0.0, HOP), Arc::default());
    let voice = MockStudio::voice("Same", 1.0, 120.0);
    let path = || {
        let mut e = studio.live(Quality::Balanced).ok()?;
        e.set_voice(&voice).ok()?;
        Some(Box::new(Path::new(e, Spec { quality: Quality::Balanced, step: 0, round: 0 }, voice.clone(), HOP, Arc::default())))
    };
    let colour = |c: Option<&str>| {
        let c = c.map(|id| Character { id: id.into(), amount: 0.8 });
        Box::new(Fx(Colour::new(Default::default(), c.as_ref(), HOP)))
    };
    let ding: Vec<f32> = (0..72_000)
        .map(|i| {
            let t = i as f32 / 48_000.0;
            0.35 * (-3.0 * t).exp() * ((t * 880.0 * std::f32::consts::TAU).sin() + 0.5 * (t * 1318.5 * std::f32::consts::TAU).sin())
        })
        .collect();
    let mut out = Vec::new();
    let mut y = [0.0; HOP];
    for (k, x) in speech.iter().copied().cycle().take(speech.len() * 3).collect::<Vec<_>>().as_chunks::<HOP>().0.iter().enumerate() {
        let send = match k {
            0 => path().map(|path| ToGraph::Voice { path, colour: colour(None), overlap: true }),
            400 => Some(ToGraph::Colour(colour(Some("android")))),
            800 => path().map(|path| ToGraph::Voice { path, colour: colour(Some("demon")), overlap: true }),
            1200 => path().map(|path| ToGraph::Voice { path, colour: colour(None), overlap: true }),
            1500 => Some(ToGraph::Play(Shot { pad: 1, audio: ding.clone().into(), gain: 1.0, looped: false })),
            2000 => Some(ToGraph::Colour(colour(Some("cave")))),
            2400 => Some(ToGraph::Colour(colour(Some("radio")))),
            _ => None,
        };
        if let Some(m) = send {
            let _ = link.to.try_send(m);
        }
        link.controls.set_volumes(1.0, 1.0, 0.4);
        y.fill(0.0);
        graph.process(x, &mut y);
        out.extend(y);
        let _ = link.from.try_iter().count();
    }
    if let Err(e) = codec::write(File::new(to), &out, Format::Wav, true) {
        return eprintln!("{e}");
    }
    println!("{to}: {:.1} s, {:?} LUFS, peak {:.2}", out.len() as f32 / 48_000.0, vc_dsp::level::loudness(&out), vc_core::level::peak(&out));
    println!("0 s own voice, 4 s android, 8 s demon, 12 s own voice, 15 s a bell with ducking, 20 s cave, 24 s radio");
}

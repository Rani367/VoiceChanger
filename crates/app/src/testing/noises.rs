//! A dozen made-up sounds for the soundboard, as different from each other as real ones.

use std::{
    f32::consts::TAU,
    path::{Path, PathBuf},
};
use vc_core::codec::{self, Format};

type Wave = fn(f32) -> f32;

/// Name, seconds, and the sound at a moment.
const SOUNDS: [(&str, f32, Wave); 12] = [
    ("Air horn", 1.9, |t| {
        let on = if (0.32..0.40).contains(&t) || (0.62..0.70).contains(&t) { 0.0 } else { 1.0 };
        let saw = |hz: f32| 2.0 * (hz * t).fract() - 1.0;
        on * (saw(466.0) + saw(587.0) + saw(698.0)) * 0.3 * (1.0 - t / 1.9).powf(0.3)
    }),
    ("Rim shot", 1.6, |t| {
        let tom = |at: f32, hz: f32| if t < at { 0.0 } else { (TAU * hz * (t - at)).sin() * (-(t - at) * 16.0).exp() };
        tom(0.0, 190.0) + tom(0.17, 140.0) + if t > 0.42 { 0.6 * hiss(t) * (-(t - 0.42) * 5.0).exp() } else { 0.0 }
    }),
    ("Applause", 4.5, |t| {
        let swell = (t * 1.8).min(1.0) * ((4.5 - t) * 0.7).min(1.0);
        hiss(t) * swell * (0.55 + 0.45 * hiss((t * 13.0).floor() * 0.37).abs())
    }),
    ("Sad trombone", 3.2, |t| {
        let (i, u) = ((t / 0.62).floor().min(3.0), (t / 0.62 - (t / 0.62).floor().min(3.0)).min(4.0));
        let hz = [294.0, 277.0, 262.0, 247.0][i as usize] * if i == 3.0 { 1.0 - 0.02 * u + 0.02 * (u * 28.0).sin() } else { 1.0 };
        let env = if i == 3.0 { (1.0 - u / 3.0).max(0.0) } else { (1.0 - u).powf(0.4) * (u * 18.0).min(1.0) };
        (1..7).map(|k| (TAU * hz * k as f32 * t).sin() / k as f32).sum::<f32>() * 0.4 * env
    }),
    ("Laser", 0.7, |t| (TAU * (3400.0 * (1.0 - (-t * 7.0).exp()) / 7.0 + 180.0 * t)).sin() * (1.0 - t / 0.7)),
    ("Door bell", 2.2, |t| {
        let ding = |at: f32, hz: f32| if t < at { 0.0 } else { ((TAU * hz * (t - at)).sin() + 0.4 * (TAU * hz * 2.76 * (t - at)).sin()) * (-(t - at) * 3.2).exp() };
        ding(0.0, 660.0) + ding(0.7, 523.0)
    }),
    ("Drum roll", 3.4, |t| {
        let roll = if t < 2.6 { hiss(t) * (0.2 + 0.3 * t) * (1.0 - (t * 23.0).fract()).powi(2) } else { 0.0 };
        roll + if t > 2.6 { hiss(t) * (-(t - 2.6) * 4.0).exp() + (TAU * 90.0 * t).sin() * (-(t - 2.6) * 9.0).exp() } else { 0.0 }
    }),
    ("Rain", 6.0, |t| hiss(t) * (0.35 + 0.08 * (t * 2.1).sin()) + if hiss((t * 40.0).floor()) > 0.9 { 0.4 * hiss(t * 1.3) } else { 0.0 }),
    ("Boing", 1.2, |t| (TAU * (190.0 * t + 6.0 * (TAU * 9.0 * t).sin() * (-t * 2.0).exp())).sin() * (-t * 3.0).exp()),
    ("Crickets", 3.0, |t| (TAU * 4300.0 * t).sin() * if (t * 1.6).fract() < 0.45 { (TAU * 26.0 * t).sin().max(0.0) } else { 0.0 }),
    ("Heartbeat", 2.4, |t| {
        let u = (t / 0.8).fract() * 0.8;
        let thump = |at: f32| if u < at { 0.0 } else { (TAU * 62.0 * (u - at)).sin() * (-(u - at) * 22.0).exp() };
        thump(0.0) + 0.7 * thump(0.2)
    }),
    ("Whoosh", 1.1, |t| hiss(t) * (std::f32::consts::PI * t / 1.1).sin().powi(3)),
];

/// The same noise every time.
fn hiss(t: f32) -> f32 {
    2.0 * ((t * 48_000.0).round() * 12.9898).sin().mul_add(43_758.547, 0.0).fract().abs() - 1.0
}

/// Writes the first `n` sounds into `folder`.
pub fn write(folder: &Path, n: usize) -> Vec<PathBuf> {
    let one = |(name, seconds, wave): &(&str, f32, Wave)| {
        let path = folder.join(format!("{name}.wav"));
        let x: Vec<f32> = (0..(seconds * 48_000.0) as usize).map(|i| (0.6 * wave(i as f32 / 48_000.0)).clamp(-1.0, 1.0)).collect();
        codec::write(&path, &x, Format::Wav, false).expect("a file");
        path
    };
    SOUNDS.iter().take(n).map(one).collect()
}

/// Somebody who speaks, as a file.
pub fn talk(folder: &Path, name: &str, hz: f32, seconds: f32, seed: u64) -> PathBuf {
    let path = folder.join(format!("{name}.wav"));
    codec::write(&path, &vc_core::testing::speech(hz, seconds, 0.4, seed), Format::Wav, false).expect("a file");
    path
}

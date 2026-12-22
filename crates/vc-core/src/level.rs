//! Levels of whole recordings.

use crate::chain::run_all;
use vc_dsp::level::{Limiter, loudness};

/// Rate of everything `vc-core` keeps in memory or on disk.
pub const RATE: u32 = 48_000;

pub fn db(x: f32) -> f32 {
    20.0 * x.max(1e-9).log10()
}
pub fn from_db(x: f32) -> f32 {
    10f32.powf(x / 20.0)
}
pub fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
}
pub fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0.0, |m, v| m.max(v.abs()))
}

/// Brings a recording to `lufs`. The few peaks that would pass -1 dBFS are held back, so it really
/// gets as loud as others.
pub fn to_loudness(x: &mut Vec<f32>, lufs: f32) {
    if let Some(l) = loudness(x) {
        let g = from_db(lufs - l);
        x.iter_mut().for_each(|v| *v *= g);
        run_all(&mut Limiter::new(), x, 4800);
    }
}

/// `n` peaks for drawing a waveform.
pub fn overview(x: &[f32], n: usize) -> Vec<f32> {
    let step = x.len() as f64 / n as f64;
    (0..n).map(|i| peak(&x[(i as f64 * step) as usize..(((i + 1) as f64 * step) as usize).min(x.len())])).collect()
}

/// What a sound looks like in `n` pieces: how loud each is, and how high, both 0..1. Height counts how
/// often the wave crosses zero: a pure tone gives its pitch, a hiss the top.
pub fn contour(x: &[f32], n: usize) -> Vec<[f32; 2]> {
    let step = x.len() as f64 / n as f64;
    let piece = |i: usize| &x[(i as f64 * step) as usize..(((i + 1) as f64 * step) as usize).min(x.len())];
    let loudest = (0..n).map(|i| rms(piece(i))).fold(1e-6, f32::max);
    let mut height = 0.5;
    (0..n)
        .map(|i| {
            let (x, loud) = (piece(i), rms(piece(i)) / loudest);
            let crossings = x.windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0)).count();
            // Silence has no height of its own.
            if loud > 0.01 {
                let hz = 0.5 * crossings as f32 * RATE as f32 / x.len() as f32;
                height = ((hz.max(1.0) / 80.0).ln() / (5000.0f32 / 80.0).ln()).clamp(0.0, 1.0);
            }
            [loud.sqrt(), height]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::speech;

    #[test]
    fn a_contour_shows_loudness_and_height() {
        let tone = |hz: f32, amp: f32| (0..24_000).map(move |i| amp * (std::f32::consts::TAU * hz * i as f32 / 48_000.0).sin());
        let x: Vec<f32> = tone(100.0, 0.5).chain(tone(2500.0, 0.125)).chain(vec![0.0; 24_000]).collect();
        let c = contour(&x, 12);
        assert!(c[1][0] > 0.99 && (c[5][0] - 0.5).abs() < 0.02 && c[9][0] == 0.0, "{c:?}");
        assert!((0.0..0.1).contains(&c[1][1]) && (0.8..0.9).contains(&c[5][1]), "{c:?}");
        assert_eq!(c[9][1], c[7][1], "silence keeps the height");
        assert_eq!(contour(&[], 3), [[0.0, 0.5]; 3]);
    }

    #[test]
    fn recordings_get_equally_loud_without_clipping() {
        for amp in [0.01, 0.2, 1.0] {
            let mut x = speech(150.0, 6.0, amp, 1);
            to_loudness(&mut x, -16.0);
            let l = loudness(&x).unwrap();
            assert!((l + 16.0).abs() < 0.5 && peak(&x) < 0.9, "{l} LUFS, peak {}", peak(&x));
        }
        let mut silence = vec![0.0; 48_000];
        to_loudness(&mut silence, -16.0);
        assert_eq!(peak(&silence), 0.0);
    }
}

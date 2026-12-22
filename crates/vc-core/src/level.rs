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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::speech;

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

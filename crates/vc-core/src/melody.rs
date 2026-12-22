//! The user's own pitch and expression, put on a recording that already speaks in its new voice.
//!
//! The file engine follows neither. The shifter of `vc-dsp` can do both, but on its own it stretches the melody pulse
//! by pulse, and with it every small unevenness of the voice: that cost 1.3 of 5 points of naturalness. Here the whole
//! recording is known, so its melody is measured first, smoothed, and only that curve is moved. The same setting then
//! costs 0.1 to 0.2 points, see `docs/engines/README.md`.

use crate::level::RATE;
use vc_dsp::{
    Block,
    fx::{
        Effect,
        pitch::Pitch,
        psola::{Psola, Shift},
    },
};

/// Samples between two values of the curve: the detector gives one for each.
const HOP: usize = 128;
const SECOND: f32 = RATE as f32 / HOP as f32;
/// What is faster than this is the voice itself and stays as it is, seconds.
const SMOOTH: f32 = 0.05;
/// The middle that the melody swings around, seconds. The live engine remembers as much.
const MIDDLE: f32 = 5.0;
/// The detector hears a pitch 10 ms late, and the shifter needs as long to follow a new value.
const AHEAD: usize = (0.020 * SECOND) as usize;
/// Lowest pitch that the shifter has to handle well, Hz.
const FLOOR: f32 = 50.0;

/// Sums over the neighbourhood of each value: those `reach` away count 1/e.
fn around(v: &[f32], reach: f32) -> Vec<f32> {
    let keep = (-1.0 / reach).exp();
    let mut out = v.to_vec();
    let mut sum = 0.0;
    for (o, x) in out.iter_mut().zip(v) {
        *o += sum;
        sum = (sum + x) * keep;
    }
    sum = 0.0;
    for (o, x) in out.iter_mut().zip(v).rev() {
        *o += sum;
        sum = (sum + x) * keep;
    }
    out
}

/// How far the melody is above its middle, in semitones, for every [`HOP`] samples. Pauses are bridged. Empty
/// if there is no melody, `None` if `go_on` says no.
fn melody(x: &[f32], mut go_on: impl FnMut(f32) -> bool) -> Option<Vec<f32>> {
    let mut detector = Pitch::new(60.0);
    let mut height = Vec::with_capacity(x.len() / HOP + 1);
    for (i, part) in x.chunks(RATE as usize).enumerate() {
        if !go_on((i * RATE as usize) as f32 / x.len() as f32) {
            return None;
        }
        for v in part {
            if detector.push(*v) {
                height.push(detector.hz().map_or(0.0, f32::log2));
            }
        }
    }
    let mut voiced: Vec<f32> = height.iter().copied().filter(|h| *h > 0.0).collect();
    // A quarter of a second.
    if voiced.len() < SECOND as usize / 4 {
        return Some(Vec::new());
    }
    let half = voiced.len() / 2;
    let middle = *voiced.select_nth_unstable_by(half, f32::total_cmp).1;
    // An octave away from the middle is a mistake of the detector.
    let sure: Vec<f32> = height.iter().map(|h| ((h - middle).abs() < 0.9) as u8 as f32).collect();
    let far: Vec<f32> = height.iter().zip(&sure).map(|(h, s)| if *s > 0.0 { h - middle } else { 0.0 }).collect();
    let near = |reach: f32| (around(&far, reach * SECOND), around(&sure, reach * SECOND));
    let ((sum, count), (all, many)) = (near(SMOOTH), near(MIDDLE));
    // Where little is known it glides to the middle.
    let curve = |i: usize| {
        let middle = all[i] / (many[i] + 1.0);
        12.0 * ((sum[i] + 2.0 * middle) / (count[i] + 2.0) - middle)
    };
    Some((0..far.len()).map(curve).collect())
}

/// Moves the pitch by `semitones` and stretches the melody: `expression` is -1 for a single tone, 1 for twice as
/// lively. Length and start stay. False if `go_on`, which gets 0..1, said no.
pub fn adjust(x: &mut Vec<f32>, semitones: f32, expression: f32, mut go_on: impl FnMut(f32) -> bool) -> bool {
    if semitones == 0.0 && expression == 0.0 {
        return true;
    }
    let Some(curve) = (if expression == 0.0 { Some(Vec::new()) } else { melody(x, |p| go_on(0.4 * p)) }) else { return false };
    let shift = |i: usize| semitones + expression * curve.get(i.min(curve.len().saturating_sub(1))).copied().unwrap_or(0.0);
    let mut shifter = Psola::new(Shift::new(shift(0), 0.0, FLOOR));
    shifter.set_amount(1.0);
    shifter.prepare(HOP);
    shifter.reset();
    let (len, late) = (x.len(), shifter.latency());
    x.resize(len + late, 0.0);
    let all = x.len();
    for (i, part) in x.chunks_mut(HOP).enumerate() {
        if i % SECOND as usize == 0 && !go_on(0.4 + 0.6 * (i * HOP) as f32 / all as f32) {
            return false;
        }
        shifter.set(Shift::new(shift((i + AHEAD).saturating_sub(late / HOP)), 0.0, FLOOR));
        shifter.process(part);
    }
    x.drain(..late);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{level::{db, rms}, pitch, testing::speech};

    /// Height of the voiced frames in semitones above 100 Hz.
    fn heights(x: &[f32]) -> Vec<f32> {
        let (mut m, mut out) = (pitch::Meter::default(), Vec::new());
        m.feed(x, |f| out.extend(f.hz.map(|h| 12.0 * (h / 100.0).log2())));
        out
    }
    fn median(mut v: Vec<f32>) -> f32 {
        v.sort_by(f32::total_cmp);
        v[v.len() / 2]
    }
    /// Half of the melody lies within this distance of its middle.
    fn swing(x: &[f32]) -> f32 {
        let h = heights(x);
        let m = median(h.clone());
        median(h.iter().map(|h| (h - m).abs()).collect())
    }
    fn adjusted(x: &[f32], semitones: f32, expression: f32) -> Vec<f32> {
        let mut y = x.to_vec();
        assert!(adjust(&mut y, semitones, expression, |_| true));
        assert_eq!(y.len(), x.len());
        y
    }
    /// Sentences whose melody rises and falls by about four semitones.
    fn lively(hz: f32) -> Vec<f32> {
        [0.9, 1.12, 0.95, 1.2, 0.88, 1.06].iter().enumerate().flat_map(|(i, k)| speech(hz * k, 1.2, 0.3, i as u64)).collect()
    }

    #[test]
    fn nothing_asked_nothing_changed() {
        let x = speech(150.0, 3.0, 0.3, 1);
        assert_eq!(adjusted(&x, 0.0, 0.0), x);
    }

    #[test]
    fn pitch_moves_by_what_the_slider_says() {
        for hz in [95.0, 140.0, 215.0] {
            let x = speech(hz, 6.0, 0.3, 2);
            let before = median(heights(&x));
            for by in [-7.0, -2.0, 3.0, 7.0] {
                for expression in [0.0, 0.5] {
                    let y = adjusted(&x, by, expression);
                    let moved = median(heights(&y)) - before;
                    assert!((moved - by).abs() < 0.5, "{hz} Hz by {by}, expression {expression}: moved by {moved}");
                    assert!((db(rms(&y)) - db(rms(&x))).abs() < 2.5, "{} dB louder", db(rms(&y)) - db(rms(&x)));
                }
            }
        }
    }

    #[test]
    fn expression_stretches_and_flattens_the_melody() {
        for hz in [110.0, 200.0] {
            let x = lively(hz);
            let (before, middle) = (swing(&x), median(heights(&x)));
            let [flat, calm, lively] = [-1.0, -0.5, 1.0].map(|e| adjusted(&x, 0.0, e)).map(|y| {
                assert!((median(heights(&y)) - middle).abs() < 1.0, "the middle stays");
                swing(&y) / before
            });
            assert!(flat < 0.45, "{hz} Hz flat: {flat} of {before}");
            assert!(calm > flat && calm < 0.8, "{hz} Hz calm: {calm} of {before}");
            assert!(lively > 1.5, "{hz} Hz lively: {lively} of {before}");
        }
    }

    /// Words stay where they were, so a take and its versions can be compared in step.
    #[test]
    fn nothing_gets_late() {
        let x = speech(140.0, 6.0, 0.3, 4);
        let y = adjusted(&x, 4.0, 0.7);
        let loud = |x: &[f32]| x.chunks(240).map(rms).collect::<Vec<_>>();
        let (a, b) = (loud(&x), loud(&y));
        let alike = |lag: i32| (20..a.len() - 20).map(|i| a[i] * b[(i as i32 + lag) as usize]).sum::<f32>();
        let best = (-10..=10).max_by(|x, y| alike(*x).total_cmp(&alike(*y))).unwrap();
        assert!(best.abs() <= 1, "{} ms", 5 * best);
    }

    #[test]
    fn silence_noise_and_very_short_sounds_pass() {
        for x in [vec![], vec![0.0; 100], vec![0.0; 48_000], vec![0.2; 5000], (0..48_000).map(|i| ((i * 7919) % 1000) as f32 / 5000.0 - 0.1).collect()] {
            let y = adjusted(&x, -12.0, 1.0);
            assert!(y.iter().all(|v| v.is_finite() && v.abs() < 2.0));
        }
    }

    #[test]
    fn it_can_be_stopped() {
        for expression in [0.0, 1.0] {
            let mut asked = 0;
            assert!(!adjust(&mut speech(150.0, 5.0, 0.3, 1), 2.0, expression, |p| {
                asked += 1;
                assert!((0.0..=1.0).contains(&p));
                asked < 4
            }));
            assert_eq!(asked, 4);
        }
    }
}

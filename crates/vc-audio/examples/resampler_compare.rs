//! Our interpolator against rubato's sinc resampler: quality and cost for clock-drift correction.
//! `cargo run --release --example resampler_compare`

use rubato::{Adjustable, Async, FixedAsync, Resampler, SincInterpolationParameters, SincInterpolationType, WindowFunction, audioadapter_buffers::direct::SequentialSlice};
use std::{f64::consts::TAU, time::Instant};
use vc_audio::resample::Kernel;

const N: usize = 128;
const STEP: f64 = 1.0 + 200e-6;

fn sine(hz: f64, frames: usize) -> Vec<f32> {
    (0..frames).map(|i| (0.5 * (TAU * hz * i as f64 / 48000.0).sin()) as f32).collect()
}

/// Error against the best-fitting sine of the expected frequency, dB.
fn error_db(y: &[f32], hz: f64) -> f64 {
    let w = TAU * hz * STEP / 48000.0;
    let (mut ss, mut cc, mut sc, mut ys, mut yc) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (i, v) in y.iter().enumerate() {
        let (s, c) = (w * i as f64).sin_cos();
        (ss, cc, sc, ys, yc) = (ss + s * s, cc + c * c, sc + s * c, ys + s * *v as f64, yc + c * *v as f64);
    }
    let det = ss * cc - sc * sc;
    let (a, b) = ((ys * cc - yc * sc) / det, (yc * ss - ys * sc) / det);
    let e: f64 = y.iter().enumerate().map(|(i, v)| (*v as f64 - a * (w * i as f64).sin() - b * (w * i as f64).cos()).powi(2)).sum();
    10.0 * (e / (y.len() as f64 * 0.125)).log10()
}

fn ours(x: &[f32]) -> (Vec<f32>, f64) {
    let k = Kernel::new(1.0, 32);
    let (mut pos, mut out) = (100.0, vec![0.0f32; x.len() / N * N - 4 * N]);
    let t = Instant::now();
    for o in out.as_chunks_mut::<N>().0 {
        let (first, n) = k.span(pos, STEP, N);
        if first as usize + n > x.len() {
            break;
        }
        k.render(&x[first as usize..first as usize + n], first, pos, STEP, o);
        pos += STEP * N as f64;
    }
    (out, t.elapsed().as_secs_f64())
}

fn rubato(x: &[f32], taps: usize) -> (Vec<f32>, f64) {
    let p = SincInterpolationParameters::new(taps, WindowFunction::Blackman2).oversampling_factor(256).interpolation(SincInterpolationType::Linear);
    let mut r = Async::<f32>::new_sinc(1.0, 1.1, &p, N, 1, FixedAsync::Output).unwrap();
    r.set_resample_ratio(1.0 / STEP, false).unwrap();
    let mut out = vec![0.0f32; x.len() / N * N - 8 * N];
    let mut i = 0;
    let t = Instant::now();
    for o in out.as_chunks_mut::<N>().0 {
        let need = r.input_frames_next();
        if i + need > x.len() {
            break;
        }
        let a = SequentialSlice::new(&x[i..i + need], 1, need).unwrap();
        let mut b = SequentialSlice::new_mut(o, 1, N).unwrap();
        r.process_into_buffer(&a, &mut b, None).unwrap();
        i += need;
    }
    (out, t.elapsed().as_secs_f64())
}

fn main() {
    let frames = 48000 * 20;
    println!("{:>8} {:>22} {:>22} {:>22}", "Hz", "ours, 32 taps", "rubato, 32 taps", "rubato, 64 taps");
    for hz in [200.0, 1000.0, 4000.0, 8000.0, 12000.0, 16000.0] {
        let x = sine(hz, frames);
        let row: Vec<String> = [ours(&x), rubato(&x, 32), rubato(&x, 64)]
            .into_iter()
            .map(|(y, t)| format!("{:7.1} dB {:6.2} us/blk", error_db(&y[4800..y.len() - 9600], hz), t / (frames / N) as f64 * 1e6))
            .collect();
        println!("{hz:>8} {:>22} {:>22} {:>22}", row[0], row[1], row[2]);
    }
}

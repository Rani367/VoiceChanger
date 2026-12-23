//! stdin: list of raw f32 48 kHz files. Writes FILE.hz: one f32 per 128 samples, 0 = unvoiced.
use std::{fs, io::BufRead};
fn main() {
    let floor: f32 = std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(60.0);
    for path in std::io::stdin().lock().lines().map_while(Result::ok) {
        let x: Vec<f32> = fs::read(&path).unwrap().chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
        let mut p = vc_dsp::fx::pitch::Pitch::new(floor);
        let out: Vec<u8> = x.iter().filter_map(|&x| p.push(x).then(|| p.hz().unwrap_or(0.0))).flat_map(f32::to_le_bytes).collect();
        fs::write(format!("{path}.hz"), out).unwrap();
    }
}

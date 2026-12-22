//! The two filters that never move: rumble out of the microphone, and the ear's weighting for loudness.
//! (Filters that move are in `fx::filter`.)

use crate::fx::parts::sane;
use crate::{Block, RATE};

/// Second-order filter in double precision, which corners far below the sample rate need.
#[derive(Clone, Copy, Debug)]
pub struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    s: [f64; 2],
}

impl Biquad {
    /// Coefficients scaled so that `a0` is 1.
    pub fn new(b: [f64; 3], a: [f64; 2]) -> Self {
        Self { b, a, s: [0.0; 2] }
    }

    /// 12 dB per octave below `hz`, flat above (Butterworth).
    pub fn high_pass(hz: f64) -> Self {
        let (sin, cos) = (std::f64::consts::TAU * hz / RATE as f64).sin_cos();
        let alpha = sin * std::f64::consts::FRAC_1_SQRT_2;
        let a0 = 1.0 + alpha;
        let side = (1.0 + cos) / 2.0 / a0;
        Self::new(
            [side, -2.0 * side, side],
            [-2.0 * cos / a0, (1.0 - alpha) / a0],
        )
    }

    pub fn step(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.s[0];
        self.s[0] = self.b[1] * x - self.a[0] * y + self.s[1];
        self.s[1] = self.b[2] * x - self.a[1] * y;
        y
    }

    /// Call now and then: ends the tail before it becomes numbers so small that processors slow down.
    pub fn settle(&mut self) {
        if self.s[0].abs() + self.s[1].abs() < 1e-20 {
            self.clear();
        }
    }

    pub fn clear(&mut self) {
        self.s = [0.0; 2];
    }
}

/// Removes rumble, hum and offset below the voice. A broken number from a driver becomes silence here, so that no
/// later stage can choke on it.
pub struct HighPass(Biquad);

impl HighPass {
    pub fn new() -> Self {
        Self(Biquad::high_pass(70.0))
    }
}

impl Default for HighPass {
    fn default() -> Self {
        Self::new()
    }
}

impl Block for HighPass {
    fn process(&mut self, audio: &mut [f32]) {
        for x in audio {
            *x = self.0.step(sane(*x) as f64) as f32;
        }
        self.0.settle();
    }
    fn reset(&mut self) {
        self.0.clear();
    }
}

/// K-weighting of ITU-R BS.1770: roughly how loud each frequency is to a listener.
#[derive(Clone, Copy, Debug)]
pub struct Ear([Biquad; 2]);

impl Ear {
    pub fn new() -> Self {
        // The standard's own numbers for 48 kHz: the head as a shelf, then the low end.
        Self([
            Biquad::new(
                [1.53512485958697, -2.69169618940638, 1.19839281085285],
                [-1.69065929318241, 0.73248077421585],
            ),
            Biquad::new([1.0, -2.0, 1.0], [-1.99004745483398, 0.99007225036621]),
        ])
    }

    /// Energy of a stretch of sound as heard. Divide by its length for the mean.
    pub fn energy(&mut self, audio: &[f32]) -> f64 {
        let [head, low] = &mut self.0;
        let sum = audio
            .iter()
            .map(|&x| low.step(head.step(sane(x) as f64)).powi(2))
            .sum();
        head.settle();
        low.settle();
        sum
    }

    pub fn clear(&mut self) {
        self.0.iter_mut().for_each(Biquad::clear);
    }
}

impl Default for Ear {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::testing::response;

    #[test]
    fn rumble_goes_and_voices_stay() {
        for (hz, low, high) in [
            (10.0, -99.0, -33.0),
            (30.0, -99.0, -14.0),
            (70.0, -3.1, -2.9),
            (85.0, -2.0, -1.0),
        ] {
            let db = response(&mut HighPass::new(), hz);
            assert!((low..high).contains(&db), "{hz} Hz: {db}");
        }
        for hz in [150.0, 1000.0, 12_000.0] {
            assert!(response(&mut HighPass::new(), hz).abs() < 0.3);
        }
    }

    #[test]
    fn silence_becomes_true_silence() {
        let mut filter = HighPass::new();
        filter.process(&mut [1.0; 480]);
        let mut audio = [1.0; 480];
        for _ in 0..30 {
            audio = [0.0; 480];
            filter.process(&mut audio);
        }
        assert!(audio.iter().all(|&x| x == 0.0));
    }

    #[test]
    fn broken_numbers_do_not_spread() {
        let mut audio = [0.1, f32::NAN, 0.1, f32::INFINITY, 0.1];
        HighPass::new().process(&mut audio);
        assert!(audio.iter().all(|x| x.abs() < 0.2));
    }

    #[test]
    fn ear_follows_the_standard() {
        // At 60 Hz the gain of the high-pass the standard started from (38.1 Hz, Q 0.5), at 997 Hz the 0.691 dB
        // that the loudness formula takes off again, above that the +4 dB of the head.
        for (hz, want) in [(60.0, -2.94), (997.0, 0.691), (10_000.0, 4.0)] {
            let audio = crate::fx::testing::sine(hz, 96_000);
            let mut ear = Ear::new();
            ear.energy(&audio[..48_000]);
            let db = 10.0 * (ear.energy(&audio[48_000..]) / 24_000.0).log10();
            assert!((db - want).abs() < 0.12, "{hz} Hz: {db}");
        }
    }
}

//! Conversion between fixed sample rates, for the models and for files.

use crate::fx::parts::dot;
use std::f64::consts::PI;

/// How much delay may buy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    /// Flat to 0.43 of the lower rate, aliases at least 60 dB down below that, 24 samples of the lower rate late.
    Live,
    /// Flat to 0.46 of the lower rate, aliases 110 dB down everywhere, 96 samples of the lower rate late.
    File,
}

/// Band-limited interpolation: every output sample is a weighted sum of the input samples around it.
pub struct Resampler {
    /// Output rate over input rate as a whole fraction. Positions are counted in `1 / up` input samples.
    up: usize,
    down: usize,
    taps: usize,
    /// One row of weights per fraction of an input sample.
    weights: Box<[f32]>,
    delay: usize,
    /// The last `taps - 1` input samples and room for a chunk of new ones.
    recent: Box<[f32]>,
    /// Of the next output sample, from the first new input sample.
    position: usize,
}

const CHUNK: usize = 256;

fn divisor(a: usize, b: usize) -> usize {
    if b == 0 { a } else { divisor(b, a % b) }
}

/// Bessel function of the Kaiser window.
fn bessel(x: f64) -> f64 {
    let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
    while term > 1e-14 * sum {
        term *= (x / (2.0 * k)).powi(2);
        sum += term;
        k += 1.0;
    }
    sum
}

impl Resampler {
    pub fn new(from: u32, to: u32, quality: Quality) -> Self {
        assert!(from > 0 && to > 0, "a sample rate is above zero");
        let (from, to) = (from as usize, to as usize);
        let common = divisor(from, to);
        let (up, down) = (to / common, from / common);
        // Half length in samples of the lower rate, window, and corner as a fraction of the lower rate.
        let (half, beta, corner) = match quality {
            Quality::Live => (24, 7.86, 0.48),
            Quality::File => (96, 11.2, 0.4815),
        };
        // A whole number of samples at the higher rate, so that the delay can be compensated exactly.
        let delay = (half * from.max(to)).div_ceil(from.min(to));
        let lag = if from > to { delay * up } else { delay * down };
        let reach = lag as f64 / up as f64;
        let corner = corner * (to as f64 / from as f64).min(1.0);
        let taps = (2 * lag).div_ceil(up) + 1;

        let mut weights = Vec::with_capacity(up * taps);
        for phase in 0..up {
            let row: Vec<f64> = (0..taps)
                .rev()
                .map(|age| {
                    let t = age as f64 + phase as f64 / up as f64 - reach;
                    let inside = 1.0 - (t / reach).powi(2);
                    if inside <= 0.0 {
                        return 0.0;
                    }
                    let x = 2.0 * PI * corner * t;
                    let sinc = if x.abs() < 1e-9 { 1.0 } else { x.sin() / x };
                    sinc * bessel(beta * inside.sqrt())
                })
                .collect();
            let sum: f64 = row.iter().sum();
            weights.extend(row.iter().map(|w| (w / sum) as f32));
        }
        Self {
            up,
            down,
            taps,
            weights: weights.into(),
            delay,
            recent: vec![0.0; taps - 1 + CHUNK].into(),
            position: 0,
        }
    }

    /// Samples by which the output lags the input, at the higher of the two rates.
    pub fn delay(&self) -> usize {
        self.delay
    }

    /// The most output that `input` samples can give.
    pub fn max_output(&self, input: usize) -> usize {
        (input * self.up).div_ceil(self.down) + 1
    }

    /// Writes all output that is ready and returns how many samples that is: always the same number when
    /// `input` samples last exactly as long as a whole number of output samples.
    pub fn process(&mut self, input: &[f32], output: &mut [f32]) -> usize {
        let mut written = 0;
        for chunk in input.chunks(CHUNK) {
            let old = self.taps - 1;
            self.recent[old..old + chunk.len()].copy_from_slice(chunk);
            while self.position < chunk.len() * self.up {
                let (at, phase) = (self.position / self.up, self.position % self.up);
                let weights = &self.weights[phase * self.taps..][..self.taps];
                output[written] = dot(&self.recent[at..at + self.taps], weights);
                written += 1;
                self.position += self.down;
            }
            self.position -= chunk.len() * self.up;
            self.recent.copy_within(chunk.len()..chunk.len() + old, 0);
        }
        written
    }

    pub fn reset(&mut self) {
        self.recent.fill(0.0);
        self.position = 0;
    }
}

/// Converts a whole recording at the best quality. Starts at the same moment and lasts equally long.
pub fn convert(audio: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to {
        return audio.to_vec();
    }
    let mut resampler = Resampler::new(from, to, Quality::File);
    let len = (audio.len() as u64 * to as u64).div_ceil(from as u64) as usize;
    let lag = if from > to {
        resampler.delay * resampler.up
    } else {
        resampler.delay * resampler.down
    };
    // Start reading at the middle of the filter, and push the end through with silence.
    resampler.position = lag;
    let tail = vec![0.0; lag / resampler.up + 1];
    let mut out = vec![0.0; len + 2 * resampler.max_output(tail.len())];
    let n = resampler.process(audio, &mut out);
    resampler.process(&tail, &mut out[n..]);
    out.truncate(len);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    const RATES: [u32; 4] = [16_000, 24_000, 40_000, 44_100];

    fn sine(hz: f64, rate: u32, len: usize) -> Vec<f32> {
        (0..len)
            .map(|i| (TAU * hz * i as f64 / rate as f64).sin() as f32 * 0.5)
            .collect()
    }

    /// Level of `audio` minus the sine it should be, in dB below that sine. `late` in seconds.
    fn error(audio: &[f32], hz: f64, rate: u32, late: f64) -> f64 {
        let (mut wrong, mut right) = (0.0, 0.0);
        let edge = audio.len() / 8;
        for (i, &y) in audio
            .iter()
            .enumerate()
            .skip(edge)
            .take(audio.len() - 2 * edge)
        {
            let want = 0.5 * (TAU * hz * (i as f64 / rate as f64 - late)).sin();
            wrong += (y as f64 - want).powi(2);
            right += want * want;
        }
        10.0 * (wrong / right).log10()
    }

    fn stream(from: u32, to: u32, audio: &[f32], blocks: &[usize]) -> (Vec<f32>, f64) {
        let mut r = Resampler::new(from, to, Quality::Live);
        let (mut out, mut rest) = (Vec::new(), audio);
        for &block in blocks.iter().cycle() {
            let (now, later) = rest.split_at(block.min(rest.len()));
            let mut buffer = vec![0.0; r.max_output(now.len())];
            let n = r.process(now, &mut buffer);
            out.extend_from_slice(&buffer[..n]);
            rest = later;
            if rest.is_empty() {
                break;
            }
        }
        (out, r.delay() as f64 / from.max(to) as f64)
    }

    #[test]
    fn streams_are_exact_and_late_by_what_they_say() {
        for rate in RATES {
            for (from, to) in [(48_000, rate), (rate, 48_000)] {
                for hz in [100.0, 1000.0, 0.3 * rate as f64, 0.42 * rate as f64] {
                    let (out, late) = stream(from, to, &sine(hz, from, from as usize / 2), &[480]);
                    let error = error(&out, hz, to, late);
                    assert!(error < -60.0, "{from} to {to} at {hz} Hz: {error} dB");
                }
            }
        }
    }

    #[test]
    fn delays_are_known() {
        let delay = |rate| Resampler::new(48_000, rate, Quality::Live).delay();
        assert_eq!(RATES.map(delay), [72, 48, 29, 27]);
    }

    #[test]
    fn what_the_lower_rate_cannot_carry_is_removed() {
        for rate in RATES.into_iter().filter(|&r| r < 44_100) {
            for ratio in [0.56, 0.7, 0.95] {
                let hz = ratio * rate as f64;
                if hz > 23_900.0 {
                    continue;
                }
                let (out, _) = stream(48_000, rate, &sine(hz, 48_000, 24_000), &[480]);
                let peak = out[1000..].iter().fold(0.0f32, |m, x| m.max(x.abs()));
                assert!(peak < 0.5e-3, "{hz} Hz into {rate}: {peak}");
            }
        }
    }

    #[test]
    fn block_size_changes_nothing_and_even_blocks_give_even_output() {
        for (from, to, block, expected) in [
            (48_000, 16_000, 480, 160),
            (48_000, 44_100, 480, 441),
            (40_000, 48_000, 400, 480),
            (24_000, 48_000, 240, 480),
        ] {
            let audio = sine(440.0, from, 9600);
            let (whole, _) = stream(from, to, &audio, &[9600]);
            let (pieces, _) = stream(from, to, &audio, &[1, 7, 480, 333, 64]);
            assert_eq!(whole, pieces);
            let mut r = Resampler::new(from, to, Quality::Live);
            let mut out = vec![0.0; r.max_output(block)];
            for part in audio.chunks_exact(block) {
                assert_eq!(r.process(part, &mut out), expected);
            }
        }
    }

    #[test]
    fn files_keep_their_start_length_and_content() {
        for (from, to) in [
            (44_100, 48_000),
            (48_000, 44_100),
            (22_050, 48_000),
            (96_000, 48_000),
            (11_025, 16_000),
        ] {
            let hz = 0.45 * from.min(to) as f64;
            let len = from as usize / 3 + 1;
            let out = convert(&sine(hz, from, len), from, to);
            assert_eq!(out.len(), (len * to as usize).div_ceil(from as usize));
            let error = error(&out, hz, to, 0.0);
            assert!(error < -95.0, "{from} to {to}: {error} dB");
        }
        // Everything that would fold back is gone.
        let out = convert(&sine(24_100.0, 96_000, 96_000), 96_000, 48_000);
        let peak = out[4800..40_000].iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!(peak < 3e-6, "{peak}");
        assert!(convert(&[], 44_100, 48_000).is_empty());
    }
}

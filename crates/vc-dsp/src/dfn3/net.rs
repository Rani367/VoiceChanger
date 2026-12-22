//! DeepFilterNet3 for one frame of 10 ms. Everything is laid out `[frequency][channel]` with 64 channels.

use super::kernel::{GRU, LANES, Then, gates, multiply, sigmoid, tanh};
use super::weights::{Grouped, Gru, Mat, Reader};
use std::sync::LazyLock;

const C: usize = 64;
/// Bands on the ear's scale, over the whole spectrum.
pub const BANDS: usize = 32;
/// Bins below 4.8 kHz, where a filter over time replaces the plain gain.
pub const FINE: usize = 96;
/// Frames that filter spans.
pub const ORDER: usize = 5;

const RELU: Then = Then {
    bias: None,
    add: false,
    relu: true,
};

/// A 1x3 convolution over frequency per channel, then a mix of the channels.
struct Separable {
    taps: Box<[f32]>,
    mix: Mat,
    bias: Box<[f32]>,
}

impl Separable {
    fn mix(&self, rows: usize, x: &[f32], out: &mut [f32]) {
        let then = Then {
            bias: Some(&self.bias),
            ..RELU
        };
        multiply(rows, (x, C), &self.mix, (out, C), then);
    }
}

/// A side path from encoder to decoder: scale and bias per channel.
struct Side(Box<[f32]>, Box<[f32]>);

impl Side {
    fn add(&self, x: &[f32], out: &mut [f32]) {
        for (x, out) in x.as_chunks::<C>().0.iter().zip(out.as_chunks_mut::<C>().0) {
            for c in 0..C {
                out[c] += (x[c] * self.0[c] + self.1[c]).max(0.0);
            }
        }
    }
}

struct Weights {
    band0: (Box<[f32]>, Box<[f32]>),
    band: [Separable; 3],
    fine0: Separable,
    fine1: Separable,
    fine_in: Grouped,
    enc_in: Grouped,
    enc_gru: Gru,
    enc_out: Grouped,
    snr: (Box<[f32]>, Box<[f32]>),
    gain_in: Grouped,
    gain_gru: [Gru; 2],
    gain_out: Grouped,
    up: [(Side, Separable); 3],
    side0: Side,
    last: (Box<[f32]>, Box<[f32]>),
    filter_in: Grouped,
    filter_gru: [Gru; 2],
    filter_skip: Grouped,
    filter_side: ([Mat; ORDER], Box<[f32]>),
    filter_out: Grouped,
}

/// Shared by all instances: 9 MB once expanded.
static WEIGHTS: LazyLock<Weights> = LazyLock::new(|| {
    let mut r = Reader::new();
    let separable = |r: &mut Reader, taps: usize| Separable {
        taps: r.floats(taps * C),
        mix: r.matrix(C, C),
        bias: r.floats(C),
    };
    let side = |r: &mut Reader| Side(r.floats(C), r.floats(C));
    // In the order of the file.
    let weights = Weights {
        band0: (r.floats(9 * C), r.floats(C)),
        band: std::array::from_fn(|_| separable(&mut r, 3)),
        fine0: separable(&mut r, 9),
        fine1: separable(&mut r, 3),
        fine_in: r.grouped(32, 96, 16),
        enc_in: r.grouped(16, 32, 16),
        enc_gru: r.gru(),
        enc_out: r.grouped(16, 16, 32),
        snr: (r.floats(512), r.floats(1)),
        gain_in: {
            r.half = true;
            r.grouped(16, 32, 16)
        },
        gain_gru: [r.gru(), r.gru()],
        gain_out: r.grouped(16, 16, 32),
        up: std::array::from_fn(|_| (side(&mut r), separable(&mut r, 3))),
        side0: side(&mut r),
        last: (r.floats(3 * C), r.floats(1)),
        filter_in: r.grouped(8, 64, 32),
        filter_gru: [r.gru(), r.gru()],
        filter_skip: r.grouped(16, 32, 16),
        filter_side: (std::array::from_fn(|_| r.matrix(C, 10)), r.floats(10)),
        filter_out: r.grouped(16, 16, 60),
    };
    r.finish();
    weights
});

/// Room for the padding of the last group of a grouped layer.
const GROUP_PAD: usize = LANES;

pub struct Network {
    w: &'static Weights,
    // What the network remembers.
    band_past: [[f32; BANDS + 2]; 3],
    fine_past: [[[f32; FINE + 2]; 2]; 3],
    enc_state: [f32; GRU],
    gain_state: [[f32; GRU]; 2],
    filter_state: [[f32; GRU]; 2],
    /// Sums of the filter's side path for this frame and the next four, a ring starting at `side_at`.
    side_sums: [[f32; FINE * LANES]; ORDER],
    side_at: usize,
    // Results of the encoder, used by both decoders.
    e0: [f32; 32 * C],
    e1: [f32; 16 * C],
    e2: [f32; 8 * C],
    e3: [f32; 8 * C],
    c0: [f32; FINE * C],
    embedding: [f32; 512],
    // Scratch.
    wide: [f32; FINE * C],
    half: [f32; 48 * C],
    v512: [f32; 512],
    v256: [f32; GRU],
    from_input: [f32; 3 * GRU],
    from_state: [f32; 3 * GRU],
    filter: [f32; FINE * 2 * ORDER + GROUP_PAD],
}

/// 1x3 convolution over frequency, per channel, keeping every `stride`th row.
fn convolve(x: &[f32], rows: usize, taps: &[f32], stride: usize, out: &mut [f32]) {
    let out = out.as_chunks_mut::<C>().0;
    for (f, out) in out.iter_mut().take(rows.div_ceil(stride)).enumerate() {
        out.fill(0.0);
        for (k, taps) in taps.as_chunks::<C>().0.iter().enumerate() {
            let Some(row) = (f * stride + k).checked_sub(1).filter(|&r| r < rows) else {
                continue;
            };
            let x = &x[row * C..][..C];
            for c in 0..C {
                out[c] += taps[c] * x[c];
            }
        }
    }
}

/// The transposed version with stride 2: twice as many rows.
fn spread(x: &[f32], rows: usize, taps: &[f32], out: &mut [f32]) {
    let taps = taps.as_chunks::<C>().0;
    let x = &x.as_chunks::<C>().0[..rows];
    let out = out.as_chunks_mut::<C>().0;
    for (r, now) in x.iter().enumerate() {
        let next = x.get(r + 1).unwrap_or(&[0.0; C]);
        for c in 0..C {
            out[2 * r][c] = taps[1][c] * now[c];
            out[2 * r + 1][c] = taps[2][c] * now[c] + taps[0][c] * next[c];
        }
    }
}

fn grouped(layer: &Grouped, x: &[f32], out: &mut [f32], outputs: usize, then: Then) {
    // Upwards, so that each group overwrites the padding of the one before.
    for (i, w) in layer.0.iter().enumerate() {
        let x = &x[i * w.inputs..];
        multiply(1, (x, 0), w, (&mut out[i * outputs..], 0), then);
    }
}

impl Network {
    pub fn new() -> Box<Self> {
        Box::new(Self {
            w: &WEIGHTS,
            band_past: [[0.0; BANDS + 2]; 3],
            fine_past: [[[0.0; FINE + 2]; 2]; 3],
            enc_state: [0.0; GRU],
            gain_state: [[0.0; GRU]; 2],
            filter_state: [[0.0; GRU]; 2],
            side_sums: [[0.0; FINE * LANES]; ORDER],
            side_at: 0,
            e0: [0.0; 32 * C],
            e1: [0.0; 16 * C],
            e2: [0.0; 8 * C],
            e3: [0.0; 8 * C],
            c0: [0.0; FINE * C],
            embedding: [0.0; 512],
            wide: [0.0; FINE * C],
            half: [0.0; 48 * C],
            v512: [0.0; 512],
            v256: [0.0; GRU],
            from_input: [0.0; 3 * GRU],
            from_state: [0.0; 3 * GRU],
            filter: [0.0; FINE * 2 * ORDER + GROUP_PAD],
        })
    }

    pub fn reset(&mut self) {
        self.band_past = [[0.0; BANDS + 2]; 3];
        self.fine_past = [[[0.0; FINE + 2]; 2]; 3];
        self.enc_state.fill(0.0);
        self.gain_state = [[0.0; GRU]; 2];
        self.filter_state = [[0.0; GRU]; 2];
        self.side_sums = [[0.0; FINE * LANES]; ORDER];
    }

    /// Takes in the newest frame and returns its signal-to-noise ratio in dB, -15 to 35.
    pub fn encode(&mut self, bands: &[f32; BANDS], re: &[f32; FINE], im: &[f32; FINE]) -> f32 {
        let w = self.w;
        self.band_past.rotate_left(1);
        self.band_past[2][1..=BANDS].copy_from_slice(bands);
        self.fine_past.rotate_left(1);
        self.fine_past[2][0][1..=FINE].copy_from_slice(re);
        self.fine_past[2][1][1..=FINE].copy_from_slice(im);

        // 3x3 convolution of the bands, 1 channel to 64.
        let taps = w.band0.0.as_chunks::<C>().0;
        for (f, out) in self.e0.as_chunks_mut::<C>().0.iter_mut().enumerate() {
            out.copy_from_slice(&w.band0.1[..C]);
            for (t, past) in self.band_past.iter().enumerate() {
                for k in 0..3 {
                    for c in 0..C {
                        out[c] += taps[t * 3 + k][c] * past[f + k];
                    }
                }
            }
            out.iter_mut().for_each(|x| *x = x.max(0.0));
        }
        convolve(&self.e0, 32, &w.band[0].taps, 2, &mut self.wide);
        w.band[0].mix(16, &self.wide, &mut self.e1);
        convolve(&self.e1, 16, &w.band[1].taps, 2, &mut self.wide);
        w.band[1].mix(8, &self.wide, &mut self.e2);
        convolve(&self.e2, 8, &w.band[2].taps, 1, &mut self.wide);
        w.band[2].mix(8, &self.wide, &mut self.e3);

        // 3x3 convolution of the fine bins: real parts make the first 32 channels, imaginary parts the rest.
        let taps = w.fine0.taps.as_chunks::<C>().0;
        for (f, out) in self.wide.as_chunks_mut::<C>().0.iter_mut().enumerate() {
            out.fill(0.0);
            for (t, past) in self.fine_past.iter().enumerate() {
                for k in 0..3 {
                    let taps = &taps[t * 3 + k];
                    let (re, im) = (past[0][f + k], past[1][f + k]);
                    for c in 0..C / 2 {
                        out[c] += taps[c] * re;
                        out[C / 2 + c] += taps[C / 2 + c] * im;
                    }
                }
            }
        }
        w.fine0.mix(FINE, &self.wide, &mut self.c0);
        convolve(&self.c0, FINE, &w.fine1.taps, 2, &mut self.wide);
        w.fine1.mix(FINE / 2, &self.wide, &mut self.half);

        // Both meet in one vector, which the recurrent unit follows over time.
        grouped(&w.fine_in, &self.half, &mut self.v512, 16, RELU);
        self.embedding.copy_from_slice(&self.e3);
        self.embedding
            .iter_mut()
            .zip(&self.v512)
            .for_each(|(e, x)| *e += x);
        grouped(&w.enc_in, &self.embedding, &mut self.v256, 16, RELU);
        recur(
            &w.enc_gru,
            &self.v256,
            &mut self.enc_state,
            &mut self.from_input,
            &mut self.from_state,
        );
        grouped(&w.enc_out, &self.enc_state, &mut self.embedding, 32, RELU);

        let sum = crate::fx::parts::dot(&self.embedding, &w.snr.0);
        sigmoid::<false>(sum + w.snr.1[0]) * 50.0 - 15.0
    }

    /// Gain per band, 0..1.
    pub fn gains(&mut self, gains: &mut [f32; BANDS]) {
        let w = self.w;
        grouped(&w.gain_in, &self.embedding, &mut self.v256, 16, RELU);
        let [first, second] = &mut self.gain_state;
        recur(
            &w.gain_gru[0],
            &self.v256,
            first,
            &mut self.from_input,
            &mut self.from_state,
        );
        recur(
            &w.gain_gru[1],
            first,
            second,
            &mut self.from_input,
            &mut self.from_state,
        );
        grouped(&w.gain_out, second, &mut self.v512, 32, RELU);

        w.up[0].0.add(&self.e3, &mut self.v512);
        convolve(&self.v512, 8, &w.up[0].1.taps, 1, &mut self.wide);
        w.up[0].1.mix(8, &self.wide, &mut self.half);
        w.up[1].0.add(&self.e2, &mut self.half);
        spread(&self.half, 8, &w.up[1].1.taps, &mut self.wide);
        w.up[1].1.mix(16, &self.wide, &mut self.half);
        w.up[2].0.add(&self.e1, &mut self.half);
        spread(&self.half, 16, &w.up[2].1.taps, &mut self.wide);
        w.up[2].1.mix(32, &self.wide, &mut self.half);
        w.side0.add(&self.e0, &mut self.half);

        // 1x3 convolution down to one channel.
        let rows = &self.half.as_chunks::<C>().0[..BANDS];
        let taps = w.last.0.as_chunks::<C>().0;
        for (f, gain) in gains.iter_mut().enumerate() {
            let sum = |k: usize| {
                let row = rows.get((f + k).wrapping_sub(1));
                row.map_or(0.0, |row| crate::fx::parts::dot(row, &taps[k]))
            };
            *gain = sigmoid::<false>(w.last.1[0] + sum(0) + sum(1) + sum(2));
        }
    }

    /// The filter over time for the fine bins, `[bin][frame][re, im]`.
    pub fn filter(&mut self) -> &[[f32; 2 * ORDER]] {
        let w = self.w;
        grouped(&w.filter_in, &self.embedding, &mut self.v256, 32, RELU);
        let [first, second] = &mut self.filter_state;
        recur(
            &w.filter_gru[0],
            &self.v256,
            first,
            &mut self.from_input,
            &mut self.from_state,
        );
        recur(
            &w.filter_gru[1],
            first,
            second,
            &mut self.from_input,
            &mut self.from_state,
        );
        self.v256.copy_from_slice(second);
        let add = Then {
            add: true,
            ..Then::default()
        };
        grouped(&w.filter_skip, &self.embedding, &mut self.v256, 16, add);
        grouped(
            &w.filter_out,
            &self.v256,
            &mut self.filter,
            60,
            Then::default(),
        );
        tanh(&mut self.filter[..FINE * 2 * ORDER]);

        // The side path is a filter over five frames; each frame is added to the sums it will be part of.
        for (age, w) in w.filter_side.0.iter().enumerate() {
            let sums = &mut self.side_sums[(self.side_at + ORDER - 1 - age) % ORDER];
            multiply(FINE, (&self.c0, C), w, (sums, LANES), add);
        }
        let ready = &mut self.side_sums[self.side_at];
        self.side_at = (self.side_at + 1) % ORDER;
        let filter = self.filter[..FINE * 2 * ORDER]
            .as_chunks_mut::<{ 2 * ORDER }>()
            .0;
        for (out, x) in filter.iter_mut().zip(ready.as_chunks::<LANES>().0) {
            for i in 0..2 * ORDER {
                out[i] += (x[i] + w.filter_side.1[i]).max(0.0);
            }
        }
        ready.fill(0.0);
        filter
    }
}

fn recur(
    gru: &Gru,
    x: &[f32; GRU],
    state: &mut [f32; GRU],
    from_input: &mut [f32; 3 * GRU],
    from_state: &mut [f32; 3 * GRU],
) {
    let with = |bias| Then {
        bias: Some(bias),
        ..Then::default()
    };
    multiply(
        1,
        (x, 0),
        &gru.input,
        (from_input, 0),
        with(&gru.input_bias),
    );
    multiply(
        1,
        (state, 0),
        &gru.recurrent,
        (from_state, 0),
        with(&gru.recurrent_bias),
    );
    gates(from_input, from_state, state);
}

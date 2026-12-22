//! Reads the packed weights: tensors one after the other, each padded to 64 bytes, matrices of the encoder as
//! 32-bit floats and those of the decoders as 16-bit ones.

use super::kernel::LANES;

static FILE: &[u8] = include_bytes!("dfn3.bin");
const PAD: usize = 64;

/// A matrix `inputs x outputs`, stored in columns of 16 outputs: `[outputs / 16][inputs][16]`.
pub struct Mat {
    pub inputs: usize,
    pub outputs: usize,
    pub w: Box<[[f32; LANES]]>,
}

/// Small matrices along the diagonal of a big one.
pub struct Grouped(pub Box<[Mat]>);

pub struct Gru {
    pub input: Mat,
    pub input_bias: Box<[f32]>,
    pub recurrent: Mat,
    pub recurrent_bias: Box<[f32]>,
}

pub struct Reader {
    rest: &'static [u8],
    /// The decoders' matrices are stored in half precision.
    pub half: bool,
}

impl Reader {
    pub fn new() -> Self {
        Self {
            rest: FILE,
            half: false,
        }
    }

    fn bytes(&mut self, len: usize) -> &'static [u8] {
        let (head, rest) = self.rest.split_at(len.next_multiple_of(PAD));
        self.rest = rest;
        &head[..len]
    }

    pub fn floats(&mut self, len: usize) -> Box<[f32]> {
        let (words, _) = self.bytes(4 * len.next_multiple_of(LANES)).as_chunks();
        words.iter().map(|&b| f32::from_le_bytes(b)).collect()
    }

    fn matrix_data(&mut self, len: usize) -> Box<[f32]> {
        if !self.half {
            return self.floats(len);
        }
        let (words, _) = self.bytes(2 * len).as_chunks();
        words
            .iter()
            .map(|&b| expand(u16::from_le_bytes(b)))
            .collect()
    }

    pub fn matrix(&mut self, inputs: usize, outputs: usize) -> Mat {
        self.grouped(1, inputs, outputs)
            .0
            .into_iter()
            .next()
            .unwrap()
    }

    pub fn grouped(&mut self, groups: usize, inputs: usize, outputs: usize) -> Grouped {
        let outputs = outputs.next_multiple_of(LANES);
        let data = self.matrix_data(groups * inputs * outputs);
        let group = |w: &[f32]| Mat {
            inputs,
            outputs,
            w: w.as_chunks().0.into(),
        };
        Grouped(data.chunks(inputs * outputs).map(group).collect())
    }

    pub fn gru(&mut self) -> Gru {
        let (input, recurrent) = (self.matrix(256, 768), self.matrix(256, 768));
        Gru {
            input,
            recurrent,
            input_bias: self.floats(768),
            recurrent_bias: self.floats(768),
        }
    }

    pub fn finish(self) {
        assert!(self.rest.is_empty(), "weights and network disagree");
    }
}

/// IEEE half to single precision.
fn expand(half: u16) -> f32 {
    let sign = ((half & 0x8000) as u32) << 16;
    let (exponent, mantissa) = ((half >> 10) & 31, (half & 1023) as u32);
    let size = match exponent {
        0 => (mantissa as f32 / 16_777_216.0).to_bits(),
        e => ((e as u32 + 112) << 23) | (mantissa << 13),
    };
    f32::from_bits(sign | size)
}

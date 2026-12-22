//! Reads NumPy's `.npy` and uncompressed `.npz` files, as far as the engine and its tests use them.

use std::collections::BTreeMap;

/// Shape and raw little-endian numbers of an array in C order, and its type as NumPy writes it, like `<f4`.
pub struct Array<'a> {
    pub kind: &'a str,
    pub shape: Vec<usize>,
    pub data: &'a [u8],
}

pub fn parse(file: &[u8]) -> Option<Array<'_>> {
    let rest = file.strip_prefix(b"\x93NUMPY")?;
    // Version 1 has a header length of two bytes, later versions of four.
    let (len, at) = match rest.first()? {
        1 => (u16::from_le_bytes(rest.get(2..4)?.try_into().ok()?) as usize, 4),
        _ => (u32::from_le_bytes(rest.get(2..6)?.try_into().ok()?) as usize, 6),
    };
    let header = std::str::from_utf8(rest.get(at..at + len)?).ok()?;
    let value = |key: &str| header.split_once(key).map(|(_, v)| v);
    let kind = value("'descr': '")?.split('\'').next()?;
    let shape = value("'shape': (")?.split(')').next()?;
    let shape = shape.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::parse).collect::<Result<_, _>>().ok()?;
    let c_order = value("'fortran_order': ")?.starts_with("False");
    c_order.then_some(Array { kind, shape, data: &rest[at + len..] })
}

impl Array<'_> {
    /// Sound stored as whole numbers of 16 bits.
    pub fn sound(&self) -> Option<Vec<f32>> {
        (self.kind == "<i2").then(|| self.data.as_chunks::<2>().0.iter().map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0).collect())
    }
    pub fn f32(&self) -> Option<Vec<f32>> {
        let whole = self.kind == "<f4" && self.data.len() == 4 * self.shape.iter().product::<usize>();
        whole.then(|| self.data.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect())
    }
}

/// The arrays of an `.npz` file, which is a zip archive.
pub fn unpack(file: &[u8]) -> Option<BTreeMap<String, Array<'_>>> {
    let int = |at: usize, n: usize| Some(file.get(at..at + n)?.iter().rev().fold(0, |v, b| v << 8 | *b as usize));
    let end = file.windows(4).rposition(|w| w == b"PK\x05\x06")?;
    let (count, mut at) = (int(end + 10, 2)?, int(end + 16, 4)?);
    let mut arrays = BTreeMap::new();
    for _ in 0..count {
        let (method, size, name, extra, comment, local) = (int(at + 10, 2)?, int(at + 24, 4)?, int(at + 28, 2)?, int(at + 30, 2)?, int(at + 32, 2)?, int(at + 42, 4)?);
        if method != 0 {
            return None;
        }
        let key = std::str::from_utf8(file.get(at + 46..at + 46 + name)?).ok()?.trim_end_matches(".npy");
        let from = local + 30 + int(local + 26, 2)? + int(local + 28, 2)?;
        arrays.insert(key.to_owned(), parse(file.get(from..from + size)?)?);
        at += 46 + name + extra + comment;
    }
    Some(arrays)
}

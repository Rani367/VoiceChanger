//! Reads NumPy's `.npy` files, as far as the engine and its tests use them.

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
    pub fn f32(&self) -> Option<Vec<f32>> {
        let whole = self.kind == "<f4" && self.data.len() == 4 * self.shape.iter().product::<usize>();
        whole.then(|| self.data.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect())
    }
}

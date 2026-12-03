use crate::{Error, Result, math, numel};
use alloc::vec::Vec;

struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n).ok_or(Error::Weights)?;
        self.0 = b;
        Ok(a)
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(
            self.take(4)?.try_into().map_err(|_| Error::Weights)?,
        ))
    }
}

pub(crate) fn load(bytes: &[u8], shapes: &[Vec<usize>]) -> Result<Vec<Vec<f32>>> {
    let mut r = Reader(bytes);
    if r.take(4)? != b"BRN1" || r.u32()? as usize != shapes.len() {
        return Err(Error::Weights);
    }
    let mut tensors = Vec::with_capacity(shapes.len());
    for shape in shapes {
        let header = r.take(4)?;
        let width = match header[0] {
            1 => 4,
            2 => 2,
            _ => return Err(Error::Weights),
        };
        if header[1] as usize != shape.len() || header[2..] != [0, 0] {
            return Err(Error::Weights);
        }
        for &d in shape {
            if r.u32()? as usize != d {
                return Err(Error::Weights);
            }
        }
        let raw = r.take(numel(shape)? * width)?;
        let mut values = Vec::with_capacity(numel(shape)?);
        for chunk in raw.chunks_exact(width) {
            let value = if width == 4 {
                f32::from_bits(u32::from_le_bytes(
                    chunk.try_into().map_err(|_| Error::Weights)?,
                ))
            } else {
                half(u16::from_le_bytes(
                    chunk.try_into().map_err(|_| Error::Weights)?,
                ))
            };
            values.push(math::canonical(value));
        }
        tensors.push(values);
    }
    if !r.0.is_empty() {
        return Err(Error::Weights);
    }
    Ok(tensors)
}

/// IEEE binary16 to binary32, using integer operations (including subnormals).
fn half(h: u16) -> f32 {
    let sign = ((h & 0x8000) as u32) << 16;
    let exp = (h >> 10) & 31;
    let mut mant = (h & 1023) as u32;
    let bits = match exp {
        0 if mant == 0 => sign,
        0 => {
            let mut e = 113u32;
            while mant & 1024 == 0 {
                mant <<= 1;
                e -= 1;
            }
            sign | (e << 23) | ((mant & 1023) << 13)
        }
        31 => sign | 0x7f80_0000 | (mant << 13),
        _ => sign | (((exp as u32) + 112) << 23) | (mant << 13),
    };
    math::canonical(f32::from_bits(bits))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn half_special_and_normal() {
        for (h, bits) in [
            (0, 0),
            (0x8000, 0x8000_0000),
            (0x3c00, 0x3f80_0000),
            (1, 0x3380_0000),
            (0x3ff, 0x387f_c000),
            (0x400, 0x3880_0000),
            (0x7bff, 0x477f_e000),
            (0x7c00, 0x7f80_0000),
            (0xfc00, 0xff80_0000),
            (0x7c01, 0x7fc0_0000),
        ] {
            assert_eq!(half(h).to_bits(), bits);
        }
    }
}

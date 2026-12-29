//! Minimal RFC 1951 inflate and RFC 1950 zlib unwrap with an output cap.

use super::limits::MAX_STREAM_BYTES;

const MAX_BITS: usize = 15;
const MAX_LIT: usize = 286;
const MAX_DIST: usize = 30;
const MAX_CODE: usize = 316;

const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
const CLEN_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    bitbuf: u32,
    bitcnt: u32,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            bitbuf: 0,
            bitcnt: 0,
        }
    }

    fn bits(&mut self, n: u32) -> Result<u32, String> {
        if n == 0 {
            return Ok(0);
        }
        while self.bitcnt < n {
            if self.pos >= self.data.len() {
                return Err("truncated deflate stream".into());
            }
            self.bitbuf |= u32::from(self.data[self.pos]) << self.bitcnt;
            self.pos += 1;
            self.bitcnt += 8;
        }
        let mask = if n == 32 { u32::MAX } else { (1u32 << n) - 1 };
        let val = self.bitbuf & mask;
        self.bitbuf >>= n;
        self.bitcnt -= n;
        Ok(val)
    }

    fn align_byte(&mut self) {
        let drop = self.bitcnt % 8;
        if drop > 0 {
            self.bitbuf >>= drop;
            self.bitcnt -= drop;
        }
    }
}

struct Huffman {
    counts: [u16; MAX_BITS + 1],
    symbols: Vec<u16>,
}

impl Huffman {
    fn from_lengths(lengths: &[u8]) -> Result<Self, String> {
        let mut counts = [0u16; MAX_BITS + 1];
        for &len in lengths {
            if len as usize > MAX_BITS {
                return Err("invalid Huffman code length".into());
            }
            counts[len as usize] += 1;
        }
        if counts[0] as usize == lengths.len() {
            return Ok(Self {
                counts,
                symbols: Vec::new(),
            });
        }
        let mut left = 1i32;
        for len in 1..=MAX_BITS {
            left <<= 1;
            left -= i32::from(counts[len]);
            if left < 0 {
                return Err("oversubscribed Huffman tree".into());
            }
        }
        let mut offs = [0u16; MAX_BITS + 1];
        for len in 1..MAX_BITS {
            offs[len + 1] = offs[len] + counts[len];
        }
        let mut symbols = vec![0u16; lengths.len()];
        for (sym, &len) in lengths.iter().enumerate() {
            if len != 0 {
                let slot = offs[len as usize] as usize;
                if slot < symbols.len() {
                    symbols[slot] = sym as u16;
                }
                offs[len as usize] += 1;
            }
        }
        Ok(Self { counts, symbols })
    }

    fn decode(&self, br: &mut BitReader<'_>) -> Result<u16, String> {
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0i32;
        for len in 1..=MAX_BITS {
            code |= br.bits(1)? as i32;
            let count = i32::from(self.counts[len]);
            if code - first < count {
                let slot = (index + (code - first)) as usize;
                return self
                    .symbols
                    .get(slot)
                    .copied()
                    .ok_or_else(|| "invalid Huffman symbol".into());
            }
            index += count;
            first += count;
            first <<= 1;
            code <<= 1;
        }
        Err("invalid Huffman code".into())
    }
}

fn fixed_tables() -> Result<(Huffman, Huffman), String> {
    let mut lit = [0u8; 288];
    lit[..144].fill(8);
    lit[144..256].fill(9);
    lit[256..280].fill(7);
    lit[280..288].fill(8);
    let dist = [5u8; 32];
    Ok((Huffman::from_lengths(&lit)?, Huffman::from_lengths(&dist)?))
}

fn decode_codes(
    br: &mut BitReader<'_>,
    lit: &Huffman,
    dist: &Huffman,
    out: &mut Vec<u8>,
    max_out: usize,
) -> Result<(), String> {
    loop {
        let sym = lit.decode(br)?;
        if sym < 256 {
            if out.len() >= max_out {
                return Err(format!(
                    "decompressed stream exceeds limit of {max_out} bytes"
                ));
            }
            out.push(sym as u8);
        } else if sym == 256 {
            return Ok(());
        } else {
            let idx = (sym - 257) as usize;
            if idx >= LEN_BASE.len() {
                return Err("invalid length code".into());
            }
            let mut len = LEN_BASE[idx] as usize;
            if LEN_EXTRA[idx] > 0 {
                len += br.bits(u32::from(LEN_EXTRA[idx]))? as usize;
            }
            let dsym = dist.decode(br)? as usize;
            if dsym >= DIST_BASE.len() {
                return Err("invalid distance code".into());
            }
            let mut distance = DIST_BASE[dsym] as usize;
            if DIST_EXTRA[dsym] > 0 {
                distance += br.bits(u32::from(DIST_EXTRA[dsym]))? as usize;
            }
            if distance == 0 || distance > out.len() {
                return Err("invalid deflate distance".into());
            }
            if out.len().saturating_add(len) > max_out {
                return Err(format!(
                    "decompressed stream exceeds limit of {max_out} bytes"
                ));
            }
            for _ in 0..len {
                let b = out[out.len() - distance];
                out.push(b);
            }
        }
    }
}

fn dynamic_tables(br: &mut BitReader<'_>) -> Result<(Huffman, Huffman), String> {
    let nlit = br.bits(5)? as usize + 257;
    let ndist = br.bits(5)? as usize + 1;
    let nclen = br.bits(4)? as usize + 4;
    if nlit > MAX_LIT || ndist > MAX_DIST {
        return Err("invalid dynamic Huffman sizes".into());
    }
    let mut clen = [0u8; 19];
    for i in 0..nclen {
        clen[CLEN_ORDER[i]] = br.bits(3)? as u8;
    }
    let clen_huff = Huffman::from_lengths(&clen)?;
    let mut lengths = vec![0u8; nlit + ndist];
    let mut i = 0usize;
    while i < lengths.len() {
        let sym = clen_huff.decode(br)?;
        match sym {
            0..=15 => {
                lengths[i] = sym as u8;
                i += 1;
            }
            16 => {
                if i == 0 {
                    return Err("repeat code without previous length".into());
                }
                let repeat = br.bits(2)? as usize + 3;
                if i + repeat > lengths.len() {
                    return Err("repeat overflows Huffman lengths".into());
                }
                let prev = lengths[i - 1];
                for _ in 0..repeat {
                    lengths[i] = prev;
                    i += 1;
                }
            }
            17 => {
                let repeat = br.bits(3)? as usize + 3;
                if i + repeat > lengths.len() {
                    return Err("zero-repeat overflows Huffman lengths".into());
                }
                i += repeat;
            }
            18 => {
                let repeat = br.bits(7)? as usize + 11;
                if i + repeat > lengths.len() {
                    return Err("long zero-repeat overflows Huffman lengths".into());
                }
                i += repeat;
            }
            _ => return Err("invalid code-length symbol".into()),
        }
    }
    let _ = MAX_CODE;
    let lit = Huffman::from_lengths(&lengths[..nlit])?;
    let dist = Huffman::from_lengths(&lengths[nlit..])?;
    Ok((lit, dist))
}

/// Inflate a raw DEFLATE stream, stopping if output would exceed `max_out`.
pub fn inflate_raw(input: &[u8], max_out: usize) -> Result<Vec<u8>, String> {
    let max_out = max_out.min(MAX_STREAM_BYTES);
    let mut br = BitReader::new(input);
    let mut out = Vec::new();
    loop {
        let last = br.bits(1)? == 1;
        let btype = br.bits(2)?;
        match btype {
            0 => {
                br.align_byte();
                let len = br.bits(16)? as usize;
                let nlen = br.bits(16)? as usize;
                if len ^ 0xFFFF != nlen {
                    return Err("invalid stored block length".into());
                }
                if out.len().saturating_add(len) > max_out {
                    return Err(format!(
                        "decompressed stream exceeds limit of {max_out} bytes"
                    ));
                }
                for _ in 0..len {
                    out.push(br.bits(8)? as u8);
                }
            }
            1 => {
                let (lit, dist) = fixed_tables()?;
                decode_codes(&mut br, &lit, &dist, &mut out, max_out)?;
            }
            2 => {
                let (lit, dist) = dynamic_tables(&mut br)?;
                decode_codes(&mut br, &lit, &dist, &mut out, max_out)?;
            }
            _ => return Err("invalid deflate block type".into()),
        }
        if last {
            break;
        }
    }
    Ok(out)
}

/// Inflate a zlib-wrapped stream (PDF FlateDecode). Falls back to raw DEFLATE.
pub fn inflate_zlib_or_raw(input: &[u8], max_out: usize) -> Result<Vec<u8>, String> {
    if input.len() >= 2 {
        let cmf = input[0];
        let flg = input[1];
        let method = cmf & 0x0F;
        let check = (u16::from(cmf) << 8) | u16::from(flg);
        if method == 8 && check % 31 == 0 {
            let mut start = 2usize;
            if flg & 0x20 != 0 {
                if input.len() < 6 {
                    return Err("truncated zlib dictionary header".into());
                }
                start = 6;
            }
            if start < input.len() {
                if let Ok(out) = inflate_raw(&input[start..], max_out) {
                    return Ok(out);
                }
            }
        }
    }
    inflate_raw(input, max_out)
}

/// Build a stored-block DEFLATE stream (for tests and fixtures).
pub fn deflate_stored(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    if data.is_empty() {
        out.push(0x01);
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0xFFFFu16.to_le_bytes());
        return out;
    }
    let mut offset = 0usize;
    while offset < data.len() {
        let chunk = (data.len() - offset).min(65535);
        let last = offset + chunk == data.len();
        out.push(if last { 0x01 } else { 0x00 });
        let len = chunk as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(&data[offset..offset + chunk]);
        offset += chunk;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_roundtrip() {
        let src = b"Peek docs inflate stored block";
        let packed = deflate_stored(src);
        let out = inflate_raw(&packed, 1024).unwrap();
        assert_eq!(out, src);
    }

    #[test]
    fn rejects_over_limit() {
        let src = vec![b'a'; 100];
        let packed = deflate_stored(&src);
        let err = inflate_raw(&packed, 16).unwrap_err();
        assert!(err.contains("limit"));
    }

    #[test]
    fn fixed_huffman_hello() {
        // raw deflate of "hello" with a final fixed-Huffman block
        let packed = [0xCB, 0x48, 0xCD, 0xC9, 0xC9, 0x07, 0x00];
        let out = inflate_raw(&packed, 64).unwrap();
        assert_eq!(out, b"hello");
    }
}

//! Minimal DEFLATE (RFC 1951) and gzip (RFC 1952) decoder with output limits.

use super::crc::crc32;
use super::limits::MAX_EXTRACT_BYTES;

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

    fn fill(&mut self, n: u32) -> Result<(), String> {
        while self.bitcnt < n {
            if self.pos >= self.data.len() {
                return Err("truncated deflate stream".into());
            }
            self.bitbuf |= u32::from(self.data[self.pos]) << self.bitcnt;
            self.pos += 1;
            self.bitcnt += 8;
        }
        Ok(())
    }

    fn bits(&mut self, n: u32) -> Result<u32, String> {
        if n == 0 {
            return Ok(0);
        }
        self.fill(n)?;
        let v = self.bitbuf & ((1u32 << n) - 1);
        self.bitbuf >>= n;
        self.bitcnt -= n;
        Ok(v)
    }

    fn align_byte(&mut self) {
        let drop = self.bitcnt % 8;
        self.bitbuf >>= drop;
        self.bitcnt -= drop;
    }

    fn read_aligned_bytes(&mut self, n: usize) -> Result<&'a [u8], String> {
        self.align_byte();
        // Drain remaining whole bytes from bit buffer back... after align, bitcnt is multiple of 8.
        while self.bitcnt >= 8 {
            self.pos = self.pos.saturating_sub(1);
            self.bitcnt -= 8;
            self.bitbuf >>= 8;
        }
        self.bitbuf = 0;
        self.bitcnt = 0;
        if self.pos + n > self.data.len() {
            return Err("truncated stored deflate block".into());
        }
        let slice = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(slice)
    }
}

struct Huffman {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Huffman {
    fn from_lengths(lengths: &[u8]) -> Result<Self, String> {
        let mut counts = [0u16; 16];
        for &len in lengths {
            if len > 15 {
                return Err("invalid huffman code length".into());
            }
            if len > 0 {
                counts[len as usize] += 1;
            }
        }
        let mut symbols = vec![0u16; lengths.len()];
        let mut offs = [0u16; 16];
        for i in 1..16 {
            offs[i] = offs[i - 1] + counts[i - 1];
        }
        for (sym, &len) in lengths.iter().enumerate() {
            if len > 0 {
                let i = offs[len as usize] as usize;
                if i >= symbols.len() {
                    return Err("huffman symbol overflow".into());
                }
                symbols[i] = sym as u16;
                offs[len as usize] += 1;
            }
        }
        Ok(Self { counts, symbols })
    }

    fn decode(&self, br: &mut BitReader<'_>) -> Result<u16, String> {
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0i32;
        for len in 1..16 {
            code |= br.bits(1)? as i32;
            let count = i32::from(self.counts[len]);
            if code - first < count {
                let sym_i = (index + (code - first)) as usize;
                return self
                    .symbols
                    .get(sym_i)
                    .copied()
                    .ok_or_else(|| "huffman symbol out of range".into());
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err("invalid huffman code".into())
    }
}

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

fn fixed_litlen() -> Huffman {
    let mut lengths = [0u8; 288];
    for (i, slot) in lengths.iter_mut().enumerate() {
        *slot = if i <= 143 {
            8
        } else if i <= 255 {
            9
        } else if i <= 279 {
            7
        } else {
            8
        };
    }
    Huffman::from_lengths(&lengths).expect("fixed litlen")
}

fn fixed_dist() -> Huffman {
    Huffman::from_lengths(&[5u8; 32]).expect("fixed dist")
}

fn inflate_block_codes(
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
                return Err(format!("decompressed size exceeds {max_out} byte limit"));
            }
            out.push(sym as u8);
        } else if sym == 256 {
            return Ok(());
        } else if (257..=285).contains(&sym) {
            let idx = (sym - 257) as usize;
            let extra = LEN_EXTRA[idx];
            let len = LEN_BASE[idx] as usize + br.bits(u32::from(extra))? as usize;
            let dsym = dist.decode(br)?;
            if dsym as usize >= DIST_BASE.len() {
                return Err("invalid distance symbol".into());
            }
            let didx = dsym as usize;
            let distance =
                DIST_BASE[didx] as usize + br.bits(u32::from(DIST_EXTRA[didx]))? as usize;
            if distance == 0 || distance > out.len() {
                return Err("invalid deflate distance".into());
            }
            if out.len() + len > max_out {
                return Err(format!("decompressed size exceeds {max_out} byte limit"));
            }
            for _ in 0..len {
                let b = out[out.len() - distance];
                out.push(b);
            }
        } else {
            return Err("invalid literal/length symbol".into());
        }
    }
}

fn decode_dynamic(br: &mut BitReader<'_>) -> Result<(Huffman, Huffman), String> {
    let hlit = br.bits(5)? as usize + 257;
    let hdist = br.bits(5)? as usize + 1;
    let hclen = br.bits(4)? as usize + 4;
    if hlit > 286 || hdist > 32 {
        return Err("invalid dynamic huffman counts".into());
    }
    let mut clen_lens = [0u8; 19];
    for i in 0..hclen {
        clen_lens[CLEN_ORDER[i]] = br.bits(3)? as u8;
    }
    let clen_tree = Huffman::from_lengths(&clen_lens)?;
    let total = hlit + hdist;
    let mut lengths = vec![0u8; total];
    let mut i = 0;
    while i < total {
        let sym = clen_tree.decode(br)?;
        match sym {
            0..=15 => {
                lengths[i] = sym as u8;
                i += 1;
            }
            16 => {
                if i == 0 {
                    return Err("repeat with no previous length".into());
                }
                let rep = br.bits(2)? as usize + 3;
                if i + rep > total {
                    return Err("length repeat overflow".into());
                }
                let prev = lengths[i - 1];
                for _ in 0..rep {
                    lengths[i] = prev;
                    i += 1;
                }
            }
            17 => {
                let rep = br.bits(3)? as usize + 3;
                if i + rep > total {
                    return Err("zero repeat overflow".into());
                }
                i += rep;
            }
            18 => {
                let rep = br.bits(7)? as usize + 11;
                if i + rep > total {
                    return Err("zero repeat overflow".into());
                }
                i += rep;
            }
            _ => return Err("invalid code-length symbol".into()),
        }
    }
    let lit = Huffman::from_lengths(&lengths[..hlit])?;
    let dist = Huffman::from_lengths(&lengths[hlit..])?;
    Ok((lit, dist))
}

/// Inflate a raw DEFLATE stream, stopping at `max_out` bytes.
pub fn inflate(input: &[u8], max_out: usize) -> Result<Vec<u8>, String> {
    let mut br = BitReader::new(input);
    let mut out = Vec::new();
    loop {
        let bfinal = br.bits(1)?;
        let btype = br.bits(2)?;
        match btype {
            0 => {
                br.align_byte();
                let hdr = br.read_aligned_bytes(4)?;
                let len = u16::from_le_bytes([hdr[0], hdr[1]]) as usize;
                let nlen = u16::from_le_bytes([hdr[2], hdr[3]]);
                if nlen != !(len as u16) {
                    return Err("stored block length check failed".into());
                }
                if out.len() + len > max_out {
                    return Err(format!("decompressed size exceeds {max_out} byte limit"));
                }
                let bytes = br.read_aligned_bytes(len)?;
                out.extend_from_slice(bytes);
            }
            1 => {
                let lit = fixed_litlen();
                let dist = fixed_dist();
                inflate_block_codes(&mut br, &lit, &dist, &mut out, max_out)?;
            }
            2 => {
                let (lit, dist) = decode_dynamic(&mut br)?;
                inflate_block_codes(&mut br, &lit, &dist, &mut out, max_out)?;
            }
            _ => return Err("invalid deflate block type".into()),
        }
        if bfinal == 1 {
            break;
        }
    }
    Ok(out)
}

pub fn inflate_default(input: &[u8]) -> Result<Vec<u8>, String> {
    inflate(input, MAX_EXTRACT_BYTES)
}

/// Decode a gzip member. Verifies CRC32 and ISIZE when the trailer is present.
pub fn gunzip(input: &[u8], max_out: usize) -> Result<Vec<u8>, String> {
    if input.len() < 18 || input[0] != 0x1F || input[1] != 0x8B {
        return Err("not a gzip stream".into());
    }
    if input[2] != 8 {
        return Err("unsupported gzip compression method".into());
    }
    let flags = input[3];
    let mut pos = 10usize;
    if flags & 0x04 != 0 {
        if pos + 2 > input.len() {
            return Err("truncated gzip extra".into());
        }
        let xlen = u16::from_le_bytes([input[pos], input[pos + 1]]) as usize;
        pos += 2 + xlen;
    }
    if flags & 0x08 != 0 {
        while pos < input.len() && input[pos] != 0 {
            pos += 1;
        }
        pos += 1;
    }
    if flags & 0x10 != 0 {
        while pos < input.len() && input[pos] != 0 {
            pos += 1;
        }
        pos += 1;
    }
    if flags & 0x02 != 0 {
        pos += 2;
    }
    if pos + 8 > input.len() {
        return Err("truncated gzip stream".into());
    }
    let deflate_end = input.len() - 8;
    if pos > deflate_end {
        return Err("truncated gzip payload".into());
    }
    let out = inflate(&input[pos..deflate_end], max_out)?;
    let crc_got = u32::from_le_bytes(input[deflate_end..deflate_end + 4].try_into().unwrap());
    let isize_got = u32::from_le_bytes(input[deflate_end + 4..].try_into().unwrap());
    if crc32(&out) != crc_got {
        return Err("gzip CRC32 mismatch".into());
    }
    if (out.len() as u32) != isize_got {
        return Err("gzip ISIZE mismatch".into());
    }
    Ok(out)
}

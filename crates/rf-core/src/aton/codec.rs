//! Pure-Rust, bounds-checked 2-way LZ4-style + canonical Huffman block codec for ATON v3.
//!
//! Hardware-independent, zero unsafe, zero external dependencies.
//! Format-compatible with ATON v3 (`mode` byte: `0=raw`, `1=LZ`, `2=LZ+Huff`, `3=Huff`).
//! Uses a caller-owned L1-resident [`CodecScratch`] (`HASH_BITS = 12`, 2 slots = 32 KiB)
//! so segment writers perform **zero** per-block hash-table allocations.

const MIN_MATCH: usize = 4;
const HASH_BITS: usize = 12;
const HASH_SIZE: usize = 1 << HASH_BITS;
const MAX_CODE_BITS: usize = 12;
const LUT_SIZE: usize = 1 << MAX_CODE_BITS;

pub const BLOCK_MODE_RAW: u8 = 0;
pub const BLOCK_MODE_LZ: u8 = 1;
pub const BLOCK_MODE_LZ_HUFF: u8 = 2;
pub const BLOCK_MODE_HUFF: u8 = 3;
pub const HUFF_LUT_SIZE: usize = LUT_SIZE;

/// Reusable scratch buffers eliminating per-block hash-table & Vec allocations during ingest.
pub struct CodecScratch {
    t0: Vec<u32>,
    t1: Vec<u32>,
    lz_buf: Vec<u8>,
    huff_buf: Vec<u8>,
}

impl Default for CodecScratch {
    fn default() -> Self {
        Self::new()
    }
}

impl CodecScratch {
    pub fn new() -> Self {
        Self {
            t0: vec![u32::MAX; HASH_SIZE],
            t1: vec![u32::MAX; HASH_SIZE],
            lz_buf: Vec::with_capacity(16 * 1024),
            huff_buf: Vec::with_capacity(16 * 1024),
        }
    }
}

#[inline]
fn read_u32_le(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

#[inline]
fn hash4(v: u32) -> usize {
    ((v.wrapping_mul(2_654_435_761)) >> (32 - HASH_BITS)) as usize
}

/// Fast 2-slot non-lazy LZ4-style compression writing into `out` (reusing `t0`/`t1`).
fn compress_lz_into(src: &[u8], t0: &mut [u32], t1: &mut [u32], out: &mut Vec<u8>) {
    out.clear();
    if src.len() < 12 {
        encode_literals(out, src);
        return;
    }
    t0.fill(u32::MAX);
    t1.fill(u32::MAX);
    let mut anchor = 0usize;
    let mut pos = 0usize;
    let limit = src.len() - 4;

    while pos <= limit {
        let cur_u32 = read_u32_le(src, pos);
        let h = hash4(cur_u32);
        let c0 = t0[h];
        let c1 = t1[h];
        t1[h] = c0;
        t0[h] = pos as u32;

        let mut best_len = 0usize;
        let mut best_dist = 0usize;
        for cand_u32 in [c0, c1] {
            if cand_u32 == u32::MAX {
                continue;
            }
            let cand = cand_u32 as usize;
            let dist = pos - cand;
            if dist > 0 && dist <= 65_535 && read_u32_le(src, cand) == cur_u32 {
                let mut mlen = MIN_MATCH;
                while pos + mlen < src.len() && src[cand + mlen] == src[pos + mlen] {
                    mlen += 1;
                }
                if mlen > best_len {
                    best_len = mlen;
                    best_dist = dist;
                }
            }
        }

        if best_len >= MIN_MATCH {
            let lit = &src[anchor..pos];
            let lit_nib = lit.len().min(15) as u8;
            let mat_extra = best_len - MIN_MATCH;
            let mat_nib = mat_extra.min(15) as u8;
            out.push((lit_nib << 4) | mat_nib);
            if lit.len() >= 15 {
                write_len_ext(out, lit.len() - 15);
            }
            out.extend_from_slice(lit);
            out.extend_from_slice(&(best_dist as u16).to_le_bytes());
            if mat_extra >= 15 {
                write_len_ext(out, mat_extra - 15);
            }
            pos += best_len;
            anchor = pos;
            continue;
        }
        pos += 1;
    }
    if anchor < src.len() {
        encode_literals(out, &src[anchor..]);
    }
}

/// Convenience wrapper allocating temporary scratch.
pub fn compress_lz(src: &[u8]) -> Vec<u8> {
    let mut s = CodecScratch::new();
    compress_lz_into(src, &mut s.t0, &mut s.t1, &mut s.lz_buf);
    s.lz_buf
}

fn encode_literals(out: &mut Vec<u8>, lit: &[u8]) {
    let lit_nib = lit.len().min(15) as u8;
    out.push(lit_nib << 4);
    if lit.len() >= 15 {
        write_len_ext(out, lit.len() - 15);
    }
    out.extend_from_slice(lit);
}

fn write_len_ext(out: &mut Vec<u8>, mut extra: usize) {
    while extra >= 255 {
        out.push(255);
        extra -= 255;
    }
    out.push(extra as u8);
}

fn read_len_ext(src: &[u8], pos: &mut usize) -> Option<usize> {
    let mut total = 0usize;
    loop {
        let &b = src.get(*pos)?;
        *pos += 1;
        total = total.checked_add(b as usize)?;
        if b != 255 {
            return Some(total);
        }
    }
}

/// Decompresses a block produced by [`compress_lz`], rejecting corrupt input or
/// output exceeding `max_out`.
pub fn decompress_lz(src: &[u8], expected_len: usize, max_out: usize) -> Option<Vec<u8>> {
    if expected_len > max_out {
        return None;
    }
    let mut out = Vec::with_capacity(expected_len);
    let mut pos = 0usize;
    while pos < src.len() {
        let tag = src[pos];
        pos += 1;
        let mut lit_len = (tag >> 4) as usize;
        if lit_len == 15 {
            lit_len = lit_len.checked_add(read_len_ext(src, &mut pos)?)?;
        }
        let lit_end = pos.checked_add(lit_len)?;
        let lit = src.get(pos..lit_end)?;
        if out.len().checked_add(lit_len)? > max_out {
            return None;
        }
        out.extend_from_slice(lit);
        pos = lit_end;
        if pos >= src.len() {
            break;
        }
        let off_end = pos.checked_add(2)?;
        let ob = src.get(pos..off_end)?;
        pos = off_end;
        let dist = u16::from_le_bytes([ob[0], ob[1]]) as usize;
        if dist == 0 || dist > out.len() {
            return None;
        }
        let mut match_len = ((tag & 0x0F) as usize) + MIN_MATCH;
        if (tag & 0x0F) == 15 {
            match_len = match_len.checked_add(read_len_ext(src, &mut pos)?)?;
        }
        if out.len().checked_add(match_len)? > max_out {
            return None;
        }
        let start = out.len() - dist;
        if dist >= match_len {
            let cur_len = out.len();
            out.reserve(match_len);
            out.extend_from_within(start..start + match_len);
            debug_assert_eq!(out.len(), cur_len + match_len);
        } else {
            for _ in 0..match_len {
                let b = out[out.len() - dist];
                out.push(b);
            }
        }
    }
    (out.len() == expected_len).then_some(out)
}

/// Computes length-limited canonical Huffman code lengths (`<= MAX_CODE_BITS`).
fn build_code_lengths(freqs: &[u32; 256]) -> [u8; 256] {
    let mut lengths = [0u8; 256];
    let mut active: Vec<(u32, u8)> = freqs
        .iter()
        .enumerate()
        .filter_map(|(sym, &f)| (f > 0).then_some((f, sym as u8)))
        .collect();
    if active.is_empty() {
        return lengths;
    }
    if active.len() == 1 {
        lengths[active[0].1 as usize] = 1;
        return lengths;
    }

    use std::cmp::Reverse;
    use std::collections::BinaryHeap;
    #[derive(Clone, Copy)]
    struct Node {
        sym: Option<u8>,
        left: u16,
        right: u16,
    }
    let mut nodes: Vec<Node> = Vec::with_capacity(active.len() * 2);
    let mut heap: BinaryHeap<Reverse<(u64, u16)>> = BinaryHeap::with_capacity(active.len());
    for &(f, s) in &active {
        let id = nodes.len() as u16;
        nodes.push(Node { sym: Some(s), left: u16::MAX, right: u16::MAX });
        heap.push(Reverse((f as u64, id)));
    }
    while heap.len() > 1 {
        let Reverse((f1, id1)) = heap.pop().unwrap();
        let Reverse((f2, id2)) = heap.pop().unwrap();
        let id = nodes.len() as u16;
        nodes.push(Node { sym: None, left: id1, right: id2 });
        heap.push(Reverse((f1 + f2, id)));
    }
    let root = heap.pop().unwrap().0.1;
    let mut stack = vec![(root, 0u8)];
    while let Some((id, depth)) = stack.pop() {
        let n = nodes[id as usize];
        if let Some(s) = n.sym {
            lengths[s as usize] = depth.max(1);
        } else {
            stack.push((n.left, depth + 1));
            stack.push((n.right, depth + 1));
        }
    }

    let mut needs_clamp = false;
    for &l in &lengths {
        if l as usize > MAX_CODE_BITS {
            needs_clamp = true;
            break;
        }
    }
    if needs_clamp {
        active.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let max_sum = 1u32 << MAX_CODE_BITS;
        let mut kraft = 0u32;
        for &(_, s) in &active {
            let l = lengths[s as usize].min(MAX_CODE_BITS as u8);
            lengths[s as usize] = l;
            kraft += 1u32 << (MAX_CODE_BITS - l as usize);
        }
        while kraft > max_sum {
            let mut changed = false;
            for &(_, s) in active.iter().rev() {
                let l = lengths[s as usize] as usize;
                if l < MAX_CODE_BITS {
                    lengths[s as usize] = (l + 1) as u8;
                    kraft -= 1u32 << (MAX_CODE_BITS - l - 1);
                    changed = true;
                    if kraft <= max_sum {
                        break;
                    }
                }
            }
            if !changed {
                break;
            }
        }
    }
    lengths
}

fn canonical_codes(lengths: &[u8; 256]) -> ([u16; 256], [u8; 256]) {
    let mut bl_count = [0u32; MAX_CODE_BITS + 1];
    for &l in lengths {
        if l > 0 && (l as usize) <= MAX_CODE_BITS {
            bl_count[l as usize] += 1;
        }
    }
    let mut next_code = [0u16; MAX_CODE_BITS + 1];
    let mut code = 0u32;
    for bits in 1..=MAX_CODE_BITS {
        code = (code + bl_count[bits - 1]) << 1;
        next_code[bits] = code as u16;
    }
    let mut codes = [0u16; 256];
    for sym in 0..256 {
        let len = lengths[sym] as usize;
        if len > 0 && len <= MAX_CODE_BITS {
            let c = next_code[len];
            next_code[len] += 1;
            codes[sym] = reverse_bits(c, len as u8);
        }
    }
    (codes, *lengths)
}

#[inline]
fn reverse_bits(mut code: u16, len: u8) -> u16 {
    let mut out = 0u16;
    for _ in 0..len {
        out = (out << 1) | (code & 1);
        code >>= 1;
    }
    out
}

fn compress_huff_into(src: &[u8], out: &mut Vec<u8>) -> bool {
    out.clear();
    if src.is_empty() {
        return false;
    }
    let mut freqs = [0u32; 256];
    for &b in src {
        freqs[b as usize] += 1;
    }
    let lengths = build_code_lengths(&freqs);
    let (codes, lens) = canonical_codes(&lengths);
    let active_count = (0..256).filter(|&s| lens[s] > 0).count();

    if active_count <= 128 {
        out.push((active_count - 1) as u8);
        for s in 0..256 {
            if lens[s] > 0 {
                out.push(s as u8);
                out.push(lens[s]);
            }
        }
    } else {
        out.push(0x80);
        for i in 0..128 {
            let lo = lens[i * 2] & 0x0F;
            let hi = lens[i * 2 + 1] & 0x0F;
            out.push(lo | (hi << 4));
        }
    }

    let mut acc = 0u64;
    let mut nbits = 0u32;
    for &b in src {
        let sym = b as usize;
        let len = lens[sym] as u32;
        acc |= (codes[sym] as u64) << nbits;
        nbits += len;
        while nbits >= 8 {
            out.push((acc & 0xFF) as u8);
            acc >>= 8;
            nbits -= 8;
        }
    }
    if nbits > 0 {
        out.push((acc & 0xFF) as u8);
    }
    out.len() < src.len()
}

pub fn compress_huff(src: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(src.len() + 130);
    compress_huff_into(src, &mut out).then_some(out)
}

pub fn decompress_huff(src: &[u8], expected_len: usize, max_out: usize) -> Option<Vec<u8>> {
    let mut lut = vec![0u16; LUT_SIZE];
    let lut_arr: &mut [u16; LUT_SIZE] = lut.as_mut_slice().try_into().ok()?;
    decompress_huff_with_lut(src, expected_len, max_out, lut_arr)
}

/// Same as [`decompress_huff`], reusing a caller-owned `4096`-entry lookup table across blocks.
pub fn decompress_huff_with_lut(
    src: &[u8],
    expected_len: usize,
    max_out: usize,
    lut: &mut [u16; LUT_SIZE],
) -> Option<Vec<u8>> {
    if expected_len > max_out || src.is_empty() {
        return None;
    }
    if expected_len == 0 {
        return Some(Vec::new());
    }
    let mut pos = 0usize;
    let tag = *src.get(pos)?;
    pos += 1;
    let mut lengths = [0u8; 256];
    if tag > 0x80 {
        return None;
    }
    if tag == 0x80 {
        let tbl = src.get(pos..pos + 128)?;
        pos += 128;
        for i in 0..128 {
            let lo = tbl[i] & 0x0F;
            let hi = tbl[i] >> 4;
            if lo as usize > MAX_CODE_BITS || hi as usize > MAX_CODE_BITS {
                return None;
            }
            lengths[i * 2] = lo;
            lengths[i * 2 + 1] = hi;
        }
    } else {
        let count = (tag as usize) + 1;
        let tbl = src.get(pos..pos + count * 2)?;
        pos += count * 2;
        for i in 0..count {
            let s = tbl[i * 2] as usize;
            let l = tbl[i * 2 + 1];
            if l == 0 || l as usize > MAX_CODE_BITS {
                return None;
            }
            lengths[s] = l;
        }
    }

    let (codes, lens) = canonical_codes(&lengths);
    lut.fill(0);
    let mut kraft = 0u32;
    for sym in 0..256 {
        let l = lens[sym] as usize;
        if l == 0 {
            continue;
        }
        kraft += 1u32 << (MAX_CODE_BITS - l);
        if kraft > LUT_SIZE as u32 {
            return None;
        }
        let step = 1usize << l;
        let entry = ((l as u16) << 8) | (sym as u16);
        let mut idx = codes[sym] as usize;
        while idx < LUT_SIZE {
            lut[idx] = entry;
            idx += step;
        }
    }
    if kraft == 0 {
        return None;
    }

    let mut out = Vec::with_capacity(expected_len);
    let data = &src[pos..];
    let mut bi = 0usize;
    let mut acc = 0u64;
    let mut nbits = 0u32;
    let mask = (LUT_SIZE - 1) as u64;

    while out.len() < expected_len {
        if nbits < 32 && bi + 4 <= data.len() {
            let word = u32::from_le_bytes([data[bi], data[bi + 1], data[bi + 2], data[bi + 3]]);
            acc |= (word as u64) << nbits;
            bi += 4;
            nbits += 32;
        } else {
            while nbits < MAX_CODE_BITS as u32 && bi < data.len() {
                acc |= (data[bi] as u64) << nbits;
                bi += 1;
                nbits += 8;
            }
        }
        let entry = lut[(acc & mask) as usize];
        let clen = (entry >> 8) as u32;
        if clen == 0 || clen > nbits {
            return None;
        }
        out.push((entry & 0xFF) as u8);
        acc >>= clen;
        nbits -= clen;
    }
    Some(out)
}

/// Fast zero-scratch-alloc block compression (`raw`, `LZ`, `Huff`, or `LZ+Huff`)
/// appending `[raw_len: u32, comp_len: u32, mode: u8, payload...]` directly into `dst`.
pub fn encode_best_framed(src: &[u8], scratch: &mut CodecScratch, dst: &mut Vec<u8>) {
    compress_lz_into(src, &mut scratch.t0, &mut scratch.t1, &mut scratch.lz_buf);
    let raw_len = src.len() as u32;
    if scratch.lz_buf.len() < src.len() {
        let lz_len = scratch.lz_buf.len();
        let h_ok = compress_huff_into(&scratch.lz_buf, &mut scratch.huff_buf);
        if h_ok && scratch.huff_buf.len() + 4 < lz_len {
            let comp_len = (1 + 4 + scratch.huff_buf.len()) as u32;
            dst.extend_from_slice(&raw_len.to_le_bytes());
            dst.extend_from_slice(&comp_len.to_le_bytes());
            dst.push(BLOCK_MODE_LZ_HUFF);
            dst.extend_from_slice(&(lz_len as u32).to_le_bytes());
            dst.extend_from_slice(&scratch.huff_buf);
        } else {
            let comp_len = (1 + lz_len) as u32;
            dst.extend_from_slice(&raw_len.to_le_bytes());
            dst.extend_from_slice(&comp_len.to_le_bytes());
            dst.push(BLOCK_MODE_LZ);
            dst.extend_from_slice(&scratch.lz_buf);
        }
        return;
    }
    if compress_huff_into(src, &mut scratch.huff_buf) && scratch.huff_buf.len() < src.len() {
        let comp_len = (1 + scratch.huff_buf.len()) as u32;
        dst.extend_from_slice(&raw_len.to_le_bytes());
        dst.extend_from_slice(&comp_len.to_le_bytes());
        dst.push(BLOCK_MODE_HUFF);
        dst.extend_from_slice(&scratch.huff_buf);
        return;
    }
    let comp_len = (1 + src.len()) as u32;
    dst.extend_from_slice(&raw_len.to_le_bytes());
    dst.extend_from_slice(&comp_len.to_le_bytes());
    dst.push(BLOCK_MODE_RAW);
    dst.extend_from_slice(src);
}

/// Fast Huffman-or-raw framing for skewed varint streams (skips wasted LZ passes).
pub fn encode_huff_framed(src: &[u8], scratch: &mut CodecScratch, dst: &mut Vec<u8>) {
    let raw_len = src.len() as u32;
    if compress_huff_into(src, &mut scratch.huff_buf) && scratch.huff_buf.len() < src.len() {
        let comp_len = (1 + scratch.huff_buf.len()) as u32;
        dst.extend_from_slice(&raw_len.to_le_bytes());
        dst.extend_from_slice(&comp_len.to_le_bytes());
        dst.push(BLOCK_MODE_HUFF);
        dst.extend_from_slice(&scratch.huff_buf);
    } else {
        let comp_len = (1 + src.len()) as u32;
        dst.extend_from_slice(&raw_len.to_le_bytes());
        dst.extend_from_slice(&comp_len.to_le_bytes());
        dst.push(BLOCK_MODE_RAW);
        dst.extend_from_slice(src);
    }
}

/// Convenience returning a mode-prefixed buffer.
pub fn compress_best(src: &[u8]) -> Vec<u8> {
    let mut s = CodecScratch::new();
    let mut framed = Vec::with_capacity(src.len() + 16);
    encode_best_framed(src, &mut s, &mut framed);
    framed.drain(..8);
    framed
}

/// Decompresses any block produced by [`compress_best`], enforcing `max_out`.
pub fn decompress_best(src: &[u8], expected_len: usize, max_out: usize) -> Option<Vec<u8>> {
    let mut lut = vec![0u16; LUT_SIZE];
    let lut_arr: &mut [u16; LUT_SIZE] = lut.as_mut_slice().try_into().ok()?;
    decompress_best_with_lut(src, expected_len, max_out, lut_arr)
}

/// Same as [`decompress_best`], reusing a caller-owned `4096`-entry Huffman LUT.
pub fn decompress_best_with_lut(
    src: &[u8],
    expected_len: usize,
    max_out: usize,
    lut: &mut [u16; LUT_SIZE],
) -> Option<Vec<u8>> {
    if expected_len > max_out {
        return None;
    }
    let (&mode, rest) = src.split_first()?;
    match mode {
        BLOCK_MODE_RAW => (rest.len() == expected_len).then(|| rest.to_vec()),
        BLOCK_MODE_LZ => decompress_lz(rest, expected_len, max_out),
        BLOCK_MODE_HUFF => decompress_huff_with_lut(rest, expected_len, max_out, lut),
        BLOCK_MODE_LZ_HUFF => {
            if rest.len() < 4 {
                return None;
            }
            let lz_len = u32::from_le_bytes([rest[0], rest[1], rest[2], rest[3]]) as usize;
            let lz_bytes = decompress_huff_with_lut(
                &rest[4..],
                lz_len,
                max_out.saturating_add(4096),
                lut,
            )?;
            decompress_lz(&lz_bytes, expected_len, max_out)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codec_roundtrip_all_modes() {
        let sample = b"operating systems note: mutual exclusion and semaphore prevent deadlock scheduling. \
            operating systems note: mutual exclusion and semaphore prevent deadlock scheduling. \
            Turkish: dosya arama hizi guncelleme, Deutsch: Dateisuche Uebersicht, Spanish: busqueda rapida."
            .repeat(20);
        let lz = compress_lz(&sample);
        assert_eq!(decompress_lz(&lz, sample.len(), 1 << 20).as_deref(), Some(&sample[..]));
        let h = compress_huff(&sample).expect("huff compresses repetitive text");
        assert_eq!(decompress_huff(&h, sample.len(), 1 << 20).as_deref(), Some(&sample[..]));
        let best = compress_best(&sample);
        assert!(best.len() <= lz.len() + 1, "compress_best ({}) should never bloat past LZ+tag ({})", best.len(), lz.len() + 1);
        assert_eq!(decompress_best(&best, sample.len(), 1 << 20).as_deref(), Some(&sample[..]));
        let mut varied = Vec::new();
        for i in 0..80 {
            varied.extend_from_slice(
                format!("doc_{i}: architecture timeline sync archive verification easyfiles workspace folder transfer checksum snapshot manifest recovery. ").as_bytes()
            );
        }
        let vlz = compress_lz(&varied);
        let vbest = compress_best(&varied);
        assert!(vbest.len() < vlz.len(), "LZ+Huff ({}) should beat LZ alone ({}) on varied text", vbest.len(), vlz.len());
        assert_eq!(decompress_best(&vbest, varied.len(), 1 << 20).as_deref(), Some(&varied[..]));
    }
}

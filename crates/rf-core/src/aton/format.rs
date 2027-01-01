//! ATON v0 binary format definitions, varint/delta codecs, CRC32 and checked reader helpers.
//!
//! All multi-byte integers are little-endian and hardware-independent (AT-09).
//! Every offset and length is checked before allocation so truncated, oversized
//! or corrupted segment files return [`AtonError::Corrupt`] without panicking.

use std::fmt;
use std::io;

pub const ATON_MAGIC: &[u8; 4] = b"ATON";
pub const ATON_FORMAT_VERSION: u32 = 5;
pub const ATON_ANALYZER_VERSION: u32 = 1;
pub const RESTART_INTERVAL: usize = 32;
pub const STORE_CODEC_RAW: u32 = 0;
pub const STORE_CODEC_LZ: u32 = 1;
pub const STORE_CODEC_LZ_HUFF: u32 = 2;

#[derive(Debug)]
pub enum AtonError {
    Io(io::Error),
    Corrupt(String),
    UnsupportedVersion(u32),
}

impl fmt::Display for AtonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "ATON I/O error: {e}"),
            Self::Corrupt(msg) => write!(f, "ATON corrupt index: {msg}"),
            Self::UnsupportedVersion(v) => write!(f, "ATON unsupported format version: {v}"),
        }
    }
}

impl std::error::Error for AtonError {}

impl From<io::Error> for AtonError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

/// Precomputed IEEE CRC32 slice-by-4 lookup tables (4 KiB const, zero runtime init, pure Rust).
const CRC32_SLICE4: [[u32; 256]; 4] = {
    let mut tables = [[0u32; 256]; 4];
    let mut i = 0;
    while i < 256 {
        let mut crc = i as u32;
        let mut j = 0;
        while j < 8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            j += 1;
        }
        tables[0][i] = crc;
        i += 1;
    }
    let mut t = 1;
    while t < 4 {
        let mut i = 0;
        while i < 256 {
            let prev = tables[t - 1][i];
            tables[t][i] = (prev >> 8) ^ tables[0][(prev & 0xFF) as usize];
            i += 1;
        }
        t += 1;
    }
    tables
};

#[inline]
fn crc32_update_raw(mut crc: u32, bytes: &[u8]) -> u32 {
    let mut chunks = bytes.chunks_exact(4);
    for c in &mut chunks {
        let word = u32::from_le_bytes([c[0], c[1], c[2], c[3]]) ^ crc;
        crc = CRC32_SLICE4[3][(word & 0xFF) as usize]
            ^ CRC32_SLICE4[2][((word >> 8) & 0xFF) as usize]
            ^ CRC32_SLICE4[1][((word >> 16) & 0xFF) as usize]
            ^ CRC32_SLICE4[0][((word >> 24) & 0xFF) as usize];
    }
    for &b in chunks.remainder() {
        crc = (crc >> 8) ^ CRC32_SLICE4[0][((crc ^ b as u32) & 0xFF) as usize];
    }
    crc
}

/// Fast slice-by-4 IEEE CRC32 (pure Rust, zero unsafe, ~3.5x faster than byte-by-byte).
pub fn crc32(bytes: &[u8]) -> u32 {
    !crc32_update_raw(0xFFFF_FFFFu32, bytes)
}

/// Incremental IEEE CRC32 accumulator for sequential segment writes without full-file buffers.
pub struct Crc32Hasher {
    state: u32,
}

impl Default for Crc32Hasher {
    fn default() -> Self {
        Self::new()
    }
}

impl Crc32Hasher {
    #[inline]
    pub fn new() -> Self {
        Self { state: 0xFFFF_FFFF }
    }

    #[inline]
    pub fn update(&mut self, bytes: &[u8]) {
        self.state = crc32_update_raw(self.state, bytes);
    }

    #[inline]
    pub fn finalize(self) -> u32 {
        !self.state
    }
}

#[inline]
pub fn write_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

#[inline]
pub fn write_u64(out: &mut Vec<u8>, v: u64) {
    out.extend_from_slice(&v.to_le_bytes());
}

#[inline]
pub fn write_varint_u32(out: &mut Vec<u8>, mut v: u32) {
    loop {
        let mut b = (v & 0x7F) as u8;
        v >>= 7;
        if v != 0 {
            b |= 0x80;
        }
        out.push(b);
        if v == 0 {
            break;
        }
    }
}

#[inline]
pub fn write_varint_u64(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let mut b = (v & 0x7F) as u8;
        v >>= 7;
        if v != 0 {
            b |= 0x80;
        }
        out.push(b);
        if v == 0 {
            break;
        }
    }
}

pub struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    #[inline]
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    #[inline]
    pub fn pos(&self) -> usize {
        self.pos
    }

    #[inline]
    pub fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }

    #[inline]
    pub fn read_slice(&mut self, len: usize) -> Result<&'a [u8], AtonError> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| AtonError::Corrupt("offset overflow".into()))?;
        let slice = self
            .bytes
            .get(self.pos..end)
            .ok_or_else(|| AtonError::Corrupt("unexpected EOF".into()))?;
        self.pos = end;
        Ok(slice)
    }

    #[inline]
    pub fn read_u32(&mut self) -> Result<u32, AtonError> {
        let s = self.read_slice(4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    #[inline]
    pub fn read_u64(&mut self) -> Result<u64, AtonError> {
        let s = self.read_slice(8)?;
        Ok(u64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]))
    }

    #[inline]
    pub fn read_varint_u32(&mut self) -> Result<u32, AtonError> {
        let mut out = 0u32;
        let mut shift = 0u32;
        for _ in 0..5 {
            let b = self.read_slice(1)?[0];
            out |= ((b & 0x7F) as u32) << shift;
            if (b & 0x80) == 0 {
                return Ok(out);
            }
            shift += 7;
        }
        Err(AtonError::Corrupt("varint u32 overflow".into()))
    }

    #[inline]
    pub fn read_varint_u64(&mut self) -> Result<u64, AtonError> {
        let mut out = 0u64;
        let mut shift = 0u32;
        for _ in 0..10 {
            let b = self.read_slice(1)?[0];
            out |= ((b & 0x7F) as u64) << shift;
            if (b & 0x80) == 0 {
                return Ok(out);
            }
            shift += 7;
        }
        Err(AtonError::Corrupt("varint u64 overflow".into()))
    }
}

/// Fixed 64-byte header at the start of every immutable `.aton` segment.
///
/// Layout:
/// - `[0..4]`   magic `"ATON"`
/// - `[4..8]`   format version (`u32`)
/// - `[8..12]`  analyzer version (`u32`)
/// - `[12..16]` `doc_count` (`u32`)
/// - `[16..20]` `term_count` (`u32`)
/// - `[20..24]` `restarts_off` (`u32`)
/// - `[24..28]` `terms_off` (`u32`)
/// - `[28..32]` `postings_off` (`u32`)
/// - `[32..36]` `positions_off` (`u32`)
/// - `[36..40]` `docs_off` (`u32`)
/// - `[40..44]` `store_off` (`u32`)
/// - `[44..52]` `total_doc_len` (`u64`)
/// - `[52..56]` reserved (`u32 = 0`)
/// - `[56..60]` `payload_len` (`u32`, total file length minus 4-byte footer)
/// - `[60..64]` header CRC32 (`u32`, over `[0..60]`)
/// Trailing 4 bytes: full file CRC32 over `[0..len-4]`.
pub const HEADER_SIZE: usize = 64;

#[derive(Debug, Clone, Copy)]
pub struct SegmentHeader {
    pub version: u32,
    pub analyzer_version: u32,
    pub doc_count: u32,
    pub term_count: u32,
    pub restarts_off: u32,
    pub terms_off: u32,
    pub postings_off: u32,
    pub positions_off: u32,
    pub docs_off: u32,
    pub store_off: u32,
    pub total_doc_len: u64,
    pub store_codec: u32,
    pub payload_len: u32,
}

impl SegmentHeader {
    pub fn encode(&self) -> [u8; HEADER_SIZE] {
        let mut buf = Vec::with_capacity(HEADER_SIZE);
        buf.extend_from_slice(ATON_MAGIC);
        write_u32(&mut buf, self.version);
        write_u32(&mut buf, self.analyzer_version);
        write_u32(&mut buf, self.doc_count);
        write_u32(&mut buf, self.term_count);
        write_u32(&mut buf, self.restarts_off);
        write_u32(&mut buf, self.terms_off);
        write_u32(&mut buf, self.postings_off);
        write_u32(&mut buf, self.positions_off);
        write_u32(&mut buf, self.docs_off);
        write_u32(&mut buf, self.store_off);
        write_u64(&mut buf, self.total_doc_len);
        write_u32(&mut buf, self.store_codec);
        write_u32(&mut buf, self.payload_len);
        let hcrc = crc32(&buf[..60]);
        write_u32(&mut buf, hcrc);
        buf.try_into().expect("header is exactly 64 bytes")
    }

    pub fn decode_and_verify(bytes: &[u8], verify_full_crc: bool) -> Result<Self, AtonError> {
        if bytes.len() < HEADER_SIZE + 4 {
            return Err(AtonError::Corrupt("segment too small".into()));
        }
        if &bytes[0..4] != ATON_MAGIC {
            return Err(AtonError::Corrupt("invalid ATON magic".into()));
        }
        let mut cur = Cursor::new(&bytes[4..HEADER_SIZE]);
        let version = cur.read_u32()?;
        if version != ATON_FORMAT_VERSION {
            return Err(AtonError::UnsupportedVersion(version));
        }
        let analyzer_version = cur.read_u32()?;
        if analyzer_version != ATON_ANALYZER_VERSION {
            return Err(AtonError::Corrupt("analyzer version mismatch".into()));
        }
        let doc_count = cur.read_u32()?;
        let term_count = cur.read_u32()?;
        let restarts_off = cur.read_u32()?;
        let terms_off = cur.read_u32()?;
        let postings_off = cur.read_u32()?;
        let positions_off = cur.read_u32()?;
        let docs_off = cur.read_u32()?;
        let store_off = cur.read_u32()?;
        let total_doc_len = cur.read_u64()?;
        let store_codec = cur.read_u32()?;
        if store_codec != STORE_CODEC_RAW && store_codec != STORE_CODEC_LZ && store_codec != STORE_CODEC_LZ_HUFF {
            return Err(AtonError::Corrupt("unknown store codec".into()));
        }
        let payload_len = cur.read_u32()?;
        let stored_hcrc = cur.read_u32()?;
        if crc32(&bytes[..60]) != stored_hcrc {
            return Err(AtonError::Corrupt("header CRC mismatch".into()));
        }
        let end = bytes.len() - 4;
        if payload_len as usize != end {
            return Err(AtonError::Corrupt("segment length mismatch".into()));
        }
        if verify_full_crc {
            let stored_fcrc = u32::from_le_bytes([bytes[end], bytes[end + 1], bytes[end + 2], bytes[end + 3]]);
            if crc32(&bytes[..end]) != stored_fcrc {
                return Err(AtonError::Corrupt("segment payload CRC mismatch".into()));
            }
        }
        // Verify monotonic section offsets inside payload bounds.
        let offs = [
            HEADER_SIZE,
            restarts_off as usize,
            terms_off as usize,
            postings_off as usize,
            positions_off as usize,
            docs_off as usize,
            store_off as usize,
            end,
        ];
        for w in offs.windows(2) {
            if w[0] > w[1] {
                return Err(AtonError::Corrupt("non-monotonic section offsets".into()));
            }
        }
        Ok(Self {
            version,
            analyzer_version,
            doc_count,
            term_count,
            restarts_off,
            terms_off,
            postings_off,
            positions_off,
            docs_off,
            store_off,
            total_doc_len,
            store_codec,
            payload_len,
        })
    }
}

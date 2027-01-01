//! Immutable ATON v3 segment writer & reader:
//! - Front-coded term dictionary (`RESTART_INTERVAL = 16`) with delta `posting_off` &
//!   delta `pos_base_off` and varint `df`.
//! - Lean postings stream: `(doc_delta << 1) | (tf != 1)` + optional `tf` varint;
//!   zero per-posting `pos_off_delta` bytes on disk.
//! - Chunked LZ+Huffman compressed `positions` stream (`POS_CHUNK_RAW = 4096`).
//! - Compact 8-byte `DocMeta` rows with header constants for sequential `doc_id`,
//!   uniform `root_idx`, and uniform `generation` + lossless sparse overflow table.
//! - Block-compressed doc store (`STORE_BLOCK_DOCS = 64`) using `compress_best`
//!   (4-slot lazy LZ + canonical Huffman).
//! - Galloping cursor conjunction & phrase verification, deferred `doc_meta` reads,
//!   and per-query block decompression cache.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};
use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use super::analyzer::{QueryClause, analyze_document_cb};
use super::codec::{
    CodecScratch, HUFF_LUT_SIZE, decompress_best_with_lut, encode_best_framed, encode_huff_framed,
};
use super::format::{
    ATON_ANALYZER_VERSION, ATON_FORMAT_VERSION, AtonError, Crc32Hasher, Cursor, HEADER_SIZE,
    RESTART_INTERVAL, STORE_CODEC_LZ_HUFF, SegmentHeader, crc32, write_u32, write_u64,
    write_varint_u32,
};
use super::mapped::MappedBytes;

/// Borrowed input document avoiding text/path cloning during parallel segment builds.
#[derive(Debug, Clone, Copy)]
pub struct InputDocRef<'a> {
    pub doc_id: u64,
    pub root_idx: u32,
    pub generation: u64,
    pub path: &'a str,
    pub text: &'a str,
}

/// Buffered writer that incrementally updates an IEEE CRC32 checksum as sections stream to disk.
struct CrcBufWriter<W: Write> {
    inner: std::io::BufWriter<W>,
    hasher: Crc32Hasher,
}

impl<W: Write> CrcBufWriter<W> {
    fn new(w: W) -> Self {
        Self {
            inner: std::io::BufWriter::with_capacity(64 * 1024, w),
            hasher: Crc32Hasher::new(),
        }
    }

    fn write_all_crc(&mut self, bytes: &[u8]) -> Result<(), AtonError> {
        self.hasher.update(bytes);
        self.inner.write_all(bytes)?;
        Ok(())
    }

    fn finish(mut self) -> Result<W, AtonError> {
        let fcrc = self.hasher.finalize();
        self.inner.write_all(&fcrc.to_le_bytes())?;
        self.inner.flush()?;
        self.inner
            .into_inner()
            .map_err(|e| AtonError::Io(e.into_error()))
    }
}

/// Streaming chunked Huffman encoder producing byte-for-byte identical output to `encode_chunked`
/// while holding at most ~8 KiB of raw bytes in RAM at a time.
struct StreamingChunkEncoder {
    raw_total: u32,
    pending: Vec<u8>,
    offs: Vec<u32>,
    data: Vec<u8>,
}

impl StreamingChunkEncoder {
    fn new(cap_hint: usize) -> Self {
        Self {
            raw_total: 0,
            pending: Vec::with_capacity(POS_CHUNK_RAW * 2),
            offs: Vec::with_capacity((cap_hint / POS_CHUNK_RAW).max(1)),
            data: Vec::with_capacity((cap_hint / 2).max(64)),
        }
    }

    #[inline]
    fn push_varint_u32(&mut self, v: u32, scratch: &mut CodecScratch) {
        let mut tmp = [0u8; 5];
        let mut n = 0usize;
        let mut val = v;
        loop {
            let mut b = (val & 0x7F) as u8;
            val >>= 7;
            if val != 0 {
                b |= 0x80;
            }
            tmp[n] = b;
            n += 1;
            if val == 0 {
                break;
            }
        }
        self.push_bytes(&tmp[..n], scratch);
    }

    #[inline]
    fn push_bytes(&mut self, bytes: &[u8], scratch: &mut CodecScratch) {
        self.raw_total = self.raw_total.saturating_add(bytes.len() as u32);
        self.pending.extend_from_slice(bytes);
        while self.pending.len() >= POS_CHUNK_RAW {
            self.offs.push(self.data.len() as u32);
            encode_huff_framed(&self.pending[..POS_CHUNK_RAW], scratch, &mut self.data);
            self.pending.drain(..POS_CHUNK_RAW);
        }
    }

    fn finish(mut self, scratch: &mut CodecScratch) -> Vec<u8> {
        if !self.pending.is_empty() {
            self.offs.push(self.data.len() as u32);
            encode_huff_framed(&self.pending, scratch, &mut self.data);
            self.pending.clear();
        }
        let mut out = Vec::with_capacity(8 + self.offs.len() * 4 + self.data.len());
        write_u32(&mut out, self.raw_total);
        write_u32(&mut out, self.offs.len() as u32);
        for off in self.offs {
            write_u32(&mut out, off);
        }
        out.extend_from_slice(&self.data);
        out
    }
}

/// Encodes compact `DocMeta` header + 6-byte rows + optional side arrays + sparse overflow table.
fn encode_doc_meta_buf(metas: &[DocMeta]) -> Vec<u8> {
    let base_doc_id = metas.first().map_or(0, |m| m.doc_id);
    let base_generation = metas.first().map_or(0, |m| m.generation);
    let single_root_idx = metas.first().map_or(0, |m| m.root_idx);
    let mut seq_doc_id = true;
    let mut uniform_root = true;
    let mut uniform_gen = true;
    for (i, m) in metas.iter().enumerate() {
        if m.doc_id != base_doc_id.wrapping_add(i as u64) {
            seq_doc_id = false;
        }
        if m.root_idx != single_root_idx {
            uniform_root = false;
        }
        if m.generation != base_generation {
            uniform_gen = false;
        }
    }
    let mut flags = 0u32;
    if seq_doc_id {
        flags |= META_FLAG_SEQ_DOC_ID;
    }
    if uniform_root {
        flags |= META_FLAG_UNIFORM_ROOT;
    }
    if uniform_gen {
        flags |= META_FLAG_UNIFORM_GEN;
    }

    let mut docs_rows = Vec::with_capacity(metas.len() * COMPACT_DOC_SIZE);
    let mut overflows: Vec<(u32, u32, u32, u32)> = Vec::new();
    for (i, m) in metas.iter().enumerate() {
        let dl16 = if m.doc_len < u16::MAX as u32 {
            m.doc_len as u16
        } else {
            u16::MAX
        };
        let pl16 = if m.path_len < u16::MAX as u32 {
            m.path_len as u16
        } else {
            u16::MAX
        };
        let tl16 = if m.text_len < u16::MAX as u32 {
            m.text_len as u16
        } else {
            u16::MAX
        };
        if dl16 == u16::MAX || pl16 == u16::MAX || tl16 == u16::MAX {
            overflows.push((i as u32, m.doc_len, m.path_len, m.text_len));
        }
        docs_rows.extend_from_slice(&dl16.to_le_bytes());
        docs_rows.extend_from_slice(&pl16.to_le_bytes());
        docs_rows.extend_from_slice(&tl16.to_le_bytes());
    }

    let mut side_arrays = Vec::new();
    if !seq_doc_id {
        for m in metas {
            write_u64(&mut side_arrays, m.doc_id);
        }
    }
    if !uniform_root {
        for m in metas {
            write_u32(&mut side_arrays, m.root_idx);
        }
    }
    if !uniform_gen {
        for m in metas {
            write_u64(&mut side_arrays, m.generation);
        }
    }

    let overflow_rel_off = (META_HEADER_SIZE + docs_rows.len() + side_arrays.len()) as u32;
    let mut docs_buf =
        Vec::with_capacity(overflow_rel_off as usize + overflows.len() * OVERFLOW_ENTRY_SIZE);
    write_u64(&mut docs_buf, base_doc_id);
    write_u64(&mut docs_buf, base_generation);
    write_u32(&mut docs_buf, single_root_idx);
    write_u32(&mut docs_buf, flags);
    write_u32(&mut docs_buf, overflow_rel_off);
    write_u32(&mut docs_buf, overflows.len() as u32);
    docs_buf.extend_from_slice(&docs_rows);
    docs_buf.extend_from_slice(&side_arrays);
    for (local_d, dl, pl, tl) in overflows {
        write_u32(&mut docs_buf, local_d);
        write_u32(&mut docs_buf, dl);
        write_u32(&mut docs_buf, pl);
        write_u32(&mut docs_buf, tl);
    }
    docs_buf
}

#[allow(clippy::too_many_arguments)]
fn write_segment_sections(
    path: &Path,
    doc_count: u32,
    term_count: u32,
    total_doc_len: u64,
    restarts_buf: &[u8],
    terms_buf: &[u8],
    postings_buf: &[u8],
    positions_buf: &[u8],
    docs_buf: &[u8],
    num_blocks: u32,
    block_offs: &[u32],
    block_data: &[u8],
) -> Result<u64, AtonError> {
    let store_len = 4u32 + (block_offs.len() as u32) * 4 + block_data.len() as u32;
    let restarts_off = HEADER_SIZE as u32;
    let terms_off = restarts_off + restarts_buf.len() as u32;
    let postings_off = terms_off + terms_buf.len() as u32;
    let positions_off = postings_off + postings_buf.len() as u32;
    let docs_off = positions_off + positions_buf.len() as u32;
    let store_off = docs_off + docs_buf.len() as u32;
    let payload_len = store_off + store_len;

    let header = SegmentHeader {
        version: ATON_FORMAT_VERSION,
        analyzer_version: ATON_ANALYZER_VERSION,
        doc_count,
        term_count,
        restarts_off,
        terms_off,
        postings_off,
        positions_off,
        docs_off,
        store_off,
        total_doc_len,
        store_codec: STORE_CODEC_LZ_HUFF,
        payload_len,
    };

    let tmp_path = path.with_extension("aton.tmp");
    let file = std::fs::File::create(&tmp_path)?;
    let mut w = CrcBufWriter::new(file);
    w.write_all_crc(&header.encode())?;
    w.write_all_crc(restarts_buf)?;
    w.write_all_crc(terms_buf)?;
    w.write_all_crc(postings_buf)?;
    w.write_all_crc(positions_buf)?;
    w.write_all_crc(docs_buf)?;
    w.write_all_crc(&num_blocks.to_le_bytes())?;
    for &off in block_offs {
        w.write_all_crc(&off.to_le_bytes())?;
    }
    w.write_all_crc(block_data)?;
    let file = w.finish()?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp_path, path)?;
    Ok(payload_len as u64 + 4)
}

pub const META_HEADER_SIZE: usize = 32;
pub const COMPACT_DOC_SIZE: usize = 6;
pub const OVERFLOW_ENTRY_SIZE: usize = 16;
const META_FLAG_SEQ_DOC_ID: u32 = 1 << 0;
const META_FLAG_UNIFORM_ROOT: u32 = 1 << 1;
const META_FLAG_UNIFORM_GEN: u32 = 1 << 2;

/// Documents grouped into each independently compressed doc-store block.
/// 16 docs (~5 KB raw) cuts per-hit decompression 4x for rare/AND/phrase/code queries
/// (v3.6-v4.0 policy: trade modest disk for faster reads).
pub const STORE_BLOCK_DOCS: usize = 16;
const POS_CHUNK_RAW: usize = 4096;
const MAX_DECOMPRESSED_BLOCK: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct InputDoc {
    pub doc_id: u64,
    pub root_idx: u32,
    pub generation: u64,
    pub path: String,
    pub text: String,
}

#[derive(Debug, Clone, Copy)]
pub struct DocMeta {
    pub doc_id: u64,
    pub root_idx: u32,
    pub generation: u64,
    pub doc_len: u32,
    pub path_len: u32,
    pub text_len: u32,
}

#[inline]
fn common_prefix_len(a: &[u8], b: &[u8]) -> usize {
    let n = a.len().min(b.len());
    let mut i = 0;
    while i < n && a[i] == b[i] {
        i += 1;
    }
    i
}

/// Writes an immutable ATON v5 `.aton` segment atomically from borrowed [`InputDocRef`]s.
/// Uses zero-per-token `String` allocation, flat O(N) counting-sorted postings,
/// streaming chunked positions, and sequential CRC32 buffered disk writes.
pub fn write_segment_ref(path: &Path, docs: &[InputDocRef<'_>]) -> Result<u64, AtonError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let mut dict: HashMap<String, u32> = HashMap::with_capacity((docs.len() * 2).clamp(64, 65_536));
    let mut term_counts: Vec<u32> = Vec::with_capacity((docs.len() * 2).clamp(64, 65_536));
    let mut occs: Vec<(u32, u32, u32)> = Vec::with_capacity(docs.len().saturating_mul(32));
    let mut metas: Vec<DocMeta> = Vec::with_capacity(docs.len());
    let mut total_doc_len: u64 = 0;

    let num_blocks = docs.len().div_ceil(STORE_BLOCK_DOCS);
    let mut block_offs: Vec<u32> = Vec::with_capacity(num_blocks);
    let mut block_data: Vec<u8> = Vec::with_capacity(docs.len() * 96);
    let mut raw_block: Vec<u8> = Vec::with_capacity(32 * 1024);
    let mut term_scratch = String::with_capacity(64);
    let mut scratch = CodecScratch::new();

    for (chunk_idx, chunk) in docs.chunks(STORE_BLOCK_DOCS).enumerate() {
        raw_block.clear();
        let base_id = (chunk_idx * STORE_BLOCK_DOCS) as u32;
        for (i, doc) in chunk.iter().enumerate() {
            let local_u32 = base_id + i as u32;
            let doc_len = analyze_document_cb(doc.text, &mut term_scratch, |term, pos| {
                let tid = if let Some(&id) = dict.get(term) {
                    id
                } else {
                    let id = term_counts.len() as u32;
                    dict.insert(term.to_owned(), id);
                    term_counts.push(0);
                    id
                };
                term_counts[tid as usize] = term_counts[tid as usize].saturating_add(1);
                occs.push((tid, local_u32, pos));
            });
            total_doc_len = total_doc_len.saturating_add(doc_len as u64);

            let pb = doc.path.as_bytes();
            let tb = doc.text.as_bytes();
            raw_block.extend_from_slice(pb);
            raw_block.extend_from_slice(tb);

            metas.push(DocMeta {
                doc_id: doc.doc_id,
                root_idx: doc.root_idx,
                generation: doc.generation,
                doc_len,
                path_len: pb.len() as u32,
                text_len: tb.len() as u32,
            });
        }
        block_offs.push(block_data.len() as u32);
        encode_best_framed(&raw_block, &mut scratch, &mut block_data);
    }

    // O(N) counting sort of `occs` by `term_id` (within each term, `(doc, pos)` is already sorted!).
    let num_terms = term_counts.len();
    let mut term_starts: Vec<usize> = Vec::with_capacity(num_terms + 1);
    let mut cursor = 0usize;
    for &c in &term_counts {
        term_starts.push(cursor);
        cursor += c as usize;
    }
    term_starts.push(cursor);
    let mut write_heads = term_starts[..num_terms].to_vec();
    let mut sorted_occs: Vec<(u32, u32)> = vec![(0, 0); occs.len()];
    for (tid, doc_id, pos) in occs.drain(..) {
        let idx = &mut write_heads[tid as usize];
        sorted_occs[*idx] = (doc_id, pos);
        *idx += 1;
    }
    drop(occs);
    drop(write_heads);
    drop(term_counts);

    // Move unique terms directly out of HashMap (zero String cloning!) and sort lexicographically.
    let mut sorted_terms: Vec<(String, u32)> = dict.into_iter().collect();
    sorted_terms.sort_unstable_by(|a, b| a.0.cmp(&b.0));

    let mut raw_postings: Vec<u8> = Vec::with_capacity(docs.len() * 16);
    let mut pos_enc = StreamingChunkEncoder::new(docs.len() * 24);
    let mut terms_buf: Vec<u8> = Vec::with_capacity(sorted_terms.len() * 12);
    let mut restarts: Vec<u32> = Vec::with_capacity(sorted_terms.len() / RESTART_INTERVAL + 1);

    let mut prev_term: &[u8] = &[];
    let mut prev_posting_off = 0u32;
    let mut prev_pos_base_off = 0u32;
    let mut pos_buf: Vec<u32> = Vec::with_capacity(16);

    for (t_idx, (term, tid)) in sorted_terms.iter().enumerate() {
        let posting_off = raw_postings.len() as u32;
        let pos_base_off = pos_enc.raw_total;
        let start = term_starts[*tid as usize];
        let end = term_starts[*tid as usize + 1];
        let slice = &sorted_occs[start..end];

        let mut df = 0u32;
        let mut prev_doc = 0u32;
        let mut i = 0usize;
        while i < slice.len() {
            let doc_id = slice[i].0;
            pos_buf.clear();
            let mut last_pos = u32::MAX;
            while i < slice.len() && slice[i].0 == doc_id {
                let p = slice[i].1;
                if p != last_pos {
                    pos_buf.push(p);
                    last_pos = p;
                }
                i += 1;
            }
            let delta = doc_id - prev_doc;
            prev_doc = doc_id;
            let tf = pos_buf.len() as u32;
            if tf == 1 {
                write_varint_u32(&mut raw_postings, delta << 1);
            } else {
                write_varint_u32(&mut raw_postings, (delta << 1) | 1);
                write_varint_u32(&mut raw_postings, tf);
            }
            let mut prev_pos = 0u32;
            for &p in &pos_buf {
                pos_enc.push_varint_u32(p - prev_pos, &mut scratch);
                prev_pos = p;
            }
            df += 1;
        }

        let tb = term.as_bytes();
        if t_idx % RESTART_INTERVAL == 0 {
            restarts.push(terms_buf.len() as u32);
            write_varint_u32(&mut terms_buf, tb.len() as u32);
            terms_buf.extend_from_slice(tb);
            write_u32(&mut terms_buf, posting_off);
            write_u32(&mut terms_buf, pos_base_off);
            write_varint_u32(&mut terms_buf, df);
        } else {
            let shared = common_prefix_len(prev_term, tb);
            let suffix = &tb[shared..];
            write_varint_u32(&mut terms_buf, shared as u32);
            write_varint_u32(&mut terms_buf, suffix.len() as u32);
            terms_buf.extend_from_slice(suffix);
            write_varint_u32(&mut terms_buf, posting_off - prev_posting_off);
            write_varint_u32(&mut terms_buf, pos_base_off - prev_pos_base_off);
            write_varint_u32(&mut terms_buf, df);
        }
        prev_term = tb;
        prev_posting_off = posting_off;
        prev_pos_base_off = pos_base_off;
    }

    let term_count = sorted_terms.len() as u32;
    drop(sorted_occs);
    drop(term_starts);
    drop(sorted_terms);

    let positions_buf = pos_enc.finish(&mut scratch);
    let mut restarts_buf: Vec<u8> = Vec::with_capacity(restarts.len() * 4);
    for off in restarts {
        write_u32(&mut restarts_buf, off);
    }
    let docs_buf = encode_doc_meta_buf(&metas);
    drop(metas);

    let written = write_segment_sections(
        path,
        docs.len() as u32,
        term_count,
        total_doc_len,
        &restarts_buf,
        &terms_buf,
        &raw_postings,
        &positions_buf,
        &docs_buf,
        num_blocks as u32,
        &block_offs,
        &block_data,
    )?;

    // Best-effort compact `.paths` sidecar for fast cold `live_map` rebuilds (A33-06).
    let _ = write_paths_sidecar_iter(
        &path.with_extension("paths"),
        docs.len(),
        docs.iter().map(|d| d.path),
        &mut scratch,
    );
    Ok(written)
}

/// Writes an immutable ATON v5 `.aton` segment atomically (`tmp` + `sync_all` + rename).
pub fn write_segment(path: &Path, docs: &[InputDoc]) -> Result<u64, AtonError> {
    let refs: Vec<InputDocRef<'_>> = docs
        .iter()
        .map(|d| InputDocRef {
            doc_id: d.doc_id,
            root_idx: d.root_idx,
            generation: d.generation,
            path: &d.path,
            text: &d.text,
        })
        .collect();
    write_segment_ref(path, &refs)
}

const PATHS_MAGIC: &[u8; 4] = b"ATNP";
const PATHS_CHUNK: usize = 256;

/// Writes a compact front-coded, LZ+Huffman compressed `.paths` sidecar from an iterator of paths.
fn write_paths_sidecar_iter<'a>(
    path: &Path,
    doc_count: usize,
    paths: impl Iterator<Item = &'a str>,
    scratch: &mut CodecScratch,
) -> Result<(), AtonError> {
    let mut buf = Vec::with_capacity(doc_count * 8);
    buf.extend_from_slice(PATHS_MAGIC);
    write_u32(&mut buf, doc_count as u32);
    write_u32(&mut buf, doc_count.div_ceil(PATHS_CHUNK) as u32);
    let mut raw = Vec::with_capacity(8 * 1024);
    let mut prev: Vec<u8> = Vec::with_capacity(128);
    let mut in_chunk = 0usize;
    for p in paths {
        let pb = p.as_bytes();
        let shared = common_prefix_len(&prev, pb);
        write_varint_u32(&mut raw, shared as u32);
        write_varint_u32(&mut raw, (pb.len() - shared) as u32);
        raw.extend_from_slice(&pb[shared..]);
        prev.clear();
        prev.extend_from_slice(pb);
        in_chunk += 1;
        if in_chunk == PATHS_CHUNK {
            encode_best_framed(&raw, scratch, &mut buf);
            raw.clear();
            prev.clear();
            in_chunk = 0;
        }
    }
    if in_chunk > 0 {
        encode_best_framed(&raw, scratch, &mut buf);
    }
    let crc = crc32(&buf);
    write_u32(&mut buf, crc);
    let tmp = path.with_extension("paths.tmp");
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(&buf)?;
    drop(f);
    // Optional CRC32-verified acceleration sidecar: omit fsync to keep streaming fast.
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Attempts to read all `(local_doc, doc_meta, path)` from a sibling `.paths` sidecar.
/// Returns `false` if missing, corrupt, or doc-count mismatched (caller falls back to `.aton`).
pub(crate) fn try_visit_paths_sidecar(
    seg_path: &Path,
    reader: &SegmentReader,
    mut f: impl FnMut(u32, DocMeta, String),
) -> bool {
    let sidecar = seg_path.with_extension("paths");
    let Ok(bytes) = std::fs::read(&sidecar) else {
        return false;
    };
    if bytes.len() < 16 || &bytes[0..4] != PATHS_MAGIC {
        return false;
    }
    let end = bytes.len() - 4;
    let stored_crc = u32::from_le_bytes([bytes[end], bytes[end + 1], bytes[end + 2], bytes[end + 3]]);
    if crc32(&bytes[..end]) != stored_crc {
        return false;
    }
    let mut cur = Cursor::new(&bytes[4..end]);
    let (Ok(doc_count), Ok(num_chunks)) = (cur.read_u32(), cur.read_u32()) else {
        return false;
    };
    if doc_count != reader.header.doc_count {
        return false;
    }
    let mut lut_vec = vec![0u16; HUFF_LUT_SIZE];
    let Some(lut): Option<&mut [u16; HUFF_LUT_SIZE]> = lut_vec.as_mut_slice().try_into().ok() else {
        return false;
    };
    let mut prev: Vec<u8> = Vec::with_capacity(128);
    let mut local_d = 0u32;
    let mut collected: Vec<(u32, DocMeta, String)> = Vec::with_capacity(doc_count as usize);
    for _ in 0..num_chunks {
        let (Ok(raw_len), Ok(comp_len)) = (cur.read_u32(), cur.read_u32()) else {
            return false;
        };
        let Ok(cdata) = cur.read_slice(comp_len as usize) else {
            return false;
        };
        let Some(raw) = decompress_best_with_lut(cdata, raw_len as usize, MAX_DECOMPRESSED_BLOCK, lut) else {
            return false;
        };
        let mut rcur = Cursor::new(&raw);
        prev.clear();
        while rcur.remaining() > 0 {
            let (Ok(shared), Ok(slen)) = (rcur.read_varint_u32(), rcur.read_varint_u32()) else {
                return false;
            };
            if (shared as usize) > prev.len() {
                return false;
            }
            let Ok(suff) = rcur.read_slice(slen as usize) else {
                return false;
            };
            prev.truncate(shared as usize);
            prev.extend_from_slice(suff);
            let Ok(p_str) = std::str::from_utf8(&prev) else {
                return false;
            };
            let Some(m) = reader.doc_meta(local_d) else {
                return false;
            };
            collected.push((local_d, m, p_str.to_string()));
            local_d += 1;
        }
    }
    if local_d != doc_count {
        return false;
    }
    for (d, m, p) in collected {
        f(d, m, p);
    }
    true
}

/// Targeted zero-1M-HashMap lookup against a sibling `.paths` sidecar (A37-03).
/// Matches only exact full paths in `targets` (verifying `PATHS_MAGIC`, full CRC32,
/// `doc_count`, and `root_idx`). Returns `None` if sidecar is missing/corrupt.
pub(crate) fn try_lookup_paths_sidecar(
    seg_path: &Path,
    reader: &SegmentReader,
    root_idx: u32,
    targets: &std::collections::HashSet<&str>,
) -> Option<Vec<(String, u32, u64)>> {
    if targets.is_empty() {
        return Some(Vec::new());
    }
    let sidecar = seg_path.with_extension("paths");
    let bytes = std::fs::read(&sidecar).ok()?;
    if bytes.len() < 16 || &bytes[0..4] != PATHS_MAGIC {
        return None;
    }
    let end = bytes.len() - 4;
    let stored_crc = u32::from_le_bytes([bytes[end], bytes[end + 1], bytes[end + 2], bytes[end + 3]]);
    if crc32(&bytes[..end]) != stored_crc {
        return None;
    }
    let mut cur = Cursor::new(&bytes[4..end]);
    let doc_count = cur.read_u32().ok()?;
    let num_chunks = cur.read_u32().ok()?;
    if doc_count != reader.header.doc_count {
        return None;
    }
    let mut lut_vec = vec![0u16; HUFF_LUT_SIZE];
    let lut: &mut [u16; HUFF_LUT_SIZE] = lut_vec.as_mut_slice().try_into().ok()?;
    let mut prev: Vec<u8> = Vec::with_capacity(128);
    let mut local_d = 0u32;
    let mut found: Vec<(String, u32, u64)> = Vec::new();
    for _ in 0..num_chunks {
        let raw_len = cur.read_u32().ok()?;
        let comp_len = cur.read_u32().ok()?;
        let cdata = cur.read_slice(comp_len as usize).ok()?;
        let raw = decompress_best_with_lut(cdata, raw_len as usize, MAX_DECOMPRESSED_BLOCK, lut)?;
        let mut rcur = Cursor::new(&raw);
        prev.clear();
        while rcur.remaining() > 0 {
            let shared = rcur.read_varint_u32().ok()? as usize;
            let slen = rcur.read_varint_u32().ok()? as usize;
            if shared > prev.len() {
                return None;
            }
            let suff = rcur.read_slice(slen).ok()?;
            prev.truncate(shared);
            prev.extend_from_slice(suff);
            let p_str = std::str::from_utf8(&prev).ok()?;
            if targets.contains(p_str) {
                let m = reader.doc_meta(local_d)?;
                if m.root_idx == root_idx {
                    found.push((p_str.to_string(), local_d, m.generation));
                }
            }
            local_d += 1;
        }
    }
    (local_d == doc_count).then_some(found)
}

#[derive(Debug, Clone, Copy)]
pub struct SegmentHitRef {
    pub local_doc: u32,
    pub doc_id: u64,
    pub root_idx: u32,
    pub score: f32,
}

#[derive(Debug, Clone)]
pub struct SegmentHit {
    pub local_doc: u32,
    pub doc_id: u64,
    pub root_idx: u32,
    pub score: f32,
    pub path: String,
    pub text: String,
}

#[derive(Clone, Copy)]
pub struct TermInfo {
    pub posting_off: u32,
    pub pos_base_off: u32,
    pub df: u32,
}

#[derive(Clone, Copy)]
struct MetaHeader {
    base_doc_id: u64,
    base_generation: u64,
    single_root_idx: u32,
    flags: u32,
    doc_ids_off: usize,
    roots_off: usize,
    gens_off: usize,
    overflow_off: usize,
    overflow_count: usize,
}

/// Cached chunk reader for logical offsets inside `encode_chunked` buffers.
struct ChunkReader<'a> {
    raw_total: usize,
    num_chunks: usize,
    offs_base: usize,
    data_base: usize,
    buf: &'a [u8],
    cached_idx: usize,
    cached_data: Vec<u8>,
}

impl<'a> ChunkReader<'a> {
    fn new(buf: &'a [u8]) -> Option<Self> {
        if buf.len() < 8 {
            return None;
        }
        let raw_total = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
        let num_chunks = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]) as usize;
        let offs_end = 8usize.checked_add(num_chunks.checked_mul(4)?)?;
        if buf.len() < offs_end {
            return None;
        }
        Some(Self {
            raw_total,
            num_chunks,
            offs_base: 8,
            data_base: offs_end,
            buf,
            cached_idx: usize::MAX,
            cached_data: Vec::new(),
        })
    }

    fn load_chunk(&mut self, idx: usize, lut: &mut [u16; HUFF_LUT_SIZE]) -> Option<&[u8]> {
        if idx >= self.num_chunks {
            return None;
        }
        if self.cached_idx != idx {
            let oi = self.offs_base + idx * 4;
            let rel = u32::from_le_bytes([
                self.buf[oi],
                self.buf[oi + 1],
                self.buf[oi + 2],
                self.buf[oi + 3],
            ]) as usize;
            let start = self.data_base.checked_add(rel)?;
            let raw_len =
                u32::from_le_bytes(self.buf.get(start..start + 4)?.try_into().ok()?) as usize;
            let comp_len =
                u32::from_le_bytes(self.buf.get(start + 4..start + 8)?.try_into().ok()?) as usize;
            let cdata = self.buf.get(start + 8..start + 8 + comp_len)?;
            self.cached_data = decompress_best_with_lut(cdata, raw_len, MAX_DECOMPRESSED_BLOCK, lut)?;
            self.cached_idx = idx;
        }
        Some(&self.cached_data)
    }

    #[inline]
    fn read_varint_u32(&mut self, logical_off: &mut usize, lut: &mut [u16; HUFF_LUT_SIZE]) -> Option<u32> {
        let mut out = 0u32;
        let mut shift = 0u32;
        for step in 0..5 {
            if *logical_off >= self.raw_total {
                return None;
            }
            let idx = *logical_off / POS_CHUNK_RAW;
            let in_c = *logical_off % POS_CHUNK_RAW;
            let chunk = self.load_chunk(idx, lut)?;
            let b = *chunk.get(in_c)?;
            *logical_off += 1;
            if step == 0 && (b & 0x80) == 0 {
                return Some(b as u32);
            }
            out |= ((b & 0x7F) as u32) << shift;
            if (b & 0x80) == 0 {
                return Some(out);
            }
            shift += 7;
        }
        None
    }

    /// Fast slice-local skip for `count` varints inside the currently cached chunk.
    #[inline]
    fn skip_varints(&mut self, mut count: u32, logical_off: &mut usize, lut: &mut [u16; HUFF_LUT_SIZE]) -> Option<()> {
        while count > 0 {
            if *logical_off >= self.raw_total {
                return None;
            }
            let idx = *logical_off / POS_CHUNK_RAW;
            let mut in_c = *logical_off % POS_CHUNK_RAW;
            let chunk = self.load_chunk(idx, lut)?;
            let clen = chunk.len();
            while count > 0 && in_c < clen {
                let b = chunk[in_c];
                in_c += 1;
                *logical_off += 1;
                if (b & 0x80) == 0 {
                    count -= 1;
                }
            }
        }
        Some(())
    }

    /// Copies the raw varint bytes of `count` position deltas directly into `out`
    /// without decoding/re-encoding the delta values.
    #[inline]
    fn copy_varints(
        &mut self,
        mut count: u32,
        logical_off: &mut usize,
        lut: &mut [u16; HUFF_LUT_SIZE],
        scratch: &mut CodecScratch,
        out: &mut StreamingChunkEncoder,
    ) -> Option<()> {
        while count > 0 {
            if *logical_off >= self.raw_total {
                return None;
            }
            let idx = *logical_off / POS_CHUNK_RAW;
            let start = *logical_off % POS_CHUNK_RAW;
            let mut in_c = start;
            let chunk = self.load_chunk(idx, lut)?;
            let clen = chunk.len();
            while count > 0 && in_c < clen {
                let b = chunk[in_c];
                in_c += 1;
                *logical_off += 1;
                if (b & 0x80) == 0 {
                    count -= 1;
                }
            }
            out.push_bytes(&chunk[start..in_c], scratch);
        }
        Some(())
    }
}

pub struct SegmentReader {
    bytes: MappedBytes,
    pub header: SegmentHeader,
    meta: MetaHeader,
}

impl SegmentReader {
    fn parse_meta_header(bytes: &[u8], header: &SegmentHeader) -> Result<MetaHeader, AtonError> {
        let start = header.docs_off as usize;
        let end = header.store_off as usize;
        if end < start + META_HEADER_SIZE {
            return Err(AtonError::Corrupt("doc metadata header truncated".into()));
        }
        let s = &bytes[start..start + META_HEADER_SIZE];
        let base_doc_id = u64::from_le_bytes(s[0..8].try_into().unwrap());
        let base_generation = u64::from_le_bytes(s[8..16].try_into().unwrap());
        let single_root_idx = u32::from_le_bytes(s[16..20].try_into().unwrap());
        let flags = u32::from_le_bytes(s[20..24].try_into().unwrap());
        let overflow_rel_off = u32::from_le_bytes(s[24..28].try_into().unwrap()) as usize;
        let overflow_count = u32::from_le_bytes(s[28..32].try_into().unwrap()) as usize;

        let n = header.doc_count as usize;
        let rows_bytes = n
            .checked_mul(COMPACT_DOC_SIZE)
            .ok_or_else(|| AtonError::Corrupt("doc_count overflow".into()))?;
        let mut cursor = start
            .checked_add(META_HEADER_SIZE)
            .and_then(|v| v.checked_add(rows_bytes))
            .ok_or_else(|| AtonError::Corrupt("docs offset overflow".into()))?;

        let doc_ids_off = cursor;
        if (flags & META_FLAG_SEQ_DOC_ID) == 0 {
            cursor = cursor
                .checked_add(n.checked_mul(8).ok_or_else(|| AtonError::Corrupt("overflow".into()))?)
                .ok_or_else(|| AtonError::Corrupt("overflow".into()))?;
        }
        let roots_off = cursor;
        if (flags & META_FLAG_UNIFORM_ROOT) == 0 {
            cursor = cursor
                .checked_add(n.checked_mul(4).ok_or_else(|| AtonError::Corrupt("overflow".into()))?)
                .ok_or_else(|| AtonError::Corrupt("overflow".into()))?;
        }
        let gens_off = cursor;
        if (flags & META_FLAG_UNIFORM_GEN) == 0 {
            cursor = cursor
                .checked_add(n.checked_mul(8).ok_or_else(|| AtonError::Corrupt("overflow".into()))?)
                .ok_or_else(|| AtonError::Corrupt("overflow".into()))?;
        }
        let overflow_off = start
            .checked_add(overflow_rel_off)
            .ok_or_else(|| AtonError::Corrupt("overflow_off overflow".into()))?;
        let overflow_bytes = overflow_count
            .checked_mul(OVERFLOW_ENTRY_SIZE)
            .ok_or_else(|| AtonError::Corrupt("overflow_count overflow".into()))?;
        if cursor != overflow_off || overflow_off.saturating_add(overflow_bytes) != end {
            return Err(AtonError::Corrupt("doc metadata table size mismatch".into()));
        }
        Ok(MetaHeader {
            base_doc_id,
            base_generation,
            single_root_idx,
            flags,
            doc_ids_off,
            roots_off,
            gens_off,
            overflow_off,
            overflow_count,
        })
    }

    /// Fast memory-mapped open verifying header CRC, version, magic and section bounds.
    pub fn open(path: &Path) -> Result<Self, AtonError> {
        let mapped = MappedBytes::open(path)?;
        let header = SegmentHeader::decode_and_verify(&mapped, false)?;
        let meta = Self::parse_meta_header(&mapped, &header)?;
        Ok(Self {
            bytes: mapped,
            header,
            meta,
        })
    }

    pub fn from_bytes(bytes: Arc<[u8]>, verify_full_crc: bool) -> Result<Self, AtonError> {
        let header = SegmentHeader::decode_and_verify(&bytes, verify_full_crc)?;
        let meta = Self::parse_meta_header(&bytes, &header)?;
        Ok(Self {
            bytes: MappedBytes::Owned(bytes),
            header,
            meta,
        })
    }

    /// Verifies the full payload CRC32 checksum across the entire segment.
    pub fn verify_integrity(&self) -> Result<(), AtonError> {
        SegmentHeader::decode_and_verify(&self.bytes, true).map(|_| ())
    }

    #[inline]
    fn restarts_slice(&self) -> &[u8] {
        &self.bytes[self.header.restarts_off as usize..self.header.terms_off as usize]
    }
    #[inline]
    fn terms_slice(&self) -> &[u8] {
        &self.bytes[self.header.terms_off as usize..self.header.postings_off as usize]
    }
    #[inline]
    fn postings_slice(&self) -> &[u8] {
        &self.bytes[self.header.postings_off as usize..self.header.positions_off as usize]
    }
    #[inline]
    fn positions_slice(&self) -> &[u8] {
        &self.bytes[self.header.positions_off as usize..self.header.docs_off as usize]
    }
    #[inline]
    fn store_slice(&self) -> &[u8] {
        &self.bytes[self.header.store_off as usize..self.header.payload_len as usize]
    }

    fn restart_count(&self) -> usize {
        self.restarts_slice().len() / 4
    }
    fn restart_off(&self, block: usize) -> u32 {
        let rs = self.restarts_slice();
        let i = block * 4;
        u32::from_le_bytes([rs[i], rs[i + 1], rs[i + 2], rs[i + 3]])
    }

    fn read_restart_term<'a>(
        terms: &'a [u8],
        pos: usize,
    ) -> Result<(&'a [u8], TermInfo, usize), AtonError> {
        let mut cur = Cursor::new(&terms[pos..]);
        let len = cur.read_varint_u32()? as usize;
        let tbytes = cur.read_slice(len)?;
        let posting_off = cur.read_u32()?;
        let pos_base_off = cur.read_u32()?;
        let df = cur.read_varint_u32()?;
        Ok((
            tbytes,
            TermInfo {
                posting_off,
                pos_base_off,
                df,
            },
            pos + cur.pos(),
        ))
    }

    fn read_delta_term(
        terms: &[u8],
        pos: usize,
        prev_buf: &mut Vec<u8>,
        prev_info: TermInfo,
    ) -> Result<(TermInfo, usize), AtonError> {
        let mut cur = Cursor::new(&terms[pos..]);
        let shared = cur.read_varint_u32()? as usize;
        let suff_len = cur.read_varint_u32()? as usize;
        if shared > prev_buf.len() {
            return Err(AtonError::Corrupt("front-code shared len overflow".into()));
        }
        let suffix = cur.read_slice(suff_len)?;
        prev_buf.truncate(shared);
        prev_buf.extend_from_slice(suffix);
        let po_delta = cur.read_varint_u32()?;
        let pbo_delta = cur.read_varint_u32()?;
        let df = cur.read_varint_u32()?;
        Ok((
            TermInfo {
                posting_off: prev_info.posting_off.wrapping_add(po_delta),
                pos_base_off: prev_info.pos_base_off.wrapping_add(pbo_delta),
                df,
            },
            pos + cur.pos(),
        ))
    }

    pub fn lookup_term(&self, needle: &str) -> Option<TermInfo> {
        let blocks = self.restart_count();
        if blocks == 0 {
            return None;
        }
        let nb = needle.as_bytes();
        let terms = self.terms_slice();
        let mut lo = 0usize;
        let mut hi = blocks;
        while lo + 1 < hi {
            let mid = (lo + hi) / 2;
            let off = self.restart_off(mid) as usize;
            let (t, info, _) = Self::read_restart_term(terms, off).ok()?;
            match t.cmp(nb) {
                Ordering::Less => lo = mid,
                Ordering::Equal => return Some(info),
                Ordering::Greater => hi = mid,
            }
        }
        let start = self.restart_off(lo) as usize;
        let end = if lo + 1 < blocks {
            self.restart_off(lo + 1) as usize
        } else {
            terms.len()
        };
        let (first_t, mut prev_info, mut pos) = Self::read_restart_term(terms, start).ok()?;
        match first_t.cmp(nb) {
            Ordering::Equal => return Some(prev_info),
            Ordering::Greater => return None,
            Ordering::Less => {}
        }
        let mut buf = Vec::with_capacity(64);
        buf.extend_from_slice(first_t);
        while pos < end {
            let (info, next) = Self::read_delta_term(terms, pos, &mut buf, prev_info).ok()?;
            match buf.as_slice().cmp(nb) {
                Ordering::Equal => return Some(info),
                Ordering::Greater => return None,
                Ordering::Less => {
                    prev_info = info;
                    pos = next;
                }
            }
        }
        None
    }

    /// Expands `prefix` up to `max_terms`, checking `cancelled` periodically.
    /// Returns `(matches, was_truncated)`.
    pub fn expand_prefix_cancellable(
        &self,
        prefix: &str,
        max_terms: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> (Vec<TermInfo>, bool) {
        let blocks = self.restart_count();
        if blocks == 0 || max_terms == 0 {
            return (Vec::new(), false);
        }
        let pb = prefix.as_bytes();
        let terms = self.terms_slice();
        let mut lo = 0usize;
        let mut hi = blocks;
        while lo + 1 < hi {
            let mid = (lo + hi) / 2;
            let off = self.restart_off(mid) as usize;
            let Ok((t, _, _)) = Self::read_restart_term(terms, off) else {
                break;
            };
            if t < pb {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let mut out = Vec::new();
        let mut buf = Vec::with_capacity(64);
        let mut truncated = false;
        for blk in lo..blocks {
            if cancelled() {
                return (Vec::new(), false);
            }
            let start = self.restart_off(blk) as usize;
            let end = if blk + 1 < blocks {
                self.restart_off(blk + 1) as usize
            } else {
                terms.len()
            };
            let Ok((first_t, mut prev_info, mut pos)) = Self::read_restart_term(terms, start)
            else {
                break;
            };
            if first_t.starts_with(pb) {
                if out.len() >= max_terms {
                    truncated = true;
                    break;
                }
                out.push(prev_info);
            } else if first_t > pb {
                break;
            }
            buf.clear();
            buf.extend_from_slice(first_t);
            while pos < end {
                let Ok((info, next)) = Self::read_delta_term(terms, pos, &mut buf, prev_info)
                else {
                    break;
                };
                if buf.starts_with(pb) {
                    if out.len() >= max_terms {
                        return (out, true);
                    }
                    out.push(info);
                } else if buf.as_slice() > pb {
                    return (out, false);
                }
                prev_info = info;
                pos = next;
            }
        }
        (out, truncated)
    }

    pub fn expand_prefix(&self, prefix: &str, max_terms: usize) -> Vec<TermInfo> {
        self.expand_prefix_cancellable(prefix, max_terms, &|| false).0
    }

    /// Decodes `(local_doc, tf)` postings directly from raw varints (zero LUT, zero chunk div).
    pub fn decode_postings(&self, info: TermInfo) -> Vec<(u32, u32)> {
        let buf = self.postings_slice();
        let mut pos = info.posting_off as usize;
        let mut out = Vec::with_capacity(info.df as usize);
        let mut doc = 0u32;
        for _ in 0..info.df {
            let Some(&b0) = buf.get(pos) else {
                break;
            };
            let code = if (b0 & 0x80) == 0 {
                pos += 1;
                b0 as u32
            } else {
                let mut cur = Cursor::new(&buf[pos..]);
                let Ok(v) = cur.read_varint_u32() else {
                    break;
                };
                pos += cur.pos();
                v
            };
            doc = doc.saturating_add(code >> 1);
            let tf = if (code & 1) == 0 {
                1
            } else {
                let Some(&t0) = buf.get(pos) else {
                    break;
                };
                if (t0 & 0x80) == 0 {
                    pos += 1;
                    t0 as u32
                } else {
                    let mut cur = Cursor::new(&buf[pos..]);
                    let Ok(v) = cur.read_varint_u32() else {
                        break;
                    };
                    pos += cur.pos();
                    v
                }
            };
            out.push((doc, tf));
        }
        out
    }

    /// Decodes `(local_doc, tf, logical_pos_off)` for phrase clauses using a single reused LUT.
    fn decode_postings_with_pos(
        &self,
        info: TermInfo,
        lut: &mut [u16; HUFF_LUT_SIZE],
    ) -> Vec<(u32, u32, u32)> {
        let base = self.decode_postings(info);
        let Some(mut pr) = ChunkReader::new(self.positions_slice()) else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(base.len());
        let mut p_off = info.pos_base_off as usize;
        for (doc, tf) in base {
            out.push((doc, tf, p_off as u32));
            if pr.skip_varints(tf, &mut p_off, lut).is_none() {
                return out;
            }
        }
        out
    }

    fn decode_positions_cached(
        pr: &mut ChunkReader<'_>,
        pos_off: u32,
        tf: u32,
        lut: &mut [u16; HUFF_LUT_SIZE],
    ) -> Vec<u32> {
        let mut out = Vec::with_capacity(tf as usize);
        let mut p_off = pos_off as usize;
        let mut p = 0u32;
        for _ in 0..tf {
            let Some(delta) = pr.read_varint_u32(&mut p_off, lut) else {
                break;
            };
            p = p.saturating_add(delta);
            out.push(p);
        }
        out
    }

    fn lookup_overflow(&self, local_doc: u32) -> Option<(u32, u32, u32)> {
        let mut lo = 0usize;
        let mut hi = self.meta.overflow_count;
        while lo < hi {
            let mid = (lo + hi) / 2;
            let off = self.meta.overflow_off + mid * OVERFLOW_ENTRY_SIZE;
            let s = &self.bytes[off..off + OVERFLOW_ENTRY_SIZE];
            let d = u32::from_le_bytes([s[0], s[1], s[2], s[3]]);
            match d.cmp(&local_doc) {
                Ordering::Less => lo = mid + 1,
                Ordering::Greater => hi = mid,
                Ordering::Equal => {
                    let dl = u32::from_le_bytes([s[4], s[5], s[6], s[7]]);
                    let pl = u32::from_le_bytes([s[8], s[9], s[10], s[11]]);
                    let tl = u32::from_le_bytes([s[12], s[13], s[14], s[15]]);
                    return Some((dl, pl, tl));
                }
            }
        }
        None
    }

    #[inline]
    pub fn doc_meta(&self, local_doc: u32) -> Option<DocMeta> {
        if local_doc >= self.header.doc_count {
            return None;
        }
        let d_usize = local_doc as usize;
        let row_off = self.header.docs_off as usize + META_HEADER_SIZE + d_usize * COMPACT_DOC_SIZE;
        let r = &self.bytes[row_off..row_off + COMPACT_DOC_SIZE];
        let dl16 = u16::from_le_bytes([r[0], r[1]]);
        let pl16 = u16::from_le_bytes([r[2], r[3]]);
        let tl16 = u16::from_le_bytes([r[4], r[5]]);
        let (doc_len, path_len, text_len) =
            if dl16 == u16::MAX || pl16 == u16::MAX || tl16 == u16::MAX {
                self.lookup_overflow(local_doc)?
            } else {
                (dl16 as u32, pl16 as u32, tl16 as u32)
            };

        let doc_id = if (self.meta.flags & META_FLAG_SEQ_DOC_ID) != 0 {
            self.meta.base_doc_id.wrapping_add(d_usize as u64)
        } else {
            let off = self.meta.doc_ids_off + d_usize * 8;
            u64::from_le_bytes(self.bytes[off..off + 8].try_into().ok()?)
        };
        let root_idx = if (self.meta.flags & META_FLAG_UNIFORM_ROOT) != 0 {
            self.meta.single_root_idx
        } else {
            let off = self.meta.roots_off + d_usize * 4;
            u32::from_le_bytes(self.bytes[off..off + 4].try_into().ok()?)
        };
        let generation = if (self.meta.flags & META_FLAG_UNIFORM_GEN) != 0 {
            self.meta.base_generation
        } else {
            let off = self.meta.gens_off + d_usize * 8;
            u64::from_le_bytes(self.bytes[off..off + 8].try_into().ok()?)
        };
        Some(DocMeta {
            doc_id,
            root_idx,
            generation,
            doc_len,
            path_len,
            text_len,
        })
    }

    fn decode_block(&self, block_idx: usize) -> Option<Vec<u8>> {
        let mut lut_vec = vec![0u16; HUFF_LUT_SIZE];
        let lut: &mut [u16; HUFF_LUT_SIZE] = lut_vec.as_mut_slice().try_into().ok()?;
        self.decode_block_with_lut(block_idx, lut)
    }

    fn decode_block_with_lut(
        &self,
        block_idx: usize,
        lut: &mut [u16; HUFF_LUT_SIZE],
    ) -> Option<Vec<u8>> {
        let store = self.store_slice();
        if store.len() < 4 {
            return None;
        }
        let num_blocks = u32::from_le_bytes([store[0], store[1], store[2], store[3]]) as usize;
        if block_idx >= num_blocks {
            return None;
        }
        let offs_end = 4 + num_blocks * 4;
        if store.len() < offs_end {
            return None;
        }
        let oi = 4 + block_idx * 4;
        let rel = u32::from_le_bytes([store[oi], store[oi + 1], store[oi + 2], store[oi + 3]])
            as usize;
        let bstart = offs_end.checked_add(rel)?;
        let raw_len = u32::from_le_bytes(store.get(bstart..bstart + 4)?.try_into().ok()?) as usize;
        let comp_len =
            u32::from_le_bytes(store.get(bstart + 4..bstart + 8)?.try_into().ok()?) as usize;
        let cdata = store.get(bstart + 8..bstart + 8 + comp_len)?;
        decompress_best_with_lut(cdata, raw_len, MAX_DECOMPRESSED_BLOCK, lut)
    }

    /// Reads `(path, text)` for a single document by decompressing only its 64-doc block.
    pub fn read_doc_strings(&self, local_doc: u32) -> Option<(String, String)> {
        let block_idx = (local_doc as usize) / STORE_BLOCK_DOCS;
        let slot = (local_doc as usize) % STORE_BLOCK_DOCS;
        let base = (block_idx * STORE_BLOCK_DOCS) as u32;
        let raw = self.decode_block(block_idx)?;
        let mut off = 0usize;
        for i in 0..slot {
            let m = self.doc_meta(base + i as u32)?;
            off = off
                .checked_add(m.path_len as usize)?
                .checked_add(m.text_len as usize)?;
        }
        let m = self.doc_meta(local_doc)?;
        let p_end = off.checked_add(m.path_len as usize)?;
        let t_end = p_end.checked_add(m.text_len as usize)?;
        let path = std::str::from_utf8(raw.get(off..p_end)?).ok()?.to_string();
        let text = std::str::from_utf8(raw.get(p_end..t_end)?).ok()?.to_string();
        Some((path, text))
    }

    /// Iterates all `(local_doc, doc_meta, path)` efficiently (1 block decompress per 64 docs).
    pub fn visit_all_paths(&self, mut f: impl FnMut(u32, DocMeta, String)) {
        let total = self.header.doc_count as usize;
        let num_blocks = total.div_ceil(STORE_BLOCK_DOCS);
        for b in 0..num_blocks {
            let Some(raw) = self.decode_block(b) else {
                break;
            };
            let base = (b * STORE_BLOCK_DOCS) as u32;
            let end = ((b + 1) * STORE_BLOCK_DOCS).min(total) - b * STORE_BLOCK_DOCS;
            let mut off = 0usize;
            for i in 0..end {
                let d = base + i as u32;
                let Some(m) = self.doc_meta(d) else {
                    break;
                };
                let p_end = off + m.path_len as usize;
                let t_end = p_end + m.text_len as usize;
                if let Some(pbytes) = raw.get(off..p_end)
                    && let Ok(p) = std::str::from_utf8(pbytes)
                {
                    f(d, m, p.to_string());
                }
                off = t_end;
            }
        }
    }

    pub fn dump_live_docs(&self, deleted: &[bool]) -> Vec<InputDoc> {
        let total = self.header.doc_count as usize;
        let num_blocks = total.div_ceil(STORE_BLOCK_DOCS);
        let mut out = Vec::with_capacity(total);
        for b in 0..num_blocks {
            let Some(raw) = self.decode_block(b) else {
                break;
            };
            let base = (b * STORE_BLOCK_DOCS) as u32;
            let end = ((b + 1) * STORE_BLOCK_DOCS).min(total) - b * STORE_BLOCK_DOCS;
            let mut off = 0usize;
            for i in 0..end {
                let d = base + i as u32;
                let Some(m) = self.doc_meta(d) else {
                    break;
                };
                let p_end = off + m.path_len as usize;
                let t_end = p_end + m.text_len as usize;
                if !deleted.get(d as usize).copied().unwrap_or(false)
                    && let (Some(pb), Some(tb)) = (raw.get(off..p_end), raw.get(p_end..t_end))
                    && let (Ok(p), Ok(t)) = (std::str::from_utf8(pb), std::str::from_utf8(tb))
                {
                    out.push(InputDoc {
                        doc_id: m.doc_id,
                        root_idx: m.root_idx,
                        generation: m.generation,
                        path: p.to_string(),
                        text: t.to_string(),
                    });
                }
                off = t_end;
            }
        }
        out
    }

    #[inline]
    fn advance_to(list: &[(u32, u32)], cursor: &mut usize, target: u32) -> Option<usize> {
        let mut i = *cursor;
        if i >= list.len() {
            return None;
        }
        if list[i].0 == target {
            return Some(i);
        }
        if list[i].0 > target {
            return None;
        }
        let mut step = 1usize;
        while i + step < list.len() && list[i + step].0 < target {
            i += step;
            step <<= 1;
        }
        let hi = (i + step + 1).min(list.len());
        match list[i..hi].binary_search_by_key(&target, |&(d, _)| d) {
            Ok(rel) => {
                *cursor = i + rel;
                Some(*cursor)
            }
            Err(rel) => {
                *cursor = i + rel;
                None
            }
        }
    }

    #[inline]
    fn advance_to_pos(list: &[(u32, u32, u32)], cursor: &mut usize, target: u32) -> Option<usize> {
        let mut i = *cursor;
        if i >= list.len() {
            return None;
        }
        if list[i].0 == target {
            return Some(i);
        }
        if list[i].0 > target {
            return None;
        }
        let mut step = 1usize;
        while i + step < list.len() && list[i + step].0 < target {
            i += step;
            step <<= 1;
        }
        let hi = (i + step + 1).min(list.len());
        match list[i..hi].binary_search_by_key(&target, |&(d, _, _)| d) {
            Ok(rel) => {
                *cursor = i + rel;
                Some(*cursor)
            }
            Err(rel) => {
                *cursor = i + rel;
                None
            }
        }
    }

    fn phrase_matches(
        readers: &mut [ChunkReader<'_>],
        lists: &[Vec<(u32, u32, u32)>],
        cursors: &mut [usize],
        local_doc: u32,
        lut: &mut [u16; HUFF_LUT_SIZE],
    ) -> bool {
        let mut pos_lists: Vec<Vec<u32>> = Vec::with_capacity(lists.len());
        for (i, list) in lists.iter().enumerate() {
            let Some(idx) = Self::advance_to_pos(list, &mut cursors[i], local_doc) else {
                return false;
            };
            let (_, tf, pos_off) = list[idx];
            pos_lists.push(Self::decode_positions_cached(&mut readers[i], pos_off, tf, lut));
        }
        let first = &pos_lists[0];
        for &start_p in first {
            let mut ok = true;
            for (offset, plist) in pos_lists[1..].iter().enumerate() {
                if plist
                    .binary_search(&start_p.saturating_add((offset + 1) as u32))
                    .is_err()
                {
                    ok = false;
                    break;
                }
            }
            if ok {
                return true;
            }
        }
        false
    }

    /// Reads only `(root_idx, generation, path)` for exact key verification (zero text copy).
    pub fn read_doc_key(&self, local_doc: u32) -> Option<(u32, u64, String)> {
        let m = self.doc_meta(local_doc)?;
        let block_idx = (local_doc as usize) / STORE_BLOCK_DOCS;
        let slot = (local_doc as usize) % STORE_BLOCK_DOCS;
        let base = (block_idx * STORE_BLOCK_DOCS) as u32;
        let raw = self.decode_block(block_idx)?;
        let mut off = 0usize;
        for i in 0..slot {
            let dm = self.doc_meta(base + i as u32)?;
            off = off
                .checked_add(dm.path_len as usize)?
                .checked_add(dm.text_len as usize)?;
        }
        let p_end = off.checked_add(m.path_len as usize)?;
        let path = std::str::from_utf8(raw.get(off..p_end)?).ok()?.to_string();
        Some((m.root_idx, m.generation, path))
    }

    /// Reads `(path, text)` in a single pass using caller-owned block cache & Huffman LUT.
    /// When `with_text` is false, returns an empty `text` String without copying body bytes.
    pub fn read_doc_cached_opt(
        &self,
        local_doc: u32,
        with_text: bool,
        block_cache: &mut HashMap<usize, Vec<u8>>,
        huff_lut: &mut [u16; HUFF_LUT_SIZE],
    ) -> Option<(String, String)> {
        let m = self.doc_meta(local_doc)?;
        let b_idx = (local_doc as usize) / STORE_BLOCK_DOCS;
        let slot = (local_doc as usize) % STORE_BLOCK_DOCS;
        let base = (b_idx * STORE_BLOCK_DOCS) as u32;
        let raw = match block_cache.entry(b_idx) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(self.decode_block_with_lut(b_idx, huff_lut)?)
            }
        };
        let mut off = 0usize;
        for i in 0..slot {
            let dm = self.doc_meta(base + i as u32)?;
            off = off
                .checked_add(dm.path_len as usize)?
                .checked_add(dm.text_len as usize)?;
        }
        let p_end = off.checked_add(m.path_len as usize)?;
        let path = std::str::from_utf8(raw.get(off..p_end)?).ok()?.to_string();
        let text = if with_text {
            let t_end = p_end.checked_add(m.text_len as usize)?;
            std::str::from_utf8(raw.get(p_end..t_end)?).ok()?.to_string()
        } else {
            String::new()
        };
        Some((path, text))
    }

    /// Reads `(path, text)` using caller-owned block cache & Huffman LUT (zero repeat decode).
    pub fn read_doc_cached(
        &self,
        local_doc: u32,
        block_cache: &mut HashMap<usize, Vec<u8>>,
        huff_lut: &mut [u16; HUFF_LUT_SIZE],
    ) -> Option<(String, String)> {
        self.read_doc_cached_opt(local_doc, true, block_cache, huff_lut)
    }

    /// Reads only `path` using caller-owned block cache & Huffman LUT (avoids cloning `text` on filter reject).
    pub fn read_doc_path_cached(
        &self,
        local_doc: u32,
        block_cache: &mut HashMap<usize, Vec<u8>>,
        huff_lut: &mut [u16; HUFF_LUT_SIZE],
    ) -> Option<String> {
        let m = self.doc_meta(local_doc)?;
        let b_idx = (local_doc as usize) / STORE_BLOCK_DOCS;
        let slot = (local_doc as usize) % STORE_BLOCK_DOCS;
        let base = (b_idx * STORE_BLOCK_DOCS) as u32;
        let raw = match block_cache.entry(b_idx) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(self.decode_block_with_lut(b_idx, huff_lut)?)
            }
        };
        let mut off = 0usize;
        for i in 0..slot {
            let dm = self.doc_meta(base + i as u32)?;
            off = off
                .checked_add(dm.path_len as usize)?
                .checked_add(dm.text_len as usize)?;
        }
        let p_end = off.checked_add(m.path_len as usize)?;
        std::str::from_utf8(raw.get(off..p_end)?).ok().map(str::to_string)
    }

    /// Dictionary-first, late-materializing BM25 search returning lightweight [`SegmentHitRef`]s
    /// (zero store decompression or String clones during collection).
    /// Returns `(hits, had_more_candidates, prefix_truncated)`.
    #[allow(clippy::too_many_arguments)]
    pub fn search_refs(
        &self,
        clauses: &[QueryClause],
        allowed_roots: &[u32],
        deleted: &[bool],
        corpus_docs: f32,
        avg_doc_len: f32,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> (Vec<SegmentHitRef>, bool, bool) {
        if clauses.is_empty() || allowed_roots.is_empty() || limit == 0 || cancelled() {
            return (Vec::new(), false, false);
        }
        const K1: f32 = 1.2;
        const B: f32 = 0.75;
        const MAX_PREFIX_TERMS: usize = 16_384;
        let avg_dl = avg_doc_len.max(1.0);
        let n_docs = corpus_docs.max(1.0);
        let single_root = (allowed_roots.len() == 1).then_some(allowed_roots[0]);

        // A34-02/03: Resolve dictionary metadata FIRST before allocating LUTs or decoding postings!
        enum PlannedClause {
            Terms(Vec<TermInfo>),
            Phrase(Vec<TermInfo>),
        }
        let mut planned: Vec<(u32, PlannedClause)> = Vec::with_capacity(clauses.len());
        let mut prefix_truncated = false;
        for clause in clauses {
            if cancelled() {
                return (Vec::new(), false, false);
            }
            match clause {
                QueryClause::Term { term, prefix } => {
                    let infos = if *prefix {
                        let (list, trunc) = self.expand_prefix_cancellable(term, MAX_PREFIX_TERMS, cancelled);
                        if trunc {
                            prefix_truncated = true;
                        }
                        list
                    } else {
                        self.lookup_term(term).into_iter().collect()
                    };
                    if infos.is_empty() {
                        return (Vec::new(), false, prefix_truncated);
                    }
                    let est_df: u32 = infos.iter().fold(0u32, |acc, i| acc.saturating_add(i.df));
                    planned.push((est_df, PlannedClause::Terms(infos)));
                }
                QueryClause::Phrase(parts) => {
                    let mut infos = Vec::with_capacity(parts.len());
                    let mut min_df = u32::MAX;
                    for p in parts {
                        let Some(info) = self.lookup_term(p) else {
                            return (Vec::new(), false, prefix_truncated);
                        };
                        min_df = min_df.min(info.df);
                        infos.push(info);
                    }
                    if min_df == 0 {
                        return (Vec::new(), false, prefix_truncated);
                    }
                    planned.push((min_df, PlannedClause::Phrase(infos)));
                }
            }
        }
        // Order smallest estimated df first so cheap conjunctions eliminate work early.
        planned.sort_by_key(|(df, _)| *df);

        // Lazy Huffman LUT: only allocated if a phrase clause actually exists!
        let mut huff_lut_vec: Option<Vec<u16>> = None;
        let mut resolved: Vec<(Vec<(u32, u32)>, f32, Option<Vec<Vec<(u32, u32, u32)>>>)> =
            Vec::with_capacity(planned.len());

        for (_, pclause) in planned {
            if cancelled() {
                return (Vec::new(), false, false);
            }
            match pclause {
                PlannedClause::Terms(infos) => {
                    if infos.len() == 1 {
                        let df = infos[0].df.max(1) as f32;
                        let idf = ((n_docs - df + 0.5) / (df + 0.5) + 1.0).ln().max(0.01);
                        resolved.push((self.decode_postings(infos[0]), idf, None));
                    } else {
                        let total_cap: usize = infos.iter().map(|i| i.df as usize).sum();
                        let mut flat = Vec::with_capacity(total_cap);
                        for info in infos {
                            if cancelled() {
                                return (Vec::new(), false, false);
                            }
                            flat.extend(self.decode_postings(info));
                        }
                        flat.sort_unstable_by_key(|&(d, _)| d);
                        let mut merged: Vec<(u32, u32)> = Vec::with_capacity(flat.len());
                        for (d, tf) in flat {
                            if let Some(last) = merged.last_mut()
                                && last.0 == d
                            {
                                last.1 = last.1.saturating_add(tf);
                            } else {
                                merged.push((d, tf));
                            }
                        }
                        let df = merged.len().max(1) as f32;
                        let idf = ((n_docs - df + 0.5) / (df + 0.5) + 1.0).ln().max(0.01);
                        resolved.push((merged, idf, None));
                    }
                }
                PlannedClause::Phrase(infos) => {
                    let lut_vec = huff_lut_vec.get_or_insert_with(|| vec![0u16; HUFF_LUT_SIZE]);
                    let huff_lut: &mut [u16; HUFF_LUT_SIZE] = lut_vec
                        .as_mut_slice()
                        .try_into()
                        .expect("lut size matches");
                    let mut sublists = Vec::with_capacity(infos.len());
                    for info in infos {
                        if cancelled() {
                            return (Vec::new(), false, false);
                        }
                        sublists.push(self.decode_postings_with_pos(info, huff_lut));
                    }
                    let rarest_idx = sublists
                        .iter()
                        .enumerate()
                        .min_by_key(|(_, l)| l.len())
                        .map_or(0, |(i, _)| i);
                    let df = sublists[rarest_idx].len().max(1) as f32;
                    let idf = ((n_docs - df + 0.5) / (df + 0.5) + 1.0).ln().max(0.01);
                    let anchor: Vec<(u32, u32)> = sublists[rarest_idx]
                        .iter()
                        .map(|&(d, tf, _)| (d, tf))
                        .collect();
                    resolved.push((anchor, idf, Some(sublists)));
                }
            }
        }

        resolved.sort_by_key(|(list, _, _)| list.len());

        #[derive(Clone, Copy)]
        struct HeapItem {
            score: f32,
            local_doc: u32,
            doc_id: u64,
            root_idx: u32,
        }
        impl PartialEq for HeapItem {
            fn eq(&self, other: &Self) -> bool {
                self.doc_id == other.doc_id
            }
        }
        impl Eq for HeapItem {}
        impl PartialOrd for HeapItem {
            fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
                Some(self.cmp(other))
            }
        }
        impl Ord for HeapItem {
            fn cmp(&self, other: &Self) -> Ordering {
                // Reverse score & keep ascending doc_id so BinaryHeap::peek() is the WORST kept hit.
                other
                    .score
                    .total_cmp(&self.score)
                    .then_with(|| self.doc_id.cmp(&other.doc_id))
            }
        }

        let pos_slice = self.positions_slice();
        let (ref first_list, first_idf, ref first_phrase) = resolved[0];
        let rest = &resolved[1..];
        let mut first_readers: Vec<ChunkReader<'_>> = (0..first_phrase.as_ref().map_or(0, |v| v.len()))
            .filter_map(|_| ChunkReader::new(pos_slice))
            .collect();
        let mut rest_readers: Vec<Vec<ChunkReader<'_>>> = rest
            .iter()
            .map(|(_, _, p)| {
                (0..p.as_ref().map_or(0, |v| v.len()))
                    .filter_map(|_| ChunkReader::new(pos_slice))
                    .collect()
            })
            .collect();

        let mut heap: BinaryHeap<HeapItem> = BinaryHeap::with_capacity(limit.min(1024) + 1);
        let mut matched_total = 0usize;
        let mut cursors = vec![0usize; rest.len()];
        let mut matched_tfs = vec![0u32; rest.len()];
        let mut first_phrase_cursors =
            vec![0usize; first_phrase.as_ref().map_or(0, |v| v.len())];
        let mut rest_phrase_cursors: Vec<Vec<usize>> = rest
            .iter()
            .map(|(_, _, p)| vec![0usize; p.as_ref().map_or(0, |v| v.len())])
            .collect();

        for (step, &(local_doc, first_tf)) in first_list.iter().enumerate() {
            if (step & 1023) == 0 && cancelled() {
                return (Vec::new(), false, false);
            }
            if deleted.get(local_doc as usize).copied().unwrap_or(false) {
                continue;
            }
            let mut matched = true;
            for (i, (list, _, _)) in rest.iter().enumerate() {
                let Some(idx) = Self::advance_to(list, &mut cursors[i], local_doc) else {
                    matched = false;
                    break;
                };
                matched_tfs[i] = list[idx].1;
            }
            if !matched {
                continue;
            }
            let Some(meta) = self.doc_meta(local_doc) else {
                continue;
            };
            let root_ok = match single_root {
                Some(sr) => meta.root_idx == sr,
                None => allowed_roots.contains(&meta.root_idx),
            };
            if !root_ok {
                continue;
            }
            if let Some(sublists) = first_phrase {
                let lut_vec = huff_lut_vec.get_or_insert_with(|| vec![0u16; HUFF_LUT_SIZE]);
                let huff_lut: &mut [u16; HUFF_LUT_SIZE] = lut_vec
                    .as_mut_slice()
                    .try_into()
                    .expect("lut size matches");
                if first_readers.len() != sublists.len()
                    || !Self::phrase_matches(
                        &mut first_readers,
                        sublists,
                        &mut first_phrase_cursors,
                        local_doc,
                        huff_lut,
                    )
                {
                    continue;
                }
            }
            let mut phrase_ok = true;
            for (ri, (_, _, phrase)) in rest.iter().enumerate() {
                if let Some(sublists) = phrase {
                    let lut_vec = huff_lut_vec.get_or_insert_with(|| vec![0u16; HUFF_LUT_SIZE]);
                    let huff_lut: &mut [u16; HUFF_LUT_SIZE] = lut_vec
                        .as_mut_slice()
                        .try_into()
                        .expect("lut size matches");
                    if rest_readers[ri].len() != sublists.len()
                        || !Self::phrase_matches(
                            &mut rest_readers[ri],
                            sublists,
                            &mut rest_phrase_cursors[ri],
                            local_doc,
                            huff_lut,
                        )
                    {
                        phrase_ok = false;
                        break;
                    }
                }
            }
            if !phrase_ok {
                continue;
            }

            matched_total += 1;
            let norm = K1 * (1.0 - B + B * (meta.doc_len as f32 / avg_dl));
            let mut bm25 = first_idf * (first_tf as f32 * (K1 + 1.0)) / (first_tf as f32 + norm);
            for (i, (_, idf, _)) in rest.iter().enumerate() {
                let tf = matched_tfs[i] as f32;
                bm25 += *idf * (tf * (K1 + 1.0)) / (tf + norm);
            }
            let cand = HeapItem {
                score: bm25,
                local_doc,
                doc_id: meta.doc_id,
                root_idx: meta.root_idx,
            };
            if heap.len() < limit {
                heap.push(cand);
            } else if let Some(&worst) = heap.peek()
                && cand.cmp(&worst) == Ordering::Less
            {
                heap.pop();
                heap.push(cand);
            }
        }

        let mut items = heap.into_vec();
        items.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.doc_id.cmp(&b.doc_id))
        });
        let had_more = matched_total > limit;
        let refs = items
            .into_iter()
            .map(|it| SegmentHitRef {
                local_doc: it.local_doc,
                doc_id: it.doc_id,
                root_idx: it.root_idx,
                score: it.score,
            })
            .collect();
        (refs, had_more, prefix_truncated)
    }

    /// Exact scalar BM25 conjunction + phrase verification (convenience wrapper over `search_refs`).
    #[allow(clippy::too_many_arguments)]
    pub fn search(
        &self,
        clauses: &[QueryClause],
        allowed_roots: &[u32],
        deleted: &[bool],
        corpus_docs: f32,
        avg_doc_len: f32,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Vec<SegmentHit> {
        let (refs, _, _) = self.search_refs(
            clauses,
            allowed_roots,
            deleted,
            corpus_docs,
            avg_doc_len,
            limit,
            cancelled,
        );
        if refs.is_empty() {
            return Vec::new();
        }
        let mut lut_vec = vec![0u16; HUFF_LUT_SIZE];
        let huff_lut: &mut [u16; HUFF_LUT_SIZE] = lut_vec
            .as_mut_slice()
            .try_into()
            .expect("lut size matches");
        let mut block_cache: HashMap<usize, Vec<u8>> = HashMap::with_capacity(refs.len());
        refs.into_iter()
            .filter_map(|it| {
                let (path, text) = self.read_doc_cached(it.local_doc, &mut block_cache, huff_lut)?;
                Some(SegmentHit {
                    local_doc: it.local_doc,
                    doc_id: it.doc_id,
                    root_idx: it.root_idx,
                    score: it.score,
                    path,
                    text,
                })
            })
            .collect()
    }
}

/// Output summary returned by [`merge_segments_direct`].
pub struct DirectMergeOutput {
    pub doc_count: usize,
    pub total_doc_len: u64,
    /// For each input segment `i`, maps `old_local_doc -> new_local_doc` (or `u32::MAX` if deleted).
    pub local_maps: Vec<Vec<u32>>,
}

struct MergeTermCursor<'a> {
    reader: &'a SegmentReader,
    terms: &'a [u8],
    postings: &'a [u8],
    pos_reader: ChunkReader<'a>,
    term_idx: usize,
    term_count: usize,
    terms_pos: usize,
    term_buf: Vec<u8>,
    info: TermInfo,
    active: bool,
    all_live: bool,
    local_map: Vec<u32>,
}

impl<'a> MergeTermCursor<'a> {
    fn new(
        reader: &'a SegmentReader,
        local_map: Vec<u32>,
        all_live: bool,
    ) -> Result<Self, AtonError> {
        let terms = reader.terms_slice();
        let postings = reader.postings_slice();
        let pos_reader = ChunkReader::new(reader.positions_slice())
            .ok_or_else(|| AtonError::Corrupt("positions header truncated during merge".into()))?;
        let term_count = reader.header.term_count as usize;
        let mut cur = Self {
            reader,
            terms,
            postings,
            pos_reader,
            term_idx: 0,
            term_count,
            terms_pos: 0,
            term_buf: Vec::with_capacity(64),
            info: TermInfo {
                posting_off: 0,
                pos_base_off: 0,
                df: 0,
            },
            active: false,
            all_live,
            local_map,
        };
        if term_count > 0 {
            cur.load_current()?;
            cur.active = true;
        }
        Ok(cur)
    }

    fn load_current(&mut self) -> Result<(), AtonError> {
        if self.term_idx % RESTART_INTERVAL == 0 {
            let (t, info, next) = SegmentReader::read_restart_term(self.terms, self.terms_pos)?;
            self.term_buf.clear();
            self.term_buf.extend_from_slice(t);
            self.info = info;
            self.terms_pos = next;
        } else {
            let (info, next) = SegmentReader::read_delta_term(
                self.terms,
                self.terms_pos,
                &mut self.term_buf,
                self.info,
            )?;
            self.info = info;
            self.terms_pos = next;
        }
        Ok(())
    }

    fn advance(&mut self) -> Result<(), AtonError> {
        self.term_idx += 1;
        if self.term_idx >= self.term_count {
            self.active = false;
            return Ok(());
        }
        self.load_current()
    }
}

/// Directly merges compatible format-v5 segments into a single segment at `out_path`
/// with **zero re-tokenization**, **zero HashMap construction**, **block-level raw store
/// copy-through** for intact full 16-doc blocks, streaming chunked positions, and
/// sequential CRC32 buffered I/O (A41-03).
pub fn merge_segments_direct(
    inputs: &[(&Path, &SegmentReader, &[bool])],
    out_path: &Path,
) -> Result<DirectMergeOutput, AtonError> {
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    // 1. Build compact old->new local doc ID maps and check all-live status per segment.
    let mut next_new_doc = 0u32;
    let mut cursors: Vec<MergeTermCursor<'_>> = Vec::with_capacity(inputs.len());
    let mut est_postings = 0usize;
    let mut est_positions = 0usize;
    let mut est_terms = 0usize;

    for &(_, reader, deleted) in inputs {
        let count = reader.header.doc_count as usize;
        let mut local_map = vec![u32::MAX; count];
        let mut all_live = true;
        for (d, slot) in local_map.iter_mut().enumerate() {
            if deleted.get(d).copied().unwrap_or(false) {
                all_live = false;
            } else {
                *slot = next_new_doc;
                next_new_doc = next_new_doc.checked_add(1)
                    .ok_or_else(|| AtonError::Corrupt("merged doc_count overflow".into()))?;
            }
        }
        est_postings = est_postings.saturating_add((reader.header.positions_off - reader.header.postings_off) as usize);
        est_positions = est_positions.saturating_add((reader.header.docs_off - reader.header.positions_off) as usize * 2);
        est_terms = est_terms.saturating_add((reader.header.postings_off - reader.header.terms_off) as usize);
        cursors.push(MergeTermCursor::new(reader, local_map, all_live)?);
    }

    let total_live = next_new_doc as usize;
    if total_live == 0 {
        let local_maps = cursors.into_iter().map(|c| c.local_map).collect();
        return Ok(DirectMergeOutput {
            doc_count: 0,
            total_doc_len: 0,
            local_maps,
        });
    }

    // 2. K-way ordered merge of front-coded term dictionaries, postings, and positions.
    let mut scratch = CodecScratch::new();
    let mut lut_vec = vec![0u16; HUFF_LUT_SIZE];
    let lut: &mut [u16; HUFF_LUT_SIZE] = lut_vec
        .as_mut_slice()
        .try_into()
        .expect("lut size matches");

    let mut raw_postings: Vec<u8> = Vec::with_capacity(est_postings);
    let mut pos_enc = StreamingChunkEncoder::new(est_positions);
    let mut terms_buf: Vec<u8> = Vec::with_capacity(est_terms);
    let mut restarts: Vec<u32> = Vec::with_capacity((est_terms / 256).max(16));

    let mut prev_term: Vec<u8> = Vec::with_capacity(64);
    let mut cur_term: Vec<u8> = Vec::with_capacity(64);
    let mut prev_posting_off = 0u32;
    let mut prev_pos_base_off = 0u32;
    let mut emitted_terms = 0u32;

    loop {
        let mut winner_idx: Option<usize> = None;
        for (i, c) in cursors.iter().enumerate() {
            if !c.active {
                continue;
            }
            match winner_idx {
                None => winner_idx = Some(i),
                Some(w) => {
                    if c.term_buf < cursors[w].term_buf {
                        winner_idx = Some(i);
                    }
                }
            }
        }
        let Some(first_w) = winner_idx else {
            break;
        };
        cur_term.clear();
        cur_term.extend_from_slice(&cursors[first_w].term_buf);

        let posting_off = raw_postings.len() as u32;
        let pos_base_off = pos_enc.raw_total;
        let mut df = 0u32;
        let mut prev_doc = 0u32;

        // Visit matching cursors in ascending segment order so `new_doc` is strictly increasing.
        for c in cursors.iter_mut() {
            if !c.active || c.term_buf != cur_term {
                continue;
            }
            let buf = c.postings;
            let mut p_pos = c.info.posting_off as usize;
            let mut pos_off = c.info.pos_base_off as usize;
            let mut old_doc = 0u32;
            for _ in 0..c.info.df {
                let Some(&b0) = buf.get(p_pos) else {
                    return Err(AtonError::Corrupt("truncated posting during merge".into()));
                };
                let code = if (b0 & 0x80) == 0 {
                    p_pos += 1;
                    b0 as u32
                } else {
                    let mut pcur = Cursor::new(&buf[p_pos..]);
                    let v = pcur.read_varint_u32()?;
                    p_pos += pcur.pos();
                    v
                };
                old_doc = old_doc.saturating_add(code >> 1);
                let tf = if (code & 1) == 0 {
                    1
                } else {
                    let Some(&t0) = buf.get(p_pos) else {
                        return Err(AtonError::Corrupt("truncated tf during merge".into()));
                    };
                    if (t0 & 0x80) == 0 {
                        p_pos += 1;
                        t0 as u32
                    } else {
                        let mut pcur = Cursor::new(&buf[p_pos..]);
                        let v = pcur.read_varint_u32()?;
                        p_pos += pcur.pos();
                        v
                    }
                };
                let new_doc = c.local_map.get(old_doc as usize).copied().unwrap_or(u32::MAX);
                if new_doc == u32::MAX {
                    if !c.all_live {
                        c.pos_reader
                            .skip_varints(tf, &mut pos_off, lut)
                            .ok_or_else(|| AtonError::Corrupt("positions skip failed during merge".into()))?;
                    }
                    continue;
                }
                let delta = new_doc - prev_doc;
                prev_doc = new_doc;
                if tf == 1 {
                    write_varint_u32(&mut raw_postings, delta << 1);
                } else {
                    write_varint_u32(&mut raw_postings, (delta << 1) | 1);
                    write_varint_u32(&mut raw_postings, tf);
                }
                c.pos_reader
                    .copy_varints(tf, &mut pos_off, lut, &mut scratch, &mut pos_enc)
                    .ok_or_else(|| AtonError::Corrupt("positions copy failed during merge".into()))?;
                df += 1;
            }
            c.advance()?;
        }

        if df == 0 {
            continue;
        }
        if (emitted_terms as usize) % RESTART_INTERVAL == 0 {
            restarts.push(terms_buf.len() as u32);
            write_varint_u32(&mut terms_buf, cur_term.len() as u32);
            terms_buf.extend_from_slice(&cur_term);
            write_u32(&mut terms_buf, posting_off);
            write_u32(&mut terms_buf, pos_base_off);
            write_varint_u32(&mut terms_buf, df);
        } else {
            let shared = common_prefix_len(&prev_term, &cur_term);
            let suffix = &cur_term[shared..];
            write_varint_u32(&mut terms_buf, shared as u32);
            write_varint_u32(&mut terms_buf, suffix.len() as u32);
            terms_buf.extend_from_slice(suffix);
            write_varint_u32(&mut terms_buf, posting_off - prev_posting_off);
            write_varint_u32(&mut terms_buf, pos_base_off - prev_pos_base_off);
            write_varint_u32(&mut terms_buf, df);
        }
        prev_term.clear();
        prev_term.extend_from_slice(&cur_term);
        prev_posting_off = posting_off;
        prev_pos_base_off = pos_base_off;
        emitted_terms += 1;
    }

    let positions_buf = pos_enc.finish(&mut scratch);
    let mut restarts_buf: Vec<u8> = Vec::with_capacity(restarts.len() * 4);
    for off in restarts {
        write_u32(&mut restarts_buf, off);
    }

    // 3. Copy intact full 16-doc store blocks verbatim; decompress+repack only partial/deleted blocks.
    let num_blocks_out = total_live.div_ceil(STORE_BLOCK_DOCS);
    let mut est_store = 0usize;
    for c in &cursors {
        est_store = est_store.saturating_add(c.reader.store_slice().len());
    }
    let mut metas: Vec<DocMeta> = Vec::with_capacity(total_live);
    let mut block_offs: Vec<u32> = Vec::with_capacity(num_blocks_out);
    let mut block_data: Vec<u8> = Vec::with_capacity(est_store);
    let mut raw_block: Vec<u8> = Vec::with_capacity(32 * 1024);
    let mut pending_raw_docs = 0usize;
    let mut total_doc_len = 0u64;

    for (seg_i, &(_, reader, deleted)) in inputs.iter().enumerate() {
        let store = reader.store_slice();
        if store.len() < 4 {
            return Err(AtonError::Corrupt("store header truncated during merge".into()));
        }
        let in_blocks = u32::from_le_bytes([store[0], store[1], store[2], store[3]]) as usize;
        let offs_end = 4usize
            .checked_add(in_blocks.checked_mul(4).ok_or_else(|| AtonError::Corrupt("store blocks overflow".into()))?)
            .ok_or_else(|| AtonError::Corrupt("store offs overflow".into()))?;
        if store.len() < offs_end {
            return Err(AtonError::Corrupt("store offsets truncated during merge".into()));
        }
        let doc_total = reader.header.doc_count as usize;
        let all_live = cursors[seg_i].all_live;

        for b in 0..in_blocks {
            let base = b * STORE_BLOCK_DOCS;
            let cnt = (doc_total - base).min(STORE_BLOCK_DOCS);
            let is_full = cnt == STORE_BLOCK_DOCS;
            let block_live = all_live || (base..base + cnt).all(|d| !deleted.get(d).copied().unwrap_or(false));

            if is_full && block_live && pending_raw_docs == 0 {
                // Fast path: raw framed block copy-through (zero decompression, zero LZ/Huffman!).
                let oi = 4 + b * 4;
                let rel = u32::from_le_bytes([store[oi], store[oi + 1], store[oi + 2], store[oi + 3]]) as usize;
                let bstart = offs_end
                    .checked_add(rel)
                    .ok_or_else(|| AtonError::Corrupt("block offset overflow during merge".into()))?;
                let comp_len = u32::from_le_bytes(
                    store
                        .get(bstart + 4..bstart + 8)
                        .ok_or_else(|| AtonError::Corrupt("block header truncated during merge".into()))?
                        .try_into()
                        .unwrap(),
                ) as usize;
                let bend = bstart
                    .checked_add(8)
                    .and_then(|v| v.checked_add(comp_len))
                    .ok_or_else(|| AtonError::Corrupt("block end overflow during merge".into()))?;
                let framed = store
                    .get(bstart..bend)
                    .ok_or_else(|| AtonError::Corrupt("block payload truncated during merge".into()))?;
                block_offs.push(block_data.len() as u32);
                block_data.extend_from_slice(framed);
                for i in 0..cnt {
                    let m = reader
                        .doc_meta((base + i) as u32)
                        .ok_or_else(|| AtonError::Corrupt("doc_meta missing during merge".into()))?;
                    total_doc_len = total_doc_len.saturating_add(m.doc_len as u64);
                    metas.push(m);
                }
                continue;
            }

            // Fallback: decode block once and repack only live documents.
            let raw = reader
                .decode_block_with_lut(b, lut)
                .ok_or_else(|| AtonError::Corrupt("block decode failed during merge".into()))?;
            let mut off = 0usize;
            for i in 0..cnt {
                let d = base + i;
                let m = reader
                    .doc_meta(d as u32)
                    .ok_or_else(|| AtonError::Corrupt("doc_meta missing during merge".into()))?;
                let p_end = off
                    .checked_add(m.path_len as usize)
                    .ok_or_else(|| AtonError::Corrupt("path offset overflow".into()))?;
                let t_end = p_end
                    .checked_add(m.text_len as usize)
                    .ok_or_else(|| AtonError::Corrupt("text offset overflow".into()))?;
                let doc_slice = raw
                    .get(off..t_end)
                    .ok_or_else(|| AtonError::Corrupt("doc slice truncated during merge".into()))?;
                off = t_end;
                if deleted.get(d).copied().unwrap_or(false) {
                    continue;
                }
                raw_block.extend_from_slice(doc_slice);
                total_doc_len = total_doc_len.saturating_add(m.doc_len as u64);
                metas.push(m);
                pending_raw_docs += 1;
                if pending_raw_docs == STORE_BLOCK_DOCS {
                    block_offs.push(block_data.len() as u32);
                    encode_best_framed(&raw_block, &mut scratch, &mut block_data);
                    raw_block.clear();
                    pending_raw_docs = 0;
                }
            }
        }
    }
    if pending_raw_docs > 0 {
        block_offs.push(block_data.len() as u32);
        encode_best_framed(&raw_block, &mut scratch, &mut block_data);
    }

    let docs_buf = encode_doc_meta_buf(&metas);
    drop(metas);

    write_segment_sections(
        out_path,
        total_live as u32,
        emitted_terms,
        total_doc_len,
        &restarts_buf,
        &terms_buf,
        &raw_postings,
        &positions_buf,
        &docs_buf,
        block_offs.len() as u32,
        &block_offs,
        &block_data,
    )?;

    // 4. Best-effort merged `.paths` sidecar streamed from source `.paths` (or doc store fallback).
    let _ = write_merged_paths_sidecar(inputs, &out_path.with_extension("paths"), total_live, &mut scratch, lut);

    let local_maps = cursors.into_iter().map(|c| c.local_map).collect();
    Ok(DirectMergeOutput {
        doc_count: total_live,
        total_doc_len,
        local_maps,
    })
}

fn write_merged_paths_sidecar(
    inputs: &[(&Path, &SegmentReader, &[bool])],
    out_paths: &Path,
    total_live: usize,
    scratch: &mut CodecScratch,
    lut: &mut [u16; HUFF_LUT_SIZE],
) -> Result<(), AtonError> {
    let mut out = Vec::with_capacity(total_live * 8);
    out.extend_from_slice(PATHS_MAGIC);
    write_u32(&mut out, total_live as u32);
    write_u32(&mut out, total_live.div_ceil(PATHS_CHUNK) as u32);
    let mut raw = Vec::with_capacity(8 * 1024);
    let mut prev_out: Vec<u8> = Vec::with_capacity(128);
    let mut in_chunk = 0usize;

    let mut push_path = |pb: &[u8], scratch: &mut CodecScratch| {
        let shared = common_prefix_len(&prev_out, pb);
        write_varint_u32(&mut raw, shared as u32);
        write_varint_u32(&mut raw, (pb.len() - shared) as u32);
        raw.extend_from_slice(&pb[shared..]);
        prev_out.clear();
        prev_out.extend_from_slice(pb);
        in_chunk += 1;
        if in_chunk == PATHS_CHUNK {
            encode_best_framed(&raw, scratch, &mut out);
            raw.clear();
            prev_out.clear();
            in_chunk = 0;
        }
    };

    for &(seg_path, reader, deleted) in inputs {
        let mut used_sidecar = false;
        let sidecar = seg_path.with_extension("paths");
        if let Ok(bytes) = std::fs::read(&sidecar)
            && bytes.len() >= 16
            && &bytes[0..4] == PATHS_MAGIC
        {
            let end = bytes.len() - 4;
            let stored_crc = u32::from_le_bytes([bytes[end], bytes[end + 1], bytes[end + 2], bytes[end + 3]]);
            if crc32(&bytes[..end]) == stored_crc {
                let mut cur = Cursor::new(&bytes[4..end]);
                if let (Ok(dc), Ok(nc)) = (cur.read_u32(), cur.read_u32())
                    && dc == reader.header.doc_count
                {
                    let mut pprev: Vec<u8> = Vec::with_capacity(128);
                    let mut local_d = 0usize;
                    let mut ok = true;
                    // Flat arena avoids per-path heap Vec allocations when merging large segments.
                    let mut path_arena: Vec<u8> = Vec::with_capacity((dc as usize) * 32);
                    let mut path_lens: Vec<u32> = Vec::with_capacity(dc as usize);
                    for _ in 0..nc {
                        let (Ok(rlen), Ok(clen)) = (cur.read_u32(), cur.read_u32()) else { ok = false; break; };
                        let Ok(cdata) = cur.read_slice(clen as usize) else { ok = false; break; };
                        let Some(raw_c) = decompress_best_with_lut(cdata, rlen as usize, MAX_DECOMPRESSED_BLOCK, lut) else {
                            ok = false; break;
                        };
                        let mut rcur = Cursor::new(&raw_c);
                        pprev.clear();
                        while rcur.remaining() > 0 {
                            let (Ok(sh), Ok(sl)) = (rcur.read_varint_u32(), rcur.read_varint_u32()) else { ok = false; break; };
                            if (sh as usize) > pprev.len() { ok = false; break; }
                            let Ok(suff) = rcur.read_slice(sl as usize) else { ok = false; break; };
                            pprev.truncate(sh as usize);
                            pprev.extend_from_slice(suff);
                            if !deleted.get(local_d).copied().unwrap_or(false) {
                                path_arena.extend_from_slice(&pprev);
                                path_lens.push(pprev.len() as u32);
                            }
                            local_d += 1;
                        }
                        if !ok { break; }
                    }
                    if ok && local_d == dc as usize {
                        let mut off = 0usize;
                        for len in path_lens {
                            let end = off + len as usize;
                            push_path(&path_arena[off..end], scratch);
                            off = end;
                        }
                        used_sidecar = true;
                    }
                }
            }
        }
        if !used_sidecar {
            let total = reader.header.doc_count as usize;
            let nb = total.div_ceil(STORE_BLOCK_DOCS);
            for b in 0..nb {
                let raw_b = reader
                    .decode_block_with_lut(b, lut)
                    .ok_or_else(|| AtonError::Corrupt("path fallback decode failed".into()))?;
                let base = b * STORE_BLOCK_DOCS;
                let cnt = (total - base).min(STORE_BLOCK_DOCS);
                let mut off = 0usize;
                for i in 0..cnt {
                    let d = base + i;
                    let m = reader
                        .doc_meta(d as u32)
                        .ok_or_else(|| AtonError::Corrupt("doc_meta missing".into()))?;
                    let p_end = off + m.path_len as usize;
                    let t_end = p_end + m.text_len as usize;
                    if !deleted.get(d).copied().unwrap_or(false)
                        && let Some(pb) = raw_b.get(off..p_end)
                    {
                        push_path(pb, scratch);
                    }
                    off = t_end;
                }
            }
        }
    }
    if in_chunk > 0 {
        encode_best_framed(&raw, scratch, &mut out);
    }
    let fcrc = crc32(&out);
    write_u32(&mut out, fcrc);
    let tmp = out_paths.with_extension("paths.tmp");
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(&out)?;
    drop(f);
    std::fs::rename(&tmp, out_paths)?;
    Ok(())
}

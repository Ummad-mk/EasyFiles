//! ATON (Accelerated Text Optimization and Navigation) v0 engine.
//!
//! Pure-Rust, zero-new-dependency, portable scalar desktop search engine with
//! CRC32-verified immutable segments, exact positional phrases, literal underscore
//! code symbols (no 128-cap), lock-free snapshot readers, monotonic `doc_id_hwm`,
//! permission-revision fencing and atomic compaction.

pub mod analyzer;
pub mod codec;
pub mod engine;
pub mod format;
pub mod mapped;
pub mod segment;

pub use engine::{AtonIndex, AtonSnapshot};
pub use format::{ATON_FORMAT_VERSION, AtonError};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::{Fingerprint, TimePrecision};
    use crate::textindex::{IndexStatus, LexicalIndex, SearchOutcome};
    use std::path::PathBuf;

    fn fp() -> Fingerprint {
        Fingerprint::from_meta(64, 1, TimePrecision::Second)
    }

    #[test]
    fn aton_phrases_unicode_symbols_overflow_and_revocation() {
        let dir = std::env::temp_dir().join(format!("rf-aton-unit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut idx = AtonIndex::open(&dir).unwrap();

        let mut many = String::from("_leading_id trailing_id_ double__under ");
        for i in 0..140 {
            many.push_str(&format!("sym_part_{i} "));
        }
        let batch = vec![
            (PathBuf::from(r"C:\Uni\os.md"), fp(), "mutual exclusion and semaphore notes".into(), 2),
            (PathBuf::from(r"C:\Uni\rev.md"), fp(), "exclusion mutual reversed".into(), 2),
            (PathBuf::from(r"C:\Uni\code.rs"), fp(), "fn search_content_index() { /* Türkçe: dosya arama hızı */ }".into(), 1),
            (PathBuf::from(r"C:\Uni\many.rs"), fp(), many, 1),
        ];
        assert_eq!(idx.upsert_batch("uni", &batch), 4);
        assert_eq!(idx.upsert_batch("priv", &[(PathBuf::from(r"D:\Priv\s.txt"), fp(), "mutual exclusion secret".into(), 1)]), 1);

        // Stale rejected, in-batch duplicate coalesced to highest generation.
        assert_eq!(idx.upsert_text("uni", PathBuf::from(r"C:\Uni\os.md"), fp(), "stale overwrite", 1), IndexStatus::Changed);
        assert_eq!(
            idx.upsert_batch(
                "uni",
                &[
                    (PathBuf::from(r"C:\Uni\dup.md"), fp(), "old_dup_tok".into(), 1),
                    (PathBuf::from(r"C:\Uni\dup.md"), fp(), "new_dup_tok".into(), 5),
                    (PathBuf::from(r"C:\Uni\dup.md"), fp(), "mid_dup_tok".into(), 2),
                ]
            ),
            1
        );

        assert_eq!(idx.search("\"mutual exclusion\"", &["uni".into()], 10).len(), 1);
        assert_eq!(idx.search("search_content_index", &["uni".into()], 10).len(), 1);
        assert_eq!(idx.search("dosya arama", &["uni".into()], 10).len(), 1);
        assert_eq!(idx.search("_leading_id", &["uni".into()], 5).len(), 1);
        assert_eq!(idx.search("trailing_id_", &["uni".into()], 5).len(), 1);
        assert_eq!(idx.search("double__under", &["uni".into()], 5).len(), 1);
        assert_eq!(idx.search("sym_part_139", &["uni".into()], 5).len(), 1);
        assert_eq!(idx.search("new_dup_tok", &["uni".into()], 5).len(), 1);
        assert!(idx.search("old_dup_tok", &["uni".into()], 5).is_empty());

        // Instant snapshot invalidation on permission bump.
        let snap = idx.snapshot();
        let rev = snap.permission_rev();
        idx.bump_permission_rev();
        assert_eq!(snap.search_filtered("mutual", &["uni".into()], 5, rev, true, &|| false), SearchOutcome::Cancelled);

        // Root revocation + compaction + reopen persistence.
        idx.remove_root("priv");
        assert!(idx.search("secret", &["priv".into()], 5).is_empty());
        assert_eq!(idx.doc_count(), 5);
        idx.compact().unwrap();
        assert_eq!(idx.segment_count(), 1);
        drop(idx);

        // Stray .tmp file simulates interrupted write — must reopen cleanly.
        std::fs::write(dir.join("manifest.json.tmp"), b"{corrupt").unwrap();
        let reopened = AtonIndex::open(&dir).unwrap();
        assert_eq!(reopened.doc_count(), 5);
        assert_eq!(reopened.search("\"mutual exclusion\"", &["uni".into()], 5).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn aton_hwm_monotonic_and_corrupt_segment_rejected() {
        let dir = std::env::temp_dir().join(format!("rf-aton-hwm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let max_before;
        {
            let mut idx = AtonIndex::open(&dir).unwrap();
            idx.upsert_text("r", PathBuf::from(r"C:\R\a.txt"), fp(), "alpha", 1);
            max_before = idx.search("alpha", &["r".into()], 5)[0].doc_id;
            idx.remove_root("r");
        }
        {
            let mut idx = AtonIndex::open(&dir).unwrap();
            idx.upsert_text("r", PathBuf::from(r"C:\R\b.txt"), fp(), "alpha", 1);
            let after_id = idx.search("alpha", &["r".into()], 5)[0].doc_id;
            assert!(after_id > max_before, "doc_id {after_id} must exceed {max_before}");
        }
        // Corrupt a byte inside the segment file — verifier must reject cleanly.
        let seg = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .find(|e| e.path().extension().and_then(|s| s.to_str()) == Some("aton"))
            .unwrap()
            .path();
        let mut raw = std::fs::read(&seg).unwrap();
        let mid = raw.len() / 2;
        raw[mid] ^= 0xFF;
        std::fs::write(&seg, raw).unwrap();
        let reopened = AtonIndex::open(&dir).unwrap();
        assert!(matches!(reopened.verify_all(), Err(AtonError::Corrupt(_))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn segment_ranges_cover_0_through_40_without_panic_or_gaps() {
        for total in 0..=40usize {
            for max_b in 1..=8usize {
                let ranges = engine::segment_ranges(total, max_b);
                let mut seen = Vec::new();
                for r in &ranges {
                    assert!(r.start < r.end, "empty range {r:?} for total={total} max_b={max_b}");
                    assert!(r.end <= total, "range {r:?} out of bounds for total={total}");
                    seen.extend(r.clone());
                }
                assert!(ranges.len() <= max_b);
                assert_eq!(seen, (0..total).collect::<Vec<_>>(), "bad partition total={total} max_b={max_b}");
            }
        }
        // Explicitly confirm the previously panicking case: total=5, max_b=4.
        let r5 = engine::segment_ranges(5, 4);
        assert_eq!(r5, vec![0..2, 2..3, 3..4, 4..5]);
    }

    #[test]
    fn aton_filter_refill_past_400_prefix_past_64_and_sidecar_fallback() {
        let dir = std::env::temp_dir().join(format!("rf-aton-v33-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut idx = AtonIndex::open(&dir).unwrap();

        // 450 docs across 5 segments: docs 0..429 live in /blocked/, docs 430..449 live in /allowed/.
        for seg in 0..5usize {
            let mut batch = Vec::new();
            for j in 0..90usize {
                let i = seg * 90 + j;
                let p = if i < 430 {
                    PathBuf::from(format!(r"C:\Root\blocked\f_{i}.txt"))
                } else {
                    PathBuf::from(format!(r"C:\Root\allowed\f_{i}.txt"))
                };
                // Give blocked docs higher term frequency so they rank BEFORE allowed docs!
                let body = if i < 430 {
                    "refilltarget refilltarget refilltarget".to_string()
                } else {
                    format!("refilltarget pfx_{:03}", i - 360)
                };
                batch.push((p, fp(), body, 1));
            }
            assert_eq!(idx.upsert_batch("r", &batch), 90);
        }
        // Add 65 more prefix terms in /allowed/ so `pfx*` exceeds the old 64-term cap (85 total).
        let extra: Vec<_> = (0..65usize)
            .map(|k| (PathBuf::from(format!(r"C:\Root\allowed\p_{k}.txt")), fp(), format!("pfx_{k:03}"), 1))
            .collect();
        assert_eq!(idx.upsert_batch("r", &extra), 65);

        let snap = idx.snapshot();
        let rev = snap.permission_rev();
        let hits = snap
            .search_with_filter(
                "refilltarget",
                &["r".into()],
                20,
                rev,
                &|p| p.to_string_lossy().contains(r"\allowed\"),
                true,
                &|| false,
            )
            .into_hits();
        assert_eq!(hits.len(), 20, "filter refill must find all 20 allowed hits beyond 430 blocked");
        assert!(hits.iter().all(|h| h.path.to_string_lossy().contains(r"\allowed\")));

        let pfx_hits = snap
            .search_with_filter("pfx*", &["r".into()], 200, rev, &|_| true, false, &|| false)
            .into_hits();
        assert_eq!(pfx_hits.len(), 85, "prefix expansion must not truncate silently at 64");

        // Cancellation propagates promptly.
        assert_eq!(
            snap.search_with_filter("refilltarget", &["r".into()], 20, rev, &|_| true, false, &|| true),
            SearchOutcome::Cancelled
        );

        // Corrupt `.paths` sidecar and release writer state — must fall back safely to `.aton`!
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            if e.path().extension().and_then(|s| s.to_str()) == Some("paths") {
                std::fs::write(e.path(), b"ATNP_CORRUPT").unwrap();
            }
        }
        idx.release_writer_state();
        assert_eq!(
            idx.upsert_text("r", PathBuf::from(r"C:\Root\allowed\f_430.txt"), fp(), "refilltarget updated_ok", 2),
            IndexStatus::Indexed
        );
        assert_eq!(idx.search("updated_ok", &["r".into()], 5).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn aton_65k_overflow_cold_targeted_edits_and_prefix_status() {
        let dir = std::env::temp_dir().join(format!("rf-aton-v36-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut idx = AtonIndex::open(&dir).unwrap();

        // A36-03: text_len boundaries 65_534, 65_535, 65_536 round-trip losslessly.
        let s_65534 = format!("ov_a {}", "x".repeat(65_534 - 5));
        let s_65535 = format!("ov_b {}", "y".repeat(65_535 - 5));
        let s_65536 = format!("ov_c {}", "z".repeat(65_536 - 5));
        assert_eq!(s_65534.len(), 65_534);
        assert_eq!(s_65535.len(), 65_535);
        assert_eq!(s_65536.len(), 65_536);
        assert_eq!(
            idx.upsert_batch(
                "r",
                &[
                    (PathBuf::from(r"C:\Ov\a.txt"), fp(), s_65534, 2),
                    (PathBuf::from(r"C:\Ov\b.txt"), fp(), s_65535, 2),
                    (PathBuf::from(r"C:\Ov\c.txt"), fp(), s_65536, 2),
                ],
            ),
            3
        );
        assert_eq!(idx.search("ov_a", &["r".into()], 5).len(), 1);
        assert_eq!(idx.search("ov_b", &["r".into()], 5).len(), 1);
        assert_eq!(idx.search("ov_c", &["r".into()], 5).len(), 1);

        // A37-03: Release writer state so next edits run through targeted `.paths` lookup.
        idx.release_writer_state();
        // Stale generation (1 < 2) MUST be rejected on cold path!
        assert_eq!(
            idx.upsert_text("r", PathBuf::from(r"C:\Ov\c.txt"), fp(), "stale_ov_c", 1),
            IndexStatus::Changed
        );
        assert!(idx.search("stale_ov_c", &["r".into()], 5).is_empty());
        assert_eq!(idx.search("ov_c", &["r".into()], 5).len(), 1);

        // Newer generation (5 > 2) replaces cleanly on cold path without duplicate live rows!
        assert_eq!(
            idx.upsert_text("r", PathBuf::from(r"C:\Ov\c.txt"), fp(), "fresh_ov_c", 5),
            IndexStatus::Indexed
        );
        assert_eq!(idx.doc_count(), 3);
        assert!(idx.search("ov_c", &["r".into()], 5).is_empty());
        assert_eq!(idx.search("fresh_ov_c", &["r".into()], 5).len(), 1);

        // A36-01: search_with_status reports `(outcome, prefix_truncated)` accurately.
        let snap = idx.snapshot();
        let (out, trunc) = snap.search_with_status(
            "fresh_ov_c",
            &["r".into()],
            5,
            snap.permission_rev(),
            &|_| true,
            true,
            4,
            &|| false,
        );
        assert!(!trunc);
        assert_eq!(out.into_hits().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn aton_multilingual_topk_delete_heavy_and_multi_segment_parity() {
        let dir_multi = std::env::temp_dir().join(format!("rf-aton-v39-multi-{}", std::process::id()));
        let dir_single = std::env::temp_dir().join(format!("rf-aton-v39-single-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir_multi);
        let _ = std::fs::remove_dir_all(&dir_single);

        let mut multi = AtonIndex::open(&dir_multi).unwrap();
        let mut single = AtonIndex::open(&dir_single).unwrap();

        // Mixed corpus across 13 segments (multi) vs 1 segment (single).
        let mut all_docs = Vec::new();
        for i in 0..130usize {
            let text = match i % 10 {
                0 => format!("İstanbul ışık ısparta dosya arama rankterm {}", "rankterm ".repeat(i % 4)),
                1 => format!("Deutsch straße übersicht rankterm {}", i),
                2 => format!("café résumé naïve rankterm {}", i),
                3 => format!("emoji 🚀 rocket launch rankterm {}", i),
                4 => format!("中文 文件搜索 快速查找 rankterm {}", i),
                5 => format!("fn _a__b_c_() {{ rankterm(); }} {}", i),
                _ => format!("common filler note rankterm item_{i}"),
            };
            all_docs.push((PathBuf::from(format!(r"C:\M\doc_{i}.txt")), fp(), text, 1u64));
        }
        single.upsert_batch("m", &all_docs);
        for chunk in all_docs.chunks(10) {
            multi.upsert_batch("m", chunk);
        }
        assert_eq!(multi.segment_count(), 13);
        assert_eq!(single.segment_count(), 1);

        // Empty query returns empty cleanly without panic.
        assert!(multi.search("", &["m".into()], 20).is_empty());
        assert!(multi.search("   ", &["m".into()], 20).is_empty());

        // Multilingual & symbol checks.
        assert_eq!(multi.search("istanbul", &["m".into()], 20).len(), 13);
        assert_eq!(multi.search("dosya arama", &["m".into()], 20).len(), 13);
        assert_eq!(multi.search("strasse", &["m".into()], 20).len(), 13);
        assert_eq!(multi.search("文件搜索", &["m".into()], 20).len(), 13);
        assert_eq!(multi.search("_a__b_c_", &["m".into()], 20).len(), 13);

        // Top-K sweep (1, 10, 20, 100): exact same doc_id membership & order across 1 vs 13 segs.
        for k in [1usize, 10, 20, 100] {
            let hm = multi.search("rankterm", &["m".into()], k);
            let hs = single.search("rankterm", &["m".into()], k);
            assert_eq!(hm.len(), k, "multi top-{k} count");
            assert_eq!(hs.len(), k, "single top-{k} count");
            let im: Vec<u64> = hm.iter().map(|h| h.doc_id).collect();
            let is_: Vec<u64> = hs.iter().map(|h| h.doc_id).collect();
            assert_eq!(im, is_, "top-{k} ordering mismatch between 13-seg and 1-seg");
        }

        // Delete-heavy test: add 100 disposable docs in a second root, revoke it, compact, reopen.
        let disp: Vec<_> = (0..100usize)
            .map(|i| (PathBuf::from(format!(r"D:\Tmp\d_{i}.txt")), fp(), format!("disposable_tok_{i} rankterm"), 1u64))
            .collect();
        multi.upsert_batch("tmp", &disp);
        assert_eq!(multi.doc_count(), 230);
        multi.remove_root("tmp");
        assert_eq!(multi.doc_count(), 130);
        assert!(multi.search("disposable_tok_0", &["tmp".into(), "m".into()], 10).is_empty());
        multi.compact().unwrap();
        assert_eq!(multi.segment_count(), 1);
        drop(multi);

        let reopened = AtonIndex::open(&dir_multi).unwrap();
        assert_eq!(reopened.doc_count(), 130);
        assert!(reopened.search("disposable_tok_0", &["tmp".into(), "m".into()], 10).is_empty());
        assert_eq!(reopened.search("rankterm", &["m".into()], 200).len(), 130);

        let _ = std::fs::remove_dir_all(&dir_multi);
        let _ = std::fs::remove_dir_all(&dir_single);
    }

    #[test]
    fn aton_v40_recovery_unsupported_versions_truncation_and_rollback() {
        let base = std::env::temp_dir().join(format!("rf-aton-v40-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("content_aton");
        let tantivy_sibling = base.join("content_tantivy");
        std::fs::create_dir_all(&tantivy_sibling).unwrap();
        std::fs::write(tantivy_sibling.join("sentinel.txt"), b"untouched").unwrap();

        let mut idx = AtonIndex::open(&dir).unwrap();
        assert_eq!(
            idx.upsert_batch(
                "r",
                &[
                    (PathBuf::from(r"C:\V40\a.txt"), fp(), "durable_alpha".into(), 1),
                    (PathBuf::from(r"C:\V40\b.txt"), fp(), "durable_beta".into(), 1),
                ],
            ),
            2
        );
        drop(idx);

        // 1. Unsupported manifest versions (old v4 and future v99) rejected cleanly.
        let mpath = dir.join("manifest.json");
        let saved_manifest = std::fs::read(&mpath).unwrap();
        for bad_v in [4u32, 99u32] {
            let mut m: serde_json::Value = serde_json::from_slice(&saved_manifest).unwrap();
            m["version"] = serde_json::json!(bad_v);
            std::fs::write(&mpath, serde_json::to_vec(&m).unwrap()).unwrap();
            assert!(
                matches!(AtonIndex::open(&dir), Err(AtonError::UnsupportedVersion(v)) if v == bad_v),
                "expected UnsupportedVersion({bad_v})"
            );
        }
        std::fs::write(&mpath, &saved_manifest).unwrap();

        // 2. Truncated segment bytes rejected cleanly without panic or OOB.
        let seg_path = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .find(|e| e.path().extension().and_then(|s| s.to_str()) == Some("aton"))
            .unwrap()
            .path();
        let raw_seg = std::fs::read(&seg_path).unwrap();
        for &cut in &[0usize, 4, 32, 63, raw_seg.len() / 2, raw_seg.len() - 1] {
            let bad = base.join(format!("trunc_{cut}.aton"));
            std::fs::write(&bad, &raw_seg[..cut]).unwrap();
            let opened = segment::SegmentReader::open(&bad);
            assert!(
                opened.is_err() || opened.unwrap().verify_integrity().is_err(),
                "truncated segment ({cut} bytes) must fail verification"
            );
            let _ = std::fs::remove_file(&bad);
        }

        // 3. Stray .tmp files + deleted .paths sidecars recover 100% cleanly.
        std::fs::write(dir.join("seg_999999.aton.tmp"), b"partial").unwrap();
        std::fs::write(dir.join("seg_999999.paths.tmp"), b"partial").unwrap();
        std::fs::write(dir.join("manifest.json.tmp"), b"{broken").unwrap();
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            if e.path().extension().and_then(|s| s.to_str()) == Some("paths") {
                let _ = std::fs::remove_file(e.path());
            }
        }
        let mut recovered = AtonIndex::open(&dir).unwrap();
        assert_eq!(recovered.doc_count(), 2);
        assert_eq!(recovered.search("durable_alpha", &["r".into()], 5).len(), 1);
        assert_eq!(recovered.search("durable_beta", &["r".into()], 5).len(), 1);

        // 4. Simulated manifest write failure leaves in-memory & on-disk generation consistent!
        let _ = std::fs::remove_file(dir.join("manifest.json.tmp"));
        std::fs::create_dir(dir.join("manifest.json.tmp")).unwrap();
        let failed = recovered.upsert_text("r", PathBuf::from(r"C:\V40\c.txt"), fp(), "never_committed", 1);
        assert_eq!(failed, IndexStatus::Changed, "failed manifest save must not claim Indexed");
        assert_eq!(recovered.doc_count(), 2);
        assert!(recovered.search("never_committed", &["r".into()], 5).is_empty());

        // Clear fault and verify retry succeeds idempotently.
        std::fs::remove_dir(dir.join("manifest.json.tmp")).unwrap();
        let ok = recovered.upsert_text("r", PathBuf::from(r"C:\V40\c.txt"), fp(), "committed_after_retry", 1);
        assert_eq!(ok, IndexStatus::Indexed);
        assert_eq!(recovered.doc_count(), 3);
        assert_eq!(recovered.search("committed_after_retry", &["r".into()], 5).len(), 1);

        // 5. Sibling Tantivy namespace untouched throughout.
        assert_eq!(std::fs::read(tantivy_sibling.join("sentinel.txt")).unwrap(), b"untouched");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn aton_v41_direct_merge_parity_overflow_deletes_and_rollback() {
        let base = std::env::temp_dir().join(format!("rf-aton-v41-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dir_merged = base.join("merged");
        let dir_ref = base.join("reference");
        let mut merged = AtonIndex::open(&dir_merged).unwrap();
        let mut reference = AtonIndex::open(&dir_ref).unwrap();

        // Build 22 segments of mixed sizes (some exact multiples of 16, some partial) to exercise
        // BOTH raw 16-doc block copy-through AND partial/deleted block repack in `merge_segments_direct`.
        let mut expected_live = Vec::new();
        for s in 0..22usize {
            let cnt = if s % 3 == 0 { 16 } else { 19 };
            let mut batch = Vec::with_capacity(cnt);
            for j in 0..cnt {
                let id = s * 100 + j;
                let text = if id == 100 {
                    // >65_535 overflow boundary doc surviving merge.
                    format!("overflow_survivor \"mutual exclusion\" {}", "o".repeat(65_540))
                } else if j == 2 && s % 2 == 0 {
                    format!("deleted_only_term_{s} ephemeral_{id}")
                } else {
                    format!(
                        "common_v41 \"mutual exclusion\" straße İstanbul dosya arama 文件搜索 _fn_{}_x {} id_{id}",
                        id % 7,
                        if id % 5 == 0 { "boost boost boost" } else { "plain" }
                    )
                };
                batch.push((PathBuf::from(format!(r"C:\V41\s{s}\doc_{j}.txt")), fp(), text, 1u64));
            }
            merged.upsert_batch("r", &batch);
            if s % 2 == 0 {
                // Replace doc j=2 with newer generation so old `deleted_only_term_{s}` becomes df=0!
                let mut upd = batch[2].clone();
                upd.2 = format!("common_v41 replaced_{s} id_{}", s * 100 + 2);
                upd.3 = 2;
                merged.upsert_batch("r", &[upd.clone()]);
                for (k, d) in batch.into_iter().enumerate() {
                    expected_live.push(if k == 2 { upd.clone() } else { d });
                }
            } else {
                expected_live.extend(batch);
            }
        }
        // Build single-segment reference oracle from the exact same live documents.
        reference.upsert_batch("r", &expected_live);

        // Exercise direct merge (segments > 12).
        assert!(merged.segment_count() > 12);
        assert!(merged.merge_small_segments_if_needed(12).unwrap());
        assert!(merged.segment_count() <= 12);
        merged.verify_all().unwrap();
        assert_eq!(merged.doc_count(), reference.doc_count());

        // Terms belonging exclusively to deleted docs must vanish completely (df == 0 pruned).
        assert!(merged.search("deleted_only_term_0", &["r".into()], 10).is_empty());
        assert!(merged.search("deleted_only_term_2", &["r".into()], 10).is_empty());
        assert_eq!(merged.search("replaced_0", &["r".into()], 10).len(), 1);
        assert_eq!(merged.search("overflow_survivor", &["r".into()], 10).len(), 1);

        // Full membership parity across all live hits (segment-local IDF differs while multi-segment).
        for q in [
            "\"mutual exclusion\"",
            "common_v41",
            "strasse",
            "istanbul",
            "dosya arama",
            "文件搜索",
            "_fn_3_x",
            "boost",
        ] {
            let mut pm: Vec<PathBuf> = merged.search(q, &["r".into()], 500).into_iter().map(|h| h.path).collect();
            let mut pr: Vec<PathBuf> = reference.search(q, &["r".into()], 500).into_iter().map(|h| h.path).collect();
            pm.sort();
            pr.sort();
            assert_eq!(pm, pr, "direct merge membership mismatch for query `{q}`");
        }

        // Fault injection: simulate manifest.json.tmp failure during merge -> must keep old generation!
        let pre_segs = merged.segment_count();
        let pre_docs = merged.doc_count();
        let _ = std::fs::remove_file(dir_merged.join("manifest.json.tmp"));
        std::fs::create_dir(dir_merged.join("manifest.json.tmp")).unwrap();
        let err = merged.merge_small_segments_if_needed(4);
        assert!(err.is_err(), "merge must return Err when manifest save fails");
        assert_eq!(merged.segment_count(), pre_segs);
        assert_eq!(merged.doc_count(), pre_docs);
        assert_eq!(merged.search("overflow_survivor", &["r".into()], 5).len(), 1);

        // Clear fault and verify retry merges cleanly down to 1 segment with exact ordered ranking parity!
        std::fs::remove_dir(dir_merged.join("manifest.json.tmp")).unwrap();
        assert!(merged.merge_small_segments_if_needed(4).unwrap());
        assert!(merged.segment_count() <= 4);
        merged.verify_all().unwrap();
        assert_eq!(merged.doc_count(), pre_docs);
        // Merge remaining segments into 1 segment via direct merge and compare EXACT ordered top-50!
        if merged.segment_count() > 1 {
            assert!(merged.merge_small_segments_if_needed(1).unwrap());
            assert_eq!(merged.segment_count(), 1);
            merged.verify_all().unwrap();
        }
        for q in [
            "\"mutual exclusion\"",
            "common_v41",
            "strasse",
            "istanbul",
            "dosya arama",
            "文件搜索",
            "_fn_3_x",
            "boost",
        ] {
            let hm = merged.search(q, &["r".into()], 50);
            let hr = reference.search(q, &["r".into()], 50);
            let pm: Vec<(PathBuf, u32)> = hm.iter().map(|h| (h.path.clone(), h.score_milli)).collect();
            let pr: Vec<(PathBuf, u32)> = hr.iter().map(|h| (h.path.clone(), h.score_milli)).collect();
            assert_eq!(pm, pr, "1-seg direct merge exact ranking mismatch for query `{q}`");
        }
        drop(merged);

        let reopened = AtonIndex::open(&dir_merged).unwrap();
        reopened.verify_all().unwrap();
        assert_eq!(reopened.doc_count(), pre_docs);
        assert_eq!(reopened.search("overflow_survivor", &["r".into()], 5).len(), 1);
        assert!(reopened.search("deleted_only_term_0", &["r".into()], 5).is_empty());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn aton_v41_compact_live_map_update_and_stream_error_propagation() {
        let base = std::env::temp_dir().join(format!("rf-aton-v41-map-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let mut idx = AtonIndex::open(&base).unwrap();

        // Populate via stream_bounded so CompactLiveMap is materialized and remapped across merges.
        let mut wave = Vec::new();
        for i in 0..400usize {
            wave.push((PathBuf::from(format!(r"C:\Map\f_{i}.txt")), fp(), format!("gen1_tok fkey_{i}"), 2u64));
        }
        assert_eq!(idx.upsert_stream_bounded("r", &wave, 20, 2, 8).unwrap(), 400);
        assert_eq!(idx.doc_count(), 400);

        // Stale update (gen 1 < 2) must be rejected; newer update (gen 5 > 2) must replace without duplicate!
        assert_eq!(idx.upsert_text("r", PathBuf::from(r"C:\Map\f_42.txt"), fp(), "stale_tok_42", 1), IndexStatus::Changed);
        assert_eq!(idx.upsert_text("r", PathBuf::from(r"C:\Map\f_42.txt"), fp(), "fresh_tok_42", 5), IndexStatus::Indexed);
        assert_eq!(idx.doc_count(), 400);
        assert!(idx.search("stale_tok_42", &["r".into()], 5).is_empty());
        assert!(idx.search("fkey_42", &["r".into()], 5).is_empty());
        assert_eq!(idx.search("fresh_tok_42", &["r".into()], 5).len(), 1);

        // Error from merge inside upsert_stream_bounded must propagate instead of being swallowed!
        let _ = std::fs::remove_file(base.join("manifest.json.tmp"));
        std::fs::create_dir(base.join("manifest.json.tmp")).unwrap();
        let res = idx.upsert_stream_bounded(
            "r",
            &[(PathBuf::from(r"C:\Map\fail.txt"), fp(), "never_landed".into(), 1)],
            1,
            2,
            1,
        );
        // Either upsert_wave or merge fails cleanly with Err (never Ok with swallowed error).
        assert!(res.is_err() || idx.search("never_landed", &["r".into()], 5).is_empty());
        std::fs::remove_dir(base.join("manifest.json.tmp")).unwrap();
        let _ = std::fs::remove_dir_all(&base);
    }
}

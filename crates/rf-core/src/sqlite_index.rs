//! HyperSearch 2.0 SQLite FTS5 content-index prototype (`sqlite-fts` feature).
//!
//! Implements [`LexicalIndex`] using a bundled SQLite FTS5 database while
//! keeping the existing filename index untouched. Enforces parameterized
//! queries, BM25 ranking, immediate root revocation and generation fencing.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};

use crate::operation::Fingerprint;
use crate::textindex::{IndexStatus, LexicalIndex, TextHit};

/// SQLite FTS5-backed lexical index implementing [`LexicalIndex`].
pub struct SqliteFtsIndex {
    conn: Connection,
}

impl SqliteFtsIndex {
    /// Opens (or creates) an FTS5 database at `path`.
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    /// Opens an isolated in-memory FTS5 database (tests and benchmarks).
    pub fn open_in_memory() -> rusqlite::Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::init(conn)
    }

    fn init(conn: Connection) -> rusqlite::Result<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS docs_meta (
                 doc_id INTEGER PRIMARY KEY AUTOINCREMENT,
                 root_id TEXT NOT NULL,
                 path TEXT NOT NULL,
                 generation INTEGER NOT NULL,
                 size INTEGER,
                 modified_ms INTEGER,
                 UNIQUE(root_id, path)
             );
             CREATE INDEX IF NOT EXISTS idx_docs_meta_root ON docs_meta(root_id);
             CREATE VIRTUAL TABLE IF NOT EXISTS docs_fts USING fts5(
                 doc_id UNINDEXED,
                 root_id UNINDEXED,
                 path UNINDEXED,
                 text,
                 tokenize='unicode61'
             );",
        )?;
        Ok(Self { conn })
    }

    /// Inserts or updates a batch of documents inside a single SQLite
    /// transaction for fast bulk indexing. Returns the count indexed.
    pub fn upsert_batch(&mut self, root_id: &str, items: &[(PathBuf, Fingerprint, String, u64)]) -> usize {
        let Ok(tx) = self.conn.transaction() else {
            return 0;
        };
        let mut indexed = 0usize;
        for (path, fingerprint, text, generation) in items {
            let path_str = path.to_string_lossy().into_owned();
            let existing: Option<(i64, i64)> = tx
                .query_row(
                    "SELECT doc_id, generation FROM docs_meta WHERE root_id = ?1 AND path = ?2",
                    params![root_id, &path_str],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .unwrap_or(None);
            if let Some((doc_id, old_gen)) = existing {
                if old_gen as u64 > *generation {
                    continue;
                }
                let _ = tx.execute("DELETE FROM docs_fts WHERE doc_id = ?1", params![doc_id]);
                let _ = tx.execute(
                    "UPDATE docs_meta SET generation = ?1, size = ?2, modified_ms = ?3 WHERE doc_id = ?4",
                    params![*generation as i64, fingerprint.size.map(|s| s as i64), fingerprint.modified_ms, doc_id],
                );
                if tx
                    .execute(
                        "INSERT INTO docs_fts (doc_id, root_id, path, text) VALUES (?1, ?2, ?3, ?4)",
                        params![doc_id, root_id, &path_str, text],
                    )
                    .is_ok()
                {
                    indexed += 1;
                }
            } else if tx
                .execute(
                    "INSERT INTO docs_meta (root_id, path, generation, size, modified_ms) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![root_id, &path_str, *generation as i64, fingerprint.size.map(|s| s as i64), fingerprint.modified_ms],
                )
                .is_ok()
            {
                let doc_id = tx.last_insert_rowid();
                if tx
                    .execute(
                        "INSERT INTO docs_fts (doc_id, root_id, path, text) VALUES (?1, ?2, ?3, ?4)",
                        params![doc_id, root_id, &path_str, text],
                    )
                    .is_ok()
                {
                    indexed += 1;
                }
            }
        }
        if tx.commit().is_ok() { indexed } else { 0 }
    }

    /// Escapes user text into a safe FTS5 MATCH expression so arbitrary punctuation
    /// never triggers FTS5 syntax errors or operator injection.
    fn safe_match_query(query: &str) -> Option<String> {
        let terms: Vec<String> = query
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .filter(|t| !t.is_empty())
            .map(|t| {
                if t.chars().count() >= 3 {
                    format!("\"{t}\"*")
                } else {
                    format!("\"{t}\"")
                }
            })
            .collect();
        (!terms.is_empty()).then(|| terms.join(" AND "))
    }
}

impl LexicalIndex for SqliteFtsIndex {
    fn upsert_text(&mut self, root_id: &str, path: PathBuf, fingerprint: Fingerprint, text: &str, generation: u64) -> IndexStatus {
        let path_str = path.to_string_lossy().into_owned();
        let existing: Option<(i64, i64)> = self
            .conn
            .query_row(
                "SELECT doc_id, generation FROM docs_meta WHERE root_id = ?1 AND path = ?2",
                params![root_id, &path_str],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .unwrap_or(None);

        if let Some((doc_id, old_gen)) = existing {
            if old_gen as u64 > generation {
                return IndexStatus::Changed;
            }
            let tx = match self.conn.transaction() {
                Ok(t) => t,
                Err(_) => return IndexStatus::Failed,
            };
            let _ = tx.execute("DELETE FROM docs_fts WHERE doc_id = ?1", params![doc_id]);
            let _ = tx.execute(
                "UPDATE docs_meta SET generation = ?1, size = ?2, modified_ms = ?3 WHERE doc_id = ?4",
                params![generation as i64, fingerprint.size.map(|s| s as i64), fingerprint.modified_ms, doc_id],
            );
            if tx
                .execute(
                    "INSERT INTO docs_fts (doc_id, root_id, path, text) VALUES (?1, ?2, ?3, ?4)",
                    params![doc_id, root_id, &path_str, text],
                )
                .is_err()
            {
                return IndexStatus::Failed;
            }
            return if tx.commit().is_ok() { IndexStatus::Indexed } else { IndexStatus::Failed };
        }

        let tx = match self.conn.transaction() {
            Ok(t) => t,
            Err(_) => return IndexStatus::Failed,
        };
        if tx
            .execute(
                "INSERT INTO docs_meta (root_id, path, generation, size, modified_ms) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![root_id, &path_str, generation as i64, fingerprint.size.map(|s| s as i64), fingerprint.modified_ms],
            )
            .is_err()
        {
            return IndexStatus::Failed;
        }
        let doc_id = tx.last_insert_rowid();
        if tx
            .execute(
                "INSERT INTO docs_fts (doc_id, root_id, path, text) VALUES (?1, ?2, ?3, ?4)",
                params![doc_id, root_id, &path_str, text],
            )
            .is_err()
        {
            return IndexStatus::Failed;
        }
        if tx.commit().is_ok() { IndexStatus::Indexed } else { IndexStatus::Failed }
    }

    fn remove_root(&mut self, root_id: &str) {
        if let Ok(tx) = self.conn.transaction() {
            let _ = tx.execute("DELETE FROM docs_fts WHERE root_id = ?1", params![root_id]);
            let _ = tx.execute("DELETE FROM docs_meta WHERE root_id = ?1", params![root_id]);
            let _ = tx.commit();
        }
    }

    fn search(&self, query: &str, granted_roots: &[String], limit: usize) -> Vec<TextHit> {
        if granted_roots.is_empty() || limit == 0 {
            return Vec::new();
        }
        let Some(fts_query) = Self::safe_match_query(query) else {
            return Vec::new();
        };
        let placeholders: Vec<String> = (0..granted_roots.len()).map(|i| format!("?{}", i + 2)).collect();
        let sql = format!(
            "SELECT doc_id, root_id, path, snippet(docs_fts, 3, '', '', '…', 16), -bm25(docs_fts) AS rank
             FROM docs_fts
             WHERE docs_fts MATCH ?1 AND root_id IN ({})
             ORDER BY rank DESC, path ASC, doc_id ASC
             LIMIT ?{}",
            placeholders.join(", "),
            granted_roots.len() + 2
        );
        let Ok(mut stmt) = self.conn.prepare(&sql) else {
            return Vec::new();
        };
        let mut values: Vec<rusqlite::types::Value> = Vec::with_capacity(granted_roots.len() + 2);
        values.push(fts_query.into());
        for root in granted_roots {
            values.push(root.clone().into());
        }
        values.push((limit as i64).into());
        let rows = stmt.query_map(rusqlite::params_from_iter(values), |row| {
            let doc_id: i64 = row.get(0)?;
            let root_id: String = row.get(1)?;
            let path: String = row.get(2)?;
            let excerpt: String = row.get(3)?;
            let rank: f64 = row.get(4)?;
            Ok(TextHit {
                doc_id: doc_id.max(0) as u64,
                root_id,
                path: PathBuf::from(path),
                score_milli: (rank.max(0.0) * 1000.0).round() as u32,
                excerpt,
            })
        });
        match rows {
            Ok(iter) => iter.filter_map(Result::ok).collect(),
            Err(_) => Vec::new(),
        }
    }

    fn doc_count(&self) -> usize {
        self.conn
            .query_row("SELECT COUNT(*) FROM docs_meta", [], |r| r.get::<_, i64>(0))
            .unwrap_or(0)
            .max(0) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::TimePrecision;
    use crate::textindex::MemoryBm25Index;
    use std::time::Instant;

    #[test]
    fn fts5_ranks_matches_enforces_root_revocation_and_rejects_stale_generations() {
        let mut idx = SqliteFtsIndex::open_in_memory().unwrap();
        let fp = Fingerprint::from_meta(100, 1, TimePrecision::Second);
        assert_eq!(idx.upsert_text("uni", PathBuf::from(r"C:\Uni\os.md"), fp.clone(), "mutual exclusion and semaphore notes", 2), IndexStatus::Indexed);
        assert_eq!(idx.upsert_text("priv", PathBuf::from(r"D:\Priv\secret.txt"), fp.clone(), "semaphore semaphore secret", 1), IndexStatus::Indexed);
        assert_eq!(idx.upsert_text("uni", PathBuf::from(r"C:\Uni\os.md"), fp, "stale overwrite", 1), IndexStatus::Changed);

        let hits = idx.search("mutual exclusion", &["uni".into()], 10);
        assert_eq!(hits.len(), 1);
        assert!(hits[0].excerpt.to_lowercase().contains("mutual"));

        // Safe escaping handles FTS5 punctuation without errors.
        let weird = idx.search("foo:\"bar\" OR (baz*)", &["uni".into()], 10);
        assert!(weird.is_empty());

        // Root revocation removes results immediately.
        assert!(idx.search("secret", &["uni".into()], 10).is_empty());
        idx.remove_root("priv");
        assert_eq!(idx.doc_count(), 1);
        assert!(idx.search("secret", &["priv".into()], 10).is_empty());
    }

    #[test]
    fn upsert_batch_updates_newer_and_skips_stale_generations() {
        let mut idx = SqliteFtsIndex::open_in_memory().unwrap();
        let fp = Fingerprint::from_meta(64, 1, TimePrecision::Second);
        let batch = vec![
            (PathBuf::from(r"C:\Uni\a.md"), fp.clone(), "alpha kernel note".into(), 2),
            (PathBuf::from(r"C:\Uni\b.md"), fp.clone(), "beta scheduler note".into(), 2),
        ];
        assert_eq!(idx.upsert_batch("uni", &batch), 2);
        assert_eq!(idx.doc_count(), 2);

        let mixed = vec![
            (PathBuf::from(r"C:\Uni\a.md"), fp.clone(), "stale overwrite".into(), 1),
            (PathBuf::from(r"C:\Uni\b.md"), fp, "updated deadlock note".into(), 3),
        ];
        assert_eq!(idx.upsert_batch("uni", &mixed), 1);
        assert_eq!(idx.search("alpha", &["uni".into()], 10).len(), 1);
        assert_eq!(idx.search("stale", &["uni".into()], 10).len(), 0);
        assert_eq!(idx.search("deadlock", &["uni".into()], 10).len(), 1);
    }

    #[test]
    fn benchmark_sqlite_fts5_vs_memory_bm25_on_same_corpus() {
        let docs: Vec<(PathBuf, String)> = (0..500)
            .map(|i| {
                let text = if i % 10 == 0 {
                    format!("operating systems lecture {i}: mutual exclusion semaphore mutex deadlock scheduling")
                } else {
                    format!("general document {i}: project notes architecture timeline sync archive verification")
                };
                (PathBuf::from(format!(r"C:\Corpus\doc_{i}.md")), text)
            })
            .collect();
        let fp = Fingerprint::from_meta(128, 1_000, TimePrecision::Second);

        let mut mem = MemoryBm25Index::new();
        let t0 = Instant::now();
        for (p, text) in &docs {
            assert_eq!(mem.upsert_text("bench", p.clone(), fp.clone(), text, 1), IndexStatus::Indexed);
        }
        let mem_ingest = t0.elapsed();
        let t1 = Instant::now();
        let mut mem_hits = 0;
        for _ in 0..50 {
            mem_hits = mem.search("mutual exclusion semaphore", &["bench".into()], 20).len();
        }
        let mem_query = t1.elapsed();

        let mut fts = SqliteFtsIndex::open_in_memory().unwrap();
        let t2 = Instant::now();
        for (p, text) in &docs {
            assert_eq!(fts.upsert_text("bench", p.clone(), fp.clone(), text, 1), IndexStatus::Indexed);
        }
        let fts_ingest = t2.elapsed();
        let t3 = Instant::now();
        let mut fts_hits = 0;
        for _ in 0..50 {
            fts_hits = fts.search("mutual exclusion semaphore", &["bench".into()], 20).len();
        }
        let fts_query = t3.elapsed();

        assert_eq!(mem_hits, 20);
        assert_eq!(fts_hits, 20);
        eprintln!(
            "BENCH 500 docs | mem ingest={mem_ingest:?} 50q={mem_query:?} | fts5 ingest={fts_ingest:?} 50q={fts_query:?}"
        );
    }

    #[test]
    #[ignore = "run in --release for 10k-doc comparison"]
    fn benchmark_sqlite_fts5_vs_memory_bm25_10k_docs() {
        let count = 10_000usize;
        let docs: Vec<(PathBuf, String)> = (0..count)
            .map(|i| {
                let text = if i % 20 == 0 {
                    format!("operating systems lecture {i}: mutual exclusion semaphore mutex deadlock scheduling")
                } else {
                    format!("general document {i}: project notes architecture timeline sync archive verification")
                };
                (PathBuf::from(format!(r"C:\Corpus\doc_{i}.md")), text)
            })
            .collect();
        let fp = Fingerprint::from_meta(128, 1_000, TimePrecision::Second);

        let mut mem = MemoryBm25Index::new();
        let t0 = Instant::now();
        for (p, text) in &docs {
            let _ = mem.upsert_text("bench", p.clone(), fp.clone(), text, 1);
        }
        let mem_ingest = t0.elapsed();
        let mut mem_samples = Vec::with_capacity(100);
        for _ in 0..100 {
            let q0 = Instant::now();
            let hits = mem.search("mutual exclusion semaphore", &["bench".into()], 20);
            assert_eq!(hits.len(), 20);
            mem_samples.push(q0.elapsed());
        }
        mem_samples.sort();
        let t_del_mem = Instant::now();
        mem.remove_root("bench");
        let mem_del = t_del_mem.elapsed();

        let mut fts = SqliteFtsIndex::open_in_memory().unwrap();
        let t2 = Instant::now();
        for (p, text) in &docs {
            let _ = fts.upsert_text("bench", p.clone(), fp.clone(), text, 1);
        }
        let fts_ingest = t2.elapsed();
        let mut fts_samples = Vec::with_capacity(100);
        for _ in 0..100 {
            let q0 = Instant::now();
            let hits = fts.search("mutual exclusion semaphore", &["bench".into()], 20);
            assert_eq!(hits.len(), 20);
            fts_samples.push(q0.elapsed());
        }
        fts_samples.sort();
        let t_del_fts = Instant::now();
        fts.remove_root("bench");
        let fts_del = t_del_fts.elapsed();

        eprintln!(
            "BENCH 10k docs | mem ingest={mem_ingest:?} p50={:?} p95={:?} del={mem_del:?} | fts5 ingest={fts_ingest:?} p50={:?} p95={:?} del={fts_del:?}",
            mem_samples[50], mem_samples[95], fts_samples[50], fts_samples[95]
        );
    }

    #[test]
    #[ignore = "run in --release for HyperSearch 2.0 10k/100k batch speed test"]
    fn benchmark_hypersearch_10k_and_100k_batch() {
        let fp = Fingerprint::from_meta(128, 1_000, TimePrecision::Second);
        let queries = [
            "mutual exclusion semaphore",
            "deadlock scheduling",
            "architecture timeline verification",
        ];

        for count in [10_000usize, 100_000usize] {
            let docs: Vec<(PathBuf, Fingerprint, String, u64)> = (0..count)
                .map(|i| {
                    let text = if i % 20 == 0 {
                        format!("operating systems lecture {i}: mutual exclusion semaphore mutex deadlock scheduling")
                    } else if i % 50 == 0 {
                        format!("rare token hypersearch_needle_{} architecture timeline sync", i % 10)
                    } else {
                        format!("general document {i}: project notes architecture timeline sync archive verification")
                    };
                    (PathBuf::from(format!(r"C:\Corpus\doc_{i}.md")), fp.clone(), text, 1)
                })
                .collect();

            // 1) In-memory BM25
            let mut mem = MemoryBm25Index::new();
            let t0 = Instant::now();
            for (p, f, text, g) in &docs {
                let _ = mem.upsert_text("bench", p.clone(), f.clone(), text, *g);
            }
            let mem_ingest = t0.elapsed();
            let mut mem_samples = Vec::with_capacity(99);
            let mut mem_counts = [0usize; 3];
            for round in 0..33 {
                for (qi, q) in queries.iter().enumerate() {
                    let q0 = Instant::now();
                    let hits = mem.search(q, &["bench".into()], 20);
                    if round == 0 {
                        mem_counts[qi] = hits.len();
                    }
                    mem_samples.push(q0.elapsed());
                }
            }
            mem_samples.sort();
            let t_del_mem = Instant::now();
            mem.remove_root("bench");
            let mem_del = t_del_mem.elapsed();

            // 2) On-disk SQLite FTS5 (WAL) using single-transaction upsert_batch
            let db_path = std::env::temp_dir().join(format!("rf-hs-bench-{count}-{}.db", std::process::id()));
            let _ = std::fs::remove_file(&db_path);
            let _ = std::fs::remove_file(db_path.with_extension("db-wal"));
            let _ = std::fs::remove_file(db_path.with_extension("db-shm"));

            let mut fts = SqliteFtsIndex::open(&db_path).unwrap();
            let t2 = Instant::now();
            let inserted = fts.upsert_batch("bench", &docs);
            let fts_ingest = t2.elapsed();
            assert_eq!(inserted, count);

            let db_bytes = std::fs::metadata(&db_path).map(|m| m.len()).unwrap_or(0)
                + std::fs::metadata(db_path.with_extension("db-wal")).map(|m| m.len()).unwrap_or(0);

            let mut fts_samples = Vec::with_capacity(99);
            let mut fts_counts = [0usize; 3];
            for round in 0..33 {
                for (qi, q) in queries.iter().enumerate() {
                    let q0 = Instant::now();
                    let hits = fts.search(q, &["bench".into()], 20);
                    if round == 0 {
                        fts_counts[qi] = hits.len();
                    }
                    fts_samples.push(q0.elapsed());
                }
            }
            fts_samples.sort();
            assert_eq!(mem_counts, fts_counts, "parity mismatch for {count} docs");

            // Cold reopen + first query
            drop(fts);
            let tc0 = Instant::now();
            let mut fts_cold = SqliteFtsIndex::open(&db_path).unwrap();
            let cold_hits = fts_cold.search("mutual exclusion semaphore", &["bench".into()], 20);
            let cold_open_q = tc0.elapsed();
            assert_eq!(cold_hits.len(), 20);

            let t_del_fts = Instant::now();
            fts_cold.remove_root("bench");
            let fts_del = t_del_fts.elapsed();
            drop(fts_cold);
            let _ = std::fs::remove_file(&db_path);
            let _ = std::fs::remove_file(db_path.with_extension("db-wal"));
            let _ = std::fs::remove_file(db_path.with_extension("db-shm"));

            eprintln!(
                "HS_BENCH {count} docs | mem: ingest={mem_ingest:?} p50={:?} p95={:?} p99={:?} del={mem_del:?} | fts5_wal_batch: ingest={fts_ingest:?} p50={:?} p95={:?} p99={:?} cold_open+q={cold_open_q:?} del={fts_del:?} db={:.2}MB parity={mem_counts:?}",
                mem_samples[mem_samples.len() / 2],
                mem_samples[(mem_samples.len() * 95) / 100],
                mem_samples[(mem_samples.len() * 99) / 100],
                fts_samples[fts_samples.len() / 2],
                fts_samples[(fts_samples.len() * 95) / 100],
                fts_samples[(fts_samples.len() * 99) / 100],
                db_bytes as f64 / (1024.0 * 1024.0),
            );
        }
    }
}

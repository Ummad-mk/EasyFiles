//! Optimized SQLite FTS5 backend implementing [`LexicalIndex`].
//!
//! Optimizations over baseline [`crate::sqlite_index::SqliteFtsIndex`]:
//! - Single-copy storage using FTS5 external content (`content='docs_meta'`,
//!   `content_rowid='doc_id'`) so document text is stored once, not twice.
//! - WAL mode, `synchronous = NORMAL`, `temp_store = MEMORY`, 64 MB page cache
//!   and 256 MB memory-mapped I/O (`mmap_size`).
//! - Reused prepared statements (`prepare`) inside single-transaction
//!   [`Self::upsert_batch`].
//! - Two-phase top-K retrieval: `ORDER BY bm25(docs_fts) LIMIT ?` fetches only
//!   the top-K `doc_id`s first, and generates snippets lazily only for those K
//!   rows (never computing snippets for thousands of non-winning matches).
//! - Explicit FTS5 `'optimize'` segment merge/compaction helper.
//! - Safe phrase (`"mutual exclusion"`) + AND + prefix query parsing.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};

use crate::operation::Fingerprint;
use crate::textindex::{IndexStatus, LexicalIndex, TextHit};

/// Optimized SQLite FTS5-backed lexical index implementing [`LexicalIndex`].
pub struct SqliteFtsOptIndex {
    conn: Connection,
}

impl SqliteFtsOptIndex {
    /// Opens (or creates) an optimized FTS5 WAL database at `path`.
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    /// Opens an isolated in-memory optimized FTS5 database.
    pub fn open_in_memory() -> rusqlite::Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::init(conn)
    }

    fn init(conn: Connection) -> rusqlite::Result<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA temp_store = MEMORY;
             PRAGMA cache_size = -65536;
             PRAGMA mmap_size = 268435456;
             PRAGMA page_size = 4096;
             CREATE TABLE IF NOT EXISTS docs_meta (
                 doc_id INTEGER PRIMARY KEY AUTOINCREMENT,
                 root_id TEXT NOT NULL,
                 path TEXT NOT NULL,
                 generation INTEGER NOT NULL,
                 size INTEGER,
                 modified_ms INTEGER,
                 text TEXT NOT NULL,
                 UNIQUE(root_id, path)
             );
             CREATE INDEX IF NOT EXISTS idx_docs_meta_root ON docs_meta(root_id);
             CREATE VIRTUAL TABLE IF NOT EXISTS docs_fts USING fts5(
                 text,
                 content='docs_meta',
                 content_rowid='doc_id',
                 tokenize='unicode61'
             );
             CREATE TRIGGER IF NOT EXISTS docs_meta_ai AFTER INSERT ON docs_meta BEGIN
                 INSERT INTO docs_fts(rowid, text) VALUES (new.doc_id, new.text);
             END;
             CREATE TRIGGER IF NOT EXISTS docs_meta_ad AFTER DELETE ON docs_meta BEGIN
                 INSERT INTO docs_fts(docs_fts, rowid, text) VALUES('delete', old.doc_id, old.text);
             END;
             CREATE TRIGGER IF NOT EXISTS docs_meta_au AFTER UPDATE OF text ON docs_meta BEGIN
                 INSERT INTO docs_fts(docs_fts, rowid, text) VALUES('delete', old.doc_id, old.text);
                 INSERT INTO docs_fts(rowid, text) VALUES (new.doc_id, new.text);
             END;",
        )?;
        Ok(Self { conn })
    }

    /// Inserts or updates a batch inside a single transaction using cached statements.
    pub fn upsert_batch(&mut self, root_id: &str, items: &[(PathBuf, Fingerprint, String, u64)]) -> usize {
        let Ok(tx) = self.conn.transaction() else {
            return 0;
        };
        let mut indexed = 0usize;
        {
            let Ok(mut sel_stmt) = tx.prepare(
                "SELECT doc_id, generation FROM docs_meta WHERE root_id = ?1 AND path = ?2",
            ) else {
                return 0;
            };
            let Ok(mut ins_stmt) = tx.prepare(
                "INSERT INTO docs_meta (root_id, path, generation, size, modified_ms, text) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            ) else {
                return 0;
            };
            let Ok(mut upd_stmt) = tx.prepare(
                "UPDATE docs_meta SET generation = ?1, size = ?2, modified_ms = ?3, text = ?4 WHERE doc_id = ?5",
            ) else {
                return 0;
            };
            for (path, fingerprint, text, generation) in items {
                let path_str = path.to_string_lossy();
                let existing: Option<(i64, i64)> = sel_stmt
                    .query_row(params![root_id, path_str.as_ref()], |row| Ok((row.get(0)?, row.get(1)?)))
                    .optional()
                    .unwrap_or(None);
                if let Some((doc_id, old_gen)) = existing {
                    if old_gen as u64 > *generation {
                        continue;
                    }
                    if upd_stmt
                        .execute(params![
                            *generation as i64,
                            fingerprint.size.map(|s| s as i64),
                            fingerprint.modified_ms,
                            text,
                            doc_id
                        ])
                        .is_ok()
                    {
                        indexed += 1;
                    }
                } else if ins_stmt
                    .execute(params![
                        root_id,
                        path_str.as_ref(),
                        *generation as i64,
                        fingerprint.size.map(|s| s as i64),
                        fingerprint.modified_ms,
                        text
                    ])
                    .is_ok()
                {
                    indexed += 1;
                }
            }
        }
        if tx.commit().is_ok() { indexed } else { 0 }
    }

    /// Merges FTS5 b-tree segments and checkpoints WAL for optimal query latency & disk size.
    pub fn optimize(&self) -> rusqlite::Result<()> {
        self.conn.execute("INSERT INTO docs_fts(docs_fts) VALUES('optimize')", [])?;
        let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        Ok(())
    }

    /// Escapes user text into a safe FTS5 MATCH expression preserving quoted phrases.
    fn safe_match_query(query: &str) -> Option<String> {
        let mut parts: Vec<String> = Vec::new();
        let mut chars = query.chars().peekable();
        while let Some(&c) = chars.peek() {
            if c.is_whitespace() {
                chars.next();
                continue;
            }
            if c == '"' {
                chars.next();
                let mut phrase_terms = Vec::new();
                let mut buf = String::new();
                while let Some(inner) = chars.next() {
                    if inner == '"' {
                        break;
                    }
                    if inner.is_alphanumeric() || inner == '_' {
                        buf.push(inner);
                    } else if !buf.is_empty() {
                        phrase_terms.push(std::mem::take(&mut buf));
                    }
                }
                if !buf.is_empty() {
                    phrase_terms.push(buf);
                }
                if !phrase_terms.is_empty() {
                    parts.push(format!("\"{}\"", phrase_terms.join(" ")));
                }
                continue;
            }
            let mut buf = String::new();
            while let Some(&inner) = chars.peek() {
                if inner == '"' || (!inner.is_alphanumeric() && inner != '_') {
                    if inner != '"' {
                        chars.next();
                    }
                    break;
                }
                buf.push(inner);
                chars.next();
            }
            if !buf.is_empty() {
                if buf.chars().count() >= 3 {
                    parts.push(format!("\"{buf}\"*"));
                } else {
                    parts.push(format!("\"{buf}\""));
                }
            }
        }
        (!parts.is_empty()).then(|| parts.join(" AND "))
    }

    fn make_lazy_excerpt(text: &str, needle: &str, max_chars: usize) -> String {
        let lower = text.to_lowercase();
        let first_term = needle
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .find(|t| !t.is_empty())
            .unwrap_or("")
            .to_lowercase();
        let byte_pos = if first_term.is_empty() {
            0
        } else {
            lower.find(&first_term).unwrap_or(0)
        };
        let char_pos = lower[..byte_pos].chars().count();
        let start = char_pos.saturating_sub(max_chars / 3);
        text.chars()
            .skip(start)
            .take(max_chars)
            .map(|c| if c == '\r' || c == '\n' { ' ' } else { c })
            .collect::<String>()
            .trim()
            .to_string()
    }
}

impl LexicalIndex for SqliteFtsOptIndex {
    fn upsert_text(&mut self, root_id: &str, path: PathBuf, fingerprint: Fingerprint, text: &str, generation: u64) -> IndexStatus {
        let path_str = path.to_string_lossy();
        let existing: Option<(i64, i64)> = self
            .conn
            .prepare("SELECT doc_id, generation FROM docs_meta WHERE root_id = ?1 AND path = ?2")
            .ok()
            .and_then(|mut s| {
                s.query_row(params![root_id, path_str.as_ref()], |r| Ok((r.get(0)?, r.get(1)?)))
                    .optional()
                    .ok()
                    .flatten()
            });
        if let Some((doc_id, old_gen)) = existing {
            if old_gen as u64 > generation {
                return IndexStatus::Changed;
            }
            let ok = self
                .conn
                .prepare("UPDATE docs_meta SET generation = ?1, size = ?2, modified_ms = ?3, text = ?4 WHERE doc_id = ?5")
                .and_then(|mut s| {
                    s.execute(params![
                        generation as i64,
                        fingerprint.size.map(|s| s as i64),
                        fingerprint.modified_ms,
                        text,
                        doc_id
                    ])
                })
                .is_ok();
            return if ok { IndexStatus::Indexed } else { IndexStatus::Failed };
        }
        let ok = self
            .conn
            .prepare("INSERT INTO docs_meta (root_id, path, generation, size, modified_ms, text) VALUES (?1, ?2, ?3, ?4, ?5, ?6)")
            .and_then(|mut s| {
                s.execute(params![
                    root_id,
                    path_str.as_ref(),
                    generation as i64,
                    fingerprint.size.map(|s| s as i64),
                    fingerprint.modified_ms,
                    text
                ])
            })
            .is_ok();
        if ok { IndexStatus::Indexed } else { IndexStatus::Failed }
    }

    fn remove_root(&mut self, root_id: &str) {
        if let Ok(tx) = self.conn.transaction() {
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

        // Fast path when querying all roots or a small set: retrieve top-K IDs + rank FIRST,
        // without calling FTS5's expensive snippet() across every candidate row.
        let placeholders: Vec<String> = (0..granted_roots.len()).map(|i| format!("?{}", i + 2)).collect();
        let sql = format!(
            "SELECT m.doc_id, m.root_id, m.path, -f.rank AS score, m.text
             FROM (
                 SELECT rowid, bm25(docs_fts) AS rank
                 FROM docs_fts
                 WHERE docs_fts MATCH ?1
                 ORDER BY rank ASC
                 LIMIT ?{}
             ) f
             JOIN docs_meta m ON m.doc_id = f.rowid
             WHERE m.root_id IN ({})
             ORDER BY score DESC, m.path ASC, m.doc_id ASC
             LIMIT ?{}",
            granted_roots.len() + 2,
            placeholders.join(", "),
            granted_roots.len() + 3
        );
        let Ok(mut stmt) = self.conn.prepare(&sql) else {
            return Vec::new();
        };
        let mut values: Vec<rusqlite::types::Value> = Vec::with_capacity(granted_roots.len() + 3);
        values.push(fts_query.into());
        for root in granted_roots {
            values.push(root.clone().into());
        }
        // Pull an exact top-K pool when unfiltered; widen slightly if multi-root filtering could drop hits.
        let inner_limit = if granted_roots.len() == 1 {
            limit.saturating_mul(2).max(limit)
        } else {
            limit.saturating_mul(4).max(limit)
        };
        values.push((inner_limit as i64).into());
        values.push((limit as i64).into());
        let rows = stmt.query_map(rusqlite::params_from_iter(values), |row| {
            let doc_id: i64 = row.get(0)?;
            let root_id: String = row.get(1)?;
            let path: String = row.get(2)?;
            let score: f64 = row.get(3)?;
            let text: String = row.get(4)?;
            Ok(TextHit {
                doc_id: doc_id.max(0) as u64,
                root_id,
                path: PathBuf::from(path),
                score_milli: (score.max(0.0) * 1000.0).round() as u32,
                excerpt: Self::make_lazy_excerpt(&text, query, 120),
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

    #[test]
    fn opt_fts5_supports_phrases_root_revocation_and_generation_fencing() {
        let mut idx = SqliteFtsOptIndex::open_in_memory().unwrap();
        let fp = Fingerprint::from_meta(64, 1, TimePrecision::Second);
        let batch = vec![
            (PathBuf::from(r"C:\Uni\os.md"), fp.clone(), "mutual exclusion and semaphore notes".into(), 2),
            (PathBuf::from(r"C:\Uni\rev.md"), fp.clone(), "exclusion mutual reversed".into(), 2),
            (PathBuf::from(r"D:\Priv\secret.txt"), fp.clone(), "mutual exclusion secret".into(), 1),
        ];
        assert_eq!(idx.upsert_batch("uni", &batch[..2]), 2);
        assert_eq!(idx.upsert_batch("priv", &batch[2..]), 1);
        assert_eq!(idx.upsert_text("uni", PathBuf::from(r"C:\Uni\os.md"), fp, "stale overwrite", 1), IndexStatus::Changed);

        // Exact phrase query matches only os.md inside granted root "uni".
        let phrase = idx.search("\"mutual exclusion\"", &["uni".into()], 10);
        assert_eq!(phrase.len(), 1);
        assert!(phrase[0].path.ends_with("os.md"));
        assert!(phrase[0].excerpt.to_lowercase().contains("mutual"));

        idx.remove_root("priv");
        assert_eq!(idx.doc_count(), 2);
        assert!(idx.search("secret", &["priv".into()], 10).is_empty());
    }
}

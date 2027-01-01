//! Unified portable ATON analyzer (AT-08).
//!
//! Single source of truth for indexing and querying:
//! - Preserves Unicode words (Turkish `İ`/`ı`, German `ß`, accents, CJK).
//! - Emits **both** component words AND exact underscore-joined code symbols
//!   (e.g. `search_content_index`, `_leading_id`, `trailing_id_`, `double__under`)
//!   with **no 128-symbol truncation cap**, so code and phrase queries share one
//!   clean posting model.
//! - Zero-allocation ASCII fast path for plain lowercase ASCII tokens.

use crate::entry::fold_case;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub term: String,
    pub position: u32,
}

/// Normalizes a token into its canonical matching key (folds Turkish `İ`/`ı` via `fold_case`
/// and German `ß`/`ẞ` to `ss` without altering filename search's `entry::fold_case`).
#[inline]
pub fn normalize_term(raw: &str) -> String {
    if raw.is_ascii() {
        raw.to_ascii_lowercase()
    } else {
        let folded = fold_case(raw);
        if folded.contains('ß') || folded.contains('ẞ') {
            folded.replace(['ß', 'ẞ'], "ss")
        } else {
            folded
        }
    }
}

/// Writes the normalized matching key of `raw` into `out` (reusing its buffer).
#[inline]
pub fn normalize_term_into(raw: &str, out: &mut String) {
    out.clear();
    if raw.is_ascii() {
        out.reserve(raw.len());
        for &b in raw.as_bytes() {
            out.push(b.to_ascii_lowercase() as char);
        }
    } else {
        let folded = fold_case(raw);
        if folded.contains('ß') || folded.contains('ẞ') {
            for ch in folded.chars() {
                if ch == 'ß' || ch == 'ẞ' {
                    out.push_str("ss");
                } else {
                    out.push(ch);
                }
            }
        } else {
            out.push_str(&folded);
        }
    }
}

/// Zero-per-token-allocation streaming tokenizer invoking `emit(term, position)`.
/// Reuses `scratch` across every token in the document.
pub fn analyze_document_cb(
    text: &str,
    scratch: &mut String,
    mut emit: impl FnMut(&str, u32),
) -> u32 {
    let mut pos = 0u32;
    for chunk in text.split(|c: char| !c.is_alphanumeric() && c != '_') {
        if chunk.is_empty() {
            continue;
        }
        if !chunk.contains('_') {
            normalize_term_into(chunk, scratch);
            emit(scratch.as_str(), pos);
            pos = pos.saturating_add(1);
            continue;
        }
        if !chunk.chars().any(|c| c.is_alphanumeric()) {
            continue;
        }
        let start_pos = pos;
        normalize_term_into(chunk, scratch);
        emit(scratch.as_str(), start_pos);
        let mut emitted_part = false;
        for part in chunk.split('_') {
            if part.is_empty() {
                continue;
            }
            normalize_term_into(part, scratch);
            emit(scratch.as_str(), pos);
            pos = pos.saturating_add(1);
            emitted_part = true;
        }
        if !emitted_part {
            pos = pos.saturating_add(1);
        }
    }
    pos
}

/// Tokenizes `text` into positioned normalized terms for indexing.
///
/// Component alphanumeric words advance `position` sequentially (preserving
/// exact phrase adjacency across punctuation and underscores). Any symbol
/// containing `_` (with at least one alphanumeric char) is additionally emitted
/// at the same starting position as its literal folded identifier, guaranteeing
/// exact symbol lookups without any per-document cap.
pub fn analyze_document(text: &str) -> (Vec<Token>, u32) {
    let mut tokens: Vec<Token> = Vec::with_capacity((text.len() / 6).clamp(8, 256));
    let mut scratch = String::with_capacity(32);
    let doc_len = analyze_document_cb(text, &mut scratch, |term, position| {
        tokens.push(Token {
            term: term.to_owned(),
            position,
        });
    });
    (tokens, doc_len)
}

/// Parsed ATON query clause produced from raw user text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryClause {
    Term { term: String, prefix: bool },
    Phrase(Vec<String>),
}

/// Parses a query string into term, prefix (trailing token only) and quoted phrase clauses.
pub fn parse_query_clauses(raw: &str) -> Vec<QueryClause> {
    let mut raw_items: Vec<(bool, String)> = Vec::new();
    let mut chars = raw.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
            continue;
        }
        if c == '"' {
            chars.next();
            let mut phrase = String::new();
            while let Some(inner) = chars.next() {
                if inner == '"' {
                    break;
                }
                phrase.push(inner);
            }
            if !phrase.trim().is_empty() {
                raw_items.push((true, phrase));
            }
            continue;
        }
        let mut buf = String::new();
        while let Some(&inner) = chars.peek() {
            if inner == '"' || inner.is_whitespace() {
                break;
            }
            buf.push(inner);
            chars.next();
        }
        if !buf.is_empty() {
            raw_items.push((false, buf));
        }
    }

    let last_idx = raw_items.len().saturating_sub(1);
    let mut out = Vec::with_capacity(raw_items.len());
    for (idx, (is_phrase, text)) in raw_items.into_iter().enumerate() {
        if is_phrase {
            let parts: Vec<String> = text
                .split(|c: char| !c.is_alphanumeric())
                .filter(|p| !p.is_empty())
                .map(normalize_term)
                .collect();
            if parts.len() == 1 {
                out.push(QueryClause::Term { term: parts[0].clone(), prefix: false });
            } else if parts.len() > 1 {
                out.push(QueryClause::Phrase(parts));
            }
            continue;
        }
        for chunk in text.split(|c: char| !c.is_alphanumeric() && c != '_') {
            if chunk.is_empty() || !chunk.chars().any(|c| c.is_alphanumeric()) {
                continue;
            }
            if chunk.contains('_') {
                // Exact literal identifier match — single O(1) dictionary term!
                out.push(QueryClause::Term { term: normalize_term(chunk), prefix: false });
            } else {
                let norm = normalize_term(chunk);
                let prefix = idx == last_idx && norm.chars().count() >= 3;
                out.push(QueryClause::Term { term: norm, prefix });
            }
        }
    }
    out
}

//! Type-to-select helper (shared by the sidebar's folder tree). Pure; the clock is a parameter.

use rf_core::entry::fold_case;

pub const WINDOW_MS: u64 = 900;

#[derive(Debug, Clone, Default)]
pub struct TypeSelect {
    text: String,
    last_ms: Option<u64>,
}

impl TypeSelect {
    pub fn key<T: PartialEq + Clone>(&mut self, ch: &str, now_ms: u64, items: &[(T, String)], cursor: Option<&T>) -> Option<T> {
        if ch.is_empty() || ch.chars().any(char::is_control) || items.is_empty() {
            return None;
        }
        let fresh = self.last_ms.is_none_or(|t| now_ms.saturating_sub(t) > WINDOW_MS);
        if fresh {
            self.text.clear();
        }
        self.text.push_str(&fold_case(ch));
        self.last_ms = Some(now_ms);
        let first = self.text.chars().next()?;
        let single_repeat = self.text.chars().count() > 1 && self.text.chars().all(|c| c == first);
        let needle = if single_repeat { first.to_string() } else { self.text.clone() };
        let at = cursor.and_then(|c| items.iter().position(|(id, _)| id == c));
        let n = items.len();
        let start = match at {
            Some(c) if fresh || single_repeat => c + 1,
            Some(c) => c,
            None => 0,
        };
        (0..n).map(|k| &items[(start + k) % n]).find(|(_, name)| fold_case(name).starts_with(&needle)).map(|(id, _)| id.clone())
    }

    pub fn typing(&self, now_ms: u64) -> bool {
        !self.text.is_empty() && self.last_ms.is_some_and(|t| now_ms.saturating_sub(t) <= WINDOW_MS)
    }

    pub fn reset(&mut self) {
        self.text.clear();
        self.last_ms = None;
    }
}

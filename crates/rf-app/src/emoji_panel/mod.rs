//! The packed data is also tested on hosts without the Windows keyboard layer.

pub(crate) mod data;
mod coverage;
mod search;
mod history;
#[cfg(windows)]
mod grid;
#[cfg(windows)]
mod query;
#[cfg(windows)]
mod host;
#[cfg(windows)]
mod view;
#[cfg(windows)]
mod tabs;

#[cfg(windows)]
pub(crate) use host::{cancel, key, settings_changed, toggle};

pub(crate) fn search_emoji(query: &str) -> Vec<(String, String)> {
    let Some(index) = data::cached(rf_i18n::active().code()) else { return Vec::new() };
    search::find(&index, query).into_iter().take(12).filter_map(|id| {
        let emoji = index.entries().get(id)?;
        let (local, _) = index.words(id)?;
        Some((emoji.sequence.to_string(), local.name.to_string()))
    }).collect()
}

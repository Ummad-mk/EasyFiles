//! Minimal compatibility helpers for emoji and clipboard panels after shell-host removal.

use gpui::App;

pub fn emoji_enabled(cx: &App) -> bool {
    cx.try_global::<crate::settings::Settings>().is_some_and(|s| s.emoji_panel)
}

pub fn history_enabled(cx: &App) -> bool {
    cx.try_global::<crate::settings::Settings>().is_some_and(|s| s.quick_search_clipboard)
}

pub fn history_changed(cx: &mut App) {
    crate::quick_search::refresh_clipboard(cx);
}

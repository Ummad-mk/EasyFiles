//! Minimal compatibility helpers for emoji and clipboard panels after shell-host removal.

use gpui::App;

pub fn emoji_enabled(cx: &App) -> bool {
    cx.try_global::<crate::settings::Settings>().is_some_and(|s| s.emoji_panel)
}

pub fn history_enabled(_cx: &App) -> bool {
    false
}

pub fn history_changed(_cx: &mut App) {}

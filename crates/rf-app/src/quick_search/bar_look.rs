//! HyperSearch's "bar" look (Settings > HyperSearch, off by default): a narrow card with large round corners that opens in the
//! upper part of the screen, with the field visible from its first frame.
//!
//! What is searched, the keys and the rows' actions are the ordinary HyperSearch's (`quick_search.rs`). Here are the measures, the
//! opening motion (pure: the time is an argument) and the small pieces only this look draws.

use std::ops::Range;

use rf_ui::{FluentBuilder as _, h_flex, v_flex};
use gpui::*;

use crate::theme::Palette;

pub const WIDTH: f32 = 620.;
/// The transparent band around the card: room for its shadow, for the drop above it and for the spring's overshoot.
pub const MARGIN: f32 = 44.;
pub const FIELD_H: f32 = 54.;
pub const FOOTER_H: f32 = 28.;
pub const RADIUS: f32 = 22.;
pub const ROW_RADIUS: f32 = 10.;
/// Where the card's top edge is, as a part of the work area's height. The top edge stays there: the list grows below the field.
const TOP: f32 = 0.28;
/// What stays free between the card and the work area's edges.
const GAP: f32 = 16.;
/// The list scrolls from this height on.
pub const LIST_MAX: f32 = 452.;
/// A bar moved far down still has this much height for its results.
const LEAST_H: f32 = 280.;

/// The card's top left corner and its greatest height in a work area (x, y, w, h, logical px), `moved` (right, down) from its
/// own place by the user and never out of the work area.
pub fn place(work: [f32; 4], moved: [f32; 2]) -> (f32, f32, f32) {
    let [left, top, w, h] = work;
    let within = |v: f32, low: f32, high: f32| v.min(high).max(low);
    let x = within(left + (w - WIDTH) / 2. + moved[0], left + GAP, left + w - GAP - WIDTH);
    let y = within(top + h * TOP + moved[1], top + GAP, top + h - GAP - LEAST_H);
    (x, y, (top + h - GAP - y).max(200.))
}

// ---------------------------------------------------------------------------------------------
// The opening motion

pub const OPEN_MS: f32 = 220.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    dy: f32,
    opacity: f32,
}

pub fn opening(ms: f32) -> Option<Shape> {
    if ms >= OPEN_MS {
        return None;
    }
    let t = (ms.max(0.) / OPEN_MS).clamp(0., 1.);
    let remaining = 1. - crate::op_hud::spring_crit(t);
    Some(Shape { dy: -6. * remaining, opacity: 1. - 0.14 * remaining })
}

// ---------------------------------------------------------------------------------------------
// The matched letters

/// Where the typed text is in `title` (byte ranges), folded as the search folds it: the whole query if it is there, else each of
/// its words. Nothing is marked in a title found another way (by its initials or its path).
pub fn matched(title: &str, query: &str) -> Vec<Range<usize>> {
    // folded letter by letter, so that a place in the folded text leads back to the title (one letter may fold to several)
    let mut folded = String::new();
    let mut from: Vec<Range<usize>> = Vec::new();
    for (i, c) in title.char_indices() {
        let end = i + c.len_utf8();
        let f = super::fold(c.encode_utf8(&mut [0; 4]));
        from.extend(std::iter::repeat_n(i..end, f.len()));
        folded.push_str(&f);
    }
    let q = super::fold(query.trim());
    let find = |what: &str| folded.find(what).map(|i| from[i].start..from[i + what.len() - 1].end);
    if q.is_empty() {
        return Vec::new();
    }
    if let Some(r) = find(&q) {
        return vec![r];
    }
    let words: Option<Vec<_>> = q.split_whitespace().map(find).collect();
    let mut found = words.unwrap_or_default();
    found.sort_by_key(|r| r.start);
    let mut out: Vec<Range<usize>> = Vec::new();
    for r in found {
        match out.last_mut() {
            Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
            _ => out.push(r),
        }
    }
    out
}

pub fn title(text: SharedString, query: &str, p: &Palette) -> impl IntoElement {
    let mark = HighlightStyle { color: Some(p.accent), font_weight: Some(FontWeight::BOLD), ..Default::default() };
    let marks: Vec<_> = matched(&text, query).into_iter().map(|r| (r, mark)).collect();
    div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).truncate().child(StyledText::new(text).with_highlights(marks))
}

// ---------------------------------------------------------------------------------------------
// Pieces

/// The card's own ground: this look has no system material (Windows rounds a window with one at 8 px only).
pub fn fill(p: &Palette) -> Hsla {
    let mut c = p.card_bg;
    c.a = 1.;
    c
}

pub fn shadow() -> Vec<BoxShadow> {
    vec![
        BoxShadow::new(px(0.), px(16.), hsla(0., 0., 0., 0.42)).blur_radius(px(36.)),
        BoxShadow::new(px(0.), px(2.), hsla(0., 0., 0., 0.24)).blur_radius(px(8.)),
    ]
}

/// The tile behind a drawn icon (files and apps bring a picture of their own).
pub fn tile(p: &Palette) -> Hsla {
    p.accent.opacity(0.10)
}

/// Subtle status pill indicating the experimental ATON content engine is active.
pub fn aton_badge(p: &Palette, compact: bool) -> impl IntoElement {
    let label: SharedString = if compact { "ATON".into() } else { crate::t!("ATON destekli").into() };
    h_flex()
        .id("qs-aton-badge")
        .flex_shrink_0()
        .gap(px(5.))
        .items_center()
        .px(px(6.))
        .py(px(1.5))
        .rounded_full()
        .bg(p.accent.opacity(0.08))
        .border_1()
        .border_color(p.accent.opacity(0.20))
        .text_size(px(10.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.text_secondary)
        .tooltip(|_, cx| rf_ui::tooltip::label(crate::t!("ATON destekli"), cx))
        .child(div().size(px(5.)).flex_shrink_0().rounded_full().bg(p.accent))
        .child(label)
}

/// Renders a compact keyboard-shortcut hint: a subtle `<kbd>` cap plus plain action text.
pub fn hint_pair(text: SharedString, p: &Palette) -> impl IntoElement {
    let raw = text.to_string();
    let cap = |k: String| {
        div()
            .px(px(5.))
            .py(px(1.))
            .rounded(px(4.))
            .bg(p.text.opacity(0.07))
            .border_1()
            .border_color(p.text.opacity(0.12))
            .text_size(px(10.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(p.text_secondary)
            .child(k)
    };
    if let Some((key, label)) = raw.split_once(": ") {
        h_flex()
            .flex_shrink_0()
            .gap(px(5.))
            .items_center()
            .child(cap(key.to_string()))
            .child(div().text_size(px(10.5)).text_color(p.text_tertiary).child(label.to_string()))
            .into_any_element()
    } else {
        cap(raw).into_any_element()
    }
}

pub fn footer(shortcut: String, hints: Vec<SharedString>, aton_active: bool, p: &Palette) -> impl IntoElement {
    h_flex()
        .h(px(FOOTER_H + 4.))
        .flex_shrink_0()
        .px_4()
        .gap_2()
        .items_center()
        .border_t_1()
        .border_color(p.divider)
        .bg(p.text.opacity(0.02))
        .text_size(px(10.))
        .text_color(p.text_tertiary)
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .flex_shrink_0()
                        .px(px(6.))
                        .py(px(1.5))
                        .rounded(px(5.))
                        .bg(p.text.opacity(0.07))
                        .border_1()
                        .border_color(p.text.opacity(0.11))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_secondary)
                        .child(shortcut),
                )
                .when(aton_active, |d| d.child(aton_badge(p, true))),
        )
        .children(hints.into_iter().map(|h| hint_pair(h, p)))
}

pub fn card(shape: Option<Shape>, p: &Palette, content: AnyElement) -> Div {
    let shape = shape.unwrap_or(Shape { dy: 0., opacity: 1. });
    v_flex()
        .relative()
        .overflow_hidden()
        .bg(fill(p))
        .border_1()
        .border_color(p.accent.opacity(0.28))
        .shadow(shadow())
        .ml(px(MARGIN))
        .mt(px(MARGIN + shape.dy))
        .w(px(WIDTH))
        .rounded(px(RADIUS))
        .opacity(shape.opacity)
        .child(content)
}

#[cfg(test)]
mod tests {
    use super::{GAP, LEAST_H, OPEN_MS, WIDTH, matched, opening, place};

    #[test]
    fn the_card_opens_in_the_upper_middle_and_leaves_the_lower_edge_free() {
        let (x, y, max_h) = place([100., 0., 1920., 1000.], [0., 0.]);
        assert_eq!((x, y), (100. + (1920. - WIDTH) / 2., 280.));
        assert_eq!(y + max_h, 984.);
    }

    #[test]
    fn a_moved_card_keeps_its_place_and_stays_on_the_screen() {
        let work = [100., 0., 1920., 1000.];
        let (x0, y0, _) = place(work, [0., 0.]);
        let (x, y, _) = place(work, [-40., 25.]);
        assert_eq!((x, y), (x0 - 40., y0 + 25.));
        // moved on a larger screen
        let (x, y, max_h) = place(work, [9000., 9000.]);
        assert_eq!((x + WIDTH, y + max_h), (2020. - GAP, 1000. - GAP));
        assert!(max_h >= LEAST_H);
        let (x, y, _) = place(work, [-9000., -9000.]);
        assert_eq!((x, y), (100. + GAP, GAP));
    }

    #[test]
    fn the_search_field_is_visible_from_the_first_frame() {
        let first = opening(0.).unwrap();
        assert!(first.opacity > 0.8 && first.dy >= -6.);
        let last = opening(OPEN_MS - 1.).unwrap();
        assert!(last.opacity > 0.99 && last.dy.abs() < 1.);
        assert_eq!(opening(OPEN_MS), None);
    }

    #[test]
    fn the_typed_letters_are_marked_whatever_their_case_and_accents() {
        let shown = |t: &str, q: &str| matched(t, q).into_iter().map(|r| t[r].to_string()).collect::<Vec<_>>();
        assert_eq!(shown("Screen brightness", "BRI"), ["bri"]);
        assert_eq!(shown("Şarkılar", "sarki"), ["Şarkı"]);
        assert_eq!(shown("Report of March", "march rep"), ["Rep", "March"]);
        assert_eq!(shown("Visual Studio Code", "vsc"), Vec::<String>::new());
        assert_eq!(shown("Notes", "  "), Vec::<String>::new());
        assert_eq!(shown("İstanbul 😀 plan", "plan"), ["plan"]);
    }
}

//! Apple-HIG-inspired floating Action Pill HUD for file operations (Cut, Copy, Paste, Move, Delete).
//!
//! Replaces the flat 4 px line in the bottom status bar with a translucent floating pill that:
//! - Launches immediately on trigger (zero I/O wait),
//! - Uses a critically damped spring (`damping = 1.0`) for enter/exit and a gentle momentum
//!   spring (`damping = 0.80`) for the completion checkmark pop,
//! - Is fully interruptible (a new action bumps `epoch` and retargets cleanly in-place),
//! - Always honors `crate::settings::animations()` and `cx.reduce_motion()`.

use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use gpui::*;
use rf_core::transfer as xfer;
use rf_ui::{FluentBuilder as _, Icon, IconName as L, h_flex, tokens::icon, v_flex};

use crate::status_center::{OpPhase, OpView, Ops};
use crate::t;
use crate::theme::Palette;

/// How long a transient Cut / Copy / Paste / Done pill stays visible before gliding out.
const PULSE_HOLD: Duration = Duration::from_millis(1450);
const DONE_HOLD: Duration = Duration::from_millis(1250);
/// Enter / exit spring response times (Apple HIG fluid defaults).
const ENTER_MS: u64 = 340;
const EXIT_MS: u64 = 240;
const EXIT_LEAD_MS: u64 = 240;
const SHIMMER_MS: u64 = 1150;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpKind {
    Copy,
    Cut,
    Paste,
    Move,
    Delete,
    Recycle,
}

impl OpKind {
    fn icon(self) -> L {
        match self {
            Self::Copy => L::Copy,
            Self::Cut => L::Scissors,
            Self::Paste => L::ClipboardPaste,
            Self::Move => L::FolderInput,
            Self::Delete | Self::Recycle => L::Trash,
        }
    }

    fn color(self, p: &Palette) -> Hsla {
        match self {
            Self::Copy => p.accent,
            Self::Cut => rgb(0xFF9F0A).into(),
            Self::Paste => rgb(0x30D158).into(),
            Self::Move => rgb(0x0A84FF).into(),
            Self::Delete => p.danger,
            Self::Recycle => rgb(0xFF6961).into(),
        }
    }

    fn past_label(self) -> &'static str {
        match self {
            Self::Copy => t!("Kopyalandı"),
            Self::Cut => t!("Kesildi"),
            Self::Paste => t!("Yapıştırılıyor"),
            Self::Move => t!("Taşınıyor"),
            Self::Delete => t!("Siliniyor"),
            Self::Recycle => t!("Siliniyor"),
        }
    }

    /// Infer operation kind from a Status Center title when no explicit `notify()` call recorded it.
    fn from_title(title: &str) -> Option<Self> {
        let low = title.to_lowercase();
        if low.starts_with("kalıcı olarak sil") || low.starts_with("permanently delet") || low.starts_with("siliniyor") || low.starts_with("deleting") {
            Some(Self::Delete)
        } else if low.starts_with("geri dönüşüm") || low.starts_with("moving to recycle") || low.starts_with("recycl") {
            Some(Self::Recycle)
        } else if low.starts_with("taşınıyor") || low.starts_with("moving") {
            Some(Self::Move)
        } else if low.starts_with("kopyalanıyor") || low.starts_with("copying") {
            Some(Self::Copy)
        } else if low.starts_with("yapıştır") || low.starts_with("pasting") {
            Some(Self::Paste)
        } else {
            None
        }
    }
}

#[derive(Clone)]
struct Transient {
    epoch: u64,
    kind: OpKind,
    title: String,
    subtitle: Option<String>,
    started: Instant,
    hold: Duration,
}

#[derive(Default)]
struct HudState {
    epoch: u64,
    transient: Option<Transient>,
    /// Last seen active Status Center op so we can show a crisp completion checkmark pop.
    last_op: Option<(u64, OpKind, String)>,
}

static STATE: LazyLock<Mutex<HudState>> = LazyLock::new(Default::default);

/// Analytic critically damped spring (`damping = 1.0`) mapped to `t` in `0.0..=1.0`
/// (reaches ~99.5% of target smoothly with zero overshoot).
pub(crate) fn spring_crit(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let x = t * 7.5;
    let raw = 1.0 - (1.0 + x) * (-x).exp();
    let end = 1.0 - (1.0 + 7.5f32) * (-7.5f32).exp();
    (raw / end).clamp(0.0, 1.0)
}

/// Gentle underdamped momentum spring (`damping ≈ 0.78`) reserved strictly for the completion
/// checkmark pop (matches Apple HIG rule: bounce only on momentum/celebration accents).
pub(crate) fn spring_pop(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let omega = 9.0f32;
    let zeta = 0.72f32;
    let wd = omega * (1.0 - zeta * zeta).sqrt();
    let env = (-zeta * omega * t).exp();
    let raw = 1.0 - env * ((wd * t).cos() + (zeta * omega / wd) * (wd * t).sin());
    if t >= 1.0 { 1.0 } else { raw.clamp(0.0, 1.18) }
}

/// Trigger an immediate floating Action Pill for Cut, Copy, Paste, or completion feedback.
pub fn notify(kind: OpKind, count: usize, subtitle: Option<String>, cx: &mut App) {
    let title = if count > 0 {
        format!("{} · {}", kind.past_label(), crate::i18n::items(count))
    } else {
        kind.past_label().to_string()
    };
    push_transient(kind, title, subtitle, PULSE_HOLD, cx);
}

fn push_transient(kind: OpKind, title: String, subtitle: Option<String>, hold: Duration, cx: &mut App) {
    let epoch = {
        let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
        st.epoch = st.epoch.wrapping_add(1);
        let e = st.epoch;
        st.transient = Some(Transient { epoch: e, kind, title, subtitle, started: Instant::now(), hold });
        e
    };
    cx.refresh_windows();
    // Schedule a repaint right as the hold expires so the pill clears cleanly even if idle.
    let wait = hold + Duration::from_millis(40);
    cx.spawn(async move |cx| {
        cx.background_executor().timer(wait).await;
        let _ = cx.update(|cx| {
            let mut clear = false;
            if let Ok(mut st) = STATE.lock()
                && st.transient.as_ref().is_some_and(|t| t.epoch == epoch && t.started.elapsed() >= t.hold)
            {
                st.transient = None;
                clear = true;
            }
            if clear {
                cx.refresh_windows();
            }
        });
    })
    .detach();
}

/// Whether the floating HUD is currently showing an active Copy / Move / Delete operation
/// (used by the bottom status bar to avoid duplicating the flat 4 px line underneath).
pub(crate) fn covers_op(ops: &Entity<Ops>, window: AnyWindowHandle, cx: &App) -> bool {
    let views = ops.read(cx).views_for(window, &crate::workspace::browser_windows(cx));
    let briefs: Vec<xfer::Brief> = views.iter().map(|v| v.brief).collect();
    match xfer::strip_pick(&briefs) {
        xfer::Strip::Running { index, .. } => {
            let v = &views[index];
            v.question.is_none() && OpKind::from_title(&v.title).is_some()
        }
        _ => false,
    }
}

/// Subtle per-operation icon entrance offset following the semantic gesture direction.
fn icon_entry_offset(kind: OpKind, rest: f32) -> (f32, f32) {
    match kind {
        OpKind::Copy => (0.0, -5.0 * rest),    // lift settle
        OpKind::Cut => (-6.0 * rest, 0.0),    // quick snip slide
        OpKind::Paste => (0.0, -9.0 * rest),  // drop into place
        OpKind::Move => (-12.0 * rest, 0.0),  // horizontal glide
        OpKind::Delete | OpKind::Recycle => (0.0, 6.0 * rest), // sink/discard
    }
}

fn icon_badge(kind: OpKind, color: Hsla, done: bool, epoch: u64, animate: bool) -> AnyElement {
    let base = div()
        .size(px(28.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(color.opacity(0.16))
        .border_1()
        .border_color(color.opacity(0.35));

    if done {
        let check = Icon::new(L::Check).size(icon::SM).text_color(color);
        if animate {
            return base
                .child(check)
                .with_animation(("hud-check", epoch as usize), Animation::new(Duration::from_millis(320)), |el, t| {
                    let s = spring_pop(t);
                    el.opacity(t.clamp(0.0, 1.0)).mt(px(4.0 * (1.0 - s)))
                })
                .into_any_element();
        }
        return base.child(check).into_any_element();
    }

    let glyph = Icon::new(kind.icon()).size(icon::SM).text_color(color);
    if animate {
        base.child(glyph)
            .with_animation(("hud-icon", epoch as usize), Animation::new(Duration::from_millis(ENTER_MS)), move |el, t| {
                let rest = 1.0 - spring_crit(t);
                let (dx, dy) = icon_entry_offset(kind, rest);
                el.ml(px(dx)).mt(px(dy)).opacity(t.clamp(0.25, 1.0))
            })
            .into_any_element()
    } else {
        base.child(glyph).into_any_element()
    }
}

fn fluid_progress(p: &Palette, frac: Option<f32>, color: Hsla, paused: bool, animate: bool) -> AnyElement {
    let f = frac.map_or(0.28, |f| f.clamp(0.03, 1.0));
    let track = div()
        .relative()
        .h(px(6.))
        .w(px(148.))
        .flex_shrink_0()
        .overflow_hidden()
        .rounded_full()
        .bg(p.pressed);

    let fill_color = if paused { p.text_tertiary } else { color };
    let fill = div()
        .relative()
        .h_full()
        .rounded_full()
        .bg(fill_color)
        .w(relative(f))
        .overflow_hidden();

    let bar = if animate && !paused {
        // Specular traveling shimmer sweep inside the active progress fill.
        let shimmer = div()
            .absolute()
            .top_0()
            .bottom_0()
            .w(px(36.))
            .bg(rgb(0xFFFFFF).opacity(0.28))
            .rounded_full()
            .with_animation("hud-shimmer", Animation::new(Duration::from_millis(SHIMMER_MS)).repeat(), |el, t| {
                let x = -40.0 + t * 195.0;
                el.left(px(x))
            });
        track.child(fill.child(shimmer))
    } else {
        track.child(fill)
    };
    bar.into_any_element()
}

fn pill_shell(p: &Palette, accent: Hsla) -> Div {
    h_flex()
        .gap_3()
        .pl_2p5()
        .pr_3()
        .py_2()
        .items_center()
        .rounded(px(18.))
        .bg(p.card_bg.opacity(0.95))
        .border_1()
        .border_color(accent.opacity(0.38))
        .shadow_lg()
}

fn small_btn(id: impl Into<ElementId>, p: &Palette, glyph: L, tip: &'static str, on_click: impl Fn(&mut Window, &mut App) + 'static) -> AnyElement {
    div()
        .id(id)
        .size(px(24.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .text_color(p.text_secondary)
        .cursor_pointer()
        .tooltip(move |_, cx| rf_ui::tooltip::label(tip, cx))
        .hover(|s| s.bg(p.pressed).text_color(p.text))
        .child(Icon::new(glyph).size(icon::XS))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            on_click(window, cx);
        })
        .into_any_element()
}

/// Renders the floating Apple-style Action Pill centered above the bottom edge.
pub(crate) fn render(
    ops: &Entity<Ops>,
    p: &Palette,
    show_statusbar: bool,
    picker: bool,
    window: AnyWindowHandle,
    cx: &App,
) -> Option<AnyElement> {
    if picker {
        return None;
    }
    let animate = crate::settings::animations() && !cx.reduce_motion();
    let bottom = if show_statusbar { 44.0 } else { 18.0 };

    // 1. Live active Copy / Move / Delete / Recycle operation from Status Center takes priority.
    let views = ops.read(cx).views_for(window, &crate::workspace::browser_windows(cx));
    let briefs: Vec<xfer::Brief> = views.iter().map(|v| v.brief).collect();
    if let xfer::Strip::Running { index, others } = xfer::strip_pick(&briefs) {
        let v: &OpView = &views[index];
        if v.question.is_none()
            && let Some(kind) = OpKind::from_title(&v.title)
        {
            if let Ok(mut st) = STATE.lock() {
                st.last_op = Some((v.id, kind, v.title.clone()));
            }
            let color = if v.paused { p.text_tertiary } else { kind.color(p) };
            let pct = v.frac.map(|f| crate::i18n::pct(f * 100.0)).unwrap_or_default();
            let subtitle = v.pace.speed.filter(|s| *s >= 1.0).map(crate::transfer_view::speed_text);
            let id = v.id;
            let ops_open = ops.clone();
            let ops_pause = ops.clone();
            let ops_cancel = ops.clone();
            let pill = pill_shell(p, color)
                .id(("op-hud-live", id as usize))
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| {
                    let owner = window.window_handle();
                    ops_open.update(cx, |o, cx| o.show_center(owner, cx));
                })
                .child(icon_badge(kind, color, false, id, animate))
                .child(
                    v_flex()
                        .min_w(px(148.))
                        .max_w(px(280.))
                        .gap_1()
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .whitespace_nowrap()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text)
                                        .child(if v.paused { format!("{} · {}", v.words, t!("Duraklatıldı")) } else { v.words.clone() }),
                                )
                                .when(!pct.is_empty(), |d| {
                                    d.child(div().text_xs().text_color(p.text_secondary).child(pct))
                                }),
                        )
                        .child(fluid_progress(p, v.frac, color, v.paused, animate))
                        .when_some(subtitle, |d, s| {
                            let label = if others > 0 { format!("{s} · +{others}") } else { s };
                            d.child(div().text_xs().text_color(p.text_tertiary).child(label))
                        }),
                )
                .when(!v.cloud_transfer, |d| {
                    d.child(small_btn(
                        ("hud-pause", id as usize),
                        p,
                        if v.paused { L::Play } else { L::Pause },
                        if v.paused { t!("Devam et") } else { t!("Duraklat") },
                        move |_, cx| ops_pause.update(cx, |o, cx| o.toggle_pause(id, cx)),
                    ))
                })
                .child(small_btn(
                    ("hud-cancel", id as usize),
                    p,
                    L::X,
                    t!("İptal"),
                    move |_, cx| ops_cancel.update(cx, |o, cx| o.cancel_op(id, cx)),
                ));

            let body = if animate {
                pill.with_animation(("hud-live-in", id as usize), Animation::new(Duration::from_millis(ENTER_MS)), |el, t| {
                    let s = spring_crit(t);
                    el.opacity(t.clamp(0.0, 1.0)).mb(px(-16.0 * (1.0 - s)))
                })
                .into_any_element()
            } else {
                pill.into_any_element()
            };

            return Some(
                div()
                    .absolute()
                    .bottom(px(bottom))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(body)
                    .into_any_element(),
            );
        }
    }

    // 2. If a tracked operation just finished, turn it into a sleek completion checkmark pill.
    let finished_done = {
        let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((op_id, kind, _)) = st.last_op.clone() {
            if let Some(v) = views.iter().find(|v| v.id == op_id) {
                match v.phase {
                    OpPhase::Done => {
                        st.last_op = None;
                        st.epoch = st.epoch.wrapping_add(1);
                        let e = st.epoch;
                        let tr = Transient {
                            epoch: e,
                            kind,
                            title: t!("Tamamlandı").to_string(),
                            subtitle: Some(v.words.clone()),
                            started: Instant::now(),
                            hold: DONE_HOLD,
                        };
                        st.transient = Some(tr);
                    }
                    OpPhase::Failed(_) | OpPhase::Cancelled => {
                        st.last_op = None;
                    }
                    OpPhase::Running => {}
                }
            }
        }
        st.transient.clone().filter(|tr| tr.started.elapsed() < tr.hold)
    };

    let tr = finished_done?;
    let elapsed = tr.started.elapsed();
    let is_done = tr.title == t!("Tamamlandı");
    let color = if is_done { rgb(0x30D158).into() } else { tr.kind.color(p) };
    let remaining_ms = tr.hold.saturating_sub(elapsed).as_millis() as u64;
    let exiting = animate && remaining_ms <= EXIT_LEAD_MS;

    let pill = pill_shell(p, color)
        .id(("op-hud-tr", tr.epoch as usize))
        .child(icon_badge(tr.kind, color, is_done, tr.epoch, animate))
        .child(
            v_flex()
                .max_w(px(260.))
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text)
                        .whitespace_nowrap()
                        .child(tr.title),
                )
                .when_some(tr.subtitle, |d, s| {
                    d.child(
                        div()
                            .text_xs()
                            .text_color(p.text_secondary)
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(s),
                    )
                }),
        );

    let body = if exiting {
        pill.with_animation(("hud-tr-out", tr.epoch as usize), Animation::new(Duration::from_millis(EXIT_MS)), |el, t| {
            let s = spring_crit(t);
            el.opacity(1.0 - s).mb(px(-14.0 * s))
        })
        .into_any_element()
    } else if animate {
        pill.with_animation(("hud-tr-in", tr.epoch as usize), Animation::new(Duration::from_millis(ENTER_MS)), |el, t| {
            let s = spring_crit(t);
            el.opacity(t.clamp(0.0, 1.0)).mb(px(-16.0 * (1.0 - s)))
        })
        .into_any_element()
    } else {
        pill.into_any_element()
    };

    Some(
        div()
            .absolute()
            .bottom(px(bottom))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(body)
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn critically_damped_spring_is_monotonic_and_bounded() {
        assert_eq!(spring_crit(0.0), 0.0);
        assert_eq!(spring_crit(1.0), 1.0);
        let mut prev = 0.0;
        for i in 1..=20 {
            let v = spring_crit(i as f32 / 20.0);
            assert!(v >= prev && v <= 1.0001, "spring_crit stepped from {prev} to {v}");
            prev = v;
        }
    }

    #[test]
    fn momentum_spring_has_gentle_overshoot_and_settles() {
        assert_eq!(spring_pop(0.0), 0.0);
        assert_eq!(spring_pop(1.0), 1.0);
        let peak = (0..=40).map(|i| spring_pop(i as f32 / 40.0)).fold(0.0f32, f32::max);
        assert!(peak > 1.0 && peak <= 1.18, "expected gentle pop overshoot, got {peak}");
    }

    #[test]
    fn classifies_operation_titles() {
        assert_eq!(OpKind::from_title("Kopyalanıyor: a.txt → dest"), Some(OpKind::Copy));
        assert_eq!(OpKind::from_title("Taşınıyor: a.txt → dest"), Some(OpKind::Move));
        assert_eq!(OpKind::from_title("Kalıcı olarak siliniyor: a.txt"), Some(OpKind::Delete));
        assert_eq!(OpKind::from_title("Geri dönüşüm kutusuna taşınıyor: a.txt"), Some(OpKind::Recycle));
        assert_eq!(OpKind::from_title("Copying: a.txt → dest"), Some(OpKind::Copy));
        assert_eq!(OpKind::from_title("Deleting: a.txt"), Some(OpKind::Delete));
        assert_eq!(OpKind::from_title("Random notice"), None);
    }
}

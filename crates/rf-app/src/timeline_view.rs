//! EasyTimeline history window: opened from Status Center when `timeline_enabled`
//! is on. Reads `timeline.jsonl` off the UI thread and displays paged operation
//! headers with expandable item records (showing actual collision-renamed destinations).

use std::collections::HashSet;
use std::path::PathBuf;

use gpui::*;
use rf_core::timeline::{ItemRecord, OpKind, OperationHeader, TimelineStore, Transition};
use rf_ui::{FluentBuilder as _, Icon, IconName as L, h_flex, scrollable, tokens::icon, v_flex};

use crate::t;
use crate::theme::{self, Palette};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Move,
    Copy,
    RenameBatch,
    Recycle,
    NeedsReview,
}

fn journal_path() -> Option<PathBuf> {
    crate::settings::local_data_dir().map(|d| d.join("timeline").join("timeline.jsonl"))
}

fn kind_label(kind: OpKind) -> &'static str {
    match kind {
        OpKind::Move => t!("Taşıma"),
        OpKind::Copy => t!("Kopyalama"),
        OpKind::Rename => t!("Yeniden adlandırma"),
        OpKind::RenameBatch => t!("Toplu adlandırma"),
        OpKind::Create => t!("Oluşturma"),
        OpKind::Recycle => t!("Silme"),
        OpKind::Archive => t!("Arşiv"),
        OpKind::Organize => t!("Düzenleme"),
        OpKind::Resume => t!("Devam"),
        OpKind::Undo => t!("Geri alma"),
        OpKind::Redo => t!("Yineleme"),
    }
}

fn transition_label(tr: Transition) -> &'static str {
    match tr {
        Transition::Intent => t!("Başlatıldı"),
        Transition::Applied => t!("Uygulandı"),
        Transition::Verified => t!("Doğrulandı"),
        Transition::Completed => t!("Tamamlandı"),
        Transition::Unapplied => t!("Uygulanmadı"),
        Transition::NeedsReview => t!("İncelenmeli"),
        Transition::Deferred => t!("Ertelendi"),
        Transition::Failed => t!("Hata"),
    }
}

fn load_snapshot() -> (Vec<OperationHeader>, std::collections::HashMap<u64, Vec<ItemRecord>>, Option<String>) {
    let Some(path) = journal_path() else {
        return (Vec::new(), std::collections::HashMap::new(), None);
    };
    let Ok(store) = TimelineStore::open(&path) else {
        return (Vec::new(), std::collections::HashMap::new(), None);
    };
    let headers: Vec<OperationHeader> = store.page_headers(0, 100).into_iter().cloned().collect();
    let mut items_by_op = std::collections::HashMap::new();
    for h in &headers {
        let rows: Vec<ItemRecord> = store.page_items(h.id, 0, 100).into_iter().cloned().collect();
        items_by_op.insert(h.id, rows);
    }
    let redacted = store.export_redacted_json().ok();
    (headers, items_by_op, redacted)
}

pub struct TimelineView {
    loading: bool,
    headers: Vec<OperationHeader>,
    items_by_op: std::collections::HashMap<u64, Vec<ItemRecord>>,
    redacted_json: Option<String>,
    expanded: HashSet<u64>,
    filter: Filter,
    focus: FocusHandle,
}

impl TimelineView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut view = Self {
            loading: true,
            headers: Vec::new(),
            items_by_op: std::collections::HashMap::new(),
            redacted_json: None,
            expanded: HashSet::new(),
            filter: Filter::All,
            focus,
        };
        view.reload(cx);
        view
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        let task = cx.background_spawn(async move { load_snapshot() });
        cx.spawn(async move |this, cx| {
            let (headers, items_by_op, redacted_json) = task.await;
            let _ = this.update(cx, |v, cx| {
                v.headers = headers;
                v.items_by_op = items_by_op;
                v.redacted_json = redacted_json;
                v.loading = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn copy_redacted_summary(&self, cx: &mut Context<Self>) {
        if let Some(json) = &self.redacted_json {
            cx.write_to_clipboard(ClipboardItem::new_string(json.clone()));
        }
    }

    fn toggle_op(&mut self, id: u64, cx: &mut Context<Self>) {
        if !self.expanded.remove(&id) {
            self.expanded.insert(id);
        }
        cx.notify();
    }

    fn filtered_headers(&self) -> Vec<&OperationHeader> {
        self.headers
            .iter()
            .filter(|h| match self.filter {
                Filter::All => true,
                Filter::Move => h.kind == OpKind::Move,
                Filter::Copy => h.kind == OpKind::Copy,
                Filter::RenameBatch => h.kind == OpKind::RenameBatch,
                Filter::Recycle => h.kind == OpKind::Recycle,
                Filter::NeedsReview => self
                    .items_by_op
                    .get(&h.id)
                    .is_some_and(|rows| rows.iter().any(|r| matches!(r.transition, Transition::NeedsReview | Transition::Deferred | Transition::Failed))),
            })
            .collect()
    }
}

pub fn open(cx: &mut App) {
    static OPENING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if OPENING.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    let bounds = WindowBounds::centered(None, size(px(760.), px(520.)), cx);
    let options = WindowOptions {
        window_bounds: Some(bounds),
        window_min_size: Some(size(px(480.), px(320.))),
        window_background: crate::theme::cleartype_material(WindowBackgroundAppearance::MicaBackdrop),
        ..rf_ui::title_bar::window_options()
    };
    let opened = cx.open_window(options, |window, cx| {
        window.set_window_title(t!("İşlem geçmişi"));
        cx.new(|cx| TimelineView::new(window, cx))
    });
    cx.spawn(async move |_| {
        let _ = opened.await;
        OPENING.store(false, std::sync::atomic::Ordering::Release);
    })
    .detach();
}

impl Render for TimelineView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::for_window(window);
        let headers = self.filtered_headers();
        let chip = |id: &'static str, label: &'static str, f: Filter| {
            let active = self.filter == f;
            div()
                .id(id)
                .px_2p5()
                .py_1()
                .rounded(theme::RADIUS_SM)
                .text_xs()
                .cursor_pointer()
                .border_1()
                .border_color(if active { p.accent } else { p.border })
                .when(active, |d| d.bg(p.accent).text_color(p.accent_text))
                .when(!active, |d| d.bg(p.hover).text_color(p.text_secondary))
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.filter = f;
                    cx.notify();
                }))
                .child(label)
        };

        let body: AnyElement = if self.loading {
            div().flex_1().flex().items_center().justify_center().text_sm().text_color(p.text_secondary).child(t!("Yükleniyor…")).into_any_element()
        } else if headers.is_empty() {
            v_flex()
                .flex_1()
                .p_6()
                .items_center()
                .justify_center()
                .gap_2()
                .text_center()
                .child(Icon::new(L::Clock).size(px(22.)).text_color(p.text_tertiary))
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(p.text).child(t!("Kayıtlı işlem yok")))
                .child(div().max_w(px(460.)).text_xs().text_color(p.text_secondary).child(t!("Dosyalarınız bu araç açıkken taşındığında, kopyalandığında veya yeniden adlandırıldığında burada listelenir.")))
                .child(
                    div()
                        .mt_1()
                        .px_3()
                        .py_1p5()
                        .rounded(theme::RADIUS_SM)
                        .border_1()
                        .border_color(p.border)
                        .bg(p.text.opacity(0.03))
                        .text_xs()
                        .text_color(p.text_tertiary)
                        .child(t!("Örnek: Rapor.pdf → Arşiv\\Rapor (2).pdf (çakışma korumalı)")),
                )
                .into_any_element()
        } else {
            let rows: Vec<AnyElement> = headers
                .into_iter()
                .map(|h| {
                    let id = h.id;
                    let is_open = self.expanded.contains(&id);
                    let detail_rows: Vec<AnyElement> = if is_open {
                        self.items_by_op
                            .get(&id)
                            .map(|items| {
                                let mut out: Vec<AnyElement> = items
                                    .iter()
                                    .map(|item| {
                                        let from = item.before.native_path.as_ref().map(|x| x.display().to_string()).unwrap_or_default();
                                        let to = item
                                            .actual_after
                                            .as_ref()
                                            .or(item.expected_after.as_ref())
                                            .and_then(|r| r.native_path.as_ref())
                                            .map(|x| x.display().to_string())
                                            .unwrap_or_default();
                                        h_flex()
                                            .px_4()
                                            .py_1()
                                            .gap_2()
                                            .text_xs()
                                            .text_color(p.text_secondary)
                                            .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(format!("{from} → {to}")))
                                            .child(div().flex_shrink_0().text_color(p.text_tertiary).child(transition_label(item.transition)))
                                            .into_any_element()
                                    })
                                    .collect();
                                let inv = rf_core::timeline::plan_inverses(items, &|_| rf_core::timeline::InverseCheck::Ready);
                                let cycles = inv.iter().filter(|x| x.use_two_phase_temp).count();
                                let alt = inv.iter().filter(|x| x.restore_elsewhere_suggested).count();
                                if !inv.is_empty() {
                                    let note = if cycles > 0 {
                                        format!("{}: {} · {}: {cycles}", t!("Geri alma önizleme"), inv.len(), t!("İki aşamalı"))
                                    } else if alt > 0 {
                                        format!("{}: {} · {}: {alt}", t!("Geri alma önizleme"), inv.len(), t!("Başka klasöre"))
                                    } else {
                                        format!("{}: {}", t!("Geri alma önizleme"), inv.len())
                                    };
                                    out.push(
                                        div()
                                            .px_4()
                                            .py_1()
                                            .border_t_1()
                                            .border_color(p.divider)
                                            .text_xs()
                                            .text_color(p.text_tertiary)
                                            .child(note)
                                            .into_any_element(),
                                    );
                                }
                                out
                            })
                            .unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    v_flex()
                        .rounded(theme::RADIUS_SM)
                        .border_1()
                        .border_color(p.border)
                        .child(
                            h_flex()
                                .id(("tl-op", id as usize))
                                .px_3()
                                .py_2()
                                .gap_2()
                                .items_center()
                                .cursor_pointer()
                                .hover(|s| s.bg(p.hover))
                                .on_click(cx.listener(move |v, _, _, cx| v.toggle_op(id, cx)))
                                .child(Icon::new(if is_open { L::ChevronDown } else { L::ChevronRight }).size(icon::XS).text_color(p.text_secondary))
                                .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(format!("#{id} · {}", kind_label(h.kind))))
                                .child(div().flex_1())
                                .child(div().text_xs().text_color(p.text_secondary).child(format!("{}/{}", h.done, h.total))),
                        )
                        .children(detail_rows)
                        .into_any_element()
                })
                .collect();
            let list = v_flex().gap_2().p_3().children(rows);
            scrollable::Vertical {
                id: "tl-scroll".into(),
                max_height: px(420.),
                content: list,
                mode: crate::folder_view::scrollbar_mode(),
            }
            .into_any_element()
        };

        v_flex()
            .id("timeline-root")
            .size_full()
            .bg(p.content_bg)
            .text_color(p.text)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|_, ev: &KeyDownEvent, window, _| {
                if ev.keystroke.key == "escape" {
                    window.remove_window();
                }
            }))
            .child(
                h_flex()
                    .px_4()
                    .py_3()
                    .gap_2()
                    .items_center()
                    .border_b_1()
                    .border_color(p.divider)
                    .child(Icon::new(L::Clock).size(icon::MD).text_color(p.text_secondary))
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(t!("İşlem geçmişi")))
                    .child(div().flex_1())
                    .when(self.redacted_json.is_some(), |d| {
                        d.child(
                            div()
                                .id("tl-copy-redacted")
                                .px_2p5()
                                .py_1()
                                .rounded(theme::RADIUS_SM)
                                .border_1()
                                .border_color(p.border)
                                .text_xs()
                                .cursor_pointer()
                                .hover(|s| s.bg(p.hover))
                                .on_click(cx.listener(|v, _, _, cx| v.copy_redacted_summary(cx)))
                                .child(t!("Özeti kopyala")),
                        )
                    })
                    .child(
                        div()
                            .id("tl-refresh")
                            .px_2p5()
                            .py_1()
                            .rounded(theme::RADIUS_SM)
                            .border_1()
                            .border_color(p.border)
                            .text_xs()
                            .cursor_pointer()
                            .hover(|s| s.bg(p.hover))
                            .on_click(cx.listener(|v, _, _, cx| v.reload(cx)))
                            .child(t!("Yenile")),
                    )
                    .child(theme::close_window_button("tl-close", &p)),
            )
            .child(
                h_flex()
                    .px_4()
                    .py_2()
                    .gap_2()
                    .border_b_1()
                    .border_color(p.divider)
                    .child(chip("tl-f-all", t!("Tümü"), Filter::All))
                    .child(chip("tl-f-move", t!("Taşıma"), Filter::Move))
                    .child(chip("tl-f-copy", t!("Kopyalama"), Filter::Copy))
                    .child(chip("tl-f-rnb", t!("Toplu adlandırma"), Filter::RenameBatch))
                    .child(chip("tl-f-rec", t!("Silme"), Filter::Recycle))
                    .child(chip("tl-f-review", t!("İncelenmeli"), Filter::NeedsReview)),
            )
            .child(body)
    }
}

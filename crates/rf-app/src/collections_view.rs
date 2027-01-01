//! EasyCollections manager window (CL-01..CL-04): loads and saves versioned
//! reference-only collections off the UI thread via `rf_core::collections::CollectionFile`.
//! Refuses writes when a newer schema opens read-only.

use std::path::PathBuf;

use gpui::*;
use rf_core::collections::{COLLECTION_VERSION, Collection, CollectionFile, CollectionKind};
use rf_ui::input::InputState;
use rf_ui::{FluentBuilder as _, Icon, IconName as L, h_flex, scrollable, tokens::icon, v_flex};

use crate::t;
use crate::theme::{self, Palette};

pub struct CollectionsView {
    name_input: Entity<InputState>,
    query_input: Entity<InputState>,
    loading: bool,
    read_only: bool,
    file: CollectionFile,
    error: Option<String>,
    focus: FocusHandle,
}

fn store_path() -> Option<PathBuf> {
    crate::settings::app_dir().map(|d| d.join("collections").join("collections.json"))
}

impl CollectionsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name_input = cx.new(|cx| InputState::new(window, cx).placeholder(t!("Koleksiyon adı")));
        let query_input = cx.new(|cx| InputState::new(window, cx).placeholder("ext:pdf"));
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut view = Self {
            name_input,
            query_input,
            loading: true,
            read_only: false,
            file: CollectionFile::default(),
            error: None,
            focus,
        };
        view.reload(cx);
        view
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        let task = cx.background_spawn(async move {
            let Some(path) = store_path() else {
                return Ok((CollectionFile::default(), false));
            };
            CollectionFile::load(&path).map(|l| (l.file, l.read_only)).map_err(|e| e.to_string())
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |v, cx| {
                v.loading = false;
                match res {
                    Ok((file, ro)) => {
                        v.file = file;
                        v.read_only = ro;
                        v.error = None;
                    }
                    Err(e) => v.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn add_collection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let name = self.name_input.read(cx).value().trim().to_string();
        if name.is_empty() {
            return;
        }
        let query = self.query_input.read(cx).value().trim().to_string();
        if !query.is_empty() {
            let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
            let parsed = rf_core::query::Query::parse(&query, now_ms);
            if let Some(diag) = parsed.diagnostics.first() {
                self.error = Some(format!("{}: {}", t!("Geçersiz sorgu"), diag.message));
                cx.notify();
                return;
            }
        }
        self.error = None;
        let kind = if query.is_empty() { CollectionKind::Manual } else { CollectionKind::Smart };
        let id = format!(
            "col-{}",
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis())
        );
        self.file.collections.push(Collection {
            version: COLLECTION_VERSION,
            id,
            revision: 1,
            name,
            kind,
            scoped_roots: Vec::new(),
            query,
            query_grammar_version: 1,
            includes: Vec::new(),
            exclusions: Vec::new(),
            sort_by: "name".into(),
            columns: Vec::new(),
        });
        self.name_input.update(cx, |s, cx| s.set_value("", window, cx));
        self.query_input.update(cx, |s, cx| s.set_value("", window, cx));
        self.persist(cx);
    }

    fn add_template(&mut self, which: usize, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let id = format!(
            "col-{}",
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis())
        );
        let root = std::env::current_dir().unwrap_or_default();
        let col = match which {
            0 => Collection::template_recent_pdfs(id, root),
            1 => Collection::template_modified_git(id, root),
            _ => Collection::template_received_downloads(id, root),
        };
        self.file.collections.push(col);
        self.persist(cx);
    }

    fn copy_export(&self, cx: &mut Context<Self>) {
        if let Ok(json) = serde_json::to_string_pretty(&self.file) {
            cx.write_to_clipboard(ClipboardItem::new_string(json));
        }
    }

    fn remove_collection(&mut self, idx: usize, cx: &mut Context<Self>) {
        if self.read_only || idx >= self.file.collections.len() {
            return;
        }
        self.file.collections.remove(idx);
        self.persist(cx);
    }

    fn persist(&mut self, cx: &mut Context<Self>) {
        let snapshot = self.file.clone();
        let ro = self.read_only;
        cx.background_spawn(async move {
            if let Some(path) = store_path() {
                let _ = snapshot.save(&path, ro);
            }
        })
        .detach();
        cx.notify();
    }
}

pub fn open(cx: &mut App) {
    static OPENING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if OPENING.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    let bounds = WindowBounds::centered(None, size(px(680.), px(480.)), cx);
    let options = WindowOptions {
        window_bounds: Some(bounds),
        window_min_size: Some(size(px(460.), px(320.))),
        window_background: crate::theme::cleartype_material(WindowBackgroundAppearance::MicaBackdrop),
        ..rf_ui::title_bar::window_options()
    };
    let opened = cx.open_window(options, |window, cx| {
        window.set_window_title(t!("Koleksiyonlar"));
        cx.new(|cx| CollectionsView::new(window, cx))
    });
    cx.spawn(async move |_| {
        let _ = opened.await;
        OPENING.store(false, std::sync::atomic::Ordering::Release);
    })
    .detach();
}

impl Render for CollectionsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::for_window(window);
        let body: AnyElement = if self.loading {
            div().p_4().text_sm().text_color(p.text_secondary).child(t!("Yükleniyor…")).into_any_element()
        } else if self.file.collections.is_empty() {
            let ex = |id: &'static str, title: &'static str, query_hint: &'static str, which: usize| {
                h_flex()
                    .id(id)
                    .p_3()
                    .gap_3()
                    .items_center()
                    .rounded(theme::RADIUS_SM)
                    .border_1()
                    .border_color(p.border)
                    .bg(p.text.opacity(0.02))
                    .cursor_pointer()
                    .hover(|s| s.bg(p.hover))
                    .on_click(cx.listener(move |v, _, _, cx| v.add_template(which, cx)))
                    .child(Icon::new(L::Bookmark).size(icon::MD).text_color(p.accent))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(title))
                            .child(div().text_xs().text_color(p.text_tertiary).child(query_hint)),
                    )
                    .child(div().text_xs().text_color(p.accent).child(t!("Ekle")))
            };
            v_flex()
                .p_4()
                .gap_2p5()
                .child(div().text_xs().text_color(p.text_secondary).child(t!("Koleksiyonlar dosyaları kopyalamaz veya taşımaz; yalnızca sorguya uyan dosyalara sanal bir görünüm verir.")))
                .child(div().pt_1().text_xs().font_weight(FontWeight::MEDIUM).text_color(p.text_tertiary).child(t!("Tıklayıp hemen deneyin:")))
                .child(ex("col-ex-pdf", t!("Son PDF dosyaları"), "ext:pdf", 0))
                .child(ex("col-ex-git", t!("Değişen Git dosyaları"), "ext:rs,md,toml", 1))
                .child(ex("col-ex-dl", t!("Alınan indirmeler"), "ext:zip,exe,msi", 2))
                .into_any_element()
        } else {
            let rows: Vec<AnyElement> = self
                .file
                .collections
                .iter()
                .enumerate()
                .map(|(idx, c)| {
                    let meta = if c.query.is_empty() {
                        format!("{} · {}", c.includes.len(), c.exclusions.len())
                    } else {
                        c.query.clone()
                    };
                    h_flex()
                        .px_3()
                        .py_2()
                        .gap_2()
                        .rounded(theme::RADIUS_SM)
                        .border_1()
                        .border_color(p.border)
                        .child(Icon::new(L::Bookmark).size(icon::SM).text_color(p.text_secondary))
                        .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(c.name.clone()))
                        .child(div().flex_1())
                        .child(div().text_xs().text_color(p.text_tertiary).child(meta))
                        .when(!self.read_only, |d| {
                            d.child(
                                div()
                                    .id(("col-rm", idx))
                                    .px_2()
                                    .py_0p5()
                                    .rounded(theme::RADIUS_SM)
                                    .border_1()
                                    .border_color(p.border)
                                    .text_xs()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(p.hover))
                                    .on_click(cx.listener(move |v, _, _, cx| v.remove_collection(idx, cx)))
                                    .child(t!("Kaldır")),
                            )
                        })
                        .into_any_element()
                })
                .collect();
            let list = v_flex().gap_2().p_4().children(rows);
            scrollable::Vertical {
                id: "col-scroll".into(),
                max_height: px(320.),
                content: list,
                mode: crate::folder_view::scrollbar_mode(),
            }
            .into_any_element()
        };

        v_flex()
            .id("collections-root")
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
                    .child(Icon::new(L::Bookmark).size(icon::MD).text_color(p.text_secondary))
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(t!("Koleksiyonlar")))
                    .child(div().flex_1())
                    .when(!self.file.collections.is_empty(), |d| {
                        d.child(
                            div()
                                .id("col-export")
                                .px_2p5()
                                .py_1()
                                .rounded(theme::RADIUS_SM)
                                .border_1()
                                .border_color(p.border)
                                .text_xs()
                                .cursor_pointer()
                                .hover(|s| s.bg(p.hover))
                                .on_click(cx.listener(|v, _, _, cx| v.copy_export(cx)))
                                .child(t!("Dışa aktar")),
                        )
                    })
                    .child(theme::close_window_button("col-close", &p)),
            )
            .when(!self.read_only, |d| {
                let tpl = |id: &'static str, label: &'static str, which: usize| {
                    div()
                        .id(id)
                        .px_2()
                        .py_0p5()
                        .rounded(theme::RADIUS_SM)
                        .border_1()
                        .border_color(p.border)
                        .bg(p.hover)
                        .text_xs()
                        .cursor_pointer()
                        .on_click(cx.listener(move |v, _, _, cx| v.add_template(which, cx)))
                        .child(label)
                };
                d.child(
                    h_flex()
                        .px_4()
                        .py_2()
                        .gap_1p5()
                        .border_b_1()
                        .border_color(p.divider)
                        .child(tpl("col-tpl-pdf", t!("Son PDF dosyaları"), 0))
                        .child(tpl("col-tpl-git", t!("Değişen Git dosyaları"), 1))
                        .child(tpl("col-tpl-dl", t!("Alınan indirmeler"), 2)),
                )
            })
            .when(self.read_only, |d| {
                d.child(div().px_4().py_2().text_xs().text_color(p.danger).child(t!("Daha yeni bir sürümle oluşturuldu; salt okunur açıldı.")))
            })
            .children(self.error.clone().map(|e| div().px_4().py_2().text_xs().text_color(p.danger).child(e)))
            .when(!self.read_only, |d| {
                d.child(
                    h_flex()
                        .px_4()
                        .py_3()
                        .gap_2()
                        .border_b_1()
                        .border_color(p.divider)
                        .child(div().flex_1().child(crate::prompt::text_box(&self.name_input, false, None, p.border, &p)))
                        .child(div().flex_1().child(crate::prompt::text_box(&self.query_input, false, None, p.border, &p)))
                        .child(
                            div()
                                .id("col-add")
                                .px_3()
                                .py_1p5()
                                .rounded(theme::RADIUS_SM)
                                .bg(p.accent)
                                .text_color(p.accent_text)
                                .text_xs()
                                .cursor_pointer()
                                .on_click(cx.listener(|v, _, window, cx| v.add_collection(window, cx)))
                                .child(t!("Ekle")),
                        ),
                )
            })
            .child(body)
    }
}

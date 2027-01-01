//! EasyWorkspaces window (WP-01..WP-04): loads and saves versioned workspace
//! records off the UI thread via `rf_core::workspaces::WorkspaceFile`.
//! Refuses writes when a newer schema opens read-only.

use std::collections::BTreeMap;
use std::path::PathBuf;

use gpui::*;
use rf_core::workspaces::{WORKSPACE_VERSION, Workspace, WorkspaceFile};
use rf_ui::input::InputState;
use rf_ui::{FluentBuilder as _, Icon, IconName as L, h_flex, scrollable, tokens::icon, v_flex};

use crate::t;
use crate::theme::{self, Palette};

pub struct WorkspacesView {
    name_input: Entity<InputState>,
    loading: bool,
    read_only: bool,
    file: WorkspaceFile,
    error: Option<String>,
    focus: FocusHandle,
}

fn store_path() -> Option<PathBuf> {
    crate::settings::app_dir().map(|d| d.join("workspaces").join("workspaces.json"))
}

impl WorkspacesView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name_input = cx.new(|cx| InputState::new(window, cx).placeholder(t!("Çalışma alanı adı")));
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut view = Self {
            name_input,
            loading: true,
            read_only: false,
            file: WorkspaceFile::default(),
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
                return Ok((WorkspaceFile::default(), false));
            };
            WorkspaceFile::load(&path).map(|l| (l.file, l.read_only)).map_err(|e| e.to_string())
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

    fn save_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let name = self.name_input.read(cx).value().trim().to_string();
        if name.is_empty() {
            return;
        }
        let id = format!(
            "ws-{}",
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis())
        );
        let project_id = cx.global::<crate::settings::Settings>().project_open.clone();
        self.file.workspaces.push(Workspace {
            version: WORKSPACE_VERSION,
            id,
            name,
            project_id,
            session_name: None,
            split_ratio: 0.5,
            root_aliases: BTreeMap::new(),
            collection_ids: Vec::new(),
            rule_ids: Vec::new(),
            rules_enabled: false,
            app_shortcuts: Vec::new(),
        });
        self.name_input.update(cx, |s, cx| s.set_value("", window, cx));
        self.persist(cx);
    }

    fn add_template(&mut self, which: usize, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let id = format!(
            "ws-{}",
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis())
        );
        let ws = match which {
            0 => Workspace::template_university(id),
            1 => Workspace::template_development(id),
            _ => Workspace::template_photography(id),
        };
        self.file.workspaces.push(ws);
        self.persist(cx);
    }

    fn copy_export(&self, cx: &mut Context<Self>) {
        if let Ok(json) = serde_json::to_string_pretty(&self.file) {
            cx.write_to_clipboard(ClipboardItem::new_string(json));
        }
    }

    fn remove_workspace(&mut self, idx: usize, cx: &mut Context<Self>) {
        if self.read_only || idx >= self.file.workspaces.len() {
            return;
        }
        self.file.workspaces.remove(idx);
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
    let bounds = WindowBounds::centered(None, size(px(640.), px(460.)), cx);
    let options = WindowOptions {
        window_bounds: Some(bounds),
        window_min_size: Some(size(px(440.), px(300.))),
        window_background: crate::theme::cleartype_material(WindowBackgroundAppearance::MicaBackdrop),
        ..rf_ui::title_bar::window_options()
    };
    let opened = cx.open_window(options, |window, cx| {
        window.set_window_title(t!("Çalışma alanları"));
        cx.new(|cx| WorkspacesView::new(window, cx))
    });
    cx.spawn(async move |_| {
        let _ = opened.await;
        OPENING.store(false, std::sync::atomic::Ordering::Release);
    })
    .detach();
}

impl Render for WorkspacesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::for_window(window);
        let body: AnyElement = if self.loading {
            div().p_4().text_sm().text_color(p.text_secondary).child(t!("Yükleniyor…")).into_any_element()
        } else if self.file.workspaces.is_empty() {
            let ex = |id: &'static str, title: &'static str, desc: &'static str, which: usize| {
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
                    .child(Icon::new(L::LayoutGrid).size(icon::MD).text_color(p.accent))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(title))
                            .child(div().text_xs().text_color(p.text_secondary).child(desc)),
                    )
                    .child(div().text_xs().text_color(p.accent).child(t!("Ekle")))
            };
            v_flex()
                .p_4()
                .gap_2p5()
                .child(div().text_xs().text_color(p.text_secondary).child(t!("Bir çalışma alanı; proje bağlantısını, bölme oranını ve düzen tercihlerini birlikte saklar.")))
                .child(div().pt_1().text_xs().font_weight(FontWeight::MEDIUM).text_color(p.text_tertiary).child(t!("Tıklayıp hemen deneyin:")))
                .child(ex("ws-ex-uni", t!("Üniversite"), t!("Örnek: Ders PDF'leri, projeler ve bölünmüş pencere düzeni"), 0))
                .child(ex("ws-ex-dev", t!("Geliştirme"), t!("Örnek: Kaynak kod, belgeler ve terminal proje bağlantısı"), 1))
                .child(ex("ws-ex-photo", t!("Fotoğrafçılık"), t!("Örnek: RAW ve JPEG klasörleri yan yana bölünmüş görünüm"), 2))
                .into_any_element()
        } else {
            let rows: Vec<AnyElement> = self
                .file
                .workspaces
                .iter()
                .enumerate()
                .map(|(idx, w)| {
                    let project_name = w.project_id.clone();
                    let meta = match (&project_name, w.root_aliases.is_empty()) {
                        (Some(pn), true) => format!("{pn} · {:.0}%", w.split_ratio * 100.0),
                        (Some(pn), false) => format!("{pn} · {:.0}% · {}", w.split_ratio * 100.0, w.root_aliases.len()),
                        (None, true) => format!("{:.0}%", w.split_ratio * 100.0),
                        (None, false) => format!("{:.0}% · {}", w.split_ratio * 100.0, w.root_aliases.len()),
                    };
                    h_flex()
                        .px_3()
                        .py_2()
                        .gap_2()
                        .rounded(theme::RADIUS_SM)
                        .border_1()
                        .border_color(p.border)
                        .child(Icon::new(L::LayoutGrid).size(icon::SM).text_color(p.text_secondary))
                        .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(w.name.clone()))
                        .child(div().flex_1())
                        .child(div().text_xs().text_color(p.text_tertiary).child(meta))
                        .when_some(project_name, |d, pn| {
                            d.child(
                                div()
                                    .id(("ws-open-proj", idx))
                                    .px_2()
                                    .py_0p5()
                                    .rounded(theme::RADIUS_SM)
                                    .border_1()
                                    .border_color(p.border)
                                    .text_xs()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(p.hover))
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        let target = pn.clone();
                                        cx.update_global::<crate::settings::Settings, _>(|s, _| {
                                            crate::projects::open(s, Some(target.as_str()));
                                        });
                                    }))
                                    .child(t!("Projeyi aç")),
                            )
                        })
                        .when(!self.read_only, |d| {
                            d.child(
                                div()
                                    .id(("ws-rm", idx))
                                    .px_2()
                                    .py_0p5()
                                    .rounded(theme::RADIUS_SM)
                                    .border_1()
                                    .border_color(p.border)
                                    .text_xs()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(p.hover))
                                    .on_click(cx.listener(move |v, _, _, cx| v.remove_workspace(idx, cx)))
                                    .child(t!("Kaldır")),
                            )
                        })
                        .into_any_element()
                })
                .collect();
            let list = v_flex().gap_2().p_4().children(rows);
            scrollable::Vertical {
                id: "ws-scroll".into(),
                max_height: px(320.),
                content: list,
                mode: crate::folder_view::scrollbar_mode(),
            }
            .into_any_element()
        };

        v_flex()
            .id("workspaces-root")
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
                    .child(Icon::new(L::LayoutGrid).size(icon::MD).text_color(p.text_secondary))
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(t!("Çalışma alanları")))
                    .child(div().flex_1())
                    .when(!self.file.workspaces.is_empty(), |d| {
                        d.child(
                            div()
                                .id("ws-export")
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
                    .child(theme::close_window_button("ws-close", &p)),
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
                        .child(tpl("ws-tpl-uni", t!("Üniversite"), 0))
                        .child(tpl("ws-tpl-dev", t!("Geliştirme"), 1))
                        .child(tpl("ws-tpl-photo", t!("Fotoğrafçılık"), 2)),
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
                        .child(
                            div()
                                .id("ws-save")
                                .px_3()
                                .py_1p5()
                                .rounded(theme::RADIUS_SM)
                                .bg(p.accent)
                                .text_color(p.accent_text)
                                .text_xs()
                                .cursor_pointer()
                                .on_click(cx.listener(|v, _, window, cx| v.save_current(window, cx)))
                                .child(t!("Kaydet")),
                        ),
                )
            })
            .child(body)
    }
}

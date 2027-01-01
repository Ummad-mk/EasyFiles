//! EasyHealth read-only integrity dashboard (EH-04): verifies a bounded SHA-256
//! manifest against a chosen root off the UI thread using `rf_win::hash::verify_manifest`.
//! Never modifies anything under the scanned root.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::*;
use rf_core::health::{HealthResult, HealthState};
use rf_ui::input::InputState;
use rf_ui::{FluentBuilder as _, Icon, IconName as L, h_flex, scrollable, tokens::icon, v_flex};

use crate::t;
use crate::theme::{self, Palette};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Verified,
    Problem,
}

pub struct HealthView {
    root_input: Entity<InputState>,
    manifest_input: Entity<InputState>,
    running: bool,
    cancel: Arc<AtomicBool>,
    results: Vec<HealthResult>,
    error: Option<String>,
    filter: Filter,
    focus: FocusHandle,
}

impl Drop for HealthView {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

fn state_label(state: HealthState) -> &'static str {
    match state {
        HealthState::Verified => t!("Doğrulandı"),
        HealthState::Mismatch => t!("Uyuşmazlık"),
        HealthState::Unreadable => t!("Okunamadı"),
        HealthState::Missing => t!("Eksik"),
        HealthState::Incomplete => t!("Tamamlanmadı"),
        HealthState::Unknown => t!("Bilinmiyor"),
    }
}

impl HealthView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let root_input = cx.new(|cx| InputState::new(window, cx).placeholder(r"C:\Folder"));
        let manifest_input = cx.new(|cx| InputState::new(window, cx).placeholder(r"C:\Folder\SHA256SUMS"));
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            root_input,
            manifest_input,
            running: false,
            cancel: Arc::new(AtomicBool::new(false)),
            results: Vec::new(),
            error: None,
            filter: Filter::All,
            focus,
        }
    }

    fn start_scan(&mut self, cx: &mut Context<Self>) {
        let root = PathBuf::from(self.root_input.read(cx).value().trim());
        let manifest = PathBuf::from(self.manifest_input.read(cx).value().trim());
        if root.as_os_str().is_empty() || manifest.as_os_str().is_empty() {
            self.error = Some(t!("Klasör ve özet listesi yolunu girin.").into());
            cx.notify();
            return;
        }
        self.cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();
        self.running = true;
        self.error = None;
        self.results.clear();
        cx.notify();

        let task = cx.background_spawn(async move {
            let text = std::fs::read_to_string(&manifest).map_err(|e| e.to_string())?;
            let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
            rf_win::hash::verify_manifest(&root, &text, now_ms, &|| cancel.load(Ordering::Relaxed)).map_err(|e| format!("{e:?}"))
        });
        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |v, cx| {
                v.running = false;
                match outcome {
                    Ok(rows) => v.results = rows,
                    Err(msg) => v.error = Some(msg),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn cancel_scan(&mut self, cx: &mut Context<Self>) {
        self.cancel.store(true, Ordering::Relaxed);
        self.running = false;
        cx.notify();
    }

    fn check_archive(&mut self, cx: &mut Context<Self>) {
        let target = PathBuf::from(self.root_input.read(cx).value().trim());
        if target.as_os_str().is_empty() {
            self.error = Some(t!("Klasör ve özet listesi yolunu girin.").into());
            cx.notify();
            return;
        }
        self.cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();
        self.running = true;
        self.error = None;
        self.results.clear();
        cx.notify();

        let task = cx.background_spawn(async move {
            let report = rf_archive::verify_archive_bounded(&target, rf_archive::DecodeLimits::default(), &|| cancel.load(Ordering::Relaxed));
            let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
            let label = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let row = match report.status {
                rf_archive::DecodeStatus::Ok => rf_core::health::archive_decode_result(label, true, now_ms),
                rf_archive::DecodeStatus::Cancelled | rf_archive::DecodeStatus::LimitExceeded => rf_core::health::HealthResult {
                    rel_path: label,
                    expected: None,
                    observed: None,
                    method: rf_core::health::VerifyMethod::ArchiveDecodeOnly,
                    timestamp_ms: now_ms,
                    state: rf_core::health::HealthState::Incomplete,
                },
                rf_archive::DecodeStatus::Encrypted | rf_archive::DecodeStatus::Unsupported => rf_core::health::HealthResult {
                    rel_path: label,
                    expected: None,
                    observed: None,
                    method: rf_core::health::VerifyMethod::ArchiveDecodeOnly,
                    timestamp_ms: now_ms,
                    state: rf_core::health::HealthState::Unknown,
                },
                rf_archive::DecodeStatus::Corrupt => rf_core::health::archive_decode_result(label, false, now_ms),
            };
            vec![row]
        });
        cx.spawn(async move |this, cx| {
            let rows = task.await;
            let _ = this.update(cx, |v, cx| {
                v.running = false;
                v.results = rows;
                cx.notify();
            });
        })
        .detach();
    }

    fn check_shortcut(&mut self, cx: &mut Context<Self>) {
        let target = PathBuf::from(self.root_input.read(cx).value().trim());
        if target.as_os_str().is_empty() {
            self.error = Some(t!("Klasör ve özet listesi yolunu girin.").into());
            cx.notify();
            return;
        }
        self.running = true;
        self.error = None;
        self.results.clear();
        cx.notify();
        let task = cx.background_spawn(async move {
            let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
            vec![rf_win::hash::check_shortcut(&target, now_ms)]
        });
        cx.spawn(async move |this, cx| {
            let rows = task.await;
            let _ = this.update(cx, |v, cx| {
                v.running = false;
                v.results = rows;
                cx.notify();
            });
        })
        .detach();
    }

    fn copy_redacted_summary(&self, cx: &mut Context<Self>) {
        if let Ok(json) = rf_core::health::export_redacted_json(&self.results) {
            cx.write_to_clipboard(ClipboardItem::new_string(json));
        }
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
        window_min_size: Some(size(px(500.), px(340.))),
        window_background: crate::theme::cleartype_material(WindowBackgroundAppearance::MicaBackdrop),
        ..rf_ui::title_bar::window_options()
    };
    let opened = cx.open_window(options, |window, cx| {
        window.set_window_title(t!("Dosya bütünlüğü denetimi"));
        cx.new(|cx| HealthView::new(window, cx))
    });
    cx.spawn(async move |_| {
        let _ = opened.await;
        OPENING.store(false, std::sync::atomic::Ordering::Release);
    })
    .detach();
}

impl Render for HealthView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::for_window(window);
        let filtered: Vec<&HealthResult> = self
            .results
            .iter()
            .filter(|r| match self.filter {
                Filter::All => true,
                Filter::Verified => r.state == HealthState::Verified,
                Filter::Problem => !matches!(r.state, HealthState::Verified | HealthState::Unknown),
            })
            .collect();
        let chip = |id: &'static str, label: &'static str, f: Filter| {
            let active = self.filter == f;
            div()
                .id(id)
                .px_2p5()
                .py_1()
                .rounded(theme::RADIUS_SM)
                .border_1()
                .border_color(if active { p.accent } else { p.border })
                .text_xs()
                .cursor_pointer()
                .when(active, |d| d.bg(p.accent).text_color(p.accent_text))
                .when(!active, |d| d.bg(p.hover).text_color(p.text_secondary))
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.filter = f;
                    cx.notify();
                }))
                .child(label)
        };

        let body: AnyElement = if let Some(err) = &self.error {
            div().p_4().text_sm().text_color(p.danger).child(err.clone()).into_any_element()
        } else if self.running {
            div().p_4().text_sm().text_color(p.text_secondary).child(t!("Yükleniyor…")).into_any_element()
        } else if filtered.is_empty() {
            let ex_card = |id: &'static str, icon_name: L, title: &'static str, desc: &'static str, p1: &'static str, p2: &'static str| {
                let p1 = p1.to_string();
                let p2 = p2.to_string();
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
                    .on_click(cx.listener(move |v, _, window, cx| {
                        let a = p1.clone();
                        let b = p2.clone();
                        v.root_input.update(cx, |s, cx| s.set_value(a, window, cx));
                        v.manifest_input.update(cx, |s, cx| s.set_value(b, window, cx));
                        v.error = None;
                        cx.notify();
                    }))
                    .child(Icon::new(icon_name).size(icon::MD).text_color(p.accent))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(title))
                            .child(div().text_xs().text_color(p.text_secondary).child(desc)),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .px_2()
                            .py_0p5()
                            .rounded(theme::RADIUS_SM)
                            .border_1()
                            .border_color(p.border)
                            .text_xs()
                            .text_color(p.text_secondary)
                            .child(t!("Örnek yolları doldur")),
                    )
            };
            v_flex()
                .p_4()
                .gap_2p5()
                .child(div().text_xs().font_weight(FontWeight::MEDIUM).text_color(p.text_tertiary).child(t!("Tıklayıp hemen deneyin:")))
                .child(ex_card(
                    "hl-ex-sha",
                    L::ShieldCheck,
                    t!("Dosya bütünlüğü denetimi"),
                    t!("SHA-256 özet listesiyle dosyaların bozulmadığını doğrular."),
                    r"C:\Backups\Photos",
                    r"C:\Backups\Photos\SHA256SUMS",
                ))
                .child(ex_card(
                    "hl-ex-zip",
                    L::FileArchive,
                    t!("Arşiv bütünlüğü (ZIP / 7z)"),
                    t!("Klasör kutusuna bir arşiv yolu yazıp Arşivi denetle düğmesine basın."),
                    r"D:\Downloads\archive.zip",
                    "",
                ))
                .child(ex_card(
                    "hl-ex-lnk",
                    L::Link,
                    t!("Kısayol hedefi (.lnk)"),
                    t!("Klasör kutusuna bir .lnk yolu yazıp Kısayolu denetle düğmesine basın."),
                    r"C:\Users\Public\Desktop\App.lnk",
                    "",
                ))
                .into_any_element()
        } else {
            let rows: Vec<AnyElement> = filtered
                .into_iter()
                .map(|r| {
                    h_flex()
                        .px_3()
                        .py_2()
                        .gap_2()
                        .rounded(theme::RADIUS_SM)
                        .border_1()
                        .border_color(p.border)
                        .child(div().flex_1().min_w_0().text_xs().overflow_hidden().text_ellipsis().whitespace_nowrap().child(r.rel_path.clone()))
                        .child(
                            div()
                                .text_xs()
                                .text_color(match r.state {
                                    HealthState::Verified => p.accent,
                                    HealthState::Mismatch | HealthState::Missing | HealthState::Unreadable => p.danger,
                                    _ => p.text_tertiary,
                                })
                                .child(state_label(r.state)),
                        )
                        .into_any_element()
                })
                .collect();
            let list = v_flex().gap_1p5().p_4().children(rows);
            scrollable::Vertical {
                id: "health-scroll".into(),
                max_height: px(320.),
                content: list,
                mode: crate::folder_view::scrollbar_mode(),
            }
            .into_any_element()
        };

        v_flex()
            .id("health-root")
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
                    .child(Icon::new(L::ShieldCheck).size(icon::MD).text_color(p.text_secondary))
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(t!("Dosya bütünlüğü denetimi")))
                    .child(div().flex_1())
                    .when(self.running, |d| {
                        d.child(
                            div()
                                .id("health-cancel")
                                .px_2p5()
                                .py_1()
                                .rounded(theme::RADIUS_SM)
                                .border_1()
                                .border_color(p.border)
                                .text_xs()
                                .cursor_pointer()
                                .on_click(cx.listener(|v, _, _, cx| v.cancel_scan(cx)))
                                .child(t!("İptal")),
                        )
                    })
                    .when(!self.running, |d| {
                        d.when(!self.results.is_empty(), |d| {
                            d.child(
                                div()
                                    .id("health-copy-redacted")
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
                                .id("health-check-shortcut")
                                .px_2p5()
                                .py_1()
                                .rounded(theme::RADIUS_SM)
                                .border_1()
                                .border_color(p.border)
                                .text_xs()
                                .cursor_pointer()
                                .hover(|s| s.bg(p.hover))
                                .on_click(cx.listener(|v, _, _, cx| v.check_shortcut(cx)))
                                .child(t!("Kısayolu denetle")),
                        )
                        .child(
                            div()
                                .id("health-check-archive")
                                .px_2p5()
                                .py_1()
                                .rounded(theme::RADIUS_SM)
                                .border_1()
                                .border_color(p.border)
                                .text_xs()
                                .cursor_pointer()
                                .hover(|s| s.bg(p.hover))
                                .on_click(cx.listener(|v, _, _, cx| v.check_archive(cx)))
                                .child(t!("Arşivi denetle")),
                        )
                        .child(
                            div()
                                .id("health-start")
                                .px_2p5()
                                .py_1()
                                .rounded(theme::RADIUS_SM)
                                .bg(p.accent)
                                .text_color(p.accent_text)
                                .text_xs()
                                .cursor_pointer()
                                .on_click(cx.listener(|v, _, _, cx| v.start_scan(cx)))
                                .child(t!("Doğrula")),
                        )
                    })
                    .child(theme::close_window_button("health-close", &p)),
            )
            .child(
                v_flex()
                    .px_4()
                    .py_3()
                    .gap_2()
                    .border_b_1()
                    .border_color(p.divider)
                    .child(crate::prompt::text_box(&self.root_input, false, None, p.border, &p))
                    .child(crate::prompt::text_box(&self.manifest_input, false, None, p.border, &p)),
            )
            .child(
                h_flex()
                    .px_4()
                    .py_2()
                    .gap_2()
                    .border_b_1()
                    .border_color(p.divider)
                    .child(chip("hl-all", t!("Tümü"), Filter::All))
                    .child(chip("hl-ok", t!("Doğrulandı"), Filter::Verified))
                    .child(chip("hl-bad", t!("Sorunlu"), Filter::Problem)),
            )
            .child(body)
    }
}

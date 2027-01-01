//! Opt-in experimental EasyVault window (VA-04, gated behind `vault-age`).
//!
//! Security notice: `PRODUCTION_REVIEW_COMPLETE` is `false`. This view is off
//! by default and displays a persistent warning banner until an independent
//! security review completes. Never persists passphrases in settings or logs,
//! never writes plaintext during integrity checks, and locks automatically on drop.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use gpui::*;
use rf_core::vault::{AgeVault, PRODUCTION_REVIEW_COMPLETE, VaultEntry};
use rf_ui::input::InputState;
use rf_ui::{FluentBuilder as _, Icon, IconName as L, h_flex, scrollable, tokens::icon, v_flex};

use crate::t;
use crate::theme::{self, Palette};

pub struct VaultView {
    vault_path: Entity<InputState>,
    passphrase: Entity<InputState>,
    import_path: Entity<InputState>,
    vault: Option<Arc<Mutex<AgeVault>>>,
    entries: Vec<VaultEntry>,
    busy: bool,
    status: Option<String>,
    error: Option<String>,
    focus: FocusHandle,
}

impl Drop for VaultView {
    fn drop(&mut self) {
        if let Some(v) = self.vault.take()
            && let Ok(mut guard) = v.lock()
        {
            guard.lock();
        }
        self.entries.clear();
    }
}

impl VaultView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let vault_path = cx.new(|cx| InputState::new(window, cx).placeholder(r"C:\Vault.easyvault"));
        let passphrase = cx.new(|cx| InputState::new(window, cx).placeholder(t!("Parola")).masked(true));
        let import_path = cx.new(|cx| InputState::new(window, cx).placeholder(r"C:\Path\file.pdf"));
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            vault_path,
            passphrase,
            import_path,
            vault: None,
            entries: Vec::new(),
            busy: false,
            status: None,
            error: None,
            focus,
        }
    }

    fn clear_passphrase(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.passphrase.update(cx, |s, cx| s.set_value("", window, cx));
    }

    fn open_or_create(&mut self, create: bool, window: &mut Window, cx: &mut Context<Self>) {
        let root = PathBuf::from(self.vault_path.read(cx).value().trim());
        let pass = self.passphrase.read(cx).value().to_string();
        if root.as_os_str().is_empty() || pass.is_empty() {
            self.error = Some(t!("Kasa yolu ve parolayı girin.").into());
            cx.notify();
            return;
        }
        self.clear_passphrase(window, cx);
        self.busy = true;
        self.error = None;
        self.status = None;
        cx.notify();

        let task = cx.background_spawn(async move {
            let v = if create {
                AgeVault::create_with_passphrase(root, pass)
            } else {
                AgeVault::unlock_with_passphrase(root, pass)
            }
            .map_err(|e| e.to_string())?;
            let entries = v.list_entries().map(<[VaultEntry]>::to_vec).map_err(|e| e.to_string())?;
            Ok::<_, String>((Arc::new(Mutex::new(v)), entries))
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |v, cx| {
                v.busy = false;
                match res {
                    Ok((handle, entries)) => {
                        v.vault = Some(handle);
                        v.entries = entries;
                        v.status = Some(t!("Kasa açıldı.").into());
                    }
                    Err(e) => v.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn lock_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(handle) = self.vault.take()
            && let Ok(mut guard) = handle.lock()
        {
            guard.lock();
        }
        self.entries.clear();
        self.clear_passphrase(window, cx);
        self.error = None;
        self.status = Some(t!("Kasa kilitlendi.").into());
        cx.notify();
    }

    fn import_file(&mut self, cx: &mut Context<Self>) {
        let Some(handle) = self.vault.clone() else {
            return;
        };
        let src = PathBuf::from(self.import_path.read(cx).value().trim());
        if src.as_os_str().is_empty() {
            self.error = Some(t!("İçe aktarılacak dosya yolunu girin.").into());
            cx.notify();
            return;
        }
        self.busy = true;
        self.error = None;
        self.status = None;
        cx.notify();

        let task = cx.background_spawn(async move {
            let bytes = std::fs::read(&src).map_err(|e| e.to_string())?;
            let name = src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
            let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
            let mut guard = handle.lock().map_err(|_| "vault lock poisoned".to_string())?;
            guard.import_bytes(name, &bytes, now_ms).map_err(|e| e.to_string())?;
            guard.list_entries().map(<[VaultEntry]>::to_vec).map_err(|e| e.to_string())
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |v, cx| {
                v.busy = false;
                match res {
                    Ok(entries) => {
                        v.entries = entries;
                        v.status = Some(t!("Dosya kasaya şifrelenerek eklendi.").into());
                    }
                    Err(e) => v.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn verify_integrity(&mut self, cx: &mut Context<Self>) {
        let Some(handle) = self.vault.clone() else {
            return;
        };
        self.busy = true;
        self.error = None;
        self.status = None;
        cx.notify();

        let task = cx.background_spawn(async move {
            let guard = handle.lock().map_err(|_| "vault lock poisoned".to_string())?;
            guard.verify_all_objects().map_err(|e| e.to_string())
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |v, cx| {
                v.busy = false;
                match res {
                    Ok(n) => v.status = Some(format!("{}: {n}", t!("Doğrulandı"))),
                    Err(e) => v.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[allow(dead_code)]
pub fn open(cx: &mut App) {
    static OPENING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if OPENING.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    let bounds = WindowBounds::centered(None, size(px(720.), px(520.)), cx);
    let options = WindowOptions {
        window_bounds: Some(bounds),
        window_min_size: Some(size(px(480.), px(340.))),
        window_background: crate::theme::cleartype_material(WindowBackgroundAppearance::MicaBackdrop),
        ..rf_ui::title_bar::window_options()
    };
    let opened = cx.open_window(options, |window, cx| {
        window.set_window_title(t!("Şifreli kasa (deneysel)"));
        cx.new(|cx| VaultView::new(window, cx))
    });
    cx.spawn(async move |_| {
        let _ = opened.await;
        OPENING.store(false, std::sync::atomic::Ordering::Release);
    })
    .detach();
}

impl Render for VaultView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::for_window(window);
        let unlocked = self.vault.is_some();

        let body: AnyElement = if self.busy {
            div().p_4().text_sm().text_color(p.text_secondary).child(t!("Yükleniyor…")).into_any_element()
        } else if !unlocked {
            div().p_4().text_sm().text_color(p.text_secondary).child(t!("Kasa kilitli.")).into_any_element()
        } else if self.entries.is_empty() {
            div().p_4().text_sm().text_color(p.text_secondary).child(t!("Kasada henüz dosya yok.")).into_any_element()
        } else {
            let rows: Vec<AnyElement> = self
                .entries
                .iter()
                .map(|e| {
                    h_flex()
                        .px_3()
                        .py_2()
                        .gap_2()
                        .rounded(theme::RADIUS_SM)
                        .border_1()
                        .border_color(p.border)
                        .child(Icon::new(L::Lock).size(icon::XS).text_color(p.text_secondary))
                        .child(div().flex_1().min_w_0().text_xs().overflow_hidden().text_ellipsis().whitespace_nowrap().child(e.virtual_path.clone()))
                        .child(div().text_xs().text_color(p.text_tertiary).child(rf_core::format::size(e.size)))
                        .into_any_element()
                })
                .collect();
            let list = v_flex().gap_1p5().p_4().children(rows);
            scrollable::Vertical {
                id: "vault-scroll".into(),
                max_height: px(280.),
                content: list,
                mode: crate::folder_view::scrollbar_mode(),
            }
            .into_any_element()
        };

        v_flex()
            .id("vault-root")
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
                    .child(Icon::new(L::Lock).size(icon::MD).text_color(p.text_secondary))
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(t!("Şifreli kasa (deneysel)")))
                    .child(div().flex_1())
                    .when(unlocked, |d| {
                        d.child(
                            div()
                                .id("vault-verify")
                                .px_2p5()
                                .py_1()
                                .rounded(theme::RADIUS_SM)
                                .border_1()
                                .border_color(p.border)
                                .text_xs()
                                .cursor_pointer()
                                .hover(|s| s.bg(p.hover))
                                .on_click(cx.listener(|v, _, _, cx| v.verify_integrity(cx)))
                                .child(t!("Doğrula")),
                        )
                        .child(
                            div()
                                .id("vault-lock")
                                .px_2p5()
                                .py_1()
                                .rounded(theme::RADIUS_SM)
                                .bg(p.accent)
                                .text_color(p.accent_text)
                                .text_xs()
                                .cursor_pointer()
                                .on_click(cx.listener(|v, _, window, cx| v.lock_now(window, cx)))
                                .child(t!("Kilitle")),
                        )
                    })
                    .child(theme::close_window_button("vault-close", &p)),
            )
            .when(!PRODUCTION_REVIEW_COMPLETE, |d| {
                d.child(
                    div()
                        .px_4()
                        .py_2()
                        .text_xs()
                        .text_color(p.danger)
                        .border_b_1()
                        .border_color(p.divider)
                        .child(t!("Deneysel kasa — üretim kullanımı için bağımsız güvenlik incelemesi bekliyor.")),
                )
            })
            .children(self.error.clone().map(|e| div().px_4().py_1p5().text_xs().text_color(p.danger).child(e)))
            .children(self.status.clone().map(|s| div().px_4().py_1p5().text_xs().text_color(p.text_secondary).child(s)))
            .when(!unlocked, |d| {
                d.child(
                    v_flex()
                        .px_4()
                        .py_3()
                        .gap_2()
                        .border_b_1()
                        .border_color(p.divider)
                        .child(crate::prompt::text_box(&self.vault_path, false, None, p.border, &p))
                        .child(crate::prompt::text_box(&self.passphrase, true, None, p.border, &p))
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    div()
                                        .id("vault-create")
                                        .px_3()
                                        .py_1p5()
                                        .rounded(theme::RADIUS_SM)
                                        .border_1()
                                        .border_color(p.border)
                                        .text_xs()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(p.hover))
                                        .on_click(cx.listener(|v, _, window, cx| v.open_or_create(true, window, cx)))
                                        .child(t!("Oluştur")),
                                )
                                .child(
                                    div()
                                        .id("vault-unlock")
                                        .px_3()
                                        .py_1p5()
                                        .rounded(theme::RADIUS_SM)
                                        .bg(p.accent)
                                        .text_color(p.accent_text)
                                        .text_xs()
                                        .cursor_pointer()
                                        .on_click(cx.listener(|v, _, window, cx| v.open_or_create(false, window, cx)))
                                        .child(t!("Aç")),
                                ),
                        ),
                )
            })
            .when(unlocked, |d| {
                d.child(
                    h_flex()
                        .px_4()
                        .py_3()
                        .gap_2()
                        .border_b_1()
                        .border_color(p.divider)
                        .child(div().flex_1().child(crate::prompt::text_box(&self.import_path, false, None, p.border, &p)))
                        .child(
                            div()
                                .id("vault-import")
                                .px_3()
                                .py_1p5()
                                .rounded(theme::RADIUS_SM)
                                .bg(p.accent)
                                .text_color(p.accent_text)
                                .text_xs()
                                .cursor_pointer()
                                .on_click(cx.listener(|v, _, _, cx| v.import_file(cx)))
                                .child(t!("İçe aktar")),
                        ),
                )
            })
            .child(body)
    }
}

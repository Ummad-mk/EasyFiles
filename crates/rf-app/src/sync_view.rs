//! EasySync read-only preview window (SY-01/02/05): validates left/right roots
//! against identical/nested overlap, inventories both sides off the UI thread,
//! and previews actions without copying, overwriting or deleting any file.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::*;
use rf_core::operation::{Fingerprint, TimePrecision};
use rf_core::sync::{RootError, SideChange, SyncBaseFile, SyncDirection, SyncProfile, TwoWayAction, reconcile_two_way, validate_roots};
use rf_ui::input::InputState;
use rf_ui::{FluentBuilder as _, Icon, IconName as L, h_flex, scrollable, tokens::icon, v_flex};

use crate::t;
use crate::theme::{self, Palette};

struct PreviewRow {
    rel: String,
    action: TwoWayAction,
    left_size: Option<u64>,
}

pub struct SyncView {
    left_input: Entity<InputState>,
    right_input: Entity<InputState>,
    scanning: bool,
    running: bool,
    cancel: Arc<AtomicBool>,
    rows: Vec<PreviewRow>,
    summary: Option<String>,
    error: Option<String>,
    focus: FocusHandle,
}

impl Drop for SyncView {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

fn base_file_path(left: &Path, right: &Path) -> Option<PathBuf> {
    let dir = crate::settings::local_data_dir()?.join("sync");
    // Stable FNV-1a 64-bit hash so profile checkpoint filenames stay deterministic across restarts.
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in left.to_string_lossy().bytes().chain(std::iter::once(b'|')).chain(right.to_string_lossy().bytes()) {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    Some(dir.join(format!("base-{hash:016x}.json")))
}

fn action_label(action: TwoWayAction) -> &'static str {
    match action {
        TwoWayAction::Skip => t!("Atla"),
        TwoWayAction::CopyLeftToRight => t!("Soldan sağa kopyala"),
        TwoWayAction::CopyRightToLeft => t!("Sağdan sola kopyala"),
        TwoWayAction::AdvanceBaseEqualDigest => t!("İki taraf aynı"),
        TwoWayAction::ConflictKeepBothOrAsk => t!("Çakışma (ikisini de tut)"),
        TwoWayAction::ConflictPreserveSurvivor => t!("Çakışma (kalanı koru)"),
        TwoWayAction::ReportMissingLeaveSurvivor => t!("Bir tarafta eksik"),
        TwoWayAction::PausePreservePriorBase => t!("Duraklatıldı (tarama eksik)"),
    }
}

fn snapshot_tree(root: &Path) -> (bool, BTreeMap<String, Fingerprint>) {
    let mut out = BTreeMap::new();
    let mut complete = true;
    let mut stack = vec![(root.to_path_buf(), PathBuf::new())];
    const MAX_FILES: usize = 5_000;
    while let Some((dir, rel)) = stack.pop() {
        if out.len() >= MAX_FILES {
            complete = false;
            break;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else {
            complete = false;
            continue;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                complete = false;
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            let Some(name) = path.file_name() else { continue };
            let next_rel = rel.join(name);
            if meta.is_dir() {
                stack.push((path, next_rel));
            } else {
                let mtime = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as i64);
                let fp = Fingerprint::from_meta(meta.len(), mtime, TimePrecision::SubSecond);
                out.insert(next_rel.to_string_lossy().replace('\\', "/"), fp);
            }
        }
    }
    (complete, out)
}

impl SyncView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let left_input = cx.new(|cx| InputState::new(window, cx).placeholder(r"C:\Left"));
        let right_input = cx.new(|cx| InputState::new(window, cx).placeholder(r"D:\Right"));
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            left_input,
            right_input,
            scanning: false,
            running: false,
            cancel: Arc::new(AtomicBool::new(false)),
            rows: Vec::new(),
            summary: None,
            error: None,
            focus,
        }
    }

    fn preview(&mut self, cx: &mut Context<Self>) {
        let left = PathBuf::from(self.left_input.read(cx).value().trim());
        let right = PathBuf::from(self.right_input.read(cx).value().trim());
        if left.as_os_str().is_empty() || right.as_os_str().is_empty() {
            self.error = Some(t!("İki klasör yolunu da girin.").into());
            cx.notify();
            return;
        }
        if let Err(err) = validate_roots(&left, &right) {
            self.error = Some(match err {
                RootError::IdenticalRoots => t!("İki klasör aynı olamaz.").into(),
                RootError::NestedRoots => t!("Bir klasör diğerinin içinde olamaz.").into(),
            });
            cx.notify();
            return;
        }
        self.scanning = true;
        self.error = None;
        self.summary = None;
        self.rows.clear();
        cx.notify();

        let task = cx.background_spawn(async move {
            let (ok_l, map_l) = snapshot_tree(&left);
            let (ok_r, map_r) = snapshot_tree(&right);
            let complete = ok_l && ok_r;
            let mut keys: std::collections::BTreeSet<String> = map_l.keys().cloned().collect();
            keys.extend(map_r.keys().cloned());
            let mut rows = Vec::new();
            for rel in keys {
                let left_size = map_l.get(&rel).and_then(|f| f.size);
                let action = match (map_l.get(&rel), map_r.get(&rel)) {
                    (Some(fl), Some(fr)) if fl.matches_weak(fr) == Some(true) => TwoWayAction::Skip,
                    (Some(fl), Some(fr)) => reconcile_two_way(complete, &SideChange::Modified(fl.clone()), &SideChange::Modified(fr.clone())),
                    (Some(fl), None) => reconcile_two_way(complete, &SideChange::Modified(fl.clone()), &SideChange::Unchanged),
                    (None, Some(fr)) => reconcile_two_way(complete, &SideChange::Unchanged, &SideChange::Modified(fr.clone())),
                    (None, None) => TwoWayAction::Skip,
                };
                if action != TwoWayAction::Skip {
                    rows.push(PreviewRow { rel, action, left_size });
                }
            }
            rows
        });
        cx.spawn(async move |this, cx| {
            let rows = task.await;
            let _ = this.update(cx, |v, cx| {
                v.rows = rows;
                v.scanning = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn run_one_way(&mut self, cx: &mut Context<Self>) {
        if self.running || self.scanning {
            return;
        }
        let left = PathBuf::from(self.left_input.read(cx).value().trim());
        let right = PathBuf::from(self.right_input.read(cx).value().trim());
        if let Err(err) = validate_roots(&left, &right) {
            self.error = Some(match err {
                RootError::IdenticalRoots => t!("İki klasör aynı olamaz.").into(),
                RootError::NestedRoots => t!("Bir klasör diğerinin içinde olamaz.").into(),
            });
            cx.notify();
            return;
        }
        let work: Vec<(String, u64)> = self
            .rows
            .iter()
            .filter_map(|r| {
                if r.action == TwoWayAction::CopyLeftToRight {
                    Some((r.rel.clone(), r.left_size?))
                } else {
                    None
                }
            })
            .collect();
        if work.is_empty() {
            return;
        }
        let Some(base_path) = base_file_path(&left, &right) else {
            self.error = Some(t!("İki klasör yolunu da girin.").into());
            cx.notify();
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();
        self.running = true;
        self.error = None;
        self.summary = None;
        cx.notify();

        let task = cx.background_spawn(async move {
            static LOCK: std::sync::OnceLock<rf_win::sync_exec::SyncRunLock> = std::sync::OnceLock::new();
            let lock = LOCK.get_or_init(rf_win::sync_exec::SyncRunLock::default);
            let profile_id = base_path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let profile = SyncProfile {
                id: profile_id.clone(),
                name: profile_id.clone(),
                left_root: left.clone(),
                right_root: right.clone(),
                direction: SyncDirection::OneWayLeftToRight,
                exclusions: Vec::new(),
            };
            let Some(_guard) = lock.try_acquire(profile) else {
                return Err("overlapping sync profile is already running".to_string());
            };
            let loaded = SyncBaseFile::load(&base_path, &profile_id).map_err(|e| e.to_string())?;
            if loaded.read_only {
                return Err("sync base was created by a newer version".to_string());
            }
            let mut base = loaded.file;
            let op_id = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_secs());
            let (mut copied, mut skipped, mut failed) = (0usize, 0usize, 0usize);
            for (rel, expected_size) in work {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                match rf_win::sync_exec::execute_one_way_file(
                    &left,
                    &right,
                    &rel,
                    expected_size,
                    &mut base,
                    &base_path,
                    op_id,
                    &|| cancel.load(Ordering::Relaxed),
                ) {
                    Ok(rf_win::sync_exec::SyncExecOutcome::Copied { .. } | rf_win::sync_exec::SyncExecOutcome::KeptBoth { .. }) => copied += 1,
                    Ok(rf_win::sync_exec::SyncExecOutcome::SkippedUnchanged) => skipped += 1,
                    Ok(rf_win::sync_exec::SyncExecOutcome::Cancelled) => break,
                    Err(_) => failed += 1,
                }
            }
            Ok((copied, skipped, failed))
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |v, cx| {
                v.running = false;
                match res {
                    Ok((copied, skipped, failed)) => {
                        v.summary = Some(format!("{}: {copied} · {}: {skipped} · {}: {failed}", t!("Kopyalandı"), t!("Atla"), t!("Hata")));
                    }
                    Err(msg) => v.error = Some(msg),
                }
                cx.notify();
            });
        })
        .detach();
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
        window.set_window_title(t!("Klasör eşitleme"));
        cx.new(|cx| SyncView::new(window, cx))
    });
    cx.spawn(async move |_| {
        let _ = opened.await;
        OPENING.store(false, std::sync::atomic::Ordering::Release);
    })
    .detach();
}

impl Render for SyncView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::for_window(window);
        let body: AnyElement = if let Some(err) = &self.error {
            div().p_4().text_sm().text_color(p.danger).child(err.clone()).into_any_element()
        } else if self.scanning {
            div().p_4().text_sm().text_color(p.text_secondary).child(t!("Yükleniyor…")).into_any_element()
        } else if self.rows.is_empty() {
            v_flex()
                .p_4()
                .gap_2p5()
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(p.text).child(t!("Önizlenecek fark yok")))
                .child(div().text_xs().text_color(p.text_secondary).child(t!("Önizleme hiçbir dosyayı değiştirmez; Tek yön çalıştır yalnızca soldan sağa kopyalar.")))
                .child(
                    h_flex()
                        .id("sync-ex-fill")
                        .p_3()
                        .gap_3()
                        .items_center()
                        .rounded(theme::RADIUS_SM)
                        .border_1()
                        .border_color(p.border)
                        .bg(p.text.opacity(0.02))
                        .cursor_pointer()
                        .hover(|s| s.bg(p.hover))
                        .on_click(cx.listener(|v, _, window, cx| {
                            v.left_input.update(cx, |s, cx| s.set_value(r"C:\Work\Docs", window, cx));
                            v.right_input.update(cx, |s, cx| s.set_value(r"D:\Backup\Docs", window, cx));
                            v.error = None;
                            cx.notify();
                        }))
                        .child(Icon::new(L::RefreshCw).size(icon::MD).text_color(p.accent))
                        .child(div().flex_1().min_w_0().text_xs().text_color(p.text_secondary).child(t!("Örnek: C:\\Work\\Docs ile D:\\Backup\\Docs klasörlerini karşılaştırıp yalnızca eksik veya değişen dosyaları görün.")))
                        .child(div().flex_shrink_0().text_xs().text_color(p.accent).child(t!("Örnek yolları doldur"))),
                )
                .into_any_element()
        } else {
            let items: Vec<AnyElement> = self
                .rows
                .iter()
                .map(|r| {
                    h_flex()
                        .px_3()
                        .py_2()
                        .gap_2()
                        .rounded(theme::RADIUS_SM)
                        .border_1()
                        .border_color(p.border)
                        .child(div().flex_1().min_w_0().text_xs().overflow_hidden().text_ellipsis().whitespace_nowrap().child(r.rel.clone()))
                        .child(div().text_xs().text_color(p.text_secondary).child(action_label(r.action)))
                        .into_any_element()
                })
                .collect();
            let list = v_flex().gap_1p5().p_4().children(items);
            scrollable::Vertical {
                id: "sync-scroll".into(),
                max_height: px(320.),
                content: list,
                mode: crate::folder_view::scrollbar_mode(),
            }
            .into_any_element()
        };

        v_flex()
            .id("sync-root")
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
                    .child(Icon::new(L::RefreshCw).size(icon::MD).text_color(p.text_secondary))
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(t!("Klasör eşitleme")))
                    .child(div().flex_1())
                    .when(self.running, |d| {
                        d.child(
                            div()
                                .id("sync-cancel")
                                .px_2p5()
                                .py_1()
                                .rounded(theme::RADIUS_SM)
                                .border_1()
                                .border_color(p.border)
                                .text_xs()
                                .cursor_pointer()
                                .on_click(cx.listener(|v, _, _, cx| {
                                    v.cancel.store(true, Ordering::Relaxed);
                                    v.running = false;
                                    cx.notify();
                                }))
                                .child(t!("İptal")),
                        )
                    })
                    .when(!self.running && self.rows.iter().any(|r| r.action == TwoWayAction::CopyLeftToRight), |d| {
                        d.child(
                            div()
                                .id("sync-run-one-way")
                                .px_2p5()
                                .py_1()
                                .rounded(theme::RADIUS_SM)
                                .border_1()
                                .border_color(p.accent)
                                .text_xs()
                                .text_color(p.accent)
                                .cursor_pointer()
                                .hover(|s| s.bg(p.hover))
                                .on_click(cx.listener(|v, _, _, cx| v.run_one_way(cx)))
                                .child(t!("Tek yön çalıştır")),
                        )
                    })
                    .child(
                        div()
                            .id("sync-preview")
                            .px_2p5()
                            .py_1()
                            .rounded(theme::RADIUS_SM)
                            .bg(p.accent)
                            .text_color(p.accent_text)
                            .text_xs()
                            .cursor_pointer()
                            .on_click(cx.listener(|v, _, _, cx| v.preview(cx)))
                            .child(t!("Önizle")),
                    )
                    .child(theme::close_window_button("sync-close", &p)),
            )
            .children(self.summary.clone().map(|s| div().px_4().py_2().text_xs().text_color(p.text_secondary).border_b_1().border_color(p.divider).child(s)))
            .child(
                h_flex()
                    .px_4()
                    .py_3()
                    .gap_2()
                    .border_b_1()
                    .border_color(p.divider)
                    .child(div().flex_1().child(crate::prompt::text_box(&self.left_input, false, None, p.border, &p)))
                    .child(div().flex_1().child(crate::prompt::text_box(&self.right_input, false, None, p.border, &p))),
            )
            .child(body)
    }
}

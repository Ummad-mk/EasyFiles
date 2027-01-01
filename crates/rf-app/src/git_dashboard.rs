//! EasyGit staged-commit dashboard (GT-03/04/05): loads repository status,
//! staged file list and bounded staged diff off the UI thread, supports
//! literal-path stage/unstage, and commits staged changes only (never `commit_all`).

use std::collections::HashSet;
use std::path::PathBuf;

use gpui::*;
use rf_ui::input::InputState;
use rf_ui::{FluentBuilder as _, Icon, IconName as L, h_flex, scrollable, tokens::icon, v_flex};
use rf_win::git::{self, FileState, GitStatus};

use crate::t;
use crate::theme::{self, Palette};

const MAX_DIFF_BYTES: usize = 64 * 1024;

pub struct GitDashboard {
    root: PathBuf,
    loading: bool,
    refresh_gen: u64,
    repo_trusted: bool,
    status: Option<GitStatus>,
    staged: HashSet<PathBuf>,
    commits: Vec<git::Commit>,
    diff: String,
    message: Entity<InputState>,
    error: Option<String>,
    focus: FocusHandle,
}

fn load_repo(root: PathBuf) -> anyhow::Result<(GitStatus, HashSet<PathBuf>, Vec<git::Commit>, String)> {
    let st = git::status(&root)?;
    let staged: HashSet<PathBuf> = git::staged_files(&root)?.into_iter().collect();
    let commits = git::recent_commits(&root, 10);
    let diff = git::staged_diff(&root, MAX_DIFF_BYTES)?;
    Ok((st, staged, commits, diff))
}

impl GitDashboard {
    pub fn new(root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let message = cx.new(|cx| InputState::new(window, cx).placeholder(t!("Kayıt açıklaması")));
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut view = Self {
            root,
            loading: true,
            refresh_gen: 0,
            repo_trusted: false,
            status: None,
            staged: HashSet::new(),
            commits: Vec::new(),
            diff: String::new(),
            message,
            error: None,
            focus,
        };
        view.refresh(cx);
        view
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.refresh_gen = self.refresh_gen.wrapping_add(1);
        let refresh_id = self.refresh_gen;
        self.loading = true;
        self.error = None;
        let root = self.root.clone();
        let task = cx.background_spawn(async move { load_repo(root) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |v, cx| {
                // Discard stale refresh results if a newer refresh was started (GT-02).
                if v.refresh_gen != refresh_id {
                    return;
                }
                v.loading = false;
                match res {
                    Ok((st, staged, commits, diff)) => {
                        v.status = Some(st);
                        v.staged = staged;
                        v.commits = commits;
                        v.diff = diff;
                    }
                    Err(e) => v.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn stage_one(&mut self, rel: PathBuf, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let task = cx.background_spawn(async move { git::stage_paths(&root, &[rel.as_path()]) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |v, cx| {
                if let Err(e) = res {
                    v.error = Some(e.to_string());
                    cx.notify();
                } else {
                    v.refresh(cx);
                }
            });
        })
        .detach();
    }

    fn unstage_one(&mut self, rel: PathBuf, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let task = cx.background_spawn(async move { git::unstage_paths(&root, &[rel.as_path()]) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |v, cx| {
                if let Err(e) = res {
                    v.error = Some(e.to_string());
                    cx.notify();
                } else {
                    v.refresh(cx);
                }
            });
        })
        .detach();
    }

    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.repo_trusted {
            self.error = Some(t!("Güvenilmeyen depo — kaydetmeden önce onaylayın.").into());
            cx.notify();
            return;
        }
        let msg = self.message.read(cx).value().trim().to_string();
        if msg.is_empty() {
            self.error = Some(t!("Kayıt açıklaması boş").into());
            cx.notify();
            return;
        }
        if self.staged.is_empty() {
            self.error = Some(t!("Kaydedilecek hazırlanan değişiklik yok").into());
            cx.notify();
            return;
        }
        let root = self.root.clone();
        self.message.update(cx, |s, cx| s.set_value("", window, cx));
        let task = cx.background_spawn(async move { git::commit_staged(&root, &msg) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |v, cx| {
                if let Err(e) = res {
                    v.error = Some(e.to_string());
                    cx.notify();
                } else {
                    v.refresh(cx);
                }
            });
        })
        .detach();
    }
}

pub fn open(root: PathBuf, cx: &mut App) {
    let bounds = WindowBounds::centered(None, size(px(800.), px(560.)), cx);
    let options = WindowOptions {
        window_bounds: Some(bounds),
        window_min_size: Some(size(px(520.), px(360.))),
        window_background: crate::theme::cleartype_material(WindowBackgroundAppearance::MicaBackdrop),
        ..rf_ui::title_bar::window_options()
    };
    let _ = cx.open_window(options, move |window, cx| {
        window.set_window_title(t!("Depo paneli"));
        cx.new(|cx| GitDashboard::new(root, window, cx))
    });
}

impl Render for GitDashboard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::for_window(window);
        let branch = self
            .status
            .as_ref()
            .map(|s| format!("{} (↑{} ↓{})", s.branch, s.ahead, s.behind))
            .unwrap_or_default();

        let body: AnyElement = if self.loading {
            div().p_4().text_sm().text_color(p.text_secondary).child(t!("Yükleniyor…")).into_any_element()
        } else if let Some(st) = &self.status {
            let mut entries: Vec<(PathBuf, FileState)> = st
                .files
                .iter()
                .filter(|(_, s)| **s != FileState::Ignored)
                .map(|(path, state)| (path.clone(), *state))
                .collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));

            let file_rows: Vec<AnyElement> = entries
                .into_iter()
                .enumerate()
                .map(|(idx, (rel, state))| {
                    let is_staged = self.staged.contains(&rel);
                    let act_rel = rel.clone();
                    h_flex()
                        .px_3()
                        .py_1p5()
                        .gap_2()
                        .rounded(theme::RADIUS_SM)
                        .border_1()
                        .border_color(if is_staged { p.accent } else { p.border })
                        .child(div().flex_1().min_w_0().text_xs().overflow_hidden().text_ellipsis().whitespace_nowrap().child(rel.to_string_lossy().into_owned()))
                        .child(div().text_xs().text_color(p.text_tertiary).child(crate::i18n::td(state.label())))
                        .child(
                            div()
                                .id(("git-stage-btn", idx))
                                .px_2()
                                .py_0p5()
                                .rounded(theme::RADIUS_SM)
                                .border_1()
                                .border_color(p.border)
                                .text_xs()
                                .cursor_pointer()
                                .hover(|s| s.bg(p.hover))
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    if is_staged {
                                        v.unstage_one(act_rel.clone(), cx);
                                    } else {
                                        v.stage_one(act_rel.clone(), cx);
                                    }
                                }))
                                .child(if is_staged { t!("Geri al") } else { t!("Hazırla") }),
                        )
                        .into_any_element()
                })
                .collect();

            let diff_block = (!self.diff.is_empty()).then(|| {
                v_flex()
                    .gap_1()
                    .pt_2()
                    .border_t_1()
                    .border_color(p.divider)
                    .child(div().text_xs().font_weight(FontWeight::MEDIUM).text_color(p.text_secondary).child(t!("Hazırlanan fark")))
                    .child(div().p_2().rounded(theme::RADIUS_SM).border_1().border_color(p.border).text_xs().child(self.diff.clone()))
            });
            let commits_block = (!self.commits.is_empty()).then(|| {
                let rows: Vec<AnyElement> = self
                    .commits
                    .iter()
                    .map(|c| {
                        h_flex()
                            .gap_2()
                            .text_xs()
                            .child(div().flex_shrink_0().text_color(p.text_tertiary).child(c.sha.clone()))
                            .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(c.message.clone()))
                            .child(div().flex_shrink_0().text_color(p.text_tertiary).child(c.author.clone()))
                            .into_any_element()
                    })
                    .collect();
                v_flex()
                    .gap_1()
                    .pt_2()
                    .border_t_1()
                    .border_color(p.divider)
                    .child(div().text_xs().font_weight(FontWeight::MEDIUM).text_color(p.text_secondary).child(t!("Son kayıtlar")))
                    .children(rows)
            });
            let list = v_flex()
                .gap_1p5()
                .p_4()
                .when(file_rows.is_empty(), |d| d.child(div().text_sm().text_color(p.text_secondary).child(t!("Kaydedilecek değişiklik yok"))))
                .children(file_rows)
                .children(diff_block)
                .children(commits_block);
            scrollable::Vertical {
                id: "git-dash-scroll".into(),
                max_height: px(360.),
                content: list,
                mode: crate::folder_view::scrollbar_mode(),
            }
            .into_any_element()
        } else {
            div().p_4().text_sm().text_color(p.text_secondary).child(t!("Depo bilgisi okunamadı.")).into_any_element()
        };

        v_flex()
            .id("git-dash-root")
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
                    .child(Icon::new(L::GitBranch).size(icon::MD).text_color(p.text_secondary))
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(t!("Depo paneli")))
                    .child(div().text_xs().text_color(p.text_secondary).child(branch))
                    .child(div().flex_1())
                    .child(
                        div()
                            .id("git-dash-refresh")
                            .px_2p5()
                            .py_1()
                            .rounded(theme::RADIUS_SM)
                            .border_1()
                            .border_color(p.border)
                            .text_xs()
                            .cursor_pointer()
                            .on_click(cx.listener(|v, _, _, cx| v.refresh(cx)))
                            .child(t!("Yenile")),
                    )
                    .child(theme::close_window_button("git-dash-close", &p)),
            )
            .children(self.error.clone().map(|e| div().px_4().py_2().text_xs().text_color(p.danger).child(e)))
            .child(
                h_flex()
                    .px_4()
                    .py_3()
                    .gap_2()
                    .border_b_1()
                    .border_color(p.divider)
                    .child(div().flex_1().child(crate::prompt::text_box(&self.message, false, None, p.border, &p)))
                    .child(
                        div()
                            .id("git-dash-trust")
                            .px_2p5()
                            .py_1p5()
                            .rounded(theme::RADIUS_SM)
                            .border_1()
                            .border_color(if self.repo_trusted { p.accent } else { p.danger })
                            .text_xs()
                            .text_color(if self.repo_trusted { p.accent } else { p.danger })
                            .cursor_pointer()
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.repo_trusted = !v.repo_trusted;
                                if v.repo_trusted {
                                    v.error = None;
                                }
                                cx.notify();
                            }))
                            .child(if self.repo_trusted { t!("Güveniliyor") } else { t!("Depoya güven") }),
                    )
                    .child(
                        div()
                            .id("git-dash-commit")
                            .px_3()
                            .py_1p5()
                            .rounded(theme::RADIUS_SM)
                            .bg(p.accent)
                            .text_color(p.accent_text)
                            .text_xs()
                            .cursor_pointer()
                            .on_click(cx.listener(|v, _, window, cx| v.commit(window, cx)))
                            .child(t!("Hazırlananları kaydet")),
                    ),
            )
            .child(body)
    }
}

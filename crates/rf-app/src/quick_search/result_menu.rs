//! Actions for a HyperSearch result. App commands come from that app's own
//! Windows menu: even two Store apps need not support the same actions.

use super::*;
use crate::fluent_menu::{self, Item as Row, Menu, MenuIcon};
use rf_win::ctxmenu::{self, MenuOutcome, ShellTarget};
use std::rc::Rc;

#[cfg(windows)]
use windows::Win32::Foundation::HWND as MenuOwner;
#[cfg(not(windows))]
type MenuOwner = isize;

pub(super) fn menu_key(key: &str, m: &Modifiers) -> bool {
    !m.alt && !m.platform
        && ((!m.control && matches!((key, m.shift), ("right" | "menu", false) | ("f10", true)))
            || (m.control && !m.shift && key == "k"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    Open, NewTab, SearchFolder, Location, Preview, Admin, OpenWith, Terminal, Bookmark, Copy, CopyPath, CopyLink, Properties, More, Forget, DeleteClipboard, DeleteSearch,
}

fn commands(target: &Target, recent: bool) -> Vec<Command> {
    use Command::*;
    let mut rows = vec![Open];
    match target {
        Target::Path { path, dir } => {
            if *dir {
                rows.push(NewTab);
                rows.push(SearchFolder);
            }
            #[cfg(windows)]
            if !dir {
                let ext = path.extension().and_then(|s| s.to_str()).unwrap_or_default().to_ascii_lowercase();
                if rf_win::popup::startpane::is_program_ext(&ext) {
                    rows.push(Admin);
                } else {
                    rows.push(OpenWith);
                }
            }
            if path.parent().is_some() {
                rows.push(Location);
            }
            if *dir {
                rows.push(Terminal);
                rows.push(Bookmark);
            }
            rows.push(Preview);
            if path.parent().is_some() {
                rows.push(Copy);
            }
            rows.push(CopyPath);
            #[cfg(windows)]
            rows.extend([Properties, More]);
        }
        Target::Url { .. } | Target::Web { .. } => rows.push(CopyLink),
        Target::Command { does: commands::Does::ClipboardCopy(_) } => rows.push(DeleteClipboard),
        Target::Command { does: commands::Does::SavedSearch { .. } } => rows.push(DeleteSearch),
        Target::App { .. } | Target::Setting { .. } | Target::Calc { .. } | Target::RecycleBin | Target::Command { .. } => {}
    }
    if recent {
        rows.push(Forget);
    }
    rows
}

fn face(action: Command, target: &Target) -> (&'static str, L, &'static str) {
    use Command::*;
    match action {
        Open => match target {
            Target::Calc { .. } => (t!("Panoya kopyala"), L::Copy, "Enter"),
            Target::Command { does: commands::Does::ClipboardCopy(_) } => (t!("Panoya kopyala"), L::Copy, "Enter"),
            Target::Web { .. } => (t!("Webde ara"), L::Search, "Enter"),
            Target::Url { .. } => (t!("Tarayıcıda aç"), L::Globe, "Enter"),
            _ => (t!("Aç"), L::SquareArrowOutUpRight, "Enter"),
        },
        Location => (t!("Dosya konumunu aç"), L::FolderOpen, "Ctrl+Enter"),
        NewTab => (t!("Yeni sekmede aç"), L::Plus, ""),
        SearchFolder => (t!("Bu klasörde ara"), L::Search, ""),
        Preview => (t!("Hızlı Bakış"), L::Eye, "Ctrl+Space"),
        Admin => (t!("Yönetici olarak çalıştır"), L::ShieldCheck, ""),
        OpenWith => (t!("Birlikte aç…"), L::AppWindow, ""),
        Terminal => (t!("Terminalde aç"), L::SquareTerminal, ""),
        Bookmark => (t!("Yer imlerine ekle"), L::Bookmark, ""),
        Copy => (t!("Kopyala"), L::Copy, ""),
        CopyPath => (t!("Yolu kopyala"), L::ClipboardCopy, ""),
        CopyLink => (t!("Bağlantıyı kopyala"), L::Link, ""),
        Properties => (t!("Özellikler"), L::Info, ""),
        More => (t!("Daha fazla seçenek göster"), L::Ellipsis, ""),
        Forget => (t!("Listeden kaldır"), L::X, "Shift+Delete"),
        DeleteClipboard => (t!("Geçmişten sil"), L::Trash, ""),
        DeleteSearch => (t!("Kaydedilen aramayı sil"), L::Trash, ""),
    }
}

fn screen_point(pos: Point<Pixels>, window: &Window) -> (i32, i32) {
    let at = window.bounds().origin + pos;
    let device = |v: Pixels| (f32::from(v) * window.scale_factor()).round() as i32;
    (device(at.x), device(at.y))
}

pub(super) fn save_search(query: String, window: &mut Window, cx: &mut App) {
    crate::prompt::show(
        t!("Aramayı kaydet"), None, Some((query.clone(), String::new())),
        vec![crate::prompt::Button::new(t!("Kaydet"), crate::prompt::Kind::Primary, move |text, _, cx| {
            let name = text.unwrap_or_default().trim().to_string();
            if name.is_empty() { return Err(t!("Bir ad yazın.").to_string()); }
            if cx.global::<Settings>().saved_searches.iter().any(|s| s.name.eq_ignore_ascii_case(&name)) {
                return Err(t!("Bu ad zaten kullanılıyor.").to_string());
            }
            let saved = crate::settings::SavedSearch { name, query: query.clone() };
            crate::settings::update(cx, move |s| s.saved_searches.push(saved));
            Ok(())
        }), crate::prompt::Button::cancel()], window, cx,
    );
}

impl QuickSearch {
    pub(super) fn press_result(&mut self, ix: usize, child: usize, ev: &MouseDownEvent) {
        if self.dragging || self.generation != self.items_generation {
            return;
        }
        let Some(item) = self.items.get(ix).cloned() else { return };
        if ev.button == MouseButton::Right {
            self.selected = ix;
        }
        self.drag_press = Some(DragPress { ix, child, item, origin: ev.position, button: ev.button });
    }

    pub(super) fn show_result_menu(&mut self, ix: usize, child: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.generation != self.items_generation || self.dragging {
            return;
        }
        let Some(item) = self.items.get(ix) else { return };
        self.selected = ix;
        // The list's children include section headings. Its painted bounds
        // include the scroll offset, even when the keyboard moved the row.
        let Some(bounds) = self.scroll.bounds_for_item(child) else { return };
        let pos = point(self.scroll.bounds().right() + px(4.), bounds.top().max(self.scroll.bounds().top()));
        let screen = screen_point(pos, window);
        let generation = self.generation;
        let mut rows = Vec::new();
        for action in commands(&item.target, item.section == Section::Recent) {
            if matches!(action, Command::Copy | Command::More | Command::Forget) {
                rows.push(Row::Separator);
            }
            let (label, icon, hint) = face(action, &item.target);
            let me = cx.entity().downgrade();
            let target = item.target.clone();
            let mut row = Row::action(label, MenuIcon::Lucide(icon), move |_, cx| {
                let _ = me.update(cx, |this, cx| {
                    if this.generation == generation
                        && let Some(row) = this.items.iter().position(|item| item.target == target)
                    {
                        this.selected = row;
                        this.run_command(action, &target, screen, cx);
                    }
                });
            });
            if !hint.is_empty() {
                row = row.hint(hint);
            }
            rows.push(row);
        }
        let query = self.input.read(cx).value().trim().to_string();
        if !query.is_empty() && !super::is_clipboard_query(&query) {
            rows.push(Row::Separator);
            rows.push(Row::action(t!("Aramayı kaydet…"), MenuIcon::Lucide(L::Bookmark), move |window, cx| {
                save_search(query.clone(), window, cx);
            }));
        }
        let app = match &item.target {
            #[cfg(windows)]
            Target::App { id, .. } => Some(PathBuf::from(rf_win::apps::parsing_of(id))),
            _ => None,
        };
        if app.is_some() {
            rows.insert(1, Row::action(t!("Yükleniyor…"), MenuIcon::None, |_, _| {}).enabled(false));
        }
        let menu = fluent_menu::show_context(Menu { items: rows.clone(), ..Default::default() }, pos, window, cx);
        menu.update(cx, |view, _| view.back_on_left = true);
        if let Some(target) = app {
            load_app_actions(target, screen, menu.downgrade(), rows, cx);
        }
        cx.notify();
    }

    fn run_command(&mut self, action: Command, target: &Target, screen: (i32, i32), cx: &mut Context<Self>) {
        use Command::*;
        match (action, target) {
            (Open, _) => return self.activate(How::Open, cx),
            (Location, _) => return self.activate(How::ShowInFolder, cx),
            (NewTab | SearchFolder, Target::Path { path, dir: true }) => {
                let location = rf_core::Location::Path(path.clone());
                let mut opened = false;
                for (handle, workspace) in crate::workspace::open_workspaces(cx).into_iter().rev() {
                    let Some(workspace) = workspace.upgrade() else { continue };
                    if workspace.read(cx).is_picker() {
                        continue;
                    }
                    let location = location.clone();
                    if handle.update(cx, |_, window, cx| {
                        workspace.update(cx, |workspace, cx| {
                            workspace.open_tab(location, window, cx);
                            if action == SearchFolder { workspace.enter_search(window, cx); }
                        });
                    }).is_ok() {
                        opened = true;
                        break;
                    }
                }
                if !opened {
                    crate::open_main_window_made(Some(location), None, None, cx);
                    if action == SearchFolder {
                        for (handle, workspace) in crate::workspace::open_workspaces(cx).into_iter().rev() {
                            if let Some(workspace) = workspace.upgrade() {
                                let _ = handle.update(cx, |_, window, cx| workspace.update(cx, |workspace, cx| workspace.enter_search(window, cx)));
                                break;
                            }
                        }
                    }
                }
            }
            (Preview, _) => return self.activate(How::Preview, cx),
            (Forget, _) => return self.forget_recent(Some(self.selected), cx),
            (DeleteClipboard, Target::Command { does: commands::Does::ClipboardCopy(id) }) => {
                #[cfg(windows)]
                crate::clip_panel::edit(crate::clip_panel::Edit::Delete(*id), cx);
                if self.selected < self.items.len() {
                    self.items.remove(self.selected);
                    self.selected = self.selected.min(self.items.len().saturating_sub(1));
                }
                cx.notify();
                return;
            }
            (DeleteSearch, Target::Command { does: commands::Does::SavedSearch { name, .. } }) => {
                let name = name.clone();
                crate::settings::update(cx, move |s| s.saved_searches.retain(|saved| saved.name != name));
                self.run_search(cx);
                return;
            }
            (CopyLink, Target::Url { url }) => cx.write_to_clipboard(ClipboardItem::new_string(url.clone())),
            (CopyLink, Target::Web { query }) => {
                let url = web_url(cx.global::<Settings>().web_search, query);
                cx.write_to_clipboard(ClipboardItem::new_string(url));
            }
            (CopyPath, Target::Path { path, .. }) => cx.write_to_clipboard(ClipboardItem::new_string(path.display().to_string())),
            (Terminal, Target::Path { path, dir: true }) => crate::ctx_menu::open_terminal(path.clone()),
            (Bookmark, Target::Path { path, dir: true }) => {
                crate::bookmarks::add_paths(cx, vec![path.clone()]);
                if !cx.global::<Settings>().bookmarks_bar {
                    crate::settings::update(cx, |settings| settings.bookmarks_bar = true);
                }
            }
            (Admin, Target::Path { path, dir: false }) => {
                let p = path.clone();
                launch(move || {
                    if let Err(e) = rf_win::popup::startapps::launch_file_as_admin(&p)
                        && !rf_win::popup::startapps::is_cancelled(&e)
                    {
                        log::warn!("quick search: run as administrator: {e:#}");
                    }
                });
            }
            (Copy, Target::Path { path, .. }) => {
                let p = path.clone();
                let guard = LaunchGuard::new();
                rf_win::sta::run_clipboard(move |owner| {
                    let _guard = guard;
                    if let Err(e) = rf_win::clipboard::set_files(owner, &[p], rf_win::fileops::Transfer::Copy) {
                        log::warn!("quick search: copy: {e:#}");
                    }
                });
            }
            (OpenWith | Properties, Target::Path { path, .. }) => {
                let p = path.clone();
                let guard = LaunchGuard::new();
                rf_win::sta::run(move |_| {
                    let _guard = guard;
                    let result = if action == OpenWith { rf_win::shell::open_with(&p) } else { rf_win::shell::properties(&p) };
                    if let Err(e) = result {
                        log::warn!("quick search: {action:?}: {e:#}");
                    }
                });
            }
            (More, Target::Path { path, .. }) => {
                let p = path.clone();
                shell_command(move |owner| ctxmenu::show_for_one(owner, &p, screen, false, &[]), cx);
            }
            _ => return,
        }
        close_later(cx);
    }
}

fn shell_command(run: impl FnOnce(MenuOwner) -> anyhow::Result<MenuOutcome> + Send + 'static, cx: &mut App) {
    let guard = LaunchGuard::new();
    let (tx, rx) = futures::channel::oneshot::channel();
    rf_win::sta::run_menu(move |owner| {
        let _ = tx.send(run(owner));
    });
    cx.spawn(async move |cx| {
        let _guard = guard;
        match rx.await {
            Ok(Ok(MenuOutcome::OpenLocation(p))) => {
                let msg = format!("{}{}", crate::workspace::SELECT_HERE_PREFIX, p.display());
                cx.update(|cx| crate::workspace::route_ipc(msg, cx));
            }
            Ok(Err(e)) if !rf_win::popup::startapps::is_cancelled(&e) => log::warn!("quick search: shell command: {e:#}"),
            _ => {}
        }
    }).detach();
}

// Keep command IDs tied to the exact shell menu that supplied them. Its COM
// objects belong to the menu thread and must also be released on dismissal.
struct Session(u64);

impl Drop for Session {
    fn drop(&mut self) {
        let id = self.0;
        rf_win::sta::run_menu(move |_| ctxmenu::release(id));
    }
}

fn app_icon(verb: &str) -> Option<L> {
    Some(match verb.to_ascii_lowercase().as_str() {
        "runas" => L::ShieldCheck,
        "openfilelocation" | "opencontaining" => L::FolderOpen,
        "opennewwindow" => L::AppWindow,
        "pintostartscreen" | "taskbarpin" | "startpin" => L::Pin,
        "unpinfromstartscreen" | "taskbarunpin" | "startunpin" => L::PinOff,
        "uninstall" => L::Trash,
        "properties" => L::Info,
        _ => return None,
    })
}

fn load_app_actions(path: PathBuf, screen: (i32, i32), menu: WeakEntity<fluent_menu::MenuView>, mut rows: Vec<Row>, cx: &mut App) {
    let (tx, rx) = futures::channel::oneshot::channel();
    rf_win::sta::run_menu(move |owner| {
        let result = ctxmenu::build_deferring(owner, &ShellTarget::One(path)).ok().map(|(id, items)| (Session(id), items));
        let _ = tx.send(result);
    });
    cx.spawn(async move |cx| {
        let Ok(result) = rx.await else { return };
        cx.update(|cx| {
            let Some(menu) = menu.upgrade().filter(|m| fluent_menu::is_showing(m, cx)) else { return };
            let mut extra = Vec::new();
            if let Some((session, items)) = result {
                let session = Rc::new(session);
                for it in items {
                    let Some(icon) = app_icon(&it.verb) else { continue };
                    if it.id == 0 || it.separator {
                        continue;
                    }
                    let (session, id) = (session.clone(), it.id);
                    let row = Row::action(it.label, MenuIcon::Lucide(icon), move |_, cx| {
                        let token = session.0;
                        shell_command(move |owner| ctxmenu::invoke(owner, token, id, screen), cx);
                        cx.defer(close);
                    });
                    extra.push(row.enabled(it.enabled));
                }
            }
            // Replace the loading row without disturbing Open or Remove from list.
            rows.splice(1..=1, extra);
            menu.update(cx, |m, cx| m.set_root(rows, cx));
        });
    }).detach();
}

#[cfg(test)]
mod tests {
    use super::{Command::*, Target, app_icon, commands, menu_key};
    use gpui::Modifiers;

    #[cfg(windows)]
    #[test]
    fn files_folders_and_drive_roots_have_different_actions() {
        let actions = |p: &str, dir| commands(&Target::Path { path: p.into(), dir }, false);
        assert_eq!(actions(r"C:\work\notes.txt", false), [Open, OpenWith, Location, Preview, Copy, CopyPath, Properties, More]);
        assert_eq!(actions(r"C:\work", true), [Open, NewTab, SearchFolder, Location, Terminal, Bookmark, Preview, Copy, CopyPath, Properties, More]);
        assert_eq!(actions(r"C:\", true), [Open, NewTab, SearchFolder, Terminal, Bookmark, Preview, CopyPath, Properties, More]);
        assert!(actions("tool.EXE", false).contains(&Admin));
        assert!(!actions("notes.exe.pdf", false).contains(&Admin));
        assert!(!actions("folder.exe", true).contains(&Admin));
    }

    #[test]
    fn apps_use_windows_actions_and_recent_removal_is_separate() {
        assert_eq!(commands(&Target::App { id: "app".into(), name: "Example".into() }, true), [Open, Forget]);
        assert_eq!(commands(&Target::Url { url: "https://example.com".into() }, false), [Open, CopyLink]);
        for verb in ["RunAs", "OpenFileLocation", "OpenNewWindow", "UnpinFromStartScreen", "TaskbarPin", "Uninstall"] {
            assert!(app_icon(verb).is_some());
        }
        assert!(app_icon("open").is_none());
        assert!(app_icon("delete").is_none());
        assert!(app_icon("link").is_none());
        assert!(app_icon("TASKBARUNPIN").is_some());
    }

    #[test]
    fn plain_right_opens_actions_but_modified_arrows_still_edit_text() {
        let plain = Modifiers::default();
        assert!(menu_key("right", &plain));
        assert!(menu_key("menu", &plain));
        assert!(menu_key("f10", &Modifiers { shift: true, ..plain }));
        assert!(menu_key("k", &Modifiers { control: true, ..plain }));
        assert!(!menu_key("k", &plain));
        assert!(!menu_key("right", &Modifiers { shift: true, ..plain }));
        assert!(!menu_key("right", &Modifiers { control: true, ..plain }));
        assert!(!menu_key("left", &plain));
    }
}

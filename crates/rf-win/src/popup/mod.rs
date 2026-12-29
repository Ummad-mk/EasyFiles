//! Shared window, popup, fullscreen, spring, and app-launch utilities used across the file manager.

pub mod covered;
pub mod dragkeys;
pub mod fullscreen;
pub mod hover;
pub mod iconload;
pub mod iconpick;
pub mod icons;
pub mod iconwatch;
pub mod identity;
pub mod ownpins;
pub mod island;
pub mod launch;
pub mod layout;
pub mod linkicon;
pub mod magnify;
pub mod model;
pub mod monitors;
mod msilink;
pub mod panel;
pub mod pinorder;
pub mod pins;
pub mod resample;
pub mod searchmark;
pub mod size;
pub mod spring;
pub mod startapps;
pub mod startlist;
pub mod startpage;
pub mod startpane;
pub mod startpins;
pub mod startrecent;
pub mod startuser;
pub mod system;
pub mod band;
pub mod band_backdrop;
pub mod calendar;
pub mod clock;
pub mod startdrag;
pub mod taskmgr;
pub mod thin;
pub mod toastpos;
pub mod winops;

pub use layout::{Islands, Rect, Widths};
pub use model::{ClickAction, DockApp, DockItem, HiddenPlaces, IconMiddleClick, IconSource, Launch, PinnedApp, Place};

/// The window in front for focus checks: its root owner (a dialog of an app counts as that app being in front), 0 when none.
pub fn foreground_root() -> isize {
    root_in_front(unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() }).0 as isize
}

fn root_in_front(fg: windows::Win32::Foundation::HWND) -> windows::Win32::Foundation::HWND {
    use windows::Win32::UI::WindowsAndMessaging::{GA_ROOT, GA_ROOTOWNER, GWL_EXSTYLE, GetAncestor, GetWindowLongPtrW, WS_EX_APPWINDOW};
    unsafe {
        if fg.0.is_null() {
            return fg;
        }
        let own_button = GetWindowLongPtrW(fg, GWL_EXSTYLE) as u32 & WS_EX_APPWINDOW.0 != 0;
        choose_root(fg, GetAncestor(fg, GA_ROOTOWNER), GetAncestor(fg, GA_ROOT), own_button)
    }
}

fn choose_root(
    fg: windows::Win32::Foundation::HWND,
    owner: windows::Win32::Foundation::HWND,
    root: windows::Win32::Foundation::HWND,
    own_button: bool,
) -> windows::Win32::Foundation::HWND {
    let owner = if owner.0.is_null() { fg } else { owner };
    let root = if root.0.is_null() { fg } else { root };
    if owner == fg && root != fg {
        root
    } else if own_button && root == fg {
        fg
    } else {
        owner
    }
}

pub fn foreground_among(windows: &[isize]) -> isize {
    use windows::Win32::UI::WindowsAndMessaging::{GA_ROOT, GetAncestor, GetForegroundWindow};
    let (root, itself) = unsafe {
        let fg = GetForegroundWindow();
        (root_in_front(fg).0 as isize, if fg.0.is_null() { 0 } else { GetAncestor(fg, GA_ROOT).0 as isize })
    };
    if !windows.contains(&root) && windows.contains(&itself) { itself } else { root }
}
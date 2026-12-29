//! "How easyfiles runs": one choice in Settings that sets the file-manager integration switches together.
//!
//! The two modes are:
//! * beside Explorer: an app, nothing of Windows is changed;
//! * instead of Explorer: folders and Win+E open in easyfiles (default file manager, Explorer's folder windows caught), and it starts
//!   with Windows and waits in the background so Win+E is caught at once.

/// What is on now, as the card reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Facts {
    pub default_fm: bool,
    pub catch_explorer: bool,
    pub background: bool,
    pub start_with_windows: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Beside,
    Instead,
}

impl Mode {
    pub const ALL: [Mode; 2] = [Mode::Beside, Mode::Instead];
}

/// The mode the switches make, or `None` ("Custom") when they make none.
pub fn mode_of(f: &Facts) -> Option<Mode> {
    match (f.default_fm, f.catch_explorer, f.background) {
        (false, false, _) => Some(Mode::Beside),
        (true, true, true) => Some(Mode::Instead),
        _ => None,
    }
}

/// What choosing a mode changes: `None` leaves a switch as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Plan {
    pub default_fm: Option<bool>,
    pub catch_explorer: Option<bool>,
    pub background: Option<bool>,
    pub start_with_windows: Option<bool>,
}

/// What choosing `to` changes, from what is on now.
pub fn plan(to: Mode, now: &Facts) -> Plan {
    let mut p = Plan::default();
    let set = |slot: &mut Option<bool>, current: bool, want: bool| {
        if current != want {
            *slot = Some(want);
        }
    };
    let (fm, catch, bg, start) = match to {
        Mode::Beside => (false, false, None, None),
        Mode::Instead => (true, true, Some(true), Some(true)),
    };
    let start = start.filter(|_| !cfg!(target_os = "linux"));
    set(&mut p.default_fm, now.default_fm, fm);
    set(&mut p.catch_explorer, now.catch_explorer, catch);
    if let Some(bg) = bg {
        set(&mut p.background, now.background, bg);
    }
    if let Some(start) = start {
        set(&mut p.start_with_windows, now.start_with_windows, start);
    }
    p
}

/// Whether a mode can be chosen. A portable copy that can go away does not become the program that opens folders.
pub fn can_choose(to: Mode, now: &Facts, copy_can_go_away: bool) -> bool {
    !copy_can_go_away || plan(to, now).default_fm != Some(true)
}

/// The facts of the plain settings (the rest live in Windows' registry and are read by the card).
pub fn facts(s: &crate::settings::Settings, default_fm: bool, start_with_windows: bool) -> Facts {
    Facts { default_fm, catch_explorer: s.catch_explorer_windows, background: s.run_in_background, start_with_windows }
}

/// The plain settings of a plan put into `s` (the registry's part is the card's).
pub fn apply_settings(s: &mut crate::settings::Settings, plan: &Plan) {
    if let Some(v) = plan.catch_explorer {
        s.catch_explorer_windows = v;
    }
    if let Some(v) = plan.background {
        s.run_in_background = v;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(default_fm: bool, catch_explorer: bool, background: bool) -> Facts {
        Facts { default_fm, catch_explorer, background, start_with_windows: false }
    }

    #[test]
    fn the_switches_make_one_mode_or_custom() {
        assert_eq!(mode_of(&Facts::default()), Some(Mode::Beside));
        assert_eq!(plan(Mode::Instead, &Facts::default()).start_with_windows, (!cfg!(target_os = "linux")).then_some(true));
        assert_eq!(mode_of(&facts(false, false, true)), Some(Mode::Beside));
        assert_eq!(mode_of(&facts(true, true, true)), Some(Mode::Instead));
        assert_eq!(mode_of(&facts(true, false, false)), None);
    }

    #[test]
    fn choosing_a_mode_makes_the_switches_read_as_that_mode() {
        for now in [Facts::default(), facts(true, true, true), facts(true, false, true)] {
            for to in Mode::ALL {
                let p = plan(to, &now);
                let after = Facts {
                    default_fm: p.default_fm.unwrap_or(now.default_fm),
                    catch_explorer: p.catch_explorer.unwrap_or(now.catch_explorer),
                    background: p.background.unwrap_or(now.background),
                    start_with_windows: p.start_with_windows.unwrap_or(now.start_with_windows),
                };
                assert_eq!(mode_of(&after), Some(to));
            }
        }
    }

    #[test]
    fn a_portable_copy_has_no_mode_that_would_make_it_open_folders() {
        for on in [false, true] {
            let now = facts(on, on, on);
            for to in Mode::ALL {
                assert_eq!(can_choose(to, &now, true), on || to == Mode::Beside);
                assert!(can_choose(to, &now, false));
            }
        }
    }
}

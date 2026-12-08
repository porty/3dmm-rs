//! The player's keys and when its full-screen controls hide, as plain functions of what
//! they depend on (so they can be tested without a window).

use mm_gui::{Key, KeyEvent, KeyInfo};

/// What a key asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    /// Seconds back or on.
    Seek(f64),
    /// A frame on (`true`) or back.
    Frame(bool),
    /// Volume a step up (`1`) or down (`-1`).
    Volume(f32),
    Rewind,
    End,
    /// A scene back (`-1`) or on.
    Scene(isize),
    Escape,
    Play,
    FullScreen,
    /// A speed slower (`-1`) or faster.
    Speed(isize),
    /// One of `SPEEDS`.
    SpeedIndex(usize),
    Smooth,
    Mute,
    Motion,
    Text,
    /// Tab: shows hidden full-screen controls (otherwise left to focus movement).
    Reveal,
}

impl Action {
    /// Holding the key repeats it: steps do, toggles don't (a held F would flip full screen
    /// on and off).
    fn repeats(self) -> bool {
        matches!(
            self,
            Action::Seek(_) | Action::Frame(_) | Action::Volume(_) | Action::Scene(_)
        )
    }
}

/// What key `e` does in the player, if anything.
pub fn key_action(e: &KeyEvent, info: KeyInfo) -> Option<Action> {
    let m = e.mods;
    // AltGr arrives as Ctrl+Alt on Windows (Rune sets `cmd` with Ctrl there): `<` and `>`
    // typed with it are still ours.
    let altgr_char =
        m.ctrl && m.alt && !m.logo && matches!(&e.key, Key::Text(s) if s == "<" || s == ">");
    // Other chords are the browser's or the system's (Ctrl+F, Ctrl+R, ⌘W…), not ours.
    if (m.cmd || m.ctrl || m.alt || m.logo) && !altgr_char {
        return None;
    }
    let shift = m.shift;
    let a = match &e.key {
        Key::Left if shift => Action::Seek(-5.0),
        Key::Right if shift => Action::Seek(5.0),
        Key::Left => Action::Frame(false),
        Key::Right => Action::Frame(true),
        Key::Up => Action::Volume(1.0),
        Key::Down => Action::Volume(-1.0),
        Key::Home => Action::Rewind,
        Key::End => Action::End,
        // A control with the keyboard (a text field) keeps Page Up and Down.
        Key::PageUp if !info.focused => Action::Scene(-1),
        Key::PageDown if !info.focused => Action::Scene(1),
        Key::Escape => Action::Escape,
        Key::Tab => Action::Reveal,
        Key::Text(s) if s == " " || s.eq_ignore_ascii_case("k") => Action::Play,
        Key::Text(s) if s.eq_ignore_ascii_case("f") => Action::FullScreen,
        Key::Text(s) if s == "<" || s == "," && shift => Action::Speed(-1),
        Key::Text(s) if s == ">" || s == "." && shift => Action::Speed(1),
        Key::Text(s) if s.eq_ignore_ascii_case("s") => Action::Smooth,
        Key::Text(s) if s.eq_ignore_ascii_case("m") => Action::Mute,
        Key::Text(s) if s.eq_ignore_ascii_case("b") => Action::Motion,
        Key::Text(s) if s.eq_ignore_ascii_case("t") => Action::Text,
        Key::Text(s) if ["1", "2", "3", "4"].contains(&s.as_str()) => {
            Action::SpeedIndex(s.parse::<usize>().unwrap_or(2) - 1)
        }
        _ => return None,
    };
    (!info.repeat || a.repeats()).then_some(a)
}

/// Whether a double-click at `t` toggles full screen, `last` being when one last did: not
/// within the double-click interval of it (the same double-click, seen twice).
pub fn fresh_double_click(last: Option<f64>, t: f64) -> bool {
    last.is_none_or(|l| (t - l).abs() >= crate::DOUBLE_CLICK_S)
}

/// What decides whether the full-screen controls hide.
pub struct HideState {
    pub fullscreen: bool,
    pub playing: bool,
    /// Something keeps them up: a menu open, the pointer resting on them, the keyboard in
    /// them, a wait-for-click pause.
    pub held: bool,
    /// The clock, and when the pointer last moved or a key did something (seconds).
    pub now: f64,
    pub last_activity: f64,
}

/// Whether the controls hide now, and when to look again (`None`: nothing will change
/// with time alone, so no wake-up; a paused movie in full screen sleeps).
pub fn controls_hiding(s: &HideState) -> (bool, Option<f64>) {
    if !s.fullscreen || !s.playing || s.held {
        return (false, None);
    }
    let at = s.last_activity + crate::CONTROLS_HIDE_S;
    if s.now >= at {
        (true, None)
    } else {
        (false, Some(at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mm_gui::rune::Mods as Modifiers;

    fn key(k: Key, mods: Modifiers) -> KeyEvent {
        KeyEvent { key: k, mods }
    }
    fn text(s: &str) -> Key {
        Key::Text(s.into())
    }

    #[test]
    fn toggles_ignore_repeats_and_steps_take_them() {
        let none = Modifiers::default();
        let first = KeyInfo::default();
        let held = KeyInfo {
            repeat: true,
            ..first
        };
        for k in ["f", "k", " ", "m", "s", "b", "t", "2", "<"] {
            assert!(key_action(&key(text(k), none), first).is_some(), "{k}");
            assert_eq!(key_action(&key(text(k), none), held), None, "{k}");
        }
        for k in [Key::Left, Key::Right, Key::Up, Key::Down, Key::PageDown] {
            assert!(key_action(&key(k.clone(), none), held).is_some(), "{k:?}");
        }
        assert_eq!(key_action(&key(Key::Home, none), held), None);
    }

    #[test]
    fn chords_are_left_alone_but_altgr_types() {
        // Off macOS Rune sets `cmd` with Ctrl.
        let ctrl = Modifiers {
            ctrl: true,
            cmd: true,
            ..Default::default()
        };
        let altgr = Modifiers {
            ctrl: true,
            cmd: true,
            alt: true,
            ..Default::default()
        };
        let k = KeyInfo::default();
        assert_eq!(key_action(&key(text("f"), ctrl), k), None);
        assert_eq!(key_action(&key(text("f"), altgr), k), None);
        assert_eq!(
            key_action(&key(text("<"), altgr), k),
            Some(Action::Speed(-1))
        );
        assert_eq!(
            key_action(&key(text(">"), altgr), k),
            Some(Action::Speed(1))
        );
        assert_eq!(key_action(&key(text("<"), ctrl), k), None);
    }

    #[test]
    fn page_keys_stay_with_a_focused_control() {
        let none = Modifiers::default();
        let focused = KeyInfo {
            focused: true,
            ..Default::default()
        };
        assert_eq!(key_action(&key(Key::PageUp, none), focused), None);
        assert_eq!(
            key_action(&key(Key::PageUp, none), KeyInfo::default()),
            Some(Action::Scene(-1))
        );
        assert_eq!(key_action(&key(text("q"), none), KeyInfo::default()), None);
    }

    #[test]
    fn tab_reveals_and_one_double_click_toggles_once() {
        let none = Modifiers::default();
        assert_eq!(
            key_action(&key(Key::Tab, none), KeyInfo::default()),
            Some(Action::Reveal)
        );
        assert!(fresh_double_click(None, 3.0));
        assert!(!fresh_double_click(Some(3.0), 3.1));
        assert!(fresh_double_click(Some(3.0), 3.5));
    }

    #[test]
    fn controls_hide_only_while_playing_untouched() {
        let s = |playing, held, now| HideState {
            fullscreen: true,
            playing,
            held,
            now,
            last_activity: 10.0,
        };
        let t = crate::CONTROLS_HIDE_S;
        assert_eq!(
            controls_hiding(&s(true, false, 10.5)),
            (false, Some(10.0 + t))
        );
        assert_eq!(controls_hiding(&s(true, false, 10.0 + t)), (true, None));
        // Paused, held (a menu, the pointer, the keyboard, a click pause): up, no wake-ups.
        assert_eq!(controls_hiding(&s(false, false, 50.0)), (false, None));
        assert_eq!(controls_hiding(&s(true, true, 50.0)), (false, None));
        let windowed = HideState {
            fullscreen: false,
            ..s(true, false, 50.0)
        };
        assert_eq!(controls_hiding(&windowed), (false, None));
    }
}

//! The window's own state (no content needed): the layout and its preferences, the
//! library's tabs, the menus and their commands, the keys.

use super::*;

fn bare() -> Studio {
    Studio::new(None, String::new())
}

fn key(k: Key) -> KeyEvent {
    KeyEvent {
        key: k,
        mods: Default::default(),
    }
}

fn text(s: &str) -> KeyEvent {
    key(Key::Text(s.into()))
}

#[test]
fn panels_hide_show_and_reset() {
    let mut s = bare();
    assert!(s.layout.library && s.layout.inspector);
    assert!(s.key(&text("[")));
    assert!(!s.layout.library);
    assert!(s.key(&text("]")));
    assert!(!s.layout.inspector);
    s.set_library_w(9999.0);
    assert_eq!(s.layout.library_w, prefs::PANEL_MAX_W);
    s.reset_layout();
    assert_eq!(s.layout, prefs::Layout::default());
    // With preferences off (tests, --no-prefs), nothing is noted to be written.
    assert!(s.prefs_dirty.is_empty() && s.prefs_changed.is_none());
}

#[test]
fn layout_changes_are_remembered_once() {
    let mut s = bare();
    s.prefs_on = true;
    s.prefs = s.layout.prefs();
    s.toggle_library();
    assert_eq!(s.prefs_dirty.library, Some(false));
    assert!(s.prefs_changed.is_some());
    s.toggle_library();
    // Back to what was stored: the pending value follows (it is written as shown).
    assert_eq!(s.prefs_dirty.library, Some(true));
    s.set_inspector_w(400.4);
    assert_eq!(s.prefs_dirty.inspector_w, Some(400.0));
}

#[test]
fn library_tabs_open_the_library() {
    let mut s = bare();
    s.toggle_library();
    assert!(!s.library_shows(LibTab::Actors));
    assert!(s.key(&text("n")));
    assert!(s.library_shows(LibTab::Sounds));
    assert!(s.key(&text("a")));
    assert!(s.library_shows(LibTab::Actors));
    s.ask_new_scene();
    assert!(s.library_shows(LibTab::Backgrounds));
    assert_eq!(s.bg_choice, None);
    s.open_library(LibTab::Text);
    assert!(s.library_shows(LibTab::Text));
    assert!(library::filter_keeps("", "Bella"));
    assert!(library::filter_keeps(" bel ", "Bella"));
    assert!(!library::filter_keeps("zz", "Bella"));
}

#[test]
fn unsaved_marker_and_notices() {
    let mut s = bare();
    assert_eq!(s.title_text(), "Untitled.3mm");
    s.project.unsaved = true;
    assert_eq!(s.title_text(), "Untitled.3mm •");
    assert!(s.window_title().starts_with("Untitled.3mm • — "));
    s.clock = 10.0;
    s.notify("Saved");
    assert_eq!(s.toast, Some(("Saved".to_string(), 10.0 + TOAST_S)));
}

#[test]
fn inspector_sections_collapse() {
    use inspector::Section;
    let mut s = bare();
    assert!(s.section_open(Section::Transform) && s.inspector_shows_sounds());
    s.toggle_section(Section::Sounds);
    assert!(!s.section_open(Section::Sounds) && !s.inspector_shows_sounds());
    assert!(s.section_open(Section::Transform));
    s.toggle_section(Section::Sounds);
    assert!(s.section_open(Section::Sounds));
    // A hidden inspector shows no sounds.
    s.toggle_inspector();
    assert!(!s.inspector_shows_sounds());
}

#[test]
fn held_keys_repeat_only_steps() {
    let held = mm_gui::KeyInfo {
        repeat: true,
        focused: false,
    };
    let mut s = bare();
    // Toggles happen once: a held "[" or "?" is taken but does nothing more.
    assert!(s.key_input(&text("["), held));
    assert!(s.layout.library);
    assert!(s.key_input(&text("?"), held));
    assert!(s.dialog.is_none());
    assert!(s.key_input(&text(" "), held));
    assert!(s.key_input(&text("k"), held));
    assert!(!s.playing);
    // Steps repeat.
    assert!(repeats(&text("j")) && repeats(&text("L")) && repeats(&key(Key::Right)));
    assert!(repeats(&key(Key::PageDown)) && !repeats(&key(Key::Delete)));
    assert!(!repeats(&text("v")) && !repeats(&text("k")));
    // A first press works as before.
    let first = mm_gui::KeyInfo {
        repeat: false,
        focused: false,
    };
    assert!(s.key_input(&text("["), first));
    assert!(!s.layout.library);
}

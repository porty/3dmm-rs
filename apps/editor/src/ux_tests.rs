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

#[test]
fn timeline_zoom_and_drops() {
    let mut s = bare();
    s.zoom_timeline(4.0);
    assert_eq!(s.zoom, 4.0);
    s.zoom_timeline(100.0);
    assert_eq!(s.zoom, 32.0);
    s.zoom_timeline(0.001);
    assert_eq!(s.zoom, 1.0, "zooming out stops at a fit");
    assert_eq!(drop_kind("Jungle.3MM"), Some(DropKind::Movie));
    assert_eq!(drop_kind("a.vmm"), Some(DropKind::Movie));
    assert_eq!(drop_kind("boom.Wav"), Some(DropKind::Sound));
    assert_eq!(drop_kind("Song.MP3"), Some(DropKind::Sound));
    assert_eq!(drop_kind("song.mid"), Some(DropKind::Sound));
    assert_eq!(drop_kind("pack.zip"), Some(DropKind::Pack));
    assert_eq!(drop_kind("notes.txt"), None);
    assert_eq!(drop_kind("noext"), None);
    // Something else is refused with a note; a sound needs a scene.
    s.dropped("notes.txt".into(), None, Vec::new());
    assert!(s.status.contains("drop a movie"));
    s.dropped("boom.wav".into(), None, vec![0; 8]);
    assert!(s.status.contains("add a scene first"));
    // A zip that isn't one says so.
    s.dropped("pack.zip".into(), None, b"not a zip".to_vec());
    assert!(s.status.contains("pack.zip"), "{}", s.status);
}

#[test]
fn focused_fields_keep_their_keys() {
    let focused = mm_gui::KeyInfo {
        repeat: false,
        focused: true,
    };
    let mut s = bare();
    let cut = KeyEvent {
        key: Key::Command('x'),
        mods: Default::default(),
    };
    assert!(
        !s.key_input(&cut, focused),
        "a field's Ctrl+X is the field's"
    );
    assert!(!s.key_input(&key(Key::PageDown), focused));
    // Esc with nothing to cancel deselects.
    s.selected = Some(7);
    assert!(s.key(&key(Key::Escape)));
    assert!(s.selected.is_none());
}

/// Dropped files are read to a limit, from regular files only.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn dropped_reads_are_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("a.wav");
    std::fs::write(&p, [7u8; 10]).unwrap();
    assert_eq!(read_bounded(&p, 10).unwrap().len(), 10);
    assert!(read_bounded(&p, 9).unwrap_err().contains("larger"));
    assert!(read_bounded(dir.path(), 1 << 20).is_err(), "a directory");
    #[cfg(unix)]
    {
        // A device reports no length and never ends: refused, through a link too.
        assert!(read_bounded(std::path::Path::new("/dev/zero"), 16).is_err());
        let l = dir.path().join("zero.wav");
        std::os::unix::fs::symlink("/dev/zero", &l).unwrap();
        assert!(read_bounded(&l, 16).unwrap_err().contains("regular"));
    }
}

#[test]
fn keys_choose_the_transform_tools() {
    let mut s = bare();
    for kind in gizmo::Kind::ALL {
        assert!(s.key(&text(kind.key())));
        assert_eq!(s.tool, Tool::Transform(kind));
        // With no movie there is nothing to turn, and no harm done.
        s.present();
        assert!(s.gizmo.is_none());
        s.click_stage(272.0, 200.0);
        assert!(s.transform_hint().0.starts_with("Click an actor"));
        assert!(s.key(&key(Key::Escape)));
        assert_eq!(s.tool, Tool::Select);
    }
}

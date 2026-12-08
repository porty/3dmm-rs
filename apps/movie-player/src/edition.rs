//! The edition of the CD the sounds and 3-D fonts come from, when both the US and the UK
//! content are there (`mm_content::edition`): the View options menu's *Edition* and
//! *Voices*, `--edition` and `--voices`, and where the choice is remembered (the settings
//! file's `edition` and `voices`; in a browser, its storage).
//!
//! On the desktop the player keeps the content with every edition found
//! ([`Player::full_lib`]) and makes the library it plays with from it; in a browser the
//! content panel (`mm_web::Content`) does, holding the second disc's differing files after
//! a zip or ISO of the other edition is loaded.

use mm_content::{Edition, EditionChoice, EditionUse};
use mm_gui::El;
use mm_gui::Theme;
use mm_gui::widgets::{menu_choice, menu_heading, menu_item};

use crate::Player;

/// `--edition` / `--voices` value.
pub fn parse(flag: &str, v: &str) -> Result<Edition, String> {
    Edition::parse(v).ok_or_else(|| format!("{flag} us or uk, not {v:?}"))
}

#[cfg(target_arch = "wasm32")]
const WEB_KEYS: [&str; 2] = ["3dmm-rs.edition", "3dmm-rs.voices"];

/// The remembered choice (desktop: the settings file and the environment; browser: its
/// storage), under the command line's.
pub fn remembered(args: EditionChoice, prefs_on: bool) -> EditionChoice {
    #[cfg(not(target_arch = "wasm32"))]
    let stored = if prefs_on && !mm_gui::rune::is_headless() {
        mm_content::locate::edition_choice(EditionChoice::default())
    } else {
        EditionChoice::from_env()
    };
    #[cfg(target_arch = "wasm32")]
    let stored = if prefs_on {
        EditionChoice {
            edition: mm_gui::web::pref(WEB_KEYS[0])
                .as_deref()
                .and_then(Edition::parse),
            voices: mm_gui::web::pref(WEB_KEYS[1])
                .as_deref()
                .and_then(Edition::parse),
        }
    } else {
        EditionChoice::default()
    };
    stored.overridden_by(args)
}

impl Player {
    /// What the content holds and uses.
    fn edition_use(&self) -> &EditionUse {
        #[cfg(target_arch = "wasm32")]
        return &self.web.content.edition;
        #[cfg(not(target_arch = "wasm32"))]
        &self.edition_use
    }

    /// Choose the editions (from the menu): the library is made again, the open movie
    /// opened again where it was, and the choice remembered.
    pub fn set_edition(&mut self, choice: EditionChoice) {
        if choice == self.edition {
            return;
        }
        self.edition = choice;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.rebuild_library();
            if self.prefs_on
                && !mm_gui::rune::is_headless()
                && let Err(e) = mm_content::locate::Settings::remember_edition_choice(choice)
            {
                self.status = format!("Edition not remembered: {e}");
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            // The new library comes with the next tick (`web_tick` reopens the movie).
            self.web.content.set_edition_choice(choice);
            if self.prefs_on {
                let v = |e: Option<Edition>| e.map_or("auto", Edition::key).to_string();
                mm_gui::web::set_pref(WEB_KEYS[0], &v(choice.edition));
                mm_gui::web::set_pref(WEB_KEYS[1], &v(choice.voices));
            }
        }
    }

    /// The library made again from [`Player::full_lib`] with the choice, and the open movie
    /// opened again with it.
    #[cfg(not(target_arch = "wasm32"))]
    fn rebuild_library(&mut self) {
        let Some(full) = self.full_lib.clone() else {
            return;
        };
        let (lib, used) = full.with_edition(self.edition);
        self.lib = Some(std::sync::Arc::new(lib));
        self.edition_use = used;
        self.reopen();
    }

    /// Open the movie that is open again with the library as it is now, at the same place
    /// (its sounds and 3-D text come from the library).
    pub fn reopen(&mut self) {
        let Some(s) = self.session.as_ref() else {
            return;
        };
        let (name, bytes) = (s.name.clone(), s.movie.file.bytes().to_vec());
        let (pos, playing) = (self.pos_ms, self.playing);
        self.open_bytes_now(name, bytes);
        if self.session.is_some() {
            self.seek_time(pos);
            self.playing = playing;
            let d = self.edition_use().describe();
            if !d.is_empty() {
                self.status += &format!(" · {d}");
            }
        }
    }

    /// Another copy of the content, chosen in the menu: when it is the other edition, its
    /// differing files are added (and where it is remembered, `content.us` / `content.uk`).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn add_other_edition(&mut self, path: std::path::PathBuf) {
        use mm_content::Library;
        let Some(full) = self.full_lib.clone() else {
            return;
        };
        let other = match Library::open_path(&path) {
            Ok(l) => l,
            Err(e) => {
                self.status = format!("{}: {e}", path.display());
                return;
            }
        };
        let Some(e) = other.edition() else {
            self.status = format!(
                "{}: not the US or the UK 3D Movie Maker CD (or its folder)",
                path.display()
            );
            return;
        };
        if full.editions().contains(&e) {
            self.status = format!("{}: the {e} edition, which is here already", path.display());
            return;
        }
        let Some(part) = other.edition_part(false) else {
            return;
        };
        let mut full = (*full).clone();
        full.merge(part);
        self.full_lib = Some(std::sync::Arc::new(full));
        self.status = format!("{}: the {e} edition", path.display());
        if self.prefs_on && !mm_gui::rune::is_headless() {
            match mm_content::locate::Settings::remember_edition_content(e, &path) {
                Ok(Some(f)) => self.status += &format!(" (remembered in {})", f.display()),
                Ok(None) => {}
                Err(err) => self.status += &format!(" (not remembered: {err})"),
            }
        }
        // Now that it is there, the remembered choice may ask for it.
        self.rebuild_library();
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn on_other_edition(&mut self, r: mm_gui::rune::FileDialogResult) {
        match r {
            Ok(Some(p)) => self.add_other_edition(p),
            Ok(None) => {}
            Err(e) => {
                self.status = format!(
                    "No file dialog here ({e}): set content.us or content.uk in the settings file"
                )
            }
        }
    }

    /// The View options menu's *Edition* part: with both editions, US or UK for everything,
    /// and for the voices alone; with one, which it is (and, on the desktop, a way to add
    /// the other).
    pub fn edition_menu(&self, theme: &Theme, items: &mut Vec<El>) {
        let used = self.edition_use();
        if used.available.is_empty() {
            return;
        }
        items.push(menu_heading(theme, "Edition"));
        if !used.can_choose() {
            let e = used.available[0];
            items.push(menu_item(
                theme,
                "opt-edition-only",
                &format!("{e} (only this one is here)"),
                "",
                Some(true),
                |_: &mut Player, _| {},
            ));
            #[cfg(not(target_arch = "wasm32"))]
            {
                let other = e.other();
                items.push(menu_item(
                    theme,
                    "opt-edition-add-folder",
                    &format!("Add the {other} CD or folder…"),
                    "",
                    None,
                    move |s: &mut Player, tx| {
                        s.menu = None;
                        tx.open_folder(
                            mm_gui::rune::FileDialogOptions {
                                title: format!("Choose the {other} 3D Movie Maker CD or folder"),
                                ..Default::default()
                            },
                            |s: &mut Player, r, _| s.on_other_edition(r),
                        );
                    },
                ));
                items.push(menu_item(
                    theme,
                    "opt-edition-add-iso",
                    &format!("Add the {other} ISO image…"),
                    "",
                    None,
                    move |s: &mut Player, tx| {
                        s.menu = None;
                        tx.open_file(
                            mm_gui::rune::FileDialogOptions {
                                title: format!("Choose an ISO image of the {other} CD"),
                                filters: vec![
                                    ("CD images".into(), vec!["iso".into(), "ISO".into()]),
                                    ("All files".into(), vec!["*".into()]),
                                ],
                                ..Default::default()
                            },
                            |s: &mut Player, r, _| s.on_other_edition(r),
                        );
                    },
                ));
            }
            return;
        }
        let fonts = used.fonts;
        let sounds = used.sounds;
        for e in Edition::ALL {
            items.push(menu_choice(
                theme,
                &format!("opt-edition-{}", e.key()),
                &format!("{e}"),
                "",
                fonts == Some(e) && sounds == Some(e),
                move |s: &mut Player, _| s.set_edition(EditionChoice::all(e)),
            ));
        }
        for e in Edition::ALL {
            let Some(f) = fonts.filter(|&f| f != e) else {
                continue;
            };
            items.push(menu_choice(
                theme,
                &format!("opt-voices-{}", e.key()),
                &format!("{f}, {e} voices"),
                "",
                fonts == Some(f) && sounds == Some(e),
                move |s: &mut Player, _| {
                    s.set_edition(EditionChoice {
                        edition: Some(f),
                        voices: Some(e),
                    })
                },
            ));
        }
    }
}

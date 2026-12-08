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
/// storage), under the command line's, and what was ignored there (values that aren't an
/// edition).
pub fn remembered(args: EditionChoice, prefs_on: bool) -> (EditionChoice, Vec<String>) {
    #[cfg(not(target_arch = "wasm32"))]
    let (stored, problems) = if prefs_on && !mm_gui::rune::is_headless() {
        mm_content::locate::edition_choice_checked(EditionChoice::default())
    } else {
        EditionChoice::from_env_checked()
    };
    #[cfg(target_arch = "wasm32")]
    let (stored, problems) = if prefs_on {
        EditionChoice::from_values_checked(
            |k| {
                let key = if k == EditionChoice::EDITION_KEY {
                    WEB_KEYS[0]
                } else {
                    WEB_KEYS[1]
                };
                mm_gui::web::pref(key)
            },
            |k| k.to_string(),
            " (remembered by this browser)",
        )
    } else {
        (EditionChoice::default(), Vec::new())
    };
    (stored.overridden_by(args), problems)
}

/// The open movie's file as it was opened: for a `.vmm`, the movie with its container
/// (the header and the expansions it carries) around it again, so opening it again keeps
/// them.
pub fn file_bytes(s: &mm_playback::Session) -> Vec<u8> {
    wrapped(s.movie.file.bytes(), s.vmm.as_ref())
}

fn wrapped(movie: &[u8], vmm: Option<&mm_movie::vmm::VmmInfo>) -> Vec<u8> {
    vmm.map_or_else(|| movie.to_vec(), |v| v.wrap(movie))
}

/// What to put back when the open movie doesn't open with another edition's files.
pub struct Rollback {
    pub edition: EditionChoice,
}

/// The open movie, opened again ([`Player::reopen`]): where it was, and what to put back
/// if that fails.
pub struct Resume {
    pos_ms: f64,
    playing: bool,
    rollback: Option<Rollback>,
}

impl Player {
    /// What the content holds and uses.
    fn edition_use(&self) -> &EditionUse {
        #[cfg(target_arch = "wasm32")]
        return &self.web.content.edition;
        #[cfg(not(target_arch = "wasm32"))]
        &self.edition_use
    }

    /// Choose the editions (from the menu): the library is made again and the open movie
    /// opened again where it was (on the loading thread). If it doesn't open with them,
    /// the previous choice comes back.
    pub fn set_edition(&mut self, choice: EditionChoice) {
        if choice == self.edition {
            return;
        }
        let prev = self.edition;
        self.edition = choice;
        self.remember_edition();
        #[cfg(not(target_arch = "wasm32"))]
        {
            let rollback = Rollback { edition: prev };
            self.rebuild_library(Some(rollback));
        }
        #[cfg(target_arch = "wasm32")]
        {
            // The new library comes with the next tick (`web_tick` opens the movie again).
            self.web.edition_rollback = Some(prev);
            self.web.content.set_edition_choice(choice);
        }
    }

    /// Write [`Player::edition`] where it is remembered.
    fn remember_edition(&mut self) {
        if !self.prefs_on {
            return;
        }
        let choice = self.edition;
        #[cfg(not(target_arch = "wasm32"))]
        if !mm_gui::rune::is_headless()
            && let Err(e) = mm_content::locate::Settings::remember_edition_choice(choice)
        {
            self.status = format!("Edition not remembered: {e}");
        }
        #[cfg(target_arch = "wasm32")]
        {
            let v = |e: Option<Edition>| e.map_or("auto", Edition::key).to_string();
            mm_gui::web::set_pref(WEB_KEYS[0], &v(choice.edition));
            mm_gui::web::set_pref(WEB_KEYS[1], &v(choice.voices));
        }
    }

    /// Content to play with (the content picker's): every edition in it, the library
    /// made with the choice (the other places looked at if it asks for an edition that
    /// isn't there).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn take_library(&mut self, mut full: mm_content::Library) {
        let want = [self.edition.sounds(), self.edition.fonts()];
        let have = full.editions();
        if want.into_iter().flatten().any(|e| !have.contains(&e)) {
            mm_content::locate::add_editions(&mut full, &self.alternates);
        }
        self.full_lib = Some(std::sync::Arc::new(full));
        self.lib = None;
        self.rebuild_library(None);
    }

    /// The library made again from [`Player::full_lib`] with the choice, and the open movie
    /// opened again with it when its sounds or fonts change.
    #[cfg(not(target_arch = "wasm32"))]
    fn rebuild_library(&mut self, rollback: Option<Rollback>) {
        let Some(full) = self.full_lib.clone() else {
            return;
        };
        let (lib, used) = full.with_edition(self.edition);
        let same = self.lib.is_some()
            && (used.sounds, used.fonts) == (self.edition_use.sounds, self.edition_use.fonts);
        self.edition_use = used;
        if same {
            return;
        }
        self.lib = Some(std::sync::Arc::new(lib));
        self.lib_gen += 1;
        self.reopen(rollback);
    }

    /// Open the movie that is open again with the library as it is now, at the same place
    /// (its sounds and 3-D text come from the library), on the loading thread: the movie
    /// plays on as it was until then. A load already running is done again with the new
    /// library when it ends ([`Loading::lib_gen`](crate::Loading)).
    pub fn reopen(&mut self, rollback: Option<Rollback>) {
        if self.loading.is_some() || self.pending.is_some() {
            return;
        }
        let Some(s) = self.session.as_ref() else {
            return;
        };
        let (name, bytes) = (s.name.clone(), file_bytes(s));
        let resume = Resume {
            pos_ms: self.pos_ms,
            playing: self.playing,
            rollback,
        };
        self.reload(name, bytes, resume);
    }

    /// The end of [`reopen`](Self::reopen).
    pub fn reopened(
        &mut self,
        name: &str,
        r: Result<mm_playback::Session, String>,
        resume: Resume,
    ) {
        let e = match r {
            Ok(s) => {
                if self.opened(name, Ok(s)) {
                    self.seek_time(resume.pos_ms);
                    self.playing = resume.playing;
                    let d = self.edition_use().describe();
                    if !d.is_empty() {
                        self.status += &format!(" · {d}");
                    }
                    return;
                }
                std::mem::take(&mut self.status)
            }
            Err(e) => e,
        };
        // The movie that was open stays; so does the edition it was open with.
        match resume.rollback {
            Some(rb) => {
                self.edition = rb.edition;
                self.remember_edition();
                // The library the open movie plays with (not opened again).
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(full) = self.full_lib.clone() {
                    let (lib, used) = full.with_edition(self.edition);
                    self.lib = Some(std::sync::Arc::new(lib));
                    self.edition_use = used;
                    self.lib_gen += 1;
                }
                #[cfg(target_arch = "wasm32")]
                self.web.content.set_edition_choice(rb.edition);
                self.status = format!("{e} · the edition was left as it was");
            }
            None => self.status = e,
        }
    }

    /// Look at the other places that may hold the other edition ([`Player::alternates`]),
    /// on a thread, once (they are taken).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn probe_editions(&mut self) {
        if self.alternates.is_empty() || self.probe.is_some() {
            return;
        }
        let Some(full) = self.full_lib.as_ref() else {
            return;
        };
        let mut have = full.editions();
        let paths = std::mem::take(&mut self.alternates);
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("find-editions".into())
            .spawn(move || {
                let mut parts = Vec::new();
                for p in paths {
                    if have.len() >= Edition::ALL.len() {
                        break;
                    }
                    let Ok(other) = mm_content::Library::open_path(&p) else {
                        continue;
                    };
                    if let Some(e) = other.edition()
                        && !have.contains(&e)
                        && let Some(part) = other.edition_part(false)
                    {
                        have.push(e);
                        parts.push(part);
                    }
                }
                let _ = tx.send(parts);
            });
        if spawned.is_ok() {
            self.probe = Some(rx);
        }
    }

    /// The other editions found by [`probe_editions`](Self::probe_editions), when they
    /// are: added to [`Player::full_lib`]. Whether something changed.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn poll_probe(&mut self) -> bool {
        let Some(rx) = self.probe.as_ref() else {
            return false;
        };
        let parts = match rx.try_recv() {
            Ok(p) => p,
            Err(std::sync::mpsc::TryRecvError::Empty) => return false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Vec::new(),
        };
        self.probe = None;
        let Some(full) = self.full_lib.clone() else {
            return false;
        };
        if parts.is_empty() {
            return true;
        }
        let mut full = (*full).clone();
        for p in parts {
            full.merge(p);
        }
        self.full_lib = Some(std::sync::Arc::new(full));
        self.rebuild_library(None);
        true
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
        self.rebuild_library(None);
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

    /// The other places are being looked at ([`probe_editions`](Self::probe_editions)).
    fn looking_for_editions(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        return self.probe.is_some();
        #[cfg(target_arch = "wasm32")]
        false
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
        for (i, p) in self.edition_problems.iter().enumerate() {
            items.push(menu_item(
                theme,
                &format!("opt-edition-ignored-{i}"),
                &format!("Ignored: {p}"),
                "",
                None,
                |_: &mut Player, _| {},
            ));
        }
        if !used.can_choose() {
            let e = used.available[0];
            items.push(menu_item(
                theme,
                "opt-edition-only",
                &if self.looking_for_editions() {
                    format!("{e} (looking for the {} edition…)", e.other())
                } else {
                    format!("{e} (only this one is here)")
                },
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

#[cfg(test)]
mod tests {
    use super::*;
    use mm_movie::vmm;

    /// A `.vmm` around `movie`, carrying one expansion and naming another.
    fn container(movie: &[u8]) -> Vec<u8> {
        let x = vmm::stored_zip(&[("x.cfg", b"Name=X\nType=Portable\nContent=Props\n")]).unwrap();
        vmm::Container::write(
            &[
                (b"3dmm", None),
                (b"X", Some(&x)),
                (b"3DMM Expansion Pack", None),
            ],
            movie,
        )
        .unwrap()
    }

    /// Opening the open movie again (another edition) starts from the file as it was: a
    /// `.vmm` keeps its container and expansions, not only the movie inside.
    #[test]
    fn a_vmm_is_opened_again_whole() {
        let movie = b"CHN2 stands in for a movie".to_vec();
        let file = container(&movie);
        let split = vmm::split(
            &mm_content::Library::new(),
            file.clone(),
            &vmm::Limits::default(),
        )
        .unwrap();
        assert_eq!(split.movie, movie);
        assert_eq!(wrapped(&split.movie, split.vmm.as_ref()), file);
        // A `.3mm` is itself.
        assert_eq!(wrapped(&movie, None), movie);
    }

    /// With the retail content and samples: a sample in a `.vmm`, opened, then opened again
    /// from [`file_bytes`], still has its container.
    #[test]
    fn a_vmm_session_is_opened_again_with_its_expansions() {
        let (Some(content), Some(movies)) = (
            std::env::var_os("MM_CONTENT_DIR"),
            std::env::var_os("MM_MOVIES_DIR"),
        ) else {
            eprintln!("MM_CONTENT_DIR / MM_MOVIES_DIR not set; skipping");
            return;
        };
        let Some(hospital) = std::env::split_paths(&movies)
            .flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten())
            .map(|e| e.path())
            .find(|p| {
                p.file_name()
                    .is_some_and(|n| n.eq_ignore_ascii_case("HOSPITAL.3MM"))
            })
        else {
            eprintln!("no HOSPITAL.3MM in MM_MOVIES_DIR; skipping");
            return;
        };
        let lib = mm_content::Library::open_path(std::path::Path::new(&content)).unwrap();
        let file = container(&std::fs::read(hospital).unwrap());
        let open = |bytes| {
            mm_playback::Session::open(&lib, "Hospital.vmm".into(), bytes, Default::default(), None)
                .unwrap()
        };
        let first = open(file.clone());
        assert!(first.vmm.is_some());
        let again_bytes = file_bytes(&first);
        assert_eq!(again_bytes, file);
        let again = open(again_bytes);
        let v = again.vmm.as_ref().expect("still a .vmm");
        assert_eq!(v.packages.len(), 1);
        assert_eq!(v.external, ["3DMM Expansion Pack"]);
        assert_eq!(again.pics.len(), first.pics.len());
    }
}

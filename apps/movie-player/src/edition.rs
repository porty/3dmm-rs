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

/// Whether the open movie was opened with the library the player has, and what to put
/// back if it can't be opened with a new one: the edition changes as a small state
/// machine, kept apart from any load (a load may be of another movie, may fail, may
/// finish after the library changed again).
///
/// Generations count the libraries: `lib` is the one the player has now, `session` the
/// one the open movie was opened with. When they differ (and nothing is loading) the open
/// movie is opened again ([`behind`](Self::behind)). `confirmed` is what the open movie
/// was opened with, from the first change that left it behind until it catches up or
/// that fails ([`reopen_failed`](Self::reopen_failed) gives it back).
#[derive(Debug)]
pub struct EditionSync<T> {
    lib: u64,
    session: Option<u64>,
    confirmed: Option<T>,
}

impl<T> Default for EditionSync<T> {
    fn default() -> Self {
        EditionSync {
            lib: 0,
            session: None,
            confirmed: None,
        }
    }
}

impl<T> EditionSync<T> {
    /// The library's generation: what a load started now is made with.
    pub fn lib_gen(&self) -> u64 {
        self.lib
    }

    /// The library changed (other edition files). `before` is what the player had: kept
    /// if the open movie was opened with it (and nothing older is kept already).
    pub fn changed(&mut self, before: impl FnOnce() -> T) {
        if self.confirmed.is_none() && self.session == Some(self.lib) {
            self.confirmed = Some(before());
        }
        self.lib += 1;
    }

    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    /// The library changed back to what the open movie was opened with (a browser
    /// putting the previous edition back): nothing to open again.
    pub fn adopted(&mut self) {
        self.lib += 1;
        if self.session.is_some() {
            self.session = Some(self.lib);
        }
        self.confirmed = None;
    }

    /// A load made with library `made_with` ended, but the library has changed since: it must
    /// be done again (from its source) with the new one.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub fn stale(&self, made_with: u64) -> bool {
        made_with != self.lib
    }

    /// A movie made with library `made_with` (the current one) is open now.
    pub fn loaded(&mut self, made_with: u64) {
        self.session = Some(made_with);
        if made_with == self.lib {
            self.confirmed = None;
        }
    }

    /// The open movie was opened with another library than the player's: open it again.
    pub fn behind(&self) -> bool {
        self.session.is_some_and(|g| g != self.lib)
    }

    /// Opening the open movie again with the current library failed: what it was opened
    /// with, to put back (the library becomes that again, a new generation the open
    /// movie matches). `None` when nothing was kept; the open movie is taken as it is.
    pub fn reopen_failed(&mut self) -> Option<T> {
        let back = self.confirmed.take();
        if back.is_some() {
            self.lib += 1;
        }
        if self.session.is_some() {
            self.session = Some(self.lib);
        }
        back
    }
}

/// What the player had before an edition change: put back if the open movie doesn't
/// open with the new files.
pub struct Snapshot {
    edition: EditionChoice,
    #[cfg(not(target_arch = "wasm32"))]
    lib: Option<std::sync::Arc<mm_content::Library>>,
    #[cfg(not(target_arch = "wasm32"))]
    used: EditionUse,
}

impl Player {
    /// What the content holds and uses.
    fn edition_use(&self) -> &EditionUse {
        #[cfg(target_arch = "wasm32")]
        return &self.web.content.edition;
        #[cfg(not(target_arch = "wasm32"))]
        &self.edition_use
    }

    /// What the player has now, with `edition` as the choice that made it.
    pub fn snapshot(&self, edition: EditionChoice) -> Snapshot {
        Snapshot {
            edition,
            #[cfg(not(target_arch = "wasm32"))]
            lib: self.lib.clone(),
            #[cfg(not(target_arch = "wasm32"))]
            used: self.edition_use.clone(),
        }
    }

    /// Choose the editions (from the menu): the library is made again and the open movie
    /// opened again where it is (on the loading thread, once nothing else is loading). If
    /// it doesn't open with them, the choice it was opened with comes back.
    pub fn set_edition(&mut self, choice: EditionChoice) {
        if choice == self.edition {
            return;
        }
        let prev = self.edition;
        self.edition = choice;
        self.remember_edition();
        #[cfg(not(target_arch = "wasm32"))]
        self.rebuild_library(Some(prev));
        #[cfg(target_arch = "wasm32")]
        {
            // The new library comes with a later tick (`web_tick`).
            self.web.edition_before.get_or_insert(prev);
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

    /// The library made again from [`Player::full_lib`] with the choice; when its sounds
    /// or fonts change, the open movie is opened again with it. `prev`: the choice before
    /// (`None`: unchanged).
    #[cfg(not(target_arch = "wasm32"))]
    fn rebuild_library(&mut self, prev: Option<EditionChoice>) {
        let Some(full) = self.full_lib.clone() else {
            return;
        };
        let (lib, used) = full.with_edition(self.edition);
        let same = self.lib.is_some()
            && (used.sounds, used.fonts) == (self.edition_use.sounds, self.edition_use.fonts);
        if same {
            self.edition_use = used;
            return;
        }
        let before = self.snapshot(prev.unwrap_or(self.edition));
        self.sync.changed(|| before);
        self.edition_use = used;
        self.lib = Some(std::sync::Arc::new(lib));
        self.settle_edition();
    }

    /// When the open movie was opened with another library than the player's and nothing
    /// is loading, open it again with this one, where it is (on the loading thread: it
    /// plays on until then). A load running now is checked when it ends.
    pub fn settle_edition(&mut self) {
        if self.loading.is_some() || self.pending.is_some() || !self.sync.behind() {
            return;
        }
        let Some(s) = self.session.as_ref() else {
            return;
        };
        let (name, bytes) = (s.name.clone(), file_bytes(s));
        self.reload(name, bytes);
    }

    /// A reload of the open movie ([`settle_edition`](Self::settle_edition)) ended. The
    /// place and play state are the open movie's now (it kept playing, or was paused or
    /// moved, while this loaded).
    pub fn reloaded(
        &mut self,
        name: &str,
        made_with: u64,
        r: Result<mm_playback::Session, String>,
    ) {
        let (pos_ms, playing) = (self.pos_ms, self.playing);
        let e = match r {
            Ok(s) => {
                // The same movie: a dismissed warning doesn't come back.
                let before = self.session.as_ref();
                let dismissed =
                    self.warning.is_none() && before.is_some_and(|s| !s.unplayable.is_empty());
                let open = self.warning_open;
                if self.opened(name, Ok(s)) {
                    self.warning_open = open;
                    if dismissed {
                        self.warning = None;
                    }
                    self.sync.loaded(made_with);
                    self.seek_time(pos_ms);
                    self.playing = playing;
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
        // The movie that was open stays; so does the edition it was opened with.
        match self.sync.reopen_failed() {
            Some(back) => {
                self.restore(back);
                self.status = format!("{e} · the edition was left as it was");
            }
            None => self.status = e,
        }
    }

    /// Put back what the player had ([`Snapshot`]): the choice (remembered again), the
    /// library and what it uses.
    fn restore(&mut self, back: Snapshot) {
        self.edition = back.edition;
        self.remember_edition();
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.lib = back.lib;
            self.edition_use = back.used;
        }
        #[cfg(target_arch = "wasm32")]
        {
            // The content gives the library back on a later tick: the open movie's own.
            self.web.edition_restored = true;
            self.web.edition_before = None;
            self.web.content.set_edition_choice(back.edition);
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

    /// The edition state as the player drives it: `us` stands for what the open movie
    /// was opened with.
    fn opened() -> EditionSync<&'static str> {
        let mut s = EditionSync::default();
        let g = s.lib_gen();
        s.loaded(g);
        assert!(!s.behind());
        s
    }

    /// Movie A open with the US files; B starts loading; UK is chosen; B fails. The open
    /// movie is behind the library, so it is opened again with the UK files; when that
    /// fails too, the US choice comes back, and choosing UK again is a change again.
    #[test]
    fn an_edition_chosen_while_another_movie_loads_is_followed_or_put_back() {
        let mut s = opened();
        let b = s.lib_gen();
        s.changed(|| "us");
        // B was made with the old files: done again (failed or not) with the new ones.
        assert!(s.stale(b));
        let b = s.lib_gen();
        assert!(!s.stale(b));
        // B fails again: A is still open, with the US files.
        assert!(s.behind());
        // A opened again with the UK files fails: the US choice back, and A matches it.
        assert_eq!(s.reopen_failed(), Some("us"));
        assert!(!s.behind());
        // A loader still running with the UK files is done again.
        assert!(s.stale(b));
        // Choosing UK again is a change again (kept: what A has now).
        s.changed(|| "us again");
        assert!(s.behind());
        let a = s.lib_gen();
        s.loaded(a);
        assert!(!s.behind());
        assert_eq!(s.reopen_failed(), None);
    }

    /// B, loaded after the change, opens with the new files: settled, nothing to put back.
    #[test]
    fn a_movie_opened_with_the_new_files_settles_the_change() {
        let mut s = opened();
        s.changed(|| "us");
        let b = s.lib_gen();
        s.loaded(b);
        assert!(!s.behind());
        assert_eq!(s.reopen_failed(), None);
    }

    /// Two changes before the open movie follows: what it was opened with is kept, not
    /// the choice in between.
    #[test]
    fn the_first_of_several_changes_is_what_comes_back() {
        let mut s = opened();
        s.changed(|| "us");
        s.changed(|| "us, uk voices");
        assert!(s.behind());
        assert_eq!(s.reopen_failed(), Some("us"));
        assert!(!s.behind());
    }

    /// Nothing open: a change needs nothing opened again, and nothing to put back.
    #[test]
    fn with_no_movie_open_a_change_is_just_made() {
        let mut s = EditionSync::<&str>::default();
        s.changed(|| "us");
        assert!(!s.behind());
        assert_eq!(s.reopen_failed(), None);
        // A browser putting back the edition the open movie has: nothing to open again.
        let mut s = opened();
        s.changed(|| "us");
        assert_eq!(s.reopen_failed(), Some("us"));
        s.adopted();
        assert!(!s.behind());
    }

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

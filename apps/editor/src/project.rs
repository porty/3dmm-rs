//! The movie being edited: an `mm_edit::Editor` (document, cursor, undo history), where
//! it is saved, and a generation counter that views compare to know when to refresh.

use std::path::{Path, PathBuf};

use mm_content::Library;
use mm_edit::{Editor, MovieDoc, SaveOptions, SavePoint};

/// Largest movie file opened (3DMM's own are well under 10 MB).
pub const MAX_MOVIE_BYTES: u64 = 256 << 20;

pub struct Project {
    pub editor: Editor,
    /// Where it was opened from or last saved to (not in a browser, which has no paths).
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub path: Option<PathBuf>,
    /// The file name shown (`Untitled.3mm` for a new movie).
    pub name: String,
    /// Bumped by every change to the document (commands, undo, redo). Unique across
    /// projects too, so views made for another movie are never taken for this one's.
    pub generation: u64,
    /// Unique, and the same for as long as this movie is open.
    pub id: u64,
    /// Unsaved apart from the history: restored from a browser autosave.
    pub unsaved: bool,
    /// The state being written to the movie's file, by a save that finishes later (web).
    /// Until it does, what the file holds isn't known: no state counts as saved, also not
    /// the one saved before, which the write is about to replace.
    writing: Option<SavePoint>,
    /// For a v3DMM movie (`.vmm`): what it carries, kept so that every save writes the
    /// movie back behind the same header and expansions.
    pub vmm: Option<Carried>,
}

/// What a `.vmm` carries besides the movie.
#[derive(Clone, Debug)]
pub struct Carried {
    /// The container, its expansions and what was read of them.
    pub info: mm_movie::vmm::VmmInfo,
    /// The expansions' content (one product, sid 6), to add to the library while the
    /// movie is open (`None`: none could be read).
    pub content: Option<Library>,
}

/// A generation no project has had.
pub(crate) fn next_generation() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl Project {
    /// A new, empty movie (`MVIE::_FMakeCrfValid`).
    pub fn new_movie() -> Result<Project, String> {
        let doc = MovieDoc::new("").map_err(|e| format!("New movie: {e}"))?;
        Ok(Project {
            editor: Editor::new(doc),
            path: None,
            name: "Untitled.3mm".into(),
            generation: next_generation(),
            id: next_generation(),
            unsaved: false,
            writing: None,
            vmm: None,
        })
    }

    /// A movie file's bytes: a `.3mm`, or a `.vmm` (its expansions are kept, see
    /// [`Project::vmm`]).
    pub fn open(name: String, path: Option<PathBuf>, bytes: Vec<u8>) -> Result<Project, String> {
        if bytes.len() as u64 > MAX_MOVIE_BYTES {
            return Err(format!("{name}: larger than {} MB", MAX_MOVIE_BYTES >> 20));
        }
        // The expansions go into a library of their own; the studio adds it to its own.
        let split = mm_movie::vmm::split(&Library::new(), bytes, &mm_movie::vmm::Limits::default())
            .map_err(|e| format!("{name}: {e}"))?;
        let vmm = split.vmm.map(|info| Carried {
            info,
            content: split.library,
        });
        if vmm.as_ref().is_some_and(|v| v.info.container.is_none()) {
            // Its framing is damaged: saving it again could not keep the expansions.
            return Err(format!(
                "{name}: a v3DMM movie whose expansions can't be read; play it in the movie player"
            ));
        }
        let doc = MovieDoc::open(split.movie).map_err(|e| format!("{name}: {e}"))?;
        // Named after a list entry (`NAME.3mm`), a .vmm still saves as one.
        let name = match (&vmm, name.rsplit_once('.')) {
            (Some(_), Some((stem, e))) if e.eq_ignore_ascii_case("3mm") => format!("{stem}.vmm"),
            _ => name,
        };
        Ok(Project {
            editor: Editor::new(doc),
            path,
            name,
            generation: next_generation(),
            id: next_generation(),
            unsaved: false,
            writing: None,
            vmm,
        })
    }

    pub fn doc(&self) -> &MovieDoc {
        self.editor.doc()
    }

    /// Whether the movie has changes its file doesn't have, or may not have.
    pub fn is_modified(&self) -> bool {
        self.editor.is_modified() || self.unsaved || self.writing.is_some()
    }

    /// The current state is being written to the movie's file: see
    /// [`finish_write`](Self::finish_write). One write at a time.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn start_write(&mut self) {
        self.writing = Some(self.editor.save_point());
    }

    /// The write ended: the file has the state it started with, which is the saved one,
    /// wherever the history is now; or it failed, and the file may hold anything.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn finish_write(&mut self, written: bool) {
        match self.writing.take() {
            Some(point) if written => {
                self.editor.mark_saved_at(point);
                self.unsaved = false;
            }
            Some(_) => self.editor.forget_saved(),
            None => {}
        }
    }

    /// The document changed.
    pub fn touched(&mut self) {
        self.generation = next_generation();
    }

    /// The title to show: the movie's, else the file name.
    pub fn title(&self) -> String {
        let t = self.doc().title().trim();
        if t.is_empty() {
            self.name.clone()
        } else {
            t.to_string()
        }
    }

    /// The file the document saves as: thumbnails of changed scenes redrawn first, as
    /// retail does in `SCEN::FWrite` (with the content), and checked to read back. Also
    /// returns why any changed scene's thumbnail could not be redrawn.
    pub fn save_bytes(&self, lib: Option<&Library>) -> Result<(Vec<u8>, Vec<String>), String> {
        let opts = SaveOptions::default();
        let doc = self.doc();
        let (bytes, notes) = match lib {
            Some(lib) => mm_edit::thumb::redraw_thumbnails(doc, lib)
                .and_then(|(d, notes)| Ok((d.to_bytes(&opts)?, notes))),
            None => doc.to_bytes(&opts).map(|b| (b, Vec::new())),
        }
        .map_err(|e| format!("Save: {e}"))?;
        MovieDoc::open(bytes.clone())
            .map_err(|e| format!("Save: the file does not read back: {e}"))?;
        // A .vmm keeps its header and the expansions it carries, unchanged.
        let bytes = match &self.vmm {
            Some(v) => v.info.wrap(&bytes),
            None => bytes,
        };
        Ok((bytes, notes))
    }

    /// The extension the movie saves with: `vmm` when it carries v3DMM expansions
    /// (written as a `.3mm` they would be lost, and 3D Movie Maker could not read the
    /// file), else `3mm`.
    pub fn extension(&self) -> &'static str {
        if self.vmm.is_some() { "vmm" } else { "3mm" }
    }

    /// Save to `path` (through a temporary file next to it, so a failed save leaves the
    /// old file alone). Returns the thumbnail notes of [`Project::save_bytes`].
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub fn save_to(&mut self, path: &Path, lib: Option<&Library>) -> Result<Vec<String>, String> {
        let (bytes, notes) = self.save_bytes(lib)?;
        write_atomic(path, &bytes)?;
        self.editor.mark_saved();
        self.unsaved = false;
        self.path = Some(path.to_path_buf());
        if let Some(n) = path.file_name() {
            self.name = n.to_string_lossy().into_owned();
        }
        Ok(notes)
    }
}

/// Write a file atomically ([`mm_chunky::save_atomic`]): through a uniquely named
/// temporary file created next to it (never following a link there), synced, then
/// renamed over the target, so a failed save or another editor saving at the same time
/// leaves a whole file.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    mm_chunky::save_atomic(path, bytes).map_err(|e| format!("{}: {e}", path.display()))
}

/// Read a movie file, refusing anything larger than [`MAX_MOVIE_BYTES`].
pub fn read_movie(path: &Path) -> Result<Vec<u8>, String> {
    use std::io::Read as _;
    let f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut bytes = Vec::new();
    f.take(MAX_MOVIE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.len() as u64 > MAX_MOVIE_BYTES {
        return Err(format!(
            "{}: larger than {} MB; not a movie",
            path.display(),
            MAX_MOVIE_BYTES >> 20
        ));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mm_edit::SceneCommand;

    fn title(p: &mut Project, t: &str) {
        p.editor.run(&mut SceneCommand::Title(t.into())).unwrap();
    }

    /// While a state is being written no state counts as saved, also not the one saved
    /// before; then the one written is.
    #[test]
    fn nothing_is_saved_while_a_write_is_pending() {
        let mut p = Project::new_movie().unwrap();
        title(&mut p, "A");
        p.start_write();
        assert!(p.is_modified());
        p.finish_write(true);
        assert!(!p.is_modified());
        // B is being written, and undone meanwhile.
        title(&mut p, "B");
        p.start_write();
        p.editor.undo();
        assert_eq!(p.doc().title(), "A");
        assert!(p.is_modified(), "A is about to be overwritten");
        p.finish_write(true);
        assert!(p.is_modified(), "the file holds B");
        p.editor.redo();
        assert!(!p.is_modified());
        // Two in a row: the second's state is what counts.
        title(&mut p, "C");
        p.start_write();
        title(&mut p, "D");
        p.finish_write(true);
        assert!(p.is_modified());
        p.start_write();
        p.editor.undo();
        assert!(p.is_modified(), "C was saved, and D is being written");
        p.finish_write(true);
        assert!(p.is_modified());
        p.editor.redo();
        assert!(!p.is_modified());
    }

    /// After a write that failed the file may hold anything.
    #[test]
    fn a_failed_write_saves_nothing() {
        let mut p = Project::new_movie().unwrap();
        title(&mut p, "A");
        p.start_write();
        p.finish_write(true);
        title(&mut p, "B");
        p.start_write();
        p.editor.undo();
        p.finish_write(false);
        assert!(p.is_modified(), "A");
        p.editor.redo();
        assert!(p.is_modified(), "B");
        p.start_write();
        p.finish_write(true);
        assert!(!p.is_modified());
    }

    #[test]
    fn atomic_write_replaces() {
        let d = std::env::temp_dir().join(format!("movie-editor-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("a.3mm");
        write_atomic(&p, b"one").unwrap();
        write_atomic(&p, b"two").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"two");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
        assert!(write_atomic(&d.join("missing/a.3mm"), b"x").is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A link planted where a temporary file might go is never written through.
    #[cfg(unix)]
    #[test]
    fn atomic_write_does_not_follow_links() {
        let d = std::env::temp_dir().join(format!("movie-editor-link-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let victim = d.join("victim");
        std::fs::write(&victim, b"keep").unwrap();
        // The old fixed temporary name.
        std::os::unix::fs::symlink(&victim, d.join(".a.3mm.movie-editor-tmp")).unwrap();
        let p = d.join("a.3mm");
        write_atomic(&p, b"movie").unwrap();
        assert_eq!(std::fs::read(&victim).unwrap(), b"keep");
        assert_eq!(std::fs::read(&p).unwrap(), b"movie");
        // Two saves at once both leave a whole file.
        let (p1, p2) = (p.clone(), p.clone());
        let a = std::thread::spawn(move || write_atomic(&p1, &[1u8; 100_000]));
        let b = std::thread::spawn(move || write_atomic(&p2, &[2u8; 100_000]));
        a.join().unwrap().unwrap();
        b.join().unwrap().unwrap();
        let got = std::fs::read(&p).unwrap();
        assert!(got == [1u8; 100_000] || got == [2u8; 100_000]);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Saving through a link replaces the file it leads to (the link stays), a link to
    /// nowhere is refused, and the file's permissions are kept.
    #[cfg(unix)]
    #[test]
    fn atomic_write_through_links_keeps_mode() {
        use std::os::unix::fs::PermissionsExt as _;
        let d = std::env::temp_dir().join(format!("movie-editor-mode-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let real = d.join("real.3mm");
        std::fs::write(&real, b"old").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o640)).unwrap();
        let link = d.join("link.3mm");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        write_atomic(&link, b"new").unwrap();
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read(&real).unwrap(), b"new");
        let mode = std::fs::metadata(&real).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o640);
        let dangling = d.join("dangling.3mm");
        std::os::unix::fs::symlink(d.join("nowhere/x.3mm"), &dangling).unwrap();
        let e = write_atomic(&dangling, b"x").unwrap_err();
        assert!(e.contains("link"), "{e}");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A `.vmm` opens, and saves as one: the same header and expansions around the
    /// movie as saved.
    #[test]
    fn vmm_movies_keep_their_expansions() {
        let p = Project::new_movie().unwrap();
        let (movie, _) = p.save_bytes(None).unwrap();
        let carried = mm_movie::vmm::Container::write(
            &[
                (b"3dmm", None),
                (b"Not a zip", Some(b"junk")),
                (b"Library", None),
            ],
            &movie,
        )
        .unwrap();
        let q = Project::open("x.3mm".into(), None, carried.clone()).unwrap();
        assert_eq!((q.extension(), q.name.as_str()), ("vmm", "x.vmm"));
        let v = q.vmm.as_ref().unwrap();
        assert_eq!(v.info.external, ["Library"]);
        assert!(v.info.packages[0].error.is_some());
        let (saved, _) = q.save_bytes(None).unwrap();
        assert_eq!(saved, carried);
        assert_eq!(p.extension(), "3mm");
        // Damaged framing: refused rather than saved without the expansions.
        let mut bad = carried.clone();
        bad[48] ^= 0xff; // the zip's start marker
        assert!(Project::open("x.vmm".into(), None, bad).is_err());
    }

    #[test]
    fn new_movies_save_and_reopen() {
        let p = Project::new_movie().unwrap();
        let (bytes, notes) = p.save_bytes(None).unwrap();
        assert!(notes.is_empty());
        let q = Project::open("x.3mm".into(), None, bytes).unwrap();
        assert_eq!(q.doc().scene_count(), 0);
        assert!(Project::open("x".into(), None, b"junk".to_vec()).is_err());
    }
}

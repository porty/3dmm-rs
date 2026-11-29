//! The movie being edited: an `mm_edit::Editor` (document, cursor, undo history), where
//! it is saved, and a generation counter that views compare to know when to refresh.

use std::path::{Path, PathBuf};

use mm_content::Library;
use mm_edit::{Editor, MovieDoc, SaveOptions};

/// Largest movie file opened (3DMM's own are well under 10 MB).
pub const MAX_MOVIE_BYTES: u64 = 256 << 20;

pub struct Project {
    pub editor: Editor,
    /// Where it was opened from or last saved to.
    pub path: Option<PathBuf>,
    /// The file name shown (`Untitled.3mm` for a new movie).
    pub name: String,
    /// Bumped by every change to the document (commands, undo, redo).
    pub generation: u64,
}

impl Project {
    /// A new, empty movie (`MVIE::_FMakeCrfValid`).
    pub fn new_movie() -> Result<Project, String> {
        let doc = MovieDoc::new("").map_err(|e| format!("New movie: {e}"))?;
        Ok(Project {
            editor: Editor::new(doc),
            path: None,
            name: "Untitled.3mm".into(),
            generation: 0,
        })
    }

    /// A movie file's bytes.
    pub fn open(name: String, path: Option<PathBuf>, bytes: Vec<u8>) -> Result<Project, String> {
        if bytes.len() as u64 > MAX_MOVIE_BYTES {
            return Err(format!("{name}: larger than {} MB", MAX_MOVIE_BYTES >> 20));
        }
        let doc = MovieDoc::open(bytes).map_err(|e| format!("{name}: {e}"))?;
        Ok(Project {
            editor: Editor::new(doc),
            path,
            name,
            generation: 0,
        })
    }

    pub fn doc(&self) -> &MovieDoc {
        self.editor.doc()
    }

    /// The document changed.
    pub fn touched(&mut self) {
        self.generation += 1;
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
        Ok((bytes, notes))
    }

    /// Save to `path` (through a temporary file next to it, so a failed save leaves the
    /// old file alone). Returns the thumbnail notes of [`Project::save_bytes`].
    pub fn save_to(&mut self, path: &Path, lib: Option<&Library>) -> Result<Vec<String>, String> {
        let (bytes, notes) = self.save_bytes(lib)?;
        write_atomic(path, &bytes)?;
        self.editor.mark_saved();
        self.path = Some(path.to_path_buf());
        if let Some(n) = path.file_name() {
            self.name = n.to_string_lossy().into_owned();
        }
        Ok(notes)
    }
}

/// Write a file through a temporary file in the same directory, then rename it over the
/// target (atomic on the same file system).
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .ok_or_else(|| format!("{}: not a file name", path.display()))?;
    let tmp = dir.join(format!(".{}.mmeditor-tmp", name.to_string_lossy()));
    let fail = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    std::fs::write(&tmp, bytes).map_err(|e| fail(&tmp, e))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        fail(path, e)
    })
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

    #[test]
    fn atomic_write_replaces() {
        let d = std::env::temp_dir().join(format!("mmeditor-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("a.3mm");
        write_atomic(&p, b"one").unwrap();
        write_atomic(&p, b"two").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"two");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
        assert!(write_atomic(&d.join("missing/a.3mm"), b"x").is_err());
        let _ = std::fs::remove_dir_all(&d);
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

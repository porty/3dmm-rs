//! The editor in a browser (wasm32 only, editor milestone M8, `docs/editor-design.md` §10):
//!
//! * Content: the content panel of `mm-web` (the site's original content, a zip, a
//!   folder), and the site's sample movies (*Samples…*).
//! * Open: the File System Access API's open dialog where the browser has one (the file
//!   can then be saved in place), else `<input type="file">`.
//! * Save: in place when the movie came from (or was last saved to) a file the page may
//!   write; else Save As, which shows the save dialog where there is one and otherwise
//!   offers the movie as a download.
//! * Autosave: the movie (while it has unsaved changes) goes to IndexedDB a moment after
//!   the last change, at least every half minute while changes keep coming, and when the
//!   page is hidden; on the next visit the editor offers to restore it.
//! * Sound: the output opens on the first Play (a user gesture); the site's SoundFont is
//!   downloaded once a movie with MIDI music plays.
//! * Long jobs (saving, opening a movie, parsing the SoundFont) run one frame after the
//!   status line says so, so the page shows what it is doing; there are no threads.

use mm_gui::files::{FileRequest, OpenedFile, OpenedResult, open_file_button};
use mm_gui::web::{self, FileHandleId, FileKind, SaveTarget, Stored};
use mm_gui::widgets::{button, caption, heading, label, spacer};
use mm_gui::{El, Theme, col, row};

use crate::{Panel, Studio, project};

/// Movies, for the open and save dialogs.
pub const MOVIE: FileKind<'static> = FileKind {
    description: "3D Movie Maker movies",
    ext: "3mm",
    mime: "application/octet-stream",
};

/// The autosave's record in the page's store.
const AUTOSAVE_KEY: &str = "editor-autosave";
/// Movies larger than this are not autosaved (the store is the browser's, shared with the
/// site's other data).
pub const MAX_AUTOSAVE_BYTES: usize = 64 << 20;
/// Seconds without a change before the autosave.
const AUTOSAVE_IDLE_S: f64 = 2.0;
/// At most this long between autosaves while changes keep coming.
const AUTOSAVE_EVERY_S: f64 = 30.0;

/// A job for a later tick, run once the status line saying what it does has been drawn.
type Job = Box<dyn FnOnce(&mut Studio)>;

/// The browser side of the editor's state.
#[derive(Default)]
pub struct Web {
    pub content: mm_web::Content,
    /// `content.generation` last taken over.
    generation: u64,
    /// Bumped when the document is replaced (New, Open, Restore).
    serial: u64,
    /// The file Save writes in place (File System Access API).
    handle: Option<FileHandleId>,
    /// The handle of the file just chosen in Open…, taken over when it opens.
    picked: Option<FileHandleId>,
    /// A save dialog or write is under way.
    saving: bool,
    /// The job waiting for the next tick, and whether its status has been drawn.
    job: Option<(Job, bool)>,
    autosave: Autosave,
    /// An autosave from an earlier visit, offered for restoring.
    recovery: Option<Stored>,
    /// Leaving the page asks first (`set_leave_warning`).
    leave_warning: bool,
    /// `?movie=NAME`: open that sample once the content is there.
    want_movie: Option<String>,
    /// The SoundFont was asked for (once), its download, and its bytes waiting to be parsed.
    font_asked: bool,
    font: Option<web::Progress>,
}

#[derive(Default)]
struct Autosave {
    /// The store was read at start (nothing is written before: that would overwrite a
    /// movie the user has not been offered yet).
    ready: bool,
    /// `(serial, generation)` last seen, and when it changed (window clock).
    seen: Option<(u64, u64)>,
    changed_at: f64,
    /// `(serial, generation)` the stored record is of, and when it was written.
    stored: Option<(u64, u64)>,
    stored_at: f64,
    /// The store has a record (of this visit or an earlier one).
    has_record: bool,
    /// A write or delete is running.
    busy: bool,
    /// The last autosave failed or was skipped (too large): the record is not current.
    failed: bool,
    /// For the status line.
    notice: String,
}

impl Web {
    /// The document was replaced: it is saved in place to the file just opened, if any.
    pub fn replaced(&mut self) {
        self.serial += 1;
        let picked = self.picked.take();
        if let Some(old) = self.handle.take()
            && Some(old) != picked
        {
            old.drop_handle();
        }
        self.handle = picked;
    }

    /// Something for the status line's right end: the autosave's state.
    pub fn notice(&self) -> String {
        self.autosave.notice.clone()
    }
}

impl Studio {
    /// Start-up in a browser: the content panel, the autosave check, the page-hidden hook
    /// and the page's query string.
    pub(crate) fn web_init(&mut self) {
        self.web.content.start::<Studio>(|s| &mut s.web.content);
        self.web.want_movie = web::query("movie");
        if self.web.want_movie.is_some() {
            // `?movie=NAME` needs the content: the original, unless it is loading already.
            self.web
                .content
                .load_original::<Studio>(|s| &mut s.web.content);
        }
        web::spawn::<Studio, _, _>(async {
            let r = web::store_get(AUTOSAVE_KEY).await;
            move |s: &mut Studio| {
                s.web.autosave.ready = true;
                match r {
                    Ok(Some(rec)) if !rec.bytes.is_empty() => {
                        s.web.autosave.has_record = true;
                        s.web.recovery = Some(rec);
                    }
                    Ok(_) => {}
                    Err(e) => s.web.autosave.notice = format!("no autosave ({e})"),
                }
            }
        });
        web::on_page_hidden(|| web::land::<Studio>(Studio::autosave_hidden));
    }

    /// The browser's share of a tick. Returns whether the view changed; `wake` is set to
    /// the seconds until the next tick wanted.
    pub(crate) fn web_tick(&mut self, now: f64, wake: &mut Option<f64>) -> bool {
        let mut changed = false;
        let mut want = |s: f64| *wake = Some(wake.map_or(s, |w: f64| w.min(s)));
        if self.web.content.generation != self.web.generation {
            self.web.generation = self.web.content.generation;
            if let Some(lib) = self.web.content.lib.clone()
                && !self.lib.is_some_and(|l| std::ptr::eq(l, &*lib))
            {
                self.set_library(lib);
                if self.scene_count() == 0 {
                    self.status = "Content loaded: add a scene (Scenes ▸ + Scene)".into();
                }
            }
            changed = true;
        }
        if self.web.content.busy() {
            want(0.1);
        }
        if self.lib.is_some()
            && !self.web.content.movies.is_empty()
            && let Some(name) = self.web.want_movie.take()
        {
            match self
                .web
                .content
                .movies
                .iter()
                .position(|m| m.name.eq_ignore_ascii_case(&name))
            {
                Some(i) => self.open_sample(i),
                None => self.status = format!("?movie={name}: no such sample"),
            }
            changed = true;
        }
        // A job whose status is on screen now runs; a new one first shows its status.
        match self.web.job.take() {
            Some((job, true)) => {
                job(self);
                changed = true;
            }
            Some((job, false)) => {
                self.web.job = Some((job, true));
                want(0.0);
                changed = true;
            }
            None => {}
        }
        changed |= self.font_tick();
        if self.web.font.is_some() {
            want(0.1);
        }
        if let Some(s) = self.autosave_tick(now) {
            want(s);
        }
        // Leaving the page asks first while there are changes the autosave doesn't have.
        let a = &self.web.autosave;
        let unkept = self.modified()
            && (a.stored != Some((self.web.serial, self.project.generation)) || a.busy || a.failed);
        if unkept != self.web.leave_warning {
            self.web.leave_warning = unkept;
            web::set_leave_warning(unkept);
        }
        changed
    }

    /// Run `job` on a later tick, after `status` has been drawn (a job that blocks the page
    /// for a moment shows what it is doing first). One job at a time; returns false (and
    /// drops `job`) while another waits.
    pub(crate) fn defer(
        &mut self,
        status: String,
        job: impl FnOnce(&mut Studio) + 'static,
    ) -> bool {
        self.defer_or_return(&status, job).is_ok()
    }

    /// [`Studio::defer`], handing `job` back when another job waits.
    fn defer_or_return<J: FnOnce(&mut Studio) + 'static>(
        &mut self,
        status: &str,
        job: J,
    ) -> Result<(), J> {
        if self.web.job.is_some() {
            return Err(job);
        }
        self.status = status.to_string();
        self.web.job = Some((Box::new(job), false));
        Ok(())
    }

    // ---- opening ----

    /// Open… : the File System Access dialog where there is one (the file can be saved in
    /// place), else the file input.
    pub(crate) fn web_open_button(
        theme: &Theme,
        key: &str,
        label: &str,
        on: fn(&mut Studio, OpenedResult),
    ) -> El {
        if !web::can_open_in_place() {
            return open_file_button(
                theme,
                key,
                label,
                FileRequest::new("Open a 3D Movie Maker movie").filter("3DMM movies", &["3mm"]),
                move |s: &mut Studio, r| {
                    s.web.picked = None;
                    on(s, r)
                },
            );
        }
        button(theme, key, label, move |_: &mut Studio| {
            web::spawn::<Studio, _, _>(async move {
                let r = web::open_with_handle(MOVIE, project::MAX_MOVIE_BYTES).await;
                move |s: &mut Studio| {
                    let r = r.map(|o| {
                        o.map(|(f, h)| {
                            if let Some(old) = s.web.picked.replace(h) {
                                old.drop_handle();
                            }
                            f
                        })
                    });
                    on(s, r)
                }
            });
        })
    }

    /// Open a movie's bytes one frame after saying so.
    pub(crate) fn web_open_bytes(
        &mut self,
        name: String,
        path: Option<std::path::PathBuf>,
        bytes: Vec<u8>,
    ) {
        let status = format!("Opening {name}…");
        let picked = self.web.picked.take();
        let queued = self.defer(status, move |s| {
            s.web.picked = picked;
            s.open_bytes_now(name, path, bytes);
        });
        if !queued {
            self.status = "Busy: try again in a moment".into();
        }
    }

    /// Open the site's sample `i` (asking about unsaved changes first, as Open… does).
    pub(crate) fn open_sample(&mut self, i: usize) {
        let Some(m) = self.web.content.movies.get(i).cloned() else {
            return;
        };
        let name = format!("{}.3mm", m.name);
        match m.src {
            mm_web::MovieSrc::Bytes(b) => self.sample_ready(name, Ok((*b).clone())),
            mm_web::MovieSrc::Url { url, cache, expect } => {
                self.status = format!("Downloading {name}…");
                mm_web::fetch_data::<Studio>(url, cache, expect, move |s, r| {
                    s.sample_ready(name, r)
                });
            }
        }
    }

    fn sample_ready(&mut self, name: String, r: Result<Vec<u8>, String>) {
        if let Some(old) = self.web.picked.take() {
            old.drop_handle();
        }
        match r {
            Ok(bytes) => {
                self.panel = Panel::Inspector;
                self.on_opened(Ok(Some(OpenedFile {
                    name,
                    path: None,
                    bytes,
                })));
            }
            Err(e) => self.status = format!("{name}: {e}"),
        }
    }

    // ---- saving ----

    /// Save: in place when the page may write the movie's file, else Save As.
    pub(crate) fn web_save(&mut self) {
        match self.web.handle {
            Some(h) => self.web_write(SaveTarget::File(h, self.project.name.clone())),
            None => self.web_save_as(),
        }
    }

    /// Save As: the save dialog where the browser has one, else a download.
    pub(crate) fn web_save_as(&mut self) {
        if self.web.saving || self.web.job.is_some() {
            self.status = "Busy saving: try again in a moment".into();
            return;
        }
        if !self.commit_text() {
            return;
        }
        self.web.saving = true;
        let name = self.project.name.clone();
        web::spawn::<Studio, _, _>(async move {
            let r = web::pick_save_file(&name, MOVIE).await;
            move |s: &mut Studio| {
                s.web.saving = false;
                match r {
                    Ok(Some(target)) => s.web_write(target),
                    Ok(None) => {
                        s.status = "Save As cancelled".into();
                        // A prompt waiting for the save stays up.
                    }
                    Err(e) => s.status = format!("Save As: {e}"),
                }
            }
        });
    }

    /// Make the movie's file and write it to `target` (one frame after "Saving…" shows).
    fn web_write(&mut self, target: SaveTarget) {
        if self.web.saving {
            self.status = "Busy saving: try again in a moment".into();
            return;
        }
        if !self.commit_text() {
            return;
        }
        let name = match &target {
            SaveTarget::File(_, n) | SaveTarget::Download(n) => n.clone(),
        };
        let queued = self.defer(format!("Saving {name}…"), move |s| {
            let (bytes, notes) = match s.project.save_bytes(s.lib) {
                Ok(b) => b,
                Err(e) => {
                    s.status = e;
                    return;
                }
            };
            // Saved as of now; a write that fails marks the movie unsaved again.
            s.project.editor.mark_saved();
            let note = notes
                .first()
                .map_or_else(String::new, |n| format!(" (thumbnail kept: {n})"));
            match target {
                SaveTarget::Download(name) => match web::download(&bytes, &name, MOVIE.mime) {
                    Ok(()) => s.web_saved(name, None, "Downloaded", &note),
                    Err(e) => {
                        s.project.unsaved = true;
                        s.status = format!("Save: {e}");
                    }
                },
                SaveTarget::File(h, name) => {
                    s.project.unsaved = false;
                    s.web.saving = true;
                    let serial = s.web.serial;
                    web::spawn::<Studio, _, _>(async move {
                        let r = web::save_to(h, &bytes).await;
                        move |s: &mut Studio| {
                            s.web.saving = false;
                            match r {
                                Ok(n) if s.web.serial == serial => {
                                    let n = if n.is_empty() { name } else { n };
                                    s.web_saved(n, Some(h), "Saved", &note);
                                }
                                Ok(n) => s.status = format!("Saved {n}"),
                                Err(e) => {
                                    if s.web.serial == serial {
                                        s.project.unsaved = true;
                                    }
                                    s.status = format!("Save: {e}");
                                }
                            }
                        }
                    });
                }
            }
        });
        if !queued {
            self.status = "Busy: try again in a moment".into();
        }
    }

    /// The movie was saved as `name` (to the file of `handle`, or downloaded).
    fn web_saved(&mut self, name: String, handle: Option<FileHandleId>, verb: &str, note: &str) {
        self.project.unsaved = false;
        if !name.is_empty() {
            self.project.name = name.clone();
        }
        if self.web.handle != handle {
            if let Some(old) = self.web.handle.take() {
                old.drop_handle();
            }
            self.web.handle = handle;
        }
        self.status = format!("{verb} {name}{note}");
        // The changes were saved: whatever waited for that (New, Open) goes ahead.
        if self.prompt.is_some() {
            self.finish_pending();
        }
    }

    /// The toolbar's file buttons in a browser: Open…, Save, Save As….
    pub(crate) fn web_file_buttons(&self, theme: &Theme) -> [El; 3] {
        let open = if self.modified() {
            button(theme, "open", "Open…", |s: &mut Studio| {
                s.guard(crate::Pending::Open);
            })
        } else {
            Studio::web_open_button(theme, "open", "Open…", Studio::on_opened)
        };
        let save_label = if self.web.handle.is_some() {
            "Save"
        } else {
            "Save…"
        };
        [
            open,
            button(theme, "save", save_label, |s: &mut Studio| s.web_save()),
            button(theme, "save-as", "Save As…", |s: &mut Studio| {
                s.web_save_as()
            }),
        ]
    }

    // ---- samples ----

    /// The site's sample movies (and those found in a picked zip or folder).
    pub(crate) fn samples_panel(&self, theme: &Theme) -> El {
        let mut c = col().w_full().gap(6.0).child(
            row()
                .w_full()
                .center_y()
                .child(heading(theme, "Open a sample movie"))
                .child(spacer())
                .child(button(theme, "samples-close", "Close", |s: &mut Studio| {
                    s.panel = Panel::Inspector
                })),
        );
        let movies = &self.web.content.movies;
        if movies.is_empty() {
            return c.child(caption(theme, "No sample movies listed (yet).").wrap());
        }
        if self.lib.is_none() {
            c = c.child(
                caption(
                    theme,
                    "Load the content (left) to see and edit the movie's scenes.",
                )
                .wrap(),
            );
        }
        for (i, m) in movies.iter().enumerate() {
            let text = if m.folder.is_empty() || m.folder == "samples" {
                m.name.clone()
            } else {
                format!("{}  ({})", m.name, m.folder)
            };
            c = c.child(button(
                theme,
                &format!("sample-{i}"),
                &text,
                move |s: &mut Studio| s.open_sample(i),
            ));
        }
        c
    }

    // ---- autosave ----

    /// Autosave when it is due. Returns the seconds until it should be looked at again.
    fn autosave_tick(&mut self, now: f64) -> Option<f64> {
        let a = &self.web.autosave;
        if !a.ready || a.busy || self.web.recovery.is_some() {
            return None;
        }
        if !self.modified() {
            // Saved (or nothing changed): there is nothing to recover.
            if self.web.autosave.has_record {
                self.autosave_delete();
            }
            self.web.autosave.seen = None;
            return None;
        }
        let key = (self.web.serial, self.project.generation);
        let a = &mut self.web.autosave;
        if a.seen != Some(key) {
            a.seen = Some(key);
            a.changed_at = now;
        }
        if a.stored == Some(key) {
            return None;
        }
        let idle = now - a.changed_at;
        let since = now - a.stored_at;
        let due = idle >= AUTOSAVE_IDLE_S || (a.stored.is_some() && since >= AUTOSAVE_EVERY_S);
        // Not in the middle of a gesture or playback (the picture would stutter).
        if due && !self.playing && !self.gesture_live() && self.web.job.is_none() {
            self.autosave_now(now);
            return None;
        }
        Some((AUTOSAVE_IDLE_S - idle).clamp(0.05, AUTOSAVE_IDLE_S))
    }

    /// The page is being hidden (another tab, closing): autosave unsaved changes now.
    fn autosave_hidden(&mut self) {
        let a = &self.web.autosave;
        if !a.ready || a.busy || self.web.recovery.is_some() || !self.modified() {
            return;
        }
        if a.stored != Some((self.web.serial, self.project.generation)) {
            self.commit_text();
            self.autosave_now(self.clock);
        }
    }

    fn autosave_now(&mut self, now: f64) {
        let key = (self.web.serial, self.project.generation);
        // The movie as it would be saved (thumbnails of changed scenes redrawn), so a
        // restored movie saves the same.
        let bytes = match self.project.save_bytes(self.lib) {
            Ok((b, _)) => b,
            Err(e) => {
                let a = &mut self.web.autosave;
                a.notice = format!("not autosaved: {e}");
                a.failed = true;
                a.stored = Some(key);
                a.stored_at = now;
                return;
            }
        };
        if bytes.len() > MAX_AUTOSAVE_BYTES {
            let a = &mut self.web.autosave;
            a.notice = format!("not autosaved: larger than {} MB", MAX_AUTOSAVE_BYTES >> 20);
            a.failed = true;
            a.stored = Some(key);
            a.stored_at = now;
            return;
        }
        let name = self.project.name.clone();
        self.web.autosave.busy = true;
        web::spawn::<Studio, _, _>(async move {
            let r = web::store_put(AUTOSAVE_KEY, &bytes, &name).await;
            move |s: &mut Studio| {
                let a = &mut s.web.autosave;
                a.busy = false;
                a.stored = Some(key);
                a.stored_at = s.clock.max(now);
                match r {
                    Ok(_) => {
                        a.has_record = true;
                        a.failed = false;
                        a.notice = "autosaved in this browser".into();
                    }
                    Err(e) => {
                        a.failed = true;
                        a.notice = format!("autosave failed: {e}");
                    }
                }
            }
        });
    }

    fn autosave_delete(&mut self) {
        let a = &mut self.web.autosave;
        a.busy = true;
        a.stored = None;
        web::spawn::<Studio, _, _>(async {
            let r = web::store_delete(AUTOSAVE_KEY).await;
            move |s: &mut Studio| {
                let a = &mut s.web.autosave;
                a.busy = false;
                match r {
                    Ok(()) => {
                        a.has_record = false;
                        a.notice.clear();
                    }
                    Err(e) => a.notice = format!("autosave: {e}"),
                }
            }
        });
    }

    /// The offer to restore an autosave from an earlier visit.
    pub(crate) fn recovery_bar(&self, theme: &Theme) -> Option<El> {
        let r = self.web.recovery.as_ref()?;
        let mins = ((web::date_now_ms() - r.time_ms) / 60_000.0).max(0.0);
        let when = if mins < 1.0 {
            "less than a minute ago".to_string()
        } else if mins < 120.0 {
            format!("{mins:.0} minutes ago")
        } else if mins < 48.0 * 60.0 {
            format!("{:.0} hours ago", mins / 60.0)
        } else {
            format!("{:.0} days ago", mins / 1440.0)
        };
        Some(
            row()
                .key("recovery")
                .w_full()
                .h(44.0)
                .px(10.0)
                .gap(8.0)
                .center_y()
                .fill(theme.hover)
                .child(label(
                    theme,
                    format!(
                        "Unsaved changes to {} were kept in this browser ({when}, {}). Restore them?",
                        r.name,
                        size(r.bytes.len())
                    ),
                ))
                .child(button(theme, "recover", "Restore", |s: &mut Studio| {
                    s.restore_autosave()
                }))
                .child(button(
                    theme,
                    "recover-discard",
                    "Discard",
                    |s: &mut Studio| {
                        s.web.recovery = None;
                        s.autosave_delete();
                        s.status = "Discarded the kept changes".into();
                    },
                )),
        )
    }

    fn restore_autosave(&mut self) {
        let Some(r) = self.web.recovery.take() else {
            return;
        };
        if let Some(old) = self.web.picked.take() {
            old.drop_handle();
        }
        match project::Project::open(r.name.clone(), None, r.bytes) {
            Ok(mut p) => {
                // Unsaved until saved: the record stays until then.
                p.unsaved = true;
                self.replace_project(p);
                self.status = format!(
                    "Restored {}: {} scenes (unsaved: Save… to keep it)",
                    r.name,
                    self.scene_count()
                );
            }
            Err(e) => {
                self.status = format!("Could not restore: {e}");
                self.autosave_delete();
            }
        }
    }

    // ---- sound ----

    /// The site's SoundFont, downloaded once a movie with MIDI music plays, and parsed on
    /// a tick of its own while playback waits (parsing blocks the page for a moment).
    fn font_tick(&mut self) -> bool {
        if self.web.font_asked || !self.audio.wants_font() || web::audio_state() != "running" {
            return false;
        }
        self.web.font_asked = true;
        let progress = web::Progress::new();
        self.web.font = Some(progress.clone());
        mm_web::fetch_soundfont::<Studio>(progress, |s, r| {
            s.web.font = None;
            let (name, bytes) = match r {
                Ok(f) => f,
                Err(e) => {
                    s.audio.notice = format!("no MIDI music: {e}");
                    return;
                }
            };
            let resume = std::mem::take(&mut s.playing);
            let status = s.status.clone();
            let parse = move |s: &mut Studio| {
                match mm_audio::soundfont::parse(&bytes) {
                    Ok(f) => {
                        s.audio.set_font(f);
                        s.audio.notice = format!("sound with MIDI music ({name})");
                    }
                    Err(e) => s.audio.notice = format!("no MIDI music: {e}"),
                }
                s.status = status;
                if resume && !s.playing {
                    s.toggle_play();
                }
            };
            if let Err(parse) = s.defer_or_return("Loading the SoundFont for the music…", parse) {
                parse(s);
            }
        });
        true
    }

    /// The sound's state for the status line.
    pub(crate) fn web_sound_notice(&self) -> Option<String> {
        if web::audio_waits_for_gesture() {
            return Some("🔇 click anywhere to turn the sound on".into());
        }
        let p = self.web.font.as_ref()?;
        let (done, total) = p.get();
        Some(format!(
            "downloading the SoundFont for the music: {} of {}",
            mm_web::mb(done),
            mm_web::mb(total)
        ))
    }
}

/// A file size for people: KB below a megabyte.
fn size(n: usize) -> String {
    if n < 1_000_000 {
        format!("{} KB", n.div_ceil(1000))
    } else {
        mm_web::mb(n as f64)
    }
}

//! The editor in a browser (wasm32 only, editor milestone M8, `docs/editor-design.md` §10):
//!
//! * Content: the content panel of `mm-web` (the site's original content, a zip, a
//!   folder), and the site's sample movies (*Samples…*).
//! * Open: the File System Access API's open dialog where the browser has one (the file
//!   can then be saved in place), else `<input type="file">`.
//! * Save: in place when the movie came from (or was last saved to) a file the page may
//!   write; else Save As, which shows the save dialog where there is one and otherwise
//!   offers the movie as a download. The movie counts as saved once the write is done
//!   (as of the state it wrote).
//! * Autosave (`autosave`): the movie (while it has unsaved changes) goes to this tab's
//!   record in IndexedDB a moment after the last change, at most half a minute after the
//!   first change the record lacks, and when the page is hidden; a later visit offers the
//!   records of tabs that are gone.
//! * Sound: the output opens on the first Play (a user gesture); the site's SoundFont is
//!   downloaded once a movie with MIDI music plays.
//! * Long jobs (saving, opening a movie, parsing the SoundFont) run one frame after the
//!   status line says so, so the page shows what it is doing; there are no threads.

use mm_gui::files::{FileRequest, OpenedFile, OpenedResult};
use mm_gui::web::{self, FileHandleId, FileKind, SaveTarget, Saved};
use mm_gui::widgets::{button, caption, label};
use mm_gui::{El, Theme, col, row};

use crate::autosave::{self, Live, Next, RecordInfo, Timing};
use crate::{Pending, State, Studio, project};

/// Movies, for the save dialog.
pub const MOVIE: FileKind<'static> = FileKind {
    description: "3D Movie Maker movies",
    ext: "3mm",
    mime: "application/octet-stream",
};

/// Movies carrying v3DMM expansions, for the save dialog.
pub const VMM: FileKind<'static> = FileKind {
    description: "v3DMM movies",
    ext: "vmm",
    mime: "application/octet-stream",
};

/// What the open dialog takes.
pub const OPEN: FileKind<'static> = FileKind {
    description: "3D Movie Maker movies",
    ext: "3mm,vmm",
    mime: "application/octet-stream",
};

/// Movies larger than this are not autosaved (the store is the browser's, shared with the
/// site's other data), and records larger than this are not read.
pub const MAX_AUTOSAVE_BYTES: usize = 64 << 20;

fn target_name(t: &SaveTarget) -> &str {
    match t {
        SaveTarget::File(_, n) | SaveTarget::Download(n) => n,
    }
}

/// A job for a later tick, run once the status line saying what it does has been drawn.
type Job = Box<dyn FnOnce(&mut Studio)>;

/// The browser side of the editor's state.
#[derive(Default)]
pub struct Web {
    pub content: mm_web::Content,
    /// The files dropped and not read yet, by number, and what a sound was dropped for.
    dropped: Vec<(u64, crate::sound_panel::SoundFor)>,
    /// `content.generation` last taken over.
    generation: u64,
    /// Bumped when the document is replaced (New, Open, Restore).
    serial: u64,
    /// The file Save writes in place (File System Access API).
    pub(crate) handle: Option<FileHandleId>,
    /// The handle of the file just chosen in Open…, taken over once that file opened.
    picked: Option<FileHandleId>,
    /// A save dialog or write is under way.
    saving: bool,
    /// The file about to open has waited for an answer since it was read: it is read again,
    /// as it may have been written meanwhile (by this movie's save, say).
    pub(crate) waited: bool,
    /// Save found this file changed since the movie read or wrote it, and asks whether to
    /// replace it: its handle and name.
    overwrite: Option<(FileHandleId, String)>,
    /// The job waiting for the next tick, and whether its status has been drawn.
    job: Option<(Job, bool)>,
    autosave: Autosave,
    /// Records of tabs that are gone, offered for restoring (newest first), each locked by
    /// this tab while offered. The first is shown; `Some(error)` when it can't be read.
    offers: Vec<(RecordInfo, Option<String>)>,
    /// The record being restored.
    restoring: Option<Restoring>,
    /// Leaving the page asks first (`set_leave_warning`).
    leave_warning: bool,
    /// `?movie=NAME`: open that sample once the content is there.
    want_movie: Option<String>,
    /// The SoundFont was asked for (once), its download, and its bytes waiting to be parsed.
    font_asked: bool,
    font: Option<web::Progress>,
}

/// A restore under way.
struct Restoring {
    key: String,
    /// The movie when the restore was asked for: the state the user agreed to replace.
    /// Changes made while the record is read are asked about again.
    asked: State,
    /// Once open, the serial of the restored movie: the record goes once this tab's own
    /// record has that movie, or it is saved.
    opened: Option<u64>,
}

#[derive(Default)]
struct Autosave {
    /// This tab's record key (and the name of the Web Lock it holds).
    key: String,
    /// No Web Locks: pages are told apart by their heartbeats (see `autosave`), and
    /// records of other pages are deleted only while still old enough.
    beats: bool,
    /// The store was looked at (records of other tabs listed and claimed).
    ready: bool,
    timing: Timing,
    /// The store has a record of this tab.
    has_record: bool,
    /// The movie was downloaded with no change since: the record stays (the download may
    /// not have been kept), marked done, so a later visit deletes it instead of offering
    /// it once this page is gone. A change unmarks it.
    keep_record: bool,
    /// A write or delete is running; `again`: the page was hidden meanwhile, so store
    /// again once it is done.
    busy: bool,
    again: bool,
    /// The last autosave failed or was skipped (too large): the record is not current.
    failed: bool,
    /// No Web Locks: the last heartbeat could not be written (why).
    beat_failed: Option<String>,
    /// For the status line.
    notice: String,
}

impl Web {
    /// The document was replaced: it has no file to save to in place (an opened file's
    /// handle is taken over by `web_open_bytes` once the file opened).
    pub fn replaced(&mut self) {
        self.serial += 1;
        // A restored movie replaced before this tab's record had it: its record stays
        // (offered again by a later visit).
        if let Some(r) = self.restoring.take_if(|r| r.opened.is_some()) {
            web::lock_release(&r.key);
        }
        if let Some(old) = self.handle.take() {
            old.drop_handle();
        }
        self.overwrite = None;
        self.drop_picked();
    }

    /// Forget `h` unless it is the file Save writes in place (a Save As file that wasn't
    /// written, or was written for a movie replaced meanwhile).
    fn release_handle(&mut self, h: FileHandleId) {
        if self.handle != Some(h) {
            h.drop_handle();
        }
    }

    /// [`Web::release_handle`] for a save target not written.
    fn release_target(&mut self, target: &SaveTarget) {
        if let SaveTarget::File(h, _) = target {
            self.release_handle(*h);
        }
    }

    /// Forget the handle of a file chosen in Open… that is not going to open.
    pub fn drop_picked(&mut self) {
        if let Some(h) = self.picked.take() {
            h.drop_handle();
        }
    }

    /// Something for the status line's right end: the autosave's state.
    pub fn notice(&self) -> String {
        self.autosave.notice.clone()
    }
}

impl Studio {
    /// Start-up in a browser: the content panel, this tab's autosave record and the
    /// records of tabs that are gone, the page-hidden hook and the page's query string.
    pub(crate) fn web_init(&mut self) {
        self.web.content.start::<Studio>(|s| &mut s.web.content);
        // A movie, sound or content pack dropped anywhere on the page.
        web::on_drop_file::<Studio>(
            mm_web::MAX_PACK_BYTES as u64,
            |name| crate::drop_kind(name).is_some(),
            |s, d| match d {
                web::Dropped::Refused { name, .. } => s.dropped(name, None, Vec::new()),
                web::Dropped::Started { drop, name } => {
                    s.status = format!("Reading {name}…");
                    s.web.dropped.push((drop, s.sound_for()));
                }
                web::Dropped::Read { drop, name, bytes } => {
                    // Those before it that were never read were superseded.
                    let to = (s.web.dropped.iter().find(|d| d.0 == drop)).map(|d| d.1);
                    s.web.dropped.retain(|d| d.0 > drop);
                    match bytes {
                        Ok(bytes) => {
                            s.dropped_for(to.unwrap_or(s.sound_for()), name, None, bytes);
                        }
                        Err(e) => s.status = e,
                    }
                }
            },
        );
        self.web.want_movie = web::query("movie");
        if self.web.want_movie.is_some() {
            // `?movie=NAME` needs the content: the original, unless it is loading already.
            self.web
                .content
                .load_original::<Studio>(|s| &mut s.web.content);
        }
        let own = autosave::record_key(&web::session_id());
        self.web.autosave.key = own.clone();
        web::spawn::<Studio, _, _>(async move {
            // This tab's lock first: from now on no other tab offers or deletes its record.
            let locked = web::lock_hold(&own).await;
            let held = if locked {
                web::locks_held().await
            } else {
                None
            };
            if held.is_none() {
                // No Web Locks: a heartbeat instead (it also finds this tab's record gone).
                web::heartbeat(&autosave::beat_key(&own), &own, autosave::BEAT_S, |r| {
                    web::land::<Studio>(move |s| s.autosave_beat(r))
                });
            }
            let (offers, error, alive) = scan_records(&own, held.as_deref()).await;
            let rescan = held.is_none() && alive > 0;
            let own2 = own.clone();
            move |s: &mut Studio| {
                s.web.autosave.ready = true;
                s.web.autosave.beats = held.is_none();
                s.web.offers = offers;
                if let Some(e) = error {
                    s.web.autosave.notice = format!("no autosave ({e})");
                }
                if rescan {
                    // Records skipped as their pages' may be of pages gone by now (closed
                    // before marking theirs, say): look once more when they would be old.
                    web::spawn::<Studio, _, _>(async move {
                        web::sleep(autosave::LIVE_S + 1.0).await;
                        let (offers, _, _) = scan_records(&own2, None).await;
                        move |s: &mut Studio| s.more_offers(offers)
                    });
                }
            }
        });
        web::on_page_hidden(|_leaving| web::land::<Studio>(Studio::autosave_hidden));
    }

    /// The browser's share of a tick. Returns whether the view changed; `wake` is set to
    /// the seconds until the next tick wanted.
    pub(crate) fn web_tick(&mut self, now: f64, wake: &mut Option<f64>) -> bool {
        let mut changed = false;
        let mut want = |s: f64| *wake = Some(wake.map_or(s, |w: f64| w.min(s)));
        if self.web.content.generation != self.web.generation {
            self.web.generation = self.web.content.generation;
            if let Some(lib) = self.web.content.lib.clone()
                && !self
                    .own_lib
                    .as_ref()
                    .is_some_and(|l| std::sync::Arc::ptr_eq(l, &lib))
            {
                self.set_library(lib);
                if self.scene_count() == 0 {
                    self.status = "Content loaded: add a scene (Add scene, under the stage)".into();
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
        let unkept = autosave::unkept(
            self.modified(),
            self.typing_pending(),
            a.timing.stored == Some(self.version()),
            a.busy,
            a.failed || a.beat_failed.is_some(),
            self.web.saving,
        );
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

    /// What Open… does when chosen (a button, a menu item, Ctrl+O): the File System Access
    /// dialog where there is one (the file can be saved in place), else the file input.
    pub(crate) fn web_pick_open(
        tx: &mut mm_gui::rune::Tx,
        on: impl Fn(&mut Studio, OpenedResult) + 'static,
    ) {
        if !web::can_open_in_place() {
            mm_gui::files::pick_file(
                tx,
                FileRequest::new("Open a 3D Movie Maker movie")
                    .filter("3DMM movies", &["3mm", "vmm"]),
                move |s: &mut Studio, r| {
                    s.web.drop_picked();
                    on(s, r)
                },
            );
            return;
        }
        web::spawn::<Studio, _, _>(async move {
            let r = web::open_with_handle(OPEN, project::MAX_MOVIE_BYTES).await;
            move |s: &mut Studio| {
                if let Ok(Some((f, h))) = &r
                    && s.web.saving
                {
                    // Maybe the very file being written, read too early.
                    s.status = format!("Busy saving: open {} again in a moment", f.name);
                    h.drop_handle();
                    return;
                }
                let r = r.map(|o| {
                    o.map(|(f, h)| {
                        // Kept for the file until it opens (or is given up).
                        s.web.drop_picked();
                        s.web.picked = Some(h);
                        f
                    })
                });
                on(s, r)
            }
        });
    }

    /// Open a movie's bytes one frame after saying so. A file chosen in Open… is saved in
    /// place from then on only if it opened.
    pub(crate) fn web_open_bytes(
        &mut self,
        name: String,
        path: Option<std::path::PathBuf>,
        bytes: Vec<u8>,
    ) {
        if self.web.job.is_some() {
            self.web.drop_picked();
            self.status = "Busy: try again in a moment".into();
            return;
        }
        let status = format!("Opening {name}…");
        // The state replaced: changes made until the job runs are asked about.
        let agreed = self.state();
        if std::mem::take(&mut self.web.waited)
            && let Some(h) = self.web.picked
        {
            self.status = status;
            web::spawn::<Studio, _, _>(async move {
                let r = web::read_again(h, project::MAX_MOVIE_BYTES).await;
                move |s: &mut Studio| {
                    if s.web.picked != Some(h) {
                        return; // given up meanwhile
                    }
                    match r {
                        Ok(_) if s.web_writing() => {
                            s.web.drop_picked();
                            s.status = format!("Busy saving: open {name} again in a moment");
                        }
                        Ok(f) if s.changed_since(&agreed) => s.on_opened(Ok(Some(f))),
                        Ok(f) => s.web_open_bytes(f.name, None, f.bytes),
                        Err(e) => {
                            s.web.drop_picked();
                            s.status = format!("{name}: {e}");
                        }
                    }
                }
            });
            return;
        }
        let picked = self.web.picked.take();
        self.defer(status, move |s| {
            s.finish_imports();
            if s.changed_since(&agreed) {
                s.web.picked = picked;
                s.on_opened(Ok(Some(OpenedFile { name, path, bytes })));
                return;
            }
            let serial = s.web.serial;
            s.open_bytes_now(name, path, bytes);
            match picked {
                Some(h) if s.web.serial != serial => s.web.handle = Some(h),
                Some(h) => h.drop_handle(),
                None => {}
            }
        });
    }

    /// A save (or another job) is under way: a file read now may be of before it.
    pub(crate) fn web_writing(&self) -> bool {
        self.web.saving || self.web.job.is_some()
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
                let progress = mm_gui::web::Progress::new();
                mm_web::fetch_data::<Studio>(url, cache, expect, progress, move |s, r| {
                    s.sample_ready(name, r)
                });
            }
        }
    }

    fn sample_ready(&mut self, name: String, r: Result<Vec<u8>, String>) {
        self.web.drop_picked();
        match r {
            Ok(bytes) => {
                self.dialog = None;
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
            Some(h) => {
                let target = SaveTarget::File(h, self.project.name.clone());
                self.web_write(target, false);
            }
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
        self.finish_imports();
        self.web.saving = true;
        self.web.overwrite = None;
        let serial = self.web.serial;
        let name = self.project.name.clone();
        // A movie carrying v3DMM expansions saves as a .vmm.
        let kind = match self.project.extension() {
            "vmm" => VMM,
            _ => MOVIE,
        };
        web::spawn::<Studio, _, _>(async move {
            let r = web::pick_save_file(&name, kind).await;
            move |s: &mut Studio| {
                s.web.saving = false;
                match r {
                    Ok(Some(target)) if s.web.serial != serial => s.not_written(&target),
                    Ok(Some(target)) => s.web_write(target, false),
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
    /// The movie stays unsaved, whatever state it is undone to (its autosave record kept,
    /// leaving the page asking first), until the write is done; then the state it wrote
    /// counts as saved. A file changed since the movie read or wrote it is asked about
    /// first, unless the user agreed to `replace` it. If the movie is replaced before its
    /// file was made (New, Open), nothing is written.
    fn web_write(&mut self, target: SaveTarget, replace: bool) {
        if self.web.saving || self.web.job.is_some() {
            self.status = "Busy saving: try again in a moment".into();
            self.web.release_target(&target);
            return;
        }
        if !self.commit_text() {
            self.web.release_target(&target);
            return;
        }
        self.web.overwrite = None;
        let serial = self.web.serial;
        let queued = self.defer(format!("Saving {}…", target_name(&target)), move |s| {
            if s.web.serial != serial {
                s.not_written(&target);
                return;
            }
            let (bytes, notes) = match s.project.save_bytes(s.lib.as_deref()) {
                Ok(b) => b,
                Err(e) => {
                    s.status = e;
                    s.web.release_target(&target);
                    return;
                }
            };
            s.project.start_write();
            let note = notes
                .first()
                .map_or_else(String::new, |n| format!(" (thumbnail kept: {n})"));
            match target {
                SaveTarget::Download(name) => match web::download(&bytes, &name, MOVIE.mime) {
                    Ok(()) => {
                        s.project.finish_write(true);
                        s.web_saved(name, None, "Downloaded", &note);
                        // The browser took the file; whether it was kept, the page can't
                        // tell: the record stays, marked done (deleted by a later visit
                        // once this page is gone unchanged).
                        s.autosave_mark_done(true);
                    }
                    Err(e) => {
                        s.project.finish_write(false);
                        s.status = format!("Save: {e}");
                    }
                },
                SaveTarget::File(h, name) => {
                    s.web.saving = true;
                    web::spawn::<Studio, _, _>(async move {
                        let r = web::save_to(h, &bytes, replace).await;
                        move |s: &mut Studio| {
                            s.web.saving = false;
                            match r {
                                Ok(Saved::Written(n)) if s.web.serial == serial => {
                                    let n = if n.is_empty() { name } else { n };
                                    s.project.finish_write(true);
                                    s.web_saved(n, Some(h), "Saved", &note);
                                }
                                // Replaced meanwhile: that movie isn't this file's.
                                Ok(Saved::Written(n)) => {
                                    s.status = format!("Saved {n}");
                                    s.web.release_handle(h);
                                }
                                Ok(Saved::Changed(n)) if s.web.serial == serial => {
                                    // The movie stays unsaved, its record kept.
                                    s.project.finish_write(false);
                                    s.status = format!("{n} was changed since: not saved yet");
                                    s.web.overwrite = Some((h, n));
                                }
                                Ok(Saved::Changed(n)) => {
                                    s.status = format!("Not saved: {n} was changed since");
                                    s.web.release_handle(h);
                                }
                                Err(e) => {
                                    if s.web.serial == serial {
                                        s.project.finish_write(false);
                                    }
                                    s.status = format!("Save: {e}");
                                    s.web.release_handle(h);
                                }
                            }
                        }
                    });
                }
            }
        });
        debug_assert!(queued, "no job waits (checked above)");
    }

    /// The movie was replaced while its save waited for the dialog or its turn: the chosen
    /// file isn't for the one open now.
    fn not_written(&mut self, target: &SaveTarget) {
        self.status = format!(
            "{} not saved: another movie was opened meanwhile",
            target_name(target)
        );
        self.web.release_target(target);
    }

    /// The question about a file changed since the movie read or wrote it.
    pub(crate) fn overwrite_bar(&self, theme: &Theme) -> Option<El> {
        let (h, name) = self.web.overwrite.clone()?;
        let text = format!(
            "{name} was changed by another tab or program since. Replace it with this movie?"
        );
        Some(
            row()
                .key("overwrite")
                .w_full()
                .h(44.0)
                .px(10.0)
                .gap(8.0)
                .center_y()
                .fill(theme.hover)
                .child(label(theme, text))
                .child(button(
                    theme,
                    "overwrite-replace",
                    "Replace it",
                    move |s: &mut Studio| {
                        s.web_write(SaveTarget::File(h, name.clone()), true);
                    },
                ))
                .child(button(
                    theme,
                    "overwrite-save-as",
                    "Save As…",
                    |s: &mut Studio| s.web_save_as(),
                ))
                .child(button(
                    theme,
                    "overwrite-cancel",
                    "Cancel",
                    |s: &mut Studio| s.web.overwrite = None,
                )),
        )
    }

    /// The movie was saved ([`Project::finish_write`](project::Project::finish_write)) as `name` (to the file of `handle`, or
    /// downloaded).
    fn web_saved(&mut self, name: String, handle: Option<FileHandleId>, verb: &str, note: &str) {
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
        self.notify(format!("{verb} {name}"));
        // A restored movie saved: the record it came from is not needed any more.
        self.restored_kept(self.web.serial);
        // The changes were saved: whatever waited for that (New, Open) goes ahead, unless
        // there were more changes while the file was being written.
        if self.prompt.is_some() {
            if self.modified() {
                self.status += " (changed since: save again or choose)";
            } else {
                self.finish_pending();
            }
        }
    }

    // ---- samples ----

    /// The site's sample movies (and those found in a picked zip or folder).
    pub(crate) fn samples_panel(&self, theme: &Theme) -> El {
        let mut c = col().w_full().gap(6.0);
        let movies = &self.web.content.movies;
        if movies.is_empty() {
            return c.child(caption(theme, "No sample movies listed (yet).").wrap());
        }
        if self.lib.is_none() {
            c = c.child(
                caption(
                    theme,
                    "Load the content (File ▸ Load 3D Movie Maker content…) to see and edit \
                     the movie's scenes.",
                )
                .wrap(),
            );
        }
        for (i, m) in movies.iter().enumerate() {
            let text = if m.folder.is_empty() || m.folder == "Samples" {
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

    /// The movie's version for the autosave.
    fn version(&self) -> autosave::Version {
        (self.web.serial, self.project.generation)
    }

    /// Autosave when it is due. Returns the seconds until it should be looked at again.
    fn autosave_tick(&mut self, now: f64) -> Option<f64> {
        if !self.web.autosave.ready {
            return None;
        }
        let modified = self.modified();
        if !modified {
            // Saved (or nothing changed): nothing of this tab's to recover, unless the
            // movie was only downloaded.
            let a = &mut self.web.autosave;
            a.timing.tick(now, (0, 0), false, false, false);
            if a.has_record && !a.busy && !a.keep_record {
                self.autosave_delete();
            }
            return None;
        }
        if self.web.autosave.keep_record {
            // Changed after a download: the record is needed again.
            self.autosave_mark_done(false);
        }
        let typing = self.typing_pending();
        // Not in the middle of a gesture or playback (the picture would stutter).
        let can = !self.web.autosave.busy
            && !self.playing
            && !self.gesture_live()
            && self.web.job.is_none();
        let version = self.version();
        match self
            .web
            .autosave
            .timing
            .tick(now, version, true, typing, can)
        {
            Next::Idle => None,
            Next::Wait(s) => Some(s),
            Next::Store { commit_typing } => {
                if commit_typing {
                    self.commit_text();
                }
                self.autosave_now(now);
                None
            }
        }
    }

    /// The page is being hidden (another tab, a minimised window): autosave unsaved
    /// changes now, typing included. This runs in the same task as the browser's event
    /// (see `mm_gui::web::on_page_hidden`). On a page being closed it may not run (the
    /// app's event loop ends first): changes the store does not have make leaving ask
    /// first instead.
    fn autosave_hidden(&mut self) {
        if !self.web.autosave.ready || !self.modified() {
            return;
        }
        self.commit_text();
        if self.web.autosave.busy {
            self.web.autosave.again = true;
            return;
        }
        if self.web.autosave.timing.stored != Some(self.version()) {
            self.autosave_now(self.clock);
        }
    }

    fn autosave_now(&mut self, now: f64) {
        let version = self.version();
        // A .vmm's expansions alone over the cap: don't serialise (and copy them) only to
        // find that out.
        if let Some(v) = &self.project.vmm
            && v.info.prefix.len() >= MAX_AUTOSAVE_BYTES
        {
            let a = &mut self.web.autosave;
            a.notice = format!(
                "not autosaved: the v3DMM expansions it carries are larger than {} MB",
                MAX_AUTOSAVE_BYTES >> 20
            );
            a.failed = true;
            a.timing.stored(version);
            return;
        }
        // The movie as it would be saved (thumbnails of changed scenes redrawn), so a
        // restored movie saves the same.
        let bytes = match self.project.save_bytes(self.lib.as_deref()) {
            Ok((b, _)) => b,
            Err(e) => {
                let a = &mut self.web.autosave;
                a.notice = format!("not autosaved: {e}");
                a.failed = true;
                a.timing.stored(version);
                return;
            }
        };
        if bytes.len() > MAX_AUTOSAVE_BYTES {
            let a = &mut self.web.autosave;
            a.notice = format!("not autosaved: larger than {} MB", MAX_AUTOSAVE_BYTES >> 20);
            a.failed = true;
            a.timing.stored(version);
            return;
        }
        let _ = now;
        let name = self.project.name.clone();
        let key = self.web.autosave.key.clone();
        self.web.autosave.busy = true;
        web::spawn::<Studio, _, _>(async move {
            let r = web::store_put(&key, &bytes, &name).await;
            move |s: &mut Studio| {
                let a = &mut s.web.autosave;
                a.busy = false;
                a.timing.stored(version);
                match r {
                    Ok(_) => {
                        a.has_record = true;
                        a.failed = false;
                        a.notice = "autosaved in this browser".into();
                        s.restored_kept(version.0);
                        s.notify("Autosaved in this browser");
                    }
                    Err(e) => {
                        a.failed = true;
                        a.notice = format!("autosave failed: {e}");
                    }
                }
                // Hidden while writing: the latest changes too.
                if std::mem::take(&mut s.web.autosave.again)
                    && s.modified()
                    && s.web.autosave.timing.stored != Some(s.version())
                {
                    s.autosave_now(s.clock);
                }
            }
        });
    }

    /// Mark this tab's record done (downloaded, unchanged since) or not.
    fn autosave_mark_done(&mut self, done: bool) {
        let a = &mut self.web.autosave;
        a.keep_record = done;
        // (A store running now writes before the mark: same store, created first.)
        if !a.has_record && !a.busy {
            return;
        }
        let key = a.key.clone();
        web::spawn::<Studio, _, _>(async move {
            let r = web::store_mark_done(&key, done).await;
            move |s: &mut Studio| {
                if let Err(e) = r {
                    s.web.autosave.notice = format!("autosave: {e}");
                }
            }
        });
    }

    /// A heartbeat (no Web Locks): whether this tab's record is still in the store. One
    /// deleted by another tab (this one looked gone: frozen, say) is written again, and
    /// leaving asks first until it is.
    /// A heartbeat that could not be written lets other tabs take this one for gone (and
    /// offer or delete its record): leaving asks first while it fails.
    fn autosave_beat(&mut self, r: Result<bool, String>) {
        let found = match r {
            Ok(found) => {
                if self.web.autosave.beat_failed.take().is_some() {
                    self.web.autosave.notice.clear();
                }
                found
            }
            Err(e) => {
                let a = &mut self.web.autosave;
                a.notice = format!("autosave: this tab's heartbeat failed ({e})");
                a.beat_failed = Some(e);
                return;
            }
        };
        let a = &mut self.web.autosave;
        if found || !a.has_record || a.busy {
            return;
        }
        a.has_record = false;
        a.keep_record = false;
        a.timing.forget();
        if self.modified() {
            self.web.autosave.notice = "autosave lost: writing it again".into();
        }
    }

    /// Delete this tab's record.
    fn autosave_delete(&mut self) {
        let a = &mut self.web.autosave;
        a.busy = true;
        a.timing.forget();
        a.keep_record = false;
        let key = a.key.clone();
        web::spawn::<Studio, _, _>(async move {
            let r = web::store_delete(&key).await;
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

    // ---- restoring ----

    /// The offer to restore the changes kept by a tab that is gone (the newest first).
    pub(crate) fn recovery_bar(&self, theme: &Theme) -> Option<El> {
        let (r, bad) = self.web.offers.first()?;
        let more = match self.web.offers.len() - 1 {
            0 => String::new(),
            1 => " (1 more after this)".into(),
            n => format!(" ({n} more after this)"),
        };
        let bar = row()
            .key("recovery")
            .w_full()
            .h(44.0)
            .px(10.0)
            .gap(8.0)
            .center_y()
            .fill(theme.hover);
        let discard = button(theme, "recover-discard", "Discard", |s: &mut Studio| {
            s.discard_offer()
        });
        if let Some(e) = bad {
            return Some(
                bar.child(label(
                    theme,
                    format!(
                        "Changes kept in this browser{} can't be restored ({e}){more}.",
                        if r.name.is_empty() {
                            String::new()
                        } else {
                            format!(" for {}", r.name)
                        }
                    ),
                ))
                .child(discard),
            );
        }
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
        let restoring = self.reading_offer();
        Some(
            bar.child(label(
                theme,
                format!(
                    "Unsaved changes to {} were kept in this browser ({when}, {}){more}. Restore them?",
                    r.name,
                    size(r.size.unwrap_or(0))
                ),
            ))
            .child(button(
                theme,
                "recover",
                if restoring { "Restoring…" } else { "Restore" },
                |s: &mut Studio| s.restore_autosave(),
            ))
            .child(discard),
        )
    }

    /// A record is being read for Restore. (A movie restored but not kept yet blocks
    /// nothing: its record stays until it is kept or saved, and goes back to being offered
    /// by a later visit if the movie is replaced first.)
    fn reading_offer(&self) -> bool {
        self.web
            .restoring
            .as_ref()
            .is_some_and(|r| r.opened.is_none())
    }

    /// Restore: it replaces the movie, so unsaved changes are asked about first.
    fn restore_autosave(&mut self) {
        if self.reading_offer() || self.web.offers.is_empty() {
            return;
        }
        if self.guard(Pending::Restore) {
            self.restore_now();
        }
    }

    /// Read the offered record and open it. The record stays until this tab's own record
    /// has the restored movie ([`Studio::restored_kept`]).
    pub(crate) fn restore_now(&mut self) {
        let Some((r, None)) = self.web.offers.first().cloned() else {
            return;
        };
        // A movie restored before and not kept yet: its record stays, let go.
        if let Some(old) = self.web.restoring.take() {
            web::lock_release(&old.key);
        }
        self.web.restoring = Some(Restoring {
            key: r.key.clone(),
            asked: self.state(),
            opened: None,
        });
        self.status = format!("Restoring {}…", r.name);
        web::spawn::<Studio, _, _>(async move {
            let got = web::store_get(&r.key, MAX_AUTOSAVE_BYTES).await;
            move |s: &mut Studio| {
                let asked = s.web.restoring.take().map(|r| r.asked);
                let rec = match got {
                    Ok(Some(rec)) => rec,
                    Ok(None) => {
                        s.status = format!("{}: no longer kept", r.name);
                        s.drop_offer(&r.key);
                        return;
                    }
                    Err(e) => {
                        s.status = format!("Could not restore {}: {e}", r.name);
                        s.offer_failed(&r.key, e);
                        return;
                    }
                };
                // Changed while the record was read: the changes are asked about again (the
                // answer restores, reading the record anew).
                s.finish_imports();
                if asked.is_none_or(|a| s.changed_since(&a)) && s.modified() {
                    s.status = format!("Not restored yet: {} changed meanwhile", s.project.name);
                    s.prompt = Some(Pending::Restore);
                    return;
                }
                match project::Project::open(rec.name.clone(), None, rec.bytes) {
                    Ok(mut p) => {
                        // Unsaved until saved.
                        p.unsaved = true;
                        s.replace_project(p);
                        s.status = format!(
                            "Restored {}: {} scenes (unsaved: Save… to keep it)",
                            rec.name,
                            s.scene_count()
                        );
                        s.web.restoring = Some(Restoring {
                            key: r.key.clone(),
                            asked: s.state(),
                            opened: Some(s.web.serial),
                        });
                        s.web.offers.retain(|(o, _)| o.key != r.key);
                        // Into this tab's record at once; the old record goes after.
                        if !s.web.autosave.busy {
                            s.autosave_now(s.clock);
                        }
                    }
                    Err(e) => {
                        s.status = format!("Could not restore: {e}");
                        s.offer_failed(&r.key, e);
                    }
                }
            }
        });
    }

    /// This tab's record has the movie of `serial`, or it was saved: a record it was
    /// restored from goes.
    fn restored_kept(&mut self, serial: u64) {
        let Some(Restoring { key, .. }) = self.web.restoring.take_if(|r| r.opened == Some(serial))
        else {
            return;
        };
        let beats = self.web.autosave.beats;
        web::spawn::<Studio, _, _>(async move {
            let r = delete_offered(&key, beats).await;
            move |s: &mut Studio| {
                if let Err(e) = r {
                    s.web.autosave.notice = format!("autosave: {e}");
                }
            }
        });
    }

    fn offer_failed(&mut self, key: &str, e: String) {
        if let Some(o) = self.web.offers.iter_mut().find(|(o, _)| o.key == key) {
            o.1 = Some(e);
        }
    }

    /// Stop offering the record `key` (and let go of it).
    fn drop_offer(&mut self, key: &str) {
        self.web.offers.retain(|(o, _)| o.key != key);
        web::lock_release(key);
    }

    /// Discard: delete the offered record; the next one (if any) is offered.
    fn discard_offer(&mut self) {
        let Some((r, _)) = self.web.offers.first().cloned() else {
            return;
        };
        if self.web.restoring.as_ref().is_some_and(|x| x.key == r.key) {
            return;
        }
        self.web.offers.remove(0);
        self.status = format!("Discarded the changes kept for {}", r.name);
        let beats = self.web.autosave.beats;
        web::spawn::<Studio, _, _>(async move {
            let res = delete_offered(&r.key, beats).await;
            move |s: &mut Studio| {
                if let Err(e) = res {
                    s.status = format!("Discard: {e}");
                }
            }
        });
    }

    /// Records found by a later look at the store: offered after those offered already
    /// (not one this tab offers, is restoring or wrote).
    fn more_offers(&mut self, offers: Vec<(RecordInfo, Option<String>)>) {
        for o in offers {
            let key = &o.0.key;
            if *key == self.web.autosave.key
                || self.web.offers.iter().any(|(x, _)| x.key == *key)
                || self.web.restoring.as_ref().is_some_and(|r| r.key == *key)
            {
                continue;
            }
            self.web.offers.push(o);
        }
    }

    // ---- sound ----

    /// The site's SoundFont, downloaded once a movie with MIDI music or a music sound
    /// plays, and parsed on a tick of its own while playback waits (parsing blocks the
    /// page for a moment).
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
                    s.audio.font_failed(e);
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
                    Err(e) => {
                        s.audio.notice = format!("no MIDI music: {e}");
                        s.audio.font_failed(e);
                    }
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

/// The records of tabs that are gone, offered for restoring (newest first) with what
/// keeps one from being restored; those marked done are deleted. With Web Locks (`held`:
/// the locks held) each offered one is claimed; without, heartbeats of pages long gone
/// are deleted first. Also returns why the store could not be listed, and how many
/// records were left as their pages' (alive, or maybe so).
async fn scan_records(
    own: &str,
    held: Option<&[String]>,
) -> (Vec<(RecordInfo, Option<String>)>, Option<String>, usize) {
    let beats = if held.is_none() {
        let list: Vec<_> = web::store_list(autosave::BEAT_PREFIX)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|b| (b.key, b.time_ms))
            .collect();
        // Heartbeats of pages long gone.
        let now = web::date_now_ms();
        for (k, t) in &list {
            if now - t >= autosave::LIVE_S * 1000.0 {
                let _ =
                    web::store_delete_stale(k, k, now - autosave::LIVE_S * 1000.0, f64::INFINITY)
                        .await;
            }
        }
        list
    } else {
        Vec::new()
    };
    let listed = match web::store_list(autosave::KEY_PREFIX).await {
        Ok(l) => l,
        Err(e) => return (Vec::new(), Some(e), 0),
    };
    let now = web::date_now_ms();
    let live = match held {
        Some(h) => Live::Locks(h),
        None => Live::Beats {
            beats: &beats,
            now_ms: now,
        },
    };
    let list = listed
        .into_iter()
        .map(|r| RecordInfo {
            key: r.key,
            name: r.name,
            time_ms: r.time_ms,
            size: r.size,
            done: r.done,
            closed: r.closed,
        })
        .collect();
    let found = autosave::orphans(list, own, live);
    // Downloaded and closed unchanged: not needed any more.
    for r in found.stale {
        if held.is_none() {
            let _ = delete_stale(&r.key, now, f64::INFINITY).await;
        } else if web::lock_hold(&r.key).await {
            let _ = web::store_delete(&r.key).await;
            web::lock_release(&r.key);
        }
    }
    let mut offers = Vec::new();
    for r in found.offer {
        // Claimed while offered: a tab starting now doesn't offer it too (without Web
        // Locks it can't be claimed).
        if held.is_none() || web::lock_hold(&r.key).await {
            let bad = match r.size {
                None => Some("not a movie record".to_string()),
                Some(n) if n > MAX_AUTOSAVE_BYTES => {
                    Some(format!("larger than {} MB", MAX_AUTOSAVE_BYTES >> 20))
                }
                Some(_) => None,
            };
            offers.push((r, bad));
        }
    }
    (offers, None, found.alive)
}

/// Delete the record `key` of a page that is gone: with Web Locks this tab holds its lock
/// (let go once it is deleted); without, only while it and its page's heartbeat are still
/// old enough.
async fn delete_offered(key: &str, beats: bool) -> Result<(), String> {
    if beats {
        // Asked for: a time too far ahead to be trusted doesn't keep it.
        let now = web::date_now_ms();
        delete_stale(key, now, now + autosave::LIVE_S * 1000.0)
            .await
            .map(|_| ())
    } else {
        let r = web::store_delete(key).await;
        web::lock_release(key);
        r
    }
}

/// Delete record `key` unless it or its page's heartbeat is recent at `now_ms` (times
/// after `until_ms` not counted; a record marked closed not counted either).
async fn delete_stale(key: &str, now_ms: f64, until_ms: f64) -> Result<bool, String> {
    web::store_delete_stale(
        key,
        &autosave::beat_key(key),
        now_ms - autosave::LIVE_S * 1000.0,
        until_ms,
    )
    .await
}

/// A file size for people: KB below a megabyte.
fn size(n: usize) -> String {
    if n < 1_000_000 {
        format!("{} KB", n.div_ceil(1000))
    } else {
        mm_web::mb(n as f64)
    }
}

//! [`Content`]: the library and movie list of a browser tab, and the downloads behind them.

use std::sync::Arc;

use mm_content::archive::{Step, ZipFiles};
use mm_content::{EditionChoice, EditionUse, Library};
use mm_gui::files::{FileRequest, OpenedResult, open_file_button};
use mm_gui::web::{self, Expect, Progress};
use mm_gui::widgets::{button, caption, heading};
use mm_gui::{El, Theme, col, row};

use crate::{
    MAX_PACK_BYTES, Manifest, ManifestFile, PACK_KEY_PREFIX, decode_pack, encode_pack, encode_path,
    mb, pack_files, parse_movie_list, split_movies, wanted,
};

/// Where the site's data sets are: `globalThis.MM_DATA_URL` (the page can set it), else
/// `../data/` beside the app's folder. `rel`: a path, not encoded.
pub fn data_url(rel: &str) -> String {
    let mut base = web::global_string("MM_DATA_URL").unwrap_or_else(|| "../data/".into());
    if !base.ends_with('/') {
        base.push('/');
    }
    web::resolve_url(&format!("{base}{}", encode_path(rel)))
}

async fn manifest(set: &str) -> Result<Manifest, String> {
    let url = data_url(&format!("{set}/files.tsv"));
    let f = web::fetch(&url, None, &Expect::default(), |_, _| {}).await?;
    Manifest::parse(&String::from_utf8_lossy(&f.bytes)).map_err(|e| format!("{url}: {e}"))
}

fn cache_name(set: &str, m: &Manifest) -> String {
    format!("3dmm-{set}-{}", m.version)
}

/// What a manifest says a file is.
fn expect(f: &ManifestFile) -> Expect {
    Expect {
        size: Some(f.size),
        sha256: f.sha256.clone(),
    }
}

/// Download a file of the site's data (`url` from [`data_url`]), through Cache Storage
/// `cache` if given, checked against `expect`, and hand the bytes to `on` on the UI
/// thread. `progress` follows it, and stops it when cancelled. `S` is the app type.
pub fn fetch_data<S: 'static>(
    url: String,
    cache: Option<String>,
    expect: Expect,
    progress: Progress,
    on: impl FnOnce(&mut S, Result<Vec<u8>, String>) + 'static,
) {
    web::spawn::<S, _, _>(async move {
        let r = web::fetch_while(&url, cache.as_deref(), &expect, move |done, total| {
            progress.set(done, total);
            !progress.cancelled()
        })
        .await
        .map(|f| f.bytes);
        move |s: &mut S| on(s, r)
    });
}

/// Get the page's list of more movies ([`parse_movie_list`], at `globalThis.MM_MOVIES_URL`)
/// and hand them to `on`. Whether the page has one: without it nothing is asked for.
pub fn fetch_movie_list<S: 'static>(
    on: impl FnOnce(&mut S, Result<Vec<MovieItem>, String>) + 'static,
) -> bool {
    let Some(url) = web::global_string("MM_MOVIES_URL").filter(|u| !u.is_empty()) else {
        return false;
    };
    let url = web::resolve_url(&url);
    web::spawn::<S, _, _>(async move {
        let r = async {
            let f = web::fetch(&url, None, &Expect::default(), |_, _| {}).await?;
            let list = parse_movie_list(&String::from_utf8_lossy(&f.bytes))
                .map_err(|e| format!("{url}: {e}"))?;
            let path = url.split(['?', '#']).next().unwrap_or_default();
            let base = path.rsplit_once('/').map_or("", |(b, _)| b);
            Ok(list
                .into_iter()
                .map(|m| MovieItem {
                    name: m.name().to_string(),
                    folder: m.folder().to_string(),
                    src: MovieSrc::Url {
                        url: format!("{base}/{}", m.url),
                        // Any number of movies of any size: the browser's HTTP cache is
                        // enough, and keeps to its own limits.
                        cache: None,
                        expect: Expect {
                            size: Some(m.size),
                            sha256: None,
                        },
                    },
                    path: m.path,
                    note: m.note,
                })
                .collect())
        }
        .await;
        move |s: &mut S| on(s, r)
    });
    true
}

/// Download the site's General MIDI SoundFont (`data/soundfont/`, cached) and hand its
/// name and bytes to `on`; `progress` follows the download.
pub fn fetch_soundfont<S: 'static>(
    progress: Progress,
    on: impl FnOnce(&mut S, Result<(String, Vec<u8>), String>) + 'static,
) {
    fetch_set_file("soundfont", None, progress, on);
}

/// Download one file of the site's original content (`data/content/`, sharing the cache
/// that "Load original" fills) and hand its name and bytes to `on`.
pub fn fetch_content_file<S: 'static>(
    name: &str,
    progress: Progress,
    on: impl FnOnce(&mut S, Result<(String, Vec<u8>), String>) + 'static,
) {
    fetch_set_file("content", Some(name.to_string()), progress, on);
}

/// Whether file `name` of the site's original content is in the browser's cache already
/// (then [`fetch_content_file`] downloads nothing).
pub async fn content_file_cached(name: &str) -> bool {
    let Ok(m) = manifest("content").await else {
        return false;
    };
    let cache = cache_name("content", &m);
    match m.files.iter().find(|f| f.name.eq_ignore_ascii_case(name)) {
        Some(f) => web::is_cached(&data_url(&format!("content/{}", f.name)), &cache).await,
        None => false,
    }
}

/// File `name` (case-insensitive; the first when `None`) of data set `set`, cached.
fn fetch_set_file<S: 'static>(
    set: &'static str,
    name: Option<String>,
    progress: Progress,
    on: impl FnOnce(&mut S, Result<(String, Vec<u8>), String>) + 'static,
) {
    web::spawn::<S, _, _>(async move {
        let r = async {
            let m = manifest(set).await?;
            let f = match &name {
                Some(n) => m.files.iter().find(|f| f.name.eq_ignore_ascii_case(n)),
                None => m.files.first(),
            }
            .ok_or_else(|| {
                format!(
                    "data/{set}/files.tsv lists no {}",
                    name.as_deref().unwrap_or("file")
                )
            })?;
            let cache = cache_name(set, &m);
            web::prune_caches(&format!("3dmm-{set}-"), &cache).await;
            let url = data_url(&format!("{set}/{}", f.name));
            let total = f.size as f64;
            let got = web::fetch(&url, Some(&cache), &expect(f), move |l, _| {
                progress.set(l, total)
            })
            .await?;
            Ok((f.name.clone(), got.bytes))
        }
        .await;
        move |s: &mut S| on(s, r)
    });
}

/// Where a listed movie's bytes are.
#[derive(Clone, Debug)]
pub enum MovieSrc {
    /// On the site: downloaded (samples: and cached) when opened.
    Url {
        url: String,
        cache: Option<String>,
        expect: Expect,
    },
    /// Found in a picked zip or folder.
    Bytes(Arc<Vec<u8>>),
}

/// A movie for the app's list.
#[derive(Clone, Debug)]
pub struct MovieItem {
    pub name: String,
    /// The folders it is in, `/` between them.
    pub folder: String,
    /// Its folders and file name, to link to it.
    pub path: String,
    /// A word on it for the list (it is known not to open), mostly empty.
    pub note: String,
    pub src: MovieSrc,
}

struct Busy {
    what: String,
    progress: Progress,
    /// Counting files instead of bytes.
    files: bool,
}

/// Accessor from the app's state to its [`Content`].
pub type Get<S> = fn(&mut S) -> &mut Content;

/// A content pack added in this browser (kept in IndexedDB).
struct WebPack {
    key: String,
    name: String,
    files: Vec<(String, Vec<u8>)>,
}

/// The content library of a browser tab and the movies known to it.
#[derive(Default)]
pub struct Content {
    /// The library, once loaded (the loaded content with the content packs added).
    pub lib: Option<Arc<Library>>,
    /// The loaded content without the packs.
    base: Option<Arc<Library>>,
    /// The files the editions differ in of the content loaded before `base`, when that was
    /// the other edition of the CD (`Library::edition_part`): loading the US and the UK
    /// disc one after the other keeps both, to choose between.
    other_edition: Option<Arc<Library>>,
    /// Which edition's sounds and fonts `lib` has (set by the app, from its menu).
    choice: EditionChoice,
    /// What `lib` has: the editions there and the ones used.
    pub edition: EditionUse,
    /// Where `other_edition` came from, for the status line.
    other_source: String,
    packs: Vec<WebPack>,
    /// Where it came from, for the status line.
    pub source: String,
    /// Movies found in the picked zip or folder, then the site's samples.
    pub movies: Vec<MovieItem>,
    /// Bumped whenever `lib` or `movies` change: the app compares it to refresh.
    pub generation: u64,
    /// The site's samples are listed, or could not be.
    pub listed: bool,
    /// [`Self::start`] was called.
    starting: bool,
    /// The last load's error.
    pub error: String,
    found: Vec<MovieItem>,
    samples: Vec<MovieItem>,
    busy: Option<Busy>,
    /// The original content is in Cache Storage.
    cached: bool,
    /// `lib` is the original content (loading it again would change nothing).
    original: bool,
}

/// What a load produced.
struct Loaded {
    lib: Library,
    movies: Vec<crate::FoundMovie>,
    source: String,
}

impl Content {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether a download or unpacking is running (keep ticking to show its progress).
    pub fn busy(&self) -> bool {
        self.busy.is_some()
    }

    /// Whether content is loading, or may be about to by itself: [`Self::start`] has not
    /// yet found out whether to load it.
    pub fn loading(&self) -> bool {
        self.busy() || (self.starting && !self.listed)
    }

    /// One line about the content: what is loading, the error, or what is loaded.
    pub fn status(&self) -> String {
        if let Some(b) = &self.busy {
            let (done, total) = b.progress.get();
            return match (b.files, total > 0.0) {
                (true, true) => format!("{}: {done:.0} of {total:.0} files", b.what),
                (false, true) => format!(
                    "{}: {} of {} ({:.0} %)",
                    b.what,
                    mb(done),
                    mb(total),
                    100.0 * done / total
                ),
                (false, false) if done > 0.0 => format!("{}: {}", b.what, mb(done)),
                _ => format!("{}…", b.what),
            };
        }
        if !self.error.is_empty() {
            return self.error.clone();
        }
        let packs = match self.packs.len() {
            0 => String::new(),
            _ => format!(
                "; content packs: {}",
                self.packs
                    .iter()
                    .map(|p| p.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        };
        let edition = match (self.edition.can_choose(), self.edition.describe()) {
            (true, d) => format!(" and {} ({d})", self.other_source),
            (false, d) if !d.is_empty() => format!(" ({d})"),
            _ => String::new(),
        };
        match &self.lib {
            Some(_) => format!("Content: {}{edition}{packs}", self.source),
            None => format!("No content loaded yet{packs}"),
        }
    }

    /// Which edition's sounds and 3-D fonts to use when both are loaded: `lib` is made
    /// again (bumping `generation`) when that changes what it holds.
    pub fn set_edition_choice(&mut self, choice: EditionChoice) {
        if choice != self.choice {
            self.choice = choice;
            self.apply_packs();
        }
    }

    /// `lib` = the loaded content, the other edition's files chosen ([`Self::set_edition_choice`]),
    /// with every pack added.
    fn apply_packs(&mut self) {
        let Some(base) = &self.base else {
            return;
        };
        let (with_edition, used) = match &self.other_edition {
            None => base.with_edition(self.choice),
            Some(other) => {
                let mut both = (**base).clone();
                both.merge((**other).clone());
                both.with_edition(self.choice)
            }
        };
        self.edition = used;
        if self.packs.is_empty() {
            self.lib = Some(Arc::new(with_edition));
        } else {
            let mut lib = with_edition;
            for p in &self.packs {
                match Library::from_files(p.files.clone()) {
                    Ok(l) => {
                        lib.merge(l);
                    }
                    Err(e) => self.error = format!("Content pack {}: {e}", p.name),
                }
            }
            self.lib = Some(Arc::new(lib));
        }
        self.generation += 1;
    }

    fn add_pack<S: 'static>(&mut self, get: Get<S>, files: Vec<(String, Vec<u8>)>, from: &str) {
        let (name, files) = match pack_files(files) {
            Ok(v) => v,
            Err(e) => {
                self.error = format!("{from}: {e}");
                return;
            }
        };
        match Library::from_files(files.clone()) {
            Ok(l) if l.templates().next().is_some() => {}
            Ok(_) => {
                self.error = format!("{from}: no actors or props in it");
                return;
            }
            Err(e) => {
                self.error = format!("{from}: {e}");
                return;
            }
        }
        let key = format!("{PACK_KEY_PREFIX}{}", name.to_lowercase());
        let blob = encode_pack(&files);
        let label = name.clone();
        web::spawn::<S, _, _>(async move {
            let r = web::store_put(&key, &blob, &label).await;
            move |s: &mut S| {
                if let Err(e) = r {
                    get(s).error =
                        format!("Content pack {label}: added, but not kept for next time: {e}");
                }
            }
        });
        let key = format!("{PACK_KEY_PREFIX}{}", name.to_lowercase());
        self.packs.retain(|p| p.key != key);
        self.packs.push(WebPack { key, name, files });
        self.error.clear();
        self.apply_packs();
    }

    /// Add a content pack from a picked `.zip` (kept in the browser for next time).
    pub fn open_pack_zip<S: 'static>(&mut self, get: Get<S>, r: OpenedResult) {
        let f = match r {
            Ok(Some(f)) => f,
            Ok(None) => return,
            Err(e) => {
                self.error = format!("Pack: {e}");
                return;
            }
        };
        if f.bytes.len() > MAX_PACK_BYTES {
            self.error = format!("{}: larger than {}", f.name, mb(MAX_PACK_BYTES as f64));
            return;
        }
        let name = f.name.clone();
        let r = ZipFiles::new(f.bytes, wanted)
            .map_err(|e| e.to_string())
            .and_then(|mut zip| {
                let mut files = Vec::new();
                while let Some(step) = zip.step(usize::MAX) {
                    match step.map_err(|e| e.to_string())? {
                        Step::Partial => {}
                        Step::File(n, b) => files.push((n, b)),
                    }
                }
                Ok(files)
            });
        match r {
            Ok(files) => self.add_pack(get, files, &name),
            Err(e) => self.error = format!("{name}: {e}"),
        }
    }

    /// Add a content pack from a picked folder (its `.3cn`, `.3th` and `products.tsv`).
    pub fn open_pack_folder<S: 'static>(&mut self, get: Get<S>) {
        if self.busy.is_some() {
            return;
        }
        web::spawn::<S, _, _>(async move {
            let r = async {
                let limits = web::FolderLimits::default();
                let Some(picked) = web::pick_folder_files(wanted, limits).await? else {
                    return Ok(None);
                };
                web::read_picked(picked, MAX_PACK_BYTES as u64, |_, _| {})
                    .await
                    .map(Some)
            }
            .await;
            move |s: &mut S| match r {
                Ok(Some(files)) => get(s).add_pack(get, files, "Pack folder"),
                Ok(None) => {}
                Err(e) => get(s).error = format!("Pack folder: {e}"),
            }
        });
    }

    /// Forget every content pack added in this browser.
    pub fn forget_packs<S: 'static>(&mut self, get: Get<S>) {
        for p in self.packs.drain(..) {
            let key = p.key;
            web::spawn::<S, _, _>(async move {
                let r = web::store_delete(&key).await;
                move |s: &mut S| {
                    if let Err(e) = r {
                        get(s).error = format!("Content packs: {e}");
                    }
                }
            });
        }
        self.apply_packs();
    }

    /// Start up: list the site's sample movies, and load the original content right away
    /// when it is already cached or the page asks for it (`?content=original`, or
    /// `globalThis.MM_CONTENT = "original"` in its HTML).
    pub fn start<S: 'static>(&mut self, get: Get<S>) {
        self.starting = true;
        web::spawn::<S, _, _>(async move {
            let samples = async {
                let m = manifest("samples").await?;
                let cache = cache_name("samples", &m);
                web::prune_caches("3dmm-samples-", &cache).await;
                Ok::<_, String>(
                    m.files
                        .iter()
                        .filter(|f| crate::is_movie(&f.name))
                        .map(|f| MovieItem {
                            name: f.name.rsplit_once('.').map_or(&*f.name, |(n, _)| n).into(),
                            folder: "Samples".into(),
                            path: format!("Samples/{}", f.name),
                            note: String::new(),
                            src: MovieSrc::Url {
                                url: data_url(&format!("samples/{}", f.name)),
                                cache: Some(cache.clone()),
                                expect: expect(f),
                            },
                        })
                        .collect::<Vec<_>>(),
                )
            }
            .await;
            let cached = async {
                let m = manifest("content").await.ok()?;
                let cache = cache_name("content", &m);
                for f in &m.files {
                    if !web::is_cached(&data_url(&format!("content/{}", f.name)), &cache).await {
                        return Some(false);
                    }
                }
                Some(!m.files.is_empty())
            }
            .await
            .unwrap_or(false);
            let asked = web::query("content")
                .or_else(|| web::global_string("MM_CONTENT"))
                .is_some_and(|v| v == "original");
            let mut stored = Vec::new();
            if let Ok(list) = web::store_list(PACK_KEY_PREFIX).await {
                for info in list {
                    if let Ok(Some(r)) = web::store_get(&info.key, MAX_PACK_BYTES * 2).await
                        && let Ok(files) = decode_pack(&r.bytes)
                    {
                        stored.push(WebPack {
                            key: info.key,
                            name: r.name,
                            files,
                        });
                    }
                }
            }
            move |s: &mut S| {
                let c = get(s);
                c.cached = cached;
                for p in stored {
                    if !c.packs.iter().any(|q| q.key == p.key) {
                        c.packs.push(p);
                    }
                }
                c.apply_packs();
                match samples {
                    Ok(v) => c.samples = v,
                    Err(e) => c.error = format!("Sample movies: {e}"),
                }
                c.listed = true;
                c.relist();
                if cached || asked {
                    c.load_original(get);
                }
            }
        });
    }

    fn relist(&mut self) {
        self.movies = self.found.iter().chain(&self.samples).cloned().collect();
        self.generation += 1;
    }

    fn begin(&mut self, what: &str, files: bool) -> Option<Progress> {
        if self.busy.is_some() {
            return None;
        }
        let progress = Progress::new();
        self.busy = Some(Busy {
            what: what.into(),
            progress: progress.clone(),
            files,
        });
        self.error.clear();
        Some(progress)
    }

    /// End the running load (whatever happened, busy is cleared here).
    fn finish(&mut self, r: Result<Option<Loaded>, String>, original: bool) {
        self.busy = None;
        match r {
            Ok(Some(l)) => {
                self.original = original;
                // The content loaded before, if it is the other edition: its differing files
                // stay, to choose between (the rest of it goes).
                let new = l.lib.edition();
                let before = [
                    self.base
                        .take()
                        .and_then(|b| b.edition_part(true))
                        .map(|p| (p, self.source.clone())),
                    self.other_edition
                        .take()
                        .map(|p| (Arc::unwrap_or_clone(p), self.other_source.clone())),
                ];
                for (part, source) in before.into_iter().flatten() {
                    let e = part.edition();
                    if self.other_edition.is_none() && new.is_some() && e.is_some() && e != new {
                        self.other_edition = Some(Arc::new(part));
                        self.other_source = source;
                    }
                }
                self.base = Some(Arc::new(l.lib));
                self.apply_packs();
                self.source = l.source;
                self.found = l
                    .movies
                    .into_iter()
                    .map(|m| MovieItem {
                        path: format!("{}/{}.3mm", m.folder, m.name),
                        name: m.name,
                        folder: m.folder,
                        note: String::new(),
                        src: MovieSrc::Bytes(Arc::new(m.bytes)),
                    })
                    .collect();
                self.relist();
            }
            Ok(None) => {}
            Err(e) => self.error = e,
        }
    }

    /// Download the original content the site bundles (cached after the first time).
    /// Nothing happens when it is loaded already, or while another load runs.
    pub fn load_original<S: 'static>(&mut self, get: Get<S>) {
        if self.original && self.base.is_some() {
            return;
        }
        let what = if self.cached {
            "Loading the original content (cached)"
        } else {
            "Downloading the original content"
        };
        let Some(progress) = self.begin(what, false) else {
            return;
        };
        web::spawn::<S, _, _>(async move {
            let r = async {
                let m = manifest("content").await?;
                let cache = cache_name("content", &m);
                web::prune_caches("3dmm-content-", &cache).await;
                let total = m.total() as f64;
                let mut done = 0.0;
                let mut files = Vec::with_capacity(m.files.len());
                let mut from_cache = true;
                for f in &m.files {
                    let p = progress.clone();
                    let base = done;
                    let url = data_url(&format!("content/{}", f.name));
                    let got = web::fetch(&url, Some(&cache), &expect(f), move |l, _| {
                        p.set(base + l, total)
                    })
                    .await?;
                    from_cache &= got.cached;
                    done += got.bytes.len() as f64;
                    progress.set(done, total);
                    files.push((f.name.clone(), got.bytes));
                }
                let lib = Library::from_files(files).map_err(|e| e.to_string())?;
                let source = format!(
                    "the original 3D Movie Maker content ({}{})",
                    mb(done),
                    if from_cache {
                        ", from the browser's cache"
                    } else {
                        ""
                    }
                );
                Ok::<_, String>(Some(Loaded {
                    lib,
                    movies: Vec::new(),
                    source,
                }))
            }
            .await;
            move |s: &mut S| {
                let c = get(s);
                c.cached = r.is_ok();
                c.finish(r.map_err(|e| format!("Original content: {e}")), true);
            }
        });
    }

    /// Load a zip of a content folder (movies in it are listed too).
    pub fn open_zip<S: 'static>(&mut self, get: Get<S>, r: OpenedResult) {
        let f = match r {
            Ok(Some(f)) => f,
            Ok(None) => return,
            Err(e) => {
                self.error = format!("Zip: {e}");
                return;
            }
        };
        let Some(progress) = self.begin(&format!("Unpacking {}", f.name), false) else {
            return;
        };
        web::spawn::<S, _, _>(async move {
            let r = async {
                // An ISO image of the CD: its content files and movies, read in place.
                if is_iso(&f.bytes) {
                    web::yield_now().await;
                    let size = f.bytes.len() as f64;
                    // The zip limits: total and per file (aliases of one extent count once).
                    let l = mm_content::archive::Limits::default();
                    let limits = mm_content::iso::ExtractLimits {
                        entries: l.entries,
                        total_bytes: l.total_bytes,
                        entry_bytes: l.entry_bytes,
                    };
                    let files = mm_content::iso::extract(f.bytes, wanted, limits)
                        .map_err(|e| e.to_string())?;
                    return loaded(files, format!("{} ({})", f.name, mb(size)));
                }
                let mut zip = ZipFiles::new(f.bytes, wanted).map_err(|e| e.to_string())?;
                let total = zip.total_bytes() as f64;
                let mut files = Vec::with_capacity(zip.len());
                // A few MB a step, with a yield between: the page keeps drawing.
                while let Some(step) = zip.step(ZIP_STEP_BYTES) {
                    match step.map_err(|e| e.to_string())? {
                        Step::Partial => {}
                        Step::File(name, bytes) => files.push((name, bytes)),
                    }
                    progress.set(zip.inflated_bytes() as f64, total);
                    web::yield_now().await;
                }
                let done = zip.inflated_bytes() as f64;
                drop(zip);
                loaded(files, format!("{} ({})", f.name, mb(done)))
            }
            .await;
            move |s: &mut S| get(s).finish(r.map_err(|e| format!("{}: {e}", f.name)), false)
        });
    }

    /// Let the user choose a content folder (an installed `3D Movie Maker` folder, or
    /// `content-files`); movies in it are listed too. Nothing shows as busy until the user
    /// has chosen: a picker some browsers never report as cancelled can't leave the panel
    /// stuck.
    pub fn open_folder<S: 'static>(&mut self, get: Get<S>) {
        if self.busy.is_some() {
            return;
        }
        web::spawn::<S, _, _>(async move {
            let r = web::pick_folder_files(wanted, web::FolderLimits::default()).await;
            move |s: &mut S| match r {
                Ok(Some(files)) => get(s).read_folder(get, files),
                Ok(None) => {}
                Err(e) => get(s).error = format!("Folder: {e}"),
            }
        });
    }

    fn read_folder<S: 'static>(&mut self, get: Get<S>, files: web::PickedFiles) {
        let Some(progress) = self.begin("Reading the folder", true) else {
            return;
        };
        web::spawn::<S, _, _>(async move {
            let r = async {
                let p = progress.clone();
                let max = web::FolderLimits::default().file_bytes;
                let files = web::read_picked(files, max, move |d, t| p.set(d, t)).await?;
                let top = files
                    .first()
                    .and_then(|(p, _)| p.split(['/', '\\']).next())
                    .unwrap_or("folder")
                    .to_string();
                let size: usize = files.iter().map(|f| f.1.len()).sum();
                loaded(files, format!("folder {top} ({})", mb(size as f64)))
            }
            .await;
            move |s: &mut S| get(s).finish(r.map_err(|e| format!("Folder: {e}")), false)
        });
    }

    /// The content panel: status and the three ways to load content.
    pub fn view<S: 'static>(&self, theme: &Theme, get: Get<S>) -> El {
        // Two rows, so it fits a 200 px sidebar.
        let original = button(
            theme,
            "content-original",
            "Load original content",
            move |s: &mut S| get(s).load_original(get),
        );
        let own = row()
            .w_full()
            .gap(6.0)
            .child(open_file_button(
                theme,
                "content-zip",
                "Zip or ISO…",
                FileRequest::new(
                    "Open the 3D Movie Maker CD's ISO image, or a .zip of its content",
                )
                .filter("ISO images and zip archives", &["iso", "zip"]),
                move |s: &mut S, r| get(s).open_zip(get, r),
            ))
            .child(button(
                theme,
                "content-folder",
                "Folder…",
                move |s: &mut S| get(s).open_folder(get),
            ));
        let mut packs = row()
            .w_full()
            .gap(6.0)
            .child(open_file_button(
                theme,
                "content-pack-zip",
                "Pack…",
                FileRequest::new("Add a content pack (.zip of a pack folder)")
                    .filter("Zip archives", &["zip"]),
                move |s: &mut S, r| get(s).open_pack_zip(get, r),
            ))
            .child(button(
                theme,
                "content-pack-folder",
                "Pack folder…",
                move |s: &mut S| get(s).open_pack_folder(get),
            ));
        if !self.packs.is_empty() {
            packs = packs.child(button(
                theme,
                "content-pack-forget",
                "Forget packs",
                move |s: &mut S| get(s).forget_packs(get),
            ));
        }
        col()
            .w_full()
            .gap(6.0)
            .child(heading(theme, "Content"))
            .child(original)
            .child(own)
            .child(packs)
            .child(caption(theme, self.status()).wrap())
    }
}

/// Whether `bytes` are an ISO 9660 image (`CD001` in the first volume descriptor).
fn is_iso(bytes: &[u8]) -> bool {
    bytes.get(0x8001..0x8006) == Some(b"CD001")
}

fn loaded(files: Vec<(String, Vec<u8>)>, source: String) -> Result<Option<Loaded>, String> {
    let (content, movies) = split_movies(files);
    let lib = Library::from_files(content).map_err(|e| e.to_string())?;
    Ok(Some(Loaded {
        lib,
        movies,
        source,
    }))
}

/// Uncompressed bytes inflated between two yields to the browser while unpacking a zip.
const ZIP_STEP_BYTES: usize = 2 << 20;

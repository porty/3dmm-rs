//! The 3D Movie Maker content library.
//!
//! A [`Library`] holds one or more *products* (sources): 3D Movie Maker
//! itself (`sid` 2, directory `3D Movie Maker` / `3DMOVIE`) and any add-on
//! product installed next to it under `Microsoft Kids`. Each product is a
//! [`ContentSource`] — a directory on disk ([`DirSource`], not on wasm) or
//! files in memory ([`MemorySource`]). Which sid a directory has comes from a
//! [`SourceTable`] (the registry's `Products` key in the original), never from
//! directory order; see [`Library::open_dir_with`].
//!
//! Files are opened lazily and cached. Lookups by file name are
//! case-insensitive. Like the original tag manager (`TAGM`,
//! `SRC/ENGINE/TAGMAN.CPP`), a [`Tag`] `{sid, ctg, cno}` is resolved by
//! searching all `*.3cn` content files of the product with that `sid` for
//! the chunk `(ctg, cno)`; the first file containing it wins. A
//! [`SID_USE_CRF`] tag names a chunk in the *referencing* file, so it is only
//! resolved with that file as context ([`Library::resolve_in`]). Thumbnail
//! files (`*.3th`) are indexed the way the studio browsers do
//! (`BCL::_FAddGokdToThd`, `SRC/STUDIO/BROWSER.CPP`): every thumbnail chunk
//! carries a `TFC` naming the content it shows.
//!
//! See `docs/formats/content-library.md`.

#![forbid(unsafe_code)]

#[cfg(feature = "zip")]
pub mod archive;
pub mod edition;
pub mod iso;
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
pub mod locate;
pub mod memory;
mod source;
mod sources;
mod thumbs;

use std::sync::{Arc, OnceLock};

use mm_chunky::{Chunk, ChunkId, ChunkyFile};
use mm_core::{ChunkNumber, ChunkTag, Error, Result};

pub use edition::{Edition, EditionChoice, EditionUse};
pub use memory::OnceSource;
pub use source::{ContentSource, MemorySource};
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
pub use source::{DirSource, find_product_dirs};
pub use sources::{BUILTIN_SOURCES, SID_3DMM, SID_UNREGISTERED_BASE, Source, SourceTable};
pub use thumbs::{Tfc, Thumbnail, parse_tfc};

pub use mm_core::{SID_INVALID, SID_USE_CRF};

/// Tags of the content kinds indexed by the library.
pub mod tags {
    use mm_core::ChunkTag;
    /// Actor / prop / 3-D text template.
    pub const TMPL: ChunkTag = ChunkTag::new(b"TMPL");
    /// Background.
    pub const BKGD: ChunkTag = ChunkTag::new(b"BKGD");
    /// Movie sound.
    pub const MSND: ChunkTag = ChunkTag::new(b"MSND");
    /// Material.
    pub const MTRL: ChunkTag = ChunkTag::new(b"MTRL");
    /// 3-D font.
    pub const TDF: ChunkTag = ChunkTag::new(b"TDF ");
    /// 3-D text marker child of a TMPL.
    pub const TDT: ChunkTag = ChunkTag::new(b"TDT ");
    /// Camera (child of a BKGD).
    pub const CAM: ChunkTag = ChunkTag::new(b"CAM ");
    /// Browser descriptor.
    pub const GOKD: ChunkTag = ChunkTag::new(b"GOKD");
    /// Masked bitmap.
    pub const MBMP: ChunkTag = ChunkTag::new(b"MBMP");
}

/// What a file is, from its extension (`kftgContent` = `3CN`,
/// `kftgThumbDesc` = `3TH`, ...).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileKind {
    /// `*.3cn`: content searched by tag resolution.
    Content,
    /// `*.3th`: browser thumbnails / descriptors.
    Thumbnails,
    /// `*.chk`: application / studio chunky files.
    App,
    /// `*.3mm`, `*.ms`: movies.
    Movie,
    /// Anything else (videos, ...).
    Other,
}

impl FileKind {
    /// Classify a file name.
    pub fn of(name: &str) -> FileKind {
        let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
        let is = |e: &str| ext.eq_ignore_ascii_case(e);
        if is("3cn") {
            FileKind::Content
        } else if is("3th") {
            FileKind::Thumbnails
        } else if is("chk") {
            FileKind::App
        } else if is("3mm") || is("ms") {
            FileKind::Movie
        } else {
            FileKind::Other
        }
    }
}

/// A cross-file chunk reference (`TAG` without the run-time `pcrf`); the shared
/// [`mm_core::Tag`].
pub use mm_core::Tag;

/// One file of a product, opened once. Clones of the library share the cell (and the
/// source), so a file is read once however many clones open it.
#[derive(Clone)]
struct FileSlot {
    name: String,
    kind: FileKind,
    cell: Arc<OnceLock<std::result::Result<Arc<ChunkyFile>, String>>>,
    /// Where the file is read from when not the product's source: another copy of the
    /// content supplying it ([`Library::with_edition`]).
    source: Option<Arc<dyn ContentSource>>,
}

/// One product (content source).
#[derive(Clone)]
pub struct Product {
    /// Source id used in tags.
    pub sid: i32,
    /// Product name (e.g. `3D Movie Maker`).
    pub name: String,
    /// The directory name matched against registrations ([`SourceOverlay::bind`]).
    dir_name: String,
    /// The registration that gave the sid (`"Long/Short"`), if one did.
    registration: Option<String>,
    source: Arc<dyn ContentSource>,
    files: Vec<FileSlot>,
}

impl std::fmt::Debug for Product {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Product")
            .field("sid", &self.sid)
            .field("name", &self.name)
            .field("source", &self.source.describe())
            .field(
                "files",
                &self.files.iter().map(|s| &s.name).collect::<Vec<_>>(),
            )
            .finish()
    }
}

impl Product {
    /// The registry title (`"Long/Short"`, `kszProductsKey`) the product's sid came from:
    /// what a movie that uses its content records in its source list
    /// (`TAGM::FMergeGstSource`). `None` for directories no registration names.
    pub fn registered_title(&self) -> Option<&str> {
        self.registration.as_deref()
    }

    /// The directory name (matched against registrations).
    pub fn dir_name(&self) -> &str {
        &self.dir_name
    }

    /// The source's description.
    pub fn describe(&self) -> String {
        self.source.describe()
    }

    /// File names with their kinds, sorted case-insensitively (the order in
    /// which content files are searched).
    pub fn files(&self) -> impl Iterator<Item = (&str, FileKind)> {
        self.files.iter().map(|s| (s.name.as_str(), s.kind))
    }

    fn slot(&self, name: &str) -> Option<&FileSlot> {
        self.files
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name))
    }

    /// Open (once) and return a file by case-insensitive name.
    pub fn file(&self, name: &str) -> Result<Arc<ChunkyFile>> {
        let slot = self
            .slot(name)
            .ok_or_else(|| Error::not_found(format!("{name} in {}", self.describe())))?;
        self.open_slot(slot)
    }

    fn open_slot(&self, slot: &FileSlot) -> Result<Arc<ChunkyFile>> {
        slot.cell
            .get_or_init(|| {
                slot.source
                    .as_ref()
                    .unwrap_or(&self.source)
                    .read(&slot.name)
                    .and_then(ChunkyFile::from_bytes)
                    .map(Arc::new)
                    .map_err(|e| format!("{}: {e}", slot.name))
            })
            .clone()
            .map_err(Error::invalid)
    }

    /// Open every file of `kind` (skipping ones that fail to parse when
    /// `strict` is false).
    pub fn files_of(&self, kind: FileKind) -> Vec<(String, Result<Arc<ChunkyFile>>)> {
        self.files
            .iter()
            .filter(|s| s.kind == kind)
            .map(|s| (s.name.clone(), self.open_slot(s)))
            .collect()
    }
}

/// Sids a referencing file (a movie) binds to the library's products, from its own source
/// list (`TAGM::FAddStnSource`): add-on products have install-specific sids.
///
/// The overlay belongs to the referencing file, never to the [`Library`], so movies
/// loaded from one shared library (even concurrently) cannot see each other's
/// registrations. Pass it with the file as [`Crf::sources`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceOverlay {
    /// `(sid, product index)`.
    aliases: Vec<(i32, usize)>,
    /// `(sid, title)` of registrations no product matched.
    missing: Vec<(i32, String)>,
}

impl SourceOverlay {
    /// No extra sids.
    pub fn new() -> Self {
        Self::default()
    }

    /// Bind `sid` to the product of `lib` whose directory is the title's long or short
    /// name, unless `sid` already names a product (of the library or of this overlay).
    /// Returns the sid's product index when `sid` is (now) known.
    ///
    /// Unlike `TAGM::FAddStnSource`, a sid the library has is rebound when that product
    /// is not the title's and another product is: add-on sids are per installation, and
    /// two packs may share one, so the title decides. 3D Movie Maker's fixed sid 2 is
    /// never rebound.
    pub fn bind(&mut self, lib: &Library, sid: i32, title: &str) -> Option<usize> {
        let src = Source::new(sid, title);
        let is_title = |p: &Product| {
            src.matches_dir(&p.dir_name)
                || src.matches_dir(&p.name)
                || p.registration.as_deref().is_some_and(|r| {
                    let r = Source::new(sid, r);
                    src.matches_dir(&r.long) || src.matches_dir(&r.short)
                })
        };
        let found = || lib.products.iter().position(is_title);
        if let Some(i) = lib.product_index(sid, Some(self)) {
            if sid == SID_3DMM || title.trim().is_empty() || is_title(&lib.products[i]) {
                return Some(i);
            }
            let Some(j) = found() else { return Some(i) };
            self.aliases.retain(|&(s, _)| s != sid);
            self.aliases.push((sid, j));
            return Some(j);
        }
        let Some(i) = found() else {
            if !self.missing.iter().any(|(s, _)| *s == sid) {
                self.missing.push((sid, src.title()));
            }
            return None;
        };
        self.aliases.push((sid, i));
        Some(i)
    }

    /// The products bound sources named that the library does not have: `(sid,
    /// "Long/Short")`.
    pub fn missing(&self) -> &[(i32, String)] {
        &self.missing
    }

    /// A message for content of product `sid` that is not in the library, naming the
    /// product when the referencing file's source list does.
    pub fn missing_message(&self, sid: i32) -> String {
        match self.missing.iter().find(|(s, _)| *s == sid) {
            Some((_, title)) => format!(
                "needs product \"{title}\" (sid {sid}), which is not in the library: add its content pack (--content DIR or MM_EXTRA_CONTENT)"
            ),
            None => format!("needs product sid {sid}, which is not in the library"),
        }
    }

    /// An overlay with every `(sid, title)` of a source list bound (see [`bind`](Self::bind)).
    pub fn from_sources<'a>(
        lib: &Library,
        sources: impl IntoIterator<Item = (i32, &'a str)>,
    ) -> Self {
        let mut o = Self::new();
        for (sid, title) in sources {
            o.bind(lib, sid, title);
        }
        o
    }

    fn get(&self, sid: i32) -> Option<usize> {
        self.aliases
            .iter()
            .find(|&&(s, _)| s == sid)
            .map(|&(_, i)| i)
    }

    /// Whether nothing is bound.
    pub fn is_empty(&self) -> bool {
        self.aliases.is_empty()
    }
}

/// The referencing file (`pcrf`) that [`SID_USE_CRF`] tags resolve in, e.g. a movie,
/// with the sids it binds ([`SourceOverlay`]).
#[derive(Debug, Clone)]
pub struct Crf {
    /// A name for the file (reported as [`ChunkRef::file_name`]).
    pub name: String,
    /// The file.
    pub file: Arc<ChunkyFile>,
    /// The file's sid bindings; product tags resolved with this `Crf` use them.
    pub sources: Arc<SourceOverlay>,
}

impl Crf {
    /// A referencing file without sid bindings.
    pub fn new(name: impl Into<String>, file: Arc<ChunkyFile>) -> Self {
        Crf {
            name: name.into(),
            file,
            sources: Arc::default(),
        }
    }

    /// The same file with sid bindings.
    pub fn with_sources(mut self, sources: Arc<SourceOverlay>) -> Self {
        self.sources = sources;
        self
    }
}

impl From<&ChunkRef> for Crf {
    /// The file a resolved chunk lives in (children of a sid-0 chunk resolve there).
    fn from(r: &ChunkRef) -> Self {
        Crf::new(r.file_name.clone(), r.file.clone())
    }
}

impl Crf {
    /// The file a resolved chunk lives in, keeping this file's sid bindings.
    pub fn child(&self, r: &ChunkRef) -> Crf {
        Crf::from(r).with_sources(self.sources.clone())
    }
}

/// A resolved chunk: the file holding it and its id.
#[derive(Debug, Clone)]
pub struct ChunkRef {
    /// The sid of the tag that was resolved ([`SID_USE_CRF`] for a chunk found in the
    /// referencing file).
    pub sid: i32,
    /// The file name.
    pub file_name: String,
    /// The file.
    pub file: Arc<ChunkyFile>,
    /// The chunk id.
    pub id: ChunkId,
}

impl ChunkRef {
    /// The chunk's index entry.
    pub fn chunk(&self) -> Option<&Chunk> {
        self.file.get_id(self.id)
    }
    /// The chunk's (decompressed) data.
    pub fn data(&self) -> Result<Vec<u8>> {
        Ok(self.file.data_of(self.id.tag, self.id.number)?.into_owned())
    }
    /// The chunk's name.
    pub fn name(&self) -> Option<&str> {
        self.chunk().and_then(|c| c.name.as_deref())
    }
}

/// What an index entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum EntryKind {
    /// An actor template (TMPL without the prop or 3-D text flag).
    Actor,
    /// A prop template (`ftmplProp`).
    Prop,
    /// A 3-D text template (has a `TDT ` child or `ftmplTdt`).
    Text,
    /// A background (`BKGD`).
    Background,
    /// A movie sound (`MSND`).
    Sound,
    /// A generic material (root `MTRL`, as in `mtrls.3cn`).
    Material,
    /// A 3-D font (`TDF `).
    Font,
}

/// One indexed content item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Kind.
    pub kind: EntryKind,
    /// Where it lives: `(sid, ctg, cno)`.
    pub tag: Tag,
    /// The content file holding it.
    pub file_name: String,
    /// The chunk name (may be empty, e.g. materials).
    pub name: String,
}

#[derive(Debug, Default, Clone)]
struct Index {
    entries: Vec<Entry>,
    errors: Vec<String>,
}

/// A product directory found in a tree, before it has a sid.
struct Found {
    /// Product name (the directory's, or `3D Movie Maker`).
    name: String,
    /// The directory's own name.
    dir_name: String,
    source: Arc<dyn ContentSource>,
    /// The directory's own `products.tsv`.
    manifest: Option<String>,
}

/// `dir`'s own `products.tsv` (any case), if it has one.
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
fn own_manifest_file(dir: &std::path::Path) -> Result<Option<String>> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Ok(None);
    };
    for e in rd.flatten() {
        if e.file_name()
            .to_string_lossy()
            .eq_ignore_ascii_case("products.tsv")
        {
            let path = e.path();
            if path.is_file() {
                let text = std::fs::read_to_string(&path)
                    .map_err(|err| Error::invalid(format!("{}: {err}", path.display())))?;
                return Ok(Some(text));
            }
        }
    }
    Ok(None)
}

/// Which content a [`Library`] holds: every library that was made or changed on its own
/// has another one, a clone the original's until either changes. So content read from a
/// library is only good for one with the same revision ([`Library::revision`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Revision(u64);

impl Default for Revision {
    /// One no library has had.
    fn default() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Revision(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }
}

/// The content library.
///
/// Cloning is cheap and shares the products' files (each is still read once), so a
/// clone can be extended ([`merge`](Self::merge)) while the original stays in use.
#[derive(Debug, Default, Clone)]
pub struct Library {
    products: Vec<Product>,
    index: OnceLock<Index>,
    thumbs: OnceLock<(Vec<Thumbnail>, Vec<String>)>,
    revision: Revision,
}

impl Library {
    /// An empty library.
    pub fn new() -> Self {
        Self::default()
    }

    /// Which content this is: the same for a clone, another one after any change.
    pub fn revision(&self) -> Revision {
        self.revision
    }

    /// The products changed: what was read from them is to be read again.
    fn content_changed(&mut self) {
        self.index = OnceLock::new();
        self.thumbs = OnceLock::new();
        self.revision = Revision::default();
    }

    /// Add a product. Fails if the sid is already used or listing fails.
    pub fn add_product(
        &mut self,
        sid: i32,
        name: impl Into<String>,
        source: impl ContentSource + 'static,
    ) -> Result<&mut Self> {
        let name = name.into();
        self.push_product(sid, name.clone(), name, Arc::new(source))?;
        Ok(self)
    }

    fn push_product(
        &mut self,
        sid: i32,
        name: String,
        dir_name: String,
        source: Arc<dyn ContentSource>,
    ) -> Result<()> {
        if self.products.iter().any(|p| p.sid == sid) {
            return Err(Error::invalid(format!("sid {sid} already added")));
        }
        let mut names = source.list()?;
        names.sort_by_key(|n| n.to_ascii_lowercase());
        names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        let files = names
            .into_iter()
            .map(|name| FileSlot {
                kind: FileKind::of(&name),
                name,
                cell: Arc::new(OnceLock::new()),
                source: None,
            })
            .collect();
        self.products.push(Product {
            sid,
            name,
            dir_name,
            registration: None,
            source,
            files,
        });
        self.content_changed();
        Ok(())
    }

    /// Open a directory: a product directory, one containing `3D Movie
    /// Maker`/`3DMOVIE`, or a `Microsoft Kids` tree (see
    /// [`find_product_dirs`]), with the [`SourceTable::builtin`] registrations
    /// overridden by a `products.tsv` manifest in `path`, if there is one. See
    /// [`open_dir_with`](Self::open_dir_with).
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    pub fn open_dir(path: impl AsRef<std::path::Path>) -> Result<Self> {
        let path = path.as_ref();
        let mut table = SourceTable::builtin();
        let manifest = path.join("products.tsv");
        if manifest.is_file() {
            let text = std::fs::read_to_string(&manifest)
                .map_err(|e| Error::invalid(format!("{}: {e}", manifest.display())))?;
            table = table.overridden_by(&SourceTable::parse_tsv(&text)?);
        }
        Self::open_dir_with(path, &table)
    }

    /// Open a directory like [`open_dir`](Self::open_dir) with explicit registrations.
    ///
    /// Every product directory gets the sid whose long or short name matches the
    /// directory's name (`TAGM::_FBuildFniHD`). A directory given directly as `path` that
    /// no registration names is taken to be 3D Movie Maker (sid 2), so a bare copy of the
    /// content files works. Other unmatched directories get local sids from
    /// [`SID_UNREGISTERED_BASE`] up, in name order; movies cannot refer to them until
    /// a [`SourceOverlay`] binds their real sid (for example from the movie's own source
    /// list); the library itself is never changed by that.
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    pub fn open_dir_with(path: impl AsRef<std::path::Path>, table: &SourceTable) -> Result<Self> {
        let root = path.as_ref();
        let dirs = find_product_dirs(root)?;
        let direct = dirs.len() == 1 && dirs[0].1 == root;
        let mut products = Vec::with_capacity(dirs.len());
        for (name, dir) in dirs {
            let dir_name = dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let manifest = own_manifest_file(&dir)?;
            let source: Arc<dyn ContentSource> = Arc::new(DirSource::new(dir));
            products.push(Found {
                name,
                dir_name,
                source,
                manifest,
            });
        }
        Self::assemble(products, direct, table)
    }

    /// Open a content tree held in memory: `(relative path, bytes)` pairs, for example the
    /// files of a zip archive or of a folder picked in a browser. Product directories are
    /// found as [`open_dir`](Self::open_dir) finds them (see [`memory::product_dirs`]),
    /// with the [`SourceTable::builtin`] registrations overridden by a `products.tsv` at the
    /// tree's top. Files are handed over to the library when first opened, so the bytes are
    /// not held twice. Only content, thumbnail and application files are kept
    /// ([`memory::is_content_file`]); movies and anything else are dropped.
    pub fn from_files(files: impl IntoIterator<Item = (String, Vec<u8>)>) -> Result<Self> {
        let files: Vec<(String, Vec<u8>)> = files.into_iter().collect();
        memory::check_paths(files.iter().map(|(p, _)| p.as_str()))?;
        let mut table = SourceTable::builtin();
        if let Some(text) = memory::top_manifest(&files) {
            table = table.overridden_by(&SourceTable::parse_tsv(&text)?);
        }
        Self::from_files_with(files, &table)
    }

    /// [`from_files`](Self::from_files) with explicit registrations.
    pub fn from_files_with(
        files: impl IntoIterator<Item = (String, Vec<u8>)>,
        table: &SourceTable,
    ) -> Result<Self> {
        let (groups, direct) = memory::group_products(files)?;
        let products = groups.into_iter().map(|g| Found {
            name: g.name,
            dir_name: g.dir_name,
            source: Arc::new(g.source),
            manifest: g.manifest,
        });
        Self::assemble(products, direct, table)
    }

    /// Give each product directory its sid (see [`open_dir_with`](Self::open_dir_with)),
    /// in search order; `direct` when the tree is a single product directory.
    ///
    /// A directory's registration is, first, its own `products.tsv` (a content pack's):
    /// the entry naming the directory, or its only entry whatever the directory is called
    /// (a renamed pack, or packs side by side in a tree). Then the tree's registrations by
    /// directory name. A registration whose sid another product already has keeps its
    /// title under a local sid, so movies still bind it by name.
    fn assemble(
        products: impl IntoIterator<Item = Found>,
        direct: bool,
        table: &SourceTable,
    ) -> Result<Self> {
        let mut lib = Library::new();
        for f in products {
            let own = match &f.manifest {
                Some(text) => Some(
                    SourceTable::parse_tsv(text)
                        .map_err(|e| Error::invalid(format!("{}/products.tsv: {e}", f.dir_name)))?,
                ),
                None => None,
            };
            let registration: Option<Source> = own
                .as_ref()
                .and_then(|t| {
                    let mut it = t.iter();
                    t.iter()
                        .find(|s| s.matches_dir(&f.dir_name))
                        .or_else(|| match (it.next(), it.next()) {
                            (Some(only), None) => Some(only),
                            _ => None,
                        })
                        .cloned()
                })
                .or_else(|| {
                    table
                        .sid_of_dir(&f.dir_name)
                        .and_then(|sid| table.get(sid))
                        .cloned()
                });
            let sid = match &registration {
                Some(r) if lib.product_index(r.sid, None).is_none() => r.sid,
                None if direct => SID_3DMM,
                _ => lib.next_local_sid(),
            };
            let name = registration.as_ref().map_or(f.name, |r| r.long.clone());
            lib.push_product(sid, name, f.dir_name, f.source)?;
            if let Some(p) = lib.products.last_mut() {
                p.registration = registration.as_ref().map(Source::title);
            }
        }
        Ok(lib)
    }

    /// The first local sid ([`SID_UNREGISTERED_BASE`] up) no product has.
    fn next_local_sid(&self) -> i32 {
        let mut sid = SID_UNREGISTERED_BASE;
        while self.product_index(sid, None).is_some() {
            sid += 1;
        }
        sid
    }

    /// The overlay first: it may rebind a sid the library has ([`SourceOverlay::bind`]).
    fn product_index(&self, sid: i32, overlay: Option<&SourceOverlay>) -> Option<usize> {
        overlay
            .and_then(|o| o.get(sid))
            .or_else(|| self.products.iter().position(|p| p.sid == sid))
    }

    /// [`open_path`](Self::open_path) on `$MM_CONTENT_DIR`, then
    /// [`add_dir`](Self::add_dir) on every directory of `$MM_EXTRA_CONTENT` (a path list,
    /// `:`-separated, `;` on Windows), for example content packs.
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    pub fn from_env() -> Result<Self> {
        let dir = std::env::var_os("MM_CONTENT_DIR")
            .ok_or_else(|| Error::not_found("MM_CONTENT_DIR is not set"))?;
        let mut lib = Self::open_path(dir)?;
        lib.add_env_extras()?;
        Ok(lib)
    }

    /// Open content wherever it is: an ISO image file (or CD device) with
    /// [`open_iso`](Self::open_iso), else a directory with [`open_dir`](Self::open_dir).
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    pub fn open_path(path: impl AsRef<std::path::Path>) -> Result<Self> {
        let path = path.as_ref();
        if path.is_dir() {
            Self::open_dir(path)
        } else if path.exists() {
            Self::open_iso(path)
        } else {
            Err(Error::not_found(format!(
                "{} does not exist",
                path.display()
            )))
        }
    }

    /// The library our command-line apps open: the first of `dirs` (or `$MM_CONTENT_DIR`
    /// when there are none) with the others added ([`add_path`](Self::add_path), e.g.
    /// content packs given with repeated `--content`), then `$MM_EXTRA_CONTENT`'s. Each
    /// may be a directory or an ISO image. See [`locate`] for the apps' full search.
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    pub fn open_dirs<P: AsRef<std::path::Path>>(dirs: &[P]) -> Result<Self> {
        let Some((first, rest)) = dirs.split_first() else {
            return Self::from_env();
        };
        let mut lib = Self::open_path(first)
            .map_err(|e| Error::invalid(format!("{}: {e}", first.as_ref().display())))?;
        for d in rest {
            lib.add_path(d)
                .map_err(|e| Error::invalid(format!("{}: {e}", d.as_ref().display())))?;
        }
        lib.add_env_extras()?;
        Ok(lib)
    }

    /// [`add_dir`](Self::add_dir) on every directory of `$MM_EXTRA_CONTENT`.
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    pub fn add_env_extras(&mut self) -> Result<()> {
        if let Some(list) = std::env::var_os("MM_EXTRA_CONTENT") {
            for dir in std::env::split_paths(&list).filter(|p| !p.as_os_str().is_empty()) {
                self.add_dir(&dir).map_err(|e| {
                    Error::invalid(format!("MM_EXTRA_CONTENT: {}: {e}", dir.display()))
                })?;
            }
        }
        Ok(())
    }

    /// Add more products from a directory (a content pack, an add-on's directory, or a
    /// whole `Microsoft Kids` tree), found and registered as [`open_dir`](Self::open_dir)
    /// does. See [`merge`](Self::merge). Returns how many products were added.
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    pub fn add_dir(&mut self, path: impl AsRef<std::path::Path>) -> Result<usize> {
        let other = Self::open_dir(path)?;
        Ok(self.merge(other))
    }

    /// [`add_dir`](Self::add_dir) for a directory, or the products of an ISO image.
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    pub fn add_path(&mut self, path: impl AsRef<std::path::Path>) -> Result<usize> {
        let other = Self::open_path(path)?;
        Ok(self.merge(other))
    }

    /// Add more products from files held in memory, as [`from_files`](Self::from_files)
    /// reads them (a content pack's `.3cn`, `.3th` and `products.tsv`, or a zip of one).
    /// See [`merge`](Self::merge). Returns how many products were added.
    pub fn add_files(
        &mut self,
        files: impl IntoIterator<Item = (String, Vec<u8>)>,
    ) -> Result<usize> {
        let other = Self::from_files(files)?;
        Ok(self.merge(other))
    }

    /// Append `other`'s products, after this library's (they are searched later).
    ///
    /// A product whose directory is already here (same directory name and sid) is
    /// skipped. One whose sid is taken keeps working under a local sid
    /// ([`SID_UNREGISTERED_BASE`] up), with its registration kept so movies still bind it
    /// by name ([`SourceOverlay::bind`]). A directory taken for 3D Movie Maker only because
    /// it was opened directly (sid 2, no registration) gets a local sid too.
    pub fn merge(&mut self, other: Library) -> usize {
        let mut added = 0;
        for mut p in other.products {
            let same = self.products.iter().any(|q| {
                q.sid == p.sid
                    && q.dir_name.eq_ignore_ascii_case(&p.dir_name)
                    && q.describe() == p.describe()
            });
            if same {
                continue;
            }
            let unregistered_3dmm = p.sid == SID_3DMM && p.registration.is_none();
            if unregistered_3dmm || self.product_index(p.sid, None).is_some() {
                p.sid = self.next_local_sid();
                if unregistered_3dmm {
                    p.name = p.dir_name.clone();
                }
            }
            self.products.push(p);
            added += 1;
        }
        if added > 0 {
            self.content_changed();
        }
        added
    }

    /// Give product `sid` the registry title (`"Long/Short"`) movies record for it
    /// ([`Product::registered_title`]), as a `products.tsv` would. False when no product
    /// has that sid.
    pub fn register(&mut self, sid: i32, title: &str) -> bool {
        let Some(p) = self.products.iter_mut().find(|p| p.sid == sid) else {
            return false;
        };
        p.registration = Some(title.to_string());
        // (The title decides which product a movie's sid is bound to.)
        self.content_changed();
        true
    }

    /// Put `front`'s files in front of product `sid`'s, as one product: a file of the
    /// same name (ignoring case) is `front`'s, the others are added; the product keeps
    /// its sid, name and registration. `front`'s files keep their own source and any file
    /// it has already opened. Returns how many of `sid`'s files `front` hid; fails when
    /// no product has that sid.
    pub fn layer_product(&mut self, sid: i32, front: &Product) -> Result<usize> {
        let p = self
            .products
            .iter_mut()
            .find(|p| p.sid == sid)
            .ok_or_else(|| Error::not_found(format!("product sid {sid}")))?;
        let names: std::collections::HashSet<String> = front
            .files
            .iter()
            .map(|f| f.name.to_ascii_lowercase())
            .collect();
        let before = p.files.len();
        p.files
            .retain(|f| !names.contains(&f.name.to_ascii_lowercase()));
        let hidden = before - p.files.len();
        p.files.extend(front.files.iter().map(|f| FileSlot {
            source: Some(f.source.clone().unwrap_or_else(|| front.source.clone())),
            ..f.clone()
        }));
        p.files.sort_by_key(|f| f.name.to_ascii_lowercase());
        self.content_changed();
        Ok(hidden)
    }

    /// The products, in the order added.
    pub fn products(&self) -> &[Product] {
        &self.products
    }

    /// A product by its own sid.
    pub fn product(&self, sid: i32) -> Option<&Product> {
        self.product_in(sid, None)
    }

    /// A product by sid: its own, or one `overlay` binds.
    pub fn product_in(&self, sid: i32, overlay: Option<&SourceOverlay>) -> Option<&Product> {
        self.product_index(sid, overlay).map(|i| &self.products[i])
    }

    /// The default product (the first added).
    pub fn default_product(&self) -> Option<&Product> {
        self.products.first()
    }

    /// Open a file of product `sid` by case-insensitive name.
    pub fn file(&self, sid: i32, name: &str) -> Result<Arc<ChunkyFile>> {
        self.product(sid)
            .ok_or_else(|| Error::not_found(format!("product sid {sid}")))?
            .file(name)
    }

    /// Resolve a product tag the way `TAGM::PbacoFetch` does: search the content files
    /// of product `tag.sid` (in case-insensitive name order) for `(ctg, cno)`.
    ///
    /// A [`SID_USE_CRF`] tag names a chunk in the referencing file, which this call does
    /// not know: it is an error. Use [`resolve_in`](Self::resolve_in).
    pub fn resolve(&self, tag: &Tag) -> Result<Option<ChunkRef>> {
        self.resolve_with(tag, None)
    }

    /// Resolve `tag` as referenced from `crf`: [`SID_USE_CRF`] tags are looked up in
    /// `crf` only (`ptag->pcrf->PbacoFetch`), other tags in their product (by its own sid
    /// or one [`Crf::sources`] binds).
    pub fn resolve_in(&self, tag: &Tag, crf: &Crf) -> Result<Option<ChunkRef>> {
        self.resolve_with(tag, Some(crf))
    }

    /// [`resolve`](Self::resolve) or [`resolve_in`](Self::resolve_in).
    pub fn resolve_with(&self, tag: &Tag, crf: Option<&Crf>) -> Result<Option<ChunkRef>> {
        let id = ChunkId::new(tag.ctg, tag.cno);
        if tag.sid == SID_USE_CRF {
            let crf = crf.ok_or_else(|| {
                Error::invalid(format!(
                    "{id} has sid 0 (ksidUseCrf): it can only be resolved in the referencing file"
                ))
            })?;
            return Ok(crf.file.get_id(id).is_some().then(|| ChunkRef {
                sid: SID_USE_CRF,
                file_name: crf.name.clone(),
                file: crf.file.clone(),
                id,
            }));
        }
        let Some(p) = self.product_in(tag.sid, crf.map(|c| &*c.sources)) else {
            return Ok(None);
        };
        for s in p.files.iter().filter(|s| s.kind == FileKind::Content) {
            // Like the indexer, skip files that fail to open.
            let Ok(f) = p.open_slot(s) else {
                continue;
            };
            if f.get_id(id).is_some() {
                return Ok(Some(ChunkRef {
                    sid: tag.sid,
                    file_name: s.name.clone(),
                    file: f,
                    id,
                }));
            }
        }
        Ok(None)
    }

    /// `TAGM::FBuildChildTag`: the tag of child `(chid, ctg)` of a product tag.
    /// A [`SID_USE_CRF`] parent is an error; use [`child_tag_in`](Self::child_tag_in).
    pub fn child_tag(&self, parent: &Tag, chid: u32, ctg: ChunkTag) -> Result<Option<Tag>> {
        self.child_tag_with(parent, chid, ctg, None)
    }

    /// `TAGM::FBuildChildTag` with the referencing file: the child of a [`SID_USE_CRF`]
    /// parent is looked up in `crf` and is itself a sid-0 tag (resolve it with the same
    /// `crf`); the child of a product tag keeps the parent's sid.
    pub fn child_tag_in(
        &self,
        parent: &Tag,
        chid: u32,
        ctg: ChunkTag,
        crf: &Crf,
    ) -> Result<Option<Tag>> {
        self.child_tag_with(parent, chid, ctg, Some(crf))
    }

    fn child_tag_with(
        &self,
        parent: &Tag,
        chid: u32,
        ctg: ChunkTag,
        crf: Option<&Crf>,
    ) -> Result<Option<Tag>> {
        Ok(self
            .resolve_child_with(parent, chid, ctg, crf)?
            .map(|r| Tag::new(parent.sid, r.id.tag, r.id.number)))
    }

    /// The child `(chid, ctg)` of `parent`, found in the file that holds the parent (so
    /// it never lands in another file that happens to hold the same `(ctg, cno)`).
    pub fn resolve_child_with(
        &self,
        parent: &Tag,
        chid: u32,
        ctg: ChunkTag,
        crf: Option<&Crf>,
    ) -> Result<Option<ChunkRef>> {
        let Some(r) = self.resolve_with(parent, crf)? else {
            return Ok(None);
        };
        Ok(r.file
            .child_by_chid(r.id, mm_core::ChildId(chid), ctg)
            .map(|c| ChunkRef {
                sid: r.sid,
                file_name: r.file_name.clone(),
                file: r.file.clone(),
                id: c.id,
            }))
    }

    fn index(&self) -> &Index {
        self.index.get_or_init(|| {
            let mut ix = Index::default();
            for p in &self.products {
                for (fname, f) in p.files_of(FileKind::Content) {
                    let f = match f {
                        Ok(f) => f,
                        Err(e) => {
                            ix.errors.push(e.to_string());
                            continue;
                        }
                    };
                    index_file(&mut ix.entries, p.sid, &fname, &f);
                }
            }
            ix
        })
    }

    /// Every indexed item (templates, backgrounds, sounds, materials, fonts)
    /// across all products.
    pub fn entries(&self) -> &[Entry] {
        &self.index().entries
    }

    /// Files that failed to open while indexing.
    pub fn index_errors(&self) -> &[String] {
        &self.index().errors
    }

    /// Items of one kind.
    pub fn entries_of(&self, kind: EntryKind) -> impl Iterator<Item = &Entry> {
        self.entries().iter().filter(move |e| e.kind == kind)
    }

    /// Templates (actors, props and 3-D text).
    pub fn templates(&self) -> impl Iterator<Item = &Entry> {
        self.entries()
            .iter()
            .filter(|e| matches!(e.kind, EntryKind::Actor | EntryKind::Prop | EntryKind::Text))
    }

    /// Find items by case-insensitive name, optionally restricted to kinds.
    pub fn find_by_name(&self, name: &str, kinds: &[EntryKind]) -> Vec<&Entry> {
        self.entries()
            .iter()
            .filter(|e| {
                (kinds.is_empty() || kinds.contains(&e.kind)) && e.name.eq_ignore_ascii_case(name)
            })
            .collect()
    }

    /// Find an actor or prop template by name (case-insensitive), or by
    /// chunk number written as decimal or `0x` hex.
    pub fn find_template(&self, name_or_cno: &str) -> Option<&Entry> {
        let kinds = [EntryKind::Actor, EntryKind::Prop, EntryKind::Text];
        if let Some(e) = self.find_by_name(name_or_cno, &kinds).first().copied() {
            return Some(e);
        }
        let cno: ChunkNumber = name_or_cno.parse().ok()?;
        self.templates().find(|e| e.tag.cno == cno)
    }

    /// Find an item by kind and chunk number (first product first).
    pub fn find_by_cno(&self, kind: EntryKind, cno: impl Into<ChunkNumber>) -> Option<&Entry> {
        let cno = cno.into();
        self.entries_of(kind).find(|e| e.tag.cno == cno)
    }

    /// Open the content file holding an entry.
    pub fn open_entry(&self, e: &Entry) -> Result<ChunkRef> {
        let file = self.file(e.tag.sid, &e.file_name)?;
        Ok(ChunkRef {
            sid: e.tag.sid,
            file_name: e.file_name.clone(),
            file,
            id: ChunkId::new(e.tag.ctg, e.tag.cno),
        })
    }

    fn thumbs(&self) -> &(Vec<Thumbnail>, Vec<String>) {
        self.thumbs.get_or_init(|| {
            let mut out = Vec::new();
            let mut errors = Vec::new();
            for p in &self.products {
                for (fname, f) in p.files_of(FileKind::Thumbnails) {
                    match f {
                        Ok(f) => thumbs::index_file(&mut out, &mut errors, p.sid, &fname, &f),
                        Err(e) => errors.push(e.to_string()),
                    }
                }
            }
            (out, errors)
        })
    }

    /// Every browser thumbnail entry in the `*.3th` files.
    pub fn thumbnails(&self) -> &[Thumbnail] {
        &self.thumbs().0
    }

    /// Problems found while indexing thumbnails.
    pub fn thumbnail_errors(&self) -> &[String] {
        &self.thumbs().1
    }

    /// Thumbnails that show content `tag`.
    pub fn thumbnails_for(&self, tag: &Tag) -> impl Iterator<Item = &Thumbnail> {
        let t = *tag;
        self.thumbnails()
            .iter()
            .filter(move |th| th.content_tag() == Some(t))
    }

    /// Resolve the content a thumbnail shows (for camera thumbnails, the
    /// `CAM ` child of the parent background).
    pub fn resolve_thumbnail(&self, th: &Thumbnail) -> Result<Option<ChunkRef>> {
        if let Some(t) = th.content_tag() {
            return self.resolve(&t);
        }
        if let (Some(parent), Tfc::Child { ctg, chid }) = (th.parent_content, th.tfc) {
            return self.resolve_child_with(&parent, chid, ctg, None);
        }
        Ok(None)
    }
}

fn index_file(out: &mut Vec<Entry>, sid: i32, fname: &str, f: &ChunkyFile) {
    let name_of = |c: &Chunk| c.name.clone().unwrap_or_default();
    for c in f.chunks() {
        let t = c.id.tag;
        let kind = if t == tags::TMPL {
            let tdt = c.kids.iter().any(|k| k.id.tag == tags::TDT);
            let flags = f
                .data(c)
                .ok()
                .and_then(|d| {
                    let o = mm_core::ByteOrder::from_bo_bytes(d.get(0..2)?.try_into().ok()?)?;
                    Some(o.u32(d.get(12..16)?.try_into().ok()?))
                })
                .unwrap_or(0);
            if tdt || flags & 2 != 0 {
                EntryKind::Text
            } else if flags & 4 != 0 {
                EntryKind::Prop
            } else {
                EntryKind::Actor
            }
        } else if t == tags::BKGD {
            EntryKind::Background
        } else if t == tags::MSND {
            EntryKind::Sound
        } else if t == tags::TDF {
            EntryKind::Font
        } else if t == tags::MTRL && c.ref_count == 0 {
            EntryKind::Material
        } else {
            continue;
        };
        out.push(Entry {
            kind,
            tag: Tag::new(sid, t, c.id.number),
            file_name: fname.to_string(),
            name: name_of(c),
        });
    }
}

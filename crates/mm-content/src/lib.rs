//! The 3D Movie Maker content library.
//!
//! A [`Library`] holds one or more *products* (sources): 3D Movie Maker
//! itself (`sid` 2, directory `3D Movie Maker` / `3DMOVIE`) and any add-on
//! product installed next to it under `Microsoft Kids`. Each product is a
//! [`ContentSource`] — a directory on disk ([`DirSource`], not on wasm) or
//! files in memory ([`MemorySource`]).
//!
//! Files are opened lazily and cached. Lookups by file name are
//! case-insensitive. Like the original tag manager (`TAGM`,
//! `SRC/ENGINE/TAGMAN.CPP`), a [`Tag`] `{sid, ctg, cno}` is resolved by
//! searching all `*.3cn` content files of the product with that `sid` for
//! the chunk `(ctg, cno)`; the first file containing it wins. Thumbnail
//! files (`*.3th`) are indexed the way the studio browsers do
//! (`BCL::_FAddGokdToThd`, `SRC/STUDIO/BROWSER.CPP`): every thumbnail chunk
//! carries a `TFC` naming the content it shows.
//!
//! See `docs/formats/content-library.md`.

#![forbid(unsafe_code)]

mod source;
mod thumbs;

use std::sync::{Arc, OnceLock};

use mm_chunky::{Chunk, ChunkId, ChunkyFile};
use mm_core::{ChunkNumber, ChunkTag, Error, Result};

pub use source::{ContentSource, MemorySource};
#[cfg(not(target_arch = "wasm32"))]
pub use source::{DirSource, find_product_dirs};
pub use thumbs::{Tfc, Thumbnail, parse_tfc};

/// `ksidUseCrf`: the chunk is in the referencing file, not a product.
pub const SID_USE_CRF: i32 = 0;
/// `ksidInvalid`.
pub const SID_INVALID: i32 = -1;
/// The sid 3D Movie Maker registers for itself (`SETUP.STF`:
/// `...\Products,2,3D Movie Maker/3DMovie`).
pub const SID_3DMM: i32 = 2;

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

/// A cross-file chunk reference (`TAG` without the run-time `pcrf`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Tag {
    /// Product id; [`SID_USE_CRF`] means "the referencing file".
    pub sid: i32,
    /// Chunk tag.
    pub ctg: ChunkTag,
    /// Chunk number.
    pub cno: ChunkNumber,
}

impl Tag {
    /// A tag.
    pub fn new(sid: i32, ctg: ChunkTag, cno: impl Into<ChunkNumber>) -> Self {
        Tag {
            sid,
            ctg,
            cno: cno.into(),
        }
    }
}

struct FileSlot {
    name: String,
    kind: FileKind,
    cell: OnceLock<std::result::Result<Arc<ChunkyFile>, String>>,
}

/// One product (content source).
pub struct Product {
    /// Source id used in tags.
    pub sid: i32,
    /// Product name (e.g. `3D Movie Maker`).
    pub name: String,
    source: Box<dyn ContentSource>,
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
                self.source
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

/// A resolved chunk: the file holding it and its id.
#[derive(Debug, Clone)]
pub struct ChunkRef {
    /// The product's sid.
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

#[derive(Debug, Default)]
struct Index {
    entries: Vec<Entry>,
    errors: Vec<String>,
}

/// The content library.
#[derive(Debug, Default)]
pub struct Library {
    products: Vec<Product>,
    index: OnceLock<Index>,
    thumbs: OnceLock<(Vec<Thumbnail>, Vec<String>)>,
}

impl Library {
    /// An empty library.
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a product. Fails if the sid is already used or listing fails.
    pub fn add_product(
        &mut self,
        sid: i32,
        name: impl Into<String>,
        source: impl ContentSource + 'static,
    ) -> Result<&mut Self> {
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
                cell: OnceLock::new(),
            })
            .collect();
        self.products.push(Product {
            sid,
            name: name.into(),
            source: Box::new(source),
            files,
        });
        self.index = OnceLock::new();
        self.thumbs = OnceLock::new();
        Ok(self)
    }

    /// Open a directory: a product directory, one containing `3D Movie
    /// Maker`/`3DMOVIE`, or a `Microsoft Kids` tree (see
    /// [`find_product_dirs`]). 3D Movie Maker gets sid 2, other products
    /// sids 3, 4, ...
    #[cfg(not(target_arch = "wasm32"))]
    pub fn open_dir(path: impl AsRef<std::path::Path>) -> Result<Self> {
        let mut lib = Library::new();
        for (i, (name, dir)) in find_product_dirs(path.as_ref())?.into_iter().enumerate() {
            let sid = SID_3DMM + i32::try_from(i).unwrap_or(i32::MAX - SID_3DMM);
            lib.add_product(sid, name, DirSource::new(dir))?;
        }
        Ok(lib)
    }

    /// [`open_dir`](Self::open_dir) on `$MM_CONTENT_DIR`.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn from_env() -> Result<Self> {
        let dir = std::env::var_os("MM_CONTENT_DIR")
            .ok_or_else(|| Error::not_found("MM_CONTENT_DIR is not set"))?;
        Self::open_dir(dir)
    }

    /// The products, in the order added.
    pub fn products(&self) -> &[Product] {
        &self.products
    }

    /// A product by sid.
    pub fn product(&self, sid: i32) -> Option<&Product> {
        self.products.iter().find(|p| p.sid == sid)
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

    /// Resolve a tag the way `TAGM::PbacoFetch` does: search the content
    /// files of product `tag.sid` (in name order) for `(ctg, cno)`.
    /// [`SID_USE_CRF`] tags cannot be resolved without the referencing file;
    /// they are looked up in every product as a convenience.
    pub fn resolve(&self, tag: &Tag) -> Result<Option<ChunkRef>> {
        let id = ChunkId::new(tag.ctg, tag.cno);
        let products: Vec<&Product> = if tag.sid == SID_USE_CRF {
            self.products.iter().collect()
        } else {
            self.product(tag.sid).into_iter().collect()
        };
        for p in products {
            for s in p.files.iter().filter(|s| s.kind == FileKind::Content) {
                // Like the indexer, skip files that fail to open.
                let Ok(f) = p.open_slot(s) else {
                    continue;
                };
                if f.get_id(id).is_some() {
                    return Ok(Some(ChunkRef {
                        sid: p.sid,
                        file_name: s.name.clone(),
                        file: f,
                        id,
                    }));
                }
            }
        }
        Ok(None)
    }

    /// `TAGM::FBuildChildTag`: the tag of child `(chid, ctg)` of `parent`.
    pub fn child_tag(&self, parent: &Tag, chid: u32, ctg: ChunkTag) -> Result<Option<Tag>> {
        let Some(r) = self.resolve(parent)? else {
            return Ok(None);
        };
        Ok(r.file
            .child_by_chid(r.id, mm_core::ChildId(chid), ctg)
            .map(|c| Tag::new(r.sid, c.id.tag, c.id.number)))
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
            let Some(child) = self.child_tag(&parent, chid, ctg)? else {
                return Ok(None);
            };
            return self.resolve(&child);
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

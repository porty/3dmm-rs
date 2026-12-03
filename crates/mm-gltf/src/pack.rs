//! Content packs: an add-on product directory holding imported templates.
//!
//! A retail add-on is a directory under `Microsoft Kids` named by its registered long or
//! short name (`TAGM::_FBuildFniHD`, `vptagm->FGetSid`) holding `.3cn` content files and
//! `.3th` browser files; 3D Movie Maker finds it through the registry value
//! `HKLM\Software\Microsoft\Microsoft Kids\3D Movie Maker\Products\<sid>` =
//! `"Long Name/Short"` (`APP::_FReadTitlesFromReg`, `kszProductsKey`). A pack is exactly
//! that directory:
//!
//! ```text
//! <dir>/            the product directory; its name is the short name
//!   <short>.3cn     TMPL chunks (with their GLPI, GLBS, GGCM, BMDL, CMTL, MTRL, TMAP, ACTN…)
//!   <short>.3th     a TMTH (actors) or PRTH (props) per template: TFC → GOKD → MBMP
//!   products.tsv    "<sid>\t<Long>/<Short>": the registration, for our library
//! ```
//!
//! The `.3th` entries are what `BCL::_FAddGokdToThd` collects for the browsers: a 12-byte
//! `TFC` `{bo, osk, ctg = TMPL, cno}` loner with a `GOKD` at chid 0 (the 52 bytes every
//! shipped thumbnail has) whose `MBMP` at chid `0x10000` is the 72×72 picture. The browser
//! fetches the `GOKD`s by number through one cache over every product's `.3th` files, and
//! a product's content files share one pool of numbers (so do add-ons copied into the
//! `3D Movie Maker` folder itself, as McZee's Cut installs them), so a pack's numbers must
//! not collide with anyone else's: every chunk of template `k` is numbered in the block
//! `0x4000_0000 | sid << 20 | k << 12` ([`template_block`]), far above the shipped numbers
//! (< 0x10000). The `TMPL`, `TMTH`/`PRTH`, `GOKD` and `MBMP` all have the block's first
//! number (the shipped `TMTH` has its template's number too).

use std::path::{Path, PathBuf};

use mm_chunky::{ChunkData, ChunkId, ChunkyDoc, ChunkyFile};
use mm_core::{ChunkNumber, ChunkTag, Error, Result};
use mm_image::{EncodeOptions, IndexedImage, Mbmp, Palette};
use mm_model::{ActorTemplate, NewTemplate, WriteOptions};

use crate::Kind;
use crate::render::{Shot, render_pose};

const TMPL: ChunkTag = ChunkTag::new(b"TMPL");
const TMTH: ChunkTag = ChunkTag::new(b"TMTH");
const PRTH: ChunkTag = ChunkTag::new(b"PRTH");
const GOKD: ChunkTag = ChunkTag::new(b"GOKD");
const MBMP: ChunkTag = ChunkTag::new(b"MBMP");
const BKGD: ChunkTag = ChunkTag::new(b"BKGD");
const BKTH: ChunkTag = ChunkTag::new(b"BKTH");
const CATH: ChunkTag = ChunkTag::new(b"CATH");
const CAM: ChunkTag = ChunkTag::new(b"CAM ");
const BDS: ChunkTag = ChunkTag::new(b"BDS ");
const GLLT: ChunkTag = ChunkTag::new(b"GLLT");
const GLCR: ChunkTag = ChunkTag::new(b"GLCR");

/// The `GOKD` of every shipped actor and prop thumbnail (`actor.3th`, `prop.3th`): a
/// browser frame with no own picture, cursor `0xC361`.
pub const THUMB_GOKD: [u8; 52] = [
    0x01, 0x00, 0x03, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x0a, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x61, 0xc3, 0x00, 0x00,
    0xff, 0xff, 0xff, 0xff,
];

/// Thumbnail size (every shipped actor and prop thumbnail).
pub const THUMB_SIZE: u32 = 72;

/// The `MBMP`'s chid under its `GOKD` (`kchidMbmp`-style state 1 `<< 16`).
const THUMB_CHID: u32 = 0x10000;

/// Kauai's creator tags: `CHMR` on the shipped content, as `tmpls.3cn` has.
const CREATOR: ChunkTag = ChunkTag::new(b"CHMR");

/// Largest pack sid (the numbering has 10 bits for it).
pub const MAX_SID: i32 = 1023;

/// Templates per pack.
pub const MAX_TEMPLATES: u32 = 256;

/// The first chunk number of a product's own numbering.
pub fn cno_base(sid: i32) -> u32 {
    0x4000_0000 | ((sid as u32 & 0x3FF) << 20)
}

/// The block of 4,096 numbers (per chunk tag) of template `k` of a pack.
pub fn template_block(sid: i32, k: u32) -> u32 {
    cno_base(sid) | ((k & 0xFF) << 12)
}

/// A sid for a new pack: 100–899 from the short name (pick your own with `--sid` when
/// two packs collide; the registry is what really assigns them).
pub fn default_sid(short: &str) -> i32 {
    let mut h: u32 = 2_166_136_261;
    for b in short.to_ascii_lowercase().bytes() {
        h = (h ^ u32::from(b)).wrapping_mul(16_777_619);
    }
    100 + (h % 800) as i32
}

/// One template in a pack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackEntry {
    pub cno: ChunkNumber,
    pub name: String,
    pub kind: Kind,
}

/// One background (room) in a pack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackBackground {
    pub cno: ChunkNumber,
    pub name: String,
    pub views: usize,
    /// The children retail asks for that it lacks (`BKGD::FAddTagsToTagl`: `BDS`, `GLLT`,
    /// `GLCR`, `CAM 0`); a movie using it does not open in retail. Rooms imported before
    /// every background got a `BDS` lack that one.
    pub missing: Vec<&'static str>,
}

/// An open content pack.
#[derive(Debug)]
pub struct Pack {
    dir: PathBuf,
    sid: i32,
    long: String,
    short: String,
    /// The file name stem of the `.3cn`/`.3th` (the registered short name, or the name
    /// the existing files have).
    stem: String,
    content: ChunkyDoc,
    thumbs: ChunkyDoc,
    /// Blocks used by the directory's other `.3cn`/`.3th` files (one product's files share
    /// a pool of numbers).
    foreign: std::collections::BTreeSet<u32>,
}

/// The block a chunk number is in.
fn block_of(n: u32) -> u32 {
    n & !0xFFF
}

/// The directory's file with this name and extension, matched case-insensitively.
fn find_file(dir: &Path, stem: &str, ext: &str) -> Option<PathBuf> {
    let want = format!("{stem}.{ext}");
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.is_file()
                && p.file_name()
                    .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(&want))
        })
}

/// The directory's files with an extension (case-insensitive).
fn files_with_ext(dir: &Path, ext: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .is_some_and(|x| x.to_string_lossy().eq_ignore_ascii_case(ext))
        })
        .collect();
    v.sort();
    v
}

/// A short name that works as a directory and file name everywhere 3DMM runs
/// (8.3-friendly is not required: the shipped products use long names too).
fn check_short(s: &str) -> Result<()> {
    if s.is_empty()
        || s.len() > 64
        || s.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        || s.trim() != s
        || s.starts_with('.')
    {
        return Err(Error::invalid(format!(
            "{s:?} cannot name a pack directory"
        )));
    }
    Ok(())
}

impl Pack {
    /// Open the pack in `dir`, or start a new one. The directory's name is the short
    /// name; `long` (default: the short name) and `sid` (default [`default_sid`]) only
    /// apply to a new pack.
    ///
    /// An existing pack keeps its registration (its `products.tsv`: the entry naming the
    /// directory, else its only entry, as the library reads it): its templates are
    /// numbered from its sid, and movies bind it by its title. It also keeps its short
    /// name and files when its directory was renamed: the registered short name's
    /// `.3cn`/`.3th` are opened (else the directory name's, else the directory's only
    /// `.3cn`). Numbers used by the directory's other `.3cn`/`.3th` files are never
    /// handed out (a product's files share one pool of numbers). A `sid` or `long` that
    /// differs from it is refused, as is a `sid` other than the one the pack's templates
    /// are numbered from when it has no registration.
    pub fn open_or_create(
        dir: impl AsRef<Path>,
        long: Option<&str>,
        sid: Option<i32>,
    ) -> Result<Pack> {
        let dir = dir.as_ref().to_path_buf();
        let short = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .ok_or_else(|| Error::invalid(format!("{}: not a directory name", dir.display())))?;
        check_short(&short)?;
        // The registration first: it names the files.
        let tsv = dir.join("products.tsv");
        let mut registered: Option<mm_content::Source> = None;
        if tsv.is_file() {
            let text = std::fs::read_to_string(&tsv)
                .map_err(|e| Error::invalid(format!("{}: {e}", tsv.display())))?;
            let table = mm_content::SourceTable::parse_tsv(&text)?;
            let mut it = table.iter();
            registered = table
                .iter()
                .find(|s| s.matches_dir(&short))
                .or_else(|| match (it.next(), it.next()) {
                    (Some(only), None) => Some(only),
                    _ => None,
                })
                .cloned();
        }
        // A renamed pack directory keeps its registered short name, and its files keep
        // theirs: open the files that exist (the registered name's, else the directory's,
        // else the directory's only .3cn), so nothing is forked or renumbered.
        let short = match &registered {
            Some(r) if check_short(&r.short).is_ok() => r.short.clone(),
            _ => short,
        };
        let dir_name = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let cns = files_with_ext(&dir, "3cn");
        let content_file = find_file(&dir, &short, "3cn")
            .or_else(|| find_file(&dir, &dir_name, "3cn"))
            .or_else(|| (cns.len() == 1).then(|| cns[0].clone()));
        let stem = content_file
            .as_ref()
            .and_then(|p| p.file_stem())
            .map_or_else(|| short.clone(), |s| s.to_string_lossy().into_owned());
        let thumbs_file = find_file(&dir, &stem, "3th");
        let mut pack = Pack {
            sid: sid.unwrap_or_else(|| default_sid(&short)),
            long: long.unwrap_or(&short).to_string(),
            short,
            stem,
            content: ChunkyDoc::new(CREATOR),
            thumbs: ChunkyDoc::new(CREATOR),
            foreign: Default::default(),
            dir,
        };
        if let Some(cp) = &content_file {
            pack.content = ChunkyDoc::open(cp)?;
        }
        if let Some(tp) = &thumbs_file {
            pack.thumbs = ChunkyDoc::open(tp)?;
        }
        // Every other content and browser file of the directory: its numbers are taken.
        for p in files_with_ext(&pack.dir, "3cn")
            .into_iter()
            .chain(files_with_ext(&pack.dir, "3th"))
        {
            if Some(&p) == content_file.as_ref() || Some(&p) == thumbs_file.as_ref() {
                continue;
            }
            let f = ChunkyFile::open(&p)?;
            pack.foreign
                .extend(f.chunks().iter().map(|c| block_of(c.id.number.0)));
        }
        let refuse = |what: &str| {
            Error::invalid(format!(
                "{}: an existing pack keeps its {what} (its templates are numbered from its sid, and movies bind it by its title); import into a new pack directory instead",
                pack.dir.display()
            ))
        };
        if let Some(r) = &registered {
            if sid.is_some_and(|s| s != r.sid) {
                return Err(refuse(&format!("sid {}", r.sid)));
            }
            if long.is_some_and(|l| l != r.long) {
                return Err(refuse(&format!("long name {:?}", r.long)));
            }
            pack.sid = r.sid;
            pack.long = r.long.clone();
        } else if let Some(&first) = pack.used_blocks().first() {
            // No registration: the templates' numbers say which sid they were made with.
            let numbered = ((first >> 20) & 0x3FF) as i32;
            if sid.is_some_and(|s| s != numbered) {
                return Err(refuse(&format!("sid {numbered}")));
            }
            pack.sid = numbered;
        }
        if !(1..=MAX_SID).contains(&pack.sid) {
            return Err(Error::invalid(format!(
                "a pack's sid must be in 1..={MAX_SID}"
            )));
        }
        if pack.long.contains('/') || pack.long.trim().is_empty() {
            return Err(Error::invalid(
                "a pack's long name must be non-empty and have no '/'",
            ));
        }
        Ok(pack)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn sid(&self) -> i32 {
        self.sid
    }

    /// `Long/Short`, the registry value.
    pub fn title(&self) -> String {
        format!("{}/{}", self.long, self.short)
    }

    pub fn content_path(&self) -> PathBuf {
        find_file(&self.dir, &self.stem, "3cn")
            .unwrap_or_else(|| self.dir.join(format!("{}.3cn", self.stem)))
    }

    pub fn thumbs_path(&self) -> PathBuf {
        find_file(&self.dir, &self.stem, "3th")
            .unwrap_or_else(|| self.dir.join(format!("{}.3th", self.stem)))
    }

    /// The templates, by number.
    pub fn entries(&self) -> Vec<PackEntry> {
        let mut out: Vec<PackEntry> = self
            .content
            .chunks_with_tag(TMPL)
            .map(|(id, c)| {
                let kind = match self.content.data(id).ok().and_then(|d| {
                    d.get(12..16)
                        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                }) {
                    Some(f) if f & mm_model::tmpl::FTMPL_PROP != 0 => Kind::Prop,
                    _ => Kind::Actor,
                };
                PackEntry {
                    cno: id.number,
                    name: c.name().unwrap_or_default().to_string(),
                    kind,
                }
            })
            .collect();
        out.sort_by_key(|e| e.cno.0);
        out
    }

    /// The backgrounds (rooms), by number.
    pub fn backgrounds(&self) -> Vec<PackBackground> {
        let file = |id: ChunkId| -> usize {
            let Some(c) = self.content.get(id) else {
                return 0;
            };
            let mut n = 0u32;
            while c.kids.iter().any(|k| k.id.tag == CAM && k.chid.0 == n) {
                n += 1;
            }
            n as usize
        };
        let mut out: Vec<PackBackground> = self
            .content
            .chunks_with_tag(BKGD)
            .map(|(id, c)| PackBackground {
                cno: id.number,
                name: c.name().unwrap_or_default().to_string(),
                views: file(id),
                missing: [(BDS, "BDS"), (GLLT, "GLLT"), (GLCR, "GLCR"), (CAM, "CAM 0")]
                    .into_iter()
                    .filter(|(t, _)| !c.kids.iter().any(|k| k.id.tag == *t && k.chid.0 == 0))
                    .map(|(_, n)| n)
                    .collect(),
            })
            .collect();
        out.sort_by_key(|e| e.cno.0);
        out
    }

    /// The first numbers of the blocks in use (templates and backgrounds share them).
    fn used_blocks(&self) -> Vec<u32> {
        let mut v: Vec<u32> = self
            .entries()
            .iter()
            .map(|e| e.cno.0)
            .chain(self.backgrounds().iter().map(|b| b.cno.0))
            .collect();
        v.sort_unstable();
        v
    }

    /// A free block's first number: no chunk of the pack's files, nor of the directory's
    /// other content and browser files, is numbered in it.
    fn free_block(&self) -> Result<ChunkNumber> {
        let mut used: std::collections::BTreeSet<u32> = self.foreign.clone();
        used.extend(self.used_blocks().into_iter().map(block_of));
        for doc in [&self.content, &self.thumbs] {
            used.extend(doc.ids().map(|id| block_of(id.number.0)));
        }
        let k = (0..MAX_TEMPLATES)
            .find(|&k| !used.contains(&template_block(self.sid, k)))
            .ok_or_else(|| {
                Error::too_large(format!(
                    "a pack holds at most {MAX_TEMPLATES} templates and backgrounds"
                ))
            })?;
        Ok(ChunkNumber(template_block(self.sid, k)))
    }

    /// Add a background (an imported room), replacing one with the same name
    /// (case-insensitively; it keeps its number, so movies that use it see the new one).
    /// Its chunks are numbered in a block of their own, like a template's; its browser
    /// entries are a `BKTH` with a `CATH` per view, as `bkgds.3th` has them.
    pub fn add_background(&mut self, room: &crate::room::ImportedRoom) -> Result<ChunkNumber> {
        let b = &room.background;
        if room.thumbnails.len() != b.views.len() {
            return Err(Error::invalid("a thumbnail per view is needed"));
        }
        if b.views.len() > 0x1000 {
            return Err(Error::too_large("more than 4096 views"));
        }
        let old = self
            .backgrounds()
            .into_iter()
            .find(|e| e.name.eq_ignore_ascii_case(&b.name));
        let cno = match &old {
            Some(e) => e.cno,
            None => self.free_block()?,
        };
        if let Some(e) = &old {
            self.remove_background_cno(e.cno)?;
        }
        let id = b.write(
            &mut self.content,
            cno,
            mm_bkgd::WriteOptions { compress: true },
        )?;
        renumber(&mut self.content, id, cno.0)?;
        self.write_background_thumbs(cno, &room.thumbnails)?;
        Ok(cno)
    }

    /// Remove a background by name. Returns whether it was there.
    pub fn remove_background(&mut self, name: &str) -> Result<bool> {
        match self
            .backgrounds()
            .into_iter()
            .find(|e| e.name.eq_ignore_ascii_case(name))
        {
            Some(e) => {
                self.remove_background_cno(e.cno)?;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    fn remove_background_cno(&mut self, cno: ChunkNumber) -> Result<()> {
        self.content.delete(ChunkId::new(BKGD, cno))?;
        let th = ChunkId::new(BKTH, cno);
        if self.thumbs.contains(th) {
            self.thumbs.delete(th)?;
        }
        Ok(())
    }

    /// `BKTH cno` (TFC → the `BKGD`) with, per view `i`, `CATH cno+i` (TFC → `CAM` chid
    /// `i`) → `GOKD cno+i` → `MBMP cno+i` (the 128 × 72 picture). The `BKTH`'s own `GOKD`
    /// (chid 0) is the first view's, as in `bkgds.3th`.
    fn write_background_thumbs(&mut self, cno: ChunkNumber, thumbs: &[IndexedImage]) -> Result<()> {
        let tfc = |ctg: ChunkTag, n: u32| {
            let mut v = Vec::with_capacity(12);
            v.extend_from_slice(&1u16.to_le_bytes());
            v.extend_from_slice(&0x0303u16.to_le_bytes());
            v.extend_from_slice(&ctg.0.to_le_bytes());
            v.extend_from_slice(&n.to_le_bytes());
            v
        };
        let bkth = ChunkId::new(BKTH, cno);
        self.thumbs.insert(bkth, ChunkData::Raw(tfc(BKGD, cno.0)))?;
        self.thumbs.set_loner(bkth, true)?;
        for (i, img) in thumbs.iter().enumerate() {
            let n = ChunkNumber(cno.0 + i as u32);
            let cath = ChunkId::new(CATH, n);
            let gokd = ChunkId::new(GOKD, n);
            let mbmp = ChunkId::new(MBMP, n);
            for id in [cath, gokd, mbmp] {
                if self.thumbs.contains(id) {
                    return Err(Error::invalid(format!("{id} is taken in the thumbnails")));
                }
            }
            self.thumbs
                .insert(cath, ChunkData::Raw(tfc(CAM, i as u32)))?;
            self.thumbs.adopt_child(bkth, cath, i as u32)?;
            self.thumbs
                .insert(gokd, ChunkData::Raw(THUMB_GOKD.to_vec()))?;
            self.thumbs.adopt_child(cath, gokd, 0)?;
            if i == 0 {
                self.thumbs.adopt_child(bkth, gokd, 0)?;
            }
            let pic = Mbmp::from_image(
                img,
                EncodeOptions {
                    order: mm_core::ByteOrder::Little,
                    ..EncodeOptions::default()
                },
            )?;
            self.thumbs.insert(
                mbmp,
                ChunkData::Compress(pic.to_bytes(), mm_chunky::codec::Format::Kcd2),
            )?;
            self.thumbs.adopt_child(gokd, mbmp, THUMB_CHID)?;
        }
        Ok(())
    }

    /// Add a template, replacing one with the same name (case-insensitively; it keeps its
    /// number, so movies that use it see the new one). Renders its thumbnail.
    pub fn add(&mut self, t: &NewTemplate, kind: Kind) -> Result<ChunkNumber> {
        let old = self
            .entries()
            .into_iter()
            .find(|e| e.name.eq_ignore_ascii_case(&t.name));
        let cno = match &old {
            Some(e) => e.cno,
            None => self.free_block()?,
        };
        if let Some(e) = &old {
            self.remove_cno(e.cno)?;
        }
        let tmpl = t.write(&mut self.content, cno, WriteOptions { compress: true })?;
        renumber(&mut self.content, tmpl, cno.0)?;
        let thumb = self.thumbnail(cno)?;
        self.write_thumb(cno, kind, &thumb)?;
        Ok(cno)
    }

    /// Remove a template by name. Returns whether it was there.
    pub fn remove(&mut self, name: &str) -> Result<bool> {
        match self
            .entries()
            .into_iter()
            .find(|e| e.name.eq_ignore_ascii_case(name))
        {
            Some(e) => {
                self.remove_cno(e.cno)?;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    fn remove_cno(&mut self, cno: ChunkNumber) -> Result<()> {
        self.content.delete(ChunkId::new(TMPL, cno))?;
        for tag in [TMTH, PRTH] {
            let id = ChunkId::new(tag, cno);
            if self.thumbs.contains(id) {
                self.thumbs.delete(id)?;
            }
        }
        Ok(())
    }

    /// The template's 72×72 thumbnail: its first action's first cel, three-quarter view,
    /// on a light backdrop.
    fn thumbnail(&self, cno: ChunkNumber) -> Result<IndexedImage> {
        // Render from a file holding just this template.
        let mut one = ChunkyDoc::new(CREATOR);
        let src = ChunkId::new(TMPL, cno);
        copy_tree(&self.content, &mut one, src)?;
        let file = ChunkyFile::from_bytes(one.to_bytes()?)?;
        let t = ActorTemplate::load(&file, cno)?;
        let target = render_pose(&file, &t, &Shot::default(), THUMB_SIZE, THUMB_SIZE, None)?;
        let px = target
            .indices()
            .ok_or_else(|| Error::invalid("indexed render expected"))?;
        let palette = Palette::studio();
        let bg = crate::quant::Quantizer::new(&palette).nearest([214, 222, 232]);
        let pixels = px.iter().map(|&i| if i == 0 { bg } else { i }).collect();
        IndexedImage::from_pixels(THUMB_SIZE, THUMB_SIZE, pixels)
    }

    fn write_thumb(&mut self, cno: ChunkNumber, kind: Kind, img: &IndexedImage) -> Result<()> {
        let tag = match kind {
            Kind::Actor => TMTH,
            Kind::Prop => PRTH,
        };
        let mut tfc = Vec::with_capacity(12);
        tfc.extend_from_slice(&1u16.to_le_bytes());
        tfc.extend_from_slice(&0x0303u16.to_le_bytes());
        tfc.extend_from_slice(&TMPL.0.to_le_bytes());
        tfc.extend_from_slice(&cno.0.to_le_bytes());
        let th = ChunkId::new(tag, cno);
        self.thumbs.insert(th, ChunkData::Raw(tfc))?;
        self.thumbs.set_loner(th, true)?;
        let gokd = ChunkId::new(GOKD, cno);
        if self.thumbs.contains(gokd) {
            self.thumbs.delete(gokd)?;
        }
        self.thumbs
            .insert(gokd, ChunkData::Raw(THUMB_GOKD.to_vec()))?;
        self.thumbs.adopt_child(th, gokd, 0)?;
        let mbmp = Mbmp::from_image(
            img,
            EncodeOptions {
                order: mm_core::ByteOrder::Little,
                ..EncodeOptions::default()
            },
        )?;
        let mid = ChunkId::new(MBMP, cno);
        self.thumbs.insert(
            mid,
            ChunkData::Compress(mbmp.to_bytes(), mm_chunky::codec::Format::Kcd2),
        )?;
        self.thumbs.adopt_child(gokd, mid, THUMB_CHID)?;
        Ok(())
    }

    /// Write the `.3cn`, `.3th` and `products.tsv` (each atomically).
    pub fn save(&self) -> Result<()> {
        std::fs::create_dir_all(&self.dir)
            .map_err(|e| Error::invalid(format!("{}: {e}", self.dir.display())))?;
        mm_chunky::save_atomic(&self.content_path(), &self.content.to_bytes()?)?;
        mm_chunky::save_atomic(&self.thumbs_path(), &self.thumbs.to_bytes()?)?;
        let tsv = format!(
            "# 3D Movie Maker product registration (see docs/import.md): sid<TAB>Long name/Short name\n{}\t{}\n",
            self.sid,
            self.title()
        );
        mm_chunky::save_atomic(&self.dir.join("products.tsv"), tsv.as_bytes())?;
        Ok(())
    }

    /// A `.reg` file registering the pack with retail 3D Movie Maker (copy the directory
    /// into `Microsoft Kids` next to `3D Movie Maker` first).
    pub fn reg_snippet(&self) -> String {
        reg_snippet(self.sid, &self.title())
    }
}

/// [`Pack::reg_snippet`] for any registration.
pub fn reg_snippet(sid: i32, title: &str) -> String {
    let esc = title.replace('\\', "\\\\").replace('"', "\\\"");
    format!(
        "Windows Registry Editor Version 5.00\r\n\r\n\
         ; 3D Movie Maker add-on product (on 64-bit Windows the 32-bit program reads\r\n\
         ; HKEY_LOCAL_MACHINE\\SOFTWARE\\WOW6432Node\\Microsoft\\..., which this also writes).\r\n\
         [HKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Microsoft Kids\\3D Movie Maker\\Products]\r\n\
         \"{sid}\"=\"{esc}\"\r\n\r\n\
         [HKEY_LOCAL_MACHINE\\SOFTWARE\\WOW6432Node\\Microsoft\\Microsoft Kids\\3D Movie Maker\\Products]\r\n\
         \"{sid}\"=\"{esc}\"\r\n"
    )
}

/// Number every chunk below `root` in the block starting at `block` (per tag, in order).
fn renumber(doc: &mut ChunkyDoc, root: ChunkId, block: u32) -> Result<()> {
    let mut seen = vec![root];
    let mut i = 0;
    while i < seen.len() {
        let kids: Vec<ChunkId> = doc
            .get(seen[i])
            .map(|c| c.kids.iter().map(|k| k.id).collect())
            .unwrap_or_default();
        for k in kids {
            if !seen.contains(&k) {
                seen.push(k);
            }
        }
        i += 1;
    }
    let mut next: std::collections::HashMap<ChunkTag, u32> = std::collections::HashMap::new();
    for id in seen.into_iter().skip(1) {
        let n = next.entry(id.tag).or_insert(block);
        while doc.contains(ChunkId::new(id.tag, ChunkNumber(*n)))
            && ChunkId::new(id.tag, ChunkNumber(*n)) != id
        {
            *n += 1;
        }
        if *n >= block + 0x1000 {
            return Err(Error::too_large(format!(
                "a template with more than 4096 {} chunks",
                id.tag
            )));
        }
        doc.move_chunk(id, ChunkId::new(id.tag, ChunkNumber(*n)))?;
        *n += 1;
    }
    Ok(())
}

/// Copy a chunk and everything below it into another document (same numbers).
fn copy_tree(from: &ChunkyDoc, to: &mut ChunkyDoc, id: ChunkId) -> Result<()> {
    let mut stack = vec![id];
    let mut links = Vec::new();
    while let Some(id) = stack.pop() {
        if to.contains(id) {
            continue;
        }
        let c = from
            .get(id)
            .ok_or_else(|| Error::not_found(format!("{id}")))?;
        to.insert(id, ChunkData::Raw(from.data(id)?.into_owned()))?;
        if let Some(n) = c.name() {
            to.set_name(id, n)?;
        }
        for k in &c.kids {
            links.push((id, k.id, k.chid));
            stack.push(k.id);
        }
    }
    for (p, c, chid) in links {
        to.adopt_child(p, c, chid.0)?;
    }
    Ok(())
}

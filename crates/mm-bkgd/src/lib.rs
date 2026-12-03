//! 3D Movie Maker backgrounds (`SRC/ENGINE/BKGD.CPP`, `INC/BKGD.H`).
//!
//! A background is a `BKGD` chunk with children (see `docs/formats/backgrounds.md`):
//!
//! ```text
//! BKGD ─┬─ BDS  (chid 0)  default sound
//!       ├─ GLLT (chid 0)  GL of LITE light specs (required)
//!       ├─ GLCR (chid 0)  palette entries for indices bIndexBase.. (optional)
//!       └─ CAM  (chid 0, 1, 2, … contiguous)  camera views
//!            ├─ MBMP (chid 0)  pre-rendered 8-bit picture
//!            └─ ZBMP (chid 0)  pre-rendered 16-bit Z buffer
//! ```
//!
//! [`Background::load`] reads the records and the palette; camera pictures are loaded on
//! demand with [`Background::view`].

#![forbid(unsafe_code)]

pub mod build;
pub mod records;

use mm_chunky::{ChunkId, ChunkyFile};
use mm_core::{ChildId, ChunkNumber, ChunkTag, Error, Result};
use mm_image::{ColorTable, GrayImage, IndexedImage, Mbmp, Palette, RgbaImage, Zbmp};

pub use build::{NewBackground, NewView, WriteOptions};
pub use records::{BkgdHeader, CameraRecord, DefaultSound, Light, LightKind, Tag};

/// Chunk tags used by backgrounds.
pub mod tags {
    use mm_core::ChunkTag;
    pub const BKGD: ChunkTag = ChunkTag::new(b"BKGD");
    pub const CAM: ChunkTag = ChunkTag::new(b"CAM ");
    pub const GLLT: ChunkTag = ChunkTag::new(b"GLLT");
    pub const GLCR: ChunkTag = ChunkTag::new(b"GLCR");
    pub const BDS: ChunkTag = ChunkTag::new(b"BDS ");
    pub const MBMP: ChunkTag = ChunkTag::new(b"MBMP");
    pub const ZBMP: ChunkTag = ChunkTag::new(b"ZBMP");
}

/// A summary row for listings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackgroundInfo {
    pub cno: ChunkNumber,
    pub name: String,
    pub cameras: usize,
}

/// Lists the `BKGD` chunks of a file (name and number of camera views).
pub fn list(file: &ChunkyFile) -> Vec<BackgroundInfo> {
    file.chunks_with_tag(tags::BKGD)
        .map(|c| BackgroundInfo {
            cno: c.id.number,
            name: c.name.clone().unwrap_or_default(),
            cameras: camera_ids(file, c.id).len(),
        })
        .collect()
}

/// `BKGD::_Ccam`: CAM children with chids 0, 1, 2, … (stops at the first gap).
fn camera_ids(file: &ChunkyFile, bkgd: ChunkId) -> Vec<ChunkId> {
    let mut out = Vec::new();
    while let Some(c) = file.child_by_chid(bkgd, ChildId(out.len() as u32), tags::CAM) {
        out.push(c.id);
    }
    out
}

fn child(file: &ChunkyFile, parent: ChunkId, tag: ChunkTag) -> Option<ChunkId> {
    file.child_by_chid(parent, ChildId(0), tag).map(|c| c.id)
}

/// One camera view of a background.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Camera {
    /// The `CAM` chunk.
    pub id: ChunkId,
    pub record: CameraRecord,
    /// The `MBMP` child (chid 0), if present.
    pub picture: Option<ChunkId>,
    /// The `ZBMP` child (chid 0), if present.
    pub depth: Option<ChunkId>,
}

/// A background with its lights, palette and camera views.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Background {
    pub id: ChunkId,
    /// The chunk name (`BKGD::GetName`), e.g. "MY-Street Background".
    pub name: String,
    pub header: BkgdHeader,
    /// The `GLCR` child: colours for indices `header.index_base..`.
    pub palette: Option<ColorTable>,
    /// The `GLLT` lights.
    pub lights: Vec<Light>,
    /// The `BDS` child.
    pub sound: Option<DefaultSound>,
    pub cameras: Vec<Camera>,
}

/// The pre-rendered picture and depth of one camera.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct View {
    pub picture: Mbmp,
    pub depth: Zbmp,
}

impl Background {
    /// What retail needs that this background lacks: `BKGD::FAddTagsToTagl` asks for the
    /// `BDS`, the `GLCR` and `CAM` 0 (the `GLLT` is checked on load), and a movie using
    /// a background without them does not open. Rooms imported before `mmbkgd` always
    /// wrote a `BDS` lack it.
    pub fn retail_missing(&self) -> Vec<&'static str> {
        let mut v = Vec::new();
        if self.sound.is_none() {
            v.push("BDS");
        }
        if self.palette.is_none() {
            v.push("GLCR");
        }
        if self.cameras.is_empty() {
            v.push("CAM 0");
        }
        v
    }

    /// Loads background `cno` (`BKGD::_FInit` plus each camera's `CAM` record).
    pub fn load(file: &ChunkyFile, cno: impl Into<ChunkNumber>) -> Result<Self> {
        let id = ChunkId::new(tags::BKGD, cno);
        let chunk = file
            .get_id(id)
            .ok_or_else(|| Error::not_found(format!("{id}")))?;
        let header = BkgdHeader::parse(&file.data(chunk)?)?;
        let ctx = |e: Error, what: &str| Error::invalid(format!("{id}: {what}: {e}"));
        let sound = child(file, id, tags::BDS)
            .map(|k| DefaultSound::parse(&file.data_of(k.tag, k.number)?))
            .transpose()
            .map_err(|e| ctx(e, "BDS"))?;
        let palette = child(file, id, tags::GLCR)
            .map(|k| ColorTable::parse(&file.data_of(k.tag, k.number)?))
            .transpose()
            .map_err(|e| ctx(e, "GLCR"))?;
        let gllt = child(file, id, tags::GLLT)
            .ok_or_else(|| Error::invalid(format!("{id}: no GLLT child")))?;
        let (_, _, lights) =
            Light::parse_gllt(&file.data_of(gllt.tag, gllt.number)?).map_err(|e| ctx(e, "GLLT"))?;
        let mut cameras = Vec::new();
        for cam in camera_ids(file, id) {
            let record = CameraRecord::parse(&file.data_of(cam.tag, cam.number)?)
                .map_err(|e| ctx(e, &format!("{cam}")))?;
            cameras.push(Camera {
                id: cam,
                record,
                picture: child(file, cam, tags::MBMP),
                depth: child(file, cam, tags::ZBMP),
            });
        }
        Ok(Background {
            id,
            name: chunk.name.clone().unwrap_or_default(),
            header,
            palette,
            lights,
            sound,
            cameras,
        })
    }

    /// Loads every background in a file, sorted by chunk number.
    pub fn load_all(file: &ChunkyFile) -> Result<Vec<Background>> {
        list(file)
            .into_iter()
            .map(|b| Background::load(file, b.cno))
            .collect()
    }

    /// The screen palette while this background is shown: `base` (normally
    /// [`Palette::studio`]) with the background's `GLCR` copied in at `bIndexBase`
    /// (`BKGD::FGetPalette` + `MVIE::DoTrans`).
    pub fn screen_palette(&self, base: &Palette) -> Palette {
        match &self.palette {
            Some(t) => base.with_overlay(self.header.index_base as usize, t),
            None => base.clone(),
        }
    }

    /// Loads camera `index`'s picture and depth buffer (`BKGD::FSetCamera`).
    pub fn view(&self, file: &ChunkyFile, index: usize) -> Result<View> {
        let cam = self
            .cameras
            .get(index)
            .ok_or_else(|| Error::not_found(format!("{}: camera {index}", self.id)))?;
        let pic = cam
            .picture
            .ok_or_else(|| Error::invalid(format!("{}: no MBMP", cam.id)))?;
        let dep = cam
            .depth
            .ok_or_else(|| Error::invalid(format!("{}: no ZBMP", cam.id)))?;
        let picture = Mbmp::parse(&file.data_of(pic.tag, pic.number)?)
            .map_err(|e| Error::invalid(format!("{pic}: {e}")))?;
        let depth = Zbmp::parse(&file.data_of(dep.tag, dep.number)?)
            .map_err(|e| Error::invalid(format!("{dep}: {e}")))?;
        Ok(View { picture, depth })
    }
}

impl View {
    /// Stage size: the depth buffer's size (544 × 306 for all shipped backgrounds), or the
    /// picture's if the depth buffer is empty.
    pub fn size(&self) -> (u32, u32) {
        if self.depth.width > 0 && self.depth.height > 0 {
            (self.depth.width as u32, self.depth.height as u32)
        } else {
            (self.picture.width(), self.picture.height())
        }
    }

    /// The picture as `BWLD::FSetBackground` draws it: top-left aligned
    /// (`GNV::DrawMbmp(pmbmp, 0, 0)`) on a stage-sized canvas. Uncovered pixels are
    /// transparent.
    pub fn indexed(&self) -> IndexedImage {
        let (w, h) = self.size();
        let mut canvas = IndexedImage::transparent(w, h).unwrap_or_default();
        let (rx, ry) = self.picture.reference_point();
        self.picture.draw(&mut canvas, rx, ry);
        canvas
    }

    /// The picture as opaque RGBA (uncovered pixels black).
    pub fn rgba(&self, palette: &Palette) -> RgbaImage {
        let img = self.indexed();
        let mut rgba = vec![0u8; img.len() * 4];
        for px in rgba.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        img.draw_over_rgba(palette, &mut rgba);
        RgbaImage {
            width: img.width,
            height: img.height,
            rgba,
        }
    }

    /// A greyscale depth visualisation (near = bright), stretched to the used range.
    pub fn depth_gray(&self) -> GrayImage {
        self.depth.to_gray(true)
    }
}

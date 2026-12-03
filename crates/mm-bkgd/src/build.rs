//! Writing backgrounds: the inverse of [`Background::load`](crate::Background::load).
//!
//! A [`NewBackground`] holds every record of a `BKGD` in decoded form (header, default
//! sound, lights, palette, and per camera view its `CAM` record, picture and depth
//! buffer) and [`NewBackground::write`] lays out the chunk graph `BKGD::_FInit` and
//! `BKGD::FSetCamera` read (see `docs/formats/backgrounds.md`):
//!
//! ```text
//! BKGD (loner, named)
//!  ├── BDS  chid 0          (always; its tag is invalid when there is no default sound)
//!  ├── GLLT chid 0
//!  ├── GLCR chid 0
//!  └── CAM  chid 0, 1, …    (contiguous: BKGD::_Ccam stops at the first gap)
//!       ├── MBMP chid 0
//!       └── ZBMP chid 0
//! ```
//!
//! `BKGD::_FInit` can do without the `BDS` and the `GLCR`, but `BKGD::FAddTagsToTagl` asks for
//! both when a movie is opened, and 3D Movie Maker then gives up on the movie without a message
//! (seen in retail 1.0, `docs/retail-testing.md`).
//!
//! [`NewBackground::from_background`] decodes a stored background into this form; the
//! shipped ones written back give the same bytes chunk by chunk (`tests/real_data.rs`).

use mm_chunky::codec::Format;
use mm_chunky::{ChunkData, ChunkId, ChunkyDoc, ChunkyFile};
use mm_core::{ByteOrder, ChunkNumber, Error, Result};
use mm_image::{ColorTable, Mbmp, Zbmp};
use mm_math::{Angle, Fixed, FixedMat34, FixedVec3};

use crate::records::{BkgdHeader, CameraRecord, DefaultSound, Light};
use crate::{Background, tags};

/// The padding bytes every shipped `BKGDF` carries (`bPad` 0x5C, `swPad` 0x77F8: stale
/// stack bytes of the tool that wrote them). Written for new backgrounds too, so they look
/// like the shipped ones byte for byte.
pub const SHIPPED_BKGD_PAD: (u8, u16) = (0x5C, 0x77F8);
/// `swPad` of every shipped `CAM` record.
pub const SHIPPED_CAM_PAD: u16 = 0x4E5F;
/// The colour every shipped `GLCR` gives palette index 12, where the studio palette
/// (`SOCPAL`) has (254, 255, 255); the shipped backgrounds agree with `SOCPAL` on the rest
/// of the shared range 10..=155 (`tests/real_data.rs`). A background's `GLCR` replaces the
/// screen palette, so actors drawn with index 12 show this grey in every shipped scene.
pub const SHIPPED_INDEX_12: [u8; 3] = [239, 239, 239];

/// The shared colours (indices 10..=155) as every shipped background's `GLCR` has them:
/// the studio palette with [`SHIPPED_INDEX_12`].
pub fn shipped_shared_colours() -> Vec<[u8; 3]> {
    let studio = mm_image::Palette::studio();
    (10u8..=155)
        .map(|i| {
            if i == 12 {
                SHIPPED_INDEX_12
            } else {
                studio.get(i)
            }
        })
        .collect()
}

/// The Windows osk (`kboCur`/`koskCur` of the shipped data).
pub const OSK_WIN: u16 = 0x0303;

/// One camera view to write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewView {
    /// The `CAM` record.
    pub camera: CameraRecord,
    /// The picture (`MBMP`, chid 0 of the `CAM`).
    pub picture: Mbmp,
    /// The depth buffer (`ZBMP`, chid 0 of the `CAM`).
    pub depth: Zbmp,
}

/// A whole background to write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewBackground {
    /// The chunk name (what the scene browser's tooltips and our tools show).
    pub name: String,
    pub header: BkgdHeader,
    pub sound: Option<DefaultSound>,
    /// The `GLLT` (written in the header's byte order, with `lights_osk`).
    pub lights: Vec<Light>,
    pub lights_osk: u16,
    /// The `GLCR`: colours for indices `header.index_base..`.
    pub palette: Option<ColorTable>,
    pub views: Vec<NewView>,
}

/// How [`NewBackground::write`] stores chunks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WriteOptions {
    /// KCD2-compress the pictures, depth buffers and lights, as the shipped
    /// `bkgds.3cn` stores them.
    pub compress: bool,
}

impl CameraRecord {
    /// A camera record from BRender's fields: `matrix` (camera to world, row 3 the
    /// position), the hither and yon planes, the full vertical field of view (radians)
    /// and the actor placement points (the first is `apos`, the rest `rgapos`). Fixed
    /// point values round to nearest, the angle to the nearest `br_angle`; the padding is
    /// the shipped [`SHIPPED_CAM_PAD`]. `None` if a value is out of range or there is no
    /// placement point.
    pub fn from_fields(
        matrix: [[f64; 3]; 4],
        hither: f64,
        yon: f64,
        fov: f64,
        places: &[[f64; 3]],
    ) -> Option<CameraRecord> {
        let fixed = |v: f64| {
            let r = (v * 65536.0).round();
            (r.is_finite() && r >= f64::from(i32::MIN) && r <= f64::from(i32::MAX))
                .then_some(Fixed(r as i32))
        };
        let vec3 = |p: &[f64; 3]| -> Option<FixedVec3> {
            Some(FixedVec3 {
                x: fixed(p[0])?,
                y: fixed(p[1])?,
                z: fixed(p[2])?,
            })
        };
        let mut m = FixedMat34::IDENTITY;
        for (r, row) in matrix.iter().enumerate() {
            for (c, &v) in row.iter().enumerate() {
                m.m[r][c] = fixed(v)?;
            }
        }
        let turn = fov / std::f64::consts::TAU * 65536.0;
        if !(turn.is_finite() && turn > 0.0 && turn.round() < 32768.0) {
            return None;
        }
        let (first, rest) = places.split_first()?;
        Some(CameraRecord {
            order: ByteOrder::Little,
            osk: OSK_WIN,
            hither: fixed(hither)?,
            yon: fixed(yon)?,
            fov: Angle(turn.round() as u16),
            pad: SHIPPED_CAM_PAD,
            place: vec3(first)?,
            matrix: m,
            extra_places: rest.iter().map(vec3).collect::<Option<_>>()?,
        })
    }
}

impl NewBackground {
    /// A background's records and views as stored (every camera's picture and depth
    /// buffer decoded).
    pub fn from_background(file: &ChunkyFile, b: &Background) -> Result<NewBackground> {
        let gllt = file
            .child_by_chid(b.id, mm_core::ChildId(0), tags::GLLT)
            .ok_or_else(|| Error::invalid(format!("{}: no GLLT", b.id)))?;
        let (_, lights_osk, _) = Light::parse_gllt(&file.data_of(gllt.id.tag, gllt.id.number)?)?;
        let mut views = Vec::with_capacity(b.cameras.len());
        for (i, c) in b.cameras.iter().enumerate() {
            let v = b.view(file, i)?;
            views.push(NewView {
                camera: c.record.clone(),
                picture: v.picture,
                depth: v.depth,
            });
        }
        Ok(NewBackground {
            name: b.name.clone(),
            header: b.header,
            sound: b.sound,
            lights: b.lights.clone(),
            lights_osk,
            palette: b.palette.clone(),
            views,
        })
    }

    /// The checks `BKGD::_FInit` and `BKGD::FSetCamera` make, plus ours: at least one
    /// view, each picture as large as its depth buffer, a palette that fits after
    /// `bIndexBase`.
    pub fn validate(&self) -> Result<()> {
        if self.views.is_empty() {
            return Err(Error::invalid(format!(
                "background {:?} has no camera views",
                self.name
            )));
        }
        for (i, v) in self.views.iter().enumerate() {
            let pic = (v.picture.width(), v.picture.height());
            let dep = (u32::from(v.depth.width), u32::from(v.depth.height));
            if pic != dep {
                return Err(Error::invalid(format!(
                    "view {i}: picture {}x{} but depth buffer {}x{}",
                    pic.0, pic.1, dep.0, dep.1
                )));
            }
        }
        let Some(p) = &self.palette else {
            return Err(Error::invalid(format!(
                "background {:?} has no palette (GLCR)",
                self.name
            )));
        };
        if usize::from(self.header.index_base) + p.entries.len() > 256 {
            return Err(Error::invalid(format!(
                "a palette of {} colours from index {} passes 255",
                p.entries.len(),
                self.header.index_base
            )));
        }
        Ok(())
    }

    /// Write the background as `BKGD cno` with its children (numbered with the first free
    /// numbers of each tag; renumber them afterwards to place them elsewhere). Fails if
    /// `BKGD cno` exists.
    pub fn write(
        &self,
        doc: &mut ChunkyDoc,
        cno: ChunkNumber,
        opts: WriteOptions,
    ) -> Result<ChunkId> {
        self.validate()?;
        let bkgd = ChunkId::new(tags::BKGD, cno);
        if doc.contains(bkgd) {
            return Err(Error::invalid(format!("{bkgd} already exists")));
        }
        let packed = |bytes: Vec<u8>| {
            if opts.compress {
                ChunkData::Compress(bytes, Format::Kcd2)
            } else {
                ChunkData::Raw(bytes)
            }
        };
        doc.insert(bkgd, ChunkData::Raw(self.header.to_bytes()))?;
        doc.set_name(bkgd, &self.name)?;
        doc.set_loner(bkgd, true)?;
        let sound = self
            .sound
            .unwrap_or_else(|| DefaultSound::none(self.header.order));
        let id = doc.add(tags::BDS, ChunkData::Raw(sound.to_bytes()))?;
        doc.adopt_child(bkgd, id, 0)?;
        let gllt = Light::write_gllt(self.header.order, self.lights_osk, &self.lights)?;
        let id = doc.add(tags::GLLT, packed(gllt))?;
        doc.adopt_child(bkgd, id, 0)?;
        if let Some(p) = &self.palette {
            let id = doc.add(tags::GLCR, ChunkData::Raw(p.to_bytes()?))?;
            doc.adopt_child(bkgd, id, 0)?;
        }
        for (chid, v) in self.views.iter().enumerate() {
            let cam = doc.add(tags::CAM, ChunkData::Raw(v.camera.to_bytes()))?;
            doc.adopt_child(bkgd, cam, chid as u32)?;
            let pic = doc.add(tags::MBMP, packed(v.picture.to_bytes()))?;
            doc.adopt_child(cam, pic, 0)?;
            let dep = doc.add(tags::ZBMP, packed(v.depth.to_bytes()?))?;
            doc.adopt_child(cam, dep, 0)?;
        }
        Ok(bkgd)
    }
}

/// A `BKGDF` like the shipped ones: little endian, palette from index 10, the shipped
/// padding.
pub fn shipped_header() -> BkgdHeader {
    BkgdHeader {
        order: ByteOrder::Little,
        osk: OSK_WIN,
        index_base: 10,
        pad: SHIPPED_BKGD_PAD.0,
        pad2: SHIPPED_BKGD_PAD.1,
    }
}

/// A light record: `to_world` (row-vector, row 3 the position; the light shines down its
/// −Z axis), BRender light type `lt` and `rIntensity` (`attenuation_c`; 1.0 on every
/// shipped light). `None` if a value is out of 16.16's range.
pub fn light(to_world: [[f64; 3]; 4], lt: i32, intensity: f64) -> Option<Light> {
    let fixed = |v: f64| {
        let r = (v * 65536.0).round();
        (r.is_finite() && r >= f64::from(i32::MIN) && r <= f64::from(i32::MAX))
            .then_some(Fixed(r as i32))
    };
    let mut m = FixedMat34::IDENTITY;
    for (r, row) in to_world.iter().enumerate() {
        for (c, &v) in row.iter().enumerate() {
            m.m[r][c] = fixed(v)?;
        }
    }
    Some(Light {
        matrix: m,
        intensity: fixed(intensity)?,
        light_type: lt,
    })
}

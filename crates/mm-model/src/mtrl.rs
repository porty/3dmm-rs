//! `MTRL` materials and `CMTL` custom materials (`SRC/ENGINE/MTRL.CPP`,
//! `INC/MTRL.H`, `BREN/INC/TMAP.H`).
//!
//! ```text
//! MTRL                      TXXF (child of MTRL, chid 0)   CMTL
//!  |                          0 bo, 2 osk                   0 bo, 2 osk
//!  +-- TMAP (chid 0)          4 br_matrix23 (6 x i32)       4 ibset i32
//!  +-- TXXF (chid 0)                                        (exactly 8 bytes)
//!                                                           children: MTRL (chid
//! MTRLF (20 bytes)                                          = part within the set),
//!  0 bo, 2 osk                                              BMDL (same chid, for
//!  4 brc     u32 0x00RRGGBB                                 accessories)
//!  8 ka, 10 kd, 12 ks  u16 0.16 fixed
//! 14 bIndexBase u8, 15 cIndexRange u8
//! 16 rPower  i32 16.16
//! ```
//!
//! For textured materials `MTRL::_FInit` overrides the palette range with
//! `index_base = 0`, `index_range = shade table height - 1` and sets
//! `BR_MATF_MAP_COLOUR`; solid materials use `bIndexBase .. +cIndexRange`
//! of the palette (a ramp of shades) and flags `BR_MATF_LIGHT|SMOOTH`.

use mm_chunky::{ChunkId, ChunkyFile};
use mm_core::{ByteOrder, ChunkNumber, Error, Result};
use mm_math::{FixedMat23, Mat23};

use crate::bmdl::Model;
use crate::util::{self, BMDL, CMTL, MTRL, TMAP, TXXF, fx, header, ufraction};

/// Size of `MTRLF`.
pub const MTRLF_SIZE: usize = 20;
/// Size of `CMTLF`.
pub const CMTLF_SIZE: usize = 8;
/// Size of `TXXFF`.
pub const TXXFF_SIZE: usize = 28;

/// A decoded `MTRLF`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MaterialRecord {
    /// Byte order of the chunk.
    pub order: ByteOrder,
    /// `br_colour`: `0x00RRGGBB`.
    pub color: u32,
    /// Ambient coefficient (0.16).
    pub ka: u16,
    /// Diffuse coefficient (0.16).
    pub kd: u16,
    /// Specular coefficient (0.16; zero in 3DMM).
    pub ks: u16,
    /// First palette index of the colour ramp.
    pub index_base: u8,
    /// Number of palette entries in the ramp.
    pub index_range: u8,
    /// Specular exponent (16.16).
    pub power: i32,
}

impl MaterialRecord {
    /// Decode a `MTRL` chunk's data.
    pub fn parse(data: &[u8]) -> Result<Self> {
        util::need(data, MTRLF_SIZE, "MTRL")?;
        let (mut r, _osk) = header(data, "MTRL")?;
        Ok(MaterialRecord {
            order: r.order(),
            color: r.u32()?,
            ka: r.u16()?,
            kd: r.u16()?,
            ks: r.u16()?,
            index_base: r.u8()?,
            index_range: r.u8()?,
            power: r.i32()?,
        })
    }

    /// The colour as `[r, g, b]`.
    pub fn rgb(&self) -> [u8; 3] {
        [
            (self.color >> 16) as u8,
            (self.color >> 8) as u8,
            self.color as u8,
        ]
    }

    /// `(ka, kd, ks)` as floats.
    pub fn coefficients(&self) -> [f32; 3] {
        [ufraction(self.ka), ufraction(self.kd), ufraction(self.ks)]
    }

    /// Specular power as a float.
    pub fn power_f32(&self) -> f32 {
        fx(self.power)
    }
}

/// A `TXXF` texture transform: a `br_matrix23` (`m[3][2]`, row 2 is the
/// translation) applied to `(u, v)` as a row vector, BRender's
/// `map_transform`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TextureTransform {
    /// The matrix as stored (16.16 fixed point).
    pub m: FixedMat23,
}

impl TextureTransform {
    /// Decode a `TXXF` chunk's data.
    pub fn parse(data: &[u8]) -> Result<Self> {
        util::need(data, TXXFF_SIZE, "TXXF")?;
        let (mut r, _) = header(data, "TXXF")?;
        Ok(TextureTransform {
            m: FixedMat23::read(&mut r)?,
        })
    }

    /// Apply to texture coordinates.
    pub fn apply(&self, uv: [f32; 2]) -> [f32; 2] {
        self.m.to_f32().transform_point(uv)
    }

    /// Whether this is the identity.
    pub fn is_identity(&self) -> bool {
        self.m.to_f32() == Mat23::default()
    }
}

/// A material with its texture references resolved to chunk ids.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Material {
    /// The `MTRL` chunk number.
    pub cno: ChunkNumber,
    /// The decoded `MTRLF`.
    pub record: MaterialRecord,
    /// The `TMAP` texture child (chid 0), if any. Decode it with `mm-image`.
    pub texture: Option<ChunkId>,
    /// The `TXXF` texture transform child (chid 0), if any (only read by the
    /// original when a texture is present).
    pub texture_transform: Option<TextureTransform>,
}

impl Material {
    /// Load the `MTRL` chunk `cno` and its children from `file`.
    pub fn load(file: &ChunkyFile, cno: impl Into<ChunkNumber>) -> Result<Self> {
        let id = ChunkId::new(MTRL, cno);
        let c = util::chunk(file, id)?;
        let record = MaterialRecord::parse(&file.data(c)?)?;
        let texture = util::kid(file, id, 0, TMAP).map(|t| t.id);
        let texture_transform = match (texture, util::kid(file, id, 0, TXXF)) {
            (Some(_), Some(x)) => Some(TextureTransform::parse(&file.data(x)?)?),
            _ => None,
        };
        Ok(Material {
            cno: id.number,
            record,
            texture,
            texture_transform,
        })
    }

    /// Decode the material's `TMAP` texture from `file` (the file the
    /// material was loaded from), if it has one.
    pub fn load_texture(&self, file: &ChunkyFile) -> Result<Option<mm_image::Tmap>> {
        match self.texture {
            Some(id) => Ok(Some(mm_image::Tmap::parse(
                &file.data_of(id.tag, id.number)?,
            )?)),
            None => Ok(None),
        }
    }

    /// Whether the material is texture mapped.
    pub fn is_textured(&self) -> bool {
        self.texture.is_some()
    }

    /// The palette range BRender uses: `(base, count)`. Textured materials
    /// use the shade table instead; `shade_rows` is its height
    /// (`index_range = height - 1`).
    pub fn palette_range(&self, shade_rows: u8) -> (u8, u8) {
        if self.is_textured() {
            (0, shade_rows.saturating_sub(1))
        } else {
            (self.record.index_base, self.record.index_range)
        }
    }
}

/// Decode a `CMTLF` (must be exactly 8 bytes, as `CMTL::_FInit` requires).
/// Returns the body part set index.
pub fn parse_cmtl_header(data: &[u8]) -> Result<i32> {
    if data.len() != CMTLF_SIZE {
        return Err(Error::invalid(format!(
            "CMTL: {} bytes (expected {CMTLF_SIZE})",
            data.len()
        )));
    }
    let (mut r, _) = header(data, "CMTL")?;
    r.i32()
}

/// One body part slot of a [`CustomMaterial`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CostumePart {
    /// The material for this part (`MTRL` child with this chid), if any.
    pub material: Option<Material>,
    /// The accessory model replacing the part's model (`BMDL` child with
    /// this chid), if any.
    pub model: Option<(ChunkId, Model)>,
}

/// A decoded `CMTL`: the materials (and accessory models) for every body
/// part in one body part set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomMaterial {
    /// The `CMTL` chunk number.
    pub cno: ChunkNumber,
    /// The body part set this costume applies to.
    pub part_set: i32,
    /// `_cbprt` slots: one more than the highest child chid.
    pub parts: Vec<CostumePart>,
}

/// Upper bound on the number of parts a CMTL may claim (chids are u32; the
/// original would try to allocate `chid + 1` pointers).
const MAX_CMTL_PARTS: u32 = 4096;

impl CustomMaterial {
    /// Load `CMTL` chunk `cno` with its materials and accessory models.
    pub fn load(file: &ChunkyFile, cno: impl Into<ChunkNumber>) -> Result<Self> {
        let id = ChunkId::new(CMTL, cno);
        let c = util::chunk(file, id)?;
        let part_set = parse_cmtl_header(&file.data(c)?)?;
        // "Highest chid is number of body part sets - 1" — over all kids.
        let count = c
            .kids
            .iter()
            .map(|k| u64::from(k.chid.0) + 1)
            .max()
            .unwrap_or(0);
        if count > u64::from(MAX_CMTL_PARTS) {
            return Err(Error::too_large(format!("{id}: {count} parts")));
        }
        let mut parts = Vec::with_capacity(count as usize);
        for i in 0..count as u32 {
            let material = match util::kid(file, id, i, MTRL) {
                Some(m) => Some(Material::load(file, m.id.number)?),
                None => None,
            };
            let model = match util::kid(file, id, i, BMDL) {
                Some(m) => Some((m.id, Model::parse(&file.data(m)?)?)),
                None => None,
            };
            parts.push(CostumePart { material, model });
        }
        Ok(CustomMaterial {
            cno: id.number,
            part_set,
            parts,
        })
    }

    /// Whether any part carries a model (`CMTL::FHasModels`): such sets are
    /// accessories (hats, glasses, ...).
    pub fn has_models(&self) -> bool {
        self.parts.iter().any(|p| p.model.is_some())
    }
}

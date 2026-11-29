//! Materials and textures as BRender's 8-bit Z-buffer renderer uses them.
//!
//! `MTRL::_FInit` (`SRC/ENGINE/MTRL.CPP`) builds every 3DMM material with
//! `flags = BR_MATF_LIGHT | BR_MATF_SMOOTH` (lit, Gouraud), opacity 255, and the `MTRLF`'s
//! `ka`, `kd`, `ks`, `power`, `index_base`, `index_range`. A `TMAP` child adds
//! `BR_MATF_MAP_COLOUR`, the global shade table, `index_base = 0` and
//! `index_range = shade rows − 1`; a `TXXF` child becomes `map_transform`. No 3DMM material
//! sets `BR_MATF_PERSPECTIVE`, so BRender picks its *linear* (affine) texture mappers
//! ("Lit smooth texture mapped (linear) AW", `zb/zbsetup.c`), and none sets
//! `BR_MATF_MAP_OPAQUE`, so texel 0 is transparent (`ZbMaterialUpdate` → `PixelmapHasZeros`).

use std::sync::Arc;

use mm_core::Result;
use mm_image::Tmap;
use mm_math::Mat23;

/// An 8-bit indexed texture (`BR_PMT_INDEX_8` pixel map).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Texture {
    pub width: u32,
    pub height: u32,
    /// `width × height` palette indices, top row first.
    pub pixels: Vec<u8>,
    /// Whether any texel is 0 (then 0 texels are transparent).
    pub has_zeros: bool,
}

impl Texture {
    /// From raw pixels; `None` if the size doesn't match or is zero.
    pub fn new(width: u32, height: u32, pixels: Vec<u8>) -> Option<Texture> {
        if width == 0 || height == 0 || pixels.len() != width as usize * height as usize {
            return None;
        }
        let has_zeros = pixels.contains(&0);
        Some(Texture {
            width,
            height,
            pixels,
            has_zeros,
        })
    }

    /// From a decoded `TMAP`.
    pub fn from_tmap(t: &Tmap) -> Result<Texture> {
        let img = t.to_image()?;
        Texture::new(img.width, img.height, img.pixels)
            .ok_or_else(|| mm_core::Error::invalid("TMAP: empty texture"))
    }

    /// The texel at integer coordinates, wrapping like BRender's arbitrary-width mappers.
    #[inline]
    pub fn texel(&self, u: i32, v: i32) -> u8 {
        // The fields are public: a zero size or short `pixels` reads as texel 0.
        let (w, h) = (
            self.width.min(i32::MAX as u32),
            self.height.min(i32::MAX as u32),
        );
        if w == 0 || h == 0 {
            return 0;
        }
        let x = u.rem_euclid(w as i32) as usize;
        let y = v.rem_euclid(h as i32) as usize;
        self.pixels.get(y * w as usize + x).copied().unwrap_or(0)
    }
}

/// A BRender material (`br_material`) reduced to what the 3DMM renderer reads.
#[derive(Clone, Debug, PartialEq)]
pub struct Material {
    /// Ambient, diffuse and specular coefficients (`br_ufraction`s as 0..1).
    pub ka: f32,
    pub kd: f32,
    pub ks: f32,
    /// Specular power.
    pub power: f32,
    /// First palette index of the shade ramp (untextured materials).
    pub index_base: u8,
    /// Number of steps above `index_base` (`index_base + index_range` is the brightest).
    pub index_range: u8,
    /// `BR_MATF_LIGHT`: lit. Unlit materials draw `index_base` (or the raw texel).
    pub lit: bool,
    /// `BR_MATF_SMOOTH`: Gouraud (per-vertex) instead of flat (per-face) lighting.
    pub smooth: bool,
    /// `BR_MATF_TWO_SIDED`: no back-face culling. Never set by 3DMM.
    pub two_sided: bool,
    /// The colour map, if textured.
    pub texture: Option<Arc<Texture>>,
    /// `map_transform` applied to `(u, v)` as a row vector.
    pub map_transform: Mat23,
}

impl Default for Material {
    fn default() -> Self {
        Material::brender_default()
    }
}

impl Material {
    /// `_BrDefaultMaterial` (`fw/def_mat.c`): what a body part without a material (and with
    /// no material on any ancestor) renders with. Flat, ka 0.1, kd 0.7, indices 0..=63.
    pub fn brender_default() -> Material {
        Material {
            ka: 0.10,
            kd: 0.70,
            ks: 0.0,
            power: 20.0,
            index_base: 0,
            index_range: 63,
            lit: true,
            smooth: false,
            two_sided: false,
            texture: None,
            map_transform: Mat23::default(),
        }
    }

    /// `MTRL::PmtrlNew`: a solid ramp `base ..= base + range` with 3DMM's defaults
    /// (ka 0.1, kd 0.6, ks 0.6, power 50, Gouraud). Used for new 3-D text and BMP imports.
    pub fn solid(index_base: u8, index_range: u8) -> Material {
        Material {
            ka: 0.10,
            kd: 0.60,
            ks: 0.60,
            power: 50.0,
            index_base,
            index_range,
            lit: true,
            smooth: true,
            two_sided: false,
            texture: None,
            map_transform: Mat23::default(),
        }
    }

    /// A material from a decoded `MTRL` (`MTRL::_FInit`). `texture` is its decoded `TMAP`
    /// child, if any (see [`crate::Assets`] for loading); `shade_rows` the shade table height.
    pub fn from_mtrl(
        m: &mm_model::Material,
        texture: Option<Arc<Texture>>,
        shade_rows: usize,
    ) -> Material {
        let r = &m.record;
        let [ka, kd, ks] = r.coefficients();
        let textured = texture.is_some();
        Material {
            ka,
            kd,
            ks,
            power: r.power_f32(),
            index_base: if textured { 0 } else { r.index_base },
            index_range: if textured {
                shade_rows.saturating_sub(1).min(255) as u8
            } else {
                r.index_range
            },
            lit: true,
            smooth: true,
            two_sided: false,
            map_transform: match (&texture, &m.texture_transform) {
                (Some(_), Some(t)) => t.m.to_f32(),
                _ => Mat23::default(),
            },
            texture,
        }
    }
}

//! The fixed-layout records of a background (`INC/BKGD.H`): `BKGDF`, `BDS`, `CAM` (+`APOS`)
//! and `LITE`. Every record parses and serializes losslessly, in either byte order.

use mm_core::{ByteOrder, ByteReader, ByteWriter, ChunkTag, Error, Result, SID_INVALID};
use mm_math::{Angle, Fixed, FixedMat34, FixedVec3};

fn order_of(data: &[u8], what: &'static str) -> Result<ByteOrder> {
    let b = data
        .get(..2)
        .ok_or_else(|| Error::invalid(format!("{what}: too short")))?;
    ByteOrder::from_bo_bytes([b[0], b[1]])
        .ok_or_else(|| Error::invalid(format!("{what}: bad byte-order marker")))
}

fn exact(data: &[u8], n: usize, what: &'static str) -> Result<()> {
    if data.len() == n {
        Ok(())
    } else {
        Err(Error::invalid(format!(
            "{what}: {} bytes, expected {n}",
            data.len()
        )))
    }
}

/// `BKGDF`: the `BKGD` chunk itself (8 bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BkgdHeader {
    pub order: ByteOrder,
    pub osk: u16,
    /// `bIndexBase`: first palette index the background's `GLCR` replaces.
    pub index_base: u8,
    /// `bPad`, `swPad`: padding, uninitialised in shipped data (kept for round trips).
    pub pad: u8,
    pub pad2: u16,
}

impl BkgdHeader {
    pub const SIZE: usize = 8;

    /// Parses a `BKGD` payload (`BKGD::_FInit` requires exactly 8 bytes).
    pub fn parse(data: &[u8]) -> Result<Self> {
        exact(data, Self::SIZE, "BKGD")?;
        let order = order_of(data, "BKGD")?;
        let mut r = ByteReader::new(data, order);
        r.skip(2)?;
        Ok(BkgdHeader {
            order,
            osk: r.u16()?,
            index_base: r.u8()?,
            pad: r.u8()?,
            pad2: r.u16()?,
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut w = ByteWriter::new(self.order);
        w.bytes(&self.order.bo_bytes()).u16(self.osk);
        w.u8(self.index_base).u8(self.pad).u16(self.pad2);
        w.into_vec()
    }
}

/// A Kauai `TAG` as stored in a record (16 bytes: `sid, pcrf, ctg, cno`); the shared
/// [`mm_core::Tag`]. The stored `pcrf` is kept beside it (e.g. [`DefaultSound::sound_pcrf`]).
pub use mm_core::Tag;

/// `BDS`: the background's default sound (child `BDS`, chid 0), 28 bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DefaultSound {
    pub order: ByteOrder,
    pub osk: u16,
    /// Volume (`vlm`; `kvlmFull` = 0x10000).
    pub volume: i32,
    /// `fLoop` (a 32-bit Kauai `bool`).
    pub looping: i32,
    /// The sound (normally an `MSND` in a content source).
    pub sound: Tag,
    /// The `pcrf` pointer stored in the sound's `TAG` at save time (meaningless; kept so
    /// [`DefaultSound::to_bytes`] reproduces the chunk).
    pub sound_pcrf: u32,
}

impl DefaultSound {
    pub const SIZE: usize = 28;

    /// No sound: a `BDS` whose tag has `ksidInvalid`, which `SCEN::FSetBkgdCore` skips. The
    /// chunk itself is needed: see [`crate::build`].
    pub fn none(order: ByteOrder) -> Self {
        DefaultSound {
            order,
            osk: 0x0303,
            volume: 0x10000,
            looping: 0,
            sound: Tag::new(SID_INVALID, ChunkTag::new(b"MSND"), 0),
            sound_pcrf: 0,
        }
    }

    /// Whether this is the [`none`](DefaultSound::none) record.
    pub fn is_none(&self) -> bool {
        self.sound.sid == SID_INVALID
    }

    pub fn parse(data: &[u8]) -> Result<Self> {
        exact(data, Self::SIZE, "BDS")?;
        let order = order_of(data, "BDS")?;
        let mut r = ByteReader::new(data, order);
        r.skip(2)?;
        let osk = r.u16()?;
        let volume = r.i32()?;
        let looping = r.i32()?;
        let (sound, sound_pcrf) = Tag::read_with_pcrf(&mut r)?;
        Ok(DefaultSound {
            order,
            osk,
            volume,
            looping,
            sound,
            sound_pcrf,
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut w = ByteWriter::new(self.order);
        w.bytes(&self.order.bo_bytes()).u16(self.osk);
        w.i32(self.volume).i32(self.looping);
        self.sound.write(&mut w, self.sound_pcrf);
        w.into_vec()
    }
}

/// BRender light types (`BR_LIGHT_*`, `BREN/INC/LIGHT.H`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LightKind {
    Point,
    Direct,
    Spot,
}

/// `LITE`: one entry of a background's `GLLT` (56 bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Light {
    /// The light's model-to-world transform (`BR_TRANSFORM_MATRIX34`).
    pub matrix: FixedMat34,
    /// `rIntensity`, which `BKGD::_SetupLights` puts in `br_light.attenuation_c`.
    pub intensity: Fixed,
    /// `lt`: raw BRender light type (`BR_LIGHT_TYPE` bits plus `BR_LIGHT_VIEW` = 4).
    pub light_type: i32,
}

impl Light {
    pub const SIZE: usize = 56;
    /// `kbrcLight`: every background light is white.
    pub const COLOUR: [u8; 3] = [0xFF, 0xFF, 0xFF];

    /// The light kind (`lt & BR_LIGHT_TYPE`); `None` for the reserved value 3.
    pub fn kind(&self) -> Option<LightKind> {
        match self.light_type & 3 {
            0 => Some(LightKind::Point),
            1 => Some(LightKind::Direct),
            2 => Some(LightKind::Spot),
            _ => None,
        }
    }

    /// `BR_LIGHT_VIEW`: the light is defined in view space.
    pub fn view_space(&self) -> bool {
        self.light_type & 4 != 0
    }

    /// Direction the light shines in world space (BRender lights point down their −Z axis).
    pub fn direction(&self) -> mm_math::Vec3 {
        let m = self.matrix.to_f32();
        (-m.row(2)).normalized()
    }

    fn read(r: &mut ByteReader<'_>) -> Result<Self> {
        Ok(Light {
            matrix: FixedMat34::read(r)?,
            intensity: Fixed::read(r)?,
            light_type: r.i32()?,
        })
    }

    fn write(&self, w: &mut ByteWriter) {
        self.matrix.write(w);
        self.intensity.write(w);
        w.i32(self.light_type);
    }

    /// Parses a `GLLT` payload: a GL of `LITE`s.
    pub fn parse_gllt(data: &[u8]) -> Result<(ByteOrder, u16, Vec<Light>)> {
        let gl = mm_chunky::group::List::parse_gl(data)?;
        if gl.entry_size != Self::SIZE {
            return Err(Error::invalid(format!(
                "GLLT: entry size {} (expected {})",
                gl.entry_size,
                Self::SIZE
            )));
        }
        let mut lights = Vec::with_capacity(gl.len());
        for e in gl.iter() {
            let e = e.ok_or_else(|| Error::invalid("GLLT: free entry in a GL"))?;
            lights.push(Light::read(&mut ByteReader::new(e, gl.order))?);
        }
        Ok((gl.order, gl.osk, lights))
    }

    /// Serializes a `GLLT` payload.
    pub fn write_gllt(order: ByteOrder, osk: u16, lights: &[Light]) -> Result<Vec<u8>> {
        let raw: Vec<Vec<u8>> = lights
            .iter()
            .map(|l| {
                let mut w = ByteWriter::new(order);
                l.write(&mut w);
                w.into_vec()
            })
            .collect();
        let refs: Vec<&[u8]> = raw.iter().map(|v| &v[..]).collect();
        mm_chunky::group::write_gl(order, osk, Self::SIZE, &refs)
    }
}

/// `CAM`: one camera view (76 bytes plus 12 per extra actor placement point).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameraRecord {
    pub order: ByteOrder,
    pub osk: u16,
    /// `zrHither`: near clipping plane.
    pub hither: Fixed,
    /// `zrYon`: far clipping plane.
    pub yon: Fixed,
    /// `aFov`: BRender `field_of_view` (the full angle; BRender derives the projection
    /// from it and the viewport aspect).
    pub fov: Angle,
    /// `swPad` (uninitialised in shipped data; kept for round trips).
    pub pad: u16,
    /// `apos`: the default point where new actors are placed.
    pub place: FixedVec3,
    /// `bmat34Cam`: the camera's model-to-world matrix; row 3 is its position.
    pub matrix: FixedMat34,
    /// Further placement points (`rgapos`), cycled through by
    /// `BKGD::GetActorPlacePoint` after `place`.
    pub extra_places: Vec<FixedVec3>,
}

impl CameraRecord {
    /// Size of the fixed part.
    pub const SIZE: usize = 76;

    /// Parses a `CAM` payload (`BKGD::FSetCamera`): at least 76 bytes and a whole number of
    /// extra `APOS` entries.
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < Self::SIZE {
            return Err(Error::invalid("CAM: chunk not large enough"));
        }
        if !(data.len() - Self::SIZE).is_multiple_of(FixedVec3::SIZE) {
            return Err(Error::invalid(
                "CAM: extra data not a multiple of size(APOS)",
            ));
        }
        let order = order_of(data, "CAM")?;
        let mut r = ByteReader::new(data, order);
        r.skip(2)?;
        let osk = r.u16()?;
        let hither = Fixed::read(&mut r)?;
        let yon = Fixed::read(&mut r)?;
        let fov = Angle(r.u16()?);
        let pad = r.u16()?;
        let place = FixedVec3::read(&mut r)?;
        let matrix = FixedMat34::read(&mut r)?;
        let mut extra_places = Vec::with_capacity(r.remaining() / FixedVec3::SIZE);
        while r.remaining() > 0 {
            extra_places.push(FixedVec3::read(&mut r)?);
        }
        Ok(CameraRecord {
            order,
            osk,
            hither,
            yon,
            fov,
            pad,
            place,
            matrix,
            extra_places,
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut w = ByteWriter::with_capacity(
            self.order,
            Self::SIZE + self.extra_places.len() * FixedVec3::SIZE,
        );
        w.bytes(&self.order.bo_bytes()).u16(self.osk);
        self.hither.write(&mut w);
        self.yon.write(&mut w);
        w.u16(self.fov.0).u16(self.pad);
        self.place.write(&mut w);
        self.matrix.write(&mut w);
        for p in &self.extra_places {
            p.write(&mut w);
        }
        w.into_vec()
    }

    /// Camera position in world space (`BKGD::GetCameraPos`).
    pub fn position(&self) -> mm_math::Vec3 {
        self.matrix.translation().to_f32()
    }

    /// Viewing direction in world space (BRender cameras look down their −Z axis).
    pub fn forward(&self) -> mm_math::Vec3 {
        (-self.matrix.to_f32().row(2)).normalized()
    }

    /// All actor placement points in the order `GetActorPlacePoint` hands them out.
    pub fn placement_points(&self) -> impl Iterator<Item = FixedVec3> + '_ {
        std::iter::once(self.place).chain(self.extra_places.iter().copied())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn camera_size_rules() {
        assert!(CameraRecord::parse(&[1, 0, 3, 3]).is_err());
        let mut v = vec![0u8; 82];
        v[0] = 1;
        assert!(CameraRecord::parse(&v).is_err());
        v.truncate(76);
        let c = CameraRecord::parse(&v).unwrap();
        assert!(c.extra_places.is_empty());
        assert_eq!(c.to_bytes(), v);
    }

    #[test]
    fn light_kinds() {
        let l = Light {
            matrix: FixedMat34::IDENTITY,
            intensity: Fixed::ONE,
            light_type: 1 | 4,
        };
        assert_eq!(l.kind(), Some(LightKind::Direct));
        assert!(l.view_space());
        assert_eq!(l.direction(), mm_math::Vec3::new(0.0, 0.0, -1.0));
        let b = Light::write_gllt(ByteOrder::Big, 0x303, &[l, l]).unwrap();
        assert_eq!(Light::parse_gllt(&b).unwrap().2, vec![l, l]);
    }

    proptest! {
        #[test]
        fn records_roundtrip(data in proptest::collection::vec(any::<u8>(), 0..140), be in any::<bool>()) {
            let mut d = data;
            if d.len() >= 2 {
                d[..2].copy_from_slice(if be { &[0, 1] } else { &[1, 0] });
            }
            if let Ok(c) = CameraRecord::parse(&d) { prop_assert_eq!(c.to_bytes(), d.clone()); }
            if let Ok(c) = BkgdHeader::parse(&d) { prop_assert_eq!(c.to_bytes(), d.clone()); }
            if let Ok(c) = DefaultSound::parse(&d) { prop_assert_eq!(c.to_bytes(), d.clone()); }
            if let Ok((o, k, l)) = Light::parse_gllt(&d) {
                prop_assert_eq!(Light::write_gllt(o, k, &l).unwrap(), d.clone());
            }
        }
    }
}

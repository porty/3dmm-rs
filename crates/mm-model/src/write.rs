//! Encoders for the chunks below a `TMPL`: the inverse of [`crate::tmpl`], [`crate::bmdl`]
//! and [`crate::mtrl`]. They write what the original's chunk compiler (`CHCM`, via the
//! `.cht` sources the content was built from) and `TMPL::_FWriteTmplf` write: little
//! endian, `koskSbWin`, groups laid out as Kauai's `GL`/`GG` write them
//! ([`mm_chunky::group`]).
//!
//! Every encoder round-trips with its decoder; `tests/real_data.rs` re-encodes every such
//! chunk of the shipped templates and parses it back.

use mm_chunky::group::{write_gg, write_gl};
use mm_core::{ByteOrder, ByteWriter, Error, Result};
use mm_math::{FixedMat23, FixedMat34};

use crate::bmdl::{FACE_SIZE, MODLF_SIZE, Model, VERTEX_SIZE};
use crate::mtrl::{CMTLF_SIZE, MTRLF_SIZE, MaterialRecord, TXXFF_SIZE};
use crate::tmpl::{
    ACTNF_SIZE, CEL_SIZE, Cel, MAT34_SIZE, TAG_SIZE, TMPLF_SIZE, Tag, TemplateHeader,
};

/// `koskSbWin`: what 3D Movie Maker for Windows writes.
pub const OSK_WIN: u16 = 0x0303;

const ORDER: ByteOrder = ByteOrder::Little;

fn header(cap: usize) -> ByteWriter {
    let mut w = ByteWriter::with_capacity(ORDER, cap);
    w.bytes(&ORDER.bo_bytes()).u16(OSK_WIN);
    w
}

/// `TMPLF` (16 bytes): rest angles, `swPad` and `grftmpl` (`TMPL::_FWriteTmplf`).
pub fn template_header(h: &TemplateHeader) -> Vec<u8> {
    let mut w = header(TMPLF_SIZE);
    for a in h.rest {
        w.u16(a);
    }
    w.u16(h.pad as u16).u32(h.flags);
    w.into_vec()
}

/// `ACTNF` (8 bytes): `grfactn`.
pub fn action_header(flags: u32) -> Vec<u8> {
    let mut w = header(ACTNF_SIZE);
    w.u32(flags);
    w.into_vec()
}

/// `GGCL`: one `CEL {chidSnd, dwr}` per cel with its `CPS {chidModl, imat34}` list.
pub fn cels(cels: &[Cel]) -> Result<Vec<u8>> {
    let mut fixed = Vec::with_capacity(cels.len());
    let mut var = Vec::with_capacity(cels.len());
    for c in cels {
        let mut f = ByteWriter::with_capacity(ORDER, CEL_SIZE);
        f.u32(c.sound).i32(c.distance);
        fixed.push(f.into_vec());
        let mut v = ByteWriter::with_capacity(ORDER, 4 * c.parts.len());
        for p in &c.parts {
            v.u16(p.model as u16).u16(p.matrix as u16);
        }
        var.push(v.into_vec());
    }
    let entries: Vec<(&[u8], &[u8])> = fixed
        .iter()
        .zip(&var)
        .map(|(f, v)| (f.as_slice(), v.as_slice()))
        .collect();
    write_gg(ORDER, OSK_WIN, CEL_SIZE, &entries)
}

/// `GLXF`: the action's `br_matrix34`s.
pub fn matrices(m: &[FixedMat34]) -> Result<Vec<u8>> {
    let rows: Vec<Vec<u8>> = m
        .iter()
        .map(|m| {
            let mut w = ByteWriter::with_capacity(ORDER, MAT34_SIZE);
            m.write(&mut w);
            w.into_vec()
        })
        .collect();
    let refs: Vec<&[u8]> = rows.iter().map(Vec::as_slice).collect();
    write_gl(ORDER, OSK_WIN, MAT34_SIZE, &refs)
}

/// `GLPI` (body part parents) or `GLBS` (body part sets): a GL of shorts.
pub fn i16_list(v: &[i16]) -> Result<Vec<u8>> {
    let rows: Vec<[u8; 2]> = v.iter().map(|&x| (x as u16).to_le_bytes()).collect();
    let refs: Vec<&[u8]> = rows.iter().map(|r| r.as_slice()).collect();
    write_gl(ORDER, OSK_WIN, 2, &refs)
}

/// `GGCM`: per body part set, the count and the cmids (the first is the default).
pub fn costume_lists(lists: &[Vec<u32>]) -> Result<Vec<u8>> {
    let mut fixed = Vec::with_capacity(lists.len());
    let mut var = Vec::with_capacity(lists.len());
    for l in lists {
        let n = i32::try_from(l.len()).map_err(|_| Error::too_large("GGCM: too many cmids"))?;
        fixed.push(n.to_le_bytes().to_vec());
        var.push(l.iter().flat_map(|c| c.to_le_bytes()).collect::<Vec<u8>>());
    }
    let entries: Vec<(&[u8], &[u8])> = fixed
        .iter()
        .zip(&var)
        .map(|(f, v)| (f.as_slice(), v.as_slice()))
        .collect();
    write_gg(ORDER, OSK_WIN, 4, &entries)
}

/// `GLMS`: motion-match sound tags.
pub fn sound_tags(tags: &[Tag]) -> Result<Vec<u8>> {
    let rows: Vec<Vec<u8>> = tags
        .iter()
        .map(|t| {
            let mut w = ByteWriter::with_capacity(ORDER, TAG_SIZE);
            t.write(&mut w, 0);
            w.into_vec()
        })
        .collect();
    let refs: Vec<&[u8]> = rows.iter().map(Vec::as_slice).collect();
    write_gl(ORDER, OSK_WIN, TAG_SIZE, &refs)
}

/// `BMDL`: `MODLF` followed by the `br_vertex` and `br_face` records.
///
/// Counts are shorts in `MODLF`, so a model holds at most 32,767 vertices and faces.
pub fn model(m: &Model) -> Result<Vec<u8>> {
    let cver = i16::try_from(m.vertices.len())
        .map_err(|_| Error::too_large(format!("BMDL: {} vertices", m.vertices.len())))?;
    let cfac = i16::try_from(m.faces.len())
        .map_err(|_| Error::too_large(format!("BMDL: {} faces", m.faces.len())))?;
    let mut w = header(MODLF_SIZE + (m.vertices.len() + m.faces.len()) * VERTEX_SIZE);
    w.u16(cver as u16).u16(cfac as u16).i32(m.radius);
    for v in m.bounds_min.iter().chain(&m.bounds_max).chain(&m.pivot) {
        w.i32(*v);
    }
    for v in &m.vertices {
        for p in v.position {
            w.i32(p);
        }
        w.i32(v.map[0]).i32(v.map[1]);
        w.u8(v.index).u8(v.rgb[0]).u8(v.rgb[1]).u8(v.rgb[2]);
        w.u16(v.r);
        for n in v.normal {
            w.u16(n as u16);
        }
    }
    for f in &m.faces {
        if let Some(&bad) = f.vertices.iter().find(|&&v| v as usize >= m.vertices.len()) {
            return Err(Error::invalid(format!(
                "BMDL: face uses vertex {bad} of {}",
                m.vertices.len()
            )));
        }
        for v in f.vertices.iter().chain(&f.edges) {
            w.u16(*v);
        }
        w.u32(f.material).u16(f.smoothing).u8(f.flags).u8(0);
        for n in f.normal {
            w.u16(n as u16);
        }
        w.u16(0).i32(f.d);
    }
    debug_assert_eq!(
        w.len(),
        MODLF_SIZE + m.vertices.len() * VERTEX_SIZE + m.faces.len() * FACE_SIZE
    );
    Ok(w.into_vec())
}

/// `MTRLF` (20 bytes).
pub fn material(r: &MaterialRecord) -> Vec<u8> {
    let mut w = header(MTRLF_SIZE);
    w.u32(r.color).u16(r.ka).u16(r.kd).u16(r.ks);
    w.u8(r.index_base).u8(r.index_range).i32(r.power);
    w.into_vec()
}

/// `CMTLF` (8 bytes): the body part set.
pub fn custom_material(part_set: i32) -> Vec<u8> {
    let mut w = header(CMTLF_SIZE);
    w.i32(part_set);
    w.into_vec()
}

/// `TXXF` (28 bytes): a texture transform.
pub fn texture_transform(m: &FixedMat23) -> Vec<u8> {
    let mut w = header(TXXFF_SIZE);
    m.write(&mut w);
    w.into_vec()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bmdl::{Face, Vertex};
    use crate::tmpl::{self, CelPart};
    use mm_math::Fixed;

    #[test]
    fn records_round_trip() {
        let h = TemplateHeader {
            order: ORDER,
            rest: [1, 0x4000, 3],
            pad: 0x4d,
            flags: 5,
        };
        assert_eq!(TemplateHeader::parse(&template_header(&h)).unwrap(), h);
        assert_eq!(tmpl::parse_action_header(&action_header(10)).unwrap(), 10);
        let c = vec![
            Cel {
                sound: 0,
                distance: 0x28000,
                parts: vec![
                    CelPart {
                        model: -1,
                        matrix: 3,
                    },
                    CelPart {
                        model: 7,
                        matrix: 0,
                    },
                ],
            },
            Cel::default(),
        ];
        assert_eq!(tmpl::parse_cels(&cels(&c).unwrap()).unwrap(), c);
        let mut m = FixedMat34::IDENTITY;
        m.m[3][1] = Fixed(-12345);
        assert_eq!(
            tmpl::parse_matrices(&matrices(&[m, m]).unwrap()).unwrap(),
            vec![m, m]
        );
        assert_eq!(
            tmpl::parse_i16_list(&i16_list(&[-1, 0, 1]).unwrap(), "GLPI").unwrap(),
            vec![-1, 0, 1]
        );
        let l = vec![vec![0], vec![1, 4, 9], vec![]];
        assert_eq!(
            tmpl::parse_costume_lists(&costume_lists(&l).unwrap()).unwrap(),
            l
        );
        let r = MaterialRecord {
            order: ORDER,
            color: 0x123456,
            ka: 1,
            kd: 0xffff,
            ks: 0,
            index_base: 15,
            index_range: 7,
            power: 50 << 16,
        };
        assert_eq!(MaterialRecord::parse(&material(&r)).unwrap(), r);
        assert_eq!(
            crate::mtrl::parse_cmtl_header(&custom_material(3)).unwrap(),
            3
        );
        let model_in = Model {
            order: ORDER,
            osk: OSK_WIN,
            radius: 1 << 16,
            bounds_min: [-1, -2, -3],
            bounds_max: [1, 2, 3],
            pivot: [0; 3],
            vertices: vec![
                Vertex {
                    position: [1, 2, 3],
                    map: [4, 5],
                    normal: [0, 32767, -5],
                    ..Vertex::default()
                };
                3
            ],
            faces: vec![Face {
                vertices: [0, 1, 2],
                smoothing: 1,
                normal: [1, 2, 3],
                d: -9,
                ..Face::default()
            }],
        };
        assert_eq!(Model::parse(&model(&model_in).unwrap()).unwrap(), model_in);
    }
}

//! 3-D text actors (`TDT`, `SRC/ENGINE/TDT.CPP`).
//!
//! A 3-D text template is stored in the movie as a `TMPL` (only the `TMPLF`: rest
//! orientation and flags; the chunk name is the text) with a `TDT ` child
//! `TDTF {bo, osk, tdts, TAG tagTdf}`. Everything else is generated: one body part per
//! character (all children of the root, all in body part set 0), the character models
//! from the 3-D font (`TDF `, `BMDL` child chid = character code), and 16 built-in
//! actions (`tda*`) whose cels are computed from the shape (`tdts*`) and the character
//! widths. This module builds an ordinary [`ActorTemplate`] from that, so posing and
//! rendering treat 3-D text like any other actor.
//!
//! The original computes the matrices in 16.16 fixed point with BRender's sine table;
//! they are computed in `f32` here (differences are below 1e-3 world units).

use std::collections::BTreeMap;

use mm_chunky::{ChunkId, ChunkyFile};
use mm_core::{ByteReader, ChildId, ChunkNumber, ChunkTag, Error, Result};
use mm_math::{FixedMat34, Mat34};
use mm_model::tdf::FontMetrics;
use mm_model::tmpl::{Cel, CelPart, FACTN_ROTATE_Y, FACTN_STATIC, FTMPL_TDT, TemplateHeader};
use mm_model::{Action, ActorTemplate, Model};

use crate::file::read_tag;
use mm_content::Tag;

/// `kdwrStepWalk`.
const STEP_WALK: f32 = 1.0;
/// `kdwrStep`.
const STEP: f32 = 5.0;

/// TDT shapes (`tdts*`, `INC/TDT.H`).
pub const SHAPE_NAMES: [&str; 10] = [
    "normal",
    "arch",
    "circle (Y)",
    "large middle",
    "arch (negative)",
    "arch (Z)",
    "circle (Z)",
    "vertical",
    "grow right",
    "grow left",
];

/// TDT actions (`tda*`), in anid order.
pub const ACTION_NAMES: [&str; 16] = [
    "rest",
    "letters rotate X",
    "letters rotate Y",
    "letters rotate Z",
    "swing X",
    "swing Y",
    "swing Z",
    "pulse",
    "word rotate X",
    "word rotate Y",
    "word rotate Z",
    "wave",
    "reveal",
    "walk",
    "hop",
    "stretch",
];

const TDA_STRETCH: usize = 15;
const TDA_WALK: usize = 13;
const TDTS_CIRCLE_Z: i32 = 6;

/// The `TDTF` of a 3-D text template.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TdtInfo {
    /// `tdts`: the shape.
    pub shape: i32,
    /// The 3-D font.
    pub font: Tag,
}

impl TdtInfo {
    /// Read the `TDT ` child (chid 0) of TMPL `tmpl` in `file`.
    pub fn load(file: &ChunkyFile, tmpl: ChunkId) -> Result<TdtInfo> {
        let k = file
            .child_by_chid(tmpl, ChildId(0), ChunkTag::new(b"TDT "))
            .ok_or_else(|| Error::not_found(format!("TDT child of {tmpl}")))?;
        let d = file.data(k)?;
        let (mut r, _) = ByteReader::with_bo_osk(&d, "TDTF")?;
        Ok(TdtInfo {
            shape: r.i32()?,
            font: read_tag(&mut r)?,
        })
    }
}

/// Number of cels of an action (`TDT::_CcelOfTda`).
pub fn cel_count(tda: usize) -> usize {
    match tda {
        0 => 1,
        1..=7 | 14 | 15 => 12,
        _ => 24,
    }
}

fn pre(m: &mut Mat34, t: Mat34) {
    *m = t.then(m);
}
fn post(m: &mut Mat34, t: Mat34) {
    *m = m.then(&t);
}
fn translate(x: f32, y: f32, z: f32) -> Mat34 {
    Mat34::translation(mm_math::Vec3::new(x, y, z))
}
fn scale(x: f32, y: f32, z: f32) -> Mat34 {
    Mat34::scale(mm_math::Vec3::new(x, y, z))
}
fn shear_y(sx: f32, sz: f32) -> Mat34 {
    let mut m = Mat34::IDENTITY;
    m.m[1] = [sx, 1.0, sz];
    m
}
fn shear_z(sx: f32, sy: f32) -> Mat34 {
    let mut m = Mat34::IDENTITY;
    m.m[2] = [sx, sy, 1.0];
    m
}
fn ratio(a: f32, b: f32) -> f32 {
    if b == 0.0 { 0.0 } else { a / b }
}

use std::f32::consts::{FRAC_PI_2 as HALF_PI, PI, TAU};

/// `TDT::_ApplyShape`.
#[allow(clippy::too_many_arguments)]
fn apply_shape(
    m: &mut Mat34,
    tdts: i32,
    xr_char: f32,
    dxr_text: f32,
    yr_char: f32,
    dyr_total: f32,
) {
    let quarter = dxr_text / 4.0;
    let frac = ratio(xr_char + dxr_text / 2.0, dxr_text);
    let radius = dxr_text / TAU;
    match tdts {
        1 => post(m, translate(xr_char, quarter * (PI * frac).sin(), 0.0)),
        2 => {
            post(m, translate(0.0, 0.0, radius));
            post(m, Mat34::rotate_y(TAU * frac));
        }
        3 => {
            post(m, translate(xr_char, 0.0, 0.0));
            post(m, scale(1.0, 1.0 + (PI * frac).sin(), 1.0));
        }
        4 => post(
            m,
            translate(xr_char, quarter * (1.0 - (PI * frac).sin()), 0.0),
        ),
        5 => post(m, translate(xr_char, 0.0, quarter * (PI * frac).sin())),
        6 => {
            post(m, translate(0.0, radius, 0.0));
            post(m, Mat34::rotate_z(-TAU * frac));
        }
        7 => post(m, translate(0.0, dyr_total - yr_char, 0.0)),
        8 => {
            post(m, translate(xr_char, 0.0, 0.0));
            post(m, scale(1.0, 1.0 + frac, 1.0));
        }
        9 => {
            post(m, translate(xr_char, 0.0, 0.0));
            post(m, scale(1.0, 2.0 - frac, 1.0));
        }
        // tdtsNormal (and unknown shapes)
        _ => post(m, translate(xr_char, 0.0, 0.0)),
    }
}

/// `TDT::_ApplyAction`.
fn apply_action(
    m: &mut Mat34,
    tda: usize,
    ich: usize,
    ccel: usize,
    icel: usize,
    xr_char: f32,
    dxr_text: f32,
) {
    let frac = ratio(xr_char + dxr_text / 2.0, dxr_text);
    let fcel = icel as f32 / ccel as f32;
    let swing = (TAU * fcel).sin();
    match tda {
        1 => pre(m, Mat34::rotate_x(fcel * TAU)),
        2 => pre(m, Mat34::rotate_y(fcel * TAU)),
        3 => pre(m, Mat34::rotate_z(fcel * TAU)),
        4 => pre(m, shear_y(0.25 * swing, 0.0)),
        5 => pre(m, shear_z(0.0, swing / 2.0)),
        6 => pre(m, shear_y(0.0, swing / 2.0)),
        7 => {
            let s = 1.0 + 0.25 * swing;
            pre(m, scale(s, s, s));
        }
        8 => post(m, Mat34::rotate_x(fcel * TAU)),
        9 => post(m, Mat34::rotate_y(-(fcel * TAU))),
        10 => post(m, Mat34::rotate_z(fcel * TAU)),
        11 => {
            let mut theta = (frac - fcel) * 3.0 * PI;
            if theta < -TAU {
                theta += 3.0 * PI;
            }
            let theta = theta.clamp(0.0, PI);
            pre(m, scale(1.0, 1.0 + theta.sin(), 1.0));
        }
        12 => {
            let half = (ccel / 2).max(1) as f32;
            let theta = if icel < ccel / 2 {
                let d = icel as f32 / half * 4.0 / 3.0;
                ((frac - d) * 3.0 * PI + PI + HALF_PI).clamp(HALF_PI, PI + HALF_PI)
            } else {
                let d = (icel - ccel / 2) as f32 / half * 4.0 / 3.0;
                ((frac - d) * 3.0 * PI + PI).clamp(-HALF_PI, HALF_PI)
            };
            pre(m, scale(1.0, 0.6 + 0.5 * theta.sin(), 1.0));
        }
        13 => {
            let odd = !ich.is_multiple_of(2);
            let mut theta = fcel * TAU;
            let half = ccel / 2;
            let dz = if odd {
                if icel < half {
                    (half - icel) as f32
                } else {
                    (icel - half) as f32
                }
            } else if icel < half {
                icel as f32
            } else {
                (ccel - icel) as f32
            } * STEP_WALK;
            if odd {
                theta -= PI;
            }
            let dy = theta.clamp(0.0, PI).sin();
            pre(m, translate(0.0, dy, dz));
        }
        14 => {
            let two_thirds = ccel * 2 / 3;
            let (dy, ys) = if icel < two_thirds {
                ((icel as f32 / two_thirds.max(1) as f32 * PI).sin(), 1.0)
            } else {
                let phase = (icel - two_thirds) as f32 / (ccel / 3).max(1) as f32;
                (0.0, 1.0 + (phase * PI + PI).sin() / 2.0)
            };
            pre(m, translate(0.0, dy, 0.0));
            pre(m, scale(1.0, ys, 1.0));
        }
        15 => {
            let theta = fcel * TAU + PI + HALF_PI;
            pre(m, scale(1.5 + theta.sin() / 2.0, 1.0, 1.0));
        }
        _ => {}
    }
}

/// The matrices of action `tda`: `ccel * cch`, cel-major (`TDT::_Pglbmat34Build`).
pub fn action_matrices(text: &[u8], shape: i32, tda: usize, metrics: &FontMetrics) -> Vec<Mat34> {
    let w = |ch: u8| metrics.size_of(ch as usize).map_or(0.0, |s| s.0);
    let h = |ch: u8| metrics.size_of(ch as usize).map_or(0.0, |s| s.1);
    let dyr_max = crate::fixed::to_f32(metrics.max_height);
    let ccel = cel_count(tda);
    let total_w: f32 = text.iter().map(|&c| w(c)).sum();
    let total_h: f32 = text.iter().map(|&c| h(c)).sum();
    let mut out = Vec::with_capacity(ccel * text.len());
    for icel in 0..ccel {
        let mut xr = -total_w / 2.0;
        let mut yr = 0.0f32;
        for (ich, &ch) in text.iter().enumerate() {
            let (dxr, dyr) = (w(ch), h(ch));
            let mut center = xr + dxr / 2.0;
            let mut m = Mat34::IDENTITY;
            let total_w2 = if tda == TDA_STRETCH {
                let theta = icel as f32 / ccel as f32 * TAU + PI + HALF_PI;
                let f = 1.5 + theta.sin() / 2.0;
                center *= f;
                total_w * f
            } else {
                total_w
            };
            apply_shape(&mut m, shape, center, total_w2, yr + dyr, total_h);
            apply_action(&mut m, tda, ich, ccel, icel, center, total_w2);
            if shape == TDTS_CIRCLE_Z {
                post(&mut m, translate(0.0, total_w / TAU + dyr_max, 0.0));
            }
            xr += dxr;
            yr += dyr;
            out.push(m);
        }
    }
    out
}

/// The text of a TDT as the character codes the font is indexed by (Windows-1252), with
/// the empty string replaced by a space as `TDT::PtdtNew` does.
pub fn text_bytes(name: &str) -> Vec<u8> {
    let mut b = mm_core::stn::encode_cp1252(name).unwrap_or_else(|| {
        name.chars()
            .map(|c| if c.is_ascii() { c as u8 } else { b'?' })
            .collect()
    });
    if b.is_empty() {
        b.push(b' ');
    }
    b
}

/// Build the template of a 3-D text actor.
///
/// `tmpl_data` is the TMPL chunk's data (TMPLF), `name` its chunk name (the text),
/// `font_file`/`font_cno` the `TDF ` chunk. Characters without a model in the font are
/// given an empty model (3DMM refuses the whole actor); they are reported in the
/// returned list.
pub fn build_template(
    cno: ChunkNumber,
    tmpl_data: &[u8],
    name: &str,
    shape: i32,
    font_file: &ChunkyFile,
    font_cno: ChunkNumber,
) -> Result<(ActorTemplate, Vec<u8>)> {
    let mut header = TemplateHeader::parse(tmpl_data)?;
    header.flags |= FTMPL_TDT;
    let tdf_id = ChunkId::new(ChunkTag::new(b"TDF "), font_cno);
    let tdf = font_file
        .get_id(tdf_id)
        .ok_or_else(|| Error::not_found(format!("{tdf_id}")))?;
    let metrics = FontMetrics::parse(&font_file.data(tdf)?)?;
    let text = text_bytes(name);
    let cch = text.len();
    if cch > mm_model::template::MAX_PARTS {
        return Err(Error::too_large(format!("3-D text of {cch} characters")));
    }

    let mut missing = Vec::new();
    let mut models = BTreeMap::new();
    for (ich, &ch) in text.iter().enumerate() {
        let entry = font_file
            .child_by_chid(tdf_id, ChildId(u32::from(ch)), ChunkTag::new(b"BMDL"))
            .and_then(|k| {
                let d = font_file.data(k).ok()?;
                Some((k.id, Model::parse(&d).ok()?))
            });
        let entry = match entry {
            Some(e) => e,
            None => {
                missing.push(ch);
                (
                    tdf_id,
                    Model {
                        order: mm_core::ByteOrder::Little,
                        osk: 0x0303,
                        radius: 0,
                        bounds_min: [0; 3],
                        bounds_max: [0; 3],
                        pivot: [0; 3],
                        vertices: Vec::new(),
                        faces: Vec::new(),
                    },
                )
            }
        };
        models.insert(ich as u32, entry);
    }

    let mut actions = Vec::with_capacity(ACTION_NAMES.len());
    for (tda, aname) in ACTION_NAMES.iter().enumerate() {
        let ccel = cel_count(tda);
        let dwr = crate::fixed::from_f32(if tda == TDA_WALK { STEP_WALK } else { STEP });
        let matrices = action_matrices(&text, shape, tda, &metrics);
        let cels = (0..ccel)
            .map(|icel| Cel {
                sound: 0,
                distance: dwr,
                parts: (0..cch)
                    .map(|ich| CelPart {
                        model: ich as i16,
                        matrix: (icel * cch + ich) as i16,
                    })
                    .collect(),
            })
            .collect();
        actions.push(Action {
            id: tda as u32,
            chunk: ChunkId::new(ChunkTag::new(b"TDT "), cno),
            name: (*aname).to_string(),
            flags: FACTN_STATIC | FACTN_ROTATE_Y,
            cels,
            matrices_fixed: matrices.iter().map(FixedMat34::from_f32).collect(),
            matrices,
            sounds: Vec::new(),
        });
    }

    Ok((
        ActorTemplate {
            cno,
            name: name.to_string(),
            header,
            parents: vec![-1; cch],
            part_sets: vec![0; cch],
            set_count: 1,
            costumes: vec![Vec::new()],
            costumes_rebuilt: false,
            actions,
            models,
            custom_materials: BTreeMap::new(),
        },
        missing,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_shape_centres_text() {
        let metrics = FontMetrics {
            max_height: 0x10000,
            widths: vec![0x10000; 256],
            heights: vec![0x10000; 256],
        };
        let m = action_matrices(b"ab", 0, 0, &metrics);
        assert_eq!(m.len(), 2);
        assert!((m[0].m[3][0] + 0.5).abs() < 1e-6);
        assert!((m[1].m[3][0] - 0.5).abs() < 1e-6);
        for tda in 0..16 {
            for shape in 0..10 {
                let v = action_matrices(b"xyz", shape, tda, &metrics);
                assert_eq!(v.len(), 3 * cel_count(tda));
                assert!(
                    v.iter()
                        .all(|m| m.m.iter().flatten().all(|x| x.is_finite()))
                );
            }
        }
        // Zero-width text must not produce NaNs.
        let zero = FontMetrics {
            max_height: 0,
            widths: vec![0; 4],
            heights: vec![0; 4],
        };
        assert!(
            action_matrices(b"\x01", 2, 11, &zero).iter().all(|m| m
                .m
                .iter()
                .flatten()
                .all(|x| x.is_finite()))
        );
    }
}

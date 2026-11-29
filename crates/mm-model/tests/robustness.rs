//! Hand-built template fixtures (both byte orders) and "malformed input never
//! panics" property tests.

use mm_chunky::group::{write_gg, write_gl};
use mm_chunky::{ChunkData, ChunkyFile, ChunkyWriter};
use mm_core::{ByteOrder, ByteWriter, ChunkTag};
use mm_model::{
    ActorTemplate, CustomMaterial, Mat34, Material, Model, TextureTransform, Vec3, tdf, template,
    tmpl,
};
use proptest::prelude::*;

const ONE: i32 = 0x10000;

fn t(s: &[u8; 4]) -> ChunkTag {
    ChunkTag::new(s)
}

fn hdr(w: &mut ByteWriter) {
    let bo = w.order().bo_bytes();
    w.bytes(&bo).u16(0x0303);
}

/// A unit triangle model offset by `dx` in x.
fn model(order: ByteOrder, dx: i32, prepared: bool) -> Vec<u8> {
    let mut w = ByteWriter::new(order);
    hdr(&mut w);
    w.u16(3).u16(1);
    w.i32(if prepared { ONE } else { 0 });
    for v in [0, 0, 0, ONE + dx, ONE, 0, 0, 0, 0] {
        w.i32(v);
    }
    for (x, y) in [(0, 0), (ONE, 0), (0, ONE)] {
        w.i32(x + dx).i32(y).i32(0); // p
        w.i32(x).i32(y); // map
        w.u8(0).u8(1).u8(2).u8(3).u16(0);
        w.u16(0).u16(0).u16(0x7fff);
    }
    w.u16(0).u16(1).u16(2); // vertices
    w.u16(0).u16(1).u16(2); // edges
    w.u32(0).u16(1).u8(0).u8(0);
    w.u16(0).u16(0).u16(0x7fff).u16(0);
    w.i32(0);
    w.into_vec()
}

fn mat(order: ByteOrder, tx: i32, ty: i32, tz: i32, scale: i32) -> Vec<u8> {
    let mut w = ByteWriter::new(order);
    for v in [scale, 0, 0, 0, scale, 0, 0, 0, scale, tx, ty, tz] {
        w.i32(v);
    }
    w.into_vec()
}

fn le16(order: ByteOrder, v: i16) -> Vec<u8> {
    order.u16_bytes(v as u16).to_vec()
}
fn le32(order: ByteOrder, v: i32) -> Vec<u8> {
    order.u32_bytes(v as u32).to_vec()
}

/// A template with 3 parts: 0 (root), 1 (child of 0), 2 (child of 1, an
/// accessory set). Set 0 = parts 0 and 1, set 1 = part 2.
fn fixture(order: ByteOrder) -> Vec<u8> {
    let mut w = ChunkyWriter::new(t(b"CHMP"));
    w.set_byte_order(order);
    let mut th = ByteWriter::new(order);
    hdr(&mut th);
    th.u16(0).u16(0x4000).u16(0).u16(0).u32(tmpl::FTMPL_PROP);
    w.add(t(b"TMPL"), 1, ChunkData::Raw(th.into_vec())).unwrap();
    w.set_name(t(b"TMPL"), 1, "Widget").unwrap();
    w.set_loner(t(b"TMPL"), 1, true).unwrap();

    let parents: Vec<Vec<u8>> = [-1i16, 0, 1].iter().map(|&p| le16(order, p)).collect();
    let refs: Vec<&[u8]> = parents.iter().map(Vec::as_slice).collect();
    w.add(
        t(b"GLPI"),
        2,
        ChunkData::Raw(write_gl(order, 0x0303, 2, &refs).unwrap()),
    )
    .unwrap();
    let sets: Vec<Vec<u8>> = [0i16, 0, 1].iter().map(|&p| le16(order, p)).collect();
    let refs: Vec<&[u8]> = sets.iter().map(Vec::as_slice).collect();
    w.add(
        t(b"GLBS"),
        3,
        ChunkData::Raw(write_gl(order, 0x0303, 2, &refs).unwrap()),
    )
    .unwrap();
    // GGCM: set 0 -> cmids [0, 1], set 1 -> [2]
    let (c0, v0) = (le32(order, 2), [le32(order, 0), le32(order, 1)].concat());
    let (c1, v1) = (le32(order, 1), le32(order, 2));
    w.add(
        t(b"GGCM"),
        4,
        ChunkData::Compress(
            write_gg(order, 0x0303, 4, &[(&c0, &v0), (&c1, &v1)]).unwrap(),
            mm_chunky::Format::Kcd2,
        ),
    )
    .unwrap();
    for (cno, dx) in [(10u32, 0), (11, 5 * ONE), (12, 7 * ONE)] {
        w.add(t(b"BMDL"), cno, ChunkData::Raw(model(order, dx, cno == 11)))
            .unwrap();
    }
    // Materials
    for (cno, base) in [(20u32, 10u8), (21, 20), (22, 30), (23, 40), (24, 50)] {
        let mut m = ByteWriter::new(order);
        hdr(&mut m);
        m.u32(0x00ff8000)
            .u16(0x1000)
            .u16(0x8000)
            .u16(0)
            .u8(base)
            .u8(8)
            .i32(50 * ONE);
        w.add(t(b"MTRL"), cno, ChunkData::Raw(m.into_vec()))
            .unwrap();
    }
    let mut tm = ByteWriter::new(order);
    hdr(&mut tm);
    tm.bytes(&[0; 16]);
    w.add(t(b"TMAP"), 30, ChunkData::Raw(tm.into_vec()))
        .unwrap();
    let mut tx = ByteWriter::new(order);
    hdr(&mut tx);
    for v in [ONE / 2, 0, 0, ONE, ONE / 4, 0] {
        tx.i32(v);
    }
    w.add(t(b"TXXF"), 31, ChunkData::Raw(tx.into_vec()))
        .unwrap();
    w.add_child((t(b"MTRL"), 20u32), (t(b"TMAP"), 30u32), 0)
        .unwrap();
    w.add_child((t(b"MTRL"), 20u32), (t(b"TXXF"), 31u32), 0)
        .unwrap();
    // CMTLs: cmid 0, 1 for set 0 (2 parts each), cmid 2 for set 1 with an
    // accessory model.
    for (cno, set) in [(40u32, 0i32), (41, 0), (42, 1)] {
        let mut c = ByteWriter::new(order);
        hdr(&mut c);
        c.i32(set);
        w.add(t(b"CMTL"), cno, ChunkData::Raw(c.into_vec()))
            .unwrap();
    }
    w.add_child((t(b"CMTL"), 40u32), (t(b"MTRL"), 20u32), 0)
        .unwrap();
    w.add_child((t(b"CMTL"), 40u32), (t(b"MTRL"), 21u32), 1)
        .unwrap();
    w.add_child((t(b"CMTL"), 41u32), (t(b"MTRL"), 22u32), 0)
        .unwrap();
    w.add_child((t(b"CMTL"), 41u32), (t(b"MTRL"), 23u32), 1)
        .unwrap();
    w.add_child((t(b"CMTL"), 42u32), (t(b"MTRL"), 24u32), 0)
        .unwrap();
    w.add_child((t(b"CMTL"), 42u32), (t(b"BMDL"), 12u32), 0)
        .unwrap();

    // Action 0: 2 cels. Matrices: 0 identity, 1 translate (1,0,0), 2 translate
    // (0,2,0) scaled by 2.
    let mats = [
        mat(order, 0, 0, 0, ONE),
        mat(order, ONE, 0, 0, ONE),
        mat(order, 0, 2 * ONE, 0, 2 * ONE),
    ];
    let refs: Vec<&[u8]> = mats.iter().map(Vec::as_slice).collect();
    w.add(
        t(b"GLXF"),
        50,
        ChunkData::Raw(write_gl(order, 0x0303, 48, &refs).unwrap()),
    )
    .unwrap();
    let cps = |a: &[(i16, i16)]| -> Vec<u8> {
        a.iter()
            .flat_map(|&(m, x)| [le16(order, m), le16(order, x)].concat())
            .collect()
    };
    let f0 = [le32(order, -1), le32(order, ONE)].concat();
    let f1 = [le32(order, 0), le32(order, 2 * ONE)].concat();
    let v0 = cps(&[(0, 1), (1, 2), (-1, 0)]);
    let v1 = cps(&[(1, 0), (0, 1), (-1, 1)]);
    w.add(
        t(b"GGCL"),
        51,
        ChunkData::Raw(write_gg(order, 0x0303, 8, &[(&f0, &v0), (&f1, &v1)]).unwrap()),
    )
    .unwrap();
    let mut a = ByteWriter::new(order);
    hdr(&mut a);
    a.u32(tmpl::FACTN_STATIC);
    w.add(t(b"ACTN"), 52, ChunkData::Raw(a.into_vec())).unwrap();
    w.set_name(t(b"ACTN"), 52, "Wiggle").unwrap();
    w.add_child((t(b"ACTN"), 52u32), (t(b"GGCL"), 51u32), 0)
        .unwrap();
    w.add_child((t(b"ACTN"), 52u32), (t(b"GLXF"), 50u32), 0)
        .unwrap();

    let tm = (t(b"TMPL"), 1u32);
    w.add_child(tm, (t(b"GLPI"), 2u32), 0).unwrap();
    w.add_child(tm, (t(b"GLBS"), 3u32), 0).unwrap();
    w.add_child(tm, (t(b"GGCM"), 4u32), 0).unwrap();
    w.add_child(tm, (t(b"BMDL"), 10u32), 0).unwrap();
    w.add_child(tm, (t(b"BMDL"), 11u32), 1).unwrap();
    w.add_child(tm, (t(b"CMTL"), 40u32), 0).unwrap();
    w.add_child(tm, (t(b"CMTL"), 41u32), 1).unwrap();
    w.add_child(tm, (t(b"CMTL"), 42u32), 2).unwrap();
    w.add_child(tm, (t(b"ACTN"), 52u32), 0).unwrap();

    // A font with two glyphs.
    let mut f = ByteWriter::new(order);
    hdr(&mut f);
    f.i32(2).i32(ONE);
    for v in [ONE, 2 * ONE, ONE, ONE] {
        f.i32(v);
    }
    w.add(t(b"TDF "), 60, ChunkData::Raw(f.into_vec())).unwrap();
    w.set_loner(t(b"TDF "), 60, true).unwrap();
    w.add_child((t(b"TDF "), 60u32), (t(b"BMDL"), 10u32), b'A' as u32)
        .unwrap();
    w.finish().unwrap()
}

fn approx(a: [f32; 3], b: [f32; 3]) -> bool {
    a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-4)
}

#[test]
fn fixture_poses_hierarchically_in_both_byte_orders() {
    for order in [ByteOrder::Little, ByteOrder::Big] {
        let f = ChunkyFile::from_bytes(fixture(order)).unwrap();
        let tp = ActorTemplate::load(&f, 1u32).unwrap();
        assert_eq!(tp.name, "Widget");
        assert!(tp.is_prop());
        assert_eq!(tp.header.rest, [0, 0x4000, 0]);
        assert_eq!(tp.part_count(), 3);
        assert_eq!(tp.set_count, 2);
        assert_eq!(tp.costumes, vec![vec![0, 1], vec![2]]);
        assert_eq!(tp.actions.len(), 1);
        let a = &tp.actions[0];
        assert_eq!(a.name, "Wiggle");
        assert!(a.is_static());
        assert_eq!(a.cels.len(), 2);
        assert_eq!(a.cels[0].sound, u32::MAX);
        assert_eq!(a.wrap_cel(-1), Some(1));
        assert!(tp.is_accessory_set(1));
        assert!(!tp.is_accessory_set(0));

        // Cel 0: part0 = model chid 0 at T(1,0,0); part1 = model chid 1 at
        // S2·T(0,2,0) relative to part0; part2 = accessory at identity.
        let p = tp.pose(0, 0).unwrap();
        assert_eq!(p.len(), 3);
        let origin = |i: usize| p[i].world.transform_point(Vec3::ZERO).to_array();
        assert!(approx(origin(0), [1.0, 0.0, 0.0]));
        assert!(approx(origin(1), [1.0, 2.0, 0.0]));
        assert!(approx(origin(2), [1.0, 2.0, 0.0]));
        // A unit x step in part 2's space is 2 units in world (inherits S2).
        assert!(approx(
            p[2].world
                .transform_point(Vec3::new(1.0, 0.0, 0.0))
                .to_array(),
            [3.0, 2.0, 0.0]
        ));
        assert_eq!(p[0].model_chunk.number.0, 10);
        assert_eq!(p[1].model_chunk.number.0, 11);
        assert_eq!(
            p[2].model_chunk.number.0, 12,
            "accessory model from the CMTL"
        );
        // Default costume: cmid 0 -> MTRL 20 (textured) and 21; set 1 -> 24.
        let m0 = p[0].material.unwrap();
        assert_eq!(m0.cno.0, 20);
        assert!(m0.is_textured());
        assert_eq!(m0.texture.unwrap().number.0, 30);
        let tx = m0.texture_transform.unwrap();
        assert!(approx(
            [tx.apply([1.0, 1.0])[0], tx.apply([1.0, 1.0])[1], 0.0],
            [0.75, 1.0, 0.0]
        ));
        assert_eq!(p[1].material.unwrap().cno.0, 21);
        assert_eq!(p[2].material.unwrap().cno.0, 24);
        assert_eq!(p[1].material.unwrap().record.rgb(), [0xff, 0x80, 0]);

        // Second costume variant for set 0.
        let c = tp.costume_variant(1);
        let p = tp.pose_with(0, 1, &c, &Mat34::IDENTITY).unwrap();
        assert_eq!(p[0].material.unwrap().cno.0, 22);
        assert_eq!(p[1].material.unwrap().cno.0, 23);
        // Cel 1: part0 identity with model chid 1; part1 T(1,0,0).
        assert_eq!(p[0].model_chunk.number.0, 11);
        assert!(approx(
            p[1].world.transform_point(Vec3::ZERO).to_array(),
            [1.0, 0.0, 0.0]
        ));

        // Errors, not panics.
        assert!(tp.pose(5, 0).is_err());

        let m = Model::parse(&f.data_of(t(b"BMDL"), 11u32).unwrap()).unwrap();
        assert!(m.is_prepared());
        assert_eq!(m.vertices.len(), 3);
        assert_eq!(m.vertices[1].uv_f32(), [1.0, 0.0]);
        let m = Model::parse(&f.data_of(t(b"BMDL"), 10u32).unwrap()).unwrap();
        assert_eq!(m.bounds(), Some(([0.0; 3], [1.0, 1.0, 0.0])));
        assert!(approx(m.face_normals()[0], [0.0, 0.0, 1.0]));

        let font = tdf::Font::load(&f, 60u32).unwrap();
        assert_eq!(font.metrics.len(), 2);
        assert_eq!(font.metrics.size_of(1), Some((2.0, 1.0)));
        assert!(font.glyphs.contains_key(&65));
    }
}

#[test]
fn missing_ggcm_is_rebuilt_from_cmtls() {
    let f = ChunkyFile::from_bytes(fixture(ByteOrder::Little)).unwrap();
    // Rebuild the file without the GGCM chunk.
    let mut w2 = ChunkyWriter::new(t(b"CHMP"));
    for c in f.chunks() {
        if c.id.tag == t(b"GGCM") {
            continue;
        }
        w2.add(
            c.id.tag,
            c.id.number,
            ChunkData::Raw(f.data(c).unwrap().into_owned()),
        )
        .unwrap();
        if let Some(n) = &c.name {
            w2.set_name(c.id.tag, c.id.number, n).unwrap();
        }
    }
    for c in f.chunks() {
        for k in &c.kids {
            if k.id.tag != t(b"GGCM") {
                w2.add_child((c.id.tag, c.id.number), (k.id.tag, k.id.number), k.chid)
                    .unwrap();
            }
        }
        if c.ref_count == 0 {
            w2.set_loner(c.id.tag, c.id.number, true).unwrap();
        }
    }
    let f2 = ChunkyFile::from_bytes(w2.finish().unwrap()).unwrap();
    let tp = ActorTemplate::load(&f2, 1u32).unwrap();
    assert!(tp.costumes_rebuilt);
    assert_eq!(tp.costumes, vec![vec![0, 1], vec![2]]);
}

#[test]
fn cmtl_with_max_chid_does_not_overflow() {
    let order = ByteOrder::Little;
    let mut w = ChunkyWriter::new(t(b"CHMP"));
    let mut c = ByteWriter::new(order);
    hdr(&mut c);
    c.i32(0);
    w.add(t(b"CMTL"), 1, ChunkData::Raw(c.into_vec())).unwrap();
    w.set_loner(t(b"CMTL"), 1, true).unwrap();
    w.add(t(b"BMDL"), 2, ChunkData::Raw(model(order, 0, false)))
        .unwrap();
    w.add_child((t(b"CMTL"), 1u32), (t(b"BMDL"), 2u32), u32::MAX)
        .unwrap();
    let f = ChunkyFile::from_bytes(w.finish().unwrap()).unwrap();
    assert!(CustomMaterial::load(&f, 1u32).is_err());
}

#[test]
fn compose_rejects_cycles_and_bad_parents() {
    assert!(template::check_tree(&[-1, 0, 1]).is_ok());
    assert!(template::check_tree(&[1, 0]).is_err());
    assert!(template::check_tree(&[-1, 1]).is_err());
    assert!(template::check_tree(&[-1, 5]).is_err());
    assert!(template::check_tree(&[-2]).is_err());
    let w = template::compose(&[1, -1], &[Mat34::IDENTITY; 2], &Mat34::IDENTITY).unwrap();
    assert_eq!(w.len(), 2);
}

fn exercise_parsers(d: &[u8]) {
    let _ = Model::parse(d);
    let _ = mm_model::MaterialRecord::parse(d);
    let _ = TextureTransform::parse(d);
    let _ = mm_model::mtrl::parse_cmtl_header(d);
    let _ = tmpl::TemplateHeader::parse(d);
    let _ = tmpl::parse_action_header(d);
    let _ = tmpl::parse_cels(d);
    let _ = tmpl::parse_matrices(d);
    let _ = tmpl::parse_sound_tags(d);
    let _ = tmpl::parse_i16_list(d, "x");
    let _ = tmpl::parse_costume_lists(d);
    let _ = tdf::FontMetrics::parse(d);
}

fn exercise_file(bytes: Vec<u8>) {
    let Ok(f) = ChunkyFile::from_bytes(bytes) else {
        return;
    };
    for c in f.chunks() {
        if let Ok(d) = f.data(c) {
            exercise_parsers(&d);
        }
        let _ = Material::load(&f, c.id.number);
        let _ = CustomMaterial::load(&f, c.id.number);
        let _ = tdf::Font::load(&f, c.id.number);
        if let Ok(tp) = ActorTemplate::load(&f, c.id.number) {
            for a in 0..tp.actions.len() + 1 {
                for cel in -1..3 {
                    let _ = tp.pose(a, cel);
                    let _ = tp.pose_with(a, cel, &tp.costume_variant(1), &Mat34::IDENTITY);
                }
            }
            let _ = tp.is_accessory_set(0);
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn random_bytes_never_panic(d in proptest::collection::vec(any::<u8>(), 0..512)) {
        exercise_parsers(&d);
        let mut v = d.clone();
        if v.len() >= 2 { v[0] = 1; v[1] = 0; }
        exercise_parsers(&v);
    }

    #[test]
    fn mutated_fixture_never_panics(
        big in any::<bool>(),
        edits in proptest::collection::vec((any::<usize>(), any::<u8>()), 1..12),
    ) {
        let mut bytes = fixture(if big { ByteOrder::Big } else { ByteOrder::Little });
        let n = bytes.len();
        for (i, b) in edits {
            bytes[i % n] = b;
        }
        exercise_file(bytes);
    }

    #[test]
    fn truncated_model_never_panics(cut in 0usize..200, cver in any::<i16>(), cfac in any::<i16>()) {
        let mut m = model(ByteOrder::Little, 0, true);
        m[4..6].copy_from_slice(&cver.to_le_bytes());
        m[6..8].copy_from_slice(&cfac.to_le_bytes());
        m.truncate(cut.min(m.len()));
        let _ = Model::parse(&m);
    }
}

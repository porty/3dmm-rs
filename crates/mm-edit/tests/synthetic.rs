//! MovieDoc on a synthetic movie built with the encoders (no sample files needed).

mod common;

use mm_chunky::{ChunkId, ChunkyFile};
use mm_core::ChunkTag;
use mm_edit::{MovieDoc, SaveOptions, SceneSlot, StartKind, Thumb, semantic_diff};
use mm_movie::encode::Layout;
use mm_movie::file::tags;

fn file(b: &[u8]) -> ChunkyFile {
    ChunkyFile::from_bytes(b.to_vec()).unwrap()
}

#[test]
fn opens_lazily() {
    let bytes = common::synthetic();
    let mut doc = MovieDoc::open(bytes.clone()).unwrap();
    assert_eq!(doc.title(), "Synthetic");
    assert_eq!(doc.scene_count(), 2);
    assert_eq!(doc.roll_call().len(), 2);
    assert_eq!(doc.arid_lim(), 2);
    assert_eq!(doc.sounds().len(), 1);
    assert!(
        doc.scenes()
            .iter()
            .all(|s| matches!(s, SceneSlot::Stored(_)))
    );
    let info = doc.scene_info(1).unwrap();
    assert_eq!(
        (info.name.as_str(), info.first_frame, info.last_frame),
        ("Scene 1", 1, 10)
    );
    assert!(info.thumbnail.is_some());
    assert!(!doc.is_dirty());

    let s = doc.open_scene(0).unwrap();
    assert_eq!(s.actors.len(), 1);
    assert_eq!(s.tboxes.len(), 1);
    assert!(matches!(s.start[0].kind, StartKind::Actor(0)));
    assert_eq!(s.start[0].frame, 7);
    assert_eq!(s.actors[0].event_layout, Layout::Order(vec![2, 0, 3, 1]));
    assert!(s.tboxes[0].record.is_some());
    assert!(matches!(s.thumbnail, Thumb::Kept(_)));
    assert_eq!(s.extra_kids.len(), 1, "{:?}", s.extra_kids);
    assert_eq!(s.user_sounds().len(), 2);
    assert!(!doc.is_dirty(), "opening is not a change");
    assert!(doc.validate().is_empty(), "{:?}", doc.validate());
    // Untouched (opened but unchanged): byte-identical.
    assert_eq!(doc.to_bytes(&SaveOptions::default()).unwrap(), bytes);
}

#[test]
fn rewrites_in_retail_order() {
    let bytes = common::synthetic();
    let before = file(&bytes);
    let mut doc = MovieDoc::open(bytes.clone()).unwrap();
    doc.mark_scene_dirty(0).unwrap();
    doc.mark_scene_dirty(1).unwrap();
    let out = doc.to_bytes(&SaveOptions::default()).unwrap();
    let after = file(&out);
    assert!(common::canonical_layout(&after));
    assert_eq!(after.header().creator, ChunkTag::new(b"SOC "));

    // Only what retail's Save changes: the unused roll-call entry and the orphan MTRL go.
    let diffs = semantic_diff(&before, &after).unwrap();
    let text: Vec<String> = diffs.iter().map(|d| d.to_string()).collect();
    assert_eq!(diffs.len(), 2, "{text:#?}");
    assert!(
        text[0].starts_with("movie: 2 roll call entry vs 1"),
        "{text:#?}"
    );
    assert!(
        text[1].starts_with("(not reachable from MVIE)"),
        "{text:#?}"
    );

    // Chunk numbers: scene 0 was written while SCEN 0 and 1 existed (-> 2), scene 1 after
    // SCEN 0 was deleted (-> 0); each autosave wrote a new pair of GSTs.
    let mvie = after.chunks_with_tag(tags::MVIE).next().unwrap();
    let kids: Vec<(String, u32)> = mvie
        .kids
        .iter()
        .map(|k| (k.id.to_string(), k.chid.0))
        .collect();
    let id = |t: ChunkTag, n: u32| ChunkId::new(t, n).to_string();
    assert_eq!(
        kids,
        vec![
            (id(tags::GST, 0), 0),
            (id(tags::MSND, 0), 0),
            (id(tags::SCEN, 2), 0),
            (id(tags::GST, 1), 1),
            (id(tags::SCEN, 0), 1),
        ]
    );
    // The index's data area: the kept chunks first, then creation order.
    let order = common::index_data_order(&after);
    let tail: Vec<String> = order[order.len() - 6..]
        .iter()
        .map(|c| c.to_string())
        .collect();
    assert_eq!(
        tail,
        vec![
            id(tags::SCEN, 0),
            id(tags::GGFR, 0),
            id(tags::GGST, 0),
            id(tags::THUM, 0),
            id(tags::GST, 0),
            id(tags::GST, 1),
        ]
    );
    // The unknown child, the user sounds and the thumbnail survive.
    let scen = after.get(tags::SCEN, 2u32).unwrap();
    let kid_tags: Vec<String> = scen
        .kids
        .iter()
        .map(|k| format!("{}#{}", k.id.tag, k.chid.0))
        .collect();
    assert_eq!(
        kid_tags,
        [
            "ACTR#0", "GGFR#0", "MSND#0", "TBOX#0", "THUM#0", "GGST#1", "MSND#1", "ZZZZ#7"
        ]
    );
    // The stored rich text and the events' data order are written back unchanged.
    let rtxt = |f: &ChunkyFile| {
        f.chunks_with_tag(tags::RTXT)
            .map(|c| f.data(c).unwrap().into_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(rtxt(&before), rtxt(&after));
    let ggae = |f: &ChunkyFile| {
        f.chunks_with_tag(tags::GGAE)
            .map(|c| f.data(c).unwrap().into_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(ggae(&before), ggae(&after));

    // Reopened, an untouched save is the same file again.
    let again = MovieDoc::open(out.clone()).unwrap();
    assert_eq!(again.to_bytes(&SaveOptions::default()).unwrap(), out);
}

#[test]
fn rewriting_the_last_scene_twice_restores_it() {
    // A scene rewritten twice gets back the numbers it had (the lowest free ones while
    // the other copy exists), which is how the samples are checked against retail.
    let mut doc = MovieDoc::open(common::synthetic()).unwrap();
    doc.mark_scene_dirty(0).unwrap();
    doc.mark_scene_dirty(1).unwrap();
    let first = doc.save(&SaveOptions::default()).unwrap();
    for _ in 0..2 {
        doc.mark_scene_dirty(1).unwrap();
        doc.save(&SaveOptions::default()).unwrap();
    }
    assert_eq!(doc.to_bytes(&SaveOptions::default()).unwrap(), first);
}

#[test]
fn purges_unused_sounds_on_request() {
    let mut doc = MovieDoc::open(common::synthetic()).unwrap();
    // Every scene refers to the sound: nothing to purge.
    let kept = file(
        &doc.to_bytes(&SaveOptions {
            purge_unused_sounds: true,
        })
        .unwrap(),
    );
    assert_eq!(kept.chunks_with_tag(tags::MSND).count(), 1);
    // Rewrite both scenes without their sounds: the MSND is only the movie's.
    for i in 0..2 {
        let s = doc.open_scene(i).unwrap();
        s.frame
            .retain(|e| !matches!(e.kind, mm_movie::SceneEventKind::Sound(_)));
        for a in &mut s.actors {
            a.actor
                .events
                .retain(|e| !matches!(e.kind, mm_movie::ActorEventKind::Sound(_)));
        }
        s.set_dirty();
    }
    let plain = file(&doc.to_bytes(&SaveOptions::default()).unwrap());
    assert_eq!(plain.chunks_with_tag(tags::MSND).count(), 1);
    let purged = file(
        &doc.to_bytes(&SaveOptions {
            purge_unused_sounds: true,
        })
        .unwrap(),
    );
    assert_eq!(purged.chunks_with_tag(tags::MSND).count(), 0);
    assert_eq!(purged.chunks_with_tag(tags::WAVE).count(), 0);
}

#[test]
fn title_change_rewrites_only_movie_parts() {
    let bytes = common::synthetic();
    let mut doc = MovieDoc::open(bytes.clone()).unwrap();
    doc.set_title("Renamed");
    let out = file(&doc.to_bytes(&SaveOptions::default()).unwrap());
    let before = file(&bytes);
    let diffs = semantic_diff(&before, &out).unwrap();
    assert!(diffs.iter().any(|d| d.path == "movie / title"), "{diffs:?}");
    // Scenes keep their chunks.
    assert_eq!(
        out.chunks_with_tag(tags::SCEN)
            .map(|c| c.id)
            .collect::<Vec<_>>(),
        before
            .chunks_with_tag(tags::SCEN)
            .map(|c| c.id)
            .collect::<Vec<_>>()
    );
}

/// A hand-made scene with a stray `ACTR` and `TBOX` at chid 0 next to its own (which the
/// start events name): the rewrite renumbers its own actors and text boxes from 0, so
/// the strays move to free chids instead of sharing chid 0 with them.
#[test]
fn stray_actors_and_text_boxes_do_not_collide() {
    let mut cd = mm_chunky::ChunkyDoc::from_bytes(common::synthetic()).unwrap();
    let mvie = cd.ids().find(|id| id.tag == tags::MVIE).unwrap();
    let scen = cd
        .get(mvie)
        .unwrap()
        .kids
        .iter()
        .find(|k| k.id.tag == tags::SCEN && k.chid.0 == 0)
        .unwrap()
        .id;
    let strays = [
        ChunkId::new(tags::ACTR, mm_core::ChunkNumber(0x7000)),
        ChunkId::new(tags::TBOX, mm_core::ChunkNumber(0x7000)),
    ];
    for id in strays {
        cd.insert(id, mm_chunky::ChunkData::Raw(b"stray".to_vec()))
            .unwrap();
        cd.adopt_child(scen, id, 0u32).unwrap();
    }
    let bytes = cd.to_bytes().unwrap();
    let mut doc = MovieDoc::open(bytes.clone()).unwrap();
    let s = doc.open_scene(0).unwrap();
    assert_eq!((s.actors.len(), s.tboxes.len()), (1, 1));
    assert!(
        strays
            .iter()
            .all(|id| s.extra_kids.iter().any(|k| k.id == *id))
    );
    doc.mark_scene_dirty(0).unwrap();
    let out = doc.to_bytes(&SaveOptions::default()).unwrap();
    let f = file(&out);
    let m = mm_movie::MovieFile::parse(&f).unwrap();
    assert!(m.warnings.is_empty(), "{:?}", m.warnings);
    let before = mm_movie::MovieFile::parse(&file(&bytes)).unwrap();
    assert_eq!(m.scenes[0].actors.len(), 1);
    assert_eq!(m.scenes[0].actors[0].arid, before.scenes[0].actors[0].arid);
    assert_eq!(
        m.scenes[0].text_boxes[0].text,
        before.scenes[0].text_boxes[0].text
    );
    let new_scen = ChunkId::new(tags::SCEN, m.scenes[0].cno);
    for tag in [tags::ACTR, tags::TBOX] {
        let kids: Vec<_> = f
            .children(new_scen)
            .filter(|(c, _)| c.id.tag == tag)
            .map(|(c, chid)| (chid.0, c.id))
            .collect();
        assert_eq!(kids.len(), 2, "{kids:?}");
        assert_ne!(kids[0].0, kids[1].0, "two {tag:?} at one chid: {kids:?}");
        let stray = kids.iter().find(|(_, id)| strays.contains(id)).unwrap();
        assert_eq!(stray.0, 1, "the stray moves to the lowest free chid");
        assert_eq!(&*f.data_of(stray.1.tag, stray.1.number).unwrap(), b"stray");
    }
    // reopened, the moved strays are kept where they are
    let mut again = MovieDoc::open(out.clone()).unwrap();
    again.mark_scene_dirty(0).unwrap();
    let twice = file(&again.to_bytes(&SaveOptions::default()).unwrap());
    assert!(semantic_diff(&f, &twice).unwrap().is_empty());
}

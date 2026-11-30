//! Text boxes against the sample movies (editor milestone M6): boxes stored in the form
//! Kauai gives freshly typed text, rebuilt by the text operations; text edits on every
//! sample that undo exactly and play without new warnings. Needs `MM_MOVIES_DIR`
//! (playback also `MM_CONTENT_DIR`); skipped when unset.

mod common;

use mm_edit::text::{DEFAULT_FONT, DEFAULT_SIZE, normalize_text};
use mm_edit::{CharChange, Editor, MovieDoc, SaveOptions, StartKind, TextCommand, TextOp};
use mm_movie::encode::{Format, RichTextRecord};
use mm_movie::file::NFRM_INVALID;
use mm_movie::text::{Acr, Justify, ParaProps, RichText};

fn doc_bytes(doc: &MovieDoc) -> Vec<u8> {
    doc.to_bytes(&SaveOptions::default()).unwrap()
}

/// Whether the stored form is the fresh form (font arguments' `onn` aside, which is
/// the saving machine's font number; `from_rich_text` writes 0).
fn is_fresh(rec: &RichTextRecord) -> bool {
    let Ok(rt) = rec.to_rich_text() else {
        return false;
    };
    let Ok(mut fresh) = RichTextRecord::from_rich_text(&rt, Format::RETAIL) else {
        return false;
    };
    if let (Some(a), Some(b)) = (&mut fresh.args, &rec.args) {
        for (x, y) in a.entries.iter_mut().zip(&b.entries) {
            if let (
                Some(mm_movie::encode::PropArg::Font(x)),
                Some(mm_movie::encode::PropArg::Font(y)),
            ) = (x, y)
            {
                x.onn = y.onn;
            }
        }
        fresh.args.as_mut().unwrap().layout = b.layout.clone();
    }
    fresh == *rec
}

/// The operations that make `rt` in a new box, if the text operations can express it.
fn ops_for(rt: &RichText) -> Option<Vec<TextOp>> {
    if rt.default_font != DEFAULT_FONT
        || rt.default_size != DEFAULT_SIZE
        || normalize_text(&rt.text).ok()? != rt.text
    {
        return None;
    }
    let mut ops = vec![TextOp::Text {
        tbox: 0,
        range: None,
        text: rt.text.clone(),
    }];
    for r in &rt.runs {
        let p = &r.props;
        if p.offset != 0 || p.back != Acr::Clear {
            return None;
        }
        let range = Some(r.start..r.end);
        let mut add = |change| {
            ops.push(TextOp::Format {
                tbox: 0,
                range: range.clone(),
                change,
            })
        };
        if p.font != rt.default_font {
            add(CharChange::Font(p.font.clone()));
        }
        if p.size != rt.default_size {
            add(CharChange::Size(p.size));
        }
        if p.style != 0 {
            add(CharChange::Style(p.style));
        }
        if p.fore != Acr::BLACK {
            add(CharChange::Color(p.fore));
        }
    }
    for para in &rt.paragraphs {
        let d = ParaProps::default();
        let rest = ParaProps {
            justify: d.justify,
            ..para.props
        };
        if rest != d {
            return None;
        }
        if para.props.justify != Justify::Left {
            ops.push(TextOp::Align {
                tbox: 0,
                range: Some(para.start..para.start),
                justify: para.props.justify,
            });
        }
    }
    if rt.background != Acr::Clear {
        ops.push(TextOp::Background {
            tbox: 0,
            color: rt.background,
        });
    }
    Some(ops)
}

/// Every sample scene whose text boxes are all stored in the fresh form, its boxes
/// deleted and made again by the operations (new box with the width it was made with,
/// moved and resized, typed, formatted, aligned, coloured, hidden at its end): the
/// saved file is byte for byte the original's with the scene rewritten.
#[test]
fn sample_text_boxes_rebuild_byte_for_byte() {
    let Some(samples) = common::samples() else {
        return;
    };
    let (mut scenes, mut same, mut boxes, mut fresh_boxes, mut all_boxes) = (0, 0, 0, 0, 0);
    let mut differ = Vec::new();
    for (name, bytes) in &samples {
        let doc0 = MovieDoc::open(bytes.clone()).unwrap();
        'scene: for si in 0..doc0.scene_count() {
            let mut want = doc0.clone();
            let Ok(s) = want.open_scene(si) else { continue };
            if s.tboxes.is_empty() {
                continue;
            }
            all_boxes += s.tboxes.len();
            let s = s.clone();
            let fresh = s
                .tboxes
                .iter()
                .filter(|t| t.record.as_ref().is_some_and(is_fresh))
                .count();
            fresh_boxes += fresh;
            if fresh != s.tboxes.len()
                || !s
                    .tboxes
                    .iter()
                    .all(|t| t.extra_kids.is_empty() && t.rtxt_extra_kids.is_empty())
            {
                continue;
            }
            // In start-event order (FAddTboxCore appends).
            let order: Vec<usize> = s
                .start
                .iter()
                .filter_map(|e| match e.kind {
                    StartKind::TextBox(i) => Some(i),
                    _ => None,
                })
                .collect();
            let mut got = doc0.clone();
            {
                let g = got.scene_mut(si).unwrap();
                while !g.tboxes.is_empty() {
                    g.remove_text_box(0).unwrap();
                }
            }
            for &i in &order {
                let t = &s.tboxes[i].text_box;
                let Some(ops) = ops_for(&t.text) else {
                    continue 'scene;
                };
                let dw = t.text.default_width;
                let n = got.scene(si).unwrap().tboxes.len();
                let mut run = |frame: i32, op: TextOp| -> bool {
                    let op = match op {
                        TextOp::Text { range, text, .. } => TextOp::Text {
                            tbox: n,
                            range,
                            text,
                        },
                        TextOp::Format { range, change, .. } => TextOp::Format {
                            tbox: n,
                            range,
                            change,
                        },
                        TextOp::Align { range, justify, .. } => TextOp::Align {
                            tbox: n,
                            range,
                            justify,
                        },
                        TextOp::Background { color, .. } => TextOp::Background { tbox: n, color },
                        o => o,
                    };
                    got.text_op(si, frame, &op).is_ok()
                };
                let f = t.first_frame;
                if !run(
                    f,
                    TextOp::Add {
                        rect: [0, 0, dw + 10, 100],
                        story: t.story,
                    },
                ) || !run(
                    f,
                    TextOp::SetRect {
                        tbox: n,
                        rect: t.rect,
                    },
                ) {
                    continue 'scene;
                }
                for op in ops {
                    if !run(f, op) {
                        continue 'scene;
                    }
                }
                if t.end_frame != NFRM_INVALID && !run(t.end_frame, TextOp::Hide { tbox: n }) {
                    continue 'scene;
                }
            }
            let w = want.scene_mut(si).unwrap();
            for t in &mut w.tboxes {
                t.record = None;
            }
            // SEV.nfrm of a start event is uninitialised in retail; new ones store 0.
            for e in &mut w.start {
                if matches!(e.kind, StartKind::TextBox(_)) {
                    e.frame = 0;
                }
            }
            scenes += 1;
            boxes += s.tboxes.len();
            if doc_bytes(&want) == doc_bytes(&got) {
                same += 1;
            } else {
                differ.push(format!("{name} scene {si}"));
                if std::env::var_os("TXT_DEBUG").is_some() && differ.len() < 3 {
                    let (w, g) = (want.scene(si).unwrap(), got.scene(si).unwrap());
                    eprintln!("start {:?}\n      {:?}", w.start, g.start);
                    for (a, b) in w.tboxes.iter().zip(&g.tboxes) {
                        if a != b {
                            eprintln!("want {:?}\ngot  {:?}", a.text_box, b.text_box);
                        }
                    }
                }
            }
        }
    }
    eprintln!(
        "{fresh_boxes} of {all_boxes} text boxes stored in the fresh form; {same} of {scenes} \
         scenes with only such boxes ({boxes} boxes) rebuilt byte for byte; differ: {differ:?}"
    );
    assert!(scenes > 0);
    assert!(differ.is_empty());
}

/// Text edits on a scene of every sample with text boxes: each undoes and redoes by
/// bytes, the movie decodes, reopens unchanged, lays out and plays with no new
/// warnings, and undoes back to the original file.
#[test]
fn sample_text_edits_undo_save_and_play() {
    let Some(samples) = common::samples() else {
        return;
    };
    let lib = common::env_dir("MM_CONTENT_DIR").map(|d| mm_content::Library::open_dir(d).unwrap());
    let mut edited = 0;
    for (name, orig) in &samples {
        let mut ed = Editor::new(MovieDoc::open(orig.clone()).unwrap());
        let Some(si) = (0..ed.doc().scene_count()).find(|&i| {
            ed.doc_mut()
                .open_scene(i)
                .is_ok_and(|s| !s.tboxes.is_empty())
        }) else {
            continue;
        };
        let s = ed.doc().scene(si).unwrap().clone();
        let t = &s.tboxes[0].text_box;
        let f = t.first_frame.max(s.first_frame);
        let n = t.text.text.chars().count();
        let ops = [
            TextOp::Text {
                tbox: 0,
                range: Some(0..0),
                text: "New: ".into(),
            },
            TextOp::Format {
                tbox: 0,
                range: Some(0..5),
                change: CharChange::Style(1),
            },
            TextOp::Format {
                tbox: 0,
                range: None,
                change: CharChange::Size(18),
            },
            TextOp::Format {
                tbox: 0,
                range: Some(1..3),
                change: CharChange::Color(Acr::Index(35)),
            },
            TextOp::Format {
                tbox: 0,
                range: Some(2..4),
                change: CharChange::Font("Arial".into()),
            },
            TextOp::Align {
                tbox: 0,
                range: Some(0..1),
                justify: Justify::Center,
            },
            TextOp::SetRect {
                tbox: 0,
                rect: [10, 10, 300, 200],
            },
            TextOp::Story {
                tbox: 0,
                story: !t.story,
            },
            TextOp::Background {
                tbox: 0,
                color: Acr::Index(15),
            },
            TextOp::Text {
                tbox: 0,
                range: Some(n..n + 5),
                text: "\nThe end".into(),
            },
            TextOp::Add {
                rect: mm_edit::text::DEFAULT_RECT,
                story: true,
            },
            TextOp::Text {
                tbox: s.tboxes.len(),
                range: None,
                text: "Hello".into(),
            },
            TextOp::Hide {
                tbox: s.tboxes.len(),
            },
        ];
        for op in ops {
            let (before, depth) = (doc_bytes(ed.doc()), ed.undo_count());
            let what = format!("{name} scene {si} {op:?}");
            ed.run(&mut TextCommand::new(si, f, op))
                .unwrap_or_else(|e| panic!("{what}: {e}"));
            let after = doc_bytes(ed.doc());
            if ed.undo_count() == depth {
                assert!(after == before, "{what}: changed but not recorded");
                continue;
            }
            assert!(ed.undo());
            assert!(doc_bytes(ed.doc()) == before, "{what}: undo");
            assert!(ed.redo());
            assert!(doc_bytes(ed.doc()) == after, "{what}: redo");
            edited += 1;
        }
        let saved = doc_bytes(ed.doc());
        let (_, m) = mm_movie::MovieFile::from_bytes(saved.clone()).unwrap();
        assert!(m.warnings.is_empty(), "{name}: {:?}", m.warnings);
        let mut reopened = MovieDoc::open(saved.clone()).unwrap();
        assert!(doc_bytes(&reopened) == saved, "{name}: reopened");
        // What reads back is what was edited.
        let back = reopened.open_scene(si).unwrap();
        let mine = ed.doc().scene(si).unwrap();
        for (a, b) in back.tboxes.iter().zip(&mine.tboxes) {
            assert_eq!(a.text_box.text, b.text_box.text, "{name}");
            let _ = mm_movie::layout::layout(&a.text_box.text, a.text_box.text.default_width);
        }
        if let Some(lib) = &lib {
            let load = |b: &[u8]| {
                std::sync::Arc::new(mm_movie::Movie::load_bytes(lib, b.to_vec()).unwrap())
            };
            let (_, w0) = mm_edit::diff::playback_digests(load(orig));
            let (_, w) = mm_edit::diff::playback_digests(load(&saved));
            assert!(w <= w0, "{name}: {w} playback warnings (was {w0})");
        }
        while ed.undo() {}
        assert!(doc_bytes(ed.doc()) == *orig, "{name}: undoing everything");
    }
    eprintln!("{edited} text edits on the samples");
    assert!(edited > 0);
}

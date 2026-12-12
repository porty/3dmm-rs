//! Text box operations (editor milestone M6) on a new movie, without files: every
//! operation undoes and redoes to the same saved bytes, the saved text reads back as
//! edited, and the operations follow the retail functions they port.

use mm_core::Tag;
use mm_edit::text::{DEFAULT_FONT, DEFAULT_RECT, DEFAULT_SIZE};
use mm_edit::{
    BackgroundInfo, CharChange, Editor, MovieDoc, SaveOptions, SceneCommand, StartKind,
    TextCommand, TextOp, TypingCommand,
};
use mm_movie::encode::{Format, RichTextRecord};
use mm_movie::file::{NFRM_INVALID, tags};
use mm_movie::text::{Acr, Justify, style};

fn bytes(doc: &MovieDoc) -> Vec<u8> {
    doc.to_bytes(&SaveOptions::default()).unwrap()
}

fn run(ed: &mut Editor, op: TextOp, frame: i32) -> Option<usize> {
    let what = format!("{op:?}");
    let before = bytes(ed.doc());
    let mut c = TextCommand::new(0, frame, op);
    ed.run(&mut c).unwrap_or_else(|e| panic!("{what}: {e}"));
    let after = bytes(ed.doc());
    assert!(after != before, "{what}: nothing changed");
    assert!(ed.doc().validate().is_empty(), "{what}");
    assert!(ed.undo());
    assert!(bytes(ed.doc()) == before, "{what}: undo");
    assert!(ed.redo());
    assert!(bytes(ed.doc()) == after, "{what}: redo");
    c.tbox
}

#[test]
fn text_box_operations() {
    let mut ed = Editor::new(MovieDoc::new("Text").unwrap());
    ed.run(&mut SceneCommand::Add {
        at: 0,
        background: BackgroundInfo {
            tag: Tag::new(2, tags::BKGD, 0x10),
            name: "Somewhere".into(),
            cameras: 1,
            sound: None,
            products: Vec::new(),
        },
        camera: 0,
    })
    .unwrap();
    ed.run(&mut SceneCommand::Extend {
        scene: 0,
        frame: 30,
    })
    .unwrap();

    // MVIE::FInsTbox at frame 5: TBOX::PtboxNew + SetScen + FAddTboxCore.
    let t = run(
        &mut ed,
        TextOp::Add {
            rect: DEFAULT_RECT,
            story: false,
        },
        5,
    )
    .unwrap();
    {
        let s = ed.doc().scene(0).unwrap();
        assert!(matches!(
            s.start.last().unwrap().kind,
            StartKind::TextBox(0)
        ));
        let b = &s.tboxes[t].text_box;
        assert_eq!(
            (b.first_frame, b.end_frame, b.story),
            (5, NFRM_INVALID, false)
        );
        let rt = &b.text;
        assert_eq!(
            (
                rt.default_font.as_str(),
                rt.default_size,
                rt.default_width,
                rt.background
            ),
            (DEFAULT_FONT, DEFAULT_SIZE, 130, Acr::Clear)
        );
    }
    run(
        &mut ed,
        TextOp::Text {
            tbox: t,
            range: None,
            text: "Hello\nworld".into(),
        },
        5,
    );
    run(
        &mut ed,
        TextOp::Format {
            tbox: t,
            range: Some(0..5),
            change: CharChange::Style(style::BOLD | style::ITALIC),
        },
        5,
    );
    run(
        &mut ed,
        TextOp::Format {
            tbox: t,
            range: Some(7..12),
            change: CharChange::Size(24),
        },
        5,
    );
    run(
        &mut ed,
        TextOp::Format {
            tbox: t,
            range: Some(1..3),
            change: CharChange::Font("Arial".into()),
        },
        5,
    );
    run(
        &mut ed,
        TextOp::Format {
            tbox: t,
            range: None,
            change: CharChange::Color(Acr::Index(35)),
        },
        5,
    );
    run(
        &mut ed,
        TextOp::Align {
            tbox: t,
            range: Some(8..8),
            justify: Justify::Center,
        },
        5,
    );
    // Typing at the end takes the last character's formatting.
    run(
        &mut ed,
        TextOp::Text {
            tbox: t,
            range: Some(12..12),
            text: "!".into(),
        },
        5,
    );
    run(
        &mut ed,
        TextOp::Background {
            tbox: t,
            color: Acr::Index(15),
        },
        5,
    );
    run(
        &mut ed,
        TextOp::SetRect {
            tbox: t,
            rect: [10, 20, 400, 120],
        },
        5,
    );
    run(
        &mut ed,
        TextOp::Story {
            tbox: t,
            story: true,
        },
        5,
    );
    run(&mut ed, TextOp::Hide { tbox: t }, 20);
    run(&mut ed, TextOp::Show { tbox: t }, 25);
    {
        let s = ed.doc().scene(0).unwrap();
        let b = &s.tboxes[t].text_box;
        assert_eq!(b.text.text, "Hello\r\nworld!");
        assert_eq!((b.first_frame, b.end_frame, b.story), (5, 26, true));
        assert_eq!(b.text.default_width, 130, "dxpDef stays as made");
        let p: Vec<_> = b.text.paragraphs.iter().map(|p| p.props.justify).collect();
        assert_eq!(p, [Justify::Left, Justify::Center]);
        let last = b.text.runs.last().unwrap();
        assert_eq!((last.end, last.props.size), (13, 24));
        assert_eq!(b.text.runs[0].props.style, style::BOLD | style::ITALIC);
        assert_eq!(b.text.runs[1].props.font, "Arial");
        assert!(b.text.runs.iter().all(|r| r.props.fore == Acr::Index(35)));
    }
    // Saved, it reads back as edited, in the fresh form.
    let saved = bytes(ed.doc());
    let mut back = MovieDoc::open(saved.clone()).unwrap();
    let s = back.open_scene(0).unwrap();
    let mine = ed.doc().scene(0).unwrap();
    assert_eq!(s.tboxes[0].text_box.text, mine.tboxes[0].text_box.text);
    let rec = s.tboxes[0].record.clone().unwrap();
    assert_eq!(
        rec,
        RichTextRecord::from_rich_text(&rec.to_rich_text().unwrap(), Format::RETAIL).unwrap()
    );
    assert_eq!(bytes(&MovieDoc::open(saved.clone()).unwrap()), saved);

    // Refused: nothing recorded.
    let n = ed.undo_count();
    let bad = [
        TextOp::SetRect {
            tbox: t,
            rect: [0, 0, 20, 20],
        },
        TextOp::SetRect {
            tbox: t,
            rect: [500, 0, 600, 100],
        },
        TextOp::Text {
            tbox: t,
            range: None,
            text: "snow \u{2603}".into(),
        },
        TextOp::Text {
            tbox: t,
            range: Some(5..99),
            text: "x".into(),
        },
        TextOp::Format {
            tbox: t,
            range: None,
            change: CharChange::Size(1000),
        },
        TextOp::Story {
            tbox: 7,
            story: true,
        },
    ];
    for op in bad {
        assert!(
            ed.run(&mut TextCommand::new(0, 5, op.clone())).is_err(),
            "{op:?}"
        );
    }
    assert!(
        ed.run(&mut TextCommand::new(0, 40, TextOp::Hide { tbox: t }))
            .is_err()
    );
    // Nothing to change: nothing recorded.
    ed.run(&mut TextCommand::new(
        0,
        5,
        TextOp::Story {
            tbox: t,
            story: true,
        },
    ))
    .unwrap();
    ed.run(&mut TextCommand::new(
        0,
        5,
        TextOp::Text {
            tbox: t,
            range: Some(0..1),
            text: "H".into(),
        },
    ))
    .unwrap();
    assert_eq!(ed.undo_count(), n);

    // FHide at or before the first frame deletes the box; so does Delete.
    let t2 = run(
        &mut ed,
        TextOp::Add {
            rect: DEFAULT_RECT,
            story: true,
        },
        10,
    )
    .unwrap();
    assert_eq!(run(&mut ed, TextOp::Hide { tbox: t2 }, 10), None);
    assert_eq!(ed.doc().scene(0).unwrap().tboxes.len(), 1);
    assert_eq!(run(&mut ed, TextOp::Delete { tbox: t }, 10), None);
    assert!(ed.doc().scene(0).unwrap().tboxes.is_empty());
    while ed.undo_count() > 2 {
        assert!(ed.undo());
    }
    assert!(ed.doc().scene(0).unwrap().tboxes.is_empty());
}

/// A new movie with one 30-frame scene and an empty box 0 from frame 5.
fn empty_box() -> Editor {
    let mut ed = Editor::new(MovieDoc::new("Text").unwrap());
    ed.run(&mut SceneCommand::Add {
        at: 0,
        background: BackgroundInfo {
            tag: Tag::new(2, tags::BKGD, 0x10),
            name: "Somewhere".into(),
            cameras: 1,
            sound: None,
            products: Vec::new(),
        },
        camera: 0,
    })
    .unwrap();
    ed.run(&mut SceneCommand::Extend {
        scene: 0,
        frame: 30,
    })
    .unwrap();
    run(
        &mut ed,
        TextOp::Add {
            rect: DEFAULT_RECT,
            story: true,
        },
        5,
    );
    ed
}

fn op(ed: &mut Editor, op: TextOp) -> mm_core::Result<()> {
    ed.run(&mut TextCommand::new(0, 5, op)).map(|_| ())
}

fn text(ed: &mut Editor, range: Option<std::ops::Range<usize>>, t: &str) {
    op(
        ed,
        TextOp::Text {
            tbox: 0,
            range,
            text: t.into(),
        },
    )
    .unwrap();
}

fn rt(ed: &Editor) -> mm_movie::text::RichText {
    ed.doc().scene(0).unwrap().tboxes[0].text_box.text.clone()
}

/// The size of character `i`.
fn size_at(ed: &Editor, i: usize) -> i32 {
    let rt = rt(ed);
    rt.runs
        .iter()
        .find(|r| (r.start..r.end).contains(&i))
        .map_or(rt.default_size, |r| r.props.size)
}

#[test]
fn typing_takes_fetch_chp_sel_formatting() {
    let mut ed = empty_box();
    // "ab\r\ncd": a is 20, b 30, c 40, d 50.
    text(&mut ed, None, "ab\ncd");
    for (r, z) in [(0..1, 20), (1..2, 30), (4..5, 40), (5..6, 50)] {
        op(
            &mut ed,
            TextOp::Format {
                tbox: 0,
                range: Some(r),
                change: CharChange::Size(z),
            },
        )
        .unwrap();
    }
    // A non-empty range takes its first character's (not the one before it).
    text(&mut ed, Some(1..2), "B");
    assert_eq!(size_at(&ed, 1), 30);
    // At the start of a non-empty paragraph: the following character's.
    text(&mut ed, Some(4..4), "x");
    assert_eq!(rt(&ed).text, "aB\r\nxcd");
    assert_eq!(size_at(&ed, 4), 40);
    // In the middle: the preceding one's.
    text(&mut ed, Some(6..6), "y");
    assert_eq!(size_at(&ed, 6), 40);
    // At the end: the preceding one's.
    text(&mut ed, Some(8..8), "z");
    assert_eq!(size_at(&ed, 8), 50);
    // At the start of an empty paragraph (before its mark): the preceding one's.
    text(&mut ed, Some(2..2), "\n");
    assert_eq!(rt(&ed).text, "aB\r\n\r\nxcydz");
    text(&mut ed, Some(4..4), "q");
    assert_eq!(size_at(&ed, 4), size_at(&ed, 3));
}

#[test]
fn formatting_an_empty_box_applies_to_typing() {
    let mut ed = empty_box();
    for c in [
        CharChange::Font("Arial".into()),
        CharChange::Size(30),
        CharChange::Style(style::BOLD),
        CharChange::Color(Acr::Index(35)),
    ] {
        let n = ed.undo_count();
        op(
            &mut ed,
            TextOp::Format {
                tbox: 0,
                range: None,
                change: c,
            },
        )
        .unwrap();
        assert_eq!(ed.undo_count(), n + 1, "recorded and undoable");
    }
    // The font and size are the empty document's defaults, which are saved.
    let saved = MovieDoc::open(bytes(ed.doc())).unwrap();
    let mut saved = saved;
    let b = &saved.open_scene(0).unwrap().tboxes[0].text_box.text;
    assert_eq!((b.default_font.as_str(), b.default_size), ("Arial", 30));
    text(&mut ed, None, "Hi");
    let r = rt(&ed);
    assert_eq!(r.runs.len(), 1, "{:?}", r.runs);
    let p = &r.runs[0].props;
    assert_eq!(
        (p.font.as_str(), p.size, p.style, p.fore),
        ("Arial", 30, style::BOLD, Acr::Index(35))
    );
    // Saved and reopened, the text keeps them.
    let mut back = MovieDoc::open(bytes(ed.doc())).unwrap();
    assert_eq!(back.open_scene(0).unwrap().tboxes[0].text_box.text, r);
    // Undo back to empty restores the insertion formatting too.
    assert!(ed.undo());
    text(&mut ed, None, "Hi");
    assert_eq!(rt(&ed), r);
}

/// `TXRG::FApplyChp` at an insertion point changes no characters: text typed there takes
/// the formatting; and a box emptied keeps the formatting of what was deleted.
#[test]
fn formatting_an_insertion_point() {
    let mut ed = empty_box();
    text(&mut ed, None, "abc");
    let before = rt(&ed);
    op(
        &mut ed,
        TextOp::Format {
            tbox: 0,
            range: Some(1..1),
            change: CharChange::Size(30),
        },
    )
    .unwrap();
    assert_eq!(rt(&ed), before, "no character changed");
    text(&mut ed, Some(1..1), "X");
    assert_eq!(rt(&ed).text, "aXbc");
    assert_eq!(size_at(&ed, 1), 30);
    assert_eq!(size_at(&ed, 0), DEFAULT_SIZE);
    assert_eq!(size_at(&ed, 2), DEFAULT_SIZE);
    // Elsewhere the insertion formatting doesn't apply.
    op(
        &mut ed,
        TextOp::Format {
            tbox: 0,
            range: Some(0..0),
            change: CharChange::Size(40),
        },
    )
    .unwrap();
    text(&mut ed, Some(4..4), "Y");
    assert_eq!(size_at(&ed, 4), DEFAULT_SIZE);
    // Everything bold, then all deleted: typing again is bold.
    op(
        &mut ed,
        TextOp::Format {
            tbox: 0,
            range: None,
            change: CharChange::Style(style::BOLD),
        },
    )
    .unwrap();
    text(&mut ed, None, "");
    assert_eq!(rt(&ed).text, "");
    text(&mut ed, None, "Hi");
    assert!(rt(&ed).runs.iter().all(|r| r.props.style == style::BOLD));
}

/// Several typing edits are one step, and the characters between them keep their
/// formatting.
#[test]
fn typing_in_several_places() {
    let mut ed = empty_box();
    text(&mut ed, None, "one two three");
    op(
        &mut ed,
        TextOp::Format {
            tbox: 0,
            range: Some(4..7),
            change: CharChange::Size(30),
        },
    )
    .unwrap();
    let n = ed.undo_count();
    ed.run(&mut TypingCommand {
        scene: 0,
        frame: 5,
        tbox: 0,
        edits: vec![(0..3, "1".into()), (8..13, "3!".into())],
    })
    .unwrap();
    assert_eq!(ed.undo_count(), n + 1);
    assert_eq!(ed.undo_label(), Some("Typing"));
    assert_eq!(rt(&ed).text, "1 two 3!");
    assert_eq!((size_at(&ed, 2), size_at(&ed, 4)), (30, 30));
    assert_eq!(size_at(&ed, 6), DEFAULT_SIZE);
    // Overlapping edits are refused, leaving the text alone.
    assert!(
        ed.run(&mut TypingCommand {
            scene: 0,
            frame: 5,
            tbox: 0,
            edits: vec![(0..3, "a".into()), (2..4, "b".into())],
        })
        .is_err()
    );
    assert_eq!(rt(&ed).text, "1 two 3!");
    assert!(ed.undo());
    assert_eq!(rt(&ed).text, "one two three");
}

/// A typing step's length limit is on the text it leaves: an insertion at the end with a
/// deletion before it fits a box that is full, one that grows the text past the limit
/// doesn't (and changes nothing).
#[test]
fn typing_checks_the_resulting_length() {
    let mut ed = empty_box();
    let max = mm_edit::text::MAX_TEXT;
    let full = "x".repeat(max);
    text(&mut ed, None, &full);
    let typing = |edits| TypingCommand {
        scene: 0,
        frame: 5,
        tbox: 0,
        edits,
    };
    ed.run(&mut typing(vec![
        (0..3, "".into()),
        (max..max, "end".into()),
    ]))
    .unwrap();
    let t = &rt(&ed).text;
    assert_eq!(t.len(), max);
    assert!(t.ends_with("xend"));
    let e = ed
        .run(&mut typing(vec![
            (0..1, "".into()),
            (max..max, "!!".into()),
        ]))
        .unwrap_err()
        .to_string();
    assert!(e.contains("longer"), "{e}");
    assert!(rt(&ed).text.ends_with("xend"));
    assert_eq!(rt(&ed).text.len(), max);
}

#[test]
fn text_edits_are_checked() {
    let mut ed = empty_box();
    text(&mut ed, None, "ab\ncd");
    // A range ending or starting inside CR LF takes the whole mark.
    text(&mut ed, Some(3..3), "X");
    assert_eq!(rt(&ed).text, "abX\r\ncd");
    text(&mut ed, Some(4..4), "Y");
    assert_eq!(rt(&ed).text, "abXY\r\ncd");
    text(&mut ed, Some(0..5), "");
    assert_eq!(rt(&ed).text, "cd");
    let n = ed.undo_count();
    let t = |range, text: &str| TextOp::Text {
        tbox: 0,
        range,
        text: text.into(),
    };
    // Control characters other than tab and line breaks.
    assert!(op(&mut ed, t(None, "a\u{7}b")).is_err());
    assert!(op(&mut ed, t(None, "a\u{0}b")).is_err());
    op(&mut ed, t(None, "a\tb")).unwrap();
    // The resulting length, not just the new text's.
    let half = "x".repeat(mm_edit::text::MAX_TEXT / 2 + 1);
    op(&mut ed, t(None, &half)).unwrap();
    let e = op(&mut ed, t(Some(0..0), &half)).unwrap_err().to_string();
    assert!(e.contains("longer"), "{e}");
    assert_eq!(rt(&ed).text.len(), half.len());
    assert_eq!(ed.undo_count(), n + 2);
    // Rectangles far off the stage, without overflowing.
    for rect in [
        [i32::MIN, 0, i32::MAX, 100],
        [0, i32::MIN, 100, i32::MAX],
        [-5, 0, 100, 100],
        [100, 100, 10, 10],
        [0, 0, 545, 100],
    ] {
        assert!(op(&mut ed, TextOp::SetRect { tbox: 0, rect }).is_err());
        assert!(
            ed.run(&mut TextCommand::new(
                0,
                5,
                TextOp::Add { rect, story: true }
            ))
            .is_err()
        );
    }
    op(
        &mut ed,
        TextOp::SetRect {
            tbox: 0,
            rect: [0, 0, 544, 306],
        },
    )
    .unwrap();
    // Font sizes: FIn(dypFont, 4, 256).
    let size = |z| TextOp::Format {
        tbox: 0,
        range: None,
        change: CharChange::Size(z),
    };
    assert!(op(&mut ed, size(256)).is_err());
    assert!(op(&mut ed, size(3)).is_err());
    op(&mut ed, size(255)).unwrap();
    op(&mut ed, size(4)).unwrap();
}

#[test]
fn show_at_the_hide_frame_is_reported() {
    let mut ed = empty_box();
    ed.run(&mut TextCommand::new(0, 20, TextOp::Hide { tbox: 0 }))
        .unwrap();
    let n = ed.undo_count();
    let e = ed
        .run(&mut TextCommand::new(0, 20, TextOp::Show { tbox: 0 }))
        .unwrap_err()
        .to_string();
    assert!(e.contains("already hidden from frame 20"), "{e}");
    assert_eq!(ed.undo_count(), n);
    ed.run(&mut TextCommand::new(0, 21, TextOp::Show { tbox: 0 }))
        .unwrap();
    let b = &ed.doc().scene(0).unwrap().tboxes[0].text_box;
    assert_eq!((b.first_frame, b.end_frame), (5, 22));
}

/// A save that finishes after more edits marks the state it wrote: undoing back to it is
/// unmodified, wherever it is in the history (undo or redo side); a state that left the
/// history (a new step after undoing it) leaves the document modified.
#[test]
fn save_points_mark_the_state_written() {
    let mut ed = empty_box();
    text(&mut ed, None, "a");
    let p1 = ed.save_point();
    text(&mut ed, None, "b");
    ed.mark_saved_at(p1);
    assert!(ed.is_modified(), "the edit after the save point");
    assert!(ed.undo());
    assert!(!ed.is_modified());
    assert!(ed.redo());
    assert!(ed.is_modified());
    // On the redo side.
    let p2 = ed.save_point();
    assert!(ed.undo());
    ed.mark_saved_at(p2);
    assert!(ed.is_modified());
    assert!(ed.redo());
    assert!(!ed.is_modified());
    // The current state.
    text(&mut ed, None, "c");
    ed.mark_saved_at(ed.save_point());
    assert!(!ed.is_modified());
    // A state no longer in the history.
    let p3 = ed.save_point();
    assert!(ed.undo());
    text(&mut ed, None, "d");
    ed.mark_saved_at(p3);
    assert!(ed.is_modified());
    assert!(ed.undo());
    assert!(ed.is_modified());
}

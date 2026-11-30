//! Text box operations (editor milestone M6) on a new movie, without files: every
//! operation undoes and redoes to the same saved bytes, the saved text reads back as
//! edited, and the operations follow the retail functions they port.

use mm_core::Tag;
use mm_edit::text::{DEFAULT_FONT, DEFAULT_RECT, DEFAULT_SIZE};
use mm_edit::{
    BackgroundInfo, CharChange, Editor, MovieDoc, SaveOptions, SceneCommand, StartKind,
    TextCommand, TextOp,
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

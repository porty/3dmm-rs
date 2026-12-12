//! Content packs and the movie's source list: what an edit may register, and which pack a
//! number means. The packs here are copies of the retail content under other names, so
//! this needs `MM_CONTENT_DIR` (skipped when unset; the source list alone is tested
//! without).

mod common;

use std::sync::Arc;

use mm_chunky::{ChunkData, ChunkId, ChunkyDoc, ChunkyFile};
use mm_content::{EntryKind, Library};
use mm_core::stn::Osk;
use mm_core::{ByteOrder, Tag};
use mm_edit::{
    ActorCommand, ActorEnv, ActorOp, BackgroundInfo, Clip, Command, Costume, Editor, MovieDoc,
    PasteCommand, Place, SaveOptions, SceneCommand, SoundCommand, SoundOp, SoundTarget,
    TextTemplate,
};
use mm_movie::file::tags;

/// The number both packs are registered under.
const SID: i32 = 345;

fn bytes(doc: &MovieDoc) -> Vec<u8> {
    doc.to_bytes(&SaveOptions::default()).unwrap()
}

/// The retail content's files.
fn retail_files() -> Option<Vec<(String, Vec<u8>)>> {
    let Some(dir) = common::env_dir("MM_CONTENT_DIR") else {
        eprintln!("MM_CONTENT_DIR not set (absolute); skipping");
        return None;
    };
    let names = [
        "tmpls.3cn",
        "bkgds.3cn",
        "mtrls.3cn",
        "snds.3cn",
        "tdfs.3cn",
    ];
    let read = |n: &str| Some(std::fs::read(common::file_ci(&dir, n)?).unwrap());
    names
        .iter()
        .map(|n| Some((n.to_string(), read(n)?)))
        .collect()
}

/// `files` as a product in directory `dir`, registered as `title`.
fn pack(files: &[(String, Vec<u8>)], dir: &str, title: &str) -> Library {
    let mut v: Vec<_> = (files.iter())
        .map(|(n, b)| (format!("{dir}/{n}"), b.clone()))
        .collect();
    v.push((
        format!("{dir}/products.tsv"),
        format!("{SID}\t{title}\n").into_bytes(),
    ));
    let lib = Library::from_files(v).unwrap();
    assert_eq!(lib.products()[0].sid, SID);
    lib
}

/// One of each kind of content of product `sid`.
struct Kinds {
    actor: Tag,
    background: Tag,
    material: Tag,
    font: Tag,
    sound: Tag,
}

fn kinds(lib: &Library, sid: i32) -> Kinds {
    let first = |k| {
        (lib.entries_of(k).map(|e| e.tag))
            .find(|t| t.sid == sid)
            .unwrap()
    };
    let sound = (lib.entries_of(EntryKind::Sound).map(|e| e.tag))
        .find(|t| {
            t.sid == sid
                && mm_edit::find_sound(lib, &t.cno.to_string()).is_ok()
                && lib.resolve(t).unwrap().is_some_and(|r| {
                    let c = r.chunk().unwrap();
                    mm_movie::SoundInfo::from_chunk(&r.file, c)
                        .is_ok_and(|i| i.sty == mm_movie::file::SoundType::Effect)
                })
        })
        .unwrap();
    Kinds {
        actor: first(EntryKind::Actor),
        background: first(EntryKind::Background),
        material: first(EntryKind::Material),
        font: first(EntryKind::Font),
        sound,
    }
}

fn add_sound(env: &ActorEnv<'_>, sound: Tag, target: SoundTarget) -> impl Command {
    SoundCommand::new(
        Some(env),
        0,
        1,
        SoundOp::Add {
            target,
            sound,
            looping: false,
            queue: false,
            volume: None,
            sty: None,
        },
    )
}

/// A movie with a scene, an actor (arid 0) and a 3-D text (arid 1), all of `k`.
fn movie(env: &ActorEnv<'_>, k: &Kinds) -> Editor {
    let mut ed = Editor::new(MovieDoc::new("packs").unwrap());
    ed.run(&mut SceneCommand::Add {
        at: 0,
        background: BackgroundInfo::from_library(env.library(), k.background).unwrap(),
        camera: 0,
    })
    .unwrap();
    let place = Place::default();
    for op in [
        ActorOp::Add {
            template: k.actor,
            place,
        },
        ActorOp::AddText {
            text: TextTemplate {
                text: "Text".into(),
                shape: 0,
                font: k.font,
            },
            material: Some(k.material),
            place,
        },
    ] {
        ed.run(&mut ActorCommand::new(env, 0, 1, op)).unwrap();
    }
    ed
}

/// Every way to bring content of `k` into a movie made by [`movie`].
fn additions<'e, 'l>(env: &'e ActorEnv<'l>, k: &Kinds) -> Vec<(&'static str, Box<dyn Command + 'e>)>
where
    'l: 'e,
{
    let background = || BackgroundInfo::from_library(env.library(), k.background).unwrap();
    let place = Place::default();
    let edit = |font, material| ActorOp::EditText {
        arid: 1,
        text: None,
        shape: None,
        font,
        material,
    };
    let text = |material| ActorOp::AddText {
        text: TextTemplate {
            text: "More".into(),
            shape: 0,
            font: k.font,
        },
        material,
        place,
    };
    let actor = |op| Box::new(ActorCommand::new(env, 0, 1, op)) as Box<dyn Command + 'e>;
    let costume = ActorOp::Costume {
        arid: 0,
        costume: Costume::Generic {
            set: 0,
            material: k.material,
        },
    };
    let on_actor = SoundTarget::Actor {
        arid: 0,
        motion_match: false,
    };
    vec![
        (
            "actor",
            actor(ActorOp::Add {
                template: k.actor,
                place,
            }),
        ),
        ("text", actor(text(None))),
        ("text and material", actor(text(Some(k.material)))),
        ("font", actor(edit(Some(k.font), None))),
        ("material of a text", actor(edit(None, Some(k.material)))),
        ("costume", actor(costume)),
        (
            "scene sound",
            Box::new(add_sound(env, k.sound, SoundTarget::Scene)),
        ),
        ("actor sound", Box::new(add_sound(env, k.sound, on_actor))),
        (
            "scene",
            Box::new(SceneCommand::Add {
                at: 1,
                background: background(),
                camera: 0,
            }),
        ),
        (
            "background",
            Box::new(SceneCommand::SetBackground {
                scene: 0,
                background: background(),
                frame: 1,
            }),
        ),
    ]
}

/// `cmd` is refused with a message that has every one of `says`, and changes nothing.
fn refused(ed: &mut Editor, what: &str, cmd: &mut dyn Command, says: &[&str]) {
    let (before, steps) = (bytes(ed.doc()), ed.undo_count());
    let sources = ed.doc().sources().to_vec();
    match ed.run(cmd) {
        Ok(_) => panic!("{what}: taken"),
        Err(e) => {
            for s in says {
                assert!(e.to_string().contains(s), "{what}: {e}");
            }
        }
    }
    assert_eq!(ed.doc().sources(), sources, "{what}");
    assert!(bytes(ed.doc()) == before, "{what}: changed");
    assert_eq!(ed.undo_count(), steps, "{what}");
}

/// A pack under the number the movie uses for another one: nothing of it goes in (its
/// tags would mean the other's content), and what is the movie's own still does.
#[test]
fn a_number_means_one_pack() {
    let Some(files) = retail_files() else { return };
    let (a, b) = (
        pack(&files, "PACKA", "Pack A/PACKA"),
        pack(&files, "PACKB", "Pack B/PACKB"),
    );
    let retail = |p: &Library| {
        let mut v = files.clone();
        for f in &mut v {
            f.0 = format!("3DMOVIE/{}", f.0);
        }
        let mut lib = Library::from_files(v).unwrap();
        lib.merge(p.clone());
        lib
    };
    // Made where B has the number; then in a library where A does.
    let lib_b = retail(&b);
    let env_b = ActorEnv::new(&lib_b).unwrap();
    let mut ed = movie(&env_b, &kinds(&lib_b, SID));
    let named = |ed: &Editor| ed.doc().sources().contains(&(SID, "Pack B/PACKB".into()));
    assert!(named(&ed), "{:?}", ed.doc().sources());

    let mut lib = retail(&a);
    lib.merge(b.clone());
    let own = lib.products()[2].sid;
    assert_ne!(own, SID);
    let env = ActorEnv::new(&lib).unwrap();
    let both = ["Pack A", "Pack B"];
    for (what, mut cmd) in additions(&env, &kinds(&lib, SID)) {
        refused(&mut ed, what, &mut *cmd, &both);
    }
    // Copied from a movie made with A, an actor, a scene and each of their parts.
    let other = movie(&env, &kinds(&lib, SID));
    let clips = [
        (
            "pasted actor",
            other.doc().copy_actor(&env, 0, 1, 0, false, false),
        ),
        (
            "pasted text",
            other.doc().copy_actor(&env, 0, 1, 1, false, false),
        ),
        ("pasted scene", other.doc().copy_scene(Some(&env), 0)),
    ];
    for (what, clip) in clips {
        let clip = clip.unwrap();
        refused(
            &mut ed,
            what,
            &mut PasteCommand::new(Some(&env), 0, 1, clip.clone()),
            &both,
        );
        // Nor without the content, where only the names tell.
        if matches!(clip, Clip::Scene(_)) {
            refused(
                &mut ed,
                what,
                &mut PasteCommand::new(None, 0, 1, clip),
                &both,
            );
        }
    }

    // The same content in pack B, under the number it has here; retail content; and the
    // movie's own actors, scenes and texts.
    let fresh = ed.clone();
    for sid in [own, 2] {
        for (what, mut cmd) in additions(&env, &kinds(&lib, sid)) {
            let mut ed = fresh.clone();
            ed.run(&mut *cmd)
                .unwrap_or_else(|e| panic!("{what} of {sid}: {e}"));
            bytes(ed.doc());
        }
    }
    for i in [0, 1] {
        let mut ed = fresh.clone();
        let clip = ed.doc().copy_actor(&env, 0, 1, i, false, false).unwrap();
        ed.run(&mut PasteCommand::new(Some(&env), 0, 1, clip))
            .unwrap();
    }
    let mut ed = fresh.clone();
    let clip = ed.doc().copy_scene(Some(&env), 0).unwrap();
    ed.run(&mut PasteCommand::new(Some(&env), 1, 1, clip))
        .unwrap();
    ed.run(&mut SceneCommand::Add {
        at: 2,
        background: BackgroundInfo::from_library(&lib, kinds(&lib, 2).background).unwrap(),
        camera: 0,
    })
    .unwrap();
    ed.run(&mut ActorCommand::new(
        &env,
        2,
        1,
        ActorOp::AddFromRollCall {
            arid: 0,
            place: Place::default(),
        },
    ))
    .unwrap();
    let retyped = ActorOp::EditText {
        arid: 1,
        text: Some("Again".into()),
        shape: None,
        font: None,
        material: None,
    };
    ed.run(&mut ActorCommand::new(&env, 0, 1, retyped)).unwrap();
    assert!(named(&ed));

    // Another name for the same pack: the movie's is its short one, or its folder's.
    for title in ["Pack B, second printing/PACKB", "pack b/other"] {
        let mut lib = retail(&pack(&files, "PACKB", title));
        assert!(lib.register(SID, title));
        let env = ActorEnv::new(&lib).unwrap();
        let mut ed = fresh.clone();
        for (what, mut cmd) in additions(&env, &kinds(&lib, SID)).into_iter().take(1) {
            ed.run(&mut *cmd).unwrap_or_else(|e| panic!("{what}: {e}"));
        }
    }
}

/// A pack whose name a movie can't hold: its content is refused, with what to do, instead
/// of making a movie that can't be saved.
#[test]
fn a_name_no_movie_can_hold() {
    let Some(files) = retail_files() else { return };
    let long = format!("{}/PACKA", "x".repeat(300));
    for title in ["音楽/MUSIC", long.as_str()] {
        let mut v: Vec<_> = (files.iter())
            .map(|(n, b)| (format!("3DMOVIE/{n}"), b.clone()))
            .collect();
        v.sort();
        let mut lib = Library::from_files(v).unwrap();
        lib.merge(pack(&files, "PACKA", title));
        let env = ActorEnv::new(&lib).unwrap();
        let mut ed = movie(&env, &kinds(&lib, 2));
        for (what, mut cmd) in additions(&env, &kinds(&lib, SID)) {
            refused(&mut ed, what, &mut *cmd, &["products.tsv"]);
        }
    }
}

/// A movie that names a pack in Unicode (no 3D Movie Maker wrote it, but the format
/// allows it, and it opens): it can be edited and saved, its source list as it was.
#[test]
fn a_unicode_source_list_is_kept() {
    let doc = MovieDoc::new("unicode").unwrap();
    let file = ChunkyFile::from_bytes(bytes(&doc)).unwrap();
    let mvie = file.chunks_with_tag(tags::MVIE).next().unwrap().id;
    let gst: ChunkId = file
        .child_by_chid(mvie, mm_core::ChildId(1), tags::GST)
        .unwrap()
        .id;
    let names = [(2, "3D Movie Maker/3DMovie"), (SID, "音楽/MUSIC")];
    let sids = names.map(|(s, _)| i32::to_le_bytes(s));
    let rows: Vec<(&str, &[u8])> = (names.iter().zip(&sids))
        .map(|((_, n), s)| (*n, &s[..]))
        .collect();
    let mut chunks = ChunkyDoc::from_file(&file);
    let data = mm_chunky::group::write_gst(ByteOrder::Little, Osk::UniWin, 4, &rows).unwrap();
    chunks.replace_data(gst, ChunkData::Raw(data)).unwrap();

    let mut ed = Editor::new(MovieDoc::open(chunks.to_bytes().unwrap()).unwrap());
    let sources = ed.doc().sources().to_vec();
    assert_eq!(sources[1], (SID, "音楽/MUSIC".to_string()));
    ed.run(&mut SceneCommand::Title("another".into())).unwrap();
    let saved = ed.doc().to_bytes(&SaveOptions::default()).unwrap();
    let again = MovieDoc::open(saved).unwrap();
    assert_eq!((again.title(), again.sources()), ("another", &sources[..]));
}

/// One env for two movies that bind a number to different packs: each has its own pack's
/// templates and cameras.
#[test]
fn an_env_reads_each_movies_own_pack() {
    let Some(files) = retail_files() else { return };
    let (a, b) = (
        pack(&files, "PACKA", "Pack A/PACKA"),
        pack(&files, "PACKB", "Pack B/PACKB"),
    );
    let of = |lib: &Library| {
        let env = ActorEnv::new(lib).unwrap();
        MovieDoc::open(bytes(movie(&env, &kinds(lib, SID)).doc())).unwrap()
    };
    let (doc_a, doc_b) = (of(&a), of(&b));
    let mut lib = a.clone();
    lib.merge(b);
    let env = ActorEnv::new(&lib).unwrap();
    let tag = kinds(&lib, SID).actor;
    for _ in 0..2 {
        for (doc, i) in [(&doc_a, 0), (&doc_b, 1)] {
            let body = env.body(doc, &tag).unwrap();
            let own = lib.products()[i].file("tmpls.3cn").unwrap();
            assert!(Arc::ptr_eq(&body.file, &own), "product {i}");
            assert_eq!(body.tag, tag);
        }
    }
}

/// The v3dmm expansions are one product under whatever title, the movie's own or the
/// installed one's: content of either goes in the same movie.
#[test]
fn v3dmm_is_one_product() {
    let Some(files) = retail_files() else { return };
    let under = |dir: &str, tsv: Option<&str>| {
        let mut v: Vec<_> = (files.iter())
            .map(|(n, b)| (format!("{dir}/{n}"), b.clone()))
            .collect();
        if let Some(t) = tsv {
            v.push((format!("{dir}/products.tsv"), t.as_bytes().to_vec()));
        }
        Library::from_files(v).unwrap()
    };
    let portable = under("v3dmm", None);
    let installed = under("V3DMM", Some("6\tv3dmm expansions/v3dmm\n"));
    for (a, b) in [(&portable, &installed), (&installed, &portable)] {
        assert_eq!((a.products()[0].sid, b.products()[0].sid), (6, 6));
        let (env_a, env_b) = (ActorEnv::new(a).unwrap(), ActorEnv::new(b).unwrap());
        let made = movie(&env_a, &kinds(a, 6));
        for (what, mut cmd) in additions(&env_b, &kinds(b, 6)) {
            let mut ed = made.clone();
            ed.run(&mut *cmd).unwrap_or_else(|e| panic!("{what}: {e}"));
        }
        let mut ed = movie(&env_b, &kinds(b, 6));
        let clip = made.doc().copy_scene(Some(&env_a), 0).unwrap();
        ed.run(&mut PasteCommand::new(Some(&env_b), 0, 1, clip))
            .unwrap();
    }
}

//! The editor's actions without the GUI: they need `MM_CONTENT_DIR` and are skipped
//! without it.

use super::*;
use mm_edit::{Editor, MovieDoc};
use mm_movie::{Movie, Player, PlayerOptions};

/// The library of `MM_CONTENT_DIR`, opened once for all the tests (`None` without it). It
/// keeps what is read from it, some 80 MB: a test that opened one of its own, or leaked it
/// for a `'static`, would add that to the others'. Its clones share all of that.
pub(crate) fn library() -> Option<&'static Library> {
    static LIB: std::sync::OnceLock<Option<Library>> = std::sync::OnceLock::new();
    LIB.get_or_init(|| Library::from_env().ok()).as_ref()
}

fn studio() -> Option<Studio> {
    let mut s = Studio::new(Some(library()?.clone()), String::new());
    s.present();
    Some(s)
}

/// Every picture of a saved movie plays without warnings; returns how many there are.
fn plays_clean(lib: &Library, bytes: Vec<u8>) -> usize {
    let movie = std::sync::Arc::new(Movie::load_bytes(lib, bytes).unwrap());
    assert!(movie.warnings.is_empty(), "{:?}", movie.warnings);
    let mut p = Player::new(movie, PlayerOptions::default());
    let n = p.by_ref().count();
    assert!(p.warnings().is_empty(), "{:?}", p.warnings());
    n
}

#[test]
fn args() {
    let v = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
    let a = parse_args(&v("m.3mm --seek 2:5 --content /c --content /pack"));
    assert_eq!(a.movie, Some(PathBuf::from("m.3mm")));
    assert_eq!(a.seek, Some((2, 5)));
    assert_eq!(a.content, [PathBuf::from("/c"), PathBuf::from("/pack")]);
    assert!(a.errors.is_empty());
    assert_eq!(parse_args(&v("--seek x --bogus")).errors.len(), 2);
    assert_eq!(degrees(90.0), 16384);
    assert_eq!(degrees(-45.0), 57344);
    assert_eq!(fixed(1.25), 81920);
}

#[test]
fn unsaved_changes_are_asked_about() {
    let Some(mut s) = studio() else { return };
    assert!(s.guard(Pending::New), "a new movie has nothing to lose");
    let bg = s.catalog.backgrounds[0].tag;
    s.add_scene(bg, 0);
    assert!(s.modified());
    assert!(!s.guard(Pending::New));
    assert_eq!(s.prompt, Some(Pending::New));
    s.finish_pending();
    assert_eq!(s.scene_count(), 0, "Don't Save started a new movie");
    s.add_scene(bg, 0);
    assert!(!s.close_requested());
    s.finish_pending();
    assert!(s.quit);
}

/// Don't Save, Open… gives up the changes there were when it was pressed: those made while
/// the dialog was up or the file was read (more typing in a box too) are asked about.
#[test]
fn changes_made_while_a_file_is_read_are_asked_about() {
    let Some(mut s) = studio() else { return };
    let bg = s.catalog.backgrounds[0].tag;
    s.add_scene(bg, 0);
    let bytes = s.project.save_bytes(s.lib.as_deref()).unwrap().0;
    let file = || {
        Ok(Some(mm_gui::files::OpenedFile {
            name: "other.3mm".into(),
            path: None,
            bytes: bytes.clone(),
        }))
    };
    let tbox = s.add_text_box([50, 50, 250, 150], true).unwrap();
    s.begin_text_edit(tbox);
    s.text_edit.insert("a");
    assert!(s.typing_pending());
    let changes: [fn(&mut Studio); 2] = [|s| s.text_edit.insert("b"), |s| s.extend_scene()];
    for change in changes {
        assert!(!s.guard(Pending::Open));
        let agreed = s.state();
        change(&mut s);
        let (name, now) = (s.project.name.clone(), s.state());
        s.on_opened_agreed(&agreed, file());
        assert_eq!((&s.project.name, s.state()), (&name, now), "kept");
        assert!(s.prompt == Some(Pending::Open) && s.waiting_open.is_some());
        s.cancel_pending();
    }
    // Nothing changed: it opens.
    let agreed = s.state();
    s.on_opened_agreed(&agreed, file());
    assert!(s.prompt.is_none() && !s.modified());
    assert_eq!(s.project.name, "other.3mm");
}

/// The M7a/M7b session: a new movie, a scene, an actor placed by a click on the floor,
/// its action changed, saved; the file plays cleanly and is the document the same
/// `mm-edit` commands make.
#[test]
fn make_a_movie() {
    let Some(mut s) = studio() else { return };
    let lib = library().unwrap();
    let bg = s.catalog.backgrounds[0].tag;
    let ncam = s.camera_count(&bg);
    assert!(ncam > 1);
    s.add_scene(bg, 1);
    assert_eq!((s.scene_count(), s.cursor().scene), (1, Some(0)));
    s.extend_scene();
    s.extend_scene();
    assert_eq!(s.frames(), Some((1, 3)));
    assert_eq!(s.cursor().frame, 3);
    s.set_frame(1);
    assert!(s.present());
    assert_eq!(s.shown.as_ref().map(|f| f.state.camera), Some(1));

    // Place the first actor by clicking the floor below the stage's centre.
    let actor = s.catalog.templates.iter().find(|t| !t.prop).unwrap().tag;
    s.choose_template(actor);
    s.click_stage(272.0, 250.0);
    let arid = s.selected.expect("placed and selected");
    assert!(
        matches!(s.last_place, Some(Place::At { .. })),
        "{:?}",
        s.last_place
    );
    assert_eq!(s.tool, Tool::Select);
    s.present();
    assert_eq!(s.shown.as_ref().unwrap().state.actors.len(), 1);

    // Clicking it selects it; clicking the sky does not.
    s.selected = None;
    let (cam, _) = s.shown_camera().unwrap();
    let r = stage::bounds(&s.shown.as_ref().unwrap().state, arid, &cam).unwrap();
    // The chest: a third of the way down the actor.
    s.click_stage((r[0] + r[2]) / 2.0, r[1] * 0.67 + r[3] * 0.33);
    assert_eq!(s.selected, Some(arid));
    s.click_stage(2.0, 2.0);
    assert_eq!(s.selected, None);
    s.selected = Some(arid);

    // Action 1, then undo and redo it.
    s.set_action(1, 0);
    assert_eq!(s.project.editor.undo_label(), Some("Action"));
    s.present();
    assert_eq!(s.selected_frame().unwrap().action, 1);
    s.undo();
    s.present();
    assert_eq!(s.selected_frame().unwrap().action, 0);
    assert_eq!(s.project.editor.redo_label(), Some("Action"));
    s.redo();
    s.present();
    assert_eq!(s.selected_frame().unwrap().action, 1);

    // Turn, size and freeze go through too.
    s.rotate(0.0, 45.0);
    s.resize(1.25);
    assert_eq!(s.project.editor.undo_label(), Some("Size"));
    s.undo();
    s.undo();
    assert_eq!(s.project.editor.undo_label(), Some("Action"));

    // The scene's thumbnail was redrawn.
    while s.refresh_thumbs() {}
    assert!(s.thumbs[0].0.is_some());

    let dir = std::env::temp_dir().join(format!("movie-editor-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("made.3mm");
    assert!(s.save_to(path.clone()), "{}", s.status);
    assert!(!s.modified());
    let saved = std::fs::read(&path).unwrap();
    let doc = MovieDoc::open(saved.clone()).unwrap();
    assert_eq!(doc.scene_count(), 1);
    assert!(doc.validate().is_empty(), "{:?}", doc.validate());
    assert_eq!(plays_clean(lib, saved.clone()), 3);

    // The same edits through mm-edit directly give the same file.
    let env = ActorEnv::new(lib).unwrap();
    let mut ed = Editor::new(MovieDoc::new("").unwrap());
    let background = BackgroundInfo::from_library(lib, bg).unwrap();
    ed.run(&mut SceneCommand::Add {
        at: 0,
        background,
        camera: 1,
    })
    .unwrap();
    ed.run(&mut SceneCommand::Extend { scene: 0, frame: 2 })
        .unwrap();
    ed.run(&mut SceneCommand::Extend { scene: 0, frame: 3 })
        .unwrap();
    let mut add = ActorCommand::new(
        &env,
        0,
        1,
        ActorOp::Add {
            template: actor,
            place: s.last_place.unwrap(),
        },
    );
    ed.run(&mut add).unwrap();
    assert_eq!(add.arid, Some(arid));
    ed.run(&mut ActorCommand::new(
        &env,
        0,
        1,
        ActorOp::Action {
            arid,
            anid: 1,
            cel: 0,
            freeze: false,
        },
    ))
    .unwrap();
    let mut q = Project::new_movie().unwrap();
    q.editor = ed;
    assert_eq!(
        q.save_bytes(Some(lib)).unwrap(),
        (saved.clone(), Vec::new())
    );

    // Reopened, it shows the actor again.
    let mut s2 = studio().unwrap();
    s2.open_bytes("made.3mm".into(), Some(path), saved);
    s2.present();
    assert_eq!(s2.shown.as_ref().unwrap().state.actors.len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn scene_operations_and_playback() {
    let Some(mut s) = studio() else { return };
    let (a, b) = (s.catalog.backgrounds[0].tag, s.catalog.backgrounds[1].tag);
    s.add_scene(a, 0);
    s.add_scene(b, 0);
    assert_eq!(s.cursor().scene, Some(1));
    s.duplicate_scene();
    assert_eq!(s.scene_count(), 3);
    s.move_scene(-1);
    assert_eq!(s.cursor().scene, Some(1));
    s.delete_scene();
    assert_eq!(s.scene_count(), 2);
    s.set_camera(1);
    s.present();
    assert_eq!(s.shown.as_ref().unwrap().state.camera, 1);
    s.undo();
    s.present();
    assert_eq!(s.shown.as_ref().unwrap().state.camera, 0);
    s.cycle_transition();
    assert_eq!(s.project.editor.undo_label(), Some("Transition"));
    s.replace_background(a);
    assert_eq!(s.scene_background(), Some(a));

    // Play from the first scene to the end of the movie.
    s.goto_scene(0);
    s.extend_scene();
    s.set_frame(1);
    s.present();
    s.toggle_play();
    let mut t = 0.0;
    let mut seen = Vec::new();
    while s.playing && t < 60.0 {
        if s.play_tick(t) {
            seen.push((s.cursor().scene, s.cursor().frame));
        }
        t += 0.05;
    }
    assert!(!s.playing);
    assert_eq!(seen.first(), Some(&(Some(0), 2)));
    assert_eq!(seen.last().map(|c| c.0), Some(Some(1)));
}

/// Review fixes: Ctrl+S answers the prompt; a file opened after edits made while the
/// dialog was up waits for the answer; Save As… never silently replaces `name.3mm`; an
/// undo into another scene drops the selection and redraws only what it touched.
#[test]
fn prompts_paths_and_history() {
    let Some(mut s) = studio() else { return };
    let dir = std::env::temp_dir().join(format!("movie-editor-prompts-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let bg = s.catalog.backgrounds[0].tag;
    s.add_scene(bg, 0);
    let path = dir.join("a.3mm");
    assert!(s.save_to(path.clone()));
    let saved = std::fs::read(&path).unwrap();

    // Ctrl+S while asked before quitting: saved, and the quit goes on.
    s.extend_scene();
    assert!(!s.close_requested());
    let ctrl_s = KeyEvent {
        key: Key::Command('s'),
        mods: Default::default(),
    };
    assert!(s.key(&ctrl_s));
    assert!(s.prompt.is_none() && s.quit && !s.modified());
    s.quit = false;

    // Edits made while Open… was up: the chosen file waits.
    s.extend_scene();
    let file = mm_gui::files::OpenedFile {
        name: "a.3mm".into(),
        path: Some(path.clone()),
        bytes: saved.clone(),
    };
    s.on_opened(Ok(Some(file)));
    assert_eq!(s.prompt, Some(Pending::Open));
    assert!(s.modified(), "nothing was lost yet");
    s.finish_pending();
    assert!(!s.modified());
    assert_eq!(s.project.name, "a.3mm");
    assert!(s.waiting_open.is_none());

    // The movie's own file waits, and is saved meanwhile: what opens is the file as it is
    // now, not as it was read.
    s.extend_scene();
    let last = s.frames().unwrap().1;
    s.on_opened(Ok(Some(mm_gui::files::OpenedFile {
        name: "a.3mm".into(),
        path: Some(path.clone()),
        bytes: saved.clone(),
    })));
    assert_eq!(s.prompt, Some(Pending::Open));
    assert!(s.save());
    s.finish_pending();
    assert_eq!(s.frames().unwrap().1, last);
    // The same when the changes are dropped, however the file came to be written.
    s.extend_scene();
    s.on_opened(Ok(Some(mm_gui::files::OpenedFile {
        name: "a.3mm".into(),
        path: Some(path.clone()),
        bytes: saved.clone(),
    })));
    assert_eq!(s.prompt, Some(Pending::Open));
    s.finish_pending();
    assert_eq!(s.frames().unwrap().1, last);

    // Save As… with a bare name: `.3mm` is added, but an existing file is not replaced.
    assert_eq!(
        save_as_path(dir.join("b"), "3mm").unwrap(),
        dir.join("b.3mm")
    );
    assert_eq!(
        save_as_path(dir.join("b"), "vmm").unwrap(),
        dir.join("b.vmm")
    );
    assert!(save_as_path(dir.join("a"), "3mm").is_err());
    assert_eq!(
        save_as_path(dir.join("a.3mm"), "3mm").unwrap(),
        dir.join("a.3mm")
    );
    assert_eq!(
        save_as_path(dir.join("a.mov"), "3mm").unwrap(),
        dir.join("a.mov")
    );

    // Two scenes, an actor in each with the same arid (the roll call's first).
    let actor = s.catalog.templates.iter().find(|t| !t.prop).unwrap().tag;
    s.choose_template(actor);
    s.click_stage(272.0, 250.0);
    let arid = s.selected.unwrap();
    s.add_scene(bg, 0);
    s.present();
    s.choose_cast(arid);
    s.click_stage(272.0, 250.0);
    assert_eq!((s.cursor().scene, s.selected), (Some(1), Some(arid)));
    while s.refresh_thumbs() {}
    // Undo the add in scene 1, redo it, then undo into scene 0's step.
    s.undo();
    s.redo();
    s.goto_scene(1);
    s.selected = Some(arid);
    s.project.editor.set_cursor(Cursor {
        scene: Some(1),
        frame: 1,
    });
    s.undo(); // scene 1's add
    assert_eq!(s.cursor().scene, Some(1));
    while s.refresh_thumbs() {}
    s.selected = Some(arid);
    s.undo(); // New Scene: back in scene 0
    s.redo();
    s.goto_scene(1);
    s.selected = Some(arid);
    s.undo(); // New Scene again
    assert_eq!(s.cursor().scene, Some(0));
    assert_eq!(s.selected, None, "no selection carried into another scene");
    while s.refresh_thumbs() {}
    s.redo();
    // An actor step marks only its scene.
    while s.refresh_thumbs() {}
    s.goto_scene(0);
    s.selected = Some(arid);
    s.set_action(1, 0);
    while s.refresh_thumbs() {}
    s.undo();
    assert_eq!(
        s.thumbs.iter().map(|t| t.1).collect::<Vec<_>>(),
        vec![true, false]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Another movie never passes for the one before (caches keyed by generation: the
/// preview, the sound timeline, the listener's list), and the listener's copy of the
/// document is made once per change, not once per frame.
#[test]
fn projects_have_their_own_generations() {
    let Some(mut s) = studio() else { return };
    let bg = s.catalog.backgrounds[0].tag;
    s.add_scene(bg, 0);
    s.extend_scene();
    let (bytes, _) = s.project.save_bytes(s.lib.as_deref()).unwrap();
    let g = s.project.generation;
    s.lib_tab = LibTab::Sounds;
    let (first, last) = s.frames().unwrap();
    s.set_frame(first);
    s.refresh_sounds_here();
    s.set_frame(last);
    assert!(first != last && s.refresh_sounds_here());
    assert_eq!(s.sound.here_doc.as_ref().map(|d| d.0), Some(g));
    s.open_bytes("b.3mm".into(), None, bytes.clone());
    assert_ne!(s.project.generation, g);
    assert!(s.sound.here.is_none() && s.sound.here_doc.is_none());
    let g2 = s.project.generation;
    s.new_movie();
    assert!(s.project.generation != g && s.project.generation != g2);
}

/// A v3DMM movie: its expansions join the library while it is open, and every save keeps
/// them, as a `.vmm` whatever name it is given.
#[test]
fn vmm_movies_keep_their_expansions() {
    use mm_movie::vmm;
    let Some(mut s) = studio() else { return };
    let dir = tempfile::tempdir().unwrap();
    let bg = s.catalog.backgrounds[0].tag;
    s.add_scene(bg, 0);
    let plain = dir.path().join("plain.3mm");
    assert!(s.save_to(plain.clone()));
    let movie = std::fs::read(&plain).unwrap();
    let empty = mm_chunky::writer::ChunkyWriter::new(mm_core::ChunkTag::new(b"CHMP"))
        .finish()
        .unwrap();
    let x = vmm::stored_zip(&[("x.cfg", b"Name=X\nType=Portable\n"), ("x.3cn", &empty)]).unwrap();
    let carried = vmm::Container::write(&[(b"3dmm", None), (b"X", Some(&x))], &movie).unwrap();
    let own = s.lib.clone().unwrap();

    s.open_bytes_now("m.vmm".into(), None, carried.clone());
    assert!(s.status.contains("v3DMM"), "{}", s.status);
    assert!(s.lib.as_ref().unwrap().product(vmm::PORTABLE_SID).is_some());
    // Saved under a .3mm name, it becomes a .vmm with the same header and expansions.
    assert!(s.save_to(dir.path().join("out.3mm")), "{}", s.status);
    assert!(!dir.path().join("out.3mm").exists());
    let saved = std::fs::read(dir.path().join("out.vmm")).unwrap();
    let c = vmm::Container::parse(&saved).unwrap();
    assert_eq!(&saved[..c.movie.start], &carried[..c.movie.start]);
    assert_eq!(s.project.name, "out.vmm");
    // Not over another .vmm it was not asked about.
    std::fs::write(dir.path().join("taken.vmm"), b"mine").unwrap();
    assert!(!s.save_to(dir.path().join("taken.3mm")));
    assert_eq!(
        std::fs::read(dir.path().join("taken.vmm")).unwrap(),
        b"mine"
    );

    // Save As… another name: `.vmm` is added to it, never put in place of its own
    // extension (`out.5` is not `out.vmm`), and the movie's own file is not replaced
    // through a `.3mm` name either.
    let before = std::fs::read(dir.path().join("out.vmm")).unwrap();
    assert!(s.save_to(dir.path().join("out.5")), "{}", s.status);
    assert!(dir.path().join("out.5.vmm").exists());
    assert_eq!(s.project.name, "out.5.vmm");
    assert!(!s.save_to(dir.path().join("out.3mm")));
    assert_eq!(std::fs::read(dir.path().join("out.vmm")).unwrap(), before);
    // Saving again where it is: no question.
    assert!(s.save_to(dir.path().join("out.5.vmm")), "{}", s.status);

    // A content pack added while it is open joins the content, not the expansions.
    let pack = vec![("Pack/pack.3cn".to_string(), empty.clone())];
    s.add_content_pack(Ok(Some(pack)));
    assert!(s.status.contains("Content pack"), "{}", s.status);
    let grown = s.own_lib.clone().unwrap();
    assert!(!Arc::ptr_eq(&grown, &own));
    let carries = |l: &Library| {
        l.products()
            .iter()
            .any(|p| p.dir_name().eq_ignore_ascii_case(vmm::PORTABLE_DIR))
    };
    assert!(!carries(&grown));
    assert!(carries(s.lib.as_ref().unwrap()));

    // The next movie has the library without them, and the movie's library is gone.
    let weak = Arc::downgrade(s.lib.as_ref().unwrap());
    s.open_bytes_now("plain.3mm".into(), Some(plain), movie);
    assert!(Arc::ptr_eq(s.lib.as_ref().unwrap(), &grown));
    assert!(!carries(s.lib.as_ref().unwrap()));
    assert!(weak.upgrade().is_none(), "the .vmm's library outlived it");
}

#[test]
fn vmm_save_paths() {
    let p = |s: &str| PathBuf::from(s);
    assert_eq!(vmm_path(&p("a/Episode 1.vmm")), p("a/Episode 1.vmm"));
    assert_eq!(vmm_path(&p("a/Episode 1.VMM")), p("a/Episode 1.VMM"));
    assert_eq!(vmm_path(&p("a/Episode 1.3mm")), p("a/Episode 1.vmm"));
    assert_eq!(vmm_path(&p("a/Episode 1.5")), p("a/Episode 1.5.vmm"));
    assert_eq!(vmm_path(&p("a/Episode")), p("a/Episode.vmm"));
}

/// With an installed v3DMM folder in the content (a `v3dmm` product at sid 6), a
/// `.vmm`'s carried expansions join it as one product, as in the player, instead of
/// going under another sid that the movie's sid 6 never binds; the content itself is
/// unchanged.
#[test]
fn vmm_expansions_join_an_installed_v3dmm_folder() {
    use mm_movie::vmm;
    let Some(mut lib) = library().cloned() else {
        return;
    };
    let empty = mm_chunky::writer::ChunkyWriter::new(mm_core::ChunkTag::new(b"CHMP"))
        .finish()
        .unwrap();
    let mut installed = mm_content::MemorySource::new("installed v3dmm");
    installed.insert("x.3cn", empty.clone());
    installed.insert("installed.3cn", empty.clone());
    lib.add_product(vmm::PORTABLE_SID, vmm::PORTABLE_DIR, installed)
        .unwrap();
    let mut s = Studio::new(Some(lib), String::new());
    let own = s.own_lib.clone().unwrap();

    let x = vmm::stored_zip(&[
        ("x.cfg", b"Name=X\nType=Portable\n"),
        ("x.3cn", &empty),
        ("carried.3cn", &empty),
    ])
    .unwrap();
    let (movie, _) = Project::new_movie().unwrap().save_bytes(None).unwrap();
    let carried = vmm::Container::write(&[(b"3dmm", None), (b"X", Some(&x))], &movie).unwrap();
    s.open_bytes_now("m.vmm".into(), None, carried);
    assert!(s.status.contains("installed v3DMM"), "{}", s.status);

    let lib = s.lib.clone().unwrap();
    let pools: Vec<_> = lib
        .products()
        .iter()
        .filter(|p| p.dir_name().eq_ignore_ascii_case(vmm::PORTABLE_DIR))
        .collect();
    assert_eq!(pools.len(), 1);
    assert_eq!(pools[0].sid, vmm::PORTABLE_SID);
    let names: Vec<&str> = pools[0].files().map(|(n, _)| n).collect();
    assert_eq!(names, ["carried.3cn", "installed.3cn", "x.3cn"]);
    // The movie's sid 6 binds that product.
    let mut o = mm_content::SourceOverlay::new();
    let i = o
        .bind(&lib, vmm::PORTABLE_SID, vmm::PORTABLE_TITLE)
        .unwrap();
    assert!(lib.products()[i].files().any(|(n, _)| n == "carried.3cn"));
    // The content is as it was.
    let names: Vec<&str> = own
        .product(vmm::PORTABLE_SID)
        .unwrap()
        .files()
        .map(|(n, _)| n)
        .collect();
    assert_eq!(names, ["installed.3cn", "x.3cn"]);
    assert!(Arc::ptr_eq(s.own_lib.as_ref().unwrap(), &own));
}

/// The context menus' commands: a right-click on an actor selects it and opens its menu;
/// its commands, and a scene thumbnail's, do what the panels' buttons do.
#[test]
fn context_menu_commands() {
    let Some(mut s) = studio() else { return };
    let (a, b) = (s.catalog.backgrounds[0].tag, s.catalog.backgrounds[1].tag);
    s.add_scene(a, 0);
    s.add_scene(b, 0);
    assert_eq!(s.scene_count(), 2);
    let name = |s: &Studio, i: usize| s.project.doc().scene_info(i).unwrap().name;
    let (first, second) = (name(&s, 0), name(&s, 1));
    assert!(s.run_cmd(Cmd::DuplicateScene(0)));
    assert_eq!(s.scene_count(), 3);
    assert_eq!(name(&s, 1), first);
    assert!(s.run_cmd(Cmd::MoveScene(2, -1)));
    assert_eq!((name(&s, 1), s.cursor().scene), (second, Some(1)));
    assert!(s.run_cmd(Cmd::DeleteScene(1)));
    assert_eq!(s.scene_count(), 2);
    assert_eq!(s.project.editor.undo_label(), Some("Delete Scene"));

    // An actor on stage: a right-click on its chest selects it and opens the stage menu.
    s.goto_scene(0);
    let actor = s.catalog.templates.iter().find(|t| !t.prop).unwrap().tag;
    s.choose_template(actor);
    s.click_stage(272.0, 250.0);
    let arid = s.selected.expect("placed");
    s.selected = None;
    s.present();
    let (cam, _) = s.shown_camera().unwrap();
    let r = stage::bounds(&s.shown.as_ref().unwrap().state, arid, &cam).unwrap();
    let (x, y) = ((r[0] + r[2]) / 2.0, r[1] * 0.67 + r[3] * 0.33);
    s.context_at(x, y);
    assert_eq!(s.selected, Some(arid));
    assert_eq!(s.menu, Some(Menu::Stage(x, y)));
    s.present();
    let frozen = s.selected_frame().unwrap().frozen;
    assert!(s.run_cmd(Cmd::Freeze));
    s.present();
    assert_eq!(s.selected_frame().unwrap().frozen, !frozen);
    assert!(s.run_cmd(Cmd::RecordHere));
    assert_eq!(s.tool, Tool::Record);
    s.set_tool(Tool::Select);
    assert!(s.run_cmd(Cmd::Copy));
    assert!(s.run_cmd(Cmd::Delete));
    assert!(!s.scene_arids().contains(&arid));
    assert!(s.run_cmd(Cmd::Paste));
    assert_eq!(s.scene_arids().len(), 1);
    // A right-click on the sky: nothing selected, the stage's own menu.
    s.context_at(2.0, 2.0);
    assert_eq!((s.selected, s.selected_text), (None, None));
}

/// The selection box fits the posed actor at every frame of an action, changes with its
/// pose, turns and tilts with the actor, and is drawn in the presented picture.
#[test]
fn selection_box_follows_the_actor() {
    let Some(mut s) = studio() else { return };
    let bg = s.catalog.backgrounds[0].tag;
    s.add_scene(bg, 0);
    for _ in 0..11 {
        s.extend_scene();
    }
    s.set_frame(1);
    let actor = s.catalog.templates.iter().find(|t| !t.prop).unwrap();
    let actor = actor.tag;
    s.choose_template(actor);
    s.click_stage(272.0, 250.0);
    let arid = s.selected.expect("placed");
    // "At Rest" holds one pose; "Jump" (16) moves the arms and legs. Placed actors are
    // frozen.
    s.set_action(16, 0);
    s.present();
    if s.selected_frame().unwrap().frozen {
        assert!(s.run_cmd(Cmd::Freeze));
    }
    let fitted = |s: &mut Studio| {
        s.present();
        let (cam, _) = s.shown_camera().unwrap();
        let state = &s.shown.as_ref().unwrap().state;
        let b = SelectBox::of(state, arid).expect("a box");
        let a = state.actors.iter().find(|a| a.arid == arid).unwrap();
        // Along each of the root's axes (its template's rest orientation is a quarter
        // turn, so they are the box's), the box and the drawn vertices reach as far.
        let mut drawn = Vec::new();
        for p in &a.parts {
            let m = a.body.model(p.model).unwrap();
            for i in m.faces.iter().flat_map(|f| f.vertices) {
                let [x, y, z] = m.vertices[i as usize].position_f32();
                let v = mm_math::Vec3::new(x, y, z);
                drawn.push(p.world.transform_point(v));
            }
        }
        let from_world = a.root.inverse().unwrap();
        for k in 0..3 {
            let scale = a.root.row(k).length();
            let reach = |pts: &[mm_math::Vec3]| {
                pts.iter()
                    .map(|p| from_world.transform_point(*p).to_array()[k] * scale)
                    .fold((f32::MAX, f32::MIN), |r, d| (r.0.min(d), r.1.max(d)))
            };
            let (of, to) = (reach(&drawn), reach(&b.corners()));
            let off = (of.0 - to.0).abs().max((of.1 - to.1).abs());
            assert!(off < 1e-3, "frame {} axis {k}: {of:?} {to:?}", state.frame);
        }
        // On the stage, the actor's picture is inside the box's.
        let r = stage::bounds(state, arid, &cam).unwrap();
        let c = b.corners().map(|c| stage::to_stage(&cam, c).unwrap());
        let reach = |of: fn(&(f32, f32)) -> f32| {
            let v = c.iter().map(of);
            v.fold((f32::MAX, f32::MIN), |r, v| (r.0.min(v), r.1.max(v)))
        };
        let (x, y) = (reach(|p| p.0), reach(|p| p.1));
        assert!(
            x.0 <= r[0] + 0.1 && y.0 <= r[1] + 0.1 && x.1 >= r[2] - 0.1 && y.1 >= r[3] - 0.1,
            "frame {}: {r:?} in {x:?} {y:?}",
            state.frame
        );
        b
    };
    let mut sizes = Vec::new();
    for f in 1..=12 {
        s.set_frame(f);
        sizes.push(fitted(&mut s).size());
    }
    for (what, of) in [
        ("width", (|v| v.x) as fn(&mm_math::Vec3) -> f32),
        ("height", |v| v.y),
        ("depth", |v| v.z),
    ] {
        let (lo, hi) = sizes
            .iter()
            .map(of)
            .fold((f32::MAX, f32::MIN), |r, v| (r.0.min(v), r.1.max(v)));
        assert!(hi > lo * 1.05, "{what} {lo}..{hi} over the action");
    }

    // Turned and tilted, it is the same box, not a wider one.
    s.set_frame(1);
    let before = fitted(&mut s);
    s.rotate(0.0, 45.0);
    s.rotate(30.0, 0.0);
    let after = fitted(&mut s);
    let d = (after.size() - before.size()).length();
    assert!(d < 0.01, "{:?} -> {:?}", before.size(), after.size());
    let mut moved = before.corners().into_iter().zip(after.corners());
    assert!(moved.any(|(a, b)| (a - b).length() > 0.1));

    // Drawn over the picture while selected only. After a picture is presented, `fb` is
    // the one before it, so another is presented to get it back.
    let yellow = |s: &mut Studio, selected: Option<i32>| {
        s.selected = selected;
        s.present();
        s.selected = if selected.is_some() { None } else { Some(arid) };
        s.present();
        let px = s.fb.rgba_mut().chunks(4);
        px.filter(|p| p[..3] == [255, 214, 10]).count()
    };
    let (with, without) = (yellow(&mut s, Some(arid)), yellow(&mut s, None));
    assert!(with > without + 100, "{with} {without}");
}

/// The scenes of a movie can have the same number one after the other: what is selected,
/// armed or being placed goes with its scene, and an arid is followed only where a 3-D text
/// changed, not whenever one actor differs.
#[test]
fn selections_stay_with_their_scene() {
    let Some(mut s) = studio() else { return };
    let bg = s.catalog.backgrounds[0].tag;
    let actors: Vec<Tag> = (s.catalog.templates.iter())
        .filter(|t| !t.prop)
        .map(|t| t.tag)
        .take(2)
        .collect();
    let place = |s: &mut Studio, t: Tag| {
        s.present();
        s.choose_template(t);
        s.click_stage(272.0, 250.0);
        s.selected.expect("placed")
    };
    s.add_scene(bg, 0);
    let a = place(&mut s, actors[0]);
    s.add_scene(bg, 0);
    let b = place(&mut s, actors[1]);
    assert_ne!(a, b);
    let nothing = |s: &Studio, what: &str| {
        assert_eq!((s.selected, s.selected_text), (None, None), "{what}");
        assert!(s.points.is_none() && s.placing.is_none(), "{what}");
    };
    let arm = |s: &mut Studio, arid: i32| {
        s.present();
        s.selected = Some(arid);
        s.refresh_shown();
        s.sync_action();
        s.choose_action(1);
        s.record_with_action();
        assert!(s.armed_action().is_some());
    };
    // Scene A deleted: B has its number. Undone: A is back there.
    s.goto_scene(0);
    s.delete_scene();
    assert_eq!((s.cursor().scene, s.scene_arids()), (Some(0), vec![b]));
    arm(&mut s, b);
    s.undo();
    assert_eq!(s.scene_arids(), [a]);
    nothing(&s, "undo of Delete Scene");
    s.present();
    s.sync_action();
    assert!(s.chosen_action().is_none() && s.armed_action().is_none());
    // Redone: B's number again.
    arm(&mut s, a);
    s.redo();
    assert_eq!(s.scene_arids(), [b]);
    nothing(&s, "redo of Delete Scene");
    s.undo();
    // The other ways a scene takes another's number or the cursor goes to another one.
    let scenes = |s: &mut Studio, n: usize| {
        while s.scene_count() > n {
            s.undo();
        }
    };
    s.goto_scene(1);
    s.selected = Some(b);
    s.add_scene(bg, 0);
    nothing(&s, "a new scene");
    scenes(&mut s, 2);
    s.goto_scene(0);
    s.selected = Some(a);
    s.placing = Some((a, 0, 1));
    s.duplicate_scene();
    assert_eq!((s.cursor().scene, s.scene_arids()), (Some(1), vec![a]));
    nothing(&s, "the copy of a scene, which has the same actors");
    s.undo();
    assert_eq!(s.scene_arids(), [a]);
    s.copy(false, false);
    s.selected = Some(a);
    s.paste();
    nothing(&s, "a pasted scene");
    s.undo();
    // Moving a scene takes the selection with it, and the action chosen for the actor or
    // armed for a recording; its undo and redo too.
    s.goto_scene(0);
    s.selected = Some(a);
    s.present();
    s.sync_action();
    s.choose_action(1);
    let chosen = s.chosen_action();
    assert!(chosen.is_some());
    let stays = |s: &mut Studio, at: usize, armed: bool, what: &str| {
        s.present();
        s.sync_action();
        assert_eq!(s.cursor().scene, Some(at), "{what}");
        assert_eq!((s.selected, s.scene_arids()), (Some(a), vec![a]), "{what}");
        assert_eq!(s.chosen_action(), chosen, "{what}, armed: {armed}");
        assert_eq!(s.armed_action(), chosen.filter(|_| armed), "{what}");
    };
    for armed in [false, true] {
        if armed {
            s.record_with_action();
        }
        s.points = Some(tools::Points {
            arid: a,
            frame: 1,
            ..tools::Points::default()
        });
        s.move_scene(1);
        stays(&mut s, 1, armed, "move");
        assert_eq!(s.points.as_ref().map(|p| (p.arid, p.scene)), Some((a, 1)));
        s.undo();
        stays(&mut s, 0, armed, "undo");
        s.redo();
        stays(&mut s, 1, armed, "redo");
        s.undo();
    }
    s.redo();
    // At the scene that took the number, it is another one.
    s.goto_scene(0);
    s.selected = Some(b);
    s.undo();
    assert_eq!((s.cursor().scene, s.scene_arids()), (Some(0), vec![a]));
    nothing(&s, "undo of Move Scene from the other scene");

    // In one scene: an undone Add and another actor are not the same actor, though one
    // arid differs.
    s.selected = Some(a);
    s.present();
    let c = place(&mut s, actors[1]);
    s.delete_selection();
    s.selected = Some(a);
    s.undo();
    assert_eq!((s.selected, s.scene_arids().contains(&c)), (Some(a), true));

    // Text boxes have no number of their own either.
    s.goto_scene(0);
    let arids = s.scene_arids();
    s.selected = None;
    s.selected_text = Some(0);
    s.delete_scene();
    assert_ne!(s.scene_arids(), arids);
    s.selected_text = Some(0);
    s.undo();
    nothing(&s, "a text box in a scene brought back");
}

/// The content changes under an open movie: nothing drawn with the old one stays, on the
/// stage, for the track or the thumbnails.
#[test]
fn another_content_is_drawn_at_once() {
    let Some(mut s) = studio() else { return };
    let lib = s.lib.clone().unwrap();
    let (bg, actor) = (s.catalog.backgrounds[0].tag, s.catalog.templates[0].tag);
    s.add_scene(bg, 0);
    s.choose_template(actor);
    s.click_stage(272.0, 250.0);
    s.extend_scene();
    s.set_frame(1);
    let drawn = |s: &mut Studio| {
        s.present();
        let now = (
            s.base.as_ref().unwrap().1.rgba.clone(),
            s.track.as_ref().map(|t| t.1.len()),
            s.selected_frame().is_some(),
        );
        while s.refresh_thumbs() {}
        now
    };
    let was = drawn(&mut s);
    assert_eq!((was.1, was.2), (Some(2), true));
    assert!(!s.thumbs[0].1);
    // A pack's empty files in front of the actors' and the rooms'.
    let empty = |n: &str| {
        let w = mm_chunky::ChunkyWriter::new(mm_core::ChunkTag::new(b"CHMP"));
        (format!("3DMOVIE/{n}"), w.finish().unwrap())
    };
    let front = Library::from_files([empty("tmpls.3cn"), empty("bkgds.3cn")]).unwrap();
    let mut other = (*lib).clone();
    assert_eq!(other.layer_product(2, &front.products()[0]).unwrap(), 2);
    s.set_library(other.into());
    assert!(s.thumbs[0].1, "made again");
    let now = drawn(&mut s);
    assert!(now.0 != was.0 && !now.2, "the old content's picture");
    assert!(now.1 != was.1 || now.1 == Some(0), "{:?}", now.1);
    // And back.
    s.set_library(lib);
    assert!(drawn(&mut s) == was);
}

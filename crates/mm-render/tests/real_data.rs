//! Renders shipped content. Needs `MM_CONTENT_DIR` (skipped otherwise). Set `MM_RENDER_OUT`
//! to a directory to also write the images as PNG.

use std::path::PathBuf;

use mm_bkgd::Background;
use mm_chunky::ChunkyFile;
use mm_content::Library;
use mm_image::Palette;
use mm_math::Mat34;
use mm_model::ActorTemplate;
use mm_render::*;

fn content() -> Option<PathBuf> {
    std::env::var_os("MM_CONTENT_DIR").map(PathBuf::from)
}

fn out(name: &str, img: &mm_image::RgbaImage) {
    if let Some(dir) = std::env::var_os("MM_RENDER_OUT") {
        let p = PathBuf::from(dir).join(name);
        mm_image::png::save_rgba(&p, img).unwrap();
        eprintln!("wrote {}", p.display());
    }
}

fn file_ci(dir: &std::path::Path, name: &str) -> PathBuf {
    std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name))
        })
        .unwrap()
}

#[test]
fn every_template_renders_isolated() {
    let Some(dir) = content() else {
        eprintln!("MM_CONTENT_DIR unset; skipping");
        return;
    };
    let lib = Library::open_dir(&dir).unwrap();
    let renderer = Renderer::default();
    let lights = Light::default_rig();
    let mut count = 0;
    let mut pixels = 0;
    let t0 = std::time::Instant::now();
    let mut tris = 0;
    for e in lib.templates() {
        let r = lib.open_entry(e).unwrap();
        let Ok(t) = ActorTemplate::load(&r.file, r.id.number) else {
            continue;
        };
        if t.actions.is_empty() {
            continue;
        }
        let parts = t
            .pose_with(0, 0, &t.default_costume(), &t.header.rest_matrix())
            .unwrap();
        let mut assets = Assets::new(16);
        assets.prepare(&r.file, &parts);
        let objects = assets.objects(&t, &parts);
        let Some((lo, hi)) = world_bounds(&objects) else {
            continue;
        };
        let cam = Camera::framing(lo, hi, 0.5, 0.3, 1.0, 0.8, STAGE_ASPECT);
        let scene = SceneDesc {
            camera: cam,
            background: None,
            clear: Clear::Transparent,
            lights: &lights,
            objects: &objects,
        };
        let mut target = Target::new(272, 153, ColorMode::Indexed).unwrap();
        let stats = renderer.render(&scene, &mut target).unwrap();
        assert_eq!(stats.objects_skipped, 0, "{}", t.name);
        assert!(stats.pixels_written > 100, "{}: {stats:?}", t.name);
        pixels += stats.pixels_written;
        tris += stats.triangles_rasterised;
        count += 1;
    }
    eprintln!(
        "{count} templates, {tris} triangles, {pixels} pixels in {:?}",
        t0.elapsed()
    );
    assert!(count >= 60);
}

#[test]
fn actor_in_background() {
    let Some(dir) = content() else {
        eprintln!("MM_CONTENT_DIR unset; skipping");
        return;
    };
    let lib = Library::open_dir(&dir).unwrap();
    let bfile = ChunkyFile::open(file_ci(&dir, "bkgds.3cn")).unwrap();
    let bkgds = Background::load_all(&bfile).unwrap();
    let e = lib.find_template("Alexander").unwrap();
    let r = lib.open_entry(e).unwrap();
    let t = ActorTemplate::load(&r.file, r.id.number).unwrap();
    for (bi, b) in bkgds.iter().enumerate().take(12) {
        let view = b.view(&bfile, 0).unwrap();
        let backdrop = Backdrop::from_view(&view);
        let rec = &b.cameras[0].record;
        let place = rec.place.to_f32();
        let root = t.header.rest_matrix().then(&Mat34::translation(place));
        let parts = t.pose_with(0, 0, &t.default_costume(), &root).unwrap();
        let mut assets = Assets::new(16);
        assets.prepare(&r.file, &parts);
        let objects = assets.objects(&t, &parts);
        let lights = Light::from_background(b);
        let camera = Camera::from_record(rec);
        // The placement point must land in front of the camera, on screen.
        let (sx, sy, sz) = camera.project(place, 544, 306).unwrap();
        eprintln!(
            "{} place {place:?} -> ({sx:.0},{sy:.0}) z16 {:.0}",
            b.name,
            sz * 32768.0
        );
        let pal = b.screen_palette(&Palette::studio());
        for (opts, tag, factor) in [
            (RenderOptions::faithful(), "indexed", 1),
            (RenderOptions::smooth(), "smooth", 2),
        ] {
            let renderer = Renderer::new(pal.clone(), opts);
            let scene = SceneDesc {
                camera,
                background: Some(&backdrop),
                clear: Clear::Index(0),
                lights: &lights,
                objects: &objects,
            };
            let t0 = std::time::Instant::now();
            let (img, stats) = renderer.render_rgba(&scene, 544, 306, factor).unwrap();
            eprintln!("  {tag}: {stats:?} in {:?}", t0.elapsed());
            out(&format!("bkgd{bi:02}-{tag}.png"), &img);
        }
    }
}

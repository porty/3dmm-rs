//! `cargo bench -p mm-render`: frame times for a synthetic scene (always) and a shipped
//! actor composited over a background (when `MM_CONTENT_DIR` is set). No external harness.

use std::time::Instant;

use mm_image::Palette;
use mm_math::{Mat34, Vec3};
use mm_render::*;

/// A UV sphere with `n × 2n` quads (smoothing group 1).
fn sphere(n: u32) -> Mesh {
    let mut pos = Vec::new();
    let mut uv = Vec::new();
    for i in 0..=n {
        let th = std::f64::consts::PI * i as f64 / n as f64;
        for j in 0..=2 * n {
            let ph = std::f64::consts::PI * j as f64 / n as f64;
            let (st, ct) = math::sin_cos(th);
            let (sp, cp) = math::sin_cos(ph);
            pos.push(Vec3::new((st * cp) as f32, ct as f32, (st * sp) as f32));
            uv.push([j as f32 / (2 * n) as f32 * 4.0, i as f32 / n as f32 * 2.0]);
        }
    }
    let mut tris = Vec::new();
    let row = 2 * n + 1;
    for i in 0..n {
        for j in 0..2 * n {
            let a = i * row + j;
            let (b, c, d) = (a + 1, a + row, a + row + 1);
            tris.push(Triangle {
                vertices: [a, b, d],
                smoothing: 1,
            });
            tris.push(Triangle {
                vertices: [a, d, c],
                smoothing: 1,
            });
        }
    }
    Mesh::build(&pos, &uv, &tris)
}

fn time<F: FnMut() -> RenderStats>(label: &str, iters: u32, mut f: F) {
    let s = f();
    let t0 = Instant::now();
    for _ in 0..iters {
        std::hint::black_box(f());
    }
    let ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;
    println!(
        "{label:<48} {ms:8.3} ms/frame  ({} tris, {} px)",
        s.triangles_rasterised, s.pixels_written
    );
}

fn main() {
    let mesh = sphere(48);
    let tex = Texture::new(64, 64, (0..64 * 64).map(|i| 10 + (i % 140) as u8).collect()).unwrap();
    let mut mat = Material::solid(0, 15);
    mat.texture = Some(std::sync::Arc::new(tex));
    let objs: Vec<Object> = (0..9)
        .map(|k| Object {
            mesh: &mesh,
            to_world: Mat34::translation(Vec3::new(
                (k % 3) as f32 * 2.2 - 2.2,
                (k / 3) as f32 * 2.2 - 2.2,
                0.0,
            )),
            material: &mat,
        })
        .collect();
    let lights = Light::default_rig();
    println!("synthetic: 9 spheres x {} triangles", mesh.faces.len());
    for (name, opts) in [
        ("faithful", RenderOptions::faithful()),
        ("smooth", RenderOptions::smooth()),
    ] {
        let r = Renderer::new(Palette::studio(), opts);
        for (w, h, f) in [(544, 306, 1), (544, 306, 2), (1920, 1080, 1)] {
            let cam = Camera::look_at(
                Vec3::new(0.0, 0.0, 9.0),
                Vec3::ZERO,
                Vec3::new(0.0, 1.0, 0.0),
                0.9,
                w as f32 / h as f32,
            )
            .unwrap();
            let scene = SceneDesc {
                camera: cam,
                background: None,
                clear: Clear::Index(0),
                lights: &lights,
                objects: &objs,
            };
            let mut t = Target::new(w * f, h * f, opts.mode).unwrap();
            time(&format!("{name} {w}x{h} x{f}"), 10, || {
                r.render(&scene, &mut t).unwrap()
            });
        }
    }

    let Some(dir) = std::env::var_os("MM_CONTENT_DIR") else {
        println!("(set MM_CONTENT_DIR for the real-content benchmark)");
        return;
    };
    let lib = mm_content::Library::open_dir(&dir).unwrap();
    let bpath = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("bkgds.3cn"))
        })
        .unwrap();
    let bfile = mm_chunky::ChunkyFile::open(bpath).unwrap();
    let b = mm_bkgd::Background::load_all(&bfile).unwrap().remove(6);
    let view = b.view(&bfile, 0).unwrap();
    let backdrop = Backdrop::from_view(&view);
    let e = lib.find_template("Alexander").unwrap();
    let cr = lib.open_entry(e).unwrap();
    let t = mm_model::ActorTemplate::load(&cr.file, cr.id.number).unwrap();
    let rec = &b.cameras[0].record;
    let root = t
        .header
        .rest_matrix()
        .then(&Mat34::translation(rec.place.to_f32()));
    let parts = t.pose_with(0, 0, &t.default_costume(), &root).unwrap();
    let mut assets = Assets::new(16);
    assets.prepare(&cr.file, &parts);
    let objects = assets.objects(&t, &parts);
    let lights = Light::from_background(&b);
    println!("real: Alexander in {}", b.name);
    for (name, opts) in [
        ("faithful", RenderOptions::faithful()),
        ("smooth", RenderOptions::smooth()),
    ] {
        let r = Renderer::new(b.screen_palette(&Palette::studio()), opts);
        for f in [1, 2, 4] {
            let scene = SceneDesc {
                camera: Camera::from_record(rec),
                background: Some(&backdrop),
                clear: Clear::Index(0),
                lights: &lights,
                objects: &objects,
            };
            let mut tg = Target::new(544 * f, 306 * f, opts.mode).unwrap();
            time(
                &format!("{name} 544x306 x{f} (incl. backdrop clear)"),
                20,
                || r.render(&scene, &mut tg).unwrap(),
            );
            let t0 = Instant::now();
            let img = tg.resolve(f, r.palette());
            std::hint::black_box(img);
            println!(
                "{:<48} {:8.3} ms",
                "  + resolve",
                t0.elapsed().as_secs_f64() * 1000.0
            );
        }
    }
}

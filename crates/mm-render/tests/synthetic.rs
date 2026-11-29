//! Synthetic scenes: golden hashes, occlusion against a backdrop, culling, clipping and
//! degenerate input. No content needed.

use std::sync::Arc;

use mm_image::{IndexedImage, Palette, Zbmp};
use mm_math::{Mat23, Mat34, Vec3};
use mm_render::*;

/// A unit cube centred on the origin, CCW outward faces, UVs 0..1 per face, smoothing 0
/// (faceted) or 1 (one group: smooth corners).
fn cube(smoothing: u16) -> Mesh {
    let mut pos = Vec::new();
    let mut uv = Vec::new();
    let mut tris = Vec::new();
    // (normal axis, sign)
    for (axis, sign) in [
        (0, 1.0),
        (0, -1.0),
        (1, 1.0),
        (1, -1.0),
        (2, 1.0),
        (2, -1.0),
    ] {
        let n = {
            let mut a = [0.0f32; 3];
            a[axis] = sign;
            Vec3::from(a)
        };
        let t = {
            let mut a = [0.0f32; 3];
            a[(axis + 1) % 3] = 1.0;
            Vec3::from(a)
        };
        let b = n.cross(t);
        let base = pos.len() as u32;
        for (s, r) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            pos.push(n * 0.5 + t * (0.5 * s) + b * (0.5 * r));
            uv.push([(s + 1.0) / 2.0, (r + 1.0) / 2.0]);
        }
        for v in [[0, 1, 2], [0, 2, 3]] {
            tris.push(Triangle {
                vertices: v.map(|k| base + k),
                smoothing,
            });
        }
    }
    Mesh::build(&pos, &uv, &tris)
}

fn checker() -> Arc<Texture> {
    // 4x4 with one transparent (0) texel.
    let mut px = vec![0u8; 16];
    for (i, p) in px.iter_mut().enumerate() {
        *p = if (i / 4 + i % 4) % 2 == 0 { 61 } else { 115 };
    }
    px[5] = 0;
    Arc::new(Texture::new(4, 4, px).unwrap())
}

fn materials() -> (Material, Material) {
    let solid = Material {
        ka: 0.2,
        kd: 0.8,
        ..Material::solid(26, 14)
    };
    let mut tex = Material::solid(0, 15);
    tex.ks = 0.0;
    tex.texture = Some(checker());
    tex.map_transform = Mat23::default();
    (solid, tex)
}

fn camera(w: u32, h: u32) -> Camera {
    Camera::look_at(
        Vec3::new(1.8, 1.4, 3.0),
        Vec3::ZERO,
        Vec3::new(0.0, 1.0, 0.0),
        0.9,
        w as f32 / h as f32,
    )
    .unwrap()
}

fn render(opts: RenderOptions, w: u32, h: u32) -> (Target, RenderStats) {
    let (solid, tex) = materials();
    let flat_cube = cube(0);
    let smooth_cube = cube(1);
    let objects = [
        Object {
            mesh: &smooth_cube,
            to_world: Mat34::translation(Vec3::new(-0.7, 0.0, 0.0)),
            material: &solid,
        },
        Object {
            mesh: &flat_cube,
            to_world: mm_render::math::rotate_y(0.4)
                .then(&Mat34::translation(Vec3::new(0.8, 0.0, -0.3))),
            material: &tex,
        },
    ];
    let lights = Light::default_rig();
    let scene = SceneDesc {
        camera: camera(w, h),
        background: None,
        clear: Clear::Transparent,
        lights: &lights,
        objects: &objects,
    };
    let r = Renderer::new(Palette::studio(), opts);
    let mut t = Target::new(w, h, opts.mode).unwrap();
    let stats = r.render(&scene, &mut t).unwrap();
    (t, stats)
}

#[test]
fn golden_hashes() {
    let cases = [
        ("faithful", RenderOptions::faithful(), 0x6d3d_1591_d672_f462),
        ("smooth", RenderOptions::smooth(), 0x431f_298c_6412_fa22),
        (
            "lit-indexed",
            RenderOptions {
                lit_textures: true,
                ..RenderOptions::faithful()
            },
            0xd521_8439_2388_f515,
        ),
    ];
    let mut failures = Vec::new();
    for (name, opts, want) in cases {
        let (t, stats) = render(opts, 96, 64);
        assert!(stats.pixels_written > 500, "{name}: {stats:?}");
        let (t2, _) = render(opts, 96, 64);
        assert_eq!(t, t2, "{name}: not deterministic");
        if let Some(dir) = std::env::var_os("MM_RENDER_OUT") {
            let img = t.resolve(1, &Palette::studio());
            mm_image::png::save_rgba(
                std::path::Path::new(&dir).join(format!("synthetic-{name}.png")),
                &img,
            )
            .unwrap();
        }
        let got = t.content_hash();
        if got != want {
            failures.push(format!("{name}: {got:#018x}"));
        }
    }
    assert!(failures.is_empty(), "golden hashes changed: {failures:?}");
}

#[test]
fn textured_cube_is_unlit_with_studio_table_and_has_holes() {
    let (t, _) = render(RenderOptions::faithful(), 96, 64);
    let idx = t.indices().unwrap();
    let mut seen = std::collections::BTreeSet::new();
    for (i, &a) in t.depth().iter().zip(idx) {
        if i.is_finite() {
            seen.insert(a);
        }
    }
    // Texels come out verbatim (identity shade table); solid ramp 26..=40.
    assert!(seen.contains(&61) && seen.contains(&115), "{seen:?}");
    assert!(
        seen.iter()
            .all(|&c| c == 61 || c == 115 || (26..=40).contains(&c)),
        "{seen:?}"
    );
}

#[test]
fn faces_towards_the_light_are_brighter() {
    let (solid, _) = materials();
    // A flat-shaded quad facing +Z; light from +Z then from the side.
    let mesh = Mesh::build(
        &[
            Vec3::new(-1.0, -1.0, 0.0),
            Vec3::new(1.0, -1.0, 0.0),
            Vec3::new(1.0, 1.0, 0.0),
            Vec3::new(-1.0, 1.0, 0.0),
        ],
        &[],
        &[
            Triangle {
                vertices: [0, 1, 2],
                smoothing: 0,
            },
            Triangle {
                vertices: [0, 2, 3],
                smoothing: 0,
            },
        ],
    );
    let mut m = solid.clone();
    m.smooth = false;
    m.ks = 0.0;
    let objects = [Object {
        mesh: &mesh,
        to_world: Mat34::IDENTITY,
        material: &m,
    }];
    let cam = Camera::look_at(
        Vec3::new(0.0, 0.0, 4.0),
        Vec3::ZERO,
        Vec3::new(0.0, 1.0, 0.0),
        1.0,
        1.0,
    )
    .unwrap();
    let r = Renderer::default();
    let mut centre = Vec::new();
    for dir in [
        Vec3::new(0.0, 0.0, -1.0),
        Vec3::new(-1.0, 0.0, -0.2),
        Vec3::new(0.0, 0.0, 1.0),
    ] {
        let lights = [Light::directional(dir, 1.0)];
        let scene = SceneDesc {
            camera: cam,
            background: None,
            clear: Clear::Index(0),
            lights: &lights,
            objects: &objects,
        };
        let mut t = Target::new(32, 32, ColorMode::Indexed).unwrap();
        r.render(&scene, &mut t).unwrap();
        centre.push(t.indices().unwrap()[16 * 32 + 16]);
    }
    // Head-on: l = ka + kd = 1.0 → base + range; grazing: dimmer; from behind: ka only.
    assert_eq!(centre[0], 26 + 14);
    assert!(centre[1] < centre[0] && centre[1] > centre[2], "{centre:?}");
    assert_eq!(centre[2], 26 + (14.0f32 * 0.2 + 0.5) as u8);
}

#[test]
fn backdrop_depth_occludes() {
    // Left half of the backdrop is a wall 2 units away, right half is empty.
    let (w, h) = (40u32, 20u32);
    let cam = Camera::look_at(
        Vec3::new(0.0, 0.0, 6.0),
        Vec3::ZERO,
        Vec3::new(0.0, 1.0, 0.0),
        1.0,
        2.0,
    )
    .unwrap();
    let cam = Camera {
        hither: 1.0,
        yon: 5000.0,
        ..cam
    };
    let wall = ((cam.depth_of_distance(5.0)) * 32768.0) as u16; // in front of the cube (at 6)
    let mut z = Zbmp::new(w as u16, h as u16).unwrap();
    for y in 0..h as usize {
        for x in 0..(w / 2) as usize {
            z.depth[y * w as usize + x] = wall;
        }
    }
    let img = IndexedImage::new(w, h, 7).unwrap();
    let bd = Backdrop {
        image: img,
        depth: z,
        color: None,
    };
    let mesh = cube(1);
    let (solid, _) = materials();
    let objects = [Object {
        mesh: &mesh,
        to_world: Mat34::scale(Vec3::new(6.0, 2.0, 1.0)),
        material: &solid,
    }];
    let lights = Light::default_rig();
    let scene = SceneDesc {
        camera: cam,
        background: Some(&bd),
        clear: Clear::Index(0),
        lights: &lights,
        objects: &objects,
    };
    let r = Renderer::default();
    let mut t = Target::new(w, h, ColorMode::Indexed).unwrap();
    r.render(&scene, &mut t).unwrap();
    let px = t.indices().unwrap();
    let row = &px[(h / 2 * w) as usize..((h / 2 + 1) * w) as usize];
    assert!(row[..(w / 2) as usize].iter().all(|&c| c == 7), "{row:?}");
    assert!(
        row[(w / 2) as usize..]
            .iter()
            .any(|&c| (26..=40).contains(&c)),
        "{row:?}"
    );

    // Supersampled render stays consistent with the backdrop scaling.
    let (img, _) = r.render_rgba(&scene, w, h, 3).unwrap();
    assert_eq!((img.width, img.height), (w, h));
}

#[test]
fn culling_and_two_sided() {
    let mesh = Mesh::build(
        &[
            Vec3::new(-1.0, -1.0, 0.0),
            Vec3::new(1.0, -1.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
        ],
        &[],
        &[Triangle {
            vertices: [0, 2, 1],
            smoothing: 1,
        }], // faces −Z, away from the camera
    );
    let cam = Camera::look_at(
        Vec3::new(0.0, 0.0, 4.0),
        Vec3::ZERO,
        Vec3::new(0.0, 1.0, 0.0),
        1.0,
        1.0,
    )
    .unwrap();
    let lights = Light::default_rig();
    let mut m = Material::solid(26, 14);
    let count = |m: &Material, cull: bool| {
        let objects = [Object {
            mesh: &mesh,
            to_world: Mat34::IDENTITY,
            material: m,
        }];
        let scene = SceneDesc {
            camera: cam,
            background: None,
            clear: Clear::Transparent,
            lights: &lights,
            objects: &objects,
        };
        let r = Renderer::new(
            Palette::studio(),
            RenderOptions {
                cull,
                ..RenderOptions::faithful()
            },
        );
        let mut t = Target::new(32, 32, ColorMode::Indexed).unwrap();
        r.render(&scene, &mut t).unwrap().pixels_written
    };
    assert_eq!(count(&m, true), 0);
    assert!(count(&m, false) > 50);
    m.two_sided = true;
    assert!(count(&m, true) > 50);
}

#[test]
fn degenerate_input_never_panics() {
    let nan = f32::NAN;
    let inf = f32::INFINITY;
    let pts = [
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(1e30, -1e30, 1e30),
        Vec3::new(nan, 0.0, 0.0),
        Vec3::new(inf, 1.0, -inf),
        Vec3::new(0.0, 0.0, 10.0), // at / behind the camera
        Vec3::new(0.0, 0.0, 9.999),
        Vec3::new(1.0, 1.0, -1e6), // beyond yon
        Vec3::new(1e5, 1e5, -2.0), // far off screen but in front
        Vec3::new(-1e5, -1e5, -2.0),
    ];
    let mut tris = Vec::new();
    for a in 0..pts.len() as u32 {
        for b in 0..pts.len() as u32 {
            for c in 0..pts.len() as u32 {
                tris.push(Triangle {
                    vertices: [a, b, c],
                    smoothing: (a + b) as u16 & 3,
                });
            }
        }
    }
    tris.push(Triangle {
        vertices: [0, 1, 99],
        smoothing: 1,
    });
    let mesh = Mesh::build(&pts, &[[nan, inf]], &tris);
    let mut tex = Material::solid(0, 15);
    tex.texture = Some(checker());
    tex.map_transform.m[0][0] = 1e30;
    let solid = Material::solid(250, 255);
    let cam = Camera::look_at(
        Vec3::new(0.0, 0.0, 10.0),
        Vec3::ZERO,
        Vec3::new(0.0, 1.0, 0.0),
        1.0,
        1.0,
    )
    .unwrap();
    let singular = Mat34::scale(Vec3::new(0.0, 1.0, 1.0));
    let nan_m = Mat34::translation(Vec3::new(nan, 0.0, 0.0));
    for opts in [
        RenderOptions::faithful(),
        RenderOptions::smooth(),
        RenderOptions {
            cull: false,
            ..RenderOptions::smooth()
        },
    ] {
        for to_world in [Mat34::IDENTITY, singular, nan_m] {
            for material in [&tex, &solid] {
                let objects = [Object {
                    mesh: &mesh,
                    to_world,
                    material,
                }];
                let mut lights = Light::default_rig();
                lights.push(Light {
                    kind: LightKind::Point,
                    attenuation: [0.0, 1.0, 1.0],
                    ..Light::directional(Vec3::new(0.0, -1.0, 0.0), 1.0)
                });
                lights.push(Light {
                    kind: LightKind::Spot {
                        inner: 0.1,
                        outer: 0.5,
                    },
                    to_world: Mat34::translation(Vec3::new(0.0, 0.0, 0.0)),
                    ..lights[0]
                });
                lights.push(Light {
                    to_world: nan_m,
                    ..lights[0]
                });
                let scene = SceneDesc {
                    camera: cam,
                    background: None,
                    clear: Clear::Rgba([1, 2, 3, 255]),
                    lights: &lights,
                    objects: &objects,
                };
                let r = Renderer::new(Palette::studio(), opts);
                for (w, h) in [(1, 1), (7, 3), (64, 64)] {
                    let mut t = Target::new(w, h, opts.mode).unwrap();
                    r.render(&scene, &mut t).unwrap();
                }
            }
        }
    }
    // Degenerate cameras.
    for cam in [
        Camera { fov: 0.0, ..cam },
        Camera {
            hither: 0.0,
            yon: 0.0,
            ..cam
        },
        Camera { aspect: 0.0, ..cam },
        Camera {
            to_world: singular,
            ..cam
        },
    ] {
        let objects = [Object {
            mesh: &mesh,
            to_world: Mat34::IDENTITY,
            material: &solid,
        }];
        let scene = SceneDesc {
            camera: cam,
            background: None,
            clear: Clear::Transparent,
            lights: &[],
            objects: &objects,
        };
        let mut t = Target::new(16, 16, ColorMode::TrueColor).unwrap();
        Renderer::new(Palette::studio(), RenderOptions::smooth())
            .render(&scene, &mut t)
            .unwrap();
    }
    assert!(Target::new(0, 5, ColorMode::Indexed).is_none());
    assert!(Target::new(u32::MAX, u32::MAX, ColorMode::Indexed).is_none());
}

#[test]
fn near_plane_clipping_keeps_visible_part() {
    // A big floor running from behind the camera to far away.
    let mesh = Mesh::build(
        &[
            Vec3::new(-50.0, -1.0, 50.0),
            Vec3::new(50.0, -1.0, 50.0),
            Vec3::new(50.0, -1.0, -50.0),
            Vec3::new(-50.0, -1.0, -50.0),
        ],
        &[],
        &[
            Triangle {
                vertices: [0, 1, 2],
                smoothing: 1,
            },
            Triangle {
                vertices: [0, 2, 3],
                smoothing: 1,
            },
        ],
    );
    let cam = Camera::look_at(
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(0.0, 0.0, -1.0),
        Vec3::new(0.0, 1.0, 0.0),
        1.2,
        1.0,
    )
    .unwrap();
    let cam = Camera {
        hither: 0.1,
        yon: 1000.0,
        ..cam
    };
    let m = Material::solid(26, 14);
    let objects = [Object {
        mesh: &mesh,
        to_world: Mat34::IDENTITY,
        material: &m,
    }];
    let lights = Light::default_rig();
    let scene = SceneDesc {
        camera: cam,
        background: None,
        clear: Clear::Transparent,
        lights: &lights,
        objects: &objects,
    };
    let mut t = Target::new(32, 32, ColorMode::Indexed).unwrap();
    let stats = Renderer::default().render(&scene, &mut t).unwrap();
    // Exactly the bottom half (below the horizon) is covered.
    assert_eq!(stats.pixels_written, 32 * 16, "{stats:?}");
}

/// A small triangle `d` units in front of a camera at the origin looking down −Z.
fn tri_at(d: f32) -> Mesh {
    let pos = [
        Vec3::new(-0.2, -0.2, -d),
        Vec3::new(0.2, -0.2, -d),
        Vec3::new(0.0, 0.2, -d),
    ];
    Mesh::build(
        &pos,
        &[[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
        &[Triangle {
            vertices: [0, 1, 2],
            smoothing: 0,
        }],
    )
}

fn origin_camera() -> Camera {
    Camera {
        to_world: Mat34::IDENTITY,
        hither: 1.0,
        yon: 5000.0,
        fov: 1.0,
        aspect: 1.0,
    }
}

fn draw_one(r: &Renderer, mesh: &Mesh, m: &Material, background: Option<&Backdrop>) -> RenderStats {
    let objects = [Object {
        mesh,
        to_world: Mat34::IDENTITY,
        material: m,
    }];
    let lights = Light::default_rig();
    let scene = SceneDesc {
        camera: origin_camera(),
        background,
        clear: Clear::Transparent,
        lights: &lights,
        objects: &objects,
    };
    let mut t = Target::new(64, 64, r.options.mode).unwrap();
    r.render(&scene, &mut t).unwrap()
}

#[test]
fn near_clip_is_at_brender_screen_z_zero() {
    // BRender clips at z' = 0: d = 2·yon·hither/(yon+hither) ≈ 2 for hither 1, yon 5000.
    let m = Material::solid(26, 14);
    for opts in [RenderOptions::faithful(), RenderOptions::smooth()] {
        let r = Renderer::new(Palette::studio(), opts);
        for (d, visible) in [(1.5, false), (1.9, false), (2.1, true), (10.0, true)] {
            let s = draw_one(&r, &tri_at(d), &m, None);
            assert_eq!(s.pixels_written > 0, visible, "d = {d}: {s:?}");
        }
    }
}

#[test]
fn invalid_faces_and_short_buffers_do_not_panic() {
    let m = Material::solid(26, 14);
    let r = Renderer::default();
    let mut mesh = tri_at(3.0);
    mesh.faces.push(MeshFace {
        vertices: [0, 1, 99],
        ..mesh.faces[0]
    });
    let s = draw_one(&r, &mesh, &m, None);
    assert_eq!(s.faces_invalid, 1, "{s:?}");
    assert!(s.pixels_written > 0);
    // A backdrop whose pixel and depth vectors are shorter than its size.
    let bd = Backdrop {
        image: IndexedImage {
            width: 64,
            height: 64,
            pixels: vec![7; 10],
            opaque: None,
        },
        depth: {
            let mut z = Zbmp::new(64, 64).unwrap();
            z.depth.truncate(10);
            z
        },
        color: None,
    };
    draw_one(&r, &tri_at(3.0), &m, Some(&bd));
}

#[test]
fn huge_texture_coordinates_wrap() {
    for (u, v) in [
        (3.0e9, -3.0e9),
        (f32::MAX, f32::MIN),
        (f32::INFINITY, f32::NAN),
        (1.0e30, 5.0),
    ] {
        let mut mesh = tri_at(3.0);
        for vx in &mut mesh.vertices {
            vx.uv = [u, v];
        }
        let (_, mut tex) = materials();
        tex.ks = 0.0;
        for opts in [RenderOptions::faithful(), RenderOptions::smooth()] {
            let r = Renderer::new(Palette::studio(), opts);
            draw_one(&r, &mesh, &tex, None);
        }
    }
}

#[test]
fn target_mode_must_match_the_options() {
    let scene = SceneDesc {
        camera: origin_camera(),
        background: None,
        clear: Clear::Transparent,
        lights: &[],
        objects: &[],
    };
    let mut t = Target::new(8, 8, ColorMode::TrueColor).unwrap();
    assert!(Renderer::default().render(&scene, &mut t).is_err());
    let mut t = Target::new(8, 8, ColorMode::Indexed).unwrap();
    assert!(Renderer::default().render(&scene, &mut t).is_ok());
}

#[test]
fn resampled_backdrop_colour_keeps_coverage_and_depth() {
    // A 4x2 backdrop with a hole, drawn at 8x4 with a resampled colour picture: colour
    // from the picture, holes and depth from the indexed image, nearest.
    let mut image = IndexedImage::new(4, 2, 7).unwrap();
    image.opaque = Some(vec![true, true, true, false, true, true, true, true]);
    let mut color = mm_image::RgbaImage {
        width: 8,
        height: 4,
        rgba: Vec::new(),
    };
    for y in 0..4u8 {
        for x in 0..8u8 {
            color.rgba.extend_from_slice(&[x * 30, y * 60, 9, 255]);
        }
    }
    let bd = Backdrop {
        image,
        depth: Zbmp::new(4, 2).unwrap(),
        color: Some(std::sync::Arc::new(color)),
    };
    let r = Renderer::new(Palette::studio(), RenderOptions::smooth());
    let scene = SceneDesc {
        camera: camera(8, 4),
        background: Some(&bd),
        clear: Clear::Rgba([1, 2, 3, 255]),
        lights: &[],
        objects: &[],
    };
    let mut t = Target::new(8, 4, ColorMode::TrueColor).unwrap();
    r.render(&scene, &mut t).unwrap();
    let px = t.rgba_pixels().unwrap();
    assert_eq!(px[0], [0, 0, 9, 255]);
    assert_eq!(px[3 * 8 + 5], [150, 180, 9, 255]);
    // Source pixel 3 (top right) is a hole: output pixels 6, 7 of rows 0, 1.
    assert_eq!(px[6], [1, 2, 3, 255]);
    assert_eq!(px[8 + 7], [1, 2, 3, 255]);
}

//! `mmscene` — render 3D Movie Maker actors and props over a background camera view, as a
//! PNG frame sequence (one frame per animation cel, 3DMM plays at 6 fps).
//!
//! ```text
//! mmscene --bkgd street --cam 1 --actor Alexander --actor "Bones@10,0,-5" \
//!         --action 1 --frames 12 -o frames/
//! ```
//!
//! Actors without `@x,y,z` stand on the camera's placement points (`CAM.apos`, then
//! `rgapos`, cycling — `BKGD::GetActorPlacePoint`), with their rest orientation and no
//! path rotation, like a freshly placed 3DMM actor.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use mm_bkgd::Background;
use mm_image::Palette;
use mm_math::{Mat34, Vec3};
use mm_model::ActorTemplate;
use mm_render::{
    Assets, Backdrop, Camera, Clear, ColorMode, Light, Object, RenderOptions, Renderer, SceneDesc,
    Target, math,
};

type Res<T> = Result<T, String>;

#[derive(Parser)]
#[command(
    name = "mmscene",
    version,
    about = "Render 3DMM actors over a background to PNG frames"
)]
struct Cli {
    /// The 3D Movie Maker content: the CD (its drive or mount point), an ISO image of it,
    /// or an installed `3D Movie Maker` folder. Found by itself when it is next to the
    /// programs, remembered in the settings file, on a CD in a drive, or in
    /// $MM_CONTENT_DIR. Repeat to add content packs or add-on product directories (also
    /// $MM_EXTRA_CONTENT).
    #[arg(long, value_name = "PATH")]
    content: Vec<PathBuf>,
    /// Background: case-insensitive substring of its name, or its chunk number.
    #[arg(long)]
    bkgd: Option<String>,
    /// Camera view index.
    #[arg(long, default_value_t = 0)]
    cam: usize,
    /// Actor or prop: `NAME` or `NAME@x,y,z` (world units). Repeatable.
    #[arg(long = "actor", value_name = "NAME[@x,y,z]")]
    actors: Vec<String>,
    /// Action index or name (actors lacking it use action 0).
    #[arg(long, default_value = "0")]
    action: String,
    /// Costume variant for every actor.
    #[arg(long, default_value_t = 0)]
    costume: usize,
    /// Extra rotation about the vertical axis, degrees.
    #[arg(long, default_value_t = 0.0)]
    yaw: f32,
    /// First cel.
    #[arg(long, default_value_t = 0)]
    start: i64,
    /// Number of frames (one cel each).
    #[arg(long, default_value_t = 1)]
    frames: u32,
    /// Output resolution multiplier over the 544×306 stage.
    #[arg(long, default_value_t = 1)]
    scale: u32,
    /// Supersampling factor (rendered at scale×ss, box-filtered down).
    #[arg(long, default_value_t = 1)]
    ss: u32,
    /// Truecolor with perspective-correct, bilinear textures instead of faithful 8-bit.
    #[arg(long)]
    smooth: bool,
    /// Light textures with a generated shade table (3DMM's own table leaves them unlit).
    #[arg(long)]
    lit_textures: bool,
    /// List backgrounds and their cameras, then exit.
    #[arg(long)]
    list: bool,
    /// Output directory (frame_0000.png, ...).
    #[arg(short, long, default_value = ".")]
    output: PathBuf,
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("mmscene: {e}");
            ExitCode::FAILURE
        }
    }
}

struct Actor {
    template: ActorTemplate,
    file: std::sync::Arc<mm_chunky::ChunkyFile>,
    action: usize,
    at: Vec3,
}

fn parse_spec(s: &str) -> Res<(String, Option<Vec3>)> {
    match s.rsplit_once('@') {
        Some((name, pos)) => {
            let v: Vec<f32> = pos
                .split(',')
                .map(|c| c.trim().parse::<f32>().map_err(|e| format!("{s}: {e}")))
                .collect::<Res<_>>()?;
            if v.len() != 3 {
                return Err(format!("{s}: expected NAME@x,y,z"));
            }
            Ok((name.to_string(), Some(Vec3::new(v[0], v[1], v[2]))))
        }
        None => Ok((s.to_string(), None)),
    }
}

fn run(cli: Cli) -> Res<()> {
    let (lib, _) = mm_content::locate::open_content(&cli.content)?;
    let product = lib.default_product().ok_or("no content product found")?;
    let bfile = product.file("bkgds.3cn").map_err(|e| e.to_string())?;
    let backgrounds = Background::load_all(&bfile).map_err(|e| e.to_string())?;
    if cli.list {
        for b in &backgrounds {
            println!(
                "{:>6}  {:<32} {} cameras",
                b.id.number.0,
                b.name,
                b.cameras.len()
            );
        }
        return Ok(());
    }
    let want = cli
        .bkgd
        .as_deref()
        .ok_or("--bkgd NAME is required (see --list)")?;
    let b = backgrounds
        .iter()
        .find(|b| want.parse::<u32>().is_ok_and(|n| n == b.id.number.0))
        .or_else(|| {
            let w = want.to_lowercase();
            backgrounds
                .iter()
                .find(|b| b.name.to_lowercase().contains(&w))
        })
        .ok_or_else(|| format!("no background matching {want:?}"))?;
    let cam = b
        .cameras
        .get(cli.cam)
        .ok_or_else(|| format!("{} has {} cameras", b.name, b.cameras.len()))?;
    let view = b.view(&bfile, cli.cam).map_err(|e| e.to_string())?;
    let backdrop = Backdrop::from_view(&view);
    let camera = Camera::from_record(&cam.record);
    let lights = Light::from_background(b);
    let places: Vec<Vec3> = std::iter::once(cam.record.place)
        .chain(cam.record.extra_places.iter().copied())
        .map(|p| p.to_f32())
        .collect();

    let mut actors = Vec::new();
    for (i, spec) in cli.actors.iter().enumerate() {
        let (name, at) = parse_spec(spec)?;
        let e = lib
            .find_template(&name)
            .ok_or_else(|| format!("no actor or prop {name:?}"))?;
        let r = lib.open_entry(e).map_err(|e| e.to_string())?;
        let template =
            ActorTemplate::load(&r.file, r.id.number).map_err(|e| format!("{name}: {e}"))?;
        let action = match cli.action.parse::<usize>() {
            Ok(n) if n < template.actions.len() => n,
            Ok(_) => 0,
            Err(_) => template.action_by_name(&cli.action).unwrap_or(0),
        };
        let at = at.unwrap_or(places[i % places.len()]);
        actors.push(Actor {
            template,
            file: r.file.clone(),
            action,
            at,
        });
    }

    let mut opts = if cli.smooth {
        RenderOptions::smooth()
    } else {
        RenderOptions::faithful()
    };
    opts.lit_textures = cli.lit_textures;
    let renderer = Renderer::new(b.screen_palette(&Palette::studio()), opts);
    let (w, h) = (544 * cli.scale.max(1), 306 * cli.scale.max(1));
    let ss = cli.ss.max(1);
    let mut target = Target::new(w * ss, h * ss, opts.mode).ok_or("output too large")?;
    std::fs::create_dir_all(&cli.output).map_err(|e| e.to_string())?;
    let mut assets: Vec<Assets> = actors
        .iter()
        .map(|_| Assets::new(renderer.shade_table().rows()))
        .collect();
    let yaw = math::rotate_y(cli.yaw.to_radians());
    let t0 = std::time::Instant::now();
    for frame in 0..cli.frames.max(1) {
        let cel = cli.start + frame as i64;
        let mut posed = Vec::new();
        for (a, cache) in actors.iter().zip(assets.iter_mut()) {
            let root = a
                .template
                .header
                .rest_matrix()
                .then(&yaw)
                .then(&Mat34::translation(a.at));
            let parts = a
                .template
                .pose_with(
                    a.action,
                    cel,
                    &a.template.costume_variant(cli.costume),
                    &root,
                )
                .map_err(|e| format!("{}: {e}", a.template.name))?;
            cache.prepare(&a.file, &parts);
            posed.push(parts);
        }
        let objects: Vec<Object> = actors
            .iter()
            .zip(&assets)
            .zip(&posed)
            .flat_map(|((a, cache), parts)| cache.objects(&a.template, parts))
            .collect();
        let scene = SceneDesc {
            camera,
            background: Some(&backdrop),
            clear: Clear::Index(0),
            lights: &lights,
            objects: &objects,
        };
        renderer
            .render(&scene, &mut target)
            .map_err(|e| format!("render: {e}"))?;
        let img = target.resolve(ss, renderer.palette());
        let path = cli.output.join(format!("frame_{frame:04}.png"));
        mm_image::png::save_rgba(&path, &img).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    let n = cli.frames.max(1);
    println!(
        "{} cam {}: {n} frame(s) {}x{} ({}) in {:.2?} -> {}",
        b.name,
        cli.cam,
        w,
        h,
        if opts.mode == ColorMode::Indexed {
            "indexed"
        } else {
            "truecolor"
        },
        t0.elapsed(),
        cli.output.display()
    );
    Ok(())
}

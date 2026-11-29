//! `mmactor` — list, inspect, pose and export 3D Movie Maker actors and
//! props as OBJ or binary glTF, or render a quick check image.

mod export;
mod raster;
mod scene;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use mm_content::{Entry, EntryKind, Library};
use mm_image::Palette;
use mm_math::Mat34;
use mm_model::{ActorTemplate, Body, Outfit};

type Res<T> = Result<T, String>;

/// `println!` that exits quietly when stdout is closed (e.g. piped to `head`).
macro_rules! out {
    ($($t:tt)*) => {{
        use std::io::Write as _;
        if let Err(e) = writeln!(std::io::stdout().lock(), $($t)*) {
            if e.kind() == std::io::ErrorKind::BrokenPipe {
                std::process::exit(0);
            }
        }
    }};
}

#[derive(Parser)]
#[command(
    name = "mmactor",
    version,
    about = "3D Movie Maker actors and props: list, inspect, export"
)]
struct Cli {
    /// Content directory (a product directory, `3D Movie Maker`'s parent or a
    /// `Microsoft Kids` tree). Defaults to $MM_CONTENT_DIR.
    #[arg(long, global = true, value_name = "DIR")]
    content: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(clap::Args, Clone)]
struct PoseArgs {
    /// Template name (case-insensitive) or TMPL chunk number
    name: String,
    /// Action index or name
    #[arg(long, default_value = "0")]
    action: String,
    /// Cel number (wraps around)
    #[arg(long, default_value_t = 0)]
    cel: i64,
    /// Costume variant: put the N-th costume of every body part set on (over the
    /// default costume, as a costume change in the studio would)
    #[arg(long, default_value_t = 0)]
    costume: usize,
    /// Apply the template's rest orientation (xa, ya, za)
    #[arg(long)]
    rest: bool,
}

#[derive(Subcommand)]
enum Cmd {
    /// List templates (actors and props)
    List {
        /// Also list 3-D text templates
        #[arg(long)]
        all: bool,
    },
    /// Show body parts, actions and costumes of a template
    Info {
        /// Template name or TMPL chunk number
        name: String,
    },
    /// Export a posed template as .obj (+ .mtl, textures) or .glb
    Export {
        #[command(flatten)]
        pose: PoseArgs,
        /// Output file (.obj or .glb)
        #[arg(short, long)]
        output: PathBuf,
    },
    /// Render a posed template to a PNG (front, side, top, 3/4 orthographic)
    Render {
        #[command(flatten)]
        pose: PoseArgs,
        /// Output PNG
        #[arg(short, long)]
        output: PathBuf,
        /// Tile size in pixels
        #[arg(long, default_value_t = 320)]
        size: u32,
        /// Draw triangle edges on top
        #[arg(long)]
        wire: bool,
        /// Projection of the views
        #[arg(long, value_enum, default_value_t = raster::Projection::Ortho)]
        projection: raster::Projection,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("mmactor: {e}");
            ExitCode::FAILURE
        }
    }
}

fn open_library(dir: Option<PathBuf>) -> Res<Library> {
    match dir {
        Some(d) => Library::open_dir(&d).map_err(|e| e.to_string()),
        None => Library::from_env().map_err(|e| format!("{e} (use --content DIR)")),
    }
}

fn load(lib: &Library, name: &str) -> Res<(Entry, mm_content::ChunkRef, ActorTemplate)> {
    let e = lib
        .find_template(name)
        .ok_or_else(|| format!("no template named {name:?} (try `mmactor list`)"))?
        .clone();
    let r = lib.open_entry(&e).map_err(|e| e.to_string())?;
    let t = ActorTemplate::load(&r.file, e.tag.cno).map_err(|err| format!("{}: {err}", e.name))?;
    Ok((e, r, t))
}

fn kind_name(k: EntryKind) -> &'static str {
    match k {
        EntryKind::Actor => "actor",
        EntryKind::Prop => "prop",
        EntryKind::Text => "3-D text",
        _ => "?",
    }
}

fn run(cli: Cli) -> Res<()> {
    let lib = open_library(cli.content)?;
    match cli.cmd {
        Cmd::List { all } => {
            out!(
                "{:<6} {:<10} {:<22} {:>5} {:>7} {:>8} {:>5}",
                "KIND",
                "CNO",
                "NAME",
                "PARTS",
                "ACTIONS",
                "COSTUMES",
                "SETS"
            );
            for e in lib.templates() {
                if e.kind == EntryKind::Text && !all {
                    continue;
                }
                let r = lib.open_entry(e).map_err(|e| e.to_string())?;
                match ActorTemplate::load(&r.file, e.tag.cno) {
                    Ok(t) => out!(
                        "{:<6} {:<10} {:<22} {:>5} {:>7} {:>8} {:>5}",
                        kind_name(e.kind),
                        e.tag.cno.to_string(),
                        e.name,
                        t.part_count(),
                        t.actions.len(),
                        t.custom_materials.len(),
                        t.set_count
                    ),
                    Err(err) => out!(
                        "{:<6} {:<10} {:<22} ({err})",
                        kind_name(e.kind),
                        e.tag.cno.to_string(),
                        e.name
                    ),
                }
            }
        }
        Cmd::Info { name } => {
            let (e, r, t) = load(&lib, &name)?;
            out!(
                "{} ({}) TMPL {} in {}",
                t.name,
                kind_name(e.kind),
                t.cno,
                r.file_name
            );
            let rest = t.header.rest_radians().map(f32::to_degrees);
            out!(
                "flags 0x{:x}{}  rest orientation {:.1}/{:.1}/{:.1} deg",
                t.header.flags,
                if t.header.only_custom_costumes() {
                    " (custom costumes only)"
                } else {
                    ""
                },
                rest[0],
                rest[1],
                rest[2]
            );
            out!("\nbody parts: {} in {} sets", t.part_count(), t.set_count);
            for i in 0..t.part_count() {
                let depth = depth_of(&t.parents, i);
                out!(
                    "  {:>3} {}parent {:>3}  set {}",
                    i,
                    "  ".repeat(depth),
                    t.parents[i],
                    t.part_sets[i]
                );
            }
            out!("\nactions: {}", t.actions.len());
            for (i, a) in t.actions.iter().enumerate() {
                out!(
                    "  {:>3} {:<24} {:>3} cels  {:>3} matrices  dist {:>7.2}{}{}",
                    i,
                    a.name,
                    a.cels.len(),
                    a.matrices.len(),
                    a.loop_distance(),
                    if a.is_static() { "  static" } else { "" },
                    if a.sounds.is_empty() {
                        String::new()
                    } else {
                        format!("  {} sounds", a.sounds.len())
                    }
                );
            }
            out!("\ncostumes (cmids per body part set; first is the default):");
            for s in 0..t.set_count {
                let list = t.costumes.get(s).cloned().unwrap_or_default();
                out!(
                    "  set {s}: {:?}{}",
                    list,
                    if t.is_accessory_set(s) {
                        "  (accessory)"
                    } else {
                        ""
                    }
                );
            }
            out!(
                "\nmodels: {}  custom materials: {}",
                t.models.len(),
                t.custom_materials.len()
            );
            let th: Vec<_> = lib.thumbnails_for(&e.tag).collect();
            for th in th {
                out!(
                    "thumbnail: {} {} in {}",
                    th.id,
                    th.image.map(|i| i.to_string()).unwrap_or_default(),
                    th.file_name
                );
            }
        }
        Cmd::Export { pose, output } => {
            let (e, r, t) = load(&lib, &pose.name)?;
            let mut body = posed_body(&t, &pose)?;
            let parts: Vec<_> = body.parts(&t).map_err(|e| e.to_string())?.collect();
            let sc = scene::build(&parts, &r.file, &Palette::studio());
            let ext = output
                .extension()
                .and_then(|x| x.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let title = e.name.clone();
            match ext.as_str() {
                "obj" => {
                    let files = export::write_obj(&sc, &output, &title)?;
                    for f in files {
                        out!("wrote {}", f.display());
                    }
                }
                "glb" => {
                    export::write_glb(&sc, &output, &title)?;
                    out!("wrote {}", output.display());
                }
                _ => return Err("output must end in .obj or .glb".into()),
            }
            out!(
                "{} meshes, {} triangles, {} materials",
                sc.meshes.len(),
                sc.triangle_count(),
                sc.materials.len()
            );
        }
        Cmd::Render {
            pose,
            output,
            size,
            wire,
            projection,
        } => {
            let (_, r, t) = load(&lib, &pose.name)?;
            let mut body = posed_body(&t, &pose)?;
            let parts: Vec<_> = body.parts(&t).map_err(|e| e.to_string())?.collect();
            let img = raster::render(
                &parts,
                &r.file,
                &raster::standard_views(),
                size.clamp(16, 4096),
                wire,
                projection,
            )?;
            mm_image::png::save_rgba(&output, &img).map_err(|e| e.to_string())?;
            if let Some((lo, hi)) = scene::build(&parts, &r.file, &Palette::studio()).bounds() {
                out!("bounds {lo:.2?} .. {hi:.2?}");
            }
            out!("wrote {}", output.display());
        }
    }
    Ok(())
}

fn depth_of(parents: &[i16], mut i: usize) -> usize {
    let mut d = 0;
    while let Some(&p) = parents.get(i) {
        if p < 0 || d > parents.len() {
            break;
        }
        i = p as usize;
        d += 1;
    }
    d
}

/// A body wearing the default costume, then the chosen costume variant, posed at the
/// chosen cel (`TMPL::PbodyCreate`, costume events, `FSetActnCel`, `LocateOrient`).
fn posed_body(t: &ActorTemplate, pose: &PoseArgs) -> Res<Body> {
    let action = match pose.action.parse::<usize>() {
        Ok(i) => i,
        Err(_) => t
            .action_by_name(&pose.action)
            .ok_or_else(|| format!("no action {:?}", pose.action))?,
    };
    let root = if pose.rest {
        t.header.rest_matrix()
    } else {
        Mat34::IDENTITY
    };
    let mut body = Body::new(t)
        .or_else(|_| Body::bare(t))
        .map_err(|e| e.to_string())?;
    body.wear(t, &Outfit::from(&t.costume_variant(pose.costume)))
        .map_err(|e| e.to_string())?;
    body.set_action_cel(t, action, pose.cel)
        .map_err(|e| e.to_string())?;
    body.locate(root);
    Ok(body)
}

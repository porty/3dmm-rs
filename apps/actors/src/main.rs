//! `mmactor` — list, inspect, pose and export 3D Movie Maker actors and
//! props as OBJ or binary glTF, render a quick check image, and import glTF
//! actors and props into content packs (`docs/import.md`).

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
    about = "3D Movie Maker actors and props: list, inspect, export, import from glTF or FBX"
)]
struct Cli {
    /// The 3D Movie Maker content: the CD (its drive or mount point), an ISO image of it,
    /// or an installed `3D Movie Maker` folder. Found by itself when it is next to the
    /// programs, remembered in the settings file, on a CD in a drive, or in
    /// $MM_CONTENT_DIR. Repeat to add content packs or add-on product directories (also
    /// $MM_EXTRA_CONTENT).
    #[arg(long, global = true, value_name = "PATH")]
    content: Vec<PathBuf>,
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
    /// Export a posed template as .obj (+ .mtl, textures) or .glb, or with --template
    /// the whole template (body part tree, every action, costumes) as .glb
    Export {
        #[command(flatten)]
        pose: PoseArgs,
        /// Output file (.obj or .glb)
        #[arg(short, long)]
        output: PathBuf,
        /// The whole template as an animated, re-importable .glb (ignores the pose)
        #[arg(long)]
        template: bool,
    },
    /// Import a glTF 2.0 (.glb, or .gltf with its files) or FBX (binary or ASCII, e.g.
    /// from Unreal Engine or Blender) actor or prop into a content pack, adding or
    /// replacing the template of that name. The format is told by the file's contents.
    Import {
        /// The .glb, .gltf or .fbx file
        input: PathBuf,
        /// An FBX file with more animations of the same skeleton (Unreal exports one
        /// animation sequence per file); repeatable. Matched to the input's bones by name
        #[arg(long = "anim", value_name = "FBX")]
        anims: Vec<PathBuf>,
        /// Keep Unreal's collision and socket helpers (UCX_, UBX_, USP_, UCP_, SOCKET_
        /// nodes), left out of an FBX by default
        #[arg(long)]
        keep_helpers: bool,
        /// The pack's directory (its name is the product's short name; made if missing)
        #[arg(long, value_name = "DIR")]
        pack: PathBuf,
        /// Template name (default: the file's 3dmm_name, else the file name)
        #[arg(long)]
        name: Option<String>,
        /// Actor or prop (default: the file's 3dmm_kind, else actor)
        #[arg(long, value_enum)]
        kind: Option<KindArg>,
        /// The pack's product sid (new packs; default from its name, 100-899)
        #[arg(long)]
        sid: Option<i32>,
        /// The pack's long product name (new packs; default: the short name)
        #[arg(long)]
        long_name: Option<String>,
        /// 3DMM units per metre (default: the file's, else 10; actors are 15-19 tall). FBX
        /// units (Unreal's cm) are converted to metres first
        #[arg(long)]
        scale: Option<f64>,
        /// Scale so the first pose is this many units tall (overrides --scale)
        #[arg(long)]
        height: Option<f64>,
        /// Distance per cel for every animation (makes them walk-like)
        #[arg(long)]
        step: Option<f64>,
        /// Cels per second when sampling animations
        #[arg(long, default_value_t = 6.0)]
        fps: f64,
        /// Dither textures when reducing them to the palette
        #[arg(long)]
        dither: bool,
        /// Largest texture side; bigger ones are scaled down
        #[arg(long, default_value_t = 512)]
        max_texture: u32,
        /// Scene index (default: the file's default scene)
        #[arg(long)]
        scene: Option<usize>,
    },
    /// List a content pack's templates, remove one, or write its registry snippet
    Pack {
        /// The pack's directory
        dir: PathBuf,
        /// Remove the template of this name
        #[arg(long)]
        remove: Option<String>,
        /// Write a .reg file registering the pack with retail 3D Movie Maker
        #[arg(long, value_name = "FILE")]
        reg: Option<PathBuf>,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
enum KindArg {
    Actor,
    Prop,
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

fn open_library(dirs: &[PathBuf]) -> Res<Library> {
    mm_content::locate::open_content(dirs).map(|(lib, _)| lib)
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
    let cmd = match cli.cmd {
        Cmd::Import {
            input,
            anims,
            keep_helpers,
            pack,
            name,
            kind,
            sid,
            long_name,
            scale,
            height,
            step,
            fps,
            dither,
            max_texture,
            scene,
        } => {
            let opts = mm_gltf::ImportOptions {
                name,
                kind: kind.map(|k| match k {
                    KindArg::Actor => mm_gltf::Kind::Actor,
                    KindArg::Prop => mm_gltf::Kind::Prop,
                }),
                scale,
                height,
                fps,
                step,
                dither,
                max_texture,
                scene,
                keep_helpers,
            };
            return import_into_pack(&input, &anims, &pack, opts, sid, long_name.as_deref());
        }
        Cmd::Pack { dir, remove, reg } => return pack_cmd(&dir, remove.as_deref(), reg.as_deref()),
        cmd => cmd,
    };
    let lib = open_library(&cli.content)?;
    match cmd {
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
        Cmd::Export {
            pose,
            output,
            template: true,
        } => {
            let (_, r, t) = load(&lib, &pose.name)?;
            let glb = mm_gltf::export_template(&t, &r.file).map_err(|e| e.to_string())?;
            std::fs::write(&output, glb).map_err(|e| format!("{}: {e}", output.display()))?;
            out!(
                "wrote {} ({} body parts, {} actions)",
                output.display(),
                t.part_count(),
                t.actions.len()
            );
        }
        Cmd::Export { pose, output, .. } => {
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
        // Handled before the library is opened.
        Cmd::Import { .. } | Cmd::Pack { .. } => {}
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

/// `mmactor import`: a glTF or FBX file (and FBX animation files) into a pack.
fn import_into_pack(
    input: &std::path::Path,
    anims: &[PathBuf],
    pack_dir: &std::path::Path,
    opts: mm_gltf::ImportOptions,
    sid: Option<i32>,
    long_name: Option<&str>,
) -> Res<()> {
    let data = std::fs::read(input).map_err(|e| format!("{}: {e}", input.display()))?;
    let base = input
        .parent()
        .map(std::path::Path::to_path_buf)
        .unwrap_or_default();
    let resolve = move |uri: &str| mm_gltf::import::read_relative(&base, uri);
    let mut pack =
        mm_gltf::Pack::open_or_create(pack_dir, long_name, sid).map_err(|e| e.to_string())?;
    let named = opts.name.is_some();
    let anim_data: Vec<Vec<u8>> = anims
        .iter()
        .map(|a| std::fs::read(a).map_err(|e| format!("{}: {e}", a.display())))
        .collect::<Res<_>>()?;
    let stem = |p: &std::path::Path| {
        p.file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let mut imp = if mm_gltf::fbx::is_fbx(&data) {
        if !anim_data.iter().all(|a| mm_gltf::fbx::is_fbx(a)) {
            return Err("--anim: the animation files must be FBX".into());
        }
        // File names name the sequences Unreal exports as "Unreal Take".
        let names: Vec<String> = anims.iter().map(|a| stem(a)).collect();
        let refs: Vec<mm_gltf::fbx::Named<'_>> = anim_data
            .iter()
            .zip(&names)
            .map(|(d, n)| mm_gltf::fbx::Named { name: n, data: d })
            .collect();
        let main = stem(input);
        mm_gltf::fbx::import_with_animations(
            mm_gltf::fbx::Named {
                name: &main,
                data: &data,
            },
            &refs,
            Some(&resolve),
            &opts,
        )
    } else if anim_data.is_empty() {
        mm_gltf::import(&data, Some(&resolve), &opts)
    } else {
        return Err("--anim: the input and the animation files must be FBX".into());
    }
    .map_err(|e| format!("{}: {e}", input.display()))?;
    // Nothing in the file names it: use the file's name.
    if !named
        && imp.template.name == mm_gltf::import::DEFAULT_NAME
        && let Some(stem) = input.file_stem()
    {
        imp.template.name = stem.to_string_lossy().into_owned();
    }
    for w in &imp.warnings {
        eprintln!("mmactor: warning: {w}");
    }
    let replaced = pack
        .entries()
        .iter()
        .any(|e| e.name.eq_ignore_ascii_case(&imp.template.name));
    let cno = pack
        .add(&imp.template, imp.kind)
        .map_err(|e| e.to_string())?;
    pack.save().map_err(|e| e.to_string())?;
    let t = &imp.template;
    out!(
        "{} {} {:?} as TMPL {} in {} (product \"{}\", sid {})",
        if replaced { "replaced" } else { "added" },
        imp.kind.name(),
        t.name,
        cno,
        pack.content_path().display(),
        pack.title(),
        pack.sid()
    );
    out!(
        "  {} body parts, {} models, {} materials, {} textures, {} costumes",
        t.parents.len(),
        t.models.len() + t.accessories.len(),
        t.materials.len(),
        t.textures.len(),
        t.costumes.len()
    );
    for a in &t.actions {
        let dist: f64 = a.cels.iter().map(|c| f64::from(c.distance) / 65536.0).sum();
        out!(
            "  action {:?}: {} cels{}",
            a.name,
            a.cels.len(),
            if a.flags & mm_model::tmpl::FACTN_STATIC != 0 {
                "  stationary".to_string()
            } else {
                format!("  moves {dist:.1} units")
            }
        );
    }
    Ok(())
}

/// `mmactor pack`.
fn pack_cmd(dir: &std::path::Path, remove: Option<&str>, reg: Option<&std::path::Path>) -> Res<()> {
    if !dir.join("products.tsv").is_file() {
        return Err(format!(
            "{}: not a content pack (no products.tsv)",
            dir.display()
        ));
    }
    let mut pack = mm_gltf::Pack::open_or_create(dir, None, None).map_err(|e| e.to_string())?;
    if let Some(name) = remove {
        if !pack.remove(name).map_err(|e| e.to_string())? {
            return Err(format!("no template {name:?} in the pack"));
        }
        pack.save().map_err(|e| e.to_string())?;
        out!("removed {name:?}");
    }
    if let Some(path) = reg {
        std::fs::write(path, pack.reg_snippet()).map_err(|e| format!("{}: {e}", path.display()))?;
        out!("wrote {}", path.display());
    }
    out!(
        "product \"{}\" sid {} in {}",
        pack.title(),
        pack.sid(),
        pack.dir().display()
    );
    for e in pack.entries() {
        out!(
            "  {:<6} {:<10} {}",
            e.kind.name(),
            e.cno.to_string(),
            e.name
        );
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

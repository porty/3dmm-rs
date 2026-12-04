//! `mmbkgd` — list, render and export 3D Movie Maker backgrounds, decode any image chunk
//! (MBMP, MASK, TMAP, ZBMP, GLCR) to PNG, and import glTF rooms into content packs as
//! backgrounds (`mmbkgd import`, see `docs/import.md`).

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};
use mm_bkgd::{Background, View};
use mm_chunky::ChunkyFile;
use mm_core::{ChunkNumber, ChunkTag};
use mm_image::{ImageChunk, Palette, RgbaImage, decode_chunk, is_image_tag, png};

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
    name = "mmbkgd",
    version,
    about = "3D Movie Maker backgrounds and image chunks"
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
struct BkgdFile {
    /// The background file (default: bkgds.3cn of the content, see --content)
    #[arg(long, short = 'f', value_name = "FILE")]
    file: Option<PathBuf>,
}

#[derive(Copy, Clone, PartialEq, Eq, ValueEnum)]
enum PaletteKind {
    /// The studio palette (SOCPAL.BMP), patched with a background's GLCR when one applies
    Studio,
    /// Grey ramp: index i shows as (i, i, i)
    Gray,
}

#[derive(Subcommand)]
enum Cmd {
    /// List backgrounds: number, name and camera count
    List {
        #[command(flatten)]
        file: BkgdFile,
    },
    /// Show a background's cameras, lights, sound and palette
    Info {
        /// Background name (case-insensitive substring) or chunk number
        background: String,
        #[command(flatten)]
        file: BkgdFile,
    },
    /// Render one camera view to PNG
    Render {
        /// Background name (case-insensitive substring) or chunk number
        background: String,
        /// Camera index (0-based)
        #[arg(long, default_value_t = 0)]
        cam: usize,
        /// Output PNG
        #[arg(short = 'o', long)]
        out: PathBuf,
        /// Write the depth buffer visualisation instead of the picture
        #[arg(long)]
        depth: bool,
        #[arg(long, value_enum, default_value_t = PaletteKind::Studio)]
        palette: PaletteKind,
        #[command(flatten)]
        file: BkgdFile,
    },
    /// Render every camera of every background (picture and depth) into a directory
    ExportAll {
        #[arg(short = 'o', long)]
        out: PathBuf,
        #[command(flatten)]
        file: BkgdFile,
    },
    /// Write a background's screen palette (or the studio palette) as a 16x16 swatch PNG
    Palette {
        /// Background name or number; omit for the studio palette
        background: Option<String>,
        #[arg(short = 'o', long)]
        out: PathBuf,
        /// Pixels per swatch cell
        #[arg(long, default_value_t = 16)]
        cell: u32,
        #[command(flatten)]
        file: BkgdFile,
    },
    /// Decode one image chunk (MBMP, MASK, TMAP, ZBMP, GLCR) of any chunky file to PNG
    Mbmp {
        file: PathBuf,
        ctg: ChunkTag,
        cno: ChunkNumber,
        #[arg(short = 'o', long)]
        out: PathBuf,
        /// Patch the studio palette with this background's GLCR (name or number, read from
        /// the content's bkgds.3cn or --bkgd-file)
        #[arg(long)]
        bkgd: Option<String>,
        #[arg(long)]
        bkgd_file: Option<PathBuf>,
        #[arg(long, value_enum, default_value_t = PaletteKind::Studio)]
        palette: PaletteKind,
    },
    /// Decode every image chunk of a chunky file to PNGs in a directory
    Images {
        file: PathBuf,
        #[arg(short = 'o', long)]
        out: PathBuf,
        #[arg(long, value_enum, default_value_t = PaletteKind::Studio)]
        palette: PaletteKind,
    },
    /// Import a glTF 2.0 (.glb, or .gltf with its files) or FBX (e.g. an Unreal level)
    /// room into a content pack as a background: each camera becomes a view, rendered
    /// with its depth buffer; replaces the background of that name. The format is told by
    /// the file's contents
    Import(ImportArgs),
    /// List a content pack's backgrounds, or remove one
    Pack {
        /// The pack's directory
        dir: PathBuf,
        /// Remove the background of this name
        #[arg(long)]
        remove: Option<String>,
    },
}

#[derive(clap::Args)]
struct ImportArgs {
    /// The .glb, .gltf or .fbx file
    input: PathBuf,
    /// Keep Unreal's collision and socket helpers (UCX_, UBX_, USP_, UCP_, SOCKET_
    /// nodes), left out of an FBX by default
    #[arg(long)]
    keep_helpers: bool,
    /// The pack's directory (its name is the product's short name; made if missing)
    #[arg(long, value_name = "DIR")]
    pack: PathBuf,
    /// Background name (default: the file's name); " Background" is appended as on the
    /// shipped ones
    #[arg(long)]
    name: Option<String>,
    /// Supersampling per axis for anti-aliasing (1-8)
    #[arg(long, default_value_t = 3)]
    ss: u32,
    /// Dither the pictures when reducing them to the palette
    #[arg(long)]
    dither: bool,
    /// Place this many cameras around the room when the file has none
    #[arg(long, value_name = "N")]
    auto_cameras: Option<usize>,
    /// The floor's height in metres (default: a node named floor/ground, else the
    /// largest upward-facing surface)
    #[arg(long)]
    floor: Option<f64>,
    /// 3DMM units per metre (default 10, the actor importer's)
    #[arg(long)]
    scale: Option<f64>,
    /// Colour where nothing is drawn, as RRGGBB
    #[arg(long, default_value = "000000")]
    sky: String,
    /// The darkest a lit surface gets, as a fraction of its lit colour (0-1)
    #[arg(long, default_value_t = 0.25)]
    ambient: f64,
    /// Largest texture side; bigger ones are scaled down
    #[arg(long, default_value_t = 1024)]
    max_texture: u32,
    /// Scene index (default: the file's default scene)
    #[arg(long)]
    scene: Option<usize>,
    /// The pack's product sid (new packs; default from its name, 100-899)
    #[arg(long)]
    sid: Option<i32>,
    /// The pack's long product name (new packs; default: the short name)
    #[arg(long)]
    long_name: Option<String>,
    /// Also write each view's picture, depth buffer and thumbnail as PNGs here
    #[arg(long, value_name = "DIR")]
    preview: Option<PathBuf>,
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("mmbkgd: {e}");
            ExitCode::FAILURE
        }
    }
}

fn open(path: &Path) -> Res<ChunkyFile> {
    ChunkyFile::open(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// The background file: `--file`, else the content's `bkgds.3cn` (see `--content`).
fn background_file(f: &Option<PathBuf>, content: &[PathBuf]) -> Res<std::sync::Arc<ChunkyFile>> {
    if let Some(p) = f {
        return open(p).map(std::sync::Arc::new);
    }
    let (lib, loc) = mm_content::locate::open_content(content)?;
    let product = lib
        .default_product()
        .ok_or_else(|| format!("no 3D Movie Maker product in {}", loc.describe()))?;
    product
        .file("bkgds.3cn")
        .map_err(|e| format!("bkgds.3cn in {}: {e}", loc.describe()))
}

fn find_background(file: &ChunkyFile, key: &str) -> Res<Background> {
    let all = mm_bkgd::list(file);
    let by_cno = key.parse::<ChunkNumber>().ok();
    let lower = key.to_lowercase();
    let hits: Vec<_> = all
        .iter()
        .filter(|b| Some(b.cno) == by_cno || b.name.to_lowercase().contains(&lower))
        .collect();
    let pick = match hits.as_slice() {
        [] => return Err(format!("no background matches {key:?}")),
        [one] => *one,
        many => many
            .iter()
            .find(|b| Some(b.cno) == by_cno || b.name.eq_ignore_ascii_case(key))
            .copied()
            .ok_or_else(|| {
                let names: Vec<_> = many.iter().map(|b| b.name.as_str()).collect();
                format!("{key:?} is ambiguous: {}", names.join(", "))
            })?,
    };
    Background::load(file, pick.cno).map_err(|e| e.to_string())
}

fn base_palette(kind: PaletteKind) -> Palette {
    match kind {
        PaletteKind::Studio => Palette::studio(),
        PaletteKind::Gray => Palette::grayscale(),
    }
}

fn save_rgba(path: &Path, img: &RgbaImage) -> Res<()> {
    png::save_rgba(path, img).map_err(|e| format!("{}: {e}", path.display()))
}

fn save_view(path: &Path, view: &View, palette: &Palette, depth: bool) -> Res<()> {
    if depth {
        png::save_gray(path, &view.depth_gray()).map_err(|e| format!("{}: {e}", path.display()))
    } else {
        save_rgba(path, &view.rgba(palette))
    }
}

fn swatch(palette: &Palette, cell: u32) -> RgbaImage {
    let cell = cell.clamp(1, 64);
    let n = 16 * cell;
    let mut rgba = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        for x in 0..n {
            let [r, g, b] = palette.get(((y / cell) * 16 + x / cell) as u8);
            rgba.extend_from_slice(&[r, g, b, 255]);
        }
    }
    RgbaImage {
        width: n,
        height: n,
        rgba,
    }
}

fn sanitize(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn run(cli: Cli) -> Res<()> {
    match cli.cmd {
        Cmd::Import(args) => return import(&args),
        Cmd::Pack { dir, remove } => return pack_cmd(&dir, remove.as_deref()),
        Cmd::List { file } => {
            let f = background_file(&file.file, &cli.content)?;
            out!("{:>10}  {:>4}  NAME", "CNO", "CAMS");
            for b in mm_bkgd::list(&f) {
                out!("{:>#10x}  {:>4}  {}", b.cno.0, b.cameras, b.name);
            }
        }
        Cmd::Info { background, file } => {
            let f = background_file(&file.file, &cli.content)?;
            let b = find_background(&f, &background)?;
            out!("{} ({})", b.name, b.id);
            out!(
                "palette: {} entries from index {}",
                b.palette.as_ref().map_or(0, |p| p.entries.len()),
                b.header.index_base
            );
            if let Some(s) = b.sound.as_ref().filter(|s| !s.is_none()) {
                out!(
                    "sound: {} {} (sid {}), volume {:#x}, loop {}",
                    s.sound.ctg,
                    s.sound.cno,
                    s.sound.sid,
                    s.volume,
                    s.looping != 0
                );
            }
            for (i, l) in b.lights.iter().enumerate() {
                let p = l.matrix.translation().to_f32();
                let d = l.direction();
                out!(
                    "light {i}: {:?}{} intensity {:.3} at ({:.1}, {:.1}, {:.1}) dir ({:.2}, {:.2}, {:.2})",
                    l.kind(),
                    if l.view_space() { " (view)" } else { "" },
                    l.intensity.to_f32(),
                    p.x,
                    p.y,
                    p.z,
                    d.x,
                    d.y,
                    d.z
                );
            }
            for (i, c) in b.cameras.iter().enumerate() {
                let r = &c.record;
                let p = r.position();
                let d = r.forward();
                out!(
                    "cam {i:>2} {}: pos ({:.1}, {:.1}, {:.1}) look ({:.2}, {:.2}, {:.2}) fov {:.1}° near {} far {} places {}",
                    c.id,
                    p.x,
                    p.y,
                    p.z,
                    d.x,
                    d.y,
                    d.z,
                    r.fov.to_degrees(),
                    r.hither,
                    r.yon,
                    1 + r.extra_places.len()
                );
            }
        }
        Cmd::Render {
            background,
            cam,
            out,
            depth,
            palette,
            file,
        } => {
            let f = background_file(&file.file, &cli.content)?;
            let b = find_background(&f, &background)?;
            let view = b.view(&f, cam).map_err(|e| e.to_string())?;
            let pal = match palette {
                PaletteKind::Studio => b.screen_palette(&Palette::studio()),
                PaletteKind::Gray => Palette::grayscale(),
            };
            save_view(&out, &view, &pal, depth)?;
            let (w, h) = view.size();
            eprintln!("{} cam {cam}: {w}x{h} -> {}", b.name, out.display());
        }
        Cmd::ExportAll { out, file } => {
            let f = background_file(&file.file, &cli.content)?;
            std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
            let mut n = 0;
            for b in Background::load_all(&f).map_err(|e| e.to_string())? {
                let pal = b.screen_palette(&Palette::studio());
                let stem = format!("{:02}-{}", b.id.number.0, sanitize(&b.name));
                save_rgba(&out.join(format!("{stem}-palette.png")), &swatch(&pal, 8))?;
                for i in 0..b.cameras.len() {
                    let view = b.view(&f, i).map_err(|e| e.to_string())?;
                    save_view(
                        &out.join(format!("{stem}-cam{i:02}.png")),
                        &view,
                        &pal,
                        false,
                    )?;
                    save_view(
                        &out.join(format!("{stem}-cam{i:02}-depth.png")),
                        &view,
                        &pal,
                        true,
                    )?;
                    n += 1;
                }
            }
            eprintln!("{n} views written to {}", out.display());
        }
        Cmd::Palette {
            background,
            out,
            cell,
            file,
        } => {
            let pal = match background {
                Some(key) => {
                    let f = background_file(&file.file, &cli.content)?;
                    find_background(&f, &key)?.screen_palette(&Palette::studio())
                }
                None => Palette::studio(),
            };
            save_rgba(&out, &swatch(&pal, cell))?;
        }
        Cmd::Mbmp {
            file,
            ctg,
            cno,
            out,
            bkgd,
            bkgd_file,
            palette,
        } => {
            let f = open(&file)?;
            let mut pal = base_palette(palette);
            if let Some(key) = bkgd {
                let bf = background_file(&bkgd_file, &cli.content)?;
                pal = find_background(&bf, &key)?.screen_palette(&pal);
            }
            let data = f.data_of(ctg, cno).map_err(|e| e.to_string())?;
            let chunk = decode_chunk(ctg, &data).map_err(|e| e.to_string())?;
            write_chunk(&out, &chunk, &pal)?;
        }
        Cmd::Images { file, out, palette } => {
            let f = open(&file)?;
            let pal = base_palette(palette);
            std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
            let mut n = 0;
            for c in f.chunks().iter().filter(|c| is_image_tag(c.id.tag)) {
                let data = f.data(c).map_err(|e| e.to_string())?;
                let chunk = decode_chunk(c.id.tag, &data).map_err(|e| format!("{}: {e}", c.id))?;
                let name = format!(
                    "{}-{:08x}.png",
                    sanitize(c.id.tag.to_string().trim()),
                    c.id.number.0
                );
                if write_chunk(&out.join(name), &chunk, &pal)? {
                    n += 1;
                }
            }
            eprintln!("{n} images written to {}", out.display());
        }
    }
    Ok(())
}

/// Writes a decoded chunk as PNG; returns false if it has no pixels.
fn write_chunk(out: &Path, chunk: &ImageChunk, pal: &Palette) -> Res<bool> {
    let img: RgbaImage = match chunk {
        ImageChunk::Mbmp(m) => {
            if m.width() == 0 || m.height() == 0 {
                return Ok(false);
            }
            m.to_image().to_rgba_image(pal)
        }
        ImageChunk::Tmap(t) => t.to_image().map_err(|e| e.to_string())?.to_rgba_image(pal),
        ImageChunk::Zbmp(z) => {
            if z.depth.is_empty() {
                return Ok(false);
            }
            png::save_gray(out, &z.to_gray(true)).map_err(|e| e.to_string())?;
            return Ok(true);
        }
        ImageChunk::Palette(t) => {
            let p = Palette::black().with_overlay(0, t);
            swatch(&p, 8)
        }
    };
    save_rgba(out, &img)?;
    Ok(true)
}

fn parse_rgb(s: &str) -> Res<[u8; 3]> {
    let s = s.trim_start_matches('#');
    let v = (s.len() == 6)
        .then(|| u32::from_str_radix(s, 16).ok())
        .flatten()
        .ok_or_else(|| format!("{s:?}: expected a colour as RRGGBB"))?;
    Ok([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

/// `mmbkgd import`.
fn import(a: &ImportArgs) -> Res<()> {
    let data = std::fs::read(&a.input).map_err(|e| format!("{}: {e}", a.input.display()))?;
    let base = a.input.parent().map(Path::to_path_buf).unwrap_or_default();
    let resolve = move |uri: &str| mm_gltf::import::read_relative(&base, uri);
    let opts = mm_gltf::RoomOptions {
        name: a.name.clone(),
        scale: a.scale,
        ss: a.ss,
        dither: a.dither,
        auto_cameras: a.auto_cameras,
        floor: a.floor,
        scene: a.scene,
        max_texture: a.max_texture,
        sky: parse_rgb(&a.sky)?,
        ambient: a.ambient,
        keep_helpers: a.keep_helpers,
        ..mm_gltf::RoomOptions::default()
    };
    let mut room = mm_gltf::import_room(&data, Some(&resolve), &opts)
        .map_err(|e| format!("{}: {e}", a.input.display()))?;
    if a.name.is_none()
        && room.background.name == mm_gltf::room::DEFAULT_NAME
        && let Some(stem) = a.input.file_stem()
    {
        room.background.name = mm_gltf::room::background_name(&stem.to_string_lossy());
    }
    for w in &room.warnings {
        eprintln!("mmbkgd: warning: {w}");
    }
    let mut pack = mm_gltf::Pack::open_or_create(&a.pack, a.long_name.as_deref(), a.sid)
        .map_err(|e| e.to_string())?;
    let replaced = pack
        .backgrounds()
        .iter()
        .any(|b| b.name.eq_ignore_ascii_case(&room.background.name));
    let cno = pack.add_background(&room).map_err(|e| e.to_string())?;
    pack.save().map_err(|e| e.to_string())?;
    out!(
        "{} {:?} as BKGD {} in {} (product \"{}\", sid {})",
        if replaced { "replaced" } else { "added" },
        room.background.name,
        cno,
        pack.content_path().display(),
        pack.title(),
        pack.sid()
    );
    out!(
        "  floor at {:.3} m, {} light(s), {} palette colours",
        room.floor,
        room.background.lights.len(),
        room.background
            .palette
            .as_ref()
            .map_or(0, |p| p.entries.len())
    );
    for (i, (v, name)) in room
        .background
        .views
        .iter()
        .zip(&room.view_names)
        .enumerate()
    {
        let c = &v.camera;
        let p = c.position();
        out!(
            "  view {i} {name:?}: at ({:.1}, {:.1}, {:.1}), fov {:.1}°, {} placement points",
            p.x,
            p.y,
            p.z,
            c.fov.to_degrees(),
            1 + c.extra_places.len()
        );
    }
    if let Some(dir) = &a.preview {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let pal = room.palette();
        for (i, v) in room.background.views.iter().enumerate() {
            let view = View {
                picture: v.picture.clone(),
                depth: v.depth.clone(),
            };
            save_view(&dir.join(format!("view{i:02}.png")), &view, &pal, false)?;
            save_view(
                &dir.join(format!("view{i:02}-depth.png")),
                &view,
                &pal,
                true,
            )?;
            save_rgba(
                &dir.join(format!("view{i:02}-thumb.png")),
                &room.thumbnails[i].to_rgba_image(&Palette::studio()),
            )?;
        }
        out!("  previews in {}", dir.display());
    }
    Ok(())
}

/// `mmbkgd pack`.
fn pack_cmd(dir: &Path, remove: Option<&str>) -> Res<()> {
    if !dir.join("products.tsv").is_file() {
        return Err(format!(
            "{}: not a content pack (no products.tsv)",
            dir.display()
        ));
    }
    let mut pack = mm_gltf::Pack::open_or_create(dir, None, None).map_err(|e| e.to_string())?;
    if let Some(name) = remove {
        let full = mm_gltf::room::background_name(name);
        let gone = pack.remove_background(name).map_err(|e| e.to_string())?
            || pack.remove_background(&full).map_err(|e| e.to_string())?;
        if !gone {
            return Err(format!("no background {name:?} in the pack"));
        }
        pack.save().map_err(|e| e.to_string())?;
        out!("removed {name:?}");
    }
    out!(
        "product \"{}\" sid {} in {}",
        pack.title(),
        pack.sid(),
        pack.dir().display()
    );
    for b in pack.backgrounds() {
        out!(
            "  {:<10} {:>3} views  {}",
            b.cno.to_string(),
            b.views,
            b.name
        );
        if !b.missing.is_empty() {
            eprintln!(
                "mmbkgd: warning: {:?} has no {}: retail will not open a movie using it \
                 (import the room again)",
                b.name,
                b.missing.join(", ")
            );
        }
    }
    Ok(())
}

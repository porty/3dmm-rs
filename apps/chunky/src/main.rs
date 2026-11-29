//! `mmchunk` — inspect, extract and build Kauai chunky files
//! (3D Movie Maker `.chk`, `.3cn`, `.3th`, `.3mm`, ...).

mod manifest;
mod safe_fs;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use mm_chunky::codec::{self, Format};
use mm_chunky::forest;
use mm_chunky::group::{AnyGroup, GroupKind};
use mm_chunky::{Chunk, ChunkData, ChunkId, ChunkyFile, ChunkyWriter, IndexFormat};
use mm_core::{ChunkNumber, ChunkTag};
use serde_json::json;

use manifest::{FORMAT, Manifest, ManifestChunk, ManifestKid, Storage};

type Res<T> = Result<T, String>;

#[derive(Parser)]
#[command(
    name = "mmchunk",
    version,
    about = "Inspect, extract and build Kauai chunky files (3D Movie Maker data)"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(clap::Args, Clone)]
struct Filter {
    /// Only chunks with this tag (repeatable), e.g. --ctg TMPL --ctg "GST ". A `0x` prefix
    /// with hex digits is a numeric tag: --ctg 0x544D504C is TMPL
    #[arg(long = "ctg", value_name = "CTG")]
    ctgs: Vec<ChunkTag>,
    /// Only chunks with this number (decimal or 0x hex; repeatable)
    #[arg(long = "cno", value_name = "CNO")]
    cnos: Vec<ChunkNumber>,
}

impl Filter {
    fn matches(&self, c: &Chunk) -> bool {
        (self.ctgs.is_empty() || self.ctgs.contains(&c.id.tag))
            && (self.cnos.is_empty() || self.cnos.contains(&c.id.number))
    }
}

#[derive(Subcommand)]
enum Cmd {
    /// List the chunks of a file
    List {
        file: PathBuf,
        #[command(flatten)]
        filter: Filter,
        /// Emit JSON instead of a table
        #[arg(long)]
        json: bool,
    },
    /// Show header fields and statistics
    Info {
        file: PathBuf,
        /// Emit JSON
        #[arg(long)]
        json: bool,
    },
    /// Show the parent/child graph
    Tree {
        file: PathBuf,
        /// Start from this chunk ("CTG CNO") instead of all roots
        #[arg(long, num_args = 2, value_names = ["CTG", "CNO"])]
        root: Option<Vec<String>>,
        /// Maximum depth to print
        #[arg(long, default_value_t = 64)]
        depth: usize,
        /// Emit a Graphviz DOT graph
        #[arg(long)]
        dot: bool,
    },
    /// Extract chunk payloads and a manifest.json into a directory
    Extract {
        file: PathBuf,
        /// Output directory (created if missing)
        #[arg(short, long)]
        out: PathBuf,
        #[command(flatten)]
        filter: Filter,
        /// Keep packed chunks compressed exactly as stored
        #[arg(long)]
        raw: bool,
        /// Stop with an error once this many bytes would be written (accepts K, M, G
        /// suffixes; default 4G)
        #[arg(long, value_name = "BYTES", default_value = "4G", value_parser = parse_size)]
        max_output: u64,
    },
    /// Show one chunk: decoded group structure, forest, or hex dump
    Dump {
        file: PathBuf,
        ctg: ChunkTag,
        cno: ChunkNumber,
        /// Always hex dump, never decode groups
        #[arg(long)]
        hex: bool,
        /// Dump the bytes as stored (compressed if packed)
        #[arg(long)]
        raw: bool,
        /// Interpret the data as this group kind (gl, al, gg, ag, gst, ast)
        #[arg(long)]
        group: Option<String>,
        /// Print everything instead of the first 4 KiB / 64 entries
        #[arg(long)]
        all: bool,
    },
    /// Build a chunky file from an extracted directory (manifest.json)
    Pack {
        dir: PathBuf,
        /// Output file
        #[arg(short, long)]
        out: PathBuf,
        /// Use the big (CRPBG) index format
        #[arg(long)]
        big_index: bool,
        /// Write chunks the shipped 3D Movie Maker would reject (over 16 MiB, or over 65535
        /// children or parents), using a big index. Only CHUNK_BIG_INDEX builds of Kauai read
        /// such files.
        #[arg(long)]
        big_index_fallback: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let r = match cli.cmd {
        Cmd::List { file, filter, json } => cmd_list(&file, &filter, json),
        Cmd::Info { file, json } => cmd_info(&file, json),
        Cmd::Tree {
            file,
            root,
            depth,
            dot,
        } => cmd_tree(&file, root, depth, dot),
        Cmd::Extract {
            file,
            out,
            filter,
            raw,
            max_output,
        } => cmd_extract(&file, &out, &filter, raw, max_output),
        Cmd::Dump {
            file,
            ctg,
            cno,
            hex,
            raw,
            group,
            all,
        } => cmd_dump(&file, ctg, cno, hex, raw, group, all),
        Cmd::Pack {
            dir,
            out,
            big_index,
            big_index_fallback,
        } => cmd_pack(&dir, &out, big_index, big_index_fallback),
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("mmchunk: {e}");
            ExitCode::FAILURE
        }
    }
}

fn open(path: &Path) -> Res<ChunkyFile> {
    ChunkyFile::open(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn out(s: &str) -> Res<()> {
    let mut o = std::io::stdout().lock();
    io_res(o.write_all(s.as_bytes()).and_then(|_| o.flush()))
}

/// Map a stdout error to `Res`, quietly exiting when piped into `head` etc.
fn io_res(r: std::io::Result<()>) -> Res<()> {
    match r {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => std::process::exit(0),
        Err(e) => Err(e.to_string()),
    }
}

/// `123`, `64K`, `16M`, `4G` (binary multiples).
fn parse_size(s: &str) -> Result<u64, String> {
    let t = s.trim();
    let (num, mul) = match t.char_indices().last() {
        Some((i, 'k' | 'K')) => (&t[..i], 1u64 << 10),
        Some((i, 'm' | 'M')) => (&t[..i], 1 << 20),
        Some((i, 'g' | 'G')) => (&t[..i], 1 << 30),
        Some((i, 't' | 'T')) => (&t[..i], 1 << 40),
        _ => (t, 1),
    };
    num.trim()
        .parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(mul))
        .ok_or_else(|| format!("bad size {s:?} (expected e.g. 512M or 4G)"))
}

fn flags_str(c: &Chunk) -> String {
    let f = c.flags;
    format!(
        "{}{}{}",
        if f.loner() { 'L' } else { '-' },
        if f.packed() { 'P' } else { '-' },
        if f.forest() { 'F' } else { '-' }
    )
}

fn packed_info(f: &ChunkyFile, c: &Chunk) -> Option<codec::PackedHeader> {
    if !c.flags.packed() {
        return None;
    }
    f.raw_data(c).ok().and_then(|r| codec::parse_header(r).ok())
}

fn human(n: u64) -> String {
    const U: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", U[i])
    }
}

fn json_out(v: &serde_json::Value) -> Res<()> {
    out(&(serde_json::to_string_pretty(v).map_err(|e| e.to_string())? + "\n"))
}

// ---------------------------------------------------------------------------

fn cmd_list(path: &Path, filter: &Filter, as_json: bool) -> Res<()> {
    let f = open(path)?;
    let chunks: Vec<&Chunk> = f.chunks().iter().filter(|c| filter.matches(c)).collect();
    if as_json {
        let v: Vec<_> = chunks
            .iter()
            .map(|c| {
                let p = packed_info(&f, c);
                json!({
                    "ctg": c.id.tag.to_roundtrip_string(),
                    "cno": c.id.number.0,
                    "offset": c.offset,
                    "size": c.size,
                    "unpacked_size": p.map(|p| p.unpacked_len).unwrap_or(c.size),
                    "compression": p.map(|p| p.tag.to_roundtrip_string()),
                    "loner": c.flags.loner(),
                    "packed": c.flags.packed(),
                    "forest": c.flags.forest(),
                    "name": c.name,
                    "parents": c.ref_count,
                    "kids": c.kids.iter().map(|k| json!({
                        "ctg": k.id.tag.to_roundtrip_string(), "cno": k.id.number.0, "chid": k.chid.0
                    })).collect::<Vec<_>>(),
                })
            })
            .collect();
        return json_out(&serde_json::Value::Array(v));
    }
    let mut s = String::new();
    let _ = writeln!(
        s,
        "{:<4}  {:>10}  {:>9}  {:>9}  {:<4}  {:<3}  {:>4}  {:>4}  NAME",
        "CTG", "CNO", "SIZE", "UNPACKED", "CODC", "FLG", "KIDS", "REFS"
    );
    let mut total = 0u64;
    for c in &chunks {
        let p = packed_info(&f, c);
        total += c.size as u64;
        let _ = writeln!(
            s,
            "{:<4}  {:>10}  {:>9}  {:>9}  {:<4}  {:<3}  {:>4}  {:>4}  {}",
            c.id.tag,
            c.id.number.to_string(),
            c.size,
            p.map(|p| p.unpacked_len.to_string()).unwrap_or_default(),
            p.map(|p| p.tag.to_string()).unwrap_or_default(),
            flags_str(c),
            c.kids.len(),
            c.ref_count,
            c.name
                .as_deref()
                .map(|n| format!("{n:?}"))
                .unwrap_or_default()
        );
    }
    let _ = writeln!(
        s,
        "{} of {} chunks, {} stored  (flags: L loner, P packed, F forest)",
        chunks.len(),
        f.len(),
        human(total)
    );
    out(&s)
}

fn cmd_info(path: &Path, as_json: bool) -> Res<()> {
    let f = open(path)?;
    let h = f.header();
    let mut by_tag: BTreeMap<ChunkTag, (usize, u64, u64)> = BTreeMap::new();
    let (mut kcdc, mut kcd2, mut packed_bytes, mut unpacked_bytes, mut names, mut edges) =
        (0, 0, 0u64, 0u64, 0, 0);
    for c in f.chunks() {
        let p = packed_info(&f, c);
        let e = by_tag.entry(c.id.tag).or_default();
        e.0 += 1;
        e.1 += c.size as u64;
        e.2 += p.map(|p| p.unpacked_len as u64).unwrap_or(c.size as u64);
        if let Some(p) = p {
            packed_bytes += c.size as u64;
            unpacked_bytes += p.unpacked_len as u64;
            match p.format {
                Some(Format::Kcdc) => kcdc += 1,
                Some(Format::Kcd2) => kcd2 += 1,
                None => {}
            }
        }
        names += c.name.is_some() as usize;
        edges += c.kids.len();
    }
    let issues = f.validate();
    let fmt_name = match h.index_format {
        IndexFormat::Small => "small (CRPSM, 20 bytes)",
        IndexFormat::Big => "big (CRPBG, 32 bytes)",
    };
    if as_json {
        let tags: serde_json::Map<_, _> = by_tag
            .iter()
            .map(|(t, (n, s, u))| {
                (
                    t.to_roundtrip_string(),
                    json!({"count": n, "stored": s, "unpacked": u}),
                )
            })
            .collect();
        return json_out(&json!({
            "file": path.display().to_string(),
            "creator": h.creator.to_roundtrip_string(),
            "version": h.version, "version_back": h.version_back,
            "byte_order": format!("{:?}", h.order).to_lowercase(),
            "osk": h.osk,
            "file_end": h.file_end, "index_offset": h.index_offset, "index_size": h.index_size,
            "map_offset": h.map_offset, "map_size": h.map_size,
            "index_format": format!("{:?}", h.index_format).to_lowercase(),
            "chunks": f.len(), "named": names, "edges": edges, "roots": f.roots().count(),
            "packed": {"kcdc": kcdc, "kcd2": kcd2, "stored": packed_bytes, "unpacked": unpacked_bytes},
            "free_map_entries": f.free_map().len(),
            "tags": tags,
            "issues": issues.iter().map(ToString::to_string).collect::<Vec<_>>(),
        }));
    }
    let mut s = String::new();
    let _ = writeln!(s, "file          {}", path.display());
    let _ = writeln!(s, "creator       {}", h.creator);
    let _ = writeln!(
        s,
        "version       {} (readable by >= {})",
        h.version, h.version_back
    );
    let _ = writeln!(s, "byte order    {:?}, osk {:#06x}", h.order, h.osk);
    let _ = writeln!(
        s,
        "size          {} (logical end {:#x})",
        human(f.bytes().len() as u64),
        h.file_end
    );
    let _ = writeln!(
        s,
        "index         {:#x} + {} bytes, {fmt_name}",
        h.index_offset, h.index_size
    );
    let free: u64 = f.free_map().iter().map(|&(_, cb)| cb as u64).sum();
    let _ = writeln!(
        s,
        "free map      {} entries, {}",
        f.free_map().len(),
        human(free)
    );
    let _ = writeln!(
        s,
        "chunks        {} ({} named, {} roots, {} child links)",
        f.len(),
        names,
        f.roots().count(),
        edges
    );
    if kcdc + kcd2 > 0 {
        let ratio = 100.0 * packed_bytes as f64 / unpacked_bytes.max(1) as f64;
        let _ = writeln!(
            s,
            "packed        {} KCDC, {} KCD2: {} -> {} ({ratio:.0}%)",
            kcdc,
            kcd2,
            human(unpacked_bytes),
            human(packed_bytes)
        );
    }
    let _ = writeln!(
        s,
        "\n{:<4}  {:>6}  {:>10}  {:>10}",
        "CTG", "COUNT", "STORED", "UNPACKED"
    );
    for (t, (n, st, un)) in &by_tag {
        let _ = writeln!(s, "{t:<4}  {n:>6}  {:>10}  {:>10}", human(*st), human(*un));
    }
    if issues.is_empty() {
        let _ = writeln!(s, "\nconsistency   ok");
    } else {
        let _ = writeln!(s, "\nconsistency   {} issue(s):", issues.len());
        for i in issues.iter().take(20) {
            let _ = writeln!(s, "  - {i}");
        }
    }
    out(&s)
}

fn parse_root(f: &ChunkyFile, root: &[String]) -> Res<ChunkId> {
    let tag: ChunkTag = root[0].parse().map_err(|e| format!("{e}"))?;
    let no: ChunkNumber = root[1].parse().map_err(|e| format!("{e}"))?;
    let id = ChunkId::new(tag, no);
    f.get_id(id)
        .map(|c| c.id)
        .ok_or_else(|| format!("no chunk {id}"))
}

fn label(c: &Chunk) -> String {
    let mut s = format!("{} {}", c.id.tag, c.id.number);
    if let Some(n) = &c.name {
        let _ = write!(s, " {n:?}");
    }
    let _ = write!(s, " [{}]", human(c.size as u64));
    s
}

fn cmd_tree(path: &Path, root: Option<Vec<String>>, max: usize, dot: bool) -> Res<()> {
    let f = open(path)?;
    let roots: Vec<ChunkId> = match &root {
        Some(r) => vec![parse_root(&f, r)?],
        None => f.roots().map(|c| c.id).collect(),
    };
    if dot {
        return out(&tree_dot(&f, &roots));
    }
    let mut o = std::io::BufWriter::new(std::io::stdout().lock());
    io_res(write_tree(&mut o, &f, &roots, max).and_then(|_| o.flush()))
}

/// Print the trees under `roots` to `o`, at most `max` levels deep. Each chunk with children
/// is expanded once; later references say "(shown above)". Memory is O(depth + chunks): the
/// line prefix is one buffer grown and truncated as the walk goes down and up.
fn write_tree(
    o: &mut impl std::io::Write,
    f: &ChunkyFile,
    roots: &[ChunkId],
    max: usize,
) -> std::io::Result<()> {
    let mut shown = HashSet::new();
    let mut prefix = String::new();
    for &r in roots {
        let Some(c) = f.get_id(r) else { continue };
        writeln!(o, "{}", label(c))?;
        shown.insert(r);
        // iterative DFS: (chunk, next kid index, prefix length for its kids)
        let mut stack: Vec<(ChunkId, usize, usize)> = vec![(r, 0, 0)];
        while let Some(top) = stack.last_mut() {
            let (id, i, plen) = *top;
            let Some(c) = f.get_id(id) else {
                stack.pop();
                continue;
            };
            if i >= c.kids.len() {
                stack.pop();
                continue;
            }
            top.1 += 1;
            prefix.truncate(plen);
            let k = c.kids[i];
            let last = i + 1 == c.kids.len();
            let (branch, cont) = if last {
                ("└── ", "    ")
            } else {
                ("├── ", "│   ")
            };
            match f.get_id(k.id) {
                None => writeln!(o, "{prefix}{branch}#{} {} (missing)", k.chid.0, k.id)?,
                Some(kc) if kc.kids.is_empty() => {
                    writeln!(o, "{prefix}{branch}#{} {}", k.chid.0, label(kc))?
                }
                Some(kc) if shown.contains(&k.id) => writeln!(
                    o,
                    "{prefix}{branch}#{} {} (shown above)",
                    k.chid.0,
                    label(kc)
                )?,
                Some(kc) if stack.len() >= max => writeln!(
                    o,
                    "{prefix}{branch}#{} {} (… {} children past --depth {max})",
                    k.chid.0,
                    label(kc),
                    kc.kids.len()
                )?,
                Some(kc) => {
                    writeln!(o, "{prefix}{branch}#{} {}", k.chid.0, label(kc))?;
                    shown.insert(k.id);
                    prefix.push_str(cont);
                    stack.push((k.id, 0, prefix.len()));
                }
            }
        }
    }
    Ok(())
}

fn dot_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn tree_dot(f: &ChunkyFile, roots: &[ChunkId]) -> String {
    let node = |id: ChunkId| {
        format!(
            "\"{}_{:08X}\"",
            dot_escape(&id.tag.to_roundtrip_string()),
            id.number.0
        )
    };
    let mut s = String::from(
        "digraph chunky {\n  rankdir=LR;\n  node [shape=box, fontname=\"monospace\", fontsize=10];\n",
    );
    let mut seen = HashSet::new();
    let mut todo: Vec<ChunkId> = roots.to_vec();
    while let Some(id) = todo.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(c) = f.get_id(id) else { continue };
        let mut l = dot_escape(&format!("{} {}", c.id.tag, c.id.number));
        if let Some(n) = &c.name {
            let _ = write!(l, "\\n{}", dot_escape(n));
        }
        let _ = writeln!(s, "  {} [label=\"{l}\"];", node(id));
        for k in &c.kids {
            let _ = writeln!(
                s,
                "  {} -> {} [label=\"{}\"];",
                node(id),
                node(k.id),
                k.chid.0
            );
            todo.push(k.id);
        }
    }
    s.push_str("}\n");
    s
}

fn cmd_extract(path: &Path, outdir: &Path, filter: &Filter, raw: bool, max_output: u64) -> Res<()> {
    let f = open(path)?;
    std::fs::create_dir_all(outdir).map_err(|e| format!("{}: {e}", outdir.display()))?;
    // Keep the first of any duplicate entries (what lookups find); later ones would
    // overwrite its file and make a manifest `pack` refuses.
    let mut seen = HashSet::new();
    let mut selected = Vec::new();
    let mut dups = 0usize;
    for c in f.chunks().iter().filter(|c| filter.matches(c)) {
        if seen.insert(c.id) {
            selected.push(c);
        } else {
            dups += 1;
        }
    }
    let mut chunks = Vec::new();
    let mut bytes = 0u64;
    let mut dropped_kids = 0usize;
    let mut made_dirs = HashSet::new();
    let over = |n: u64| {
        format!(
            "extracting would write more than {} (--max-output); stopped after {} bytes",
            human(max_output),
            n
        )
    };
    for c in selected {
        let dir = manifest::tag_dir_name(c.id.tag);
        if made_dirs.insert(dir.clone()) {
            safe_fs::ensure_dir(&outdir.join(&dir)).map_err(|e| format!("{dir}: {e}"))?;
        }
        let p = packed_info(&f, c);
        let expected = p.map_or(c.size as u64, |p| {
            if raw {
                c.size as u64
            } else {
                p.unpacked_len as u64
            }
        });
        if bytes.saturating_add(expected) > max_output {
            return Err(over(bytes));
        }
        let (data, storage, ext) = if c.flags.packed() && raw {
            (
                f.raw_data(c).map_err(|e| e.to_string())?.to_vec(),
                Storage::Packed,
                "packed",
            )
        } else if c.flags.packed() {
            let limit = usize::try_from(max_output - bytes)
                .unwrap_or(usize::MAX)
                .min(codec::DEFAULT_MAX_UNPACKED);
            let raw = f.raw_data(c).map_err(|e| e.to_string())?;
            (
                codec::decompress_with_limit(raw, limit).map_err(|e| format!("{}: {e}", c.id))?,
                Storage::Compress,
                "bin",
            )
        } else {
            (
                f.raw_data(c).map_err(|e| e.to_string())?.to_vec(),
                Storage::Raw,
                "bin",
            )
        };
        let rel = format!("{dir}/{:08X}.{ext}", c.id.number.0);
        safe_fs::write_new(&outdir.join(&rel), &data).map_err(|e| format!("{rel}: {e}"))?;
        bytes += data.len() as u64;
        // Only keep links to chunks in this extraction: `pack` needs every child to exist.
        let kids: Vec<ManifestKid> = c
            .kids
            .iter()
            .filter(|k| {
                let keep = seen.contains(&k.id);
                dropped_kids += usize::from(!keep);
                keep
            })
            .map(|k| ManifestKid {
                ctg: k.id.tag.to_roundtrip_string(),
                cno: k.id.number.0,
                chid: k.chid.0,
            })
            .collect();
        chunks.push(ManifestChunk {
            ctg: c.id.tag.to_roundtrip_string(),
            cno: c.id.number.0,
            name: c.name.clone(),
            file: rel,
            storage,
            compression: p.map(|p| p.tag.to_roundtrip_string()),
            loner: c.flags.loner(),
            forest: c.flags.forest(),
            kids,
        });
    }
    let n = chunks.len();
    let m = Manifest {
        format: FORMAT.into(),
        version: 1,
        source: path.file_name().map(|s| s.to_string_lossy().into_owned()),
        creator: f.header().creator.to_roundtrip_string(),
        chunks,
    };
    let js = serde_json::to_string_pretty(&m).map_err(|e| e.to_string())?;
    safe_fs::write_new(&outdir.join("manifest.json"), (js + "\n").as_bytes())
        .map_err(|e| format!("manifest.json: {e}"))?;
    if dups > 0 {
        eprintln!("warning: skipped {dups} duplicate index entries (kept the first of each)");
    }
    if dropped_kids > 0 {
        eprintln!(
            "warning: dropped {dropped_kids} child links to chunks that were not extracted \
             (filtered out or missing)"
        );
    }
    eprintln!(
        "extracted {n} chunks ({}) to {}",
        human(bytes),
        outdir.display()
    );
    Ok(())
}

fn hexdump(s: &mut String, data: &[u8], limit: usize) {
    for (i, line) in data.chunks(16).enumerate() {
        if i * 16 >= limit {
            let _ = writeln!(s, "... {} more bytes (use --all)", data.len() - i * 16);
            break;
        }
        let _ = write!(s, "{:08x}  ", i * 16);
        for j in 0..16 {
            match line.get(j) {
                Some(b) => {
                    let _ = write!(s, "{b:02x} ");
                }
                None => s.push_str("   "),
            }
            if j == 7 {
                s.push(' ');
            }
        }
        s.push_str(" |");
        s.extend(line.iter().map(|&b| {
            if (0x20..0x7f).contains(&b) {
                b as char
            } else {
                '.'
            }
        }));
        s.push_str("|\n");
    }
}

fn short_hex(b: &[u8], max: usize) -> String {
    let mut s: String = b
        .iter()
        .take(max)
        .map(|x| format!("{x:02x}"))
        .collect::<Vec<_>>()
        .join(" ");
    if b.len() > max {
        let _ = write!(s, " … (+{})", b.len() - max);
    }
    s
}

fn cmd_dump(
    path: &Path,
    ctg: ChunkTag,
    cno: ChunkNumber,
    hex: bool,
    raw: bool,
    group: Option<String>,
    all: bool,
) -> Res<()> {
    let f = open(path)?;
    let c = f
        .get(ctg, cno)
        .ok_or_else(|| format!("no chunk {ctg}/{cno}"))?;
    let data = if raw {
        f.raw_data(c).map(std::borrow::Cow::Borrowed)
    } else {
        f.data(c)
    }
    .map_err(|e| e.to_string())?;
    let mut s = String::new();
    let _ = writeln!(
        s,
        "{}  flags {}  stored {} bytes  data {} bytes",
        label(c),
        flags_str(c),
        c.size,
        data.len()
    );
    for (p, chid) in f.parents(c.id) {
        let _ = writeln!(s, "  parent  {} #{}", p.id, chid.0);
    }
    for k in &c.kids {
        let _ = writeln!(s, "  child   #{} {}", k.chid.0, k.id);
    }
    s.push('\n');
    let max_entries = if all { usize::MAX } else { 64 };
    let max_bytes = if all { usize::MAX } else { 4096 };
    let forced = match group.as_deref().map(str::to_ascii_uppercase).as_deref() {
        None => None,
        Some(g) => Some(
            GroupKind::ALL
                .into_iter()
                .find(|k| k.name() == g)
                .ok_or_else(|| format!("unknown group kind {g:?} (gl, al, gg, ag, gst, ast)"))?,
        ),
    };
    if !hex && !raw {
        let parsed = match forced {
            Some(k) => {
                Some(AnyGroup::parse(k, &data).map_err(|e| format!("not a valid {k}: {e}"))?)
            }
            None => GroupKind::guess_from_tag(ctg).and_then(|k| AnyGroup::parse(k, &data).ok()),
        };
        if let Some(g) = parsed {
            dump_group(&mut s, &g, max_entries);
            return out(&s);
        }
        if c.flags.forest()
            && let Ok(nodes) = forest::parse_forest(&data)
        {
            let _ = writeln!(s, "embedded forest, {} chunks:", nodes.len());
            for (i, n) in nodes.iter().enumerate().take(max_entries) {
                let mut depth = 0;
                let mut p = n.parent;
                while let Some(q) = p {
                    depth += 1;
                    p = nodes[q].parent;
                }
                let _ = writeln!(
                    s,
                    "{:>4}  {}{} #{} {} bytes{}",
                    i,
                    "  ".repeat(depth),
                    n.tag,
                    n.chid.0,
                    n.data.len(),
                    if n.flags.packed() { " packed" } else { "" }
                );
            }
            return out(&s);
        }
    }
    hexdump(&mut s, &data, max_bytes);
    out(&s)
}

fn dump_group(s: &mut String, g: &AnyGroup<'_>, max: usize) {
    match g {
        AnyGroup::List(k, l) => {
            let _ = writeln!(
                s,
                "{k}: {:?} endian, osk {:#06x}, {} entries of {} bytes",
                l.order,
                l.osk,
                l.len(),
                l.entry_size
            );
            for (i, e) in l.iter().enumerate().take(max) {
                match e {
                    Some(e) => {
                        let _ = writeln!(s, "{i:>5}  {}", short_hex(e, 32));
                    }
                    None => {
                        let _ = writeln!(s, "{i:>5}  (free)");
                    }
                }
            }
            if l.len() > max {
                let _ = writeln!(s, "... {} more (use --all)", l.len() - max);
            }
        }
        AnyGroup::Group(k, gg) => {
            let _ = writeln!(
                s,
                "{k}: {:?} endian, osk {:#06x}, {} entries, fixed part {} bytes",
                gg.order,
                gg.osk,
                gg.len(),
                gg.fixed_size
            );
            for (i, e) in gg.iter().enumerate().take(max) {
                match e {
                    Some(e) => {
                        let _ = writeln!(
                            s,
                            "{i:>5}  fixed [{}]  var {} bytes [{}]",
                            short_hex(e.fixed, 16),
                            e.var.len(),
                            short_hex(e.var, 16)
                        );
                    }
                    None => {
                        let _ = writeln!(s, "{i:>5}  (free)");
                    }
                }
            }
            if gg.len() > max {
                let _ = writeln!(s, "... {} more (use --all)", gg.len() - max);
            }
        }
        AnyGroup::Strings(k, t) => {
            let _ = writeln!(
                s,
                "{k}: {:?} endian, {} {} strings, {} extra bytes each",
                t.order,
                t.len(),
                t.osk,
                t.extra_size
            );
            for (i, e) in t.iter().enumerate().take(max) {
                match e {
                    Some(e) if e.extra.is_empty() => {
                        let _ = writeln!(s, "{i:>5}  {:?}", e.text);
                    }
                    Some(e) => {
                        let _ = writeln!(s, "{i:>5}  {:?}  [{}]", e.text, short_hex(e.extra, 16));
                    }
                    None => {
                        let _ = writeln!(s, "{i:>5}  (free)");
                    }
                }
            }
            if t.len() > max {
                let _ = writeln!(s, "... {} more (use --all)", t.len() - max);
            }
        }
    }
}

fn cmd_pack(dir: &Path, outfile: &Path, big_index: bool, big_fallback: bool) -> Res<()> {
    let mpath = dir.join("manifest.json");
    let text = std::fs::read_to_string(&mpath).map_err(|e| format!("{}: {e}", mpath.display()))?;
    let m: Manifest =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", mpath.display()))?;
    if m.format != FORMAT || m.version != 1 {
        return Err(format!("{}: not an mmchunk manifest (v1)", mpath.display()));
    }
    let tag = |s: &str| -> Res<ChunkTag> { s.parse().map_err(|e| format!("manifest: {e}")) };
    let mut w = ChunkyWriter::new(tag(&m.creator)?);
    if big_index {
        w.set_index_format(Some(IndexFormat::Big));
    }
    w.set_big_index_fallback(big_fallback);
    let mut seen = HashMap::new();
    for c in &m.chunks {
        let t = tag(&c.ctg)?;
        if let Some(prev) = seen.insert((t, c.cno), &c.file) {
            return Err(format!(
                "manifest lists {} {} twice ({prev} and {})",
                c.ctg, c.cno, c.file
            ));
        }
        let p = manifest::safe_join(dir, &c.file)?;
        let data = manifest::read_checked(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        let d = match c.storage {
            Storage::Raw => ChunkData::Raw(data),
            Storage::Packed => ChunkData::Packed(data),
            Storage::Compress => {
                let fmt: Format = c
                    .compression
                    .as_deref()
                    .unwrap_or("KCDC")
                    .parse()
                    .map_err(|e| format!("{}: {e}", c.file))?;
                if data.is_empty() {
                    ChunkData::Raw(data)
                } else {
                    ChunkData::Compress(data, fmt)
                }
            }
        };
        let ctx = |e: mm_core::Error| format!("{} {}: {e}", c.ctg, c.cno);
        w.add(t, c.cno, d).map_err(ctx)?;
        if let Some(n) = &c.name {
            w.set_name(t, c.cno, n).map_err(ctx)?;
        }
        w.set_loner(t, c.cno, c.loner).map_err(ctx)?;
        w.set_forest(t, c.cno, c.forest).map_err(ctx)?;
    }
    for c in &m.chunks {
        let t = tag(&c.ctg)?;
        for k in &c.kids {
            w.add_child((t, c.cno), (tag(&k.ctg)?, k.cno), k.chid)
                .map_err(|e| format!("{} {}: {e}", c.ctg, c.cno))?;
        }
    }
    let bytes = w.finish().map_err(|e| e.to_string())?;
    std::fs::write(outfile, &bytes).map_err(|e| format!("{}: {e}", outfile.display()))?;
    eprintln!(
        "packed {} chunks into {} ({})",
        m.chunks.len(),
        outfile.display(),
        human(bytes.len() as u64)
    );
    Ok(())
}

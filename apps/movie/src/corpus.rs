//! A local corpus of real-world movies (the community gallery fetched by
//! `scripts/community/community.py`): an index of what each movie is and needs, a
//! robustness check that decodes every movie and plays the ones the retail content can
//! play, and per-movie output hashes to compare later runs against. See
//! docs/community-corpus.md.
//!
//! Every movie runs on a thread of its own under [`guarded`]: a panic, a run over the time
//! limit, or (with [`Budget`] as the global allocator) a thread holding more memory than
//! the budget is reported against that movie instead of ending the run.
//!
//! Nothing here writes into the repository: the index, results and baseline live in the
//! store (`target/community/` by default), and the movies are other people's work.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use mm_content::{Crf, Library, Tag};
use mm_image::RgbaImage;
use mm_movie::render::{FrameRenderer, RenderSettings};
use mm_movie::{ActorEventKind, Movie, MovieFile, Player, PlayerOptions, SceneEventKind};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub use budget::Budget;

/// The store's default place, `target/community` in the workspace.
pub fn default_store() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/community")
}

/// Make the store directory and keep it out of git: inside a git checkout (any parent
/// with a `.git`), write a `.gitignore` of `*` into it before anything else, unless it
/// has one. Nothing of the corpus may be committed, and `--store` or `MM_COMMUNITY_DIR`
/// can point anywhere.
pub fn prepare_store(store: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(store)?;
    let ignore = store.join(".gitignore");
    if ignore.exists() {
        return Ok(());
    }
    let abs = store.canonicalize()?;
    if abs.ancestors().any(|d| d.join(".git").exists()) {
        std::fs::write(
            &ignore,
            "# The community movie corpus: never commit any of it.\n*\n",
        )?;
    }
    Ok(())
}

/// One movie file of the corpus.
#[derive(Debug, Clone)]
pub struct MovieRef {
    /// Its path under the store's `x/`, with `/` separators: `<item>/<zip path>/<file>`.
    pub key: String,
    pub path: PathBuf,
}

/// Every movie (`.3mm`, `.vmm`, `.nmm`) under `STORE/x`, sorted by key.
pub fn movies(store: &Path) -> Vec<MovieRef> {
    let root = store.join("x");
    let mut out = Vec::new();
    let mut stack = vec![root.clone()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                // Half-made extractions are hidden (`.extract-*`).
                if !e.file_name().to_string_lossy().starts_with('.') {
                    stack.push(p);
                }
            } else if ft.is_file()
                && p.extension().is_some_and(|x| {
                    // .vmm: saved by v3DMM; .nmm: by Nickelodeon 3D Movie Maker.
                    ["3mm", "vmm", "nmm"]
                        .iter()
                        .any(|m| x.eq_ignore_ascii_case(m))
                })
                && let Ok(rel) = p.strip_prefix(&root)
            {
                let key = rel
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/");
                out.push(MovieRef { key, path: p });
            }
        }
    }
    out.sort_by(|a, b| a.key.cmp(&b.key));
    out
}

/// How a guarded run ended.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome<T> {
    Done(T),
    Panicked(String),
    TimedOut,
    /// The thread held more than its [`Budget`] at some point (bytes at the peak).
    OverBudget(u64),
    /// Not started: timed-out jobs' threads, still running, held every slot.
    NotRun,
}

impl<T> Outcome<T> {
    pub fn failure(&self) -> Option<String> {
        match self {
            Outcome::Done(_) => None,
            Outcome::Panicked(m) => Some(format!("panic: {m}")),
            Outcome::TimedOut => Some("timed out".into()),
            Outcome::OverBudget(n) => Some(format!("held {} MiB", n >> 20)),
            Outcome::NotRun => Some("not run: timed-out movies still hold every worker".into()),
        }
    }
}

/// Run `jobs` on `threads` threads at a time, each job on a thread of its own, giving
/// each at most `limit` before reporting it [`Outcome::TimedOut`]. A thread can't be
/// stopped, so a timed-out one is left running and still counts against `threads` until
/// it ends; when timed-out threads hold every slot for another `limit`, the jobs not yet
/// started are reported [`Outcome::NotRun`]. `done` gets each result as it comes, in
/// completion order.
pub fn guarded<J, T, F>(
    jobs: Vec<J>,
    threads: usize,
    limit: Duration,
    work: F,
    mut done: impl FnMut(usize, Outcome<T>),
) where
    J: Send + 'static,
    T: Send + 'static,
    F: Fn(J) -> T + Send + Sync + 'static,
{
    let work = Arc::new(work);
    let (tx, rx) = mpsc::channel::<(usize, Outcome<T>)>();
    let mut pending: BTreeMap<usize, (Instant, std::thread::JoinHandle<()>)> = BTreeMap::new();
    let mut stuck: Vec<std::thread::JoinHandle<()>> = Vec::new();
    let mut jobs = jobs.into_iter().enumerate().peekable();
    let threads = threads.max(1);
    let mut blocked_since: Option<Instant> = None;
    loop {
        stuck.retain(|h| !h.is_finished());
        while jobs.peek().is_some() && pending.len() + stuck.len() < threads {
            let Some((i, job)) = jobs.next() else {
                break;
            };
            let (tx, work) = (tx.clone(), work.clone());
            let spawned = std::thread::Builder::new()
                .name(format!("corpus-{i}"))
                .stack_size(64 << 20)
                .spawn(move || {
                    budget::reset();
                    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(job)));
                    let peak = budget::peak();
                    let out = match r {
                        Ok(_) if budget::exceeded() => Outcome::OverBudget(peak),
                        Ok(v) => Outcome::Done(v),
                        Err(p) => Outcome::Panicked(panic_message(&*p)),
                    };
                    let _ = tx.send((i, out));
                });
            match spawned {
                Ok(h) => {
                    pending.insert(i, (Instant::now(), h));
                }
                Err(e) => done(
                    i,
                    Outcome::Panicked(format!("could not start a thread: {e}")),
                ),
            }
        }
        if pending.is_empty() {
            if jobs.peek().is_none() {
                break;
            }
            // Every slot is held by a timed-out thread.
            let since = *blocked_since.get_or_insert_with(Instant::now);
            if since.elapsed() > limit {
                for (i, _) in jobs.by_ref() {
                    done(i, Outcome::NotRun);
                }
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }
        blocked_since = None;
        match rx.recv_timeout(Duration::from_millis(20)) {
            Ok((i, out)) => {
                if pending.remove(&i).is_some() {
                    done(i, out);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        let late: Vec<usize> = pending
            .iter()
            .filter(|(_, (t, _))| t.elapsed() > limit)
            .map(|(i, _)| *i)
            .collect();
        for i in late {
            if let Some((_, h)) = pending.remove(&i) {
                stuck.push(h);
            }
            done(i, Outcome::TimedOut);
        }
    }
}

fn panic_message(p: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = p.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = p.downcast_ref::<String>() {
        s.clone()
    } else {
        "(not a string)".into()
    }
}

/// The language of the 3D Movie Maker that saved a movie, from the title its source list
/// gives the base product (sid 2). `None` when the title is not one we know.
pub fn language_of(product: &str) -> Option<&'static str> {
    let long = product.split('/').next().unwrap_or(product).trim();
    Some(match long {
        "3D Movie Maker" => "en",
        "3D Creador de Películas" => "es",
        "Mon Atelier de Cinéma en 3D" => "fr",
        _ => return None,
    })
}

/// Every content tag a movie refers to: backgrounds, actor templates, costume
/// materials and sounds, with the scene index (for movie-local sounds) and kind.
fn used_tags(mf: &MovieFile) -> Vec<(usize, u32, Tag)> {
    let mut out = Vec::new();
    for (si, s) in mf.scenes.iter().enumerate() {
        if let Some(t) = s.background() {
            out.push((si, 0, t));
        }
        for a in &s.actors {
            out.push((si, 0, a.template));
            for ev in &a.events {
                match &ev.kind {
                    ActorEventKind::Sound(snd) => out.push((si, snd.chid, snd.tag)),
                    ActorEventKind::Costume {
                        custom: false, tag, ..
                    } => out.push((si, 0, *tag)),
                    _ => {}
                }
            }
        }
        for ev in &s.frame_events {
            if let SceneEventKind::Sound(snd) = &ev.kind {
                for (chid, t) in &snd.sounds {
                    out.push((si, *chid, *t));
                }
            }
        }
    }
    out
}

/// Content the movie refers to that `lib` (with the movie's own chunks) does not have:
/// per sid, per chunk tag, the chunk numbers.
fn missing_content(movie: &Movie, lib: &Library) -> BTreeMap<i32, BTreeMap<String, Vec<u32>>> {
    let crf =
        Crf::new(movie.data.title.clone(), movie.file.clone()).with_sources(movie.sources.clone());
    let mut out: BTreeMap<i32, BTreeMap<String, Vec<u32>>> = BTreeMap::new();
    for (si, chid, tag) in used_tags(&movie.data) {
        let found = if tag.sid == mm_content::SID_USE_CRF {
            if tag.ctg == mm_content::tags::MSND {
                // A user sound is the scene's MSND child with this chid.
                movie
                    .data
                    .scenes
                    .get(si)
                    .is_some_and(|s| s.sounds.contains_key(&chid))
            } else {
                matches!(lib.resolve_in(&tag, &crf), Ok(Some(_)))
            }
        } else {
            matches!(lib.resolve_in(&tag, &crf), Ok(Some(_)))
        };
        if !found {
            let v = out
                .entry(tag.sid)
                .or_default()
                .entry(tag.ctg.to_string().trim().to_string())
                .or_default();
            if !v.contains(&tag.cno.0) {
                v.push(tag.cno.0);
            }
        }
    }
    // What a template or background needs in turn (a 3-D text's font, say) shows only
    // as a load warning: take the tag a "not found" names last.
    for w in movie.warnings.iter().filter(|w| w.contains("not found")) {
        if let Some((sid, ctg, cno)) = last_tag(w) {
            let v = out.entry(sid).or_default().entry(ctg).or_default();
            if !v.contains(&cno) {
                v.push(cno);
            }
        }
    }
    for v in out.values_mut().flat_map(|m| m.values_mut()) {
        v.sort_unstable();
    }
    out
}

/// The last `sid:CTG:0xcno` ([`mm_movie::load::show_tag`]) in a message.
fn last_tag(msg: &str) -> Option<(i32, String, u32)> {
    let mut found = None;
    let mut from = 0;
    while let Some(i) = msg[from..].find(":0x").map(|i| i + from) {
        from = i + 3;
        let hex: String = msg[i + 3..]
            .chars()
            .take_while(char::is_ascii_hexdigit)
            .collect();
        let Ok(cno) = u32::from_str_radix(&hex, 16) else {
            continue;
        };
        let head = &msg[..i];
        let Some(c) = head.rfind(':') else { continue };
        let ctg = head[c + 1..].trim();
        if ctg.is_empty() || ctg.len() > 4 || !ctg.chars().all(|ch| ch.is_ascii_graphic()) {
            continue;
        }
        let digits: String = head[..c]
            .chars()
            .rev()
            .take_while(|ch| ch.is_ascii_digit() || *ch == '-')
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        if let Ok(sid) = digits.parse() {
            found = Some((sid, ctg.to_string(), cno));
        }
    }
    found
}

/// The index's summary of a `.vmm`'s container: how many expansions it carries and
/// how many were read, their files, and what it names but does not carry.
fn vmm_row(v: &mm_movie::vmm::VmmInfo) -> Value {
    json!({
        "framing": if v.container.is_some() { "ok" } else { "damaged" },
        "packages": v.carried(),
        "packages_read": v.read(),
        "files": v.packages.iter().map(|p| p.files.len()).sum::<usize>(),
        "ignored": v.packages.iter().map(|p| p.ignored.len()).sum::<usize>(),
        "errors": v.packages.iter().filter_map(|p| p.error.clone()).collect::<Vec<_>>(),
        "external": v.external,
        "warnings": v.warnings,
    })
}

fn sha256_hex(b: &[u8]) -> String {
    hex(&Sha256::digest(b))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The index row of one movie: what it is (size, hash, title, saving product and
/// language), whether it decodes, what content it needs that `lib` lacks, and its
/// length. `retail_only` is true when it decodes and loads with no content missing but
/// the movie's own (sid 0, a damaged file).
pub fn index_row(m: &MovieRef, lib: &Library) -> Value {
    let (item, zip) = {
        let parts: Vec<&str> = m.key.split('/').collect();
        let n = parts.len();
        (
            parts.first().copied().unwrap_or(""),
            if n >= 3 {
                parts[1..n - 1].join("/")
            } else {
                String::new()
            },
        )
    };
    let mut row = json!({
        "key": m.key,
        "ia_item": item,
        "ia_path": zip,
        "file": m.path.file_name().map(|f| f.to_string_lossy().into_owned()),
    });
    let bytes = match std::fs::read(&m.path) {
        Ok(b) => b,
        Err(e) => {
            row["decode"] = json!(format!("read: {e}"));
            row["retail_only"] = json!(false);
            return row;
        }
    };
    row["size"] = json!(bytes.len());
    row["sha256"] = json!(sha256_hex(&bytes));
    // A .vmm: the movie at its end, loaded with the expansions it carries
    // (`mm_movie::vmm`), against a copy of the library for this movie only.
    let split = match mm_movie::vmm::split(lib, bytes, &mm_movie::vmm::Limits::default()) {
        Ok(s) => s,
        Err(e) => {
            row["container"] = json!("v3dmm");
            row["decode"] = json!(format!("{e}"));
            row["retail_only"] = json!(false);
            return row;
        }
    };
    if let Some(v) = &split.vmm {
        row["container"] = json!("v3dmm");
        row["v3dmm"] = vmm_row(v);
    }
    let lib = split.library(lib);
    let bytes = split.movie.clone();
    let mf = match MovieFile::from_bytes(bytes.clone()) {
        Ok((_, mf)) => mf,
        Err(e) => {
            row["decode"] = json!(format!("{e}"));
            row["retail_only"] = json!(false);
            return row;
        }
    };
    row["decode"] = json!("ok");
    row["title"] = json!(mf.title);
    row["header"] = json!({
        "version": mf.header.version,
        "version_back": mf.header.version_back,
        "order": format!("{:?}", mf.header.order),
        "osk": format!("{:#06x}", mf.header.osk),
    });
    let product = mf
        .sources
        .iter()
        .find(|(sid, _)| *sid == 2)
        .map(|(_, t)| t.clone());
    row["saved_by"] = json!(product);
    row["language"] = json!(product.as_deref().and_then(language_of));
    row["sources"] = Value::Object(
        mf.sources
            .iter()
            .map(|(sid, t)| (sid.to_string(), json!(t)))
            .collect(),
    );
    row["scenes"] = json!(mf.scenes.len());
    row["frames"] = json!(mf.frame_count());
    row["decode_warnings"] = json!(mf.warnings.len());
    let movie = match Movie::load_bytes(lib, bytes) {
        Ok(m) => Arc::new(m),
        Err(e) => {
            row["load"] = json!(format!("{e}"));
            row["retail_only"] = json!(false);
            return row;
        }
    };
    row["load"] = json!("ok");
    row["load_warnings"] = json!(movie.warnings.len());
    let missing = missing_content(&movie, lib);
    let products: Vec<Value> = movie
        .missing_products(lib)
        .into_iter()
        .map(|(sid, t)| json!({"sid": sid, "title": t}))
        .collect();
    row["missing_products"] = json!(products);
    row["missing"] = Value::Object(
        missing
            .iter()
            .map(|(sid, by)| {
                let by: serde_json::Map<String, Value> = by
                    .iter()
                    .map(|(ctg, cnos)| {
                        (
                            ctg.clone(),
                            json!(cnos.iter().map(|c| format!("{c:#x}")).collect::<Vec<_>>()),
                        )
                    })
                    .collect();
                (sid.to_string(), Value::Object(by))
            })
            .collect(),
    );
    let tl = mm_movie::timeline(movie.clone(), PlayerOptions::default());
    row["duration_ms"] = json!(tl.duration_ms.round());
    row["pictures"] = json!(tl.pictures);
    row["play_warnings"] = json!(tl.warnings.len());
    // Missing from the movie itself (sid 0: a damaged file) is not missing content:
    // retail plays such a movie without the part.
    let retail_only =
        missing.keys().all(|&sid| sid == mm_content::SID_USE_CRF) && products.is_empty();
    row["retail_only"] = json!(retail_only);
    row
}

/// What playing a movie to the end gave.
#[derive(Debug, Clone, PartialEq)]
pub struct Played {
    pub pictures: u64,
    pub duration_ms: f64,
    /// SHA-256 over every picture's timing, transition, sound cues and rendered pixels
    /// (faithful, 544×306).
    pub hash: String,
    pub warnings: usize,
    pub render_errors: usize,
}

/// Play a movie headless from the first picture to the last, rendering each picture.
pub fn play(movie: Arc<Movie>) -> Result<Played, String> {
    let mut renderer =
        FrameRenderer::new(movie.clone(), RenderSettings::default()).map_err(|e| e.to_string())?;
    let mut img = RgbaImage::default();
    let mut player = Player::new(movie, PlayerOptions::default());
    let mut sha = Sha256::new();
    let (mut pictures, mut duration_ms) = (0u64, 0.0f64);
    while let Some(f) = player.next_frame() {
        renderer.render_into(&f, &mut img);
        sha.update(format!(
            "{} {} {} {} {:?} {}|",
            f.index,
            f.scene,
            f.frame,
            f.hold_ms.to_bits(),
            f.transition.map(|t| (t.kind, t.duration_ms.to_bits())),
            f.pause.is_some()
        ));
        for c in &f.sounds_started {
            sha.update(format!(
                "snd {} {} {} {} {}|",
                c.sound.tag.sid,
                c.sound.tag.cno.0,
                c.start_ms.to_bits(),
                c.volume,
                c.looping
            ));
        }
        sha.update(format!("{}x{}|", img.width, img.height));
        sha.update(&img.rgba);
        pictures += 1;
        duration_ms += f.hold_ms + f.transition.map_or(0.0, |t| t.duration_ms);
    }
    Ok(Played {
        pictures,
        duration_ms,
        hash: hex(&sha.finalize()),
        warnings: player.warnings().len(),
        render_errors: renderer.errors.len(),
    })
}

/// The settings of a [`check`] run.
#[derive(Debug, Clone)]
pub struct CheckOptions {
    pub threads: usize,
    /// Per movie.
    pub limit: Duration,
    /// Only these keys (all when empty).
    pub only: Vec<String>,
    /// Print each failure as it happens, and progress.
    pub verbose: bool,
}

impl Default for CheckOptions {
    fn default() -> Self {
        CheckOptions {
            threads: std::thread::available_parallelism().map_or(4, |n| n.get()),
            limit: Duration::from_secs(300),
            only: Vec::new(),
            verbose: true,
        }
    }
}

/// The result for one movie: its index row (`row`), and for a movie that loads, what
/// playing it gave.
#[derive(Debug, Clone)]
pub struct Checked {
    pub key: String,
    pub row: Value,
    pub played: Option<Result<Played, String>>,
    /// A panic, a time-out or too much memory, in indexing or playing.
    pub failure: Option<String>,
}

impl Checked {
    pub fn retail_only(&self) -> bool {
        self.row["retail_only"] == json!(true)
    }
}

/// Decode and index every movie of the store, and play every one that loads to the end
/// (with the content it lacks left out). Results are in key order.
pub fn check(store: &Path, lib: Arc<Library>, opts: &CheckOptions) -> Vec<Checked> {
    let mut list = movies(store);
    if !opts.only.is_empty() {
        list.retain(|m| opts.only.iter().any(|o| m.key.contains(o.as_str())));
    }
    let n = list.len();
    let keys: Vec<String> = list.iter().map(|m| m.key.clone()).collect();
    let progress = store.join("check.progress");
    match prepare_store(store) {
        Ok(()) => {
            let _ = std::fs::write(&progress, "");
        }
        Err(e) => eprintln!("{}: {e}; no progress file", store.display()),
    }
    let started = Mutex::new(
        std::fs::OpenOptions::new()
            .append(true)
            .open(&progress)
            .ok(),
    );
    let started = Arc::new(started);
    let out: Mutex<Vec<Option<Checked>>> = Mutex::new(vec![None; n]);
    let finished = AtomicUsize::new(0);
    let jobs: Vec<MovieRef> = list;
    let s2 = started.clone();
    guarded(
        jobs,
        opts.threads,
        opts.limit,
        move |m: MovieRef| {
            // The movie being worked on, for when the process itself dies (an
            // allocation the system refuses aborts it).
            if let Ok(mut g) = s2.lock()
                && let Some(f) = g.as_mut()
            {
                use std::io::Write as _;
                let _ = writeln!(f, "{}", m.key);
                let _ = f.flush();
            }
            let t0 = Instant::now();
            let row = index_row(&m, &lib);
            // Every movie that loads is played (a panic there is a bug too); only the
            // retail-only ones must play and go into the baseline.
            let played = if row["load"] == json!("ok") {
                let bytes = std::fs::read(&m.path).map_err(|e| e.to_string());
                Some(bytes.and_then(|b| {
                    let o = mm_movie::vmm::open(&lib, b).map_err(|e| e.to_string())?;
                    play(Arc::new(o.movie))
                }))
            } else {
                None
            };
            if let Ok(mut g) = s2.lock()
                && let Some(f) = g.as_mut()
            {
                use std::io::Write as _;
                let _ = writeln!(f, "done {} ms {}", t0.elapsed().as_millis(), m.key);
                let _ = f.flush();
            }
            (row, played)
        },
        |i, outcome| {
            let key = keys[i].clone();
            let failure = outcome.failure();
            let (row, played) = match outcome {
                Outcome::Done((row, played)) => (row, played),
                _ => (json!({ "key": key }), None),
            };
            let k = finished.fetch_add(1, Ordering::Relaxed) + 1;
            if opts.verbose {
                if let Some(f) = &failure {
                    eprintln!("FAIL {key}: {f}");
                } else if let Some(Err(e)) = &played {
                    eprintln!("FAIL {key}: play: {e}");
                }
                if k.is_multiple_of(50) || k == n {
                    eprintln!("{k}/{n} movies");
                }
            }
            if let Ok(mut o) = out.lock() {
                o[i] = Some(Checked {
                    key,
                    row,
                    played,
                    failure,
                });
            }
        },
    );
    out.into_inner()
        .unwrap_or_default()
        .into_iter()
        .flatten()
        .collect()
}

/// The index (one row per movie, with `played` added when it was played).
pub fn index_json(results: &[Checked]) -> Value {
    Value::Array(
        results
            .iter()
            .map(|c| {
                let mut r = c.row.clone();
                if let Some(f) = &c.failure {
                    r["failure"] = json!(f);
                }
                match &c.played {
                    Some(Ok(p)) => {
                        r["played"] = json!({
                            "pictures": p.pictures,
                            "duration_ms": p.duration_ms.round(),
                            "warnings": p.warnings,
                            "render_errors": p.render_errors,
                        });
                    }
                    Some(Err(e)) => r["played"] = json!({ "error": e }),
                    None => {}
                }
                r
            })
            .collect(),
    )
}

/// Per movie, the output hash and picture count of the ones played.
pub fn baseline_json(results: &[Checked]) -> Value {
    Value::Object(
        results
            .iter()
            .filter(|c| c.retail_only())
            .filter_map(|c| match &c.played {
                Some(Ok(p)) => Some((
                    c.key.clone(),
                    json!({ "hash": p.hash, "pictures": p.pictures }),
                )),
                _ => None,
            })
            .collect(),
    )
}

/// Where `index.json`'s rows and `baseline.json` record the content a run used.
pub const CONTENT_KEY: &str = "_content";

/// The content a run used, for `index.json` and `baseline.json` ([`CONTENT_KEY`]): the
/// edition its sounds and its 3-D fonts came from (`us`, `uk`, `null`: not recognised).
/// The output of a movie with speech or 3-D text depends on it
/// (`docs/editions.md`).
pub fn content_json(used: &mm_content::EditionUse) -> Value {
    let k = |e: Option<mm_content::Edition>| e.map_or(Value::Null, |e| json!(e.key()));
    json!({ "sounds": k(used.sounds), "fonts": k(used.fonts) })
}

/// Why a run with `content` ([`content_json`]) can't be compared with `baseline`: it
/// was made with another edition's sounds or fonts. `None` when they match, or when the
/// baseline doesn't say (made before editions were recorded).
pub fn content_mismatch(baseline: &Value, content: &Value) -> Option<String> {
    let was = baseline.get(CONTENT_KEY)?;
    (was != content).then(|| {
        format!(
            "the baseline was made with other content ({was}) than this run ({content}): \
             compare with the same edition (--edition, --voices), or pass --across-editions \
             to list what the other edition changes"
        )
    })
}

/// The movies whose output differs from `baseline`: changed hash, no longer played, or
/// played now but not then. One line each. (The baseline's [`CONTENT_KEY`] is no movie.)
pub fn compare(baseline: &Value, results: &[Checked]) -> Vec<String> {
    let now = baseline_json(results);
    let (Some(old), Some(new)) = (baseline.as_object(), now.as_object()) else {
        return vec!["baseline is not a JSON object".into()];
    };
    let mut out = Vec::new();
    for (k, v) in old.iter().filter(|(k, _)| *k != CONTENT_KEY) {
        match new.get(k) {
            None if results.iter().any(|c| &c.key == k) => {
                out.push(format!("{k}: no longer played"));
            }
            None => out.push(format!("{k}: not in this run")),
            Some(n) if n["hash"] != v["hash"] => out.push(format!(
                "{k}: output changed ({} pictures, was {})",
                n["pictures"], v["pictures"]
            )),
            Some(_) => {}
        }
    }
    for k in new.keys() {
        if !old.contains_key(k) {
            out.push(format!("{k}: played now, not in the baseline"));
        }
    }
    out
}

/// The robustness failures of a run: panics, time-outs, too much memory, and movies that
/// should play on retail content alone but did not.
pub fn failures(results: &[Checked]) -> Vec<String> {
    results
        .iter()
        .filter_map(|c| match (&c.failure, &c.played) {
            (Some(f), _) => Some(format!("{}: {f}", c.key)),
            (None, Some(Err(e))) if c.retail_only() => Some(format!("{}: play: {e}", c.key)),
            _ => None,
        })
        .collect()
}

/// Cluster the movies that need content retail lacks by what they need, to tell
/// add-on packs apart, with the number of movies needing each. Add-on sids differ between
/// installs, so a product is known by the title the movie's source list gives its sid
/// (`Long/Short`). Content missing under a sid without such a title (the base product,
/// sid 2, when a pack was copied into 3D Movie Maker's own files; or a source list entry
/// such as "Copy of") is put with the one titled product whose movies miss the same
/// chunk tag and number, else by tag and the number's top 16 bits.
pub fn addon_clusters(index: &Value) -> Vec<(String, usize)> {
    let rows: Vec<&Value> = index.as_array().into_iter().flatten().collect();
    let titled = |row: &Value, sid: &str| {
        row["sources"][sid]
            .as_str()
            .filter(|t| sid != "2" && t.contains('/'))
            .map(str::to_string)
    };
    // Each sid's missing (tag, number)s.
    let missing = |row: &Value| -> Vec<(String, String, u32)> {
        let mut out = Vec::new();
        for (sid, by) in row["missing"].as_object().into_iter().flatten() {
            if sid == "0" {
                continue; // the movie's own chunks: a damaged file, not an add-on
            }
            for (ctg, cnos) in by.as_object().into_iter().flatten() {
                for c in cnos.as_array().into_iter().flatten() {
                    if let Some(c) = c
                        .as_str()
                        .and_then(|s| u32::from_str_radix(s.trim_start_matches("0x"), 16).ok())
                    {
                        out.push((sid.clone(), ctg.clone(), c));
                    }
                }
            }
        }
        out
    };
    let mut known: BTreeMap<(String, u32), std::collections::BTreeSet<String>> = BTreeMap::new();
    for row in &rows {
        for (sid, ctg, c) in missing(row) {
            if let Some(t) = titled(row, &sid) {
                known.entry((ctg, c)).or_default().insert(t);
            }
        }
    }
    let mut count: BTreeMap<String, usize> = BTreeMap::new();
    for row in &rows {
        let mut keys: Vec<String> = Vec::new();
        for (sid, ctg, c) in missing(row) {
            keys.push(match titled(row, &sid) {
                Some(t) => format!("\"{t}\""),
                None => match known.get(&(ctg.clone(), c)) {
                    Some(ts) if ts.len() == 1 => {
                        format!("\"{}\" (by chunk number)", ts.iter().next().unwrap_or(&sid))
                    }
                    _ => format!("sid {sid} {ctg} {:#x}xxxx", c >> 16),
                },
            });
        }
        keys.sort();
        keys.dedup();
        for k in keys {
            *count.entry(k).or_default() += 1;
        }
    }
    let mut v: Vec<(String, usize)> = count.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    v
}

/// A global allocator that counts, per thread, the bytes a thread has allocated and not
/// freed, and refuses (a null pointer: the process aborts with "memory allocation
/// failed") an allocation that would take a thread over its hard limit. Declare it in a
/// binary that runs [`check`]:
///
/// ```ignore
/// #[global_allocator]
/// static ALLOC: mm_movie_cli::corpus::Budget = mm_movie_cli::corpus::Budget;
/// ```
///
/// Memory freed by another thread than the one that allocated it is counted against the
/// freeing thread, so the counts are approximate; they are meant to catch a runaway
/// allocation, not to measure.
#[allow(unsafe_code)]
mod budget {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    /// Over this the run is reported against the movie ([`super::Outcome::OverBudget`]).
    pub const SOFT: u64 = 1 << 30;
    /// Over this an allocation is refused: 6 GiB, or 3 GiB where addresses are 32-bit.
    /// Counted in 64 bits on every target (on i686, `6 << 30` as an `isize` is negative
    /// and refused every allocation).
    pub const HARD: u64 = if usize::BITS >= 64 { 6 << 30 } else { 3 << 30 };
    const _: () = assert!(HARD > SOFT);

    thread_local! {
        static LIVE: Cell<i64> = const { Cell::new(0) };
        static PEAK: Cell<i64> = const { Cell::new(0) };
    }

    pub struct Budget;

    pub(super) fn grow(n: usize) -> bool {
        LIVE.try_with(|l| {
            let now = l.get().saturating_add(n as i64);
            if now > HARD as i64 {
                return false;
            }
            l.set(now);
            let _ = PEAK.try_with(|p| p.set(p.get().max(now)));
            true
        })
        .unwrap_or(true)
    }

    pub(super) fn shrink(n: usize) {
        let _ = LIVE.try_with(|l| l.set(l.get().saturating_sub(n as i64)));
    }

    pub fn reset() {
        let _ = LIVE.try_with(|l| l.set(0));
        let _ = PEAK.try_with(|p| p.set(0));
    }

    pub fn peak() -> u64 {
        PEAK.try_with(|p| p.get().max(0) as u64).unwrap_or(0)
    }

    pub fn exceeded() -> bool {
        peak() > SOFT
    }

    // SAFETY: forwards every call to `System` unchanged; only counts, and refuses
    // (returns null, as an allocator may) an allocation over the hard limit.
    unsafe impl GlobalAlloc for Budget {
        unsafe fn alloc(&self, l: Layout) -> *mut u8 {
            if !grow(l.size()) {
                return std::ptr::null_mut();
            }
            // SAFETY: the caller's contract is System's.
            unsafe { System.alloc(l) }
        }
        unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
            if !grow(l.size()) {
                return std::ptr::null_mut();
            }
            // SAFETY: as above.
            unsafe { System.alloc_zeroed(l) }
        }
        unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
            shrink(l.size());
            // SAFETY: as above.
            unsafe { System.dealloc(p, l) }
        }
        unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
            if n > l.size() {
                if !grow(n - l.size()) {
                    return std::ptr::null_mut();
                }
            } else {
                shrink(l.size() - n);
            }
            // SAFETY: as above.
            let q = unsafe { System.realloc(p, l, n) };
            if q.is_null() && n > l.size() {
                shrink(n - l.size());
            }
            q
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guarded_reports_panics_and_time_outs() {
        let mut got = BTreeMap::new();
        guarded(
            vec![0u32, 1, 2],
            2,
            // Generous: a panic's backtrace can take a while on a slow runner.
            Duration::from_secs(2),
            |j| match j {
                0 => 7,
                1 => panic!("boom"),
                _ => {
                    std::thread::sleep(Duration::from_secs(30));
                    9
                }
            },
            |i, o| {
                got.insert(i, o);
            },
        );
        assert_eq!(got[&0], Outcome::Done(7));
        assert_eq!(got[&1], Outcome::Panicked("boom".into()));
        assert_eq!(got[&2], Outcome::TimedOut);
    }

    #[test]
    fn tags_in_warnings() {
        assert_eq!(
            last_tag(
                "scene 8: actor 10956 template 0:TMPL:0x14: not found: 3-D font 5:TDF :0x10002"
            ),
            Some((5, "TDF".to_string(), 0x10002))
        );
        assert_eq!(last_tag("no tag here: 0x12"), None);
    }

    #[test]
    fn clusters_put_untitled_content_with_the_pack_that_has_it() {
        let index = json!([
            {"sources": {"2": "3D Movie Maker/3DMovie", "4": "Pack/PACK"},
             "missing": {"4": {"TMPL": ["0x21000"]}}},
            {"sources": {"2": "3D Movie Maker/3DMovie"},
             "missing": {"2": {"TMPL": ["0x21000"], "BKGD": ["0x90001"]}}},
            {"sources": {"0": "This movie document"}, "missing": {"0": {"MSND": ["0x4"]}}},
        ]);
        assert_eq!(
            addon_clusters(&index),
            vec![
                ("\"Pack/PACK\"".to_string(), 1),
                ("\"Pack/PACK\" (by chunk number)".to_string(), 1),
                ("sid 2 BKGD 0x9xxxx".to_string(), 1),
            ]
        );
    }

    #[test]
    fn budget_counts_in_64_bits_on_every_target() {
        std::thread::spawn(|| {
            budget::reset();
            assert!(budget::grow(1 << 20), "a small allocation is allowed");
            // Half the address space: within 3 GiB on 32-bit targets, refused on 64-bit.
            let half = usize::MAX / 2;
            assert_eq!(budget::grow(half), half as u64 + (1 << 20) <= budget::HARD);
            budget::reset();
            assert!(budget::grow(1000));
            budget::shrink(1000);
            assert_eq!(budget::peak(), 1000);
            assert!(!budget::exceeded());
        })
        .join()
        .unwrap();
    }

    #[test]
    fn timed_out_threads_still_count_against_the_limit() {
        use std::sync::atomic::AtomicUsize;
        static ACTIVE: AtomicUsize = AtomicUsize::new(0);
        static MOST: AtomicUsize = AtomicUsize::new(0);
        let mut got = BTreeMap::new();
        guarded(
            // Times out at 1 s, ends at 1.5 s: before the slot counts as lost for good
            // (another second). Wide margins, so a slow runner doesn't flip the result.
            vec![1500u64, 0, 0, 0],
            1,
            Duration::from_secs(1),
            |ms| {
                let n = ACTIVE.fetch_add(1, Ordering::SeqCst) + 1;
                MOST.fetch_max(n, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(ms));
                ACTIVE.fetch_sub(1, Ordering::SeqCst);
            },
            |i, o| {
                got.insert(i, o);
            },
        );
        assert_eq!(got[&0], Outcome::TimedOut);
        for i in 1..4 {
            assert_eq!(got[&i], Outcome::Done(()));
        }
        assert_eq!(
            MOST.load(Ordering::SeqCst),
            1,
            "never two at once with threads = 1"
        );
    }

    #[test]
    fn jobs_behind_a_thread_that_never_ends_are_not_run() {
        let mut got = BTreeMap::new();
        let t0 = Instant::now();
        guarded(
            vec![20_000u64, 0],
            1,
            Duration::from_millis(100),
            |ms| std::thread::sleep(Duration::from_millis(ms)),
            |i, o| {
                got.insert(i, o);
            },
        );
        assert_eq!(got[&0], Outcome::TimedOut);
        assert_eq!(got[&1], Outcome::NotRun);
        assert!(t0.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn stores_in_a_checkout_are_ignored() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("repo/.git")).unwrap();
        let store = t.path().join("repo/a/store");
        prepare_store(&store).unwrap();
        let g = std::fs::read_to_string(store.join(".gitignore")).unwrap();
        assert_eq!(g.lines().last(), Some("*"));
        let plain = t.path().join("plain");
        prepare_store(&plain).unwrap();
        assert!(!plain.join(".gitignore").exists());
    }

    #[test]
    fn languages() {
        assert_eq!(language_of("3D Movie Maker/3DMovie"), Some("en"));
        assert_eq!(language_of("3D Creador de Películas/3DMovie"), Some("es"));
        assert_eq!(language_of("Something else"), None);
    }

    #[test]
    fn compare_lists_changes() {
        let played = |k: &str, h: &str| Checked {
            key: k.into(),
            row: json!({"retail_only": true}),
            played: Some(Ok(Played {
                pictures: 1,
                duration_ms: 0.0,
                hash: h.into(),
                warnings: 0,
                render_errors: 0,
            })),
            failure: None,
        };
        let base = json!({"a": {"hash": "1", "pictures": 1}, "b": {"hash": "2", "pictures": 1}});
        let now = vec![played("a", "1"), played("b", "3"), played("c", "4")];
        let d = compare(&base, &now);
        assert_eq!(d.len(), 2, "{d:?}");
        assert!(d[0].starts_with("b: output changed"));
        assert!(d[1].starts_with("c: played now"));
        // The content the baseline was made with is not a movie.
        let mut base = base;
        base[CONTENT_KEY] = json!({"sounds": "us", "fonts": "us"});
        assert_eq!(compare(&base, &now), d);
    }

    #[test]
    fn a_baseline_of_another_edition_is_refused() {
        use mm_content::{Edition, EditionUse};
        let used = |s, f| EditionUse {
            sounds: Some(s),
            fonts: Some(f),
            ..EditionUse::default()
        };
        let us = content_json(&used(Edition::Us, Edition::Us));
        assert_eq!(us, json!({"sounds": "us", "fonts": "us"}));
        let uk_voices = content_json(&used(Edition::Uk, Edition::Us));
        let mut base = json!({"a": {"hash": "1", "pictures": 1}});
        // Made before editions were recorded: compared as before.
        assert_eq!(content_mismatch(&base, &uk_voices), None);
        base[CONTENT_KEY] = us.clone();
        assert_eq!(content_mismatch(&base, &us), None);
        let why = content_mismatch(&base, &uk_voices).unwrap();
        assert!(why.contains("--across-editions"), "{why}");
        assert_eq!(
            content_json(&EditionUse::default()),
            json!({"sounds": null, "fonts": null})
        );
    }
}

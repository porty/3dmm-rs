//! The community-movie corpus: index it, check it, keep and compare a baseline of its
//! output. See docs/community-corpus.md; fetch it first with
//! `scripts/community/community.py fetch`.
//!
//! ```sh
//! cargo run --release -p mm-movie-cli --example community -- --content RETAIL.iso index
//! ```
//!
//! * `index` (or `check`): decode every movie, write `STORE/index.json` (one row per
//!   movie), play every movie that needs only retail content to the end, and fail on
//!   any panic, time-out, runaway memory or retail-only movie that does not play.
//! * `baseline`: the same, then write `STORE/baseline.json` (per movie, a hash of its
//!   played output).
//! * `compare`: the same, then list the movies whose output differs from the baseline
//!   (and fail if any does).
//! * `addons`: from `STORE/index.json`, the content retail lacks, clustered, with the
//!   number of movies needing each.

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use clap::{Parser, Subcommand};
use mm_movie_cli::corpus::{self, Budget, CheckOptions};

#[global_allocator]
static ALLOC: Budget = Budget;

#[derive(Parser)]
struct Cli {
    /// The store [default: $MM_COMMUNITY_DIR, else target/community]
    #[arg(long, global = true)]
    store: Option<PathBuf>,
    /// The retail content: the ISO or a content directory; again for more (the other
    /// edition's disc, content packs) [default: $MM_CONTENT_DIR]
    #[arg(long, global = true)]
    content: Vec<PathBuf>,
    /// Movies worked on at once [default: the number of cores]
    #[arg(long, global = true)]
    threads: Option<usize>,
    /// Seconds a movie may take before it is reported as hung
    #[arg(long, global = true, default_value_t = 300)]
    timeout: u64,
    /// Only movies whose key contains one of these (repeatable)
    #[arg(long, global = true)]
    only: Vec<String>,
    /// The edition whose sounds and 3-D fonts to use, when the content has both (us, uk)
    /// [default: the content's own; the settings file and $MM_EDITION are not read]
    #[arg(long, global = true, value_parser = parse_edition)]
    edition: Option<mm_content::Edition>,
    /// The edition whose sounds to use, over --edition (us, uk)
    #[arg(long, global = true, value_parser = parse_edition)]
    voices: Option<mm_content::Edition>,
    /// compare: compare with a baseline made with another edition's content
    #[arg(long, global = true)]
    across_editions: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand, PartialEq)]
enum Cmd {
    /// Decode, index and play the corpus (alias: check)
    #[command(alias = "check")]
    Index,
    /// Index and play, then write the baseline of output hashes
    Baseline,
    /// Index and play, then list the movies whose output differs from the baseline
    Compare,
    /// Cluster the content retail lacks, from the index
    Addons,
}

fn parse_edition(s: &str) -> Result<mm_content::Edition, String> {
    s.parse()
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("community: {e}");
            ExitCode::from(2)
        }
    }
}

fn write_json(path: &std::path::Path, v: &serde_json::Value) -> Result<(), String> {
    let s = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, s).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

fn read_json(path: &std::path::Path) -> Result<serde_json::Value, String> {
    let s = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&s).map_err(|e| format!("{}: {e}", path.display()))
}

fn run(cli: Cli) -> Result<bool, String> {
    let store = cli
        .store
        .or_else(|| std::env::var_os("MM_COMMUNITY_DIR").map(PathBuf::from))
        .unwrap_or_else(corpus::default_store);
    if cli.cmd == Cmd::Addons {
        let index = read_json(&store.join("index.json"))?;
        let rows = index.as_array().map_or(0, Vec::len);
        let need = index
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| r["load"] == "ok" && r["retail_only"] == false)
            .count();
        println!("{need} of {rows} movies need content the retail disc lacks:");
        for (k, n) in corpus::addon_clusters(&index) {
            println!("{n:5}  {k}");
        }
        return Ok(true);
    }
    let mut content = cli.content;
    if content.is_empty() {
        content.extend(std::env::var_os("MM_CONTENT_DIR").map(PathBuf::from));
    }
    if content.is_empty() {
        return Err(
            "give --content (the retail ISO or content directory) or set MM_CONTENT_DIR".into(),
        );
    }
    // Pinned: what a program remembered (the settings file) or the environment chose
    // doesn't change a run's output.
    let choice = mm_content::EditionChoice {
        edition: cli.edition,
        voices: cli.voices,
    };
    let loc = mm_content::locate::locate(&content)?;
    let (lib, used) = loc
        .open_exact(choice)
        .map_err(|e| format!("3D Movie Maker content {}: {e}", loc.describe()))?;
    for n in &used.notes {
        eprintln!("community: {n}");
    }
    let content = corpus::content_json(&used);
    // A baseline of other content is refused before the run, not after it.
    let baseline = match cli.cmd {
        Cmd::Compare => {
            let base = read_json(&store.join("baseline.json"))?;
            if let Some(why) = corpus::content_mismatch(&base, &content) {
                if !cli.across_editions {
                    return Err(why);
                }
                println!("across editions: {why}");
            }
            Some(base)
        }
        _ => None,
    };
    if corpus::movies(&store).is_empty() {
        return Err(format!(
            "no movies under {}: run scripts/community/community.py fetch",
            store.join("x").display()
        ));
    }
    if cli.cmd == Cmd::Baseline && !cli.only.is_empty() {
        return Err(
            "baseline --only would replace the whole baseline with a part of it: \
             write the baseline from a full run, or use compare --only"
                .into(),
        );
    }
    corpus::prepare_store(&store).map_err(|e| format!("{}: {e}", store.display()))?;
    let mut opts = CheckOptions {
        limit: Duration::from_secs(cli.timeout),
        only: cli.only,
        ..CheckOptions::default()
    };
    if let Some(t) = cli.threads {
        opts.threads = t;
    }
    let results = corpus::check(&store, Arc::new(lib), &opts);
    let mut index = corpus::index_json(&results);
    for r in index.as_array_mut().into_iter().flatten() {
        r[corpus::CONTENT_KEY] = content.clone();
    }
    if opts.only.is_empty() {
        write_json(&store.join("index.json"), &index)?;
    }
    let count = |f: &dyn Fn(&serde_json::Value) -> bool| {
        index.as_array().unwrap().iter().filter(|r| f(r)).count()
    };
    println!(
        "{} movies: decoded {}, loaded {}, retail-only {}, played {} (retail-only {})",
        results.len(),
        count(&|r| r["decode"] == "ok"),
        count(&|r| r["load"] == "ok"),
        count(&|r| r["retail_only"] == true),
        results
            .iter()
            .filter(|c| matches!(c.played, Some(Ok(_))))
            .count(),
        results
            .iter()
            .filter(|c| c.retail_only() && matches!(c.played, Some(Ok(_))))
            .count()
    );
    let failures = corpus::failures(&results);
    for f in &failures {
        println!("FAIL {f}");
    }
    let mut ok = failures.is_empty();
    match cli.cmd {
        Cmd::Baseline => {
            let path = store.join("baseline.json");
            let mut base = corpus::baseline_json(&results);
            base[corpus::CONTENT_KEY] = content.clone();
            write_json(&path, &base)?;
            println!("baseline written: {}", path.display());
        }
        Cmd::Compare => {
            let base = baseline.unwrap_or_default();
            let mut diffs = corpus::compare(&base, &results);
            if !opts.only.is_empty() {
                diffs.retain(|d| !d.ends_with(": not in this run"));
            }
            for d in &diffs {
                println!("CHANGED {d}");
            }
            println!("{} movie(s) differ from the baseline", diffs.len());
            ok &= diffs.is_empty();
        }
        _ => {}
    }
    Ok(ok)
}

//! The community-movie corpus (docs/community-corpus.md), when it is here: every movie
//! decodes without a panic, a hang or runaway memory, and every movie that needs only
//! retail content plays to the end, rendering each picture. Local only: needs
//! `MM_COMMUNITY_DIR` (the store `scripts/community/community.py fetch` filled) and
//! `MM_CONTENT_DIR` (the retail ISO or content); skipped when either is unset or empty.
//! Run it optimised:
//!
//! ```sh
//! MM_COMMUNITY_DIR=$PWD/target/community MM_CONTENT_DIR=/path/3DMOVIE.iso \
//!     cargo test --release -p mm-movie-cli --test community -- --nocapture
//! ```
//!
//! With a baseline in the store (`--example community -- baseline`), the movies whose
//! output changed are listed (not a failure here; `--example community -- compare`
//! fails on them).

use std::path::PathBuf;
use std::sync::Arc;

use mm_movie_cli::corpus::{self, Budget, CheckOptions};

#[global_allocator]
static ALLOC: Budget = Budget;

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

#[test]
fn community_corpus_decodes_and_plays() {
    let (Some(store), Some(content)) = (env_path("MM_COMMUNITY_DIR"), env_path("MM_CONTENT_DIR"))
    else {
        eprintln!(
            "skipping: set MM_COMMUNITY_DIR (the community corpus store) and MM_CONTENT_DIR \
             (the retail ISO or content) to run"
        );
        return;
    };
    if corpus::movies(&store).is_empty() {
        eprintln!(
            "skipping: no movies under {} (scripts/community/community.py fetch)",
            store.join("x").display()
        );
        return;
    }
    // The content as given: not an edition someone chose in a program (settings file) or
    // the environment.
    let opened = mm_content::locate::locate(&[content])
        .and_then(|loc| loc.open_exact(mm_content::EditionChoice::default()));
    let (lib, used) = match opened {
        Ok(l) => l,
        Err(e) => {
            eprintln!("skipping: no retail content: {e}");
            return;
        }
    };
    let content = corpus::content_json(&used);
    let opts = CheckOptions {
        only: std::env::var("MM_COMMUNITY_ONLY")
            .ok()
            .map(|s| s.split(',').map(str::to_string).collect())
            .unwrap_or_default(),
        ..CheckOptions::default()
    };
    let results = corpus::check(&store, Arc::new(lib), &opts);
    let played = results
        .iter()
        .filter(|c| matches!(c.played, Some(Ok(_))))
        .count();
    eprintln!("{} movies checked, {played} played", results.len());
    if let Ok(s) = std::fs::read_to_string(store.join("baseline.json"))
        && let Ok(base) = serde_json::from_str(&s)
    {
        if let Some(why) = corpus::content_mismatch(&base, &content) {
            eprintln!("not compared with the baseline: {why}");
        } else {
            let mut diffs = corpus::compare(&base, &results);
            if !opts.only.is_empty() {
                diffs.retain(|d| !d.ends_with(": not in this run"));
            }
            for d in &diffs {
                eprintln!("changed against the baseline: {d}");
            }
        }
    }
    let failures = corpus::failures(&results);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

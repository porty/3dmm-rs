//! Child processes (ffmpeg, FluidSynth) with a watchdog: a wall-clock limit, an optional
//! cap on the size of a file the child writes, and Ctrl-C. A child that exceeds any of
//! them is killed, so `mmmovie video` cannot hang or fill the disk on bad input.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Child, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::Res;

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

/// Install the Ctrl-C handler (once): it only sets a flag that the render loop and
/// [`wait`] check, so the work directory and children are cleaned up normally.
pub fn install_interrupt_handler() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let _ = ctrlc::set_handler(|| {
            if INTERRUPTED.swap(true, Ordering::SeqCst) {
                // Second Ctrl-C: give up at once.
                std::process::exit(130);
            }
            eprintln!("\nmmmovie: interrupted; cleaning up (Ctrl-C again to quit at once)");
        });
    });
}

/// Ask the running export to stop (as Ctrl-C does): the render loop and child watchdogs
/// see it, clean up and return an "interrupted" error.
pub fn request_interrupt() {
    INTERRUPTED.store(true, Ordering::SeqCst);
}

/// Clear a request, before starting another export in the same process.
pub fn clear_interrupt() {
    INTERRUPTED.store(false, Ordering::SeqCst);
}

/// Whether Ctrl-C was pressed (or [`request_interrupt`] called).
pub fn interrupted() -> bool {
    INTERRUPTED.load(Ordering::SeqCst)
}

/// Fails if Ctrl-C was pressed.
pub fn check_interrupt() -> Res<()> {
    if interrupted() {
        Err("interrupted".into())
    } else {
        Ok(())
    }
}

/// What a child may use before it is killed.
#[derive(Debug, Clone)]
pub struct Limits {
    pub time: Duration,
    /// A file the child writes and the most bytes it may reach.
    pub output: Option<(PathBuf, u64)>,
}

impl Limits {
    pub fn time(time: Duration) -> Self {
        Limits { time, output: None }
    }
}

/// A wall-clock allowance: `base` plus `per_s` per second of media, saturating at a day.
pub fn allowance(base_s: f64, media_ms: f64, per_s: f64) -> Duration {
    let s = base_s + (media_ms.max(0.0) / 1000.0) * per_s;
    Duration::from_secs_f64(if s.is_finite() {
        s.min(86_400.0)
    } else {
        86_400.0
    })
}

/// Keep the first bytes of a child's stderr (read on a thread so the pipe never fills).
pub fn collect_stderr(child: &mut Child) -> Option<std::thread::JoinHandle<String>> {
    let mut err = child.stderr.take()?;
    Some(std::thread::spawn(move || {
        let mut keep = Vec::new();
        let mut buf = [0u8; 4096];
        while let Ok(n) = err.read(&mut buf) {
            if n == 0 {
                break;
            }
            if keep.len() < 16 * 1024 {
                keep.extend_from_slice(&buf[..n]);
            }
        }
        String::from_utf8_lossy(&keep).trim().to_string()
    }))
}

/// Wait for `child` within `limits`; kill it (and fail) on timeout, oversized output or
/// Ctrl-C.
pub fn wait(child: &mut Child, limits: &Limits, what: &str) -> Res<ExitStatus> {
    let start = Instant::now();
    let mut nap = Duration::from_millis(1);
    loop {
        match child.try_wait() {
            Ok(Some(st)) => return Ok(st),
            Ok(None) => {}
            Err(e) => return Err(format!("{what}: waiting: {e}")),
        }
        let why = if interrupted() {
            Some("interrupted".to_string())
        } else if start.elapsed() > limits.time {
            Some(format!(
                "took longer than {:.0} s; stopped",
                limits.time.as_secs_f64()
            ))
        } else {
            limits.output.as_ref().and_then(|(p, max)| {
                let len = file_len(p);
                (len > *max)
                    .then(|| format!("{} grew past {} MB; stopped", p.display(), max / 1_000_000))
            })
        };
        if let Some(why) = why {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{what}: {why}"));
        }
        std::thread::sleep(nap);
        nap = (nap * 2).min(Duration::from_millis(100));
    }
}

fn file_len(p: &Path) -> u64 {
    std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)
}

/// A path that is safe as a program argument: a relative path starting with `-` would be
/// taken for an option, so it gets a `./` prefix.
pub fn arg_path(p: &Path) -> PathBuf {
    if p.is_relative() && p.as_os_str().to_string_lossy().starts_with('-') {
        Path::new(".").join(p)
    } else {
        p.to_path_buf()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dash_paths_get_a_dot_slash() {
        assert_eq!(arg_path(Path::new("-y.mp4")), PathBuf::from("./-y.mp4"));
        assert_eq!(
            arg_path(Path::new("-dir/a.wav")),
            PathBuf::from("./-dir/a.wav")
        );
        assert_eq!(arg_path(Path::new("a-b.mp4")), PathBuf::from("a-b.mp4"));
        assert_eq!(arg_path(Path::new("/tmp/-x")), PathBuf::from("/tmp/-x"));
    }

    #[test]
    fn allowance_is_bounded() {
        assert_eq!(allowance(10.0, 5000.0, 2.0), Duration::from_secs(20));
        assert_eq!(allowance(10.0, f64::INFINITY, 2.0).as_secs(), 86_400);
    }

    #[cfg(unix)]
    #[test]
    fn hung_children_are_killed() {
        let mut c = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let t = Instant::now();
        let r = wait(&mut c, &Limits::time(Duration::from_millis(200)), "sleep");
        assert!(r.unwrap_err().contains("longer than"));
        assert!(t.elapsed() < Duration::from_secs(10));
    }
}

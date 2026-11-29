//! The Export… panel (native only): `mmmovie video` (`mm_movie_cli::media::video_cmd`) on
//! a background thread, with a preset, smooth motion and frame rate, a progress bar and
//! Cancel.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use mm_movie::Movie;
use mm_movie_cli::media::{VideoOptions, VideoProgress, video_cmd};
use mm_movie_cli::{Preset, RenderArgs, proc};

/// What the export thread reports.
#[derive(Debug, Clone, Default)]
pub struct JobState {
    pub phase: String,
    pub done: u64,
    pub total: u64,
    /// `Some` when finished: a summary or the error.
    pub result: Option<Result<String, String>>,
}

pub struct Job {
    pub state: Arc<Mutex<JobState>>,
    pub started: Instant,
    pub output: PathBuf,
}

/// The panel's choices and the running job.
pub struct ExportUi {
    pub open: bool,
    pub preset: Preset,
    pub smooth: bool,
    pub fps: u32,
    pub job: Option<Job>,
    /// The last job's outcome.
    pub last: String,
    /// Progress (0..1) and its text, as of the last [`poll`](Self::poll).
    pub progress: (f32, String),
}

impl Default for ExportUi {
    fn default() -> Self {
        ExportUi {
            open: false,
            preset: Preset::Smooth1080p,
            smooth: true,
            fps: 24,
            job: None,
            last: String::new(),
            progress: (0.0, String::new()),
        }
    }
}

impl ExportUi {
    /// Whether a job is running.
    pub fn running(&self) -> bool {
        self.job
            .as_ref()
            .is_some_and(|j| j.state.lock().map(|s| s.result.is_none()).unwrap_or(false))
    }

    /// Start exporting `movie` to `output` (an .mp4, .mkv, .mov or .webm).
    pub fn start(&mut self, movie: Arc<Movie>, name: &str, output: PathBuf) {
        if self.running() {
            return;
        }
        proc::clear_interrupt();
        let state = Arc::new(Mutex::new(JobState {
            phase: "Mixing the sound…".into(),
            ..JobState::default()
        }));
        let opts = VideoOptions {
            preset: Some(self.preset),
            fps: Some(f64::from(self.fps)),
            smooth: Some(self.smooth),
            ctrl_c: false,
            ..VideoOptions::default()
        };
        let args = RenderArgs::new(PathBuf::from(name));
        let st = state.clone();
        let out = output.clone();
        let spawned = std::thread::Builder::new()
            .name("export".into())
            .spawn(move || {
                let r = video_cmd(movie, &args, &out, &opts, &mut |p| {
                    if let Ok(mut s) = st.lock() {
                        match p {
                            VideoProgress::Audio => s.phase = "Mixing the sound…".into(),
                            VideoProgress::Frames(f) => {
                                s.phase = "Rendering".into();
                                s.done = f.frames_done;
                                s.total = f.frames_total;
                            }
                            VideoProgress::Finishing => s.phase = "Finishing…".into(),
                        }
                    }
                });
                let res = r.map(|rep| {
                    format!(
                        "{} frames at {} fps ({:.1} s), {:.1} frames/s on {} threads",
                        rep.frames,
                        rep.fps,
                        rep.frames as f64 / rep.fps,
                        rep.stats.fps(),
                        rep.stats.threads
                    )
                });
                if let Ok(mut s) = st.lock() {
                    s.result = Some(res);
                }
            });
        match spawned {
            Ok(_) => {
                self.job = Some(Job {
                    state,
                    started: Instant::now(),
                    output,
                });
                self.last.clear();
            }
            Err(e) => self.last = format!("Export: could not start a thread: {e}"),
        }
    }

    /// Ask the running job to stop.
    pub fn cancel(&self) {
        if self.running() {
            proc::request_interrupt();
        }
    }

    /// Update [`progress`](Self::progress); takes a finished job's result. Returns
    /// whether anything changed.
    pub fn poll(&mut self) -> bool {
        let p = self.poll_inner();
        let changed = p != self.progress;
        self.progress = p;
        changed
    }

    fn poll_inner(&mut self) -> (f32, String) {
        let Some(job) = &self.job else {
            return (0.0, self.last.clone());
        };
        let s = job.state.lock().map(|s| s.clone()).unwrap_or_default();
        if let Some(r) = s.result {
            let name = job
                .output
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            self.last = match r {
                Ok(m) => format!("Exported {name}: {m}"),
                Err(e) if e == "interrupted" => format!("Export of {name} cancelled"),
                Err(e) => format!("Export failed: {e}"),
            };
            self.job = None;
            return (0.0, self.last.clone());
        }
        let frac = if s.total > 0 {
            s.done as f32 / s.total as f32
        } else {
            0.0
        };
        let el = job.started.elapsed().as_secs_f64();
        let text = if s.total > 0 {
            format!(
                "{} {}/{} frames ({:.0}%) · {:.0} s",
                s.phase,
                s.done,
                s.total,
                frac * 100.0,
                el
            )
        } else {
            format!("{} · {:.0} s", s.phase, el)
        };
        (frac, text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The panel's job runs to the end (and can be cancelled), with content, a sample
    /// movie and ffmpeg.
    #[test]
    fn export_runs_and_cancels() {
        let (Ok(_), Some(dir)) = (
            std::env::var("MM_CONTENT_DIR"),
            std::env::var_os("MM_MOVIES_DIR"),
        ) else {
            eprintln!("MM_CONTENT_DIR / MM_MOVIES_DIR not set; skipping");
            return;
        };
        if std::process::Command::new("ffmpeg")
            .arg("-version")
            .output()
            .is_err()
        {
            eprintln!("no ffmpeg; skipping");
            return;
        }
        let path = std::path::Path::new(&dir).join("Hospital.3mm");
        let Ok(bytes) = std::fs::read(&path) else {
            return;
        };
        let lib = mm_content::Library::from_env().unwrap();
        let movie = Arc::new(Movie::load_bytes(&lib, bytes).unwrap());
        let tmp = std::env::temp_dir().join(format!("mp-export-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let wait = |ui: &mut ExportUi| {
            let t0 = Instant::now();
            while ui.job.is_some() && t0.elapsed().as_secs() < 600 {
                ui.poll();
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        };
        // Cancelled while mixing the sound: nothing is left behind.
        let mut ui = ExportUi::default();
        let early = tmp.join("early.mp4");
        ui.start(movie.clone(), "Hospital", early.clone());
        ui.cancel();
        wait(&mut ui);
        assert!(ui.last.contains("cancelled"), "{}", ui.last);
        assert!(!early.exists() && !tmp.join("early.mp4.part").exists());
        // Cancelled as soon as it renders.
        let mut ui = ExportUi {
            preset: Preset::Smooth1080p,
            ..ExportUi::default()
        };
        ui.start(movie.clone(), "Hospital", tmp.join("cancel.mp4"));
        assert!(ui.running());
        let t0 = Instant::now();
        while ui.progress.0 <= 0.0 && ui.job.is_some() && t0.elapsed().as_secs() < 120 {
            ui.poll();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        ui.cancel();
        wait(&mut ui);
        assert!(ui.last.contains("cancelled"), "{}", ui.last);
        assert!(!tmp.join("cancel.mp4").exists() && !tmp.join("cancel.mp4.part").exists());
        // A whole export.
        let mut ui = ExportUi {
            preset: Preset::Faithful,
            smooth: false,
            fps: 30,
            ..ExportUi::default()
        };
        let out = tmp.join("faithful.mp4");
        ui.start(movie, "Hospital", out.clone());
        wait(&mut ui);
        assert!(ui.last.starts_with("Exported"), "{}", ui.last);
        assert!(std::fs::metadata(&out).unwrap().len() > 100_000);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}

//! Video frames at a constant rate: the selection played (posed) on this thread, mapped
//! to output frames by [`mm_movie::smooth::Sampler`] (smooth motion optional), rendered
//! on a pool of threads (rayon), and handed to a [`FrameSink`] in order.
//!
//! Each job renders one run of identical output frames (a held picture, a blended
//! in-between, a transition picture, black). Pictures are rendered once even when a
//! held run and the transitions on either side need them ([`Picture::image`]). At most
//! `threads + 2` jobs are in flight, so memory stays bounded; finished frames wait in a
//! small reorder buffer until the ones before them are written.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mm_image::RgbaImage;
use mm_movie::render::{FrameRenderer, RenderSettings, transition_frame};
use mm_movie::smooth::{Blender, OutFrames, Picture, SampleStats, Sampler, Shot, SmoothOptions};
use mm_movie::{FrameState, Movie, Player};

use crate::Res;
use crate::output::Plan;

/// Receives the output frames in order.
pub trait FrameSink {
    /// `img` is the next `count` output frames.
    fn frames(&mut self, img: &RgbaImage, count: u64) -> Res<()>;
}

/// How to make the frames.
#[derive(Debug, Clone, Copy)]
pub struct FrameOptions {
    pub fps: f64,
    pub smooth: bool,
    /// Worker threads (0: as many as the machine has, within the memory budget).
    pub threads: usize,
}

/// Progress of [`render_frames`].
#[derive(Debug, Clone, Copy)]
pub struct Progress {
    pub frames_done: u64,
    pub frames_total: u64,
    pub elapsed: Duration,
}

/// What [`render_frames`] did.
#[derive(Debug, Clone, Default)]
pub struct FrameStats {
    pub frames: u64,
    /// Images rendered (each distinct output picture once).
    pub images: u64,
    pub played: u64,
    pub threads: usize,
    pub elapsed: Duration,
    pub sample: SampleStats,
    pub render_errors: Vec<String>,
    pub warnings: Vec<String>,
}

impl FrameStats {
    /// Output frames per second of wall time.
    pub fn fps(&self) -> f64 {
        self.frames as f64 / self.elapsed.as_secs_f64().max(1e-9)
    }
    /// Rendered images per second of wall time.
    pub fn images_per_s(&self) -> f64 {
        self.images as f64 / self.elapsed.as_secs_f64().max(1e-9)
    }
}

/// Memory the workers may use together (their render targets) unless a thread count is
/// asked for.
const MEMORY_BUDGET: u64 = 8 << 30;

/// Worker threads for `settings`: `requested`, or with 0 the machine's parallelism, at
/// most as many render targets as fit in [`MEMORY_BUDGET`].
pub fn worker_threads(settings: &RenderSettings, requested: usize) -> usize {
    if requested > 0 {
        return requested.min(256);
    }
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let (tw, th) = settings.target_size();
    let l = settings.layout();
    // Colour + depth (+ indexed colour and coverage), the resolved stage and the picture.
    let per = tw * th * 10
        + u64::from(l.stage_width) * u64::from(l.stage_height) * 4
        + u64::from(l.width) * u64::from(l.height) * 8;
    let fit = (MEMORY_BUDGET / per.max(1)).max(1) as usize;
    cores.clamp(1, 256).min(fit)
}

/// The selected pictures, posed, from a shared player.
struct Selection {
    player: Rc<RefCell<Player>>,
    first: Option<FrameState>,
    last: u64,
    played: Rc<RefCell<u64>>,
    done: bool,
}

impl Iterator for Selection {
    type Item = FrameState;
    fn next(&mut self) -> Option<FrameState> {
        if self.done {
            return None;
        }
        let f = match self.first.take() {
            Some(f) => Some(f),
            None => self.player.borrow_mut().next_frame(),
        };
        match f {
            Some(f) if f.index <= self.last => {
                *self.played.borrow_mut() += 1;
                Some(f)
            }
            _ => {
                self.done = true;
                None
            }
        }
    }
}

enum Done {
    Image(RgbaImage),
    Picture(Arc<Picture>),
}

impl Done {
    fn image(&self) -> &RgbaImage {
        match self {
            Done::Image(i) => i,
            Done::Picture(p) => p.image.get().expect("rendered"),
        }
    }
}

fn black(w: u32, h: u32) -> RgbaImage {
    let mut img = RgbaImage {
        width: w,
        height: h,
        rgba: vec![0; (w as usize) * (h as usize) * 4],
    };
    for p in img.rgba.as_chunks_mut::<4>().0 {
        p[3] = 255;
    }
    img
}

fn run_job(shot: Shot, r: &mut FrameRenderer) -> Done {
    let (w, h) = r.size();
    match shot {
        Shot::Still(p) => {
            p.image.get_or_init(|| r.render(&p.state));
            Done::Picture(p)
        }
        Shot::Blend { step, u } => Done::Image(r.render(&step.at(u))),
        Shot::Transition {
            from,
            to,
            kind,
            progress,
        } => {
            let to_img = to.image.get_or_init(|| r.render(&to.state));
            let b;
            let from_img = match &from {
                Some(p) => p.image.get_or_init(|| r.render(&p.state)),
                None => {
                    b = black(w, h);
                    &b
                }
            };
            Done::Image(transition_frame(from_img, to_img, kind, progress))
        }
        Shot::Black => Done::Image(black(w, h)),
    }
}

/// Render the selection of `plan` as constant-rate frames into `sink`.
pub fn render_frames(
    movie: &Arc<Movie>,
    plan: &Plan,
    settings: RenderSettings,
    opts: FrameOptions,
    sink: &mut dyn FrameSink,
    progress: &mut dyn FnMut(&Progress),
) -> Res<FrameStats> {
    let started = Instant::now();
    let base = FrameRenderer::new(movie.clone(), settings).map_err(|e| e.to_string())?;
    let threads = worker_threads(&settings, opts.threads);
    let renderers: Arc<Mutex<Vec<FrameRenderer>>> =
        Arc::new(Mutex::new((0..threads).map(|_| base.fork()).collect()));
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .thread_name(|i| format!("render-{i}"))
        .build()
        .map_err(|e| format!("starting {threads} render threads: {e}"))?;

    let player = Rc::new(RefCell::new(Player::new(movie.clone(), plan.opts.clone())));
    let first_index = plan.all[plan.first].index;
    let first = player.borrow_mut().seek_picture(first_index);
    let played = Rc::new(RefCell::new(0u64));
    let sel = Selection {
        player: player.clone(),
        first,
        last: plan.all[plan.last].index,
        played: played.clone(),
        done: false,
    };
    let blender = opts.smooth.then(|| Blender::new(SmoothOptions::default()));
    let mut sampler = Sampler::new(sel, opts.fps, blender);
    let total = mm_movie::smooth::frame_at(plan.total_ms, opts.fps).max(1) as u64;

    let (tx, rx) = mpsc::channel::<(u64, Result<Done, String>, u64)>();
    let max_in_flight = threads + 2;
    let mut in_flight = 0usize;
    let mut pending: BTreeMap<u64, (Result<Done, String>, u64)> = BTreeMap::new();
    let mut next_write = 0u64;
    let mut seq = 0u64;
    let mut written = 0u64;
    let mut images = 0u64;
    let mut failure: Option<String> = None;

    let mut flush = |pending: &mut BTreeMap<u64, (Result<Done, String>, u64)>,
                     next_write: &mut u64,
                     written: &mut u64,
                     failure: &mut Option<String>| {
        while let Some((r, count)) = pending.remove(next_write) {
            *next_write += 1;
            if failure.is_some() {
                continue;
            }
            match r {
                Ok(d) => match sink.frames(d.image(), count) {
                    Ok(()) => {
                        *written += count;
                        progress(&Progress {
                            frames_done: *written,
                            frames_total: total,
                            elapsed: started.elapsed(),
                        });
                    }
                    Err(e) => *failure = Some(e),
                },
                Err(e) => *failure = Some(e),
            }
        }
    };

    loop {
        if failure.is_none()
            && let Err(e) = crate::proc::check_interrupt()
        {
            failure = Some(e);
        }
        let next: Option<OutFrames> = if failure.is_none() {
            sampler.next()
        } else {
            None
        };
        let Some(out) = next else { break };
        while in_flight >= max_in_flight {
            let Ok((s, r, c)) = rx.recv() else { break };
            in_flight -= 1;
            pending.insert(s, (r, c));
            flush(&mut pending, &mut next_write, &mut written, &mut failure);
        }
        let tx = tx.clone();
        let renderers = renderers.clone();
        let base_settings = settings;
        let movie = movie.clone();
        let count = out.count;
        let shot = out.shot;
        let id = seq;
        images += 1;
        pool.spawn(move || {
            let mut r = renderers
                .lock()
                .ok()
                .and_then(|mut v| v.pop())
                .or_else(|| FrameRenderer::new(movie, base_settings).ok());
            let res = match r.as_mut() {
                Some(r) => {
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_job(shot, r)))
                        .map_err(|_| "a render thread panicked".to_string())
                }
                None => Err("no renderer".to_string()),
            };
            if let Some(r) = r
                && let Ok(mut v) = renderers.lock()
            {
                v.push(r);
            }
            let _ = tx.send((id, res, count));
        });
        seq += 1;
        in_flight += 1;
    }
    drop(tx);
    while in_flight > 0 {
        let Ok((s, r, c)) = rx.recv() else { break };
        in_flight -= 1;
        pending.insert(s, (r, c));
        flush(&mut pending, &mut next_write, &mut written, &mut failure);
    }
    if let Some(e) = failure {
        return Err(e);
    }
    let selected = (plan.last - plan.first + 1) as u64;
    let played = *played.borrow();
    if played != selected {
        return Err(format!(
            "playback diverged: rendered {played} of {selected} selected pictures"
        ));
    }
    let mut render_errors: Vec<String> = Vec::new();
    if let Ok(v) = renderers.lock() {
        for r in v.iter() {
            for e in &r.errors {
                if !render_errors.contains(e) {
                    render_errors.push(e.clone());
                }
            }
        }
    }
    let warnings = player.borrow().warnings().to_vec();
    Ok(FrameStats {
        frames: written,
        images,
        played,
        threads,
        elapsed: started.elapsed(),
        sample: sampler.stats.clone(),
        render_errors,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn threads_fit_the_memory_budget() {
        let s4k = RenderSettings {
            size: Some((3840, 2160)),
            supersample: 2,
            ..RenderSettings::default()
        };
        let n = worker_threads(&s4k, 0);
        assert!(n >= 1);
        let (w, h) = s4k.target_size();
        assert!(n as u64 * w * h * 10 <= MEMORY_BUDGET);
        assert_eq!(worker_threads(&s4k, 3), 3);
    }
}

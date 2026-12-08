//! Video frames at a constant rate: the selection played (posed) on this thread, mapped
//! to output frames by [`mm_movie::smooth::Sampler`] (smooth motion optional), rendered
//! on a pool of threads (rayon), and handed to a [`FrameSink`] in order.
//!
//! Each job renders one run of identical output frames (a held picture, a blended
//! in-between, a transition picture, black). Pictures are rendered once even when a
//! held run and the transitions on either side need them ([`Picture::image`]). At most
//! `threads + 2` jobs are submitted and not yet written ([`Window`]): a slow job holds
//! back new ones rather than letting finished frames pile up behind it, so memory stays
//! bounded. A sink may have the frames encoded on the render threads too
//! ([`FrameSink::encoder`], PNG sequences).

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

/// Encodes a frame on a render thread.
pub type Encode = Arc<dyn Fn(&RgbaImage) -> Res<Vec<u8>> + Send + Sync>;

/// Receives the output frames in order.
pub trait FrameSink {
    /// `img` is the next `count` output frames.
    fn frames(&mut self, img: &RgbaImage, count: u64) -> Res<()>;

    /// An encoder to run on the render threads; then [`encoded`](Self::encoded) gets
    /// the frames instead of [`frames`](Self::frames).
    fn encoder(&self) -> Option<Encode> {
        None
    }

    /// The next `count` output frames, as [`encoder`](Self::encoder) made them.
    fn encoded(&mut self, data: &[u8], count: u64) -> Res<()> {
        let _ = (data, count);
        Err("this sink takes images".into())
    }
}

/// The jobs submitted and not yet written, in order: job `seq` may be submitted only
/// while fewer than `limit` jobs before it are unwritten, so the reorder buffer and the
/// jobs running together never hold more than `limit` results.
#[derive(Debug)]
struct Window<T> {
    limit: u64,
    next_seq: u64,
    next_write: u64,
    pending: BTreeMap<u64, T>,
}

impl<T> Window<T> {
    fn new(limit: usize) -> Self {
        Window {
            limit: limit.max(1) as u64,
            next_seq: 0,
            next_write: 0,
            pending: BTreeMap::new(),
        }
    }
    /// Whether another job may be submitted.
    fn open(&self) -> bool {
        self.next_seq - self.next_write < self.limit
    }
    /// Jobs submitted and not written.
    fn unwritten(&self) -> u64 {
        self.next_seq - self.next_write
    }
    /// Number the next job.
    fn submit(&mut self) -> u64 {
        let s = self.next_seq;
        self.next_seq += 1;
        s
    }
    /// A job finished.
    fn finish(&mut self, seq: u64, r: T) {
        self.pending.insert(seq, r);
    }
    /// The next result in order, if it is in.
    fn pop(&mut self) -> Option<T> {
        let r = self.pending.remove(&self.next_write)?;
        self.next_write += 1;
        Some(r)
    }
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

/// Memory the workers may use together (render targets, frames waiting to be written,
/// camera views and their upscaling) unless a thread count is asked for.
const MEMORY_BUDGET: u64 = 8 << 30;

/// Worker threads for `settings`: `requested`, or with 0 the machine's parallelism, at
/// most as many as fit in [`MEMORY_BUDGET`].
pub fn worker_threads(settings: &RenderSettings, requested: usize) -> usize {
    if requested > 0 {
        return requested.min(256);
    }
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let (fixed, per) = memory_use(settings);
    let fit = (MEMORY_BUDGET.saturating_sub(fixed) / per.max(1)).max(1) as usize;
    cores.clamp(1, 256).min(fit)
}

/// Bytes the export takes whatever the thread count, and per worker thread.
fn memory_use(settings: &RenderSettings) -> (u64, u64) {
    let (tw, th) = settings.target_size();
    let l = settings.layout();
    let out = u64::from(l.width) * u64::from(l.height) * 4;
    let stage = u64::from(l.stage_width) * u64::from(l.stage_height) * 4;
    let (view, upscaling) = FrameRenderer::view_bytes(settings);
    // Per thread: colour + depth (+ indexed colour and coverage) of the target and of
    // the background drawn into one (kept for the next frames, `FrameRenderer`), the
    // resolved stage, the picture and its transition or blend, a view being upscaled
    // (each thread may be making one), and its share of the frames in the reorder
    // window (`threads + 2`).
    let per = tw * th * 10 * 2 + stage + out * 3 + upscaling;
    // The camera views kept, and the window's two extra frames.
    let fixed = view * mm_movie::render::VIEW_CACHE as u64 + out * 2;
    (fixed, per)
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
    Encoded(Vec<u8>),
}

impl Done {
    fn image(&self) -> Option<&RgbaImage> {
        match self {
            Done::Image(i) => Some(i),
            Done::Picture(p) => p.image.get(),
            Done::Encoded(_) => None,
        }
    }
}

/// A job's result: what it made, or why it failed.
type JobResult = (Result<Done, String>, u64);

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

    let (tx, rx) = mpsc::channel::<(u64, JobResult)>();
    let mut win: Window<JobResult> = Window::new(threads + 2);
    let encode = sink.encoder();
    let mut written = 0u64;
    let mut images = 0u64;
    let mut failure: Option<String> = None;

    // Write the results that are next in order.
    let mut flush =
        |win: &mut Window<JobResult>, written: &mut u64, failure: &mut Option<String>| {
            while let Some((r, count)) = win.pop() {
                if failure.is_some() {
                    continue;
                }
                let res = r.and_then(|d| match &d {
                    Done::Encoded(b) => sink.encoded(b, count),
                    _ => match d.image() {
                        Some(img) => sink.frames(img, count),
                        None => Err("a frame was not rendered".into()),
                    },
                });
                match res {
                    Ok(()) => {
                        *written += count;
                        progress(&Progress {
                            frames_done: *written,
                            frames_total: total,
                            elapsed: started.elapsed(),
                        });
                    }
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
        while !win.open() {
            let Ok((s, r)) = rx.recv() else { break };
            win.finish(s, r);
            flush(&mut win, &mut written, &mut failure);
        }
        let tx = tx.clone();
        let renderers = renderers.clone();
        let base_settings = settings;
        let movie = movie.clone();
        let encode = encode.clone();
        let count = out.count;
        let shot = out.shot;
        let id = win.submit();
        images += 1;
        pool.spawn(move || {
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut r = match renderers.lock().ok().and_then(|mut v| v.pop()) {
                    Some(r) => r,
                    None => FrameRenderer::new(movie, base_settings).map_err(|e| e.to_string())?,
                };
                let done = run_job(shot, &mut r);
                if let Ok(mut v) = renderers.lock() {
                    v.push(r);
                }
                match (&encode, done.image()) {
                    (Some(enc), Some(img)) => enc(img).map(Done::Encoded),
                    _ => Ok(done),
                }
            }))
            .unwrap_or_else(|p| {
                let why = p
                    .downcast_ref::<&str>()
                    .map(|s| s.to_string())
                    .or_else(|| p.downcast_ref::<String>().cloned())
                    .unwrap_or_default();
                Err(format!("a render thread panicked: {why}"))
            });
            let _ = tx.send((id, (res, count)));
        });
    }
    drop(tx);
    while win.unwritten() > 0 {
        let Ok((s, r)) = rx.recv() else { break };
        win.finish(s, r);
        flush(&mut win, &mut written, &mut failure);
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

    /// Jobs finishing in the worst order (the oldest last) never leave more than
    /// `limit` results submitted and unwritten, and are written in order.
    #[test]
    fn the_reorder_window_is_bounded() {
        let limit = 5;
        let mut win: Window<u64> = Window::new(limit);
        // Running jobs (seq), and a deterministic schedule: each round finishes the
        // newest running job, except every 7th round, which finishes the oldest.
        let mut running: Vec<u64> = Vec::new();
        let mut written = Vec::new();
        let total = 200u64;
        let mut round = 0u64;
        while written.len() < total as usize {
            while win.open() && win.next_seq < total {
                running.push(win.submit());
            }
            assert!(win.unwritten() <= limit as u64);
            assert!(win.pending.len() + running.len() <= limit);
            round += 1;
            let i = if round.is_multiple_of(7) {
                0
            } else {
                running.len() - 1
            };
            let s = running.remove(i);
            win.finish(s, s * 10);
            while let Some(v) = win.pop() {
                written.push(v);
            }
        }
        assert_eq!(written, (0..total).map(|s| s * 10).collect::<Vec<_>>());
        // The oldest job stuck: nothing more is submitted.
        let mut win: Window<u64> = Window::new(3);
        let a = win.submit();
        let b = win.submit();
        let c = win.submit();
        assert!(!win.open());
        win.finish(c, 0);
        win.finish(b, 0);
        assert!(win.pop().is_none() && !win.open());
        win.finish(a, 0);
        assert_eq!(
            (win.pop(), win.pop(), win.pop()),
            (Some(0), Some(0), Some(0))
        );
        assert!(win.open());
    }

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
        // Upscaled views and their temporaries count too.
        let x = RenderSettings {
            mode: mm_movie::render::Mode::Smooth,
            upscale: mm_movie::render::Upscale::Xbrz,
            ..s4k
        };
        let (fixed, per) = memory_use(&x);
        assert!(per > memory_use(&s4k).1 && fixed > 8 * 3840 * 2160 * 4);
        let n = worker_threads(&x, 0);
        assert!(n == 1 || fixed + n as u64 * per <= MEMORY_BUDGET);
        assert_eq!(worker_threads(&s4k, 3), 3);
    }
}

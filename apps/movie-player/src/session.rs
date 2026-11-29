//! One open movie: the player, the renderer, a precomputed timeline, and the pictures on
//! screen. No GUI types; the app drives it with a movie clock in milliseconds.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};

use mm_image::RgbaImage;
use mm_movie::render::{DrawnTextMeasure, FrameRenderer, RenderSettings, transition_frame};
use mm_movie::{
    FrameState, Movie, Player, PlayerOptions, RichText, ShotKind, SoundType, TextMeasure,
    Transition, Wait,
};

/// How long a "wait for a click" pause lasts if nobody clicks.
pub const CLICK_PAUSE_MS: f64 = 3000.0;
/// How long a started sound stays listed in the status line.
pub const CUE_SHOWN_MS: f64 = 2000.0;

/// One picture of the timeline (index = `FrameState::index`).
#[derive(Debug, Clone, Copy)]
pub struct Pic {
    pub scene: usize,
    pub frame: i32,
    pub kind: ShotKind,
    pub time_ms: f64,
    pub end_ms: f64,
    pub transition: bool,
}

/// A scene as listed in the UI.
#[derive(Debug, Clone)]
pub struct SceneRow {
    pub name: String,
    pub frames: i64,
    /// First picture of the scene in the timeline (`None`: never shown).
    pub first_pic: Option<usize>,
    pub start_ms: f64,
}

/// A sound that started.
#[derive(Debug, Clone)]
pub struct Cue {
    pub start_ms: f64,
    pub label: String,
}

/// What is on screen at a movie time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shown {
    /// The complete picture `index`.
    Picture(u64),
    /// Picture `index` appearing, `step` of 1000.
    Transition(u64, u32),
}

/// Pause kinds worth showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pausing {
    Click,
    Sound,
    Time,
}

pub struct Session {
    pub name: String,
    pub movie: Arc<Movie>,
    player: Player,
    renderer: FrameRenderer,
    pub pics: Vec<Pic>,
    pub scenes: Vec<SceneRow>,
    pub total_ms: f64,
    /// The picture on screen.
    pub cur: FrameState,
    /// The picture before it (needed while `cur` transitions in).
    prev: Option<FrameState>,
    cur_img: Option<RgbaImage>,
    prev_img: Option<RgbaImage>,
    /// Index of the last picture taken from `player`.
    produced: u64,
    pub cues: Vec<Cue>,
    /// Render or playback problems, newest last.
    pub problems: Vec<String>,
}

/// [`DrawnTextMeasure`] with a memo: the player measures a credits box again for every pixel
/// it scrolls (1260 times for Venus31's credits, ~0.4 s uncached), and seeking replays them.
#[derive(Default)]
struct CachedMeasure {
    memo: Mutex<Vec<(i32, RichText, i32)>>,
}

impl TextMeasure for CachedMeasure {
    fn natural_height(&self, text: &RichText, width: i32) -> i32 {
        let Ok(mut memo) = self.memo.lock() else {
            return DrawnTextMeasure.natural_height(text, width);
        };
        if let Some(&(_, _, h)) = memo.iter().find(|(w, t, _)| *w == width && t == text) {
            return h;
        }
        let h = DrawnTextMeasure.natural_height(text, width);
        if memo.len() >= 64 {
            memo.remove(0);
        }
        memo.push((width, text.clone(), h));
        h
    }
}

/// Player options; `measure` is shared by every player of a session.
fn options(measure: &Arc<CachedMeasure>) -> PlayerOptions {
    PlayerOptions {
        click_pause_ms: CLICK_PAUSE_MS,
        measure: measure.clone(),
        pose: true,
    }
}

fn cue_label(c: &mm_movie::SoundCue) -> String {
    let info = &c.sound.info;
    let name = if info.name.trim().is_empty() {
        mm_movie::load::show_tag(&c.sound.tag)
    } else {
        info.name.trim().to_string()
    };
    let ty = match info.sty {
        SoundType::None | SoundType::Other(_) => String::new(),
        t => format!(" [{}]", t.name()),
    };
    format!("{name}{ty}{}", if c.looping { " (loop)" } else { "" })
}

/// Runs `f`, turning a panic into an error message (bad files must never take the app down).
pub fn guarded<T>(what: &str, f: impl FnOnce() -> T) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(f)).map_err(|p| {
        let msg = p
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_else(|| "unknown error".into());
        format!("{what}: internal error: {msg}")
    })
}

impl Session {
    /// Load a movie and precompute its timeline.
    pub fn open(
        lib: &mm_content::Library,
        name: String,
        bytes: Vec<u8>,
        settings: RenderSettings,
    ) -> Result<Session, String> {
        guarded(&name, || {
            Session::open_inner(lib, name.clone(), bytes, settings)
        })?
    }

    fn open_inner(
        lib: &mm_content::Library,
        name: String,
        bytes: Vec<u8>,
        settings: RenderSettings,
    ) -> Result<Session, String> {
        let movie = Arc::new(Movie::load_bytes(lib, bytes).map_err(|e| format!("{name}: {e}"))?);
        let measure = Arc::new(CachedMeasure::default());
        // Timeline: one pose-less pass.
        let mut pics = Vec::new();
        let mut timing = Player::new(
            movie.clone(),
            PlayerOptions {
                pose: false,
                ..options(&measure)
            },
        );
        while let Some(f) = timing.next_frame() {
            pics.push(Pic {
                scene: f.scene,
                frame: f.frame,
                kind: f.kind,
                time_ms: f.time_ms,
                end_ms: f.time_ms + f.duration_ms(),
                transition: f.transition.is_some_and(|t| t.duration_ms > 0.0),
            });
            if pics.len() > 5_000_000 {
                break;
            }
        }
        if pics.is_empty() {
            return Err(format!("{name}: the movie has no pictures"));
        }
        let total_ms = pics.iter().map(|p| p.end_ms).fold(0.0, f64::max);
        let scenes = movie
            .data
            .scenes
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let first_pic = pics.iter().position(|p| p.scene == i);
                SceneRow {
                    name: if s.name.trim().is_empty() {
                        format!("Scene {}", i + 1)
                    } else {
                        s.name.trim().to_string()
                    },
                    frames: s.frame_count(),
                    first_pic,
                    start_ms: first_pic.map_or(0.0, |k| pics[k].time_ms),
                }
            })
            .collect();
        let mut player = Player::new(movie.clone(), options(&measure));
        let cur = player
            .next_frame()
            .ok_or_else(|| format!("{name}: the movie has no pictures"))?;
        let mut s = Session {
            name,
            renderer: FrameRenderer::new(movie.clone(), settings),
            movie,
            player,
            pics,
            scenes,
            total_ms,
            produced: cur.index,
            cur,
            prev: None,
            cur_img: None,
            prev_img: None,
            cues: Vec::new(),
            problems: Vec::new(),
        };
        s.note_sounds();
        Ok(s)
    }

    pub fn title(&self) -> &str {
        let t = self.movie.title().trim();
        if t.is_empty() { &self.name } else { t }
    }

    pub fn set_settings(&mut self, s: RenderSettings) {
        if s != self.renderer.settings() {
            self.renderer.set_settings(s);
            self.cur_img = None;
            self.prev_img = None;
        }
    }

    /// Player warnings so far.
    pub fn warnings(&self) -> usize {
        self.player.warnings().len()
    }

    fn note_sounds(&mut self) {
        for c in &self.cur.sounds_started {
            self.cues.push(Cue {
                start_ms: c.start_ms,
                label: cue_label(c),
            });
        }
        let horizon = self.cur.time_ms - CUE_SHOWN_MS * 4.0;
        self.cues.retain(|c| c.start_ms >= horizon);
    }

    /// Sounds started within the last [`CUE_SHOWN_MS`] at movie time `pos`.
    pub fn active_cues(&self, pos: f64) -> Vec<&str> {
        self.cues
            .iter()
            .filter(|c| c.start_ms <= pos && pos < c.start_ms + CUE_SHOWN_MS)
            .map(|c| c.label.as_str())
            .collect()
    }

    /// The end of the current picture.
    pub fn cur_end(&self) -> f64 {
        self.cur.time_ms + self.cur.duration_ms()
    }

    /// Take pictures from the player until the current one covers movie time `pos`. Returns
    /// whether the picture changed.
    pub fn advance_to(&mut self, pos: f64) -> bool {
        let mut changed = false;
        while !self.cur.last && self.cur_end() <= pos {
            let Some(next) = self.pull() else { break };
            self.prev = Some(std::mem::replace(&mut self.cur, next));
            self.prev_img = self.cur_img.take();
            self.note_sounds();
            changed = true;
        }
        changed
    }

    fn pull(&mut self) -> Option<FrameState> {
        let f = self.player.next_frame()?;
        self.produced = f.index;
        Some(f)
    }

    /// Put picture `k` of the timeline on screen (with its predecessor when it transitions).
    pub fn goto(&mut self, k: usize) {
        let k = k.min(self.pics.len() - 1);
        let with_prev = k > 0 && self.pics[k].transition;
        let first = if with_prev { k - 1 } else { k };
        let Some(f) = self.fetch(first) else {
            self.problems
                .push(format!("could not reach picture {first}"));
            return;
        };
        if with_prev {
            let base_actors = f.actors.clone();
            let base = (f.scene, f.frame);
            match self.pull() {
                Some(mut next) => {
                    if (next.scene, next.frame) == base && next.kind != ShotKind::Frame {
                        next.actors = base_actors;
                    }
                    self.prev = Some(f);
                    self.cur = next;
                }
                None => {
                    self.prev = None;
                    self.cur = f;
                }
            }
        } else {
            self.prev = None;
            self.cur = f;
        }
        self.cur_img = None;
        self.prev_img = None;
        self.cues.clear();
        self.note_sounds();
    }

    /// The state of picture `k`, posed, leaving the player just after it.
    fn fetch(&mut self, k: usize) -> Option<FrameState> {
        let p = self.pics[k];
        // The movie frame this picture belongs to (text and scroll pictures follow it).
        let base = (0..=k)
            .rev()
            .find(|&j| {
                self.pics[j].kind == ShotKind::Frame
                    && (self.pics[j].scene, self.pics[j].frame) == (p.scene, p.frame)
            })
            .or_else(|| {
                (0..=k)
                    .rev()
                    .find(|&j| self.pics[j].kind == ShotKind::Frame)
            });
        let Some(base) = base else {
            // No movie frame before it: replay from the start.
            self.player.rewind();
            loop {
                let f = self.pull()?;
                if f.index as usize >= k {
                    return Some(f);
                }
            }
        };
        if self.produced >= base as u64 {
            self.player.rewind();
        }
        let bp = self.pics[base];
        let mut f = self.player.seek(bp.scene, bp.frame)?;
        self.produced = f.index;
        let actors = f.actors.clone();
        let key = (f.scene, f.frame);
        while (f.index as usize) < k {
            f = self.pull()?;
            if (f.scene, f.frame) == key && f.kind != ShotKind::Frame {
                f.actors = actors.clone();
            }
        }
        Some(f)
    }

    /// The timeline picture at movie time `ms`.
    pub fn pic_at(&self, ms: f64) -> usize {
        self.pics
            .partition_point(|p| p.time_ms <= ms)
            .saturating_sub(1)
    }

    /// The first movie-frame picture of scene `scene` at or after `frame`.
    pub fn pic_of(&self, scene: usize, frame: i32) -> Option<usize> {
        self.pics
            .iter()
            .position(|p| p.kind == ShotKind::Frame && (p.scene, p.frame) >= (scene, frame))
    }

    /// The next movie frame after the current picture.
    pub fn next_frame_pic(&self) -> Option<usize> {
        let at = (self.cur.scene, self.cur.frame);
        let from = self.cur.index as usize + 1;
        (from..self.pics.len()).find(|&j| {
            self.pics[j].kind == ShotKind::Frame && (self.pics[j].scene, self.pics[j].frame) > at
        })
    }

    /// The previous movie frame before the current picture's.
    pub fn prev_frame_pic(&self) -> Option<usize> {
        let at = (self.cur.scene, self.cur.frame);
        (0..(self.cur.index as usize).min(self.pics.len()))
            .rev()
            .find(|&j| {
                self.pics[j].kind == ShotKind::Frame
                    && (self.pics[j].scene, self.pics[j].frame) < at
            })
    }

    /// What is shown at movie time `pos`.
    pub fn shown(&self, pos: f64) -> Shown {
        match self.cur.transition {
            Some(t) if t.duration_ms > 0.0 && pos < self.cur.shown_ms() => {
                let p = ((pos - self.cur.time_ms) / t.duration_ms).clamp(0.0, 1.0);
                Shown::Transition(self.cur.index, (p * 1000.0) as u32)
            }
            _ => Shown::Picture(self.cur.index),
        }
    }

    /// The pause running at `pos`, if any.
    pub fn pausing(&self, pos: f64) -> Option<Pausing> {
        let p = self.cur.pause?;
        let end = self.cur_end();
        if p.duration_ms <= 0.0 || pos < end - p.duration_ms || pos >= end {
            return None;
        }
        Some(match p.wait {
            Wait::UntilClick => Pausing::Click,
            Wait::UntilSound => Pausing::Sound,
            _ => Pausing::Time,
        })
    }

    fn render_state(renderer: &mut FrameRenderer, f: &FrameState) -> Result<RgbaImage, String> {
        guarded("render", || renderer.render(f))
    }

    fn black(&self) -> RgbaImage {
        let (w, h) = self.renderer.size();
        let mut rgba = vec![0; (w * h * 4) as usize];
        for p in rgba.as_chunks_mut::<4>().0 {
            p[3] = 255;
        }
        RgbaImage {
            width: w,
            height: h,
            rgba,
        }
    }

    fn ensure_images(&mut self, need_prev: bool) {
        if self.cur_img.is_none() {
            let img = Self::render_state(&mut self.renderer, &self.cur).unwrap_or_else(|e| {
                self.problems.push(e);
                self.black()
            });
            self.cur_img = Some(img);
        }
        if need_prev && self.prev_img.is_none() {
            let img = match &self.prev {
                Some(p) => Self::render_state(&mut self.renderer, p).unwrap_or_else(|e| {
                    self.problems.push(e);
                    self.black()
                }),
                None => self.black(),
            };
            self.prev_img = Some(img);
        }
        let errors = std::mem::take(&mut self.renderer.errors);
        self.problems.extend(errors);
        if self.problems.len() > 100 {
            self.problems.drain(..self.problems.len() - 100);
        }
    }

    /// The picture to show for `shown` (rendering as needed; the complete picture is cached).
    pub fn image(&mut self, shown: Shown) -> RgbaImage {
        match shown {
            Shown::Picture(_) => {
                self.ensure_images(false);
                self.cur_img.clone().unwrap_or_else(|| self.black())
            }
            Shown::Transition(_, step) => {
                self.ensure_images(true);
                let kind = self.cur.transition.map_or(Transition::Cut, |t| t.kind);
                match (&self.prev_img, &self.cur_img) {
                    (Some(a), Some(b)) => transition_frame(a, b, kind, step as f32 / 1000.0),
                    _ => self.black(),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn movie(name: &str) -> Option<Session> {
        let lib = mm_content::Library::from_env().ok()?;
        let dir = std::env::var_os("MM_MOVIES_DIR")?;
        let bytes = std::fs::read(std::path::Path::new(&dir).join(name)).ok()?;
        Session::open(&lib, name.into(), bytes, RenderSettings::default()).ok()
    }

    #[test]
    fn garbage_is_an_error_not_a_panic() {
        let lib = mm_content::Library::new();
        for bytes in [Vec::new(), b"CHN2".to_vec(), vec![0xff; 4096]] {
            assert!(Session::open(&lib, "x.3mm".into(), bytes, RenderSettings::default()).is_err());
        }
    }

    /// Needs MM_CONTENT_DIR and MM_MOVIES_DIR (McZee's Cut test-movies); skipped otherwise.
    #[test]
    fn seeking_lands_on_the_asked_picture() {
        let Some(mut s) = movie("Venus31.3mm") else {
            return;
        };
        let n = s.pics.len();
        for k in [n / 2, 3, n - 1, n / 3, n / 3 + 1, 0] {
            s.goto(k);
            assert_eq!(s.cur.index as usize, k);
            let p = s.pics[k];
            assert_eq!(
                (s.cur.scene, s.cur.frame, s.cur.kind),
                (p.scene, p.frame, p.kind)
            );
            assert!((s.cur.time_ms - p.time_ms).abs() < 1e-6);
        }
        // Playing on from a seek follows the timeline.
        s.goto(10);
        let t = s.pics[40].time_ms;
        s.advance_to(t);
        assert_eq!(s.cur.index, 40);
        // Frames after a seek are posed like frames played to.
        let k = s.pic_of(4, 29).unwrap();
        s.goto(k);
        assert!(s.cur.actors.iter().any(|a| !a.parts.is_empty()));
    }
}

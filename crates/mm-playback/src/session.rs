//! One open movie: the player, the renderer, a precomputed timeline, and the pictures on
//! screen. No GUI types; the app drives it with a movie clock in milliseconds.

use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use mm_audio::unplayable::Unplayable;
use mm_audio::{Mixer, Timeline, TimelineBuilder};
use mm_image::RgbaImage;
use mm_movie::render::{Dissolver, FrameRenderer, RenderSettings};
use mm_movie::smooth::{Blender, StepBlend};
use mm_movie::{FrameState, Movie, Player, PlayerOptions, ShotKind, SoundType, Transition, Wait};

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
    /// Picture `index` blended `step` of 10000 of the way to the next (smooth motion).
    Blend(u64, u32),
}

/// Which state [`Session::render_new`] renders.
#[derive(Clone, Copy)]
enum Which {
    Cur,
    Prev,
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
    /// The last blended picture [`image`](Self::image) made (its buffer is reused for the
    /// next one).
    scratch: RgbaImage,
    /// An opaque black picture of the output size (made when first needed).
    black: RgbaImage,
    /// Pictures no longer shown, whose buffers the next renders reuse.
    spare: Vec<RgbaImage>,
    /// Counts changes of `cur_img` and `prev_img`.
    img_gen: u64,
    /// The transition shown: its step pictures, made step after step from the last.
    dissolver: Dissolver,
    trans_img: RgbaImage,
    /// `img_gen` when `trans_img` was last made.
    trans_gen: Option<u64>,
    /// Index of the last picture taken from `player`.
    produced: u64,
    /// The picture after `cur`, taken early for smooth motion.
    lookahead: Option<FrameState>,
    /// Blend actors' motion between 3DMM's frames.
    pub smooth_motion: bool,
    /// The step from `cur` to the next picture (`None` inside: held), by `cur.index`.
    step: Option<(u64, Option<Arc<StepBlend>>)>,
    blender: Blender,
    pub cues: Vec<Cue>,
    /// The sounds the movie uses that can't be played.
    pub unplayable: Vec<Unplayable>,
    /// Render or playback problems, newest last. (Not those of [`Self::unplayable`].)
    pub problems: Vec<String>,
    /// The player panicked: playback and seeking are off for this session.
    broken: bool,
    /// Every sound cue of the movie (from the timing pass).
    pub timeline: Arc<Timeline>,
    /// A mixer for the audio output, made while loading (taken by the app).
    pub mixer: Option<Mixer>,
    /// For a v3DMM movie (`.vmm`): its container and the expansions it carries. Its
    /// `prefix` (the bytes before the movie, the carried zips included) is kept while the
    /// movie is open, on purpose: reopening against other content needs the whole file
    /// back (`VmmInfo::wrap` of the movie's bytes), which nothing else keeps.
    pub vmm: Option<mm_movie::vmm::VmmInfo>,
}

/// What the audio output needs from a load: its rate and the SoundFont for MIDI.
#[derive(Clone)]
pub struct AudioSpec {
    pub rate: u32,
    pub font: Option<Arc<mm_audio::soundfont::SoundFont>>,
}

/// Player options (the default text measure lays credits out as 3DMM does).
fn options() -> PlayerOptions {
    PlayerOptions {
        click_pause_ms: CLICK_PAUSE_MS,
        pose: true,
        ..PlayerOptions::default()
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
        audio: Option<AudioSpec>,
    ) -> Result<Session, String> {
        guarded(&name, || {
            Session::open_inner(lib, name.clone(), bytes, settings, audio)
        })?
    }

    fn open_inner(
        lib: &mm_content::Library,
        name: String,
        bytes: Vec<u8>,
        settings: RenderSettings,
        audio: Option<AudioSpec>,
    ) -> Result<Session, String> {
        // A .vmm is loaded with the expansions it carries, for this movie only.
        let opened = mm_movie::vmm::open(lib, bytes).map_err(|e| format!("{name}: {e}"))?;
        opened
            .movie
            .require_products(opened.library(lib))
            .map_err(|e| format!("{name}: {e}"))?;
        let vmm = opened.vmm;
        let movie = Arc::new(opened.movie);
        // Timeline: one pose-less pass, collecting the sound cues on the way.
        let mut pics = Vec::new();
        let mut sounds = TimelineBuilder::default();
        let mut timing = Player::new(
            movie.clone(),
            PlayerOptions {
                pose: false,
                ..options()
            },
        );
        while let Some(f) = timing.next_frame() {
            sounds.add(&f);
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
        let mut player = Player::new(movie.clone(), options());
        let cur = player
            .next_frame()
            .ok_or_else(|| format!("{name}: the movie has no pictures"))?;
        let renderer =
            FrameRenderer::new(movie.clone(), settings).map_err(|e| format!("{name}: {e}"))?;
        // Sounds are decoded here, off the UI thread.
        let timeline = Arc::new(sounds.finish());
        let mixer = audio.map(|a| Mixer::new(timeline.clone(), a.rate, a.font.as_ref()));
        let mut s = Session {
            name,
            renderer,
            movie,
            player,
            pics,
            scenes,
            total_ms,
            produced: cur.index,
            lookahead: None,
            smooth_motion: false,
            step: None,
            blender: Blender::default(),
            cur,
            prev: None,
            cur_img: None,
            prev_img: None,
            scratch: RgbaImage::default(),
            black: RgbaImage::default(),
            spare: Vec::new(),
            img_gen: 0,
            dissolver: Dissolver::default(),
            trans_img: RgbaImage::default(),
            trans_gen: None,
            cues: Vec::new(),
            problems: Vec::new(),
            unplayable: Vec::new(),
            broken: false,
            timeline,
            mixer,
            vmm,
        };
        // What a .vmm lacks (expansions not read, libraries not carried) is told the
        // same way as content the movie lacks.
        if let Some(v) = &s.vmm {
            s.problems
                .extend(v.notes().into_iter().map(|n| format!("v3DMM: {n}")));
        }
        s.unplayable = s.find_unplayable();
        s.note_sounds();
        Ok(s)
    }

    /// By their headers, and those the timeline left out for another reason.
    fn find_unplayable(&self) -> Vec<Unplayable> {
        let mut v = mm_audio::unplayable::in_movie(&self.movie);
        let seen: HashSet<_> = v.iter().map(|(id, _)| *id).collect();
        let others = self.timeline.unplayable.iter();
        v.extend(others.filter(|(id, _)| !seen.contains(id)).cloned());
        v.into_iter().map(|(_, u)| u).collect()
    }

    pub fn title(&self) -> &str {
        let t = self.movie.title().trim();
        if t.is_empty() { &self.name } else { t }
    }

    pub fn set_settings(&mut self, s: RenderSettings) -> Result<(), String> {
        if s != self.renderer.settings() {
            self.renderer.set_settings(s).map_err(|e| e.to_string())?;
            self.drop_images();
            // The kept buffers are of the old size: free them rather than hold them until
            // they are reused (at 4K each picture is 33 MB).
            self.spare.clear();
            self.scratch = RgbaImage::default();
            self.black = RgbaImage::default();
            self.trans_img = RgbaImage::default();
            self.trans_gen = None;
            self.dissolver = Dissolver::default();
        }
        Ok(())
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
    /// Play on to movie time `pos`. A panic in the player (a bad file) is reported in
    /// [`problems`](Self::problems) and stops playback of this session.
    pub fn advance_to(&mut self, pos: f64) -> bool {
        if self.broken {
            return false;
        }
        match guarded("playback", || self.advance_to_inner(pos)) {
            Ok(c) => c,
            Err(e) => self.break_down(e),
        }
    }

    /// Stop using a player that panicked (its state may be inconsistent).
    fn break_down(&mut self, e: String) -> bool {
        self.problems.push(e);
        self.broken = true;
        true
    }

    fn advance_to_inner(&mut self, pos: f64) -> bool {
        let mut changed = false;
        while !self.cur.last && self.cur_end() <= pos {
            let Some(next) = self.pull() else { break };
            self.prev = Some(std::mem::replace(&mut self.cur, next));
            let old = std::mem::replace(&mut self.prev_img, self.cur_img.take());
            self.recycle(old);
            self.img_gen += 1;
            self.note_sounds();
            changed = true;
        }
        changed
    }

    fn pull(&mut self) -> Option<FrameState> {
        if let Some(f) = self.lookahead.take() {
            return Some(f);
        }
        let f = self.player.next_frame()?;
        self.produced = f.index;
        Some(f)
    }

    /// Put picture `k` of the timeline on screen (with its predecessor when it transitions).
    /// Guarded like [`advance_to`](Self::advance_to).
    pub fn goto(&mut self, k: usize) {
        if self.broken {
            return;
        }
        if let Err(e) = guarded("seek", || self.goto_inner(k)) {
            self.break_down(e);
        }
    }

    fn goto_inner(&mut self, k: usize) {
        self.lookahead = None;
        self.step = None;
        self.blender.reset();
        let k = k.min(self.pics.len() - 1);
        let with_prev = k > 0 && self.pics[k].transition;
        let first = if with_prev { k - 1 } else { k };
        let Some(f) = self.fetch(first) else {
            self.problems
                .push(format!("could not reach picture {first}"));
            return;
        };
        if with_prev {
            match self.pull() {
                Some(next) => {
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
        self.drop_images();
        self.cues.clear();
        self.note_sounds();
    }

    /// The state of picture `k`, posed, leaving the player just after it.
    fn fetch(&mut self, k: usize) -> Option<FrameState> {
        let f = self.player.seek_picture(k as u64)?;
        self.produced = f.index;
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

    /// Plan the step from the current picture to the next for smooth motion (taking the
    /// next picture from the player early). Guarded like [`advance_to`](Self::advance_to).
    pub fn prepare_step(&mut self) {
        if !self.smooth_motion || self.broken || self.cur.last {
            return;
        }
        if self
            .step
            .as_ref()
            .is_some_and(|(i, _)| *i == self.cur.index)
        {
            return;
        }
        let r = guarded("smooth motion", || {
            if self.lookahead.is_none() {
                self.lookahead = self.player.next_frame();
                if let Some(f) = &self.lookahead {
                    self.produced = f.index;
                }
            }
            let st = self.lookahead.as_ref().and_then(|n| {
                self.blender
                    .plan(Arc::new(self.cur.clone()), Arc::new(n.clone()))
                    .ok()
                    .map(Arc::new)
            });
            self.step = Some((self.cur.index, st));
        });
        if let Err(e) = r {
            self.break_down(e);
        }
    }

    /// What is shown at movie time `pos`.
    pub fn shown(&self, pos: f64) -> Shown {
        match self.cur.transition {
            Some(t) if t.duration_ms > 0.0 && pos < self.cur.shown_ms() => {
                let p = ((pos - self.cur.time_ms) / t.duration_ms).clamp(0.0, 1.0);
                Shown::Transition(self.cur.index, (p * 1000.0) as u32)
            }
            _ => {
                if self.smooth_motion
                    && let Some((i, Some(_))) = &self.step
                    && *i == self.cur.index
                {
                    let (a, b) = (self.cur.shown_ms(), self.cur_end());
                    if b > a {
                        let u = ((pos - a) / (b - a)).clamp(0.0, 1.0);
                        let step = (u * 10000.0) as u32;
                        if step > 0 && step < 10000 {
                            return Shown::Blend(self.cur.index, step);
                        }
                    }
                }
                Shown::Picture(self.cur.index)
            }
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
            Wait::UntilClick { .. } => Pausing::Click,
            Wait::UntilSound { .. } => Pausing::Sound,
            _ => Pausing::Time,
        })
    }

    /// Renders `f` into `out` (reusing its buffer); a panic leaves `out` black.
    fn render_state(
        renderer: &mut FrameRenderer,
        f: &FrameState,
        out: &mut RgbaImage,
    ) -> Result<(), String> {
        guarded("render", || renderer.render_into(f, out))
    }

    /// Renders `f` into a recycled buffer; problems are noted and give black.
    fn render_new(&mut self, which: Which) -> RgbaImage {
        let f = match which {
            Which::Cur => Some(&self.cur),
            Which::Prev => self.prev.as_ref(),
        };
        let Some(f) = f else {
            return self.black();
        };
        let mut img = self.spare.pop().unwrap_or_default();
        if let Err(e) = Self::render_state(&mut self.renderer, f, &mut img) {
            self.problems.push(e);
            return self.black();
        }
        img
    }

    /// Keeps a picture no longer shown for its buffer.
    fn recycle(&mut self, img: Option<RgbaImage>) {
        if let Some(img) = img
            && self.spare.len() < 2
        {
            self.spare.push(img);
        }
    }

    /// Forgets the rendered pictures (keeping their buffers).
    fn drop_images(&mut self) {
        self.img_gen += 1;
        let (c, p) = (self.cur_img.take(), self.prev_img.take());
        self.recycle(c);
        self.recycle(p);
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

    /// [`black`](Self::black), kept.
    fn black_ref(&mut self) -> &RgbaImage {
        let (w, h) = self.renderer.size();
        if (self.black.width, self.black.height) != (w, h) {
            self.black = self.black();
        }
        &self.black
    }

    fn ensure_images(&mut self, need_prev: bool) {
        if self.cur_img.is_none() {
            self.cur_img = Some(self.render_new(Which::Cur));
            self.img_gen += 1;
        }
        if need_prev && self.prev_img.is_none() {
            self.prev_img = Some(self.render_new(Which::Prev));
            self.img_gen += 1;
        }
        let errors = std::mem::take(&mut self.renderer.errors);
        self.problems.extend(errors);
        if self.problems.len() > 100 {
            self.problems.drain(..self.problems.len() - 100);
        }
    }

    /// The picture to show for `shown` (rendering as needed; the complete picture is cached,
    /// blends and transition steps are made in a buffer that is reused).
    pub fn image(&mut self, shown: Shown) -> &RgbaImage {
        match shown {
            Shown::Picture(_) => {
                self.ensure_images(false);
                if self.cur_img.is_some() {
                    return self.cur_img.as_ref().unwrap_or(&self.black);
                }
                self.black_ref()
            }
            Shown::Blend(_, step) => {
                let Some((_, Some(st))) = self.step.clone() else {
                    return self.image(Shown::Picture(self.cur.index));
                };
                let f = st.at(f64::from(step) / 10000.0);
                if let Err(e) = Self::render_state(&mut self.renderer, &f, &mut self.scratch) {
                    self.problems.push(e);
                    self.scratch = self.black();
                }
                let errors = std::mem::take(&mut self.renderer.errors);
                self.problems.extend(errors);
                &self.scratch
            }
            Shown::Transition(_, step) => {
                self.ensure_images(true);
                let kind = self.cur.transition.map_or(Transition::Cut, |t| t.kind);
                match (&self.prev_img, &self.cur_img) {
                    (Some(a), Some(b)) => {
                        // Step on from the last step only between the same two pictures.
                        if self.trans_gen != Some(self.img_gen) {
                            self.dissolver.reset();
                            self.trans_gen = Some(self.img_gen);
                        }
                        let p = step as f32 / 1000.0;
                        self.dissolver.step(a, b, kind, p, &mut self.trans_img);
                        &self.trans_img
                    }
                    _ => self.black_ref(),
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
        let audio = AudioSpec {
            rate: 44100,
            font: None,
        };
        Session::open(
            &lib,
            name.into(),
            bytes,
            RenderSettings::default(),
            Some(audio),
        )
        .ok()
    }

    #[test]
    fn garbage_is_an_error_not_a_panic() {
        let lib = mm_content::Library::new();
        for bytes in [Vec::new(), b"CHN2".to_vec(), vec![0xff; 4096]] {
            assert!(
                Session::open(&lib, "x.3mm".into(), bytes, RenderSettings::default(), None)
                    .is_err()
            );
        }
    }

    /// A v3DMM movie plays the same as the movie inside it, and the session tells what
    /// its container lacks. Needs MM_CONTENT_DIR and MM_MOVIES_DIR; skipped otherwise.
    #[test]
    fn vmm_movies_play_as_their_movie() {
        let Some(plain) = movie("Hospital.3mm") else {
            return;
        };
        let (Ok(lib), Some(dir)) = (
            mm_content::Library::from_env(),
            std::env::var_os("MM_MOVIES_DIR"),
        ) else {
            return;
        };
        let bytes = std::fs::read(std::path::Path::new(&dir).join("Hospital.3mm")).unwrap();
        let wrapped = mm_movie::vmm::Container::write(
            &[
                (b"3dmm", None),
                (b"Broken", Some(b"not a zip")),
                (b"Library", None),
            ],
            &bytes,
        )
        .unwrap();
        let s = Session::open(
            &lib,
            "h.vmm".into(),
            wrapped,
            RenderSettings::default(),
            None,
        )
        .unwrap();
        assert_eq!(s.pics.len(), plain.pics.len());
        assert_eq!(s.total_ms, plain.total_ms);
        assert_eq!(s.vmm.as_ref().unwrap().external, ["Library"]);
        assert!(
            s.problems.iter().any(|p| p.contains("\"Broken\" not read")),
            "{:?}",
            s.problems
        );
        assert!(s.problems.iter().any(|p| p.contains("Library")));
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

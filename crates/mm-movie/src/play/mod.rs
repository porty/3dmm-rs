//! Deterministic playback: [`Player`] steps through a [`Movie`] exactly as 3DMM's
//! playback loop does (`MVIE::Play`, `MVIE::FCmdRender`, `SCEN::FGotoFrm`,
//! `SCEN::_FPlaySev`, `ACTR::FGotoFrame`), producing one [`FrameState`] per picture
//! 3DMM puts on screen, with exact timing.
//!
//! See `docs/playback.md` for the timing model. In short: a frame is shown every 1/6 s
//! (10 ticks of the 60 Hz clock). Sounds queued while advancing to a frame start when
//! that frame is shown. After showing a frame, a credits text box at its first frame
//! scrolls one pixel every 5 ticks until its text fits, then the frame's pause (if any)
//! runs: until a click, until no non-looping sound is playing, or for a number of ticks.
//! The last frame of a scene is replaced as soon as it has been shown (and paused): the
//! next scene's first frame is put up with the old scene's transition (dissolve and fades
//! take 4 s, a cut is instant, black shows black until the next tick), and its sounds
//! start one tick after the switch or when the transition ends, whichever is later. At
//! the end of the movie, if anything is still playing the sound fades out over 3 s.

pub mod actor;
pub mod sound;
pub mod tracks;

use std::collections::VecDeque;
use std::sync::Arc;

use mm_chunky::ChunkId;
use mm_content::Tag;
use mm_math::Mat34;

use crate::file::{SceneEventKind, SceneSound, SoundType, Transition, Wait};
use crate::load::{Body, LoadedMaterial, Movie};
use crate::text::RichText;
use actor::{ActorPlay, ActorSink, ActorSoundRequest, SetMaterial};
use sound::{Msq, SoundClass, SoundSim, Sqe};
pub use sound::{SoundChannel, SoundCue, SoundStop};

/// Milliseconds per clock tick (`kdtimSecond` = 60).
pub const TICK_MS: f64 = 1000.0 / 60.0;
/// Frame period (`kdtimFrame` = 10 ticks, `kfps` = 6).
pub const FRAME_MS: f64 = TICK_MS * 10.0;
/// Scrolling text: one pixel every `kdtsScrolling` = 5 ticks.
pub const SCROLL_STEP_MS: f64 = TICK_MS * 5.0;
/// Fades and dissolves (`kdtsTrans`).
pub const TRANSITION_MS: f64 = 4000.0;
/// End of movie: music fade steps (`kdtimVlmFade`, a quarter second).
pub const FADE_STEP_MS: f64 = 250.0;

/// Text layout height, needed to know how long a credits box scrolls.
pub trait TextMeasure: Send + Sync {
    /// Height in pixels of `text` laid out `width` pixels wide (`TXTG::GetNaturalSize`).
    fn natural_height(&self, text: &RichText, width: i32) -> i32;
}

/// Kauai's layout ([`crate::layout`]) with GDI's metrics of the Windows fonts 3DMM used:
/// the height 3DMM computes, to the pixel for the font sizes whose hinted widths are known.
#[derive(Debug, Clone, Copy, Default)]
pub struct WindowsMeasure;

impl TextMeasure for WindowsMeasure {
    fn natural_height(&self, text: &RichText, width: i32) -> i32 {
        crate::layout::height(&crate::layout::layout(text, width))
    }
}

/// Text area of a text box: the border is 5 px (`kdzpBorderTbox`) and the text is
/// indented 9 px (`kdxpIndentTxtg`) on both sides.
pub fn text_area(rect: [i32; 4]) -> [i32; 4] {
    let [l, t, r, b] = rect.map(|v| v.clamp(-(1 << 20), 1 << 20));
    [l + 5 + 9, t + 5, r - 5 - 9, b - 5]
}

/// Playback options.
#[derive(Clone)]
pub struct PlayerOptions {
    /// How long a "wait for a click" pause lasts (nobody clicks during export).
    pub click_pause_ms: f64,
    /// Text height for scrolling credits.
    pub measure: Arc<dyn TextMeasure>,
    /// Compute actor poses (turn off to fast-forward or only time a movie).
    pub pose: bool,
}

impl Default for PlayerOptions {
    fn default() -> Self {
        PlayerOptions {
            click_pause_ms: 3000.0,
            measure: Arc::new(WindowsMeasure),
            pose: true,
        }
    }
}

impl std::fmt::Debug for PlayerOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlayerOptions")
            .field("click_pause_ms", &self.click_pause_ms)
            .field("pose", &self.pose)
            .finish()
    }
}

/// The material of a posed part.
#[derive(Debug, Clone)]
pub enum PartMaterial {
    /// No material: BRender's default.
    None,
    /// `template.custom_materials[cmid].parts[index].material`.
    Custom { cmid: u32, index: usize },
    /// A generic material from a costume change.
    Generic(Arc<LoadedMaterial>),
    /// A solid palette ramp (3-D text's default).
    Solid { base: u8, range: u8 },
}

/// A posed body part.
#[derive(Debug, Clone)]
pub struct FramePart {
    /// Body part index.
    pub part: usize,
    /// Body part set.
    pub set: usize,
    /// The model (look it up with [`Body::model`]).
    pub model: ChunkId,
    /// Model-to-world matrix.
    pub world: Mat34,
    /// The part's matrix relative to its parent part (or to [`ActorFrame::root`] for a
    /// top-level part): `world = local · parent world`.
    pub local: Mat34,
    /// The material, after BRender's inheritance from parent parts.
    pub material: PartMaterial,
}

/// An actor on stage.
#[derive(Debug, Clone)]
pub struct ActorFrame {
    pub arid: i32,
    /// Index in [`crate::SceneFile::actors`].
    pub index: usize,
    pub body: Arc<Body>,
    /// Current action (anid) and cel (not wrapped).
    pub action: i32,
    pub cel: i32,
    pub frozen: bool,
    /// The body's root matrix (orientation, scale and position).
    pub root: Mat34,
    /// How far the actor tried to move along its route to reach this frame (the cel's
    /// step or the forced `Step`, times its size; world units). Smooth motion takes a
    /// larger jump of the root as a teleport.
    pub step: f32,
    /// Posed parts with models, in BRender's drawing order
    /// ([`mm_model::Body::draw_order`]; empty when posing is off or failed).
    pub parts: Vec<FramePart>,
    /// When the actor was last shown in this scene (a scene-wide counter). `BODY::Show`
    /// adds the body at the head of the world's children (`BrActorAdd`), so BRender draws
    /// actors from the most recently shown to the earliest; on depth ties the later one
    /// drawn wins.
    pub shown: u64,
}

/// A visible text box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextBoxFrame {
    /// Index in [`crate::SceneFile::text_boxes`].
    pub index: usize,
    /// `(left, top, right, bottom)`.
    pub rect: [i32; 4],
    pub story: bool,
    /// Pixels the text has scrolled up.
    pub scroll: i32,
}

/// How the picture appears.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TransitionIn {
    pub kind: Transition,
    /// From the previous picture to this one (black: the screen is black this long).
    pub duration_ms: f64,
}

/// A pause after this picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PauseInfo {
    pub wait: Wait,
    pub duration_ms: f64,
}

/// What a [`FrameState`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShotKind {
    /// A movie frame.
    Frame,
    /// Text boxes changed to the current frame (one frame command after the 3-D picture).
    Text,
    /// A credits text box scrolled one more pixel (same frame).
    Scroll { step: u32 },
}

/// The end-of-movie volume fade.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FadeOut {
    pub start_ms: f64,
    pub duration_ms: f64,
}

/// One picture 3DMM shows, and everything needed to draw and hear it.
#[derive(Debug, Clone)]
pub struct FrameState {
    /// Sequence number.
    pub index: u64,
    pub kind: ShotKind,
    /// Scene index.
    pub scene: usize,
    /// Scene frame number (`nfrm`, from the scene's `first_frame`).
    pub frame: i32,
    /// When the picture starts to appear (the transition begins).
    pub time_ms: f64,
    pub transition: Option<TransitionIn>,
    /// How long the complete picture stays up.
    pub hold_ms: f64,
    pub background: Option<Tag>,
    /// Camera view index.
    pub camera: i32,
    pub actors: Vec<ActorFrame>,
    /// Whether the actors' parts were posed ([`PlayerOptions::pose`]).
    pub posed: bool,
    pub text_boxes: Vec<TextBoxFrame>,
    /// Sounds started at or after `time_ms` by this picture.
    pub sounds_started: Vec<SoundCue>,
    pub sounds_stopped: Vec<SoundStop>,
    pub pause: Option<PauseInfo>,
    /// Set on the last picture if the music fades out.
    pub fade_out: Option<FadeOut>,
    /// The last picture of the movie.
    pub last: bool,
}

impl FrameState {
    /// Transition plus hold.
    pub fn duration_ms(&self) -> f64 {
        self.transition.map_or(0.0, |t| t.duration_ms) + self.hold_ms
    }
    /// When the complete picture is up.
    pub fn shown_ms(&self) -> f64 {
        self.time_ms + self.transition.map_or(0.0, |t| t.duration_ms)
    }
}

/// Scene playback state (`SCEN`).
#[derive(Debug, Clone)]
struct ScenePlay {
    index: usize,
    nfrm_cur: i32,
    isev_frm_lim: usize,
    camera: i32,
    actors: Vec<ActorPlay>,
    /// Counts actors being shown (`BODY::Show`), for [`ActorFrame::shown`].
    show_clock: u64,
    /// Text box indices in add order, their GOB state (visible, scroll).
    tboxes: Vec<(usize, bool, i32)>,
    bkgd_sound: Option<(SceneSound, i32)>,
}

/// Sounds and warnings produced while advancing.
struct Ctx<'a> {
    movie: &'a Movie,
    scene: usize,
    msq: &'a mut Msq,
    warnings: &'a mut Vec<String>,
    wit: &'a mut Wait,
}

impl Ctx<'_> {
    fn warn_once(&mut self, msg: String) {
        if !self.warnings.contains(&msg) && self.warnings.len() < 1000 {
            self.warnings.push(msg);
        }
    }

    /// `SSE::PlayAllSounds`.
    fn play_scene_sound(&mut self, s: &SceneSound, offset_ms: f64) {
        for (i, (chid, tag)) in s.sounds.iter().enumerate() {
            let Some(snd) = self.movie.sound(self.scene, *chid, tag).cloned() else {
                self.warn_once(format!(
                    "scene {}: sound {} unavailable",
                    self.scene,
                    crate::load::show_tag(tag)
                ));
                // A user sound the scene has no MSND for is skipped (FResolveSndTag
                // fails); a sound that cannot be fetched ends PlayAllSounds.
                if tag.sid == mm_content::SID_USE_CRF
                    && !self.movie.data.scenes[self.scene].sounds.contains_key(chid)
                {
                    continue;
                }
                return;
            };
            self.msq.enqueue(
                Sqe {
                    sound: snd,
                    object: 0,
                    looping: s.looping,
                    queue: i != 0,
                    volume: s.volume,
                    actor: false,
                    offset_ms: if i == 0 { offset_ms } else { 0.0 },
                },
                false,
            );
        }
    }
}

impl ActorSink for Ctx<'_> {
    fn sound(&mut self, arid: i32, req: ActorSoundRequest) {
        let s = req.sound;
        let Some(snd) = self.movie.sound(self.scene, s.chid, &s.tag).cloned() else {
            self.warn_once(format!(
                "scene {}: actor {arid} sound {} unavailable",
                self.scene,
                crate::load::show_tag(&s.tag)
            ));
            return;
        };
        self.msq.enqueue(
            Sqe {
                sound: snd,
                object: arid,
                looping: s.looping,
                queue: s.queue,
                volume: s.volume,
                actor: true,
                offset_ms: 0.0,
            },
            req.low_priority,
        );
    }

    fn material(&self, tag: &Tag) -> Option<Arc<LoadedMaterial>> {
        self.movie.material(tag).cloned()
    }

    fn warn(&mut self, msg: String) {
        self.warn_once(msg);
    }
}

/// Which event effects are suppressed (`fscen*` bits set = disabled).
#[derive(Debug, Clone, Copy)]
struct Disabled {
    sounds: bool,
    pauses: bool,
    cams: bool,
}

impl ScenePlay {
    /// `SCEN::PscenRead` + `FPlayStartEvents`.
    fn load(movie: &Movie, index: usize, ctx: &mut Ctx<'_>) -> ScenePlay {
        let sf = &movie.data.scenes[index];
        let mut s = ScenePlay {
            index,
            nfrm_cur: sf.first_frame.wrapping_sub(1),
            isev_frm_lim: 0,
            camera: 0,
            actors: Vec::new(),
            show_clock: 0,
            tboxes: Vec::new(),
            bkgd_sound: None,
        };
        for ev in &sf.start_events {
            match &ev.kind {
                SceneEventKind::AddActor { actor: Some(a), .. } => {
                    let Some(Some(body)) = movie.scenes[index].bodies.get(*a) else {
                        continue;
                    };
                    let mut ap = ActorPlay::new(body.clone(), *a, &sf.actors[*a]);
                    ap.goto_frame(s.nfrm_cur, ctx);
                    if ap.shows > 0 {
                        s.show_clock += 1;
                        ap.shown_seq = s.show_clock;
                    }
                    s.actors.push(ap);
                }
                SceneEventKind::AddTextBox {
                    text_box: Some(t), ..
                } => {
                    let visible = sf.text_boxes[*t].visible_at(s.nfrm_cur);
                    s.tboxes.push((*t, visible, 0));
                }
                SceneEventKind::Background(_) => s.camera = 0,
                SceneEventKind::Camera(c) => s.camera = *c,
                _ => {}
            }
        }
        s
    }

    /// `SCEN::_FPlaySev`.
    fn play_sev(&mut self, kind: &SceneEventKind, frame: i32, dis: Disabled, ctx: &mut Ctx<'_>) {
        match kind {
            SceneEventKind::Sound(s) => {
                if s.sty == SoundType::Music {
                    self.bkgd_sound = Some((s.clone(), frame));
                }
                if !dis.sounds {
                    ctx.play_scene_sound(s, 0.0);
                }
            }
            SceneEventKind::Camera(c) if !dis.cams => self.camera = *c,
            SceneEventKind::Pause(w) if !dis.pauses => *ctx.wit = *w,
            _ => {}
        }
    }

    /// `SCEN::FGotoFrm` forward, with `_grfscen` = `dis`.
    fn goto(&mut self, movie: &Movie, nfrm: i32, dis: Disabled, ctx: &mut Ctx<'_>) {
        if nfrm > self.nfrm_cur {
            self.nfrm_cur = nfrm;
            let evs = &movie.data.scenes[self.index].frame_events;
            while self.isev_frm_lim < evs.len() {
                let ev = &evs[self.isev_frm_lim];
                if ev.frame > nfrm {
                    break;
                }
                let d = if ev.frame == nfrm {
                    dis
                } else {
                    Disabled {
                        sounds: true,
                        pauses: true,
                        ..dis
                    }
                };
                self.play_sev(&ev.kind, ev.frame, d, ctx);
                self.isev_frm_lim += 1;
            }
        }
        for a in &mut self.actors {
            let shows = a.shows;
            a.goto_frame(nfrm, ctx);
            if a.shows != shows {
                self.show_clock += 1;
                a.shown_seq = self.show_clock;
            }
        }
    }

    /// `SCEN::FReplayFrm(fscenPauses | fscenSounds | fscenActrs)`: replay this frame's
    /// sounds and pauses (not camera changes).
    fn replay(&mut self, movie: &Movie, ctx: &mut Ctx<'_>) {
        let evs = &movie.data.scenes[self.index].frame_events;
        let dis = Disabled {
            sounds: false,
            pauses: false,
            cams: true,
        };
        for isev in (0..self.isev_frm_lim).rev() {
            let ev = &evs[isev];
            if ev.frame < self.nfrm_cur {
                break;
            }
            self.play_sev(&ev.kind, ev.frame, dis, ctx);
        }
        for a in &mut self.actors {
            a.replay_frame(ctx);
        }
    }

    /// `SCEN::PlayBkgdSnd`.
    fn play_bkgd_sound(&self, ctx: &mut Ctx<'_>) {
        if let Some((s, nfrm)) = &self.bkgd_sound {
            let dfrm = (self.nfrm_cur - nfrm).max(0);
            ctx.play_scene_sound(s, f64::from(dfrm) * 1000.0 / 6.0);
        }
    }

    /// `_FForceTboxesToFrm`: visibility; a box that (re)appears starts unscrolled.
    fn update_tboxes(&mut self, movie: &Movie) {
        let sf = &movie.data.scenes[self.index];
        for (t, vis, scroll) in &mut self.tboxes {
            let v = sf.text_boxes[*t].visible_at(self.nfrm_cur);
            if v && !*vis {
                *scroll = 0;
            }
            *vis = v;
        }
    }
}

/// Plays a movie, one picture at a time.
pub struct Player {
    movie: Arc<Movie>,
    opts: PlayerOptions,
    scene: Option<ScenePlay>,
    msq: Msq,
    sim: SoundSim,
    wit: Wait,
    pending: VecDeque<FrameState>,
    /// The picture on screen (its hold is not known yet).
    current: Option<FrameState>,
    /// While seeking: pose from this (scene, frame) on.
    pose_from: Option<(usize, i32)>,
    /// While seeking: pose from this picture index on.
    pose_from_index: Option<u64>,
    /// When the next frame command runs (sounds start, pauses begin).
    next_cmd: f64,
    index: u64,
    done: bool,
    started: bool,
    warnings: Vec<String>,
    /// Natural heights of credits boxes by (scene, text box, width).
    heights: std::collections::HashMap<(usize, usize, i32), i32>,
}

impl std::fmt::Debug for Player {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Player")
            .field("movie", &self.movie.title())
            .field("next_cmd_ms", &self.next_cmd)
            .field("done", &self.done)
            .finish()
    }
}

impl Player {
    /// A player at the start of the movie.
    pub fn new(movie: Arc<Movie>, opts: PlayerOptions) -> Player {
        Player {
            movie,
            opts,
            scene: None,
            msq: Msq::default(),
            sim: SoundSim::default(),
            wit: Wait::None,
            pending: VecDeque::new(),
            current: None,
            pose_from: None,
            pose_from_index: None,
            // MVIE::Play starts the clock and sets an alarm of 0, which CLOK makes one
            // tick: the first frame command runs 1/60 s after the first picture.
            next_cmd: TICK_MS,
            index: 0,
            done: false,
            started: false,
            warnings: Vec::new(),
            heights: std::collections::HashMap::new(),
        }
    }

    /// The movie.
    pub fn movie(&self) -> &Arc<Movie> {
        &self.movie
    }

    /// Problems met while playing (missing actions, sounds, materials).
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// Whether the movie has ended.
    pub fn is_done(&self) -> bool {
        self.done && self.pending.is_empty()
    }

    /// Set whether actor poses are computed.
    pub fn set_pose(&mut self, pose: bool) {
        self.opts.pose = pose;
    }

    /// `MVIE::FSwitchScen` + the replay `FCmdRender`/`Play` do after it.
    fn switch_scene(&mut self, index: usize) -> bool {
        let movie = self.movie.clone();
        if index >= movie.data.scenes.len() {
            return false;
        }
        let started = self.started;
        let mut ctx = Ctx {
            movie: &movie,
            scene: index,
            msq: &mut self.msq,
            warnings: &mut self.warnings,
            wit: &mut self.wit,
        };
        let mut s = ScenePlay::load(&movie, index, &mut ctx);
        let first = movie.data.scenes[index].first_frame;
        // FSwitchScen: FGotoFrm(first) with pauses disabled (the scene default).
        s.goto(
            &movie,
            first,
            Disabled {
                sounds: false,
                pauses: true,
                cams: false,
            },
            &mut ctx,
        );
        if !started {
            // MVIE::Play: StopAll + FlushMsq before replaying the first frame.
            ctx.msq.flush();
        }
        s.replay(&movie, &mut ctx);
        s.play_bkgd_sound(&mut ctx);
        s.update_tboxes(&movie);
        self.scene = Some(s);
        true
    }
}

/// The posed parts of an actor's body, with BRender's model and material inheritance.
fn pose_actor(a: &mut ActorPlay, warnings: &mut Vec<String>) -> Vec<FramePart> {
    let mut warn = |msg: String| {
        if !warnings.contains(&msg) && warnings.len() < 1000 {
            warnings.push(msg);
        }
    };
    let body = a.body.clone();
    let t = &body.template;
    if let Some(e) = &a.cel_error {
        warn(format!("actor {} ({}): {e}", a.arid, t.name));
        return Vec::new();
    }
    let Some(b) = a.state.as_mut() else {
        warn(format!(
            "actor {} ({}): unusable body part tree",
            a.arid, t.name
        ));
        return Vec::new();
    };
    b.locate(a.root);
    let parts = match b.parts_in_draw_order(t) {
        Ok(p) => p,
        Err(e) => {
            warn(format!("actor {} ({}): {e}", a.arid, t.name));
            return Vec::new();
        }
    };
    parts
        .map(|p| FramePart {
            part: p.part,
            set: p.part_set,
            model: p.model_chunk,
            world: p.world,
            local: p.local,
            material: match p.material {
                mm_model::body::PartMaterial::None => PartMaterial::None,
                mm_model::body::PartMaterial::Custom { cmid, index, .. } => {
                    PartMaterial::Custom { cmid, index }
                }
                mm_model::body::PartMaterial::Generic(SetMaterial::Generic(g)) => {
                    PartMaterial::Generic(g.clone())
                }
                mm_model::body::PartMaterial::Generic(&SetMaterial::Solid { base, range }) => {
                    PartMaterial::Solid { base, range }
                }
            },
        })
        .collect()
}

fn actor_frames(s: &mut ScenePlay, pose: bool, warnings: &mut Vec<String>) -> Vec<ActorFrame> {
    s.actors
        .iter_mut()
        .filter(|a| a.on_stage)
        .map(|a| ActorFrame {
            arid: a.arid,
            index: a.index,
            body: a.body.clone(),
            action: a.anid_cur,
            cel: a.celn_cur,
            frozen: a.frozen,
            root: a.root,
            step: crate::fixed::to_f32(a.last_dwr).abs(),
            parts: if pose {
                pose_actor(a, warnings)
            } else {
                Vec::new()
            },
            shown: a.shown_seq,
        })
        .collect()
}

impl Player {
    fn snapshot(
        &mut self,
        kind: ShotKind,
        time_ms: f64,
        transition: Option<TransitionIn>,
    ) -> FrameState {
        let movie = self.movie.clone();
        let mut posed = false;
        let (opts_pose, pose_from, pose_from_index, index) = (
            self.opts.pose,
            self.pose_from,
            self.pose_from_index,
            self.index,
        );
        let (scene, frame, camera, actors, text_boxes, background) = match self.scene.as_mut() {
            Some(s) => {
                let sf = &movie.data.scenes[s.index];
                let pose = opts_pose
                    || pose_from.is_some_and(|p| (s.index, s.nfrm_cur) >= p)
                    || pose_from_index.is_some_and(|k| index >= k);
                posed = pose;
                let actors = actor_frames(s, pose, &mut self.warnings);
                let text_boxes = s
                    .tboxes
                    .iter()
                    .filter(|(_, vis, _)| *vis)
                    .map(|&(t, _, scroll)| TextBoxFrame {
                        index: t,
                        rect: sf.text_boxes[t].rect,
                        story: sf.text_boxes[t].story,
                        scroll,
                    })
                    .collect();
                (
                    s.index,
                    s.nfrm_cur,
                    s.camera,
                    actors,
                    text_boxes,
                    sf.background(),
                )
            }
            None => (0, 0, 0, Vec::new(), Vec::new(), None),
        };
        // A camera the background has no CAM child for (BKGD::FSetCamera fails).
        if self.scene.is_some()
            && let Some(b) = movie.scenes.get(scene).and_then(|l| l.background.as_ref())
            && usize::try_from(camera).map_or(true, |c| c >= b.background.cameras.len())
        {
            let msg = format!(
                "scene {scene}: background {} has no camera {camera} ({} views)",
                b.background.name,
                b.background.cameras.len()
            );
            if !self.warnings.contains(&msg) && self.warnings.len() < 1000 {
                self.warnings.push(msg);
            }
        }
        let st = FrameState {
            index: self.index,
            kind,
            scene,
            frame,
            time_ms,
            transition,
            hold_ms: 0.0,
            background,
            camera,
            actors,
            posed,
            text_boxes,
            sounds_started: std::mem::take(&mut self.sim.started),
            sounds_stopped: std::mem::take(&mut self.sim.stopped),
            pause: None,
            fade_out: None,
            last: false,
        };
        self.index += 1;
        st
    }

    /// Finish the picture on screen at `end` and queue it.
    fn finish_shot(&mut self, end: f64) {
        if let Some(mut c) = self.current.take() {
            c.hold_ms = (end - c.shown_ms()).max(0.0);
            self.pending.push_back(c);
        }
    }

    /// Start a new picture at `time` (finishing the previous one).
    fn new_shot(&mut self, kind: ShotKind, time: f64, transition: Option<TransitionIn>) {
        self.finish_shot(time);
        let s = self.snapshot(kind, time, transition);
        self.current = Some(s);
    }

    fn drain_sound_events(&mut self) {
        if let Some(c) = self.current.as_mut() {
            c.sounds_started.append(&mut self.sim.started);
            c.sounds_stopped.append(&mut self.sim.stopped);
        }
    }

    /// One frame command (`MVIE::FCmdRender` when not pausing) and the advance it ends
    /// with. The advanced frame goes on screen at once (`APPB::TopOfLoop` flushes the
    /// marked views before the next command); its text boxes and sounds wait for the
    /// next frame command.
    fn run_frame(&mut self) {
        let movie = self.movie.clone();
        if !self.started {
            if movie.data.scenes.is_empty() || !self.switch_scene(0) {
                self.done = true;
                return;
            }
            self.started = true;
            self.new_shot(ShotKind::Frame, 0.0, None);
        }
        let Some(scene_index) = self.scene.as_ref().map(|s| s.index) else {
            self.done = true;
            return;
        };
        let cmd = self.next_cmd;
        // Text boxes go to this frame; a change is a new picture.
        let changed = match self.scene.as_mut() {
            Some(s) => {
                let before = s.tboxes.clone();
                s.update_tboxes(&movie);
                before != s.tboxes
            }
            None => false,
        };
        if changed {
            self.new_shot(ShotKind::Text, cmd, None);
        }
        // Sounds queued while advancing to this frame start now.
        self.msq.play(cmd, &mut self.sim);
        self.drain_sound_events();
        let mut t = cmd;

        // Credits scrolling (TBOX::FNeedToScroll: a non-story box at its first frame).
        let mut step = 0u32;
        while let Some(s) = self.scene.as_mut() {
            let sf = &movie.data.scenes[s.index];
            let mut any = false;
            for (ti, vis, scroll) in &mut s.tboxes {
                let tb = &sf.text_boxes[*ti];
                if !*vis || tb.story || s.nfrm_cur != tb.first_frame {
                    continue;
                }
                let [l, top, r, b] = text_area(tb.rect);
                // Measured once per box: the scroll loop asks for every pixel.
                let measure = &self.opts.measure;
                let natural = *self
                    .heights
                    .entry((s.index, *ti, r - l))
                    .or_insert_with(|| measure.natural_height(&tb.text, r - l));
                if natural > (b - top) + *scroll {
                    *scroll += 1;
                    any = true;
                }
            }
            if !any || step > 20_000 {
                break;
            }
            // Each pixel is one 5-tick alarm later.
            t += SCROLL_STEP_MS;
            step += 1;
            self.new_shot(ShotKind::Scroll { step }, t, None);
        }
        if step > 0 {
            // The alarm that finds nothing left to scroll.
            t += SCROLL_STEP_MS;
        }

        // Pause.
        let pause_start = t;
        let wait = self.wit;
        match self.wit {
            Wait::UntilClick { .. } => t += self.opts.click_pause_ms,
            Wait::UntilSound { .. } => {
                // MSQ::FPlaying is polled by a 1-tick alarm (FSetAlarm(0) waits at least
                // one tick): the pause ends at the first tick the sounds are over.
                if let Some(end) = self.sim.non_loop_end(t)
                    && end > t
                {
                    t += ((end - t) / TICK_MS - 1e-9).ceil().max(1.0) * TICK_MS;
                }
            }
            // CLOK::FSetAlarm waits at least one tick.
            Wait::ForTime(ticks) => t += f64::from(ticks.max(1)) * TICK_MS,
            Wait::None | Wait::Other { .. } => {}
        }
        self.wit = Wait::None;
        if !matches!(wait, Wait::None)
            && let Some(c) = self.current.as_mut()
        {
            c.pause = Some(PauseInfo {
                wait,
                duration_ms: t - pause_start,
            });
        }

        // Advance.
        let next_cmd = t + FRAME_MS;
        let nfrm = self.scene.as_ref().map(|s| s.nfrm_cur).unwrap_or(0);
        let last_frame = movie.data.scenes[scene_index].last_frame;
        if nfrm >= last_frame {
            if scene_index + 1 >= movie.data.scenes.len() {
                // End of the movie: one more frame period, then the music fades out
                // if anything is still playing.
                let mut end = next_cmd;
                let mut fade = None;
                // FCmdRender checks FPlayingAll as it advances, before the last frame
                // period.
                if self.sim.any_playing(t) {
                    let mut vlm: i64 = 0x10000;
                    let d = vlm / 12;
                    let mut steps = 0;
                    while vlm > 0 {
                        vlm -= d;
                        steps += 1;
                    }
                    let dur = f64::from(steps - 1) * FADE_STEP_MS;
                    fade = Some(FadeOut {
                        start_ms: next_cmd,
                        duration_ms: dur,
                    });
                    end = next_cmd + dur;
                }
                self.sim.stop_all(end);
                self.drain_sound_events();
                if let Some(c) = self.current.as_mut() {
                    c.fade_out = fade;
                    c.last = true;
                }
                self.finish_shot(end);
                self.done = true;
                return;
            }
            let trans = movie.data.scenes[scene_index].transition;
            // FSwitchScen stops looping waves.
            self.sim.stop_class(t, SoundClass::LoopWave);
            self.switch_scene(scene_index + 1);
            let dur = match trans {
                Transition::Dissolve | Transition::FadeToBlack | Transition::FadeToWhite => {
                    TRANSITION_MS
                }
                Transition::Black => FRAME_MS,
                _ => 0.0,
            };
            let kind = if matches!(trans, Transition::None | Transition::Other(_)) {
                Transition::Cut
            } else {
                trans
            };
            self.new_shot(
                ShotKind::Frame,
                t,
                Some(TransitionIn {
                    kind,
                    duration_ms: dur,
                }),
            );
            self.drain_sound_events();
            self.next_cmd = next_cmd.max(t + dur);
        } else {
            let mut ctx = Ctx {
                movie: &movie,
                scene: scene_index,
                msq: &mut self.msq,
                warnings: &mut self.warnings,
                wit: &mut self.wit,
            };
            if let Some(s) = self.scene.as_mut() {
                s.goto(
                    &movie,
                    nfrm + 1,
                    Disabled {
                        sounds: false,
                        pauses: false,
                        cams: false,
                    },
                    &mut ctx,
                );
            }
            self.new_shot(ShotKind::Frame, t, None);
            self.next_cmd = next_cmd;
        }
    }

    /// The next picture, or `None` at the end of the movie.
    pub fn next_frame(&mut self) -> Option<FrameState> {
        while self.pending.is_empty() && !self.done {
            self.run_frame();
        }
        self.pending.pop_front()
    }

    /// Restart from the beginning.
    pub fn rewind(&mut self) {
        let heights = std::mem::take(&mut self.heights);
        *self = Player::new(self.movie.clone(), self.opts.clone());
        self.heights = heights;
    }

    /// The pictures made but not returned yet, in order.
    fn queued(&self) -> impl Iterator<Item = &FrameState> {
        self.pending.iter().chain(self.current.iter())
    }

    /// Play (without posing) until the next picture is of scene `scene` at or after
    /// `frame`, and return it (posed if [`PlayerOptions::pose`]). Pictures after it are
    /// posed too. Rewinds only when that picture was returned already or was made
    /// unposed. `None` if the movie ends first.
    pub fn seek(&mut self, scene: usize, frame: i32) -> Option<FrameState> {
        let target = (scene, frame);
        let pose = self.opts.pose;
        let past = match self.queued().next() {
            None => true,
            Some(n) => {
                let at = (n.scene, n.frame);
                at > target
                    || (at == target && n.kind != ShotKind::Frame)
                    || (pose
                        && self
                            .queued()
                            .any(|f| (f.scene, f.frame) >= target && !f.posed))
            }
        };
        if self.started && past {
            self.rewind();
        }
        self.opts.pose = false;
        self.pose_from = pose.then_some(target);
        let found = loop {
            match self.next_frame() {
                Some(f) if (f.scene, f.frame) >= target && f.kind == ShotKind::Frame => {
                    break Some(f);
                }
                Some(_) => continue,
                None => break None,
            }
        };
        self.opts.pose = pose;
        self.pose_from = None;
        found
    }

    /// Play (without posing) up to picture `k` (its [`FrameState::index`]) and return it,
    /// posed if [`PlayerOptions::pose`] — whatever its kind: text and scroll pictures
    /// carry the poses of their frame. Pictures after it are posed too. Rewinds only
    /// when picture `k` was returned already or was made unposed. `None` if the movie
    /// has fewer pictures.
    pub fn seek_picture(&mut self, k: u64) -> Option<FrameState> {
        let pose = self.opts.pose;
        let past = match self.queued().next() {
            None => true,
            Some(n) => n.index > k || (pose && self.queued().any(|f| f.index >= k && !f.posed)),
        };
        if self.started && past {
            self.rewind();
        }
        self.opts.pose = false;
        self.pose_from_index = pose.then_some(k);
        let found = loop {
            match self.next_frame() {
                Some(f) if f.index >= k => break Some(f),
                Some(_) => continue,
                None => break None,
            }
        };
        self.opts.pose = pose;
        self.pose_from_index = None;
        found.filter(|f| f.index == k)
    }
}

impl Iterator for Player {
    type Item = FrameState;
    fn next(&mut self) -> Option<FrameState> {
        self.next_frame()
    }
}

/// Summary of a whole playback, for reports and tests.
#[derive(Debug, Clone, Default)]
pub struct Timeline {
    /// Per scene: pictures shown, distinct frames shown, total duration (ms).
    pub scenes: Vec<SceneTiming>,
    /// Total duration (ms).
    pub duration_ms: f64,
    /// Number of pictures.
    pub pictures: u64,
    /// Sound cues.
    pub sounds: usize,
    pub warnings: Vec<String>,
}

/// Timing of one scene.
#[derive(Debug, Clone, Copy, Default)]
pub struct SceneTiming {
    pub start_ms: f64,
    pub duration_ms: f64,
    /// Movie frames shown.
    pub frames: u64,
    /// Including scroll steps.
    pub pictures: u64,
    pub pauses: u32,
}

/// Play a whole movie without posing and summarise its timing.
pub fn timeline(movie: Arc<Movie>, mut opts: PlayerOptions) -> Timeline {
    opts.pose = false;
    let n = movie.data.scenes.len();
    let mut p = Player::new(movie, opts);
    let mut t = Timeline {
        scenes: vec![SceneTiming::default(); n],
        ..Timeline::default()
    };
    let mut seen = vec![false; n];
    while let Some(f) = p.next_frame() {
        t.pictures += 1;
        t.sounds += f.sounds_started.len();
        if let Some(s) = t.scenes.get_mut(f.scene) {
            if !seen[f.scene] {
                seen[f.scene] = true;
                s.start_ms = f.time_ms;
            }
            s.duration_ms += f.duration_ms();
            s.pictures += 1;
            if f.kind == ShotKind::Frame {
                s.frames += 1;
            }
            if f.pause.is_some() {
                s.pauses += 1;
            }
        }
        t.duration_ms = t.duration_ms.max(f.time_ms + f.duration_ms());
    }
    t.warnings = p.warnings().to_vec();
    t
}

struct NullSink;

impl ActorSink for NullSink {
    fn sound(&mut self, _: i32, _: ActorSoundRequest) {}
    fn material(&self, _: &Tag) -> Option<Arc<LoadedMaterial>> {
        None
    }
    fn warn(&mut self, _: String) {}
}

/// Recompute an actor's last frame from its events (`ACTR::_FComputeLifetime`), to
/// cross-check the `nfrmLast` stored in the file. `None` if its template is missing.
pub fn computed_last_frame(movie: &Movie, scene: usize, actor: usize) -> Option<i32> {
    let body = movie.scenes.get(scene)?.bodies.get(actor)?.clone()?;
    let af = movie.data.scenes.get(scene)?.actors.get(actor)?;
    let mut a = ActorPlay::new(body, actor, af);
    Some(a.compute_lifetime(&mut NullSink))
}

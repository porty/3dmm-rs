//! Actor playback: a line-by-line port of the playing half of `ACTR`
//! (`SRC/ENGINE/ACTOR.CPP`: `FGotoFrame`, `_FDoFrm`, `_FDoAevCore`, `_AdvanceRtel`,
//! `_GetXyzFromRtel`, `_PositionBody`, `_MatrixRotUpdate`, `_CalcRteOrient`,
//! `_UpdateXyzTan`, `_ApplyRotFromVec`, `_FComputeLifetime`, `_FIsStalled`;
//! `SRC/ENGINE/ACTRSND.CPP`: `_FEnqueueSnd`, `_FEnqueueSmmInMsq`, `_FInsertSmm`).
//!
//! Distances, positions and step sizes are 16.16 fixed point exactly as in 3DMM, so
//! actors arrive at the same route location in the same frame. Rotations are `f32`.
//!
//! The model in one paragraph: an actor has a route (nodes with the distance to the next
//! node) split into subroutes, each starting with an `Add` event that is executed at its
//! *frame*; every other event is executed when the actor's route location reaches the
//! event's route location. Each frame the actor advances along the route by the step
//! size (the current cel's `dwr` from the template, or a forced `Step`, times the
//! `Size` scale), events up to the new location run, and the cel advances by one unless
//! frozen or a new action/entrance happened this frame.

use std::sync::Arc;

use mm_content::Tag;
use mm_math::brmatrix::{self as bm, Mat as FxMat};
use mm_math::{Mat34, Vec3};

use crate::file::{
    ActorEventKind, ActorFile, ActorSound, DWR_NIL, FixedMatrix, NFRM_INVALID, RoutePoint, Rtel,
    Xyz,
};
use crate::fixed::{self, Brs, ONE};
use crate::load::{Body, LoadedMaterial};
use mm_model::tmpl::{FACTN_ROTATE_X, FACTN_ROTATE_Y, FACTN_STATIC};

#[path = "actor_edit.rs"]
mod edit;
pub use edit::{
    EditLookup, MoveScope, NoSounds, Normalize, Placement, RECORD_HOLD_MS, RECORD_START_DISTANCE,
    RecordStep, SoundFacts,
};

const AET_ADD: i32 = 0;
const AET_ACTN: i32 = 1;
const AET_SND: i32 = 6;
const AET_STEP: i32 = 10;

/// A material put on a whole body part set (`BODY::SetPartSetMtrl`): the generic
/// material of a costume event, or 3-D text's solid default. Custom materials (`CMTL`s)
/// are [`mm_model::PartSetMaterial::Cmtl`].
#[derive(Debug, Clone)]
pub enum SetMaterial {
    /// A generic material.
    Generic(Arc<LoadedMaterial>),
    /// The solid default of 3-D text (`MTRL::PmtrlNew`: palette 15, 15 shades).
    Solid { base: u8, range: u8 },
}

/// The persistent body (`BODY`): installed models, materials and matrices.
pub type BodyState = mm_model::Body<SetMaterial>;

/// Rotation/scale state (`XFRM`). The rotations are kept twice: as `f32` matrices for
/// drawing, and in BRender's 16.16 arithmetic (`fwd_fx`, `cur_fx`, `path`), which is
/// what the editing functions store in events (`FRotate`, `FNormalizeCore`).
#[derive(Debug, Clone, Copy)]
struct Xfrm {
    fwd: Mat34,
    pull: [Brs; 3],
    scale_step: Brs,
    cur: Mat34,
    /// `bmat34Fwd`.
    fwd_fx: FxMat,
    /// `bmat34Cur`.
    cur_fx: FxMat,
    /// `xaPath`, `yaPath`, `zaPath`.
    path: [u16; 3],
}

impl Xfrm {
    /// `_InitXfrm`.
    fn init() -> Xfrm {
        Xfrm {
            fwd: Mat34::IDENTITY,
            pull: [ONE; 3],
            scale_step: ONE,
            cur: Mat34::IDENTITY,
            fwd_fx: bm::IDENTITY,
            cur_fx: bm::IDENTITY,
            path: [0; 3],
        }
    }
}

/// A `BMAT34` as stored in an event, as a BRender matrix.
pub(crate) fn fx_of(m: &FixedMatrix) -> FxMat {
    let mut out = [[0; 3]; 4];
    for (i, v) in m.0.iter().enumerate() {
        out[i / 3][i % 3] = *v;
    }
    out
}

/// A BRender matrix as stored in an event.
pub(crate) fn fixed_of(m: &FxMat) -> FixedMatrix {
    let mut out = [0; 12];
    for (i, v) in out.iter_mut().enumerate() {
        *v = m[i / 3][i % 3];
    }
    FixedMatrix(out)
}

/// What a body part set wears, as `BODY::GetPartSetMaterial` tells it apart: a custom
/// material by cmid, a generic one by tag (the tag manager caches one `MTRL` per tag),
/// or 3-D text's solid default, which is a new material every time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wear {
    Nothing,
    Cmtl(i32),
    Mtrl(Tag),
    Solid,
}

#[derive(Debug, Clone)]
pub(crate) struct Ev {
    pub(crate) aet: i32,
    pub(crate) nfrm: i32,
    pub(crate) rtel: Rtel,
    pub(crate) kind: ActorEventKind,
    /// Insertion order: Kauai's `GG` appends each new entry's data, so the data area of
    /// the saved `GGAE` is in this order.
    pub(crate) seq: u64,
}

/// A sound an actor wants played (`MSQ::FEnqueue` arguments).
#[derive(Debug, Clone)]
pub struct ActorSoundRequest {
    pub sound: ActorSound,
    /// Motion-match sounds are enqueued at low priority.
    pub low_priority: bool,
}

/// Sink for what actors do besides moving.
pub trait ActorSink {
    /// Enqueue a sound.
    fn sound(&mut self, arid: i32, req: ActorSoundRequest);
    /// Look up a generic material.
    fn material(&self, tag: &Tag) -> Option<Arc<LoadedMaterial>>;
    /// Report a problem (e.g. an action the template lacks).
    fn warn(&mut self, msg: String);
}

/// One actor during playback.
#[derive(Debug, Clone)]
pub struct ActorPlay {
    pub body: Arc<Body>,
    pub arid: i32,
    /// Index in the scene's actor list (file order).
    pub index: usize,
    events: Vec<Ev>,
    route: Vec<RoutePoint>,
    dxyz_full_rte: Xyz,
    pub nfrm_first: i32,
    pub nfrm_last: i32,
    life_dirty: bool,

    // frame dependent state
    dxyz_rte: Xyz,
    dxyz_sub_rte: Xyz,
    pub on_stage: bool,
    /// How many times the body was shown (`BODY::Show`, put into the BRender world).
    pub shows: u64,
    /// When it was last shown, on the scene's clock (`ScenePlay`): BRender draws the most
    /// recently shown actor first.
    pub shown_seq: u64,
    pub frozen: bool,
    use_bmat34_cur: bool,
    dwr_step: Brs,
    /// The distance the last frame tried to move along the route (`_FGetDwrPlay`, 16.16
    /// world units): what smooth motion compares a jump with.
    pub last_dwr: Brs,
    pub anid_cur: i32,
    ccel_cur: i32,
    pub celn_cur: i32,
    pub nfrm_cur: i32,
    iaev_cur: usize,
    iaev_frm_min: usize,
    iaev_actn_cur: Option<usize>,
    iaev_add_cur: Option<usize>,
    rtel_cur: Rtel,
    xyz_cur: Xyz,
    xfrm: Xfrm,
    grfactn: u32,
    smm: Vec<ActorSound>,
    /// The next [`Ev::seq`].
    pub(crate) next_seq: u64,
    /// What each body part set wears (for the editing functions' comparisons).
    pub(crate) wear: Vec<Wear>,
    /// The body: cels, costumes and placement installed as the original does (`None` if
    /// the template's part tree is unusable).
    pub state: Option<BodyState>,
    /// Why the last cel could not be installed (the actor is then not drawn).
    pub cel_error: Option<String>,
    /// The body's root matrix as last positioned (`BODY::LocateOrient`).
    pub root: Mat34,
    /// `_fModeRecord`: a path is being recorded (events are not run while playing,
    /// and the lifetime is not recomputed until the recording ends).
    mode_record: bool,
    /// The rest of a recording session's state.
    rec: edit::RecordState,
}

impl ActorPlay {
    /// A new actor from its file data.
    pub fn new(body: Arc<Body>, index: usize, a: &ActorFile) -> ActorPlay {
        let events: Vec<Ev> = a
            .events
            .iter()
            .enumerate()
            .map(|(i, e)| Ev {
                aet: e.kind.aet(),
                nfrm: e.frame,
                rtel: e.rtel,
                kind: e.kind.clone(),
                seq: i as u64,
            })
            .collect();
        let next_seq = events.len() as u64;
        let last = a.last_frame.unwrap_or(NFRM_INVALID);
        let grfactn = body.template.actions.first().map(|x| x.flags).unwrap_or(0);
        let state = if body.is_text() {
            BodyState::bare(&body.template).ok()
        } else {
            BodyState::new(&body.template)
                .or_else(|_| BodyState::bare(&body.template))
                .ok()
        };
        let mut s = ActorPlay {
            body,
            arid: a.arid,
            index,
            events,
            route: a.route.clone(),
            dxyz_full_rte: a.origin,
            nfrm_first: a.first_frame,
            nfrm_last: last,
            life_dirty: a.first_frame == NFRM_INVALID || last == NFRM_INVALID,
            dxyz_rte: Xyz::default(),
            dxyz_sub_rte: Xyz::default(),
            on_stage: false,
            shows: 0,
            shown_seq: 0,
            frozen: false,
            use_bmat34_cur: false,
            dwr_step: 0,
            last_dwr: 0,
            anid_cur: 0,
            ccel_cur: 0,
            celn_cur: 0,
            nfrm_cur: NFRM_INVALID,
            iaev_cur: 0,
            iaev_frm_min: 0,
            iaev_actn_cur: None,
            iaev_add_cur: None,
            rtel_cur: Rtel::default(),
            xyz_cur: Xyz::default(),
            xfrm: Xfrm::init(),
            grfactn,
            smm: Vec::new(),
            next_seq,
            wear: Vec::new(),
            state,
            cel_error: None,
            root: Mat34::IDENTITY,
            mode_record: false,
            rec: edit::RecordState::default(),
        };
        s.wear = vec![Wear::Nothing; s.body.template.set_count];
        s.set_default_costume();
        s
    }

    /// Whether the template is 3-D text.
    pub fn is_text(&self) -> bool {
        self.body.is_text()
    }

    /// Which entrance the actor on stage made and where on its route it is; `None` off
    /// stage.
    pub(crate) fn standing(&self) -> Option<(usize, Rtel)> {
        self.on_stage
            .then_some((self.iaev_add_cur.unwrap_or(0), self.rtel_cur))
    }

    // ---- template queries -------------------------------------------------------

    fn action(&self, anid: i32) -> Option<&mm_model::Action> {
        usize::try_from(anid)
            .ok()
            .and_then(|a| self.body.template.actions.get(a))
    }

    /// `TMPL::FGetDwrActnCel`.
    fn dwr_actn_cel(&self, anid: i32, celn: i32) -> Option<Brs> {
        let a = self.action(anid)?;
        let i = a.wrap_cel(i64::from(celn))?;
        Some(a.cels[i].distance)
    }

    fn ccel(&self, anid: i32) -> Option<i32> {
        self.action(anid).map(|a| a.cels.len() as i32)
    }

    fn grfactn_of(&self, anid: i32) -> Option<u32> {
        self.action(anid).map(|a| a.flags)
    }

    /// `TMPL::FSetDefaultCost` / `TDT::FSetDefaultCost`.
    fn set_default_costume(&mut self) {
        let body = self.body.clone();
        self.wear_default_costume();
        let Some(b) = self.state.as_mut() else { return };
        if body.is_text() {
            for set in 0..b.set_count() {
                let _ = b.set_part_set_mtrl(
                    set,
                    SetMaterial::Solid {
                        base: 15,
                        range: 15,
                    },
                );
            }
        } else {
            // All or nothing, as the original (a template without defaults keeps what
            // it wears).
            let _ = b.set_default_costume(&body.template);
        }
    }

    /// [`ActorPlay::wear`] after `TMPL::FSetDefaultCost` (all or nothing, as
    /// [`mm_model::Body::set_default_costume`]).
    fn wear_default_costume(&mut self) {
        let t = &self.body.template;
        if self.body.is_text() {
            self.wear.iter_mut().for_each(|w| *w = Wear::Solid);
            return;
        }
        let n = self.wear.len();
        let mut new = Vec::with_capacity(n);
        for set in 0..n {
            let Some(&cmid) = t.costumes.get(set).and_then(|l| l.first()) else {
                return;
            };
            match t.custom_materials.get(&cmid) {
                Some(cm) if usize::try_from(cm.part_set).is_ok_and(|s| s < n) => {
                    new.push((cmid, cm.part_set as usize));
                }
                _ => return,
            }
        }
        for (cmid, set) in new {
            self.wear[set] = Wear::Cmtl(cmid as i32);
        }
    }

    /// [`ActorPlay::wear`] after a costume event.
    fn wear_costume(&mut self, set: i32, cmid: i32, custom: bool, tag: Tag) {
        if custom {
            let part_set = u32::try_from(cmid)
                .ok()
                .and_then(|c| self.body.template.custom_materials.get(&c))
                .and_then(|cm| usize::try_from(cm.part_set).ok());
            if let Some(w) = part_set.and_then(|s| self.wear.get_mut(s)) {
                *w = Wear::Cmtl(cmid);
            }
        } else if let Some(w) = usize::try_from(set).ok().and_then(|s| self.wear.get_mut(s)) {
            *w = Wear::Mtrl(tag);
        }
    }

    /// `TMPL::FSetActnCel`: install the current cel on the body.
    fn install_cel(&mut self) {
        let body = self.body.clone();
        let Some(b) = self.state.as_mut() else { return };
        let r = usize::try_from(self.anid_cur)
            .map_err(|_| format!("action {}", self.anid_cur))
            .and_then(|anid| {
                b.set_action_cel(&body.template, anid, i64::from(self.celn_cur))
                    .map_err(|e| e.to_string())
            });
        self.cel_error = r.err();
    }

    // ---- state ------------------------------------------------------------------

    /// `_SetStateRewound`.
    fn set_state_rewound(&mut self) {
        self.frozen = false;
        self.anid_cur = 0;
        self.celn_cur = 0;
        self.rtel_cur = Rtel {
            irpt: 0,
            offset: 0,
            dnfrm: -1,
        };
        if let Some(r) = self.route.first() {
            self.xyz_cur = r.xyz;
        }
        self.iaev_cur = 0;
        self.iaev_actn_cur = None;
        self.iaev_add_cur = None;
        self.dwr_step = 0;
        self.iaev_frm_min = 0;
        self.xfrm = Xfrm::init();
    }

    fn update_xyz_rte(&mut self) {
        self.dxyz_rte = self.dxyz_full_rte.plus(self.dxyz_sub_rte);
    }

    fn hide(&mut self) {
        self.on_stage = false;
    }

    fn rpt(&self, i: i32) -> RoutePoint {
        usize::try_from(i)
            .ok()
            .and_then(|i| self.route.get(i))
            .copied()
            .unwrap_or_default()
    }

    /// `FGotoFrame`, for moving forward (or from the initial state). Going backwards is
    /// done by the caller rebuilding the actor.
    pub fn goto_frame(&mut self, nfrm: i32, sink: &mut dyn ActorSink) {
        if nfrm == self.nfrm_cur {
            return;
        }
        let mut position_dirty = false;
        if nfrm < self.nfrm_cur || self.nfrm_cur == NFRM_INVALID {
            if nfrm < self.nfrm_first && self.on_stage {
                self.hide();
            }
            self.set_state_rewound();
            self.nfrm_cur = nfrm.min(self.nfrm_first);
            self.set_default_costume();
        } else {
            self.nfrm_cur += 1;
            self.iaev_frm_min = self.iaev_cur;
        }
        if nfrm < self.nfrm_first {
            return;
        }
        if self.events.is_empty() {
            self.nfrm_cur = nfrm;
            return;
        }
        // The original walks frame by frame from _nfrmCur; bound it against bad data.
        let mut guard: u64 = 0;
        while self.nfrm_cur <= nfrm {
            let position = self.nfrm_cur == nfrm;
            self.do_frm(position, &mut position_dirty, sink);
            if nfrm == self.nfrm_cur {
                break;
            }
            self.nfrm_cur += 1;
            self.iaev_frm_min = self.iaev_cur;
            guard += 1;
            if guard > 1_000_000 {
                sink.warn(format!("actor {}: frame walk aborted", self.arid));
                // Stand at the asked frame: the next frame must not walk all this again.
                self.nfrm_cur = nfrm;
                break;
            }
        }
    }

    /// `_FGetDwrPlay`.
    fn dwr_play(&self, sink: &mut dyn ActorSink) -> Brs {
        let d = if self.dwr_step == DWR_NIL {
            match self.dwr_actn_cel(self.anid_cur, self.celn_cur) {
                Some(d) => d,
                None => {
                    sink.warn(format!(
                        "actor {}: template has no action {}",
                        self.arid, self.anid_cur
                    ));
                    0
                }
            }
        } else {
            self.dwr_step
        };
        fixed::mul(d, self.xfrm.scale_step)
    }

    /// `_FDoFrm`.
    fn do_frm(&mut self, position: bool, dirty: &mut bool, sink: &mut dyn ActorSink) {
        let xyz_old = self.xyz_cur;
        let mut freeze_this_cel = self.frozen;
        let dwr = self.dwr_play(sink);
        self.last_dwr = dwr;
        let mut rtel = self.rtel_cur;
        let end_route = self.advance_rtel(dwr, &mut rtel, self.iaev_cur, self.nfrm_cur);
        self.rtel_cur = rtel;
        self.xyz_cur = self.xyz_from_rtel(&self.rtel_cur);
        self.use_bmat34_cur =
            dwr == 0 || (xyz_old.x == self.xyz_cur.x && xyz_old.z == self.xyz_cur.z);

        // Add events whose frame has come (executed by time, not by place). While
        // recording, no events run.
        let mut search = self.iaev_cur;
        while let Some(i) = self
            .find_next(AET_ADD, search)
            .filter(|_| !self.mode_record)
        {
            if !self.is_add_now(i, sink) {
                break;
            }
            self.iaev_cur = i;
            self.do_aev_cur(sink);
            *dirty = true;
            search = i + 1;
        }

        let mut iaev = self.iaev_cur;
        while iaev < self.events.len() && !self.mode_record {
            let aet = self.events[iaev].aet;
            let ertel = self.events[iaev].rtel;
            if aet == AET_ADD {
                if !self.is_add_now(iaev, sink) {
                    break;
                }
                self.iaev_cur = iaev;
                self.do_aev_cur(sink);
                *dirty = true;
                iaev = self.iaev_cur;
                continue;
            }
            if ertel > self.rtel_cur {
                break;
            }
            match aet {
                3 | 4 | 5 | 12 | 7 => *dirty = true,
                1 => {
                    // Do not advance the cel before showing a new action.
                    freeze_this_cel = true;
                    *dirty = true;
                }
                _ => {}
            }
            // _FDoFrm processes events from _iaevCur; keep them in sync.
            self.iaev_cur = iaev;
            if aet != AET_SND || position {
                // Sounds are enabled during playback (fscenSounds clear).
                self.do_aev_cur(sink);
            } else if let ActorEventKind::Sound(s) = &self.events[iaev].kind {
                if s.is_motion_match() {
                    self.do_aev_cur(sink);
                } else {
                    self.iaev_cur += 1;
                }
            } else {
                self.iaev_cur += 1;
            }
            iaev = self.iaev_cur;
        }

        let end_sub_events = self.is_done_aev_sub(self.iaev_cur, self.rtel_cur);
        let advance_cel = !freeze_this_cel && !(end_route && end_sub_events);
        if advance_cel {
            self.celn_cur = self.celn_cur.wrapping_add(1);
            if self.ccel_cur > 1 {
                *dirty = true;
            }
        }
        if xyz_old != self.xyz_cur {
            *dirty = true;
        }
        if position {
            if self.nfrm_cur <= self.nfrm_last && self.on_stage {
                self.enqueue_smm(sink);
            }
            // The original only repositions when dirty; the result is the same, so
            // always recompute (cheap) to keep `root` current.
            let xyz = self.xyz_cur;
            self.position_body(xyz);
            *dirty = false;
            if self.on_stage {
                self.install_cel();
            }
        } else if *dirty {
            let xyz = self.xyz_cur;
            let _ = self.matrix_rot_update(xyz);
        }
    }

    /// `_FIsDoneAevSub`.
    fn is_done_aev_sub(&self, iaev: usize, rtel: Rtel) -> bool {
        for e in self.events.iter().skip(iaev) {
            if e.aet == AET_ADD {
                return true;
            }
            if e.rtel > rtel {
                return false;
            }
        }
        true
    }

    /// `_FIsAddNow`.
    fn is_add_now(&mut self, iaev: usize, sink: &mut dyn ActorSink) -> bool {
        if self.life_dirty {
            self.compute_lifetime(sink);
        }
        self.events
            .get(iaev)
            .is_some_and(|e| e.nfrm <= self.nfrm_cur)
    }

    /// `_FFindNextAevAet`.
    fn find_next(&self, aet: i32, from: usize) -> Option<usize> {
        (from..self.events.len()).find(|&i| self.events[i].aet == aet)
    }

    fn do_aev_cur(&mut self, sink: &mut dyn ActorSink) {
        let i = self.iaev_cur;
        self.do_aev_core(i, sink);
        self.iaev_cur += 1;
    }

    /// `_FDoAevCore`.
    fn do_aev_core(&mut self, iaev: usize, sink: &mut dyn ActorSink) {
        let Some(ev) = self.events.get_mut(iaev) else {
            return;
        };
        ev.nfrm = self.nfrm_cur;
        let ertel = ev.rtel;
        let kind = ev.kind.clone();
        match kind {
            ActorEventKind::Action { anid, cel } => {
                if anid != self.anid_cur {
                    self.smm.clear();
                }
                let Some(ccel) = self.ccel(anid) else {
                    sink.warn(format!(
                        "actor {}: template {:?} has no action {anid}",
                        self.arid,
                        self.body.name()
                    ));
                    return;
                };
                self.celn_cur = cel;
                self.anid_cur = anid;
                self.ccel_cur = ccel;
                self.iaev_actn_cur = Some(iaev);
                self.rtel_cur = ertel;
                self.xyz_cur = self.xyz_from_rtel(&ertel);
                if let Some(g) = self.grfactn_of(anid) {
                    self.grfactn = g;
                }
                self.install_cel();
            }
            ActorEventKind::Add { offset, rotation } => {
                self.set_default_costume();
                self.smm.clear();
                self.dxyz_sub_rte = offset;
                self.update_xyz_rte();
                self.xfrm = Xfrm::init();
                // _LoadAddOrien
                let mut c = bm::post_rotate_x(&bm::IDENTITY, rotation[0]);
                c = bm::post_rotate_y(&c, rotation[1]);
                self.xfrm.cur_fx = bm::post_rotate_z(&c, rotation[2]);
                self.xfrm.path = rotation;
                self.xfrm.cur = Mat34::IDENTITY
                    .then(&Mat34::rotate_x(fixed::angle_to_radians(rotation[0])))
                    .then(&Mat34::rotate_y(fixed::angle_to_radians(rotation[1])))
                    .then(&Mat34::rotate_z(fixed::angle_to_radians(rotation[2])));
                self.iaev_frm_min = iaev;
                self.iaev_add_cur = Some(iaev);
                self.rtel_cur = ertel;
                self.xyz_cur = self.xyz_from_rtel(&ertel);
                // `if (!_fOnStage) _pbody->Show();`
                if !self.on_stage {
                    self.shows += 1;
                }
                self.on_stage = true;
                // Put the actor on stage: set up the models.
                self.install_cel();
            }
            ActorEventKind::Remove => self.hide(),
            ActorEventKind::Costume {
                set,
                cmid,
                custom,
                tag,
            } => {
                self.wear_costume(set, cmid, custom, tag);
                if custom {
                    let Ok(cmid) = u32::try_from(cmid) else {
                        sink.warn(format!("actor {}: no costume cmid {cmid}", self.arid));
                        return;
                    };
                    // SetPartSetCmtl applies to the set the CMTL names.
                    let body = self.body.clone();
                    if let Some(b) = self.state.as_mut()
                        && let Err(e) = b.set_part_set_cmtl(&body.template, cmid)
                    {
                        sink.warn(format!("actor {}: costume {cmid}: {e}", self.arid));
                    }
                } else {
                    let Some(m) = sink.material(&tag) else {
                        sink.warn(format!(
                            "actor {}: material {} unavailable",
                            self.arid,
                            crate::load::show_tag(&tag)
                        ));
                        return;
                    };
                    if let Some(b) = self.state.as_mut()
                        && let Ok(set) = usize::try_from(set)
                        && let Err(e) = b.set_part_set_mtrl(set, SetMaterial::Generic(m))
                    {
                        sink.warn(format!("actor {}: costume: {e}", self.arid));
                    }
                }
            }
            ActorEventKind::RotateForward(m) => {
                self.xfrm.fwd = m.to_mat34();
                self.xfrm.fwd_fx = fx_of(&m);
                self.use_bmat34_cur = false;
            }
            ActorEventKind::RotateHold(m) => {
                self.xfrm.cur = m.to_mat34();
                self.xfrm.cur_fx = fx_of(&m);
                self.use_bmat34_cur = true;
            }
            ActorEventKind::Pull(p) => self.xfrm.pull = [p.x, p.y, p.z],
            ActorEventKind::Size(s) => self.xfrm.scale_step = s,
            ActorEventKind::Step(s) => {
                self.dwr_step = s;
                if s == 0 {
                    self.rtel_cur = ertel;
                    self.xyz_cur = self.xyz_from_rtel(&ertel);
                }
            }
            ActorEventKind::Freeze(f) => self.frozen = f,
            ActorEventKind::Tweak(xyz) => {
                if ertel.dnfrm == self.rtel_cur.dnfrm {
                    self.xyz_cur = xyz;
                }
            }
            ActorEventKind::Sound(s) => {
                if s.is_motion_match() {
                    // _FInsertSmm: replace the entry for the same cel and type.
                    if let Some(e) = self
                        .smm
                        .iter_mut()
                        .find(|e| e.cel == s.cel && e.sty == s.sty)
                    {
                        *e = s;
                    } else {
                        self.smm.push(s);
                    }
                } else {
                    sink.sound(
                        self.arid,
                        ActorSoundRequest {
                            sound: s,
                            low_priority: false,
                        },
                    );
                }
            }
            ActorEventKind::Move(d) => {
                self.dxyz_sub_rte = self.dxyz_sub_rte.plus(d);
                self.update_xyz_rte();
            }
            ActorEventKind::Unknown { aet, .. } => {
                sink.warn(format!("actor {}: unknown event type {aet}", self.arid));
            }
        }
    }

    /// `_FEnqueueSmmInMsq`: motion-matched sounds of the current cel.
    fn enqueue_smm(&mut self, sink: &mut dyn ActorSink) {
        let Some(ccel) = self.ccel(self.anid_cur).filter(|&c| c > 0) else {
            return;
        };
        let celn = self.celn_cur.rem_euclid(ccel);
        let hits: Vec<ActorSound> = self.smm.iter().filter(|s| s.cel == celn).copied().collect();
        for s in hits {
            sink.sound(
                self.arid,
                ActorSoundRequest {
                    sound: s,
                    low_priority: true,
                },
            );
        }
    }

    /// `FReplayFrame`: re-enqueue the sounds of the current frame.
    pub fn replay_frame(&mut self, sink: &mut dyn ActorSink) {
        if !self.on_stage {
            return;
        }
        for i in self.iaev_frm_min..self.iaev_cur.min(self.events.len()) {
            if self.events[i].aet == AET_SND {
                self.do_aev_core(i, sink);
            }
        }
        self.enqueue_smm(sink);
    }

    // ---- route ------------------------------------------------------------------

    /// `_AdvanceRtel`. Returns `fEndRoute`.
    fn advance_rtel(
        &self,
        mut dwr_step: Brs,
        rtel: &mut Rtel,
        iaev_cur: usize,
        nfrm_cur: i32,
    ) -> bool {
        if nfrm_cur <= self.nfrm_first {
            *rtel = Rtel {
                irpt: 0,
                offset: 0,
                dnfrm: 0,
            };
            return false;
        }
        if dwr_step == 0 {
            rtel.dnfrm = rtel.dnfrm.wrapping_add(1);
            return false;
        }
        let mut dwr_t = self.rpt(rtel.irpt).dwr.wrapping_sub(rtel.offset);
        if dwr_t == 0 {
            rtel.dnfrm = rtel.dnfrm.wrapping_add(1);
            return true;
        }
        let mut moved_partial = false;
        let mut guard = 0usize;
        while dwr_t <= dwr_step && 0 < dwr_step {
            if dwr_t == 0 {
                moved_partial = true;
                break;
            }
            if rtel.irpt.saturating_add(1) >= self.route.len() as i32 {
                // Malformed route (the original asserts); stop at the end.
                break;
            }
            rtel.irpt += 1;
            rtel.offset = 0;
            dwr_step = dwr_step.wrapping_sub(dwr_t);
            dwr_t = self.rpt(rtel.irpt).dwr;
            guard += 1;
            if guard > self.route.len() + 1 {
                break;
            }
        }
        if !moved_partial {
            rtel.offset = rtel.offset.wrapping_add(dwr_step);
        }
        rtel.dnfrm = 0;
        if self.mode_record {
            return false;
        }
        // Ordinarily the actor displays at the end of the step; Action and Step events
        // inside the step pull it back to the event's location.
        for e in self.events.iter().skip(iaev_cur) {
            if e.rtel <= *rtel && (e.aet == AET_STEP || e.aet == AET_ACTN) {
                *rtel = e.rtel;
                break;
            }
            if e.rtel > *rtel {
                break;
            }
        }
        false
    }

    /// `_GetXyzFromRtel`.
    fn xyz_from_rtel(&self, rtel: &Rtel) -> Xyz {
        if rtel.offset == 0 || rtel.irpt.saturating_add(1) >= self.route.len() as i32 {
            return self.rpt(rtel.irpt).xyz;
        }
        let a = self.rpt(rtel.irpt);
        let b = self.rpt(rtel.irpt.saturating_add(1));
        let f = fixed::div(rtel.offset, a.dwr);
        let lerp = |p: Brs, q: Brs| fixed::mul(f, q.wrapping_sub(p)).wrapping_add(p);
        Xyz::new(
            lerp(a.xyz.x, b.xyz.x),
            lerp(a.xyz.y, b.xyz.y),
            lerp(a.xyz.z, b.xyz.z),
        )
    }

    /// `_PositionBody`.
    fn position_body(&mut self, xyz: Xyz) {
        let m = self.matrix_rot_update(xyz);
        let p = self.dxyz_rte.plus(xyz);
        self.root = m.then(&Mat34::translation(p.to_f32()));
        if let Some(b) = self.state.as_mut() {
            b.locate(self.root);
        }
    }

    /// `_MatrixRotUpdate`: the body's orientation (rest orientation, stretch and size,
    /// then the user rotation and the path orientation).
    fn matrix_rot_update(&mut self, xyz: Xyz) -> Mat34 {
        self.xyz_cur = xyz;
        let [rx, ry, rz] = self.body.template.header.rest;
        let mut ts = Mat34::rotate_x(fixed::angle_to_radians(rx))
            .then(&Mat34::rotate_y(fixed::angle_to_radians(ry)))
            .then(&Mat34::rotate_z(fixed::angle_to_radians(rz)));
        let stretch = self.xfrm.pull != [ONE; 3] || self.xfrm.scale_step != ONE;
        if stretch {
            let p = self.xfrm.pull.map(fixed::to_f32);
            ts = ts.then(&Mat34::scale(Vec3::new(p[0], p[1], p[2])));
            if self.xfrm.scale_step != ONE {
                let s = fixed::to_f32(self.xfrm.scale_step);
                ts = ts.then(&Mat34::scale(Vec3::new(s, s, s)));
            }
        }
        let add = self.iaev_add_cur.and_then(|i| self.events.get(i).cloned());
        let Some(add) = add.filter(|_| !self.use_bmat34_cur) else {
            return ts.then(&self.xfrm.cur);
        };
        let mut tr = self.xfrm.fwd;
        let mut tr_fx = self.xfrm.fwd_fx;
        // BUG1899 is defined in SOCDEF.H.
        let single_point =
            self.is_text() || (self.rtel_cur.irpt == add.rtel.irpt && self.rtel_cur.offset == 0);
        if single_point {
            if let ActorEventKind::Add { rotation, .. } = add.kind {
                tr = tr
                    .then(&Mat34::rotate_x(fixed::angle_to_radians(rotation[0])))
                    .then(&Mat34::rotate_y(fixed::angle_to_radians(rotation[1])))
                    .then(&Mat34::rotate_z(fixed::angle_to_radians(rotation[2])));
                tr_fx = bm::post_rotate_x(&tr_fx, rotation[0]);
                tr_fx = bm::post_rotate_y(&tr_fx, rotation[1]);
                tr_fx = bm::post_rotate_z(&tr_fx, rotation[2]);
                self.xfrm.path = rotation;
            }
        } else {
            tr = self.calc_rte_orient(tr, add.rtel.irpt);
            let (m, path) = self.calc_rte_orient_fx(tr_fx, add.rtel.irpt);
            tr_fx = m;
            self.xfrm.path = path;
        }
        self.xfrm.cur = tr;
        self.xfrm.cur_fx = tr_fx;
        ts.then(&tr)
    }

    /// `_CalcRteOrient`: orient along the route (weighted tangent of up to 3 segments).
    fn calc_rte_orient(&self, m: Mat34, irpt_add: i32) -> Mat34 {
        let mut irpt_prev = if 0 < self.rtel_cur.offset || self.rtel_cur.irpt == irpt_add {
            self.rtel_cur.irpt
        } else {
            self.rtel_cur.irpt.saturating_sub(1)
        };
        if self.rpt(irpt_prev).dwr == 0 {
            irpt_prev = irpt_prev.saturating_sub(1);
        }
        if irpt_prev < irpt_add {
            return m;
        }
        let mut v = Xyz::default();
        self.update_xyz_tan(&mut v, irpt_prev, 4 * ONE);
        if irpt_prev > irpt_add {
            self.update_xyz_tan(&mut v, irpt_prev.saturating_sub(1), 2 * ONE);
            if irpt_prev.saturating_sub(1) > irpt_add {
                self.update_xyz_tan(&mut v, irpt_prev.saturating_sub(2), ONE);
            }
        }
        self.apply_rot_from_vec(v, m)
    }

    /// `_CalcRteOrient` in BRender's arithmetic: the matrix and the path angles it
    /// leaves in `_xfrm` (`xaPath` is always 0 and `zaPath` too: `_ApplyRotFromVec`
    /// writes the pitch to `*pxa` and then, because `pza` is given, zero to `*pxa`).
    fn calc_rte_orient_fx(&self, m: FxMat, irpt_add: i32) -> (FxMat, [u16; 3]) {
        let Some(v) = self.rte_tangent_fx(irpt_add) else {
            return (m, [0; 3]);
        };
        let (m, yaw) = apply_rot_from_vec_fx(self.grfactn, v, m);
        (m, [0, yaw, 0])
    }

    /// The pitch the route gives the body here (`_ApplyRotFromVec`, put on before the
    /// rotation): 0 but for an action that pitches, on a route that goes up or down.
    pub(super) fn route_pitch(&self) -> u16 {
        let Some(add) = self.iaev_add_cur.and_then(|i| self.events.get(i)) else {
            return 0;
        };
        if self.is_text() || (self.rtel_cur.irpt == add.rtel.irpt && self.rtel_cur.offset == 0) {
            return 0;
        }
        (self.rte_tangent_fx(add.rtel.irpt)).map_or(0, |v| pitch_from_vec_fx(self.grfactn, v))
    }

    /// The direction `_CalcRteOrient` orients along; none before the route's first step.
    fn rte_tangent_fx(&self, irpt_add: i32) -> Option<Xyz> {
        let mut irpt_prev = if 0 < self.rtel_cur.offset || self.rtel_cur.irpt == irpt_add {
            self.rtel_cur.irpt
        } else {
            self.rtel_cur.irpt.saturating_sub(1)
        };
        if self.rpt(irpt_prev).dwr == 0 {
            irpt_prev = irpt_prev.saturating_sub(1);
        }
        if irpt_prev < irpt_add {
            return None;
        }
        let mut v = Xyz::default();
        self.update_xyz_tan(&mut v, irpt_prev, 4 * ONE);
        if irpt_prev > irpt_add {
            self.update_xyz_tan(&mut v, irpt_prev.saturating_sub(1), 2 * ONE);
            if irpt_prev.saturating_sub(1) > irpt_add {
                self.update_xyz_tan(&mut v, irpt_prev.saturating_sub(2), ONE);
            }
        }
        Some(v)
    }

    /// `_UpdateXyzTan`.
    fn update_xyz_tan(&self, v: &mut Xyz, irpt: i32, rw: Brs) {
        if irpt < 0 || irpt.saturating_add(1) >= self.route.len() as i32 {
            return;
        }
        let a = self.rpt(irpt).xyz;
        let b = self.rpt(irpt.saturating_add(1)).xyz;
        let (mut dx, mut dy, mut dz) = (
            b.x.wrapping_sub(a.x),
            b.y.wrapping_sub(a.y),
            b.z.wrapping_sub(a.z),
        );
        // norm ~ max + 1/2 of the next largest
        let mut dwr = fixed::abs_max3(dx, dy, dz);
        let half_max = |p: i32, q: i32| (p.unsigned_abs().max(q.unsigned_abs()) >> 1) as i32;
        if dx == dwr {
            dwr = dwr.wrapping_add(half_max(dy, dz));
        } else if dy == dwr {
            dwr = dwr.wrapping_add(half_max(dx, dz));
        } else {
            dwr = dwr.wrapping_add(half_max(dx, dy));
        }
        // A zero-length segment divides by zero; BrsDiv saturates, as here.
        dx = lw_bound(fixed::div(dx, dwr), -ONE, ONE);
        dy = lw_bound(fixed::div(dy, dwr), -ONE, ONE);
        dz = lw_bound(fixed::div(dz, dwr), -ONE, ONE);
        if rw != ONE {
            dx = fixed::mul(rw, dx);
            dy = fixed::mul(rw, dy);
            dz = fixed::mul(rw, dz);
        }
        *v = v.plus(Xyz::new(dx, dy, dz));
    }

    /// `_ApplyRotFromVec`: yaw (about Y) from x/z, pitch (about X) from y.
    fn apply_rot_from_vec(&self, v: Xyz, mut m: Mat34) -> Mat34 {
        let (yaw, pitch) = rot_from_vec(self.grfactn, v);
        if let Some(a) = yaw {
            m = m.then(&Mat34::rotate_y(a));
        }
        if let Some(a) = pitch {
            m = Mat34::rotate_x(a).then(&m);
        }
        m
    }

    // ---- lifetime ---------------------------------------------------------------

    /// `_FComputeLifetime`: walk the whole event list frame by frame to find the last
    /// frame and update every event's frame number. Returns the last frame.
    pub fn compute_lifetime(&mut self, sink: &mut dyn ActorSink) -> i32 {
        // While recording, the lifetime waits for the end of the recording.
        if self.mode_record {
            self.life_dirty = true;
            return self.nfrm_last;
        }
        let n = self.events.len();
        let Some(_) = (0..n).rev().find(|&i| self.events[i].aet == AET_ADD) else {
            self.nfrm_last = self.nfrm_first;
            self.life_dirty = false;
            return self.nfrm_last;
        };
        let mut rtel = Rtel {
            irpt: 0,
            offset: 0,
            dnfrm: -1,
        };
        let mut anid = 0i32;
        let mut celn = 0i32;
        let mut scale = ONE;
        let mut dwr_step: Brs = 0;
        let mut done_sub = false;
        let mut frozen = false;
        let mut iaev_new = 0usize;
        let mut nfrm_last = self.nfrm_first;
        let mut warned = false;
        let mut iterations: u64 = 0;
        loop {
            if !(rtel.irpt != self.route.len() as i32 || iaev_new != n) {
                break;
            }
            iterations += 1;
            if iterations > 2_000_000 {
                sink.warn(format!(
                    "actor {}: lifetime computation did not end",
                    self.arid
                ));
                break;
            }
            let mut freeze_this_cel = frozen;
            let dwr = if dwr_step == DWR_NIL {
                match self.dwr_actn_cel(anid, celn) {
                    Some(d) => d,
                    None => {
                        if !warned {
                            sink.warn(format!("actor {}: no action {anid}", self.arid));
                            warned = true;
                        }
                        0
                    }
                }
            } else {
                dwr_step
            };
            let dwr = fixed::mul(dwr, scale);
            let mut end_sub = self.advance_rtel(dwr, &mut rtel, iaev_new, nfrm_last);
            let mut iaev = iaev_new;
            let mut last_rtel = Rtel::default();
            while iaev < n {
                let aet = self.events[iaev].aet;
                let ertel = self.events[iaev].rtel;
                last_rtel = ertel;
                if ertel > rtel && (aet != AET_ADD || (!end_sub && !done_sub)) {
                    break;
                }
                match &self.events[iaev].kind {
                    ActorEventKind::Add { .. } => {
                        freeze_this_cel = true;
                        anid = 0;
                        celn = 0;
                        if self.events[iaev].nfrm > nfrm_last {
                            break;
                        }
                        rtel = ertel;
                        done_sub = false;
                        end_sub = false;
                    }
                    ActorEventKind::Freeze(f) => frozen = *f,
                    ActorEventKind::Size(s) => scale = *s,
                    ActorEventKind::Action { anid: a, cel } => {
                        anid = *a;
                        celn = *cel;
                        frozen = false;
                        freeze_this_cel = true;
                    }
                    ActorEventKind::Step(s) => dwr_step = *s,
                    _ => {}
                }
                if ertel > rtel {
                    break;
                }
                self.events[iaev].nfrm = nfrm_last;
                iaev += 1;
            }
            if !freeze_this_cel && !(end_sub && self.is_done_aev_sub(iaev, rtel)) {
                celn = celn.wrapping_add(1);
            }
            // BUG1960 is defined in SOCDEF.H.
            let stalled_check = || {
                iaev == n
                    || (!(last_rtel.irpt == rtel.irpt && last_rtel.offset == rtel.offset)
                        && self.is_stalled(iaev_new, &rtel))
            };
            if end_sub || (dwr_step == 0 && stalled_check()) {
                done_sub = true;
                match self.find_next(AET_ADD, iaev) {
                    None => {
                        if end_sub && dwr_step != 0 && nfrm_last > self.nfrm_first {
                            nfrm_last -= 1;
                        }
                        break;
                    }
                    Some(i) => {
                        iaev = i;
                        rtel = self.events[i].rtel;
                        anid = 0;
                        celn = 0;
                        rtel.dnfrm = rtel.dnfrm.wrapping_sub(1);
                    }
                }
            }
            iaev_new = iaev;
            nfrm_last = nfrm_last.saturating_add(1);
        }
        self.nfrm_last = nfrm_last;
        self.life_dirty = false;
        nfrm_last
    }

    /// `_FIsStalled`.
    fn is_stalled(&self, from: usize, rtel: &Rtel) -> bool {
        for e in self.events.iter().skip(from) {
            if e.rtel.irpt > rtel.irpt || e.rtel.offset > rtel.offset {
                return true;
            }
            if e.rtel.irpt == rtel.irpt
                && e.rtel.offset == rtel.offset
                && let ActorEventKind::Step(s) = e.kind
                && s != 0
            {
                return false;
            }
        }
        false
    }

    /// The current route location (for diagnostics).
    pub fn rtel(&self) -> Rtel {
        self.rtel_cur
    }

    /// Position in world space (route origin + subroute + current point).
    pub fn world_position(&self) -> Vec3 {
        self.dxyz_rte.plus(self.xyz_cur).to_f32()
    }

    /// Whether the current action is stationary.
    pub fn is_static_action(&self) -> bool {
        self.grfactn & FACTN_STATIC != 0
    }

    /// Whether the event at index `i` is the identity forward rotation (diagnostics).
    pub fn has_rotation(&self) -> bool {
        self.xfrm.fwd != FixedMatrix::IDENTITY.to_mat34()
    }
}

/// `_ApplyRotFromVec` in BRender's arithmetic: the matrix and the yaw (`*pya`).
fn apply_rot_from_vec_fx(grfactn: u32, v: Xyz, mut m: FxMat) -> (FxMat, u16) {
    let dwr = fixed::abs_max3(v.x, v.y, v.z).wrapping_add(ONE);
    let rx = fixed::div(v.x, dwr);
    let rz = fixed::div(v.z, dwr);
    let (ex, ez) = (to_fraction(rx), to_fraction(rz));
    let mut yaw = 0;
    if grfactn & FACTN_ROTATE_Y != 0 && (v.x != 0 || v.z != 0) {
        yaw = bm::atan2(i32::from(ex), i32::from(ez));
        m = bm::post_rotate_y(&m, yaw);
    }
    let pitch = pitch_from_vec_fx(grfactn, v);
    if pitch != 0 {
        m = bm::pre_rotate_x(&m, pitch);
    }
    (m, yaw)
}

/// The pitch of [`apply_rot_from_vec_fx`].
fn pitch_from_vec_fx(grfactn: u32, v: Xyz) -> u16 {
    if grfactn & FACTN_ROTATE_X == 0 || v.y == 0 {
        return 0;
    }
    let dwr = fixed::abs_max3(v.x, v.y, v.z).wrapping_add(ONE);
    let [rx, ry, rz] = [v.x, v.y, v.z].map(|c| fixed::div(c, dwr));
    let ew = to_fraction(rx.wrapping_abs().wrapping_add(rz.wrapping_abs()));
    bm::atan2(-i32::from(to_fraction(ry)), i32::from(ew))
}

/// `LwBound`: `min..max`, the upper bound exclusive (`max - 1`).
fn lw_bound(v: i32, min: i32, max: i32) -> i32 {
    if v < min {
        min
    } else if v >= max {
        max - 1
    } else {
        v
    }
}

/// `BrScalarToFraction`: 16.16 to BRender's 1.15 `br_fraction` (a `short`), which wraps
/// for values of 1.0 and more.
fn to_fraction(r: Brs) -> i16 {
    (r / 2) as i16
}

/// The angles `_ApplyRotFromVec` applies for a route direction: yaw (about Y, from x/z)
/// and pitch (about X, from y), in radians. Computed on `br_fraction`s as the original:
/// the pitch's horizontal length `|x| + |z|` can reach 1.0 and wrap negative, which turns
/// the actor over.
pub(crate) fn rot_from_vec(grfactn: u32, v: Xyz) -> (Option<f32>, Option<f32>) {
    let dwr = fixed::abs_max3(v.x, v.y, v.z).wrapping_add(ONE);
    let rx = fixed::div(v.x, dwr);
    let ry = fixed::div(v.y, dwr);
    let rz = fixed::div(v.z, dwr);
    let (ex, ey, ez) = (to_fraction(rx), to_fraction(ry), to_fraction(rz));
    let yaw = (grfactn & FACTN_ROTATE_Y != 0 && (v.x != 0 || v.z != 0))
        .then(|| f32::from(ex).atan2(f32::from(ez)));
    let pitch = (grfactn & FACTN_ROTATE_X != 0 && v.y != 0).then(|| {
        let ew = to_fraction(rx.wrapping_abs().wrapping_add(rz.wrapping_abs()));
        f32::from(ey.wrapping_neg()).atan2(f32::from(ew))
    });
    (yaw, pitch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pitch_wraps_like_br_fraction() {
        let both = FACTN_ROTATE_X | FACTN_ROTATE_Y;
        // Mostly vertical: |x| + |z| < 1, a small upward tilt (negative pitch).
        let (_, p) = rot_from_vec(both, Xyz::new(ONE / 4, ONE, 0));
        let p = p.unwrap();
        assert!(p < 0.0 && p > -std::f32::consts::FRAC_PI_2, "{p}");
        // Diagonal in x/z: |x| + |z| reaches 1.0 and wraps to a negative fraction, so
        // the pitch points backwards (beyond 90 degrees), as in 3DMM.
        let (y, p) = rot_from_vec(both, Xyz::new(4 * ONE, ONE, 4 * ONE));
        assert!((y.unwrap() - std::f32::consts::FRAC_PI_4).abs() < 1e-3);
        assert!(p.unwrap() < -std::f32::consts::FRAC_PI_2, "{p:?}");
        // No y: no pitch; no x/z: no yaw.
        assert_eq!(rot_from_vec(both, Xyz::new(ONE, 0, 0)).1, None);
        assert_eq!(rot_from_vec(both, Xyz::new(0, ONE, 0)).0, None);
    }

    #[test]
    fn lw_bound_excludes_the_upper_bound() {
        assert_eq!(lw_bound(ONE, -ONE, ONE), ONE - 1);
        assert_eq!(lw_bound(5 * ONE, -ONE, ONE), ONE - 1);
        assert_eq!(lw_bound(-ONE, -ONE, ONE), -ONE);
        assert_eq!(lw_bound(-9 * ONE, -ONE, ONE), -ONE);
        assert_eq!(lw_bound(7, -ONE, ONE), 7);
    }
}

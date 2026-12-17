//! Actor editing: a line-by-line port of the editing half of `ACTR`
//! (`SRC/ENGINE/ACTOR.CPP`: `_FAddDoAev`, `_MergeAev`, `_FInsertAev`, `_RemoveAev`,
//! `FSetActionCore`, `_PrepActnFill`, `FSetCostumeCore`, `_PrepCostFill`, `FRotate`,
//! `_PrepXfrmFill`, `FNormalizeCore`, `FScale`, `FPull`, `FSetStep`, `_FFreeze`,
//! `_FUnfreeze`, `_GetNewOrigin`, `FAddOnStageCore`, `_FAddAevFromPrev`,
//! `_FAddAevFromLater`, `_FInsertGgRpt`, `_AdjustAevForRteIns`/`Del`,
//! `FRemFromStageCore`, `_FDeleteEntireSubrte`, `_DelAddFrame`, `DeleteFwdCore`,
//! `_DeleteFwdCore`, `_TruncateSubRte`; `ACTREDIT.CPP`: `FDelete`; `ACTRSND.CPP`:
//! `FSetSndCore`, `_FRemoveAevMm`, `_FAddAevDefMm`).
//!
//! The functions work on the same state as playback ([`ActorPlay`]): an edit happens
//! where the actor is after [`ActorPlay::goto_frame`], exactly as in 3DMM, where every
//! edit is relative to `_rtelCur`, `_iaevCur`, `_iaevFrmMin`, `_xfrm` and so on. The
//! defines of the shipped build (`INC/SOCDEF.H`: `BUG1870`, `BUG1932`, ...) are followed.
//! Rotations and scales are computed in BRender's 16.16 arithmetic
//! ([`mm_math::brmatrix`]), so the stored matrices are those 3DMM would store.
//!
//! Each public function checks what would make the original fail (an action the
//! template lacks, an actor not on stage) before changing anything, and returns an
//! error then, leaving the actor as it was.

use mm_content::Tag;
use mm_core::{Error, Result, SID_USE_CRF};
use mm_math::Mat34;
use mm_math::brfixed;
use mm_math::brmatrix::{self as bm, Mat as FxMat};
use mm_model::tmpl::{FACTN_ROTATE_X, FACTN_ROTATE_Y, FACTN_ROTATE_Z, FACTN_STATIC};

use super::{ActorPlay, ActorSink, Ev, Wear, fixed_of, fx_of};
use crate::file::{
    ActorEvent, ActorEventKind, ActorFile, ActorSound, DWR_NIL, NFRM_INVALID, RoutePoint, Rtel,
    SMM_NIL, SoundType, Xyz,
};
use crate::fixed::{self, Brs, ONE};

const AET_ADD: i32 = 0;
const AET_ACTN: i32 = 1;
const AET_COST: i32 = 2;
const AET_ROTF: i32 = 3;
const AET_PULL: i32 = 4;
const AET_SIZE: i32 = 5;
const AET_SND: i32 = 6;
const AET_MOVE: i32 = 7;
const AET_FREEZE: i32 = 8;
const AET_TWEAK: i32 = 9;
const AET_STEP: i32 = 10;
const AET_REM: i32 = 11;
const AET_ROTH: i32 = 12;

const fn faet(aet: i32) -> u32 {
    1 << aet
}

/// `rEps`.
const R_EPS: Brs = 1;
/// `BR_SCALAR(x)`: `(br_scalar)(65536.0 * x)`, truncated.
const fn scalar_tenths(tenths: i32) -> Brs {
    // Exact for the constants used here (0.1, 0.25, 10, 25 and so on).
    ((ONE as i64 * tenths as i64) / 10) as Brs
}
/// `krScaleMinFactor` = `BR_SCALAR(0.1)`.
const SCALE_MIN_FACTOR: Brs = 6553;
/// `krScaleMin` = `BR_SCALAR(0.25)`.
const SCALE_MIN: Brs = ONE / 4;
/// `krScaleMax` = `BR_SCALAR(10.0)`.
const SCALE_MAX: Brs = 10 * ONE;
/// `kzrDefault` = `BR_SCALAR(-25.0)`.
const ZR_DEFAULT: Brs = scalar_tenths(-250);

/// `krScaleMaxFactor` = `BrsDiv(rOne, krScaleMinFactor)`.
fn scale_max_factor() -> Brs {
    brfixed::brs_div(ONE, SCALE_MIN_FACTOR)
}

/// `krPullMax` = `BrsDiv(rOne, krPullMin)`.
fn pull_max() -> Brs {
    brfixed::brs_div(ONE, SCALE_MIN)
}

/// `LwBound`: the upper bound is exclusive.
fn lw_bound(v: i32, min: i32, max: i32) -> i32 {
    if v < min {
        min
    } else if v >= max {
        max - 1
    } else {
        v
    }
}

/// Where a new actor goes (`_GetNewOrigin`): the background's current placement point
/// (`BKGD::GetActorPlacePoint`) and the camera, from the `CAM` of the camera view the
/// scene shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    /// The placement point (`apos`, or one of the extra ones in turn).
    pub point: Xyz,
    /// `BKGD::BraRotYCamera`: the camera's yaw, which new actors face.
    pub yaw: u16,
    /// The camera's matrix (`bmat34Cam`, 16.16, row-major, translation last), used when
    /// the background has no placement point.
    pub camera: [Brs; 12],
    /// `zrHither`, `zrYon`.
    pub hither: Brs,
    pub yon: Brs,
    /// `point` is where the user put the actor and is used as it is, even at the
    /// origin. Otherwise it is a background's placement point, and (as in retail) one at
    /// the origin means none was authored: the actor goes in front of the camera.
    pub exact: bool,
}

impl Placement {
    /// `BKGD::_FSetCamera`: the camera's yaw is `a + c` of its matrix's
    /// `BR_EULER_YXY_R` Euler angles.
    pub fn camera_yaw(camera: &[Brs; 12]) -> u16 {
        let m = fx_of(&crate::file::FixedMatrix(*camera));
        let (a, _, c) = bm::to_euler_yxy_r(&m);
        a.wrapping_add(c)
    }
}

/// What the editing functions need to know about a sound (`MSND`): its default volume,
/// type and whether it is a "no sound".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SoundFacts {
    pub volume: i32,
    pub sty: SoundType,
    pub no_sound: bool,
}

/// Content lookups the editing functions need besides the template.
pub trait EditLookup {
    /// The `MSND` a tag names (`vptagm->PbacoFetch(ptag, MSND::FReadMsnd)`).
    fn sound(&self, tag: &Tag) -> Option<SoundFacts>;
}

/// A lookup with no sounds: motion-matched default sounds are then skipped, as retail
/// skips a sound it can't read.
pub struct NoSounds;

impl EditLookup for NoSounds {
    fn sound(&self, _tag: &Tag) -> Option<SoundFacts> {
        None
    }
}

/// `fnormSize` / `fnormRotate`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Normalize {
    pub size: bool,
    pub rotate: bool,
}

impl ActorPlay {
    // ---- creation and output --------------------------------------------------------

    /// A new actor (`ACTR::PactrNew` + `SetPscen` + `SetArid`): no route, no events,
    /// not yet grounded in time (`_nfrmFirst = knfrmInvalid`, `_nfrmLast = klwMin`).
    pub fn new_actor(body: std::sync::Arc<crate::load::Body>, index: usize, arid: i32) -> Self {
        let tag = body.tag;
        let af = ActorFile {
            chid: 0,
            cno: mm_core::ChunkNumber(0),
            arid,
            origin: Xyz::default(),
            first_frame: NFRM_INVALID,
            last_frame: None,
            template: tag,
            route: Vec::new(),
            events: Vec::new(),
        };
        let mut a = ActorPlay::new(body, index, &af);
        a.nfrm_last = i32::MIN;
        a.life_dirty = false;
        a
    }

    /// Give the events the data order of a stored `GGAE` (`order[k]` is the event whose
    /// data is the `k`th): later insertions go after them.
    pub fn set_data_order(&mut self, order: &[usize]) {
        if order.len() != self.events.len() {
            return;
        }
        for (k, &i) in order.iter().enumerate() {
            if let Some(e) = self.events.get_mut(i) {
                e.seq = k as u64;
            }
        }
    }

    /// The actor as `ACTR::FWrite` writes it, with the lifetime brought up to date
    /// (`FGetLifetime`: `_FComputeLifetime` when it is dirty, which also rewrites every
    /// event's `nfrm`), and the data order of its `GGAE` (the insertion order of the
    /// events that are left).
    pub fn to_file(&mut self, sink: &mut dyn ActorSink) -> (ActorFile, Vec<usize>) {
        if self.nfrm_first != NFRM_INVALID && self.life_dirty {
            self.compute_lifetime(sink);
        }
        let mut order: Vec<usize> = (0..self.events.len()).collect();
        order.sort_by_key(|&i| self.events[i].seq);
        let af = ActorFile {
            chid: 0,
            cno: mm_core::ChunkNumber(0),
            arid: self.arid,
            origin: self.dxyz_full_rte,
            first_frame: self.nfrm_first,
            last_frame: Some(self.nfrm_last),
            template: self.body.tag,
            route: self.route.clone(),
            events: self
                .events
                .iter()
                .map(|e| ActorEvent {
                    frame: e.nfrm,
                    rtel: e.rtel,
                    kind: e.kind.clone(),
                })
                .collect(),
        };
        (af, order)
    }

    /// Whether the actor has no events (and so no route) left.
    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    /// Check that every event is at a node of the route (`0 <= irpt < route length`,
    /// no negative offset or frame count). The editing functions index the route by
    /// these locations; a malformed actor is refused rather than edited.
    pub fn check_route(&self) -> Result<()> {
        let n = self.route.len();
        for (i, e) in self.events.iter().enumerate() {
            let r = e.rtel;
            if usize::try_from(r.irpt).map_or(true, |irpt| irpt >= n) || r.offset < 0 || r.dnfrm < 0
            {
                return Err(Error::invalid(format!(
                    "actor {}: event {i} is at route location {}+{} ({} frames) of a \
                     route of {n} nodes",
                    self.arid, r.irpt, r.offset, r.dnfrm
                )));
            }
        }
        Ok(())
    }

    /// The frame the actor is at (`_nfrmCur`).
    pub fn frame(&self) -> i32 {
        self.nfrm_cur
    }

    // ---- the event list ---------------------------------------------------------------

    fn ev(&mut self, kind: ActorEventKind) -> Ev {
        let seq = self.next_seq;
        self.next_seq += 1;
        Ev {
            aet: kind.aet(),
            nfrm: self.nfrm_cur,
            rtel: self.rtel_cur,
            kind,
            seq,
        }
    }

    /// `_FInsertAev`. Only a real insertion (`pvVar` given) updates the state.
    fn insert_aev(&mut self, iaev: usize, ev: Ev, update_state: bool) {
        self.events.insert(iaev, ev);
        if update_state {
            if iaev < self.iaev_cur {
                self.iaev_cur += 1;
            }
            if let Some(a) = self.iaev_actn_cur.as_mut()
                && iaev <= *a
            {
                *a += 1;
            }
            if let Some(a) = self.iaev_add_cur.as_mut()
                && iaev <= *a
            {
                *a += 1;
            }
            if iaev < self.iaev_frm_min {
                self.iaev_frm_min += 1;
            }
        }
    }

    /// `_RemoveAev`.
    fn remove_aev(&mut self, iaev: usize) {
        self.events.remove(iaev);
        if iaev < self.iaev_cur {
            self.iaev_cur -= 1;
        }
        // `if (iaev < _iaevActnCur) _iaevActnCur--;` on longs, with ivNil = -1.
        if let Some(a) = self.iaev_actn_cur.as_mut()
            && iaev < *a
        {
            *a -= 1;
        }
        if let Some(a) = self.iaev_add_cur.as_mut()
            && iaev < *a
        {
            *a -= 1;
        }
        if iaev < self.iaev_frm_min {
            self.iaev_frm_min -= 1;
        }
    }

    /// `_pggaev->Put(iaev, pvVar)`: the variable part changes in place.
    fn put_var(&mut self, iaev: usize, kind: ActorEventKind) {
        self.events[iaev].kind = kind;
    }

    /// `_FAddDoAev`: insert the event at the current location, merge it with the events
    /// of this frame, and run it.
    fn add_do_aev(&mut self, kind: ActorEventKind, sink: &mut dyn ActorSink) {
        let aet = kind.aet();
        let move_by = match &kind {
            ActorEventKind::Move(d) => Some(*d),
            _ => None,
        };
        let ev = self.ev(kind);
        let at = self.iaev_cur;
        self.insert_aev(at, ev, true);
        let new = self.merge_aev(self.iaev_frm_min, self.iaev_cur);
        // BUG1870 is defined: a move is not run (that would count it twice).
        if let (AET_MOVE, Some(d)) = (aet, move_by) {
            self.dxyz_sub_rte = self.dxyz_sub_rte.plus(d);
        } else {
            self.do_aev_core(new, sink);
        }
        if self.iaev_cur == new {
            self.iaev_cur += 1;
        }
        if self.nfrm_cur < self.nfrm_first {
            self.nfrm_first = self.nfrm_cur;
        }
        if self.nfrm_cur > self.nfrm_last {
            self.nfrm_last = self.nfrm_cur;
        }
    }

    /// `_MergeAev`: merge event `new` with the preceding events from `first` on; returns
    /// where it ended up. `Add` events are never merged.
    fn merge_aev(&mut self, first: usize, mut new: usize) -> usize {
        if self.events.len() < first || first == new {
            return new;
        }
        let new_aet = self.events[new].aet;
        let new_nfrm = self.events[new].nfrm;
        let new_rtel = self.events[new].rtel;
        let mut iaev = first;
        while iaev < new {
            let aet = self.events[iaev].aet;
            if aet != new_aet && aet != AET_REM && aet != AET_ROTH {
                iaev += 1;
                continue;
            }
            match aet {
                AET_REM => {
                    if new_aet == AET_ADD && new_nfrm != self.events[iaev].nfrm {
                        self.remove_aev(iaev);
                        new -= 1;
                        continue;
                    }
                }
                AET_ADD => {}
                AET_MOVE => {
                    // Moves accumulate (BUG1870: the state is not touched here).
                    let (ActorEventKind::Move(a), ActorEventKind::Move(b)) =
                        (&self.events[iaev].kind, &self.events[new].kind)
                    else {
                        unreachable!("aet says move")
                    };
                    let sum = a.plus(*b);
                    self.put_var(iaev, ActorEventKind::Move(sum));
                    return self.delete_new(iaev, new);
                }
                AET_COST => {
                    let set_of = |k: &ActorEventKind| match k {
                        ActorEventKind::Costume { set, .. } => *set,
                        _ => unreachable!("aet says costume"),
                    };
                    if set_of(&self.events[iaev].kind) != set_of(&self.events[new].kind) {
                        iaev += 1;
                        continue;
                    }
                    if self.events[iaev].rtel != new_rtel {
                        return self.delete_old(iaev, new);
                    }
                    let k = self.events[new].kind.clone();
                    self.put_var(iaev, k);
                    return self.delete_new(iaev, new);
                }
                AET_SND => {
                    let (ActorEventKind::Sound(old), ActorEventKind::Sound(snd)) =
                        (&self.events[iaev].kind, &self.events[new].kind)
                    else {
                        unreachable!("aet says sound")
                    };
                    let (old, snd) = (*old, *snd);
                    if sound_queue(old.sty) != sound_queue(snd.sty) || snd.queue {
                        iaev += 1;
                        continue;
                    }
                    if let Some(i) = self
                        .smm
                        .iter()
                        .position(|m| m.sty == old.sty && m.cel == old.cel)
                    {
                        self.smm.remove(i);
                    }
                    self.remove_aev(iaev);
                    new -= 1;
                    continue;
                }
                AET_ROTH => {
                    if new_aet == AET_ROTF && new_nfrm == self.events[iaev].nfrm {
                        // Forward rotations remove the held rotations of this frame.
                        self.remove_aev(iaev);
                        new -= 1;
                        continue;
                    }
                    if new_aet != AET_ROTH {
                        iaev += 1;
                        continue;
                    }
                    if self.events[iaev].rtel != new_rtel {
                        return self.delete_old(iaev, new);
                    }
                    let k = self.events[new].kind.clone();
                    self.put_var(iaev, k);
                    return self.delete_new(iaev, new);
                }
                AET_ROTF => {
                    self.remove_aev(iaev);
                    new -= 1;
                    continue;
                }
                _ => {
                    if self.events[iaev].rtel != new_rtel {
                        return self.delete_old(iaev, new);
                    }
                    let k = self.events[new].kind.clone();
                    self.put_var(iaev, k);
                    return self.delete_new(iaev, new);
                }
            }
            iaev += 1;
        }
        new
    }

    /// `LDeleteNew`.
    fn delete_new(&mut self, kept: usize, new: usize) -> usize {
        self.remove_aev(new);
        kept
    }

    /// `LDeleteOld`.
    fn delete_old(&mut self, old: usize, new: usize) -> usize {
        self.remove_aev(old);
        new - 1
    }

    /// `_FFindPrevAevAet`.
    fn find_prev_aev_aet(&self, aet: i32, iaev_cur: usize) -> Option<usize> {
        (0..iaev_cur).rev().find(|&i| self.events[i].aet == aet)
    }

    /// `_FIsStalled` with `piaevLast`: the first event beyond the stall.
    fn stalled_at(&self, from: usize, rtel: &Rtel) -> (bool, Option<usize>) {
        for (i, e) in self.events.iter().enumerate().skip(from) {
            if e.rtel.irpt > rtel.irpt || e.rtel.offset > rtel.offset {
                return (true, Some(i));
            }
            if e.rtel.irpt == rtel.irpt
                && e.rtel.offset == rtel.offset
                && let ActorEventKind::Step(s) = e.kind
                && s != 0
            {
                return (false, None);
            }
        }
        (false, None)
    }

    /// `_FindAevLastSub`.
    fn find_aev_last_sub(&self, iaev_add: usize, iaev_lim: usize) -> usize {
        let rtel = self.events[iaev_lim - 1].rtel;
        match self.stalled_at(iaev_add, &rtel) {
            (true, Some(i)) => i,
            _ => iaev_lim - 1,
        }
    }

    /// `_FGetStatic`.
    fn is_static(&self, anid: i32) -> bool {
        self.grfactn_of(anid).is_some_and(|g| g & FACTN_STATIC != 0)
    }

    // ---- fills ------------------------------------------------------------------------

    /// `_PrepXfrmFill`: before inserting a transform event (`Size`, `Pull`, `RotF`),
    /// remove later events made redundant by it: first those equal to the transform
    /// being replaced, then those equal to the new one, up to the next `Add`; `grfaet`
    /// names other event types removed on the way.
    fn prep_xfrm_fill(&mut self, aet: i32, new: &ActorEventKind, iaev_min: usize, grfaet: u32) {
        // The most recent event of this type before iaevMin - 1.
        let mut cmp: ActorEventKind = self.events[..iaev_min.saturating_sub(1)]
            .iter()
            .rev()
            .find(|e| e.aet == aet)
            .map_or_else(|| new.clone(), |e| e.kind.clone());
        let mut replace_prev = true;
        let mut iaev = iaev_min;
        while iaev < self.events.len() {
            let e = &self.events[iaev];
            if e.aet == AET_ADD {
                return;
            }
            let mut delete = false;
            match e.aet {
                AET_SIZE | AET_PULL | AET_ROTF => {
                    if e.aet != aet {
                        iaev += 1;
                        continue;
                    }
                    if replace_prev {
                        if e.kind != cmp {
                            replace_prev = false;
                            cmp = new.clone();
                        } else {
                            self.remove_aev(iaev);
                            continue;
                        }
                    }
                    if self.events[iaev].kind != cmp {
                        return;
                    }
                    delete = true;
                }
                AET_TWEAK => delete = grfaet & faet(AET_TWEAK) != 0 && e.rtel >= self.rtel_cur,
                AET_ROTH => delete = grfaet & faet(AET_ROTF) != 0 && e.rtel == self.rtel_cur,
                AET_FREEZE => delete = grfaet & faet(AET_FREEZE) != 0 && e.rtel >= self.rtel_cur,
                AET_STEP => delete = grfaet & faet(AET_STEP) != 0 && e.rtel >= self.rtel_cur,
                _ => {}
            }
            if delete {
                self.remove_aev(iaev);
            } else {
                iaev += 1;
            }
        }
    }

    /// `_PrepActnFill`.
    fn prep_actn_fill(&mut self, iaev_min: usize, anid_prev: i32, anid_new: i32, grfaet: u32) {
        let mut anid = anid_prev;
        let mut iaev = iaev_min;
        while iaev < self.events.len() {
            let aet = self.events[iaev].aet;
            if aet == AET_ADD {
                return;
            }
            if let ActorEventKind::Action { anid: a, .. } = self.events[iaev].kind {
                if grfaet & faet(AET_ACTN) == 0 {
                    if a == anid_new {
                        iaev += 1;
                        continue;
                    }
                    return;
                }
                if a == anid {
                    self.remove_aev(iaev);
                    // The original goes on testing the (shifted) next event.
                    continue;
                } else if a == anid_new {
                    anid = anid_new;
                    self.remove_aev(iaev);
                    continue;
                } else {
                    return;
                }
            }
            let rtel = self.events[iaev].rtel;
            if rtel < self.rtel_cur {
                iaev += 1;
                continue;
            }
            if aet == AET_TWEAK && grfaet & faet(AET_TWEAK) != 0 {
                self.remove_aev(iaev);
                // `iaev--` and the loop's `iaev++`; the event now at iaev is then
                // checked by the freeze test below in the original only if it is one,
                // which the next round does.
                continue;
            }
            if aet == AET_FREEZE
                && grfaet & faet(AET_FREEZE) != 0
                && !self.is_done_aev_sub(iaev, rtel)
            {
                self.remove_aev(iaev);
                continue;
            }
            iaev += 1;
        }
    }

    /// `_PrepCostFill`: remove later costume events of the same body part set that
    /// repeat the costume being replaced, then those that repeat the new one.
    fn prep_cost_fill(&mut self, iaev_min: usize, set: i32, cmid: i32, custom: bool, tag: Tag) {
        // GetPartSetMaterial: what the set wears now.
        let mut cmp = usize::try_from(set)
            .ok()
            .and_then(|s| self.wear.get(s).copied())
            .unwrap_or(Wear::Nothing);
        let wear_of = |custom: bool, cmid: i32, tag: Tag| {
            if custom {
                Wear::Cmtl(cmid)
            } else {
                Wear::Mtrl(tag)
            }
        };
        let mut replace_prev = true;
        let mut iaev = iaev_min;
        while iaev < self.events.len() {
            let e = &self.events[iaev];
            if e.aet == AET_ADD {
                return;
            }
            let ActorEventKind::Costume {
                set: s,
                cmid: c,
                custom: cu,
                tag: t,
            } = e.kind
            else {
                iaev += 1;
                continue;
            };
            if s != set {
                iaev += 1;
                continue;
            }
            let this = wear_of(cu, c, t);
            // A solid (3-D text) material never equals a fetched one.
            let same = |a: Wear, b: Wear| a == b && a != Wear::Solid;
            if replace_prev {
                if same(cmp, this) {
                    self.remove_aev(iaev);
                    continue;
                }
                replace_prev = false;
                cmp = wear_of(custom, cmid, tag);
            }
            if !same(cmp, this) {
                return;
            }
            self.remove_aev(iaev);
        }
    }

    // ---- simple events ----------------------------------------------------------------

    /// `_FFreeze` / `_FUnfreeze`.
    fn add_freeze(&mut self, frozen: bool, sink: &mut dyn ActorSink) {
        self.add_do_aev(ActorEventKind::Freeze(frozen), sink);
    }

    /// `FSetStep`.
    fn set_step(&mut self, dwr: Brs, sink: &mut dyn ActorSink) {
        self.add_do_aev(ActorEventKind::Step(dwr), sink);
    }

    fn check_on_stage(&self) -> Result<()> {
        if !self.on_stage || self.iaev_add_cur.is_none() {
            return Err(Error::invalid(format!(
                "actor {} is not on stage at frame {}",
                self.arid, self.nfrm_cur
            )));
        }
        Ok(())
    }

    // ---- actions ----------------------------------------------------------------------

    /// `ACTR::FSetActionCore`: from here on, the actor does action `anid` starting at cel
    /// `celn`; `freeze` keeps it on that cel. Motion-matched sounds of the old action are
    /// removed and the template's are added.
    pub fn set_action(
        &mut self,
        anid: i32,
        celn: i32,
        freeze: bool,
        sounds: &dyn EditLookup,
        sink: &mut dyn ActorSink,
    ) -> Result<()> {
        self.check_on_stage()?;
        if self.ccel(anid).is_none_or(|c| c <= 0) {
            return Err(Error::invalid(format!(
                "{} has no action {anid}",
                self.body.name()
            )));
        }
        self.set_action_core(anid, celn, freeze, sounds, sink);
        Ok(())
    }

    fn set_action_core(
        &mut self,
        anid: i32,
        celn: i32,
        freeze: bool,
        sounds: &dyn EditLookup,
        sink: &mut dyn ActorSink,
    ) {
        let is_static = self.is_static(anid);
        let new_action = self.anid_cur != anid;
        if new_action {
            self.remove_aev_mm(anid);
        }
        let iaev_min = if Some(self.iaev_frm_min) == self.iaev_add_cur {
            self.iaev_frm_min + 1
        } else {
            self.iaev_frm_min
        };
        self.prep_actn_fill(
            iaev_min,
            self.anid_cur,
            anid,
            faet(AET_TWEAK) | faet(AET_FREEZE) | faet(AET_ACTN),
        );
        self.add_do_aev(ActorEventKind::Action { anid, cel: celn }, sink);
        if new_action {
            self.add_aev_def_mm(anid, sounds, sink);
        }
        if self.nfrm_cur != self.nfrm_last {
            self.life_dirty = true;
        }
        let done = self.is_done_aev_sub(self.iaev_cur, self.rtel_cur);
        if !freeze && !done {
            self.add_freeze(false, sink);
        } else {
            self.add_freeze(true, sink);
        }
        // A moving action in the middle of a static segment makes the actor go on along
        // the rest of the path; the last frame keeps its final Step 0.
        if !is_static && !self.is_text() && !self.is_done_aev_sub(self.iaev_cur, self.rtel_cur) {
            self.set_step(DWR_NIL, sink);
        }
    }

    /// `_FRemoveAevMm`: remove the motion-matched sounds that follow, up to the next
    /// `Add` or an action other than `anid`.
    fn remove_aev_mm(&mut self, anid: i32) {
        let mut iaev = self.iaev_cur;
        while iaev < self.events.len() {
            match &self.events[iaev].kind {
                ActorEventKind::Add { .. } => break,
                ActorEventKind::Action { anid: a, .. } => {
                    if *a != anid {
                        break;
                    }
                }
                ActorEventKind::Sound(s) if s.cel != SMM_NIL => {
                    self.remove_aev(iaev);
                    continue;
                }
                _ => {}
            }
            iaev += 1;
        }
    }

    /// `_FAddAevDefMm`: the template's motion-matched sounds for action `anid`, one per
    /// cel that has one (all at the current cel, as the original passes `_celnCur`).
    fn add_aev_def_mm(&mut self, anid: i32, sounds: &dyn EditLookup, sink: &mut dyn ActorSink) {
        let Some(action) = self.action(anid) else {
            return;
        };
        let tags: Vec<Tag> = action
            .cels
            .iter()
            .filter_map(|c| {
                // ACTN::GetSnd: only when the action has a sound list.
                if action.sounds.is_empty() {
                    return None;
                }
                action.sounds.get(c.sound as usize).copied()
            })
            .filter(|t| t.ctg.0 != 0)
            .collect();
        for tag in tags {
            let Some(facts) = sounds.sound(&tag) else {
                continue;
            };
            if facts.sty == SoundType::Music {
                // FSetSndCore refuses MIDI actor sounds; _FAddAevDefMm gives up.
                return;
            }
            self.set_snd_core(tag, false, facts.volume, false, facts, true, 0, sink);
        }
    }

    /// `FSetSndCore` (the parts the editor's actor operations use): add a sound event,
    /// motion matched to the current cel if `motion_match`, then remove the "no sound"
    /// events of the same queue that follow, up to the next real sound of that queue.
    #[allow(clippy::too_many_arguments)]
    fn set_snd_core(
        &mut self,
        tag: Tag,
        looping: bool,
        volume: i32,
        queue: bool,
        facts: SoundFacts,
        motion_match: bool,
        chid: u32,
        sink: &mut dyn ActorSink,
    ) {
        let cel = if motion_match {
            match self.ccel(self.anid_cur) {
                Some(c) if c > 0 => self.celn_cur % c,
                _ => return,
            }
        } else {
            SMM_NIL
        };
        let snd = ActorSound {
            looping,
            queue,
            volume,
            cel,
            sty: facts.sty,
            no_sound: facts.no_sound,
            // TrashVar for library sounds (stack garbage in retail); 0 here.
            chid: if tag.sid == SID_USE_CRF { chid } else { 0 },
            tag,
        };
        let sty = snd.sty;
        self.add_do_aev(ActorEventKind::Sound(snd), sink);
        let mut iaev = self.iaev_cur;
        while iaev < self.events.len() {
            match &self.events[iaev].kind {
                ActorEventKind::Add { .. } => break,
                ActorEventKind::Sound(s) => {
                    if sound_queue(s.sty) != sound_queue(sty) {
                        iaev += 1;
                        continue;
                    }
                    if !s.no_sound {
                        break;
                    }
                    self.remove_aev(iaev);
                    continue;
                }
                _ => {}
            }
            iaev += 1;
        }
    }

    // ---- sounds (ACTRSND.CPP) ---------------------------------------------------------

    /// `ACTR::FSetSndCore` as the Studio's sound tools call it (`MVIE::FAddActrSnd`):
    /// a sound event here, motion matched to the current cel if `motion_match` (the
    /// Matcher tool), then the "no sound" events of its queue that follow, up to the
    /// next real sound of that queue, are removed. `volume` and `sty` default to the
    /// `MSND`'s (`vlmNil`, `styNil`); `chid` is the `MSND`'s chid under the scene for a
    /// user sound (`MVIE::FChidFromUserSndCno`). Fails, changing nothing, for a sound
    /// that can't be read or is MIDI (`ercSocNoActrMidi`), a `sty` other than speech or
    /// effect, or an actor not on stage.
    #[allow(clippy::too_many_arguments)]
    pub fn set_sound(
        &mut self,
        tag: Tag,
        looping: bool,
        queue: bool,
        motion_match: bool,
        volume: Option<i32>,
        sty: Option<SoundType>,
        chid: u32,
        sounds: &dyn EditLookup,
        sink: &mut dyn ActorSink,
    ) -> Result<()> {
        self.check_on_stage()?;
        let mut facts = sounds
            .sound(&tag)
            .ok_or_else(|| Error::not_found(format!("can't read sound {tag:?}")))?;
        if facts.sty == SoundType::Music {
            return Err(Error::invalid("actors can't have MIDI (music) sounds"));
        }
        // Retail plays a sound by its MSND (a wave as speech or effect): an actor's
        // sound can't be made music, or anything but speech or an effect.
        if let Some(s) = sty
            && !matches!(s, SoundType::Effect | SoundType::Speech)
        {
            return Err(Error::invalid(format!(
                "an actor's sound is speech or an effect, not {}",
                s.name()
            )));
        }
        if motion_match && self.ccel(self.anid_cur).is_none_or(|c| c <= 0) {
            return Err(Error::invalid(format!(
                "{} has no action {}",
                self.body.name(),
                self.anid_cur
            )));
        }
        let volume = volume.unwrap_or(facts.volume);
        if let Some(s) = sty {
            facts.sty = s;
        }
        self.set_snd_core(tag, looping, volume, queue, facts, motion_match, chid, sink);
        Ok(())
    }

    /// `ACTR::FDeleteSndCore`: delete this frame's sounds of type `sty` (the
    /// motion-matched ones of the current cel, back to the action's start, with
    /// `motion_match`). Returns whether any went.
    pub fn delete_sound(&mut self, sty: SoundType, motion_match: bool) -> Result<bool> {
        let ccel = self
            .ccel(self.anid_cur)
            .filter(|&c| c > 0)
            .ok_or_else(|| Error::invalid(format!("no action {}", self.anid_cur)))?;
        let celn = self.celn_cur % ccel;
        let first = if motion_match {
            self.iaev_actn_cur.unwrap_or(0)
        } else {
            self.iaev_frm_min
        };
        let mut nfrm_mm: Option<i32> = None;
        let mut deleted = false;
        let mut iaev = self.iaev_cur;
        while iaev > first {
            iaev -= 1;
            let nfrm = self.events[iaev].nfrm;
            if motion_match && nfrm_mm.is_some_and(|n| n > nfrm) {
                break;
            }
            let ActorEventKind::Sound(s) = &self.events[iaev].kind else {
                continue;
            };
            if s.sty != sty || s.is_motion_match() != motion_match {
                continue;
            }
            if motion_match && s.cel != celn {
                continue;
            }
            self.remove_aev(iaev);
            deleted = true;
            nfrm_mm = Some(nfrm);
        }
        if motion_match {
            self.smm.retain(|m| !(m.sty == sty && m.cel == celn));
        }
        Ok(deleted)
    }

    /// `ACTR::FSetVlmSnd`: the volume of this frame's sounds of type `sty` (with
    /// `motion_match`, the motion-matched ones, and the latest earlier one of the current
    /// cel when no action starts in this frame). Returns whether any changed.
    pub fn set_sound_volume(
        &mut self,
        sty: SoundType,
        motion_match: bool,
        volume: i32,
    ) -> Result<bool> {
        let ccel = self
            .ccel(self.anid_cur)
            .filter(|&c| c > 0)
            .ok_or_else(|| Error::invalid(format!("no action {}", self.anid_cur)))?;
        let celn = self.celn_cur % ccel;
        let mut changed = false;
        let mut actn_this_frame = false;
        for iaev in self.iaev_frm_min..self.iaev_cur {
            if self.events[iaev].aet == AET_ACTN {
                actn_this_frame = true;
            }
            if let ActorEventKind::Sound(s) = &mut self.events[iaev].kind
                && s.is_motion_match() == motion_match
                && s.sty == sty
            {
                changed |= s.volume != volume;
                s.volume = volume;
            }
        }
        if motion_match && !actn_this_frame {
            // `for (iaev = _iaevFrmMin - 1; iaev > 0; iaev--)`: event 0 (the Add) is
            // never looked at.
            let mut iaev = self.iaev_frm_min;
            while iaev > 1 {
                iaev -= 1;
                if self.events[iaev].aet == AET_ACTN {
                    break;
                }
                if let ActorEventKind::Sound(s) = &mut self.events[iaev].kind
                    && s.sty == sty
                    && s.cel == celn
                {
                    changed |= s.volume != volume;
                    s.volume = volume;
                    // "There are no queued motion match sounds by spec"
                    break;
                }
            }
        }
        if motion_match {
            for m in &mut self.smm {
                if m.cel == celn && m.sty == sty {
                    m.volume = volume;
                }
            }
        }
        Ok(changed)
    }

    /// `ACTR::FQuerySnd`: this frame's sounds of type `sty` (with `motion_match`, the
    /// motion-matched sound of the current cel) as the listener shows them: the tags,
    /// and the volume and looping of the last one. `None` if there are none.
    pub fn sounds_here(
        &self,
        sty: SoundType,
        motion_match: bool,
    ) -> Option<(Vec<ActorSound>, i32, bool)> {
        let mut out = Vec::new();
        if !motion_match {
            for e in &self.events[self.iaev_frm_min.min(self.iaev_cur)..self.iaev_cur] {
                if let ActorEventKind::Sound(s) = &e.kind
                    && s.sty == sty
                    && !s.is_motion_match()
                {
                    out.push(*s);
                }
            }
        } else {
            let ccel = self.ccel(self.anid_cur).filter(|&c| c > 0)?;
            let celn = self.celn_cur % ccel;
            if let Some(m) = self.smm.iter().find(|m| m.sty == sty && m.cel == celn) {
                out.push(*m);
            }
        }
        let last = *out.last()?;
        Some((out, last.volume, last.looping))
    }

    // ---- costumes ---------------------------------------------------------------------

    /// `ACTR::FSetCostumeCore`: from here on, body part set `set` wears the generic
    /// material `tag` (`custom` false), or the actor wears custom material `cmid` of its
    /// template (`custom` true; the set is the `CMTL`'s own).
    pub fn set_costume(
        &mut self,
        set: i32,
        tag: Tag,
        cmid: i32,
        custom: bool,
        sink: &mut dyn ActorSink,
    ) -> Result<()> {
        self.check_on_stage()?;
        let set = if custom {
            let cm = u32::try_from(cmid)
                .ok()
                .and_then(|c| self.body.template.custom_materials.get(&c))
                .ok_or_else(|| {
                    Error::invalid(format!("{} has no costume {cmid}", self.body.name()))
                })?;
            cm.part_set
        } else {
            if usize::try_from(set).map_or(true, |s| s >= self.body.template.set_count) {
                return Err(Error::invalid(format!(
                    "{} has body part sets 0..{}; no set {set}",
                    self.body.name(),
                    self.body.template.set_count
                )));
            }
            set
        };
        let iaev = self.iaev_cur;
        self.prep_cost_fill(iaev, set, cmid, custom, tag);
        self.add_do_aev(
            ActorEventKind::Costume {
                set,
                cmid,
                custom,
                tag,
            },
            sink,
        );
        Ok(())
    }

    // ---- transforms -------------------------------------------------------------------

    /// `ACTR::FRotate`: rotate by `xa`, `ya`, `za` (in that order, `br_angle`s). With
    /// `forward` the rotation lasts from here on (`aetRotF`, the path orientation backed
    /// out of the current matrix); otherwise it holds (`aetRotH`) until the actor next moves
    /// over the floor (its x or z changes): while it stands it stays turned, and one that
    /// is walking is turned at this frame only.
    pub fn rotate(
        &mut self,
        xa: u16,
        ya: u16,
        za: u16,
        forward: bool,
        sink: &mut dyn ActorSink,
    ) -> Result<()> {
        self.check_on_stage()?;
        let mut m = match forward {
            true => self.forward_rotation(),
            false => self.xfrm.cur_fx,
        };
        if xa != 0 {
            m = bm::pre_rotate_x(&m, xa);
        }
        if ya != 0 {
            m = bm::pre_rotate_y(&m, ya);
        }
        if za != 0 {
            m = bm::pre_rotate_z(&m, za);
        }
        // The matrix lives in _xfrm in the original (pbmat34 points there).
        if forward {
            self.xfrm.fwd_fx = m;
        } else {
            self.xfrm.cur_fx = m;
        }
        let fm = fixed_of(&m);
        if forward {
            let kind = ActorEventKind::RotateForward(fm);
            let iaev = self.iaev_cur;
            self.prep_xfrm_fill(AET_ROTF, &kind, iaev, 0);
            self.add_do_aev(kind, sink);
        } else {
            self.add_do_aev(ActorEventKind::RotateHold(fm), sink);
        }
        self.position_body(self.xyz_cur);
        Ok(())
    }

    /// What a rotation turns the actor about: rows 0 to 2 are the directions of its x, y
    /// and z in the world, row 3 the point that stays where it is. A turn of x takes y's
    /// direction to z's (y: z to x; z: x to y). One from here on is that of
    /// [`ActorPlay::rotate`] with [`ActorPlay::pitch_again`] taken off its x.
    ///
    /// `rotate` puts the new rotation before the ones there are, so these are the actor's
    /// own axes as turned so far, and then by the path's direction. The pitch of a path
    /// that goes up or down comes before the rotation from here on (`_ApplyRotFromVec`),
    /// so the axes of that one don't pitch; those of a rotation held here do.
    pub fn rotation_axes(&self, forward: bool) -> Mat34 {
        let mut m = self.xfrm.cur_fx;
        if forward {
            m = bm::pre_rotate_x(&m, self.route_pitch().wrapping_neg());
        }
        fixed_of(&m)
            .to_mat34()
            .then(&Mat34::translation(self.root.translation_part()))
    }

    /// The turn of x a rotation from here on adds by itself: where an actor whose action
    /// follows the slope of its path stands on one, `FRotate` starts from the matrix it
    /// stands with, takes the path's direction out of it but not its pitch, and the pitch
    /// is put on again. Everywhere else 0. ([`ActorPlay::rotate`] turns by x first, so a
    /// rotation with its x less by this begins at what is seen.)
    pub fn pitch_again(&self) -> u16 {
        match self.use_bmat34_cur {
            true => self.route_pitch(),
            false => 0,
        }
    }

    /// The size ([`ActorPlay::scale`]'s, 16.16) at this frame.
    pub fn size(&self) -> Brs {
        self.xfrm.scale_step
    }

    /// The squash and stretch ([`ActorPlay::pull`]'s, 16.16) at this frame.
    pub fn stretch(&self) -> [Brs; 3] {
        self.xfrm.pull
    }

    /// The rotation a new one from here on is put before.
    fn forward_rotation(&self) -> FxMat {
        let mut m = self.xfrm.fwd_fx;
        if self.use_bmat34_cur {
            m = self.xfrm.cur_fx;
            let [px, py, pz] = self.xfrm.path;
            if pz != 0 {
                m = bm::post_rotate_z(&m, pz.wrapping_neg());
            }
            if py != 0 {
                m = bm::post_rotate_y(&m, py.wrapping_neg());
            }
            if px != 0 {
                m = bm::post_rotate_x(&m, px.wrapping_neg());
            }
        }
        m
    }

    /// `ACTR::FNormalizeCore`: undo rotations and/or sizes from here on.
    pub fn normalize(&mut self, what: Normalize, sink: &mut dyn ActorSink) -> Result<()> {
        self.check_on_stage()?;
        let scale_old = self.xfrm.scale_step;
        if what.rotate {
            self.xfrm.fwd_fx = bm::IDENTITY;
            self.xfrm.cur_fx = bm::IDENTITY;
            let kind = ActorEventKind::RotateForward(fixed_of(&bm::IDENTITY));
            let iaev = self.iaev_cur;
            self.prep_xfrm_fill(AET_ROTF, &kind, iaev, 0);
            self.add_do_aev(kind, sink);
        }
        if what.size {
            self.xfrm.pull = [ONE; 3];
            let tweaks = if self.xfrm.scale_step != ONE {
                faet(AET_TWEAK)
            } else {
                0
            };
            self.xfrm.scale_step = ONE;
            let pull = ActorEventKind::Pull(Xyz::new(ONE, ONE, ONE));
            let size = ActorEventKind::Size(ONE);
            let iaev = self.iaev_cur;
            self.prep_xfrm_fill(AET_PULL, &pull, iaev, 0);
            let iaev = self.iaev_cur;
            self.prep_xfrm_fill(AET_SIZE, &size, iaev, tweaks);
            self.add_do_aev(pull, sink);
            self.add_do_aev(size, sink);
            if scale_old > ONE && self.rtel_cur.irpt < self.route.len() as i32 - 1 {
                self.life_dirty = true;
            }
        }
        self.position_body(self.xyz_cur);
        Ok(())
    }

    /// `ACTR::FScale`: multiply the size by `factor` (16.16; at most a factor of 10 per
    /// call, and the size stays within 0.25..10). The step size follows, so the lifetime
    /// may change.
    pub fn scale(&mut self, factor: Brs, sink: &mut dyn ActorSink) -> Result<()> {
        self.check_on_stage()?;
        let old = self.xfrm.scale_step;
        let factor = lw_bound(factor, SCALE_MIN_FACTOR, scale_max_factor());
        let step = fixed::mul(self.xfrm.scale_step, factor);
        self.xfrm.scale_step = lw_bound(step, SCALE_MIN, SCALE_MAX);
        let tweaks = if self.xfrm.scale_step != factor {
            faet(AET_TWEAK)
        } else {
            0
        };
        let kind = ActorEventKind::Size(self.xfrm.scale_step);
        let iaev = self.iaev_cur;
        self.prep_xfrm_fill(AET_SIZE, &kind, iaev, tweaks);
        self.add_do_aev(kind, sink);
        if self.xfrm.scale_step != factor {
            self.xyz_cur = self.xyz_from_rtel(&self.rtel_cur);
        }
        self.position_body(self.xyz_cur);
        if old != self.xfrm.scale_step && self.rtel_cur.irpt < self.route.len() as i32 - 1 {
            self.life_dirty = true;
        }
        Ok(())
    }

    /// `ACTR::FPull`: squash or stretch by these factors along the actor's axes (each
    /// bounded as in [`ActorPlay::scale`], the result within 0.25..4).
    pub fn pull(&mut self, x: Brs, y: Brs, z: Brs, sink: &mut dyn ActorSink) -> Result<()> {
        self.check_on_stage()?;
        let max = scale_max_factor();
        let f = [x, y, z].map(|v| lw_bound(v, SCALE_MIN_FACTOR, max));
        for (p, f) in self.xfrm.pull.iter_mut().zip(f) {
            *p = lw_bound(fixed::mul(*p, f), SCALE_MIN, pull_max());
        }
        let [px, py, pz] = self.xfrm.pull;
        let kind = ActorEventKind::Pull(Xyz::new(px, py, pz));
        let iaev = self.iaev_cur;
        self.prep_xfrm_fill(AET_PULL, &kind, iaev, 0);
        self.add_do_aev(kind, sink);
        self.position_body(self.xyz_cur);
        Ok(())
    }

    /// `_FFreeze` / `_FUnfreeze` as an edit: stop (or resume) advancing cels from here.
    pub fn set_frozen(&mut self, frozen: bool, sink: &mut dyn ActorSink) -> Result<()> {
        self.check_on_stage()?;
        self.add_freeze(frozen, sink);
        Ok(())
    }

    // ---- the stage --------------------------------------------------------------------

    /// `_GetNewOrigin`: actors go on the floor at the placement point; 3-D text one
    /// meter (10 units) up.
    fn new_origin(&self, p: &Placement) -> Xyz {
        let mut xyz = p.point;
        if !p.exact && xyz == Xyz::default() {
            // No placement point authored: in front of the camera.
            let m = &p.camera;
            let mut zr = ZR_DEFAULT;
            if brfixed::abs(zr) > p.yon {
                zr = p.yon.wrapping_add(p.hither) / -2;
            }
            // BR_MAC3(xrCam, m[0][0], yrCam, m[1][0], zrCam, m[2][0]) + m[3][0]
            xyz.x = bm::mac3(0, m[0], 0, m[3], zr, m[6]).wrapping_add(m[9]);
            xyz.y = 0;
            xyz.z = bm::mac3(0, m[2], 0, m[5], zr, m[8]).wrapping_add(m[11]);
        }
        if self.is_text() {
            xyz.y = xyz.y.wrapping_add(10 * ONE);
        }
        xyz
    }

    /// `_FInsertGgRpt`: insert route node `rpt` at `irpt`, `dwr_prior` from the previous
    /// node; an inner node splits the previous node's distance.
    fn insert_rpt(&mut self, irpt: usize, mut rpt: RoutePoint, dwr_prior: Brs) {
        self.route.insert(irpt, rpt);
        let mut total = 0;
        if irpt > 0 {
            let prev = &mut self.route[irpt - 1];
            total = prev.dwr;
            if prev.dwr != 0 {
                prev.dwr = if dwr_prior == 0 { R_EPS } else { dwr_prior };
            }
        }
        if irpt + 1 < self.route.len() && rpt.dwr != 0 {
            rpt.dwr = total.wrapping_sub(dwr_prior);
            if rpt.dwr <= 0 {
                rpt.dwr = R_EPS;
            }
            self.route[irpt] = rpt;
        }
    }

    /// `_AdjustAevForRteIns`: route node `irpt` was just inserted.
    fn adjust_aev_for_rte_ins(&mut self, irpt: i32, iaev_min: usize) {
        let irpt_mac = self.route.len() as i32;
        let dwr_back = if irpt > 0 { self.rpt(irpt - 1).dwr } else { 0 };
        for e in self.events.iter_mut().skip(iaev_min) {
            if e.rtel.irpt >= irpt {
                e.rtel.irpt += 1;
            } else if e.rtel.irpt < irpt - 1 {
                continue;
            } else {
                if irpt == irpt_mac - 1 || dwr_back == 0 {
                    continue;
                }
                if e.rtel.offset >= dwr_back {
                    e.rtel.offset = e.rtel.offset.wrapping_sub(dwr_back);
                    e.rtel.irpt += 1;
                }
            }
        }
    }

    /// `_AdjustAevForRteDel`: route node `irpt` is about to be deleted.
    fn adjust_aev_for_rte_del(&mut self, irpt: i32, iaev_min: usize) {
        let dwr_back = if irpt == 0 { 0 } else { self.rpt(irpt - 1).dwr };
        let node_dwr = self.rpt(irpt).dwr;
        let mut iaev = iaev_min;
        while iaev < self.events.len() {
            let e = &mut self.events[iaev];
            if e.rtel.irpt > irpt {
                e.rtel.irpt -= 1;
            } else if e.rtel.irpt == irpt {
                if node_dwr == 0 {
                    self.remove_aev(iaev);
                    continue;
                }
                e.rtel.offset = dwr_back.wrapping_add(e.rtel.offset);
                e.rtel.irpt -= 1;
            }
            iaev += 1;
        }
    }

    /// `ACTR::FAddOnStageCore`: put the actor on stage at the current frame, at the
    /// placement point, facing the camera: a new subroute (one route node), with the
    /// costumes and transforms of the previous subroute (or, for the earliest one, of
    /// the next), standing (`Step 0`) and frozen.
    pub fn add_on_stage(
        &mut self,
        place: &Placement,
        sounds: &dyn EditLookup,
        sink: &mut dyn ActorSink,
    ) -> Result<()> {
        if self.ccel(0).is_none_or(|c| c <= 0) {
            return Err(Error::invalid(format!(
                "{} has no action 0",
                self.body.name()
            )));
        }
        let at = self.new_origin(place);
        let offset = Xyz::new(
            at.x.wrapping_sub(self.dxyz_full_rte.x),
            at.y.wrapping_sub(self.dxyz_full_rte.y),
            at.z.wrapping_sub(self.dxyz_full_rte.z),
        );
        let rotation = [0, place.yaw, 0];
        if self.nfrm_cur < self.nfrm_first {
            self.nfrm_first = self.nfrm_cur;
        }
        if self.nfrm_cur > self.nfrm_last {
            self.nfrm_last = self.nfrm_cur;
        }
        if self.on_stage {
            // May have walked off stage: delete the rest of the subroute (not this frame).
            self.delete_fwd_core_raw(false, None);
        }
        self.rtel_cur.dnfrm = 0;
        self.rtel_cur.offset = 0;
        self.rtel_cur.irpt = match self.iaev_add_cur {
            None => 0,
            Some(_) => self.rtel_cur.irpt + 1,
        };
        let irpt = self.rtel_cur.irpt;
        self.insert_rpt(irpt.max(0) as usize, RoutePoint::default(), 0);
        self.adjust_aev_for_rte_ins(irpt, 0);
        self.xyz_cur = self.xyz_from_rtel(&self.rtel_cur);
        self.add_do_aev(ActorEventKind::Add { offset, rotation }, sink);
        if self.iaev_cur == 1 {
            self.add_aev_from_later(sounds, sink);
        } else {
            let grfaet =
                faet(AET_ACTN) | faet(AET_COST) | faet(AET_PULL) | faet(AET_SIZE) | faet(AET_ROTF);
            self.add_aev_from_prev(self.iaev_cur - 1, grfaet, sink);
        }
        self.position_body(self.xyz_cur);
        self.set_step(0, sink);
        self.add_freeze(true, sink);
        Ok(())
    }

    /// Copy the event at `src` to the current index at the current location (the
    /// `_FInsertAev(_iaevCur, cb, pvNil, &aev)` + `Put` pairs: no state update).
    fn insert_copy(&mut self, src: usize, rtel: Rtel) -> usize {
        let mut ev = self.events[src].clone();
        ev.rtel = rtel;
        ev.seq = self.next_seq;
        self.next_seq += 1;
        let at = self.iaev_cur;
        self.insert_aev(at, ev, false);
        at
    }

    /// `_FAddAevFromPrev`: the latest event of each type in `grfaet` from the previous
    /// subroute (all of its costumes), copied to the new `Add`'s location.
    fn add_aev_from_prev(&mut self, iaev_lim: usize, mut grfaet: u32, sink: &mut dyn ActorSink) {
        let Some(iaev_add) = self.find_prev_aev_aet(AET_ADD, iaev_lim) else {
            return;
        };
        let iaev_last = self.find_aev_last_sub(iaev_add, iaev_lim);
        let rtel_cur = self.events[self.iaev_cur - 1].rtel;
        let mut iaev = iaev_last;
        while iaev > iaev_add {
            if grfaet == 0 {
                break;
            }
            let aet = self.events[iaev].aet;
            if grfaet & faet(aet) == 0 || aet == AET_COST {
                iaev -= 1;
                continue;
            }
            grfaet ^= faet(aet);
            let at = self.insert_copy(iaev, rtel_cur);
            let new = self.merge_aev(self.iaev_frm_min, at);
            self.do_aev_core(new, sink);
            if new == self.iaev_cur {
                self.iaev_cur += 1;
            }
            // Inserting at _iaevCur (past iaev) doesn't move iaev.
            iaev -= 1;
        }
        if grfaet & faet(AET_COST) == 0 {
            return;
        }
        let mut iaev = iaev_add + 1;
        let mut last = iaev_last;
        while iaev <= last {
            if self.events[iaev].aet != AET_COST {
                iaev += 1;
                continue;
            }
            let at = self.insert_copy(iaev, rtel_cur);
            let new = self.merge_aev(self.iaev_frm_min, at);
            self.do_aev_core(new, sink);
            if new == self.iaev_cur {
                self.iaev_cur += 1;
            }
            // The original keeps its indices even if the merge removed an event of the
            // previous subroute in this frame; only stay in bounds.
            iaev += 1;
            last = last.min(self.events.len().saturating_sub(1));
        }
        // Remove redundant (same frame) events of the previous subroute.
        let add_nfrm = self.events[iaev_add].nfrm;
        if self.nfrm_cur == add_nfrm {
            let lim = self.iaev_add_cur.unwrap_or(0);
            self.del_add_frame(iaev_add, lim);
            return;
        }
        let mut pruned = false;
        let lim = self.iaev_add_cur.unwrap_or(0);
        for i in (iaev_add..lim).rev() {
            if self.events[i].nfrm == self.nfrm_cur {
                pruned = true;
                self.remove_aev(i);
            }
        }
        if pruned {
            // The previous path needs its terminating Step and Freeze again.
            let nfrm = self.nfrm_cur;
            self.goto_frame(nfrm - 1, sink);
            let cur = self.iaev_cur;
            self.delete_fwd_core(false, Some(cur), sink);
            self.goto_frame(nfrm, sink);
        }
    }

    /// `_FAddAevFromLater`: the earliest `Add` takes the costumes and transforms of the
    /// next subroute's start, then action 0.
    fn add_aev_from_later(&mut self, sounds: &dyn EditLookup, sink: &mut dyn ActorSink) {
        let start = (self.iaev_cur..self.events.len()).find(|&i| self.events[i].aet == AET_ADD);
        if let Some(start) = start {
            let rtel_add = self.events[start].rtel;
            let mut position = false;
            let mut iaev = start;
            while iaev < self.events.len() {
                if self.events[iaev].rtel != rtel_add {
                    break;
                }
                let aet = self.events[iaev].aet;
                if matches!(aet, AET_COST | AET_PULL | AET_SIZE | AET_ROTF) {
                    let rtel = self.rtel_cur;
                    self.insert_copy(iaev, rtel);
                    iaev += 1;
                    let cur = self.iaev_cur;
                    self.do_aev_core(cur, sink);
                    self.iaev_cur += 1;
                    if aet != AET_COST {
                        position = true;
                    }
                }
                iaev += 1;
            }
            if position {
                self.position_body(self.xyz_cur);
            }
        }
        self.set_action_core(0, 0, false, sounds, sink);
    }

    /// `ACTR::FRemFromStageCore`: the actor leaves the stage at this frame (`aetRem`).
    /// If it entered at this frame, the whole subroute goes instead.
    pub fn remove_from_stage(&mut self, sink: &mut dyn ActorSink) -> Result<()> {
        if !self.on_stage {
            return Ok(());
        }
        let Some(add) = self.iaev_add_cur else {
            return Err(Error::invalid("actor on stage without an Add event"));
        };
        if self.events[add].nfrm == self.nfrm_cur {
            self.delete_entire_subrte(sink);
        }
        if self.on_stage {
            self.add_do_aev(ActorEventKind::Remove, sink);
        }
        Ok(())
    }

    /// `_FDeleteEntireSubrte`: delete the current subroute (the actor entered at this
    /// frame) and reposition.
    fn delete_entire_subrte(&mut self, sink: &mut dyn ActorSink) {
        let cur = self.iaev_cur;
        self.delete_fwd_core_raw(false, Some(cur));
        let add = self.iaev_add_cur.unwrap_or(0);
        let lim = self.iaev_cur;
        self.del_add_frame(add, lim);
        self.hide();
        self.set_default_costume();
        self.set_state_rewound();
        let nfrm = self.nfrm_cur;
        self.nfrm_cur = NFRM_INVALID;
        if let Some(first) = self.events.first() {
            self.nfrm_first = first.nfrm;
            self.goto_frame(nfrm, sink);
        } else {
            self.nfrm_first = NFRM_INVALID;
        }
    }

    /// `_DelAddFrame`: delete the events of a one-frame subroute and its node if no
    /// other event uses it.
    fn del_add_frame(&mut self, iaev_add: usize, iaev_lim: usize) {
        let irpt_add = self.events[iaev_add].rtel.irpt;
        for i in (iaev_add..iaev_lim).rev() {
            self.remove_aev(i);
        }
        if iaev_add > 0 {
            let r = self.events[iaev_add - 1].rtel;
            if r.irpt == irpt_add || (r.irpt == irpt_add - 1 && r.offset > 0) {
                return;
            }
        }
        self.adjust_aev_for_rte_del(irpt_add, iaev_add);
        if let Ok(i) = usize::try_from(irpt_add)
            && i < self.route.len()
        {
            self.route.remove(i);
        }
        if self.rtel_cur.irpt > irpt_add {
            self.rtel_cur.irpt -= 1;
        }
    }

    /// `ACTR::DeleteFwdCore`: delete the route and events after this frame (the whole
    /// rest with `all`, otherwise the rest of this subroute) and end the subroute here
    /// with `Freeze 1` + `Step 0`. Returns whether anything of the actor is left.
    fn delete_fwd_core(
        &mut self,
        all: bool,
        iaev_cur: Option<usize>,
        sink: &mut dyn ActorSink,
    ) -> bool {
        let alive = self.delete_fwd_core_raw(all, iaev_cur);
        if alive && self.nfrm_cur >= self.nfrm_first {
            // BUG1932 is defined.
            if self.iaev_add_cur.is_none() || self.events.is_empty() {
                return alive;
            }
            if !self.on_stage {
                return alive;
            }
            self.add_freeze(true, sink);
            self.set_step(0, sink);
            // Step events set where the actor shows; a tweak overrides the last one.
            let mut iaev = self.iaev_cur.saturating_sub(1);
            while iaev > 0 {
                if self.events[iaev].rtel != self.rtel_cur {
                    break;
                }
                if self.events[iaev].aet == AET_TWEAK {
                    let last = self.iaev_cur - 1;
                    self.events.swap(iaev, last);
                    break;
                }
                iaev -= 1;
            }
        }
        alive
    }

    /// `ACTR::_DeleteFwdCore`. Returns `*pfAlive`.
    fn delete_fwd_core_raw(&mut self, mut all: bool, iaev_cur: Option<usize>) -> bool {
        let iaev_cur = iaev_cur.unwrap_or(self.iaev_cur);
        let mut iaev_del_lim = self.events.len();
        let mut irpt_del_lim = self.route.len() as i32;
        if !all {
            all = true;
            if let Some(i) = (iaev_cur..self.events.len()).find(|&i| self.events[i].aet == AET_ADD)
            {
                all = false;
                irpt_del_lim = self.events[i].rtel.irpt;
                iaev_del_lim = i;
            }
        }
        if iaev_del_lim > 0 {
            let mut i = iaev_del_lim;
            while i > self.iaev_cur {
                i -= 1;
                self.remove_aev(i);
                self.life_dirty = true;
            }
        }
        let irpt_del_first = self.rtel_cur.irpt + 1;
        if irpt_del_lim > 0 {
            if self.iaev_cur == 0 && all {
                self.route.clear();
                self.life_dirty = true;
                self.rtel_cur.irpt = -1;
            } else {
                if self.rtel_cur.offset > 0 {
                    self.truncate_sub_rte(irpt_del_lim);
                } else {
                    let mut irpt = irpt_del_lim - 1;
                    while irpt >= irpt_del_first {
                        self.adjust_aev_for_rte_del(irpt, 0);
                        self.route.remove(irpt as usize);
                        self.life_dirty = true;
                        irpt -= 1;
                    }
                }
                if let Ok(i) = usize::try_from(self.rtel_cur.irpt)
                    && let Some(r) = self.route.get_mut(i)
                {
                    r.dwr = 0;
                }
            }
        }
        if self.nfrm_cur < self.nfrm_first {
            if all {
                self.init_state();
                return false;
            } else if let Some(first) = self.events.first() {
                self.nfrm_first = first.nfrm;
            }
        }
        true
    }

    /// `_TruncateSubRte`: shorten the segment the actor is on to end where it is.
    fn truncate_sub_rte(&mut self, irpt_del_lim: i32) {
        if self.rtel_cur.offset == 0 {
            return;
        }
        let irpt = self.rtel_cur.irpt;
        let node1_dwr = self.rtel_cur.offset;
        let xyz2 = self.xyz_from_rtel(&self.rtel_cur);
        // check_route keeps the location on the route; never index past it.
        let Some(i) = usize::try_from(irpt).ok().filter(|&i| i < self.route.len()) else {
            return;
        };
        let irpt_del_lim = irpt_del_lim.min(self.route.len() as i32);
        self.route[i].dwr = node1_dwr;
        if i + 1 < self.route.len() {
            self.route[i + 1] = RoutePoint { xyz: xyz2, dwr: 0 };
        }
        self.rtel_cur.dnfrm = 0;
        self.rtel_cur.offset = 0;
        self.rtel_cur.irpt += 1;
        for e in self.events[..self.iaev_cur].iter_mut().rev() {
            if e.rtel.irpt < irpt {
                break;
            }
            if e.rtel.offset >= node1_dwr {
                e.rtel.offset = 0;
                e.rtel.irpt += 1;
            }
        }
        let mut r = irpt_del_lim - 1;
        while r > self.rtel_cur.irpt {
            self.adjust_aev_for_rte_del(r, 0);
            self.route.remove(r as usize);
            self.life_dirty = true;
            r -= 1;
        }
    }

    /// `DeleteFwdCore(fTrue)` as `SCEN::FChopCore` runs it on every actor: delete
    /// everything after this frame. Returns whether anything of the actor is left.
    pub fn chop(&mut self, sink: &mut dyn ActorSink) -> Result<bool> {
        self.check_route()?;
        Ok(self.delete_fwd_core(true, None, sink))
    }

    /// `DeleteBackCore` as `SCEN::FChopBackCore` runs it on every actor: delete the
    /// path and events before this frame. The current point becomes the first node
    /// (its orientation kept, `_SaveCurPathOrien`); the earlier events of this subroute
    /// move to it (their frame now), merging as they go: tweaks and sounds of earlier
    /// frames go, `RotH` takes the current rotation (`BUG1870`), `Actn` the current
    /// cel; earlier subroutes go. An actor off stage here loses everything before.
    /// Returns whether anything of the actor is left. There is no shift in time.
    pub fn chop_back(&mut self, sink: &mut dyn ActorSink) -> Result<bool> {
        self.check_route()?;
        Ok(self.delete_back_core(sink))
    }

    fn delete_back_core(&mut self, sink: &mut dyn ActorSink) -> bool {
        // Nop if not yet at the first frame.
        if self.nfrm_cur <= self.nfrm_first {
            return !self.events.is_empty();
        }
        if self.life_dirty {
            self.compute_lifetime(sink);
        }
        let cur = self.rtel_cur;
        let mut rpt_old = self.rpt(cur.irpt);
        let dwr_new = rpt_old.dwr.wrapping_sub(cur.offset);
        self.save_cur_path_orien();
        // Offsets of the events between the previous and the next node.
        for iaev in self.iaev_cur..self.events.len() {
            let r = &mut self.events[iaev].rtel;
            if r.irpt > cur.irpt {
                break;
            }
            if r.offset == cur.offset {
                r.offset = 0;
                // ("Event list out of order" if dnfrm is less.)
                r.dnfrm = if r.dnfrm < cur.dnfrm {
                    0
                } else {
                    r.dnfrm - cur.dnfrm
                };
            }
            r.offset = if dwr_new == 0 {
                0
            } else {
                r.offset.wrapping_sub(cur.offset)
            };
        }
        // The current point is the route's new first node.
        rpt_old.xyz = self.xyz_from_rtel(&cur);
        rpt_old.dwr = dwr_new;
        if let Some(r) = usize::try_from(cur.irpt)
            .ok()
            .and_then(|i| self.route.get_mut(i))
        {
            *r = rpt_old;
        }
        let mut dnrpt = cur.irpt;
        self.rtel_cur = Rtel::default();
        // Merge the earlier events.
        let mut iaev = 0;
        while iaev < self.iaev_cur {
            let below_add = self.iaev_add_cur.is_some_and(|a| iaev < a);
            if !self.on_stage || below_add {
                self.remove_aev(iaev);
                continue;
            }
            match self.events[iaev].aet {
                AET_ROTH => {
                    // BUG1870: the current rotation, so a static segment keeps it.
                    let m = fixed_of(&self.xfrm.cur_fx);
                    self.put_var(iaev, ActorEventKind::RotateHold(m));
                }
                AET_TWEAK | AET_SND => {
                    if iaev < self.iaev_frm_min {
                        self.remove_aev(iaev);
                        continue;
                    }
                    if iaev == 0 {
                        iaev += 1;
                        continue;
                    }
                }
                AET_ACTN => {
                    if let ActorEventKind::Action { anid, .. } = self.events[iaev].kind {
                        let cel = self.celn_cur;
                        self.put_var(iaev, ActorEventKind::Action { anid, cel });
                    }
                }
                AET_REM => {
                    // ("Offstage case should be already handled".)
                    self.remove_aev(iaev);
                    continue;
                }
                _ => {}
            }
            let aet = self.events[iaev].aet;
            self.events[iaev].rtel = self.rtel_cur;
            self.events[iaev].nfrm = self.nfrm_cur;
            let new = if iaev > 0 {
                self.merge_aev(0, iaev)
            } else {
                iaev
            };
            if aet == AET_ADD {
                self.iaev_add_cur = Some(new);
            }
            if aet == AET_ACTN {
                self.iaev_actn_cur = Some(new);
            }
            if new >= iaev {
                iaev += 1;
            }
        }
        // The later events' nodes; the first section of the route goes (BUG1866: an
        // actor off stage also loses the current point, counted before the events are
        // moved).
        if dnrpt > 0 {
            if !self.on_stage {
                dnrpt += 1;
            }
            for iaev in self.iaev_cur..self.events.len() {
                self.events[iaev].rtel.irpt -= dnrpt;
            }
            let n = (dnrpt as usize).min(self.route.len());
            self.route.drain(..n);
        }
        let alive = !self.events.is_empty();
        if self.events.is_empty() {
            self.init_state();
        } else {
            self.nfrm_first = self.events[0].nfrm;
            self.life_dirty = true;
            self.iaev_frm_min = 0;
        }
        self.compute_lifetime(sink);
        alive
    }

    /// `_SaveCurPathOrien`: keep the path orientation of a moving segment in the `Add`
    /// event (`SetAddOrient` without a motion).
    fn save_cur_path_orien(&mut self) {
        let Some(add) = self.iaev_add_cur else {
            return;
        };
        if self.is_text() {
            return;
        }
        let irpt = self.events[add].rtel.irpt;
        if self.rpt(irpt).dwr == 0 {
            return;
        }
        if let ActorEventKind::Add { offset, .. } = self.events[add].kind {
            let rotation = self.xfrm.path;
            self.put_var(add, ActorEventKind::Add { offset, rotation });
        }
    }

    /// `_InitState`.
    fn init_state(&mut self) {
        self.hide();
        self.life_dirty = true;
        self.set_default_costume();
        self.set_state_rewound();
    }

    /// `ACTR::FDelete`: delete the path and events from this frame on (the rest of this
    /// subroute, or everything with `all`). Returns whether anything of the actor is
    /// left. The lifetime is recomputed.
    pub fn delete_forward(&mut self, all: bool, sink: &mut dyn ActorSink) -> Result<bool> {
        self.check_route()?;
        let alive;
        if let Some(add) = self.iaev_add_cur
            && !all
            && self.events[add].nfrm == self.nfrm_cur
        {
            self.delete_entire_subrte(sink);
            alive = !self.events.is_empty();
        } else {
            let saved = self.iaev_cur;
            let nfrm = self.nfrm_cur;
            self.goto_frame(nfrm - 1, sink);
            alive = self.delete_fwd_core(all, Some(saved), sink);
            self.goto_frame(nfrm, sink);
        }
        if !self.events.is_empty() {
            self.compute_lifetime(sink);
        } else {
            self.life_dirty = false;
        }
        Ok(alive)
    }
}

/// `MSND::SqnActr`: actor sounds of the same type share a queue (the arid is the same
/// for every event of one actor, so only the type matters here).
fn sound_queue(sty: SoundType) -> i32 {
    sty.raw()
}

// ---- path recording and moving ------------------------------------------------------
//
// `ACTOR.CPP`: `FIsRecordValid`, `FBeginRecord`, `FRecordMove`, `FEndRecord` (replace
// mode: recording replaces the rest of the subroute), `_FGetDwrRecord`, `FTweakRoute`,
// `FMoveRoute`. The Studio's record tool (`MVU::_MouseDown`/`_MouseDrag`/`_MouseUp`,
// `toolRecordSameAction`) drives them; `mm_edit` has that driver.

/// `kdtsThreshRte`: how long (ms) the mouse may rest before recording stands still or
/// starts in place.
pub const RECORD_HOLD_MS: u32 = 750;
/// `kdwrThreshRte`: how far the mouse must move before a drag becomes a recording.
pub const RECORD_START_DISTANCE: Brs = 2 * ONE;

/// What a recording session keeps between mouse events (`_tsInsert`, `_dxyzRaw`,
/// `_dnfrmGap`, and for re-recording `_fRejoin`, `_fPathInserted`, `_rtelInsert`).
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct RecordState {
    ts_insert: u32,
    dxyz_raw: Xyz,
    dnfrm_gap: i32,
    /// `_fRejoin`: re-recording joins the old path again where the recording ends.
    rejoin: bool,
    /// `_fPathInserted`: the recording added a node or stood a frame.
    path_inserted: bool,
    /// `_rtelInsert`: where the recording started.
    rtel_insert: Rtel,
}

/// `kdwrFast`: a fast mouse move (world units) for the place tool's orientation.
const KDWR_FAST: Brs = 3 * ONE;
/// `krOriWeightMin`: the orientation weight of a slow move (`BR_SCALAR(0.1)`).
const KR_ORI_WEIGHT_MIN: Brs = 6553;
/// `krAngleMin`, `krAngleMax`: the angular changes that bound the place tool's speed.
const KR_ANGLE_MIN: Brs = 6553;
const KR_ANGLE_MAX: Brs = 26214;

/// `_BraAvgAngle`: `w1 * a1 + (1 - w1) * a2`, across 0 the short way.
fn avg_angle(a1: u16, a2: u16, w1: Brs) -> u16 {
    let (r1, r2) = (i32::from(a1), i32::from(a2));
    let w2 = ONE.wrapping_sub(w1);
    let mut t: Brs = 0;
    if r1.wrapping_sub(r2).wrapping_abs() > ONE / 2 {
        t = t.wrapping_add(if r2 > r1 { w1 } else { w2 });
    }
    t = t.wrapping_add(fixed::mul(r1, w1));
    t = t.wrapping_add(fixed::mul(r2, w2));
    if t > ONE {
        t &= ONE - 1;
    }
    t as u16
}

/// `kdwrMax`: a large distance.
const DWR_MAX: Brs = 32767 << 16;

/// What one [`ActorPlay::record_move`] did (`*pfStepFrm`, `*pfStepRte`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RecordStep {
    /// The scene went on by a frame.
    pub frame: bool,
    /// A route node was added.
    pub route: bool,
}

/// What [`ActorPlay::move_route`] moves (`FMoveRoute`'s `grfmaf`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveScope {
    /// From this frame on, in this subroute: an `aetMove` event.
    FromHere,
    /// The whole subroute (`fmafEntireSubrte`): the `Add` event's offset.
    Subroute,
    /// Every subroute (`fmafEntireScene`): the actor's origin (`_dxyzFullRte`).
    Scene,
}

impl ActorPlay {
    /// `_FGetDwrRecord`: the recording step, the current cel's distance times the size.
    pub fn record_step(&self) -> Option<Brs> {
        let d = self.dwr_actn_cel(self.anid_cur, self.celn_cur)?;
        Some(fixed::mul(d, self.xfrm.scale_step))
    }

    /// Whether a path is being recorded (`FIsModeRecord`).
    pub fn is_recording(&self) -> bool {
        self.mode_record
    }

    /// Where the actor is, in world coordinates (`_xyzCur` + `_dxyzRte`).
    pub fn route_position(&self) -> Xyz {
        self.xyz_cur.plus(self.dxyz_rte)
    }

    /// The route node the actor is at or after (`_rtelCur.irpt`), in world
    /// coordinates.
    pub fn node_position(&self) -> Xyz {
        self.rpt(self.rtel_cur.irpt).xyz.plus(self.dxyz_rte)
    }

    /// `SetTsInsert`: the time of the mouse press.
    pub fn set_ts_insert(&mut self, ts: u32) {
        self.rec.ts_insert = ts;
    }

    /// `FIsRecordValid`: has the mouse moved far enough (`d`, the world motion since
    /// the press) or been down long enough to record rather than motion fill?
    pub fn is_record_valid(&self, d: Xyz, ts: u32) -> bool {
        if self.mode_record {
            return true;
        }
        let dwr = brfixed::length3(d.x, d.y, d.z);
        !(dwr < RECORD_START_DISTANCE && ts.wrapping_sub(self.rec.ts_insert) < RECORD_HOLD_MS)
    }

    /// `FBeginRecord(fReplace = fTrue)`: start recording at the current location (a
    /// node is inserted there if the actor is between two). The caller then deletes
    /// the rest of the subroute (`DeleteFwdCore(fFalse)`, see
    /// [`ActorPlay::delete_rest_of_subroute`]), as the Studio does.
    pub fn begin_record(&mut self, sink: &mut dyn ActorSink) -> Result<()> {
        self.begin_record_mode(true, sink)
    }

    /// `FBeginRecord(fReplace)`: with `replace` false (re-recording, the Studio's
    /// Ctrl+Shift press) the rest of the subroute stays and [`ActorPlay::end_record_mode`]
    /// joins the new path to it at the nearest later node (`_fRejoin`); a recording from
    /// the end of a subroute has nothing to join. A one-node stub that left the stage
    /// next (`Rem` at the next node) loses that node and its `Rem` and is not rejoined.
    pub fn begin_record_mode(&mut self, replace: bool, sink: &mut dyn ActorSink) -> Result<()> {
        self.check_on_stage()?;
        if self.record_step().is_none_or(|d| d <= 0) {
            return Err(Error::invalid(format!(
                "action {} of {} does not move",
                self.anid_cur,
                self.body.name()
            )));
        }
        let mut rpt = self.rpt(self.rtel_cur.irpt);
        self.rec.path_inserted = false;
        // Do not rejoin to a one point offstage stub.
        self.rec.rejoin = !replace && rpt.dwr != 0;
        if self.rec.rejoin {
            let irpt_next = self.rtel_cur.irpt + 1;
            let mut iaev = self.iaev_cur;
            while iaev < self.events.len() {
                if irpt_next < self.events[iaev].rtel.irpt {
                    break;
                }
                if self.events[iaev].aet == AET_REM {
                    self.rec.rejoin = false;
                    self.remove_aev(iaev);
                    let cur = self.iaev_cur;
                    self.adjust_aev_for_rte_del(irpt_next, cur);
                    if let Ok(i) = usize::try_from(irpt_next)
                        && i < self.route.len()
                    {
                        self.route.remove(i);
                    }
                    continue;
                }
                iaev += 1;
            }
        }
        // Recording must go on from the current point: insert it.
        if self.rtel_cur.offset != 0 {
            let dwr_cur = self.rtel_cur.offset;
            rpt.xyz = self.xyz_from_rtel(&self.rtel_cur);
            self.rtel_cur.irpt += 1;
            self.rtel_cur.offset = 0;
            self.rtel_cur.dnfrm = 0;
            let irpt = self.rtel_cur.irpt;
            self.insert_rpt(irpt as usize, rpt, dwr_cur);
            self.xyz_cur = self.xyz_from_rtel(&self.rtel_cur);
            self.adjust_aev_for_rte_ins(irpt, 0);
        }
        // The gaps between this subroute and the later ones.
        self.rec.dnfrm_gap = 0;
        if self.life_dirty {
            self.compute_lifetime(sink);
        }
        let mut closest = true;
        for iaev in self.iaev_cur..self.events.len() {
            if self.events[iaev].aet != AET_ADD {
                continue;
            }
            let nfrm_add = self.events[iaev].nfrm;
            let nfrm_prev = if closest {
                closest = false;
                self.nfrm_cur
            } else {
                self.events[iaev - 1].nfrm
            };
            self.rec.dnfrm_gap -= nfrm_add.wrapping_sub(nfrm_prev);
        }
        self.rec.rtel_insert = self.rtel_cur;
        self.mode_record = true;
        self.rec.dxyz_raw = Xyz::default();
        Ok(())
    }

    /// `DeleteFwdCore(fFalse)`: delete the rest of this subroute after this frame and
    /// end it here (`Freeze 1`, `Step 0`). Returns whether anything of the actor is
    /// left.
    pub fn delete_rest_of_subroute(&mut self, sink: &mut dyn ActorSink) -> bool {
        self.delete_fwd_core(false, None, sink)
    }

    /// `FRecordMove`: the mouse moved by `d` (world units) since the last node; `freeze`
    /// is `fmafFreeze` (Shift: the cel stays), `ground` `fmafGround`, `ts` the time in
    /// ms. When the smoothed motion reaches the recording step a node is added one step
    /// along it and the scene goes on a frame; when the mouse rests long enough the
    /// actor stands for a frame.
    pub fn record_move(
        &mut self,
        d: Xyz,
        freeze: bool,
        ground: bool,
        ts: u32,
        sink: &mut dyn ActorSink,
    ) -> Result<RecordStep> {
        let mut step = RecordStep::default();
        if !self.mode_record {
            return Ok(step);
        }
        let raw = d;
        // Smooth the raw mouse movement (BR_CONST_DIV truncates toward zero).
        let smooth = |r: Brs, v: Brs| r.wrapping_add(v.wrapping_mul(2)) / 3;
        let d = Xyz::new(
            smooth(self.rec.dxyz_raw.x, d.x),
            smooth(self.rec.dxyz_raw.y, d.y),
            smooth(self.rec.dxyz_raw.z, d.z),
        );
        if self.frozen && !freeze {
            self.add_freeze(false, sink);
        }
        if !self.frozen && freeze {
            self.add_freeze(true, sink);
        }
        let irpt = self.rtel_cur.irpt;
        let mut rpt_cur = self.rpt(irpt);
        let mouse = rpt_cur.xyz.plus(d);
        let dwr_mouse = brfixed::length3(d.x, d.y, d.z);
        let dwr_cur = self.record_step().filter(|&s| s > 0).ok_or_else(|| {
            Error::invalid(format!(
                "action {} of {} does not move",
                self.anid_cur,
                self.body.name()
            ))
        })?;
        if dwr_mouse < dwr_cur {
            if ts.wrapping_sub(self.rec.ts_insert) < RECORD_HOLD_MS {
                // Not far enough, not long enough.
                return Ok(step);
            }
            // Standing still.
            if self.dwr_step != 0 {
                self.set_step(0, sink);
            }
            self.rec.path_inserted = true;
            step.frame = true;
            let next = self.nfrm_cur + 1;
            self.goto_frame(next, sink);
            return Ok(step);
        }
        self.rec.ts_insert = ts;
        self.rec.dxyz_raw = raw;
        // A new node, one step along the motion.
        let fract = brfixed::brs_div(dwr_cur, dwr_mouse);
        let on_line = |p: Brs, q: Brs| fixed::mul(fract, q.wrapping_sub(p)).wrapping_add(p);
        let mut rpt_new = RoutePoint {
            xyz: Xyz::new(
                on_line(rpt_cur.xyz.x, mouse.x),
                on_line(rpt_cur.xyz.y, mouse.y),
                on_line(rpt_cur.xyz.z, mouse.z),
            ),
            dwr: 0,
        };
        // Coming down from above the ground stops at it (the dwr is kept, by design).
        if ground
            && rpt_cur.xyz.y.wrapping_add(self.dxyz_rte.y) >= 0
            && rpt_new.xyz.y.wrapping_add(self.dxyz_rte.y) < 0
        {
            rpt_new.xyz.y = self.dxyz_rte.y.wrapping_neg();
        }
        let at = (irpt + 1) as usize;
        self.route.insert(at.min(self.route.len()), rpt_new);
        if self.dwr_step != DWR_NIL {
            self.set_step(DWR_NIL, sink);
        }
        rpt_cur.dwr = dwr_cur;
        if let Some(r) = usize::try_from(irpt)
            .ok()
            .and_then(|i| self.route.get_mut(i))
        {
            *r = rpt_cur;
        }
        self.adjust_aev_for_rte_ins(irpt + 1, self.iaev_cur);
        self.rec.path_inserted = true;
        step.frame = true;
        step.route = true;
        self.rec.dnfrm_gap += 1;
        if self.rec.dnfrm_gap > 0 {
            self.nfrm_last += 1;
        }
        let next = self.nfrm_cur + 1;
        self.goto_frame(next, sink);
        Ok(step)
    }

    /// `FEndRecord(fReplace = fTrue)` (mouse up): a recording ends the subroute here
    /// (`Freeze 1`, `Step 0`); a press that never became a recording (motion fill)
    /// puts back the end-of-path freeze if the actor is at the end of its subroute.
    pub fn end_record(&mut self, sink: &mut dyn ActorSink) {
        self.end_record_mode(true, sink)
    }

    /// `FEndRecord(fReplace)`. Re-recording (`replace` false) that rejoins
    /// (`_fRejoin`, see [`ActorPlay::begin_record_mode`]) links the last recorded node
    /// to the old node nearest to where the actor is now (later in the subroute), moves
    /// the old path's events from where the recording started up to that node onto it
    /// (`Actn`, `Tweak`, `Freeze`, `Step` and `Rem` events there are deleted), deletes
    /// the old nodes in between and fills the action forward (`_PrepActnFill`).
    /// Without a node to join (`BUG1961`), the events up to the next subroute move to
    /// the frame after the recording's end, which ends the subroute (`Freeze 1`,
    /// `Step 0`).
    pub fn end_record_mode(&mut self, replace: bool, sink: &mut dyn ActorSink) {
        let iaev_join_first = self.iaev_cur;
        if self.mode_record && (!self.on_stage || replace) {
            let cur = self.iaev_cur;
            self.delete_fwd_core_raw(false, Some(cur));
            self.add_freeze(true, sink);
            self.set_step(0, sink);
        } else if !self.mode_record || !self.rec.path_inserted || !self.on_stage {
            // Motion fill: FSetAction removed the end-of-path freeze.
            if self.is_done_aev_sub(self.iaev_cur, self.rtel_cur) {
                self.add_freeze(true, sink);
            }
        } else {
            self.rejoin(replace, iaev_join_first, sink);
        }
        self.life_dirty = true;
        // BUG1973
        self.rec.rejoin = false;
        self.mode_record = false;
    }

    /// The rejoining half of `FEndRecord`.
    fn rejoin(&mut self, replace: bool, iaev_join_first: usize, sink: &mut dyn ActorSink) {
        // On !fReplace, force continuation to the remainder of the route.
        if self.dwr_step == 0 {
            self.set_step(DWR_NIL, sink);
        }
        let mut rtel_join = self.rtel_cur;
        let rejoin = self.rec.rejoin && self.rtel_cur.irpt + 1 < self.route.len() as i32;
        if !rejoin {
            // The events at later times of this point: the join is a frame ahead.
            rtel_join.dnfrm = 1;
        } else {
            let mut irpt_lim = self.route.len() as i32;
            if let Some(e) = self.events[self.iaev_cur..]
                .iter()
                .find(|e| e.aet == AET_ADD)
            {
                irpt_lim = e.rtel.irpt;
            }
            // The join node: the nearest one later in this subroute.
            rtel_join = Rtel {
                irpt: self.rtel_cur.irpt + 1,
                offset: 0,
                dnfrm: 0,
            };
            let mut dwr_min = DWR_MAX;
            let xyz = self.xyz_cur;
            let dist = |p: Xyz| {
                brfixed::length3(
                    xyz.x.wrapping_sub(p.x),
                    xyz.y.wrapping_sub(p.y),
                    xyz.z.wrapping_sub(p.z),
                )
            };
            for irpt in self.rtel_cur.irpt + 1..irpt_lim {
                let rpt = self.rpt(irpt);
                let dwr = dist(rpt.xyz);
                if dwr < dwr_min {
                    dwr_min = dwr;
                    rtel_join.irpt = irpt;
                }
                // Do not join across subroutes.
                if rpt.dwr == 0 {
                    break;
                }
            }
            // The last recorded node leads to the join node (never 0: that would end
            // the path).
            let join = self.rpt(rtel_join.irpt).xyz;
            let mut dwr = dist(join);
            if dwr == 0 {
                dwr = R_EPS;
            }
            if let Some(r) = usize::try_from(self.rtel_cur.irpt)
                .ok()
                .and_then(|i| self.route.get_mut(i))
            {
                r.dwr = dwr;
            }
        }
        // Move the displaced events to the join point; delete intervening action,
        // tweak, freeze, step and rem events.
        let mut iaev = self.iaev_cur;
        while iaev < self.events.len() {
            let e = &self.events[iaev];
            // BUG1961: gather events up to but not beyond the next add event.
            if e.aet == AET_ADD || (rejoin && e.rtel >= rtel_join) {
                break;
            }
            if e.rtel > self.rec.rtel_insert {
                if matches!(
                    e.aet,
                    AET_TWEAK | AET_STEP | AET_REM | AET_ACTN | AET_FREEZE
                ) {
                    self.remove_aev(iaev);
                    continue;
                }
                self.events[iaev].rtel = rtel_join;
                let new = self.merge_aev(iaev_join_first, iaev);
                if new < iaev {
                    continue;
                }
            }
            iaev += 1;
        }
        if rejoin {
            // Delete the path before the join point.
            let mut irpt = rtel_join.irpt - 1;
            while irpt > self.rtel_cur.irpt {
                let cur = self.iaev_cur;
                self.adjust_aev_for_rte_del(irpt, cur);
                self.route.remove(irpt as usize);
                irpt -= 1;
            }
            // Spec: an action fill forward.
            let anid = self.anid_cur;
            self.prep_actn_fill(
                iaev_join_first,
                anid,
                anid,
                faet(AET_TWEAK) | faet(AET_FREEZE) | faet(AET_ACTN),
            );
        }
        // BUG1961
        if !replace && !rejoin {
            self.add_freeze(true, sink);
            self.set_step(0, sink);
        }
    }

    /// The record tool's Ctrl (`_fCyclingCels`): `FSetActionCore` with the current
    /// action and the next cel; `freeze` is Shift without Ctrl (so false while
    /// cycling).
    pub fn cycle_cel(
        &mut self,
        freeze: bool,
        sounds: &dyn EditLookup,
        sink: &mut dyn ActorSink,
    ) -> Result<()> {
        let (anid, cel) = (self.anid_cur, self.celn_cur.wrapping_add(1));
        self.set_action(anid, cel, freeze, sounds, sink)
    }

    /// `FTweakRoute`: show the actor moved by `d` from where it is, at this route
    /// location only (`aetTweak`); `ground` keeps it from going below the floor.
    pub fn tweak_route(&mut self, d: Xyz, ground: bool, sink: &mut dyn ActorSink) -> Result<()> {
        self.check_on_stage()?;
        let mut xyz = self.xyz_cur.plus(d);
        if ground
            && self.xyz_cur.y.wrapping_add(self.dxyz_rte.y) >= 0
            && xyz.y.wrapping_add(self.dxyz_rte.y) < 0
        {
            xyz.y = self.dxyz_rte.y.wrapping_neg();
        }
        self.add_do_aev(ActorEventKind::Tweak(xyz), sink);
        self.position_body(xyz);
        Ok(())
    }

    /// `FMoveRoute` (the Compose tool, and with `orient` the place tool's
    /// `fmafOrient`): translate the path by `d`. Returns whether it moved.
    ///
    /// With `orient` the actor also turns towards the motion: the path orientation is
    /// backed out of the current matrix, the motion's direction (`_ApplyRotFromVec`)
    /// is averaged into the `Add` event's angles (`SetAddOrient`, weighted by the
    /// motion's length over `kdwrFast`), the motion is shortened in inverse proportion
    /// to how far the actor turned (`krAngleMin`..`krAngleMax`), and this frame's
    /// rotations take the new orientation (`RotH` events get the matrix; a `RotF` adds
    /// one). It is only used at the subroute's first frame (the place tool), as the
    /// original asserts; 3-D text is not turned.
    pub fn move_route_orient(
        &mut self,
        d: Xyz,
        scope: MoveScope,
        ground: bool,
        orient: bool,
        sink: &mut dyn ActorSink,
    ) -> Result<bool> {
        if !orient || d == Xyz::default() {
            return self.move_route(d, scope, ground, sink);
        }
        self.check_on_stage()?;
        let add = self.iaev_add_cur.expect("checked on stage");
        if self.events[add].nfrm != self.nfrm_cur {
            return Err(Error::invalid(format!(
                "actor {} can only be placed (moved with orientation) at the frame it \
                 entered ({}), not at frame {}",
                self.arid, self.events[add].nfrm, self.nfrm_cur
            )));
        }
        self.move_route_core(d, scope, ground, true, sink)
    }

    /// `FMoveRoute` (the Compose tool, without `fmafOrient`): translate the path by `d`.
    /// Returns whether it moved.
    pub fn move_route(
        &mut self,
        d: Xyz,
        scope: MoveScope,
        ground: bool,
        sink: &mut dyn ActorSink,
    ) -> Result<bool> {
        if d == Xyz::default() {
            return Ok(false);
        }
        if scope != MoveScope::Scene {
            self.check_on_stage()?;
        }
        self.move_route_core(d, scope, ground, false, sink)
    }

    /// `_ApplyRotFromVec(&dxyz, pvNil, &xa, &ya, &za, &grfbra)` as `FMoveRoute` calls
    /// it: the yaw and the rotations it found (`fbraRotateY`, `fbraRotateX`). `*pxa`
    /// gets the pitch (or the yaw), then 0: the original stores `aZero` through `pxa`
    /// where it meant `pza`, so the pitch is never used and `za` is left as it was
    /// (uninitialised in `FMoveRoute`; no `fbraRotateZ` is ever set, so only the speed
    /// sees it, and here it is the `Add` event's: no change).
    fn rot_angles_from_vec(&self, v: Xyz) -> (u16, u16, u32) {
        let dwr = fixed::abs_max3(v.x, v.y, v.z).wrapping_add(ONE);
        let rx = fixed::div(v.x, dwr);
        let rz = fixed::div(v.z, dwr);
        let frac = |r: Brs| (r / 2) as i16;
        let mut grfbra = 0;
        let mut ya = 0;
        if self.grfactn & FACTN_ROTATE_Y != 0 && (v.x != 0 || v.z != 0) {
            ya = bm::atan2(i32::from(frac(rx)), i32::from(frac(rz)));
            grfbra |= FACTN_ROTATE_Y;
        }
        if self.grfactn & FACTN_ROTATE_X != 0 && v.y != 0 {
            grfbra |= FACTN_ROTATE_X;
        }
        (0, ya, grfbra)
    }

    /// `SetAddOrient` with a motion: the `Add` event's angles move towards `new` by a
    /// weight of the motion's length over `kdwrFast` (at least `krOriWeightMin`).
    fn set_add_orient_weighted(&mut self, new: [u16; 3], grfbra: u32, d: Xyz) {
        let add = self.iaev_add_cur.expect("on stage");
        let ActorEventKind::Add {
            offset,
            mut rotation,
        } = self.events[add].kind
        else {
            return;
        };
        let dwr = brfixed::length3(d.x, d.y, d.z);
        let w = lw_bound(brfixed::brs_div(dwr, KDWR_FAST), KR_ORI_WEIGHT_MIN, ONE);
        for (i, bit) in [FACTN_ROTATE_X, FACTN_ROTATE_Y, FACTN_ROTATE_Z]
            .into_iter()
            .enumerate()
        {
            if grfbra & bit != 0 {
                rotation[i] = avg_angle(new[i], rotation[i], w);
            }
        }
        self.put_var(add, ActorEventKind::Add { offset, rotation });
        self.xfrm.path = rotation;
    }

    fn move_route_core(
        &mut self,
        mut d: Xyz,
        scope: MoveScope,
        ground: bool,
        orient: bool,
        sink: &mut dyn ActorSink,
    ) -> Result<bool> {
        let yr_cur_old = self.xyz_cur.y.wrapping_add(self.dxyz_rte.y);
        if ground && yr_cur_old >= 0 && d.y.wrapping_add(yr_cur_old) < 0 {
            d.y = yr_cur_old.wrapping_neg();
        }
        if orient && !self.is_text() {
            // Back the path orientation out of the current matrix.
            let mut m = self.xfrm.cur_fx;
            let [px, py, pz] = self.xfrm.path;
            if pz != 0 {
                m = bm::post_rotate_z(&m, pz.wrapping_neg());
            }
            if py != 0 {
                m = bm::post_rotate_y(&m, py.wrapping_neg());
            }
            if px != 0 {
                m = bm::post_rotate_x(&m, px.wrapping_neg());
            }
            let add = self.iaev_add_cur.expect("checked on stage");
            let old = match self.events[add].kind {
                ActorEventKind::Add { rotation, .. } => rotation,
                _ => [0; 3],
            };
            let (xa, ya, grfbra) = self.rot_angles_from_vec(d);
            let za = old[2];
            self.set_add_orient_weighted([xa, ya, za], grfbra, d);
            // Speed inversely proportional to the angular change.
            let now = match self.events[add].kind {
                ActorEventKind::Add { rotation, .. } => rotation,
                _ => [0; 3],
            };
            let change = |a1: u16, a2: u16| {
                let (mut r1, mut r2) = (i32::from(a1), i32::from(a2));
                let dr = r1.wrapping_sub(r2).wrapping_abs();
                if dr > ONE / 2 {
                    if r2 > r1 {
                        r1 = r1.wrapping_add(ONE);
                    } else {
                        r2 = r2.wrapping_add(ONE);
                    }
                    return r1.wrapping_sub(r2).wrapping_abs();
                }
                dr
            };
            let dwra = brfixed::length3(change(xa, now[0]), change(ya, now[1]), change(za, now[2]));
            let dwra = lw_bound(dwra, KR_ANGLE_MIN, KR_ANGLE_MAX);
            let dwra = brfixed::brs_div(brfixed::rcp(dwra), brfixed::rcp(KR_ANGLE_MIN));
            d = Xyz::new(
                fixed::mul(d.x, dwra),
                fixed::mul(d.y, dwra),
                fixed::mul(d.z, dwra),
            );
            // _LoadAddOrien(&aevadd, fTrue): bmat34Cur holds the full rotation.
            m = bm::post_rotate_x(&m, now[0]);
            m = bm::post_rotate_y(&m, now[1]);
            m = bm::post_rotate_z(&m, now[2]);
            self.xfrm.cur_fx = m;
            self.xfrm.path = now;
            // Every rotate event of this frame takes it.
            let mut iaev = add + 1;
            while iaev < self.iaev_cur {
                match self.events[iaev].aet {
                    AET_ROTH => self.put_var(iaev, ActorEventKind::RotateHold(fixed_of(&m))),
                    AET_ROTF => {
                        self.add_do_aev(ActorEventKind::RotateHold(fixed_of(&m)), sink);
                    }
                    _ => {}
                }
                iaev += 1;
            }
        }
        match scope {
            MoveScope::Scene => self.dxyz_full_rte = self.dxyz_full_rte.plus(d),
            MoveScope::FromHere => self.add_do_aev(ActorEventKind::Move(d), sink),
            MoveScope::Subroute => {
                let add = self.iaev_add_cur.expect("checked on stage");
                self.dxyz_sub_rte = self.dxyz_sub_rte.plus(d);
                if let ActorEventKind::Add { offset, rotation } = self.events[add].kind {
                    let offset = offset.plus(d);
                    self.put_var(add, ActorEventKind::Add { offset, rotation });
                }
            }
        }
        self.update_xyz_rte();
        let moved = d != Xyz::default();
        if moved {
            let xyz = self.xyz_cur;
            self.position_body(xyz);
        }
        Ok(moved)
    }
}

// ---- clipboard ----------------------------------------------------------------------
//
// `ACTREDIT.CPP`: `FCopy`, `FCopyRte`, `FPaste`, `FPasteRte` (`ACLP`, the actor
// clipboard object). The clipboard actor is a plain `ActorFile`: route, events (their
// `nfrm` as they were; pasting recomputes the lifetime) and no origin.

impl ActorPlay {
    /// `ACTR::FCopy`: the actor from this frame to the end of this subroute (or, with
    /// `entire_scene`, of the scene). The events of this subroute before the frame are
    /// gathered at the start and merged (`Actn` on the current cel; sounds of this
    /// frame and the current action's motion-matched ones; tweaks and held rotations of
    /// this frame; no `Rem`); the later ones keep their places, relative to the
    /// current point, which becomes the first node. The first node is the current
    /// node with the distance left to the next (`FCopy` takes the node's position even
    /// between nodes, as the original does).
    pub fn copy_actor(&self, entire_scene: bool) -> Result<ActorFile> {
        self.check_on_stage()?;
        let add = self.iaev_add_cur.expect("checked on stage");
        let cur = self.rtel_cur;
        let mut rpt = self.rpt(cur.irpt);
        let dwr_old = rpt.dwr;
        rpt.dwr = dwr_old.wrapping_sub(cur.offset);
        let mut c = ActorPlay::new_actor(self.body.clone(), 0, self.arid);
        let push = |c: &mut ActorPlay, e: &Ev, rtel: Rtel, kind: ActorEventKind| {
            let at = c.events.len();
            let seq = c.next_seq;
            c.next_seq += 1;
            c.insert_aev(
                at,
                Ev {
                    aet: e.aet,
                    nfrm: e.nfrm,
                    rtel,
                    kind,
                    seq,
                },
                false,
            );
            at
        };
        // The earlier events of this subroute, at the start.
        for iaev in add..self.iaev_cur {
            let e = &self.events[iaev];
            let mut kind = e.kind.clone();
            match e.aet {
                AET_ACTN => {
                    if let ActorEventKind::Action { anid, .. } = kind {
                        kind = ActorEventKind::Action {
                            anid,
                            cel: self.celn_cur,
                        };
                    }
                }
                AET_ADD | AET_COST | AET_PULL | AET_SIZE | AET_ROTF | AET_FREEZE | AET_STEP
                | AET_MOVE => {}
                AET_SND => {
                    let ActorEventKind::Sound(s) = &e.kind else {
                        continue;
                    };
                    let this_frame = s.cel == SMM_NIL && iaev >= self.iaev_frm_min;
                    let current_mm =
                        self.iaev_actn_cur.is_some_and(|a| iaev > a) && s.cel != SMM_NIL;
                    if !this_frame && !current_mm {
                        continue;
                    }
                }
                // BUG1950 is not defined: this frame's.
                AET_TWEAK | AET_ROTH => {
                    if iaev < self.iaev_frm_min {
                        continue;
                    }
                }
                _ => continue,
            }
            let at = push(&mut c, e, Rtel::default(), kind);
            c.merge_aev(0, at);
        }
        // The rest, relative to the current point.
        for e in &self.events[self.iaev_cur..] {
            if !entire_scene && e.aet == AET_ADD && !c.events.is_empty() {
                break;
            }
            let mut r = e.rtel;
            r.irpt -= cur.irpt;
            if r.irpt == 0 {
                if r.offset == cur.offset {
                    r.offset = 0;
                    r.dnfrm = if r.dnfrm < cur.dnfrm {
                        0
                    } else {
                        r.dnfrm - cur.dnfrm
                    };
                } else if rpt.dwr == 0 {
                    r.offset = 0;
                } else {
                    r.offset = r.offset.wrapping_sub(cur.offset);
                }
            }
            push(&mut c, e, r, e.kind.clone());
        }
        // The route: the point we are at, then the rest of the subroute (or route).
        let n = self.route.len() as i32;
        let mut route = vec![rpt];
        if cur.irpt + 1 < n {
            let mut lim = n;
            if !entire_scene {
                for irpt in cur.irpt..n {
                    if self.rpt(irpt).dwr == 0 {
                        lim = irpt + 1;
                        break;
                    }
                }
            }
            route.extend((cur.irpt + 1..lim).map(|i| self.rpt(i)));
        } else {
            route[0].dwr = 0;
        }
        let first = c.events.first().map_or(self.nfrm_first, |e| e.nfrm);
        Ok(ActorFile {
            chid: 0,
            cno: mm_core::ChunkNumber(0),
            arid: self.arid,
            origin: Xyz::default(),
            first_frame: first,
            last_frame: None,
            template: self.body.tag,
            route,
            events: c
                .events
                .iter()
                .map(|e| ActorEvent {
                    frame: e.nfrm,
                    rtel: e.rtel,
                    kind: e.kind.clone(),
                })
                .collect(),
        })
    }

    /// `ACTR::FCopyRte`: the route from the current point (a node there, its distance
    /// to the next node) to the end of this subroute, or of every subroute with
    /// `entire_scene`.
    pub fn copy_route(&self, entire_scene: bool) -> Result<Vec<RoutePoint>> {
        self.check_on_stage()?;
        let cur = self.rtel_cur;
        let node = self.rpt(cur.irpt);
        let n = self.route.len() as i32;
        let mut rpt = RoutePoint {
            xyz: self.xyz_from_rtel(&cur),
            dwr: 0,
        };
        if cur.offset == 0 {
            rpt.dwr = node.dwr;
        } else if node.dwr > 0 && cur.irpt < n - 1 {
            let next = self.rpt(cur.irpt + 1).xyz;
            rpt.dwr = brfixed::length3(
                next.x.wrapping_sub(rpt.xyz.x),
                next.y.wrapping_sub(rpt.xyz.y),
                next.z.wrapping_sub(rpt.xyz.z),
            );
            if rpt.dwr == 0 {
                rpt.dwr = R_EPS;
            }
        }
        let mut out = vec![rpt];
        if !entire_scene && rpt.dwr == 0 {
            return Ok(out);
        }
        let mut lim = n;
        if !entire_scene {
            for irpt in cur.irpt + 1..n {
                if self.rpt(irpt).dwr == 0 {
                    lim = irpt + 1;
                    break;
                }
            }
        }
        for irpt in cur.irpt + 1..lim {
            let r = self.rpt(irpt);
            out.push(r);
            if !entire_scene && r.dwr == 0 {
                break;
            }
        }
        Ok(out)
    }

    /// `ACTR::FPaste` + `SCEN::FPasteActrCore`: a copied actor (`clip`, from
    /// [`ActorPlay::copy_actor`]) enters at `frame`, at the placement point
    /// (`_GetNewOrigin`; the whole path is moved so that its first node is there),
    /// with arid `arid`. 3-D text turns to face the camera. The lifetime is recomputed.
    pub fn paste_actor(
        body: std::sync::Arc<crate::load::Body>,
        index: usize,
        clip: &ActorFile,
        arid: i32,
        frame: i32,
        place: &Placement,
        sink: &mut dyn ActorSink,
    ) -> Result<ActorPlay> {
        let Some(ActorEventKind::Add { offset, .. }) = clip.events.first().map(|e| &e.kind) else {
            return Err(Error::invalid("nothing to paste: the copy has no entrance"));
        };
        let offset = *offset;
        if clip.route.is_empty() {
            return Err(Error::invalid("nothing to paste: the copy has no path"));
        }
        let mut af = clip.clone();
        af.arid = arid;
        af.origin = Xyz::default();
        af.first_frame = frame;
        af.last_frame = None;
        let mut a = ActorPlay::new(body, index, &af);
        a.check_route()?;
        a.nfrm_first = frame;
        a.life_dirty = true;
        a.nfrm_cur = frame - 1;
        let xyz = a.new_origin(place);
        let dnfrm = a.events[0].nfrm.wrapping_sub(frame);
        let r0 = a.route[0].xyz;
        a.dxyz_sub_rte = Xyz::default();
        a.dxyz_full_rte = Xyz::new(
            xyz.x.wrapping_sub(r0.x).wrapping_sub(offset.x),
            xyz.y.wrapping_sub(r0.y).wrapping_sub(offset.y),
            xyz.z.wrapping_sub(r0.z).wrapping_sub(offset.z),
        );
        for e in &mut a.events {
            e.nfrm = e.nfrm.wrapping_sub(dnfrm);
        }
        // Rotate 3-D text to face the camera.
        if a.is_text()
            && let ActorEventKind::Add { offset, rotation } = a.events[0].kind
        {
            let rotation = [rotation[0], place.yaw, rotation[2]];
            a.put_var(0, ActorEventKind::Add { offset, rotation });
        }
        a.update_xyz_rte();
        a.compute_lifetime(sink);
        a.set_state_rewound();
        a.goto_frame(frame, sink);
        Ok(a)
    }

    /// `ACTR::FPasteRte`: the copied route (`route`, from [`ActorPlay::copy_route`])
    /// replaces the rest of this subroute from the current point (a node is inserted
    /// there if the actor is between two), moved to start here; the events of the
    /// replaced part go, the actor walks on (`Step kdwrNil`) and the new end gets
    /// `Freeze 1`, `Step 0`.
    pub fn paste_route(&mut self, route: &[RoutePoint], sink: &mut dyn ActorSink) -> Result<()> {
        self.check_on_stage()?;
        let crpt_new = route.len() as i32 - 1;
        if crpt_new <= 0 {
            return Err(Error::invalid(
                "nothing to paste: the copied path has one point",
            ));
        }
        let mut rpt_cur = RoutePoint {
            xyz: self.xyz_from_rtel(&self.rtel_cur),
            dwr: 0,
        };
        if self.rtel_cur.offset != 0 {
            let dwr_cur = self.rtel_cur.offset;
            self.rtel_cur.irpt += 1;
            self.rtel_cur.offset = 0;
            self.rtel_cur.dnfrm = 0;
            let irpt = self.rtel_cur.irpt;
            self.insert_rpt(irpt as usize, rpt_cur, dwr_cur);
            self.xyz_cur = self.xyz_from_rtel(&self.rtel_cur);
            self.adjust_aev_for_rte_ins(irpt, 0);
        }
        let cur = self.rtel_cur.irpt;
        // Delete to the end of this subroute.
        let mut crpt_del = 0;
        for irpt in cur + 1..self.route.len() as i32 {
            crpt_del += 1;
            if self.rpt(irpt).dwr == 0 {
                break;
            }
        }
        if crpt_del > 0 {
            let at = cur as usize;
            self.route.drain(at..at + crpt_del as usize);
        }
        // The events to the end of the subroute go; later ones move.
        let mut iaev = self.iaev_cur;
        while iaev < self.events.len() {
            if self.events[iaev].rtel.irpt > cur + crpt_del {
                self.events[iaev].rtel.irpt += crpt_new - crpt_del;
                iaev += 1;
            } else {
                self.remove_aev(iaev);
            }
        }
        // The new route, moved to start here.
        let d = Xyz::new(
            rpt_cur.xyz.x.wrapping_sub(route[0].xyz.x),
            rpt_cur.xyz.y.wrapping_sub(route[0].xyz.y),
            rpt_cur.xyz.z.wrapping_sub(route[0].xyz.z),
        );
        for (k, r) in route.iter().enumerate().skip(1) {
            let at = (cur as usize + k).min(self.route.len());
            self.route.insert(
                at,
                RoutePoint {
                    xyz: r.xyz.plus(d),
                    dwr: r.dwr,
                },
            );
        }
        let next = self.rpt(cur + 1).xyz;
        rpt_cur.dwr = brfixed::length3(
            next.x.wrapping_sub(rpt_cur.xyz.x),
            next.y.wrapping_sub(rpt_cur.xyz.y),
            next.z.wrapping_sub(rpt_cur.xyz.z),
        );
        if rpt_cur.dwr == 0 {
            rpt_cur.dwr = R_EPS;
        }
        if cur as usize >= self.route.len() {
            self.route.push(rpt_cur);
        } else {
            self.route[cur as usize] = rpt_cur;
        }
        // Force continuation onto the newly pasted path.
        self.set_step(DWR_NIL, sink);
        // The new end of the path.
        let rtel = Rtel {
            irpt: cur + crpt_new,
            offset: 0,
            dnfrm: 0,
        };
        for kind in [ActorEventKind::Freeze(true), ActorEventKind::Step(0)] {
            let mut ev = self.ev(kind);
            ev.rtel = rtel;
            let at = self.iaev_cur;
            self.insert_aev(at, ev, true);
        }
        self.life_dirty = true;
        let xyz = self.xyz_cur;
        self.position_body(xyz);
        Ok(())
    }
}

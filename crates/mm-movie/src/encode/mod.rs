//! Encoding movie structures: the inverse of [`crate::file`], [`crate::text`],
//! [`crate::sound`] and [`crate::tdt`], producing the bytes 3D Movie Maker 1.0 writes.
//!
//! Every function takes a decoded structure and returns a chunk payload (or a GG entry)
//! laid out as the original writer lays it out (`SCEN::FWrite`, `ACTR::FWrite`,
//! `TBOX::FWrite`, `TXRD::FSaveToChunk`, `MVIE::FAutoSave`, `MSND`, `TDT::FWrite`). The
//! decoder and the encoder are tested against each other on every chunk of the sample
//! movies (`tests/codec_symmetry.rs`); see `docs/formats/movie.md`, "Encoding", for the
//! rules and the few stored bytes that carry no meaning and are written as zero:
//!
//! * `TAG.pcrf`, a run-time pointer (written 0; retail stores whatever was in memory);
//! * the 2 padding bytes at the end of `AEVADD` (retail: uninitialised stack memory);
//! * the padding that rounds GG entries to 4 bytes (`GG::FInsert` leaves it);
//! * `onn` in rich-text font arguments that [`RichTextRecord::from_rich_text`] builds: a
//!   run-time font number, remapped by name on load ([`RichTextRecord`] keeps the stored
//!   one).
//!
//! `ACTF.tagTmpl.cno` of a 3-D text actor is written as the number of its `TMPL` child,
//! which is what the decoder (like `ACTR::_FReadActor`) reports; a stored value that
//! went stale in an import is corrected, as retail corrects it when it saves.
//!
//! Start events' `SEV.nfrm` is uninitialised in retail too, but the decoder keeps the
//! stored value in [`SceneEvent::frame`], so it is written back as decoded; new start
//! events should use 0.
//!
//! [`Format`] gives the byte order and `osk` written in each structure's header: retail
//! (and [`Format::RETAIL`]) is little endian, `koskSbWin`.
//!
//! The functions do not panic. They fail only when a count or size does not fit the
//! 32-bit fields of the format, or a string can't be represented in its character set.

pub mod rtxt;

use mm_chunky::group::{Group, write_gg_with_layout, write_gl, write_gst};
use mm_content::Tag;
use mm_core::stn::{Osk, encode_st};
use mm_core::{ByteOrder, ByteWriter, Error, Result};
use mm_model::tmpl::TemplateHeader;

use crate::file::{
    ActorEvent, ActorEventKind, ActorFile, ActorSound, FixedMatrix, MovieHeader, NFRM_INVALID,
    RollCallEntry, RoutePoint, SceneEvent, SceneEventKind, SceneFile, TextBoxFile, Transition,
    Wait, Xyz,
};
use crate::sound::SoundInfo;
use crate::tdt::TdtInfo;

pub use rtxt::{FontArg, Mpe, PropArg, RichTextRecord, RtxtChunks};

/// Size of `SEV`, the fixed part of scene events.
pub const SEV_SIZE: usize = 8;
/// Size of `AEV`, the fixed part of actor events.
pub const AEV_SIZE: usize = 20;
/// Size of a route node (`RPT`).
pub const RPT_SIZE: usize = 16;
/// Size of `SCENH`.
pub const SCENH_SIZE: usize = 16;
/// Size of `ACTF` (with `nfrmLast`).
pub const ACTF_SIZE: usize = 44;
/// Size of `TBOXH`.
pub const TBOXH_SIZE: usize = 36;
/// Size of `MSNDF`.
pub const MSNDF_SIZE: usize = 16;
/// Size of `TDTF`.
pub const TDTF_SIZE: usize = 24;
/// Size of `TMPLF`.
pub const TMPLF_SIZE: usize = 16;
/// Size of `MFP`.
pub const MFP_SIZE: usize = 8;
/// Size of `MACTR`, the extra data of a roll-call entry.
pub const MACTR_SIZE: usize = 28;
/// Size of `TAGC` (`chid` + `TAG`) in scene sound events.
pub const TAGC_SIZE: usize = 20;
/// Size of a `TAG` on file.
pub const TAG_SIZE: usize = Tag::SIZE;

/// `koskSbWin`, what the Windows build writes as `koskCur`.
pub const OSK_WIN: u16 = 0x0303;

/// Byte order and `osk` written in structure headers (`kboCur`, `koskCur`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Format {
    pub order: ByteOrder,
    pub osk: u16,
}

impl Format {
    /// What 3D Movie Maker 1.0 for Windows writes: little endian, `koskSbWin`.
    pub const RETAIL: Format = Format {
        order: ByteOrder::Little,
        osk: OSK_WIN,
    };

    fn writer(self, cap: usize) -> ByteWriter {
        ByteWriter::with_capacity(self.order, cap)
    }

    /// A writer that has the `bo` and `osk` shorts already written.
    fn header(self, cap: usize) -> ByteWriter {
        let mut w = self.writer(cap);
        w.bytes(&self.order.bo_bytes()).u16(self.osk);
        w
    }

    fn string_osk(self) -> Result<Osk> {
        Osk::from_u16(self.osk)
            .ok_or_else(|| Error::invalid(format!("unknown osk {:#06x}", self.osk)))
    }
}

impl Default for Format {
    fn default() -> Self {
        Format::RETAIL
    }
}

fn fixed<const N: usize>(w: ByteWriter) -> [u8; N] {
    let v = w.into_vec();
    let mut out = [0u8; N];
    let n = v.len().min(N);
    out[..n].copy_from_slice(&v[..n]);
    debug_assert_eq!(v.len(), N);
    out
}

fn flag(b: bool) -> i32 {
    i32::from(b)
}

// ---------------------------------------------------------------------------
// Raw values of decoded enums
// ---------------------------------------------------------------------------

impl Transition {
    /// The stored `TRANS` value (inverse of [`Transition::from_raw`]).
    pub fn raw(self) -> i32 {
        match self {
            Transition::None => -1,
            Transition::Cut => 0,
            Transition::FadeToBlack => 1,
            Transition::FadeToWhite => 2,
            Transition::Dissolve => 3,
            Transition::Black => 4,
            Transition::Other(v) => v,
        }
    }
}

impl Wait {
    /// The stored `SEVP {wit, dts}`. Only [`Wait::ForTime`] means its duration; the
    /// others keep the `dts` they were read with (0 from the Studio, `SCEN::FPauseCore`).
    pub fn raw(self) -> (i32, i32) {
        match self {
            Wait::None => (0, 0),
            Wait::UntilClick { dts } => (1, dts),
            Wait::UntilSound { dts } => (2, dts),
            Wait::ForTime(dts) => (3, dts),
            Wait::Other { wit, dts } => (wit, dts),
        }
    }
}

// ---------------------------------------------------------------------------
// Small structures
// ---------------------------------------------------------------------------

/// A 16-byte on-file `TAG` with `pcrf = 0`.
pub fn tag(t: &Tag, order: ByteOrder) -> [u8; TAG_SIZE] {
    let mut w = ByteWriter::with_capacity(order, TAG_SIZE);
    t.write(&mut w, 0);
    fixed(w)
}

fn put_xyz(w: &mut ByteWriter, v: Xyz) {
    w.i32(v.x).i32(v.y).i32(v.z);
}

fn put_matrix(w: &mut ByteWriter, m: &FixedMatrix) {
    for v in m.0 {
        w.i32(v);
    }
}

/// The movie header (`MFP`: `bo`, `osk`, `dver {swCur, swMin}`), in the header's own byte
/// order and `osk`. A new movie uses [`MovieHeader::RETAIL`].
pub fn movie_header(h: &MovieHeader) -> [u8; MFP_SIZE] {
    let f = Format {
        order: h.order,
        osk: h.osk,
    };
    let mut w = f.header(MFP_SIZE);
    w.u16(h.version as u16).u16(h.version_back as u16);
    fixed(w)
}

impl MovieHeader {
    /// What `MVIE::FAutoSave` writes: little endian, `koskSbWin`, `dver 2/2`
    /// (`kcvnCur`, `kcvnBack`).
    pub const RETAIL: MovieHeader = MovieHeader {
        order: ByteOrder::Little,
        osk: OSK_WIN,
        version: 2,
        version_back: 2,
    };
}

/// The scene header (`SCENH`: `bo`, `osk`, `nfrmLast`, `nfrmFirst`, `trans`).
pub fn scene_header(
    first_frame: i32,
    last_frame: i32,
    transition: Transition,
    fmt: Format,
) -> [u8; SCENH_SIZE] {
    let mut w = fmt.header(SCENH_SIZE);
    w.i32(last_frame).i32(first_frame).i32(transition.raw());
    fixed(w)
}

/// [`scene_header`] of a decoded scene.
pub fn scene_header_of(s: &SceneFile, fmt: Format) -> [u8; SCENH_SIZE] {
    scene_header(s.first_frame, s.last_frame, s.transition, fmt)
}

/// The actor header (`ACTF`, always the 44-byte form with `nfrmLast`; a missing
/// `last_frame` is written as `knfrmInvalid`).
pub fn actor_header(a: &ActorFile, fmt: Format) -> [u8; ACTF_SIZE] {
    let mut w = fmt.header(ACTF_SIZE);
    put_xyz(&mut w, a.origin);
    w.i32(a.arid)
        .i32(a.first_frame)
        .i32(a.last_frame.unwrap_or(NFRM_INVALID));
    w.bytes(&tag(&a.template, fmt.order));
    fixed(w)
}

/// The text box header (`TBOXH`). `chid` (of the `RTXT` child) is always 0, as
/// `TBOX::FWrite` writes it.
pub fn text_box_header(t: &TextBoxFile, fmt: Format) -> [u8; TBOXH_SIZE] {
    let [left, top, right, bottom] = t.rect;
    let mut w = fmt.header(TBOXH_SIZE);
    w.i32(t.first_frame)
        .i32(t.end_frame)
        .i32(left)
        .i32(right)
        .i32(top)
        .i32(bottom)
        .u32(0)
        .i32(flag(t.story));
    fixed(w)
}

/// The movie sound header (`MSNDF`: `bo`, `osk`, `sty`, `vlmDefault`, `fInvalid`). The
/// MSND's name is the chunk name; its data is the `WAVE`/`MIDS` child (chid 0).
pub fn sound_header(s: &SoundInfo, fmt: Format) -> [u8; MSNDF_SIZE] {
    let mut w = fmt.header(MSNDF_SIZE);
    w.i32(s.sty.raw())
        .i32(s.default_volume)
        .i32(flag(s.invalid));
    fixed(w)
}

/// The 3-D text header (`TDTF`: `bo`, `osk`, `tdts`, `TAG tagTdf`), the `TDT ` child
/// (chid 0) of an embedded `TMPL`.
pub fn tdt_header(t: &TdtInfo, fmt: Format) -> [u8; TDTF_SIZE] {
    let mut w = fmt.header(TDTF_SIZE);
    w.i32(t.shape).bytes(&tag(&t.font, fmt.order));
    fixed(w)
}

/// The template header (`TMPLF`: `bo`, `osk`, rest angles, `swPad`, `grftmpl`), in the
/// header's byte order. `TMPL::_FWriteTmplf` leaves `swPad` uninitialised; the decoded
/// value is written back (use 0 for a new template).
pub fn template_header(h: &TemplateHeader, osk: u16) -> [u8; TMPLF_SIZE] {
    let f = Format {
        order: h.order,
        osk,
    };
    let mut w = f.header(TMPLF_SIZE);
    for a in h.rest {
        w.u16(a);
    }
    w.u16(h.pad as u16).u32(h.flags);
    fixed(w)
}

/// The roll call (`GST` chid 0 of `MVIE`): each actor's name with a 28-byte `MACTR`
/// `{arid, cactRef, grfbrws, TAG tagTmpl}`.
pub fn roll_call(entries: &[RollCallEntry], fmt: Format) -> Result<Vec<u8>> {
    let extras: Vec<Vec<u8>> = entries
        .iter()
        .map(|e| {
            let mut w = fmt.writer(MACTR_SIZE);
            w.i32(e.arid).i32(e.ref_count).u32(e.browser_flags);
            w.bytes(&tag(&e.template, fmt.order));
            w.into_vec()
        })
        .collect();
    let rows: Vec<(&str, &[u8])> = entries
        .iter()
        .zip(&extras)
        .map(|(e, x)| (e.name.as_str(), x.as_slice()))
        .collect();
    write_names(fmt, MACTR_SIZE, &rows)
}

/// The `GST` of a movie's names. One with a name outside Windows-1252 is written in
/// Unicode (the strings of a `GST` can be, and retail translates them as it reads), so
/// that a movie that came with one, or has an actor of a pack that does, can be saved.
fn write_names(fmt: Format, extra: usize, rows: &[(&str, &[u8])]) -> Result<Vec<u8>> {
    let mut osk = fmt.string_osk()?;
    if rows.iter().any(|(n, _)| encode_st(n, osk).is_err()) {
        osk = Osk::UniWin;
    }
    write_gst(fmt.order, osk, extra, rows)
}

/// The source list (`GST` chid 1 of `MVIE`, `kchidGstSource`): each product title
/// (`"<long>/<short>"`) with its `sid` as a 4-byte extra.
pub fn sources(entries: &[(i32, String)], fmt: Format) -> Result<Vec<u8>> {
    let extras: Vec<[u8; 4]> = entries
        .iter()
        .map(|(sid, _)| {
            let mut w = fmt.writer(4);
            w.i32(*sid);
            fixed(w)
        })
        .collect();
    let rows: Vec<(&str, &[u8])> = entries
        .iter()
        .zip(&extras)
        .map(|((_, n), x)| (n.as_str(), x.as_slice()))
        .collect();
    write_names(fmt, 4, &rows)
}

// ---------------------------------------------------------------------------
// Groups: routes and events
// ---------------------------------------------------------------------------

/// Where the data of each GG entry goes in the data area.
///
/// Kauai's data area is in insertion order. `SCEN::FWrite` builds fresh GGs for the scene
/// events (index order), but an actor's `GGAE` is the live group, whose data order
/// follows the edit history. Readers don't care; to reproduce a stored group byte for
/// byte, use [`stored_layout`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Layout {
    /// Entry `i`'s data is the `i`th in the data area (a freshly built group).
    #[default]
    Index,
    /// A permutation of the entry indices: the order of their data.
    Order(Vec<usize>),
}

impl Layout {
    fn resolve(&self, n: usize) -> Vec<usize> {
        match self {
            Layout::Index => (0..n).collect(),
            Layout::Order(v) => v.clone(),
        }
    }
}

/// The data order of a stored GG (or AG): the entry indices sorted by their offset in the
/// data area, free entries (in an AG) left out; [`Layout::Index`] when that is ascending.
/// `None` if `data` is not a group.
pub fn stored_layout(data: &[u8]) -> Option<Layout> {
    let gg = Group::parse_gg(data)
        .or_else(|_| Group::parse_ag(data))
        .ok()?;
    let mut v: Vec<(usize, usize, usize)> = (0..gg.len())
        .filter_map(|i| gg.location(i).map(|(bv, cb)| (bv, usize::from(cb != 0), i)))
        .collect();
    // Empty entries are stored at bv 0 and take no room: put them first, as Kauai has
    // nothing to place for them.
    v.sort_unstable_by_key(|&(bv, nonempty, i)| (bv, nonempty, i));
    let order: Vec<usize> = v.into_iter().map(|(_, _, i)| i).collect();
    if order.windows(2).all(|w| w[0] < w[1]) {
        Some(Layout::Index)
    } else {
        Some(Layout::Order(order))
    }
}

fn gg(fmt: Format, fixed_size: usize, parts: &[(Vec<u8>, Vec<u8>)], l: &Layout) -> Result<Vec<u8>> {
    let entries: Vec<(&[u8], &[u8])> = parts
        .iter()
        .map(|(f, v)| (f.as_slice(), v.as_slice()))
        .collect();
    write_gg_with_layout(
        fmt.order,
        fmt.osk,
        fixed_size,
        &entries,
        &l.resolve(parts.len()),
    )
}

/// The route (`PATH`, chid 0 of `ACTR`): a GL of 16-byte `RPT {XYZ, dwr}`.
pub fn route(points: &[RoutePoint], fmt: Format) -> Result<Vec<u8>> {
    let rows: Vec<[u8; RPT_SIZE]> = points
        .iter()
        .map(|p| {
            let mut w = fmt.writer(RPT_SIZE);
            put_xyz(&mut w, p.xyz);
            w.i32(p.dwr);
            fixed(w)
        })
        .collect();
    let refs: Vec<&[u8]> = rows.iter().map(|r| r.as_slice()).collect();
    write_gl(fmt.order, fmt.osk, RPT_SIZE, &refs)
}

/// One scene event as a GG entry: the 8-byte `SEV {nfrm, sevt}` and the variable part
/// (`CHID` for actors and text boxes, `SSE` + `TAGC[]` for sounds, `long` for the
/// camera, `TAG` for the background, `SEVP` for pauses).
pub fn scene_event(ev: &SceneEvent, order: ByteOrder) -> Result<(Vec<u8>, Vec<u8>)> {
    let mut f = ByteWriter::with_capacity(order, SEV_SIZE);
    let mut v = ByteWriter::new(order);
    let sevt = match &ev.kind {
        SceneEventKind::AddActor { chid, .. } => {
            v.u32(*chid);
            0
        }
        SceneEventKind::Sound(s) => {
            let n = i32::try_from(s.sounds.len())
                .map_err(|_| Error::too_large("scene sound: too many sounds"))?;
            v.i32(s.volume).i32(s.sty.raw()).i32(flag(s.looping)).i32(n);
            for (chid, t) in &s.sounds {
                v.u32(*chid).bytes(&tag(t, order));
            }
            1
        }
        SceneEventKind::AddTextBox { chid, .. } => {
            v.u32(*chid);
            2
        }
        SceneEventKind::Camera(icam) => {
            v.i32(*icam);
            3
        }
        SceneEventKind::Background(t) => {
            v.bytes(&tag(t, order));
            4
        }
        SceneEventKind::Pause(wait) => {
            let (wit, dts) = wait.raw();
            v.i32(wit).i32(dts);
            5
        }
        SceneEventKind::Unknown { sevt, data } => {
            v.bytes(data);
            *sevt
        }
    };
    f.i32(ev.frame).i32(sevt);
    Ok((f.into_vec(), v.into_vec()))
}

/// A scene event list (`GGFR` chid 0 / `GGST` chid 1 of `SCEN`): a GG of `SEV`.
pub fn scene_events(events: &[SceneEvent], fmt: Format, layout: &Layout) -> Result<Vec<u8>> {
    let parts = events
        .iter()
        .map(|e| scene_event(e, fmt.order))
        .collect::<Result<Vec<_>>>()?;
    gg(fmt, SEV_SIZE, &parts, layout)
}

fn put_actor_sound(v: &mut ByteWriter, s: &ActorSound) {
    v.i32(flag(s.looping))
        .i32(flag(s.queue))
        .i32(s.volume)
        .i32(s.cel)
        .i32(s.sty.raw())
        .i32(flag(s.no_sound))
        .u32(s.chid);
    let t = tag(&s.tag, v.order());
    v.bytes(&t);
}

/// One actor event as a GG entry: the 20-byte `AEV {aet, nfrm, RTEL}` and the variable
/// part of its type (`AEVADD` 20 bytes with 2 zero padding bytes, `AEVACTN`, `AEVCOST`,
/// `BMAT34`, `AEVPULL`, `BRS`, `AEVSND` 44 bytes, `XYZ`, `long`, nothing for `Rem`).
pub fn actor_event(ev: &ActorEvent, order: ByteOrder) -> (Vec<u8>, Vec<u8>) {
    let mut f = ByteWriter::with_capacity(order, AEV_SIZE);
    f.i32(ev.kind.aet())
        .i32(ev.frame)
        .i32(ev.rtel.irpt)
        .i32(ev.rtel.offset)
        .i32(ev.rtel.dnfrm);
    let mut v = ByteWriter::new(order);
    match &ev.kind {
        ActorEventKind::Add { offset, rotation } => {
            put_xyz(&mut v, *offset);
            for a in rotation {
                v.u16(*a);
            }
            v.u16(0); // struct padding (sizeof(AEVADD) == 20)
        }
        ActorEventKind::Action { anid, cel } => {
            v.i32(*anid).i32(*cel);
        }
        ActorEventKind::Costume {
            set,
            cmid,
            custom,
            tag: t,
        } => {
            v.i32(*set).i32(*cmid).i32(flag(*custom));
            v.bytes(&tag(t, order));
        }
        ActorEventKind::RotateForward(m) | ActorEventKind::RotateHold(m) => put_matrix(&mut v, m),
        ActorEventKind::Pull(s) | ActorEventKind::Move(s) | ActorEventKind::Tweak(s) => {
            put_xyz(&mut v, *s)
        }
        ActorEventKind::Size(r) | ActorEventKind::Step(r) => {
            v.i32(*r);
        }
        ActorEventKind::Sound(s) => put_actor_sound(&mut v, s),
        ActorEventKind::Freeze(b) => {
            v.i32(flag(*b));
        }
        ActorEventKind::Remove => {}
        ActorEventKind::Unknown { data, .. } => {
            v.bytes(data);
        }
    }
    (f.into_vec(), v.into_vec())
}

/// An actor's event list (`GGAE`, chid 0 of `ACTR`): a GG of `AEV`.
pub fn actor_events(events: &[ActorEvent], fmt: Format, layout: &Layout) -> Result<Vec<u8>> {
    let parts: Vec<_> = events.iter().map(|e| actor_event(e, fmt.order)).collect();
    gg(fmt, AEV_SIZE, &parts, layout)
}

// ---------------------------------------------------------------------------
// Whole units
// ---------------------------------------------------------------------------

/// The payloads `SCEN::FWrite` writes for a scene itself: `SCENH`, `GGFR` (chid 0) and
/// `GGST` (chid 1). Actors, text boxes, the thumbnail and sounds are separate children.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneChunks {
    pub scenh: Vec<u8>,
    pub ggfr: Vec<u8>,
    pub ggst: Vec<u8>,
}

/// Encode a scene's own chunks (fresh groups, index order, as `SCEN::FWrite` builds them).
pub fn scene(s: &SceneFile, fmt: Format) -> Result<SceneChunks> {
    Ok(SceneChunks {
        scenh: scene_header_of(s, fmt).to_vec(),
        ggfr: scene_events(&s.frame_events, fmt, &Layout::Index)?,
        ggst: scene_events(&s.start_events, fmt, &Layout::Index)?,
    })
}

/// The payloads `ACTR::FWrite` writes: `ACTF`, `PATH` (chid 0) and `GGAE` (chid 0). An
/// embedded 3-D text template is a separate `TMPL` child.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActorChunks {
    pub actf: Vec<u8>,
    pub path: Vec<u8>,
    pub ggae: Vec<u8>,
}

/// Encode an actor's chunks (events in index order).
pub fn actor(a: &ActorFile, fmt: Format) -> Result<ActorChunks> {
    Ok(ActorChunks {
        actf: actor_header(a, fmt).to_vec(),
        path: route(&a.route, fmt)?,
        ggae: actor_events(&a.events, fmt, &Layout::Index)?,
    })
}

/// The payloads of a text box: `TBOXH` and its rich text (`RTXT` chid 0 with children).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextBoxChunks {
    pub tboxh: Vec<u8>,
    pub rtxt: RtxtChunks,
}

/// Encode a text box. The rich text is built from the decoded [`crate::RichText`] the way
/// Kauai stores a document ([`RichTextRecord::from_rich_text`]); to rewrite a stored
/// text box unchanged, encode its [`RichTextRecord`] instead.
pub fn text_box(t: &TextBoxFile, fmt: Format) -> Result<TextBoxChunks> {
    Ok(TextBoxChunks {
        tboxh: text_box_header(t, fmt).to_vec(),
        rtxt: RichTextRecord::from_rich_text(&t.text, fmt)?.encode()?,
    })
}

/// Replace the payload of every chunk the decoder decoded in `file` with its encoding
/// from `m` (= `MovieFile::parse(file)`), keeping chunk numbers, names and the graph:
/// `MVIE`, the roll call and source `GST`s, every `SCEN` with its `GGFR`/`GGST`, every
/// `ACTR` with `PATH`/`GGAE`, every `TBOX` with its rich text (in the canonical form of
/// [`text_box`]; the `AGPA` is added or removed as needed, and the `RTXT` moves to chid 0
/// as `TBOX::FWrite` puts it) and every `MSND` header. Groups get fresh layouts. Chunks
/// the decoder does not interpret (thumbnails, sound data, templates) stay as they are.
///
/// Decoding the result gives `m` back, apart from warnings about values the decoder
/// repaired; the codec tests and the `codec` fuzz target check exactly that. Fails if a
/// structure can't be encoded (text outside the character set, sizes beyond 32 bits) or
/// one chunk would have to hold two different structures (a damaged graph).
pub fn rebuild_from_decoded(
    file: &mm_chunky::ChunkyFile,
    m: &crate::file::MovieFile,
    fmt: Format,
) -> Result<mm_chunky::ChunkyDoc> {
    use std::collections::BTreeMap;

    use crate::file::tags;
    use crate::text::{AGPA, GLMP, TEXT};
    use mm_chunky::{ChunkData, ChunkId};
    use mm_core::{ChildId, ChunkTag};

    let child = |id: ChunkId, chid: u32, tag: ChunkTag| {
        file.child_by_chid(id, ChildId(chid), tag).map(|c| c.id)
    };
    let mut writes: BTreeMap<ChunkId, Vec<u8>> = BTreeMap::new();
    let mut put = |id: ChunkId, bytes: Vec<u8>| -> Result<()> {
        match writes.get(&id) {
            Some(b) if *b != bytes => Err(Error::invalid(format!(
                "{id} would hold two different structures"
            ))),
            _ => {
                writes.insert(id, bytes);
                Ok(())
            }
        }
    };
    // Graph changes for the second pass: (TBOX, RTXT, stored RTXT chid, new AGPA).
    type Fix = (ChunkId, ChunkId, u32, Option<Option<Vec<u8>>>);
    let mut fixes: Vec<Fix> = Vec::new();
    let mvie = ChunkId::new(tags::MVIE, m.cno);
    put(mvie, movie_header(&m.header).to_vec())?;
    if let Some(id) = child(mvie, 0, tags::GST) {
        put(id, roll_call(&m.roll_call, fmt)?)?;
    }
    if let Some(id) = child(mvie, 1, tags::GST) {
        put(id, sources(&m.sources, fmt)?)?;
    }
    for s in &m.scenes {
        let sid = ChunkId::new(tags::SCEN, s.cno);
        let sc = scene(s, fmt)?;
        put(sid, sc.scenh)?;
        if let Some(id) = child(sid, 0, tags::GGFR) {
            put(id, sc.ggfr)?;
        }
        if let Some(id) = child(sid, 1, tags::GGST) {
            put(id, sc.ggst)?;
        }
        for a in &s.actors {
            let aid = ChunkId::new(tags::ACTR, a.cno);
            let ac = actor(a, fmt)?;
            put(aid, ac.actf)?;
            if let Some(id) = child(aid, 0, tags::PATH) {
                put(id, ac.path)?;
            }
            if let Some(id) = child(aid, 0, tags::GGAE) {
                put(id, ac.ggae)?;
            }
        }
        for t in &s.text_boxes {
            let tid = ChunkId::new(tags::TBOX, t.cno);
            // The decoder found the RTXT at the chid the stored TBOXH names.
            let stored_chid = file
                .get_id(tid)
                .and_then(|c| file.data(c).ok())
                .and_then(|d| {
                    let (mut r, _) = mm_core::ByteReader::with_bo_osk(&d, "TBOXH").ok()?;
                    r.skip(24).ok()?;
                    r.u32().ok()
                })
                .unwrap_or(0);
            let tc = text_box(t, fmt)?;
            put(tid, tc.tboxh)?;
            let Some(rid) = child(tid, stored_chid, tags::RTXT) else {
                continue;
            };
            put(rid, tc.rtxt.rtxt)?;
            if let Some(id) = child(rid, 0, TEXT) {
                put(id, tc.rtxt.text)?;
            }
            if let Some(id) = child(rid, 0, GLMP) {
                put(id, tc.rtxt.glmp)?;
            }
            let agpa = match (child(rid, 0, AGPA), tc.rtxt.agpa) {
                (Some(id), Some(b)) => {
                    put(id, b)?;
                    None
                }
                (None, None) => None,
                (_, new) => Some(new),
            };
            if stored_chid != 0 || agpa.is_some() {
                fixes.push((tid, rid, stored_chid, agpa));
            }
        }
    }
    for snd in &m.sounds {
        put(
            ChunkId::new(tags::MSND, snd.cno),
            sound_header(&snd.info, fmt).to_vec(),
        )?;
    }

    let mut doc = mm_chunky::ChunkyDoc::from_file(file);
    for (id, bytes) in writes {
        doc.replace_data(id, ChunkData::Raw(bytes))?;
    }
    for (tid, rid, stored_chid, agpa) in fixes {
        match (child(rid, 0, AGPA), agpa) {
            (Some(id), Some(None)) => doc.delete_child(rid, id, 0)?,
            (None, Some(Some(b))) => {
                let id = doc.add(AGPA, ChunkData::Raw(b))?;
                doc.adopt_child(rid, id, 0)?;
            }
            _ => {}
        }
        if stored_chid != 0 {
            if child(tid, 0, tags::RTXT).is_some() {
                return Err(Error::invalid(format!(
                    "{tid}: RTXT at chid {stored_chid} and another at chid 0"
                )));
            }
            doc.change_chid(tid, rid, stored_chid, 0)?;
        }
    }
    Ok(doc)
}

#[cfg(test)]
mod tests;

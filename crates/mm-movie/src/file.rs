//! Decoding a `.3mm` movie file: every chunk the movie engine reads.
//!
//! ```text
//! MVIE (MFP)                               SRC/ENGINE/MOVIE.CPP  PmvieNew / FReadRollCall
//!  +--GST  chid 0   roll call: name + MACTR {arid, cactRef, grfbrws, TAG tagTmpl}
//!  +--GST  chid 1   source titles: name + sid               TAGM::FMergeGstSource
//!  +--SCEN chid 0.. one per scene, in chid order (SCENH)    SRC/ENGINE/SCENE.CPP  PscenRead
//!  |   +--THUM chid 0     MBMP thumbnail (144x81)
//!  |   +--GGFR chid 0     frame events: GG of SEV {nfrm, sevt} + variable part
//!  |   +--GGST chid 1     start events: GG of SEV + variable part
//!  |   +--ACTR chid n     (ACTF)                            SRC/ENGINE/ACTRSAVE.CPP
//!  |   |   +--PATH chid 0   GL of RPT {XYZ, dwr}
//!  |   |   +--GGAE chid 0   GG of AEV {aet, nfrm, RTEL} + variable part
//!  |   |   +--TMPL chid 0   3-D text template (TMPLF), with TDT chid 0 (TDTF)
//!  |   +--TBOX chid n     (TBOXH)                           SRC/ENGINE/TBOX.CPP
//!  |   |   +--RTXT chid 0   rich text (see `text`)
//!  |   +--MSND chid n     user sounds adopted into the scene (also children of MVIE)
//!  +--MSND chid n   user sounds (MSNDF) with a WAVE/MIDS child
//! ```
//!
//! Every reader is bounds checked; a damaged sub-structure becomes a [`Warning`] and is
//! skipped rather than failing the whole movie, the way 3DMM refuses one scene but can
//! still open the movie.

use std::collections::BTreeMap;

use mm_chunky::group::{Group, List, StringTable};
use mm_chunky::{Chunk, ChunkId, ChunkyFile};
use mm_content::Tag;
use mm_core::{ByteOrder, ByteReader, ChildId, ChunkNumber, Error, Result};

use crate::fixed::Brs;
use crate::sound::{Measured, SoundInfo};
use crate::text::RichText;

/// Chunk tags used by movies (`INC/SOC.H`).
pub mod tags {
    use mm_core::ChunkTag;
    /// Movie root.
    pub const MVIE: ChunkTag = ChunkTag::new(b"MVIE");
    /// Scene.
    pub const SCEN: ChunkTag = ChunkTag::new(b"SCEN");
    /// Actor.
    pub const ACTR: ChunkTag = ChunkTag::new(b"ACTR");
    /// Actor route.
    pub const PATH: ChunkTag = ChunkTag::new(b"PATH");
    /// Actor events.
    pub const GGAE: ChunkTag = ChunkTag::new(b"GGAE");
    /// Scene frame events.
    pub const GGFR: ChunkTag = ChunkTag::new(b"GGFR");
    /// Scene start events.
    pub const GGST: ChunkTag = ChunkTag::new(b"GGST");
    /// Scene thumbnail (MBMP).
    pub const THUM: ChunkTag = ChunkTag::new(b"THUM");
    /// Text box.
    pub const TBOX: ChunkTag = ChunkTag::new(b"TBOX");
    /// Rich text.
    pub const RTXT: ChunkTag = ChunkTag::new(b"RTXT");
    /// Movie sound.
    pub const MSND: ChunkTag = ChunkTag::new(b"MSND");
    /// String table.
    pub const GST: ChunkTag = ChunkTag::new(b"GST ");
    /// Template.
    pub const TMPL: ChunkTag = ChunkTag::new(b"TMPL");
    /// 3-D text marker under a TMPL.
    pub const TDT: ChunkTag = ChunkTag::new(b"TDT ");
    /// Background.
    pub const BKGD: ChunkTag = ChunkTag::new(b"BKGD");
    /// Material.
    pub const MTRL: ChunkTag = ChunkTag::new(b"MTRL");
    /// Wave sound data.
    pub const WAVE: ChunkTag = ChunkTag::new(b"WAVE");
    /// Kauai midi stream.
    pub const MIDS: ChunkTag = ChunkTag::new(b"MIDS");
}

/// `knfrmInvalid` (`klwMax`): "not computed" / "forever".
pub const NFRM_INVALID: i32 = i32::MAX;
/// `smmNil`: an actor sound that is not motion matched.
pub const SMM_NIL: i32 = -1;
/// `kdwrNil`: step size "use the template cel's step".
pub const DWR_NIL: Brs = -0x1_0000;

/// A problem met while decoding; the affected item was skipped or defaulted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warning {
    /// Where (e.g. `scene 2 actor 0x0000001A`).
    pub context: String,
    /// What.
    pub message: String,
}

impl std::fmt::Display for Warning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.context, self.message)
    }
}

/// The most frames a scene may have (about 46 hours): playback walks scenes frame by
/// frame, so a damaged frame range must not make it walk billions.
pub const MAX_SCENE_FRAMES: i32 = 1_000_000;
/// Frame numbers stay within this magnitude, far from `i32` overflow.
const MAX_NFRM: i32 = 1 << 30;

/// Check a scene's frame range as the reader does; a bad one is repaired (and the reason
/// returned).
pub fn valid_frames(
    first: i32,
    last: i32,
) -> std::result::Result<(i32, i32), ((i32, i32), String)> {
    let f = first.clamp(-MAX_NFRM, MAX_NFRM);
    let max_last = f + (MAX_SCENE_FRAMES - 1);
    if f != first {
        return Err(((f, f), format!("first frame {first} out of range")));
    }
    if last < first {
        return Err((
            (f, f),
            format!("last frame {last} before first frame {first}"),
        ));
    }
    if last > max_last {
        return Err((
            (f, max_last),
            format!("frames {first}..{last}: more than {MAX_SCENE_FRAMES}, cut"),
        ));
    }
    Ok((first, last))
}

/// A point in actor space (`XYZ`, three `BRS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct Xyz {
    pub x: Brs,
    pub y: Brs,
    pub z: Brs,
}

impl Xyz {
    /// From fixed-point components.
    pub const fn new(x: Brs, y: Brs, z: Brs) -> Self {
        Xyz { x, y, z }
    }
    /// Component-wise wrapping add (`BrsAdd`).
    pub fn plus(self, o: Xyz) -> Xyz {
        Xyz::new(
            self.x.wrapping_add(o.x),
            self.y.wrapping_add(o.y),
            self.z.wrapping_add(o.z),
        )
    }
    /// As floats.
    pub fn to_f32(self) -> mm_math::Vec3 {
        use crate::fixed::to_f32;
        mm_math::Vec3::new(to_f32(self.x), to_f32(self.y), to_f32(self.z))
    }
    fn read(r: &mut ByteReader<'_>) -> Result<Xyz> {
        Ok(Xyz::new(r.i32()?, r.i32()?, r.i32()?))
    }
}

/// A route node (`RPT`): where the actor was at one moment of recording, and the distance
/// to the next node (0 on the last node of a subroute).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RoutePoint {
    pub xyz: Xyz,
    /// `dwr`: distance to the next node (16.16).
    pub dwr: Brs,
}

/// A route location (`RTEL`): node index, distance past it, and frames spent there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct Rtel {
    /// `irpt`: the preceding node.
    pub irpt: i32,
    /// `dwrOffset`: distance beyond the node.
    pub offset: Brs,
    /// `dnfrm`: frames spent at this location (for stationary segments).
    pub dnfrm: i32,
}

impl PartialOrd for Rtel {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Rtel {
    /// Lexicographic on `(irpt, dwrOffset, dnfrm)`, like `RTEL::operator<`.
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        (self.irpt, self.offset, self.dnfrm).cmp(&(o.irpt, o.offset, o.dnfrm))
    }
}

/// A 3x4 matrix as stored (`BMAT34`, twelve 16.16 values, row-major).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FixedMatrix(pub [Brs; 12]);

impl FixedMatrix {
    /// Identity.
    pub const IDENTITY: FixedMatrix =
        FixedMatrix([0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x10000, 0, 0, 0]);
    /// As an `f32` matrix.
    pub fn to_mat34(&self) -> mm_math::Mat34 {
        let mut m = [[0f32; 3]; 4];
        for (i, v) in self.0.iter().enumerate() {
            m[i / 3][i % 3] = crate::fixed::to_f32(*v);
        }
        mm_math::Mat34 { m }
    }
    fn read(r: &mut ByteReader<'_>) -> Result<Self> {
        let mut v = [0; 12];
        for x in &mut v {
            *x = r.i32()?;
        }
        Ok(FixedMatrix(v))
    }
}

/// Sound type (`sty`, `INC/MSND.H`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SoundType {
    /// `styNil` / `styUnused`.
    None,
    /// `stySfx`: sound effect.
    Effect,
    /// `stySpeech`: voice.
    Speech,
    /// `styMidi`: music.
    Music,
    /// Anything else.
    Other(i32),
}

impl SoundType {
    /// From the stored value.
    pub fn from_raw(v: i32) -> Self {
        match v {
            0 | 1 => SoundType::None,
            2 => SoundType::Effect,
            3 => SoundType::Speech,
            4 => SoundType::Music,
            v => SoundType::Other(v),
        }
    }
    /// The stored value.
    pub fn raw(self) -> i32 {
        match self {
            SoundType::None => 0,
            SoundType::Effect => 2,
            SoundType::Speech => 3,
            SoundType::Music => 4,
            SoundType::Other(v) => v,
        }
    }
    /// Short name.
    pub fn name(self) -> &'static str {
        match self {
            SoundType::None => "none",
            SoundType::Effect => "effect",
            SoundType::Speech => "speech",
            SoundType::Music => "music",
            SoundType::Other(_) => "other",
        }
    }
}

/// An actor sound event (`AEVSND`, 44 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActorSound {
    /// `fLoop`.
    pub looping: bool,
    /// `fQueue`: play after the actor's current sound instead of replacing it.
    pub queue: bool,
    /// `vlm` (0x10000 = full).
    pub volume: i32,
    /// `celn`: for motion-matched sounds the cel it plays on; [`SMM_NIL`] otherwise.
    pub cel: i32,
    /// `sty`.
    pub sty: SoundType,
    /// `fNoSound`: silences the actor's sounds of this type.
    pub no_sound: bool,
    /// `chid`: for user sounds (`sid` 0), the MSND's chid under the scene.
    pub chid: u32,
    /// The MSND.
    pub tag: Tag,
}

impl ActorSound {
    /// Whether this is a motion-matched sound (plays every time the action reaches `cel`).
    pub fn is_motion_match(&self) -> bool {
        self.cel != SMM_NIL
    }
}

/// What an actor event does (`AET`, `INC/ACTOR.H`).
#[derive(Debug, Clone, PartialEq)]
pub enum ActorEventKind {
    /// `aetAdd`: start a subroute: translation of the subroute and single-point orientation.
    Add { offset: Xyz, rotation: [u16; 3] },
    /// `aetActn`: change action, starting at cel `cel`.
    Action { anid: i32, cel: i32 },
    /// `aetCost`: costume change: a custom material (`cmid`) or a generic MTRL (`tag`).
    Costume {
        set: i32,
        cmid: i32,
        custom: bool,
        tag: Tag,
    },
    /// `aetRotF`: forward rotation (path orientation is applied on top).
    RotateForward(FixedMatrix),
    /// `aetPull`: squash/stretch.
    Pull(Xyz),
    /// `aetSize`: uniform size (also scales the step size).
    Size(Brs),
    /// `aetSnd`.
    Sound(ActorSound),
    /// `aetMove`: translate the rest of the subroute (cumulative).
    Move(Xyz),
    /// `aetFreeze`: stop / resume cel advancement.
    Freeze(bool),
    /// `aetTweak`: display location override for this route location.
    Tweak(Xyz),
    /// `aetStep`: force the step size ([`DWR_NIL`] = template cel steps, 0 = stand still).
    Step(Brs),
    /// `aetRem`: leave the stage.
    Remove,
    /// `aetRotH`: rotation held until the actor next moves over the floor, no path
    /// orientation.
    RotateHold(FixedMatrix),
    /// An event type this decoder does not know (`aet` >= `aetLim`).
    Unknown { aet: i32, data: Vec<u8> },
}

impl ActorEventKind {
    /// Short name (`add`, `action`, ...).
    pub fn name(&self) -> &'static str {
        match self {
            ActorEventKind::Add { .. } => "add",
            ActorEventKind::Action { .. } => "action",
            ActorEventKind::Costume { .. } => "costume",
            ActorEventKind::RotateForward(_) => "rotate",
            ActorEventKind::Pull(_) => "stretch",
            ActorEventKind::Size(_) => "size",
            ActorEventKind::Sound(_) => "sound",
            ActorEventKind::Move(_) => "move",
            ActorEventKind::Freeze(_) => "freeze",
            ActorEventKind::Tweak(_) => "tweak",
            ActorEventKind::Step(_) => "step",
            ActorEventKind::Remove => "remove",
            ActorEventKind::RotateHold(_) => "rotate-hold",
            ActorEventKind::Unknown { .. } => "unknown",
        }
    }
    /// The `aet` value.
    pub fn aet(&self) -> i32 {
        match self {
            ActorEventKind::Add { .. } => 0,
            ActorEventKind::Action { .. } => 1,
            ActorEventKind::Costume { .. } => 2,
            ActorEventKind::RotateForward(_) => 3,
            ActorEventKind::Pull(_) => 4,
            ActorEventKind::Size(_) => 5,
            ActorEventKind::Sound(_) => 6,
            ActorEventKind::Move(_) => 7,
            ActorEventKind::Freeze(_) => 8,
            ActorEventKind::Tweak(_) => 9,
            ActorEventKind::Step(_) => 10,
            ActorEventKind::Remove => 11,
            ActorEventKind::RotateHold(_) => 12,
            ActorEventKind::Unknown { aet, .. } => *aet,
        }
    }
}

/// One actor event (`AEV` + variable part).
#[derive(Debug, Clone, PartialEq)]
pub struct ActorEvent {
    /// `nfrm`: the frame it happened in when saved (recomputed during playback, except
    /// for `Add`, which is executed at this frame).
    pub frame: i32,
    /// Where on the route it happens.
    pub rtel: Rtel,
    pub kind: ActorEventKind,
}

/// An actor of a scene (`ACTR` + `PATH` + `GGAE`).
#[derive(Debug, Clone, PartialEq)]
pub struct ActorFile {
    /// Child id under the SCEN.
    pub chid: u32,
    /// The ACTR chunk.
    pub cno: ChunkNumber,
    /// Actor id (matches the roll call).
    pub arid: i32,
    /// `dxyzFullRte`: translation of the whole route.
    pub origin: Xyz,
    /// `nfrmFirst`.
    pub first_frame: i32,
    /// `nfrmLast`; `None` for old files that don't store it (computed on load).
    pub last_frame: Option<i32>,
    /// The template tag (for `sid` 0, the embedded TMPL child's cno).
    pub template: Tag,
    /// The route nodes.
    pub route: Vec<RoutePoint>,
    /// The events, in route order.
    pub events: Vec<ActorEvent>,
}

/// A scene transition (`TRANS`, `INC/SOCUTIL.H`), played when the scene *ends*.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Transition {
    /// `transNil`.
    None,
    /// `transCut`.
    Cut,
    /// `transFadeToBlack`: 2 s to black, then 2 s to the new picture.
    FadeToBlack,
    /// `transFadeToWhite`.
    FadeToWhite,
    /// `transDissolve`: 4 s pixel dissolve (the default).
    Dissolve,
    /// `transBlack`: black until the next frame tick.
    Black,
    /// Unknown value.
    Other(i32),
}

impl Transition {
    /// From the stored value.
    pub fn from_raw(v: i32) -> Self {
        match v {
            -1 => Transition::None,
            0 => Transition::Cut,
            1 => Transition::FadeToBlack,
            2 => Transition::FadeToWhite,
            3 => Transition::Dissolve,
            4 => Transition::Black,
            v => Transition::Other(v),
        }
    }
    /// Short name.
    pub fn name(self) -> &'static str {
        match self {
            Transition::None => "none",
            Transition::Cut => "cut",
            Transition::FadeToBlack => "fade-black",
            Transition::FadeToWhite => "fade-white",
            Transition::Dissolve => "dissolve",
            Transition::Black => "black",
            Transition::Other(_) => "other",
        }
    }
}

/// Pause kind (`WIT`, `INC/SCENE.H`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Wait {
    /// `witNil`: no pause (removes one).
    None,
    /// `witUntilClick`. `dts` is the stored duration, meaningless here: retail writes 0,
    /// and it is kept so that other files round-trip exactly.
    UntilClick { dts: i32 },
    /// `witUntilSnd`: until no non-looping sound is playing (`dts` as for
    /// [`Wait::UntilClick`]).
    UntilSound { dts: i32 },
    /// `witForTime`: a number of 1/60 s clock ticks.
    ForTime(i32),
    /// Unknown `wit`, with its stored `dts`.
    Other { wit: i32, dts: i32 },
}

impl Wait {
    /// "Until click" as the Studio stores it (`dts` 0).
    pub const CLICK: Wait = Wait::UntilClick { dts: 0 };
    /// "Until the sounds end" as the Studio stores it (`dts` 0).
    pub const SOUND: Wait = Wait::UntilSound { dts: 0 };
}

/// A scene sound event (`SSE` + `TAGC[]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneSound {
    /// `vlm` (0x10000 = full).
    pub volume: i32,
    /// `sty`.
    pub sty: SoundType,
    /// `fLoop`.
    pub looping: bool,
    /// `(chid, tag)` of each sound; the first replaces what is playing, the rest are
    /// queued after it.
    pub sounds: Vec<(u32, Tag)>,
}

/// Scene event types (`SEVT`, `SRC/ENGINE/SCENE.CPP`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SceneEventKind {
    /// `sevtAddActr` (start events): actor at index into [`SceneFile::actors`].
    AddActor { chid: u32, actor: Option<usize> },
    /// `sevtPlaySnd` (frame events).
    Sound(SceneSound),
    /// `sevtAddTbox` (start events): text box at index into [`SceneFile::text_boxes`].
    AddTextBox { chid: u32, text_box: Option<usize> },
    /// `sevtChngCamera`: camera view index.
    Camera(i32),
    /// `sevtSetBkgd` (start events).
    Background(Tag),
    /// `sevtPause` (frame events).
    Pause(Wait),
    /// Unknown type.
    Unknown { sevt: i32, data: Vec<u8> },
}

/// One scene event (`SEV`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneEvent {
    /// `nfrm` (meaningless for start events).
    pub frame: i32,
    pub kind: SceneEventKind,
}

/// A text box (`TBOX`).
#[derive(Debug, Clone, PartialEq)]
pub struct TextBoxFile {
    pub chid: u32,
    pub cno: ChunkNumber,
    /// `nfrmFirst`.
    pub first_frame: i32,
    /// `nfrmMax`: first frame it is no longer shown ([`NFRM_INVALID`] = to the end).
    pub end_frame: i32,
    /// `(left, top, right, bottom)` in 544x306 stage pixels.
    pub rect: [i32; 4],
    /// `fStory`: a story box; otherwise a credits box, which scrolls on its first frame
    /// when the text doesn't fit.
    pub story: bool,
    pub text: RichText,
}

impl TextBoxFile {
    /// Whether the box shows at scene frame `nfrm` (`TBOX::FIsVisible`).
    pub fn visible_at(&self, nfrm: i32) -> bool {
        nfrm >= self.first_frame && nfrm < self.end_frame
    }
}

/// A scene (`SCEN`).
#[derive(Debug, Clone, PartialEq)]
pub struct SceneFile {
    /// Child id under MVIE (= scene index for a well-formed movie).
    pub chid: u32,
    pub cno: ChunkNumber,
    /// The scene name (usually the background's name).
    pub name: String,
    /// `nfrmFirst`.
    pub first_frame: i32,
    /// `nfrmLast`.
    pub last_frame: i32,
    /// Transition played when this scene ends.
    pub transition: Transition,
    /// The `THUM` thumbnail chunk.
    pub thumbnail: Option<ChunkId>,
    /// Start events (`GGST`), in order.
    pub start_events: Vec<SceneEvent>,
    /// Frame events (`GGFR`), in frame order.
    pub frame_events: Vec<SceneEvent>,
    pub actors: Vec<ActorFile>,
    pub text_boxes: Vec<TextBoxFile>,
    /// MSND children by chid (user sounds referenced with `sid` 0).
    pub sounds: BTreeMap<u32, ChunkNumber>,
}

impl SceneFile {
    /// Decode one scene, the `SCEN` chunk `cno` at child id `chid` of the movie, as
    /// [`MovieFile::parse`] decodes each scene (`SCEN::PscenRead`). Returns the warnings
    /// about parts that were skipped or repaired. Used to decode scenes on demand.
    pub fn parse(
        file: &ChunkyFile,
        chid: u32,
        cno: ChunkNumber,
    ) -> Result<(SceneFile, Vec<Warning>)> {
        let mut d = Decoder {
            file,
            warnings: Vec::new(),
        };
        let s = d.scene(chid, cno)?;
        Ok((s, d.warnings))
    }

    /// Number of frames (`nfrmLast - nfrmFirst + 1`).
    pub fn frame_count(&self) -> i64 {
        i64::from(self.last_frame) - i64::from(self.first_frame) + 1
    }
    /// The background tag (first `sevtSetBkgd` start event, `SCEN::FGetTagBkgd`).
    pub fn background(&self) -> Option<Tag> {
        self.start_events.iter().find_map(|e| match &e.kind {
            SceneEventKind::Background(t) => Some(*t),
            _ => None,
        })
    }
}

/// A roll-call entry (`MACTR` + name).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RollCallEntry {
    pub name: String,
    pub arid: i32,
    /// `cactRef`: number of scenes using the actor.
    pub ref_count: i32,
    /// `grfbrws`: browser flags (prop / 3-D text).
    pub browser_flags: u32,
    pub template: Tag,
}

/// A movie sound stored in the movie (`MSND`): an imported or recorded sound.
#[derive(Debug, Clone, PartialEq)]
pub struct MovieSound {
    pub cno: ChunkNumber,
    pub info: SoundInfo,
}

/// The movie header (`MFP`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MovieHeader {
    pub order: ByteOrder,
    pub osk: u16,
    /// `dver.swCur` (2 for 3DMM 1.0).
    pub version: i16,
    /// `dver.swMin`.
    pub version_back: i16,
}

/// A decoded `.3mm` file.
#[derive(Debug, Clone, PartialEq)]
pub struct MovieFile {
    /// The MVIE chunk.
    pub cno: ChunkNumber,
    /// The title (MVIE chunk name).
    pub title: String,
    pub header: MovieHeader,
    pub roll_call: Vec<RollCallEntry>,
    /// Source (product) titles `(sid, name)`.
    pub sources: Vec<(i32, String)>,
    pub scenes: Vec<SceneFile>,
    /// Every MSND stored in the file.
    pub sounds: Vec<MovieSound>,
    /// Problems found.
    pub warnings: Vec<Warning>,
}

impl MovieFile {
    /// Total frames over all scenes.
    pub fn frame_count(&self) -> i64 {
        self.scenes.iter().map(|s| s.frame_count().max(0)).sum()
    }

    /// Decode a movie from a parsed chunky file (`MVIE::PmvieNew` takes the first MVIE).
    pub fn parse(file: &ChunkyFile) -> Result<MovieFile> {
        let mvie = file
            .chunks_with_tag(tags::MVIE)
            .next()
            .ok_or_else(|| Error::not_found("no MVIE chunk (not a movie)"))?;
        let mut d = Decoder {
            file,
            warnings: Vec::new(),
        };
        let data = file.data(mvie)?;
        let (r, osk) = ByteReader::with_bo_osk(&data, "MFP")?;
        let mut r = r;
        let header = MovieHeader {
            order: r.order(),
            osk,
            version: r.i16().unwrap_or(0),
            version_back: r.i16().unwrap_or(0),
        };
        let id = mvie.id;
        let roll_call = match file.child_by_chid(id, ChildId(0), tags::GST) {
            Some(c) => d.roll_call(c),
            None => {
                d.warn("movie", "no roll call (GST chid 0)");
                Vec::new()
            }
        };
        let sources = match file.child_by_chid(id, ChildId(1), tags::GST) {
            Some(c) => d.sources(c),
            None => Vec::new(),
        };
        // Scenes are the SCEN children with chids 0, 1, 2, ... (PmvieNew counts until the
        // first missing chid).
        let mut scenes = Vec::new();
        let scen_kids: BTreeMap<u32, ChunkNumber> = file
            .children(id)
            .filter(|(c, _)| c.id.tag == tags::SCEN)
            .map(|(c, chid)| (chid.0, c.id.number))
            .collect();
        for chid in 0u32.. {
            let Some(&cno) = scen_kids.get(&chid) else {
                break;
            };
            match d.scene(chid, cno) {
                Ok(s) => scenes.push(s),
                Err(e) => d.warn(format!("scene {chid}"), format!("skipped: {e}")),
            }
        }
        if scenes.len() < scen_kids.len() {
            d.warn(
                "movie",
                format!(
                    "{} SCEN children but only chids 0..{} are consecutive",
                    scen_kids.len(),
                    scenes.len()
                ),
            );
        }
        let mut sounds = Vec::new();
        let mut measured = Measured::default();
        for c in file.chunks_with_tag(tags::MSND) {
            match SoundInfo::from_chunk_with(file, c, &mut measured) {
                Ok(info) => sounds.push(MovieSound {
                    cno: c.id.number,
                    info,
                }),
                Err(e) => d.warn(format!("MSND {}", c.id.number), e.to_string()),
            }
        }
        Ok(MovieFile {
            cno: id.number,
            title: mvie.name.clone().unwrap_or_default(),
            header,
            roll_call,
            sources,
            scenes,
            sounds,
            warnings: d.warnings,
        })
    }

    /// Read and decode a movie from bytes.
    pub fn from_bytes(bytes: impl Into<Vec<u8>>) -> Result<(ChunkyFile, MovieFile)> {
        let f = ChunkyFile::from_bytes(bytes)?;
        let m = MovieFile::parse(&f)?;
        Ok((f, m))
    }
}

/// Read a 16-byte on-file `TAG` (`sid`, `pcrf` (ignored), `ctg`, `cno`).
pub fn read_tag(r: &mut ByteReader<'_>) -> Result<Tag> {
    Tag::read(r)
}

struct Decoder<'f> {
    file: &'f ChunkyFile,
    warnings: Vec<Warning>,
}

impl Decoder<'_> {
    fn warn(&mut self, ctx: impl Into<String>, msg: impl Into<String>) {
        self.warnings.push(Warning {
            context: ctx.into(),
            message: msg.into(),
        });
    }

    fn roll_call(&mut self, c: &Chunk) -> Vec<RollCallEntry> {
        let data = match self.file.data(c) {
            Ok(d) => d,
            Err(e) => {
                self.warn("roll call", e.to_string());
                return Vec::new();
            }
        };
        let gst = match StringTable::parse_gst(&data) {
            Ok(g) => g,
            Err(e) => {
                self.warn("roll call", e.to_string());
                return Vec::new();
            }
        };
        let mut out = Vec::new();
        for e in gst.iter().flatten() {
            let mut r = ByteReader::new(e.extra, gst.order);
            let parsed = (|| -> Result<RollCallEntry> {
                Ok(RollCallEntry {
                    name: e.text.clone(),
                    arid: r.i32()?,
                    ref_count: r.i32()?,
                    browser_flags: r.u32()?,
                    template: read_tag(&mut r)?,
                })
            })();
            match parsed {
                Ok(x) => out.push(x),
                Err(err) => self.warn(format!("roll call {:?}", e.text), err.to_string()),
            }
        }
        out
    }

    fn sources(&mut self, c: &Chunk) -> Vec<(i32, String)> {
        let Ok(data) = self.file.data(c) else {
            self.warn("sources", "unreadable GST");
            return Vec::new();
        };
        let Ok(gst) = StringTable::parse_gst(&data) else {
            self.warn("sources", "bad GST");
            return Vec::new();
        };
        gst.iter()
            .flatten()
            .filter_map(|e| {
                let sid = ByteReader::new(e.extra, gst.order).i32().ok()?;
                Some((sid, e.text.clone()))
            })
            .collect()
    }

    fn scene(&mut self, chid: u32, cno: ChunkNumber) -> Result<SceneFile> {
        let file = self.file;
        let id = ChunkId::new(tags::SCEN, cno);
        let c = file
            .get_id(id)
            .ok_or_else(|| Error::not_found(format!("{id}")))?;
        let data = file.data(c)?;
        // SCENH: bo, osk, nfrmLast, nfrmFirst, trans (exactly 16 bytes).
        if data.len() != 16 {
            return Err(Error::invalid(format!(
                "SCENH is {} bytes (expected 16)",
                data.len()
            )));
        }
        let (mut r, _osk) = ByteReader::with_bo_osk(&data, "SCENH")?;
        let last_frame = r.i32()?;
        let first_frame = r.i32()?;
        let transition = Transition::from_raw(r.i32()?);
        let ctx = format!("scene {chid}");
        let (first_frame, last_frame) = match valid_frames(first_frame, last_frame) {
            Ok(f) => f,
            Err((f, msg)) => {
                self.warn(&ctx, msg);
                f
            }
        };

        let thumbnail = file.child_by_chid(id, ChildId(0), tags::THUM).map(|c| c.id);

        let mut actors = Vec::new();
        let mut text_boxes = Vec::new();
        let mut sounds = BTreeMap::new();
        for (k, kchid) in file.children(id) {
            if k.id.tag == tags::MSND {
                sounds.entry(kchid.0).or_insert(k.id.number);
            }
        }

        let frame_events = match file.child_by_chid(id, ChildId(0), tags::GGFR) {
            Some(g) => self.events(&ctx, g, false),
            None => return Err(Error::invalid("no GGFR (frame events)")),
        };
        let mut start_events = match file.child_by_chid(id, ChildId(1), tags::GGST) {
            Some(g) => self.events(&ctx, g, true),
            None => return Err(Error::invalid("no GGST (start events)")),
        };
        for ev in &mut start_events {
            match &mut ev.kind {
                SceneEventKind::AddActor { chid: achid, actor } => {
                    match file.child_by_chid(id, ChildId(*achid), tags::ACTR) {
                        Some(a) => match self.actor(*achid, a) {
                            Ok(af) => {
                                actors.push(af);
                                *actor = Some(actors.len() - 1);
                            }
                            Err(e) => self.warn(format!("{ctx} actor chid {achid}"), e.to_string()),
                        },
                        None => self.warn(&ctx, format!("no ACTR with chid {achid}")),
                    }
                }
                SceneEventKind::AddTextBox {
                    chid: tchid,
                    text_box,
                } => match file.child_by_chid(id, ChildId(*tchid), tags::TBOX) {
                    Some(t) => match self.text_box(*tchid, t) {
                        Ok(tb) => {
                            text_boxes.push(tb);
                            *text_box = Some(text_boxes.len() - 1);
                        }
                        Err(e) => self.warn(format!("{ctx} text box chid {tchid}"), e.to_string()),
                    },
                    None => self.warn(&ctx, format!("no TBOX with chid {tchid}")),
                },
                _ => {}
            }
        }
        Ok(SceneFile {
            chid,
            cno,
            name: c.name.clone().unwrap_or_default(),
            first_frame,
            last_frame,
            transition,
            thumbnail,
            start_events,
            frame_events,
            actors,
            text_boxes,
            sounds,
        })
    }

    /// A GG of SEV (fixed 8 bytes: nfrm, sevt) with variable parts.
    fn events(&mut self, ctx: &str, c: &Chunk, start: bool) -> Vec<SceneEvent> {
        let what = if start { "GGST" } else { "GGFR" };
        let data = match self.file.data(c) {
            Ok(d) => d,
            Err(e) => {
                self.warn(format!("{ctx} {what}"), e.to_string());
                return Vec::new();
            }
        };
        let gg = match Group::parse_gg(&data) {
            Ok(g) => g,
            Err(e) => {
                self.warn(format!("{ctx} {what}"), e.to_string());
                return Vec::new();
            }
        };
        if gg.fixed_size != 8 {
            self.warn(
                format!("{ctx} {what}"),
                format!("fixed part is {} bytes (expected 8)", gg.fixed_size),
            );
            return Vec::new();
        }
        let mut out = Vec::new();
        for (i, e) in gg.iter().enumerate() {
            let Some(e) = e else { continue };
            match parse_scene_event(e.fixed, e.var, gg.order) {
                Ok(ev) => out.push(ev),
                Err(err) => self.warn(format!("{ctx} {what} event {i}"), err.to_string()),
            }
        }
        out
    }

    fn actor(&mut self, chid: u32, c: &Chunk) -> Result<ActorFile> {
        let file = self.file;
        let data = file.data(c)?;
        // ACTF: bo, osk, XYZ dxyzFullRte, arid, nfrmFirst, [nfrmLast], TAG tagTmpl.
        let old = match data.len() {
            44 => false,
            40 => true,
            n => {
                return Err(Error::invalid(format!(
                    "ACTF is {n} bytes (expected 44, or 40 for old files)"
                )));
            }
        };
        let (mut r, _) = ByteReader::with_bo_osk(&data, "ACTF")?;
        let origin = Xyz::read(&mut r)?;
        let arid = r.i32()?;
        let first_frame = r.i32()?;
        let last_frame = if old { None } else { Some(r.i32()?) };
        let mut template = read_tag(&mut r)?;
        let last_frame = last_frame.filter(|&l| l != NFRM_INVALID);
        if template.sid == mm_content::SID_USE_CRF {
            // A 3-D text actor: the template is the TMPL child (ACTR::_FReadActor).
            if let Some(t) = file.child_by_chid(c.id, ChildId(0), tags::TMPL) {
                template.cno = t.id.number;
                template.ctg = tags::TMPL;
            }
        }
        let ctx = format!("actor {}", c.id.number);
        let route = match file.child_by_chid(c.id, ChildId(0), tags::PATH) {
            Some(p) => parse_route(&file.data(p)?)?,
            None => return Err(Error::invalid("no PATH")),
        };
        let events = match file.child_by_chid(c.id, ChildId(0), tags::GGAE) {
            Some(g) => {
                let data = file.data(g)?;
                let gg = Group::parse_gg(&data)?;
                if gg.fixed_size != 20 {
                    return Err(Error::invalid(format!(
                        "GGAE fixed part is {} bytes (expected 20)",
                        gg.fixed_size
                    )));
                }
                let mut evs = Vec::with_capacity(gg.len());
                for (i, e) in gg.iter().enumerate() {
                    let Some(e) = e else { continue };
                    match parse_actor_event(e.fixed, e.var, gg.order) {
                        Ok(ev) => evs.push(ev),
                        Err(err) => self.warn(format!("{ctx} event {i}"), err.to_string()),
                    }
                }
                evs
            }
            None => return Err(Error::invalid("no GGAE")),
        };
        Ok(ActorFile {
            chid,
            cno: c.id.number,
            arid,
            origin,
            first_frame,
            last_frame,
            template,
            route,
            events,
        })
    }

    fn text_box(&mut self, chid: u32, c: &Chunk) -> Result<TextBoxFile> {
        let file = self.file;
        let data = file.data(c)?;
        if data.len() != 36 {
            return Err(Error::invalid(format!(
                "TBOXH is {} bytes (expected 36)",
                data.len()
            )));
        }
        let (mut r, _) = ByteReader::with_bo_osk(&data, "TBOXH")?;
        let first_frame = r.i32()?;
        let end_frame = r.i32()?;
        let left = r.i32()?;
        let right = r.i32()?;
        let top = r.i32()?;
        let bottom = r.i32()?;
        let rchid = r.u32()?;
        let story = r.i32()? != 0;
        let rt = file
            .child_by_chid(c.id, ChildId(rchid), tags::RTXT)
            .ok_or_else(|| Error::invalid(format!("no RTXT with chid {rchid}")))?;
        let text = RichText::load(file, rt.id)?;
        Ok(TextBoxFile {
            chid,
            cno: c.id.number,
            first_frame,
            end_frame,
            rect: [left, top, right, bottom],
            story,
            text,
        })
    }
}

/// Parse one scene event from its GG fixed and variable parts.
pub fn parse_scene_event(fixed: &[u8], var: &[u8], order: ByteOrder) -> Result<SceneEvent> {
    let mut r = ByteReader::new(fixed, order);
    let frame = r.i32()?;
    let sevt = r.i32()?;
    let mut v = ByteReader::new(var, order);
    let kind = match sevt {
        0 => SceneEventKind::AddActor {
            chid: v.u32()?,
            actor: None,
        },
        1 => {
            let volume = v.i32()?;
            let sty = SoundType::from_raw(v.i32()?);
            let looping = v.i32()? != 0;
            let n = v.i32()?;
            let n = usize::try_from(n)
                .ok()
                .filter(|&n| n.checked_mul(20).is_some_and(|b| b <= v.remaining()))
                .ok_or_else(|| Error::invalid(format!("SSE: bad tag count {n}")))?;
            let mut sounds = Vec::with_capacity(n);
            for _ in 0..n {
                let chid = v.u32()?;
                sounds.push((chid, read_tag(&mut v)?));
            }
            SceneEventKind::Sound(SceneSound {
                volume,
                sty,
                looping,
                sounds,
            })
        }
        2 => SceneEventKind::AddTextBox {
            chid: v.u32()?,
            text_box: None,
        },
        3 => SceneEventKind::Camera(v.i32()?),
        4 => SceneEventKind::Background(read_tag(&mut v)?),
        5 => {
            let wit = v.i32()?;
            let dts = v.i32()?;
            SceneEventKind::Pause(match wit {
                0 => Wait::None,
                1 => Wait::UntilClick { dts },
                2 => Wait::UntilSound { dts },
                3 => Wait::ForTime(dts),
                wit => Wait::Other { wit, dts },
            })
        }
        s => SceneEventKind::Unknown {
            sevt: s,
            data: var.to_vec(),
        },
    };
    Ok(SceneEvent { frame, kind })
}

/// Parse a PATH (GL of 16-byte RPT).
pub fn parse_route(data: &[u8]) -> Result<Vec<RoutePoint>> {
    let gl = List::parse_gl(data)?;
    if gl.entry_size != 16 {
        return Err(Error::invalid(format!(
            "PATH entries are {} bytes (expected 16)",
            gl.entry_size
        )));
    }
    let mut out = Vec::with_capacity(gl.len());
    for e in gl.iter().flatten() {
        let mut r = ByteReader::new(e, gl.order);
        out.push(RoutePoint {
            xyz: Xyz::read(&mut r)?,
            dwr: r.i32()?,
        });
    }
    Ok(out)
}

/// Parse one actor event from its GG fixed and variable parts.
pub fn parse_actor_event(fixed: &[u8], var: &[u8], order: ByteOrder) -> Result<ActorEvent> {
    let mut r = ByteReader::new(fixed, order);
    let aet = r.i32()?;
    let frame = r.i32()?;
    let rtel = Rtel {
        irpt: r.i32()?,
        offset: r.i32()?,
        dnfrm: r.i32()?,
    };
    let mut v = ByteReader::new(var, order);
    let kind = match aet {
        0 => {
            let offset = Xyz::read(&mut v)?;
            let rotation = [v.u16()?, v.u16()?, v.u16()?];
            ActorEventKind::Add { offset, rotation }
        }
        1 => ActorEventKind::Action {
            anid: v.i32()?,
            cel: v.i32()?,
        },
        2 => ActorEventKind::Costume {
            set: v.i32()?,
            cmid: v.i32()?,
            custom: v.i32()? != 0,
            tag: read_tag(&mut v)?,
        },
        3 => ActorEventKind::RotateForward(FixedMatrix::read(&mut v)?),
        4 => ActorEventKind::Pull(Xyz::read(&mut v)?),
        5 => ActorEventKind::Size(v.i32()?),
        6 => ActorEventKind::Sound(ActorSound {
            looping: v.i32()? != 0,
            queue: v.i32()? != 0,
            volume: v.i32()?,
            cel: v.i32()?,
            sty: SoundType::from_raw(v.i32()?),
            no_sound: v.i32()? != 0,
            chid: v.u32()?,
            tag: read_tag(&mut v)?,
        }),
        7 => ActorEventKind::Move(Xyz::read(&mut v)?),
        8 => ActorEventKind::Freeze(v.i32()? != 0),
        9 => ActorEventKind::Tweak(Xyz::read(&mut v)?),
        10 => ActorEventKind::Step(v.i32()?),
        11 => ActorEventKind::Remove,
        12 => ActorEventKind::RotateHold(FixedMatrix::read(&mut v)?),
        a => ActorEventKind::Unknown {
            aet: a,
            data: var.to_vec(),
        },
    };
    Ok(ActorEvent { frame, rtel, kind })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn scene_frame_ranges() {
        assert_eq!(valid_frames(1, 210), Ok((1, 210)));
        assert_eq!(valid_frames(-5, -5), Ok((-5, -5)));
        assert_eq!(valid_frames(10, 3).unwrap_err().0, (10, 10));
        assert_eq!(
            valid_frames(1, i32::MAX).unwrap_err().0,
            (1, MAX_SCENE_FRAMES)
        );
        assert_eq!(
            valid_frames(i32::MIN, 0).unwrap_err().0,
            (-(1 << 30), -(1 << 30))
        );
    }

    proptest! {
        #[test]
        fn event_parsers_never_panic(fixed in proptest::collection::vec(any::<u8>(), 0..40),
                                     var in proptest::collection::vec(any::<u8>(), 0..80),
                                     big in any::<bool>()) {
            let order = if big { ByteOrder::Big } else { ByteOrder::Little };
            let _ = parse_scene_event(&fixed, &var, order);
            let _ = parse_actor_event(&fixed, &var, order);
            let _ = parse_route(&var);
        }

        #[test]
        fn movie_parse_never_panics(data in proptest::collection::vec(any::<u8>(), 0..600)) {
            if let Ok(f) = ChunkyFile::from_bytes(data) {
                let _ = MovieFile::parse(&f);
            }
        }
    }

    #[test]
    fn rtel_order() {
        let a = Rtel {
            irpt: 1,
            offset: 5,
            dnfrm: 0,
        };
        let b = Rtel {
            irpt: 1,
            offset: 5,
            dnfrm: 1,
        };
        let c = Rtel {
            irpt: 2,
            offset: 0,
            dnfrm: -1,
        };
        assert!(a < b && b < c);
    }
}

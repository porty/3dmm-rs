//! `mmedit`: create and edit 3D Movie Maker movies from the command line or a script.
//!
//! The commands map to [`mm_edit::SceneCommand`]s run in an [`mm_edit::Editor`], so a
//! script can undo and redo. Saving redraws the thumbnails of changed scenes when the
//! content is available (`mm_edit::thumb`) and writes the file the way 3D Movie Maker
//! 1.0 saves it (`mm_edit::MovieDoc::to_bytes`).

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use clap::{Parser, Subcommand, ValueEnum};
use mm_content::EntryKind;
use mm_content::Library;
use mm_edit::sound::VOLUME_FULL;
use mm_edit::{
    ActorCommand, ActorEnv, ActorOp, BackgroundInfo, CharChange, Costume, Editor, MouseSample,
    MovieDoc, PathCommand, PathInput, PathOp, PathPoint, Place, SaveOptions, SceneCommand,
    SoundCommand, SoundOp, SoundTarget, TextCommand, TextOp, check_camera,
};
use mm_movie::Movie;
use mm_movie::file::SoundType;
use mm_movie::file::Xyz;
use mm_movie::file::{SceneEventKind, Transition, Wait};
use mm_movie::play::actor::MoveScope;
use mm_movie::text::Acr;

/// An error for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fail(pub String);

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<mm_core::Error> for Fail {
    fn from(e: mm_core::Error) -> Self {
        Fail(e.to_string())
    }
}

/// `Result` with a [`Fail`].
pub type Result<T> = std::result::Result<T, Fail>;

fn fail<T>(msg: impl Into<String>) -> Result<T> {
    Err(Fail(msg.into()))
}

fn io_fail(e: std::io::Error, path: &Path) -> Fail {
    Fail(format!("{}: {e}", path.display()))
}

/// A scene operation (scenes are numbered from 0, as `mmmovie dump` shows them).
#[derive(Subcommand, Debug, Clone)]
pub enum Op {
    /// Add a scene with a background (`MVIE::FAddScen`) and its default sound
    Add {
        /// Background name (as in the content, case-insensitive) or BKGD chunk number
        #[arg(long)]
        bkgd: String,
        /// Starting camera view (0 stores no camera change, as retail)
        #[arg(long, default_value_t = 0)]
        cam: i32,
        /// Position (default: after the last scene)
        #[arg(long)]
        at: Option<usize>,
    },
    /// Delete a scene
    Del { scene: usize },
    /// Copy a scene
    Dup {
        scene: usize,
        /// Position of the copy (default: right after the scene)
        #[arg(long)]
        at: Option<usize>,
    },
    /// Move a scene to another position (the scene sorter)
    Move { from: usize, to: usize },
    /// Change a scene's background (drops its scene events, adds the default sound)
    SetBkgd {
        scene: usize,
        #[arg(long)]
        bkgd: String,
        /// Frame for the default sound (default: the first frame)
        #[arg(long, allow_negative_numbers = true)]
        frame: Option<i32>,
    },
    /// Switch to a camera view at a frame (checked against the background in the
    /// content)
    Cam {
        scene: usize,
        cam: i32,
        /// Frame (default: the first frame)
        #[arg(long, allow_negative_numbers = true)]
        frame: Option<i32>,
        /// Store the change even if the background can't be found to check the view
        #[arg(long)]
        force: bool,
    },
    /// Set the transition played when the scene ends
    Transition { scene: usize, kind: TransitionArg },
    /// Set or remove the pause at a frame
    Pause {
        scene: usize,
        #[arg(allow_negative_numbers = true)]
        frame: i32,
        wait: WaitArg,
    },
    /// Extend the scene to a frame (after its end, or before its start)
    Extend {
        scene: usize,
        #[arg(allow_negative_numbers = true)]
        frame: i32,
    },
    /// End the scene at a frame (actors' paths are cut too, with the content)
    Chop {
        scene: usize,
        #[arg(allow_negative_numbers = true)]
        frame: i32,
    },
    /// Start the scene at a frame (actors' paths are cut too, with the content)
    ChopBack {
        scene: usize,
        #[arg(allow_negative_numbers = true)]
        frame: i32,
    },
    /// Rename a scene
    Rename { scene: usize, name: String },
}

#[derive(ValueEnum, Debug, Clone, Copy)]
pub enum TransitionArg {
    Cut,
    FadeBlack,
    FadeWhite,
    Dissolve,
    Black,
    None,
}

impl From<TransitionArg> for Transition {
    fn from(t: TransitionArg) -> Self {
        match t {
            TransitionArg::Cut => Transition::Cut,
            TransitionArg::FadeBlack => Transition::FadeToBlack,
            TransitionArg::FadeWhite => Transition::FadeToWhite,
            TransitionArg::Dissolve => Transition::Dissolve,
            TransitionArg::Black => Transition::Black,
            TransitionArg::None => Transition::None,
        }
    }
}

/// The pauses the Studio offers (`STUDIO.CPP`).
#[derive(ValueEnum, Debug, Clone, Copy)]
pub enum WaitArg {
    /// Wait for a click (retail's Studio can't make this pause, and under Wine a click
    /// resumes it neither in the Studio nor in the Theater: docs/retail-testing.md)
    Click,
    /// Wait until the sounds end
    Sound,
    /// Remove the pause
    None,
}

impl From<WaitArg> for Wait {
    fn from(w: WaitArg) -> Self {
        match w {
            WaitArg::Click => Wait::CLICK,
            WaitArg::Sound => Wait::SOUND,
            WaitArg::None => Wait::None,
        }
    }
}

/// Where a new actor goes (default: the camera's first placement point).
#[derive(clap::Args, Debug, Clone, Default)]
pub struct PlaceArgs {
    /// On the floor at world X,Z (meters are 10 units), e.g. `--at 2.5,-20`
    #[arg(
        long,
        value_name = "X,Z",
        allow_hyphen_values = true,
        conflicts_with = "point"
    )]
    pub at: Option<String>,
    /// The camera's placement point N (0 is the default one)
    #[arg(long)]
    pub point: Option<usize>,
}

/// An actor operation. Actors are named by their arid (`mmedit info` lists them);
/// `--frame` defaults to the actor's first frame (for `add`, the scene's).
#[derive(Subcommand, Debug, Clone)]
pub enum ActorArg {
    /// Add an actor or prop from the library (`MVIE::FInsActr`), facing the camera
    Add {
        scene: usize,
        /// Template name (as in the content, case-insensitive) or TMPL chunk number
        template: String,
        #[arg(long, allow_negative_numbers = true)]
        frame: Option<i32>,
        #[command(flatten)]
        place: PlaceArgs,
    },
    /// Bring an actor of the roll call (from another scene) into a scene
    Roll {
        scene: usize,
        arid: i32,
        #[arg(long, allow_negative_numbers = true)]
        frame: Option<i32>,
        #[command(flatten)]
        place: PlaceArgs,
    },
    /// Bring an actor of the scene on stage again (a new path)
    Enter {
        scene: usize,
        arid: i32,
        #[arg(long, allow_negative_numbers = true)]
        frame: Option<i32>,
        #[command(flatten)]
        place: PlaceArgs,
    },
    /// Choose an action (by number or name)
    Action {
        scene: usize,
        arid: i32,
        action: String,
        /// Starting cel
        #[arg(long, default_value_t = 0)]
        cel: i32,
        /// Stay on the starting cel
        #[arg(long)]
        freeze: bool,
        #[arg(long, allow_negative_numbers = true)]
        frame: Option<i32>,
    },
    /// Change a costume: a custom material of the template (--cmid), or a generic
    /// material (--material, by name or MTRL chunk number) on a body part set (--set)
    Costume {
        scene: usize,
        arid: i32,
        #[arg(long, conflicts_with = "material")]
        cmid: Option<i32>,
        #[arg(long, requires = "set")]
        material: Option<String>,
        #[arg(long)]
        set: Option<i32>,
        #[arg(long, allow_negative_numbers = true)]
        frame: Option<i32>,
    },
    /// Rotate (degrees, about x, then y, then z), from here on or (--hold) until the
    /// actor next moves
    Rotate {
        scene: usize,
        arid: i32,
        #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
        x: f64,
        #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
        y: f64,
        #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
        z: f64,
        #[arg(long)]
        hold: bool,
        #[arg(long, allow_negative_numbers = true)]
        frame: Option<i32>,
    },
    /// Resize by a factor (the size stays within 0.25..10)
    Size {
        scene: usize,
        arid: i32,
        factor: f64,
        #[arg(long, allow_negative_numbers = true)]
        frame: Option<i32>,
    },
    /// Squash or stretch by factors along the actor's x, y and z
    Stretch {
        scene: usize,
        arid: i32,
        x: f64,
        y: f64,
        z: f64,
        #[arg(long, allow_negative_numbers = true)]
        frame: Option<i32>,
    },
    /// Undo rotations and/or sizes from here on (both by default)
    Normalize {
        scene: usize,
        arid: i32,
        #[arg(long)]
        size: bool,
        #[arg(long)]
        rotate: bool,
        #[arg(long, allow_negative_numbers = true)]
        frame: Option<i32>,
    },
    /// Stop advancing cels from here
    Freeze {
        scene: usize,
        arid: i32,
        #[arg(long, allow_negative_numbers = true)]
        frame: Option<i32>,
    },
    /// Advance cels again from here
    Unfreeze {
        scene: usize,
        arid: i32,
        #[arg(long, allow_negative_numbers = true)]
        frame: Option<i32>,
    },
    /// Leave the stage at a frame
    Exit {
        scene: usize,
        arid: i32,
        #[arg(long, allow_negative_numbers = true)]
        frame: Option<i32>,
    },
    /// Delete the path from a frame on (this entrance, or everything with --all)
    Cut {
        scene: usize,
        arid: i32,
        #[arg(long)]
        all: bool,
        #[arg(long, allow_negative_numbers = true)]
        frame: Option<i32>,
    },
    /// Remove the actor from the scene
    Del { scene: usize, arid: i32 },
    /// Rename the actor in the roll call
    Rename { arid: i32, name: String },
    /// Record, move or tweak the actor's path
    Path {
        #[command(subcommand)]
        op: PathArg,
    },
    /// Add or change 3-D text actors (the Studio's 3-D text easel)
    Text3d {
        #[command(subcommand)]
        op: Text3dArg,
    },
}

/// A 3-D text operation. Shapes are by name (`normal`, `arch`, `circle-y`,
/// `large-middle`, `arch-negative`, `arch-z`, `circle-z`, `vertical`, `grow-right`,
/// `grow-left`) or number; fonts (the 3-D fonts of `tdfs.3cn`: "Arial MT", "Arial
/// Round", "Comic", "Gill Sans", "Placard") and materials by name or chunk number.
#[derive(Subcommand, Debug, Clone)]
pub enum Text3dArg {
    /// A new 3-D text actor (`MVIE::FInsTdt`): a meter above the placement point, facing
    /// the camera
    Add {
        scene: usize,
        /// The text (at most 50 Windows-1252 characters)
        text: String,
        /// The shape (default normal)
        #[arg(long)]
        shape: Option<String>,
        /// The 3-D font (default the first, as the Studio's easel)
        #[arg(long)]
        font: Option<String>,
        /// A material (as the easel's colour browser); default the solid default
        #[arg(long)]
        material: Option<String>,
        #[arg(long, allow_negative_numbers = true)]
        frame: Option<i32>,
        #[command(flatten)]
        place: PlaceArgs,
    },
    /// Change a 3-D text actor's text, shape, font or material (`MVIE::FChangeActrTdt`:
    /// a changed text, shape or font makes a new roll-call entry with a new arid, which
    /// is printed; text of only spaces deletes the actor)
    Edit {
        scene: usize,
        arid: i32,
        #[arg(long)]
        text: Option<String>,
        #[arg(long)]
        shape: Option<String>,
        #[arg(long)]
        font: Option<String>,
        #[arg(long)]
        material: Option<String>,
        #[arg(long, allow_negative_numbers = true)]
        frame: Option<i32>,
    },
}

/// A path operation. Positions are world units (a meter is 10), `X,Z` (on the floor)
/// or `X,Y,Z`; `--frame` defaults to the actor's first frame.
#[derive(Subcommand, Debug, Clone)]
pub enum PathArg {
    /// Record a walk from a frame on (replacing the rest of this path) through clicked
    /// points (`--to`, in order), one step of the action a frame
    Record {
        scene: usize,
        arid: i32,
        /// A point; `X,Z@N` stands N frames there
        #[arg(
            long = "to",
            value_name = "X,Z[@N]",
            required = true,
            allow_hyphen_values = true
        )]
        points: Vec<String>,
        /// The points are offsets from where the actor is at the frame
        #[arg(long)]
        relative: bool,
        /// Keep the cel (Shift in the Studio)
        #[arg(long)]
        freeze: bool,
        /// Don't go below the floor
        #[arg(long)]
        ground: bool,
        /// Re-record: keep the rest of the path and join it again where the recording
        /// ends (Ctrl+Shift in the Studio)
        #[arg(long, conflicts_with = "freeze")]
        rejoin: bool,
        #[arg(long)]
        frame: Option<i32>,
    },
    /// Record from timed mouse positions, as the Studio's record tool sees the mouse
    Mouse {
        scene: usize,
        arid: i32,
        /// A mouse position at a time (ms since the press, which is the first)
        #[arg(
            long = "at",
            value_name = "MS:X,Y,Z",
            required = true,
            allow_hyphen_values = true
        )]
        samples: Vec<String>,
        #[arg(long)]
        relative: bool,
        #[arg(long)]
        freeze: bool,
        #[arg(long)]
        ground: bool,
        /// Re-record and rejoin the old path (Ctrl+Shift)
        #[arg(long, conflicts_with = "freeze")]
        rejoin: bool,
        #[arg(long)]
        frame: Option<i32>,
    },
    /// Motion fill: click the actor with the record tool (its action from here on,
    /// `FSetAction`); with --cels N, hold Ctrl to step N cels on
    Fill {
        scene: usize,
        arid: i32,
        #[arg(long, default_value_t = 0)]
        cels: u32,
        /// Keep the cel (Shift)
        #[arg(long)]
        freeze: bool,
        #[arg(long)]
        frame: Option<i32>,
    },
    /// Move the path by DX,DY,DZ from a frame on, or the whole entrance (--subroute)
    /// or every entrance (--all)
    Move {
        scene: usize,
        arid: i32,
        #[arg(allow_hyphen_values = true)]
        delta: String,
        #[arg(long, conflicts_with = "all")]
        subroute: bool,
        #[arg(long)]
        all: bool,
        #[arg(long)]
        ground: bool,
        /// Turn the actor towards the motion as the place tool does (`fmafOrient`; at
        /// the frame the actor entered)
        #[arg(long)]
        orient: bool,
        #[arg(long)]
        frame: Option<i32>,
    },
    /// Show the actor moved by DX,DY,DZ at this frame only
    Tweak {
        scene: usize,
        arid: i32,
        #[arg(allow_hyphen_values = true)]
        delta: String,
        #[arg(long)]
        ground: bool,
        #[arg(long)]
        frame: Option<i32>,
    },
}

/// A sound type (`sty`): the scene has a channel for each; actors have speech and
/// effects.
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum StyArg {
    Effect,
    Speech,
    Music,
}

impl From<StyArg> for SoundType {
    fn from(s: StyArg) -> Self {
        match s {
            StyArg::Effect => SoundType::Effect,
            StyArg::Speech => SoundType::Speech,
            StyArg::Music => SoundType::Music,
        }
    }
}

/// Whose sound: the scene's (default) or an actor's.
#[derive(clap::Args, Debug, Clone, Default)]
pub struct SoundWho {
    /// An actor's sound (by arid) instead of the scene's
    #[arg(long)]
    pub actor: Option<i32>,
    /// Motion-matched to the actor's current cel (the Matcher tool)
    #[arg(long = "match", requires = "actor")]
    pub motion_match: bool,
    /// Frame (default: the scene's first frame, or the actor's)
    #[arg(long, allow_negative_numbers = true)]
    pub frame: Option<i32>,
}

/// A sound operation. A sound is a library sound (its MSND name, as in the content,
/// or chunk number), or a sound of the movie: `user:CNO` or its name (`mmedit info`
/// lists them).
#[derive(Subcommand, Debug, Clone)]
pub enum SoundArg {
    /// Add a sound at a frame (the Sounder tool; --loop is the Looper): it replaces the
    /// sound of its type there, unless --queue plays it after that one
    Add {
        scene: usize,
        /// The sound (omit with --wav)
        #[arg(required_unless_present = "wav")]
        sound: Option<String>,
        /// Import this WAVE, MP3 or MIDI file and add it
        #[arg(long, conflicts_with = "sound")]
        wav: Option<PathBuf>,
        /// The imported sound's name (default: the file name)
        #[arg(long, requires = "wav")]
        name: Option<String>,
        /// Store the imported sound (not MIDI) as 8-bit PCM instead of MS ADPCM
        #[arg(long, requires = "wav")]
        pcm: bool,
        #[command(flatten)]
        who: SoundWho,
        #[arg(long = "loop")]
        looping: bool,
        #[arg(long)]
        queue: bool,
        /// Volume in percent (default: the sound's own)
        #[arg(long)]
        volume: Option<f64>,
        /// The type it plays as (default: the sound's own; for --wav, speech)
        #[arg(long = "type")]
        sty: Option<StyArg>,
    },
    /// Import a WAVE or MP3 file (converted to 11 kHz mono MS ADPCM as 3D Movie Maker does) or
    /// a standard MIDI file (as music) as a sound of the movie; prints its `user:CNO`
    Import {
        file: PathBuf,
        #[arg(long)]
        name: Option<String>,
        /// Store a WAVE or MP3 as 11 kHz 8-bit PCM instead of MS ADPCM
        #[arg(long)]
        pcm: bool,
        #[arg(long = "type", default_value = "speech")]
        sty: StyArg,
    },
    /// Delete the sound of a type at a frame (the listener)
    Del {
        scene: usize,
        sty: StyArg,
        #[command(flatten)]
        who: SoundWho,
    },
    /// Set the volume (percent) of the sound of a type at a frame (the listener)
    Volume {
        scene: usize,
        sty: StyArg,
        volume: f64,
        #[command(flatten)]
        who: SoundWho,
    },
    /// List the sounds at a frame, as the listener shows them
    List {
        scene: usize,
        #[arg(long, allow_negative_numbers = true)]
        frame: Option<i32>,
    },
}

/// Which characters (`A..B`, in characters of the stored text, where a paragraph mark
/// is CR LF; default: all of them).
#[derive(clap::Args, Debug, Clone, Default)]
pub struct TextRange {
    #[arg(long, value_name = "A..B")]
    pub range: Option<String>,
    /// Frame (default: the box's first frame)
    #[arg(long, allow_negative_numbers = true)]
    pub frame: Option<i32>,
}

/// A text box operation. Boxes are numbered from 0 in each scene (`mmedit info` shows
/// them); rectangles are `LEFT,TOP,RIGHT,BOTTOM` in stage pixels (544x306).
#[derive(Subcommand, Debug, Clone)]
pub enum TextArg {
    /// Add a text box (`MVIE::FInsTbox`) at a frame, shown to the end of the scene;
    /// prints its number
    Add {
        scene: usize,
        /// The text (`\n` starts a paragraph)
        text: Option<String>,
        /// Where (default: where the Studio puts a new box, 177,78,317,178)
        #[arg(long, value_name = "L,T,R,B")]
        rect: Option<String>,
        /// A credits box, which scrolls (default: a story box)
        #[arg(long)]
        credits: bool,
        /// Frame (default: the scene's first frame)
        #[arg(long, allow_negative_numbers = true)]
        frame: Option<i32>,
    },
    /// Replace characters (all by default) with new text, as typing does
    Set {
        scene: usize,
        tbox: usize,
        text: String,
        #[command(flatten)]
        at: TextRange,
    },
    /// Move or resize
    Move {
        scene: usize,
        tbox: usize,
        #[arg(value_name = "L,T,R,B")]
        rect: String,
        #[arg(long, allow_negative_numbers = true)]
        frame: Option<i32>,
    },
    /// Character formatting: font, size, style (the style flags replace the old style),
    /// colour (a studio palette index, or `default`)
    Format {
        scene: usize,
        tbox: usize,
        #[arg(long)]
        font: Option<String>,
        #[arg(long)]
        size: Option<i32>,
        #[arg(long)]
        bold: bool,
        #[arg(long)]
        italic: bool,
        #[arg(long)]
        underline: bool,
        /// Set the style (to plain unless --bold, --italic or --underline)
        #[arg(long)]
        plain: bool,
        #[arg(long)]
        color: Option<String>,
        #[command(flatten)]
        at: TextRange,
    },
    /// Paragraph alignment of the paragraphs the range touches
    Align {
        scene: usize,
        tbox: usize,
        justify: JustifyArg,
        #[command(flatten)]
        at: TextRange,
    },
    /// The box's background colour (a studio palette index, or `none`)
    Background {
        scene: usize,
        tbox: usize,
        color: String,
        #[arg(long, allow_negative_numbers = true)]
        frame: Option<i32>,
    },
    /// Make it a story box (still) or a credits box (scrolls)
    Kind {
        scene: usize,
        tbox: usize,
        kind: TboxKindArg,
        #[arg(long, allow_negative_numbers = true)]
        frame: Option<i32>,
    },
    /// Show the box again at a frame (`TBOX::FShow`)
    Show {
        scene: usize,
        tbox: usize,
        #[arg(allow_negative_numbers = true)]
        frame: i32,
    },
    /// Stop showing the box at a frame (at its first frame, it is deleted)
    Hide {
        scene: usize,
        tbox: usize,
        #[arg(allow_negative_numbers = true)]
        frame: i32,
    },
    /// Delete the box
    Del { scene: usize, tbox: usize },
}

#[derive(ValueEnum, Debug, Clone, Copy)]
pub enum JustifyArg {
    Left,
    Center,
    Right,
}

#[derive(ValueEnum, Debug, Clone, Copy)]
pub enum TboxKindArg {
    Story,
    Credits,
}

fn rect_arg(s: &str) -> Result<[i32; 4]> {
    let v: Vec<i32> = s
        .split(',')
        .map(|p| p.trim().parse::<i32>())
        .collect::<std::result::Result<_, _>>()
        .map_err(|_| Fail(format!("{s}: expected LEFT,TOP,RIGHT,BOTTOM")))?;
    v.try_into()
        .map_err(|_| Fail(format!("{s}: expected LEFT,TOP,RIGHT,BOTTOM")))
}

fn range_arg(r: &Option<String>) -> Result<Option<std::ops::Range<usize>>> {
    let Some(r) = r else { return Ok(None) };
    let (a, b) = r
        .split_once("..")
        .ok_or_else(|| Fail(format!("{r}: expected A..B")))?;
    let p = |x: &str| {
        x.trim()
            .parse::<usize>()
            .map_err(|_| Fail(format!("{r}: expected A..B")))
    };
    Ok(Some(p(a)?..p(b)?))
}

fn color_arg(s: &str, default: Acr) -> Result<Acr> {
    match s {
        "default" | "none" | "black" => Ok(default),
        _ => s
            .parse::<u8>()
            .map(Acr::Index)
            .map_err(|_| Fail(format!("{s}: expected a palette index 0..255 or default"))),
    }
}

/// A volume in percent as `vlm` (0x10000 = 100%).
fn vlm(pct: f64) -> Result<i32> {
    if !(0.0..=100.0).contains(&pct) {
        return fail(format!("volume {pct}% is outside 0..=100"));
    }
    Ok((pct * f64::from(VOLUME_FULL) / 100.0).round() as i32)
}

/// `X,Z` (on the floor) or `X,Y,Z` in world units.
fn xyz_arg(s: &str) -> Result<Xyz> {
    let v: Vec<f64> = s
        .split(',')
        .map(|w| w.trim().parse::<f64>())
        .collect::<std::result::Result<_, _>>()
        .map_err(|_| Fail(format!("{s}: expected X,Z or X,Y,Z")))?;
    match v[..] {
        [x, z] => Ok(Xyz::new(brs(x)?, 0, brs(z)?)),
        [x, y, z] => Ok(Xyz::new(brs(x)?, brs(y)?, brs(z)?)),
        _ => fail(format!("{s}: expected X,Z or X,Y,Z")),
    }
}

/// The largest magnitude a 16.16 number holds.
const BRS_MAX: f64 = 32767.0;

/// A number to 16.16: finite and within ±32767.
fn brs(v: f64) -> Result<i32> {
    if !v.is_finite() || v.abs() > BRS_MAX {
        return fail(format!(
            "{v}: expected a number between -{BRS_MAX} and {BRS_MAX}"
        ));
    }
    Ok((v * 65536.0).round() as i32)
}

/// Degrees to a `br_angle`.
fn angle(deg: f64) -> Result<u16> {
    if !deg.is_finite() {
        return fail(format!("{deg}: expected an angle in degrees"));
    }
    Ok((deg.rem_euclid(360.0) * 65536.0 / 360.0).round() as i64 as u16)
}

fn place(p: &PlaceArgs) -> Result<Place> {
    if let Some(at) = &p.at {
        let (x, z) = at
            .split_once(',')
            .and_then(|(x, z)| Some((x.trim().parse::<f64>().ok()?, z.trim().parse::<f64>().ok()?)))
            .ok_or_else(|| Fail(format!("--at {at}: expected X,Z")))?;
        return Ok(Place::At {
            x: brs(x)?,
            z: brs(z)?,
        });
    }
    Ok(Place::Point(p.point.unwrap_or(0)))
}

/// What to copy or cut (scenes, actors and text boxes are numbered from 0).
#[derive(Subcommand, Debug, Clone)]
pub enum ClipArg {
    /// An actor from a frame on: to the end of that entrance, or everything after
    /// with --all (Shift in the Studio)
    Actor {
        scene: usize,
        arid: i32,
        /// Frame (default: the actor's first)
        #[arg(long, allow_negative_numbers = true)]
        frame: Option<i32>,
        #[arg(long)]
        all: bool,
    },
    /// Only an actor's path from a frame on (the Copy Path tool), to paste onto another
    /// actor
    Path {
        scene: usize,
        arid: i32,
        #[arg(long, allow_negative_numbers = true)]
        frame: Option<i32>,
        #[arg(long)]
        all: bool,
    },
    /// A text box (cut hides it from --frame)
    Text {
        scene: usize,
        tbox: usize,
        #[arg(long, allow_negative_numbers = true)]
        frame: Option<i32>,
    },
    /// A whole scene
    Scene { scene: usize },
}

/// What `mmedit paste` copies: [`ClipArg`] with the frame copied from as
/// `--from-frame`, as `--frame` (and the other options of [`PasteArgs`]) may follow
/// and say where to paste.
#[derive(Subcommand, Debug, Clone)]
pub enum PasteFrom {
    /// An actor from a frame on: to the end of that entrance, or everything after
    /// with --all (Shift in the Studio)
    Actor {
        scene: usize,
        arid: i32,
        /// Frame to copy from (default: the actor's first)
        #[arg(long, allow_negative_numbers = true)]
        from_frame: Option<i32>,
        #[arg(long)]
        all: bool,
    },
    /// Only an actor's path from a frame on (the Copy Path tool), to paste onto another
    /// actor (--onto)
    Path {
        scene: usize,
        arid: i32,
        #[arg(long, allow_negative_numbers = true)]
        from_frame: Option<i32>,
        #[arg(long)]
        all: bool,
    },
    /// A text box
    Text { scene: usize, tbox: usize },
    /// A whole scene
    Scene { scene: usize },
}

impl From<PasteFrom> for ClipArg {
    fn from(p: PasteFrom) -> ClipArg {
        match p {
            PasteFrom::Actor {
                scene,
                arid,
                from_frame,
                all,
            } => ClipArg::Actor {
                scene,
                arid,
                frame: from_frame,
                all,
            },
            PasteFrom::Path {
                scene,
                arid,
                from_frame,
                all,
            } => ClipArg::Path {
                scene,
                arid,
                frame: from_frame,
                all,
            },
            PasteFrom::Text { scene, tbox } => ClipArg::Text {
                scene,
                tbox,
                frame: None,
            },
            PasteFrom::Scene { scene } => ClipArg::Scene { scene },
        }
    }
}

/// Where to paste (before or after what `mmedit paste` copies).
#[derive(clap::Args, Debug, Clone)]
pub struct PasteArgs {
    /// The scene to paste into; for a scene, the position it goes to (default: the
    /// first scene, or after the last for a scene)
    #[arg(long = "scene", id = "to_scene", global = true)]
    pub scene: Option<usize>,
    /// The frame an actor enters at, a path or a text box starts at (default: the
    /// scene's first)
    #[arg(long, allow_negative_numbers = true, global = true)]
    pub frame: Option<i32>,
    /// The actor a path goes onto
    #[arg(long, global = true)]
    pub onto: Option<i32>,
    /// Where a pasted actor goes: X,Z on the floor (default: the camera's placement
    /// point)
    #[arg(long, value_name = "X,Z", allow_hyphen_values = true, global = true)]
    pub place: Option<String>,
}

/// One line of a script.
#[derive(Parser, Debug)]
#[command(no_binary_name = true, disable_help_flag = true)]
pub struct ScriptLine {
    #[command(subcommand)]
    pub cmd: ScriptCmd,
}

/// Script commands.
#[derive(Subcommand, Debug)]
pub enum ScriptCmd {
    /// Start a new movie
    New {
        /// Title
        #[arg(default_value = "")]
        title: String,
    },
    /// Open a movie
    Open { file: PathBuf },
    /// A scene operation
    Scene {
        #[command(subcommand)]
        op: Op,
    },
    /// An actor operation
    Actor {
        #[command(subcommand)]
        op: ActorArg,
    },
    /// A text box operation
    Text {
        #[command(subcommand)]
        op: TextArg,
    },
    /// A sound operation
    Sound {
        #[command(subcommand)]
        op: SoundArg,
    },
    /// Copy an actor, a path, a text box or a scene to the session's clipboard (it
    /// stays across `open` and `new`, so it pastes into another movie)
    Copy {
        #[command(subcommand)]
        what: ClipArg,
    },
    /// Cut: copy, then delete the actor's path from the frame and take it off stage,
    /// hide the text box from the frame, or delete the scene
    Cut {
        #[command(subcommand)]
        what: ClipArg,
    },
    /// Paste the clipboard
    Paste {
        #[command(flatten)]
        to: PasteArgs,
    },
    /// Set the title
    Title { title: String },
    /// Undo the last steps
    Undo {
        #[arg(default_value_t = 1)]
        n: usize,
    },
    /// Redo undone steps
    Redo {
        #[arg(default_value_t = 1)]
        n: usize,
    },
    /// Save to a file
    Save {
        file: PathBuf,
        /// Also remove user sounds nothing uses
        #[arg(long)]
        purge_sounds: bool,
    },
    /// Print a summary
    Info,
}

/// An editing session: the editor, the content library and messages.
pub struct Session {
    pub editor: Option<Editor>,
    pub lib: Option<Arc<Library>>,
    /// Messages for the user (warnings, info output).
    pub out: String,
    /// Warnings (also printed to standard error), such as thumbnails not redrawn.
    pub warnings: Vec<String>,
    /// Let `new` and `open` drop unsaved changes (`mmedit run --discard`).
    pub discard: bool,
    /// What `copy` and `cut` took.
    pub clip: Option<mm_edit::Clip>,
}

impl Session {
    pub fn new(lib: Option<Arc<Library>>) -> Session {
        Session {
            editor: None,
            lib,
            out: String::new(),
            warnings: Vec::new(),
            discard: false,
            clip: None,
        }
    }

    fn lib(&self) -> Result<&Library> {
        self.lib.as_deref().ok_or_else(|| {
            Fail("this needs the content: pass --content PATH (the CD, an .iso or an installed 3D Movie Maker folder) or see `--help`".into())
        })
    }

    pub fn editor(&mut self) -> Result<&mut Editor> {
        self.editor
            .as_mut()
            .ok_or_else(|| Fail("no movie: start with `new` or `open`".into()))
    }

    /// Fail if the movie has changes that weren't saved (unless [`Session::discard`]).
    pub fn check_unsaved(&self) -> Result<()> {
        match &self.editor {
            Some(ed) if ed.is_modified() && !self.discard => {
                fail("the movie has unsaved changes: save it first, or pass --discard to drop them")
            }
            _ => Ok(()),
        }
    }

    /// Open a movie file.
    pub fn open(&mut self, path: &Path) -> Result<()> {
        let bytes = std::fs::read(path).map_err(|e| io_fail(e, path))?;
        self.editor = Some(Editor::new(MovieDoc::open(bytes)?));
        Ok(())
    }

    /// Start a new movie.
    pub fn new_movie(&mut self, title: &str) -> Result<()> {
        self.editor = Some(Editor::new(MovieDoc::new(title)?));
        Ok(())
    }

    fn background(&self, name: &str) -> Result<BackgroundInfo> {
        Ok(BackgroundInfo::find(self.lib()?, name)?)
    }

    fn first_frame(&mut self, scene: usize) -> Result<i32> {
        Ok(self.editor()?.doc().scene_info(scene)?.first_frame)
    }

    /// Run a scene operation.
    pub fn scene_op(&mut self, op: &Op) -> Result<()> {
        let mut cmd = match op.clone() {
            Op::Add { bkgd, cam, at } => {
                let background = self.background(&bkgd)?;
                let n = self.editor()?.doc().scene_count();
                SceneCommand::Add {
                    at: at.unwrap_or(n),
                    background,
                    camera: cam,
                }
            }
            Op::Del { scene } => SceneCommand::Remove { scene },
            Op::Dup { scene, at } => SceneCommand::Duplicate {
                scene,
                at: at.unwrap_or(scene + 1),
            },
            Op::Move { from, to } => SceneCommand::Move { from, to },
            Op::SetBkgd { scene, bkgd, frame } => {
                let background = self.background(&bkgd)?;
                let frame = match frame {
                    Some(f) => f,
                    None => self.first_frame(scene)?,
                };
                SceneCommand::SetBackground {
                    scene,
                    background,
                    frame,
                }
            }
            Op::Cam {
                scene,
                cam,
                frame,
                force,
            } => {
                let frame = match frame {
                    Some(f) => f,
                    None => self.first_frame(scene)?,
                };
                // FChangeCam needs the background's CAM child.
                let tag = self.editor()?.doc().scene_background(scene)?;
                let bkgd = match (self.lib.clone(), tag) {
                    (Some(lib), Some(tag)) => BackgroundInfo::from_library(&lib, tag)
                        .map_err(|e| format!("scene {scene}'s background: {e}")),
                    (None, _) => Err("the camera views can't be checked without the content \
                                      (pass --content PATH (the CD, an .iso or an installed 3D Movie Maker folder) or see `--help`)"
                        .to_string()),
                    (_, None) => Err(format!("scene {scene} has no background")),
                };
                match bkgd {
                    Ok(b) => check_camera(&b, cam)?,
                    Err(e) if !force => return fail(format!("{e}; --force stores it anyway")),
                    Err(_) => {}
                }
                SceneCommand::Camera {
                    scene,
                    frame,
                    camera: cam,
                }
            }
            Op::Transition { scene, kind } => SceneCommand::Transition {
                scene,
                transition: kind.into(),
            },
            Op::Pause { scene, frame, wait } => SceneCommand::Pause {
                scene,
                frame,
                wait: wait.into(),
            },
            Op::Extend { scene, frame } => SceneCommand::Extend { scene, frame },
            Op::Chop { scene, frame } | Op::ChopBack { scene, frame } => {
                let back = matches!(op, Op::ChopBack { .. });
                // With actors, SCEN::FChopCore (FChopBackCore) also cuts their paths
                // (DeleteFwdCore, DeleteBackCore; needs the content).
                let has_actors = !self.editor()?.doc().scene_arids(scene)?.is_empty();
                if has_actors && let Some(lib) = self.lib.clone() {
                    let env = ActorEnv::new(&lib)?;
                    let op = if back {
                        ActorOp::ChopBack
                    } else {
                        ActorOp::Chop
                    };
                    let mut cmd = ActorCommand::new(&env, scene, frame, op);
                    self.editor()?.run(&mut cmd)?;
                    return Ok(());
                }
                if back {
                    SceneCommand::ChopBack { scene, frame }
                } else {
                    SceneCommand::Chop { scene, frame }
                }
            }
            Op::Rename { scene, name } => SceneCommand::Rename { scene, name },
        };
        self.editor()?.run(&mut cmd)?;
        Ok(())
    }

    /// The frame an actor operation happens at: the given one, or the actor's first
    /// frame (the scene's for a new actor).
    fn actor_frame(&mut self, scene: usize, arid: Option<i32>, frame: Option<i32>) -> Result<i32> {
        if let Some(f) = frame {
            return Ok(f);
        }
        let first = self.first_frame(scene)?;
        let Some(arid) = arid else { return Ok(first) };
        let doc = self.editor()?.doc();
        let from_scene = doc
            .scene(scene)
            .and_then(|s| s.actor_index(arid).map(|i| s.actors[i].actor.first_frame));
        Ok(match from_scene {
            Some(f) => f,
            None => {
                // Decode the scene without changing the history.
                let mut d = doc.clone();
                let s = d.open_scene(scene)?;
                s.actor_index(arid)
                    .map_or(first, |i| s.actors[i].actor.first_frame)
            }
        })
    }

    /// Run an actor operation; returns the arid it changed.
    pub fn actor_op(&mut self, op: &ActorArg) -> Result<i32> {
        let lib = self.lib.clone().ok_or_else(|| {
            Fail("actors need the content: pass --content PATH (the CD, an .iso or an installed 3D Movie Maker folder) or see `--help`".into())
        })?;
        let env = ActorEnv::new(&lib)?;
        if let ActorArg::Path { op } = op {
            return self.path_op(&env, op);
        }
        if let ActorArg::Text3d { op } = op {
            return self.text3d_op(&env, op);
        }
        let (scene, arid, frame, op) = match op.clone() {
            ActorArg::Add {
                scene,
                template,
                frame,
                place: p,
            } => {
                let e = lib
                    .find_template(&template)
                    .ok_or_else(|| Fail(format!("no actor or prop \"{template}\"")))?;
                let op = ActorOp::Add {
                    template: e.tag,
                    place: place(&p)?,
                };
                (scene, None, frame, op)
            }
            ActorArg::Roll {
                scene,
                arid,
                frame,
                place: p,
            } => (
                scene,
                None,
                frame,
                ActorOp::AddFromRollCall {
                    arid,
                    place: place(&p)?,
                },
            ),
            ActorArg::Enter {
                scene,
                arid,
                frame,
                place: p,
            } => {
                let f = match frame {
                    Some(f) => Some(f),
                    None => return fail("enter needs --frame"),
                };
                (
                    scene,
                    Some(arid),
                    f,
                    ActorOp::AddOnStage {
                        arid,
                        place: place(&p)?,
                    },
                )
            }
            ActorArg::Action {
                scene,
                arid,
                action,
                cel,
                freeze,
                frame,
            } => {
                let anid = match action.parse::<i32>() {
                    Ok(n) => n,
                    Err(_) => {
                        let tag = self.actor_template(scene, arid)?;
                        let body = env.body(self.editor()?.doc(), &tag)?;
                        body.template
                            .actions
                            .iter()
                            .position(|a| {
                                // The browser marks moving actions with " *".
                                let n = a.name.trim_end_matches(['*', ' ']);
                                n.eq_ignore_ascii_case(action.trim())
                            })
                            .ok_or_else(|| {
                                let names: Vec<_> = body
                                    .template
                                    .actions
                                    .iter()
                                    .map(|a| a.name.as_str())
                                    .collect();
                                Fail(format!(
                                    "no action \"{action}\" (actions: {})",
                                    names.join(", ")
                                ))
                            })? as i32
                    }
                };
                (
                    scene,
                    Some(arid),
                    frame,
                    ActorOp::Action {
                        arid,
                        anid,
                        cel,
                        freeze,
                    },
                )
            }
            ActorArg::Costume {
                scene,
                arid,
                cmid,
                material,
                set,
                frame,
            } => {
                let costume = match (cmid, material) {
                    (Some(c), None) => Costume::Custom(c),
                    (None, Some(m)) => Costume::Generic {
                        set: set.unwrap_or(0),
                        material: find_entry(&lib, EntryKind::Material, "material", &m)?,
                    },
                    _ => return fail("costume needs --cmid N or --material M --set N"),
                };
                (scene, Some(arid), frame, ActorOp::Costume { arid, costume })
            }
            ActorArg::Rotate {
                scene,
                arid,
                x,
                y,
                z,
                hold,
                frame,
            } => (
                scene,
                Some(arid),
                frame,
                ActorOp::Rotate {
                    arid,
                    x: angle(x)?,
                    y: angle(y)?,
                    z: angle(z)?,
                    forward: !hold,
                },
            ),
            ActorArg::Size {
                scene,
                arid,
                factor,
                frame,
            } => (
                scene,
                Some(arid),
                frame,
                ActorOp::Size {
                    arid,
                    factor: brs(factor)?,
                },
            ),
            ActorArg::Stretch {
                scene,
                arid,
                x,
                y,
                z,
                frame,
            } => (
                scene,
                Some(arid),
                frame,
                ActorOp::Stretch {
                    arid,
                    x: brs(x)?,
                    y: brs(y)?,
                    z: brs(z)?,
                },
            ),
            ActorArg::Normalize {
                scene,
                arid,
                size,
                rotate,
                frame,
            } => {
                let both = !size && !rotate;
                (
                    scene,
                    Some(arid),
                    frame,
                    ActorOp::Normalize {
                        arid,
                        size: size || both,
                        rotate: rotate || both,
                    },
                )
            }
            ActorArg::Freeze { scene, arid, frame } => (
                scene,
                Some(arid),
                frame,
                ActorOp::Freeze { arid, frozen: true },
            ),
            ActorArg::Unfreeze { scene, arid, frame } => (
                scene,
                Some(arid),
                frame,
                ActorOp::Freeze {
                    arid,
                    frozen: false,
                },
            ),
            ActorArg::Exit { scene, arid, frame } => {
                (scene, Some(arid), frame, ActorOp::RemoveFromStage { arid })
            }
            ActorArg::Cut {
                scene,
                arid,
                all,
                frame,
            } => (
                scene,
                Some(arid),
                frame,
                ActorOp::DeleteForward { arid, all },
            ),
            ActorArg::Del { scene, arid } => (scene, Some(arid), None, ActorOp::Delete { arid }),
            ActorArg::Rename { arid, name } => {
                let scene = self.editor()?.cursor().scene.unwrap_or(0);
                (scene, None, None, ActorOp::Rename { arid, name })
            }
            ActorArg::Path { .. } | ActorArg::Text3d { .. } => unreachable!("handled above"),
        };
        let frame = self.actor_frame(scene, arid, frame)?;
        let mut cmd = ActorCommand::new(&env, scene, frame, op);
        self.editor()?.run(&mut cmd)?;
        Ok(cmd.arid.unwrap_or_default())
    }

    /// Run a 3-D text operation; returns the arid (the new one when a change made one).
    fn text3d_op(&mut self, env: &ActorEnv<'_>, op: &Text3dArg) -> Result<i32> {
        let lib = env.library();
        let shape = |s: &Option<String>| -> Result<Option<i32>> {
            s.as_deref()
                .map(|s| {
                    mm_edit::TextTemplate::parse_shape(s).ok_or_else(|| {
                        Fail(format!(
                            "no shape \"{s}\" (shapes: {})",
                            mm_edit::text3d::SHAPE_KEYS.join(", ")
                        ))
                    })
                })
                .transpose()
        };
        let font = |s: &Option<String>| -> Result<Option<mm_core::Tag>> {
            s.as_deref()
                .map(|s| find_entry(lib, EntryKind::Font, "3-D font", s))
                .transpose()
        };
        let material = |s: &Option<String>| -> Result<Option<mm_core::Tag>> {
            s.as_deref()
                .map(|s| find_entry(lib, EntryKind::Material, "material", s))
                .transpose()
        };
        let (scene, arid, frame, op) = match op {
            Text3dArg::Add {
                scene,
                text,
                shape: sh,
                font: f,
                material: m,
                frame,
                place: p,
            } => {
                let font = match font(f)? {
                    Some(t) => t,
                    None => {
                        default_fonts(lib)
                            .first()
                            .ok_or_else(|| Fail("the content has no 3-D fonts".into()))?
                            .tag
                    }
                };
                let op = ActorOp::AddText {
                    text: mm_edit::TextTemplate {
                        text: text.clone(),
                        shape: shape(sh)?.unwrap_or(0),
                        font,
                    },
                    material: material(m)?,
                    place: place(p)?,
                };
                (*scene, None, *frame, op)
            }
            Text3dArg::Edit {
                scene,
                arid,
                text,
                shape: sh,
                font: f,
                material: m,
                frame,
            } => {
                let op = ActorOp::EditText {
                    arid: *arid,
                    text: text.clone(),
                    shape: shape(sh)?,
                    font: font(f)?,
                    material: material(m)?,
                };
                (*scene, Some(*arid), *frame, op)
            }
        };
        let frame = self.actor_frame(scene, arid, frame)?;
        let mut cmd = ActorCommand::new(env, scene, frame, op);
        self.editor()?.run(&mut cmd)?;
        Ok(cmd.arid.unwrap_or_default())
    }

    /// Copy (or cut) to the clipboard; returns what it holds.
    pub fn copy(&mut self, what: &ClipArg, cut: bool) -> Result<&'static str> {
        use mm_edit::{CutCommand, CutWhat};
        let lib = self.lib.clone();
        let env = match &lib {
            Some(l) => Some(ActorEnv::new(l)?),
            None => None,
        };
        let need = || {
            Fail("this needs the content: pass --content PATH (the CD, an .iso or an installed 3D Movie Maker folder) or see `--help`".into())
        };
        let clip = match what {
            ClipArg::Actor {
                scene,
                arid,
                frame,
                all,
            }
            | ClipArg::Path {
                scene,
                arid,
                frame,
                all,
            } => {
                let path = matches!(what, ClipArg::Path { .. });
                let env = env.as_ref().ok_or_else(need)?;
                let frame = self.actor_frame(*scene, Some(*arid), *frame)?;
                if cut && !path {
                    let mut cmd = CutCommand::new(
                        Some(env),
                        *scene,
                        frame,
                        CutWhat::Actor {
                            arid: *arid,
                            all: *all,
                        },
                    );
                    self.editor()?.run(&mut cmd)?;
                    cmd.clip.expect("a cut takes a clip")
                } else if cut {
                    return fail("a path can only be copied");
                } else {
                    self.editor()?
                        .doc()
                        .copy_actor(env, *scene, frame, *arid, *all, path)?
                }
            }
            ClipArg::Text { scene, tbox, frame } => {
                if cut {
                    let frame = match frame {
                        Some(f) => *f,
                        None => self.first_frame(*scene)?,
                    };
                    let mut cmd = CutCommand::new(None, *scene, frame, CutWhat::TextBox(*tbox));
                    self.editor()?.run(&mut cmd)?;
                    cmd.clip.expect("a cut takes a clip")
                } else {
                    self.editor()?.doc().copy_text_box(*scene, *tbox)?
                }
            }
            ClipArg::Scene { scene } => {
                if cut {
                    let mut cmd = CutCommand::new(env.as_ref(), *scene, 0, CutWhat::Scene);
                    self.editor()?.run(&mut cmd)?;
                    cmd.clip.expect("a cut takes a clip")
                } else {
                    self.editor()?.doc().copy_scene(env.as_ref(), *scene)?
                }
            }
        };
        let kind = clip.kind();
        self.clip = Some(clip);
        Ok(kind)
    }

    /// Paste the clipboard; returns what it made, for the user.
    pub fn paste(&mut self, to: &PasteArgs) -> Result<String> {
        use mm_edit::{PasteCommand, Pasted};
        let clip = self
            .clip
            .clone()
            .ok_or_else(|| Fail("the clipboard is empty: copy or cut first".into()))?;
        let lib = self.lib.clone();
        let env = match &lib {
            Some(l) => Some(ActorEnv::new(l)?),
            None => None,
        };
        let is_scene = matches!(clip, mm_edit::Clip::Scene(_));
        let n = self.editor()?.doc().scene_count();
        let scene = to.scene.unwrap_or(if is_scene { n } else { 0 });
        let frame = match (to.frame, is_scene) {
            (Some(f), _) => f,
            (None, true) => 0,
            (None, false) => self.first_frame(scene)?,
        };
        let place = match &to.place {
            Some(p) => {
                let v = xyz_arg(p)?;
                Place::At { x: v.x, z: v.z }
            }
            None => Place::default(),
        };
        let mut cmd = PasteCommand::new(env.as_ref(), scene, frame, clip);
        cmd.onto = to.onto;
        cmd.place = place;
        self.editor()?.run(&mut cmd)?;
        Ok(match cmd.pasted.expect("ran") {
            Pasted::Actor(a) => format!("actor {a}"),
            Pasted::Path(a) => format!("path onto actor {a}"),
            Pasted::TextBox(t) => format!("text box {t}"),
            Pasted::Scene(i) => format!("scene {i}"),
        })
    }

    /// Run a path operation; returns the arid.
    fn path_op(&mut self, env: &ActorEnv<'_>, op: &PathArg) -> Result<i32> {
        let (scene, arid, frame) = match op {
            PathArg::Record {
                scene, arid, frame, ..
            }
            | PathArg::Mouse {
                scene, arid, frame, ..
            }
            | PathArg::Move {
                scene, arid, frame, ..
            }
            | PathArg::Tweak {
                scene, arid, frame, ..
            }
            | PathArg::Fill {
                scene, arid, frame, ..
            } => (*scene, *arid, *frame),
        };
        let frame = self.actor_frame(scene, Some(arid), frame)?;
        let relative = matches!(
            op,
            PathArg::Record { relative: true, .. } | PathArg::Mouse { relative: true, .. }
        );
        let origin = if relative {
            self.editor()?
                .doc()
                .actor_position(env, scene, frame, arid)?
                .0
        } else {
            Xyz::default()
        };
        let op = match op {
            PathArg::Record {
                points,
                freeze,
                ground,
                rejoin,
                ..
            } => {
                let points = points
                    .iter()
                    .map(|p| {
                        let (at, hold) = match p.split_once('@') {
                            Some((at, n)) => (
                                at,
                                n.parse::<u32>()
                                    .map_err(|_| Fail(format!("{p}: expected X,Z@FRAMES")))?,
                            ),
                            None => (p.as_str(), 0),
                        };
                        Ok(PathPoint {
                            at: origin.plus(xyz_arg(at)?),
                            hold,
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                PathOp::Record {
                    arid,
                    input: PathInput::Points(points),
                    freeze: *freeze,
                    ground: *ground,
                    rejoin: *rejoin,
                    cycle: false,
                }
            }
            PathArg::Mouse {
                samples,
                freeze,
                ground,
                rejoin,
                ..
            } => {
                let samples = samples
                    .iter()
                    .map(|m| {
                        let (t, at) = m
                            .split_once(':')
                            .ok_or_else(|| Fail(format!("{m}: expected MS:X,Y,Z")))?;
                        Ok(MouseSample {
                            time: t
                                .parse()
                                .map_err(|_| Fail(format!("{m}: expected MS:X,Y,Z")))?,
                            point: origin.plus(xyz_arg(at)?),
                            freeze: *freeze,
                            cycle: false,
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                PathOp::Record {
                    arid,
                    input: PathInput::Mouse(samples),
                    freeze: *freeze,
                    ground: *ground,
                    rejoin: *rejoin,
                    cycle: false,
                }
            }
            PathArg::Fill { cels, freeze, .. } => PathOp::Record {
                arid,
                input: mm_edit::path::fill_input(*cels),
                freeze: *freeze,
                ground: false,
                rejoin: false,
                cycle: *cels > 0,
            },
            PathArg::Move {
                delta,
                subroute,
                all,
                ground,
                orient,
                ..
            } => PathOp::Move {
                arid,
                delta: xyz_arg(delta)?,
                scope: if *all {
                    MoveScope::Scene
                } else if *subroute {
                    MoveScope::Subroute
                } else {
                    MoveScope::FromHere
                },
                ground: *ground,
                orient: *orient,
            },
            PathArg::Tweak { delta, ground, .. } => PathOp::Tweak {
                arid,
                delta: xyz_arg(delta)?,
                ground: *ground,
            },
        };
        let mut cmd = PathCommand::new(env, scene, frame, op);
        self.editor()?.run(&mut cmd)?;
        Ok(arid)
    }

    /// A sound by name: `user:CNO`, a sound of the movie by name, or a library sound.
    fn sound_tag(&mut self, name: &str) -> Result<mm_core::Tag> {
        let user = |cno: mm_core::ChunkNumber| mm_core::Tag {
            sid: mm_core::SID_USE_CRF,
            ctg: mm_movie::file::tags::MSND,
            cno,
        };
        if let Some(n) = name.strip_prefix("user:") {
            let cno: mm_core::ChunkNumber = n
                .parse()
                .map_err(|_| Fail(format!("{name}: expected user:CNO")))?;
            return Ok(user(cno));
        }
        if let Some(s) = self
            .editor()?
            .doc()
            .sounds()
            .iter()
            .find(|s| s.info.name.eq_ignore_ascii_case(name))
        {
            return Ok(user(s.id.number));
        }
        let lib = self.lib.clone().ok_or_else(|| {
            Fail(format!(
                "no sound \"{name}\" in the movie; library sounds need the content \
                 (--content PATH: the CD, an .iso or an installed 3D Movie Maker folder)"
            ))
        })?;
        Ok(mm_edit::find_sound(&lib, name)?)
    }

    /// Import a WAVE, MP3 or MIDI file; returns its tag.
    fn import(
        &mut self,
        file: &Path,
        name: Option<&str>,
        sty: SoundType,
        pcm: bool,
    ) -> Result<mm_core::Tag> {
        let data = std::fs::read(file).map_err(|e| io_fail(e, file))?;
        let name = match name {
            Some(n) => n.to_string(),
            // FNI::GetLeaf
            None => file
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
        };
        let mut cmd = SoundCommand::new(
            None,
            0,
            0,
            SoundOp::Import {
                name,
                sty,
                file: data.into(),
                pcm,
            },
        );
        self.editor()?
            .run(&mut cmd)
            .map_err(|e| Fail(format!("{}: {e}", file.display())))?;
        Ok(cmd.tag.expect("an import returns its tag"))
    }

    /// Run a sound operation.
    pub fn sound_op(&mut self, op: &SoundArg) -> Result<()> {
        let lib = self.lib.clone();
        let env = lib.as_deref().map(ActorEnv::new).transpose()?;
        let frame_of = |s: &mut Session, scene: usize, who: &SoundWho| -> Result<i32> {
            s.actor_frame(scene, who.actor, who.frame)
        };
        let target = |who: &SoundWho| match who.actor {
            Some(arid) => SoundTarget::Actor {
                arid,
                motion_match: who.motion_match,
            },
            None => SoundTarget::Scene,
        };
        let (scene, frame, op) = match op.clone() {
            SoundArg::Import {
                file,
                name,
                sty,
                pcm,
            } => {
                let tag = self.import(&file, name.as_deref(), sty.into(), pcm)?;
                let _ = writeln!(self.out, "user:{}", tag.cno.0);
                return Ok(());
            }
            SoundArg::List { scene, frame } => {
                let frame = match frame {
                    Some(f) => f,
                    None => self.first_frame(scene)?,
                };
                let mut doc = self.editor()?.doc().clone();
                let here = doc.sounds_at(env.as_ref(), scene, frame)?;
                for h in here {
                    let who = match h.target {
                        SoundTarget::Scene => "scene".to_string(),
                        SoundTarget::Actor { arid, motion_match } => {
                            format!("actor {arid}{}", if motion_match { " match" } else { "" })
                        }
                    };
                    let names: Vec<String> = h
                        .sounds
                        .iter()
                        .map(|t| sound_name(&doc, lib.as_deref(), t))
                        .collect();
                    let _ = writeln!(
                        self.out,
                        "{who} {}: {} volume {:.0}%{}",
                        h.sty.name(),
                        names.join(" then "),
                        f64::from(h.volume) * 100.0 / f64::from(VOLUME_FULL),
                        if h.looping { " loop" } else { "" }
                    );
                }
                return Ok(());
            }
            SoundArg::Add {
                scene,
                sound,
                wav,
                name,
                pcm,
                who,
                looping,
                queue,
                volume,
                sty,
            } => {
                let tag = match (&sound, &wav) {
                    (_, Some(file)) => {
                        let s = sty.map_or(SoundType::Speech, SoundType::from);
                        self.import(file, name.as_deref(), s, pcm)?
                    }
                    (Some(s), None) => self.sound_tag(s)?,
                    (None, None) => return fail("add needs a sound or --wav"),
                };
                let frame = frame_of(self, scene, &who)?;
                let op = SoundOp::Add {
                    target: target(&who),
                    sound: tag,
                    looping,
                    queue,
                    volume: volume.map(vlm).transpose()?,
                    sty: sty.map(SoundType::from),
                };
                (scene, frame, op)
            }
            SoundArg::Del { scene, sty, who } => {
                let frame = frame_of(self, scene, &who)?;
                let op = SoundOp::Remove {
                    target: target(&who),
                    sty: sty.into(),
                };
                (scene, frame, op)
            }
            SoundArg::Volume {
                scene,
                sty,
                volume,
                who,
            } => {
                let frame = frame_of(self, scene, &who)?;
                let op = SoundOp::Volume {
                    target: target(&who),
                    sty: sty.into(),
                    volume: vlm(volume)?,
                };
                (scene, frame, op)
            }
        };
        let mut cmd = SoundCommand::new(env.as_ref(), scene, frame, op);
        self.editor()?.run(&mut cmd)?;
        Ok(())
    }

    /// A text box's first frame (the scene's if there is no such box).
    fn tbox_frame(&mut self, scene: usize, tbox: usize, frame: Option<i32>) -> Result<i32> {
        if let Some(f) = frame {
            return Ok(f);
        }
        let mut doc = self.editor()?.doc().clone();
        let s = doc.open_scene(scene)?;
        Ok(s.tboxes
            .get(tbox)
            .map_or(s.first_frame, |t| t.text_box.first_frame.max(s.first_frame)))
    }

    /// Run a text box operation; returns the box it left (the new one for `add`).
    pub fn text_op(&mut self, op: &TextArg) -> Result<Option<usize>> {
        use mm_movie::text::{Justify, style};
        let mut steps: Vec<TextOp> = Vec::new();
        // Style or colour given to an empty box (kept for typing in this session only).
        let mut unsaved_format = None;
        let (scene, frame) = match op.clone() {
            TextArg::Add {
                scene,
                text,
                rect,
                credits,
                frame,
            } => {
                let frame = match frame {
                    Some(f) => f,
                    None => self.first_frame(scene)?,
                };
                let rect = rect.as_deref().map(rect_arg).transpose()?;
                let n = {
                    let mut doc = self.editor()?.doc().clone();
                    doc.open_scene(scene)?.tboxes.len()
                };
                steps.push(TextOp::Add {
                    rect: rect.unwrap_or(mm_edit::text::DEFAULT_RECT),
                    story: !credits,
                });
                if let Some(t) = text {
                    steps.push(TextOp::Text {
                        tbox: n,
                        range: None,
                        text: t.replace("\\n", "\n"),
                    });
                }
                (scene, frame)
            }
            TextArg::Set {
                scene,
                tbox,
                text,
                at,
            } => {
                steps.push(TextOp::Text {
                    tbox,
                    range: range_arg(&at.range)?,
                    text: text.replace("\\n", "\n"),
                });
                (scene, self.tbox_frame(scene, tbox, at.frame)?)
            }
            TextArg::Move {
                scene,
                tbox,
                rect,
                frame,
            } => {
                steps.push(TextOp::SetRect {
                    tbox,
                    rect: rect_arg(&rect)?,
                });
                (scene, self.tbox_frame(scene, tbox, frame)?)
            }
            TextArg::Format {
                scene,
                tbox,
                font,
                size,
                bold,
                italic,
                underline,
                plain,
                color,
                at,
            } => {
                let range = range_arg(&at.range)?;
                let mut change = |c| {
                    steps.push(TextOp::Format {
                        tbox,
                        range: range.clone(),
                        change: c,
                    })
                };
                if let Some(f) = font {
                    change(CharChange::Font(f));
                }
                if let Some(z) = size {
                    change(CharChange::Size(z));
                }
                if bold || italic || underline || plain {
                    let mut st = 0;
                    if bold {
                        st |= style::BOLD;
                    }
                    if italic {
                        st |= style::ITALIC;
                    }
                    if underline {
                        st |= style::UNDERLINE;
                    }
                    change(CharChange::Style(st));
                }
                if let Some(c) = &color {
                    change(CharChange::Color(color_arg(c, Acr::BLACK)?));
                }
                if bold || italic || underline || plain || color.is_some() {
                    unsaved_format = Some(tbox);
                }
                if steps.is_empty() {
                    return fail("format needs --font, --size, a style or --color");
                }
                (scene, self.tbox_frame(scene, tbox, at.frame)?)
            }
            TextArg::Align {
                scene,
                tbox,
                justify,
                at,
            } => {
                steps.push(TextOp::Align {
                    tbox,
                    range: range_arg(&at.range)?,
                    justify: match justify {
                        JustifyArg::Left => Justify::Left,
                        JustifyArg::Center => Justify::Center,
                        JustifyArg::Right => Justify::Right,
                    },
                });
                (scene, self.tbox_frame(scene, tbox, at.frame)?)
            }
            TextArg::Background {
                scene,
                tbox,
                color,
                frame,
            } => {
                steps.push(TextOp::Background {
                    tbox,
                    color: color_arg(&color, Acr::Clear)?,
                });
                (scene, self.tbox_frame(scene, tbox, frame)?)
            }
            TextArg::Kind {
                scene,
                tbox,
                kind,
                frame,
            } => {
                steps.push(TextOp::Story {
                    tbox,
                    story: matches!(kind, TboxKindArg::Story),
                });
                (scene, self.tbox_frame(scene, tbox, frame)?)
            }
            TextArg::Show { scene, tbox, frame } => {
                steps.push(TextOp::Show { tbox });
                (scene, frame)
            }
            TextArg::Hide { scene, tbox, frame } => {
                steps.push(TextOp::Hide { tbox });
                (scene, frame)
            }
            TextArg::Del { scene, tbox } => {
                steps.push(TextOp::Delete { tbox });
                (scene, self.tbox_frame(scene, tbox, None)?)
            }
        };
        let mut last = None;
        for op in steps {
            let mut cmd = TextCommand::new(scene, frame, op);
            self.editor()?.run(&mut cmd)?;
            last = cmd.tbox;
        }
        if let Some(tbox) = unsaved_format {
            let empty = self
                .editor()?
                .doc()
                .scene(scene)
                .and_then(|s| s.tboxes.get(tbox))
                .is_some_and(|b| b.text_box.text.text.is_empty());
            if empty {
                let w = format!(
                    "text box {tbox} is empty: its style and colour apply to text typed \
                     next in this session, but an empty box can't save them"
                );
                eprintln!("mmedit: warning: {w}");
                self.warnings.push(w);
            }
        }
        Ok(last)
    }

    /// The template of actor `arid` (its roll-call entry).
    fn actor_template(&mut self, _scene: usize, arid: i32) -> Result<mm_core::Tag> {
        Ok(self
            .editor()?
            .doc()
            .roll_call_entry(arid)
            .ok_or_else(|| Fail(format!("no actor {arid} in the roll call")))?
            .template)
    }

    /// The bytes the movie saves as: thumbnails of changed scenes redrawn when the
    /// content is available.
    pub fn save_bytes(&mut self, opts: &SaveOptions) -> Result<Vec<u8>> {
        let lib = self.lib.clone();
        let ed = self.editor()?;
        let (bytes, warnings) = match lib {
            Some(lib) => {
                let (doc, warnings) = mm_edit::thumb::redraw_thumbnails(ed.doc(), &lib)?;
                (doc.to_bytes(opts)?, warnings)
            }
            None => (ed.doc().to_bytes(opts)?, Vec::new()),
        };
        verify_saved(ed.doc(), &bytes)?;
        for w in warnings {
            eprintln!("mmedit: warning: {w}");
            self.warnings.push(w);
        }
        Ok(bytes)
    }

    /// Save to `path` (through a temporary file next to it).
    pub fn save(&mut self, path: &Path, opts: &SaveOptions) -> Result<()> {
        let bytes = self.save_bytes(opts)?;
        write_file(path, &bytes)?;
        self.editor()?.mark_saved();
        Ok(())
    }

    /// Run one script line (already split into words).
    pub fn run_words(&mut self, words: &[String]) -> Result<()> {
        let line = ScriptLine::try_parse_from(words)
            .map_err(|e| Fail(e.render().to_string().trim_end().to_string()))?;
        match &line.cmd {
            ScriptCmd::New { title } => {
                self.check_unsaved()?;
                self.new_movie(title)?;
            }
            ScriptCmd::Open { file } => {
                self.check_unsaved()?;
                self.open(file)?;
            }
            ScriptCmd::Scene { op } => self.scene_op(op)?,
            ScriptCmd::Actor { op } => {
                let arid = self.actor_op(op)?;
                let _ = writeln!(self.out, "actor {arid}");
            }
            ScriptCmd::Sound { op } => self.sound_op(op)?,
            ScriptCmd::Text { op } => {
                if let Some(t) = self.text_op(op)? {
                    let _ = writeln!(self.out, "text box {t}");
                }
            }
            ScriptCmd::Copy { what } => {
                let k = self.copy(what, false)?;
                let _ = writeln!(self.out, "copied {k}");
            }
            ScriptCmd::Cut { what } => {
                let k = self.copy(what, true)?;
                let _ = writeln!(self.out, "cut {k}");
            }
            ScriptCmd::Paste { to } => {
                let p = self.paste(to)?;
                let _ = writeln!(self.out, "{p}");
            }
            ScriptCmd::Title { title } => {
                self.editor()?
                    .run(&mut SceneCommand::Title(title.clone()))?;
            }
            ScriptCmd::Undo { n } => {
                for _ in 0..*n {
                    if !self.editor()?.undo() {
                        return fail("nothing to undo");
                    }
                }
            }
            ScriptCmd::Redo { n } => {
                for _ in 0..*n {
                    if !self.editor()?.redo() {
                        return fail("nothing to redo");
                    }
                }
            }
            ScriptCmd::Save { file, purge_sounds } => {
                let opts = SaveOptions {
                    purge_unused_sounds: *purge_sounds,
                };
                self.save(file, &opts)?;
            }
            ScriptCmd::Info => {
                let lib = self.lib.clone();
                let text = info_text(self.editor()?.doc(), lib.as_deref())?;
                self.out.push_str(&text);
            }
        }
        Ok(())
    }

    /// Run a script: one command per line, words as [`split_words`] splits them.
    pub fn run_script(&mut self, text: &str) -> Result<()> {
        for (n, line) in text.lines().enumerate() {
            let words = split_words(line).map_err(|e| Fail(format!("line {}: {e}", n + 1)))?;
            if words.is_empty() {
                continue;
            }
            self.run_words(&words)
                .map_err(|e| Fail(format!("line {}: {}: {e}", n + 1, line.trim())))?;
        }
        Ok(())
    }
}

/// A sound's name for listings: the movie's or the library's `MSND` name.
fn sound_name(doc: &MovieDoc, lib: Option<&Library>, t: &mm_core::Tag) -> String {
    if t.sid == mm_core::SID_USE_CRF {
        return match doc.user_sound(t.cno) {
            Some(s) => format!("\"{}\" (user:{})", s.info.name, t.cno.0),
            None => format!("user:{} (missing)", t.cno.0),
        };
    }
    lib.and_then(|l| {
        l.entries_of(EntryKind::Sound)
            .find(|e| e.tag == *t)
            .map(|e| format!("\"{}\"", e.name))
    })
    .unwrap_or_else(|| format!("{}:{}", t.sid, t.cno.0))
}

/// Check that `bytes`, saved from `doc`, read back: the movie-level parts, the same
/// number of scenes, and every changed scene decoding without loss (as
/// [`MovieDoc::open_scene`] requires), before anything is overwritten.
pub fn verify_saved(doc: &MovieDoc, bytes: &[u8]) -> Result<()> {
    let mut back = MovieDoc::open(bytes.to_vec())
        .map_err(|e| Fail(format!("the saved movie doesn't read back: {e}")))?;
    if back.scene_count() != doc.scene_count() {
        return fail(format!(
            "the saved movie has {} scenes instead of {}",
            back.scene_count(),
            doc.scene_count()
        ));
    }
    for i in 0..doc.scene_count() {
        if doc.scene(i).is_some_and(|s| s.is_dirty()) {
            back.open_scene(i)
                .map_err(|e| Fail(format!("the saved scene {i} doesn't read back: {e}")))?;
        }
    }
    Ok(())
}

/// Split a script line into words: spaces separate; `"..."` quotes, where a backslash
/// escapes only a following `"` or `\` (so `"C:\Movies\a.3mm"` is a Windows path as
/// written); `'...'` quotes with no escapes at all; `#` at the start of a word starts a comment
/// (`a#b` is one word).
pub fn split_words(line: &str) -> std::result::Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '#' if !in_word => break,
            '"' => {
                in_word = true;
                loop {
                    match chars.next() {
                        None => return Err("unterminated quote".into()),
                        Some('"') => break,
                        Some('\\') => match chars.next_if(|e| matches!(e, '"' | '\\')) {
                            Some(e) => cur.push(e),
                            None => cur.push('\\'),
                        },
                        Some(ch) => cur.push(ch),
                    }
                }
            }
            '\'' => {
                in_word = true;
                loop {
                    match chars.next() {
                        None => return Err("unterminated quote".into()),
                        Some('\'') => break,
                        Some(ch) => cur.push(ch),
                    }
                }
            }
            c if c.is_whitespace() => {
                if in_word {
                    out.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            c => {
                in_word = true;
                cur.push(c);
            }
        }
    }
    if in_word {
        out.push(cur);
    }
    Ok(out)
}

/// Write a file atomically ([`mm_chunky::save_atomic`]): through a uniquely named
/// temporary file in the same directory, created exclusively (never through an existing
/// file or symlink), synced, then renamed over `path`.
pub fn write_file(path: &Path, bytes: &[u8]) -> Result<()> {
    mm_chunky::save_atomic(path, bytes).map_err(|e| Fail(format!("{}: {e}", path.display())))
}

fn transition_name(t: Transition) -> String {
    match t {
        Transition::None => "none".into(),
        Transition::Cut => "cut".into(),
        Transition::FadeToBlack => "fade-black".into(),
        Transition::FadeToWhite => "fade-white".into(),
        Transition::Dissolve => "dissolve".into(),
        Transition::Black => "black".into(),
        Transition::Other(v) => format!("other({v})"),
    }
}

/// A summary of a movie: title, and per scene its frames, transition, background,
/// camera changes, pauses and contents.
pub fn info_text(doc: &MovieDoc, lib: Option<&Library>) -> Result<String> {
    let v = info_json(doc, lib)?;
    let mut s = String::new();
    let _ = writeln!(s, "title: {}", v["title"].as_str().unwrap_or_default());
    let _ = writeln!(s, "scenes: {}", doc.scene_count());
    for sc in v["scenes"].as_array().into_iter().flatten() {
        let _ = writeln!(
            s,
            "  [{}] \"{}\" frames {}..={} transition {} background {} cameras {} pauses {} sounds {} actors {} text boxes {} thumbnail {}",
            sc["index"],
            sc["name"].as_str().unwrap_or_default(),
            sc["first_frame"],
            sc["last_frame"],
            sc["transition"].as_str().unwrap_or_default(),
            sc["background"].as_str().unwrap_or("-"),
            sc["cameras"],
            sc["pauses"],
            sc["sounds"],
            sc["actors"],
            sc["text_boxes"],
            if sc["thumbnail"].as_bool() == Some(true) {
                "yes"
            } else {
                "no"
            },
        );
        for a in sc["cast"].as_array().into_iter().flatten() {
            let arid = a["arid"].as_i64().unwrap_or(-1);
            let name = doc
                .roll_call_entry(arid as i32)
                .map(|e| e.name.clone())
                .unwrap_or_default();
            let _ = writeln!(
                s,
                "      actor {arid} \"{name}\" frames {}..={} events {} route nodes {}",
                a["first_frame"], a["last_frame"], a["events"], a["route"]
            );
        }
        for (k, b) in sc["boxes"].as_array().into_iter().flatten().enumerate() {
            let text: String = b["text"]
                .as_str()
                .unwrap_or_default()
                .replace('\n', " / ")
                .chars()
                .take(40)
                .collect();
            let _ = writeln!(
                s,
                "      text box {k} {} from frame {}{} rect {} \"{text}\"",
                b["kind"].as_str().unwrap_or_default(),
                b["first_frame"],
                match b["end_frame"].as_i64() {
                    Some(e) => format!(" to {}", e - 1),
                    None => String::new(),
                },
                b["rect"],
            );
        }
    }
    let _ = writeln!(s, "roll call: {}", v["roll_call"]);
    let _ = writeln!(s, "sources: {}", v["sources"]);
    for u in v["user_sounds"].as_array().into_iter().flatten() {
        let _ = writeln!(
            s,
            "user sound {} \"{}\" {} {} ms",
            u["sound"].as_str().unwrap_or_default(),
            u["name"].as_str().unwrap_or_default(),
            u["type"].as_str().unwrap_or_default(),
            u["ms"]
        );
    }
    Ok(s)
}

/// [`info_text`] as JSON.
pub fn info_json(doc: &MovieDoc, lib: Option<&Library>) -> Result<serde_json::Value> {
    use serde_json::json;
    let mut doc = doc.clone();
    let mut scenes = Vec::new();
    for i in 0..doc.scene_count() {
        let info = doc.scene_info(i)?;
        let has_thumb = info.thumbnail.is_some();
        let s = doc.open_scene(i)?;
        let bkgd = s.background().map(|t| {
            let name = lib
                .and_then(|l| BackgroundInfo::from_library(l, t).ok())
                .map(|b| format!(" ({})", b.name))
                .unwrap_or_default();
            format!("{}:{}{name}", t.sid, t.cno)
        });
        let mut cameras = Vec::new();
        let mut pauses = Vec::new();
        let mut sounds = 0;
        for e in &s.frame {
            match &e.kind {
                SceneEventKind::Camera(c) => cameras.push(json!([e.frame, c])),
                SceneEventKind::Pause(w) => pauses.push(json!([e.frame, format!("{w:?}")])),
                SceneEventKind::Sound(_) => sounds += 1,
                _ => {}
            }
        }
        let thumb = has_thumb || !matches!(s.thumbnail, mm_edit::Thumb::None);
        let cast: Vec<_> = s
            .actors
            .iter()
            .map(|a| {
                let a = &a.actor;
                json!({
                    "arid": a.arid,
                    "first_frame": a.first_frame,
                    "last_frame": a.last_frame,
                    "events": a.events.len(),
                    "route": a.route.len(),
                })
            })
            .collect();
        let boxes: Vec<_> = s
            .tboxes
            .iter()
            .map(|t| {
                let t = &t.text_box;
                json!({
                    "first_frame": t.first_frame,
                    "end_frame": (t.end_frame != mm_movie::file::NFRM_INVALID).then_some(t.end_frame),
                    "rect": t.rect,
                    "kind": if t.story { "story" } else { "credits" },
                    "text": t.text.plain(),
                })
            })
            .collect();
        scenes.push(json!({
            "index": i,
            "boxes": boxes,
            "name": s.name,
            "first_frame": s.first_frame,
            "last_frame": s.last_frame,
            "transition": transition_name(s.transition),
            "background": bkgd,
            "cameras": cameras,
            "pauses": pauses,
            "sounds": sounds,
            "actors": s.actors.len(),
            "cast": cast,
            "text_boxes": s.tboxes.len(),
            "thumbnail": thumb,
        }));
    }
    let roll: Vec<_> = doc
        .roll_call()
        .iter()
        .map(|e| json!({"name": e.name, "arid": e.arid, "refs": e.ref_count}))
        .collect();
    let sources: Vec<_> = doc
        .sources()
        .iter()
        .map(|(sid, n)| json!([sid, n]))
        .collect();
    let user_sounds: Vec<_> = doc
        .sounds()
        .iter()
        .map(|s| {
            json!({
                "sound": format!("user:{}", s.id.number.0),
                "name": s.info.name,
                "type": s.info.sty.name(),
                "ms": s.info.duration_ms.map(f64::round),
            })
        })
        .collect();
    Ok(json!({
        "title": doc.title(),
        "scenes": scenes,
        "roll_call": roll,
        "sources": sources,
        "user_sounds": user_sounds,
    }))
}

/// Play saved movie bytes to the end: `(pictures, warnings, digest of every picture)`.
pub fn play_check(lib: &Library, bytes: Vec<u8>) -> Result<(usize, Vec<String>, u64)> {
    let movie = Arc::new(Movie::load_bytes(lib, bytes)?);
    let mut warnings = movie.warnings.clone();
    let (digests, nwarn) = mm_edit::diff::playback_digests(movie);
    if nwarn > 0 {
        warnings.push(format!("{nwarn} playback warnings"));
    }
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for d in &digests {
        for b in d.to_le_bytes() {
            h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    Ok((digests.len(), warnings, h))
}

/// A content entry of `kind` by name (case-insensitive) or chunk number.
fn find_entry(lib: &Library, kind: EntryKind, what: &str, s: &str) -> Result<mm_core::Tag> {
    if let Some(e) = lib.find_by_name(s, &[kind]).first() {
        return Ok(e.tag);
    }
    let cno: u32 = s
        .trim()
        .parse()
        .map_err(|_| Fail(format!("no {what} \"{s}\"")))?;
    Ok(lib
        .find_by_cno(kind, cno)
        .ok_or_else(|| Fail(format!("no {what} {cno}")))?
        .tag)
}

/// The 3-D fonts in the order the easel's font browser shows them (`TFTH` by number;
/// the first is the default, `STDIO::FCmdNewSpletter`).
pub fn default_fonts(lib: &Library) -> Vec<&mm_content::Entry> {
    let mut v: Vec<_> = lib.entries_of(EntryKind::Font).collect();
    v.sort_by_key(|e| (e.tag.sid, e.tag.cno));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words() {
        let w = |s: &str| split_words(s).unwrap();
        assert_eq!(
            w("  scene add --bkgd 0 # comment"),
            ["scene", "add", "--bkgd", "0"]
        );
        assert_eq!(w(r#"title "A \"b\" c""#), ["title", r#"A "b" c"#]);
        assert_eq!(w(r#"x "" y"#), ["x", "", "y"]);
        assert_eq!(w("# only a comment"), Vec::<String>::new());
        assert!(split_words(r#"title "open"#).is_err());
        // Windows paths: a backslash escapes only " and \
        assert_eq!(
            w(r#"open "C:\Movies\new one.3mm""#),
            ["open", r"C:\Movies\new one.3mm"]
        );
        assert_eq!(w(r#"x "a\\b\"c\d""#), ["x", r#"a\b"c\d"#]);
        assert_eq!(w(r"open C:\Movies\a.3mm"), ["open", r"C:\Movies\a.3mm"]);
        // single quotes are raw
        assert_eq!(w(r"open 'C:\Movies\'"), ["open", r"C:\Movies\"]);
        assert_eq!(w(r#"title 'say "hi"'"#), ["title", r#"say "hi""#]);
        assert!(split_words("title 'open").is_err());
        // # starts a comment only at the start of a word
        assert_eq!(w("title a#b #c"), ["title", "a#b"]);
        assert_eq!(w(r##"title "x"#y"##), ["title", "x#y"]);
    }

    #[test]
    fn negative_frames_parse() {
        let parse = |s: &str| ScriptLine::try_parse_from(split_words(s).unwrap());
        for line in [
            "scene extend 0 -5",
            "scene chop 0 -2",
            "scene chop-back 0 -3",
            "scene pause 0 -1 click",
            "scene cam 0 1 --frame -4",
            "scene set-bkgd 0 --bkgd x --frame -4",
        ] {
            assert!(parse(line).is_ok(), "{line}: {:?}", parse(line).err());
        }
        let Ok(ScriptLine {
            cmd: ScriptCmd::Scene {
                op: Op::Extend { frame, .. },
            },
        }) = parse("scene extend 0 -5")
        else {
            panic!()
        };
        assert_eq!(frame, -5);
    }

    #[test]
    fn numbers_are_finite_and_in_range() {
        for bad in [
            "NaN,0",
            "inf,0",
            "0,-inf",
            "32768,0",
            "0,1,-40000",
            "1e10,0",
        ] {
            let e = xyz_arg(bad).unwrap_err().0;
            assert!(e.contains("expected"), "{bad}: {e}");
        }
        assert_eq!(xyz_arg("32767,-32767").unwrap().x, 32767 << 16);
        assert!(brs(f64::NAN).is_err());
        assert!(angle(f64::INFINITY).is_err());
        assert_eq!(angle(-90.0).unwrap(), 0xC000);
        let p = |at: &str| {
            place(&PlaceArgs {
                at: Some(at.into()),
                point: None,
            })
        };
        assert!(p("nan,0").is_err());
        assert!(p("0,99999").is_err());
        assert_eq!(
            p("1,-2").unwrap(),
            Place::At {
                x: 1 << 16,
                z: -2 << 16
            }
        );
    }

    #[test]
    fn unsaved_changes_are_not_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("m.3mm");
        let mut s = Session::new(None);
        s.run_script(
            "new A
title B",
        )
        .unwrap();
        assert!(s.check_unsaved().is_err());
        let e = s.run_script("new C").unwrap_err();
        assert!(e.0.contains("unsaved changes"), "{e}");
        let e = s
            .run_script(&format!("open '{}'", out.display()))
            .unwrap_err();
        assert!(e.0.contains("unsaved changes"), "{e}");
        s.run_script(&format!(
            "save '{}'
new C",
            out.display()
        ))
        .unwrap();
        s.check_unsaved().unwrap();
        s.run_script(
            "title D
undo",
        )
        .unwrap();
        s.check_unsaved().unwrap(); // back at the saved state
        s.run_script("title D").unwrap();
        s.discard = true;
        s.run_script("new E").unwrap();
        s.run_script("title F").unwrap();
        s.check_unsaved().unwrap();
    }

    #[test]
    fn saved_scenes_are_decoded_before_writing() {
        let mut s = Session::new(None);
        s.new_movie("T").unwrap();
        let mut scene = mm_edit::SceneDoc::new();
        let bkgd = BackgroundInfo {
            tag: mm_core::Tag::new(2, mm_movie::file::tags::BKGD, 1),
            name: "B".into(),
            cameras: 1,
            sound: None,
            products: Vec::new(),
        };
        scene.set_background(&bkgd, 1);
        // a frame range the reader repairs: the movie-level parts still read back
        scene.last_frame = i32::MAX;
        let ed = s.editor().unwrap();
        ed.doc_mut().insert_scene(0, scene).unwrap();
        let bytes = ed.doc().to_bytes(&SaveOptions::default()).unwrap();
        MovieDoc::open(bytes).unwrap();
        let e = s.save_bytes(&SaveOptions::default()).unwrap_err();
        assert!(e.0.contains("saved scene 0 doesn't read back"), "{e}");
    }

    #[test]
    fn writes_are_atomic_and_never_follow_links() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("m.3mm");
        // the temporary name of old versions, planted as a link to another file
        #[cfg(unix)]
        {
            let victim = dir.path().join("victim");
            std::fs::write(&victim, b"keep").unwrap();
            std::os::unix::fs::symlink(&victim, dir.path().join(".m.3mm.mmedit-tmp")).unwrap();
            write_file(&out, b"one").unwrap();
            assert_eq!(std::fs::read(&victim).unwrap(), b"keep");
            assert_eq!(std::fs::read(&out).unwrap(), b"one");
            std::fs::remove_file(dir.path().join(".m.3mm.mmedit-tmp")).unwrap();
            std::fs::remove_file(&victim).unwrap();
        }
        // concurrent writers each get their own temporary file
        let bodies: Vec<Vec<u8>> = (0..8u8).map(|i| vec![i; 4096]).collect();
        std::thread::scope(|sc| {
            for b in &bodies {
                let out = &out;
                sc.spawn(move || {
                    for _ in 0..20 {
                        write_file(out, b).unwrap();
                    }
                });
            }
        });
        assert!(bodies.contains(&std::fs::read(&out).unwrap()));
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["m.3mm"], "temporary files left");
    }

    #[test]
    fn camera_changes_need_the_background() {
        let mut s = Session::new(None);
        s.new_movie("T").unwrap();
        let mut scene = mm_edit::SceneDoc::new();
        let bkgd = BackgroundInfo {
            tag: mm_core::Tag::new(2, mm_movie::file::tags::BKGD, 1),
            name: "B".into(),
            cameras: 1,
            sound: None,
            products: Vec::new(),
        };
        scene.set_background(&bkgd, 1);
        s.editor()
            .unwrap()
            .doc_mut()
            .insert_scene(0, scene)
            .unwrap();
        let e = s.run_script("scene cam 0 3").unwrap_err();
        assert!(e.0.contains("without the content"), "{e}");
        assert!(!s.editor().unwrap().can_undo());
        s.run_script("scene cam 0 3 --force").unwrap();
        assert_eq!(s.editor().unwrap().doc().scene(0).unwrap().camera_at(1), 3);
    }

    #[test]
    fn script_without_content() {
        let mut s = Session::new(None);
        s.run_script("new \"T\"\ntitle \"U\"\nundo\nredo\ninfo\n")
            .unwrap();
        assert!(s.out.contains("title: U"), "{}", s.out);
        let e = s.run_script("undo\nundo\n").unwrap_err();
        assert!(e.0.starts_with("line 2: undo"), "{e}");
        let e = s.run_script("scene add --bkgd 3").unwrap_err();
        assert!(e.0.contains("needs the content"), "{e}");
    }
}

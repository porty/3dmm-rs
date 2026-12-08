//! The US and UK editions of the 3D Movie Maker CD, and taking the files they differ in
//! from either.
//!
//! The two discs hold the same content with the same chunk numbers. Of the files these
//! tools read, three differ (see `docs/formats/content-library.md`, *Editions*):
//!
//! - `SNDS.3CN`: the same sounds, but some speech recorded again with British voices;
//! - `SOUND.3TH`: the same sound browser items, a few of them named differently;
//! - `TDFS.3CN`: the same 3-D fonts, with a few characters' shapes and widths adjusted.
//!
//! Everything else the tools read (templates, rooms, materials, the other thumbnails) is
//! the same file on both. So either edition's files can stand in for the other's
//! ([`Library::with_edition`]): a movie made with one edition plays with the other, its
//! speech in the other edition's voices. Movies don't record the edition that made them.
//!
//! The edition of a copy of the content is read from the headers of the two small files
//! it rewrote ([`detect`]): the US disc's `SOUND.3TH` and `TDFS.3CN` were written by 3D
//! Movie Maker's build tools (creator `CHMP`, as every other content file), the UK
//! disc's by the chunky file editor (`CHED`), where its sound names and letters were
//! changed. The two creators must name the same edition. `TDFS.3CN`'s chunk count (1,120
//! on the US disc, 1,125 on the UK disc, which keeps five models no font uses) can only
//! rule one out: a count of the other disc makes the edition unknown, and any other count
//! is accepted, as a copy rebuilt by other tools may have one.

use std::sync::{Arc, OnceLock};

use mm_core::ChunkTag;

use crate::{ContentSource, FileKind, FileSlot, Library, MemorySource, Product, SID_3DMM};

/// An edition of the 3D Movie Maker CD.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Edition {
    /// The US disc (`3DMOVIE100`, `3DMOVIE.EXE` 1.0.0.1009).
    Us,
    /// The UK English disc (`3DMOVIEMAKER`, `3DMOVIE.EXE` 1.0.0.1010).
    Uk,
}

impl Edition {
    /// Both editions.
    pub const ALL: [Edition; 2] = [Edition::Us, Edition::Uk];

    /// The settings value and command-line word: `us`, `uk`.
    pub fn key(self) -> &'static str {
        match self {
            Edition::Us => "us",
            Edition::Uk => "uk",
        }
    }

    /// For people: `US`, `UK`.
    pub fn label(self) -> &'static str {
        match self {
            Edition::Us => "US",
            Edition::Uk => "UK",
        }
    }

    /// The other edition.
    pub fn other(self) -> Edition {
        match self {
            Edition::Us => Edition::Uk,
            Edition::Uk => Edition::Us,
        }
    }

    /// `us`, `usa`, `en-us`, `american`; `uk`, `gb`, `en-gb`, `british` (any case).
    pub fn parse(s: &str) -> Option<Edition> {
        match s.trim().to_ascii_lowercase().replace('_', "-").as_str() {
            "us" | "usa" | "en-us" | "american" => Some(Edition::Us),
            "uk" | "gb" | "en-gb" | "british" => Some(Edition::Uk),
            _ => None,
        }
    }
}

impl std::fmt::Display for Edition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

impl std::str::FromStr for Edition {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        Edition::parse(s).ok_or_else(|| format!("unknown edition {s:?}: use us or uk"))
    }
}

/// The sound files: `SNDS.3CN` (the sounds) and `SOUND.3TH` (their browser items and
/// names). They go together: the names belong to the recordings.
pub const SOUND_FILES: [&str; 2] = ["SNDS.3CN", "SOUND.3TH"];

/// The 3-D font file.
pub const FONT_FILES: [&str; 1] = ["TDFS.3CN"];

/// Every file the editions differ in that the tools read.
pub const EDITION_FILES: [&str; 3] = ["SNDS.3CN", "SOUND.3TH", "TDFS.3CN"];

/// `SOUND.3TH`'s and `TDFS.3CN`'s creator on the US disc.
const CREATOR_US: ChunkTag = ChunkTag::new(b"CHMP");
/// `SOUND.3TH`'s and `TDFS.3CN`'s creator on the UK disc.
const CREATOR_UK: ChunkTag = ChunkTag::new(b"CHED");
/// The number of chunks in `TDFS.3CN`: 5 fonts and their 1,115 character models on the US
/// disc; the UK disc's file also keeps 5 models no font refers to. Another count says
/// nothing (a copy rebuilt by other tools).
const TDFS_CHUNKS: [(usize, Edition); 2] = [(1120, Edition::Us), (1125, Edition::Uk)];

/// Which edition's files to use: `edition` for everything the editions differ in,
/// `voices` for the sounds alone (`None`: as `edition`). `None` everywhere: the content
/// as found (the first copy given or found supplies everything).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct EditionChoice {
    /// The edition for the sounds and the 3-D fonts.
    pub edition: Option<Edition>,
    /// The edition for the sounds, over `edition`.
    pub voices: Option<Edition>,
}

impl EditionChoice {
    /// The settings keys: `edition = us|uk` and `voices = us|uk`.
    pub const EDITION_KEY: &'static str = "edition";
    /// See [`EDITION_KEY`](Self::EDITION_KEY).
    pub const VOICES_KEY: &'static str = "voices";

    /// One edition for everything.
    pub fn all(e: Edition) -> Self {
        EditionChoice {
            edition: Some(e),
            voices: None,
        }
    }

    /// The edition wanted for the sounds.
    pub fn sounds(&self) -> Option<Edition> {
        self.voices.or(self.edition)
    }

    /// The edition wanted for the 3-D fonts.
    pub fn fonts(&self) -> Option<Edition> {
        self.edition
    }

    /// Nothing asked for.
    pub fn is_empty(&self) -> bool {
        self.edition.is_none() && self.voices.is_none()
    }

    /// `self` (a lower layer: the settings file, the environment) with what `over` (a
    /// higher one: the environment, the command line) asks for put over it. A layer that
    /// names the `edition` decides the voices too: what it doesn't say about them is "as
    /// the edition", not a lower layer's `voices` (so `--edition us` is the US voices
    /// even when the settings file says `voices = uk`). A layer that names only the
    /// voices keeps the lower layers' edition.
    pub fn overridden_by(self, over: EditionChoice) -> Self {
        if over.edition.is_some() {
            return over;
        }
        EditionChoice {
            edition: self.edition,
            voices: over.voices.or(self.voices),
        }
    }

    /// From `key = value` text (a settings file): values that aren't an edition are
    /// ignored ([`from_values_checked`](Self::from_values_checked) says which).
    pub fn from_values(get: impl Fn(&str) -> Option<String>) -> Self {
        Self::from_values_checked(get, |k| k.to_string(), "").0
    }

    /// [`from_values`](Self::from_values), and a problem for each value that is neither
    /// an edition nor `auto` (or empty: no choice). `name` says how a key is written
    /// where it came from (`edition` in a file, `MM_EDITION` in the environment), and
    /// `place` where that is (` in FILE`, or empty).
    pub fn from_values_checked(
        get: impl Fn(&str) -> Option<String>,
        name: impl Fn(&str) -> String,
        place: &str,
    ) -> (Self, Vec<String>) {
        let mut problems = Vec::new();
        let mut read = |k: &str| {
            let v = get(k)?;
            let t = v.trim();
            if t.is_empty() || t.eq_ignore_ascii_case("auto") {
                return None;
            }
            let e = Edition::parse(t);
            if e.is_none() {
                problems.push(format!(
                    "{} = {t:?}{place} is not an edition (us, uk or auto); ignored",
                    name(k)
                ));
            }
            e
        };
        let c = EditionChoice {
            edition: read(Self::EDITION_KEY),
            voices: read(Self::VOICES_KEY),
        };
        (c, problems)
    }

    /// The environment variable for a settings key: `MM_EDITION`, `MM_VOICES`.
    pub fn env_var(key: &str) -> String {
        format!("MM_{}", key.to_ascii_uppercase())
    }

    /// From `$MM_EDITION` and `$MM_VOICES` (not on `wasm32-unknown-unknown`, which has no
    /// environment).
    pub fn from_env() -> Self {
        Self::from_env_checked().0
    }

    /// [`from_env`](Self::from_env), and a problem for each value that isn't an edition.
    pub fn from_env_checked() -> (Self, Vec<String>) {
        Self::from_values_checked(|k| std::env::var(Self::env_var(k)).ok(), Self::env_var, "")
    }
}

/// What [`Library::with_edition`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EditionUse {
    /// The editions of the 3D Movie Maker content found (in [`Edition`] order).
    pub available: Vec<Edition>,
    /// The edition the sounds come from (`None`: not recognised).
    pub sounds: Option<Edition>,
    /// The edition the 3-D fonts come from (`None`: not recognised).
    pub fonts: Option<Edition>,
    /// What was asked for and isn't there, for people.
    pub notes: Vec<String>,
}

impl EditionUse {
    /// Both editions are there: a choice can change something.
    pub fn can_choose(&self) -> bool {
        self.available.len() > 1
    }

    /// `US`, `UK`, `US, UK voices`, or `` when not recognised.
    pub fn describe(&self) -> String {
        match (self.fonts, self.sounds) {
            (Some(f), Some(s)) if f == s => format!("{f} edition"),
            (Some(f), Some(s)) => format!("{f} edition, {s} voices"),
            (None, Some(s)) => format!("{s} voices"),
            (Some(f), None) => format!("{f} edition"),
            (None, None) => String::new(),
        }
    }
}

/// Whether `p` holds 3D Movie Maker's own content: it has every file the editions differ
/// in (a whole copy, or [`Library::edition_part`]).
fn is_copy(p: &Product) -> bool {
    EDITION_FILES.iter().all(|n| p.slot(n).is_some())
}

/// The edition a creator names.
fn by_creator(creator: ChunkTag) -> Option<Edition> {
    if creator == CREATOR_US {
        Some(Edition::Us)
    } else if creator == CREATOR_UK {
        Some(Edition::Uk)
    } else {
        None
    }
}

/// The edition of a copy of 3D Movie Maker's content: `SOUND.3TH`'s and `TDFS.3CN`'s
/// creators must name the same edition, and `TDFS.3CN`'s chunk count must not be the
/// other disc's (a count that is neither disc's is accepted). `None` for anything else:
/// another product, a copy whose files were saved again by other programs, creators
/// that disagree or a contradicting count, a file that doesn't open.
pub fn detect(p: &Product) -> Option<Edition> {
    if !is_copy(p) {
        return None;
    }
    let sounds = by_creator(p.file("SOUND.3TH").ok()?.header().creator)?;
    let fonts = p.file("TDFS.3CN").ok()?;
    if by_creator(fonts.header().creator)? != sounds {
        return None;
    }
    match TDFS_CHUNKS.iter().find(|(n, _)| *n == fonts.len()) {
        Some(&(_, e)) if e != sounds => None,
        _ => Some(sounds),
    }
}

impl Library {
    /// The edition of 3D Movie Maker's content (sid 2), if recognised ([`detect`]).
    pub fn edition(&self) -> Option<Edition> {
        detect(self.product(SID_3DMM)?)
    }

    /// The editions of every copy of 3D Movie Maker's content in the library: sid 2 and
    /// further copies merged in (with local sids), in [`Edition`] order.
    pub fn editions(&self) -> Vec<Edition> {
        let mut v: Vec<Edition> = self.products.iter().filter_map(detect).collect();
        v.sort();
        v.dedup();
        v
    }

    /// This library with the files the editions differ in ([`SOUND_FILES`],
    /// [`FONT_FILES`]) taken from the editions `choice` asks for, wherever the library
    /// has a copy of them: 3D Movie Maker's own (sid 2), or a further copy merged in
    /// ([`merge`](Self::merge), [`edition_part`](Self::edition_part)). Sid 2 keeps every
    /// other file and its place; the further copies of a recognised edition are left out
    /// of the result (their templates, sounds and thumbnails would be listed twice). An
    /// edition asked for that isn't there is noted, and the content as found is used.
    ///
    /// Cheap: the result shares every opened file with `self`.
    pub fn with_edition(&self, choice: EditionChoice) -> (Library, EditionUse) {
        let mut out = self.clone();
        let mut used = EditionUse {
            available: self.editions(),
            ..EditionUse::default()
        };
        let Some(base) = self.product_index(SID_3DMM, None) else {
            return (out, used);
        };
        let copies: Vec<(usize, Option<Edition>)> = self
            .products
            .iter()
            .enumerate()
            .filter(|(_, p)| is_copy(p))
            .map(|(i, p)| (i, detect(p)))
            .collect();
        let base_edition = copies.iter().find(|(i, _)| *i == base).and_then(|c| c.1);
        // Where each group of files comes from: the copy of the edition asked for, else
        // sid 2's own.
        let mut pick = |want: Option<Edition>, what: &str| -> (usize, Option<Edition>) {
            let Some(want) = want else {
                return (base, base_edition);
            };
            if base_edition == Some(want) {
                return (base, base_edition);
            }
            match copies.iter().find(|(_, e)| *e == Some(want)) {
                Some(&(i, e)) => (i, e),
                None => {
                    let note = format!(
                        "the {} edition's {what} were asked for, but its content isn't here",
                        want.label()
                    );
                    if !used.notes.contains(&note) {
                        used.notes.push(note);
                    }
                    (base, base_edition)
                }
            }
        };
        let (sounds_from, sounds) = pick(choice.sounds(), "sounds");
        let (fonts_from, fonts) = pick(choice.fonts(), "3-D fonts");
        used.sounds = sounds;
        used.fonts = fonts;
        for (names, from) in [
            (&SOUND_FILES[..], sounds_from),
            (&FONT_FILES[..], fonts_from),
        ] {
            if from == base {
                continue;
            }
            let src = &self.products[from];
            for name in names {
                let Some(slot) = src.slot(name) else { continue };
                let slot = FileSlot {
                    source: Some(slot.source.clone().unwrap_or_else(|| src.source.clone())),
                    ..slot.clone()
                };
                let p = &mut out.products[base];
                match p
                    .files
                    .iter_mut()
                    .find(|s| s.name.eq_ignore_ascii_case(name))
                {
                    Some(s) => *s = slot,
                    None => {
                        p.files.push(slot);
                        p.files.sort_by_key(|s| s.name.to_ascii_lowercase());
                    }
                }
            }
        }
        // Further copies of a recognised edition go: their content is sid 2's.
        let drop: Vec<usize> = copies
            .iter()
            .filter(|(i, e)| *i != base && e.is_some())
            .map(|c| c.0)
            .collect();
        let mut i = 0;
        out.products.retain(|_| {
            let keep = !drop.contains(&i);
            i += 1;
            keep
        });
        // The item index and thumbnails stay when nothing changed (they were cloned).
        if sounds_from != base || fonts_from != base || !drop.is_empty() {
            out.index = OnceLock::new();
            out.thumbs = OnceLock::new();
        }
        (out, used)
    }

    /// Only the files the editions differ in ([`EDITION_FILES`]) of 3D Movie Maker's
    /// content (sid 2), as a library of their own: what [`with_edition`](Self::with_edition)
    /// needs from a second edition, to [`merge`](Self::merge) into the first. `None` when
    /// sid 2 isn't a recognised edition.
    ///
    /// With `preload`, the three files are read now and the rest of the content is let go
    /// (a browser holding a disc's files in memory keeps only these); otherwise they are
    /// read when first used, from where the content is.
    pub fn edition_part(&self, preload: bool) -> Option<Library> {
        let p = self.product(SID_3DMM)?;
        detect(p)?;
        let mut files: Vec<FileSlot> = EDITION_FILES
            .iter()
            .filter_map(|n| p.slot(n).cloned())
            .map(|s| FileSlot {
                source: Some(s.source.clone().unwrap_or_else(|| p.source.clone())),
                ..s
            })
            .collect();
        if preload {
            for s in &mut files {
                let f = p.open_slot(s).ok()?;
                let cell = OnceLock::new();
                let _ = cell.set(Ok(f));
                s.cell = Arc::new(cell);
                s.source = None;
            }
        }
        // Described apart from the copy it comes from, so [`merge`](Self::merge) never takes
        // it for that copy.
        let source: Arc<dyn ContentSource> = if preload {
            Arc::new(MemorySource::new(format!(
                "{} (edition files)",
                p.describe()
            )))
        } else {
            Arc::new(PartSource(p.source.clone()))
        };
        files.sort_by_key(|s| s.name.to_ascii_lowercase());
        debug_assert!(files.iter().all(|s| s.kind != FileKind::Movie));
        Some(Library {
            products: vec![Product {
                files,
                source,
                ..p.clone()
            }],
            index: OnceLock::new(),
            thumbs: OnceLock::new(),
        })
    }
}

/// A copy's source, for [`Library::edition_part`]: only the files the editions differ in.
struct PartSource(Arc<dyn ContentSource>);

impl ContentSource for PartSource {
    fn describe(&self) -> String {
        format!("{} (edition files)", self.0.describe())
    }
    fn list(&self) -> mm_core::Result<Vec<String>> {
        Ok(self
            .0
            .list()?
            .into_iter()
            .filter(|n| EDITION_FILES.iter().any(|e| n.eq_ignore_ascii_case(e)))
            .collect())
    }
    fn read(&self, name: &str) -> mm_core::Result<Vec<u8>> {
        self.0.read(name)
    }
}

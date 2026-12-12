//! Source (product) registrations: which `sid` names which product directory.
//!
//! The original never derives sids from the file system. Setup writes one value per
//! product under `HKLM\Software\Microsoft\Microsoft Kids\3D Movie Maker\Products`
//! (`sid = "Long Name/SHORTNAME"`); `APP::_FReadTitlesFromReg` reads them and
//! `TAGM::FMergeGstSource` adds them to the tag manager, then every movie merges its own
//! source list (`GST` child `kchidGstSource` of the `MVIE`, `MOVIE.CPP`), adding only
//! sids the tag manager does not know yet (`TAGM::FAddStnSource`). `TAGM::_FBuildFniHD`
//! finds a sid's directory under `Microsoft Kids` by its long name, then its short name.
//!
//! The sids of add-on products are installation specific: the sample movies record
//! `3 = Playdo/Playdo` on one machine and `5 = playdo1/playdo1` on another. Only 3D Movie
//! Maker's own `2 = "3D Movie Maker/3DMovie"` (`SETUP.STF`) is fixed. [`SourceTable`]
//! holds these registrations; [`SourceTable::builtin`] has the known ones and
//! [`SourceTable::parse_tsv`] reads a `products.tsv` manifest (`sid<TAB>Long/Short` per
//! line, the format the 3dmm-research SDL port uses) to copy an installation's registry.

use mm_core::{Error, Result};

/// Whether two names of a product (its titles' or its directory's) are the same, as
/// Windows compares them: each character's upper case, accented letters too (a movie
/// made beside `ÉTÉ` finds `été`).
pub fn same_name(a: &str, b: &str) -> bool {
    a.chars().map(upcase).eq(b.chars().map(upcase))
}

/// `c` in upper case where that is one character (`ß` stays). As in Windows' table, no
/// other character becomes an ASCII one (`ı`, `ſ`), and the micro sign stays.
fn upcase(c: char) -> char {
    let mut up = c.to_uppercase();
    match (up.next(), up.next()) {
        (Some(u), None) if c.is_ascii() || (!u.is_ascii() && c != 'µ') => u,
        _ => c,
    }
}

/// One registration: `sid = "Long/Short"`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Source {
    /// The source id stored in tags.
    pub sid: i32,
    /// The long directory name (`3D Movie Maker`).
    pub long: String,
    /// The short (8.3, CD) directory name (`3DMovie`); equal to `long` when the title has
    /// no `/`.
    pub short: String,
}

impl Source {
    /// Parse a registry title `"Long/Short"` (`TAGM::_FGetStnSplitOfSid` splits at the
    /// first `/`).
    pub fn new(sid: i32, title: &str) -> Source {
        let (long, short) = title.split_once('/').unwrap_or((title, title));
        Source {
            sid,
            long: long.trim().to_string(),
            short: short.trim().to_string(),
        }
    }

    /// The merged title, `Long/Short`.
    pub fn title(&self) -> String {
        if self.long == self.short {
            self.long.clone()
        } else {
            format!("{}/{}", self.long, self.short)
        }
    }

    /// Whether a directory name is this source's long or short name (case-insensitive,
    /// as `FNI::FDownDir` on Windows).
    pub fn matches_dir(&self, name: &str) -> bool {
        same_name(name, &self.long) || same_name(name, &self.short)
    }

    /// Whether two titles are of one product, as far as the titles tell: they share a
    /// directory name.
    pub fn same_names(&self, other: &Source) -> bool {
        self.matches_dir(&other.long) || self.matches_dir(&other.short)
    }
}

/// The names a product goes by ([`Product::names`](crate::Product::names)): its sid in
/// its library, and what a title in a movie's source list is matched against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductNames {
    /// Its own sid in the library.
    pub sid: i32,
    /// Product name (e.g. `3D Movie Maker`).
    pub name: String,
    /// The directory name.
    pub dir_name: String,
    /// The registration that gave the sid (`"Long/Short"`), if one did.
    pub registration: Option<String>,
}

impl ProductNames {
    /// Whether `title` (`"Long/Short"`) is this product's: one of its names is the
    /// product's, its directory's, or one of its registration's.
    pub fn is_titled(&self, title: &str) -> bool {
        let src = Source::new(self.sid, title);
        src.matches_dir(&self.dir_name)
            || src.matches_dir(&self.name)
            || self
                .registration
                .as_deref()
                .is_some_and(|r| src.same_names(&Source::new(self.sid, r)))
    }

    /// What messages call it: its registered title, or its name.
    pub fn title(&self) -> &str {
        self.registration.as_deref().unwrap_or(&self.name)
    }
}

/// The sid 3D Movie Maker registers for itself (`SETUP.STF`:
/// `...\Products,2,3D Movie Maker/3DMovie`).
pub const SID_3DMM: i32 = 2;

/// First sid handed to product directories that no registration names. Such sids are
/// local to this library: no movie refers to them. Above every sid a content pack can be
/// registered with (`1..=1023`), so a local sid never shadows a pack's.
pub const SID_UNREGISTERED_BASE: i32 = 1024;

/// Registrations known without an installation's registry:
///
/// * `2` — 3D Movie Maker (`SETUP.STF`, fixed on every installation);
/// * `6` — `Virtual3dmm/v3dmm`, the shared source of v3dmm "portable" expansions (the
///   v3dmm manager's defaults for `Type=Portable`, see 3dmm-research
///   `docs/tools/v3dmm-research.md`);
/// * `3`, `4`, `5` — the add-ons found registered on the 3dmm-research reference
///   installation (`N3DMM EXPANSION/N3DMMExp`, Nickelodeon 3D Movie Maker's expansion;
///   `Doraemon Character Kit/DORAEMON`; `Expansions/EXPANSIONS`). Other installations
///   may use these numbers for other products; they only apply when a directory with
///   that name exists, and a `products.tsv` or [`SourceTable::insert`] overrides them.
pub const BUILTIN_SOURCES: &[(i32, &str)] = &[
    (SID_3DMM, "3D Movie Maker/3DMovie"),
    (3, "N3DMM EXPANSION/N3DMMExp"),
    (4, "Doraemon Character Kit/DORAEMON"),
    (5, "Expansions/EXPANSIONS"),
    (6, "Virtual3dmm/v3dmm"),
];

/// A set of registrations, at most one per sid.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceTable {
    sources: Vec<Source>,
}

impl SourceTable {
    /// An empty table.
    pub fn new() -> Self {
        Self::default()
    }

    /// The [`BUILTIN_SOURCES`].
    pub fn builtin() -> Self {
        let mut t = Self::new();
        for &(sid, title) in BUILTIN_SOURCES {
            t.insert(sid, title);
        }
        t
    }

    /// Register (or replace) `sid = title`. Replacing also drops any other sid with the
    /// same directory names, so an override moves a product instead of duplicating it.
    pub fn insert(&mut self, sid: i32, title: &str) -> &mut Self {
        let s = Source::new(sid, title);
        self.sources
            .retain(|o| o.sid != sid && !(o.matches_dir(&s.long) || o.matches_dir(&s.short)));
        self.sources.push(s);
        self
    }

    /// Add `sid = title` only if `sid` is not registered yet (`TAGM::FAddStnSource`).
    /// Returns whether it was added.
    pub fn merge(&mut self, sid: i32, title: &str) -> bool {
        if self.get(sid).is_some() {
            return false;
        }
        self.sources.push(Source::new(sid, title));
        true
    }

    /// The registration of `sid`.
    pub fn get(&self, sid: i32) -> Option<&Source> {
        self.sources.iter().find(|s| s.sid == sid)
    }

    /// The registration whose long or short name is `dir_name`, if any (the first
    /// inserted wins).
    pub fn sid_of_dir(&self, dir_name: &str) -> Option<i32> {
        self.sources
            .iter()
            .find(|s| s.matches_dir(dir_name))
            .map(|s| s.sid)
    }

    /// All registrations.
    pub fn iter(&self) -> impl Iterator<Item = &Source> {
        self.sources.iter()
    }

    /// Parse a `products.tsv` manifest: one `sid<TAB>Long/Short` per line; blank lines and
    /// lines starting with `#` are ignored. Later lines override earlier ones.
    pub fn parse_tsv(text: &str) -> Result<SourceTable> {
        let mut t = SourceTable::new();
        for (i, line) in text.lines().enumerate() {
            let line = line.trim_end_matches('\r');
            if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            let (sid, title) = line
                .split_once('\t')
                .ok_or_else(|| Error::invalid(format!("products.tsv line {}: no tab", i + 1)))?;
            let sid: i32 = sid.trim().parse().map_err(|_| {
                Error::invalid(format!("products.tsv line {}: bad sid {sid:?}", i + 1))
            })?;
            if sid <= 0 || title.trim().is_empty() {
                return Err(Error::invalid(format!(
                    "products.tsv line {}: sid must be positive and the title non-empty",
                    i + 1
                )));
            }
            t.insert(sid, title);
        }
        Ok(t)
    }

    /// `self` with every registration of `other` inserted over it.
    pub fn overridden_by(mut self, other: &SourceTable) -> SourceTable {
        for s in other.iter() {
            self.insert(s.sid, &s.title());
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_and_titles() {
        let t = SourceTable::builtin();
        assert_eq!(t.sid_of_dir("3d movie maker"), Some(SID_3DMM));
        assert_eq!(t.sid_of_dir("3DMOVIE"), Some(SID_3DMM));
        assert_eq!(t.sid_of_dir("content-files"), None);
        assert_eq!(t.get(2).unwrap().title(), "3D Movie Maker/3DMovie");
        assert_eq!(Source::new(7, "Solo").short, "Solo");
    }

    #[test]
    fn names_compare_as_in_windows() {
        for (a, b) in [
            ("ÉTÉ/ETE", "été/ete"),
            ("ÿ", "Ÿ"),
            ("Œuvre", "œuvre"),
            ("ж", "Ж"),
        ] {
            assert!(same_name(a, b) && same_name(b, a), "{a} {b}");
        }
        for (a, b) in [
            ("été", "ete"),
            ("ß", "SS"),
            ("ı", "I"),
            ("ſ", "s"),
            ("µ", "Μ"),
            ("a", "ab"),
        ] {
            assert!(!same_name(a, b) && !same_name(b, a), "{a} {b}");
        }
        assert!(Source::new(0, "Été/ETE").same_names(&Source::new(0, "other/ÉTÉ")));
        let own = ProductNames {
            sid: 9,
            name: "ÉTÉ".into(),
            dir_name: "ÎLE".into(),
            registration: Some("Noël/NOËL~1".into()),
        };
        for t in ["été", "x/île", "NOËL", "x/noël~1"] {
            assert!(own.is_titled(t), "{t}");
        }
    }

    #[test]
    fn tsv_overrides_and_merge() {
        let m = SourceTable::parse_tsv("# mine\r\n3\tPlaydo/Playdo\r\n\n12\tThe Playdo1/Playdo1\n")
            .unwrap();
        let t = SourceTable::builtin().overridden_by(&m);
        assert_eq!(t.sid_of_dir("playdo"), Some(3));
        assert_eq!(t.sid_of_dir("N3DMMExp"), None, "sid 3 was re-registered");
        assert_eq!(t.sid_of_dir("PLAYDO1"), Some(12));
        let mut t = t;
        assert!(!t.merge(3, "Other/Other"), "existing sids are kept");
        assert!(t.merge(40, "Other/Other"));
        assert!(SourceTable::parse_tsv("x\ty").is_err());
        assert!(SourceTable::parse_tsv("3 Playdo").is_err());
        assert!(SourceTable::parse_tsv("0\tx").is_err());
    }
}

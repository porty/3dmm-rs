//! The movie's source list when an edit brings content in: which product each number
//! (`sid`) means, checked before anything is changed.
//!
//! A tag names its product by a number, and the movie's source list says which product
//! the number is (`TAGM::FMergeGstSource`). Add-on products have the numbers they were
//! installed under, so two packs can have the same one, in different movies or
//! installations. An edit brings tags with the library's numbers, or with another movie's
//! (paste); here they get the meaning this movie's list gives them. So an edit is refused
//! when the movie uses the number for another product (tags are not renumbered), when the
//! product has no title to list, and when a movie file can't hold the title.

use std::cell::RefCell;

use mm_content::{Crf, Library, ProductNames, SID_3DMM, Source, SourceTable};
use mm_core::stn::{Osk, encode_st};
use mm_core::{Error, Result, SID_USE_CRF, Tag};
use mm_movie::play::actor::{EditLookup, SoundFacts};

use crate::doc::MovieDoc;
use crate::ops::BackgroundInfo;

/// Whether a title is of the same product as another: they share a name, or `lib` has a
/// product both are names of.
fn same_product(lib: Option<&Library>, a: &str, b: &str) -> bool {
    Source::new(0, a).same_names(&Source::new(0, b))
        || lib.is_some_and(|l| {
            (l.products().iter()).any(|p| {
                let p = p.names();
                p.is_titled(a) && p.is_titled(b)
            })
        })
}

/// A title is written as retail writes it (Windows-1252, at most 255 characters).
fn check_title(title: &str) -> Result<()> {
    encode_st(title, Osk::SbWin).map(|_| ()).map_err(|e| {
        let shown: String = title.chars().take(60).collect();
        let more = if shown.len() < title.len() { "..." } else { "" };
        Error::invalid(format!(
            "a movie can't name the content pack \"{shown}{more}\" ({e}): give it a title of at most 255 Windows-1252 characters in its products.tsv (`sid<TAB>Long name/Short name`)"
        ))
    })
}

fn clash(sid: i32, theirs: &str, ours: &str) -> Error {
    Error::invalid(format!(
        "\"{theirs}\" has product number {sid}, which this movie uses for \"{ours}\": content of two packs with one number can't be in the same movie. Give \"{theirs}\" another number (1 to 1023) in its products.tsv (`sid<TAB>Long name/Short name`)"
    ))
}

/// The title a movie lists a product under: its registration (a content pack's
/// `products.tsv`), else the built-in one of its number.
fn listed_title(own: Option<&ProductNames>, sid: i32) -> Option<String> {
    own.and_then(|p| p.registration.clone())
        .or_else(|| SourceTable::builtin().get(sid).map(|s| s.title()))
}

fn own_names(lib: Option<&Library>, sid: i32) -> Option<ProductNames> {
    lib.and_then(|l| l.product(sid)).map(|p| p.names())
}

/// The title a movie lists product `sid` under; fails when it can't.
fn check_listable(own: Option<&ProductNames>, sid: i32) -> Result<String> {
    if let Some(title) = listed_title(own, sid) {
        return check_title(&title).map(|()| title);
    }
    let what = own.map_or_else(
        || format!("sid {sid}"),
        |p| format!("\"{}\" (sid {sid})", p.name),
    );
    Err(Error::invalid(format!(
        "product {what} has no registration, so a saved movie could not find its content again: give its directory a products.tsv (`sid<TAB>Long name/Short name`; content packs have one)"
    )))
}

/// The library's sounds as a movie's tags name them, for the sounds an action brings
/// with it (`_FAddAevDefMm`). One whose product the movie could not list is as if it were
/// not there: retail skips a sound it can't read.
pub struct LibrarySounds<'a> {
    lib: &'a Library,
    crf: Crf,
    listed: Vec<i32>,
    /// The products read that the movie doesn't list yet
    /// ([`MovieDoc::ensure_sound_sources`]).
    used: RefCell<Vec<i32>>,
}

impl<'a> LibrarySounds<'a> {
    pub(crate) fn new(lib: &'a Library, crf: Crf, doc: &MovieDoc) -> LibrarySounds<'a> {
        LibrarySounds {
            lib,
            crf,
            listed: doc.sources.iter().map(|(s, _)| *s).collect(),
            used: RefCell::default(),
        }
    }

    pub(crate) fn used(self) -> Vec<i32> {
        self.used.into_inner()
    }
}

impl EditLookup for LibrarySounds<'_> {
    fn sound(&self, tag: &Tag) -> Option<SoundFacts> {
        let r = self.lib.resolve_in(tag, &self.crf).ok()??;
        let info = mm_movie::SoundInfo::from_chunk(&r.file, r.chunk()?).ok()?;
        if !self.listed.contains(&tag.sid) {
            check_listable(own_names(Some(self.lib), tag.sid).as_ref(), tag.sid).ok()?;
            self.used.borrow_mut().push(tag.sid);
        }
        Some(SoundFacts {
            volume: info.default_volume,
            sty: info.sty,
            no_sound: info.data.is_none(),
        })
    }
}

/// The movie's source list, `(sid, "Long/Short")`. Read as a slice; only
/// [`register`](Self::register) adds to it, so every title in it can be written.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SourceList(Vec<(i32, String)>);

impl SourceList {
    /// As a movie file has it.
    pub(crate) fn loaded(sources: Vec<(i32, String)>) -> SourceList {
        SourceList(sources)
    }

    /// Name product `sid`, unless it is named already (or is the movie itself).
    /// Fails when it has no title or one that a movie can't hold. Whether it was added.
    fn register(&mut self, sid: i32, title: Title<'_>) -> Result<bool> {
        if sid == SID_USE_CRF || self.iter().any(|(s, _)| *s == sid) {
            return Ok(false);
        }
        let title = match title {
            Title::As(title) => title.to_string(),
            Title::Of(own) => check_listable(own, sid)?,
        };
        check_title(&title)?;
        self.0.push((sid, title));
        Ok(true)
    }
}

/// The title [`SourceList::register`] names a product by.
enum Title<'a> {
    /// This one (another movie's).
    As(&'a str),
    /// The product's own ([`listed_title`]).
    Of(Option<&'a ProductNames>),
}

impl std::ops::Deref for SourceList {
    type Target = [(i32, String)];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl MovieDoc {
    fn register(&mut self, sid: i32, title: Title<'_>) -> Result<()> {
        self.dirty |= self.sources.register(sid, title)?;
        Ok(())
    }

    /// List the products an edit's sounds came from.
    pub(crate) fn ensure_sound_sources(&mut self, lib: &Library, used: &[i32]) -> Result<()> {
        (used.iter()).try_for_each(|sid| self.ensure_source_in(Some(lib), *sid))
    }

    /// The title the movie's source list gives product `sid`.
    pub(crate) fn listed_source(&self, sid: i32) -> Option<&str> {
        (self.sources.iter())
            .find(|(s, _)| *s == sid)
            .map(|(_, t)| t.as_str())
    }

    /// Make sure the source list names product `sid` (design §7): add its
    /// `"Long/Short"` title from the built-in registrations if it is missing. Fails when
    /// there is none.
    pub fn ensure_source(&mut self, sid: i32) -> Result<()> {
        self.register(sid, Title::Of(None))
    }

    /// [`ensure_source`](Self::ensure_source), preferring the title `lib`'s product with
    /// that sid was registered under (a content pack's `products.tsv`), as
    /// `TAGM::FMergeGstSource` records the installed product's registry title. Fails when
    /// a movie can't hold it ([`check_source`](Self::check_source) tells beforehand).
    pub fn ensure_source_in(&mut self, lib: Option<&Library>, sid: i32) -> Result<()> {
        self.register(sid, Title::Of(own_names(lib, sid).as_ref()))
    }

    /// Add a product to the source list under `title`, unless its number is there.
    pub(crate) fn ensure_source_titled(&mut self, sid: i32, title: &str) -> Result<()> {
        self.register(sid, Title::As(title))
    }

    /// [`ensure_source`](Self::ensure_source) for a background and its default sound.
    pub(crate) fn ensure_background_source(&mut self, bkgd: &BackgroundInfo) -> Result<()> {
        (bkgd.sids()).try_for_each(|sid| self.register(sid, Title::Of(bkgd.product(sid))))
    }

    /// Fail when content of `lib`'s product `sid` can't go in this movie:
    ///
    /// * the movie uses the number for another product (its tags would name that one's
    ///   content). 3D Movie Maker's own number is the same everywhere, whatever the
    ///   edition;
    /// * or it doesn't name the number, and a saved movie could not find the content
    ///   again: the product has no registered title (a directory without a
    ///   `products.tsv`), or one that a movie can't hold.
    pub fn check_source(&self, lib: &Library, sid: i32) -> Result<()> {
        self.check_names(own_names(Some(lib), sid).as_ref(), sid)
    }

    /// [`check_source`](Self::check_source) for a background and its default sound.
    pub(crate) fn check_background_source(&self, bkgd: &BackgroundInfo) -> Result<()> {
        (bkgd.sids()).try_for_each(|sid| self.check_names(bkgd.product(sid), sid))
    }

    fn check_names(&self, own: Option<&ProductNames>, sid: i32) -> Result<()> {
        match (self.listed_source(sid), own) {
            (Some(t), Some(p)) if sid != SID_3DMM && !t.trim().is_empty() && !p.is_titled(t) => {
                Err(clash(sid, p.title(), t))
            }
            _ => self.check_listed_names(own, sid),
        }
    }

    /// Fail when the movie neither names product `sid` nor can: for tags that have the
    /// meaning the movie's own list gives them already (the roll call's, a pasted
    /// actor's).
    pub(crate) fn check_listed(&self, lib: &Library, sid: i32) -> Result<()> {
        self.check_listed_names(own_names(Some(lib), sid).as_ref(), sid)
    }

    fn check_listed_names(&self, own: Option<&ProductNames>, sid: i32) -> Result<()> {
        if sid == SID_USE_CRF || self.listed_source(sid).is_some() {
            return Ok(());
        }
        check_listable(own, sid).map(|_| ())
    }

    /// Fail when the products of a clip can't go in this movie: `titled` as the movie it
    /// came from names them, `unnamed` the numbers that one doesn't name (there they are
    /// `lib`'s own). A title can't change what a number means that the movie uses without
    /// naming it: `lib`'s product with it.
    pub(crate) fn check_pasted_sources(
        &self,
        lib: Option<&Library>,
        titled: &[(i32, String)],
        unnamed: &[i32],
    ) -> Result<()> {
        for (sid, title) in titled {
            match self.listed_source(*sid) {
                Some(t) => {
                    let known = *sid == SID_3DMM || t.trim().is_empty() || title.trim().is_empty();
                    if !known && !same_product(lib, title, t) {
                        return Err(clash(*sid, title, t));
                    }
                }
                None => {
                    check_title(title)?;
                    if *sid == SID_3DMM || title.trim().is_empty() {
                        continue;
                    }
                    let own = own_names(lib, *sid);
                    let same = own.as_ref().is_some_and(|p| p.is_titled(title));
                    if !same && self.uses_unlisted(*sid)? {
                        let ours = match own {
                            Some(p) => p.title().to_string(),
                            None => format!("product {sid} of the library"),
                        };
                        return Err(clash(*sid, title, &ours));
                    }
                }
            }
        }
        for sid in unnamed {
            if self.listed_source(*sid).is_some() {
                self.check_names(own_names(lib, *sid).as_ref(), *sid)?;
            }
        }
        Ok(())
    }
}

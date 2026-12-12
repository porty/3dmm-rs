//! 3-D text actors (editor milestone M10): the templates of new and changed 3-D text.
//!
//! A 3-D text actor's template lives in the movie: a `TMPL` whose data is only the
//! `TMPLF` (rest angles 0, `grftmpl = ftmplTdt`) and whose name is the text, with a
//! `TDT ` child (chid 0) holding the shape and the tag of the 3-D font
//! (`TDT::FWrite`). Everything else (one body part per character, the 16 actions) is
//! generated from the font ([`mm_movie::tdt`]).
//!
//! Retail writes that template into the working file when the easel's OK is pressed
//! (`MVIE::FInsTdt` for a new actor, `MVIE::FChangeActrTdt` when the text, shape or font
//! of an actor changed), at the lowest free `TMPL` and `TDT ` numbers
//! (`CFL::_GetUniqueCno`), and the actor's `ACTR` adopts it when the scene is written.
//! Here the template is kept in the document ([`NewTextTemplate`]) with the numbers
//! chosen then, and written when the movie is saved, before the scenes, as a loner the
//! `ACTR`s adopt; an unused one is collected (`_FDoMtrlTmplGC`).
//!
//! The operations themselves are [`crate::ActorOp::AddText`] and
//! [`crate::ActorOp::EditText`].

use std::sync::Arc;

use mm_chunky::{ChunkData, ChunkId, ChunkyDoc};
use mm_core::{ByteOrder, ChunkNumber, Error, Result, SID_USE_CRF, Tag};
use mm_movie::encode::{self, Format};
use mm_movie::file::tags;
use mm_movie::load::Body;
use mm_movie::tdt::TdtInfo;

use crate::actor::ActorEnv;
use crate::doc::MovieDoc;

/// `TDF `: a 3-D font.
pub const TDF: mm_core::ChunkTag = mm_core::ChunkTag::new(b"TDF ");

/// The longest 3-D text the easel accepts (`kcchMaxTdt`, `SRC/STUDIO/ESL.CPP`).
pub const MAX_TEXT: usize = 50;

/// Number of shapes (`tdtsLim`).
pub const SHAPE_COUNT: i32 = 10;

/// Short names of the shapes (`tdts*`, `INC/TDT.H`), in `tdts` order, for scripts.
pub const SHAPE_KEYS: [&str; 10] = [
    "normal",
    "arch",
    "circle-y",
    "large-middle",
    "arch-negative",
    "arch-z",
    "circle-z",
    "vertical",
    "grow-right",
    "grow-left",
];

/// `swPad` of a new `TMPLF`: `TMPL::_FWriteTmplf` leaves it uninitialised, and the stack
/// of the shipped Studio holds 0x4D there (53 of the 55 3-D text templates in the
/// samples; the other two have 0x4C).
pub const TMPLF_PAD: i16 = 0x4D;

/// The parts of a 3-D text template the user chooses: the text, the shape and the font.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextTemplate {
    /// The text (Windows-1252; at most [`MAX_TEXT`] characters).
    pub text: String,
    /// `tdts`, 0..[`SHAPE_COUNT`].
    pub shape: i32,
    /// The 3-D font (`TDF `), e.g. `2:TDF :0` ("Arial MT", the Studio's default).
    pub font: Tag,
}

impl TextTemplate {
    /// The shape's number from its [`SHAPE_KEYS`] name or number.
    pub fn parse_shape(s: &str) -> Option<i32> {
        if let Ok(n) = s.parse::<i32>() {
            return (0..SHAPE_COUNT).contains(&n).then_some(n);
        }
        SHAPE_KEYS
            .iter()
            .position(|k| k.eq_ignore_ascii_case(s))
            .map(|i| i as i32)
    }
}

/// A 3-D text template made since the movie was loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTextTemplate {
    pub(crate) tmpl: ChunkId,
    pub(crate) tdt: ChunkId,
    pub(crate) text: String,
    pub(crate) info: TdtInfo,
}

/// The `TMPLF` of a new 3-D text template (`TDT::PtdtNew`: rest angles 0;
/// `_FInitLists`: `ftmplTdt`).
pub fn template_data() -> [u8; encode::TMPLF_SIZE] {
    encode::template_header(
        &mm_model::tmpl::TemplateHeader {
            order: ByteOrder::Little,
            rest: [0; 3],
            pad: TMPLF_PAD,
            flags: mm_model::tmpl::FTMPL_TDT,
        },
        Format::RETAIL.osk,
    )
}

impl NewTextTemplate {
    /// The tag actors use for it.
    pub fn tag(&self) -> Tag {
        Tag::new(SID_USE_CRF, tags::TMPL, self.tmpl.number)
    }

    /// `TDT::FWrite`: the `TMPL` (a loner, named by the text) and its `TDT ` child.
    pub(crate) fn write(&self, doc: &mut ChunkyDoc, fmt: Format) -> Result<()> {
        doc.insert(self.tmpl, ChunkData::Raw(template_data().to_vec()))?;
        doc.set_name(self.tmpl, &self.text)?;
        doc.set_loner(self.tmpl, true)?;
        doc.insert(
            self.tdt,
            ChunkData::Raw(encode::tdt_header(&self.info, fmt).to_vec()),
        )?;
        doc.adopt_child(self.tmpl, self.tdt, 0)?;
        Ok(())
    }

    /// The template, built as `TDT::_FInit` builds it.
    pub(crate) fn body(&self, env: &ActorEnv<'_>, doc: &MovieDoc) -> Result<Body> {
        mm_movie::load::text_body(
            env.library(),
            &env.crf(doc, &self.info.font),
            self.tag(),
            mm_movie::Source::Movie,
            &template_data(),
            &self.text,
            self.info,
        )
    }
}

/// Whether text is empty or only spaces: `FChangeActrTdt` deletes the actor then, and
/// the easel treats a new one as cancelled (only `' '` counts, as there).
pub fn is_blank(text: &str) -> bool {
    text.chars().all(|c| c == ' ')
}

impl MovieDoc {
    /// A 3-D text template made in this session, by its tag.
    pub(crate) fn new_text_template(&self, tag: &Tag) -> Option<&NewTextTemplate> {
        if tag.sid != SID_USE_CRF || tag.ctg != tags::TMPL {
            return None;
        }
        self.text_templates
            .iter()
            .find(|t| t.tmpl.number == tag.cno)
    }

    /// Whether the movie has `TMPL` `id`, loaded or made in this session.
    pub(crate) fn has_template(&self, id: ChunkId) -> bool {
        self.chunks.contains(id) || self.text_templates.iter().any(|t| t.tmpl == id)
    }

    /// The font of the 3-D text template `tag`, if the movie has it.
    pub(crate) fn text_font(&self, tag: &Tag) -> Option<Tag> {
        if tag.sid != SID_USE_CRF || tag.ctg != tags::TMPL {
            return None;
        }
        if let Some(t) = self.new_text_template(tag) {
            return Some(t.info.font);
        }
        let info = TdtInfo::load(&self.snapshot, ChunkId::new(tag.ctg, tag.cno)).ok()?;
        Some(info.font)
    }

    /// The text, shape and font of a 3-D text template the movie has (`TDT::GetInfo`).
    pub fn text_template_info(&self, env: &ActorEnv<'_>, tag: &Tag) -> Result<TextTemplate> {
        if let Some(t) = self.new_text_template(tag) {
            return Ok(TextTemplate {
                text: t.text.clone(),
                shape: t.info.shape,
                font: t.info.font,
            });
        }
        let body = env.body(self, tag)?;
        let t = body
            .text
            .as_ref()
            .ok_or_else(|| Error::invalid(format!("{} is not 3-D text", body.name())))?;
        Ok(TextTemplate {
            text: t.text.clone(),
            shape: t.shape,
            font: t.font,
        })
    }

    /// Check a template as the easel would let it be made, and build it: a shape of
    /// `tdtsLim`, a font of the library, text that is not blank, at most
    /// [`MAX_TEXT`] characters of Windows-1252, every one with a model in the font
    /// (`TDF::PmodlFetch` fails otherwise and the easel keeps the old text).
    pub(crate) fn check_text_template(
        &self,
        env: &ActorEnv<'_>,
        t: &TextTemplate,
    ) -> Result<Arc<Body>> {
        if !(0..SHAPE_COUNT).contains(&t.shape) {
            return Err(Error::invalid(format!(
                "3-D text shape {} (there are {SHAPE_COUNT})",
                t.shape
            )));
        }
        if t.font.sid == SID_USE_CRF || t.font.ctg != TDF {
            return Err(Error::invalid(format!(
                "{} is not a 3-D font of the library",
                mm_movie::load::show_tag(&t.font)
            )));
        }
        if is_blank(&t.text) {
            return Err(Error::invalid(
                "3-D text needs a character other than a space",
            ));
        }
        let bytes = mm_core::stn::encode_cp1252(&t.text)
            .ok_or_else(|| Error::invalid("3-D text must be Windows-1252 characters"))?;
        if bytes.len() > MAX_TEXT {
            return Err(Error::invalid(format!(
                "3-D text of {} characters (at most {MAX_TEXT})",
                bytes.len()
            )));
        }
        let probe = NewTextTemplate {
            tmpl: ChunkId::new(tags::TMPL, ChunkNumber(u32::MAX)),
            tdt: ChunkId::new(tags::TDT, ChunkNumber(u32::MAX)),
            text: t.text.clone(),
            info: TdtInfo {
                shape: t.shape,
                font: t.font,
            },
        };
        let body = probe.body(env, self)?;
        if let Some(text) = &body.text
            && let Some(&c) = text.missing_chars.first()
        {
            return Err(Error::invalid(format!(
                "the 3-D font has no character {:?}",
                mm_core::stn::decode_single_byte(&[c], mm_core::stn::Osk::SbWin)
            )));
        }
        Ok(Arc::new(body))
    }

    /// `TDT::FWrite` into the working file: the template gets the lowest free `TMPL`
    /// and `TDT ` numbers, and is written when the movie is saved. Returns its tag.
    pub(crate) fn add_text_template(&mut self, t: &TextTemplate) -> Result<Tag> {
        let free = |tag: mm_core::ChunkTag, taken: &dyn Fn(ChunkId) -> bool| {
            (0..=u32::MAX)
                .map(|n| ChunkId::new(tag, ChunkNumber(n)))
                .find(|id| !self.chunks.contains(*id) && !taken(*id))
                .ok_or_else(|| Error::too_large(format!("no free {tag} number")))
        };
        let tmpl = free(tags::TMPL, &|id| {
            self.text_templates.iter().any(|t| t.tmpl == id)
        })?;
        let tdt = free(tags::TDT, &|id| {
            self.text_templates.iter().any(|t| t.tdt == id)
        })?;
        let n = NewTextTemplate {
            tmpl,
            tdt,
            text: t.text.clone(),
            info: TdtInfo {
                shape: t.shape,
                font: t.font,
            },
        };
        let tag = n.tag();
        self.text_templates.push(n);
        self.dirty = true;
        Ok(tag)
    }
}

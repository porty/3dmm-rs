//! Text boxes (editor milestone M6): `MVIE::FInsTbox`, `TBOX::SetRc`, typing and the
//! character formatting of `TBOX::FSetOnnText`, `FSetDypFontText`, `FSetStyleText`,
//! `FSetAcrText` (`TXRD::FApplyChp`), paragraph alignment (`TXRD::FApplyPap`), the
//! box's background (`FSetAcrBack`), story or credits (`FSetType`), lifetime (`FShow`,
//! `FHide`) and deleting (`SCEN::FRemTbox`).
//!
//! A text box's rich text is edited as its display form ([`RichText`]: characters, runs
//! of character properties, paragraphs). An edited box is saved in the form Kauai gives
//! a freshly typed document ([`RichTextRecord::from_rich_text`]); an untouched one keeps
//! its stored form (`TboxDoc::record`).

use mm_core::{Error, Result};
use mm_movie::encode::{Format, RichTextRecord};
use mm_movie::file::{NFRM_INVALID, TextBoxFile};
use mm_movie::text::{Acr, CharProps, Justify, ParaProps, Paragraph, RichText, TextRun};

use crate::doc::{MovieDoc, SceneDoc, StartEvent, StartKind, TboxDoc};
use crate::history::{Command, Cursor, Edit, Effect};

/// `kdzpBorderTbox`: the frame around a text box's text.
pub const BORDER: i32 = 5;
/// The stage (`MCC::Dxp`, `Dyp`) a box must stay in.
pub const STAGE: (i32, i32) = (544, 306);
/// Smallest box: `kdxpMinTbox` (16 + 2 × `kdxpIndentTxtg`) and `kdypMinTbox`, plus the
/// border on both sides (`TBXB::FCmdTrackMouse`).
pub const MIN_SIZE: (i32, i32) = (16 + 2 * 9 + 2 * BORDER, 12 + 2 * BORDER);
/// Where the Studio puts a new box (`kxpDefaultTbox`, `kypDefaultTbox`,
/// `kdxpDefaultTbox`, `kdypDefaultTbox`; `STDIO::FCmdCreateTbox`).
pub const DEFAULT_RECT: [i32; 4] = [177, 78, 177 + 140, 78 + 100];
/// The Studio's text font (`idsDefaultFont`, `APP::OnnDefVariable`).
pub const DEFAULT_FONT: &str = "Comic Sans MS";
/// The Studio's text size (`idsTboxDypFont`, `SMCC::DypTboxDef`).
pub const DEFAULT_SIZE: i32 = 14;
/// Font sizes retail accepts (`FIn(dypFont, 4, 256)` in `TXRD::_FReadChunk`: the upper
/// bound is exclusive).
pub const SIZES: std::ops::RangeInclusive<i32> = 4..=255;
/// Most characters a text box may hold. Kauai's character positions are 24-bit (sprm
/// arguments), so a text must stay under `0xFFFFFF`; a box on a 544x306 stage never
/// needs more than a small fraction of this.
pub const MAX_TEXT: usize = 1 << 20;

/// A change to the characters' formatting (`TXRD::FApplyChp` with one field set).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CharChange {
    /// `FSetOnnText`: the font, by name.
    Font(String),
    /// `FSetDypFontText`: the size in pixels.
    Size(i32),
    /// `FSetStyleText`: the style bits ([`mm_movie::text::style`]: bold, italic,
    /// underline), replacing the old ones.
    Style(u32),
    /// `FSetAcrText`: the colour ([`Acr::BLACK`] is the default, shown yellow).
    Color(Acr),
}

/// What a text box operation does. Text boxes are named by their index in the scene
/// ([`SceneDoc::tboxes`], the order of their start events); ranges are in characters of
/// the stored text (a paragraph mark is CR LF, two characters).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextOp {
    /// `MVIE::FInsTbox`: a new, empty box (`rect` is `(left, top, right, bottom)` in
    /// stage pixels; the Studio uses [`DEFAULT_RECT`]), shown from the frame to the end
    /// of the scene. `story` false makes a credits box, which scrolls.
    Add { rect: [i32; 4], story: bool },
    /// `TBOX::SetRc`: move or resize. The text keeps the width it was created with
    /// (`dxpDef`); it is laid out in the box.
    SetRect { tbox: usize, rect: [i32; 4] },
    /// Typing: replace the characters in `range` (all of them if `None`) with `text`
    /// (`\n` becomes CR LF). New characters take the formatting `TXRG::_FetchChpSel`
    /// picks: a non-empty range's first character's; at an insertion point, the
    /// following character's at the start of a non-empty paragraph, otherwise the
    /// preceding one's; at the insertion point formatting was last given to (and in an
    /// empty box), that formatting ([`TboxDoc::insert_props`]), else the defaults. A
    /// range never splits a CR LF: its ends move out to whole marks.
    Text {
        tbox: usize,
        range: Option<std::ops::Range<usize>>,
        text: String,
    },
    /// Format the characters in `range` (all of them if `None`). An empty range (an
    /// insertion point) changes no characters: as `TXRG::FApplyChp` does, it sets the
    /// formatting text typed there takes ([`TboxDoc::insert_props`]).
    Format {
        tbox: usize,
        range: Option<std::ops::Range<usize>>,
        change: CharChange,
    },
    /// `TXRD::FApplyPap`: align the paragraphs that `range` touches (all if `None`).
    Align {
        tbox: usize,
        range: Option<std::ops::Range<usize>>,
        justify: Justify,
    },
    /// `TBOX::FSetAcrBack`: the box's background ([`Acr::Clear`] is none).
    Background { tbox: usize, color: Acr },
    /// `TBOX::FSetType`: a story box (`true`), or a credits box that scrolls.
    Story { tbox: usize, story: bool },
    /// `TBOX::FShow` at the frame: shown again from there (or from there on).
    Show { tbox: usize },
    /// `TBOX::FHide` at the frame: not shown from there on; at or before its first
    /// frame, the box is deleted.
    Hide { tbox: usize },
    /// `SCEN::FRemTbox`.
    Delete { tbox: usize },
}

impl TextOp {
    /// The menu label.
    pub fn label(&self) -> &'static str {
        match self {
            TextOp::Add { .. } => "New Text Box",
            TextOp::SetRect { .. } => "Move Text Box",
            TextOp::Text { .. } => "Typing",
            TextOp::Format { .. } => "Text Format",
            TextOp::Align { .. } => "Text Alignment",
            TextOp::Background { .. } => "Text Box Color",
            TextOp::Story { .. } => "Text Box Type",
            TextOp::Show { .. } => "Show Text Box",
            TextOp::Hide { .. } => "Hide Text Box",
            TextOp::Delete { .. } => "Delete Text Box",
        }
    }
}

/// The rich text of a new box (`TXRD::_FInit` + `TBOX::PtboxNew` +
/// `SetDypFontDef(DypTboxDef())`): empty, the Studio's font and size, the width of the
/// box's text area, no background.
pub fn new_text(width: i32) -> RichText {
    let rt = RichText {
        text: String::new(),
        default_font: DEFAULT_FONT.to_string(),
        default_size: DEFAULT_SIZE,
        default_width: width,
        background: Acr::Clear,
        runs: Vec::new(),
        paragraphs: vec![Paragraph {
            start: 0,
            end: 0,
            props: ParaProps::default(),
        }],
        unknown_sprms: Vec::new(),
    };
    canonical(&rt).unwrap_or(rt)
}

/// `rt` as it reads back after saving (the runs and paragraphs `RichText::parse`
/// makes of the stored form).
fn canonical(rt: &RichText) -> Result<RichText> {
    RichTextRecord::from_rich_text(rt, Format::RETAIL)?.to_rich_text()
}

fn check_rect(r: [i32; 4]) -> Result<()> {
    let [l, t, ri, b] = r;
    // Every coordinate on the stage first, so the sizes can't overflow.
    let on = |v: i32, max: i32| (0..=max).contains(&v);
    if !(on(l, STAGE.0) && on(ri, STAGE.0) && on(t, STAGE.1) && on(b, STAGE.1))
        || ri - l < MIN_SIZE.0
        || b - t < MIN_SIZE.1
    {
        return Err(Error::invalid(format!(
            "text box {r:?} must be at least {}x{} pixels and inside the {}x{} stage",
            MIN_SIZE.0, MIN_SIZE.1, STAGE.0, STAGE.1
        )));
    }
    Ok(())
}

/// A rich text spread out a character at a time, for editing.
struct Spread {
    chars: Vec<char>,
    chp: Vec<CharProps>,
    /// The properties of the paragraph each character is in.
    pap: Vec<ParaProps>,
    /// For an empty text: the first paragraph's and default character properties.
    pap0: ParaProps,
    chp0: CharProps,
}

fn default_chp(rt: &RichText) -> CharProps {
    CharProps {
        style: 0,
        font: rt.default_font.clone(),
        size: rt.default_size,
        offset: 0,
        fore: Acr::BLACK,
        back: Acr::Clear,
    }
}

impl Spread {
    fn new(rt: &RichText) -> Spread {
        let chars: Vec<char> = rt.text.chars().collect();
        let chp0 = default_chp(rt);
        let mut chp = vec![chp0.clone(); chars.len()];
        for r in &rt.runs {
            for c in chp.iter_mut().take(r.end.min(chars.len())).skip(r.start) {
                *c = r.props.clone();
            }
        }
        let pap0 = rt
            .paragraphs
            .first()
            .map_or_else(ParaProps::default, |p| p.props);
        let mut pap = vec![pap0; chars.len()];
        // A paragraph's mark (CR, CR LF) goes with it.
        let mut paras: Vec<&Paragraph> = rt.paragraphs.iter().collect();
        paras.sort_by_key(|p| p.start);
        for (i, p) in paras.iter().enumerate() {
            let end = paras.get(i + 1).map_or(chars.len(), |n| n.start);
            for x in pap.iter_mut().take(end.min(chars.len())).skip(p.start) {
                *x = p.props;
            }
        }
        Spread {
            chars,
            chp,
            pap,
            pap0,
            chp0,
        }
    }

    /// The characters `r` names (all if `None`), its ends moved out of any CR LF (a
    /// paragraph mark is edited whole; an insertion point goes before it).
    fn range(&self, r: &Option<std::ops::Range<usize>>) -> Result<std::ops::Range<usize>> {
        let mut r = r.clone().unwrap_or(0..self.chars.len());
        if r.start > r.end || r.end > self.chars.len() {
            return Err(Error::invalid(format!(
                "characters {}..{} are outside the text (0..{})",
                r.start,
                r.end,
                self.chars.len()
            )));
        }
        let inside_mark =
            |i: usize| i > 0 && self.chars[i - 1] == '\r' && self.chars.get(i) == Some(&'\n');
        if r.is_empty() {
            // An insertion point goes before the mark.
            if inside_mark(r.start) {
                r = r.start - 1..r.start - 1;
            }
        } else {
            if inside_mark(r.start) {
                r.start -= 1;
            }
            if inside_mark(r.end) {
                r.end += 1;
            }
        }
        Ok(r)
    }

    /// Whether `cp` starts a paragraph (`TXTB::FMinPara`).
    fn para_start(&self, cp: usize) -> bool {
        cp == 0
            || match self.chars[cp - 1] {
                '\n' => true,
                '\r' => self.chars.get(cp) != Some(&'\n'),
                _ => false,
            }
    }

    /// `TXRG::_FetchChpSel`: the character properties text typed over `r` takes. An
    /// insertion point after the start takes the preceding character's, unless it starts
    /// a non-empty paragraph (and is not at the end), when it takes the following one's;
    /// a range (or the start) takes its first character's. Past the text it is the end
    /// mark's: the defaults (an empty box's insertion formatting is the caller's).
    fn chp_sel(&self, r: &std::ops::Range<usize>) -> CharProps {
        let n = self.chars.len();
        let mut cp = r.start;
        if r.is_empty() && cp > 0 {
            let empty_para = cp >= n || matches!(self.chars[cp], '\r' | '\n');
            if !self.para_start(cp) || empty_para {
                cp -= 1;
            }
        }
        match self.chp.get(cp) {
            Some(c) => c.clone(),
            None => self.chp0.clone(),
        }
    }

    fn into_rich_text(self, like: &RichText) -> Result<RichText> {
        let mut runs: Vec<TextRun> = Vec::new();
        for (i, p) in self.chp.into_iter().enumerate() {
            match runs.last_mut() {
                Some(r) if r.props == p => r.end = i + 1,
                _ => runs.push(TextRun {
                    start: i,
                    end: i + 1,
                    props: p,
                }),
            }
        }
        // Paragraphs as RichText::parse splits them.
        let n = self.chars.len();
        let pap_at = |i: usize| self.pap.get(i).copied().unwrap_or(self.pap0);
        let mut paragraphs = Vec::new();
        let mut start = 0;
        for (i, &ch) in self.chars.iter().enumerate() {
            if ch == '\r' || ch == '\n' {
                if ch == '\n' && i > 0 && self.chars[i - 1] == '\r' {
                    start = i + 1;
                    continue;
                }
                paragraphs.push(Paragraph {
                    start,
                    end: i,
                    props: pap_at(start.min(n.saturating_sub(1))),
                });
                start = i + 1;
            }
        }
        if start < n || paragraphs.is_empty() {
            paragraphs.push(Paragraph {
                start,
                end: n,
                props: if n == 0 { self.pap0 } else { pap_at(start) },
            });
        }
        let rt = RichText {
            text: self.chars.iter().collect(),
            runs,
            paragraphs,
            unknown_sprms: Vec::new(),
            ..like.clone()
        };
        canonical(&rt)
    }
}

/// `text` with paragraph marks as CR LF (`\n`, `\r\n` and `\r` all become CR LF), and
/// checked to be Windows-1252 (retail is an ANSI build).
pub fn normalize_text(text: &str) -> Result<String> {
    let t = text
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', "\r\n");
    if let Some(c) = t
        .chars()
        .find(|&c| c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
    {
        return Err(Error::invalid(format!(
            "the text has a control character ({:#04x}); only tabs and line breaks can be typed",
            u32::from(c)
        )));
    }
    if mm_core::stn::encode_cp1252(&t).is_none() {
        return Err(Error::invalid(
            "the text has characters outside Windows-1252, which 3D Movie Maker can't store",
        ));
    }
    if t.chars().count() > MAX_TEXT {
        return Err(too_long());
    }
    Ok(t)
}

fn too_long() -> Error {
    Error::too_large(format!(
        "the text would be longer than {MAX_TEXT} characters"
    ))
}

fn apply_change(c: &mut CharProps, change: &CharChange) {
    match change {
        CharChange::Font(f) => c.font = f.clone(),
        CharChange::Size(z) => c.size = *z,
        CharChange::Style(st) => c.style = *st,
        CharChange::Color(a) => c.fore = *a,
    }
}

/// Insertion properties: where they apply (a stored character index) and what they are.
type InsertProps = Option<(usize, CharProps)>;

/// Apply a text edit to `rt`, whose insertion properties are `ins`; returns the new text
/// and insertion properties.
fn edit_text(
    rt: &RichText,
    ins: Option<&(usize, CharProps)>,
    op: &TextOp,
) -> Result<(RichText, InsertProps)> {
    edit_text_max(rt, ins, op, MAX_TEXT)
}

/// [`edit_text`], with the text allowed to grow to `max` characters (a step of several
/// edits checks its own result).
fn edit_text_max(
    rt: &RichText,
    ins: Option<&(usize, CharProps)>,
    op: &TextOp,
    max: usize,
) -> Result<(RichText, InsertProps)> {
    let mut s = Spread::new(rt);
    let mut ins = ins.cloned();
    // The insertion properties of the insertion point `r`, if it has any.
    let ins_at = |ins: &InsertProps, r: &std::ops::Range<usize>, n: usize| match ins {
        Some((at, c)) if r.is_empty() && (*at == r.start || n == 0) => Some(c.clone()),
        _ => None,
    };
    match op {
        TextOp::Text { range, text, .. } => {
            let r = s.range(range)?;
            let text = normalize_text(text)?;
            let new: Vec<char> = text.chars().collect();
            let k = new.len();
            // The length the text will have, checked before splicing.
            if s.chars.len() - r.len() + k > max {
                return Err(too_long());
            }
            let chp = ins_at(&ins, &r, s.chars.len()).unwrap_or_else(|| s.chp_sel(&r));
            // The paragraph the text goes into keeps its properties.
            let pap = match s.pap.get(r.start) {
                Some(p) => *p,
                None => s.pap.last().copied().unwrap_or(s.pap0),
            };
            s.chars.splice(r.clone(), new);
            s.chp.splice(r.clone(), std::iter::repeat_n(chp.clone(), k));
            s.pap.splice(r, std::iter::repeat_n(pap, k));
            // Typing used the insertion formatting up; a box emptied keeps the formatting
            // of what was deleted, for what is typed next.
            ins = if s.chars.is_empty() {
                Some((0, chp))
            } else {
                None
            };
        }
        TextOp::Format { range, change, .. } => {
            let r = s.range(range)?;
            match change {
                CharChange::Font(f) => {
                    if f.is_empty() || f.len() > 31 || mm_core::stn::encode_cp1252(f).is_none() {
                        return Err(Error::invalid(format!("font name \"{f}\"")));
                    }
                }
                CharChange::Size(z) if !SIZES.contains(z) => {
                    return Err(Error::invalid(format!(
                        "font size {z} is outside {}..={}",
                        SIZES.start(),
                        SIZES.end()
                    )));
                }
                CharChange::Style(st) if *st > 0xFF => {
                    return Err(Error::invalid(format!("style bits {st:#x}")));
                }
                _ => {}
            }
            if s.chars.is_empty() || r.is_empty() {
                // TXRG::FApplyChp with an insertion point sets _chpIns: text typed next
                // there takes it.
                let mut c = ins_at(&ins, &r, s.chars.len()).unwrap_or_else(|| s.chp_sel(&r));
                apply_change(&mut c, change);
                if !s.chars.is_empty() {
                    return Ok((rt.clone(), Some((r.start, c))));
                }
                // An empty document can't store it, but its font and size are the
                // document's defaults, which are saved.
                let mut out = rt.clone();
                out.default_font = c.font.clone();
                out.default_size = c.size;
                return Ok((canonical(&out)?, Some((0, c))));
            }
            for c in &mut s.chp[r] {
                apply_change(c, change);
            }
        }
        TextOp::Align { range, justify, .. } => {
            let r = s.range(range)?;
            let n = s.chars.len();
            // Paragraph starts: 0 and after each mark (CR LF is one mark).
            let mut starts = vec![0];
            for i in 0..n {
                let c = s.chars[i];
                let mark = c == '\n' || (c == '\r' && s.chars.get(i + 1) != Some(&'\n'));
                if mark {
                    starts.push(i + 1);
                }
            }
            let first = starts.iter().rposition(|&st| st <= r.start).unwrap_or(0);
            let last = starts
                .iter()
                .rposition(|&st| st <= r.end.saturating_sub(1).max(r.start))
                .unwrap_or(0);
            let from = starts[first];
            let to = starts.get(last + 1).copied().unwrap_or(n);
            for p in &mut s.pap[from.min(n)..to] {
                p.justify = *justify;
            }
            if from >= n {
                s.pap0.justify = *justify;
            }
        }
        TextOp::Background { color, .. } => {
            let mut out = rt.clone();
            out.background = *color;
            return Ok((canonical(&out)?, ins));
        }
        _ => unreachable!("not a text edit"),
    }
    Ok((s.into_rich_text(rt)?, ins))
}

impl SceneDoc {
    fn tbox_index(&self, tbox: usize) -> Result<usize> {
        if tbox < self.tboxes.len() {
            Ok(tbox)
        } else {
            Err(Error::not_found(format!(
                "no text box {tbox} ({} in the scene)",
                self.tboxes.len()
            )))
        }
    }

    /// `SCEN::FRemTboxCore`.
    pub fn remove_text_box(&mut self, tbox: usize) -> Result<()> {
        self.tbox_index(tbox)?;
        self.tboxes.remove(tbox);
        self.start.retain(|e| e.kind != StartKind::TextBox(tbox));
        for e in &mut self.start {
            if let StartKind::TextBox(j) = &mut e.kind
                && *j > tbox
            {
                *j -= 1;
            }
        }
        self.dirty = true;
        Ok(())
    }

    /// Several [`TextOp::Text`] edits of box `tbox` at once, each a range of the text as
    /// it is now and its replacement (sorted, not overlapping). The text may not end up
    /// longer than [`MAX_TEXT`] characters; on its way there (an insertion applied before
    /// a deletion elsewhere) it may. On failure nothing changes.
    pub fn typing(
        &mut self,
        frame: i32,
        tbox: usize,
        edits: &[(std::ops::Range<usize>, String)],
    ) -> Result<()> {
        self.check_frame(frame)?;
        let i = self.tbox_index(tbox)?;
        let b = &self.tboxes[i];
        let (mut text, mut ins) = (b.text_box.text.clone(), b.insert_props.clone());
        // From the end, so the ranges before stay where they were.
        for (range, t) in edits.iter().rev() {
            let op = TextOp::Text {
                tbox,
                range: Some(range.clone()),
                text: t.clone(),
            };
            (text, ins) = edit_text_max(&text, ins.as_ref(), &op, usize::MAX)?;
        }
        if text.text.chars().count() > MAX_TEXT {
            return Err(too_long());
        }
        let b = &mut self.tboxes[i];
        b.insert_props = ins;
        if text != b.text_box.text {
            b.text_box.text = text;
            b.record = None;
            self.dirty = true;
        }
        Ok(())
    }

    /// Run a text box operation at `frame`. Returns the box's index (for
    /// [`TextOp::Add`], the new one's; `None` once it is deleted).
    pub fn text_op(&mut self, frame: i32, op: &TextOp) -> Result<Option<usize>> {
        self.check_frame(frame)?;
        match op {
            TextOp::Add { rect, story } => {
                check_rect(*rect)?;
                let text = new_text(rect[2] - rect[0] - 2 * BORDER);
                let i = self.tboxes.len();
                self.tboxes.push(TboxDoc {
                    text_box: TextBoxFile {
                        chid: 0,
                        cno: mm_core::ChunkNumber(0),
                        // TBOX::SetScen
                        first_frame: frame,
                        end_frame: NFRM_INVALID,
                        rect: *rect,
                        story: *story,
                        text,
                    },
                    record: None,
                    extra_kids: Vec::new(),
                    rtxt_extra_kids: Vec::new(),
                    insert_props: None,
                });
                // FAddTboxCore appends the start event.
                self.start.push(StartEvent {
                    frame: 0,
                    kind: StartKind::TextBox(i),
                });
                self.dirty = true;
                Ok(Some(i))
            }
            TextOp::SetRect { tbox, rect } => {
                let i = self.tbox_index(*tbox)?;
                check_rect(*rect)?;
                let t = &mut self.tboxes[i].text_box;
                if t.rect != *rect {
                    t.rect = *rect;
                    self.dirty = true;
                }
                Ok(Some(i))
            }
            TextOp::Text { tbox, .. }
            | TextOp::Format { tbox, .. }
            | TextOp::Align { tbox, .. }
            | TextOp::Background { tbox, .. } => {
                let i = self.tbox_index(*tbox)?;
                let b = &self.tboxes[i];
                let (new, ins) = edit_text(&b.text_box.text, b.insert_props.as_ref(), op)?;
                let b = &mut self.tboxes[i];
                b.insert_props = ins;
                if new != b.text_box.text {
                    b.text_box.text = new;
                    b.record = None;
                    self.dirty = true;
                }
                Ok(Some(i))
            }
            TextOp::Story { tbox, story } => {
                let i = self.tbox_index(*tbox)?;
                let t = &mut self.tboxes[i].text_box;
                if t.story != *story {
                    t.story = *story;
                    self.dirty = true;
                }
                Ok(Some(i))
            }
            TextOp::Show { tbox } => {
                // TBOX::FShowCore with _nfrmCur = frame.
                let i = self.tbox_index(*tbox)?;
                let t = &mut self.tboxes[i].text_box;
                if t.end_frame == frame {
                    // FShowCore changes nothing at the frame the box is hidden from.
                    return Err(Error::invalid(format!(
                        "text box {tbox} is already hidden from frame {frame} (its hide \
                         frame), where showing it does nothing; show it at a later frame \
                         to show it up to there"
                    )));
                }
                if t.end_frame < frame {
                    t.end_frame = frame + 1;
                    self.dirty = true;
                } else if frame < t.first_frame {
                    t.first_frame = frame;
                    self.dirty = true;
                }
                Ok(Some(i))
            }
            TextOp::Hide { tbox } => {
                let i = self.tbox_index(*tbox)?;
                let t = &mut self.tboxes[i].text_box;
                if frame <= t.first_frame {
                    self.remove_text_box(i)?;
                    return Ok(None);
                }
                // TBOX::HideCore
                if t.end_frame != frame {
                    t.end_frame = frame;
                    self.dirty = true;
                }
                Ok(Some(i))
            }
            TextOp::Delete { tbox } => {
                self.remove_text_box(*tbox)?;
                Ok(None)
            }
        }
    }
}

/// A text box operation as an undoable [`Command`] at a scene and frame (`TUND`,
/// `SUNX` and the other text undo records keep the box; here the scene is
/// snapshotted).
#[derive(Debug, Clone)]
pub struct TextCommand {
    pub scene: usize,
    pub frame: i32,
    pub op: TextOp,
    /// The box's index after the last run (the new one's for [`TextOp::Add`]).
    pub tbox: Option<usize>,
}

impl TextCommand {
    pub fn new(scene: usize, frame: i32, op: TextOp) -> Self {
        TextCommand {
            scene,
            frame,
            op,
            tbox: None,
        }
    }
}

impl MovieDoc {
    /// Run a text box operation in scene `scene` at `frame`; see [`SceneDoc::text_op`].
    pub fn text_op(&mut self, scene: usize, frame: i32, op: &TextOp) -> Result<Option<usize>> {
        self.open_scene(scene)?.text_op(frame, op)
    }
}

/// Several typing edits of box `tbox` as one "Typing" step: each replaces a range of the
/// box's stored text as it was before the step (as [`TextOp::Text`]) with its text. The
/// ranges must not overlap; the characters between them keep their formatting.
#[derive(Debug, Clone)]
pub struct TypingCommand {
    pub scene: usize,
    pub frame: i32,
    pub tbox: usize,
    pub edits: Vec<(std::ops::Range<usize>, String)>,
}

impl Command for TypingCommand {
    fn label(&self) -> String {
        "Typing".to_string()
    }

    fn apply(&mut self, ed: &mut Edit<'_>) -> Result<Effect> {
        let mut edits: Vec<_> = self.edits.iter().collect();
        edits.sort_by_key(|e| e.0.start);
        if edits.iter().any(|e| e.0.start > e.0.end)
            || edits.windows(2).any(|w| w[0].0.end > w[1].0.start)
        {
            return Err(Error::invalid("typing edits overlap"));
        }
        let edits: Vec<_> = edits.into_iter().cloned().collect();
        let doc = ed.touch_scene(self.scene)?;
        // The resulting length is checked once, not after each edit.
        doc.open_scene(self.scene)?
            .typing(self.frame, self.tbox, &edits)?;
        *ed.cursor = Cursor {
            scene: Some(self.scene),
            frame: self.frame,
        };
        Ok(Effect::Scene(self.scene))
    }
}

impl Command for TextCommand {
    fn label(&self) -> String {
        self.op.label().to_string()
    }

    fn apply(&mut self, ed: &mut Edit<'_>) -> Result<Effect> {
        let doc = ed.touch_scene(self.scene)?;
        self.tbox = doc.text_op(self.scene, self.frame, &self.op)?;
        *ed.cursor = Cursor {
            scene: Some(self.scene),
            frame: self.frame,
        };
        Ok(Effect::Scene(self.scene))
    }
}

//! Text box layout: line breaking and line heights as Kauai does them.
//!
//! A port of `kauai/SRC/RTXT2.CPP` (`CHR::GetNextRun`, `TXTG::_CalcLine`,
//! `TXTG::GetNaturalSize`) measuring with GDI's metrics of the fonts 3DMM used
//! ([`crate::winfont`]). Lines break after spaces (a space that does not fit may hang
//! past the edge; the spaces after it start the next line), at tabs and at paragraph
//! marks; a word longer than the line is cut where it stops fitting. The document always
//! ends with a paragraph mark that is not stored in the file. A line is as tall as its
//! tallest run (`tmAscent + tmDescent + tmExternalLeading`), scaled by the paragraph's
//! line spacing, plus the spacing after on a paragraph's last line.
//!
//! The result is exact to the pixel when the real fonts' hinted widths are known (the
//! sizes listed in their `hdmx` tables), and within a pixel per character otherwise.

use std::sync::Arc;

use crate::text::{CharProps, Justify, ParaProps, RichText};
use crate::winfont::WinFonts;

/// `kcchMaxChr`: characters a `CHR` fetches at a time.
const MAX_CHR: usize = 128;
/// `kdenLine`, `kdenAfter`.
const DEN: i32 = 256;

/// One character drawn on a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Glyph {
    /// Character position in [`RichText::text`] (as chars).
    pub cp: usize,
    pub ch: char,
    /// Left edge from the text area's left, in pixels (justification included).
    pub x: i32,
    /// GDI advance width.
    pub advance: i32,
}

/// One laid-out line.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    /// Character range (`cpMin..cpMin + ccp`, including the paragraph mark).
    pub start: usize,
    pub end: usize,
    /// Top of the line from the top of the text (`dypTot`).
    pub top: i32,
    /// `dyp`.
    pub height: i32,
    /// Baseline from the line's top (`dypAscent`).
    pub ascent: i32,
    /// Width of the text on the line (`xpLim` of its last run).
    pub width: i32,
    /// `xpLeft`: offset of the line from justification.
    pub left: i32,
    pub justify: Justify,
    /// The characters to draw.
    pub glyphs: Vec<Glyph>,
}

/// GDI character classes (`GrfchFromCh`).
fn is_ignore(c: char) -> bool {
    c == '\n'
}

/// A run's font, measured.
#[derive(Clone, Copy)]
struct Font<'a> {
    fonts: &'a WinFonts,
    face: &'a crate::winfont::Face,
    size: i32,
    ascent: i32,
    descent: i32,
}

impl Font<'_> {
    fn advance(&self, c: char) -> i32 {
        self.face.advance(self.fonts, c, self.size)
    }
}

/// `CHRD`.
#[derive(Debug, Clone, Copy, Default)]
struct Chrd {
    cp_lim: usize,
    cp_lim_draw: usize,
    xp_lim: i32,
    xp_lim_draw: i32,
}

/// `CHR`: formats runs of characters of one character property.
struct Chr<'a> {
    doc: &'a [char],
    font: Font<'a>,
    pap: ParaProps,
    must_advance: bool,
    brk: bool,
    cp_min: usize,
    cp_lim: usize,
    cp_lim_fetch: usize,
    xp_min: i32,
    xp_break: i32,
    chrd: Chrd,
    chrd_bop: Chrd,
}

fn is_min_para(doc: &[char], cp: usize) -> bool {
    if cp == 0 {
        return true;
    }
    if cp >= doc.len() || is_ignore(doc[cp]) {
        return false;
    }
    let mut i = cp;
    while i > 0 {
        i -= 1;
        if doc[i] == '\r' {
            return true;
        }
        if !is_ignore(doc[i]) {
            return false;
        }
    }
    false
}

/// `LwRoundAway`.
fn round_away(v: i32, base: i32) -> i32 {
    let base = base.unsigned_abs().max(1) as i64;
    let v = i64::from(v);
    let v = if v < 0 {
        v - (base - 1)
    } else {
        v + (base - 1)
    };
    (v - v % base).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

impl<'a> Chr<'a> {
    /// `CHR::Init`.
    #[allow(clippy::too_many_arguments)]
    fn new(
        doc: &'a [char],
        font: Font<'a>,
        pap: ParaProps,
        cp_min: usize,
        cp_lim: usize,
        xp_base: i32,
        xp_lim_line: i32,
        xp_break: i32,
    ) -> Chr<'a> {
        let mut xp_min = xp_base;
        let mut xp_break = xp_break.min(xp_lim_line);
        if xp_base == 0 {
            let first = is_min_para(doc, cp_min);
            match pap.indent {
                1 if first => xp_min = xp_min.saturating_add(pap.tab),
                2 if !first => xp_min = xp_min.saturating_add(pap.tab),
                3 => xp_min = xp_min.saturating_add(pap.tab),
                _ => {}
            }
        }
        if pap.indent == 3 {
            xp_break = xp_break.min(xp_lim_line.saturating_sub(pap.tab));
        }
        let chrd = Chrd {
            cp_lim: cp_min,
            cp_lim_draw: cp_min,
            xp_lim: xp_min,
            xp_lim_draw: xp_min,
        };
        Chr {
            doc,
            font,
            pap,
            must_advance: false,
            brk: false,
            cp_min,
            cp_lim,
            cp_lim_fetch: cp_min,
            xp_min,
            xp_break,
            chrd,
            chrd_bop: chrd,
        }
    }

    fn width(&self, from: usize, to: usize) -> i32 {
        self.doc[from..to]
            .iter()
            .fold(0i32, |w, &c| w.saturating_add(self.font.advance(c)))
    }

    /// `CHR::_FFit`.
    fn fit(&mut self) -> bool {
        if self.chrd.cp_lim_draw == self.cp_min {
            self.chrd.xp_lim = self.xp_min;
        } else {
            self.chrd.xp_lim = self
                .xp_min
                .saturating_add(self.width(self.cp_min, self.chrd.cp_lim_draw));
        }
        self.chrd.xp_lim_draw = self.chrd.xp_lim;
        self.chrd.xp_lim_draw <= self.xp_break
    }

    /// `CHR::_SkipIgnores`.
    fn skip_ignores(&mut self) {
        while self.chrd.cp_lim < self.cp_lim_fetch && is_ignore(self.doc[self.chrd.cp_lim]) {
            self.chrd.cp_lim += 1;
        }
        if self.chrd.cp_lim == self.cp_lim_fetch {
            while self.chrd.cp_lim < self.doc.len() && is_ignore(self.doc[self.chrd.cp_lim]) {
                self.chrd.cp_lim += 1;
            }
        }
    }

    /// `CHR::_SetToBop`.
    fn set_to_bop(&mut self) {
        self.brk = true;
        if self.chrd_bop.cp_lim <= self.cp_min && self.must_advance {
            // No break opportunity: as many characters as fit, at least one.
            let dxp = self.xp_break.saturating_sub(self.xp_min);
            let (mut lo, mut hi) = (0usize, self.chrd.cp_lim_draw - self.cp_min);
            while lo < hi {
                let iv = (lo + hi) / 2 + 1;
                if self.width(self.cp_min, self.cp_min + iv) <= dxp {
                    lo = iv;
                } else {
                    hi = iv - 1;
                }
            }
            let n = lo.max(1);
            self.chrd.cp_lim = self.cp_min + n;
            self.chrd.cp_lim_draw = self.chrd.cp_lim;
            self.fit();
        } else {
            self.chrd = self.chrd_bop;
        }
        self.skip_ignores();
    }

    /// `CHR::_DoTab`.
    fn do_tab(&mut self) {
        if !self.fit() {
            self.set_to_bop();
            return;
        }
        while self.chrd.cp_lim < self.cp_lim_fetch && self.doc[self.chrd.cp_lim] == '\t' {
            self.chrd.cp_lim += 1;
            self.chrd.xp_lim = round_away(self.chrd.xp_lim.saturating_add(1), self.pap.tab);
            if self.chrd.xp_lim > self.xp_break {
                if self.chrd.cp_lim == self.cp_min + 1 && self.must_advance {
                    self.skip_ignores();
                    self.brk = true;
                } else {
                    self.set_to_bop();
                }
                return;
            }
            self.chrd.xp_lim_draw = self.chrd.xp_lim;
            self.chrd_bop = self.chrd;
        }
        self.skip_ignores();
    }

    /// `CHR::GetNextRun`.
    fn next_run(&mut self, must_advance: bool) {
        self.cp_min = self.chrd.cp_lim;
        self.chrd.cp_lim_draw = self.chrd.cp_lim;
        self.xp_min = self.chrd.xp_lim;
        self.chrd.xp_lim_draw = self.chrd.xp_lim;
        self.xp_break = self.xp_break.max(self.xp_min);
        self.chrd_bop = self.chrd;
        if self.cp_min >= self.cp_lim {
            return;
        }
        if self.cp_lim_fetch < self.cp_lim && self.cp_lim_fetch < self.cp_min + MAX_CHR {
            self.cp_lim_fetch = MAX_CHR.min(self.cp_lim - self.cp_min) + self.cp_min;
        }
        self.must_advance = must_advance;
        self.brk = false;
        loop {
            if self.chrd.cp_lim >= self.cp_lim_fetch || is_ignore(self.doc[self.chrd.cp_lim]) {
                if !self.fit() {
                    self.set_to_bop();
                } else {
                    self.skip_ignores();
                }
                break;
            }
            let ch = self.doc[self.chrd.cp_lim];
            if ch == '\t' {
                self.do_tab();
                break;
            }
            if ch == '\r' {
                if !self.fit() {
                    self.set_to_bop();
                    break;
                }
                self.chrd.cp_lim += 1;
                self.skip_ignores();
                self.chrd_bop = self.chrd;
                self.brk = true;
                break;
            }
            if ch == ' ' {
                self.chrd.cp_lim += 1;
                self.chrd.cp_lim_draw = self.chrd.cp_lim;
                if self.fit() {
                    self.chrd_bop = self.chrd;
                    continue;
                }
                self.brk = true;
                // The space may hang past the edge.
                let xp = self.chrd.xp_lim;
                self.chrd.cp_lim_draw -= 1;
                if self.fit() {
                    self.chrd.xp_lim = xp;
                    self.chrd_bop = self.chrd;
                    self.skip_ignores();
                    break;
                }
                self.set_to_bop();
                break;
            }
            self.chrd.cp_lim += 1;
            self.chrd.cp_lim_draw = self.chrd.cp_lim;
        }
    }
}

/// `TXTG::_CalcLine` state.
#[derive(Debug, Clone, Copy)]
struct Run {
    cp_lim: usize,
    xp_lim: i32,
    ascent: i32,
    descent: i32,
}

/// The document: the text plus the final paragraph mark, with the character properties
/// of every position.
struct Doc<'a> {
    text: &'a RichText,
    chars: Vec<char>,
    /// Properties when the text has no runs.
    defaults: CharProps,
}

impl Doc<'_> {
    fn props(&self, cp: usize) -> (&CharProps, usize) {
        let runs = &self.text.runs;
        match runs.iter().position(|r| cp >= r.start && cp < r.end) {
            Some(i) => (&runs[i].props, runs[i].end),
            None => match runs.last() {
                Some(r) => (&r.props, self.chars.len()),
                None => (&self.defaults, self.chars.len()),
            },
        }
    }

    /// Paragraph properties at `cp` and where the paragraph ends.
    fn pap(&self, cp: usize) -> (ParaProps, usize) {
        let props = self
            .text
            .paragraphs
            .iter()
            .find(|p| cp >= p.start && cp <= p.end)
            .or(self.text.paragraphs.last())
            .map(|p| p.props)
            .unwrap_or_default();
        // The paragraph runs to just after its mark and the line feeds after it.
        let mut end = cp;
        while end < self.chars.len() && self.chars[end] != '\r' {
            end += 1;
        }
        end = (end + 1).min(self.chars.len());
        while end < self.chars.len() && is_ignore(self.chars[end]) {
            end += 1;
        }
        (props, end.max(cp + 1).min(self.chars.len()))
    }
}

fn font_for<'a>(fonts: &'a WinFonts, p: &CharProps) -> Font<'a> {
    let face = fonts.face(&p.font, p.style);
    let size = p.size.clamp(1, 4096);
    let m = face.metrics(size);
    // GetRcFromRgch: top = -tmAscent, bottom = tmDescent + tmExternalLeading.
    Font {
        fonts,
        face,
        size,
        ascent: (m.ascent - p.offset).max(0),
        descent: (m.descent + m.external_leading + p.offset).max(0),
    }
}

/// `TXTG::_CalcLine` for the line starting at `cp_min`.
fn calc_line(doc: &Doc<'_>, fonts: &WinFonts, cp_min: usize, top: i32, dxp_doc: i32) -> Line {
    let chars = &doc.chars;
    let (pap, cp_lim_pap) = doc.pap(cp_min);
    let mut run = Run {
        cp_lim: cp_min,
        xp_lim: 0,
        ascent: 0,
        descent: 0,
    };
    let mut run_sure = run;
    let mut cp_lim_chp = cp_min;
    let mut chr: Option<Chr<'_>> = None;
    // Where each run started drawing (for glyph positions).
    let mut pieces: Vec<(usize, usize, i32, Font<'_>)> = Vec::new();
    loop {
        if run.cp_lim >= cp_lim_chp || chr.is_none() {
            let (p, end) = doc.props(run.cp_lim);
            cp_lim_chp = end.min(cp_lim_pap);
            if cp_lim_chp <= run.cp_lim {
                break;
            }
            chr = Some(Chr::new(
                chars,
                font_for(fonts, p),
                pap,
                run.cp_lim,
                cp_lim_chp,
                run.xp_lim,
                dxp_doc,
                dxp_doc,
            ));
        }
        let Some(c) = chr.as_mut() else { break };
        c.next_run(run_sure.cp_lim == cp_min);
        let (chrd, bop) = (c.chrd, c.chrd_bop);
        if chrd.cp_lim == run.cp_lim {
            run = run_sure;
            break;
        }
        let run_t = run;
        run.cp_lim = chrd.cp_lim;
        run.xp_lim = chrd.xp_lim_draw;
        run.ascent = run.ascent.max(c.font.ascent);
        run.descent = run.descent.max(c.font.descent);
        pieces.push((c.cp_min, chrd.cp_lim_draw, c.xp_min, c.font));
        if c.brk {
            if run.xp_lim > c.xp_break && run_t.cp_lim > cp_min {
                run = run_t;
            }
            break;
        }
        if bop.cp_lim > run_t.cp_lim {
            run_sure.cp_lim = bop.cp_lim;
            run_sure.xp_lim = bop.xp_lim_draw;
            run_sure.ascent = run_sure.ascent.max(c.font.ascent);
            run_sure.descent = run_sure.descent.max(c.font.descent);
        }
    }
    if run.cp_lim <= cp_min {
        // Never happens with a valid document; make progress anyway.
        run.cp_lim = cp_min + 1;
    }
    let left = match pap.justify {
        Justify::Left => 0,
        Justify::Right => dxp_doc.saturating_sub(run.xp_lim),
        Justify::Center => dxp_doc.saturating_sub(run.xp_lim) / 2,
    };
    let mut dyp = run.ascent.saturating_add(run.descent);
    if pap.line_num != DEN {
        dyp = (i64::from(dyp) * i64::from(pap.line_num) / i64::from(DEN)) as i32;
    }
    dyp = dyp.saturating_add(pap.line_extra);
    if is_min_para(chars, run.cp_lim) || run.cp_lim == chars.len() {
        if pap.after_num != DEN {
            dyp = (i64::from(dyp) * i64::from(pap.after_num) / i64::from(DEN)) as i32;
        }
        dyp = dyp.saturating_add(pap.after_extra);
    }
    // Glyphs: what the runs drew, within the line.
    let text_len = doc.text.text.chars().count();
    let mut glyphs = Vec::new();
    for (from, to, xp, font) in &pieces {
        let mut x = *xp;
        for (cp, &ch) in chars
            .iter()
            .enumerate()
            .take((*to).min(run.cp_lim))
            .skip(*from)
        {
            if cp >= text_len || matches!(ch, '\r' | '\n' | '\t') {
                continue;
            }
            let advance = font.advance(ch);
            glyphs.push(Glyph {
                cp,
                ch,
                x: left.saturating_add(x),
                advance,
            });
            x = x.saturating_add(advance);
        }
    }
    Line {
        start: cp_min,
        end: run.cp_lim,
        top,
        height: dyp.max(1),
        ascent: run.ascent.max(1),
        width: run.xp_lim,
        left,
        justify: pap.justify,
        glyphs,
    }
}

/// Lay out `text` in a column `width` pixels wide (`_DxpDoc`).
pub fn layout(text: &RichText, width: i32) -> Vec<Line> {
    let fonts = WinFonts::get();
    let mut chars: Vec<char> = text.text.chars().collect();
    chars.push('\r');
    let doc = Doc {
        text,
        chars,
        defaults: CharProps {
            style: 0,
            font: text.default_font.clone(),
            size: text.default_size,
            offset: 0,
            fore: crate::text::Acr::BLACK,
            back: crate::text::Acr::Clear,
        },
    };
    let mut lines = Vec::new();
    let mut cp = 0usize;
    let mut top = 0i32;
    while cp < doc.chars.len() {
        let line = calc_line(&doc, fonts, cp, top, width);
        top = top.saturating_add(line.height);
        cp = line.end.max(cp + 1);
        lines.push(line);
    }
    lines
}

/// Total height of a layout (`TXTG::GetNaturalSize`).
pub fn height(lines: &[Line]) -> i32 {
    lines.last().map_or(0, |l| l.top.saturating_add(l.height))
}

type LayoutMap = std::collections::HashMap<(usize, usize, i32), Arc<Vec<Line>>>;

/// A memo of layouts by text and width, for callers that lay the same boxes out often.
#[derive(Debug, Default)]
pub struct LayoutCache {
    map: std::sync::Mutex<LayoutMap>,
}

impl LayoutCache {
    /// The layout of `text` at `width`. Texts are told apart by address and length, so
    /// use one cache per set of texts that stay alive and unchanged (a movie).
    pub fn get(&self, text: &RichText, width: i32) -> Arc<Vec<Line>> {
        let key = (text as *const RichText as usize, text.text.len(), width);
        let mut map = match self.map.lock() {
            Ok(m) => m,
            Err(p) => p.into_inner(),
        };
        if let Some(l) = map.get(&key) {
            return l.clone();
        }
        if map.len() > 4096 {
            map.clear();
        }
        let l = Arc::new(layout(text, width));
        map.insert(key, l.clone());
        l
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::{Paragraph, TextRun};

    fn doc(s: &str, font: &str, size: i32) -> RichText {
        let chars: Vec<char> = s.chars().collect();
        let mut paragraphs = Vec::new();
        let mut start = 0;
        for (i, &c) in chars.iter().enumerate() {
            if c == '\n' && i > 0 && chars[i - 1] == '\r' {
                start = i + 1;
            } else if c == '\r' {
                paragraphs.push(Paragraph {
                    start,
                    end: i,
                    props: ParaProps::default(),
                });
                start = i + 1;
            }
        }
        paragraphs.push(Paragraph {
            start,
            end: chars.len(),
            props: ParaProps::default(),
        });
        let props = CharProps {
            style: 0,
            font: font.into(),
            size,
            offset: 0,
            fore: crate::text::Acr::BLACK,
            back: crate::text::Acr::Clear,
        };
        RichText {
            text: s.into(),
            default_font: font.into(),
            default_size: size,
            default_width: 100,
            background: crate::text::Acr::Clear,
            runs: vec![TextRun {
                start: 0,
                end: chars.len(),
                props,
            }],
            paragraphs,
            unknown_sprms: Vec::new(),
        }
    }

    fn texts(t: &RichText, lines: &[Line]) -> Vec<String> {
        let c: Vec<char> = t.text.chars().collect();
        lines
            .iter()
            .map(|l| c[l.start.min(c.len())..l.end.min(c.len())].iter().collect())
            .collect()
    }

    #[test]
    fn empty_text_is_one_line() {
        let t = doc("", "Comic Sans MS", 24);
        let l = layout(&t, 300);
        assert_eq!(l.len(), 1);
        assert_eq!(height(&l), 33);
    }

    #[test]
    fn final_paragraph_mark_adds_a_line() {
        // "a\r" + the document's own final mark = 2 lines.
        let t = doc("a\r", "Comic Sans MS", 14);
        assert_eq!(height(&layout(&t, 300)), 2 * 19);
    }

    #[test]
    fn spaces_hang_then_wrap() {
        let t = doc("aaaa    bbbb", "Courier New", 20);
        let w = WinFonts::get().advance("Courier New", 0, 20, 'a');
        // Room for 5 characters: "aaaa " fits, the next space hangs, the others wrap.
        let l = layout(&t, 5 * w);
        assert_eq!(texts(&t, &l), ["aaaa  ", "  ", "bbbb"]);
    }

    #[test]
    fn long_word_is_cut() {
        let t = doc("abcdefghij", "Courier New", 20);
        let w = WinFonts::get().advance("Courier New", 0, 20, 'a');
        let l = layout(&t, 4 * w);
        assert_eq!(texts(&t, &l), ["abcd", "efgh", "ij"]);
    }

    #[test]
    fn tabs_go_to_stops() {
        let t = doc("a\tb", "Courier New", 20);
        let l = layout(&t, 400);
        assert_eq!(l.len(), 1);
        let b = l[0].glyphs.iter().find(|g| g.ch == 'b').unwrap();
        assert_eq!(b.x % 18, 0);
    }

    #[test]
    fn centered() {
        let t = {
            let mut t = doc("ab", "Arial", 20);
            t.paragraphs[0].props.justify = Justify::Center;
            t
        };
        let l = layout(&t, 200);
        assert_eq!(l[0].left, (200 - l[0].width) / 2);
        assert_eq!(l[0].glyphs[0].x, l[0].left);
    }

    #[test]
    fn venus31_opening_credits() {
        // The opening credits of the sample movie Venus31 (Comic Sans MS 24 px in a box
        // 338 px wide) take 891 px in the real engine: it scrolls them for 596 px.
        let body = "In the year 1995, movies based on real space missions were big hits.  \
            Based on this, many more movies about real space missions were made.    We ran \
            out of real space missions about 7 movies back, so now we are just making stuff \
            up. \r\n\r\n In the year 2009, the space craft VENUS 31 is racing home after \
            stealing the SPACE STAR plans from an alien race bent on destroying human kind.  \
            The lives of everyone on planet Earth depend on the safe arrival of VENUS \
            31.......";
        let s = format!("{}{body}", "\r\n".repeat(8));
        let t = doc(&s, "Comic Sans MS", 24);
        assert_eq!(height(&layout(&t, 338)), 891);
    }

    #[test]
    fn never_panics_on_odd_input() {
        for s in ["\t\t\t", "\n\n", " ", "\r", "a\u{0}b", "   x   "] {
            for w in [-5, 0, 1, 3, 1000] {
                let t = doc(s, "Nope", 9);
                let l = layout(&t, w);
                assert!(!l.is_empty());
                assert!(l.windows(2).all(|p| p[0].end <= p[1].start));
            }
        }
    }
}

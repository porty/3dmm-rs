//! Approximate text box layout (line breaking and line heights).
//!
//! 3DMM lays text boxes out with GDI and whatever fonts Windows has (`kauai/SRC/RTXT2.CPP`,
//! fonts are created with `lfHeight = -dypFont`, so the size is the em height in pixels
//! and a line is `tmHeight + tmExternalLeading` tall). The fonts themselves are not
//! available here, so this uses their vertical metrics (from the fonts' `OS/2`/`hhea`
//! tables) and an average character width. Line heights, which decide how long a
//! credits box scrolls, are therefore close to exact; line breaks are approximate.

use crate::text::{Justify, RichText};

/// Metrics of a Windows font, as fractions of the em.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FontInfo {
    pub ascent: f32,
    pub descent: f32,
    pub external_leading: f32,
    /// `xAvgCharWidth`.
    pub avg_width: f32,
}

impl FontInfo {
    /// Metrics for a font name (case-insensitive), with a generic fallback.
    pub fn for_name(name: &str) -> FontInfo {
        let n = name.to_ascii_lowercase();
        let (ascent, descent, external_leading, avg_width) = if n.starts_with("comic sans") {
            (2257.0, 597.0, 0.0, 1038.0)
        } else if n.starts_with("arial") {
            (1854.0, 434.0, 67.0, 904.0)
        } else if n.starts_with("times") {
            (1825.0, 443.0, 87.0, 821.0)
        } else if n.starts_with("courier") {
            (1705.0, 615.0, 0.0, 1229.0)
        } else if n.starts_with("ms sans") || n.starts_with("tahoma") || n.starts_with("verdana") {
            (2059.0, 430.0, 0.0, 1000.0)
        } else {
            (1854.0, 434.0, 67.0, 950.0)
        };
        FontInfo {
            ascent: ascent / 2048.0,
            descent: descent / 2048.0,
            external_leading: external_leading / 2048.0,
            avg_width: avg_width / 2048.0,
        }
    }

    /// GDI's `tmAscent`, `tmDescent` and `tmExternalLeading` for an em of `size` px.
    pub fn pixel_metrics(&self, size: i32) -> (i32, i32, i32) {
        let s = size.max(1) as f32;
        (
            (self.ascent * s).round() as i32,
            (self.descent * s).round() as i32,
            (self.external_leading * s).round() as i32,
        )
    }
}

/// Character advance widths, so a renderer can supply real ones.
pub trait Advances {
    /// Advance of `ch` in font `font` at `size` px.
    fn advance(&self, font: &str, size: i32, ch: char) -> f32;
}

/// Average-width advances from [`FontInfo`].
#[derive(Debug, Clone, Copy, Default)]
pub struct AverageAdvances;

impl Advances for AverageAdvances {
    fn advance(&self, font: &str, size: i32, ch: char) -> f32 {
        let w = FontInfo::for_name(font).avg_width * size.max(1) as f32;
        match ch {
            ' ' => w * 0.55,
            'i' | 'l' | 'j' | '.' | ',' | '\'' | '!' | '|' | ':' | ';' => w * 0.5,
            'm' | 'w' | 'M' | 'W' => w * 1.5,
            c if c.is_uppercase() => w * 1.2,
            _ => w,
        }
    }
}

/// One laid-out line.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    /// Character range.
    pub start: usize,
    pub end: usize,
    /// Top of the line from the top of the text.
    pub top: i32,
    pub height: i32,
    /// Baseline from the line's top.
    pub ascent: i32,
    /// Width of the text on the line.
    pub width: f32,
    pub justify: Justify,
}

/// Lay out `text` in a column `width` pixels wide.
pub fn layout(text: &RichText, width: i32, adv: &dyn Advances) -> Vec<Line> {
    let chars: Vec<char> = text.text.chars().collect();
    let width = width.max(1) as f32;
    let props_at = |cp: usize| {
        text.runs
            .iter()
            .find(|r| cp >= r.start && cp < r.end)
            .map(|r| (r.props.font.as_str(), r.props.size))
            .unwrap_or((text.default_font.as_str(), text.default_size))
    };
    let mut lines = Vec::new();
    let mut y = 0i32;
    for p in &text.paragraphs {
        let end = p.end.min(chars.len());
        let mut start = p.start.min(end);
        loop {
            // Greedy word wrap.
            let mut x = 0.0f32;
            let mut last_break: Option<usize> = None;
            let mut cut = end;
            let mut i = start;
            while i < end {
                let (f, s) = props_at(i);
                let a = adv.advance(f, s, chars[i]);
                if x + a > width && i > start {
                    cut = match last_break {
                        Some(b) if b > start => b,
                        _ => i,
                    };
                    break;
                }
                x += a;
                if chars[i] == ' ' {
                    last_break = Some(i + 1);
                }
                i += 1;
            }
            // Line metrics: tallest run on the line (or the paragraph mark's size).
            let (mut asc, mut desc, mut ext) = (0, 0, 0);
            let probe_end = cut.max(start + 1);
            for cp in start..probe_end {
                let (f, s) = props_at(cp.min(chars.len().saturating_sub(1)));
                let (a, d, e) = FontInfo::for_name(f).pixel_metrics(s);
                asc = asc.max(a);
                desc = desc.max(d);
                ext = ext.max(e);
            }
            let natural = asc + desc + ext;
            let h = (i64::from(natural) * i64::from(p.props.line_num) / 256
                + i64::from(p.props.line_extra))
            .clamp(1, 1 << 16) as i32;
            let w: f32 = (start..cut)
                .map(|i| {
                    let (f, s) = props_at(i);
                    adv.advance(f, s, chars[i])
                })
                .sum();
            lines.push(Line {
                start,
                end: cut,
                top: y,
                height: h.max(1),
                ascent: asc,
                width: w,
                justify: p.props.justify,
            });
            y = y.saturating_add(h);
            if cut >= end {
                break;
            }
            start = cut;
            // Skip spaces at the start of a wrapped line.
            while start < end && chars[start] == ' ' {
                start += 1;
            }
            if start >= end {
                break;
            }
        }
    }
    lines
}

/// Total height of a layout.
pub fn height(lines: &[Line]) -> i32 {
    lines.last().map_or(0, |l| l.top + l.height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comic_sans_line_height() {
        // GDI: lfHeight -24 -> tmAscent 26 + tmDescent 7.
        assert_eq!(
            FontInfo::for_name("Comic Sans MS").pixel_metrics(24),
            (26, 7, 0)
        );
    }
}

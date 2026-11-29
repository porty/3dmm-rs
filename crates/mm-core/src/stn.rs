//! Kauai strings: the serialized `STN` format and the length-prefixed `ST`
//! strings stored in string tables.
//!
//! Source: `kauai/SRC/UTILSTR.H` and `UTILSTR.CPP` (`STN::GetData`,
//! `STN::FSetData`, `STN::CbData`).
//!
//! A serialized STN is
//!
//! ```text
//! osk   u16          which character set wrote it (palindromic: byte order free)
//! cch   u8  | u16    length in characters (u16 for the Unicode osks)
//! chars cch × (u8 | u16)
//! nul   u8  | u16    terminating zero
//! ```
//!
//! The 16-bit Unicode variants store `cch`, the characters and the NUL in the
//! byte order implied by the osk (`koskUniWin` little endian, `koskUniMac`
//! big endian). Strings hold at most 255 characters (`kcchMaxStn`) and may not
//! contain embedded NULs.

use std::fmt;

use crate::error::{Error, Result};

/// Maximum characters in a Kauai string (`kcchMaxStn`).
pub const MAX_CHARS: usize = 255;

/// Operating-system / character-set kind (`osk`) of serialized strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Osk {
    /// `koskSbMac` (0x0202): single byte, Mac Roman.
    SbMac,
    /// `koskSbWin` (0x0303): single byte, Windows-1252. Used by all 3DMM files.
    SbWin,
    /// `koskUniMac` (0x0404): UTF-16 big endian.
    UniMac,
    /// `koskUniWin` (0x0505): UTF-16 little endian.
    UniWin,
}

impl Osk {
    /// Parse a raw osk value.
    pub fn from_u16(v: u16) -> Option<Self> {
        match v {
            0x0202 => Some(Osk::SbMac),
            0x0303 => Some(Osk::SbWin),
            0x0404 => Some(Osk::UniMac),
            0x0505 => Some(Osk::UniWin),
            _ => None,
        }
    }

    /// The raw osk value.
    pub fn to_u16(self) -> u16 {
        match self {
            Osk::SbMac => 0x0202,
            Osk::SbWin => 0x0303,
            Osk::UniMac => 0x0404,
            Osk::UniWin => 0x0505,
        }
    }

    /// Size of one character in bytes (`CbCharOsk`).
    pub fn char_size(self) -> usize {
        match self {
            Osk::SbMac | Osk::SbWin => 1,
            Osk::UniMac | Osk::UniWin => 2,
        }
    }

    fn u16_at(self, b: &[u8], at: usize) -> Option<u16> {
        let s = b.get(at..at.checked_add(2)?)?;
        Some(match self {
            Osk::UniMac => u16::from_be_bytes([s[0], s[1]]),
            _ => u16::from_le_bytes([s[0], s[1]]),
        })
    }

    fn u16_bytes(self, v: u16) -> [u8; 2] {
        match self {
            Osk::UniMac => v.to_be_bytes(),
            _ => v.to_le_bytes(),
        }
    }
}

impl fmt::Display for Osk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Osk::SbMac => "SbMac",
            Osk::SbWin => "SbWin",
            Osk::UniMac => "UniMac",
            Osk::UniWin => "UniWin",
        };
        f.write_str(s)
    }
}

/// A decoded Kauai string together with the osk it was stored in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stn {
    /// Character set the string was stored in.
    pub osk: Osk,
    /// The text.
    pub text: String,
}

/// Windows-1252 code points for bytes 0x80..=0x9F. Bytes undefined in 1252
/// map to the C1 control with the same value (as WHATWG and Windows do).
const CP1252_80: [u16; 32] = [
    0x20AC, 0x0081, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039,
    0x0152, 0x008D, 0x017D, 0x008F, 0x0090, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014,
    0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0x009D, 0x017E, 0x0178,
];

/// Mac Roman code points for bytes 0x80..=0xFF.
const MAC_ROMAN_80: [u16; 128] = [
    0x00C4, 0x00C5, 0x00C7, 0x00C9, 0x00D1, 0x00D6, 0x00DC, 0x00E1, 0x00E0, 0x00E2, 0x00E4, 0x00E3,
    0x00E5, 0x00E7, 0x00E9, 0x00E8, 0x00EA, 0x00EB, 0x00ED, 0x00EC, 0x00EE, 0x00EF, 0x00F1, 0x00F3,
    0x00F2, 0x00F4, 0x00F6, 0x00F5, 0x00FA, 0x00F9, 0x00FB, 0x00FC, 0x2020, 0x00B0, 0x00A2, 0x00A3,
    0x00A7, 0x2022, 0x00B6, 0x00DF, 0x00AE, 0x00A9, 0x2122, 0x00B4, 0x00A8, 0x2260, 0x00C6, 0x00D8,
    0x221E, 0x00B1, 0x2264, 0x2265, 0x00A5, 0x00B5, 0x2202, 0x2211, 0x220F, 0x03C0, 0x222B, 0x00AA,
    0x00BA, 0x03A9, 0x00E6, 0x00F8, 0x00BF, 0x00A1, 0x00AC, 0x221A, 0x0192, 0x2248, 0x2206, 0x00AB,
    0x00BB, 0x2026, 0x00A0, 0x00C0, 0x00C3, 0x00D5, 0x0152, 0x0153, 0x2013, 0x2014, 0x201C, 0x201D,
    0x2018, 0x2019, 0x00F7, 0x25CA, 0x00FF, 0x0178, 0x2044, 0x00A4, 0x2039, 0x203A, 0xFB01, 0xFB02,
    0x2021, 0x00B7, 0x201A, 0x201E, 0x2030, 0x00C2, 0x00CA, 0x00C1, 0x00CB, 0x00C8, 0x00CD, 0x00CE,
    0x00CF, 0x00CC, 0x00D3, 0x00D4, 0xF8FF, 0x00D2, 0x00DA, 0x00DB, 0x00D9, 0x0131, 0x02C6, 0x02DC,
    0x00AF, 0x02D8, 0x02D9, 0x02DA, 0x00B8, 0x02DD, 0x02DB, 0x02C7,
];

fn sb_char(b: u8, osk: Osk) -> char {
    let cp = match (osk, b) {
        (_, 0..=0x7f) => b as u16,
        (Osk::SbMac, _) => MAC_ROMAN_80[(b - 0x80) as usize],
        (_, 0x80..=0x9f) => CP1252_80[(b - 0x80) as usize],
        _ => b as u16,
    };
    char::from_u32(cp as u32).unwrap_or('\u{FFFD}')
}

/// Decode single-byte text in the given single-byte osk (Windows-1252 for
/// [`Osk::SbWin`], Mac Roman for [`Osk::SbMac`]).
pub fn decode_single_byte(bytes: &[u8], osk: Osk) -> String {
    bytes.iter().map(|&b| sb_char(b, osk)).collect()
}

/// Encode text as Windows-1252, or `None` if a character is not representable.
pub fn encode_cp1252(text: &str) -> Option<Vec<u8>> {
    text.chars()
        .map(|c| {
            let cp = c as u32;
            match cp {
                0..=0x7f | 0xa0..=0xff => Some(cp as u8),
                _ => CP1252_80
                    .iter()
                    .position(|&x| x as u32 == cp)
                    .map(|i| 0x80 + i as u8),
            }
        })
        .collect()
}

fn decode_utf16(units: &[u16]) -> String {
    char::decode_utf16(units.iter().copied())
        .map(|r| r.unwrap_or('\u{FFFD}'))
        .collect()
}

/// Decode a serialized STN from the start of `data`.
///
/// Returns the string and the number of bytes consumed. Fails (as Kauai's
/// `STN::FSetData` does) on an unknown osk, a missing terminator, a length
/// above 255 or an embedded NUL.
pub fn decode_stn(data: &[u8]) -> Result<(Stn, usize)> {
    let raw_osk = data
        .get(..2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .ok_or_else(|| Error::invalid("STN: missing osk"))?;
    let osk = Osk::from_u16(raw_osk)
        .ok_or_else(|| Error::invalid(format!("STN: unknown osk {raw_osk:#06x}")))?;
    let (text, used) = decode_st_inner(&data[2..], osk, true)?;
    Ok((Stn { osk, text }, used + 2))
}

/// Decode a length-prefixed `ST` string (as stored in GST/AST string tables)
/// in the given osk. There is no terminator. Returns text and bytes consumed.
pub fn decode_st(data: &[u8], osk: Osk) -> Result<(String, usize)> {
    decode_st_inner(data, osk, false)
}

fn decode_st_inner(data: &[u8], osk: Osk, terminated: bool) -> Result<(String, usize)> {
    let cs = osk.char_size();
    let cch = if cs == 1 {
        *data
            .first()
            .ok_or_else(|| Error::invalid("string: missing length"))? as usize
    } else {
        osk.u16_at(data, 0)
            .ok_or_else(|| Error::invalid("string: missing length"))? as usize
    };
    if cch > MAX_CHARS {
        return Err(Error::invalid(format!(
            "string: length {cch} exceeds {MAX_CHARS}"
        )));
    }
    let body = cs + cch * cs;
    let total = body + if terminated { cs } else { 0 };
    if data.len() < total {
        return Err(Error::invalid("string: truncated"));
    }
    let text = if cs == 1 {
        let chars = &data[1..body];
        if terminated && data[body] != 0 {
            return Err(Error::invalid("string: missing terminating NUL"));
        }
        if chars.contains(&0) {
            return Err(Error::invalid("string: embedded NUL"));
        }
        decode_single_byte(chars, osk)
    } else {
        let units: Vec<u16> = (0..cch)
            .map(|i| osk.u16_at(data, cs + i * 2).unwrap_or(0))
            .collect();
        if terminated && osk.u16_at(data, body) != Some(0) {
            return Err(Error::invalid("string: missing terminating NUL"));
        }
        if units.contains(&0) {
            return Err(Error::invalid("string: embedded NUL"));
        }
        decode_utf16(&units)
    };
    Ok((text, total))
}

/// Encode text in `osk` as an `ST` (length prefix, characters, no NUL).
/// Single-byte osks are always written as Windows-1252.
pub fn encode_st(text: &str, osk: Osk) -> Result<Vec<u8>> {
    encode_inner(text, osk, false)
}

/// Serialize text as an STN. Uses [`Osk::SbWin`] (what 3DMM itself writes)
/// when the text is representable in Windows-1252, else [`Osk::UniWin`].
pub fn encode_stn(text: &str) -> Result<Vec<u8>> {
    let osk = if encode_cp1252(text).is_some() {
        Osk::SbWin
    } else {
        Osk::UniWin
    };
    encode_stn_osk(text, osk)
}

/// Serialize text as an STN in a specific osk.
pub fn encode_stn_osk(text: &str, osk: Osk) -> Result<Vec<u8>> {
    let mut out = osk.to_u16().to_le_bytes().to_vec();
    out.extend(encode_inner(text, osk, true)?);
    Ok(out)
}

fn encode_inner(text: &str, osk: Osk, terminated: bool) -> Result<Vec<u8>> {
    if text.contains('\0') {
        return Err(Error::invalid("string contains NUL"));
    }
    let mut out = Vec::new();
    if osk.char_size() == 1 {
        if osk == Osk::SbMac {
            return Err(Error::unsupported("encoding Mac Roman strings"));
        }
        let b = encode_cp1252(text).ok_or_else(|| {
            Error::invalid(format!("{text:?} is not representable in Windows-1252"))
        })?;
        if b.len() > MAX_CHARS {
            return Err(Error::too_large(format!(
                "string longer than {MAX_CHARS} characters"
            )));
        }
        out.push(b.len() as u8);
        out.extend_from_slice(&b);
        if terminated {
            out.push(0);
        }
    } else {
        let units: Vec<u16> = text.encode_utf16().collect();
        if units.len() > MAX_CHARS {
            return Err(Error::too_large(format!(
                "string longer than {MAX_CHARS} characters"
            )));
        }
        out.extend(osk.u16_bytes(units.len() as u16));
        for u in units {
            out.extend(osk.u16_bytes(u));
        }
        if terminated {
            out.extend([0, 0]);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sbwin_roundtrip() {
        let b = encode_stn("Caf\u{e9} \u{20ac}").unwrap();
        assert_eq!(&b[..3], &[0x03, 0x03, 6]);
        assert_eq!(b.len(), 2 + 1 + 6 + 1);
        let (s, n) = decode_stn(&b).unwrap();
        assert_eq!(n, b.len());
        assert_eq!(s.osk, Osk::SbWin);
        assert_eq!(s.text, "Caf\u{e9} \u{20ac}");
    }

    #[test]
    fn unicode_roundtrip() {
        for osk in [Osk::UniWin, Osk::UniMac] {
            let b = encode_stn_osk("\u{65e5}\u{672c}", osk).unwrap();
            assert_eq!(b.len(), 2 + 2 + 4 + 2);
            let (s, n) = decode_stn(&b).unwrap();
            assert_eq!(
                (s.osk, s.text.as_str(), n),
                (osk, "\u{65e5}\u{672c}", b.len())
            );
        }
        assert_eq!(encode_stn("\u{65e5}").unwrap()[0], 0x05);
    }

    #[test]
    fn mac_roman() {
        let b = [0x02, 0x02, 2, 0x8e, 0xa5, 0];
        assert_eq!(decode_stn(&b).unwrap().0.text, "\u{e9}\u{2022}");
    }

    #[test]
    fn rejects_bad() {
        assert!(decode_stn(&[]).is_err());
        assert!(decode_stn(&[3, 3]).is_err());
        assert!(decode_stn(&[3, 3, 2, b'a']).is_err());
        assert!(decode_stn(&[3, 3, 2, b'a', b'b', 1]).is_err());
        assert!(decode_stn(&[3, 3, 2, b'a', 0, 0]).is_err());
        assert!(decode_stn(&[9, 9, 0, 0]).is_err());
        assert!(decode_stn(&[5, 5, 0xff, 0xff]).is_err());
        assert!(encode_stn(&"x".repeat(256)).is_err());
        assert!(encode_stn("a\0b").is_err());
    }

    #[test]
    fn st_strings() {
        let b = encode_st("abc", Osk::SbWin).unwrap();
        assert_eq!(b, [3, b'a', b'b', b'c']);
        assert_eq!(decode_st(&b, Osk::SbWin).unwrap(), ("abc".to_string(), 4));
        let b = encode_st("ab", Osk::UniWin).unwrap();
        assert_eq!(decode_st(&b, Osk::UniWin).unwrap(), ("ab".to_string(), 6));
    }
}

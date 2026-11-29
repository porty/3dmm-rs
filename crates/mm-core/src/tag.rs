//! Chunk identifiers: `CTG` (chunk tag), `CNO` (chunk number), `CHID` (child id).
//!
//! In Kauai (`kauai/SRC/CHUNK.H`) all three are `ulong`. A CTG is by
//! convention a four-character code written as a C multi-character literal
//! such as `'MVIE'`, i.e. the first character is the most significant byte.
//! Shorter tags are padded with spaces (`'GST '`).

use std::fmt;
use std::str::FromStr;

use crate::error::Error;

/// A chunk tag (Kauai `CTG`), e.g. `MVIE`, `TMPL`, `GST `.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct ChunkTag(pub u32);

impl ChunkTag {
    /// Build a tag from its four characters, most significant first.
    pub const fn from_bytes(b: [u8; 4]) -> Self {
        ChunkTag(u32::from_be_bytes(b))
    }

    /// Build a tag from a 4-byte string literal: `ChunkTag::new(b"MVIE")`.
    pub const fn new(b: &[u8; 4]) -> Self {
        Self::from_bytes(*b)
    }

    /// The four characters, most significant first.
    pub const fn to_bytes(self) -> [u8; 4] {
        self.0.to_be_bytes()
    }

    /// Whether all four characters are printable ASCII (space through `~`).
    pub fn is_printable(self) -> bool {
        self.to_bytes().iter().all(|&c| (0x20..=0x7e).contains(&c))
    }

    /// Render as text that [`FromStr`] parses back exactly: the four
    /// characters when printable, otherwise `0x` followed by 8 hex digits.
    pub fn to_roundtrip_string(self) -> String {
        if self.is_printable() {
            self.to_string()
        } else {
            format!("0x{:08X}", self.0)
        }
    }
}

impl fmt::Display for ChunkTag {
    /// Always four characters; non-printable bytes are shown as `?`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s: String = self
            .to_bytes()
            .iter()
            .map(|&c| {
                if (0x20..=0x7e).contains(&c) {
                    c as char
                } else {
                    '?'
                }
            })
            .collect();
        f.pad(&s)
    }
}

impl fmt::Debug for ChunkTag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_printable() {
            write!(f, "ChunkTag({:?})", self.to_string())
        } else {
            write!(f, "ChunkTag(0x{:08X})", self.0)
        }
    }
}

impl FromStr for ChunkTag {
    type Err = Error;

    /// Accepts 1–4 printable ASCII characters (padded with spaces on the
    /// right, as Kauai does) or a `0x`-prefixed hexadecimal value.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X"))
            && !hex.is_empty()
            && hex.len() <= 8
            && hex.bytes().all(|c| c.is_ascii_hexdigit())
        {
            return u32::from_str_radix(hex, 16)
                .map(ChunkTag)
                .map_err(|_| Error::invalid(format!("bad chunk tag {s:?}")));
        }
        let b = s.as_bytes();
        if b.is_empty() || b.len() > 4 || !b.iter().all(|&c| (0x20..=0x7e).contains(&c)) {
            return Err(Error::invalid(format!(
                "bad chunk tag {s:?}: expected 1-4 printable ASCII characters or 0xHEX"
            )));
        }
        let mut a = [b' '; 4];
        a[..b.len()].copy_from_slice(b);
        Ok(ChunkTag::from_bytes(a))
    }
}

impl From<u32> for ChunkTag {
    fn from(v: u32) -> Self {
        ChunkTag(v)
    }
}

impl From<ChunkTag> for u32 {
    fn from(v: ChunkTag) -> Self {
        v.0
    }
}

macro_rules! number_type {
    ($(#[$m:meta])* $name:ident) => {
        $(#[$m])*
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
        pub struct $name(pub u32);

        impl fmt::Display for $name {
            /// Hexadecimal, as Kauai tools print them (`0x00002010`).
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                if f.alternate() {
                    write!(f, "{}", self.0)
                } else {
                    write!(f, "0x{:08X}", self.0)
                }
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}(0x{:X})", stringify!($name), self.0)
            }
        }

        impl FromStr for $name {
            type Err = Error;
            /// Decimal, or hexadecimal with a `0x` prefix.
            fn from_str(s: &str) -> Result<Self, Self::Err> {
                let r = if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
                    u32::from_str_radix(h, 16)
                } else {
                    s.parse::<u32>()
                };
                r.map($name).map_err(|_| Error::invalid(format!("bad number {s:?}")))
            }
        }

        impl From<u32> for $name {
            fn from(v: u32) -> Self {
                $name(v)
            }
        }

        impl From<$name> for u32 {
            fn from(v: $name) -> Self {
                v.0
            }
        }
    };
}

number_type!(
    /// A chunk number (Kauai `CNO`). Together with a [`ChunkTag`] it uniquely
    /// identifies a chunk within a chunky file.
    ChunkNumber
);
number_type!(
    /// A child id (Kauai `CHID`): a client-defined number attached to a
    /// parent → child edge.
    ChildId
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_and_parse() {
        let t = ChunkTag::new(b"MVIE");
        assert_eq!(t.0, 0x4D56_4945);
        assert_eq!(t.to_string(), "MVIE");
        assert_eq!("MVIE".parse::<ChunkTag>().unwrap(), t);
        assert_eq!("GST".parse::<ChunkTag>().unwrap(), ChunkTag::new(b"GST "));
        assert_eq!(ChunkTag(0x0102_0304).to_string(), "????");
        assert_eq!(ChunkTag(0x0102_0304).to_roundtrip_string(), "0x01020304");
        assert_eq!(
            "0x01020304".parse::<ChunkTag>().unwrap(),
            ChunkTag(0x0102_0304)
        );
        assert!("TOOLONG".parse::<ChunkTag>().is_err());
        assert!("".parse::<ChunkTag>().is_err());
        assert_eq!(format!("{:<6}|", t), "MVIE  |");
    }

    #[test]
    fn numbers() {
        assert_eq!(ChunkNumber(0x2010).to_string(), "0x00002010");
        assert_eq!(format!("{:#}", ChunkNumber(16)), "16");
        assert_eq!(
            "0x2010".parse::<ChunkNumber>().unwrap(),
            ChunkNumber(0x2010)
        );
        assert_eq!("12".parse::<ChildId>().unwrap(), ChildId(12));
        assert!("x".parse::<ChildId>().is_err());
    }
}

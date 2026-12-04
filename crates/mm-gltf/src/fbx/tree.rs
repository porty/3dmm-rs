//! FBX node records: the binary format (7.x: 32-bit offsets before 7500, 64-bit from
//! 7500; arrays raw or zlib-compressed) and the ASCII format, read into one tree.
//! Writers for both, used by the tests (and to make fuzz seeds). See `docs/formats/fbx.md`.
//!
//! Every length in the file is checked before anything is allocated for it, against the
//! file's size and the [`Limits`]: the number of records, nesting depth, elements per
//! array and in all, and the bytes a compressed array may inflate to (exactly its
//! declared size, so a zlib bomb stops at that size).

use mm_core::{Error, Result};

/// The 23 bytes every binary FBX starts with (then a little-endian `u32` version).
pub const BINARY_MAGIC: &[u8; 23] = b"Kaydara FBX Binary  \x00\x1a\x00";

/// Budgets for reading a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Node records in all.
    pub max_records: usize,
    /// Nesting depth.
    pub max_depth: usize,
    /// Elements in one array.
    pub max_array: usize,
    /// Bytes of decoded arrays (and raw/string data) in all: what a compressed array
    /// inflates to counts here before it is inflated.
    pub max_decoded: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_records: 2 << 20,
            max_depth: 64,
            max_array: 64 << 20,
            max_decoded: 768 << 20,
        }
    }
}

/// One property value of a record.
#[derive(Debug, Clone, PartialEq)]
pub enum Prop {
    Bool(bool),
    I16(i16),
    I32(i32),
    I64(i64),
    F32(f32),
    F64(f64),
    /// `S` (lossily decoded: names are usually ASCII or UTF-8).
    Str(String),
    /// `R`.
    Raw(Vec<u8>),
    BoolArray(Vec<bool>),
    I32Array(Vec<i32>),
    I64Array(Vec<i64>),
    F32Array(Vec<f32>),
    F64Array(Vec<f64>),
}

impl Prop {
    /// A number as `f64` (booleans as 0/1).
    pub fn as_f64(&self) -> Option<f64> {
        Some(match *self {
            Prop::Bool(b) => f64::from(u8::from(b)),
            Prop::I16(v) => f64::from(v),
            Prop::I32(v) => f64::from(v),
            Prop::I64(v) => v as f64,
            Prop::F32(v) => f64::from(v),
            Prop::F64(v) => v,
            _ => return None,
        })
    }

    /// An integer (floats with no fraction too: the ASCII format has one number type).
    pub fn as_i64(&self) -> Option<i64> {
        match *self {
            Prop::Bool(b) => Some(i64::from(b)),
            Prop::I16(v) => Some(i64::from(v)),
            Prop::I32(v) => Some(i64::from(v)),
            Prop::I64(v) => Some(v),
            Prop::F32(v) => float_int(f64::from(v)),
            Prop::F64(v) => float_int(v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Prop::Str(s) => Some(s),
            _ => None,
        }
    }

    /// Elements of a numeric array.
    pub fn array_len(&self) -> Option<usize> {
        Some(match self {
            Prop::BoolArray(v) => v.len(),
            Prop::I32Array(v) => v.len(),
            Prop::I64Array(v) => v.len(),
            Prop::F32Array(v) => v.len(),
            Prop::F64Array(v) => v.len(),
            _ => return None,
        })
    }

    /// A numeric array as `f64`s.
    pub fn to_f64s(&self) -> Option<Vec<f64>> {
        Some(match self {
            Prop::BoolArray(v) => v.iter().map(|&b| f64::from(u8::from(b))).collect(),
            Prop::I32Array(v) => v.iter().map(|&x| f64::from(x)).collect(),
            Prop::I64Array(v) => v.iter().map(|&x| x as f64).collect(),
            Prop::F32Array(v) => v.iter().map(|&x| f64::from(x)).collect(),
            Prop::F64Array(v) => v.clone(),
            _ => return None,
        })
    }

    /// A numeric array as `i64`s (floats truncated; the ASCII reader stores whole
    /// numbers as integers).
    pub fn to_i64s(&self) -> Option<Vec<i64>> {
        Some(match self {
            Prop::BoolArray(v) => v.iter().map(|&b| i64::from(b)).collect(),
            Prop::I32Array(v) => v.iter().map(|&x| i64::from(x)).collect(),
            Prop::I64Array(v) => v.clone(),
            Prop::F32Array(v) => v.iter().map(|&x| x as i64).collect(),
            Prop::F64Array(v) => v.iter().map(|&x| x as i64).collect(),
            _ => return None,
        })
    }
}

fn float_int(v: f64) -> Option<i64> {
    (v.is_finite() && v.fract() == 0.0 && v.abs() < 9.0e18).then_some(v as i64)
}

/// A node record: a name, property values and child records.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Node {
    pub name: String,
    pub props: Vec<Prop>,
    pub children: Vec<Node>,
}

impl Node {
    /// The first child of that name.
    pub fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.name == name)
    }

    /// Every child of that name.
    pub fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> + 'a {
        self.children.iter().filter(move |c| c.name == name)
    }

    /// Property `i`.
    pub fn prop(&self, i: usize) -> Option<&Prop> {
        self.props.get(i)
    }
}

/// A whole file: its version (e.g. 7400) and top-level records.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Document {
    pub version: u32,
    pub binary: bool,
    pub roots: Vec<Node>,
}

impl Document {
    /// The first top-level record of that name.
    pub fn root(&self, name: &str) -> Option<&Node> {
        self.roots.iter().find(|c| c.name == name)
    }
}

fn bad(m: impl Into<String>) -> Error {
    Error::invalid(format!("FBX: {}", m.into()))
}

/// Top-level records of an ASCII FBX, one of which comes first after the comments.
const ASCII_SECTIONS: [&str; 11] = [
    "FBXHeaderExtension",
    "FileId",
    "CreationTime",
    "Creator",
    "GlobalSettings",
    "Documents",
    "References",
    "Definitions",
    "Objects",
    "Connections",
    "Takes",
];

/// Is this an FBX file? Binary by its magic; ASCII by its content: the first line that
/// is not blank or a `;` comment (writers put their own comments first, not always
/// `; FBX …`) opens one of the format's top-level sections (`FBXHeaderExtension:`,
/// `Objects:`, …).
pub fn is_fbx(data: &[u8]) -> bool {
    if data.starts_with(&BINARY_MAGIC[..20]) {
        return true;
    }
    let head = &data[..data.len().min(4096)];
    let text = String::from_utf8_lossy(head);
    let t = text.trim_start_matches('\u{feff}');
    for line in t.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        return line
            .split_once(':')
            .is_some_and(|(key, _)| ASCII_SECTIONS.contains(&key.trim()));
    }
    false
}

/// Read a binary or ASCII FBX.
pub fn parse(data: &[u8], limits: &Limits) -> Result<Document> {
    if data.starts_with(&BINARY_MAGIC[..20]) {
        parse_binary(data, limits)
    } else {
        parse_ascii(data, limits)
    }
}

struct Budget {
    limits: Limits,
    records: usize,
    decoded: usize,
}

impl Budget {
    /// A record: counted, and its node's memory charged to the decoded budget.
    fn record(&mut self) -> Result<()> {
        self.records += 1;
        if self.records > self.limits.max_records {
            return Err(Error::too_large(format!(
                "FBX: more than {} records",
                self.limits.max_records
            )));
        }
        self.bytes(std::mem::size_of::<Node>())
    }

    /// `n` property values: each takes a [`Prop`] in memory, 16 times the 2 bytes a
    /// binary boolean takes in the file, so they count against the decoded budget.
    fn props(&mut self, n: usize) -> Result<()> {
        self.bytes(n.saturating_mul(std::mem::size_of::<Prop>()))
    }

    /// What is left of the decoded budget.
    fn room(&self) -> usize {
        self.limits.max_decoded.saturating_sub(self.decoded)
    }

    fn bytes(&mut self, n: usize) -> Result<()> {
        self.decoded = self.decoded.saturating_add(n);
        if self.decoded > self.limits.max_decoded {
            return Err(Error::too_large(format!(
                "FBX: more than {} MiB of decoded data",
                self.limits.max_decoded >> 20
            )));
        }
        Ok(())
    }

    fn array(&mut self, count: usize, elem: usize) -> Result<usize> {
        if count > self.limits.max_array {
            return Err(Error::too_large(format!(
                "FBX: an array of {count} elements (at most {})",
                self.limits.max_array
            )));
        }
        let n = count
            .checked_mul(elem)
            .ok_or_else(|| Error::too_large("FBX: array size overflows"))?;
        self.bytes(n)?;
        Ok(n)
    }
}

// --- Binary -----------------------------------------------------------------------------

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .at
            .checked_add(n)
            .filter(|&e| e <= self.data.len())
            .ok_or_else(|| bad(format!("truncated at byte {}", self.at)))?;
        let s = &self.data[self.at..end];
        self.at = end;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u32(&mut self) -> Result<u32> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn u64(&mut self) -> Result<u64> {
        let b = self.take(8)?;
        Ok(u64::from_le_bytes(b.try_into().expect("8 bytes")))
    }
}

fn parse_binary(data: &[u8], limits: &Limits) -> Result<Document> {
    if data.len() < 27 || &data[..23] != BINARY_MAGIC {
        return Err(bad("not a binary FBX (bad header)"));
    }
    let version = u32::from_le_bytes([data[23], data[24], data[25], data[26]]);
    if !(7000..8000).contains(&version) {
        return Err(Error::unsupported(format!(
            "FBX version {version}: only FBX 7.x (2011 and later) is read; re-export as FBX 2014 or later"
        )));
    }
    let wide = version >= 7500;
    let mut r = Reader { data, at: 27 };
    let mut budget = Budget {
        limits: *limits,
        records: 0,
        decoded: 0,
    };
    let mut roots = Vec::new();
    loop {
        // Files end with a null record and a footer; some writers leave the record out.
        let head = if wide { 25 } else { 13 };
        if r.at + head > data.len() {
            break;
        }
        match read_record(&mut r, wide, 0, &mut budget)? {
            Some(n) => roots.push(n),
            None => break,
        }
    }
    Ok(Document {
        version,
        binary: true,
        roots,
    })
}

/// One record and its children; `None` for the null record that ends a list.
fn read_record(
    r: &mut Reader<'_>,
    wide: bool,
    depth: usize,
    b: &mut Budget,
) -> Result<Option<Node>> {
    let start = r.at;
    let (end, nprops, plen) = if wide {
        (r.u64()?, r.u64()?, r.u64()?)
    } else {
        (
            u64::from(r.u32()?),
            u64::from(r.u32()?),
            u64::from(r.u32()?),
        )
    };
    let name_len = r.u8()?;
    if end == 0 && nprops == 0 && plen == 0 && name_len == 0 {
        return Ok(None);
    }
    b.record()?;
    if depth >= b.limits.max_depth {
        return Err(Error::too_large(format!(
            "FBX: records nested more than {} deep",
            b.limits.max_depth
        )));
    }
    let end = usize::try_from(end)
        .ok()
        .filter(|&e| e > start && e <= r.data.len())
        .ok_or_else(|| {
            bad(format!(
                "record at byte {start}: end offset {end} out of range"
            ))
        })?;
    let name = String::from_utf8_lossy(r.take(usize::from(name_len))?).into_owned();
    let props_start = r.at;
    let props_end = usize::try_from(plen)
        .ok()
        .and_then(|p| props_start.checked_add(p))
        .filter(|&e| e <= end)
        .ok_or_else(|| bad(format!("{name}: property list past the record's end")))?;
    // Each property takes at least 2 bytes: a count beyond that is a lie.
    if nprops > (props_end - props_start) as u64 / 2 + 1 {
        return Err(bad(format!("{name}: {nprops} properties in {plen} bytes")));
    }
    b.props(usize::try_from(nprops).unwrap_or(usize::MAX))?;
    let mut props = Vec::new();
    {
        let mut pr = Reader {
            data: &r.data[..props_end],
            at: props_start,
        };
        for _ in 0..nprops {
            props.push(read_prop(&mut pr, b).map_err(|e| match e {
                Error::Invalid(m) => bad(format!("{name}: {m}")),
                e => e,
            })?);
        }
    }
    r.at = props_end;
    let mut children = Vec::new();
    let null = if wide { 25 } else { 13 };
    while r.at < end {
        // A list ends with a null record, which may also be the only thing after the
        // properties of a record with none.
        if end - r.at == null && r.data[r.at..end].iter().all(|&x| x == 0) {
            r.at = end;
            break;
        }
        let mut sub = Reader {
            data: &r.data[..end],
            at: r.at,
        };
        match read_record(&mut sub, wide, depth + 1, b)? {
            Some(c) => children.push(c),
            None => {
                r.at = sub.at;
                break;
            }
        }
        r.at = sub.at;
    }
    r.at = end;
    Ok(Some(Node {
        name,
        props,
        children,
    }))
}

fn read_prop(r: &mut Reader<'_>, b: &mut Budget) -> Result<Prop> {
    let code = r.u8()?;
    Ok(match code {
        b'Y' => {
            let s = r.take(2)?;
            Prop::I16(i16::from_le_bytes([s[0], s[1]]))
        }
        b'C' => Prop::Bool(r.u8()? != 0),
        b'I' => Prop::I32(r.u32()? as i32),
        b'F' => Prop::F32(f32::from_bits(r.u32()?)),
        b'D' => Prop::F64(f64::from_bits(r.u64()?)),
        b'L' => Prop::I64(r.u64()? as i64),
        b'S' | b'R' => {
            let n = r.u32()? as usize;
            let s = r.take(n)?;
            b.bytes(n)?;
            if code == b'S' {
                Prop::Str(String::from_utf8_lossy(s).into_owned())
            } else {
                Prop::Raw(s.to_vec())
            }
        }
        b'f' | b'd' | b'l' | b'i' | b'b' => {
            let count = r.u32()? as usize;
            let encoding = r.u32()?;
            let stored = r.u32()? as usize;
            let elem = match code {
                b'b' => 1,
                b'f' | b'i' => 4,
                _ => 8,
            };
            let size = b.array(count, elem)?;
            let body = r.take(stored)?;
            let bytes: std::borrow::Cow<'_, [u8]> = match encoding {
                0 => {
                    if stored != size {
                        return Err(bad(format!(
                            "an array of {count} × {elem} bytes stored in {stored}"
                        )));
                    }
                    body.into()
                }
                1 => inflate(body, size)?.into(),
                e => return Err(bad(format!("array encoding {e}"))),
            };
            let chunks = bytes.chunks_exact(elem);
            match code {
                b'b' => Prop::BoolArray(bytes.iter().map(|&x| x != 0).collect()),
                b'i' => Prop::I32Array(
                    chunks
                        .map(|c| i32::from_le_bytes(c.try_into().expect("4")))
                        .collect(),
                ),
                b'f' => Prop::F32Array(
                    chunks
                        .map(|c| f32::from_le_bytes(c.try_into().expect("4")))
                        .collect(),
                ),
                b'l' => Prop::I64Array(
                    chunks
                        .map(|c| i64::from_le_bytes(c.try_into().expect("8")))
                        .collect(),
                ),
                _ => Prop::F64Array(
                    chunks
                        .map(|c| f64::from_le_bytes(c.try_into().expect("8")))
                        .collect(),
                ),
            }
        }
        c => return Err(bad(format!("unknown property type {:?}", char::from(c)))),
    })
}

/// zlib data that must inflate to exactly `size` bytes: inflating stops there, so a
/// small file cannot make us allocate more than it declared (and was budgeted).
fn inflate(body: &[u8], size: usize) -> Result<Vec<u8>> {
    // One byte more than declared, to tell "exactly" from "more".
    let out = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(body, size.saturating_add(1))
        .map_err(|e| match e.status {
            miniz_oxide::inflate::TINFLStatus::HasMoreOutput => bad(format!(
                "a compressed array inflates past its declared {size} bytes"
            )),
            s => bad(format!("a compressed array does not inflate ({s:?})")),
        })?;
    if out.len() != size {
        return Err(bad(format!(
            "a compressed array inflates to {} bytes, {size} declared",
            out.len()
        )));
    }
    Ok(out)
}

// --- ASCII ------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    /// `Name:`
    Key(String),
    Str(String),
    /// A number or a bare word (`T`, `Y`, `*` arrays).
    Word(String),
    Comma,
    Open,
    Close,
}

struct Lexer<'a> {
    s: &'a [u8],
    at: usize,
}

impl Lexer<'_> {
    /// The next token; one longer than `room` bytes (what is left of the decoded
    /// budget) is refused before it is copied.
    fn next(&mut self, room: usize) -> Result<Option<Tok>> {
        let too_long = |n: usize| {
            Error::too_large(format!(
                "FBX: an ASCII token of {n} bytes, more than the decoded data left"
            ))
        };
        let s = self.s;
        loop {
            while self.at < s.len() && s[self.at].is_ascii_whitespace() {
                self.at += 1;
            }
            if self.at < s.len() && s[self.at] == b';' {
                while self.at < s.len() && s[self.at] != b'\n' {
                    self.at += 1;
                }
                continue;
            }
            break;
        }
        let Some(&c) = s.get(self.at) else {
            return Ok(None);
        };
        self.at += 1;
        Ok(Some(match c {
            b'{' => Tok::Open,
            b'}' => Tok::Close,
            b',' => Tok::Comma,
            b'"' => {
                let start = self.at;
                while self.at < s.len() && s[self.at] != b'"' {
                    self.at += 1;
                }
                if self.at >= s.len() {
                    return Err(bad("ASCII: unterminated string"));
                }
                if self.at - start > room {
                    return Err(too_long(self.at - start));
                }
                let raw = String::from_utf8_lossy(&s[start..self.at]).into_owned();
                self.at += 1;
                Tok::Str(unescape(&raw))
            }
            _ => {
                let start = self.at - 1;
                while self.at < s.len()
                    && !s[self.at].is_ascii_whitespace()
                    && !matches!(s[self.at], b',' | b'{' | b'}' | b'"' | b';' | b':')
                {
                    self.at += 1;
                }
                if self.at - start > room {
                    return Err(too_long(self.at - start));
                }
                let w = String::from_utf8_lossy(&s[start..self.at]).into_owned();
                if s.get(self.at) == Some(&b':') {
                    self.at += 1;
                    Tok::Key(w)
                } else {
                    Tok::Word(w)
                }
            }
        }))
    }
}

fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    s.replace("&quot;", "\"")
        .replace("&lf;", "\n")
        .replace("&cr;", "\r")
        .replace("&amp;", "&")
}

/// A lexer with one token of lookahead.
struct Tokens<'a> {
    lx: Lexer<'a>,
    peeked: Option<Option<Tok>>,
    b: Budget,
}

impl Tokens<'_> {
    fn peek(&mut self) -> Result<Option<&Tok>> {
        if self.peeked.is_none() {
            self.peeked = Some(self.lx.next(self.b.room())?);
        }
        Ok(self.peeked.as_ref().and_then(Option::as_ref))
    }
    fn next(&mut self) -> Result<Option<Tok>> {
        match self.peeked.take() {
            Some(t) => Ok(t),
            None => self.lx.next(self.b.room()),
        }
    }
}

fn parse_ascii(data: &[u8], limits: &Limits) -> Result<Document> {
    let text = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    // The version is in the first comment ("; FBX 7.4.0 project file") or in
    // FBXHeaderExtension/FBXVersion.
    let head = String::from_utf8_lossy(&text[..text.len().min(256)]).into_owned();
    let mut toks = Tokens {
        lx: Lexer { s: text, at: 0 },
        peeked: None,
        b: Budget {
            limits: *limits,
            records: 0,
            decoded: 0,
        },
    };
    let mut roots = Vec::new();
    while toks.peek()?.is_some() {
        roots.push(ascii_record(&mut toks, 0)?);
    }
    let version = roots
        .iter()
        .find(|n| n.name == "FBXHeaderExtension")
        .and_then(|h| h.child("FBXVersion"))
        .and_then(|v| v.prop(0))
        .and_then(Prop::as_i64)
        // Out of range: refused below, not wrapped.
        .map(|v| u32::try_from(v).unwrap_or(u32::MAX))
        .or_else(|| {
            let rest = head.trim_start().strip_prefix("; FBX ")?;
            let v: Vec<u32> = rest
                .split_whitespace()
                .next()?
                .split('.')
                .filter_map(|p| p.parse().ok())
                .collect();
            // `; FBX 4294967295.0.0` must not overflow: such a version is refused.
            let major = *v.first()?;
            let minor = v.get(1).copied().unwrap_or(0);
            Some(
                major
                    .checked_mul(1000)
                    .and_then(|m| m.checked_add(minor.checked_mul(100)?))
                    .unwrap_or(u32::MAX),
            )
        })
        .unwrap_or(7400);
    if !(7000..8000).contains(&version) {
        return Err(Error::unsupported(format!(
            "FBX version {version}: only FBX 7.x (2011 and later) is read"
        )));
    }
    Ok(Document {
        version,
        binary: false,
        roots,
    })
}

fn ascii_record(t: &mut Tokens<'_>, depth: usize) -> Result<Node> {
    let name = match t.next()? {
        Some(Tok::Key(k)) => k,
        other => {
            return Err(bad(format!(
                "ASCII: expected a record name, found {other:?}"
            )));
        }
    };
    t.b.record()?;
    t.b.bytes(name.len())?;
    if depth >= t.b.limits.max_depth {
        return Err(Error::too_large(format!(
            "FBX: records nested more than {} deep",
            t.b.limits.max_depth
        )));
    }
    let mut props = Vec::new();
    let mut children = Vec::new();
    // Values: `v, v, v` (any may be empty), then an optional `{ children }`. An array is
    // `*N { a: v,v,v }`.
    loop {
        match t.peek()? {
            Some(Tok::Str(_)) => {
                t.b.props(1)?;
                if let Some(Tok::Str(s)) = t.next()? {
                    t.b.bytes(s.len())?;
                    props.push(Prop::Str(s));
                }
            }
            Some(Tok::Word(w)) if w.starts_with('*') => {
                let count: usize = w[1..]
                    .parse()
                    .map_err(|_| bad(format!("ASCII: bad array length {w:?}")))?;
                t.b.props(1)?;
                t.b.array(count, 8)?;
                t.next()?;
                if t.next()? != Some(Tok::Open) {
                    return Err(bad("ASCII: '{' expected after an array length"));
                }
                let mut ints = Vec::new();
                let mut floats: Option<Vec<f64>> = None;
                match t.next()? {
                    Some(Tok::Key(k)) if k == "a" => {}
                    Some(Tok::Close) => {
                        props.push(Prop::I64Array(Vec::new()));
                        continue;
                    }
                    other => {
                        return Err(bad(format!("ASCII: array: expected 'a:', found {other:?}")));
                    }
                }
                loop {
                    match t.next()? {
                        Some(Tok::Word(w)) => {
                            if ints.len() + floats.as_ref().map_or(0, Vec::len) >= count {
                                return Err(bad(format!(
                                    "ASCII: more than {count} array elements"
                                )));
                            }
                            match (&mut floats, w.parse::<i64>()) {
                                (None, Ok(i)) => ints.push(i),
                                (f, _) => {
                                    let x: f64 = w
                                        .parse()
                                        .map_err(|_| bad(format!("ASCII: bad number {w:?}")))?;
                                    let v = f.get_or_insert_with(|| {
                                        ints.drain(..).map(|i| i as f64).collect()
                                    });
                                    v.push(x);
                                }
                            }
                        }
                        Some(Tok::Comma) => {}
                        Some(Tok::Close) => break,
                        other => return Err(bad(format!("ASCII: in an array: {other:?}"))),
                    }
                }
                props.push(match floats {
                    Some(f) => Prop::F64Array(f),
                    None => Prop::I64Array(ints),
                });
            }
            Some(Tok::Word(_)) => {
                t.b.props(1)?;
                if let Some(Tok::Word(w)) = t.next()? {
                    let v = ascii_value(&w);
                    if let Prop::Str(s) = &v {
                        t.b.bytes(s.len())?;
                    }
                    props.push(v);
                }
            }
            _ => {}
        }
        match t.peek()? {
            Some(Tok::Comma) => {
                t.next()?;
                continue;
            }
            Some(Tok::Open) => {
                t.next()?;
                loop {
                    match t.peek()? {
                        Some(Tok::Close) => {
                            t.next()?;
                            break;
                        }
                        Some(Tok::Key(_)) => children.push(ascii_record(t, depth + 1)?),
                        None => return Err(bad(format!("ASCII: {name}: '}}' missing"))),
                        Some(other) => {
                            return Err(bad(format!("ASCII: {name}: unexpected {other:?}")));
                        }
                    }
                }
                break;
            }
            _ => break,
        }
    }
    Ok(Node {
        name,
        props,
        children,
    })
}

fn ascii_value(w: &str) -> Prop {
    if let Ok(i) = w.parse::<i64>() {
        return Prop::I64(i);
    }
    if let Ok(f) = w.parse::<f64>() {
        return Prop::F64(f);
    }
    match w {
        "T" | "Y" => Prop::Bool(true),
        "F" | "N" => Prop::Bool(false),
        _ => Prop::Str(w.to_string()),
    }
}

// --- Writers (tests, fuzz seeds) ------------------------------------------------------------

/// Write `doc` as a binary FBX of version `version` (64-bit offsets from 7500), arrays
/// with more than `compress_over` elements zlib-compressed.
pub fn write_binary(doc: &Document, version: u32, compress_over: Option<usize>) -> Vec<u8> {
    let wide = version >= 7500;
    let mut out = Vec::new();
    out.extend_from_slice(BINARY_MAGIC);
    out.extend_from_slice(&version.to_le_bytes());
    for n in &doc.roots {
        write_record(&mut out, n, wide, compress_over);
    }
    out.extend(std::iter::repeat_n(0u8, if wide { 25 } else { 13 }));
    // The footer: 16 bytes of id, padding to 16, version, 120 zeros, a magic.
    out.extend_from_slice(&[
        0xfa, 0xbc, 0xab, 0x09, 0xd0, 0xc8, 0xd4, 0x66, 0xb1, 0x76, 0xfb, 0x83, 0x1c, 0xf7, 0x26,
        0x7e,
    ]);
    while !out.len().is_multiple_of(16) {
        out.push(0);
    }
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&[0; 120]);
    out.extend_from_slice(&[
        0xf8, 0x5a, 0x8c, 0x6a, 0xde, 0xf5, 0xd9, 0x7e, 0xec, 0xe9, 0x0c, 0xe3, 0x75, 0x8f, 0x29,
        0x0b,
    ]);
    out
}

fn put(out: &mut Vec<u8>, v: u64, wide: bool) {
    if wide {
        out.extend_from_slice(&v.to_le_bytes());
    } else {
        out.extend_from_slice(&(v as u32).to_le_bytes());
    }
}

fn patch(out: &mut [u8], at: usize, v: u64, wide: bool) {
    if wide {
        out[at..at + 8].copy_from_slice(&v.to_le_bytes());
    } else {
        out[at..at + 4].copy_from_slice(&(v as u32).to_le_bytes());
    }
}

fn write_record(out: &mut Vec<u8>, n: &Node, wide: bool, compress_over: Option<usize>) {
    let w = if wide { 8 } else { 4 };
    let start = out.len();
    put(out, 0, wide);
    put(out, n.props.len() as u64, wide);
    put(out, 0, wide);
    let name = &n.name.as_bytes()[..n.name.len().min(255)];
    out.push(name.len() as u8);
    out.extend_from_slice(name);
    let ps = out.len();
    for p in &n.props {
        write_prop(out, p, compress_over);
    }
    let plen = (out.len() - ps) as u64;
    patch(out, start + 2 * w, plen, wide);
    if !n.children.is_empty() {
        for c in &n.children {
            write_record(out, c, wide, compress_over);
        }
        out.extend(std::iter::repeat_n(0u8, 3 * w + 1));
    }
    let end = out.len() as u64;
    patch(out, start, end, wide);
}

fn write_prop(out: &mut Vec<u8>, p: &Prop, compress_over: Option<usize>) {
    let mut array = |code: u8, count: usize, bytes: Vec<u8>| {
        out.push(code);
        out.extend_from_slice(&(count as u32).to_le_bytes());
        if compress_over.is_some_and(|c| count > c) {
            let z = miniz_oxide::deflate::compress_to_vec_zlib(&bytes, 6);
            out.extend_from_slice(&1u32.to_le_bytes());
            out.extend_from_slice(&(z.len() as u32).to_le_bytes());
            out.extend_from_slice(&z);
        } else {
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(&bytes);
        }
    };
    match p {
        Prop::BoolArray(v) => array(b'b', v.len(), v.iter().map(|&b| u8::from(b)).collect()),
        Prop::I32Array(v) => array(
            b'i',
            v.len(),
            v.iter().flat_map(|x| x.to_le_bytes()).collect(),
        ),
        Prop::I64Array(v) => array(
            b'l',
            v.len(),
            v.iter().flat_map(|x| x.to_le_bytes()).collect(),
        ),
        Prop::F32Array(v) => array(
            b'f',
            v.len(),
            v.iter().flat_map(|x| x.to_le_bytes()).collect(),
        ),
        Prop::F64Array(v) => array(
            b'd',
            v.len(),
            v.iter().flat_map(|x| x.to_le_bytes()).collect(),
        ),
        Prop::Bool(b) => out.extend_from_slice(&[b'C', u8::from(*b)]),
        Prop::I16(v) => {
            out.push(b'Y');
            out.extend_from_slice(&v.to_le_bytes());
        }
        Prop::I32(v) => {
            out.push(b'I');
            out.extend_from_slice(&v.to_le_bytes());
        }
        Prop::I64(v) => {
            out.push(b'L');
            out.extend_from_slice(&v.to_le_bytes());
        }
        Prop::F32(v) => {
            out.push(b'F');
            out.extend_from_slice(&v.to_le_bytes());
        }
        Prop::F64(v) => {
            out.push(b'D');
            out.extend_from_slice(&v.to_le_bytes());
        }
        Prop::Str(s) => {
            out.push(b'S');
            out.extend_from_slice(&(s.len() as u32).to_le_bytes());
            out.extend_from_slice(s.as_bytes());
        }
        Prop::Raw(r) => {
            out.push(b'R');
            out.extend_from_slice(&(r.len() as u32).to_le_bytes());
            out.extend_from_slice(r);
        }
    }
}

/// Write `doc` as ASCII FBX, the way the FBX SDK lays it out (object names in
/// `Class::Name` order, raw data as base64).
pub fn write_ascii(doc: &Document) -> String {
    let mut s = format!(
        "; FBX {}.{}.0 project file\n; ----------------------------------------------------\n\n",
        doc.version / 1000,
        doc.version % 1000 / 100
    );
    for n in &doc.roots {
        ascii_write(&mut s, n, 0);
        s.push('\n');
    }
    s
}

fn ascii_write(s: &mut String, n: &Node, depth: usize) {
    use std::fmt::Write;
    let ind = "\t".repeat(depth);
    let _ = write!(s, "{ind}{}: ", n.name);
    let mut arrays = Vec::new();
    for (i, p) in n.props.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        let num = |x: f64| -> String {
            if x.fract() == 0.0 && x.abs() < 1e15 {
                format!("{x:.1}")
            } else {
                format!("{x:?}")
            }
        };
        match p {
            Prop::Bool(b) => s.push(if *b { 'T' } else { 'F' }),
            Prop::I16(v) => s.push_str(&v.to_string()),
            Prop::I32(v) => s.push_str(&v.to_string()),
            Prop::I64(v) => s.push_str(&v.to_string()),
            Prop::F32(v) => s.push_str(&num(f64::from(*v))),
            Prop::F64(v) => s.push_str(&num(*v)),
            Prop::Str(t) => {
                // Binary `Name\0\x01Class` is `Class::Name` in ASCII.
                let t = match t.split_once("\u{0}\u{1}") {
                    Some((name, class)) => format!("{class}::{name}"),
                    None => t.clone(),
                };
                let _ = write!(s, "\"{}\"", t.replace('"', "&quot;"));
            }
            Prop::Raw(r) => {
                let _ = write!(s, "\"{}\"", base64_encode(r));
            }
            a => {
                let len = a.array_len().unwrap_or(0);
                let _ = write!(s, "*{len}");
                arrays.push(a);
            }
        }
    }
    let has_body = !arrays.is_empty() || !n.children.is_empty();
    if has_body {
        s.push_str(" {\n");
        for a in arrays {
            let vals: Vec<String> = match a {
                Prop::F32Array(v) => v.iter().map(|x| format!("{:?}", f64::from(*x))).collect(),
                Prop::F64Array(v) => v.iter().map(|x| format!("{x:?}")).collect(),
                _ => a
                    .to_i64s()
                    .unwrap_or_default()
                    .iter()
                    .map(i64::to_string)
                    .collect(),
            };
            let _ = writeln!(s, "{ind}\ta: {}", vals.join(","));
        }
        for c in &n.children {
            ascii_write(s, c, depth + 1);
        }
        let _ = writeln!(s, "{ind}}}");
    } else {
        s.push('\n');
    }
}

fn base64_encode(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for k in 0..4 {
            if k <= c.len() {
                s.push(char::from(A[(n >> (18 - 6 * k)) as usize & 63]));
            } else {
                s.push('=');
            }
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Document {
        Document {
            version: 7400,
            binary: true,
            roots: vec![
                Node {
                    name: "Objects".into(),
                    props: vec![],
                    children: vec![Node {
                        name: "Geometry".into(),
                        props: vec![
                            Prop::I64(42),
                            Prop::Str("Cube\u{0}\u{1}Geometry".into()),
                            Prop::Str("Mesh".into()),
                        ],
                        children: vec![
                            Node {
                                name: "Vertices".into(),
                                props: vec![Prop::F64Array(
                                    (0..300).map(|i| i as f64 * 0.5).collect(),
                                )],
                                children: vec![],
                            },
                            Node {
                                name: "PolygonVertexIndex".into(),
                                props: vec![Prop::I32Array(vec![0, 1, -3])],
                                children: vec![],
                            },
                            Node {
                                name: "Content".into(),
                                props: vec![Prop::Raw(vec![1, 2, 3, 250])],
                                children: vec![],
                            },
                        ],
                    }],
                },
                Node {
                    name: "Connections".into(),
                    props: vec![],
                    children: vec![Node {
                        name: "C".into(),
                        props: vec![Prop::Str("OO".into()), Prop::I64(42), Prop::I64(0)],
                        children: vec![],
                    }],
                },
            ],
        }
    }

    #[test]
    fn binary_round_trips_with_32_and_64_bit_offsets_and_compression() {
        let d = sample();
        for (version, compress) in [
            (7400, None),
            (7400, Some(10)),
            (7500, None),
            (7700, Some(0)),
        ] {
            let bytes = write_binary(&d, version, compress);
            assert!(is_fbx(&bytes));
            let back = parse(&bytes, &Limits::default()).expect("parses");
            assert_eq!(back.version, version);
            assert_eq!(back.roots, d.roots, "{version} {compress:?}");
        }
    }

    #[test]
    fn ascii_reads_what_the_writer_writes() {
        let d = sample();
        let text = write_ascii(&d);
        assert!(is_fbx(text.as_bytes()));
        let back = parse(text.as_bytes(), &Limits::default()).expect("parses");
        let geo = &back.roots[0].children[0];
        assert_eq!(geo.props[1].as_str(), Some("Geometry::Cube"));
        let v = geo.child("Vertices").unwrap().props[0].to_f64s().unwrap();
        assert_eq!(v.len(), 300);
        assert_eq!(v[3], 1.5);
        assert_eq!(
            geo.child("PolygonVertexIndex").unwrap().props[0].to_i64s(),
            Some(vec![0, 1, -3])
        );
        let c = &back.roots[1].children[0];
        assert_eq!(c.props[1].as_i64(), Some(42));
    }

    #[test]
    fn ascii_records_with_empty_values_and_bare_words() {
        let t = b"; FBX 7.3.0 project file\nVideo: 1, \"Video::x\", \"Clip\" {\n\tContent: , \"aGVs\", \"bG8=\"\n\tShading: T\n\tCulling: \"CullingOff\"\n}\n";
        let d = parse(t, &Limits::default()).expect("parses");
        assert_eq!(d.version, 7300);
        let c = d.roots[0].child("Content").unwrap();
        assert_eq!(
            c.props,
            vec![Prop::Str("aGVs".into()), Prop::Str("bG8=".into())]
        );
        assert_eq!(
            d.roots[0].child("Shading").unwrap().props,
            vec![Prop::Bool(true)]
        );
    }

    #[test]
    fn hostile_lengths_are_refused_before_allocating() {
        let d = sample();
        let mut bytes = write_binary(&d, 7400, Some(0));
        // A compressed array whose declared count is huge.
        let at = bytes
            .windows(1)
            .position(|w| w[0] == b'd')
            .expect("an array");
        bytes[at + 1..at + 5].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse(&bytes, &Limits::default()).is_err());

        // A zlib bomb: 64 MiB of zeros in a few KB, declared as 8 doubles.
        let zeros = vec![0u8; 64 << 20];
        let z = miniz_oxide::deflate::compress_to_vec_zlib(&zeros, 9);
        assert!(z.len() < 200_000);
        let mut f = BINARY_MAGIC.to_vec();
        f.extend_from_slice(&7400u32.to_le_bytes());
        let mut rec = Vec::new();
        rec.push(b'd');
        rec.extend_from_slice(&8u32.to_le_bytes());
        rec.extend_from_slice(&1u32.to_le_bytes());
        rec.extend_from_slice(&(z.len() as u32).to_le_bytes());
        rec.extend_from_slice(&z);
        let start = f.len();
        let end = start + 13 + 1 + rec.len();
        f.extend_from_slice(&(end as u32).to_le_bytes());
        f.extend_from_slice(&1u32.to_le_bytes());
        f.extend_from_slice(&(rec.len() as u32).to_le_bytes());
        f.push(1);
        f.push(b'V');
        f.extend_from_slice(&rec);
        f.extend_from_slice(&[0; 13]);
        let e = parse(&f, &Limits::default()).unwrap_err().to_string();
        assert!(e.contains("past its declared"), "{e}");

        // Deep nesting.
        let mut n = Node::default();
        for _ in 0..100 {
            n = Node {
                name: "N".into(),
                props: vec![],
                children: vec![n],
            };
        }
        let deep = Document {
            version: 7400,
            binary: true,
            roots: vec![n],
        };
        assert!(parse(&write_binary(&deep, 7400, None), &Limits::default()).is_err());
        assert!(parse(write_ascii(&deep).as_bytes(), &Limits::default()).is_err());

        // Too many records.
        let many = Document {
            version: 7400,
            binary: true,
            roots: vec![Node::default(); 100],
        };
        let small = Limits {
            max_records: 50,
            ..Limits::default()
        };
        assert!(parse(&write_binary(&many, 7400, None), &small).is_err());
        // Old versions are refused with a message.
        let mut old = write_binary(&d, 7400, None);
        old[23..27].copy_from_slice(&6100u32.to_le_bytes());
        assert!(
            parse(&old, &Limits::default())
                .unwrap_err()
                .to_string()
                .contains("7.x")
        );
    }

    #[test]
    fn truncation_anywhere_is_an_error_not_a_panic() {
        let bytes = write_binary(&sample(), 7500, Some(10));
        for n in 0..bytes.len() {
            let _ = parse(&bytes[..n], &Limits::default());
        }
        let text = write_ascii(&sample());
        for n in 0..text.len() {
            let _ = parse(&text.as_bytes()[..n], &Limits::default());
        }
    }

    #[test]
    fn scalar_properties_count_against_the_decoded_budget() {
        // Review: a record of 1 M booleans (2 bytes each in the file) took 32 MB as
        // `Prop`s; their memory is now charged, in binary and ASCII files alike.
        let count = 1 << 20;
        let doc = Document {
            version: 7400,
            binary: true,
            roots: vec![Node {
                name: "X".into(),
                props: vec![Prop::Bool(true); count],
                children: vec![],
            }],
        };
        let bytes = write_binary(&doc, 7400, None);
        let mut ascii = String::from("; FBX 7.4.0 project file\nX: ");
        for _ in 0..count {
            ascii.push_str("1,");
        }
        ascii.push_str("1\n");
        let limits = Limits {
            max_decoded: 16 << 20,
            ..Limits::default()
        };
        for data in [&bytes[..], ascii.as_bytes()] {
            let e = parse(data, &limits).unwrap_err().to_string();
            assert!(e.contains("decoded data"), "{e}");
            // The default budget (768 MiB) takes it.
            parse(data, &Limits::default()).expect("parses");
        }
    }

    #[test]
    fn an_ascii_version_that_overflows_is_refused() {
        for head in [
            "; FBX 4294967295.0.0 project file\n",
            "; FBX 7.4294967295.0 project file\n",
            "FBXHeaderExtension: { FBXVersion: 99999999999 }\n",
        ] {
            let e = parse(head.as_bytes(), &Limits::default())
                .unwrap_err()
                .to_string();
            assert!(e.contains("7.x"), "{head}: {e}");
        }
    }

    #[test]
    fn ascii_names_and_words_count_against_the_decoded_budget() {
        // Review: a record name or an unquoted value of a megabyte was copied, and kept,
        // whatever the budget.
        let limits = Limits {
            max_decoded: 4 << 10,
            ..Limits::default()
        };
        let long = "a".repeat(1 << 20);
        for text in [
            format!("Objects: {long}\n"),
            format!("{long}: 1\n"),
            format!("Objects: \"{long}\"\n"),
        ] {
            let e = parse(text.as_bytes(), &limits).unwrap_err().to_string();
            assert!(e.contains("decoded data"), "{e}");
        }
        // Many short ones add up.
        let words = "Objects: ".to_string() + &vec!["abcdefgh"; 2048].join(", ") + "\n";
        let e = parse(words.as_bytes(), &limits).unwrap_err().to_string();
        assert!(e.contains("decoded data"), "{e}");
        assert!(parse(b"Objects: abc, \"def\"\n", &limits).is_ok());
    }

    #[test]
    fn ascii_files_are_told_by_their_content() {
        let body = write_ascii(&sample());
        // Another writer's comment first, a blank line, CRLF and a BOM.
        for text in [
            format!("; Exported by Foo\n\n{body}"),
            format!("\u{feff}{}", body.replace('\n', "\r\n")),
            "Objects:  {\n}\n".to_string(),
        ] {
            assert!(is_fbx(text.as_bytes()), "{text:.60}");
        }
        for text in [
            "; just a comment\n",
            "solid cube\n",
            "{\"asset\": 1}",
            "Foo: 1\n",
        ] {
            assert!(!is_fbx(text.as_bytes()), "{text}");
        }
    }
}

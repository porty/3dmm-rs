//! Finding and loading a General MIDI SoundFont for the MIDI music.
//!
//! 3DMM played its MIDI through the Windows synthesizer (General MIDI), so any GM
//! SoundFont sounds about right. None is bundled (see `docs/audio.md` for licensing
//! and `scripts/get-soundfont.sh` for an opt-in download). Looked for, in order: an
//! explicit path (`--soundfont`, a setting), `$MM_SOUNDFONT`, then the usual
//! install locations of Linux distributions, Homebrew, macOS and Windows.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::mids::MidiEvent;

pub use rustysynth::SoundFont;

/// Where SoundFonts are usually installed.
pub fn search_dirs() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = [
        "/usr/share/soundfonts",
        "/usr/share/sounds/sf2",
        "/usr/share/sounds/sf3",
        "/usr/share/sounds/soundfonts",
        "/usr/local/share/soundfonts",
        "/usr/share/fluidsynth",
        "/usr/share/timidity",
        "/opt/homebrew/share/soundfonts",
        "/opt/homebrew/share/fluid-synth",
        "/usr/local/share/fluid-synth",
        "/Library/Audio/Sounds/Banks",
        "C:\\soundfonts",
        "C:\\SoundFonts",
    ]
    .iter()
    .map(PathBuf::from)
    .collect();
    if let Some(h) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        let h = PathBuf::from(h);
        v.push(h.join(".local/share/soundfonts"));
        v.push(h.join(".local/share/3dmm-rs"));
        v.push(h.join(".soundfonts"));
        v.push(h.join("Library/Audio/Sounds/Banks"));
        v.push(h.join("soundfonts"));
    }
    if let Some(d) = std::env::var_os("APPDATA") {
        v.push(PathBuf::from(d).join("3dmm-rs"));
    }
    // Next to the executable (portable installs, the release zips' `soundfonts` folder).
    // In a macOS app bundle (`X.app/Contents/MacOS`), its `Resources` and the folder
    // holding the bundle.
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    {
        let contents = dir.parent().filter(|c| {
            dir.file_name().is_some_and(|n| n == "MacOS")
                && c.file_name().is_some_and(|n| n == "Contents")
        });
        if let Some(c) = contents {
            v.push(c.join("Resources").join("soundfonts"));
            if let Some(outside) = c.parent().and_then(Path::parent) {
                v.push(outside.join("soundfonts"));
            }
        }
        v.push(dir.join("soundfonts"));
        // On macOS the release zip keeps the SoundFont inside the apps that play music;
        // the command-line tools next to them look there.
        if cfg!(target_os = "macos") {
            v.extend(bundle_soundfont_dirs(&dir));
        }
        v.push(dir);
    }
    v
}

/// `X.app/Contents/Resources/soundfonts` of every app bundle in `dir`, sorted.
fn bundle_soundfont_dirs(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("app")))
                .map(|p| p.join("Contents").join("Resources").join("soundfonts"))
                .filter(|p| p.is_dir())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// Rank SoundFont file names: General MIDI sets first.
fn rank(name: &str) -> u32 {
    let n = name.to_ascii_lowercase();
    if n.contains("fluidr3_gm") || n.contains("fluidr3-gm") {
        0
    } else if n.contains("generaluser") {
        1
    } else if n.contains("default") {
        2
    } else if n.contains("gm") {
        3
    } else {
        4
    }
}

/// Pick the best SoundFont among `files` (SF2 first: SF3 is compressed and needs a
/// synthesizer that decodes Vorbis, which FluidSynth does and the built-in one does not).
pub fn pick<'a>(files: impl IntoIterator<Item = &'a Path>, sf3: bool) -> Option<PathBuf> {
    files
        .into_iter()
        .filter(|p| {
            p.extension().is_some_and(|e| {
                e.eq_ignore_ascii_case("sf2") || (sf3 && e.eq_ignore_ascii_case("sf3"))
            })
        })
        .min_by_key(|p| {
            let sf3 = p.extension().is_some_and(|e| e.eq_ignore_ascii_case("sf3"));
            (
                sf3,
                rank(&p.file_name().unwrap_or_default().to_string_lossy()),
                p.to_path_buf(),
            )
        })
        .map(Path::to_path_buf)
}

/// A General MIDI SoundFont: `explicit`, `$MM_SOUNDFONT`, or the best one in
/// [`search_dirs`]. `sf3` allows compressed SoundFonts.
pub fn find(explicit: Option<&Path>, sf3: bool) -> Result<PathBuf, String> {
    if let Some(p) = explicit
        .map(Path::to_path_buf)
        .or_else(|| std::env::var_os("MM_SOUNDFONT").map(PathBuf::from))
    {
        return if p.is_file() {
            Ok(p)
        } else {
            Err(format!("SoundFont {}: no such file", p.display()))
        };
    }
    let mut found = Vec::new();
    for d in search_dirs() {
        if let Ok(rd) = std::fs::read_dir(&d) {
            found.extend(rd.flatten().map(|e| e.path()).filter(|p| p.is_file()));
        }
    }
    pick(found.iter().map(PathBuf::as_path), sf3).ok_or_else(|| {
        "no General MIDI SoundFont (.sf2) found: put one in a \"soundfonts\" folder next to \
         the programs (the get-soundfont script there downloads GeneralUser GS), set \
         MM_SOUNDFONT or pass a path, or install one (e.g. FluidR3_GM) in \
         /usr/share/soundfonts"
            .to_string()
    })
}

/// Largest SoundFont loaded (the big GM sets are about 150 MB).
pub const MAX_BYTES: u64 = 1 << 30;

/// Most records in a `pdta` table. Bag, generator and modulator records are addressed
/// by 16-bit indices, so more are useless; the big GM sets have under 30 000 of any.
const MAX_RECORDS: usize = 65536;

/// Most memory `rustysynth` may allocate for the `pdta` tables it reads (the sample data
/// comes on top, as many bytes as the file has). Each record becomes larger objects: a
/// 4-byte bag record becomes a zone and a region of about 200 bytes, even without
/// generators. [`MAX_RECORDS`] of every table would be about 106 MB, so they cannot all
/// be that large; GeneralUser GS needs about 3.5 MB.
const MAX_PDTA_ALLOC: usize = 64 << 20;

/// Bytes `rustysynth` allocates per record of each `pdta` table (generous: its structs,
/// names, and `Vec` growth by doubling).
fn alloc_per_record(id: &[u8; 4]) -> usize {
    match id {
        b"phdr" => 320,
        b"pbag" => 400,
        b"pgen" | b"igen" => 32,
        b"inst" => 240,
        b"ibag" => 400,
        b"shdr" => 200,
        _ => 0, // modulators are skipped
    }
}

/// A cursor over the file, as `rustysynth` reads it.
struct Walk<'a> {
    b: &'a [u8],
    pos: usize,
}

impl Walk<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], String> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|&e| e <= self.b.len())
            .ok_or("a chunk runs past the end of the file")?;
        let s = &self.b[self.pos..end];
        self.pos = end;
        Ok(s)
    }

    fn id(&mut self) -> Result<[u8; 4], String> {
        let s = self.take(4)?;
        Ok([s[0], s[1], s[2], s[3]])
    }

    fn u32(&mut self) -> Result<usize, String> {
        let s = self.take(4)?;
        usize::try_from(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
            .map_err(|_| "chunk size".to_string())
    }

    /// A `LIST` of type `kind`: calls `sub(walk, id, size)` for each sub-chunk until the
    /// list's length is read (sub-chunks are not padded).
    fn list(
        &mut self,
        kind: &[u8; 4],
        mut sub: impl FnMut(&mut Self, [u8; 4], usize) -> Result<(), String>,
    ) -> Result<(), String> {
        if &self.id()? != b"LIST" {
            return Err("missing LIST chunk".into());
        }
        let end = self.u32()?;
        let start = self.pos;
        if &self.id()? != kind {
            return Err(format!("expected a {} list", String::from_utf8_lossy(kind)));
        }
        while self.pos - start < end {
            let id = self.id()?;
            let size = self.u32()?;
            sub(self, id, size)?;
        }
        Ok(())
    }
}

/// The little-endian `u16` at `off` of every `rec`-byte record of `table`.
fn u16_column(table: &[u8], rec: usize, off: usize) -> Vec<u16> {
    table
        .chunks_exact(rec)
        .map(|r| u16::from_le_bytes([r[off], r[off + 1]]))
        .collect()
}

/// Indices into a table of `len` entries: non-decreasing (as the SF2 specification
/// requires) and in range.
fn check_index(name: &str, idx: &[u16], len: usize) -> Result<(), String> {
    if idx.windows(2).any(|w| w[1] < w[0]) || idx.last().is_some_and(|&l| usize::from(l) > len) {
        return Err(format!("bad {name} indices"));
    }
    Ok(())
}

/// Check that `bytes` is a SoundFont `rustysynth` can read within a bounded amount of
/// memory: it allocates every chunk at its declared size before reading it (a failed
/// allocation aborts the process, which `catch_unwind` cannot catch), turns every bag
/// record into a zone and a region (about 200 bytes from 4, generators or not), and
/// copies generators per zone from the bag indices (quadratic if they go backwards).
/// This walks the file exactly as `rustysynth` reads it, checking every length against
/// what is left, the size of every table ([`MAX_RECORDS`], one of each) and what they
/// would cost together ([`MAX_PDTA_ALLOC`]), and the preset/instrument/bag indices.
/// What the parsed font then plays is checked by [`check_regions`] and [`check_playable`].
pub fn validate(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() as u64 > MAX_BYTES {
        return Err("larger than 1 GB".into());
    }
    let mut w = Walk { b: bytes, pos: 0 };
    if &w.id()? != b"RIFF" {
        return Err("not a RIFF file".into());
    }
    w.u32()?;
    if &w.id()? != b"sfbk" {
        return Err("not a SoundFont (sfbk)".into());
    }
    w.list(b"INFO", |w, id, size| match &id {
        // Read as two 16-bit numbers whatever the size says.
        b"ifil" | b"iver" => w.take(4).map(drop),
        b"isng" | b"INAM" | b"irom" | b"ICRD" | b"IENG" | b"IPRD" | b"ICOP" | b"ICMT" | b"ISFT" => {
            w.take(size).map(drop)
        }
        _ => Err("unknown INFO chunk".into()),
    })?;
    w.list(b"sdta", |w, id, size| match &id {
        b"smpl" if size % 2 == 0 => w.take(size).map(drop),
        b"sm24" => w.take(size).map(drop),
        _ => Err("bad sample data".into()),
    })?;
    let mut tables: [Option<&[u8]>; 9] = [None; 9];
    // Record sizes (modulators: rustysynth skips them, any size).
    const PDTA: [(&[u8; 4], usize); 9] = [
        (b"phdr", 38),
        (b"pbag", 4),
        (b"pmod", 10),
        (b"pgen", 4),
        (b"inst", 22),
        (b"ibag", 4),
        (b"imod", 10),
        (b"igen", 4),
        (b"shdr", 46),
    ];
    let mut alloc = 0usize;
    w.list(b"pdta", |w, id, size| {
        let k = PDTA
            .iter()
            .position(|(n, _)| **n == id)
            .ok_or("unknown pdta chunk")?;
        let rec = PDTA[k].1;
        let name = String::from_utf8_lossy(&id).into_owned();
        let modulators = matches!(&id, b"pmod" | b"imod");
        if size.div_ceil(rec) > MAX_RECORDS || (!modulators && (size == 0 || size % rec != 0)) {
            return Err(format!("bad {name} chunk"));
        }
        if tables[k].is_some() {
            return Err(format!("two {name} chunks"));
        }
        alloc += size / rec * alloc_per_record(&id);
        if alloc > MAX_PDTA_ALLOC {
            return Err("its tables would take too much memory".into());
        }
        let start = w.pos;
        w.take(size)?;
        tables[k] = Some(&bytes[start..start + size]);
        Ok(())
    })?;
    let [phdr, pbag, _, pgen, inst, ibag, _, igen, _] = tables;
    let records = |t: Option<&[u8]>, rec: usize| t.map_or(0, |t| t.len() / rec);
    if let Some(t) = pbag {
        // Generators exclude the terminal record.
        check_index(
            "preset bag",
            &u16_column(t, 4, 0),
            records(pgen, 4).saturating_sub(1),
        )?;
    }
    if let Some(t) = ibag {
        let len = records(igen, 4).saturating_sub(1);
        check_index("instrument bag", &u16_column(t, 4, 0), len)?;
    }
    if let Some(t) = phdr {
        let len = records(pbag, 4).saturating_sub(1);
        check_index("preset", &u16_column(t, 38, 24), len)?;
    }
    if let Some(t) = inst {
        let len = records(ibag, 4).saturating_sub(1);
        check_index("instrument", &u16_column(t, 22, 20), len)?;
    }
    Ok(())
}

/// Parse a SoundFont from bytes. A malformed file is an error, never a panic or an abort
/// ([`validate`] before `rustysynth` reads it, [`check_regions`] after).
pub fn parse(bytes: &[u8]) -> Result<Arc<SoundFont>, String> {
    validate(bytes).map_err(|e| format!("not a usable SoundFont: {e}"))?;
    // A last resort where panics unwind (validated input is not known to panic here).
    let r = std::panic::catch_unwind(|| SoundFont::new(&mut std::io::Cursor::new(bytes)));
    let sf = match r {
        Ok(Ok(sf)) => sf,
        Ok(Err(e)) => return Err(format!("not a usable SoundFont: {e}")),
        Err(_) => return Err("not a usable SoundFont (malformed)".into()),
    };
    check_regions(&sf).map_err(|e| format!("not a usable SoundFont: {e}"))?;
    Ok(Arc::new(sf))
}

/// Sample rates a sample may have (Hz). The SF2 specification recommends 400 Hz to
/// 50 kHz; fonts at 96 and 192 kHz exist.
pub const SAMPLE_RATES: std::ops::RangeInclusive<i32> = 1..=384_000;

/// The (preset name, preset region, instrument region, sample header) of every region
/// a note can play, as `rustysynth`'s `note_on` pairs them.
fn playable_regions(
    sf: &SoundFont,
) -> impl Iterator<
    Item = (
        &str,
        &rustysynth::PresetRegion,
        &rustysynth::InstrumentRegion,
        &rustysynth::SampleHeader,
    ),
> {
    let instruments = sf.get_instruments();
    let samples = sf.get_sample_headers();
    sf.get_presets().iter().flat_map(move |p| {
        p.get_regions().iter().flat_map(move |pr| {
            // rustysynth checked both ids while loading.
            let ir = instruments
                .get(pr.get_instrument_id())
                .map_or(&[][..], |i| i.get_regions());
            ir.iter().filter_map(move |ir| {
                samples
                    .get(ir.get_sample_id())
                    .map(|s| (p.get_name(), pr, ir, s))
            })
        })
    })
}

/// Check what the parsed font plays, for every rate and MIDI: every sample a region
/// plays has a sample rate in [`SAMPLE_RATES`] (a negative one steps `rustysynth`'s
/// oscillator backwards out of its loop and past the sample data), and its start, end
/// and loop lie in the sample data. How far a note may step at a given output rate is
/// [`check_playable`]'s.
pub fn check_regions(sf: &SoundFont) -> Result<(), String> {
    let n = sf.get_wave_data().len() as i64;
    for (preset, _, ir, s) in playable_regions(sf) {
        let rate = s.get_sample_rate();
        if !SAMPLE_RATES.contains(&rate) {
            return Err(format!(
                "sample {:?} (preset {preset:?}) has a sample rate of {rate} Hz",
                s.get_name()
            ));
        }
        let [a, b, ls, le] = [
            ir.get_sample_start(),
            ir.get_sample_end(),
            ir.get_sample_start_loop(),
            ir.get_sample_end_loop(),
        ]
        .map(i64::from);
        // rustysynth's own check (`sanity_check`), which its oscillator relies on: it
        // reads sample `end` (the one after the last) and loops within [ls, le].
        if !(0 <= a && a < b && b < n && 0 <= ls && 0 <= le && le < n) {
            return Err(format!(
                "sample {:?} (preset {preset:?}) lies outside the sample data",
                s.get_name()
            ));
        }
    }
    Ok(())
}

/// How far MIDI can move the pitch of the notes it plays: what [`check_playable`]
/// needs to know of the music.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MidiReach {
    /// Lowest and highest key struck (`lo > hi`: none).
    pub key_lo: i32,
    pub key_hi: i32,
    /// Largest pitch change of a channel (pitch wheel × bend range, coarse and fine
    /// tuning), in semitones, either way.
    pub shift: f64,
}

impl MidiReach {
    /// What `events` can do, sent as the MIDI bus sends them (data bytes 7-bit, in any
    /// order or subset: a stream caught up after a seek replays only some of them),
    /// from a synthesizer in its initial state (bend range 2, no tuning).
    ///
    /// Data entry (controllers 6 and 38) sets the registered parameter selected by
    /// controllers 101 and 100 (`rustysynth`: 0 the bend range, 1 the fine tune, 2 the
    /// coarse tune). Conservatively, a data entry on a channel may hit any parameter
    /// made of a 101 value and a 100 value seen on that channel, whatever the order.
    pub fn of<'a>(events: impl IntoIterator<Item = &'a MidiEvent>) -> MidiReach {
        #[derive(Default, Clone, Copy)]
        struct Ch {
            /// 101 values seen: bit v. 100 values seen: bit v.
            msb: u128,
            lsb: u128,
            /// Data entry coarse values (lowest, highest) and the highest fine one.
            coarse: Option<(i32, i32)>,
            fine: Option<i32>,
        }
        let (mut key_lo, mut key_hi) = (i32::MAX, i32::MIN);
        let mut ch = [Ch::default(); 16];
        for e in events {
            if !e.is_channel() {
                continue;
            }
            let c = &mut ch[usize::from(e.status & 0x0F)];
            let (d1, d2) = (i32::from(e.data[0] & 0x7F), i32::from(e.data[1] & 0x7F));
            match (e.status & 0xF0, d1) {
                (0x90, _) if d2 > 0 => {
                    key_lo = key_lo.min(d1);
                    key_hi = key_hi.max(d1);
                }
                (0xB0, 101) => c.msb |= 1 << d2,
                (0xB0, 100) => c.lsb |= 1 << d2,
                (0xB0, 6) => {
                    c.coarse = Some(c.coarse.map_or((d2, d2), |(a, b)| (a.min(d2), b.max(d2))))
                }
                (0xB0, 38) => c.fine = Some(c.fine.map_or(d2, |f| f.max(d2))),
                _ => {}
            }
        }
        let shift = ch
            .iter()
            .map(|c| {
                // Parameter 0, 1 or 2: 101 = 0 and 100 = that.
                let selectable = |n: u32| c.msb & 1 != 0 && c.lsb & (1 << n) != 0;
                // rustysynth: bend range = coarse + fine / 100 semitones (from 2),
                // coarse tune = value - 64, fine tune within ±1.
                let mut bend = 2.0;
                if selectable(0) {
                    bend = f64::from(c.coarse.map_or(2, |(_, b)| b.max(2)))
                        + 0.01 * f64::from(c.fine.unwrap_or(0));
                }
                let entry = c.coarse.is_some() || c.fine.is_some();
                let fine = if selectable(1) && entry { 1.0 } else { 0.0 };
                let coarse = match c.coarse {
                    Some((a, b)) if selectable(2) => f64::from((a - 64).abs().max((b - 64).abs())),
                    _ => 0.0,
                };
                bend + fine + coarse
            })
            .fold(0.0, f64::max);
        MidiReach {
            key_lo,
            key_hi,
            shift,
        }
    }
}

/// What bounds a region's pitch: `rustysynth` must not read outside the sample data.
///
/// A looping voice steps `sample rate / rate × 2^(pitch change / 12)` samples per
/// output sample and wraps back by the loop's length once per sample: a step longer
/// than the loop walks the position out of the sample data, an index panic (or, on
/// wasm, an abort: such a note must not be played). The pitch change is
/// `scale tuning × (key + MIDI pitch change + LFO and envelope modulation − root key) +
/// tuning`. A voice without a loop stops at its end, but its step must not overflow the
/// 40.24 fixed-point position.
struct Pitching {
    /// Semitones per key.
    scale: f64,
    /// Semitones on top.
    tune: f64,
    root: f64,
    /// Furthest the LFOs and the modulation envelope move the pitch, either way.
    modulation: f64,
    /// Samples stepped per output sample at no pitch change, with 1 % for
    /// `rustysynth`'s `f32` arithmetic and rounding.
    step: f64,
    looping: bool,
    /// The longest step that stays in the samples.
    room: f64,
}

impl Pitching {
    /// Of a preset's region and its instrument's, playing the sample `s` at `rate` Hz.
    fn of(
        pr: &rustysynth::PresetRegion,
        ir: &rustysynth::InstrumentRegion,
        s: &rustysynth::SampleHeader,
        rate: u32,
    ) -> Pitching {
        let cents = |x: i32| 0.01 * f64::from(x);
        let looping = ir.get_sample_modes() != rustysynth::LoopMode::NoLoop
            && ir.get_sample_start_loop() < ir.get_sample_end_loop();
        Pitching {
            scale: cents(pr.get_scale_tuning() + ir.get_scale_tuning()),
            tune: f64::from(pr.get_coarse_tune() + ir.get_coarse_tune())
                + cents(pr.get_fine_tune() + ir.get_fine_tune()),
            root: f64::from(ir.get_root_key()),
            // LFOs swing within ±1, the modulation envelope within 0..1; the modulation
            // wheel adds up to 50 cents of vibrato.
            modulation: 0.5
                + cents(pr.get_vibrato_lfo_to_pitch() + ir.get_vibrato_lfo_to_pitch()).abs()
                + cents(pr.get_modulation_lfo_to_pitch() + ir.get_modulation_lfo_to_pitch()).abs()
                + cents(
                    pr.get_modulation_envelope_to_pitch() + ir.get_modulation_envelope_to_pitch(),
                )
                .abs(),
            step: f64::from(s.get_sample_rate()) / f64::from(rate.max(1)) * 1.01,
            looping,
            room: if looping {
                f64::from(ir.get_sample_end_loop() - ir.get_sample_start_loop())
            } else {
                f64::from(1 << 20)
            },
        }
    }

    /// The longest step of keys `lo..=hi` moved by up to `shift` semitones.
    fn longest_step(&self, lo: i32, hi: i32, shift: f64) -> f64 {
        let swing = shift + self.modulation;
        let change = |pitch: f64| self.scale * (pitch - self.root) + self.tune;
        let top = change(f64::from(hi) + swing).max(change(f64::from(lo) - swing));
        self.step * (top / 12.0).exp2()
    }

    /// The pitch changes of its channel (lowest, highest, in semitones) at which `key`
    /// steps no further than it may: all, none, or on one side of a limit.
    fn shifts(&self, key: i32) -> (f64, f64) {
        // scale × (key + shift − root) + |scale| × modulation + tune <= most
        let most = 12.0 * (self.room / self.step).log2();
        let left = most - self.tune - self.scale.abs() * self.modulation;
        let limit = left / self.scale + self.root - f64::from(key);
        if self.scale > 0.0 && limit.is_finite() {
            (f64::NEG_INFINITY, limit)
        } else if self.scale < 0.0 && limit.is_finite() {
            (limit, f64::INFINITY)
        } else if self.scale == 0.0 && left >= 0.0 {
            ANY_SHIFT
        } else {
            (f64::INFINITY, f64::NEG_INFINITY) // none (not numbers, too)
        }
    }
}

/// Every pitch change: [`Pitching::shifts`] of nothing.
const ANY_SHIFT: (f64, f64) = (f64::NEG_INFINITY, f64::INFINITY);

/// Check that no note `reach` can play makes `rustysynth` read outside the sample data
/// when rendering at `rate` Hz ([`Pitching`]), whatever preset it is struck on: at the
/// extremes of the pitch change over the keys of each region and of `reach`. Music that
/// fails as a whole can still be played with a [`NoteGuard`].
pub fn check_playable(sf: &SoundFont, rate: u32, reach: &MidiReach) -> Result<(), String> {
    for (preset, pr, ir, s) in playable_regions(sf) {
        let lo = pr
            .get_key_range_start()
            .max(ir.get_key_range_start())
            .max(reach.key_lo);
        let hi = pr
            .get_key_range_end()
            .min(ir.get_key_range_end())
            .min(reach.key_hi);
        let vel_lo = pr
            .get_velocity_range_start()
            .max(ir.get_velocity_range_start())
            .max(1);
        let vel_hi = pr
            .get_velocity_range_end()
            .min(ir.get_velocity_range_end())
            .min(127);
        if lo > hi || vel_lo > vel_hi {
            continue; // never struck
        }
        let p = Pitching::of(pr, ir, s, rate);
        let step = p.longest_step(lo, hi, reach.shift);
        // (NaN fails too.)
        if step.is_nan() || step > p.room {
            return Err(format!(
                "sample {:?} (preset {preset:?}) would step {step:.0} samples at a time, \
                 past its {}",
                s.get_name(),
                if p.looping {
                    format!("{:.0}-sample loop", p.room)
                } else {
                    "end".into()
                }
            ));
        }
    }
    Ok(())
}

/// What a [`NoteGuard`] says of a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Guarded {
    /// Send it.
    Send,
    /// A note that could not be played safely: leave it out.
    Drop,
    /// Send it after silencing its channel's notes at once (All Sound Off, controller
    /// 120): it moves the pitch further than one of them can go.
    Silence,
}

/// A channel of the synthesizer, as far as its notes' pitch and preset go: the same
/// arithmetic as `rustysynth`'s `Channel`.
#[derive(Debug, Clone, Copy)]
struct GuardedChannel {
    bank: i32,
    patch: i32,
    /// The selected registered parameter (-1: none), and whether data entries are its.
    rpn: i16,
    rpn_last: bool,
    /// Semitones << 7 | cents.
    bend_range: i16,
    coarse: i16,
    /// 8192 is none.
    fine: i16,
    /// The wheel, within -1..1.
    wheel: f64,
    /// Pitch changes every note that may be sounding can take.
    safe: (f64, f64),
}

impl GuardedChannel {
    const NEW: GuardedChannel = GuardedChannel {
        bank: 0,
        patch: 0,
        rpn: -1,
        rpn_last: false,
        bend_range: 2 << 7,
        coarse: 0,
        fine: 8192,
        wheel: 0.0,
        safe: ANY_SHIFT,
    };

    /// How far the channel moves the pitch of its notes, in semitones.
    fn shift(&self) -> f64 {
        let range = f64::from(self.bend_range >> 7) + 0.01 * f64::from(self.bend_range & 0x7F);
        f64::from(self.coarse) + f64::from(self.fine - 8192) / 8192.0 + range * self.wheel
    }

    /// Follow a controller, program or pitch wheel message.
    fn follow(&mut self, cmd: i32, d1: i32, d2: i32) {
        let coarse = |old: i16| (old & 0x7F) | (d2 << 7) as i16;
        let fine = |old: i16| ((i32::from(old) & 0xFF80) | d2) as i16;
        match (cmd, d1) {
            (0xB0, 0) => self.bank = d2,
            (0xB0, 101) => (self.rpn, self.rpn_last) = (coarse(self.rpn), true),
            (0xB0, 100) => (self.rpn, self.rpn_last) = (fine(self.rpn), true),
            (0xB0, 98 | 99) => self.rpn_last = false,
            (0xB0, 6) if self.rpn_last => match self.rpn {
                0 => self.bend_range = coarse(self.bend_range),
                1 => self.fine = coarse(self.fine),
                2 => self.coarse = (d2 - 64) as i16,
                _ => {}
            },
            (0xB0, 38) if self.rpn_last => match self.rpn {
                0 => self.bend_range = fine(self.bend_range),
                1 => self.fine = fine(self.fine),
                _ => {}
            },
            (0xB0, 121) => (self.rpn, self.wheel) = (-1, 0.0),
            (0xC0, _) => self.patch = d1,
            (0xE0, _) => self.wheel = f64::from((d1 | (d2 << 7)) - 8192) / 8192.0,
            _ => {}
        }
    }
}

/// Keeps what could make `rustysynth` read outside the sample data from it, for music
/// [`check_playable`] does not pass whole (some movies' songs select a bend range or a
/// tuning of 100 semitones and more): it follows the messages as the synthesizer does,
/// leaves out a note that steps too far at its channel's present pitch, and silences a
/// channel before a message moves the pitch further than a note struck on it can go.
/// So no voice ever renders with a step it can't take. Everything else is untouched.
/// Never allocates once made.
pub struct NoteGuard {
    font: Arc<SoundFont>,
    rate: u32,
    /// Preset index by bank << 16 | program, and the one played when none matches.
    presets: std::collections::HashMap<i32, usize>,
    default: usize,
    channels: [GuardedChannel; 16],
}

impl NoteGuard {
    pub fn new(font: &Arc<SoundFont>, rate: u32) -> NoteGuard {
        // As `Synthesizer::new` looks presets up.
        let mut presets = std::collections::HashMap::new();
        let (mut default, mut least) = (0, i32::MAX);
        for (i, p) in font.get_presets().iter().enumerate() {
            let id = (p.get_bank_number() << 16) | p.get_patch_number();
            presets.insert(id, i);
            if id < least {
                (default, least) = (i, id);
            }
        }
        NoteGuard {
            font: font.clone(),
            rate,
            presets,
            default,
            channels: [GuardedChannel::NEW; 16],
        }
    }

    /// The synthesizer was made anew or reset.
    pub fn reset(&mut self) {
        self.channels = [GuardedChannel::NEW; 16];
    }

    /// What to do with a message about to be sent (data bytes 7-bit), following it.
    pub fn check(&mut self, ch: i32, cmd: i32, d1: i32, d2: i32) -> Guarded {
        let Some(c) = usize::try_from(ch).ok().filter(|&c| c < 16) else {
            return Guarded::Drop;
        };
        if cmd == 0x90 && d2 > 0 {
            let can = self.shifts(c, d1, d2);
            let c = &mut self.channels[c];
            let at = c.shift();
            if !(can.0 <= at && at <= can.1) {
                return Guarded::Drop;
            }
            c.safe = (c.safe.0.max(can.0), c.safe.1.min(can.1));
            return Guarded::Send;
        }
        let c = &mut self.channels[c];
        c.follow(cmd, d1, d2);
        let at = c.shift();
        if c.safe.0 <= at && at <= c.safe.1 {
            Guarded::Send
        } else {
            c.safe = ANY_SHIFT;
            Guarded::Silence
        }
    }

    /// The pitch changes of channel `ch` every region the note strikes can take.
    fn shifts(&self, ch: usize, key: i32, vel: i32) -> (f64, f64) {
        // `rustysynth`'s choice: the preset, else General MIDI's (or the standard
        // drums), else the default one. The drum channel's banks start at 128.
        let c = &self.channels[ch];
        let bank = c.bank + if ch == 9 { 128 } else { 0 };
        let get = |id: i32| self.presets.get(&id).copied();
        let i = get((bank << 16) | c.patch)
            .or_else(|| get(if bank < 128 { c.patch } else { 128 << 16 }))
            .unwrap_or(self.default);
        let mut can = ANY_SHIFT;
        let Some(p) = self.font.get_presets().get(i) else {
            return can;
        };
        for pr in p.get_regions().iter().filter(|r| r.contains(key, vel)) {
            let Some(inst) = self.font.get_instruments().get(pr.get_instrument_id()) else {
                continue;
            };
            for ir in inst.get_regions().iter().filter(|r| r.contains(key, vel)) {
                if let Some(s) = self.font.get_sample_headers().get(ir.get_sample_id()) {
                    let (lo, hi) = Pitching::of(pr, ir, s, self.rate).shifts(key);
                    can = (can.0.max(lo), can.1.min(hi));
                }
            }
        }
        can
    }

    /// How many of the notes in `events`, played on from here, are left out, and how
    /// many there are.
    pub fn count<'a>(&mut self, events: impl IntoIterator<Item = &'a MidiEvent>) -> (usize, usize) {
        let (mut dropped, mut all) = (0, 0);
        for e in events.into_iter().filter(|e| e.is_channel()) {
            let (d1, d2) = (i32::from(e.data[0] & 0x7F), i32::from(e.data[1] & 0x7F));
            let cmd = i32::from(e.status & 0xF0);
            let r = self.check(i32::from(e.status & 0x0F), cmd, d1, d2);
            all += usize::from(cmd == 0x90 && d2 > 0);
            dropped += usize::from(r == Guarded::Drop);
        }
        (dropped, all)
    }
}

/// Load the SoundFont at `path`.
pub fn load(path: &Path) -> Result<Arc<SoundFont>, String> {
    use std::io::Read as _;
    let f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut bytes = Vec::new();
    f.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(format!("{}: larger than 1 GB", path.display()));
    }
    parse(&bytes).map_err(|e| format!("{}: {e}", path.display()))
}

/// A minimal valid SoundFont: one preset (bank 0, program 0, on every key) of one
/// looped 64-sample tone. For tests and fuzzing seeds; not for listening.
#[doc(hidden)]
pub fn test_font() -> Vec<u8> {
    fn chunk(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = id.to_vec();
        v.extend((body.len() as u32).to_le_bytes());
        v.extend(body);
        v
    }
    fn list(kind: &[u8; 4], subs: &[Vec<u8>]) -> Vec<u8> {
        let mut body = kind.to_vec();
        for s in subs {
            body.extend(s);
        }
        chunk(b"LIST", &body)
    }
    fn name(n: &str) -> Vec<u8> {
        let mut v = n.as_bytes().to_vec();
        v.resize(20, 0);
        v
    }
    let le16 = |v: &mut Vec<u8>, x: u16| v.extend(x.to_le_bytes());
    let le32 = |v: &mut Vec<u8>, x: u32| v.extend(x.to_le_bytes());
    let info = list(
        b"INFO",
        &[
            chunk(b"ifil", &[2, 0, 1, 0]),
            chunk(b"isng", b"EMU8000\0"),
            chunk(b"INAM", b"test\0\0"),
        ],
    );
    // A triangle wave, then the 46 zero samples the specification asks for.
    let mut smpl = Vec::new();
    for i in 0..64i32 {
        let v = (i32::abs(i % 32 - 16) - 8) * 2000;
        smpl.extend((v as i16).to_le_bytes());
    }
    smpl.extend([0u8; 92]);
    let sdta = list(b"sdta", &[chunk(b"smpl", &smpl)]);
    let mut phdr = Vec::new();
    for (n, bag) in [("tone", 0u16), ("EOP", 1)] {
        phdr.extend(name(n));
        le16(&mut phdr, 0); // program
        le16(&mut phdr, 0); // bank
        le16(&mut phdr, bag);
        phdr.extend([0; 12]);
    }
    let bag = |gens: [u16; 2]| {
        let mut v = Vec::new();
        for g in gens {
            le16(&mut v, g);
            le16(&mut v, 0);
        }
        v
    };
    let gen_list = |gens: &[(u16, u16)]| {
        let mut v = Vec::new();
        for &(op, amount) in gens {
            le16(&mut v, op);
            le16(&mut v, amount);
        }
        v
    };
    let mut inst = Vec::new();
    for (n, bag) in [("tone", 0u16), ("EOI", 1)] {
        inst.extend(name(n));
        le16(&mut inst, bag);
    }
    let mut shdr = Vec::new();
    for (n, end) in [("tone", 64u32), ("EOS", 0)] {
        shdr.extend(name(n));
        let (start, ls, le) = if end > 0 { (0, 8, 56) } else { (0, 0, 0) };
        for x in [start, end, ls, le, if end > 0 { 22050 } else { 0 }] {
            le32(&mut shdr, x);
        }
        shdr.extend([60, 0]); // original key, correction
        le16(&mut shdr, 0); // link
        le16(&mut shdr, u16::from(end > 0)); // mono
    }
    let pdta = list(
        b"pdta",
        &[
            chunk(b"phdr", &phdr),
            chunk(b"pbag", &bag([0, 1])),
            chunk(b"pmod", &[0; 10]),
            // instrument 0, terminal
            chunk(b"pgen", &gen_list(&[(41, 0), (0, 0)])),
            chunk(b"inst", &inst),
            chunk(b"ibag", &bag([0, 2])),
            chunk(b"imod", &[0; 10]),
            // loop continuously, sample 0, terminal
            chunk(b"igen", &gen_list(&[(54, 1), (53, 0), (0, 0)])),
            chunk(b"shdr", &shdr),
        ],
    );
    let mut body = b"sfbk".to_vec();
    body.extend(info);
    body.extend(sdta);
    body.extend(pdta);
    chunk(b"RIFF", &body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_bundles_next_to_the_tools_are_searched() {
        let d = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp/sf-bundles");
        let _ = std::fs::remove_dir_all(&d);
        let res = d.join("3DMM Movie Player.app/Contents/Resources/soundfonts");
        std::fs::create_dir_all(&res).unwrap();
        std::fs::create_dir_all(d.join("Other.app/Contents")).unwrap();
        std::fs::create_dir_all(d.join("soundfonts")).unwrap();
        assert_eq!(bundle_soundfont_dirs(&d), [res]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn picks_general_midi_sf2_first() {
        let v = [
            PathBuf::from("/x/Zelda.sf2"),
            PathBuf::from("/x/notes.txt"),
            PathBuf::from("/x/FluidR3_GM.sf3"),
            PathBuf::from("/x/GeneralUser GS.sf2"),
        ];
        let p = |v: &[PathBuf], sf3| pick(v.iter().map(PathBuf::as_path), sf3);
        assert_eq!(p(&v, false), Some(PathBuf::from("/x/GeneralUser GS.sf2")));
        assert_eq!(p(&v[2..3], true), Some(PathBuf::from("/x/FluidR3_GM.sf3")));
        assert_eq!(p(&v[2..3], false), None);
        assert_eq!(p(&v[..2], false), Some(PathBuf::from("/x/Zelda.sf2")));
    }

    #[test]
    fn the_test_font_loads() {
        let f = test_font();
        validate(&f).unwrap();
        let sf = parse(&f).unwrap();
        assert_eq!(sf.get_presets().len(), 1);
    }

    /// Offsets of every chunk size field in `f` (RIFF, lists and their sub-chunks).
    fn size_fields(f: &[u8]) -> Vec<usize> {
        let mut v = vec![4];
        let mut pos = 12;
        while pos + 8 <= f.len() {
            // rustysynth reads ifil and iver as 4 bytes whatever their size says.
            if !matches!(&f[pos..pos + 4], b"ifil" | b"iver") {
                v.push(pos + 4);
            }
            let len = u32::from_le_bytes(f[pos + 4..pos + 8].try_into().unwrap()) as usize;
            if &f[pos..pos + 4] == b"LIST" {
                pos += 12; // into the list
            } else {
                pos += 8 + len;
            }
        }
        v
    }

    #[test]
    fn huge_declared_sizes_are_refused_before_rustysynth() {
        // Any chunk claiming more than the file holds would make rustysynth allocate it
        // (4 GB here) before failing to read it: an abort on a failed allocation.
        let f = test_font();
        let fields = size_fields(&f);
        assert!(fields.len() > 10);
        for &at in &fields[1..] {
            let mut g = f.clone();
            g[at..at + 4].copy_from_slice(&0xFFFF_FFF0u32.to_le_bytes());
            assert!(validate(&g).is_err(), "size at {at}");
            assert!(parse(&g).is_err());
        }
        // Truncated anywhere: an error.
        for cut in (0..f.len()).step_by(7) {
            assert!(parse(&f[..cut]).is_err());
        }
    }

    #[test]
    fn backwards_bag_indices_are_refused() {
        // pbag going 1, 0: rustysynth would copy generators per zone (quadratic).
        let f = test_font();
        let at = f.windows(4).position(|w| w == b"pbag").unwrap() + 8;
        let mut g = f.clone();
        g[at..at + 2].copy_from_slice(&1u16.to_le_bytes());
        g[at + 4..at + 6].copy_from_slice(&0u16.to_le_bytes());
        assert!(validate(&g).unwrap_err().contains("bag"));
        // Out of range.
        let mut g = f.clone();
        g[at + 4..at + 6].copy_from_slice(&9u16.to_le_bytes());
        assert!(validate(&g).is_err());
    }

    /// `f` with the body of its `pdta` sub-chunk `id` replaced by `body`.
    fn with_chunk(f: &[u8], id: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let at = f.windows(4).position(|w| w == id).unwrap();
        let old = u32::from_le_bytes(f[at + 4..at + 8].try_into().unwrap()) as usize;
        let mut g = f[..at + 4].to_vec();
        g.extend((body.len() as u32).to_le_bytes());
        g.extend(body);
        g.extend(&f[at + 8 + old..]);
        let grow = |g: &mut Vec<u8>, size_at: usize| {
            let n = u32::from_le_bytes(g[size_at..size_at + 4].try_into().unwrap()) as i64
                + body.len() as i64
                - old as i64;
            g[size_at..size_at + 4].copy_from_slice(&(n as u32).to_le_bytes());
        };
        let pdta = g.windows(4).position(|w| w == b"pdta").unwrap();
        grow(&mut g, pdta - 4);
        grow(&mut g, 4);
        g
    }

    #[test]
    fn table_sizes_and_their_cost_are_bounded() {
        let f = test_font();
        // Zero-generator zones: 65536 instrument bag records (all at generator 0) are
        // read, 65537 are not.
        let bags = |n: usize| vec![0u8; 4 * n];
        assert!(validate(&with_chunk(&f, b"ibag", &bags(MAX_RECORDS))).is_ok());
        let e = validate(&with_chunk(&f, b"ibag", &bags(MAX_RECORDS + 1))).unwrap_err();
        assert!(e.contains("ibag"), "{e}");
        for id in [b"pbag", b"pgen", b"igen", b"phdr", b"inst", b"shdr"] {
            let rec = if id == b"phdr" {
                38
            } else if id == b"inst" {
                22
            } else if id == b"shdr" {
                46
            } else {
                4
            };
            let g = with_chunk(&f, id, &vec![0u8; rec * (MAX_RECORDS + 1)]);
            assert!(validate(&g).is_err(), "{}", String::from_utf8_lossy(id));
        }
        let g = with_chunk(&f, b"imod", &vec![0u8; 10 * MAX_RECORDS + 1]);
        assert!(validate(&g).is_err());
        // Each table within its count, but all of them together too costly.
        let mut g = f.clone();
        for (id, rec) in [(b"pbag", 4), (b"ibag", 4), (b"phdr", 38), (b"inst", 22)] {
            g = with_chunk(&g, id, &vec![0u8; rec * MAX_RECORDS]);
        }
        let e = validate(&g).unwrap_err();
        assert!(e.contains("memory"), "{e}");
        // A table twice.
        let at = f.windows(4).position(|w| w == b"imod").unwrap();
        let mut g = f[..at].to_vec();
        g.extend(&f[at..at + 18]);
        g.extend(&f[at..]);
        let pdta = g.windows(4).position(|w| w == b"pdta").unwrap();
        for size_at in [pdta - 4, 4] {
            let n = u32::from_le_bytes(g[size_at..size_at + 4].try_into().unwrap()) + 18;
            g[size_at..size_at + 4].copy_from_slice(&n.to_le_bytes());
        }
        assert!(validate(&g).unwrap_err().contains("two"));
    }

    #[test]
    fn midi_reach_follows_the_registered_parameters() {
        let ev = |status: u8, d0: u8, d1: u8| MidiEvent {
            time_ms: 0,
            status,
            data: [d0, d1],
            len: 3,
        };
        let cc = |n, v| ev(0xB1, n, v);
        let reach = |e: &[MidiEvent]| MidiReach::of(e);
        // Keys struck (not note-offs), and the default bend range of 2.
        let r = reach(&[ev(0x90, 40, 1), ev(0x90, 90, 0), ev(0x93, 70, 9)]);
        assert_eq!((r.key_lo, r.key_hi, r.shift), (40, 70, 2.0));
        assert!(reach(&[]).key_lo > reach(&[]).key_hi);
        // Data entry with nothing selected changes nothing.
        assert_eq!(reach(&[cc(6, 100)]).shift, 2.0);
        // Bend range 4 (as the 3DMM songs set it), then 12.5.
        assert_eq!(reach(&[cc(101, 0), cc(100, 0), cc(6, 4)]).shift, 4.0);
        let r = reach(&[cc(101, 0), cc(100, 0), cc(6, 12), cc(38, 50)]);
        assert!((r.shift - 12.5).abs() < 1e-9);
        // Coarse tune 40 - 64: the bend range stays 2.
        assert_eq!(
            reach(&[cc(101, 0), cc(100, 2), cc(6, 40)]).shift,
            2.0 + 24.0
        );
        // Both selected at some time: either may take any value, plus the fine tune.
        let r = reach(&[
            cc(101, 0),
            cc(100, 0),
            cc(6, 3),
            cc(100, 2),
            cc(6, 70),
            cc(100, 1),
        ]);
        assert_eq!(r.shift, 70.0 + 1.0 + 61.0);
        // Per channel: a selection on one channel does not select on another.
        assert_eq!(reach(&[cc(101, 0), cc(100, 0), ev(0xB2, 6, 50)]).shift, 2.0);
    }

    #[test]
    fn bad_fonts_are_errors() {
        assert!(find(Some(Path::new("/nonexistent/x.sf2")), false).is_err());
        assert!(parse(b"RIFF\0\0\0\0sfbk").is_err());
        assert!(parse(&[0xff; 100]).is_err());
    }
}

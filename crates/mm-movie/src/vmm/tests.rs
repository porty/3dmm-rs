//! `.vmm` containers built here: a small movie whose sound comes from a v3DMM portable
//! expansion (sid 6), wrapped with the expansion's zip.

use mm_chunky::group::{write_gg, write_gst};
use mm_chunky::writer::{ChunkData, ChunkyWriter};
use mm_content::{Library, MemorySource, SID_3DMM};
use mm_core::stn::Osk;
use mm_core::{ByteOrder, ChunkTag, Tag};

use super::*;
use crate::encode::{self, Format};
use crate::file::tags;

const LE: ByteOrder = ByteOrder::Little;
const OSK: u16 = 0x0303;
/// The expansion's sound: a chunk number of the kind v3DMM's tools pick.
const SOUND: u32 = 0x1A62_22B0;

fn head() -> Vec<u8> {
    let mut v = LE.bo_bytes().to_vec();
    v.extend_from_slice(&OSK.to_le_bytes());
    v
}

fn le(vals: &[i32]) -> Vec<u8> {
    vals.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn wave() -> Vec<u8> {
    let n = 1103u32;
    let mut w = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
    w.extend(16u32.to_le_bytes());
    w.extend(1u16.to_le_bytes());
    w.extend(1u16.to_le_bytes());
    w.extend(11025u32.to_le_bytes());
    w.extend(11025u32.to_le_bytes());
    w.extend(1u16.to_le_bytes());
    w.extend(8u16.to_le_bytes());
    w.extend(b"data");
    w.extend(n.to_le_bytes());
    w.extend(std::iter::repeat_n(0x80u8, n as usize));
    w
}

/// An expansion's `.3cn`: one sound effect.
fn content() -> Vec<u8> {
    let mut w = ChunkyWriter::new(ChunkTag::new(b"CHMP"));
    let mut f = head();
    f.extend(le(&[2, 0x10000, 0]));
    w.add(tags::MSND, SOUND, ChunkData::Raw(f)).unwrap();
    w.add(ChunkTag::new(b"WAVE"), SOUND, ChunkData::Raw(wave()))
        .unwrap();
    w.add_child((tags::MSND, SOUND), (ChunkTag::new(b"WAVE"), SOUND), 0u32)
        .unwrap();
    w.finish().unwrap()
}

/// A one-scene movie playing [`SOUND`] of sid 6 at its first frame.
fn movie() -> Vec<u8> {
    let mut w = ChunkyWriter::new(ChunkTag::new(b"CHMP"));
    let raw = ChunkData::Raw;
    let mut mfp = head();
    mfp.extend(2i16.to_le_bytes());
    mfp.extend(2i16.to_le_bytes());
    w.add(tags::MVIE, 1u32, raw(mfp)).unwrap();
    w.set_name(tags::MVIE, 1u32, "Carried").unwrap();
    w.add(
        tags::GST,
        1u32,
        raw(write_gst(LE, Osk::SbWin, 28, &[]).unwrap()),
    )
    .unwrap();
    w.add_child((tags::MVIE, 1u32), (tags::GST, 1u32), 0u32)
        .unwrap();
    let sources = encode::sources(
        &[
            (2, "3D Movie Maker/3DMovie".into()),
            (PORTABLE_SID, PORTABLE_TITLE.into()),
        ],
        Format::RETAIL,
    )
    .unwrap();
    w.add(tags::GST, 2u32, raw(sources)).unwrap();
    w.add_child((tags::MVIE, 1u32), (tags::GST, 2u32), 1u32)
        .unwrap();
    let mut h = head();
    h.extend(le(&[5, 0, 0]));
    w.add(tags::SCEN, 10u32, raw(h)).unwrap();
    w.add_child((tags::MVIE, 1u32), (tags::SCEN, 10u32), 0u32)
        .unwrap();
    let mut v = le(&[0x10000, 2, 0, 1]);
    v.extend(0u32.to_le_bytes());
    v.extend(PORTABLE_SID.to_le_bytes());
    v.extend(0u32.to_le_bytes());
    v.extend(tags::MSND.0.to_le_bytes());
    v.extend(SOUND.to_le_bytes());
    let fixed = le(&[0, 1]);
    let frame = write_gg(LE, OSK, 8, &[(&fixed[..], &v[..])]).unwrap();
    w.add(tags::GGFR, 11u32, raw(frame)).unwrap();
    w.add_child((tags::SCEN, 10u32), (tags::GGFR, 11u32), 0u32)
        .unwrap();
    let start = write_gg(LE, OSK, 8, &[]).unwrap();
    w.add(tags::GGST, 12u32, raw(start)).unwrap();
    w.add_child((tags::SCEN, 10u32), (tags::GGST, 12u32), 1u32)
        .unwrap();
    w.finish().unwrap()
}

fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    stored_zip(files).unwrap()
}

fn empty_chunky() -> Vec<u8> {
    ChunkyWriter::new(ChunkTag::new(b"CHMP")).finish().unwrap()
}

/// An expansion as 7gen writes one.
fn vxp() -> Vec<u8> {
    let cfg =
        b"Name=Bell\r\nAuthor=Test\r\nOriginal Author=Test\r\nType=Portable\r\nContent=Sounds\r\n";
    zip(&[
        ("bell.cfg", cfg),
        ("bell.3cn", &content()),
        ("bell.3th", &empty_chunky()),
    ])
}

/// A `.vmm` carrying [`vxp`], naming the base and an external library too.
fn vmm() -> Vec<u8> {
    let x = vxp();
    Container::write(
        &[
            (b"3dmm", None),
            (b"Bell", Some(&x)),
            (b"3DMM Expansion Pack", None),
        ],
        &movie(),
    )
    .unwrap()
}

fn base() -> Library {
    let mut lib = Library::new();
    lib.add_product(SID_3DMM, "3D Movie Maker", MemorySource::new("empty"))
        .unwrap();
    lib
}

fn sound_tag() -> Tag {
    Tag {
        sid: PORTABLE_SID,
        ctg: tags::MSND,
        cno: SOUND.into(),
    }
}

#[test]
fn container_layout() {
    let b = vmm();
    let c = Container::parse(&b).unwrap();
    assert_eq!(c.version, 1);
    let names: Vec<String> = c
        .dependencies
        .iter()
        .map(Dependency::display_name)
        .collect();
    assert_eq!(names, ["3dmm", "Bell", "3DMM Expansion Pack"]);
    assert!(c.dependencies[0].is_base());
    let zip = c.dependencies[1].package.clone().unwrap();
    assert_eq!(&b[zip.start - 2..zip.start], BLOCK_START);
    assert_eq!(&b[zip.end..zip.end + 2], BLOCK_END);
    assert_eq!(&b[zip], &vxp()[..]);
    assert_eq!(&b[c.movie.clone()], &movie()[..]);
    assert_eq!(
        c.external()
            .map(Dependency::display_name)
            .collect::<Vec<_>>(),
        ["3DMM Expansion Pack"]
    );
    // The heuristic agrees, and both are only for .vmm.
    assert_eq!(find_movie(&b), Some(c.movie.clone()));
    assert_eq!(movie_range(&b).unwrap(), c.movie);
    let m = movie();
    assert_eq!(movie_range(&m).unwrap(), 0..m.len());
    assert!(Container::parse(&m).is_err());
}

#[test]
fn a_vmm_plays_its_carried_sound() {
    let lib = base();
    // As a plain .3mm against the base library, the sound is missing.
    let plain = Movie::load_bytes(&lib, movie()).unwrap();
    assert!(plain.sound(0, 0, &sound_tag()).is_none());

    let o = open(&lib, vmm()).unwrap();
    assert!(
        o.movie.sound(0, 0, &sound_tag()).is_some(),
        "{:?}",
        o.movie.warnings
    );
    let v = o.vmm.as_ref().unwrap();
    assert_eq!(v.packages.len(), 1);
    let p = &v.packages[0];
    assert_eq!(p.name, "Bell");
    assert_eq!(p.files, ["bell.3cn", "bell.3th"]);
    assert_eq!(p.cfg.as_ref().unwrap().content(), Some("Sounds"));
    assert!(p.error.is_none() && p.ignored.is_empty(), "{p:?}");
    assert_eq!(v.external, ["3DMM Expansion Pack"]);
    assert!(v.notes().iter().any(|n| n.contains("3DMM Expansion Pack")));
    // The base library is not changed.
    assert!(lib.product(PORTABLE_SID).is_none());
    let mods = o.library(&lib).product(PORTABLE_SID).unwrap();
    assert_eq!(mods.dir_name(), PORTABLE_DIR);
    // Saving again behind the same prefix gives the same file.
    assert_eq!(v.wrap(&movie()), vmm());
}

#[test]
fn a_taken_sid_6_is_rebound_by_title() {
    let mut lib = base();
    lib.add_product(PORTABLE_SID, "Something Else", MemorySource::new("other"))
        .unwrap();
    let o = open(&lib, vmm()).unwrap();
    assert!(o.movie.sound(0, 0, &sound_tag()).is_some());
}

#[test]
fn damaged_expansions_leave_the_movie_playable() {
    let lib = base();
    let m = movie();
    // A zip that is not one, a file that is not chunky, members in folders and of other
    // kinds, a duplicate name.
    let bad_chunky = zip(&[
        ("x.3cn", b"not chunky"),
        ("x.cfg", b"Name=X\nType=Library\n"),
    ]);
    let odd = zip(&[
        ("sub/y.3cn", &content()),
        ("../z.3cn", &content()),
        ("run.exe", b"MZ"),
        ("inner.zip", &vxp()),
        ("bell.3cn", &content()),
    ]);
    let b = Container::write(
        &[
            (b"3dmm", None),
            (b"Bell", Some(&vxp())),
            (b"Broken", Some(b"PK\x03\x04 nonsense")),
            (b"Bad", Some(&bad_chunky)),
            (b"Odd", Some(&odd)),
        ],
        &m,
    )
    .unwrap();
    let o = open(&lib, b).unwrap();
    assert!(o.movie.sound(0, 0, &sound_tag()).is_some());
    let v = o.vmm.unwrap();
    assert!(v.packages[1].error.is_some());
    let bad = &v.packages[2];
    assert!(bad.files.is_empty());
    assert!(
        bad.ignored.iter().any(|i| i.starts_with("x.3cn")),
        "{bad:?}"
    );
    assert!(
        bad.ignored.iter().any(|i| i.contains("Type=Library")),
        "{bad:?}"
    );
    let odd = &v.packages[3];
    assert!(odd.files.is_empty(), "{odd:?}");
    for what in [
        "sub/y.3cn",
        "../z.3cn: its path leaves",
        "run.exe",
        "inner.zip",
        "bell.3cn: an earlier",
    ] {
        assert!(
            odd.ignored.iter().any(|i| i.starts_with(what)),
            "{what}: {odd:?}"
        );
    }
}

#[test]
fn budgets_leave_expansions_out() {
    let b = vmm();
    let c = Container::parse(&b).unwrap();
    let tight = Limits {
        total_bytes: 10,
        ..Limits::default()
    };
    let p = portable_library(&b, &c, &tight);
    assert!(p.library.is_none());
    assert!(p.packages[0].error.is_some(), "{p:?}");
    let none = Limits {
        packages: 0,
        ..Limits::default()
    };
    let p = portable_library(&b, &c, &none);
    assert!(p.library.is_none() && !p.warnings.is_empty());
    let few = Limits {
        package_entries: 2,
        ..Limits::default()
    };
    assert!(portable_library(&b, &c, &few).packages[0].error.is_some());
}

#[test]
fn damaged_framing_falls_back_to_the_movie_alone() {
    let lib = base();
    let mut b = vmm();
    let c = Container::parse(&b).unwrap();
    let z = c.dependencies[1].package.clone().unwrap();
    b[z.end] = 0; // the end marker
    assert!(Container::parse(&b).is_err());
    let o = open(&lib, b).unwrap();
    let v = o.vmm.unwrap();
    assert!(v.container.is_none() && !v.warnings.is_empty());
    assert!(o.movie.sound(0, 0, &sound_tag()).is_none());
}

#[test]
fn hostile_headers_are_refused() {
    let m = movie();
    let cases: Vec<Vec<u8>> = vec![
        b"v3dmm".to_vec(),
        b"v3dmm\x02\0\0\0\0".to_vec(),
        // A name running past the end.
        b"v3dmm\x01\x01\0\0\0\0\0\0\0\xff\xffab".to_vec(),
        // A zip size past the end.
        b"v3dmm\x01\x01\0\0\0\xff\xff\xff\x7f\x01\0a\xf0\x0bPK".to_vec(),
        // No movie.
        b"v3dmm\x01\x01\0\0\0\0\0\0\0\x04\x003dmm".to_vec(),
        // A missing start marker.
        b"v3dmm\x01\x01\0\0\0\x02\0\0\0\x01\0aPKPK\xfe\xeb".to_vec(),
    ];
    for b in cases {
        assert!(Container::parse(&b).is_err(), "{b:?}");
        assert!(open(&base(), b).is_err());
    }
    // A count far past what the file holds: the movie at the end still plays.
    let b = [&b"v3dmm\x01\xff\xff\xff\xff"[..], &m].concat();
    assert!(Container::parse(&b).is_err());
    let o = open(&base(), b).unwrap();
    assert!(o.vmm.unwrap().container.is_none());
}

#[test]
fn every_truncation_is_handled() {
    let b = vmm();
    let lib = base();
    for n in (0..b.len()).step_by(7) {
        let _ = Container::parse(&b[..n]);
        let _ = find_movie(&b[..n]);
        let _ = open(&lib, b[..n].to_vec());
    }
}

#[test]
fn cfg_fields() {
    let c = Cfg::parse(b"# comment\nName=A=B\r\n  Type = Portable \nContents=Props\nbad line\n");
    assert_eq!(c.get("name"), Some("A=B"));
    assert!(c.is_portable());
    assert_eq!(c.content(), Some("Props"));
    assert!(!Cfg::parse(b"Type=Library").is_portable());
    assert!(Cfg::parse(b"").is_portable());
}

#[test]
fn find_movie_takes_the_chunky_file_reaching_the_end() {
    let mut chunky = b"CHN2CHMP\x05\x00\x04\x00\x01\x00\x03\x03".to_vec();
    chunky.extend(0u32.to_le_bytes()); // fpMac, set below
    chunky.extend([0u8; 12]);
    let n = chunky.len() as u32;
    chunky[16..20].copy_from_slice(&n.to_le_bytes());
    // A decoy CHN2 (inside an expansion's zip) whose size does not reach the end.
    let mut vmm =
        b"v3dmm\x01 mods... CHN2CHMP\x05\x00\x04\x00\x01\x00\x03\x03\x08\x00\x00\x00".to_vec();
    let at = vmm.len();
    vmm.extend(&chunky);
    assert_eq!(find_movie(&vmm), Some(at..vmm.len()));
    assert_eq!(find_movie(&chunky), None);
    assert_eq!(find_movie(b"v3dmm"), None);
    vmm.push(0);
    assert_eq!(find_movie(&vmm), None);
}

#[test]
fn stored_zips_read_back() {
    let z = zip(&[("a.cfg", b"Name=A"), ("b.3cn", b"")]);
    let files = ZipFiles::new(z, |_| true).unwrap().read_all().unwrap();
    assert_eq!(
        files,
        [
            ("a.cfg".to_string(), b"Name=A".to_vec()),
            ("b.3cn".into(), Vec::new())
        ]
    );
    let long = "x".repeat(70_000);
    assert!(stored_zip(&[(&long, b"")]).is_err());
}

/// Writes the `vmm` fuzz target's seeds into `$MM_WRITE_SEEDS`
/// (`crates/mm-movie/fuzz/seeds/vmm`): `cargo test -p mm-movie --lib write_fuzz_seeds --
/// An expansion of many tiny entries: every name is seen once (no quadratic search),
/// at most [`Limits::package_files`] content files are taken, duplicates within the zip
/// and an oversized `.cfg` are refused before anything is inflated, and every inflated
/// byte counts against the total.
fn many_entries(n: usize) -> Vec<u8> {
    let names: Vec<String> = (0..n).map(|i| format!("f{i}.3cn")).collect();
    let empty = empty_chunky();
    let mut files: Vec<(&str, &[u8])> = names.iter().map(|s| (s.as_str(), &empty[..])).collect();
    files.push(("F0.3CN", &empty[..]));
    files.push(("bell.3cn", &empty[..]));
    let x = zip(&files);
    Container::write(&[(b"3dmm", None), (b"Many", Some(&x))], &movie()).unwrap()
}

#[test]
fn many_tiny_entries_are_bounded() {
    let b = many_entries(200);
    let c = Container::parse(&b).unwrap();
    let limits = Limits::default();
    let p = portable_library(&b, &c, &limits);
    let r = &p.packages[0];
    assert!(r.error.is_none(), "{r:?}");
    assert_eq!(r.files.len(), limits.package_files);
    assert!(
        r.ignored
            .iter()
            .any(|i| i.starts_with("F0.3CN: this expansion has another file")),
        "{r:?}"
    );
    assert!(
        r.ignored
            .iter()
            .any(|i| i.contains("more content files than"))
    );
    // A total over all expansions.
    let few = Limits {
        files: 3,
        ..Limits::default()
    };
    let p = portable_library(&b, &c, &few);
    assert_eq!(p.packages[0].files.len(), 3);
    // Past the zip's entry budget: refused whole, from its directory.
    let tight = Limits {
        package_entries: 100,
        ..Limits::default()
    };
    assert!(portable_library(&b, &c, &tight).packages[0].error.is_some());
}

#[test]
fn cfg_files_are_bounded_and_counted() {
    let big = vec![b'#'; 70 << 10];
    let x = zip(&[("big.cfg", &big), ("bell.3cn", &content())]);
    let b = Container::write(&[(b"3dmm", None), (b"Big", Some(&x))], &movie()).unwrap();
    let c = Container::parse(&b).unwrap();
    let p = portable_library(&b, &c, &Limits::default());
    let r = &p.packages[0];
    assert!(r.cfg.is_none());
    assert!(
        r.ignored
            .iter()
            .any(|i| i.starts_with("big.cfg: a .cfg larger")),
        "{r:?}"
    );
    assert_eq!(r.files, ["bell.3cn"]);

    // A .cfg's bytes count: with room for the first expansion's .cfg and content and
    // nothing more, the second is left out.
    let one = vxp();
    let b = Container::write(
        &[
            (b"3dmm", None),
            (b"Bell", Some(&one)),
            (b"Bell 2", Some(&one)),
        ],
        &movie(),
    )
    .unwrap();
    let c = Container::parse(&b).unwrap();
    let all = portable_library(&b, &c, &Limits::default());
    let first: u64 =
        (b"Name=Bell\r\nAuthor=Test\r\nOriginal Author=Test\r\nType=Portable\r\nContent=Sounds\r\n"
            .len()
            + content().len()
            + empty_chunky().len()) as u64;
    assert_eq!(all.packages.len(), 2);
    let exact = Limits {
        total_bytes: first,
        ..Limits::default()
    };
    let p = portable_library(&b, &c, &exact);
    assert_eq!(p.packages.len(), 1, "{p:?}");
    assert!(
        p.warnings
            .iter()
            .any(|w| w.contains("the rest are left out"))
    );
}

#[test]
fn the_carried_product_is_registered() {
    let lib = base();
    let o = open(&lib, vmm()).unwrap();
    let p = o.library(&lib).product(PORTABLE_SID).unwrap();
    assert_eq!(p.registered_title(), Some(PORTABLE_TITLE));
    let v = o.vmm.unwrap();
    assert_eq!((v.read(), v.carried()), (1, 1));
}

#[test]
fn an_installed_v3dmm_folder_is_one_pool_with_the_carried() {
    // An installed v3DMM's expansions: `bell.3cn` without the sound (the carried one
    // must win), and a file the movie doesn't carry.
    let mut installed = MemorySource::new("installed v3dmm");
    installed.insert("bell.3cn", empty_chunky());
    installed.insert("other.3cn", empty_chunky());
    let mut lib = base();
    lib.add_product(PORTABLE_SID, PORTABLE_DIR, installed)
        .unwrap();
    let o = open(&lib, vmm()).unwrap();
    assert!(
        o.movie.sound(0, 0, &sound_tag()).is_some(),
        "{:?}",
        o.movie.warnings
    );
    let l = o.library(&lib);
    let p = l.product(PORTABLE_SID).unwrap();
    let names: Vec<&str> = p.files().map(|(n, _)| n).collect();
    assert_eq!(names, ["bell.3cn", "bell.3th", "other.3cn"]);
    assert_eq!(
        l.products()
            .iter()
            .filter(|p| p.dir_name().eq_ignore_ascii_case(PORTABLE_DIR))
            .count(),
        1
    );
    let v = o.vmm.unwrap();
    assert!(
        v.warnings
            .iter()
            .any(|w| w.contains("installed v3DMM") && w.contains("1 installed file")),
        "{:?}",
        v.warnings
    );
    // The base library is unchanged.
    let names: Vec<&str> = lib
        .product(PORTABLE_SID)
        .unwrap()
        .files()
        .map(|(n, _)| n)
        .collect();
    assert_eq!(names, ["bell.3cn", "other.3cn"]);
}

#[test]
fn oversized_vmm_files_are_refused() {
    let b = vmm();
    let small = Limits {
        vmm_bytes: (b.len() - 1) as u64,
        ..Limits::default()
    };
    assert!(split(&base(), b.clone(), &small).is_err());
    // A .3mm is not a .vmm: its own caps apply.
    let m = movie();
    let tiny = Limits {
        vmm_bytes: 1,
        ..Limits::default()
    };
    assert!(split(&base(), m, &tiny).is_ok());
}

/// A raw deflate stream of `1 + 258 * runs` zeros, a few bits a run: a literal 0, then
/// matches of length 258 at distance 1, in one block of the fixed Huffman codes.
fn deflated_zeros(runs: usize) -> (Vec<u8>, usize) {
    struct Bits {
        out: Vec<u8>,
        acc: u32,
        n: u32,
    }
    impl Bits {
        /// `n` bits of `v`, least significant first (header fields, extra bits).
        fn put(&mut self, v: u32, n: u32) {
            for i in 0..n {
                self.acc |= ((v >> i) & 1) << self.n;
                self.n += 1;
                if self.n == 8 {
                    self.out.push(self.acc as u8);
                    self.acc = 0;
                    self.n = 0;
                }
            }
        }
        /// A Huffman code of `n` bits, most significant first.
        fn code(&mut self, c: u32, n: u32) {
            for i in (0..n).rev() {
                self.put((c >> i) & 1, 1);
            }
        }
    }
    let mut b = Bits {
        out: Vec::new(),
        acc: 0,
        n: 0,
    };
    b.put(1, 1); // final block
    b.put(1, 2); // fixed codes
    b.code(0x30, 8); // literal 0
    for _ in 0..runs {
        b.code(0xC5, 8); // length 258 (code 285)
        b.code(0, 5); // distance 1
    }
    b.code(0, 7); // end of block
    if b.n > 0 {
        b.out.push(b.acc as u8);
    }
    (b.out, 1 + 258 * runs)
}

/// A zip whose entries are given as stored: `(name, method, data, size, crc32)` (8:
/// deflated), so tests can make them lie.
fn raw_zip(entries: &[(&str, u16, &[u8], u32, u32)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut dir = Vec::new();
    for (name, method, data, size, crc) in entries {
        let at = out.len() as u32;
        let mut common = Vec::new();
        common.extend(20u16.to_le_bytes());
        common.extend(0u16.to_le_bytes());
        common.extend(method.to_le_bytes());
        common.extend([0u8, 0, 0x21, 0]);
        common.extend(crc.to_le_bytes());
        common.extend((data.len() as u32).to_le_bytes());
        common.extend(size.to_le_bytes());
        common.extend((name.len() as u16).to_le_bytes());
        common.extend(0u16.to_le_bytes());
        out.extend(b"PK\x03\x04");
        out.extend(&common);
        out.extend(name.as_bytes());
        out.extend(*data);
        dir.extend(b"PK\x01\x02");
        dir.extend(20u16.to_le_bytes());
        dir.extend(&common);
        dir.extend([0u8; 6]);
        dir.extend(0u32.to_le_bytes());
        dir.extend(at.to_le_bytes());
        dir.extend(name.as_bytes());
    }
    let at = out.len() as u32;
    let n = entries.len() as u16;
    out.extend(&dir);
    out.extend(b"PK\x05\x06");
    out.extend([0u8; 4]);
    out.extend(n.to_le_bytes());
    out.extend(n.to_le_bytes());
    out.extend((dir.len() as u32).to_le_bytes());
    out.extend(at.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out
}

#[test]
fn the_deflate_helper_inflates() {
    let (d, n) = deflated_zeros(10);
    let z = raw_zip(&[("x.3cn", 8, &d, n as u32, crc32(&vec![0; n]))]);
    let files = ZipFiles::new(z, |_| true).unwrap().read_all().unwrap();
    assert_eq!(files[0].1, vec![0; n]);
}

/// Many expansions, each a deflated file of zeros with a wrong checksum: each fails
/// only once inflated, and all of them together inflate no more than the total budget
/// (before, each failure gave the next a fresh one).
#[test]
fn failing_expansions_share_the_budget() {
    let (d, n) = deflated_zeros(4065); // just over 1 MiB of zeros in 6.6 kB
    let bad = raw_zip(&[("x.3cn", 8, &d, n as u32, 0xDEAD_BEEF)]);
    let names: Vec<String> = (0..40).map(|i| format!("Bomb {i}")).collect();
    let mut deps: Vec<(&[u8], Option<&[u8]>)> = vec![(b"3dmm", None)];
    deps.extend(names.iter().map(|n| (n.as_bytes(), Some(&bad[..]))));
    let b = Container::write(&deps, &movie()).unwrap();
    let c = Container::parse(&b).unwrap();
    let limits = Limits {
        total_bytes: 4 << 20,
        ..Limits::default()
    };
    let p = portable_library(&b, &c, &limits);
    assert!(
        p.inflated <= limits.total_bytes,
        "{} bytes inflated",
        p.inflated
    );
    assert!(p.library.is_none());
    // Three fit; the rest are refused from their directories, without inflating.
    assert_eq!(p.inflated, 3 * n as u64);
    assert!(p.packages.iter().all(|r| r.error.is_some()));
    assert!(
        p.packages[3..]
            .iter()
            .all(|r| r.error.as_deref().is_some_and(|e| e.contains("more than"))),
        "{:?}",
        p.packages[3]
    );
}

/// A `.cfg` (or any member) whose output passes its declared size is refused at once,
/// not after inflating up to the file limit.
#[test]
fn members_stop_at_their_declared_size() {
    let (d, n) = deflated_zeros(4065);
    assert!(n > 1 << 20);
    for name in ["x.cfg", "x.3cn"] {
        let z = raw_zip(&[(name, 8, &d, 1, 0)]);
        let b = Container::write(&[(b"3dmm", None), (b"Liar", Some(&z))], &movie()).unwrap();
        let c = Container::parse(&b).unwrap();
        let p = portable_library(&b, &c, &Limits::default());
        let r = &p.packages[0];
        assert!(
            r.error
                .as_deref()
                .is_some_and(|e| e.contains("the archive says")),
            "{r:?}"
        );
        assert!(p.inflated <= 1, "{name}: {} bytes inflated", p.inflated);
    }
}

/// --ignored`.
#[test]
#[ignore]
fn write_fuzz_seeds() {
    let Some(dir) = std::env::var_os("MM_WRITE_SEEDS") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("carried.vmm"), vmm()).unwrap();
    let base_only = Container::write(&[(b"3dmm", None)], &movie()).unwrap();
    std::fs::write(dir.join("base-only.vmm"), base_only).unwrap();
    std::fs::write(dir.join("many-entries.vmm"), many_entries(300)).unwrap();
}

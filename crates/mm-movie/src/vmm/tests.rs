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
    for what in ["sub/y.3cn", "run.exe", "inner.zip", "bell.3cn: an earlier"] {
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
}

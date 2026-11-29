//! Codec symmetry on every sample movie (`docs/editor-design.md` §8.1): every chunk the
//! decoder reads is encoded again from the decoded structure and compared with the stored
//! bytes. The only bytes not compared are the ones that carry no meaning and that the
//! encoder writes as zero; each is listed in [`Ignore`], and the test prints how many of
//! them were non-zero in the samples.
//!
//! Then the whole movie is rebuilt from the encoders (fresh group layouts, rich text in
//! the canonical form) and decoded again, which must give back the same [`MovieFile`].
//!
//! Needs `MM_MOVIES_DIR` (searched recursively for `*.3mm`, duplicates by content
//! skipped); skipped when unset.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

use mm_chunky::group::Group;
use mm_chunky::{ChunkId, ChunkyFile};
use mm_core::{ChildId, ChunkTag};
use mm_model::tmpl::TemplateHeader;
use mm_movie::encode::{self, Format, RichTextRecord, stored_layout};
use mm_movie::file::tags;
use mm_movie::tdt::TdtInfo;
use mm_movie::text::{AGPA, GLMP, TEXT};
use mm_movie::{MovieFile, SceneEventKind};

/// Stored bytes that are not compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Ignore {
    /// `TAG.pcrf`: a run-time `PCRF` pointer copied to disk with the tag.
    Pcrf,
    /// The 2 bytes after `AEVADD.za` (`sizeof(AEVADD)` is 20): never initialised.
    AevAddPad,
    /// Bytes rounding a GG/AG entry up to 4 (`GG::FInsert` does not clear them).
    GroupPad,
    /// `onn` of a rich-text font argument (canonical form only): a run-time font number.
    Onn,
    /// `ACTF.tagTmpl.cno` of a 3-D text actor when it differs from the `TMPL` child's
    /// number: stale after an import (`ACTR::_FReadActor` reads the child instead, and
    /// retail writes the child's number back).
    StaleTmplCno,
}

#[derive(Default)]
struct Stats {
    checked: BTreeMap<String, usize>,
    ignored_nonzero: BTreeMap<Ignore, usize>,
    ignored_total: BTreeMap<Ignore, usize>,
    mismatches: Vec<String>,
    canonical_text: (usize, usize),
    reordered_groups: BTreeMap<String, usize>,
    covered: BTreeSet<ChunkId>,
}

type Ranges = Vec<(Range<usize>, Ignore)>;

impl Stats {
    fn compare(&mut self, what: &str, ctx: &str, stored: &[u8], encoded: &[u8], ignore: &Ranges) {
        *self.checked.entry(what.to_string()).or_default() += 1;
        let ignored = |i: usize| ignore.iter().any(|(r, _)| r.contains(&i));
        for (r, cat) in ignore {
            let r = r.start.min(stored.len())..r.end.min(stored.len());
            *self.ignored_total.entry(*cat).or_default() += r.len();
            *self.ignored_nonzero.entry(*cat).or_default() +=
                stored[r].iter().filter(|&&b| b != 0).count();
        }
        if stored.len() != encoded.len() {
            self.mismatches.push(format!(
                "{ctx} {what}: {} bytes stored, {} encoded",
                stored.len(),
                encoded.len()
            ));
            return;
        }
        let diffs: Vec<usize> = (0..stored.len())
            .filter(|&i| stored[i] != encoded[i] && !ignored(i))
            .collect();
        if !diffs.is_empty() {
            let show: Vec<String> = diffs
                .iter()
                .take(8)
                .map(|&i| format!("@{i}: {:02x}->{:02x}", stored[i], encoded[i]))
                .collect();
            self.mismatches.push(format!(
                "{ctx} {what}: {} bytes differ ({})",
                diffs.len(),
                show.join(", ")
            ));
        }
    }
}

const GG_HEADER: usize = 20;

/// Padding of every GG/AG entry, plus `per_entry(fixed, var)` ranges relative to the
/// entry's first byte.
fn group_ignores(
    data: &[u8],
    allocated: bool,
    per_entry: impl Fn(&[u8], &[u8]) -> Ranges,
) -> Ranges {
    let g = if allocated {
        Group::parse_ag(data)
    } else {
        Group::parse_gg(data)
    };
    let Ok(g) = g else { return Vec::new() };
    let mut out = Vec::new();
    for i in 0..g.len() {
        let (Some((bv, cb)), Some(e)) = (g.location(i), g.get(i)) else {
            continue;
        };
        let base = GG_HEADER + bv;
        out.push((base + cb..base + cb.div_ceil(4) * 4, Ignore::GroupPad));
        for (r, c) in per_entry(e.fixed, e.var) {
            out.push((base + r.start..base + r.end, c));
        }
    }
    out
}

fn le32(b: &[u8], at: usize) -> i32 {
    b.get(at..at + 4)
        .map_or(-1, |s| i32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn sev_ignores(data: &[u8]) -> Ranges {
    group_ignores(data, false, |f, v| {
        let var = 8;
        match le32(f, 4) {
            1 => {
                let n = le32(v, 12).max(0) as usize;
                (0..n)
                    .map(|k| {
                        let at = var + 16 + 20 * k + 8;
                        (at..at + 4, Ignore::Pcrf)
                    })
                    .collect()
            }
            4 => vec![(var + 4..var + 8, Ignore::Pcrf)],
            _ => Vec::new(),
        }
    })
}

fn aev_ignores(data: &[u8]) -> Ranges {
    group_ignores(data, false, |f, _| {
        let var = 20;
        match le32(f, 0) {
            0 => vec![(var + 18..var + 20, Ignore::AevAddPad)],
            2 => vec![(var + 16..var + 20, Ignore::Pcrf)],
            6 => vec![(var + 32..var + 36, Ignore::Pcrf)],
            _ => Vec::new(),
        }
    })
}

/// `pcrf` of the `MACTR.tagTmpl` of every roll-call entry.
fn roll_call_ignores(data: &[u8]) -> Ranges {
    let cb_entry = le32(data, 4).max(0) as usize;
    let n = le32(data, 8).max(0) as usize;
    let bst_mac = le32(data, 12).max(0) as usize;
    (0..n)
        .map(|i| {
            let at = 20 + bst_mac + i * cb_entry + 4 + 16;
            (at..at + 4, Ignore::Pcrf)
        })
        .collect()
}

fn check_movie(name: &str, file: &ChunkyFile, m: &MovieFile, st: &mut Stats) {
    let fmt = Format::RETAIL;
    let data = |id: ChunkId| file.data(file.get_id(id).unwrap()).unwrap().into_owned();
    let child = |id: ChunkId, chid: u32, tag: ChunkTag| {
        file.child_by_chid(id, ChildId(chid), tag).map(|c| c.id)
    };
    let mvie = ChunkId::new(tags::MVIE, m.cno);
    st.covered.insert(mvie);
    st.compare(
        "MFP",
        name,
        &data(mvie),
        &encode::movie_header(&m.header),
        &vec![],
    );
    assert_eq!(
        m.header,
        mm_movie::file::MovieHeader::RETAIL,
        "{name}: header"
    );
    if let Some(id) = child(mvie, 0, tags::GST) {
        st.covered.insert(id);
        let d = data(id);
        st.compare(
            "roll call GST",
            name,
            &d,
            &encode::roll_call(&m.roll_call, fmt).unwrap(),
            &roll_call_ignores(&d),
        );
    }
    if let Some(id) = child(mvie, 1, tags::GST) {
        st.covered.insert(id);
        st.compare(
            "source GST",
            name,
            &data(id),
            &encode::sources(&m.sources, fmt).unwrap(),
            &vec![],
        );
    }
    for s in &m.scenes {
        let ctx = format!("{name} scene {}", s.chid);
        let sid = ChunkId::new(tags::SCEN, s.cno);
        st.covered.insert(sid);
        st.compare(
            "SCENH",
            &ctx,
            &data(sid),
            &encode::scene_header_of(s, fmt),
            &vec![],
        );
        for (chid, tag, evs) in [
            (0, tags::GGFR, &s.frame_events),
            (1, tags::GGST, &s.start_events),
        ] {
            let id = child(sid, chid, tag).unwrap();
            st.covered.insert(id);
            let d = data(id);
            let layout = stored_layout(&d).unwrap();
            *st.reordered_groups.entry(tag.to_string()).or_default() +=
                usize::from(layout != encode::Layout::Index);
            let enc = encode::scene_events(evs, fmt, &layout).unwrap();
            st.compare(&tag.to_string(), &ctx, &d, &enc, &sev_ignores(&d));
        }
        for a in &s.actors {
            let ctx = format!("{ctx} actor {}", a.chid);
            let aid = ChunkId::new(tags::ACTR, a.cno);
            st.covered.insert(aid);
            let actf = data(aid);
            let mut ign = vec![(32..36, Ignore::Pcrf)];
            if a.template.sid == 0 && le32(&actf, 40) as u32 != a.template.cno.0 {
                ign.push((40..44, Ignore::StaleTmplCno));
            }
            st.compare("ACTF", &ctx, &actf, &encode::actor_header(a, fmt), &ign);
            let pid = child(aid, 0, tags::PATH).unwrap();
            st.covered.insert(pid);
            st.compare(
                "PATH",
                &ctx,
                &data(pid),
                &encode::route(&a.route, fmt).unwrap(),
                &vec![],
            );
            let gid = child(aid, 0, tags::GGAE).unwrap();
            st.covered.insert(gid);
            let d = data(gid);
            let layout = stored_layout(&d).unwrap();
            *st.reordered_groups.entry("GGAE".into()).or_default() +=
                usize::from(layout != encode::Layout::Index);
            let enc = encode::actor_events(&a.events, fmt, &layout).unwrap();
            st.compare("GGAE", &ctx, &d, &enc, &aev_ignores(&d));
            if let Some(tid) = child(aid, 0, tags::TMPL) {
                st.covered.insert(tid);
                let d = data(tid);
                let h = TemplateHeader::parse(&d).unwrap();
                st.compare(
                    "TMPLF",
                    &ctx,
                    &d,
                    &encode::template_header(&h, fmt.osk),
                    &vec![],
                );
                let kid = child(tid, 0, tags::TDT).unwrap();
                st.covered.insert(kid);
                let info = TdtInfo::load(file, tid).unwrap();
                st.compare(
                    "TDTF",
                    &ctx,
                    &data(kid),
                    &encode::tdt_header(&info, fmt),
                    &vec![(12..16, Ignore::Pcrf)],
                );
            }
        }
        for t in &s.text_boxes {
            let ctx = format!("{ctx} text box {}", t.chid);
            let tid = ChunkId::new(tags::TBOX, t.cno);
            st.covered.insert(tid);
            st.compare(
                "TBOXH",
                &ctx,
                &data(tid),
                &encode::text_box_header(t, fmt),
                &vec![],
            );
            let rid = child(tid, 0, tags::RTXT).unwrap();
            let kids = [
                Some(rid),
                child(rid, 0, TEXT),
                child(rid, 0, GLMP),
                child(rid, 0, AGPA),
            ];
            st.covered.extend(kids.iter().flatten());
            let stored: Vec<Option<Vec<u8>>> = kids.iter().map(|k| k.map(data)).collect();
            // Exact: the stored form.
            let rec = RichTextRecord::load(file, rid).unwrap();
            assert_eq!(rec.to_rich_text().unwrap(), t.text, "{ctx}: record view");
            let c = rec.encode().unwrap();
            let encoded = [Some(c.rtxt), Some(c.text), Some(c.glmp), c.agpa];
            for (i, what) in ["RTXT", "TEXT", "GLMP", "AGPA"].iter().enumerate() {
                match (&stored[i], &encoded[i]) {
                    (Some(s), Some(e)) => {
                        let ign = if i == 3 {
                            group_ignores(s, true, |_, _| Vec::new())
                        } else {
                            Vec::new()
                        };
                        st.compare(what, &ctx, s, e, &ign)
                    }
                    (None, None) => {}
                    (s, e) => st.mismatches.push(format!(
                        "{ctx} {what}: stored {} encoded {}",
                        s.is_some(),
                        e.is_some()
                    )),
                }
            }
            // Canonical: from the display view, as a fresh document would be stored.
            let canon = encode::text_box(t, fmt).unwrap().rtxt;
            let enc = [
                Some(canon.rtxt),
                Some(canon.text),
                Some(canon.glmp),
                canon.agpa,
            ];
            st.canonical_text.1 += 1;
            let same = (0..4).all(|i| match (&stored[i], &enc[i]) {
                (Some(s), Some(e)) if i == 3 => {
                    let ign = group_ignores(s, true, |_, _| vec![(4..8, Ignore::Onn)]);
                    s.len() == e.len()
                        && (0..s.len())
                            .all(|b| s[b] == e[b] || ign.iter().any(|(r, _)| r.contains(&b)))
                }
                (s, e) => s == e,
            });
            if same {
                st.canonical_text.0 += 1;
            } else if std::env::var_os("MM_DEBUG_RTXT").is_some() {
                let canon = RichTextRecord::from_rich_text(&t.text, fmt).unwrap();
                eprintln!(
                    "{ctx}: {:?}\n stored {:?} {:?}\n canon  {:?} {:?}",
                    t.text.text, rec.props, rec.args, canon.props, canon.args
                );
            }
        }
    }
    for snd in &m.sounds {
        let id = ChunkId::new(tags::MSND, snd.cno);
        st.covered.insert(id);
        st.compare(
            "MSNDF",
            name,
            &data(id),
            &encode::sound_header(&snd.info, fmt),
            &vec![],
        );
    }
    // Every SEV variable part names its chunk correctly (sanity for the scene graph).
    for s in &m.scenes {
        for e in &s.start_events {
            if let SceneEventKind::AddActor { actor, .. } = &e.kind {
                assert!(actor.is_some(), "{name}: actor not decoded");
            }
        }
    }
}

/// Rebuild the movie from the encoders and decode it again.
fn reencode(name: &str, file: &ChunkyFile, m: &MovieFile) {
    let doc = encode::rebuild_from_decoded(file, m, Format::RETAIL).unwrap();
    let (_, again) = MovieFile::from_bytes(doc.to_bytes().unwrap()).unwrap();
    assert_eq!(&again, m, "{name}: re-encoded movie decodes differently");
}

fn movies(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n == ".git" || n == "target") {
                continue;
            }
            movies(&p, out);
        } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("3mm")) {
            out.push(p);
        }
    }
}

#[test]
fn every_chunk_of_every_sample_encodes_as_stored() {
    let Some(dir) = std::env::var_os("MM_MOVIES_DIR").map(PathBuf::from) else {
        eprintln!("MM_MOVIES_DIR not set; skipping");
        return;
    };
    let mut list = Vec::new();
    movies(&dir, &mut list);
    let mut seen = BTreeSet::new();
    list.retain(|p| std::fs::read(p).is_ok_and(|b| seen.insert(b)));
    assert!(!list.is_empty(), "no movies in {}", dir.display());

    let decoded_tags = [
        tags::MVIE,
        tags::GST,
        tags::SCEN,
        tags::GGFR,
        tags::GGST,
        tags::ACTR,
        tags::PATH,
        tags::GGAE,
        tags::TMPL,
        tags::TDT,
        tags::TBOX,
        tags::RTXT,
        TEXT,
        GLMP,
        AGPA,
        tags::MSND,
    ];
    let mut total = Stats::default();
    let mut other: BTreeMap<String, usize> = BTreeMap::new();
    for path in &list {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let bytes = std::fs::read(path).unwrap();
        let (file, m) = MovieFile::from_bytes(bytes).unwrap();
        assert!(m.warnings.is_empty(), "{name}: {:?}", m.warnings);
        let mut st = Stats::default();
        check_movie(&name, &file, &m, &mut st);
        // Every chunk of a decoded kind was compared.
        for c in file.chunks() {
            if decoded_tags.contains(&c.id.tag) {
                assert!(
                    st.covered.contains(&c.id),
                    "{name}: {} not reached from MVIE",
                    c.id
                );
            } else {
                *other.entry(c.id.tag.to_string()).or_default() += 1;
            }
        }
        reencode(&name, &file, &m);
        for (k, v) in st.checked {
            *total.checked.entry(k).or_default() += v;
        }
        for (k, v) in st.ignored_nonzero {
            *total.ignored_nonzero.entry(k).or_default() += v;
        }
        for (k, v) in st.ignored_total {
            *total.ignored_total.entry(k).or_default() += v;
        }
        total.mismatches.extend(st.mismatches);
        total.canonical_text.0 += st.canonical_text.0;
        total.canonical_text.1 += st.canonical_text.1;
        for (k, v) in st.reordered_groups {
            *total.reordered_groups.entry(k).or_default() += v;
        }
    }
    eprintln!("{} movies", list.len());
    eprintln!("structures compared: {:?}", total.checked);
    for (k, v) in &total.ignored_total {
        eprintln!(
            "ignored {k:?}: {v} bytes, {} of them non-zero",
            total.ignored_nonzero.get(k).copied().unwrap_or(0)
        );
    }
    eprintln!(
        "event groups whose data is not in index order: {:?}",
        total.reordered_groups
    );
    eprintln!(
        "rich text already in canonical form: {} of {}",
        total.canonical_text.0, total.canonical_text.1
    );
    eprintln!("chunks not decoded by mm-movie (copied as they are): {other:?}");
    assert!(
        total.mismatches.is_empty(),
        "{} mismatches:\n{}",
        total.mismatches.len(),
        total.mismatches.join("\n")
    );
}

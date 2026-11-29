//! Semantic comparison of two movie files (`docs/editor-design.md` §8.3).
//!
//! Two saves of the same movie can number their chunks differently, renumber actor and
//! text box child ids, lay out groups differently and store garbage in places nothing
//! reads, and still play identically. [`semantic_diff`] ignores exactly that:
//!
//! 1. **Decoded structures.** Both files are decoded ([`MovieFile::parse`]); chunk
//!    numbers, the child ids of actors and text boxes, the `cno` of `sid` 0 tags (which
//!    name chunks of the movie itself) and the `nfrm` of start events (uninitialised in
//!    retail) are cleared, and the rest is compared field by field.
//! 2. **Chunks the decoder doesn't interpret** (thumbnails, sound data, embedded
//!    templates, unknown chunks): found by their path from `MVIE`, one `(ctg, chid)` step
//!    at a time (actors and text boxes by their index in the scene, the rich text of a
//!    text box whatever its chid), and compared by name and unpacked bytes. Chunks not
//!    reachable from `MVIE` are compared as a multiset of `(ctg, bytes)`.
//!
//! [`playback_diff`] compares what two loaded movies play: every [`FrameState`] of
//! [`Player`], with its times, poses, text boxes and sound cues.

use std::collections::{BTreeMap, HashSet};
use std::fmt::Debug;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use mm_chunky::{ChunkId, ChunkyFile};
use mm_core::{ChunkNumber, ChunkTag, Result, SID_USE_CRF, Tag};
use mm_movie::file::{ActorEventKind, MovieFile, SceneEventKind, tags};
use mm_movie::text::{AGPA, GLMP, TEXT};
use mm_movie::{FrameState, Movie, PartMaterial, Player, PlayerOptions};

/// One difference found by [`semantic_diff`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Difference {
    /// Where, e.g. `scene 1 / actor 0 / event 4` or `MVIE/SCEN#1/THUM#0`.
    pub path: String,
    /// What differs (`left` vs `right`).
    pub what: String,
}

impl std::fmt::Display for Difference {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.path, self.what)
    }
}

/// Compare two movie files semantically; an empty list means they are the same movie.
/// Fails only if one of them is not a movie at all.
pub fn semantic_diff(a: &ChunkyFile, b: &ChunkyFile) -> Result<Vec<Difference>> {
    let ma = MovieFile::parse(a)?;
    let mb = MovieFile::parse(b)?;
    let mut d = Differ::default();
    d.movie(&normalize(ma.clone()), &normalize(mb.clone()));
    graph(a, &ma, b, &mb, &mut d);
    Ok(d.out)
}

#[derive(Default)]
struct Differ {
    out: Vec<Difference>,
}

fn show(v: &impl Debug) -> String {
    let s = format!("{v:?}");
    if s.len() > 200 {
        let mut end = 200;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}...", &s[..end])
    } else {
        s
    }
}

impl Differ {
    fn push(&mut self, path: impl Into<String>, what: impl Into<String>) {
        self.out.push(Difference {
            path: path.into(),
            what: what.into(),
        });
    }

    fn eq<T: PartialEq + Debug>(&mut self, path: &str, field: &str, a: &T, b: &T) {
        if a != b {
            let path = if field.is_empty() {
                path.to_string()
            } else {
                format!("{path} / {field}")
            };
            self.push(path, format!("{} vs {}", show(a), show(b)));
        }
    }

    fn list<T: PartialEq + Debug>(&mut self, path: &str, what: &str, a: &[T], b: &[T]) {
        if a.len() != b.len() {
            self.push(path, format!("{} {what} vs {}", a.len(), b.len()));
        }
        for (i, (x, y)) in a.iter().zip(b).enumerate() {
            self.eq(&format!("{path} / {what} {i}"), "", x, y);
        }
    }

    fn movie(&mut self, a: &MovieFile, b: &MovieFile) {
        self.eq("movie", "title", &a.title, &b.title);
        self.eq("movie", "header", &a.header, &b.header);
        self.list("movie", "roll call entry", &a.roll_call, &b.roll_call);
        self.list("movie", "source", &a.sources, &b.sources);
        let sounds = |m: &MovieFile| {
            let mut v: Vec<String> = m
                .sounds
                .iter()
                .map(|s| {
                    format!(
                        "{:?} sty {:?} vol {} invalid {} kind {:?} {:?} ms",
                        s.info.name,
                        s.info.sty,
                        s.info.default_volume,
                        s.info.invalid,
                        s.info.kind,
                        s.info.duration_ms
                    )
                })
                .collect();
            v.sort();
            v
        };
        self.list("movie", "user sound", &sounds(a), &sounds(b));
        if a.warnings.len() != b.warnings.len() {
            self.push(
                "movie",
                format!(
                    "{} decoder warnings vs {}",
                    a.warnings.len(),
                    b.warnings.len()
                ),
            );
        }
        if a.scenes.len() != b.scenes.len() {
            self.push(
                "movie",
                format!("{} scenes vs {}", a.scenes.len(), b.scenes.len()),
            );
        }
        for (i, (x, y)) in a.scenes.iter().zip(&b.scenes).enumerate() {
            let p = format!("scene {i}");
            self.eq(&p, "name", &x.name, &y.name);
            self.eq(
                &p,
                "frames",
                &(x.first_frame, x.last_frame),
                &(y.first_frame, y.last_frame),
            );
            self.eq(&p, "transition", &x.transition, &y.transition);
            self.eq(
                &p,
                "has thumbnail",
                &x.thumbnail.is_some(),
                &y.thumbnail.is_some(),
            );
            self.list(&p, "start event", &x.start_events, &y.start_events);
            self.list(&p, "frame event", &x.frame_events, &y.frame_events);
            let keys = |s: &mm_movie::SceneFile| s.sounds.keys().copied().collect::<Vec<_>>();
            self.eq(&p, "user sound chids", &keys(x), &keys(y));
            if x.actors.len() != y.actors.len() {
                self.push(
                    &p,
                    format!("{} actors vs {}", x.actors.len(), y.actors.len()),
                );
            }
            for (j, (s, t)) in x.actors.iter().zip(&y.actors).enumerate() {
                let p = format!("{p} / actor {j}");
                self.eq(&p, "arid", &s.arid, &t.arid);
                self.eq(&p, "origin", &s.origin, &t.origin);
                self.eq(
                    &p,
                    "frames",
                    &(s.first_frame, s.last_frame),
                    &(t.first_frame, t.last_frame),
                );
                self.eq(&p, "template", &s.template, &t.template);
                self.list(&p, "route node", &s.route, &t.route);
                self.list(&p, "event", &s.events, &t.events);
            }
            if x.text_boxes.len() != y.text_boxes.len() {
                self.push(
                    &p,
                    format!(
                        "{} text boxes vs {}",
                        x.text_boxes.len(),
                        y.text_boxes.len()
                    ),
                );
            }
            for (j, (s, t)) in x.text_boxes.iter().zip(&y.text_boxes).enumerate() {
                self.eq(&format!("{p} / text box {j}"), "", s, t);
            }
        }
    }
}

/// Clear what may differ between saves of the same movie.
fn normalize(mut m: MovieFile) -> MovieFile {
    fn tag(t: &mut Tag) {
        if t.sid == SID_USE_CRF {
            t.cno = ChunkNumber(0);
        }
    }
    m.cno = ChunkNumber(0);
    m.warnings.clear();
    for e in &mut m.roll_call {
        tag(&mut e.template);
    }
    for s in &mut m.scenes {
        s.cno = ChunkNumber(0);
        s.chid = 0;
        s.thumbnail = None;
        for c in s.sounds.values_mut() {
            *c = ChunkNumber(0);
        }
        for e in &mut s.start_events {
            e.frame = 0;
            match &mut e.kind {
                SceneEventKind::AddActor { chid, .. } | SceneEventKind::AddTextBox { chid, .. } => {
                    *chid = 0
                }
                SceneEventKind::Background(t) => tag(t),
                _ => {}
            }
        }
        for e in &mut s.frame_events {
            if let SceneEventKind::Sound(snd) = &mut e.kind {
                snd.sounds.iter_mut().for_each(|(_, t)| tag(t));
            }
        }
        for a in &mut s.actors {
            a.cno = ChunkNumber(0);
            a.chid = 0;
            tag(&mut a.template);
            for e in &mut a.events {
                match &mut e.kind {
                    ActorEventKind::Costume { tag: t, .. } => tag(t),
                    ActorEventKind::Sound(snd) => tag(&mut snd.tag),
                    _ => {}
                }
            }
        }
        for t in &mut s.text_boxes {
            t.cno = ChunkNumber(0);
            t.chid = 0;
        }
    }
    m
}

/// Tags whose chunks [`MovieFile`] decodes (compared in step 1).
fn decoded(tag: ChunkTag) -> bool {
    [
        tags::MVIE,
        tags::GST,
        tags::SCEN,
        tags::GGFR,
        tags::GGST,
        tags::ACTR,
        tags::PATH,
        tags::GGAE,
        tags::TBOX,
        tags::RTXT,
        TEXT,
        GLMP,
        AGPA,
        tags::MSND,
    ]
    .contains(&tag)
}

/// Most chunk paths [`semantic_diff`] follows in one file.
const MAX_PATHS: usize = 200_000;

/// Every chunk reachable from `MVIE`, by path.
fn paths(f: &ChunkyFile, m: &MovieFile) -> (BTreeMap<String, ChunkId>, HashSet<ChunkId>) {
    let mut out = BTreeMap::new();
    let mut seen = HashSet::new();
    let root = ChunkId::new(tags::MVIE, m.cno);
    if f.get_id(root).is_none() {
        return (out, seen);
    }
    // Actor and text box index by (SCEN, chid).
    let mut index: BTreeMap<(ChunkId, ChunkTag, u32), usize> = BTreeMap::new();
    for s in &m.scenes {
        let sid = ChunkId::new(tags::SCEN, s.cno);
        for (i, a) in s.actors.iter().enumerate() {
            index.insert((sid, tags::ACTR, a.chid), i);
        }
        for (i, t) in s.text_boxes.iter().enumerate() {
            index.insert((sid, tags::TBOX, t.chid), i);
        }
    }
    // A chunk with several parents is listed under each path. Movies are shallow
    // (MVIE/SCEN/ACTR/TMPL/...), so a depth limit stops cycles in damaged files, and a
    // cap on the paths stops pathological sharing.
    let mut todo = vec![(String::from("MVIE"), root, 0usize)];
    while let Some((path, id, depth)) = todo.pop() {
        seen.insert(id);
        if out.len() + todo.len() > MAX_PATHS {
            break;
        }
        if depth > 32 {
            continue;
        }
        let mut used: BTreeMap<String, usize> = BTreeMap::new();
        for (c, chid) in f.children(id) {
            let mut seg = match index.get(&(id, c.id.tag, chid.0)) {
                Some(i) => format!("{}[{i}]", c.id.tag),
                None if id.tag == tags::TBOX && c.id.tag == tags::RTXT => "RTXT".to_string(),
                None => format!("{}#{}", c.id.tag, chid.0),
            };
            let n = used.entry(seg.clone()).or_default();
            *n += 1;
            if *n > 1 {
                seg = format!("{seg}~{n}");
            }
            todo.push((format!("{path}/{seg}"), c.id, depth + 1));
        }
        out.insert(path, id);
    }
    (out, seen)
}

fn unpacked(f: &ChunkyFile, id: ChunkId) -> Option<Vec<u8>> {
    let c = f.get_id(id)?;
    f.data(c).ok().map(|d| d.into_owned())
}

fn graph(a: &ChunkyFile, ma: &MovieFile, b: &ChunkyFile, mb: &MovieFile, d: &mut Differ) {
    let (pa, sa) = paths(a, ma);
    let (pb, sb) = paths(b, mb);
    for (path, ia) in &pa {
        let Some(ib) = pb.get(path) else {
            d.push(path, "only in the left file");
            continue;
        };
        let (ca, cb) = (a.get_id(*ia), b.get_id(*ib));
        let (Some(ca), Some(cb)) = (ca, cb) else {
            continue;
        };
        if ca.id.tag != cb.id.tag {
            d.push(path, format!("{} vs {}", ca.id.tag, cb.id.tag));
            continue;
        }
        d.eq(path, "name", &ca.name, &cb.name);
        if !decoded(ca.id.tag) {
            let (x, y) = (unpacked(a, *ia), unpacked(b, *ib));
            if x != y {
                let len = |v: &Option<Vec<u8>>| v.as_ref().map(Vec::len);
                d.push(
                    path,
                    format!("data differs ({:?} vs {:?} bytes)", len(&x), len(&y)),
                );
            }
        }
    }
    for path in pb.keys() {
        if !pa.contains_key(path) {
            d.push(path, "only in the right file");
        }
    }
    let loose = |f: &ChunkyFile, seen: &HashSet<ChunkId>| {
        let mut v: Vec<(ChunkTag, Option<Vec<u8>>)> = f
            .chunks()
            .iter()
            .filter(|c| !seen.contains(&c.id))
            .map(|c| (c.id.tag, f.data(c).ok().map(|d| d.into_owned())))
            .collect();
        v.sort();
        v
    };
    let (la, lb) = (loose(a, &sa), loose(b, &sb));
    if la != lb {
        let names = |v: &[(ChunkTag, Option<Vec<u8>>)]| {
            v.iter().map(|(t, _)| t.to_string()).collect::<Vec<_>>()
        };
        d.push(
            "(not reachable from MVIE)",
            format!("{:?} vs {:?}", names(&la), names(&lb)),
        );
    }
}

/// A digest of everything a picture shows and plays: its timing, transition, pause and
/// fade, the background and camera, every actor (id, body, action and cel, freeze, root
/// matrix, step, posed parts with models, matrices and materials, drawing order), the
/// text boxes and the sounds started and stopped. Two pictures with the same digest are
/// the same (up to hash collisions); the digest is stable within a process only.
pub fn frame_digest(f: &FrameState) -> u64 {
    let mut s = format!(
        "{} {:?} {} {} {} {:?} {} {:?} {} {} {:?} {:?} {:?} {}",
        f.index,
        f.kind,
        f.scene,
        f.frame,
        f.time_ms,
        f.transition,
        f.hold_ms,
        f.background,
        f.camera,
        f.posed,
        f.text_boxes,
        f.pause,
        f.fade_out,
        f.last
    );
    for a in &f.actors {
        s += &format!(
            "|{} {} {} {} {} {} {:?} {} {}",
            a.arid,
            a.index,
            a.body.name(),
            a.action,
            a.cel,
            a.frozen,
            a.root,
            a.step,
            a.shown
        );
        for p in &a.parts {
            let m = match &p.material {
                PartMaterial::Generic(m) => format!("{:?} {:?}", m.tag, m.material),
                other => format!("{other:?}"),
            };
            s += &format!(
                ";{} {} {} {:?} {:?} {m}",
                p.part, p.set, p.model, p.world, p.local
            );
        }
    }
    for c in &f.sounds_started {
        s += &format!(
            "|snd {} {} {:?} {:?} {} {} {} {:?} {:?} {:?}",
            c.id,
            c.start_ms,
            c.sound.tag,
            c.sound.info,
            c.volume,
            c.looping,
            c.offset_ms,
            c.channel,
            c.class,
            c.end_ms
        );
    }
    s += &format!("|{:?}", f.sounds_stopped);
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

/// The digests ([`frame_digest`]) of every picture of a movie, and the number of
/// playback warnings.
pub fn playback_digests(movie: Arc<Movie>) -> (Vec<u64>, usize) {
    let mut p = Player::new(movie, PlayerOptions::default());
    let out = p.by_ref().map(|f| frame_digest(&f)).collect();
    (out, p.warnings().len())
}

/// Play both movies and report the first picture that differs, a different number of
/// pictures, or a different number of playback warnings.
pub fn playback_diff(a: Arc<Movie>, b: Arc<Movie>) -> Vec<Difference> {
    let ((da, wa), (db, wb)) = (playback_digests(a), playback_digests(b));
    let mut out = Vec::new();
    if let Some(i) = da.iter().zip(&db).position(|(x, y)| x != y) {
        out.push(Difference {
            path: format!("playback / picture {i}"),
            what: "differs (first difference)".into(),
        });
    }
    if da.len() != db.len() {
        out.push(Difference {
            path: "playback".into(),
            what: format!("{} pictures vs {}", da.len(), db.len()),
        });
    }
    if wa != wb {
        out.push(Difference {
            path: "playback".into(),
            what: format!("{wa} warnings vs {wb}"),
        });
    }
    out
}

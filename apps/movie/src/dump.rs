//! `dump`: the decoded movie as a JSON value, and a plain-text rendering of it.
//!
//! Conventions: 16.16 fixed-point values (positions, distances, sizes, volumes, matrix
//! entries) are written as plain numbers equal to `raw / 65536` (exact in a double; the
//! raw integer is `value * 65536`). Angles (`rotation`) are raw 16-bit binary angles
//! (65536 = a full turn) with degrees alongside. Tags are `{sid, ctg, cno}`. Text runs
//! and paragraphs use character indices into `text`.

use std::fmt::Write as _;

use mm_content::Tag;
use mm_movie::file::{FixedMatrix, MovieSound, RoutePoint, Rtel, Xyz};
use mm_movie::fixed::Brs;
use mm_movie::sound::SoundKind;
use mm_movie::text::{Acr, Justify};
use mm_movie::{
    ActorEvent, ActorEventKind, ActorFile, MovieFile, RichText, SceneEvent, SceneEventKind,
    SceneFile, TextBoxFile, Wait,
};
use serde_json::{Map, Value, json};

/// A 16.16 value as a number.
pub fn fx(v: Brs) -> Value {
    json!(f64::from(v) / 65536.0)
}

pub fn tag(t: &Tag) -> Value {
    json!({"sid": t.sid, "ctg": t.ctg.to_string(), "cno": t.cno.0})
}

fn xyz(p: &Xyz) -> Value {
    json!({"x": fx(p.x), "y": fx(p.y), "z": fx(p.z)})
}

fn matrix(m: &FixedMatrix) -> Value {
    Value::Array(m.0.iter().map(|v| fx(*v)).collect())
}

fn rtel(r: &Rtel) -> Value {
    json!({"irpt": r.irpt, "offset": fx(r.offset), "dnfrm": r.dnfrm})
}

fn acr(a: &Acr) -> Value {
    match a {
        Acr::Rgb([r, g, b]) => json!(format!("#{r:02x}{g:02x}{b:02x}")),
        Acr::Index(i) => json!(format!("index {i}")),
        Acr::Clear => json!("clear"),
        Acr::Invert => json!("invert"),
        Acr::Other(v) => json!(format!("other {v:#010x}")),
    }
}

pub fn wait(w: &Wait) -> Value {
    match w {
        Wait::None => json!({"wait": "none"}),
        Wait::UntilClick { .. } => json!({"wait": "until-click"}),
        Wait::UntilSound { .. } => json!({"wait": "until-sound"}),
        Wait::ForTime(t) => {
            json!({"wait": "for-time", "ticks": t, "seconds": f64::from(*t) / 60.0})
        }
        Wait::Other { wit, dts } => json!({"wait": "other", "raw": wit, "dts": dts}),
    }
}

pub fn wait_text(w: &Wait) -> String {
    match w {
        Wait::None => "none (clears a pause)".into(),
        Wait::UntilClick { .. } => "until click".into(),
        Wait::UntilSound { .. } => "until sounds end".into(),
        Wait::ForTime(t) => format!("for {:.2} s", f64::from(*t) / 60.0),
        Wait::Other { wit, .. } => format!("unknown wait {wit}"),
    }
}

fn hex(d: &[u8]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

fn scene_event(e: &SceneEvent) -> Value {
    let mut m = Map::new();
    m.insert("frame".into(), json!(e.frame));
    let (kind, rest) = match &e.kind {
        SceneEventKind::AddActor { chid, actor } => {
            ("add-actor", json!({"chid": chid, "actor_index": actor}))
        }
        SceneEventKind::Sound(s) => (
            "sound",
            json!({
                "volume": fx(s.volume),
                "sty": s.sty.name(),
                "sty_raw": s.sty.raw(),
                "looping": s.looping,
                "sounds": s.sounds.iter().map(|(chid, t)| json!({"chid": chid, "tag": tag(t)})).collect::<Vec<_>>(),
            }),
        ),
        SceneEventKind::AddTextBox { chid, text_box } => (
            "add-text-box",
            json!({"chid": chid, "text_box_index": text_box}),
        ),
        SceneEventKind::Camera(c) => ("camera", json!({"view": c})),
        SceneEventKind::Background(t) => ("background", json!({"tag": tag(t)})),
        SceneEventKind::Pause(w) => ("pause", wait(w)),
        SceneEventKind::Unknown { sevt, data } => {
            ("unknown", json!({"sevt": sevt, "data_hex": hex(data)}))
        }
    };
    m.insert("kind".into(), json!(kind));
    if let Value::Object(r) = rest {
        m.extend(r);
    }
    Value::Object(m)
}

fn actor_event(e: &ActorEvent) -> Value {
    let mut m = Map::new();
    m.insert("frame".into(), json!(e.frame));
    m.insert("rtel".into(), rtel(&e.rtel));
    m.insert("kind".into(), json!(e.kind.name()));
    m.insert("aet".into(), json!(e.kind.aet()));
    let rest = match &e.kind {
        ActorEventKind::Add { offset, rotation } => json!({
            "offset": xyz(offset),
            "rotation": rotation,
            "rotation_degrees": rotation.iter().map(|a| f64::from(*a) * 360.0 / 65536.0).collect::<Vec<_>>(),
        }),
        ActorEventKind::Action { anid, cel } => json!({"anid": anid, "cel": cel}),
        ActorEventKind::Costume {
            set,
            cmid,
            custom,
            tag: t,
        } => json!({"set": set, "cmid": cmid, "custom": custom, "tag": tag(t)}),
        ActorEventKind::RotateForward(mx) | ActorEventKind::RotateHold(mx) => {
            json!({"matrix": matrix(mx)})
        }
        ActorEventKind::Pull(p) => json!({"scale": xyz(p)}),
        ActorEventKind::Size(s) => json!({"size": fx(*s)}),
        ActorEventKind::Sound(s) => json!({
            "looping": s.looping,
            "queue": s.queue,
            "volume": fx(s.volume),
            "cel": s.cel,
            "motion_match": s.is_motion_match(),
            "sty": s.sty.name(),
            "sty_raw": s.sty.raw(),
            "no_sound": s.no_sound,
            "chid": s.chid,
            "tag": tag(&s.tag),
        }),
        ActorEventKind::Move(p) => json!({"offset": xyz(p)}),
        ActorEventKind::Freeze(f) => json!({"frozen": f}),
        ActorEventKind::Tweak(p) => json!({"position": xyz(p)}),
        ActorEventKind::Step(s) => {
            json!({"step": fx(*s), "template_steps": *s == mm_movie::file::DWR_NIL})
        }
        ActorEventKind::Remove => json!({}),
        ActorEventKind::Unknown { data, .. } => json!({"data_hex": hex(data)}),
    };
    if let Value::Object(r) = rest {
        m.extend(r);
    }
    Value::Object(m)
}

fn route_point(p: &RoutePoint) -> Value {
    json!({"x": fx(p.xyz.x), "y": fx(p.xyz.y), "z": fx(p.xyz.z), "dwr": fx(p.dwr)})
}

fn actor(a: &ActorFile) -> Value {
    json!({
        "chid": a.chid,
        "cno": a.cno.0,
        "arid": a.arid,
        "origin": xyz(&a.origin),
        "first_frame": a.first_frame,
        "last_frame": a.last_frame,
        "template": tag(&a.template),
        "route": a.route.iter().map(route_point).collect::<Vec<_>>(),
        "events": a.events.iter().map(actor_event).collect::<Vec<_>>(),
    })
}

fn slice_chars(s: &str, start: usize, end: usize) -> String {
    s.chars()
        .skip(start)
        .take(end.saturating_sub(start))
        .collect()
}

pub fn rich_text(t: &RichText) -> Value {
    json!({
        "plain": t.plain(),
        "default_font": t.default_font,
        "default_size": t.default_size,
        "default_width": t.default_width,
        "background": acr(&t.background),
        "runs": t.runs.iter().map(|r| json!({
            "start": r.start,
            "end": r.end,
            "text": slice_chars(&t.text, r.start, r.end).replace('\r', "\n"),
            "style": r.props.style,
            "bold": r.props.style & mm_movie::text::style::BOLD != 0,
            "italic": r.props.style & mm_movie::text::style::ITALIC != 0,
            "underline": r.props.style & mm_movie::text::style::UNDERLINE != 0,
            "font": r.props.font,
            "size": r.props.size,
            "offset": r.props.offset,
            "fore": acr(&r.props.fore),
            "back": acr(&r.props.back),
        })).collect::<Vec<_>>(),
        "paragraphs": t.paragraphs.iter().map(|p| json!({
            "start": p.start,
            "end": p.end,
            "justify": match p.props.justify { Justify::Left => "left", Justify::Right => "right", Justify::Center => "center" },
            "indent": p.props.indent,
            "tab": p.props.tab,
            "line_num": p.props.line_num,
            "line_extra": p.props.line_extra,
            "after_num": p.props.after_num,
            "after_extra": p.props.after_extra,
        })).collect::<Vec<_>>(),
        "unknown_sprms": t.unknown_sprms,
    })
}

fn text_box(t: &TextBoxFile) -> Value {
    json!({
        "chid": t.chid,
        "cno": t.cno.0,
        "first_frame": t.first_frame,
        "end_frame": if t.end_frame == mm_movie::file::NFRM_INVALID { Value::Null } else { json!(t.end_frame) },
        "rect": t.rect,
        "story": t.story,
        "text": rich_text(&t.text),
    })
}

fn scene(s: &SceneFile) -> Value {
    json!({
        "chid": s.chid,
        "cno": s.cno.0,
        "name": s.name,
        "first_frame": s.first_frame,
        "last_frame": s.last_frame,
        "frame_count": s.frame_count(),
        "transition": s.transition.name(),
        "thumbnail": s.thumbnail.map(|id| json!({"ctg": id.tag.to_string(), "cno": id.number.0})),
        "background": s.background().map(|t| tag(&t)),
        "start_events": s.start_events.iter().map(scene_event).collect::<Vec<_>>(),
        "frame_events": s.frame_events.iter().map(scene_event).collect::<Vec<_>>(),
        "actors": s.actors.iter().map(actor).collect::<Vec<_>>(),
        "text_boxes": s.text_boxes.iter().map(text_box).collect::<Vec<_>>(),
        "sounds": s.sounds.iter().map(|(chid, cno)| json!({"chid": chid, "cno": cno.0})).collect::<Vec<_>>(),
    })
}

pub fn sound_kind(k: Option<SoundKind>) -> Value {
    match k {
        None => Value::Null,
        Some(SoundKind::Wave {
            format,
            channels,
            rate,
        }) => json!({"type": "wave", "format": format, "channels": channels, "rate": rate}),
        Some(SoundKind::Midi) => json!({"type": "midi"}),
        Some(SoundKind::Other) => json!({"type": "other"}),
    }
}

fn movie_sound(s: &MovieSound) -> Value {
    json!({
        "cno": s.cno.0,
        "name": s.info.name,
        "sty": s.info.sty.name(),
        "default_volume": fx(s.info.default_volume),
        "invalid": s.info.invalid,
        "data": s.info.data.map(|id| json!({"ctg": id.tag.to_string(), "cno": id.number.0})),
        "kind": sound_kind(s.info.kind),
        "duration_ms": s.info.duration_ms,
    })
}

/// The whole movie.
pub fn movie_json(m: &MovieFile) -> Value {
    json!({
        "title": m.title,
        "cno": m.cno.0,
        "header": {
            "byte_order": format!("{:?}", m.header.order).to_lowercase(),
            "osk": m.header.osk,
            "version": m.header.version,
            "version_back": m.header.version_back,
        },
        "frame_count": m.frame_count(),
        "sources": m.sources.iter().map(|(sid, n)| json!({"sid": sid, "name": n})).collect::<Vec<_>>(),
        "roll_call": m.roll_call.iter().map(|r| json!({
            "name": r.name,
            "arid": r.arid,
            "ref_count": r.ref_count,
            "browser_flags": r.browser_flags,
            "template": tag(&r.template),
        })).collect::<Vec<_>>(),
        "scenes": m.scenes.iter().map(scene).collect::<Vec<_>>(),
        "sounds": m.sounds.iter().map(movie_sound).collect::<Vec<_>>(),
        "warnings": m.warnings.iter().map(|w| json!({"context": w.context, "message": w.message})).collect::<Vec<_>>(),
    })
}

fn scalar(v: &Value) -> Option<String> {
    match v {
        Value::Null => Some("-".into()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Number(n) => Some(n.to_string()),
        Value::String(s) => Some(
            if s.is_empty()
                || s.contains(['\n', '"', ':', '{', '}', ','])
                || s.starts_with(' ')
                || s.ends_with(' ')
            {
                format!("{s:?}")
            } else {
                s.clone()
            },
        ),
        Value::Array(a) if a.is_empty() => Some("[]".into()),
        Value::Object(o) if o.is_empty() => Some("{}".into()),
        _ => None,
    }
}

/// A short single-line form, for small objects/arrays of scalars.
fn inline(v: &Value) -> Option<String> {
    if let Some(s) = scalar(v) {
        return Some(s);
    }
    let s = match v {
        Value::Array(a) => {
            let parts: Option<Vec<String>> = a.iter().map(scalar).collect();
            format!("[{}]", parts?.join(", "))
        }
        Value::Object(o) => {
            let parts: Option<Vec<String>> = ordered(o)
                .into_iter()
                .map(|(k, v)| match v {
                    Value::Object(_) | Value::Array(_) => {
                        inline_small(v).map(|s| format!("{k}: {s}"))
                    }
                    _ => scalar(v).map(|s| format!("{k}: {s}")),
                })
                .collect();
            format!("{{{}}}", parts?.join(", "))
        }
        _ => return None,
    };
    (s.len() <= 110).then_some(s)
}

/// Nested containers inside an inline object must themselves be scalar-only.
fn inline_small(v: &Value) -> Option<String> {
    match v {
        Value::Array(a) => {
            let parts: Option<Vec<String>> = a.iter().map(scalar).collect();
            Some(format!("[{}]", parts?.join(", ")))
        }
        Value::Object(o) => {
            let parts: Option<Vec<String>> = ordered(o)
                .into_iter()
                .map(|(k, v)| scalar(v).map(|s| format!("{k}: {s}")))
                .collect();
            Some(format!("{{{}}}", parts?.join(", ")))
        }
        _ => scalar(v),
    }
}

/// Keys that identify an object come first (serde_json maps are sorted by key).
const FIRST: &[&str] = &[
    "title", "name", "kind", "chid", "sid", "ctg", "cno", "arid", "frame", "x", "y", "z", "start",
    "end", "text",
];

fn ordered(o: &Map<String, Value>) -> Vec<(&String, &Value)> {
    let mut v: Vec<(&String, &Value)> = o.iter().collect();
    v.sort_by_key(|(k, _)| FIRST.iter().position(|f| f == k).unwrap_or(FIRST.len()));
    v
}

/// An indented, YAML-like rendering of `v`.
pub fn write_text(out: &mut String, v: &Value, depth: usize) {
    let pad = "  ".repeat(depth);
    match v {
        Value::Object(o) => {
            // Short values first, then nested blocks.
            let mut entries = ordered(o);
            entries.sort_by_key(|(_, v)| inline(v).is_none());
            for (k, v) in entries {
                match inline(v) {
                    Some(s) => {
                        let _ = writeln!(out, "{pad}{k}: {s}");
                    }
                    None => {
                        let n = match v {
                            Value::Array(a) => format!(" ({})", a.len()),
                            _ => String::new(),
                        };
                        let _ = writeln!(out, "{pad}{k}:{n}");
                        write_text(out, v, depth + 1);
                    }
                }
            }
        }
        Value::Array(a) => {
            for (i, v) in a.iter().enumerate() {
                match inline(v) {
                    Some(s) => {
                        let _ = writeln!(out, "{pad}[{i}] {s}");
                    }
                    None => {
                        let _ = writeln!(out, "{pad}[{i}]");
                        write_text(out, v, depth + 1);
                    }
                }
            }
        }
        _ => {
            let _ = writeln!(out, "{pad}{}", scalar(v).unwrap_or_default());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_rendering() {
        let v = json!({"a": 1, "b": {"c": [1, 2], "d": "x y"}, "e": [{"f": 1.5}, {"g": {"h": [{"i": 1}]}}]});
        let mut s = String::new();
        write_text(&mut s, &v, 0);
        assert!(s.contains("a: 1\n"));
        assert!(s.contains("b: {c: [1, 2], d: x y}\n"));
        assert!(s.contains("[0] {f: 1.5}\n"));
        assert!(s.contains("[1]\n"));
    }

    #[test]
    fn fixed_point() {
        assert_eq!(fx(0x18000), json!(1.5));
        assert_eq!(fx(-0x10000), json!(-1.0));
    }
}

//! `info`: a readable summary of a movie, with or without its content.

use std::path::Path;
use std::sync::Arc;

use mm_content::{Library, Tag};
use mm_movie::load::show_tag;
use mm_movie::sound::SoundInfo;
use mm_movie::{
    ActorEventKind, Movie, MovieFile, PlayerOptions, SceneEventKind, SceneFile, SoundType,
};

use crate::{Res, dump, out};

/// First non-empty line of a text, shortened.
pub fn first_line(s: &str) -> String {
    let l = s
        .split(['\r', '\n'])
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let mut t: String = l.chars().take(60).collect();
    if l.chars().count() > 60 {
        t.push_str("...");
    }
    t
}

pub fn seconds(ms: f64) -> String {
    format!("{:.3} s", ms / 1000.0)
}

fn sound_desc(info: &SoundInfo) -> String {
    let kind = match info.kind {
        Some(mm_movie::sound::SoundKind::Wave {
            rate,
            channels,
            format,
        }) => {
            format!(
                "wave {} Hz {}{}",
                rate,
                if channels == 1 { "mono" } else { "stereo" },
                match format {
                    2 => " adpcm".to_string(),
                    0x31 => " gsm".to_string(),
                    0x55 => " mp3".to_string(),
                    1 => String::new(),
                    f => format!(" {}", mm_audio::wave::format_name(f)),
                }
            )
        }
        Some(mm_movie::sound::SoundKind::Midi) => "midi".into(),
        Some(mm_movie::sound::SoundKind::Other) => "other data".into(),
        None if info.invalid => "deleted".into(),
        None => "no sound".into(),
    };
    let dur = info
        .duration_ms
        .map(|d| format!(", {:.2} s", d / 1000.0))
        .unwrap_or_default();
    format!("\"{}\" ({}, {kind}{dur})", info.name, info.sty.name())
}

/// Describe the sound a sound event refers to.
fn describe_sound(
    mf: &MovieFile,
    movie: Option<&Movie>,
    si: usize,
    scene: &SceneFile,
    chid: u32,
    t: &Tag,
) -> String {
    if let Some(m) = movie {
        return match m.sound(si, chid, t) {
            Some(s) => format!("{} [{}]", sound_desc(&s.info), s.source),
            None => format!("{} (unresolved)", show_tag(t)),
        };
    }
    if t.sid == mm_content::SID_USE_CRF {
        // A user sound: the scene's MSND child with this chid.
        if let Some(cno) = scene.sounds.get(&chid)
            && let Some(s) = mf.sounds.iter().find(|s| s.cno == *cno)
        {
            return format!("{} [movie]", sound_desc(&s.info));
        }
        return format!("{} (user sound, missing)", show_tag(t));
    }
    show_tag(t)
}

/// A `.vmm`'s container: the expansions it carries and what became of them, and what it
/// names but does not carry.
fn vmm_info(v: &mm_movie::vmm::VmmInfo) {
    let carried = v.carried();
    out!(
        "v3DMM:    {} bytes before the movie, {carried} expansion{} carried ({} read)",
        v.prefix.len(),
        if carried == 1 { "" } else { "s" },
        v.read()
    );
    for p in &v.packages {
        let what = p
            .cfg
            .as_ref()
            .and_then(|c| c.content())
            .map(|c| format!(" [{c}]"))
            .unwrap_or_default();
        match &p.error {
            Some(e) => out!("  \"{}\"{what}: not read: {e}", p.name),
            None => out!("  \"{}\"{what}: {}", p.name, p.files.join(", ")),
        }
        for i in &p.ignored {
            out!("    left out: {i}");
        }
    }
    if !v.external.is_empty() {
        out!(
            "  not carried (installed separately): {}",
            v.external.join(", ")
        );
    }
    for w in &v.warnings {
        out!("  {w}");
    }
}

pub fn info(path: &Path, bytes: Vec<u8>, lib: Option<&Library>, no_lib: Option<&str>) -> Res<()> {
    let size = bytes.len();
    // A .vmm: the movie at its end, with the expansions it carries.
    let split = mm_movie::vmm::split(
        lib.unwrap_or(&Library::new()),
        bytes,
        &mm_movie::vmm::Limits::default(),
    )
    .map_err(|e| format!("{}: {e}", path.display()))?;
    let bytes = split.movie;
    let movie: Option<Arc<Movie>> = match lib {
        Some(l) => Some(Arc::new(
            Movie::load_bytes(split.library.as_ref().unwrap_or(l), bytes.clone())
                .map_err(|e| format!("{}: {e}", path.display()))?,
        )),
        None => None,
    };
    let owned;
    let mf: &MovieFile = match &movie {
        Some(m) => &m.data,
        None => {
            owned = MovieFile::from_bytes(bytes)
                .map_err(|e| format!("{}: {e}", path.display()))?
                .1;
            &owned
        }
    };
    out!("File:     {} ({size} bytes)", path.display());
    if let Some(v) = &split.vmm {
        vmm_info(v);
    }
    out!("Title:    {}", mf.title);
    out!(
        "Header:   version {} (back {}), {:?} byte order, osk {:#06x}",
        mf.header.version,
        mf.header.version_back,
        mf.header.order,
        mf.header.osk
    );
    if !mf.sources.is_empty() {
        let s: Vec<String> = mf
            .sources
            .iter()
            .map(|(sid, n)| format!("{n} (sid {sid})"))
            .collect();
        out!("Sources:  {}", s.join(", "));
    }
    match no_lib {
        Some(why) => {
            out!("Content:  not available, decode-only info:");
            for line in why.lines() {
                out!("  {line}");
            }
        }
        None => out!("Content:  resolved"),
    }
    out!(
        "Scenes:   {}, {} frames, {} stored sounds",
        mf.scenes.len(),
        mf.frame_count(),
        mf.sounds.len()
    );
    let timeline = movie.as_ref().map(|m| {
        let opts = PlayerOptions {
            measure: Arc::new(mm_movie::WindowsMeasure),
            ..PlayerOptions::default()
        };
        mm_movie::timeline(m.clone(), opts)
    });

    for (si, s) in mf.scenes.iter().enumerate() {
        out!("");
        out!("Scene {si} \"{}\"", s.name);
        let bg = match s.background() {
            Some(t) => {
                let name = movie
                    .as_ref()
                    .and_then(|m| m.scenes.get(si))
                    .and_then(|ls| ls.background.as_ref())
                    .map(|b| format!("\"{}\" ", b.background.name))
                    .unwrap_or_default();
                format!("{name}{}", show_tag(&t))
            }
            None => "none".into(),
        };
        out!("  background: {bg}");
        out!(
            "  frames:     {}..{} ({}), transition at end: {}",
            s.first_frame,
            s.last_frame,
            s.frame_count(),
            s.transition.name()
        );
        if let Some(tl) = timeline.as_ref().and_then(|t| t.scenes.get(si)) {
            out!(
                "  playback:   starts {}, lasts {}, {} frames shown, {} pictures, {} pauses",
                seconds(tl.start_ms),
                seconds(tl.duration_ms),
                tl.frames,
                tl.pictures,
                tl.pauses
            );
        }
        let cams: Vec<String> = s
            .start_events
            .iter()
            .filter_map(|e| match e.kind {
                SceneEventKind::Camera(c) => Some(format!("start: view {c}")),
                _ => None,
            })
            .chain(s.frame_events.iter().filter_map(|e| match e.kind {
                SceneEventKind::Camera(c) => Some(format!("frame {}: view {c}", e.frame)),
                _ => None,
            }))
            .collect();
        if !cams.is_empty() {
            out!("  camera:     {}", cams.join("; "));
        }
        if !s.actors.is_empty() {
            out!("  actors ({}):", s.actors.len());
        }
        for (ai, a) in s.actors.iter().enumerate() {
            let rc = mf.roll_call.iter().find(|r| r.arid == a.arid);
            let body = movie
                .as_ref()
                .and_then(|m| m.scenes.get(si))
                .and_then(|ls| ls.bodies.get(ai))
                .and_then(|b| b.as_ref());
            let template = match body {
                Some(b) => match &b.text {
                    Some(t) => format!("3-D text \"{}\"", t.text),
                    None => format!("\"{}\"", b.name()),
                },
                None if movie.is_some() => "(not loaded)".into(),
                None => rc.map(|r| format!("\"{}\"", r.name)).unwrap_or_default(),
            };
            let last = match a.last_frame {
                Some(l) => l.to_string(),
                None => movie
                    .as_ref()
                    .and_then(|m| mm_movie::play::computed_last_frame(m, si, ai))
                    .map(|l| format!("{l} (computed)"))
                    .unwrap_or_else(|| "?".into()),
            };
            out!(
                "    #{ai} arid {} {} [{}] frames {}..{}, {} events, {} route points",
                a.arid,
                template,
                show_tag(&a.template),
                a.first_frame,
                last,
                a.events.len(),
                a.route.len()
            );
        }
        if !s.text_boxes.is_empty() {
            out!("  text boxes ({}):", s.text_boxes.len());
        }
        for (ti, t) in s.text_boxes.iter().enumerate() {
            let end = if t.end_frame == mm_movie::file::NFRM_INVALID {
                "end".into()
            } else {
                (t.end_frame - 1).to_string()
            };
            out!(
                "    #{ti} {} frames {}..{} rect {:?} \"{}\"",
                if t.story { "story" } else { "credits" },
                t.first_frame,
                end,
                t.rect,
                first_line(&t.text.text)
            );
        }
        let mut sounds = Vec::new();
        for e in &s.frame_events {
            if let SceneEventKind::Sound(ss) = &e.kind {
                for (k, (chid, t)) in ss.sounds.iter().enumerate() {
                    sounds.push(format!(
                        "frame {}: {}{} vol {:.2}{}",
                        e.frame,
                        if k > 0 { "then " } else { "" },
                        describe_sound(mf, movie.as_deref(), si, s, *chid, t),
                        f64::from(ss.volume) / 65536.0,
                        if ss.looping { " loop" } else { "" }
                    ));
                }
            }
        }
        for a in &s.actors {
            for e in &a.events {
                if let ActorEventKind::Sound(snd) = &e.kind {
                    let what = if snd.no_sound {
                        format!("silence {} sounds", snd.sty.name())
                    } else {
                        describe_sound(mf, movie.as_deref(), si, s, snd.chid, &snd.tag)
                    };
                    let mut flags = String::new();
                    if snd.looping {
                        flags.push_str(" loop");
                    }
                    if snd.queue {
                        flags.push_str(" queued");
                    }
                    if snd.is_motion_match() {
                        flags.push_str(&format!(" motion-match cel {}", snd.cel));
                    }
                    sounds.push(format!(
                        "actor {} frame {}: {what} vol {:.2}{flags}",
                        a.arid,
                        e.frame,
                        f64::from(snd.volume) / 65536.0
                    ));
                }
            }
        }
        if !sounds.is_empty() {
            out!("  sounds ({}):", sounds.len());
            for l in sounds {
                out!("    {l}");
            }
        }
        let pauses: Vec<String> = s
            .frame_events
            .iter()
            .filter_map(|e| match &e.kind {
                SceneEventKind::Pause(w) => {
                    Some(format!("frame {}: {}", e.frame, dump::wait_text(w)))
                }
                _ => None,
            })
            .collect();
        if !pauses.is_empty() {
            out!("  pauses:     {}", pauses.join("; "));
        }
    }

    out!("");
    out!("Roll call ({}):", mf.roll_call.len());
    for r in &mf.roll_call {
        out!(
            "  arid {:3} \"{}\" template {} in {} scene(s){}",
            r.arid,
            r.name,
            show_tag(&r.template),
            r.ref_count,
            if r.browser_flags != 0 {
                format!(", flags {:#x}", r.browser_flags)
            } else {
                String::new()
            }
        );
    }
    let user: Vec<_> = mf
        .sounds
        .iter()
        .filter(|s| s.info.sty != SoundType::None || !s.info.is_silent())
        .collect();
    if !user.is_empty() {
        out!("");
        out!("Sounds stored in the movie ({}):", user.len());
        for s in user {
            out!("  MSND {:#x} {}", s.cno.0, sound_desc(&s.info));
        }
    }
    let mut warned = false;
    let mut warn = |s: String| {
        if !warned {
            out!("");
            out!("Warnings:");
            warned = true;
        }
        out!("  {s}");
    };
    for w in &mf.warnings {
        warn(format!("decode: {w}"));
    }
    if let Some(m) = &movie {
        for w in &m.warnings {
            warn(format!("load: {w}"));
        }
    }
    if let Some(t) = &timeline {
        for w in &t.warnings {
            warn(format!("play: {w}"));
        }
    }
    out!("");
    match &timeline {
        Some(t) => out!(
            "Timeline: {} total, {} pictures, {} sound cues (click pauses {})",
            seconds(t.duration_ms),
            t.pictures,
            t.sounds,
            seconds(PlayerOptions::default().click_pause_ms)
        ),
        None => out!("Timeline: needs the content (see --content in --help)"),
    }
    Ok(())
}

//! Playing a movie into a picture sequence (shared by `render` and `video`), the PNG +
//! ffconcat output, `events.txt` and the extracted sounds.
//!
//! Selection: `--scene N` keeps the pictures of scene N, narrowed by `--from/--to` to
//! scene frame numbers (nfrm, inclusive). Without `--scene`, `--from/--to` are movie-wide
//! picture indices (`FrameState::index`, 0-based, inclusive; see `info`'s picture
//! count). Every picture keeps its played duration; if the first selected picture comes
//! in with a transition, it transitions from black.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use mm_image::RgbaImage;
use mm_movie::load::show_tag;
use mm_movie::play::sound::SoundCue;
use mm_movie::render::{FrameRenderer, Mode, RenderSettings, same_image, transition_frame};
use mm_movie::sound::SoundKind;
use mm_movie::{FrameState, Movie, Player, PlayerOptions, ShotKind, Transition};

use crate::info::{first_line, seconds};
use crate::{ModeArg, RenderArgs, Res, out};

/// Most pictures a movie may play (about 46 hours at 6 frames a second).
pub const MAX_PICTURES: usize = 1_000_000;

/// What will be played: every picture of the movie (timed without posing) and the
/// selected span.
pub struct Plan {
    /// Every picture, without its actors (the plan needs times, sounds, text boxes and
    /// pauses; [`play`] plays the selection again, posed).
    pub all: Vec<FrameState>,
    pub first: usize,
    pub last: usize,
    /// Movie time of the first selected picture.
    pub w0: f64,
    /// Sum of the selected pictures' durations.
    pub total_ms: f64,
    pub opts: PlayerOptions,
}

impl Plan {
    pub fn selected(&self) -> &[FrameState] {
        &self.all[self.first..=self.last]
    }
    /// Movie time where the selection ends.
    pub fn w1(&self) -> f64 {
        self.w0 + self.total_ms
    }
}

pub fn player_options(args: &RenderArgs) -> Res<PlayerOptions> {
    if !args.click_pause.is_finite() || !(0.0..=3600.0).contains(&args.click_pause) {
        return Err(format!(
            "--click-pause {}: must be between 0 and 3600 seconds",
            args.click_pause
        ));
    }
    Ok(PlayerOptions {
        click_pause_ms: args.click_pause * 1000.0,
        measure: Arc::new(mm_movie::WindowsMeasure),
        pose: true,
    })
}

pub fn plan(movie: &Arc<Movie>, args: &RenderArgs) -> Res<Plan> {
    let opts = player_options(args)?;
    if let Some(s) = args.scene
        && s >= movie.data.scenes.len()
    {
        return Err(format!(
            "--scene {s}: the movie has {} scene(s) (0-based)",
            movie.data.scenes.len()
        ));
    }
    if let (Some(f), Some(t)) = (args.from, args.to)
        && f > t
    {
        return Err(format!("--from {f} is after --to {t}"));
    }
    let mut quick = opts.clone();
    quick.pose = false;
    let mut all: Vec<FrameState> = Vec::new();
    for mut f in Player::new(movie.clone(), quick) {
        if all.len() >= MAX_PICTURES {
            return Err(format!(
                "the movie plays more than {MAX_PICTURES} pictures; refusing to plan it"
            ));
        }
        // Keep each record small: the actors (one entry per actor on stage, with its
        // body) are not needed here.
        f.actors = Vec::new();
        f.text_boxes.shrink_to_fit();
        f.sounds_started.shrink_to_fit();
        f.sounds_stopped.shrink_to_fit();
        all.push(f);
    }
    let from = args.from.unwrap_or(i64::MIN);
    let to = args.to.unwrap_or(i64::MAX);
    let sel = |i: usize, f: &FrameState| match args.scene {
        Some(s) => f.scene == s && (from..=to).contains(&i64::from(f.frame)),
        None => (from..=to).contains(&(i as i64)),
    };
    let first = all.iter().enumerate().position(|(i, f)| sel(i, f));
    let last = all.iter().enumerate().rposition(|(i, f)| sel(i, f));
    let (Some(first), Some(last)) = (first, last) else {
        return Err(format!(
            "nothing selected (the movie plays {} pictures)",
            all.len()
        ));
    };
    let w0 = all[first].time_ms;
    let total_ms = all[first..=last].iter().map(FrameState::duration_ms).sum();
    Ok(Plan {
        all,
        first,
        last,
        w0,
        total_ms,
        opts,
    })
}

/// Receives the final pictures, each with its output time span in ms.
pub trait PictureSink {
    fn picture(&mut self, img: &RgbaImage, start_ms: f64, end_ms: f64) -> Res<()>;
}

/// Merges identical consecutive pictures and drops pictures that are never shown.
struct Coalescer<'a> {
    sink: &'a mut dyn PictureSink,
    pending: Option<(RgbaImage, f64, f64)>,
    t: f64,
    written: u64,
}

impl Coalescer<'_> {
    fn push(&mut self, img: RgbaImage, dur: f64) -> Res<()> {
        let start = self.t;
        self.t += dur.max(0.0);
        if let Some(p) = &mut self.pending
            && same_image(&p.0, &img)
        {
            p.2 = self.t;
            return Ok(());
        }
        if let Some(p) = self.pending.take()
            && p.2 > p.1
        {
            self.sink.picture(&p.0, p.1, p.2)?;
            self.written += 1;
        }
        self.pending = Some((img, start, self.t));
        Ok(())
    }

    fn finish(&mut self) -> Res<()> {
        if let Some(p) = self.pending.take()
            && (p.2 > p.1 || self.written == 0)
        {
            self.sink.picture(&p.0, p.1, p.2)?;
            self.written += 1;
        }
        Ok(())
    }
}

pub fn settings(args: &RenderArgs) -> RenderSettings {
    RenderSettings {
        scale: args.scale,
        mode: match args.mode {
            ModeArg::Faithful => Mode::Faithful,
            ModeArg::Smooth => Mode::Smooth,
        },
        supersample: args.supersample,
        text: !args.no_text,
        ..RenderSettings::default()
    }
}

pub struct PlayStats {
    /// Pictures given to the sink.
    pub written: u64,
    /// Movie pictures played.
    pub played: u64,
    /// Transition pictures synthesized.
    pub transition_steps: u64,
    pub render_errors: Vec<String>,
    pub warnings: Vec<String>,
}

fn black(w: u32, h: u32) -> RgbaImage {
    let mut img = RgbaImage {
        width: w,
        height: h,
        rgba: vec![0; (w as usize) * (h as usize) * 4],
    };
    for p in img.rgba.as_chunks_mut::<4>().0 {
        p[3] = 255;
    }
    img
}

/// Play the selected pictures, posed, render them and feed `sink`.
pub fn play(
    movie: &Arc<Movie>,
    plan: &Plan,
    settings: RenderSettings,
    transition_fps: f64,
    sink: &mut dyn PictureSink,
    mut progress: impl FnMut(u64, u64),
) -> Res<PlayStats> {
    let mut renderer = FrameRenderer::new(movie.clone(), settings).map_err(|e| e.to_string())?;
    let (w, h) = renderer.size();
    let mut player = Player::new(movie.clone(), plan.opts.clone());
    let first_state = &plan.all[plan.first];
    // Every picture comes posed, text and scroll pictures included.
    let mut next = player.seek_picture(first_state.index);
    let mut co = Coalescer {
        sink,
        pending: None,
        t: 0.0,
        written: 0,
    };
    let mut prev: Option<RgbaImage> = None;
    let mut played = 0u64;
    let mut steps = 0u64;
    let total = (plan.last - plan.first + 1) as u64;
    while let Some(f) = next.take() {
        crate::proc::check_interrupt()?;
        let idx = f.index as usize;
        if idx > plan.last {
            break;
        }
        if idx >= plan.first {
            let img = renderer.render(&f);
            if let Some(t) = f.transition
                && t.duration_ms > 0.0
            {
                match t.kind {
                    Transition::Dissolve | Transition::FadeToBlack | Transition::FadeToWhite => {
                        let from = prev.clone().unwrap_or_else(|| black(w, h));
                        let n = ((t.duration_ms / 1000.0 * transition_fps).round() as u64)
                            .clamp(1, 100_000);
                        for i in 1..=n {
                            let p = i as f32 / n as f32;
                            co.push(
                                transition_frame(&from, &img, t.kind, p),
                                t.duration_ms / n as f64,
                            )?;
                        }
                        steps += n;
                    }
                    Transition::Black => co.push(black(w, h), t.duration_ms)?,
                    _ => co.push(img.clone(), t.duration_ms)?,
                }
            }
            co.push(img.clone(), f.hold_ms)?;
            prev = Some(img);
            played += 1;
            progress(played, total);
        }
        next = player.next_frame();
    }
    co.finish()?;
    if played != total {
        return Err(format!(
            "playback diverged: rendered {played} of {total} selected pictures"
        ));
    }
    Ok(PlayStats {
        written: co.written,
        played,
        transition_steps: steps,
        render_errors: renderer.errors.clone(),
        warnings: player.warnings().to_vec(),
    })
}

/// A sound cue clipped to the selection, in output time.
pub struct CueSpan {
    pub cue: SoundCue,
    /// Output-relative start and end (ms).
    pub start: f64,
    pub end: f64,
    /// Where in the sound playback starts (ms), past one loop for looping sounds.
    pub offset_ms: f64,
}

/// The sound cues that are heard during the selection (including ones started before it).
pub fn cue_spans(plan: &Plan) -> Vec<CueSpan> {
    let mut stops: HashMap<u64, f64> = HashMap::new();
    for f in &plan.all {
        for s in &f.sounds_stopped {
            stops.entry(s.id).or_insert(s.at_ms);
        }
    }
    let (w0, w1) = (plan.w0, plan.w1());
    let mut v = Vec::new();
    for f in &plan.all[..=plan.last] {
        for c in &f.sounds_started {
            let stop = stops.get(&c.id).copied();
            let natural = c.end_ms.unwrap_or(f64::INFINITY);
            let end = natural.min(stop.unwrap_or(f64::INFINITY)).min(w1);
            let start = c.start_ms.max(w0);
            if end <= start {
                continue;
            }
            v.push(CueSpan {
                offset_ms: c.offset_ms + (start - c.start_ms),
                start: start - w0,
                end: end - w0,
                cue: c.clone(),
            });
        }
    }
    v
}

/// A sound written to `sounds/`.
pub struct SoundFile {
    /// The raw data as stored (WAVE as .wav, MIDS as .mids).
    pub raw: PathBuf,
    /// For MIDS: the converted standard MIDI file.
    pub smf: Option<PathBuf>,
    /// For MIDS: the standard MIDI file synthesized to WAVE (`video`, with FluidSynth).
    pub synth: Option<PathBuf>,
    pub wave: bool,
    pub name: String,
}

fn sanitize(s: &str) -> String {
    let t: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    if t.is_empty() { "sound".into() } else { t }
}

pub fn sound_key(c: &SoundCue) -> String {
    format!("{}|{}", c.sound.source, show_tag(&c.sound.tag))
}

/// Write the sounds of `spans` to `dir` and an index `dir/../sounds.tsv`-style table at
/// `tsv`. Returns the files by [`sound_key`].
pub fn write_sounds(spans: &[CueSpan], dir: &Path, tsv: &Path) -> Res<BTreeMap<String, SoundFile>> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut files: BTreeMap<String, SoundFile> = BTreeMap::new();
    let mut order: Vec<String> = Vec::new();
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut table =
        String::from("file\tmidi_file\tname\ttype\tformat\tduration_ms\tsource\ttag\tcues\n");
    let mut rows: Vec<String> = Vec::new();
    for s in spans {
        let key = sound_key(&s.cue);
        *counts.entry(key.clone()).or_default() += 1;
        if files.contains_key(&key) {
            continue;
        }
        let info = &s.cue.sound.info;
        let Some(data) = s.cue.sound.data() else {
            continue;
        };
        let n = order.len();
        let (ext, wave) = match info.kind {
            Some(SoundKind::Wave { .. }) => ("wav", true),
            Some(SoundKind::Midi) => ("mids", false),
            _ => ("bin", false),
        };
        let base = format!("{n:03}-{}", sanitize(&info.name));
        let raw = dir.join(format!("{base}.{ext}"));
        std::fs::write(&raw, &data).map_err(|e| format!("{}: {e}", raw.display()))?;
        let smf = if matches!(info.kind, Some(SoundKind::Midi)) {
            let (smf, _) = mm_audio::mids::to_smf(&data);
            let p = dir.join(format!("{base}.mid"));
            std::fs::write(&p, smf).map_err(|e| format!("{}: {e}", p.display()))?;
            Some(p)
        } else {
            None
        };
        let format = match info.kind {
            Some(SoundKind::Wave {
                format,
                channels,
                rate,
            }) => format!("wave fmt {format} {channels}ch {rate}Hz"),
            Some(SoundKind::Midi) => "kauai midi stream".into(),
            _ => "unknown".into(),
        };
        let fname = |p: &Path| {
            p.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        rows.push(format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t",
            fname(&raw),
            smf.as_deref().map(fname).unwrap_or_default(),
            info.name.replace(['\t', '\n', '\r'], " "),
            info.sty.name(),
            format,
            info.duration_ms
                .map(|d| format!("{d:.1}"))
                .unwrap_or_default(),
            s.cue.sound.source,
            show_tag(&s.cue.sound.tag),
        ));
        order.push(key.clone());
        files.insert(
            key,
            SoundFile {
                raw,
                smf,
                synth: None,
                wave,
                name: info.name.clone(),
            },
        );
    }
    for (row, key) in rows.iter().zip(&order) {
        let _ = writeln!(table, "{row}{}", counts.get(key).copied().unwrap_or(0));
    }
    std::fs::write(tsv, table).map_err(|e| format!("{}: {e}", tsv.display()))?;
    Ok(files)
}

fn t(ms: f64) -> String {
    format!("{:10.3}", ms / 1000.0)
}

/// The `events.txt` report: transitions, pauses, sound cues, text boxes, in output time.
pub fn events_text(movie: &Movie, plan: &Plan, spans: &[CueSpan]) -> String {
    let mut s = String::new();
    let w0 = plan.w0;
    let _ = writeln!(s, "# {}: events of the selected pictures", movie.title());
    let _ = writeln!(
        s,
        "# times in seconds from the start of the output (movie time {:.3} s); total {:.3} s",
        w0 / 1000.0,
        plan.total_ms / 1000.0
    );
    let _ = writeln!(s, "#");
    let span_of: HashMap<u64, &CueSpan> = spans.iter().map(|c| (c.cue.id, c)).collect();
    let cue_line = |c: &SoundCue| {
        let info = &c.sound.info;
        let kind = match info.kind {
            Some(SoundKind::Wave { .. }) => "wave",
            Some(SoundKind::Midi) => "midi",
            _ if c.sound.info.is_silent() => "silent",
            _ => "other",
        };
        let until = match span_of.get(&c.id) {
            Some(sp) => format!("{} s", t(sp.end).trim()),
            None => "-".into(),
        };
        format!(
            "sound #{} start \"{}\" ({}, {kind}) until {until}, volume {:.2}{}{}{}",
            c.id,
            info.name,
            info.sty.name(),
            c.volume,
            if c.looping { ", loop" } else { "" },
            if c.offset_ms > 0.0 {
                format!(", from {:.3} s into it", c.offset_ms / 1000.0)
            } else {
                String::new()
            },
            if c.sound.source == mm_movie::Source::Movie {
                ", user sound"
            } else {
                ""
            }
        )
    };
    // Sounds still playing when the selection starts.
    for sp in spans.iter().filter(|sp| sp.cue.start_ms < w0) {
        let _ = writeln!(
            s,
            "{}  (already playing) {}",
            t(0.0),
            cue_line(&sp.cue).replacen(
                " start ",
                &format!(
                    " playing since movie time {:.3} s, ",
                    sp.cue.start_ms / 1000.0
                ),
                1
            )
        );
    }
    let mut boxes: Vec<(usize, usize)> = Vec::new();
    let mut scene: Option<usize> = None;
    for f in plan.selected() {
        let at = |ms: f64| t(ms - w0);
        let tag = format!("s{} f{:<4}", f.scene, f.frame);
        if scene != Some(f.scene) {
            scene = Some(f.scene);
            let name = movie
                .data
                .scenes
                .get(f.scene)
                .map(|s| s.name.as_str())
                .unwrap_or("");
            let _ = writeln!(
                s,
                "{}  {tag} scene {} \"{name}\" begins",
                at(f.time_ms),
                f.scene
            );
        }
        if let Some(tr) = f.transition {
            let _ = writeln!(
                s,
                "{}  {tag} transition {} {:.3} s",
                at(f.time_ms),
                tr.kind.name(),
                tr.duration_ms / 1000.0
            );
        }
        let now: Vec<(usize, usize)> = f.text_boxes.iter().map(|b| (f.scene, b.index)).collect();
        for b in &now {
            if !boxes.contains(b) {
                let text = movie
                    .data
                    .scenes
                    .get(b.0)
                    .and_then(|s| s.text_boxes.get(b.1))
                    .map(|tb| (tb.story, first_line(&tb.text.text)));
                let (story, line) = text.unwrap_or((true, String::new()));
                let _ = writeln!(
                    s,
                    "{}  {tag} text box #{} ({}) appears: \"{line}\"",
                    at(f.shown_ms()),
                    b.1,
                    if story { "story" } else { "credits" }
                );
            }
        }
        for b in &boxes {
            if !now.contains(b) {
                let _ = writeln!(
                    s,
                    "{}  {tag} text box #{} disappears",
                    at(f.shown_ms()),
                    b.1
                );
            }
        }
        if let ShotKind::Scroll { step } = f.kind
            && step == 1
        {
            let _ = writeln!(s, "{}  {tag} credits start scrolling", at(f.time_ms));
        }
        boxes = now;
        for c in &f.sounds_started {
            let _ = writeln!(s, "{}  {tag} {}", at(c.start_ms), cue_line(c));
        }
        for st in &f.sounds_stopped {
            if st.at_ms >= w0 && st.at_ms <= plan.w1() {
                let _ = writeln!(s, "{}  {tag} sound #{} stopped", at(st.at_ms), st.id);
            }
        }
        if let Some(p) = f.pause {
            let _ = writeln!(
                s,
                "{}  {tag} pause {} ({:.3} s)",
                at(f.shown_ms()),
                crate::dump::wait_text(&p.wait),
                p.duration_ms / 1000.0
            );
        }
        if let Some(fo) = f.fade_out {
            let _ = writeln!(
                s,
                "{}  {tag} sound fades out over {:.3} s",
                at(fo.start_ms),
                fo.duration_ms / 1000.0
            );
        }
        if f.last {
            let _ = writeln!(s, "{}  {tag} end of movie", at(f.time_ms + f.duration_ms()));
        }
    }
    let _ = writeln!(s, "{}  end of output", t(plan.total_ms));
    s
}

/// Writes PNGs and collects the ffconcat timeline.
struct PngSink {
    dir: PathBuf,
    lines: String,
    n: u64,
    last_name: Option<String>,
}

/// Exact microsecond boundaries, so durations add up to the rounded total.
pub fn us(ms: f64) -> i64 {
    (ms * 1000.0).round() as i64
}

impl PictureSink for PngSink {
    fn picture(&mut self, img: &RgbaImage, start: f64, end: f64) -> Res<()> {
        let name = format!("f{:06}.png", self.n);
        let path = self.dir.join("frames").join(&name);
        mm_image::png::save_rgba(&path, img).map_err(|e| format!("{}: {e}", path.display()))?;
        let d = us(end) - us(start);
        let _ = writeln!(
            self.lines,
            "file 'frames/{name}'\nduration {}.{:06}",
            d / 1_000_000,
            d % 1_000_000
        );
        self.n += 1;
        self.last_name = Some(name);
        Ok(())
    }
}

pub fn progress_printer(label: &'static str) -> impl FnMut(u64, u64) {
    let start = Instant::now();
    let mut last = Instant::now();
    move |done, total| {
        if last.elapsed().as_secs_f64() >= 2.0 || done == total {
            last = Instant::now();
            eprint!(
                "\r{label}: {done}/{total} pictures ({:.0} s)   ",
                start.elapsed().as_secs_f64()
            );
            if done == total {
                eprintln!();
            }
        }
    }
}

pub fn report_play(stats: &PlayStats) {
    for e in &stats.render_errors {
        eprintln!("mmmovie: render: {e}");
    }
    for w in &stats.warnings {
        eprintln!("mmmovie: play: {w}");
    }
}

pub fn render_cmd(movie: Arc<Movie>, args: &RenderArgs, out_dir: &Path) -> Res<()> {
    let started = Instant::now();
    let plan = plan(&movie, args)?;
    let frames = out_dir.join("frames");
    std::fs::create_dir_all(&frames).map_err(|e| format!("{}: {e}", frames.display()))?;
    // Remove frames of an earlier run so the directory matches the timeline.
    if let Ok(rd) = std::fs::read_dir(&frames) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n.len() == 11 && n.starts_with('f') && n.ends_with(".png") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    let spans = cue_spans(&plan);
    let files = write_sounds(&spans, &out_dir.join("sounds"), &out_dir.join("sounds.tsv"))?;
    let ev = out_dir.join("events.txt");
    std::fs::write(&ev, events_text(&movie, &plan, &spans))
        .map_err(|e| format!("{}: {e}", ev.display()))?;

    let mut sink = PngSink {
        dir: out_dir.to_path_buf(),
        lines: String::from("ffconcat version 1.0\n"),
        n: 0,
        last_name: None,
    };
    let stats = play(
        &movie,
        &plan,
        settings(args),
        args.transition_fps.unwrap_or(15.0).clamp(1.0, 240.0),
        &mut sink,
        progress_printer("render"),
    )?;
    report_play(&stats);
    if let Some(n) = &sink.last_name {
        let _ = writeln!(sink.lines, "file 'frames/{n}'");
    }
    let tl = out_dir.join("timeline.ffconcat");
    std::fs::write(&tl, &sink.lines).map_err(|e| format!("{}: {e}", tl.display()))?;
    let midi = files.values().filter(|f| f.smf.is_some()).count();
    out!(
        "{}: {} pictures played ({} transition steps), {} PNG frames written to {}",
        movie.title(),
        stats.played,
        stats.transition_steps,
        stats.written,
        frames.display()
    );
    out!(
        "duration {} ({:.6} s in {}), {} sound cues, {} sound files ({} MIDI also as .mid)",
        seconds(plan.total_ms),
        us(plan.total_ms) as f64 / 1e6,
        tl.display(),
        spans.len(),
        files.len(),
        midi
    );
    out!("took {:.1} s", started.elapsed().as_secs_f64());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Collect(Vec<(u8, f64, f64)>);
    impl PictureSink for Collect {
        fn picture(&mut self, img: &RgbaImage, s: f64, e: f64) -> Res<()> {
            self.0.push((img.rgba[0], s, e));
            Ok(())
        }
    }

    fn img(v: u8) -> RgbaImage {
        RgbaImage {
            width: 1,
            height: 1,
            rgba: vec![v, 0, 0, 255],
        }
    }

    #[test]
    fn coalesces_and_drops_unseen() {
        let mut c = Collect(Vec::new());
        let mut co = Coalescer {
            sink: &mut c,
            pending: None,
            t: 0.0,
            written: 0,
        };
        co.push(img(1), 100.0).unwrap();
        co.push(img(1), 50.0).unwrap();
        co.push(img(2), 0.0).unwrap(); // never shown
        co.push(img(3), 10.0).unwrap();
        co.finish().unwrap();
        assert_eq!(c.0, vec![(1, 0.0, 150.0), (3, 150.0, 160.0)]);
    }

    #[test]
    fn exact_microseconds() {
        // Thirds of a frame add up exactly.
        let mut sum = 0;
        let mut t0 = 0.0;
        for _ in 0..300 {
            let t1 = t0 + 1000.0 / 6.0;
            sum += us(t1) - us(t0);
            t0 = t1;
        }
        assert_eq!(sum, us(t0));
    }
}

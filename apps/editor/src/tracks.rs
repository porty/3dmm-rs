//! What the timeline shows of the scene at the cursor: each actor's spans with the names of
//! its actions, the sounds and the text boxes, with those that overlap on rows of their own.
//! Worked out once for each state of the document (`mm_movie::scene_tracks`), not for each
//! picture; and the loudness of the sounds that are waves, once for each sound.

use std::collections::HashMap;
use std::rc::Rc;

use mm_movie::{SceneTracks, SoundSpan, scene_tracks};

use super::*;

/// Loudness values kept for a second of a wave.
pub const PEAKS_PER_S: f32 = 60.0;
/// Sounds or text boxes that overlap get rows of their own, up to this many.
const MOST_LANES: usize = 4;

/// An actor's row.
pub struct ActorRow {
    pub arid: i32,
    /// For each span of its track, the action's name.
    pub labels: Vec<String>,
}

/// A sound on the timeline.
pub struct SoundItem {
    pub span: SoundSpan,
    pub name: String,
    /// Which of the sounds' rows it is on.
    pub lane: usize,
}

/// A text box on the timeline.
pub struct TextItem {
    /// Its index in the scene.
    pub tbox: usize,
    pub label: String,
    pub first: i32,
    pub last: i32,
    pub lane: usize,
}

/// A scene's rows.
#[derive(Default)]
pub struct Rows {
    /// The scene's last frame.
    pub last: i32,
    pub tracks: SceneTracks,
    /// As `tracks.actors`.
    pub actors: Vec<ActorRow>,
    pub sounds: Vec<SoundItem>,
    pub texts: Vec<TextItem>,
}

impl Rows {
    pub fn sound_lanes(&self) -> usize {
        self.sounds.iter().map(|s| s.lane + 1).max().unwrap_or(0)
    }

    pub fn text_lanes(&self) -> usize {
        self.texts.iter().map(|t| t.lane + 1).max().unwrap_or(0)
    }
}

/// What the timeline keeps.
#[derive(Default)]
pub struct Cache {
    /// Of the document's generation and the scene.
    rows: Option<((u64, usize), Rc<Rows>)>,
    /// Those of a walk that isn't in the movie yet, for its live picture and the scene.
    live: Option<((u64, usize), Rc<Rows>)>,
    /// How often the movie's were worked out (for the tests).
    pub made: u32,
    /// By sound: its loudness, 0 to 1, [`PEAKS_PER_S`] to a second; none for music in notes
    /// (MIDI) and what can't be read.
    waves: HashMap<Tag, Option<Rc<Vec<f32>>>>,
}

impl Cache {
    /// The movie or the content is another one.
    pub fn clear(&mut self) {
        self.rows = None;
        self.live = None;
        self.waves.clear();
    }

    pub fn wave(&self, tag: &Tag) -> Option<Rc<Vec<f32>>> {
        self.waves.get(tag).cloned().flatten()
    }

    pub fn waves_known(&self) -> usize {
        self.waves.len()
    }
}

/// An action's name without the mark the Studio's templates have on actions that loop.
pub fn plain_name(name: &str) -> &str {
    let n = name.trim();
    n.strip_suffix('*').map_or(n, str::trim_end)
}

/// Puts spans `(first, last)` on as few lanes as they fit without overlapping; what is left
/// over goes on the last one.
pub fn lanes(spans: impl IntoIterator<Item = (i32, i32)>) -> Vec<usize> {
    let mut ends: Vec<i32> = Vec::new();
    spans
        .into_iter()
        .map(|(first, last)| {
            let free = ends.iter().position(|&e| e < first);
            let i = match free {
                Some(i) => i,
                None if ends.len() < MOST_LANES => {
                    ends.push(last);
                    ends.len() - 1
                }
                None => MOST_LANES - 1,
            };
            ends[i] = ends[i].max(last);
            i
        })
        .collect()
}

/// The loudness of `pcm` over time.
fn peaks(pcm: &mm_audio::wave::Pcm) -> Vec<f32> {
    let n = ((pcm.rate as f32 / PEAKS_PER_S) as usize).max(1);
    pcm.samples
        .chunks(n)
        .map(|c| c.iter().fold(0.0f32, |m, s| m.max(s.abs())).min(1.0))
        .collect()
}

impl Studio {
    /// The rows of the scene at the cursor, as of the preview.
    pub(crate) fn rows(&self) -> Option<Rc<Rows>> {
        let scene = self.cursor().scene?;
        let p = self.preview.as_ref()?;
        let key = (p.generation, scene);
        let mut cache = self.timeline_cache.borrow_mut();
        if let Some((k, rows)) = &cache.rows
            && *k == key
        {
            return Some(rows.clone());
        }
        let rows = Rc::new(self.make_rows(&p.movie, scene)?);
        cache.rows = Some((key, rows.clone()));
        cache.made += 1;
        Some(rows)
    }

    /// The movie as it would be with the walk being recorded (or clicked), and what tells it
    /// from others.
    fn live_movie(&self) -> Option<(u64, &Arc<mm_movie::Movie>)> {
        if self.recording().is_some() {
            let p = &self.scratch.as_ref()?.preview;
            return Some((p.generation, &p.movie));
        }
        let p = self.points.as_ref().filter(|p| p.end.is_some())?;
        p.live.as_ref().map(|l| (l.generation, &l.movie))
    }

    pub(crate) fn live_key(&self) -> Option<u64> {
        self.live_movie().map(|m| m.0)
    }

    /// The rows of the scene as it would be if the walk being recorded ended now.
    pub(crate) fn live_rows(&self) -> Option<Rc<Rows>> {
        let scene = self.cursor().scene?;
        let (generation, movie) = self.live_movie()?;
        let key = (generation, scene);
        let mut cache = self.timeline_cache.borrow_mut();
        if let Some((k, rows)) = &cache.live
            && *k == key
        {
            return Some(rows.clone());
        }
        let rows = Rc::new(self.make_rows(movie, scene)?);
        cache.live = Some((key, rows.clone()));
        Some(rows)
    }

    fn make_rows(&self, movie: &Arc<mm_movie::Movie>, scene: usize) -> Option<Rows> {
        let file = movie.data.scenes.get(scene)?;
        let mut tracks = scene_tracks(movie, scene);
        // One put on the stage later comes below the others, whatever the file's order.
        tracks.actors.sort_by_key(|a| a.arid);
        let bodies = &movie.scenes.get(scene)?.bodies;
        let actors = tracks
            .actors
            .iter()
            .map(|a| {
                let body = bodies.get(a.index).and_then(|b| b.as_ref());
                let name = |action: i32| {
                    let i = usize::try_from(action).ok()?;
                    Some(plain_name(&body?.template.actions.get(i)?.name).to_string())
                };
                ActorRow {
                    arid: a.arid,
                    labels: (a.spans.iter())
                        .map(|s| name(s.action).unwrap_or_else(|| "?".into()))
                        .collect(),
                }
            })
            .collect();
        let on = lanes(tracks.sounds.iter().map(|s| (s.first, s.last)));
        let sounds = tracks
            .sounds
            .iter()
            .zip(on)
            .map(|(s, lane)| {
                let name = s.sound.info.name.trim();
                let name = match name {
                    "" => self.sound_name(&s.sound.tag),
                    n => n.to_string(),
                };
                let name = match s.arid {
                    Some(a) => format!("{}: {name}", self.actor_name(a)),
                    None => name,
                };
                SoundItem {
                    span: s.clone(),
                    name,
                    lane,
                }
            })
            .collect();
        let shown: Vec<(usize, i32, i32)> = file
            .text_boxes
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let first = b.first_frame.max(file.first_frame);
                (i, first, b.end_frame.saturating_sub(1).min(file.last_frame))
            })
            .filter(|(_, a, b)| a <= b)
            .collect();
        let on = lanes(shown.iter().map(|s| (s.1, s.2)));
        let texts = shown
            .into_iter()
            .zip(on)
            .map(|((tbox, first, last), lane)| {
                let b = &file.text_boxes[tbox];
                let words: String = text_tool::typed_form(&b.text.text)
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                let kind = if b.story { "Story text" } else { "Credits" };
                let words: String = words.chars().take(60).collect();
                TextItem {
                    tbox,
                    label: match words.as_str() {
                        "" => kind.to_string(),
                        w => format!("{kind}: {w}"),
                    },
                    first,
                    last,
                    lane,
                }
            })
            .collect();
        Some(Rows {
            last: file.last_frame,
            tracks,
            actors,
            sounds,
            texts,
        })
    }

    /// Works out the loudness of one sound on the timeline that isn't known yet. Returns
    /// whether it did.
    pub(crate) fn wave_tick(&mut self) -> bool {
        let Some(rows) = self.rows() else {
            return false;
        };
        let cache = self.timeline_cache.get_mut();
        let next = rows
            .sounds
            .iter()
            .map(|s| &s.span.sound)
            .find(|s| !cache.waves.contains_key(&s.tag));
        let Some(sound) = next else { return false };
        let wave = sound
            .data()
            .filter(|d| d.starts_with(b"RIFF"))
            .and_then(|d| mm_audio::wave::decode(&d).ok())
            .map(|pcm| Rc::new(peaks(&pcm)));
        cache.waves.insert(sound.tag, wave);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_spans_get_lanes() {
        assert_eq!(lanes([(1, 5), (6, 9), (3, 7), (8, 8)]), [0, 0, 1, 1]);
        assert_eq!(lanes([(1, 9); 6]), [0, 1, 2, 3, 3, 3]);
        assert_eq!(lanes([]), Vec::<usize>::new());
    }

    #[test]
    fn marks_of_looping_actions_go() {
        assert_eq!(plain_name("Walk *"), "Walk");
        assert_eq!(plain_name(" Run Scared* "), "Run Scared");
        assert_eq!(plain_name("Stand"), "Stand");
    }

    #[test]
    fn loudness_is_the_waves_own() {
        let pcm = mm_audio::wave::Pcm {
            rate: 600,
            samples: [[0.0; 10], [-0.5; 10], [2.0; 10]].concat(),
        };
        assert_eq!(peaks(&pcm), [0.0, 0.5, 1.0]);
    }
}

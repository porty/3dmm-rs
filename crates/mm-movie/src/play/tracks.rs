//! What happens in a scene, as spans of frames for an editor's timeline: what each actor
//! does when (its action, and whether it travels, moves on the spot or stands still),
//! where it stops, and how long each sound is heard.
//!
//! Everything comes from playing the scene, not from reading the event lists: an action
//! event may never be reached, a walk ends where the route does, and a sound ends when
//! another one of its channel starts.

use std::sync::Arc;

use super::actor::ActorPlay;
use super::{Player, PlayerOptions, ShotKind};
use crate::file::ActorEventKind;
use crate::load::{Movie, ResolvedSound};

/// A pause this short between two stretches of one motion is part of it (the mouse was
/// held still for a moment while recording).
const SHORT_PAUSE: usize = 2;
/// Frames between two plays of a motion's own sound (a footstep) that still are one span.
const MOTION_SOUND_GAP: i32 = 12;

/// What an actor does during a span.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Doing {
    /// Travels along its path.
    Moving,
    /// Moves on the spot: the action plays, the actor stays where it is.
    InPlace,
    /// Keeps one pose: frozen, at the end of its path, or in an action of one cel.
    Still,
}

/// Frames an actor spends doing one thing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActorSpan {
    /// The first and last frame (inclusive).
    pub first: i32,
    pub last: i32,
    /// The action shown (`anid`), an index into the template's actions.
    pub action: i32,
    pub doing: Doing,
}

/// One actor's part in a scene.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActorTrack {
    pub arid: i32,
    /// Index in [`crate::SceneFile::actors`].
    pub index: usize,
    /// In order, not overlapping; frames off stage are in none.
    pub spans: Vec<ActorSpan>,
    /// The frames the actor comes to a halt at: where it arrives at the end of a stretch
    /// of moving, or is last seen if it leaves the stage or the scene ends first.
    pub stops: Vec<i32>,
}

/// Frames a sound is heard.
#[derive(Debug, Clone)]
pub struct SoundSpan {
    /// The actor that makes it, or `None` for the scene's own.
    pub arid: Option<i32>,
    pub sound: Arc<ResolvedSound>,
    /// The first and last frame (inclusive).
    pub first: i32,
    pub last: i32,
    pub looping: bool,
    /// Whether its length is known; if not, only `first` is certain.
    pub timed: bool,
    /// It belongs to an action's cel and plays again each time that comes round; the span
    /// covers the plays that follow each other closely.
    pub motion: bool,
}

/// What happens in one scene.
#[derive(Debug, Clone, Default)]
pub struct SceneTracks {
    pub scene: usize,
    /// In the order of the scene's actor list. An actor whose template is missing has none.
    pub actors: Vec<ActorTrack>,
    /// By first frame. Music that goes on from an earlier scene isn't included.
    pub sounds: Vec<SoundSpan>,
}

impl SceneTracks {
    pub fn actor(&self, arid: i32) -> Option<&ActorTrack> {
        self.actors.iter().find(|a| a.arid == arid)
    }
}

impl ActorTrack {
    /// The span `frame` is in.
    pub fn at(&self, frame: i32) -> Option<&ActorSpan> {
        self.spans
            .iter()
            .find(|s| (s.first..=s.last).contains(&frame))
    }
}

/// How an actor stands at one frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shot {
    /// Which entrance this is (moving to another entrance's place isn't travelling).
    entrance: usize,
    /// Where on its route.
    place: (i32, i32),
    action: i32,
    /// The cel drawn.
    cel: usize,
}

impl Shot {
    fn of(a: &ActorPlay) -> Option<Shot> {
        let (entrance, rtel) = a.standing()?;
        let cel = usize::try_from(a.anid_cur)
            .ok()
            .and_then(|i| a.body.template.actions.get(i))
            .and_then(|x| x.wrap_cel(i64::from(a.celn_cur)))
            .unwrap_or(0);
        Some(Shot {
            entrance,
            place: (rtel.irpt, rtel.offset),
            action: a.anid_cur,
            cel,
        })
    }
}

/// The spans and stops of an actor seen as `shots`, from frame `first` on.
fn track(first: i32, shots: &[Option<Shot>]) -> (Vec<ActorSpan>, Vec<i32>) {
    let n = shots.len();
    // What happens between each frame and the next.
    let pair = |i: usize| match (shots[i], shots[i + 1]) {
        (Some(a), Some(b)) if a.entrance == b.entrance => Some((a, b)),
        _ => None,
    };
    let edges = n.saturating_sub(1);
    let mut moves: Vec<bool> = (0..edges)
        .map(|i| pair(i).is_some_and(|(a, b)| a.place != b.place))
        .collect();
    // Short pauses within one action are part of the motion. (The steps before and after
    // are in it too: one that arrives as another action begins is the end of a motion.)
    let mut last_move: Option<usize> = None;
    for i in 0..edges {
        if !moves[i] {
            continue;
        }
        if let Some(l) = last_move
            && (1..=SHORT_PAUSE).contains(&(i - l - 1))
            && (l..=i).all(|k| pair(k).is_some_and(|(a, b)| a.action == b.action))
        {
            moves[l + 1..i].fill(true);
        }
        last_move = Some(i);
    }
    // The step into a frame tells what the actor does there only if the action is the
    // same: the step was the old one's.
    let same_action = |i: usize| pair(i).is_some_and(|(a, b)| a.action == b.action);
    let plays = |i: usize| pair(i).is_some_and(|(a, b)| a.action == b.action && a.cel != b.cel);
    let mut spans: Vec<ActorSpan> = Vec::new();
    let mut entrance = None;
    for (i, s) in shots.iter().enumerate() {
        let Some(s) = s else { continue };
        let frame = first.wrapping_add(i as i32);
        let into = i.checked_sub(1).filter(|&e| same_action(e));
        let out = Some(i).filter(|&e| e < edges);
        let any = |f: &dyn Fn(usize) -> bool| into.is_some_and(f) || out.is_some_and(f);
        let doing = if any(&|e| moves[e]) {
            Doing::Moving
        } else if any(&plays) {
            Doing::InPlace
        } else {
            Doing::Still
        };
        match spans.last_mut() {
            Some(l)
                if l.last.wrapping_add(1) == frame
                    && entrance == Some(s.entrance)
                    && (l.action, l.doing) == (s.action, doing) =>
            {
                l.last = frame;
            }
            _ => spans.push(ActorSpan {
                first: frame,
                last: frame,
                action: s.action,
                doing,
            }),
        }
        entrance = Some(s.entrance);
    }
    let stops = (0..edges)
        .filter(|&i| moves[i] && !(i + 1 < edges && moves[i + 1]))
        .map(|i| first.wrapping_add(i as i32 + 1))
        .collect();
    (spans, stops)
}

/// Play scene `scene` of `movie` on its own and say what happens in it. Music that would
/// go on from an earlier scene is left out; everything else is as in the whole movie.
pub fn scene_tracks(movie: &Arc<Movie>, scene: usize) -> SceneTracks {
    let mut out = SceneTracks {
        scene,
        ..SceneTracks::default()
    };
    let Some(sf) = movie.data.scenes.get(scene) else {
        return out;
    };
    let mut p = Player::new(
        movie.clone(),
        PlayerOptions {
            pose: false,
            ..PlayerOptions::default()
        },
    );
    // As the player gets there: only the movie's first scene starts with nothing queued.
    p.started = scene != 0;
    if !p.switch_scene(scene) {
        return out;
    }
    p.started = true;
    p.new_shot(ShotKind::Frame, 0.0, None);

    let mut shots: Vec<(i32, usize, Vec<Option<Shot>>)> = Vec::new();
    if let Some(s) = &p.scene {
        shots = s
            .actors
            .iter()
            .map(|a| (a.arid, a.index, Vec::new()))
            .collect();
    }
    let mut first = None;
    // When each frame's sounds start, and the sounds. (The next picture goes up at that
    // moment too, but a sound belongs to the frame that has its event.)
    let mut times: Vec<(f64, i32)> = Vec::new();
    let mut cues = Vec::new();
    let mut stops = std::collections::HashMap::new();
    let mut end_ms = f64::MAX;
    while let Some(s) = p.scene.as_ref().filter(|s| s.index == scene && !p.done) {
        first.get_or_insert(s.nfrm_cur);
        for ((_, _, list), a) in shots.iter_mut().zip(&s.actors) {
            list.push(Shot::of(a));
        }
        times.push((p.next_cmd, s.nfrm_cur));
        p.run_frame();
        let here = p.pending.drain(..).chain(
            // The next scene's first picture, which holds what was cut off by it.
            p.current
                .iter()
                .filter(|c| c.scene != scene)
                .cloned()
                .collect::<Vec<_>>(),
        );
        for f in here {
            stops.extend(f.sounds_stopped.iter().map(|s| (s.id, s.at_ms)));
            if f.scene == scene {
                end_ms = f.time_ms + f.duration_ms();
                cues.extend(f.sounds_started);
            }
        }
    }
    let first = first.unwrap_or(sf.first_frame);
    out.actors = shots
        .into_iter()
        .map(|(arid, index, list)| {
            let (spans, stops) = track(first, &list);
            ActorTrack {
                arid,
                index,
                spans,
                stops,
            }
        })
        .collect();

    let frame_at = |ms: f64| {
        let i = times.partition_point(|t| t.0 <= ms + 1e-6);
        times.get(i.saturating_sub(1)).map_or(first, |t| t.1)
    };
    for c in cues {
        // Waiting for another sound of its channel beyond the scene. (The last frame is
        // replaced just as its own sounds start: those are this scene's.)
        if c.start_ms > end_ms + 1e-6 {
            continue;
        }
        let stop = stops.get(&c.id).copied();
        let end = match (c.end_ms, stop) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let start = frame_at(c.start_ms);
        let timed = c.looping || c.end_ms.is_some();
        let last = match end {
            // A sound that ends as a frame starts isn't heard in it.
            Some(e) if timed => frame_at(e - 1.0).max(start),
            None if c.looping => frame_at(end_ms),
            _ => start,
        };
        let arid = c.channel.actor.then_some(c.channel.object);
        let motion = arid.is_some_and(|a| is_motion_sound(movie, scene, a, &c.sound));
        if motion
            && let Some(s) = out.sounds.iter_mut().rev().find(|s| {
                s.motion
                    && s.arid == arid
                    && Arc::ptr_eq(&s.sound, &c.sound)
                    && start - s.last <= MOTION_SOUND_GAP
            })
        {
            s.last = s.last.max(last);
            continue;
        }
        out.sounds.push(SoundSpan {
            arid,
            sound: c.sound,
            first: start,
            last,
            looping: c.looping,
            timed,
            motion,
        });
    }
    out.sounds.sort_by_key(|s| s.first);
    out
}

/// Whether `sound` is only ever made by the actor as part of an action.
fn is_motion_sound(movie: &Movie, scene: usize, arid: i32, sound: &Arc<ResolvedSound>) -> bool {
    let Some(a) = movie
        .data
        .scenes
        .get(scene)
        .and_then(|s| s.actors.iter().find(|a| a.arid == arid))
    else {
        return false;
    };
    let mut any = false;
    for e in &a.events {
        let ActorEventKind::Sound(s) = &e.kind else {
            continue;
        };
        if movie
            .sound(scene, s.chid, &s.tag)
            .is_some_and(|x| Arc::ptr_eq(x, sound))
        {
            if !s.is_motion_match() {
                return false;
            }
            any = true;
        }
    }
    any
}

#[cfg(test)]
#[path = "tracks_tests.rs"]
mod tests;

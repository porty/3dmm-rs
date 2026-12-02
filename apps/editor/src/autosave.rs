//! The browser editor's autosave, the parts that decide (no browser calls, so they are
//! tested natively; `web` does the storing): when a change is stored, when leaving the page
//! asks first, and which kept records of other sessions are offered for restoring.
//!
//! Each page (tab) keeps its own record, `editor-autosave:<session id>`, and holds a Web
//! Lock of the same name while it lives. Records whose lock nobody holds are of pages that
//! are gone: those are offered, newest first, each claimed (locked) by the page offering
//! it, so no other page offers or deletes it meanwhile. A record its page marked done (the
//! movie was downloaded, unchanged since) is deleted instead of offered.
//!
//! Without Web Locks (older browsers, `http://` origins other than `localhost`) a page
//! can't tell: each page then writes a heartbeat, `editor-beat:<session id>`, every
//! [`BEAT_S`] (and when it is shown again), and a record counts as its page's while the
//! record or its heartbeat is younger than [`LIVE_S`]. A page being closed (`pagehide`)
//! marks its record closed (in `localStorage`, written at once) and deletes its heartbeat:
//! a closed record is its page's no longer, whatever its times (a page shown again from
//! the back-forward cache unmarks it on its next heartbeat). Older ones are offered,
//! unclaimed (several pages may offer one), and deleted only if still that old when
//! deleted. A page that skipped records as possibly alive looks again once [`LIVE_S`] has
//! passed. A page whose record went anyway (it was frozen, say) finds out on its next
//! heartbeat and writes it again; one whose heartbeat can't be written keeps leaving the
//! page asking first. Times more than [`LIVE_S`] ahead of the clock (it was put back)
//! are not trusted: such a record is offered, never deleted without being asked.
#![cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]

/// Seconds without a change before the autosave.
pub const IDLE_S: f64 = 2.0;
/// At most this long from the first change the store does not have (typing included)
/// until it is stored, however the changes keep coming.
pub const EVERY_S: f64 = 30.0;
/// Keys of autosave records start with this (an older version used it alone).
pub const KEY_PREFIX: &str = "editor-autosave";

/// Keys of heartbeats start with this.
pub const BEAT_PREFIX: &str = "editor-beat";
/// Seconds between heartbeats (without Web Locks).
pub const BEAT_S: f64 = 20.0;
/// Without Web Locks, a record is its page's while it or its heartbeat is younger than
/// this: browsers run a hidden page's timers as rarely as once a minute.
pub const LIVE_S: f64 = 180.0;

/// The record key (and lock name) of session `id`.
pub fn record_key(id: &str) -> String {
    format!("{KEY_PREFIX}:{id}")
}

/// The heartbeat key of the page of record `key`.
pub fn beat_key(key: &str) -> String {
    format!(
        "{BEAT_PREFIX}{}",
        key.strip_prefix(KEY_PREFIX).unwrap_or(key)
    )
}

/// The movie's version as the autosave sees it: `(serial, generation)`, the serial
/// bumped when the movie is replaced (New, Open, Restore).
pub type Version = (u64, u64);

/// When to store.
#[derive(Debug, Default, Clone)]
pub struct Timing {
    /// The version last seen and when it was first seen.
    seen: Option<Version>,
    changed_at: f64,
    /// When the first change the store does not have was seen: [`EVERY_S`] counts from
    /// here, not from the last store.
    dirty_since: Option<f64>,
    /// The version the store has (or that was given up on: too large, failed).
    pub stored: Option<Version>,
}

/// What [`Timing::tick`] says to do.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Next {
    /// Nothing to store.
    Idle,
    /// Look again in this many seconds.
    Wait(f64),
    /// Store now, committing the typing first if `commit_typing` (it has gone on for
    /// [`EVERY_S`] without the pause that commits it).
    Store { commit_typing: bool },
}

impl Timing {
    /// The movie is at `version`, `modified` (unsaved changes), with typing not committed
    /// yet if `typing`; `can_store` is false while storing would get in the way (a write
    /// running, playback, a mouse gesture).
    pub fn tick(
        &mut self,
        now: f64,
        version: Version,
        modified: bool,
        typing: bool,
        can_store: bool,
    ) -> Next {
        if !modified {
            self.seen = None;
            self.dirty_since = None;
            return Next::Idle;
        }
        if self.seen != Some(version) {
            self.seen = Some(version);
            self.changed_at = now;
        }
        if self.stored == Some(version) && !typing {
            self.dirty_since = None;
            return Next::Idle;
        }
        let since = *self.dirty_since.get_or_insert(now);
        let capped = now - since >= EVERY_S;
        let idle = !typing && now - self.changed_at >= IDLE_S;
        if (capped || idle) && can_store {
            return Next::Store {
                commit_typing: typing,
            };
        }
        let mut wait = EVERY_S - (now - since);
        if !typing {
            wait = wait.min(IDLE_S - (now - self.changed_at));
        }
        Next::Wait(wait.clamp(0.05, EVERY_S))
    }

    /// The store has `version` now (or gave up on it).
    pub fn stored(&mut self, version: Version) {
        self.stored = Some(version);
        if self.seen == Some(version) {
            self.dirty_since = None;
        }
    }

    /// The record was deleted.
    pub fn forget(&mut self) {
        *self = Timing::default();
    }
}

/// Whether leaving the page should ask first: there are changes the store does not have
/// (typing not committed yet, a store running or failed), or a save of them is still
/// being written.
pub fn unkept(
    modified: bool,
    typing: bool,
    in_store: bool,
    busy: bool,
    failed: bool,
    writing: bool,
) -> bool {
    modified && (!in_store || typing || busy || failed || writing)
}

/// A kept record, as listed (bytes not read).
#[derive(Debug, Clone, PartialEq)]
pub struct RecordInfo {
    pub key: String,
    pub name: String,
    pub time_ms: f64,
    /// `None`: not a record this app can read.
    pub size: Option<usize>,
    /// Marked done by its page: the movie was downloaded, unchanged since.
    pub done: bool,
    /// Marked closed by its page as it went (`pagehide`; used without Web Locks): the
    /// page is gone.
    pub closed: bool,
}

/// The records of pages that are gone: those to offer for restoring, newest first, and
/// those marked done, to delete.
#[derive(Debug, Default, PartialEq)]
pub struct Orphans {
    pub offer: Vec<RecordInfo>,
    pub stale: Vec<RecordInfo>,
    /// How many records of other pages were left as their pages' (alive, or maybe so).
    pub alive: usize,
}

/// How to tell the pages that are alive.
#[derive(Debug, Clone, Copy)]
pub enum Live<'a> {
    /// The Web Locks held (each live page holds its record's).
    Locks(&'a [String]),
    /// No Web Locks: the heartbeats (`(key, time_ms)`) and the time now.
    Beats {
        beats: &'a [(String, f64)],
        now_ms: f64,
    },
}

impl Live<'_> {
    /// Whether record `r`'s page may be alive.
    pub fn has(&self, r: &RecordInfo) -> bool {
        match *self {
            Live::Locks(held) => held.contains(&r.key),
            Live::Beats { beats, now_ms } => {
                let beat = beat_key(&r.key);
                !r.closed
                    && beats
                        .iter()
                        .filter(|(k, _)| *k == beat)
                        .map(|(_, t)| *t)
                        .chain([r.time_ms])
                        .any(|t| recent(t, now_ms))
            }
        }
    }
}

/// Whether something of `time_ms` is younger than [`LIVE_S`] at `now_ms`: written at most
/// that long ago, or ahead of `now_ms` by less (a clock put back a little).
pub fn recent(time_ms: f64, now_ms: f64) -> bool {
    now_ms - time_ms < LIVE_S * 1000.0 && !untrusted(time_ms, now_ms)
}

/// Whether `time_ms` is more than [`LIVE_S`] ahead of `now_ms`: the clock was put back
/// since, and the time tells nothing.
pub fn untrusted(time_ms: f64, now_ms: f64) -> bool {
    time_ms - now_ms > LIVE_S * 1000.0
}

/// The records of pages that are gone: not this page's (`own`), not of a page that may be
/// alive.
/// Without Web Locks a record marked done whose time is not trusted is offered, not
/// deleted.
pub fn orphans(records: Vec<RecordInfo>, own: &str, live: Live<'_>) -> Orphans {
    let (gone, alive): (Vec<_>, Vec<_>) = records
        .into_iter()
        .filter(|r| r.key.starts_with(KEY_PREFIX) && r.key != own)
        .partition(|r| !live.has(r));
    let (stale, mut offer): (Vec<_>, Vec<_>) = gone.into_iter().partition(|r| {
        r.done && !matches!(live, Live::Beats { now_ms, .. } if untrusted(r.time_ms, now_ms))
    });
    offer.sort_by(|a, b| b.time_ms.total_cmp(&a.time_ms));
    Orphans {
        offer,
        stale,
        alive: alive.len(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(t: &mut Timing, now: f64, v: Version, typing: bool) -> Next {
        t.tick(now, v, true, typing, true)
    }

    /// A change is stored after a pause; changes that keep coming are stored at least every
    /// [`EVERY_S`] counted from the first one, also before any store was made.
    #[test]
    fn stores_after_a_pause_or_the_cap() {
        let mut t = Timing::default();
        assert_eq!(t.tick(0.0, (1, 1), false, false, true), Next::Idle);
        assert!(
            matches!(run(&mut t, 1.0, (1, 2), false), Next::Wait(w) if (w - IDLE_S).abs() < 1e-9)
        );
        assert_eq!(
            run(&mut t, 3.0, (1, 2), false),
            Next::Store {
                commit_typing: false
            }
        );
        t.stored((1, 2));
        assert_eq!(run(&mut t, 3.1, (1, 2), false), Next::Idle);
        // A change every second from the very first one, no store yet: the cap.
        let mut t = Timing::default();
        let mut stored_at = None;
        for k in 0..40 {
            let now = 100.0 + f64::from(k);
            if let Next::Store { .. } = run(&mut t, now, (1, 10 + k as u64), false) {
                stored_at = Some(now);
                break;
            }
        }
        assert_eq!(stored_at, Some(100.0 + EVERY_S));
        // Can't store now (playing): it waits, and stores once it can.
        let mut t = Timing::default();
        run(&mut t, 0.0, (1, 1), false);
        assert!(matches!(
            t.tick(5.0, (1, 1), true, false, false),
            Next::Wait(_)
        ));
        assert!(matches!(
            run(&mut t, 5.1, (1, 1), false),
            Next::Store { .. }
        ));
    }

    /// Typing that goes on without a pause is committed and stored at the cap; the cap
    /// counts from the first keystroke after the last store.
    #[test]
    fn typing_is_stored_at_the_cap() {
        let mut t = Timing::default();
        t.stored((1, 5));
        let mut first = None;
        for k in 0..400 {
            let now = 10.0 + f64::from(k) * 0.1;
            match t.tick(now, (1, 5), true, true, true) {
                Next::Store { commit_typing } => {
                    assert!(commit_typing);
                    first = Some(now);
                    break;
                }
                Next::Wait(w) => assert!(w <= EVERY_S),
                Next::Idle => panic!("typing is a change"),
            }
        }
        let at = first.expect("stored");
        assert!((at - (10.0 + EVERY_S)).abs() < 0.11, "{at}");
    }

    #[test]
    fn leaving_asks_while_changes_are_not_kept() {
        assert!(!unkept(false, false, false, false, false, false));
        assert!(!unkept(true, false, true, false, false, false));
        assert!(unkept(true, true, true, false, false, false), "typing");
        assert!(unkept(true, false, false, false, false, false));
        assert!(unkept(true, false, true, true, false, false), "storing");
        assert!(unkept(true, false, true, false, true, false), "failed");
        assert!(
            unkept(true, false, true, false, false, true),
            "a save being written"
        );
    }

    #[test]
    fn orphans_are_records_of_pages_gone() {
        let r = |key: &str, t: f64| RecordInfo {
            key: key.into(),
            name: format!("{key}.3mm"),
            time_ms: t,
            size: Some(10),
            done: false,
            closed: false,
        };
        let own = record_key("me");
        let live = vec![own.clone(), record_key("other-tab")];
        let downloaded = RecordInfo {
            done: true,
            ..r(&record_key("downloaded"), 8.0)
        };
        let all = vec![
            r(&own, 5.0),
            r(&record_key("gone1"), 1.0),
            r(&record_key("other-tab"), 9.0),
            r(KEY_PREFIX, 0.5),
            downloaded.clone(),
            r(&record_key("gone2"), 3.0),
            r("something-else", 7.0),
        ];
        let keys = |v: Vec<RecordInfo>| v.into_iter().map(|r| r.key).collect::<Vec<_>>();
        let o = orphans(all.clone(), &own, Live::Locks(&live));
        assert_eq!(
            keys(o.offer),
            [record_key("gone2"), record_key("gone1"), KEY_PREFIX.into()]
        );
        assert_eq!(o.stale, [downloaded]);
        assert_eq!(o.alive, 1);
    }

    /// Without Web Locks a record is its page's while it or its page's heartbeat is
    /// recent; only older ones are offered or deleted.
    #[test]
    fn without_locks_heartbeats_tell() {
        let now = 1_000_000_000.0;
        let ago = |s: f64| now - s * 1000.0;
        let r = |id: &str, t: f64, done: bool| RecordInfo {
            key: record_key(id),
            name: format!("{id}.3mm"),
            time_ms: t,
            size: Some(10),
            done,
            closed: false,
        };
        assert_eq!(beat_key(&record_key("x")), "editor-beat:x");
        let beats = vec![
            (beat_key(&record_key("beating")), ago(30.0)),
            (beat_key(&record_key("stopped")), ago(LIVE_S + 1.0)),
            (beat_key(&record_key("done-beating")), ago(5.0)),
        ];
        let all = vec![
            r("me", ago(1000.0), false),
            // Written long ago, its page still beating: alive.
            r("beating", ago(1000.0), false),
            // Written just now, no heartbeat seen yet: alive.
            r("fresh", ago(10.0), false),
            // Neither recent: gone.
            r("stopped", ago(LIVE_S + 5.0), false),
            r("silent", ago(5000.0), false),
            r("done-beating", ago(1000.0), true),
            r("done-gone", ago(1000.0), true),
            // A little ahead (the clock put back a little): alive.
            r("ahead", now + 60_000.0, false),
        ];
        let o = orphans(
            all,
            &record_key("me"),
            Live::Beats {
                beats: &beats,
                now_ms: now,
            },
        );
        let keys = |v: Vec<RecordInfo>| v.into_iter().map(|r| r.key).collect::<Vec<_>>();
        assert_eq!(keys(o.offer), [record_key("stopped"), record_key("silent")]);
        assert_eq!(keys(o.stale), [record_key("done-gone")]);
        assert_eq!(o.alive, 4);
    }

    /// Without Web Locks a page closed just now (its record marked closed) is gone at
    /// once, also when the heartbeat it tried to delete is still there.
    #[test]
    fn without_locks_closed_pages_are_gone_at_once() {
        let now = 1_000_000_000.0;
        let r = |id: &str, closed: bool| RecordInfo {
            key: record_key(id),
            name: format!("{id}.3mm"),
            time_ms: now - 5_000.0,
            size: Some(10),
            done: false,
            closed,
        };
        let beats = vec![(beat_key(&record_key("beat-left")), now - 1_000.0)];
        let o = orphans(
            vec![r("closed", true), r("beat-left", true), r("open", false)],
            &record_key("me"),
            Live::Beats {
                beats: &beats,
                now_ms: now,
            },
        );
        let keys = |v: Vec<RecordInfo>| v.into_iter().map(|r| r.key).collect::<Vec<_>>();
        let mut offer = keys(o.offer);
        offer.sort();
        assert_eq!(offer, [record_key("beat-left"), record_key("closed")]);
        assert_eq!(o.alive, 1);
    }

    /// Without Web Locks times more than [`LIVE_S`] ahead (the clock was put back) say
    /// nothing: such records are offered, also when marked done, and their heartbeats
    /// don't keep them.
    #[test]
    fn without_locks_future_times_are_not_trusted() {
        let now = 1_000_000_000.0;
        let ahead = now + (LIVE_S + 60.0) * 1000.0;
        assert!(untrusted(ahead, now) && !recent(ahead, now));
        assert!(recent(now + 1000.0, now) && !untrusted(now + 1000.0, now));
        let r = |id: &str, done: bool| RecordInfo {
            key: record_key(id),
            name: format!("{id}.3mm"),
            time_ms: ahead,
            size: Some(10),
            done,
            closed: false,
        };
        let beats = vec![(beat_key(&record_key("beat-ahead")), ahead)];
        let o = orphans(
            vec![
                r("future", false),
                r("future-done", true),
                RecordInfo {
                    time_ms: now - 1e7,
                    ..r("beat-ahead", false)
                },
            ],
            &record_key("me"),
            Live::Beats {
                beats: &beats,
                now_ms: now,
            },
        );
        let mut keys: Vec<_> = o.offer.into_iter().map(|r| r.key).collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                record_key("beat-ahead"),
                record_key("future"),
                record_key("future-done")
            ]
        );
        assert!(o.stale.is_empty(), "never deleted unasked");
        assert_eq!(o.alive, 0);
    }
}

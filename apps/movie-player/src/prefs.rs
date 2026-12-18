//! What the player remembers between runs: whether the sidebar shows (on wide windows), the
//! speed, the volume and mute. In a browser `localStorage` (this browser only; nothing when
//! storage is blocked); on the desktop the settings file
//! ([`mm_content::locate::Settings`], next to `content =`), not read or written in headless
//! runs (`--snap`, scripts), so those don't depend on the machine.
//!
//! Only what this run changed is written ([`Prefs::changed_from`]), into the file as it is
//! then: two players open at once each keep the other's choices, and the file's other lines
//! stay as they are ([`mm_content::locate::Settings::update_values`]).

use crate::SPEEDS;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Prefs {
    /// The sidebar on windows wide enough for it (narrow ones start with it closed).
    pub sidebar: Option<bool>,
    pub speed: Option<f64>,
    pub volume: Option<f32>,
    pub muted: Option<bool>,
}

const SIDEBAR: &str = "player.sidebar";
const SPEED: &str = "player.speed";
const VOLUME: &str = "player.volume";
const MUTED: &str = "player.muted";

/// The folder of the movie list that was open (a browser only: the folders are those of the
/// site). A path, so not one of [`Prefs`]' values.
#[cfg(target_arch = "wasm32")]
pub const FOLDER: &str = "3dmm-rs.player.folder";

impl Prefs {
    /// From stored `key → value` text, keeping only values that make sense.
    fn from_values(get: impl Fn(&str) -> Option<String>) -> Prefs {
        let flag = |v: Option<String>| match v.as_deref().map(str::trim) {
            Some("yes" | "true" | "shown" | "on") => Some(true),
            Some("no" | "false" | "hidden" | "off") => Some(false),
            _ => None,
        };
        Prefs {
            sidebar: flag(get(SIDEBAR)),
            speed: get(SPEED)
                .and_then(|v| v.trim().parse::<f64>().ok())
                .filter(|v| SPEEDS.contains(v)),
            volume: get(VOLUME)
                .and_then(|v| v.trim().parse::<f32>().ok())
                .filter(|v| (0.0..=1.0).contains(v)),
            muted: flag(get(MUTED)),
        }
    }

    /// The values of `self` that differ from `old` (the others unset).
    pub fn changed_from(&self, old: &Prefs) -> Prefs {
        fn diff<T: PartialEq + Copy>(new: Option<T>, old: Option<T>) -> Option<T> {
            new.filter(|_| new != old)
        }
        Prefs {
            sidebar: diff(self.sidebar, old.sidebar),
            speed: diff(self.speed, old.speed),
            volume: diff(self.volume, old.volume),
            muted: diff(self.muted, old.muted),
        }
    }

    /// `self` with the values `other` sets.
    pub fn merged(&self, other: &Prefs) -> Prefs {
        Prefs {
            sidebar: other.sidebar.or(self.sidebar),
            speed: other.speed.or(self.speed),
            volume: other.volume.or(self.volume),
            muted: other.muted.or(self.muted),
        }
    }

    /// `now`'s values that differ from the baseline `self` are added to `dirty` (what to
    /// write) and become the baseline. Returns whether anything changed.
    pub fn note(&mut self, dirty: &mut Prefs, now: &Prefs) -> bool {
        let changed = now.changed_from(self);
        if changed.is_empty() {
            return false;
        }
        *self = self.merged(now);
        *dirty = dirty.merged(&changed);
        true
    }

    pub fn is_empty(&self) -> bool {
        *self == Prefs::default()
    }

    /// The values to store (unset ones are left as they are).
    fn values(&self) -> Vec<(&'static str, String)> {
        let flag = |b: bool| if b { "yes" } else { "no" }.to_string();
        let mut v = Vec::new();
        if let Some(b) = self.sidebar {
            v.push((SIDEBAR, if b { "shown" } else { "hidden" }.to_string()));
        }
        if let Some(s) = self.speed {
            v.push((SPEED, s.to_string()));
        }
        if let Some(x) = self.volume {
            v.push((VOLUME, format!("{x:.2}")));
        }
        if let Some(b) = self.muted {
            v.push((MUTED, flag(b)));
        }
        v
    }
}

/// Browser storage keys are shared by every app of the site: prefixed.
#[cfg(target_arch = "wasm32")]
fn web_key(k: &str) -> String {
    format!("3dmm-rs.{k}")
}

#[cfg(target_arch = "wasm32")]
pub fn load() -> Prefs {
    Prefs::from_values(|k| mm_gui::web::pref(&web_key(k)))
}

/// Stores the values `p` sets (only those).
#[cfg(target_arch = "wasm32")]
pub fn save(p: &Prefs) -> Result<(), String> {
    for (k, v) in p.values() {
        mm_gui::web::set_pref(&web_key(k), &v);
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
pub fn load() -> Prefs {
    if mm_gui::rune::is_headless() {
        return Prefs::default();
    }
    let s = mm_content::locate::Settings::load();
    Prefs::from_values(|k| s.get(k).map(str::to_string))
}

/// Stores the values `p` sets (only those), each in its own line of the settings file.
#[cfg(not(target_arch = "wasm32"))]
pub fn save(p: &Prefs) -> Result<(), String> {
    if mm_gui::rune::is_headless() {
        return Ok(());
    }
    let values = p.values();
    let changes: Vec<(&str, &str)> = values.iter().map(|(k, v)| (*k, v.as_str())).collect();
    mm_content::locate::Settings::update_values(&changes).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn round_trip_and_bad_values() {
        let p = Prefs {
            sidebar: Some(false),
            speed: Some(2.0),
            volume: Some(0.25),
            muted: Some(true),
        };
        let m: HashMap<_, _> = p.values().into_iter().collect();
        assert_eq!(Prefs::from_values(|k| m.get(k).cloned()), p);
        let bad: HashMap<&str, &str> =
            [(SIDEBAR, "maybe"), (SPEED, "3"), (VOLUME, "7"), (MUTED, "")].into();
        assert_eq!(
            Prefs::from_values(|k| bad.get(k).map(|v| v.to_string())),
            Prefs::default()
        );
        assert!(Prefs::default().values().is_empty());
    }

    #[test]
    fn only_changes_are_written() {
        let loaded = Prefs {
            sidebar: Some(true),
            speed: Some(1.0),
            volume: None,
            muted: Some(false),
        };
        let now = Prefs {
            speed: Some(2.0),
            volume: Some(0.5),
            ..loaded
        };
        let d = now.changed_from(&loaded);
        assert_eq!(
            d,
            Prefs {
                speed: Some(2.0),
                volume: Some(0.5),
                ..Prefs::default()
            }
        );
        assert_eq!(d.values().len(), 2);
        assert!(loaded.changed_from(&loaded).is_empty());
        // Changes pile up until written.
        let more = Prefs {
            muted: Some(true),
            ..Prefs::default()
        };
        let all = d.merged(&more);
        assert_eq!(
            (all.speed, all.muted, all.sidebar),
            (Some(2.0), Some(true), None)
        );
    }

    #[test]
    fn the_first_change_writes_one_key() {
        // Nothing stored: the baseline is what the player starts with.
        let mut baseline = Prefs {
            sidebar: Some(true),
            speed: Some(1.0),
            volume: Some(1.0),
            muted: Some(false),
        };
        let mut dirty = Prefs::default();
        let now = Prefs {
            speed: Some(2.0),
            ..baseline
        };
        assert!(baseline.note(&mut dirty, &now));
        assert_eq!(dirty.values(), vec![(SPEED, "2".to_string())]);
        assert!(!baseline.note(&mut dirty, &now));
        // Before the sound opens there is no volume: nothing about it is written.
        let mut baseline = Prefs {
            volume: None,
            muted: None,
            ..baseline
        };
        let mut dirty = Prefs::default();
        let now = Prefs {
            sidebar: Some(false),
            ..baseline
        };
        assert!(baseline.note(&mut dirty, &now));
        assert_eq!(dirty.values(), vec![(SIDEBAR, "hidden".to_string())]);
    }
}

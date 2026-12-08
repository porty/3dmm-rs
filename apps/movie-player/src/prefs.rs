//! What the player remembers between runs: whether the sidebar shows (on wide windows), the
//! speed, the volume and mute. In a browser `localStorage` (this browser only; nothing when
//! storage is blocked); on the desktop the settings file
//! ([`mm_content::locate::Settings`], next to `content =`), not read or written in headless
//! runs (`--snap`, scripts), so those don't depend on the machine.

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

#[cfg(not(target_arch = "wasm32"))]
pub fn save(p: &Prefs) -> Result<(), String> {
    if mm_gui::rune::is_headless() {
        return Ok(());
    }
    let mut s = mm_content::locate::Settings::load();
    let values = p.values();
    if values.iter().all(|(k, v)| s.get(k) == Some(v.as_str())) {
        return Ok(());
    }
    for (k, v) in values {
        s.set(k, &v);
    }
    s.save().map(|_| ())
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
}

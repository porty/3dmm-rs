//! What the editor remembers between runs: whether the library (left) and the inspector
//! (right) show, and how wide they are. In a browser `localStorage` (this browser only;
//! nothing when storage is blocked); on the desktop the settings file
//! ([`mm_content::locate::Settings`], `editor.*` lines next to `content =`), not read or
//! written in headless runs (`--snap`, scripts) or with `--no-prefs`, so those don't depend
//! on the machine.
//!
//! Only what this run changed is written ([`Prefs::changed_from`]), into the file as it is
//! then, as the movie player does: two editors open at once each keep the other's choices,
//! and the file's other lines stay as they are.

/// The panels either side of the stage, as laid out now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub library: bool,
    pub inspector: bool,
    /// Widths in points.
    pub library_w: f32,
    pub inspector_w: f32,
}

/// Default and allowed widths of the library (left) and the inspector (right).
pub const LIBRARY_W: f32 = 300.0;
pub const INSPECTOR_W: f32 = 312.0;
pub const PANEL_MIN_W: f32 = 220.0;
pub const PANEL_MAX_W: f32 = 560.0;

impl Default for Layout {
    fn default() -> Self {
        Layout {
            library: true,
            inspector: true,
            library_w: LIBRARY_W,
            inspector_w: INSPECTOR_W,
        }
    }
}

impl Layout {
    /// A panel width as kept: whole points within the limits.
    pub fn clamp_w(w: f32) -> f32 {
        if w.is_finite() {
            w.clamp(PANEL_MIN_W, PANEL_MAX_W).round()
        } else {
            LIBRARY_W
        }
    }

    /// The layout with the remembered values `p` holds.
    pub fn with_prefs(p: &Prefs) -> Layout {
        let d = Layout::default();
        Layout {
            library: p.library.unwrap_or(d.library),
            inspector: p.inspector.unwrap_or(d.inspector),
            library_w: p.library_w.map_or(d.library_w, Layout::clamp_w),
            inspector_w: p.inspector_w.map_or(d.inspector_w, Layout::clamp_w),
        }
    }

    pub fn prefs(&self) -> Prefs {
        Prefs {
            library: Some(self.library),
            inspector: Some(self.inspector),
            library_w: Some(self.library_w),
            inspector_w: Some(self.inspector_w),
        }
    }

    /// The widths the panels get in a window `window_w` points wide: as set, but shrunk
    /// (both alike) so that the stage keeps at least `centre_min`.
    pub fn fitted(&self, window_w: f32, centre_min: f32) -> (f32, f32) {
        let l = if self.library { self.library_w } else { 0.0 };
        let r = if self.inspector {
            self.inspector_w
        } else {
            0.0
        };
        let room = (window_w - centre_min).max(0.0);
        if l + r <= room || l + r == 0.0 {
            return (l, r);
        }
        let k = room / (l + r);
        (l * k, r * k)
    }
}

/// Remembered values (`None`: not stored, or not changed).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Prefs {
    pub library: Option<bool>,
    pub inspector: Option<bool>,
    pub library_w: Option<f32>,
    pub inspector_w: Option<f32>,
}

const LIBRARY: &str = "editor.library";
const INSPECTOR: &str = "editor.inspector";
const LIBRARY_WIDTH: &str = "editor.library_width";
const INSPECTOR_WIDTH: &str = "editor.inspector_width";

impl Prefs {
    /// From stored `key → value` text, keeping only values that make sense.
    pub fn from_values(get: impl Fn(&str) -> Option<String>) -> Prefs {
        let flag = |v: Option<String>| match v.as_deref().map(str::trim) {
            Some("yes" | "true" | "shown" | "on") => Some(true),
            Some("no" | "false" | "hidden" | "off") => Some(false),
            _ => None,
        };
        let width = |v: Option<String>| {
            v.and_then(|v| v.trim().parse::<f32>().ok())
                .filter(|w| w.is_finite() && (PANEL_MIN_W..=PANEL_MAX_W).contains(w))
        };
        Prefs {
            library: flag(get(LIBRARY)),
            inspector: flag(get(INSPECTOR)),
            library_w: width(get(LIBRARY_WIDTH)),
            inspector_w: width(get(INSPECTOR_WIDTH)),
        }
    }

    /// The values of `self` that differ from `old` (the others unset).
    pub fn changed_from(&self, old: &Prefs) -> Prefs {
        fn diff<T: PartialEq + Copy>(new: Option<T>, old: Option<T>) -> Option<T> {
            new.filter(|_| new != old)
        }
        Prefs {
            library: diff(self.library, old.library),
            inspector: diff(self.inspector, old.inspector),
            library_w: diff(self.library_w, old.library_w),
            inspector_w: diff(self.inspector_w, old.inspector_w),
        }
    }

    /// `self` with the values `other` sets.
    pub fn merged(&self, other: &Prefs) -> Prefs {
        Prefs {
            library: other.library.or(self.library),
            inspector: other.inspector.or(self.inspector),
            library_w: other.library_w.or(self.library_w),
            inspector_w: other.inspector_w.or(self.inspector_w),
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
    pub fn values(&self) -> Vec<(&'static str, String)> {
        let shown = |b: bool| if b { "shown" } else { "hidden" }.to_string();
        let mut v = Vec::new();
        if let Some(b) = self.library {
            v.push((LIBRARY, shown(b)));
        }
        if let Some(b) = self.inspector {
            v.push((INSPECTOR, shown(b)));
        }
        if let Some(w) = self.library_w {
            v.push((LIBRARY_WIDTH, format!("{}", w.round())));
        }
        if let Some(w) = self.inspector_w {
            v.push((INSPECTOR_WIDTH, format!("{}", w.round())));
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
            library: Some(false),
            inspector: Some(true),
            library_w: Some(250.0),
            inspector_w: Some(400.0),
        };
        let m: HashMap<_, _> = p.values().into_iter().collect();
        assert_eq!(Prefs::from_values(|k| m.get(k).cloned()), p);
        let bad: HashMap<&str, &str> = [
            (LIBRARY, "maybe"),
            (INSPECTOR, ""),
            (LIBRARY_WIDTH, "5"),
            (INSPECTOR_WIDTH, "NaN"),
        ]
        .into();
        assert_eq!(
            Prefs::from_values(|k| bad.get(k).map(|v| v.to_string())),
            Prefs::default()
        );
        assert!(Prefs::default().values().is_empty());
    }

    #[test]
    fn layout_from_prefs_and_reset() {
        let l = Layout::with_prefs(&Prefs {
            library: Some(false),
            inspector_w: Some(333.4),
            ..Prefs::default()
        });
        assert!(!l.library && l.inspector);
        assert_eq!((l.library_w, l.inspector_w), (LIBRARY_W, 333.0));
        assert_eq!(Layout::with_prefs(&Prefs::default()), Layout::default());
        assert_eq!(Layout::clamp_w(10.0), PANEL_MIN_W);
        assert_eq!(Layout::clamp_w(9999.0), PANEL_MAX_W);
        assert_eq!(Layout::clamp_w(f32::NAN), LIBRARY_W);
        // A layout's own prefs give it back.
        assert_eq!(Layout::with_prefs(&l.prefs()), l);
    }

    #[test]
    fn panels_shrink_to_leave_the_stage_room() {
        let l = Layout::default();
        assert_eq!(l.fitted(2000.0, 400.0), (LIBRARY_W, INSPECTOR_W));
        let (a, b) = l.fitted(1000.0, 400.0);
        assert!((a + b - 600.0).abs() < 0.01 && a < LIBRARY_W && b < INSPECTOR_W);
        let hidden = Layout {
            library: false,
            inspector: false,
            ..l
        };
        assert_eq!(hidden.fitted(500.0, 400.0), (0.0, 0.0));
    }

    #[test]
    fn only_changes_are_written() {
        let mut baseline = Layout::default().prefs();
        let mut dirty = Prefs::default();
        let now = Layout {
            library: false,
            ..Layout::default()
        }
        .prefs();
        assert!(baseline.note(&mut dirty, &now));
        assert_eq!(dirty.values(), vec![(LIBRARY, "hidden".to_string())]);
        assert!(!baseline.note(&mut dirty, &now));
        let wider = Layout {
            library: false,
            inspector_w: 380.0,
            ..Layout::default()
        }
        .prefs();
        assert!(baseline.note(&mut dirty, &wider));
        assert_eq!(
            dirty.values(),
            vec![
                (LIBRARY, "hidden".to_string()),
                (INSPECTOR_WIDTH, "380".to_string())
            ]
        );
    }
}

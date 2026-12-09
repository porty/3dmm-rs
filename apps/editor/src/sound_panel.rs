//! The sound panel (milestone M7c): the library's sounds by class with their names
//! (retail's sound browsers, `BRWM`), the movie's own (imported) sounds, adding the chosen
//! one to the scene or to the selected actor (the Sounder, Looper and Matcher tools, Ctrl
//! to queue), importing a WAVE or MIDI file (`MVIE::FCopySndFileToMvie`), and the listener
//! (`ESLL`): the sounds at this frame with their volume, and deleting them. Every change is
//! a `SoundCommand` (`mm_edit::sound`).

use std::sync::Arc;

use mm_core::Tag;
use mm_edit::{SoundCommand, SoundHere, SoundOp, SoundTarget};
use mm_gui::files::{FileRequest, OpenedResult, open_file_button};
use mm_gui::rune::{TextEdit, text_input};
use mm_gui::widgets::{button, caption, heading, label, list, toggle_button};
use mm_gui::{El, Theme, col, el, row};
use mm_movie::file::SoundType;

use crate::Studio;

/// Which sounds the browser lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundTab {
    /// The library's sounds of a class.
    Class(SoundType),
    /// The movie's own sounds (imported).
    Movie,
}

/// One step of the listener's volume (an eighth of full).
pub const VOLUME_STEP: i32 = mm_edit::sound::VOLUME_FULL / 8;

pub fn class_name(t: SoundType) -> &'static str {
    match t {
        SoundType::Effect => "effect",
        SoundType::Speech => "speech",
        SoundType::Music => "music",
        _ => "sound",
    }
}

/// The panel's settings.
pub struct SoundUi {
    pub tab: SoundTab,
    /// The chosen sound.
    pub pick: Option<Tag>,
    pub filter: TextEdit,
    /// The Looper (scene sounds).
    pub looping: bool,
    /// Ctrl: after the sound of its type at this frame.
    pub queue: bool,
    /// The Matcher: an actor sound plays with the action's cels.
    pub motion_match: bool,
    /// On the selected actor rather than the scene.
    pub on_actor: bool,
    /// The listener's list: `(generation, scene, frame)` it was made for.
    pub here: Option<((u64, usize, i32), Vec<SoundHere>)>,
    /// The copy of the document the list is made from (listing opens scenes), by
    /// generation: made once per change, not once per frame while playing.
    pub here_doc: Option<(u64, mm_edit::MovieDoc)>,
}

impl Default for SoundUi {
    fn default() -> Self {
        SoundUi {
            tab: SoundTab::Class(SoundType::Effect),
            pick: None,
            filter: TextEdit::default(),
            looping: false,
            queue: false,
            motion_match: false,
            on_actor: false,
            here: None,
            here_doc: None,
        }
    }
}

impl Studio {
    /// The name of a sound (library or the movie's).
    pub(crate) fn sound_name(&self, tag: &Tag) -> String {
        if tag.sid == mm_core::SID_USE_CRF {
            return self
                .project
                .doc()
                .user_sound(tag.cno)
                .map_or_else(|| format!("sound {}", tag.cno), |s| s.info.name.clone());
        }
        self.catalog
            .sound_name(tag)
            .map_or_else(|| format!("sound {}", tag.cno), str::to_string)
    }

    /// The sounds listed under the current tab and filter: `(tag, name)`.
    pub(crate) fn sound_list(&self) -> Vec<(Tag, String)> {
        let f = self.sound.filter.text.trim().to_lowercase();
        let keep = |n: &str| f.is_empty() || n.to_lowercase().contains(&f);
        match self.sound.tab {
            SoundTab::Class(c) => self
                .catalog
                .sounds_of(c)
                .filter(|s| keep(&s.name))
                .map(|s| (s.tag, s.name.clone()))
                .collect(),
            SoundTab::Movie => self
                .project
                .doc()
                .sounds()
                .iter()
                .filter(|s| !s.info.invalid && keep(&s.info.name))
                .map(|s| {
                    (
                        Tag {
                            sid: mm_core::SID_USE_CRF,
                            ctg: mm_core::ChunkTag::new(b"MSND"),
                            cno: s.id.number,
                        },
                        s.info.name.clone(),
                    )
                })
                .collect(),
        }
    }

    /// Run a sound operation at the cursor; returns the tag it added or imported.
    pub(crate) fn sound_op(&mut self, op: SoundOp) -> Option<Tag> {
        self.commit_text();
        let Some(scene) = self.cursor().scene else {
            self.status = "Add a scene first".into();
            return None;
        };
        let frame = self.cursor().frame;
        let label = op.label();
        let mut cmd = SoundCommand::new(self.env.as_ref(), scene, frame, op);
        match self.project.editor.run(&mut cmd) {
            Ok(e) => {
                let tag = cmd.tag;
                self.changed(e);
                self.status = label.to_string();
                tag
            }
            Err(e) => {
                self.status = format!("{label}: {e}");
                None
            }
        }
    }

    /// Where the panel's sound goes.
    pub(crate) fn sound_target(&self) -> SoundTarget {
        match self.selected {
            Some(arid) if self.sound.on_actor => SoundTarget::Actor {
                arid,
                motion_match: self.sound.motion_match,
            },
            _ => SoundTarget::Scene,
        }
    }

    /// Add the chosen sound (the panel's Add button).
    pub(crate) fn add_sound(&mut self) {
        let Some(sound) = self.sound.pick else {
            self.status = "Choose a sound first".into();
            return;
        };
        let target = self.sound_target();
        let scene = target == SoundTarget::Scene;
        self.sound_op(SoundOp::Add {
            target,
            sound,
            looping: self.sound.looping && scene,
            queue: self.sound.queue,
            volume: None,
            sty: None,
        });
    }

    /// A sound file was chosen: import a WAVE as an effect (or speech, on the speech
    /// tab), a MIDI file as music.
    pub(crate) fn import_sound(&mut self, name: &str, bytes: Vec<u8>) -> Option<Tag> {
        let stem = std::path::Path::new(name)
            .file_stem()
            .map_or_else(|| name.to_string(), |s| s.to_string_lossy().into_owned());
        let sty = match self.sound.tab {
            SoundTab::Class(SoundType::Speech) => SoundType::Speech,
            _ => SoundType::Effect,
        };
        let tag = self.sound_op(SoundOp::Import {
            name: stem,
            sty,
            file: Arc::from(bytes),
            pcm: false,
        })?;
        self.sound.tab = SoundTab::Movie;
        self.sound.pick = Some(tag);
        Some(tag)
    }

    fn on_wave(&mut self, r: OpenedResult) {
        match r {
            Ok(Some(f)) => {
                self.import_sound(&f.name, f.bytes);
            }
            Ok(None) => {}
            Err(e) => self.status = format!("Import: {e}"),
        }
    }

    /// The listener's list for the cursor, made again when the document or cursor moved.
    pub(crate) fn refresh_sounds_here(&mut self) -> bool {
        let Some(scene) = self.cursor().scene else {
            let had = self.sound.here.take().is_some();
            return had;
        };
        let key = (self.project.generation, scene, self.cursor().frame);
        if self.sound.here.as_ref().is_some_and(|h| h.0 == key) {
            return false;
        }
        // Listing opens the scene: do it on a copy.
        if self.sound.here_doc.as_ref().is_none_or(|d| d.0 != key.0) {
            self.sound.here_doc = Some((key.0, self.project.doc().clone()));
        }
        let Some((_, doc)) = self.sound.here_doc.as_mut() else {
            return false;
        };
        let list = doc
            .sounds_at(self.env.as_ref(), scene, key.2)
            .unwrap_or_default();
        self.sound.here = Some((key, list));
        true
    }

    pub(crate) fn here_volume(&mut self, h: &SoundHere, d: i32) {
        let volume = (h.volume + d).clamp(0, mm_edit::sound::VOLUME_FULL);
        if volume != h.volume {
            self.sound_op(SoundOp::Volume {
                target: h.target,
                sty: h.sty,
                volume,
            });
        }
    }

    pub(crate) fn here_delete(&mut self, h: &SoundHere) {
        self.sound_op(SoundOp::Remove {
            target: h.target,
            sty: h.sty,
        });
    }

    pub(crate) fn sound_panel(&self, theme: &Theme) -> El {
        let mut c = col().w_full().gap(8.0);
        let tabs = [
            (SoundTab::Class(SoundType::Effect), "Effects"),
            (SoundTab::Class(SoundType::Music), "Music"),
            (SoundTab::Class(SoundType::Speech), "Speech"),
            (SoundTab::Movie, "Movie"),
        ];
        let mut t = row().gap(4.0);
        for (i, (tab, name)) in tabs.into_iter().enumerate() {
            t = t.child(toggle_button(
                theme,
                &format!("snd-tab-{i}"),
                name,
                self.sound.tab == tab,
                move |s: &mut Studio| {
                    s.sound.tab = tab;
                    s.sound.pick = None;
                },
            ));
        }
        c = c.child(t).child(
            el().key("snd-filter-box")
                .w_full()
                .h(28.0)
                .px(8.0)
                .radius(6.0)
                .fill(theme.track)
                .center_y()
                .child(
                    text_input(&self.sound.filter, theme.body)
                        .key("snd-filter")
                        .w_full()
                        .label("Filter sounds")
                        .single_line()
                        .placeholder("Filter by name", theme.text_dim)
                        .color(theme.text)
                        .on_edit(|s: &mut Studio| &mut s.sound.filter),
                ),
        );
        let items = self.sound_list();
        let names: Vec<String> = items.iter().map(|i| i.1.clone()).collect();
        let tags: Vec<Tag> = items.iter().map(|i| i.0).collect();
        let n = names.len();
        let picked = self
            .sound
            .pick
            .and_then(|p| tags.iter().position(|t| *t == p));
        c = c.child(col().w_full().h(26.0 * 9.0 + 4.0).child(list(
            theme,
            "sounds",
            n,
            picked,
            move |_: &Studio, i| names.get(i).cloned().unwrap_or_default(),
            move |s: &mut Studio, i| s.sound.pick = tags.get(i).copied(),
        )));
        if n == 0 {
            c = c.child(
                caption(
                    theme,
                    if self.sound.tab == SoundTab::Movie {
                        "No sounds in the movie: Import… adds one (WAV or MIDI)."
                    } else {
                        "No sounds (load the content library)."
                    },
                )
                .wrap(),
            );
        }
        c = c.child(open_file_button(
            theme,
            "snd-import",
            "Import…",
            FileRequest::new("Import a sound")
                .filter("Sounds (WAVE, MIDI)", &["wav", "mid", "midi"]),
            |s: &mut Studio, r| s.on_wave(r),
        ));
        // Where it goes and how.
        let actor = self.selected.map(|a| self.actor_name(a));
        let on_actor = self.sound.on_actor && actor.is_some();
        c = c.child(heading(theme, "Add at this frame to"));
        let mut to = row().gap(4.0).child(toggle_button(
            theme,
            "snd-to-scene",
            "Scene",
            !on_actor,
            |s: &mut Studio| s.sound.on_actor = false,
        ));
        if let Some(name) = &actor {
            to = to.child(toggle_button(
                theme,
                "snd-to-actor",
                name,
                on_actor,
                |s: &mut Studio| s.sound.on_actor = true,
            ));
        }
        let mut opts = row().gap(4.0).child(toggle_button(
            theme,
            "snd-queue",
            "Queue",
            self.sound.queue,
            |s: &mut Studio| s.sound.queue = !s.sound.queue,
        ));
        opts = if on_actor {
            opts.child(toggle_button(
                theme,
                "snd-match",
                "Match motion",
                self.sound.motion_match,
                |s: &mut Studio| s.sound.motion_match = !s.sound.motion_match,
            ))
        } else {
            opts.child(toggle_button(
                theme,
                "snd-loop",
                "Loop",
                self.sound.looping,
                |s: &mut Studio| s.sound.looping = !s.sound.looping,
            ))
        };
        c = c.child(to).child(opts).child(button(
            theme,
            "snd-add",
            &match self.sound.pick {
                Some(t) => format!("Add “{}”", self.sound_name(&t)),
                None => "Add (choose a sound)".to_string(),
            },
            |s: &mut Studio| s.add_sound(),
        ));
        c
    }

    /// The listener: the sounds at this frame (only actor `only`'s, if given), each with
    /// its volume, Louder, Quieter and Delete (and a menu with them on a right-click).
    /// `inspector`: shown in the inspector (its keys start `insp-`), else in the library.
    pub(crate) fn sounds_here_view(&self, theme: &Theme, only: Option<i32>, inspector: bool) -> El {
        let pre = if inspector { "insp-here" } else { "here" };
        let mut c = col().w_full().gap(6.0);
        // The listener.
        let here = self.sound.here.as_ref().map_or(&[][..], |h| &h.1[..]);
        let mine = |h: &SoundHere| match (only, h.target) {
            (None, _) => true,
            (Some(a), SoundTarget::Actor { arid, .. }) => a == arid,
            (Some(_), SoundTarget::Scene) => false,
        };
        if !here.iter().any(mine) {
            c = c.child(caption(theme, "No sounds at this frame."));
        }
        for (i, h) in here.iter().enumerate() {
            if !mine(h) {
                continue;
            }
            let who = match h.target {
                SoundTarget::Scene => "Scene".to_string(),
                SoundTarget::Actor { arid, .. } => self.actor_name(arid),
            };
            let what: Vec<String> = h.sounds.iter().map(|t| self.sound_name(t)).collect();
            let mut flags = String::new();
            if h.looping {
                flags += " · loop";
            }
            if h.motion_match {
                flags += " · motion";
            }
            let (hd, hu, hx) = (h.clone(), h.clone(), h.clone());
            c = c.child(
                col()
                    .key(format!("{pre}-{i}").as_str())
                    .w_full()
                    .gap(2.0)
                    .padding(6.0)
                    .radius(6.0)
                    .fill(theme.track)
                    .on_secondary_press(move |s: &mut Studio, _, _| {
                        s.menu = Some(crate::Menu::Sound(i, inspector))
                    })
                    .child(label(theme, what.join(" → ")).truncate())
                    .child(caption(
                        theme,
                        format!(
                            "{who} · {} · {}%{flags}",
                            class_name(h.sty),
                            h.volume * 100 / mm_edit::sound::VOLUME_FULL
                        ),
                    ))
                    .child(
                        row()
                            .gap(4.0)
                            .child(button(
                                theme,
                                &format!("{pre}-{i}-down"),
                                "Vol −",
                                move |s: &mut Studio| s.here_volume(&hd, -VOLUME_STEP),
                            ))
                            .child(button(
                                theme,
                                &format!("{pre}-{i}-up"),
                                "Vol +",
                                move |s: &mut Studio| s.here_volume(&hu, VOLUME_STEP),
                            ))
                            .child(button(
                                theme,
                                &format!("{pre}-{i}-del"),
                                "Delete",
                                move |s: &mut Studio| s.here_delete(&hx),
                            )),
                    ),
            );
        }
        c
    }
}

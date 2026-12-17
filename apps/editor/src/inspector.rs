//! The inspector (right): the properties of what is selected (the scene, an actor, a
//! text box).

use crate::look;

use super::*;

/// Beside what is in the panel.
const PAD: f32 = 10.0;

/// A collapsible group of the inspector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Transform,
    Path,
    Action,
    Text3d,
    Costume,
    Material,
    Sounds,
    Camera,
}

impl Section {
    fn key(self) -> &'static str {
        match self {
            Section::Transform => "sec-transform",
            Section::Path => "sec-path",
            Section::Action => "sec-action",
            Section::Text3d => "sec-text3d",
            Section::Costume => "sec-costume",
            Section::Material => "sec-material",
            Section::Sounds => "sec-sounds",
            Section::Camera => "sec-camera",
        }
    }
}

/// A row of buttons that goes on in the next line where the panel is too narrow for it.
pub(crate) fn buttons() -> El {
    row().w_full().flex_wrap().gap(6.0)
}

impl Studio {
    pub(crate) fn section_open(&self, id: Section) -> bool {
        !self.collapsed.contains(&id)
    }

    pub(crate) fn toggle_section(&mut self, id: Section) {
        if let Some(i) = self.collapsed.iter().position(|&c| c == id) {
            self.collapsed.remove(i);
        } else {
            self.collapsed.push(id);
        }
    }

    /// Whether the inspector shows the sounds at this frame (so they must be kept fresh).
    pub(crate) fn inspector_shows_sounds(&self) -> bool {
        self.layout.inspector
            && self.panel == Panel::Inspector
            && self.selected_text.is_none()
            && self.section_open(Section::Sounds)
    }

    /// A section: a header that collapses it (a chevron and `title`), then `body` while open.
    fn section(&self, theme: &Theme, id: Section, title: &str, body: impl FnOnce() -> El) -> El {
        let open = self.section_open(id);
        let header = row()
            .key(id.key())
            .role("button")
            .label(title)
            .help(if open { "Collapse" } else { "Expand" })
            .w_full()
            .gap(6.0)
            .center_y()
            .py(4.0)
            .px(2.0)
            .radius(4.0)
            .hover_fill(theme.hover)
            .cursor(mm_gui::rune::Cursor::Pointer)
            .focusable(true)
            .keyboard_focus_only()
            .on_press(move |s: &mut Studio| s.toggle_section(id))
            .child(
                mm_gui::rune::icon(
                    if open {
                        &icons::CHEVRON_DOWN
                    } else {
                        &icons::CHEVRON_RIGHT
                    },
                    14.0,
                )
                .color(theme.text_dim),
            )
            .child(heading(theme, title));
        // (The first one is right under the actor's name.)
        let first = match id {
            Section::Text3d => true,
            Section::Action => !self.selected_frame().is_some_and(|a| a.body.is_text()),
            _ => false,
        };
        let line = if first { 0.0 } else { 1.0 };
        let c = col()
            .w_full()
            .gap(6.0)
            .py(if first { 0.0 } else { 4.0 })
            .border_sides([line, 0.0, 0.0, 0.0], theme.panel_border)
            .child(header);
        if open { c.child(body()) } else { c }
    }

    pub(crate) fn right_panel(&self, theme: &Theme, width: f32) -> El {
        let mut foot = None;
        let mut head = None;
        let inner = width - 2.0 * PAD;
        let content = match self.panel {
            Panel::Materials => self.material_browser(theme),
            Panel::Inspector => match (self.selected_text, self.selected) {
                (Some(t), _) => self.text_panel(theme, t),
                (None, Some(arid)) => {
                    head = Some(self.actor_head(theme, arid));
                    // (Only an actor on the stage can be recorded.)
                    foot = (self.selected_frame().is_some()).then(|| self.record_footer(theme));
                    self.actor_panel(theme, arid, inner)
                }
                (None, None) => self.scene_panel(theme, inner),
            },
        };
        let mut body = col()
            .key("inspector-body")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(
                col()
                    .key("inspector-scroll")
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .px(PAD)
                    .py(8.0)
                    .gap(8.0)
                    .scroll(ScrollSpec::default())
                    .child(content),
            );
        if let Some(f) = foot {
            body = body.child(f);
        }
        if let Some(w) = self.recording() {
            // Over the sections, which stay as they are for after it.
            body = body.child(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .child(self.recording_panel(theme, w)),
            );
        }
        let mut c = col()
            .key("inspector")
            .role("region")
            .label("Inspector")
            .w(width)
            .h_full()
            .fill(theme.panel)
            .border_sides([0.0, 0.0, 0.0, 1.0], theme.panel_border);
        if let Some(h) = head {
            c = c.child(h);
        }
        c.child(body)
    }

    /// The selected actor's face and name, Delete and Done. What it is on the stage (its
    /// template, which an actor can be named differently from) is its tooltip.
    fn actor_head(&self, theme: &Theme, arid: i32) -> El {
        let small = self.fit().small();
        let name = self.actor_name(arid);
        let what = self.selected_frame().map_or_else(
            || name.clone(),
            |a| {
                let state = if a.frozen { "frozen" } else { "moving" };
                match a.body.template.name.trim() {
                    t if t == name.trim() => format!("{t} · {state}"),
                    t => format!("{} ({t}) · {state}", name.trim()),
                }
            },
        );
        let mut names = col()
            .key("actor-name")
            .role("status")
            .label(what.as_str())
            .help(what.as_str())
            .w(0.0)
            .grow(1.0)
            .min_w(0.0)
            .gap(1.0);
        if !small {
            names = names.child(
                mm_gui::text("SELECTED")
                    .font(look::SMALL_CAPS)
                    .color(theme.text_dim)
                    .max_lines(1),
            );
        }
        row()
            .key("actor-head")
            .w_full()
            .px(PAD)
            .py(if small { 6.0 } else { 10.0 })
            .gap(if small { 6.0 } else { 8.0 })
            .center_y()
            .border_sides([0.0, 0.0, 1.0, 0.0], theme.panel_border)
            .child(self.face(theme, arid, if small { 32.0 } else { 42.0 }))
            .child(
                names.child(
                    mm_gui::text(name)
                        .font(look::H1)
                        .color(theme.text)
                        .max_lines(1)
                        .truncate()
                        .min_w(0.0),
                ),
            )
            .child(icon_button(
                theme,
                "actor-delete",
                &icons::TRASH,
                "Delete actor",
                &["Delete"],
                false,
                |s: &mut Studio| s.delete_actor(),
            ))
            .child(tip(
                button(theme, "actor-deselect", "Done", |s: &mut Studio| {
                    s.selected = None
                })
                .px(8.0),
                "Deselect (show the scene)",
                &["Esc"],
            ))
    }

    /// Tiles two to a row.
    fn material_browser(&self, theme: &Theme) -> El {
        let tiles = self
            .catalog
            .materials
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let tag = m.tag;
                tile(
                    theme,
                    &format!("mtrl-{i}"),
                    m.image.as_ref(),
                    "",
                    false,
                    (64.0, 64.0),
                    move |s: &mut Studio| s.set_material(tag),
                )
            })
            .collect::<Vec<_>>();
        let mut grid = col().w_full().gap(4.0);
        let mut it = tiles.into_iter().peekable();
        while it.peek().is_some() {
            grid = grid.child(row().gap(4.0).children(it.by_ref().take(4)));
        }
        col()
            .w_full()
            .gap(8.0)
            .child(
                row()
                    .w_full()
                    .center_y()
                    .child(heading(theme, "Materials"))
                    .child(spacer())
                    .child(button(theme, "browser-close", "Close", |s: &mut Studio| {
                        s.panel = Panel::Inspector
                    })),
            )
            .child(
                caption(
                    theme,
                    format!(
                        "Click a material for body part {} of the selected actor.",
                        self.costume_set_here() + 1
                    ),
                )
                .wrap(),
            )
            .child(grid)
    }

    fn scene_panel(&self, theme: &Theme, width: f32) -> El {
        let Some(scene) = self.cursor().scene else {
            return col()
                .w_full()
                .gap(8.0)
                .child(heading(theme, "Movie"))
                .child(
                    caption(
                        theme,
                        "Add a scene: choose a set in the Sets panel, then a camera view.",
                    )
                    .wrap(),
                );
        };
        let info = self.project.doc().scene_info(scene).ok();
        let name = info.as_ref().map_or_else(String::new, |i| i.name.clone());
        let transition = info.as_ref().map_or(Transition::Dissolve, |i| i.transition);
        let camera = self.shown.as_ref().map(|s| s.state.camera);
        let mut c = col()
            .w_full()
            .gap(8.0)
            .child(heading(
                theme,
                format!("Scene {} of {}", scene + 1, self.scene_count()),
            ))
            .child(label(theme, name.trim().to_string()))
            .child(
                buttons()
                    .child(tip(
                        button(theme, "scene-dup", "Duplicate", |s: &mut Studio| {
                            s.duplicate_scene()
                        }),
                        "Duplicate this scene",
                        &[],
                    ))
                    .child(tip(
                        button(theme, "scene-up", "◀", |s: &mut Studio| s.move_scene(-1)),
                        "Move this scene earlier",
                        &[],
                    ))
                    .child(tip(
                        button(theme, "scene-down", "▶", |s: &mut Studio| s.move_scene(1)),
                        "Move this scene later",
                        &[],
                    ))
                    .child(tip(
                        button(theme, "scene-del", "Delete", |s: &mut Studio| {
                            s.delete_scene()
                        }),
                        "Delete this scene",
                        &[],
                    )),
            )
            .child(
                buttons()
                    .child(button(
                        theme,
                        "scene-bkgd",
                        "Background…",
                        |s: &mut Studio| {
                            s.bg_choice = None;
                            s.open_library(LibTab::Backgrounds);
                        },
                    ))
                    .child(button(
                        theme,
                        "scene-transition",
                        &format!("Transition: {}", transition_name(transition)),
                        |s: &mut Studio| s.cycle_transition(),
                    )),
            )
            .child(
                caption(
                    theme,
                    "Click an actor on the stage to select it; the Actors panel puts a new one \
                     on the stage.",
                )
                .wrap(),
            );
        if let Some(tag) = self.scene_background() {
            if let Some(b) = self.catalog.background(&tag) {
                c = c.child(caption(theme, format!("Background: {}", b.name)));
            }
            c = c.child(
                self.section(theme, Section::Camera, "Camera view at this frame", || {
                    self.camera_tiles(theme, "view", &tag, camera, width, |s, cam| {
                        s.set_camera(cam)
                    })
                }),
            );
        }
        c.child(self.sounds_section(theme, None))
    }

    fn actor_panel(&self, theme: &Theme, arid: i32, width: f32) -> El {
        let mut c = col().w_full().gap(8.0);
        let Some(a) = self.selected_frame() else {
            return c.child(caption(theme, "Not on stage at this frame.").wrap());
        };
        let body = a.body.clone();
        let template = body.template.clone();
        let frozen = a.frozen;
        if body.is_text() {
            c = c.child(self.section(theme, Section::Text3d, "3-D text", || {
                self.text3d_edit_section(theme, arid)
            }));
        }
        // Actions (the template's named ACTNs), previewed before they are applied: first, so that the
        // box and the list are in reach without scrolling.
        c = c.child(self.section(theme, Section::Action, "Action", || {
            self.action_section(theme, a, width)
        }));
        c = c
            .child(
                buttons()
                    .child(tip(
                        toggle_button(theme, "freeze", "Freeze", frozen, move |s: &mut Studio| {
                            s.selected_op(|arid| ActorOp::Freeze {
                                arid,
                                frozen: !frozen,
                            })
                        }),
                        "Freeze: stop (or restart) the action from this frame",
                        &[],
                    ))
                    .child(tip(
                        button(theme, "actor-exit", "Exit stage", |s: &mut Studio| {
                            s.selected_op(|arid| ActorOp::RemoveFromStage { arid })
                        }),
                        "Take the actor off stage from this frame",
                        &[],
                    )),
            )
            .child(
                buttons()
                    .child(tip(
                        button(theme, "actor-cut", "Cut", |s: &mut Studio| {
                            s.copy(true, false)
                        }),
                        "Cut",
                        &["Ctrl+X"],
                    ))
                    .child(tip(
                        button(theme, "actor-copy", "Copy", |s: &mut Studio| {
                            s.copy(false, false)
                        }),
                        "Copy",
                        &["Ctrl+C"],
                    ))
                    .child(tip(
                        button(theme, "actor-paste", "Paste", |s: &mut Studio| s.paste()),
                        "Paste",
                        &["Ctrl+V"],
                    )),
            );
        c = c.child(self.section(theme, Section::Transform, "Transform", || {
            let tool = self.transform_kind();
            let tools = gizmo::Kind::ALL.map(|k| {
                tip(
                    toggle_button(
                        theme,
                        &format!("with-{}", k.name().to_lowercase()),
                        k.name(),
                        tool == Some(k),
                        move |s: &mut Studio| {
                            s.set_tool(match s.transform_kind() == Some(k) {
                                true => Tool::Select,
                                false => Tool::Transform(k),
                            })
                        },
                    ),
                    k.tip(),
                    &[k.key()],
                )
            });
            col()
                .w_full()
                .gap(6.0)
                .child(caption(theme, "With the mouse, on the stage:"))
                .child(buttons().children(tools))
                .child(caption(theme, "By one step:"))
                .child(
                    buttons()
                        // Words, not ⟲ ⟳: the web build's fonts lack those.
                        .child(tip(
                            button(theme, "rot-left", "Turn left", |s: &mut Studio| {
                                s.rotate(0.0, 45.0)
                            }),
                            "Turn 45° to the left",
                            &[],
                        ))
                        .child(tip(
                            button(theme, "rot-right", "Turn right", |s: &mut Studio| {
                                s.rotate(0.0, -45.0)
                            }),
                            "Turn 45° to the right",
                            &[],
                        ))
                        .child(tip(
                            button(theme, "tilt", "Tilt", |s: &mut Studio| s.rotate(30.0, 0.0)),
                            "Tilt 30° forward",
                            &[],
                        )),
                )
                .child(
                    buttons()
                        .child(button(theme, "size-down", "Smaller", |s: &mut Studio| {
                            s.resize(0.8)
                        }))
                        .child(button(theme, "size-up", "Bigger", |s: &mut Studio| {
                            s.resize(1.25)
                        }))
                        .child(tip(
                            button(theme, "normalize", "Reset", move |s: &mut Studio| {
                                s.selected_op(|arid| ActorOp::Normalize {
                                    arid,
                                    size: true,
                                    rotate: true,
                                })
                            }),
                            "Undo the size and rotation changes",
                            &[],
                        )),
                )
                // Squash and stretch (`toolSquashStretch`).
                .child(
                    buttons()
                        .child(button(theme, "squash", "Squash", |s: &mut Studio| {
                            s.squash(1.25)
                        }))
                        .child(button(theme, "stretch", "Stretch", |s: &mut Studio| {
                            s.squash(0.8)
                        })),
                )
        }));
        // The path: record from this frame (re-recording the rest), points, what a drag
        // moves.
        let scope = match self.move_scope {
            MoveScope::FromHere => "from here",
            MoveScope::Subroute => "this subroute",
            MoveScope::Scene => "whole scene",
        };
        c = c.child(self.section(theme, Section::Path, "Path", || {
            col()
                .w_full()
                .gap(6.0)
                .child(
                    buttons()
                        .child(tip(
                            toggle_button(
                                theme,
                                "path-record",
                                "● Record from here",
                                self.tool == Tool::Record,
                                |s: &mut Studio| s.set_tool(Tool::Record),
                            ),
                            "Drag on the stage to record the path from this frame",
                            &["R"],
                        ))
                        .child(tip(
                            toggle_button(
                                theme,
                                "path-points",
                                "Points",
                                self.tool == Tool::Points,
                                |s: &mut Studio| s.set_tool(Tool::Points),
                            ),
                            "Click on the stage to place the path point by point",
                            &["P"],
                        )),
                )
                .child(
                    buttons()
                        .child(tip(
                            button(
                                theme,
                                "move-scope",
                                &format!("Drag moves: {scope}"),
                                |s: &mut Studio| {
                                    s.move_scope = match s.move_scope {
                                        MoveScope::FromHere => MoveScope::Subroute,
                                        MoveScope::Subroute => MoveScope::Scene,
                                        MoveScope::Scene => MoveScope::FromHere,
                                    }
                                },
                            ),
                            "What dragging the actor on the stage moves",
                            &[],
                        ))
                        .child(button(
                            theme,
                            "actor-copy-path",
                            "Copy path",
                            |s: &mut Studio| s.copy_path(false),
                        )),
                )
        }));
        // Costumes: each body part set's custom materials (GGCM), as the costume tool
        // cycles them.
        if template.costumes.iter().any(|c| c.len() >= 2) {
            c = c.child(self.section(theme, Section::Costume, "Costume", || {
                let mut costumes = col().w_full().gap(4.0);
                for (set, cmids) in template.costumes.iter().enumerate() {
                    if cmids.len() < 2 {
                        continue;
                    }
                    let cur = a.parts.iter().find_map(|p| match p.material {
                        PartMaterial::Custom { cmid, .. } if p.set == set => Some(cmid),
                        _ => None,
                    });
                    let k = cur
                        .and_then(|c| cmids.iter().position(|&m| m == c))
                        .unwrap_or(0);
                    let prev = cmids[(k + cmids.len() - 1) % cmids.len()] as i32;
                    let next = cmids[(k + 1) % cmids.len()] as i32;
                    costumes = costumes.child(
                        row()
                            .gap(6.0)
                            .center_y()
                            .child(
                                caption(
                                    theme,
                                    format!("Part {} ({}/{})", set + 1, k + 1, cmids.len()),
                                )
                                .w(110.0),
                            )
                            .child(button(
                                theme,
                                &format!("cost-{set}-prev"),
                                "◀",
                                move |s: &mut Studio| s.set_costume(prev),
                            ))
                            .child(button(
                                theme,
                                &format!("cost-{set}-next"),
                                "▶",
                                move |s: &mut Studio| s.set_costume(next),
                            )),
                    );
                }
                costumes
            }));
        }
        // Generic materials on a body part set (`Costume::Generic`).
        let sets = template.costumes.len().max(1);
        let set = self.costume_set_here().min(sets - 1);
        c = c.child(self.section(theme, Section::Material, "Material", || {
            row()
                .gap(6.0)
                .center_y()
                .child(button(theme, "set-prev", "◀", move |s: &mut Studio| {
                    s.costume_set = (Some(arid), (set + sets - 1) % sets)
                }))
                .child(caption(theme, format!("Body part {} of {sets}", set + 1)))
                .child(button(theme, "set-next", "▶", move |s: &mut Studio| {
                    s.costume_set = (Some(arid), (set + 1) % sets)
                }))
                .child(button(
                    theme,
                    "materials",
                    "Materials…",
                    |s: &mut Studio| s.panel = Panel::Materials,
                ))
        }));
        c.child(self.sounds_section(theme, Some(arid)))
    }

    /// The sounds at this frame (the actor's, if `only`), and a way to add one.
    fn sounds_section(&self, theme: &Theme, only: Option<i32>) -> El {
        self.section(theme, Section::Sounds, "Sounds", || {
            col()
                .w_full()
                .gap(6.0)
                .child(self.sounds_here_view(theme, only, true))
                .child(button(
                    theme,
                    "insp-add-sound",
                    "Add a sound…",
                    move |s: &mut Studio| {
                        s.sound.on_actor = only.is_some();
                        s.open_library(LibTab::Sounds);
                    },
                ))
        })
    }
}

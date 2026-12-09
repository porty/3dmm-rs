//! The inspector (right): the properties of what is selected (the scene, an actor, a
//! text box).

use super::*;

impl Studio {
    pub(crate) fn right_panel(&self, theme: &Theme, width: f32) -> El {
        let content = match self.panel {
            Panel::Materials => self.material_browser(theme),
            #[cfg(target_arch = "wasm32")]
            Panel::Samples => self.samples_panel(theme),
            Panel::Inspector => match (self.selected_text, self.selected) {
                (Some(t), _) => self.text_panel(theme, t),
                (None, Some(arid)) => self.actor_panel(theme, arid),
                (None, None) => self.scene_panel(theme, width - 20.0),
            },
        };
        col()
            .key("inspector")
            .w(width)
            .h_full()
            .padding(10.0)
            .gap(8.0)
            .fill(theme.panel)
            .border(1.0, theme.panel_border)
            .child(
                col()
                    .key("inspector-scroll")
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .gap(8.0)
                    .scroll(ScrollSpec::default())
                    .child(content),
            )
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
                        "Add a scene: Add scene (below the stage) or the library's Backgrounds \
                         tab, then a camera view.",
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
                row()
                    .gap(6.0)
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
                row()
                    .gap(6.0)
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
                    "Click an actor on the stage to select it; the library's Actors tab puts a \
                     new one on stage.",
                )
                .wrap(),
            );
        if let Some(tag) = self.scene_background() {
            if let Some(b) = self.catalog.background(&tag) {
                c = c.child(caption(theme, format!("Background: {}", b.name)));
            }
            c = c
                .child(heading(theme, "Camera view at this frame"))
                .child(
                    self.camera_tiles(theme, "view", &tag, camera, width, |s, cam| {
                        s.set_camera(cam)
                    }),
                );
        }
        c
    }

    fn actor_panel(&self, theme: &Theme, arid: i32) -> El {
        let mut c = col().w_full().gap(8.0).child(
            row()
                .w_full()
                .center_y()
                .child(heading(theme, self.actor_name(arid)))
                .child(spacer())
                .child(button(theme, "actor-deselect", "Done", |s: &mut Studio| {
                    s.selected = None
                })),
        );
        let Some(a) = self.selected_frame() else {
            return c
                .child(caption(theme, "Not on stage at this frame.").wrap())
                .child(button(
                    theme,
                    "actor-delete",
                    "Delete actor",
                    |s: &mut Studio| s.delete_actor(),
                ));
        };
        let body = a.body.clone();
        let template = &body.template;
        let frozen = a.frozen;
        let action = a.action;
        c = c
            .child(caption(
                theme,
                format!(
                    "{} · {}",
                    template.name.trim(),
                    if frozen { "frozen" } else { "moving" }
                ),
            ))
            .child(
                row()
                    .gap(6.0)
                    .child(button(theme, "actor-cut", "Cut", |s: &mut Studio| {
                        s.copy(true, false)
                    }))
                    .child(button(theme, "actor-copy", "Copy", |s: &mut Studio| {
                        s.copy(false, false)
                    }))
                    .child(button(
                        theme,
                        "actor-copy-path",
                        "Copy path",
                        |s: &mut Studio| s.copy_path(false),
                    ))
                    .child(button(theme, "actor-paste", "Paste", |s: &mut Studio| {
                        s.paste()
                    })),
            )
            .child(
                row()
                    .gap(6.0)
                    .child(button(theme, "rot-left", "⟲ 45°", |s: &mut Studio| {
                        s.rotate(0.0, 45.0)
                    }))
                    .child(button(theme, "rot-right", "⟳ 45°", |s: &mut Studio| {
                        s.rotate(0.0, -45.0)
                    }))
                    .child(button(theme, "tilt", "Tilt", |s: &mut Studio| {
                        s.rotate(-30.0, 0.0)
                    })),
            )
            .child(
                row()
                    .gap(6.0)
                    .child(button(theme, "size-down", "Smaller", |s: &mut Studio| {
                        s.resize(0.8)
                    }))
                    .child(button(theme, "size-up", "Bigger", |s: &mut Studio| {
                        s.resize(1.25)
                    }))
                    .child(button(
                        theme,
                        "normalize",
                        "Reset",
                        move |s: &mut Studio| {
                            s.selected_op(|arid| ActorOp::Normalize {
                                arid,
                                size: true,
                                rotate: true,
                            })
                        },
                    )),
            )
            .child(
                row()
                    .gap(6.0)
                    .child(toggle_button(
                        theme,
                        "freeze",
                        "Freeze",
                        frozen,
                        move |s: &mut Studio| {
                            s.selected_op(|arid| ActorOp::Freeze {
                                arid,
                                frozen: !frozen,
                            })
                        },
                    ))
                    .child(button(
                        theme,
                        "actor-exit",
                        "Exit stage",
                        |s: &mut Studio| s.selected_op(|arid| ActorOp::RemoveFromStage { arid }),
                    ))
                    .child(button(theme, "actor-delete", "Delete", |s: &mut Studio| {
                        s.delete_actor()
                    })),
            );
        if body.is_text() {
            c = c.child(self.text3d_edit_section(theme, arid));
        }
        // Squash and stretch (`toolSquashStretch`).
        c = c.child(
            row()
                .gap(6.0)
                .child(button(theme, "squash", "Squash", |s: &mut Studio| {
                    s.squash(1.25)
                }))
                .child(button(theme, "stretch", "Stretch", |s: &mut Studio| {
                    s.squash(0.8)
                })),
        );
        // The path: record from this frame (re-recording the rest), points, what a drag
        // moves.
        let scope = match self.move_scope {
            MoveScope::FromHere => "from here",
            MoveScope::Subroute => "this subroute",
            MoveScope::Scene => "whole scene",
        };
        c = c
            .child(heading(theme, "Path"))
            .child(
                row()
                    .gap(6.0)
                    .child(toggle_button(
                        theme,
                        "path-record",
                        "● Record from here",
                        self.tool == Tool::Record,
                        |s: &mut Studio| s.set_tool(Tool::Record),
                    ))
                    .child(toggle_button(
                        theme,
                        "path-points",
                        "Points",
                        self.tool == Tool::Points,
                        |s: &mut Studio| s.set_tool(Tool::Points),
                    )),
            )
            .child(button(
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
            ));
        // Actions (the template's named ACTNs).
        let names: Vec<String> = template
            .actions
            .iter()
            .map(|a| a.name.trim().to_string())
            .collect();
        let n = names.len();
        c = c.child(heading(theme, "Action")).child(
            col().w_full().h((n.min(8) as f32) * 26.0 + 4.0).child(list(
                theme,
                "actions",
                n,
                usize::try_from(action).ok().filter(|&i| i < n),
                move |_: &Studio, i| names.get(i).cloned().unwrap_or_default(),
                |s: &mut Studio, i| s.set_action(i as i32),
            )),
        );
        // Costumes: each body part set's custom materials (GGCM), as the costume tool
        // cycles them.
        let mut costumes = col().w_full().gap(4.0);
        let mut any = false;
        for (set, cmids) in template.costumes.iter().enumerate() {
            if cmids.len() < 2 {
                continue;
            }
            any = true;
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
        if any {
            c = c.child(heading(theme, "Costume")).child(costumes);
        }
        // Generic materials on a body part set (`Costume::Generic`).
        let sets = template.costumes.len().max(1);
        let set = self.costume_set_here().min(sets - 1);
        c.child(heading(theme, "Material")).child(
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
                )),
        )
    }
}

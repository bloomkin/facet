use super::{Theme, caption, information};
use crate::{Document, Viewer};
use rune::{El, ScrollSpec, Tx, col, row, spacer};

fn action(t: &Theme, title: &'static str, apply: impl Fn(&mut Document) + 'static) -> El {
    row()
        .key(title)
        .h(26.)
        .px(8.)
        .center()
        .radius(6.)
        .fill(t.accent.alpha(0.09))
        .hover(t.accent.alpha(0.18))
        .child(caption(title, t.accent))
        .on_press(move |s: &mut Viewer, tx: &mut Tx| {
            tx.instant();
            apply(s.document.as_mut().unwrap());
            if s.toolbar.panel == Some(super::Panel::Hidden) {
                s.toolbar.panel = None;
            }
            crate::macos::refresh(s);
        })
}

fn fields(t: &Theme, fields: &[(String, String)]) -> El {
    let mut list = col().w_full().gap(5.);
    for (name, value) in fields {
        list = list.child(
            col()
                .w_full()
                .child(caption(name, t.foreground.alpha(0.65)).wrap_anywhere())
                .child(caption(value, t.foreground).wrap_anywhere()),
        );
    }
    list
}

fn truncated(label: impl Into<String>, color: rune::Color) -> El {
    caption(label, color).max_lines(1).truncate_fade().shrink()
}

fn tree_row(t: &Theme, indices: std::ops::Range<u32>) -> El {
    row()
        .w_full()
        .h(26.)
        .center_y()
        .radius(6.)
        .hover(t.foreground.alpha(0.09))
        .on_hover_change(move |viewer: &mut Viewer, inside, tx| {
            let toolbar = &mut viewer.toolbar;
            if toolbar.panel != Some(super::Panel::Info) {
                return;
            }
            if inside {
                toolbar.tree_hover = Some(indices.clone());
            } else if toolbar.tree_hover.as_ref() == Some(&indices) {
                toolbar.tree_hover = None;
            }
            tx.instant();
        })
}

pub(super) fn view(t: &Theme, doc: &Document, height: f32) -> El {
    let mesh = &doc.mesh;
    let parts = &mesh.components;
    let state = &doc.inspection;
    if parts.is_empty() {
        return information(t, mesh.info);
    }
    let mut buttons = row().w_full().center_y().gap(6.);
    if !state.selected.is_empty() {
        if state.selected.len() > 1 {
            buttons = buttons.child(caption(
                format!("{} selected", state.selected.len()),
                t.foreground,
            ));
        }
        if let Some(visibility) = state.visibility_action(parts.len()) {
            buttons = buttons.child(action(
                t,
                if visibility == crate::components::VisibilityAction::Hide {
                    "Hide"
                } else {
                    "Show"
                },
                |d| d.inspection.toggle_hidden(d.mesh.components.len()),
            ));
        }
        if parts.len() > 1 {
            buttons = buttons.child(action(
                t,
                if state.isolated == state.selected {
                    "Exit"
                } else {
                    "Isolate"
                },
                |d| d.inspection.toggle_isolation(),
            ));
        }
    } else {
        buttons = buttons.child(caption(
            format!(
                "{} {}",
                parts.len(),
                if mesh.info.segments > 0 {
                    if parts.len() == 1 { "layer" } else { "layers" }
                } else {
                    "components"
                }
            ),
            t.foreground,
        ));
    }
    let details = col()
        .w_full()
        .gap(6.)
        .child(information(t, mesh.info).w_full().padding(0.))
        .child(fields(t, &mesh.properties));
    if state.filtered() {
        buttons = buttons
            .child(spacer())
            .child(action(t, "Show all", |d| d.inspection.show_all()));
    }
    let mut rows = col().w_full();
    let indent = |path: &str| 6. + path.matches('/').count().min(6) as f32 * 12.;
    let mut previous: &str = "";
    for (i, part) in parts.iter().enumerate() {
        let mut start = 0;
        let mut hidden = false;
        for (end, _) in part.path.match_indices('/') {
            let prefix = &part.path[..=end];
            let collapsed = state.collapsed.contains(prefix);
            if !previous.starts_with(prefix) {
                let name = part.path[start..end].split('@').next().unwrap();
                let key = prefix.to_owned();
                let arrow = if collapsed { "▸" } else { "▾" };
                // Assembly descendants occupy consecutive triangle ranges in file order.
                let end_index = parts[i + 1..]
                    .iter()
                    .take_while(|p| p.path.starts_with(prefix))
                    .last()
                    .unwrap_or(part)
                    .indices
                    .end;
                rows = rows.child(
                    tree_row(t, part.indices.start..end_index)
                        .key(format!("group-{i}-{end}"))
                        .pl(indent(prefix) - 12.)
                        .child(truncated(
                            format!("{arrow}  {name}"),
                            t.foreground.alpha(0.75),
                        ))
                        .on_press(move |s: &mut Viewer, tx: &mut Tx| {
                            tx.instant();
                            let groups = &mut s.document.as_mut().unwrap().inspection.collapsed;
                            if !groups.remove(&key) {
                                groups.insert(key.clone());
                            }
                        }),
                );
            }
            if collapsed {
                hidden = true;
                break;
            }
            start = end + 1;
        }
        previous = &part.path;
        if hidden {
            continue;
        }
        let selected = state.selected.contains(&i);
        let fg = if !state.visible(i) {
            t.foreground.alpha(0.4)
        } else if selected {
            t.accent
        } else {
            t.foreground
        };
        rows = rows.child(
            tree_row(t, part.indices.clone())
                .key(format!("component-{i}"))
                .pl(indent(&part.path))
                .fill(t.accent.alpha(if selected { 0.14 } else { 0. }))
                .help(part.path.clone())
                .child(truncated(&part.name, fg))
                .on_press(move |s: &mut Viewer, tx: &mut Tx| {
                    tx.instant();
                    s.document
                        .as_mut()
                        .unwrap()
                        .inspection
                        .select(Some(i), tx.mods().shift);
                    crate::macos::refresh(s);
                }),
        );
    }
    let space = (height - 160.).clamp(120., 480.);
    let (detail_height, list_height) = if mesh.info.segments > 0 {
        let details = (76. + mesh.properties.len() as f32 * 42.).min(space * 0.6);
        (
            details,
            (parts.len() as f32 * 26. + 2.).min(space - details),
        )
    } else {
        (space * 0.43, space * 0.57)
    };
    let scroll = |key: &'static str, h, content| {
        col()
            .w_full()
            .key(key)
            .h(h)
            .scroll(ScrollSpec::default())
            .child(content)
    };
    col()
        .w(320.)
        .padding(12.)
        .gap(8.)
        .child(buttons)
        .child(scroll("model-details", detail_height, details))
        .child(rune::el().w_full().h(1.).fill(t.foreground.alpha(0.14)))
        .child(scroll("component-list", list_height, rows))
}

pub(super) fn component(t: &Theme, viewer: &Viewer, i: usize, width: f32, height: f32) -> El {
    use glam::{Vec2, Vec3};
    let part = &viewer.document.as_ref().unwrap().mesh.components[i];
    let [lo, hi] = part.bounds;
    let size = Vec2::new(width, height);
    let matrix = viewer.camera.view_projection(width / height);
    let (mut min, mut max) = (size, Vec2::ZERO);
    for x in [lo.x, hi.x] {
        for y in [lo.y, hi.y] {
            for z in [lo.z, hi.z] {
                let p = matrix.project_point3(Vec3::new(x, y, z));
                let screen =
                    ((Vec2::new(p.x, -p.y) + Vec2::ONE) * 0.5 * size).clamp(Vec2::ZERO, size);
                min = min.min(screen);
                max = max.max(screen);
            }
        }
    }
    const PANEL_WIDTH: f32 = 260.;
    const GAP: f32 = 12.;
    // If neither side fits, overlap the selection on the side with more room.
    let right = width - max.x;
    let x = if right >= PANEL_WIDTH + 2. * GAP || right >= min.x {
        max.x + GAP
    } else {
        min.x - GAP - PANEL_WIDTH
    };
    let x = x.clamp(GAP, width - PANEL_WIDTH - GAP);
    let rect = [x, min.y, 0., max.y - min.y];
    let content = col()
        .w_full()
        .gap(9.)
        .child(caption(&part.name, t.accent).wrap_anywhere())
        .child(fields(t, &part.details));
    t.panel(
        col().w(PANEL_WIDTH).padding(12.).child(
            col()
                .key("component-details")
                .w_full()
                .max_h((height - 64.).min(280.))
                .scroll(ScrollSpec::default())
                .child(content),
        ),
    )
    .key("component-panel")
    .anchored_rect(rect, rune::Side::Right, rune::Align::Center, 0.)
    .anchored_in("viewport")
    .anchored_margin(GAP)
}

pub fn visibility(t: &Theme, doc: &Document, toolbar: &super::State, height: f32) -> El {
    let expanded = toolbar.panel == Some(super::Panel::Hidden);
    let state = &doc.inspection;
    let mut bar = row().center_y().gap(6.);
    if !state.isolated.is_empty() {
        bar = bar.child(caption("Isolated", t.foreground)).child(
            action(t, "Exit", |d| d.inspection.isolated.clear()).help(
                if state.selected.is_empty() {
                    "Exit isolation"
                } else {
                    "Exit isolation (I)"
                },
            ),
        );
    } else {
        let arrow = if expanded { "▴" } else { "▾" };
        bar = bar.child(
            row()
                .key("hidden-count")
                .h(26.)
                .center_y()
                .px(5.)
                .radius(6.)
                .hover(t.foreground.alpha(0.09))
                .child(caption(
                    if state.hidden().len() == 0 {
                        format!("All visible  {arrow}")
                    } else {
                        format!("{} hidden  {arrow}", state.hidden().len())
                    },
                    t.foreground,
                ))
                .on_press(|s: &mut Viewer, tx: &mut Tx| {
                    tx.instant();
                    super::Action::Panel(super::Panel::Hidden).apply(s);
                }),
        );
    }
    if state.hidden().len() > 0 {
        bar = bar.child(action(t, "Show all", |d| d.inspection.show_all()));
    }
    let mut panel = col()
        .absolute(14., 14.)
        .key("visibility")
        .padding(6.)
        .gap(4.)
        .child(bar);
    if expanded && state.isolated.is_empty() {
        let mut rows = col().w_full();
        for &i in toolbar.rows.keys() {
            let part = &doc.mesh.components[i];
            rows = rows.child(
                row()
                    .key(format!("restore-{i}"))
                    .w_full()
                    .h(28.)
                    .center_y()
                    .px(6.)
                    .gap(8.)
                    .radius(6.)
                    .hover(t.foreground.alpha(0.09))
                    .help(part.path.clone())
                    .child(truncated(&part.name, t.foreground))
                    .child(spacer())
                    .child(caption(
                        if state.visible(i) { "Hide" } else { "Show" },
                        t.accent,
                    ))
                    .on_hover_change(move |s: &mut Viewer, inside, tx| {
                        if s.toolbar.panel != Some(super::Panel::Hidden) {
                            return;
                        }
                        let Some(due) = s.toolbar.rows.get_mut(&i) else {
                            return;
                        };
                        if inside {
                            s.toolbar.hovered = Some(i);
                            *due = None;
                        } else {
                            if s.toolbar.hovered == Some(i) {
                                s.toolbar.hovered = None;
                            }
                            if s.document.as_ref().unwrap().inspection.visible(i) {
                                let delay = std::time::Duration::from_millis(400);
                                *due = Some(std::time::Instant::now() + delay);
                                tx.wake_after(delay);
                            }
                        }
                        tx.instant();
                    })
                    .on_press(move |s: &mut Viewer, tx: &mut Tx| {
                        tx.instant();
                        let state = &mut s.document.as_mut().unwrap().inspection;
                        state.toggle_row(i);
                        crate::macos::refresh(s);
                    }),
            );
        }
        let h = (28. * toolbar.rows.len() as f32)
            .min(252.)
            .min(height - 150.);
        panel = panel.child(
            col()
                .w(260.)
                .h(h)
                .key("hidden-list")
                .scroll(ScrollSpec::default())
                .child(rows),
        );
    }
    t.panel(panel)
}

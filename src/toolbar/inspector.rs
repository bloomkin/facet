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

pub(super) fn view(t: &Theme, doc: &Document, height: f32) -> El {
    let mesh = &doc.mesh;
    let parts = &mesh.components;
    let state = &doc.inspection;
    if parts.is_empty() {
        return information(t, mesh.info);
    }
    let mut buttons = row().w_full().center_y().gap(6.);
    let details = if let Some(i) = state.selected {
        let part = &parts[i];
        buttons = buttons
            .child(action(t, "Model", |d| d.inspection.selected = None))
            .child(action(
                t,
                if state.visible(i) { "Hide" } else { "Show" },
                move |d| {
                    let hidden = &mut d.inspection.hidden;
                    hidden.resize(d.mesh.components.len(), false);
                    hidden[i] = !hidden[i];
                },
            ))
            .child(action(t, "Isolate", move |d| {
                d.inspection.hidden = vec![true; d.mesh.components.len()];
                d.inspection.hidden[i] = false;
            }));
        col()
            .w_full()
            .gap(6.)
            .child(caption(&part.name, t.accent).wrap_anywhere())
            .child(fields(t, &part.details))
    } else {
        buttons = buttons.child(caption(format!("{} components", parts.len()), t.foreground));
        col()
            .w_full()
            .gap(6.)
            .child(information(t, mesh.info).w_full().padding(0.))
            .child(fields(t, &mesh.properties))
    };
    if state.hidden.contains(&true) {
        buttons = buttons
            .child(spacer())
            .child(action(t, "Show all", |d| d.inspection.hidden.clear()));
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
                rows = rows.child(
                    row()
                        .key(format!("group-{i}-{end}"))
                        .w_full()
                        .h(26.)
                        .center_y()
                        .pl(indent(prefix) - 12.)
                        .radius(6.)
                        .hover(t.foreground.alpha(0.09))
                        .child(
                            caption(format!("{arrow}  {name}"), t.foreground.alpha(0.75))
                                .max_lines(1)
                                .truncate_fade()
                                .shrink(),
                        )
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
        let selected = state.selected == Some(i);
        let fg = if !state.visible(i) {
            t.foreground.alpha(0.4)
        } else if selected {
            t.accent
        } else {
            t.foreground
        };
        rows = rows.child(
            row()
                .key(format!("component-{i}"))
                .w_full()
                .h(26.)
                .center_y()
                .pl(indent(&part.path))
                .radius(6.)
                .fill(t.accent.alpha(if selected { 0.14 } else { 0. }))
                .hover(t.foreground.alpha(0.09))
                .help(part.path.clone())
                .child(
                    caption(&part.name, fg)
                        .max_lines(1)
                        .truncate_fade()
                        .shrink(),
                )
                .on_press(move |s: &mut Viewer, tx: &mut Tx| {
                    tx.instant();
                    s.document.as_mut().unwrap().inspection.selected = Some(i);
                    tx.scroll_to_instant("component-details", 0., 0.);
                }),
        );
    }
    let space = (height - 160.).clamp(120., 480.);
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
        .child(scroll("component-details", space * 0.43, details))
        .child(rune::el().w_full().h(1.).fill(t.foreground.alpha(0.14)))
        .child(scroll("component-list", space * 0.57, rows))
}

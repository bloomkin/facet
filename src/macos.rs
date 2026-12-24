mod cli;
pub mod pointer;
mod updater;

use crate::{
    Mode, Viewer,
    camera::View,
    open_files,
    toolbar::{self, Action, Panel},
};
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::{NSAlert, NSDocumentController};
use objc2_foundation::{NSString, NSURL};
use rune::{App, FileDialogOptions, MenuItem, Tx};
use std::{cell::RefCell, collections::HashMap, path::Path};

// AppKit owns one recent list and launcher installation for all document windows.
// View shortcuts should only need the cached menu items.
thread_local! {
    static RECENT: RefCell<Vec<MenuItem<Viewer>>> = RefCell::new(recent_items());
    static LAUNCHER: RefCell<MenuItem<Viewer>> = RefCell::new(cli::menu_item());
}

fn refresh_recent(viewer: &Viewer) {
    RECENT.with(|items| items.replace(recent_items()));
    refresh(viewer);
}

fn refresh_launcher(viewer: &Viewer) {
    LAUNCHER.with(|item| item.replace(cli::menu_item()));
    refresh(viewer);
}

pub fn configure(mut app: App<Viewer>, viewer: &Viewer) -> App<Viewer> {
    if updater::configured() {
        app.handle().update(|_, _| updater::start());
    }
    for item in menu(viewer) {
        app = app.menu_item(item);
    }
    app.on_open_files(open_files)
        .on_focus(|viewer, focused, _| {
            // Each window owns its Rune menu, but AppKit shares one recent document list.
            if focused {
                pointer::focus();
                LAUNCHER.with(|item| item.replace(cli::menu_item()));
                refresh_recent(viewer);
            } else {
                viewer.navigation = Default::default();
            }
        })
}

pub fn choose_files(tx: &mut Tx) {
    let options = FileDialogOptions::default().filter(
        "CAD Files",
        &[
            "3mf", "brep", "brp", "dxf", "glb", "gltf", "obj", "ply", "sldasm", "sldprt", "step",
            "stl", "stp", "stpz", "svg",
        ],
    );
    tx.open_files(options, |viewer, result, tx| {
        let paths = result.unwrap_or_else(|error| {
            alert("Couldn’t open the file picker", &error.to_string());
            None
        });
        open_files(viewer, paths.as_deref().unwrap_or_default(), tx);
    });
}

fn documents() -> Retained<NSDocumentController> {
    NSDocumentController::sharedDocumentController(MainThreadMarker::new().unwrap())
}

pub fn note_opened(path: &Path, viewer: &Viewer) {
    if let Some(url) = NSURL::from_file_path(path) {
        documents().noteNewRecentDocumentURL(&url);
    }
    refresh_recent(viewer);
}

pub fn refresh(viewer: &Viewer) {
    if let Err(error) = viewer.handle.set_menu(menu(viewer)) {
        eprintln!("facet: {error}");
    }
}

fn menu(viewer: &Viewer) -> Vec<MenuItem<Viewer>> {
    let mut items = vec![
        MenuItem::new("Open…", |_, tx| choose_files(tx))
            .key_equivalent("mod+o".parse().unwrap())
            .menu("File"),
        MenuItem::submenu("Open Recent", RECENT.with_borrow(Clone::clone)).menu("File"),
    ];
    items.extend(view_menu(viewer));
    items.push(LAUNCHER.with_borrow(Clone::clone));
    if updater::configured() {
        items.push(MenuItem::new("Check for Updates…", |_, _| {
            updater::check()
        }));
    }
    items
}

fn view_menu(viewer: &Viewer) -> Vec<MenuItem<Viewer>> {
    let mut items = Vec::new();
    let enabled = viewer.document.is_some();
    for &(action, label, key) in toolbar::COMMANDS {
        if viewer.drawing()
            && matches!(
                action,
                Action::Projection | Action::Mode(_) | Action::Panel(Panel::Views) | Action::Axes
            )
        {
            continue;
        }
        if matches!(
            action,
            Action::Projection
                | Action::Mode(Mode::Solid)
                | Action::Grid
                | Action::Panel(Panel::Colors)
        ) {
            items.push(MenuItem::separator().menu("View"));
        }
        let item = MenuItem::with_action(label, move |s: &mut Viewer, tx| {
            tx.instant();
            action.apply(s);
        })
        .menu("View")
        .enabled(action.enabled(viewer));
        let item = match action {
            Action::Isolate if viewer.nothing_selected() => item,
            Action::Inspect if viewer.nothing_selected() => {
                item.key_equivalent("i".parse().unwrap()).keys_first()
            }
            _ => item.key_equivalent(key.parse().unwrap()).keys_first(),
        };
        items.push(match action {
            Action::Fit | Action::Reset | Action::Hide | Action::Isolate => item,
            _ => item.checked(action.selected(viewer)),
        });
        match action {
            Action::Fit if !viewer.drawing() => items.push(
                MenuItem::new("Zoom to Face", |viewer, tx| {
                    if crate::navigation::align(viewer, true) {
                        tx.instant();
                    }
                })
                .menu("View")
                .enabled(enabled)
                .key_equivalent("space".parse().unwrap())
                .keys_first(),
            ),
            Action::Panel(Panel::Views) => {
                for (index, (view, label)) in View::STANDARD.into_iter().enumerate() {
                    items.push(
                        MenuItem::with_action(label, move |viewer: &mut Viewer, tx| {
                            viewer.select_view(view, tx)
                        })
                        .key_equivalent(format!("mod+{}", index + 1).parse().unwrap())
                        .enabled(enabled)
                        .menu("View"),
                    );
                }
            }
            Action::Panel(Panel::Colors) => {
                for (name, model, current) in [
                    ("Model Color", true, viewer.display.model),
                    ("Background Color", false, viewer.display.background),
                ] {
                    let colors = toolbar::swatches().map(|(title, paint)| {
                        let rgb = paint.map(|c| [c.r, c.g, c.b]);
                        MenuItem::with_action(title, move |s, tx| {
                            tx.instant();
                            toolbar::select_color(s, model, rgb);
                        })
                        .id(format!("{name}-{title}"))
                        .checked(current == rgb)
                    });
                    items.push(
                        MenuItem::submenu(name, colors)
                            .enabled(enabled)
                            .menu("View"),
                    );
                }
            }
            _ => {}
        }
    }
    items.push(
        MenuItem::new("Close Panel", |s, tx| {
            tx.instant();
            toolbar::dismiss(s);
        })
        .enabled(viewer.toolbar.panel.is_some())
        .key_equivalent("escape".parse().unwrap())
        .keys_first()
        .menu("View"),
    );
    items
}

fn recent_items() -> Vec<MenuItem<Viewer>> {
    let controller = documents();
    if controller.maximumRecentDocumentCount() == 0 {
        return vec![
            MenuItem::new("Recent Documents Disabled in System Settings", |_, _| {}).enabled(false),
        ];
    }
    let paths: Vec<_> = controller
        .recentDocumentURLs()
        .to_vec()
        .into_iter()
        .filter_map(|url| url.to_file_path())
        .collect();
    let mut counts = HashMap::new();
    for path in &paths {
        *counts
            .entry(path.file_name().unwrap_or_default())
            .or_insert(0) += 1;
    }
    let mut recent = Vec::new();
    for (index, path) in paths.iter().enumerate() {
        let name = path.file_name().unwrap_or_default();
        let title = if counts[name] > 1 {
            path.display().to_string()
        } else {
            name.to_string_lossy().into_owned()
        };
        let path = path.clone();
        recent.push(
            MenuItem::with_action(title, move |viewer, tx| {
                open_files(viewer, std::slice::from_ref(&path), tx);
            })
            .id(format!("recent-{index}")),
        );
    }
    if !recent.is_empty() {
        recent.push(MenuItem::separator());
    }
    recent.push(
        MenuItem::new("Clear Menu", |viewer: &mut Viewer, _| {
            // SAFETY: AppKit permits a nil sender for this action.
            unsafe { documents().clearRecentDocuments(None) };
            refresh_recent(viewer);
        })
        .enabled(!paths.is_empty()),
    );
    recent
}

fn dialog(title: &str, detail: &str) -> Retained<NSAlert> {
    let alert = NSAlert::new(MainThreadMarker::new().unwrap());
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(detail));
    alert
}

fn alert(title: &str, detail: &str) {
    dialog(title, detail).runModal();
}

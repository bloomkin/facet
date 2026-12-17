mod updater;

use crate::{Viewer, camera::View, open_files};
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::{NSAlert, NSDocumentController};
use objc2_foundation::{NSString, NSURL};
use rune::{App, AppHandle, FileDialogOptions, MenuItem, Tx};
use std::{io, path::Path};

pub fn configure(mut app: App<Viewer>) -> App<Viewer> {
    if updater::configured() {
        app.handle().update(|_, _| updater::start());
    }
    for item in menu() {
        app = app.menu_item(item);
    }
    app.on_open_files(open_files)
        .on_focus(|viewer, focused, _| {
            // Each window owns its Rune menu, but AppKit shares one recent document list.
            if focused {
                refresh(&viewer.handle);
            }
        })
}

pub fn choose_files(tx: &mut Tx) {
    let options = FileDialogOptions::default().filter("3D Models", &["stl", "step", "stp"]);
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

pub fn note_opened(path: &Path, handle: &AppHandle<Viewer>) {
    if let Some(url) = NSURL::from_file_path(path) {
        documents().noteNewRecentDocumentURL(&url);
        refresh(handle);
    }
}

fn refresh(handle: &AppHandle<Viewer>) {
    if let Err(error) = handle.set_menu(menu()) {
        eprintln!("facet: {error}");
    }
}

fn menu() -> Vec<MenuItem<Viewer>> {
    let mut items = vec![
        MenuItem::new("Open…", |_, tx| choose_files(tx))
            .key_equivalent("mod+o".parse().unwrap())
            .menu("File"),
        MenuItem::submenu("Open Recent", recent_items()).menu("File"),
    ];
    for (index, (view, label)) in View::STANDARD.into_iter().enumerate() {
        items.push(
            MenuItem::with_action(label, move |viewer: &mut Viewer, tx| {
                viewer.select_view(view, tx)
            })
            .key_equivalent(format!("mod+{}", index + 1).parse().unwrap())
            .menu("View"),
        );
    }
    if updater::configured() {
        items.push(MenuItem::new("Check for Updates…", |_, _| {
            updater::check()
        }));
    }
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
    let mut recent = Vec::new();
    for (index, path) in paths.iter().enumerate() {
        let name = path.file_name().unwrap_or_default();
        let title = if paths
            .iter()
            .any(|other| other != path && other.file_name() == Some(name))
        {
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
            refresh(&viewer.handle);
        })
        .enabled(!paths.is_empty()),
    );
    recent
}

fn alert(title: &str, detail: &str) {
    let alert = NSAlert::new(MainThreadMarker::new().unwrap());
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(detail));
    alert.runModal();
}

pub fn show_error(path: &Path, error: &io::Error) {
    let name = path
        .file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy();
    alert(&format!("Couldn’t open “{name}”"), &error.to_string());
}

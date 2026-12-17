use crate::{Document, Viewer, macos, mesh::Mesh, navigation};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use rune::{AppHandle, Tx};
use std::{
    io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

static CLI_FAILED: AtomicBool = AtomicBool::new(false);

pub fn cli_failed() -> bool {
    CLI_FAILED.load(Ordering::Relaxed)
}

pub struct Reload {
    path: PathBuf,
    cli: bool,
    watcher: Option<RecommendedWatcher>,
    busy: bool,
    deadline: Option<f64>,
    pub error: Option<String>,
}

impl Reload {
    pub fn new(path: PathBuf, cli: bool) -> Self {
        Self {
            path,
            cli,
            watcher: None,
            busy: false,
            deadline: None,
            error: None,
        }
    }

    pub fn name(&self) -> String {
        self.path
            .file_name()
            .unwrap_or(self.path.as_os_str())
            .to_string_lossy()
            .into_owned()
    }

    pub fn due(&self, now: f64) -> bool {
        !self.busy && self.deadline.is_some_and(|due| now >= due)
    }

    pub fn load(&mut self, handle: AppHandle<Viewer>, current: Option<&Document>, tx: &mut Tx) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.deadline = None;
        self.error = None;
        if current.is_none() {
            tx.set_title(format!("{} — Loading…", self.name()));
        }
        let capacity = current.map_or(0, |doc| doc.mesh.vertex_capacity());
        let path = self.path.clone();
        let needs_watch = self.watcher.is_none();
        rayon::spawn_fifo(move || {
            // Register before parsing so saves during the first import are observed.
            let watcher = if needs_watch {
                watch(&path, handle.clone())
                    .map_err(|error| {
                        eprintln!("facet: cannot watch {}: {error}", path.display());
                    })
                    .ok()
            } else {
                None
            };
            let result = Mesh::load(&path, capacity);
            handle.update(move |viewer, tx| {
                let Some(source) = &mut viewer.source else {
                    return;
                };
                if let Some(watcher) = watcher {
                    source.watcher = Some(watcher);
                }
                source.busy = false;
                if let Some(due) = source.deadline {
                    // A newer save superseded this result while parsing.
                    tx.wake_at(due);
                    return;
                }
                viewer.imported(result, tx);
            });
        });
    }
}

impl Viewer {
    fn imported(&mut self, result: io::Result<Mesh>, tx: &mut Tx) {
        let Some(source) = &mut self.source else {
            return;
        };
        let name = source.name();
        match result {
            Ok(mesh) => {
                tx.set_title(name);
                if let Some(doc) = &mut self.document {
                    doc.mesh = mesh;
                    doc.revision += 1;
                    self.navigation = navigation::State::default();
                } else {
                    self.document = Some(Document { mesh, revision: 0 });
                    let path = source.path.clone();
                    macos::note_opened(&path, self);
                    tx.set_represented_file(Some(path));
                }
            }
            Err(error) => {
                eprintln!("facet: {}: {error}", source.path.display());
                if self.document.is_some() {
                    tx.set_title(format!("{name} — Reload failed, showing last valid model"));
                } else if source.cli {
                    CLI_FAILED.store(true, Ordering::Relaxed);
                    tx.close_window();
                } else {
                    source.error = Some(error.to_string());
                    tx.set_title(format!("{name} — Couldn’t open"));
                }
            }
        }
    }
}

fn watch(path: &Path, handle: AppHandle<Viewer>) -> notify::Result<RecommendedWatcher> {
    let target = path.to_owned();
    let mut watcher =
        notify::recommended_watcher(move |event: notify::Result<notify::Event>| match event {
            Ok(event) if event.need_rescan() || event.paths.contains(&target) => {
                handle.update_if(|viewer, tx| {
                    if let Some(source) = &mut viewer.source {
                        let due = tx.clock() + 0.18;
                        source.deadline = Some(due);
                        tx.wake_at(due);
                    }
                    false
                });
            }
            Err(error) => eprintln!("facet: watch error: {error}"),
            _ => {}
        })?;
    watcher.watch(path.parent().unwrap_or(path), RecursiveMode::NonRecursive)?;
    Ok(watcher)
}

impl Drop for Reload {
    fn drop(&mut self) {
        // Stopping the FSEvents stream joins its run loop. Keep it off AppKit.
        if let Some(watcher) = self.watcher.take() {
            rayon::spawn(move || drop(watcher));
        }
    }
}

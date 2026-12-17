use crate::mesh::Mesh;
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    io,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError},
    thread::{self, JoinHandle},
    time::Duration,
};

pub struct Reload {
    watcher: Option<RecommendedWatcher>,
    worker: Option<JoinHandle<()>>,
}

impl Reload {
    pub fn start(
        path: PathBuf,
        on_load: impl Fn(io::Result<Mesh>) + Send + 'static,
    ) -> io::Result<(Option<Self>, Mesh)> {
        // Register first so edits made during the initial parse are queued.
        let watch = watch(&path);
        let mesh = Mesh::load(&path, 0)?;
        let (watcher, changes) = match watch {
            Ok(pair) => pair,
            Err(error) => {
                eprintln!("facet: cannot watch {}: {error}", path.display());
                return Ok((None, mesh));
            }
        };
        // STEP has no triangle count up front. Avoid growing the vertex buffer
        // from scratch on every save, keeping only the capacity between loads.
        let mut vertex_capacity = mesh.vertices.capacity();
        let worker = thread::spawn(move || {
            while changes.recv().is_ok() {
                loop {
                    match changes.recv_timeout(Duration::from_millis(180)) {
                        Ok(()) => continue,
                        Err(RecvTimeoutError::Disconnected) => return,
                        Err(RecvTimeoutError::Timeout) => {}
                    }
                    let result = Mesh::load(&path, vertex_capacity);
                    if let Ok(mesh) = &result {
                        vertex_capacity = mesh.vertices.capacity();
                    }
                    // An edit during parsing supersedes this result.
                    match changes.try_recv() {
                        Ok(()) => continue,
                        Err(TryRecvError::Disconnected) => return,
                        Err(TryRecvError::Empty) => on_load(result),
                    }
                    break;
                }
            }
        });
        let reload = Self {
            watcher: Some(watcher),
            worker: Some(worker),
        };
        Ok((Some(reload), mesh))
    }
}

fn watch(path: &Path) -> notify::Result<(RecommendedWatcher, Receiver<()>)> {
    let (tx, rx) = mpsc::sync_channel(1);
    let target = path.to_owned();
    let mut watcher =
        notify::recommended_watcher(move |event: notify::Result<notify::Event>| match event {
            Ok(event) if event.need_rescan() || event.paths.contains(&target) => {
                let _ = tx.try_send(());
            }
            Err(error) => eprintln!("facet: watch error: {error}"),
            _ => {}
        })?;
    // Editors can replace the file with a rename, invalidating a file watch.
    watcher.watch(path.parent().unwrap_or(path), RecursiveMode::NonRecursive)?;
    Ok((watcher, rx))
}

impl Drop for Reload {
    fn drop(&mut self) {
        drop(self.watcher.take()); // Disconnect the channel to wake the worker.
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

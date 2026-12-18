//! One scheduler owns file notifications and admits whole-document jobs. The
//! Rayon workers stay available to tessellate parts, never waiting on a permit.
use super::WORKERS;
use crate::{Viewer, mesh::Mesh};
use notify::{
    EventKind::{Access, Modify},
    RecursiveMode, Watcher,
    event::ModifyKind::Metadata,
};
use rune::AppHandle;
use std::{
    collections::HashMap,
    io,
    path::PathBuf,
    sync::{
        Arc, LazyLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

pub(super) enum Command {
    Open(usize, PathBuf, AppHandle<Viewer>),
    Retry(usize),
    Close(usize),
    Changed(notify::Event),
    Finished(usize, io::Result<Arc<Mesh>>),
    Reclaim,
}

static QUEUE: LazyLock<mpsc::Sender<Command>> = LazyLock::new(|| {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || run(rx));
    tx
});

pub(super) fn send(command: Command) {
    QUEUE.send(command).expect("model import scheduler stopped");
}

struct Job {
    handle: AppHandle<Viewer>,
    path: PathBuf,
    capacity: usize,
    due: Option<Instant>,
    running: Option<Arc<AtomicBool>>,
}

impl Job {
    fn cancel(&self) {
        if let Some(flag) = &self.running {
            flag.store(true, Ordering::Relaxed);
        }
    }

    fn start(&mut self, id: usize) {
        self.due = None;
        let cancel = Arc::new(AtomicBool::new(false));
        self.running = Some(cancel.clone());
        let path = self.path.clone();
        let capacity = self.capacity;
        WORKERS.spawn_fifo(move || {
            // An unhandled panic in detached Rayon work aborts the process.
            let result = std::panic::catch_unwind(|| Mesh::load(&path, capacity, &cancel))
                .unwrap_or_else(|_| Err(io::Error::other("Model import panicked")));
            send(Command::Finished(id, result.map(Arc::new)));
        });
    }
}

fn run(rx: mpsc::Receiver<Command>) {
    // A small model can open alongside a large one without keeping every
    // requested assembly's temporary geometry in memory simultaneously.
    let limit = WORKERS.current_num_threads().min(2);
    let mut active = 0;
    let mut jobs = HashMap::<usize, Job>::new();
    let mut watcher = notify::recommended_watcher(|event| match event {
        Ok(event) => send(Command::Changed(event)),
        Err(error) => eprintln!("facet: watch error: {error}"),
    })
    .map_err(|error| eprintln!("facet: cannot watch files: {error}"))
    .ok();

    loop {
        let next = jobs
            .iter_mut()
            .filter(|(_, job)| job.running.is_none() && job.due.is_some())
            .min_by_key(|(_, job)| job.due);
        let command = if active < limit
            && let Some((&id, job)) = next
        {
            let wait = job.due.unwrap().saturating_duration_since(Instant::now());
            if wait.is_zero() {
                job.start(id);
                active += 1;
                continue;
            }
            match rx.recv_timeout(wait) {
                Ok(command) => command,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        } else {
            let Ok(command) = rx.recv() else { return };
            command
        };
        match command {
            Command::Open(id, path, handle) => {
                // FSEvents keys watches by canonical directory. Keep the final
                // component intact so atomic saves and replaced links still match.
                let path = match (path.parent(), path.file_name()) {
                    (Some(parent), Some(file)) => {
                        parent.canonicalize().map(|p| p.join(file)).unwrap_or(path)
                    }
                    _ => path,
                };
                if let Some(parent) = path.parent()
                    && !jobs.values().any(|j| j.path.parent() == Some(parent))
                    && let Some(watcher) = &mut watcher
                    && let Err(error) = watcher.watch(parent, RecursiveMode::NonRecursive)
                {
                    eprintln!("facet: cannot watch {}: {error}", parent.display());
                }
                jobs.insert(
                    id,
                    Job {
                        handle,
                        path,
                        capacity: 0,
                        due: Some(Instant::now()),
                        running: None,
                    },
                );
                continue;
            }
            Command::Retry(id) => {
                if let Some(job) = jobs.get_mut(&id)
                    && job.running.is_none()
                {
                    job.due = Some(Instant::now());
                }
                continue;
            }
            Command::Changed(event) => {
                let rescan = event.need_rescan();
                if !rescan && matches!(event.kind, Access(_) | Modify(Metadata(_))) {
                    continue;
                }
                for job in jobs.values_mut() {
                    if rescan || event.paths.contains(&job.path) {
                        job.cancel();
                        job.due = Some(Instant::now() + Duration::from_millis(180));
                    }
                }
                continue;
            }
            Command::Finished(id, result) => {
                active -= 1;
                if let Some(job) = jobs.get_mut(&id) {
                    job.running = None;
                    if job.due.is_some() {
                        continue; // A newer save superseded this result.
                    }
                    if let Ok(mesh) = &result {
                        job.capacity = mesh.vertex_capacity();
                    }
                    job.handle.update(move |viewer, tx| {
                        viewer.imported(result, tx);
                        // Let the UI drop the previous mesh before reclaiming pages.
                        send(Command::Reclaim);
                    });
                    continue;
                }
            }
            Command::Close(id) => {
                if let Some(job) = jobs.remove(&id) {
                    job.cancel();
                    if let Some(parent) = job.path.parent()
                        && !jobs.values().any(|j| j.path.parent() == Some(parent))
                        && let Some(watcher) = &mut watcher
                    {
                        let _ = watcher.unwatch(parent);
                    }
                }
            }
            Command::Reclaim => {}
        }
        // Only the coordinator waits for the workers, never the UI.
        if active == 0 {
            super::memory::release();
        }
    }
}

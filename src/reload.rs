mod memory;
mod queue;

use crate::{Document, Viewer, macos, mesh::Mesh};
use queue::{Command, send};
use rune::{AppHandle, Tx};
use std::{
    io,
    path::PathBuf,
    sync::LazyLock,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};

// Ten workers matched peak throughput on the 400-part assembly. Keep this
// pool shared with edge generation and skip its startup for an empty picker.
pub static WORKERS: LazyLock<rayon::ThreadPool> = LazyLock::new(|| {
    let count = std::thread::available_parallelism().map_or(1, usize::from);
    rayon::ThreadPoolBuilder::new()
        .num_threads(count.min(10))
        .build()
        .expect("initialize model workers")
});

static CLI_FAILED: AtomicBool = AtomicBool::new(false);

pub fn cli_failed() -> bool {
    CLI_FAILED.load(Ordering::Relaxed)
}

pub struct Reload {
    path: PathBuf,
    cli: bool,
    id: usize,
    pub error: Option<String>,
}

impl Reload {
    pub fn new(path: PathBuf, cli: bool) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(1);
        Self {
            path,
            cli,
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            error: None,
        }
    }

    pub fn start(&self, handle: AppHandle<Viewer>) {
        send(Command::Open(self.id, self.path.clone(), handle));
    }

    pub fn loading_title(&self) -> String {
        format!("{} — Loading…", self.name())
    }

    pub fn name(&self) -> String {
        self.path
            .file_name()
            .unwrap_or(self.path.as_os_str())
            .to_string_lossy()
            .into_owned()
    }
}

impl Drop for Reload {
    fn drop(&mut self) {
        send(Command::Close(self.id));
    }
}

impl Viewer {
    pub fn retry(&mut self, tx: &mut Tx) {
        if let Some(source) = &mut self.source
            && source.error.take().is_some()
        {
            tx.set_title(source.loading_title());
            send(Command::Retry(source.id));
        }
    }

    fn imported(&mut self, result: io::Result<std::sync::Arc<Mesh>>, tx: &mut Tx) {
        let Some(source) = &mut self.source else {
            return;
        };
        let name = source.name();
        match result {
            Ok(mesh) => {
                source.error = None;
                if mesh.info.segments > 0 && !mesh.properties.is_empty() {
                    tx.set_title(format!("{name} — Partial drawing · See Layers"));
                } else {
                    tx.set_title(name);
                }
                if let Some(doc) = &mut self.document {
                    // A covered window may not draw again for a while. Release the
                    // Metal texture holding the previous mesh's vertex pages now.
                    doc.bindings.take();
                    if matches!(
                        self.toolbar.panel,
                        Some(crate::toolbar::Panel::Hidden | crate::toolbar::Panel::Component)
                    ) {
                        self.toolbar.panel = None;
                    }
                    self.toolbar.tree_hover = None;
                    doc.inspection = crate::components::Inspection::initial(&mesh);
                    doc.mesh = mesh;
                    doc.revision += 1;
                } else {
                    if mesh.info.segments > 0 {
                        self.camera.set_view(crate::View::Top);
                        self.camera.toggle_projection();
                        self.camera.finish_animation();
                    }
                    self.document = Some(Document {
                        inspection: crate::components::Inspection::initial(&mesh),
                        mesh,
                        revision: 0,
                        bindings: Default::default(),
                    });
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

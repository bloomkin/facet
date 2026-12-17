mod camera;
mod cube;
mod macos;
mod mesh;
mod reload;
mod renderer;
mod step;
mod toolbar;

use camera::{Camera, View};
use mesh::{Mesh, MeshInfo};
use reload::Reload;
use renderer::Renderer;
use rune::{App, AppHandle, AppSpec, Chrome, Cx, El, Key, Tx, WindowSpec, el};
use std::{
    env, io,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::atomic::{AtomicUsize, Ordering},
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Mode {
    #[default]
    Solid,
    Edges,
    Wireframe,
}

#[derive(Clone, Copy, Default)]
struct Display {
    mode: Mode,
    grid: bool,
    axes: bool,
    // Linear RGB. None uses the system background or original model colors.
    background: Option<[f32; 3]>,
    model: Option<[f32; 3]>,
}

struct Viewer {
    handle: AppHandle<Viewer>,
    camera: Camera,
    display: Display,
    toolbar: toolbar::State,
    cube_hover: Option<glam::Vec3>,
    cube_dragging: bool,
    document: Option<Document>,
}

struct Document {
    path: PathBuf,
    info: MeshInfo,
    pending_mesh: Option<Mesh>,
    _watcher: Option<Reload>,
}

impl Document {
    fn load(path: &Path, handle: AppHandle<Viewer>) -> io::Result<Self> {
        let path = std::path::absolute(path)?;
        let (watcher, mesh) = Reload::start(path.clone(), move |result| {
            handle.update(move |viewer, tx| {
                let Some(doc) = &mut viewer.document else {
                    return;
                };
                match result {
                    Ok(mesh) => {
                        doc.info = mesh.info;
                        doc.pending_mesh = Some(mesh);
                        tx.set_title(doc.title());
                    }
                    Err(error) => {
                        eprintln!("facet: {}: {error}", doc.path.display());
                        tx.set_title(format!(
                            "{} — Reload failed, showing last valid model",
                            doc.title()
                        ));
                    }
                }
            });
        })?;
        Ok(Self {
            path,
            info: mesh.info,
            pending_mesh: Some(mesh),
            _watcher: watcher,
        })
    }

    fn title(&self) -> String {
        self.path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }
}

impl Viewer {
    fn select_view(&mut self, view: View, tx: &mut Tx) {
        tx.instant();
        self.camera.set_view(view);
        self.cube_hover = None;
        toolbar::dismiss(self);
    }

    fn show_document(&self, tx: &mut Tx) {
        if let Some(doc) = &self.document {
            tx.set_title(doc.title());
            tx.set_represented_file(Some(doc.path.clone()));
            macos::note_opened(&doc.path, self);
        }
    }
}

fn view(viewer: &Viewer, cx: &mut Cx<Viewer>) -> El {
    let root = el().w_full().h_full().on_drop_files(open_files);
    if viewer.document.is_none() {
        return root;
    }
    root.child(viewport(cx).child(cube::view(viewer, cx.system_dark())))
        .child(toolbar::view(viewer, cx))
}

fn viewport(cx: &Cx<Viewer>) -> El {
    let (width, height) = cx.window_size();
    let span = width.min(height - toolbar::BOTTOM_INSET).max(1.0);

    el().w_full()
        .h_full()
        .on_drag(move |viewer: &mut Viewer, drag, tx| {
            tx.instant();
            toolbar::dismiss(viewer);
            // Rune reports cumulative travel from the start of the drag.
            let [x, y] = drag.data_xy();
            let dx = (drag.dx - x) / span;
            let dy = (drag.dy - y) / span;
            drag.set_data_xy([drag.dx, drag.dy]);
            if drag.press_mods().shift {
                viewer.camera.pan(dx, dy);
            } else {
                viewer.camera.orbit(dx, dy);
            }
        })
        .on_wheel(move |viewer: &mut Viewer, wheel, _| {
            if wheel.precise {
                viewer.camera.pan(wheel.dx / span, wheel.dy / span);
            } else {
                let ticks = wheel.ticks.unwrap_or(wheel.dy / 40.0);
                viewer.camera.zoom((ticks * 0.12).exp());
            }
            true
        })
        .on_magnify(|viewer: &mut Viewer, pinch, _| {
            viewer.camera.zoom(1.0 + pinch.delta);
            true
        })
}

fn open_files(viewer: &mut Viewer, paths: &[PathBuf], tx: &mut Tx) {
    for path in paths {
        // Reuse the initial picker window, then open each document independently.
        if viewer.document.is_none() {
            match Document::load(path, viewer.handle.clone()) {
                Ok(doc) => {
                    viewer.document = Some(doc);
                    viewer.show_document(tx);
                }
                Err(error) => macos::show_error(path, &error),
            }
        } else {
            match window(Some(path)) {
                Ok(spec) => {
                    rune::open_window(spec);
                }
                Err(error) => macos::show_error(path, &error),
            }
        }
    }
    if viewer.document.is_none() {
        tx.close_window();
    }
}

fn window(path: Option<&Path>) -> io::Result<WindowSpec<Viewer>> {
    static NEXT_ID: AtomicUsize = AtomicUsize::new(1);
    let mut spec = AppSpec::without_init("Facet", (1024.0, 768.0), view);
    // Keep room for the compact toolbar and its tallest popover.
    spec.min_size = Some((420.0, 320.0));
    spec.on_key = Some(|viewer, event, tx| {
        if viewer.document.is_none() || event.mods.cmd || event.mods.ctrl || event.mods.alt {
            return false;
        }
        tx.instant();
        match &event.key {
            Key::Escape => toolbar::dismiss(viewer),
            Key::Text(key) => toolbar::key(viewer, key),
            _ => false,
        }
    });
    let mut app = App::new(spec).chrome(Chrome {
        full_size_content: false,
        ..Chrome::default()
    });
    let handle = app.handle();
    let document = if let Some(path) = path {
        let doc = Document::load(path, handle.clone())?;
        handle.update(|viewer, tx| viewer.show_document(tx));
        Some(doc)
    } else {
        // Rune delivers files from a Finder launch before the first frame.
        let ready = handle.clone();
        app = app.on_ready(move |_| {
            ready.update(|viewer, tx| {
                if viewer.document.is_none() {
                    macos::choose_files(tx);
                }
            });
        });
        None
    };
    let viewer = Viewer {
        handle,
        camera: Camera::default(),
        display: Display::default(),
        toolbar: toolbar::State::default(),
        cube_hover: None,
        cube_dragging: false,
        document,
    };
    let app = macos::configure(app, &viewer)
        .with_state(viewer)
        .compositor(Renderer::default());
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    Ok(WindowSpec::from_app(format!("document-{id}"), app))
}

fn main() -> ExitCode {
    let mut windows = Vec::new();
    let mut status = ExitCode::SUCCESS;
    for path in env::args_os().skip(1).map(PathBuf::from) {
        match window(Some(&path)) {
            Ok(spec) => windows.push(spec),
            Err(error) => {
                eprintln!("facet: {}: {error}", path.display());
                status = ExitCode::FAILURE;
            }
        }
    }
    if windows.is_empty() {
        if status == ExitCode::FAILURE {
            return status;
        }
        windows.push(window(None).unwrap());
    }
    if let Err(error) = rune::set_app_icon_choice(rune::AppIcon::Pair {
        light: include_bytes!(concat!(env!("OUT_DIR"), "/Default.png")).to_vec(),
        dark: include_bytes!(concat!(env!("OUT_DIR"), "/Dark.png")).to_vec(),
    }) {
        eprintln!("facet: {error}");
    }
    rune::run_windows_with_args(Default::default(), [], move |_| windows);
    status
}

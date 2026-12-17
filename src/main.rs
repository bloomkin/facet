mod camera;
mod cube;
mod macos;
mod mesh;
mod navigation;
mod reload;
mod renderer;
mod step;
mod toolbar;

use camera::{Camera, View};
use mesh::Mesh;
use reload::Reload;
use renderer::Renderer;
use rune::{App, AppHandle, AppSpec, Chrome, Cx, El, Key, Tx, WindowSpec, el};
use std::{
    env, io,
    path::PathBuf,
    process::ExitCode,
    sync::atomic::{AtomicUsize, Ordering},
    time::Instant,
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
    navigation: navigation::State,
    display: Display,
    toolbar: toolbar::State,
    cube_hover: Option<glam::Vec3>,
    cube_dragging: bool,
    document: Option<Document>,
    source: Option<Reload>,
}

struct Document {
    mesh: Mesh,
    revision: u64,
}

impl Viewer {
    fn load(&mut self, tx: &mut Tx) {
        if let Some(source) = &mut self.source {
            source.load(self.handle.clone(), self.document.as_ref(), tx);
        }
    }

    fn select_view(&mut self, view: View, tx: &mut Tx) {
        tx.instant();
        self.camera.set_view(view);
        self.cube_hover = None;
        toolbar::dismiss(self);
    }
}

fn view(viewer: &Viewer, cx: &mut Cx<Viewer>) -> El {
    let root = el().w_full().h_full().on_drop_files(open_files);
    if viewer.document.is_none() {
        return match &viewer.source {
            Some(source) => root.child(loading(source, cx.system_dark())),
            None => root,
        };
    }
    root.child(navigation::viewport(cx).child(cube::view(viewer, cx.system_dark())))
        .child(toolbar::view(viewer, cx))
}

fn loading(source: &Reload, dark: bool) -> El {
    use rune::{Color, TextStyle, col, text};
    let (background, foreground) = if dark {
        (0x22252b, 0xf4f1f7)
    } else {
        (0xecf0f4, 0x2b2532)
    };
    let fg = Color::srgb(foreground);
    let content = col()
        .w_full()
        .h_full()
        .center()
        .gap(12.)
        .px(32.)
        .fill(Color::srgb(background));
    let name = source.name();
    if let Some(error) = &source.error {
        content
            .child(
                text(format!("Couldn’t open {name}"))
                    .font(TextStyle::new(17., 600.))
                    .color(fg),
            )
            .child(
                text(error.clone())
                    .font(TextStyle::new(13., 400.))
                    .color(fg.alpha(0.8)),
            )
            .child(
                el().key("retry")
                    .focusable(true)
                    .center()
                    .px(18.)
                    .h(34.)
                    .radius(9.)
                    .fill(fg.alpha(0.12))
                    .hover(fg.alpha(0.2))
                    .press(fg.alpha(0.24))
                    .child(text("Retry").font(TextStyle::new(14., 500.)).color(fg))
                    .on_press(Viewer::load),
            )
    } else {
        content.child(
            text(format!("Loading {name}…"))
                .font(TextStyle::new(15., 500.))
                .color(fg),
        )
    }
}

fn open_files(viewer: &mut Viewer, paths: &[PathBuf], tx: &mut Tx) {
    for path in paths {
        // Reserve the picker window immediately, even while the first file loads.
        if viewer.source.is_none() {
            viewer.source = Some(Reload::new(path.clone(), false));
            viewer.load(tx);
        } else {
            rune::open_window(window(Some(Reload::new(path.clone(), false))));
        }
    }
    if viewer.source.is_none() {
        tx.close_window();
    }
}

fn viewer_app() -> App<Viewer> {
    let mut spec = AppSpec::without_init("Facet", (1024.0, 768.0), view);
    // Keep room for the compact toolbar and its tallest popover.
    spec.min_size = Some((420.0, 320.0));
    spec.poll = Some(|viewer, now, tx| {
        let loading = viewer.source.as_ref().is_some_and(|source| source.due(now));
        if loading {
            viewer.load(tx);
        }
        if !viewer.camera.animating() {
            return loading;
        }
        tx.instant();
        viewer.camera.advance(Instant::now());
        true
    });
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
    App::new(spec)
        .on_key_capture(|viewer, event, tx| {
            if event.mods != rune::Mods::NONE || !matches!(&event.key, Key::Text(s) if s == " ") {
                return false;
            }
            if navigation::align(viewer) {
                tx.instant();
                macos::refresh(viewer);
            }
            true
        })
        .chrome(Chrome {
            full_size_content: false,
            ..Chrome::default()
        })
}

fn window(source: Option<Reload>) -> WindowSpec<Viewer> {
    static NEXT_ID: AtomicUsize = AtomicUsize::new(1);
    let mut app = viewer_app();
    let handle = app.handle();
    if source.is_some() {
        handle.update(Viewer::load);
    } else {
        // Rune delivers files from a Finder launch before the first frame.
        let ready = handle.clone();
        app = app.on_ready(move |_| {
            ready.update(|viewer, tx| {
                if viewer.source.is_none() {
                    macos::choose_files(tx);
                }
            });
        });
    }
    let viewer = Viewer {
        handle,
        camera: Camera::default(),
        navigation: navigation::State::default(),
        display: Display::default(),
        toolbar: toolbar::State::default(),
        cube_hover: None,
        cube_dragging: false,
        source,
        document: None,
    };
    let app = macos::configure(app, &viewer)
        .with_state(viewer)
        .compositor(Renderer::default());
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    WindowSpec::from_app(format!("document-{id}"), app)
}

fn main() -> io::Result<ExitCode> {
    // Bound concurrent OpenCascade scratch space across all windows. The 400-part
    // assembly benchmark plateaued at 12 workers on a 20-core M1 Ultra.
    let workers = std::thread::available_parallelism().map_or(1, usize::from);
    rayon::ThreadPoolBuilder::new()
        .num_threads(workers.min(12))
        .build_global()
        .expect("Initialize model import workers");

    let mut windows = Vec::new();
    for path in env::args_os().skip(1) {
        let path = std::path::absolute(path)?;
        windows.push(window(Some(Reload::new(path, true))));
    }
    if windows.is_empty() {
        windows.push(window(None));
    }
    if let Err(error) = rune::set_app_icon_choice(rune::AppIcon::Pair {
        light: include_bytes!(concat!(env!("OUT_DIR"), "/Default.png")).to_vec(),
        dark: include_bytes!(concat!(env!("OUT_DIR"), "/Dark.png")).to_vec(),
    }) {
        eprintln!("facet: {error}");
    }
    rune::run_windows_with_args(Default::default(), [], move |_| windows);
    Ok(if reload::cli_failed() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

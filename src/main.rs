mod camera;
mod cube;
mod macos;
mod navigation;
mod reload;
mod renderer;
mod toolbar;

use camera::{Camera, View};
use facet::{components, mesh};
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
    drawing_aspect: Option<f32>,
    navigation: navigation::State,
    display: Display,
    toolbar: toolbar::State,
    cube_hover: Option<glam::Vec3>,
    cube_dragging: bool,
    document: Option<Document>,
    source: Option<Reload>,
}

struct Document {
    inspection: components::Inspection,
    bindings: renderer::MeshBindings,
    mesh: std::sync::Arc<Mesh>,
    revision: u64,
}

impl Viewer {
    fn nothing_selected(&self) -> bool {
        self.document
            .as_ref()
            .is_some_and(|doc| doc.inspection.selected.is_empty())
    }

    fn drawing(&self) -> bool {
        self.document
            .as_ref()
            .is_some_and(|doc| doc.mesh.info.segments > 0)
    }

    fn fit(&mut self) {
        let Some(doc) = &self.document else { return };
        let bounds = match self.drawing_aspect {
            Some(aspect) => doc.inspection.drawing_fit(&doc.mesh, aspect),
            None => doc.inspection.fit_sphere(&doc.mesh),
        };
        self.camera.fit(bounds);
    }

    fn select_view(&mut self, view: View, tx: &mut Tx) {
        tx.instant();
        self.camera.set_view(view);
        self.cube_hover = None;
        toolbar::dismiss(self);
    }
}

fn view(viewer: &Viewer, cx: &mut Cx<Viewer>) -> El {
    let theme = toolbar::Theme::new(cx.system_dark());
    let root = el().w_full().h_full().on_drop_files(open_files);
    let Some(doc) = &viewer.document else {
        return match &viewer.source {
            Some(source) => root.child(loading(source, &theme)),
            None => root,
        };
    };
    let viewport = navigation::viewport(cx);
    let mut root = root.child(if viewer.drawing() {
        viewport
    } else {
        viewport.child(cube::view(viewer, &theme))
    });
    if (doc.inspection.filtered() || viewer.toolbar.panel == Some(toolbar::Panel::Hidden))
        && viewer.toolbar.panel != Some(toolbar::Panel::Info)
    {
        root = root.child(toolbar::visibility(
            &theme,
            doc,
            &viewer.toolbar,
            cx.window_size().1,
        ));
    }
    root.child(toolbar::view(viewer, cx, &theme))
}

fn loading(source: &Reload, theme: &toolbar::Theme) -> El {
    use rune::{Color, TextStyle, col, text};
    let background = if theme.dark { 0x22252b } else { 0xecf0f4 };
    let fg = theme.foreground;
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
                    .on_press(Viewer::retry),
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
            let source = Reload::new(path.clone(), false);
            tx.set_title(source.loading_title());
            source.start(viewer.handle.clone());
            viewer.source = Some(source);
        } else {
            rune::open_window(window(Some(Reload::new(path.clone(), false))));
        }
    }
    if viewer.source.is_none() {
        tx.close_window();
    }
}

fn handle_key(viewer: &mut Viewer, event: &rune::KeyEvent, tx: &mut Tx) -> bool {
    if viewer.document.is_none() || event.mods.cmd || event.mods.ctrl || event.mods.alt {
        return false;
    }
    tx.instant();
    match &event.key {
        Key::Escape => toolbar::dismiss(viewer),
        Key::Text(key) => toolbar::key(viewer, key, event.mods.shift),
        _ => false,
    }
}

fn viewer_app() -> App<Viewer> {
    let mut spec = AppSpec::without_init("Facet", (1024.0, 768.0), view);
    // Keep room for the compact toolbar and its tallest popover.
    spec.min_size = Some((420.0, 320.0));
    spec.poll = Some(|viewer, _, tx| {
        let now = Instant::now();
        let expired = viewer.toolbar.expire(now, tx);
        if expired {
            tx.instant();
        }
        let camera = &mut viewer.camera;
        if !camera.animating() {
            return expired;
        }
        let (right, up) = (camera.right(), camera.up());
        camera.advance(now);
        // Projection and fit only affect the Metal camera. The view cube needs
        // a new layout only when its orientation changes.
        if right.abs_diff_eq(camera.right(), 1e-6) && up.abs_diff_eq(camera.up(), 1e-6) {
            return expired;
        }
        tx.instant();
        true
    });
    spec.on_key = Some(handle_key);
    App::new(spec)
        .on_key_capture(|viewer, event, tx| {
            if viewer.document.is_none()
                || event.mods != rune::Mods::NONE
                || !matches!(&event.key, Key::Text(s) if s == " ")
            {
                return false;
            }
            if navigation::align(viewer, false) {
                tx.instant();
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
    if let Some(source) = &source {
        let title = source.loading_title();
        handle.update(move |_, tx| tx.set_title(title));
        // Overlap parsing with the remaining window and GPU setup.
        source.start(handle.clone());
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
        drawing_aspect: None,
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

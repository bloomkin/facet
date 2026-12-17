mod camera;
mod mesh;
mod reload;
mod renderer;
mod step;

use camera::Camera;
use mesh::Mesh;
use reload::Reload;
use renderer::Renderer;
use rune::{App, AppSpec, Chrome, Cx, El, Key, el};
use std::{env, path::PathBuf, process::ExitCode};

#[derive(Default)]
struct Viewer {
    camera: Camera,
    pending_mesh: Option<Mesh>,
}

fn view(_: &Viewer, cx: &mut Cx<Viewer>) -> El {
    let (width, height) = cx.window_size();
    let span = width.min(height).max(1.0);

    el().w_full()
        .h_full()
        .on_drag(move |viewer: &mut Viewer, drag, _| {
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

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    let (Some(path), None) = (args.next(), args.next()) else {
        eprintln!("Usage: facet <model.stl|model.step|model.stp>");
        return ExitCode::from(2);
    };
    let path = PathBuf::from(path);
    let mut spec = AppSpec::new("Facet", (1024.0, 768.0), Viewer::default, view);
    spec.on_key = Some(|viewer, event, _| {
        if matches!(&event.key, Key::Text(s) if s.eq_ignore_ascii_case("f")) {
            viewer.camera = Camera::default();
            return true;
        }
        false
    });
    let app = App::new(spec).args([]).chrome(Chrome {
        full_size_content: false,
        ..Chrome::default()
    });
    let handle = app.handle();
    let name = path.display().to_string();
    let (_watcher, mesh) = match Reload::start(path.clone(), move |result| {
        if let Err(error) = &result {
            eprintln!("facet: {name}: {error}");
        }
        handle.update(move |viewer, tx| match result {
            Ok(mesh) => {
                viewer.pending_mesh = Some(mesh);
                tx.set_title("Facet");
            }
            Err(_) => tx.set_title("Facet — Reload failed, showing last valid model"),
        });
    }) {
        Ok(model) => model,
        Err(error) => {
            eprintln!("facet: {}: {error}", path.display());
            return ExitCode::FAILURE;
        }
    };
    app.compositor(Renderer::new(mesh)).run();
    ExitCode::SUCCESS
}

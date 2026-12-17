mod camera;
mod mesh;
mod renderer;

use camera::Camera;
use mesh::Mesh;
use renderer::Renderer;
use rune::{App, AppSpec, Cx, El, Key, el};
use std::{env, path::PathBuf, process::ExitCode};

#[derive(Default)]
struct Viewer {
    camera: Camera,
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
        eprintln!("Usage: facet model.stl");
        return ExitCode::from(2);
    };
    let path = PathBuf::from(path);
    let mesh = match Mesh::load(&path) {
        Ok(mesh) => mesh,
        Err(error) => {
            eprintln!("facet: {}: {error}", path.display());
            return ExitCode::FAILURE;
        }
    };

    let mut spec = AppSpec::new("Facet", (1024.0, 768.0), Viewer::default, view);
    spec.on_key = Some(|viewer, event, _| {
        if matches!(&event.key, Key::Text(s) if s.eq_ignore_ascii_case("f")) {
            viewer.camera = Camera::default();
            return true;
        }
        false
    });
    App::new(spec)
        .args([])
        .compositor(Renderer::new(mesh))
        .run();
    ExitCode::SUCCESS
}

mod icons;
mod inspector;
pub use inspector::visibility;

pub const BOTTOM_INSET: f32 = 64.0;

use crate::{
    Mode, Viewer,
    camera::View,
    mesh::{MeshInfo, Units},
};
use rune::{Align, Color, Cx, El, Icon, Side, TextStyle, Tx, col, el, icon, row, spacer, text};

#[derive(Clone, Copy, PartialEq)]
pub enum Panel {
    Views,
    Colors,
    Info,
    Component,
    Hidden,
}

#[derive(Default)]
pub struct State {
    pub panel: Option<Panel>,
    // Snapshot the list while open so a restored row stays under the pointer.
    rows: std::collections::BTreeMap<usize, Option<std::time::Instant>>,
    hovered: Option<usize>,
    pub tree_hover: Option<std::ops::Range<u32>>,
}

impl State {
    pub fn preview(&self, doc: &crate::Document) -> Option<(std::ops::Range<u32>, u32)> {
        match self.panel {
            Some(Panel::Hidden) => self
                .hovered
                .filter(|&i| !doc.inspection.visible(i))
                .map(|i| (doc.mesh.components[i].indices.clone(), 0)),
            Some(Panel::Info) => self.tree_hover.clone().map(|range| (range, 1)),
            _ => None,
        }
    }

    pub fn expire(&mut self, now: std::time::Instant, tx: &mut Tx) -> bool {
        if self.panel != Some(Panel::Hidden) {
            return false;
        }
        let count = self.rows.len();
        self.rows.retain(|_, due| due.is_none_or(|at| at > now));
        if let Some(next) = self.rows.values().flatten().min() {
            tx.wake_after(next.duration_since(now));
        }
        if self.rows.is_empty() {
            self.panel = None;
            self.hovered = None;
        }
        count != self.rows.len()
    }
}

pub fn dismiss(viewer: &mut Viewer) -> bool {
    if viewer.toolbar.panel.take().is_none() {
        return false;
    }
    crate::macos::refresh(viewer);
    true
}

#[derive(Clone, Copy)]
pub enum Action {
    Fit,
    Reset,
    Inspect,
    Hide,
    Isolate,
    Projection,
    Grid,
    Axes,
    Mode(Mode),
    Panel(Panel),
}

impl Action {
    pub fn selected(self, viewer: &Viewer) -> bool {
        match self {
            Self::Fit | Self::Reset | Self::Hide | Self::Isolate => false,
            Self::Inspect => matches!(viewer.toolbar.panel, Some(Panel::Info | Panel::Component)),
            Self::Projection => viewer.camera.orthographic,
            Self::Mode(mode) => viewer.display.mode == mode,
            Self::Grid => viewer.display.grid,
            Self::Axes => viewer.display.axes,
            Self::Panel(panel) => viewer.toolbar.panel == Some(panel),
        }
    }

    pub fn enabled(self, viewer: &Viewer) -> bool {
        let Some(doc) = &viewer.document else {
            return false;
        };
        match self {
            Self::Panel(Panel::Views) | Self::Projection | Self::Mode(_) | Self::Axes => {
                !viewer.drawing()
            }
            Self::Hide => doc
                .inspection
                .visibility_action(doc.mesh.components.len())
                .is_some(),
            Self::Isolate => {
                doc.mesh.components.len() > 1
                    && (!doc.inspection.selected.is_empty() || !doc.inspection.isolated.is_empty())
            }
            _ => true,
        }
    }

    pub fn apply(self, viewer: &mut Viewer) {
        if !self.enabled(viewer) {
            return;
        }
        let open = viewer.toolbar.panel.take();
        match self {
            Self::Hide | Self::Isolate => {
                viewer.toolbar.panel = open.filter(|p| *p == Panel::Info);
                let doc = viewer.document.as_mut().unwrap();
                if matches!(self, Self::Hide) {
                    doc.inspection.toggle_hidden(doc.mesh.components.len());
                } else {
                    doc.inspection.toggle_isolation();
                }
            }
            Self::Inspect => {
                let panel = if viewer
                    .document
                    .as_ref()
                    .unwrap()
                    .inspection
                    .single_selection()
                    .is_some()
                {
                    Panel::Component
                } else {
                    Panel::Info
                };
                viewer.toolbar.panel = (open != Some(panel)).then_some(panel);
            }
            Self::Fit => viewer.fit(),
            Self::Reset => {
                let doc = viewer.document.as_mut().unwrap();
                doc.inspection = crate::components::Inspection::initial(&doc.mesh);
                viewer.toolbar = State::default();
                if viewer.drawing() {
                    viewer.fit()
                } else {
                    viewer.camera.reset();
                }
            }
            Self::Projection => viewer.camera.toggle_projection(),
            Self::Grid => viewer.display.grid = !viewer.display.grid,
            Self::Axes => viewer.display.axes = !viewer.display.axes,
            Self::Mode(mode) => viewer.display.mode = mode,
            Self::Panel(panel) => viewer.toolbar.panel = (open != Some(panel)).then_some(panel),
        }
        if open != viewer.toolbar.panel {
            viewer.toolbar.tree_hover = None;
        }
        if viewer.toolbar.panel == Some(Panel::Hidden) {
            viewer.toolbar.hovered = None;
            viewer.toolbar.rows = viewer
                .document
                .as_ref()
                .unwrap()
                .inspection
                .hidden()
                .map(|i| (i, None))
                .collect();
        }
        crate::macos::refresh(viewer);
    }
}

pub const COMMANDS: &[(Action, &str, &str)] = &[
    (Action::Fit, "Fit Model", "f"),
    (Action::Reset, "Reset View", "r"),
    (Action::Panel(Panel::Views), "Views", "v"),
    (Action::Projection, "Orthographic Projection", "p"),
    (Action::Mode(Mode::Solid), "Solid", "1"),
    (Action::Mode(Mode::Edges), "Solid with Edges", "2"),
    (Action::Mode(Mode::Wireframe), "Wireframe", "3"),
    (Action::Grid, "Show Grid", "g"),
    (Action::Axes, "Show Axes", "a"),
    (Action::Panel(Panel::Colors), "Colors", "c"),
    (Action::Hide, "Hide or Show Selection", "h"),
    (Action::Isolate, "Toggle Isolation", "i"),
    (Action::Inspect, "Information", "shift+i"),
];

pub fn key(viewer: &mut Viewer, key: &str, shift: bool) -> bool {
    let Some((action, _, _)) = COMMANDS.iter().find(|(_, _, shortcut)| {
        let shifted = shortcut.strip_prefix("shift+");
        shift == shifted.is_some() && key.eq_ignore_ascii_case(shifted.unwrap_or(shortcut))
    }) else {
        return false;
    };
    if matches!(action, Action::Isolate) && viewer.nothing_selected() {
        Action::Inspect.apply(viewer);
    } else {
        action.apply(viewer);
    }
    true
}

pub struct Theme {
    surface: Color,
    pub foreground: Color,
    pub accent: Color,
    pub dark: bool,
}

impl Theme {
    pub fn new(dark: bool) -> Self {
        let color = |light, night| Color::srgb(if dark { night } else { light });
        Self {
            surface: color(0xfaf9fc, 0x28262e),
            foreground: color(0x2b2532, 0xf4f1f7),
            accent: color(0xae2364, 0xff96c7),
            dark,
        }
    }

    fn panel(&self, content: El) -> El {
        content
            .radius(15.0)
            .fill(self.surface.alpha(0.94))
            .border(1.0, self.foreground.alpha(0.13))
            .shadow(4.0, 15.0, Color::BLACK.alpha(0.18))
            .hit()
    }

    fn button(
        &self,
        glyph: &'static Icon,
        label: &'static str,
        selected: bool,
        action: Action,
    ) -> El {
        let color = if selected {
            self.accent
        } else {
            self.foreground
        };
        row()
            .key(glyph.name)
            .h(34.0)
            .px(8.)
            .center()
            .gap(5.0)
            .radius(9.0)
            .label(label)
            .help(if selected && matches!(action, Action::Panel(_)) {
                ""
            } else {
                label
            })
            .help_above()
            .focusable(true)
            .fill(if selected {
                color.alpha(0.16)
            } else {
                Color::TRANSPARENT
            })
            .hover(color.alpha(if selected { 0.24 } else { 0.09 }))
            .press(color.alpha(0.2))
            .child(icon(glyph, 18.0).color(color))
            .on_press(move |s: &mut Viewer, tx: &mut Tx| {
                tx.instant();
                action.apply(s);
            })
    }
}

fn caption(label: impl Into<String>, color: Color) -> El {
    text(label.into())
        .font(TextStyle::new(13.0, 500.0))
        .color(color)
}

pub fn view(viewer: &Viewer, cx: &Cx<Viewer>, t: &Theme) -> El {
    let (width, height) = cx.window_size();
    let panel = viewer.toolbar.panel;
    let divider = || el().size(1.0, 19.0).mx(4.0).fill(t.foreground.alpha(0.16));
    let button =
        |glyph, label, action: Action| t.button(glyph, label, action.selected(viewer), action);
    let mut fit = button(&icons::FIT, "Fit visible geometry (F)", Action::Fit);
    let mut views = button(
        &icons::VIEWS,
        "Standard views (V)",
        Action::Panel(Panel::Views),
    );
    let (glyph, help, title) = if viewer.camera.orthographic {
        (&icons::ORTHO, "Switch to perspective (P)", "Orthographic")
    } else {
        (
            &icons::PERSPECTIVE,
            "Switch to orthographic (P)",
            "Perspective",
        )
    };
    let mut projection = t.button(glyph, help, false, Action::Projection);
    if width >= 580.0 {
        fit = fit.child(caption("Fit", t.foreground));
        views = views.child(caption("Views", t.foreground));
        projection = projection.w(124.0).child(caption(title, t.foreground));
    }
    let mut bar = row()
        .key("toolbar")
        .padding(6.0)
        .center_y()
        .gap(1.0)
        .child(fit);
    if !viewer.drawing() {
        bar = bar
            .child(views.child(icon(&icons::DOWN, 12.0).color(t.foreground)))
            .child(projection)
            .child(divider());
        for (glyph, label, mode) in [
            (&icons::SOLID, "Solid (1)", Mode::Solid),
            (&icons::EDGES, "Solid with edges (2)", Mode::Edges),
            (&icons::WIRE, "Wireframe (3)", Mode::Wireframe),
        ] {
            bar = bar.child(button(glyph, label, Action::Mode(mode)));
        }
    }
    bar = bar.child(divider());
    for (glyph, label, action) in [
        (&icons::GRID, "Grid (G)", Action::Grid),
        (&icons::AXES, "Axes (A)", Action::Axes),
        (&icons::PALETTE, "Colors (C)", Action::Panel(Panel::Colors)),
        (
            &icons::INFO,
            "Model information (⇧I)",
            Action::Panel(Panel::Info),
        ),
    ] {
        if action.enabled(viewer) {
            let label = if viewer.drawing() && matches!(action, Action::Panel(Panel::Info)) {
                "Layers and dimensions (⇧I)"
            } else {
                label
            };
            let mut item = button(glyph, label, action);
            if viewer.drawing() && matches!(action, Action::Panel(Panel::Info)) {
                item = item.child(caption("Layers", t.foreground));
            }
            bar = bar.child(item);
        }
    }
    let mut overlay = row()
        .absolute(0.0, height - BOTTOM_INSET)
        .w_full()
        .h(46.0)
        .center()
        .child(t.panel(bar));
    let doc = viewer.document.as_ref().unwrap();
    if let Some(panel) = panel {
        let (anchor, content) = match panel {
            Panel::Hidden => return overlay,
            Panel::Component => {
                if let Some(i) = doc.inspection.single_selection() {
                    overlay = overlay.child(inspector::component(
                        t,
                        viewer,
                        i,
                        width,
                        height - BOTTOM_INSET,
                    ));
                }
                return overlay;
            }
            Panel::Views => (&icons::VIEWS, views_panel(t)),
            Panel::Colors => (&icons::PALETTE, colors(t, viewer)),
            Panel::Info => (&icons::INFO, inspector::view(t, doc, height)),
        };
        overlay = overlay.child(
            t.panel(content)
                .key("toolbar-panel")
                .anchored_fit(anchor.name, Side::Top, Align::Center, 15.0)
                .anchored_margin(12.0),
        );
    }
    overlay
}

fn views_panel(t: &Theme) -> El {
    let mut menu = col().w(156.0).padding(6.0);
    for (index, (view, label)) in View::STANDARD.into_iter().enumerate() {
        menu = menu.child(
            row()
                .key(label)
                .h(28.0)
                .px(10.0)
                .center_y()
                .focusable(true)
                .radius(8.0)
                .hover(t.foreground.alpha(0.09))
                .press(t.foreground.alpha(0.15))
                .child(caption(label, t.foreground))
                .child(spacer())
                .child(caption(format!("⌘{}", index + 1), t.foreground.alpha(0.65)))
                .on_press(move |s: &mut Viewer, tx: &mut Tx| s.select_view(view, tx)),
        );
    }
    menu
}

pub fn swatches() -> impl Iterator<Item = (&'static str, Option<Color>)> {
    [
        ("Default", None),
        ("Graphite", Some(0x252731)),
        ("Slate", Some(0x67788f)),
        ("White", Some(0xf3f4f6)),
        ("Blue", Some(0x679ffc)),
        ("Jade", Some(0x55c5a6)),
        ("Amber", Some(0xf5b45e)),
        ("Rose", Some(0xf381aa)),
    ]
    .into_iter()
    .map(|(name, value)| (name, value.map(Color::srgb)))
}

pub fn select_color(viewer: &mut Viewer, model: bool, rgb: Option<[f32; 3]>) {
    if model {
        viewer.display.model = rgb;
    } else {
        viewer.display.background = rgb;
    }
    crate::macos::refresh(viewer);
}

fn colors(t: &Theme, viewer: &Viewer) -> El {
    let mut panel = col().padding(14.0).gap(8.0);
    for (name, current, model) in [
        ("Model", viewer.display.model, true),
        ("Background", viewer.display.background, false),
    ] {
        let mut line = row().gap(4.0);
        for (title, paint) in swatches() {
            let rgb = paint.map(|c| [c.r, c.g, c.b]);
            let selected = rgb == current;
            let mut swatch = row()
                .key(format!("{name}-{title}"))
                .center()
                .size(26.0, 26.0)
                .radius(13.0)
                .border(
                    1.5,
                    if selected {
                        t.accent
                    } else {
                        Color::TRANSPARENT
                    },
                )
                .focusable(true)
                .label(format!("{name} · {title}"))
                .help(title)
                .help_above()
                .hover(t.foreground.alpha(0.12));
            if let Some(color) = paint {
                let mut disk = row()
                    .size(20.0, 20.0)
                    .radius(10.0)
                    .center()
                    .fill(color)
                    .border(1.0, t.foreground.alpha(0.15));
                if selected {
                    disk = disk.child(icon(&icons::CHECK, 14.0).color(if color.g > 0.35 {
                        Color::BLACK
                    } else {
                        Color::WHITE
                    }));
                }
                swatch = swatch.child(disk);
            } else {
                swatch = swatch.child(icon(&icons::RESET, 15.0).color(t.foreground));
            }
            line = line.child(swatch.on_press(move |s: &mut Viewer, tx: &mut Tx| {
                tx.instant();
                select_color(s, model, rgb);
            }));
        }
        panel = panel.child(caption(name, t.foreground)).child(line);
    }
    panel
}

fn information(t: &Theme, info: MeshInfo) -> El {
    let mut panel = col().w(220.0).padding(15.0).gap(8.0);
    let unit = match info.units {
        Units::Drawing(unit) => unit,
        Units::Millimeters => " mm",
        Units::Unspecified => " units",
    };
    let drawing = info.segments > 0;
    let mut count = (info.triangles + info.segments).to_string();
    for i in (1..count.len()).rev().skip(2).step_by(3) {
        count.insert(i, ',');
    }
    for (name, value) in ["X", "Y", "Z"]
        .into_iter()
        .take(if drawing { 2 } else { 3 })
        .zip(info.dimensions)
        .map(|(axis, n)| {
            if n > 0.0 && n < 0.001 || n >= 1e9 {
                return (axis, format!("{n:.3e}{unit}"));
            }
            let rounded = format!("{n:.3}");
            let number = rounded.trim_end_matches('0').trim_end_matches('.');
            (axis, format!("{number}{unit}"))
        })
        .chain([(if drawing { "Segments" } else { "Triangles" }, count)])
    {
        panel = panel.child(
            row()
                .center_y()
                .child(caption(name, t.foreground.alpha(0.7)))
                .child(spacer())
                .child(caption(value, t.foreground)),
        );
    }
    panel
}

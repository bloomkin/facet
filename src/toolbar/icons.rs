use rune::Icon;

macro_rules! glyph {
    ($name:ident, $path:literal) => {
        pub static $name: Icon = Icon {
            name: stringify!($name),
            view: 24.0,
            body: concat!(r#"<path fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" d=""#, $path, r#""/>"#),
        };
    };
}

glyph!(
    FIT,
    "M8 3H4Q3 3 3 4V8M16 3H20Q21 3 21 4V8M21 16V20Q21 21 20 21H16M8 21H4Q3 21 3 20V16 M8 8H16V16H8Z"
);
glyph!(
    VIEWS,
    "M12 2L22 7.5V16.5L12 22L2 16.5V7.5Z M2 7.5L12 13L22 7.5 M12 13V22"
);
glyph!(DOWN, "M5 9L12 16L19 9");
glyph!(PERSPECTIVE, "M3 3L21 7V17L3 21Z M3 12H21M10 5V19M16 6V18");
glyph!(ORTHO, "M3 4H21V20H3Z M3 12H21M9 4V20M15 4V20");
glyph!(GRID, "M7 3V21M17 3V21M3 7H21M3 17H21");
glyph!(
    AXES,
    "M4 3V20H21M2 5L4 3L6 5M19 18L21 20L19 22M4 20L17 7M13 7H17V11"
);
glyph!(
    PALETTE,
    "M12 2A10 10 0 1 0 12 22C15 22 15 20 14 18Q12 14 17 14C21 14 22 12 22 10Q21 2 12 2Z M7 11H7.5M11 7H11.5M16 8H16.5M8 16H8.5"
);
glyph!(
    INFO,
    "M12 2A10 10 0 1 0 12 22A10 10 0 1 0 12 2 M11 11H12V17M11 17H13M12 7V7.5"
);
glyph!(
    EDGES,
    "M12 2L22 7.5V16.5L12 22L2 16.5V7.5Z M2 7.5L12 13L22 7.5 M12 13V22 M2 7.5L12 22L22 7.5"
);
glyph!(
    WIRE,
    "M12 2L22 7.5V16.5L12 22L2 16.5V7.5Z M2 7.5L12 13L22 7.5 M12 2V22 M2 16.5L12 11L22 16.5"
);
glyph!(RESET, "M3 10A9 9 0 1 1 4 16 M3 4V10H9");
glyph!(CHECK, "M4 12L9 17L20 6");

pub static SOLID: Icon = Icon {
    name: "solid",
    view: 24.0,
    body: r#"<path d="M12 2L22 7.5L12 13L2 7.5Z" opacity=".55"/><path d="M2 7.5L12 13V22L2 16.5Z" opacity=".78"/><path d="M22 7.5V16.5L12 22V13Z"/>"#,
};

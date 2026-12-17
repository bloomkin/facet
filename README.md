# Facet

A macOS viewer for binary and ASCII STL files, built with Rust, Rune and Metal.

With Rust installed, run from the project directory:

```sh
cargo run --release -- path/to/model.stl
```

Drag to orbit. Shift-drag or scroll with two fingers to pan. Pinch or use the mouse wheel to zoom. Press **F** to reset the camera and fit the model.

Save or replace the STL at the same path to reload it without moving the camera. If a reload fails, Facet keeps the last valid model on screen and reports the error in the terminal.

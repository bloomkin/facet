# Facet

Facet is a macOS 3D viewer built with Rust, Rune and Metal. It opens binary and ASCII STL files and STEP solids (`.step` or `.stp`). STEP assemblies appear as a single model with part placements and available face and body colors.

Install Rust and the Xcode Command Line Tools, then run from the project directory. On the first build, Cadrum downloads prebuilt Open CASCADE libraries from GitHub for Apple silicon or Intel Macs.

```sh
cargo run --release -- path/to/model.step
```

Drag to orbit. Shift-drag or scroll with two fingers to pan. Pinch or use the mouse wheel to zoom. Press **F** to reset the camera and fit the model.

Save or replace the file at the same path to reload it without moving the camera. If a reload fails, Facet keeps the last valid model on screen and reports the error in the terminal.

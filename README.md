# Facet

Facet is a macOS 3D viewer built with Rust, Rune and Metal. It opens binary and ASCII STL files and STEP solids (`.step` or `.stp`). STEP assemblies appear as a single model with part placements and available face and body colors.

## Run

Install Rust and select Xcode 26 or newer with Icon Composer. The first build downloads prebuilt Open CASCADE libraries from GitHub through Cadrum.

```sh
cargo run --release
cargo run --release -- part.stl assembly.step
```

Run `packaging/macos/package.sh` to build the locally signed `target/release/Facet.app`. While Facet runs, its Dock icon follows the system’s light or dark appearance. Finder uses the native bundle icon.

## Open and inspect models

Launch without a path to choose files. Each model opens in a separate window titled with its filename. Press **⌘O** or choose **File → Open Recent** to open more. You can also use Finder’s **Open With** menu or drop files onto the app’s Dock icon or a model window.

Drag to orbit. Shift-drag or scroll with two fingers to pan. Pinch or use the mouse wheel to zoom. Press **F** to reset the camera and fit the model.

Save or replace a file at the same path to reload it without moving the camera. If a reload fails, Facet keeps the last valid model on screen and shows a warning in the window title.

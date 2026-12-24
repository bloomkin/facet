<p align="center">
  <img src="assets/banner.webp" alt="Facet" width="100%">
</p>

<p align="center">
  A lightweight DXF, glTF, STL, STEP and SolidWorks viewer for macOS.
</p>

## Install

See the [changelog](CHANGELOG.md) for what’s new.

1. Download the `.dmg` under **Assets** on the [latest Facet release](https://github.com/bloomkin/facet/releases/latest).
2. Open the DMG and drag **Facet** into **Applications**.
3. Open **Facet** from Applications.

Facet requires a Mac with Apple silicon running macOS 12 or later. To build it locally, see the [build instructions](packaging/macos/RELEASING.md).

After installing, choose **Facet → Check for Updates…** to check for a new version.

To open models from Terminal, choose **Facet → Install Command Line Tool…**. Run `facet model.stl` or `facet *.step` from any directory. The same menu lets you uninstall the command.

## Features

- **CAD and mesh formats** — Opens STL (ASCII and binary), OBJ (with `.mtl` colors and textures), 3MF, PLY (ASCII and binary), STEP (`.step`, `.stp`, `.stpz`), binary Open CASCADE BRep (`.brep`, `.brp`), SolidWorks parts and assemblies (`.sldprt`, `.sldasm`), and 2D DXF profiles.
- **glTF** — Inspect static `.glb` and `.gltf` scenes with named parts, vertex colors, and PNG or JPEG base-color textures. Buffers and images can be embedded or stored in the model folder and its subfolders. Materials render as opaque under Facet’s lighting.
- **Fluid navigation** — Orbit, roll, pan, and zoom around the cursor with mouse or trackpad, snap to standard views or any face, and switch between perspective and orthographic projection.
- **Assembly and layer inspection** — Browse component trees and DXF layers to select, hide, or isolate parts and inspect dimensions, statistics, and properties.
- **Display controls** — Switch between solid, solid with edges, and wireframe modes, toggle the grid and axes, and customize model and background colors.
- **Finder previews** — Generates Finder thumbnails and interactive Quick Look previews for all supported formats. macOS may restrict access to external files in Finder previews.
- **Live reload** — Reloads saved models and referenced glTF buffers and textures without resetting your camera.
- **Multi-window workflow** — Open each model in its own window via **⌘O**, drag-and-drop, or the `facet` CLI.

<p align="center">
  <img src="assets/banner.webp" alt="Facet" width="100%">
</p>

<p align="center">
  A lightweight STL and STEP viewer for macOS.
</p>

## Install

1. Download the `.dmg` under **Assets** on the [latest Facet release](https://github.com/timwedde/facet/releases/latest).
2. Open the DMG and drag **Facet** into **Applications**.
3. Open **Facet** from Applications.

Facet requires a Mac with Apple silicon running macOS 12 or later. To build it locally, see the [build instructions](packaging/macos/RELEASING.md).

After installing, choose **Facet → Check for Updates…** to check for a new version.

## Features

- **STL and STEP support** for binary and ASCII STL files, STEP solids and assemblies, including part positions and face colors.
- **Separate windows** for each model. Press **⌘O** to open files or drop them onto a window or the Dock icon.
- **Mouse and trackpad controls** to inspect a model. Drag to orbit, Shift-drag or scroll with two fingers to pan, and pinch or use the mouse wheel to zoom. Press **F** to fit the model.
- **Standard views** (**V**) with **⌘1–6** for Top, Bottom, Left, Right, Front and Back, in order. Move the pointer near the top-right corner to reveal the cube. Click a face or corner to snap to it, or drag to rotate. Press **P** to switch between perspective and orthographic projection.
- **Display controls** for solid (**1**), solid with edges (**2**), and wireframe (**3**). Toggle the grid with **G** and axes with **A**, or press **C** to open the palette and change model and background colors.
- **Model information** shows dimensions and triangle count when you press **I**. STEP dimensions are in millimeters. STL files have no built-in unit.
- **Live reload** keeps your camera in place when you save a file. If a save fails to load, the last valid model stays visible.

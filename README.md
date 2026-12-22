<p align="center">
  <img src="assets/banner.webp" alt="Facet" width="100%">
</p>

<p align="center">
  A lightweight DXF, STL, STEP and SolidWorks viewer for macOS.
</p>

## Install

See the [changelog](CHANGELOG.md) for what’s new.

1. Download the `.dmg` under **Assets** on the [latest Facet release](https://github.com/timwedde/facet/releases/latest).
2. Open the DMG and drag **Facet** into **Applications**.
3. Open **Facet** from Applications.

Facet requires a Mac with Apple silicon running macOS 12 or later. To build it locally, see the [build instructions](packaging/macos/RELEASING.md).

After installing, choose **Facet → Check for Updates…** to check for a new version.

To open models from Terminal, choose **Facet → Install Command Line Tool…**. Run `facet model.stl` or `facet *.step` from any directory. The same menu lets you uninstall the command.

## Features

- **DXF profiles** open in a flat top view. Drag or swipe to pan and pinch or scroll to zoom. Click a line to select its layer, or open **Layers** for dimensions, visibility and isolation. Finder supports thumbnails and interactive Quick Look previews.
- **DXF coverage** includes ASCII and binary model-space lines, polylines with curved edges, circles, arcs, ellipses, control-point splines and nested blocks. Facet displays centerlines and outlines. Text, dimensions, hatch fills, paper layouts and 3D solids are outside the profile view. Convert lettering to outlines to see engraving paths.
- **STL and STEP support** for binary and ASCII STL files, STEP solids and assemblies, including part positions and face colors.
- **SolidWorks parts and assemblies** (`.sldprt`, `.sldasm`) use saved display geometry, colors and placements. Keep referenced parts beside the assembly. If a file has no saved geometry, open the parent assembly or export as STEP.
- **SolidWorks inspection** lets you click a component to select it. **Shift-click** in the model or component tree to add or remove parts. Press **H** to hide or show the selection and **I** to toggle isolation. Hover in the component tree to highlight a part or subassembly in amber. Click the hidden count and hover over a part for a translucent blue preview. Click to restore it or click again before the row clears to hide it again. **Show all** restores everything. Appearance labels can be generic defaults.
- **Separate windows** for each model. Press **⌘O** to open files or drop them onto a window or the Dock icon.
- **Mouse and trackpad controls** to inspect a model. Right-drag or swipe with two fingers to orbit around the point under the cursor. Twist two fingers to roll around the same point. Hold **Shift** with either orbit gesture or middle-drag to pan. Pinch or use the wheel to zoom at the cursor.
- **Face alignment** with **Space** over a face to frame it straight on. Orbit to return to the previous projection.
- **Fit and reset** with **F** to fit visible geometry at the current orientation or **R** to clear selection, restore all components and return to the initial angle, framing and perspective.
- **Standard views** (**V**) with **⌘1–6** for Top, Bottom, Left, Right, Front and Back, in order. Move the pointer near the top-right corner to reveal the cube. Click a face or corner to snap to it, or drag to rotate. Standard views reset roll. Press **P** to switch between perspective and orthographic projection.
- **Display controls** for solid (**1**), solid with edges (**2**), and wireframe (**3**). Toggle the grid with **G** and axes with **A**, or press **C** to open the palette and change model and background colors.
- **Information** opens with **I** when nothing is selected. It opens next to a single selected component with **Shift+I**. With multiple parts or nothing selected, the shortcut opens model statistics, saved properties and the component tree where available. The toolbar info button always opens the model panel. STEP and SolidWorks dimensions are in millimeters. STL files have no built-in unit.
- **Live reload** keeps your camera in place when you save a file. If a save fails to load, the last valid model stays visible.

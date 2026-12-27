# Facet changelog

## Unreleased

## 0.1.9 — 2026-12-27

### Fixed

- Fixed a crash when opening models with textures that use mipmaps.

## 0.1.8 — 2026-12-24

### Added

- Open Wavefront OBJ models (`.obj`) with groups, vertex colors, and `.mtl` colors and base-color textures, reloading referenced `.mtl` and texture files on save.
- Open 3MF models (`.3mf`) with units, component hierarchies, colors, and metadata.
- Open ASCII and binary PLY meshes (`.ply`) with normals and vertex or face colors.
- Open 2D SVG profiles (`.svg`) with layer inspection, units, curves, and transforms.
- Open gzip-compressed STEP (`.stpz`) and binary Open CASCADE BRep (`.brep`, `.brp`) models.

### Changed

- Faster model loading, Quick Look previews, and lower peak memory usage across all supported formats.

## 0.1.7 — 2026-12-23

### Added

- Open static glTF models (`.glb` and `.gltf`) with inspectable parts, vertex colors, and embedded or local textures.
- Facet reloads the scene when a referenced buffer or texture changes.
- Preview GLB models in Quick Look and see thumbnails in Finder.

## 0.1.6 — 2026-12-22

### Changed

- Facet now checks for updates in the Bloomkin GitHub organization.

## 0.1.5 — 2026-12-22

### Fixed

- Trackpad panning in DXF Quick Look previews now follows the same direction as Facet.
- DXF thumbnails are centered and fill the available space in Finder on Retina displays.

## 0.1.4 — 2026-12-22

### Added

- Open ASCII and binary DXF profiles in a flat view. Check drawing dimensions, click a line to select its layer, and hide or isolate layers.
- Preview DXF files in Quick Look and see thumbnails in Finder.
- Press I with nothing selected to open model information.

### Fixed

- The information popup for a selected layer or component now stays inside the window.

## 0.1.3 — 2026-12-18

### Changed

- Maintenance release with internal changes to gesture handling, the inspector, and SolidWorks loading.

## 0.1.2 — 2026-12-18

### Added

- Explore STEP, STL, and SolidWorks models in interactive Quick Look previews. Assembly previews can load referenced SolidWorks parts.
- See model thumbnails in Finder. SolidWorks thumbnails use the preview image saved in the file.

## 0.1.1 — 2026-12-18

### Added

- Open SolidWorks parts and assemblies using their saved geometry, colors, and component positions.
- Inspect component properties, Shift-click to select multiple parts, and hide or isolate them. Hover over hidden parts to preview them before restoring them.
- Twist two fingers to roll the model around the point under the cursor.

### Changed

- Press F to fit visible geometry or R to restore the initial view, show all components, and clear the selection.

## 0.1.0 — 2026-12-17

### Added

- Open STL and STEP models in separate windows from Finder or the command line.
- Orbit, pan, and zoom around the cursor, align the view to a face, or snap to a standard view.
- Inspect dimensions and triangle counts, switch between solid and wireframe views, and customize colors.
- Reload models automatically when files change while keeping the camera in place.

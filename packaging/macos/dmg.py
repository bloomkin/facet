from pathlib import Path

files = [defines["app"]]
symlinks = {"Applications": "/Applications"}
icon = str(Path(defines["app"]) / "Contents/Resources/Facet.icns")
background = defines["background"]
format = "ULMO"
show_pathbar = True
show_status_bar = True
# Leave the full 320-point background visible below the title and above both bars.
window_rect = ((150, 150), (560, 408))
icon_size = 82
icon_locations = {"Facet.app": (151, 152), "Applications": (409, 152)}

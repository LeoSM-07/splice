# dmgbuild settings for the Splice installer disk image.
# Populated by scripts/make-dmg.sh through the environment; not meant to be run by hand.
import os

app = os.environ["SPLICE_DMG_APP"]
app_name = os.path.basename(app)
background = os.environ["SPLICE_DMG_BACKGROUND"]
volume_icon = os.environ.get("SPLICE_DMG_ICON", "")

# Layout constants (points, top-left origin of the 660x400 content area). Keep in sync with
# scripts/dmg/background.swift: its panel starts below the 52 pt app-style titlebar and the
# arrow sits on the icon centre line between these two slots.
WINDOW_WIDTH = 660
WINDOW_HEIGHT = 400
LEFT_ICON = (165, 170)
RIGHT_ICON = (495, 170)

filename = os.environ["SPLICE_DMG_OUT"]
format = "UDZO"
filesystem = "HFS+"

files = [app]
symlinks = {"Applications": "/Applications"}
icon = volume_icon or None
background = background

# Finder window: fixed 660x400, icon view, no toolbar/sidebar/status bar/path bar.
window_rect = ((120, 120), (WINDOW_WIDTH, WINDOW_HEIGHT))
default_view = "icon-view"
icon_size = 128
text_size = 14
show_status_bar = False
show_tab_view = False
show_toolbar = False
show_pathbar = False
show_sidebar = False
show_icon_preview = False
show_item_info = False
label_pos = "bottom"

icon_locations = {
    app_name: LEFT_ICON,
    "Applications": RIGHT_ICON,
}

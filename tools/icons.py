"""Traces assets/brand/icons.png into crates/fang-ui/src/icons.rs.

Needs numpy and opencv-python. Run from the repository root, then run cargo fmt.
"""

import cv2

NAMES = """BACK FORWARD RELOAD STOP HOME BOOKMARK
PLUS - MENU SEARCH SITE_SETTINGS LOCK
SHIELD DOWNLOAD HISTORY SETTINGS EXTENSIONS SIDEBAR
PRIVATE WALLET TRANSLATE GLOBE STAR BIN""".split()
CELL = 256
CREAM, BACKGROUND = 246, 57  # brightness of the drawing

gray = cv2.cvtColor(cv2.imread("assets/brand/icons.png"), cv2.COLOR_BGR2GRAY)
out = [
    "//! Icon shapes, made by tools/icons.py from assets/brand/icons.png.",
    "",
    "/// Outlines around the middle of the icon. Overlapping outlines are holes.",
    "pub type Icon = &'static [&'static [(i8, i8)]];",
    "",
    "/// Width and height of the space the points are in.",
    "pub const SIZE: f32 = 200.0;",
]
for index, name in enumerate(NAMES):
    if name == "-":
        continue
    y, x = (n * CELL for n in divmod(index, 6))
    mask = (gray[y : y + CELL, x : x + CELL] > (CREAM + BACKGROUND) // 2).astype("uint8")
    left, top, width, height = cv2.boundingRect(mask)
    assert 0 < left and left + width < CELL and 0 < top and top + height < CELL, name
    assert max(width, height) <= 220, (name, width, height)
    found, _ = cv2.findContours(mask, cv2.RETR_CCOMP, cv2.CHAIN_APPROX_NONE)
    out += ["", "#[rustfmt::skip]", f"pub const {name}: Icon = &["]
    for contour in found:
        if cv2.contourArea(contour) < 30:
            continue
        points = cv2.approxPolyDP(contour, 0.8, True)[:, 0]
        moved = [
            (round(px - left - (width - 1) / 2), round(py - top - (height - 1) / 2))
            for px, py in points.tolist()
        ]
        out.append("    &[" + ", ".join(f"({a}, {b})" for a, b in moved) + "],")
    out.append("];")
with open("crates/fang-ui/src/icons.rs", "w", encoding="utf8", newline="\n") as file:
    file.write("\n".join(out) + "\n")

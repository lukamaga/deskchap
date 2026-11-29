#!/usr/bin/env python3
"""Draw the Deskchap app icons and the menu bar icon: Chap in the Graphite look.

    python3 -I tools/make_icon.py               # write every icon file
    python3 -I tools/make_icon.py --skip-icns   # everything but icon.icns (no macOS needed)

Outputs, relative to the repository root:

    app/src-tauri/icons/icon.png            512 x 512
    app/src-tauri/icons/32x32.png, 64x64.png, 128x128.png and 128x128@2x.png (256 x 256)
    app/src-tauri/icons/icon.icns           16 to 1024 pixels, made with macOS iconutil
    app/src-tauri/icons/icon.ico            16, 24, 32, 48, 64 and 256 pixels
    app/src-tauri/icons/tray-template.png   44 x 44 menu bar template image, black on transparent
    plugin/.claude-plugin/icon.png          512 x 512, the plugin's icon

The app icon is drawn at 1024 x 1024 and scaled down with Lanczos: Chap's head
and ears, from idle frame 0 of the real atlas (pets/chap/spritesheet.webp),
rise from the bottom edge of a rounded graphite square with a soft blue glow.
The menu bar icon is the same head drawn by hand on a 22 x 22 grid, at 2x.
Pillow is the only Python dependency; icon.icns also needs iconutil (macOS).
"""

from __future__ import annotations

import argparse
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parent.parent

SIZE = 1024
REF = 512  # the design was made at 512 x 512; every length below is at that size
K = SIZE // REF
CELL_W, CELL_H, ATLAS_SCALE = 192, 208, 4  # one grid pixel is 4 x 4 atlas pixels

# The Graphite look (the same colours as tools/make_demo.py and tools/make_banner.py).
TOP, BOTTOM = (52, 56, 66), (24, 26, 31)
GLOWS = [
    # ellipse on a 720 x 240 canvas, stretched to the icon, and its colour
    ((470, -120, 820, 150), (76, 194, 255, 70)),
    ((-140, 120, 260, 400), (120, 130, 160, 60)),
]
BACK_GLOW = ((96, 200, 416, 520), (76, 194, 255, 90))  # behind Chap
INSET, RADIUS = 50, 92  # the rounded square: 412 of 512, like the macOS icon grid
SHADOW_ALPHA, SHADOW_BLUR, SHADOW_DY = 80, 10, 8

PNGS = {"icon.png": 512, "32x32.png": 32, "64x64.png": 64, "128x128.png": 128, "128x128@2x.png": 256}
ICO_SIZES = [16, 24, 32, 48, 64, 256]
ICONSET = [(16, 1), (16, 2), (32, 1), (32, 2), (128, 1), (128, 2), (256, 1), (256, 2), (512, 1), (512, 2)]

TRAY = [
    # Chap's head: the orange mast, the black blade, the helmet and the visor with two eyes
    "......................",
    ".....##...............",
    ".....##..........#....",
    ".....##..........##...",
    ".....##.........###...",
    ".....##.........###...",
    ".....##.........##....",
    ".....##........###....",
    ".....##........##.....",
    ".....############.....",
    "....##############....",
    "...################...",
    "...###..........###...",
    "...##..###..###..##...",
    "...##..###..###..##...",
    "...##..###..###..##...",
    "...##............##...",
    "...###..........###...",
    "...################...",
    "...################...",
    "......##########......",
    "......................",
]


def idle_grid(atlas_path: Path) -> Image.Image:
    """Idle frame 0 at one pixel per grid pixel (48 x 52)."""
    atlas = Image.open(atlas_path).convert("RGBA")
    cell = atlas.crop((0, 0, CELL_W, CELL_H))
    return cell.resize((CELL_W // ATLAS_SCALE, CELL_H // ATLAS_SCALE), Image.NEAREST)


def wallpaper(size: int) -> Image.Image:
    """The Graphite gradient with its glows, like the demo's desktop, stretched to a square."""
    img = Image.new("RGB", (size, size))
    px = img.load()
    for y in range(size):
        for x in range(size):
            t = (x / size) * 0.55 + (y / size) * 0.45
            px[x, y] = tuple(round(a + (b - a) * t) for a, b in zip(TOP, BOTTOM))
    glows = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    d = ImageDraw.Draw(glows)
    sx, sy = REF / 720, REF / 240
    for (x0, y0, x1, y1), colour in GLOWS:
        d.ellipse((x0 * sx * K, y0 * sy * K, x1 * sx * K, y1 * sy * K), fill=colour)
    glows = glows.filter(ImageFilter.GaussianBlur(60 * max(sx, sy) ** 0.5 * K))
    return Image.alpha_composite(img.convert("RGBA"), glows)


def make_icon(grid: Image.Image) -> Image.Image:
    bg = wallpaper(SIZE)
    glow = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
    box, colour = BACK_GLOW
    ImageDraw.Draw(glow).ellipse([v * K for v in box], fill=colour)
    bg = Image.alpha_composite(bg, glow.filter(ImageFilter.GaussianBlur(50 * K)))

    # Chap's head and ears: the top 70 percent of the idle frame.
    left, top, right, bottom = grid.getbbox()
    head = grid.crop((left, top, right, top + int((bottom - top) * 0.7)))
    head = head.crop(head.getbbox())
    room = (REF - 2 * INSET) * 0.72
    s = max(1, min(int(room / head.width), int(room / head.height))) * K
    big = head.resize((head.width * s, head.height * s), Image.NEAREST)
    x = (SIZE - big.width) // 2
    y = SIZE - INSET * K - big.height + s  # one grid pixel under the edge of the square
    shadow = Image.new("RGBA", big.size, (0, 0, 0, 0))
    shadow.putalpha(big.getchannel("A").point(lambda v: SHADOW_ALPHA if v else 0))
    bg.alpha_composite(shadow.filter(ImageFilter.GaussianBlur(SHADOW_BLUR * K)), (x, y + SHADOW_DY * K))
    bg.alpha_composite(big, (x, y))

    ss = 4  # supersampled mask for smooth corners
    a, b = INSET * K * ss, (SIZE - INSET * K) * ss - 1
    mask = Image.new("L", (SIZE * ss, SIZE * ss), 0)
    ImageDraw.Draw(mask).rounded_rectangle((a, a, b, b), RADIUS * K * ss, fill=255)
    icon = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
    icon.paste(bg, (0, 0), mask.resize((SIZE, SIZE), Image.LANCZOS))
    return icon


def make_tray() -> Image.Image:
    n = len(TRAY)
    img = Image.new("RGBA", (n, n), (0, 0, 0, 0))
    for y, row in enumerate(TRAY):
        assert len(row) == n, (y, len(row))
        for x, ch in enumerate(row):
            if ch == "#":
                img.putpixel((x, y), (0, 0, 0, 255))
    return img.resize((n * 2, n * 2), Image.NEAREST)


def scaled(icon: Image.Image, size: int) -> Image.Image:
    return icon if size == icon.width else icon.resize((size, size), Image.LANCZOS)


def write_icns(icon: Image.Image, path: Path) -> None:
    if not shutil.which("iconutil"):
        raise SystemExit("icon.icns needs iconutil (macOS); run with --skip-icns elsewhere")
    with tempfile.TemporaryDirectory() as tmp:
        iconset = Path(tmp) / "icon.iconset"
        iconset.mkdir()
        for size, factor in ICONSET:
            name = f"icon_{size}x{size}" + ("@2x" if factor == 2 else "") + ".png"
            scaled(icon, size * factor).save(iconset / name, optimize=True)
        subprocess.run(["iconutil", "-c", "icns", "-o", str(path), str(iconset)], check=True)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--root", default=str(ROOT), help="repository root (default: this script's parent)")
    ap.add_argument("--skip-icns", action="store_true", help="do not write icon.icns (it needs macOS iconutil)")
    args = ap.parse_args()
    root = Path(args.root)
    icons = root / "app" / "src-tauri" / "icons"
    icons.mkdir(parents=True, exist_ok=True)

    icon = make_icon(idle_grid(root / "pets" / "chap" / "spritesheet.webp"))
    written = []
    for name, size in PNGS.items():
        scaled(icon, size).save(icons / name, optimize=True)
        written.append(icons / name)
    ico = icons / "icon.ico"
    frames = [scaled(icon, s) for s in ICO_SIZES]
    frames[-1].save(ico, format="ICO", sizes=[(s, s) for s in ICO_SIZES], append_images=frames[:-1])
    written.append(ico)
    if not args.skip_icns:
        write_icns(icon, icons / "icon.icns")
        written.append(icons / "icon.icns")
    make_tray().save(icons / "tray-template.png", optimize=True)
    written.append(icons / "tray-template.png")
    plugin_icon = root / "plugin" / ".claude-plugin" / "icon.png"
    plugin_icon.parent.mkdir(parents=True, exist_ok=True)
    scaled(icon, 512).save(plugin_icon, optimize=True)
    written.append(plugin_icon)
    for p in written:
        print(p.relative_to(root))
    return 0


if __name__ == "__main__":
    sys.exit(main())

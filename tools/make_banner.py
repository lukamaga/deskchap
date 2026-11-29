#!/usr/bin/env python3
"""Make docs/media/banner.svg, the banner at the top of the README.

    python3 -I tools/make_banner.py           # write docs/media/banner.svg
    python3 -I tools/make_banner.py --out F   # write it somewhere else

The banner has the Graphite look of the app icon and the demo: a dark gradient
with a soft blue glow and a few small pixel stars. Chap stands on the left under
the app's bubble, the wordmark and the subtitle are in the middle, and the hook
events are listed in light blue on the right.

Chap is idle frame 0 of the real atlas, pets/chap/spritesheet.webp, drawn as
crisp rects grouped by colour, so the banner stays sharp at any size. Only
Pillow is needed, to read the atlas.
"""

from __future__ import annotations

import argparse
import sys
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent.parent

W, H = 1280, 320
RADIUS = 22
CELL_W, CELL_H, ATLAS_SCALE = 192, 208, 4  # one grid pixel is 4 x 4 atlas pixels
PET_SCALE = 4  # banner pixels per grid pixel
PET_CX, PET_FEET = 268, 296  # centre of Chap and the row under its feet

# The Graphite look (the same colours as tools/make_demo.py and tools/make_icon.py).
TOP, BOTTOM = (52, 56, 66), (24, 26, 31)
GLOWS = [
    # ellipse on a 720 x 240 canvas, colour, alpha: blue at the top right, grey at the bottom left
    ((470, -120, 820, 150), (76, 194, 255), 70),
    ((-140, 120, 260, 400), (120, 130, 160), 60),
]
GLOW_BLUR = 60  # on the 720 x 240 canvas
STARS = [(690, 52, 3), (1010, 26, 3), (960, 120, 2), (872, 31, 2), (980, 250, 3)]
STAR = "#e8ecf8"
INK = "#f5f7fa"
BLUE = "#4cc2ff"
SOFT = "#969eac"
BUBBLE = "#18181c"
SANS = "'Avenir Next', Avenir, Inter, 'Segoe UI', 'Helvetica Neue', Helvetica, Arial, sans-serif"
MONO = "Menlo, ui-monospace, SFMono-Regular, Consolas, monospace"
HOOKS = ["SessionStart", "UserPromptSubmit", "PermissionRequest", "Notification", "Stop", "PostToolUseFailure",
         "StopFailure"]
HOOK_TINTS = ["#cbe4f6", "#c2e1f6", "#b8def7"]  # light blue, a little lighter or darker by row


def hexrgb(c: tuple[int, int, int]) -> str:
    return "#%02x%02x%02x" % c


def num(v: float) -> str:
    return f"{v:.2f}".rstrip("0").rstrip(".")


def idle_grid(atlas_path: Path) -> Image.Image:
    """Idle frame 0 at one pixel per grid pixel (48 x 52)."""
    atlas = Image.open(atlas_path).convert("RGBA")
    cell = atlas.crop((0, 0, CELL_W, CELL_H))
    grid = cell.resize((CELL_W // ATLAS_SCALE, CELL_H // ATLAS_SCALE), Image.NEAREST)
    if grid.resize(cell.size, Image.NEAREST).tobytes() != cell.tobytes():
        raise SystemExit(f"{atlas_path}: idle frame 0 is not made of {ATLAS_SCALE} x {ATLAS_SCALE} pixels")
    return grid


def pet_rects(grid: Image.Image) -> tuple[list[str], int, int]:
    """Rows of same-coloured pixels as rects, one <g> per colour, and the size."""
    x0, y0, x1, y1 = grid.getbbox()
    px = grid.load()
    groups: dict[tuple[int, int, int, int], list[str]] = {}
    for y in range(y0, y1):
        x = x0
        while x < x1:
            c = px[x, y]
            if c[3] == 0:
                x += 1
                continue
            start = x
            while x < x1 and px[x, y] == c:
                x += 1
            groups.setdefault(c, []).append(f'<rect x="{start - x0}" y="{y - y0}" width="{x - start}" height="1"/>')
    out = []
    for (r, g, b, a), rects in groups.items():
        opacity = "" if a == 255 else f' fill-opacity="{num(a / 255)}"'
        out.append(f'      <g fill="{hexrgb((r, g, b))}"{opacity}>' + "".join(rects) + "</g>")
    return out, x1 - x0, y1 - y0


def gradient_end() -> tuple[float, float]:
    """End of the background gradient: colour t = 0.55 x / W + 0.45 y / H, like the demo wallpaper."""
    dx, dy = 0.55 / W, 0.45 / H
    n = dx * dx + dy * dy
    return dx / n, dy / n


def banner(grid: Image.Image) -> str:
    rects, pw, ph = pet_rects(grid)
    pet_w, pet_h = pw * PET_SCALE, ph * PET_SCALE
    pet_x, pet_y = PET_CX - pet_w // 2, PET_FEET - pet_h
    bubble_y = pet_y - 40  # 30 high, 10 above the tip of the tall ear
    sx, sy = W / 720, H / 240
    blur = GLOW_BLUR * max(sx, sy) ** 0.5
    gx, gy = gradient_end()

    glows = []
    for (a, b, c, d), colour, alpha in GLOWS:
        cx, cy = (a + c) / 2 * sx, (b + d) / 2 * sy
        rx, ry = (c - a) / 2 * sx, (d - b) / 2 * sy
        glows.append(
            f'      <ellipse cx="{num(cx)}" cy="{num(cy)}" rx="{num(rx)}" ry="{num(ry)}" '
            f'fill="{hexrgb(colour)}" fill-opacity="{num(alpha / 255)}"/>'
        )
    stars = [
        f'      <rect x="{x}" y="{y}" width="{s}" height="{s}"/>' for x, y, s in STARS
    ]
    hooks = [
        f'      <text x="1060" y="{56 + k * 28}" fill="{HOOK_TINTS[k % 3]}">{name}</text>'
        for k, name in enumerate(HOOKS)
    ]

    return "\n".join(
        [
            f'<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{H}" viewBox="0 0 {W} {H}" '
            'role="img" aria-labelledby="title desc">',
            '  <title id="title">deskchap</title>',
            '  <desc id="desc">Chap, a small pixel-art robot with an orange and a black antenna ear and a heart '
            "that glows, stands under a bubble that says Done · my-app, beside the words deskchap: a desktop pet "
            "for Claude Code. macOS, Windows, open source, local only.</desc>",
            "  <defs>",
            f'    <linearGradient id="sky" gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="{num(gx)}" y2="{num(gy)}">',
            f'      <stop offset="0" stop-color="{hexrgb(TOP)}"/>',
            f'      <stop offset="1" stop-color="{hexrgb(BOTTOM)}"/>',
            "    </linearGradient>",
            f'    <filter id="soft" filterUnits="userSpaceOnUse" x="-400" y="-400" width="{W + 800}" height="{H + 800}">',
            f'      <feGaussianBlur stdDeviation="{num(blur)}"/>',
            "    </filter>",
            '    <filter id="floor" x="-20%" y="-100%" width="140%" height="300%">',
            '      <feGaussianBlur stdDeviation="4"/>',
            "    </filter>",
            f'    <clipPath id="frame"><rect width="{W}" height="{H}" rx="{RADIUS}"/></clipPath>',
            "  </defs>",
            "",
            '  <g clip-path="url(#frame)">',
            f'    <rect width="{W}" height="{H}" fill="url(#sky)"/>',
            "",
            "    <!-- soft glows -->",
            '    <g filter="url(#soft)">',
            *glows,
            "    </g>",
            "",
            "    <!-- pixel stars -->",
            f'    <g fill="{STAR}" shape-rendering="crispEdges">',
            *stars,
            "    </g>",
            "",
            "    <!-- hook events, right side -->",
            f'    <g font-family="{MONO}" font-size="14">',
            *hooks,
            "    </g>",
            "",
            "    <!-- floor shadow -->",
            f'    <ellipse cx="{PET_CX}" cy="{PET_FEET - 2}" rx="90" ry="8" fill="#000000" fill-opacity="0.27" '
            'filter="url(#floor)"/>',
            "",
            f"    <!-- Chap, idle frame 0 of the default pet (CC BY-NC-ND 4.0), {PET_SCALE} px per art pixel -->",
            f'    <g transform="translate({pet_x} {pet_y}) scale({PET_SCALE})" shape-rendering="crispEdges">',
            *rects,
            "    </g>",
            "",
            "    <!-- bubble, like the app's -->",
            "    <g>",
            f'      <rect x="{PET_CX - 72}" y="{bubble_y}" width="144" height="30" rx="15" fill="{BUBBLE}" '
            'fill-opacity="0.92"/>',
            f'      <text x="{PET_CX}" y="{bubble_y + 21}" text-anchor="middle" font-family="{SANS}" font-size="16" '
            'font-weight="600" fill="#ffffff">Done · my-app</text>',
            "    </g>",
            "",
            "    <!-- wordmark -->",
            f'    <g font-family="{SANS}">',
            f'      <text x="462" y="150" font-size="88" font-weight="800" fill="{INK}">deskchap</text>',
            f'      <text x="466" y="198" font-size="28" font-weight="600" fill="{BLUE}">A desktop pet for Claude Code</text>',
            f'      <text x="467" y="242" font-size="17" font-weight="500" fill="{SOFT}" xml:space="preserve" '
            'style="white-space: pre">macOS  ·  Windows  ·  open source  ·  local only</text>',
            "    </g>",
            "  </g>",
            "</svg>",
            "",
        ]
    )


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--root", default=str(ROOT), help="repository root (default: this script's parent)")
    ap.add_argument("--out", help="output SVG (default: docs/media/banner.svg)")
    args = ap.parse_args()
    root = Path(args.root)
    out = Path(args.out) if args.out else root / "docs" / "media" / "banner.svg"
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(banner(idle_grid(root / "pets" / "chap" / "spritesheet.webp")), encoding="utf-8")
    print(out)
    return 0


if __name__ == "__main__":
    sys.exit(main())

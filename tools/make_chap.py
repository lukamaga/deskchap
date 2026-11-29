#!/usr/bin/env python3
# Copyright (c) Lukash Magalinski. SPDX-License-Identifier: CC-BY-NC-ND-4.0
# This script holds Chap's pixel art as code, so it is under Chap's license,
# CC BY-NC-ND 4.0 (pets/chap/LICENSE.md), not under the MIT License of the
# rest of the repository.
"""Draw Chap, the default Deskchap pet: a small robot with antenna ears and a heart.

Chap wears gunmetal armour: a big rounded helmet with a dark visor and blue
square LED eyes, a lit brow, a strip of yellow tape on the forehead and a
grille under the visor. Its two antenna ears show how it feels: the left one
is a tall orange mast, the right one a black blade tilted outwards. They stand
up when it is happy, the black one bends when it needs you, and both hang
beside the head when something failed. A heart glows on its chest. At work it
types on a small keyboard, and a little terminal window floats beside its head.

This script holds Chap's pixel art as code. Like the pictures it makes, it is
under CC BY-NC-ND 4.0 (see pets/<id>/LICENSE.md), not under the MIT License of
the rest of the repository: you can run it and share it unchanged with credit,
but not commercially, and you cannot share changed versions of it.

    python3 -I tools/make_chap.py            # write every output in this repository
    python3 -I tools/make_chap.py --out DIR  # write into another folder laid out like it

Outputs, relative to the repository root, where <id> is PET_ID below:

    pets/<id>/spritesheet.webp    Codex v2 atlas: 1536 x 2288, 8 x 11 cells of 192 x 208
    pets/<id>/pet.json
    pets/<id>/LICENSE.md          CC BY-NC-ND 4.0
    docs/media/<id>-sheet.png     labelled contact sheet of every row, at half size
    docs/media/<id>-preview.gif   several states in sequence, at the contract timings
    docs/media/<id>-<row>.gif     one looping preview per row, and <id>-look.gif
    docs/media/<id>-hero.png      idle frame 0 at 4x on a soft background

Every frame is drawn on a 48 x 52 grid and scaled by 4 with nearest neighbour.
Pillow is the only dependency.
"""

from __future__ import annotations

import argparse
import json
import math
import sys
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont, features

HERE = Path(__file__).resolve().parent

# The pet's id (folder, file names, /config value) and its name in the menu.
PET_ID = "chap"
NAME = "Chap"

# Grid and atlas geometry (Deskchap docs/architecture.md, "Pets").
GW, GH = 48, 52
SCALE = 4
CELL_W, CELL_H = GW * SCALE, GH * SCALE  # 192 x 208
COLUMNS = 8
ROWS = [
    # name, frame count, durations in ms
    ("idle", 6, [280, 110, 110, 140, 140, 320]),
    ("running-right", 8, [120] * 7 + [220]),
    ("running-left", 8, [120] * 7 + [220]),
    ("waving", 4, [140] * 3 + [280]),
    ("jumping", 5, [140] * 4 + [280]),
    ("failed", 8, [140] * 7 + [240]),
    ("waiting", 6, [150] * 5 + [260]),
    ("running", 6, [120] * 5 + [220]),
    ("review", 6, [150] * 5 + [280]),
]
LOOK_STEPS = 16  # rows 9 and 10, clockwise from up in 22.5 degree steps

# ---------------------------------------------------------------- palette

PALETTE = {
    "outline": "#14131b",
    "metal_light": "#a3a9ba",
    "metal": "#7a8092",
    "metal_shade": "#5a5f70",
    "metal_deep": "#3e4252",
    "joint": "#24252f",
    "joint_light": "#3b3d4b",
    "visor": "#0b0d14",
    "visor_gloss": "#262b3c",
    "led": "#4cc2ff",
    "led_core": "#d2f3ff",
    "led_dim": "#1f6aa6",
    "orange": "#ff7a2c",
    "orange_light": "#ffad6b",
    "orange_dark": "#c45117",
    "black": "#25262f",
    "black_light": "#4a4d5c",
    "black_dark": "#121218",
    "tape": "#f2cf4a",
    "tape_dark": "#b8922a",
    "heart": "#ff5f6d",
    "heart_core": "#ffd0b8",
    "heart_light": "#ff9ea5",
    "heart_dim": "#b83f55",
    "white": "#ffffff",
    "glow": "#ffd65c",
    "amber": "#ffa94d",
    "tear": "#8fd2f6",
    "smoke": "#8a8597",
    "smoke_light": "#b9b4c4",
    "code": "#c9d0de",
    "added": "#6fd48a",
}

PALETTE_NOTES = {
    "outline": "outline",
    "metal_light": "lit side of the armour, the brow",
    "metal": "main armour colour, gunmetal",
    "metal_shade": "shaded side of the armour, grille",
    "metal_deep": "deepest shade, panel seams, rivets, the dark heart",
    "joint": "neck, shoulders, knees, ear hinges, the keyboard case",
    "joint_light": "lit edge of the joints",
    "visor": "the dark visor",
    "visor_gloss": "reflection on the visor",
    "led": "LED eyes, the prompt and the cursor in the terminal, glowing keys",
    "led_core": "bright core of the LEDs",
    "led_dim": "dim LEDs: lids",
    "orange": "left ear, the orange mast",
    "orange_light": "lit edge of the orange ear",
    "orange_dark": "shaded edge of the orange ear",
    "black": "right ear, the black blade",
    "black_light": "lit edge of the black ear, the frame of the terminal",
    "black_dark": "shaded edge of the black ear",
    "tape": "yellow tape on the forehead",
    "tape_dark": "shaded tape",
    "heart": "the heart, removed lines in the terminal",
    "heart_core": "bright core of the heart",
    "heart_light": "the heart at the top of a beat",
    "heart_dim": "the heart between beats",
    "white": "question mark, sparkle centre",
    "glow": "sparkles, the fault spark",
    "amber": "sparkle rays",
    "tear": "the tear when something failed",
    "smoke": "smoke when something failed",
    "smoke_light": "lit side of the smoke",
    "code": "lines of text in the terminal",
    "added": "added lines in the terminal, the check mark",
}

CHARS = {
    "o": "outline",
    "W": "white",
    "Y": "glow",
    "A": "amber",
    "L": "led",
    "C": "led_core",
    "d": "led_dim",
}

METAL = {"metal_light", "metal", "metal_shade", "metal_deep"}


def rgba(name: str, alpha: int = 255) -> tuple[int, int, int, int]:
    h = PALETTE[name].lstrip("#")
    return (int(h[0:2], 16), int(h[2:4], 16), int(h[4:6], 16), alpha)


def rnd(v: float) -> int:
    """Round half away from zero (Python's round() rounds half to even)."""
    return int(math.floor(v + 0.5)) if v >= 0 else -int(math.floor(-v + 0.5))


# ---------------------------------------------------------------- canvas


class Canvas:
    def __init__(self, w: int = GW, h: int = GH):
        self.w, self.h = w, h
        self.px: list[list[str | None]] = [[None] * w for _ in range(h)]
        self.clipped = 0  # pixels that fell outside the grid

    def set(self, x: int, y: int, colour: str | None) -> None:
        if 0 <= x < self.w and 0 <= y < self.h:
            self.px[y][x] = colour
        elif colour:
            self.clipped += 1

    def get(self, x: int, y: int) -> str | None:
        if 0 <= x < self.w and 0 <= y < self.h:
            return self.px[y][x]
        return None

    def image(self, scale: int = 1) -> Image.Image:
        img = Image.new("RGBA", (self.w, self.h), (0, 0, 0, 0))
        put = img.putpixel
        for y, row in enumerate(self.px):
            for x, c in enumerate(row):
                if c:
                    put((x, y), rgba(c))
        if scale != 1:
            img = img.resize((self.w * scale, self.h * scale), Image.NEAREST)
        return img


N4 = ((1, 0), (-1, 0), (0, 1), (0, -1))

Pixels = dict  # {(x, y): colour name}


def ring_of(fills) -> set:
    ring = set()
    for (x, y) in fills:
        for dx, dy in N4:
            q = (x + dx, y + dy)
            if q not in fills:
                ring.add(q)
    return ring


def paint(cv: Canvas, fills: Pixels, outline: str | None = "outline", soft: bool = False) -> None:
    """Draw a 1 px outline just outside the shape, then the shape itself.

    soft: where the outline falls on armour that is already drawn, it is a
    darker armour line instead of the outline, for parts in front of the body.
    """
    if outline:
        for q in ring_of(fills):
            col = outline
            if soft and cv.get(*q) in METAL:
                col = "metal_deep"
            cv.set(q[0], q[1], col)
    for (x, y), col in fills.items():
        cv.set(x, y, col)


def stamp(cv: Canvas, fills: Pixels) -> None:
    for (x, y), col in fills.items():
        cv.set(x, y, col)


def sprite(rows: list[str], anchor: tuple[int, int] = (0, 0)) -> Pixels:
    """ASCII art to pixels. Unknown characters ('.', ' ') are empty."""
    out = {}
    for y, row in enumerate(rows):
        for x, ch in enumerate(row):
            if ch in CHARS:
                out[(x - anchor[0], y - anchor[1])] = CHARS[ch]
    return out


def place(spr: Pixels, x: int, y: int) -> Pixels:
    return {(x + dx, y + dy): c for (dx, dy), c in spr.items()}


# ---------------------------------------------------------------- shapes and light
# Continuous coordinates: pixel (i, j) covers [i, i+1) x [j, j+1), its centre is
# (i + 0.5, j + 0.5). The robot is symmetric around x = AXIS when it faces you,
# except for its ears and the tape.

AXIS = 24.0
GROUND = 49  # last fill row of the feet when standing (the outline is below it)
LIGHT = (-0.52, -0.62, 0.59)  # from the upper left, towards the viewer
_LN = math.sqrt(sum(c * c for c in LIGHT))
LIGHT = tuple(c / _LN for c in LIGHT)


def light_at(u: float, v: float) -> float:
    nz = math.sqrt(max(0.0, 1 - u * u - v * v))
    return u * LIGHT[0] + v * LIGHT[1] + nz * LIGHT[2]


def tone(i: float, lit: float = 0.86, base: float = 0.22, shade: float = -0.2) -> str:
    if i > lit:
        return "metal_light"
    if i > base:
        return "metal"
    if i > shade:
        return "metal_shade"
    return "metal_deep"


def blob(cx: float, cy: float, rx: float, ry: float, p_top: float = 2.0, p_bottom: float = 2.0) -> dict:
    """Cells of a rounded blob (a superellipse), with their normalised position (u, v).

    p_top and p_bottom shape the upper and the lower half (2 is an ellipse, more
    is squarer).
    """
    out = {}
    for j in range(int(cy - ry) - 2, int(cy + ry) + 3):
        v = (j + 0.5 - cy) / ry
        if abs(v) > 1:
            continue
        p = p_top if v < 0 else p_bottom
        half = (1 - abs(v) ** p) ** (1 / p)
        for i in range(int(cx - rx * 1.3) - 2, int(cx + rx * 1.3) + 3):
            u = (i + 0.5 - cx) / rx
            if abs(u) <= half:
                out[(i, j)] = (u / max(half, 1e-6) * math.sqrt(max(0.0, 1 - v * v)), v)
    return out


def shade_blob(cells: dict, **kw) -> Pixels:
    return {q: tone(light_at(u * 0.98, v * 0.98), **kw) for q, (u, v) in cells.items()}


def polygon(pts: list[tuple[float, float]]) -> set:
    """Cells whose centre is inside a polygon."""
    xs = [p[0] for p in pts]
    ys = [p[1] for p in pts]
    out = set()
    for j in range(int(min(ys)) - 1, int(max(ys)) + 2):
        for i in range(int(min(xs)) - 1, int(max(xs)) + 2):
            x, y = i + 0.5, j + 0.5
            inside = False
            n = len(pts)
            for k in range(n):
                x1, y1 = pts[k]
                x2, y2 = pts[(k + 1) % n]
                if (y1 > y) != (y2 > y):
                    xc = x1 + (y - y1) * (x2 - x1) / (y2 - y1)
                    if xc > x:
                        inside = not inside
            if inside:
                out.add((i, j))
    return out


def disc(cx: float, cy: float, r: float) -> set:
    return {(i, j) for j in range(int(cy - r) - 1, int(cy + r) + 2)
            for i in range(int(cx - r) - 1, int(cx + r) + 2)
            if (i + 0.5 - cx) ** 2 + (j + 0.5 - cy) ** 2 <= r * r}


def capsule(pts: list[tuple[float, float]], r: float) -> set:
    """Cells whose centre is within r of a polyline: a limb."""
    xs = [p[0] for p in pts]
    ys = [p[1] for p in pts]
    out = set()
    for j in range(int(min(ys) - r) - 1, int(max(ys) + r) + 2):
        for i in range(int(min(xs) - r) - 1, int(max(xs) + r) + 2):
            x, y = i + 0.5, j + 0.5
            for (x1, y1), (x2, y2) in zip(pts, pts[1:]):
                dx, dy = x2 - x1, y2 - y1
                t = max(0.0, min(1.0, ((x - x1) * dx + (y - y1) * dy) / max(dx * dx + dy * dy, 1e-9)))
                if math.hypot(x - x1 - t * dx, y - y1 - t * dy) <= r:
                    out.add((i, j))
                    break
    return out


# ---------------------------------------------------------------- ears
# An antenna ear is a blade that is a little wider at the tip, hinged on the
# helmet. The left one is orange and taller, like a mast; the right one is
# black. Angles are in degrees from straight up, positive is outwards; from 90
# on the ear hangs beside the head instead.

EAR_COLOURS = {-1: ("orange_light", "orange", "orange_dark"), 1: ("black_light", "black", "black_dark")}
EAR_LENGTH = {-1: 14.0, 1: 12.0}
HANG_LENGTH = 10.0


def draw_ear(cv: Canvas, side: int, angle: float, ox: int, oy: int, inset: int = 0) -> None:
    light, base, dark = EAR_COLOURS[side]
    up = angle < 90
    length = EAR_LENGTH[side] if up else HANG_LENGTH
    bx, by = (AXIS + side * 8.5, 15.5) if up else (AXIS + side * 13.6, 18.0)
    bx += ox - side * inset
    by += oy
    a = math.radians(angle)
    dx, dy = side * math.sin(a), -math.cos(a)
    nx, ny = -dy, dx
    w0, w1 = 1.3, 2.2
    tip = (bx + dx * length, by + dy * length)
    pts = [(bx + nx * w0, by + ny * w0), (tip[0] + nx * w1, tip[1] + ny * w1),
           (tip[0] - nx * w1, tip[1] - ny * w1), (bx - nx * w0, by - ny * w0)]
    fills = {}
    for (x, y) in polygon(pts):
        across = (x + 0.5 - bx) * nx + (y + 0.5 - by) * ny
        fills[(x, y)] = light if across * side < -0.6 else (base if across * side < 0.9 else dark)
    paint(cv, fills)
    if up:  # the hinge on the head
        hx = math.floor(bx)
        paint(cv, {(hx + k, 15 + oy): "joint" for k in (-1, 0)} | {(hx + k, 16 + oy): "joint_light" for k in (-1, 0)})


def ear_tip(side: int, angle: float, ox: int = 0, oy: int = 0) -> tuple[float, float]:
    up = angle < 90
    length = EAR_LENGTH[side] if up else HANG_LENGTH
    bx, by = (AXIS + side * 8.5, 15.5) if up else (AXIS + side * 13.6, 18.0)
    a = math.radians(angle)
    return (bx + ox + side * math.sin(a) * length, by + oy - math.cos(a) * length)


# ---------------------------------------------------------------- head

HEAD_CY = 24.5
HEAD_RX, HEAD_RY = 14.2, 10.6


def draw_head(cv: Canvas, ox: int, oy: int, turn: int) -> set:
    """The helmet. turn (-1, 0, 1) slides the face plate towards a side."""
    cells = blob(AXIS + ox, HEAD_CY + oy, HEAD_RX, HEAD_RY, p_top=3.6, p_bottom=4.4)
    fills = shade_blob(cells)
    f = 2 * turn  # face features follow the turn
    # the brow: a lit ridge over the visor
    for x in range(13 + ox, 35 + ox):
        if (x, 19 + oy) in fills:
            fills[(x, 19 + oy)] = "metal_light"
    # panel seams and rivets
    def inside(q) -> bool:
        # when the head turns, a seam that would land on the edge goes round the back
        return q in fills and (not turn or ((q[0] + 1, q[1]) in fills and (q[0] - 1, q[1]) in fills))

    for y in range(26, 33):
        for x in (12, 35):
            q = (x + ox + f, y + oy)
            if inside(q):
                fills[q] = "metal_deep"
    for x, y in ((11, 30), (36, 30), (15, 17), (32, 17)):
        q = (x + ox + (f if y > 20 else turn), y + oy)
        if inside(q):
            fills[q] = "metal_deep"
    # a strip of yellow tape on the forehead, slightly tilted
    for i in range(8):
        x, y = 26 + i + ox + f, 15 + (0 if i < 4 else 1) + oy
        for yy in (y, y + 1):
            if (x, yy) in fills:
                fills[(x, yy)] = "tape" if yy == y else "tape_dark"
    for x in (28, 30):
        if (x + ox + f, 15 + oy) in fills:
            fills[(x + ox + f, 15 + oy)] = "tape_dark"
    paint(cv, fills)
    # a grille under the visor
    for x in range(20, 28):
        if x % 2 == 0:
            cv.set(x + ox + f, 31 + oy, "metal_deep")
            cv.set(x + ox + f, 32 + oy, "metal_shade")
    return set(cells)


# ---------------------------------------------------------------- visor and eyes
# The visor is a dark plate; the eyes are square LEDs on it. EYE_L and EYE_R
# are the left columns of the two eyes, 4 wide, when the robot faces you.

VISOR = (14, 33, 20, 28)  # x0, x1, y0, y1
EYE_L, EYE_R = 18, 26


def draw_visor(cv: Canvas, p: dict, ox: int, oy: int) -> None:
    t = p["turn"]
    x0, x1, y0, y1 = VISOR
    x0, x1 = x0 + ox + 2 * t, x1 + ox + 2 * t
    if t > 0:
        x1 -= 1  # the far side of the visor turns away
    elif t < 0:
        x0 += 1
    y0, y1 = y0 + oy, y1 + oy
    plate = set()
    for y in range(y0, y1 + 1):
        for x in range(x0, x1 + 1):
            if (x in (x0, x1)) and (y in (y0, y1)):
                continue
            plate.add((x, y))
            cv.set(x, y, "visor_gloss" if y == y0 and x0 + 2 <= x <= x0 + 7 else "visor")
    ex = ox + p["eye_dx"] + 3 * t
    ey = oy + p["eye_dy"]
    L, R = EYE_L + ex, EYE_R + ex
    far = {1: R, -1: L}.get(t)  # the eye on the far side looks narrower

    def led(pts) -> None:
        for (x, y, c) in pts:
            if (x, y) in plate:
                cv.set(x, y, c)

    def square(x: int, y: int, w: int, h: int) -> None:
        if x == far:
            w -= 1
            if t < 0:
                x += 1
        led([(x + i, y + j, "led") for i in range(w) for j in range(h)])
        led([(x, y, "led_core"), (x + 1, y, "led_core"), (x, y + 1, "led_core")])

    kind = p["eyes"]
    if kind == "open":
        for x in (L, R):
            square(x, 22 + ey, 4, 4)
    elif kind == "wide":
        square(L, 22 + ey, 4, 4)
        square(R - 1, 21 + ey, 5, 5)
    elif kind == "half":
        for x in (L, R):
            led([(x + i, 24 + ey + j, "led") for i in range(4) for j in range(2)])
            led([(x, 24 + ey, "led_core")])
    elif kind == "blink":
        for x in (L, R):
            led([(x + i, 25 + ey, "led_dim" if i in (0, 3) else "led") for i in range(4)])
    elif kind == "focus":
        core = p["core"]
        for x in (L, R):
            led([(x + i, 24 + ey, "led") for i in range(4)] + [(x + i, 25 + ey, "led") for i in range(4)])
            led([(x + i, 23 + ey, "led_dim") for i in range(4)])
            led([(x + core, 24 + ey, "led_core")])
    elif kind == "read":
        for x in (L, R):
            led([(x + i, 23 + ey + j, "led") for i in range(4) for j in range(3)])
            led([(x + i, 22 + ey, "led_dim") for i in range(4)])
            led([(x, 23 + ey, "led_core"), (x + 1, 23 + ey, "led_core")])
    elif kind == "shock":
        for x in (L, R):
            led([(x + 1 + i, 23 + ey + j, "led") for i in range(2) for j in range(2)])
            led([(x + 1, 23 + ey, "led_core")])
    elif kind == "sad":
        for x, s in ((L, -1), (R, 1)):
            brow = [(0, 23), (1, 23), (2, 22), (3, 22)]
            led([(x + (i if s < 0 else 3 - i), y + ey, "led_dim") for i, y in brow])
            led([(x + i, 25 + ey + j, "led") for i in range(4) for j in range(2)])
        for y in p["tear"]:
            led([(R + 3, y + ey, "tear")])
    elif kind == "happy":
        for x in (L, R):
            led([(x, 25 + ey, "led"), (x + 1, 24 + ey, "led_core"), (x + 2, 24 + ey, "led_core"), (x + 3, 25 + ey, "led"),
                 (x, 26 + ey, "led_dim"), (x + 3, 26 + ey, "led_dim")])


# ---------------------------------------------------------------- body
# Arms hang at the sides of the torso. A resting arm is a 2 px column under a
# joint; walking arms swing a pixel forward or back; raised arms are limbs
# that bend at the elbow, given as points from the shoulder for the right arm
# (the left one mirrors them).

RAISED = {
    # (elbow, hand), from the shoulder joint of the right arm
    "out": ((3.5, -1.0), (7.5, -4.0)),
    "high": ((4.5, -2.5), (9.5, -8.0)),
    "tilt": ((4.5, -2.5), (11.0, -5.0)),
    "yay": ((3.0, -1.5), (8.0, -5.5)),
}


def arm_column(side: int) -> int:
    """The left column of the 2 px resting arm."""
    return int(AXIS + side * 6.6) - (1 if side < 0 else 0)


def rest_arm(side: int, ox: int, oy: int, swing: int = 0) -> Pixels:
    """The resting arm; swing moves the forearm and the hand a pixel sideways."""
    sx = arm_column(side) + ox
    arm = {(sx + (0 if side < 0 else 1), y + oy): "joint" for y in (37, 38)}
    for y in range(39, 44):
        d = swing if y >= 41 else 0
        arm.update({(sx + k + d, y + oy): ("metal" if k == 0 else "metal_shade") for k in (0, 1)})
    hy = 44 - (1 if swing else 0)
    arm.update({(sx + swing, hy + oy): "metal_shade", (sx + 1 + swing, hy + oy): "metal_deep"})
    if swing:
        arm = {q: c for q, c in arm.items() if q[1] <= hy + oy}
    return arm


def raised_arm(side: int, kind: str, ox: int, oy: int) -> tuple[Pixels, Pixels]:
    """A raised arm: the limb, and the hand drawn on top of it."""
    sx = arm_column(side) + ox + (0 if side < 0 else 1)
    shoulder = (sx + 0.5, 37.5 + oy)
    (ex, ey), (hx, hy) = RAISED[kind]
    elbow = (shoulder[0] + side * ex, shoulder[1] + ey)
    hand = (shoulder[0] + side * hx, shoulder[1] + hy)
    cells = capsule([shoulder, elbow, hand], 1.15)
    limb = {}
    for (x, y) in cells:
        lit = (x - 1, y) not in cells or (x, y - 1) not in cells
        limb[(x, y)] = "metal" if lit else "metal_shade"
    joint = {(math.floor(shoulder[0]), math.floor(shoulder[1]) + k): "joint" for k in (0, 1)}
    limb.update(joint)
    palm = disc(hand[0], hand[1], 1.8)
    hand_px = {}
    for (x, y) in palm:
        hand_px[(x, y)] = "metal_light" if (x + 0.5 < hand[0] and y + 0.5 < hand[1] + 0.5) else "metal"
    return limb, hand_px


LEG_X = (20, 26)  # left column of each 2 px leg


def leg_pixels(lx: int, top: int, foot: int, far: bool) -> Pixels:
    """One leg: a joint from the torso down to the foot, and a 4 px foot.

    top is the first joint row, foot the first foot row.
    """
    leg = {(lx + k, y): "joint" for k in (0, 1) for y in range(top, foot)}
    leg.update({(lx - 1 + k, foot): ("metal_light" if k < 2 else "metal_shade") for k in range(4)})
    leg.update({(lx - 1 + k, foot + 1): ("metal" if k < 2 else "metal_deep") for k in range(4)})
    if far:
        darker = {"metal_light": "metal", "metal": "metal_shade", "metal_shade": "metal_deep", "metal_deep": "metal_deep"}
        leg = {q: darker.get(c, c) for q, c in leg.items()}
    return leg


def draw_body(cv: Canvas, p: dict, ox: int, oy: int, feet_oy: int) -> None:
    """Neck, torso, arms and legs. oy moves the torso and the arms, feet_oy the feet."""
    t = p["turn"]
    paint(cv, {(x + ox, y + oy): "joint" for x in (22, 23, 24, 25) for y in (35, 36)})
    torso = blob(AXIS + ox, 40.5 + oy, 6.8, 5.2, p_top=3.0, p_bottom=3.0)
    arms = dict(zip((-1, 1), p["arms"]))
    front, back = [], []
    for side in (-1, 1):
        kind = arms[side]
        if kind == "none":
            continue  # drawn later, typing on the keyboard
        if kind in RAISED:
            front.append((side, kind))
        elif t and side == t:
            back.append((side, kind))  # the far arm, half hidden behind the torso
        else:
            front.append((side, kind))

    def arm_fills(side: int, kind: str):
        if kind in RAISED:
            return raised_arm(side, kind, ox, oy)
        swing = {"rest": 0, "fwd": 1, "back": -1}[kind] * (t or 1)
        inset = -side if (t and side == -t) else 0  # the near arm comes in front of the torso
        return rest_arm(side, ox + inset, oy, swing), {}

    for side, kind in back:
        limb, hand = arm_fills(side, kind)
        paint(cv, limb)
    paint(cv, shade_blob(torso))
    for side, kind in front:
        limb, hand = arm_fills(side, kind)
        paint(cv, limb, soft=True)
        if hand:
            paint(cv, hand)
    # legs: the far one first when the robot turns
    order = [(-1, 0), (1, 1)]
    if t:
        order.sort(key=lambda s: 0 if s[0] == t else 1)
    for side, k in order:
        dx, lift = p["feet"][k]
        lx = LEG_X[k] + ox + dx
        foot = GROUND - 1 + feet_oy - lift
        top = min(46 + oy, foot)
        paint(cv, leg_pixels(lx, top, foot, far=bool(t) and side == t))


HEART = [".HH.HH.", "HCHHHHH", "HHHHHHH", ".HHHHH.", "..HHH..", "...H..."]
HEART_LIGHT = {(1, 1), (2, 1), (1, 2), (4, 1)}  # extra bright pixels at the top of a beat


def draw_heart(cv: Canvas, level: str, ox: int, oy: int) -> None:
    """The heart on the chest: on, bright, dim or off (dark)."""
    for j, row in enumerate(HEART):
        for i, ch in enumerate(row):
            if ch == ".":
                continue
            if level == "off":
                col = "metal_deep"
            elif level == "dim":
                col = "heart" if ch == "C" else "heart_dim"
            elif level == "bright":
                col = "heart_core" if ch == "C" else ("heart_light" if (i, j) in HEART_LIGHT else "heart")
            else:
                col = "heart_core" if ch == "C" else "heart"
            cv.set(21 + i + ox, 38 + j + oy, col)


# ---------------------------------------------------------------- keyboard and terminal
# At work Chap types on a small keyboard in front of it, its hands going down on
# the keys in turn, and a little terminal window floats beside its head. The
# keyboard stands in front of the legs and is symmetric around AXIS.

KEYBOARD_X = 13  # first fill column; the keyboard is 22 wide
KEYBOARD_Y = 45  # first fill row; the outline is above it
KEYBOARD = [
    # T lit top edge, k a key, s the space bar, b the case, f the front edge
    "TTTTTTTTTTTTTTTTTTTTTT",
    "bkkbkkbkkbkkbkkbkkbkkb",
    "bbkkbkkbkkbbkkbkkbkkbb",
    "bkkbkksssssssssskkbkkb",
    "ffffffffffffffffffffff",
]
KEY_COLOURS = {"T": "joint_light", "k": "metal", "s": "metal_shade", "b": "joint", "f": "metal_deep"}

# The left typing arm, from column 13 and row 37: J the shoulder joint, a the
# arm, H the hand. A hand that is down rests on the keys, one that is up is three
# rows higher. The right arm mirrors the left one.
TYPING_ARM = {
    True: ["...J", "...J", "...aa", "...aa", "...aa", "...aa", "...aa", "...HHH", "...HHHH", "....HH"],
    False: ["...J", "...J", "...aa", "...aa", "...HHH", "...HHHH", "....HH"],
}
GLOW_X = 15  # first column of the keys that glow under the left hand


def draw_keyboard(cv: Canvas, ox: int, oy: int) -> None:
    paint(cv, {(KEYBOARD_X + i + ox, KEYBOARD_Y + j + oy): KEY_COLOURS[ch]
               for j, row in enumerate(KEYBOARD) for i, ch in enumerate(row)})


def light_keys(cv: Canvas, side: int, ox: int, oy: int) -> None:
    """The keys under a hand that is down glow, brightest right under it."""
    for i in range(6):
        x = GLOW_X + i if side < 0 else 47 - (GLOW_X + i)
        for j in (2, 3):
            if KEYBOARD[j][x - KEYBOARD_X] in "ks":
                cv.set(x + ox, KEYBOARD_Y + j + oy, "led_core" if 1 <= i <= 4 and j == 3 else "led")


def typing_arm(side: int, down: bool, ox: int, oy: int) -> tuple[Pixels, Pixels]:
    """An arm on the keyboard: the limb, and the hand drawn on top of it."""
    cells = {}
    for j, row in enumerate(TYPING_ARM[down]):
        for i, ch in enumerate(row):
            if ch != ".":
                x = 13 + i if side < 0 else 47 - (13 + i)
                cells[(x + ox, 37 + j + oy)] = ch
    limb, hand = {}, {}
    for (x, y), ch in cells.items():
        if ch == "J":
            limb[(x, y)] = "joint"
        elif ch == "a":
            limb[(x, y)] = "metal" if cells.get((x - 1, y)) != "a" else "metal_shade"
        else:
            below = cells.get((x, y + 1)) == "H"
            left = cells.get((x - 1, y)) == "H"
            hand[(x, y)] = "metal_light" if below and left else "metal"
    return limb, hand


TERM_X, TERM_Y = 36, 1  # top left of the terminal window, its outline included
TERM_W, TERM_H = 12, 11
TERM_INK = {"p": "led", "t": "code", "g": "added", "r": "heart", "c": "led", ">": "led"}
CHECK = [
    # the screen when a review is done, from the top left of the screen
    "........",
    "......g.",
    ".....gg.",
    ".g..gg..",
    ".gggg...",
    "..gg....",
]


def draw_terminal(cv: Canvas, lines: list[str], x: int = TERM_X, y: int = TERM_Y) -> None:
    """A little window: a graphite frame with a title bar, a dark screen, lines of text.

    lines: one string per screen row, from the second row and the second column
    of the screen; p is the blue prompt, t text, g an added line, r a removed
    line, c the cursor, > a mark in the left margin (one column further left).
    The word "check" instead of lines draws a check mark.
    """
    w, h = TERM_W, TERM_H
    fills = {}
    for j in range(1, h - 1):
        for i in range(1, w - 1):
            edge = i in (1, w - 2) or j in (1, h - 2)
            fills[(x + i, y + j)] = "black_light" if edge else "visor"
    for k, c in ((2, "heart"), (4, "tape"), (6, "led")):
        fills[(x + k, y + 1)] = c
    if lines == "check":
        for j, row in enumerate(CHECK):
            for i, ch in enumerate(row):
                if ch in TERM_INK:
                    fills[(x + 2 + i, y + 2 + j)] = TERM_INK[ch]
    else:
        for j, row in enumerate(lines):
            if row.startswith(">"):
                fills[(x + 2, y + 3 + j)] = TERM_INK[">"]
                row = row[1:]
            for i, ch in enumerate(row):
                if ch in TERM_INK:
                    fills[(x + 3 + i, y + 3 + j)] = TERM_INK[ch]
    paint(cv, fills)


# ---------------------------------------------------------------- effects

QUESTION =["..ooooo..", ".oWWWWWo.", "oWWoooWWo", "oWWo.oWWo", ".oo.oWWo.", "...oWWo..", "...oWWo..",
            "...oooo..", "...oWWo..", "...oWWo..", "...oooo.."]

ZAP = ["..YY", ".YY.", "YYYY", ".YY.", "YY.."]


def fx_question(cv: Canvas, x: int, y: int) -> None:
    stamp(cv, place(sprite(QUESTION), x, y))


def fx_sparkle(cv: Canvas, x: int, y: int, r: int = 3) -> None:
    """A four-pointed sparkle; r 3 has diagonal glints, r 2 is the small one."""
    for d in range(-r, r + 1):
        cv.set(x + d, y, "amber" if abs(d) == r else "glow")
        cv.set(x, y + d, "amber" if abs(d) == r else "glow")
    if r >= 3:
        for dx, dy in [(-1, -1), (1, -1), (-1, 1), (1, 1)]:
            cv.set(x + dx, y + dy, "glow")
    cv.set(x, y, "white")


def fx_smoke(cv: Canvas, puffs) -> None:
    for (cx, cy, r) in puffs:
        for q in disc(cx, cy, r):
            cv.set(*q, "smoke_light" if q[1] < cy else "smoke")


# The smoke rises from the right of the helmet: (y: x, radius) along its path.
SMOKE_PATH = {
    14: (38.0, 1.6), 13: (38.5, 1.8), 12: (39.0, 2.0), 11: (40.0, 2.2), 10: (41.0, 2.4), 9: (41.5, 2.5),
    8: (42.0, 2.6), 7: (41.5, 2.4), 6: (40.5, 2.1), 5: (39.5, 1.8), 4: (39.0, 1.6), 3: (38.5, 1.6),
    2: (38.0, 1.6),
}


def smoke_puffs(phase: int, keep: int = 4) -> list[tuple[float, float, float]]:
    """The puffs after phase rows of rising, 4 rows apart, the newest first.
    keep limits the stream to its newest puffs, for the start of the smoke."""
    out = []
    for k in range(4):
        y = 16 - 4 * k - phase
        if y in SMOKE_PATH:
            x, r = SMOKE_PATH[y]
            out.append((x, float(y), r))
    return out[:keep]


def fx_zap(cv: Canvas, x: int, y: int) -> None:
    paint(cv, place(sprite(ZAP), x, y))


FX = {
    "question": fx_question,
    "sparkle": fx_sparkle,
    "smoke": fx_smoke,
    "zap": fx_zap,
}


# ---------------------------------------------------------------- one frame

DEFAULT_POSE = dict(
    x=0,  # whole robot, columns (+ right)
    y=0,  # whole robot, rows (- up), for the jump
    bob=0,  # head and body sink this many rows, the feet stay
    head_dx=0,  # head and ears, columns
    turn=0,  # 1 turns towards the right, -1 towards the left, for walking and looking
    ears=(4, 22),  # angles of the left (orange) and the right (black) ear, see draw_ear
    ear_lean=0,  # degrees both ears lean towards the right of the screen (- left)
    eyes="open",  # open, wide, half, blink, focus, read, shock, sad, happy
    eye_dx=0,
    eye_dy=0,
    core=0,  # column of the bright core in focused eyes
    tear=(),  # rows of the tear under the right eye, when sad
    heart="on",  # on, bright, dim, off
    arms=("rest", "rest"),  # rest, fwd, back, or a raised arm from RAISED
    feet=((0, 0), (0, 0)),  # (dx, lift) of the left and the right foot
    feet_dy=0,  # extra rows for both feet (+ down), legs hanging in a jump
    typing=None,  # (left hand down, right hand down) on the keyboard, or None
    term=None,  # lines of the terminal window beside the head, or None
    fx=(),  # (name, args...) drawn in front
)


def pose(**kw) -> dict:
    p = dict(DEFAULT_POSE)
    for k in kw:
        if k not in p:
            raise KeyError(k)
    p.update(kw)
    return p


def render(p: dict) -> Canvas:
    cv = Canvas()
    ox, oy = p["x"], p["y"] + p["bob"]
    hx = ox + p["head_dx"]
    t = p["turn"]
    for side, angle in zip((-1, 1), p["ears"]):
        draw_ear(cv, side, angle + side * p["ear_lean"], hx, oy, inset=1 if t else 0)
    draw_head(cv, hx, oy, t)
    draw_visor(cv, p, hx, oy)
    draw_body(cv, p, ox, oy, p["y"] + p["feet_dy"])
    draw_heart(cv, p["heart"], ox + t, oy)
    if p["typing"] is not None:
        down = dict(zip((-1, 1), p["typing"]))
        draw_keyboard(cv, ox, p["y"])
        for side in (-1, 1):
            limb, hand = typing_arm(side, down[side], ox, oy)
            paint(cv, limb, soft=True)
            paint(cv, hand)
        for side in (-1, 1):
            if down[side]:
                light_keys(cv, side, ox, p["y"])
    if p["term"] is not None:
        draw_terminal(cv, p["term"])
    for name, *args in p["fx"]:
        FX[name](cv, *args)
    return cv


# ---------------------------------------------------------------- animation rows
# The key poses (idle frame 0, waiting frame 2, failed frame 3 and review
# frame 5) are the approved concept, pixel for pixel; the other frames move
# around them. Running frame 3 shows Chap typing under its terminal, with a
# command half typed. tools/make_lineup.py shows those five cells.

KEY_FRAMES = {"idle": 0, "waiting": 2, "running": 3, "failed": 3, "review": 5}


def mirror_pose(p: dict) -> dict:
    """Mirror the motion of a pose. The ears keep their sides: the orange one
    stays on the left of the screen, as it would when the robot turns around."""
    q = dict(p)
    for k in ("x", "head_dx", "eye_dx", "turn", "ear_lean"):
        q[k] = -p[k]
    q["arms"] = (p["arms"][1], p["arms"][0])
    (ldx, llift), (rdx, rlift) = p["feet"]
    q["feet"] = ((-rdx, rlift), (-ldx, llift))
    return q


def row_idle() -> list[dict]:
    # a calm breath, the heart beats, an ear twitches, a blink
    return [
        pose(),
        pose(bob=1, heart="bright"),
        pose(bob=1, ears=(4, 30)),
        pose(ears=(4, 25), heart="dim"),
        pose(eyes="blink", heart="dim"),
        pose(ears=(2, 22)),
    ]


def row_run_right() -> list[dict]:
    """A brisk walk to the right, turned three quarters, the ears trailing."""
    bob = [1, 0, 0, 1, 1, 0, 0, 1]
    l_dx = [-1, 0, 1, 1, 1, 0, 0, -1]
    l_lift = [0, 1, 2, 1, 0, 0, 0, 0]
    r_dx = l_dx[4:] + l_dx[:4]
    r_lift = l_lift[4:] + l_lift[:4]
    lean = [-9, -6, -4, -7, -9, -6, -4, -7]
    # each arm swings against the leg on its own side: forward while that foot is back
    arm_l = ["fwd", "fwd", "rest", "back", "back", "back", "rest", "fwd"]
    arm_r = ["back", "back", "rest", "fwd", "fwd", "fwd", "rest", "back"]
    return [
        pose(turn=1, bob=bob[i], ears=(4, 22), ear_lean=lean[i], eyes="blink" if i == 6 else "open",
             feet=((l_dx[i], l_lift[i]), (r_dx[i], r_lift[i])), arms=(arm_l[i], arm_r[i]),
             heart="bright" if i in (1, 5) else "on")
        for i in range(8)
    ]


def row_run_left() -> list[dict]:
    return [mirror_pose(p) for p in row_run_right()]


def row_waving() -> list[dict]:
    return [
        pose(arms=("rest", "out"), ears=(4, 24)),
        pose(arms=("rest", "high"), eyes="happy", ears=(0, 14), heart="bright"),
        pose(arms=("rest", "tilt"), eyes="happy", ears=(2, 20), heart="bright"),
        pose(arms=("rest", "high"), eyes="happy", ears=(0, 16)),
    ]


def row_jumping() -> list[dict]:
    up = ("yay", "yay")
    return [
        pose(bob=2, eyes="happy", ears=(30, 42)),
        pose(y=-4, feet_dy=1, eyes="wide", ears=(72, 68), arms=("out", "out"), heart="bright"),
        pose(y=-6, feet_dy=1, eyes="happy", ears=(60, 56), arms=up, heart="bright"),
        pose(y=-2, eyes="open", ears=(44, 34), arms=("out", "out")),
        pose(bob=1, eyes="happy", ears=(14, 34)),
    ]


def row_failed() -> list[dict]:
    """A fault: a spark, the ears drop, the heart goes dark, smoke rises."""
    sad = dict(eyes="sad", heart="off")
    return [
        pose(x=-1, eyes="shock", ears=(0, 2), heart="dim", fx=(("zap", 38, 2),)),
        pose(x=1, eyes="shock", ears=(55, 62), heart="on"),
        pose(**sad, ears=(150, 155), tear=(27,), fx=(("smoke", smoke_puffs(3, 3)),)),
        pose(**sad, ears=(165, 165), tear=(27, 28), fx=(("smoke", smoke_puffs(0)),)),
        pose(**sad, ears=(172, 160), tear=(28,), fx=(("smoke", smoke_puffs(1)),)),
        pose(**sad, ears=(165, 165), fx=(("smoke", smoke_puffs(2)),)),
        pose(**sad, ears=(160, 172), fx=(("smoke", smoke_puffs(3)),)),
        pose(**sad, ears=(165, 165), tear=(27,), fx=(("smoke", smoke_puffs(0)),)),
    ]


def row_waiting() -> list[dict]:
    """Needs you: the black ear bends towards a bobbing question mark."""
    q = [2, 1, 0, 0, 1, 2]
    black = [80, 76, 72, 66, 70, 78]
    eyes = ["wide", "wide", "wide", "wide", "blink", "wide"]
    return [pose(eyes=eyes[i], ears=(4, black[i]), fx=(("question", 39, q[i]),)) for i in range(6)]


# What the terminal shows while Chap works: it types a command after the blue
# prompt, presses return, a line of output appears and everything scrolls up a
# line. Each loop adds a command and an output line, so it loops without a jump.
COMMAND = "p.ttt"
OUTPUT = "ttttt"


def row_running() -> list[dict]:
    """Working: Chap types, the keys glow under its hands, lines appear in the terminal."""
    hands = [(True, False), (False, True)] * 3  # the hands go down in turn
    screens = [
        [COMMAND, "", OUTPUT, "", "p.c"],
        [COMMAND, "", OUTPUT, "", "p.tc"],
        [COMMAND, "", OUTPUT, "", "p.ttc"],
        [COMMAND, "", OUTPUT, "", "p.tttc"],
        [OUTPUT, "", COMMAND, "", OUTPUT],
        [OUTPUT, "", COMMAND, "", OUTPUT],
    ]
    heart = ["on", "bright", "on", "on", "bright", "on"]
    return [pose(eyes="focus", core=1, eye_dx=1, eye_dy=-1, ears=(2, -1), arms=("none", "none"),
                 typing=hands[i], term=screens[i], heart=heart[i])
            for i in range(6)]


# A short diff in the terminal: a line that stays, one removed, one added.
DIFF = ["tttt", "", "rrrrr", "", "gggg"]


def row_review() -> list[dict]:
    """Reading someone's changes line by line in the terminal, a check, then a happy done."""
    read = dict(eyes="read", eye_dx=1, eye_dy=-1, ears=(2, -1))

    def marked(k: int) -> list[str]:
        return [(">" + line) if j == 2 * k else line for j, line in enumerate(DIFF)]

    return [
        pose(**read, term=marked(0)),
        pose(**read, term=marked(1)),
        pose(**read, term=marked(2)),
        pose(eyes="open", eye_dx=1, eye_dy=-1, ears=(2, -1), heart="bright", term="check"),
        pose(eyes="open", ears=(2, 10), heart="bright", fx=(("sparkle", 42, 6, 2),)),
        pose(eyes="happy", ears=(0, 4), fx=(("sparkle", 42, 6),)),
    ]


def look_poses() -> list[dict]:
    """The eyes follow the direction most, the head and the ears a little."""
    frames = []
    for i in range(LOOK_STEPS):
        a = math.radians(i * 360 / LOOK_STEPS)
        sn, cs = math.sin(a), math.cos(a)
        turn = 1 if sn > 0.6 else (-1 if sn < -0.6 else 0)  # the head turns for the sides
        frames.append(
            pose(
                eye_dx=rnd(3.4 * sn) - 3 * turn,
                eye_dy=max(-1, rnd(-1.8 * cs)),
                head_dx=rnd(1.0 * sn),
                turn=turn,
                bob=1 if cs < -0.6 else 0,
                ear_lean=rnd(8 * sn),
            )
        )
    return frames


ROW_POSES = {
    "idle": row_idle,
    "running-right": row_run_right,
    "running-left": row_run_left,
    "waving": row_waving,
    "jumping": row_jumping,
    "failed": row_failed,
    "waiting": row_waiting,
    "running": row_running,
    "review": row_review,
}


# ---------------------------------------------------------------- atlas

LENIENT = False  # --lenient: report frames that leave the cell instead of stopping


def build_frames() -> tuple[dict[str, list[Canvas]], list[Canvas]]:
    rows = {name: [render(p) for p in ROW_POSES[name]()] for name, _, _ in ROWS}
    for name, count, durations in ROWS:
        assert len(rows[name]) == count == len(durations), name
    looks = [render(p) for p in look_poses()]
    assert len(looks) == LOOK_STEPS
    for name, frames in list(rows.items()) + [("look", looks)]:
        for i, cv in enumerate(frames):
            if cv.clipped and not LENIENT:
                raise SystemExit(f"{name} frame {i} does not fit in the cell ({cv.clipped} pixels outside)")
    return rows, looks


def build_atlas(rows: dict[str, list[Canvas]], looks: list[Canvas]) -> Image.Image:
    atlas = Image.new("RGBA", (COLUMNS * CELL_W, 11 * CELL_H), (0, 0, 0, 0))
    for r, (name, _, _) in enumerate(ROWS):
        for c, cv in enumerate(rows[name]):
            atlas.paste(cv.image(SCALE), (c * CELL_W, r * CELL_H))
    # Codex v2 keeps a neutral look frame in row 0, column 6 (its validator
    # expects it). Deskchap never reads that cell; it is idle frame 0.
    atlas.paste(rows["idle"][0].image(SCALE), (6 * CELL_W, 0))
    for i, cv in enumerate(looks):
        r, c = 9 + i // COLUMNS, i % COLUMNS
        atlas.paste(cv.image(SCALE), (c * CELL_W, r * CELL_H))
    return clean_alpha(atlas)


def clean_alpha(img: Image.Image) -> Image.Image:
    """Make every fully transparent pixel (0, 0, 0, 0)."""
    img = img.convert("RGBA")
    zero = Image.new("RGBA", img.size, (0, 0, 0, 0))
    mask = img.getchannel("A").point(lambda a: 255 if a else 0)
    return Image.composite(img, zero, mask)


DESCRIPTION = "A small gunmetal robot with blue eyes, an orange and a black antenna ear, and a heart that glows."

LICENSE_TEXT = f"""# {NAME} artwork: CC BY-NC-ND 4.0

{NAME} is the default pet of Deskchap, the desktop pet for Claude Code: a small
gunmetal robot with blue eyes, an orange and a black antenna ear, and a heart
that glows. It is an original character, drawn for Deskchap by Lukash Magalinski.

Copyright (c) Lukash Magalinski. The {NAME} artwork is licensed under
[CC BY-NC-ND 4.0](https://creativecommons.org/licenses/by-nc-nd/4.0/legalcode)
(Creative Commons Attribution-NonCommercial-NoDerivatives 4.0 International):

- You can use it and share it unchanged, if you give credit:
  "{NAME} by Lukash Magalinski, from Deskchap (https://github.com/lukamaga/deskchap)",
  with a link to the license.
- You cannot use it commercially.
- You cannot share changed versions of it.

This covers the {NAME} images that `tools/{Path(__file__).name}` makes:

- `pets/{PET_ID}/spritesheet.webp` (this folder)
- `docs/media/{PET_ID}-*.gif`, `docs/media/{PET_ID}-sheet.png` and `docs/media/{PET_ID}-hero.png`

It also covers the other pictures of {NAME} in the repository: the app icons in
`app/src-tauri/icons/`, `plugin/.claude-plugin/icon.png`, `docs/media/banner.svg`,
`docs/media/demo.gif` and {NAME}'s row in `docs/media/pets.png`.

It also covers the script `tools/{Path(__file__).name}` itself: it holds the {NAME}
artwork as code, so it is under CC BY-NC-ND 4.0 too, not under the MIT License of
the repository. The other scripts in `tools/` are code under the MIT License. The
pictures of {NAME} they make stay under CC BY-NC-ND 4.0, also when you run a script
yourself.
"""


def save_atlas(atlas: Image.Image, pet_dir: Path) -> Path:
    pet_dir.mkdir(parents=True, exist_ok=True)
    if not features.check("webp"):
        raise SystemExit("this Pillow has no WebP support")
    path = pet_dir / "spritesheet.webp"
    atlas.save(path, "WEBP", lossless=True, exact=True, quality=100, method=6)
    with Image.open(path) as back:
        if back.convert("RGBA").tobytes() != atlas.tobytes():
            raise SystemExit("WebP round trip changed pixels")
    manifest = {
        "id": PET_ID,
        "displayName": NAME,
        "description": DESCRIPTION,
        "spriteVersionNumber": 2,
        "spritesheetPath": path.name,
        "pixelArt": True,
    }
    (pet_dir / "pet.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    (pet_dir / "LICENSE.md").write_text(LICENSE_TEXT, encoding="utf-8")
    return path


# ---------------------------------------------------------------- previews

SHEET_BG = (246, 240, 234, 255)
SHEET_CELL = (236, 226, 216, 255)
SHEET_TEXT = (58, 62, 84, 255)
CAPTION = (138, 138, 138, 255)


def font(size: int) -> ImageFont.ImageFont:
    try:
        return ImageFont.load_default(size=size)
    except TypeError:  # Pillow without FreeType
        return ImageFont.load_default()


def contact_sheet(atlas: Image.Image) -> Image.Image:
    """The atlas at half size, one labelled row per animation."""
    cw, ch = CELL_W // 2, CELL_H // 2
    label_w, pad, head = 150, 6, 30
    labels = [name for name, _, _ in ROWS] + ["look 000-157.5", "look 180-337.5"]
    width = label_w + COLUMNS * (cw + pad) + pad
    height = head + len(labels) * (ch + pad) + pad + 24
    sheet = Image.new("RGBA", (width, height), SHEET_BG)
    draw = ImageDraw.Draw(sheet)
    f = font(16)
    draw.text((pad + 4, 8), f"{NAME}, Codex v2 atlas: 8 x 11 cells of 192 x 208, shown at half size", fill=SHEET_TEXT, font=f)
    for r, label in enumerate(labels):
        y = head + pad + r * (ch + pad)
        draw.text((pad + 4, y + ch // 2 - 10), label, fill=SHEET_TEXT, font=f)
        for c in range(COLUMNS):
            x = label_w + pad + c * (cw + pad)
            draw.rectangle([x, y, x + cw - 1, y + ch - 1], fill=SHEET_CELL)
            cell = atlas.crop((c * CELL_W, r * CELL_H, (c + 1) * CELL_W, (r + 1) * CELL_H))
            sheet.alpha_composite(cell.resize((cw, ch), Image.NEAREST), (x, y))
    note = "The 7th idle cell is the neutral look frame Codex v2 expects, a copy of idle frame 0. Deskchap does not read it."
    draw.text((pad + 4, height - 24), note, fill=SHEET_TEXT, font=f)
    return sheet


def gif_palette() -> list[tuple[int, int, int]]:
    cols = [(0, 0, 0)]  # index 0 is transparent
    cols += [rgba(n)[:3] for n in PALETTE]
    cols.append(CAPTION[:3])
    return cols


def to_p(img: Image.Image, cols: list[tuple[int, int, int]]) -> Image.Image:
    """Map an RGBA image made of palette colours to a P image, index 0 transparent."""
    lookup = {c: i for i, c in enumerate(cols)}
    out = Image.new("P", img.size, 0)
    flat = []
    for c in cols:
        flat += list(c)
    flat += [0] * (768 - len(flat))
    out.putpalette(flat)
    src = img.load()
    dst = out.load()
    for y in range(img.height):
        for x in range(img.width):
            r, g, b, a = src[x, y]
            if a < 128:
                continue
            key = (r, g, b)
            if key not in lookup:
                key = min(cols[1:], key=lambda c: sum((c[i] - key[i]) ** 2 for i in range(3)))
            dst[x, y] = lookup[key]
    return out


def save_gif(frames: list[Image.Image], durations: list[int], path: Path) -> None:
    cols = gif_palette()
    pframes = [to_p(f, cols) for f in frames]
    pframes[0].save(
        path,
        save_all=True,
        append_images=pframes[1:],
        duration=durations,
        loop=0,
        transparency=0,
        disposal=2,
        optimize=False,
    )


def caption_frame(cv: Canvas, text: str, scale: int, box: tuple[int, int, int, int]) -> Image.Image:
    pet = cv.image(1).crop(box)
    pet = pet.resize((pet.width * scale, pet.height * scale), Image.NEAREST)
    cap_h = 28
    img = Image.new("RGBA", (pet.width, pet.height + cap_h), (0, 0, 0, 0))
    img.alpha_composite(pet, (0, 0))
    d = ImageDraw.Draw(img)
    d.fontmode = "1"  # no antialiasing, so the GIF has clean edges on any background
    f = font(16)
    tw = d.textlength(text, font=f)
    d.text(((img.width - tw) / 2, pet.height + 4), text, fill=CAPTION, font=f)
    return img


def union_box(canvases: list[Canvas], margin: int = 1) -> tuple[int, int, int, int]:
    x0, y0, x1, y1 = GW, GH, 0, 0
    for cv in canvases:
        b = cv.image(1).getbbox()
        if b:
            x0, y0 = min(x0, b[0]), min(y0, b[1])
            x1, y1 = max(x1, b[2]), max(y1, b[3])
    return (max(0, x0 - margin), max(0, y0 - margin), min(GW, x1 + margin), min(GH, y1 + margin))


def write_preview(rows: dict[str, list[Canvas]], looks: list[Canvas], path: Path) -> None:
    """Several states in sequence at the contract timings, about 240 px tall."""
    durations = {name: d for name, _, d in ROWS}
    plan = [
        ("idle", 2), ("waving", 2), ("idle", 1), ("running", 3), ("waiting", 3),
        ("review", 1), ("failed", 1), ("idle", 1), ("look", 1),
    ]
    used = []
    for name, _ in plan:
        used += looks if name == "look" else rows[name]
    box = union_box(used)
    scale = 5
    frames, times = [], []
    for name, loops in plan:
        seq = looks if name == "look" else rows[name]
        d = [110] * LOOK_STEPS if name == "look" else durations[name]
        label = {"running": "running (busy)", "look": "looking around"}.get(name, name)
        for _ in range(loops):
            for cv, t in zip(seq, d):
                frames.append(caption_frame(cv, label, scale, box))
                times.append(t)
    save_gif(frames, times, path)


def make_hero(cv: Canvas) -> Image.Image:
    """One idle frame at 4x (768 px wide) on a soft neutral background."""
    from PIL import ImageFilter

    pet = cv.image(SCALE * 4)  # 48 x 52 grid at 16 px per grid pixel = 768 x 832
    w, h = pet.size
    bg = Image.new("RGBA", (w, h), (232, 235, 240, 255))
    glow = Image.new("L", (w, h), 0)
    ImageDraw.Draw(glow).ellipse([w * 0.12, h * 0.1, w * 0.88, h * 0.86], fill=255)
    glow = glow.filter(ImageFilter.GaussianBlur(90))
    bg = Image.composite(Image.new("RGBA", (w, h), (246, 247, 250, 255)), bg, glow)
    shadow = Image.new("L", (w, h), 0)
    bb = cv.image(1).getbbox()
    # the tall ear reaches the top row: move down by half the free rows, so the ear
    # and the feet both keep a margin and the shadow stays inside the picture
    down = max(0, (GH - bb[3]) - bb[1]) * 16 // 2
    sy = (GROUND + 1) * 16 + down
    ImageDraw.Draw(shadow).ellipse([bb[0] * 16 + 40, sy - 18, bb[2] * 16 - 40, sy + 22], fill=70)
    shadow = shadow.filter(ImageFilter.GaussianBlur(10))
    bg = Image.composite(Image.new("RGBA", (w, h), (92, 100, 124, 255)), bg, shadow)
    bg.alpha_composite(pet, (0, down))
    return bg.convert("RGB")


# ---------------------------------------------------------------- quick look


def on_bg(cv: Canvas, scale: int, bg=(240, 236, 230, 255)) -> Image.Image:
    im = Image.new("RGBA", (GW, GH), bg)
    im.alpha_composite(cv.image(1))
    return im.resize((GW * scale, GH * scale), Image.NEAREST)


def strip(canvases, scale=6, path="draft.png", bgs=((240, 236, 230, 255), (36, 32, 44, 255))):
    """A row of frames on a light and on a dark background, for quick looks."""
    gap = 8
    w, h = GW * scale, GH * scale
    out = Image.new("RGBA", (len(canvases) * (w + gap), len(bgs) * (h + gap)), (255, 255, 255, 255))
    for r, bg in enumerate(bgs):
        for i, cv in enumerate(canvases):
            out.paste(on_bg(cv, scale, bg), (i * (w + gap), r * (h + gap)))
    out.save(path)


# ---------------------------------------------------------------- main


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", default=str(HERE.parent), help="repository root to write into (default: the one this script is in)")
    ap.add_argument("--row", help=f"only write {PET_ID}-draft.png (next to this script) with this row at 6x, for quick looks")
    ap.add_argument("--lenient", action="store_true", help=argparse.SUPPRESS)
    args = ap.parse_args()
    global LENIENT
    LENIENT = args.lenient
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)

    if args.row:
        seq = [render(p) for p in (look_poses() if args.row == "look" else ROW_POSES[args.row]())]
        for i, cv in enumerate(seq):
            if cv.clipped:
                print(f"frame {i}: {cv.clipped} pixels outside")
        draft = HERE / f"{PET_ID}-draft.png"
        strip(seq, 6, draft)
        print(draft)
        return 0

    rows, looks = build_frames()
    atlas = build_atlas(rows, looks)
    pet_dir = out / "pets" / PET_ID
    written = [save_atlas(atlas, pet_dir), pet_dir / "pet.json", pet_dir / "LICENSE.md"]
    media = out / "docs" / "media"
    media.mkdir(parents=True, exist_ok=True)
    p = media / f"{PET_ID}-sheet.png"
    contact_sheet(atlas).save(p, optimize=True)
    written.append(p)
    p = media / f"{PET_ID}-preview.gif"
    write_preview(rows, looks, p)
    written.append(p)
    # One GIF per row, at the real cell size (192 x 208), like make_tama.py.
    for name, _, d in ROWS:
        p = media / f"{PET_ID}-{name}.gif"
        save_gif([cv.image(SCALE) for cv in rows[name]], d, p)
        written.append(p)
    p = media / f"{PET_ID}-look.gif"
    save_gif([cv.image(SCALE) for cv in looks], [110] * LOOK_STEPS, p)
    written.append(p)
    p = media / f"{PET_ID}-hero.png"
    make_hero(rows["idle"][0]).save(p, optimize=True)
    written.append(p)
    for p in written:
        print(p)
    return 0


if __name__ == "__main__":
    sys.exit(main())

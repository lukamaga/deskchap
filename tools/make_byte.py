#!/usr/bin/env python3
"""Draw Byte, a tiny retro computer pet for Deskchap.

Byte is a small boxy CRT monitor in warm cream plastic, with two little
legs, stubby arms and an antenna. Its amber screen is its face: the top half
shows the eyes, the bottom half shows what it is doing (a smile, scrolling
code, a question mark, a check mark).

    python3 -I tools/make_byte.py            # rebuild everything in this repository

Outputs, relative to the repository root:

    pets/byte/spritesheet.webp   Codex v2 atlas: 1536 x 2288, 8 x 11 cells of 192 x 208
    pets/byte/pet.json
    pets/byte/LICENSE.md         CC BY 4.0
    docs/media/byte-sheet.png  labelled contact sheet of every row, half size
    docs/media/byte-preview.gif several states in sequence, at the contract timings
    docs/media/byte-hero.png   idle frame 0 at 4x on a soft background

Every frame is drawn on a 48 x 52 grid and scaled by 4 with nearest neighbour,
like tools/make_tama.py in the Deskchap repository. Pillow is the only
dependency. The artwork is CC BY 4.0.
"""

from __future__ import annotations

import argparse
import json
import math
import sys
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont, features

HERE = Path(__file__).resolve().parent
PET_ID = "byte"
PET_NAME = "Byte"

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
    "outline": "#3b2826",
    "case_light": "#fffaf0",
    "case": "#f4e5c6",
    "case_shade": "#dcc29a",
    "case_dark": "#b99a74",
    "screen": "#2c2421",
    "glare": "#4b3c35",
    "glow": "#ffbd55",
    "glow_light": "#fff1c6",
    "glow_dim": "#c88a3e",
    "blush": "#f2878b",
    "red": "#ff5d50",
    "green": "#8fdc6e",
    "foot": "#f2956a",
    "foot_shade": "#c96d4b",
    "sweat": "#8fd2f6",
}

PALETTE_NOTES = {
    "outline": "outline, screen frame",
    "case_light": "lit edges of the case, glints",
    "case": "main case colour, arms, legs",
    "case_shade": "shaded side of the case, bezel recess",
    "case_dark": "antenna stem, vents, deep shade",
    "screen": "dark screen glass",
    "glare": "reflection on the glass, static",
    "glow": "amber screen glow: eyes, mouth, code",
    "glow_light": "bright core of the glow, antenna flash",
    "glow_dim": "dim glow: code text, sleeping bulb",
    "blush": "cheeks on the screen",
    "red": "error eyes, error bulb",
    "green": "power light, check mark",
    "foot": "shoes",
    "foot_shade": "shoe soles",
    "sweat": "sweat drop",
}

CHARS = {
    "o": "outline",
    "H": "case_light",
    "C": "case",
    "c": "case_shade",
    "k": "case_dark",
    "S": "screen",
    "g": "glare",
    "Y": "glow",
    "L": "glow_light",
    "d": "glow_dim",
    "P": "blush",
    "R": "red",
    "G": "green",
    "F": "foot",
    "f": "foot_shade",
    "W": "sweat",
}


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


def paint(cv: Canvas, fills: Pixels, outline: str | None = "outline") -> None:
    """Draw a 1 px outline just outside the shape, then the shape itself."""
    if outline:
        ring = set()
        for (x, y) in fills:
            for dx, dy in N4:
                q = (x + dx, y + dy)
                if q not in fills:
                    ring.add(q)
        for q in ring:
            cv.set(q[0], q[1], outline)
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


def mirror(spr: Pixels) -> Pixels:
    """Mirror around column 0 (dx -> -dx)."""
    return {(-x, y): c for (x, y), c in spr.items()}


def place(spr: Pixels, x: int, y: int) -> Pixels:
    return {(x + dx, y + dy): c for (dx, dy), c in spr.items()}


# ---------------------------------------------------------------- geometry

CX = 24  # body centre, between columns 23 and 24
BODY_W = 32  # case width
FRONT_H = 26  # rows of the front face
HOOD = 3  # rows of the tube housing seen behind the front face
BODY_BOTTOM = 43  # last fill row of the case when standing
FOOT_TOP = 47  # first fill row of the shoes when standing
SCR_W, SCR_H = 24, 16  # screen glass, inside the dark frame
SCR_TOP = 3  # first glass row, counted from the top of the front face

# ---------------------------------------------------------------- small parts
# Screen glyphs use the glow colours. Eyes are 4 x 5 and drawn for the left
# eye; the right eye is the same sprite (the shine stays on the upper left)
# unless the kind is in EYES_MIRRORED.

EYES = {
    "open": [".YY.", "YLYY", "YYYY", "YYYY", ".YY."],
    "blink": ["....", "....", "....", "Y..Y", ".YY."],
    "happy": ["....", ".YY.", "Y..Y", "Y..Y", "...."],
    "squint": ["....", "....", "YYYY", "YLYY", ".YY."],
    "focus": ["....", ".YY.", "YLYY", "YYYY", ".YY."],
    "wide": [".YY.", "Y..Y", "Y..Y", "Y..Y", ".YY."],
    "x": ["R..R", ".RR.", ".RR.", "R..R", "...."],
    "sad": ["...Y", "..YY", ".LYY", "YYYY", ".YY."],
}
EYES_MIRRORED = {"sad"}

MOUTHS = {
    "smile": ["Y..Y", ".YY."],
    "open": ["YYYY", "YLLY", ".YY."],
    "o": [".YY.", "Y..Y", ".YY."],
    "flat": [".YY."],
    "wobble": [".Y.Y.", "Y.Y.Y"],
    "frown": [".YY.", "Y..Y"],
    "cat": ["Y.Y.Y", ".Y.Y."],
}

QUESTION = [
    ".YYYY.",
    "YL..YY",
    "....YY",
    "..YYY.",
    "..YY..",
    "......",
    "..YY..",
]

CHECK_BIG = [
    "..........GG",
    ".........GGG",
    "........GGG.",
    "GG.....GGG..",
    "GGG...GGG...",
    ".GGG.GGG....",
    "..GGGGG.....",
    "...GGG......",
]

PROMPT = ["Y..", ".Y.", "..Y", ".Y.", "Y.."]  # ">"

# Code lines for the working screen: runs of (indent, [(length, colour)...]).
CODE = [
    (0, [(3, "Y"), (1, None), (7, "d")]),
    (2, [(4, "d"), (1, None), (3, "Y"), (1, None), (2, "d")]),
    (4, [(9, "d")]),
    (4, [(2, "Y"), (1, None), (5, "d")]),
    (2, [(6, "d"), (1, None), (2, "Y")]),
    (0, [(2, "Y"), (1, None), (4, "d")]),
]

# Right arm, anchored at the outermost case pixel of the shoulder row.
ARMS = {
    "rest": ["CCC.", "CCCC", "CCCC", ".CC."],
    "down": ["CC.", "CCC", "CCC", ".C."],
    "out": ["CCCCC.", "CCCCCC", "CCCCC."],
    "up": [".....CC.", "....CCCC", "...CCCC.", "..CCCC..", ".CCCC...", "CCCC...."],
    "high": ["...CC.", "..CCCC", "..CCCC", "..CCC.", "..CC..", ".CCC..", "CCC...", "CC...."],
}
ARM_ANCHOR_ROW = {"rest": 0, "down": 0, "out": 1, "up": 5, "high": 7}

FOOT = [".FFFF.", "FFFFFF", ".ffff."]
LEG_COLS = (2, 3)  # leg columns inside the foot sprite

SPARK = [".L.", "LYL", ".L."]
DOT = ["L"]
SPARKLE_BIG = [
    "...Y...",
    "...Y...",
    "..YLY..",
    "YYLLLYY",
    "..YLY..",
    "...Y...",
    "...Y...",
]
SPARKLE_MID = [
    "..Y..",
    ".YLY.",
    "YLLLY",
    ".YLY.",
    "..Y..",
]
SWEAT = [".W.", "WWW", "WLW", ".W."]
ZAP = ["..R", ".R.", "RRR", ".R.", "R.."]
QUESTION_FX = QUESTION

FX_SPRITES = {
    "spark": SPARK,
    "dot": DOT,
    "sparkle": SPARKLE_BIG,
    "sparkle_mid": SPARKLE_MID,
    "sweat": SWEAT,
    "zap": ZAP,
}

# Antenna: stem pixels and the top-left corner of the 4 x 4 bulb, relative to
# the bottom stem pixel, which sits on the top row of the housing.
ANTENNA = {
    "c": ([(0, 0), (0, -1), (0, -2)], (-1, -6)),
    "perk": ([(0, 0), (0, -1), (0, -2), (0, -3)], (-1, -7)),
    "short": ([(0, 0), (0, -1)], (-1, -5)),
    "l": ([(0, 0), (0, -1), (-1, -2)], (-2, -6)),
    "r": ([(0, 0), (0, -1), (1, -2)], (0, -6)),
    "ll": ([(0, 0), (-1, -1), (-2, -2)], (-4, -5)),
    "rr": ([(0, 0), (1, -1), (2, -2)], (2, -5)),
    "droop": ([(0, 0), (0, -1), (0, -2), (1, -3), (2, -4), (3, -4), (4, -4), (5, -3)], (5, -2)),
}
ANTENNA_MIRROR = {"l": "r", "r": "l", "ll": "rr", "rr": "ll"}
BULB = {
    "on": [".YY.", "YLYY", "YYYY", ".YY."],
    "bright": [".LL.", "LLLL", "LLLY", ".LY."],
    "dim": [".dd.", "dYdd", "dddd", ".dd."],
    "red": [".RR.", "RLRR", "RRRR", ".RR."],
}


def arm_pixels(kind: str) -> Pixels:
    return sprite(ARMS[kind], (0, ARM_ANCHOR_ROW[kind]))


# ---------------------------------------------------------------- one frame

DEFAULT_POSE = dict(
    x=0,  # whole pet, columns (+ right)
    y=0,  # case, arms and antenna, rows (- up); the feet follow unless feet_y says otherwise
    w=BODY_W,
    h=FRONT_H,
    turn=0,  # +1 turns the case a little to the right (its left side shows), -1 to the left
    screen="face",  # face, work, check, static, off
    eyes="open",
    eye_dx=0,
    eye_dy=0,
    mouth="smile",  # or None
    face_dx=0,  # mouth and blush
    face_dy=0,
    blush=True,
    status=None,  # ("question", dy) shown in the lower half of the screen
    code=0,  # scroll phase of the working screen
    cursor=True,
    scan=None,  # glass row of the bright scan line
    glitch=None,  # list of (first row, last row, dx) bands
    noise=0,  # seed for the static
    arm_l="rest",
    arm_r="rest",
    feet=((0, 0), (0, 0)),  # (dx, lift) for the left and the right foot
    feet_y=0,  # extra rows for both feet (+ down)
    antenna="c",
    bulb="on",
    antenna_dx=0,
    led=True,
    fx=(),  # (kind, x, y) in grid coordinates
)


def pose(**kw) -> dict:
    p = dict(DEFAULT_POSE)
    for k in kw:
        if k not in p:
            raise KeyError(k)
    p.update(kw)
    return p


def mirror_pose(p: dict) -> dict:
    """Mirror the motion of a pose, keeping the light from the upper left."""
    q = dict(p)
    q["x"] = -p["x"]
    q["turn"] = -p["turn"]
    q["eye_dx"] = -p["eye_dx"]
    q["face_dx"] = -p["face_dx"]
    q["antenna_dx"] = -p["antenna_dx"]
    q["arm_l"], q["arm_r"] = p["arm_r"], p["arm_l"]
    (ldx, llift), (rdx, rlift) = p["feet"]
    q["feet"] = ((-rdx, rlift), (-ldx, llift))
    q["antenna"] = ANTENNA_MIRROR.get(p["antenna"], p["antenna"])
    q["fx"] = tuple((k, 2 * CX - 1 - x - (len(FX_SPRITES[k][0]) - 1), y) for k, x, y in p["fx"])
    return q


def front_cells(w: int, h: int):
    """(lx, r) cells of the front face: a box with rounded corners."""
    hw = w // 2
    top_cut = [2, 1]
    bottom_cut = [3, 1, 1]
    for r in range(h):
        cut = 0
        if r < len(top_cut):
            cut = top_cut[r]
        if h - 1 - r < len(bottom_cut):
            cut = max(cut, bottom_cut[h - 1 - r])
        for lx in range(-hw + cut, hw - cut):
            yield lx, r


def hood_cells(w: int):
    """(lx, r) cells of the tube housing, r < 0, narrower towards the back."""
    hw = w // 2
    for r, inset in ((-3, 6), (-2, 4), (-1, 3)):
        for lx in range(-hw + inset, hw - inset):
            yield lx, r


def rounded_rect(x0: int, y0: int, w: int, h: int, cut: int = 1):
    for yy in range(h):
        c = 0
        if yy < cut:
            c = cut - yy
        if h - 1 - yy < cut:
            c = max(c, cut - (h - 1 - yy))
        for xx in range(c, w - c):
            yield x0 + xx, y0 + yy


def draw_screen(p: dict) -> dict:
    """Screen content as {(sx, sy): colour}, sx in 0..SCR_W-1, sy in 0..SCR_H-1."""
    scr: dict[tuple[int, int], str] = {}

    def put(spr_rows: list[str], sx: int, sy: int, recolour: dict | None = None) -> None:
        for (dx, dy), c in sprite(spr_rows).items():
            if recolour and c in recolour:
                c = recolour[c]
            scr[(sx + dx, sy + dy)] = c

    mode = p["screen"]
    if mode in ("face", "work"):
        kind = p["eyes"]
        # the face sits a little low on the glass; work and questions move the eyes up
        ey = (1 if mode == "work" else 2 if p["status"] else 4) + p["eye_dy"]
        ex = p["eye_dx"]
        if kind:
            rows = EYES[kind]
            right_rows = [row[::-1] for row in rows] if kind in EYES_MIRRORED else rows
            put(rows, 4 + ex, ey)
            put(right_rows, 16 + ex, ey)
        fx = 12 + p["face_dx"]
        fy = 10 + p["face_dy"]
        if p["blush"] and mode == "face" and not p["status"]:
            for bx in (fx - 10, fx + 7):
                for i in range(3):
                    scr[(bx + i, fy)] = "blush"
        if mode == "face" and p["status"]:
            kind, dy = p["status"]
            if kind == "question":
                put(QUESTION, fx - 3, 8 + dy)
        elif mode == "face" and p["mouth"]:
            m = MOUTHS[p["mouth"]]
            put(m, fx - len(m[0]) // 2, fy)
        if mode == "work":
            # three lines of code scrolling up, then the prompt and the cursor
            for k in range(3):
                indent, runs = CODE[(p["code"] + k) % len(CODE)]
                sx = 2 + indent
                sy = 7 + 2 * k
                for length, col in runs:
                    if col:
                        for i in range(length):
                            scr[(sx + i, sy)] = "glow" if col == "Y" else "glow_dim"
                    sx += length
            put(["Y.", ".Y", "Y."], 2, 13)
            if p["cursor"]:
                for xx in range(5, 8):
                    scr[(xx, 15)] = "glow_light"
                    scr[(xx, 14)] = "glow"
    elif mode == "check":
        put(CHECK_BIG, 6, 4)
    elif mode == "static":
        seed = p["noise"] * 7919 + 17
        for sy in range(SCR_H):
            for sx in range(SCR_W):
                v = (sx * 73856093 ^ sy * 19349663 ^ seed * 83492791) & 0xFFFF
                v = (v * 2654435761) & 0xFFFF
                if v % 11 == 0:
                    scr[(sx, sy)] = "glare"
                elif v % 29 == 0:
                    scr[(sx, sy)] = "glow_dim"
                elif v % 61 == 0:
                    scr[(sx, sy)] = "glow_light"
        # a rolling bar of interference
        for sx in range(SCR_W):
            scr[(sx, 6)] = "glare"
            scr[(sx, 7)] = "glow_dim" if sx % 3 else "glare"

    if p["glitch"]:
        shifted = {}
        for (sx, sy), c in scr.items():
            dx = 0
            for a, b, d in p["glitch"]:
                if a <= sy <= b:
                    dx = d
            shifted[(sx + dx, sy)] = c
        scr = shifted

    if p["scan"] is not None:
        sy = p["scan"]
        for sx in range(SCR_W):
            if (sx, sy) not in scr:
                scr[(sx, sy)] = "glow_dim"
            if (sx, sy - 1) not in scr:
                scr[(sx, sy - 1)] = "glare"
    return scr


def render(p: dict) -> Canvas:
    cv = Canvas()
    w, h = p["w"], p["h"]
    hw = w // 2
    ox = CX + p["x"]
    bottom = BODY_BOTTOM + p["y"]
    top = bottom - h + 1  # first row of the front face
    t = p["turn"]

    # Legs and shoes, behind the case.
    for side, (dx, lift) in zip((-1, 1), p["feet"]):
        x0 = ox + (-11 if side < 0 else 5) + dx
        y0 = FOOT_TOP + p["y"] + p["feet_y"] - lift
        shape = place(sprite(FOOT), x0, y0)
        for yy in range(bottom - 1, y0):
            for c in LEG_COLS:
                shape[(x0 + c, yy)] = "case_shade" if c == LEG_COLS[1] else "case"
        paint(cv, shape)

    # Arms, behind the case.
    r_sh = 15 + (h - FRONT_H)
    for side, kind in ((-1, p["arm_l"]), (1, p["arm_r"])):
        if not kind:
            continue
        spr = arm_pixels(kind)
        if side < 0:
            spr = mirror(spr)
        edge = ox + (hw - 1 + (1 if t < 0 else 0) if side > 0 else -hw - (1 if t > 0 else 0))
        paint(cv, place(spr, edge, top + r_sh))

    # Case: front face and the tube housing behind it.
    case: Pixels = {}
    for lx, r in hood_cells(w):
        col = "case_shade"
        if r == -3:
            col = "case"
        case[(ox + lx - t, top + r)] = col
    if t:
        # the side of the case shows when it turns
        sx = ox - hw - 1 if t > 0 else ox + hw
        for r in range(1, h - 1):
            case[(sx, top + r)] = "case_shade" if t > 0 else "case_dark"
    for lx, r in front_cells(w, h):
        col = "case"
        if r == 0 or lx == -hw or (lx == -hw + 1 and r == 1):
            col = "case_light"
        if lx >= hw - 1 or r >= h - 2:
            col = "case_shade"
        if r == h - 1 and lx >= hw - 4:
            col = "case_dark"
        case[(ox + lx, top + r)] = col
    paint(cv, case)
    # glint on the upper left corner
    for gx, gy in ((-hw + 2, 1), (-hw + 3, 1), (-hw + 1, 2)):
        cv.set(ox + gx, top + gy, "case_light")

    # Bezel: a recess ring around the dark frame of the glass.
    sx0 = ox - SCR_W // 2
    sy0 = top + SCR_TOP
    glass = set(rounded_rect(sx0, sy0, SCR_W, SCR_H, 2))
    frame = set()
    for (x, y) in glass:
        for dx in (-1, 0, 1):
            for dy in (-1, 0, 1):
                q = (x + dx, y + dy)
                if q not in glass:
                    frame.add(q)
    recess = set()
    for (x, y) in frame:
        for dx, dy in N4:
            q = (x + dx, y + dy)
            if q not in glass and q not in frame:
                recess.add(q)
    for (x, y) in recess:
        # the top and left walls of the recess are in shadow, the others catch the light
        shadow = (y < sy0 and x < sx0 + SCR_W) or (x < sx0 and y < sy0 + SCR_H)
        cv.set(x, y, "case_shade" if shadow else "case_light")
    for (x, y) in frame:
        cv.set(x, y, "outline")
    for (x, y) in glass:
        cv.set(x, y, "screen")
    # reflection on the glass, upper left
    for gx, gy in ((1, 1), (2, 1), (3, 1), (1, 2), (1, 3)):
        cv.set(sx0 + gx, sy0 + gy, "glare")

    # Chin: vents on the left, power light on the right.
    # They move with the screen, so breathing does not make them flicker.
    cy = sy0 + SCR_H + 3
    for vx in range(-11, -6):
        cv.set(ox + vx, cy, "case_shade")
    if p["led"]:
        cv.set(ox + 8, cy, "green")
        cv.set(ox + 9, cy, "green")

    # Screen content.
    for (sx, sy), c in draw_screen(p).items():
        if (sx0 + sx, sy0 + sy) in glass:
            cv.set(sx0 + sx, sy0 + sy, c)

    # Antenna on top of the housing.
    stem, (bx, by) = ANTENNA[p["antenna"]]
    ax = ox - 1 + p["antenna_dx"] - t
    ay = top - 4
    ant: Pixels = {}
    for dx, dy in stem:
        ant[(ax + dx, ay + dy)] = "case_dark"
    for (dx, dy), c in sprite(BULB[p["bulb"]]).items():
        ant[(ax + bx + dx, ay + by + dy)] = c
    base = (ax, ay + 1)  # where the stem enters the housing: no outline there
    keep = cv.get(*base)
    paint(cv, ant)
    cv.set(*base, keep)

    for kind, x, y in p["fx"]:
        paint(cv, place(sprite(FX_SPRITES[kind]), x, y))
    return cv


# ---------------------------------------------------------------- animation rows


def row_idle() -> list[dict]:
    return [
        pose(),
        pose(h=FRONT_H + 1),
        pose(h=FRONT_H + 1, antenna="r", bulb="bright"),
        pose(antenna="r"),
        pose(eyes="blink"),
        pose(antenna="l"),
    ]


def row_run_right() -> list[dict]:
    bob = [0, -1, -1, 0, 0, -1, -1, 0]
    l_dx = [-1, 0, 1, 2, 1, 0, -1, -1]
    l_lift = [0, 1, 2, 1, 0, 0, 0, 0]
    r_dx = l_dx[4:] + l_dx[:4]
    r_lift = l_lift[4:] + l_lift[:4]
    arm_r = ["rest", "down", "down", "rest", "rest", "out", "out", "rest"]
    arm_l = ["rest", "out", "out", "rest", "rest", "down", "down", "rest"]
    ant = ["l", "ll", "ll", "l", "l", "ll", "ll", "l"]
    frames = []
    for i in range(8):
        frames.append(
            pose(
                x=1,
                turn=1,
                y=bob[i],
                feet_y=-bob[i],
                eye_dx=2,
                face_dx=2,
                feet=((l_dx[i], l_lift[i]), (r_dx[i], r_lift[i])),
                arm_l=arm_l[i],
                arm_r=arm_r[i],
                antenna=ant[i],
                mouth="smile",
            )
        )
    return frames


def row_run_left() -> list[dict]:
    return [mirror_pose(p) for p in row_run_right()]


def row_waving() -> list[dict]:
    return [
        pose(x=-1, arm_r="out", antenna="c"),
        pose(x=-1, arm_r="high", eyes="happy", mouth="open", antenna="r", bulb="bright"),
        pose(x=-1, arm_r="up", eyes="happy", mouth="open", antenna="l", bulb="bright"),
        pose(x=-1, arm_r="out", mouth="smile", antenna="c"),
    ]


def row_jumping() -> list[dict]:
    return [
        pose(w=34, h=24, eyes="happy", arm_l="down", arm_r="down", antenna="short"),
        pose(w=30, h=28, y=-3, feet_y=1, arm_l="up", arm_r="up", mouth="open", antenna="short"),
        pose(y=-5, feet_y=1, arm_l="high", arm_r="high", eyes="happy", mouth="open", antenna="perk", bulb="bright"),
        pose(w=31, h=27, y=-3, feet_y=1, arm_l="out", arm_r="out", mouth="o", antenna="perk"),
        pose(w=34, h=25, eyes="happy", arm_l="rest", arm_r="rest", antenna="short"),
    ]


def row_failed() -> list[dict]:
    sad = dict(eyes="x", mouth="wobble", blush=False, antenna="droop", bulb="dim", h=FRONT_H - 1)
    glitch = [(0, 3, 2), (4, 6, -3), (7, 9, 1), (10, 12, -2)]
    return [
        pose(eyes="wide", mouth="o", blush=False, glitch=glitch, arm_l="out", arm_r="out", antenna="perk",
             bulb="red", fx=(("zap", 30, 2),)),
        pose(screen="static", noise=1, arm_l="out", arm_r="out", antenna="c", bulb="red", fx=(("zap", 15, 4),)),
        pose(**sad),
        pose(**sad, fx=(("sweat", 41, 20),)),
        pose(**sad, fx=(("sweat", 41, 22),)),
        pose(**sad, fx=(("sweat", 41, 24),)),
        pose(**sad, fx=(("sweat", 41, 26),)),
        pose(**sad),
    ]


def row_waiting() -> list[dict]:
    bob = [0, -1, -1, 0, 0, 0]
    q = [0, -1, -1, 0, 0, 0]
    bulb = ["bright", "bright", "on", "dim", "dim", "on"]
    frames = []
    for i in range(6):
        frames.append(
            pose(
                y=bob[i],
                feet_y=-bob[i],
                eye_dy=-1,
                status=("question", q[i]),
                antenna="perk",
                bulb=bulb[i],
                arm_l="rest",
                arm_r="out" if i in (1, 2) else "rest",
            )
        )
    return frames


def row_running() -> list[dict]:
    arms = [("down", "rest"), ("rest", "down"), ("down", "rest"), ("rest", "down"), ("down", "rest"), ("rest", "down")]
    feet = [((0, 0), (0, 0)), ((0, 1), (0, 0)), ((0, 0), (0, 0)), ((0, 0), (0, 0)), ((0, 0), (0, 1)), ((0, 0), (0, 0))]
    bulb = ["bright", "on", "on", "bright", "on", "on"]
    bob = [0, 0, -1, 0, 0, -1]
    # little sparks fly off the antenna on the beats
    sparks = [(("spark", 27, 8),), (("dot", 29, 5),), (), (("spark", 18, 8),), (("dot", 17, 5),), ()]
    frames = []
    for i in range(6):
        frames.append(
            pose(
                screen="work",
                fx=sparks[i],
                eyes="focus",
                eye_dy=0,
                code=i,
                cursor=i < 3,
                y=bob[i],
                feet_y=-bob[i],
                arm_l=arms[i][0],
                arm_r=arms[i][1],
                feet=feet[i],
                antenna="c" if bob[i] == 0 else "short",
                bulb=bulb[i],
            )
        )
    return frames


def row_review() -> list[dict]:
    return [
        pose(eyes="squint", eye_dx=-3, face_dx=-1, turn=-1, mouth="flat", antenna="l", scan=2),
        pose(eyes="squint", eye_dx=3, face_dx=1, turn=1, mouth="flat", antenna="r", scan=8),
        pose(eyes="squint", eye_dy=1, mouth="flat", antenna="c", scan=14),
        pose(screen="check", antenna="perk", bulb="bright"),
        pose(eyes="happy", mouth="smile", antenna="perk", fx=(("sparkle_mid", 37, 6),)),
        pose(eyes="happy", mouth="open", arm_l="out", arm_r="out", antenna="perk", bulb="bright",
             fx=(("sparkle", 36, 4),)),
    ]


def look_poses() -> list[dict]:
    frames = []
    for i in range(LOOK_STEPS):
        a = math.radians(i * 360 / LOOK_STEPS)
        s, c = math.sin(a), math.cos(a)
        if s > 0.35:
            ant = "r"
        elif s < -0.35:
            ant = "l"
        else:
            ant = "perk" if c > 0 else "c"
        frames.append(
            pose(
                eye_dx=rnd(3 * s),
                eye_dy=rnd(-2 * c),
                face_dx=rnd(2 * s),
                face_dy=rnd(-1 * c),
                h=FRONT_H + (1 if c > 0.5 else 0),
                turn=1 if s > 0.6 else (-1 if s < -0.6 else 0),
                antenna=ant,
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


def build_frames() -> tuple[dict[str, list[Canvas]], list[Canvas]]:
    rows = {name: [render(p) for p in ROW_POSES[name]()] for name, _, _ in ROWS}
    for name, count, durations in ROWS:
        assert len(rows[name]) == count == len(durations), name
    looks = [render(p) for p in look_poses()]
    assert len(looks) == LOOK_STEPS
    for name, frames in list(rows.items()) + [("look", looks)]:
        for i, cv in enumerate(frames):
            if cv.clipped:
                raise SystemExit(f"{name} frame {i} does not fit in the cell")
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


LICENSE_TEXT = """# Byte artwork: CC BY 4.0

Byte is a pet for Deskchap: a tiny retro computer with an amber screen face.
It is an original character, made for Deskchap.

Copyright (c) Lukash Magalinski. From version 1.0.0 of Deskchap, the Byte artwork
is licensed under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/legalcode)
(Creative Commons Attribution 4.0 International). You can copy, change, share and
use it, also commercially, if you give credit:
"Byte by Lukash Magalinski, from Deskchap (https://github.com/lukamaga/deskchap)",
link to the license and say if you changed it.

Copies published before version 1.0.0 stay under
[CC0 1.0 Universal](https://creativecommons.org/publicdomain/zero/1.0/legalcode),
as they were released.

This covers the Byte images that `tools/make_byte.py` makes:

- `pets/byte/spritesheet.webp` (this folder)
- `docs/media/byte-sheet.png`, `docs/media/byte-preview.gif` and `docs/media/byte-hero.png`
"""


def save_pet(atlas: Image.Image, pet_dir: Path) -> list[Path]:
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
        "displayName": PET_NAME,
        "description": "A tiny retro computer whose amber screen shows how Claude Code is doing.",
        "spriteVersionNumber": 2,
        "spritesheetPath": path.name,
        "pixelArt": True,
    }
    (pet_dir / "pet.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    (pet_dir / "LICENSE.md").write_text(LICENSE_TEXT, encoding="utf-8")
    return [path, pet_dir / "pet.json", pet_dir / "LICENSE.md"]


# ---------------------------------------------------------------- previews

SHEET_BG = (246, 240, 230, 255)
SHEET_CELL = (236, 227, 212, 255)
SHEET_TEXT = (90, 62, 52, 255)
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
    draw.text((pad + 4, 8), f"{PET_NAME}, Codex v2 atlas: 8 x 11 cells of 192 x 208, shown at half size",
              fill=SHEET_TEXT, font=f)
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


def union_box(canvases: list[Canvas], margin: int = 1) -> tuple[int, int, int, int]:
    x0, y0, x1, y1 = GW, GH, 0, 0
    for cv in canvases:
        b = cv.image(1).getbbox()
        if b:
            x0, y0 = min(x0, b[0]), min(y0, b[1])
            x1, y1 = max(x1, b[2]), max(y1, b[3])
    return (max(0, x0 - margin), max(0, y0 - margin), min(GW, x1 + margin), min(GH, y1 + margin))


def caption_frame(cv: Canvas, text: str, scale: int, box: tuple[int, int, int, int], cap_h: int) -> Image.Image:
    pet = cv.image(1).crop(box)
    pet = pet.resize((pet.width * scale, pet.height * scale), Image.NEAREST)
    img = Image.new("RGBA", (pet.width, pet.height + cap_h), (0, 0, 0, 0))
    img.alpha_composite(pet, (0, 0))
    d = ImageDraw.Draw(img)
    d.fontmode = "1"  # no antialiasing, so the GIF has clean edges on any background
    f = font(16)
    tw = d.textlength(text, font=f)
    d.text(((img.width - tw) / 2, pet.height + 3), text, fill=CAPTION, font=f)
    return img


def write_previews(rows: dict[str, list[Canvas]], looks: list[Canvas], atlas: Image.Image, out: Path) -> list[Path]:
    written = []
    durations = {name: d for name, _, d in ROWS}
    (out / "docs" / "media").mkdir(parents=True, exist_ok=True)

    sheet = out / "docs" / "media" / "byte-sheet.png"
    contact_sheet(atlas).save(sheet, optimize=True)
    written.append(sheet)

    plan = [
        ("idle", 2), ("waving", 1), ("idle", 1), ("running", 3), ("waiting", 3),
        ("review", 2), ("failed", 1), ("idle", 1), ("look", 1),
    ]
    used = []
    for name, _ in plan:
        used += looks if name == "look" else rows[name]
    box = union_box(used)
    cap_h = 26
    scale = max(1, (240 - cap_h) // (box[3] - box[1]))
    frames, times = [], []
    for name, loops in plan:
        seq = looks if name == "look" else rows[name]
        d = [110] * LOOK_STEPS if name == "look" else durations[name]
        label = {"running": "running (busy)", "look": "looking around"}.get(name, name)
        for _ in range(loops):
            for cv, t in zip(seq, d):
                frames.append(caption_frame(cv, label, scale, box, cap_h))
                times.append(t)
    path = out / "docs" / "media" / "byte-preview.gif"
    save_gif(frames, times, path)
    written.append(path)

    # hero: idle frame 0 at 4 x the cell size, on a soft neutral background
    hero = Image.new("RGBA", (CELL_W * 4, CELL_H * 4), (238, 234, 228, 255))
    hero.alpha_composite(rows["idle"][0].image(SCALE * 4))
    path = out / "docs" / "media" / "byte-hero.png"
    hero.convert("RGB").save(path, optimize=True)
    written.append(path)
    return written


# ---------------------------------------------------------------- main


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", default=str(HERE.parent), help="repository root to write into (default: the one this script is in)")
    args = ap.parse_args()
    out = Path(args.out)

    rows, looks = build_frames()
    atlas = build_atlas(rows, looks)
    written = save_pet(atlas, out / "pets" / PET_ID)
    written += write_previews(rows, looks, atlas, out)
    for p in written:
        print(p)
    return 0


if __name__ == "__main__":
    sys.exit(main())

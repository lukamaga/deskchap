#!/usr/bin/env python3
"""Make docs/media/demo.gif, the animation at the top of the README.

    python3 tools/make_demo.py            # write docs/media/demo.gif
    python3 tools/make_demo.py --frames DIR  # also write every frame as PNG

Chap sits on a desktop next to a terminal with two Claude Code sessions,
"my-app" and "api". The pet goes through the states the app shows: it waves
when a session starts, jumps and works while Claude works (it types, glances at
its work and stops to think), asks for you at a permission prompt, reviews a
finished turn, follows the cursor with its eyes, opens the session on click and
shows a failed turn.

The sprites come from the real atlas, pets/chap/spritesheet.webp, and every
frame lasts as long as in docs/architecture.md. The colours are the Graphite
look of the banner and the app icon: a dark wallpaper with a soft blue glow. The bubble is drawn like the
app's bubble (app/src/style.css) and placed like app/src/main.js places it.
Only Pillow is needed. The fonts are the macOS system fonts when they exist,
else DejaVu, else Pillow's built-in font.
"""

from __future__ import annotations

import argparse
import math
import sys
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter, ImageFont

ROOT = Path(__file__).resolve().parent.parent

W, H = 720, 240
SS = 4  # supersampling for shapes with round edges

# Atlas geometry and frame timings (docs/architecture.md, "Pets").
CELL_W, CELL_H = 192, 208
ROW = {
    "idle": 0,
    "running-right": 1,
    "running-left": 2,
    "waving": 3,
    "jumping": 4,
    "failed": 5,
    "waiting": 6,
    "running": 7,
    "review": 8,
}


def each(n: int, ms: int, last: int) -> list[int]:
    return [ms] * (n - 1) + [last]


DURATIONS = {
    "idle": [280, 110, 110, 140, 140, 320],
    "running-right": each(8, 120, 220),
    "running-left": each(8, 120, 220),
    "waving": each(4, 140, 280),
    "jumping": each(5, 140, 280),
    "failed": each(8, 140, 240),
    "waiting": each(6, 150, 260),
    "running": each(6, 120, 220),
    "review": each(6, 150, 280),
}
# A pet that draws cells 6 and 7 of the running row types for TYPING_LOOPS loops,
# then shows those cells for these durations (main.js, RUNNING_PAUSE).
TYPING_LOOPS = 4
RUNNING_PAUSE = [(6, 1200), (7, 1600)]

# The app's window, placed on the demo desktop (logical pixels = GIF pixels).
PET_SIZE = 120  # the default `size` setting
PET_H = round(PET_SIZE * CELL_H / CELL_W)  # 130
BUBBLE_SPACE = 40
WIN_W = max(PET_SIZE, 220)
WIN_H = BUBBLE_SPACE + PET_H
WIN_X = 450
WIN_Y = 58
PET_X = WIN_X + (WIN_W - PET_SIZE) // 2
PET_Y = WIN_Y + WIN_H - PET_H
PET_CX = WIN_X + WIN_W / 2
PET_CY = WIN_Y + WIN_H - PET_H / 2
LOOK_DEAD_ZONE = 0.6 * PET_SIZE
LOOK_TIMEOUT_MS = 1200

# Terminal window.
TERM_X, TERM_Y, TERM_W, TERM_H = 28, 30, 384, 184
TAB_H = 28
TABS = [("my-app", 98, 70), ("api", 172, 52)]  # name, x offset, width

# Colours: the Graphite look.
DESK_TOP = (52, 56, 66)
DESK_BOTTOM = (24, 26, 31)
DESK_GLOWS = [
    # ellipse, colour: a blue glow at the top right, a grey one at the bottom left
    ((470, -120, 820, 150), (76, 194, 255, 70)),
    ((-140, 120, 260, 400), (120, 130, 160, 60)),
]
TERM_BG = (15, 17, 22)
TERM_BAR = (27, 30, 37)
TAB_ON = (46, 51, 62)
PROMPT = "#4cc2ff"
FG = "#e6e9ef"
DIM = "#878e9d"
ASK = "#ffd65c"
OK = "#8fd365"
ERR = "#ff7b72"


# ---------------------------------------------------------------- fonts


def load_font(paths: list[str], size: int, weight: int | None = None) -> ImageFont.ImageFont:
    for p in paths:
        try:
            f = ImageFont.truetype(p, size)
        except OSError:
            continue
        if weight is not None:
            try:
                axes = f.get_variation_axes()
                values = []
                for a in axes:
                    name = a["name"].decode() if isinstance(a["name"], bytes) else a["name"]
                    if name == "Weight":
                        values.append(weight)
                    elif name == "Optical Size":
                        values.append(a["minimum"])
                    else:
                        values.append(a["default"])
                f.set_variation_by_axes(values)
            except (OSError, AttributeError):
                pass
        return f
    return ImageFont.load_default(size=size)


SANS = [
    "/System/Library/Fonts/SFNS.ttf",
    "/System/Library/Fonts/Helvetica.ttc",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "DejaVuSans.ttf",
]
MONO = [
    "/System/Library/Fonts/Menlo.ttc",
    "/System/Library/Fonts/SFNSMono.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    "DejaVuSansMono.ttf",
]

BUBBLE_FONT = load_font(SANS, 12, weight=500)
TAB_FONT = load_font(SANS, 11, weight=500)
MONO_FONT = load_font(MONO, 12)


# ---------------------------------------------------------------- drawing helpers


def hexrgb(h: str) -> tuple[int, int, int]:
    h = h.lstrip("#")
    return int(h[0:2], 16), int(h[2:4], 16), int(h[4:6], 16)


def rounded_layer(size: tuple[int, int], box, radius: float, fill) -> Image.Image:
    """An RGBA layer with one anti-aliased rounded rectangle."""
    w, h = size
    big = Image.new("RGBA", (w * SS, h * SS), (0, 0, 0, 0))
    x0, y0, x1, y1 = box
    ImageDraw.Draw(big).rounded_rectangle(
        (x0 * SS, y0 * SS, x1 * SS - 1, y1 * SS - 1), radius=radius * SS, fill=fill
    )
    return big.resize(size, Image.LANCZOS)


def shadow_layer(size: tuple[int, int], box, radius: float, alpha: int, blur: float, dy: float) -> Image.Image:
    x0, y0, x1, y1 = box
    layer = rounded_layer(size, (x0, y0 + dy, x1, y1 + dy), radius, (20, 8, 16, alpha))
    return layer.filter(ImageFilter.GaussianBlur(blur))


def desktop() -> Image.Image:
    """A dark graphite wallpaper with soft glows."""
    img = Image.new("RGB", (W, H))
    px = img.load()
    for y in range(H):
        for x in range(W):
            t = (x / W) * 0.55 + (y / H) * 0.45
            px[x, y] = tuple(round(a + (b - a) * t) for a, b in zip(DESK_TOP, DESK_BOTTOM))
    blobs = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    d = ImageDraw.Draw(blobs)
    for box, colour in DESK_GLOWS:
        d.ellipse(box, fill=colour)
    blobs = blobs.filter(ImageFilter.GaussianBlur(60))
    return Image.alpha_composite(img.convert("RGBA"), blobs)


# ---------------------------------------------------------------- terminal

# Each line is a list of (text, colour) segments.
CLAUDE = [("$ ", PROMPT), ("claude", FG)]
STARTED = [("  session started", DIM)]
FIX = [("> ", PROMPT), ("fix the flaky login test", FG)]
DEPLOY = [("> ", PROMPT), ("deploy the api to staging", FG)]

SCREENS = {
    "start": [CLAUDE],
    "ready": [CLAUDE, STARTED],
    "prompt": [CLAUDE, STARTED, FIX],
    "reading": [CLAUDE, STARTED, FIX, [("  reading tests/login.test.ts", DIM)]],
    "working": [CLAUDE, STARTED, FIX, [("  reading tests/login.test.ts", DIM)], [("  editing src/auth/session.ts", DIM)]],
    "ask": [
        CLAUDE,
        STARTED,
        FIX,
        [("  editing src/auth/session.ts", DIM)],
        [("  Run npm test?  ", ASK), ("1 yes   2 no", FG)],
    ],
    "tests": [
        CLAUDE,
        STARTED,
        FIX,
        [("  editing src/auth/session.ts", DIM)],
        [("  Run npm test?  ", DIM), ("1 yes", FG)],
        [("  running npm test", DIM)],
    ],
    "done": [
        FIX,
        [("  editing src/auth/session.ts", DIM)],
        [("  running npm test", DIM)],
        [("  12 passed", OK)],
        [("Done. The test no longer waits on a timer.", FG)],
    ],
    "api-start": [CLAUDE, STARTED],
    "api-prompt": [CLAUDE, STARTED, DEPLOY],
    "api-work": [CLAUDE, STARTED, DEPLOY, [("  building the image", DIM)]],
    "api-fail": [
        CLAUDE,
        STARTED,
        DEPLOY,
        [("  building the image", DIM)],
        [("  API error: overloaded, try again later", ERR)],
    ],
}


def terminal_layer(tab: str, screen: str) -> Image.Image:
    """The terminal window with its shadow, as an RGBA layer."""
    size = (W, H)
    box = (TERM_X, TERM_Y, TERM_X + TERM_W, TERM_Y + TERM_H)
    layer = shadow_layer(size, box, 10, 90, 9, 6)
    layer = Image.alpha_composite(layer, rounded_layer(size, box, 10, TERM_BG + (255,)))
    # Title bar: the top of a rounded rect, cut at TAB_H.
    bar = rounded_layer(size, (TERM_X, TERM_Y, TERM_X + TERM_W, TERM_Y + TAB_H + 12), 10, TERM_BAR + (255,))
    mask = Image.new("L", size, 0)
    ImageDraw.Draw(mask).rectangle((0, 0, W, TERM_Y + TAB_H - 1), fill=255)
    bar.putalpha(Image.composite(bar.getchannel("A"), Image.new("L", size, 0), mask))
    layer = Image.alpha_composite(layer, bar)
    # Window buttons, in muted colours.
    for i, c in enumerate([(232, 115, 95), (242, 180, 90), (140, 194, 106)]):
        cx, cy = TERM_X + 16 + i * 17, TERM_Y + TAB_H / 2
        layer = Image.alpha_composite(layer, rounded_layer(size, (cx - 5, cy - 5, cx + 5, cy + 5), 5, c + (255,)))
    # Tabs.
    for name, off, width in TABS:
        x0, y0 = TERM_X + off, TERM_Y + 5
        if name == tab:
            layer = Image.alpha_composite(
                layer, rounded_layer(size, (x0, y0, x0 + width, TERM_Y + TAB_H - 5), 6, TAB_ON + (255,))
            )
        d = ImageDraw.Draw(layer)
        tw = d.textlength(name, font=TAB_FONT)
        d.text(
            (x0 + (width - tw) / 2, TERM_Y + TAB_H / 2),
            name,
            font=TAB_FONT,
            fill=hexrgb(FG if name == tab else DIM),
            anchor="lm",
        )
    # Text.
    d = ImageDraw.Draw(layer)
    for i, line in enumerate(SCREENS[screen]):
        x = TERM_X + 14
        y = TERM_Y + TAB_H + 20 + i * 21
        for text, colour in line:
            d.text((x, y), text, font=MONO_FONT, fill=hexrgb(colour), anchor="lm")
            x += d.textlength(text, font=MONO_FONT)
    return layer


# ---------------------------------------------------------------- pet and bubble


class Pet:
    def __init__(self, atlas_path: Path):
        atlas = Image.open(atlas_path).convert("RGBA")
        if atlas.size != (CELL_W * 8, CELL_H * 11):
            raise SystemExit(f"{atlas_path}: expected a version 2 atlas, got {atlas.size}")
        self.atlas = atlas
        self.cache: dict[tuple[int, int], Image.Image] = {}
        # Union of the opaque pixels of all cells, like opaqueBox() in main.js.
        a = atlas.getchannel("A").point(lambda v: 255 if v > 24 else 0)
        minx = miny = 10**9
        maxx = maxy = -1
        for r in range(11):
            for c in range(8):
                bb = a.crop((c * CELL_W, r * CELL_H, (c + 1) * CELL_W, (r + 1) * CELL_H)).getbbox()
                if bb:
                    minx, miny = min(minx, bb[0]), min(miny, bb[1])
                    maxx, maxy = max(maxx, bb[2]), max(maxy, bb[3])
        self.bbox = (minx, miny, maxx - minx, maxy - miny)
        # Like main.js: the running row pauses when cells 6 and 7 are drawn.
        running = ROW["running"]
        self.running_pause = all(
            a.crop((c * CELL_W, running * CELL_H, (c + 1) * CELL_W, (running + 1) * CELL_H)).getbbox()
            for c, _ in RUNNING_PAUSE
        )

    def cell(self, row: int, col: int) -> Image.Image:
        key = (row, col)
        if key not in self.cache:
            c = self.atlas.crop((col * CELL_W, row * CELL_H, (col + 1) * CELL_W, (row + 1) * CELL_H))
            # The pet is pixel art ("pixelArt": true), so the app scales it like this.
            self.cache[key] = c.resize((PET_SIZE, PET_H), Image.NEAREST)
        return self.cache[key]

    def bubble_top(self, height: int) -> int:
        """Where main.js puts the bubble: just above the visible sprite."""
        s = PET_SIZE / CELL_W
        rect_y = (WIN_H - PET_H) + self.bbox[1] * s - 4
        return WIN_Y + max(2, round(rect_y + 2 - height))


def bubble_layer(pet: Pet, text: str) -> Image.Image:
    """The app's bubble: a dark pill, white 12 px text, padding 4 x 10."""
    size = (W, H)
    tw = math.ceil(ImageDraw.Draw(Image.new("L", (1, 1))).textlength(text, font=BUBBLE_FONT))
    bw = min(tw + 20, WIN_W - 8)
    bh = 23  # 12 px font, line height 1.25, padding 4 + 4
    x0 = round(PET_CX - bw / 2)
    y0 = pet.bubble_top(bh)
    box = (x0, y0, x0 + bw, y0 + bh)
    layer = shadow_layer(size, box, bh / 2, 64, 1.5, 1)
    layer = Image.alpha_composite(layer, rounded_layer(size, box, bh / 2, (22, 22, 26, 219)))
    ImageDraw.Draw(layer).text((x0 + 10, y0 + bh / 2), text, font=BUBBLE_FONT, fill=(255, 255, 255), anchor="lm")
    return layer


# ---------------------------------------------------------------- cursor


def cursor_sprite() -> Image.Image:
    pts = [(0, 0), (0, 16), (4, 12.5), (7, 19), (9.5, 18), (6.6, 11.6), (11.5, 11.5)]
    big = Image.new("RGBA", (16 * SS, 24 * SS), (0, 0, 0, 0))
    d = ImageDraw.Draw(big)
    p = [((x + 1.5) * SS, (y + 1.5) * SS) for x, y in pts]
    d.polygon(p, fill=(255, 255, 255, 255))
    inner = [((x * 0.8 + 2.3) * SS, (y * 0.8 + 3.1) * SS) for x, y in pts]
    d.polygon(inner, fill=(18, 14, 20, 255))
    return big.resize((16, 24), Image.LANCZOS)


CURSOR = cursor_sprite()


def ripple_layer(x: float, y: float, r: float, alpha: int) -> Image.Image:
    big = Image.new("RGBA", (W * 2, H * 2), (0, 0, 0, 0))
    ImageDraw.Draw(big).ellipse(
        ((x - r) * 2, (y - r) * 2, (x + r) * 2, (y + r) * 2), outline=hexrgb(PROMPT) + (alpha,), width=4
    )
    return big.resize((W, H), Image.LANCZOS)


def look_cell(cx: float, cy: float) -> int | None:
    """The look direction main.js picks for a cursor at (cx, cy), or None."""
    dx, dy = cx - PET_CX, cy - PET_CY
    if math.hypot(dx, dy) <= LOOK_DEAD_ZONE:
        return None
    angle = math.degrees(math.atan2(dx, -dy))
    if angle < 0:
        angle += 360
    return round(angle / 22.5) % 16


def ease(t: float) -> float:
    return 3 * t * t - 2 * t * t * t


# ---------------------------------------------------------------- timeline


class Film:
    """Collects frames. Each frame is described by its parts and rendered later."""

    def __init__(self, pet: Pet):
        self.pet = pet
        self.frames: list[dict] = []
        self.tab = "my-app"
        self.screen = "start"
        self.bubble: str | None = None
        self.cursor: tuple[float, float] | None = None
        self.idle_t = 0  # ms into the idle loop, so idle continues where it was
        self.look: int | None = None  # look cell 0 to 15 while the pet follows the cursor

    def add(self, row: str | int, col: int, ms: int, **extra) -> None:
        self.frames.append(
            dict(
                row=ROW[row] if isinstance(row, str) else row,
                col=col,
                ms=ms,
                tab=self.tab,
                screen=self.screen,
                bubble=self.bubble,
                cursor=self.cursor,
                **extra,
            )
        )

    def cells(self, name: str) -> list[tuple[int, int]]:
        """One loop of a row as main.js plays it: (column, ms) for each cell."""
        loop = list(enumerate(DURATIONS[name]))
        if name == "running" and self.pet.running_pause:
            return loop * TYPING_LOOPS + RUNNING_PAUSE
        return loop

    def play(self, name: str, loops: int = 1, part: slice = slice(None)) -> None:
        """Plays a row `loops` times; `part` picks some of its cells, for a state
        that changes in the middle of a loop or a screen that changes."""
        for _ in range(loops):
            for col, ms in self.cells(name)[part]:
                self.add(name, col, ms)
        self.idle_t = 0

    def idle_frame(self) -> int:
        t = self.idle_t % sum(DURATIONS["idle"])
        for col, ms in enumerate(DURATIONS["idle"]):
            if t < ms:
                return col
            t -= ms
        return 0

    def idle(self, ms: int) -> None:
        """Plays idle for about `ms`, continuing the loop where it left off."""
        end = self.idle_t + ms
        while self.idle_t < end:
            col = self.idle_frame()
            t = self.idle_t % sum(DURATIONS["idle"])
            left = sum(DURATIONS["idle"][: col + 1]) - t
            remaining = end - self.idle_t
            if left > remaining and remaining < 60:
                break  # no frames shorter than 60 ms
            step = min(left, remaining)
            self.add("idle", col, step)
            self.idle_t += step

    def still(self, ms: int, **extra) -> None:
        """One frame of `ms`: the look cell while the pet looks, else idle."""
        if self.look is None:
            self.add("idle", self.idle_frame(), ms, **extra)
            self.idle_t += ms
        else:
            self.add(9 + self.look // 8, self.look % 8, ms, **extra)

    def move(self, to: tuple[float, float], ms: int, step: int = 40) -> None:
        """Moves the cursor in steps; the pet looks at it like a version 2 pet does."""
        start = self.cursor or to
        n = max(1, ms // step)
        for i in range(1, n + 1):
            k = ease(i / n)
            self.cursor = (start[0] + (to[0] - start[0]) * k, start[1] + (to[1] - start[1]) * k)
            look = look_cell(*self.cursor)
            if look is None and self.look is not None:
                self.idle_t = 0  # main.js restarts idle when the look ends
            self.look = look
            self.still(step)

    def click(self) -> None:
        x, y = self.cursor
        for r, a in [(5, 220), (9, 150), (13, 70)]:
            self.still(50, ripple=(x, y, r, a))

    def stop_looking(self, after_ms: int) -> None:
        """The cursor stopped: the pet keeps looking, then eases back to idle."""
        if self.look is not None:
            self.still(after_ms)
            self.look = None
            self.idle_t = 0


def storyboard(pet: Pet) -> Film:
    f = Film(pet)
    # my-app: a session starts.
    f.idle(800)
    f.screen = "ready"
    f.play("waving")  # SessionStart
    f.idle(800)
    # The user sends a prompt; Claude works.
    f.screen = "prompt"
    f.play("jumping")  # UserPromptSubmit
    # Chap types for a while, glances at its work and stops to think.
    f.screen = "reading"
    f.play("running", part=slice(0, 12))
    f.screen = "working"
    f.play("running", part=slice(12, None))
    # Claude asks for permission.
    f.screen = "ask"
    f.bubble = "Needs you · my-app"
    f.play("waiting", 2)  # PermissionRequest
    # The user says yes; Claude works again.
    f.screen = "tests"
    f.bubble = None
    f.play("running", part=slice(0, 6))
    # The turn ends.
    f.screen = "done"
    f.bubble = "Done · my-app"
    f.play("review", 3)  # Stop: 3 loops, then idle with the bubble
    f.idle(600)
    # The cursor comes over; the pet looks at it. A click opens my-app.
    f.cursor = (300, 236)
    f.move((PET_CX + 4, PET_CY - 6), 1000)
    f.idle(200)
    f.click()
    f.bubble = None  # the session was opened, so it is seen
    f.idle(300)
    # The cursor goes to the api tab and clicks it.
    tab_x = TERM_X + TABS[1][1] + TABS[1][2] / 2
    f.move((tab_x + 12, TERM_Y + TAB_H / 2 + 4), 900)
    f.click()
    f.tab, f.screen = "api", "api-start"
    # The cursor stops; the pet keeps looking for 1.2 s, then goes idle.
    f.stop_looking(LOOK_TIMEOUT_MS - 150)
    f.idle(500)
    # api: the user types a prompt (the cursor hides while typing), and the turn fails.
    f.cursor = None
    f.screen = "api-prompt"
    f.play("jumping")  # UserPromptSubmit
    f.screen = "api-work"
    f.play("running", part=slice(0, 12))
    f.screen = "api-fail"
    f.bubble = "Failed · api"
    f.play("failed", 3)  # StopFailure: 3 loops, then idle with the bubble
    f.idle(1100)
    return f


# ---------------------------------------------------------------- render


def render(film: Film, pet: Pet) -> list[Image.Image]:
    base = desktop()
    terms: dict[tuple[str, str], Image.Image] = {}
    bubbles: dict[str, Image.Image] = {}
    out = []
    for fr in film.frames:
        key = (fr["tab"], fr["screen"])
        if key not in terms:
            terms[key] = Image.alpha_composite(base, terminal_layer(*key))
        img = terms[key].copy()
        img.alpha_composite(pet.cell(fr["row"], fr["col"]), (PET_X, PET_Y))
        if fr["bubble"]:
            if fr["bubble"] not in bubbles:
                bubbles[fr["bubble"]] = bubble_layer(pet, fr["bubble"])
            img = Image.alpha_composite(img, bubbles[fr["bubble"]])
        if fr.get("ripple"):
            img = Image.alpha_composite(img, ripple_layer(*fr["ripple"]))
        if fr["cursor"]:
            x, y = fr["cursor"]
            img.alpha_composite(CURSOR, (round(x) - 2, round(y) - 2))
        out.append(img.convert("RGB"))
    return out


def key_colours(pet: Pet) -> list[tuple[int, int, int]]:
    """Colours that must survive quantising exactly: the pet's and the UI's."""
    rgba = pet.atlas.getcolors(maxcolors=1 << 16) or []
    cols = {c[:3] for _, c in rgba if c[3] == 255}
    cols |= {hexrgb(h) for h in (PROMPT, FG, DIM, ASK, OK, ERR)}
    cols |= {TERM_BG, TERM_BAR, TAB_ON, (232, 115, 95), (242, 180, 90), (140, 194, 106), (255, 255, 255)}
    return sorted(cols)


def save_gif(frames: list[Image.Image], durations: list[int], path: Path, keys: list[tuple[int, int, int]]) -> None:
    # One palette for all frames, so the background never flickers: the key
    # colours plus the most common colours of a sample of frames.
    step = max(1, len(frames) // 24)
    sample = frames[::step]
    strip = Image.new("RGB", (W, H * len(sample)))
    for i, fr in enumerate(sample):
        strip.paste(fr, (0, i * H))
    rest = strip.quantize(colors=256 - len(keys), method=Image.Quantize.MEDIANCUT, dither=Image.Dither.NONE)
    flat = rest.getpalette()[: 3 * (256 - len(keys))]
    flat += [v for c in keys for v in c]
    pal = Image.new("P", (1, 1))
    pal.putpalette(flat + [0] * (768 - len(flat)))
    p_frames = [fr.quantize(palette=pal, dither=Image.Dither.NONE) for fr in frames]
    p_frames[0].save(
        path,
        save_all=True,
        append_images=p_frames[1:],
        duration=durations,
        loop=0,
        optimize=False,
        disposal=1,
    )


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--root", default=str(ROOT), help="repository root (default: this script's parent)")
    ap.add_argument("--out", help="output GIF (default: docs/media/demo.gif)")
    ap.add_argument("--frames", help="also write every frame as PNG into this folder")
    args = ap.parse_args()

    root = Path(args.root)
    pet = Pet(root / "pets/chap/spritesheet.webp")
    film = storyboard(pet)
    frames = render(film, pet)
    durations = [fr["ms"] for fr in film.frames]
    out = Path(args.out) if args.out else root / "docs/media/demo.gif"
    out.parent.mkdir(parents=True, exist_ok=True)
    save_gif(frames, durations, out, key_colours(pet))
    if args.frames:
        d = Path(args.frames)
        d.mkdir(parents=True, exist_ok=True)
        for i, fr in enumerate(frames):
            fr.save(d / f"{i:03d}.png")
    total = sum(durations) / 1000
    print(f"{out}: {len(frames)} frames, {total:.1f} s, {out.stat().st_size / 1024:.0f} KB")
    return 0


if __name__ == "__main__":
    sys.exit(main())

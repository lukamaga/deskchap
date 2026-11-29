#!/usr/bin/env python3
"""Draw docs/media/pets.png: every bundled pet in five states, side by side.

    python3 -I tools/make_lineup.py

Reads pets/<id>/spritesheet.webp and needs only Pillow.
"""

from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parent.parent
PETS = [
    ("chap", "Chap", "robot, the default"),
    ("tama", "Tama", "egg"),
    ("pip", "Pip", "coral octopus"),
    ("puff", "Puff", "pufferfish"),
    ("byte", "Byte", "retro computer"),
    ("smoky", "Smoky", "Russian Blue cat"),
]
# (label, row, column) of one cell per state
STATES = [("idle", 0, 0), ("needs you", 6, 2), ("working", 7, 3), ("failed", 5, 3), ("done", 8, 5)]
CELL_W, CELL_H = 192, 208
LEFT, COL, ROW_H, TOP = 170, 200, 230, 50
BG, TITLE, MUTED = (36, 32, 44), (255, 240, 225), (170, 160, 180)


def font(size):
    for path in ("/System/Library/Fonts/SFNS.ttf", "/System/Library/Fonts/Helvetica.ttc", "DejaVuSans.ttf"):
        try:
            return ImageFont.truetype(path, size)
        except OSError:
            continue
    return ImageFont.load_default()


def main():
    big, small = font(22), font(15)
    img = Image.new("RGB", (LEFT + len(STATES) * COL, TOP + len(PETS) * ROW_H), BG)
    d = ImageDraw.Draw(img)
    for j, (label, _, _) in enumerate(STATES):
        d.text((LEFT + j * COL + COL // 2, 24), label, fill=MUTED, font=small, anchor="mm")
    for i, (pid, name, desc) in enumerate(PETS):
        atlas = Image.open(ROOT / "pets" / pid / "spritesheet.webp").convert("RGBA")
        y = TOP + i * ROW_H
        d.text((20, y + 90), name, fill=TITLE, font=big)
        d.text((20, y + 120), desc, fill=MUTED, font=small)
        for j, (_, row, col) in enumerate(STATES):
            cell = atlas.crop((col * CELL_W, row * CELL_H, (col + 1) * CELL_W, (row + 1) * CELL_H))
            img.paste(cell, (LEFT + j * COL + 4, y + 8), cell)
    out = ROOT / "docs" / "media" / "pets.png"
    img.save(out, optimize=True)
    print(out)


if __name__ == "__main__":
    main()

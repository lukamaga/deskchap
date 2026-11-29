# Pets

Deskchap draws pets in the Codex pet format, so a pet made with Create pet in Codex works without changes. This page describes the format as Deskchap reads it, where to put a pet and how to make one.

<p align="center">
  <img src="media/chap-sheet.png" alt="Chap's atlas: 9 animation rows and 2 rows of look directions, 8 cells per row" width="440">
</p>

## Where pets live

Deskchap looks in three places, in this order. When two folders hold a pet with the same `id`, the first one wins.

| Folder | What goes there |
|---|---|
| `~/.deskchap/pets/<id>/` | Your own pets for Deskchap. |
| `~/.codex/pets/<id>/` | Pets made with Create pet in Codex. Deskchap only reads this folder. |
| Bundled with the app | The six shipped pets: Chap, the default, and Tama, Pip, Puff, Byte and Smoky. A copy of each is also built into the app, so they are there even when the bundled folder is missing, as with the Windows exe the plugin downloads. |

The folders are scanned every 15 seconds, so a new pet shows up in the **Pet** menu without a restart. To pick it, choose it in that menu or set `pet` to its id in `/config`. Without a choice, Deskchap takes the first pet in `~/.deskchap/pets`, else the first in `~/.codex/pets`, else Chap.

## A pet folder

```text
~/.deskchap/pets/sprout/
  pet.json
  spritesheet.webp
```

`pet.json`:

```json
{
  "id": "sprout",
  "displayName": "Sprout",
  "description": "A small plant that watches my sessions.",
  "spriteVersionNumber": 2,
  "spritesheetPath": "spritesheet.webp",
  "pixelArt": true
}
```

Every field is optional. `pet.json` may be at most 64 KiB.

| Field | Meaning |
|---|---|
| `id` | The pet's id, used in `/config` and the menu. Default: the folder name. |
| `displayName` | The name in the menu. Default: the id. |
| `description` | A short description. |
| `spriteVersionNumber` | `1` or `2`. Default: `1`. |
| `spritesheetPath` | The sheet, relative to the folder. It must stay inside the folder and end in `.webp` or `.png`. Default: `spritesheet.webp`, else `spritesheet.png`. |
| `pixelArt` | `true` scales the sheet with nearest neighbour, so pixel art stays sharp. Default: `false`, smooth scaling. This field is Deskchap's own. |

## The sprite sheet

The sheet is a grid of cells, 192 x 208 pixels each, 8 columns wide, on a transparent background. Its size depends on the version:

| Version | Rows | Sheet size | Look directions |
|---|---|---|---|
| 1 | 9 | 1536 x 1872 | no |
| 2 | 11 | 1536 x 2288 | yes, rows 9 and 10 |

Deskchap accepts a pet only when `spriteVersionNumber` and the sheet size agree. Sheets larger than 32 MiB are refused. `pet.json` and the sheet must be regular files: a device, a FIFO or a folder is refused, also behind a symlink. A symlink to a regular file works.

### Rows

Each row is one animation. Frames start at the left; cells after the last frame stay empty (except for the optional [pause while working](#a-pause-while-working-optional)).

| Row | Name | Frames | Frame durations (ms) | When Deskchap plays it |
|---|---|---|---|---|
| 0 | `idle` | 6 | 280, 110, 110, 140, 140, 320 | nothing to report; also after `failed` and `review` |
| 1 | `running-right` | 8 | 120 each, last 220 | while you drag the pet to the right |
| 2 | `running-left` | 8 | 120 each, last 220 | while you drag the pet to the left |
| 3 | `waving` | 4 | 140 each, last 280 | once, when a session starts |
| 4 | `jumping` | 5 | 140 each, last 280 | once, when you send a prompt |
| 5 | `failed` | 8 | 140 each, last 240 | 3 loops when a turn fails; 1 loop when a tool call fails |
| 6 | `waiting` | 6 | 150 each, last 260 | loops while a session waits for you |
| 7 | `running` | 6 | 120 each, last 220 | loops while a session works, with an optional pause |
| 8 | `review` | 6 | 150 each, last 280 | 3 loops when a turn is done |
| 9 | look 0 to 7 | 8 | | version 2 only, see below |
| 10 | look 8 to 15 | 8 | | version 2 only, see below |

The durations are fixed by the format; `pet.json` cannot change them. Design each row so its last frame leads back into its first.

### A pause while working (optional)

Deskchap can show a calmer `running` row. Draw two more frames in cells 6 and 7 of row 7, the cells that are empty in the format:

| Cell | Shown for | Idea |
|---|---|---|
| 6 | 1200 ms | a glance at the work, for example eyes up at a screen |
| 7 | 1600 ms | a pause to think, for example a hand on the chin |

When both cells have opaque pixels, Deskchap plays frames 0 to 5 four times, then cell 6, then cell 7, and starts over. Frame 5 should lead into cell 6 and cell 7 back into frame 0, so keep the moves between them small. Without both cells the row loops as before. This is Deskchap's own extension, not part of the Codex format: Codex plays only the usual 6 frames, and its own checks may expect these cells to be empty, so leave them out of a pet you also want to use in Codex. Chap uses it ([`tools/make_chap.py`](../tools/make_chap.py)).

### Look directions (version 2)

Rows 9 and 10 hold 16 frames of the pet looking in 16 directions, clockwise from straight up in steps of 22.5 degrees. Cell `n` is row `9 + n / 8`, column `n mod 8`:

| Cell | Direction | Cell | Direction |
|---|---|---|---|
| 0 | up | 8 | down |
| 2 | up and right | 10 | down and left |
| 4 | right | 12 | left |
| 6 | down and right | 14 | up and left |

Odd cells sit halfway between their neighbours. Directions are as the viewer sees them: cell 4 looks toward the right edge of the screen.

When there is nothing to report (the Idle state), Deskchap picks the cell that points at the cursor. It does not look around while a Done or Failed bubble shows. Within 0.6 x the pet width of the pet's centre it shows `idle` instead, and 1.2 seconds after the cursor stops it goes back to `idle`. Small moves read well: shift the eyes a few pixels and the head a little.

Codex's own checks for version 2 also expect the 7th cell of the `idle` row to hold a neutral frame (a copy of idle frame 0 works). Deskchap does not read that cell, but keep it if you also want to use the pet in Codex.

## Make a pet

**With Codex.** Use Create pet in Codex. Codex saves the pet in `~/.codex/pets/<id>/`, and Deskchap picks it up from there within 15 seconds.

**By hand or with a script.**

1. Draw each frame in a 192 x 208 cell. Keep the feet on the same line in every row except `jumping`, so the pet does not wobble when the state changes.
2. Put the frames into one sheet with the rows above, save it as WebP (lossless) or PNG with transparency.
3. Write `pet.json` next to it and copy the folder to `~/.deskchap/pets/`.

[`tools/make_tama.py`](../tools/make_tama.py) is a worked example (so are `make_pip.py`, `make_puff.py`, `make_byte.py` and `make_smoky.py`): it draws Tama on a 48 x 52 grid, scales every frame 4 times with nearest neighbour, builds the version 2 sheet and checks that no frame leaves its cell.

**When a pet does not show up.** Check that the sheet size matches the version, that the extension is `.webp` or `.png`, that `spritesheetPath` is a plain relative path (no `..`, no leading `/` or `./`), and that `pet.json` is at most 64 KiB. On macOS, quit Deskchap and start it from a terminal to see why a pet was skipped:

```sh
~/Applications/Deskchap.app/Contents/MacOS/Deskchap
# deskchap: skipping pet /Users/me/.deskchap/pets/sprout: sprite sheet is 1536x1872, version 2 needs 1536x2288
```

## Licensing

- Use only art you made or have the rights to use and share.
- Do not redistribute the built-in pets that come with Codex, for example in a pet collection or next to your own pet. They belong to OpenAI.
- Tama, Pip, Puff, Byte and Smoky are under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/legalcode) from version 1.0.0 ([pets/tama](../pets/tama/LICENSE.md), [pets/pip](../pets/pip/LICENSE.md), [pets/puff](../pets/puff/LICENSE.md), [pets/byte](../pets/byte/LICENSE.md), [pets/smoky](../pets/smoky/LICENSE.md)). You can use them as a base for your own pet, also commercially, without asking, if you credit Lukash Magalinski and Deskchap and say what you changed. Copies published before version 1.0.0 stay under CC0 1.0.
- Chap is under [CC BY-NC-ND 4.0](../pets/chap/LICENSE.md), and so is `tools/make_chap.py`, which holds its pixel art as code. You can share them unchanged with credit, but not commercially, and you cannot share a pet or a script based on them.
- When you share a pet, add a license file to its folder.

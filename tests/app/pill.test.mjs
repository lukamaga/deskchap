// Where the hover pill goes near the screen edges (app/src/pill.js).
// Run: node --test tests/app/pill.test.mjs
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import vm from "node:vm";

// pill.js is a plain browser script: run it the way the pet window does.
const context = { module: { exports: {} } };
vm.runInNewContext(readFileSync(new URL("../../app/src/pill.js", import.meta.url), "utf8"), context);
const { placePill, PILL } = context.module.exports;

// A 120 px pet in its 220 x 258 window, like geometry.rs makes it, and the pill.
const win = { w: 220, h: 258 };
const pet = { x: 58, y: 80, w: 104, h: 124 };
const bubble = { x: 55, y: 59, w: 110, h: 23 };
const bar = { w: 70, h: 36 };
// The work area far around the window: nothing near.
const open = { left: -1000, top: -1000, right: 1000, bottom: 1000 };

// Plain objects of this context, so deepEqual compares values only.
function place(over) {
  return JSON.parse(JSON.stringify(placePill({ win, pet, bubble: null, bar, edges: open, ...over })));
}

test("in the open the pill sits under the pet, centred", () => {
  const p = place();
  assert.equal(p.above, false);
  assert.equal(p.top, pet.y + pet.h + PILL.gap);
  assert.equal(p.x, (win.w - bar.w) / 2);
  // Its hit rect starts at the pet, so the cursor can cross the gap.
  assert.deepEqual(p.rect, { x: p.x, y: pet.y + pet.h, w: bar.w, h: PILL.gap + bar.h });
  assert.deepEqual(place({ edges: null }), p, "no work area known yet: the same");
});

test("at the bottom edge it goes right above the pet", () => {
  const p = place({ edges: { ...open, bottom: 230 } });
  assert.equal(p.above, true);
  assert.equal(p.top + bar.h, pet.y - PILL.gap, "as close as it sits under the pet");
  assert.deepEqual(p.rect, { x: p.x, y: p.top, w: bar.w, h: pet.y - p.top });
  // Just fits under the pet: it stays there.
  assert.equal(place({ edges: { ...open, bottom: pet.y + pet.h + PILL.gap + bar.h } }).above, false);
});

test("above the pet it goes above the bubble, which does not move", () => {
  const p = place({ bubble, edges: { ...open, bottom: 230 } });
  assert.equal(p.above, true);
  assert.equal(p.top + bar.h, bubble.y - PILL.bubbleGap);
  assert.ok(p.top >= 0, "inside the window");
  // Its hit rect reaches down to the pet, over the bubble's height.
  assert.equal(p.rect.y + p.rect.h, pet.y);
  // The bubble goes: only the pill moves, down to the pet.
  assert.equal(place({ edges: { ...open, bottom: 230 } }).top, pet.y - PILL.gap - bar.h);
});

test("at the right edge it slides left, at the left edge right", () => {
  const right = place({ edges: { ...open, right: 150 } });
  assert.equal(right.x + bar.w, 150 - PILL.margin);
  assert.equal(right.above, false);
  const left = place({ edges: { ...open, left: 120 } });
  assert.equal(left.x, 120 + PILL.margin);
  assert.equal(left.rect.x, left.x);
});

test("in the bottom right corner both happen", () => {
  const p = place({ bubble, edges: { ...open, right: 140, bottom: 220 } });
  assert.equal(p.above, true);
  assert.equal(p.x + bar.w, 140 - PILL.margin);
  assert.equal(p.top + bar.h, bubble.y - PILL.bubbleGap);
});

test("at the top edge nothing changes", () => {
  assert.deepEqual(place({ edges: { ...open, top: 60 } }), place());
});

test("it never leaves the window", () => {
  // The pet dragged far past the right edge: the pill stays at the window's left side.
  assert.equal(place({ edges: { ...open, right: 40 } }).x, 0);
  assert.equal(place({ edges: { ...open, left: 200 } }).x, win.w - bar.w);
  // No room above inside the window: it stops at the window's top.
  assert.equal(place({ bubble: { ...bubble, y: 10 }, edges: { ...open, bottom: 230 } }).top, 0);
});

// ---- Every screen layout ------------------------------------------------------
//
// The app gets the work area from the system (Tauri's Monitor::work_area:
// NSScreen.visibleFrame on macOS, rcWork of GetMonitorInfoW on Windows, both
// in physical pixels) and geometry.rs edges() turns it into the window's
// logical pixels. These cases make up such work areas for every taskbar and
// Dock side, the usual scales and monitors left of or above the main one, put
// the pet at every edge, and check the pill's place against them.

const CASES = JSON.parse(readFileSync(new URL("./edges-cases.json", import.meta.url), "utf8"));

/** geometry.rs edges(): the work area in the window's logical pixels. */
function edgesOf([wx, wy], scale, [x, y, w, h]) {
  const at = (v) => Math.round(v * 100) / 100;
  return { left: at((x - wx) / scale), top: at((y - wy) / scale), right: at((x + w - wx) / scale), bottom: at((y + h - wy) / scale) };
}

test("the work area is worked out as geometry.rs does", () => {
  for (const c of CASES) assert.deepEqual(edgesOf(c.window, c.scale, c.work), c.edges, c.name);
});

const BAR = { w: 70, h: 36 }; // the pill: two 33 px buttons, a divider and its border
const BUBBLE_W = 130;
const ROOM = 36 + 40; // geometry.rs: PILL_ABOVE_SPACE + BUBBLE_SPACE
const BAR_SPACE = 52;

/** The pet window of a pet `size` wide, as geometry.rs and main.js lay it out. */
function petWindow(size) {
  const petH = (size * 208) / 192;
  const win = { w: Math.max(size, 220), h: ROOM + petH + BAR_SPACE };
  const sprite = { x: (win.w - size) / 2, y: ROOM, w: size, h: petH };
  const pet = { x: sprite.x - 4, y: sprite.y - 4, w: size + 8, h: petH + 8 }; // petRect: the sprite plus 4
  const bh = 23;
  const bubble = { x: (win.w - BUBBLE_W) / 2, y: Math.max(2, Math.round(pet.y + 2 - bh)), w: BUBBLE_W, h: bh };
  return { win, sprite, pet, bubble };
}

/** Work areas in physical pixels for a monitor at `origin` of `size` logical pixels. */
function windowsLayouts() {
  const out = [];
  for (const scale of [1, 1.25, 1.5, 2]) {
    const W = 1920 * scale, H = 1080 * scale, t = Math.round(48 * scale);
    const monitors = { main: [0, 0], left: [-W, 0], above: [0, -H], "right, lower": [1920, 300] };
    for (const [where, [mx, my]] of Object.entries(monitors)) {
      const taskbars = {
        bottom: [mx, my, W, H - t],
        top: [mx, my + t, W, H - t],
        left: [mx + t, my, W - t, H],
        right: [mx, my, W - t, H],
        "auto-hidden": [mx, my, W, H],
      };
      for (const [bar, work] of Object.entries(taskbars)) {
        out.push({ name: `Windows ${scale * 100}%, ${where} monitor, taskbar ${bar}`, scale, work, os: "windows" });
      }
    }
  }
  return out;
}

function macLayouts() {
  const out = [];
  for (const scale of [1, 2]) {
    for (const [wPt, hPt] of [[1512, 982], [1920, 1080]]) {
      for (const [menu, mh] of Object.entries({ "menu bar": 24, "notch menu bar": 38, "hidden menu bar": 0 })) {
        const docks = {
          "Dock bottom": [0, 0, 0, 70],
          "Dock left": [70, 0, 0, 0],
          "Dock right": [0, 0, 70, 0],
          "Dock hidden": [0, 0, 0, 4],
          "no Dock reserve": [0, 0, 0, 0],
        };
        for (const [dock, [l, , r, b]] of Object.entries(docks)) {
          // Tauri's macOS work_area: the visible frame, y from the top, times the scale.
          const work = [l * scale, mh * scale, (wPt - l - r) * scale, (hPt - mh - b) * scale];
          out.push({ name: `macOS ${scale}x ${wPt}x${hPt}, ${menu}, ${dock}`, scale, work, os: "macos" });
        }
      }
    }
  }
  return out;
}

/**
 * Pet positions: its sprite at every edge and corner of the work area, and
 * its centre on each edge (half over it, as far as a pet you still see goes).
 * On macOS a drag keeps the bubble's space under the menu bar (drag.rs), so
 * the highest pet there has its top 40 px under the work area's top.
 */
function positions(work, sprite, os) {
  const [wl, wt, ww, wh] = work; // logical
  const left = wl, right = wl + ww - sprite.w, top = os === "macos" ? wt + 40 : wt, bottom = wt + wh - sprite.h;
  const midX = wl + (ww - sprite.w) / 2, midY = wt + (wh - sprite.h) / 2;
  const half = { l: wl - sprite.w / 2, r: wl + ww - sprite.w / 2, t: os === "macos" ? top : wt - sprite.h / 2, b: wt + wh - sprite.h / 2 };
  return {
    middle: [midX, midY], top: [midX, top], bottom: [midX, bottom], left: [left, midY], right: [right, midY],
    "top left": [left, top], "top right": [right, top], "bottom left": [left, bottom], "bottom right": [right, bottom],
    "half over the left": [half.l, midY], "half over the right": [half.r, midY],
    "half over the top": [midX, half.t], "half over the bottom": [midX, half.b],
    "half over the bottom right corner": [half.r, half.b],
  };
}

function overlaps(a, b) {
  return a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
}

test("on every layout the pill stays fully on the work area, next to the pet", () => {
  let checked = 0;
  for (const layout of [...windowsLayouts(), ...macLayouts()]) {
    const s = layout.scale;
    const logicalWork = layout.work.map((v) => v / s);
    for (const size of [64, 120, 256]) {
      const { win, sprite, pet, bubble } = petWindow(size);
      for (const [where, [sx, sy]] of Object.entries(positions(logicalWork, sprite, layout.os))) {
        // The window's top-left corner in physical pixels, from where its sprite is.
        const windowPhys = [Math.round((sx - sprite.x) * s), Math.round((sy - sprite.y) * s)];
        const edges = edgesOf(windowPhys, s, layout.work);
        for (const withBubble of [false, true]) {
          const name = `${layout.name}, pet ${size} at the ${where}${withBubble ? ", bubble" : ""}`;
          const b = withBubble ? { ...bubble } : null;
          const p = JSON.parse(JSON.stringify(placePill({ win, pet, bubble: b, bar: BAR, edges })));
          const box = { x: p.x, y: p.top, w: BAR.w, h: BAR.h };
          // Fully on the work area, and inside the window.
          assert.ok(box.x >= edges.left && box.x + box.w <= edges.right, `${name}: x ${box.x} in ${edges.left}..${edges.right}`);
          assert.ok(box.y >= edges.top && box.y + box.h <= edges.bottom, `${name}: y ${box.y} in ${edges.top}..${edges.bottom}`);
          assert.ok(box.x >= 0 && box.x + box.w <= win.w && box.y >= 0 && box.y + box.h <= win.h, `${name}: in the window`);
          // Never over the pet or the bubble, and the bubble is where it was.
          assert.ok(!overlaps(box, pet), `${name}: over the pet`);
          if (b) assert.ok(!overlaps(box, b), `${name}: over the bubble`);
          if (b) assert.deepEqual(b, bubble, `${name}: the bubble moved`);
          // Right next to the pet: under it, or above it (and above the bubble).
          if (p.above) assert.equal(box.y + box.h, b ? b.y - PILL.bubbleGap : Math.round(pet.y) - PILL.gap, name);
          else assert.equal(box.y, Math.round(pet.y + pet.h + PILL.gap), name);
          checked += 1;
        }
      }
    }
  }
  assert.ok(checked > 5000, `${checked} cases`);
});

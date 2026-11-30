// Where the hover pill goes. Pure, so tests/app/pill.test.mjs can check it.
// All values are logical pixels relative to the pet window's top-left corner.
"use strict";

const PILL = {
  gap: 2, // between the pet rect (the sprite plus 4 px) and the pill
  shadow: 10, // room under the pill for its shadow
  bubbleGap: 6, // between the pill and the bubble when the pill is above it
  margin: 8, // from the edges of the work area
};

/**
 * The pill's place: under the pet, or above it (above the bubble when one
 * shows) when under the pet it would not be fully inside the work area and
 * above it would; and slid sideways to stay `margin` inside the work area, as
 * far as the window allows. The work area is the screen minus the taskbar,
 * the Dock or the menu bar, on any side. The bubble never moves.
 *
 * @param {object} p
 * @param {{w: number, h: number}} p.win the window size
 * @param {{x: number, y: number, w: number, h: number}} p.pet the pet rect
 * @param {{x: number, y: number, w: number, h: number} | null} p.bubble the bubble, when it shows
 * @param {{w: number, h: number}} p.bar the pill size
 * @param {{left: number, top: number, right: number, bottom: number} | null} p.edges the work area
 * @returns {{x: number, top: number, above: boolean, rect: {x: number, y: number, w: number, h: number}}}
 *   `rect` is the pill's hit rect, with the gap to the pet, so the cursor can cross it.
 */
function placePill({ win, pet, bubble, bar, edges }) {
  const below = Math.round(Math.min(pet.y + pet.h + PILL.gap, win.h - bar.h - PILL.shadow));
  const over = Math.max(0, Math.round((bubble ? bubble.y - PILL.bubbleGap : pet.y - PILL.gap) - bar.h));
  // How much of the pill's height a top would leave inside the work area.
  const inside = (top) =>
    edges ? Math.max(0, Math.min(top + bar.h, edges.bottom) - Math.max(top, edges.top)) : bar.h;
  // Under the pet unless it does not fit there and fits better above.
  const above = inside(below) < bar.h && inside(over) > inside(below);
  const top = above ? over : below;
  let x = (win.w - bar.w) / 2;
  if (edges) {
    const lo = edges.left + PILL.margin;
    const hi = edges.right - PILL.margin - bar.w;
    x = Math.min(Math.max(x, lo), hi);
  }
  x = Math.round(Math.min(Math.max(x, 0), win.w - bar.w));
  let rect;
  if (above) {
    rect = { x, y: top, w: bar.w, h: Math.max(bar.h, Math.round(pet.y) - top) };
  } else {
    const from = Math.min(top, pet.y + pet.h);
    rect = { x, y: from, w: bar.w, h: top + bar.h - from };
  }
  return { x, top, above, rect };
}

if (typeof module === "object" && module.exports) module.exports = { placePill, PILL };

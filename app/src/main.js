// Tamagent pet window: sprite renderer, bubble, click, drag and look directions.
// The Rust side owns the state; this file only draws it.
"use strict";

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const appWindow = window.__TAURI__.window.getCurrentWindow();

const CELL_W = 192;
const CELL_H = 208;
const ROW = {
  idle: 0,
  "running-right": 1,
  "running-left": 2,
  waving: 3,
  jumping: 4,
  failed: 5,
  waiting: 6,
  running: 7,
  review: 8,
};
const FRAMES = [6, 8, 8, 4, 5, 8, 6, 6, 6];

/** `n` frames of `ms`, the last one `last` ms. */
function each(n, ms, last) {
  const a = new Array(n).fill(ms);
  a[n - 1] = last;
  return a;
}

const DURATIONS = {
  idle: [280, 110, 110, 140, 140, 320],
  "running-right": each(8, 120, 220),
  "running-left": each(8, 120, 220),
  waving: each(4, 140, 280),
  jumping: each(5, 140, 280),
  failed: each(8, 140, 240),
  waiting: each(6, 150, 260),
  running: each(6, 120, 220),
  review: each(6, 150, 280),
};

// Base states from Rust and how many loops they play before the pet goes idle.
const BASE_LOOPS = { idle: Infinity, waiting: Infinity, running: Infinity, failed: 3, review: 3 };
const LOOK_DEAD_ZONE = 0.6; // times the pet width, around the pet centre
const LOOK_TIMEOUT_MS = 1200;
const DRAG_THRESHOLD_PX = 4;

const petEl = document.getElementById("pet");
const bubbleEl = document.getElementById("bubble");
const bubbleTextEl = bubbleEl.querySelector(".text");
const bubbleCountEl = bubbleEl.querySelector(".count");
const reducedQuery = window.matchMedia("(prefers-reduced-motion: reduce)");

const view = { pet: null, size: 120, bbox: null };
const state = {
  base: "idle",
  token: 0,
  baseDone: false, // failed/review finished their loops
  oneshot: null,
  drag: null,
  look: null,
  lookTimer: 0,
  systemReduced: false,
};
const anim = { name: null, kind: null, frame: 0, loops: 0, timer: 0 };

function reduced() {
  return reducedQuery.matches || state.systemReduced;
}

function petHeight() {
  return (view.size * CELL_H) / CELL_W;
}

function draw(row, col) {
  petEl.style.backgroundPosition = `${-col * view.size}px ${-row * petHeight()}px`;
}

// ---- Animation -----------------------------------------------------------

function play(name, kind, loops) {
  clearTimeout(anim.timer);
  Object.assign(anim, { name, kind, frame: 0, loops });
  draw(ROW[name], 0);
  schedule();
}

function schedule() {
  const d = DURATIONS[anim.name];
  // Reduced motion: hold the first frame for the length of one loop.
  const ms = reduced() ? d.reduce((a, b) => a + b, 0) : d[anim.frame];
  anim.timer = setTimeout(step, ms);
}

function step() {
  const n = FRAMES[ROW[anim.name]];
  anim.frame = reduced() ? n : anim.frame + 1;
  if (anim.frame >= n) {
    anim.frame = 0;
    anim.loops -= 1;
    if (anim.loops <= 0) {
      finished();
      return;
    }
  }
  draw(ROW[anim.name], anim.frame);
  schedule();
}

function finished() {
  if (anim.kind === "oneshot") state.oneshot = null;
  if (anim.kind === "base") state.baseDone = true;
  anim.name = null;
  update();
}

/** What should play now: drag, then one-shot, then the base state. */
function target() {
  if (state.drag && !reduced()) return { name: state.drag, kind: "drag", loops: Infinity };
  if (state.oneshot) return { name: state.oneshot, kind: "oneshot", loops: 1 };
  const name = state.baseDone ? "idle" : state.base;
  return { name, kind: "base", loops: state.baseDone ? Infinity : BASE_LOOPS[name] };
}

function update() {
  if (!view.pet) return;
  const t = target();
  if (t.name === "idle" && t.kind === "base" && state.look !== null && view.pet.version === 2) {
    clearTimeout(anim.timer);
    Object.assign(anim, { name: "look", kind: "look" });
    draw(9 + Math.floor(state.look / 8), state.look % 8);
    return;
  }
  if (anim.name === t.name && anim.kind === t.kind) return; // already playing
  play(t.name, t.kind, t.loops);
}

function restart() {
  anim.name = null;
  update();
}

// ---- State from Rust -----------------------------------------------------

function applyState(p) {
  const base = p.state in BASE_LOOPS ? p.state : "idle";
  const changed = base !== state.base || p.token !== state.token;
  state.base = base;
  state.token = p.token;
  setBubble(p.bubble);
  if (changed) {
    state.baseDone = false;
    if (anim.kind === "base") anim.name = null;
  }
  update();
}

function setBubble(text) {
  if (!text) {
    bubbleEl.hidden = true;
  } else {
    // Keep the "+N" count visible when a long name is cut.
    const m = /^(.*?)( \+\d+)?$/.exec(text);
    bubbleTextEl.textContent = m[1];
    bubbleCountEl.textContent = m[2] ? m[2].trim() : "";
    bubbleEl.hidden = false;
  }
  layout();
}

// ---- Layout and hit rects ------------------------------------------------

/** Window-relative rect of the visible sprite pixels, with a small margin. */
function petRect() {
  const w = view.size;
  const h = petHeight();
  const left = (window.innerWidth - w) / 2;
  const top = window.innerHeight - h;
  const b = view.bbox || { x: 0, y: 0, w: CELL_W, h: CELL_H };
  const s = w / CELL_W;
  const pad = 4;
  return { x: left + b.x * s - pad, y: top + b.y * s - pad, w: b.w * s + 2 * pad, h: b.h * s + 2 * pad };
}

function layout() {
  const pr = petRect();
  const rects = [pr];
  if (!bubbleEl.hidden) {
    // Layout box, not getBoundingClientRect: the entry animation moves the pill a little.
    const w = bubbleEl.offsetWidth;
    const h = bubbleEl.offsetHeight;
    const top = Math.max(2, Math.round(pr.y + 2 - h));
    bubbleEl.style.top = `${top}px`;
    rects.push({ x: (window.innerWidth - w) / 2, y: top, w, h });
  }
  if (view.pet) invoke("set_hit_rects", { rects }).catch(() => {});
}

/**
 * Union of the opaque pixels of all cells, in cell coordinates. Used so clicks on
 * the transparent margin of a cell go through to the app underneath.
 */
function opaqueBox(img) {
  try {
    const c = document.createElement("canvas");
    c.width = img.naturalWidth;
    c.height = img.naturalHeight;
    const g = c.getContext("2d", { willReadFrequently: true });
    g.drawImage(img, 0, 0);
    const data = g.getImageData(0, 0, c.width, c.height).data;
    let minX = CELL_W, minY = CELL_H, maxX = -1, maxY = -1;
    for (let y = 0; y < c.height; y++) {
      const cy = y % CELL_H;
      const rowStart = y * c.width * 4;
      for (let x = 0; x < c.width; x++) {
        if (data[rowStart + x * 4 + 3] > 24) {
          const cx = x % CELL_W;
          if (cx < minX) minX = cx;
          if (cx > maxX) maxX = cx;
          if (cy < minY) minY = cy;
          if (cy > maxY) maxY = cy;
        }
      }
    }
    return maxX < 0 ? null : { x: minX, y: minY, w: maxX - minX + 1, h: maxY - minY + 1 };
  } catch (e) {
    return null;
  }
}

async function loadPet() {
  const info = await invoke("get_pet").catch(() => null);
  if (!info) {
    view.pet = null;
    petEl.style.backgroundImage = "none";
    return;
  }
  const img = new Image();
  img.src = info.atlas;
  await img.decode().catch(() => {});
  view.pet = info.pet;
  view.size = info.size;
  view.bbox = opaqueBox(img);
  const root = document.documentElement.style;
  root.setProperty("--pet-w", `${view.size}px`);
  root.setProperty("--pet-h", `${petHeight()}px`);
  root.setProperty("--rows-pct", `${info.pet.rows * 100}%`);
  petEl.style.backgroundImage = `url("${info.atlas}")`;
  petEl.classList.toggle("pixel", !!info.pet.pixelArt);
  petEl.setAttribute("aria-label", info.pet.displayName);
  restart();
  layout();
}

// ---- Look directions (version 2 pets) ------------------------------------

function onCursor({ x, y }) {
  if (!view.pet || view.pet.version !== 2) return;
  const dx = x - window.innerWidth / 2;
  const dy = y - (window.innerHeight - petHeight() / 2);
  let look = null;
  if (Math.hypot(dx, dy) > LOOK_DEAD_ZONE * view.size) {
    let angle = (Math.atan2(dx, -dy) * 180) / Math.PI; // from up, clockwise
    if (angle < 0) angle += 360;
    look = Math.round(angle / 22.5) % 16;
  }
  clearTimeout(state.lookTimer);
  state.lookTimer = setTimeout(() => {
    state.look = null;
    update();
  }, LOOK_TIMEOUT_MS);
  if (look !== state.look) {
    state.look = look;
    update();
  }
}

// ---- Pointer: click, drag, menu -------------------------------------------

let press = null;

function onPointerDown(e) {
  if (e.button !== 0) return;
  press = { x: e.screenX, y: e.screenY, dragging: false };
}

window.addEventListener("pointermove", (e) => {
  if (!press || press.dragging) return;
  if (e.buttons === 0) {
    press = null; // the button went up somewhere we did not see
    return;
  }
  if (Math.hypot(e.screenX - press.x, e.screenY - press.y) > DRAG_THRESHOLD_PX) {
    press.dragging = true;
    appWindow.startDragging().catch(() => {});
  }
});

window.addEventListener("pointerup", (e) => {
  if (e.button !== 0 || !press) return;
  const wasDrag = press.dragging;
  press = null;
  if (!wasDrag) invoke("open_top_session").catch(() => {});
});

petEl.addEventListener("pointerdown", onPointerDown);
bubbleEl.addEventListener("pointerdown", onPointerDown);

document.addEventListener("contextmenu", (e) => {
  e.preventDefault();
  press = null;
  invoke("show_menu").catch(() => {});
});

// ---- Start ----------------------------------------------------------------

async function init() {
  await listen("pet-state", (e) => applyState(e.payload));
  await listen("oneshot", (e) => {
    if (!(e.payload in ROW)) return;
    state.oneshot = e.payload;
    if (anim.kind === "oneshot") anim.name = null;
    update();
  });
  await listen("pet-changed", () => loadPet());
  await listen("size-changed", (e) => {
    view.size = e.payload;
    const root = document.documentElement.style;
    root.setProperty("--pet-w", `${view.size}px`);
    root.setProperty("--pet-h", `${petHeight()}px`);
    restart();
    layout();
  });
  await listen("cursor", (e) => onCursor(e.payload));
  await listen("drag-move", (e) => {
    state.drag = e.payload === "left" ? "running-left" : "running-right";
    update();
  });
  await listen("drag-end", () => {
    state.drag = null;
    update();
  });
  await listen("reduced-motion", (e) => {
    state.systemReduced = !!e.payload;
    restart();
  });
  reducedQuery.addEventListener("change", restart);
  window.addEventListener("resize", layout);

  await loadPet();
  const s = await invoke("get_state");
  state.systemReduced = !!s.reducedMotion;
  applyState(s.pet);
}

init();

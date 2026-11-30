// Deskchap pet window: sprite renderer, bubble, hover pill, click, drag and look directions.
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

// Deskchap's own addition to the format: a pet that draws cells 6 and 7 of the
// running row types for 4 loops, then glances at its work (cell 6) and stops to
// think (cell 7). Other pets loop the 6 frames.
const TYPING_LOOPS = 4;
const RUNNING_PAUSE = [
  [6, 1200],
  [7, 1600],
];

// Base states from Rust and how many loops they play before the pet goes idle.
const BASE_LOOPS = {
  idle: Infinity,
  waiting: Infinity,
  stuck: Infinity,
  running: Infinity,
  reviewing: Infinity,
  failed: 3,
  review: 3,
};
// Base states drawn with another state's row.
const BASE_ROW = { stuck: "waiting", reviewing: "review" };
const LOOK_DEAD_ZONE = 0.6; // times the pet width, around the pet centre
const LOOK_TIMEOUT_MS = 1200;
const DRAG_THRESHOLD_PX = 4;
const BAR_HIDE_MS = 1200; // the pill fades out this long after the cursor left
const BAR_FADE_MS = 120;
const BAR_SWAP_MS = 100; // the fade out before the pill moves across the pet
const COMPOSE_GAP_PX = 6; // GAP in compose.rs: a panel above the pet ends this far above `top`
// macOS: the app drags the window itself (drag.rs), so the pet reaches the top of the screen.
const MAC = /Mac/.test(navigator.platform);

const petEl = document.getElementById("pet");
const bubbleEl = document.getElementById("bubble");
const bubbleTextEl = bubbleEl.querySelector(".text");
const bubbleCountEl = bubbleEl.querySelector(".count");
const barEl = document.getElementById("bar");
const barButtons = [...barEl.querySelectorAll("button")];
const reducedQuery = window.matchMedia("(prefers-reduced-motion: reduce)");

const view = { pet: null, size: 120, bbox: null, barSpace: 52, runningPause: false };
const state = {
  base: "idle",
  token: 0,
  baseDone: false, // failed/review finished their loops
  oneshot: null,
  drag: null,
  look: null,
  lookTimer: 0,
  systemReduced: false,
  composing: false, // the compose window is open
  hidden: false, // the app hid the window
  edges: null, // the work area from Rust, window-relative, so the pill stays on screen
};
const anim = { name: null, kind: null, cells: [], frame: 0, loops: 0, timer: 0 };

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

/** One loop of a row: [column, ms] for each cell it shows. */
function cells(name) {
  const loop = DURATIONS[name].map((ms, col) => [col, ms]);
  if (name !== "running" || !view.runningPause || reduced()) return loop;
  return [...Array(TYPING_LOOPS).fill(loop).flat(), ...RUNNING_PAUSE];
}

function play(name, kind, loops) {
  clearTimeout(anim.timer);
  Object.assign(anim, { name, kind, cells: cells(name), frame: 0, loops });
  draw(ROW[name], 0);
  schedule();
}

/** No animation timers while nobody can see the pet. */
function paused() {
  return state.hidden || document.hidden;
}

function schedule() {
  if (paused()) return;
  // Reduced motion: hold the first frame for the length of one loop.
  const ms = reduced() ? anim.cells.reduce((sum, [, t]) => sum + t, 0) : anim.cells[anim.frame][1];
  anim.timer = setTimeout(step, ms);
}

function step() {
  const n = anim.cells.length;
  anim.frame = reduced() ? n : anim.frame + 1;
  if (anim.frame >= n) {
    anim.frame = 0;
    anim.loops -= 1;
    if (anim.loops <= 0) {
      finished();
      return;
    }
  }
  draw(ROW[anim.name], anim.cells[anim.frame][0]);
  schedule();
}

function onVisibility() {
  if (paused()) {
    clearTimeout(anim.timer);
    anim.timer = 0;
  } else if (!anim.timer) {
    restart();
  }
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
  if (state.baseDone) return { name: "idle", kind: "base", loops: Infinity };
  return { name: BASE_ROW[state.base] || state.base, kind: "base", loops: BASE_LOOPS[state.base] };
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
  const top = window.innerHeight - view.barSpace - h;
  const b = view.bbox || { x: 0, y: 0, w: CELL_W, h: CELL_H };
  const s = w / CELL_W;
  const pad = 4;
  return { x: left + b.x * s - pad, y: top + b.y * s - pad, w: b.w * s + 2 * pad, h: b.h * s + 2 * pad };
}

/** Window-relative rect of the bubble, just above the pet rect. */
function bubbleRect() {
  // Layout box, not getBoundingClientRect: the entry animation moves the bubble a little.
  const w = bubbleEl.offsetWidth;
  const h = bubbleEl.offsetHeight;
  return { x: (window.innerWidth - w) / 2, y: Math.max(2, Math.round(petRect().y + 2 - h)), w, h };
}

/** The pill's place (pill.js): under the pet, or above it at the bottom of the screen. */
function barPlace() {
  return placePill({
    win: { w: window.innerWidth, h: window.innerHeight },
    pet: petRect(),
    bubble: bubbleEl.hidden ? null : bubbleRect(),
    bar: { w: barEl.offsetWidth, h: barEl.offsetHeight },
    edges: state.edges,
  });
}

function layout() {
  const rects = [petRect()];
  if (!bubbleEl.hidden) {
    const b = bubbleRect();
    bubbleEl.style.top = `${b.y}px`;
    rects.push(b);
  }
  if (!barEl.hidden) {
    const p = barPlace();
    moveBar(p);
    rects.push(p.rect);
  }
  if (view.pet) invoke("set_hit_rects", { rects }).catch(() => {});
}

/** The atlas's pixels (ImageData), or null when the webview cannot read them. */
function atlasPixels(img) {
  try {
    const c = document.createElement("canvas");
    c.width = img.naturalWidth;
    c.height = img.naturalHeight;
    const g = c.getContext("2d", { willReadFrequently: true });
    g.drawImage(img, 0, 0);
    return g.getImageData(0, 0, c.width, c.height);
  } catch (e) {
    return null;
  }
}

/**
 * Union of the opaque pixels of all cells, in cell coordinates. Used so clicks on
 * the transparent margin of a cell go through to the app underneath.
 */
function opaqueBox({ data, width, height }) {
  let minX = CELL_W, minY = CELL_H, maxX = -1, maxY = -1;
  for (let y = 0; y < height; y++) {
    const cy = y % CELL_H;
    const rowStart = y * width * 4;
    for (let x = 0; x < width; x++) {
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
}

/** Whether a cell of the atlas has any opaque pixel. */
function drawn({ data, width, height }, row, col) {
  for (let y = row * CELL_H; y < Math.min((row + 1) * CELL_H, height); y++) {
    for (let x = col * CELL_W; x < Math.min((col + 1) * CELL_W, width); x++) {
      if (data[(y * width + x) * 4 + 3] > 24) return true;
    }
  }
  return false;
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
  const pixels = atlasPixels(img);
  view.bbox = pixels && opaqueBox(pixels);
  view.runningPause = !!pixels && RUNNING_PAUSE.every(([col]) => drawn(pixels, ROW.running, col));
  const root = document.documentElement.style;
  root.setProperty("--pet-w", `${view.size}px`);
  root.setProperty("--pet-h", `${petHeight()}px`);
  root.setProperty("--rows-pct", `${info.pet.rows * 100}%`);
  view.barSpace = info.barSpace ?? view.barSpace;
  root.setProperty("--bar-space", `${view.barSpace}px`);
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
  const dy = y - (window.innerHeight - view.barSpace - petHeight() / 2);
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

// ---- Hover pill: Write and Speak ---------------------------------------------

let barTimer = 0;
let barLeaving = false;
let barAt = null; // where the pill was put last ({x, top, above}), null while it is hidden
let barSwap = 0;

function setBarPos({ x, top }) {
  barEl.style.left = `${x}px`;
  barEl.style.top = `${top}px`;
}

/** Puts the pill somewhere without a transition. */
function jumpBar(at) {
  barEl.style.transition = "none";
  setBarPos(at);
  void barEl.offsetWidth; // apply it before the transition comes back
  barEl.style.transition = "";
}

/**
 * Puts the pill at `p`: right there when it just showed or with reduced motion,
 * else a short slide, or, from under the pet to above it and back, a fade out
 * and a fade in at the new place with a small drift towards it.
 */
function moveBar(p) {
  const was = barAt;
  barAt = { x: p.x, top: p.top, above: p.above };
  if (was && was.x === p.x && was.top === p.top && was.above === p.above) return;
  if (!was || reduced()) {
    clearTimeout(barSwap);
    barEl.classList.remove("swap", "drift-up", "drift-down");
    jumpBar(p);
    return;
  }
  if (was.above === p.above && !barEl.classList.contains("swap")) {
    setBarPos(p); // style.css slides it
    return;
  }
  clearTimeout(barSwap);
  barEl.classList.remove("drift-up", "drift-down");
  barEl.classList.add("swap");
  barSwap = setTimeout(() => {
    barEl.classList.remove("swap");
    jumpBar(barAt);
    barEl.classList.add(barAt.above ? "drift-up" : "drift-down");
  }, BAR_SWAP_MS);
}

function within(p, r) {
  return p.x >= r.x && p.y >= r.y && p.x < r.x + r.w && p.y < r.y + r.h;
}

function showBar() {
  clearTimeout(barTimer);
  barLeaving = false;
  barEl.classList.remove("out");
  if (barEl.hidden) {
    barEl.hidden = false;
    layout();
  }
}

/** Starts the fade-out unless it is already on its way. */
function leaveBar() {
  if (barEl.hidden || barLeaving) return;
  barLeaving = true;
  barTimer = setTimeout(() => {
    barEl.classList.add("out");
    barTimer = setTimeout(hideBar, reduced() ? 0 : BAR_FADE_MS);
  }, BAR_HIDE_MS);
}

function hideBar() {
  clearTimeout(barTimer);
  clearTimeout(barSwap);
  barLeaving = false;
  barAt = null;
  barEl.classList.remove("out", "swap", "drift-up", "drift-down");
  barButtons.forEach((b) => b.classList.remove("hot"));
  if (!barEl.hidden) {
    barEl.hidden = true;
    layout();
  }
}

/**
 * The cursor over the hit rects, from Rust, or null when it left them and while
 * the pet is dragged. The webview may not get mouse moves while the window is
 * not focused.
 */
function onHover(p) {
  const overBar = !!p && !barEl.hidden && within(p, barPlace().rect);
  if (p && !state.drag && !state.composing && (overBar || within(p, petRect()))) showBar();
  else leaveBar();
  for (const b of barButtons) {
    const r = b.getBoundingClientRect();
    b.classList.toggle("hot", overBar && within(p, { x: r.left, y: r.top, w: r.width, h: r.height }));
  }
}

// The compose panel opens where the pill is, or above the pet when there is no room
// below. A pill above the pet sends the window's bottom as `bottom`, where there is no
// room, and the panel's bottom goes where the pill's bottom is.
barEl.addEventListener("click", (e) => {
  const action = e.target.closest("button")?.dataset.action;
  if (action !== "write" && action !== "speak") return;
  const b = barPlace();
  const place = b.above
    ? { top: b.top + barEl.offsetHeight + COMPOSE_GAP_PX, bottom: window.innerHeight }
    : { top: petRect().y, bottom: b.top };
  invoke("open_compose", { dictate: action === "speak", place }).catch(() => {});
});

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
    hideBar();
    const drag = () => appWindow.startDragging().catch(() => {});
    if (MAC) invoke("drag_pet").catch(drag);
    else drag();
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
    hideBar();
    update();
  });
  await listen("hover", (e) => onHover(e.payload));
  // The compose panel takes the pill's place while it is open.
  await listen("compose", (e) => {
    state.composing = !!e.payload;
    if (state.composing) hideBar();
  });
  await listen("drag-end", () => {
    // The system drag takes the mouse, so the webview often never sees pointerup.
    press = null;
    state.drag = null;
    update();
  });
  await listen("reduced-motion", (e) => {
    state.systemReduced = !!e.payload;
    restart();
  });
  // Stop the animation while the window is hidden; start the current one again on show.
  await listen("pet-visible", (e) => {
    state.hidden = !e.payload;
    onVisibility();
  });
  // The work area moved relative to the window: the pill finds its place again.
  await listen("edges", (e) => {
    state.edges = e.payload || null;
    layout();
  });
  document.addEventListener("visibilitychange", onVisibility);
  reducedQuery.addEventListener("change", restart);
  window.addEventListener("resize", layout);

  await loadPet();
  const s = await invoke("get_state");
  state.systemReduced = !!s.reducedMotion;
  state.edges = s.edges || null;
  state.hidden = s.visible === false;
  applyState(s.pet);
  onVisibility();
}

init();

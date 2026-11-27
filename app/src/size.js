// The "Pet size" window: the slider resizes the pet while it moves.
"use strict";

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const slider = document.getElementById("slider");
const valueEl = document.getElementById("value");
const resetEl = document.getElementById("reset");

let defaultSize = 120;
let pending = null; // newest value not sent yet
let sending = false;

function show(v) {
  slider.value = String(v);
  valueEl.textContent = String(v);
}

// One request at a time, always with the newest value, so a fast drag never
// queues up stale sizes.
async function flush() {
  if (sending || pending === null) return;
  sending = true;
  const v = pending;
  pending = null;
  await invoke("set_size", { size: v }).catch(() => {});
  sending = false;
  flush();
}

function send(v) {
  valueEl.textContent = String(v);
  pending = v;
  flush();
}

slider.addEventListener("input", () => send(Number(slider.value)));

resetEl.addEventListener("click", () => {
  show(defaultSize);
  send(defaultSize);
});

document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") window.__TAURI__.window.getCurrentWindow().close();
});

async function init() {
  const s = await invoke("get_size");
  slider.min = String(s.min);
  slider.max = String(s.max);
  defaultSize = s.default;
  show(s.size);
  // Follow changes made from the menu while this window is open.
  await listen("size-changed", (e) => {
    if (pending === null && !sending) show(e.payload);
  });
}

init();

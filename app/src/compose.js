// The compose window: pick a session, write or dictate, send. Rust delivers the text.
"use strict";

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const appWindow = window.__TAURI__.window.getCurrentWindow();

const MAX_LINES = 4;
const LINE_PX = 18;
const PAD_PX = 4; // the text field's padding, top and bottom together
const DICTATE_DELAY_MS = 120; // lets a window that just opened take the keyboard first

const panelEl = document.getElementById("panel");
const targetEl = document.getElementById("target");
const textEl = document.getElementById("text");
const noteEl = document.getElementById("note");
const micEl = document.getElementById("mic");
const sendEl = document.getElementById("send");

let sending = false;

function close() {
  appWindow.close().catch(() => {});
}

function showNote(text, error) {
  noteEl.textContent = text || "";
  noteEl.classList.toggle("error", !!error);
}

/** Grows the text field with its text up to 4 lines; then it scrolls. */
function grow() {
  textEl.style.height = "auto";
  const max = MAX_LINES * LINE_PX + PAD_PX;
  const h = textEl.scrollHeight;
  textEl.style.height = `${Math.min(h, max)}px`;
  textEl.style.overflowY = h > max ? "auto" : "hidden";
}

function changed() {
  grow();
  sendEl.disabled = sending || !textEl.value.trim();
  if (noteEl.classList.contains("error")) showNote("");
}

/** Makes the select as wide as the chosen name, so the chevron sits right after it. */
function fitTarget() {
  const ctx = (fitTarget.ctx ||= document.createElement("canvas").getContext("2d"));
  const cs = getComputedStyle(targetEl);
  ctx.font = `${cs.fontWeight} ${cs.fontSize} ${cs.fontFamily}`;
  const pad = parseFloat(cs.paddingLeft) + parseFloat(cs.paddingRight);
  targetEl.style.width = `${Math.ceil(ctx.measureText(targetEl.selectedOptions[0]?.text || "").width + pad)}px`;
}

/** Sessions ranked like a click, then "New session". Keeps the current choice. */
async function loadTargets() {
  const keep = targetEl.value;
  const list = await invoke("compose_targets").catch(() => []);
  targetEl.replaceChildren(
    ...list.map((t) => new Option(t.status ? `${t.label} · ${t.status}` : t.label, t.id)),
  );
  if (list.some((t) => t.id === keep)) targetEl.value = keep;
  fitTarget();
}

async function dictate() {
  textEl.focus();
  await new Promise((r) => setTimeout(r, DICTATE_DELAY_MS));
  await invoke("start_dictation").catch(() => {});
}

async function send() {
  const text = textEl.value.trim();
  if (sending || !text) {
    textEl.focus();
    return;
  }
  sending = true;
  sendEl.disabled = true;
  try {
    await invoke("compose_send", { target: targetEl.value, text });
    close();
  } catch (e) {
    sending = false;
    changed();
    showNote(String(e), true);
    textEl.focus();
  }
}

/** Options from Rust: `dictate` starts dictation, `above` puts the panel at the bottom. */
function open(options) {
  document.body.classList.toggle("above", !!options.above);
  loadTargets();
  textEl.focus();
  if (options.dictate) dictate();
}

panelEl.addEventListener("submit", (e) => {
  e.preventDefault();
  send();
});

textEl.addEventListener("input", changed);
targetEl.addEventListener("change", fitTarget);

textEl.addEventListener("keydown", (e) => {
  // Enter sends, Shift+Enter adds a line; Enter that ends an input method composition does neither.
  if (e.key === "Enter" && !e.shiftKey && !e.isComposing && e.keyCode !== 229) {
    e.preventDefault();
    send();
  }
});

document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && !e.isComposing) close();
});

// Keep the text field focused, so dictation types into it.
micEl.addEventListener("mousedown", (e) => e.preventDefault());
micEl.addEventListener("click", dictate);

// Clicked somewhere else with nothing written: go away.
window.addEventListener("blur", () => {
  setTimeout(() => {
    if (!document.hasFocus() && !textEl.value.trim()) close();
  }, 150);
});

async function init() {
  changed();
  await listen("compose-open", (e) => open(e.payload || {}));
  open(window.__TAMAGENT_COMPOSE__ || {});
}

init();

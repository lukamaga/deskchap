// The compose window: pick a session, write or dictate, send. Rust delivers the text
// and sizes the window to the panel.
"use strict";

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const appWindow = window.__TAURI__.window.getCurrentWindow();

const MAX_LINES = 4;
const LINE_PX = 20;
const PAD_PX = 8; // the text field's padding, top and bottom together
const DICTATE_DELAY_MS = 120; // lets a window that just opened take the keyboard first

const panelEl = document.getElementById("panel");
const targetEl = document.getElementById("target");
const letterEl = targetEl.querySelector(".letter");
const listEl = document.getElementById("list");
const textEl = document.getElementById("text");
const noteEl = document.getElementById("note");
const micEl = document.getElementById("mic");
const sendEl = document.getElementById("send");

let targets = [];
let target = null; // the chosen entry of `targets`
let active = -1; // the highlighted list row
let sending = false;

function close() {
  appWindow.close().catch(() => {});
}

function showNote(text) {
  noteEl.textContent = text || "";
  noteEl.hidden = !text;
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
  if (!noteEl.hidden) showNote("");
}

/** `text`, such as "Message <label>", cut with an ellipsis to fit the field. */
function placeholder(text) {
  const ctx = (placeholder.ctx ||= document.createElement("canvas").getContext("2d"));
  const cs = getComputedStyle(textEl);
  ctx.font = `${cs.fontSize} ${cs.fontFamily}`;
  const room = textEl.clientWidth - 4;
  if (ctx.measureText(text).width > room) {
    while (text.length > 9 && ctx.measureText(`${text}…`).width > room) text = text.slice(0, -1);
    text = `${text.trimEnd()}…`;
  }
  return text;
}

// Targets that are not sessions: a new session, and a question to Codex.
const NOT_SESSION = { new: "Message Claude", codex: "Ask Codex" };

function choose(t) {
  target = t;
  const special = NOT_SESSION[t.kind];
  targetEl.classList.toggle("new", t.kind === "new");
  targetEl.classList.toggle("codex", t.kind === "codex");
  targetEl.dataset.kind = t.kind;
  letterEl.textContent = special ? "" : [...t.label.trim()][0]?.toUpperCase() || "C";
  const name = special ? t.label : `${t.label} · ${t.status}`;
  targetEl.setAttribute("aria-label", `Send to ${name}`);
  targetEl.title = `Send to ${name}`;
  textEl.placeholder = placeholder(special || `Message ${t.label}`);
}

/** Sessions ranked like a click, then "Ask Codex" and "New session". Keeps the current choice. */
async function loadTargets() {
  const list = await invoke("compose_targets").catch(() => []);
  targets = list.length ? list : [{ id: "new", label: "New session", status: "", kind: "new" }];
  choose(targets.find((t) => t.id === target?.id) || targets[0]);
  if (!listEl.hidden) fillList();
}

// ---- Target list ------------------------------------------------------------

function fillList() {
  listEl.replaceChildren(
    ...targets.map((t, i) => {
      const row = document.createElement("button");
      row.type = "button";
      row.tabIndex = -1;
      row.className = "item";
      row.setAttribute("role", "option");
      row.setAttribute("aria-selected", String(t.id === target?.id));
      row.dataset.kind = t.kind;
      if (t.kind === "new") {
        row.innerHTML = '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M10 4v12M4 10h12" /></svg>';
      } else if (t.kind === "codex") {
        row.innerHTML =
          '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M7.6 7.6a2.4 2.4 0 1 1 3.5 2.1c-.7.4-1.1.9-1.1 1.7v.3M10 14.3v.1" /></svg>';
      } else {
        row.append(Object.assign(document.createElement("span"), { className: "dot" }));
      }
      row.append(Object.assign(document.createElement("span"), { className: "name", textContent: t.label }));
      if (t.status) row.append(Object.assign(document.createElement("span"), { className: "status", textContent: t.status }));
      row.addEventListener("mousedown", (e) => e.preventDefault()); // keep the text field focused
      row.addEventListener("mousemove", () => highlight(i));
      row.addEventListener("click", () => pick(i));
      return row;
    }),
  );
  highlight(Math.max(0, targets.indexOf(target)));
}

function highlight(i) {
  active = i;
  [...listEl.children].forEach((row, j) => row.classList.toggle("active", j === i));
  // Scroll the list only: scrollIntoView could also scroll the page while the
  // window is still shorter than the panel.
  const row = listEl.children[i];
  if (!row) return;
  const r = row.getBoundingClientRect();
  const l = listEl.getBoundingClientRect();
  if (r.top < l.top) listEl.scrollTop -= l.top - r.top;
  else if (r.bottom > l.bottom) listEl.scrollTop += r.bottom - l.bottom;
}

function openList() {
  listEl.hidden = false;
  fillList();
  targetEl.setAttribute("aria-expanded", "true");
}

function closeList() {
  listEl.hidden = true;
  targetEl.setAttribute("aria-expanded", "false");
}

function pick(i) {
  if (targets[i]) choose(targets[i]);
  closeList();
  textEl.focus();
}

/** Arrow keys, Enter and Escape while the list is open. True when handled. */
function listKey(e) {
  if (listEl.hidden) return false;
  const n = targets.length;
  if (e.key === "ArrowDown") highlight((active + 1) % n);
  else if (e.key === "ArrowUp") highlight((active - 1 + n) % n);
  else if (e.key === "Enter") pick(active);
  else if (e.key === "Escape") closeList();
  else return false;
  e.preventDefault();
  return true;
}

// ---- Send and dictate -------------------------------------------------------

async function dictate() {
  textEl.focus();
  await new Promise((r) => setTimeout(r, DICTATE_DELAY_MS));
  await invoke("start_dictation").catch(() => {});
}

async function send() {
  const text = textEl.value.trim();
  if (sending || !text || !target) {
    textEl.focus();
    return;
  }
  sending = true;
  sendEl.disabled = true;
  try {
    await invoke("compose_send", { target: target.id, text });
    close();
  } catch (e) {
    sending = false;
    changed();
    showNote(String(e));
    textEl.focus();
  }
}

/** Options from Rust: `dictate` starts dictation, `above` keeps the bottom edge in place. */
function open(options) {
  document.body.classList.toggle("above", !!options.above);
  closeList();
  loadTargets();
  textEl.focus();
  if (options.dictate) dictate();
}

panelEl.addEventListener("submit", (e) => {
  e.preventDefault();
  send();
});

textEl.addEventListener("input", changed);

document.addEventListener("keydown", (e) => {
  if (e.isComposing || e.keyCode === 229) return; // an input method is busy with this key
  if (listKey(e)) return;
  if (e.key === "Escape") close();
  // Enter sends, Shift+Enter adds a line.
  if (e.key === "Enter" && !e.shiftKey && e.target === textEl) {
    e.preventDefault();
    send();
  }
});

// The buttons keep the text field focused, so dictation types into it.
for (const b of [targetEl, micEl]) b.addEventListener("mousedown", (e) => e.preventDefault());
targetEl.addEventListener("click", () => (listEl.hidden ? openList() : closeList()));
micEl.addEventListener("click", dictate);

// Clicked somewhere else with nothing written: go away.
window.addEventListener("blur", () => {
  setTimeout(() => {
    if (!document.hasFocus() && !textEl.value.trim()) close();
  }, 150);
});

// The window is as tall as the panel: Rust keeps the edge next to the pet in place.
let fitted = 0;
new ResizeObserver(() => {
  const h = Math.ceil(panelEl.getBoundingClientRect().height);
  if (h === fitted) return;
  fitted = h;
  invoke("compose_fit", { height: h }).catch(() => {});
}).observe(panelEl);

async function init() {
  changed();
  await listen("compose-open", (e) => open(e.payload || {}));
  open(window.__DESKCHAP_COMPOSE__ || {});
}

init();

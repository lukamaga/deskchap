// The review window: a second opinion's findings with Send and Dismiss, or
// Codex's answer to a question. Rust keeps the data and sends the findings;
// this page draws them and sizes the window to the panel.
"use strict";

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const appWindow = window.__TAURI__.window.getCurrentWindow();

const SEVERITY = { critical: "Critical", important: "Important", minor: "Minor" };

const panelEl = document.getElementById("panel");
const titleEl = document.getElementById("title");
const subEl = document.getElementById("sub");
const listEl = document.getElementById("list");
const messageEl = document.getElementById("message");
const answerEl = document.getElementById("answer");
const noteEl = document.getElementById("note");
const closeEl = document.getElementById("close");
const dismissEl = document.getElementById("dismiss");
const importantEl = document.getElementById("important");
const allEl = document.getElementById("all");
const copyEl = document.getElementById("copy");

let busy = false;
let importantCount = 0; // critical and important findings

function close() {
  appWindow.close().catch(() => {});
}

function showNote(text) {
  noteEl.textContent = text || "";
  noteEl.hidden = !text;
}

function issues(n) {
  return `${n} ${n === 1 ? "issue" : "issues"}`;
}

/** An element with a class and text. Text never goes in as HTML. */
function el(tag, className, text) {
  const e = document.createElement(tag);
  if (className) e.className = className;
  if (text) e.textContent = text;
  return e;
}

function finding(f) {
  const li = el("li", "finding");
  li.dataset.severity = f.severity;
  const top = el("div", "top");
  top.append(el("span", "sev", SEVERITY[f.severity] || "Minor"));
  const place = f.file ? (f.line ? `${f.file}:${f.line}` : f.file) : "";
  if (place) {
    const p = el("span", "place", place);
    p.title = place;
    top.append(p);
  }
  li.append(top, el("div", "title", f.title));
  if (f.why) li.append(el("div", "why", f.why));
  if (f.fix) {
    const fix = el("div", "fix");
    fix.append(el("b", "", "Fix: "), f.fix);
    li.append(fix);
  }
  return li;
}

function message(text, kind) {
  messageEl.textContent = text;
  messageEl.className = kind || "";
  messageEl.hidden = false;
}

function render(data) {
  const doc = data.doc;
  document.body.classList.toggle("above", !!data.above);
  for (const e of [listEl, messageEl, answerEl, noteEl, dismissEl, importantEl, allEl, copyEl]) e.hidden = true;
  busy = false;
  importantCount = 0;
  for (const b of [importantEl, allEl, dismissEl, copyEl]) b.disabled = false;
  copyEl.textContent = "Copy";
  listEl.replaceChildren();
  const isAnswer = !doc.session;
  if (isAnswer) {
    titleEl.textContent = doc.reviewer;
    subEl.textContent = doc.label;
    if (doc.error) message(doc.error, "error");
    else {
      answerEl.textContent = doc.answer || "No answer.";
      answerEl.hidden = false;
      copyEl.hidden = false;
    }
    dismissEl.textContent = "Close";
    dismissEl.hidden = false;
    return;
  }
  titleEl.textContent = `${doc.reviewer} review`;
  const n = doc.findings.length;
  const state = doc.error ? "review failed" : n ? issues(n) : "looks good";
  subEl.textContent = `${doc.label} · ${state}${doc.partial ? " · partial" : ""}`;
  subEl.title = doc.partial ? "The change was large, so only its largest code files were reviewed." : "";
  dismissEl.textContent = "Dismiss";
  dismissEl.hidden = false;
  if (doc.error) {
    message(doc.error, "error");
    return;
  }
  if (!n) {
    message("No issues found.", "good");
    return;
  }
  listEl.append(...doc.findings.map(finding));
  listEl.hidden = false;
  importantCount = doc.findings.filter((f) => f.severity !== "minor").length;
  const codex = doc.author === "Codex";
  allEl.textContent = `Send to ${doc.author}`;
  allEl.title = codex ? "Copies the findings and opens the Codex thread" : "Sends all findings as one prompt";
  importantEl.title = "Critical and important only";
  importantEl.disabled = !importantCount;
  allEl.hidden = importantEl.hidden = false;
}

async function load() {
  const data = await invoke("review_get").catch(() => null);
  if (!data) return close();
  render(data);
}

async function act(command, args) {
  if (busy) return;
  busy = true;
  for (const b of [importantEl, allEl, dismissEl, copyEl]) b.disabled = true;
  try {
    await invoke(command, args);
    close();
  } catch (e) {
    busy = false;
    for (const b of [allEl, dismissEl, copyEl]) b.disabled = false;
    importantEl.disabled = !importantCount;
    showNote(String(e));
  }
}

allEl.addEventListener("click", () => act("review_send", { important: false }));
importantEl.addEventListener("click", () => act("review_send", { important: true }));
dismissEl.addEventListener("click", () => (dismissEl.textContent === "Close" ? close() : act("review_dismiss")));
copyEl.addEventListener("click", async () => {
  try {
    await invoke("review_copy");
    copyEl.textContent = "Copied";
  } catch (e) {
    showNote(String(e));
  }
});
closeEl.addEventListener("click", close);

document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") close();
});

// The window is as tall as the panel: Rust keeps the edge next to the pet in place.
let fitted = 0;
new ResizeObserver(() => {
  const h = Math.ceil(panelEl.getBoundingClientRect().height);
  if (h === fitted) return;
  fitted = h;
  invoke("review_fit", { height: h }).catch(() => {});
}).observe(panelEl);

async function init() {
  await listen("review-open", () => load());
  await load();
}

init();

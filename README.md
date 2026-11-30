<p align="center">
  <img src="docs/media/banner.svg" alt="deskchap: a desktop pet for Claude Code. Chap, a small pixel-art robot with an orange and a black antenna ear, stands under a bubble that says Done · my-app." width="100%">
</p>

<p align="center">
  <a href="LICENSE"><img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-yellow"></a>
  <img alt="Platforms: macOS and Windows" src="https://img.shields.io/badge/platform-macOS%20%7C%20Windows-3B4252">
  <img alt="Claude Code plugin" src="https://img.shields.io/badge/Claude%20Code-plugin-D97757">
  <img alt="Tauri 2" src="https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri&logoColor=white">
  <img alt="Rust 1.90 or later" src="https://img.shields.io/badge/Rust-1.90%2B-B7410E?logo=rust&logoColor=white">
  <a href="https://github.com/lukamaga/deskchap/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/lukamaga/deskchap/actions/workflows/ci.yml/badge.svg"></a>
</p>

<p align="center">
  <b>A small pet that lives on your desktop and works with Claude Code.</b><br>
  It shows what your sessions are doing, opens the one that needs you and takes tasks by text or voice.<br>
  Optional extras: a watchdog for stuck or failed sessions, and Claude and Codex reviewing each other's work.
</p>

> **Beta.** This is the first public version and it is still being tested, so expect some rough edges (see [Known limitations](#known-limitations)). If you try Deskchap, especially on Windows, please tell me how it went in [Discussions](https://github.com/lukamaga/deskchap/discussions/1).

<p align="center">
  <a href="#what-it-can-do">What it can do</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#settings">Settings</a> ·
  <a href="#write-and-speak-to-claude">Write and speak</a> ·
  <a href="#your-own-pet">Your own pet</a> ·
  <a href="#privacy-and-security">Privacy</a> ·
  <a href="#troubleshooting">Troubleshooting</a> ·
  <a href="#known-limitations">Limitations</a> ·
  <a href="docs/architecture.md">Architecture</a>
</p>

<p align="center">
  <img src="docs/media/demo.gif" alt="Chap next to a terminal with two Claude Code sessions. It waves when my-app starts, works while Claude works, shows Needs you · my-app at a permission prompt and Done · my-app when the turn ends, follows the cursor with its eyes, and after a click shows Failed · api when the api session fails." width="720">
</p>

## Overview

Deskchap is a desktop pet for Claude Code on macOS and Windows. It sits on top of your other windows, and its animation and a small bubble tell you what your sessions are doing: working, waiting for you, done or failed. It knows every interactive Claude Code session you run, in a terminal, in the Claude desktop app or in VS Code, and a click opens the one that needs you.

It has two parts. A Claude Code plugin sends hook events to the app and installs the app on first use. The app, built with Tauri 2, combines those events with the session list that Claude Code keeps in `~/.claude/sessions` and draws the pet.

Six pets ship with Deskchap, all drawn for this project: Chap (the default), Tama, Pip, Puff, Byte and Smoky. You can add your own; pets made with Create pet in Codex work too.

## What it can do

**Watches Claude Code**

| | |
|---|---|
| **Every session** | Terminal sessions, the Claude desktop app and the VS Code extension. The app reads Claude Code's session registry once a second and takes hook events as they happen. |
| **The most urgent state** | With several sessions, the pet shows the one that matters most: waiting for you, then stuck, then failed, then working, then done. The bubble names the session and adds `+N` when other sessions also need attention. |
| **Click to jump** | A click opens the session that needs you: a `claude://` link for the desktop app, a `vscode://` link for VS Code, the terminal window for a CLI session. |

**Takes tasks**

| | |
|---|---|
| **Write or speak** | Hover the pet for a pencil and a waveform. Type or dictate, and the text goes to the session you pick as your own prompt. Dictation is the system's own and free. |
| **Task queue** | Line up several tasks for one session with ⌘Enter (Ctrl+Enter on Windows). The pet sends the next one as soon as Claude finishes the last, shows `Queue 2/4 · my-app`, and pauses when a task fails, Claude needs you or you type a prompt yourself. With Auto-continue on, a server error does not stop it, so a long list can run while you are away. |
| **New session, sent for you** | Pick **New session** and the pet opens a new Claude session and sends the task there itself. Claude can then use its own tools, such as the terminal, computer use or a Gmail connector. It still asks before it sends mail or acts for you. |
| **Quick commands** | `open Telegram`, `atidaryk Spotify`, or the same in Russian, opens the app or site at once, with no model and no tokens. Nicknames and case endings work. Anything else goes to Claude. |

**Looks after your sessions** ([Watchdog](#watchdog))

| | |
|---|---|
| **Clear errors** | `Limit, resets 15:00`, `Server error`, `Log in again` or `Billing` instead of a plain "Failed". |
| **Stuck?** | Tells you when a session has been working with nothing happening for a few minutes. |
| **Still waiting** | Waves when Claude has waited for your answer for 10 minutes. |
| **Auto-continue** (off by default) | Sends "Continue where you stopped." after a server error, at most twice in a row. |
| **Watch Codex** (off by default) | Shows Codex sessions next to Claude sessions; a click opens the Codex thread. |

**Second opinion** (off by default, [details](#second-opinion))

| | |
|---|---|
| **Claude and Codex check each other** | When a task finishes, the other agent reviews just that change and lists every problem it finds, by severity. One click sends the findings back to the author. You choose the review effort, from Low to Max. |

**Pets, light and private**

| | |
|---|---|
| **Six pets and your own** | Chap, Tama, Pip, Puff, Byte and Smoky are built in. Add your own, including pets made with Create pet in Codex. Version 2 pets follow the cursor with their eyes. |
| **Stays out of the way** | Transparent, always on top, not in the Dock or taskbar, never takes focus. Drag it anywhere; it remembers the spot. By default it shows only while Claude runs. |
| **Light** | About 1 percent of one CPU core and about 70 MB of memory while it idles. |
| **Acts only when you ask** | The hooks are async, so Claude Code never waits for the pet. The pet cannot approve a tool. It sends text only when you write to it, now or through your task queue, or when you turned on auto-continue or Second opinion Auto. |
| **Local only** | The app listens on `127.0.0.1`, takes events only with its token and refuses requests from web pages. The hooks send a few fields, never your prompts. No telemetry, no accounts. |
| **Installs itself** | On the first session start the plugin downloads the app for your system from GitHub Releases, checks its SHA-256 and starts it. |

## How it works

```mermaid
flowchart LR
    CC["Claude Code<br/>terminal, desktop app, VS Code"] -- "hook events, async" --> PLUGIN["Deskchap plugin<br/>emit.sh, start.sh"]
    PLUGIN -- "POST /hook, POST /config" --> APP["Deskchap app<br/>127.0.0.1:47823"]
    CC -- "writes" --> REG["session registry<br/>~/.claude/sessions"]
    REG -- "read every second" --> APP
    PETS["~/.deskchap/pets<br/>~/.codex/pets<br/>built-in pets"] --> APP
    APP --> PET["pet window<br/>animation and bubble"]
    PET -- "click" --> OPEN["claude:// link, vscode:// link<br/>or terminal window"]
```

1. **Start.** When a session starts, the plugin's `start.sh` asks `http://127.0.0.1:47823/health`. If the app does not answer, the script starts it, and on first use downloads it from GitHub Releases first. Then it sends your `/config` settings to the app.
2. **Events.** On every hook event (session start, prompt, permission request, notification, tool failure, stop, stop failure, session end) `emit.sh` posts a few fields to the app with `curl` and exits: the event name, the session id, the folder, the notification type and, for a stop failure, the kind of error. Prompts and tool input stay in the script, and Claude Code does not wait for it. Runs without a terminal (`claude -p`, the Agent SDK) send nothing.
3. **Registry.** Once a second the app reads the session files that Claude Code keeps in `~/.claude/sessions/`: which sessions are alive, whether each one is busy, idle or waiting, its name and folder, and where it runs.
4. **State.** The app merges both sources into one session table, ranks the sessions and picks one state for the pet.
5. **Click.** A click opens the top-ranked session and marks it as seen, so its Done or Failed bubble goes away. A Needs you bubble stays until the session stops waiting.

The full contract, with every rule and number, is in [docs/architecture.md](docs/architecture.md).

## Quick start

You need:

- Claude Code 2.1.271 or later, for the settings rows in `/config`. Sending text from the pet straight into a session needs 2.1.287 or later; older versions get it on the clipboard.
- macOS 11 or later, or Windows 10 or 11 with the WebView2 runtime (part of Windows 11 and of current Windows 10). This is the app's minimum; Claude Code has its own system requirements.
- On Windows, Git for Windows. Claude Code runs hooks with its Git Bash, and the plugin scripts need it. Without it the hooks do nothing and show no error.

Install the plugin from a terminal:

```sh
claude plugin marketplace add lukamaga/deskchap
claude plugin install deskchap@deskchap
```

Or in the Claude desktop app: click **+**, then **Plugins** > **Add marketplace**, enter `lukamaga/deskchap` and install **Deskchap**.

Then start a new Claude Code session. The plugin downloads the app for your system from [GitHub Releases](https://github.com/lukamaga/deskchap/releases), checks its SHA-256 against the release's `SHA256SUMS`, installs it and starts it:

| System | Installed to |
|---|---|
| macOS | `~/Applications/Deskchap.app` |
| Windows | `%LOCALAPPDATA%\Programs\Deskchap\Deskchap.exe` |

The pet appears in the bottom right corner of your main display. Drag it anywhere; it remembers the place.

### Install the app by hand

Download the app from [Releases](https://github.com/lukamaga/deskchap/releases) if you prefer to install it yourself. The plugin uses an app that already runs or is installed (on macOS in `/Applications` or `~/Applications`, on Windows where the setup or the plugin put it), and then downloads nothing.

**macOS.** Open `Deskchap-macos-universal.dmg` and drag Deskchap to Applications. The app is signed ad hoc and not notarized, so macOS blocks the first start of a copy downloaded with a browser. Right-click Deskchap and choose **Open** once (on macOS 15 and later: **System Settings** > **Privacy & Security** > **Open Anyway**), or remove the quarantine flag:

```sh
xattr -dr com.apple.quarantine /Applications/Deskchap.app
```

The plugin's own download does not need this step.

**Windows.** Run `Deskchap-windows-x64-setup.exe`. It installs for your user only, without admin rights. The app is not signed, so SmartScreen may show "Windows protected your PC": click **More info**, then **Run anyway**. The setup installs to `%LOCALAPPDATA%\Deskchap`, where the plugin also looks, so the plugin starts this copy and downloads nothing.

## Settings

### In Claude Code

Run `/config` and look for the Deskchap rows:

| Setting | Values | Default |
|---|---|---|
| **Pet** (`pet`) | a pet id, for example `chap`; empty picks one for you | empty |
| **Size** (`size`) | pet width in pixels, 48 to 320 | 120 |
| **Show** (`show`) | `with-claude` or `always` | `with-claude` |

The plugin sends the settings to the app when a session starts, so a change shows up with the next session. The pet's menu has the same settings. A change in `/config` wins once; a later change in the menu stays until you change `/config` again.

### In the menu

Right-click the pet, or click the Deskchap icon in the menu bar (macOS) or the system tray (Windows):

| Item | What it does |
|---|---|
| **Open session** | Opens the session that needs you most, like a click on the pet. |
| **Sessions** | Every session with its status: Needs you, Failed, Done, Working or Idle. Click one to open it. |
| **Pet** | Every pet found, with a check mark on the current one. |
| **Size** | Tiny 64, Small 96, Medium 120, Large 176, Huge 240, or **Custom size...**: a small window with a slider from 48 to 320 and Reset. The pet resizes while you drag. |
| **Show** | With Claude or Always. |
| **Watchdog** | Stuck alert, auto-continue after server errors, the waiting reminder and Codex sessions. See [Watchdog](#watchdog). |
| **Second opinion** | Codex reviews Claude's work, Claude reviews Codex's work, the review effort and how many reviews ran today. See [Second opinion](#second-opinion). |
| **Launch at login** | Starts Deskchap when you log in. |
| **Hide for now** | Hides the pet until its state changes. While it is hidden, the item reads **Show pet**. Opening Deskchap again (Spotlight, Finder or Launchpad on macOS, the Start menu on Windows) also shows it. |
| **Quit Deskchap** | Quits the app. The next session start launches it again. |

The menu, the bubble and the size window are in English.

**With Claude** (the default) shows the pet while Claude runs: the Claude desktop app or a Claude Code session in a terminal, also one installed with npm. The pet stays while the Claude app is open, even with its window closed or minimized, and hides when Claude quits. **Always** keeps it on screen.

## Write and speak to Claude

Hover the pet and a small dark pill shows under it:

| Button | What it does |
|---|---|
| **Write** (pencil) | Opens the compose panel right under the pet, where the pill was. |
| **Speak** (waveform) | Opens it and starts the system dictation: Dictation on macOS, voice typing (Win+H) on Windows. |

The menu is on a right-click on the pet and on the tray icon. Near the bottom of the screen the pill shows above the pet (and above its bubble), and near the left or right edge it slides inward, so you can always reach it. You can still drag the pet anywhere.

The compose panel is one line that grows to four. The round chip on its left shows the target session's first letter and a status dot; click it to pick another session or **New session**. The default is the session a click would open. Enter sends, ⌘Enter (Ctrl+Enter on Windows) adds the text to the [task queue](#task-queue), Shift+Enter adds a line, Escape closes, and the waveform button starts dictation again. On macOS the keyboard goes back to the app you were in when the panel closes. The text arrives as your own prompt and runs when the session is idle.

| Target | How the text gets there |
|---|---|
| A session with Claude Code 2.1.287 or later (the Claude desktop app has it) | The plugin's hooks module fetches it from the app once a second and submits it. The bubble shows `Sent · my-app`. |
| A session with an older Claude Code | The app copies the text to the clipboard and opens the session. The bubble shows `Copied · paste in my-app`; paste it there. |
| **New session** | The pet opens a new Code session in the Claude desktop app, in the folder of the top session, and sends the text there itself through the new session's hooks module (`Starting a new session`, then `Sent`). The Claude app may ask you to confirm the folder. With an older Claude Code the text is filled in for you to send; without the desktop app, or when nothing picks it up within 90 seconds, it goes to the clipboard (`Copied`). |

Dictation is part of the system and free. On macOS, if Dictation is off, macOS offers to turn it on; the switch is in **System Settings** > **Keyboard** > **Dictation**.

### Task queue

Line up work for one session and walk away. Write or dictate a task and press **⌘Enter** (Ctrl+Enter on Windows), or click the list button next to the waveform. The task joins that session's queue, the field clears, and you can add the next one. A queue holds up to 20 tasks.

| | |
|---|---|
| **When the next task goes** | When the session is idle: at once if it already is, else after Claude finishes the turn it is on. After each task ends, the pet waits 2 seconds and sends the next one as your own prompt. With Second opinion on Auto, it first waits for the review and for the fix of its findings; in Ask mode it does not wait for your answer. |
| **What you see** | The bubble shows `Queue 2/4 · my-app` while the queue runs, and `3 queued · my-app` before the first task goes. Only the last task ends with `Done`. In the compose panel the queue shows under the text field: the running task with a spinner, the rest with their numbers. Remove one with ×, or all of them with **Clear**. |
| **When it pauses** | A task fails, Claude asks for a permission or an answer, you send a prompt of your own, a task does not start within a minute, or a task ends without finishing (you pressed Escape). A server error does not pause it when Auto-continue is on: the queue goes on once Claude has continued. The rest of the queue stays: **Resume** in the panel, or adding a task, starts it again. Meanwhile the bubble says `Queue paused · my-app`. |

The queue works in Claude Code sessions whose hooks module runs (Claude Code 2.1.287 or later, as in the Claude desktop app), not in Codex sessions, Ask Codex or New session. It lives in the app's memory: quitting the app forgets it.

### Quick commands

Some things the pet does itself, at once and with no tokens. Start the text with "open" in English (`open`, `launch`, `start`, `run`), Lithuanian (`atidaryk`, `paleisk`, `įjunk`) or Russian, then the name:

| You write or say | What happens |
|---|---|
| `open Telegram`, `atidaryk Telegramą` | Telegram opens. Case endings and Cyrillic spelling are fine. |
| `open spotik`, `open vs code` | Nicknames work: Spotify, Visual Studio Code. |
| `open github.com` | The site opens in your browser. |
| `open the latest report and send it to Ivan` | Not a quick command: it goes to Claude as usual. |

The pet opens an app only when exactly one installed app fits. When it is not sure, the text goes to Claude.

## Pets

<p align="center">
  <img src="docs/media/pets.png" alt="The six pets that ship with Deskchap in five states: idle, needs you, working, failed and done. Chap is a small robot whose antenna ears show how it feels, Tama an egg with a sprout, Pip a coral octopus with a heart light, Puff a pufferfish that puffs up when something fails, Byte a retro computer whose screen shows what it is doing, Smoky a Russian Blue cat that types on a tiny keyboard." width="100%">
</p>

| Pet | What it is |
|---|---|
| **Chap** (default) | A small gunmetal robot with blue eyes and a heart that glows. Its antenna ears, one orange and one black, stand up when it is happy; the black one bends when it needs you and both droop when something fails. |
| **Tama** | A just-hatched egg with a sprout. Its lid lifts and glows while it works. |
| **Pip** | A coral octopus with a heart light that pulses while it works. |
| **Puff** | A pufferfish that blows bubbles while it works and puffs up with spikes when something fails. |
| **Byte** | A tiny retro computer. Its screen shows code while it works, a question mark when it needs you and a check mark when it is done. |
| **Smoky** | A Russian Blue cat with green eyes. It types on a tiny keyboard while it works and gives a slow happy blink when it is done. |

Choose one in the **Pet** menu, or set **Pet** in `/config` to `chap`, `tama`, `pip`, `puff`, `byte` or `smoky`. All six are built into the app, so they work right after install on macOS and Windows. Each one comes from a script in [`tools/`](tools) (`make_chap.py`, `make_tama.py`, `make_pip.py`, `make_puff.py`, `make_byte.py`, `make_smoky.py`), so you can rebuild it.

Chap is under [CC BY-NC-ND 4.0](pets/chap/LICENSE.md): you can use it and share it unchanged with credit, but not commercially and not in changed versions. Tama, Pip, Puff, Byte and Smoky are under CC BY 4.0: you can use and change them, also commercially, with credit. See [License](#license).

## Your own pet

- **From Codex.** Pets you make with Create pet in Codex are saved in `~/.codex/pets`. Deskchap picks them up automatically.
- **Your own folder.** Put a pet folder (`pet.json` and a sprite sheet) in `~/.deskchap/pets/`.

New pets appear in the **Pet** menu within 15 seconds. Choose one there or set **Pet** in `/config`. Without a choice, Deskchap takes the first pet in `~/.deskchap/pets`, else the first in `~/.codex/pets`, else Chap.

[docs/pets.md](docs/pets.md) explains the format: versions 1 and 2, the rows, frames and durations, the 16 look directions, the `pixelArt` flag and how to make a pet with Codex or by hand. Use only art you have the rights to, and do not redistribute the built-in pets that come with Codex.

## What the pet shows

The pet shows one state for all sessions. The first row that applies wins:

| | State | When | Bubble |
|:---:|---|---|---|
| <img src="docs/media/chap-waiting.gif" width="64" alt="Chap waiting, its black antenna ear bent towards a question mark"> | **Waiting** | a session asks for a permission, a choice or an answer | `Needs you · my-app` |
| <img src="docs/media/chap-running.gif" width="64" alt="Chap working: it types on a little keyboard under its terminal, glances up at it and thinks with a mitt on its chin"> | **Working** | a session is working | none, or the [task queue](#task-queue)'s `Queue 2/4 · my-app` |
| <img src="docs/media/chap-failed.gif" width="64" alt="Chap after a failure: a spark, its ears drop, its heart goes dark and smoke rises"> | **Failed** | a turn ended with an error, and you have not opened that session since | `Failed · api` |
| <img src="docs/media/chap-review.gif" width="64" alt="Chap reviewing line by line, then smiling with a sparkle"> | **Done** | a turn finished, and you have not opened that session since | `Done · my-app` |
| <img src="docs/media/chap-idle.gif" width="64" alt="Chap idle, blinking, its heart beating"> | **Idle** | nothing to report | none |

- The bubble names the session: its name, or the name of its folder. When more than one session is waiting, failed or done, it adds the number of the others, for example `Needs you · my-app +2`.
- Failed and Done play 3 loops, then the pet idles while the bubble stays. The bubble goes away when you open that session from the pet, when the session works again, or after 30 minutes.
- Short animations play on top: a wave when a session starts, a jump when you send a prompt, one failed loop when a tool call fails.
- While you drag the pet, it runs left or right. A version 2 pet looks at the cursor when there is nothing to report (Idle).
- With reduced motion turned on in the system, the pet shows only the first frame of each animation.

### Click

A click opens the session that needs you most: the one waiting longest, else the newest failed one, else the newest done one, else a working one, else an idle one, the most recently active first.

| The session runs in | A click |
|---|---|
| Claude desktop app | Opens Claude and the session with `claude://code/continue?session=<id>`. |
| VS Code | Opens `vscode://anthropic.claude-code/open?session=<id>`. |
| A terminal | Walks up the session's parent processes. On macOS it brings the terminal app to the front; on Windows, the terminal window. |
| No session | Opens the Claude desktop app, if it is installed. |

`claude://code/continue` is the link the Claude desktop app uses in its own Dock menu. It is not documented, so a Claude update may change it. In a terminal, macOS brings the app forward, not a particular tab.

## Watchdog

The **Watchdog** submenu helps with sessions that stop or stall:

| Option | Default | What it does |
|---|---|---|
| **Stuck alert** | 5 min | A working session with no activity for 3, 5 or 10 minutes, and no tool running, shows `Stuck? · my-app` with the waiting animation. A click opens it. Needs Claude Code 2.1.287 or later, whose hooks module reports the activity. |
| **Auto-continue after server errors** | off | After a server error, the app waits 30 seconds and sends "Continue where you stopped." to that session if it is still idle. At most 2 in a row; your own prompt resets the count. Never for usage limits: Claude Code continues by itself when they reset. |
| **Remind when waiting** | on | After 10 minutes of waiting for you, the pet waves once and the bubble says `Still waiting · my-app`. |
| **Watch Codex sessions** | off | Shows Codex sessions too, as `my-app (Codex)`. A click opens the thread in the Codex app. On Windows the hook runs with the built-in Windows PowerShell. |

A failed turn shows why: `Limit · my-app` (with `resets 15:00` when the reset time is known, or `resets Tue 15:00` when it is more than 20 hours away), `Server error`, `Log in again`, `Billing`, or `Failed`. A click on `Server error` sends "Continue where you stopped." to that session when its hooks module runs, else it opens the session.

**Fallback model.** Claude Code can switch models by itself when a model is overloaded or unavailable. Add `fallbackModel` to `~/.claude/settings.json`:

```json
{
  "fallbackModel": ["claude-sonnet-5", "claude-haiku-5-5"]
}
```

It tries them in order, at most three, for the current turn only. Login, billing and rate limit errors never switch. See [Fallback model chains](https://code.claude.com/docs/en/model-config#fallback-model-chains).

**Codex trust step.** Turning on **Watch Codex sessions** asks first, then adds Deskchap's hooks to `~/.codex/hooks.json` and keeps a backup. The hooks send only the event name, the session id, the folder and a status. Codex runs new hooks only after you trust them: type `/hooks` in the Codex CLI, or open **Settings** > **Hooks** in the Codex app. Turning it off removes the hooks again.

## Second opinion

Codex can review what Claude just changed, and Claude can review what Codex changed. It is off by default. Turn it on in the **Second opinion** submenu:

| Option | Values | Default | What it does |
|---|---|---|---|
| **Codex reviews Claude** | Off, Ask, Auto | Off | When a Claude task in a git folder finishes, your Codex CLI reviews the change of that task. |
| **Claude reviews Codex** | Off, Ask, Auto | Off | The same for Codex tasks, reviewed by your Claude Code. Needs **Watch Codex sessions**. |
| **Review effort** | Low, Medium, High, Max | Medium | How hard the reviewer thinks. Max is `xhigh` for Codex and `max` for Claude. |

**Ask** shows `Review with Codex? · my-app` when a task finishes; click the pet to start the review. **Auto** starts it by itself, and sends the critical and important findings to Claude at once (minor ones wait for you). While it runs, the pet plays its review animation with `Codex is reviewing · my-app`. Then the bubble says `Codex: 3 issues`, `Codex: looks good` or `Codex: review failed`. A click opens the findings, sorted by severity with file and line, and the buttons **Send to Claude**, **Send important** and **Dismiss**. The findings go back as one prompt, marked as untrusted notes from an automated review that the author checks against the code, and that fix is not reviewed again: one review per task. For a Codex session the findings are copied and the Codex thread opens.

Only the change of the task is reviewed, never the conversation. Deskchap takes a snapshot of the folder when you send a prompt and another one when the task finishes, without touching your index, working tree, stash or history. It skips changes with fewer than 3 lines or only docs, images and lock files, sends at most 3000 changed lines and 512 KiB of code (and says when the review is partial), and never reviews the same diff twice. The reviewer runs read-only in the session folder, at most 15 minutes: Codex with its read-only sandbox, Claude in plan mode with only Read, Grep and Glob, no MCP servers, only your user settings and no hooks. The compose panel also has **Ask Codex**, which sends your question to Codex in the folder of the current session and shows the answer.

**Your own plans.** Deskchap runs your own Codex CLI (or the copy inside the ChatGPT app) and your own Claude Code, so each review uses your ChatGPT or Claude plan like any other task. Deskchap has no account and no API keys. The first time you turn a direction on, a dialog says what is sent where, and nothing is sent until you agree.

## Privacy and security

- **Everything stays on your machine.** The only network request is the plugin's download of the app from GitHub Releases, over HTTPS. With [Second opinion](#second-opinion) on, the diff of each finished task goes to your own Codex CLI or Claude Code, which send it, and any file of that folder the reviewer reads, to OpenAI or Anthropic for the review, like any task you run there. Your prompts and the conversation are never sent.
- **A few fields, no prompts.** Claude Code gives each hook the full event, with your prompt or the tool input. `emit.sh` posts only the event name, the session id, the folder, the notification type and, for a stop failure, the kind of error such as `rate_limit`. The rest never leaves the script. The hooks module adds only when the session last did something, whether a tool runs and when a used-up limit resets. The app keeps these values in memory only.
- **Loopback only.** The app listens on `127.0.0.1:47823`. It refuses any request with an `Origin` header, so web pages cannot talk to it, and any `Host` other than `127.0.0.1`, `localhost` or `[::1]`, which blocks DNS rebinding. A request without `Host` is accepted, since browsers always send one. Bodies over 64 KiB and headers over 8 KiB are refused before they are read, a client that sends nothing is cut off after 5 seconds, and idle clients cannot lock out a real request.
- **A token for the hooks.** At every start the app writes a new random token to `~/.deskchap/hook-header`, readable only by you: file mode 0600 on macOS, your user profile folder on Windows. `/hook`, `/config`, `/state` and `/outbox` answer 401 without it; only `/health` is open. If the app cannot write the token, only `/health` answers at all. The scripts hand the file to `curl`, so the token never shows in the process list. Other users on the machine cannot read your sessions, your compose text or send events.
- **The pet cannot act on its own.** The hooks are async: Claude Code does not wait for them and does not read their output, so nothing can approve a tool. Text reaches a session only from the compose window (sent at once or from your task queue), as "Continue where you stopped." after a server error, when you click or turn on auto-continue, or as a review's findings, marked as untrusted notes, when you click Send or turn on Auto. The hooks module submits it only from a reply that carries a second secret, `~/.deskchap/outbox-key`, which it reads from the file and never sends. Another program on the port cannot add text to a session.
- **Minimal reading.** The app reads `~/.claude/sessions/*.json` (or `$CLAUDE_CONFIG_DIR/sessions`) and never the `*.key` files next to them. On macOS it counts only sessions whose process runs as you. It writes its own `settings.json`, the token and outbox key files and the webview's cache, with Launch at login a LaunchAgent (macOS) or a Run registry value (Windows), with Watch Codex sessions `~/.deskchap/codex-hook.sh` (`codex-hook.ps1` on Windows) and its hooks in `~/.codex/hooks.json`, and with Second opinion `~/.deskchap/reviews.json` (hashes of reviewed diffs and today's count) and git objects for the snapshots in the folder's own repository.
- **No telemetry.** No analytics, no accounts, no update checks.
- **Checked downloads.** The plugin checks the app against `SHA256SUMS` from the same release. That catches a broken download; it does not prove who published the release.

To report a vulnerability, see [SECURITY.md](SECURITY.md).

## Troubleshooting

<details>
<summary><b>The pet does not appear</b></summary>
<br>

1. Check that the app runs:

   ```sh
   curl http://127.0.0.1:47823/health
   # {"name":"deskchap","version":"1.1.0"}
   ```

   No answer: start a new Claude Code session, or start Deskchap by hand.
2. Check the Claude Code version with `claude --version`. You need 2.1.271 or later.
3. With **Show** set to With Claude, the pet hides while Claude is not running. Choose **Show** > **Always** from the menu bar or tray icon to test.
4. If you chose **Hide for now**, choose **Show pet** from the menu bar or tray icon, or open Deskchap again from Spotlight (macOS) or the Start menu (Windows).
5. On a MacBook with a notch, macOS hides menu bar icons that do not fit next to the notch, so the Deskchap icon can be out of sight. Open Deskchap from Spotlight to show the pet, and right-click the pet for the full menu.
6. On Windows, Claude Code must run hooks with Git Bash (Git for Windows). Without it, the hooks fail without an error, and the pet gets no events.
7. The plugin tries a download at most once an hour. To try again sooner, delete the file `last-download-attempt` in the plugin's data folder under `~/.claude/plugins/data/`.
8. This shows the sessions the app sees and the state it picked. Without the token header it answers 401.

   ```sh
   curl -H @"$HOME/.deskchap/hook-header" http://127.0.0.1:47823/state
   # Windows PowerShell:
   # curl.exe -H "@$env:USERPROFILE\.deskchap\hook-header" http://127.0.0.1:47823/state
   ```

</details>

<details>
<summary><b>The wrong pet shows up</b></summary>
<br>

Deskchap shows the pet set in `/config` or the menu, else the first pet in `~/.deskchap/pets`, else the first in `~/.codex/pets`, else Chap. Choose the pet in the **Pet** menu. A pet whose sheet does not match its version is skipped; [docs/pets.md](docs/pets.md#make-a-pet) shows how to see why.

</details>

<details>
<summary><b>Uninstall</b></summary>
<br>

1. Turn off **Launch at login** in the pet's menu, then choose **Quit Deskchap**.
2. Remove the plugin, and the marketplace if you like:

   ```sh
   claude plugin uninstall deskchap@deskchap
   claude plugin marketplace remove deskchap
   ```

3. Delete the app: `~/Applications/Deskchap.app` (or `/Applications/Deskchap.app`) on macOS, `%LOCALAPPDATA%\Programs\Deskchap` on Windows, or uninstall it in Windows Settings if you used the setup.
4. Turn off Launch at login in the menu first if you turned it on. Then delete `~/.deskchap` and the app's folders: `~/Library/Application Support/com.lukamaga.deskchap`, `~/Library/Caches/com.lukamaga.deskchap` and `~/Library/WebKit/com.lukamaga.deskchap` on macOS, `%APPDATA%\com.lukamaga.deskchap` and `%LOCALAPPDATA%\com.lukamaga.deskchap` on Windows.

</details>

## Build from source

You need Node 20, Rust 1.90 or later (Tauri 2.12 needs it) and, on macOS, the Xcode command line tools.

```sh
git clone https://github.com/lukamaga/deskchap.git
cd deskchap/app
npm ci
npx tauri build --bundles app     # macOS: src-tauri/target/release/bundle/macos/Deskchap.app
npx tauri build --bundles nsis    # Windows: src-tauri/target/release/bundle/nsis/
```

These build for your own CPU. The release build of the macOS app is universal (Apple silicon and Intel):

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
npx tauri build --target universal-apple-darwin --bundles app,dmg
# src-tauri/target/universal-apple-darwin/release/bundle/
```

To try the plugin from the checkout with your own build, from the repository root:

```sh
DESKCHAP_APP="$PWD/app/src-tauri/target/release/bundle/macos/Deskchap.app" claude --plugin-dir ./plugin
```

## Project layout

```text
.claude-plugin/marketplace.json   the repository as a Claude Code marketplace
plugin/                           the Claude Code plugin
  .claude-plugin/                 plugin.json (userConfig: pet, size, show) and icon.png
  hooks/hooks.json                8 async command hooks and the hooks module
  hooks/register.ts               submits text from the compose window as your prompt
  scripts/emit.sh                 posts a hook event to the app
  scripts/start.sh                starts, downloads and configures the app
app/                              the desktop app (Tauri 2)
  src/                            the pet, compose, review and size windows: plain HTML, CSS and JS
  src-tauri/src/                  Rust: server, sessions, pets, settings, window, menu, click routing, compose, task queue, second opinion
pets/                             the six shipped pets (chap is the default), bundled with the app and built into it
assets/brand/                     Tama's brand art: icon, tray icons, tama.svg, palette
tools/make_chap.py                draws Chap and its previews; make_tama.py and the others draw the other pets
tools/make_icon.py                draws the app icons and the menu bar icon in app/src-tauri/icons
tools/make_banner.py              draws docs/media/banner.svg
tools/make_demo.py                makes docs/media/demo.gif from the real atlas
tests/plugin/                     hook script tests with a stub app and fake system tools
tests/app/smoke.py                starts a built app and checks it end to end
tests/app/pill.test.mjs           where the hover pill goes near the screen edges
docs/                             architecture, pet format, media
.github/workflows/                CI and release builds
```

## Development

The app, from `app/src-tauri`:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test                          # unit tests, including a real socket test of the server
cargo test -- --ignored             # macOS: walks the real parent processes of the test run
cd .. && npx tauri build --bundles app
```

The plugin and the art, from the repository root:

```sh
sh tests/plugin/run.sh              # hook script tests under sh, dash and bash
python3 tests/plugin/mod_e2e.py     # the hooks module in a real session against a stub app
claude plugin validate --strict ./plugin
claude plugin validate --strict .
python3 tools/make_chap.py          # rebuild Chap and its previews (Pillow)
python3 tools/make_tama.py          # rebuild Tama, its brand art and the previews (Pillow)
python3 tools/make_icon.py          # rebuild the app icons and the menu bar icon (Pillow, macOS iconutil)
python3 tools/make_banner.py        # rebuild docs/media/banner.svg (Pillow)
python3 tools/make_demo.py          # rebuild docs/media/demo.gif (Pillow)
python3 tests/app/smoke.py app/src-tauri/target/debug/Deskchap   # after: cd app && npx tauri build --debug --no-bundle
node --test tests/app/pill.test.mjs # the hover pill near the screen edges
```

[app/README.md](app/README.md) has a smoke test against a built app on a spare port. CI runs the format check, clippy, the unit tests and the hover pill test on macOS and Windows, then starts the real app there with `tests/app/smoke.py` (health, token, a fake session, hook events, settings and, on macOS, a second opinion by a fake Codex in a temporary git repository), the plugin tests on macOS and Linux, `claude plugin validate`, and a check that fails on an em or en dash in any text file.

To report a bug or propose a change, see [CONTRIBUTING.md](CONTRIBUTING.md).

## Known limitations

- **Windows needs Git Bash.** Claude Code runs hooks with Git Bash on Windows. Without Git for Windows, the hooks do nothing and give no error, and the pet never changes.
- **The Windows window.** On Windows the pet can show in Alt+Tab, and it stays on one virtual desktop.
- **Windows is not tested on a real PC.** The Windows build starts and passes the smoke test on GitHub's Windows machines, but nobody has used it on a Windows PC yet. Expect rough edges there, and please report them.
- **The desktop app link may change.** `claude://code/continue` is not documented by Anthropic. A Claude update may change or remove it, and then a click may open Claude without the session.
- **Not notarized.** The macOS builds are signed ad hoc and not notarized, and the Windows builds are not signed. A copy you download in a browser shows a Gatekeeper or SmartScreen warning; [Install the app by hand](#install-the-app-by-hand) shows how to open it.
- **Displays of different scale.** With such a setup, the pet can come back on another display after a restart.
- **The task queue lives in memory.** Quitting or restarting the app forgets queued tasks that have not gone yet.
- **Sent is not a receipt.** `Sent` means the session's hooks module took the text. Deskchap does not see whether Claude Code then ran it.

## Roadmap

| next step | what it adds |
|---|---|
| **Eyes on the typing caret** | The pet looks at the text caret while you type, not only at the mouse. |
| **Answer permission prompts from the pet** | Approve or deny with an explicit click on the bubble. This needs a hook that waits for the answer. |
| **petdex catalogue** | Browse and install pets that others share. |
| **Windows polish** | Hooks without Git Bash, no Alt+Tab entry, the pet on every virtual desktop, tests on real hardware. |
| **Linux** | The app on Linux desktops. |
| **Signed and notarized builds** | Manual installs without Gatekeeper or SmartScreen warnings. |

## Not affiliated

Deskchap is an independent project. It is not made, endorsed or supported by Anthropic or OpenAI. Claude and Claude Code are trademarks of Anthropic. Codex is a trademark of OpenAI.

## License

The code is under the [MIT License](LICENSE), except `tools/make_chap.py`, which draws Chap and is under CC BY-NC-ND 4.0 like Chap. The pet artwork has its own licenses, in each pet's `LICENSE.md` in [`pets/`](pets):

- **Chap** is under [CC BY-NC-ND 4.0](pets/chap/LICENSE.md). You can use it and share it unchanged, with credit to Lukash Magalinski and Deskchap. You cannot use it commercially or share changed versions. This also covers the other pictures of Chap: the app icons, the menu bar icon, the banner and the demo.
- **Tama, Pip, Puff, Byte and Smoky** are under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/legalcode) from version 1.0.0. You can use and change them, also commercially, with credit to Lukash Magalinski and Deskchap. Copies published before version 1.0.0 stay under CC0 1.0, as they were released.

Third-party components and credits are listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

# Architecture

Tamagent has two parts that ship from one repository:

| Part | Folder | What it does |
|---|---|---|
| **Claude Code plugin** | `plugin/` | Installs with `claude plugin install`. Sends Claude Code hook events to the app, starts the app when a session starts, downloads it on first use, and passes the plugin settings (`/config`) to it. |
| **Desktop app** | `app/` | A small Tauri 2 app for macOS and Windows. Draws the pet in a transparent, always-on-top window, watches Claude Code sessions, and opens the right session on click. |

The repository root is also a Claude Code plugin marketplace (`.claude-plugin/marketplace.json`). The pets that ship with Tamagent live in `pets/` (`tama`, the default, plus `pip`, `puff`, `byte` and `misha`). They are bundled with the app and also built into the binary. The plugin script tests live in `tests/plugin/`, outside the plugin, so they are not copied into every install.

This document describes the code as it is. When the code and this file disagree, fix one of them.

```mermaid
flowchart LR
    CC["Claude Code<br/>terminal, desktop app, VS Code"] -- "hook events (async)" --> EMIT["plugin/scripts/emit.sh"]
    EMIT -- "POST /hook, 4 fields, token" --> APP["Tamagent app<br/>127.0.0.1:47823"]
    CC -- "writes" --> REG["~/.claude/sessions/&lt;pid&gt;.json"]
    REG -- "read every second" --> APP
    CC -- "SessionStart hook (async)" --> START["plugin/scripts/start.sh"]
    START -- "download, launch, POST /config" --> APP
    PETS["~/.tamagent/pets<br/>~/.codex/pets<br/>bundled and built-in pets"] --> APP
    APP -- "click" --> JUMP["claude:// link, vscode:// link<br/>or terminal window"]
```

## Constants

| Name | Value |
|---|---|
| Product name | `Tamagent` (binary `Tamagent`, `Tamagent.exe` on Windows) |
| Plugin and marketplace name | `tamagent` |
| App identifier | `com.lukamaga.tamagent` |
| Local server | `http://127.0.0.1:47823` (loopback only) |
| GitHub repository | `lukamaga/tamagent` |
| Release assets the plugin downloads | `Tamagent-macos-universal.app.tar.gz`, `Tamagent-windows-x64.exe`, `SHA256SUMS` |
| Release assets for manual install | `Tamagent-macos-universal.dmg`, `Tamagent-windows-x64-setup.exe` |
| Install path, macOS | `$HOME/Applications/Tamagent.app` (`/Applications/Tamagent.app` is also found) |
| Install path, Windows | `%LOCALAPPDATA%\Programs\Tamagent\Tamagent.exe` (`%LOCALAPPDATA%\Tamagent\Tamagent.exe`, where the NSIS setup installs, is also found) |
| Token header file | `~/.tamagent/hook-header` (`%USERPROFILE%\.tamagent\hook-header` on Windows) |
| Outbox key file | `~/.tamagent/outbox-key` (`%USERPROFILE%\.tamagent\outbox-key` on Windows) |
| User pets folder | `~/.tamagent/pets/<id>/` |
| App settings | `settings.json` in the app config folder: `~/Library/Application Support/com.lukamaga.tamagent/` on macOS, `%APPDATA%\com.lukamaga.tamagent\` on Windows |

Environment variables:

| Variable | Read by | Meaning |
|---|---|---|
| `TAMAGENT_PORT` | app | Listen on this port instead of 47823. |
| `CLAUDE_CONFIG_DIR` | app | Claude Code's config folder. The app reads `sessions/` inside it, else `~/.claude/sessions/`. `start.sh` clears it before it launches the app, so a start from a session reads the same folder as a start at login or by hand. |
| `CLAUDE_CODE_ENTRYPOINT` | `emit.sh`, `register.ts` | Set by Claude Code. When it starts with `sdk` (`claude -p`, the Agent SDK), `emit.sh` posts nothing and `register.ts` does not poll. |
| `TAMAGENT_URL` | plugin scripts, `register.ts` | Talk to this base URL instead of `http://127.0.0.1:47823`. |
| `USERPROFILE`, `HOME` | `register.ts` | The folder that holds `.tamagent`: `USERPROFILE` when it is set (Windows), else `HOME`. |
| `TAMAGENT_APP` | `start.sh` | Full path of the app or exe to launch. When it is set and the file is missing, nothing is launched or downloaded. |
| `TAMAGENT_NO_DOWNLOAD` | `start.sh` | When set, even to an empty value, never download a release. |
| `CLAUDE_PLUGIN_DATA` | `start.sh` | Set by Claude Code. Holds the download stamp and the install lock; `~/.tamagent` when it is not set. |
| `CLAUDE_PLUGIN_OPTION_PET`, `_SIZE`, `_SHOW` | `start.sh` | Set by Claude Code from the plugin's `userConfig`, only for values the user saved. |

## Local HTTP protocol

The app listens on `127.0.0.1` only (`server.rs`, built on `tiny_http`).

| Method and path | Token | Body | Answer |
|---|---|---|---|
| `GET /health` | not needed | none | `200 {"name":"tamagent","version":"0.2.0"}` |
| `POST /hook` | needed | `{"hook_event_name": "Stop", "session_id": "...", "cwd": "...", "notification_type": "..."}`: the four fields `emit.sh` copies from the hook input, each only when present | `204`, empty body; `400` when the body is not JSON |
| `POST /config` | needed | `{"pet": "tama", "size": 120, "show": "with-claude"}` | `204`; `400` when the body is not JSON |
| `GET /state` | needed | none | `200` JSON for debugging and tests: `pet` (state, bubble, token), `petId`, `sessions`, `claudeRunning`, `visible`, `hiddenForNow`, `hitRects`, `settings` |
| `GET /outbox?session=<id>` | needed | none | `200 {"key":"...","messages":[...]}`: the outbox key and the compose messages queued for that session, removed as they are returned (see [Compose and voice](#compose-and-voice)); `400` when `session` is missing or not a valid session id; `503` when the app has no token or no outbox key |

**Token.** After the bind succeeds, the app makes a new random token (64 hex digits) and writes the line `X-Tamagent-Token: <token>` to `~/.tamagent/hook-header`, through a temporary file and a rename, with mode 0600 on macOS. On Windows the file is in the user profile folder. `/hook`, `/config`, `/state` and `/outbox` need that header. The plugin scripts send the file with `curl -H @<file>`, so the token never appears on a command line. If the file cannot be written, the app prints `tamagent: cannot write ...` on stderr and does not check the token.

**Outbox key.** Just before the token, the app writes a second random value (64 hex digits and a newline) to `~/.tamagent/outbox-key`, the same way. Only `/outbox` replies carry it, and the mod never sends it: it submits text only from a reply whose `key` equals the file's. Without a token or without the key file, `/outbox` answers `503` and records no poll, so sends fall back to the clipboard.

Refusals, checked in this order:

| Request | Answer |
|---|---|
| Has an `Origin` header (any web page) | `403` |
| `Host` is not `127.0.0.1`, `localhost` or `[::1]`, with any port (DNS rebinding) | `403` |
| `/hook`, `/config`, `/state` or `/outbox` without the right `X-Tamagent-Token` | `401` |
| Body larger than 64 KiB | `413` |
| Known path, wrong method | `405` |
| Unknown path | `404` |

A request with an `Origin` header, a foreign `Host` or without the right token is answered without reading its body. A request without `Host` is accepted, since browsers always send one. Requests are handled in order on one thread, except a request whose body is still on the socket (more than 1 KiB, chunked, or with `Expect`): it gets its own thread, so a client that stops sending cannot stall the others.

`/config` fields are all optional. Empty strings are ignored. `size` may be a number or a numeric string; it is rounded and clamped to 48 to 320. `show` is used only when it is `with-claude` or `always`.

The app never returns a hook decision. Hooks run with `"async": true`, so Claude Code does not read their output at all. A process that takes the port first cannot approve tools or inject text into a session: it does not know the outbox key, so the mod drops its replies. It does get the four fields the hooks send and the token in the mod's polls, which is worth nothing once the app that made it is gone.

## Sessions

The app builds its session table (`sessions.rs`) from two sources.

1. **Session registry.** Claude Code writes `~/.claude/sessions/<pid>.json` for every live session. A thread lists the folder every second and never opens the `*.key` files. It parses a `*.json` file again only when its modification time or size changed since the last read, or when the last read came less than 2 seconds after that modification time (a file system with coarse times can hide a quick rewrite that keeps both). Files larger than 256 KiB are skipped. The pid checks below run on every read.
   - Fields used: `pid`, `sessionId`, `cwd`, `kind`, `entrypoint` (`cli`, `claude-desktop`, `claude-vscode`, `sdk-*`), `hostSessionId` (`local_...` for the desktop app), `name`, `status` (`busy`, `idle`, `waiting`), `updatedAt`, `statusUpdatedAt`, `startedAt`.
   - Skipped: files without `sessionId`.
   - Ignored: a `kind` other than `interactive`, or an `entrypoint` that starts with `sdk` (`claude -p`, background and SDK sessions). The pet does not show these sessions, and hook events with their `session_id` are dropped. The set of ignored ids is replaced on every read.
   - A file counts only while its `pid` is alive and the process started no later than `startedAt` plus 60 seconds. A younger process means the pid was reused after the session died. When the start time cannot be read, this check is skipped.
   - On macOS the process must also run as the same user as the app. A pid that now belongs to another user is a dead session whose file was left behind.
   - A session that was in the registry is dropped after 2 reads in a row without it (file gone or process exited). A file that Claude Code is rewriting can be missing for one read, and that read must not drop the session or its `done` or `failed` mark.
   - The format is internal to Claude Code, so every field is optional and parsing never fails hard.
2. **Hook events** posted to `/hook`. They add what the registry does not have: a finished turn, a failure, a new prompt.
   - `emit.sh` posts only `hook_event_name`, `session_id`, `cwd` and `notification_type`, and the app reads only those. Prompts, tool input and the rest of the hook input never reach the app.
   - `session_id` must be 1 to 128 ASCII letters, digits, `-` or `_`; other events are dropped.
   - A `cwd` longer than 4096 bytes is ignored; the event still counts.
   - Events for ignored sessions are dropped.

| Hook event | Effect on the session | One-shot animation |
|---|---|---|
| `SessionStart` | create or refresh | `waving` |
| `UserPromptSubmit` | status `busy`, clear `done` and `failed` | `jumping` |
| `PermissionRequest`, `Notification` with `notification_type` `permission_prompt`, `elicitation_dialog` or `agent_needs_input` | status `waiting` | none |
| `PostToolUseFailure` | none | `failed` (one loop) |
| `Stop` | status `idle`, set `done` (unseen) | none |
| `StopFailure` | status `idle`, set `failed` (unseen) | none |
| `SessionEnd` | remove | none |
| anything else | ignored | none |

Rules:

- The registry wins for `status`. The status from hooks is used only while the registry has none for that session.
- Hooks win for `done` and `failed`. They are cleared when the user opens that session from the pet, when the session becomes `busy` again, or after 30 minutes.
- A registry `busy` clears `done` and `failed` only when its `statusUpdatedAt` is newer than the mark, so a stale read right after `Stop` does not wipe a fresh `done`. Without `statusUpdatedAt`, a change to `busy` clears them.
- A session known only from hooks (never seen in the registry) is dropped 2 hours after its last hook event, in case `SessionEnd` was lost.
- At most 32 sessions are known only from hooks. Before a new one is added, the one with the oldest last hook event is dropped.
- A session's label is the registry `name`, else the folder name of `cwd`, else `Claude`.

## Pet state

The pet shows one state for all sessions together, in this priority order:

| Priority | Condition | Animation row | Bubble |
|---|---|---|---|
| 1 | any session `waiting` | `waiting` (loops) | "Needs you" |
| 2 | any session `busy` | `running` (loops) | none |
| 3 | any unseen `failed` | `failed` (3 loops, then `idle`) | "Failed" |
| 4 | any unseen `done` | `review` (3 loops, then `idle`) | "Done" |
| 5 | otherwise | `idle` | none |

- The bubble shows the status text, a middle dot and the label of the top-ranked session in that state, for example `Done · claude-pet`.
- When more than one session needs attention (waiting, unseen failed or unseen done), it adds `+N`, where N is the number of the others: `Needs you · api +2`.
- The bubble stays after the 3 loops of `failed` and `review`, until the mark is cleared.
- A new `failed` or `done` mark changes the state's `token`, so the 3 loops play again.
- All texts are in English, in `texts.rs`.

One-shot animations (`waving`, `jumping`, one `failed` loop) play once on top of the current state and then return to it. While the user drags the pet, it plays `running-right` or `running-left` by direction.

While the pet window is hidden (the app sends `pet-visible` with `false`, or the page reports `visibilitychange` to hidden), the page stops its animation timer. On show it starts the current animation again from its first frame. `get_state` also says whether the window is visible, for a page that loads while it is hidden.

**Reduced motion.** When the system asks for reduced motion (`prefers-reduced-motion` in the webview, and on macOS also `defaults read com.apple.universalaccess reduceMotion`, checked every 30 seconds), each animation holds its first frame for the length of one loop, drag animations are off, and, when the webview reports `prefers-reduced-motion`, the bubble appears without its slide-in.

## Pets

A pet is a folder with `pet.json` and a sprite sheet, in the Codex pet format. [pets.md](pets.md) is the guide for pet makers; this is the summary.

- Cells of 192 x 208 pixels, 8 columns.
- Version 1: 9 rows, 1536 x 1872. Version 2: 11 rows, 1536 x 2288, with `"spriteVersionNumber": 2` in `pet.json`. Rows 9 and 10 hold 16 look directions, clockwise from up in steps of 22.5 degrees.
- Rows 0 to 8: `idle`, `running-right`, `running-left`, `waving`, `jumping`, `failed`, `waiting`, `running`, `review`.
- Frames per row: 6, 8, 8, 4, 5, 8, 6, 6, 6.
- Frame durations in milliseconds:

| Row | Durations |
|---|---|
| idle | 280, 110, 110, 140, 140, 320 |
| running-right, running-left | 120 each, last 220 |
| waving | 140 each, last 280 |
| jumping | 140 each, last 280 |
| failed | 140 each, last 240 |
| waiting | 150 each, last 260 |
| running | 120 each, last 220 |
| review | 150 each, last 280 |

`pet.json` fields (`pets.rs`):

| Field | Default | Rule |
|---|---|---|
| `id` | the folder name | |
| `displayName` | the id | shown in the menu |
| `description` | empty | |
| `spriteVersionNumber` | 1 | 1 or 2; accepted only when the image size agrees |
| `spritesheetPath` | `spritesheet.webp`, else `spritesheet.png` | relative, inside the pet folder, `.webp` or `.png` |
| `pixelArt` | `false` | `true` turns on nearest-neighbour scaling |

`pet.json` and the sheet must be regular files: devices, FIFOs and folders are refused, also behind a symlink. `pet.json` may be at most 64 KiB. The sheet's size is read from its first 4 KiB when the folders are scanned. The whole sheet, at most 32 MiB, is read when the pet is shown and goes to the webview as a `data:` URL.

Pets are searched in this order, and the first folder with a given `id` wins. Inside a folder, pets are sorted by folder name.

1. `~/.tamagent/pets/<id>/`
2. `~/.codex/pets/<id>/` (pets made with Create pet in Codex)
3. pets bundled with the app: the repository's `pets/` folder, copied to `pets/` in the app resources (`tauri.conf.json`, `bundle.resources`). Today that is `tama`, the default pet.
4. The five shipped pets built into the binary (`pets.rs`, `include_bytes!` of `pets/tama`, `pets/pip`, `pets/puff`, `pets/byte` and `pets/misha`). Each is added only when no folder has a pet with its id, for example for the bare Windows exe that the plugin downloads, which has no `pets` folder beside it.

The folders are scanned again every 15 seconds. A pet that fails to load is skipped, and the reason is printed once on stderr (`tamagent: skipping pet ...`).

The selected pet is the configured one, else the first pet in `~/.tamagent/pets`, else the first in `~/.codex/pets`, else `tama`, else the first pet found. Because of the built-in Tama there is always a pet; only if it failed to load would the window stay hidden.

**Look directions.** With a version 2 pet, the app uses the cursor position from the cursor poll (see Window). Only while the pet state is `idle`, it sends the position to the webview, at most every 100 ms and only when it moved. So the pet does not look around while a Done or Failed bubble shows, also after the 3 loops. The webview then picks a look cell. Inside a dead zone with a radius of 0.6 x the pet width around the pet centre it shows `idle`. Outside, it shows look cell `round(angle / 22.5) mod 16`, where `angle = atan2(dx, -dy)` in degrees from up, clockwise; cells 0 to 7 are row 9 and 8 to 15 are row 10. After 1.2 s without cursor movement it goes back to `idle`.

## Window

- Transparent, no decorations, no shadow, not resizable, always on top, hidden from the taskbar and the Dock (macOS activation policy `Accessory` and `LSUIElement` in `Info.plist`), not focusable, accepts the first click. On macOS it is on every Space.
- **Windows.** Windows gives a shown window a taskbar button again, so the app hides it again after every show. The window still shows in Alt+Tab and stays on one virtual desktop; that needs an owned or tool window, which the app does not use yet.
- **Size.** The pet is `size` logical pixels wide (default 120, range 48 to 320) and `size x 208 / 192` high, centred in the window. The window is `max(size, 220)` wide, so the bubble text fits, 40 pixels taller than the pet above it, for the bubble, and 52 pixels taller below it, for the hover pill, its gap and its shadow. A size change keeps the pet centre in place.
- **Bubble.** A dark pill (`rgba(22, 22, 26, 0.86)`, white 12 px system font, padding 4 x 10) just above the visible sprite. A long label is cut with an ellipsis; the `+N` count stays visible.
- **Click-through.** The webview reports hit rects: the union of the opaque pixels (alpha above 24) of all cells, plus 4 pixels, and the bubble. The app polls the cursor every 40 ms while it is within 150 logical pixels of the window, during a drag and while the compose window is open, else every 100 ms, and makes the window ignore the mouse whenever the cursor is outside them. Clicks on empty space go to the app underneath. During a drag the window never switches to click-through.
  - The cursor position comes straight from the system (`CGEventGetLocation` on macOS, `GetCursorPos` on Windows), not through the main thread. The window position and scale are cached and read again after a move, a resize or a scale change, and every 2 seconds. Click-through is set and the `hover` and `cursor` events are sent only when they change, so a poll where nothing changed does not wake the main thread.
  - On macOS the cursor comes in points and the window position in points times the window's own scale. The hit test divides the window position by that scale, so it also works with displays of different scale. On Windows both are physical pixels, divided by the window's scale.
- **Drag.** Press and move more than 4 pixels to drag with the system window drag. Without movement, the press is a click. A drag ends when the window has not moved for 350 ms; then the position is saved. Moves the app makes itself are ignored for 500 ms.
- **Position.** Saved as the pet centre in physical screen pixels, restored on start. If the saved point is outside every connected display, the pet goes to the bottom right corner of the primary display's work area: the window's right and bottom edges, not just the pet, 16 logical pixels from the edges, so a wide bubble and the pill are not cut off. When the restored window's bottom edge is below the work area of the display that holds the centre, the pet moves up until it is inside, so the pill is not under the Dock or taskbar (for example a pet saved before the window grew for the pill). The saved position is not changed. With displays of different scale, the restored position can land on another display; the pet stays visible.
- **Visibility.** Checked every 2 seconds. While Claude runs, the app remembers the pids of the Claude processes and checks only those; when one exited or is no longer Claude (Claude restarted with a new pid), it scans every process again. While none runs, it scans every process on each check when that decides the show rule (`with-claude` and no live registry session), so a Claude that starts shows the pet within 2 seconds, else every 20 seconds. With `show = "with-claude"` (default) the pet is visible while any process named `claude` or `Claude` (`claude.exe` on Windows, any case) runs, or while the registry lists a live session. The second rule covers a CLI installed with npm, which runs as `node`. Closing the Claude window keeps the desktop app running, so the pet stays until Claude quits. With `show = "always"` it is always visible. "Hide for now" hides it in both modes until the pet state changes, until "Show pet" in the menu, or until the app is launched again.
- **Single instance.** A second launch does not start a second app; it shows the pet again.

## Polling

What the app does in the background. With the pet visible and idle and the cursor away from it, an M3 MacBook Pro measured about 1.3 percent of one core for the app and 1.0 percent for its WebContent process. Most of that is WebKit drawing the idle animation, 5 to 6 frames a second; with a still pet the app uses about 0.4 percent. A CSS or Web Animations sprite animation costs the app less, but the window server then redraws at the display rate, which costs far more.

| Work | How often |
|---|---|
| Cursor poll (`cursor.rs`) | 40 ms near the pet (150 logical pixels), during a drag and while the compose window is open, else 100 ms. Calls the main thread only when something changed. |
| Window position and scale for the poll | after a move, a resize or a scale change, and every 2 s |
| Session registry | every second: list the folder, parse only changed files, check the pids |
| Claude processes | every 2 s for the remembered pids; all processes when one exited, and every 2 s while none runs and the pet waits for Claude (else every 20 s) |
| Reduced motion (macOS `defaults read`) | every 30 s |
| Pet folders | every 15 s |
| Pet animation | one timer per frame, stopped while the window is hidden |

## Click: open the right session

1. Rank sessions: `waiting` first (the one waiting longest first), then unseen `failed` (newest first), then unseen `done` (newest first), then `busy`, then `idle`, each with the latest `updatedAt` first.
2. Open the top one (`focus.rs`):

| Host | Detected by | How it is opened |
|---|---|---|
| Claude desktop app | `entrypoint` that starts with `claude-desktop`, or `local-agent`, and a `hostSessionId` | macOS: `open -b com.anthropic.claudefordesktop`, then `open "claude://code/continue?session=<hostSessionId>"`. Windows: open the same `claude://` link. |
| VS Code extension | `entrypoint` `claude-vscode` | `vscode://anthropic.claude-code/open?session=<sessionId>` |
| Terminal | `entrypoint` `cli`, or any other entrypoint with a `pid` | Walk `pid` and its parents, at most 32 steps, as described below. macOS: `open -a` the app bundle found. Windows: restore and bring to the front the window found. |
| No session | | Open the Claude desktop app: macOS `open -b com.anthropic.claudefordesktop`, Windows `claude://`. On Windows the link is opened only when a `claude:` handler is registered (`HKEY_CLASSES_ROOT\claude`); without one nothing opens and an error is logged, instead of a "get an app" dialog. |

The terminal walk:

- **macOS.** The walk starts at the parent of the session's process, because a session that the Claude app hosts runs from a background-only bundle inside that app. It skips processes of other users and runs `open -a` on the outermost `.app` bundle of the first process that runs inside one. When sysinfo cannot read a parent, for example the root-owned `login` between Terminal and the shell, `/bin/ps -o ppid=` gives it.
- **Windows.** The walk starts at the session's process and picks the first visible, unowned top-level window of a process on the walk. It stops at `explorer.exe` (a shell started from the Start menu or Win+R), and at a parent that started after its child, which is a reused pid. If Windows refuses `SetForegroundWindow`, the app sends an Alt key press and tries once more. Before it opens a link, it calls `AllowSetForegroundWindow(ASFW_ANY)`, so the app that handles the link can come to the front. With several windows in one Windows Terminal or VS Code process, the first one found wins.

3. Mark that session as seen.

Ids go into URLs only when they are 1 to 200 ASCII letters, digits, `-` or `_`. A desktop session without a valid `hostSessionId` opens the Claude app; a VS Code session without a valid id and a session without a `pid` do nothing.

`claude://code/continue` is the link the desktop app uses in its own Dock menu. It is not documented, so it may change. The terminal walk follows the idea of kill4n/codepets (MIT); see [THIRD_PARTY_NOTICES.md](../THIRD_PARTY_NOTICES.md).

## Compose and voice

Under the pet there is a small dark pill with two icons, like the Codex pet: **Write** (a pencil in a square) and **Speak** (a waveform), with a thin divider between them. The menu is not in the pill; it stays on right-click and on the tray icon. The pill is 36 logical pixels high, near-black at 90 percent with a hairline border, and sits centred 2 pixels under the pet's rectangle (the opaque pixels plus 4). It shows while the cursor is over the pet or the pill, with a 120 ms fade and a 2 pixel rise, and fades out 1.2 seconds after the cursor leaves. It hides during a drag and while the compose window is open. The pill is part of the pet window: the window is 52 logical pixels taller for it, and the pill's rectangle, from the bottom of the pet's rectangle, is one of the hit rectangles while it shows. The webview may not see the mouse while the window is not focused, so the cursor poll sends the cursor position (`hover` event) while it is over a hit rectangle, and `null` once when it leaves.

| Icon | Action |
|---|---|
| Write (pencil) | Opens the compose window with the text field focused. |
| Speak (waveform) | Opens the compose window and starts the system dictation into its text field: on macOS the built-in Dictation (`startDictation:` sent to the key window's first responder), on Windows voice typing (Win+H), sent only while the compose window is the foreground window, since Win+H types into whatever window has the keyboard. Both are free and part of the system. |

**Compose window.** A borderless, transparent window (label `compose`, always on top, focusable) as big as its panel plus 8 logical pixels around it for the shadow. The pet window sends the top of the pill and the top of the pet with `open_compose`, and the panel's top goes where the pill was, so the pill seems to widen into the panel. When the panel with 4 lines would not fit below inside the work area of the pet's display, the panel goes above the pet instead, its bottom 6 pixels above the pet. The panel is 320 logical pixels wide, less when the work area is narrower, centred on the pet. Whenever the panel's height changes, the page calls `compose_fit(height)`, and the app resizes the window and keeps the edge next to the pet in place: the top below the pet, the bottom above it, always inside the work area. The app emits `compose` to the pet window, `true` when the window opens and `false` when it closes, so the pill stays hidden meanwhile. The window is built off the main thread, like the size window. It is moved with a logical position on macOS, because tao converts a physical one with the window's own scale, and with physical pixels on Windows. Its capability (`capabilities/compose.json`) allows only event listening and closing itself.

The panel is one dark pill in the style of the hover pill, with no header:

- a round **target chip** on the left: the first letter of the target session and a dot coloured by its status (needs you, failed, done, working, idle), or `+` for a new session. A click opens a compact list inside the window, which grows to fit it: every session with a status dot, its label and its status word, plus **New session**. Arrow keys and Enter pick, Escape closes the list. The default target is the top-ranked session, the one a click would open;
- a text field that grows to 4 lines, with the placeholder `Message <label>`, or `Message Claude` for a new session. Enter sends, Shift+Enter adds a line, Escape closes;
- a waveform button that starts dictation again (`start_dictation`, which focuses the window first), and a round Send button with an up arrow in the coral accent (`#e07a5f`), dim until there is text.

An error shows as one small line under the field. The window closes after a send, on Escape, and when it loses focus while the text field is empty.

**Keyboard back (macOS).** When the window opens, and again whenever it gets the keyboard (a window left open with text while the user worked elsewhere), the app remembers the frontmost app; when Tamagent is already frontmost, it takes the app that owns the menu bar, which an accessory app does not take. When the window closes and Tamagent is still the active app, that app is activated again, so the keyboard goes back where it was. A click into another app closes the window too, and then that app keeps the keyboard. After a send that opens another app (the clipboard fallback or a new session) nothing is activated. Windows gives the keyboard back by itself.

**Delivery.** The text goes to the target session as a normal prompt, typed by you:

1. **Through the plugin's mod** (Claude Code 2.1.287 or later, which the Claude desktop app has). The plugin has a hooks module, `plugin/hooks/register.ts`. At `session.start` it reads the session id and, once a second with `$.clock.every`, asks the app `GET /outbox?session=<id>` with the token. The app answers `200 {"key":"...","messages":[{"id":"...","text":"...","created":<ms>}]}` and removes what it returned. When `key` equals the outbox key file, the mod hands each text to `$.prompt.submit`, which runs it as a turn of its own once the session is idle. The poll also tells the app the mod is alive: the app keeps the time of the last poll per session.
2. **Fallback**, when the target is no longer in the session table or no mod polled for it in the last 3 seconds (an older Claude Code, a terminal CLI before 2.1.287): the app copies the text to the clipboard, opens the session the way a click does, and shows the bubble `Copied · paste in <label>`.
3. **New session**: on macOS and Windows with the Claude desktop app, `claude://code/new?q=<text>` opens a new Code session with the text filled in (you press Enter there). Without the desktop app (on macOS `open -b com.anthropic.claudefordesktop` fails, on Windows no `claude:` handler), when the link would be longer than 16000 characters, or when the text is longer than 14336 UTF-16 code units (the Claude app keeps only that many of `q`), it falls back to the clipboard and the bubble `Copied`.

The text is trimmed; an empty text or one longer than 20000 characters is refused and the window shows why. Queued messages expire after 2 minutes. Nothing else can add to the outbox: only the compose window does, through a Tauri command, so the HTTP server has no way to put text into a session. `GET /outbox` needs the token like `/state`, and answers `{"key":"...","messages":[]}` for an unknown session.

After a send the bubble shows `Sent · <label>` for 3 seconds; the `Copied` bubbles also stay 3 seconds. All texts are in `texts.rs`.

Tauri commands: `open_compose(dictate, place)`, `compose_fit(height)`, `compose_targets` (the sessions ranked like a click, each with `id`, `label`, `status` and `kind`: `waiting`, `failed`, `done`, `busy` or `idle`, then `{"id":"new","kind":"new"}`), `compose_send(target, text)` and `start_dictation`.

## Menu

Right-click on the pet and the tray (menu bar) icon show the same native menu (`menu.rs`). On macOS the tray icon is a template image; on Windows it is the app icon. A left click on the tray icon also opens the menu.

| Item | What it does |
|---|---|
| Open session | Opens the top-ranked session |
| Sessions | Submenu: every session as `label · status`, sorted by status, then label; click to open |
| Pet | Submenu: every pet found, check mark on the current one |
| Size | Submenu: Tiny 64, Small 96, Medium 120, Large 176, Huge 240, then **Custom size...**, which carries the check mark and the value when the size is not a preset |
| Show | Submenu: With Claude, Always |
| Launch at login | Checkbox |
| Hide for now | Hides the pet; while hidden the item reads "Show pet". A second launch of the app, or on macOS a reopen (opening it again from Spotlight, Finder or Launchpad), also shows it again |
| Quit Tamagent | Quits |

Status words in the Sessions submenu: Needs you, Failed, Done, Working, Idle. Empty submenus show a disabled "No sessions" or "No pets found".

**Custom size.** "Custom size..." opens a small window, `size.html` (label `size`, 440 x 96, always on top). It has a slider from 48 to 320 and Reset (120). Moving the slider calls the `set_size` command, one request at a time with the newest value, so the pet resizes while you drag. A size change emits `size-changed` with the new width; the pet window rescales without loading the sprite sheet again. The window is built off the main thread, because creating a window inside a menu handler can deadlock on Windows. Escape closes it. Its capability (`capabilities/size.json`) allows only event listening and closing itself.

## Settings

`settings.json` in the app config folder (`settings.rs`): `pet` (empty means automatic), `size`, `show`, `position`, `launchAtLogin`, `lastPluginConfig`. It is written through a temporary file. Values a hand edit could break are repaired on load. For `launchAtLogin` the system is the truth: the app asks the autostart plugin (a LaunchAgent on macOS, the Run registry key on Windows) on start.

The plugin settings arrive with `POST /config` on every session start. The app applies a field only when it differs from `lastPluginConfig`, then stores the new `lastPluginConfig`. A change made in `/config` wins once, and a later change from the menu stays until `/config` changes again.

## Plugin

- `.claude-plugin/plugin.json`: name `tamagent`, display name `Tamagent`, MIT, `network.hosts` (`127.0.0.1`, `github.com`, `*.githubusercontent.com`), and `userConfig`:
  - `pet`: string, default empty (automatic);
  - `size`: number, 48 to 320, default 120;
  - `show`: string with `options` `with-claude` and `always`, default `with-claude`. `options` needs Claude Code 2.1.271 or later.
- `.claude-plugin/icon.png`: 512 x 512, the app icon.
- `hooks/hooks.json`: `"modules": ["./register.ts"]` and command hooks with `"async": true`:
  - `SessionStart` runs `sh start.sh; sh emit.sh` as one command;
  - `UserPromptSubmit`, `PermissionRequest`, `Notification`, `PostToolUseFailure`, `Stop`, `StopFailure` and `SessionEnd` run `sh emit.sh`.
- `hooks/register.ts`, the hooks module (Claude Code 2.1.287 or later; older versions skip it and still run the command hooks):
  - on `session.start`, after the default handler, it starts one poll timer per process (a new start replaces it), unless `CLAUDE_CODE_ENTRYPOINT` starts with `sdk`. Any failure there is caught, so the module never makes a session start fail;
  - every 1000 ms it asks `GET /outbox?session=<id>` with the header from the token file, one poll at a time (a poll still open after 10 ticks no longer holds up the next). The session id is read at each poll, so `/clear` is followed;
  - it reads the token file and the outbox key file once, and again after a `401` or a reply whose `key` is not the file's; that reply is dropped;
  - it submits each text with `$.prompt.submit({ text, asUser: true })`, one after another; errors are ignored.
- `scripts/emit.sh`:
  - exits at once when `CLAUDE_CODE_ENTRYPOINT` starts with `sdk` (`claude -p`, the Agent SDK) or when `curl` is missing;
  - copies `hook_event_name`, `session_id`, `cwd` and `notification_type` from stdin into a new JSON object with a POSIX `awk` step, values as they are, and drops the rest;
  - posts it to `/hook` with `curl -q -s --noproxy '*' --max-time 2`, plus `-H @<header file>` when the token file exists. On Windows the file is `%USERPROFILE%\.tamagent\hook-header`, passed through `cygpath -m`;
  - prints nothing and always exits 0.
  - A `claude -p` started inside a session inherits that session's entrypoint, so its events still reach the pet.
- `scripts/start.sh` never reads stdin, so `emit.sh` still gets the hook input after it. It prints nothing and always exits 0.
  1. If `/health` answers with `"name":"tamagent"`, post the config and exit.
  2. Otherwise launch the installed app. macOS looks in `~/Applications`, then `/Applications`. Windows looks for `%LOCALAPPDATA%\Tamagent\Tamagent.exe` (NSIS setup), then `%LOCALAPPDATA%\Programs\Tamagent\Tamagent.exe`. `CLAUDE_CONFIG_DIR` is cleared first. macOS starts it with `open -g`, Windows with `MSYS_NO_PATHCONV=1 MSYS2_ARG_CONV_EXCL='*' cmd /c start "" "<windows path>"`.
  3. If no app is installed, download the release asset for this system from `https://github.com/lukamaga/tamagent/releases/latest/download/` (HTTPS only), check it against `SHA256SUMS`, install it in the install path, and launch it.
     - One install at a time: the script takes the lock folder `install.lock` in the data folder with `mkdir`, which is atomic, and removes it on exit. A lock older than 60 minutes counts as stale. Without the lock it does nothing.
     - At most one download attempt per hour, counted with the stamp file `last-download-attempt`.
  4. Wait up to 5 seconds for `/health`, then post the config.
- Both scripts post with the token header from the token file when it exists.
- The config body has only the options Claude Code exported; `size` is sent as an integer. Claude Code does not export defaults, so the app uses its own, which are the same.
- Both scripts run under `sh` on macOS and under Git Bash on Windows, which is the shell Claude Code uses for hooks there.
- `tests/plugin/run.sh`, at the repository root, runs the script tests against a stub server, under every shell it finds: `sh tests/plugin/run.sh`.

## Release

`.github/workflows/release.yml` runs on a `v*` tag that matches the version in `tauri.conf.json` and `Cargo.toml`. It builds a universal macOS app (`npx tauri build --target universal-apple-darwin --bundles app,dmg`, signed ad hoc, not notarized) and the Windows exe and NSIS setup, and publishes them with `SHA256SUMS`. `SHA256SUMS` comes from the same release, so it catches broken downloads; it does not prove who published them.

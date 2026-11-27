# Security

## Report a vulnerability

Report it privately through GitHub: open the [Security tab](https://github.com/lukamaga/tamagent/security) of this repository and choose **Report a vulnerability** ([direct link](https://github.com/lukamaga/tamagent/security/advisories/new)). Please do not open a public issue.

Include the Tamagent version, your system, and the steps or a small script that shows the problem. The reply comes in the advisory.

Only the latest release gets fixes.

## Threat model

Tamagent runs on your own machine, as your user. It watches Claude Code and acts only when you ask it to: text you write or dictate in its compose window goes to the session you picked.

- **Local server.** The app listens on `127.0.0.1:47823` only. Requests with an `Origin` header (web pages) and requests with a `Host` other than `127.0.0.1`, `localhost` or `[::1]` (DNS rebinding) get 403. Bodies over 64 KiB get 413. A request whose body is still arriving gets its own thread, so a client that stops sending cannot block the others.
- **Token.** At every start, after it binds the port, the app writes a new random token to `~/.tamagent/hook-header` (mode 0600 on macOS; on Windows the file is in your user profile folder). `/hook`, `/config`, `/state` and `/outbox` answer 401 without the `X-Tamagent-Token` header; `/health` stays open. The scripts pass the file to `curl -H @file`, so the token does not show in the process list. Other users on the machine cannot read your sessions or post events. A program running as you can read the file: it can change what the pet shows and its pet, size and show settings, and it can take compose text that is still queued, so that text never reaches the session. It cannot add text to a session (see below). If the app cannot write the file, it logs that and does not check the token.
- **Minimal hook data.** Claude Code gives each hook the full event, with prompts and tool input. `emit.sh` posts only `hook_event_name`, `session_id`, `cwd` and `notification_type`; the rest never leaves the script. The app keeps these fields in memory only. It drops events whose session id is not 1 to 128 ASCII letters, digits, `-` or `_`, ignores a `cwd` over 4096 bytes and keeps at most 32 sessions known only from hooks.
- **Hooks cannot act.** Every hook is async, so Claude Code neither waits for it nor reads its output. Neither the app nor a program that takes its port can approve or deny a tool.
- **Only the compose window sends text.** The app queues text only from its own compose window, through a Tauri command; the HTTP server has no way to add text. The plugin's hooks module polls `GET /outbox` and submits a reply only when it carries the outbox key, a second secret the app writes to `~/.tamagent/outbox-key` (mode 0600) at every start. The module reads the key from the file and never sends it, so a program that takes port 47823 first cannot put text into a session. Queued text expires after 2 minutes.
- **Session files are untrusted input.** The app reads `~/.claude/sessions/*.json` (at most 256 KiB each) and never the `*.key` files. Every field is optional. On macOS a file counts only while its process runs as you, so a pid reused by another user is not a live session, and a click never opens another user's app. Ids go into a `claude://` or `vscode://` link only when they are 1 to 200 ASCII letters, digits, `-` or `_`.
- **Pets are untrusted files.** `pet.json` is read as data and may be at most 64 KiB. `pet.json` and the sheet must be regular files, so a FIFO or a device behind a symlink is never opened. `spritesheetPath` must stay inside the pet folder, and the sheet must be WebP or PNG of the exact size for its version and at most 32 MiB. The pet window has a strict Content Security Policy; besides the app's own commands it may only listen to events and start a window drag. The Pet size window may only call the app's commands, listen to size changes and close itself.
- **Downloads.** The plugin downloads the app over HTTPS from this repository's GitHub Releases and checks it against `SHA256SUMS` from the same release. That catches a broken download, not a compromised release or account. One install runs at a time (a lock folder in the plugin's data folder), so sessions that start together do not mix their downloads. The macOS app is signed ad hoc and not notarized; the Windows app is not signed.

Out of scope: an attacker who already runs code as your user, another program (also one of another user) that takes port 47823 first (it then gets the four hook fields, the pet stops showing states and compose text falls back to the clipboard), and changes to Claude Code's undocumented session files or `claude://` links.

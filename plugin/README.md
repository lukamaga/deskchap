# Deskchap plugin for Claude Code

This plugin connects Claude Code to the Deskchap desktop pet on macOS and Windows. The pet shows when a session is working, done, failed or waiting for you, and a click on it opens that session.

**Beta:** this is the first public version and it is still being tested. See the [known limitations](https://github.com/lukamaga/deskchap#known-limitations) before you rely on it.

## Use cases

- **Run several sessions at once.** The pet shows which one is waiting for you, and a click opens exactly that session.
- **Step away from the computer.** When you come back, the bubble tells you which task is done, which one failed and why.
- **Hand off a task without switching windows.** Type or dictate it to the pet, and it goes to the session you pick, or to a queue that runs one task after another.

## Install

```sh
claude plugin marketplace add lukamaga/deskchap
claude plugin install deskchap@deskchap
```

Requires Claude Code 2.1.271 or later. On Windows, Claude Code must run hooks with Git Bash (Git for Windows), and `curl` must be on the `PATH`. Without Git Bash the hooks do nothing and give no error.

## What it does

- **On session start** (`scripts/start.sh`): if the app answers on `http://127.0.0.1:47823/health`, it sends your settings to the app. If not, it launches the installed app. If no app is installed, it downloads the latest release from GitHub (`github.com`, which redirects to `*.githubusercontent.com`), checks it against `SHA256SUMS`, installs it and launches it. The release is the Deskchap app, built from `app/` in this repository by `.github/workflows/release.yml`. It runs one install at a time and tries a download at most once per hour.
  - macOS: `~/Applications/Deskchap.app` (`/Applications/Deskchap.app` is also found)
  - Windows: `%LOCALAPPDATA%\Programs\Deskchap\Deskchap.exe` (`%LOCALAPPDATA%\Deskchap\Deskchap.exe` from the setup is also found)
- **On every event** (`scripts/emit.sh`): it posts a few fields of the hook input to the app on `127.0.0.1`: `hook_event_name`, `session_id`, `cwd` and `notification_type`, and for `StopFailure` also `error`, the kind of error (for example `rate_limit` or `server_error`), only when it is 1 to 40 lowercase letters or `_`. The pet shows it as the reason, for example `Limit` or `Server error`. Prompts, tool input, `error_details`, messages and the rest stay in the script. Runs whose `CLAUDE_CODE_ENTRYPOINT` starts with `sdk` (`claude -p`, the Agent SDK) send nothing. Events: `SessionStart`, `UserPromptSubmit`, `PermissionRequest`, `Notification`, `PostToolUseFailure`, `Stop`, `StopFailure`, `SessionEnd`.
- **Token.** The app writes a token header to `~/.deskchap/hook-header` (`%USERPROFILE%\.deskchap\hook-header` on Windows) at every start. Both scripts send that file with `curl -H @file`; without it the app answers 401.

All command hooks are async. Claude Code does not wait for them and does not read their output, so the app can never approve a tool. The scripts print nothing and always exit 0. `start.sh` clears `CLAUDE_CONFIG_DIR` before it launches the app, so the app always reads the same session folder. Nothing leaves your machine except the release download from GitHub.

## Send text to a session

The pet has a compose window: click Write or Speak under the pet, type or dictate, and send. The plugin's hooks module, `hooks/register.ts`, delivers that text:

- When a session starts, it begins to ask the app `GET /outbox?session=<id>` once a second, with the token from `~/.deskchap/hook-header` (`%USERPROFILE%\.deskchap\hook-header` on Windows).
- The app's reply carries the outbox key from `~/.deskchap/outbox-key`. The module never sends that key and drops a reply without it, so another program on the port cannot add text to a session. After a 401 or a wrong key it reads both files again, since the app writes new ones at each start.
- Each text the app returns is submitted to the session as your own prompt (`$.prompt.submit` with `asUser`), in order. It starts a turn of its own once the session is idle.
- Only the app queues text: what you write or dictate in the compose window, the watchdog's "Continue where you stopped." and, with Second opinion on, a review's findings, which the app frames as untrusted notes from an automated review to check against the code. The app's HTTP server has no way to add any. Errors are ignored quietly, for example while the app is not running.
- Each poll also reports activity for the pet's watchdog, as query parameters: `activity`, the time of the last `turn.start`, `turn.step` (each piece of a response counts), `tool.call` or `session.append` event (or of the first poll) in epoch milliseconds; `tool`, `1` while a tool call is running, else `0`; and `limit_reset`, when work can go on after a used-up limit: the latest reset in epoch seconds of the rate limits in `$.session.usage()` that are at 100 percent, read at most every 30 seconds and left out when there is none or one of them has no reset time. The app uses them to tell a stuck session from a busy one and to show when a limit resets. The hooks only count events and never change them.
- Runs whose `CLAUDE_CODE_ENTRYPOINT` starts with `sdk` (`claude -p`, the Agent SDK) do not poll, and neither do runs with `DESKCHAP_OFF` set, such as the app's own reviews.

This needs Claude Code 2.1.287 or later, which the Claude desktop app has. Older versions skip the module and run only the command hooks; the app then copies the text to the clipboard and opens the session, so you paste it there.

The end-to-end test for the module runs a real interactive session against a stub app: `python3 tests/plugin/mod_e2e.py [path to claude]`. It skips when no Claude Code 2.1.287 or later is found.

## Settings

Change them with `/config` in Claude Code, or with `/plugin configure deskchap@deskchap`.

| Setting | Values | Default |
|---|---|---|
| `pet` | pet id, empty for automatic | empty |
| `size` | pet width in pixels, 48 to 320 | 120 |
| `show` | `with-claude` or `always` | `with-claude` |

The app also has the same settings in its own menu. A change in `/config` wins once; a later change in the menu stays until `/config` changes again.

## Environment overrides

For development and tests:

| Variable | Meaning |
|---|---|
| `DESKCHAP_URL` | base URL of the app instead of `http://127.0.0.1:47823`: `http://127.0.0.1:<port>`, `http://localhost:<port>` or `http://[::1]:<port>`. With any other value nothing is sent |
| `DESKCHAP_APP` | full path of the app or exe to launch; nothing is downloaded when it is set |
| `DESKCHAP_NO_DOWNLOAD` | when set, never download a release |
| `DESKCHAP_OFF` | when set to a non-empty value, the scripts and the hooks module do nothing: no file reads, no requests. The app sets it for its own review runs |

The download stamp and the install lock are kept in `${CLAUDE_PLUGIN_DATA}`, or in `~/.deskchap` when that is not set. A lock older than an hour counts as stale.

The tests for these scripts live outside the plugin, in `tests/plugin/` at the repository root: `sh tests/plugin/run.sh`. With Node 22.6 or later it also tests the hooks module with a fake engine (`tests/plugin/mod_unit.mjs`).

## Uninstall

```sh
claude plugin uninstall deskchap@deskchap
```

Then quit the pet from its menu and delete the app from the install path above.

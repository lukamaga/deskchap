# Tamagent plugin for Claude Code

This plugin connects Claude Code to the Tamagent desktop pet on macOS and Windows. The pet shows when a session is working, done, failed or waiting for you, and a click on it opens that session.

## Install

```sh
claude plugin marketplace add lukamaga/tamagent
claude plugin install tamagent@tamagent
```

Requires Claude Code 2.1.271 or later. On Windows, Claude Code must run hooks with Git Bash (Git for Windows), and `curl` must be on the `PATH`. Without Git Bash the hooks do nothing and give no error.

## What it does

- **On session start** (`scripts/start.sh`): if the app answers on `http://127.0.0.1:47823/health`, it sends your settings to the app. If not, it launches the installed app. If no app is installed, it downloads the latest release from GitHub, checks it against `SHA256SUMS`, installs it and launches it. It runs one install at a time and tries a download at most once per hour.
  - macOS: `~/Applications/Tamagent.app` (`/Applications/Tamagent.app` is also found)
  - Windows: `%LOCALAPPDATA%\Programs\Tamagent\Tamagent.exe` (`%LOCALAPPDATA%\Tamagent\Tamagent.exe` from the setup is also found)
- **On every event** (`scripts/emit.sh`): it posts four fields of the hook input to the app on `127.0.0.1`: `hook_event_name`, `session_id`, `cwd` and `notification_type`. Prompts, tool input and the rest stay in the script. Runs whose `CLAUDE_CODE_ENTRYPOINT` starts with `sdk` (`claude -p`, the Agent SDK) send nothing. Events: `SessionStart`, `UserPromptSubmit`, `PermissionRequest`, `Notification`, `PostToolUseFailure`, `Stop`, `StopFailure`, `SessionEnd`.
- **Token.** The app writes a token header to `~/.tamagent/hook-header` (`%USERPROFILE%\.tamagent\hook-header` on Windows) at every start. Both scripts send that file with `curl -H @file`; without it the app answers 401.

All hooks are async. Claude Code does not wait for them and does not read their output, so the app can never approve a tool or add text to a session. The scripts print nothing and always exit 0. `start.sh` clears `CLAUDE_CONFIG_DIR` before it launches the app, so the app always reads the same session folder. Nothing leaves your machine except the release download from GitHub.

## Settings

Change them with `/config` in Claude Code, or with `/plugin configure tamagent@tamagent`.

| Setting | Values | Default |
|---|---|---|
| `pet` | pet id, empty for automatic | empty |
| `size` | pet width in pixels, 64 to 320 | 120 |
| `show` | `with-claude` or `always` | `with-claude` |

The app also has the same settings in its own menu. A change in `/config` wins once; a later change in the menu stays until `/config` changes again.

## Environment overrides

For development and tests:

| Variable | Meaning |
|---|---|
| `TAMAGENT_URL` | base URL of the app instead of `http://127.0.0.1:47823` |
| `TAMAGENT_APP` | full path of the app or exe to launch; nothing is downloaded when it is set |
| `TAMAGENT_NO_DOWNLOAD` | when set, never download a release |

The download stamp and the install lock are kept in `${CLAUDE_PLUGIN_DATA}`, or in `~/.tamagent` when that is not set. A lock older than an hour counts as stale.

The tests for these scripts live outside the plugin, in `tests/plugin/` at the repository root: `sh tests/plugin/run.sh`.

## Uninstall

```sh
claude plugin uninstall tamagent@tamagent
```

Then quit the pet from its menu and delete the app from the install path above.

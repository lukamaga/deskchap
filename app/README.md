# Deskchap desktop app

The Tauri 2 app that draws the pet. The contract is [docs/architecture.md](../docs/architecture.md).

## Layout

| Path | What it is |
|---|---|
| `src/` | Frontend: plain HTML, CSS and JS, no bundler. Uses `window.__TAURI__`. |
| `src-tauri/src/lib.rs` | App setup, shared state, background threads, commands. |
| `src-tauri/src/server.rs` | HTTP server on `127.0.0.1:47823` (`/health`, `/hook`, `/config`, `/state`) and the token file `~/.deskchap/hook-header`. |
| `src-tauri/src/sessions.rs` | Session registry reader, hook effects, ranking, pet state. |
| `src-tauri/src/pets.rs` | Pet discovery and validation (sprite versions 1 and 2), and the built-in pets. |
| `src-tauri/src/settings.rs` | `settings.json` and the `/config` merge rule. |
| `src-tauri/src/visibility.rs` | The "with Claude" show rule. |
| `src-tauri/src/focus.rs` | Click routing: `claude://`, `vscode://`, terminal windows. |
| `src-tauri/src/menu.rs` | The native menu (right-click and tray). |
| `src-tauri/src/geometry.rs` | Window size, position restore, drag tracking. |
| `src-tauri/src/texts.rs` | User-facing strings (English). |
| `src-tauri/src/opinion.rs` | Second opinion in the app: snapshots on the git worker, reviews, the review window and its commands. |
| `src-tauri/src/review.rs` | Second opinion rounds, finding parsing, the message to the author, the cache in `~/.deskchap/reviews.json`. |
| `src-tauri/src/snapshot.rs` | Git snapshots with a temporary index, the diff and its filters. |
| `src-tauri/src/reviewer.rs` | Finding and running the Codex and Claude CLIs. |
| `src-tauri/src/proc.rs` | Runs a program with a time limit, off the main thread. |

Bundled pets come from `../pets/` and land in `pets/` inside the app resources. The six shipped pets are also built into the binary from `../pets/`, so the bare Windows exe, which has no resources folder, still has them. Chap is the default. The icons in `src-tauri/icons/` come from `../tools/make_icon.py`.

## Build

Needs Node 20, Rust 1.90 or later (Tauri 2.12 needs it) and, on macOS, Xcode command line tools. The app runs on macOS 11 or later (`minimumSystemVersion` in `tauri.conf.json`). It is built for Windows 10 and 11 with WebView2, but not yet tested on a Windows machine.

```sh
cd app
npm ci
npx tauri build --bundles app      # macOS: src-tauri/target/release/bundle/macos/Deskchap.app
npx tauri build --bundles nsis     # Windows: installer under src-tauri/target/release/bundle/nsis/
```

These build for your own CPU. The release workflow builds a universal macOS app (Apple silicon and Intel) and checks both architectures with `lipo`:

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
npx tauri build --target universal-apple-darwin --bundles app,dmg
# src-tauri/target/universal-apple-darwin/release/bundle/macos/Deskchap.app and bundle/dmg/
```

The macOS build is signed ad hoc (`signingIdentity: "-"`), not notarized.

## Test

```sh
cd app/src-tauri
cargo test                       # unit tests, including a real socket test of the server
cargo test -- --ignored          # machine-dependent: walks the parent processes of the test run
```

Smoke test against a built app, from `app/`, on a spare port and with an empty session registry. Quit Deskchap first: a second copy only tells the running one to show the pet, then exits. `HOME` points to the scratch folder too, so the test writes its token file and settings there and leaves yours alone. WebKit still writes its cache under the real `~/Library`.

```sh
smoke=/tmp/deskchap-smoke
mkdir -p "$smoke/sessions"
HOME="$smoke" DESKCHAP_PORT=47901 CLAUDE_CONFIG_DIR="$smoke" \
  src-tauri/target/release/bundle/macos/Deskchap.app/Contents/MacOS/Deskchap &
sleep 2
curl -s http://127.0.0.1:47901/health
curl -s -o /dev/null -w '%{http_code}\n' http://127.0.0.1:47901/state      # 401: no token
curl -s -H @"$smoke/.deskchap/hook-header" -X POST \
  --data '{"hook_event_name":"PermissionRequest","session_id":"s1","cwd":"/tmp/demo"}' \
  http://127.0.0.1:47901/hook
curl -s -H @"$smoke/.deskchap/hook-header" http://127.0.0.1:47901/state
kill %1
```

## Environment

| Variable | Meaning |
|---|---|
| `DESKCHAP_PORT` | Listen on this port instead of 47823. |
| `CLAUDE_CONFIG_DIR` | Claude Code's own config folder. The app reads `sessions/` inside it, else `~/.claude/sessions/`. |

## Notes

- The app reads only `~/.claude/sessions/*.json`, never the `*.key` files.
- A registry file counts only while its `pid` is alive and the process is not younger than the session (reused pids). On macOS the process must also run as the same user as the app.
- A registry session is dropped after 2 reads in a row without it, so one torn read does not lose its done or failed mark.
- Registry sessions with a `kind` other than `interactive` or an `sdk*` entrypoint are ignored, and so are hook events for them.
- Hook session ids must be 1 to 128 of `A-Z a-z 0-9 - _`. At most 32 hook-only sessions (never seen in the registry) are kept; they are dropped 2 hours after their last hook event.
- `/state` also returns the hit rects the frontend reported, which shows that the webview loaded the pet.
- After the bind, the app writes the outbox key to `~/.deskchap/outbox-key`, then `X-Deskchap-Token: <token>` to `~/.deskchap/hook-header` (both mode 0600). `/hook`, `/config`, `/state` and `/outbox` answer 401 without the token. If the token file cannot be written, the check is off. Without the token or the key, `/outbox` answers 503.
- Requests with a `Host` other than `127.0.0.1`, `localhost` or `[::1]` get 403, like requests with `Origin`. Bodies over 64 KiB get 413.

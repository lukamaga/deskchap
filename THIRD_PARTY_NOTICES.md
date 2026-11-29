# Third-party notices

Deskchap's own code is under the MIT License ([LICENSE](LICENSE)), except `tools/make_chap.py`, which holds Chap's pixel art as code and is under CC BY-NC-ND 4.0 like Chap. The pet artwork has its own licenses: Chap is under CC BY-NC-ND 4.0 ([pets/chap/LICENSE.md](pets/chap/LICENSE.md)), and Tama, Pip, Puff, Byte and Smoky are under CC BY 4.0 (each pet's `LICENSE.md` in [pets/](pets)). This file lists the work by others that Deskchap uses or learned from.

## Ideas and formats

| Source | License | What Deskchap takes from it |
|---|---|---|
| [kill4n/codepets](https://github.com/kill4n/codepets), `src-tauri/src/focus.rs` | MIT | The idea of walking the parent processes of a terminal session up to the outermost `.app` bundle and activating it with `open`, which needs no Automation permission. Deskchap reimplements it in [`app/src-tauri/src/focus.rs`](app/src-tauri/src/focus.rs), with a credit in the code. No code was copied. |
| Codex pet format, from OpenAI's `hatch-pet` skill for Codex | Apache-2.0 | The layout of `pet.json` and of the sprite sheet: cell size, rows, frame counts, frame durations and look directions. Deskchap reads this format; it copies no code or art from the skill or from Codex. |

## Rust crates

Direct dependencies of the app (`app/src-tauri/Cargo.toml`), at the versions in `Cargo.lock`:

| Crate | Version | License | Used for |
|---|---|---|---|
| [tauri](https://github.com/tauri-apps/tauri) | 2.12.7 | Apache-2.0 OR MIT | windows, webview, tray, menus |
| [tauri-build](https://github.com/tauri-apps/tauri) | 2.7.6 | Apache-2.0 OR MIT | build script |
| [tauri-plugin-single-instance](https://github.com/tauri-apps/plugins-workspace) | 2.5.5 | Apache-2.0 OR MIT | one running app |
| [tauri-plugin-autostart](https://github.com/tauri-apps/plugins-workspace) | 2.7.0 | Apache-2.0 OR MIT | launch at login |
| [tauri-plugin-opener](https://github.com/tauri-apps/plugins-workspace) | 2.7.3 | Apache-2.0 OR MIT | opening `claude://` and `vscode://` links |
| [tiny_http](https://github.com/tiny-http/tiny-http) | 0.12.0 | MIT OR Apache-2.0 | the local HTTP server |
| [sysinfo](https://github.com/GuillaumeGomez/sysinfo) | 0.37.2 | MIT | process list: live sessions, Claude running, parent walk |
| [imagesize](https://github.com/Roughsketch/imagesize) | 0.14.0 | MIT | sprite sheet size checks |
| [base64](https://github.com/marshallpierce/rust-base64) | 0.22.1 | MIT OR Apache-2.0 | sprite sheet as a data URL |
| [serde](https://github.com/serde-rs/serde) | 1.0.229 | MIT OR Apache-2.0 | settings and JSON |
| [serde_json](https://github.com/serde-rs/json) | 1.0.154 | MIT OR Apache-2.0 | JSON |
| [windows-sys](https://github.com/microsoft/windows-rs) (Windows only) | 0.60.2 | MIT OR Apache-2.0 | bringing a terminal window to the front, checking for a `claude:` link handler |

The release binaries also contain the dependencies of these crates: about 240 crates on macOS and 250 on Windows. Nearly all are under MIT, Apache-2.0 or both. The exceptions, all unmodified and published on crates.io with their sources:

| License | Crates |
|---|---|
| MPL-2.0 | `cssparser`, `cssparser-macros`, `selectors`, `dtoa-short`, `option-ext` |
| BSD-3-Clause, alone or with MIT | `alloc-no-stdlib`, `alloc-stdlib`, `brotli`, `brotli-decompressor` |
| Unicode-3.0 | the ICU4X crates (`icu_*`, `litemap`, `potential_utf`, `tinystr`, `writeable`, `yoke`, `zerofrom`, `zerotrie`, `zerovec` and their derive crates) |
| (MIT OR Apache-2.0) AND Unicode-3.0 | `unicode-ident` |
| Zlib | `foldhash` |

The MPL-2.0 crates are used as published. Their source code is available on crates.io and in their repositories.

To list every crate with its license for one system:

```sh
cd app/src-tauri
cargo tree --target aarch64-apple-darwin -e normal --prefix none --format "{p} {l}" | sort -u
cargo tree --target x86_64-pc-windows-msvc -e normal --prefix none --format "{p} {l}" | sort -u
```

## npm packages

Build tools only. Nothing from npm ships in the app: the pet window is plain HTML, CSS and JS, and the Tauri JS API comes with the `tauri` crate.

| Package | Version | License | Used for |
|---|---|---|---|
| [@tauri-apps/cli](https://github.com/tauri-apps/tauri) and its per-platform binaries | 2.12.6 | Apache-2.0 OR MIT | building and bundling the app |

## Runtime components

| Component | Notes |
|---|---|
| WebView2 (Windows), WKWebView (macOS) | The system webviews that draw the pet window. They are part of the operating system and are not shipped with Deskchap. |
| `curl`, `sh`, `tar`, `shasum` or `sha256sum` | System tools the plugin scripts call. They are not shipped with Deskchap. |

## Trademarks

Claude and Claude Code are trademarks of Anthropic. Codex is a trademark of OpenAI. Deskchap is an independent project and is not affiliated with either company.

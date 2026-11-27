# Contributing

Bug reports, fixes and new pets are welcome.

## Report a bug

Open an issue with:

- your system and its version, for example macOS 15.5 or Windows 11 24H2;
- the Claude Code version (`claude --version`) and where the session runs: terminal, Claude desktop app or VS Code;
- the app version (`curl -s http://127.0.0.1:47823/health`);
- what you did, what you expected and what happened;
- if it is about the pet's state, the output of `curl -s -H @"$HOME/.tamagent/hook-header" http://127.0.0.1:47823/state`. Remove session names and folders you do not want to share.

Security problems go through [SECURITY.md](SECURITY.md), not public issues.

## Propose a change

For anything larger than a small fix, open an issue first, so we can agree on the approach before you write the code. Then fork the repository, make a branch and open a pull request.

Before you open it, run the checks that CI runs:

```sh
cd app/src-tauri
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cd ../..
sh tests/plugin/run.sh
python3 tests/app/smoke.py app/src-tauri/target/debug/Tamagent   # quit a running Tamagent first
claude plugin validate --strict ./plugin
claude plugin validate --strict .
```

## Rules

- [docs/architecture.md](docs/architecture.md) describes how Tamagent behaves. If your change changes the behaviour, update it in the same pull request.
- Hooks stay async, and the app never answers a hook with a decision. The pet watches Claude Code; it does not act for you.
- `emit.sh` sends only the hook fields the app reads. Do not forward prompts, tool input or other hook data to the app.
- No telemetry and no network access besides the release download.
- User-facing strings live in `app/src-tauri/src/texts.rs`. The app is in English.
- Write plain, short English in docs and comments. Do not use em or en dashes; CI fails on them.
- Tama is drawn by `tools/make_tama.py`. Change the script and run it again instead of editing the images.

## Pets and art

Add only art you made or have the rights to share, with its license. Art for Tama is CC0 1.0 like the rest of Tama. Do not add the built-in pets that come with Codex.

## License

By contributing you agree that your code is released under the [MIT License](LICENSE), and changes to the Tama artwork under [CC0 1.0](pets/tama/LICENSE.md).

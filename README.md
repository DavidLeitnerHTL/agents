# Agents

A calm live view of the AI agents on this PC: Claude sessions, the Codex accounts, the ChatGPT stand-ins (CoS) and the
reviewer, with the usage limit of every account.

The app only shows what [V-Notch](https://github.com/DavidLeitnerHTL/V-Notch) publishes in `%LOCALAPPDATA%\V-Notch\agents.json` and sends actions (focus, open the
transcript, stop) back to V-Notch's loopback server. Without V-Notch running it waits.

## Build

Needs Rust (stable, MSVC), Node and the WebView2 runtime.

    npm install
    npx tauri build --no-bundle

Tests: `npm test` (front end) and `cargo test` in `src-tauri`.

Set `AGENTS_SNAPSHOT` to a JSON file to run against a fixture, e.g. `src/fixtures/busy.json`.

## Licence

MIT

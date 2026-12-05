# Agents

A calm live view of the AI agents on this PC: Claude sessions, the Codex accounts, the ChatGPT stand-ins (CoS) and the
reviewer, with the usage limit of every account.

The Live tab shows what [V-Notch](https://github.com/DavidLeitnerHTL/V-Notch) publishes in `%LOCALAPPDATA%\V-Notch\agents.json` and sends actions (focus, open the
transcript, stop) back to V-Notch's loopback server. Without V-Notch running, Live waits.

The Tokens tab reads local Claude and Codex transcripts in the background and stores their usage in
`%LOCALAPPDATA%\Agents\usage` so imported history survives transcript cleanup. CoS tool-session and visible-text
estimates appear separately from the recorded totals. Source coverage shows the dates available to the ledger.
Run `agents.exe --scan-usage` for a one-time scan with no window. In PowerShell, use `Start-Process` with
`-Wait` and `-RedirectStandardOutput` to capture its JSON report.

## Build

Needs Rust (stable, MSVC), Node and the WebView2 runtime.

    npm install
    npx tauri build --no-bundle

Tests: `npm test` (front end) and `cargo test` in `src-tauri`.

Set `AGENTS_SNAPSHOT` to a JSON file to run against a fixture, e.g. `src/fixtures/busy.json`.

## Licence

MIT

# Agents

A calm live view of the AI agents on this PC: Claude sessions, the Codex accounts, the ChatGPT stand-ins (CoS) and the
reviewer, with the usage limit of every account.

The Live tab shows what [V-Notch](https://github.com/DavidLeitnerHTL/V-Notch) publishes in `%LOCALAPPDATA%\V-Notch\agents.json` and sends actions (focus, open the
transcript, stop) back to V-Notch's loopback server. Without V-Notch running, Live waits.

Select **Needs You → Now** for Claude prompts, CoS approvals and errors, and Orchestra failures and
supervisor findings. Use the action on a row to return to the session or open the worker's details.
Failures stay in the list for up to 24 hours and clear sooner when a newer run for the same task succeeds.

Select **Needs You → History** and pick a day to browse waits, completions, failures, limit resets and
Codex fallbacks to CoS. Agents backfills Orchestra receipts from its log and stores history in
`%LOCALAPPDATA%\Agents\activity\history.json`. Snapshot activity is recorded while Agents is running,
including while its window is hidden to the tray.

Open **Connections** in the header to check V-Notch, both CoS profiles and Codex reset times.

Open **Tasks** to pick a recent project or browse for a folder. Enter the task, select read-only or
write access, and optionally set the effort. Review the planned route before starting. Agents uses
Orchestra's account ranking and model resolution. CoS reserves its slot and selects its model at
launch. Codex enforces read-only access with its sandbox. CoS receives read-only access as an
instruction.

Tasks run in the background through Orchestra and appear in **Live** when V-Notch publishes them.
**Started here** shows the route in use and the final route reported by Orchestra, including a
Codex slot switch or a CoS fallback when reported. **Presets** saves the current folder, access,
effort, and title template. Templates can use `{project}` and `{task}`, which use the folder name and
the first line of the task.

Choose **Follow-up** on a running CoS worker in Live, or pick the worker in Tasks. Orchestra queues
the correction for the next turn. Agents shows delivery when it sees CoS confirm the message and
reports when the worker ends with the correction still queued. Presets and run receipts are stored
in `%LOCALAPPDATA%\Agents\tasks`. Set `AGENTS_ORCHESTRA` to the scripts folder if Orchestra is installed
outside `%USERPROFILE%\Desktop\Projekte\ai\orchestra`.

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

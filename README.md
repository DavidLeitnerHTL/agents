# Agents

A calm live view of the AI agents on this PC: Claude sessions, the Codex accounts, the ChatGPT stand-ins (CoS) and the
reviewer, with the usage limit of every account.

Live combines the [V-Notch](https://github.com/DavidLeitnerHTL/V-Notch) snapshot at `%LOCALAPPDATA%\V-Notch\agents.json`
with Orchestra's worker records and shows one card per running worker. Orchestra cards stay visible while the
snapshot is unavailable. Focus, transcript, and stop use V-Notch's loopback server and require a current snapshot.

Select **Needs You → Now** for Claude prompts, CoS approvals and errors, and Orchestra failures and
supervisor findings. Use the action on a row to return to the session or open the worker's details.
Failures stay in the list for up to 24 hours and clear sooner when a newer run for the same task succeeds.

Select **Needs You → History** and pick a day to browse waits, completions, failures, limit resets and
Codex fallbacks to CoS. Agents backfills Orchestra receipts from its log and stores history in
`%LOCALAPPDATA%\Agents\activity\history.json`. Snapshot activity is recorded while Agents is running,
including while its window is hidden to the tray.

Open **Connections** in the header to check V-Notch, both CoS profiles and Codex reset times.

Open **Accounts** for Claude, every configured Codex slot, the default Codex home when separate,
and CoS profiles. It shows reported limits, reset times, connection state and unknown/stale data
separately. CoS does not expose usage percentages. Refresh reuses Orchestra's Claude budget when
current and otherwise uses its read-only usage client with a rate-limited cache under
`%LOCALAPPDATA%\Agents\accounts`. Codex uses the app-server's account and rate-limit reads. If live
reads fail, recent transcript tails can supply historical reports; they do not prove current readiness.
Claude's quota reports are used only for the matching default OAuth login; a report older than a
change to its credential file is discarded. Other sign-in methods may not have reported limits.
**Add account** and **Replace** open Orchestra's guided Chrome login; **Remove** unregisters a slot
without deleting its credentials or transcripts. **Prefer** selects a first choice for new Tasks
without preventing automatic fallback. These actions need the updated Orchestra scripts.
If a slot already uses the default Codex home, it shares that local login. Other tools and devices
need their own supported sign-in flow: open the matching CoS profile to authenticate it separately.
The Raspberry Pi card checks the existing dashboard SSH connection for Codex and Claude CLI sign-in
status and opens the official login in Windows Terminal for a signed-out CLI. Configure the SSH
destination as user@host (or set AGENTS_PI_HOST / PI_HOST); the key is PI_KEY or ~/.ssh/id_pi.
The host key must already be trusted. The dashboard itself has no AI account API.
Agents does not transfer credentials or claim a universal single sign-in.

Open **Tasks** to pick a recent project or browse for a folder. Enter the task, select read-only or
write access, and optionally set the effort. Review the planned route before starting. Agents uses
Orchestra's account ranking and model resolution. CoS reserves its slot and selects its model at
launch. Codex enforces read-only access with its sandbox. CoS receives read-only access as an
instruction.

Tasks run in the background through Orchestra and appear in **Live** while running.
**Started here** shows the route in use and the final route reported by Orchestra, including a
Codex slot switch or a CoS fallback when reported. **Presets** saves the current folder, access,
effort, and title template. Templates can use `{project}` and `{task}`, which use the folder name and
the first line of the task.

Choose **Follow-up** on a running CoS worker in Live, or pick the worker in Tasks. Orchestra queues
the correction for the next turn. Agents shows delivery when it sees CoS confirm the message and
reports when the worker ends with the correction still queued. Presets and run receipts are stored
in `%LOCALAPPDATA%\Agents\tasks`. Set `AGENTS_ORCHESTRA` to the scripts folder if Orchestra is installed
outside `%USERPROFILE%\Desktop\Projekte\ai\orchestra`.

Open **Runs → Receipts** to browse Orchestra completions by day and project. A receipt shows the
final route, outcome, duration, and any recorded switches or fallback. **Review** opens the saved
worker summary and the project's current staged, unstaged, and untracked changes. Expand a file
to read its patch. The diff can include changes from other work in the same folder.
Orchestra's older log entries may contain only the project name. Agents keeps worker details it
finds before Orchestra prunes them in `%LOCALAPPDATA%\Agents\runs`.

Open **Runs → Routing** and choose a range to see recorded slot switches, fallbacks and median
successful-run times grouped by final provider and account. A fallback's duration covers the whole run.

Open **Projects → Desk** and choose a folder to see its recent Claude, Codex and CoS sessions,
active runs and Orchestra handoffs. **Pin** keeps an item at the top for that folder.
**Continue** opens a CLI session in Windows Terminal in its recorded folder, or opens the
chat in its recorded CoS profile. A running Claude session can be focused via V-Notch.
CoS needs its matching profile running with the control API and renderer debugger available.
Choose **No folder** for sessions and handoffs without a recorded folder.

Use **Projects → Search** to find prompts and answers across providers. Results appear as you type
while Agents indexes new history in the background. **Read** shows the matching passage in Agents.
**Continue** opens the original session when it is available.
Agents keeps the search index and pins in `%LOCALAPPDATA%\Agents\projects`.

The Tokens tab reads local Claude and Codex transcripts in the background and stores their usage in
`%LOCALAPPDATA%\Agents\usage` so imported history survives transcript cleanup. CoS tool-session and visible-text
estimates appear separately from the recorded totals. Source coverage shows the dates available to the ledger.
Choose a Tokens range and use **Export** to save CSV or JSON with aggregate rows by provider,
account, model, project, and day, plus source coverage and estimate flags.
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

use super::{read_json, stage_json, tail, write_json, Effort, Route, Task};
use crate::activity::orchestra::{orchestra_dir, process_alive};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Preview {
    route: Route,
    chat_status: String,
    chat_accounts: Vec<ChatAccount>,
}

#[derive(Deserialize, Serialize)]
struct ChatAccount {
    name: String,
    status: String,
    until: Option<String>,
}

pub(super) fn scripts() -> Result<PathBuf, String> {
    let path = std::env::var_os("AGENTS_ORCHESTRA")
        .map(PathBuf::from)
        .or_else(|| {
            Some(
                PathBuf::from(std::env::var_os("USERPROFILE")?)
                    .join("Desktop/Projekte/ai/orchestra"),
            )
        })
        .ok_or("Orchestra's folder is unavailable.")?;
    if path.is_absolute() && path.join("run-worker.mjs").is_file() {
        Ok(path)
    } else {
        Err("Orchestra was not found. Set AGENTS_ORCHESTRA to its scripts folder.".into())
    }
}

pub(super) fn node() -> Command {
    let mut command = Command::new(if cfg!(windows) { "node.exe" } else { "node" });
    command.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    command
}

pub(super) fn preview(effort: Effort) -> Result<Preview, String> {
    if !orchestra_dir().is_dir() {
        return Err("Orchestra has no local state yet.".into());
    }
    let output = node()
        .args([
            "--input-type=module",
            "--eval",
            include_str!("route.mjs"),
            "--",
        ])
        .arg(scripts()?)
        .arg(effort.as_str())
        .output()
        .map_err(|error| format!("Could not run Node.js: {error}"))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        let detail = detail.lines().find(|line| line.starts_with("Error:"));
        return Err(detail
            .unwrap_or("Orchestra could not calculate the route.")
            .into());
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("Orchestra returned an invalid route: {error}"))
}

pub(super) fn worker_args(task: &Task, title: &str, prompt: &Path) -> Vec<OsString> {
    let mut prompt_arg = OsString::from("--prompt-file=");
    prompt_arg.push(prompt);
    let mut args = vec![
        "--provider=codex".into(),
        format!("--dir={}", task.folder).into(),
        prompt_arg,
        format!("--title={title}").into(),
    ];
    if task.write {
        args.push("--write".into());
    }
    if let Some(effort) = task.effort {
        args.push(format!("--effort={}", effort.as_str()).into());
    }
    args
}

#[derive(Deserialize, Serialize)]
struct Launch {
    pid: u32,
    started: DateTime<Utc>,
    title: String,
    effort: Effort,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Run {
    pub(super) id: String,
    title: String,
    state: &'static str,
    route: Option<Route>,
    exit: Option<i32>,
}

pub(super) fn launch(
    root: &Path,
    task: &Task,
    title: &str,
    prompt: &str,
) -> Result<String, String> {
    let script = scripts()?.join("run-worker.mjs");
    let mut command = node();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000 | 0x0000_0200); // CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP
    }
    fs::create_dir_all(root).map_err(|error| error.to_string())?;
    let dir = tempfile::Builder::new()
        .prefix("run-")
        .tempdir_in(root)
        .map_err(|e| e.to_string())?;
    let input = dir.path().join("prompt.txt");
    fs::write(&input, prompt).map_err(|error| error.to_string())?;
    let output = File::create(dir.path().join("output.txt")).map_err(|error| error.to_string())?;
    let log = output.try_clone().map_err(|error| error.to_string())?;
    // Keep launch metadata on disk before spawning so persistence errors cannot start an untracked task.
    let path = dir.path().join("launch.json");
    let mut launch = Launch {
        pid: 0,
        started: Utc::now(),
        title: title.into(),
        effort: task.effort.unwrap_or_default(),
    };
    write_json(&path, &launch)?;
    let mut child = command
        .arg(script)
        .args(worker_args(task, title, &input))
        .stdout(output)
        .stderr(log)
        .spawn()
        .map_err(|error| format!("Could not start Orchestra: {error}"))?;
    launch.pid = child.id();
    let dir = dir.keep();
    let id = dir.file_name().unwrap().to_string_lossy().into_owned();
    // The app can exit while the worker is running. The CLI writes its receipt to the inherited file.
    let persisted = write_json(&path, &launch);
    std::thread::spawn(move || {
        let _ = child.wait();
        finish(&dir, &launch);
    });
    if let Err(error) = persisted {
        eprintln!("Could not update the Agents launch record: {error}");
    }
    Ok(id)
}

fn finish(dir: &Path, launch: &Launch) -> Option<(Option<Route>, Option<i32>)> {
    let outcome = dir.join("outcome.json");
    let record = read_json(&outcome).or_else(|| {
        let result = tail(&dir.join("output.txt"), 8192)
            .ok()
            .and_then(|bytes| receipt(&String::from_utf8_lossy(&bytes), launch.effort));
        let record = match result {
            Some((route, exit)) => (Some(route), Some(exit)),
            None => (None, None),
        };
        let tmp = stage_json(&outcome, &record).ok()?;
        // Polling and the process waiter can finish the same run concurrently.
        match tmp.persist_noclobber(&outcome) {
            Ok(_) => Some(record),
            Err(_) => read_json(&outcome),
        }
    })?;
    let _ = fs::remove_file(dir.join("prompt.txt"));
    let _ = fs::remove_file(dir.join("output.txt"));
    Some(record)
}

pub(super) fn receipt(output: &str, effort: Effort) -> Option<(Route, i32)> {
    if !output.ends_with('\n') {
        return None;
    }
    let mut lines = output.lines().rev();
    let last = lines.next()?;
    if lines.next()? != "---" || !last.starts_with("exit=") {
        return None;
    }
    let field = |key| {
        last.split_ascii_whitespace()
            .filter_map(|word| word.split_once('='))
            .find_map(|(name, value)| (name == key).then_some(value))
    };
    let exit = field("exit")?.parse().ok()?;
    let provider = field("provider")?;
    let mut route = make_route(
        provider,
        field("model").filter(|s| *s != "null"),
        field(if provider == "chat" {
            "chat-account"
        } else {
            "account"
        }),
        effort,
    )?;
    route.fallback = field("fallback") == Some("from-codex");
    route.switched_from = field("switched-from").map(str::to_string);
    Some((route, exit))
}

fn make_route(
    provider: &str,
    model: Option<&str>,
    account: Option<&str>,
    effort: Effort,
) -> Option<Route> {
    let (effort, family) = match provider {
        "codex" => (effort, Some("Sol".into())),
        "chat" => (Effort::High, None),
        _ => return None,
    };
    Some(Route {
        provider: provider.into(),
        model: model.map(str::to_string),
        account: account.map(str::to_string),
        family,
        effort,
        fallback: false,
        switched_from: None,
    })
}

pub(super) fn worker_records(dir: &Path) -> impl Iterator<Item = Value> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension() == Some(OsStr::new("json")))
        .filter_map(|path| read_json(&path))
}

pub(super) fn live(row: &Value) -> bool {
    let started: Option<DateTime<Utc>> = row["startedAt"].as_str().and_then(|at| at.parse().ok());
    let pid = row["pid"].as_u64().and_then(|pid| u32::try_from(pid).ok());
    pid.zip(started)
        .is_some_and(|(pid, started)| process_alive(pid, started))
}

pub(super) fn runs(root: &Path, live: &[Value]) -> Vec<Run> {
    let mut launches: Vec<_> = fs::read_dir(root)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|dir| {
            let launch: Launch = read_json(&dir.path().join("launch.json"))?;
            Some((dir, launch))
        })
        .collect();
    launches.sort_by_key(|(_, launch)| std::cmp::Reverse(launch.started));
    let mut rows = Vec::new();
    for (dir, launch) in launches {
        let active = launch.pid != 0 && process_alive(launch.pid, launch.started);
        let path = dir.path();
        let outcome = if active {
            read_json(&path.join("outcome.json"))
        } else {
            finish(&path, &launch)
        };
        if rows.len() >= 8 && outcome.is_some() {
            continue;
        }
        let worker = live
            .iter()
            .filter(|row| row["pid"].as_u64() == Some(u64::from(launch.pid)))
            .filter(|row| row["title"] == launch.title)
            .max_by_key(|row| row["startedAt"].as_str());
        let actual = worker.and_then(|row| {
            make_route(
                row["provider"].as_str()?,
                row["model"].as_str(),
                row[if row["provider"] == "chat" {
                    "chatAccount"
                } else {
                    "account"
                }]
                .as_str(),
                launch.effort,
            )
        });
        let (state, route, exit) = match outcome {
            Some((route, Some(exit))) => (
                if exit == 0 { "finished" } else { "failed" },
                route,
                Some(exit),
            ),
            Some((route, None)) => ("stopped", route, None),
            None if worker.is_some() => ("running", actual, None),
            None if active => ("starting", None, None),
            _ => ("stopped", None, None),
        };
        rows.push(Run {
            id: dir.file_name().to_string_lossy().into_owned(),
            title: launch.title,
            state,
            route,
            exit,
        });
    }
    rows
}

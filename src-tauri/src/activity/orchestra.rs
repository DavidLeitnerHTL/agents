use super::history::Reset;
use super::{array, cos, date, display, label, read_json, text, Check, Need, Target, Time, Value};
use chrono::Duration;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

pub(crate) fn orchestra_dir() -> PathBuf {
    std::env::var_os("ORCHESTRA_STATE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .unwrap_or_default()
                .join(".claude/orchestra")
        })
}

pub(crate) fn profiles(orchestra: &Path) -> [cos::Profile; 2] {
    let roaming = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_default();
    let config = read_json(&orchestra.join("cos-instances.json"));
    [("A", "chat-on-steroids"), ("B", "chat-on-steroids-b")].map(|(name, folder)| {
        let dir = roaming.join(folder);
        let debug_port = array(&config)
            .iter()
            .find(|row| row["name"] == name)
            .and_then(|row| row["debugPort"].as_u64())
            .and_then(|port| port.try_into().ok());
        cos::Profile {
            name,
            dir,
            debug_port,
        }
    })
}

pub(super) struct Worker {
    pub(super) id: String,
    pub(super) title: String,
    pub(super) project: String,
    pub(super) profile: Option<&'static str>,
    pub(super) session: Option<String>,
    pub(super) findings: Vec<String>,
    pub(super) since: Time,
    pub(super) active: bool,
}

pub(super) fn workers(orchestra: &Path, now: Time) -> Vec<Worker> {
    let dir = orchestra.join("workers");
    let cutoff = now - Duration::hours(24);
    [(&dir, true), (&dir.join("done"), false)]
        .into_iter()
        .flat_map(|(dir, active)| {
            fs::read_dir(dir)
                .into_iter()
                .flatten()
                .filter_map(Result::ok)
                .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
                .filter_map(move |entry| {
                    let modified = entry.metadata().ok()?.modified().ok().map(Time::from);
                    if !active && modified.is_some_and(|at| at < cutoff) {
                        return None;
                    }
                    let row = read_json(&entry.path());
                    if row["provider"] != "chat" {
                        return None;
                    }
                    let started = date(&row, "startedAt")?;
                    if active
                        && !row["pid"]
                            .as_u64()
                            .and_then(|pid| u32::try_from(pid).ok())
                            .is_some_and(|pid| process_alive(pid, started))
                    {
                        return None;
                    }
                    let profile = match text(&row, "chatAccount") {
                        Some("A") => Some("A"),
                        Some("B") => Some("B"),
                        _ => None,
                    };
                    Some(Worker {
                        id: text(&row, "id")?.into(),
                        title: text(&row, "title").unwrap_or("Orchestra worker").into(),
                        project: label(&row, "project", ""),
                        session: text(&row, "sessionId").map(str::to_string),
                        profile,
                        findings: array(&row["findings"])
                            .iter()
                            .filter_map(finding_text)
                            .collect(),
                        since: modified.unwrap_or(started),
                        active,
                    })
                })
        })
        .collect()
}

#[cfg(windows)]
pub(crate) fn process_alive(pid: u32, started: Time) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return false;
    }
    let (mut created, mut exit, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    let mut code = 0;
    let alive = unsafe {
        let alive = GetExitCodeProcess(handle, &mut code) != 0
            && code == 259
            && GetProcessTimes(handle, &mut created, &mut exit, &mut kernel, &mut user) != 0;
        CloseHandle(handle);
        alive
    };
    let windows_epoch = 116_444_736_000_000_000;
    let ticks = (i64::from(created.dwHighDateTime) << 32) | i64::from(created.dwLowDateTime);
    alive
        && Time::from_timestamp_millis((ticks - windows_epoch) / 10_000)
            .is_some_and(|created| created <= started + Duration::seconds(1))
}

#[cfg(not(windows))]
pub(crate) fn process_alive(_: u32, _: Time) -> bool {
    false
}

fn finding_text(row: &Value) -> Option<String> {
    row.as_str()
        .or_else(|| text(row, "text"))
        .map(display)
        .filter(|text| !text.is_empty())
}

pub(super) fn findings(
    snapshot: Option<&Value>,
    workers: &[Worker],
    seen: &mut BTreeMap<String, Time>,
    now: Time,
) -> (Vec<Need>, bool) {
    let mut needs = Vec::new();
    let mut covered = BTreeSet::new();
    let mut changed = false;
    let mut push = |title: String, worker: Option<&Worker>, job: Option<&Value>, observed: Time| {
        let worker_id = worker
            .map(|worker| worker.id.as_str())
            .or_else(|| job.and_then(|job| text(job, "id")));
        let id = format!("finding:{:?}", (worker_id, &title));
        let at = *seen.entry(id.clone()).or_insert_with(|| {
            changed = true;
            observed.min(now)
        });
        let target = worker
            .and_then(|w| {
                w.profile
                    .map(|profile| Target::Cos(profile, w.session.clone()))
            })
            .or_else(|| worker_id.map(|id| Target::Focus(id.into())))
            .unwrap_or_else(|| {
                Target::Details("The supervisor reported this finding for an active worker.".into())
            });
        needs.push(Need {
            id,
            title,
            title_info: None,
            project: worker
                .map(|w| w.project.clone())
                .or_else(|| job.map(|job| label(job, "project", "")))
                .unwrap_or_default(),
            at,
            active: worker.is_some() || job.is_some(),
            source: "Supervisor".into(),
            target,
            reason: worker.map_or_else(
                || "Review finding".into(),
                |worker| format!("Review finding · {}", worker.title),
            ),
        });
    };
    for worker in workers.iter().filter(|worker| worker.active) {
        for finding in &worker.findings {
            covered.insert(finding.clone());
            push(finding.clone(), Some(worker), None, worker.since);
        }
    }
    if let Some(snapshot) = snapshot {
        let jobs: Vec<_> = ["cosA", "cosB"]
            .into_iter()
            .filter_map(|key| {
                let agent = &snapshot["agents"][key];
                let job = &agent["job"];
                (matches!(text(agent, "state"), Some("run" | "wait")) && job.is_object())
                    .then_some(job)
            })
            .collect();
        let job = (jobs.len() == 1 && workers.iter().filter(|worker| worker.active).count() <= 1)
            .then(|| jobs[0]);
        for finding in array(&snapshot["supervisor"]["open"])
            .iter()
            .filter_map(finding_text)
        {
            if covered.insert(finding.clone()) {
                push(
                    finding,
                    None,
                    job,
                    date(snapshot, "updatedAt").unwrap_or(now),
                );
            }
        }
    }
    // Missing snapshots do not establish that a finding has cleared.
    if snapshot.is_some() {
        let ids: BTreeSet<_> = needs.iter().map(|need| need.id.as_str()).collect();
        let previous = seen.len();
        seen.retain(|id, _| ids.contains(id.as_str()));
        changed |= seen.len() != previous;
    }
    (needs, changed)
}

pub(super) fn codex_checks(
    snapshot: Option<&Value>,
    slots: &Value,
    exhausted: &Value,
    budget: &Value,
    now: Time,
) -> (Vec<Check>, Vec<Reset>) {
    let mut checks = Vec::new();
    let mut resets = Vec::new();
    let empty = Value::Null;
    let snapshot = snapshot.unwrap_or(&empty);
    let by_name = |name| {
        array(&budget["codexAccounts"])
            .iter()
            .find(|row| row["name"] == name)
            .unwrap_or(&empty)
    };
    let configured: BTreeSet<_> = array(slots)
        .iter()
        .filter_map(|row| text(row, "name"))
        .collect();
    let mut names = configured.clone();
    for row in array(&budget["codexAccounts"]) {
        names.extend(text(row, "name"));
    }
    for (name, key) in [("A", "codexA"), ("B", "codexB")] {
        if snapshot["limits"][key].is_object()
            || date(&snapshot["agents"][key], "limitedUntil").is_some()
        {
            names.insert(name);
        }
    }
    if let Some(marks) = exhausted.as_object() {
        names.extend(marks.keys().map(String::as_str));
    }
    for name in names {
        let source = format!("Codex {name}");
        let mark = date(exhausted, name).filter(|at| *at > now);
        let key = format!("codex{name}");
        let notch = &snapshot["limits"][&key];
        let agent_until =
            date(&snapshot["agents"][&key], "limitedUntil").filter(|until| *until > now);
        let single = configured.len() == 1 && configured.contains(name);
        let cached = if single && budget["codexAccounts"].is_null() {
            &budget["codex"]
        } else {
            by_name(name)
        };
        let mut exhausted_until = mark
            .into_iter()
            .chain(agent_until)
            .chain(date(cached, "blocked").filter(|until| *until > now))
            .max();
        let mut scheduled = Vec::new();
        for (window, field, title) in [
            ("fiveHour", "resetsAt", "5-hour limit"),
            ("week", "weekResetsAt", "Weekly limit"),
        ] {
            let candidate = notch[window].as_f64().zip(date(notch, field)).or_else(|| {
                cached[window]["used"]
                    .as_f64()
                    .zip(date(&cached[window], "resetsAt"))
            });
            if let Some((usage, until)) = candidate.filter(|(usage, at)| *usage > 0.0 && *at > now)
            {
                scheduled.push(until);
                resets.push((source.clone(), title.into(), until));
                if usage >= 100.0 {
                    exhausted_until = exhausted_until.into_iter().chain([until]).max();
                }
            }
        }
        if let Some(until) = exhausted_until {
            if !scheduled.contains(&until) {
                resets.push((source.clone(), "Codex limit".into(), until));
            }
            let mut check = Check::problem(
                source,
                "Exhausted",
                "Use another slot or wait for the reset.",
            );
            check.until = Some(until);
            checks.push(check);
        } else {
            checks.push(Check::ready(source, "No active limit"));
        }
    }
    for (window, field, title) in [
        ("fiveHour", "resetsAt", "5-hour limit"),
        ("week", "weekResetsAt", "Weekly limit"),
    ] {
        let limit = &snapshot["limits"]["claude"];
        if let Some((_, until)) = limit[window]
            .as_f64()
            .zip(date(limit, field))
            .or_else(|| {
                budget["claude"][window]["used"]
                    .as_f64()
                    .zip(date(&budget["claude"][window], "resetsAt"))
            })
            .filter(|(used, until)| *used > 0.0 && *until > now)
        {
            resets.push(("Claude".into(), title.into(), until));
        }
    }
    (checks, resets)
}

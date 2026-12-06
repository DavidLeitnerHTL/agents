pub(crate) mod cos;
#[cfg(windows)]
mod cos_debug;
mod history;
pub(crate) mod orchestra;
#[cfg(test)]
mod tests;

use chrono::{DateTime, Local, NaiveDate, Utc};
use history::{Event, History, Kind};
use orchestra::{codex_checks, orchestra_dir, profiles, workers, Worker};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use tauri::{AppHandle, Emitter};

type Time = DateTime<Utc>;
type Shared = Arc<Store>;
const SNAPSHOT_MAX_AGE: i64 = 45;
const POLL: std::time::Duration = std::time::Duration::from_secs(3);

fn text<'a>(row: &'a Value, key: &str) -> Option<&'a str> {
    row[key].as_str().filter(|value| !value.trim().is_empty())
}

fn label(row: &Value, key: &str, fallback: &str) -> String {
    display(text(row, key).unwrap_or(fallback))
}

fn display(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(240)
        .collect()
}

fn array(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn date(row: &Value, key: &str) -> Option<Time> {
    DateTime::parse_from_rfc3339(text(row, key)?)
        .ok()
        .map(|time| time.to_utc())
}

fn milliseconds(row: &Value, key: &str) -> Option<Time> {
    Time::from_timestamp_millis(row[key].as_i64()?)
}

fn day(time: Time) -> NaiveDate {
    time.with_timezone(&Local).date_naive()
}

fn read_json(path: &Path) -> Value {
    fs::read_to_string(path)
        .ok()
        .and_then(|string| serde_json::from_str(string.trim_start_matches('\u{feff}')).ok())
        .unwrap_or_default()
}

fn fresh(snapshot: &Value, now: Time) -> bool {
    date(snapshot, "updatedAt")
        .is_some_and(|at| (now - at).num_milliseconds().abs() <= SNAPSHOT_MAX_AGE * 1000)
}

#[derive(Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Check {
    name: String,
    status: &'static str,
    hint: Option<&'static str>,
    until: Option<Time>,
}

impl Check {
    fn ready(name: impl Into<String>, status: &'static str) -> Self {
        Self {
            name: name.into(),
            status,
            hint: None,
            until: None,
        }
    }

    fn problem(name: impl Into<String>, status: &'static str, hint: &'static str) -> Self {
        Self {
            hint: Some(hint),
            ..Self::ready(name, status)
        }
    }
}

#[derive(Clone, PartialEq)]
enum Target {
    Focus(String),
    Cos(&'static str, Option<String>),
    Details(String),
}

#[derive(Clone, PartialEq)]
struct Need {
    id: String,
    at: Time,
    active: bool,
    title: String,
    project: String,
    source: String,
    reason: String,
    target: Target,
}

impl Need {
    fn for_window(&self) -> impl Serialize + '_ {
        let (action, detail) = match &self.target {
            Target::Focus(_) => ("focus", None),
            Target::Cos(_, _) => ("cos", None),
            Target::Details(detail) => ("details", Some(detail)),
        };
        serde_json::json!({ "id": self.id, "at": self.at, "title": self.title,
            "project": self.project, "source": self.source, "reason": self.reason,
            "active": self.active, "action": action, "detail": detail,
            "occurrence": self.id.starts_with("run:").then_some(&self.id) })
    }
}

#[derive(Clone, PartialEq)]
struct Dashboard {
    needs: Vec<Need>,
    checks: Vec<Check>,
    days: Vec<NaiveDate>,
    history_revision: u64,
    history_error: bool,
}

#[derive(Default)]
struct State {
    dashboard: Option<Arc<Dashboard>>,
    history: Arc<History>,
}

#[derive(Default)]
pub(crate) struct Store(Mutex<State>);

pub(crate) fn connection_checks(store: &Store) -> Vec<Value> {
    store.0.lock().unwrap().dashboard.as_ref()
        .map(|dashboard| dashboard.checks.iter()
            .filter(|check| check.name.starts_with("CoS "))
            .map(|check| serde_json::json!(check)).collect())
        .unwrap_or_default()
}

#[tauri::command]
pub(crate) async fn activity_dashboard(
    store: tauri::State<'_, Shared>,
) -> Result<Option<Value>, String> {
    let Some(dashboard) = store.0.lock().unwrap().dashboard.clone() else {
        return Ok(None);
    };
    let needs: Vec<_> = dashboard.needs.iter().map(Need::for_window).collect();
    Ok(Some(serde_json::json!({
        "needs": needs, "checks": dashboard.checks, "days": dashboard.days,
        "historyRevision": dashboard.history_revision, "historyError": dashboard.history_error,
    })))
}

#[tauri::command]
pub(crate) async fn activity_day(
    day: NaiveDate,
    store: tauri::State<'_, Shared>,
) -> Result<Vec<Event>, String> {
    let history = store.0.lock().unwrap().history.clone();
    Ok(history.events(day).to_vec())
}

#[tauri::command]
pub(crate) async fn activity_open(
    id: String,
    store: tauri::State<'_, Shared>,
    snapshot: tauri::State<'_, crate::SharedStore>,
) -> Result<(), String> {
    let target = store
        .0
        .lock()
        .unwrap()
        .dashboard
        .as_ref()
        .and_then(|dashboard| dashboard.needs.iter().find(|row| row.id == id))
        .map(|row| row.target.clone())
        .ok_or("This item has cleared.")?;
    let snapshot = snapshot.inner().clone();
    tauri::async_runtime::spawn_blocking(move || match target {
        Target::Focus(id) => {
            let current = snapshot
                .last_good()
                .filter(|snapshot| fresh(snapshot, Utc::now()))
                .ok_or("Waiting for V-Notch")?;
            let url = current
                .pointer("/actions/url")
                .and_then(Value::as_str)
                .ok_or("V-Notch did not publish actions")?;
            let token = current
                .pointer("/actions/token")
                .and_then(Value::as_str)
                .ok_or("V-Notch did not publish actions")?;
            crate::actions::post(url, token, "focus", &id)
        }
        Target::Cos(name, session) => {
            let profile = profiles(&orchestra_dir())
                .into_iter()
                .find(|profile| profile.name == name)
                .ok_or("CoS profile unavailable")?;
            cos::focus(&profile, session.as_deref())
        }
        Target::Details(_) => Ok(()),
    })
    .await
    .map_err(|_| "Could not open this item.")?
}

pub(crate) fn start(
    app: AppHandle,
    store: Shared,
    snapshot: crate::SharedStore,
    updates: mpsc::Receiver<Value>,
) {
    let orchestra = orchestra_dir();
    let worker_rows = Arc::new(Mutex::new(Arc::new(Vec::new())));
    let cos_results = Arc::new(Mutex::new(BTreeMap::<&'static str, cos::Result>::new()));
    for profile in profiles(&orchestra) {
        let results = cos_results.clone();
        let orchestra = orchestra.clone();
        let worker_rows = worker_rows.clone();
        std::thread::spawn(move || {
            let mut sessions = cos::Sessions::default();
            loop {
                let governor = read_json(&orchestra.join("chat-governor.json"));
                let workers = worker_rows.lock().unwrap().clone();
                let result = sessions.poll(&profile, &workers, &governor, Utc::now());
                results.lock().unwrap().insert(profile.name, result);
                std::thread::sleep(POLL);
            }
        });
    }
    std::thread::spawn(move || {
        let path = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .map(|dir| dir.join("Agents/activity/history.json"));
        let loaded = path.as_deref().map(History::load).transpose();
        let writable = matches!(&loaded, Ok(Some(_)));
        let mut history = loaded.ok().flatten().unwrap_or_default();
        let mut cursor = history::LogCursor::default();
        let mut last_snapshot = None;
        let mut claude_needs = Vec::new();
        let mut published_history = Arc::new(history.clone());
        loop {
            let now = Utc::now();
            let workers = Arc::new(workers(&orchestra, now));
            *worker_rows.lock().unwrap() = workers.clone();
            let current = snapshot.last_good();
            let live = current.as_ref().filter(|snapshot| fresh(snapshot, now));
            let log_error = cursor
                .read(&orchestra.join("log.jsonl"), &mut history)
                .is_err();
            for entry in updates.try_iter().chain(live.cloned()) {
                if fresh(&entry, now) && date(&entry, "updatedAt") > last_snapshot {
                    last_snapshot = date(&entry, "updatedAt");
                    claude_needs = history.snapshot(&entry);
                }
            }
            let mut needs = if live.is_some() {
                claude_needs.clone()
            } else {
                Vec::new()
            };
            needs.extend(history.findings(live, &workers, now));
            let mut checks = vec![if live.is_some() {
                Check::ready("V-Notch", "Publishing")
            } else {
                Check::problem(
                    "V-Notch",
                    if current.is_some() {
                        "Snapshot stale"
                    } else {
                        "Snapshot unavailable"
                    },
                    "Open V-Notch and make sure Orchestra is enabled.",
                )
            }];
            {
                let results = cos_results.lock().unwrap();
                for name in ["A", "B"] {
                    if let Some(result) = results.get(name) {
                        checks.push(result.check.clone());
                        for item in &result.needs {
                            history.notice(
                                item,
                                if item.reason == "Waiting for tool approval" {
                                    Kind::Waiting
                                } else {
                                    Kind::Failed
                                },
                            );
                            needs.push(item.clone());
                        }
                    } else {
                        checks.push(Check::ready(format!("CoS {name}"), "Checking"));
                    }
                }
            }
            let accounts = std::env::var_os("ORCHESTRA_CODEX_ACCOUNTS")
                .map(PathBuf::from)
                .unwrap_or_else(|| orchestra.join("codex-accounts.json"));
            let (codex, resets) = codex_checks(
                live,
                &read_json(&accounts),
                &read_json(&orchestra.join("codex-exhausted.json")),
                &read_json(&orchestra.join("budget.json")),
                now,
            );
            checks.extend(codex);
            history.resets(resets, now);
            needs.extend(history.failures(now));
            needs.sort_by(|a, b| b.at.cmp(&a.at).then(a.id.cmp(&b.id)));
            let saved = writable && path.as_ref().is_some_and(|path| history.save(path).is_ok());
            let dashboard = Dashboard {
                needs,
                checks,
                days: history.days().collect(),
                history_revision: history.revision,
                history_error: log_error || !saved,
            };
            if published_history.revision != history.revision {
                published_history = Arc::new(history.clone());
            }
            let changed = {
                let mut state = store.0.lock().unwrap();
                let changed = state.dashboard.as_deref() != Some(&dashboard);
                if changed {
                    state.history = published_history.clone();
                    state.dashboard = Some(Arc::new(dashboard));
                }
                changed
            };
            if changed {
                let _ = app.emit("activity-changed", ());
            }
            std::thread::sleep(POLL);
        }
    });
}

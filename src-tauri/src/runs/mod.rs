mod diff;
#[cfg(test)]
mod tests;

use crate::activity::orchestra::orchestra_dir;
use crate::orchestra_log::LogCursor;
use crate::projects::{folder_key, sources, TitleInfo, Titles};
use chrono::{DateTime, Days, Local, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter};

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Receipt {
    pub(crate) id: String,
    #[serde(skip)]
    pub(crate) log_id: Option<String>,
    pub(crate) title: String,
    pub(crate) project: String,
    pub(crate) folder: Option<String>,
    pub(crate) provider: String,
    pub(crate) account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    title_info: Option<TitleInfo>,
    model: Option<String>,
    switched_from: Vec<String>,
    fallback_from: Option<String>,
    pub(crate) ended_at: DateTime<Utc>,
    pub(crate) duration_sec: Option<f64>,
    pub(crate) exit: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    summary: Option<String>,
}

impl Receipt {
    fn parse(row: &Value, id: String, done: bool) -> Option<Self> {
        let text = |key| row[key].as_str().filter(|s| !s.trim().is_empty());
        let provider = text("provider")?;
        let account_key = if provider == "chat" {
            "chatAccount"
        } else {
            "account"
        };
        let switched_from = match &row["switchedFrom"] {
            Value::Array(values) => values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            Value::String(value) => vec![value.clone()],
            _ => Vec::new(),
        };
        Some(Self {
            id,
            log_id: None,
            title: text("title").unwrap_or("Orchestra worker").into(),
            project: text("project").unwrap_or_default().into(),
            folder: done.then(|| text("dir").map(str::to_owned)).flatten(),
            provider: provider.into(),
            account: text(account_key).map(str::to_owned),
            session_id: text("sessionId").map(str::to_owned),
            title_info: None,
            model: text("model").map(str::to_owned),
            switched_from,
            fallback_from: text("fallbackFrom").map(str::to_owned),
            ended_at: text(if done { "endedAt" } else { "ts" })?.parse().ok()?,
            duration_sec: row["durationSec"].as_f64().filter(|sec| *sec >= 0.0),
            exit: row["exit"].as_i64()?,
            summary: done.then(|| text("summary").map(str::to_owned)).flatten(),
        })
    }

    pub(crate) fn cos_title(&self, titles: &Titles) -> Option<TitleInfo> {
        let session = self.session_id.as_deref()?;
        let profile = self.account.as_deref().unwrap_or("A");
        (self.provider == "chat")
            .then(|| titles.session(&format!("cos:{profile}:{session}")))
            .flatten()
    }

    fn codex_title(&self, titles: &Titles) -> Option<TitleInfo> {
        if self.provider != "codex" {
            return None;
        }
        let dir = self.folder.as_deref()?;
        let id = self.id.strip_prefix("done:")?;
        let started = id.strip_prefix("codex-")?.split_once('-')?.0.parse().ok()?;
        let started = DateTime::from_timestamp_millis(started)?;
        let home = sources::home();
        let default_path = home.join(".codex");
        let (_, home) = sources::codex_homes(&home, &orchestra_dir())
            .into_iter()
            .find(|(slot, path)| {
                self.account.as_ref().map_or_else(
                    || {
                        folder_key(&path.to_string_lossy())
                            == folder_key(&default_path.to_string_lossy())
                    },
                    |name| slot == name,
                )
            })?;
        let path = crate::live::match_transcript(&home, dir, started)?;
        titles.codex_path(&path)
    }

    fn indexed_title(&self, titles: &Titles) -> Option<TitleInfo> {
        let mut info = self
            .cos_title(titles)
            .or_else(|| self.codex_title(titles))?;
        info.worker_title = Some(self.title.clone());
        Some(info)
    }

    fn day(&self) -> NaiveDate {
        self.ended_at.with_timezone(&Local).date_naive()
    }

    fn repeats(&self, previous: &Self) -> bool {
        self.title == previous.title
            && self.exit == previous.exit
            && (self.exit != 3 || (self.provider == "chat") == (previous.provider == "chat"))
            && self.day() == previous.day()
    }

    fn match_key(&self) -> (String, String, String, i64) {
        (
            self.provider.clone(),
            self.project.clone(),
            self.title.clone(),
            self.exit,
        )
    }
}

fn merge(mut log: Vec<Receipt>, done: impl IntoIterator<Item = Receipt>) -> Vec<Receipt> {
    let mut groups = HashMap::<_, Vec<usize>>::new();
    for (index, row) in log.iter().enumerate() {
        groups.entry(row.match_key()).or_default().push(index);
    }
    let mut workers: Vec<_> = done.into_iter().collect();
    workers.sort_by(|a, b| b.ended_at.cmp(&a.ended_at).then_with(|| a.id.cmp(&b.id)));
    let mut paired = Vec::new();
    let mut unpaired = Vec::new();
    for worker in workers {
        // The script writes the done file just before appending the run to the log.
        if let Some(indices) = groups.get_mut(&worker.match_key()) {
            let candidate = indices
                .iter()
                .enumerate()
                .filter_map(|(position, &index)| {
                    let row = &log[index];
                    if matches!((&worker.account, &row.account), (Some(a), Some(b)) if a != b) {
                        return None;
                    }
                    let delay = (row.ended_at - worker.ended_at).num_milliseconds();
                    (0..=30_000).contains(&delay).then_some((delay, position))
                })
                .min();
            if let Some((_, position)) = candidate {
                paired.push((indices.swap_remove(position), worker));
                continue;
            }
        }
        unpaired.push(worker);
    }
    drop(groups);
    for (index, worker) in paired {
        let row = &mut log[index];
        row.log_id = Some(std::mem::replace(&mut row.id, worker.id));
        row.folder = worker.folder;
        row.summary = worker.summary;
        row.session_id = worker.session_id;
        row.model = row.model.take().or(worker.model);
        row.account = row.account.take().or(worker.account);
        row.duration_sec = row.duration_sec.or(worker.duration_sec);
    }
    log.extend(unpaired);
    log.sort_by(|a, b| b.ended_at.cmp(&a.ended_at).then_with(|| a.id.cmp(&b.id)));
    log
}

#[derive(Default)]
struct Index {
    cursor: LogCursor,
    log: Vec<Receipt>,
    done: BTreeMap<String, Receipt>,
    checked: BTreeSet<String>,
    rows: Arc<Vec<Receipt>>,
    dirty: bool,
    archive_error: Option<String>,
}

impl Index {
    fn load(archive: Option<&Path>) -> Self {
        let mut index = Self::default();
        if let Some(path) = archive {
            match fs::read(path) {
                Ok(bytes) => match serde_json::from_slice(&bytes) {
                    Ok(done) => index.done = done,
                    Err(_) => {
                        index.archive_error = Some("Saved worker details could not be read.".into())
                    }
                },
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(_) => {
                    index.archive_error = Some("Saved worker details could not be read.".into())
                }
            }
        }
        index.rows = Arc::new(merge(Vec::new(), index.done.values().cloned()));
        index
    }

    fn refresh(&mut self, source: &Path, archive: Option<&Path>) -> io::Result<()> {
        let mut changed = false;
        let mut incoming = Vec::new();
        let update = self.cursor.read(&source.join("log.jsonl"), |offset, row| {
            if let Some(ts) = row["ts"].as_str() {
                incoming.extend(Receipt::parse(&row, format!("log:{offset}:{ts}"), false));
            }
        });
        if let Ok(reset) = update {
            if reset {
                self.log.clear();
                changed = true;
            }
            changed |= !incoming.is_empty();
            self.log.extend(incoming);
        }
        let done_error = match fs::read_dir(source.join("workers/done")) {
            Ok(entries) => {
                for entry in entries.flatten() {
                    let path = entry.path();
                    let Some(id) = path.file_stem().and_then(|id| id.to_str()) else {
                        continue;
                    };
                    if path.extension().is_none_or(|ext| ext != "json") || self.checked.contains(id)
                    {
                        continue;
                    }
                    let known = self.done.get(id);
                    if known.is_some_and(|row| row.provider != "chat" || row.session_id.is_some()) {
                        continue;
                    }
                    let Some(row) = fs::read(&path)
                        .ok()
                        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                    else {
                        continue;
                    };
                    if row["id"].as_str() == Some(id) {
                        if let Some(receipt) = Receipt::parse(&row, format!("done:{id}"), true) {
                            self.checked.insert(id.into());
                            if known.is_some() && receipt.session_id.is_none() {
                                continue;
                            }
                            self.done.insert(id.into(), receipt);
                            changed = true;
                            self.dirty = true;
                        }
                    }
                }
                None
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => Some(error),
        };
        if changed {
            self.rows = Arc::new(merge(self.log.clone(), self.done.values().cloned()));
        }
        if let Some(path) = archive.filter(|_| self.dirty && self.archive_error.is_none()) {
            let parent = path
                .parent()
                .expect("the archive is in the Agents data folder");
            fs::create_dir_all(parent)?;
            let mut file = tempfile::NamedTempFile::new_in(parent)?;
            serde_json::to_writer(&mut file, &self.done)?;
            file.as_file().sync_all()?;
            file.persist(path).map_err(|error| error.error)?;
            self.dirty = false;
        }
        update?;
        done_error.map_or(Ok(()), Err)
    }
}

#[derive(Default)]
struct Snapshot {
    rows: Arc<Vec<Receipt>>,
    status: Option<String>,
}

#[derive(Default)]
pub(crate) struct Store(Mutex<Snapshot>);

impl Store {
    pub(crate) fn receipts(&self) -> Arc<Vec<Receipt>> {
        self.0.lock().unwrap().rows.clone()
    }
}

pub(crate) fn start(app: AppHandle, store: Arc<Store>) {
    std::thread::spawn(move || {
        let source = orchestra_dir();
        let archive = std::env::var_os("LOCALAPPDATA")
            .map(|dir| PathBuf::from(dir).join("Agents/runs/workers.json"));
        let mut index = Index::load(archive.as_deref());
        loop {
            let status = index
                .refresh(&source, archive.as_deref())
                .err()
                .map(|error| format!("Could not update run history. {error}"))
                .or_else(|| index.archive_error.clone());
            let changed = {
                let mut snapshot = store.0.lock().unwrap();
                let changed =
                    !Arc::ptr_eq(&snapshot.rows, &index.rows) || snapshot.status != status;
                snapshot.rows = index.rows.clone();
                snapshot.status = status;
                changed
            };
            if changed {
                let _ = app.emit("runs-changed", ());
            }
            std::thread::sleep(std::time::Duration::from_secs(10));
        }
    });
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RoutingGroup {
    provider: String,
    account: Option<String>,
    completed: usize,
    median_sec: Option<f64>,
}

#[derive(Default, Serialize)]
struct Routing {
    runs: usize,
    switches: usize,
    fallbacks: usize,
    groups: Vec<RoutingGroup>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ReceiptOutcome {
    Failed,
    Completed,
}

fn receipt_page<'a>(
    rows: impl Iterator<Item = &'a Receipt>,
    outcome: Option<ReceiptOutcome>,
    limit: usize,
) -> (Vec<Vec<Receipt>>, bool) {
    let matches_outcome = |row: &Receipt| match outcome {
        Some(ReceiptOutcome::Failed) => row.exit != 0,
        Some(ReceiptOutcome::Completed) => row.exit == 0,
        None => true,
    };
    let list_row = |row: &Receipt| Receipt {
        summary: None,
        ..row.clone()
    };
    let mut rows = rows.peekable();
    let mut groups = Vec::new();
    while let Some(first) = rows.next() {
        if !matches_outcome(first) {
            continue;
        }
        if groups.len() == limit {
            return (groups, true);
        }
        let mut group = vec![list_row(first)];
        while let Some(row) = rows.next_if(|row| row.repeats(first)) {
            group.push(list_row(row));
        }
        groups.push(group);
    }
    (groups, false)
}

fn routing<'a>(rows: impl Iterator<Item = &'a Receipt>) -> Routing {
    let mut stats = Routing::default();
    let mut groups = BTreeMap::<_, (usize, Vec<f64>)>::new();
    for row in rows {
        stats.runs += 1;
        stats.switches += row.switched_from.len();
        stats.fallbacks += usize::from(row.fallback_from.is_some());
        let (completed, times) = groups.entry((&row.provider, &row.account)).or_default();
        if row.exit == 0 {
            *completed += 1;
            times.extend(row.duration_sec);
        }
    }
    for ((provider, account), (completed, mut times)) in groups {
        times.sort_by(f64::total_cmp);
        let count = times.len();
        let median_sec = (count > 0).then(|| times[(count - 1) / 2] / 2.0 + times[count / 2] / 2.0);
        stats.groups.push(RoutingGroup {
            provider: provider.clone(),
            account: account.clone(),
            completed,
            median_sec,
        });
    }
    stats
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RunList {
    groups: Vec<Vec<Receipt>>,
    has_more: bool,
    days: BTreeSet<NaiveDate>,
    projects: BTreeSet<String>,
    routing: Routing,
    status: Option<String>,
}

#[tauri::command]
pub(crate) async fn run_history(
    day: Option<NaiveDate>,
    project: Option<String>,
    range: Option<String>,
    outcome: Option<ReceiptOutcome>,
    limit: Option<usize>,
    store: tauri::State<'_, Arc<Store>>,
) -> Result<RunList, String> {
    let (source, status) = {
        let snapshot = store.0.lock().unwrap();
        (snapshot.rows.clone(), snapshot.status.clone())
    };
    tauri::async_runtime::spawn_blocking(move || {
        let today = Local::now().date_naive();
        let since = match range.as_deref() {
            Some("today") => Some(today),
            Some("7d") => Some(today - Days::new(6)),
            Some("30d") => Some(today - Days::new(29)),
            Some("all") | None => None,
            _ => return Err("Invalid routing range.".into()),
        };
        let selected = source
            .iter()
            .filter(|row| project.as_ref().is_none_or(|name| &row.project == name));
        let routing = if range.is_some() {
            routing(
                selected
                    .clone()
                    .filter(|row| since.is_none_or(|since| (since..=today).contains(&row.day()))),
            )
        } else {
            Routing::default()
        };
        let (mut groups, has_more) = if range.is_some() {
            (Vec::new(), false)
        } else {
            receipt_page(
                selected
                    .clone()
                    .filter(|row| day.is_none_or(|day| row.day() == day)),
                outcome,
                limit.unwrap_or(50).max(1),
            )
        };
        if let Some(titles) = (!groups.is_empty()).then(Titles::open).flatten() {
            for row in groups.iter_mut().flatten() {
                row.title_info = row.cos_title(&titles);
            }
        }
        Ok(RunList {
            groups,
            has_more,
            days: selected.map(Receipt::day).collect(),
            projects: source
                .iter()
                .map(|row| row.project.clone())
                .filter(|name| !name.is_empty())
                .collect(),
            routing,
            status,
        })
    })
    .await
    .map_err(|error| error.to_string())?
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Review {
    summary: Option<String>,
    diff: Option<diff::Diff>,
    diff_error: Option<String>,
    title_info: Option<TitleInfo>,
}

#[tauri::command]
pub(crate) async fn run_review(
    id: String,
    store: tauri::State<'_, Arc<Store>>,
) -> Result<Review, String> {
    let rows = store.receipts();
    tauri::async_runtime::spawn_blocking(move || {
        let row = rows
            .iter()
            .find(|row| row.id == id)
            .ok_or("This receipt is no longer available.")?;
        let result = row
            .folder
            .as_deref()
            .map(|path| diff::read(Path::new(path)))
            .transpose();
        let (diff, diff_error) = match result {
            Ok(diff) => (diff, None),
            Err(error) => (None, Some(error)),
        };
        Ok(Review {
            summary: row.summary.clone(),
            diff,
            diff_error,
            title_info: Titles::open().and_then(|titles| row.indexed_title(&titles)),
        })
    })
    .await
    .map_err(|error| error.to_string())?
}

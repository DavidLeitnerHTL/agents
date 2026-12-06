mod followup;
pub(crate) mod orchestra;
#[cfg(test)]
mod tests;

use crate::activity::orchestra::orchestra_dir;
use chrono::{Duration, Utc};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub(crate) struct Store(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    messages: Vec<followup::FollowUp>,
    runs: orchestra::Runs,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Effort {
    Low,
    #[default]
    Medium,
    High,
    XHigh,
}

impl Effort {
    fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::XHigh => "xhigh",
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Route {
    provider: String,
    account: Option<String>,
    model: Option<String>,
    family: Option<String>,
    effort: Effort,
    #[serde(default)]
    fallback: bool,
    switched_from: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Task {
    folder: String,
    write: bool,
    effort: Option<Effort>,
}

impl Task {
    fn validate(&self) -> Result<(), String> {
        let path = Path::new(&self.folder);
        if path.is_absolute() && path.is_dir() {
            Ok(())
        } else {
            Err("Choose an existing folder.".into())
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Preset {
    id: Option<u32>,
    name: String,
    #[serde(flatten)]
    task: Task,
    title_template: String,
}

#[derive(Default, Deserialize, Serialize)]
struct Settings {
    presets: Vec<Preset>,
    recent: Vec<Folder>,
}

#[derive(Deserialize, Serialize)]
struct Folder {
    path: String,
    at: i64,
}

impl Settings {
    fn read(path: &Path) -> Result<Self, String> {
        match fs::read_to_string(path) {
            Ok(contents) => serde_json::from_str(&contents)
                .map_err(|e| format!("Task settings could not be read: {e}")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(format!("Task settings could not be opened: {error}")),
        }
    }

    fn save_preset(&mut self, mut preset: Preset) -> Result<u32, String> {
        preset.task.validate()?;
        preset.name = preset.name.trim().to_owned();
        if preset.name.is_empty()
            || preset.name.chars().count() > 80
            || preset.title_template.chars().count() > 160
        {
            return Err("Enter a preset name up to 80 characters and a title template up to 160 characters.".into());
        }
        if let Some(id) = preset.id {
            let existing = self
                .presets
                .iter_mut()
                .find(|row| row.id == Some(id))
                .ok_or("That preset has already been deleted.")?;
            *existing = preset;
            Ok(id)
        } else {
            let id = self
                .presets
                .iter()
                .filter_map(|row| row.id)
                .max()
                .unwrap_or(0)
                .checked_add(1)
                .ok_or("Too many presets.")?;
            preset.id = Some(id);
            self.presets.push(preset);
            Ok(id)
        }
    }

    fn delete_preset(&mut self, id: u32) -> Result<(), String> {
        let index = self
            .presets
            .iter()
            .position(|row| row.id == Some(id))
            .ok_or("That preset has already been deleted.")?;
        self.presets.remove(index);
        Ok(())
    }

    fn remember(&mut self, path: String) {
        let key = folder_key(&path);
        self.recent.retain(|row| folder_key(&row.path) != key);
        self.recent.insert(
            0,
            Folder {
                path,
                at: Utc::now().timestamp_millis(),
            },
        );
        self.recent.truncate(20);
    }
}

fn root() -> Result<PathBuf, String> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|p| p.join("Agents/tasks"))
        .ok_or("The Agents data folder is unavailable.".into())
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let data = fs::read(path).ok()?;
    serde_json::from_slice(data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&data)).ok()
}

pub(crate) fn write_json(path: &Path, data: &impl Serialize) -> Result<(), String> {
    let tmp = stage_json(path, data)?;
    tmp.persist(path).map_err(|e| e.error.to_string())?;
    Ok(())
}

fn stage_json(path: &Path, data: &impl Serialize) -> Result<tempfile::NamedTempFile, String> {
    let parent = path
        .parent()
        .ok_or("The Agents data folder is unavailable.")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    serde_json::to_writer(&mut tmp, data).map_err(|e| e.to_string())?;
    tmp.as_file().sync_all().map_err(|e| e.to_string())?;
    Ok(tmp)
}

fn tail(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let mut file = File::open(path)?;
    let start = file.metadata()?.len().saturating_sub(limit);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes)?;
    if start > 0 {
        let first = bytes
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(bytes.len(), |i| i + 1);
        bytes.drain(..first);
    }
    Ok(bytes)
}

fn folder_key(folder: &str) -> String {
    let trimmed = folder.trim_end_matches(['\\', '/']);
    if cfg!(windows) {
        trimmed.replace('/', "\\").to_lowercase()
    } else {
        trimmed.into()
    }
}

fn recent(settings: Settings, state: &Path) -> Vec<String> {
    let mut folders = BTreeMap::<String, Folder>::new();
    let mut record = |path: &str, at: i64| {
        let key = folder_key(path);
        if folders.get(&key).is_none_or(|old| old.at < at)
            && Path::new(path).is_absolute()
            && Path::new(path).is_dir()
        {
            folders.insert(
                key,
                Folder {
                    path: path.into(),
                    at,
                },
            );
        }
    };
    for folder in settings.recent {
        record(&folder.path, folder.at);
    }
    if let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
        if let Ok(bytes) = tail(&home.join(".claude/history.jsonl"), 512 * 1024) {
            for row in bytes
                .split(|byte| *byte == b'\n')
                .rev()
                .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
            {
                if let (Some(path), Some(at)) = (row["project"].as_str(), row["timestamp"].as_i64())
                {
                    record(path, at);
                }
            }
        }
        let accounts = std::env::var_os("ORCHESTRA_CODEX_ACCOUNTS")
            .map(PathBuf::from)
            .unwrap_or_else(|| state.join("codex-accounts.json"));
        let slots: Vec<Value> = read_json(&accounts).unwrap_or_default();
        let mut homes = vec![home.join(".codex")];
        homes.extend(
            slots
                .iter()
                .filter_map(|row| row["home"].as_str())
                .map(PathBuf::from),
        );
        homes.sort();
        homes.dedup();
        let now = chrono::Local::now();
        let mut files = Vec::new();
        for day in 0..14 {
            let date = (now - Duration::days(day)).format("%Y/%m/%d").to_string();
            for home in &homes {
                files.extend(
                    fs::read_dir(home.join("sessions").join(&date))
                        .into_iter()
                        .flatten()
                        .filter_map(Result::ok)
                        .filter(|entry| entry.file_name().to_string_lossy().starts_with("rollout-"))
                        .filter_map(|entry| {
                            Some((entry.metadata().ok()?.modified().ok()?, entry.path()))
                        }),
                );
            }
        }
        files.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
        for (at, path) in files.into_iter().take(80) {
            let mut first = String::new();
            if File::open(path)
                .and_then(|file| BufReader::new(file.take(64 * 1024)).read_line(&mut first))
                .is_ok()
            {
                if let Ok(row) = serde_json::from_str::<Value>(&first) {
                    if let Some(path) = row.pointer("/payload/cwd").and_then(Value::as_str) {
                        record(path, chrono::DateTime::<Utc>::from(at).timestamp_millis());
                    }
                }
            }
        }
    }
    for folder in ["workers", "workers/done"] {
        for row in orchestra::worker_records(&state.join(folder)) {
            if let (Some(path), Some(at)) = (
                row["dir"].as_str(),
                row["startedAt"]
                    .as_str()
                    .and_then(|at| at.parse::<chrono::DateTime<Utc>>().ok()),
            ) {
                record(path, at.timestamp_millis());
            }
        }
    }
    let mut folders: Vec<_> = folders.into_values().collect();
    folders.sort_by_key(|folder| std::cmp::Reverse(folder.at));
    folders
        .into_iter()
        .take(20)
        .map(|folder| folder.path)
        .collect()
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| e.to_string())?
}

#[derive(Serialize)]
pub(crate) struct TaskSettings {
    presets: Vec<Preset>,
    folders: Vec<String>,
}

#[tauri::command]
pub(crate) async fn task_settings() -> Result<TaskSettings, String> {
    blocking(|| {
        let settings = Settings::read(&root()?.join("settings.json"))?;
        Ok(TaskSettings {
            presets: settings.presets.clone(),
            folders: recent(settings, &orchestra_dir()),
        })
    })
    .await
}

#[tauri::command]
pub(crate) async fn task_preset_save(
    preset: Preset,
    store: tauri::State<'_, Store>,
) -> Result<Vec<Preset>, String> {
    let gate = store.0.clone();
    blocking(move || {
        let _lock = gate.lock().unwrap();
        let path = root()?.join("settings.json");
        let mut settings = Settings::read(&path)?;
        settings.save_preset(preset)?;
        write_json(&path, &settings)?;
        Ok(settings.presets)
    })
    .await
}

#[tauri::command]
pub(crate) async fn task_preset_delete(
    id: u32,
    store: tauri::State<'_, Store>,
) -> Result<Vec<Preset>, String> {
    let gate = store.0.clone();
    blocking(move || {
        let _lock = gate.lock().unwrap();
        let path = root()?.join("settings.json");
        let mut settings = Settings::read(&path)?;
        settings.delete_preset(id)?;
        write_json(&path, &settings)?;
        Ok(settings.presets)
    })
    .await
}

#[tauri::command]
pub(crate) async fn task_browse(
    window: tauri::WebviewWindow,
    folder: Option<String>,
) -> Result<Option<String>, String> {
    crate::picker::browse(window, folder).await
}

#[tauri::command]
pub(crate) async fn task_preview(effort: Option<Effort>) -> Result<orchestra::Preview, String> {
    blocking(move || orchestra::preview(effort.unwrap_or_default())).await
}

#[tauri::command]
pub(crate) async fn task_launch(
    task: Task,
    title: String,
    prompt: String,
    store: tauri::State<'_, Store>,
) -> Result<String, String> {
    let gate = store.0.clone();
    blocking(move || {
        task.validate()?;
        let title = title.trim();
        if title.is_empty() || title.chars().count() > 120 || title.contains(['\n', '\r', '\0']) {
            return Err("Enter a title up to 120 characters.".into());
        }
        let prompt = prompt.trim();
        if prompt.is_empty() || prompt.encode_utf16().count() > 48_000 {
            return Err("Enter a task up to 48,000 characters.".into());
        }
        let root = root()?;
        let mut state = gate.lock().unwrap();
        let id = orchestra::launch(&root.join("runs"), &mut state.runs, &task, title, prompt)?;
        let path = root.join("settings.json");
        if let Ok(mut settings) = Settings::read(&path) {
            settings.remember(task.folder);
            if let Err(error) = write_json(&path, &settings) {
                eprintln!("Could not save recent task folder: {error}");
            }
        }
        Ok(id)
    })
    .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Status {
    workers: Vec<followup::ChatWorker>,
    runs: Vec<orchestra::Run>,
    follow_ups: Vec<followup::Delivery>,
}

#[tauri::command]
pub(crate) async fn task_status(store: tauri::State<'_, Store>) -> Result<Status, String> {
    let task_state = store.0.clone();
    blocking(move || {
        let state = orchestra_dir();
        let mut task_state = task_state.lock().unwrap();
        let live: Vec<_> = orchestra::worker_records(&state.join("workers"))
            .filter(orchestra::live)
            .collect();
        let workers = live
            .iter()
            .filter_map(followup::ChatWorker::from_record)
            .collect();
        let runs = orchestra::runs(&root()?.join("runs"), &mut task_state.runs, &live);
        let follow_ups = followup::update(&mut task_state.messages, &state, &live);
        Ok(Status {
            workers,
            runs,
            follow_ups,
        })
    })
    .await
}

#[tauri::command]
pub(crate) async fn task_follow_up(
    worker: String,
    message: String,
    store: tauri::State<'_, Store>,
) -> Result<(), String> {
    let task_state = store.0.clone();
    blocking(move || {
        let mut task_state = task_state.lock().unwrap();
        followup::enqueue(&root()?, &orchestra_dir(), &mut task_state.messages, &worker, &message)
    })
    .await
}

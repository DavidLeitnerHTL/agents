mod desk;
mod index;
mod messages;
mod open;
pub(crate) mod sources;
#[cfg(test)]
mod tests;

pub(crate) use index::cos_project_hints;
use index::{Hit, Index, Passage};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Provider {
    Claude,
    Codex,
    Cos,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TitleInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) worker_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) session_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) prompt: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Session {
    key: String,
    id: String,
    provider: Provider,
    account: String,
    folder: String,
    title: String,
    at: i64,
    source: PathBuf,
    home: PathBuf,
    can_continue: bool,
    named: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    title_is_metadata: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    worker_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    title_info: Option<TitleInfo>,
}

impl Session {
    fn new(provider: Provider, account: &str, id: &str, source: &Path) -> Self {
        let name = match provider {
            Provider::Claude => "claude",
            Provider::Codex => "codex",
            Provider::Cos => "cos",
        };
        Self {
            key: format!("{name}:{account}:{id}"),
            id: id.into(),
            provider,
            account: account.into(),
            folder: String::new(),
            title: String::new(),
            at: 0,
            source: source.into(),
            home: PathBuf::new(),
            can_continue: provider == Provider::Claude,
            named: false,
            title_is_metadata: false,
            worker_title: None,
            title_info: None,
        }
    }

    fn set_title(&mut self, text: &str) {
        self.title = text
            .trim()
            .lines()
            .next()
            .unwrap_or_default()
            .trim()
            .chars()
            .take(180)
            .collect();
    }
}

pub(crate) fn folder_key(folder: &str) -> String {
    if cfg!(windows) {
        let folder = folder.replace('/', "\\").to_lowercase();
        let folder = if let Some(unc) = folder.strip_prefix("\\\\?\\unc\\") {
            format!("\\\\{unc}")
        } else {
            folder.strip_prefix("\\\\?\\").unwrap_or(&folder).into()
        };
        let trimmed = folder.trim_end_matches('\\');
        if trimmed.len() == 2 && trimmed.ends_with(':') && folder.len() > trimmed.len() {
            format!("{trimmed}\\")
        } else {
            trimmed.into()
        }
    } else {
        if folder == "/" {
            folder.into()
        } else {
            folder.trim_end_matches('/').into()
        }
    }
}

fn path() -> Result<PathBuf, String> {
    std::env::var_os("LOCALAPPDATA")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .map(|path| path.join("Agents/projects/index.sqlite"))
        .ok_or_else(|| "The Agents data folder is unavailable.".into())
}

#[derive(Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Status {
    ready: bool,
    building: bool,
    error: Option<&'static str>,
}

#[derive(Default)]
pub(crate) struct Store(Mutex<Status>);

fn publish(app: &AppHandle, store: &Store, status: Status) {
    *store.0.lock().unwrap() = status.clone();
    let _ = app.emit("projects-changed", status);
}

pub(crate) fn start(app: AppHandle, store: Arc<Store>) {
    std::thread::spawn(move || {
        let mut catalog = sources::Catalog::default();
        let home = sources::home();
        let orchestra = sources::orchestra();
        let mut first = true;
        loop {
            let mut index = match path().ok().and_then(|path| Index::writer(&path).ok()) {
                Some(index) => index,
                None => {
                    publish(
                        &app,
                        &store,
                        Status {
                            error: Some("The local search index is unavailable."),
                            ..Status::default()
                        },
                    );
                    std::thread::sleep(Duration::from_secs(30));
                    continue;
                }
            };
            let status = Status {
                ready: true,
                building: first,
                error: None,
            };
            if first {
                publish(&app, &store, status.clone());
            }
            let jobs = catalog.discover(&home, &orchestra);
            let mut seen = HashSet::with_capacity(jobs.len());
            let mut last_notice = Instant::now();
            let mut changed = false;
            let mut errors = false;
            for job in jobs {
                match index.import(&job) {
                    Ok(imported) => changed |= imported,
                    Err(_) => errors = true,
                }
                seen.insert(job.path);
                if changed && last_notice.elapsed() >= Duration::from_secs(2) {
                    publish(&app, &store, status.clone());
                    last_notice = Instant::now();
                    changed = false;
                }
            }
            match index.prune(&seen) {
                Ok(removed) => changed |= removed,
                Err(_) => errors = true,
            }
            let done = Status {
                ready: true,
                building: false,
                error: errors.then_some("Some local history could not be indexed."),
            };
            if changed || *store.0.lock().unwrap() != done {
                publish(&app, &store, done);
            }
            first = false;
            std::thread::sleep(Duration::from_secs(20));
        }
    });
}

async fn background<T: Send + 'static>(
    work: impl FnOnce() -> index::Result<T> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|_| "The Projects request did not finish.".to_string())?
        .map_err(|error| error.to_string())
}

fn reader() -> index::Result<Index> {
    Index::reader(&path()?)
}

pub(crate) struct Titles(Index);

impl Titles {
    pub(crate) fn open() -> Option<Self> {
        reader().ok().map(Self)
    }

    pub(crate) fn session(&self, key: &str) -> Option<TitleInfo> {
        let session = self.0.session(key).ok()??;
        self.0.title_info(&session).ok()
    }

    pub(crate) fn codex_path(&self, path: &Path) -> Option<TitleInfo> {
        let session = self.0.session_at(path).ok()??;
        self.0.title_info(&session).ok()
    }
}

#[tauri::command]
pub(crate) fn project_status(store: tauri::State<'_, Arc<Store>>) -> Status {
    store.0.lock().unwrap().clone()
}

#[tauri::command]
pub(crate) async fn project_desk(
    folder: Option<String>,
    snapshot: tauri::State<'_, crate::SharedStore>,
    runs: tauri::State<'_, Arc<crate::runs::Store>>,
) -> Result<desk::Desk, String> {
    let snapshot = snapshot.last_good();
    let receipts = runs.receipts();
    background(move || {
        desk::load(
            &reader()?,
            &sources::orchestra(),
            snapshot.as_ref(),
            folder,
            &receipts,
        )
    })
    .await
}

#[tauri::command]
pub(crate) async fn project_search(query: String) -> Result<Vec<Hit>, String> {
    background(move || reader()?.search(&query)).await
}

#[tauri::command]
pub(crate) async fn project_pin(
    folder: String,
    kind: String,
    id: String,
    title: String,
    pin: bool,
) -> Result<(), String> {
    background(move || {
        if !matches!(kind.as_str(), "session" | "handoff" | "run")
            || id.is_empty()
            || id.len() > 1024
            || (!folder.is_empty() && !Path::new(&folder).is_absolute())
        {
            return Err("Invalid pin.".into());
        }
        let title: String = title.chars().take(180).collect();
        Index::writer(&path()?)?.pin(&folder_key(&folder), &kind, &id, &title, pin)
    })
    .await
}

#[tauri::command]
pub(crate) async fn project_open(
    id: String,
    snapshot: tauri::State<'_, crate::SharedStore>,
) -> Result<(), String> {
    let snapshot = snapshot.last_good();
    background(move || {
        let selected = reader()?
            .session(&id)?
            .ok_or("This session is no longer available.")?;
        open::session(selected, snapshot.as_ref()).map_err(Into::into)
    })
    .await
}

#[tauri::command]
pub(crate) async fn project_passages(
    id: String,
    message: Option<i64>,
    message_key: Option<String>,
    query: Option<String>,
) -> Result<Vec<Passage>, String> {
    background(move || {
        reader()?.passages(&id, message, message_key.as_deref(), query.as_deref())
    })
    .await
}

#[tauri::command]
pub(crate) async fn project_handoff(id: String) -> Result<String, String> {
    background(move || desk::handoff(&sources::orchestra(), &id)).await
}

use super::{folder_key, Provider, Session};
use crate::activity::orchestra::{orchestra_dir, process_alive, profiles};
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub(crate) fn json(path: &Path) -> Option<Value> {
    let bytes = fs::read(path).ok()?;
    parse(&bytes)
}

pub(crate) fn parse(bytes: &[u8]) -> Option<Value> {
    serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes)).ok()
}

pub(crate) fn string<'a>(row: &'a Value, key: &str) -> &'a str {
    row[key].as_str().unwrap_or_default()
}

pub(crate) fn time(row: &Value) -> i64 {
    row.as_i64()
        .or_else(|| {
            DateTime::parse_from_rfc3339(row.as_str()?)
                .ok()
                .map(|at| at.timestamp_millis())
        })
        .unwrap_or_default()
}

pub(super) fn stamp(meta: &fs::Metadata) -> (u64, Option<SystemTime>, Option<SystemTime>) {
    (meta.len(), meta.modified().ok(), meta.created().ok())
}

fn walk(dir: &Path, deep: bool, visit: &mut impl FnMut(PathBuf)) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        match entry.file_type() {
            Ok(ty) if deep && ty.is_dir() => walk(&entry.path(), deep, visit),
            Ok(ty) if ty.is_file() => visit(entry.path()),
            _ => {}
        }
    }
}

fn ext(path: &Path, extension: &str) -> bool {
    path.extension().is_some_and(|ext| ext == extension)
}

pub(super) enum Kind {
    Claude {
        parent: Option<String>,
    },
    Codex {
        account: String,
        home: PathBuf,
        archived: bool,
        title: Option<String>,
        worker_title: Option<String>,
    },
    Cos {
        key: String,
        legacy: bool,
    },
    CosMeta(Session),
}

pub(super) struct Job {
    pub(super) path: PathBuf,
    pub(super) kind: Kind,
}

impl Job {
    pub(super) fn claude(path: PathBuf, parent: Option<String>) -> Self {
        Self {
            path,
            kind: Kind::Claude { parent },
        }
    }

    pub(super) fn codex(path: PathBuf, account: &str, home: PathBuf, archived: bool) -> Self {
        Self {
            path,
            kind: Kind::Codex {
                account: account.into(),
                home,
                archived,
                title: None,
                worker_title: None,
            },
        }
    }

    pub(super) fn cos(path: PathBuf, session: &Session, legacy: bool) -> Self {
        Self {
            path,
            kind: Kind::Cos {
                key: session.key.clone(),
                legacy,
            },
        }
    }
}

pub(crate) fn codex_homes(home: &Path, orchestra: &Path) -> Vec<(String, PathBuf)> {
    let file = std::env::var_os("ORCHESTRA_CODEX_ACCOUNTS")
        .map(PathBuf::from)
        .unwrap_or_else(|| orchestra.join("codex-accounts.json"));
    let mut seen = HashSet::new();
    let mut homes: Vec<_> = json(&file)
        .and_then(|row| row.as_array().cloned())
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let account = string(&row, "name");
            let path = PathBuf::from(row["home"].as_str()?);
            let path = path.strip_prefix("~").map(|p| home.join(p)).unwrap_or(path);
            (path.is_absolute()
                && !account.is_empty()
                && account.len() <= 16
                && account
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                && seen.insert(folder_key(&path.to_string_lossy())))
            .then(|| (account.into(), path))
        })
        .collect();
    let default = home.join(".codex");
    if seen.insert(folder_key(&default.to_string_lossy())) {
        homes.push((String::new(), default));
    }
    homes
}

pub(crate) fn workers(root: &Path, active: bool) -> Vec<Value> {
    let dir = root.join(if active { "workers" } else { "workers/done" });
    let mut output = Vec::new();
    walk(&dir, false, &mut |path| {
        if !ext(&path, "json") {
            return;
        }
        if let Some(row) = json(&path) {
            let alive = || {
                let pid = row["pid"].as_u64().and_then(|pid| u32::try_from(pid).ok());
                let started = DateTime::from_timestamp_millis(time(&row["startedAt"]));
                pid.zip(started)
                    .is_some_and(|(pid, at)| process_alive(pid, at))
            };
            if !active || alive() {
                output.push(row);
            }
        }
    });
    output
}

pub(super) fn cos_session(
    row: &Value,
    path: &Path,
    account: &str,
    folder: &str,
    worker: &str,
) -> Session {
    let id = string(row, "id");
    let mut session = Session::new(Provider::Cos, account, id, path);
    session.title = string(row, "title").into();
    session.named = row["titleSource"] != "fallback";
    session.folder = [
        worker,
        string(row, "cwd"),
        string(&row["origin"], "cwd"),
        folder,
    ]
    .into_iter()
    .find(|path| Path::new(path).is_absolute())
    .unwrap_or_default()
    .into();
    session.at = time(&row["updatedAt"]).max(time(&row["startedAt"]));
    session.can_continue = safe_session_id(id) && safe_session_id(string(row, "conversationId"));
    session
}

pub(crate) fn safe_session_id(id: &str) -> bool {
    (8..=64).contains(&id.len())
        && id
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_alphanumeric())
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

type Stamp = (u64, Option<SystemTime>, Option<SystemTime>);

#[derive(Default)]
struct CodexNames {
    stamp: Option<Stamp>,
    names: HashMap<String, String>,
}

impl CodexNames {
    fn refresh(&mut self, home: &Path) {
        let path = home.join("session_index.jsonl");
        let Ok(meta) = path.metadata() else { return };
        let current = stamp(&meta);
        if self.stamp == Some(current) {
            return;
        }
        let Ok(file) = File::open(path) else { return };
        let mut bytes = Vec::new();
        let mut reader = BufReader::new(file);
        while let Ok(n) = reader.read_until(b'\n', &mut bytes) {
            if n == 0 {
                break;
            }
            if let Some(row) = parse(&bytes) {
                let id = string(&row, "id");
                let title = string(&row, "thread_name");
                if safe_session_id(id) && !title.trim().is_empty() {
                    self.names
                        .insert(id.to_owned(), title.trim().chars().take(180).collect());
                }
            }
            bytes.clear();
        }
        self.stamp = Some(current);
    }

    fn title(&self, path: &Path) -> Option<String> {
        let stem = path.file_stem()?.to_str()?;
        self.names
            .get(stem.get(stem.len().checked_sub(36)?..)?)
            .cloned()
    }
}

#[derive(Default)]
pub(super) struct Catalog {
    cos_meta: HashMap<PathBuf, (Stamp, Value)>,
    codex_names: HashMap<PathBuf, CodexNames>,
    codex_workers: HashMap<(String, PathBuf), PathBuf>,
}

impl Catalog {
    pub(super) fn discover(&mut self, home: &Path, orchestra: &Path) -> Vec<Job> {
        let mut jobs = Vec::new();
        walk(&home.join(".claude/projects"), true, &mut |path| {
            if !ext(&path, "jsonl") {
                return;
            }
            let ancestors = path
                .parent()
                .and_then(|dir| (dir.file_name()? == "subagents").then(|| dir.parent())?);
            let parent = ancestors
                .and_then(Path::file_name)
                .and_then(|name| name.to_str())
                .filter(|id| safe_session_id(id))
                .map(str::to_string);
            jobs.push(Job::claude(path, parent));
        });

        let workers: HashMap<_, _> = workers(orchestra, false)
            .into_iter()
            .chain(workers(orchestra, true))
            .filter_map(|row| Some((row["id"].as_str()?.to_owned(), row)))
            .collect();
        self.codex_workers
            .retain(|(id, _), _| workers.contains_key(id));
        let default_path = home.join(".codex");
        let mut cos_workers = HashMap::new();
        for row in workers.values().filter(|row| row["provider"] == "chat") {
            let slot = row["chatAccount"].as_str().unwrap_or("A");
            let id = string(row, "sessionId");
            if safe_session_id(id) {
                let rank = |row: &Value| (time(&row["startedAt"]), time(&row["endedAt"]));
                let current = cos_workers.entry((slot, id)).or_insert(row);
                if rank(current) < rank(row) {
                    *current = row;
                }
            }
        }

        for (account, home) in codex_homes(home, orchestra) {
            let mut worker_titles = HashMap::new();
            for (id, row) in workers.iter().filter(|(_, row)| {
                row["provider"] == "codex"
                    && row["account"].as_str().map_or_else(
                        || {
                            folder_key(&home.to_string_lossy())
                                == folder_key(&default_path.to_string_lossy())
                        },
                        |slot| slot == account,
                    )
            }) {
                let Some(started) = DateTime::from_timestamp_millis(time(&row["startedAt"]))
                    .filter(|at| at.timestamp_millis() > 0)
                else {
                    continue;
                };
                let title = string(row, "title");
                if title.trim().is_empty() || title.to_lowercase().starts_with("wächter:") {
                    continue;
                }
                let key = (id.clone(), home.clone());
                let path = self.codex_workers.get(&key).cloned().or_else(|| {
                    let path = crate::live::match_transcript(&home, string(row, "dir"), started)?;
                    self.codex_workers.insert(key, path.clone());
                    Some(path)
                });
                if let Some(path) = path {
                    worker_titles
                        .entry(path)
                        .and_modify(|title| *title = None)
                        .or_insert(Some(title));
                }
            }
            let names = self.codex_names.entry(home.clone()).or_default();
            names.refresh(&home);
            for entry in fs::read_dir(&home).into_iter().flatten().flatten() {
                if !entry.file_type().is_ok_and(|ty| ty.is_dir()) {
                    continue;
                }
                let name = entry.file_name();
                let name = name.to_string_lossy();
                let archived = name != "sessions";
                if archived
                    && name != "archived_sessions"
                    && !name.starts_with("sessions-replaced-")
                {
                    continue;
                }
                walk(&entry.path(), true, &mut |path| {
                    if ext(&path, "jsonl")
                        && path
                            .file_name()
                            .is_some_and(|name| name.to_string_lossy().starts_with("rollout-"))
                    {
                        let name = names.title(&path);
                        let linked = worker_titles
                            .get(&path)
                            .copied()
                            .flatten()
                            .map(str::to_owned);
                        let mut job = Job::codex(path, &account, home.clone(), archived);
                        if let Kind::Codex {
                            title,
                            worker_title,
                            ..
                        } = &mut job.kind
                        {
                            *title = name;
                            *worker_title = linked;
                        }
                        jobs.push(job);
                    }
                });
            }
        }

        let mut seen_meta = HashSet::new();
        let mut cos = Vec::new();
        for profile in profiles(orchestra) {
            let projects = json(&profile.dir.join("state/projects.json"));
            let folders: HashMap<_, _> = projects
                .as_ref()
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|row| row["remote"].is_null())
                .map(|row| (string(row, "id"), string(row, "path")))
                .collect();
            for dir in fs::read_dir(profile.dir.join("sessions"))
                .into_iter()
                .flatten()
                .flatten()
            {
                if !dir.file_type().is_ok_and(|ty| ty.is_dir()) {
                    continue;
                }
                let dir = dir.path();
                let meta = dir.join("meta.json");
                let Ok(metadata) = fs::symlink_metadata(&meta) else {
                    continue;
                };
                if !metadata.is_file() {
                    continue;
                }
                let current = stamp(&metadata);
                seen_meta.insert(meta.clone());
                if self
                    .cos_meta
                    .get(&meta)
                    .is_none_or(|(stamp, _)| *stamp != current)
                {
                    if let Some(row) = json(&meta) {
                        self.cos_meta.insert(meta.clone(), (current, row));
                    }
                }
                let Some((_, row)) = self.cos_meta.get(&meta) else {
                    continue;
                };
                let id = string(row, "id");
                if dir.file_name().and_then(|name| name.to_str()) != Some(id)
                    || !safe_session_id(id)
                {
                    continue;
                }
                let project = folders
                    .get(string(row, "projectId"))
                    .copied()
                    .unwrap_or_default();
                let worker = cos_workers.get(&(profile.name, id));
                let worker_dir = worker.map_or("", |row| string(row, "dir"));
                let mut session = cos_session(row, &meta, profile.name, project, worker_dir);
                session.worker_title = worker
                    .map(|row| string(row, "title"))
                    .filter(|title| !title.trim().is_empty())
                    .map(str::to_owned);
                cos.push((
                    session.at,
                    Job {
                        path: meta,
                        kind: Kind::CosMeta(session.clone()),
                    },
                ));
                let legacy = dir.join("messages.json");
                if legacy.is_file() {
                    cos.push((session.at, Job::cos(legacy, &session, true)));
                }
                walk(&dir.join("messages"), false, &mut |path| {
                    if ext(&path, "json") {
                        cos.push((session.at, Job::cos(path, &session, false)));
                    }
                });
            }
        }
        self.cos_meta.retain(|path, _| seen_meta.contains(path));
        jobs.sort_by_cached_key(|job| {
            let at = fs::metadata(&job.path)
                .and_then(|meta| meta.modified())
                .ok();
            std::cmp::Reverse(at)
        });
        cos.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
        let mut cos = cos.into_iter().map(|(_, job)| job);
        let mut combined = Vec::with_capacity(jobs.len() + cos.len());
        for job in jobs {
            combined.push(job);
            combined.extend(cos.by_ref().take(16));
        }
        combined.extend(cos);
        combined
    }
}

pub(crate) fn home() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_default()
}

pub(super) fn orchestra() -> PathBuf {
    orchestra_dir()
}

pub(super) fn now() -> i64 {
    Utc::now().timestamp_millis()
}

use super::index::{Index, Result};
use super::sources::{self, string, time};
use super::{folder_key, Provider, Session};
use crate::runs::Receipt;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Serialize)]
pub(crate) struct Folder {
    path: String,
    name: String,
    at: i64,
}

fn name(path: &str) -> &str {
    path.trim_end_matches(['\\', '/'])
        .rsplit(['\\', '/'])
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(path)
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Row {
    kind: &'static str,
    id: String,
    title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    title_info: Option<super::TitleInfo>,
    provider: Option<Provider>,
    account: String,
    at: i64,
    session: Option<Session>,
    pinned: bool,
    status: &'static str,
    live: Option<&'static str>,
    review: Option<String>,
}

impl Row {
    fn new(kind: &'static str, id: &str, title: &str, at: i64) -> Self {
        Self {
            kind,
            id: id.into(),
            title: title.into(),
            title_info: None,
            provider: None,
            account: String::new(),
            at,
            session: None,
            pinned: false,
            status: "",
            live: None,
            review: None,
        }
    }

    fn session(session: Session) -> Self {
        let mut row = Self::new("session", &session.key, &session.title, session.at);
        row.session = Some(session);
        row
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Desk {
    folders: Vec<Folder>,
    selected: String,
    pinned: Vec<Row>,
    active: Vec<Row>,
    recent: Vec<Row>,
    handoffs: Vec<Row>,
}

const LIVE_NODES: [(&str, Provider, &str); 4] = [
    ("codexA", Provider::Codex, "A"),
    ("codexB", Provider::Codex, "B"),
    ("cosA", Provider::Cos, "A"),
    ("cosB", Provider::Cos, "B"),
];

pub(super) fn fresh(snapshot: Option<&Value>) -> Option<&Value> {
    snapshot.filter(|snapshot| sources::now().abs_diff(time(&snapshot["updatedAt"])) <= 45_000)
}

pub(super) fn active_claude<'a>(snapshot: Option<&'a Value>, id: &str) -> Option<&'a Value> {
    fresh(snapshot)?["claude"]
        .as_array()?
        .iter()
        .find(|row| row["id"] == id && matches!(string(row, "state"), "run" | "wait"))
}

fn absolute(path: &str) -> bool {
    Path::new(path).is_absolute()
}

fn named_folder<'a>(title: &str, known: &[&'a str]) -> Option<&'a str> {
    if title.is_empty() {
        return None;
    }
    let mut matches = known
        .iter()
        .copied()
        .filter(|path| name(path).eq_ignore_ascii_case(title));
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

fn project_of<'a>(title: &'a str, known: &[&'a str]) -> &'a str {
    if absolute(title) {
        title
    } else {
        named_folder(title, known).unwrap_or_default()
    }
}

pub(super) fn load(
    index: &Index,
    root: &Path,
    snapshot: Option<&Value>,
    selected: Option<String>,
    receipts: &[Receipt],
) -> Result<Desk> {
    let sessions = index.sessions()?;
    let pins = index.pins()?;
    let workers = sources::workers(root, true);
    let mut folders = BTreeMap::<String, Folder>::new();
    let mut visit = |path: &str, at: i64| {
        if absolute(path) {
            let folder = folders.entry(folder_key(path)).or_insert_with(|| Folder {
                path: path.into(),
                name: name(path).into(),
                at,
            });
            folder.at = folder.at.max(at);
        }
    };
    let snapshots = fresh(snapshot);
    for row in &sessions {
        visit(&row.folder, row.at);
    }
    for worker in &workers {
        visit(string(worker, "dir"), time(&worker["startedAt"]));
    }
    if let Some(snapshot) = snapshots {
        for (node, _, _) in LIVE_NODES {
            let agent = &snapshot["agents"][node];
            if agent["state"] == "run" {
                let job = &agent["job"];
                visit(string(job, "project"), time(&job["startedAt"]));
            }
        }
        for row in snapshot["claude"].as_array().into_iter().flatten() {
            if matches!(string(row, "state"), "run" | "wait") {
                visit(string(row, "project"), time(&row["startedAt"]));
            }
        }
    }
    for (path, _, _) in pins.keys() {
        visit(path, 0);
    }
    let mut handoffs = Vec::new();
    let known: Vec<_> = folders
        .values()
        .map(|folder| folder.path.as_str())
        .collect();
    for (id, path, at) in handoff_files(root) {
        let Ok(body) = read_text(&path, 12 * 1024) else {
            continue;
        };
        let folder = handoff_folder(&id, &body, &known).unwrap_or_default();
        let title = body
            .lines()
            .find(|line| line.starts_with("# "))
            .map(|line| line.trim_start_matches("# ").trim())
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| id.trim_end_matches(".md"));
        handoffs.push((folder, Row::new("handoff", &id, title, at)));
    }
    for (path, row) in &handoffs {
        if absolute(path) {
            let folder = folders.entry(folder_key(path)).or_insert_with(|| Folder {
                path: path.clone(),
                name: name(path).into(),
                at: row.at,
            });
            folder.at = folder.at.max(row.at);
        }
    }
    let mut folders: Vec<_> = folders.into_values().collect();
    folders.sort_by(|a, b| {
        b.at.cmp(&a.at)
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.path.cmp(&b.path))
    });
    let known: Vec<_> = folders.iter().map(|f| f.path.as_str()).collect();
    let selected = selected
        .filter(|path| path.is_empty() || absolute(path))
        .unwrap_or_else(|| known.first().copied().unwrap_or_default().into());
    let selected_key = folder_key(&selected);
    let belongs = |path: &str| folder_key(path) == selected_key;
    let mut active = Vec::new();
    let mut seen_workers = HashSet::new();
    if let Some(snapshot) = snapshots {
        let by_id: HashMap<_, _> = workers.iter().map(|row| (string(row, "id"), row)).collect();
        for (node, provider, account) in LIVE_NODES {
            let agent = &snapshot["agents"][node];
            let job = &agent["job"];
            let id = string(job, "id");
            if agent["state"] != "run" || id.is_empty() {
                continue;
            }
            let worker = by_id.get(id);
            let folder = worker
                .map(|worker| string(worker, "dir"))
                .filter(|dir| absolute(dir))
                .unwrap_or_else(|| project_of(string(job, "project"), &known));
            if belongs(folder) {
                seen_workers.insert(id);
                let mut row = Row::new("run", id, string(job, "title"), time(&job["startedAt"]));
                row.title_info = worker.map(|worker| super::TitleInfo {
                    worker_title: Some(string(worker, "title").into()),
                    ..Default::default()
                });
                row.provider = Some(provider);
                row.account = account.into();
                row.status = "Running";
                row.live = Some("worker");
                active.push(row);
            }
        }
        for row in snapshot["claude"].as_array().into_iter().flatten() {
            if !matches!(string(row, "state"), "run" | "wait") {
                continue;
            }
            let id = string(row, "id");
            if id.is_empty() {
                continue;
            }
            let indexed = sessions
                .iter()
                .find(|session| session.provider == Provider::Claude && session.id == id);
            let folder = indexed
                .map(|row| row.folder.as_str())
                .filter(|dir| absolute(dir))
                .unwrap_or_else(|| project_of(string(row, "project"), &known));
            if belongs(folder) {
                let mut active_row =
                    Row::new("run", id, string(row, "title"), time(&row["startedAt"]));
                active_row.provider = Some(Provider::Claude);
                active_row.title_info = indexed
                    .map(|session| index.title_info(session))
                    .transpose()?;
                active_row.status = if row["state"] == "wait" {
                    "Waiting"
                } else {
                    "Running"
                };
                active_row.live = Some("claude");
                active.push(active_row);
            }
        }
    }
    for worker in workers.iter().filter(|row| belongs(string(row, "dir"))) {
        if !seen_workers.contains(string(worker, "id")) {
            active.extend(worker_row(worker));
        }
    }
    let mut pinned: Vec<_> = active
        .iter_mut()
        .filter_map(|row| {
            let pinned =
                pins.contains_key(&(selected_key.clone(), row.kind.into(), row.id.clone()));
            row.pinned = pinned;
            pinned.then(|| row.clone())
        })
        .collect();
    let mut recent = Vec::new();
    let mut counts = HashMap::new();
    for mut session in sessions.into_iter().filter(|row| belongs(&row.folder)) {
        let pin = pins.contains_key(&(selected_key.clone(), "session".into(), session.key.clone()));
        let count = counts.entry(session.provider).or_insert(0);
        if pin || *count < 12 {
            session.title_info = Some(index.title_info(&session)?);
            let mut row = Row::session(session);
            row.pinned = pin;
            if pin {
                pinned.push(row);
            } else {
                *count += 1;
                recent.push(row);
            }
        }
    }
    let mut visible_handoffs = Vec::new();
    for (_, mut row) in handoffs.into_iter().filter(|(path, _)| belongs(path)) {
        row.pinned = pins.contains_key(&(selected_key.clone(), "handoff".into(), row.id.clone()));
        if row.pinned {
            pinned.push(row)
        } else {
            visible_handoffs.push(row)
        }
    }
    let found: HashSet<_> = pinned
        .iter()
        .map(|row| (row.kind.to_owned(), row.id.clone()))
        .collect();
    let missing: Vec<_> = pins
        .into_iter()
        .filter(|((folder, kind, id), _)| {
            folder == &selected_key && !found.contains(&(kind.clone(), id.clone()))
        })
        .collect();
    for ((_, kind, id), title) in missing {
        let receipt = receipts.iter().find(|receipt| {
            kind == "run"
                && receipt.id.strip_prefix("done:") == Some(&id)
                && receipt.folder.as_deref().is_some_and(belongs)
        });
        let mut row = if let Some(receipt) = receipt {
            let mut row = Row::new(
                "run",
                &id,
                &receipt.title,
                receipt.ended_at.timestamp_millis(),
            );
            row.title_info = Some(super::TitleInfo {
                worker_title: Some(receipt.title.clone()),
                ..Default::default()
            });
            row.provider = Some(if receipt.provider == "chat" {
                Provider::Cos
            } else {
                Provider::Codex
            });
            row.account = receipt.account.clone().unwrap_or_default();
            row.status = "Finished";
            row.review = Some(receipt.id.clone());
            row
        } else {
            let mut row = Row::new("unavailable", &id, &title, 0);
            row.status = match kind.as_str() {
                "session" => "session",
                "handoff" => "handoff",
                _ => "run",
            };
            row
        };
        row.pinned = true;
        pinned.push(row);
    }
    for rows in [&mut active, &mut pinned, &mut visible_handoffs] {
        rows.sort_by(|a, b| {
            b.at.cmp(&a.at)
                .then_with(|| a.title.cmp(&b.title))
                .then_with(|| a.id.cmp(&b.id))
        });
    }
    Ok(Desk {
        folders,
        selected,
        pinned,
        active,
        recent,
        handoffs: visible_handoffs,
    })
}

fn worker_row(worker: &Value) -> Option<Row> {
    let id = worker["id"].as_str()?;
    let mut row = Row::new(
        "run",
        id,
        string(worker, "title"),
        time(&worker["startedAt"]),
    );
    row.title_info = Some(super::TitleInfo {
        worker_title: Some(row.title.clone()),
        ..Default::default()
    });
    let (provider, field) = if worker["provider"] == "chat" {
        (Provider::Cos, "chatAccount")
    } else {
        (Provider::Codex, "account")
    };
    row.provider = Some(provider);
    row.account = string(worker, field).into();
    row.status = "Running";
    Some(row)
}

fn handoff_files(root: &Path) -> impl Iterator<Item = (String, PathBuf, i64)> {
    fs::read_dir(root.join("handoffs"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|file| {
            let path = file.path();
            let meta = fs::symlink_metadata(&path).ok()?;
            if !meta.is_file() || path.extension().is_none_or(|ext| ext != "md") {
                return None;
            }
            let at =
                chrono::DateTime::<chrono::Utc>::from(meta.modified().ok()?).timestamp_millis();
            Some((file.file_name().to_str()?.into(), path, at))
        })
}

pub(super) fn handoff(root: &Path, id: &str) -> Result<String> {
    let (_, path, _) = handoff_files(root)
        .find(|(name, _, _)| name == id)
        .ok_or("This handoff is no longer available.")?;
    Ok(read_text(&path, 1024 * 1024)?)
}

fn read_text(path: &Path, limit: u64) -> std::io::Result<String> {
    let mut bytes = Vec::new();
    File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    let truncated = bytes.len() as u64 > limit;
    bytes.truncate(limit as usize);
    let mut text = String::from_utf8_lossy(&bytes)
        .trim_start_matches('\u{feff}')
        .to_owned();
    if truncated {
        text.push_str("\n\n…");
    }
    Ok(text)
}

pub(super) fn handoff_folder(file: &str, body: &str, known: &[&str]) -> Option<String> {
    for line in body.lines().take(32) {
        let line = line.trim_start_matches(|c: char| c == '-' || c == '*' || c.is_whitespace());
        let lower = line.to_lowercase();
        if ![
            "project",
            "projekt",
            "repo",
            "worktree",
            "folder",
            "ordner",
            "arbeitsverzeichnis",
        ]
        .iter()
        .any(|start| lower.starts_with(start))
        {
            continue;
        }
        let quoted = line
            .split('`')
            .skip(1)
            .step_by(2)
            .find(|path| absolute(path));
        let bare = line
            .char_indices()
            .find(|(i, ch)| {
                ch.is_ascii_alphabetic()
                    && line.as_bytes().get(i + 1) == Some(&b':')
                    && matches!(line.as_bytes().get(i + 2), Some(b'\\' | b'/'))
            })
            .map(|(i, _)| {
                let path = &line[i..];
                let end = [" — ", " – ", " (", ", ", "`"]
                    .iter()
                    .filter_map(|separator| path.find(separator))
                    .min()
                    .unwrap_or(path.len());
                path[..end].trim()
            });
        if let Some(path) = quoted.or(bare).filter(|path| absolute(path)) {
            return Some(path.into());
        }
    }
    let stem = file.trim_end_matches(".md").to_lowercase();
    let mut matching: Vec<_> = known
        .iter()
        .filter_map(|&path| {
            let key = name(path).to_lowercase();
            (stem == key
                || stem
                    .strip_prefix(&key)
                    .is_some_and(|tail| tail.starts_with(['-', '_'])))
            .then_some((key.len(), path))
        })
        .collect();
    matching.sort_unstable_by_key(|&(len, _)| std::cmp::Reverse(len));
    let &(len, path) = matching.first()?;
    matching
        .get(1)
        .is_none_or(|&(other, _)| other != len)
        .then(|| path.into())
}

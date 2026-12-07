use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Path, PathBuf};

use super::ledger::{
    day, hash, project, timestamp, Bucket, Entry, Ledger, Source, Tokens, VisibleMessage,
};
use super::scan::{changed, children, read_snapshot};
use super::Paths;

#[derive(Clone, Default, Deserialize, Serialize)]
pub(super) struct Meta {
    conversation: String,
    model: String,
    project: String,
    tool_calls: bool,
    multiple_chats: bool,
}

impl Meta {
    fn read(value: Value) -> Self {
        let selected = &value["selectedModel"];
        Self {
            conversation: string(&value["conversationId"]).to_string(),
            model: selected
                .as_str()
                .or_else(|| selected["model"].as_str())
                .unwrap_or_default()
                .to_string(),
            project: [string(&value["cwd"]), string(&value["origin"]["cwd"])]
                .into_iter()
                .find_map(folder_project)
                .unwrap_or_default(),
            tool_calls: value["toolCalls"].as_u64().unwrap_or(0) > 0,
            multiple_chats: value["chatIds"].as_array().is_some_and(|ids| ids.len() > 1),
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Message {
    id: u64,
    turn: Option<u64>,
    conversation: String,
    model: String,
    time: i64,
    seq: u64,
    chars: u64,
    kind: MessageKind,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Serialize)]
enum MessageKind {
    User,
    Assistant,
    Tool,
}

impl Message {
    fn read(value: &Value) -> Option<Self> {
        let kind = match value["kind"].as_str()? {
            "user_message" if value["inputDelivery"] != "offered" => MessageKind::User,
            "assistant_message"
                if (value["final"] == true || value["state"] == "final")
                    && value["retracted"] != true =>
            {
                MessageKind::Assistant
            }
            "tool_call" if value["call"]["nested"] != true => MessageKind::Tool,
            _ => return None,
        };
        let (id, conversation, chars) = if kind == MessageKind::Tool {
            (
                value["call"]["callId"].as_str()?,
                string(&value["call"]["conversationId"]),
                0,
            )
        } else {
            let id = value["messageId"].as_str()?;
            if id.starts_with("input:") {
                return None;
            }
            let message = &value["message"];
            let text = string(&message["text"]);
            let chars = if message["truncated"] == true {
                message["chars"]
                    .as_u64()
                    .unwrap_or(text.encode_utf16().count() as u64)
            } else {
                text.encode_utf16().count() as u64
            };
            (id, string(&value["conversationId"]), chars)
        };
        let time = [&value["authoredAt"], &value["time"]]
            .into_iter()
            .find_map(|value| {
                value
                    .as_i64()
                    .or_else(|| timestamp(value.as_str()?).map(|t| t.timestamp_millis()))
            })
            .unwrap_or_default();
        let model = value["resolvedModel"]
            .as_str()
            .or_else(|| value["model"].as_str())
            .unwrap_or_default();
        Some(Self {
            id: hash(id),
            turn: value["turnId"].as_str().map(hash),
            conversation: conversation.to_string(),
            model: model.to_string(),
            time,
            seq: value["seq"].as_u64().unwrap_or_default(),
            chars,
            kind,
        })
    }
}

fn string(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn folder_project(folder: &str) -> Option<String> {
    Path::new(folder)
        .is_absolute()
        .then(|| project(folder))
        .filter(|name| !name.is_empty() && !name.ends_with(':'))
}

fn receipt_projects(paths: &Paths) -> HashMap<u64, String> {
    let orchestra = std::env::var_os("ORCHESTRA_STATE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| paths.home.join(".claude/orchestra"));
    let archive: HashMap<String, Value> = paths
        .ledger
        .parent()
        .and_then(|root| read_snapshot(&root.join("runs/workers.json")).ok())
        .unwrap_or_default();
    let workers = crate::projects::sources::workers(&orchestra, false)
        .into_iter()
        .chain(crate::projects::sources::workers(&orchestra, true));

    let mut projects = HashMap::new();
    let mut add = |row: &Value, account: &str, folder: &str| {
        let session = string(&row["sessionId"]);
        if row["provider"] == "chat" && matches!(account, "A" | "B") && !session.is_empty() {
            if let Some(name) = folder_project(folder) {
                let entry = projects
                    .entry(hash((account, session)))
                    .or_insert_with(|| name.clone());
                if *entry != name {
                    entry.clear();
                }
            }
        }
    };
    for row in workers {
        add(&row, string(&row["chatAccount"]), string(&row["dir"]));
    }
    for row in archive.values() {
        add(row, string(&row["account"]), string(&row["folder"]));
    }
    projects
}

pub(super) fn session_project(ledger: &Ledger, session: u64) -> Option<&str> {
    ledger
        .cos_meta
        .get(&session)
        .map(|meta| meta.project.as_str())
        .filter(|name| !name.is_empty())
        .or_else(|| {
            ledger
                .cos_receipt_projects
                .get(&session)
                .map(String::as_str)
        })
        .or_else(|| ledger.cos_prompt_projects.get(&session).map(String::as_str))
}

#[derive(Deserialize)]
struct Cache {
    rows: Vec<CacheRow>,
}

#[derive(Deserialize)]
struct CacheRow {
    id: String,
    days: Vec<(NaiveDate, Vec<CacheModel>)>,
}

#[derive(Deserialize)]
struct CacheModel {
    model: String,
    tokens: f64,
}

fn import_cache(path: &Path, account: &str, ledger: &mut Ledger) -> io::Result<()> {
    let changed = changed(path, ledger)?;
    let cache: Cache = match read_snapshot(path) {
        Ok(cache) => cache,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for row in cache.rows {
        let session = hash((account, row.id.as_str()));
        if !row.days.is_empty() {
            ledger.cached_tool_sessions.insert(session);
        }
        let project = ledger
            .cos_meta
            .get(&session)
            .map(|meta| meta.project.clone())
            .unwrap_or_default();
        for (day, models) in row.days {
            let key = hash((session, day));
            // Older ledgers stored the day hash without its session. Backfill it from the live cache.
            if changed.is_none() && ledger.cos_tool_sessions.contains_key(&key) {
                continue;
            }
            let mut totals = BTreeMap::<String, u64>::new();
            for model in models {
                *totals.entry(model.model).or_default() += (model.tokens * 2.0).round() as u64;
            }
            if !totals.is_empty() {
                let entries = totals
                    .into_iter()
                    .map(|(model, estimated_halves)| {
                        let bucket = ledger.bucket(Bucket {
                            source: Source::CosTool,
                            day,
                            account: account.to_string(),
                            model,
                            project: project.clone(),
                        });
                        Entry {
                            bucket,
                            tokens: Tokens {
                                estimated_halves,
                                ..Tokens::default()
                            },
                            revision: 0,
                        }
                    })
                    .collect();
                ledger.cos_tool.insert(key, entries);
                ledger.cos_tool_sessions.insert(key, session);
            }
        }
    }
    if let Some((key, stamp)) = changed {
        ledger.snapshots.insert(key, stamp);
    }
    Ok(())
}

fn load_meta(dir: &Path, session: u64, ledger: &mut Ledger) -> io::Result<()> {
    let path = dir.join("meta.json");
    if let Some((key, stamp)) = changed(&path, ledger)? {
        ledger
            .cos_meta
            .insert(session, Meta::read(read_snapshot(&path)?));
        ledger.snapshots.insert(key, stamp);
    }
    Ok(())
}

fn load_messages(path: &Path, legacy: bool, ledger: &mut Ledger) -> io::Result<()> {
    let Some((key, stamp)) = changed(path, ledger)? else {
        return Ok(());
    };
    let value: Value = read_snapshot(path)?;
    let messages = if legacy {
        value
            .as_object()
            .into_iter()
            .flat_map(|map| map.values())
            .filter_map(Message::read)
            .collect()
    } else {
        Message::read(&value).into_iter().collect()
    };
    ledger.cos_messages.insert(key, messages);
    ledger.snapshots.insert(key, stamp);
    Ok(())
}

fn import_chat(dir: &Path, session: u64, account: &str, ledger: &mut Ledger) -> usize {
    let meta = ledger.cos_meta.get(&session).cloned().unwrap_or_default();
    let tool = meta.tool_calls || ledger.cached_tool_sessions.contains(&session);
    if tool && !meta.multiple_chats && !meta.conversation.is_empty() {
        ledger.tool_conversations.insert(hash(&meta.conversation));
        ledger.tool_sessions.remove(&session);
        return 0;
    }
    let mut files = vec![(dir.join("messages.json"), true)];
    files.extend(
        children(&dir.join("messages"))
            .into_iter()
            .map(|file| file.path())
            .filter(|file| file.extension().is_some_and(|ext| ext == "json"))
            .map(|file| (file, false)),
    );
    let mut unreadable = 0;
    let mut canonical = HashMap::new();
    for (path, legacy) in files {
        unreadable += usize::from(load_messages(&path, legacy, ledger).is_err());
        for message in ledger.cos_messages.get(&hash(&path)).into_iter().flatten() {
            canonical.insert(
                (message.kind == MessageKind::Tool, message.id),
                message.clone(),
            );
        }
    }
    let mut messages: Vec<_> = canonical.into_values().collect();
    messages.sort_by_key(|message| (message.seq, message.time, message.id));
    let contexts: HashMap<_, _> = messages
        .iter()
        .filter(|message| message.kind == MessageKind::User)
        .filter_map(|message| {
            Some((
                message.turn?,
                (message.conversation.as_str(), message.model.as_str()),
            ))
        })
        .collect();
    let known_tool_chats = messages
        .iter()
        .filter(|message| message.kind == MessageKind::Tool)
        .all(|message| !message.conversation.is_empty());
    let has_tool_calls = messages
        .iter()
        .any(|message| message.kind == MessageKind::Tool);
    if (tool || has_tool_calls) && (!has_tool_calls || !known_tool_chats) {
        ledger.tool_sessions.insert(session);
    } else if has_tool_calls {
        ledger.tool_sessions.remove(&session);
        ledger.tool_conversations.extend(
            messages
                .iter()
                .filter(|message| message.kind == MessageKind::Tool)
                .map(|message| hash(&message.conversation)),
        );
    }
    let mut previous_conversation = if meta.multiple_chats {
        ""
    } else {
        &meta.conversation
    };
    let mut previous_model = "";
    for message in &messages {
        if message.kind == MessageKind::Tool {
            continue;
        }
        let (turn_conversation, turn_model) = message
            .turn
            .and_then(|turn| contexts.get(&turn).copied())
            .unwrap_or_default();
        let conversation = [
            &*message.conversation,
            turn_conversation,
            previous_conversation,
        ]
        .into_iter()
        .find(|value| !value.is_empty())
        .unwrap_or_default();
        let model = [&*message.model, turn_model, previous_model, &*meta.model]
            .into_iter()
            .find(|value| !value.is_empty())
            .unwrap_or_default();
        if message.kind == MessageKind::User {
            previous_conversation = conversation;
            previous_model = model;
        }
        let Some(time) = DateTime::<Utc>::from_timestamp_millis(message.time)
            .filter(|time| time.timestamp() > 0)
        else {
            continue;
        };
        if message.chars == 0 {
            continue;
        }
        let conversation = if conversation.is_empty() {
            session
        } else {
            hash(conversation)
        };
        let id = hash((conversation, message.id));
        let estimated_halves = message.chars.div_ceil(4) * 2;
        let revision = message.seq as i64;
        if ledger.cos_visible.get(&id).is_some_and(|found| {
            (found.entry.revision, found.entry.tokens.estimated_halves)
                >= (revision, estimated_halves)
        }) {
            continue;
        }
        let bucket = ledger.bucket(Bucket {
            source: Source::CosVisible,
            day: day(time),
            account: account.to_string(),
            model: model.to_string(),
            project: meta.project.clone(),
        });
        ledger.cos_visible.insert(
            id,
            VisibleMessage {
                session,
                conversation,
                entry: Entry {
                    bucket,
                    tokens: Tokens {
                        estimated_halves,
                        ..Tokens::default()
                    },
                    revision,
                },
            },
        );
    }
    unreadable
}

pub(super) fn read(paths: &Paths, ledger: &mut Ledger) -> usize {
    ledger.cos_receipt_projects.extend(receipt_projects(paths));
    if let Some(root) = paths.ledger.parent() {
        if let Ok(hints) = crate::projects::cos_project_hints(&root.join("projects/index.sqlite")) {
            ledger.cos_prompt_projects = hints
                .into_iter()
                .filter_map(|(key, folder)| {
                    let (account, session) = key.strip_prefix("cos:")?.split_once(':')?;
                    Some((hash((account, session)), folder_project(&folder)?))
                })
                .collect();
        }
    }
    let mut unreadable = 0;
    for (profile, account) in [("chat-on-steroids", "A"), ("chat-on-steroids-b", "B")] {
        let root = paths.roaming.join(profile);
        let mut sessions: Vec<(PathBuf, u64)> = children(&root.join("sessions"))
            .into_iter()
            .filter(|dir| dir.file_type().is_ok_and(|ty| ty.is_dir()))
            .map(|dir| {
                (
                    dir.path(),
                    hash((account, &*dir.file_name().to_string_lossy())),
                )
            })
            .collect();
        sessions.sort();
        for (dir, session) in &sessions {
            unreadable += usize::from(load_meta(dir, *session, ledger).is_err());
        }
        unreadable += usize::from(
            import_cache(&root.join("state/usage-cache.json"), account, ledger).is_err(),
        );
        for (dir, session) in sessions {
            unreadable += import_chat(&dir, session, account, ledger);
        }
    }
    unreadable
}

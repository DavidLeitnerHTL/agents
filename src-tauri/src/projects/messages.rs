use super::sources::{parse, safe_session_id, string, time, Job, Kind};
use super::{Provider, Session};
use serde::Deserialize;
use serde_json::Value;
use std::path::Path;

pub(super) struct Message {
    pub(super) key: String,
    pub(super) role: &'static str,
    pub(super) body: String,
    pub(super) at: i64,
}

fn text(content: &Value, types: &[&str]) -> String {
    if let Some(text) = content.as_str() {
        return text.trim().into();
    }
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|part| types.contains(&string(part, "type")))
        .filter_map(|part| part["text"].as_str())
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn user_text(body: &str) -> bool {
    ![
        "# AGENTS.md instructions",
        "<environment_context>",
        "<permissions instructions>",
        "<system-reminder>",
        "<local-command-",
        "<command-name>",
        "<task-notification>",
        "<user_shell_command>",
        "<turn_aborted>",
        "[Request interrupted by user",
    ]
    .iter()
    .any(|prefix| body.starts_with(prefix))
}

fn role(role: &str) -> Option<&'static str> {
    match role {
        "assistant" => Some("assistant"),
        "user" => Some("user"),
        _ => None,
    }
}

fn message(key: &str, fallback: u64, role: &'static str, body: String, at: i64) -> Option<Message> {
    if body.is_empty() || (role == "user" && !user_text(&body)) {
        return None;
    }
    let key = if key.is_empty() {
        format!("@{fallback}")
    } else {
        key.into()
    };
    Some(Message {
        key,
        role,
        body,
        at,
    })
}

#[derive(Deserialize)]
struct RecordType<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
}

pub(super) fn journal(
    job: &Job,
    bytes: &[u8],
    offset: u64,
    session: &mut Option<Session>,
) -> Option<Message> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let kind = serde_json::from_slice::<RecordType>(bytes).ok()?.kind;
    let record = match &job.kind {
        Kind::Claude { .. } => matches!(
            kind,
            "user" | "assistant" | "custom-title" | "ai-title" | "summary"
        ),
        Kind::Codex { .. } => matches!(kind, "session_meta" | "turn_context" | "response_item"),
        _ => false,
    };
    if !record {
        return None;
    }
    // Drop tool-only response items before deserializing their potentially large payloads.
    if matches!(kind, "response_item") && memchr::memmem::find(bytes, b"\"message\"").is_none() {
        return None;
    }
    let row = parse(bytes)?;
    let at = time(&row["timestamp"]);
    match &job.kind {
        Kind::Claude { parent } => {
            let id = string(&row, "sessionId");
            let id = parent.as_deref().unwrap_or(id);
            if !safe_session_id(id) {
                return None;
            }
            let session =
                session.get_or_insert_with(|| Session::new(Provider::Claude, "", id, &job.path));
            if session.id != id {
                return None;
            }
            let cwd = string(&row, "cwd");
            if session.folder.is_empty() && Path::new(cwd).is_absolute() {
                session.folder = cwd.into();
            }
            session.at = session.at.max(at);
            let title = match kind {
                "custom-title" => string(&row, "customTitle"),
                "ai-title" => string(&row, "aiTitle"),
                "summary" => string(&row, "summary"),
                _ => "",
            };
            if !title.trim().is_empty()
                && (kind == "custom-title"
                    || (!session.named && (kind != "summary" || !session.title_is_metadata)))
            {
                session.title = title.into();
                session.named = kind == "custom-title";
                session.title_is_metadata = kind != "summary";
            }
            let role = role(kind)?;
            let body = text(&row["message"]["content"], &["text"]);
            let msg = message(
                row["uuid"]
                    .as_str()
                    .unwrap_or(string(&row["message"], "id")),
                offset,
                role,
                body,
                at,
            )?;
            if session.title.is_empty() && role == "user" {
                session.set_title(&msg.body);
            }
            Some(msg)
        }
        Kind::Codex {
            account,
            home,
            archived,
            ..
        } => {
            let payload = &row["payload"];
            if kind == "session_meta" && session.is_none() {
                let id = string(payload, "id");
                if safe_session_id(id) {
                    let mut found = Session::new(Provider::Codex, account, id, &job.path);
                    found.home = home.clone();
                    let cwd = string(payload, "cwd");
                    if Path::new(cwd).is_absolute() {
                        found.folder = cwd.into();
                    }
                    found.at = at.max(time(&payload["timestamp"]));
                    found.can_continue = !archived
                        && payload.pointer("/source/subagent").is_none()
                        && payload["parent_thread_id"].is_null();
                    *session = Some(found);
                }
                return None;
            }
            let session = session.as_mut()?;
            if kind == "turn_context" {
                let cwd = string(payload, "cwd");
                if Path::new(cwd).is_absolute() {
                    session.folder = cwd.into();
                }
                return None;
            }
            if kind != "response_item" || payload["type"] != "message" {
                return None;
            }
            let role = role(string(payload, "role"))?;
            let body = text(&payload["content"], &["input_text", "output_text"]);
            let msg = message(string(payload, "id"), offset, role, body, at)?;
            session.at = session.at.max(at);
            if session.title.is_empty() && role == "user" {
                session.set_title(&msg.body);
            }
            Some(msg)
        }
        _ => None,
    }
}

pub(super) fn cos_key(row: &Value) -> Option<String> {
    let kind = string(row, "kind");
    let key = string(row, "messageId");
    (matches!(kind, "user_message" | "assistant_message")
        && !key.is_empty()
        && !key.starts_with("input:"))
    .then(|| format!("{kind}\0{key}"))
}

pub(super) fn cos(row: &Value) -> Option<Message> {
    let role = match string(row, "kind") {
        "user_message" if row["inputDelivery"] != "offered" => "user",
        "assistant_message"
            if (row["final"] == true || row["state"] == "final") && row["retracted"] != true =>
        {
            "assistant"
        }
        _ => return None,
    };
    message(
        &cos_key(row)?,
        0,
        role,
        string(&row["message"], "text").trim().into(),
        time(&row["authoredAt"]).max(time(&row["time"])),
    )
}

pub(super) fn orchestra_folder(message: &Message) -> Option<&str> {
    if message.role != "user" {
        return None;
    }
    // Orchestra includes this line in its opening prompt even when CoS has no local project binding.
    message.body.lines().find_map(|line| {
        let folder = line.strip_prefix("Arbeitsordner: ")?.strip_suffix(
            ". Nutze für Shell-Befehle immer dieses workdir und für Dateien absolute Pfade.",
        )?;
        Path::new(folder).is_absolute().then_some(folder)
    })
}

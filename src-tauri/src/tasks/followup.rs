use super::{orchestra, read_json, tail};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ChatWorker {
    id: String,
    title: String,
    project: String,
    account: Option<String>,
}

fn safe_component(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 120
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

impl ChatWorker {
    pub(super) fn from_record(row: &Value) -> Option<Self> {
        let id = row["id"].as_str()?;
        if row["provider"] != "chat" || !id.starts_with("chat-") || !safe_component(id) {
            return None;
        }
        Some(Self {
            id: id.into(),
            title: row["title"].as_str().unwrap_or("CoS worker").into(),
            project: row["project"].as_str().unwrap_or_default().into(),
            account: row["chatAccount"].as_str().map(str::to_string),
        })
    }
}

pub(super) struct FollowUp {
    worker: ChatWorker,
    text: String,
    at: i64,
    status: &'static str,
    worker_record: Value,
    cursor: Journal,
    queue: PathBuf,
    previous: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Delivery {
    worker_id: String,
    title: String,
    preview: String,
    status: &'static str,
}

pub(super) fn enqueue(
    root: &Path,
    state: &Path,
    messages: &mut Vec<FollowUp>,
    id: &str,
    text: &str,
) -> Result<(), String> {
    let text = text.trim().replace("\r\n", "\n");
    if text.is_empty() || text.encode_utf16().count() > 8000 {
        return Err("Enter a follow-up up to 8,000 characters.".into());
    }
    if !safe_component(id) || !id.starts_with("chat-") {
        return Err("Choose a running CoS worker.".into());
    }
    let row: Value = read_json(&state.join("workers").join(format!("{id}.json")))
        .filter(orchestra::live)
        .ok_or("That CoS worker has already stopped.")?;
    let worker = ChatWorker::from_record(&row)
        .filter(|worker| worker.id == id)
        .ok_or("Choose a running CoS worker.")?;
    let queue = row["queue"]
        .as_str()
        .map(PathBuf::from)
        .unwrap_or_else(|| state.join("chat-queue").join(format!("{id}.jsonl")));
    let before = read_queue(&queue)
        .map_err(|error| format!("Could not read the worker's queue: {error}"))?;
    if before.iter().any(|entry| entry.text == text)
        || messages.iter().any(|message| {
            message.worker.id == id
                && message.text == text
                && matches!(message.status, "queued" | "checking")
        })
    {
        return Err("That correction is already queued for this worker.".into());
    }
    fs::create_dir_all(root).map_err(|error| error.to_string())?;
    let mut file = tempfile::NamedTempFile::new_in(root).map_err(|error| error.to_string())?;
    file.write_all(text.as_bytes())
        .map_err(|error| error.to_string())?;
    let at = Utc::now().timestamp_millis();
    let output = orchestra::node()
        .arg(orchestra::scripts()?.join("chat-queue.mjs"))
        .args(["add", "--worker", id, "--file"])
        .arg(file.path())
        .output()
        .map_err(|error| format!("Could not open Orchestra's follow-up queue: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "Could not queue follow-up. {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let after = read_queue(&queue).ok();
    let indexed = after.as_ref().and_then(|rows| {
        let i = rows
            .iter()
            .position(|row| row.text == text && row.at.timestamp_millis() >= at)?;
        Some(&rows[..i])
    });
    let previous = indexed
        .unwrap_or(&before)
        .iter()
        .map(|row| row.text.clone())
        .collect();
    messages.push(FollowUp {
        worker,
        text,
        at,
        status: "queued",
        worker_record: row,
        cursor: Journal::default(),
        queue,
        previous,
    });
    Ok(())
}

pub(super) fn update(
    messages: &mut Vec<FollowUp>,
    state: &Path,
    worker_records: &[Value],
) -> Vec<Delivery> {
    for message in messages
        .iter_mut()
        .filter(|message| matches!(message.status, "queued" | "checking"))
    {
        let active = worker_records
            .iter()
            .find(|row| row["id"] == message.worker.id);
        if let Some(row) = active {
            message.worker_record = row.clone();
        } else if let Some(row) = read_json(
            &state
                .join("workers/done")
                .join(format!("{}.json", message.worker.id)),
        ) {
            message.worker_record = row;
        }
        if let Some(file) = journal_path(&message.worker_record) {
            if message
                .cursor
                .confirmation(&file, &message.previous, &message.text, message.at)
            {
                message.status = "delivered";
                continue;
            }
        }
        let in_queue = read_queue(&message.queue).ok().map(|queue| {
            queue
                .iter()
                .any(|row| row.text == message.text && row.at.timestamp_millis() >= message.at)
        });
        message.status = match (
            in_queue,
            active.is_some() || orchestra::live(&message.worker_record),
        ) {
            (Some(true), true) => "queued",
            (_, true) => "checking",
            (Some(true), false) => "ended",
            (_, false) => "unknown",
        };
    }
    let mut retained = 0;
    messages.reverse();
    messages.retain(|message| {
        retained += 1;
        retained <= 12 || matches!(message.status, "queued" | "checking")
    });
    let deliveries = messages
        .iter()
        .map(|message| Delivery {
            worker_id: message.worker.id.clone(),
            title: message.worker.title.clone(),
            preview: message.text.chars().take(100).collect(),
            status: message.status,
        })
        .collect();
    messages.reverse();
    deliveries
}

#[derive(Deserialize)]
struct QueueEntry {
    at: chrono::DateTime<Utc>,
    text: String,
}

fn read_queue(queue: &Path) -> std::io::Result<Vec<QueueEntry>> {
    let data = match fs::read(queue) {
        Ok(data) => data,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    data.split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).map_err(std::io::Error::from))
        .collect()
}

fn journal_path(row: &Value) -> Option<PathBuf> {
    let session = row["sessionId"].as_str().filter(|id| safe_component(id))?;
    if let Some(profile) = std::env::var_os("ORCHESTRA_COS_DIR") {
        return Some(
            PathBuf::from(profile)
                .join("sessions")
                .join(session)
                .join("events.jsonl"),
        );
    }
    let roaming = PathBuf::from(std::env::var_os("APPDATA")?);
    let profiles = match row["chatAccount"].as_str() {
        Some("B") => ["chat-on-steroids-b", "chat-on-steroids"],
        _ => ["chat-on-steroids", "chat-on-steroids-b"],
    };
    profiles
        .into_iter()
        .map(|profile| {
            roaming
                .join(profile)
                .join("sessions")
                .join(session)
                .join("events.jsonl")
        })
        .find(|path| path.is_file())
}

#[derive(Default)]
struct Journal {
    path: PathBuf,
    stamp: Option<(u64, SystemTime)>,
    position: u64,
}

impl Journal {
    fn confirmation(
        &mut self,
        path: &Path,
        previous: &[String],
        correction: &str,
        at: i64,
    ) -> bool {
        self.read(path, previous, correction, at)
            .unwrap_or_default()
    }

    fn read(
        &mut self,
        path: &Path,
        previous: &[String],
        correction: &str,
        at: i64,
    ) -> std::io::Result<bool> {
        const LIMIT: u64 = 512 * 1024;
        let mut file = File::open(path)?;
        let meta = file.metadata()?;
        let stamp = (meta.len(), meta.modified()?);
        let same_journal = self.path == path;
        if same_journal && self.stamp == Some(stamp) {
            return Ok(false);
        }
        let (bytes, start) = if same_journal
            && self.stamp.is_some_and(|(len, _)| stamp.0 > len)
            && stamp.0 - self.position <= LIMIT
        {
            file.seek(SeekFrom::Start(self.position))?;
            let mut bytes = Vec::new();
            file.take(stamp.0 - self.position).read_to_end(&mut bytes)?;
            (bytes, self.position)
        } else {
            // shortcut: the last 512 KiB covers new confirmations after a journal rewrite.
            let bytes = tail(path, LIMIT)?;
            let start = stamp.0.saturating_sub(bytes.len() as u64);
            (bytes, start)
        };
        let Some(end) = bytes.iter().rposition(|b| *b == b'\n') else {
            return Ok(false);
        };
        self.path = path.into();
        self.stamp = Some(stamp);
        self.position = start + end as u64 + 1;
        Ok(bytes[..end]
            .split(|b| *b == b'\n')
            .filter(|line| memchr::memmem::find(line, b"user_message").is_some())
            .filter_map(|line| serde_json::from_slice(line).ok())
            .any(|event| confirmed(&event, previous, correction, at)))
    }
}

pub(super) fn confirmed(event: &Value, previous: &[String], correction: &str, at: i64) -> bool {
    if event["kind"] != "user_message"
        || event["inputDelivery"] != "confirmed"
        || event["inputId"].as_str().is_none()
        || event["time"].as_i64().is_none_or(|time| time < at)
    {
        return false;
    }
    let Some(text) = event["authoredText"]
        .as_str()
        .or_else(|| event.pointer("/message/text")?.as_str())
    else {
        return false;
    };
    let Some(batch) =
        text.strip_prefix("NACHRICHTEN VOM NUTZER (gehen dem bisherigen Auftrag vor):\n")
    else {
        return false;
    };
    // Earlier corrections may have been acknowledged in a separate turn. Match the remaining
    // batch prefix using their full text so multiline corrections can contain numbered lines.
    (0..=previous.len()).any(|start| {
        let items = &previous[start..];
        let prefix = items
            .iter()
            .map(String::as_str)
            .chain(std::iter::once(correction))
            .enumerate()
            .try_fold(batch, |rest, (index, item)| {
                let rest = if index > 0 {
                    rest.strip_prefix('\n')?
                } else {
                    rest
                };
                rest.strip_prefix(&format!("{}) ", index + 1))?
                    .strip_prefix(item)
            });
        prefix.is_some_and(|rest| {
            rest.is_empty()
                || rest.starts_with("\n\n")
                || rest.starts_with(&format!("\n{}) ", items.len() + 2))
        })
    })
}

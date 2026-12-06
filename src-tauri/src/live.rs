use crate::activity::{
    cos::Profile,
    orchestra::{orchestra_dir, profiles},
};
use crate::projects::{folder_key, sources, TitleInfo, Titles};
use crate::runs::Receipt;
use chrono::{DateTime, Duration, Local, Utc};
use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration as Interval, Instant};

#[derive(Clone, Default, PartialEq, Serialize)]
pub(crate) struct Feed {
    pub(crate) snapshot: Option<Value>,
    pub(crate) orchestra: Orchestra,
}

#[derive(Default)]
pub(crate) struct Store(pub(crate) Mutex<Feed>);

#[derive(Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Orchestra {
    active: Vec<Value>,
    completed: Vec<Value>,
    accounts: BTreeMap<String, Account>,
    claude_titles: BTreeMap<String, TitleInfo>,
}

#[derive(PartialEq, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Account {
    kind: &'static str,
    account: String,
    five_hour: Option<f64>,
    limited_until: Option<DateTime<Utc>>,
}

#[derive(Default)]
pub(crate) struct Reader {
    transcripts: HashMap<String, Transcript>,
}

enum Transcript {
    Found(PathBuf),
    RetryAt(Instant),
}

fn route(provider: &str, account: Option<&str>, primary: &str) -> Option<(&'static str, String)> {
    let account = account.filter(|name| !name.is_empty());
    match provider {
        "codex" => Some(("codex", account.unwrap_or(primary).into())),
        "chat" => Some(("cos", account.unwrap_or("A").into())),
        _ => None,
    }
}

fn review(title: &str) -> bool {
    title.to_lowercase().starts_with("wächter:")
}

fn display(value: &str) -> Cow<'_, str> {
    static EMAIL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"[\p{L}\p{N}.!#$%&'*+/=?^_{}|~-]+@[\p{L}\p{N}](?:[\p{L}\p{N}-]*[\p{L}\p{N}])?(?:\.[\p{L}\p{N}](?:[\p{L}\p{N}-]*[\p{L}\p{N}])?)+")
            .expect("valid email pattern")
    });
    EMAIL.replace_all(value, "[email hidden]")
}

fn redact_title(mut title: TitleInfo) -> TitleInfo {
    for value in [&mut title.worker_title, &mut title.session_title, &mut title.prompt]
        .into_iter()
        .flatten()
    {
        if let Cow::Owned(redacted) = display(value) {
            *value = redacted;
        }
    }
    title
}

fn future(value: &Value, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp_millis(sources::time(value)).filter(|at| *at > now)
}

fn codex_account(name: &str, usage: &Value, exhausted: &Value, now: DateTime<Utc>) -> Account {
    let active_resets = ["fiveHour", "week"].into_iter().filter_map(|window| {
        (usage[window]["used"].as_f64()? >= 100.0)
            .then(|| future(&usage[window]["resetsAt"], now))
            .flatten()
    });
    Account {
        kind: "codex",
        account: name.into(),
        five_hour: usage["fiveHour"]["used"].as_f64().filter(|_| {
            let reset = &usage["fiveHour"]["resetsAt"];
            reset.is_null() || future(reset, now).is_some()
        }),
        limited_until: active_resets
            .chain(future(&usage["blocked"], now))
            .chain(future(exhausted, now))
            .max(),
    }
}

fn cos_account(root: &Path, name: &str, profile: &Path, now: DateTime<Utc>) -> Account {
    // Orchestra's status marker uses no suffix for A and hex-encodes the lowercase name otherwise.
    let file = if name == "A" {
        "chat-exhausted.json"
    } else {
        "chat-exhausted-62.json"
    };
    let marker = sources::json(&root.join(file)).unwrap_or_default();
    let matches = marker["profile"]
        .as_str()
        .is_none_or(|dir| folder_key(dir) == folder_key(&profile.to_string_lossy()));
    Account {
        kind: "cos",
        account: name.into(),
        five_hour: None,
        limited_until: matches.then(|| future(&marker["until"], now)).flatten(),
    }
}

fn accounts(
    root: &Path,
    homes: &[(String, PathBuf)],
    profiles: &[Profile],
    now: DateTime<Utc>,
) -> BTreeMap<String, Account> {
    let budget = sources::json(&root.join("budget.json")).unwrap_or_default();
    let exhausted = sources::json(&root.join("codex-exhausted.json")).unwrap_or_default();
    let codex = homes.iter().map(|(name, _)| {
        let name = if name.is_empty() { "Default" } else { name };
        let usage = budget["codexAccounts"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|row| row["name"] == name)
            .unwrap_or(&Value::Null);
        (
            format!("codex{name}"),
            codex_account(name, usage, &exhausted[name], now),
        )
    });
    codex
        .chain(profiles.iter().map(|profile| {
            (
                format!("cos{}", profile.name),
                cos_account(root, profile.name, &profile.dir, now),
            )
        }))
        .collect()
}

fn completion(
    row: &Receipt,
    primary: &str,
    now: DateTime<Utc>,
    titles: Option<&Titles>,
) -> Option<Value> {
    let seconds = row.duration_sec?;
    if review(&row.title) || (row.provider == "chat" && row.exit == 3 && seconds < 2.0) {
        return None;
    }
    let (kind, account) = route(&row.provider, row.account.as_deref(), primary)?;
    let outcome = match row.exit {
        0 => "ok",
        ..0 | 0xC0000000.. => "crashed",
        _ => "failed",
    };
    let start = row.ended_at.checked_sub_signed(Duration::try_milliseconds(
        (seconds * 1000.0).round() as i64,
    )?)?;
    if start > now || start >= row.ended_at {
        return None;
    }
    let mut title_info = titles
        .and_then(|titles| row.cos_title(titles))
        .unwrap_or_default();
    title_info.worker_title = Some(row.title.clone());
    title_info.prompt.get_or_insert_with(|| row.title.clone());
    Some(serde_json::json!({
        "id": row.id.strip_prefix("done:").unwrap_or(&row.id),
        "logId": row.log_id,
        "title": display(&row.title), "titleInfo": redact_title(title_info),
        "project": display(&row.project), "kind": kind, "account": display(&account),
        "startedAt": start, "endedAt": row.ended_at, "outcome": outcome
    }))
}

impl Reader {
    pub(crate) fn read(&mut self, receipts: &[Receipt], snapshot: Option<&Value>) -> Orchestra {
        if std::env::var_os("AGENTS_SNAPSHOT").is_some() {
            return Orchestra::default();
        }
        let root = orchestra_dir();
        let home = sources::home();
        let homes = sources::codex_homes(&home, &root);
        let default_path = home.join(".codex");
        let key = |path: &Path| folder_key(&path.to_string_lossy());
        let primary = homes
            .iter()
            .find(|(_, path)| key(path) == key(&default_path))
            .map(|(name, _)| name.as_str())
            .filter(|name| !name.is_empty())
            .unwrap_or("Default");
        let profiles = profiles(&root);
        let titles = Titles::open();
        let claude_titles = snapshot
            .and_then(|row| row["claude"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|row| {
                let id = row["id"].as_str()?;
                let title = titles.as_ref()?.session(&format!("claude::{id}"))?;
                Some((id.into(), redact_title(title)))
            })
            .collect();
        let mut active = BTreeMap::new();
        for row in sources::workers(&root, true) {
            let Some(id) = row["id"].as_str().filter(|id| !id.is_empty()) else {
                continue;
            };
            let provider = sources::string(&row, "provider");
            let title = sources::string(&row, "title");
            if review(title) {
                continue;
            }
            let field = if provider == "chat" {
                "chatAccount"
            } else {
                "account"
            };
            let Some((kind, account)) = route(provider, row[field].as_str(), primary) else {
                continue;
            };
            let Some(started) = DateTime::from_timestamp_millis(sources::time(&row["startedAt"]))
                .filter(|at| at.timestamp_millis() > 0)
            else {
                continue;
            };
            let activity = if kind == "cos" {
                row["sessionId"]
                    .as_str()
                    .filter(|id| sources::safe_session_id(id))
                    .and_then(|id| {
                        profiles
                            .iter()
                            .find(|profile| profile.name == account)
                            .and_then(|profile| {
                                modified(
                                    &profile.dir.join("sessions").join(id).join("events.jsonl"),
                                )
                            })
                    })
            } else {
                let path = homes
                    .iter()
                    .find(|(name, _)| name == &account)
                    .map_or(default_path.as_path(), |(_, path)| path);
                self.codex_activity(id, path, &row, started)
            };
            let mut title_info = titles
                .as_ref()
                .and_then(|titles| {
                    if kind == "cos" {
                        let session = row["sessionId"].as_str()?;
                        titles.session(&format!("cos:{account}:{session}"))
                    } else if let Some(Transcript::Found(path)) = self.transcripts.get(id) {
                        titles.codex_path(path)
                    } else {
                        None
                    }
                })
                .unwrap_or_default();
            if !title.trim().is_empty() {
                title_info.worker_title = Some(title.into());
                if title_info.prompt.is_none() {
                    title_info.prompt = Some(title.into());
                }
            }
            active.insert(id.to_string(), serde_json::json!({
                "id": id, "kind": kind, "account": display(&account), "title": display(title),
                "titleInfo": redact_title(title_info),
                "project": row["project"].as_str().map(display), "model": row["model"].as_str().map(display),
                "effort": row["effort"].as_str().map(display), "startedAt": started,
                "lastToolAt": activity.filter(|at| *at >= started),
                "round": row["rounds"].as_u64().filter(|round| *round > 0),
            }));
        }
        self.transcripts.retain(|id, _| active.contains_key(id));
        let now = Utc::now();
        // Every Today or one-hour selection fits in this window, including just after midnight.
        let cutoff = now - Duration::hours(26);
        Orchestra {
            active: active.into_values().collect(),
            completed: receipts
                .iter()
                .take_while(|row| row.ended_at >= cutoff)
                .filter_map(|row| completion(row, primary, now, titles.as_ref()))
                .collect(),
            accounts: accounts(&root, &homes, &profiles, now),
            claude_titles,
        }
    }

    fn codex_activity(
        &mut self,
        id: &str,
        home: &Path,
        row: &Value,
        started: DateTime<Utc>,
    ) -> Option<DateTime<Utc>> {
        let now = Instant::now();
        match self.transcripts.get(id) {
            Some(Transcript::RetryAt(at)) if *at > now => return None,
            Some(Transcript::Found(path)) => {
                if let Some(at) = modified(path) {
                    return Some(at);
                }
            }
            _ => {}
        }
        if let Some(path) = match_transcript(home, sources::string(row, "dir"), started) {
            let at = modified(&path);
            self.transcripts.insert(id.into(), Transcript::Found(path));
            return at;
        }
        self.transcripts
            .insert(id.into(), Transcript::RetryAt(now + Interval::from_secs(30)));
        None
    }
}

fn modified(path: &Path) -> Option<DateTime<Utc>> {
    fs::metadata(path).ok()?.modified().ok().map(DateTime::from)
}

pub(crate) fn match_transcript(home: &Path, cwd: &str, started: DateTime<Utc>) -> Option<PathBuf> {
    if cwd.is_empty() {
        return None;
    }
    let early = started.checked_sub_signed(Duration::seconds(5))?;
    let late = started.checked_add_signed(Duration::minutes(2))?;
    let local_day = |at: DateTime<Utc>| {
        at.naive_utc()
            .checked_add_offset(*at.with_timezone(&Local).offset())
            .map(|local| local.date())
    };
    let days = [
        early.date_naive(),
        late.date_naive(),
        local_day(early)?,
        local_day(late)?,
    ];
    let days: std::collections::BTreeSet<_> = days.into_iter().collect();
    let cwd = folder_key(cwd);
    let mut candidates: Vec<_> = days
        .into_iter()
        .flat_map(|day| {
            fs::read_dir(
                home.join("sessions")
                    .join(day.format("%Y/%m/%d").to_string()),
            )
            .into_iter()
            .flatten()
            .flatten()
        })
        .filter_map(|entry| {
            let path = entry.path();
            if !entry.file_type().ok()?.is_file()
                || !path.file_name()?.to_str()?.starts_with("rollout-")
                || path.extension()? != "jsonl"
                || modified(&path)? < early
            {
                return None;
            }
            let mut header = Vec::new();
            BufReader::new(File::open(&path).ok()?.take(64 * 1024))
                .read_until(b'\n', &mut header)
                .ok()?;
            let meta = sources::parse(&header)?;
            let payload = &meta["payload"];
            let time: DateTime<Utc> = payload["timestamp"]
                .as_str()
                .or_else(|| meta["timestamp"].as_str())?
                .parse()
                .ok()?;
            let origin = payload["originator"].as_str();
            (meta["type"] == "session_meta"
                && origin.is_none_or(|origin| origin == "codex_exec")
                && payload.pointer("/source/subagent").is_none()
                && payload["parent_thread_id"].is_null()
                && (early..=late).contains(&time)
                && folder_key(sources::string(payload, "cwd")) == cwd)
                .then(|| ((time - started).num_milliseconds().abs(), path))
        })
        .collect();
    candidates.sort_by_key(|(distance, _)| *distance);
    let (distance, path) = candidates.first()?;
    candidates
        .get(1)
        .is_none_or(|(next, _)| next - distance >= 1000)
        .then(|| path.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn codex_worker_matching_rejects_subagents_and_nearby_ambiguous_rollouts() {
        let temp = tempfile::tempdir().unwrap();
        let started: DateTime<Utc> = "2026-01-03T11:00:00Z".parse().unwrap();
        let dir = temp
            .path()
            .join(started.format("sessions/%Y/%m/%d").to_string());
        fs::create_dir_all(&dir).unwrap();
        let project = temp.path().join("Sample project");
        let write = |suffix: &str, time: DateTime<Utc>, source: Value| {
            let path = dir.join(format!("rollout-{suffix}.jsonl"));
            let row = json!({"type":"session_meta","payload":{
                "timestamp":time,"cwd":project,"originator":"codex_exec","source":source
            }});
            fs::write(&path, format!("{row}\n")).unwrap();
            path
        };
        write("child", started, json!({"subagent":{"thread_spawn":{}}}));
        let parent = write("parent", started + Duration::seconds(1), json!("exec"));
        let cwd = project.to_str().unwrap();
        assert_eq!(match_transcript(temp.path(), cwd, started), Some(parent));
        write(
            "parallel",
            started + Duration::milliseconds(1300),
            json!("exec"),
        );
        assert_eq!(match_transcript(temp.path(), cwd, started), None);
    }

    #[test]
    fn completion_does_not_restore_email_addresses_through_title_context() {
        let end = Utc::now();
        let row: Receipt = serde_json::from_value(serde_json::json!({
            "id": "run", "title": "Check test@example.invalid", "project": "Workshop",
            "provider": "codex", "endedAt": end, "exit": 0, "durationSec": 5.0,
            "switchedFrom": []
        })).unwrap();
        let result = completion(&row, "A", end, None).unwrap();
        assert_eq!(result["title"], "Check [email hidden]");
        assert!(!result.to_string().contains("test@example.invalid"));
    }

    #[test]
    fn transcript_matching_accepts_out_of_range_search_windows_without_panicking() {
        assert_eq!(match_transcript(Path::new("unused"), "Workshop", DateTime::<Utc>::MAX_UTC), None);
        assert_eq!(match_transcript(Path::new("unused"), "Workshop", DateTime::<Utc>::MIN_UTC), None);
    }

    #[test]
    fn orchestra_labels_hide_email_addresses_like_the_snapshot() {
        assert_eq!(
            display("Review demo+test@example.invalid"),
            "Review [email hidden]"
        );
    }

    #[test]
    fn an_expired_cached_window_does_not_report_current_usage() {
        let now = "2026-01-03T11:00:00Z".parse().unwrap();
        let row = json!({"fiveHour": {"used": 100, "resetsAt": "2026-01-03T10:00:00Z"}});
        let account = codex_account("C", &row, &Value::Null, now);
        assert_eq!(account.five_hour, None);
        assert_eq!(account.limited_until, None);
    }

    #[test]
    fn account_limits_use_the_later_active_reset_and_keep_free_usage() {
        let now = "2026-01-03T11:00:00Z".parse().unwrap();
        let row = json!({
            "fiveHour": {"used": 0, "resetsAt": "2026-01-03T12:00:00Z"},
            "week": {"used": 100, "resetsAt": "2026-01-04T15:00:00Z"},
            "blocked": "2026-01-03T13:00:00Z"
        });
        let account = codex_account("C", &row, &Value::Null, now);
        assert_eq!(account.five_hour, Some(0.0));
        assert_eq!(
            account.limited_until.unwrap().to_rfc3339(),
            "2026-01-04T15:00:00+00:00"
        );
    }

    #[test]
    fn cos_limit_uses_the_matching_profile_and_ignores_expired_markers() {
        let file = crate::snapshot::tests::temp_file("chat-exhausted-62.json");
        let root = file.parent().unwrap();
        let profile = root.join("profile");
        let now = DateTime::parse_from_rfc3339("2026-01-03T11:00:00Z")
            .unwrap()
            .to_utc();
        let save = |dir: &Path, until| {
            fs::write(&file, json!({ "profile": dir, "until": until }).to_string()).unwrap()
        };
        save(&root.join("other-profile"), "2026-01-03T12:00:00Z");
        assert_eq!(cos_account(root, "B", &profile, now).limited_until, None);
        save(&profile, "2026-01-03T10:00:00Z");
        assert_eq!(cos_account(root, "B", &profile, now).limited_until, None);
        save(&profile, "2026-01-03T12:00:00Z");
        assert_eq!(
            cos_account(root, "B", &profile, now).limited_until,
            Some(now + Duration::hours(1))
        );
    }
}

use super::{array, date, day, label, orchestra, text, Need, Target, Time, Value, Worker};
use crate::projects::{TitleInfo, Titles};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufReader};
use std::path::Path;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Kind {
    Waiting,
    Finished,
    Failed,
    Reset,
    Fallback,
    Finding,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub(super) struct Receipt {
    worker: String,
    started: Time,
    exit: Option<i64>,
    findings: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    need_id: Option<String>,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub(crate) struct Event {
    pub(super) at: Time,
    pub(super) kind: Kind,
    pub(super) source: String,
    pub(super) title: String,
    #[serde(default, rename = "titleInfo", skip_serializing_if = "Option::is_none")]
    title_info: Option<TitleInfo>,
    pub(super) project: String,
    id: String,
    receipt: Option<Receipt>,
}

#[derive(Clone, Deserialize, Serialize)]
struct ClaudeState {
    state: String,
    since: Time,
    title: String,
    project: String,
}

pub(super) type Reset = (String, String, Time);

#[derive(Clone, Default, Deserialize, Serialize)]
pub(super) struct History {
    days: BTreeMap<NaiveDate, Vec<Event>>,
    claude: BTreeMap<String, ClaudeState>,
    pending: Vec<Reset>,
    #[serde(default)]
    finding_since: BTreeMap<String, Time>,
    #[serde(skip)]
    pub(super) revision: u64,
    #[serde(skip)]
    dirty: bool,
}

impl History {
    pub(super) fn load(path: &Path) -> io::Result<Self> {
        match File::open(path) {
            Ok(file) => Ok(serde_json::from_reader(BufReader::new(file))?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    pub(super) fn save(&mut self, path: &Path) -> io::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::other("Missing history directory"))?;
        fs::create_dir_all(parent)?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer(file.as_file_mut(), self)?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        self.dirty = false;
        Ok(())
    }

    pub(super) fn days(&self) -> impl Iterator<Item = NaiveDate> + '_ {
        self.days.keys().rev().copied()
    }

    pub(super) fn events(&self, day: NaiveDate) -> &[Event] {
        self.days.get(&day).map(Vec::as_slice).unwrap_or_default()
    }

    fn add(&mut self, mut event: Event) {
        let date = day(event.at);
        let older = date.pred_opt().unwrap_or(date);
        let newer = date.succ_opt().unwrap_or(date);
        // The done file and log append can straddle midnight. Prefer the log's exit and timestamp.
        let mut emptied = None;
        for (day, events) in self.days.range_mut(older..=newer) {
            if let Some(index) = events.iter().position(|old| event.same_event(old)) {
                if event == events[index]
                    || event.receipt.as_ref().and_then(|r| r.exit).is_none()
                    || events[index]
                        .receipt
                        .as_ref()
                        .and_then(|r| r.exit)
                        .is_some()
                {
                    return;
                }
                // A final log receipt replaces provisional snapshot metadata, not the alert identity.
                if let Some(receipt) = &mut event.receipt {
                    receipt.need_id = Some(events[index].need_id());
                }
                events.remove(index);
                emptied = events.is_empty().then_some(*day);
                break;
            }
        }
        if let Some(day) = emptied {
            self.days.remove(&day);
        }
        let events = self.days.entry(date).or_default();
        let index = events.partition_point(|old| old.at >= event.at);
        events.insert(index, event);
        self.revision += 1;
        self.dirty = true;
    }

    pub(super) fn snapshot(&mut self, snapshot: &Value) -> Vec<Need> {
        let Some(updated) = date(snapshot, "updatedAt") else {
            return Vec::new();
        };
        let mut current = BTreeMap::new();
        let mut needs = Vec::new();
        for session in array(&snapshot["claude"]) {
            let (Some(id), Some(state)) = (text(session, "id"), text(session, "state")) else {
                continue;
            };
            let previous = self.claude.get(id);
            let finished = state == "idle"
                && previous.is_some_and(|old| matches!(old.state.as_str(), "run" | "wait"));
            let changed = previous.is_none_or(|old| old.state != state);
            let since = match previous {
                Some(old) if old.state == state => old.since,
                _ => date(session, "lastToolAt")
                    .filter(|at| *at <= updated && previous.is_none_or(|old| *at > old.since))
                    .unwrap_or(updated),
            };
            let title = text(session, "title").unwrap_or("Claude session").to_owned();
            let project = label(session, "project", "");
            let details_changed =
                previous.is_some_and(|old| old.title != title || old.project != project);
            if state == "wait" {
                let need = Need {
                    id: format!("claude:{id}"),
                    title: title.clone(),
                    title_info: None,
                    project: project.clone(),
                    source: "Claude".into(),
                    reason: "Waiting for input or permission".into(),
                    at: since,
                    active: true,
                    target: Target::Focus(id.into()),
                };
                self.notice(&need, Kind::Waiting);
                needs.push(need);
            }
            if finished {
                self.add(Event {
                    id: format!("claude:{id}"),
                    kind: Kind::Finished,
                    source: "Claude".into(),
                    title: title.clone(),
                    title_info: None,
                    project: project.clone(),
                    at: since,
                    receipt: None,
                });
            }
            if changed || details_changed {
                self.dirty = true;
            }
            current.insert(
                id.to_string(),
                ClaudeState {
                    state: state.into(),
                    since,
                    title,
                    project,
                },
            );
        }
        let closed: Vec<_> = self
            .claude
            .iter()
            .filter(|(id, old)| {
                !current.contains_key(*id) && matches!(old.state.as_str(), "run" | "wait")
            })
            .filter_map(|(id, old)| {
                let at = array(&snapshot["claudeSpans"])
                    .iter()
                    .filter(|span| span["id"] == id.as_str())
                    .filter_map(|span| date(span, "to"))
                    .filter(|at| *at >= old.since && *at <= updated)
                    .max()?;
                Some(Event {
                    id: format!("claude:{id}"),
                    kind: Kind::Finished,
                    source: "Claude".into(),
                    title: old.title.clone(),
                    title_info: None,
                    project: old.project.clone(),
                    at,
                    receipt: None,
                })
            })
            .collect();
        for event in closed {
            self.add(event);
        }
        self.dirty |= self.claude.keys().ne(current.keys());
        self.claude = current;
        for (key, worker, source) in [
            ("codexA", "codex", "Codex A"),
            ("codexB", "codex", "Codex B"),
            ("cosA", "chat", "CoS A"),
            ("cosB", "chat", "CoS B"),
        ] {
            for run in array(&snapshot["runsToday"][key]).iter().chain(
                snapshot["agents"][key]["last"]
                    .as_object()
                    .map(|_| &snapshot["agents"][key]["last"]),
            ) {
                let (Some(at), Some(started)) = (date(run, "endedAt"), date(run, "startedAt"))
                else {
                    continue;
                };
                let kind = match text(run, "outcome") {
                    Some("ok") => Kind::Finished,
                    Some("crashed" | "failed") => Kind::Failed,
                    _ => continue,
                };
                self.add(Event {
                    id: label(run, "id", ""),
                    kind,
                    source: source.into(),
                    title: text(run, "title").unwrap_or("Orchestra worker").into(),
                    title_info: None,
                    project: label(run, "project", ""),
                    at,
                    receipt: Some(Receipt {
                        worker: worker.into(),
                        started,
                        exit: None,
                        findings: 0,
                        need_id: None,
                    }),
                });
            }
        }
        needs
    }

    pub(super) fn notice(&mut self, need: &Need, kind: Kind) {
        self.add(Event {
            id: need.id.clone(),
            at: need.at,
            kind,
            source: need.source.clone(),
            title: need.title.clone(),
            title_info: need.title_info.clone(),
            project: need.project.clone(),
            receipt: None,
        });
    }

    pub(super) fn findings(
        &mut self,
        snapshot: Option<&Value>,
        workers: &[Worker],
        now: Time,
    ) -> Vec<Need> {
        let (needs, changed) = orchestra::findings(snapshot, workers, &mut self.finding_since, now);
        self.dirty |= changed;
        for item in &needs {
            self.notice(item, Kind::Finding);
        }
        needs
    }

    pub(super) fn log(&mut self, log: &Value) {
        let (Some(at), Some(worker @ ("chat" | "codex")), Some(exit), Some(seconds)) = (
            date(log, "ts"),
            text(log, "provider"),
            log["exit"].as_i64(),
            log["durationSec"].as_f64(),
        ) else {
            return;
        };
        let Some(elapsed) = chrono::Duration::try_milliseconds((seconds * 1000.0).round() as i64)
            .filter(|_| seconds >= 0.0)
        else {
            return;
        };
        let Some(started) = at.checked_sub_signed(elapsed) else {
            return;
        };
        let title = text(log, "title").unwrap_or("Orchestra worker").to_owned();
        if (worker == "chat" && exit == 3 && seconds < 2.0)
            || title.to_lowercase().starts_with("wächter:")
        {
            return;
        }
        let slot = text(
            log,
            if worker == "chat" {
                "chatAccount"
            } else {
                "account"
            },
        );
        let provider = if worker == "chat" { "CoS" } else { "Codex" };
        let source = slot.map_or_else(|| provider.into(), |slot| format!("{provider} {slot}"));
        let project = label(log, "project", "");
        let id = format!("{:?}", (at, &source, super::display(&title), &project, started, exit));
        self.add(Event {
            id: id.clone(),
            at,
            kind: if exit == 0 {
                Kind::Finished
            } else {
                Kind::Failed
            },
            source: source.clone(),
            title: title.clone(),
            title_info: None,
            project: project.clone(),
            receipt: Some(Receipt {
                worker: worker.into(),
                started,
                exit: Some(exit),
                findings: log["findings"].as_u64().unwrap_or_default(),
                need_id: None,
            }),
        });
        if worker == "chat" && text(log, "fallbackFrom") == Some("codex") {
            self.add(Event {
                id,
                kind: Kind::Fallback,
                source,
                title,
                title_info: None,
                project,
                at,
                receipt: None,
            });
        }
    }

    pub(super) fn resets(&mut self, current: impl IntoIterator<Item = Reset>, now: Time) {
        let mut pending = BTreeMap::new();
        for (source, window, at) in std::mem::take(&mut self.pending) {
            if at <= now {
                self.add(Event {
                    id: format!("{source}/{window}"),
                    kind: Kind::Reset,
                    at,
                    source,
                    title: window,
                    title_info: None,
                    project: String::new(),
                    receipt: None,
                });
                self.dirty = true;
            } else {
                pending.insert((source, window), at);
            }
        }
        for (source, window, at) in current.into_iter().filter(|(_, _, at)| *at > now) {
            self.dirty |= pending.insert((source, window), at) != Some(at);
        }
        self.pending = pending
            .into_iter()
            .map(|((source, window), at)| (source, window, at))
            .collect();
    }

    pub(super) fn failures(&self, now: Time) -> Vec<Need> {
        let cutoff = now - chrono::Duration::hours(24);
        let mut seen = HashSet::new();
        let recent = || {
            self.days
                .range(day(cutoff)..=day(now))
                .rev()
                .flat_map(|(_, events)| events)
                .filter(|event| event.at >= cutoff && event.at <= now)
        };
        let fallbacks: HashSet<_> = recent()
            .filter(|event| event.kind == Kind::Fallback)
            .map(|event| &event.id)
            .collect();
        recent()
            .filter_map(|event| {
                let receipt = event.receipt.as_ref()?;
                if event.kind == Kind::Finished && fallbacks.contains(&event.id) {
                    seen.insert(("codex", &event.project, super::display(&event.title)));
                }
                if !seen.insert((receipt.worker.as_str(), &event.project, super::display(&event.title)))
                    || event.kind != Kind::Failed
                {
                    return None;
                }
                let reason = match receipt.exit {
                    Some(124) => "Worker timed out",
                    Some(130) => "Worker interrupted",
                    _ => "Worker failed",
                };
                Some(Need {
                    id: format!("run:{}", event.need_id()),
                    at: event.at,
                    active: false,
                    title: event.title.clone(),
                    title_info: Some(TitleInfo {
                        worker_title: Some(event.title.clone()),
                        ..Default::default()
                    }),
                    project: event.project.clone(),
                    source: event.source.clone(),
                    reason: reason.into(),
                    target: Target::Details(format!(
                        "{} · {} s{}",
                        receipt
                            .exit
                            .map_or_else(|| "Run ended".into(), |code| format!("Exit {code}")),
                        (event.at - receipt.started).num_seconds().max(0),
                        if receipt.findings > 0 {
                            format!(" · {} supervisor findings", receipt.findings)
                        } else {
                            String::new()
                        },
                    )),
                })
            })
            .collect()
    }
}

impl Event {
    pub(super) fn for_window(&self, titles: Option<&Titles>) -> Value {
        let run = (self.receipt.is_some() || self.kind == Kind::Fallback).then(|| TitleInfo {
            worker_title: Some(self.title.clone()),
            ..Default::default()
        });
        let mut row = serde_json::json!(self);
        row["titleInfo"] = serde_json::json!(super::activity_title(titles, &self.id, self.title_info.as_ref().or(run.as_ref())));
        row
    }

    fn need_id(&self) -> String {
        self.receipt
            .as_ref()
            .and_then(|receipt| receipt.need_id.clone())
            .unwrap_or_else(|| format!("{:?}", (&self.id, self.at, &self.source)))
    }

    fn same_event(&self, old: &Self) -> bool {
        if self.kind != old.kind {
            return false;
        }
        if self.id == old.id && self.at == old.at {
            return true;
        }
        let (Some(next), Some(old_run)) = (&self.receipt, &old.receipt) else {
            return false;
        };
        // A log row has no run ID. Only merge across the two sources, never two logged runs.
        next.exit.is_some() != old_run.exit.is_some()
            && next.worker == old_run.worker
            && (self.source == old.source
                || self.source == provider(&next.worker)
                || old.source == provider(&next.worker))
            && super::display(&self.title) == super::display(&old.title)
            && self.project == old.project
            && (self.at == old.at
                || ((self.at - old.at).num_milliseconds().abs() <= 3_000
                    && (next.started - old_run.started).num_milliseconds().abs() <= 3_000))
    }
}

fn provider(worker: &str) -> &str {
    if worker == "chat" {
        "CoS"
    } else {
        "Codex"
    }
}

#[derive(Default)]
pub(super) struct LogCursor(crate::orchestra_log::LogCursor);

impl LogCursor {
    pub(super) fn read(&mut self, path: &Path, history: &mut History) -> io::Result<()> {
        self.0.read(path, |_, value| history.log(&value))?;
        Ok(())
    }
}

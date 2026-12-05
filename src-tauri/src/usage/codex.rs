use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use super::ledger::{day, hash, project, timestamp, Bucket, Ledger, Source, Tokens};

const USAGE_EVENTS: [&[u8]; 3] = [b"\"session_meta\"", b"\"turn_context\"", b"\"token_count\""];
static EVENTS: LazyLock<[memchr::memmem::Finder<'static>; 3]> =
    LazyLock::new(|| USAGE_EVENTS.map(memchr::memmem::Finder::new));

#[derive(Clone, Copy, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(default)]
struct Raw {
    input_tokens: u64,
    cached_input_tokens: u64,
    cache_write_input_tokens: u64,
    output_tokens: u64,
    reasoning_output_tokens: u64,
}

impl Raw {
    fn maximum(self, other: Self) -> Self {
        Self {
            input_tokens: self.input_tokens.max(other.input_tokens),
            cached_input_tokens: self.cached_input_tokens.max(other.cached_input_tokens),
            cache_write_input_tokens: self
                .cache_write_input_tokens
                .max(other.cache_write_input_tokens),
            output_tokens: self.output_tokens.max(other.output_tokens),
            reasoning_output_tokens: self
                .reasoning_output_tokens
                .max(other.reasoning_output_tokens),
        }
    }

    fn minus(self, other: Self) -> Self {
        Self {
            input_tokens: self.input_tokens.saturating_sub(other.input_tokens),
            cached_input_tokens: self
                .cached_input_tokens
                .saturating_sub(other.cached_input_tokens),
            cache_write_input_tokens: self
                .cache_write_input_tokens
                .saturating_sub(other.cache_write_input_tokens),
            output_tokens: self.output_tokens.saturating_sub(other.output_tokens),
            reasoning_output_tokens: self
                .reasoning_output_tokens
                .saturating_sub(other.reasoning_output_tokens),
        }
    }

    fn delta(self, previous: Self) -> Tokens {
        let delta = self.minus(previous);
        let input = delta.input_tokens;
        let output = delta.output_tokens;
        let cache_read = delta.cached_input_tokens.min(input);
        let cache_write = delta.cache_write_input_tokens.min(input - cache_read);
        let reasoning = delta.reasoning_output_tokens.min(output);
        Tokens {
            input: input - cache_read - cache_write,
            output: output - reasoning,
            cache_read,
            cache_write,
            reasoning,
            ..Tokens::default()
        }
    }

    fn reset_from(self, previous: Self) -> bool {
        self.input_tokens < previous.input_tokens || self.output_tokens < previous.output_tokens
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Payload<'a> {
    id: &'a str,
    cwd: String,
    model: &'a str,
    turn_id: Option<&'a str>,
    forked_from_id: Option<&'a str>,
    parent_thread_id: Option<&'a str>,
    subagent_history_start_ordinal: Option<u64>,
    #[serde(rename = "type")]
    kind: &'a str,
    info: Option<Info>,
}

#[derive(Deserialize)]
struct Info {
    total_token_usage: Raw,
    last_token_usage: Option<Raw>,
}

#[derive(Deserialize)]
struct Event<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    #[serde(default)]
    timestamp: &'a str,
    #[serde(borrow)]
    payload: Payload<'a>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
struct Context {
    model: String,
    project: String,
}

#[derive(Clone, Default, Deserialize, Serialize)]
pub(super) struct Cursor {
    pub ordinal: u64,
    thread: Option<u64>,
    boundary: Option<u64>,
    turn: u64,
    context: Context,
    contexts: HashMap<u64, Context>,
    previous: Option<Raw>,
    epoch: u64,
    previous_inherited: bool,
}

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Thread {
    account: String,
    parents: Vec<u64>,
    fingerprints: HashSet<u64>,
    high_water: HashMap<u64, Raw>,
    pending: Vec<Observation>,
}

#[derive(Deserialize, Serialize)]
struct Observation {
    epoch: u64,
    fingerprint: u64,
    turn_fingerprint: Option<u64>,
    bucket: u64,
    baseline: Raw,
    total: Raw,
}

impl Thread {
    fn remember(&mut self, event: &Observation) {
        self.fingerprints.insert(event.fingerprint);
        self.fingerprints.extend(event.turn_fingerprint);
    }

    fn matches(&self, event: &Observation) -> bool {
        self.fingerprints.contains(&event.fingerprint)
            || event
                .turn_fingerprint
                .is_some_and(|id| self.fingerprints.contains(&id))
    }

    fn count(&mut self, event: &Observation, recorded: &mut HashMap<u64, Tokens>) {
        let high_water = self.high_water.entry(event.epoch).or_default();
        let delta = event.total.delta(event.baseline.maximum(*high_water));
        if delta.total() > 0 {
            *recorded.entry(event.bucket).or_default() += delta;
        }
        *high_water = high_water.maximum(event.total);
    }
}

impl Cursor {
    pub(super) fn read(&mut self, bytes: &[u8], account: &str, ledger: &mut Ledger) {
        self.ordinal += 1;
        if !EVENTS.iter().any(|finder| finder.find(bytes).is_some()) {
            return;
        }
        let Ok(event) = serde_json::from_slice::<Event>(bytes) else {
            return;
        };
        let payload = event.payload;
        match event.kind {
            "session_meta" if self.thread.is_none() && !payload.id.is_empty() => {
                let id = hash(payload.id);
                self.thread = Some(id);
                self.boundary = payload
                    .subagent_history_start_ordinal
                    .filter(|ordinal| *ordinal > 0);
                self.context.project = project(&payload.cwd);
                ledger.threads.entry(id).or_insert_with(|| Thread {
                    account: account.to_string(),
                    parents: [payload.forked_from_id, payload.parent_thread_id]
                        .into_iter()
                        .flatten()
                        .filter(|parent| !parent.is_empty() && *parent != payload.id)
                        .map(hash)
                        .collect(),
                    ..Thread::default()
                });
            }
            "turn_context" => {
                self.turn = payload.turn_id.map(hash).unwrap_or_default();
                if !payload.cwd.is_empty() {
                    self.context.project = project(&payload.cwd);
                }
                self.context.model = payload.model.to_string();
                if self.turn != 0 {
                    self.contexts.insert(self.turn, self.context.clone());
                }
            }
            "event_msg" if payload.kind == "token_count" => {
                if let (Some(thread), Some(info), Some(time)) =
                    (self.thread, payload.info, timestamp(event.timestamp))
                {
                    self.count(thread, info, time, payload.turn_id, ledger);
                }
            }
            _ => {}
        }
    }

    fn count(
        &mut self,
        id: u64,
        info: Info,
        time: chrono::DateTime<chrono::Utc>,
        turn: Option<&str>,
        ledger: &mut Ledger,
    ) {
        let total = info.total_token_usage;
        let first = self.previous.is_none();
        let previous = self.previous.unwrap_or_default();
        if self.previous == Some(total) {
            return;
        }
        self.previous = Some(total);
        let reset = total.reset_from(previous);
        if reset {
            self.epoch += 1;
        }
        let inherited = self.boundary.is_some_and(|ordinal| self.ordinal <= ordinal);
        let first_own = !inherited
            && (self.previous_inherited || (first && !ledger.threads[&id].parents.is_empty()));
        self.previous_inherited = inherited;
        let baseline = if reset {
            Raw::default()
        } else if let Some(last) = info.last_token_usage.filter(|_| first_own) {
            total.minus(last)
        } else {
            previous
        };
        let turn = turn.map(hash).unwrap_or(self.turn);
        let context = self.contexts.get(&turn).unwrap_or(&self.context);
        let thread = &ledger.threads[&id];
        let source = Bucket {
            source: Source::Codex,
            day: day(time),
            account: thread.account.clone(),
            model: context.model.clone(),
            project: context.project.clone(),
        };
        let bucket = ledger.bucket(source);
        let event = Observation {
            epoch: self.epoch,
            fingerprint: hash((time.timestamp_micros(), total)),
            turn_fingerprint: (turn != 0).then(|| hash((turn, total))),
            bucket,
            baseline,
            total,
        };
        let thread = ledger.threads.get_mut(&id).unwrap();
        if self.boundary.is_none() && !thread.parents.is_empty() {
            thread.pending.push(event);
        } else {
            thread.remember(&event);
            if !inherited {
                thread.count(&event, &mut ledger.recorded);
            }
        }
    }
}

pub(super) fn resolve(ledger: &mut Ledger) -> usize {
    loop {
        let ready: Vec<_> = ledger
            .threads
            .iter()
            .filter(|(_, thread)| {
                !thread.pending.is_empty()
                    && thread.parents.iter().any(|parent| {
                        ledger
                            .threads
                            .get(parent)
                            .is_some_and(|parent| parent.pending.is_empty())
                    })
            })
            .map(|(&id, _)| id)
            .collect();
        if ready.is_empty() {
            return ledger
                .threads
                .values()
                .filter(|thread| !thread.pending.is_empty())
                .count();
        }
        for id in ready {
            let mut thread = ledger.threads.remove(&id).unwrap();
            let pending = std::mem::take(&mut thread.pending);
            // A shared cumulative checkpoint covers the whole earlier prefix of its epoch.
            for event in &pending {
                if thread.parents.iter().any(|parent| {
                    ledger
                        .threads
                        .get(parent)
                        .is_some_and(|p| p.matches(event))
                }) {
                    let high_water = thread.high_water.entry(event.epoch).or_default();
                    *high_water = high_water.maximum(event.total);
                }
            }
            for event in pending {
                thread.remember(&event);
                thread.count(&event, &mut ledger.recorded);
            }
            ledger.threads.insert(id, thread);
        }
    }
}

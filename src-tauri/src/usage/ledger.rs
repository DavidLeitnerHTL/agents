use chrono::{DateTime, Local, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::io::{self, BufReader, BufWriter, Write};
use std::path::Path;

use super::{codex, cos, scan, ScanReport};

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Source {
    Claude,
    Codex,
    CosTool,
    CosVisible,
}

impl Source {
    pub(super) fn estimate(self) -> bool {
        matches!(self, Self::CosTool | Self::CosVisible)
    }

    pub(super) fn provider(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::CosTool | Self::CosVisible => "cos",
        }
    }
}

// Each field is a disjoint bucket. Cached input and reasoning are split out for Codex.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub reasoning: u64,
    pub estimated_halves: u64,
}

impl Tokens {
    pub fn total(self) -> u64 {
        self.input
            + self.output
            + self.cache_read
            + self.cache_write
            + self.reasoning
            + self.estimated_halves.div_ceil(2)
    }

    pub fn precise_total(self) -> f64 {
        self.input as f64
            + self.output as f64
            + self.cache_read as f64
            + self.cache_write as f64
            + self.reasoning as f64
            + self.estimated_halves as f64 / 2.0
    }
}

impl std::ops::AddAssign for Tokens {
    fn add_assign(&mut self, rhs: Self) {
        self.input += rhs.input;
        self.output += rhs.output;
        self.cache_read += rhs.cache_read;
        self.cache_write += rhs.cache_write;
        self.reasoning += rhs.reasoning;
        self.estimated_halves += rhs.estimated_halves;
    }
}

#[derive(Clone, Debug, Deserialize, Hash, Serialize)]
pub(super) struct Bucket {
    pub source: Source,
    pub day: NaiveDate,
    pub account: String,
    pub model: String,
    pub project: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct Row {
    pub bucket: Bucket,
    pub tokens: Tokens,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Entry {
    pub bucket: u64,
    pub tokens: Tokens,
    pub revision: i64,
}

#[derive(Default, Deserialize, Serialize)]
pub(super) struct ClaudeMessage {
    pub requestless: Option<Entry>,
    pub requests: BTreeMap<u64, Entry>,
}

#[derive(Deserialize, Serialize)]
pub(super) struct VisibleMessage {
    pub session: u64,
    pub conversation: u64,
    pub entry: Entry,
}

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Ledger {
    pub files: HashMap<u64, scan::Cursor>,
    pub snapshots: HashMap<u64, scan::Stamp>,
    pub threads: HashMap<u64, codex::Thread>,
    pub buckets: HashMap<u64, Bucket>,
    pub recorded: HashMap<u64, Tokens>,
    pub claude: HashMap<u64, ClaudeMessage>,
    pub cos_tool: HashMap<u64, Vec<Entry>>,
    #[serde(default)]
    pub cos_tool_sessions: HashMap<u64, u64>,
    #[serde(default)]
    pub cos_receipt_projects: HashMap<u64, String>,
    #[serde(default)]
    pub cos_prompt_projects: HashMap<u64, String>,
    pub cos_visible: HashMap<u64, VisibleMessage>,
    pub cos_meta: HashMap<u64, cos::Meta>,
    pub cos_messages: HashMap<u64, Vec<cos::Message>>,
    pub cached_tool_sessions: HashSet<u64>,
    pub tool_sessions: HashSet<u64>,
    pub tool_conversations: HashSet<u64>,
    pub report: ScanReport,
}

impl Ledger {
    pub fn load(dir: &Path) -> io::Result<Self> {
        match File::open(dir.join("ledger-v1.json")) {
            Ok(file) => Ok(serde_json::from_reader(BufReader::new(file))?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    pub fn save(&self, dir: &Path) -> io::Result<()> {
        fs::create_dir_all(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        let mut writer = BufWriter::new(file.as_file_mut());
        serde_json::to_writer(&mut writer, self)?;
        writer.flush()?;
        drop(writer);
        file.as_file().sync_all()?;
        file.persist(dir.join("ledger-v1.json"))?;
        Ok(())
    }

    pub fn bucket(&mut self, bucket: Bucket) -> u64 {
        let key = hash(&bucket);
        self.buckets.entry(key).or_insert(bucket);
        key
    }

    pub fn rows(&self) -> Vec<Row> {
        let mut totals = self.recorded.clone();
        let mut projects = HashMap::new();
        let mut add = |entry: &Entry| *totals.entry(entry.bucket).or_default() += entry.tokens;
        for message in self.claude.values() {
            if let Some((&matched, _)) =
                message.requests.iter().max_by_key(|(_, entry)| rank(entry))
            {
                for (&request, entry) in &message.requests {
                    if request == matched {
                        add(message
                            .requestless
                            .as_ref()
                            .filter(|copy| rank(copy) > rank(entry))
                            .unwrap_or(entry));
                    } else {
                        add(entry);
                    }
                }
            } else if let Some(entry) = &message.requestless {
                add(entry);
            }
        }
        let mut add_estimate = |entry: &Entry, session: Option<u64>| {
            let mut key = entry.bucket;
            if let Some(project) = session.and_then(|id| cos::session_project(self, id)) {
                let bucket = &self.buckets[&key];
                if bucket.project != project {
                    let bucket = Bucket {
                        project: project.into(),
                        ..bucket.clone()
                    };
                    key = hash(&bucket);
                    projects.entry(key).or_insert(bucket);
                }
            }
            *totals.entry(key).or_default() += entry.tokens;
        };
        for (key, entries) in &self.cos_tool {
            for entry in entries {
                add_estimate(entry, self.cos_tool_sessions.get(key).copied());
            }
        }
        for message in self.cos_visible.values() {
            if !self.tool_sessions.contains(&message.session)
                && !self.tool_conversations.contains(&message.conversation)
            {
                add_estimate(&message.entry, Some(message.session));
            }
        }
        totals
            .into_iter()
            .filter(|(_, tokens)| tokens.total() > 0)
            .map(|(key, tokens)| Row {
                bucket: projects
                    .remove(&key)
                    .unwrap_or_else(|| self.buckets[&key].clone()),
                tokens,
            })
            .collect()
    }
}

pub(super) fn rank(entry: &Entry) -> (u64, i64) {
    (entry.tokens.total(), entry.revision)
}

// Fixed seeds keep identifiers stable across processes and compiler upgrades.
pub(super) fn hash(value: impl Hash) -> u64 {
    struct Fnv(u64);
    impl Hasher for Fnv {
        fn finish(&self) -> u64 {
            self.0
        }
        fn write(&mut self, bytes: &[u8]) {
            for byte in bytes {
                self.0 = (self.0 ^ u64::from(*byte)).wrapping_mul(0x100000001b3);
            }
        }
    }
    let mut hasher = Fnv(0xcbf29ce484222325);
    value.hash(&mut hasher);
    hasher.finish()
}

pub(super) fn timestamp(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|time| time.to_utc())
}

pub(super) fn day(time: DateTime<Utc>) -> NaiveDate {
    time.with_timezone(&Local).date_naive()
}

pub(super) fn project(cwd: &str) -> String {
    cwd.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .to_string()
}

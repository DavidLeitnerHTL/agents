use serde::Deserialize;
use std::sync::LazyLock;

use super::ledger::{day, hash, project, rank, timestamp, Bucket, Entry, Ledger, Source, Tokens};

static OUTPUT: LazyLock<memchr::memmem::Finder<'static>> =
    LazyLock::new(|| memchr::memmem::Finder::new(b"\"output_tokens\""));

#[derive(Deserialize)]
struct Event<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    #[serde(default)]
    timestamp: &'a str,
    #[serde(default)]
    cwd: String,
    #[serde(rename = "requestId")]
    request: Option<&'a str>,
    #[serde(borrow)]
    message: Option<Message<'a>>,
}

#[derive(Deserialize)]
struct Message<'a> {
    id: Option<&'a str>,
    model: Option<&'a str>,
    usage: Option<Usage>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Usage {
    input_tokens: u64,
    output_tokens: u64,
    cache_read_input_tokens: u64,
    cache_creation_input_tokens: u64,
}

pub(super) fn read(bytes: &[u8], ledger: &mut Ledger) {
    if OUTPUT.find(bytes).is_none() {
        return;
    }
    let Ok(event) = serde_json::from_slice::<Event>(bytes) else {
        return;
    };
    if event.kind != "assistant" {
        return;
    }
    let Some(Message {
        id: Some(id),
        model: Some(model),
        usage: Some(usage),
    }) = event.message
    else {
        return;
    };
    let Some(time) = timestamp(event.timestamp) else {
        return;
    };
    if model == "<synthetic>" || id.is_empty() {
        return;
    }
    let tokens = Tokens {
        input: usage.input_tokens,
        output: usage.output_tokens,
        cache_read: usage.cache_read_input_tokens,
        cache_write: usage.cache_creation_input_tokens,
        ..Tokens::default()
    };
    if tokens.total() == 0 {
        return;
    }
    let bucket = ledger.bucket(Bucket {
        source: Source::Claude,
        day: day(time),
        account: String::new(),
        model: model.to_string(),
        project: project(&event.cwd),
    });
    let next = Entry {
        bucket,
        tokens,
        revision: time.timestamp_micros(),
    };
    let message = ledger.claude.entry(hash(id)).or_default();
    if let Some(request) = event.request.filter(|request| !request.is_empty()) {
        let entry = message
            .requests
            .entry(hash(request))
            .or_insert_with(|| Entry { ..next });
        if rank(&next) > rank(entry) {
            *entry = next;
        }
    } else if message
        .requestless
        .as_ref()
        .is_none_or(|entry| rank(&next) > rank(entry))
    {
        message.requestless = Some(next);
    }
}

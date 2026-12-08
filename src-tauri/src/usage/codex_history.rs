//! Codex removes old rollout files, but its state database keeps every thread with
//! its total tokens. Threads the ledger never read are restored from there, split
//! into token kinds by the slot's recorded mix.

use chrono::DateTime;
use std::collections::HashSet;
use std::path::Path;

use super::ledger::{day, hash, project, Bucket, Ledger, Row, Source, Tokens};

pub(super) struct Thread {
    pub id: String,
    pub created_at: i64,
    pub cwd: String,
    pub model: String,
    pub tokens: u64,
}

fn threads(home: &Path) -> Vec<Thread> {
    let Some(db) = latest_state(home) else {
        return Vec::new();
    };
    let Ok(db) = rusqlite::Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY) else {
        return Vec::new();
    };
    let Ok(mut query) = db.prepare(
        "SELECT id, created_at, coalesce(cwd, ''), coalesce(model, ''), tokens_used FROM threads WHERE tokens_used > 0",
    ) else {
        return Vec::new();
    };
    query
        .query_map([], |row| {
            Ok(Thread { id: row.get(0)?, created_at: row.get(1)?, cwd: row.get(2)?, model: row.get(3)?, tokens: row.get(4)? })
        })
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

// state_5.sqlite today; a later Codex may bump the number.
fn latest_state(home: &Path) -> Option<std::path::PathBuf> {
    std::fs::read_dir(home)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let version: u32 = name.strip_prefix("state_")?.strip_suffix(".sqlite")?.parse().ok()?;
            Some((version, entry.path()))
        })
        .max()
        .map(|(_, path)| path)
}

pub(super) fn restore(homes: &[(String, std::path::PathBuf)], ledger: &Ledger, rows: &mut Vec<Row>) -> u64 {
    let found = homes.iter().map(|(slot, home)| (slot.as_str(), threads(home))).collect::<Vec<_>>();
    restore_threads(&found, ledger, rows)
}

pub(super) fn restore_threads(found: &[(&str, Vec<Thread>)], ledger: &Ledger, rows: &mut Vec<Row>) -> u64 {
    let mut seen = HashSet::new();
    let mut restored = Vec::new();
    for (slot, threads) in found {
        let mix = mix(rows, slot);
        for thread in threads {
            if ledger.threads.contains_key(&hash(thread.id.as_str())) || !seen.insert(thread.id.as_str()) {
                continue;
            }
            let Some(created) = DateTime::from_timestamp(thread.created_at, 0) else {
                continue;
            };
            restored.push(Row {
                bucket: Bucket {
                    source: Source::Codex,
                    day: day(created),
                    account: slot.to_string(),
                    model: thread.model.clone(),
                    project: project(thread.cwd.trim_start_matches(r"\\?\")),
                },
                tokens: split(mix, thread.tokens),
            });
        }
    }
    let total = restored.iter().map(|row| row.tokens.total()).sum();
    rows.extend(restored);
    total
}

// The slot's recorded [uncached input, cache read, output, reasoning], or all Codex when the slot has none.
fn mix(rows: &[Row], slot: &str) -> [u64; 4] {
    let sum = |only_slot: bool| {
        rows.iter()
            .filter(|row| row.bucket.source == Source::Codex && (!only_slot || row.bucket.account == slot))
            .fold([0u64; 4], |mut mix, row| {
                for (part, value) in mix.iter_mut().zip([row.tokens.input, row.tokens.cache_read, row.tokens.output, row.tokens.reasoning]) {
                    *part += value;
                }
                mix
            })
    };
    let slot_mix = sum(true);
    if slot_mix.iter().any(|&part| part > 0) { slot_mix } else { sum(false) }
}

fn split(mix: [u64; 4], total: u64) -> Tokens {
    let sum: u64 = mix.iter().sum();
    if sum == 0 {
        return Tokens { cache_read: total, ..Tokens::default() };
    }
    let share = |part: u64| (total as u128 * part as u128 / sum as u128) as u64;
    let (input, output, reasoning) = (share(mix[0]), share(mix[2]), share(mix[3]));
    Tokens { input, output, reasoning, cache_read: total - input - output - reasoning, ..Tokens::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recorded(slot: &str, input: u64, cache_read: u64, output: u64) -> Row {
        Row {
            bucket: Bucket { source: Source::Codex, day: "2026-12-01".parse().unwrap(), account: slot.into(), model: "sol".into(), project: "x".into() },
            tokens: Tokens { input, cache_read, output, ..Tokens::default() },
        }
    }

    fn thread(id: &str, tokens: u64) -> Thread {
        Thread { id: id.into(), created_at: 1_786_000_000, cwd: r"\\?\C:\Users\me\Desktop\Home Assistant".into(), model: "gpt-6-sol".into(), tokens }
    }

    #[test]
    fn threads_without_a_rollout_come_back_once_in_the_slot_mix() {
        let mut rows = vec![recorded("B", 10, 80, 10)];
        // A thread the ledger read from its rollout stays as it is.
        let mut known = Ledger::default();
        known.threads.insert(hash("seen"), super::super::codex::Thread::default());
        let restored = restore_threads(
            &[("B", vec![thread("seen", 999), thread("gone", 1000)]), ("A", vec![thread("gone", 1000)])],
            &known,
            &mut rows,
        );
        assert_eq!(restored, 1000);
        assert_eq!(rows.len(), 2);
        let row = &rows[1];
        assert_eq!((row.bucket.account.as_str(), row.bucket.project.as_str()), ("B", "Home Assistant"));
        assert_eq!((row.tokens.input, row.tokens.cache_read, row.tokens.output), (100, 800, 100));
    }
}

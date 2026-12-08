//! Claude Code deletes transcripts after 30 days but keeps per-day totals in
//! `~/.claude/stats-cache.json`. Those totals count every transcript line, and one
//! API response is written once per content block, so they run about twice the real
//! usage. Days the ledger lost are restored from them, scaled by the ratio measured
//! on days that are present in both.

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use super::ledger::{Bucket, Row, Source, Tokens};

pub(super) const RESTORED_PROJECT: &str = "Earlier Claude sessions";
// Below this share of the expected tokens a day counts as lost.
const LOST_SHARE: f64 = 0.25;
const FALLBACK_RATIO: f64 = 0.43;

#[derive(Clone, Copy, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Note {
    /// What Claude Code's own /usage and /stats add up to.
    pub claude_code_total: u64,
    /// Real tokens restored for days whose transcripts are gone.
    pub restored: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stats {
    #[serde(default)]
    daily_model_tokens: Vec<Day>,
    #[serde(default)]
    model_usage: HashMap<String, ModelUsage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Day {
    date: NaiveDate,
    #[serde(default)]
    tokens_by_model: HashMap<String, u64>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ModelUsage {
    input_tokens: u64,
    output_tokens: u64,
    cache_read_input_tokens: u64,
    cache_creation_input_tokens: u64,
}

pub(super) fn restore(stats: &Path, rows: &mut Vec<Row>) -> Note {
    let Ok(bytes) = std::fs::read(stats) else {
        return Note::default();
    };
    let Ok(stats) = serde_json::from_slice::<Stats>(&bytes) else {
        return Note::default();
    };
    restore_from(&stats, rows)
}

fn restore_from(stats: &Stats, rows: &mut Vec<Row>) -> Note {
    let mut have = HashMap::<(NaiveDate, &str), u64>::new();
    for row in rows.iter().filter(|row| row.bucket.source == Source::Claude) {
        *have.entry((row.bucket.day, row.bucket.model.as_str())).or_default() += row.tokens.total();
    }
    let counted: BTreeMap<(NaiveDate, &str), u64> = stats
        .daily_model_tokens
        .iter()
        .flat_map(|day| day.tokens_by_model.iter().map(move |(model, &n)| ((day.date, model.as_str()), n)))
        .filter(|(_, n)| *n > 0)
        .collect();
    let mut ratios: Vec<f64> = counted
        .iter()
        .filter_map(|(key, &n)| have.get(key).map(|&real| real as f64 / n as f64))
        .filter(|ratio| (0.05..=1.5).contains(ratio))
        .collect();
    ratios.sort_by(f64::total_cmp);
    let ratio = ratios.get(ratios.len() / 2).copied().unwrap_or(FALLBACK_RATIO).clamp(0.2, 1.0);

    let mut note = Note {
        claude_code_total: counted.values().sum(),
        restored: 0,
    };
    let mut restored = Vec::new();
    for (&(day, model), &n) in &counted {
        let expected = n as f64 * ratio;
        let real = have.get(&(day, model)).copied().unwrap_or(0) as f64;
        if real >= expected * LOST_SHARE {
            continue;
        }
        let tokens = split(stats.model_usage.get(model), (expected - real).round() as u64);
        note.restored += tokens.total();
        restored.push(Row {
            bucket: Bucket {
                source: Source::Claude,
                day,
                account: String::new(),
                model: model.to_string(),
                project: RESTORED_PROJECT.into(),
            },
            tokens,
        });
    }
    rows.extend(restored);
    note
}

// Spread a day's total over the token kinds in the model's all-time mix.
fn split(usage: Option<&ModelUsage>, total: u64) -> Tokens {
    let parts = usage.map_or([0; 4], |u| {
        [u.input_tokens, u.output_tokens, u.cache_read_input_tokens, u.cache_creation_input_tokens]
    });
    let sum: u64 = parts.iter().sum();
    if sum == 0 {
        return Tokens { cache_read: total, ..Tokens::default() };
    }
    let share = |part: u64| (total as u128 * part as u128 / sum as u128) as u64;
    let (input, output, cache_write) = (share(parts[0]), share(parts[1]), share(parts[3]));
    Tokens {
        input,
        output,
        cache_write,
        cache_read: total - input - output - cache_write,
        ..Tokens::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(day: &str, model: &str, cache_read: u64) -> Row {
        Row {
            bucket: Bucket {
                source: Source::Claude,
                day: day.parse().unwrap(),
                account: String::new(),
                model: model.into(),
                project: "V-Notch".into(),
            },
            tokens: Tokens { cache_read, ..Tokens::default() },
        }
    }

    fn stats(days: &[(&str, u64)]) -> Stats {
        serde_json::from_value(serde_json::json!({
            "dailyModelTokens": days.iter().map(|(date, n)| serde_json::json!({
                "date": date, "tokensByModel": { "opus": n }
            })).collect::<Vec<_>>(),
            "modelUsage": { "opus": { "inputTokens": 1, "outputTokens": 9, "cacheReadInputTokens": 80, "cacheCreationInputTokens": 10 } }
        }))
        .unwrap()
    }

    #[test]
    fn lost_days_come_back_at_the_measured_ratio_and_kept_days_stay_as_they_are() {
        let mut rows = vec![row("2026-11-20", "opus", 450), row("2026-11-21", "opus", 500), row("2026-11-22", "opus", 10)];
        let note = restore_from(
            &stats(&[("2026-10-01", 1000), ("2026-11-20", 1000), ("2026-11-21", 1000), ("2026-11-22", 1000)]),
            &mut rows,
        );
        assert_eq!(note.claude_code_total, 4000);
        // The ratio is the median of 0.45 and 0.5; 10 of the expected 500 on 22 Nov counts as lost.
        let added: Vec<_> = rows[3..].iter().map(|r| (r.bucket.day.to_string(), r.tokens.total(), r.bucket.project.clone())).collect();
        assert_eq!(added, [
            ("2026-10-01".into(), 500, RESTORED_PROJECT.into()),
            ("2026-11-22".into(), 490, RESTORED_PROJECT.into()),
        ]);
        assert_eq!(note.restored, 990);
        assert_eq!(rows[3].tokens.output, 45);
        assert_eq!(rows[3].tokens.cache_write, 50);
        assert_eq!(rows[3].tokens.cache_read, 400);
    }

    #[test]
    fn without_any_overlap_the_typical_ratio_applies() {
        let mut rows = Vec::new();
        let note = restore_from(&stats(&[("2026-10-01", 1000)]), &mut rows);
        assert_eq!(note.restored, 430);
    }
}

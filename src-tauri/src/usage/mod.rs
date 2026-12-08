mod claude;
mod claude_history;
mod codex_history;
mod codex;
mod cos;
pub(crate) mod export;
mod ledger;
mod scan;

#[cfg(test)]
mod export_tests;
#[cfg(test)]
mod tests;

use chrono::{DateTime, Days, Local, NaiveDate, Utc};
use ledger::{Ledger, Row, Source, Tokens};
#[cfg(test)]
use scan::scan;
use serde::Serialize;
use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter};

struct Paths {
    home: PathBuf,
    roaming: PathBuf,
    ledger: PathBuf,
}

impl Paths {
    fn local() -> io::Result<Self> {
        let env_path = |key| {
            std::env::var_os(key)
                .filter(|path| !path.is_empty())
                .map(PathBuf::from)
                .ok_or_else(|| io::Error::other(format!("{key} is missing")))
        };
        Ok(Self {
            home: env_path("USERPROFILE")?,
            roaming: env_path("APPDATA")?,
            ledger: env_path("LOCALAPPDATA")?.join("Agents/usage"),
        })
    }
}

#[derive(Clone, Copy, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Progress {
    bytes_read: u64,
    bytes_total: u64,
    finishing: bool,
}

#[derive(Clone, Copy, Default, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScanReport {
    unreadable: usize,
    unresolved_lineage: usize,
    last_scan: Option<DateTime<Utc>>,
    bytes_read: u64,
    duration_ms: u64,
}

struct ScanResult {
    rows: Vec<Row>,
    report: ScanReport,
    #[cfg(test)]
    unresolved_lineage: usize,
}

impl ScanResult {
    #[cfg(test)]
    fn totals(&self, source: Source) -> Tokens {
        let mut totals = Tokens::default();
        for row in self.rows.iter().filter(|row| row.bucket.source == source) {
            totals += row.tokens;
        }
        totals
    }
}

#[derive(Default)]
struct Status {
    rows: Arc<Vec<Row>>,
    claude_history: claude_history::Note,
    report: ScanReport,
    progress: Option<Progress>,
    error: Option<String>,
}

#[derive(Default)]
pub(crate) struct Store(Mutex<Status>);

pub(crate) fn start(app: AppHandle, store: Arc<Store>) {
    std::thread::spawn(move || {
        let paths = match Paths::local() {
            Ok(paths) => paths,
            Err(error) => {
                store.0.lock().unwrap().error = Some(error.to_string());
                let _ = app.emit("usage-scan-finished", ());
                return;
            }
        };
        let stats = paths.home.join(".claude/stats-cache.json");
        let with_history = |mut rows: Vec<Row>| {
            let note = claude_history::restore(&stats, &mut rows);
            (Arc::new(rows), note)
        };
        if let Ok(ledger) = Ledger::load(&paths.ledger) {
            let mut rows = ledger.rows();
            codex_history::restore(&scan::codex_homes(&paths, &mut 0), &ledger, &mut rows);
            let (rows, note) = with_history(rows);
            let mut status = store.0.lock().unwrap();
            status.rows = rows;
            status.claude_history = note;
            status.report = ledger.report;
        }
        loop {
            store.0.lock().unwrap().progress = Some(Progress::default());
            let result = scan::scan(&paths, |progress| {
                store.0.lock().unwrap().progress = Some(progress);
                let _ = app.emit("usage-scan-progress", progress);
            });
            {
                let mut status = store.0.lock().unwrap();
                status.progress = None;
                match result {
                    Ok(scan) => {
                        (status.rows, status.claude_history) = with_history(scan.rows);
                        status.report = scan.report;
                        status.error = None;
                    }
                    Err(error) => status.error = Some(error.to_string()),
                }
            }
            let _ = app.emit("usage-scan-finished", ());
            std::thread::sleep(Duration::from_secs(180));
        }
    });
}

pub(crate) fn scan_once() -> io::Result<()> {
    let result = scan::scan(&Paths::local()?, |_| {})?;
    let mut totals = BTreeMap::<_, Tokens>::new();
    let mut coverage = BTreeMap::new();
    for Row { bucket, tokens } in &result.rows {
        *totals.entry((bucket.source, NoDimension {})).or_default() += *tokens;
        extend_coverage(&mut coverage, bucket.source, &bucket.account, bucket.day);
    }
    let report = serde_json::json!({
        "totals": measures(totals),
        "coverage": coverage_rows(coverage),
        "scan": result.report,
    });
    println!("{report}");
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Coverage {
    source: Source,
    account: String,
    first: NaiveDate,
    last: NaiveDate,
    estimate: bool,
}

type CoverageIndex = BTreeMap<(Source, String), (NaiveDate, NaiveDate)>;

fn extend_coverage(index: &mut CoverageIndex, source: Source, account: &str, day: NaiveDate) {
    let span = index
        .entry((source, account.to_string()))
        .or_insert((day, day));
    *span = (span.0.min(day), span.1.max(day));
}

fn coverage_rows(index: CoverageIndex) -> Vec<Coverage> {
    index
        .into_iter()
        .map(|((source, account), (first, last))| Coverage {
            source,
            account,
            first,
            last,
            estimate: source.estimate(),
        })
        .collect()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Measure<T> {
    source: Source,
    provider: &'static str,
    estimate: bool,
    #[serde(flatten)]
    dimension: T,
    #[serde(flatten)]
    tokens: Tokens,
    total: f64,
}

fn measures<T>(map: BTreeMap<(Source, T), Tokens>) -> Vec<Measure<T>> {
    map.into_iter()
        .map(|((source, dimension), tokens)| Measure {
            source,
            provider: source.provider(),
            estimate: source.estimate(),
            dimension,
            tokens,
            total: tokens.precise_total(),
        })
        .collect()
}

#[derive(Eq, Ord, PartialEq, PartialOrd, Serialize)]
struct NoDimension {}

#[derive(Eq, Ord, PartialEq, PartialOrd, Serialize)]
struct Account {
    account: String,
}

#[derive(Eq, Ord, PartialEq, PartialOrd, Serialize)]
struct Model {
    model: String,
}

#[derive(Eq, Ord, PartialEq, PartialOrd, Serialize)]
struct Project {
    project: String,
}

#[derive(Eq, Ord, PartialEq, PartialOrd, Serialize)]
struct Date {
    day: NaiveDate,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Summary {
    range: String,
    from: NaiveDate,
    to: NaiveDate,
    recorded_all_time: u64,
    recorded_since: Option<NaiveDate>,
    providers: Vec<Measure<NoDimension>>,
    accounts: Vec<Measure<Account>>,
    models: Vec<Measure<Model>>,
    projects: Vec<Measure<Project>>,
    days: Vec<Measure<Date>>,
    coverage: Vec<Coverage>,
    claude_history: claude_history::Note,
    #[serde(flatten)]
    report: ScanReport,
    progress: Option<Progress>,
    error: Option<String>,
}

#[tauri::command]
pub(crate) async fn usage_summary(
    range: String,
    store: tauri::State<'_, Arc<Store>>,
) -> Result<Summary, String> {
    tauri::async_runtime::spawn_blocking(summary_task(range, &store))
        .await
        .map_err(|error| error.to_string())?
}

fn summary_task(
    range: String,
    store: &Store,
) -> impl FnOnce() -> Result<Summary, String> + Send + 'static {
    let status = store.0.lock().unwrap();
    let (rows, history, report, progress, error) = (
        status.rows.clone(),
        status.claude_history,
        status.report,
        status.progress,
        status.error.clone(),
    );
    let today = Local::now().date_naive();
    move || summarize(&rows, &range, today, report, progress, error).map(|summary| Summary {
        claude_history: history,
        ..summary
    })
}

fn summarize(
    rows: &[Row],
    range: &str,
    today: NaiveDate,
    report: ScanReport,
    progress: Option<Progress>,
    error: Option<String>,
) -> Result<Summary, String> {
    let range_days = match range {
        "today" => Some(0),
        "7d" => Some(6),
        "30d" => Some(29),
        "all" => None,
        _ => return Err("Invalid usage range".into()),
    };
    let from = range_days
        .map(|days| today - Days::new(days))
        .unwrap_or_else(|| {
            rows.iter()
                .map(|row| row.bucket.day)
                .min()
                .unwrap_or(today)
                .min(today)
        });
    let mut total = Tokens::default();
    let mut recorded_since = None;
    let mut coverage = BTreeMap::new();
    let mut providers = BTreeMap::<_, Tokens>::new();
    let mut accounts = BTreeMap::<_, Tokens>::new();
    let mut models = BTreeMap::<_, Tokens>::new();
    let mut projects = BTreeMap::<_, Tokens>::new();
    let mut days = BTreeMap::<_, Tokens>::new();
    for Row { bucket, tokens } in rows {
        let source = bucket.source;
        let date = bucket.day;
        total += *tokens;
        if !source.estimate() {
            recorded_since = Some(recorded_since.map_or(date, |first: NaiveDate| first.min(date)));
        }
        extend_coverage(&mut coverage, source, &bucket.account, date);
        if range_days.is_some() && !(from..=today).contains(&date) {
            continue;
        }
        *providers.entry((source, NoDimension {})).or_default() += *tokens;
        *accounts
            .entry((
                source,
                Account {
                    account: bucket.account.clone(),
                },
            ))
            .or_default() += *tokens;
        *models
            .entry((
                source,
                Model {
                    model: bucket.model.clone(),
                },
            ))
            .or_default() += *tokens;
        *projects
            .entry((
                source,
                Project {
                    project: if source.estimate() && bucket.project.is_empty() {
                        "CoS chats (no project)".into()
                    } else {
                        bucket.project.clone()
                    },
                },
            ))
            .or_default() += *tokens;
        *days.entry((source, Date { day: date })).or_default() += *tokens;
    }
    total.estimated_halves = 0;
    Ok(Summary {
        range: range.into(),
        from,
        to: if range_days.is_some() {
            today
        } else {
            days.keys()
                .map(|(_, date)| date.day)
                .max()
                .unwrap_or(today)
                .max(today)
        },
        recorded_all_time: total.total(),
        recorded_since,
        providers: measures(providers),
        accounts: measures(accounts),
        models: measures(models),
        projects: measures(projects),
        days: measures(days),
        coverage: coverage_rows(coverage),
        claude_history: claude_history::Note::default(),
        report,
        progress,
        error,
    })
}

use super::{summary_task, Coverage, Measure, Source, Store, Summary, Tokens};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Format {
    Csv,
    Json,
}

impl Format {
    fn extension(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Json => "json",
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    dimension: &'static str,
    value: String,
    source: Source,
    provider: &'static str,
    estimate: bool,
    coverage_from: NaiveDate,
    coverage_to: NaiveDate,
    #[serde(flatten)]
    tokens: Tokens,
    total: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Export<'a> {
    from: NaiveDate,
    to: NaiveDate,
    last_scan: Option<DateTime<Utc>>,
    rows: Vec<Row>,
    coverage: &'a [Coverage],
}

impl<'a> From<&'a Summary> for Export<'a> {
    fn from(summary: &'a Summary) -> Self {
        let mut spans = BTreeMap::<_, (NaiveDate, NaiveDate)>::new();
        let mut accounts = BTreeMap::new();
        for row in &summary.coverage {
            let span = spans.entry(row.source).or_insert((row.first, row.last));
            *span = (span.0.min(row.first), span.1.max(row.last));
            accounts.insert((row.source, row.account.as_str()), (row.first, row.last));
        }
        let mut rows = Vec::new();
        let mut add = |dimension, value: String, source: Source, tokens: Tokens| {
            let (coverage_from, coverage_to) = if dimension == "account" {
                accounts[&(source, value.as_str())]
            } else {
                spans[&source]
            };
            rows.push(Row {
                dimension,
                value,
                source,
                provider: source.provider(),
                estimate: source.estimate(),
                coverage_from,
                coverage_to,
                tokens,
                total: tokens.precise_total(),
            });
        };
        for Measure { source, tokens, .. } in &summary.providers {
            add("provider", source.provider().into(), *source, *tokens);
        }
        for row in &summary.accounts {
            add(
                "account",
                row.dimension.account.clone(),
                row.source,
                row.tokens,
            );
        }
        for row in &summary.models {
            add("model", row.dimension.model.clone(), row.source, row.tokens);
        }
        for row in &summary.projects {
            add(
                "project",
                row.dimension.project.clone(),
                row.source,
                row.tokens,
            );
        }
        for row in &summary.days {
            add("day", row.dimension.day.to_string(), row.source, row.tokens);
        }
        Self {
            from: summary.from,
            to: summary.to,
            last_scan: summary.report.last_scan,
            rows,
            coverage: &summary.coverage,
        }
    }
}

fn csv_text(value: &str) -> String {
    let prefix = if value.starts_with(['\t', '\r', '\n'])
        || value
            .trim_start()
            .starts_with(['=', '+', '-', '@', '＝', '＋', '－', '＠'])
    {
        "'"
    } else {
        ""
    };
    format!("\"{prefix}{}\"", value.replace('"', "\"\""))
}

fn source_name(source: Source) -> &'static str {
    match source {
        Source::Claude => "claude",
        Source::Codex => "codex",
        Source::CosTool => "cosTool",
        Source::CosVisible => "cosVisible",
    }
}

impl Export<'_> {
    pub(super) fn write_csv(&self, mut out: impl Write) -> io::Result<()> {
        write!(out, "from,to,dimension,value,source,provider,estimate,coverageFrom,coverageTo,input,output,cacheRead,cacheWrite,reasoning,estimatedHalves,total\r\n")?;
        for row in &self.rows {
            let Tokens {
                input,
                output,
                cache_read,
                cache_write,
                reasoning,
                estimated_halves,
            } = row.tokens;
            write!(out, "{},{},{},{},{},{},{},{},{},{input},{output},{cache_read},{cache_write},{reasoning},{estimated_halves},{}\r\n",
                self.from, self.to, row.dimension, csv_text(&row.value), source_name(row.source),
                row.provider, row.estimate, row.coverage_from, row.coverage_to, row.total)?;
        }
        for row in self.coverage {
            write!(
                out,
                "{},{},coverage,{},{},{},{},{},{},,,,,,,\r\n",
                self.from,
                self.to,
                csv_text(&row.account),
                source_name(row.source),
                row.source.provider(),
                row.estimate,
                row.first,
                row.last
            )?;
        }
        Ok(())
    }
}

fn save(path: &Path, data: &Export<'_>, format: Format) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("The destination folder is unavailable."))?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    match format {
        Format::Csv => data.write_csv(&mut file)?,
        Format::Json => serde_json::to_writer_pretty(&mut file, data)?,
    }
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

#[tauri::command]
pub(crate) async fn usage_export(
    range: String,
    format: Format,
    window: tauri::WebviewWindow,
    store: tauri::State<'_, Arc<Store>>,
) -> Result<bool, String> {
    let summary = summary_task(range, &store);
    let owner = crate::picker::owner(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let summary = summary()?;
        if summary.report.last_scan.is_none() {
            return Err("Usage is still being read. Try again after the first scan.".into());
        }
        let extension = format.extension();
        let filename = format!(
            "agents-usage-{}-through-{}.{}",
            summary.from, summary.to, extension
        );
        let Some(path) = crate::picker::save(owner, &filename, extension)? else {
            return Ok(false);
        };
        if path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_none_or(|ext| !ext.eq_ignore_ascii_case(extension))
        {
            return Err(format!("Choose a destination ending in .{extension}."));
        }
        let path = export_path(&path)?;
        save(&path, &Export::from(&summary), format)
            .map_err(|error| format!("Could not save the export. {error}"))?;
        Ok(true)
    })
    .await
    .map_err(|error| error.to_string())?
}

fn export_path(path: &Path) -> Result<PathBuf, String> {
    let paths = super::Paths::local().map_err(|error| error.to_string())?;
    let orchestra = crate::activity::orchestra::orchestra_dir();
    let default_accounts = paths.home.join(".claude/orchestra/codex-accounts.json");
    let accounts = std::env::var_os("ORCHESTRA_CODEX_ACCOUNTS")
        .map(PathBuf::from)
        .unwrap_or_else(|| orchestra.join("codex-accounts.json"));
    let local = paths
        .ledger
        .parent()
        .and_then(Path::parent)
        .ok_or("The local app data folder is unavailable.")?;
    let mut roots = vec![
        paths.home.join(".claude"),
        paths.home.join(".codex"),
        paths.roaming.join("chat-on-steroids"),
        paths.roaming.join("chat-on-steroids-b"),
        local.join("V-Notch"),
        paths.ledger,
        orchestra,
    ];
    roots.extend(
        [
            "ORCHESTRA_CODEX_HOME",
            "ORCHESTRA_CODEX_SESSIONS",
            "ORCHESTRA_COS_DIR",
        ]
        .into_iter()
        .filter_map(std::env::var_os)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from),
    );
    for file in [&accounts, &default_accounts] {
        if let Ok(bytes) = fs::read(file) {
            let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
            if let Ok(rows) = serde_json::from_slice::<Vec<serde_json::Value>>(bytes) {
                roots.extend(
                    rows.iter()
                        .filter_map(|row| row["home"].as_str())
                        .map(|home| {
                            let home = PathBuf::from(home);
                            home.strip_prefix("~")
                                .map(|suffix| paths.home.join(suffix))
                                .unwrap_or(home)
                        }),
                );
            }
        }
    }
    destination(path, roots, [accounts, crate::snapshot::default_path()])
}

pub(super) fn destination(
    path: &Path,
    protected_dirs: impl IntoIterator<Item = PathBuf>,
    protected_files: impl IntoIterator<Item = PathBuf>,
) -> Result<PathBuf, String> {
    let name = path
        .file_name()
        .ok_or("The destination filename is unavailable.")?;
    if name.to_string_lossy().contains(':') {
        return Err("Choose a regular file for the export.".into());
    }
    let parent = fs::canonicalize(
        path.parent()
            .ok_or("The destination folder is unavailable.")?,
    )
    .map_err(|error| error.to_string())?;
    let target = parent.join(name);
    if protected_dirs
        .into_iter()
        .filter_map(|root| fs::canonicalize(root).ok())
        .any(|root| parent.starts_with(root))
        || fs::canonicalize(&target).ok().is_some_and(|target| {
            protected_files
                .into_iter()
                .filter_map(|file| fs::canonicalize(file).ok())
                .any(|file| target == file)
        })
    {
        return Err("Choose a destination outside the local data folders.".into());
    }
    Ok(target)
}

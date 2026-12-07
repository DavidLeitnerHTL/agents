use super::*;
use serde_json::json;
use std::io::Write;

fn log(second: u8, seconds: f64) -> Value {
    json!({
        "ts": format!("2026-01-02T10:00:{second:02}Z"), "title": "Check docs", "project": "Example",
        "provider": "chat", "model": "example-model", "exit": 0, "durationSec": seconds,
        "chatAccount": "B", "fallbackFrom": "codex"
    })
}

fn finished() -> Value {
    json!({
        "id": "chat-example", "endedAt": "2026-01-02T10:00:20Z", "title": "Check docs",
        "project": "Example", "dir": "/workspace/Example", "provider": "chat",
        "exit": 0, "durationSec": 5.0, "summary": "Reviewed the docs."
    })
}

#[test]
fn merges_the_matching_finish_once_and_keeps_distinct_runs() {
    let rows = merge(
        vec![
            Receipt::parse(&log(21, 40.0), "log1".into(), false).unwrap(),
            Receipt::parse(&log(25, 50.0), "log2".into(), false).unwrap(),
        ],
        [Receipt::parse(&finished(), "chat-example".into(), true).unwrap()],
    );
    assert_eq!(rows.len(), 2);
    let merged = rows.iter().find(|row| row.id == "chat-example").unwrap();
    assert_eq!(merged.summary.as_deref(), Some("Reviewed the docs."));
    assert_eq!(merged.folder.as_deref(), Some("/workspace/Example"));
    assert_eq!(merged.fallback_from.as_deref(), Some("codex"));
    assert_eq!(merged.account.as_deref(), Some("B"));
    assert_eq!(merged.duration_sec, Some(40.0));
    assert!(rows
        .iter()
        .find(|row| row.id == "log2")
        .unwrap()
        .summary
        .is_none());
}

#[test]
fn preserves_finished_worker_details_after_orchestra_prunes_them() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("orchestra");
    let done = source.join("workers/done");
    fs::create_dir_all(&done).unwrap();
    let worker = done.join("chat-example.json");
    fs::write(&worker, finished().to_string()).unwrap();
    let log_file = source.join("log.jsonl");
    fs::write(&log_file, log(21, 40.0).to_string()).unwrap();
    let archive = root.path().join("agents/workers.json");
    let mut index = Index::load(Some(&archive));
    index.refresh(&source, Some(&archive)).unwrap();
    assert_eq!(index.rows.len(), 1);
    assert!(index.log.is_empty());
    let receipt_id = index.rows[0].id.clone();
    writeln!(fs::OpenOptions::new().append(true).open(log_file).unwrap()).unwrap();
    fs::remove_file(worker).unwrap();
    let mut index = Index::load(Some(&archive));
    index.refresh(&source, Some(&archive)).unwrap();
    assert_eq!(index.rows.len(), 1);
    assert_eq!(index.rows[0].id, receipt_id);
    assert!(index.rows[0].log_id.as_deref().is_some_and(|id| id.starts_with("log:0:")));
    assert_eq!(index.rows[0].summary.as_deref(), Some("Reviewed the docs."));
    assert_eq!(index.rows[0].duration_sec, Some(40.0));
}

#[test]
fn receipt_list_pages_whole_groups_without_worker_summaries() {
    let worker = Receipt::parse(&finished(), "done:example".into(), true).unwrap();
    let rows = [
        worker.clone(),
        worker.clone(),
        Receipt { title: "Other task".into(), ..worker.clone() },
        worker,
    ];
    let (page, more) = receipt_page(rows.iter(), None, 1);
    assert_eq!(page.len(), 1);
    assert_eq!(page[0].len(), 2);
    assert!(more);
    assert!(page.iter().flatten().all(|row| row.summary.is_none()));
    let (page, more) = receipt_page(rows.iter(), None, 3);
    assert_eq!(page.iter().map(Vec::len).collect::<Vec<_>>(), [2, 1, 1]);
    assert!(!more);
}

#[test]
fn receipt_outcome_filter_preserves_day_and_outcome_boundaries() {
    let mut worker = Receipt::parse(&finished(), "done:example".into(), true).unwrap();
    worker.exit = 3;
    let rows = [
        worker.clone(),
        Receipt { exit: 0, ..worker.clone() },
        worker.clone(),
        Receipt { provider: "codex".into(), ..worker.clone() },
        Receipt { exit: 124, ..worker.clone() },
        Receipt { ended_at: worker.ended_at - Days::new(1), exit: 124, ..worker.clone() },
    ];
    let (failed, more) = receipt_page(rows.iter(), Some(ReceiptOutcome::Failed), 5);
    assert_eq!(failed.iter().map(Vec::len).collect::<Vec<_>>(), [1, 1, 1, 1, 1]);
    assert!(!more);
    let (completed, more) = receipt_page(rows.iter(), Some(ReceiptOutcome::Completed), 1);
    assert_eq!(completed.len(), 1);
    assert_eq!(completed[0][0].exit, 0);
    assert!(!more);
}

#[test]
fn routing_counts_reported_switches_and_uses_successful_run_durations() {
    let mut rows = vec![log(21, 40.0), log(24, 50.0), log(27, 150.0)];
    rows[0]["switchedFrom"] = json!(["A", "B"]);
    rows[1]["fallbackFrom"] = Value::Null;
    rows[2]["fallbackFrom"] = Value::Null;
    rows[2]["exit"] = json!(124);
    let rows: Vec<_> = rows
        .iter()
        .enumerate()
        .map(|(i, row)| Receipt::parse(row, i.to_string(), false).unwrap())
        .collect();
    let stats = routing(rows.iter());
    assert_eq!(stats.runs, 3);
    assert_eq!(stats.switches, 2);
    assert_eq!(stats.fallbacks, 1);
    assert_eq!(stats.groups[0].median_sec, Some(45.0));
    assert_eq!(stats.groups[0].completed, 2);
    assert_eq!(stats.groups[0].account.as_deref(), Some("B"));
}

#[test]
fn review_reads_staged_unstaged_and_new_files_without_touching_the_index() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path();
    let git = |args: &[&str]| {
        let result = std::process::Command::new("git")
            .current_dir(project)
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    };
    git(&["init", "-q"]);
    fs::write(project.join("notes and spaces.txt"), "First line\n").unwrap();
    git(&["add", "--", "notes and spaces.txt"]);
    fs::write(
        project.join("notes and spaces.txt"),
        "First line\nSecond line\n",
    )
    .unwrap();
    fs::write(project.join("new.txt"), "A new file\n").unwrap();
    fs::write(project.join("-"), "A file named with a dash\n").unwrap();
    git(&["config", "filter.example.clean", "false"]);
    git(&["config", "filter.example.required", "true"]);
    fs::write(
        project.join(".git/info/attributes"),
        "*.txt filter=example\n",
    )
    .unwrap();
    let index = project.join(".git/index");
    let before = fs::read(&index).unwrap();
    let modified = fs::metadata(&index).unwrap().modified().unwrap();
    let diff = diff::read(project).unwrap();
    assert!(!diff.truncated);
    assert_eq!(diff.files.len(), 4);
    assert_eq!(diff.files[0].name, "notes and spaces.txt");
    assert!(diff.files[0].patch.contains("+First line"));
    assert!(diff.files[1].patch.contains("+Second line"));
    assert_eq!(diff.files[2].name, "-");
    assert!(diff.files[2].patch.contains("+A file named with a dash"));
    assert_eq!(diff.files[3].name, "new.txt");
    assert!(diff.files[3].patch.contains("+A new file"));
    assert_eq!(fs::read(&index).unwrap(), before);
    assert_eq!(fs::metadata(index).unwrap().modified().unwrap(), modified);
}

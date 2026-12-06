use super::*;
use ledger::Bucket;

#[test]
fn export_destinations_protect_source_folders_and_individual_files() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    std::fs::create_dir(&source).unwrap();
    let snapshot = root.path().join("snapshot.json");
    std::fs::write(&snapshot, "{}").unwrap();
    let destination =
        |path: &std::path::Path| export::destination(path, [source.clone()], [snapshot.clone()]);
    assert!(destination(&source.join("report.json")).is_err());
    assert!(destination(&snapshot).is_err());
    assert!(destination(&root.path().join("report.json")).is_ok());
    assert!(destination(&root.path().join("report.json:other.json")).is_err());
}

#[test]
fn exports_aggregate_rows_with_coverage_and_estimate_status() {
    let today = NaiveDate::from_ymd_opt(2026, 1, 3).unwrap();
    let first = today - Days::new(1);
    let rows: Vec<_> = [first, today]
        .into_iter()
        .map(|day| Row {
            bucket: Bucket {
                day,
                source: Source::CosVisible,
                account: "B".into(),
                model: "test-model".into(),
                project: "=SUM(1,2)\"\nExample".into(),
            },
            tokens: Tokens {
                estimated_halves: 5,
                ..Tokens::default()
            },
        })
        .collect();
    let summary = summarize(&rows, "today", today, ScanReport::default(), None, None).unwrap();
    let data = export::Export::from(&summary);
    let json: serde_json::Value = serde_json::to_value(&data).unwrap();
    let provider = &json["rows"][0];
    assert_eq!(provider["source"], "cosVisible");
    assert_eq!(provider["estimate"], true);
    assert_eq!(provider["coverageFrom"], "2026-01-02");
    assert_eq!(provider["coverageTo"], "2026-01-03");
    assert_eq!(provider["total"], 2.5);
    assert_eq!(json["from"], "2026-01-03");
    assert_eq!(json["coverage"][0]["estimate"], true);
    let mut csv = Vec::new();
    data.write_csv(&mut csv).unwrap();
    let csv = String::from_utf8(csv).unwrap();
    assert!(csv.contains("\"'=SUM(1,2)\"\"\nExample\""));
    assert!(csv.contains("cosVisible,cos,true,2026-01-02,2026-01-03"));
}

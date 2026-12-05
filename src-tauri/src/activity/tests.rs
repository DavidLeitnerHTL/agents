use super::*;
use chrono::TimeZone;
use serde_json::json;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;

fn time(seconds: u32) -> Time {
    Utc.with_ymd_and_hms(2026, 1, 2, 9, 0, seconds).unwrap()
}

fn snapshot(state: &str, updated: u32, last_event: u32) -> Value {
    json!({"updatedAt": time(updated), "claude": [{
        "id": "test-session", "state": state, "title": "Example task",
        "project": "Example", "lastToolAt": time(last_event), "startedAt": time(0)
    }]})
}

#[test]
fn observes_distinct_waits_and_finishes_without_replaying_snapshots() {
    let mut history = History::default();
    assert!(history.snapshot(&snapshot("run", 1, 1)).is_empty());
    let first = history.snapshot(&snapshot("wait", 4, 2));
    assert_eq!(first[0].at, time(2));
    assert_eq!(history.snapshot(&snapshot("wait", 6, 5))[0].at, time(2));
    history.snapshot(&snapshot("idle", 8, 8));
    history.snapshot(&snapshot("wait", 10, 10));
    let events = history.events(day(time(10)));
    assert_eq!(
        events.iter().map(|e| e.kind).collect::<Vec<_>>(),
        [Kind::Waiting, Kind::Finished, Kind::Waiting]
    );
    assert!(!fresh(&snapshot("wait", 10, 10), time(56)));
}

#[test]
fn records_a_completed_claude_session_that_leaves_the_snapshot() {
    let mut history = History::default();
    history.snapshot(&snapshot("run", 4, 3));
    history.snapshot(
        &json!({"updatedAt": time(10), "claude": [], "claudeSpans": [
            {"id": "test-session", "from": time(0), "to": time(8)}
        ]}),
    );
    let events = history.events(day(time(10)));
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, Kind::Finished);
    assert_eq!(events[0].at, time(8));
    assert_eq!(events[0].project, "Example");
}

#[test]
fn imports_only_complete_log_lines_and_recovers_after_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("log.jsonl");
    let row = json!({"ts": time(4), "provider": "chat", "chatAccount": "B",
        "title": "Example task", "project": "Example", "durationSec": 5,
        "exit": 1, "fallbackFrom": "codex"});
    let mut history = History::default();
    let mut cursor = history::LogCursor::default();
    std::fs::write(&file, row.to_string()).unwrap();
    cursor.read(&file, &mut history).unwrap();
    assert!(history.events(day(time(4))).is_empty());
    writeln!(std::fs::OpenOptions::new()
        .append(true)
        .open(&file)
        .unwrap())
    .unwrap();
    cursor.read(&file, &mut history).unwrap();
    assert_eq!(history.events(day(time(4))).len(), 2);
    std::fs::write(&file, format!("{row}\n")).unwrap();
    cursor.read(&file, &mut history).unwrap();
    assert_eq!(history.events(day(time(4))).len(), 2);
    std::fs::write(
        &file,
        format!(
            "{}\n",
            json!({
                "ts": time(10), "provider": "chat", "title": "Example task",
                "project": "Example", "durationSec": 4, "exit": 0
            })
        ),
    )
    .unwrap();
    cursor.read(&file, &mut history).unwrap();
    assert_eq!(history.events(day(time(4))).len(), 3);
    assert!(history.failures(time(11)).is_empty());
}

#[test]
fn deduplicates_run_receipts_and_restores_scheduled_resets_after_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.json");
    let mut history = History::default();
    history.snapshot(
        &json!({"updatedAt": time(10), "agents": {"codexA": {"last": {
            "id": "codex-fixture", "title": "Example task", "project": "Example",
            "startedAt": time(1), "endedAt": time(9), "outcome": "failed"
        }}}}),
    );
    history.log(&json!({"ts": time(10), "provider": "codex", "account": "A",
        "title": "Example task", "project": "Example", "durationSec": 9, "exit": 1}));
    history.resets([("Codex A".into(), "Limit".into(), time(20))], time(10));
    history.save(&path).unwrap();
    let mut history = History::load(&path).unwrap();
    history.resets([], time(21));
    history.resets([], time(23));
    let events = history.events(day(time(20)));
    assert_eq!(
        events.iter().map(|e| e.kind).collect::<Vec<_>>(),
        [Kind::Reset, Kind::Failed]
    );
    assert_eq!(events[0].at, time(20));
    assert_eq!(history.failures(time(22)).len(), 1);
    history.save(&path).unwrap();
    assert_eq!(History::load(&path).unwrap().events(day(time(20))).len(), 2);
}

#[test]
fn cos_approval_is_the_current_turn_only_and_an_answer_clears_it() {
    let events = json!({"events": [
        {"seq": 5, "turnId": "old-turn", "time": 1000, "kind": "progress",
         "message": {"text": cos::APPROVAL_WAIT}},
        {"seq": 6, "turnId": "new-turn", "time": 2000, "kind": "progress",
         "message": {"text": cos::APPROVAL_WAIT}}
    ]});
    assert_eq!(
        cos::approval_since(&events, "new-turn"),
        Time::from_timestamp_millis(2000)
    );
    let mut answered = events;
    answered["events"].as_array_mut().unwrap().push(json!({
        "seq": 7, "turnId": "new-turn", "time": 3000, "kind": "progress",
        "message": {"text": cos::APPROVAL_ANSWERED}
    }));
    assert_eq!(cos::approval_since(&answered, "new-turn"), None);
    assert_eq!(cos::approval_since(&answered, "another-turn"), None);
}

#[test]
fn codex_uses_the_later_reset_when_two_windows_are_exhausted() {
    let snapshot = json!({"updatedAt": time(2), "limits": {"codexA": {
        "fiveHour": 100, "resetsAt": time(10), "week": 100, "weekResetsAt": time(20)
    }}});
    let (checks, _) = codex_checks(
        Some(&snapshot),
        &Value::Null,
        &Value::Null,
        &Value::Null,
        time(3),
    );
    assert_eq!(checks[0].until, Some(time(20)));
}

#[test]
fn cos_reads_the_profile_api_and_keeps_the_approval_time() {
    let dir = tempfile::tempdir().unwrap();
    let control = dir.path().join("control-api");
    std::fs::create_dir(&control).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::fs::write(
        control.join("endpoint.json"),
        json!({"port": port, "pid": 42}).to_string(),
    )
    .unwrap();
    std::fs::write(control.join("token"), "example-token").unwrap();
    let at = time(5);
    let server = std::thread::spawn(move || {
        let session = json!({"id": "test-chat", "title": "Example review", "activeTurnId": "test-turn",
            "updatedAt": at.timestamp_millis()});
        for (route, response) in [
            (
                "/v1/health",
                json!({"ok": true, "pid": 42, "actions": {"enabled": true}}),
            ),
            (
                "/v1/status",
                json!({"bridge": {"running": true, "paired": true, "present": true},
                "connection": {"state": "connected"}}),
            ),
            ("/v1/sessions?limit=50", json!({"sessions": [session]})),
            (
                "/v1/sessions/test-chat?live=1",
                json!({"live": {"activeTurnId": "test-turn"}}),
            ),
            (
                "/v1/sessions/test-chat/events?kinds=progress,chat_error&limit=100",
                json!({"events": [{"seq": 1, "turnId": "test-turn", "time": at.timestamp_millis(),
                    "kind": "progress", "message": {"text": cos::APPROVAL_WAIT}}]}),
            ),
        ] {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(2)))
                .unwrap();
            let mut reader = BufReader::new(&stream);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert_eq!(line.trim(), format!("GET {route} HTTP/1.1"));
            let headers = reader
                .lines()
                .map(Result::unwrap)
                .take_while(|line| !line.is_empty())
                .collect::<Vec<_>>();
            assert!(headers
                .iter()
                .any(|line| line == "Authorization: Bearer example-token"));
            let body = response.to_string();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    let profile = cos::Profile {
        name: "B",
        dir: dir.path().to_path_buf(),
        debug_port: None,
    };
    let result = cos::Sessions::default().poll(&profile, &[], &Value::Null, time(10));
    assert_eq!(result.check.status, "Connected");
    assert_eq!(result.needs.len(), 1);
    assert_eq!(result.needs[0].reason, "Waiting for tool approval");
    assert_eq!(result.needs[0].at, at);
    server.join().unwrap();
}

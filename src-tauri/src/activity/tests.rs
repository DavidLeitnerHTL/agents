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
    assert_eq!(serde_json::to_value(first[0].for_window()).unwrap()["active"], true);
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
fn successful_cos_fallback_clears_an_earlier_codex_failure() {
    let mut history = History::default();
    history.log(&json!({"ts": time(5), "provider": "codex", "account": "A",
        "title": "Example task", "project": "Example", "durationSec": 2, "exit": 1}));
    history.log(
        &json!({"ts": time(10), "provider": "chat", "chatAccount": "B",
        "title": "Example task", "project": "Example", "durationSec": 3, "exit": 0}),
    );
    assert_eq!(history.failures(time(11)).len(), 1);
    history.log(
        &json!({"ts": time(15), "provider": "chat", "chatAccount": "B",
        "title": "Example task", "project": "Example", "durationSec": 4, "exit": 0,
        "fallbackFrom": "codex"}),
    );
    assert!(history.failures(time(16)).is_empty());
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
    let provisional = history.failures(time(10));
    assert_eq!(provisional.len(), 1);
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
    assert!(!history.failures(time(22))[0].active);
    assert_eq!(history.failures(time(22))[0].id, provisional[0].id);
    assert_eq!(serde_json::to_value(history.failures(time(22))[0].for_window()).unwrap()["occurrence"],
        serde_json::to_value(provisional[0].for_window()).unwrap()["occurrence"]);
    history.save(&path).unwrap();
    assert_eq!(History::load(&path).unwrap().events(day(time(20))).len(), 2);
}

#[test]
fn findings_keep_their_occurrence_across_restarts_and_remain_in_history() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.json");
    let mut history = History::default();
    let open = |at| json!({"updatedAt": at, "supervisor": {"open": ["Check output"]}});
    let first = history.findings(Some(&open(time(1))), &[], time(1));
    assert!(!first[0].active);
    history.save(&path).unwrap();
    let mut history = History::load(&path).unwrap();
    assert!(history.findings(None, &[], time(2)).is_empty());
    let same = history.findings(Some(&open(time(3))), &[], time(3));
    assert_eq!(same[0].at, first[0].at);
    assert_eq!(history.events(day(time(3))).len(), 1);
    history.findings(Some(&json!({"supervisor": {"open": []}})), &[], time(4));
    let again = history.findings(Some(&open(time(5))), &[], time(5));
    assert_eq!(again[0].at, time(5));
    assert_eq!(history.events(day(time(5))).len(), 2);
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
fn cos_polls_only_status_endpoints_and_reads_session_metadata_incrementally() {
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
    let session_dir = dir.path().join("sessions/test-chat");
    std::fs::create_dir_all(&session_dir).unwrap();
    let meta = session_dir.join("meta.json");
    let mut session = json!({"id": "test-chat", "conversationId": "test-conversation", "title": "Example review", "activeTurnId": "test-turn",
        "updatedAt": at.timestamp_millis(), "approvalWaitingAt": at.timestamp_millis(),
        "finishTurn": {"turnId": "test-turn", "startedAt": time(3).timestamp_millis()},
        "errors": 1});
    std::fs::write(&meta, session.to_string()).unwrap();
    let error = json!({"seq": 1, "turnId": "test-turn", "time": time(7).timestamp_millis(),
        "kind": "chat_error", "blocking": true, "recoverable": false});
    let journal = session_dir.join("events.jsonl");
    let journal_bytes = format!("{error}\n{{\"incomplete\":");
    std::fs::write(&journal, &journal_bytes).unwrap();
    let server = std::thread::spawn(move || {
        let routes = [
            (
                "/v1/health",
                json!({"ok": true, "pid": 42, "startedAt": time(1), "actions": {"enabled": true}}),
            ),
            (
                "/v1/status",
                json!({"bridge": {"running": true, "paired": true, "present": true},
                "connection": {"state": "connected"}}),
            ),
        ];
        for (route, response) in routes.into_iter().cycle().take(12) {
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
    let mut sessions = cos::Sessions::default();
    let result = sessions.poll(&profile, &[], &Value::Null, time(10));
    assert_eq!(result.check.status, "Connected");
    assert_eq!(result.needs.len(), 1);
    assert_eq!(result.needs[0].reason, "Waiting for tool approval");
    assert_eq!(result.needs[0].at, at);
    assert!(result.needs[0].active);
    session["finishTurn"]["startedAt"] = json!(time(6).timestamp_millis());
    session["updatedAt"] = json!(time(7).timestamp_millis());
    session["approvalWaitingAt"] = Value::Null;
    std::fs::write(&meta, session.to_string()).unwrap();
    let result = sessions.poll(&profile, &[], &Value::Null, time(11));
    assert_eq!(result.needs[0].reason, "Chat error");
    assert_eq!(result.needs[0].at, time(7));
    assert!(result.needs[0].active);
    session["activeTurnId"] = json!("next-turn");
    session["finishTurn"] =
        json!({"turnId": "next-turn", "startedAt": time(12).timestamp_millis()});
    session["approvalWaitingAt"] = json!(at.timestamp_millis());
    std::fs::write(&meta, session.to_string()).unwrap();
    assert!(sessions
        .poll(&profile, &[], &Value::Null, time(13))
        .needs
        .is_empty());
    session["approvalWaitingAt"] = json!(time(14).timestamp_millis());
    std::fs::write(&meta, session.to_string()).unwrap();
    let state = dir.path().join("state");
    std::fs::create_dir(&state).unwrap();
    std::fs::write(
        state.join("blocked-chats.json"),
        json!({"version": 1, "entries": [
            {"conversationId": "test-conversation", "blockedAt": time(15).timestamp_millis()}
        ]})
        .to_string(),
    )
    .unwrap();
    assert!(sessions
        .poll(&profile, &[], &Value::Null, time(16))
        .needs
        .is_empty());
    session["activeTurnId"] = Value::Null;
    session["lastTurnEndAt"] = json!(time(16).timestamp_millis());
    session["lastTurnOutcome"] = json!("stalled");
    std::fs::write(&meta, session.to_string()).unwrap();
    let result = sessions.poll(&profile, &[], &Value::Null, time(17) + chrono::Duration::hours(13));
    assert_eq!(result.needs[0].reason, "Chat stalled");
    assert!(!result.needs[0].active);
    session["conversationId"] = json!("another-conversation");
    session["activeTurnId"] = json!("test-turn");
    session["finishTurn"] = json!({"turnId": "test-turn", "startedAt": time(6).timestamp_millis()});
    session["approvalWaitingAt"] = Value::Null;
    session["lastTurnEndAt"] = Value::Null;
    std::fs::write(&meta, session.to_string()).unwrap();
    let result = sessions.poll(&profile, &[], &Value::Null, time(18) + chrono::Duration::hours(25));
    assert_eq!(result.needs[0].reason, "Chat error");
    assert!(result.needs[0].active);
    assert_eq!(std::fs::read_to_string(journal).unwrap(), journal_bytes);
    server.join().unwrap();
}

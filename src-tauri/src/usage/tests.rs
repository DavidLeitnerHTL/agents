use super::*;
use serde_json::{json, Value};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

const TIME: &str = "2026-12-01T12:00:00Z";

fn fixture() -> (tempfile::TempDir, Paths) {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths {
        home: dir.path().join("home"),
        roaming: dir.path().join("roaming"),
        ledger: dir.path().join("local/usage"),
    };
    (dir, paths)
}

fn append(path: &Path, rows: &[Value]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut file = OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)
        .unwrap();
    for row in rows {
        writeln!(file, "{row}").unwrap();
    }
}

fn write(path: &Path, row: Value) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, row.to_string()).unwrap();
}

fn claude(id: &str, request: Option<&str>, model: &str, output: u64) -> Value {
    json!({"type":"assistant","timestamp":TIME,"cwd":"C:\\work\\Agents","requestId":request,
        "message":{"id":id,"model":model,"usage":{"input_tokens":10,"output_tokens":output,
        "cache_read_input_tokens":30,"cache_creation_input_tokens":5}}})
}

fn rollout(paths: &Paths, account: &str, name: &str) -> std::path::PathBuf {
    let accounts = paths.home.join(".claude/orchestra/codex-accounts.json");
    write(
        &accounts,
        json!([
            {"name":"A","home":paths.home.join("slot-a")},
            {"name":"B","home":paths.home.join("slot-b")}
        ]),
    );
    paths.home.join(format!("slot-{account}/{name}"))
}

fn meta(id: &str) -> Value {
    json!({"type":"session_meta","timestamp":TIME,"payload":{"id":id,"cwd":"C:\\work\\Agents"}})
}

fn context(turn: &str, model: &str) -> Value {
    json!({"type":"turn_context","timestamp":TIME,"payload":{"turn_id":turn,"model":model}})
}

fn count(input: u64, cached: u64, output: u64, reasoning: u64) -> Value {
    json!({"type":"event_msg","timestamp":TIME,"payload":{"type":"token_count","info":{"total_token_usage":{
        "input_tokens":input,"cached_input_tokens":cached,"output_tokens":output,
        "reasoning_output_tokens":reasoning,"total_tokens":input+output}}}})
}

#[test]
fn claude_streams_and_copies_reconcile_requestless_rows() {
    let (_dir, paths) = fixture();
    let root = paths.home.join(".claude/projects/project");
    append(
        &root.join("session.jsonl"),
        &[
            claude("m", Some("r"), "opus", 1),
            claude("m", Some("r"), "opus", 8),
            claude("synthetic", None, "<synthetic>", 100),
        ],
    );
    append(
        &root.join("subagents/agent.jsonl"),
        &[
            claude("m", None, "opus", 12),
            claude("m", Some("other-request"), "opus", 7),
            claude("only-requestless", None, "sonnet", 3),
        ],
    );
    let result = scan(&paths, |_| {}).unwrap();
    let totals = result.totals(Source::Claude);
    assert_eq!(totals.total(), 157);
    assert_eq!(totals.output, 22);
    assert_eq!(totals.cache_read, 90);
    assert_eq!(totals.cache_write, 15);
}

#[test]
fn incremental_append_updates_a_stream_and_survives_deleted_or_replaced_files() {
    let (_dir, paths) = fixture();
    let file = paths.home.join(".claude/projects/test/one.jsonl");
    let first = claude("m", Some("r"), "opus", 1);
    append(&file, &[first.clone()]);
    assert_eq!(
        scan(&paths, |_| {}).unwrap().totals(Source::Claude).total(),
        46
    );
    let new = claude("m2", None, "opus", 5).to_string();
    let split = new.len() / 2;
    let mut writer = OpenOptions::new().append(true).open(&file).unwrap();
    writer.write_all(&new.as_bytes()[..split]).unwrap();
    assert_eq!(
        scan(&paths, |_| {}).unwrap().totals(Source::Claude).total(),
        46
    );
    writeln!(writer, "{}", &new[split..]).unwrap();
    drop(writer);
    append(&file, &[claude("m", Some("r"), "opus", 8)]);
    let mut progress = Vec::new();
    let scan2 = scan(&paths, |p| progress.push(p)).unwrap();
    assert_eq!(scan2.totals(Source::Claude).total(), 103);
    assert!(progress.last().unwrap().bytes_total < fs::metadata(&file).unwrap().len());
    fs::remove_file(&file).unwrap();
    assert_eq!(
        scan(&paths, |_| {}).unwrap().totals(Source::Claude).total(),
        103
    );
    append(&file, &[first]);
    assert_eq!(
        scan(&paths, |_| {}).unwrap().totals(Source::Claude).total(),
        103
    );
}

#[test]
fn codex_reads_the_default_home_without_configured_slots() {
    let (_dir, paths) = fixture();
    append(
        &paths.home.join(".codex/sessions/rollout-one.jsonl"),
        &[meta("thread"), count(100, 40, 20, 5)],
    );
    let result = scan(&paths, |_| {}).unwrap();
    assert_eq!(result.totals(Source::Codex).total(), 120);
    assert_eq!(result.rows[0].bucket.account, "");
}

#[test]
fn codex_fork_skips_the_prefix_before_the_last_shared_checkpoint() {
    let (_dir, paths) = fixture();
    let shared = count(100, 20, 30, 0);
    append(
        &rollout(&paths, "a", "sessions/rollout-parent.jsonl"),
        &[meta("parent"), context("shared", "sol"), shared.clone()],
    );
    let mut child = meta("child");
    child["payload"]["forked_from_id"] = json!("parent");
    let child_rows = [
        child,
        context("shared", "sol"),
        count(30, 0, 5, 0),
        shared,
        context("child", "astra"),
        count(160, 40, 40, 2),
    ];
    append(
        &rollout(&paths, "a", "sessions/rollout-child.jsonl"),
        &child_rows,
    );
    append(
        &rollout(&paths, "a", "archived_sessions/rollout-truncated-copy.jsonl"),
        &child_rows[..4],
    );
    assert_eq!(
        scan(&paths, |_| {}).unwrap().totals(Source::Codex).total(),
        200
    );
}

#[test]
fn codex_cumulative_deltas_skip_rate_limits_and_copied_threads() {
    let (_dir, paths) = fixture();
    let file = rollout(&paths, "a", "sessions/rollout-one.jsonl");
    let rows = [
        meta("thread"),
        context("first", "sol"),
        count(100, 40, 20, 5),
        json!({"type":"event_msg","payload":{"type":"token_count","info":null}}),
        count(100, 40, 20, 5),
        context("second", "astra"),
        count(150, 70, 42, 12),
    ];
    append(&file, &rows);
    append(
        &rollout(&paths, "b", "sessions-replaced-1/rollout-copy.jsonl"),
        &rows,
    );
    let totals = scan(&paths, |_| {}).unwrap().totals(Source::Codex);
    assert_eq!(totals.total(), 192);
    assert_eq!(totals.input, 80);
    assert_eq!(totals.cache_read, 70);
    assert_eq!(totals.output, 30);
    assert_eq!(totals.reasoning, 12);
    append(&file, &[count(180, 90, 50, 15)]);
    assert_eq!(
        scan(&paths, |_| {}).unwrap().totals(Source::Codex).total(),
        230
    );
}

#[test]
fn codex_replacement_with_fewer_checkpoints_counts_only_new_usage() {
    let (_dir, paths) = fixture();
    let file = rollout(&paths, "a", "sessions/rollout-one.jsonl");
    append(
        &file,
        &[
            meta("id"),
            context("turn", "sol"),
            count(100, 40, 20, 5),
            count(200, 80, 40, 10),
        ],
    );
    assert_eq!(
        scan(&paths, |_| {}).unwrap().totals(Source::Codex).total(),
        240
    );
    fs::remove_file(&file).unwrap();
    append(
        &file,
        &[meta("id"), context("turn", "sol"), count(300, 120, 60, 15)],
    );
    assert_eq!(
        scan(&paths, |_| {}).unwrap().totals(Source::Codex).total(),
        360
    );
}

#[test]
fn codex_forks_strip_inherited_history_and_wait_for_missing_parent() {
    let (_dir, paths) = fixture();
    let file = rollout(&paths, "a", "sessions/rollout-child.jsonl");
    let mut child = meta("child");
    child["payload"]["forked_from_id"] = json!("parent");
    let shared = count(100, 20, 30, 0);
    append(
        &file,
        &[
            child,
            context("shared", "sol"),
            shared.clone(),
            context("child", "astra"),
            count(160, 40, 40, 2),
        ],
    );
    let pending = scan(&paths, |_| {}).unwrap();
    assert_eq!(pending.totals(Source::Codex).total(), 0);
    assert_eq!(pending.unresolved_lineage, 1);
    append(
        &rollout(&paths, "a", "archived_sessions/rollout-parent.jsonl"),
        &[meta("parent"), context("shared", "sol"), shared],
    );
    let resolved = scan(&paths, |_| {}).unwrap();
    assert_eq!(resolved.totals(Source::Codex).total(), 200);
    assert_eq!(resolved.unresolved_lineage, 0);
}

#[test]
fn codex_honors_the_subagent_history_boundary_and_reset_counters() {
    let (_dir, paths) = fixture();
    let file = rollout(&paths, "a", "sessions/rollout-child.jsonl");
    let mut child = meta("child");
    child["payload"]["parent_thread_id"] = json!("missing-parent");
    child["payload"]["subagent_history_start_ordinal"] = json!(3);
    append(
        &file,
        &[
            child,
            context("shared", "sol"),
            count(100, 20, 30, 0),
            context("child", "astra"),
            count(20, 5, 6, 2),
        ],
    );
    let result = scan(&paths, |_| {}).unwrap();
    assert_eq!(result.totals(Source::Codex).total(), 26);
    assert_eq!(result.unresolved_lineage, 0);
}

#[test]
fn cos_is_an_estimate_and_visible_chat_is_counted_once() {
    let (_dir, paths) = fixture();
    let root = paths.roaming.join("chat-on-steroids");
    let cache = root.join("state/usage-cache.json");
    write(
        &cache,
        json!({"rows":[{"id":"tool","days":[["2026-12-01",[
        {"model":"gpt-6-2","tokens":140}]]]}]}),
    );
    let chat = json!({"kind":"user_message","conversationId":"c","messageId":"m","time":TIME,
        "message":{"text":"eight123"},"resolvedModel":"gpt-6-2"});
    let final_answer = json!({"kind":"assistant_message","messageId":"answer","time":TIME,
        "final":true,"message":{"text":"four"}});
    for session in ["chat", "copy", "tool"] {
        let dir = root.join("sessions").join(session);
        let conversation = if session == "tool" {
            "tool-conversation"
        } else {
            "c"
        };
        write(
            &dir.join("meta.json"),
            json!({"id":session,"conversationId":conversation}),
        );
        let mut user = chat.clone();
        user["conversationId"] = json!(conversation);
        write(&dir.join("messages/one.json"), user);
        write(&dir.join("messages/two.json"), final_answer.clone());
    }
    let result = scan(&paths, |_| {}).unwrap();
    assert_eq!(result.totals(Source::CosTool).total(), 140);
    assert_eq!(result.totals(Source::CosVisible).total(), 3);
    assert!(Source::CosTool.estimate() && Source::CosVisible.estimate());
    assert!(!Source::Claude.estimate() && !Source::Codex.estimate());
    write(
        &cache,
        json!({"rows":[{"id":"tool","days":[["2026-12-01",[
        {"model":"updated-model","tokens":140.5}]]]}]}),
    );
    assert_eq!(
        scan(&paths, |_| {})
            .unwrap()
            .totals(Source::CosTool)
            .precise_total(),
        140.5
    );
    fs::remove_file(cache).unwrap();
    assert_eq!(
        scan(&paths, |_| {})
            .unwrap()
            .totals(Source::CosTool)
            .precise_total(),
        140.5
    );
}

#[test]
fn cos_backfills_projects_from_exact_receipts_and_session_folders() {
    let (_dir, paths) = fixture();
    let root = paths.roaming.join("chat-on-steroids");
    let cache = root.join("state/usage-cache.json");
    write(
        &cache,
        json!({"rows":[
            {"id":"tool","days":[["2026-12-01",[{"model":"gpt","tokens":140}]]]},
            {"id":"opening","days":[["2026-12-01",[{"model":"gpt","tokens":20}]]]},
            {"id":"unmatched","days":[["2026-12-01",[{"model":"gpt","tokens":15}]]]}
        ]}),
    );
    let meta = root.join("sessions/chat/meta.json");
    write(&meta, json!({}));
    write(
        &root.join("sessions/chat/messages/one.json"),
        json!({
            "kind":"user_message","messageId":"m","time":TIME,"message":{"text":"eight123"}
        }),
    );
    let before = scan(&paths, |_| {}).unwrap();
    assert!(before.rows.iter().all(|row| row.bucket.project.is_empty()));
    // Simulate the ledger saved by a version without the CoS session index.
    let mut old = Ledger::load(&paths.ledger).unwrap();
    old.cos_tool_sessions.clear();
    old.save(&paths.ledger).unwrap();

    let archive = paths.ledger.parent().unwrap().join("runs/workers.json");
    write(
        &archive,
        json!({
            "matched":{"provider":"chat","account":"A","sessionId":"tool","folder":paths.home.join("Agents")},
            "wrong-profile":{"provider":"chat","account":"B","sessionId":"unmatched","folder":paths.home.join("Other")},
            "wrong-id":{"provider":"chat","account":"A","sessionId":"another","folder":paths.home.join("Other")}
        }),
    );
    write(
        &meta,
        json!({"cwd":"","origin":{"cwd":paths.home.join("Dashboard")}}),
    );
    let index = paths.ledger.parent().unwrap().join("projects/index.sqlite");
    fs::create_dir_all(index.parent().unwrap()).unwrap();
    let db = rusqlite::Connection::open(index).unwrap();
    db.execute_batch("CREATE TABLE project_hints (session TEXT, folder TEXT);")
        .unwrap();
    for (session, folder) in [
        ("cos:A:opening", "FromPrompt"),
        ("cos:A:unmatched", "AmbiguousOne"),
        ("cos:A:unmatched", "AmbiguousTwo"),
    ] {
        db.execute(
            "INSERT INTO project_hints VALUES (?1, ?2)",
            (session, paths.home.join(folder).to_string_lossy().as_ref()),
        )
        .unwrap();
    }
    let after = scan(&paths, |_| {}).unwrap();
    let totals: BTreeMap<_, _> = after
        .rows
        .iter()
        .map(|row| (row.bucket.project.as_str(), row.tokens.total()))
        .collect();
    assert_eq!(
        totals,
        BTreeMap::from([("", 15), ("Agents", 140), ("Dashboard", 2), ("FromPrompt", 20)])
    );

    fs::remove_file(cache).unwrap();
    fs::remove_file(archive).unwrap();
    let persisted = scan(&paths, |_| {}).unwrap();
    for (name, total) in totals {
        assert!(persisted
            .rows
            .iter()
            .any(|row| row.bucket.project == name && row.tokens.total() == total));
    }
}

#[test]
fn selected_range_filters_every_dimension_and_keeps_recorded_lifetime_usage() {
    let today = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
    let make = |age, source: Source, input, estimated_halves| Row {
        bucket: ledger::Bucket {
            source,
            day: today - Days::new(age),
            model: age.to_string(),
            account: age.to_string(),
            project: String::new(),
        },
        tokens: Tokens {
            input,
            estimated_halves,
            ..Tokens::default()
        },
    };
    let rows = [
        make(0, Source::Codex, 40, 0),
        make(6, Source::CosTool, 0, 141),
        make(29, Source::Claude, 20, 0),
        make(30, Source::Claude, 99, 0),
    ];
    for (range, count, recorded, estimate) in [
        ("today", 1, 40.0, 0.0),
        ("7d", 2, 40.0, 70.5),
        ("30d", 3, 60.0, 70.5),
        ("all", 4, 159.0, 70.5),
    ] {
        let data = summarize(&rows, range, today, ScanReport::default(), None, None).unwrap();
        assert_eq!(data.range, range);
        assert_eq!(data.recorded_all_time, 159);
        assert_eq!(data.recorded_since, Some(today - Days::new(30)));
        assert_eq!(data.accounts.len(), count);
        assert_eq!(data.models.len(), count);
        assert_eq!(data.days.len(), count);
        assert_eq!(
            data.providers
                .iter()
                .filter(|row| !row.estimate)
                .map(|row| row.total)
                .sum::<f64>(),
            recorded
        );
        assert_eq!(
            data.providers
                .iter()
                .filter(|row| row.estimate)
                .map(|row| row.total)
                .sum::<f64>(),
            estimate
        );
        assert_eq!(
            data.projects.iter().map(|row| row.total).sum::<f64>(),
            recorded + estimate
        );
        assert_eq!(
            data.projects
                .iter()
                .find(|row| row.estimate)
                .map(|row| row.dimension.project.as_str()),
            (estimate > 0.0).then_some("CoS chats (no project)")
        );
    }
}

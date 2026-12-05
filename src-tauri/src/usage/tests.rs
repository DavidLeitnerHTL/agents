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

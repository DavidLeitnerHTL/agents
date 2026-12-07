use super::{cos_project_hints, desk, index::Index, sources, Provider};
use serde_json::json;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

fn lines(path: &Path, rows: &[serde_json::Value]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    for row in rows {
        writeln!(file, "{row}").unwrap();
    }
}

#[test]
fn title_context_keeps_the_first_prompt_beside_a_claude_session_title() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("session.jsonl");
    let id = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
    let prompt = "Working directory: D:/Work/Workshop\n\n# Task: Compare hinge designs.\nUse the latest draft.";
    lines(
        &file,
        &[
            json!({"type":"user","sessionId":id,"uuid":"p1","timestamp":"2026-01-01T10:00:00Z",
            "message":{"content":prompt}}),
            json!({"type":"custom-title","sessionId":id,"customTitle":"Hinge design review"}),
            json!({"type":"user","sessionId":id,"uuid":"p2","timestamp":"2026-01-01T10:01:00Z",
            "message":{"content":"Check one more design."}}),
        ],
    );
    let mut index = Index::writer(&temp.path().join("index.sqlite")).unwrap();
    index.import(&sources::Job::claude(file, None)).unwrap();
    let hit = index.search("hinge designs").unwrap().remove(0);
    let title = hit.session.title_info.unwrap();
    assert_eq!(title.session_title.as_deref(), Some("Hinge design review"));
    assert_eq!(title.prompt.as_deref(), Some(prompt));
}

#[test]
fn title_context_bounds_large_prompts_without_changing_the_indexed_message() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("session.jsonl");
    let prompt = format!("Check the hinges.\n{}\nFinal calibration.", "é".repeat(12_000));
    lines(
        &file,
        &[json!({"type":"user","sessionId":"aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
            "uuid":"prompt","message":{"content":prompt}})],
    );
    let mut index = Index::writer(&temp.path().join("index.sqlite")).unwrap();
    index.import(&sources::Job::claude(file, None)).unwrap();
    let hit = index.search("final calibration").unwrap().remove(0);
    let preview = hit.session.title_info.unwrap().prompt.unwrap();
    assert!(preview.starts_with("Check the hinges.\n"));
    assert!(preview.ends_with('\u{2026}'));
    assert!(preview.chars().count() <= 4_096);
    assert_eq!(index.search("final calibration").unwrap().len(), 1);
}

#[test]
fn cos_title_context_uses_the_worker_link_and_ignores_generated_meta_titles() {
    let temp = tempfile::tempdir().unwrap();
    let meta = temp.path().join("meta.json");
    let message = temp.path().join("message.json");
    let id = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
    let raw =
        json!({"id":id,"title":"Arbeitsordner: D:/Work/Models/par…","titleSource":"fallback"});
    let prompt = "Arbeitsordner: D:/Work/Models/parrot\n# Task: Check the parrot mesh.";
    fs::write(&meta, raw.to_string()).unwrap();
    fs::write(
        &message,
        json!({"kind":"user_message","messageId":"m1","message":{"text":prompt}}).to_string(),
    )
    .unwrap();
    let mut session = sources::cos_session(&raw, &meta, "B", "", "");
    session.worker_title = Some("Parrot figure v14".into());
    let mut index = Index::writer(&temp.path().join("index.sqlite")).unwrap();
    index
        .import(&sources::Job {
            path: meta.clone(),
            kind: sources::Kind::CosMeta(session.clone()),
        })
        .unwrap();
    index
        .import(&sources::Job::cos(message, &session, false))
        .unwrap();
    let unlinked = sources::cos_session(&raw, &meta, "B", "", "");
    index
        .import(&sources::Job {
            path: meta,
            kind: sources::Kind::CosMeta(unlinked),
        })
        .unwrap();
    let title = index
        .search("parrot mesh")
        .unwrap()
        .remove(0)
        .session
        .title_info
        .unwrap();
    assert_eq!(title.worker_title.as_deref(), Some("Parrot figure v14"));
    assert_eq!(title.session_title, None);
    assert_eq!(title.prompt.as_deref(), Some(prompt));
}

#[test]
fn search_imports_appends_rewrites_and_deletes_across_restarts() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("index.sqlite");
    let file = temp.path().join("session.jsonl");
    let claude = |id: &str, body: &str| {
        json!({
            "type":"assistant", "sessionId":"aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
            "cwd":temp.path(), "uuid":id, "message":{"id":id,"role":"assistant",
            "content":[{"type":"thinking","thinking":"private reasoning"},
                       {"type":"text","text":body}]}
        })
    };
    lines(
        &file,
        &[claude("first", "Restore the transactional checkpoint")],
    );
    let job = sources::Job::claude(file.clone(), None);
    {
        let mut index = Index::writer(&db).unwrap();
        assert!(index.import(&job).unwrap());
        assert!(!index.import(&job).unwrap());
        assert_eq!(index.search("transactional checkp").unwrap().len(), 1);
        assert!(index.search("private reasoning").unwrap().is_empty());
        assert!(index.search(r#"" OR *"#).unwrap().is_empty());
    }
    let mut index = Index::writer(&db).unwrap();
    lines(&file, &[claude("next", "A different checkpoint")]);
    assert!(index.import(&job).unwrap());
    assert_eq!(index.search("checkpoint").unwrap().len(), 2);
    fs::write(&file, "").unwrap();
    lines(&file, &[claude("first", "Replacement answer")]);
    index.import(&job).unwrap();
    assert!(index.search("checkpoint").unwrap().is_empty());
    assert_eq!(index.search("replacement").unwrap().len(), 1);
    fs::remove_file(file).unwrap();
    index.prune(&Default::default()).unwrap();
    assert!(index.search("replacement").unwrap().is_empty());
}

#[test]
fn codex_keeps_the_first_metadata_and_excludes_bootstrap_and_tool_output() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("rollout.jsonl");
    let home = temp.path().join("slot");
    lines(
        &file,
        &[
            json!({"type":"session_meta","payload":{"id":"aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa","cwd":temp.path()}}),
            json!({"type":"session_meta","payload":{"id":"bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb","cwd":"Other"}}),
            json!({"type":"response_item","payload":{"id":"a","type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>bootstrap</environment_context>"}]}}),
            json!({"type":"response_item","payload":{"id":"b","type":"function_call_output","output":"bootstrap"}}),
            json!({"type":"response_item","payload":{"id":"c","type":"message","role":"assistant","content":[{"type":"output_text","text":"Indexed answer"}]}}),
        ],
    );
    let mut index = Index::writer(&temp.path().join("index.sqlite")).unwrap();
    index
        .import(&sources::Job::codex(file, "B", home, false))
        .unwrap();
    assert!(index.search("bootstrap").unwrap().is_empty());
    let hit = index.search("indexed").unwrap().remove(0);
    assert_eq!(hit.session.provider, Provider::Codex);
    assert_eq!(hit.session.account, "B");
    assert_eq!(hit.session.id, "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa");
    assert_eq!(hit.session.folder, temp.path().to_str().unwrap());
}

#[test]
fn cos_keeps_canonical_final_text_and_its_profile_and_updates_on_replace() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("project");
    let meta = temp.path().join("meta.json");
    let file = temp.path().join("message.json");
    let raw = json!({
        "id":"aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa","title":"Status",
        "conversationId":"bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb",
        "updatedAt":100, "origin":{"cwd":folder}
    });
    let session = sources::cos_session(&raw, &meta, "B", "", "");
    let job = sources::Job::cos(file.clone(), &session, false);
    let mut index = Index::writer(&temp.path().join("index.sqlite")).unwrap();
    fs::write(&meta, raw.to_string()).unwrap();
    index
        .import(&sources::Job {
            path: meta,
            kind: sources::Kind::CosMeta(session),
        })
        .unwrap();
    let save =
        |state: &str, text: &str| {
            fs::write(&file, json!({
        "kind":"assistant_message","state":state,"messageId":"m1","message":{"text":text}
    }).to_string()).unwrap()
        };
    save("streaming", "Temporary draft");
    index.import(&job).unwrap();
    assert!(index.search("temporary").unwrap().is_empty());
    save("final", "Published answer");
    index.import(&job).unwrap();
    let hit = index.search("published").unwrap().remove(0);
    assert_eq!(hit.session.account, "B");
    assert_eq!(hit.session.folder, folder.to_str().unwrap());
    let other = temp.path().join("other.json");
    fs::write(&other, json!({
        "kind":"assistant_message","state":"final","messageId":"m2",
        "message":{"text":"Another message"}
    }).to_string()).unwrap();
    index.import(&sources::Job::cos(other, &hit.session, false)).unwrap();
    save("final", "Revised answer with more text");
    index.import(&job).unwrap();
    assert!(index.search("published").unwrap().is_empty());
    let revised = index.search("revis").unwrap().remove(0);
    assert_eq!(revised.id, hit.id);
    assert!(revised.message_key.contains('\0'));
    assert_eq!(
        index.passages(&revised.session.key, Some(revised.id), Some(&revised.message_key), Some("revis")).unwrap().len(),
        2
    );
}

#[test]
fn reading_a_copied_codex_session_shows_each_message_once() {
    let temp = tempfile::tempdir().unwrap();
    let original = temp.path().join("original.jsonl");
    let copy = temp.path().join("copy.jsonl");
    lines(&original, &[
        json!({"type":"session_meta","payload":{"id":"aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa","cwd":temp.path()}}),
        json!({"type":"response_item","payload":{"id":"a","type":"message","role":"assistant","content":[{"type":"output_text","text":"Unique answer"}]}}),
    ]);
    fs::copy(&original, &copy).unwrap();
    let mut index = Index::writer(&temp.path().join("index.sqlite")).unwrap();
    index.import(&sources::Job::codex(original, "A", temp.path().into(), false)).unwrap();
    index.import(&sources::Job::codex(copy, "A", temp.path().into(), true)).unwrap();
    let hits = index.search("unique").unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(index.passages(&hits[0].session.key, Some(hits[0].id), Some(&hits[0].message_key), Some("unique")).unwrap().len(), 1);
}

#[test]
fn cos_shards_override_legacy_messages_even_when_the_match_is_only_in_the_old_text() {
    let temp = tempfile::tempdir().unwrap();
    let meta = temp.path().join("meta.json");
    let legacy = temp.path().join("messages.json");
    let shard = temp.path().join("message.json");
    let raw = json!({"id":"aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"});
    let session = sources::cos_session(&raw, &meta, "A", "", "");
    let mut index = Index::writer(&temp.path().join("index.sqlite")).unwrap();
    fs::write(&meta, raw.to_string()).unwrap();
    index
        .import(&sources::Job {
            path: meta,
            kind: sources::Kind::CosMeta(session.clone()),
        })
        .unwrap();
    let answer = |state: &str, body: &str| {
        json!({
            "kind":"assistant_message","state":state,"messageId":"m1","message":{"text":body}
        })
    };
    fs::write(
        &legacy,
        json!({"assistant_message\u{0}m1":answer("final", "Obsolete answer")}).to_string(),
    )
    .unwrap();
    index
        .import(&sources::Job::cos(legacy, &session, true))
        .unwrap();
    assert_eq!(index.search("obsolete").unwrap().len(), 1);
    fs::write(&shard, answer("final", "Corrected answer").to_string()).unwrap();
    let job = sources::Job::cos(shard.clone(), &session, false);
    index.import(&job).unwrap();
    assert!(index.search("obsolete").unwrap().is_empty());
    assert_eq!(index.search("corrected").unwrap().len(), 1);
    assert_eq!(index.passages(&session.key, None, None, None).unwrap().len(), 1);
    fs::write(&shard, answer("streaming", "Temporary draft").to_string()).unwrap();
    index.import(&job).unwrap();
    assert!(index.passages(&session.key, None, None, None).unwrap().is_empty());
}

#[test]
fn cos_uses_the_recorded_orchestra_opening_when_the_worker_receipt_is_gone() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("Project. Example");
    let meta = temp.path().join("meta.json");
    let file = temp.path().join("message.json");
    let db = temp.path().join("index.sqlite");
    let mut index = Index::writer(&db).unwrap();
    let raw = json!({"id":"aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa","title":"Status"});
    let session = sources::cos_session(&raw, &meta, "A", "", "");
    let job = sources::Job::cos(file.clone(), &session, false);
    fs::write(&meta, raw.to_string()).unwrap();
    index
        .import(&sources::Job {
            path: meta,
            kind: sources::Kind::CosMeta(session.clone()),
        })
        .unwrap();
    let save = |text: &str| {
        fs::write(
            &file,
            json!({
                "kind":"user_message","messageId":"m1","message":{"text":text}
            })
            .to_string(),
        )
        .unwrap();
    };
    save(&format!(
        "Workspace tools are available.\n\nArbeitsordner: {}. Nutze für Shell-Befehle immer dieses workdir und für Dateien absolute Pfade.\n\nCheck the sample.",
        folder.display()
    ));
    index.import(&job).unwrap();
    let hit = index.search("sample").unwrap().remove(0);
    assert_eq!(hit.session.folder, folder.to_str().unwrap());
    assert_eq!(
        cos_project_hints(&db).unwrap(),
        vec![(session.key.clone(), folder.to_string_lossy().into_owned())]
    );
    assert_eq!(
        index.session(&session.key).unwrap().unwrap().folder,
        hit.session.folder
    );
    let desk =
        serde_json::to_value(desk::load(&index, temp.path(), None, None, &[]).unwrap()).unwrap();
    assert_eq!(desk["selected"], folder.to_str().unwrap());
    save("Check a different sample.");
    index.import(&job).unwrap();
    assert!(cos_project_hints(&db).unwrap().is_empty());
    assert!(index
        .session(&session.key)
        .unwrap()
        .unwrap()
        .folder
        .is_empty());
}

#[test]
fn handoffs_prefer_the_explicit_project_and_require_an_unambiguous_name() {
    let agents = r"C:\Work\Agents";
    let other = r"D:\Other\Agents";
    assert_eq!(
        desk::handoff_folder(
            "notes.md",
            "# Notes\n- Repo `C:\\Work\\Agents` (main)\n",
            &[agents, other]
        ),
        Some(agents.into())
    );
    assert_eq!(
        desk::handoff_folder("agents-2026-01-30.md", "", &[agents, other]),
        None
    );
    assert_eq!(
        desk::handoff_folder("agents-2026-01-30.md", "", &[agents]),
        Some(agents.into())
    );
}

#[test]
fn desk_keeps_pins_for_the_selected_folder_and_preserves_a_missing_items_title() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("Example");
    let project = project.to_str().unwrap();
    let db = temp.path().join("index.sqlite");
    let file = temp.path().join("claude.jsonl");
    lines(
        &file,
        &[json!({"type":"user","uuid":"q","cwd":project,
        "sessionId":"aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
        "message":{"content":"Summarize the project"}})],
    );
    let key = "claude::aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
    {
        let mut index = Index::writer(&db).unwrap();
        index
            .import(&sources::Job::claude(file.clone(), None))
            .unwrap();
        index
            .pin(
                &super::folder_key(project),
                "session",
                key,
                "Summarize the project",
                true,
            )
            .unwrap();
    }
    let index = Index::reader(&db).unwrap();
    let desk = desk::load(&index, temp.path(), None, None, &[]).unwrap();
    let desk = serde_json::to_value(desk).unwrap();
    assert_eq!(desk["selected"], project);
    assert_eq!(desk["pinned"][0]["id"], key);
    assert_eq!(desk["pinned"][0]["pinned"], true);
    assert!(desk["recent"].as_array().unwrap().is_empty());
    fs::remove_file(file).unwrap();
    Index::writer(&db)
        .unwrap()
        .prune(&Default::default())
        .unwrap();
    let desk = serde_json::to_value(
        desk::load(&index, temp.path(), None, Some(project.into()), &[]).unwrap(),
    )
    .unwrap();
    assert_eq!(desk["pinned"][0]["kind"], "unavailable");
    assert_eq!(desk["pinned"][0]["title"], "Summarize the project");
    Index::writer(&db)
        .unwrap()
        .pin(&super::folder_key(project), "session", key, "", false)
        .unwrap();
    assert!(index.pins().unwrap().is_empty());
}

#[test]
fn an_active_run_keeps_its_pin_and_links_to_its_saved_review_after_finishing() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().to_str().unwrap();
    let index = Index::writer(&temp.path().join("index.sqlite")).unwrap();
    let id = "codex-123-abcd";
    let snapshot = json!({
        "updatedAt": sources::now(),
        "agents":{"codexA":{"state":"run","job":{"id":id,"title":"Check build","project":project}}}
    });
    let desk =
        serde_json::to_value(desk::load(&index, temp.path(), Some(&snapshot), None, &[]).unwrap())
            .unwrap();
    assert_eq!(desk["selected"], project);
    assert_eq!(desk["active"][0]["id"], id);
    index
        .pin(&super::folder_key(project), "run", id, "Check build", true)
        .unwrap();
    let receipt_id = format!("done:{id}");
    let receipt = serde_json::from_value(json!({
        "id": receipt_id, "title":"Check build", "project":"Example", "folder": project,
        "provider":"codex","account":"A","switchedFrom":[],
        "endedAt":"2026-01-03T19:00:00Z","exit":0
    }))
    .unwrap();
    let desk = serde_json::to_value(
        desk::load(&index, temp.path(), None, Some(project.into()), &[receipt]).unwrap(),
    )
    .unwrap();
    assert_eq!(desk["pinned"][0]["id"], id);
    assert_eq!(desk["pinned"][0]["review"], receipt_id);
}

#[test]
fn primary_codex_worker_without_an_account_field_matches_its_session() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().to_str().unwrap();
    let mut session = super::Session::new(
        Provider::Codex, "", "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa", temp.path(),
    );
    session.folder = folder.into();
    session.at = 200;
    let worker = json!({"provider":"codex","dir":folder,"startedAt":100});
    assert!(super::open::uses_codex_session(&worker, &session));
    session.account = "B".into();
    assert!(!super::open::uses_codex_session(&worker, &session));
    assert!(super::open::uses_codex_session(
        &json!({"provider":"codex","account":"B","dir":folder,"startedAt":100}),
        &session,
    ));
}

#[test]
fn orphaned_cos_messages_do_not_fill_the_search_result_limit() {
    let temp = tempfile::tempdir().unwrap();
    let meta = temp.path().join("meta.json");
    let legacy = temp.path().join("messages.json");
    let mut index = Index::writer(&temp.path().join("index.sqlite")).unwrap();
    let raw = json!({"id":"aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"});
    let session = sources::cos_session(&raw, &meta, "A", "", "");
    let mut messages = serde_json::Map::new();
    for i in 0..250 {
        messages.insert(i.to_string(), json!({
            "kind":"assistant_message","state":"final","messageId":i.to_string(),
            "message":{"text":"checkpoint checkpoint checkpoint"}
        }));
    }
    fs::write(&legacy, serde_json::Value::Object(messages).to_string()).unwrap();
    index.import(&sources::Job::cos(legacy, &session, true)).unwrap();
    let transcript = temp.path().join("session.jsonl");
    lines(&transcript, &[json!({
        "type":"user","uuid":"prompt","sessionId":"bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb",
        "message":{"content":"A useful checkpoint in a complete indexed session"}
    })]);
    index.import(&sources::Job::claude(transcript, None)).unwrap();
    let hits = index.search("checkpoint").unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].session.provider, Provider::Claude);
}

#[test]
fn reading_a_long_search_hit_preserves_the_matching_passage() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("session.jsonl");
    let body = format!("{} late checkpoint marker", "unrelated text ".repeat(6000));
    lines(&file, &[json!({
        "type":"user","uuid":"prompt","sessionId":"aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
        "message":{"content":body}
    })]);
    let db = temp.path().join("index.sqlite");
    let mut index = Index::writer(&db).unwrap();
    index.import(&sources::Job::claude(file, None)).unwrap();
    drop(index);
    let index = Index::reader(&db).unwrap();
    let hit = index.search("checkpoint marker").unwrap().remove(0);
    let rows = serde_json::to_value(index.passages(&hit.session.key, Some(hit.id), Some(&hit.message_key), Some("checkpoint marker")).unwrap()).unwrap();
    assert!(rows[0]["text"].as_str().unwrap().contains("late checkpoint marker"));
    assert_eq!(rows[0]["preview"], "excerpt");
    let recent = serde_json::to_value(index.passages(&hit.session.key, None, None, None).unwrap()).unwrap();
    assert_eq!(recent[0]["preview"], "truncated");
}

#[test]
fn reading_a_removed_search_hit_does_not_open_an_unrelated_message() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("session.jsonl");
    let prompt = |id, body| json!({
        "type":"user","uuid":id,"sessionId":"aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
        "message":{"content":body}
    });
    lines(&file, &[prompt("first", "Removed checkpoint"), prompt("second", "Different task")]);
    let job = sources::Job::claude(file.clone(), None);
    let mut index = Index::writer(&temp.path().join("index.sqlite")).unwrap();
    index.import(&job).unwrap();
    let hit = index.search("checkpoint").unwrap().remove(0);
    fs::write(&file, "").unwrap();
    lines(&file, &[prompt("second", "Different task")]);
    index.import(&job).unwrap();
    assert!(index.passages(&hit.session.key, Some(hit.id), None, None).unwrap().is_empty());
    assert!(index.passages(&hit.session.key, Some(hit.id), Some(&hit.message_key), Some("checkpoint")).unwrap().is_empty());
}

#[test]
fn reading_a_recycled_row_id_does_not_open_a_different_matching_message() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("session.jsonl");
    let prompt = |id, body| json!({
        "type":"user","uuid":id,"sessionId":"aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
        "message":{"content":body}
    });
    lines(&file, &[prompt("first", "Old checkpoint")]);
    let job = sources::Job::claude(file.clone(), None);
    let mut index = Index::writer(&temp.path().join("index.sqlite")).unwrap();
    index.import(&job).unwrap();
    let hit = index.search("checkpoint").unwrap().remove(0);
    fs::write(&file, "").unwrap();
    lines(&file, &[prompt("replacement", "New checkpoint")]);
    index.import(&job).unwrap();
    let new_hit = index.search("checkpoint").unwrap().remove(0);
    assert_eq!(hit.id, new_hit.id);
    assert!(index.passages(&hit.session.key, Some(hit.id), Some(&hit.message_key), Some("checkpoint")).unwrap().is_empty());
    assert_eq!(index.passages(&new_hit.session.key, Some(new_hit.id), Some(&new_hit.message_key), Some("checkpoint")).unwrap().len(), 1);
}

#[test]
fn replacing_a_transcript_with_a_directory_removes_its_stale_index_entries() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("session.jsonl");
    lines(&file, &[json!({
        "type":"user","uuid":"first","sessionId":"aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
        "message":{"content":"Old checkpoint"}
    })]);
    let job = sources::Job::claude(file.clone(), None);
    let mut index = Index::writer(&temp.path().join("index.sqlite")).unwrap();
    index.import(&job).unwrap();
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    assert!(index.prune(&Default::default()).unwrap());
    assert!(index.search("checkpoint").unwrap().is_empty());
}

#[test]
fn handoffs_cannot_escape_the_source_directory() {
    let temp = tempfile::tempdir().unwrap();
    let handoffs = temp.path().join("handoffs");
    fs::create_dir(&handoffs).unwrap();
    let permitted = handoffs.join("example.md");
    let outside = temp.path().join("outside.md");
    fs::write(&permitted, "Allowed synthetic handoff").unwrap();
    fs::write(&outside, "Outside synthetic file").unwrap();
    assert_eq!(desk::handoff(temp.path(), "example.md").unwrap(), "Allowed synthetic handoff");
    assert!(desk::handoff(temp.path(), "../outside.md").is_err());
    assert!(desk::handoff(temp.path(), outside.to_str().unwrap()).is_err());
    assert_eq!(fs::read_to_string(permitted).unwrap(), "Allowed synthetic handoff");
}

#[test]
#[ignore = "large synthetic transcript smoke test; run explicitly"]
fn large_transcript_import_is_incremental() {
    use std::time::Instant;
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("session.jsonl");
    let tool = json!({"type":"tool_result","payload":"x".repeat(1024 * 1024)}).to_string();
    {
        let mut writer = std::io::BufWriter::new(fs::File::create(&file).unwrap());
        for _ in 0..96 {
            writeln!(writer, "{tool}").unwrap();
        }
    }
    let prompt = |id, body| json!({
        "type":"user","uuid":id,"sessionId":"aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
        "message":{"content":body}
    });
    lines(&file, &[prompt("first", "Synthetic checkpoint")]);
    let job = sources::Job::claude(file.clone(), None);
    let mut index = Index::writer(&temp.path().join("index.sqlite")).unwrap();
    let started = Instant::now();
    assert!(index.import(&job).unwrap());
    let initial = started.elapsed();
    let started = Instant::now();
    assert!(!index.import(&job).unwrap());
    let unchanged = started.elapsed();
    let first = index.search("checkpoint").unwrap().remove(0);
    lines(&file, &[prompt("second", "Another checkpoint")]);
    let started = Instant::now();
    assert!(index.import(&job).unwrap());
    let append = started.elapsed();
    let hits = index.search("checkpoint").unwrap();
    assert_eq!(hits.len(), 2);
    assert!(hits.iter().any(|hit| hit.id == first.id));
    println!("{} MiB synthetic transcript: initial {initial:?}, unchanged {unchanged:?}, append {append:?}", fs::metadata(&file).unwrap().len() / (1024 * 1024));
}

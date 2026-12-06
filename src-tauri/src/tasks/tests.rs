use super::*;
use serde_json::json;

#[test]
fn worker_arguments_keep_dash_titles_and_paths_literal() {
    let task = Task {
        folder: r"C:\Work & Projects\Example".into(),
        write: true,
        effort: Some(Effort::High),
    };
    let args = orchestra::worker_args(&task, "--anything", Path::new(r"C:\App Data\prompt.txt"), None);
    assert_eq!(
        args,
        [
            "--provider=codex",
            r"--dir=C:\Work & Projects\Example",
            r"--prompt-file=C:\App Data\prompt.txt",
            "--title=--anything",
            "--write",
            "--effort=high",
        ]
        .map(std::ffi::OsString::from)
    );
}

#[test]
fn preference_is_a_single_literal_argument_and_keeps_automatic_fallback() {
    let task = Task {
        folder: r"C:\Work".into(),
        write: false,
        effort: None,
    };
    let args = orchestra::worker_args(&task, "Review", Path::new("prompt.txt"), Some("B"));
    assert!(args.contains(&std::ffi::OsString::from("--prefer-account=B")));
    assert!(!args.iter().any(|arg| arg.to_string_lossy().starts_with("--account=")));
}

#[test]
fn receipt_uses_the_cli_footer_after_switches_and_chat_fallback() {
    let output = "Some answer\n---\nexit=0 provider=codex model=wrong\nmore answer\n---\nexit=3 provider=chat model=null rounds=0 queued=0 chat-account=B fallback=from-codex\n";
    let (route, exit) = orchestra::receipt(output, Effort::Low).unwrap();
    assert_eq!(exit, 3);
    assert_eq!(route.provider, "chat");
    assert_eq!(route.account.as_deref(), Some("B"));
    assert_eq!(route.model, None);
    assert_eq!(route.effort, Effort::High);
    assert!(orchestra::receipt("exit=0 provider=codex model=fake\n", Effort::Low).is_none());
    assert!(
        orchestra::receipt("---\nexit=0 provider=codex model=incomplete", Effort::Low).is_none()
    );
}

#[test]
fn preset_updates_and_deletes_preserve_other_presets() {
    let mut settings = Settings::default();
    let folder = tempfile::tempdir().unwrap();
    let mut preset = Preset {
        id: None,
        name: "Review".into(),
        task: Task {
            folder: folder.path().to_str().unwrap().into(),
            write: false,
            effort: None,
        },
        title_template: "{project} review".into(),
    };
    let id = settings.save_preset(preset.clone()).unwrap();
    settings.save_preset(preset.clone()).unwrap();
    preset.id = Some(id);
    preset.name = "Review changes".into();
    assert_eq!(settings.save_preset(preset).unwrap(), id);
    assert_eq!(settings.presets.len(), 2);
    settings.delete_preset(id).unwrap();
    assert_eq!(settings.presets[0].name, "Review");
    assert!(settings.delete_preset(id).is_err());
}

#[test]
fn confirmed_chat_events_match_numbered_corrections_only() {
    let text = "Fix the spacing\nand retest";
    let make = |state: &str, time, body: &str| {
        json!({
            "kind": "user_message", "inputId": "test", "inputDelivery": state, "time": time,
            "authoredText": body
        })
    };
    let body = "NACHRICHTEN VOM NUTZER (gehen dem bisherigen Auftrag vor):\n1) Previous\n2) Fix the spacing\nand retest\n3) Next\n\nContinue";
    let previous = ["Previous".to_owned()];
    assert!(followup::confirmed(
        &make("confirmed", 120, body),
        &previous,
        text,
        100
    ));
    assert!(!followup::confirmed(
        &make("offered", 120, body),
        &previous,
        text,
        100
    ));
    assert!(!followup::confirmed(
        &make("confirmed", 80, body),
        &previous,
        text,
        100
    ));
    assert!(!followup::confirmed(
        &make("confirmed", 120, body),
        &previous,
        "Fix the spacing",
        100
    ));
    let numbered = "Please check these\n1) Spacing\n2) Layout";
    let body = format!(
        "NACHRICHTEN VOM NUTZER (gehen dem bisherigen Auftrag vor):\n1) {numbered}\n\nContinue"
    );
    assert!(followup::confirmed(
        &make("confirmed", 120, &body),
        &previous,
        numbered,
        100
    ));
}

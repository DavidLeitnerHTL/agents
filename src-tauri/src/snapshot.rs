//! Reading the snapshot V-Notch publishes for the app.

use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq)]
pub enum SnapshotError {
    NotFound,
    Invalid(String),
    WrongSchema(u64),
}

/// `AGENTS_SNAPSHOT` wins (fixtures, tests), else `%LOCALAPPDATA%\V-Notch\agents.json`.
pub fn default_path() -> PathBuf {
    if let Some(path) = std::env::var_os("AGENTS_SNAPSHOT") {
        return PathBuf::from(path);
    }
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default();
    local.join("V-Notch").join("agents.json")
}

/// Reads and checks one snapshot; the content is passed through to the front end untouched.
pub fn read(path: &Path) -> Result<Value, SnapshotError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(SnapshotError::NotFound),
        Err(e) => return Err(SnapshotError::Invalid(e.to_string())),
    };
    let value: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|e| SnapshotError::Invalid(e.to_string()))?;
    match value.get("schema").and_then(Value::as_u64) {
        Some(1) => Ok(value),
        Some(other) => Err(SnapshotError::WrongSchema(other)),
        None => Err(SnapshotError::Invalid("the snapshot has no schema".into())),
    }
}

pub fn for_window(mut value: Value) -> Value {
    if let Some(token) = value.pointer_mut("/actions/token") {
        *token = Value::String(String::new());
    }
    value
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    pub fn temp_file(name: &str) -> PathBuf {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!("agents-test-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    #[test]
    fn redacts_the_action_token_from_the_window_snapshot() {
        let raw = serde_json::json!({"schema": 1, "queue": 2, "actions": {
            "url": "http://127.0.0.1:1234/action", "token": "test-secret"
        }});
        let visible = for_window(raw.clone());
        assert_eq!(visible["actions"]["token"], "");
        assert_eq!(visible["actions"]["url"], raw["actions"]["url"]);
        assert_eq!(visible["queue"], raw["queue"]);
        assert_eq!(raw["actions"]["token"], "test-secret");
    }

    #[test]
    fn reads_valid_v1() {
        let path = temp_file("agents.json");
        std::fs::write(&path, "\u{feff}{\"schema\":1,\"queue\":2}").unwrap();
        assert_eq!(read(&path).unwrap()["queue"], 2);
    }

    #[test]
    fn rejects_schema_2() {
        let path = temp_file("agents.json");
        std::fs::write(&path, "{\"schema\":2}").unwrap();
        assert_eq!(read(&path), Err(SnapshotError::WrongSchema(2)));
    }

    #[test]
    fn rejects_half_written_json() {
        let path = temp_file("agents.json");
        std::fs::write(&path, "{\"sche").unwrap();
        assert!(matches!(read(&path), Err(SnapshotError::Invalid(_))));
    }

    #[test]
    fn missing_is_not_found() {
        assert_eq!(read(&temp_file("nothing.json")), Err(SnapshotError::NotFound));
    }

    #[test]
    fn env_override_wins() {
        std::env::set_var("AGENTS_SNAPSHOT", "C:\\fixtures\\busy.json");
        assert_eq!(default_path(), PathBuf::from("C:\\fixtures\\busy.json"));
        std::env::remove_var("AGENTS_SNAPSHOT");
        assert!(default_path().ends_with("V-Notch\\agents.json"));
    }
}

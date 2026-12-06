use crate::activity;
use crate::tasks::orchestra::{node, scripts};
use serde_json::Value;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub(crate) struct Store(Arc<Mutex<()>>);

fn settings_path() -> Result<PathBuf, String> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|dir| dir.join("Agents/accounts/settings.json"))
        .ok_or("The Agents data folder is unavailable.".into())
}

fn valid_slot(name: &str) -> bool {
    (1..=16).contains(&name.len())
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

pub(crate) fn preferred() -> Result<Option<String>, String> {
    let path = settings_path()?;
    match fs::read(&path) {
        Ok(bytes) => {
            let value: Option<String> = serde_json::from_slice(&bytes).unwrap_or(None);
            Ok(value.filter(|name| valid_slot(name)))
        }
        Err(_) => Ok(None),
    }
}

fn save_preferred(name: Option<String>) -> Result<(), String> {
    crate::tasks::write_json(&settings_path()?, &name)
}

fn slots() -> Result<Vec<Value>, String> {
    let file = std::env::var_os("ORCHESTRA_CODEX_ACCOUNTS")
        .map(PathBuf::from)
        .unwrap_or_else(|| activity::orchestra::orchestra_dir().join("codex-accounts.json"));
    let text = match fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err("The Orchestra slot registry could not be read.".into()),
    };
    let rows: Vec<Value> = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|_| "The Orchestra slot registry is invalid.".to_string())?;
    if rows.iter().any(|row| {
        !row["name"].as_str().is_some_and(valid_slot)
            || !row["home"].as_str().is_some_and(|home| std::path::Path::new(home).is_absolute())
    }) {
        return Err("The Orchestra slot registry contains invalid entries.".into());
    }
    Ok(rows)
}

fn slot_named<'a>(rows: &'a [Value], name: &str) -> Option<&'a Value> {
    rows.iter().find(|row| row["name"].as_str().is_some_and(|value| value.eq_ignore_ascii_case(name)))
}

fn combine_cos(data: &mut Value, checks: &[Value]) {
    if let Some(rows) = data["accounts"].as_array_mut() {
        for row in rows.iter_mut().filter(|row| row["kind"] == "cos") {
            let name = format!("CoS {}", row["name"].as_str().unwrap_or_default());
            if let Some(check) = checks.iter().find(|check| check["name"] == name) {
                row["connection"] = check["status"].clone();
                row["hint"] = check["hint"].clone();
                if row["processReady"] == true {
                    if check["status"] == "Signed out" {
                        row["status"] = "Sign in required".into();
                    } else if !row["cooldownUntil"].is_null() {
                        row["status"] = "Cooling down".into();
                    } else if check["status"] == "Connected" {
                        row["status"] = if row["workers"].as_u64().zip(row["cap"].as_u64())
                            .is_some_and(|(workers, cap)| workers >= cap) {
                            "Busy".into()
                        } else { "Ready".into() };
                    } else if !check["hint"].is_null() {
                        row["status"] = "Unavailable".into();
                    }
                }
            }
        }
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|_| "Account operation stopped.".to_string())?
}

#[tauri::command]
pub(crate) async fn accounts_dashboard(activity_store: tauri::State<'_, Arc<activity::Store>>) -> Result<Value, String> {
    let mut data = blocking(move || {
        let output = node()?
            .args(["--input-type=module", "--eval", concat!(include_str!("accounts.mjs"), "\nawait main(...process.argv.slice(1));"), "--"])
            .arg(scripts()?)
            .output()
            .map_err(|_| "Could not read the local account sources.".to_string())?;
        if !output.status.success() {
            return Err("Orchestra could not read account status. Check its local installation and configuration.".into());
        }
        let mut data: Value = serde_json::from_slice(&output.stdout)
            .map_err(|_| "Orchestra returned invalid account status.".to_string())?;
        if !data["accounts"].is_array() {
            return Err("Orchestra returned invalid account status.".into());
        }
        data["preferred"] = preferred().ok().flatten().map(Value::String).unwrap_or(Value::Null);
        Ok(data)
    }).await?;
    // The local probes may take several seconds. Use the newest connection checks.
    combine_cos(&mut data, &activity::connection_checks(&activity_store));
    Ok(data)
}

#[tauri::command]
pub(crate) async fn accounts_prefer(name: Option<String>, store: tauri::State<'_, Store>) -> Result<(), String> {
    let gate = store.0.clone();
    blocking(move || {
        let _lock = gate.try_lock().map_err(|_| "Another account change is running.".to_string())?;
        let name = match name {
            Some(name) => {
                if !valid_slot(&name) { return Err("Invalid slot name.".into()); }
                let rows = slots()?;
                let row = slot_named(&rows, &name).ok_or("This slot no longer exists.")?;
                Some(row["name"].as_str().unwrap().to_string())
            }
            None => None,
        };
        save_preferred(name)
    }).await
}

#[cfg(windows)]
fn chrome_installed() -> bool {
    ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"].iter().filter_map(std::env::var_os)
        .any(|dir| PathBuf::from(dir).join("Google/Chrome/Application/chrome.exe").is_file())
}

#[cfg(not(windows))]
fn chrome_installed() -> bool { false }

#[tauri::command]
pub(crate) async fn accounts_manage(operation: String, name: String, store: tauri::State<'_, Store>) -> Result<(), String> {
    let gate = store.0.clone();
    blocking(move || {
        let _lock = gate.try_lock().map_err(|_| "Another account change is running.".to_string())?;
        if !valid_slot(&name) { return Err("Enter a slot name of 1–16 letters, numbers, - or _.".into()); }
        let rows = slots()?;
        let existing = slot_named(&rows, &name);
        let (flag, name) = match operation.as_str() {
            "add" if existing.is_none() && name.as_bytes()[0].is_ascii_alphanumeric() => ("--slot", name.to_ascii_uppercase()),
            "add" => return Err("Choose a new slot name starting with a letter or number.".into()),
            "replace" | "remove" => {
                let row = existing.ok_or("This slot no longer exists.")?;
                (if operation == "remove" { "--remove" } else { "--slot" }, row["name"].as_str().unwrap().to_string())
            }
            _ => return Err("Unknown account operation.".into()),
        };
        if flag == "--slot" && !chrome_installed() {
            return Err("Chrome is required for Orchestra's guided login. Use its terminal login if Chrome is unavailable.".into());
        }
        let status = node()?
            .arg(scripts()?.join("codex-login.mjs"))
            .args([flag, &name])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|_| "Could not start Orchestra's account command.".to_string())?;
        if !status.success() {
            return Err(if flag == "--remove" {
                "Slot could not be removed. Check Orchestra and ensure the slot is not in use."
            } else {
                "Login did not complete. Check Chrome, the slot and Orchestra, then try again."
            }.into());
        }
        if flag == "--remove" && preferred().ok().flatten().is_some_and(|value| value.eq_ignore_ascii_case(&name)) {
            save_preferred(None)?;
        }
        Ok(())
    }).await
}

#[tauri::command]
pub(crate) async fn accounts_open_cos(name: String) -> Result<(), String> {
    blocking(move || {
        let profile = activity::orchestra::profiles(&activity::orchestra::orchestra_dir()).into_iter()
            .find(|profile| profile.name == name)
            .ok_or("Unknown CoS profile.")?;
        activity::cos::focus(&profile, None)
            .map_err(|_| "Open the matching CoS profile and use Setup → Sign in to ChatGPT.".into())
    }).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn slot_validation_excludes_paths_and_shell_characters() {
        assert!(valid_slot("A_2"));
        assert!(!valid_slot("../A"));
        assert!(!valid_slot("A & B"));
        assert!(!valid_slot(""));
        assert!(!valid_slot("ABCDEFGHIJKLMNOPQ"));
    }

    #[test]
    fn running_cos_process_alone_does_not_imply_readiness() {
        let mut data = json!({"accounts":[
            {"kind":"cos","name":"A","processReady":true,"status":"Unknown"},
            {"kind":"cos","name":"B","processReady":false,"status":"At limit"}
        ]});
        combine_cos(&mut data, &[json!({"name":"CoS A","status":"Signed out","hint":"Sign in"}),
            json!({"name":"CoS B","status":"Connected"})]);
        assert_eq!(data["accounts"][0]["status"], "Sign in required");
        assert_eq!(data["accounts"][1]["status"], "At limit");
    }
}

use crate::tasks::orchestra::node;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Deserialize, Serialize)]
struct PiConfig {
    host: String,
}

fn valid_host(host: &str) -> bool {
    let Some((user, address)) = host.split_once('@') else { return false };
    let valid = |part: &str, underscore: bool| {
        !part.is_empty() && part.as_bytes()[0].is_ascii_alphanumeric()
            && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || (underscore && b == b'_'))
    };
    host.len() <= 180 && valid(user, true) && valid(address, false)
}

fn config_path() -> Result<PathBuf, String> {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
        .map(|dir| dir.join("Agents/accounts/pi.json")).ok_or("Agents data folder is unavailable.".into())
}

fn config() -> Option<PiConfig> {
    let path = config_path().ok()?;
    let config = match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice::<PiConfig>(&bytes).ok()?,
        Err(_) => PiConfig { host: std::env::var("AGENTS_PI_HOST").or_else(|_| std::env::var("PI_HOST")).ok()? },
    };
    valid_host(&config.host).then_some(config)
}

fn key() -> Option<PathBuf> {
    let key = std::env::var_os("PI_KEY").map(PathBuf::from).or_else(|| {
        Some(PathBuf::from(std::env::var_os("USERPROFILE")?).join(".ssh/id_pi"))
    })?;
    (key.is_absolute() && key.is_file()).then_some(key)
}

fn executable(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .filter(|dir| dir.is_absolute()).map(|dir| dir.join(name)).find(|path| path.is_file())
}

const PATH_SETUP: &str = r#"export PATH="$HOME/.npm-global/bin:$HOME/.local/bin:$PATH"; "#;
const STATUS: &str = r#"
if command -v codex >/dev/null 2>&1; then
    if output=$(codex login status 2>&1); then echo codex=ready
    else case "$output" in
        *"Not logged in"*) echo codex=signin ;;
        *) echo codex=unknown ;;
    esac; fi
else echo codex=missing; fi
if command -v claude >/dev/null 2>&1; then
    output=$(claude auth status --json 2>/dev/null)
    if command -v node >/dev/null 2>&1; then
        printf '%s' "$output" | node -e 'let s="";process.stdin.on("data",c=>s+=c);process.stdin.on("end",()=>{let status="unknown";try{const x=JSON.parse(s);if(x.loggedIn===true)status="ready";else if(x.loggedIn===false)status="signin";}catch{}console.log("claude="+status);})'
    else echo claude=unknown; fi
else echo claude=missing; fi
"#;

fn login_command(provider: &str) -> Result<String, String> {
    let command = match provider {
        "codex" => "codex login --device-auth",
        "claude" => "claude auth login",
        _ => return Err("Unknown provider.".into()),
    };
    // Windows Terminal parses semicolons as tab/command separators.
    // A shell assignment prefix needs neither a separator nor nested quotes.
    Ok(format!("PATH=$HOME/.npm-global/bin:$HOME/.local/bin:$PATH {command}"))
}

fn terminal_path(path: &Path) -> Result<String, String> {
    path.to_str().map(|value| value.replace(';', "\\;")).ok_or("Invalid terminal path.".into())
}

fn status(host: &str, key: &std::path::Path) -> Value {
    let offline = || json!({"host":host,"reachable":false,"codex":"unknown","claude":"unknown"});
    let Some(ssh) = executable(if cfg!(windows) { "ssh.exe" } else { "ssh" }) else { return offline() };
    // Node supplies a hard timeout and bounds stdout; no terminal output or credentials cross IPC.
    let output = node().and_then(|mut cmd| cmd
        .args(["--input-type=module", "--eval",
            "import {spawnSync} from 'node:child_process'; const [bin,...args]=process.argv.slice(1); const r=spawnSync(bin,args,{encoding:'utf8',timeout:12000,maxBuffer:16384,windowsHide:true,stdio:['ignore','pipe','ignore']}); if(r.status===0) process.stdout.write(r.stdout); else process.exitCode=1;", "--"])
        .arg(ssh).arg("-i").arg(key)
        .args(["-o","BatchMode=yes","-o","IdentitiesOnly=yes","-o","StrictHostKeyChecking=yes","-o","ConnectTimeout=5",host])
        .arg(format!("{PATH_SETUP}{STATUS}")).output().map_err(|_| "SSH status failed".into()));
    let Ok(output) = output else { return offline() };
    if !output.status.success() { return offline() }
    let text = String::from_utf8_lossy(&output.stdout);
    let codex = parse_status(&text, "codex");
    let claude = parse_status(&text, "claude");
    json!({"host":host,"reachable":true,"codex":codex,"claude":claude})
}

fn parse_status(text: &str, name: &str) -> &'static str {
    for line in text.lines() {
        if let Some((prefix, value)) = line.trim().split_once('=') {
            if prefix == name {
                return match value { "ready" => "ready", "signin" => "signin", "missing" => "missing", _ => "unknown" }
            }
        }
    }
    "unknown"
}

#[tauri::command]
pub(crate) async fn accounts_pi_status() -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let Some(config) = config() else { return json!({"host":null}) };
        let Some(key) = key() else { return json!({"host":config.host,"reachable":false,"codex":"unknown","claude":"unknown"}) };
        status(&config.host, &key)
    }).await.map_err(|_| "Pi status could not be checked.".into())
}

#[tauri::command]
pub(crate) fn accounts_pi_configure(host: String) -> Result<(), String> {
    let host = host.trim().to_owned();
    if !valid_host(&host) { return Err("Enter the SSH destination as user@host.".into()) }
    crate::tasks::write_json(&config_path()?, &PiConfig { host })
}

#[tauri::command]
pub(crate) fn accounts_pi_login(provider: String, host: String) -> Result<(), String> {
    let config = config().ok_or("Configure the Pi SSH destination first.")?;
    if config.host != host { return Err("Pi destination changed. Refresh first.".into()) }
    let key = key().ok_or("The Pi SSH key is unavailable. Configure PI_KEY or ~/.ssh/id_pi.")?;
    let ssh = executable("ssh.exe").ok_or("OpenSSH is unavailable.")?;
    let terminal = executable("wt.exe").ok_or("Windows Terminal is unavailable.")?;
    let command = login_command(&provider)?;
    // Fixed provider commands, no shell interpolation of the destination or key.
    Command::new(terminal).args(["-w","new","new-tab"]).arg(terminal_path(&ssh)?)
        .args(["-t","-i"]).arg(terminal_path(&key)?)
        .args(["-o","IdentitiesOnly=yes","-o","BatchMode=yes","-o","StrictHostKeyChecking=yes","-o","ConnectTimeout=5"])
        .arg(config.host).arg(command)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
        .map_err(|_| "Could not open the Pi login terminal.".to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ssh_destination_cannot_inject_options_or_commands() {
        assert!(valid_host("user@pi.example.invalid"));
        for value in ["-o@host", "user@-host", "user@host;cmd", "user@host name", "user@host@other"] {
            assert!(!valid_host(value));
        }
    }
    #[test]
    fn unknown_output_is_never_treated_as_an_authentication_success() {
        assert_eq!(parse_status("codex=ready\nclaude=signin\n", "claude"), "signin");
        assert_eq!(parse_status("some secret or unrelated output", "codex"), "unknown");
    }

    #[test]
    fn terminal_login_has_no_unescaped_command_separator() {
        for provider in ["codex", "claude"] {
            let command = login_command(provider).unwrap();
            assert!(!command.contains(';'));
            assert!(command.starts_with("PATH=$HOME/"));
        }
        assert!(login_command("codex; cmd").is_err());
        assert_eq!(terminal_path(Path::new("C:/some;folder/key")).unwrap(), "C:/some\\;folder/key");
    }

    #[test]
    #[ignore = "requires a configured live Pi; read-only"]
    fn live_pi_status() {
        let config = config().expect("Configure a Pi host first");
        let key = key().expect("Configure the Pi SSH key first");
        let data = status(&config.host, &key);
        assert_eq!(data["reachable"], true);
        assert!(matches!(data["codex"].as_str(), Some("ready" | "signin" | "missing")));
        assert!(matches!(data["claude"].as_str(), Some("ready" | "signin" | "missing")));
        println!("Pi: Codex={}, Claude={}", data["codex"], data["claude"]);
    }
}

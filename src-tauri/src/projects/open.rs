use super::{desk, folder_key, sources, Provider, Session};
use serde_json::Value;

pub(super) fn session(session: Session, snapshot: Option<&Value>) -> Result<(), String> {
    if !session.can_continue || !sources::safe_session_id(&session.id) {
        return Err("This session is available to read in Agents.".into());
    }
    let root = sources::orchestra();
    if session.provider == Provider::Cos {
        let profile = crate::activity::orchestra::profiles(&root)
            .into_iter()
            .find(|profile| profile.name == session.account)
            .ok_or("The recorded CoS profile is unavailable.")?;
        if session.source
            != profile
                .dir
                .join("sessions")
                .join(&session.id)
                .join("meta.json")
            || !std::fs::symlink_metadata(&session.source).is_ok_and(|meta| meta.is_file())
        {
            return Err("The original CoS session is unavailable.".into());
        }
        return crate::activity::cos::open_session(&profile, &session.id);
    }
    if session.provider == Provider::Claude && desk::active_claude(snapshot, &session.id).is_some()
    {
        let snapshot = snapshot.ok_or("V-Notch is unavailable.")?;
        let field = |key| snapshot.pointer(key).and_then(Value::as_str);
        let url = field("/actions/url").ok_or("V-Notch did not publish its focus action.")?;
        let token = field("/actions/token").ok_or("V-Notch did not publish its focus action.")?;
        return crate::actions::post(url, token, "focus", &session.id);
    }
    if !std::fs::symlink_metadata(&session.source).is_ok_and(|meta| meta.is_file()) {
        return Err("The original transcript is unavailable.".into());
    }
    if session.provider == Provider::Codex {
        let home = sources::codex_homes(&sources::home(), &root)
            .into_iter()
            .find(|(account, home)| account == &session.account && home == &session.home)
            .ok_or("The recorded Codex slot is unavailable.")?
            .1;
        if !session.source.starts_with(home.join("sessions")) {
            return Err("This Codex session has been archived.".into());
        }
        if sources::workers(&root, true)
            .iter()
            .any(|worker| uses_codex_session(worker, &session))
        {
            return Err("An Orchestra worker is using this Codex slot and folder.".into());
        }
    }
    terminal(&session)
}

pub(super) fn uses_codex_session(worker: &Value, session: &Session) -> bool {
    worker["provider"] == "codex"
        && sources::string(worker, "account") == session.account
        && folder_key(sources::string(worker, "dir")) == folder_key(&session.folder)
        && sources::time(&worker["startedAt"]) <= session.at
}

#[cfg(windows)]
fn terminal(session: &Session) -> Result<(), String> {
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    fn paths() -> Vec<PathBuf> {
        std::env::var_os("PATH")
            .into_iter()
            .flat_map(|path| {
                std::env::split_paths(&path)
                    .filter(|path| path.is_absolute())
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    fn on_path(paths: &[PathBuf], file: &str) -> Option<PathBuf> {
        paths
            .iter()
            .map(|dir| dir.join(file))
            .find(|file| file.is_file())
    }

    fn packaged_codex() -> Option<PathBuf> {
        let manager = windows::Management::Deployment::PackageManager::new().ok()?;
        let packages = manager
            .FindPackagesByUserSecurityIdPackageFamilyName(
                &windows::core::HSTRING::new(),
                &windows::core::HSTRING::from("OpenAI.Codex_2p2nqsd0c76g0"),
            )
            .ok()?;
        packages.into_iter().find_map(|package| {
            let dir = package.InstalledPath().ok()?;
            let cli = PathBuf::from(dir.to_string_lossy()).join("app/resources/codex.exe");
            cli.is_file().then_some(cli)
        })
    }

    let folder = Path::new(&session.folder);
    if !folder.is_absolute() || !folder.is_dir() {
        return Err("The original project folder is unavailable.".into());
    }
    let paths = paths();
    let terminal = on_path(&paths, "wt.exe")
        .or_else(|| {
            let alias = PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
                .join("Microsoft/WindowsApps/wt.exe");
            alias.exists().then_some(alias)
        })
        .ok_or("Windows Terminal's wt.exe alias is unavailable.")?;
    let (binary, entry, flag) = if session.provider == Provider::Claude {
        let binary = on_path(&paths, "claude.exe")
            .or_else(|| {
                let binary = sources::home().join(".local/bin/claude.exe");
                binary.is_file().then_some(binary)
            })
            .ok_or("The Claude Code CLI is unavailable.")?;
        (binary, None, "--resume")
    } else {
        let configured = std::env::var_os("ORCHESTRA_CODEX_BIN").and_then(|path| {
            let path = PathBuf::from(path);
            if path.is_absolute() && path.is_file() {
                Some(path)
            } else if path.components().count() == 1 {
                on_path(&paths, path.to_str()?)
            } else {
                None
            }
        });
        let native = configured
            .as_ref()
            .filter(|path| {
                path.extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
            })
            .cloned()
            .or_else(|| on_path(&paths, "codex.exe"));
        let script = configured
            .filter(|path| {
                path.extension().is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("js") || ext.eq_ignore_ascii_case("mjs")
                })
            })
            .or_else(|| on_path(&paths, "node_modules/@openai/codex/bin/codex.js"));
        match (native, script, on_path(&paths, "node.exe")) {
            (Some(binary), _, _) => (binary, None, "resume"),
            (_, Some(script), Some(node)) => (node, Some(script), "resume"),
            _ => (
                packaged_codex().ok_or("The Codex CLI is unavailable.")?,
                None,
                "resume",
            ),
        }
    };
    let mut args: Vec<OsString> = ["-w", "new", "new-tab", "--inheritEnvironment", "-d", "."]
        .into_iter()
        .map(OsString::from)
        .collect();
    for path in std::iter::once(binary).chain(entry) {
        // Windows Terminal treats a bare semicolon as its own command separator.
        args.push(
            path.to_str()
                .ok_or("Invalid CLI path")?
                .replace(';', "\\;")
                .into(),
        );
    }
    args.extend([flag.into(), session.id.clone().into()]);
    let mut command = Command::new(terminal);
    command
        .args(args)
        .current_dir(folder)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if session.provider == Provider::Codex {
        command.env("CODEX_HOME", &session.home);
    }
    command
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("Could not open Windows Terminal ({error})."))
}

#[cfg(not(windows))]
fn terminal(_: &Session) -> Result<(), String> {
    Err("Continuing terminal sessions requires Windows Terminal.".into())
}

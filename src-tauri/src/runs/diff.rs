use serde::Serialize;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const MAX_BYTES: usize = 1_048_576;
const MAX_UNTRACKED: usize = 24;
const REVIEW_TIMEOUT: Duration = Duration::from_secs(10);
const PATCH: &[&str] = &[
    "--no-ext-diff",
    "--no-textconv",
    "--no-color",
    "--no-renames",
    "--ignore-submodules=all",
    "--src-prefix=a/",
    "--dst-prefix=b/",
];

#[derive(Serialize)]
pub(super) struct FileDiff {
    pub name: String,
    pub kind: &'static str,
    pub patch: String,
}

#[derive(Default, Serialize)]
pub(super) struct Diff {
    pub files: Vec<FileDiff>,
    pub truncated: bool,
}

struct Output {
    bytes: Vec<u8>,
    truncated: bool,
}

struct Git {
    executable: PathBuf,
    deadline: Instant,
}

fn git(
    git: &Git,
    path: &Path,
    settings: &[(&str, &str)],
    args: &[&str],
    limit: usize,
    accept_changes: bool,
) -> Result<Output, String> {
    let timeout = "Git took too long to read the project diff.";
    if Instant::now() >= git.deadline {
        return Err(timeout.into());
    }
    let mut command = Command::new(&git.executable);
    command
        .current_dir(path)
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.quotePath=false",
            "--no-pager",
        ])
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env_remove("GIT_CONFIG")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env("GIT_CONFIG_COUNT", settings.len().to_string())
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for (index, (key, value)) in settings.iter().enumerate() {
        command
            .env(format!("GIT_CONFIG_KEY_{index}"), key)
            .env(format!("GIT_CONFIG_VALUE_{index}"), value);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("Could not start Git. {error}"))?;
    let stdout = child.stdout.take().expect("Git stdout is piped");
    let (send, receive) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let read = stdout.take((limit + 1) as u64).read_to_end(&mut bytes);
        let _ = send.send(read.map(|_| bytes));
    });
    let output = receive
        .recv_timeout(git.deadline.saturating_duration_since(Instant::now()))
        .map_err(|_| timeout.to_owned())
        .and_then(|read| read.map_err(|error| error.to_string()));
    let truncated = output.as_ref().is_ok_and(|bytes| bytes.len() > limit);
    if output.is_err() || truncated {
        let _ = child.kill();
    }
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|error| error.to_string())? {
            break status;
        }
        if Instant::now() >= git.deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(timeout.into());
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let mut bytes = output?;
    if !truncated && !(status.success() || accept_changes && status.code() == Some(1)) {
        return Err("Git could not read the project diff.".into());
    }
    bytes.truncate(limit);
    Ok(Output { bytes, truncated })
}

fn append(out: &mut Diff, output: Output, kind: &'static str, name: Option<&str>) {
    let text = String::from_utf8_lossy(&output.bytes);
    let mut starts = text
        .match_indices("diff --git ")
        .filter_map(|(i, _)| (i == 0 || text.as_bytes()[i - 1] == b'\n').then_some(i))
        .peekable();
    while let Some(start) = starts.next() {
        let end = starts.peek().copied().unwrap_or(text.len());
        let patch = &text[start..end];
        let header = patch.lines().next().unwrap_or_default();
        let name = name
            .or_else(|| {
                patch
                    .lines()
                    .find_map(|line| {
                        line.strip_prefix("+++ b/")
                            .or_else(|| line.strip_prefix("+++ \"b/"))
                    })
                    .or_else(|| {
                        patch.lines().find_map(|line| {
                            line.strip_prefix("--- a/")
                                .or_else(|| line.strip_prefix("--- \"a/"))
                        })
                    })
                    .or_else(|| {
                        header
                            .rsplit_once(" b/")
                            .or_else(|| header.rsplit_once(" \"b/"))
                            .map(|(_, path)| path)
                    })
            })
            .unwrap_or("Changed file")
            .trim_end_matches(['\t', '"']);
        out.files.push(FileDiff {
            name: name.into(),
            kind,
            patch: patch.into(),
        });
    }
    out.truncated |= output.truncated;
}

pub(super) fn read(folder: &Path) -> Result<Diff, String> {
    if !folder.is_absolute() || !folder.is_dir() {
        return Err("The recorded project folder is unavailable.".into());
    }
    let paths = std::env::var_os("PATH").unwrap_or_default();
    let executable = std::env::split_paths(&paths)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(if cfg!(windows) { "git.exe" } else { "git" }))
        .find(|file| file.is_file())
        .ok_or("Git was not found on PATH.")?;
    #[cfg(windows)]
    let executable = executable
        .parent()
        .and_then(|dir| {
            // Git for Windows' launcher spawns a child that could outlive our timeout.
            let name = dir.file_name()?.to_str()?;
            if !matches!(name, "cmd" | "bin") {
                return None;
            }
            let install = dir.parent()?;
            ["mingw64", "clangarm64", "mingw32"]
                .into_iter()
                .map(|arch| install.join(arch).join("bin/git.exe"))
                .find(|file| file.is_file())
        })
        .unwrap_or(executable);
    let review = Git {
        executable,
        deadline: Instant::now() + REVIEW_TIMEOUT,
    };
    let worktree = git(
        &review,
        folder,
        &[],
        &["rev-parse", "--is-inside-work-tree"],
        32,
        false,
    )?;
    if String::from_utf8_lossy(&worktree.bytes).trim() != "true" {
        return Err("The recorded folder is outside a Git working tree.".into());
    }
    // Worktree comparisons can start a configured clean filter even with --no-textconv.
    let config = git(
        &review,
        folder,
        &[],
        &[
            "config",
            "--null",
            "--name-only",
            "--get-regexp",
            r"^filter\..*\.(clean|process|required)$",
        ],
        65_536,
        true,
    )?;
    if config.truncated {
        return Err("Git filter configuration is too large to read safely.".into());
    }
    let config = std::str::from_utf8(&config.bytes)
        .map_err(|_| "Git filter configuration uses unsupported encoding.")?;
    let settings = config
        .split_terminator('\0')
        .map(|key| {
            let value = if key.ends_with(".required") {
                "false"
            } else {
                ""
            };
            (key, value)
        })
        .collect::<Vec<_>>();
    let mut result = Diff::default();
    let mut remaining = MAX_BYTES;
    for (kind, mode) in [("Staged", &["--cached"][..]), ("Unstaged", &[][..])] {
        let args = ["diff", "--relative"]
            .into_iter()
            .chain(PATCH.iter().copied())
            .chain(mode.iter().copied())
            .chain(["--", "."])
            .collect::<Vec<_>>();
        let output = git(&review, folder, &settings, &args, remaining, false)?;
        remaining -= output.bytes.len();
        append(&mut result, output, kind, None);
        if result.truncated {
            return Ok(result);
        }
    }
    let listing = git(
        &review,
        folder,
        &[],
        &[
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
            ".",
        ],
        MAX_BYTES,
        false,
    )?;
    result.truncated |= listing.truncated;
    let mut paths = listing.bytes.split_inclusive(|byte| *byte == 0);
    for bytes in paths.by_ref().take(MAX_UNTRACKED) {
        let Some(bytes) = bytes.strip_suffix(&[0]) else {
            break;
        };
        let Ok(name) = std::str::from_utf8(bytes) else {
            result.truncated = true;
            continue;
        };
        let file = format!("./{name}");
        let args = ["diff", "--no-index"]
            .into_iter()
            .chain(PATCH.iter().copied())
            .chain(["--", "/dev/null", file.as_str()])
            .collect::<Vec<_>>();
        let Ok(output) = git(&review, folder, &settings, &args, remaining, true) else {
            result.truncated = true;
            continue;
        };
        remaining -= output.bytes.len();
        append(&mut result, output, "Untracked", Some(name));
        if remaining == 0 {
            break;
        }
    }
    result.truncated |= paths.next().is_some();
    Ok(result)
}

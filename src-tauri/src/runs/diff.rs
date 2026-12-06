use serde::Serialize;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};

const MAX_BYTES: usize = 1_048_576;
const MAX_UNTRACKED: usize = 24;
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

fn git(
    path: &Path,
    settings: &[String],
    args: &[&str],
    limit: usize,
    accept_changes: bool,
) -> Result<Output, String> {
    let mut command = Command::new("git");
    command
        .current_dir(path)
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.quotePath=false",
            "--no-pager",
        ])
        .args(settings.iter().flat_map(|setting| ["-c", setting.as_str()]))
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env_remove("GIT_CONFIG")
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("Could not start Git. {error}"))?;
    let stdout = child.stdout.take().expect("Git stdout is piped");
    let mut bytes = Vec::new();
    let read = stdout.take((limit + 1) as u64).read_to_end(&mut bytes);
    let truncated = bytes.len() > limit;
    if read.is_err() || truncated {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|error| error.to_string())?;
    read.map_err(|error| error.to_string())?;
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
    let worktree = git(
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
            format!("{key}={value}")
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
        let output = git(folder, &settings, &args, remaining, false)?;
        remaining -= output.bytes.len();
        append(&mut result, output, kind, None);
        if result.truncated {
            return Ok(result);
        }
    }
    let listing = git(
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
        let args = ["diff", "--no-index"]
            .into_iter()
            .chain(PATCH.iter().copied())
            .chain(["--", "/dev/null", name])
            .collect::<Vec<_>>();
        let Ok(output) = git(folder, &settings, &args, remaining, true) else {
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

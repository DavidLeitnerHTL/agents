use serde::{Deserialize, Serialize};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

use super::ledger::{hash, Ledger};
use super::{claude, codex, cos, Paths, Progress, ScanReport, ScanResult};

#[derive(Clone, Copy, Default, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct Stamp {
    size: u64,
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
}

impl From<&Metadata> for Stamp {
    fn from(meta: &Metadata) -> Self {
        Self {
            size: meta.len(),
            modified: meta.modified().ok(),
            created: meta.created().ok(),
        }
    }
}

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Cursor {
    stamp: Stamp,
    identity: Option<(u64, u64)>,
    offset: u64,
    anchor: u64,
    codex: codex::Cursor,
}

#[cfg(windows)]
fn identity(file: &File, _: &Metadata) -> Option<(u64, u64)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // The borrowed handle and output buffer live for the duration of this call.
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) };
    (ok != 0).then(|| {
        (
            u64::from(info.dwVolumeSerialNumber),
            (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
        )
    })
}

#[cfg(unix)]
fn identity(_: &File, meta: &Metadata) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    Some((meta.dev(), meta.ino()))
}

#[cfg(not(any(windows, unix)))]
fn identity(_: &File, _: &Metadata) -> Option<(u64, u64)> {
    None
}

enum Kind {
    Claude,
    Codex(String),
}

struct Transcript {
    path: PathBuf,
    kind: Kind,
}

pub(super) fn children(dir: &Path) -> Vec<fs::DirEntry> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .collect()
}

fn walk(dir: &Path, visit: &mut impl FnMut(PathBuf)) {
    for entry in children(dir) {
        match entry.file_type() {
            Ok(ty) if ty.is_dir() => walk(&entry.path(), visit),
            Ok(ty) if ty.is_file() => visit(entry.path()),
            _ => {}
        }
    }
}

#[derive(Deserialize)]
struct Account {
    name: String,
    home: PathBuf,
}

/// Codex slots from Orchestra's account list, or the default home: (slot name, home).
pub(super) fn codex_homes(paths: &Paths, unreadable: &mut usize) -> Vec<(String, PathBuf)> {
    let accounts = paths.home.join(".claude/orchestra/codex-accounts.json");
    let mut slots: Vec<Account> = match fs::read(&accounts) {
        Ok(bytes) => {
            match serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)) {
                Ok(slots) => slots,
                Err(_) => {
                    *unreadable += 1;
                    Vec::new()
                }
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(_) => {
            *unreadable += 1;
            Vec::new()
        }
    };
    if slots.is_empty() {
        slots.push(Account {
            name: String::new(),
            home: paths.home.join(".codex"),
        });
    }
    slots
        .into_iter()
        .map(|slot| {
            let home = slot
                .home
                .strip_prefix("~")
                .map(|path| paths.home.join(path))
                .unwrap_or(slot.home);
            (slot.name, home)
        })
        .collect()
}

fn transcripts(paths: &Paths, unreadable: &mut usize) -> Vec<Transcript> {
    let mut files = Vec::new();
    walk(&paths.home.join(".claude/projects"), &mut |path| {
        if path.extension().is_some_and(|ext| ext == "jsonl") {
            files.push(Transcript {
                path,
                kind: Kind::Claude,
            });
        }
    });
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let mut roots = Vec::new();
    for (slot, home) in codex_homes(paths, unreadable) {
        for dir in children(&home) {
            let name = dir.file_name();
            let name = name.to_string_lossy();
            let priority = match name.as_ref() {
                "sessions" => 0,
                "archived_sessions" => 1,
                name if name.starts_with("sessions-replaced-") => 2,
                _ => continue,
            };
            roots.push((priority, slot.clone(), dir.path()));
        }
    }
    roots.sort();
    for (_, account, root) in roots {
        let mut rollouts = Vec::new();
        walk(&root, &mut |path| {
            if path.extension().is_some_and(|ext| ext == "jsonl")
                && path
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with("rollout-"))
            {
                rollouts.push(path);
            }
        });
        rollouts.sort();
        files.extend(rollouts.into_iter().map(|path| Transcript {
            path,
            kind: Kind::Codex(account.clone()),
        }));
    }
    files
}

struct Meter<'a> {
    progress: Progress,
    notified: u64,
    report: &'a mut dyn FnMut(Progress),
}

impl Meter<'_> {
    fn advance(&mut self, n: u64) {
        self.progress.bytes_read += n;
        if self.progress.bytes_read - self.notified >= 4 * 1024 * 1024 {
            self.publish();
        }
    }

    fn publish(&mut self) {
        self.notified = self.progress.bytes_read;
        (self.report)(self.progress);
    }
}

const ANCHOR_BYTES: u64 = 256;

fn anchor(file: &mut File, offset: u64) -> io::Result<u64> {
    let n = offset.min(ANCHOR_BYTES) as usize;
    let mut bytes = [0; ANCHOR_BYTES as usize];
    file.seek(SeekFrom::Start(offset - n as u64))?;
    file.read_exact(&mut bytes[..n])?;
    Ok(hash(&bytes[..n]))
}

fn read_transcript(job: &Transcript, ledger: &mut Ledger, meter: &mut Meter<'_>) -> io::Result<()> {
    let key = hash(&job.path);
    let mut file = File::open(&job.path)?;
    let metadata = file.metadata()?;
    let stamp = Stamp::from(&metadata);
    let file_id = identity(&file, &metadata);
    let existing = ledger.files.get(&key);
    if existing.is_some_and(|old| stamp == old.stamp && old.identity == file_id) {
        return Ok(());
    }
    let mut cursor = ledger.files.remove(&key).unwrap_or_default();
    let planned = planned_bytes(stamp, Some(&cursor));
    if cursor.identity != file_id
        || cursor.stamp.created != stamp.created
        || stamp.size < cursor.stamp.size
        || (stamp.size == cursor.stamp.size && stamp.modified != cursor.stamp.modified)
        || (cursor.offset > 0 && anchor(&mut file, cursor.offset).ok() != Some(cursor.anchor))
    {
        cursor = Cursor::default();
    }
    meter.progress.bytes_total += (stamp.size - cursor.offset).saturating_sub(planned);
    file.seek(SeekFrom::Start(cursor.offset))?;
    let mut bytes = Vec::new();
    let mut reader =
        BufReader::with_capacity(256 * 1024, (&mut file).take(stamp.size - cursor.offset));
    loop {
        bytes.clear();
        let n = reader.read_until(b'\n', &mut bytes)?;
        meter.advance(n as u64);
        let line = if cursor.offset == 0 {
            bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)
        } else {
            &bytes
        };
        if bytes.last() != Some(&b'\n') {
            // A complete last record can be visible before the writer appends a newline.
            if !line.is_empty() && serde_json::from_slice::<serde::de::IgnoredAny>(line).is_ok() {
                match &job.kind {
                    Kind::Claude => claude::read(line, ledger),
                    Kind::Codex(account) => cursor.codex.clone().read(line, account, ledger),
                }
            }
            break;
        }
        match &job.kind {
            Kind::Claude => claude::read(line, ledger),
            Kind::Codex(account) => cursor.codex.read(line, account, ledger),
        }
        cursor.offset += n as u64;
    }
    cursor.anchor = anchor(&mut file, cursor.offset)?;
    cursor.stamp = stamp;
    cursor.identity = file_id;
    ledger.files.insert(key, cursor);
    Ok(())
}

fn planned_bytes(stamp: Stamp, old: Option<&Cursor>) -> u64 {
    match old {
        Some(old) if old.stamp == stamp => 0,
        Some(old) if old.stamp.created == stamp.created && stamp.size > old.stamp.size => {
            stamp.size - old.offset
        }
        _ => stamp.size,
    }
}

pub(super) fn read_snapshot<T: for<'de> Deserialize<'de>>(path: &Path) -> io::Result<T> {
    let bytes = fs::read(path)?;
    Ok(serde_json::from_slice(
        bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes),
    )?)
}

pub(super) fn changed(path: &Path, ledger: &Ledger) -> io::Result<Option<(u64, Stamp)>> {
    let stamp = match fs::metadata(path) {
        Ok(meta) => Stamp::from(&meta),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let key = hash(path);
    Ok((ledger.snapshots.get(&key) != Some(&stamp)).then_some((key, stamp)))
}

pub(super) fn scan(paths: &Paths, mut progress: impl FnMut(Progress)) -> io::Result<ScanResult> {
    fs::create_dir_all(&paths.ledger)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(paths.ledger.join("scan.lock"))?;
    lock.lock()?;
    let start = Instant::now();
    let mut ledger = Ledger::load(&paths.ledger)?;
    let mut unreadable = 0;
    let files = transcripts(paths, &mut unreadable);
    let bytes_total = files
        .iter()
        .filter_map(|file| {
            let stamp = Stamp::from(&fs::metadata(&file.path).ok()?);
            Some(planned_bytes(stamp, ledger.files.get(&hash(&file.path))))
        })
        .sum();
    let mut meter = Meter {
        progress: Progress {
            bytes_total,
            ..Progress::default()
        },
        notified: 0,
        report: &mut progress,
    };
    meter.publish();
    for file in &files {
        if let Err(error) = read_transcript(file, &mut ledger, &mut meter) {
            unreadable += usize::from(error.kind() != io::ErrorKind::NotFound);
        }
    }
    meter.progress.finishing = true;
    meter.publish();
    let unresolved_lineage = codex::resolve(&mut ledger);
    unreadable += cos::read(paths, &mut ledger);
    let mut rows = ledger.rows();
    super::codex_history::restore(&codex_homes(paths, &mut unreadable), &ledger, &mut rows);
    ledger.report = ScanReport {
        unreadable,
        unresolved_lineage,
        last_scan: Some(chrono::Utc::now()),
        bytes_read: meter.progress.bytes_read,
        duration_ms: start.elapsed().as_millis() as u64,
    };
    ledger.save(&paths.ledger)?;
    Ok(ScanResult {
        rows,
        report: ledger.report,
        #[cfg(test)]
        unresolved_lineage,
    })
}

use super::{
    array, date, label, milliseconds, read_json, text, Check, Need, Target, Time, Value, Worker,
};
use chrono::Duration;
use serde::Deserialize;
use std::collections::HashMap;
use std::fs::{self, File, Metadata};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration as Timeout, Instant, SystemTime};

pub(crate) struct Profile {
    pub(crate) name: &'static str,
    pub(crate) dir: PathBuf,
    pub(super) debug_port: Option<u16>,
}

pub(super) struct Result {
    pub(super) needs: Vec<Need>,
    pub(super) check: Check,
}

#[derive(Default)]
pub(super) struct Sessions {
    records: HashMap<String, Record>,
    signed_in: Option<bool>,
    checked_login: Option<Time>,
}

struct Record {
    stamp: (u64, Option<SystemTime>, Option<SystemTime>),
    session: Session,
    blocking_error: Option<Time>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Session {
    title: Option<String>,
    title_source: Option<String>,
    project_id: Option<String>,
    conversation_id: Option<String>,
    active_turn_id: Option<String>,
    approval_waiting_at: Option<i64>,
    last_turn_end_at: Option<i64>,
    last_turn_outcome: Option<String>,
    browser_recovery_dismissed_at: Option<i64>,
    finish_turn: Option<Turn>,
    #[serde(default)]
    errors: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Turn {
    turn_id: String,
    started_at: i64,
}

impl Session {
    fn current_turn_start(&self) -> Option<i64> {
        let turn = self.finish_turn.as_ref()?;
        (self.active_turn_id.as_ref()? == &turn.turn_id).then_some(turn.started_at)
    }

    fn blocker(
        &self,
        error: Option<Time>,
        started: Option<Time>,
        now: Time,
    ) -> Option<(Time, &'static str)> {
        let recent = |at| at <= now && now - at <= Duration::hours(24);
        if self.active_turn_id.is_some() {
            if self.browser_recovery_dismissed_at.is_some() {
                return None;
            }
            let current = |at: &Time| {
                *at <= now
                    && started.is_none_or(|started| *at >= started)
                    && self
                        .current_turn_start()
                        .is_none_or(|start| at.timestamp_millis() >= start)
                    && self
                        .last_turn_end_at
                        .is_none_or(|end| at.timestamp_millis() > end)
            };
            let approval = self
                .approval_waiting_at
                .and_then(Time::from_timestamp_millis);
            if let Some(at) = approval.filter(current) {
                return Some((at, "Waiting for tool approval"));
            }
            return error
                .filter(current)
                .map(|at| (at, "Chat error"));
        }
        let reason = match self.last_turn_outcome.as_deref()? {
            "failed" => "Chat error",
            "stalled" => "Chat stalled",
            "interrupted" => "Chat interrupted",
            _ => return None,
        };
        let at = Time::from_timestamp_millis(self.last_turn_end_at?)?;
        recent(at).then_some((at, reason))
    }
}

fn stamp(meta: &Metadata) -> (u64, Option<SystemTime>, Option<SystemTime>) {
    (meta.len(), meta.modified().ok(), meta.created().ok())
}

fn read_blocking_error(path: &Path, turn: &str) -> io::Result<Option<Time>> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    // shortcut: the last 256 KiB covers recent blockers; add a journal cursor if older errors need replay.
    let start = len.saturating_sub(256 * 1024);
    file.seek(SeekFrom::Start(start))?;
    let mut tail = Vec::new();
    file.take(len - start).read_to_end(&mut tail)?;
    let Some(end) = memchr::memrchr(b'\n', &tail) else {
        return Ok(None);
    };
    let first = if start == 0 {
        0
    } else {
        memchr::memchr(b'\n', &tail).unwrap() + 1
    };
    let Some(lines) = tail.get(first..end) else {
        return Ok(None);
    };
    Ok(lines
        .rsplit(|byte| *byte == b'\n')
        .filter(|line| memchr::memmem::find(line, b"chat_error").is_some())
        .filter_map(|line| {
            serde_json::from_slice::<Value>(line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line)).ok()
        })
        .find(|row| row["kind"] == "chat_error" && row["turnId"] == turn)
        .filter(|row| row["blocking"] == true && row["recoverable"] != true)
        .and_then(|row| milliseconds(&row, "time")))
}

struct Api {
    port: u16,
    pid: u32,
    token: String,
}

impl Api {
    fn new(profile: &Path) -> Option<Self> {
        let control = profile.join("control-api");
        let endpoint = read_json(&control.join("endpoint.json"));
        let token = std::fs::read_to_string(control.join("token")).ok()?;
        let token = token.trim();
        if token.is_empty() || token.len() > 1024 || !token.bytes().all(|b| b.is_ascii_graphic()) {
            return None;
        }
        Some(Self {
            port: endpoint["port"].as_u64()?.try_into().ok()?,
            pid: endpoint["pid"].as_u64()?.try_into().ok()?,
            token: token.into(),
        })
    }

    fn get(&self, path: &str) -> Option<Value> {
        get(self.port, path, Some(&self.token))
    }

    fn health(&self) -> Option<Value> {
        let health = self.get("/v1/health")?;
        (health["ok"] == true && health["pid"].as_u64() == Some(u64::from(self.pid)))
            .then_some(health)
    }
}

fn get(port: u16, path: &str, token: Option<&str>) -> Option<Value> {
    const TIMEOUT: Timeout = Timeout::from_millis(1500);
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let deadline = Instant::now() + TIMEOUT;
    let mut stream = TcpStream::connect_timeout(&address, TIMEOUT).ok()?;
    stream.set_write_timeout(Some(TIMEOUT)).ok()?;
    let auth = token.map_or_else(String::new, |token| {
        format!("Authorization: Bearer {token}\r\n")
    });
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: {address}\r\n{auth}Connection: close\r\n\r\n"
    )
    .ok()?;
    let mut response = Vec::new();
    let mut buffer = [0; 8192];
    loop {
        stream
            .set_read_timeout(Some(deadline.checked_duration_since(Instant::now())?))
            .ok()?;
        let count = stream.read(&mut buffer).ok()?;
        if count == 0 {
            break;
        }
        response.extend_from_slice(&buffer[..count]);
        if response.len() > 2 * 1024 * 1024 {
            return None;
        }
        if let Some(end) = memchr::memmem::find(&response, b"\r\n\r\n") {
            let header = std::str::from_utf8(&response[..end]).ok()?;
            if header.lines().next()?.split_whitespace().nth(1)? != "200" {
                return None;
            }
            if let Some((_, size)) = header
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
            {
                let size = size.trim().parse::<usize>().ok()?;
                let body = &response[end + 4..];
                if body.len() >= size {
                    return serde_json::from_slice(&body[..size]).ok();
                }
            }
        }
    }
    let end = memchr::memmem::find(&response, b"\r\n\r\n")?;
    serde_json::from_slice(&response[end + 4..]).ok()
}

fn safe_id(id: &str) -> bool {
    (8..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

#[cfg(windows)]
fn debug_eval(profile: &Profile, expression: &str) -> Option<Value> {
    let port = profile.debug_port?;
    let pages = get(port, "/json/list", None)?;
    let target = array(&pages).iter().find(|page| {
        page["type"] == "page"
            && text(page, "url").is_some_and(|url| {
                url.starts_with("file:///") && url.ends_with("/renderer/index.html")
            })
    })?;
    let prefix = format!("ws://127.0.0.1:{port}/devtools/page/");
    let id = text(target, "webSocketDebuggerUrl")?.strip_prefix(&prefix)?;
    if id.is_empty() || id.len() > 64 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return None;
    }
    super::cos_debug::evaluate(port, &format!("/devtools/page/{id}"), expression)
}

#[cfg(not(windows))]
fn debug_eval(_: &Profile, _: &str) -> Option<Value> {
    None
}

impl Sessions {
    // The CoS session APIs can reconcile and rewrite journals or delivery receipts on reads.
    fn refresh(&mut self, profile: &Profile) -> io::Result<()> {
        let entries = match fs::read_dir(profile.dir.join("sessions")) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.records.clear();
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        let mut previous = std::mem::take(&mut self.records);
        for entry in entries.filter_map(std::result::Result::ok) {
            let name = entry.file_name();
            let Some(id) = name.to_str().filter(|id| safe_id(id)) else {
                continue;
            };
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let dir = entry.path();
            let meta = dir.join("meta.json");
            let old = previous.remove(id);
            let result = (|| {
                let stamp = stamp(&fs::metadata(&meta)?);
                if old.as_ref().is_some_and(|old| old.stamp == stamp) {
                    return Ok(None);
                }
                let raw = fs::read_to_string(meta)?;
                let session: Session = serde_json::from_str(raw.trim_start_matches('\u{feff}'))?;
                let blocking_error = session
                    .active_turn_id
                    .as_deref()
                    .filter(|_| session.errors > 0)
                    .and_then(|turn| {
                        old.as_ref()
                            .filter(|old| {
                                old.session.active_turn_id == session.active_turn_id
                                    && old.session.errors == session.errors
                            })
                            .map_or_else(
                                || {
                                    read_blocking_error(&dir.join("events.jsonl"), turn)
                                        .unwrap_or_default()
                                },
                                |old| old.blocking_error,
                            )
                    });
                Ok::<_, io::Error>(Some(Record {
                    stamp,
                    session,
                    blocking_error,
                }))
            })();
            if let Some(record) = result.ok().flatten().or(old) {
                self.records.insert(id.to_string(), record);
            }
        }
        Ok(())
    }

    pub(super) fn poll(
        &mut self,
        profile: &Profile,
        workers: &[Worker],
        governor: &Value,
        now: Time,
    ) -> Result {
        let name = format!("CoS {}", profile.name);
        let report = |status, hint| Result {
            needs: Vec::new(),
            check: Check::problem(name.clone(), status, hint),
        };
        let Some(api) = Api::new(&profile.dir) else {
            return report(
                "API unavailable",
                "Start this CoS profile and enable Local control API in Settings.",
            );
        };
        let Some(health) = api.health() else {
            return report(
                "Unreachable",
                "Check that this CoS profile is running with Local control API enabled.",
            );
        };
        let Some(status) = api.get("/v1/status") else {
            return report(
                "Status unavailable",
                "Check the connection in this CoS profile.",
            );
        };
        if self
            .checked_login
            .is_none_or(|last| now - last >= Duration::seconds(15))
        {
            self.signed_in = debug_eval(
                profile,
                "window.api.getState().then(r => r.ok ? r.data.cosBrowserSignedIn ?? null : null)",
            )
            .and_then(|value| value.as_bool());
            self.checked_login = Some(now);
        }
        let check = connection(profile, &health, &status, governor, self.signed_in, now);
        if self.refresh(profile).is_err() {
            return if check.hint.is_some() {
                Result {
                    needs: Vec::new(),
                    check,
                }
            } else {
                report(
                    "Sessions unavailable",
                    "Check this CoS profile's session folder.",
                )
            };
        }
        let projects = read_json(&profile.dir.join("state/projects.json"));
        let blocked = read_json(&profile.dir.join("state/blocked-chats.json"));
        let blocked: std::collections::HashSet<_> = array(&blocked["entries"])
            .iter()
            .filter_map(|row| text(row, "conversationId"))
            .collect();
        let started = date(&health, "startedAt");
        let mut needs = Vec::new();
        for (id, record) in &self.records {
            let session = &record.session;
            if session.active_turn_id.is_some()
                && session
                    .conversation_id
                    .as_deref()
                    .is_some_and(|id| blocked.contains(id))
            {
                continue;
            }
            let Some((at, reason)) = session.blocker(record.blocking_error, started, now) else {
                continue;
            };
            if reason == "Waiting for tool approval" && status["bridge"]["present"] != true {
                continue;
            }
            let worker = workers
                .iter()
                .filter(|worker| {
                    worker.profile == Some(profile.name) && worker.session.as_deref() == Some(id)
                })
                .max_by_key(|worker| worker.since);
            let project = session
                .project_id
                .as_deref()
                .and_then(|id| array(&projects).iter().find(|project| project["id"] == id))
                .map(|project| label(project, "name", ""))
                .filter(|name| !name.is_empty())
                .or_else(|| worker.map(|worker| worker.project.clone()))
                .unwrap_or_default();
            needs.push(Need {
                id: format!("cos:{}/{}", profile.name, id),
                source: name.clone(),
                title: session.title.as_deref().filter(|title| !title.trim().is_empty())
                    .unwrap_or("ChatGPT session").into(),
                title_info: Some(crate::projects::TitleInfo {
                    worker_title: worker.map(|worker| worker.title.clone()),
                    session_title: (session.title_source.as_deref() != Some("fallback"))
                        .then(|| session.title.clone()).flatten(),
                    ..Default::default()
                }),
                project,
                at,
                active: session.active_turn_id.is_some(),
                reason: reason.into(),
                target: Target::Cos(profile.name, Some(id.clone())),
            });
        }
        Result { check, needs }
    }
}

fn connection(
    profile: &Profile,
    health: &Value,
    status: &Value,
    governor: &Value,
    signed_in: Option<bool>,
    now: Time,
) -> Check {
    let name = format!("CoS {}", profile.name);
    let problem = |status, hint| Check::problem(name.clone(), status, hint);
    let bridge = &status["bridge"];
    let config = read_json(&profile.dir.join("config.json"));
    let logged_out = if config["ui"]["chatBrowser"] == "cos" {
        bridge["signedIn"].as_bool().or(signed_in) == Some(false)
    } else {
        bridge["signedIn"] == false
            || read_json(&profile.dir.join("browser-proof.json"))["external"]["signedOutAt"]
                .is_number()
    };
    if logged_out {
        return problem(
            "Signed out",
            "Sign in to ChatGPT in this CoS profile's browser.",
        );
    }
    if health["actions"]["enabled"] != true {
        return problem(
            "Actions off",
            "Enable Allow actions in this CoS profile's Settings.",
        );
    }
    if bridge["running"] != true || bridge["paired"] != true || bridge["present"] != true {
        return problem(
            "Browser disconnected",
            "Open the ChatGPT browser from this CoS profile.",
        );
    }
    match text(&status["connection"], "state") {
        Some("connected") => {}
        Some("auth-failed") => {
            return problem(
                "Connection authorization failed",
                "Reconnect the tunnel in this CoS profile.",
            )
        }
        Some("offline") => {
            return problem(
                "OpenAI unreachable",
                "Check the connection in this CoS profile.",
            )
        }
        _ => {
            return problem(
                "Tunnel disconnected",
                "Connect this CoS profile from its tray menu.",
            )
        }
    }
    if let Some(hold) = governor
        .as_object()
        .and_then(|profiles| {
            profiles.iter().find(|(path, _)| {
                Path::new(path)
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&profile.dir.to_string_lossy())
            })
        })
        .map(|(_, hold)| hold)
    {
        if let Some(until) = milliseconds(hold, "cooldownUntil").filter(|until| *until > now) {
            let mut check = problem(
                "New chats cooling down",
                "Wait for the cooldown or use another profile.",
            );
            check.until = Some(until);
            return check;
        }
    }
    Check::ready(name, "Connected")
}

pub(crate) fn focus(profile: &Profile, session: Option<&str>) -> std::result::Result<(), String> {
    let api = Api::new(&profile.dir).ok_or("CoS is unavailable")?;
    api.health().ok_or("CoS is unavailable")?;
    if session.is_some_and(|id| reveal_session(profile, id)) {
        return Ok(());
    }
    focus_window(api.pid)
}

pub(crate) fn open_session(profile: &Profile, id: &str) -> std::result::Result<(), String> {
    let api = Api::new(&profile.dir).ok_or("Open the matching CoS profile and try again.")?;
    api.health().ok_or("Open the matching CoS profile and try again.")?;
    reveal_session(profile, id)
        .then_some(())
        .ok_or_else(|| "CoS could not open this chat in its configured browser.".into())
}

fn reveal_session(profile: &Profile, id: &str) -> bool {
    if !safe_id(id) {
        return false;
    }
    let expression = format!("window.api.openSessionChat('{id}').then(r => r.ok && r.data === true)");
    debug_eval(profile, &expression).and_then(|value| value.as_bool()) == Some(true)
}

#[cfg(windows)]
fn focus_window(pid: u32) -> std::result::Result<(), String> {
    use windows_sys::core::BOOL;
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
        IsWindowVisible, SetForegroundWindow, ShowWindowAsync, SW_RESTORE,
    };
    struct Window {
        pid: u32,
        hwnd: HWND,
    }
    unsafe extern "system" fn find(hwnd: HWND, data: LPARAM) -> BOOL {
        // EnumWindows calls back synchronously for the lifetime of the stack value.
        let target = unsafe { &mut *(data as *mut Window) };
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if pid != target.pid {
            return 1;
        }
        let mut title = [0u16; 128];
        let len = unsafe { GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32) };
        if len <= 0
            || !String::from_utf16_lossy(&title[..len as usize])
                .eq_ignore_ascii_case("Chat On Steroids")
        {
            return 1;
        }
        target.hwnd = hwnd;
        0
    }
    let mut target = Window {
        pid,
        hwnd: std::ptr::null_mut(),
    };
    unsafe { EnumWindows(Some(find), &mut target as *mut Window as LPARAM) };
    if target.hwnd.is_null() {
        return Err("Open this CoS profile from its tray menu.".into());
    }
    unsafe {
        if IsIconic(target.hwnd) != 0 || IsWindowVisible(target.hwnd) == 0 {
            ShowWindowAsync(target.hwnd, SW_RESTORE);
        }
        BringWindowToTop(target.hwnd);
        if SetForegroundWindow(target.hwnd) == 0 {
            return Err("Select this CoS profile in the taskbar.".into());
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn focus_window(_: u32) -> std::result::Result<(), String> {
    Err("Open the chat in CoS.".into())
}

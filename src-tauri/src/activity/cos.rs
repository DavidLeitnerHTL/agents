use super::{
    array, label, milliseconds, read_json, text, Check, Need, Target, Time, Value, Worker,
};
use chrono::Duration;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration as Timeout, Instant};

pub(super) const APPROVAL_WAIT: &str =
    "ChatGPT is waiting for you to allow or deny a tool call in this chat. Nothing continues until you answer it there.";
pub(super) const APPROVAL_ANSWERED: &str =
    "The tool approval ChatGPT asked for in this chat was answered.";

pub(super) struct Profile {
    pub(super) name: &'static str,
    pub(super) dir: PathBuf,
    pub(super) debug_port: Option<u16>,
}

pub(super) struct Result {
    pub(super) needs: Vec<Need>,
    pub(super) check: Check,
}

#[derive(Default)]
pub(super) struct Sessions {
    active: HashSet<String>,
    inspected: HashMap<String, Inspection>,
    signed_in: Option<bool>,
    checked_login: Option<Time>,
    older_cursor: Option<String>,
    next_older_scan: Option<Time>,
}

struct Inspection {
    turn: String,
    updated: i64,
    checked: Time,
    blocker: Option<(Time, &'static str)>,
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

pub(super) fn approval_since(events: &Value, turn: &str) -> Option<Time> {
    let newest = array(&events["events"])
        .iter()
        .filter(|event| event["turnId"] == turn && event["kind"] == "progress")
        .filter(|event| {
            matches!(
                text(&event["message"], "text"),
                Some(APPROVAL_WAIT | APPROVAL_ANSWERED)
            )
        })
        .max_by_key(|event| event["seq"].as_u64())?;
    (newest["message"]["text"] == APPROVAL_WAIT)
        .then(|| milliseconds(newest, "time"))
        .flatten()
}

fn inspect(detail: &Value, events: &Value, now: Time) -> Option<(Time, &'static str)> {
    if detail["live"]["blocked"] == "blocked" {
        return None;
    }
    let turn = text(&detail["live"], "activeTurnId")?;
    if let Some(at) = approval_since(events, turn) {
        return Some((at, "Waiting for tool approval"));
    }
    let event = array(&events["events"])
        .iter()
        .filter(|row| row["turnId"] == turn && row["kind"] == "chat_error")
        .max_by_key(|row| row["seq"].as_u64())?;
    (event["blocking"] == true && event["recoverable"] != true)
        .then(|| (milliseconds(event, "time").unwrap_or(now), "Chat error"))
}

fn cursor_valid(cursor: &str) -> bool {
    cursor
        .split_once('.')
        .is_some_and(|(time, id)| time.parse::<u64>().is_ok() && safe_id(id))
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
    fn list(
        &mut self,
        api: &Api,
        now: Time,
        workers: &[Worker],
        profile: &Profile,
    ) -> Option<BTreeMap<String, Value>> {
        let cutoff = now - Duration::hours(24);
        let mut rows = BTreeMap::new();
        let mut page = api.get("/v1/sessions?limit=50")?;
        let mut known = self.active.clone();
        known.extend(
            workers
                .iter()
                .filter(|worker| worker.profile == Some(profile.name))
                .filter_map(|worker| worker.session.clone()),
        );
        for _ in 0..100 {
            let sessions = page["sessions"].as_array()?;
            let older = sessions
                .last()
                .and_then(|row| milliseconds(row, "updatedAt"))
                .is_some_and(|at| at < cutoff);
            for row in sessions {
                if let Some(id) = text(row, "id").filter(|id| safe_id(id)) {
                    known.remove(id);
                    if text(row, "activeTurnId").is_some()
                        || milliseconds(row, "updatedAt").is_some_and(|at| at >= cutoff)
                    {
                        rows.insert(id.to_string(), row.clone());
                    }
                }
            }
            let Some(cursor) = text(&page, "nextCursor").filter(|cursor| cursor_valid(cursor))
            else {
                break;
            };
            if older {
                if self.next_older_scan.is_none_or(|next| next <= now) {
                    if let Some(page) = api.get(&format!(
                        "/v1/sessions?limit=50&cursor={}",
                        self.older_cursor.as_deref().unwrap_or(cursor)
                    )) {
                        for row in array(&page["sessions"]) {
                            if let Some(id) = text(row, "id").filter(|id| safe_id(id)) {
                                known.remove(id);
                                if text(row, "activeTurnId").is_some() {
                                    rows.entry(id.to_string()).or_insert_with(|| row.clone());
                                }
                            }
                        }
                        self.older_cursor = text(&page, "nextCursor")
                            .filter(|cursor| cursor_valid(cursor))
                            .map(str::to_string);
                        if self.older_cursor.is_none() {
                            self.next_older_scan = Some(now + Duration::minutes(5));
                        }
                    }
                }
                break;
            }
            page = api.get(&format!("/v1/sessions?limit=50&cursor={cursor}"))?;
        }
        // Keep checking known active chats after they fall out of the recent pages.
        for id in known.into_iter().filter(|id| safe_id(id.as_str())) {
            if let Some(detail) = api.get(&format!("/v1/sessions/{id}")) {
                rows.insert(id, detail["session"].clone());
            }
        }
        Some(rows)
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
        let Some(rows) = self.list(&api, now, workers, profile) else {
            return Result {
                needs: Vec::new(),
                check: if check.hint.is_some() {
                    check
                } else {
                    Check::problem(
                        name,
                        "Sessions unavailable",
                        "Check Local control API in this CoS profile.",
                    )
                },
            };
        };
        let projects = read_json(&profile.dir.join("state/projects.json"));
        let source = name;
        let mut needs = Vec::new();
        self.active.clear();
        for (id, session) in rows {
            let turn = text(&session, "activeTurnId");
            let finding = if let Some(turn) = turn {
                self.active.insert(id.clone());
                let updated = session["updatedAt"].as_i64().unwrap_or_default();
                if self.inspected.get(&id).is_none_or(|old| {
                    old.turn != turn
                        || old.updated != updated
                        || now - old.checked >= Duration::seconds(10)
                }) {
                    let blocker = api.get(&format!("/v1/sessions/{id}?live=1")).and_then(
                        |detail| {
                            if detail["live"]["activeTurnId"] != turn {
                                return None;
                            }
                            let events = api.get(&format!(
                                "/v1/sessions/{id}/events?kinds=progress,chat_error&limit=100"
                            ))?;
                            let blocker = inspect(&detail, &events, now)?;
                            if blocker.1 == "Waiting for tool approval" {
                                let expression = format!(
                                    "window.api.approvalCard('{id}').then(r => r.ok ? r.data !== null : null)"
                                );
                                if debug_eval(profile, &expression)
                                    .and_then(|value| value.as_bool())
                                    == Some(false)
                                {
                                    return None;
                                }
                            }
                            Some(blocker)
                        },
                    );
                    self.inspected.insert(
                        id.clone(),
                        Inspection {
                            turn: turn.into(),
                            updated,
                            checked: now,
                            blocker,
                        },
                    );
                }
                self.inspected.get(&id).and_then(|old| old.blocker)
            } else {
                let reason = match text(&session, "lastTurnOutcome") {
                    Some("failed") => Some("Chat error"),
                    Some("stalled") => Some("Chat stalled"),
                    Some("interrupted") => Some("Chat interrupted"),
                    _ => None,
                };
                milliseconds(&session, "lastTurnEndAt")
                    .zip(reason)
                    .filter(|(at, _)| *at <= now && now - *at <= Duration::hours(24))
            };
            let Some((at, reason)) = finding else {
                continue;
            };
            let worker = workers.iter().find(|worker| {
                worker.profile == Some(profile.name) && worker.session.as_deref() == Some(&id)
            });
            let project = text(&session, "projectId")
                .and_then(|id| array(&projects).iter().find(|project| project["id"] == id))
                .map(|project| label(project, "name", ""))
                .filter(|name| !name.is_empty())
                .or_else(|| worker.map(|worker| worker.project.clone()))
                .unwrap_or_default();
            needs.push(Need {
                id: format!("cos:{}/{}", profile.name, id),
                source: source.clone(),
                title: label(&session, "title", "ChatGPT session"),
                project,
                at,
                reason: reason.into(),
                target: Target::Cos(profile.name, Some(id)),
            });
        }
        self.inspected.retain(|id, _| self.active.contains(id));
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

pub(super) fn focus(profile: &Profile, session: Option<&str>) -> std::result::Result<(), String> {
    let api = Api::new(&profile.dir).ok_or("CoS is unavailable")?;
    api.health().ok_or("CoS is unavailable")?;
    if let Some(id) = session.filter(|id| safe_id(id)) {
        let expression =
            format!("window.api.openSessionChat('{id}').then(r => r.ok && r.data === true)");
        if debug_eval(profile, &expression).and_then(|value| value.as_bool()) == Some(true) {
            return Ok(());
        }
    }
    focus_window(api.pid)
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

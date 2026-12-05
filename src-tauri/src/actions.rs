//! Sends an action (focus, transcript, stop) to V-Notch's loopback server.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

/// POSTs `{"kind","id"}` with the snapshot's token. Only loopback URLs are accepted.
/// Errors carry text the window can show as is.
pub fn post(url: &str, token: &str, kind: &str, id: &str) -> Result<(), String> {
    let refused = || "Only loopback addresses are allowed".to_string();
    let (address, path) = loopback(url).ok_or_else(refused)?;
    let body = serde_json::json!({ "kind": kind, "id": id }).to_string();
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\nX-Agents-Token: {token}\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let unreachable = |_| "V-Notch is not reachable".to_string();
    let mut stream = TcpStream::connect_timeout(&address, TIMEOUT).map_err(unreachable)?;
    stream.set_read_timeout(Some(TIMEOUT)).map_err(unreachable)?;
    stream.write_all(request.as_bytes()).map_err(unreachable)?;
    let mut response = Vec::new();
    stream.read_to_end(&mut response).map_err(|_| "V-Notch did not answer".to_string())?;
    let response = String::from_utf8_lossy(&response);
    let status: u16 = response.split(' ').nth(1).and_then(|code| code.parse().ok())
        .ok_or_else(|| "V-Notch did not answer".to_string())?;
    if (200..300).contains(&status) {
        return Ok(());
    }
    let body = response.split_once("\r\n\r\n").map(|(_, body)| body).unwrap_or("");
    let message = serde_json::from_str::<serde_json::Value>(body).ok()
        .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_string));
    Err(message.unwrap_or_else(|| format!("V-Notch answered {status}")))
}

const TIMEOUT: Duration = Duration::from_secs(3);

/// `http://127.0.0.1:47833/path` -> (127.0.0.1:47833, "/path"); anything not on loopback -> None.
fn loopback(url: &str) -> Option<(SocketAddr, String)> {
    let rest = url.strip_prefix("http://")?;
    let (host_port, path) = match rest.split_once('/') {
        Some((host_port, path)) => (host_port, format!("/{path}")),
        None => (rest, "/".to_string()),
    };
    let (host, port) = host_port.rsplit_once(':')?;
    if host != "127.0.0.1" && host != "localhost" {
        return None;
    }
    Some((SocketAddr::from(([127, 0, 0, 1], port.parse::<u16>().ok()?)), path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// Accepts one request, answers with `response` and hands the raw request back.
    fn one_shot(response: &'static str) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/vnotch/agents/action", listener.local_addr().unwrap().port());
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut buf = [0u8; 1024];
            loop {
                let n = stream.read(&mut buf).unwrap();
                request.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&request).to_string();
                if let Some(end) = text.find("\r\n\r\n") {
                    let length = text.lines().find_map(|l| l.strip_prefix("Content-Length: ")).map(|v| v.trim().parse::<usize>().unwrap()).unwrap_or(0);
                    if request.len() >= end + 4 + length { break; }
                }
                if n == 0 { break; }
            }
            stream.write_all(response.as_bytes()).unwrap();
            String::from_utf8(request).unwrap()
        });
        (url, handle)
    }

    #[test]
    fn posts_token_and_body() {
        let (url, server) = one_shot("HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n");
        assert_eq!(post(&url, "abc123", "stop", "codex-1-ab12"), Ok(()));
        let request = server.join().unwrap();
        assert!(request.starts_with("POST /vnotch/agents/action HTTP/1.1\r\n"));
        assert!(request.contains("\r\nX-Agents-Token: abc123\r\n"));
        assert!(request.ends_with("\r\n\r\n{\"id\":\"codex-1-ab12\",\"kind\":\"stop\"}"));
    }

    #[test]
    fn maps_404_error() {
        let (url, _server) = one_shot("HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: 28\r\n\r\n{\"error\":\"Already finished\"}");
        assert_eq!(post(&url, "t", "focus", "x"), Err("Already finished".to_string()));
    }

    #[test]
    fn unreachable_vnotch_is_said_plainly() {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        assert_eq!(post(&format!("http://127.0.0.1:{port}/vnotch/agents/action"), "t", "focus", "x"),
            Err("V-Notch is not reachable".to_string()));
    }

    #[test]
    fn rejects_non_loopback_url() {
        assert_eq!(post("http://example.com:80/x", "t", "focus", "x"), Err("Only loopback addresses are allowed".to_string()));
    }
}

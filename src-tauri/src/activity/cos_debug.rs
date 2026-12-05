use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};
use windows_sys::Win32::Security::Cryptography::{
    BCryptGenRandom, CryptBinaryToStringA, CryptHashCertificate, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
    CALG_SHA1, CRYPT_STRING_BASE64, CRYPT_STRING_NOCRLF,
};

const TIMEOUT: Duration = Duration::from_millis(1500);

struct DeadlineStream(TcpStream, Instant);

impl Read for DeadlineStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let remaining = self.1.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        self.0.set_read_timeout(Some(remaining))?;
        self.0.read(buf)
    }
}

fn random<const N: usize>() -> Option<[u8; N]> {
    let mut bytes = [0; N];
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            bytes.as_mut_ptr(),
            N as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    (status == 0).then_some(bytes)
}

fn base64(bytes: &[u8]) -> Option<String> {
    let mut encoded = [0; 64];
    let mut len = encoded.len() as u32;
    let result = unsafe {
        CryptBinaryToStringA(
            bytes.as_ptr(),
            bytes.len() as u32,
            CRYPT_STRING_BASE64 | CRYPT_STRING_NOCRLF,
            encoded.as_mut_ptr(),
            &mut len,
        )
    };
    (result != 0).then(|| {
        String::from_utf8_lossy(&encoded[..len as usize])
            .trim_end_matches('\0')
            .into()
    })
}

fn accept_key(key: &str) -> Option<String> {
    let data = format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    let mut hash = [0; 20];
    let mut len = hash.len() as u32;
    let result = unsafe {
        CryptHashCertificate(
            0,
            CALG_SHA1,
            0,
            data.as_ptr(),
            data.len() as u32,
            hash.as_mut_ptr(),
            &mut len,
        )
    };
    (result != 0 && len as usize == hash.len())
        .then(|| base64(&hash))
        .flatten()
}

fn send(stream: &mut TcpStream, opcode: u8, message: &[u8]) -> Option<()> {
    let mask = random::<4>()?;
    let len = u16::try_from(message.len()).ok()?;
    let mut frame = vec![0x80 | opcode];
    if len < 126 {
        frame.push(0x80 | len as u8);
    } else {
        frame.push(0x80 | 126);
        frame.extend(len.to_be_bytes());
    }
    frame.extend(mask);
    frame.extend(
        message
            .iter()
            .enumerate()
            .map(|(index, byte)| byte ^ mask[index % 4]),
    );
    stream.write_all(&frame).ok()
}

/// One fixed CoS renderer API call over its existing loopback debugger.
pub(super) fn evaluate(port: u16, path: &str, expression: &str) -> Option<Value> {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let deadline = Instant::now() + TIMEOUT;
    let mut stream = TcpStream::connect_timeout(&address, TIMEOUT).ok()?;
    stream.set_write_timeout(Some(TIMEOUT)).ok()?;
    let key = base64(&random::<16>()?)?;
    write!(stream, "GET {path} HTTP/1.1\r\nHost: {address}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n").ok()?;
    let mut socket = BufReader::new(DeadlineStream(stream, deadline));
    let mut header = String::new();
    {
        let mut bounded = socket.by_ref().take(8192);
        bounded.read_line(&mut header).ok()?;
        if header.split_whitespace().nth(1)? != "101" {
            return None;
        }
        let expected = accept_key(&key)?;
        let mut accepted = false;
        loop {
            header.clear();
            if bounded.read_line(&mut header).ok()? == 0 {
                return None;
            }
            if header == "\r\n" {
                break;
            }
            accepted |= header.split_once(':').is_some_and(|(name, value)| {
                name.eq_ignore_ascii_case("Sec-WebSocket-Accept") && value.trim() == expected
            });
        }
        if !accepted {
            return None;
        }
    }
    let command = json!({
        "id": 1, "method": "Runtime.evaluate",
        "params": { "expression": expression, "awaitPromise": true, "returnByValue": true }
    })
    .to_string();
    send(&mut socket.get_mut().0, 1, command.as_bytes())?;
    let mut message = Vec::new();
    for _ in 0..16 {
        let mut head = [0; 2];
        socket.read_exact(&mut head).ok()?;
        let opcode = head[0] & 15;
        if head[0] & 0x70 != 0 || head[1] & 0x80 != 0 || head[1] == 127 {
            return None;
        }
        let size = if head[1] == 126 {
            let mut size = [0; 2];
            socket.read_exact(&mut size).ok()?;
            usize::from(u16::from_be_bytes(size))
        } else {
            usize::from(head[1])
        };
        if message.len() + size > 32_768 || (opcode >= 8 && (size > 125 || head[0] & 0x80 == 0)) {
            return None;
        }
        let mut payload = vec![0; size];
        socket.read_exact(&mut payload).ok()?;
        match opcode {
            0 | 1 => message.extend(payload),
            9 => {
                send(&mut socket.get_mut().0, 10, &payload)?;
                continue;
            }
            10 => continue,
            _ => return None,
        }
        if head[0] & 0x80 == 0 {
            continue;
        }
        let reply: Value = serde_json::from_slice(&message).ok()?;
        if reply["id"] == 1 {
            return reply.pointer("/result/result/value").cloned();
        }
        message.clear();
    }
    None
}

#[cfg(test)]
mod tests {
    #[test]
    fn websocket_key_matches_rfc_example() {
        assert_eq!(
            super::accept_key("dGhlIHNhbXBsZSBub25jZQ==").as_deref(),
            Some("s3pPLMBiTxaQ9kYGzzhZRbK+xOo=")
        );
    }
}

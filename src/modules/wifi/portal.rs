//! Zero-heap, host-testable Captive Portal HTTP module.
//! Mirrors webui.rs socket/buffer style and SD RPC pattern.

use core::fmt::Write as _;
use core::sync::atomic::{AtomicU32, Ordering};
use heapless::String;

pub static PORTAL_CAPTURED_COUNT: AtomicU32 = AtomicU32::new(0);

const DEFAULT_PORTAL_HTML: &str = r#"<!doctype html>
<html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Wi-Fi Login</style>
<script>function login(){const f=document.forms[0];f.submit();}window.onload=login;</script>
</head><body style="background:#0d1117;color:#e6edf3;font:14px/1.4 monospace;min-height:100vh;padding:16px"><div style="max-width:400px;margin:auto"><h2 style="color:#2dd4bf;margin-bottom:12px">Wi-Fi Login</h2><form method="POST" action="/login" style="background:#161b22;border:1px solid #30363d;border-radius:6px;padding:24px"><div style="margin-bottom:16px"><label style="display:block;margin-bottom:4px">User</label><input name="user" type="text" required style="width:100%;padding:6px;margin-bottom:4px;background:#0d1117;color:#e6edf3;border:1px solid #30363d;border-radius:4px"></div><div style="margin-bottom:16px"><label style="display:block;margin-bottom:4px">Password</label><input name="pass" type="password" required style="width:100%;padding:6px;margin-bottom:4px;background:#0d1117;color:#e6edf3;border:1px solid #30363d;border-radius:4px"></div><button type="submit" style="background:#2dd4bf;color:#0d1117;border:none;border-radius:4px;padding:8px 16px;font:inherit">Connect</button></form></div></body></html>"#;

/// Returns true for common OS captive-portal probe paths.
pub fn is_captive_probe(path: &str) -> bool {
    const PROBES: &[&str] = &[
        "/generate_204",
        "/gen_204",
        "/hotspot-detect.html",
        "/connecttest.txt",
        "/ncsi.txt",
        "/redirect",
        "/canonical.html",
    ];
    PROBES.iter().any(|&p| p == path)
}

/// Parses `application/x-www-form-urlencoded` body for `user=` or `email=`
/// and `pass=` or `password=`. Decodes `+` to space and `%XX` hex escapes.
/// Returns `None` if password is missing or empty.
pub fn parse_portal_creds(body: &str) -> Option<(String<64>, String<64>)> {
    let mut user = String::<64>::new();
    let mut pass = String::<64>::new();
    let mut found_pass = false;

    for pair in body.split(&['&', '\n', '\r'][..]) {
        if let Some((k, v)) = pair.split_once('=') {
            let k = k.trim();
            let v = v.trim();
            let decoded = decode_url(v);

            if k.eq_ignore_ascii_case("user") || k.eq_ignore_ascii_case("email") {
                if decoded.len() < 64 {
                    user = decoded;
                }
            } else if k.eq_ignore_ascii_case("pass") || k.eq_ignore_ascii_case("password") {
                if !decoded.is_empty() && decoded.len() < 64 {
                    pass = decoded;
                    found_pass = true;
                }
            }
        }
    }

    if !found_pass || pass.is_empty() {
        return None;
    }
    Some((user, pass))
}

/// Decodes a URL-encoded string, handling `+` as space and `%XX` hex escapes.
fn decode_url(input: &str) -> String<64> {
    let mut out = String::<64>::new();
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                let _ = out.push(' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    let ch = (hi << 4) | lo;
                    if (0x20..=0x7F).contains(&ch) {
                        let _ = out.push(ch as char);
                    }
                    i += 3;
                } else {
                    i += 1;
                }
            }
            b if (0x20..=0x7F).contains(&b) => {
                let _ = out.push(b as char);
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }
    out
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Formats `"SSID=<ssid> | USER=<user> | PASS=<pass>\n"`, stripping `\r` and `\n` from inputs.
pub fn format_cred_line(ssid: &str, user: &str, pass: &str) -> String<192> {
    let ssid = ssid.trim_end_matches('\n').trim_end_matches('\r');
    let user = user.trim_end_matches('\n').trim_end_matches('\r');
    let pass = pass.trim_end_matches('\n').trim_end_matches('\r');
    let mut out = String::<192>::new();
    let _ = write!(out, "SSID={} | USER={} | PASS={}\n", ssid, user, pass);
    out
}

#[cfg(all(target_arch = "xtensa", has_board_feature, feature = "has-wifi"))]
pub async fn run_portal_server(stack: embassy_net::Stack<'static>, ssid: &str) {
    use embassy_net::tcp::TcpSocket;
    use embassy_time::{Duration, Instant};

    const TCP_BUF_LEN: usize = 1024;
    const REQ_BUF_LEN: usize = 2048;
    const PORTAL_PORT: u16 = 80;

    static mut RX_BUF: [u8; TCP_BUF_LEN] = [0u8; TCP_BUF_LEN];
    static mut TX_BUF: [u8; TCP_BUF_LEN] = [0u8; TCP_BUF_LEN];
    static mut REQ_BUF: [u8; REQ_BUF_LEN] = [0u8; REQ_BUF_LEN];

    let mut socket = TcpSocket::new(stack, &mut RX_BUF, &mut TX_BUF);
    let _ = socket.accept(PORTAL_PORT).await;

    loop {
        let req_deadline = Instant::now() + Duration::from_secs(15);
        let mut total = 0usize;
        let mut hdr_end: Option<usize> = None;

        while total < REQ_BUF_LEN {
            let Some(n) = embassy_time::with_timeout(
                Duration::from_secs(3),
                socket.read(&mut REQ_BUF[total..]),
            )
            .await
            else {
                break;
            };
            if n == 0 {
                break;
            }
            total += n;
            if let Some(pos) = REQ_BUF[..total].windows(4).position(|w| w == b"\r\n\r\n") {
                hdr_end = Some(pos + 4);
                break;
            }
        }

        if hdr_end.is_none() && total >= REQ_BUF_LEN {
            let _ = simple_response(&mut socket, "431 Request Header Fields Too Large", b"headers too large").await;
        } else if let Some(end) = hdr_end {
            if let Ok(hdr_str) = core::str::from_utf8(&REQ_BUF[..end]) {
                let first_line = hdr_str.lines().next().unwrap_or("");
                let mut parts = first_line.split_whitespace();
                let method = parts.next().unwrap_or("");
                let target = parts.next().unwrap_or("/");
                let route = target.split('?').next().unwrap_or(target);

                match (method, route) {
                    ("GET", "/") => {
                        let _ = simple_response(&mut socket, "200 OK", DEFAULT_PORTAL_HTML.as_bytes()).await;
                    }
                    ("GET", p) if is_captive_probe(p) => {
                        let _ = simple_redirect(&mut socket).await;
                    }
                    ("GET", "/login") | ("POST", "/login") => {
                        if method == "POST" {
                            let content_len = portal_parse_content_length(hdr_str);
                            let body_start = end..total;
                            let body = &REQ_BUF[body_start];
                            let body_str = match core::str::from_utf8(body) {
                                Ok(s) => s,
                                Err(_) => {
                                    let _ = simple_response(&mut socket, "400 Bad Request", b"bad utf8").await;
                                    continue;
                                }
                            };
                            if let Some((user, pass)) = parse_portal_creds(body_str) {
                                PORTAL_CAPTURED_COUNT.fetch_add(1, Ordering::Relaxed);
                                let cred_line = format_cred_line(ssid, &user, &pass);
                                // SD RPC append to /ether/CREDS.TXT (mirror webui.rs pattern)
                                let mut path: String<128> = String::new();
                                let _ = path.push_str("/ether");
                                let mut filename: String<64> = String::new();
                                let _ = filename.push_str("CREDS.TXT");
                                let buf: [u8; 512] = [0u8; 512];
                                let n = buf.len();
                                if n > 0 {
                                    let _ = webui_sd_rpc_write(
                                        &buf[..n],
                                        webui_sd_rpc_write::WriteChunk {
                                            path,
                                            filename,
                                            len: n as u16,
                                            truncate: false,
                                        },
                                    )
                                    .await;
                                }
                                let _ = simple_response(&mut socket, "200 OK", b"Connecting...").await;
                            } else {
                                let _ = simple_response(&mut socket, "400 Bad Request", b"invalid creds").await;
                            }
                        } else {
                            // GET /login — serve the portal HTML
                            let _ = simple_response(&mut socket, "200 OK", DEFAULT_PORTAL_HTML.as_bytes()).await;
                        }
                    }
                    _ => {
                        let _ = simple_redirect(&mut socket).await;
                    }
                }
            } else {
                let _ = simple_response(&mut socket, "400 Bad Request", b"bad utf8").await;
            }
        }

        if embassy_time::with_timeout(Duration::from_secs(5), socket.flush()).await.is_err() {
            socket.abort();
        } else {
            socket.close();
        }
        embassy_futures::yield_now().await;
    }
}

#[cfg(all(target_arch = "xtensa", has_board_feature, feature = "has-wifi"))]
async fn simple_response(socket: &mut TcpSocket<'_>, status: &str, body: &[u8]) -> Result<(), ()> {
    let mut hdr: String<192> = String::new();
    let _ = write!(
        hdr,
        "HTTP/1.1 {}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        status,
        body.len()
    );
    if embassy_time::with_timeout(Duration::from_secs(5), socket.write(hdr.as_bytes())).await.is_ok() {
        let _ = embassy_time::with_timeout(Duration::from_secs(5), socket.write(body)).await;
    }
    Ok(())
}

#[cfg(all(target_arch = "xtensa", has_board_feature, feature = "has-wifi"))]
async fn simple_redirect(socket: &mut TcpSocket<'_>) -> Result<(), ()> {
    let mut hdr: String<192> = String::new();
    let _ = write!(
        hdr,
        "HTTP/1.1 302 Found\r\nLocation: http://192.168.4.1/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    if embassy_time::with_timeout(Duration::from_secs(5), socket.write(hdr.as_bytes())).await.is_ok() {
        let _ = embassy_time::with_timeout(Duration::from_secs(5), socket.write(b"")).await;
    }
    Ok(())
}

#[cfg(all(target_arch = "xtensa", has_board_feature, feature = "has-wifi"))]
fn portal_parse_content_length(hdr: &str) -> usize {
    for line in hdr.lines() {
        if let Some((k, v)) = line.split_once(':') && k.trim().eq_ignore_ascii_case("content-length") {
            return v.trim().parse().unwrap_or(0);
        }
    }
    0
}

// ---------- tests ----------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_portal_creds_url_encoded() {
        let body = "user=admin%40admin&pass=secret%21";
        let result = parse_portal_creds(body);
        assert!(result.is_some());
        let (user, pass) = result.unwrap();
        assert_eq!(user.as_str(), "admin@admin");
        assert_eq!(pass.as_str(), "secret!");
    }

    #[test]
    fn parse_portal_creds_rejects_empty_password() {
        let body = "user=admin&pass=";
        let result = parse_portal_creds(body);
        assert!(result.is_none());

        let body2 = "pass=";
        let result2 = parse_portal_creds(body2);
        assert!(result2.is_none());
    }

    #[test]
    fn parse_portal_creds_rejects_missing_password() {
        let body = "user=admin";
        let result = parse_portal_creds(body);
        assert!(result.is_none());
    }

    #[test]
    fn is_captive_probe_matches() {
        assert!(is_captive_probe("/generate_204"));
        assert!(is_captive_probe("/gen_204"));
        assert!(is_captive_probe("/hotspot-detect.html"));
        assert!(is_captive_probe("/connecttest.txt"));
        assert!(is_captive_probe("/ncsi.txt"));
        assert!(is_captive_probe("/redirect"));
        assert!(is_captive_probe("/canonical.html"));

        assert!(!is_captive_probe("/"));
        assert!(!is_captive_probe("/login"));
        assert!(!is_captive_probe("/other"));
    }

    #[test]
    fn format_cred_line_formatting() {
        let line = format_cred_line("MySSID", "admin", "password123");
        let expected = "SSID=MySSID | USER=admin | PASS=password123\n";
        assert_eq!(line.as_str(), expected);

        // Test newline stripping
        let line2 = format_cred_line("MySSID\r\n", "admin\n", "password\r");
        let expected2 = "SSID=MySSID | USER=admin | PASS=password\n";
        assert_eq!(line2.as_str(), expected2);
    }
}
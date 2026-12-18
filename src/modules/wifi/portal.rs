//! Zero-heap, host-testable Captive Portal HTTP module.
//! Mirrors webui.rs socket/buffer style and SD RPC pattern.

use core::fmt::Write as _;
use core::sync::atomic::AtomicU32;
use heapless::String;

pub static PORTAL_CAPTURED_COUNT: AtomicU32 = AtomicU32::new(0);

const DEFAULT_PORTAL_HTML: &str = r#"<!doctype html>
<html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Wi-Fi Login</title>
</head><body style="background:#0d1117;color:#e6edf3;font:14px/1.4 monospace;min-height:100vh;padding:16px"><div style="max-width:400px;margin:auto"><h2 style="color:#2dd4bf;margin-bottom:12px">Wi-Fi Login</h2><form method="POST" action="/login" style="background:#161b22;border:1px solid #30363d;border-radius:6px;padding:24px"><div style="margin-bottom:16px"><label style="display:block;margin-bottom:4px">User</label><input name="user" type="text" required style="width:100%;padding:6px;margin-bottom:4px;background:#0d1117;color:#e6edf3;border:1px solid #30363d;border-radius:4px"></div><div style="margin-bottom:16px"><label style="display:block;margin-bottom:4px">Password</label><input name="pass" type="password" required style="width:100%;padding:6px;margin-bottom:4px;background:#0d1117;color:#e6edf3;border:1px solid #30363d;border-radius:4px"></div><button type="submit" style="background:#2dd4bf;color:#0d1117;border:none;border-radius:4px;padding:8px 16px;font:inherit">Connect</button></form></div></body></html>"#;

/// Parses an HTTP/1.x request buffer into `(method, route, content_length, header_end)`.
pub fn parse_portal_http_header(raw: &[u8]) -> Option<(&str, &str, usize, usize)> {
    let pos = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let end = pos + 4;
    let hdr_str = core::str::from_utf8(&raw[..end]).ok()?;
    let first_line = hdr_str.lines().next()?;
    let mut parts = first_line.split_whitespace();
    let method = parts.next()?;
    let target = parts.next().unwrap_or("/");
    let route = target.split('?').next().unwrap_or(target);
    let content_len = portal_parse_content_length(hdr_str);
    Some((method, route, content_len, end))
}

pub fn portal_parse_content_length(hdr: &str) -> usize {
    for line in hdr.lines() {
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
        {
            return v.trim().parse().unwrap_or(0);
        }
    }
    0
}

///// Returns true for common OS captive-portal probe paths.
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
use embassy_net::tcp::TcpSocket;
#[cfg(all(target_arch = "xtensa", has_board_feature, feature = "has-wifi"))]
use embassy_time::Duration;
#[cfg(all(target_arch = "xtensa", has_board_feature, feature = "has-wifi"))]
use core::sync::atomic::Ordering;
#[cfg(all(target_arch = "xtensa", has_board_feature, feature = "has-wifi"))]
use crate::sys::bus::{webui_sd_rpc_write, WebUiSdRequest};

#[cfg(all(target_arch = "xtensa", has_board_feature, feature = "has-wifi"))]
pub async fn run_portal_server(stack: embassy_net::Stack<'_>, ssid: &str) {
    let mut scratch = crate::sys::staging::WIFI_HTTP_SCRATCH.lock().await;
    let (rx_buf, rest) = scratch.split_at_mut(1024);
    let (tx_buf, req_buf) = rest.split_at_mut(1024);

    loop {
        let mut socket = TcpSocket::new(stack, rx_buf, tx_buf);
        if socket.accept(80).await.is_err() {
            embassy_futures::yield_now().await;
            continue;
        }

        let mut total = 0usize;
        let mut hdr_end: Option<usize> = None;

        while total < req_buf.len() {
            let match_res = embassy_time::with_timeout(
                Duration::from_secs(3),
                socket.read(&mut req_buf[total..]),
            )
            .await;
            match match_res {
                Ok(Ok(n)) => {
                    if n == 0 {
                        break;
                    }
                    total += n;
                    if let Some(pos) = req_buf[..total].windows(4).position(|w| w == b"\r\n\r\n") {
                        hdr_end = Some(pos + 4);
                        break;
                    }
                }
                Ok(Err(_)) | Err(_) => break,
            }
        }

        if hdr_end.is_none() && total >= req_buf.len() {
            let _ = simple_response(
                &mut socket,
                "431 Request Header Fields Too Large",
                b"headers too large",
            )
            .await;
        } else if hdr_end.is_some() {
            // If POST has remaining body bytes declared by Content-Length, finish reading them.
            if let Some((method, _, content_len, end)) = parse_portal_http_header(&req_buf[..total])
                && method == "POST"
            {
                let target_total = (end + content_len).min(req_buf.len());
                while total < target_total {
                    match embassy_time::with_timeout(
                        Duration::from_secs(3),
                        socket.read(&mut req_buf[total..target_total]),
                    )
                    .await
                    {
                        Ok(Ok(n)) if n > 0 => total += n,
                        _ => break,
                    }
                }
            }

            if let Some((method, route, _content_len, end)) =
                parse_portal_http_header(&req_buf[..total])
            {
                match (method, route) {
                    ("GET", "/") => {
                        let _ = simple_response(
                            &mut socket,
                            "200 OK",
                            DEFAULT_PORTAL_HTML.as_bytes(),
                        )
                        .await;
                    }
                    ("GET", p) if is_captive_probe(p) => {
                        let _ = simple_redirect(&mut socket).await;
                    }
                    ("GET", "/login") | ("POST", "/login") => {
                        if method == "POST" {
                            let body = &req_buf[end..total];
                            if let Ok(body_str) = core::str::from_utf8(body) {
                                if let Some((user, pass)) = parse_portal_creds(body_str) {
                                    PORTAL_CAPTURED_COUNT.fetch_add(1, Ordering::Relaxed);
                                    let cred_line = format_cred_line(ssid, &user, &pass);
                                    let mut path: String<128> = String::new();
                                    let _ = path.push_str("/ether");
                                    let mut filename: String<64> = String::new();
                                    let _ = filename.push_str("CREDS.TXT");
                                    let _ = webui_sd_rpc_write(
                                        cred_line.as_bytes(),
                                        WebUiSdRequest::WriteChunk {
                                            path,
                                            filename,
                                            len: cred_line.as_bytes().len() as u16,
                                            truncate: false,
                                        },
                                    )
                                    .await;
                                    let _ = simple_response(
                                        &mut socket,
                                        "200 OK",
                                        b"Connecting...",
                                    )
                                    .await;
                                } else {
                                    let _ = simple_response(
                                        &mut socket,
                                        "400 Bad Request",
                                        b"invalid creds",
                                    )
                                    .await;
                                }
                            } else {
                                let _ =
                                    simple_response(&mut socket, "400 Bad Request", b"bad utf8")
                                        .await;
                            }
                        } else {
                            // GET /login — serve the portal HTML
                            let _ = simple_response(
                                &mut socket,
                                "200 OK",
                                DEFAULT_PORTAL_HTML.as_bytes(),
                            )
                            .await;
                        }
                    }
                    _ => {
                        let _ = simple_redirect(&mut socket).await;
                    }
                }
            } else {
                let _ = simple_response(&mut socket, "400 Bad Request", b"bad request").await;
            }
        }

        if embassy_time::with_timeout(Duration::from_secs(5), socket.flush())
            .await
            .is_err()
        {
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

    #[test]
    fn parse_portal_http_header_and_html_sanity() {
        let req = b"POST /login?src=ios HTTP/1.1\r\nHost: 192.168.4.1\r\nContent-Length: 21\r\n\r\nuser=alice&pass=12345";
        let (method, route, clen, end) =
            parse_portal_http_header(req).expect("valid HTTP request");
        assert_eq!(method, "POST");
        assert_eq!(route, "/login");
        assert_eq!(clen, 21);
        let body = core::str::from_utf8(&req[end..]).unwrap();
        let (u, p) = parse_portal_creds(body).expect("creds parsed");
        assert_eq!(u.as_str(), "alice");
        assert_eq!(p.as_str(), "12345");

        assert!(DEFAULT_PORTAL_HTML.contains("<title>Wi-Fi Login</title>"));
        assert!(!DEFAULT_PORTAL_HTML.contains("window.onload"));
    }
}
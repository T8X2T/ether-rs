//! Lightweight zero-heap `no_std` HTTP/1.1 WebUI server on TCP port 80 over `embassy_net`.
//!
//! Endpoints:
//! - `GET /` — Dark-themed telemetry dashboard & SD file browser (HTML served from flash).
//! - `GET /api/status` — JSON telemetry (battery/PMIC, free internal DRAM & PSRAM, SD, IP).
//! - `GET /api/list?path=...` — JSON directory listing via `storage_task`.
//! - `GET /api/download?path=...` — Chunked (512 B) streaming download from SD.
//! - `POST /api/upload?path=...` — Chunked (512 B) streaming upload to SD.
//! - `DELETE /api/file?path=...` — Delete file/entry on SD.

use super::{dhcp::ACTIVE_DHCP_LEASES, net::AP_IP};
use crate::{
    hal::power::ChargeState,
    sys::{
        bus::{
            APP_EVENTS, AppEvent, TELEMETRY_SNAPSHOT, WEBUI_SD_REQ, WEBUI_SD_RESP, WebUiSdRequest,
            WebUiSdResponse,
        },
        staging::{WEBUI_DIR_STAGING, WEBUI_SD_BUF},
    },
};
use core::{
    fmt::Write as _,
    sync::atomic::Ordering,
};
use embassy_futures::yield_now;
use embassy_net::{Stack, tcp::TcpSocket};
use embassy_time::{Duration, with_timeout};
use esp_alloc::MemoryCapability;
use heapless::String;

pub const WEBUI_SSID: &str = "Ether-RS";
pub const WEBUI_CHANNEL: u8 = 6;
pub const WEBUI_PORT: u16 = 80;

const TCP_BUF_LEN: usize = 1024;
const REQ_BUF_LEN: usize = 1024;
const SD_XFER_CHUNK: usize = 512;

const INDEX_HTML: &str = r#"<!doctype html><html><head><meta charset=utf-8><meta name=viewport content="width=device-width,initial-scale=1"><title>Ether-RS WebUI</title><style>body{background:#0d1117;color:#e6edf3;font:14px/1.4 monospace;margin:16px}h1{color:#2dd4bf;font-size:18px;margin:0 0 12px}.card{background:#161b22;border:1px solid #30363d;border-radius:6px;padding:12px;margin-bottom:12px}.grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(130px,1fr));gap:8px}.k{color:#8b949e;font-size:12px}.v{color:#f0f6fc;font-weight:700}table{width:100%;border-collapse:collapse}td,th{text-align:left;padding:6px;border-bottom:1px solid #21262d}a,button{color:#2dd4bf;background:none;border:1px solid #30363d;border-radius:4px;padding:3px 8px;cursor:pointer;text-decoration:none;font:inherit}.del{color:#f85149;border-color:#f85149}.row{display:flex;gap:8px;align-items:center;flex-wrap:wrap;margin-bottom:8px}</style></head><body><h1>ETHER-RS // WEBUI</h1><div class=card><div id=st class=grid>Loading...</div></div><div class=card><div class=row><b id=cwd>/</b><button onclick="goUp()">Up</button><button onclick="loadDir(cur)">Refresh</button><input id=up type=file><button onclick="upload()">Upload</button></div><table><thead><tr><th>Name</th><th>Size</th><th>Actions</th></tr></thead><tbody id=tb></tbody></table></div><script>let cur="/";async function st(){try{const r=await(await fetch("/api/status")).json();document.getElementById("st").innerHTML=`<div><div class=k>Battery</div><div class=v>${r.soc}% (${r.mv}mV ${r.ma}mA)</div></div><div><div class=k>Charge</div><div class=v>${r.chg}</div></div><div><div class=k>Free DRAM</div><div class=v>${(r.dram/1024).toFixed(1)} KiB</div></div><div><div class=k>Free PSRAM</div><div class=v>${(r.psram/1024).toFixed(0)} KiB</div></div><div><div class=k>SD Card</div><div class=v>${r.sd?(r.sd_mb+" MB"):"Not Mounted"}</div></div><div><div class=k>SoftAP</div><div class=v>${r.ip} (${r.ssid})</div></div>`;}catch(e){}}async function loadDir(p){cur=p||"/";document.getElementById("cwd").textContent=cur;const r=await(await fetch("/api/list?path="+encodeURIComponent(cur))).json();const tb=document.getElementById("tb");tb.innerHTML="";for(const e of r.entries){if(e.name==="..")continue;const full=(cur==="/"?"":cur)+"/"+e.name;const tr=document.createElement("tr");tr.innerHTML=e.dir?`<td><a href=# onclick="loadDir('${full}');return false">${e.name}/</a></td><td>DIR</td><td><button class=del onclick="del('${full}')">Del</button></td>`:`<td>${e.name}</td><td>${e.size} B</td><td><a href="/api/download?path=${encodeURIComponent(full)}">DL</a> <button class=del onclick="del('${full}')">Del</button></td>`;tb.appendChild(tr);}}function goUp(){if(cur==="/")return;const i=cur.lastIndexOf("/");loadDir(i<=0?"/":cur.slice(0,i));}async function del(p){if(!confirm("Delete "+p+"?"))return;await fetch("/api/file?path="+encodeURIComponent(p),{method:"DELETE"});loadDir(cur);}async function upload(){const f=document.getElementById("up").files[0];if(!f)return;const p=(cur==="/"?"":cur)+"/"+f.name.toUpperCase();await fetch("/api/upload?path="+encodeURIComponent(p),{method:"POST",body:f});loadDir(cur);}st();setInterval(st,4000);loadDir("/");</script></body></html>"#;

async fn write_all(socket: &mut TcpSocket<'_>, mut data: &[u8]) -> Result<(), ()> {
    while !data.is_empty() {
        let n = with_timeout(Duration::from_secs(5), socket.write(data))
            .await
            .map_err(|_| ())?
            .map_err(|_| ())?;
        if n == 0 {
            return Err(());
        }
        data = &data[n..];
    }
    Ok(())
}

async fn sd_rpc(req: WebUiSdRequest) -> Option<WebUiSdResponse> {
    WEBUI_SD_RESP.reset();
    WEBUI_SD_REQ.send(req).await;
    with_timeout(Duration::from_secs(5), WEBUI_SD_RESP.wait())
        .await
        .ok()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn url_decode_into<const N: usize>(input: &str, out: &mut String<N>) {
    out.clear();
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
                    if ch.is_ascii() && ch != 0 {
                        let _ = out.push(ch as char);
                    }
                    i += 3;
                } else {
                    i += 1;
                }
            }
            b if b.is_ascii() => {
                let _ = out.push(b as char);
                i += 1;
            }
            _ => i += 1,
        }
    }
}

fn extract_query_path(target: &str) -> String<128> {
    let mut decoded: String<128> = String::new();
    if let Some((_, qs)) = target.split_once('?') {
        for pair in qs.split('&') {
            if let Some((k, v)) = pair.split_once('=')
                && k == "path"
            {
                url_decode_into(v, &mut decoded);
                break;
            }
        }
    }
    if decoded.is_empty() {
        let _ = decoded.push('/');
    }
    decoded
}

fn split_parent_and_name(full: &str) -> (String<128>, String<64>) {
    let trimmed = full.trim_end_matches('/');
    let mut parent: String<128> = String::new();
    let mut name: String<64> = String::new();
    if let Some((p, n)) = trimmed.rsplit_once('/') {
        if p.is_empty() {
            let _ = parent.push('/');
        } else {
            let _ = parent.push_str(p);
        }
        let _ = name.push_str(n);
    } else {
        let _ = parent.push('/');
        let _ = name.push_str(trimmed);
    }
    (parent, name)
}

fn parse_content_length(headers: &str) -> usize {
    for line in headers.lines() {
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
            && let Ok(n) = v.trim().parse::<usize>()
        {
            return n;
        }
    }
    0
}

async fn send_simple(socket: &mut TcpSocket<'_>, status: &str, ctype: &str, body: &[u8]) {
    let mut hdr: String<192> = String::new();
    let _ = write!(
        hdr,
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        status,
        ctype,
        body.len()
    );
    if write_all(socket, hdr.as_bytes()).await.is_ok() {
        let _ = write_all(socket, body).await;
    }
}

async fn handle_status(socket: &mut TcpSocket<'_>) {
    let snap = *TELEMETRY_SNAPSHOT.lock().await;
    let free_dram = esp_alloc::HEAP.free_caps(MemoryCapability::Internal.into());
    let free_psram = esp_alloc::HEAP.free_caps(MemoryCapability::External.into());
    let chg = match snap.charge_state {
        ChargeState::NotCharging => "Idle",
        ChargeState::PreCharge => "PreCharge",
        ChargeState::FastCharging => "Charging",
        ChargeState::ChargeDone => "Full",
    };
    let oct = AP_IP.octets();
    let sd_mb = snap.sd_capacity_bytes / (1024 * 1024);

    let mut json: String<256> = String::new();
    let _ = write!(
        json,
        "{{\"mv\":{},\"ma\":{},\"soc\":{},\"chg\":\"{}\",\"dram\":{},\"psram\":{},\"sd\":{},\"sd_mb\":{},\"ip\":\"{}.{}.{}.{}\",\"ssid\":\"{}\"}}",
        snap.voltage_mv,
        snap.current_ma,
        snap.soc_pct,
        chg,
        free_dram,
        free_psram,
        if snap.sd_mounted { "true" } else { "false" },
        sd_mb,
        oct[0],
        oct[1],
        oct[2],
        oct[3],
        WEBUI_SSID
    );
    send_simple(socket, "200 OK", "application/json", json.as_bytes()).await;
}

async fn handle_list(socket: &mut TcpSocket<'_>, target: &str) {
    let path = extract_query_path(target);
    let resp = sd_rpc(WebUiSdRequest::ListDir { path: path.clone() }).await;
    if !matches!(resp, Some(WebUiSdResponse::DirListed { ok: true })) {
        send_simple(socket, "500 Internal Server Error", "application/json", b"{\"error\":\"sd\"}").await;
        return;
    }

    let hdr = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
    if write_all(socket, hdr).await.is_err() {
        return;
    }

    let mut chunk: String<256> = String::new();
    let _ = write!(chunk, "{{\"path\":\"{}\",\"entries\":[", path.as_str());
    if send_http_chunk(socket, chunk.as_bytes()).await.is_err() {
        return;
    }

    let page = { WEBUI_DIR_STAGING.lock().await.take() };
    if let Some(p) = page {
        for (idx, e) in p.entries.iter().enumerate() {
            chunk.clear();
            if idx > 0 {
                let _ = chunk.push(',');
            }
            let _ = write!(
                chunk,
                "{{\"name\":\"{}\",\"dir\":{},\"size\":{}}}",
                e.name.as_str(),
                if e.is_dir { "true" } else { "false" },
                e.size_bytes
            );
            if send_http_chunk(socket, chunk.as_bytes()).await.is_err() {
                return;
            }
        }
    }

    let _ = send_http_chunk(socket, b"]}").await;
    let _ = write_all(socket, b"0\r\n\r\n").await;
}

async fn send_http_chunk(socket: &mut TcpSocket<'_>, data: &[u8]) -> Result<(), ()> {
    if data.is_empty() {
        return Ok(());
    }
    let mut len_hdr: String<16> = String::new();
    let _ = write!(len_hdr, "{:x}\r\n", data.len());
    write_all(socket, len_hdr.as_bytes()).await?;
    write_all(socket, data).await?;
    write_all(socket, b"\r\n").await
}

async fn handle_download(socket: &mut TcpSocket<'_>, target: &str) {
    let full = extract_query_path(target);
    let (parent, name) = split_parent_and_name(full.as_str());
    if name.is_empty() {
        send_simple(socket, "400 Bad Request", "text/plain", b"bad path").await;
        return;
    }

    let Some(WebUiSdResponse::FileLength(Some(total_len))) = sd_rpc(WebUiSdRequest::FileLength {
        path: parent.clone(),
        filename: name.clone(),
    })
    .await
    else {
        send_simple(socket, "404 Not Found", "text/plain", b"not found").await;
        return;
    };

    let mut hdr: String<256> = String::new();
    let _ = write!(
        hdr,
        "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=\"{}\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        name.as_str(),
        total_len
    );
    if write_all(socket, hdr.as_bytes()).await.is_err() {
        return;
    }

    let mut offset: u32 = 0;
    let mut local = [0u8; SD_XFER_CHUNK];
    loop {
        let Some(WebUiSdResponse::ChunkRead { len, eof, ok: true }) =
            sd_rpc(WebUiSdRequest::ReadChunk {
                path: parent.clone(),
                filename: name.clone(),
                offset,
                max_len: SD_XFER_CHUNK as u16,
            })
            .await
        else {
            break;
        };
        let n = (len as usize).min(SD_XFER_CHUNK);
        if n > 0 {
            {
                let guard = WEBUI_SD_BUF.lock().await;
                local[..n].copy_from_slice(&guard[..n]);
            }
            if write_all(socket, &local[..n]).await.is_err() {
                break;
            }
            offset = offset.saturating_add(n as u32);
        }
        yield_now().await;
        if eof || n == 0 {
            break;
        }
    }
}

async fn handle_upload(
    socket: &mut TcpSocket<'_>,
    target: &str,
    content_len: usize,
    initial_body: &[u8],
) {
    let full = extract_query_path(target);
    let (parent, name) = split_parent_and_name(full.as_str());
    if name.is_empty() {
        send_simple(socket, "400 Bad Request", "text/plain", b"bad path").await;
        return;
    }

    let mut remaining = content_len;
    let mut first = true;

    // Write any body bytes already read alongside headers.
    let mut init_pos = 0;
    while init_pos < initial_body.len() && remaining > 0 {
        let take = (initial_body.len() - init_pos)
            .min(remaining)
            .min(SD_XFER_CHUNK);
        {
            let mut guard = WEBUI_SD_BUF.lock().await;
            guard[..take].copy_from_slice(&initial_body[init_pos..init_pos + take]);
        }
        let ok = matches!(
            sd_rpc(WebUiSdRequest::WriteChunk {
                path: parent.clone(),
                filename: name.clone(),
                len: take as u16,
                truncate: first,
            })
            .await,
            Some(WebUiSdResponse::Ok(true))
        );
        if !ok {
            send_simple(socket, "500 Internal Server Error", "text/plain", b"write err").await;
            return;
        }
        first = false;
        init_pos += take;
        remaining -= take;
        yield_now().await;
    }

    // Stream remaining body bytes from TCP in 512 B chunks.
    let mut rx_chunk = [0u8; SD_XFER_CHUNK];
    while remaining > 0 {
        let want = remaining.min(SD_XFER_CHUNK);
        let Ok(Ok(n)) = with_timeout(Duration::from_secs(5), socket.read(&mut rx_chunk[..want])).await
        else {
            send_simple(socket, "408 Request Timeout", "text/plain", b"timeout").await;
            return;
        };
        if n == 0 {
            break;
        }
        {
            let mut guard = WEBUI_SD_BUF.lock().await;
            guard[..n].copy_from_slice(&rx_chunk[..n]);
        }
        let ok = matches!(
            sd_rpc(WebUiSdRequest::WriteChunk {
                path: parent.clone(),
                filename: name.clone(),
                len: n as u16,
                truncate: first,
            })
            .await,
            Some(WebUiSdResponse::Ok(true))
        );
        if !ok {
            send_simple(socket, "500 Internal Server Error", "text/plain", b"write err").await;
            return;
        }
        first = false;
        remaining -= n;
        yield_now().await;
    }

    // Handle 0-byte file creation cleanly.
    if first {
        let _ = sd_rpc(WebUiSdRequest::WriteChunk {
            path: parent,
            filename: name,
            len: 0,
            truncate: true,
        })
        .await;
    }

    send_simple(socket, "200 OK", "application/json", b"{\"ok\":true}").await;
}

async fn handle_delete(socket: &mut TcpSocket<'_>, target: &str) {
    let full = extract_query_path(target);
    let (parent, name) = split_parent_and_name(full.as_str());
    if name.is_empty() {
        send_simple(socket, "400 Bad Request", "text/plain", b"bad path").await;
        return;
    }
    let ok = matches!(
        sd_rpc(WebUiSdRequest::DeleteEntry {
            path: parent,
            filename: name,
        })
        .await,
        Some(WebUiSdResponse::Ok(true))
    );
    if ok {
        send_simple(socket, "200 OK", "application/json", b"{\"ok\":true}").await;
    } else {
        send_simple(socket, "404 Not Found", "application/json", b"{\"ok\":false}").await;
    }
}

/// Runs the HTTP/1.1 WebUI server on TCP port 80 forever (cancelled via `select` on stop).
pub async fn run_webui_server(stack: Stack<'_>) {
    let mut rx_buf = [0u8; TCP_BUF_LEN];
    let mut tx_buf = [0u8; TCP_BUF_LEN];
    let mut req_buf = [0u8; REQ_BUF_LEN];
    let mut req_count: u32 = 0;

    let _ = APP_EVENTS.try_send(AppEvent::WebUiStatus {
        running: true,
        clients: 0,
        requests: 0,
    });

    loop {
        let mut socket = TcpSocket::new(stack, &mut rx_buf, &mut tx_buf);

        if socket.accept(WEBUI_PORT).await.is_err() {
            continue;
        }

        // Read HTTP request headers (up to REQ_BUF_LEN).
        let mut total = 0usize;
        let mut hdr_end: Option<usize> = None;
        while total < REQ_BUF_LEN {
            let Ok(Ok(n)) =
                with_timeout(Duration::from_secs(3), socket.read(&mut req_buf[total..])).await
            else {
                break;
            };
            if n == 0 {
                break;
            }
            total += n;
            if let Some(pos) = req_buf[..total].windows(4).position(|w| w == b"\r\n\r\n") {
                hdr_end = Some(pos + 4);
                break;
            }
        }

        if let Some(end) = hdr_end
            && let Ok(hdr_str) = core::str::from_utf8(&req_buf[..end])
        {
            let first_line = hdr_str.lines().next().unwrap_or("");
            let mut parts = first_line.split_whitespace();
            let method = parts.next().unwrap_or("");
            let target = parts.next().unwrap_or("/");
            let route = target.split('?').next().unwrap_or(target);

            req_count = req_count.saturating_add(1);
            let _ = APP_EVENTS.try_send(AppEvent::WebUiStatus {
                running: true,
                clients: ACTIVE_DHCP_LEASES.load(Ordering::Relaxed),
                requests: req_count,
            });

            match (method, route) {
                ("GET", "/") => {
                    send_simple(
                        &mut socket,
                        "200 OK",
                        "text/html; charset=utf-8",
                        INDEX_HTML.as_bytes(),
                    )
                    .await;
                }
                ("GET", "/api/status") => handle_status(&mut socket).await,
                ("GET", "/api/list") => handle_list(&mut socket, target).await,
                ("GET", "/api/download") => handle_download(&mut socket, target).await,
                ("POST", "/api/upload") => {
                    let clen = parse_content_length(hdr_str);
                    handle_upload(&mut socket, target, clen, &req_buf[end..total]).await;
                }
                ("DELETE", "/api/file") => handle_delete(&mut socket, target).await,
                _ => {
                    send_simple(&mut socket, "404 Not Found", "text/plain", b"not found").await;
                }
            }
        }

        let _ = socket.flush().await;
        socket.close();
        yield_now().await;
    }
}

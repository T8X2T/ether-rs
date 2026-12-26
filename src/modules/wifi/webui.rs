//! Lightweight zero-heap `no_std` HTTP/1.1 WebUI server on TCP port 80 over `embassy_net`.
//!
//! Endpoints:
//! - `GET /` — Dark-themed telemetry dashboard & SD file browser (HTML served from flash).
//! - `GET /api/status` — JSON telemetry (battery/PMIC, free internal DRAM & PSRAM, SD, IP).
//! - `GET /api/list?path=...` — JSON directory listing via `storage_task`.
//! - `GET /api/download?path=...` — Persistent-handle 4 KiB streaming download from SD.
//! - `POST /api/upload?path=...` — Persistent-handle 4 KiB streaming upload to SD.
//! - `DELETE /api/file?path=...` — Delete file/entry on SD.

#[cfg(target_arch = "xtensa")]
use super::{dhcp::ACTIVE_DHCP_LEASES, net::AP_IP};
#[cfg(target_arch = "xtensa")]
use crate::hal::power::ChargeState;
#[cfg(target_arch = "xtensa")]
use crate::storage::flipper_fs::{
    AP_CFG_FILENAME, ApConfig, format_ap_config, is_valid_ap_pass, is_valid_ap_ssid,
    parse_ap_config,
};
use crate::storage::{flipper_fs::is_safe_sd_path, sd_browser::is_valid_fat_name};
#[cfg(target_arch = "xtensa")]
use crate::sys::{
    bus::{
        APP_EVENTS, AppEvent, TELEMETRY_SNAPSHOT, WEBUI_STREAM_CHUNK, WebUiSdRequest,
        WebUiSdResponse, alloc_zeroed_boxed_bytes, webui_sd_rpc, webui_sd_rpc_read,
        webui_sd_rpc_write, webui_sd_stream_close, webui_sd_stream_open_read,
        webui_sd_stream_open_write, webui_sd_stream_read, webui_sd_stream_write,
    },
    staging::WEBUI_DIR_STAGING,
};
#[cfg(target_arch = "xtensa")]
use core::cell::RefCell;
use core::{
    fmt::Write as _,
    sync::atomic::{AtomicU32, Ordering},
};
#[cfg(target_arch = "xtensa")]
use embassy_futures::yield_now;
#[cfg(target_arch = "xtensa")]
use embassy_net::{Stack, tcp::TcpSocket};
#[cfg(target_arch = "xtensa")]
use embassy_sync::blocking_mutex::{Mutex as BlockingMutex, raw::CriticalSectionRawMutex};
#[cfg(target_arch = "xtensa")]
use embassy_time::{Duration, Instant, with_timeout};
#[cfg(target_arch = "xtensa")]
use esp_alloc::MemoryCapability;
#[cfg(target_arch = "xtensa")]
use esp_println::println;
use heapless::String;

pub const WEBUI_CHANNEL: u8 = 6;
pub const WEBUI_PORT: u16 = 80;

#[cfg(target_arch = "xtensa")]
const TCP_BUF_LEN: usize = 4096;
#[cfg(target_arch = "xtensa")]
const REQ_BUF_LEN: usize = 2048;
#[cfg(target_arch = "xtensa")]
const SD_XFER_CHUNK: usize = WEBUI_STREAM_CHUNK;

#[cfg(target_arch = "xtensa")]
static ACTIVE_AP_CONFIG: BlockingMutex<CriticalSectionRawMutex, RefCell<Option<ApConfig>>> =
    BlockingMutex::new(RefCell::new(None));
static WEBUI_AUTH_TOKEN: AtomicU32 = AtomicU32::new(0xA5A5_5A5A);

/// Initializes the per-boot 32-bit hex WebUI auth token from hardware RNG.
pub fn init_auth_token(seed: u32) {
    WEBUI_AUTH_TOKEN.store(seed | 0x1000_0001, Ordering::Relaxed);
}

/// Initializes the fallback SoftAP credentials from four hardware-RNG words.
#[cfg(target_arch = "xtensa")]
pub fn init_default_ap_config(seed: [u32; 4]) {
    let mut ssid = String::new();
    let _ = ssid.push_str(crate::storage::flipper_fs::DEFAULT_AP_SSID);
    let mut pass = String::new();
    let _ = write!(
        pass,
        "{:08X}{:08X}{:08X}{:08X}",
        seed[0], seed[1], seed[2], seed[3]
    );
    set_ap_config(ApConfig { ssid, pass });
}

/// Returns the per-boot 8-char uppercase hex WebUI auth token displayed on `ActiveView::WifiWebUi`.
pub fn format_auth_token() -> String<8> {
    let mut s: String<8> = String::new();
    let _ = write!(s, "{:08X}", WEBUI_AUTH_TOKEN.load(Ordering::Relaxed));
    s
}

fn is_authorized(headers: &str, target: &str) -> bool {
    let expected = format_auth_token();
    for line in headers.lines() {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim();
            let val = v.trim();
            if key.eq_ignore_ascii_case("x-auth-token")
                && val.eq_ignore_ascii_case(expected.as_str())
            {
                return true;
            }
            if key.eq_ignore_ascii_case("authorization")
                && let Some((scheme, token)) = val.split_once(' ')
                && scheme.eq_ignore_ascii_case("bearer")
                && token.trim().eq_ignore_ascii_case(expected.as_str())
            {
                return true;
            }
        }
    }
    if let Some((_, query)) = target.split_once('?') {
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=')
                && k == "token"
                && v.eq_ignore_ascii_case(expected.as_str())
            {
                return true;
            }
        }
    }
    false
}

#[cfg(target_arch = "xtensa")]
fn fallback_ap_config() -> ApConfig {
    let mut ssid = String::new();
    let _ = ssid.push_str(crate::storage::flipper_fs::DEFAULT_AP_SSID);
    let mut pass = String::new();
    let tok = WEBUI_AUTH_TOKEN.load(Ordering::Relaxed);
    let _ = write!(pass, "{:08X}{:08X}", tok, !tok);
    ApConfig { ssid, pass }
}

/// Returns the active SoftAP SSID and WPA2 password (falling back safely if queried before init).
#[cfg(target_arch = "xtensa")]
pub fn get_ap_config() -> ApConfig {
    ACTIVE_AP_CONFIG
        .lock(|cell| cell.borrow().clone())
        .unwrap_or_else(fallback_ap_config)
}

/// Updates the in-memory SoftAP credentials displayed on `ActiveView::WifiWebUi`.
#[cfg(target_arch = "xtensa")]
pub fn set_ap_config(cfg: ApConfig) {
    ACTIVE_AP_CONFIG.lock(|cell| {
        *cell.borrow_mut() = Some(cfg);
    });
}

/// Loads `/ether/AP_CFG.TXT`, retaining per-boot credentials for missing or invalid values.
#[cfg(target_arch = "xtensa")]
pub async fn load_ap_config_from_sd() -> ApConfig {
    let fallback = get_ap_config();
    let mut path: String<128> = String::new();
    let _ = path.push_str("/ether");
    let mut filename: String<64> = String::new();
    let _ = filename.push_str(AP_CFG_FILENAME);
    let mut buf = [0u8; 256];
    let cfg = if let Some((n, _)) = webui_sd_rpc_read(
        WebUiSdRequest::ReadChunk {
            path,
            filename,
            offset: 0,
            max_len: buf.len() as u16,
        },
        &mut buf,
    )
    .await
    {
        if let Ok(text) = core::str::from_utf8(&buf[..n]) {
            parse_ap_config(text, &fallback)
        } else {
            fallback.clone()
        }
    } else {
        fallback
    };
    set_ap_config(cfg.clone());
    cfg
}

/// Persists `cfg` to `/ether/AP_CFG.TXT` on SD and updates the active in-memory config.
#[cfg(target_arch = "xtensa")]
pub async fn save_ap_config_to_sd(cfg: &ApConfig) -> bool {
    let mut text: String<128> = String::new();
    format_ap_config(cfg, &mut text);
    let mut path: String<128> = String::new();
    let _ = path.push_str("/ether");
    let mut filename: String<64> = String::new();
    let _ = filename.push_str(AP_CFG_FILENAME);
    let ok = matches!(
        webui_sd_rpc_write(
            text.as_bytes(),
            WebUiSdRequest::WriteChunk {
                path,
                filename,
                len: text.len() as u16,
                truncate: true,
            },
        )
        .await,
        Some(WebUiSdResponse::Ok(true))
    );
    if ok {
        set_ap_config(cfg.clone());
    }
    ok
}

#[cfg(target_arch = "xtensa")]
const INDEX_HTML: &str = r##"<!doctype html><html><head><meta charset=utf-8><meta name=viewport content="width=device-width,initial-scale=1"><title>Ether-RS WebUI</title><style>body{background:#0d1117;color:#e6edf3;font:14px/1.4 monospace;margin:16px}h1{color:#2dd4bf;font-size:18px;margin:0 0 12px}.card{background:#161b22;border:1px solid #30363d;border-radius:6px;padding:12px;margin-bottom:12px}.grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(130px,1fr));gap:8px}.k{color:#8b949e;font-size:12px}.v{color:#f0f6fc;font-weight:700}table{width:100%;border-collapse:collapse}td,th{text-align:left;padding:6px;border-bottom:1px solid #21262d}a,button,input{color:#2dd4bf;background:#0d1117;border:1px solid #30363d;border-radius:4px;padding:3px 8px;font:inherit}a,button{cursor:pointer;text-decoration:none}input{color:#f0f6fc}.del{color:#f85149;border-color:#f85149}.row{display:flex;gap:8px;align-items:center;flex-wrap:wrap;margin-bottom:8px}</style></head><body><h1>ETHER-RS // WEBUI</h1><div class=card><div id=st class=grid>Loading...</div></div><div class=card><div class=row><b>Auth Token</b><input id=tok maxlength=8 placeholder="8-hex token (on LCD)"><button onclick="saveTok()">Set</button><span id=tok_msg class=k></span></div><div class=row><b>SoftAP Config</b><input id=ap_ssid maxlength=32 placeholder="SSID"><input id=ap_pass maxlength=63 placeholder="New WPA2 Pass (>=8)"><button onclick="saveAp()">Save AP</button><span id=ap_msg class=k></span></div></div><div class=card><div class=row><b id=cwd>/</b><button onclick="goUp()">Up</button><button onclick="loadDir(cur)">Refresh</button><input id=up type=file><button onclick="upload()">Upload</button></div><table><thead><tr><th>Name</th><th>Size</th><th>Actions</th></tr></thead><tbody id=tb></tbody></table></div><div class=card><div class=row><b>Web Console</b><input id=cmd maxlength=64 placeholder="help / status / wifi scan / rf scan"><button onclick="runCli()">Run</button><button onclick="loadCon()">Refresh</button></div><pre id=con style="background:#0d1117;border:1px solid #30363d;padding:8px;max-height:180px;overflow:auto;margin:0;white-space:pre-wrap"></pre></div><script>let cur="/";const tokEl=document.getElementById("tok");tokEl.value=localStorage.getItem("ether_tok")||"";function hdrs(){return{"X-Auth-Token":tokEl.value.trim()};}function saveTok(){localStorage.setItem("ether_tok",tokEl.value.trim());document.getElementById("tok_msg").textContent="Saved";loadAp();loadDir(cur);}function cell(tr,txt){const td=document.createElement("td");td.textContent=txt;tr.appendChild(td);return td;}async function st(){try{const r=await(await fetch("/api/status")).json();const root=document.getElementById("st");root.textContent="";const items=[["Battery",`${r.soc}% (${r.mv}mV ${r.ma}mA)`],["Charge",String(r.chg)],["Free DRAM",`${(r.dram/1024).toFixed(1)} KiB`],["Free PSRAM",`${(r.psram/1024).toFixed(0)} KiB`],["SD Card",r.sd?`${r.sd_mb} MB`:"Not Mounted"],["SoftAP",`${r.ip} (${r.ssid})`]];for(const[k,v]of items){const d=document.createElement("div"),dk=document.createElement("div"),dv=document.createElement("div");dk.className="k";dk.textContent=k;dv.className="v";dv.textContent=v;d.append(dk,dv);root.appendChild(d);}}catch(e){}}async function loadAp(){try{const res=await fetch("/api/ap_config",{headers:hdrs()});if(!res.ok)return;const r=await res.json();document.getElementById("ap_ssid").value=r.ssid||"";}catch(e){}}async function saveAp(){const s=document.getElementById("ap_ssid").value,p=document.getElementById("ap_pass").value,m=document.getElementById("ap_msg");const body="ssid="+encodeURIComponent(s)+"&pass="+encodeURIComponent(p);const res=await fetch("/api/ap_config",{method:"POST",headers:hdrs(),body});m.textContent=res.status===401?"Unauthorized (set token)":res.ok?"Saved (applies on next AP start)":"Invalid SSID/Pass (>=8 chars) or SD err";}async function loadDir(p){cur=p||"/";document.getElementById("cwd").textContent=cur;const res=await fetch("/api/list?path="+encodeURIComponent(cur),{headers:hdrs()});if(!res.ok)return;const r=await res.json();const tb=document.getElementById("tb");tb.textContent="";for(const e of r.entries){if(e.name==="..")continue;const full=(cur==="/"?"":cur)+"/"+e.name;const tr=document.createElement("tr");const tdName=document.createElement("td");if(e.dir){const a=document.createElement("a");a.href="#";a.textContent=e.name+"/";a.addEventListener("click",ev=>{ev.preventDefault();loadDir(full);});tdName.appendChild(a);tr.appendChild(tdName);cell(tr,"DIR");cell(tr,"-");}else{tdName.textContent=e.name;tr.appendChild(tdName);cell(tr,`${e.size} B`);const tdAct=document.createElement("td");const dl=document.createElement("a");dl.href="/api/download?path="+encodeURIComponent(full)+"&token="+encodeURIComponent(tokEl.value.trim());dl.textContent="DL";const sp=document.createTextNode(" ");const btn=document.createElement("button");btn.className="del";btn.textContent="Del";btn.addEventListener("click",()=>del(full));tdAct.append(dl,sp,btn);tr.appendChild(tdAct);}tb.appendChild(tr);}}function goUp(){if(cur==="/")return;const i=cur.lastIndexOf("/");loadDir(i<=0?"/":cur.slice(0,i));}async function del(p){if(!confirm("Delete "+p+"?"))return;const res=await fetch("/api/file?path="+encodeURIComponent(p),{method:"DELETE",headers:hdrs()});if(res.status===401)alert("Unauthorized (set token)");loadDir(cur);}async function upload(){const f=document.getElementById("up").files[0];if(!f)return;const p=(cur==="/"?"":cur)+"/"+f.name.toUpperCase();const res=await fetch("/api/upload?path="+encodeURIComponent(p),{method:"POST",headers:hdrs(),body:f});if(res.status===401)alert("Unauthorized (set token)");loadDir(cur);}st();loadAp();setInterval(st,4000);loadDir("/");async function loadCon(){try{const res=await fetch("/api/console",{headers:hdrs()});if(!res.ok)return;const el=document.getElementById("con");el.textContent=await res.text();el.scrollTop=el.scrollHeight;}catch(e){}}async function runCli(){const inp=document.getElementById("cmd");const v=inp.value.trim();if(!v)return;const res=await fetch("/api/cli",{method:"POST",headers:hdrs(),body:v});if(res.status===401){alert("Unauthorized (set token)");return;}inp.value="";loadCon();}loadCon();</script></body></html>"##;

#[cfg(target_arch = "xtensa")]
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

#[cfg(target_arch = "xtensa")]
async fn sd_rpc(req: WebUiSdRequest) -> Option<WebUiSdResponse> {
    webui_sd_rpc(req).await
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn url_decode_into<const N: usize>(input: &str, out: &mut String<N>) -> bool {
    out.clear();
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                if out.push(' ').is_err() {
                    return false;
                }
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    let ch = (hi << 4) | lo;
                    if !(0x20..0x7F).contains(&ch) {
                        return false;
                    }
                    if out.push(ch as char).is_err() {
                        return false;
                    }
                    i += 3;
                } else {
                    return false;
                }
            }
            b if (0x20..0x7F).contains(&b) => {
                if out.push(b as char).is_err() {
                    return false;
                }
                i += 1;
            }
            _ => return false,
        }
    }
    true
}

fn extract_safe_dir_path(target: &str) -> Option<String<128>> {
    let mut decoded: String<128> = String::new();
    if let Some((_, qs)) = target.split_once('?') {
        for pair in qs.split('&') {
            if let Some((k, v)) = pair.split_once('=')
                && k == "path"
            {
                if !url_decode_into(v, &mut decoded) {
                    return None;
                }
                break;
            }
        }
    }
    if decoded.is_empty() {
        let _ = decoded.push('/');
    }
    is_safe_sd_path(decoded.as_str()).then_some(decoded)
}

fn extract_safe_parent_and_name(target: &str) -> Option<(String<128>, String<64>)> {
    let mut full: String<128> = String::new();
    let (_, qs) = target.split_once('?')?;
    let mut found = false;
    for pair in qs.split('&') {
        if let Some((k, v)) = pair.split_once('=')
            && k == "path"
        {
            if !url_decode_into(v, &mut full) {
                return None;
            }
            found = true;
            break;
        }
    }
    if !found || full.is_empty() || !full.starts_with('/') {
        return None;
    }
    let trimmed = full.as_str().trim_end_matches('/');
    let (p, n) = trimmed.rsplit_once('/')?;
    let mut parent: String<128> = String::new();
    if p.is_empty() {
        let _ = parent.push('/');
    } else if parent.push_str(p).is_err() {
        return None;
    }
    if !is_safe_sd_path(parent.as_str()) || !is_valid_fat_name(n) {
        return None;
    }
    let mut name: String<64> = String::new();
    name.push_str(n).ok()?;
    Some((parent, name))
}

fn push_json_escaped<const N: usize>(out: &mut String<N>, s: &str) {
    for ch in s.chars() {
        match ch {
            '"' => {
                let _ = out.push_str("\\\"");
            }
            '\\' => {
                let _ = out.push_str("\\\\");
            }
            c if (c as u32) >= 0x20 && (c as u32) < 0x7F => {
                let _ = out.push(c);
            }
            _ => {}
        }
    }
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

#[cfg(target_arch = "xtensa")]
async fn read_with_deadline(
    socket: &mut TcpSocket<'_>,
    buf: &mut [u8],
    per_read: Duration,
    deadline: Instant,
) -> Option<usize> {
    let now = Instant::now();
    if now >= deadline {
        return None;
    }
    let wait = (deadline - now).min(per_read);
    match with_timeout(wait, socket.read(buf)).await {
        Ok(Ok(n)) => Some(n),
        _ => None,
    }
}

#[cfg(target_arch = "xtensa")]
#[inline(never)]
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

#[cfg(target_arch = "xtensa")]
#[inline(never)]
async fn handle_get_console(socket: &mut TcpSocket<'_>) {
    let mut snap = [0u8; 1024];
    let n = crate::tasks::cli::read_console_snapshot(&mut snap).await;
    send_simple(socket, "200 OK", "text/plain; charset=utf-8", &snap[..n]).await;
}

#[cfg(target_arch = "xtensa")]
#[inline(never)]
async fn handle_post_cli(socket: &mut TcpSocket<'_>, content_len: usize, initial_body: &[u8]) {
    let mut body_buf = [0u8; 96];
    let mut total = initial_body.len().min(body_buf.len());
    body_buf[..total].copy_from_slice(&initial_body[..total]);
    let target_len = content_len.min(body_buf.len());
    while total < target_len {
        match with_timeout(
            Duration::from_secs(2),
            socket.read(&mut body_buf[total..target_len]),
        )
        .await
        {
            Ok(Ok(0)) | Ok(Err(_)) | Err(_) => break,
            Ok(Ok(n)) => total += n,
        }
    }
    if let Some(cmd) = crate::modules::cli::parse_web_cli_body(&body_buf[..total]) {
        crate::tasks::cli::run_web_cli_command(cmd.as_str()).await;
        send_simple(socket, "200 OK", "text/plain", b"OK").await;
    } else {
        send_simple(socket, "400 Bad Request", "text/plain", b"empty command").await;
    }
}

#[cfg(target_arch = "xtensa")]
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
    let ap_cfg = get_ap_config();

    let mut json: String<320> = String::new();
    let _ = write!(
        json,
        "{{\"mv\":{},\"ma\":{},\"soc\":{},\"chg\":\"{}\",\"dram\":{},\"psram\":{},\"sd\":{},\"sd_mb\":{},\"ip\":\"{}.{}.{}.{}\",\"ssid\":\"",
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
        oct[3]
    );
    push_json_escaped(&mut json, ap_cfg.ssid.as_str());
    let _ = json.push_str("\"}");
    send_simple(socket, "200 OK", "application/json", json.as_bytes()).await;
}

#[cfg(target_arch = "xtensa")]
async fn handle_get_ap_config(socket: &mut TcpSocket<'_>) {
    let cfg = get_ap_config();
    let mut json: String<128> = String::new();
    let _ = json.push_str("{\"ssid\":\"");
    push_json_escaped(&mut json, cfg.ssid.as_str());
    let _ = json.push_str("\",\"pass_set\":true}");
    send_simple(socket, "200 OK", "application/json", json.as_bytes()).await;
}

#[cfg(target_arch = "xtensa")]
async fn handle_post_ap_config(
    socket: &mut TcpSocket<'_>,
    content_len: usize,
    initial_body: &[u8],
) {
    let mut body = [0u8; 256];
    let want = content_len.min(body.len());
    let mut got = initial_body.len().min(want);
    body[..got].copy_from_slice(&initial_body[..got]);
    let deadline = Instant::now() + Duration::from_secs(15);
    while got < want {
        let Some(n) =
            read_with_deadline(socket, &mut body[got..want], Duration::from_secs(3), deadline).await
        else {
            break;
        };
        if n == 0 {
            break;
        }
        got += n;
    }
    let Ok(body_str) = core::str::from_utf8(&body[..got]) else {
        send_simple(socket, "400 Bad Request", "text/plain", b"bad utf8").await;
        return;
    };
    let mut ssid: String<32> = String::new();
    let mut pass: String<64> = String::new();
    for pair in body_str.split(&['&', '\n', '\r'][..]) {
        if let Some((k, v)) = pair.split_once('=') {
            if k.trim().eq_ignore_ascii_case("ssid") {
                if !url_decode_into(v.trim(), &mut ssid) {
                    send_simple(socket, "400 Bad Request", "text/plain", b"bad ssid").await;
                    return;
                }
            } else if k.trim().eq_ignore_ascii_case("pass")
                && !url_decode_into(v.trim(), &mut pass)
            {
                send_simple(socket, "400 Bad Request", "text/plain", b"bad pass").await;
                return;
            }
        }
    }
    if !is_valid_ap_ssid(ssid.as_str()) || !is_valid_ap_pass(pass.as_str()) {
        send_simple(socket, "400 Bad Request", "text/plain", b"invalid ssid/pass").await;
        return;
    }
    let cfg = ApConfig { ssid, pass };
    if save_ap_config_to_sd(&cfg).await {
        send_simple(socket, "200 OK", "application/json", b"{\"ok\":true}").await;
    } else {
        // Still update in-memory config even if SD is not mounted.
        set_ap_config(cfg);
        send_simple(socket, "500 Internal Server Error", "application/json", b"{\"ok\":false}")
            .await;
    }
}

#[cfg(target_arch = "xtensa")]
async fn handle_list(socket: &mut TcpSocket<'_>, target: &str) {
    let Some(path) = extract_safe_dir_path(target) else {
        send_simple(socket, "400 Bad Request", "application/json", b"{\"error\":\"bad_path\"}").await;
        return;
    };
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
    let _ = chunk.push_str("{\"path\":\"");
    push_json_escaped(&mut chunk, path.as_str());
    let _ = chunk.push_str("\",\"entries\":[");
    if send_http_chunk(socket, chunk.as_bytes()).await.is_err() {
        return;
    }

    let (total_entries, overflow) = {
        let mut guard = WEBUI_DIR_STAGING.lock().await;
        let meta = guard
            .as_ref()
            .map(|p| (p.total_entries, p.overflow))
            .unwrap_or((0, false));
        if let Some(p) = guard.as_ref() {
            for (idx, e) in p.entries.iter().enumerate() {
                chunk.clear();
                if idx > 0 {
                    let _ = chunk.push(',');
                }
                let _ = chunk.push_str("{\"name\":\"");
                push_json_escaped(&mut chunk, e.name.as_str());
                let _ = write!(
                    chunk,
                    "\",\"dir\":{},\"size\":{}}}",
                    if e.is_dir { "true" } else { "false" },
                    e.size_bytes
                );
                if send_http_chunk(socket, chunk.as_bytes()).await.is_err() {
                    *guard = None;
                    return;
                }
            }
        }
        *guard = None;
        meta
    };

    chunk.clear();
    let _ = write!(
        chunk,
        "],\"total_entries\":{},\"overflow\":{}}}",
        total_entries, overflow
    );
    let _ = send_http_chunk(socket, chunk.as_bytes()).await;
    let _ = write_all(socket, b"0\r\n\r\n").await;
}

#[cfg(target_arch = "xtensa")]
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

#[cfg(target_arch = "xtensa")]
async fn handle_download(socket: &mut TcpSocket<'_>, target: &str) {
    let Some((parent, name)) = extract_safe_parent_and_name(target) else {
        send_simple(socket, "400 Bad Request", "text/plain", b"bad path").await;
        return;
    };

    let Some(mut local) = alloc_zeroed_boxed_bytes::<SD_XFER_CHUNK>() else {
        send_simple(socket, "503 Service Unavailable", "text/plain", b"oom").await;
        return;
    };

    let Some(total_len) = webui_sd_stream_open_read(parent, name.clone()).await else {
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
        let _ = webui_sd_stream_close().await;
        return;
    }

    loop {
        let Some((n, eof)) = webui_sd_stream_read(local.as_mut_slice()).await else {
            break;
        };
        if n > 0 && write_all(socket, &local[..n]).await.is_err() {
            break;
        }
        yield_now().await;
        if eof || n == 0 {
            break;
        }
    }
    let _ = webui_sd_stream_close().await;
}

#[cfg(target_arch = "xtensa")]
#[inline(never)]
async fn cleanup_partial_upload(
    may_have_been_modified: bool,
    path: String<128>,
    filename: String<64>,
) {
    if may_have_been_modified
        && !matches!(
            webui_sd_rpc(WebUiSdRequest::DeleteEntry {
                path,
                filename: filename.clone(),
            })
            .await,
            Some(WebUiSdResponse::Ok(true))
        )
    {
        println!(
            "[webui] partial upload cleanup failed: {}",
            filename.as_str()
        );
    }
}

#[cfg(target_arch = "xtensa")]
async fn handle_upload(
    socket: &mut TcpSocket<'_>,
    target: &str,
    content_len: usize,
    initial_body: &[u8],
) {
    let Some((parent, name)) = extract_safe_parent_and_name(target) else {
        send_simple(socket, "400 Bad Request", "text/plain", b"bad path").await;
        return;
    };

    let Some(mut rx_chunk) = alloc_zeroed_boxed_bytes::<SD_XFER_CHUNK>() else {
        send_simple(socket, "503 Service Unavailable", "text/plain", b"oom").await;
        return;
    };

    if !webui_sd_stream_open_write(parent.clone(), name.clone(), true).await {
        send_simple(socket, "500 Internal Server Error", "text/plain", b"open err").await;
        return;
    }

    let mut remaining = content_len;

    // Write any body bytes already read alongside headers.
    let mut init_pos = 0;
    while init_pos < initial_body.len() && remaining > 0 {
        let take = (initial_body.len() - init_pos)
            .min(remaining)
            .min(SD_XFER_CHUNK);
        if !webui_sd_stream_write(&initial_body[init_pos..init_pos + take]).await {
            let _ = webui_sd_stream_close().await;
            cleanup_partial_upload(true, parent, name).await;
            send_simple(socket, "500 Internal Server Error", "text/plain", b"write err").await;
            return;
        }
        init_pos += take;
        remaining -= take;
        yield_now().await;
    }

    // Stream remaining body bytes from TCP in 4 KiB chunks within a 120 s total upload deadline.
    let upload_deadline = Instant::now() + Duration::from_secs(120);
    while remaining > 0 {
        let want = remaining.min(SD_XFER_CHUNK);
        let Some(n) = read_with_deadline(
            socket,
            &mut rx_chunk[..want],
            Duration::from_secs(5),
            upload_deadline,
        )
        .await
        else {
            let _ = webui_sd_stream_close().await;
            cleanup_partial_upload(true, parent, name).await;
            send_simple(socket, "408 Request Timeout", "text/plain", b"timeout").await;
            return;
        };
        if n == 0 {
            let _ = webui_sd_stream_close().await;
            cleanup_partial_upload(true, parent, name).await;
            send_simple(socket, "400 Bad Request", "text/plain", b"truncated upload").await;
            return;
        }
        if !webui_sd_stream_write(&rx_chunk[..n]).await {
            let _ = webui_sd_stream_close().await;
            cleanup_partial_upload(true, parent, name).await;
            send_simple(socket, "500 Internal Server Error", "text/plain", b"write err").await;
            return;
        }
        remaining -= n;
        yield_now().await;
    }

    if !webui_sd_stream_close().await {
        cleanup_partial_upload(true, parent, name).await;
        send_simple(socket, "500 Internal Server Error", "text/plain", b"close err").await;
        return;
    }

    send_simple(socket, "200 OK", "application/json", b"{\"ok\":true}").await;
}

#[cfg(target_arch = "xtensa")]
async fn handle_delete(socket: &mut TcpSocket<'_>, target: &str) {
    let Some((parent, name)) = extract_safe_parent_and_name(target) else {
        send_simple(socket, "400 Bad Request", "text/plain", b"bad path").await;
        return;
    };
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
#[cfg(target_arch = "xtensa")]
pub async fn run_webui_server(stack: Stack<'_>) {
    let Some(mut rx_box) = alloc_zeroed_boxed_bytes::<TCP_BUF_LEN>() else {
        println!("[webui] OOM allocating {}B TCP RX buffer", TCP_BUF_LEN);
        return;
    };
    let Some(mut tx_box) = alloc_zeroed_boxed_bytes::<TCP_BUF_LEN>() else {
        println!("[webui] OOM allocating {}B TCP TX buffer", TCP_BUF_LEN);
        return;
    };
    let Some(mut req_box) = alloc_zeroed_boxed_bytes::<REQ_BUF_LEN>() else {
        println!("[webui] OOM allocating {}B HTTP request buffer", REQ_BUF_LEN);
        return;
    };
    let rx_buf: &mut [u8] = &mut *rx_box;
    let tx_buf: &mut [u8] = &mut *tx_box;
    let req_buf: &mut [u8] = &mut *req_box;
    let mut req_count: u32 = 0;

    let _ = APP_EVENTS.try_send(AppEvent::WebUiStatus {
        running: true,
        clients: 0,
        requests: 0,
    });

    loop {
        let mut socket = TcpSocket::new(stack, rx_buf, tx_buf);

        if socket.accept(WEBUI_PORT).await.is_err() {
            continue;
        }

        // Read HTTP request headers (up to REQ_BUF_LEN) within a 15 s connection deadline.
        let req_deadline = Instant::now() + Duration::from_secs(15);
        let mut total = 0usize;
        let mut hdr_end: Option<usize> = None;
        while total < REQ_BUF_LEN {
            let Some(n) =
                read_with_deadline(&mut socket, &mut req_buf[total..], Duration::from_secs(3), req_deadline)
                    .await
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

        if hdr_end.is_none() && total >= REQ_BUF_LEN {
            send_simple(
                &mut socket,
                "431 Request Header Fields Too Large",
                "text/plain",
                b"headers too large",
            )
            .await;
        } else if let Some(end) = hdr_end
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
                ("GET", "/api/ap_config") => {
                    if !is_authorized(hdr_str, target) {
                        send_simple(&mut socket, "401 Unauthorized", "text/plain", b"unauthorized")
                            .await;
                    } else {
                        handle_get_ap_config(&mut socket).await;
                    }
                }
                ("POST", "/api/ap_config") => {
                    if !is_authorized(hdr_str, target) {
                        send_simple(&mut socket, "401 Unauthorized", "text/plain", b"unauthorized")
                            .await;
                    } else {
                        let clen = parse_content_length(hdr_str);
                        handle_post_ap_config(&mut socket, clen, &req_buf[end..total]).await;
                    }
                }
                ("GET", "/api/list") => {
                    if !is_authorized(hdr_str, target) {
                        send_simple(
                            &mut socket,
                            "401 Unauthorized",
                            "text/plain",
                            b"unauthorized",
                        )
                        .await;
                    } else {
                        handle_list(&mut socket, target).await;
                    }
                }
                ("GET", "/api/download") => {
                    if !is_authorized(hdr_str, target) {
                        send_simple(
                            &mut socket,
                            "401 Unauthorized",
                            "text/plain",
                            b"unauthorized",
                        )
                        .await;
                    } else {
                        handle_download(&mut socket, target).await;
                    }
                }
                ("POST", "/api/upload") => {
                    if !is_authorized(hdr_str, target) {
                        send_simple(&mut socket, "401 Unauthorized", "text/plain", b"unauthorized")
                            .await;
                    } else {
                        let clen = parse_content_length(hdr_str);
                        handle_upload(&mut socket, target, clen, &req_buf[end..total]).await;
                    }
                }
                ("DELETE", "/api/file") => {
                    if !is_authorized(hdr_str, target) {
                        send_simple(&mut socket, "401 Unauthorized", "text/plain", b"unauthorized")
                            .await;
                    } else {
                        handle_delete(&mut socket, target).await;
                    }
                }
                ("GET", "/api/console") => {
                    if !is_authorized(hdr_str, target) {
                        send_simple(&mut socket, "401 Unauthorized", "text/plain", b"unauthorized")
                            .await;
                    } else {
                        handle_get_console(&mut socket).await;
                    }
                }
                ("POST", "/api/cli") => {
                    if !is_authorized(hdr_str, target) {
                        send_simple(&mut socket, "401 Unauthorized", "text/plain", b"unauthorized")
                            .await;
                    } else {
                        let clen = parse_content_length(hdr_str);
                        handle_post_cli(&mut socket, clen, &req_buf[end..total]).await;
                    }
                }
                _ => {
                    send_simple(&mut socket, "404 Not Found", "text/plain", b"not found").await;
                }
            }
        }

        if with_timeout(Duration::from_secs(5), socket.flush())
            .await
            .is_err()
        {
            socket.abort();
        } else {
            socket.close();
        }
        yield_now().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_decode_percent_plus_invalid_and_overflow() {
        let mut out: String<32> = String::new();
        assert!(url_decode_into("hello+world%20%2Fether%2Ftest.sub", &mut out));
        assert_eq!(out.as_str(), "hello world /ether/test.sub");

        // Rejects invalid hex sequences
        assert!(!url_decode_into("%2G", &mut out));
        assert!(!url_decode_into("%ZZ", &mut out));
        // Rejects non-printable/control decoded bytes (NUL, LF, DEL)
        assert!(!url_decode_into("abc%00def", &mut out));
        assert!(!url_decode_into("abc%0Adef", &mut out));
        assert!(!url_decode_into("abc%7Fdef", &mut out));
        // Rejects raw control characters
        assert!(!url_decode_into("abc\ndef", &mut out));
        assert!(!url_decode_into("abc\0def", &mut out));

        // Bounded capacity overflow returns false safely without panicking
        let mut tiny: String<4> = String::new();
        assert!(url_decode_into("abcd", &mut tiny));
        assert_eq!(tiny.as_str(), "abcd");
        assert!(!url_decode_into("abcde", &mut tiny));
        assert!(!url_decode_into("abc%20d", &mut tiny));
        assert!(!url_decode_into("abcd+", &mut tiny));
    }

    #[test]
    fn extract_safe_dir_path_accepts_valid_and_rejects_traversal() {
        // Default / missing path resolves to "/"
        assert_eq!(extract_safe_dir_path("/api/list").as_deref(), Some("/"));
        assert_eq!(
            extract_safe_dir_path("/api/list?path=%2Fether%2Fsubghz").as_deref(),
            Some("/ether/subghz")
        );
        assert_eq!(
            extract_safe_dir_path("/api/list?foo=1&path=/ether/nfc&bar=2").as_deref(),
            Some("/ether/nfc")
        );

        // Path traversal and control chars rejected
        assert_eq!(extract_safe_dir_path("/api/list?path=/ether/../etc"), None);
        assert_eq!(extract_safe_dir_path("/api/list?path=%2F..%2Fsecret"), None);
        assert_eq!(extract_safe_dir_path("/api/list?path=/ether%00/sub"), None);
        assert_eq!(extract_safe_dir_path("/api/list?path=/ether%0A/sub"), None);
        assert_eq!(extract_safe_dir_path("/api/list?path=relative/dir"), None);
        assert_eq!(extract_safe_dir_path("/api/list?path=/ether/%ZZ"), None);
    }

    #[test]
    fn extract_safe_parent_and_name_valid_and_malformed() {
        let (parent, name) =
            extract_safe_parent_and_name("/api/download?path=%2Fether%2Fsubghz%2FTEST.SUB")
                .expect("valid path");
        assert_eq!(parent.as_str(), "/ether/subghz");
        assert_eq!(name.as_str(), "TEST.SUB");

        let (root_parent, root_name) =
            extract_safe_parent_and_name("/api/file?path=/README.TXT").expect("root file");
        assert_eq!(root_parent.as_str(), "/");
        assert_eq!(root_name.as_str(), "README.TXT");

        // Missing query / missing path param / malformed paths
        assert_eq!(extract_safe_parent_and_name("/api/download"), None);
        assert_eq!(extract_safe_parent_and_name("/api/download?foo=bar"), None);
        assert_eq!(extract_safe_parent_and_name("/api/download?path="), None);
        assert_eq!(extract_safe_parent_and_name("/api/download?path=/"), None);
        assert_eq!(
            extract_safe_parent_and_name("/api/download?path=ether/TEST.SUB"),
            None
        );
        // Traversal & control characters
        assert_eq!(
            extract_safe_parent_and_name("/api/download?path=/ether/../TEST.SUB"),
            None
        );
        assert_eq!(
            extract_safe_parent_and_name("/api/download?path=/ether/.."),
            None
        );
        assert_eq!(
            extract_safe_parent_and_name("/api/download?path=/ether/TEST%00.SUB"),
            None
        );
    }

    #[test]
    fn push_json_escaped_handles_specials_controls_and_bounds() {
        let mut out: String<64> = String::new();
        push_json_escaped(&mut out, "a\"b\\c\nd\te\x00f\x7Fg");
        assert_eq!(out.as_str(), "a\\\"b\\\\cdefg");

        // Bounded capacity skips 2-byte escape when only 1 byte remains (no broken trailing `\`)
        let mut small: String<6> = String::new();
        push_json_escaped(&mut small, "12345\"6789");
        assert_eq!(small.as_str(), "123456");
    }

    #[test]
    fn parse_content_length_case_whitespace_and_invalid() {
        let hdrs = "POST /api/upload HTTP/1.1\r\nHost: 192.168.4.1\r\ncOnTeNt-LeNgTh:   4096 \r\n\r\n";
        assert_eq!(parse_content_length(hdrs), 4096);

        let missing = "GET / HTTP/1.1\r\nHost: 192.168.4.1\r\n\r\n";
        assert_eq!(parse_content_length(missing), 0);

        let invalid = "POST / HTTP/1.1\r\nContent-Length: notanumber\r\n\r\n";
        assert_eq!(parse_content_length(invalid), 0);

        let negative = "POST / HTTP/1.1\r\nContent-Length: -5\r\n\r\n";
        assert_eq!(parse_content_length(negative), 0);
    }

    #[test]
    fn auth_token_formatting_and_authorization_checks() {
        init_auth_token(0x0123_4560);
        let tok = format_auth_token();
        // init_auth_token sets bits 0x1000_0001
        assert_eq!(tok.as_str(), "11234561");

        // Valid X-Auth-Token (case-insensitive header and hex)
        assert!(is_authorized(
            "GET /api/list HTTP/1.1\r\nx-auth-token: 11234561\r\n\r\n",
            "/api/list"
        ));
        assert!(is_authorized(
            "GET /api/list HTTP/1.1\r\nX-Auth-Token: 11234561\r\n\r\n",
            "/api/list"
        ));

        // Valid Authorization: Bearer <token>
        assert!(is_authorized(
            "GET /api/list HTTP/1.1\r\nAuthorization: Bearer 11234561\r\n\r\n",
            "/api/list"
        ));
        assert!(is_authorized(
            "GET /api/list HTTP/1.1\r\nauthorization: bearer 11234561\r\n\r\n",
            "/api/list"
        ));

        // Valid query parameter ?token=<token>
        assert!(is_authorized(
            "GET /api/download HTTP/1.1\r\nHost: 192.168.4.1\r\n\r\n",
            "/api/download?path=/ether/a.sub&token=11234561"
        ));

        // Missing or wrong token rejected
        assert!(!is_authorized(
            "GET /api/list HTTP/1.1\r\nHost: 192.168.4.1\r\n\r\n",
            "/api/list"
        ));
        assert!(!is_authorized(
            "GET /api/list HTTP/1.1\r\nX-Auth-Token: DEADBEEF\r\n\r\n",
            "/api/list"
        ));
        assert!(!is_authorized(
            "GET /api/list HTTP/1.1\r\nAuthorization: Bearer DEADBEEF\r\n\r\n",
            "/api/list"
        ));
        assert!(!is_authorized(
            "GET /api/list HTTP/1.1\r\nAuthorization: Basic 11234561\r\n\r\n",
            "/api/list"
        ));
        assert!(!is_authorized(
            "GET /api/download HTTP/1.1\r\nHost: 192.168.4.1\r\n\r\n",
            "/api/download?token=DEADBEEF"
        ));
    }
}

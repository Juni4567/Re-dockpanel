use base64::Engine;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use axum::http::StatusCode;
use axum::response::Response;
use crate::state::AppState;

#[derive(Clone, Copy, Default)]
pub struct IsHttps(pub bool);

fn default_port_80() -> u16 {
    80
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PortStatus {
    pub port: u16,
    pub in_use: bool,
    pub process_name: Option<String>,
    pub pid: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RouterConfig {
    #[serde(default = "default_port_80")]
    pub preferred_port: u16,
    #[serde(default = "default_port_80")]
    pub active_port: u16,
}

impl Default for RouterConfig {
    fn default() -> Self {
        Self {
            preferred_port: default_port_80(),
            active_port: default_active_port(),
        }
    }
}

fn default_active_port() -> u16 {
    80
}

/// Checks if a port is bindable on 127.0.0.1 and 0.0.0.0.
pub fn is_port_bindable(port: u16) -> bool {
    // Probe 127.0.0.1 first
    let l1 = match std::net::TcpListener::bind(("127.0.0.1", port)) {
        Ok(l) => l,
        Err(_) => return false,
    };
    drop(l1);

    // Probe 0.0.0.0 as well (e.g. Apache binding wildcard)
    match std::net::TcpListener::bind(("0.0.0.0", port)) {
        Ok(l2) => {
            drop(l2);
            true
        }
        Err(_) => false,
    }
}

/// Parses netstat -ano output to find the PID listening or bound to the target port.
pub fn parse_netstat_output(output: &str, target_port: u16) -> Option<u32> {
    let mut listening_pid = None;
    let mut other_pid = None;

    let port_str = target_port.to_string();

    for line in output.lines() {
        let line = line.trim();
        if !line.starts_with("TCP") && !line.starts_with("tcp") {
            continue;
        }

        let parts: Vec<&str> = line.split_whitespace().collect();
        // Standard TCP row: Proto, Local Address, Foreign Address, State, PID
        if parts.len() < 5 {
            continue;
        }

        let local_addr = parts[1];
        // Match address ending in :<target_port>
        let has_matching_port = local_addr
            .rsplit(':')
            .next()
            .map(|p| p == port_str)
            .unwrap_or(false);

        if !has_matching_port {
            continue;
        }

        let state = parts[3];
        if let Ok(pid) = parts[parts.len() - 1].parse::<u32>() {
            if state.eq_ignore_ascii_case("LISTENING") {
                listening_pid = Some(pid);
                break;
            } else if other_pid.is_none() {
                other_pid = Some(pid);
            }
        }
    }

    listening_pid.or(other_pid)
}

/// Parses tasklist CSV output to extract the image/executable name.
pub fn parse_tasklist_output(output: &str) -> Option<String> {
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('"') {
            let parts: Vec<&str> = trimmed.split("\",\"").collect();
            if !parts.is_empty() {
                let name = parts[0].trim_matches('"').trim();
                if !name.is_empty() && !name.starts_with("INFO:") {
                    return Some(name.to_string());
                }
            }
        }
    }
    None
}

/// Native Win32 TCP table & process name lookup (zero `netstat`/`tasklist` spawns).
#[cfg(windows)]
mod win_net {
    use std::ffi::c_void;

    const AF_INET: u32 = 2;
    const AF_INET6: u32 = 23;
    const TCP_TABLE_OWNER_PID_ALL: u32 = 5;
    const MIB_TCP_STATE_LISTEN: u32 = 2;
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    const NO_ERROR: u32 = 0;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

    #[repr(C)]
    struct MibTcpRowOwnerPid {
        state: u32,
        local_addr: u32,
        local_port: u32,
        remote_addr: u32,
        remote_port: u32,
        owning_pid: u32,
    }

    #[repr(C)]
    struct MibTcp6RowOwnerPid {
        local_addr: [u8; 16],
        local_scope_id: u32,
        local_port: u32,
        remote_addr: [u8; 16],
        remote_scope_id: u32,
        remote_port: u32,
        state: u32,
        owning_pid: u32,
    }

    #[link(name = "iphlpapi")]
    extern "system" {
        fn GetExtendedTcpTable(
            tcp_table: *mut c_void,
            size: *mut u32,
            order: i32,
            ul_af: u32,
            table_class: u32,
            reserved: u32,
        ) -> u32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
        fn QueryFullProcessImageNameW(
            process: isize,
            flags: u32,
            exe_name: *mut u16,
            size: *mut u32,
        ) -> i32;
        fn CloseHandle(handle: isize) -> i32;
    }

    fn decode_win_port(raw: u32) -> u16 {
        u16::from_be((raw & 0xFFFF) as u16)
    }

    pub fn find_pid_by_tcp_port(target_port: u16) -> Option<u32> {
        let mut fallback: Option<u32> = None;

        // 1. Check IPv4 TCP table
        let mut size: u32 = 0;
        let first = unsafe {
            GetExtendedTcpTable(
                std::ptr::null_mut(),
                &mut size,
                0,
                AF_INET,
                TCP_TABLE_OWNER_PID_ALL,
                0,
            )
        };
        if (first == ERROR_INSUFFICIENT_BUFFER || first == NO_ERROR) && size >= 4 {
            let mut buf = vec![0u8; size as usize + 128];
            let mut actual = buf.len() as u32;
            let rc = unsafe {
                GetExtendedTcpTable(
                    buf.as_mut_ptr() as *mut c_void,
                    &mut actual,
                    0,
                    AF_INET,
                    TCP_TABLE_OWNER_PID_ALL,
                    0,
                )
            };
            if rc == NO_ERROR && actual >= 4 {
                let count = u32::from_ne_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
                let row_size = std::mem::size_of::<MibTcpRowOwnerPid>();
                let max_rows = (actual as usize - 4) / row_size;
                let base = unsafe { buf.as_ptr().add(4) as *const MibTcpRowOwnerPid };
                for i in 0..count.min(max_rows) {
                    let row = unsafe { &*base.add(i) };
                    if decode_win_port(row.local_port) == target_port {
                        if row.state == MIB_TCP_STATE_LISTEN {
                            return Some(row.owning_pid);
                        } else if fallback.is_none() {
                            fallback = Some(row.owning_pid);
                        }
                    }
                }
            }
        }

        // 2. Check IPv6 TCP table
        let mut size6: u32 = 0;
        let first6 = unsafe {
            GetExtendedTcpTable(
                std::ptr::null_mut(),
                &mut size6,
                0,
                AF_INET6,
                TCP_TABLE_OWNER_PID_ALL,
                0,
            )
        };
        if (first6 == ERROR_INSUFFICIENT_BUFFER || first6 == NO_ERROR) && size6 >= 4 {
            let mut buf = vec![0u8; size6 as usize + 128];
            let mut actual = buf.len() as u32;
            let rc = unsafe {
                GetExtendedTcpTable(
                    buf.as_mut_ptr() as *mut c_void,
                    &mut actual,
                    0,
                    AF_INET6,
                    TCP_TABLE_OWNER_PID_ALL,
                    0,
                )
            };
            if rc == NO_ERROR && actual >= 4 {
                let count = u32::from_ne_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
                let row_size = std::mem::size_of::<MibTcp6RowOwnerPid>();
                let max_rows = (actual as usize - 4) / row_size;
                let base = unsafe { buf.as_ptr().add(4) as *const MibTcp6RowOwnerPid };
                for i in 0..count.min(max_rows) {
                    let row = unsafe { &*base.add(i) };
                    if decode_win_port(row.local_port) == target_port {
                        if row.state == MIB_TCP_STATE_LISTEN {
                            return Some(row.owning_pid);
                        } else if fallback.is_none() {
                            fallback = Some(row.owning_pid);
                        }
                    }
                }
            }
        }

        fallback
    }

    pub fn process_name_by_pid(pid: u32) -> Option<String> {
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle == 0 {
            return None;
        }
        let mut buf = vec![0u16; 512];
        let mut len = buf.len() as u32;
        let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len) };
        unsafe {
            CloseHandle(handle);
        }
        if ok == 0 || len == 0 {
            return None;
        }
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        std::path::Path::new(&full)
            .file_name()
            .and_then(|n| n.to_str())
            .map(String::from)
    }
}

/// Retrieves the process executable name for a given PID.
pub fn get_process_name_by_pid(pid: u32) -> Option<String> {
    if pid == 0 {
        return Some("System Idle Process".to_string());
    }
    if pid == 4 {
        return Some("System".to_string());
    }

    #[cfg(windows)]
    {
        if let Some(name) = win_net::process_name_by_pid(pid) {
            return Some(name);
        }
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;

        let output = std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {}", pid), "/FO", "CSV", "/NH"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .ok()?;

        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout);
            return parse_tasklist_output(&text);
        }
    }

    None
}

/// Inspects the system to find the PID and process name holding `port`.
pub fn find_process_for_port(port: u16) -> (Option<u32>, Option<String>) {
    #[cfg(windows)]
    {
        if let Some(pid) = win_net::find_pid_by_tcp_port(port) {
            let name = get_process_name_by_pid(pid);
            return (Some(pid), name);
        }
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;

        if let Ok(output) = std::process::Command::new("netstat")
            .args(["-ano", "-p", "tcp"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            if output.status.success() {
                let text = String::from_utf8_lossy(&output.stdout);
                if let Some(pid) = parse_netstat_output(&text, port) {
                    let name = get_process_name_by_pid(pid);
                    return (Some(pid), name);
                }
            }
        }
    }

    (None, None)
}

/// Checks whether a TCP port is in use and identifies conflicting process details.
pub fn check_port_status(port: u16) -> PortStatus {
    let in_use = !is_port_bindable(port);
    if in_use {
        let (pid, process_name) = find_process_for_port(port);
        PortStatus {
            port,
            in_use: true,
            process_name,
            pid,
        }
    } else {
        PortStatus {
            port,
            in_use: false,
            process_name: None,
            pid: None,
        }
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#x27;")
}

fn sanitize_path(raw_path: &str) -> PathBuf {
    let mut safe = PathBuf::new();
    let trimmed = raw_path.trim_start_matches('/');
    for comp in Path::new(trimmed).components() {
        if let std::path::Component::Normal(c) = comp {
            safe.push(c);
        }
    }
    safe
}

fn render_not_found_page(domain: &str) -> Response {
    let html = format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
    <meta charset="UTF-8">
    <meta name="viewport" content="width=device-width, initial-scale=1.0">
    <title>Domain Not Registered - DockPanel</title>
    <style>
        body {{ font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; background: #0f172a; color: #f8fafc; display: flex; align-items: center; justify-content: center; height: 100vh; margin: 0; }}
        .card {{ background: #1e293b; padding: 2.5rem; border-radius: 1rem; border: 1px solid #334155; text-align: center; max-width: 500px; box-shadow: 0 10px 25px rgba(0,0,0,0.5); }}
        h1 {{ color: #f87171; margin-top: 0; font-size: 1.5rem; }}
        p {{ color: #94a3b8; font-size: 1rem; line-height: 1.6; }}
        .domain {{ color: #e2e8f0; font-weight: 600; font-family: monospace; background: #0f172a; padding: 0.2rem 0.5rem; border-radius: 0.375rem; }}
        .badge {{ background: #dc2626; color: white; padding: 0.35rem 0.75rem; border-radius: 9999px; font-size: 0.875rem; font-weight: 600; display: inline-block; margin-top: 1rem; }}
    </style>
</head>
<body>
    <div class="card">
        <h1>Domain not registered in DockPanel</h1>
        <p>The domain <span class="domain">{domain}</span> is not mapped to any site in DockPanel Desktop.</p>
        <span class="badge">404 Not Found</span>
    </div>
</body>
</html>"#,
        domain = html_escape(domain)
    );
    Response::builder()
        .status(StatusCode::NOT_FOUND)
        .header(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")
        .body(axum::body::Body::from(html))
        .unwrap()
}

fn render_stopped_page(domain: &str) -> Response {
    let html = format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
    <meta charset="UTF-8">
    <meta name="viewport" content="width=device-width, initial-scale=1.0">
    <title>{domain} - Site is Stopped</title>
    <style>
        body {{ font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; background: #0f172a; color: #f8fafc; display: flex; align-items: center; justify-content: center; height: 100vh; margin: 0; }}
        .card {{ background: #1e293b; padding: 2.5rem; border-radius: 1rem; border: 1px solid #334155; text-align: center; max-width: 500px; box-shadow: 0 10px 25px rgba(0,0,0,0.5); }}
        h1 {{ color: #f59e0b; margin-top: 0; font-size: 1.8rem; word-break: break-all; }}
        h2 {{ color: #fbbf24; font-size: 1.25rem; margin-top: 0.5rem; }}
        p {{ color: #94a3b8; font-size: 1rem; line-height: 1.6; margin-top: 1rem; }}
        .badge {{ background: #d97706; color: white; padding: 0.35rem 0.75rem; border-radius: 9999px; font-size: 0.875rem; font-weight: 600; display: inline-block; margin-top: 1rem; }}
    </style>
</head>
<body>
    <div class="card">
        <h1>{domain}</h1>
        <h2>Site is Stopped</h2>
        <p>This site is currently stopped in DockPanel Desktop. Click <strong>Start Site</strong> in DockPanel to activate.</p>
        <span class="badge">Stopped</span>
    </div>
</body>
</html>"#,
        domain = html_escape(domain)
    );
    Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")
        .body(axum::body::Body::from(html))
        .unwrap()
}

fn render_error_page(status: StatusCode, title: &str, message: &str) -> Response {
    let html = format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
    <meta charset="UTF-8">
    <meta name="viewport" content="width=device-width, initial-scale=1.0">
    <title>{title} - DockPanel</title>
    <style>
        body {{ font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; background: #0f172a; color: #f8fafc; display: flex; align-items: center; justify-content: center; height: 100vh; margin: 0; }}
        .card {{ background: #1e293b; padding: 2.5rem; border-radius: 1rem; border: 1px solid #334155; text-align: center; max-width: 500px; box-shadow: 0 10px 25px rgba(0,0,0,0.5); }}
        h1 {{ color: #f87171; margin-top: 0; font-size: 1.5rem; }}
        p {{ color: #94a3b8; font-size: 1rem; line-height: 1.6; }}
    </style>
</head>
<body>
    <div class="card">
        <h1>{title}</h1>
        <p>{message}</p>
    </div>
</body>
</html>"#,
        title = html_escape(title),
        message = html_escape(message)
    );
    Response::builder()
        .status(status)
        .header(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")
        .body(axum::body::Body::from(html))
        .unwrap()
}

fn is_hop_by_hop_or_framing_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "connection"
            | "content-length"
            | "transfer-encoding"
            | "keep-alive"
            | "te"
            | "trailer"
            | "upgrade"
    )
}

fn is_websocket_upgrade(headers: &axum::http::HeaderMap) -> bool {
    let upgrade_ws = headers
        .get(axum::http::header::UPGRADE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.trim().eq_ignore_ascii_case("websocket"))
        .unwrap_or(false);
    let conn_upgrade = headers
        .get(axum::http::header::CONNECTION)
        .and_then(|v| v.to_str().ok())
        .map(|v| {
            v.split(',')
                .any(|tok| tok.trim().eq_ignore_ascii_case("upgrade"))
        })
        .unwrap_or(false);
    upgrade_ws && conn_upgrade
}

async fn proxy_websocket_upgrade(
    worker_port: u16,
    target_path_and_query: &str,
    mut req: axum::extract::Request,
) -> Response {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    // RFC 6455: WebSocket upgrade handshakes MUST use GET.
    if req.method() != axum::http::Method::GET {
        return render_error_page(
            StatusCode::METHOD_NOT_ALLOWED,
            "405 Method Not Allowed",
            "WebSocket upgrade requests must use GET.",
        );
    }
    if target_path_and_query.contains('\r')
        || target_path_and_query.contains('\n')
        || target_path_and_query.contains('\0')
    {
        return render_error_page(
            StatusCode::BAD_REQUEST,
            "400 Bad Request",
            "Invalid request target.",
        );
    }

    let proto = req
        .extensions()
        .get::<IsHttps>()
        .map(|h| h.0)
        .unwrap_or(false);
    let headers_snapshot = req.headers().clone();
    let on_upgrade = hyper::upgrade::on(&mut req);

    let mut upstream = match tokio::time::timeout(
        std::time::Duration::from_secs(5),
        tokio::net::TcpStream::connect(("127.0.0.1", worker_port)),
    )
    .await
    {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => {
            return render_error_page(
                StatusCode::BAD_GATEWAY,
                "502 Bad Gateway",
                &format!("WebSocket worker connection failed: {}", e),
            );
        }
        Err(_) => {
            return render_error_page(
                StatusCode::GATEWAY_TIMEOUT,
                "504 Gateway Timeout",
                "Timed out connecting to WebSocket worker.",
            );
        }
    };

    let mut raw_req = format!("GET {} HTTP/1.1\r\n", target_path_and_query);
    let original_host = headers_snapshot
        .get(axum::http::header::HOST)
        .and_then(|v| v.to_str().ok())
        .filter(|s| !s.contains('\r') && !s.contains('\n') && !s.contains('\0'))
        .map(|s| s.to_string());
    if let Some(ref host_str) = original_host {
        raw_req.push_str(&format!("Host: {}\r\n", host_str));
        raw_req.push_str(&format!("X-Forwarded-Host: {}\r\n", host_str));
    } else {
        raw_req.push_str(&format!("Host: 127.0.0.1:{}\r\n", worker_port));
    }
    raw_req.push_str(&format!(
        "X-Forwarded-Proto: {}\r\nX-Forwarded-For: 127.0.0.1\r\n",
        if proto { "https" } else { "http" }
    ));

    for (name, val) in headers_snapshot.iter() {
        let lower = name.as_str().to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "host"
                | "x-forwarded-host"
                | "x-forwarded-proto"
                | "x-forwarded-for"
                | "content-length"
                | "transfer-encoding"
        ) {
            continue;
        }
        if name.as_str().contains('\r') || name.as_str().contains('\n') || name.as_str().contains('\0') {
            continue;
        }
        if let Ok(v_str) = val.to_str() {
            if v_str.contains('\r') || v_str.contains('\n') || v_str.contains('\0') {
                return render_error_page(
                    StatusCode::BAD_REQUEST,
                    "400 Bad Request",
                    "Invalid header value in WebSocket upgrade.",
                );
            }
            raw_req.push_str(&format!("{}: {}\r\n", name.as_str(), v_str));
        }
    }
    raw_req.push_str("\r\n");

    if let Err(e) = upstream.write_all(raw_req.as_bytes()).await {
        return render_error_page(
            StatusCode::BAD_GATEWAY,
            "502 Bad Gateway",
            &format!("Failed sending WebSocket upgrade to worker: {}", e),
        );
    }

    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 2048];
    let header_end = loop {
        match tokio::time::timeout(std::time::Duration::from_secs(5), upstream.read(&mut tmp)).await
        {
            Ok(Ok(0)) => {
                return render_error_page(
                    StatusCode::BAD_GATEWAY,
                    "502 Bad Gateway",
                    "Worker closed connection before completing WebSocket handshake.",
                );
            }
            Ok(Ok(n)) => {
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos + 4;
                }
                if buf.len() > 32 * 1024 {
                    return render_error_page(
                        StatusCode::BAD_GATEWAY,
                        "502 Bad Gateway",
                        "WebSocket handshake headers exceeded 32 KB limit.",
                    );
                }
            }
            Ok(Err(e)) => {
                return render_error_page(
                    StatusCode::BAD_GATEWAY,
                    "502 Bad Gateway",
                    &format!("WebSocket handshake read error: {}", e),
                );
            }
            Err(_) => {
                return render_error_page(
                    StatusCode::GATEWAY_TIMEOUT,
                    "504 Gateway Timeout",
                    "WebSocket handshake timed out.",
                );
            }
        }
    };

    let head_str = String::from_utf8_lossy(&buf[..header_end]);
    let leftover = buf[header_end..].to_vec();
    let mut lines = head_str.split("\r\n");
    let status_line = lines.next().unwrap_or("HTTP/1.1 502 Bad Gateway");
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .and_then(|c| StatusCode::from_u16(c).ok())
        .unwrap_or(StatusCode::BAD_GATEWAY);

    let mut res_builder = Response::builder().status(status_code);
    for line in lines {
        if line.is_empty() {
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            if let (Ok(hk), Ok(hv)) = (
                axum::http::HeaderName::from_bytes(k.trim().as_bytes()),
                axum::http::HeaderValue::from_bytes(v.trim().as_bytes()),
            ) {
                res_builder = res_builder.header(hk, hv);
            }
        }
    }

    if status_code == StatusCode::SWITCHING_PROTOCOLS {
        tokio::spawn(async move {
            if let Ok(upgraded) = on_upgrade.await {
                let mut client_io = hyper_util::rt::TokioIo::new(upgraded);
                if !leftover.is_empty() && client_io.write_all(&leftover).await.is_err() {
                    return;
                }
                let _ = tokio::io::copy_bidirectional(&mut client_io, &mut upstream).await;
            }
        });
        return res_builder.body(axum::body::Body::empty()).unwrap();
    }

    res_builder.body(axum::body::Body::from(leftover)).unwrap()
}

async fn proxy_to_worker(
    worker_port: u16,
    target_path_and_query: &str,
    req: axum::extract::Request,
) -> Response {
    if is_websocket_upgrade(req.headers()) {
        return proxy_websocket_upgrade(worker_port, target_path_and_query, req).await;
    }

    static CLIENT: std::sync::LazyLock<reqwest::Client> = std::sync::LazyLock::new(|| {
        reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_default()
    });

    let proto = req
        .extensions()
        .get::<IsHttps>()
        .map(|h| h.0)
        .unwrap_or(false);
    let (parts, body) = req.into_parts();
    let url = format!("http://127.0.0.1:{}{}", worker_port, target_path_and_query);

    let method = match reqwest::Method::from_bytes(parts.method.as_str().as_bytes()) {
        Ok(m) => m,
        Err(_) => {
            return Response::builder()
                .status(StatusCode::BAD_REQUEST)
                .body(axum::body::Body::from("Invalid HTTP method"))
                .unwrap();
        }
    };

    let mut builder = CLIENT.request(method, &url);

    let original_host = parts
        .headers
        .get(axum::http::header::HOST)
        .and_then(|h| h.to_str().ok())
        .map(|s| s.to_string());

    for (name, val) in parts.headers.iter() {
        if name != axum::http::header::HOST && !is_hop_by_hop_or_framing_header(name.as_str()) {
            if let (Ok(hname), Ok(hval)) = (
                reqwest::header::HeaderName::from_bytes(name.as_str().as_bytes()),
                reqwest::header::HeaderValue::from_bytes(val.as_bytes()),
            ) {
                builder = builder.header(hname, hval);
            }
        }
    }

    if let Some(host_str) = &original_host {
        if let Ok(hval) = reqwest::header::HeaderValue::from_str(host_str) {
            builder = builder.header(reqwest::header::HOST, hval.clone());
            builder = builder.header("x-forwarded-host", hval);
        }
    }
    builder = builder.header("x-forwarded-proto", if proto { "https" } else { "http" });
    builder = builder.header("x-forwarded-for", "127.0.0.1");
    builder = builder.body(reqwest::Body::wrap_stream(body.into_data_stream()));

    match builder.send().await {
        Ok(resp) => {
            let status = StatusCode::from_u16(resp.status().as_u16())
                .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);

            let mut res_builder = Response::builder().status(status);

            for (k, v) in resp.headers().iter() {
                if k != reqwest::header::TRANSFER_ENCODING && k != reqwest::header::CONNECTION {
                    if let (Ok(hk), Ok(hv)) = (
                        axum::http::HeaderName::from_bytes(k.as_str().as_bytes()),
                        axum::http::HeaderValue::from_bytes(v.as_bytes()),
                    ) {
                        res_builder = res_builder.header(hk, hv);
                    }
                }
            }

            res_builder
                .body(axum::body::Body::from_stream(resp.bytes_stream()))
                .unwrap()
        }
        Err(e) => Response::builder()
            .status(StatusCode::BAD_GATEWAY)
            .header(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")
            .body(axum::body::Body::from(format!(
                "<!DOCTYPE html><html><body><h1>502 Bad Gateway</h1><p>Error connecting to worker: {}</p></body></html>",
                html_escape(&e.to_string())
            )))
            .unwrap(),
    }
}

fn match_site_redirect(
    redirects: &[crate::state::SiteRedirect],
    req_path: &str,
) -> Option<(StatusCode, String)> {
    for r in redirects {
        let src = r.source.trim();
        let tgt = r.target.trim();
        if src.is_empty() || tgt.is_empty() {
            continue;
        }
        let status = if r.redirect_type.trim() == "302" {
            StatusCode::FOUND
        } else {
            StatusCode::MOVED_PERMANENTLY
        };
        if let Some(prefix) = src.strip_suffix("/*") {
            let norm_prefix = if prefix.is_empty() { "/" } else { prefix };
            if req_path == norm_prefix || req_path.starts_with(&format!("{}/", norm_prefix.trim_end_matches('/'))) {
                let suffix = req_path
                    .strip_prefix(norm_prefix.trim_end_matches('/'))
                    .unwrap_or("");
                let dest = if let Some(base) = tgt.strip_suffix("/*") {
                    format!("{}{}", base.trim_end_matches('/'), suffix)
                } else {
                    tgt.to_string()
                };
                return Some((status, dest));
            }
        } else if req_path == src {
            return Some((status, tgt.to_string()));
        }
    }
    None
}

pub async fn handle_router_request(req: axum::extract::Request, state: Arc<AppState>) -> Response {
    let req_started = std::time::Instant::now();
    let method_str = req.method().as_str().to_string();
    let is_https = req.extensions().get::<IsHttps>().map(|h| h.0).unwrap_or(false);
    let path_and_query_for_log = req
        .uri()
        .path_and_query()
        .map(|p| p.as_str().to_string())
        .unwrap_or_else(|| req.uri().path().to_string());

    // 1. Extract Host header. Strip port if present.
    let host_header = match req.headers().get(axum::http::header::HOST).and_then(|h| h.to_str().ok()) {
        Some(h) if !h.trim().is_empty() => h.trim(),
        _ => {
            return Response::builder()
                .status(StatusCode::BAD_REQUEST)
                .header(axum::http::header::CONTENT_TYPE, "text/plain; charset=utf-8")
                .body(axum::body::Body::from("Bad Request: Missing Host header"))
                .unwrap();
        }
    };

    let domain = host_header.split(':').next().unwrap_or(host_header).trim();

    // 2. Lookup site by primary domain or alias
    let site = match state.resolve_site_by_host(domain) {
        Some(s) => s,
        None => {
            // 3. Domain not registered in DockPanel
            return render_not_found_page(domain);
        }
    };

    let req_path_only = req.uri().path().to_string();
    let client_ip = req
        .headers()
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("127.0.0.1")
        .to_string();

    let resp = route_matched_site_request(req, &state, &site).await;
    let elapsed_ms = req_started.elapsed().as_millis();
    let status_code = resp.status().as_u16();
    let resp_bytes = resp
        .headers()
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    state.record_site_traffic(&site.domain, &req_path_only, status_code, resp_bytes, &client_ip);
    let scheme = if is_https { "HTTPS" } else { "HTTP" };
    let location_note = resp
        .headers()
        .get(axum::http::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .map(|loc| format!(" (Location: {})", loc))
        .unwrap_or_default();
    state.append_site_access_log(
        &site.domain,
        &format!(
            "{} {} {} -> {}{} [{}ms]",
            scheme, method_str, path_and_query_for_log, status_code, location_note, elapsed_ms
        ),
    );
    resp
}

async fn ensure_worker_port_on_demand(
    state: &Arc<AppState>,
    site: &crate::state::LocalSite,
) -> Option<u16> {
    if let Some(port) = state.get_site_worker_port(&site.domain) {
        state.touch_site_activity(&site.domain);
        return Some(port);
    }
    if !state.is_on_demand_mode() {
        return None;
    }
    let wake_lock = state.domain_wake_lock(&site.domain);
    let _guard = wake_lock.lock().await;
    if let Some(port) = state.get_site_worker_port(&site.domain) {
        state.touch_site_activity(&site.domain);
        return Some(port);
    }
    let st_clone = state.clone();
    let site_clone = site.clone();
    let _ = tokio::task::spawn_blocking(move || {
        st_clone.spawn_site_worker(&site_clone);
    })
    .await;
    let port = state.get_site_worker_port(&site.domain);
    if port.is_some() {
        state.touch_site_activity(&site.domain);
    }
    port
}

/// Returns true if a static request targets a dotfile/hidden directory (other than
/// `/.well-known/`) or a sensitive backup/database file extension that should never be
/// served publicly by the local HTTP router.
fn is_sensitive_static_request(uri_path: &str, target_path: &std::path::Path) -> bool {
    for seg in uri_path.split(['/', '\\']) {
        if seg.is_empty() {
            continue;
        }
        if seg.starts_with('.') && !seg.eq_ignore_ascii_case(".well-known") {
            return true;
        }
    }
    for comp in target_path.components() {
        if let std::path::Component::Normal(os) = comp {
            let s = os.to_string_lossy();
            if s.starts_with('.') && !s.eq_ignore_ascii_case(".well-known") {
                return true;
            }
        }
    }
    if let Some(ext) = target_path.extension().and_then(|e| e.to_str()) {
        if matches!(
            ext.to_ascii_lowercase().as_str(),
            "sql" | "bak" | "sqlite" | "sqlite3" | "old" | "swp" | "orig"
        ) {
            return true;
        }
    }
    false
}

async fn route_matched_site_request(
    req: axum::extract::Request,
    state: &Arc<AppState>,
    site: &crate::state::LocalSite,
) -> Response {
    // 4. If site status is "stopped"
    if site.status.eq_ignore_ascii_case("stopped") {
        return render_stopped_page(&site.domain);
    }

    state.touch_site_activity(&site.domain);

    // 4b. Enforce HTTP Basic Password Protection when enabled for this site
    if let Some((expected_user, expected_hash)) = state.get_site_pass_protect(&site.domain) {
        let authorized = req
            .headers()
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|h| h.strip_prefix("Basic ").or_else(|| h.strip_prefix("basic ")))
            .and_then(|b64| base64::engine::general_purpose::STANDARD.decode(b64.trim()).ok())
            .and_then(|raw| String::from_utf8(raw).ok())
            .and_then(|pair| {
                let (u, p) = pair.split_once(':')?;
                Some(
                    crate::state::constant_time_eq_bytes(u.as_bytes(), expected_user.as_bytes())
                        && crate::state::verify_site_password(p, &expected_hash),
                )
            })
            .unwrap_or(false);

        if !authorized {
            return Response::builder()
                .status(StatusCode::UNAUTHORIZED)
                .header(
                    axum::http::header::WWW_AUTHENTICATE,
                    "Basic realm=\"DockPanel Protected Site\"",
                )
                .header(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")
                .body(axum::body::Body::from(
                    "<!DOCTYPE html><html><body><h1>401 Unauthorized</h1><p>Authentication required.</p></body></html>",
                ))
                .unwrap();
        }
    }

    // 5. Site status is active (or other non-stopped)
    let uri_path = req.uri().path().to_string();
    let path_and_query_str = req
        .uri()
        .path_and_query()
        .map(|p| p.as_str().to_string())
        .unwrap_or_else(|| uri_path.clone());

    // 5a. Enforce per-site redirect rules (301 / 302) before serving or proxying
    if let Some((redir_status, location)) = match_site_redirect(&site.redirects, &uri_path) {
        return Response::builder()
            .status(redir_status)
            .header(axum::http::header::LOCATION, location)
            .body(axum::body::Body::empty())
            .unwrap();
    }
    let safe_rel = sanitize_path(&uri_path);
    let doc_root = state.effective_php_doc_root(&site);
    let target_path = doc_root.join(&safe_rel);
    if let (Ok(canon_root), Ok(canon_target)) = (doc_root.canonicalize(), target_path.canonicalize()) {
        if !canon_target.starts_with(&canon_root) {
            return render_error_page(
                StatusCode::FORBIDDEN,
                "Forbidden",
                "Access outside the site document root is not allowed.",
            );
        }
    }

    let worker_port = state.get_site_worker_port(&site.domain);

    // Proxying runtimes (Node.js / Reverse Proxy) forward all requests to their local process/target
    if site.runtime == "node" || site.runtime == "proxy" {
        let port_opt = if site.runtime == "node" {
            ensure_worker_port_on_demand(state, site).await
        } else {
            worker_port
        };
        if let Some(port) = port_opt {
            return proxy_to_worker(port, &path_and_query_str, req).await;
        } else {
            return render_error_page(
                StatusCode::BAD_GATEWAY,
                "Application Worker Not Running",
                &format!(
                    "Application process is not running for site '{}'. Start the site in DockPanel.",
                    site.domain
                ),
            );
        }
    }

    // Block direct access to dotfiles (.env, .git, .htaccess, .ht.sqlite, etc. except /.well-known/)
    // and sensitive dump/backup file extensions (.sql, .bak, .sqlite, .old, .swp).
    if is_sensitive_static_request(&uri_path, &target_path) {
        return render_error_page(
            StatusCode::FORBIDDEN,
            "403 Forbidden",
            "Access to hidden or sensitive files is not permitted.",
        );
    }

    // If path points to an existing file in site.document_root
    if target_path.is_file() {
        let is_php = target_path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("php"))
            .unwrap_or(false);

        if is_php {
            let lower_uri = uri_path.to_ascii_lowercase();
            if (lower_uri.contains("/wp-content/uploads/") || lower_uri.contains("/uploads/"))
                && crate::wordpress::is_php_blocked_in_uploads(&state.site_dir(site))
            {
                return render_error_page(
                    StatusCode::FORBIDDEN,
                    "403 Forbidden",
                    "PHP execution inside WordPress uploads directory is disabled by security hardening.",
                );
            }
            if let Some(port) = ensure_worker_port_on_demand(state, site).await {
                return proxy_to_worker(port, &path_and_query_str, req).await;
            } else {
                return render_error_page(
                    StatusCode::BAD_GATEWAY,
                    "PHP Worker Not Running",
                    &format!("PHP worker is not running for site '{}'. Start the site in DockPanel.", site.domain),
                );
            }
        } else {
            // Stream static file asynchronously with ETag / 304 / Range support
            return serve_static_file_streaming(&target_path, req.headers(), None).await;
        }
    }

    // If path is a directory (or "/")
    if target_path.is_dir() || uri_path == "/" {
        let index_php = target_path.join("index.php");
        let index_html = target_path.join("index.html");

        if index_php.is_file() {
            if let Some(port) = ensure_worker_port_on_demand(state, site).await {
                // Preserve the original URI ("/" or "/wp-admin/") instead of rewriting to
                // "/index.php", otherwise WordPress canonical redirects emit an infinite 301 loop.
                return proxy_to_worker(port, &path_and_query_str, req).await;
            } else {
                return render_error_page(
                    StatusCode::BAD_GATEWAY,
                    "PHP Worker Not Running",
                    &format!("PHP worker is not running for site '{}'. Start the site in DockPanel.", site.domain),
                );
            }
        } else if index_html.is_file() {
            return serve_static_file_streaming(
                &index_html,
                req.headers(),
                Some("text/html; charset=utf-8"),
            )
            .await;
        } else if let Some(port) = worker_port {
            return proxy_to_worker(port, &path_and_query_str, req).await;
        } else {
            return Response::builder()
                .status(StatusCode::NOT_FOUND)
                .header(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")
                .body(axum::body::Body::from("<!DOCTYPE html><html><body><h1>404 Not Found</h1><p>No index.php or index.html found in directory.</p></body></html>"))
                .unwrap();
        }
    }

    // Path does not exist as file or directory on disk
    let fallback_port = if site.runtime == "php" {
        ensure_worker_port_on_demand(state, site).await
    } else {
        worker_port
    };
    if let Some(port) = fallback_port {
        proxy_to_worker(port, &path_and_query_str, req).await
    } else {
        Response::builder()
            .status(StatusCode::NOT_FOUND)
            .header(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")
            .body(axum::body::Body::from("<!DOCTYPE html><html><body><h1>404 Not Found</h1><p>The requested file does not exist.</p></body></html>"))
            .unwrap()
    }
}

/// Parses a single HTTP `Range: bytes=...` header against a file of `total_len` bytes.
fn parse_single_byte_range(header_val: &str, total_len: u64) -> Option<(u64, u64)> {
    let spec = header_val.trim().strip_prefix("bytes=")?;
    if spec.contains(',') || total_len == 0 {
        return None;
    }
    let (start_s, end_s) = spec.split_once('-')?;
    let start_s = start_s.trim();
    let end_s = end_s.trim();
    if start_s.is_empty() {
        let suffix: u64 = end_s.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = total_len.saturating_sub(suffix);
        return Some((start, total_len - 1));
    }
    let start: u64 = start_s.parse().ok()?;
    if start >= total_len {
        return None;
    }
    let end = if end_s.is_empty() {
        total_len - 1
    } else {
        let parsed: u64 = end_s.parse().ok()?;
        if parsed < start {
            return None;
        }
        parsed.min(total_len - 1)
    };
    Some((start, end))
}

/// Streams a static file from disk using `tokio::fs::File` + `ReaderStream`
/// with `ETag`, `304 Not Modified`, and single-range `206 Partial Content` support.
async fn serve_static_file_streaming(
    path: &Path,
    req_headers: &axum::http::HeaderMap,
    forced_content_type: Option<&str>,
) -> Response {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};

    let meta = match tokio::fs::metadata(path).await {
        Ok(m) if m.is_file() => m,
        _ => {
            return Response::builder()
                .status(StatusCode::NOT_FOUND)
                .body(axum::body::Body::from("File not found"))
                .unwrap();
        }
    };
    let total_len = meta.len();
    let (mod_secs, mod_nanos) = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| (d.as_secs(), d.subsec_nanos()))
        .unwrap_or((0, 0));
    let etag = format!("\"dp-{total_len:x}-{mod_secs:x}-{mod_nanos:x}\"");

    if let Some(inm) = req_headers
        .get(axum::http::header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
    {
        let matched = inm
            .split(',')
            .map(|t| t.trim().trim_start_matches("W/"))
            .any(|t| t == "*" || t == etag);
        if matched {
            return Response::builder()
                .status(StatusCode::NOT_MODIFIED)
                .header(axum::http::header::ETAG, &etag)
                .header(axum::http::header::ACCEPT_RANGES, "bytes")
                .header(axum::http::header::CACHE_CONTROL, "no-cache")
                .body(axum::body::Body::empty())
                .unwrap();
        }
    }

    let content_type = if let Some(ct) = forced_content_type {
        ct.to_string()
    } else {
        let mime = mime_guess::from_path(path).first_or_octet_stream();
        if mime.as_ref() == "text/html" {
            "text/html; charset=utf-8".to_string()
        } else {
            mime.as_ref().to_string()
        }
    };

    let mut file = match tokio::fs::File::open(path).await {
        Ok(f) => f,
        Err(_) => {
            return Response::builder()
                .status(StatusCode::NOT_FOUND)
                .body(axum::body::Body::from("File not found"))
                .unwrap();
        }
    };

    if let Some(range_val) = req_headers
        .get(axum::http::header::RANGE)
        .and_then(|v| v.to_str().ok())
    {
        if let Some((start, end)) = parse_single_byte_range(range_val, total_len) {
            let chunk_len = end - start + 1;
            if file.seek(std::io::SeekFrom::Start(start)).await.is_ok() {
                let limited = file.take(chunk_len);
                let stream = tokio_util::io::ReaderStream::with_capacity(limited, 64 * 1024);
                return Response::builder()
                    .status(StatusCode::PARTIAL_CONTENT)
                    .header(axum::http::header::CONTENT_TYPE, &content_type)
                    .header(axum::http::header::CONTENT_LENGTH, chunk_len)
                    .header(
                        axum::http::header::CONTENT_RANGE,
                        format!("bytes {start}-{end}/{total_len}"),
                    )
                    .header(axum::http::header::ACCEPT_RANGES, "bytes")
                    .header(axum::http::header::ETAG, &etag)
                    .body(axum::body::Body::from_stream(stream))
                    .unwrap();
            }
        } else {
            return Response::builder()
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(axum::http::header::CONTENT_RANGE, format!("bytes */{total_len}"))
                .body(axum::body::Body::empty())
                .unwrap();
        }
    }

    let stream = tokio_util::io::ReaderStream::with_capacity(file, 64 * 1024);
    Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, &content_type)
        .header(axum::http::header::CONTENT_LENGTH, total_len)
        .header(axum::http::header::ACCEPT_RANGES, "bytes")
        .header(axum::http::header::ETAG, &etag)
        .body(axum::body::Body::from_stream(stream))
        .unwrap()
}

pub fn start_site_router_checked(
    state: Arc<AppState>,
    port: u16,
) -> (tokio::task::JoinHandle<()>, tokio::sync::oneshot::Receiver<bool>) {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let handle = tokio::spawn(async move {
        let state_clone = state.clone();
        let app = axum::Router::new().fallback(move |req: axum::extract::Request| {
            let s = state_clone.clone();
            async move { handle_router_request(req, s).await }
        });

        let bind_result = tokio::net::TcpListener::bind(("127.0.0.1", port)).await;

        match bind_result {
            Ok(listener) => {
                let _ = tx.send(true);
                let _ = axum::serve(listener, app).await;
            }
            Err(e) => {
                eprintln!("Failed to bind site router on port {}: {}", port, e);
                let _ = tx.send(false);
            }
        }
    });
    (handle, rx)
}

pub fn start_site_router(state: Arc<AppState>, port: u16) -> tokio::task::JoinHandle<()> {
    let (handle, _rx) = start_site_router_checked(state, port);
    handle
}

pub fn start_ssl_site_router_checked(
    state: Arc<AppState>,
    port: u16,
) -> (tokio::task::JoinHandle<()>, tokio::sync::oneshot::Receiver<bool>) {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let handle = tokio::spawn(async move {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let mut tls_cfg = rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_cert_resolver(state.cert_resolver.clone());
        tls_cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(tls_cfg));

        let bind_result = tokio::net::TcpListener::bind(("127.0.0.1", port)).await;

        let listener = match bind_result {
            Ok(l) => {
                let _ = tx.send(true);
                l
            }
            Err(e) => {
                eprintln!("Failed to bind HTTPS site router on port {}: {}", port, e);
                let _ = tx.send(false);
                return;
            }
        };

        let state_clone = state.clone();
        let app = axum::Router::new()
            .fallback(move |req: axum::extract::Request| {
                let s = state_clone.clone();
                async move { handle_router_request(req, s).await }
            })
            .layer(axum::Extension(IsHttps(true)));

        loop {
            let Ok((stream, _peer)) = listener.accept().await else {
                continue;
            };
            let acc = acceptor.clone();
            let svc = app.clone();
            tokio::spawn(async move {
                let Ok(tls_stream) = acc.accept(stream).await else {
                    return;
                };
                let io = hyper_util::rt::TokioIo::new(tls_stream);
                let hyper_svc = hyper_util::service::TowerToHyperService::new(svc);
                let _ = hyper_util::server::conn::auto::Builder::new(
                    hyper_util::rt::TokioExecutor::new(),
                )
                .serve_connection(io, hyper_svc)
                .await;
            });
        }
    });
    (handle, rx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_port_checker_available_port() {
        // Binding to port 0 checks random free port
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let status = check_port_status(port);
        assert!(!status.in_use);
        assert_eq!(status.port, port);
        assert!(status.pid.is_none());
        assert!(status.process_name.is_none());
    }

    #[test]
    fn test_port_checker_occupied_port() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let status = check_port_status(port);
        assert!(status.in_use);
        assert_eq!(status.port, port);
        drop(listener);
    }

    #[test]
    fn test_check_port_status_occupied_apache_80() {
        let status = check_port_status(80);
        if status.in_use {
            assert_eq!(status.port, 80);
            assert!(status.pid.is_some());
            if let Some(ref name) = status.process_name {
                assert!(!name.trim().is_empty(), "Expected resolved process name for port 80 listener");
            }
        }
    }

    #[test]
    fn test_parse_netstat_output() {
        let mock = r#"
Active Connections

  Proto  Local Address          Foreign Address        State           PID
  TCP    0.0.0.0:80             0.0.0.0:0              LISTENING       20408
  TCP    0.0.0.0:135            0.0.0.0:0              LISTENING       1184
  TCP    127.0.0.1:8080         0.0.0.0:0              LISTENING       5678
  TCP    192.168.1.10:60000     23.15.142.75:80        ESTABLISHED     3716
  TCP    [::]:80                [::]:0                 LISTENING       20408
"#;
        assert_eq!(parse_netstat_output(mock, 80), Some(20408));
        assert_eq!(parse_netstat_output(mock, 8080), Some(5678));
        assert_eq!(parse_netstat_output(mock, 135), Some(1184));
        assert_eq!(parse_netstat_output(mock, 9999), None);
        assert_eq!(parse_netstat_output(mock, 60000), Some(3716));
    }

    #[test]
    fn test_parse_tasklist_output() {
        let mock = "\"httpd.exe\",\"20408\",\"Console\",\"1\",\"21,312 K\"\r\n";
        assert_eq!(parse_tasklist_output(mock), Some("httpd.exe".to_string()));

        let empty = "INFO: No tasks are running which match the specified criteria.\r\n";
        assert_eq!(parse_tasklist_output(empty), None);
    }

    #[test]
    fn test_router_config_serialization() {
        let config = RouterConfig {
            preferred_port: 80,
            active_port: 8080,
        };
        let json = serde_json::to_string(&config).unwrap();
        let deserialized: RouterConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(config, deserialized);

        // Test defaults on empty JSON
        let default_deser: RouterConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(default_deser.preferred_port, 80);
        assert_eq!(default_deser.active_port, 80);
    }

    #[tokio::test]
    async fn test_stopped_site_returns_holding_page() {
        use std::sync::Arc;
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_router_test_{}", uuid::Uuid::new_v4()));
        let config_dir = temp_dir.join("config");
        let sites_dir = temp_dir.join("sites");
        let state = Arc::new(crate::state::AppState::new_with_dirs(config_dir, sites_dir));
        let _site = state.create_site("test-stopped.test", Some("8.3")).unwrap();
        // Mark site as stopped
        {
            let mut data = state.data.lock().unwrap();
            if let Some(s) = data.sites.iter_mut().find(|s| s.domain == "test-stopped.test") {
                s.status = "stopped".to_string();
            }
        }

        let req = axum::http::Request::builder()
            .header("host", "test-stopped.test:8080")
            .uri("/")
            .body(axum::body::Body::empty())
            .unwrap();

        let resp = handle_router_request(req, state).await;
        assert_eq!(resp.status(), axum::http::StatusCode::OK);
        let body_bytes = axum::body::to_bytes(resp.into_body(), 1024 * 64).await.unwrap();
        let body_str = String::from_utf8_lossy(&body_bytes);
        assert!(body_str.contains("Site is Stopped"));
        assert!(body_str.contains("DockPanel Desktop"));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_domain_not_registered_returns_404() {
        use std::sync::Arc;
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_router_404_{}", uuid::Uuid::new_v4()));
        let config_dir = temp_dir.join("config");
        let sites_dir = temp_dir.join("sites");
        let state = Arc::new(crate::state::AppState::new_with_dirs(config_dir, sites_dir));

        let req = axum::http::Request::builder()
            .header("host", "unregistered-domain.test")
            .uri("/")
            .body(axum::body::Body::empty())
            .unwrap();

        let resp = handle_router_request(req, state).await;
        assert_eq!(resp.status(), axum::http::StatusCode::NOT_FOUND);
        let body_bytes = axum::body::to_bytes(resp.into_body(), 1024 * 64).await.unwrap();
        let body_str = String::from_utf8_lossy(&body_bytes);
        assert!(body_str.contains("Domain not registered in DockPanel"));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_missing_host_header_returns_400() {
        use std::sync::Arc;
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_router_400_{}", uuid::Uuid::new_v4()));
        let config_dir = temp_dir.join("config");
        let sites_dir = temp_dir.join("sites");
        let state = Arc::new(crate::state::AppState::new_with_dirs(config_dir, sites_dir));

        let req = axum::http::Request::builder()
            .uri("/")
            .body(axum::body::Body::empty())
            .unwrap();

        let resp = handle_router_request(req, state).await;
        assert_eq!(resp.status(), axum::http::StatusCode::BAD_REQUEST);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_active_site_serves_static_file() {
        use std::sync::Arc;
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_router_static_{}", uuid::Uuid::new_v4()));
        let config_dir = temp_dir.join("config");
        let sites_dir = temp_dir.join("sites");
        let state = Arc::new(crate::state::AppState::new_with_dirs(config_dir, sites_dir));
        let site = state.create_site("my-static-site.test", Some("8.3")).unwrap();

        // Add a custom css file
        let css_path = Path::new(&site.document_root).join("style.css");
        std::fs::write(&css_path, "body { background: purple; }").unwrap();

        // 1. Test index.html on "/"
        let req1 = axum::http::Request::builder()
            .header("host", "my-static-site.test:80")
            .uri("/")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp1 = handle_router_request(req1, state.clone()).await;
        assert_eq!(resp1.status(), axum::http::StatusCode::OK);
        assert_eq!(resp1.headers().get("content-type").unwrap(), "text/html; charset=utf-8");
        let b1 = axum::body::to_bytes(resp1.into_body(), 1024 * 64).await.unwrap();
        assert!(String::from_utf8_lossy(&b1).contains("my-static-site.test"));

        // 2. Test style.css on "/style.css"
        let req2 = axum::http::Request::builder()
            .header("host", "my-static-site.test")
            .uri("/style.css")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp2 = handle_router_request(req2, state).await;
        assert_eq!(resp2.status(), axum::http::StatusCode::OK);
        assert_eq!(resp2.headers().get("content-type").unwrap(), "text/css");
        let b2 = axum::body::to_bytes(resp2.into_body(), 1024 * 64).await.unwrap();
        assert_eq!(String::from_utf8_lossy(&b2), "body { background: purple; }");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_active_site_proxies_to_php_worker() {
        use std::sync::Arc;
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_router_php_{}", uuid::Uuid::new_v4()));
        let config_dir = temp_dir.join("config");
        let sites_dir = temp_dir.join("sites");
        let state = Arc::new(crate::state::AppState::new_with_dirs(config_dir, sites_dir));
        let site = state.create_site("php-test.test", Some("8.3")).unwrap();

        // Create index.php in document root
        let php_file = Path::new(&site.document_root).join("index.php");
        std::fs::write(&php_file, "<?php echo 'Mock PHP'; ?>").unwrap();

        // Spawn mock PHP worker
        let mock_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mock_port = mock_listener.local_addr().unwrap().port();

        let mock_server = tokio::spawn(async move {
            let mock_app = axum::Router::new().fallback(|req: axum::extract::Request| async move {
                let path = req.uri().to_string();
                let has_keep_alive = req.headers().contains_key("keep-alive");
                let has_te = req.headers().contains_key("te");
                let has_upgrade = req.headers().contains_key("upgrade");
                let has_trailer = req.headers().contains_key("trailer");
                let has_custom = req.headers().get("x-custom-test").and_then(|v| v.to_str().ok()) == Some("ok");
                axum::response::Response::builder()
                    .status(axum::http::StatusCode::OK)
                    .header("x-mock-php", "true")
                    .header("x-stripped-hop", format!("{},{},{},{}", has_keep_alive, has_te, has_upgrade, has_trailer))
                    .header("x-custom-forwarded", has_custom.to_string())
                    .body(axum::body::Body::from(format!("Hello from PHP Worker at {}", path)))
                    .unwrap()
            });
            let _ = axum::serve(mock_listener, mock_app).await;
        });

        // Set worker port in state
        state.set_site_worker_port("php-test.test", mock_port);

        // Send request to "/" with hop-by-hop headers that should be stripped
        let req = axum::http::Request::builder()
            .header("host", "php-test.test")
            .header("keep-alive", "timeout=5")
            .header("te", "trailers")
            .header("upgrade", "websocket")
            .header("trailer", "X-Trailer")
            .header("x-custom-test", "ok")
            .uri("/?page=about")
            .body(axum::body::Body::empty())
            .unwrap();

        let resp = handle_router_request(req, state.clone()).await;
        assert_eq!(resp.status(), axum::http::StatusCode::OK);
        assert_eq!(resp.headers().get("x-mock-php").unwrap(), "true");
        assert_eq!(resp.headers().get("x-stripped-hop").unwrap(), "false,false,false,false");
        assert_eq!(resp.headers().get("x-custom-forwarded").unwrap(), "true");
        let b = axum::body::to_bytes(resp.into_body(), 1024 * 64).await.unwrap();
        let body_str = String::from_utf8_lossy(&b);
        assert!(body_str.contains("Hello from PHP Worker at /?page=about"));

        mock_server.abort();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_real_php_worker_with_laravel_router_script() {
        use std::sync::Arc;

        if crate::state::find_php_binary(None).is_none() {
            return;
        }

        let temp_dir = std::env::temp_dir().join(format!(
            "dockpanel_real_php_laravel_{}",
            uuid::Uuid::new_v4()
        ));
        let config_dir = temp_dir.join("config");
        let sites_dir = temp_dir.join("sites");
        let state = Arc::new(crate::state::AppState::new_with_dirs(config_dir, sites_dir));
        let site = state.create_site("real-laravel.test", Some("8.3")).unwrap();
        state.update_site_preset(&site.id, "laravel");
        let site = state.get_site(&site.id).unwrap();

        let base_dir = Path::new(&site.document_root);
        let public_dir = base_dir.join("public");
        std::fs::create_dir_all(&public_dir).unwrap();
        std::fs::write(base_dir.join(".env"), "APP_NAME=RealLaravelTest\n").unwrap();
        std::fs::write(
            public_dir.join("index.php"),
            "<?php echo 'URI=' . ($_SERVER['REQUEST_URI'] ?? '') . '|SCRIPT=' . ($_SERVER['SCRIPT_NAME'] ?? '') . '|APP=' . (getenv('APP_NAME') ?: ''); ?>",
        )
        .unwrap();
        std::fs::write(public_dir.join("style.css"), "h1{color:red}").unwrap();

        state.spawn_site_worker(&site);

        // Wait briefly for php.exe -S to bind
        let worker_port = state.get_site_worker_port("real-laravel.test").expect("worker port");
        for _ in 0..30 {
            if tokio::net::TcpStream::connect(("127.0.0.1", worker_port)).await.is_ok() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }

        // 1. Root "/"
        let r1 = handle_router_request(
            axum::http::Request::builder()
                .header("host", "real-laravel.test")
                .uri("/")
                .body(axum::body::Body::empty())
                .unwrap(),
            state.clone(),
        )
        .await;
        assert_eq!(r1.status(), axum::http::StatusCode::OK);
        let b1 = axum::body::to_bytes(r1.into_body(), 16 * 1024).await.unwrap();
        assert_eq!(
            String::from_utf8_lossy(&b1),
            "URI=/|SCRIPT=/index.php|APP=RealLaravelTest"
        );

        // 2. Pretty Laravel route "/users/42?sort=asc"
        let r2 = handle_router_request(
            axum::http::Request::builder()
                .header("host", "real-laravel.test")
                .uri("/users/42?sort=asc")
                .body(axum::body::Body::empty())
                .unwrap(),
            state.clone(),
        )
        .await;
        assert_eq!(r2.status(), axum::http::StatusCode::OK);
        let b2 = axum::body::to_bytes(r2.into_body(), 16 * 1024).await.unwrap();
        assert_eq!(
            String::from_utf8_lossy(&b2),
            "URI=/users/42?sort=asc|SCRIPT=/index.php|APP=RealLaravelTest"
        );

        // 3. Static asset inside public/
        let r3 = handle_router_request(
            axum::http::Request::builder()
                .header("host", "real-laravel.test")
                .uri("/style.css")
                .body(axum::body::Body::empty())
                .unwrap(),
            state.clone(),
        )
        .await;
        assert_eq!(r3.status(), axum::http::StatusCode::OK);
        let b3 = axum::body::to_bytes(r3.into_body(), 16 * 1024).await.unwrap();
        assert_eq!(String::from_utf8_lossy(&b3), "h1{color:red}");

        state.stop_domain_workers("real-laravel.test");
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_real_php_worker_serves_directory_index_without_redirect_loop() {
        use std::sync::Arc;

        if crate::state::find_php_binary(None).is_none() {
            return;
        }

        let temp_dir = std::env::temp_dir().join(format!(
            "dockpanel_real_php_wp_admin_{}",
            uuid::Uuid::new_v4()
        ));
        let config_dir = temp_dir.join("config");
        let sites_dir = temp_dir.join("sites");
        let state = Arc::new(crate::state::AppState::new_with_dirs(config_dir, sites_dir));
        let site = state.create_site("wp-admin-dir.test", Some("8.3")).unwrap();
        state.update_site_preset(&site.id, "wordpress");
        let site = state.get_site(&site.id).unwrap();

        let base_dir = Path::new(&site.document_root);
        let wp_admin_dir = base_dir.join("wp-admin");
        std::fs::create_dir_all(&wp_admin_dir).unwrap();
        std::fs::write(base_dir.join("index.php"), "<?php echo 'ROOT_INDEX'; ?>").unwrap();
        std::fs::write(
            wp_admin_dir.join("index.php"),
            "<?php echo 'WP_ADMIN_INDEX|SCRIPT=' . ($_SERVER['SCRIPT_NAME'] ?? ''); ?>",
        )
        .unwrap();

        state.spawn_site_worker(&site);

        let worker_port = state.get_site_worker_port("wp-admin-dir.test").expect("worker port");
        for _ in 0..30 {
            if tokio::net::TcpStream::connect(("127.0.0.1", worker_port)).await.is_ok() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }

        for req_uri in ["/wp-admin/", "/wp-admin"] {
            let r = handle_router_request(
                axum::http::Request::builder()
                    .header("host", "wp-admin-dir.test")
                    .uri(req_uri)
                    .body(axum::body::Body::empty())
                    .unwrap(),
                state.clone(),
            )
            .await;
            assert_eq!(r.status(), axum::http::StatusCode::OK);
            let b = axum::body::to_bytes(r.into_body(), 16 * 1024).await.unwrap();
            assert_eq!(
                String::from_utf8_lossy(&b),
                "WP_ADMIN_INDEX|SCRIPT=/wp-admin/index.php"
            );
        }

        state.stop_domain_workers("wp-admin-dir.test");
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_active_site_worker_not_running_returns_502() {
        use std::sync::Arc;
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_router_502_{}", uuid::Uuid::new_v4()));
        let config_dir = temp_dir.join("config");
        let sites_dir = temp_dir.join("sites");
        let state = Arc::new(crate::state::AppState::new_with_dirs(config_dir, sites_dir));
        let site = state.create_site("no-worker.test", Some("8.3")).unwrap();

        // Create index.php
        let php_file = Path::new(&site.document_root).join("index.php");
        std::fs::write(&php_file, "<?php echo 'No worker'; ?>").unwrap();

        // Do NOT set worker port

        let req = axum::http::Request::builder()
            .header("host", "no-worker.test")
            .uri("/")
            .body(axum::body::Body::empty())
            .unwrap();

        let resp = handle_router_request(req, state).await;
        assert_eq!(resp.status(), axum::http::StatusCode::BAD_GATEWAY);
        let b = axum::body::to_bytes(resp.into_body(), 1024 * 64).await.unwrap();
        assert!(String::from_utf8_lossy(&b).contains("PHP Worker Not Running"));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_start_site_router_e2e() {
        use std::sync::Arc;
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_router_e2e_{}", uuid::Uuid::new_v4()));
        let config_dir = temp_dir.join("config");
        let sites_dir = temp_dir.join("sites");
        let state = Arc::new(crate::state::AppState::new_with_dirs(config_dir, sites_dir));
        let _site = state.create_site("e2e-site.test", Some("8.3")).unwrap();

        // Find available port
        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);

        let handle = start_site_router(state.clone(), port);
        // Wait briefly for server to bind
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;

        let client = reqwest::Client::new();
        let resp = client
            .get(format!("http://127.0.0.1:{}/", port))
            .header("host", "e2e-site.test")
            .send()
            .await
            .expect("Failed to send request to site router");

        assert_eq!(resp.status(), 200);
        let body = resp.text().await.unwrap();
        assert!(body.contains("e2e-site.test"));
        assert!(body.contains("DockPanel Desktop"));

        handle.abort();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_root_with_index_php_preserves_root_path_without_redirect_loop() {
        use axum::{http::Uri, routing::any, Router};
        use std::sync::Arc;

        let temp_dir = std::env::temp_dir().join(format!(
            "dockpanel_wp_root_path_{}",
            uuid::Uuid::new_v4()
        ));
        let config_dir = temp_dir.join("config");
        let sites_dir = temp_dir.join("sites");
        let state = Arc::new(crate::state::AppState::new_with_dirs(config_dir, sites_dir));
        let site = state.create_site("wp-root.test", Some("8.3")).unwrap();

        // WordPress sites always have index.php at document root; proxying "/" as
        // "/index.php" triggers WordPress redirect_canonical() ERR_TOO_MANY_REDIRECTS.
        let index_php = Path::new(&site.document_root).join("index.php");
        std::fs::write(&index_php, "<?php echo 'wp'; ?>").unwrap();

        let mock_app = Router::new().fallback(any(|uri: Uri| async move {
            format!("WORKER_URI={}", uri)
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let worker_port = listener.local_addr().unwrap().port();
        let mock_server = tokio::spawn(async move {
            axum::serve(listener, mock_app).await.unwrap();
        });

        state.set_site_worker_port("wp-root.test", worker_port);

        for req_uri in ["/", "/?page_id=42", "/wp-admin/"] {
            let req = axum::http::Request::builder()
                .header("host", "wp-root.test")
                .uri(req_uri)
                .body(axum::body::Body::empty())
                .unwrap();

            let resp = handle_router_request(req, state.clone()).await;
            assert_eq!(resp.status(), axum::http::StatusCode::OK);
            let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
            let body = String::from_utf8_lossy(&bytes);
            assert_eq!(
                body,
                format!("WORKER_URI={}", req_uri),
                "Router must preserve original URI {} instead of rewriting to /index.php",
                req_uri
            );
        }

        mock_server.abort();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_laravel_public_docroot_and_pretty_url_routing() {
        use axum::{http::Uri, routing::any, Router};
        use std::sync::Arc;

        let temp_dir = std::env::temp_dir().join(format!(
            "dockpanel_laravel_e2e_{}",
            uuid::Uuid::new_v4()
        ));
        let config_dir = temp_dir.join("config");
        let sites_dir = temp_dir.join("sites");
        let state = Arc::new(crate::state::AppState::new_with_dirs(config_dir, sites_dir));
        let site = state.create_site("laravel-e2e.test", Some("8.3")).unwrap();
        state.update_site_preset(&site.id, "laravel");
        let site = state.get_site(&site.id).unwrap();

        // Simulate Laravel layout: .env at project root, index.php + assets inside public/
        let base_dir = Path::new(&site.document_root);
        let public_dir = base_dir.join("public");
        std::fs::create_dir_all(&public_dir).unwrap();
        std::fs::write(base_dir.join(".env"), "APP_NAME=LaravelTest\n").unwrap();
        std::fs::write(public_dir.join("index.php"), "<?php echo 'Laravel OK'; ?>").unwrap();
        std::fs::write(public_dir.join("app.css"), "body { color: #111; }").unwrap();

        assert_eq!(state.effective_php_doc_root(&site), public_dir);
        assert!(state.ensure_php_router_script().is_some());

        // Static asset inside public/ is served directly
        let asset_req = axum::http::Request::builder()
            .header("host", "laravel-e2e.test")
            .uri("/app.css")
            .body(axum::body::Body::empty())
            .unwrap();
        let asset_resp = handle_router_request(asset_req, state.clone()).await;
        assert_eq!(asset_resp.status(), axum::http::StatusCode::OK);
        let asset_bytes = axum::body::to_bytes(asset_resp.into_body(), 16 * 1024).await.unwrap();
        assert_eq!(String::from_utf8_lossy(&asset_bytes), "body { color: #111; }");

        // .env at project root is never exposed via public/ docroot
        let env_req = axum::http::Request::builder()
            .header("host", "laravel-e2e.test")
            .uri("/.env")
            .body(axum::body::Body::empty())
            .unwrap();
        let env_resp = handle_router_request(env_req, state.clone()).await;
        assert_ne!(env_resp.status(), axum::http::StatusCode::OK);

        // Mock PHP worker handles both "/" and pretty route "/dashboard/users"
        let mock_app = Router::new().fallback(any(|uri: Uri| async move {
            format!("LARAVEL_WORKER={}", uri)
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let worker_port = listener.local_addr().unwrap().port();
        let mock_server = tokio::spawn(async move {
            let _ = axum::serve(listener, mock_app).await;
        });
        state.set_site_worker_port("laravel-e2e.test", worker_port);

        for req_uri in ["/", "/dashboard/users?tab=active"] {
            let req = axum::http::Request::builder()
                .header("host", "laravel-e2e.test")
                .uri(req_uri)
                .body(axum::body::Body::empty())
                .unwrap();
            let resp = handle_router_request(req, state.clone()).await;
            assert_eq!(resp.status(), axum::http::StatusCode::OK);
            let bytes = axum::body::to_bytes(resp.into_body(), 16 * 1024).await.unwrap();
            assert_eq!(String::from_utf8_lossy(&bytes), format!("LARAVEL_WORKER={}", req_uri));
        }

        mock_server.abort();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_pass_protect_enforces_http_basic_auth() {
        use base64::Engine;
        use std::sync::Arc;

        let temp_dir = std::env::temp_dir().join(format!(
            "dockpanel_basic_auth_{}",
            uuid::Uuid::new_v4()
        ));
        let config_dir = temp_dir.join("config");
        let sites_dir = temp_dir.join("sites");
        let state = Arc::new(crate::state::AppState::new_with_dirs(config_dir, sites_dir));
        let site = state.create_site("protected.test", Some("8.3")).unwrap();
        std::fs::write(Path::new(&site.document_root).join("hello.html"), "Secret OK").unwrap();

        state
            .set_site_pass_protect("protected.test", true, Some("tester"), Some("s3cr3t"))
            .unwrap();

        // Missing credentials -> 401
        let unauth_req = axum::http::Request::builder()
            .header("host", "protected.test")
            .uri("/hello.html")
            .body(axum::body::Body::empty())
            .unwrap();
        let unauth_resp = handle_router_request(unauth_req, state.clone()).await;
        assert_eq!(unauth_resp.status(), axum::http::StatusCode::UNAUTHORIZED);
        assert!(unauth_resp.headers().contains_key(axum::http::header::WWW_AUTHENTICATE));

        // Wrong credentials -> 401
        let wrong_hdr = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode("tester:wrong")
        );
        let wrong_req = axum::http::Request::builder()
            .header("host", "protected.test")
            .header(axum::http::header::AUTHORIZATION, wrong_hdr)
            .uri("/hello.html")
            .body(axum::body::Body::empty())
            .unwrap();
        let wrong_resp = handle_router_request(wrong_req, state.clone()).await;
        assert_eq!(wrong_resp.status(), axum::http::StatusCode::UNAUTHORIZED);

        // Valid credentials -> 200
        let ok_hdr = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode("tester:s3cr3t")
        );
        let ok_req = axum::http::Request::builder()
            .header("host", "protected.test")
            .header(axum::http::header::AUTHORIZATION, ok_hdr)
            .uri("/hello.html")
            .body(axum::body::Body::empty())
            .unwrap();
        let ok_resp = handle_router_request(ok_req, state.clone()).await;
        assert_eq!(ok_resp.status(), axum::http::StatusCode::OK);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_node_site_proxies_all_paths_including_existing_files() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_node_router_{}", uuid::Uuid::new_v4()));
        let config_dir = temp_dir.join("config");
        let sites_dir = temp_dir.join("sites");
        let state = Arc::new(AppState::new_with_dirs(config_dir, sites_dir.clone()));

        let site = state
            .create_site_with_options("node-proxy.test", Some("node"), None, None, Some("node server.js"), None)
            .unwrap();

        // Spawn a tiny mock HTTP server acting as the Node.js worker
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let worker_port = listener.local_addr().unwrap().port();
        let mock_app = axum::Router::new().fallback(|| async { "hello-from-node-worker" });
        tokio::spawn(async move {
            let _ = axum::serve(listener, mock_app).await;
        });
        state.set_site_worker_port(&site.domain, worker_port);

        // Even requesting /server.js (an existing file on disk) must proxy to the Node worker
        let req = axum::http::Request::builder()
            .header("host", "node-proxy.test")
            .uri("/server.js")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = handle_router_request(req, state.clone()).await;
        assert_eq!(resp.status(), axum::http::StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        assert_eq!(std::str::from_utf8(&body).unwrap(), "hello-from-node-worker");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_site_aliases_and_redirects_routing() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_alias_redir_{}", uuid::Uuid::new_v4()));
        let state = Arc::new(AppState::new_with_dirs(temp_dir.join("config"), temp_dir.join("sites")));
        let site = state.create_site("main.test", Some("8.3")).unwrap();
        std::fs::write(Path::new(&site.document_root).join("index.html"), "Primary Content").unwrap();

        let aliases = state.add_site_alias(&site.id, "www.main.test").unwrap();
        assert_eq!(aliases, vec!["www.main.test".to_string()]);

        state.add_site_redirect(&site.id, "/old", "https://main.test/new", "301").unwrap();
        state.add_site_redirect(&site.id, "/docs/*", "https://docs.main.test/*", "302").unwrap();

        // Request via alias domain serves site content
        let alias_req = axum::http::Request::builder()
            .header("host", "www.main.test")
            .uri("/index.html")
            .body(axum::body::Body::empty())
            .unwrap();
        let alias_resp = handle_router_request(alias_req, state.clone()).await;
        assert_eq!(alias_resp.status(), StatusCode::OK);
        let alias_body = axum::body::to_bytes(alias_resp.into_body(), usize::MAX).await.unwrap();
        assert_eq!(std::str::from_utf8(&alias_body).unwrap(), "Primary Content");

        // Exact 301 redirect
        let redir1 = axum::http::Request::builder()
            .header("host", "main.test")
            .uri("/old")
            .body(axum::body::Body::empty())
            .unwrap();
        let r1 = handle_router_request(redir1, state.clone()).await;
        assert_eq!(r1.status(), StatusCode::MOVED_PERMANENTLY);
        assert_eq!(r1.headers().get("location").unwrap(), "https://main.test/new");

        // Wildcard 302 redirect preserves suffix
        let redir2 = axum::http::Request::builder()
            .header("host", "www.main.test")
            .uri("/docs/getting-started")
            .body(axum::body::Body::empty())
            .unwrap();
        let r2 = handle_router_request(redir2, state.clone()).await;
        assert_eq!(r2.status(), StatusCode::FOUND);
        assert_eq!(
            r2.headers().get("location").unwrap(),
            "https://docs.main.test/getting-started"
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_websocket_upgrade_tunnel_e2e() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let temp_dir = std::env::temp_dir().join(format!("dockpanel_ws_e2e_{}", uuid::Uuid::new_v4()));
        let state = Arc::new(AppState::new_with_dirs(temp_dir.join("config"), temp_dir.join("sites")));
        let site = state
            .create_site_with_options("ws-app.test", Some("node"), None, None, Some("node server.js"), None)
            .unwrap();

        // Mock WebSocket echo TCP server
        let ws_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let worker_port = ws_listener.local_addr().unwrap().port();
        let ws_task = tokio::spawn(async move {
            if let Ok((mut sock, _)) = ws_listener.accept().await {
                let mut buf = [0u8; 2048];
                let n = sock.read(&mut buf).await.unwrap();
                let req_txt = String::from_utf8_lossy(&buf[..n]);
                assert!(req_txt.contains("Upgrade: websocket") || req_txt.contains("upgrade: websocket"));
                sock.write_all(
                    b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: test-accept\r\n\r\n",
                )
                .await
                .unwrap();
                let mut echo_buf = [0u8; 64];
                if let Ok(m) = sock.read(&mut echo_buf).await {
                    let _ = sock.write_all(&echo_buf[..m]).await;
                }
            }
        });
        state.set_site_worker_port(&site.domain, worker_port);

        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let router_port = probe.local_addr().unwrap().port();
        drop(probe);
        let router_handle = start_site_router(state.clone(), router_port);
        tokio::time::sleep(std::time::Duration::from_millis(80)).await;

        let mut client = tokio::net::TcpStream::connect(("127.0.0.1", router_port))
            .await
            .unwrap();
        client
            .write_all(
                b"GET /ws HTTP/1.1\r\nHost: ws-app.test\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
            )
            .await
            .unwrap();

        let mut resp_buf = [0u8; 2048];
        let n = client.read(&mut resp_buf).await.unwrap();
        let resp_txt = String::from_utf8_lossy(&resp_buf[..n]);
        assert!(resp_txt.contains("101 Switching Protocols"), "Unexpected WS response: {}", resp_txt);
        assert!(resp_txt.contains("test-accept"));

        client.write_all(b"ping-tunnel").await.unwrap();
        let mut echoed = [0u8; 32];
        let en = tokio::time::timeout(std::time::Duration::from_secs(2), client.read(&mut echoed))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&echoed[..en], b"ping-tunnel");

        router_handle.abort();
        ws_task.abort();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_streaming_response_e2e() {
        use tokio_stream::StreamExt;

        let temp_dir = std::env::temp_dir().join(format!("dockpanel_stream_e2e_{}", uuid::Uuid::new_v4()));
        let state = Arc::new(AppState::new_with_dirs(temp_dir.join("config"), temp_dir.join("sites")));
        let site = state
            .create_site_with_options("stream-app.test", Some("node"), None, None, Some("node server.js"), None)
            .unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let worker_port = listener.local_addr().unwrap().port();
        let mock_app = axum::Router::new().fallback(|| async {
            let s = tokio_stream::iter(vec![
                Ok::<_, std::convert::Infallible>(axum::body::Bytes::from("data: chunk1\n\n")),
                Ok::<_, std::convert::Infallible>(axum::body::Bytes::from("data: chunk2\n\n")),
            ]);
            axum::response::Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "text/event-stream")
                .body(axum::body::Body::from_stream(s))
                .unwrap()
        });
        let worker_task = tokio::spawn(async move {
            let _ = axum::serve(listener, mock_app).await;
        });
        state.set_site_worker_port(&site.domain, worker_port);

        let req = axum::http::Request::builder()
            .header("host", "stream-app.test")
            .uri("/events")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = handle_router_request(req, state.clone()).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let mut data_stream = resp.into_body().into_data_stream();
        let mut combined = String::new();
        while let Some(Ok(chunk)) = data_stream.next().await {
            combined.push_str(&String::from_utf8_lossy(&chunk));
        }
        assert!(combined.contains("data: chunk1"));
        assert!(combined.contains("data: chunk2"));

        worker_task.abort();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_on_demand_worker_wake_and_idle_sleep() {
        use std::sync::Arc;
        if crate::state::find_php_binary(None).is_none() {
            return;
        }
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_ondemand_{}", uuid::Uuid::new_v4()));
        let state = Arc::new(AppState::new_with_dirs(temp_dir.join("config"), temp_dir.join("sites")));
        let mut updates = std::collections::HashMap::new();
        updates.insert("site_startup_mode".to_string(), "on_demand".to_string());
        state.update_settings(updates);

        let site = state.create_site("lazy-wake.test", Some("8.3")).unwrap();
        std::fs::write(Path::new(&site.document_root).join("index.php"), "<?php echo 'WOKEN_OK'; ?>").unwrap();

        // Startup reconcile in on_demand mode must NOT spawn workers upfront
        state.reconcile_startup_sites();
        assert!(state.get_site_worker_port(&site.domain).is_none());
        assert_eq!(state.count_running_worker_sites(), (0, 0));

        // First HTTP request transparently wakes the worker
        let req = axum::http::Request::builder()
            .header("host", "lazy-wake.test")
            .uri("/")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = handle_router_request(req, state.clone()).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let b = axum::body::to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
        assert!(String::from_utf8_lossy(&b).contains("WOKEN_OK"));
        assert!(state.get_site_worker_port(&site.domain).is_some());

        // Idle sweep with zero threshold sleeps the running worker while keeping site active
        let slept = state.sleep_idle_sites(std::time::Duration::ZERO);
        assert!(slept.contains(&site.domain));
        assert!(state.get_site_worker_port(&site.domain).is_none());
        assert_eq!(state.get_site(&site.id).unwrap().status, "active");

        let _ = state.stop_site(&site.id);
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_router_blocks_dotfiles_and_sensitive_files() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_dotfiles_{}", uuid::Uuid::new_v4()));
        let state = Arc::new(AppState::new_with_dirs(temp_dir.join("config"), temp_dir.join("sites")));
        let site = state.create_site("secret-guard.test", Some("8.3")).unwrap();
        let root = Path::new(&site.document_root);
        std::fs::write(root.join(".env"), "APP_KEY=supersecret").unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join(".git").join("config"), "[core]\n").unwrap();
        std::fs::write(root.join("dump.sql"), "SELECT 1;").unwrap();
        std::fs::write(root.join("backup.bak"), "old").unwrap();
        std::fs::create_dir_all(root.join(".well-known")).unwrap();
        std::fs::write(root.join(".well-known").join("health.txt"), "ok").unwrap();

        for blocked_uri in ["/.env", "/.git/config", "/dump.sql", "/backup.bak"] {
            let req = axum::http::Request::builder()
                .header("host", "secret-guard.test")
                .uri(blocked_uri)
                .body(axum::body::Body::empty())
                .unwrap();
            let resp = handle_router_request(req, state.clone()).await;
            assert_eq!(
                resp.status(),
                StatusCode::FORBIDDEN,
                "Expected 403 Forbidden for sensitive path {}",
                blocked_uri
            );
        }

        // /.well-known/ must remain accessible
        let wk_req = axum::http::Request::builder()
            .header("host", "secret-guard.test")
            .uri("/.well-known/health.txt")
            .body(axum::body::Body::empty())
            .unwrap();
        let wk_resp = handle_router_request(wk_req, state.clone()).await;
        assert_eq!(wk_resp.status(), StatusCode::OK);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_salted_site_password_and_node_command_validation() {
        assert!(crate::state::validate_node_app_command("npm start").is_ok());
        assert!(crate::state::validate_node_app_command("node server.js").is_ok());
        assert!(crate::state::validate_node_app_command("npm start && calc.exe").is_err());
        assert!(crate::state::validate_node_app_command("powershell -c whoami").is_err());
        assert!(crate::state::validate_custom_site_root(r"\\evil\share\site").is_err());
        assert!(crate::state::validate_custom_site_root(r"C:\Windows\System32\site").is_err());
        assert!(crate::state::validate_custom_site_root(r"C:\Users\dev\..\Windows").is_err());
    }

    #[tokio::test]
    async fn test_static_file_streaming_etag_304_and_byte_range() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_stream_static_{}", uuid::Uuid::new_v4()));
        let state = Arc::new(AppState::new_with_dirs(temp_dir.join("cfg"), temp_dir.join("sites")));
        let site = state.create_site("static-range.test", Some("8.3")).unwrap();
        let site_dir = state.site_dir(&site);
        std::fs::write(site_dir.join("sample.txt"), b"0123456789abcdef").unwrap();

        // 1. Full GET returns 200 with ETag & Accept-Ranges
        let req = axum::http::Request::builder()
            .header("host", "static-range.test")
            .uri("/sample.txt")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = handle_router_request(req, state.clone()).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.headers().get("accept-ranges").unwrap(), "bytes");
        let etag = resp.headers().get("etag").unwrap().to_str().unwrap().to_string();
        let body = axum::body::to_bytes(resp.into_body(), 1024).await.unwrap();
        assert_eq!(&body[..], b"0123456789abcdef");

        // 2. If-None-Match returns 304 Not Modified with empty body
        let req_304 = axum::http::Request::builder()
            .header("host", "static-range.test")
            .header("if-none-match", &etag)
            .uri("/sample.txt")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp_304 = handle_router_request(req_304, state.clone()).await;
        assert_eq!(resp_304.status(), StatusCode::NOT_MODIFIED);

        // 3. Range: bytes=4-9 returns 206 Partial Content with exact slice
        let req_range = axum::http::Request::builder()
            .header("host", "static-range.test")
            .header("range", "bytes=4-9")
            .uri("/sample.txt")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp_range = handle_router_request(req_range, state.clone()).await;
        assert_eq!(resp_range.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(resp_range.headers().get("content-range").unwrap(), "bytes 4-9/16");
        let slice = axum::body::to_bytes(resp_range.into_body(), 1024).await.unwrap();
        assert_eq!(&slice[..], b"456789");

        // 4. Out-of-bounds Range returns 416 Range Not Satisfiable
        let req_416 = axum::http::Request::builder()
            .header("host", "static-range.test")
            .header("range", "bytes=100-200")
            .uri("/sample.txt")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp_416 = handle_router_request(req_416, state.clone()).await;
        assert_eq!(resp_416.status(), StatusCode::RANGE_NOT_SATISFIABLE);

        // 5. Native Win32 TCP table lookup finds our own ephemeral listener PID & process name
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let bound_port = listener.local_addr().unwrap().port();
        let (pid_opt, name_opt) = find_process_for_port(bound_port);
        assert_eq!(pid_opt, Some(std::process::id()));
        assert!(name_opt.is_some());
        drop(listener);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}

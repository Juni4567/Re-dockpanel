#![allow(unused_imports)]
use crate::{
    backups, cleanup, databases, downloads, files, frameworks, git_repo, hosts_manager,
    live_sync, logging, mail_catcher, mariadb, router, ssl, state, tray, updater, wordpress,
};
use crate::routes::*;
use crate::state::AppState;
use axum::{
    extract::{Path, Query, State},
    http::{header, StatusCode},
    response::{
        sse::{Event as SseEvent, KeepAlive, Sse},
        IntoResponse, Response,
    },
    routing::{delete, get, post, put},
    Json, Router,
};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(serde::Deserialize)]
pub struct PortConflictQuery {
    pub port: Option<u16>,
}

pub(crate) async fn port_conflict_handler(
    State(state): State<Arc<AppState>>,
    axum::extract::Query(query): axum::extract::Query<PortConflictQuery>,
) -> Json<serde_json::Value> {
    let cfg = state.get_router_config();
    let port = query.port.unwrap_or(cfg.preferred_port);
    let mut status = router::check_port_status(port);

    let my_pid = std::process::id();
    if status.pid == Some(my_pid) {
        status.in_use = false;
        status.process_name = None;
        status.pid = None;
    }

    let display_name = if !status.in_use {
        None
    } else {
        status.process_name.as_ref().map(|name| {
            let lower = name.to_lowercase();
            if lower.contains("httpd") || lower.contains("apache") {
                "Apache HTTP Server (WampServer)".to_string()
            } else if lower.contains("nginx") {
                "Nginx Web Server".to_string()
            } else if lower == "system" || status.pid == Some(4) {
                "Windows HTTP.sys (IIS / System)".to_string()
            } else {
                name.clone()
            }
        })
    };

    Json(serde_json::json!({
        "preferred_port": cfg.preferred_port,
        "active_port": cfg.active_port,
        "in_use": status.in_use,
        "process_name": status.process_name,
        "display_name": display_name,
        "pid": status.pid,
        "can_auto_stop": false,
        "alternatives": [8080, 8443, 3000]
    }))
}

#[derive(serde::Deserialize)]
pub struct PortResolvePayload {
    pub action: String,
    pub port: Option<u16>,
    pub pid: Option<u32>,
}

pub(crate) async fn port_resolve_handler(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<PortResolvePayload>,
) -> Response {
    match payload.action.as_str() {
        "use_port" => {
            let target_port = payload.port.unwrap_or(8080);
            let active = state.get_router_config().active_port;

            if target_port == active {
                return Json(serde_json::json!({
                    "success": true,
                    "active_port": target_port
                }))
                .into_response();
            }

            if !router::is_port_bindable(target_port) {
                return Json(serde_json::json!({
                    "success": false,
                    "message": "Port is already in use"
                }))
                .into_response();
            }

            if state.restart_site_router(target_port).await {
                state.set_router_port(target_port);
                state.record_event(
                    "port_resolve",
                    "system",
                    "router",
                    "Router Port Updated",
                    &format!("Switched site router to port {}", target_port),
                    "info",
                );
                Json(serde_json::json!({
                    "success": true,
                    "active_port": target_port,
                    "message": format!("Switched router port to {}", target_port)
                }))
                .into_response()
            } else {
                let _ = state.restart_site_router(active).await;
                Json(serde_json::json!({
                    "success": false,
                    "active_port": active,
                    "message": format!("Failed to bind site router on port {}", target_port)
                }))
                .into_response()
            }
        }
        "stop_process" => {
            let pid = match payload.pid {
                Some(p) => p,
                None => {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(serde_json::json!({
                            "success": false,
                            "error": "PID is required to stop process"
                        })),
                    )
                        .into_response();
                }
            };

            let my_pid = std::process::id();
            if pid == my_pid || pid == 0 || pid == 4 {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({
                        "success": false,
                        "message": "Cannot terminate current process or system process"
                    })),
                )
                    .into_response();
            }

            let port = payload.port.unwrap_or(80);
            let current_status = router::check_port_status(port);
            if current_status.pid != Some(pid) {
                return (
                    StatusCode::CONFLICT,
                    Json(serde_json::json!({
                        "success": false,
                        "message": format!("PID {} does not own port {}", pid, port)
                    })),
                )
                    .into_response();
            }

            #[cfg(windows)]
            let success = {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x08000000;
                let res = std::process::Command::new("taskkill")
                    .args(["/F", "/PID", &pid.to_string(), "/T"])
                    .creation_flags(CREATE_NO_WINDOW)
                    .output();
                match res {
                    Ok(out) => out.status.success(),
                    Err(_) => false,
                }
            };
            #[cfg(not(windows))]
            let success = false;

            if success {
                tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;
                let status = router::check_port_status(port);
                if !status.in_use {
                    if state.restart_site_router(port).await {
                        state.set_router_port(port);
                        Json(serde_json::json!({
                            "success": true,
                            "active_port": port,
                            "message": format!("Successfully stopped conflicting process and bound port {}", port)
                        }))
                        .into_response()
                    } else {
                        Json(serde_json::json!({
                            "success": false,
                            "message": format!("Process was terminated but failed to bind port {}", port)
                        }))
                        .into_response()
                    }
                } else {
                    Json(serde_json::json!({
                        "success": false,
                        "message": format!("Process was terminated but port {} is still in use", port)
                    }))
                    .into_response()
                }
            } else {
                Json(serde_json::json!({
                    "success": false,
                    "message": "Failed to stop process. It may require Administrator privileges or is running as a Windows Service. Consider selecting Port 8080."
                }))
                .into_response()
            }
        }
        other => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "success": false,
                "error": format!("Unknown action '{}'", other)
            })),
        )
            .into_response(),
    }
}

pub(crate) fn validate_site_domain_param(domain: &str) -> Result<String, String> {
    let trimmed = domain.trim();
    if trimmed.is_empty()
        || trimmed.contains("..")
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains(':')
    {
        return Err("Invalid site domain".to_string());
    }
    Ok(trimmed.to_string())
}

pub(crate) fn format_uptime(secs: u64) -> String {
    let days = secs / 86400;
    let hours = (secs % 86400) / 3600;
    let mins = (secs % 3600) / 60;
    let rem = secs % 60;
    if days > 0 {
        format!("{}d {}h {}m", days, hours, mins)
    } else if hours > 0 {
        format!("{}h {}m {}s", hours, mins, rem)
    } else if mins > 0 {
        format!("{}m {}s", mins, rem)
    } else {
        format!("{}s", rem)
    }
}

pub(crate) fn validate_sqlite_ident(name: &str) -> Result<&str, String> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err("Invalid identifier".to_string());
    }
    Ok(trimmed)
}

pub(crate) fn json_val_to_string(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::Null => String::new(),
        other => other.to_string(),
    }
}

pub(crate) fn format_notification_json(n: &state::LocalNotification) -> serde_json::Value {
    serde_json::json!({
        "id": n.id,
        "title": n.title,
        "message": n.message,
        "severity": n.severity,
        "category": "desktop",
        "link": serde_json::Value::Null,
        "read": n.read,
        "read_at": if n.read {
            serde_json::Value::String(n.created_at.clone())
        } else {
            serde_json::Value::Null
        },
        "created_at": n.created_at,
    })
}

pub(crate) fn read_desktop_log_lines(
    state: &AppState,
    log_type: &str,
    limit: usize,
    filter: Option<&str>,
    site_domain: Option<&str>,
) -> Vec<String> {
    let candidates: Vec<PathBuf> = if let Some(dom) = site_domain {
        let wp_debug_log = state
            .get_site(dom)
            .map(|s| state.site_dir(&s).join("wp-content").join("debug.log"))
            .filter(|p| p.is_file());
        match log_type {
            "php" | "php_errors" | "error" | "nginx_error" | "php_fpm" => {
                let mut v = vec![
                    state.php_error_log_path(dom),
                    state.php_worker_log_path(dom),
                ];
                if let Some(dbg) = wp_debug_log {
                    v.push(dbg);
                }
                v
            }
            "access" | "nginx_access" => {
                vec![
                    state.access_log_path(dom),
                    logging::activity_log_path(&state.config_dir),
                ]
            }
            _ => {
                let mut v = vec![
                    state.access_log_path(dom),
                    state.php_error_log_path(dom),
                    state.php_worker_log_path(dom),
                ];
                if let Some(dbg) = wp_debug_log {
                    v.push(dbg);
                }
                v.push(logging::activity_log_path(&state.config_dir));
                v
            }
        }
    } else {
        match log_type {
            "error" | "nginx_error" | "php_fpm" | "php_errors" | "php" => {
                vec![
                    logging::desktop_log_path(&state.config_dir),
                    logging::webview_log_path(&state.config_dir),
                    logging::panic_log_path(&state.config_dir),
                ]
            }
            "access" | "nginx_access" | "syslog" | "auth" | "service" => {
                vec![
                    logging::activity_log_path(&state.config_dir),
                    logging::desktop_log_path(&state.config_dir),
                ]
            }
            _ => vec![
                logging::activity_log_path(&state.config_dir),
                logging::desktop_log_path(&state.config_dir),
                logging::webview_log_path(&state.config_dir),
            ],
        }
    };

    let filter_lower = filter.map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty());
    let domain_lower = site_domain.map(|d| d.to_lowercase());

    let mut collected = Vec::new();
    for path in candidates {
        // Only fall back to desktop_activity.log for access logs if no per-site HTTP access lines exist yet
        if site_domain.is_some()
            && path.ends_with("desktop_activity.log")
            && (log_type == "access" || log_type == "nginx_access")
            && !collected.is_empty()
        {
            continue;
        }

        if let Ok(content) = std::fs::read_to_string(&path) {
            for line in content.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let lower = trimmed.to_lowercase();
                if let Some(ref d) = domain_lower {
                    if !lower.contains(d) && path.ends_with("desktop_activity.log") {
                        continue;
                    }
                }
                if let Some(ref f) = filter_lower {
                    if !lower.contains(f) {
                        continue;
                    }
                }
                collected.push(trimmed.to_string());
            }
        }
    }

    if collected.len() > limit {
        collected.split_off(collected.len() - limit)
    } else {
        collected
    }
}

pub(crate) async fn desktop_open_folder_handler(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let raw_domain = payload
        .get("domain")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let domain = match validate_site_domain_param(raw_domain) {
        Ok(d) => d,
        Err(e) => {
            return json_err(StatusCode::BAD_REQUEST, e);
        }
    };

    let site_dir = state
        .get_site(&domain)
        .map(|s| state.site_dir(&s))
        .unwrap_or_else(|| state.get_default_sites_dir().join(&domain));
    if !site_dir.exists() {
        let _ = std::fs::create_dir_all(&site_dir);
    }

    #[cfg(all(windows, not(test)))]
    {
        if let Err(e) = std::process::Command::new("explorer.exe")
            .arg(&site_dir)
            .spawn()
        {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("Failed to launch Explorer: {}", e));
        }
    }

    Json(serde_json::json!({
        "ok": true,
        "path": site_dir.to_string_lossy().to_string()
    }))
    .into_response()
}

/// Locate `Code.exe` (or `code.cmd`) directly so we never spawn `cmd.exe /c code <path>`.
pub(crate) fn resolve_vscode_binary() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;

        let candidates: Vec<PathBuf> = [
            std::env::var_os("LOCALAPPDATA").map(|b| PathBuf::from(b).join(r"Programs\Microsoft VS Code\Code.exe")),
            std::env::var_os("ProgramFiles").map(|b| PathBuf::from(b).join(r"Microsoft VS Code\Code.exe")),
            std::env::var_os("ProgramFiles(x86)").map(|b| PathBuf::from(b).join(r"Microsoft VS Code\Code.exe")),
        ]
        .into_iter()
        .flatten()
        .collect();
        for c in candidates {
            if c.is_file() {
                return Some(c);
            }
        }
        if let Ok(out) = std::process::Command::new("where.exe")
            .arg("code")
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            if out.status.success() {
                for line in String::from_utf8_lossy(&out.stdout).lines() {
                    let p = PathBuf::from(line.trim());
                    if p.is_file() {
                        // Prefer sibling ..\Code.exe over bin\code.cmd to bypass cmd.exe completely.
                        if let Some(parent_exe) = p.parent().and_then(|d| d.parent()).map(|d| d.join("Code.exe")) {
                            if parent_exe.is_file() {
                                return Some(parent_exe);
                            }
                        }
                        if p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("exe")) {
                            return Some(p);
                        }
                    }
                }
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        Some(PathBuf::from("code"))
    }
}

pub(crate) async fn desktop_open_vscode_handler(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let raw_domain = payload
        .get("domain")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let domain = match validate_site_domain_param(raw_domain) {
        Ok(d) => d,
        Err(e) => {
            return json_err(StatusCode::BAD_REQUEST, e);
        }
    };

    let site_dir = state
        .get_site(&domain)
        .map(|s| state.site_dir(&s))
        .unwrap_or_else(|| state.get_default_sites_dir().join(&domain));
    if !site_dir.exists() {
        let _ = std::fs::create_dir_all(&site_dir);
    }

    #[cfg(all(windows, not(test)))]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        let Some(code_exe) = resolve_vscode_binary() else {
            return json_err(StatusCode::BAD_REQUEST, "VS Code executable ('Code.exe' / 'code') was not found. Install VS Code or enable 'Add to PATH'.");
        };
        if let Err(e) = std::process::Command::new(&code_exe)
            .arg(&site_dir)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
        {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("Failed to open VS Code: {}", e));
        }
    }

    state.record_event(
        "open_vscode",
        "site",
        &domain,
        "Opened in VS Code",
        &format!("Opened {} in VS Code", site_dir.display()),
        "info",
    );
    Json(serde_json::json!({
        "ok": true,
        "path": site_dir.to_string_lossy().to_string()
    }))
    .into_response()
}

pub(crate) async fn desktop_clear_cache_handler(
    State(state): State<Arc<AppState>>,
    payload: Option<Json<serde_json::Value>>,
) -> Json<serde_json::Value> {
    let categories: Vec<String> = payload
        .and_then(|Json(v)| {
            v.get("categories").and_then(|arr| arr.as_array()).map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
        })
        .unwrap_or_default();

    let st_clone = state.clone();
    let res = tokio::task::spawn_blocking(move || cleanup::clean_safe_files(&st_clone, &categories, false))
        .await
        .unwrap_or_else(|_| serde_json::json!({ "ok": true, "cleared_bytes": 0 }));

    let cleared_bytes = res["cleared_bytes"].as_u64().unwrap_or(0);
    state.record_event(
        "clear_cache",
        "system",
        "cache",
        "Safe Cache & Temp Files Cleared",
        &format!("Reclaimed {} KB from DockPanel caches & safe temp files", cleared_bytes / 1024),
        "info",
    );
    Json(res)
}

pub(crate) async fn desktop_storage_summary_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let st_clone = state.clone();
    let summary = tokio::task::spawn_blocking(move || cleanup::compute_storage_summary(&st_clone))
        .await
        .unwrap_or_else(|_| serde_json::json!({ "total_reclaimable_bytes": 0 }));
    Json(summary)
}

pub(crate) async fn desktop_uninstall_php_handler(
    State(state): State<Arc<AppState>>,
    Path(version): Path<String>,
) -> Response {
    let st_clone = state.clone();
    let ver_clone = version.clone();
    let res = tokio::task::spawn_blocking(move || frameworks::uninstall_php_version(&st_clone, &ver_clone))
        .await;
    match res {
        Ok(Ok(freed_bytes)) => {
            state.record_event(
                "uninstall_php",
                "runtime",
                &version,
                "Unused PHP Runtime Removed",
                &format!(
                    "Removed unused PHP {} runtime and reclaimed {} MB",
                    version,
                    freed_bytes / (1024 * 1024)
                ),
                "success",
            );
            Json(serde_json::json!({
                "ok": true,
                "version": version,
                "freed_bytes": freed_bytes,
            }))
            .into_response()
        }
        Ok(Err((code, msg))) => {
            let status = StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST);
            json_err(status, msg)
        }
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn desktop_migrate_db_storage_handler(State(state): State<Arc<AppState>>) -> Response {
    let st_clone = state.clone();
    let res = tokio::task::spawn_blocking(move || {
        let was_running = st_clone.get_mariadb_port().is_some();
        if was_running {
            st_clone.stop_mariadb();
        }
        let mig = st_clone.migrate_legacy_db_storage();
        if was_running {
            let _ = st_clone.start_mariadb();
        }
        mig
    })
    .await;

    match res {
        Ok(Ok(moved)) => {
            if !moved.is_empty() {
                state.record_event(
                    "migrate_db_storage",
                    "database",
                    "mariadb",
                    "Database Storage Migrated",
                    &format!(
                        "Moved database storage into {}",
                        state.get_db_root_dir().display()
                    ),
                    "success",
                );
            }
            Json(serde_json::json!({
                "ok": true,
                "migrated": moved,
                "db_storage_dir": state.get_db_root_dir().to_string_lossy().to_string(),
            }))
            .into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn desktop_pick_folder_handler(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<Option<serde_json::Value>>,
) -> Response {
    let initial_dir = payload
        .as_ref()
        .and_then(|p| p.get("initial_dir"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or_else(|| state.get_default_sites_dir().to_string_lossy().to_string());

    let dialog_title = payload
        .as_ref()
        .and_then(|p| p.get("description"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or_else(|| "Select website folder (empty or existing website)".to_string());

    let pick_res = pick_windows_folder_blocking(initial_dir, dialog_title).await;

    match pick_res {
        Ok(Some(path)) => {
            let folder_path = std::path::PathBuf::from(&path);
            let st_clone = state.clone();
            let fp_clone = folder_path.clone();
            let (inspection, detected_db_files, other_directory_db_files) =
                tokio::task::spawn_blocking(move || {
                    st_clone.approve_db_scan_dir(&fp_clone);
                    let insp = wordpress::inspect_site_folder(&fp_clone);
                    let name_hint = fp_clone
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let db_files = scan_folder_db_files(&fp_clone, Some(&name_hint), Some(&insp));
                    let root_dir = st_clone.get_default_sites_dir();
                    st_clone.approve_db_scan_dir(&root_dir);
                    let other_files = scan_other_directory_db_files(
                        &root_dir,
                        Some(&fp_clone),
                        Some(&name_hint),
                        Some(&insp),
                    );
                    (insp, db_files, other_files)
                })
                .await
                .unwrap_or_else(|_| {
                    (
                        wordpress::inspect_site_folder(std::path::Path::new(&path)),
                        Vec::new(),
                        Vec::new(),
                    )
                });
            Json(serde_json::json!({
                "cancelled": false,
                "path": path,
                "inspection": inspection,
                "detected_db_files": detected_db_files,
                "other_directory_db_files": other_directory_db_files,
            }))
            .into_response()
        }
        Ok(None) => Json(serde_json::json!({ "cancelled": true })).into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

pub(crate) async fn pick_windows_folder_blocking(
    initial_dir: String,
    description: String,
) -> Result<Option<String>, String> {
    tokio::task::spawn_blocking(move || {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            const PS_PICK_FOLDER: &str = r#"
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
$owner = New-Object System.Windows.Forms.Form
$owner.TopMost = $true
$owner.ShowInTaskbar = $false
$owner.FormBorderStyle = 'None'
$owner.StartPosition = 'Manual'
$owner.Location = New-Object System.Drawing.Point(-32000, -32000)
$owner.Size = New-Object System.Drawing.Size(1, 1)
$owner.Show()
$dlg = New-Object System.Windows.Forms.FolderBrowserDialog
$dlg.Description = $env:DP_DIALOG_DESC
$dlg.UseDescriptionForTitle = $true
$dlg.ShowNewFolderButton = $true
$init = $env:DP_INIT_DIR
if ($init -and (Test-Path -LiteralPath $init)) {
    $dlg.SelectedPath = $init
}
$res = $dlg.ShowDialog($owner)
$owner.Close()
$owner.Dispose()
if ($res -eq [System.Windows.Forms.DialogResult]::OK) {
    [Console]::OutputEncoding = [System.Text.Encoding]::UTF8
    Write-Output $dlg.SelectedPath
}
"#;
            let out = std::process::Command::new("powershell.exe")
                .args(["-NoProfile", "-STA", "-ExecutionPolicy", "Bypass", "-Command", PS_PICK_FOLDER])
                .env("DP_INIT_DIR", &initial_dir)
                .env("DP_DIALOG_DESC", &description)
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .map_err(|e| format!("Failed opening Windows folder dialog: {}", e))?;
            if !out.status.success() {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                return Err(if err.is_empty() {
                    "Folder picker failed".to_string()
                } else {
                    err
                });
            }
            let selected = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if selected.is_empty() {
                Ok(None)
            } else {
                Ok(Some(selected))
            }
        }
        #[cfg(not(windows))]
        {
            let _ = (initial_dir, description);
            Ok(None)
        }
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|r| r)
}

#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct DetectedDbFile {
    name: String,
    relative_path: String,
    path: String,
    size_bytes: u64,
    source_scope: String,
    source_dir: String,
    detected_prefix: Option<String>,
    detected_site_url: Option<String>,
    detected_db_name: Option<String>,
    matches_site: Option<bool>,
    match_reason: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct DiscoveredFolderCandidate {
    name: String,
    path: String,
    suggested_domain: String,
    suggested_runtime: String,
    detected_db_files: Vec<DetectedDbFile>,
    inspection: wordpress::FolderInspection,
}

pub(crate) fn normalize_dir_key(path: &std::path::Path) -> String {
    let raw = std::fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .to_string();
    let no_unc = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    no_unc
        .trim_end_matches(['\\', '/'])
        .replace('/', "\\")
        .to_ascii_lowercase()
}

pub(crate) fn suggest_domain_for_folder(
    folder_name: &str,
    taken_domains: &std::collections::HashSet<String>,
) -> String {
    let lower = folder_name.trim().to_ascii_lowercase();
    let (base_stem, preferred_suffix) = if let Some(s) = lower.strip_suffix(".test") {
        (s, ".test")
    } else if let Some(s) = lower.strip_suffix(".local") {
        (s, ".local")
    } else {
        let mut stripped = lower.as_str();
        for ext in [".com", ".net", ".org", ".io", ".dev", ".co", ".app", ".shop", ".store"] {
            if let Some(s) = stripped.strip_suffix(ext) {
                if !s.is_empty() {
                    stripped = s;
                    break;
                }
            }
        }
        (stripped, ".test")
    };

    let mut clean: String = base_stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    while clean.contains("--") {
        clean = clean.replace("--", "-");
    }
    let clean = clean.trim_matches('-').to_string();
    let stem = if clean.is_empty() {
        "site".to_string()
    } else {
        clean.chars().take(48).collect()
    };

    let first = format!("{}{}", stem, preferred_suffix);
    if !taken_domains.contains(&first) {
        return first;
    }
    for n in 2..=99 {
        let next = format!("{}-{}{}", stem, n, preferred_suffix);
        if !taken_domains.contains(&next) {
            return next;
        }
    }
    format!("{}-{}{}", stem, uuid::Uuid::new_v4().simple(), preferred_suffix)
}

pub(crate) fn is_supported_db_dump_filename(lower_name: &str, rel_lower: &str) -> bool {
    if lower_name.ends_with(".sql")
        || lower_name.ends_with(".sql.gz")
        || lower_name.ends_with(".sqlite")
        || lower_name.ends_with(".db")
    {
        return true;
    }
    if lower_name.ends_with(".zip") {
        let in_db_subdir = ["db", "database", "sql", "backup", "backups", "dump", "dumps", "ai1wm-backups", "updraft"]
            .iter()
            .any(|seg| rel_lower.contains(&format!("{}/", seg)));
        return in_db_subdir
            || lower_name.contains("db")
            || lower_name.contains("sql")
            || lower_name.contains("dump")
            || lower_name.contains("backup")
            || lower_name.contains("database");
    }
    false
}

pub(crate) fn should_skip_scan_subdir(lower_name: &str) -> bool {
    lower_name.starts_with('.')
        || matches!(
            lower_name,
            "node_modules"
                | "__pycache__"
                | "vendor"
                | "wp-includes"
                | "wp-admin"
                | ".dockpanel-db"
                | "mariadb-data"
                | "databases"
                | ".git"
                | ".svn"
                | ".hg"
                | ".next"
                | "dist"
                | "build"
                | "target"
                | "$recycle.bin"
                | "system volume information"
        )
}

pub(crate) fn url_host_stem(url_or_domain: &str) -> String {
    let no_scheme = url_or_domain
        .trim()
        .to_ascii_lowercase()
        .replace("https://", "")
        .replace("http://", "");
    let host = no_scheme.split('/').next().unwrap_or("").trim_start_matches("www.");
    let stem = host.split('.').next().unwrap_or(host);
    stem.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

pub(crate) fn evaluate_db_file_match(
    folder_name_hint: Option<&str>,
    inspection: Option<&wordpress::FolderInspection>,
    filename: &str,
    relative_path: &str,
    peek: &wordpress::SqlDumpPeek,
    _is_in_site_folder: bool,
) -> (Option<bool>, Option<String>) {
    let mut matches: Option<bool> = None;
    let mut reason: Option<String> = None;

    if let Some(insp) = inspection {
        if let (Some(cfg_prefix), Some(dump_prefix)) =
            (insp.wp_table_prefix.as_deref(), peek.prefix.as_deref())
        {
            if cfg_prefix.eq_ignore_ascii_case(dump_prefix) {
                matches = Some(true);
                reason = Some(format!("Table prefix matches wp-config.php ({})", dump_prefix));
            } else {
                return (
                    Some(false),
                    Some(format!(
                        "Table prefix '{}' differs from wp-config.php ('{}')",
                        dump_prefix, cfg_prefix
                    )),
                );
            }
        }

        if matches.is_none() {
            if let (Some(cfg_db), Some(dump_db)) =
                (insp.wp_db_name.as_deref(), peek.db_name.as_deref())
            {
                if cfg_db.eq_ignore_ascii_case(dump_db) {
                    matches = Some(true);
                    reason = Some(format!("Database name matches wp-config.php ({})", dump_db));
                }
            }
        }

        if let (Some(cfg_url), Some(dump_url)) =
            (insp.wp_siteurl.as_deref(), peek.site_url.as_deref())
        {
            let cfg_stem = url_host_stem(cfg_url);
            let dump_stem = url_host_stem(dump_url);
            if !cfg_stem.is_empty() && !dump_stem.is_empty() {
                if cfg_stem == dump_stem {
                    if matches.is_none() {
                        matches = Some(true);
                        reason = Some(format!("Site URL matches config ({})", dump_url));
                    }
                } else if matches.is_none() {
                    return (
                        Some(false),
                        Some(format!(
                            "Dump URL ({}) appears to belong to a different site ({})",
                            dump_url, cfg_url
                        )),
                    );
                }
            }
        }
    }

    if matches.is_none() {
        if let Some(folder_name) = folder_name_hint {
            let folder_stem = url_host_stem(folder_name);
            if folder_stem.len() >= 3 {
                if let Some(dump_url) = peek.site_url.as_deref() {
                    let dump_stem = url_host_stem(dump_url);
                    if !dump_stem.is_empty() && (dump_stem.contains(&folder_stem) || folder_stem.contains(&dump_stem)) {
                        matches = Some(true);
                        reason = Some(format!("Dump URL ({}) matches folder '{}'", dump_url, folder_name));
                    }
                }
                if matches.is_none() {
                    let target_text = format!("{} {}", relative_path, filename)
                        .to_ascii_lowercase()
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric())
                        .collect::<String>();
                    if target_text.contains(&folder_stem) {
                        matches = Some(true);
                        reason = Some(format!("Filename/path matches '{}'", folder_name));
                    }
                }
            }
        }
    }

    (matches, reason)
}

pub(crate) fn scan_directory_db_files_recursive(
    scan_root: &std::path::Path,
    source_scope: &str,
    exclude_dir: Option<&std::path::Path>,
    folder_name_hint: Option<&str>,
    inspection: Option<&wordpress::FolderInspection>,
    max_depth: usize,
    max_results: usize,
) -> Vec<DetectedDbFile> {
    if !scan_root.is_dir() {
        return Vec::new();
    }

    let exclude_key = exclude_dir.map(normalize_dir_key);
    let source_dir_label = scan_root.to_string_lossy().to_string();
    let is_in_site_folder = source_scope == "folder";
    let mut found = Vec::new();
    let mut queue: std::collections::VecDeque<(PathBuf, String, usize)> =
        std::collections::VecDeque::new();
    queue.push_back((scan_root.to_path_buf(), String::new(), 0));
    let mut visited_dirs = 0usize;

    while let Some((cur_dir, rel_prefix, depth)) = queue.pop_front() {
        visited_dirs += 1;
        if visited_dirs > 600 || found.len() >= max_results {
            break;
        }
        if depth > 0 {
            if let Some(ref ex) = exclude_key {
                if normalize_dir_key(&cur_dir) == *ex {
                    continue;
                }
            }
        }

        let Ok(entries) = std::fs::read_dir(&cur_dir) else {
            continue;
        };

        let mut entry_list: Vec<std::fs::DirEntry> = entries.flatten().collect();
        entry_list.sort_by_key(|e| e.file_name().to_string_lossy().to_ascii_lowercase());

        for entry in entry_list {
            let p = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            let lower_name = name.to_ascii_lowercase();

            if p.is_dir() {
                if depth < max_depth && !should_skip_scan_subdir(&lower_name) {
                    if let Some(ref ex) = exclude_key {
                        if normalize_dir_key(&p) == *ex {
                            continue;
                        }
                    }
                    queue.push_back((p, format!("{}{}/", rel_prefix, name), depth + 1));
                }
                continue;
            }

            if !p.is_file() {
                continue;
            }
            let relative_path = format!("{}{}", rel_prefix, name);
            let rel_lower = relative_path.to_ascii_lowercase();
            if !is_supported_db_dump_filename(&lower_name, &rel_lower) {
                continue;
            }

            let size_bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
            let peek = wordpress::peek_db_file_metadata(&p);
            let (matches_site, match_reason) = evaluate_db_file_match(
                folder_name_hint,
                inspection,
                &name,
                &relative_path,
                &peek,
                is_in_site_folder,
            );

            found.push(DetectedDbFile {
                name,
                relative_path,
                path: p.to_string_lossy().to_string(),
                size_bytes,
                source_scope: source_scope.to_string(),
                source_dir: source_dir_label.clone(),
                detected_prefix: peek.prefix,
                detected_site_url: peek.site_url,
                detected_db_name: peek.db_name,
                matches_site,
                match_reason,
            });
            if found.len() >= max_results {
                break;
            }
        }
    }

    found.sort_by(|a, b| {
        let rank = |item: &DetectedDbFile| -> (u8, usize) {
            let match_rank = match item.matches_site {
                Some(true) => 0,
                None => 1,
                Some(false) => 2,
            };
            let depth_rank = item.relative_path.matches('/').count();
            (match_rank, depth_rank)
        };
        rank(a)
            .cmp(&rank(b))
            .then_with(|| a.relative_path.cmp(&b.relative_path))
    });
    found
}

pub(crate) fn scan_folder_db_files(
    dir: &std::path::Path,
    folder_name_hint: Option<&str>,
    inspection: Option<&wordpress::FolderInspection>,
) -> Vec<DetectedDbFile> {
    scan_directory_db_files_recursive(
        dir,
        "folder",
        None,
        folder_name_hint,
        inspection,
        6,
        40,
    )
}

pub(crate) fn scan_other_directory_db_files(
    root_dir: &std::path::Path,
    exclude_dir: Option<&std::path::Path>,
    folder_name_hint: Option<&str>,
    inspection: Option<&wordpress::FolderInspection>,
) -> Vec<DetectedDbFile> {
    scan_directory_db_files_recursive(
        root_dir,
        "sites_dir",
        exclude_dir,
        folder_name_hint,
        inspection,
        4,
        40,
    )
}

pub(crate) fn discover_unregistered_folders(state: &AppState) -> (PathBuf, Vec<DiscoveredFolderCandidate>, Vec<DetectedDbFile>) {
    let root_dir = state.get_default_sites_dir();
    state.approve_db_scan_dir(&root_dir);
    let sites = state.list_sites();
    let mut registered_dirs = std::collections::HashSet::new();
    let mut taken_domains = std::collections::HashSet::new();

    for site in &sites {
        registered_dirs.insert(normalize_dir_key(&state.site_dir(site)));
        taken_domains.insert(site.domain.trim().to_ascii_lowercase());
        for alias in &site.aliases {
            taken_domains.insert(alias.trim().to_ascii_lowercase());
        }
    }

    let mut out = Vec::new();
    if !root_dir.is_dir() {
        return (root_dir, out, Vec::new());
    }

    let Ok(entries) = std::fs::read_dir(&root_dir) else {
        return (root_dir, out, Vec::new());
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let lower_name = name.to_ascii_lowercase();
        if name.starts_with('.')
            || matches!(
                lower_name.as_str(),
                "node_modules" | "__pycache__" | "vendor" | "$recycle.bin" | "system volume information"
            )
        {
            continue;
        }

        if registered_dirs.contains(&normalize_dir_key(&path)) {
            continue;
        }

        let inspection = wordpress::inspect_site_folder(&path);
        let suggested_domain = suggest_domain_for_folder(&name, &taken_domains);
        taken_domains.insert(suggested_domain.clone());

        let suggested_runtime = match inspection.detected_type.as_str() {
            "wordpress" | "php" => "php",
            "node" => "node",
            _ => "static",
        }
        .to_string();

        let detected_db_files = scan_folder_db_files(&path, Some(&name), Some(&inspection));

        out.push(DiscoveredFolderCandidate {
            name,
            path: path.to_string_lossy().to_string(),
            suggested_domain,
            suggested_runtime,
            detected_db_files,
            inspection,
        });
    }

    out.sort_by(|a, b| {
        let rank = |c: &DiscoveredFolderCandidate| -> (u8, u8) {
            let empty_rank = if c.inspection.is_empty { 1 } else { 0 };
            let type_rank = match c.inspection.detected_type.as_str() {
                "wordpress" => 0,
                "php" => 1,
                "node" => 2,
                "static" => 3,
                _ => 4,
            };
            (empty_rank, type_rank)
        };
        rank(a)
            .cmp(&rank(b))
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });

    let root_db_files = scan_other_directory_db_files(&root_dir, None, None, None);

    (root_dir, out, root_db_files)
}

pub(crate) async fn desktop_discover_folders_handler(State(state): State<Arc<AppState>>) -> Response {
    let (sites_dir, folders, root_db_files) =
        tokio::task::spawn_blocking(move || discover_unregistered_folders(&state))
            .await
            .unwrap_or_else(|_| (PathBuf::new(), Vec::new(), Vec::new()));
    Json(serde_json::json!({
        "sites_dir": sites_dir.to_string_lossy().to_string(),
        "folders": folders,
        "root_db_files": root_db_files,
    }))
    .into_response()
}

pub(crate) fn is_within_owned_site_or_default_root(state: &AppState, dir: &std::path::Path) -> bool {
    let Ok(canon_dir) = std::fs::canonicalize(dir) else {
        return false;
    };
    if let Ok(canon_default) = std::fs::canonicalize(state.get_default_sites_dir()) {
        if canon_dir.starts_with(&canon_default) {
            return true;
        }
    }
    state.list_sites().into_iter().any(|s| {
        std::fs::canonicalize(state.site_dir(&s))
            .map(|site_canon| canon_dir.starts_with(&site_canon))
            .unwrap_or(false)
    })
}

pub(crate) async fn desktop_inspect_folder_handler(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let raw = payload
        .get("path")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if raw.is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "path is required");
    }
    let st_clone = state.clone();
    let result = tokio::task::spawn_blocking(move || {
        let target = std::path::PathBuf::from(&raw);
        // Only auto-approve directories already inside the user's default sites root or a registered site;
        // arbitrary unpicked filesystem paths must go through the OS folder picker (`pick: true`).
        if is_within_owned_site_or_default_root(&st_clone, &target) {
            st_clone.approve_db_scan_dir(&target);
        }
        let inspection = wordpress::inspect_site_folder(&target);
        let name_hint = target
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let detected_db_files = scan_folder_db_files(&target, Some(&name_hint), Some(&inspection));
        let root_dir = st_clone.get_default_sites_dir();
        st_clone.approve_db_scan_dir(&root_dir);
        let other_directory_db_files = scan_other_directory_db_files(
            &root_dir,
            Some(&target),
            Some(&name_hint),
            Some(&inspection),
        );
        let mut val = serde_json::to_value(&inspection).unwrap_or_default();
        if let Some(obj) = val.as_object_mut() {
            obj.insert(
                "detected_db_files".to_string(),
                serde_json::to_value(&detected_db_files).unwrap_or_default(),
            );
            obj.insert(
                "other_directory_db_files".to_string(),
                serde_json::to_value(&other_directory_db_files).unwrap_or_default(),
            );
        }
        val
    })
    .await
    .unwrap_or_else(|_| serde_json::json!({ "error": "Inspection failed" }));
    Json(result).into_response()
}

pub(crate) async fn desktop_scan_db_files_handler(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<Option<serde_json::Value>>,
) -> Response {
    let payload_val = payload.unwrap_or_else(|| serde_json::json!({}));
    let pick = payload_val
        .get("pick")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let requested_dir = payload_val
        .get("dir")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);
    let site_id = payload_val
        .get("site_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);
    let requested_site_dir = payload_val
        .get("site_dir")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);

    let site_dir_path = site_id
        .as_deref()
        .and_then(|id| state.get_site(id))
        .map(|s| state.site_dir(&s))
        .or_else(|| requested_site_dir.map(PathBuf::from));

    let root_sites_dir = state.get_default_sites_dir();
    let initial_dir = requested_dir
        .clone()
        .or_else(|| {
            site_dir_path
                .as_ref()
                .map(|p| p.to_string_lossy().to_string())
        })
        .unwrap_or_else(|| root_sites_dir.to_string_lossy().to_string());

    let scan_dir_str = if pick {
        match pick_windows_folder_blocking(
            initial_dir,
            "Select directory to scan (including subdirectories) for .sql / database dumps"
                .to_string(),
        )
        .await
        {
            Ok(Some(chosen)) => chosen,
            Ok(None) => return Json(serde_json::json!({ "cancelled": true })).into_response(),
            Err(e) => {
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, e);
            }
        }
    } else {
        initial_dir
    };

    let target_dir = PathBuf::from(&scan_dir_str);
    if !target_dir.is_dir() {
        return json_err(StatusCode::BAD_REQUEST, format!("Directory '{}' does not exist", scan_dir_str));
    }

    let st_clone = state.clone();
    let res = tokio::task::spawn_blocking(move || {
        // Approve DB scan directory ONLY when chosen interactively via the OS picker
        // or when it already lives inside the default sites root / a registered site root.
        if pick || is_within_owned_site_or_default_root(&st_clone, &target_dir) {
            st_clone.approve_db_scan_dir(&target_dir);
        }
        let root_dir = st_clone.get_default_sites_dir();
        st_clone.approve_db_scan_dir(&root_dir);

        let (inspection, folder_name_hint) = if let Some(ref sd) = site_dir_path {
            let insp = wordpress::inspect_site_folder(sd);
            let name = sd
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            (Some(insp), Some(name))
        } else {
            let insp = wordpress::inspect_site_folder(&target_dir);
            let name = target_dir
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            (
                if insp.is_wordpress || !insp.is_empty {
                    Some(insp)
                } else {
                    None
                },
                Some(name),
            )
        };

        let is_same_as_site = site_dir_path
            .as_ref()
            .is_some_and(|sd| normalize_dir_key(sd) == normalize_dir_key(&target_dir));
        let scope = if is_same_as_site { "folder" } else { "directory" };
        let files = scan_directory_db_files_recursive(
            &target_dir,
            scope,
            None,
            folder_name_hint.as_deref(),
            inspection.as_ref(),
            6,
            60,
        );
        let sites_dir_files = scan_other_directory_db_files(
            &root_dir,
            Some(&target_dir),
            folder_name_hint.as_deref(),
            inspection.as_ref(),
        );

        serde_json::json!({
            "cancelled": false,
            "dir": target_dir.to_string_lossy().to_string(),
            "sites_dir": root_dir.to_string_lossy().to_string(),
            "files": files,
            "sites_dir_files": sites_dir_files,
        })
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "error": e.to_string() }));

    Json(res).into_response()
}

pub(crate) fn read_uploaded_or_local_db_bytes(
    state: &AppState,
    site: &state::LocalSite,
    payload: &serde_json::Value,
) -> Result<(String, Vec<u8>), (StatusCode, String)> {
    use base64::{engine::general_purpose::STANDARD as B64, Engine};

    let local_path = payload
        .get("local_path")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut filename = payload
        .get("filename")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();

    if let Some(lp) = local_path {
        let p = PathBuf::from(lp);
        if !p.is_file() {
            return Err((StatusCode::BAD_REQUEST, "Selected local database file not found".to_string()));
        }
        let canonical = std::fs::canonicalize(&p).map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
        if !state.is_approved_db_path(site, &canonical) {
            return Err((
                StatusCode::FORBIDDEN,
                "Local database path must reside inside the site, default websites directory, or a scanned directory".to_string(),
            ));
        }
        if filename.is_empty() {
            filename = p
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "database.sql".to_string());
        }
        let bytes = std::fs::read(&canonical)
            .map_err(|e| (StatusCode::BAD_REQUEST, format!("Failed reading local database file: {}", e)))?;
        return Ok((filename, bytes));
    }

    if filename.is_empty() {
        filename = "database.sql".to_string();
    }
    let b64_raw = payload
        .get("content_base64")
        .or_else(|| payload.get("content"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();

    if b64_raw.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "Database file content is required".to_string(),
        ));
    }

    let cleaned_b64: String = b64_raw.chars().filter(|c| !c.is_whitespace()).collect();
    let raw_bytes = B64.decode(&cleaned_b64).map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            format!("Invalid base64 database payload: {}", e),
        )
    })?;
    Ok((filename, raw_bytes))
}

pub(crate) fn upsert_site_env_kv(site_dir: &std::path::Path, pairs: &[(&str, &str)]) {
    let env_path = site_dir.join(".env");
    if !env_path.is_file() {
        return;
    }
    let Ok(raw) = std::fs::read_to_string(&env_path) else {
        return;
    };
    let mut lines: Vec<String> = raw.lines().map(|l| l.to_string()).collect();
    for (k, v) in pairs {
        let mut updated = false;
        for line in &mut lines {
            let trimmed = line.trim_start();
            if !trimmed.starts_with('#') && trimmed.starts_with(&format!("{}=", k)) {
                *line = format!("{}={}", k, v);
                updated = true;
                break;
            }
        }
        if !updated {
            lines.push(format!("{}={}", k, v));
        }
    }
    let _ = std::fs::write(env_path, lines.join("\n") + "\n");
}

pub(crate) async fn desktop_sleep_workers_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let st_clone = state.clone();
    let slept = tokio::task::spawn_blocking(move || st_clone.sleep_all_workers())
        .await
        .unwrap_or(0);
    if slept > 0 {
        state.record_event(
            "sleep_workers",
            "system",
            "workers",
            "Idle Site Workers Slept",
            &format!("Stopped workers for {} site(s) (will auto-wake on visit)", slept),
            "info",
        );
    }
    Json(serde_json::json!({ "ok": true, "slept_sites": slept }))
}

pub(crate) async fn desktop_list_blueprints_handler(
    State(state): State<Arc<AppState>>,
) -> Json<serde_json::Value> {
    let sites_dir = state.get_default_sites_dir();
    let list = tokio::task::spawn_blocking(move || crate::blueprints::list_blueprints(&sites_dir))
        .await
        .unwrap_or_default();
    Json(serde_json::json!({ "blueprints": list }))
}

pub(crate) async fn desktop_create_blueprint_handler(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let site_id = payload
        .get("site_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let name = payload
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let description = payload
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if site_id.is_empty() || name.is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "site_id and name are required");
    }
    let st = state.clone();
    match tokio::task::spawn_blocking(move || {
        crate::blueprints::create_blueprint_from_site(&st, &site_id, &name, &description)
    })
    .await
    {
        Ok(Ok(meta)) => {
            state.record_event(
                "create_blueprint",
                "blueprint",
                &meta.name,
                "Site Blueprint Saved",
                &format!("Saved blueprint '{}' from {}", meta.name, meta.source_domain),
                "success",
            );
            (StatusCode::CREATED, Json(meta)).into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn desktop_provision_blueprint_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let domain = payload
        .get("domain")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let php_override = payload
        .get("php_version")
        .and_then(|v| v.as_str())
        .map(String::from);
    if domain.is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "domain is required");
    }
    let st = state.clone();
    let bp_id = id.clone();
    match tokio::task::spawn_blocking(move || {
        crate::blueprints::provision_site_from_blueprint(&st, &bp_id, &domain, php_override.as_deref())
    })
    .await
    {
        Ok(Ok(site)) => {
            state.record_event(
                "provision_blueprint",
                "site",
                &site.domain,
                "Site Provisioned from Blueprint",
                &format!("Created {} from blueprint '{}'", site.domain, id),
                "success",
            );
            (StatusCode::CREATED, Json(site)).into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn desktop_delete_blueprint_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let sites_dir = state.get_default_sites_dir();
    let bp_id = id.clone();
    match tokio::task::spawn_blocking(move || crate::blueprints::delete_blueprint(&sites_dir, &bp_id)).await {
        Ok(Ok(())) => Json(serde_json::json!({ "ok": true, "id": id })).into_response(),
        Ok(Err(e)) => json_err(StatusCode::NOT_FOUND, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn desktop_open_url_handler(Json(payload): Json<serde_json::Value>) -> Response {
    let url = payload
        .get("url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return json_err(StatusCode::BAD_REQUEST, "Only http:// and https:// URLs are allowed");
    }
    if crate::open_external_url(url) {
        Json(serde_json::json!({ "ok": true })).into_response()
    } else {
        json_err(StatusCode::INTERNAL_SERVER_ERROR, "Failed opening external URL")
    }
}

fn read_log_slice_from_offset(path: &std::path::Path, start_offset: u64, max_bytes: usize) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else {
        return String::new();
    };
    let Ok(len) = f.metadata().map(|m| m.len()) else {
        return String::new();
    };
    if len <= start_offset {
        return String::new();
    }
    let to_read = ((len - start_offset) as usize).min(max_bytes);
    if f.seek(SeekFrom::Start(start_offset)).is_err() {
        return String::new();
    }
    let mut buf = vec![0u8; to_read];
    let n = f.read(&mut buf).unwrap_or(0);
    String::from_utf8_lossy(&buf[..n]).trim().to_string()
}

/// Closed-loop AI-agent diagnostic endpoint: snapshots PHP error/worker log offsets,
/// executes an HTTP request against the local site router, and returns exact status,
/// latency, headers, body excerpt, and any PHP errors generated during that request window.
pub(crate) async fn desktop_agent_diagnose_request_handler(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let selector = payload
        .get("site")
        .or_else(|| payload.get("domain"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if selector.is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "Missing 'site' or 'domain'");
    }
    let Some(site) = state.get_site(selector) else {
        return json_err(StatusCode::NOT_FOUND, format!("Site '{}' not found", selector));
    };
    let raw_path = payload.get("path").and_then(|v| v.as_str()).unwrap_or("/").trim();
    let req_path = if raw_path.starts_with('/') {
        raw_path.to_string()
    } else {
        format!("/{raw_path}")
    };
    let method_str = payload
        .get("method")
        .and_then(|v| v.as_str())
        .unwrap_or("GET")
        .trim()
        .to_ascii_uppercase();
    let method = match reqwest::Method::from_bytes(method_str.as_bytes()) {
        Ok(m) => m,
        Err(_) => return json_err(StatusCode::BAD_REQUEST, "Invalid HTTP method"),
    };

    let php_err_path = state.php_error_log_path(&site.domain);
    let php_worker_path = state.php_worker_log_path(&site.domain);
    let err_offset = std::fs::metadata(&php_err_path).map(|m| m.len()).unwrap_or(0);
    let worker_offset = std::fs::metadata(&php_worker_path).map(|m| m.len()).unwrap_or(0);

    let router_port = state.get_router_config().active_port;
    let target_url = format!("http://127.0.0.1:{router_port}{req_path}");

    let client = match reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(30))
        .build()
    {
        Ok(c) => c,
        Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, e),
    };

    let mut req = client.request(method.clone(), &target_url).header("Host", &site.domain);
    if let Some(hdrs) = payload.get("headers").and_then(|v| v.as_object()) {
        for (k, v) in hdrs {
            if !k.eq_ignore_ascii_case("host") {
                if let Some(sv) = v.as_str() {
                    req = req.header(k.as_str(), sv);
                }
            }
        }
    }
    if let Some(body) = payload.get("body").and_then(|v| v.as_str()) {
        req = req.body(body.to_string());
    }

    let started = std::time::Instant::now();
    let resp_res = req.send().await;
    let elapsed_ms = started.elapsed().as_millis() as u64;

    // Brief flush window for PHP worker stderr/error_log
    tokio::time::sleep(std::time::Duration::from_millis(60)).await;
    let php_errors = read_log_slice_from_offset(&php_err_path, err_offset, 16 * 1024);
    let worker_log = read_log_slice_from_offset(&php_worker_path, worker_offset, 16 * 1024);

    match resp_res {
        Ok(resp) => {
            let status = resp.status().as_u16();
            let mut resp_headers = serde_json::Map::new();
            for (k, v) in resp.headers() {
                if let Ok(sv) = v.to_str() {
                    resp_headers.insert(k.to_string(), serde_json::json!(sv));
                }
            }
            let body_bytes = resp.bytes().await.unwrap_or_default();
            let body_excerpt = String::from_utf8_lossy(&body_bytes[..body_bytes.len().min(4096)]).to_string();
            let has_php_errors = !php_errors.is_empty()
                || body_excerpt.contains("Fatal error:")
                || body_excerpt.contains("Parse error:")
                || status >= 500;
            Json(serde_json::json!({
                "ok": status < 500 && !has_php_errors,
                "domain": site.domain,
                "method": method_str,
                "path": req_path,
                "status": status,
                "elapsed_ms": elapsed_ms,
                "headers": resp_headers,
                "body_bytes": body_bytes.len(),
                "body_excerpt": body_excerpt,
                "php_errors_during_request": php_errors,
                "worker_log_during_request": worker_log,
                "has_php_errors": has_php_errors,
            }))
            .into_response()
        }
        Err(e) => Json(serde_json::json!({
            "ok": false,
            "domain": site.domain,
            "method": method_str,
            "path": req_path,
            "status": 0,
            "elapsed_ms": elapsed_ms,
            "error": e.to_string(),
            "php_errors_during_request": php_errors,
            "worker_log_during_request": worker_log,
            "has_php_errors": true,
        }))
        .into_response(),
    }
}

/// Creates a fast pre-edit checkpoint archive for AI agents before modifying code/DB.
pub(crate) async fn desktop_agent_safe_checkpoint_handler(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let selector = payload
        .get("site")
        .or_else(|| payload.get("domain"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let Some(site) = state.get_site(selector) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    let sites_dir = state.get_default_sites_dir();
    let domain = site.domain.clone();
    let site_id = site.id.clone();
    let mdb_port = state.get_mariadb_port();
    let keep = state
        .get_settings()
        .get("backup_retention_count")
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(crate::backups::DEFAULT_BACKUP_RETENTION_COUNT);

    match tokio::task::spawn_blocking(move || {
        crate::backups::create_archive_for_sites_dir(&sites_dir, &site_dir, &domain, mdb_port, keep)
    })
    .await
    {
        Ok(Ok((entry, _))) => Json(serde_json::json!({
            "ok": true,
            "checkpoint_id": entry.filename,
            "site_id": site_id,
            "domain": site.domain,
            "size_bytes": entry.size_bytes,
            "created_at": entry.created_at,
            "databases_included": entry.databases_included,
        }))
        .into_response(),
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

/// Rolls back a site to a prior checkpoint archive and optionally verifies HTTP health.
pub(crate) async fn desktop_agent_safe_rollback_handler(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let selector = payload
        .get("site")
        .or_else(|| payload.get("domain"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let checkpoint_id = payload
        .get("checkpoint_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if checkpoint_id.is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "Missing 'checkpoint_id'");
    }
    let Some(site) = state.get_site(selector) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let archive_path = match crate::backups::resolve_backup_file_for(
        &state.get_default_sites_dir(),
        &site.domain,
        &checkpoint_id,
    ) {
        Ok(p) => p,
        Err(e) => return json_err(StatusCode::NOT_FOUND, e),
    };
    let site_dir = state.site_dir(&site);
    let mdb_port = state.get_mariadb_port().or_else(|| state.start_mariadb().ok());
    let restore_res = tokio::task::spawn_blocking(move || {
        crate::backups::restore_archive_with_db(&site_dir, &archive_path, mdb_port)
    })
    .await;

    match restore_res {
        Ok(Ok(())) => {
            let verify_path = payload.get("verify_path").and_then(|v| v.as_str()).unwrap_or("/");
            let router_port = state.get_router_config().active_port;
            let health_status = reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(10))
                .build()
                .ok()
                .map(|c| {
                    let u = format!("http://127.0.0.1:{router_port}{verify_path}");
                    let dom = site.domain.clone();
                    async move { c.get(&u).header("Host", dom).send().await.ok().map(|r| r.status().as_u16()) }
                });
            let status_code = match health_status {
                Some(fut) => fut.await,
                None => None,
            };
            Json(serde_json::json!({
                "ok": true,
                "domain": site.domain,
                "restored_checkpoint": checkpoint_id,
                "verify_path": verify_path,
                "health_status": status_code,
            }))
            .into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

#[derive(serde::Deserialize, Default)]
pub(crate) struct ModuleActionQuery {
    pub(crate) force: Option<String>,
}

impl ModuleActionQuery {
    fn resolve_force(&self, default: bool, payload: Option<&serde_json::Value>) -> bool {
        if let Some(raw) = self.force.as_deref().map(str::trim) {
            if raw == "1" || raw.eq_ignore_ascii_case("true") {
                return true;
            }
            if raw == "0" || raw.eq_ignore_ascii_case("false") {
                return false;
            }
        }
        if let Some(b) = payload.and_then(|p| p.get("force")).and_then(|v| v.as_bool()) {
            return b;
        }
        default
    }
}

pub(crate) async fn desktop_modules_list_handler(
    State(state): State<Arc<AppState>>,
    Query(q): Query<RefreshQuery>,
) -> Json<serde_json::Value> {
    let snap = crate::component_updates::check_all_component_updates(&state, q.is_refresh()).await;
    Json(serde_json::to_value(snap).unwrap_or_else(|_| serde_json::json!({ "components": [] })))
}

async fn spawn_module_install_or_update(
    state: Arc<AppState>,
    module_id: String,
    force: bool,
) -> Response {
    if !crate::component_updates::is_supported_module_id(&module_id) {
        return json_err(StatusCode::NOT_FOUND, format!("Unsupported module id: {module_id}"));
    }
    if !crate::component_updates::missing_module_dependencies(&module_id).is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "Install PHP first");
    }

    let install_id = uuid::Uuid::new_v4().to_string();
    let (guard, cancel_flag) = match state.try_acquire_module_install(&module_id, &install_id) {
        Ok(acquired) => acquired,
        Err(msg) => return json_err(StatusCode::CONFLICT, msg),
    };

    let display = crate::component_updates::module_display_name(&module_id);
    state.push_install_progress(
        &install_id,
        "prepare",
        &format!("Preparing {}...", display),
        "in_progress",
        Some(2),
        None,
        false,
    );

    let bg_state = state.clone();
    let bg_id = install_id.clone();
    let bg_mod = module_id.clone();
    let bg_disp = display.clone();

    tokio::spawn(async move {
        let _guard = guard;
        let mut prepare_done = false;
        let mut last_in_progress: Option<(String, String)> = None;
        let res = crate::component_updates::install_or_update_module_with_progress(
            &bg_state,
            &bg_mod,
            force,
            Some(&cancel_flag),
            |step, lbl, st, pct| {
                if !prepare_done && step != "prepare" {
                    prepare_done = true;
                    bg_state.push_install_progress(
                        &bg_id,
                        "prepare",
                        &format!("Prepared {}", bg_disp),
                        "done",
                        Some(5),
                        None,
                        false,
                    );
                } else if step == "prepare" && st == "done" {
                    prepare_done = true;
                }
                if st == "in_progress" {
                    last_in_progress = Some((step.to_string(), lbl.to_string()));
                } else if last_in_progress.as_ref().is_some_and(|(s, _)| s == step) {
                    last_in_progress = None;
                }
                bg_state.push_install_progress(&bg_id, step, lbl, st, pct, None, false);
            },
        )
        .await;

        if !prepare_done {
            bg_state.push_install_progress(
                &bg_id,
                "prepare",
                &format!("Prepared {}", bg_disp),
                "done",
                Some(5),
                None,
                false,
            );
        }

        match res {
            Ok(msg) => {
                let _ = bg_state.sync_agent_exposure();
                bg_state.record_event(
                    "module_install",
                    "system",
                    &bg_mod,
                    &format!("{} Ready", bg_disp),
                    &msg,
                    "success",
                );
                bg_state.push_install_progress(
                    &bg_id,
                    "complete",
                    &msg,
                    "done",
                    Some(100),
                    None,
                    true,
                );
            }
            Err(err) => {
                let cancelled = cancel_flag.load(std::sync::atomic::Ordering::SeqCst);
                if let Some((active_step, active_lbl)) = last_in_progress {
                    bg_state.push_install_progress(
                        &bg_id,
                        &active_step,
                        &active_lbl,
                        "error",
                        None,
                        Some(&err),
                        false,
                    );
                }
                if cancelled {
                    bg_state.push_install_progress(
                        &bg_id,
                        "cancel",
                        "Operation cancelled",
                        "error",
                        None,
                        None,
                        false,
                    );
                }
                let label = if cancelled {
                    format!("{} cancelled", bg_disp)
                } else {
                    format!("{} failed", bg_disp)
                };
                bg_state.record_event(
                    "module_install_error",
                    "system",
                    &bg_mod,
                    &label,
                    &err,
                    if cancelled { "info" } else { "critical" },
                );
                bg_state.push_install_progress(
                    &bg_id,
                    "complete",
                    &label,
                    "error",
                    None,
                    Some(&err),
                    true,
                );
            }
        }
    });

    (
        StatusCode::ACCEPTED,
        Json(serde_json::json!({
            "ok": true,
            "install_id": install_id,
            "module_id": module_id,
        })),
    )
        .into_response()
}

pub(crate) async fn desktop_module_install_handler(
    State(state): State<Arc<AppState>>,
    Path(module_id): Path<String>,
    Query(q): Query<ModuleActionQuery>,
    payload: Option<Json<serde_json::Value>>,
) -> Response {
    let body_ref = payload.as_ref().map(|Json(v)| v);
    let force = q.resolve_force(false, body_ref);
    spawn_module_install_or_update(state, module_id, force).await
}

pub(crate) async fn desktop_module_update_handler(
    State(state): State<Arc<AppState>>,
    Path(module_id): Path<String>,
    Query(q): Query<ModuleActionQuery>,
    payload: Option<Json<serde_json::Value>>,
) -> Response {
    let body_ref = payload.as_ref().map(|Json(v)| v);
    let force = q.resolve_force(true, body_ref);
    spawn_module_install_or_update(state, module_id, force).await
}

pub(crate) async fn desktop_module_install_cancel_handler(
    State(state): State<Arc<AppState>>,
    Path(install_id): Path<String>,
) -> Response {
    match state.cancel_module_install(&install_id) {
        Some(true) => {
            state.push_install_progress(
                &install_id,
                "cancel",
                "Cancelling operation and cleaning up partial files...",
                "in_progress",
                None,
                None,
                false,
            );
            Json(serde_json::json!({ "ok": true, "cancelled": true })).into_response()
        }
        Some(false) => json_err(StatusCode::CONFLICT, "Install job has already completed"),
        None => json_err(StatusCode::NOT_FOUND, "Install job not found"),
    }
}

#[derive(serde::Deserialize, Default)]
pub(crate) struct ModuleUninstallQuery {
    pub(crate) purge_data: Option<String>,
}

pub(crate) async fn desktop_module_uninstall_handler(
    State(state): State<Arc<AppState>>,
    Path(module_id): Path<String>,
    Query(q): Query<ModuleUninstallQuery>,
) -> Response {
    if !crate::component_updates::is_supported_module_id(&module_id) {
        return json_err(StatusCode::NOT_FOUND, format!("Unsupported module id: {module_id}"));
    }
    let purge_data = q
        .purge_data
        .as_deref()
        .map(str::trim)
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    let op_id = format!("uninstall-{}", uuid::Uuid::new_v4());
    let (guard, _cancel) = match state.try_acquire_module_install(&module_id, &op_id) {
        Ok(acquired) => acquired,
        Err(msg) => return json_err(StatusCode::CONFLICT, msg),
    };
    let res = crate::component_updates::uninstall_module_with_options(&state, &module_id, purge_data)
        .await;
    drop(guard);

    match res {
        Ok((freed_bytes, msg)) => {
            state.record_event(
                "module_uninstall",
                "system",
                &module_id,
                "Module Removed",
                &msg,
                "success",
            );
            Json(serde_json::json!({
                "ok": true,
                "id": module_id,
                "freed_bytes": freed_bytes,
                "message": msg,
            }))
            .into_response()
        }
        Err((code, msg)) => {
            let status = StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST);
            json_err(status, msg)
        }
    }
}

async fn desktop_module_service_action(
    state: Arc<AppState>,
    module_id: String,
    action: &str,
) -> Response {
    if !crate::component_updates::is_supported_module_id(&module_id) {
        return json_err(StatusCode::NOT_FOUND, format!("Unsupported module id: {module_id}"));
    }
    let op_id = format!("svc-{action}-{}", uuid::Uuid::new_v4());
    let (guard, _cancel) = match state.try_acquire_module_install(&module_id, &op_id) {
        Ok(acquired) => acquired,
        Err(msg) => return json_err(StatusCode::CONFLICT, msg),
    };
    let res = crate::component_updates::control_module_service(&state, &module_id, action).await;
    drop(guard);
    match res {
        Ok(val) => {
            state.record_event(
                &format!("module_{action}"),
                "service",
                &module_id,
                &format!("{} {}", crate::component_updates::module_display_name(&module_id), action),
                &format!("Module {} {}", module_id, action),
                "info",
            );
            Json(val).into_response()
        }
        Err((code, msg)) => {
            let status = StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST);
            json_err(status, msg)
        }
    }
}

pub(crate) async fn desktop_module_start_handler(
    State(state): State<Arc<AppState>>,
    Path(module_id): Path<String>,
) -> Response {
    desktop_module_service_action(state, module_id, "start").await
}

pub(crate) async fn desktop_module_stop_handler(
    State(state): State<Arc<AppState>>,
    Path(module_id): Path<String>,
) -> Response {
    desktop_module_service_action(state, module_id, "stop").await
}

pub(crate) async fn desktop_module_restart_handler(
    State(state): State<Arc<AppState>>,
    Path(module_id): Path<String>,
) -> Response {
    desktop_module_service_action(state, module_id, "restart").await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_module_service_actions_respect_module_install_lock() {
        let temp_dir =
            std::env::temp_dir().join(format!("dockpanel_mod_svc_lock_{}", uuid::Uuid::new_v4()));
        let state = Arc::new(AppState::new_with_dirs(
            temp_dir.join("config"),
            temp_dir.join("sites"),
        ));

        // Unsupported module ID returns 404 before locking.
        let bad = desktop_module_start_handler(
            State(state.clone()),
            Path("nonexistent-mod".to_string()),
        )
        .await;
        assert_eq!(bad.status(), StatusCode::NOT_FOUND);

        // Active install/update lock blocks start, stop, and restart with 409 Conflict.
        let (guard, _cancel) = state
            .try_acquire_module_install("postgres", "install-op-1")
            .expect("lock should acquire");
        for action in ["start", "stop", "restart"] {
            let resp = match action {
                "start" => {
                    desktop_module_start_handler(
                        State(state.clone()),
                        Path("postgres".to_string()),
                    )
                    .await
                }
                "stop" => {
                    desktop_module_stop_handler(
                        State(state.clone()),
                        Path("postgres".to_string()),
                    )
                    .await
                }
                _ => {
                    desktop_module_restart_handler(
                        State(state.clone()),
                        Path("postgres".to_string()),
                    )
                    .await
                }
            };
            assert_eq!(
                resp.status(),
                StatusCode::CONFLICT,
                "action '{action}' must return 409 while module lock is held"
            );
        }
        drop(guard);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}


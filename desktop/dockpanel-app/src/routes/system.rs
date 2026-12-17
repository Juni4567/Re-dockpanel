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

#[derive(serde::Deserialize, Default)]
pub(crate) struct LogQueryParams {
    #[serde(rename = "type")]
    pub(crate) log_type: Option<String>,
    pub(crate) lines: Option<usize>,
    pub(crate) filter: Option<String>,
    pub(crate) pattern: Option<String>,
    pub(crate) max: Option<usize>,
}

pub(crate) async fn logs_read_handler(
    State(state): State<Arc<AppState>>,
    Query(q): Query<LogQueryParams>,
) -> Json<serde_json::Value> {
    let lt = q.log_type.as_deref().unwrap_or("syslog");
    let limit = q.lines.or(q.max).unwrap_or(200).clamp(1, 5000);
    let pat = q.pattern.as_deref().or(q.filter.as_deref());
    let lines = read_desktop_log_lines(&state, lt, limit, pat, None);
    Json(serde_json::json!(lines))
}

pub(crate) async fn site_logs_read_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(q): Query<LogQueryParams>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let lt = q.log_type.as_deref().unwrap_or("access");
    let limit = q.lines.or(q.max).unwrap_or(200).clamp(1, 5000);
    let pat = q.pattern.as_deref().or(q.filter.as_deref());
    let lines = read_desktop_log_lines(&state, lt, limit, pat, Some(&site.domain));
    Json(serde_json::json!(lines)).into_response()
}

pub(crate) async fn site_log_text_handler(
    state: Arc<AppState>,
    id: String,
    log_type: &str,
    limit: usize,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let lines = read_desktop_log_lines(&state, log_type, limit.clamp(1, 5000), None, Some(&site.domain));
    Json(serde_json::json!({ "logs": lines.join("\n") })).into_response()
}

pub(crate) async fn site_logs_stream_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(q): Query<LogQueryParams>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let lt = q.log_type.unwrap_or_else(|| "php".to_string());
    let limit = q.lines.or(q.max).unwrap_or(200).clamp(1, 2000);
    let pat = q.pattern.or(q.filter);
    let domain = site.domain.clone();

    let (tx, rx) = tokio::sync::mpsc::channel::<Result<SseEvent, std::convert::Infallible>>(64);
    tokio::spawn(async move {
        let initial = read_desktop_log_lines(&state, &lt, limit, pat.as_deref(), Some(&domain));
        let snap_json = serde_json::json!({
            "mode": "snapshot",
            "type": lt,
            "lines": initial,
        })
        .to_string();
        if tx.send(Ok(SseEvent::default().data(snap_json))).await.is_err() {
            return;
        }
        let mut prev_lines = initial;

        for _ in 0..7200 {
            tokio::time::sleep(std::time::Duration::from_millis(450)).await;
            let current = read_desktop_log_lines(&state, &lt, limit, pat.as_deref(), Some(&domain));
            if current == prev_lines {
                continue;
            }
            // Find overlap suffix of prev_lines matching prefix of current to emit only appended lines
            let mut overlap = 0usize;
            let max_check = prev_lines.len().min(current.len());
            for k in (1..=max_check).rev() {
                if prev_lines[prev_lines.len() - k..] == current[..k] {
                    overlap = k;
                    break;
                }
            }
            let payload = if overlap > 0 && overlap < current.len() {
                serde_json::json!({
                    "mode": "append",
                    "type": lt,
                    "lines": &current[overlap..],
                })
            } else if current.len() > prev_lines.len() && prev_lines.is_empty() {
                serde_json::json!({
                    "mode": "append",
                    "type": lt,
                    "lines": &current,
                })
            } else {
                serde_json::json!({
                    "mode": "snapshot",
                    "type": lt,
                    "lines": &current,
                })
            };
            prev_lines = current;
            if tx.send(Ok(SseEvent::default().data(payload.to_string()))).await.is_err() {
                return;
            }
        }
    });

    Sse::new(tokio_stream::wrappers::ReceiverStream::new(rx))
        .keep_alive(KeepAlive::default())
        .into_response()
}

pub(crate) async fn logs_stats_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let activity = state
        .activity_log
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .len();
    let err_lines = read_desktop_log_lines(&state, "error", 5000, None, None).len();
    Json(serde_json::json!({
        "requests_total": null,
        "errors_5xx": null,
        "activity_events": activity,
        "error_events": err_lines,
        "status_breakdown": null,
        "top_urls": []
    }))
}

pub(crate) async fn logs_check_errors_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let activity = state.activity_log.lock().unwrap_or_else(|e| e.into_inner()).len();
    let err_lines = read_desktop_log_lines(&state, "error", 5000, None, None).len();
    let total = (activity + err_lines).max(1);
    let pct = (err_lines as f64 / total as f64) * 100.0;
    Json(serde_json::json!({
        "status": if err_lines == 0 { "healthy" } else { "warnings" },
        "error_rate_percent": (pct * 100.0).round() / 100.0,
        "error_5xx": err_lines,
        "total_requests": activity + err_lines
    }))
}

pub(crate) fn known_log_files(state: &AppState) -> Vec<(&'static str, PathBuf)> {
    logging::known_desktop_log_files(&state.config_dir)
}

#[derive(serde::Deserialize)]
pub(crate) struct ClientLogPayload {
    #[serde(default)]
    level: String,
    #[serde(default)]
    correlation_id: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    stack: Option<String>,
    #[serde(default)]
    route: Option<String>,
}

pub(crate) async fn client_logs_handler(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<ClientLogPayload>,
) -> Response {
    let msg = payload.message.trim();
    if msg.is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "Log message is required");
    }
    let level = match payload.level.trim().to_ascii_lowercase().as_str() {
        "error" => "ERROR",
        "warn" | "warning" => "WARN",
        _ => "INFO",
    };
    let cid = if payload.correlation_id.trim().is_empty() {
        "none"
    } else {
        payload.correlation_id.trim()
    };
    let route_part = payload
        .route
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|r| format!(" route={r}"))
        .unwrap_or_default();
    let stack_part = payload
        .stack
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            let first = s.lines().take(3).collect::<Vec<_>>().join(" | ");
            format!(" stack=[{first}]")
        })
        .unwrap_or_default();

    let combined = format!("[cid={cid}]{route_part} {msg}{stack_part}");
    logging::log_to(&state.config_dir, level, "frontend", &combined);
    Json(serde_json::json!({ "ok": true })).into_response()
}

pub(crate) async fn logs_sizes_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let mut total_bytes: u64 = 0;
    let mut entries = Vec::new();
    for (label, path) in known_log_files(&state) {
        let size_bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        total_bytes += size_bytes;
        let size_mb = ((size_bytes as f64 / 1_048_576.0) * 100.0).round() / 100.0;
        entries.push(serde_json::json!({
            "path": path.to_string_lossy().to_string(),
            "label": label,
            "size_mb": size_mb,
        }));
    }
    let total_mb = ((total_bytes as f64 / 1_048_576.0) * 100.0).round() / 100.0;
    Json(serde_json::json!({
        "total_mb": total_mb,
        "files": entries,
        "logrotate": false
    }))
}

pub(crate) async fn logs_truncate_handler(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let target = payload.get("path").and_then(|v| v.as_str()).unwrap_or("");
    let matched = known_log_files(&state)
        .into_iter()
        .map(|(_, p)| p)
        .find(|p| p.to_string_lossy() == target);

    let Some(path) = matched else {
        return json_err(StatusCode::BAD_REQUEST, "Only DockPanel desktop log files may be truncated");
    };
    if let Err(e) = std::fs::write(&path, "") {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }
    state.record_event(
        "truncate_log",
        "logs",
        &path.file_name().and_then(|s| s.to_str()).unwrap_or("log"),
        "Log Truncated",
        &format!("Cleared {}", path.display()),
        "info",
    );
    Json(serde_json::json!({ "ok": true })).into_response()
}

#[derive(serde::Deserialize, Default)]
pub(crate) struct ActivityQuery {
    action: Option<String>,
    limit: Option<usize>,
    offset: Option<usize>,
}

pub(crate) async fn activity_list_handler(
    State(state): State<Arc<AppState>>,
    Query(q): Query<ActivityQuery>,
) -> Json<serde_json::Value> {
    let filter = q.action.as_deref().map(str::to_lowercase).filter(|s| !s.is_empty());
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let offset = q.offset.unwrap_or(0);
    let items: Vec<serde_json::Value> = state
        .activity_log
        .lock()
        .map(|guard| {
            guard
                .iter()
                .filter(|a| {
                    filter
                        .as_ref()
                        .map(|f| a.target_type.to_lowercase().contains(f) || a.action.to_lowercase().contains(f))
                        .unwrap_or(true)
                })
                .skip(offset)
                .take(limit)
                .map(|a| {
                    serde_json::json!({
                        "id": a.id,
                        "user_email": a.user_email,
                        "action": a.action,
                        "target_type": a.target_type,
                        "target_name": a.target_name,
                        "details": a.details,
                        "ip_address": "127.0.0.1",
                        "created_at": a.created_at,
                        "server_id": serde_json::Value::Null,
                        "server_name": "Local Desktop"
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Json(serde_json::Value::Array(items))
}

#[derive(serde::Deserialize, Default)]
pub(crate) struct SystemLogsQuery {
    level: Option<String>,
    limit: Option<usize>,
    offset: Option<usize>,
}

pub(crate) async fn system_logs_handler(
    State(state): State<Arc<AppState>>,
    Query(q): Query<SystemLogsQuery>,
) -> Json<serde_json::Value> {
    let level_filter = q.level.as_deref().map(str::to_lowercase).filter(|s| !s.is_empty());
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let offset = q.offset.unwrap_or(0);
    let rows: Vec<serde_json::Value> = state
        .activity_log
        .lock()
        .map(|guard| {
            guard
                .iter()
                .map(|a| {
                    let lvl = if a.action.contains("error") || a.action.contains("fail") {
                        "error"
                    } else if a.action.contains("warn") {
                        "warning"
                    } else {
                        "info"
                    };
                    (lvl, a)
                })
                .filter(|(lvl, _)| {
                    level_filter
                        .as_ref()
                        .map(|f| lvl == &f.as_str())
                        .unwrap_or(true)
                })
                .skip(offset)
                .take(limit)
                .map(|(lvl, a)| {
                    serde_json::json!({
                        "id": a.id,
                        "level": lvl,
                        "source": "desktop",
                        "message": a.details,
                        "details": format!("{} ({})", a.action, a.target_name),
                        "created_at": a.created_at
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Json(serde_json::Value::Array(rows))
}

pub(crate) async fn system_logs_count_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let (mut error, mut warning, mut info) = (0usize, 0usize, 0usize);
    if let Ok(guard) = state.activity_log.lock() {
        for a in guard.iter() {
            if a.action.contains("error") || a.action.contains("fail") {
                error += 1;
            } else if a.action.contains("warn") {
                warning += 1;
            } else {
                info += 1;
            }
        }
    }
    Json(serde_json::json!({ "error": error, "warning": warning, "info": info }))
}

#[derive(serde::Deserialize, Default)]
pub(crate) struct NotificationsQuery {
    unread: Option<bool>,
    limit: Option<usize>,
}

pub(crate) async fn notifications_list_handler(
    State(state): State<Arc<AppState>>,
    Query(q): Query<NotificationsQuery>,
) -> Json<serde_json::Value> {
    let unread_only = q.unread.unwrap_or(false);
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let items: Vec<serde_json::Value> = state
        .notifications
        .lock()
        .map(|guard| {
            guard
                .iter()
                .filter(|n| !unread_only || !n.read)
                .take(limit)
                .map(format_notification_json)
                .collect()
        })
        .unwrap_or_default();
    Json(serde_json::Value::Array(items))
}

pub(crate) async fn notifications_unread_count_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let count = state
        .notifications
        .lock()
        .map(|guard| guard.iter().filter(|n| !n.read).count())
        .unwrap_or(0);
    Json(serde_json::json!({ "count": count }))
}

pub(crate) async fn notifications_summary_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let (total, unread) = state
        .notifications
        .lock()
        .map(|guard| (guard.len(), guard.iter().filter(|n| !n.read).count()))
        .unwrap_or((0, 0));
    Json(serde_json::json!({
        "total": total,
        "unread": unread,
        "categories": [{
            "category": "desktop",
            "total": total,
            "unread": unread
        }]
    }))
}

pub(crate) async fn notifications_read_one_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Json<serde_json::Value> {
    if let Ok(mut guard) = state.notifications.lock() {
        for n in guard.iter_mut() {
            if n.id == id {
                n.read = true;
            }
        }
    }
    Json(serde_json::json!({ "ok": true }))
}

pub(crate) async fn notifications_read_all_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    if let Ok(mut guard) = state.notifications.lock() {
        for n in guard.iter_mut() {
            n.read = true;
        }
    }
    Json(serde_json::json!({ "ok": true }))
}

pub(crate) async fn notifications_delete_one_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Json<serde_json::Value> {
    if let Ok(mut guard) = state.notifications.lock() {
        guard.retain(|n| n.id != id);
    }
    Json(serde_json::json!({ "ok": true }))
}

pub(crate) async fn notifications_delete_read_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    if let Ok(mut guard) = state.notifications.lock() {
        guard.retain(|n| !n.read);
    }
    Json(serde_json::json!({ "ok": true }))
}

pub(crate) async fn notifications_stream_handler(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let mut rx_bcast = state.notif_tx.subscribe();
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<SseEvent, std::convert::Infallible>>(16);
    tokio::spawn(async move {
        while let Ok(val) = rx_bcast.recv().await {
            if let Ok(data) = serde_json::to_string(&val) {
                if tx.send(Ok(SseEvent::default().data(data))).await.is_err() {
                    break;
                }
            }
        }
    });
    Sse::new(tokio_stream::wrappers::ReceiverStream::new(rx))
        .keep_alive(KeepAlive::default())
}

pub(crate) async fn get_settings_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    Json(serde_json::json!(state.get_settings()))
}

pub(crate) async fn update_settings_handler(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let Some(obj) = payload.as_object() else {
        return json_err(StatusCode::BAD_REQUEST, "Invalid JSON object");
    };
    let mut updates = std::collections::HashMap::new();
    for (k, v) in obj {
        updates.insert(k.clone(), json_val_to_string(v));
    }
    if let Some(startup_val) = updates.get("launch_at_startup") {
        let enabled = startup_val.eq_ignore_ascii_case("true") || startup_val == "1";
        #[cfg(not(test))]
        if let Err(e) = tray::set_launch_at_startup(enabled) {
            return json_err(StatusCode::BAD_REQUEST, e);
        }
        let _ = enabled;
    }

    let old_sites_dir = state.get_default_sites_dir();
    let new_sites_dir_opt = updates
        .get("default_sites_dir")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    if let Some(ref new_dir) = new_sites_dir_opt {
        if !new_dir.is_absolute() || new_dir.parent().is_none() {
            return json_err(StatusCode::BAD_REQUEST, "Default Websites Directory must be an absolute path");
        }
        if new_dir != &old_sites_dir {
            let st_mig = state.clone();
            let old_cl = old_sites_dir.clone();
            let new_cl = new_dir.clone();
            let mig_res = tokio::task::spawn_blocking(move || {
                let was_running = st_mig.get_mariadb_port().is_some();
                if was_running {
                    st_mig.stop_mariadb();
                }
                let res = st_mig.migrate_db_storage_between(&old_cl, &new_cl);
                (res, was_running)
            })
            .await;

            match mig_res {
                Ok((Ok(moved), was_running)) => {
                    let updated = state.update_settings(updates);
                    if was_running {
                        let st_start = state.clone();
                        let _ = tokio::task::spawn_blocking(move || st_start.start_mariadb()).await;
                    }
                    if !moved.is_empty() {
                        state.record_event(
                            "migrate_db_storage",
                            "database",
                            "mariadb",
                            "Database Storage Relocated",
                            &format!(
                                "Moved database files to {}",
                                state.get_db_root_dir().display()
                            ),
                            "success",
                        );
                    }
                    state.record_event(
                        "update_settings",
                        "settings",
                        "desktop",
                        "Settings Saved",
                        "Updated DockPanel Desktop configuration",
                        "info",
                    );
                    return Json(serde_json::json!(updated)).into_response();
                }
                Ok((Err(e), was_running)) => {
                    if was_running {
                        let st_start = state.clone();
                        let _ = tokio::task::spawn_blocking(move || st_start.start_mariadb()).await;
                    }
                    return json_err(StatusCode::BAD_REQUEST, format!("Could not move database files to new folder: {}", e));
                }
                Err(e) => {
                    return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
                }
            }
        }
    }

    let updated = state.update_settings(updates);
    state.record_event(
        "update_settings",
        "settings",
        "desktop",
        "Settings Saved",
        "Updated DockPanel Desktop configuration",
        "info",
    );
    Json(serde_json::json!(updated)).into_response()
}

pub(crate) async fn telemetry_update_status_handler(
    State(state): State<Arc<AppState>>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Json<serde_json::Value> {
    let force = q
        .get("force")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    Json(updater::check_for_desktop_update(&state, force).await)
}

pub(crate) async fn desktop_update_install_handler(State(state): State<Arc<AppState>>) -> Response {
    match updater::download_and_launch_update(&state).await {
        Ok(val) => {
            state.record_event(
                "desktop_update",
                "system",
                "desktop",
                "Desktop Update Launched",
                &format!("Launched installer for v{}", val["version"].as_str().unwrap_or("")),
                "success",
            );
            Json(val).into_response()
        }
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn export_settings_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "exported_at": chrono::Utc::now().to_rfc3339(),
        "settings": state.get_settings()
    }))
}

pub(crate) fn agent_exposure_json(state: &AppState) -> serde_json::Value {
    let manifest = state.build_runtime_manifest();
    let cli_command = state
        .find_dockpanel_cli_exe()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| {
            dockpanel_runtime::shims_dir_path(&state.agent_runtime_root())
                .join("dockpanel.exe")
                .to_string_lossy()
                .to_string()
        });
    let manifest_path = dockpanel_runtime::runtime_manifest_path(&state.agent_runtime_root());
    serde_json::json!({
        "manifest_path": manifest_path.to_string_lossy().to_string(),
        "manifest": manifest,
        "mcp_config": {
            "mcpServers": {
                "dockpanel": {
                    "command": cli_command,
                    "args": ["mcp"]
                }
            }
        }
    })
}

pub(crate) async fn agent_runtime_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    Json(agent_exposure_json(&state))
}

pub(crate) async fn agent_shims_sync_handler(State(state): State<Arc<AppState>>) -> Response {
    match state.sync_agent_exposure() {
        Ok((_m, shims)) => {
            let mut payload = agent_exposure_json(&state);
            if let Some(obj) = payload.as_object_mut() {
                obj.insert("ok".to_string(), serde_json::json!(true));
                obj.insert("shims".to_string(), serde_json::json!(shims));
            }
            Json(payload).into_response()
        }
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

pub(crate) async fn health_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let uptime = format_uptime(state.started_at.elapsed().as_secs());
    let cfg = state.get_router_config();
    let ssl_port = state.get_ssl_port();
    let mdb_port = state.get_mariadb_port();
    let readiness = state.get_startup_readiness();
    let mariadb_status = if mdb_port.is_some() {
        "ready".to_string()
    } else if mariadb::find_mariadbd_binary().is_none() {
        "not_installed".to_string()
    } else {
        readiness.mariadb.clone()
    };
    let ready = mariadb_status != "starting" && readiness.php_workers == "ready";
    Json(serde_json::json!({
        "status": "ok",
        "db": "ok",
        "agent": "ok",
        "database": true,
        "agentOk": true,
        "ready": ready,
        "initializing": !ready,
        "mariadb_status": mariadb_status,
        "php_workers_status": readiness.php_workers,
        "uptime": uptime,
        "active_port": cfg.active_port,
        "preferred_port": cfg.preferred_port,
        "ssl_port": ssl_port,
        "ssl_enabled": ssl_port.is_some(),
        "mariadb_installed": mariadb::find_mariadbd_binary().is_some(),
        "mariadb_running": mdb_port.is_some(),
        "mariadb_port": mdb_port,
        "default_sites_dir": state.get_default_sites_dir().to_string_lossy().to_string(),
        "version": env!("CARGO_PKG_VERSION")
    }))
}

pub(crate) async fn system_services_status_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let cfg = state.get_router_config();
    let ssl_port = state.get_ssl_port();
    let mdb_port = state.get_mariadb_port();
    let smtp_port = state.mail_catcher.smtp_port();
    let readiness = state.get_startup_readiness();
    let php_versions: Vec<String> = state
        .list_php_versions()
        .into_iter()
        .filter(|v| v["installed"].as_bool() == Some(true))
        .filter_map(|v| v["version"].as_str().map(String::from))
        .collect();
    let active_sites = state
        .list_sites()
        .into_iter()
        .filter(|s| s.status.eq_ignore_ascii_case("active"))
        .count();
    let active_workers = state
        .worker_ports
        .lock()
        .map(|m| m.values().filter(|p| !p.is_empty()).count())
        .unwrap_or(0);
    let (running_worker_sites, running_worker_processes) = state.count_running_worker_sites();
    let cur_settings = state.get_settings();
    let site_startup_mode = cur_settings
        .get("site_startup_mode")
        .cloned()
        .unwrap_or_else(|| "on_demand".to_string());
    let site_idle_sleep_minutes = cur_settings
        .get("site_idle_sleep_minutes")
        .cloned()
        .unwrap_or_else(|| "15".to_string());

    let mdb_installed = mariadb::find_mariadbd_binary().is_some();
    let mariadb_status = if mdb_port.is_some() {
        "ready"
    } else if !mdb_installed {
        "not_installed"
    } else if readiness.mariadb == "starting" {
        "starting"
    } else if readiness.mariadb == "error" {
        "error"
    } else {
        "stopped"
    };
    let mariadb_detail = if let Some(p) = mdb_port {
        format!("Listening on 127.0.0.1:{}", p)
    } else if !mdb_installed {
        "Not installed (optional for MySQL/WP sites)".to_string()
    } else if mariadb_status == "starting" {
        "Starting MariaDB daemon...".to_string()
    } else if let Some(ref e) = readiness.mariadb_error {
        e.clone()
    } else {
        "Stopped".to_string()
    };

    let php_status = if php_versions.is_empty() {
        "not_installed"
    } else if readiness.php_workers == "starting" {
        "starting"
    } else {
        "ready"
    };
    let php_detail = if php_versions.is_empty() {
        "No PHP runtime detected".to_string()
    } else if readiness.php_workers == "starting" {
        format!("Starting workers ({}/{})...", active_workers, active_sites)
    } else {
        format!(
            "PHP {} · {}/{} active ({} process{})",
            php_versions.join(", "),
            running_worker_sites,
            active_sites,
            running_worker_processes,
            if running_worker_processes == 1 { "" } else { "es" }
        )
    };

    let mail_status = if smtp_port.is_some() {
        "ready"
    } else if readiness.mail_catcher == "error" {
        "error"
    } else {
        "starting"
    };
    let mail_detail = match smtp_port {
        Some(p) => format!("SMTP listening on 127.0.0.1:{}", p),
        None if readiness.mail_catcher == "error" => "Failed to bind local SMTP".to_string(),
        None => "Starting SMTP server...".to_string(),
    };

    let helper_ok = hosts_manager::is_host_helper_pipe_present();
    let helper_status = if helper_ok { "ready" } else { "standby" };
    let helper_detail = if helper_ok {
        "Zero-UAC hosts pipe active".to_string()
    } else {
        "Using fallback hosts sync".to_string()
    };

    let initializing = mariadb_status == "starting" || php_status == "starting";
    let ready = !initializing;
    let summary = if initializing {
        if mariadb_status == "starting" {
            "Starting MariaDB database server — wait a moment before opening database sites...".to_string()
        } else {
            "Starting active PHP site workers...".to_string()
        }
    } else if mariadb_status == "error" || mariadb_status == "stopped" {
        "Core router ready · MariaDB is offline".to_string()
    } else {
        format!(
            "All services ready ({}HTTP :{}{})",
            mdb_port.map(|p| format!("MariaDB :{} · ", p)).unwrap_or_default(),
            cfg.active_port,
            smtp_port.map(|p| format!(" · Mail :{}", p)).unwrap_or_default()
        )
    };

    Json(serde_json::json!({
        "ready": ready,
        "initializing": initializing,
        "uptime_secs": state.started_at.elapsed().as_secs(),
        "summary": summary,
        "services": [
            {
                "id": "mariadb",
                "name": "MariaDB",
                "status": mariadb_status,
                "detail": mariadb_detail,
                "port": mdb_port,
            },
            {
                "id": "php",
                "name": "PHP & Workers",
                "status": php_status,
                "detail": php_detail,
                "versions": php_versions,
                "active_workers": active_workers,
                "active_sites": active_sites,
                "running_worker_sites": running_worker_sites,
                "running_worker_processes": running_worker_processes,
                "site_startup_mode": site_startup_mode,
                "site_idle_sleep_minutes": site_idle_sleep_minutes,
            },
            {
                "id": "http_router",
                "name": "HTTP Router",
                "status": "ready",
                "detail": format!("Listening on 127.0.0.1:{}", cfg.active_port),
                "port": cfg.active_port,
            },
            {
                "id": "https_router",
                "name": "HTTPS Router",
                "status": if ssl_port.is_some() { "ready" } else { "standby" },
                "detail": match ssl_port {
                    Some(p) => format!("TLS listening on 127.0.0.1:{}", p),
                    None => "Standby (starts when SSL is enabled)".to_string(),
                },
                "port": ssl_port,
            },
            {
                "id": "mail_catcher",
                "name": "Mail Catcher",
                "status": mail_status,
                "detail": mail_detail,
                "port": smtp_port,
            },
            {
                "id": "host_helper",
                "name": "Host Helper",
                "status": helper_status,
                "detail": helper_detail,
            }
        ]
    }))
}

pub(crate) async fn site_ssl_get_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let clean = site.domain.trim().to_lowercase();
    let cert_exists = state.certs_dir().join(&clean).join("cert.pem").is_file();
    let mkcert_ready = ssl::find_mkcert_binary().is_some();
    Json(serde_json::json!({
        "provenance": "dockpanel",
        "issuer": "mkcert Local CA",
        "enabled": cert_exists && state.get_ssl_port().is_some(),
        "cert_exists": cert_exists,
        "mkcert_installed": mkcert_ready,
        "ssl_port": state.get_ssl_port(),
    }))
    .into_response()
}

pub(crate) async fn site_ssl_provision_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let st = state.clone();
    let dom = site.domain.clone();
    let res = tokio::task::spawn_blocking(move || st.ensure_site_ssl(&dom)).await;
    match res {
        Ok(Ok(())) => {
            if state.get_ssl_port().is_none() {
                for p in [443u16, 8443] {
                    if router::is_port_bindable(p) && state.restart_ssl_router(p).await {
                        break;
                    }
                }
            }
            state.record_event(
                "provision_ssl",
                "ssl",
                &site.domain,
                "Local SSL Enabled",
                &format!("Issued local mkcert certificate for {}", site.domain),
                "success",
            );
            Json(serde_json::json!({
                "ok": true,
                "ssl_enabled": true,
                "ssl_port": state.get_ssl_port(),
                "message": format!("Trusted local SSL certificate issued for {}", site.domain),
            }))
            .into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn site_ssl_renew_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let st = state.clone();
    let dom = site.domain.clone();
    let res = tokio::task::spawn_blocking(move || st.renew_site_ssl(&dom)).await;
    match res {
        Ok(Ok(())) => {
            if state.get_ssl_port().is_none() {
                for p in [443u16, 8443] {
                    if router::is_port_bindable(p) && state.restart_ssl_router(p).await {
                        break;
                    }
                }
            }
            state.record_event(
                "renew_ssl",
                "ssl",
                &site.domain,
                "Local SSL Renewed",
                &format!("Regenerated local mkcert certificate for {}", site.domain),
                "success",
            );
            Json(serde_json::json!({
                "ok": true,
                "ssl_enabled": true,
                "ssl_port": state.get_ssl_port(),
                "message": format!("Regenerated trusted local SSL certificate for {}", site.domain),
            }))
            .into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn mariadb_status_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let bin = mariadb::find_mariadbd_binary();
    let port = state.get_mariadb_port();
    Json(serde_json::json!({
        "installed": bin.is_some() || port.is_some(),
        "running": port.is_some(),
        "port": port.unwrap_or(3306),
        "bin_path": bin.map(|p| p.to_string_lossy().to_string()),
        "data_dir": state.get_mariadb_data_dir().to_string_lossy().to_string(),
    }))
}

pub(crate) async fn mariadb_install_handler(State(state): State<Arc<AppState>>) -> Response {
    let install_id = uuid::Uuid::new_v4().to_string();
    let (guard, cancel_flag) = match state.try_acquire_module_install("mariadb", &install_id) {
        Ok(acquired) => acquired,
        Err(msg) => return json_err(StatusCode::CONFLICT, msg),
    };
    state.push_install_progress(
        &install_id,
        "mariadb_resolve",
        "Preparing portable MariaDB installation...",
        "in_progress",
        Some(2),
        None,
        false,
    );

    let bg_state = state.clone();
    let iid = install_id.clone();
    tokio::spawn(async move {
        let _guard = guard;
        match mariadb::install_mariadb_with_options(
            Some(&bg_state),
            false,
            Some(&cancel_flag),
            |step, lbl, pct, msg| {
                bg_state.push_install_progress(&iid, step, lbl, "in_progress", pct, msg.as_deref(), false);
            },
        )
        .await
        {
            Ok(ver) => {
                bg_state.push_install_progress(
                    &iid,
                    "mariadb_start",
                    "Starting local MariaDB service...",
                    "in_progress",
                    Some(95),
                    None,
                    false,
                );
                let start_res = tokio::task::spawn_blocking({
                    let st = bg_state.clone();
                    move || st.start_mariadb()
                })
                .await;
                match start_res {
                    Ok(Ok(port)) => {
                        bg_state.record_event(
                            "install_mariadb",
                            "service",
                            "mariadb",
                            "MariaDB Installed & Running",
                            &format!("MariaDB {} started locally on 127.0.0.1:{}", ver, port),
                            "success",
                        );
                        bg_state.push_install_progress(
                            &iid,
                            "complete",
                            &format!("MariaDB ready on 127.0.0.1:{}", port),
                            "done",
                            Some(100),
                            None,
                            true,
                        );
                    }
                    Ok(Err(e)) => {
                        bg_state.push_install_progress(
                            &iid,
                            "complete",
                            &format!("MariaDB extracted, but startup failed: {}", e),
                            "error",
                            None,
                            Some(&e),
                            true,
                        );
                    }
                    Err(e) => {
                        let msg = e.to_string();
                        bg_state.push_install_progress(
                            &iid,
                            "complete",
                            &format!("MariaDB startup error: {}", msg),
                            "error",
                            None,
                            Some(&msg),
                            true,
                        );
                    }
                }
            }
            Err(e) => {
                bg_state.record_event(
                    "install_mariadb_error",
                    "service",
                    "mariadb",
                    "MariaDB Install Failed",
                    &e,
                    "critical",
                );
                bg_state.push_install_progress(
                    &iid,
                    "complete",
                    &format!("MariaDB install failed: {}", e),
                    "error",
                    None,
                    Some(&e),
                    true,
                );
            }
        }
    });

    (
        StatusCode::ACCEPTED,
        Json(serde_json::json!({ "ok": true, "install_id": install_id })),
    )
        .into_response()
}

pub(crate) async fn mariadb_start_handler(State(state): State<Arc<AppState>>) -> Response {
    let st = state.clone();
    match tokio::task::spawn_blocking(move || st.start_mariadb()).await {
        Ok(Ok(port)) => {
            state.record_event(
                "start_mariadb",
                "service",
                "mariadb",
                "MariaDB Started",
                &format!("MariaDB listening on 127.0.0.1:{}", port),
                "success",
            );
            Json(serde_json::json!({ "ok": true, "running": true, "port": port })).into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn mariadb_stop_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    state.stop_mariadb();
    state.record_event(
        "stop_mariadb",
        "service",
        "mariadb",
        "MariaDB Stopped",
        "Stopped local MariaDB server",
        "info",
    );
    Json(serde_json::json!({ "ok": true, "running": false }))
}

pub(crate) async fn services_install_status_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let php_versions = state.list_php_versions();
    let installed_php = php_versions
        .iter()
        .find(|p| p.get("installed").and_then(|v| v.as_bool()) == Some(true));
    let helper_installed = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("dockpanel-host-helper.exe").is_file()))
        .unwrap_or(false)
        || std::path::Path::new(r"C:\Program Files\DockPanel Desktop\dockpanel-host-helper.exe").is_file();
    let workers_running = state
        .worker_processes
        .lock()
        .map(|w| w.values().any(|v| !v.is_empty()))
        .unwrap_or(false);
    let mdb_installed = mariadb::find_mariadbd_binary().is_some();
    let mdb_port = state.get_mariadb_port();

    let node_ver = state::get_node_version();
    let node_running = state.list_sites().iter().any(|s| {
        s.runtime == "node"
            && s.status == "active"
            && state.get_site_worker_port(&s.domain).is_some()
    });

    let redis_st = crate::redis_service::redis_status(&state);
    let composer_installed = crate::frameworks::find_composer_binary().is_some();
    let cf_installed = crate::tunnels::find_cloudflared_binary().is_some();
    let cf_running = state
        .active_tunnels
        .lock()
        .map(|g| !g.is_empty())
        .unwrap_or(false);
    let running_modules = crate::modules::snapshot_running_managed_modules(&state);
    let mod_status = |id: &str, default_port: u16| {
        let installed = crate::modules::managed_module_entry_path(id).is_file();
        let port = running_modules.get(id).map(|(p, _)| *p);
        serde_json::json!({
            "installed": installed,
            "running": port.is_some(),
            "port": port.unwrap_or(default_port),
        })
    };

    Json(serde_json::json!({
        "php": {
            "installed": installed_php.is_some(),
            "running": workers_running || installed_php.is_some(),
            "version": installed_php
                .and_then(|p| p.get("version").and_then(|v| v.as_str()))
                .unwrap_or(""),
        },
        "mariadb": {
            "installed": mdb_installed,
            "running": mdb_port.is_some(),
            "port": mdb_port.unwrap_or(3306),
        },
        "host_helper": {
            "installed": helper_installed,
            "running": helper_installed,
        },
        "nodejs": {
            "installed": node_ver.is_some(),
            "running": node_running,
            "version": node_ver.unwrap_or_default(),
        },
        "composer": { "installed": composer_installed, "running": false },
        "redis": {
            "installed": redis_st.installed,
            "running": redis_st.running,
            "port": redis_st.port.unwrap_or(6379),
        },
        "postgres": mod_status("postgres", 5432),
        "meilisearch": mod_status("meilisearch", 7700),
        "minio": mod_status("minio", 9000),
        "mailpit": mod_status("mailpit", 8025),
        "phpmyadmin": mod_status("phpmyadmin", 8090),
        "certbot": { "installed": false },
        "ufw": { "installed": false, "active": false },
        "fail2ban": { "installed": false, "running": false },
        "powerdns": { "installed": false, "running": false },
        "waf": { "installed": false },
        "cloudflared": { "installed": cf_installed, "running": cf_running },
        "sshpass": { "installed": false }
    }))
}

pub(crate) fn compute_process_cpu_pct(
    prev_ticks: Option<(u64, std::time::Instant)>,
    cur_ticks: u64,
    now: std::time::Instant,
    num_cpus: usize,
) -> f64 {
    let Some((prev, prev_at)) = prev_ticks else {
        return 0.0;
    };
    if cur_ticks < prev {
        return 0.0;
    }
    let elapsed = now.saturating_duration_since(prev_at).as_secs_f64();
    if elapsed <= 0.0 {
        return 0.0;
    }
    let cpu_secs = (cur_ticks - prev) as f64 / 10_000_000.0;
    ((cpu_secs / (elapsed * num_cpus.max(1) as f64)) * 100.0).clamp(0.0, 100.0)
}

#[cfg(windows)]
pub(crate) mod win_metrics {
    #[repr(C)]
    #[allow(non_snake_case)]
    struct MEMORYSTATUSEX {
        dwLength: u32,
        dwMemoryLoad: u32,
        ullTotalPhys: u64,
        ullAvailPhys: u64,
        ullTotalPageFile: u64,
        ullAvailPageFile: u64,
        ullTotalVirtual: u64,
        ullAvailVirtual: u64,
        ullAvailExtendedVirtual: u64,
    }

    #[repr(C)]
    #[allow(non_snake_case)]
    #[derive(Clone, Copy, Default)]
    struct FILETIME {
        dwLowDateTime: u32,
        dwHighDateTime: u32,
    }

    #[repr(C)]
    #[allow(non_snake_case)]
    struct PROCESSENTRY32W {
        dwSize: u32,
        cntUsage: u32,
        th32ProcessID: u32,
        th32DefaultHeapID: usize,
        th32ModuleID: u32,
        cntThreads: u32,
        th32ParentProcessID: u32,
        pcPriClassBase: i32,
        dwFlags: u32,
        szExeFile: [u16; 260],
    }

    #[repr(C)]
    #[allow(non_snake_case)]
    #[derive(Default)]
    struct PROCESS_MEMORY_COUNTERS {
        cb: u32,
        PageFaultCount: u32,
        PeakWorkingSetSize: usize,
        WorkingSetSize: usize,
        QuotaPeakPagedPoolUsage: usize,
        QuotaPagedPoolUsage: usize,
        QuotaPeakNonPagedPoolUsage: usize,
        QuotaNonPagedPoolUsage: usize,
        PagefileUsage: usize,
        PeakPagefileUsage: usize,
    }

    #[repr(C)]
    #[allow(non_snake_case)]
    struct MIB_IFROW {
        wszName: [u16; 256],
        dwIndex: u32,
        dwType: u32,
        dwMtu: u32,
        dwSpeed: u32,
        dwPhysAddrLen: u32,
        bPhysAddr: [u8; 8],
        dwAdminStatus: u32,
        dwOperStatus: u32,
        dwLastChange: u32,
        dwInOctets: u32,
        dwInUcastPkts: u32,
        dwInNUcastPkts: u32,
        dwInDiscards: u32,
        dwInErrors: u32,
        dwInUnknownProtos: u32,
        dwOutOctets: u32,
        dwOutUcastPkts: u32,
        dwOutNUcastPkts: u32,
        dwOutDiscards: u32,
        dwOutErrors: u32,
        dwOutQLen: u32,
        dwDescrLen: u32,
        bDescr: [u8; 256],
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalMemoryStatusEx(lpBuffer: *mut MEMORYSTATUSEX) -> i32;
        fn GetDiskFreeSpaceExW(
            lpDirectoryName: *const u16,
            lpFreeBytesAvailableToCaller: *mut u64,
            lpTotalNumberOfBytes: *mut u64,
            lpTotalNumberOfFreeBytes: *mut u64,
        ) -> i32;
        fn GetTickCount64() -> u64;
        fn GetSystemTimes(
            lpIdleTime: *mut FILETIME,
            lpKernelTime: *mut FILETIME,
            lpUserTime: *mut FILETIME,
        ) -> i32;
        fn CreateToolhelp32Snapshot(dwFlags: u32, th32ProcessID: u32) -> isize;
        fn Process32FirstW(hSnapshot: isize, lppe: *mut PROCESSENTRY32W) -> i32;
        fn Process32NextW(hSnapshot: isize, lppe: *mut PROCESSENTRY32W) -> i32;
        fn OpenProcess(dwDesiredAccess: u32, bInheritHandle: i32, dwProcessId: u32) -> isize;
        fn CloseHandle(hObject: isize) -> i32;
        fn K32GetProcessMemoryInfo(
            Process: isize,
            ppsmemCounters: *mut PROCESS_MEMORY_COUNTERS,
            cb: u32,
        ) -> i32;
        fn GetProcessTimes(
            hProcess: isize,
            lpCreationTime: *mut FILETIME,
            lpExitTime: *mut FILETIME,
            lpKernelTime: *mut FILETIME,
            lpUserTime: *mut FILETIME,
        ) -> i32;
    }

    #[link(name = "iphlpapi")]
    extern "system" {
        fn GetIfTable(pIfTable: *mut u8, pdwSize: *mut u32, bOrder: i32) -> u32;
    }

    static PREV_CPU_TIMES: std::sync::Mutex<Option<(u64, u64, u64)>> = std::sync::Mutex::new(None);
    static PREV_PROC_TIMES: std::sync::Mutex<
        Option<std::collections::HashMap<u32, (u64, std::time::Instant)>>,
    > = std::sync::Mutex::new(None);

    fn ft_to_u64(ft: FILETIME) -> u64 {
        ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
    }

    pub fn collect_cpu_usage_pct() -> f64 {
        let mut idle = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
            return 0.0;
        }
        let cur = (ft_to_u64(idle), ft_to_u64(kernel), ft_to_u64(user));
        let mut prev_guard = PREV_CPU_TIMES.lock().unwrap_or_else(|e| e.into_inner());
        let prev = match *prev_guard {
            Some(p) => {
                *prev_guard = Some(cur);
                p
            }
            None => {
                *prev_guard = Some(cur);
                drop(prev_guard);
                std::thread::sleep(std::time::Duration::from_millis(80));
                if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
                    return 0.0;
                }
                let cur2 = (ft_to_u64(idle), ft_to_u64(kernel), ft_to_u64(user));
                *PREV_CPU_TIMES.lock().unwrap_or_else(|e| e.into_inner()) = Some(cur2);
                let idle_d = cur2.0.saturating_sub(cur.0);
                let total_d = cur2.1.saturating_sub(cur.1) + cur2.2.saturating_sub(cur.2);
                return if total_d > 0 {
                    (((total_d.saturating_sub(idle_d)) as f64 / total_d as f64) * 100.0)
                        .clamp(0.0, 100.0)
                } else {
                    0.0
                };
            }
        };
        let idle_d = cur.0.saturating_sub(prev.0);
        let total_d = cur.1.saturating_sub(prev.1) + cur.2.saturating_sub(prev.2);
        if total_d > 0 {
            (((total_d.saturating_sub(idle_d)) as f64 / total_d as f64) * 100.0).clamp(0.0, 100.0)
        } else {
            0.0
        }
    }

    pub fn count_processes() -> usize {
        const TH32CS_SNAPPROCESS: u32 = 0x00000002;
        const INVALID_HANDLE: isize = -1;
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snap == INVALID_HANDLE || snap == 0 {
            return 0;
        }
        let mut pe = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            cntUsage: 0,
            th32ProcessID: 0,
            th32DefaultHeapID: 0,
            th32ModuleID: 0,
            cntThreads: 0,
            th32ParentProcessID: 0,
            pcPriClassBase: 0,
            dwFlags: 0,
            szExeFile: [0; 260],
        };
        let mut total_count = 0usize;
        if unsafe { Process32FirstW(snap, &mut pe) } != 0 {
            loop {
                total_count += 1;
                if unsafe { Process32NextW(snap, &mut pe) } == 0 {
                    break;
                }
            }
        }
        unsafe { CloseHandle(snap) };
        total_count
    }

    pub fn list_processes(limit: usize) -> (Vec<serde_json::Value>, usize) {
        const TH32CS_SNAPPROCESS: u32 = 0x00000002;
        const INVALID_HANDLE: isize = -1;
        const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
        const PROCESS_VM_READ: u32 = 0x0010;

        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snap == INVALID_HANDLE || snap == 0 {
            return (Vec::new(), 0);
        }

        let mut pe = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            cntUsage: 0,
            th32ProcessID: 0,
            th32DefaultHeapID: 0,
            th32ModuleID: 0,
            cntThreads: 0,
            th32ParentProcessID: 0,
            pcPriClassBase: 0,
            dwFlags: 0,
            szExeFile: [0; 260],
        };

        let num_cpus = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1);
        let mut rows: Vec<(u32, String, f64, f64)> = Vec::new();
        let mut total_count = 0usize;
        let mut new_times = std::collections::HashMap::new();
        let prev_times = PREV_PROC_TIMES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .unwrap_or_default();

        if unsafe { Process32FirstW(snap, &mut pe) } != 0 {
            loop {
                total_count += 1;
                let pid = pe.th32ProcessID;
                let end = pe
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(pe.szExeFile.len());
                let name = String::from_utf16_lossy(&pe.szExeFile[..end]);
                if pid > 0 && !name.is_empty() {
                    let h = unsafe {
                        OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, 0, pid)
                    };
                    let (mem_mb, cpu_pct) = if h != 0 {
                        let mut pmc = PROCESS_MEMORY_COUNTERS {
                            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
                            ..Default::default()
                        };
                        let ok = unsafe {
                            K32GetProcessMemoryInfo(
                                h,
                                &mut pmc,
                                std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
                            )
                        };
                        let mut ct = FILETIME::default();
                        let mut et = FILETIME::default();
                        let mut kt = FILETIME::default();
                        let mut ut = FILETIME::default();
                        let ok_times = unsafe {
                            GetProcessTimes(h, &mut ct, &mut et, &mut kt, &mut ut)
                        };
                        unsafe { CloseHandle(h) };
                        let m = if ok != 0 {
                            (pmc.WorkingSetSize as f64) / (1024.0 * 1024.0)
                        } else {
                            0.0
                        };
                        let cpu = if ok_times != 0 {
                            let cur_ticks = ft_to_u64(kt).saturating_add(ft_to_u64(ut));
                            let now = std::time::Instant::now();
                            let pct = super::compute_process_cpu_pct(
                                prev_times.get(&pid).copied(),
                                cur_ticks,
                                now,
                                num_cpus,
                            );
                            new_times.insert(pid, (cur_ticks, now));
                            pct
                        } else {
                            0.0
                        };
                        (m, cpu)
                    } else {
                        (0.0, 0.0)
                    };
                    if mem_mb > 0.1 {
                        rows.push((pid, name, cpu_pct, mem_mb));
                    }
                }
                if unsafe { Process32NextW(snap, &mut pe) } == 0 {
                    break;
                }
            }
        }
        unsafe { CloseHandle(snap) };
        // Overwriting with `new_times` prunes exited PIDs from the previous sample map.
        *PREV_PROC_TIMES.lock().unwrap_or_else(|e| e.into_inner()) = Some(new_times);

        rows.sort_by(|a, b| b.3.partial_cmp(&a.3).unwrap_or(std::cmp::Ordering::Equal));
        let top = rows
            .into_iter()
            .take(limit)
            .map(|(pid, name, cpu_pct, mem_mb)| {
                serde_json::json!({
                    "pid": pid,
                    "name": name,
                    "cpu_pct": (cpu_pct * 10.0).round() / 10.0,
                    "mem_mb": (mem_mb * 10.0).round() / 10.0,
                })
            })
            .collect();
        (top, total_count)
    }

    pub fn list_network() -> Vec<serde_json::Value> {
        const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
        const NO_ERROR: u32 = 0;

        let mut size: u32 = 0;
        let rc = unsafe { GetIfTable(std::ptr::null_mut(), &mut size, 1) };
        if rc != ERROR_INSUFFICIENT_BUFFER && rc != NO_ERROR {
            return Vec::new();
        }
        if size < 4 {
            return Vec::new();
        }
        let mut buf = vec![0u8; size as usize];
        let rc2 = unsafe { GetIfTable(buf.as_mut_ptr(), &mut size, 1) };
        if rc2 != NO_ERROR {
            return Vec::new();
        }
        let num_entries = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
        let row_size = std::mem::size_of::<MIB_IFROW>();
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for i in 0..num_entries {
            let offset = 4 + i * row_size;
            if offset + row_size > buf.len() {
                break;
            }
            let row = unsafe { std::ptr::read_unaligned(buf.as_ptr().add(offset) as *const MIB_IFROW) };
            // Skip software loopback (dwType == 24) if zero traffic, or show active ethernet/wifi/loopback
            let dlen = (row.dwDescrLen as usize).min(row.bDescr.len());
            let descr = String::from_utf8_lossy(&row.bDescr[..dlen])
                .trim_matches('\0')
                .trim()
                .to_string();
            if descr.is_empty() || (row.dwInOctets == 0 && row.dwOutOctets == 0) {
                continue;
            }
            if !seen.insert(descr.clone()) {
                continue;
            }
            out.push(serde_json::json!({
                "name": descr,
                "rx_bytes": row.dwInOctets as u64,
                "tx_bytes": row.dwOutOctets as u64,
            }));
        }
        out
    }

    pub struct HostMetrics {
        pub cpu_usage: f64,
        pub mem_total_mb: u64,
        pub mem_used_mb: u64,
        pub mem_usage_pct: f64,
        pub disk_total_gb: f64,
        pub disk_used_gb: f64,
        pub disk_usage_pct: f64,
        pub os_uptime_secs: u64,
    }

    pub fn collect(drive_root: &std::path::Path) -> HostMetrics {
        let cpu_usage = collect_cpu_usage_pct();
        let mut mem_status = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            dwMemoryLoad: 0,
            ullTotalPhys: 0,
            ullAvailPhys: 0,
            ullTotalPageFile: 0,
            ullAvailPageFile: 0,
            ullTotalVirtual: 0,
            ullAvailVirtual: 0,
            ullAvailExtendedVirtual: 0,
        };
        let (mem_total_mb, mem_used_mb, mem_usage_pct) = unsafe {
            if GlobalMemoryStatusEx(&mut mem_status) != 0 && mem_status.ullTotalPhys > 0 {
                let total = mem_status.ullTotalPhys / (1024 * 1024);
                let avail = mem_status.ullAvailPhys / (1024 * 1024);
                let used = total.saturating_sub(avail);
                let pct = (used as f64 / total as f64) * 100.0;
                (total, used, pct)
            } else {
                (16384, 4096, 25.0)
            }
        };

        let root_str = drive_root
            .components()
            .next()
            .map(|c| format!("{}\\", c.as_os_str().to_string_lossy()))
            .unwrap_or_else(|| "C:\\".to_string());
        let wide: Vec<u16> = root_str.encode_utf16().chain(std::iter::once(0)).collect();
        let mut free_caller: u64 = 0;
        let mut total_bytes: u64 = 0;
        let mut free_total: u64 = 0;
        let (disk_total_gb, disk_used_gb, disk_usage_pct) = unsafe {
            if GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut free_caller,
                &mut total_bytes,
                &mut free_total,
            ) != 0
                && total_bytes > 0
            {
                let gb = 1024.0 * 1024.0 * 1024.0;
                let total_gb = total_bytes as f64 / gb;
                let used_gb = total_bytes.saturating_sub(free_total) as f64 / gb;
                let pct = (used_gb / total_gb) * 100.0;
                (total_gb, used_gb, pct)
            } else {
                (256.0, 64.0, 25.0)
            }
        };

        let os_uptime_secs = unsafe { GetTickCount64() / 1000 };
        HostMetrics {
            cpu_usage,
            mem_total_mb,
            mem_used_mb,
            mem_usage_pct,
            disk_total_gb,
            disk_used_gb,
            disk_usage_pct,
            os_uptime_secs,
        }
    }
}

pub(crate) async fn system_info_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let cpu_count = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    let hostname = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "localhost".into());
    let worker_count: usize = state
        .worker_processes
        .lock()
        .map(|w| w.values().map(|v| v.len()).sum())
        .unwrap_or(0);

    #[cfg(windows)]
    let (cpu_usage, mem_total_mb, mem_used_mb, mem_usage_pct, disk_total_gb, disk_used_gb, disk_usage_pct, uptime_secs, proc_total) = {
        let m = win_metrics::collect(&state.sites_dir);
        let total_procs = win_metrics::count_processes();
        (
            (m.cpu_usage * 10.0).round() / 10.0,
            m.mem_total_mb,
            m.mem_used_mb,
            m.mem_usage_pct,
            m.disk_total_gb,
            m.disk_used_gb,
            m.disk_usage_pct,
            m.os_uptime_secs.max(state.started_at.elapsed().as_secs()),
            total_procs.max(worker_count + 1),
        )
    };
    #[cfg(not(windows))]
    let (cpu_usage, mem_total_mb, mem_used_mb, mem_usage_pct, disk_total_gb, disk_used_gb, disk_usage_pct, uptime_secs, proc_total) = (
        0.0f64,
        16384u64,
        4096u64,
        25.0f64,
        256.0f64,
        64.0f64,
        25.0f64,
        state.started_at.elapsed().as_secs(),
        worker_count + 1,
    );

    Json(serde_json::json!({
        "cpu_count": cpu_count,
        "cpu_usage": cpu_usage,
        "cpu_model": "Windows Host CPU",
        "cpu_temp": null,
        "mem_total_mb": mem_total_mb,
        "mem_used_mb": mem_used_mb,
        "mem_usage_pct": mem_usage_pct,
        "swap_total_mb": 0,
        "swap_used_mb": 0,
        "disk_total_gb": disk_total_gb,
        "disk_used_gb": disk_used_gb,
        "disk_usage_pct": disk_usage_pct,
        "load_avg_1": 0.0,
        "load_avg_5": 0.0,
        "load_avg_15": 0.0,
        "uptime_secs": uptime_secs,
        "hostname": hostname,
        "os": "Windows",
        "kernel": std::env::consts::ARCH,
        "process_count": proc_total
    }))
}

pub(crate) async fn metrics_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    #[cfg(windows)]
    {
        let m = win_metrics::collect(&state.sites_dir);
        Json(serde_json::json!({
            "cpu_percent": (m.cpu_usage * 10.0).round() / 10.0,
            "memory_mb": m.mem_used_mb,
            "disk_gb": (m.disk_used_gb * 10.0).round() / 10.0,
        }))
    }
    #[cfg(not(windows))]
    {
        let _ = state;
        Json(serde_json::json!({"cpu_percent": 0.0, "memory_mb": 0, "disk_gb": 0.0}))
    }
}

pub(crate) async fn system_processes_handler() -> Json<serde_json::Value> {
    #[cfg(windows)]
    {
        let (procs, _total) = tokio::task::spawn_blocking(|| win_metrics::list_processes(20))
            .await
            .unwrap_or_default();
        Json(serde_json::Value::Array(procs))
    }
    #[cfg(not(windows))]
    {
        Json(serde_json::json!([]))
    }
}

pub(crate) async fn system_network_handler() -> Json<serde_json::Value> {
    #[cfg(windows)]
    {
        let ifaces = tokio::task::spawn_blocking(win_metrics::list_network)
            .await
            .unwrap_or_default();
        Json(serde_json::Value::Array(ifaces))
    }
    #[cfg(not(windows))]
    {
        Json(serde_json::json!([]))
    }
}

pub(crate) async fn desktop_redis_status_handler(State(state): State<Arc<AppState>>) -> Response {
    let st = state.clone();
    match tokio::task::spawn_blocking(move || crate::redis_service::redis_status(&st)).await {
        Ok(status) => Json(status).into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

pub(crate) async fn desktop_redis_start_handler(State(state): State<Arc<AppState>>) -> Response {
    match crate::redis_service::start_redis(&state).await {
        Ok(status) => {
            state.record_event(
                "redis_start",
                "service",
                "redis",
                "Local Redis Started",
                &format!("Redis listening on 127.0.0.1:{}", status.port.unwrap_or(6379)),
                "success",
            );
            Json(status).into_response()
        }
        Err(e) => json_err(StatusCode::BAD_GATEWAY, e),
    }
}

pub(crate) async fn desktop_redis_stop_handler(State(state): State<Arc<AppState>>) -> Response {
    let stopped = crate::redis_service::stop_redis(&state);
    if stopped {
        state.record_event(
            "redis_stop",
            "service",
            "redis",
            "Local Redis Stopped",
            "Stopped local Redis service",
            "info",
        );
    }
    let status = crate::redis_service::redis_status(&state);
    Json(serde_json::json!({ "ok": true, "stopped": stopped, "status": status })).into_response()
}

pub(crate) async fn desktop_redis_flush_handler(State(state): State<Arc<AppState>>) -> Response {
    let st = state.clone();
    match tokio::task::spawn_blocking(move || crate::redis_service::flush_redis(&st)).await {
        Ok(Ok(())) => {
            state.record_event(
                "redis_flush",
                "service",
                "redis",
                "Local Redis Flushed",
                "Cleared all keys in local Redis (FLUSHALL)",
                "info",
            );
            Json(serde_json::json!({ "ok": true })).into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

#[cfg(test)]
mod tests {
    use super::compute_process_cpu_pct;
    use std::time::{Duration, Instant};

    #[test]
    fn test_compute_process_cpu_pct() {
        let t0 = Instant::now();
        let t1 = t0 + Duration::from_secs(2);

        // First sample returns 0.0
        assert_eq!(compute_process_cpu_pct(None, 5_000_000, t0, 4), 0.0);

        // Normal delta: 2.0s CPU across 4 CPUs over 2.0s elapsed => 25.0%
        let pct = compute_process_cpu_pct(Some((10_000_000, t0)), 30_000_000, t1, 4);
        assert!((pct - 25.0).abs() < 1e-9, "expected 25.0, got {pct}");

        // elapsed == 0 returns 0.0
        assert_eq!(compute_process_cpu_pct(Some((10_000_000, t0)), 20_000_000, t0, 4), 0.0);

        // cur < prev returns 0.0
        assert_eq!(compute_process_cpu_pct(Some((20_000_000, t0)), 10_000_000, t1, 4), 0.0);

        // Clamped to 100.0 when ticks exceed elapsed * num_cpus
        let clamped = compute_process_cpu_pct(Some((0, t0)), 100_000_000, t1, 2);
        assert_eq!(clamped, 100.0);
    }
}


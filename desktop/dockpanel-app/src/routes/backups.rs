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

pub(crate) async fn list_backups_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let sid = site.id.clone();
    let dom = site.domain.clone();
    let sites_dir = state.get_default_sites_dir();
    let entries = tokio::task::spawn_blocking(move || backups::list_site_backups_for(&sites_dir, &sid, &dom))
        .await
        .unwrap_or_default();
    Json(entries).into_response()
}

pub(crate) async fn create_backup_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    let backup_id = uuid::Uuid::new_v4().to_string();
    let domain = site.domain.clone();
    state.push_php_install_step(
        &backup_id,
        serde_json::json!({
            "step": "prepare",
            "label": format!("Preparing ZIP archive for {}...", domain),
            "status": "in_progress"
        }),
        false,
    );

    let state_bg = state.clone();
    let bid_bg = backup_id.clone();
    tokio::task::spawn_blocking(move || {
        state_bg.push_php_install_step(
            &bid_bg,
            serde_json::json!({
                "step": "archive",
                "label": format!("Exporting attached databases & compressing {}...", site_dir.display()),
                "status": "in_progress"
            }),
            false,
        );
        let mariadb_port = state_bg.get_mariadb_port();
        let sites_dir = state_bg.get_default_sites_dir();
        let keep_count: usize = state_bg
            .get_settings()
            .get("backup_retention_count")
            .and_then(|v| v.trim().parse::<usize>().ok())
            .unwrap_or(backups::DEFAULT_BACKUP_RETENTION_COUNT);
        match backups::create_archive_for_sites_dir(&sites_dir, &site_dir, &domain, mariadb_port, keep_count) {
            Ok((entry, _)) => {
                state_bg.record_event(
                    "create_backup",
                    "backup",
                    &domain,
                    "Backup Created",
                    &format!("Created {} ({} KB)", entry.filename, entry.size_bytes / 1024),
                    "success",
                );
                state_bg.push_php_install_step(
                    &bid_bg,
                    serde_json::json!({
                        "step": "complete",
                        "label": format!("Backup complete: {}", entry.filename),
                        "status": "done"
                    }),
                    true,
                );
            }
            Err(e) => {
                state_bg.record_event(
                    "create_backup_error",
                    "backup",
                    &domain,
                    "Backup Failed",
                    &e,
                    "critical",
                );
                state_bg.push_php_install_step(
                    &bid_bg,
                    serde_json::json!({
                        "step": "complete",
                        "label": format!("Backup failed: {}", e),
                        "status": "error"
                    }),
                    true,
                );
            }
        }
    });

    (
        StatusCode::ACCEPTED,
        Json(serde_json::json!({ "ok": true, "backup_id": backup_id })),
    )
        .into_response()
}

pub(crate) async fn restore_backup_handler(
    State(state): State<Arc<AppState>>,
    Path((id, bid)): Path<(String, String)>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let archive_path = match backups::resolve_backup_file_for(&state.get_default_sites_dir(), &site.domain, &bid) {
        Ok(p) => p,
        Err(e) => return json_err(StatusCode::NOT_FOUND, e),
    };
    let site_dir = state.site_dir(&site);
    let restore_id = uuid::Uuid::new_v4().to_string();
    let domain = site.domain.clone();
    state.push_php_install_step(
        &restore_id,
        serde_json::json!({
            "step": "prepare",
            "label": format!("Restoring backup {} to {}...", bid, domain),
            "status": "in_progress"
        }),
        false,
    );

    let state_bg = state.clone();
    let rid_bg = restore_id.clone();
    tokio::task::spawn_blocking(move || {
        let mariadb_port = state_bg
            .get_mariadb_port()
            .or_else(|| state_bg.start_mariadb().ok());
        match backups::restore_archive_with_db(&site_dir, &archive_path, mariadb_port) {
            Ok(()) => {
                state_bg.record_event(
                    "restore_backup",
                    "backup",
                    &domain,
                    "Backup Restored",
                    &format!("Restored {} from archive {}", domain, bid),
                    "success",
                );
                state_bg.push_php_install_step(
                    &rid_bg,
                    serde_json::json!({
                        "step": "complete",
                        "label": format!("Restore completed for {}", domain),
                        "status": "done"
                    }),
                    true,
                );
            }
            Err(e) => {
                state_bg.record_event(
                    "restore_backup_error",
                    "backup",
                    &domain,
                    "Restore Failed",
                    &e,
                    "critical",
                );
                state_bg.push_php_install_step(
                    &rid_bg,
                    serde_json::json!({
                        "step": "complete",
                        "label": format!("Restore failed: {}", e),
                        "status": "error"
                    }),
                    true,
                );
            }
        }
    });

    (
        StatusCode::ACCEPTED,
        Json(serde_json::json!({ "ok": true, "restore_id": restore_id })),
    )
        .into_response()
}

pub(crate) async fn download_backup_handler(
    State(state): State<Arc<AppState>>,
    Path((id, bid)): Path<(String, String)>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let archive_path = match backups::resolve_backup_file_for(&state.get_default_sites_dir(), &site.domain, &bid) {
        Ok(p) => p,
        Err(e) => return json_err(StatusCode::NOT_FOUND, e),
    };
    let meta = match tokio::fs::metadata(&archive_path).await {
        Ok(m) if m.is_file() => m,
        _ => return json_err(StatusCode::NOT_FOUND, "Backup file missing"),
    };
    let file = match tokio::fs::File::open(&archive_path).await {
        Ok(f) => f,
        Err(e) => {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
        }
    };
    let fname = archive_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("backup.zip");
    let stream = tokio_util::io::ReaderStream::with_capacity(file, 64 * 1024);
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/zip")
        .header(header::CONTENT_LENGTH, meta.len())
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{}\"", fname),
        )
        .body(axum::body::Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

pub(crate) async fn delete_backup_handler(
    State(state): State<Arc<AppState>>,
    Path((id, bid)): Path<(String, String)>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let archive_path = match backups::resolve_backup_file_for(&state.get_default_sites_dir(), &site.domain, &bid) {
        Ok(p) => p,
        Err(e) => return json_err(StatusCode::NOT_FOUND, e),
    };
    match std::fs::remove_file(&archive_path) {
        Ok(()) => {
            backups::remove_backup_sidecar(&archive_path);
            state.record_event(
                "delete_backup",
                "backup",
                &site.domain,
                "Backup Deleted",
                &format!("Deleted backup {} for {}", bid, site.domain),
                "info",
            );
            Json(serde_json::json!({"ok": true})).into_response()
        }
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}


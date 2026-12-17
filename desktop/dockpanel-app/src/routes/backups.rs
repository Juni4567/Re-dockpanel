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
                state_bg.invalidate_health_summary_cache(&domain);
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
                state_bg.invalidate_health_summary_cache(&domain);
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
            state.invalidate_health_summary_cache(&site.id);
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

pub(crate) fn s3_schedule_flags(cfg: &crate::backup_scheduler::S3BackupConfig) -> (bool, bool) {
    let has_secret = cfg.has_secret || !cfg.secret_access_key.trim().is_empty();
    let configured = cfg.enabled
        && !cfg.endpoint.trim().is_empty()
        && !cfg.bucket.trim().is_empty()
        && !cfg.access_key_id.trim().is_empty()
        && has_secret;
    let auto_upload = configured && cfg.auto_upload;
    (configured, auto_upload)
}

pub(crate) fn build_schedule_payload(
    site: &state::LocalSite,
    retention_count: usize,
    s3_configured: bool,
    s3_auto_upload: bool,
) -> serde_json::Value {
    let enabled = !site.backup_schedule.eq_ignore_ascii_case("off");
    serde_json::json!({
        "id": site.id,
        "schedule": site.backup_schedule,
        "enabled": enabled,
        "retention_count": retention_count,
        "s3_configured": s3_configured,
        "s3_auto_upload": s3_auto_upload,
        "last_run": site.last_scheduled_backup_at,
        "last_status": if site.last_scheduled_backup_at.is_some() { Some("success") } else { None::<&str> },
    })
}

pub(crate) async fn site_backup_schedule_get_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let keep = state
        .get_settings()
        .get("backup_retention_count")
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(backups::DEFAULT_BACKUP_RETENTION_COUNT);
    let s3_cfg = crate::backup_scheduler::load_s3_config(&state, false);
    let (s3_configured, s3_auto_upload) = s3_schedule_flags(&s3_cfg);
    Json(build_schedule_payload(&site, keep, s3_configured, s3_auto_upload)).into_response()
}

pub(crate) async fn site_backup_schedule_put_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let enabled = payload.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
    let raw_sched = if !enabled {
        "off"
    } else {
        payload.get("schedule").and_then(|v| v.as_str()).unwrap_or("off")
    };
    match state.set_site_backup_schedule(&id, raw_sched) {
        Ok(site) => Json(serde_json::json!({
            "ok": true,
            "schedule": site.backup_schedule,
            "enabled": site.backup_schedule != "off",
        }))
        .into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn site_backup_schedule_delete_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    match state.set_site_backup_schedule(&id, "off") {
        Ok(_) => Json(serde_json::json!({ "ok": true })).into_response(),
        Err(e) => json_err(StatusCode::NOT_FOUND, e),
    }
}

pub(crate) async fn desktop_s3_config_get_handler(State(state): State<Arc<AppState>>) -> Response {
    Json(crate::backup_scheduler::load_s3_config(&state, false)).into_response()
}

pub(crate) async fn desktop_s3_config_put_handler(
    State(state): State<Arc<AppState>>,
    Json(cfg): Json<crate::backup_scheduler::S3BackupConfig>,
) -> Response {
    match crate::backup_scheduler::save_s3_config(&state, &cfg) {
        Ok(saved) => Json(saved).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn desktop_s3_test_handler(
    State(state): State<Arc<AppState>>,
    payload: Option<Json<crate::backup_scheduler::S3BackupConfig>>,
) -> Response {
    let mut cfg = payload
        .map(|Json(c)| c)
        .unwrap_or_else(|| crate::backup_scheduler::load_s3_config(&state, true));
    if cfg.secret_access_key.trim().is_empty() {
        cfg.secret_access_key = crate::backup_scheduler::load_s3_config(&state, true).secret_access_key;
    }
    match crate::backup_scheduler::test_s3_connection(&cfg).await {
        Ok(msg) => Json(serde_json::json!({ "ok": true, "message": msg })).into_response(),
        Err(e) => json_err(StatusCode::BAD_GATEWAY, e),
    }
}

pub(crate) async fn site_backup_upload_s3_handler(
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
    let cfg = crate::backup_scheduler::load_s3_config(&state, true);
    match crate::backup_scheduler::upload_backup_to_s3(&cfg, &site.domain, &archive_path).await {
        Ok(key) => {
            state.record_event(
                "s3_backup_upload",
                "backup",
                &site.domain,
                "Uploaded Backup to S3/R2",
                &format!("Uploaded {} to s3://{}/{}", bid, cfg.bucket, key),
                "success",
            );
            Json(serde_json::json!({ "ok": true, "key": key, "bucket": cfg.bucket })).into_response()
        }
        Err(e) => json_err(StatusCode::BAD_GATEWAY, e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_site() -> state::LocalSite {
        state::LocalSite {
            id: "s1".to_string(),
            domain: "demo.local".to_string(),
            runtime: "php".to_string(),
            php_version: "8.4".to_string(),
            document_root: "C:\\sites\\demo.local".to_string(),
            status: "active".to_string(),
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
            ssl_enabled: true,
            php_preset: Some("wordpress".to_string()),
            enabled: true,
            max_upload_mb: 64,
            php_memory_mb: 256,
            php_max_workers: 4,
            app_command: None,
            proxy_port: None,
            aliases: vec![],
            redirects: vec![],
            xdebug_mode: "off".to_string(),
            xdebug_port: 9003,
            background_processes: vec![],
            local_cron_enabled: false,
            staging_safe_mode: false,
            multisite_mode: None,
            backup_schedule: "daily".to_string(),
            last_scheduled_backup_at: Some("2026-12-16T02:00:00Z".to_string()),
        }
    }

    #[test]
    fn test_schedule_response_includes_s3_flags() {
        let site = sample_site();
        let default_cfg = crate::backup_scheduler::S3BackupConfig::default();
        let (def_configured, def_auto) = s3_schedule_flags(&default_cfg);
        assert!(!def_configured);
        assert!(!def_auto);

        let default_payload = build_schedule_payload(&site, 5, def_configured, def_auto);
        assert_eq!(default_payload["id"], "s1");
        assert_eq!(default_payload["schedule"], "daily");
        assert_eq!(default_payload["enabled"], true);
        assert_eq!(default_payload["retention_count"], 5);
        assert_eq!(default_payload["s3_configured"], false);
        assert_eq!(default_payload["s3_auto_upload"], false);
        assert_eq!(default_payload["last_run"], "2026-12-16T02:00:00Z");
        assert_eq!(default_payload["last_status"], "success");

        let configured_cfg = crate::backup_scheduler::S3BackupConfig {
            enabled: true,
            auto_upload: true,
            endpoint: "https://acct.r2.cloudflarestorage.com".to_string(),
            region: "auto".to_string(),
            bucket: "my-backups".to_string(),
            prefix: "dockpanel-desktop".to_string(),
            access_key_id: "AKIAEXAMPLE".to_string(),
            secret_access_key: String::new(),
            has_secret: true,
        };
        let (s3_configured, s3_auto_upload) = s3_schedule_flags(&configured_cfg);
        assert!(s3_configured);
        assert!(s3_auto_upload);

        let payload = build_schedule_payload(&site, 7, s3_configured, s3_auto_upload);
        assert_eq!(payload["s3_configured"], true);
        assert_eq!(payload["s3_auto_upload"], true);
        assert_eq!(payload["retention_count"], 7);

        let manual_only_cfg = crate::backup_scheduler::S3BackupConfig {
            auto_upload: false,
            ..configured_cfg
        };
        let (manual_configured, manual_auto) = s3_schedule_flags(&manual_only_cfg);
        assert!(manual_configured);
        assert!(!manual_auto);
        let manual_payload = build_schedule_payload(&site, 5, manual_configured, manual_auto);
        assert_eq!(manual_payload["s3_configured"], true);
        assert_eq!(manual_payload["s3_auto_upload"], false);
    }
}


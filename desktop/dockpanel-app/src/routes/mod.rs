#![allow(unused_imports)]
mod backups;
mod databases;
mod desktop;
mod files;
mod mail;
mod sites;
mod system;
mod wordpress;

pub(crate) use backups::*;
pub(crate) use databases::*;
pub(crate) use desktop::*;
pub(crate) use files::*;
pub(crate) use mail::*;
pub(crate) use sites::*;
pub(crate) use system::*;
pub(crate) use wordpress::*;

use crate::{
    cleanup, downloads, frameworks, git_repo, hosts_manager, live_sync, logging,
    mail_catcher, mariadb, router, ssl, state, tray, updater,
};
use crate::state::AppState;
use axum::{
    extract::{Path, Query, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
    Json, Router,
};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Debug)]
pub(crate) struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn new(status: StatusCode, message: impl std::fmt::Display) -> Self {
        Self {
            status,
            message: message.to_string(),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(serde_json::json!({ "error": self.message })),
        )
            .into_response()
    }
}

pub(crate) fn json_err(status: StatusCode, message: impl std::fmt::Display) -> Response {
    ApiError::new(status, message).into_response()
}

pub(crate) fn resolve_desktop_path(raw: &str) -> String {
    if raw.contains("dockpanel-desktop") {
        if let Some(domain) = raw.split('\\').filter(|s| !s.is_empty()).last() {
            if let Some(user_profile) = std::env::var_os("USERPROFILE") {
                let native_dir = PathBuf::from(user_profile)
                    .join("DockPanel")
                    .join("sites")
                    .join(domain);
                if native_dir.exists() {
                    return native_dir.to_string_lossy().to_string();
                }
            }
        }
    }
    raw.to_string()
}


pub fn build_api_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route(
            "/auth/setup-status",
            get(|| async { Json(serde_json::json!({"needs_setup": false})) }),
        )
        .route(
            "/auth/me",
            get(|| async {
                Json(serde_json::json!({
                    "id": "00000000-0000-0000-0000-000000000001",
                    "email": "local@dockpanel.desktop",
                    "role": "admin"
                }))
            }),
        )
        .route(
            "/auth/desktop-bootstrap",
            post(|| async {
                Json(serde_json::json!({
                    "token": "desktop-local-token",
                    "user": {
                        "id": "00000000-0000-0000-0000-000000000001",
                        "email": "local@dockpanel.desktop",
                        "role": "admin"
                    }
                }))
            }),
        )
        .route(
            "/auth/2fa/status",
            get(|| async { Json(serde_json::json!({"enabled": false})) }),
        )
        .route(
            "/auth/passkeys",
            get(|| async { Json(serde_json::json!({"passkeys": []})) }),
        )
        .route(
            "/auth/sessions",
            get(|| async { Json(serde_json::json!([])) }),
        )
        .route(
            "/branding",
            get({
                let s = state.clone();
                move || async move {
                    let cfg = s.get_settings();
                    let panel_name = cfg
                        .get("panel_name")
                        .cloned()
                        .unwrap_or_else(|| "DockPanel Desktop".to_string());
                    let logo_url = cfg.get("logo_url").cloned().unwrap_or_default();
                    let accent_color = cfg.get("accent_color").cloned().unwrap_or_default();
                    let hide_branding = cfg.get("hide_branding").map(|v| v == "true").unwrap_or(false);
                    Json(serde_json::json!({
                        "panel_name": panel_name,
                        "logo_url": logo_url,
                        "accent_color": accent_color,
                        "hide_branding": hide_branding,
                        "oauth_providers": []
                    }))
                }
            }),
        )
        .route(
            "/servers",
            get(|| async {
                Json(serde_json::json!([{
                    "id": "local",
                    "name": "Local Desktop",
                    "ip_address": "127.0.0.1",
                    "agent_url": null,
                    "status": "online",
                    "is_local": true,
                    "os_info": "Windows",
                    "cpu_cores": 8,
                    "ram_mb": 16384,
                    "disk_gb": 512,
                    "agent_version": env!("CARGO_PKG_VERSION"),
                    "cpu_usage": 5.0,
                    "mem_used_mb": 2048,
                    "uptime_secs": 3600,
                    "last_seen_at": "2026-11-24T00:00:00Z",
                    "cert_fingerprint": null,
                    "created_at": "2026-11-24T00:00:00Z"
                }]))
            }),
        )
        .route("/sites", get(list_sites_handler).post(create_site_handler))
        .route("/sites/thumbnail", get(site_thumbnail_handler))
        .route("/admin/sites", get(list_sites_handler))
        .route(
            "/sites/{id}",
            get(get_site_handler).delete(delete_site_handler),
        )
        .route("/sites/{id}/start", post(start_site_handler))
        .route("/sites/{id}/stop", post(stop_site_handler))
        .route("/sites/{id}/php", put(switch_site_php_handler))
        .route("/sites/{id}/runtime", put(switch_site_runtime_handler))
        .route("/sites/{id}/app/status", get(site_app_status_handler))
        .route("/sites/{id}/app/restart", post(site_app_restart_handler))
        .route("/sites/{id}/app/logs", get(site_app_logs_handler))
        .route("/sites/{id}/provision-log", get(site_provision_log_handler))
        .route("/sites/{id}/health", get(site_health_handler))
        .route("/sites/{id}/health-summary", get(site_health_summary_handler))
        .route("/sites/{id}/settings-score", get(site_settings_score_handler))
        .route("/sites/{id}/settings-score/fix", post(site_settings_score_fix_handler))
        .route("/sites/{id}/toggle", put(toggle_site_handler))
        .route("/sites/{id}/domain", put(rename_site_handler))
        .route("/sites/{id}/clone-preview", get(clone_site_preview_handler))
        .route("/sites/{id}/clone", post(clone_site_handler))
        .route("/sites/{id}/limits", put(update_site_limits_handler))
        .route("/sites/{id}/env", get(site_env_get_handler).put(site_env_put_handler))
        .route("/sites/{id}/staging", get(|| async { Json(serde_json::json!({"exists": false})) }))
        .route(
            "/sites/{id}/redirects",
            get(site_redirects_get_handler).post(site_redirects_add_handler),
        )
        .route(
            "/sites/{id}/redirects/remove",
            post(site_redirects_remove_handler),
        )
        .route(
            "/sites/{id}/aliases",
            get(site_aliases_get_handler).post(site_aliases_add_handler),
        )
        .route(
            "/sites/{id}/aliases/remove",
            post(site_aliases_remove_handler),
        )
        .route(
            "/sites/{id}/password-protect",
            get(site_pass_protect_get_handler).post(site_pass_protect_add_handler),
        )
        .route(
            "/sites/{id}/password-protect/remove",
            post(site_pass_protect_remove_handler),
        )
        .route("/sites/{id}/stats", get(site_stats_handler))
        .route("/sites/{id}/bandwidth-usage", get(site_bandwidth_handler))
        .route(
            "/sites/{id}/access-logs",
            get(|State(s): State<Arc<AppState>>, Path(id): Path<String>, Query(q): Query<LogQueryParams>| async move {
                let lt = q.log_type.as_deref().unwrap_or("access");
                let limit = q.lines.or(q.max).unwrap_or(200);
                site_log_text_handler(s, id, lt, limit).await
            }),
        )
        .route(
            "/sites/{id}/php-errors",
            get(|State(s): State<Arc<AppState>>, Path(id): Path<String>, Query(q): Query<LogQueryParams>| async move {
                let limit = q.lines.or(q.max).unwrap_or(200);
                site_log_text_handler(s, id, "php", limit).await
            }),
        )
        .route("/sites/{id}/logs", get(site_logs_read_handler))
        .route("/sites/{id}/logs/search", get(site_logs_read_handler))
        .route("/sites/{id}/logs/stream", get(site_logs_stream_handler))
        .route("/sites/{id}/ssl", get(site_ssl_get_handler))
        .route("/sites/{id}/ssl/provision", post(site_ssl_provision_handler))
        .route("/sites/{id}/ssl/renew", post(site_ssl_renew_handler))
        .route("/sites/{id}/crons", get(|| async { Json(serde_json::json!([])) }))
        .route("/sites/{id}/crons/local", get(site_local_cron_list_handler))
        .route("/sites/{id}/crons/local/run", post(site_local_cron_run_handler))
        .route("/sites/{id}/crons/local/toggle", put(site_local_cron_toggle_handler))
        .route("/sites/{id}/staging-safe-mode", put(site_staging_safe_mode_handler))
        .route(
            "/sites/{id}/multisite",
            get(site_multisite_get_handler).put(site_multisite_put_handler),
        )
        .route(
            "/sites/{id}/multisite/sync-hosts",
            post(site_multisite_sync_hosts_handler),
        )
        .route(
            "/sites/{id}/processes",
            get(site_processes_list_handler).post(site_processes_add_handler),
        )
        .route(
            "/sites/{id}/processes/{pid}",
            delete(site_processes_delete_handler),
        )
        .route(
            "/sites/{id}/processes/{pid}/start",
            post(site_processes_start_handler),
        )
        .route(
            "/sites/{id}/processes/{pid}/stop",
            post(site_processes_stop_handler),
        )
        .route(
            "/sites/{id}/processes/{pid}/logs",
            get(site_processes_logs_handler),
        )
        .route(
            "/sites/{id}/backups",
            get(list_backups_handler).post(create_backup_handler),
        )
        .route(
            "/sites/{id}/backups/{bid}/restore",
            post(restore_backup_handler),
        )
        .route(
            "/sites/{id}/backups/{bid}/download",
            get(download_backup_handler),
        )
        .route(
            "/sites/{id}/backups/{bid}/upload-s3",
            post(site_backup_upload_s3_handler),
        )
        .route("/sites/{id}/backups/{bid}", delete(delete_backup_handler))
        .route("/backup-destinations/selectable", get(|| async { Json(serde_json::json!([])) }))
        .route(
            "/sites/{id}/backup-schedule",
            get(site_backup_schedule_get_handler)
                .put(site_backup_schedule_put_handler)
                .delete(site_backup_schedule_delete_handler),
        )
        .route(
            "/sites/{id}/backups/schedule",
            put(site_backup_schedule_put_handler),
        )
        .route(
            "/desktop/backups/s3-config",
            get(desktop_s3_config_get_handler).put(desktop_s3_config_put_handler),
        )
        .route(
            "/desktop/backups/s3-test",
            post(desktop_s3_test_handler),
        )
        .route("/sites/{id}/files", get(files_list_handler).delete(files_delete_handler))
        .route("/sites/{id}/files/tree", get(files_tree_handler))
        .route("/sites/{id}/files/read", get(files_read_handler))
        .route("/sites/{id}/files/write", put(files_write_handler))
        .route(
            "/sites/{id}/files/upload",
            post(files_upload_handler)
                .layer(axum::extract::DefaultBodyLimit::max(150 * 1024 * 1024)),
        )
        .route("/sites/{id}/files/create", post(files_create_handler))
        .route("/sites/{id}/files/rename", post(files_rename_handler))
        .route("/sites/{id}/files/delete-batch", post(files_delete_batch_handler))
        .route("/sites/{id}/files/download", get(files_download_handler))
        .route(
            "/sites/{id}/files/copy",
            post(|State(s): State<Arc<AppState>>, Path(id): Path<String>, Json(p): Json<serde_json::Value>| async move {
                files_copy_or_move_handler(s, id, p, false).await
            }),
        )
        .route(
            "/sites/{id}/files/move",
            post(|State(s): State<Arc<AppState>>, Path(id): Path<String>, Json(p): Json<serde_json::Value>| async move {
                files_copy_or_move_handler(s, id, p, true).await
            }),
        )
        .route("/sites/{id}/files/compress", post(files_compress_handler))
        .route("/sites/{id}/files/extract", post(files_extract_handler))
        .route("/wordpress/sites", get(wordpress_sites_handler))
        .route("/sites/{id}/wordpress", get(get_wordpress_info_handler))
        .route("/sites/{id}/wordpress/info", get(get_wordpress_info_handler))
        .route("/sites/{id}/wordpress/install", post(install_wordpress_handler))
        .route(
            "/sites/{id}/wordpress/reinstall-core",
            post(reinstall_wordpress_core_handler),
        )
        .route(
            "/sites/{id}/wordpress/plugins",
            get(wordpress_plugins_handler),
        )
        .route(
            "/sites/{id}/wordpress/themes",
            get(wordpress_themes_handler),
        )
        .route(
            "/sites/{id}/wordpress/db-info",
            get(wordpress_db_info_handler),
        )
        .route(
            "/sites/{id}/wordpress/features-status",
            get(wordpress_features_status_handler),
        )
        .route(
            "/sites/{id}/wordpress/toggle-feature",
            post(wordpress_toggle_feature_handler),
        )
        .route(
            "/sites/{id}/wordpress/maintenance",
            post(wordpress_maintenance_handler),
        )
        .route(
            "/sites/{id}/wordpress/setup",
            post(wordpress_setup_handler),
        )
        .route(
            "/sites/{id}/wordpress/clear-cache",
            post(wordpress_clear_cache_handler),
        )
        .route("/wordpress/bulk-update", post(wordpress_bulk_update_handler))
        .route("/wordpress/scan-all", post(wordpress_scan_all_handler))
        .route("/wordpress/wporg-search", get(wordpress_wporg_search_handler))
        .route("/wordpress/wporg-versions", get(wordpress_wporg_versions_handler))
        .route(
            "/sites/{id}/wordpress/vuln-scan",
            post(wordpress_vuln_scan_handler),
        )
        .route(
            "/sites/{id}/wordpress/mitigate-vulns",
            post(wordpress_mitigate_vulns_handler),
        )
        .route(
            "/sites/{id}/wordpress/search-replace",
            post(wordpress_search_replace_handler),
        )
        .route(
            "/sites/{id}/wordpress/change-db-password",
            post(wordpress_change_db_password_handler),
        )
        .route(
            "/sites/{id}/wordpress/sso-login",
            post(wordpress_sso_login_handler),
        )
        .route(
            "/sites/{id}/wordpress/debug-log",
            get(wordpress_get_debug_log_handler).delete(wordpress_clear_debug_log_handler),
        )
        .route(
            "/sites/{id}/wordpress/security-check",
            get(wordpress_security_check_handler),
        )
        .route(
            "/sites/{id}/wordpress/hardening-history",
            get(wordpress_hardening_history_handler),
        )
        .route(
            "/sites/{id}/wordpress/reset-admin-password",
            post(wordpress_reset_admin_password_handler),
        )
        .route(
            "/sites/{id}/wordpress/optimize-db",
            post(wordpress_optimize_db_handler),
        )
        .route(
            "/sites/{id}/wordpress/plugin/{action}",
            post(wordpress_plugin_action_handler),
        )
        .route(
            "/sites/{id}/wordpress/theme/{action}",
            post(wordpress_theme_action_handler),
        )
        .route(
            "/sites/{id}/wordpress/harden",
            post(wordpress_harden_handler),
        )
        .route(
            "/sites/{id}/wordpress/integrity",
            get(wordpress_integrity_handler).post(wordpress_integrity_handler),
        )
        .route(
            "/sites/{id}/wordpress/cli",
            post(wordpress_cli_handler),
        )
        .route(
            "/sites/{id}/wordpress/update/{target}",
            post(wordpress_update_handler),
        )
        .route(
            "/sites/{id}/wordpress/update-safe",
            post(wordpress_update_safe_handler),
        )
        .route("/desktop/open-folder", post(desktop_open_folder_handler))
        .route("/desktop/open-vscode", post(desktop_open_vscode_handler))
        .route("/desktop/open-url", post(desktop_open_url_handler))
        .route(
            "/desktop/agent/diagnose-request",
            post(desktop_agent_diagnose_request_handler),
        )
        .route(
            "/desktop/agent/safe-checkpoint",
            post(desktop_agent_safe_checkpoint_handler),
        )
        .route(
            "/desktop/agent/safe-rollback",
            post(desktop_agent_safe_rollback_handler),
        )
        .route("/desktop/pick-folder", post(desktop_pick_folder_handler))
        .route("/desktop/inspect-folder", post(desktop_inspect_folder_handler))
        .route("/desktop/discover-folders", get(desktop_discover_folders_handler))
        .route("/desktop/scan-db-files", post(desktop_scan_db_files_handler))
        .route("/desktop/storage-summary", get(desktop_storage_summary_handler))
        .route("/desktop/php-versions/{version}", delete(desktop_uninstall_php_handler))
        .route("/desktop/migrate-db-storage", post(desktop_migrate_db_storage_handler))
        .route("/desktop/sleep-workers", post(desktop_sleep_workers_handler))
        .route("/desktop/clear-cache", post(desktop_clear_cache_handler))
        .route(
            "/desktop/blueprints",
            get(desktop_list_blueprints_handler).post(desktop_create_blueprint_handler),
        )
        .route(
            "/desktop/blueprints/{id}",
            delete(desktop_delete_blueprint_handler),
        )
        .route(
            "/desktop/blueprints/{id}/provision",
            post(desktop_provision_blueprint_handler),
        )
        .route(
            "/sites/{id}/wordpress/import-database",
            post(wordpress_import_database_handler)
                .layer(axum::extract::DefaultBodyLimit::max(1024 * 1024 * 1024)),
        )
        .route(
            "/sites/{id}/database/import",
            post(site_import_database_handler)
                .layer(axum::extract::DefaultBodyLimit::max(1024 * 1024 * 1024)),
        )
        .route("/sites/{id}/git/status", get(site_git_status_handler))
        .route("/sites/{id}/git/init", post(site_git_init_handler))
        .route("/sites/{id}/git/connect", post(site_git_connect_handler))
        .route("/sites/{id}/git/pull", post(site_git_pull_handler))
        .route("/sites/{id}/git/commit-push", post(site_git_commit_push_handler))
        .route("/sites/{id}/git/disconnect", post(site_git_disconnect_handler))
        .route("/sites/{id}/tunnel", get(site_tunnel_status_handler))
        .route("/sites/{id}/tunnel/start", post(site_tunnel_start_handler))
        .route("/sites/{id}/tunnel/stop", post(site_tunnel_stop_handler))
        .route(
            "/sites/{id}/xdebug",
            get(site_xdebug_get_handler).put(site_xdebug_put_handler),
        )
        .route(
            "/sites/{id}/xdebug/vscode-config",
            post(site_xdebug_vscode_config_handler),
        )
        .route(
            "/sites/{id}/wordpress/import-log/{job_id}",
            get(|State(s): State<Arc<AppState>>, Path((_id, job_id)): Path<(String, String)>| async move {
                php_install_log_handler(State(s), Path(job_id)).await
            }),
        )
        .route("/desktop/mail/status", get(desktop_mail_status_handler))
        .route(
            "/desktop/mail/messages",
            get(desktop_mail_list_handler).delete(desktop_mail_clear_handler),
        )
        .route("/desktop/mail/messages/read-all", post(desktop_mail_read_all_handler))
        .route(
            "/desktop/mail/messages/{id}",
            get(desktop_mail_get_handler).delete(desktop_mail_delete_handler),
        )
        .route("/desktop/mail/messages/{id}/read", post(desktop_mail_mark_read_handler))
        .route("/desktop/mail/test", post(desktop_mail_test_handler))
        .route("/desktop/redis/status", get(desktop_redis_status_handler))
        .route("/desktop/redis/start", post(desktop_redis_start_handler))
        .route("/desktop/redis/stop", post(desktop_redis_stop_handler))
        .route("/desktop/redis/flush", post(desktop_redis_flush_handler))
        .route("/system/ports/conflict", get(port_conflict_handler))
        .route("/system/ports/resolve", post(port_resolve_handler))
        .route("/sites/metrics-overview", get(metrics_overview_handler))
        .route(
            "/sites/{id}/sync/preflight",
            post(|State(s): State<Arc<AppState>>, Path(id): Path<String>, Json(req): Json<live_sync::PreflightCheckRequest>| async move {
                let local_domain = s.get_site(&id).map(|site| site.domain);
                Json(live_sync::check_preflight(&req, local_domain.as_deref()).await)
            }),
        )
        .route(
            "/sites/{id}/sync/diff",
            post(|State(s): State<Arc<AppState>>, Path(id): Path<String>, Json(req): Json<live_sync::SyncRequest>| async move {
                match live_sync::execute_diff(s, &id, &req).await {
                    Ok(report) => (StatusCode::OK, Json(serde_json::to_value(report).unwrap())).into_response(),
                    Err((code, msg)) => {
                        let st = StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_GATEWAY);
                        json_err(st, msg)
                    }
                }
            }),
        )
        .route(
            "/sites/{id}/sync/push",
            post(|State(s): State<Arc<AppState>>, Path(id): Path<String>, Json(req): Json<live_sync::SyncRequest>| async move {
                match live_sync::execute_push(s, &id, &req).await {
                    Ok(resp) => (StatusCode::OK, Json(serde_json::to_value(resp).unwrap())).into_response(),
                    Err((code, msg)) => {
                        let st = StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_GATEWAY);
                        json_err(st, msg)
                    }
                }
            }),
        )
        .route(
            "/sites/{id}/sync/pull",
            post(|State(s): State<Arc<AppState>>, Path(id): Path<String>, Json(req): Json<live_sync::SyncRequest>| async move {
                match live_sync::execute_pull(s, &id, &req).await {
                    Ok(resp) => (StatusCode::OK, Json(serde_json::to_value(resp).unwrap())).into_response(),
                    Err((code, msg)) => {
                        let st = StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_GATEWAY);
                        json_err(st, msg)
                    }
                }
            }),
        )
        .route(
            "/users",
            get(|| async {
                Json(serde_json::json!([{
                    "id": "00000000-0000-0000-0000-000000000001",
                    "email": "local@dockpanel.desktop",
                    "role": "admin"
                }]))
            }),
        )
        .route(
            "/alerts/summary",
            get(|| async { Json(serde_json::json!({"firing": 0, "open": 0})) }),
        )
        .route(
            "/incidents/summary",
            get(|| async { Json(serde_json::json!({"open": 0})) }),
        )
        .route(
            "/notifications/unread-count",
            get(notifications_unread_count_handler),
        )
        .route(
            "/notifications/summary",
            get(notifications_summary_handler),
        )
        .route(
            "/notifications/stream",
            get(notifications_stream_handler),
        )
        .route(
            "/notifications/read-all",
            post(notifications_read_all_handler),
        )
        .route(
            "/notifications/read",
            delete(notifications_delete_read_handler),
        )
        .route(
            "/notifications/{id}/read",
            post(notifications_read_one_handler),
        )
        .route(
            "/notifications/{id}",
            delete(notifications_delete_one_handler),
        )
        .route(
            "/notifications",
            get(notifications_list_handler),
        )
        .route("/php/versions", get(php_versions_handler))
        .route("/desktop/components/updates", get(desktop_components_updates_handler))
        .route("/desktop/components/{id}/update", post(desktop_component_update_apply_handler))
        .route("/php/install", post(php_install_handler))
        .route("/php/extensions/{version}", get(php_extensions_handler))
        .route("/php/extensions/install", post(php_extension_install_handler))
        .route("/php/extensions/disable", post(php_extension_disable_handler))
        .route("/services/install/{id}/log", get(php_install_log_handler))
        .route("/services/install-status", get(services_install_status_handler))
        .route("/agent/runtime", get(agent_runtime_handler))
        .route("/agent/shims/sync", post(agent_shims_sync_handler))
        .route("/mariadb/status", get(mariadb_status_handler))
        .route("/mariadb/install", post(mariadb_install_handler))
        .route("/mariadb/start", post(mariadb_start_handler))
        .route("/mariadb/stop", post(mariadb_stop_handler))
        .route(
            "/databases",
            get(list_databases_handler).post(create_database_handler),
        )
        .route("/databases/sizes", get(databases_sizes_handler))
        .route("/databases/maintenance/summary", get(databases_maintenance_summary_handler))
        .route("/databases/maintenance/cleanup", post(databases_maintenance_cleanup_handler))
        .route("/databases/{id}", delete(delete_database_handler))
        .route("/databases/{id}/health", get(database_health_handler))
        .route("/databases/{id}/analyze-bloat", get(database_analyze_bloat_handler))
        .route("/databases/{id}/optimize", post(database_optimize_handler))
        .route("/databases/{id}/prune", post(database_prune_handler))
        .route("/databases/{id}/credentials", get(database_credentials_handler))
        .route("/databases/{id}/schema-overview", get(database_schema_overview_handler))
        .route("/databases/{id}/tables", get(database_tables_handler))
        .route("/databases/{id}/tables/{table}", get(database_table_structure_handler))
        .route("/databases/{id}/indexes/{table}", get(database_table_indexes_handler))
        .route("/databases/{id}/query", post(database_query_handler))
        .route("/databases/{id}/dumps", get(database_list_dumps_handler))
        .route("/databases/{id}/dumps/{filename}", delete(database_delete_dump_handler))
        .route(
            "/databases/{id}/dumps/{filename}/download",
            get(database_download_dump_handler),
        )
        .route("/databases/{id}/export", post(database_export_handler))
        .route("/databases/{id}/upload-dump", post(database_upload_dump_handler))
        .route("/databases/{id}/import", post(database_import_dump_handler))
        .route(
            "/databases/{id}/reset-password",
            post(database_reset_password_handler),
        )
        .route(
            "/databases/{id}/adminer-session",
            post(database_adminer_session_handler),
        )
        .route("/stacks", get(|| async { Json(serde_json::json!([])) }))
        .route("/activity", get(activity_list_handler))
        .route("/system-logs", get(system_logs_handler))
        .route("/system-logs/count", get(system_logs_count_handler))
        .route("/logs", get(logs_read_handler))
        .route("/logs/search", get(logs_read_handler))
        .route("/logs/stats", get(logs_stats_handler))
        .route("/logs/sizes", get(logs_sizes_handler))
        .route("/logs/check-errors", post(logs_check_errors_handler))
        .route("/logs/truncate", post(logs_truncate_handler))
        .route("/client-logs", post(client_logs_handler))
        .route("/logs/docker", get(|| async { Json(serde_json::json!({ "containers": [] })) }))
        .route(
            "/settings",
            get(get_settings_handler).put(update_settings_handler),
        )
        .route("/settings/export", get(export_settings_handler))
        .route(
            "/settings/import",
            post(|State(s): State<Arc<AppState>>, Json(payload): Json<serde_json::Value>| async move {
                let obj = payload
                    .get("settings")
                    .and_then(|v| v.as_object())
                    .or_else(|| payload.as_object());
                let Some(map) = obj else {
                    return json_err(StatusCode::BAD_REQUEST, "Invalid config");
                };
                let mut updates = std::collections::HashMap::new();
                for (k, v) in map {
                    updates.insert(k.clone(), json_val_to_string(v));
                }
                s.update_settings(updates);
                Json(serde_json::json!({ "ok": true })).into_response()
            }),
        )
        .route("/apps/gpu-info", get(|| async { Json(serde_json::json!({ "gpus": [] })) }))
        .route("/dashboard/gpu-metrics-history", get(|| async { Json(serde_json::json!({ "points": [] })) }))
        .route("/settings/health", get(health_handler))
        .route("/health", get(health_handler))
        .route(
            "/settings/oauth-redirects",
            get(|| async {
                Json(serde_json::json!({
                    "base_url": "http://127.0.0.1",
                    "base_url_configured": false,
                    "redirect_uris": {}
                }))
            }),
        )
        .route(
            "/settings/recording-coverage",
            get(|| async { Json(serde_json::json!({ "lagging": [] })) }),
        )
        .route("/api-keys", get(|| async { Json(serde_json::json!([])) }))
        .route(
            "/security/panel-jail/status",
            get(|| async { Json(serde_json::json!({ "jailed": false })) }),
        )
        .route("/alert-rules", get(|| async { Json(serde_json::json!([])) }))
        .route("/escalation-policies", get(|| async { Json(serde_json::json!([])) }))
        .route("/metrics", get(metrics_handler))
        .route(
            "/system/status",
            get(|| async {
                Json(serde_json::json!({
                    "status": "running",
                    "mode": "desktop",
                    "os": "windows",
                    "version": env!("CARGO_PKG_VERSION")
                }))
            }),
        )
        .route("/system/info", get(system_info_handler))
        .route("/system/services-status", get(system_services_status_handler))
        .route("/system/processes", get(system_processes_handler))
        .route("/system/network", get(system_network_handler))
        .route("/telemetry/update-status", get(telemetry_update_status_handler))
        .route("/desktop/update/install", post(desktop_update_install_handler))
        .route(
            "/tls-certificates",
            get(|| async { Json(serde_json::json!([])) }),
        )
        .route(
            "/dashboard/intelligence",
            get({
                let s = state.clone();
                move || async move {
                    let sites = s.list_sites();
                    let mut ssl_countdowns = Vec::new();
                    for site in &sites {
                        if site.ssl_enabled {
                            ssl_countdowns.push(serde_json::json!({
                                "domain": site.domain,
                                "days_left": 90
                            }));
                        }
                    }
                    Json(serde_json::json!({
                        "health_score": 100,
                        "grade": "A+",
                        "firing_alerts": 0,
                        "acknowledged_alerts": 0,
                        "open_incidents": 0,
                        "stale_backups": 0,
                        "scan_critical": 0,
                        "scan_warnings": 0,
                        "ssl_countdowns": ssl_countdowns,
                        "top_issues": [],
                        "recommendations": []
                    }))
                }
            }),
        )
        .route(
            "/dashboard/fleet",
            get({
                let s = state.clone();
                move || async move {
                    let total_sites = s.list_sites().len();
                    Json(serde_json::json!({
                        "servers": [],
                        "total_servers": 1,
                        "total_firing": 0,
                        "total_incidents": 0,
                        "total_sites": total_sites
                    }))
                }
            }),
        )
        .route(
            "/backup-setup-status",
            get(|| async {
                Json(serde_json::json!({"has_schedule": true, "has_backup": true}))
            }),
        )
        .route(
            "/dashboard/docker",
            get(|| async {
                Json(serde_json::json!({"total": 0, "running": 0, "stopped": 0}))
            }),
        )
        .route(
            "/dashboard/timeline",
            get(|| async { Json(serde_json::json!([])) }),
        )
        .route("/apps/images", get(|| async { Json(serde_json::json!([])) }))
        .route(
            "/system/disk-io",
            get(|| async {
                Json(serde_json::json!({"read_bytes_sec": 0, "write_bytes_sec": 0}))
            }),
        )
        .route(
            "/mail/queue",
            get({
                let s = state.clone();
                move || async move {
                    let queue = s.mail_catcher.list_summaries(None, None);
                    let count = queue.len();
                    let preview: Vec<_> = queue.into_iter().take(10).collect();
                    Json(serde_json::json!({"count": count, "queue": preview}))
                }
            }),
        )
        .route(
            "/on-call/whoami",
            get(|| async { Json(serde_json::json!([])) }),
        )
        .route("/apps", get(|| async { Json(serde_json::json!([])) }))
        .route(
            "/system/updates/count",
            get(|| async {
                Json(serde_json::json!({"count": 0, "security": 0, "reboot_required": false}))
            }),
        )
        .route(
            "/dashboard/metrics-history",
            get({
                let s = state.clone();
                move || async move {
                    Json(serde_json::json!({"points": s.get_metrics_history()}))
                }
            }),
        )
        .fallback(|| async {
            (
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({"error": "Not found"})),
            )
        })
        .with_state(state)
}



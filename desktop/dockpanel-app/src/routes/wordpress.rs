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

pub(crate) async fn get_wordpress_info_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    if let Some(site) = state.get_site(&id) {
        let site_dir = state.site_dir(&site);
        let dom = site.domain.clone();
        let php = site.php_version.clone();
        let info = tokio::task::spawn_blocking(move || {
            wordpress::get_site_wp_info(&site_dir, &dom, &php)
        })
        .await
        .unwrap_or_else(|_| serde_json::json!({"installed": false}));
        Json(info).into_response()
    } else {
        json_err(StatusCode::NOT_FOUND, "Site not found")
    }
}

pub(crate) async fn install_wordpress_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(raw): Json<serde_json::Value>,
) -> Response {
    let stream = raw.get("stream").and_then(|v| v.as_bool()).unwrap_or(false);
    let db_engine = raw
        .get("db_engine")
        .and_then(|v| v.as_str())
        .unwrap_or("sqlite")
        .to_string();
    let payload = wordpress::InstallWpRequest {
        admin_user: raw
            .get("admin_user")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        admin_pass: raw
            .get("admin_pass")
            .or_else(|| raw.get("admin_password"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        admin_email: raw
            .get("admin_email")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        title: raw
            .get("title")
            .or_else(|| raw.get("site_title"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        url: raw
            .get("url")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        db_engine: Some(db_engine.clone()),
        db_port: state.get_mariadb_port(),
        php_version: None,
    };

    if let Some(site) = state.get_site(&id) {
        let site_dir = state.site_dir(&site);
        let site_php_ver = site.php_version.clone();
        if stream {
            let install_id = uuid::Uuid::new_v4().to_string();
            let domain = site.domain.clone();
            let site_id = site.id.clone();
            state.push_install_progress(
                &install_id,
                "prepare",
                &format!("Preparing WordPress installation for {}...", domain),
                "in_progress",
                None,
                None,
                false,
            );

            let state_bg = state.clone();
            let iid_bg = install_id.clone();
            let mut bg_payload = payload;
            bg_payload.php_version = Some(site_php_ver.clone());
            tokio::spawn(async move {
                state_bg.push_install_progress(
                    &iid_bg,
                    "prepare",
                    &format!("Target directory ready: {}", site_dir.display()),
                    "done",
                    None,
                    None,
                    false,
                );
                let use_mariadb = bg_payload.db_engine.as_deref() == Some("mariadb");
                if use_mariadb {
                    if state_bg.get_mariadb_port().is_none() {
                        if let Err(e) = mariadb::install_mariadb_with_progress(|step, lbl, pct, msg| {
                            state_bg.push_install_progress(
                                &iid_bg,
                                step,
                                lbl,
                                "in_progress",
                                pct,
                                msg.as_deref(),
                                false,
                            );
                        })
                        .await
                        {
                            state_bg.push_install_progress(
                                &iid_bg,
                                "complete",
                                &format!("MariaDB install failed: {}", e),
                                "error",
                                None,
                                Some(&e),
                                true,
                            );
                            return;
                        }
                        match tokio::task::spawn_blocking({
                            let st = state_bg.clone();
                            move || st.start_mariadb()
                        })
                        .await
                        {
                            Ok(Ok(p)) => bg_payload.db_port = Some(p),
                            Ok(Err(e)) => {
                                state_bg.push_install_progress(
                                    &iid_bg,
                                    "complete",
                                    &format!("Could not start MariaDB: {}", e),
                                    "error",
                                    None,
                                    Some(&e),
                                    true,
                                );
                                return;
                            }
                            Err(e) => {
                                state_bg.push_install_progress(
                                    &iid_bg,
                                    "complete",
                                    &format!("MariaDB start error: {}", e),
                                    "error",
                                    None,
                                    None,
                                    true,
                                );
                                return;
                            }
                        }
                    } else {
                        bg_payload.db_port = state_bg.get_mariadb_port();
                    }
                }

                if let Err(e) = wordpress::ensure_wp_archives_with_progress(!use_mariadb, |step, lbl, pct, msg| {
                    state_bg.push_install_progress(
                        &iid_bg,
                        step,
                        lbl,
                        "in_progress",
                        pct,
                        msg.as_deref(),
                        false,
                    );
                })
                .await
                {
                    state_bg.push_install_progress(
                        &iid_bg,
                        "complete",
                        &format!("WordPress download failed: {}", e),
                        "error",
                        None,
                        Some(&e),
                        true,
                    );
                    return;
                }

                state_bg.push_install_progress(
                    &iid_bg,
                    "cms",
                    "WordPress Core archive ready (cached locally)",
                    "done",
                    None,
                    None,
                    false,
                );

                let sd = site_dir.clone();
                let dm = domain.clone();
                let st_cb = state_bg.clone();
                let iid_cb = iid_bg.clone();
                let res = tokio::task::spawn_blocking(move || {
                    wordpress::with_site_php_version(bg_payload.php_version.as_deref(), || {
                        wordpress::install_site_wordpress_with_progress(&sd, &dm, &bg_payload, |step, lbl, status, pct| {
                            st_cb.push_install_progress(&iid_cb, step, lbl, status, pct, None, false);
                        })
                    })
                })
                .await;

                match res {
                    Ok(Ok(_)) => {
                        state_bg.invalidate_wp_cache(&site_id);
                        state_bg.update_site_preset(&site_id, "wordpress");
                        let _ = state_bg.ensure_site_ssl(&domain);
                        let _ = state_bg.start_site(&site_id);
                        state_bg.record_event(
                            "install_wordpress",
                            "site",
                            &domain,
                            "WordPress Installed",
                            &format!("WordPress installed and running on http://{}", domain),
                            "success",
                        );
                        state_bg.push_install_progress(
                            &iid_bg,
                            "complete",
                            &format!("WordPress is live at http://{}", domain),
                            "done",
                            None,
                            None,
                            true,
                        );
                    }
                    Ok(Err(e)) => {
                        state_bg.record_event(
                            "install_wordpress_error",
                            "site",
                            &domain,
                            "WordPress Install Failed",
                            &e,
                            "critical",
                        );
                        state_bg.push_install_progress(
                            &iid_bg,
                            "complete",
                            &format!("WordPress install failed: {}", e),
                            "error",
                            None,
                            Some(&e),
                            true,
                        );
                    }
                    Err(e) => {
                        state_bg.push_install_progress(
                            &iid_bg,
                            "complete",
                            &format!("WordPress setup failed: {}", e),
                            "error",
                            None,
                            None,
                            true,
                        );
                    }
                }
            });

            return (
                StatusCode::ACCEPTED,
                Json(serde_json::json!({
                    "ok": true,
                    "success": true,
                    "install_id": install_id
                })),
            )
                .into_response();
        }

        let mut sync_payload = payload;
        sync_payload.php_version = Some(site_php_ver.clone());
        if db_engine == "mariadb" && state.get_mariadb_port().is_none() {
            let _ = state.start_mariadb();
            sync_payload.db_port = state.get_mariadb_port();
        }
        match wordpress::with_site_php_version(Some(&site_php_ver), || {
            wordpress::install_site_wordpress(&site_dir, &site.domain, &sync_payload)
        }) {
            Ok(res) => {
                state.invalidate_wp_cache(&site.id);
                state.update_site_preset(&site.id, "wordpress");
                let _ = state.start_site(&site.id);
                state.record_event(
                    "install_wordpress",
                    "site",
                    &site.domain,
                    "WordPress Installed",
                    &format!("WordPress installed on http://{}", site.domain),
                    "success",
                );
                (StatusCode::CREATED, Json(res)).into_response()
            }
            Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e),
        }
    } else {
        json_err(StatusCode::NOT_FOUND, "Site not found")
    }
}

pub(crate) async fn reinstall_wordpress_core_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    payload: Option<Json<serde_json::Value>>,
) -> Response {
    if let Some(site) = state.get_site(&id) {
        let site_dir = state.site_dir(&site);
        let stream = payload
            .and_then(|Json(v)| v.get("stream").and_then(|b| b.as_bool()))
            .unwrap_or(false);

        if stream {
            let install_id = format!("wp-reinstall-{}", uuid::Uuid::new_v4());
            let iid_bg = install_id.clone();
            let state_bg = state.clone();
            let site_id = site.id.clone();
            let domain = site.domain.clone();
            state.push_install_progress(
                &install_id,
                "prepare",
                &format!("Checking local WordPress Core cache for {}", site.domain),
                "done",
                None,
                None,
                false,
            );
            tokio::spawn(async move {
                if let Err(e) = wordpress::ensure_wp_archives_with_progress(false, |step, lbl, pct, msg| {
                    state_bg.push_install_progress(
                        &iid_bg,
                        step,
                        lbl,
                        "in_progress",
                        pct,
                        msg.as_deref(),
                        false,
                    );
                })
                .await
                {
                    state_bg.push_install_progress(
                        &iid_bg,
                        "complete",
                        &format!("WordPress download failed: {}", e),
                        "error",
                        None,
                        Some(&e),
                        true,
                    );
                    return;
                }
                state_bg.push_install_progress(
                    &iid_bg,
                    "cms",
                    "WordPress Core archive ready (cached locally)",
                    "done",
                    None,
                    None,
                    false,
                );
                let sd = site_dir.clone();
                let st_cb = state_bg.clone();
                let iid_cb = iid_bg.clone();
                match tokio::task::spawn_blocking(move || {
                    wordpress::reinstall_core_with_progress(&sd, |step, lbl, status, pct| {
                        st_cb.push_install_progress(&iid_cb, step, lbl, status, pct, None, false);
                    })
                })
                .await
                {
                    Ok(Ok(val)) => {
                        state_bg.invalidate_wp_cache(&site_id);
                        let msg = val["message"]
                            .as_str()
                            .unwrap_or("WordPress core files re-installed successfully!");
                        state_bg.record_event(
                            "wp_reinstall_core",
                            "site",
                            &domain,
                            "WordPress Core Re-installed",
                            &format!("Refreshed core WordPress files for {}", domain),
                            "success",
                        );
                        state_bg.push_install_progress(
                            &iid_bg,
                            "complete",
                            msg,
                            "done",
                            None,
                            None,
                            true,
                        );
                    }
                    Ok(Err(e)) => {
                        state_bg.push_install_progress(
                            &iid_bg,
                            "complete",
                            &format!("Core reinstall failed: {}", e),
                            "error",
                            None,
                            Some(&e),
                            true,
                        );
                    }
                    Err(e) => {
                        let msg = e.to_string();
                        state_bg.push_install_progress(
                            &iid_bg,
                            "complete",
                            &format!("Core reinstall failed: {}", msg),
                            "error",
                            None,
                            Some(&msg),
                            true,
                        );
                    }
                }
            });
            return (
                StatusCode::ACCEPTED,
                Json(serde_json::json!({ "ok": true, "install_id": install_id })),
            )
                .into_response();
        }

        let res = tokio::task::spawn_blocking(move || wordpress::reinstall_core(&site_dir)).await;
        match res {
            Ok(Ok(val)) => {
                state.invalidate_wp_cache(&site.id);
                state.record_event(
                    "wp_reinstall_core",
                    "site",
                    &site.domain,
                    "WordPress Core Re-installed",
                    &format!("Refreshed core WordPress files for {}", site.domain),
                    "success",
                );
                Json(val).into_response()
            }
            Ok(Err(e)) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e),
            Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
        }
    } else {
        json_err(StatusCode::NOT_FOUND, "Site not found")
    }
}

#[derive(serde::Deserialize, Default)]
pub(crate) struct WpRefreshQuery {
    #[serde(default)]
    refresh: Option<String>,
}

impl WpRefreshQuery {
    fn is_refresh(&self) -> bool {
        matches!(
            self.refresh.as_deref().map(str::trim),
            Some("1") | Some("true") | Some("yes")
        )
    }
}

async fn get_or_load_wp_snapshot(
    state: &Arc<AppState>,
    site: &state::LocalSite,
    refresh: bool,
) -> Result<wordpress::WpSiteSnapshot, String> {
    if !refresh {
        if let Some(cached) = state.get_cached_wp_snapshot(&site.id) {
            return Ok(cached);
        }
    }
    let site_lock = state.wp_snapshot_lock(&site.id);
    let _guard = site_lock.lock().await;
    if !refresh {
        if let Some(cached) = state.get_cached_wp_snapshot(&site.id) {
            return Ok(cached);
        }
    }
    let site_dir = state.site_dir(site);
    let site_id = site.id.clone();
    let dom = site.domain.clone();
    let php_ver = site.php_version.clone();
    let mariadb_port = state.get_mariadb_port();
    let pass_protect = state.get_site_pass_protect(&site.domain).is_some();
    let snap = tokio::task::spawn_blocking(move || {
        wordpress::with_site_php_version(Some(&php_ver), || {
            wordpress::get_wp_site_snapshot(&site_dir, &site_id, &dom, mariadb_port, pass_protect)
        })
    })
    .await
    .map_err(|e| e.to_string())?;
    state.insert_cached_wp_snapshot(&site.id, snap.clone());
    Ok(snap)
}

pub(crate) async fn wordpress_plugins_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(q): Query<WpRefreshQuery>,
) -> Response {
    if let Some(site) = state.get_site(&id) {
        let plugins = get_or_load_wp_snapshot(&state, &site, q.is_refresh())
            .await
            .map(|s| s.plugins)
            .unwrap_or_default();
        Json(serde_json::json!(plugins)).into_response()
    } else {
        json_err(StatusCode::NOT_FOUND, "Site not found")
    }
}

pub(crate) async fn wordpress_themes_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(q): Query<WpRefreshQuery>,
) -> Response {
    if let Some(site) = state.get_site(&id) {
        let themes = get_or_load_wp_snapshot(&state, &site, q.is_refresh())
            .await
            .map(|s| s.themes)
            .unwrap_or_default();
        Json(serde_json::json!(themes)).into_response()
    } else {
        json_err(StatusCode::NOT_FOUND, "Site not found")
    }
}

pub(crate) async fn wordpress_db_info_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(q): Query<WpRefreshQuery>,
) -> Response {
    if let Some(site) = state.get_site(&id) {
        let db_info = get_or_load_wp_snapshot(&state, &site, q.is_refresh())
            .await
            .map(|s| s.db_info)
            .unwrap_or_else(|_| serde_json::json!({}));
        Json(db_info).into_response()
    } else {
        json_err(StatusCode::NOT_FOUND, "Site not found")
    }
}

pub(crate) async fn wordpress_features_status_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(q): Query<WpRefreshQuery>,
) -> Response {
    if let Some(site) = state.get_site(&id) {
        let mut res = get_or_load_wp_snapshot(&state, &site, q.is_refresh())
            .await
            .map(|s| s.features_status)
            .unwrap_or_else(|_| serde_json::json!({}));
        if let Some(obj) = res.as_object_mut() {
            obj.insert(
                "pass_protect".to_string(),
                serde_json::json!(state.get_site_pass_protect(&site.domain).is_some()),
            );
        }
        Json(res).into_response()
    } else {
        json_err(StatusCode::NOT_FOUND, "Site not found")
    }
}

pub(crate) async fn wordpress_sites_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let site_entries: Vec<(state::LocalSite, PathBuf)> = state
        .list_sites()
        .into_iter()
        .map(|site| {
            let dir = state.site_dir(&site);
            (site, dir)
        })
        .collect();
    let rows = tokio::task::spawn_blocking(move || {
        let latest_core = wordpress::get_cached_latest_wp_core_version();
        let mut rows = Vec::new();
        for (site, site_dir) in site_entries {
            let installed = wordpress::is_wp_installed(&site_dir);
            if installed || site.php_preset.as_deref() == Some("wordpress") {
                let ver = wordpress::read_wp_version(&site_dir);
                let (vulns, critical_vulns, hardening_history) =
                    wordpress::get_site_toolkit_meta(&site_dir);
                let update_available = installed
                    && latest_core
                        .as_deref()
                        .is_some_and(|latest| wordpress::is_wp_version_outdated(&ver, latest));
                rows.push(serde_json::json!({
                    "site_id": site.id,
                    "domain": site.domain,
                    "wp_version": ver,
                    "version": ver,
                    "status": site.status,
                    "ssl_enabled": site.ssl_enabled,
                    "auto_update": false,
                    "update_available": update_available,
                    "vulns": vulns,
                    "critical_vulns": critical_vulns,
                    "vuln_count": vulns,
                    "hardening_history": hardening_history,
                }));
            }
        }
        rows
    })
    .await
    .unwrap_or_default();
    Json(serde_json::Value::Array(rows))
}

pub(crate) async fn wordpress_toggle_feature_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    let dom = site.domain.clone();
    let feature = payload
        .get("feature")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let enabled = payload.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false);
    let params = payload.get("params").cloned();
    let st = state.clone();
    let feat_cl = feature.clone();
    let dom_cl = dom.clone();
    let php_ver = site.php_version.clone();
    let res = tokio::task::spawn_blocking(move || {
        wordpress::with_site_php_version(Some(&php_ver), || {
            wordpress::toggle_feature(&st, &site_dir, &dom_cl, &feat_cl, enabled, params.as_ref())
        })
    })
    .await;
    match res {
        Ok(Ok(val)) => {
            state.invalidate_wp_cache(&site.id);
            state.record_event(
                "wp_toggle_feature",
                "site",
                &dom,
                "WordPress Feature Updated",
                &format!("Set {}={} on {}", feature, enabled, dom),
                "info",
            );
            Json(val).into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn wordpress_maintenance_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    let enabled = payload.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false);
    match wordpress::set_maintenance(&site_dir, enabled) {
        Ok(res) => {
            state.invalidate_wp_cache(&site.id);
            state.record_event(
                "wp_maintenance",
                "site",
                &site.domain,
                "Maintenance Mode Updated",
                &format!("{} maintenance mode for {}", if enabled { "Enabled" } else { "Disabled" }, site.domain),
                "info",
            );
            Json(res).into_response()
        }
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn wordpress_setup_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    let dom = site.domain.clone();
    let admin_user = payload.get("admin_user").and_then(|v| v.as_str()).map(String::from);
    let admin_email = payload.get("admin_email").and_then(|v| v.as_str()).map(String::from);
    let admin_pass = payload
        .get("admin_pass")
        .or_else(|| payload.get("admin_password"))
        .and_then(|v| v.as_str())
        .map(String::from);
    let site_title = payload
        .get("site_title")
        .or_else(|| payload.get("title"))
        .and_then(|v| v.as_str())
        .map(String::from);

    let dom_cl = dom.clone();
    let php_ver = site.php_version.clone();
    let res = tokio::task::spawn_blocking(move || {
        wordpress::with_site_php_version(Some(&php_ver), || {
            wordpress::setup_wp(
                &site_dir,
                &dom_cl,
                admin_user.as_deref(),
                admin_email.as_deref(),
                admin_pass.as_deref(),
                site_title.as_deref(),
            )
        })
    })
    .await;

    match res {
        Ok(Ok(val)) => {
            state.invalidate_wp_cache(&site.id);
            state.record_event(
                "wp_setup",
                "site",
                &dom,
                "WordPress Setup Updated",
                &format!("Updated administrator access and title for {}", dom),
                "success",
            );
            Json(val).into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn wordpress_clear_cache_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    let dom = site.domain.clone();
    let dom_cl = dom.clone();
    let php_ver = site.php_version.clone();
    let res = tokio::task::spawn_blocking(move || {
        wordpress::with_site_php_version(Some(&php_ver), || wordpress::clear_wp_cache(&site_dir, &dom_cl))
    })
    .await;
    match res {
        Ok(Ok(val)) => {
            state.invalidate_wp_cache(&site.id);
            state.record_event(
                "wp_clear_cache",
                "site",
                &dom,
                "WordPress Cache Purged",
                &format!("Purged cache for {}", dom),
                "info",
            );
            Json(val).into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn wordpress_import_database_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };

    let (filename, raw_bytes) = match read_uploaded_or_local_db_bytes(&state, &site, &payload) {
        Ok(v) => v,
        Err((status, msg)) => return json_err(status, msg),
    };

    let lower_fn = filename.to_ascii_lowercase();
    let looks_sqlite = lower_fn.ends_with(".sqlite")
        || lower_fn.ends_with(".db")
        || raw_bytes.starts_with(b"SQLite format 3\0");

    let default_target_url = state.format_site_url(&site);

    let target_url = payload
        .get("target_url")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or(default_target_url);

    let source_url_override = payload
        .get("source_url")
        .and_then(|v| v.as_str())
        .map(String::from);

    let memory_limit_mb = payload
        .get("memory_limit_mb")
        .and_then(|v| v.as_i64())
        .map(|n| n as i32);

    let rollback_on_failure = payload
        .get("rollback_on_failure")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let apply_compat_fixes = payload
        .get("apply_compat_fixes")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let stream = payload
        .get("stream")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let site_dir = state.site_dir(&site);
    let domain = site.domain.clone();

    if stream {
        let job_id = format!("wp-import-{}", uuid::Uuid::new_v4());
        let sse_url = format!("/api/sites/{}/wordpress/import-log/{}", site.id, job_id);

        state.append_install_progress(
            &job_id,
            "site_connect",
            &format!("Connected existing WordPress folder for {}", site.domain),
            "done",
            Some(100),
            Some(&format!(
                "Folder: {} | Target URL: {}",
                site_dir.display(),
                target_url
            )),
            false,
        );
        state.append_install_progress(
            &job_id,
            "upload",
            &format!(
                "Uploaded {} ({})",
                filename,
                downloads::format_mb(raw_bytes.len() as u64)
            ),
            "done",
            Some(100),
            Some(&format!(
                "Server received {} bytes for '{}'",
                raw_bytes.len(),
                filename
            )),
            false,
        );
        state.append_install_progress(
            &job_id,
            "unpack",
            &format!("Preparing to process {}...", filename),
            "in_progress",
            Some(5),
            None,
            false,
        );

        let bg_state = state.clone();
        let bg_site_id = site.id.clone();
        let bg_domain = site.domain.clone();
        let bg_php = site.php_version.clone();
        let bg_job_id = job_id.clone();
        let bg_filename = filename.clone();
        let bg_target_url = target_url.clone();
        let bg_source_override = source_url_override.clone();

        tokio::spawn(async move {
            if !looks_sqlite && bg_state.get_mariadb_port().is_none() {
                bg_state.append_install_progress(
                    &bg_job_id,
                    "mariadb",
                    "Checking local MariaDB server...",
                    "in_progress",
                    Some(5),
                    Some("MariaDB is not running; preparing local database engine..."),
                    false,
                );
                if mariadb::find_mariadbd_binary().is_none() {
                    if let Err(e) = mariadb::install_mariadb_with_progress(|_, lbl, pct, msg| {
                        bg_state.append_install_progress(
                            &bg_job_id,
                            "mariadb",
                            lbl,
                            "in_progress",
                            pct,
                            msg.as_deref().or(Some(lbl)),
                            false,
                        );
                    })
                    .await
                    {
                        bg_state.append_install_progress(
                            &bg_job_id,
                            "mariadb",
                            "MariaDB auto-install failed",
                            "error",
                            None,
                            Some(&e),
                            false,
                        );
                        if rollback_on_failure {
                            bg_state.unregister_site_keep_files(&bg_site_id);
                        }
                        bg_state.append_install_progress(
                            &bg_job_id,
                            "complete",
                            &format!("MariaDB auto-install failed: {}", e),
                            "error",
                            None,
                            Some(&e),
                            true,
                        );
                        return;
                    }
                }
                bg_state.append_install_progress(
                    &bg_job_id,
                    "mariadb",
                    "Starting local MariaDB server...",
                    "in_progress",
                    Some(90),
                    Some("Launching mariadbd.exe on loopback port..."),
                    false,
                );
                let start_res = tokio::task::spawn_blocking({
                    let st = bg_state.clone();
                    move || st.start_mariadb()
                })
                .await;
                match start_res {
                    Ok(Ok(port)) => {
                        bg_state.append_install_progress(
                            &bg_job_id,
                            "mariadb",
                            &format!("MariaDB ready on 127.0.0.1:{}", port),
                            "done",
                            Some(100),
                            Some(&format!("MariaDB listening on 127.0.0.1:{}", port)),
                            false,
                        );
                    }
                    Ok(Err(e)) => {
                        bg_state.append_install_progress(
                            &bg_job_id,
                            "mariadb",
                            "Failed starting MariaDB",
                            "error",
                            None,
                            Some(&e),
                            false,
                        );
                        if rollback_on_failure {
                            bg_state.unregister_site_keep_files(&bg_site_id);
                        }
                        bg_state.append_install_progress(
                            &bg_job_id,
                            "complete",
                            &format!("Failed starting MariaDB: {}", e),
                            "error",
                            None,
                            Some(&e),
                            true,
                        );
                        return;
                    }
                    Err(e) => {
                        let msg = e.to_string();
                        if rollback_on_failure {
                            bg_state.unregister_site_keep_files(&bg_site_id);
                        }
                        bg_state.append_install_progress(
                            &bg_job_id,
                            "complete",
                            &format!("MariaDB task error: {}", msg),
                            "error",
                            None,
                            Some(&msg),
                            true,
                        );
                        return;
                    }
                }
            } else if !looks_sqlite {
                if let Some(p) = bg_state.get_mariadb_port() {
                    bg_state.append_install_progress(
                        &bg_job_id,
                        "mariadb",
                        &format!("Using running MariaDB on 127.0.0.1:{}", p),
                        "done",
                        Some(100),
                        Some(&format!("Detected active MariaDB on 127.0.0.1:{}", p)),
                        false,
                    );
                }
            }

            let mdb_port = bg_state.get_mariadb_port();
            let st_cb = bg_state.clone();
            let jid_cb = bg_job_id.clone();
            let dom_cb = bg_domain.clone();
            let sd_cb = site_dir.clone();
            let fn_cb = bg_filename.clone();
            let tgt_cb = bg_target_url.clone();
            let src_cb = bg_source_override.clone();

            let res = tokio::task::spawn_blocking(move || {
                wordpress::import_existing_wp_database_with_compat(
                    &sd_cb,
                    &dom_cb,
                    &tgt_cb,
                    mdb_port,
                    &fn_cb,
                    &raw_bytes,
                    src_cb.as_deref(),
                    memory_limit_mb,
                    apply_compat_fixes,
                    |step, lbl, status, pct, log_line| {
                        st_cb.append_install_progress(
                            &jid_cb,
                            step,
                            lbl,
                            status,
                            pct,
                            log_line,
                            false,
                        );
                    },
                )
            })
            .await;

            let rollback_site_msg = |state_ref: &AppState, sid: &str, dom: &str| -> String {
                if rollback_on_failure {
                    if !looks_sqlite {
                        if let Some(p) = state_ref.get_mariadb_port() {
                            let partial_db = format!("{}_wp", dom.replace('.', "_").replace('-', "_"));
                            let _ = mariadb::drop_database(p, &partial_db);
                        }
                    }
                    if state_ref.unregister_site_keep_files(sid) {
                        return format!(
                            "\n\nRolled back temporary site '{}' (website files preserved on disk) — it has been returned to \"Unregistered Folders Ready to Import\" so you can adjust settings and retry.",
                            dom
                        );
                    }
                }
                String::new()
            };

            match res {
                Ok(Ok(val)) => {
                    bg_state.append_install_progress(
                        &bg_job_id,
                        "ssl_start",
                        &format!("Starting PHP {} worker & local HTTPS router...", bg_php),
                        "in_progress",
                        Some(50),
                        Some(&format!("Provisioning SSL certificate & starting site '{}'...", bg_domain)),
                        false,
                    );
                    bg_state.update_site_preset(&bg_site_id, "wordpress");
                    let ssl_ok = bg_state.ensure_site_ssl(&bg_domain).is_ok();
                    let start_ok = bg_state.start_site(&bg_site_id).is_ok();
                    let db_name = val
                        .get("db_name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("database");
                    let db_engine = val
                        .get("db_engine")
                        .and_then(|v| v.as_str())
                        .unwrap_or("mariadb");
                    let replacements = val
                        .get("replacements")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0);

                    bg_state.append_install_progress(
                        &bg_job_id,
                        "ssl_start",
                        &format!("Site live at {} (PHP {}, {})", bg_target_url, bg_php, db_engine),
                        "done",
                        Some(100),
                        Some(&format!(
                            "SSL={} | Worker started={} | Live URL={}",
                            ssl_ok, start_ok, bg_target_url
                        )),
                        false,
                    );
                    bg_state.invalidate_wp_cache(&bg_site_id);
                    bg_state.update_site_preset(&bg_site_id, "wordpress");
                    bg_state.touch_site_updated_at(&bg_site_id);
                    bg_state.record_event(
                        "wp_import_db",
                        "site",
                        &bg_domain,
                        "WordPress Database Imported",
                        &format!(
                            "Connected {} to {} and updated wp-config.php",
                            bg_domain, db_name
                        ),
                        "success",
                    );
                    bg_state.append_install_progress(
                        &bg_job_id,
                        "complete",
                        &format!(
                            "Connected {} ({}) — {} URL references updated",
                            bg_domain, db_name, replacements
                        ),
                        "done",
                        Some(100),
                        Some(&format!(
                            "Import complete | Engine: {} | Database: {} | URL replacements: {} | Live at {}",
                            db_engine, db_name, replacements, bg_target_url
                        )),
                        true,
                    );
                }
                Ok(Err(imp_err)) => {
                    let rb_note = rollback_site_msg(&bg_state, &bg_site_id, &bg_domain);
                    let err_msg = imp_err.message().to_string();
                    let full_err = format!("{}{}", err_msg, rb_note);
                    bg_state.record_event(
                        "wp_import_db_error",
                        "site",
                        &bg_domain,
                        "WordPress Database Import Failed",
                        &full_err,
                        "critical",
                    );
                    let extra_meta = match &imp_err {
                        mariadb::SqlImportError::CompatConfirm(c) => Some(serde_json::json!({
                            "requires_compat_confirm": true,
                            "compat_fixes": c.fixes,
                            "target_version": c.target_version,
                            "error_detail": c.error,
                        })),
                        mariadb::SqlImportError::Fatal(_) => None,
                    };
                    bg_state.push_install_progress_with_meta(
                        &bg_job_id,
                        "complete",
                        &format!("Database import failed: {}", err_msg),
                        "error",
                        None,
                        Some(&full_err),
                        extra_meta,
                        true,
                    );
                }
                Err(e) => {
                    let rb_note = rollback_site_msg(&bg_state, &bg_site_id, &bg_domain);
                    let msg = format!("{}{}", e, rb_note);
                    bg_state.append_install_progress(
                        &bg_job_id,
                        "complete",
                        &format!("Database import worker error: {}", e),
                        "error",
                        None,
                        Some(&msg),
                        true,
                    );
                }
            }
        });

        return Json(serde_json::json!({
            "ok": true,
            "streaming": true,
            "job_id": job_id,
            "sse_url": sse_url,
            "target_url": target_url,
        }))
        .into_response();
    }

    // Auto-install and start MariaDB when importing a MySQL/SQL dump
    if !looks_sqlite && state.get_mariadb_port().is_none() {
        if mariadb::find_mariadbd_binary().is_none() {
            if let Err(e) = mariadb::install_mariadb_with_progress(|_, _, _, _| {}).await {
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("MariaDB auto-install failed: {}", e));
            }
        }
        let start_res = tokio::task::spawn_blocking({
            let st = state.clone();
            move || st.start_mariadb()
        })
        .await;
        match start_res {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => {
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("Failed starting MariaDB: {}", e));
            }
            Err(e) => {
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
            }
        }
    }

    let mdb_port = state.get_mariadb_port();
    let rb_site_id = site.id.clone();

    let res = tokio::task::spawn_blocking(move || {
        wordpress::import_existing_wp_database_with_compat(
            &site_dir,
            &domain,
            &target_url,
            mdb_port,
            &filename,
            &raw_bytes,
            source_url_override.as_deref(),
            memory_limit_mb,
            apply_compat_fixes,
            |_, _, _, _, _| {},
        )
    })
    .await;

    match res {
        Ok(Ok(val)) => {
            state.invalidate_wp_cache(&site.id);
            state.update_site_preset(&site.id, "wordpress");
            state.touch_site_updated_at(&site.id);
            let _ = state.start_site(&site.id);
            state.record_event(
                "wp_import_db",
                "site",
                &site.domain,
                "WordPress Database Imported",
                &format!(
                    "Connected {} to {} and updated wp-config.php",
                    site.domain,
                    val.get("db_name").and_then(|v| v.as_str()).unwrap_or("database")
                ),
                "success",
            );
            Json(val).into_response()
        }
        Ok(Err(imp_err)) => {
            if rollback_on_failure {
                if !looks_sqlite {
                    if let Some(p) = state.get_mariadb_port() {
                        let partial_db = format!("{}_wp", site.domain.replace('.', "_").replace('-', "_"));
                        let _ = mariadb::drop_database(p, &partial_db);
                    }
                }
                state.unregister_site_keep_files(&rb_site_id);
            }
            match imp_err {
                mariadb::SqlImportError::CompatConfirm(c) => (
                    StatusCode::CONFLICT,
                    Json(serde_json::json!({
                        "error": c.error,
                        "requires_compat_confirm": true,
                        "compat_fixes": c.fixes,
                        "target_version": c.target_version,
                        "rolled_back": rollback_on_failure,
                    })),
                )
                    .into_response(),
                mariadb::SqlImportError::Fatal(e) => (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({ "error": e, "rolled_back": rollback_on_failure })),
                )
                    .into_response(),
            }
        }
        Err(e) => {
            if rollback_on_failure {
                state.unregister_site_keep_files(&rb_site_id);
            }
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": e.to_string(), "rolled_back": rollback_on_failure })),
            )
                .into_response()
        }
    }
}

pub(crate) async fn wordpress_reset_admin_password_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let new_pw = payload
        .get("password")
        .or_else(|| payload.get("new_password"))
        .or_else(|| payload.get("admin_pass"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let site_dir = state.site_dir(&site);
    let dom = site.domain.clone();
    let dom_cl = dom.clone();
    let php_ver = site.php_version.clone();
    let res = tokio::task::spawn_blocking(move || {
        wordpress::with_site_php_version(Some(&php_ver), || {
            wordpress::reset_admin_password(&site_dir, &dom_cl, &new_pw)
        })
    })
    .await;
    match res {
        Ok(Ok(val)) => {
            state.invalidate_wp_cache(&site.id);
            state.record_event(
                "wp_reset_password",
                "site",
                &dom,
                "WordPress Admin Password Reset",
                &format!("Reset admin password for {}", dom),
                "success",
            );
            Json(val).into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn wordpress_optimize_db_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    let mdb_port = state.get_mariadb_port();
    let dom = site.domain.clone();
    let res = tokio::task::spawn_blocking(move || wordpress::optimize_wp_db(&site_dir, mdb_port)).await;
    match res {
        Ok(Ok(val)) => {
            state.invalidate_wp_cache(&site.id);
            state.record_event(
                "wp_optimize_db",
                "site",
                &dom,
                "WordPress Database Optimized",
                &format!("Optimized database for {}", dom),
                "success",
            );
            Json(val).into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn wordpress_plugin_action_handler(
    State(state): State<Arc<AppState>>,
    Path((id, action)): Path<(String, String)>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let name = payload.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let version = payload.get("version").and_then(|v| v.as_str()).map(String::from);
    let site_dir = state.site_dir(&site);
    let dom = site.domain.clone();
    let dom_cl = dom.clone();
    let act_cl = action.clone();
    let name_cl = name.clone();
    let php_ver = site.php_version.clone();
    let res = tokio::task::spawn_blocking(move || {
        wordpress::with_site_php_version(Some(&php_ver), || {
            wordpress::plugin_or_theme_action_versioned(
                &site_dir,
                &dom_cl,
                "plugin",
                &act_cl,
                &name_cl,
                version.as_deref(),
            )
        })
    })
    .await;
    match res {
        Ok(Ok(val)) => {
            state.invalidate_wp_cache(&site.id);
            state.record_event(
                "wp_plugin_action",
                "site",
                &dom,
                "WordPress Plugin Action",
                &format!("Plugin {} -> {} on {}", name, action, dom),
                "info",
            );
            Json(val).into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn wordpress_theme_action_handler(
    State(state): State<Arc<AppState>>,
    Path((id, action)): Path<(String, String)>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let name = payload.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let version = payload.get("version").and_then(|v| v.as_str()).map(String::from);
    let site_dir = state.site_dir(&site);
    let dom = site.domain.clone();
    let dom_cl = dom.clone();
    let act_cl = action.clone();
    let name_cl = name.clone();
    let php_ver = site.php_version.clone();
    let res = tokio::task::spawn_blocking(move || {
        wordpress::with_site_php_version(Some(&php_ver), || {
            wordpress::plugin_or_theme_action_versioned(
                &site_dir,
                &dom_cl,
                "theme",
                &act_cl,
                &name_cl,
                version.as_deref(),
            )
        })
    })
    .await;
    match res {
        Ok(Ok(val)) => {
            state.invalidate_wp_cache(&site.id);
            state.record_event(
                "wp_theme_action",
                "site",
                &dom,
                "WordPress Theme Action",
                &format!("Theme {} -> {} on {}", name, action, dom),
                "info",
            );
            Json(val).into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn wordpress_harden_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    payload: Option<Json<serde_json::Value>>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let fixes: Vec<String> = payload
        .and_then(|Json(v)| v.get("fixes").and_then(|a| a.as_array()).cloned())
        .map(|arr| {
            arr.into_iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let site_dir = state.site_dir(&site);
    let dom = site.domain.clone();
    match wordpress::apply_wp_hardening(&state, &site_dir, &dom, &fixes) {
        Ok(results) => {
            state.invalidate_wp_cache(&site.id);
            let applied_cnt = results.iter().filter(|r| r["applied"] == true).count();
            state.record_event(
                "wp_harden",
                "site",
                &site.domain,
                "WordPress Hardened",
                &format!("Applied {} hardening fix(es) on {}", applied_cnt, site.domain),
                "success",
            );
            Json(serde_json::Value::Array(results)).into_response()
        }
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn wordpress_vuln_scan_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    let dom = site.domain.clone();
    let php_ver = site.php_version.clone();
    let res = tokio::task::spawn_blocking(move || {
        wordpress::with_site_php_version(Some(&php_ver), || {
            wordpress::scan_wp_vulnerabilities(&site_dir, &dom)
        })
    })
    .await;
    match res {
        Ok(Ok(val)) => {
            state.record_event(
                "wp_vuln_scan",
                "site",
                &site.domain,
                "WordPress Vulnerability Scan",
                &format!("Found {} vulnerabilities on {}", val["total_vulns"], site.domain),
                if val["critical_count"].as_u64().unwrap_or(0) > 0 { "warning" } else { "info" },
            );
            Json(val).into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn wordpress_security_check_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    match wordpress::check_wp_security(&site_dir) {
        Ok(val) => Json(val).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn wordpress_hardening_history_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    Json(serde_json::Value::Array(wordpress::get_hardening_history(&site_dir))).into_response()
}

pub(crate) async fn wordpress_update_handler(
    State(state): State<Arc<AppState>>,
    Path((id, target)): Path<(String, String)>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    let dom = site.domain.clone();
    let tgt = target.clone();
    let php_ver = site.php_version.clone();
    let res = tokio::task::spawn_blocking(move || {
        wordpress::with_site_php_version(Some(&php_ver), || {
            wordpress::update_wp_target(&site_dir, &dom, &tgt)
        })
    })
    .await;
    match res {
        Ok(Ok(val)) => {
            state.invalidate_wp_cache(&site.id);
            state.record_event(
                "wp_update",
                "site",
                &site.domain,
                "WordPress Updated",
                val["message"].as_str().unwrap_or("Updated WordPress"),
                "success",
            );
            Json(val).into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn wordpress_update_safe_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    payload: Option<Json<serde_json::Value>>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let target = payload
        .and_then(|Json(v)| v.get("target").and_then(|s| s.as_str()).map(String::from))
        .unwrap_or_else(|| "all".to_string());
    let site_dir = state.site_dir(&site);
    let dom = site.domain.clone();
    let php_ver = site.php_version.clone();
    let mariadb_port = state.get_mariadb_port();
    let router_port = Some(state.get_router_config().active_port).filter(|&p| p > 0);
    let res = tokio::task::spawn_blocking(move || {
        wordpress::with_site_php_version(Some(&php_ver), || {
            wordpress::smart_update_wp_with_context(&site_dir, &dom, &target, mariadb_port, router_port)
        })
    })
    .await;
    match res {
        Ok(Ok(val)) => {
            state.invalidate_wp_cache(&site.id);
            state.record_event(
                "wp_smart_update",
                "site",
                &site.domain,
                "WordPress Smart Update",
                val["message"].as_str().unwrap_or("Smart Update completed"),
                "success",
            );
            Json(val).into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn wordpress_bulk_update_handler(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let site_ids: Vec<String> = payload
        .get("site_ids")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let target = payload
        .get("target")
        .and_then(|v| v.as_str())
        .unwrap_or("all")
        .to_string();

    let mut results = Vec::new();
    for sid in site_ids {
        let Some(site) = state.get_site(&sid) else {
            results.push(serde_json::json!({
                "site_id": sid,
                "ok": false,
                "message": "Site not found",
            }));
            continue;
        };
        let site_dir = state.site_dir(&site);
        let dom = site.domain.clone();
        let tgt = target.clone();
        let php_ver = site.php_version.clone();
        let outcome = tokio::task::spawn_blocking(move || {
            wordpress::with_site_php_version(Some(&php_ver), || {
                wordpress::update_wp_target(&site_dir, &dom, &tgt)
            })
        })
        .await;
        match outcome {
            Ok(Ok(val)) => {
                state.invalidate_wp_cache(&site.id);
                results.push(serde_json::json!({
                    "site_id": site.id,
                    "domain": site.domain,
                    "ok": true,
                    "updated": val["updated"],
                    "message": val["message"],
                }));
            }
            Ok(Err(e)) => results.push(serde_json::json!({
                "site_id": site.id,
                "domain": site.domain,
                "ok": false,
                "message": e,
            })),
            Err(e) => results.push(serde_json::json!({
                "site_id": site.id,
                "domain": site.domain,
                "ok": false,
                "message": e.to_string(),
            })),
        }
    }
    Json(serde_json::json!({ "results": results })).into_response()
}

pub(crate) async fn wordpress_integrity_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    let result = wordpress::check_wp_integrity(&site_dir).await;
    Json(result).into_response()
}

pub(crate) async fn wordpress_cli_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let command = payload
        .get("command")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if command.is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "Command is required");
    }
    let site_dir = state.site_dir(&site);
    let dom = site.domain.clone();
    let cmd_cl = command.clone();
    let dom_cl = dom.clone();
    let php_ver = site.php_version.clone();
    let res = tokio::task::spawn_blocking(move || {
        wordpress::with_site_php_version(Some(&php_ver), || {
            wordpress::run_wp_cli_command(&site_dir, &dom_cl, &cmd_cl)
        })
    })
    .await;
    state.invalidate_wp_cache(&site.id);
    state.record_event(
        "wp_cli",
        "site",
        &dom,
        "WordPress CLI Command",
        &format!("Ran '{}' on {}", command, dom),
        "info",
    );
    match res {
        Ok(Ok(output)) => Json(serde_json::json!({ "ok": true, "output": output })).into_response(),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "ok": false, "output": e, "error": e }))).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "ok": false, "error": e.to_string() }))).into_response(),
    }
}

pub(crate) fn desktop_site_base_url(state: &AppState, site: &state::LocalSite) -> String {
    state.format_site_url(site)
}

pub(crate) async fn wordpress_scan_all_handler(State(state): State<Arc<AppState>>) -> Response {
    let sites = state.list_sites();
    let sem = Arc::new(tokio::sync::Semaphore::new(6));
    let mut join_set = tokio::task::JoinSet::new();

    for site in sites {
        let site_dir = state.site_dir(&site);
        let dom = site.domain.clone();
        let php_ver = site.php_version.clone();
        let sem_c = sem.clone();
        join_set.spawn(async move {
            let Ok(_permit) = sem_c.acquire_owned().await else {
                return None;
            };
            tokio::task::spawn_blocking(move || {
                if !wordpress::is_wp_installed(&site_dir) {
                    return None;
                }
                wordpress::with_site_php_version(Some(&php_ver), || {
                    wordpress::scan_wp_vulnerabilities(&site_dir, &dom).ok()
                })
            })
            .await
            .ok()
            .flatten()
        });
    }

    let mut scanned = 0usize;
    let mut total_vulns = 0u64;
    let mut critical_count = 0u64;
    while let Some(res) = join_set.join_next().await {
        if let Ok(Some(val)) = res {
            scanned += 1;
            total_vulns += val["total_vulns"].as_u64().unwrap_or(0);
            critical_count += val["critical_count"].as_u64().unwrap_or(0);
        }
    }

    Json(serde_json::json!({
        "scanned": scanned,
        "total_vulns": total_vulns,
        "critical_count": critical_count,
    }))
    .into_response()
}

pub(crate) async fn wordpress_search_replace_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let search = payload.get("search").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let replace = payload.get("replace").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let dry_run = payload.get("dry_run").and_then(|v| v.as_bool()).unwrap_or(true);
    let site_dir = state.site_dir(&site);
    let dom = site.domain.clone();
    let php_ver = site.php_version.clone();
    let res = tokio::task::spawn_blocking(move || {
        wordpress::with_site_php_version(Some(&php_ver), || {
            wordpress::search_replace_wp(&site_dir, &search, &replace, dry_run)
        })
    })
    .await;
    match res {
        Ok(Ok(val)) => {
            if !dry_run {
                state.invalidate_wp_cache(&site.id);
                state.record_event(
                    "wp_search_replace",
                    "site",
                    &dom,
                    "WordPress Search & Replace",
                    val["message"].as_str().unwrap_or("Completed search & replace"),
                    "info",
                );
            }
            Json(val).into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn wordpress_mitigate_vulns_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    let dom = site.domain.clone();
    let dom_cl = dom.clone();
    let php_ver = site.php_version.clone();
    let st = state.clone();
    let res = tokio::task::spawn_blocking(move || {
        wordpress::with_site_php_version(Some(&php_ver), || {
            wordpress::mitigate_vulns_wp(&st, &site_dir, &dom_cl)
        })
    })
    .await;
    match res {
        Ok(Ok(val)) => {
            state.invalidate_wp_cache(&site.id);
            state.record_event(
                "wp_mitigate_vulns",
                "site",
                &dom,
                "WordPress Vulnerabilities Mitigated",
                &format!("Mitigated vulnerabilities on {}", dom),
                "success",
            );
            Json(val).into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn wordpress_change_db_password_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let new_password = payload
        .get("new_password")
        .or_else(|| payload.get("password"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let site_dir = state.site_dir(&site);
    let dom = site.domain.clone();
    let st = state.clone();
    let res = tokio::task::spawn_blocking(move || {
        wordpress::change_wp_db_password(&st, &site_dir, &new_password)
    })
    .await;
    match res {
        Ok(Ok(val)) => {
            state.invalidate_wp_cache(&site.id);
            state.record_event(
                "wp_change_db_password",
                "site",
                &dom,
                "WordPress DB Password Changed",
                &format!("Rotated database password for {}", dom),
                "success",
            );
            Json(val).into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn wordpress_sso_login_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    let base_url = desktop_site_base_url(&state, &site);
    let dom = site.domain.clone();
    let php_ver = site.php_version.clone();
    let res = tokio::task::spawn_blocking(move || {
        wordpress::with_site_php_version(Some(&php_ver), || {
            wordpress::create_sso_login_wp(&site_dir, &base_url)
        })
    })
    .await;
    match res {
        Ok(Ok(val)) => {
            state.record_event(
                "wp_sso_login",
                "site",
                &dom,
                "WordPress Admin SSO Login",
                &format!("Generated single-use WP-Admin login token for {}", dom),
                "info",
            );
            Json(val).into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

#[derive(serde::Deserialize)]
pub(crate) struct WpDebugLogQuery {
    lines: Option<usize>,
}

pub(crate) async fn wordpress_get_debug_log_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(q): Query<WpDebugLogQuery>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    let lines = q.lines.unwrap_or(200);
    match wordpress::read_debug_log_wp(&site_dir, lines) {
        Ok(val) => Json(val).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn wordpress_clear_debug_log_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    match wordpress::clear_debug_log_wp(&site_dir) {
        Ok(val) => Json(val).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

#[derive(serde::Deserialize)]
pub(crate) struct DesktopWpOrgSearchQuery {
    kind: Option<String>,
    q: Option<String>,
}

pub(crate) async fn wordpress_wporg_search_handler(Query(query): Query<DesktopWpOrgSearchQuery>) -> Response {
    let kind = query
        .kind
        .as_deref()
        .unwrap_or("plugin")
        .trim()
        .to_ascii_lowercase();
    if kind != "plugin" && kind != "theme" {
        return json_err(StatusCode::BAD_REQUEST, "kind must be 'plugin' or 'theme'");
    }
    let q = query.q.as_deref().unwrap_or("").trim();
    if q.len() > 100 {
        return json_err(StatusCode::BAD_REQUEST, "Search query too long");
    }
    let Ok(client) = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .user_agent("DockPanel-Desktop/2.260")
        .build()
    else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "Failed to build HTTP client");
    };
    let mut url = match reqwest::Url::parse(if kind == "theme" {
        "https://api.wordpress.org/themes/info/1.2/"
    } else {
        "https://api.wordpress.org/plugins/info/1.2/"
    }) {
        Ok(u) => u,
        Err(e) => {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
        }
    };
    {
        let mut qp = url.query_pairs_mut();
        qp.append_pair("action", if kind == "theme" { "query_themes" } else { "query_plugins" });
        qp.append_pair("request[per_page]", "12");
        if q.is_empty() {
            qp.append_pair("request[browse]", "popular");
        } else {
            qp.append_pair("request[search]", q);
        }
    }
    let resp = match client.get(url).send().await {
        Ok(r) if r.status().is_success() => r,
        Ok(_) => {
            return json_err(StatusCode::BAD_GATEWAY, "WordPress.org directory search failed");
        }
        Err(e) => {
            return json_err(StatusCode::BAD_GATEWAY, format!("WordPress.org API unreachable: {e}"));
        }
    };
    let raw: serde_json::Value = match resp.json().await {
        Ok(v) => v,
        Err(e) => {
            return json_err(StatusCode::BAD_GATEWAY, format!("Invalid WordPress.org response: {e}"));
        }
    };
    let list_key = if kind == "theme" { "themes" } else { "plugins" };
    let items: Vec<serde_json::Value> = raw
        .get(list_key)
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .map(|item| {
                    let author_str = item
                        .get("author")
                        .and_then(|a| a.as_str().or_else(|| a.get("display_name").and_then(|d| d.as_str())))
                        .unwrap_or("")
                        .to_string();
                    serde_json::json!({
                        "slug": item.get("slug").and_then(|v| v.as_str()).unwrap_or(""),
                        "name": item.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                        "version": item.get("version").and_then(|v| v.as_str()).unwrap_or(""),
                        "author": author_str,
                        "rating": item.get("rating").and_then(|v| v.as_u64()).unwrap_or(0),
                        "active_installs": item.get("active_installs").and_then(|v| v.as_u64()).unwrap_or(0),
                        "short_description": item
                            .get("short_description")
                            .or_else(|| item.get("description"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .chars()
                            .take(180)
                            .collect::<String>(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Json(serde_json::json!({ "kind": kind, "items": items })).into_response()
}

#[derive(serde::Deserialize)]
pub(crate) struct DesktopWpOrgVersionsQuery {
    kind: Option<String>,
    slug: String,
}

pub(crate) async fn wordpress_wporg_versions_handler(Query(query): Query<DesktopWpOrgVersionsQuery>) -> Response {
    let kind = query
        .kind
        .as_deref()
        .unwrap_or("plugin")
        .trim()
        .to_ascii_lowercase();
    if kind != "plugin" && kind != "theme" {
        return json_err(StatusCode::BAD_REQUEST, "kind must be 'plugin' or 'theme'");
    }
    let slug = query.slug.trim();
    if slug.is_empty()
        || slug.len() > 128
        || !slug.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return json_err(StatusCode::BAD_REQUEST, "Invalid plugin/theme slug");
    }
    let Ok(client) = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .user_agent("DockPanel-Desktop/2.260")
        .build()
    else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "Failed to build HTTP client");
    };
    let url = if kind == "theme" {
        format!("https://api.wordpress.org/themes/info/1.2/?action=theme_information&request[slug]={slug}&request[fields][versions]=true")
    } else {
        format!("https://api.wordpress.org/plugins/info/1.2/?action=plugin_information&request[slug]={slug}&request[fields][versions]=true")
    };
    let resp = match client.get(&url).send().await {
        Ok(r) if r.status().is_success() => r,
        Ok(_) => {
            return json_err(StatusCode::NOT_FOUND, "Not found in WordPress.org directory");
        }
        Err(e) => {
            return json_err(StatusCode::BAD_GATEWAY, format!("WordPress.org API unreachable: {e}"));
        }
    };
    let raw: serde_json::Value = match resp.json().await {
        Ok(v) => v,
        Err(e) => {
            return json_err(StatusCode::BAD_GATEWAY, format!("Invalid WordPress.org response: {e}"));
        }
    };
    let mut versions: Vec<String> = raw
        .get("versions")
        .and_then(|v| v.as_object())
        .map(|map| {
            map.keys()
                .filter(|k| k.as_str() != "trunk")
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    versions.sort_by(|a, b| {
        let parse = |s: &str| -> Vec<u64> {
            s.split('.').map(|p| p.parse::<u64>().unwrap_or(0)).collect()
        };
        parse(b).cmp(&parse(a)).then_with(|| b.cmp(a))
    });
    versions.truncate(20);
    Json(serde_json::json!({
        "kind": kind,
        "slug": slug,
        "latest_version": raw.get("version").and_then(|v| v.as_str()),
        "versions": versions,
    }))
    .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use tower::ServiceExt;

    #[tokio::test]
    async fn test_wp_snapshot_cache_refresh_invalidation_and_sites_inline_history() {
        let tmp = std::env::temp_dir().join(format!(
            "dockpanel_wp_routes_{}",
            uuid::Uuid::new_v4()
        ));
        let state = Arc::new(AppState::new_with_dirs(tmp.join("cfg"), tmp.join("sites")));
        let site = state.create_site("wpfast.test", Some("8.3")).unwrap();
        let site_dir = state.site_dir(&site);

        let req = wordpress::InstallWpRequest {
            admin_user: Some("admin".to_string()),
            admin_pass: Some("StrongPass123!".to_string()),
            admin_email: Some("admin@wpfast.test".to_string()),
            title: Some("WP Fast".to_string()),
            url: Some("http://wpfast.test".to_string()),
            db_engine: Some("sqlite".to_string()),
            db_port: None,
            php_version: None,
        };
        wordpress::install_site_wordpress(&site_dir, "wpfast.test", &req).unwrap();
        state.update_site_preset(&site.id, "wordpress");
        wordpress::apply_wp_hardening(
            &state,
            &site_dir,
            "wpfast.test",
            &["disable-file-editing".to_string()],
        )
        .unwrap();

        let app = build_api_router(state.clone());

        // 1. /wordpress/sites includes inline hardening_history matching /hardening-history
        let sites_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/wordpress/sites")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(sites_res.status(), StatusCode::OK);
        let sites_json: Vec<serde_json::Value> =
            serde_json::from_slice(&to_bytes(sites_res.into_body(), usize::MAX).await.unwrap())
                .unwrap();
        assert_eq!(sites_json.len(), 1);
        assert_eq!(sites_json[0]["site_id"], site.id);
        assert_eq!(sites_json[0]["update_available"], false);
        let hist = sites_json[0]["hardening_history"].as_array().unwrap();
        assert!(!hist.is_empty());
        assert_eq!(hist[0]["check_name"], "disable-file-editing");

        // 2. Concurrent cold snapshot requests populate cache once and return exact shapes
        let (p_res, t_res, d_res, f_res) = tokio::join!(
            app.clone().oneshot(
                Request::builder()
                    .uri(format!("/sites/{}/wordpress/plugins", site.id))
                    .body(Body::empty())
                    .unwrap()
            ),
            app.clone().oneshot(
                Request::builder()
                    .uri(format!("/sites/{}/wordpress/themes", site.id))
                    .body(Body::empty())
                    .unwrap()
            ),
            app.clone().oneshot(
                Request::builder()
                    .uri(format!("/sites/{}/wordpress/db-info", site.id))
                    .body(Body::empty())
                    .unwrap()
            ),
            app.clone().oneshot(
                Request::builder()
                    .uri(format!("/sites/{}/wordpress/features-status", site.id))
                    .body(Body::empty())
                    .unwrap()
            ),
        );
        assert_eq!(p_res.unwrap().status(), StatusCode::OK);
        assert_eq!(t_res.unwrap().status(), StatusCode::OK);
        let db_body = to_bytes(d_res.unwrap().into_body(), usize::MAX).await.unwrap();
        let db_json: serde_json::Value = serde_json::from_slice(&db_body).unwrap();
        assert_eq!(db_json["db_engine"], "sqlite");
        let feat_body = to_bytes(f_res.unwrap().into_body(), usize::MAX).await.unwrap();
        let feat_json: serde_json::Value = serde_json::from_slice(&feat_body).unwrap();
        assert_eq!(feat_json["site_title"], "WP Fast");
        assert!(state.get_cached_wp_snapshot(&site.id).is_some());

        // 3. Cached hit reflects sentinel until ?refresh=1 bypasses or mutating handler invalidates
        let mut poisoned_snap = state.get_cached_wp_snapshot(&site.id).unwrap();
        poisoned_snap.features_status["site_title"] = serde_json::json!("From Cache");
        state.insert_cached_wp_snapshot(&site.id, poisoned_snap);

        let cached_feat = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/sites/{}/wordpress/features-status", site.id))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let cached_json: serde_json::Value =
            serde_json::from_slice(&to_bytes(cached_feat.into_body(), usize::MAX).await.unwrap())
                .unwrap();
        assert_eq!(cached_json["site_title"], "From Cache");

        let refreshed_feat = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/sites/{}/wordpress/features-status?refresh=1", site.id))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let refreshed_json: serde_json::Value =
            serde_json::from_slice(&to_bytes(refreshed_feat.into_body(), usize::MAX).await.unwrap())
                .unwrap();
        assert_eq!(refreshed_json["site_title"], "WP Fast");

        // 4. Mutating endpoint invalidates snapshot cache
        let maint_res = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/sites/{}/wordpress/maintenance", site.id))
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"enabled":true}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(maint_res.status(), StatusCode::OK);
        assert!(state.get_cached_wp_snapshot(&site.id).is_none());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}


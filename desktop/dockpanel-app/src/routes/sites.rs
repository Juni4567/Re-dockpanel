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

fn site_with_wp_flag(state: &AppState, site: &state::LocalSite) -> serde_json::Value {
    let is_wordpress = site.php_preset.as_deref() == Some("wordpress")
        || wordpress::is_wp_installed(&state.site_dir(site));
    let mut val = serde_json::to_value(site).unwrap_or_else(|_| serde_json::json!({}));
    if let Some(obj) = val.as_object_mut() {
        obj.insert("is_wordpress".to_string(), serde_json::Value::Bool(is_wordpress));
    }
    val
}

pub(crate) async fn list_sites_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let st = state.clone();
    let list = tokio::task::spawn_blocking(move || {
        let sites = st.list_sites();
        sites
            .iter()
            .map(|s| site_with_wp_flag(&st, s))
            .collect::<Vec<serde_json::Value>>()
    })
    .await
    .unwrap_or_default();
    Json(serde_json::Value::Array(list))
}

pub(crate) async fn get_site_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let st = state.clone();
    let found = tokio::task::spawn_blocking(move || {
        st.get_site(&id).map(|site| site_with_wp_flag(&st, &site))
    })
    .await
    .ok()
    .flatten();
    if let Some(val) = found {
        Json(val).into_response()
    } else {
        json_err(StatusCode::NOT_FOUND, "Site not found")
    }
}

pub(crate) async fn create_site_handler(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let domain = payload.get("domain").and_then(|v| v.as_str()).unwrap_or("site.test");
    let runtime = payload
        .get("runtime")
        .and_then(|v| v.as_str())
        .unwrap_or("php");
    let php = payload.get("php_version").and_then(|v| v.as_str());
    let app_command = payload.get("app_command").and_then(|v| v.as_str());
    let proxy_port = payload
        .get("proxy_port")
        .and_then(|v| v.as_u64())
        .and_then(|p| u16::try_from(p).ok());
    let cms = payload.get("cms").and_then(|v| v.as_str());
    let cms_version = payload.get("cms_version").and_then(|v| v.as_str()).map(|s| s.to_string());
    let preset = payload.get("php_preset").and_then(|v| v.as_str());
    let req_upload_mb = payload
        .get("max_upload_mb")
        .and_then(|v| v.as_i64())
        .map(|v| v as i32);
    let req_memory_mb = payload
        .get("php_memory_mb")
        .and_then(|v| v.as_i64())
        .map(|v| v as i32);
    let req_workers = payload
        .get("php_max_workers")
        .and_then(|v| v.as_i64())
        .map(|v| v as i32);
    let connect_existing = payload
        .get("connect_existing")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let custom_root = payload
        .get("document_root")
        .or_else(|| payload.get("root_path"))
        .and_then(|v| v.as_str());
    let stream = payload.get("stream").and_then(|v| v.as_bool()).unwrap_or(false);
    let requested_db_engine = payload
        .get("db_engine")
        .and_then(|v| v.as_str())
        .unwrap_or("sqlite")
        .to_string();

    #[cfg(not(test))]
    if runtime == "node" && state::find_node_binary().is_none() {
        return json_err(StatusCode::BAD_REQUEST, "Node.js was not found. Install Node.js LTS from System -> Modules (or install Node.js on PATH) and try again.");
    }

    match state.create_site_with_options(domain, Some(runtime), php, custom_root, app_command, proxy_port) {
        Ok(mut site) => {
            let effective_preset = cms.or(preset).unwrap_or("generic");
            if let Some(p) = cms.or(preset).filter(|s| !s.is_empty() && *s != "generic") {
                state.update_site_preset(&site.id, p);
            }
            let (def_upload, def_mem, def_workers) = match (runtime, effective_preset) {
                ("php", "wordpress") => (128, 256, 8),
                ("php", "laravel") => (64, 256, 8),
                ("php", "codeigniter") => (64, 128, 6),
                _ => (64, 256, 4),
            };
            if let Ok(updated) = state.update_site_limits(
                &site.id,
                Some(req_upload_mb.unwrap_or(def_upload)),
                Some(req_memory_mb.unwrap_or(def_mem)),
                Some(req_workers.unwrap_or(def_workers)),
            ) {
                site = updated;
            }
            let site_dir = state.site_dir(&site);
            let existing_wp = connect_existing && wordpress::inspect_site_folder(&site_dir).is_wordpress;
            let wants_wp = !connect_existing
                && !existing_wp
                && site.runtime == "php"
                && (cms == Some("wordpress") || preset == Some("wordpress"));
            let wants_framework = !connect_existing
                && !wants_wp
                && site.runtime == "php"
                && matches!(
                    cms,
                    Some("laravel" | "codeigniter" | "symfony" | "drupal" | "joomla")
                );
            let prov_key = format!("site:{}", site.id);

            let wp_req = wordpress::InstallWpRequest {
                admin_user: payload.get("admin_user").and_then(|v| v.as_str()).map(|s| s.to_string()),
                admin_pass: payload
                    .get("admin_password")
                    .or_else(|| payload.get("admin_pass"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string()),
                admin_email: payload.get("admin_email").and_then(|v| v.as_str()).map(|s| s.to_string()),
                title: payload
                    .get("site_title")
                    .or_else(|| payload.get("title"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string()),
                url: Some(format!("http://{}", site.domain)),
                db_engine: Some(requested_db_engine.clone()),
                db_port: state.get_mariadb_port(),
                php_version: Some(site.php_version.clone()),
            };

            if stream && wants_wp {
                state.push_install_progress(
                    &prov_key,
                    "dir",
                    &format!("Created local site folder: {}", site_dir.display()),
                    "done",
                    None,
                    None,
                    false,
                );
                state.push_install_progress(
                    &prov_key,
                    "hosts",
                    &format!("Registered {} in Windows hosts & local SSL", site.domain),
                    "done",
                    None,
                    None,
                    false,
                );
                state.push_install_progress(
                    &prov_key,
                    "cms",
                    &format!("Checking local WordPress archive cache for {}...", site.domain),
                    "in_progress",
                    Some(0),
                    None,
                    false,
                );

                let bg_state = state.clone();
                let bg_site_id = site.id.clone();
                let bg_domain = site.domain.clone();
                let bg_php = site.php_version.clone();
                let mut bg_wp_req = wp_req;
                let prov_key_bg = prov_key.clone();
                tokio::spawn(async move {
                    if let Err(e) = frameworks::ensure_php_version_installed(&bg_php, |step, lbl, st, pct| {
                        bg_state.push_install_progress(&prov_key_bg, step, lbl, st, pct, None, false);
                    })
                    .await
                    {
                        bg_state.push_install_progress(
                            &prov_key_bg,
                            "complete",
                            &format!("PHP {} install failed: {}", bg_php, e),
                            "error",
                            None,
                            Some(&e),
                            true,
                        );
                        return;
                    }
                    let use_mariadb = bg_wp_req.db_engine.as_deref() == Some("mariadb");
                    if use_mariadb {
                        if bg_state.get_mariadb_port().is_none() {
                            if let Err(e) = mariadb::install_mariadb_with_progress(|step, lbl, pct, msg| {
                                bg_state.push_install_progress(
                                    &prov_key_bg,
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
                                bg_state.push_install_progress(
                                    &prov_key_bg,
                                    "complete",
                                    &format!("MariaDB install failed: {}", e),
                                    "error",
                                    None,
                                    Some(&e),
                                    true,
                                );
                                return;
                            }
                            let start_res = tokio::task::spawn_blocking({
                                let st = bg_state.clone();
                                move || st.start_mariadb()
                            })
                            .await;
                            match start_res {
                                Ok(Ok(p)) => bg_wp_req.db_port = Some(p),
                                Ok(Err(e)) => {
                                    bg_state.push_install_progress(
                                        &prov_key_bg,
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
                                    let msg = e.to_string();
                                    bg_state.push_install_progress(
                                        &prov_key_bg,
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
                        } else {
                            bg_wp_req.db_port = bg_state.get_mariadb_port();
                        }
                    }

                    if let Err(e) = wordpress::ensure_wp_archives_with_progress(!use_mariadb, |step, lbl, pct, msg| {
                        bg_state.push_install_progress(
                            &prov_key_bg,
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
                        bg_state.push_install_progress(
                            &prov_key_bg,
                            "complete",
                            &format!("WordPress download failed: {}", e),
                            "error",
                            None,
                            Some(&e),
                            true,
                        );
                        return;
                    }

                    let db_label = if use_mariadb { "MariaDB" } else { "SQLite" };
                    bg_state.push_install_progress(
                        &prov_key_bg,
                        "cms",
                        "WordPress Core archive ready (cached locally)",
                        "done",
                        None,
                        None,
                        false,
                    );

                    let dom_cl = bg_domain.clone();
                    let req_cl = bg_wp_req.clone();
                    let sd_cl = site_dir.clone();
                    let st_cb = bg_state.clone();
                    let pk_cb = prov_key_bg.clone();
                    let install_res = tokio::task::spawn_blocking(move || {
                        wordpress::with_site_php_version(req_cl.php_version.as_deref(), || {
                            wordpress::install_site_wordpress_with_progress(&sd_cl, &dom_cl, &req_cl, |step, lbl, status, pct| {
                                st_cb.push_install_progress(&pk_cb, step, lbl, status, pct, None, false);
                            })
                        })
                    })
                    .await;

                    match install_res {
                        Ok(Ok(_)) => {
                            let _ = bg_state.ensure_site_ssl(&bg_domain);
                            let _ = bg_state.start_site(&bg_site_id);
                            let port = bg_state.get_router_config().active_port;
                            let url = if port == 80 {
                                format!("http://{}", bg_domain)
                            } else {
                                format!("http://{}:{}", bg_domain, port)
                            };
                            bg_state.record_event(
                                "create_site",
                                "site",
                                &bg_domain,
                                "WordPress Site Created",
                                &format!("Created local WordPress site {} (PHP {}, {})", url, bg_php, db_label),
                                "success",
                            );
                            bg_state.push_install_progress(
                                &prov_key_bg,
                                "php",
                                &format!("Started local PHP {} worker & HTTP/HTTPS router", bg_php),
                                "done",
                                None,
                                None,
                                false,
                            );
                            bg_state.push_install_progress(
                                &prov_key_bg,
                                "complete",
                                &format!("WordPress is live at {}", url),
                                "done",
                                None,
                                None,
                                true,
                            );
                        }
                        Ok(Err(e)) => {
                            bg_state.record_event(
                                "install_wordpress_error",
                                "site",
                                &bg_domain,
                                "WordPress Install Failed",
                                &e,
                                "critical",
                            );
                            bg_state.push_install_progress(
                                &prov_key_bg,
                                "cms",
                                "WordPress setup failed",
                                "error",
                                None,
                                Some(&e),
                                false,
                            );
                            bg_state.push_install_progress(
                                &prov_key_bg,
                                "complete",
                                &format!("Site created, but WordPress install failed: {}", e),
                                "error",
                                None,
                                Some(&e),
                                true,
                            );
                        }
                        Err(e) => {
                            let msg = e.to_string();
                            bg_state.push_install_progress(
                                &prov_key_bg,
                                "complete",
                                &format!("WordPress worker panicked: {}", msg),
                                "error",
                                None,
                                Some(&msg),
                                true,
                            );
                        }
                    }
                });

                let fresh = state.get_site(&site.id).unwrap_or(site);
                return Json(fresh).into_response();
            }

            if stream && !connect_existing && !wants_wp {
                state.push_install_progress(
                    &prov_key,
                    "dir",
                    &format!("Created local site folder: {}", site_dir.display()),
                    "done",
                    None,
                    None,
                    false,
                );
                state.push_install_progress(
                    &prov_key,
                    "hosts",
                    &format!("Registered {} in Windows hosts & local SSL", site.domain),
                    "done",
                    None,
                    None,
                    false,
                );

                let bg_state = state.clone();
                let bg_site_id = site.id.clone();
                let bg_domain = site.domain.clone();
                let bg_runtime = site.runtime.clone();
                let bg_php = site.php_version.clone();
                let bg_app_cmd = site.app_command.clone();
                let bg_site_dir = site_dir.clone();
                let bg_cms = cms.map(|s| s.to_string());
                let bg_cms_version = cms_version.clone();
                let bg_title = payload
                    .get("site_title")
                    .or_else(|| payload.get("title"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let bg_db_engine = requested_db_engine.clone();
                let prov_key_bg = prov_key.clone();

                tokio::spawn(async move {
                    let mut php_exe_opt: Option<std::path::PathBuf> = None;
                    if bg_runtime == "php" {
                        match frameworks::ensure_php_version_installed(&bg_php, |step, lbl, st, pct| {
                            bg_state.push_install_progress(&prov_key_bg, step, lbl, st, pct, None, false);
                        })
                        .await
                        {
                            Ok(p) => php_exe_opt = Some(p),
                            Err(e) => {
                                bg_state.push_install_progress(
                                    &prov_key_bg,
                                    "complete",
                                    &format!("PHP {} install failed: {}", bg_php, e),
                                    "error",
                                    None,
                                    Some(&e),
                                    true,
                                );
                                return;
                            }
                        }
                    }

                    let ssl_ready = bg_state.ensure_site_ssl(&bg_domain).is_ok()
                        && bg_state.get_ssl_port().is_some();

                    if wants_framework {
                        if let (Some(cms_name), Some(php_exe)) = (bg_cms.as_deref(), php_exe_opt.as_deref()) {
                            if bg_db_engine == "mariadb" && bg_state.get_mariadb_port().is_none() {
                                let _ = bg_state.start_mariadb();
                            }
                            let db_port = bg_state.get_mariadb_port();
                            if let Err(e) = frameworks::install_framework_with_progress(
                                cms_name,
                                bg_cms_version.as_deref(),
                                &bg_site_dir,
                                &bg_domain,
                                php_exe,
                                bg_title.as_deref(),
                                &bg_db_engine,
                                db_port,
                                ssl_ready,
                                |step, lbl, st, pct| {
                                    bg_state.push_install_progress(&prov_key_bg, step, lbl, st, pct, None, false);
                                },
                            )
                            .await
                            {
                                bg_state.record_event(
                                    "install_framework_error",
                                    "site",
                                    &bg_domain,
                                    &format!("{} Install Failed", cms_name),
                                    &e,
                                    "critical",
                                );
                                bg_state.push_install_progress(
                                    &prov_key_bg,
                                    "complete",
                                    &format!("{} install failed: {}", cms_name, e),
                                    "error",
                                    None,
                                    Some(&e),
                                    true,
                                );
                                return;
                            }
                        }
                    }

                    if !ssl_ready {
                        let _ = bg_state.ensure_site_ssl(&bg_domain);
                    }
                    bg_state.stop_domain_workers(&bg_domain);
                    let _ = bg_state.start_site(&bg_site_id);
                    let port = bg_state.get_router_config().active_port;
                    let url = if port == 80 {
                        format!("http://{}", bg_domain)
                    } else {
                        format!("http://{}:{}", bg_domain, port)
                    };
                    let runtime_desc = match bg_runtime.as_str() {
                        "node" => format!("Node.js ({})", bg_app_cmd.as_deref().unwrap_or("npm start")),
                        "static" => "Static HTTP".to_string(),
                        "proxy" => "Reverse Proxy".to_string(),
                        _ => format!("PHP {}", bg_php),
                    };
                    bg_state.record_event(
                        "create_site",
                        "site",
                        &bg_domain,
                        "Site Created",
                        &format!("Created local site {} ({})", url, runtime_desc),
                        "success",
                    );
                    bg_state.push_install_progress(
                        &prov_key_bg,
                        "runtime",
                        &format!("Started {} worker & local router", runtime_desc),
                        "done",
                        None,
                        None,
                        false,
                    );
                    bg_state.push_install_progress(
                        &prov_key_bg,
                        "complete",
                        &format!("{} is live at {}", bg_domain, url),
                        "done",
                        None,
                        None,
                        true,
                    );
                });

                let fresh = state.get_site(&site.id).unwrap_or(site);
                return Json(fresh).into_response();
            }

            if stream && connect_existing && !wants_wp {
                let insp = wordpress::inspect_site_folder(&site_dir);
                if insp.is_wordpress {
                    let _ = wordpress::sanitize_plesk_maintenance_dropin(&site_dir, &site.domain);
                }
                state.append_install_progress(
                    &prov_key,
                    "folder",
                    &format!("Connected existing {} folder", insp.detected_type.to_uppercase()),
                    "done",
                    Some(100),
                    Some(&format!(
                        "Path: {} ({} items, type: {}{})",
                        site_dir.display(),
                        insp.file_count,
                        insp.detected_type,
                        insp.wp_version
                            .as_deref()
                            .map(|v| format!(", WordPress v{}", v))
                            .unwrap_or_default()
                    )),
                    false,
                );
                let ssl_ok = state.ensure_site_ssl(&site.domain).is_ok();
                state.append_install_progress(
                    &prov_key,
                    "hosts",
                    &format!("Registered {} in Windows hosts & local SSL", site.domain),
                    "done",
                    Some(100),
                    Some(&format!(
                        "Hosts entry 127.0.0.1 {} synced | Local SSL {}",
                        site.domain,
                        if ssl_ok { "ready" } else { "skipped" }
                    )),
                    false,
                );
                let started_site = state
                    .start_site(&site.id)
                    .unwrap_or_else(|_| state.get_site(&site.id).unwrap_or(site.clone()));
                let url = state.format_site_url(&started_site);
                let runtime_desc = match started_site.runtime.as_str() {
                    "node" => format!(
                        "Node.js ({})",
                        started_site.app_command.as_deref().unwrap_or("npm start")
                    ),
                    "static" => "Static HTTP".to_string(),
                    "proxy" => format!("Proxy (:{})", started_site.proxy_port.unwrap_or(0)),
                    _ => format!("PHP {}", started_site.php_version),
                };
                state.append_install_progress(
                    &prov_key,
                    "runtime",
                    &format!("Started {} worker & router", runtime_desc),
                    "done",
                    Some(100),
                    Some(&format!(
                        "Runtime: {} | Worker port: {}",
                        runtime_desc,
                        state
                            .get_site_worker_port(&started_site.domain)
                            .map(|p| p.to_string())
                            .unwrap_or_else(|| "router".into())
                    )),
                    false,
                );
                state.record_event(
                    "create_site",
                    "site",
                    &started_site.domain,
                    "Existing Site Connected",
                    &format!("Connected existing site {} ({})", url, runtime_desc),
                    "success",
                );
                state.append_install_progress(
                    &prov_key,
                    "complete",
                    &format!("{} is live at {}", started_site.domain, url),
                    "done",
                    Some(100),
                    Some(&format!("Connected existing website without overwriting files. Live URL: {}", url)),
                    true,
                );
                return Json(started_site).into_response();
            }

            let mut wp_failed = false;
            if wants_wp {
                let mut sync_req = wp_req;
                if requested_db_engine == "mariadb" && state.get_mariadb_port().is_none() {
                    let _ = state.start_mariadb();
                    sync_req.db_port = state.get_mariadb_port();
                }
                if let Err(e) = wordpress::install_site_wordpress(&site_dir, &site.domain, &sync_req) {
                    wp_failed = true;
                    state.record_event(
                        "install_wordpress_error",
                        "site",
                        domain,
                        "WordPress Install Failed",
                        &e,
                        "critical",
                    );
                }
            }
            if !wp_failed {
                let runtime_desc = match site.runtime.as_str() {
                    "node" => format!("Node.js ({})", site.app_command.as_deref().unwrap_or("npm start")),
                    "static" => "Static".to_string(),
                    "proxy" => format!("Proxy (:{} )", site.proxy_port.unwrap_or(0)),
                    _ => format!("PHP {}", site.php_version),
                };
                state.record_event(
                    "create_site",
                    "site",
                    domain,
                    "Site Created",
                    &format!("Created local site http://{} ({})", domain, runtime_desc),
                    "success",
                );
            }
            let site = state.start_site(&site.id).unwrap_or_else(|_| state.get_site(&site.id).unwrap_or(site));
            state.invalidate_metrics_overview_cache();
            Json(site).into_response()
        }
        Err(err) => {
            let status = if err.to_lowercase().contains("already exists") {
                StatusCode::CONFLICT
            } else {
                StatusCode::BAD_REQUEST
            };
            json_err(status, err)
        }
    }
}

pub(crate) async fn delete_site_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(params): Query<std::collections::HashMap<String, String>>,
) -> Json<serde_json::Value> {
    let keep_files = params
        .get("keep_files")
        .map(|v| v == "true" || v == "1")
        .unwrap_or(false);
    let domain = state.get_site(&id).map(|s| s.domain).unwrap_or_else(|| id.clone());
    let st_del = state.clone();
    let id_del = id.clone();
    let ok = tokio::task::spawn_blocking(move || {
        if keep_files {
            st_del.unregister_site_keep_files(&id_del)
        } else {
            st_del.delete_site(&id_del)
        }
    })
    .await
    .unwrap_or(false);
    if ok {
        let thumb_dir = state.config_dir.join("thumbnails");
        let safe_dom = crate::state::sanitize_thumb_domain_key(&domain);
        let _ = std::fs::remove_file(thumb_dir.join(format!("{}.bin", safe_dom)));
        let _ = std::fs::remove_file(thumb_dir.join(format!("{}.ct", safe_dom)));
        state.record_event(
            if keep_files { "unregister_site" } else { "delete_site" },
            "site",
            &domain,
            if keep_files { "Site Unregistered" } else { "Site Deleted" },
            &format!(
                "{} local site {}",
                if keep_files { "Unregistered" } else { "Deleted" },
                domain
            ),
            "info",
        );
    }
    Json(serde_json::json!({ "success": ok, "kept_files": keep_files }))
}

pub(crate) fn sanitize_thumb_domain_key(domain: &str) -> String {
    crate::state::sanitize_thumb_domain_key(domain)
}

pub(crate) fn is_local_thumbnail_domain(domain: &str) -> bool {
    let lower = domain.trim().to_ascii_lowercase();
    lower == "localhost"
        || lower.ends_with(".local")
        || lower.ends_with(".test")
        || lower.ends_with(".localhost")
        || lower.ends_with(".lan")
        || lower.starts_with("127.")
        || !lower.contains('.')
}

pub(crate) fn extract_html_icon_or_og_url(html: &str) -> Option<(Option<String>, Option<String>)> {
    let lower = html.to_ascii_lowercase();
    let title = lower.find("<title>").and_then(|start| {
        let after = start + 7;
        lower[after..].find("</title>").map(|end| {
            html[after..after + end]
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        })
    });

    let extract_attr = |tag: &str, attr: &str| -> Option<String> {
        let tag_low = tag.to_ascii_lowercase();
        let idx = tag_low.find(attr)?;
        let rest = tag[idx + attr.len()..].trim_start();
        let after_eq = rest.strip_prefix('=')?.trim_start();
        let q = after_eq.chars().next()?;
        if q == '"' || q == '\'' {
            let inner = &after_eq[1..];
            inner.find(q).map(|end| inner[..end].trim().to_string())
        } else {
            None
        }
    };

    let mut image_url: Option<String> = None;
    for part in html.split('<').skip(1) {
        let tag_end = part.find('>').unwrap_or(part.len());
        let tag = &part[..tag_end];
        let tl = tag.to_ascii_lowercase();
        if tl.starts_with("meta")
            && (tl.contains("og:image") || tl.contains("twitter:image"))
        {
            if let Some(u) = extract_attr(tag, "content") {
                if !u.is_empty() {
                    image_url = Some(u);
                    break;
                }
            }
        }
        if tl.starts_with("link")
            && (tl.contains("apple-touch-icon") || tl.contains("icon"))
            && image_url.is_none()
        {
            if let Some(u) = extract_attr(tag, "href") {
                if !u.is_empty() {
                    image_url = Some(u);
                }
            }
        }
    }

    Some((title, image_url))
}

pub(crate) fn build_svg_site_preview(domain: &str, title: Option<&str>, badge: &str, running: bool) -> Vec<u8> {
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    };
    let clean_dom = esc(domain);
    let display_title = esc(
        title
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(domain),
    );
    let initial = esc(
        domain
            .chars()
            .next()
            .map(|c| c.to_ascii_uppercase().to_string())
            .as_deref()
            .unwrap_or("W"),
    );
    let badge_esc = esc(badge);
    let dot_color = if running { "#34d399" } else { "#94a3b8" };
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="600" height="320" viewBox="0 0 600 320">
  <defs>
    <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="#0f172a"/>
      <stop offset="55%" stop-color="#1e293b"/>
      <stop offset="100%" stop-color="#111827"/>
    </linearGradient>
    <linearGradient id="accent" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="#ea580c"/>
      <stop offset="100%" stop-color="#f97316"/>
    </linearGradient>
  </defs>
  <rect width="600" height="320" fill="url(#bg)"/>
  <rect x="0" y="0" width="600" height="36" fill="#0b1120"/>
  <circle cx="20" cy="18" r="5" fill="#ef4444"/>
  <circle cx="36" cy="18" r="5" fill="#f59e0b"/>
  <circle cx="52" cy="18" r="5" fill="#22c55e"/>
  <rect x="74" y="8" width="380" height="20" rx="6" fill="#1e293b"/>
  <text x="86" y="22" font-family="ui-monospace,SFMono-Regular,Menlo,monospace" font-size="11" fill="#cbd5e1">{clean_dom}</text>
  <circle cx="545" cy="18" r="4" fill="{dot_color}"/>
  <rect x="34" y="64" width="62" height="62" rx="14" fill="url(#accent)"/>
  <text x="65" y="106" text-anchor="middle" font-family="system-ui,-apple-system,Segoe UI,sans-serif" font-size="30" font-weight="700" fill="#ffffff">{initial}</text>
  <text x="114" y="92" font-family="system-ui,-apple-system,Segoe UI,sans-serif" font-size="22" font-weight="700" fill="#f8fafc">{display_title}</text>
  <text x="114" y="118" font-family="ui-monospace,SFMono-Regular,Menlo,monospace" font-size="13" fill="#94a3b8">{clean_dom}  ·  {badge_esc}</text>
  <rect x="34" y="152" width="532" height="128" rx="10" fill="#0b1120" stroke="#334155" stroke-width="1"/>
  <rect x="54" y="174" width="220" height="16" rx="4" fill="#1e293b"/>
  <rect x="54" y="204" width="440" height="10" rx="4" fill="#1e293b" opacity="0.8"/>
  <rect x="54" y="224" width="360" height="10" rx="4" fill="#1e293b" opacity="0.65"/>
  <rect x="54" y="248" width="120" height="16" rx="6" fill="#ea580c" opacity="0.85"/>
</svg>"##
    );
    svg.into_bytes()
}

pub(crate) fn allowed_desktop_thumbnail_raster_ct(raw: &str) -> Option<&'static str> {
    let media = raw.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    match media.as_str() {
        "image/png" => Some("image/png"),
        "image/jpeg" | "image/jpg" => Some("image/jpeg"),
        "image/webp" => Some("image/webp"),
        "image/gif" => Some("image/gif"),
        "image/x-icon" | "image/vnd.microsoft.icon" => Some("image/x-icon"),
        _ => None,
    }
}

pub(crate) fn is_safe_external_thumbnail_url(url: &str) -> bool {
    let trimmed = url.trim();
    let Some(rest) = trimmed.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let host = if authority.starts_with('[') {
        authority.split(']').next().unwrap_or("").trim_start_matches('[')
    } else {
        authority.split(':').next().unwrap_or("")
    };
    let lower = host.to_ascii_lowercase();
    if lower.is_empty()
        || lower == "localhost"
        || lower.ends_with(".localhost")
        || lower.ends_with(".local")
        || lower.ends_with(".internal")
    {
        return false;
    }
    if let Ok(ip) = lower.parse::<std::net::IpAddr>() {
        return match ip {
            std::net::IpAddr::V4(v4) => {
                let o = v4.octets();
                !(v4.is_loopback()
                    || v4.is_private()
                    || v4.is_link_local()
                    || v4.is_unspecified()
                    || v4.is_broadcast()
                    || v4.is_multicast()
                    || o[0] == 0
                    || o[0] == 169
                    || (o[0] == 100 && (o[1] & 0xC0) == 0x40)
                    || o[0] >= 240)
            }
            std::net::IpAddr::V6(v6) => {
                let seg = v6.segments();
                !(v6.is_loopback()
                    || v6.is_unspecified()
                    || v6.is_multicast()
                    || (seg[0] & 0xfe00) == 0xfc00
                    || (seg[0] & 0xffc0) == 0xfe80)
            }
        };
    }
    true
}

const MAX_DESKTOP_THUMBNAIL_BYTES: usize = 2 * 1024 * 1024;
const DESKTOP_THUMBNAIL_RASTER_TTL: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 60 * 60);
const DESKTOP_THUMBNAIL_SVG_TTL: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

fn desktop_thumb_local_client() -> Option<&'static reqwest::Client> {
    static CLIENT: std::sync::OnceLock<Option<reqwest::Client>> = std::sync::OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(6))
                .redirect(reqwest::redirect::Policy::none())
                .user_agent("DockPanel-ThumbnailFetcher/1.0")
                .build()
                .ok()
        })
        .as_ref()
}

fn desktop_thumb_external_client() -> Option<&'static reqwest::Client> {
    static CLIENT: std::sync::OnceLock<Option<reqwest::Client>> = std::sync::OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .timeout(std::time::Duration::from_millis(2500))
                .user_agent("DockPanel-ThumbnailFetcher/1.0")
                .build()
                .ok()
        })
        .as_ref()
}

fn has_inline_svg_event_handler(lower_svg: &str) -> bool {
    for tag in lower_svg.split('<').skip(1) {
        let header = tag.split('>').next().unwrap_or("");
        let bytes = header.as_bytes();
        let mut i = 0;
        while i + 3 < bytes.len() {
            let prev_is_sep = i == 0 || bytes[i - 1].is_ascii_whitespace() || bytes[i - 1] == b'/';
            if prev_is_sep && bytes[i] == b'o' && bytes[i + 1] == b'n' && bytes[i + 2].is_ascii_alphabetic() {
                let mut j = i + 2;
                while j < bytes.len() && bytes[j].is_ascii_alphabetic() {
                    j += 1;
                }
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'=' {
                    return true;
                }
            }
            i += 1;
        }
    }
    false
}

/// Verifies a cached fallback SVG was produced in our fixed preview envelope and contains
/// no script/event-handler payloads, keeping stored SVG XSS protection intact.
pub(crate) fn is_safe_cached_fallback_svg(bytes: &[u8]) -> bool {
    if bytes.is_empty() || bytes.len() > 32 * 1024 {
        return false;
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let trimmed = text.trim();
    if !trimmed.starts_with(r#"<svg xmlns="http://www.w3.org/2000/svg" width="600" height="320" viewBox="0 0 600 320">"#)
        || !trimmed.ends_with("</svg>")
    {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("<script")
        || lower.contains("javascript:")
        || lower.contains("<foreignobject")
        || lower.contains("<iframe")
        || lower.contains("<object")
        || lower.contains("<embed")
        || lower.contains("data:text/html")
        || has_inline_svg_event_handler(&lower)
    {
        return false;
    }
    true
}

fn is_file_within_ttl(meta: &std::fs::Metadata, ttl: std::time::Duration) -> bool {
    meta.modified()
        .ok()
        .and_then(|m| m.elapsed().ok())
        .is_some_and(|age| age < ttl)
}

fn raster_ct_from_path(path: &std::path::Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        "ico" => Some("image/x-icon"),
        _ => None,
    }
}

fn read_bounded_raster_file(path: &std::path::Path, ct: &'static str) -> Option<(Vec<u8>, &'static str)> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() as usize > MAX_DESKTOP_THUMBNAIL_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    if bytes.is_empty() || bytes.len() > MAX_DESKTOP_THUMBNAIL_BYTES {
        return None;
    }
    Some((bytes, ct))
}

/// Inspects a local site's docroot on disk for favicon/apple-touch-icon files and
/// static `index.html` metadata without waking sleeping PHP/Node workers.
pub(crate) fn lookup_local_site_thumbnail_on_disk(
    doc_root: &std::path::Path,
    base_root: &std::path::Path,
) -> (Option<(Vec<u8>, &'static str)>, Option<String>) {
    let mut roots: Vec<&std::path::Path> = Vec::new();
    roots.push(doc_root);
    if base_root != doc_root {
        roots.push(base_root);
    }

    for root in &roots {
        for (name, ct) in [
            ("apple-touch-icon.png", "image/png"),
            ("favicon.png", "image/png"),
            ("favicon.ico", "image/x-icon"),
        ] {
            let candidate = root.join(name);
            if let Some(hit) = read_bounded_raster_file(&candidate, ct) {
                return (Some(hit), None);
            }
        }
    }

    let mut detected_title: Option<String> = None;
    for root in &roots {
        let index_html = root.join("index.html");
        let Ok(meta) = std::fs::metadata(&index_html) else {
            continue;
        };
        if !meta.is_file() || meta.len() > 512 * 1024 {
            continue;
        }
        let Ok(html) = std::fs::read_to_string(&index_html) else {
            continue;
        };
        let Some((title, img_rel)) = extract_html_icon_or_og_url(&html) else {
            continue;
        };
        if detected_title.is_none() {
            detected_title = title;
        }
        if let Some(rel) = img_rel {
            let trimmed = rel.split(['?', '#']).next().unwrap_or("").trim();
            if trimmed.is_empty()
                || trimmed.starts_with("http://")
                || trimmed.starts_with("https://")
                || trimmed.starts_with("//")
                || trimmed.starts_with("data:")
                || trimmed.contains("..")
            {
                continue;
            }
            let rel_clean = trimmed.trim_start_matches(['/', '\\']);
            if rel_clean.is_empty() {
                continue;
            }
            let candidate = root.join(rel_clean);
            let (Ok(canon_root), Ok(canon_cand)) = (root.canonicalize(), candidate.canonicalize()) else {
                continue;
            };
            if !canon_cand.starts_with(&canon_root) {
                continue;
            }
            if let Some(ct) = raster_ct_from_path(&canon_cand) {
                if let Some(hit) = read_bounded_raster_file(&canon_cand, ct) {
                    return (Some(hit), detected_title);
                }
            }
        }
    }

    (None, detected_title)
}

pub(crate) async fn site_thumbnail_handler(
    State(state): State<Arc<AppState>>,
    Query(params): Query<std::collections::HashMap<String, String>>,
) -> Response {
    const THUMB_CSP: &str = "default-src 'none'; sandbox";

    let raw_domain = params.get("domain").map(String::as_str).unwrap_or("").trim();
    if raw_domain.is_empty() || raw_domain.contains("..") {
        return (StatusCode::BAD_REQUEST, "Invalid domain").into_response();
    }
    let clean_key = sanitize_thumb_domain_key(raw_domain);
    let force_refresh = params
        .get("refresh")
        .map(|v| {
            let t = v.trim();
            t == "1" || t.eq_ignore_ascii_case("true") || t.eq_ignore_ascii_case("yes")
        })
        .unwrap_or(false);

    let thumb_dir = state.config_dir.join("thumbnails");
    let _ = tokio::fs::create_dir_all(&thumb_dir).await;
    let bin_path = thumb_dir.join(format!("{}.bin", clean_key));
    let ct_path = thumb_dir.join(format!("{}.ct", clean_key));

    // Serve from persistent local cache immediately unless manually refreshed or expired
    if !force_refresh {
        if let (Ok(meta), Ok(bytes), Ok(raw_ct)) = (
            tokio::fs::metadata(&bin_path).await,
            tokio::fs::read(&bin_path).await,
            tokio::fs::read_to_string(&ct_path).await,
        ) {
            if !bytes.is_empty() && bytes.len() <= MAX_DESKTOP_THUMBNAIL_BYTES {
                if let Some(ct) = allowed_desktop_thumbnail_raster_ct(&raw_ct) {
                    if is_file_within_ttl(&meta, DESKTOP_THUMBNAIL_RASTER_TTL) {
                        return (
                            [
                                (axum::http::header::CONTENT_TYPE, ct.to_string()),
                                (
                                    axum::http::header::CACHE_CONTROL,
                                    "public, max-age=604800".to_string(),
                                ),
                                (
                                    axum::http::header::CONTENT_SECURITY_POLICY,
                                    THUMB_CSP.to_string(),
                                ),
                                (
                                    axum::http::header::X_CONTENT_TYPE_OPTIONS,
                                    "nosniff".to_string(),
                                ),
                            ],
                            bytes,
                        )
                            .into_response();
                    }
                } else if raw_ct.trim().eq_ignore_ascii_case("image/svg+xml")
                    && is_safe_cached_fallback_svg(&bytes)
                    && is_file_within_ttl(&meta, DESKTOP_THUMBNAIL_SVG_TTL)
                {
                    return (
                        [
                            (axum::http::header::CONTENT_TYPE, "image/svg+xml".to_string()),
                            (
                                axum::http::header::CACHE_CONTROL,
                                "public, max-age=86400".to_string(),
                            ),
                            (
                                axum::http::header::CONTENT_SECURITY_POLICY,
                                THUMB_CSP.to_string(),
                            ),
                            (
                                axum::http::header::X_CONTENT_TYPE_OPTIONS,
                                "nosniff".to_string(),
                            ),
                        ],
                        bytes,
                    )
                        .into_response();
                }
            }
        }
    }

    let site_opt = state
        .get_site(raw_domain)
        .or_else(|| state.get_site(&clean_key))
        .or_else(|| state.resolve_site_by_host(&clean_key));

    let mut fetched: Option<(Vec<u8>, &'static str)> = None;
    let mut detected_title: Option<String> = None;

    let local_port = state.get_router_config().active_port;
    let is_local = is_local_thumbnail_domain(raw_domain) || site_opt.is_some();

    if is_local {
        if let Some(ref site) = site_opt {
            let doc_root = state.effective_php_doc_root(site);
            let base_root = state.site_dir(site);
            if let Ok((disk_hit, disk_title)) = tokio::task::spawn_blocking(move || {
                lookup_local_site_thumbnail_on_disk(&doc_root, &base_root)
            })
            .await
            {
                if disk_title.is_some() {
                    detected_title = disk_title;
                }
                if disk_hit.is_some() {
                    fetched = disk_hit;
                }
            }
        }

        // Only probe 127.0.0.1:{local_port} for static sites or sites whose worker is
        // already running; never wake sleeping on-demand PHP/Node pools for a thumbnail.
        let allow_http_probe = match site_opt.as_ref() {
            Some(site) => {
                site.enabled
                    && site.status == "active"
                    && (site.runtime == "static" || state.is_site_worker_running(&site.domain))
            }
            None => true,
        };

        if fetched.is_none() && allow_http_probe {
            if let Some(c) = desktop_thumb_local_client() {
                let probe_url = format!("http://127.0.0.1:{}/", local_port);
                let local_origin_prefix = format!("http://127.0.0.1:{}/", local_port);
                if let Ok(resp) = c.get(&probe_url).header("Host", raw_domain).send().await {
                    if let Ok(html) = resp.text().await {
                        if let Some((t, img_rel)) = extract_html_icon_or_og_url(&html) {
                            if detected_title.is_none() || t.is_some() {
                                detected_title = t.or(detected_title);
                            }
                            if let Some(rel) = img_rel {
                                let img_url = if rel.starts_with("https://") {
                                    Some(rel)
                                } else if rel.starts_with("//") {
                                    Some(format!("https:{}", rel))
                                } else if rel.starts_with('/') {
                                    Some(format!("http://127.0.0.1:{}{}", local_port, rel))
                                } else if !rel.starts_with("http://") {
                                    Some(format!("http://127.0.0.1:{}/{}", local_port, rel))
                                } else {
                                    None
                                };
                                if let Some(u) = img_url {
                                    let is_own_router = u.starts_with(&local_origin_prefix);
                                    if is_own_router || is_safe_external_thumbnail_url(&u) {
                                        let req_b = if is_own_router {
                                            c.get(&u).header("Host", raw_domain)
                                        } else {
                                            c.get(&u)
                                        };
                                        if let Ok(r2) = req_b.send().await {
                                            if r2.status().is_success()
                                                && !r2
                                                    .content_length()
                                                    .is_some_and(|l| l as usize > MAX_DESKTOP_THUMBNAIL_BYTES)
                                            {
                                                let ct_opt = r2
                                                    .headers()
                                                    .get(reqwest::header::CONTENT_TYPE)
                                                    .and_then(|v| v.to_str().ok())
                                                    .and_then(allowed_desktop_thumbnail_raster_ct);
                                                if let Some(ct) = ct_opt {
                                                    if let Ok(b) = r2.bytes().await {
                                                        if b.len() > 256 && b.len() <= MAX_DESKTOP_THUMBNAIL_BYTES {
                                                            fetched = Some((b.to_vec(), ct));
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if fetched.is_none() && !is_local_thumbnail_domain(raw_domain) {
        if let Some(c) = desktop_thumb_external_client() {
            let candidates = [
                format!("https://api.microlink.io?url=https%3A%2F%2F{}&screenshot=true&meta=false&embed=screenshot.url", clean_key),
                format!("https://image.thum.io/get/width/600/crop/400/noanimate/https://{}", clean_key),
                format!("https://unavatar.io/{}?fallback=false", clean_key),
                format!("https://www.google.com/s2/favicons?domain={}&sz=128", clean_key),
            ];
            let mut set = tokio::task::JoinSet::new();
            for url in candidates {
                let client = c.clone();
                set.spawn(async move {
                    let resp = client
                        .get(&url)
                        .timeout(std::time::Duration::from_millis(2500))
                        .send()
                        .await
                        .ok()?;
                    if !resp.status().is_success()
                        || resp
                            .content_length()
                            .is_some_and(|l| l as usize > MAX_DESKTOP_THUMBNAIL_BYTES)
                    {
                        return None;
                    }
                    let ct = resp
                        .headers()
                        .get(reqwest::header::CONTENT_TYPE)
                        .and_then(|v| v.to_str().ok())
                        .and_then(allowed_desktop_thumbnail_raster_ct)?;
                    let b = resp.bytes().await.ok()?;
                    if b.len() > 256 && b.len() <= MAX_DESKTOP_THUMBNAIL_BYTES {
                        Some((b.to_vec(), ct))
                    } else {
                        None
                    }
                });
            }
            while let Some(res) = set.join_next().await {
                if let Ok(Some(hit)) = res {
                    fetched = Some(hit);
                    set.abort_all();
                    break;
                }
            }
        }
    }

    let (bytes, ct, max_age) = if let Some((b, ct)) = fetched {
        let _ = tokio::fs::write(&bin_path, &b).await;
        let _ = tokio::fs::write(&ct_path, ct).await;
        (b, ct, "public, max-age=604800")
    } else {
        let badge = site_opt
            .as_ref()
            .map(|s| {
                if s.php_preset.as_deref() == Some("wordpress") {
                    "WordPress".to_string()
                } else {
                    s.runtime.to_ascii_uppercase()
                }
            })
            .unwrap_or_else(|| "Website".to_string());
        let running = site_opt.as_ref().map(|s| s.status == "active").unwrap_or(false);
        let svg_bytes = build_svg_site_preview(raw_domain, detected_title.as_deref(), &badge, running);
        let _ = tokio::fs::write(&bin_path, &svg_bytes).await;
        let _ = tokio::fs::write(&ct_path, "image/svg+xml").await;
        (svg_bytes, "image/svg+xml", "public, max-age=86400")
    };

    (
        [
            (axum::http::header::CONTENT_TYPE, ct.to_string()),
            (axum::http::header::CACHE_CONTROL, max_age.to_string()),
            (
                axum::http::header::CONTENT_SECURITY_POLICY,
                THUMB_CSP.to_string(),
            ),
            (
                axum::http::header::X_CONTENT_TYPE_OPTIONS,
                "nosniff".to_string(),
            ),
        ],
        bytes,
    )
        .into_response()
}

pub(crate) async fn start_site_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    match state.start_site(&id) {
        Ok(site) => {
            state.record_event(
                "start_site",
                "site",
                &site.domain,
                "Site Started",
                &format!("Started PHP worker for http://{}", site.domain),
                "success",
            );
            Json(site).into_response()
        }
        Err(err) => json_err(StatusCode::NOT_FOUND, err),
    }
}

pub(crate) async fn stop_site_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    match state.stop_site(&id) {
        Ok(site) => {
            state.record_event(
                "stop_site",
                "site",
                &site.domain,
                "Site Stopped",
                &format!("Stopped PHP worker for {}", site.domain),
                "info",
            );
            Json(site).into_response()
        }
        Err(err) => json_err(StatusCode::NOT_FOUND, err),
    }
}

#[derive(Debug, Default, serde::Deserialize)]
pub(crate) struct RefreshQuery {
    #[serde(default)]
    pub refresh: Option<String>,
}

impl RefreshQuery {
    pub(crate) fn is_refresh(&self) -> bool {
        matches!(
            self.refresh
                .as_deref()
                .map(|s| s.trim().to_ascii_lowercase())
                .as_deref(),
            Some("1") | Some("true") | Some("yes")
        )
    }
}

pub(crate) async fn php_versions_handler(
    State(state): State<Arc<AppState>>,
    Query(q): Query<RefreshQuery>,
) -> Json<serde_json::Value> {
    let force_refresh = q.is_refresh();
    let (catalog, source, checked_at) =
        crate::component_updates::get_php_release_catalog(&state.config_dir, force_refresh).await;
    let versions = tokio::task::spawn_blocking(move || {
        crate::component_updates::merge_php_versions_list(&catalog, true)
    })
    .await
    .unwrap_or_else(|_| state.list_php_versions());
    Json(serde_json::json!({
        "versions": versions,
        "source": source,
        "checked_at": checked_at,
    }))
}

pub(crate) async fn desktop_components_updates_handler(
    State(state): State<Arc<AppState>>,
    Query(q): Query<RefreshQuery>,
) -> Json<serde_json::Value> {
    let snap = crate::component_updates::check_all_component_updates(
        &state,
        q.is_refresh(),
    )
    .await;
    Json(serde_json::to_value(snap).unwrap_or_else(|_| serde_json::json!({ "components": [] })))
}

pub(crate) async fn desktop_component_update_apply_handler(
    State(state): State<Arc<AppState>>,
    Path(component_id): Path<String>,
) -> Response {
    if !crate::component_updates::is_supported_module_id(&component_id) {
        return json_err(
            StatusCode::BAD_REQUEST,
            format!("Unsupported component id: {component_id}"),
        );
    }
    if !crate::component_updates::missing_module_dependencies(&component_id).is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "Install PHP first");
    }
    let op_id = format!("sync-{}", uuid::Uuid::new_v4());
    let (guard, cancel_flag) = match state.try_acquire_module_install(&component_id, &op_id) {
        Ok(acquired) => acquired,
        Err(msg) => return json_err(StatusCode::CONFLICT, msg),
    };
    let res = crate::component_updates::install_or_update_module_with_progress(
        &state,
        &component_id,
        true,
        Some(&cancel_flag),
        |_, _, _, _| {},
    )
    .await;
    drop(guard);

    match res {
        Ok(msg) => {
            let _ = state.sync_agent_exposure();
            state.record_event(
                "component_update",
                "system",
                &component_id,
                "Component Updated",
                &msg,
                "success",
            );
            let snap = crate::component_updates::check_all_component_updates(&state, true).await;
            Json(serde_json::json!({
                "ok": true,
                "message": msg,
                "snapshot": snap,
            }))
            .into_response()
        }
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn switch_site_php_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let version = payload
        .get("version")
        .or_else(|| payload.get("php_version"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty());

    let Some(ver) = version else {
        return json_err(StatusCode::BAD_REQUEST, "PHP version is required");
    };

    if state::find_php_binary_exact(ver).is_none() {
        return json_err(StatusCode::BAD_REQUEST, format!("PHP {} is not installed. Click Install PHP {} first.", ver, ver));
    }

    match state.update_site_php_version(&id, ver) {
        Ok(site) => {
            state.record_event(
                "switch_php",
                "site",
                &site.domain,
                "PHP Version Updated",
                &format!("Switched {} to PHP {}", site.domain, ver),
                "info",
            );
            Json(site).into_response()
        }
        Err(err) => json_err(StatusCode::NOT_FOUND, err),
    }
}

pub(crate) fn validate_app_action(action: &str) -> Result<&'static str, String> {
    match action.trim() {
        "start" => Ok("start"),
        "stop" => Ok("stop"),
        "restart" => Ok("restart"),
        other => Err(format!("Unsupported app action: '{}'", other)),
    }
}

pub(crate) fn build_app_status_json(
    site: &state::LocalSite,
    active: bool,
    ports: &[u16],
    pid: Option<u32>,
    exit_code: Option<i32>,
) -> serde_json::Value {
    let port = ports.first().copied();
    let active_state = if active { "active" } else { "inactive" };
    let sub_state = if active {
        "running"
    } else if exit_code.is_some() {
        "exited"
    } else {
        "stopped"
    };
    serde_json::json!({
        "active": active,
        "status": if active { "running" } else { "stopped" },
        "active_state": active_state,
        "sub_state": sub_state,
        "pid": pid,
        "exit_code": exit_code,
        "port": port,
        "worker_ports": ports,
        "worker_count": ports.len(),
        "runtime": site.runtime,
        "app_command": site.app_command,
    })
}

fn inspect_site_app_status(state: &AppState, site: &state::LocalSite) -> serde_json::Value {
    let ports = state.get_site_worker_ports(&site.domain);
    let has_port = !ports.is_empty();
    let (alive, pid, exit_code) = {
        let mut procs = state
            .worker_processes
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(children) = procs.get_mut(&site.domain.to_lowercase()) {
            let mut running_pid = None;
            let mut last_exit = None;
            for child in children.iter_mut() {
                match child.try_wait() {
                    Ok(None) => {
                        if running_pid.is_none() {
                            running_pid = Some(child.id());
                        }
                    }
                    Ok(Some(status)) => {
                        last_exit = status.code();
                    }
                    Err(_) => {}
                }
            }
            (running_pid.is_some(), running_pid, last_exit)
        } else {
            (false, None, None)
        }
    };
    let active = if site.runtime == "proxy" {
        has_port
    } else {
        alive && has_port
    };
    build_app_status_json(site, active, &ports, pid, exit_code)
}

pub(crate) async fn site_app_status_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    Json(inspect_site_app_status(&state, &site)).into_response()
}

pub(crate) async fn site_app_action_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let raw_action = payload
        .get("action")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let action = match validate_app_action(raw_action) {
        Ok(a) => a,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, e),
    };
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let result = match action {
        "start" => state.start_site(&site.id),
        "stop" => state.stop_site(&site.id),
        "restart" => {
            let _ = state.stop_site(&site.id);
            state.start_site(&site.id)
        }
        _ => unreachable!(),
    };
    match result {
        Ok(updated) => {
            state.invalidate_health_summary_cache(&updated.id);
            let status_payload = inspect_site_app_status(&state, &updated);
            Json(serde_json::json!({
                "ok": true,
                "action": action,
                "status": status_payload["status"],
                "active_state": status_payload["active_state"],
                "sub_state": status_payload["sub_state"],
                "pid": status_payload["pid"],
                "exit_code": status_payload["exit_code"],
                "site": updated,
            }))
            .into_response()
        }
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

pub(crate) async fn site_app_restart_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let _ = state.stop_site(&site.id);
    match state.start_site(&site.id) {
        Ok(updated) => {
            state.invalidate_health_summary_cache(&updated.id);
            Json(serde_json::json!({
                "ok": true,
                "status": "running",
                "port": state.get_site_worker_port(&updated.domain),
            }))
            .into_response()
        }
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

pub(crate) async fn site_app_logs_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let log_path = state.app_log_path(&site.domain);
    let content = std::fs::read_to_string(&log_path).unwrap_or_default();
    let lines: Vec<&str> = content.lines().rev().take(200).collect();
    let tail: String = lines.into_iter().rev().collect::<Vec<_>>().join("\n");
    Json(serde_json::json!({ "logs": tail })).into_response()
}

pub(crate) async fn switch_site_runtime_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let runtime = payload
        .get("runtime")
        .and_then(|v| v.as_str())
        .unwrap_or("php");
    let php_version = payload.get("php_version").and_then(|v| v.as_str());

    if runtime == "php" {
        if let Some(ver) = php_version {
            if state::find_php_binary_exact(ver).is_none() {
                return json_err(StatusCode::BAD_REQUEST, format!("PHP {} is not installed. Click Install PHP {} first.", ver, ver));
            }
        }
    }

    match state.update_site_runtime(&id, runtime, php_version) {
        Ok(site) => {
            state.record_event(
                "switch_runtime",
                "site",
                &site.domain,
                "Runtime Updated",
                &format!("Updated {} runtime to {}", site.domain, runtime),
                "info",
            );
            Json(site).into_response()
        }
        Err(err) => json_err(StatusCode::NOT_FOUND, err),
    }
}

pub(crate) async fn php_install_handler(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let version = payload
        .get("version")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();

    let version = match frameworks::validate_php_version(&version) {
        Ok(v) => v,
        Err(msg) => return json_err(StatusCode::BAD_REQUEST, msg),
    };

    let install_id = uuid::Uuid::new_v4().to_string();
    let module_key = format!("php:{}", version);
    let (guard, cancel_flag) = match state.try_acquire_module_install(&module_key, &install_id) {
        Ok(acquired) => acquired,
        Err(msg) => return json_err(StatusCode::CONFLICT, msg),
    };

    state.push_php_install_step(
        &install_id,
        serde_json::json!({
            "step": "resolve",
            "label": format!("Preparing PHP {} installation for Windows...", version),
            "status": "in_progress"
        }),
        false,
    );

    let bg_state = state.clone();
    let bg_id = install_id.clone();
    let bg_ver = version.clone();

    tokio::spawn(async move {
        let _guard = guard;
        if let Some(existing) = state::find_php_binary_exact(&bg_ver) {
            bg_state.push_php_install_step(
                &bg_id,
                serde_json::json!({
                    "step": "resolve",
                    "label": format!("Found existing PHP {} binary", bg_ver),
                    "status": "done",
                    "message": existing.to_string_lossy().to_string()
                }),
                false,
            );
            bg_state.push_php_install_step(
                &bg_id,
                serde_json::json!({
                    "step": "complete",
                    "label": format!("PHP {} is ready", bg_ver),
                    "status": "done"
                }),
                true,
            );
            return;
        }

        bg_state.push_php_install_step(
            &bg_id,
            serde_json::json!({
                "step": "resolve",
                "label": format!("Querying windows.php.net for PHP {} release...", bg_ver),
                "status": "done"
            }),
            false,
        );
        bg_state.push_php_install_step(
            &bg_id,
            serde_json::json!({
                "step": "download",
                "label": format!("Downloading & extracting PHP {} x64 package...", bg_ver),
                "status": "in_progress"
            }),
            false,
        );

        match frameworks::ensure_php_version_installed_cancellable(
            &bg_ver,
            Some(&cancel_flag),
            |_, lbl, st, pct| {
                bg_state.push_install_progress(&bg_id, "download", lbl, st, pct, None, false);
            },
        )
        .await
        {
            Ok(exe_path) => {
                let exe_out = exe_path.to_string_lossy().to_string();
                let _ = bg_state.sync_agent_exposure();
                bg_state.record_event(
                    "install_php",
                    "runtime",
                    &format!("php{}", bg_ver),
                    "PHP Runtime Installed",
                    &format!("Installed PHP {} ({})", bg_ver, exe_out),
                    "success",
                );
                bg_state.push_php_install_step(
                    &bg_id,
                    serde_json::json!({
                        "step": "download",
                        "label": format!("PHP {} installed to {}", bg_ver, exe_out),
                        "status": "done"
                    }),
                    false,
                );
                bg_state.push_php_install_step(
                    &bg_id,
                    serde_json::json!({
                        "step": "complete",
                        "label": format!("PHP {} installed and ready for local sites!", bg_ver),
                        "status": "done"
                    }),
                    true,
                );
            }
            Err(msg) => {
                bg_state.record_event(
                    "install_php_error",
                    "runtime",
                    &format!("php{}", bg_ver),
                    "PHP Install Failed",
                    &msg,
                    "critical",
                );
                bg_state.push_php_install_step(
                    &bg_id,
                    serde_json::json!({
                        "step": "download",
                        "label": format!("Failed to install PHP {}", bg_ver),
                        "status": "error",
                        "message": msg
                    }),
                    false,
                );
                bg_state.push_php_install_step(
                    &bg_id,
                    serde_json::json!({
                        "step": "complete",
                        "label": format!("PHP {} installation failed", bg_ver),
                        "status": "error",
                        "message": msg
                    }),
                    true,
                );
            }
        }
    });

    Json(serde_json::json!({ "install_id": install_id })).into_response()
}

pub(crate) async fn php_install_log_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<SseEvent, std::convert::Infallible>>(64);

    tokio::spawn(async move {
        let mut last_sent: Vec<String> = Vec::new();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1800);
        loop {
            let notified = state.install_progress_notify.notified();
            let (snapshot, done) = {
                if let Ok(jobs) = state.php_installs.lock() {
                    if let Some(job) = jobs.get(&id) {
                        (job.steps.clone(), job.done)
                    } else {
                        (
                            vec![serde_json::json!({
                                "step": "complete",
                                "label": "Install job not found",
                                "status": "error"
                            })],
                            true,
                        )
                    }
                } else {
                    (Vec::new(), true)
                }
            };

            for (i, step) in snapshot.iter().enumerate() {
                if let Ok(data) = serde_json::to_string(step) {
                    let changed = last_sent.get(i).map(|prev| prev != &data).unwrap_or(true);
                    if changed {
                        if i < last_sent.len() {
                            last_sent[i] = data.clone();
                        } else {
                            last_sent.push(data.clone());
                        }
                        if tx.send(Ok(SseEvent::default().data(data))).await.is_err() {
                            return;
                        }
                    }
                }
            }

            if done || std::time::Instant::now() >= deadline {
                break;
            }
            tokio::select! {
                _ = notified => {}
                _ = tokio::time::sleep(std::time::Duration::from_secs(2)) => {}
                _ = tx.closed() => return,
            }
        }
    });

    Sse::new(tokio_stream::wrappers::ReceiverStream::new(rx))
        .keep_alive(KeepAlive::default())
}

pub(crate) fn php_ext_directive(ext: &str) -> &'static str {
    if ext.eq_ignore_ascii_case("opcache") || ext.eq_ignore_ascii_case("xdebug") {
        "zend_extension"
    } else {
        "extension"
    }
}

pub(crate) fn scan_php_dll_extensions(php_exe: &std::path::Path) -> Vec<String> {
    let mut exts = Vec::new();
    if let Some(ext_dir) = php_exe.parent().map(|d| d.join("ext")) {
        if let Ok(entries) = std::fs::read_dir(ext_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                let lower = name.to_ascii_lowercase();
                if lower.starts_with("php_") && lower.ends_with(".dll") && lower.len() > 8 {
                    let ext_name = lower[4..lower.len() - 4].to_string();
                    if !ext_name.is_empty() {
                        exts.push(ext_name);
                    }
                }
            }
        }
    }
    exts.sort();
    exts.dedup();
    exts
}

pub(crate) fn toggle_php_extension_in_ini_text(ini: &str, ext: &str, enable: bool) -> String {
    let ext_lower = ext.trim().to_ascii_lowercase();
    let directive = php_ext_directive(&ext_lower);
    let dll_name = format!("php_{}.dll", ext_lower);
    let mut lines: Vec<String> = Vec::new();
    let mut matched = false;
    let mut has_ext_dir = false;

    for raw_line in ini.lines() {
        let trimmed = raw_line.trim();
        let uncommented = trimmed.trim_start_matches(';').trim();

        if enable && uncommented.eq_ignore_ascii_case("extension_dir = \"ext\"") {
            lines.push("extension_dir = \"ext\"".to_string());
            has_ext_dir = true;
            continue;
        }
        if uncommented.to_ascii_lowercase().starts_with("extension_dir")
            && !trimmed.starts_with(';')
        {
            has_ext_dir = true;
        }

        let is_match = if let Some((lhs, rhs)) = uncommented.split_once('=') {
            let lhs_clean = lhs.trim().to_ascii_lowercase();
            let rhs_clean = rhs
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .trim_matches('"')
                .trim_matches('\'')
                .to_ascii_lowercase();
            (lhs_clean == "extension" || lhs_clean == "zend_extension")
                && (rhs_clean == ext_lower || rhs_clean == dll_name)
        } else {
            false
        };

        if is_match {
            matched = true;
            if enable {
                lines.push(format!("{}={}", directive, ext_lower));
            } else {
                lines.push(format!(";{}={}", directive, ext_lower));
            }
        } else {
            lines.push(raw_line.to_string());
        }
    }

    if enable && !matched {
        if !has_ext_dir {
            lines.push("extension_dir = \"ext\"".to_string());
        }
        lines.push(format!("{}={}", directive, ext_lower));
    }

    let mut out = lines.join("\r\n");
    if ini.ends_with('\n') && !out.ends_with('\n') {
        out.push_str("\r\n");
    }
    out
}

pub(crate) fn set_php_extension_enabled(version: &str, ext: &str, enable: bool) -> Result<String, String> {
    let clean_ext = ext.trim().to_ascii_lowercase();
    if clean_ext.is_empty()
        || clean_ext.len() > 64
        || !clean_ext
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err("Invalid PHP extension name".to_string());
    }

    const CORE_BUILTINS: &[&str] = &[
        "core",
        "standard",
        "pcre",
        "spl",
        "reflection",
        "date",
        "json",
        "hash",
        "filter",
        "ctype",
        "tokenizer",
        "session",
        "random",
    ];
    if !enable && CORE_BUILTINS.contains(&clean_ext.as_str()) {
        return Err(format!("'{}' is a built-in PHP core module and cannot be disabled", clean_ext));
    }

    let exe = state::find_php_binary_exact(version)
        .ok_or_else(|| format!("PHP {} is not installed", version))?;
    let php_dir = exe
        .parent()
        .ok_or_else(|| "Invalid PHP binary directory".to_string())?;
    let ini_path = php_dir.join("php.ini");

    if !ini_path.is_file() {
        let dev_ini = php_dir.join("php.ini-development");
        let prod_ini = php_dir.join("php.ini-production");
        if dev_ini.is_file() {
            std::fs::copy(&dev_ini, &ini_path)
                .map_err(|e| format!("Failed creating php.ini: {}", e))?;
        } else if prod_ini.is_file() {
            std::fs::copy(&prod_ini, &ini_path)
                .map_err(|e| format!("Failed creating php.ini: {}", e))?;
        } else {
            std::fs::write(&ini_path, "extension_dir = \"ext\"\r\n")
                .map_err(|e| format!("Failed creating php.ini: {}", e))?;
        }
    }

    if enable {
        let dll_path = php_dir.join("ext").join(format!("php_{}.dll", clean_ext));
        if !dll_path.is_file() {
            return Err(format!(
                "Extension DLL '{}' was not found in {}",
                dll_path.display(),
                php_dir.join("ext").display()
            ));
        }
    }

    let current = std::fs::read_to_string(&ini_path)
        .map_err(|e| format!("Failed reading {}: {}", ini_path.display(), e))?;
    let updated = toggle_php_extension_in_ini_text(&current, &clean_ext, enable);
    std::fs::write(&ini_path, updated)
        .map_err(|e| format!("Failed writing {}: {}", ini_path.display(), e))?;
    Ok(ini_path.to_string_lossy().to_string())
}

async fn file_mtime_secs(path: &std::path::Path) -> Option<u64> {
    tokio::fs::metadata(path)
        .await
        .ok()?
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

pub(crate) async fn load_php_installed_extensions(
    state: &AppState,
    exe: &std::path::Path,
) -> Vec<String> {
    let exe_buf = exe.to_path_buf();
    let exe_mtime_secs = file_mtime_secs(&exe_buf).await.unwrap_or(0);
    let ini_mtime_secs = match exe_buf.parent() {
        Some(dir) => file_mtime_secs(&dir.join("php.ini")).await,
        None => None,
    };
    let cache_key = (exe_buf.clone(), exe_mtime_secs, ini_mtime_secs);
    let started_gen = {
        let cache = state
            .php_ext_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(cached) = cache.entries.get(&cache_key) {
            return cached.clone();
        }
        cache.generation
    };

    let exe_for_cmd = exe_buf;
    let installed = tokio::task::spawn_blocking(move || {
        let mut out_exts = Vec::new();
        let mut cmd = std::process::Command::new(&exe_for_cmd);
        cmd.arg("-m");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        if let Ok(out) = cmd.output() {
            if out.status.success() {
                for line in String::from_utf8_lossy(&out.stdout).lines() {
                    let t = line.trim();
                    if !t.is_empty() && !t.starts_with('[') {
                        let lower = t.to_lowercase();
                        if !out_exts.iter().any(|x| x == &lower) {
                            out_exts.push(lower);
                        }
                    }
                }
            }
        }
        out_exts
    })
    .await
    .unwrap_or_default();

    {
        let mut cache = state
            .php_ext_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if cache.generation == started_gen {
            if cache.entries.len() >= 32 {
                cache.entries.clear();
            }
            cache.entries.insert(cache_key, installed.clone());
        }
    }
    installed
}

pub(crate) async fn php_extensions_handler(
    State(state): State<Arc<AppState>>,
    Path(version): Path<String>,
) -> Json<serde_json::Value> {
    let ver_clone = version.clone();
    let (exe_opt, dll_available, ini_path_str) = tokio::task::spawn_blocking(move || {
        if let Some(exe) = state::find_php_binary_exact(&ver_clone) {
            let ini_str = exe
                .parent()
                .map(|dir| dir.join("php.ini").to_string_lossy().to_string())
                .unwrap_or_default();
            let dlls = scan_php_dll_extensions(&exe);
            (Some(exe), dlls, ini_str)
        } else {
            (None, Vec::new(), String::new())
        }
    })
    .await
    .unwrap_or((None, Vec::new(), String::new()));

    let installed = if let Some(ref exe) = exe_opt {
        load_php_installed_extensions(&state, exe).await
    } else {
        Vec::new()
    };

    let common = [
        "curl", "exif", "fileinfo", "gd", "intl", "mbstring", "mysqli", "opcache", "openssl",
        "pdo_mysql", "pdo_sqlite", "soap", "sockets", "sodium", "sqlite3", "xsl", "zip",
    ];
    let mut available: Vec<String> = dll_available
        .into_iter()
        .filter(|ext| !installed.iter().any(|i| i == ext))
        .collect();
    if available.is_empty() {
        available = common
            .iter()
            .filter(|ext| !installed.iter().any(|i| i == *ext))
            .map(|s| s.to_string())
            .collect();
    }
    Json(serde_json::json!({
        "installed": installed,
        "available": available,
        "ini_path": ini_path_str,
    }))
}

pub(crate) async fn php_extension_install_handler(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let version = payload
        .get("version")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");
    let extension = payload
        .get("extension")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");
    if version.is_empty() || extension.is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "Both version and extension are required");
    }
    match set_php_extension_enabled(version, extension, true) {
        Ok(ini_path) => {
            state.invalidate_php_ext_cache();
            state.restart_sites_for_php_version(version);
            state.record_event(
                "php_extension_enable",
                "php",
                version,
                "PHP Extension Enabled",
                &format!("Enabled {} in PHP {} ({})", extension, version, ini_path),
                "success",
            );
            Json(serde_json::json!({"ok": true, "extension": extension, "ini_path": ini_path}))
                .into_response()
        }
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn php_extension_disable_handler(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let version = payload
        .get("version")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");
    let extension = payload
        .get("extension")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");
    if version.is_empty() || extension.is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "Both version and extension are required");
    }
    match set_php_extension_enabled(version, extension, false) {
        Ok(ini_path) => {
            state.invalidate_php_ext_cache();
            state.restart_sites_for_php_version(version);
            state.record_event(
                "php_extension_disable",
                "php",
                version,
                "PHP Extension Disabled",
                &format!("Disabled {} in PHP {} ({})", extension, version, ini_path),
                "info",
            );
            Json(serde_json::json!({"ok": true, "extension": extension, "ini_path": ini_path}))
                .into_response()
        }
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn site_provision_log_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let prov_key = format!("site:{}", id);
    let has_async_job = state
        .php_installs
        .lock()
        .map(|jobs| jobs.contains_key(&prov_key))
        .unwrap_or(false);

    if has_async_job {
        return php_install_log_handler(State(state), Path(prov_key))
            .await
            .into_response();
    }

    let (tx, rx) = tokio::sync::mpsc::channel::<Result<SseEvent, std::convert::Infallible>>(8);
    let site = state.get_site(&id);
    tokio::spawn(async move {
        let domain = site
            .as_ref()
            .map(|s| s.domain.as_str())
            .unwrap_or("site");
        let is_wp = site
            .as_ref()
            .and_then(|s| s.php_preset.as_deref())
            == Some("wordpress");

        let mut steps = vec![
            serde_json::json!({"step": "dir", "label": format!("Created local site root for {}", domain), "status": "done"}),
            serde_json::json!({"step": "hosts", "label": format!("Registered {} in Windows hosts", domain), "status": "done"}),
            serde_json::json!({"step": "php", "label": "Started local PHP-CGI worker & HTTP router", "status": "done"}),
        ];
        if is_wp {
            steps.push(serde_json::json!({"step": "cms", "label": "Configured WordPress starter environment", "status": "done"}));
        }
        steps.push(serde_json::json!({"step": "complete", "label": format!("{} is live on DockPanel Desktop", domain), "status": "done"}));

        for step in steps {
            if let Ok(data) = serde_json::to_string(&step) {
                if tx.send(Ok(SseEvent::default().data(data))).await.is_err() {
                    return;
                }
            }
        }
    });
    Sse::new(tokio_stream::wrappers::ReceiverStream::new(rx))
        .keep_alive(KeepAlive::default())
        .into_response()
}

struct DesktopMetricsInFlightGuard {
    cache: Arc<std::sync::Mutex<state::MetricsOverviewCache>>,
}

impl Drop for DesktopMetricsInFlightGuard {
    fn drop(&mut self) {
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.in_flight = false;
    }
}

pub(crate) fn compute_desktop_metrics_overview(state: &AppState) -> serde_json::Value {
    let mail_running = state.mail_catcher.is_running();
    let mut map = serde_json::Map::new();
    for site in state.list_sites() {
        let site_dir = state.site_dir(&site);
        let disk = state::AppState::dir_size_bytes(&site_dir);
        let has_db = site_dir.join("wp-content").join("database").join(".ht.sqlite").is_file()
            || wordpress::read_wp_mysql_db_name(&site_dir).is_some();
        map.insert(
            site.id,
            serde_json::json!({
                "disk_usage_bytes": disk,
                "traffic_bytes_this_month": 0,
                "server_location": site.document_root,
                "has_database": has_db,
                "has_mail": mail_running,
            }),
        );
    }
    serde_json::Value::Object(map)
}

pub(crate) async fn metrics_overview_handler(
    State(state): State<Arc<AppState>>,
    Query(q): Query<RefreshQuery>,
) -> Json<serde_json::Value> {
    let force_refresh = q.is_refresh();
    let (cached_or_stale, should_spawn_bg, started_gen) = {
        let mut cache = state
            .metrics_overview_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if force_refresh {
            cache.generation = cache.generation.wrapping_add(1);
            (None, false, cache.generation)
        } else if let Some((ts, val)) = cache.data.clone() {
            if ts.elapsed() < AppState::METRICS_OVERVIEW_CACHE_TTL {
                (Some(val), false, cache.generation)
            } else {
                let spawn_bg = !cache.in_flight;
                if spawn_bg {
                    cache.in_flight = true;
                }
                (Some(val), spawn_bg, cache.generation)
            }
        } else {
            (None, false, cache.generation)
        }
    };

    if let Some(cached) = cached_or_stale {
        if should_spawn_bg {
            let guard = DesktopMetricsInFlightGuard {
                cache: state.metrics_overview_cache.clone(),
            };
            let st = state.clone();
            tokio::spawn(async move {
                let _guard = guard;
                let st_walk = st.clone();
                if let Ok(fresh) = tokio::task::spawn_blocking(move || compute_desktop_metrics_overview(&st_walk)).await {
                    let mut cache = st
                        .metrics_overview_cache
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    if cache.generation == started_gen {
                        cache.data = Some((std::time::Instant::now(), fresh));
                    }
                }
            });
        }
        return Json(cached);
    }

    let st = state.clone();
    let fresh = tokio::task::spawn_blocking(move || compute_desktop_metrics_overview(&st))
        .await
        .unwrap_or_else(|_| serde_json::json!({}));
    {
        let mut cache = state
            .metrics_overview_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if cache.generation == started_gen {
            cache.data = Some((std::time::Instant::now(), fresh.clone()));
        }
    }
    Json(fresh)
}

pub(crate) async fn site_health_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    state.invalidate_health_summary_cache(&site.id);
    let port = state.get_router_config().active_port;
    let start = std::time::Instant::now();
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(3))
        .build()
        .unwrap_or_default();
    let res = client
        .get(format!("http://127.0.0.1:{}/", port))
        .header("Host", &site.domain)
        .send()
        .await;
    let ms = start.elapsed().as_millis() as u64;
    match res {
        Ok(r) => Json(serde_json::json!({
            "healthy": r.status().is_success() || r.status().as_u16() < 500,
            "status": r.status().as_u16(),
            "response_time_ms": ms
        }))
        .into_response(),
        Err(_) => Json(serde_json::json!({
            "healthy": false,
            "status": 0,
            "response_time_ms": ms
        }))
        .into_response(),
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct ScoreCheckItem {
    pub id: &'static str,
    pub label: &'static str,
    pub category: &'static str,
    pub passed: bool,
    pub points: u32,
    pub max_points: u32,
    pub detail: String,
    pub fix_action: Option<&'static str>,
    pub fix_label: Option<&'static str>,
    pub auto_fixable: bool,
}

pub(crate) fn score_grade(score: u32) -> &'static str {
    match score {
        90..=100 => "A",
        75..=89 => "B",
        60..=74 => "C",
        40..=59 => "D",
        _ => "F",
    }
}

pub(crate) fn is_php_version_supported(version: &str) -> bool {
    let mut parts = version.trim().split('.');
    let major: u32 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    let minor: u32 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    (major, minor) >= (8, 2)
}

#[cfg(test)]
pub(crate) fn compute_desktop_health_checks(
    site_active: bool,
    http_status: u16,
    response_time_ms: u64,
    ssl_ready: bool,
    backup_hours_since: Option<i64>,
    php_fatal_count: usize,
    php_warning_count: usize,
) -> (u32, Vec<ScoreCheckItem>) {
    compute_desktop_health_checks_with_standby(
        site_active,
        false,
        http_status,
        response_time_ms,
        ssl_ready,
        backup_hours_since,
        php_fatal_count,
        php_warning_count,
    )
}

pub(crate) fn compute_desktop_health_checks_with_standby(
    site_active: bool,
    sleeping_standby: bool,
    http_status: u16,
    response_time_ms: u64,
    ssl_ready: bool,
    backup_hours_since: Option<i64>,
    php_fatal_count: usize,
    php_warning_count: usize,
) -> (u32, Vec<ScoreCheckItem>) {
    let mut checks = Vec::with_capacity(4);

    // 1. Reachability (35 pts)
    let (reach_pts, reach_pass, reach_detail, reach_fix, reach_fix_lbl) = if !site_active {
        (
            0,
            false,
            "Site is currently stopped or disabled.".to_string(),
            Some("start_site"),
            Some("Start Site"),
        )
    } else if sleeping_standby {
        (
            35,
            true,
            "Worker is sleeping on demand and will wake automatically on the next request.".to_string(),
            None,
            None,
        )
    } else if http_status > 0 && http_status < 500 {
        (
            35,
            true,
            format!("Responded HTTP {} in {}ms.", http_status, response_time_ms),
            None,
            None,
        )
    } else if http_status >= 500 {
        (
            10,
            false,
            format!("Server returned HTTP {} ({}ms) — inspect PHP/error logs.", http_status, response_time_ms),
            Some("view_logs"),
            Some("View Logs"),
        )
    } else {
        (
            15,
            false,
            "Local router did not get an HTTP response — worker may still be warming up.".to_string(),
            Some("start_site"),
            Some("Restart Site"),
        )
    };
    checks.push(ScoreCheckItem {
        id: "reachability",
        label: "HTTP Reachability",
        category: "health",
        passed: reach_pass,
        points: reach_pts,
        max_points: 35,
        detail: reach_detail,
        fix_action: reach_fix,
        fix_label: reach_fix_lbl,
        auto_fixable: false,
    });

    // 2. HTTPS / Local SSL (25 pts)
    checks.push(ScoreCheckItem {
        id: "ssl",
        label: "HTTPS / Local SSL",
        category: "health",
        passed: ssl_ready,
        points: if ssl_ready { 25 } else { 0 },
        max_points: 25,
        detail: if ssl_ready {
            "Trusted local mkcert SSL certificate is active.".to_string()
        } else {
            "Local HTTPS is inactive — issue a free mkcert certificate for HTTPS parity.".to_string()
        },
        fix_action: if ssl_ready { None } else { Some("provision_ssl") },
        fix_label: if ssl_ready { None } else { Some("Enable HTTPS") },
        auto_fixable: !ssl_ready,
    });

    // 3. Backup freshness (25 pts)
    let (bk_pts, bk_pass, bk_detail) = match backup_hours_since {
        Some(h) if h <= 168 => (25, true, format!("Latest snapshot was created {}h ago.", h.max(0))),
        Some(h) if h <= 720 => (15, false, format!("Latest snapshot is {}d old — consider taking a fresh backup.", h / 24)),
        Some(h) => (5, false, format!("Latest snapshot is {}d old — create a new backup soon.", h / 24)),
        None => (0, false, "No site backups found yet — create a restore point before major edits.".to_string()),
    };
    checks.push(ScoreCheckItem {
        id: "backup",
        label: "Backup Freshness",
        category: "health",
        passed: bk_pass,
        points: bk_pts,
        max_points: 25,
        detail: bk_detail,
        fix_action: if bk_pass { None } else { Some("open_backups") },
        fix_label: if bk_pass { None } else { Some("Open Backups") },
        auto_fixable: false,
    });

    // 4. Error log hygiene (15 pts)
    let (err_pts, err_pass, err_detail) = if php_fatal_count > 0 {
        (
            5,
            false,
            format!("{} fatal/parse PHP error(s) found in recent site logs.", php_fatal_count),
        )
    } else if php_warning_count > 5 {
        (
            10,
            false,
            format!("{} recent PHP warnings logged — review logs to keep runtime clean.", php_warning_count),
        )
    } else {
        (15, true, "No fatal PHP errors detected in recent site logs.".to_string())
    };
    checks.push(ScoreCheckItem {
        id: "php_errors",
        label: "Error Log Hygiene",
        category: "health",
        passed: err_pass,
        points: err_pts,
        max_points: 15,
        detail: err_detail,
        fix_action: if err_pass { None } else { Some("view_logs") },
        fix_label: if err_pass { None } else { Some("Inspect Logs") },
        auto_fixable: false,
    });

    let total: u32 = checks.iter().map(|c| c.points).sum();
    (total.min(100), checks)
}

pub(crate) fn compute_desktop_settings_checks(
    site: &state::LocalSite,
    ssl_ready: bool,
) -> (u32, Vec<ScoreCheckItem>) {
    let mut checks = Vec::with_capacity(6);
    let is_php = site.runtime == "php";

    // 1. PHP Version Currency (20 pts)
    let php_ok = !is_php || is_php_version_supported(&site.php_version);
    checks.push(ScoreCheckItem {
        id: "php_version",
        label: "PHP Runtime Version",
        category: "runtime",
        passed: php_ok,
        points: if php_ok { 20 } else { 5 },
        max_points: 20,
        detail: if !is_php {
            format!("Using {} runtime (PHP check not applicable).", site.runtime)
        } else if php_ok {
            format!("Running actively supported PHP {}.", site.php_version)
        } else {
            format!("PHP {} is End-of-Life — upgrade to PHP 8.2+ for security & speed.", site.php_version)
        },
        fix_action: if php_ok { None } else { Some("upgrade_php") },
        fix_label: if php_ok { None } else { Some("Upgrade PHP") },
        auto_fixable: !php_ok,
    });

    // 2. PHP Memory Limit (20 pts)
    let mem_ok = !is_php || site.php_memory_mb >= 256;
    checks.push(ScoreCheckItem {
        id: "php_memory",
        label: "PHP Memory Limit",
        category: "performance",
        passed: mem_ok,
        points: if mem_ok { 20 } else if site.php_memory_mb >= 128 { 10 } else { 0 },
        max_points: 20,
        detail: if !is_php {
            "Not applicable for non-PHP runtime.".to_string()
        } else if mem_ok {
            format!("PHP memory_limit is {}MB (recommended >= 256MB).", site.php_memory_mb)
        } else {
            format!("PHP memory_limit is {}MB — raise to at least 256MB to prevent OOM errors.", site.php_memory_mb)
        },
        fix_action: if mem_ok { None } else { Some("raise_memory") },
        fix_label: if mem_ok { None } else { Some("Set 256MB") },
        auto_fixable: !mem_ok,
    });

    // 3. Upload / POST Size Limit (15 pts)
    let upload_ok = site.max_upload_mb >= 64;
    checks.push(ScoreCheckItem {
        id: "upload_limit",
        label: "Upload & POST Limit",
        category: "runtime",
        passed: upload_ok,
        points: if upload_ok { 15 } else if site.max_upload_mb >= 32 { 8 } else { 0 },
        max_points: 15,
        detail: if upload_ok {
            format!("Max upload limit is {}MB (recommended >= 64MB).", site.max_upload_mb)
        } else {
            format!("Max upload is {}MB — raise to 64MB for media, plugins, and SQL imports.", site.max_upload_mb)
        },
        fix_action: if upload_ok { None } else { Some("raise_upload") },
        fix_label: if upload_ok { None } else { Some("Set 64MB") },
        auto_fixable: !upload_ok,
    });

    // 4. HTTPS Enabled (20 pts)
    checks.push(ScoreCheckItem {
        id: "https_enabled",
        label: "Local HTTPS Enabled",
        category: "security",
        passed: ssl_ready,
        points: if ssl_ready { 20 } else { 0 },
        max_points: 20,
        detail: if ssl_ready {
            "Local HTTPS is active with a trusted mkcert certificate.".to_string()
        } else {
            "HTTPS is off — enable local SSL to match production cookies and avoid mixed-content issues.".to_string()
        },
        fix_action: if ssl_ready { None } else { Some("provision_ssl") },
        fix_label: if ssl_ready { None } else { Some("Enable HTTPS") },
        auto_fixable: !ssl_ready,
    });

    // 5. Xdebug Performance Mode (15 pts)
    let xdebug_off = !is_php || site.xdebug_mode.eq_ignore_ascii_case("off") || site.xdebug_mode.is_empty();
    checks.push(ScoreCheckItem {
        id: "xdebug_mode",
        label: "Xdebug Overhead",
        category: "performance",
        passed: xdebug_off,
        points: if xdebug_off { 15 } else { 5 },
        max_points: 15,
        detail: if xdebug_off {
            "Xdebug is off for fast normal browsing (toggle on when debugging).".to_string()
        } else {
            format!("Xdebug mode '{}' is active — turn off when not debugging for 3-5x faster PHP.", site.xdebug_mode)
        },
        fix_action: if xdebug_off { None } else { Some("disable_xdebug") },
        fix_label: if xdebug_off { None } else { Some("Turn Off Xdebug") },
        auto_fixable: !xdebug_off,
    });

    // 6. Automated Backup Schedule (10 pts)
    let sched_on = !site.backup_schedule.eq_ignore_ascii_case("off") && !site.backup_schedule.trim().is_empty();
    checks.push(ScoreCheckItem {
        id: "backup_schedule",
        label: "Backup Schedule",
        category: "resilience",
        passed: sched_on,
        points: if sched_on { 10 } else { 0 },
        max_points: 10,
        detail: if sched_on {
            format!("Scheduled backups enabled ({}).", site.backup_schedule)
        } else {
            "Automatic backup schedule is off — enable daily snapshots for safety.".to_string()
        },
        fix_action: if sched_on { None } else { Some("enable_backup_schedule") },
        fix_label: if sched_on { None } else { Some("Enable Daily") },
        auto_fixable: !sched_on,
    });

    let total: u32 = checks.iter().map(|c| c.points).sum();
    (total.min(100), checks)
}

fn desktop_health_http_client() -> &'static reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(std::time::Duration::from_millis(1200))
            .build()
            .unwrap_or_default()
    })
}

pub(crate) async fn site_health_summary_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(q): Query<RefreshQuery>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };

    let force_refresh = q.is_refresh();
    let (cache_gen, cached_opt) = state.get_cached_health_summary_or_gen(&site.id);
    if !force_refresh {
        if let Some(cached) = cached_opt {
            return Json(cached).into_response();
        }
    }

    let site_active = site.status == "active" && site.enabled;
    let worker_running = site.runtime == "static" || state.is_site_worker_running(&site.domain);
    let can_sleep_on_demand = site.runtime == "php" || site.runtime == "node";
    let should_probe_http = site_active && (worker_running || !can_sleep_on_demand);
    let sleeping_standby =
        can_sleep_on_demand && site_active && !worker_running && state.is_on_demand_mode();
    let clean_domain = site.domain.trim().to_lowercase();

    // 1. Live local HTTP reachability probe ONLY when the worker is already running
    //    (or site runtime does not sleep on demand, e.g. static/proxy) so sleeping PHP/Node pools are never woken.
    let (http_status, response_time_ms) = if should_probe_http {
        let port = state.get_router_config().active_port;
        let start = std::time::Instant::now();
        let res = desktop_health_http_client()
            .get(format!("http://127.0.0.1:{}/", port))
            .header("Host", &site.domain)
            .send()
            .await;
        let ms = start.elapsed().as_millis() as u64;
        match res {
            Ok(r) => (r.status().as_u16(), ms),
            Err(_) => (0, ms),
        }
    } else {
        (0, 0)
    };

    // 2. Real backup freshness, SSL cert expiry, and PHP log scan offloaded to blocking pool
    let st_bg = state.clone();
    let sid = site.id.clone();
    let dom = site.domain.clone();
    let clean_dom_bg = clean_domain.clone();
    let ssl_enabled_flag = site.ssl_enabled;
    let ssl_port_present = state.get_ssl_port().is_some();
    let (ssl_ready, days_until_expiry, backups, log_lines) = tokio::task::spawn_blocking(move || {
        let cert_path = st_bg.certs_dir().join(&clean_dom_bg).join("cert.pem");
        let cert_exists = cert_path.is_file();
        let ssl_ready = ssl_enabled_flag && cert_exists && ssl_port_present;
        let days = if ssl_ready {
            ssl::cert_days_until_expiry(&cert_path)
        } else {
            None
        };
        let sites_dir = st_bg.get_default_sites_dir();
        let backups = backups::list_site_backups_for(&sites_dir, &sid, &dom);
        let log_lines = read_desktop_log_lines(&st_bg, "php", 80, None, Some(&dom));
        (ssl_ready, days, backups, log_lines)
    })
    .await
    .unwrap_or((false, None, Vec::new(), Vec::new()));

    let newest_backup = backups.first().map(|b| b.created_at.clone());
    let backup_hours_since = newest_backup
        .as_deref()
        .and_then(|ts| chrono::DateTime::parse_from_rfc3339(ts).ok())
        .map(|dt| (chrono::Utc::now() - dt.with_timezone(&chrono::Utc)).num_hours().max(0));

    let mut fatal_count = 0usize;
    let mut warn_count = 0usize;
    for line in &log_lines {
        let lower = line.to_ascii_lowercase();
        if lower.contains("fatal error") || lower.contains("parse error") || lower.contains("uncaught ") {
            fatal_count += 1;
        } else if lower.contains("php warning") {
            warn_count += 1;
        }
    }

    let (score, checks) = compute_desktop_health_checks_with_standby(
        site_active,
        sleeping_standby,
        http_status,
        response_time_ms,
        ssl_ready,
        backup_hours_since,
        fatal_count,
        warn_count,
    );

    let uptime_json = if sleeping_standby {
        serde_json::json!({
            "status": "sleeping",
            "http_status": serde_json::Value::Null,
            "response_time_ms": serde_json::Value::Null,
            "monitor_enabled": true
        })
    } else if !site_active {
        serde_json::json!({
            "status": "stopped",
            "http_status": 0,
            "response_time_ms": 0,
            "monitor_enabled": true
        })
    } else if http_status > 0 && http_status < 500 {
        serde_json::json!({
            "status": "up",
            "http_status": http_status,
            "response_time_ms": response_time_ms,
            "monitor_enabled": true
        })
    } else {
        serde_json::json!({
            "status": "degraded",
            "http_status": http_status,
            "response_time_ms": response_time_ms,
            "monitor_enabled": true
        })
    };

    let body = serde_json::json!({
        "ssl_status": {
            "enabled": ssl_ready,
            "days_until_expiry": days_until_expiry
        },
        "backup_freshness": {
            "last_backup": newest_backup,
            "hours_since": backup_hours_since
        },
        "uptime": uptime_json,
        "php_errors_recent": fatal_count,
        "score": score,
        "checks": checks
    });

    state.insert_cached_health_summary(&site.id, cache_gen, body.clone());
    Json(body).into_response()
}

pub(crate) async fn site_settings_score_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let clean_domain = site.domain.trim().to_lowercase();
    let cert_exists = state.certs_dir().join(&clean_domain).join("cert.pem").is_file();
    let ssl_ready = site.ssl_enabled && cert_exists && state.get_ssl_port().is_some();
    let (score, checks) = compute_desktop_settings_checks(&site, ssl_ready);
    let failing_count = checks.iter().filter(|c| !c.passed).count();
    let grade = score_grade(score);

    Json(serde_json::json!({
        "score": score,
        "grade": grade,
        "failing_count": failing_count,
        "checks": checks
    }))
    .into_response()
}

pub(crate) async fn site_settings_score_fix_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let action = payload
        .get("action")
        .or_else(|| payload.get("check_id"))
        .and_then(|v| v.as_str())
        .unwrap_or("fix_all");

    let mut applied: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    let run_memory = action == "raise_memory" || action == "php_memory" || action == "fix_all";
    let run_upload = action == "raise_upload" || action == "upload_limit" || action == "fix_all";
    let run_xdebug = action == "disable_xdebug" || action == "xdebug_mode" || action == "fix_all";
    let run_backup = action == "enable_backup_schedule" || action == "backup_schedule" || action == "fix_all";
    let run_ssl = action == "provision_ssl" || action == "https_enabled" || action == "fix_all";
    let run_php = action == "upgrade_php" || action == "php_version" || action == "fix_all";

    if (run_memory && site.runtime == "php" && site.php_memory_mb < 256)
        || (run_upload && site.max_upload_mb < 64)
    {
        let next_upload = if run_upload && site.max_upload_mb < 64 { Some(64) } else { None };
        let next_mem = if run_memory && site.runtime == "php" && site.php_memory_mb < 256 { Some(256) } else { None };
        match state.update_site_limits(&id, next_upload, next_mem, None) {
            Ok(_) => {
                if next_mem.is_some() {
                    applied.push("Raised PHP memory limit to 256MB".to_string());
                }
                if next_upload.is_some() {
                    applied.push("Raised max upload limit to 64MB".to_string());
                }
            }
            Err(e) => warnings.push(format!("Could not update limits: {}", e)),
        }
    }

    if run_xdebug && site.runtime == "php" && !site.xdebug_mode.eq_ignore_ascii_case("off") {
        match state.update_site_xdebug(&id, "off", site.xdebug_port) {
            Ok(_) => applied.push("Disabled Xdebug for faster normal browsing".to_string()),
            Err(e) => warnings.push(format!("Could not disable Xdebug: {}", e)),
        }
    }

    if run_backup && (site.backup_schedule.eq_ignore_ascii_case("off") || site.backup_schedule.trim().is_empty()) {
        match state.set_site_backup_schedule(&id, "daily") {
            Ok(_) => applied.push("Enabled daily automated backups".to_string()),
            Err(e) => warnings.push(format!("Could not enable backup schedule: {}", e)),
        }
    }

    if run_php && site.runtime == "php" && !is_php_version_supported(&site.php_version) {
        let installed = state.list_php_versions();
        if let Some(best_ver) = installed.into_iter().find_map(|v| {
            let is_inst = v.get("installed").and_then(|x| x.as_bool()).unwrap_or(false);
            let ver = v.get("version").and_then(|x| x.as_str())?;
            if is_inst && is_php_version_supported(ver) {
                Some(ver.to_string())
            } else {
                None
            }
        }) {
            match state.update_site_php_version(&id, &best_ver) {
                Ok(_) => applied.push(format!("Upgraded PHP to {}", best_ver)),
                Err(e) => warnings.push(format!("Could not switch PHP: {}", e)),
            }
        } else {
            warnings.push("No supported PHP 8.2+ version installed yet — install PHP 8.4 from the PHP picker.".to_string());
        }
    }

    if run_ssl {
        let clean_domain = site.domain.trim().to_lowercase();
        let cert_exists = state.certs_dir().join(&clean_domain).join("cert.pem").is_file();
        if !(site.ssl_enabled && cert_exists && state.get_ssl_port().is_some()) {
            let st = state.clone();
            let dom = site.domain.clone();
            match tokio::task::spawn_blocking(move || st.ensure_site_ssl(&dom)).await {
                Ok(Ok(())) => {
                    if state.get_ssl_port().is_none() {
                        for p in [443u16, 8443] {
                            if router::is_port_bindable(p) && state.restart_ssl_router(p).await {
                                break;
                            }
                        }
                    }
                    applied.push("Enabled local mkcert HTTPS".to_string());
                }
                Ok(Err(e)) => warnings.push(format!("SSL setup skipped: {}", e)),
                Err(e) => warnings.push(format!("SSL task failed: {}", e)),
            }
        }
    }

    if !applied.is_empty() {
        state.invalidate_health_summary_cache(&site.id);
        state.record_event(
            "settings_score_fix",
            "site",
            &site.domain,
            "Site Settings Optimized",
            &applied.join("; "),
            "success",
        );
    }

    let updated = state.get_site(&id).unwrap_or(site);
    let clean_domain = updated.domain.trim().to_lowercase();
    let cert_exists = state.certs_dir().join(&clean_domain).join("cert.pem").is_file();
    let ssl_ready = updated.ssl_enabled && cert_exists && state.get_ssl_port().is_some();
    let (score, checks) = compute_desktop_settings_checks(&updated, ssl_ready);

    Json(serde_json::json!({
        "ok": warnings.is_empty() || !applied.is_empty(),
        "applied": applied,
        "warnings": warnings,
        "site": updated,
        "score": score,
        "grade": score_grade(score),
        "failing_count": checks.iter().filter(|c| !c.passed).count(),
        "checks": checks
    }))
    .into_response()
}

pub(crate) async fn toggle_site_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let enabled = payload.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
    match state.toggle_site_enabled(&id, enabled) {
        Ok(site) => {
            state.record_event(
                "toggle_site",
                "site",
                &site.domain,
                if enabled { "Site Enabled" } else { "Site Disabled" },
                &format!("{} {}", if enabled { "Enabled" } else { "Disabled" }, site.domain),
                "info",
            );
            Json(site).into_response()
        }
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn rename_site_preflight_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<state::RenamePreflightRequest>,
) -> Response {
    let st = state.clone();
    let id_cl = id.clone();
    match tokio::task::spawn_blocking(move || st.preflight_rename_site_domain(&id_cl, payload)).await
    {
        Ok(Ok(res)) => Json(res).into_response(),
        Ok(Err(e)) => json_err(StatusCode::NOT_FOUND, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn rename_site_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<state::RenameSiteRequest>,
) -> Response {
    let st = state.clone();
    let id_cl = id.clone();
    let res = tokio::task::spawn_blocking(move || st.rename_site_domain_safe(&id_cl, payload)).await;
    match res {
        Ok(Ok(outcome)) => {
            let detail = outcome
                .steps
                .iter()
                .find(|s| s.step == "preflight")
                .map(|s| s.detail.clone())
                .unwrap_or_else(|| format!("Renamed site to {}", outcome.site.domain));
            state.record_event(
                "rename_site",
                "site",
                &outcome.site.domain,
                "Domain Renamed",
                &detail,
                "info",
            );
            let site_json = site_with_wp_flag(&state, &outcome.site);
            Json(state::RenameSiteResult {
                site: site_json,
                steps: outcome.steps,
                backup_filename: outcome.backup_filename,
                warnings: outcome.warnings,
            })
            .into_response()
        }
        Ok(Err(err)) => {
            let status = match err.kind {
                state::RenameErrorKind::NotFound => StatusCode::NOT_FOUND,
                state::RenameErrorKind::Conflict => StatusCode::CONFLICT,
                state::RenameErrorKind::BadRequest => StatusCode::BAD_REQUEST,
                state::RenameErrorKind::Internal => StatusCode::INTERNAL_SERVER_ERROR,
            };
            (
                status,
                Json(serde_json::json!({
                    "error": err.message,
                    "rolled_back": err.rolled_back,
                    "rollback_errors": err.rollback_errors,
                    "steps": err.steps,
                })),
            )
                .into_response()
        }
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn clone_site_preview_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let st = state.clone();
    let res = tokio::task::spawn_blocking(move || st.preview_clone_site(&id)).await;
    match res {
        Ok(Ok(preview)) => Json(preview).into_response(),
        Ok(Err(e)) => json_err(StatusCode::NOT_FOUND, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn clone_site_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let new_domain = payload
        .get("domain")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let explicit_clone_db = payload.get("clone_db").and_then(|v| v.as_bool());
    let db_mode = payload
        .get("db_mode")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| match explicit_clone_db {
            Some(false) => "none".to_string(),
            _ => "clone".to_string(),
        });
    let rewrite_urls = payload
        .get("rewrite_urls")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let skip_caches = payload
        .get("skip_caches")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let custom_db_name = payload
        .get("custom_db_name")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    let opts = crate::state::CloneSiteOptions {
        domain: new_domain,
        db_mode,
        rewrite_urls,
        skip_caches,
        custom_db_name,
    };
    let st_clone = state.clone();
    let id_clone = id.clone();
    let res = tokio::task::spawn_blocking(move || st_clone.clone_site_with_options(&id_clone, opts)).await;
    match res {
        Ok(Ok(result)) => {
            let detail = match result.clone_summary.target_db.as_deref() {
                Some(tdb) => format!(
                    "Cloned site to {} ({} files, isolated DB '{}', {} URL rewrites)",
                    result.site.domain,
                    result.clone_summary.files_copied,
                    tdb,
                    result.clone_summary.urls_rewritten,
                ),
                None => format!(
                    "Cloned site to {} ({} files, mode: {})",
                    result.site.domain,
                    result.clone_summary.files_copied,
                    result.clone_summary.db_mode,
                ),
            };
            state.record_event(
                "clone_site",
                "site",
                &result.site.domain,
                "Site Cloned",
                &detail,
                "success",
            );
            Json(result).into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn update_site_limits_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let max_upload = payload.get("max_upload_mb").and_then(|v| v.as_i64()).map(|n| n as i32);
    let php_memory = payload.get("php_memory_mb").and_then(|v| v.as_i64()).map(|n| n as i32);
    let php_workers = payload.get("php_max_workers").and_then(|v| v.as_i64()).map(|n| n as i32);
    match state.update_site_limits(&id, max_upload, php_memory, php_workers) {
        Ok(site) => Json(site).into_response(),
        Err(e) => json_err(StatusCode::NOT_FOUND, e),
    }
}

pub(crate) async fn site_env_get_handler(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let env_path = state.site_dir(&site).join(".env");
    let mut vars = Vec::new();
    if let Ok(content) = std::fs::read_to_string(env_path) {
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = trimmed.split_once('=') {
                vars.push(serde_json::json!({"key": k.trim(), "value": v.trim()}));
            }
        }
    }
    Json(serde_json::json!({"vars": vars})).into_response()
}

pub(crate) async fn site_env_put_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let env_path = state.site_dir(&site).join(".env");
    let mut lines = Vec::new();
    if let Some(vars) = payload.get("vars").and_then(|v| v.as_array()) {
        for item in vars {
            if let Some(k) = item.get("key").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                let v = item.get("value").and_then(|v| v.as_str()).unwrap_or("");
                lines.push(format!("{}={}", k, v));
            }
        }
    }
    let _ = std::fs::write(env_path, lines.join("\n"));
    if site.status.eq_ignore_ascii_case("active")
        && (site.runtime == "php" || site.runtime == "node")
    {
        state.stop_domain_workers(&site.domain);
        state.spawn_site_worker(&site);
    }
    Json(serde_json::json!({"ok": true})).into_response()
}

pub(crate) async fn site_redirects_get_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    Json(serde_json::json!({"redirects": site.redirects})).into_response()
}

pub(crate) async fn site_redirects_add_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let source = payload.get("source").and_then(|v| v.as_str()).unwrap_or("");
    let target = payload.get("target").and_then(|v| v.as_str()).unwrap_or("");
    let redirect_type = payload
        .get("redirect_type")
        .or_else(|| payload.get("type"))
        .and_then(|v| v.as_str())
        .unwrap_or("301");
    match state.add_site_redirect(&id, source, target, redirect_type) {
        Ok(redirects) => Json(serde_json::json!({"ok": true, "redirects": redirects})).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn site_redirects_remove_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let source = payload.get("source").and_then(|v| v.as_str()).unwrap_or("");
    match state.remove_site_redirect(&id, source) {
        Ok(redirects) => Json(serde_json::json!({"ok": true, "redirects": redirects})).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn site_aliases_get_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    Json(serde_json::json!({"aliases": site.aliases})).into_response()
}

pub(crate) async fn site_aliases_add_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let alias = payload.get("alias").and_then(|v| v.as_str()).unwrap_or("");
    match state.add_site_alias(&id, alias) {
        Ok(aliases) => Json(serde_json::json!({"ok": true, "aliases": aliases})).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn site_aliases_remove_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let alias = payload.get("alias").and_then(|v| v.as_str()).unwrap_or("");
    match state.remove_site_alias(&id, alias) {
        Ok(aliases) => Json(serde_json::json!({"ok": true, "aliases": aliases})).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn site_pass_protect_get_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    if let Some((user, _hash)) = state.get_site_pass_protect(&site.domain) {
        Json(serde_json::json!({"paths": ["/"], "users": [user]})).into_response()
    } else {
        Json(serde_json::json!({"paths": [], "users": []})).into_response()
    }
}

pub(crate) async fn site_pass_protect_add_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let user = payload.get("username").and_then(|v| v.as_str()).unwrap_or("admin");
    let pass = payload.get("password").and_then(|v| v.as_str()).unwrap_or("");
    match state.set_site_pass_protect(&site.domain, true, Some(user), Some(pass)) {
        Ok(()) => Json(serde_json::json!({"ok": true})).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn site_pass_protect_remove_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    match state.set_site_pass_protect(&site.domain, false, None, None) {
        Ok(()) => Json(serde_json::json!({"ok": true})).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn site_import_database_handler(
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

    let source_domain_opt = payload
        .get("source_domain")
        .or_else(|| payload.get("source_url"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);
    let target_domain_opt = payload
        .get("target_domain")
        .or_else(|| payload.get("target_url"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);
    let rename_db_flag = payload.get("rename_db").and_then(|v| v.as_bool()).unwrap_or(false);

    let requested_name = payload
        .get("db_name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or_else(|| {
            if rename_db_flag {
                if let Some(ref td) = target_domain_opt {
                    return databases::derive_db_name_from_domain(&site.domain, td)
                        .unwrap_or_else(|_| td.clone());
                }
            }
            site.domain.clone()
        });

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

    let stream = payload.get("stream").and_then(|v| v.as_bool()).unwrap_or(false);
    let site_dir = state.site_dir(&site);
    let domain = site.domain.clone();
    let site_id = site.id.clone();
    let rollback_id = site.id.clone();

    let (is_sqlite, data_bytes, unpack_msg) = match wordpress::unpack_uploaded_db_bytes(&filename, &raw_bytes) {
        Ok(v) => v,
        Err(e) => {
            if rollback_on_failure {
                state.unregister_site_keep_files(&rollback_id);
            }
            return json_err(StatusCode::BAD_REQUEST, e);
        }
    };

    let import_work = move |st: Arc<AppState>, job_opt: Option<String>| -> Result<(String, String, Option<u16>), mariadb::SqlImportError> {
        let log = |step: &str, lbl: &str, status: &str, pct: Option<u8>, msg: Option<&str>| {
            if let Some(ref jid) = job_opt {
                st.append_install_progress(jid, step, lbl, status, pct, msg, false);
            }
        };

        log("unpack", &unpack_msg, "done", Some(35), Some(&unpack_msg));
        let normalized_req = requested_name.replace(['.', '-'], "_");
        let clean_name = databases::sanitize_db_name(&normalized_req).map_err(mariadb::SqlImportError::Fatal)?;

        if is_sqlite {
            let db_dir = site_dir.join("database");
            let _ = std::fs::create_dir_all(&db_dir);
            let target_sqlite = if site_dir.join(".env").is_file() {
                db_dir.join("database.sqlite")
            } else {
                db_dir.join(format!("{}.sqlite", clean_name))
            };
            std::fs::write(&target_sqlite, &data_bytes)
                .map_err(|e| mariadb::SqlImportError::Fatal(format!("Failed saving SQLite database: {}", e)))?;
            upsert_site_env_kv(
                &site_dir,
                &[
                    ("DB_CONNECTION", "sqlite"),
                    ("DB_DATABASE", &target_sqlite.to_string_lossy()),
                ],
            );
            let _ = st.start_site(&site_id);
            log(
                "db_import",
                &format!("Imported SQLite database to {}", target_sqlite.display()),
                "done",
                Some(90),
                Some(&format!("Saved SQLite file at {}", target_sqlite.display())),
            );
            return Ok((clean_name, "sqlite".to_string(), None));
        }

        let port = st
            .get_mariadb_port()
            .ok_or_else(|| mariadb::SqlImportError::Fatal("MariaDB daemon is not running".to_string()))?;
        log("db_create", &format!("Preparing clean MariaDB database '{}'", clean_name), "in_progress", Some(50), None);
        let actual_name = mariadb::reset_database(port, &clean_name).map_err(mariadb::SqlImportError::Fatal)?;

        let dump_path = std::env::temp_dir().join(format!("dockpanel-site-db-{}.sql", uuid::Uuid::new_v4()));
        let effective_bytes = if let (Some(ref src_dom), Some(ref dst_dom)) = (&source_domain_opt, &target_domain_opt) {
            if !src_dom.eq_ignore_ascii_case(dst_dom) {
                let mut out_buf = Vec::with_capacity(data_bytes.len());
                let cursor = std::io::Cursor::new(&data_bytes);
                let _ = live_sync::rewrite_domains_stream(
                    cursor,
                    &mut out_buf,
                    data_bytes.len() as u64,
                    src_dom,
                    dst_dom,
                    |_, _, _| {},
                );
                out_buf
            } else {
                data_bytes.clone()
            }
        } else {
            data_bytes.clone()
        };
        std::fs::write(&dump_path, &effective_bytes)
            .map_err(|e| mariadb::SqlImportError::Fatal(format!("Failed staging SQL dump: {}", e)))?;
        let imp_res = mariadb::import_mysql_dump_with_compat(
            port,
            &actual_name,
            &dump_path,
            memory_limit_mb,
            apply_compat_fixes,
            |_, _, _| {},
        );
        let _ = std::fs::remove_file(&dump_path);
        if let Err(e) = imp_res {
            if rollback_on_failure {
                let _ = mariadb::drop_database(port, &actual_name);
            }
            return Err(e);
        }

        let port_str = port.to_string();
        upsert_site_env_kv(
            &site_dir,
            &[
                ("DB_CONNECTION", "mysql"),
                ("DB_HOST", "127.0.0.1"),
                ("DB_PORT", &port_str),
                ("DB_DATABASE", &actual_name),
                ("DB_USERNAME", "root"),
                ("DB_PASSWORD", ""),
            ],
        );
        let _ = st.start_site(&site_id);
        log(
            "db_import",
            &format!("Imported SQL dump into MariaDB database '{}'", actual_name),
            "done",
            Some(95),
            Some(&format!("Engine: MariaDB 127.0.0.1:{} | Database: {}", port, actual_name)),
        );
        Ok((actual_name, "mariadb".to_string(), Some(port)))
    };

    if stream {
        let job_id = format!("site-db-import-{}", uuid::Uuid::new_v4());
        let sse_url = format!("/api/sites/{}/wordpress/import-log/{}", site.id, job_id);
        state.append_install_progress(
            &job_id,
            "site_connect",
            &format!("Connected site folder for {}", domain),
            "done",
            Some(100),
            Some(&format!("Preparing database import for '{}'...", domain)),
            false,
        );

        let bg_state = state.clone();
        let bg_job = job_id.clone();
        let bg_domain = domain.clone();
        let bg_site_id = rollback_id.clone();
        tokio::spawn(async move {
            let rollback_note = || {
                if rollback_on_failure && bg_state.unregister_site_keep_files(&bg_site_id) {
                    format!(
                        "\n\nRolled back temporary site '{}' (website files preserved on disk) — returned to \"Unregistered Folders Ready to Import\".",
                        bg_domain
                    )
                } else {
                    String::new()
                }
            };
            if !is_sqlite && bg_state.get_mariadb_port().is_none() {
                if mariadb::find_mariadbd_binary().is_none() {
                    if let Err(e) = mariadb::install_mariadb_with_progress(|_, lbl, pct, msg| {
                        bg_state.append_install_progress(&bg_job, "mariadb", lbl, "in_progress", pct, msg.as_deref(), false);
                    })
                    .await
                    {
                        let full = format!("{}{}", e, rollback_note());
                        bg_state.append_install_progress(&bg_job, "complete", &format!("MariaDB install failed: {}", e), "error", None, Some(&full), true);
                        return;
                    }
                }
                let st_start = bg_state.clone();
                if let Err(e) = tokio::task::spawn_blocking(move || st_start.start_mariadb())
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r.map(|_| ()))
                {
                    let full = format!("{}{}", e, rollback_note());
                    bg_state.append_install_progress(&bg_job, "complete", &format!("Failed starting MariaDB: {}", e), "error", None, Some(&full), true);
                    return;
                }
            }

            let st_work = bg_state.clone();
            let job_work = bg_job.clone();
            let res = tokio::task::spawn_blocking(move || import_work(st_work, Some(job_work))).await;
            match res {
                Ok(Ok((db_name, engine, port))) => {
                    bg_state.record_event(
                        "import_database",
                        "site",
                        &bg_domain,
                        "Site Database Imported",
                        &format!("Imported {} database '{}' for {}", engine, db_name, bg_domain),
                        "success",
                    );
                    bg_state.append_install_progress(
                        &bg_job,
                        "complete",
                        &format!("Imported '{}' ({}) for {}", db_name, engine, bg_domain),
                        "done",
                        Some(100),
                        Some(&format!(
                            "Database: {} | Engine: {}{}",
                            db_name,
                            engine,
                            port.map(|p| format!(" (127.0.0.1:{})", p)).unwrap_or_default()
                        )),
                        true,
                    );
                }
                Ok(Err(imp_err)) => {
                    let err_msg = imp_err.message().to_string();
                    let full = format!("{}{}", err_msg, rollback_note());
                    bg_state.record_event(
                        "import_database_error",
                        "site",
                        &bg_domain,
                        "Database Import Failed",
                        &full,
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
                        &bg_job,
                        "complete",
                        &format!("Database import failed: {}", err_msg),
                        "error",
                        None,
                        Some(&full),
                        extra_meta,
                        true,
                    );
                }
                Err(e) => {
                    let msg = format!("{}{}", e, rollback_note());
                    bg_state.append_install_progress(&bg_job, "complete", &format!("Worker error: {}", e), "error", None, Some(&msg), true);
                }
            }
        });

        return Json(serde_json::json!({
            "ok": true,
            "streaming": true,
            "job_id": job_id,
            "sse_url": sse_url,
        }))
        .into_response();
    }

    if !is_sqlite && state.get_mariadb_port().is_none() {
        if mariadb::find_mariadbd_binary().is_none() {
            if let Err(e) = mariadb::install_mariadb_with_progress(|_, _, _, _| {}).await {
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, e);
            }
        }
        let st_start = state.clone();
        if let Err(e) = tokio::task::spawn_blocking(move || st_start.start_mariadb())
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r.map(|_| ()))
        {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, e);
        }
    }

    let st_work = state.clone();
    match tokio::task::spawn_blocking(move || import_work(st_work, None)).await {
        Ok(Ok((db_name, engine, port))) => {
            state.record_event(
                "import_database",
                "site",
                &domain,
                "Site Database Imported",
                &format!("Imported {} database '{}' for {}", engine, db_name, domain),
                "success",
            );
            Json(serde_json::json!({
                "ok": true,
                "db_name": db_name,
                "engine": engine,
                "port": port,
            }))
            .into_response()
        }
        Ok(Err(imp_err)) => {
            if rollback_on_failure {
                state.unregister_site_keep_files(&rollback_id);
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
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn site_git_status_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    let st = tokio::task::spawn_blocking(move || git_repo::get_status(&site_dir))
        .await
        .unwrap_or_else(|e| git_repo::GitRepoStatus {
            git_available: false,
            git_version: None,
            initialized: false,
            doc_root: String::new(),
            branch: None,
            branches: Vec::new(),
            remote_name: None,
            remote_url: None,
            clean: true,
            changed_files: 0,
            recent_commits: Vec::new(),
            has_gitignore: false,
            error: Some(e.to_string()),
        });
    Json(st).into_response()
}

pub(crate) async fn site_git_init_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<git_repo::GitInitRequest>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    let dom = site.domain.clone();
    match tokio::task::spawn_blocking(move || git_repo::init_repo(&site_dir, &req)).await {
        Ok(Ok((status, output))) => {
            state.record_event("git_init", "site", &dom, "Initialized Git Repository", &output, "success");
            Json(serde_json::json!({ "ok": true, "status": status, "output": output })).into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn site_git_connect_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<git_repo::GitConnectRequest>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    let dom = site.domain.clone();
    match tokio::task::spawn_blocking(move || git_repo::connect_repo(&site_dir, &req)).await {
        Ok(Ok((status, output))) => {
            state.record_event("git_connect", "site", &dom, "Connected Git Repository", &output, "success");
            Json(serde_json::json!({ "ok": true, "status": status, "output": output })).into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn site_git_pull_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<git_repo::GitPullRequest>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    let dom = site.domain.clone();
    match tokio::task::spawn_blocking(move || git_repo::pull_repo(&site_dir, &req)).await {
        Ok(Ok((status, output))) => {
            state.record_event("git_pull", "site", &dom, "Git Pull Completed", &output, "success");
            Json(serde_json::json!({ "ok": true, "status": status, "output": output })).into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn site_git_commit_push_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<git_repo::GitCommitPushRequest>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    let dom = site.domain.clone();
    match tokio::task::spawn_blocking(move || git_repo::commit_and_push(&site_dir, &req)).await {
        Ok(Ok((status, output))) => {
            state.record_event("git_commit_push", "site", &dom, "Git Commit/Push Completed", &output, "success");
            Json(serde_json::json!({ "ok": true, "status": status, "output": output })).into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn site_git_disconnect_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    let dom = site.domain.clone();
    match tokio::task::spawn_blocking(move || git_repo::disconnect_remote(&site_dir)).await {
        Ok(Ok(status)) => {
            state.record_event("git_disconnect", "site", &dom, "Disconnected Git Remote", "Removed origin remote", "info");
            Json(serde_json::json!({ "ok": true, "status": status })).into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn site_stats_handler(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    Json(state.get_site_traffic_stats(&site.domain)).into_response()
}

pub(crate) async fn site_bandwidth_handler(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let stats = state.get_site_traffic_stats(&site.domain);
    let bytes = stats["bytes_sent"].as_u64().unwrap_or(0);
    let ym = chrono::Local::now().format("%Y-%m").to_string();
    Json(serde_json::json!({
        "used_bytes_this_month": bytes,
        "year_month": ym,
    }))
    .into_response()
}

pub(crate) async fn site_tunnel_status_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let active = crate::tunnels::get_site_tunnel(&state, &site.domain);
    Json(serde_json::json!({
        "active": active.is_some(),
        "cloudflared_installed": crate::tunnels::find_cloudflared_binary().is_some(),
        "tunnel": active,
    }))
    .into_response()
}

pub(crate) async fn site_tunnel_start_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    match crate::tunnels::start_site_tunnel(&state, &id).await {
        Ok(info) => {
            state.record_event(
                "tunnel_start",
                "site",
                &info.domain,
                "Live Preview Tunnel Started",
                &format!("Public preview live at {}", info.public_url),
                "success",
            );
            Json(serde_json::json!({
                "ok": true,
                "active": true,
                "tunnel": info,
            }))
            .into_response()
        }
        Err(e) => json_err(StatusCode::BAD_GATEWAY, e),
    }
}

pub(crate) async fn site_tunnel_stop_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let stopped = crate::tunnels::stop_site_tunnel(&state, &site.domain);
    if stopped {
        state.record_event(
            "tunnel_stop",
            "site",
            &site.domain,
            "Live Preview Tunnel Stopped",
            &format!("Closed public tunnel for {}", site.domain),
            "info",
        );
    }
    Json(serde_json::json!({
        "ok": true,
        "stopped": stopped,
        "active": false,
    }))
    .into_response()
}

pub(crate) async fn site_xdebug_get_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let php_exe = state::find_php_binary_exact(&site.php_version)
        .or_else(|| state::find_php_binary(Some(&site.php_version)));
    let installed = php_exe
        .as_deref()
        .map(crate::xdebug::is_xdebug_installed_for_php)
        .unwrap_or(false);
    let dll_path = php_exe
        .as_deref()
        .and_then(crate::xdebug::xdebug_dll_path_for_php)
        .map(|p| p.to_string_lossy().to_string());
    Json(serde_json::json!({
        "mode": site.xdebug_mode,
        "port": site.xdebug_port,
        "php_version": site.php_version,
        "installed": installed,
        "dll_path": dll_path,
        "profiles_dir": crate::xdebug::xdebug_profiles_dir(&state.config_dir).to_string_lossy().to_string(),
    }))
    .into_response()
}

pub(crate) async fn site_xdebug_put_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let raw_mode = payload.get("mode").and_then(|v| v.as_str()).unwrap_or("off");
    let mode = match crate::xdebug::validate_xdebug_mode(raw_mode) {
        Ok(m) => m,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, e),
    };
    let port = payload
        .get("port")
        .and_then(|v| v.as_u64())
        .and_then(|p| u16::try_from(p).ok())
        .unwrap_or(site.xdebug_port);
    let auto_install = payload
        .get("auto_install")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    if mode != "off" && auto_install {
        let Some(php_exe) = state::find_php_binary_exact(&site.php_version)
            .or_else(|| state::find_php_binary(Some(&site.php_version)))
        else {
            return json_err(
                StatusCode::BAD_REQUEST,
                format!("PHP {} binary not found; install PHP {} first", site.php_version, site.php_version),
            );
        };
        if !crate::xdebug::is_xdebug_installed_for_php(&php_exe) {
            if let Err(e) = crate::xdebug::ensure_xdebug_installed(&php_exe).await {
                return json_err(StatusCode::BAD_GATEWAY, e);
            }
        }
    }

    match state.update_site_xdebug(&site.id, &mode, port) {
        Ok(updated) => {
            state.record_event(
                "xdebug_toggle",
                "site",
                &updated.domain,
                "Xdebug Mode Updated",
                &format!("Set Xdebug mode to '{}' (port {}) for {}", updated.xdebug_mode, updated.xdebug_port, updated.domain),
                "info",
            );
            Json(serde_json::json!({
                "ok": true,
                "mode": updated.xdebug_mode,
                "port": updated.xdebug_port,
                "installed": true,
            }))
            .into_response()
        }
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn site_xdebug_vscode_config_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    match crate::xdebug::write_vscode_launch_config(&site_dir, &site.domain, site.xdebug_port) {
        Ok(path) => Json(serde_json::json!({
            "ok": true,
            "path": path.to_string_lossy().to_string(),
            "port": site.xdebug_port,
        }))
        .into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

pub(crate) async fn site_processes_list_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let presets = crate::processes::process_presets_for_site(&site.runtime, site.php_preset.as_deref());
    match crate::processes::list_site_processes(&state, &id) {
        Ok(processes) => Json(serde_json::json!({
            "processes": processes,
            "presets": presets,
        }))
        .into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn site_processes_add_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let name = payload.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let command = payload.get("command").and_then(|v| v.as_str()).unwrap_or("");
    let cwd_rel = payload.get("cwd_rel").and_then(|v| v.as_str()).unwrap_or("");
    let auto_start = payload.get("auto_start").and_then(|v| v.as_bool()).unwrap_or(false);
    let restart_on_crash = payload.get("restart_on_crash").and_then(|v| v.as_bool()).unwrap_or(true);
    let start_now = payload.get("start_now").and_then(|v| v.as_bool()).unwrap_or(false);

    match state.add_site_process(&id, name, command, cwd_rel, auto_start, restart_on_crash) {
        Ok(spec) => {
            if start_now {
                let _ = crate::processes::start_site_process(&state, &id, &spec.id);
            }
            (StatusCode::CREATED, Json(spec)).into_response()
        }
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn site_processes_delete_handler(
    State(state): State<Arc<AppState>>,
    Path((id, pid)): Path<(String, String)>,
) -> Response {
    match state.remove_site_process(&id, &pid) {
        Ok(true) => Json(serde_json::json!({ "ok": true })).into_response(),
        Ok(false) => json_err(StatusCode::NOT_FOUND, "Process not found"),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn site_processes_start_handler(
    State(state): State<Arc<AppState>>,
    Path((id, pid)): Path<(String, String)>,
) -> Response {
    match crate::processes::start_site_process(&state, &id, &pid) {
        Ok(view) => Json(view).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn site_processes_stop_handler(
    State(state): State<Arc<AppState>>,
    Path((id, pid)): Path<(String, String)>,
) -> Response {
    match crate::processes::stop_site_process(&state, &id, &pid) {
        Ok(stopped) => Json(serde_json::json!({ "ok": true, "stopped": stopped })).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn site_processes_logs_handler(
    State(state): State<Arc<AppState>>,
    Path((id, pid)): Path<(String, String)>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let lines = q
        .get("lines")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(150);
    let log_lines = crate::processes::read_process_log_tail(&state.config_dir, &site.domain, &pid, lines);
    Json(serde_json::json!({ "lines": log_lines })).into_response()
}

pub(crate) async fn site_local_cron_list_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let st = state.clone();
    match tokio::task::spawn_blocking(move || crate::cron_runner::inspect_site_local_crons(&st, &id)).await {
        Ok(Ok(data)) => Json(data).into_response(),
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

pub(crate) async fn site_local_cron_run_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    payload: Option<Json<serde_json::Value>>,
) -> Response {
    let hook = payload
        .and_then(|Json(v)| v.get("hook").and_then(|h| h.as_str()).map(String::from));
    let st = state.clone();
    match tokio::task::spawn_blocking(move || {
        crate::cron_runner::run_site_local_cron(&st, &id, hook.as_deref())
    })
    .await
    {
        Ok(Ok(data)) => Json(data).into_response(),
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

pub(crate) async fn site_local_cron_toggle_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let enabled = payload.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false);
    match state.set_site_local_cron_enabled(&id, enabled) {
        Ok(site) => Json(serde_json::json!({
            "ok": true,
            "local_cron_enabled": site.local_cron_enabled,
        }))
        .into_response(),
        Err(e) => json_err(StatusCode::NOT_FOUND, e),
    }
}

pub(crate) async fn site_staging_safe_mode_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let enabled = payload.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false);
    match state.set_site_staging_safe_mode(&id, enabled) {
        Ok((site, guard)) => {
            state.record_event(
                "staging_safe_mode",
                "site",
                &site.domain,
                if enabled { "Staging Safe Mode Enabled" } else { "Staging Safe Mode Disabled" },
                if enabled {
                    "Installed mu-plugin blocking external webhooks, payment calls, and indexing"
                } else {
                    "Removed Staging Safe Mode mu-plugin"
                },
                "info",
            );
            Json(serde_json::json!({
                "ok": true,
                "staging_safe_mode": site.staging_safe_mode,
                "guard": guard,
            }))
            .into_response()
        }
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn site_multisite_get_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    let php_ver = site.php_version.clone();
    let mode = site.multisite_mode.clone();
    let info = tokio::task::spawn_blocking(move || {
        let php = crate::state::find_php_binary_exact(&php_ver)
            .or_else(|| crate::state::find_php_binary(Some(&php_ver)));
        crate::wordpress::inspect_wp_multisite(&site_dir, php.as_deref())
    })
    .await
    .unwrap_or_else(|_| serde_json::json!({ "detected": false, "subsites": [] }));

    Json(serde_json::json!({
        "mode": mode,
        "staging_safe_mode": site.staging_safe_mode,
        "detected": info["detected"],
        "detected_mode": info["detected_mode"],
        "subsites": info["subsites"],
    }))
    .into_response()
}

pub(crate) async fn site_multisite_put_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let mode = payload.get("mode").and_then(|v| v.as_str()).map(String::from);
    match state.set_site_multisite_mode(&id, mode) {
        Ok(site) => Json(serde_json::json!({
            "ok": true,
            "mode": site.multisite_mode,
        }))
        .into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn site_multisite_sync_hosts_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    payload: Option<Json<serde_json::Value>>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let extra_subdomains: Vec<String> = payload
        .and_then(|Json(v)| v.get("subdomains").and_then(|a| a.as_array()).cloned())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| v.as_str().map(String::from))
        .collect();
    let site_dir = state.site_dir(&site);
    let php_ver = site.php_version.clone();
    let primary_domain = site.domain.clone();
    let st = state.clone();

    let synced = tokio::task::spawn_blocking(move || {
        let php = crate::state::find_php_binary_exact(&php_ver)
            .or_else(|| crate::state::find_php_binary(Some(&php_ver)));
        let info = crate::wordpress::inspect_wp_multisite(&site_dir, php.as_deref());
        let mut domains = std::collections::BTreeSet::new();
        domains.insert(primary_domain.to_lowercase());
        if let Some(arr) = info.get("subsites").and_then(|v| v.as_array()) {
            for s in arr {
                if let Some(d) = s.get("domain").and_then(|v| v.as_str()) {
                    let clean = d.trim().to_lowercase();
                    if !clean.is_empty() {
                        domains.insert(clean);
                    }
                }
            }
        }
        for sub in extra_subdomains {
            let clean = sub.trim().to_lowercase();
            if !clean.is_empty() {
                if clean.contains('.') {
                    domains.insert(clean);
                } else {
                    domains.insert(format!("{clean}.{}", primary_domain.to_lowercase()));
                }
            }
        }
        let mut ok_hosts = Vec::new();
        let mut errors = Vec::new();
        for d in domains {
            if let Ok(valid) = crate::hosts_manager::validate_domain(&d) {
                let valid_owned = valid.to_string();
                match crate::hosts_manager::sync_domain_to_hosts(&valid_owned) {
                    Ok(_) => {
                        let _ = st.ensure_site_ssl(&valid_owned);
                        ok_hosts.push(valid_owned);
                    }
                    Err(e) => errors.push(format!("{valid_owned}: {e}")),
                }
            }
        }
        (ok_hosts, errors)
    })
    .await
    .unwrap_or_default();

    Json(serde_json::json!({
        "ok": synced.1.is_empty(),
        "synced_domains": synced.0,
        "errors": synced.1,
    }))
    .into_response()
}

#[cfg(test)]
mod health_settings_score_tests {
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
            last_scheduled_backup_at: None,
        }
    }

    #[test]
    fn health_score_reflects_live_metrics_not_hardcoded_100() {
        let (perfect, checks) = compute_desktop_health_checks(true, 200, 18, true, Some(4), 0, 0);
        assert_eq!(perfect, 100);
        assert_eq!(checks.len(), 4);
        assert!(checks.iter().all(|c| c.passed));

        // Active site without SSL, without backup, and with fatal PHP error must score well below 100
        let (degraded, bad_checks) = compute_desktop_health_checks(true, 200, 45, false, None, 2, 0);
        assert_eq!(degraded, 40); // 35 reachability + 0 ssl + 0 backup + 5 fatal errors
        assert!(bad_checks.iter().any(|c| c.id == "ssl" && !c.passed && c.fix_action == Some("provision_ssl")));
        assert!(bad_checks.iter().any(|c| c.id == "backup" && !c.passed));
        assert!(bad_checks.iter().any(|c| c.id == "php_errors" && !c.passed));
    }

    #[test]
    fn settings_score_penalizes_eol_php_low_memory_xdebug_and_missing_ssl() {
        let perfect_site = sample_site();
        let (perfect, _) = compute_desktop_settings_checks(&perfect_site, true);
        assert_eq!(perfect, 100);

        let mut weak = sample_site();
        weak.php_version = "7.4".to_string();
        weak.php_memory_mb = 64;
        weak.max_upload_mb = 16;
        weak.xdebug_mode = "debug".to_string();
        weak.backup_schedule = "off".to_string();
        weak.ssl_enabled = false;

        let (score, checks) = compute_desktop_settings_checks(&weak, false);
        assert_eq!(score, 10); // 5 php_version + 0 memory + 0 upload + 0 https + 5 xdebug + 0 backup_schedule
        assert_eq!(checks.iter().filter(|c| !c.passed).count(), 6);
        assert!(checks.iter().all(|c| c.fix_action.is_some()));
    }

    #[test]
    fn php_version_support_helper_distinguishes_active_vs_eol() {
        assert!(!is_php_version_supported("7.4"));
        assert!(!is_php_version_supported("8.0"));
        assert!(!is_php_version_supported("8.1"));
        assert!(is_php_version_supported("8.2"));
        assert!(is_php_version_supported("8.3"));
        assert!(is_php_version_supported("8.4"));
        assert!(is_php_version_supported("8.5"));
    }

    #[tokio::test]
    async fn test_settings_score_fix_returns_grade_and_auto_fixable() {
        use axum::body::{to_bytes, Body};
        use axum::http::Request;
        use tower::ServiceExt;

        // 1. score_grade boundaries A..F
        assert_eq!(score_grade(100), "A");
        assert_eq!(score_grade(90), "A");
        assert_eq!(score_grade(89), "B");
        assert_eq!(score_grade(75), "B");
        assert_eq!(score_grade(74), "C");
        assert_eq!(score_grade(60), "C");
        assert_eq!(score_grade(59), "D");
        assert_eq!(score_grade(40), "D");
        assert_eq!(score_grade(39), "F");
        assert_eq!(score_grade(0), "F");

        // 2. compute_desktop_settings_checks sets auto_fixable properly
        let perfect_site = sample_site();
        let (_, perfect_checks) = compute_desktop_settings_checks(&perfect_site, true);
        assert!(perfect_checks.iter().all(|c| !c.auto_fixable));

        let mut weak = sample_site();
        weak.id = "weak-1".to_string();
        weak.domain = "weak.local".to_string();
        weak.status = "stopped".to_string();
        weak.php_version = "7.4".to_string();
        weak.php_memory_mb = 64;
        weak.max_upload_mb = 16;
        weak.xdebug_mode = "debug".to_string();
        weak.backup_schedule = "off".to_string();
        weak.ssl_enabled = false;

        let (_, weak_checks) = compute_desktop_settings_checks(&weak, false);
        assert!(weak_checks.iter().all(|c| !c.passed && c.auto_fixable));
        let ssl_chk = weak_checks
            .iter()
            .find(|c| c.fix_action == Some("provision_ssl"))
            .expect("provision_ssl check");
        assert!(ssl_chk.auto_fixable);

        // 3. POST /sites/{id}/settings-score/fix emits grade + auto_fixable in JSON
        let tmp = std::env::temp_dir().join(format!(
            "dockpanel_settings_fix_{}",
            uuid::Uuid::new_v4()
        ));
        let state = Arc::new(AppState::new_with_dirs(tmp.join("cfg"), tmp.join("sites")));
        {
            let mut data = state.data.lock().unwrap();
            data.sites.push(weak.clone());
        }

        let router = build_api_router(state);
        let res = router
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/sites/{}/settings-score/fix", weak.id))
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"action":"raise_memory"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);

        let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["ok"], true);
        let score = body["score"].as_u64().expect("score") as u32;
        let expected_grade = score_grade(score);
        assert_eq!(body["grade"].as_str(), Some(expected_grade));
        assert!(["A", "B", "C", "D", "F"].contains(&expected_grade));

        let resp_checks = body["checks"].as_array().expect("checks array");
        let mem = resp_checks
            .iter()
            .find(|c| c["id"] == "php_memory")
            .expect("php_memory check");
        assert_eq!(mem["passed"], true);
        assert_eq!(mem["auto_fixable"], false);

        let ssl = resp_checks
            .iter()
            .find(|c| c["fix_action"] == "provision_ssl")
            .expect("provision_ssl check");
        assert_eq!(ssl["passed"], false);
        assert_eq!(ssl["auto_fixable"], true);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}

#[cfg(test)]
mod app_lifecycle_tests {
    use super::*;

    fn sample_node_site() -> state::LocalSite {
        state::LocalSite {
            id: "node-1".to_string(),
            domain: "nodeapp.test".to_string(),
            runtime: "node".to_string(),
            php_version: "8.4".to_string(),
            document_root: "C:\\sites\\nodeapp.test".to_string(),
            status: "active".to_string(),
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
            ssl_enabled: true,
            php_preset: None,
            enabled: true,
            max_upload_mb: 64,
            php_memory_mb: 256,
            php_max_workers: 4,
            app_command: Some("node server.js".to_string()),
            proxy_port: Some(3000),
            aliases: vec![],
            redirects: vec![],
            xdebug_mode: "off".to_string(),
            xdebug_port: 9003,
            background_processes: vec![],
            local_cron_enabled: false,
            staging_safe_mode: false,
            multisite_mode: None,
            backup_schedule: "off".to_string(),
            last_scheduled_backup_at: None,
        }
    }

    #[test]
    fn test_app_status_payload_includes_systemd_compat_fields() {
        let site = sample_node_site();

        let running = build_app_status_json(&site, true, &[3000], Some(4242), None);
        assert_eq!(running["active"], true);
        assert_eq!(running["status"], "running");
        assert_eq!(running["active_state"], "active");
        assert_eq!(running["sub_state"], "running");
        assert_eq!(running["pid"], 4242);
        assert!(running["exit_code"].is_null());
        assert_eq!(running["port"], 3000);
        assert_eq!(running["worker_ports"], serde_json::json!([3000]));
        assert_eq!(running["worker_count"], 1);
        assert_eq!(running["runtime"], "node");
        assert_eq!(running["app_command"], "node server.js");

        let stopped = build_app_status_json(&site, false, &[], None, None);
        assert_eq!(stopped["active"], false);
        assert_eq!(stopped["status"], "stopped");
        assert_eq!(stopped["active_state"], "inactive");
        assert_eq!(stopped["sub_state"], "stopped");
        assert!(stopped["pid"].is_null());
        assert!(stopped["exit_code"].is_null());

        let exited = build_app_status_json(&site, false, &[], None, Some(1));
        assert_eq!(exited["active"], false);
        assert_eq!(exited["status"], "stopped");
        assert_eq!(exited["active_state"], "inactive");
        assert_eq!(exited["sub_state"], "exited");
        assert!(exited["pid"].is_null());
        assert_eq!(exited["exit_code"], 1);
    }

    #[test]
    fn test_validate_app_action_rejects_unknown() {
        assert_eq!(validate_app_action("start").unwrap(), "start");
        assert_eq!(validate_app_action("stop").unwrap(), "stop");
        assert_eq!(validate_app_action("restart").unwrap(), "restart");
        assert!(validate_app_action("reload").is_err());
        assert!(validate_app_action("").is_err());
        assert!(validate_app_action("   ").is_err());
    }

    #[tokio::test]
    async fn test_app_action_and_status_routes() {
        use axum::body::{to_bytes, Body};
        use axum::http::Request;
        use tower::ServiceExt;

        let tmp = std::env::temp_dir().join(format!("dockpanel_app_action_{}", uuid::Uuid::new_v4()));
        let state = Arc::new(AppState::new_with_dirs(tmp.join("cfg"), tmp.join("sites")));
        let site = state
            .create_site_with_options(
                "nodeapp.test",
                Some("node"),
                None,
                None,
                Some("node server.js"),
                Some(3123),
            )
            .expect("create node site");

        let router = build_api_router(state.clone());

        // Unknown action -> 400
        let res = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/sites/{}/app/action", site.id))
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"action":"reload"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);

        // Unknown site -> 404
        let res = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/sites/does-not-exist/app/action")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"action":"start"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND);

        // Stop existing site -> 200 with full status schema
        let res = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/sites/{}/app/action", site.id))
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"action":"stop"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["ok"], true);
        assert_eq!(body["action"], "stop");
        assert_eq!(body["status"], "stopped");
        assert_eq!(body["active_state"], "inactive");
        assert_eq!(body["sub_state"], "stopped");
        assert!(body["pid"].is_null());
        assert!(body["exit_code"].is_null());
        assert_eq!(body["site"]["id"], site.id);

        // GET status -> 200 with systemd-compat + legacy fields
        let res = router
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(format!("/sites/{}/app/status", site.id))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        let status_body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(status_body["active"], false);
        assert_eq!(status_body["status"], "stopped");
        assert_eq!(status_body["active_state"], "inactive");
        assert_eq!(status_body["sub_state"], "stopped");
        assert_eq!(status_body["runtime"], "node");
        assert_eq!(status_body["app_command"], "node server.js");

        let _ = std::fs::remove_dir_all(&tmp);
    }
}

#[cfg(test)]
mod task4_perf_tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use tower::ServiceExt;

    #[tokio::test]
    async fn test_thumbnail_svg_fallback_is_cached_to_disk() {
        let tmp = std::env::temp_dir().join(format!(
            "dockpanel_t4_svg_cache_{}",
            uuid::Uuid::new_v4()
        ));
        let config_dir = tmp.join("cfg");
        let sites_dir = tmp.join("sites");
        let state = Arc::new(AppState::new_with_dirs(config_dir.clone(), sites_dir));
        let site = state
            .create_site_with_options("svgcache.test", Some("php"), None, None, None, None)
            .expect("create site");
        let site_dir = state.site_dir(&site);
        let router = build_api_router(state.clone());

        // 1. Cold request generates fallback SVG and persists it to .bin/.ct
        let r1 = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/sites/thumbnail?domain=svgcache.test")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::OK);
        assert_eq!(
            r1.headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok()),
            Some("image/svg+xml")
        );
        let body1 = String::from_utf8(to_bytes(r1.into_body(), usize::MAX).await.unwrap().to_vec()).unwrap();
        assert!(body1.contains("svgcache.test"));
        assert!(!state.is_site_worker_running("svgcache.test"));

        let bin_path = config_dir.join("thumbnails").join("svgcache.test.bin");
        let ct_path = config_dir.join("thumbnails").join("svgcache.test.ct");
        assert!(bin_path.is_file(), "fallback SVG must be persisted to .bin");
        assert_eq!(
            std::fs::read_to_string(&ct_path).unwrap(),
            "image/svg+xml"
        );
        assert_eq!(std::fs::read(&bin_path).unwrap(), body1.as_bytes());

        // 2. Write a marker <title> in index.html; non-refresh request within 24h must still serve disk cache
        std::fs::write(
            site_dir.join("index.html"),
            "<html><head><title>Refreshed After Cache</title></head></html>",
        )
        .unwrap();
        let r2 = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/sites/thumbnail?domain=svgcache.test")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r2.status(), StatusCode::OK);
        let body2 = String::from_utf8(to_bytes(r2.into_body(), usize::MAX).await.unwrap().to_vec()).unwrap();
        assert_eq!(body2, body1, "must serve persisted SVG cache within 24h TTL");
        assert!(!body2.contains("Refreshed After Cache"));

        // 3. Backdate .bin mtime > 24h so TTL expires and auto-refreshes
        let expired_time = std::time::SystemTime::now() - std::time::Duration::from_secs(25 * 3600);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&bin_path)
            .unwrap()
            .set_modified(expired_time)
            .unwrap();
        let r3 = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/sites/thumbnail?domain=svgcache.test")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r3.status(), StatusCode::OK);
        let body3 = String::from_utf8(to_bytes(r3.into_body(), usize::MAX).await.unwrap().to_vec()).unwrap();
        assert!(
            body3.contains("Refreshed After Cache"),
            "expired >24h SVG cache must auto-refresh"
        );

        // 4. Write new <title> and verify ?refresh=1 bypasses fresh disk cache
        std::fs::write(
            site_dir.join("index.html"),
            "<html><head><title>Forced Refresh Title</title></head></html>",
        )
        .unwrap();
        let r4 = router
            .oneshot(
                Request::builder()
                    .uri("/sites/thumbnail?domain=svgcache.test&refresh=1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r4.status(), StatusCode::OK);
        let body4 = String::from_utf8(to_bytes(r4.into_body(), usize::MAX).await.unwrap().to_vec()).unwrap();
        assert!(body4.contains("Forced Refresh Title"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn test_metrics_overview_cache_returns_fresh_and_invalidates() {
        let tmp = std::env::temp_dir().join(format!(
            "dockpanel_t4_metrics_cache_{}",
            uuid::Uuid::new_v4()
        ));
        let state = Arc::new(AppState::new_with_dirs(tmp.join("cfg"), tmp.join("sites")));
        let site = state
            .create_site_with_options("metricscache.test", Some("php"), None, None, None, None)
            .expect("create site");
        let site_dir = state.site_dir(&site);
        let router = build_api_router(state.clone());

        // 1. Cold miss -> computes initial disk size and populates cache
        let r1 = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/sites/metrics-overview")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::OK);
        let m1: serde_json::Value =
            serde_json::from_slice(&to_bytes(r1.into_body(), usize::MAX).await.unwrap()).unwrap();
        let base_bytes = m1[&site.id]["disk_usage_bytes"]
            .as_u64()
            .expect("disk_usage_bytes");

        // 2. Write 4096 bytes on disk; fresh (<180s) hit must still return cached base_bytes
        std::fs::write(site_dir.join("blob.bin"), vec![b'x'; 4096]).unwrap();
        let r2 = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/sites/metrics-overview")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let m2: serde_json::Value =
            serde_json::from_slice(&to_bytes(r2.into_body(), usize::MAX).await.unwrap()).unwrap();
        assert_eq!(m2[&site.id]["disk_usage_bytes"], base_bytes);

        // 3. ?refresh=1 forces recomputation
        let r3 = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/sites/metrics-overview?refresh=1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let m3: serde_json::Value =
            serde_json::from_slice(&to_bytes(r3.into_body(), usize::MAX).await.unwrap()).unwrap();
        assert_eq!(m3[&site.id]["disk_usage_bytes"], base_bytes + 4096);

        // 4. Write more bytes, verify cached, then invalidate_metrics_overview_cache() -> +6144
        std::fs::write(site_dir.join("blob2.bin"), vec![b'y'; 2048]).unwrap();
        state.invalidate_metrics_overview_cache();
        let r4 = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/sites/metrics-overview")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let m4: serde_json::Value =
            serde_json::from_slice(&to_bytes(r4.into_body(), usize::MAX).await.unwrap()).unwrap();
        assert_eq!(m4[&site.id]["disk_usage_bytes"], base_bytes + 6144);

        // 5. Creating another site automatically invalidates cache
        let site2 = state
            .create_site_with_options("metricscache2.test", Some("static"), None, None, None, None)
            .expect("create site2");
        let r5 = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/sites/metrics-overview")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let m5: serde_json::Value =
            serde_json::from_slice(&to_bytes(r5.into_body(), usize::MAX).await.unwrap()).unwrap();
        assert!(m5.get(&site2.id).is_some(), "new site must invalidate metrics overview cache");
        let base_s2 = m5[&site2.id]["disk_usage_bytes"]
            .as_u64()
            .expect("site2 disk_usage_bytes");

        // 6. Stale (>=180s) returns stale value immediately and refreshes in background
        std::fs::write(state.site_dir(&site2).join("s2.bin"), vec![b'z'; 1024]).unwrap();
        {
            let mut cache = state
                .metrics_overview_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some((ref mut ts, _)) = cache.data {
                *ts = std::time::Instant::now() - std::time::Duration::from_secs(200);
            }
        }
        let r6 = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/sites/metrics-overview")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let m6: serde_json::Value =
            serde_json::from_slice(&to_bytes(r6.into_body(), usize::MAX).await.unwrap()).unwrap();
        assert_eq!(m6[&site2.id]["disk_usage_bytes"], base_s2, "stale SWR hit must return stale payload immediately");

        let mut refreshed = false;
        for _ in 0..40 {
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            let r7 = router
                .clone()
                .oneshot(
                    Request::builder()
                        .uri("/sites/metrics-overview")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let m7: serde_json::Value =
                serde_json::from_slice(&to_bytes(r7.into_body(), usize::MAX).await.unwrap()).unwrap();
            if m7[&site2.id]["disk_usage_bytes"] == base_s2 + 1024 {
                refreshed = true;
                break;
            }
        }
        assert!(refreshed, "background SWR refresh must update cached metrics overview");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn test_php_extensions_cache_keys_by_path_and_mtime() {
        let tmp = std::env::temp_dir().join(format!(
            "dockpanel_t4_php_ext_{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&tmp).unwrap();
        let state = Arc::new(AppState::new_with_dirs(tmp.join("cfg"), tmp.join("sites")));

        let log1 = tmp.join("calls1.txt");
        let log2 = tmp.join("calls2.txt");

        #[cfg(windows)]
        let (php1, php2) = {
            let p1 = tmp.join("php1.cmd");
            let p2 = tmp.join("php2.cmd");
            std::fs::write(
                &p1,
                format!(
                    "@echo off\r\necho hit>>\"{}\"\r\necho [PHP Modules]\r\necho curl\r\necho mbstring\r\n",
                    log1.display()
                ),
            )
            .unwrap();
            std::fs::write(
                &p2,
                format!(
                    "@echo off\r\necho hit>>\"{}\"\r\necho [PHP Modules]\r\necho gd\r\necho zip\r\n",
                    log2.display()
                ),
            )
            .unwrap();
            (p1, p2)
        };
        #[cfg(not(windows))]
        let (php1, php2) = {
            use std::os::unix::fs::PermissionsExt;
            let p1 = tmp.join("php1.sh");
            let p2 = tmp.join("php2.sh");
            std::fs::write(
                &p1,
                format!("#!/bin/sh\necho hit >> '{}'\necho '[PHP Modules]'\necho curl\necho mbstring\n", log1.display()),
            ).unwrap();
            std::fs::write(
                &p2,
                format!("#!/bin/sh\necho hit >> '{}'\necho '[PHP Modules]'\necho gd\necho zip\n", log2.display()),
            ).unwrap();
            std::fs::set_permissions(&p1, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::set_permissions(&p2, std::fs::Permissions::from_mode(0o755)).unwrap();
            (p1, p2)
        };

        // 1. First load executes php1
        let exts1 = load_php_installed_extensions(&state, &php1).await;
        assert_eq!(exts1, vec!["curl", "mbstring"]);
        assert_eq!(std::fs::read_to_string(&log1).unwrap().lines().count(), 1);

        // 2. Second load with same path + same mtime hits cache (does NOT execute php1 again)
        let exts1_cached = load_php_installed_extensions(&state, &php1).await;
        assert_eq!(exts1_cached, vec!["curl", "mbstring"]);
        assert_eq!(std::fs::read_to_string(&log1).unwrap().lines().count(), 1);

        // 3. Different path php2 gets its own cache entry
        let exts2 = load_php_installed_extensions(&state, &php2).await;
        assert_eq!(exts2, vec!["gd", "zip"]);
        assert_eq!(std::fs::read_to_string(&log2).unwrap().lines().count(), 1);

        // 4. Updating php1 and bumping mtime invalidates old (path, mtime) key and reloads
        #[cfg(windows)]
        std::fs::write(
            &php1,
            format!(
                "@echo off\r\necho hit>>\"{}\"\r\necho [PHP Modules]\r\necho curl\r\necho mbstring\r\necho opcache\r\n",
                log1.display()
            ),
        )
        .unwrap();
        #[cfg(not(windows))]
        std::fs::write(
            &php1,
            format!("#!/bin/sh\necho hit >> '{}'\necho '[PHP Modules]'\necho curl\necho mbstring\necho opcache\n", log1.display()),
        ).unwrap();
        let bumped = std::time::SystemTime::now() + std::time::Duration::from_secs(10);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&php1)
            .unwrap()
            .set_modified(bumped)
            .unwrap();

        let exts1_new = load_php_installed_extensions(&state, &php1).await;
        assert_eq!(exts1_new, vec!["curl", "mbstring", "opcache"]);
        assert_eq!(std::fs::read_to_string(&log1).unwrap().lines().count(), 2);

        // 5. Out-of-band php.ini mtime change misses cache and reloads
        let ini1 = tmp.join("php.ini");
        std::fs::write(&ini1, "extension=curl\n").unwrap();
        let exts_with_ini = load_php_installed_extensions(&state, &php1).await;
        assert_eq!(exts_with_ini, vec!["curl", "mbstring", "opcache"]);
        assert_eq!(std::fs::read_to_string(&log1).unwrap().lines().count(), 3);

        let ini_bumped = std::time::SystemTime::now() + std::time::Duration::from_secs(20);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&ini1)
            .unwrap()
            .set_modified(ini_bumped)
            .unwrap();
        let exts_after_ini_edit = load_php_installed_extensions(&state, &php1).await;
        assert_eq!(exts_after_ini_edit, vec!["curl", "mbstring", "opcache"]);
        assert_eq!(std::fs::read_to_string(&log1).unwrap().lines().count(), 4);

        // 6. invalidate_php_ext_cache bumps generation and clears entries
        let gen_before = state
            .php_ext_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .generation;
        state.invalidate_php_ext_cache();
        let cache = state
            .php_ext_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        assert!(cache.entries.is_empty());
        assert_eq!(cache.generation, gen_before.wrapping_add(1));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn test_local_favicon_disk_lookup() {
        let tmp = std::env::temp_dir().join(format!(
            "dockpanel_t4_local_fav_{}",
            uuid::Uuid::new_v4()
        ));
        let doc_root = tmp.join("site").join("public");
        let base_root = tmp.join("site");
        std::fs::create_dir_all(&doc_root).unwrap();

        // 1. favicon.ico fallback
        let ico_bytes = b"\x00\x00\x01\x00FAVICON_ICO".to_vec();
        std::fs::write(doc_root.join("favicon.ico"), &ico_bytes).unwrap();
        let (found1, _) = lookup_local_site_thumbnail_on_disk(&doc_root, &base_root);
        assert_eq!(found1, Some((ico_bytes.clone(), "image/x-icon")));

        // 2. favicon.png takes precedence over favicon.ico
        let png_bytes = b"\x89PNG\r\n\x1a\nFAVICON_PNG".to_vec();
        std::fs::write(doc_root.join("favicon.png"), &png_bytes).unwrap();
        let (found2, _) = lookup_local_site_thumbnail_on_disk(&doc_root, &base_root);
        assert_eq!(found2, Some((png_bytes.clone(), "image/png")));

        // 3. apple-touch-icon.png takes highest precedence among standard icons
        let apple_bytes = b"\x89PNG\r\n\x1a\nAPPLE_TOUCH".to_vec();
        std::fs::write(doc_root.join("apple-touch-icon.png"), &apple_bytes).unwrap();
        let (found3, _) = lookup_local_site_thumbnail_on_disk(&doc_root, &base_root);
        assert_eq!(found3, Some((apple_bytes.clone(), "image/png")));

        // 4. Static index.html icon + <title> extraction when no root icon files exist
        std::fs::remove_file(doc_root.join("apple-touch-icon.png")).unwrap();
        std::fs::remove_file(doc_root.join("favicon.png")).unwrap();
        std::fs::remove_file(doc_root.join("favicon.ico")).unwrap();
        std::fs::create_dir_all(doc_root.join("assets")).unwrap();
        let webp_bytes = b"RIFF0000WEBP_ICON".to_vec();
        std::fs::write(doc_root.join("assets").join("logo.webp"), &webp_bytes).unwrap();
        std::fs::write(
            doc_root.join("index.html"),
            r#"<html><head><title>Disk Static Site</title><link rel="icon" href="/assets/logo.webp"></head></html>"#,
        )
        .unwrap();
        let (found4, title4) = lookup_local_site_thumbnail_on_disk(&doc_root, &base_root);
        assert_eq!(title4.as_deref(), Some("Disk Static Site"));
        assert_eq!(found4, Some((webp_bytes, "image/webp")));

        // 5. Rejects path traversal in index.html icon href
        std::fs::write(tmp.join("secret.png"), b"\x89PNG_SECRET").unwrap();
        std::fs::write(
            doc_root.join("index.html"),
            r#"<html><head><title>Safe</title><link rel="icon" href="../../secret.png"></head></html>"#,
        )
        .unwrap();
        let (found5, title5) = lookup_local_site_thumbnail_on_disk(&doc_root, &base_root);
        assert_eq!(title5.as_deref(), Some("Safe"));
        assert_eq!(found5, None);

        // 6. Thumbnail endpoint serves local favicon from disk WITHOUT waking sleeping PHP worker
        let state = Arc::new(AppState::new_with_dirs(tmp.join("cfg"), tmp.join("sites")));
        let site = state
            .create_site_with_options("favdisk.test", Some("php"), None, None, None, None)
            .expect("create site");
        std::fs::write(state.site_dir(&site).join("favicon.png"), &png_bytes).unwrap();
        assert!(!state.is_site_worker_running("favdisk.test"));

        let router = build_api_router(state.clone());
        let resp = router
            .oneshot(
                Request::builder()
                    .uri("/sites/thumbnail?domain=favdisk.test")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok()),
            Some("image/png")
        );
        assert_eq!(
            to_bytes(resp.into_body(), usize::MAX).await.unwrap().as_ref(),
            png_bytes.as_slice()
        );
        assert!(!state.is_site_worker_running("favdisk.test"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn test_health_summary_sleeping_standby_and_cache() {
        let tmp = std::env::temp_dir().join(format!(
            "dockpanel_t4_health_sleep_{}",
            uuid::Uuid::new_v4()
        ));
        let state = Arc::new(AppState::new_with_dirs(tmp.join("cfg"), tmp.join("sites")));
        let _ = state.update_settings(std::collections::HashMap::from([(
            "site_startup_mode".to_string(),
            "on_demand".to_string(),
        )]));
        let site = state
            .create_site_with_options("sleeping.test", Some("php"), None, None, None, None)
            .expect("create site");
        assert!(state.is_on_demand_mode());
        assert!(!state.is_site_worker_running("sleeping.test"));

        let router = build_api_router(state.clone());

        // 1. Sleeping on-demand PHP site reports "sleeping" (healthy standby) without waking worker
        let r1 = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/sites/{}/health-summary", site.id))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::OK);
        let h1: serde_json::Value =
            serde_json::from_slice(&to_bytes(r1.into_body(), usize::MAX).await.unwrap()).unwrap();
        assert_eq!(h1["uptime"]["status"], "sleeping");
        assert!(h1["uptime"]["response_time_ms"].is_null());
        assert!(!state.is_site_worker_running("sleeping.test"));
        let reach_chk = h1["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "reachability")
            .unwrap();
        assert_eq!(reach_chk["passed"], true);
        assert_eq!(reach_chk["points"], 35);

        // 2. Cached hit (20s TTL) returns same "sleeping" status even if site status mutates directly without invalidation
        {
            let mut data = state.data.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(s) = data.sites.iter_mut().find(|s| s.id == site.id) {
                s.status = "stopped".to_string();
            }
        }
        let r2 = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/sites/{}/health-summary", site.id))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let h2: serde_json::Value =
            serde_json::from_slice(&to_bytes(r2.into_body(), usize::MAX).await.unwrap()).unwrap();
        assert_eq!(h2["uptime"]["status"], "sleeping");

        // 3. ?refresh=1 bypasses 20s cache
        let r3 = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/sites/{}/health-summary?refresh=1", site.id))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let h3: serde_json::Value =
            serde_json::from_slice(&to_bytes(r3.into_body(), usize::MAX).await.unwrap()).unwrap();
        assert_eq!(h3["uptime"]["status"], "stopped");

        // 4. Setting backup schedule invalidates health_summary cache
        let _ = state.update_site_status(&site.id, "active");
        let r4 = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/sites/{}/health-summary", site.id))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let h4: serde_json::Value =
            serde_json::from_slice(&to_bytes(r4.into_body(), usize::MAX).await.unwrap()).unwrap();
        assert_eq!(h4["uptime"]["status"], "sleeping");

        // 5. Active proxy site without worker_ports in on_demand mode is NOT treated as sleeping standby
        // Point active_port at an unused ephemeral port so an unrelated service on port 80
        // cannot answer the reachability probe on the test host.
        let closed_listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
        let closed_port = closed_listener.local_addr().unwrap().port();
        drop(closed_listener);
        state.set_router_port(closed_port);

        let proxy_site = state
            .create_site_with_options("proxy.test", Some("proxy"), None, None, None, Some(3999))
            .expect("create proxy site");
        let r5 = router
            .oneshot(
                Request::builder()
                    .uri(format!("/sites/{}/health-summary", proxy_site.id))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let h5: serde_json::Value =
            serde_json::from_slice(&to_bytes(r5.into_body(), usize::MAX).await.unwrap()).unwrap();
        assert_ne!(h5["uptime"]["status"], "sleeping");
        let proxy_reach = h5["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "reachability")
            .unwrap();
        assert_eq!(proxy_reach["passed"], false);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}

#[cfg(test)]
mod task8_rename_tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use tower::ServiceExt;

    struct TempCleanup(PathBuf);
    impl Drop for TempCleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    async fn test_rename_preflight_blocks_alias_collision_and_foreign_dir() {
        let tmp = std::env::temp_dir().join(format!(
            "dockpanel_t8_preflight_{}",
            uuid::Uuid::new_v4()
        ));
        let _cleanup = TempCleanup(tmp.clone());
        let sites_dir = tmp.join("sites");
        let state = Arc::new(AppState::new_with_dirs(tmp.join("cfg"), sites_dir.clone()));

        let site_a = state
            .create_site_with_options("alpha.test", Some("static"), None, None, None, None)
            .unwrap();
        let site_b = state
            .create_site_with_options("beta.test", Some("static"), None, None, None, None)
            .unwrap();
        state.add_site_alias(&site_a.id, "alias-on-a.test").unwrap();
        state.add_site_alias(&site_b.id, "alias-on-b.test").unwrap();

        let router = build_api_router(state.clone());

        let post_preflight = |router: axum::Router, site_id: &str, body: serde_json::Value| {
            let uri = format!("/sites/{}/domain/preflight", site_id);
            async move {
                let res = router
                    .oneshot(
                        Request::builder()
                            .method("POST")
                            .uri(uri)
                            .header("content-type", "application/json")
                            .body(Body::from(body.to_string()))
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert_eq!(res.status(), StatusCode::OK);
                let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
                serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()
            }
        };

        // 1. Collision with another site's primary domain
        let r_dom = post_preflight(
            router.clone(),
            &site_b.id,
            serde_json::json!({ "new_domain": "alpha.test" }),
        )
        .await;
        assert_eq!(r_dom["valid"], false);
        assert!(r_dom["blockers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b.as_str().unwrap_or("").contains("already used")));

        // 2. Collision with another site's alias
        let r_alias = post_preflight(
            router.clone(),
            &site_b.id,
            serde_json::json!({ "new_domain": "alias-on-a.test" }),
        )
        .await;
        assert_eq!(r_alias["valid"], false);
        assert!(r_alias["blockers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b.as_str().unwrap_or("").contains("alias")));

        // 3. No-op same domain
        let r_same = post_preflight(
            router.clone(),
            &site_b.id,
            serde_json::json!({ "new_domain": "BETA.TEST" }),
        )
        .await;
        assert_eq!(r_same["valid"], false);

        // 4. Invalid domain
        let r_bad = post_preflight(
            router.clone(),
            &site_b.id,
            serde_json::json!({ "new_domain": "bad domain!" }),
        )
        .await;
        assert_eq!(r_bad["valid"], false);

        // 5. Own alias is allowed with a removal warning
        let r_own_alias = post_preflight(
            router.clone(),
            &site_b.id,
            serde_json::json!({ "new_domain": "alias-on-b.test" }),
        )
        .await;
        assert_eq!(r_own_alias["valid"], true);
        assert!(r_own_alias["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap_or("").contains("alias")));

        // 6. Foreign directory on disk blocks when move_directory is true/default, allowed if move_directory=false
        let foreign_dir = sites_dir.join("foreign.test");
        std::fs::create_dir_all(&foreign_dir).unwrap();
        std::fs::write(foreign_dir.join("index.html"), "foreign").unwrap();

        let r_foreign = post_preflight(
            router.clone(),
            &site_b.id,
            serde_json::json!({ "new_domain": "foreign.test" }),
        )
        .await;
        assert_eq!(r_foreign["valid"], false);
        assert!(r_foreign["blockers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b.as_str().unwrap_or("").contains("already exists on disk")));

        let r_keep_dir = post_preflight(
            router,
            &site_b.id,
            serde_json::json!({ "new_domain": "foreign.test", "move_directory": false }),
        )
        .await;
        assert_eq!(r_keep_dir["valid"], true);
    }

    #[tokio::test]
    async fn test_rename_preflight_detects_custom_document_root() {
        let tmp = std::env::temp_dir().join(format!(
            "dockpanel_t8_custom_root_{}",
            uuid::Uuid::new_v4()
        ));
        let _cleanup = TempCleanup(tmp.clone());
        let sites_dir = tmp.join("sites");
        let custom_dir = tmp.join("external_projects").join("client-portal");
        std::fs::create_dir_all(&custom_dir).unwrap();
        std::fs::write(custom_dir.join(".env"), "APP_URL=http://client.test\n").unwrap();
        std::fs::write(
            custom_dir.join("wp-config.php"),
            "<?php\ndefine('MULTISITE', true);\ndefine('DOMAIN_CURRENT_SITE', 'client.test');\n",
        )
        .unwrap();
        let _ = crate::xdebug::write_vscode_launch_config(&custom_dir, "client.test", 9003).unwrap();

        let state = Arc::new(AppState::new_with_dirs(tmp.join("cfg"), sites_dir.clone()));
        let site = state
            .create_site_with_options(
                "client.test",
                Some("php"),
                Some("8.3"),
                Some(custom_dir.to_string_lossy().as_ref()),
                None,
                None,
            )
            .unwrap();

        let router = build_api_router(state.clone());
        let res = router
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/sites/{}/domain/preflight", site.id))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({ "new_domain": "client-v2.test" }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();

        assert_eq!(body["valid"], true);
        assert_eq!(body["is_custom_root"], true);
        assert_eq!(body["default_move_directory"], false);
        assert_eq!(body["wordpress_detected"], true);
        assert_eq!(body["is_multisite"], true);
        assert_eq!(body["env_file_detected"], true);
        assert_eq!(body["impacts"]["has_vscode_launch"], true);
        let warnings: Vec<&str> = body["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(warnings.iter().any(|w| w.contains("Custom document root")));
        assert!(warnings.iter().any(|w| w.contains("Multisite")));

        // Protected sites_dir directly as document_root must be blocked
        let bad_site = state
            .create_site_with_options(
                "badroot.test",
                Some("static"),
                None,
                Some(sites_dir.to_string_lossy().as_ref()),
                None,
                None,
            )
            .unwrap();
        let blocked = state
            .preflight_rename_site_domain(
                &bad_site.id,
                state::RenamePreflightRequest {
                    new_domain: "goodroot.test".to_string(),
                    move_directory: None,
                },
            )
            .unwrap();
        assert!(!blocked.valid);
        assert!(blocked
            .blockers
            .iter()
            .any(|b| b.contains("protected or root directory")));
    }

    #[tokio::test]
    async fn test_rename_safe_moves_security_logs_backups_env_and_prunes_maps() {
        let tmp = std::env::temp_dir().join(format!(
            "dockpanel_t8_safe_move_{}",
            uuid::Uuid::new_v4()
        ));
        let _cleanup = TempCleanup(tmp.clone());
        let cfg_dir = tmp.join("cfg");
        let sites_dir = tmp.join("sites");
        let state = Arc::new(AppState::new_with_dirs(cfg_dir.clone(), sites_dir.clone()));

        let site = state
            .create_site_with_options("old-site.test", Some("static"), None, None, None, None)
            .unwrap();
        assert!(state.update_site_status(&site.id, "stopped"));
        state.add_site_alias(&site.id, "new-site.test").unwrap();

        let old_dir = state.site_dir(&site);
        let new_dir = sites_dir.join("new-site.test");
        std::fs::write(old_dir.join("index.html"), "<h1>old-site</h1>").unwrap();
        std::fs::write(
            old_dir.join(".env"),
            "APP_NAME=Test\nAPP_URL=https://old-site.test:8443/app\napp.baseURL = 'http://old-site.test'\n",
        )
        .unwrap();
        std::fs::write(
            old_dir.join("wp-config.php"),
            "<?php\ndefine('WP_HOME', 'https://old-site.test:8443');\ndefine('WP_SITEURL', 'https://old-site.test:8443');\ndefine('DOMAIN_CURRENT_SITE', 'old-site.test');\n",
        )
        .unwrap();
        let _ = crate::xdebug::write_vscode_launch_config(&old_dir, "old-site.test", 9003).unwrap();

        // Password protection (plus warm cache)
        state
            .set_site_pass_protect("old-site.test", true, Some("admin"), Some("s3cr3t!"))
            .unwrap();
        assert!(state.get_site_pass_protect("old-site.test").is_some());

        // Site logs (access, rotated error log, process log) + unrelated prefix site log
        let logs_dir = crate::logging::logs_dir(&cfg_dir);
        std::fs::create_dir_all(&logs_dir).unwrap();
        std::fs::write(logs_dir.join("old-site.test.access.log"), "GET /\n").unwrap();
        std::fs::write(logs_dir.join("old-site.test.php_errors.log.1"), "warn\n").unwrap();
        std::fs::write(logs_dir.join("old-site.test.proc-q1.log"), "worker\n").unwrap();
        std::fs::write(logs_dir.join("old-site.test.extra.access.log"), "other\n").unwrap();

        // Thumbnails
        let thumb_dir = crate::cleanup::thumbnails_cache_dir(&cfg_dir);
        std::fs::create_dir_all(&thumb_dir).unwrap();
        std::fs::write(thumb_dir.join("old-site.test.bin"), b"PNGDATA").unwrap();
        std::fs::write(thumb_dir.join("old-site.test.ct"), b"image/png").unwrap();

        // Local backups + sidecar with site_id
        let old_bdir = crate::backups::site_backups_dir_for(&sites_dir, "old-site.test");
        std::fs::create_dir_all(&old_bdir).unwrap();
        let old_zip = old_bdir.join("old-site.test-20261217-100000.zip");
        let old_meta = old_bdir.join("old-site.test-20261217-100000.zip.meta.json");
        std::fs::write(&old_zip, b"PKZIPDATA").unwrap();
        std::fs::write(
            &old_meta,
            r#"{"site_id":"old-site.test","databases_included":1,"databases_expected":1}"#,
        )
        .unwrap();

        // MailCatcher message tagged for old-site.test
        let raw_mail = b"From: app@example.com\r\nTo: dev@localhost\r\nSubject: Hello\r\nX-DockPanel-Site: old-site.test\r\n\r\nHi\r\n";
        state
            .mail_catcher
            .insert_raw_email("app@example.com", &["dev@localhost".to_string()], raw_mail, &[]);
        assert_eq!(state.mail_catcher.count_for_site_domain("old-site.test"), 1);

        // Warm runtime maps
        state.record_site_traffic("old-site.test", "/", 200, 512, "127.0.0.1");
        state.touch_site_activity("old-site.test");
        let _ = state.domain_wake_lock("old-site.test");
        let wp_snap = crate::wordpress::WpSiteSnapshot {
            plugins: vec![],
            themes: vec![],
            features_status: serde_json::json!({}),
            db_info: serde_json::json!({}),
        };
        state.insert_cached_wp_snapshot("old-site.test", wp_snap.clone());
        state.insert_cached_wp_snapshot(&site.id, wp_snap);
        let (hs_gen, _) = state.get_cached_health_summary_or_gen(&site.id);
        state.insert_cached_health_summary(&site.id, hs_gen, serde_json::json!({ "ok": true }));
        let metrics_gen_before = state
            .metrics_overview_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .generation;

        // Verify concurrent rename lock returns 409 Conflict
        let router = build_api_router(state.clone());
        {
            let _held = state.try_acquire_rename_lock(&site.id).unwrap();
            let conflict_res = router
                .clone()
                .oneshot(
                    Request::builder()
                        .method("PUT")
                        .uri(format!("/sites/{}/domain", site.id))
                        .header("content-type", "application/json")
                        .body(Body::from(
                            serde_json::json!({ "new_domain": "new-site.test" }).to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(conflict_res.status(), StatusCode::CONFLICT);
        }

        // Perform full safe rename
        let res = router
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri(format!("/sites/{}/domain", site.id))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "new_domain": "new-site.test",
                            "create_backup": false,
                            "move_directory": true,
                            "rewrite_urls": true,
                            "regenerate_ssl": false
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["domain"], "new-site.test");
        assert!(body["steps"].as_array().is_some_and(|a| !a.is_empty()));
        assert_eq!(body["is_wordpress"], true);

        // Directory & aliases
        assert!(!old_dir.exists());
        assert!(new_dir.join("index.html").is_file());
        let updated_site = state.get_site(&site.id).unwrap();
        assert_eq!(updated_site.domain, "new-site.test");
        assert!(!updated_site.aliases.iter().any(|a| a == "new-site.test"));

        // Security moved & cache refreshed
        assert!(!cfg_dir.join("site_security").join("old-site.test.json").exists());
        assert!(cfg_dir.join("site_security").join("new-site.test.json").is_file());
        assert!(state.get_site_pass_protect("new-site.test").is_some());
        assert!(!state
            .site_security_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key("old-site.test"));

        // Logs moved (without touching old-site.test.extra.access.log)
        assert!(!logs_dir.join("old-site.test.access.log").exists());
        assert!(logs_dir.join("new-site.test.access.log").is_file());
        assert!(logs_dir.join("new-site.test.php_errors.log.1").is_file());
        assert!(logs_dir.join("new-site.test.proc-q1.log").is_file());
        assert!(logs_dir.join("old-site.test.extra.access.log").is_file());

        // Thumbnails moved
        assert!(!thumb_dir.join("old-site.test.bin").exists());
        assert!(thumb_dir.join("new-site.test.bin").is_file());
        assert!(thumb_dir.join("new-site.test.ct").is_file());

        // Backups moved, re-prefixed, and sidecar site_id updated
        assert!(!old_bdir.exists());
        let new_bdir = crate::backups::site_backups_dir_for(&sites_dir, "new-site.test");
        let new_zip = new_bdir.join("new-site.test-20261217-100000.zip");
        let new_meta = new_bdir.join("new-site.test-20261217-100000.zip.meta.json");
        assert!(new_zip.is_file());
        assert!(new_meta.is_file());
        let meta_json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&new_meta).unwrap()).unwrap();
        assert_eq!(meta_json["site_id"], "new-site.test");

        // .env, wp-config.php, .vscode/launch.json rewritten
        let env_txt = std::fs::read_to_string(new_dir.join(".env")).unwrap();
        assert!(env_txt.contains("APP_URL=https://new-site.test:8443/app"));
        assert!(env_txt.contains("app.baseURL = 'http://new-site.test'"));

        let wp_txt = std::fs::read_to_string(new_dir.join("wp-config.php")).unwrap();
        assert!(wp_txt.contains("https://new-site.test:8443"));
        assert!(wp_txt.contains("'new-site.test'"));

        let launch_txt =
            std::fs::read_to_string(new_dir.join(".vscode").join("launch.json")).unwrap();
        assert!(launch_txt.contains("DockPanel - new-site.test"));
        assert!(!launch_txt.contains("DockPanel - old-site.test"));
        let parsed_launch: serde_json::Value = serde_json::from_str(&launch_txt).unwrap();
        let mappings = parsed_launch["configurations"][0]["pathMappings"]
            .as_object()
            .unwrap();
        assert!(mappings.contains_key(&new_dir.to_string_lossy().to_string()));

        // MailCatcher updated
        assert_eq!(state.mail_catcher.count_for_site_domain("old-site.test"), 0);
        assert_eq!(state.mail_catcher.count_for_site_domain("new-site.test"), 1);

        // Runtime maps & caches pruned
        assert!(!state
            .site_stats
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key("old-site.test"));
        assert!(!state
            .site_last_activity
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key("old-site.test"));
        assert!(!state
            .wake_locks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key("old-site.test"));
        assert!(state.get_cached_wp_snapshot("old-site.test").is_none());
        assert!(state.get_cached_wp_snapshot(&site.id).is_none());
        assert!(state.get_cached_health_summary_or_gen(&site.id).1.is_none());
        assert!(
            state
                .metrics_overview_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .generation
                > metrics_gen_before
        );
    }

    #[tokio::test]
    async fn test_rename_safe_rolls_back_on_error() {
        let tmp = std::env::temp_dir().join(format!(
            "dockpanel_t8_rollback_{}",
            uuid::Uuid::new_v4()
        ));
        let _cleanup = TempCleanup(tmp.clone());
        let cfg_dir = tmp.join("cfg");
        let sites_dir = tmp.join("sites");
        let state = Arc::new(AppState::new_with_dirs(cfg_dir.clone(), sites_dir.clone()));

        let site = state
            .create_site_with_options("rb-old.test", Some("static"), None, None, None, None)
            .unwrap();
        assert!(state.update_site_status(&site.id, "stopped"));
        let old_dir = state.site_dir(&site);
        let new_dir = sites_dir.join("rb-new.test");

        let orig_env = "APP_URL=http://rb-old.test:8080\n";
        let orig_wp = "<?php\ndefine('WP_HOME', 'http://rb-old.test');\ndefine('DOMAIN_CURRENT_SITE', 'rb-old.test');\n";
        std::fs::write(old_dir.join("index.html"), "keep me").unwrap();
        std::fs::write(old_dir.join(".env"), orig_env).unwrap();
        std::fs::write(old_dir.join("wp-config.php"), orig_wp).unwrap();
        let launch_path =
            crate::xdebug::write_vscode_launch_config(&old_dir, "rb-old.test", 9003).unwrap();
        let orig_launch = std::fs::read(&launch_path).unwrap();

        state
            .set_site_pass_protect("rb-old.test", true, Some("admin"), Some("pass1234"))
            .unwrap();
        let logs_dir = crate::logging::logs_dir(&cfg_dir);
        std::fs::create_dir_all(&logs_dir).unwrap();
        std::fs::write(logs_dir.join("rb-old.test.access.log"), "orig log\n").unwrap();

        let old_bdir = crate::backups::site_backups_dir_for(&sites_dir, "rb-old.test");
        std::fs::create_dir_all(&old_bdir).unwrap();
        let old_zip = old_bdir.join("rb-old.test-20261217-010000.zip");
        let old_meta = old_bdir.join("rb-old.test-20261217-010000.zip.meta.json");
        std::fs::write(&old_zip, b"PKBACKUP").unwrap();
        let orig_meta = br#"{"site_id":"rb-old.test","databases_included":0,"databases_expected":0}"#;
        std::fs::write(&old_meta, orig_meta).unwrap();

        let raw_mail = b"From: app@example.com\r\nTo: dev@localhost\r\nSubject: RB\r\nX-DockPanel-Site: rb-old.test\r\n\r\nBody\r\n";
        state
            .mail_catcher
            .insert_raw_email("app@example.com", &["dev@localhost".to_string()], raw_mail, &[]);

        // Force failure at commit (Step 9) AFTER directory, security, logs, backups, .env,
        // wp-config.php, launch.json, and mail_inbox have all been mutated.
        let sites_json_path = cfg_dir.join("sites.json");
        let _ = std::fs::remove_file(&sites_json_path);
        std::fs::create_dir_all(&sites_json_path).unwrap();

        let router = build_api_router(state.clone());
        let res = router
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri(format!("/sites/{}/domain", site.id))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "new_domain": "rb-new.test",
                            "create_backup": false,
                            "move_directory": true,
                            "rewrite_urls": true,
                            "regenerate_ssl": false
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["rolled_back"], true);
        assert!(body["rollback_errors"].as_array().unwrap().is_empty());

        // Everything restored to original state
        assert!(old_dir.is_dir());
        assert!(!new_dir.exists());
        assert_eq!(std::fs::read_to_string(old_dir.join(".env")).unwrap(), orig_env);
        assert_eq!(
            std::fs::read_to_string(old_dir.join("wp-config.php")).unwrap(),
            orig_wp
        );
        assert_eq!(std::fs::read(&launch_path).unwrap(), orig_launch);
        assert!(cfg_dir.join("site_security").join("rb-old.test.json").is_file());
        assert!(!cfg_dir.join("site_security").join("rb-new.test.json").exists());
        assert!(logs_dir.join("rb-old.test.access.log").is_file());
        assert!(!logs_dir.join("rb-new.test.access.log").exists());
        assert!(old_zip.is_file());
        assert_eq!(std::fs::read(&old_meta).unwrap(), orig_meta);
        assert!(!crate::backups::site_backups_dir_for(&sites_dir, "rb-new.test").exists());
        assert_eq!(state.mail_catcher.count_for_site_domain("rb-old.test"), 1);
        assert_eq!(state.mail_catcher.count_for_site_domain("rb-new.test"), 0);

        let restored_site = state.get_site(&site.id).unwrap();
        assert_eq!(restored_site.domain, "rb-old.test");
        assert_eq!(
            restored_site.document_root,
            old_dir.to_string_lossy().to_string()
        );
        assert!(state
            .rename_locks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty());
    }
}


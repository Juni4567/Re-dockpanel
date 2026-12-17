use axum::{
    extract::{Path, Query},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};

use crate::routes::{is_valid_domain, AppState};
use crate::services::wordpress;

#[derive(serde::Deserialize)]
pub struct InstallRequest {
    #[serde(default)]
    pub url: String,
    #[serde(alias = "site_title")]
    pub title: String,
    pub admin_user: String,
    #[serde(alias = "admin_password")]
    pub admin_pass: String,
    pub admin_email: String,
    #[serde(default)]
    pub db_name: String,
    #[serde(default)]
    pub db_user: String,
    #[serde(default)]
    pub db_pass: String,
    #[serde(default = "default_db_host")]
    pub db_host: String,
}

fn default_db_host() -> String {
    "localhost".to_string()
}

#[derive(serde::Deserialize)]
pub struct NameRequest {
    name: String,
    #[serde(default)]
    version: Option<String>,
}

#[derive(serde::Deserialize)]
pub struct ChangeDbPasswordRequest {
    new_password: String,
    #[serde(default)]
    db_user: Option<String>,
}

#[derive(serde::Deserialize)]
pub struct SsoLoginRequest {
    #[serde(default)]
    ssl_enabled: bool,
}

#[derive(serde::Deserialize)]
pub struct DebugLogQuery {
    lines: Option<usize>,
}

#[derive(serde::Deserialize)]
pub struct AutoUpdateRequest {
    #[serde(default)]
    core: Option<String>,
    #[serde(default)]
    plugins: Option<bool>,
    #[serde(default)]
    themes: Option<bool>,
    #[serde(default)]
    enabled: Option<bool>,
}

#[derive(serde::Deserialize)]
pub struct CliRequest {
    command: String,
}

#[derive(serde::Deserialize)]
pub struct ToggleFeatureRequest {
    feature: String,
    enabled: bool,
    #[serde(default)]
    params: Option<serde_json::Value>,
}

#[derive(serde::Deserialize)]
pub struct MaintenanceRequest {
    enabled: bool,
}

#[derive(serde::Deserialize)]
pub struct SetupRequest {
    #[serde(default)]
    admin_user: String,
    #[serde(default)]
    admin_email: String,
    #[serde(default, alias = "admin_password")]
    admin_pass: Option<String>,
    #[serde(default, alias = "title")]
    site_title: Option<String>,
}

#[derive(serde::Deserialize)]
pub struct CopyDataRequest {
    dst_domain: String,
    #[serde(default)]
    copy_files: bool,
    #[serde(default)]
    copy_db: bool,
}

fn validate_domain(domain: &str) -> Result<(), (StatusCode, Json<serde_json::Value>)> {
    if !is_valid_domain(domain) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": "Invalid domain"})),
        ));
    }
    Ok(())
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/wordpress/{domain}/detect", get(detect))
        .route("/wordpress/{domain}/info", get(info))
        .route("/wordpress/{domain}/plugins", get(plugins))
        .route("/wordpress/{domain}/themes", get(themes))
        .route("/wordpress/{domain}/install", post(install))
        .route("/wordpress/{domain}/promote-https", post(promote_https))
        .route(
            "/wordpress/{domain}/update/{target}",
            post(update),
        )
        .route(
            "/wordpress/{domain}/plugin/{action}",
            post(plugin_action),
        )
        .route(
            "/wordpress/{domain}/theme/{action}",
            post(theme_action),
        )
        .route(
            "/wordpress/{domain}/auto-update",
            get(get_auto_update).post(set_auto_update),
        )
        .route("/wordpress/{domain}/vuln-scan", post(vuln_scan))
        .route("/wordpress/{domain}/security-check", get(security_check))
        .route("/wordpress/{domain}/harden", post(harden))
        .route("/wordpress/{domain}/update-with-rollback", post(update_with_rollback))
        .route("/wordpress/{domain}/clear-cache", post(clear_cache))
        .route("/wordpress/{domain}/optimize-db", post(optimize_db))
        .route("/wordpress/{domain}/search-replace", post(search_replace_route))
        .route("/wordpress/{domain}/reset-admin-password", post(reset_admin_password))
        .route("/wordpress/{domain}/db-info", get(db_info_route))
        .route("/wordpress/{domain}/cli", post(run_cli_route))
        .route("/wordpress/{domain}/features-status", get(features_status_route))
        .route("/wordpress/{domain}/toggle-feature", post(toggle_feature_route))
        .route("/wordpress/{domain}/maintenance", post(maintenance_route))
        .route("/wordpress/{domain}/setup", post(setup_route))
        .route("/wordpress/{domain}/integrity", get(integrity_route).post(integrity_route))
        .route("/wordpress/{domain}/copy-data", post(copy_data_route))
        .route("/wordpress/{domain}/mitigate-vulns", post(mitigate_vulns_route))
        .route("/wordpress/{domain}/reinstall-core", post(reinstall_core_route))
        .route("/wordpress/{domain}/change-db-password", post(change_db_password_route))
        .route("/wordpress/{domain}/sso-login", post(sso_login_route))
        .route(
            "/wordpress/{domain}/debug-log",
            get(debug_log_route).delete(clear_debug_log_route),
        )
}

async fn db_info_route(
    Path(domain): Path<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    if !wordpress::detect(&domain) {
        return Ok(Json(serde_json::json!({ "installed": false })));
    }
    wordpress::db_info(&domain).await.map(Json).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": e})),
        )
    })
}

async fn detect(
    Path(domain): Path<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    Ok(Json(serde_json::json!({
        "detected": wordpress::detect(&domain),
    })))
}

async fn info(
    Path(domain): Path<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    if !wordpress::detect(&domain) {
        return Ok(Json(serde_json::json!({ "installed": false })));
    }
    wordpress::info(&domain).await.map(Json).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": e})),
        )
    })
}

async fn plugins(
    Path(domain): Path<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    wordpress::plugins(&domain).await.map(Json).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": e})),
        )
    })
}

async fn themes(
    Path(domain): Path<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    wordpress::themes(&domain).await.map(Json).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": e})),
        )
    })
}

/// POST /wordpress/{domain}/promote-https — move `siteurl`/`home` to HTTPS.
///
/// `enable_ssl_for_site` already does this for every site that exists when its
/// certificate arrives. This covers the other order: a certificate that lands
/// while WordPress is still being installed has nothing to promote yet, so the
/// panel calls back here once the install finishes.
///
/// The target URL is derived from the path domain, never accepted from the
/// caller — a settable `siteurl` is a site-takeover primitive, since WordPress
/// loads its own scripts from it.
async fn promote_https(
    Path(domain): Path<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    let outcome = wordpress::promote_site_url_to_https(&domain).await;
    if let Some(err) = outcome.failure() {
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": err })),
        ));
    }
    Ok(Json(serde_json::json!({ "canonical_url": outcome })))
}

async fn install(
    Path(domain): Path<String>,
    Json(body): Json<InstallRequest>,
) -> Result<(StatusCode, Json<serde_json::Value>), (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    let url = if body.url.is_empty() { format!("http://{domain}") } else { body.url };
    let db_name = if body.db_name.is_empty() { format!("{}_wp", domain.replace('.', "_").replace('-', "_")) } else { body.db_name };
    let db_user = if body.db_user.is_empty() { "root".to_string() } else { body.db_user };

    wordpress::install(
        &domain,
        &url,
        &body.title,
        &body.admin_user,
        &body.admin_pass,
        &body.admin_email,
        &db_name,
        &db_user,
        &body.db_pass,
        &body.db_host,
    )
    .await
    .map(|msg| {
        (
            StatusCode::CREATED,
            Json(serde_json::json!({ "ok": true, "message": msg })),
        )
    })
    .map_err(|e| {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(serde_json::json!({"error": e})),
        )
    })
}

async fn update(
    Path((domain, target)): Path<(String, String)>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    if target == "all" {
        let mut parts = Vec::new();
        let mut updated = 0u64;
        if let Ok(m) = wordpress::update_core(&domain).await {
            updated += 1;
            parts.push(format!("Core: {}", m.trim()));
        }
        if let Ok(m) = wordpress::update_all_plugins(&domain).await {
            updated += 1;
            parts.push(format!("Plugins: {}", m.trim()));
        }
        if let Ok(m) = wordpress::update_all_themes(&domain).await {
            updated += 1;
            parts.push(format!("Themes: {}", m.trim()));
        }
        if updated == 0 {
            return Err((
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(serde_json::json!({"error": "Failed to update WordPress core, plugins, and themes"})),
            ));
        }
        return Ok(Json(serde_json::json!({
            "ok": true,
            "updated": updated,
            "message": parts.join("; "),
        })));
    }
    let result = match target.as_str() {
        "core" => wordpress::update_core(&domain).await,
        "plugins" => wordpress::update_all_plugins(&domain).await,
        "themes" => wordpress::update_all_themes(&domain).await,
        _ => Err("Invalid target. Use: core, plugins, themes, all".into()),
    };
    result
        .map(|msg| Json(serde_json::json!({ "ok": true, "updated": 1, "message": msg })))
        .map_err(|e| {
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(serde_json::json!({"error": e})),
            )
        })
}

async fn plugin_action(
    Path((domain, action)): Path<(String, String)>,
    Json(body): Json<NameRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    wordpress::plugin_action(&domain, &body.name, &action, body.version.as_deref())
        .await
        .map(|msg| Json(serde_json::json!({ "ok": true, "message": msg })))
        .map_err(|e| {
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(serde_json::json!({"error": e})),
            )
        })
}

async fn theme_action(
    Path((domain, action)): Path<(String, String)>,
    Json(body): Json<NameRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    wordpress::theme_action(&domain, &body.name, &action, body.version.as_deref())
        .await
        .map(|msg| Json(serde_json::json!({ "ok": true, "message": msg })))
        .map_err(|e| {
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(serde_json::json!({"error": e})),
            )
        })
}

async fn get_auto_update(
    Path(domain): Path<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    let policy = wordpress::get_auto_update_policy(&domain);
    Ok(Json(serde_json::json!({
        "core": policy.core,
        "plugins": policy.plugins,
        "themes": policy.themes,
        "enabled": policy.is_enabled(),
    })))
}

async fn set_auto_update(
    Path(domain): Path<String>,
    Json(body): Json<AutoUpdateRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    let policy = if body.core.is_none() && body.plugins.is_none() && body.themes.is_none() {
        match body.enabled {
            Some(true) => wordpress::AutoUpdatePolicy {
                core: "minor".to_string(),
                plugins: true,
                themes: true,
            },
            Some(false) => wordpress::AutoUpdatePolicy::disabled(),
            None => {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({"error": "Missing auto-update settings"})),
                ));
            }
        }
    } else {
        let core = match body.core.as_deref() {
            None => "disabled".to_string(),
            Some(c @ ("disabled" | "minor" | "all")) => c.to_string(),
            Some(_) => {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({"error": "core must be 'disabled', 'minor', or 'all'"})),
                ));
            }
        };
        wordpress::AutoUpdatePolicy {
            core,
            plugins: body.plugins.unwrap_or(false),
            themes: body.themes.unwrap_or(false),
        }
    };

    let saved = wordpress::set_auto_update_policy(&domain, &policy)
        .await
        .map_err(|e| {
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(serde_json::json!({"error": e})),
            )
        })?;
    Ok(Json(serde_json::json!({
        "core": saved.core,
        "plugins": saved.plugins,
        "themes": saved.themes,
        "enabled": saved.is_enabled(),
    })))
}

/// POST /wordpress/{domain}/vuln-scan — Scan for plugin vulnerabilities
async fn vuln_scan(
    Path(domain): Path<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    crate::services::wp_vulnerability::scan_site(&domain)
        .await
        .map(|result| Json(serde_json::to_value(result).unwrap_or_default()))
        .map_err(|e| {
            // 422, like every other route in this file, and for the reason the
            // panel enforces: `error.rs` passes an agent's sentence through on a
            // 4xx and replaces anything else with "Operation failed. Reference:
            // <uuid>". This arm was unreachable until `scan_site` learned to
            // fail instead of reporting zero vulnerabilities, so the collapse it
            // would have caused had never been observed.
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(serde_json::json!({"error": e})),
            )
        })
}

/// GET /wordpress/{domain}/security-check — Check security hardening status
async fn security_check(
    Path(domain): Path<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    crate::services::wp_vulnerability::check_security(&domain)
        .await
        .map(|checks| Json(serde_json::to_value(checks).unwrap_or_default()))
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({"error": e})),
            )
        })
}

/// POST /wordpress/{domain}/harden — Apply security hardening fixes
async fn harden(
    Path(domain): Path<String>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    let fixes: Vec<String> = body["fixes"]
        .as_array()
        .map(|arr| arr.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect())
        .unwrap_or_default();
    if fixes.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": "No fixes specified"})),
        ));
    }
    crate::services::wp_vulnerability::apply_hardening(&domain, &fixes)
        .await
        .map(|results| Json(serde_json::to_value(results).unwrap_or_default()))
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({"error": e})),
            )
        })
}

/// POST /wordpress/{domain}/update-with-rollback — Update WP with snapshot + auto-rollback.
async fn update_with_rollback(
    Path(domain): Path<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    wordpress::update_with_rollback(&domain)
        .await
        .map(Json)
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({"error": e})),
            )
        })
}

/// POST /wordpress/{domain}/clear-cache — Clear WP object cache and transients.
async fn clear_cache(
    Path(domain): Path<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    let path = wordpress::site_path(&domain).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": e})),
        )
    })?;
    let cache_result = crate::safe_cmd::safe_command("wp")
        .args([
            "cache", "flush",
            &format!("--path={path}"),
            "--allow-root",
        ])
        .output()
        .await;

    let transient_result = crate::safe_cmd::safe_command("wp")
        .args([
            "transient", "delete", "--expired",
            &format!("--path={path}"),
            "--allow-root",
        ])
        .output()
        .await;

    let cache_ok = cache_result.map(|o| o.status.success()).unwrap_or(false);
    let transient_ok = transient_result.map(|o| o.status.success()).unwrap_or(false);
    let cache_dir = std::path::Path::new(&path).join("wp-content").join("cache");
    if cache_dir.is_dir() {
        let _ = std::fs::remove_dir_all(&cache_dir);
    }

    Ok(Json(serde_json::json!({
        "ok": true,
        "cache_flushed": cache_ok,
        "transients_cleared": transient_ok,
        "message": "Cache cleared successfully",
    })))
}

/// POST /wordpress/{domain}/optimize-db — Optimize WP database tables.
async fn optimize_db(
    Path(domain): Path<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    let path = wordpress::site_path(&domain).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": e})),
        )
    })?;
    let output = crate::safe_cmd::safe_command("wp")
        .args([
            "db", "optimize",
            &format!("--path={path}"),
            "--allow-root",
        ])
        .output()
        .await;

    match output {
        Ok(o) => {
            let stdout = String::from_utf8_lossy(&o.stdout).to_string();
            Ok(Json(serde_json::json!({
                "ok": o.status.success(),
                "message": if o.status.success() { "Database optimized successfully" } else { "Optimization completed with warnings" },
                "details": stdout,
            })))
        }
        Err(e) => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": format!("Failed to run db optimize: {e}")})),
        )),
    }
}

#[derive(serde::Deserialize)]
struct SearchReplaceBody {
    search: String,
    replace: String,
    #[serde(default)]
    dry_run: bool,
}

/// POST /wordpress/{domain}/search-replace — WP database search & replace.
async fn search_replace_route(
    Path(domain): Path<String>,
    Json(body): Json<SearchReplaceBody>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    if body.search.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": "Search string cannot be empty"})),
        ));
    }
    if body.search.starts_with('-') || body.replace.starts_with('-') {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": "Search and replace values cannot start with '-'"})),
        ));
    }
    let path = wordpress::site_path(&domain).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": e})),
        )
    })?;
    wordpress::ensure_cli().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": e})),
        )
    })?;

    let mut cmd = crate::safe_cmd::safe_command("/usr/local/bin/wp");
    let dropped = wordpress::apply_tenant_drop(&mut cmd, &path).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": e})),
        )
    })?;

    let mut args = vec![
        "search-replace".to_string(),
        format!("--path={path}"),
        "--skip-plugins".to_string(),
        "--skip-themes".to_string(),
        "--report-changed-only".to_string(),
    ];
    if !dropped {
        args.push("--allow-root".to_string());
    }
    if body.dry_run {
        args.push("--dry-run".to_string());
    }
    args.push("--".to_string());
    args.push(body.search.clone());
    args.push(body.replace.clone());

    let output = tokio::time::timeout(
        std::time::Duration::from_secs(120),
        cmd.args(&args).kill_on_drop(true).output(),
    )
    .await
    .map_err(|_| {
        (
            StatusCode::GATEWAY_TIMEOUT,
            Json(serde_json::json!({"error": "Search & replace timed out"})),
        )
    })?;

    match output {
        Ok(o) => {
            let stdout = String::from_utf8_lossy(&o.stdout).to_string();
            let stderr = String::from_utf8_lossy(&o.stderr).to_string();
            Ok(Json(serde_json::json!({
                "ok": o.status.success(),
                "dry_run": body.dry_run,
                "output": stdout,
                "stderr": if stderr.is_empty() { serde_json::Value::Null } else { serde_json::Value::String(stderr) },
                "message": if body.dry_run { "Dry run complete — no changes made" } else { "Search & replace completed" },
            })))
        }
        Err(e) => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": format!("Failed to run search-replace: {e}")})),
        )),
    }
}

#[derive(serde::Deserialize)]
struct ResetPasswordBody {
    new_password: String,
}

/// POST /wordpress/{domain}/reset-admin-password — Reset the WP admin user password.
async fn reset_admin_password(
    Path(domain): Path<String>,
    Json(body): Json<ResetPasswordBody>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    if body.new_password.len() < 8 {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": "Password must be at least 8 characters"})),
        ));
    }
    let path = wordpress::site_path(&domain).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": e})),
        )
    })?;

    // Get the first admin user login
    let get_admin = crate::safe_cmd::safe_command("wp")
        .args([
            "user", "list",
            "--role=administrator",
            "--fields=user_login",
            "--format=csv",
            "--limit=1",
            &format!("--path={path}"),
            "--allow-root",
        ])
        .output()
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({"error": format!("Could not list users: {e}")}))))?;

    let output_str = String::from_utf8_lossy(&get_admin.stdout);
    let admin_login = output_str
        .lines()
        .nth(1)
        .unwrap_or("")
        .trim()
        .to_string();

    if admin_login.is_empty() {
        return Err((
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({"error": "No administrator user found on this WordPress site"})),
        ));
    }

    let result = crate::safe_cmd::safe_command("wp")
        .args([
            "user", "update", &admin_login,
            &format!("--user_pass={}", body.new_password),
            &format!("--path={path}"),
            "--allow-root",
        ])
        .output()
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({"error": format!("Failed to reset password: {e}")}))))?;

    if result.status.success() {
        Ok(Json(serde_json::json!({
            "ok": true,
            "admin_login": admin_login,
            "message": format!("Password reset successfully for user '{admin_login}'"),
        })))
    } else {
        let stderr = String::from_utf8_lossy(&result.stderr).to_string();
        Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": format!("Failed to reset password: {stderr}")})),
        ))
    }
}

async fn run_cli_route(
    Path(domain): Path<String>,
    Json(body): Json<CliRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    match wordpress::run_cli(&domain, &body.command).await {
        Ok((success, output)) => Ok(Json(serde_json::json!({ "ok": success, "output": output }))),
        Err(e) => Ok(Json(serde_json::json!({ "ok": false, "output": e }))),
    }
}

async fn features_status_route(
    Path(domain): Path<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    wordpress::get_features_status(&domain)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "error": e }))))
}

async fn toggle_feature_route(
    Path(domain): Path<String>,
    Json(body): Json<ToggleFeatureRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    wordpress::toggle_feature(&domain, &body.feature, body.enabled, body.params)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "error": e }))))
}

async fn maintenance_route(
    Path(domain): Path<String>,
    Json(body): Json<MaintenanceRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    wordpress::maintenance(&domain, body.enabled)
        .await
        .map(|_| Json(serde_json::json!({ "ok": true, "enabled": body.enabled })))
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "error": e }))))
}

async fn setup_route(
    Path(domain): Path<String>,
    Json(body): Json<SetupRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    wordpress::setup_admin(
        &domain,
        &body.admin_user,
        &body.admin_email,
        body.admin_pass.as_deref(),
        body.site_title.as_deref(),
    )
    .await
    .map(|msg| Json(serde_json::json!({ "ok": true, "message": msg })))
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "error": e }))))
}

async fn integrity_route(
    Path(domain): Path<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    wordpress::verify_integrity(&domain)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "error": e }))))
}

async fn copy_data_route(
    Path(domain): Path<String>,
    Json(body): Json<CopyDataRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    validate_domain(&body.dst_domain)?;
    wordpress::copy_data(&domain, &body.dst_domain, body.copy_files, body.copy_db)
        .await
        .map(|msg| Json(serde_json::json!({ "ok": true, "message": msg })))
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "error": e }))))
}

async fn mitigate_vulns_route(
    Path(domain): Path<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    wordpress::mitigate_vulns(&domain)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "error": e }))))
}

async fn reinstall_core_route(
    Path(domain): Path<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    wordpress::reinstall_core(&domain)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "error": e }))))
}

async fn change_db_password_route(
    Path(domain): Path<String>,
    Json(body): Json<ChangeDbPasswordRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    wordpress::change_db_password(&domain, &body.new_password, body.db_user.as_deref())
        .await
        .map(|()| Json(serde_json::json!({ "ok": true, "message": "wp-config.php DB_PASSWORD updated" })))
        .map_err(|e| (StatusCode::UNPROCESSABLE_ENTITY, Json(serde_json::json!({ "error": e }))))
}

async fn sso_login_route(
    Path(domain): Path<String>,
    Json(body): Json<SsoLoginRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    wordpress::create_sso_login(&domain, body.ssl_enabled)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::UNPROCESSABLE_ENTITY, Json(serde_json::json!({ "error": e }))))
}

async fn debug_log_route(
    Path(domain): Path<String>,
    Query(q): Query<DebugLogQuery>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    wordpress::read_debug_log(&domain, q.lines.unwrap_or(200))
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "error": e }))))
}

async fn clear_debug_log_route(
    Path(domain): Path<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    validate_domain(&domain)?;
    wordpress::clear_debug_log(&domain)
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "error": e }))))
}

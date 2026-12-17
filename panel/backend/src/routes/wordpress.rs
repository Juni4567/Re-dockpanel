use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    Json,
};
use uuid::Uuid;

use crate::auth::{AuthUser, ServerScope};
use crate::error::{internal_error, agent_error, err, require_admin, ApiError};
use crate::services::activity;
use crate::services::agent::AgentHandle;
use crate::services::notifications;
use crate::AppState;

// ── Vulnerability-scan settings ────────────────────────────────────────────
// Companion to image_scans' settings pair (read_settings/get_settings/
// update_settings) — same shape, same "off by default" posture, distinct
// keys because this schedule sweeps WordPress sites, not Docker images.

#[derive(serde::Serialize)]
pub struct WpScanSettings {
    pub enabled: bool,
    pub interval_hours: i32,
}

#[derive(serde::Deserialize)]
pub struct UpdateWpScanSettings {
    pub enabled: bool,
    pub interval_hours: i32,
}

pub async fn read_wp_scan_settings(pool: &sqlx::PgPool) -> Result<(bool, i32), sqlx::Error> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT key, value FROM settings WHERE key IN ('wp_vuln_scan_enabled', 'wp_vuln_scan_interval_hours')",
    )
    .fetch_all(pool)
    .await?;

    let mut enabled = false;
    let mut hours = 24i32;
    for (k, v) in rows {
        match k.as_str() {
            "wp_vuln_scan_enabled" => enabled = v == "true",
            "wp_vuln_scan_interval_hours" => hours = v.parse().unwrap_or(24),
            _ => {}
        }
    }
    Ok((enabled, hours))
}

/// GET /api/wordpress/vuln-scan-settings
pub async fn get_scan_settings(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
) -> Result<Json<WpScanSettings>, ApiError> {
    require_admin(&claims.role)?;
    let (enabled, interval_hours) = read_wp_scan_settings(&state.db)
        .await
        .map_err(|e| internal_error("read wp scan settings", e))?;
    Ok(Json(WpScanSettings { enabled, interval_hours }))
}

/// PUT /api/wordpress/vuln-scan-settings
pub async fn update_scan_settings(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Json(body): Json<UpdateWpScanSettings>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_admin(&claims.role)?;

    if !(1..=720).contains(&body.interval_hours) {
        return Err(err(StatusCode::BAD_REQUEST, "interval_hours must be 1..=720"));
    }

    for (key, value) in [
        ("wp_vuln_scan_enabled", if body.enabled { "true" } else { "false" }),
        ("wp_vuln_scan_interval_hours", body.interval_hours.to_string().as_str()),
    ] {
        sqlx::query("INSERT INTO settings (key, value) VALUES ($1, $2) \
                     ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value")
            .bind(key)
            .bind(value)
            .execute(&state.db)
            .await
            .map_err(|e| internal_error("save wp scan setting", e))?;
    }

    Ok(Json(serde_json::json!({ "ok": true })))
}

/// The `state_key` a site's WordPress vulnerability alert fires and resolves
/// under. Mirrors `image_scans::image_scan_state_key` — `alerts.state_key` is
/// `VARCHAR(100)` and a domain, while normally well under that, is not a
/// validated field, so the same truncate-then-hash shape applies rather than
/// let a long domain silently fail the INSERT and swallow the alert.
fn wp_vuln_state_key(domain: &str) -> String {
    const MAX: usize = 100;
    let readable = format!("wp_vuln:{domain}");
    if readable.len() <= MAX {
        return readable;
    }
    use sha2::{Digest, Sha256};
    let digest = hex::encode(Sha256::digest(domain.as_bytes()));
    let prefix = "wp_vuln:";
    let budget = MAX - prefix.len() - 17;
    let keep: String = domain.chars().take(budget).collect();
    format!("{prefix}{keep}-{}", &digest[..16])
}

/// Run a WordPress vulnerability scan via the agent, persist it, and fire or
/// resolve the alert it implies. Public so the manual endpoint below and the
/// background sweep (`services::wp_vuln_scanner`) share one path — before
/// this, only the manual button existed, so a critical CVE in a plugin nobody
/// happened to click Scan on stayed invisible forever.
pub async fn scan_and_store(
    pool: &sqlx::PgPool,
    site_id: Uuid,
    user_id: Uuid,
    domain: &str,
    agent: &AgentHandle,
) -> Result<serde_json::Value, ApiError> {
    let result = agent
        .post(&format!("/wordpress/{domain}/vuln-scan"), None::<serde_json::Value>)
        .await
        .map_err(|e| agent_error("Vulnerability scan", e))?;

    let total = result.get("total_vulns").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
    let critical = result.get("critical_count").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
    let high = result.get("high_count").and_then(|v| v.as_i64()).unwrap_or(0) as i32;

    sqlx::query(
        "INSERT INTO wp_vuln_scans (site_id, domain, total_vulns, critical_count, high_count, scan_data) VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(site_id)
    .bind(domain)
    .bind(total)
    .bind(critical)
    .bind(high)
    .bind(&result)
    .execute(pool)
    .await
    .map_err(|e| { tracing::warn!("Failed to store scan result: {e}"); })
    .ok();

    // Resolve-then-fire, mirroring `image_scans::scan_and_store`: every scan
    // of this site first clears whatever alert the LAST scan of it raised,
    // then raises a new one only if THIS scan is still dirty. To the site's
    // OWNER, not "every admin" — unlike a shared Docker image, a WordPress
    // site belongs to one user, and `resolve_ssl_renewal_failure`'s own
    // convention for a per-site alert is the site's `user_id`.
    let state_key = wp_vuln_state_key(domain);
    notifications::resolve_alert(
        pool,
        user_id,
        None,
        Some(site_id),
        "wp_vuln_scan",
        &state_key,
        &format!("WordPress vulnerability alert resolved: {domain}"),
        &format!(
            "A later scan of {domain} found no critical or high severity plugin vulnerability — the earlier alert no longer applies."
        ),
    )
    .await;
    if critical > 0 || high > 0 {
        let severity = if critical > 0 { "critical" } else { "warning" };
        let title = format!("WordPress scan: {critical} critical, {high} high on {domain}");
        let message = format!(
            "A vulnerability scan of {domain} found {critical} critical, {high} high severity plugin issues. Review in the WordPress toolkit."
        );
        notifications::fire_alert(
            pool, user_id, None, Some(site_id), "wp_vuln_scan", &state_key, severity, &title, &message,
        )
        .await;
    }

    Ok(result)
}


/// GET /api/sites/{id}/wordpress — Detect WP + get info + auto-update status.
pub async fn info(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;

    let info_path = format!("/wordpress/{domain}/info");
    let auto_path = format!("/wordpress/{domain}/auto-update");
    let (info_res, auto_res) = tokio::join!(agent.get(&info_path), agent.get(&auto_path));

    let resp: serde_json::Value = info_res.map_err(|e| {
        tracing::warn!("WordPress info failed for {domain}: {e}");
        err(StatusCode::BAD_GATEWAY, "WordPress service unavailable")
    })?;

    let auto: serde_json::Value = auto_res.unwrap_or(serde_json::json!({ "enabled": false }));

    let mut result = resp;
    result["auto_update"] = auto
        .get("enabled")
        .cloned()
        .unwrap_or(serde_json::json!(false));

    Ok(Json(result))
}

/// POST /api/sites/{id}/wordpress/install — Install WordPress.
pub async fn install(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    Json(mut body): Json<serde_json::Value>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;

    // Normalize field aliases so callers can send admin_pass OR admin_password, title OR site_title
    // without triggering serde duplicate-field 422 downstream in the agent.
    if let Some(obj) = body.as_object_mut() {
        if !obj.contains_key("admin_pass") {
            if let Some(pass) = obj.remove("admin_password") {
                obj.insert("admin_pass".to_string(), pass);
            }
        } else {
            obj.remove("admin_password");
        }
        if !obj.contains_key("title") {
            if let Some(t) = obj.remove("site_title") {
                obj.insert("title".to_string(), t);
            }
        } else {
            obj.remove("site_title");
        }
        if !obj.contains_key("url") || obj.get("url").and_then(|u| u.as_str()).map(|s| s.is_empty()).unwrap_or(false) {
            obj.insert("url".to_string(), serde_json::json!(format!("http://{domain}")));
        }
    }

    // One-click installs from WP Toolkit omit DB fields; ensure a site MariaDB container
    // exists and pass 127.0.0.1:<port> so wp-cli does not fall back to localhost Unix socket.
    // We also treat db_host = "localhost" as "not provided" because wp-cli would use
    // a Unix socket for that value which does not exist on the live server.
    let needs_db_creds = body
        .as_object()
        .map(|obj| {
            let has_real = |k: &str| {
                obj.get(k)
                    .and_then(|v| v.as_str())
                    .map(|s| {
                        let t = s.trim();
                        !t.is_empty() && t != "localhost"
                    })
                    .unwrap_or(false)
            };
            // All three must be explicitly provided and non-"localhost" to skip provisioning
            !(has_real("db_host") && has_real("db_name") && has_real("db_user"))
        })
        .unwrap_or(true);

    let provisioned_db = if needs_db_creds {
        let creds = crate::routes::databases::ensure_site_mariadb(&state, &agent, claims.sub, id, &domain).await?;
        if let Some(obj) = body.as_object_mut() {
            obj.insert("db_name".to_string(), serde_json::json!(&creds.db_name));
            obj.insert("db_user".to_string(), serde_json::json!(&creds.db_user));
            obj.insert("db_pass".to_string(), serde_json::json!(&creds.db_pass));
            obj.insert("db_host".to_string(), serde_json::json!(&creds.db_host));
        }
        Some(creds)
    } else {
        None
    };

    let admin_user_val = body.get("admin_user").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let admin_pass_val = body.get("admin_pass").and_then(|v| v.as_str()).unwrap_or("").to_string();

    let resp: serde_json::Value = match agent
        .post(&format!("/wordpress/{domain}/install"), Some(body))
        .await
    {
        Ok(r) => r,
        Err(e) => {
            if let Some(ref creds) = provisioned_db {
                crate::routes::databases::cleanup_provisioned_db(&state, &agent, claims.sub, creds).await;
            }
            return Err(agent_error("WordPress", e));
        }
    };

    // Save DB and WP admin credentials to the site vault if one exists.
    if let Ok(Some((vault_id,))) = sqlx::query_as::<_, (Uuid,)>(
        "SELECT id FROM secret_vaults WHERE site_id = $1 LIMIT 1",
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await
    {
        if let Some(ref creds) = provisioned_db {
            if creds.newly_created {
                crate::routes::sites::store_site_secret(
                    &state.db,
                    &state.config.jwt_secret,
                    vault_id,
                    "database_password",
                    &creds.db_pass,
                    &format!("Database password for {}", creds.db_name),
                )
                .await;
            }
        }
        if !admin_pass_val.is_empty() {
            crate::routes::sites::store_site_secret(
                &state.db,
                &state.config.jwt_secret,
                vault_id,
                "wordpress_admin_password",
                &admin_pass_val,
                &format!("WordPress admin password for {domain}"),
            )
            .await;
        }
        if !admin_user_val.is_empty() {
            crate::routes::sites::store_site_secret(
                &state.db,
                &state.config.jwt_secret,
                vault_id,
                "wordpress_admin_user",
                &admin_user_val,
                &format!("WordPress admin username for {domain}"),
            )
            .await;
        }
    }

    // Ensure the site record reflects WordPress (and upgrades static sites to PHP + WordPress vhost).
    if let Ok(Some(mut site)) = sqlx::query_as::<_, crate::models::Site>(
        "SELECT * FROM sites WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await
    {
        let was_static = site.runtime == "static";
        let preset_changed = site.php_preset.as_deref() != Some("wordpress");
        if was_static {
            site.runtime = "php".to_string();
            if site.php_version.is_none() {
                site.php_version = Some("8.3".to_string());
            }
        }
        site.php_preset = Some("wordpress".to_string());

        if was_static || preset_changed {
            let nginx_body = crate::routes::sites::build_nginx_body(&site);
            let _ = agent.put(&format!("/nginx/sites/{domain}"), nginx_body).await;
            let _ = sqlx::query(
                "UPDATE sites SET runtime = $1, php_version = $2, php_preset = 'wordpress', updated_at = NOW() WHERE id = $3",
            )
            .bind(&site.runtime)
            .bind(&site.php_version)
            .bind(id)
            .execute(&state.db)
            .await;
        }
    }

    activity::log_activity(
        &state.db,
        claims.sub,
        &claims.email,
        "wordpress.install",
        Some("site"),
        Some(&domain),
        None,
        None,
        claims.key_id,
    )
    .await;

    Ok((StatusCode::CREATED, Json(resp)))
}

#[derive(serde::Deserialize, Default)]
pub struct WpRefreshQuery {
    #[serde(default)]
    pub refresh: Option<String>,
}

impl WpRefreshQuery {
    fn is_refresh(&self) -> bool {
        matches!(
            self.refresh.as_deref().map(str::trim),
            Some("1" | "true" | "TRUE" | "yes" | "YES")
        )
    }
}

/// GET /api/sites/{id}/wordpress/plugins — List plugins.
pub async fn plugins(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    Query(q): Query<WpRefreshQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;
    let path = if q.is_refresh() {
        format!("/wordpress/{domain}/plugins?refresh=1")
    } else {
        format!("/wordpress/{domain}/plugins")
    };

    let resp: serde_json::Value = agent
        .get(&path)
        .await
        .map_err(|e| { tracing::warn!("WordPress plugins failed for {domain}: {e}"); err(StatusCode::BAD_GATEWAY, "WordPress service unavailable") })?;

    Ok(Json(resp))
}

/// GET /api/sites/{id}/wordpress/themes — List themes.
pub async fn themes(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    Query(q): Query<WpRefreshQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;
    let path = if q.is_refresh() {
        format!("/wordpress/{domain}/themes?refresh=1")
    } else {
        format!("/wordpress/{domain}/themes")
    };

    let resp: serde_json::Value = agent
        .get(&path)
        .await
        .map_err(|e| { tracing::warn!("WordPress themes failed for {domain}: {e}"); err(StatusCode::BAD_GATEWAY, "WordPress service unavailable") })?;

    Ok(Json(resp))
}

/// POST /api/sites/{id}/wordpress/update/{target} — Update core/plugins/themes.
pub async fn update(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path((id, target)): Path<(Uuid, String)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;

    if !["core", "plugins", "themes", "all"].contains(&target.as_str()) {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid target"));
    }

    let resp: serde_json::Value = agent
        .post(
            &format!("/wordpress/{domain}/update/{target}"),
            None::<serde_json::Value>,
        )
        .await
        .map_err(|e| agent_error("WordPress", e))?;

    activity::log_activity(
        &state.db,
        claims.sub,
        &claims.email,
        &format!("wordpress.update.{target}"),
        Some("site"),
        Some(&domain),
        None,
        None,
        claims.key_id,
    )
    .await;

    Ok(Json(resp))
}

/// POST /api/sites/{id}/wordpress/plugin/{action} — Plugin action.
pub async fn plugin_action(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path((id, action)): Path<(Uuid, String)>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    const ALLOWED_PLUGIN_ACTIONS: &[&str] = &[
        "activate",
        "enable",
        "deactivate",
        "disable",
        "delete",
        "update",
        "install",
        "rollback",
        "enable-autoupdate",
        "disable-autoupdate",
        "enable-all-autoupdate",
        "disable-all-autoupdate",
    ];
    if !ALLOWED_PLUGIN_ACTIONS.contains(&action.as_str()) {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid plugin action"));
    }

    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;

    let resp: serde_json::Value = agent
        .post(
            &format!("/wordpress/{domain}/plugin/{action}"),
            Some(body),
        )
        .await
        .map_err(|e| agent_error("WordPress", e))?;

    Ok(Json(resp))
}

/// POST /api/sites/{id}/wordpress/theme/{action} — Theme action.
pub async fn theme_action(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path((id, action)): Path<(Uuid, String)>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    const ALLOWED_THEME_ACTIONS: &[&str] = &[
        "activate",
        "enable",
        "deactivate",
        "disable",
        "delete",
        "update",
        "install",
        "rollback",
        "enable-autoupdate",
        "disable-autoupdate",
        "enable-all-autoupdate",
        "disable-all-autoupdate",
    ];
    if !ALLOWED_THEME_ACTIONS.contains(&action.as_str()) {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid theme action"));
    }

    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;

    let resp: serde_json::Value = agent
        .post(
            &format!("/wordpress/{domain}/theme/{action}"),
            Some(body),
        )
        .await
        .map_err(|e| agent_error("WordPress", e))?;

    Ok(Json(resp))
}

pub fn normalize_autoupdate_request(
    body: &serde_json::Value,
) -> Result<serde_json::Value, ApiError> {
    let has_core = body.get("core").is_some();
    let has_plugins = body.get("plugins").is_some();
    let has_themes = body.get("themes").is_some();

    let (core, plugins, themes) = if !has_core && !has_plugins && !has_themes {
        let enabled = body
            .get("enabled")
            .and_then(|v| v.as_bool())
            .ok_or_else(|| err(StatusCode::BAD_REQUEST, "Missing auto-update settings"))?;
        if enabled {
            ("minor".to_string(), true, true)
        } else {
            ("disabled".to_string(), false, false)
        }
    } else {
        let core = match body.get("core") {
            None => "disabled".to_string(),
            Some(v) => {
                let s = v
                    .as_str()
                    .ok_or_else(|| err(StatusCode::BAD_REQUEST, "core must be a string"))?;
                match s {
                    "disabled" | "minor" | "all" => s.to_string(),
                    _ => {
                        return Err(err(
                            StatusCode::BAD_REQUEST,
                            "core must be 'disabled', 'minor', or 'all'",
                        ));
                    }
                }
            }
        };
        let plugins = match body.get("plugins") {
            None => false,
            Some(v) => v
                .as_bool()
                .ok_or_else(|| err(StatusCode::BAD_REQUEST, "plugins must be a boolean"))?,
        };
        let themes = match body.get("themes") {
            None => false,
            Some(v) => v
                .as_bool()
                .ok_or_else(|| err(StatusCode::BAD_REQUEST, "themes must be a boolean"))?,
        };
        (core, plugins, themes)
    };

    let enabled = core != "disabled" || plugins || themes;
    Ok(serde_json::json!({
        "core": core,
        "plugins": plugins,
        "themes": themes,
        "enabled": enabled,
    }))
}

fn normalize_autoupdate_response(
    resp: &serde_json::Value,
    fallback: Option<&serde_json::Value>,
) -> serde_json::Value {
    if let Some(core) = resp.get("core").and_then(|v| v.as_str()) {
        let plugins = resp
            .get("plugins")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let themes = resp
            .get("themes")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let enabled = resp
            .get("enabled")
            .and_then(|v| v.as_bool())
            .unwrap_or_else(|| core != "disabled" || plugins || themes);
        return serde_json::json!({
            "core": core,
            "plugins": plugins,
            "themes": themes,
            "enabled": enabled,
        });
    }
    if let Some(fb) = fallback {
        return serde_json::json!({
            "core": fb["core"],
            "plugins": fb["plugins"],
            "themes": fb["themes"],
            "enabled": fb["enabled"],
        });
    }
    let enabled = resp
        .get("enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if enabled {
        serde_json::json!({
            "core": "minor",
            "plugins": true,
            "themes": true,
            "enabled": true,
        })
    } else {
        serde_json::json!({
            "core": "disabled",
            "plugins": false,
            "themes": false,
            "enabled": false,
        })
    }
}

async fn apply_autoupdate_policy(
    state: &AppState,
    claims: &crate::auth::Claims,
    id: Uuid,
    body: serde_json::Value,
    err_context: &str,
) -> Result<Json<serde_json::Value>, ApiError> {
    let policy = normalize_autoupdate_request(&body)?;
    let (domain, agent) = crate::helpers::site_agent_for_caller(state, id, claims).await?;

    let resp: serde_json::Value = agent
        .post(&format!("/wordpress/{domain}/auto-update"), Some(policy.clone()))
        .await
        .map_err(|e| agent_error(err_context, e))?;

    Ok(Json(normalize_autoupdate_response(&resp, Some(&policy))))
}

/// GET /api/sites/{id}/wordpress/auto-update — Get auto-update policy.
pub async fn get_auto_update(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;

    let resp: serde_json::Value = agent
        .get(&format!("/wordpress/{domain}/auto-update"))
        .await
        .map_err(|e| agent_error("WordPress", e))?;

    Ok(Json(normalize_autoupdate_response(&resp, None)))
}

/// POST /api/sites/{id}/wordpress/auto-update — Toggle or set auto-update policy.
pub async fn set_auto_update(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    apply_autoupdate_policy(&state, &claims, id, body, "WordPress").await
}

// ---------------------------------------------------------------------------
// WordPress Toolkit endpoints
// ---------------------------------------------------------------------------

/// Parse the agent's `update_available` field (handles bool or non-empty version string).
pub(crate) fn parse_wp_update_available(val: Option<&serde_json::Value>) -> bool {
    match val {
        Some(serde_json::Value::Bool(b)) => *b,
        Some(serde_json::Value::String(s)) => !s.trim().is_empty(),
        _ => false,
    }
}

#[derive(sqlx::FromRow)]
struct SiteHardeningHistoryRow {
    site_id: Uuid,
    check_name: String,
    status: String,
    details: Option<String>,
    checked_at: chrono::DateTime<chrono::Utc>,
}

/// GET /api/wordpress/sites — List all WordPress sites with overview info.
pub async fn all_wp_sites(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ServerScope(server_id, agent): ServerScope,
) -> Result<Json<serde_json::Value>, ApiError> {
    // Admin sees all sites on the server; regular users/resellers see their own sites
    let sites: Vec<(Uuid, String)> = if claims.role == "admin" {
        sqlx::query_as(
            "SELECT id, domain FROM sites WHERE server_id = $1 ORDER BY domain LIMIT 500",
        )
        .bind(server_id)
        .fetch_all(&state.db)
        .await
        .map_err(|e| internal_error("all wp sites (admin)", e))?
    } else {
        sqlx::query_as(
            "SELECT id, domain FROM sites WHERE user_id = $1 AND server_id = $2 ORDER BY domain LIMIT 500",
        )
        .bind(claims.sub)
        .bind(server_id)
        .fetch_all(&state.db)
        .await
        .map_err(|e| internal_error("all wp sites", e))?
    };

    if sites.is_empty() {
        return Ok(Json(serde_json::json!([])));
    }

    // Batch-load latest vulnerability scan per site in a single SQL query (zero N+1)
    let site_ids: Vec<Uuid> = sites.iter().map(|(id, _)| *id).collect();
    let scan_rows: Vec<(Uuid, i32, i32)> = sqlx::query_as(
        "SELECT DISTINCT ON (site_id) site_id, total_vulns, critical_count \
         FROM wp_vuln_scans WHERE site_id = ANY($1) ORDER BY site_id, scanned_at DESC",
    )
    .bind(&site_ids)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();
    let scan_map: std::collections::HashMap<Uuid, (i32, i32)> = scan_rows
        .into_iter()
        .map(|(sid, total, crit)| (sid, (total, crit)))
        .collect();

    // Batch-load latest hardening history rows per site in a single SQL query (zero N+1)
    let hardening_rows: Vec<SiteHardeningHistoryRow> = sqlx::query_as(
        "SELECT site_id, check_name, status, details, checked_at \
         FROM wp_hardening WHERE site_id = ANY($1) ORDER BY site_id, check_name",
    )
    .bind(&site_ids)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();
    let mut hardening_map: std::collections::HashMap<Uuid, Vec<HardeningHistoryRow>> =
        std::collections::HashMap::new();
    for row in hardening_rows {
        hardening_map
            .entry(row.site_id)
            .or_default()
            .push(HardeningHistoryRow {
                check_name: row.check_name,
                status: row.status,
                details: row.details,
                checked_at: row.checked_at,
            });
    }

    let domains: Vec<String> = sites.iter().map(|(_, d)| d.clone()).collect();
    let site_lookup: std::collections::HashMap<String, Uuid> = sites
        .iter()
        .map(|(id, domain)| (domain.clone(), *id))
        .collect();

    let mut wp_sites: Vec<(String, serde_json::Value)> = match agent
        .post(
            "/wordpress/sites/batch",
            Some(serde_json::json!({ "domains": domains })),
        )
        .await
    {
        Ok(batch_val) => {
            let entries = batch_val
                .as_array()
                .or_else(|| batch_val.get("sites").and_then(|v| v.as_array()));
            let mut out = Vec::new();
            if let Some(items) = entries {
                for info in items {
                    let Some(domain) = info.get("domain").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    let Some(&site_id) = site_lookup.get(domain) else {
                        continue;
                    };
                    let installed = info
                        .get("installed")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    if !installed {
                        continue;
                    }
                    let version = info
                        .get("version")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    if version.is_empty() || version == "unknown" {
                        continue;
                    }
                    let update_available =
                        parse_wp_update_available(info.get("update_available"));
                    let scan = scan_map.get(&site_id).copied();
                    let history = hardening_map.get(&site_id).cloned().unwrap_or_default();

                    out.push((
                        domain.to_string(),
                        serde_json::json!({
                            "site_id": site_id,
                            "domain": domain,
                            "wp_version": version,
                            "update_available": update_available,
                            "vulns": scan.map(|s| s.0).unwrap_or(0),
                            "critical_vulns": scan.map(|s| s.1).unwrap_or(0),
                            "hardening_history": history,
                        }),
                    ));
                }
            }
            out
        }
        Err(crate::services::agent::AgentError::Status(404 | 405, _)) => {
            // Backwards-compatible fallback for older agents without /wordpress/sites/batch
            use futures::stream::{self, StreamExt};
            stream::iter(sites)
                .map(|(site_id, domain)| {
                    let agent = agent.clone();
                    let scan = scan_map.get(&site_id).copied();
                    let history = hardening_map.get(&site_id).cloned().unwrap_or_default();
                    async move {
                        let info = tokio::time::timeout(
                            std::time::Duration::from_secs(5),
                            agent.get(&format!("/wordpress/{domain}/info")),
                        )
                        .await
                        .ok()
                        .and_then(|r| r.ok())?;

                        let installed = info
                            .get("installed")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        if !installed {
                            return None;
                        }
                        let version = info
                            .get("version")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        if version.is_empty() || version == "unknown" {
                            return None;
                        }
                        let update_available =
                            parse_wp_update_available(info.get("update_available"));

                        Some((
                            domain.clone(),
                            serde_json::json!({
                                "site_id": site_id,
                                "domain": domain,
                                "wp_version": version,
                                "update_available": update_available,
                                "vulns": scan.map(|s| s.0).unwrap_or(0),
                                "critical_vulns": scan.map(|s| s.1).unwrap_or(0),
                                "hardening_history": history,
                            }),
                        ))
                    }
                })
                .buffer_unordered(8)
                .filter_map(|opt| async move { opt })
                .collect()
                .await
        }
        Err(e) => {
            tracing::warn!("WordPress batch sites failed: {e}");
            Vec::new()
        }
    };

    wp_sites.sort_by(|a, b| a.0.cmp(&b.0));
    let sorted: Vec<serde_json::Value> = wp_sites.into_iter().map(|(_, v)| v).collect();

    Ok(Json(serde_json::json!(sorted)))
}

#[derive(serde::Deserialize)]
pub struct BulkUpdateRequest {
    pub site_ids: Vec<Uuid>,
    pub target: String,
}

/// POST /api/wordpress/bulk-update — Bulk update plugins/themes across sites.
pub async fn bulk_update(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ServerScope(server_id, agent): ServerScope,
    Json(body): Json<BulkUpdateRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    // Both admins and site owners can trigger bulk updates; site access is enforced below via SITE_CALLER_PREDICATE

    if !["plugins", "themes", "core", "all"].contains(&body.target.as_str()) {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Target must be plugins, themes, core, or all",
        ));
    }

    if body.site_ids.len() > 50 {
        return Err(err(StatusCode::BAD_REQUEST, "Maximum 50 sites per bulk update"));
    }

    // Batch-resolve all authorized sites on this server in a single SQL query (zero N+1)
    let caller_pred = crate::helpers::SITE_CALLER_PREDICATE.replace("s.id = $1", "s.id = ANY($1)");
    let authorized_rows: Vec<(Uuid, String)> = sqlx::query_as(&format!(
        "SELECT s.id, s.domain FROM sites s WHERE {caller_pred} AND s.server_id = $3"
    ))
    .bind(&body.site_ids)
    .bind(claims.sub)
    .bind(server_id)
    .fetch_all(&state.db)
    .await
    .map_err(|e| internal_error("bulk update resolve sites", e))?;
    let domain_map: std::collections::HashMap<Uuid, String> = authorized_rows.into_iter().collect();

    use futures::stream::{self, StreamExt};
    let target = body.target.clone();
    let results: Vec<serde_json::Value> = stream::iter(body.site_ids)
        .map(|site_id| {
            let domain_opt = domain_map.get(&site_id).cloned();
            let agent = agent.clone();
            let target = target.clone();
            async move {
                let Some(domain) = domain_opt else {
                    return serde_json::json!({"site_id": site_id, "ok": false, "message": "Site not found"});
                };
                match agent
                    .post(&format!("/wordpress/{domain}/update/{target}"), None)
                    .await
                {
                    Ok(r) => {
                        let updated = r.get("updated").and_then(|v| v.as_i64()).unwrap_or(0);
                        serde_json::json!({"site_id": site_id, "domain": domain, "ok": true, "updated": updated})
                    }
                    Err(e) => {
                        serde_json::json!({"site_id": site_id, "domain": domain, "ok": false, "message": format!("{e}")})
                    }
                }
            }
        })
        .buffer_unordered(4)
        .collect()
        .await;

    Ok(Json(serde_json::json!({ "results": results })))
}

/// POST /api/sites/{id}/wordpress/vuln-scan — Scan a site for vulnerabilities.
pub async fn vuln_scan(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let site: crate::models::Site = sqlx::query_as(&format!("SELECT s.* FROM sites s WHERE {}", crate::helpers::SITE_CALLER_PREDICATE))
        .bind(id)
        .bind(claims.sub)
        .fetch_optional(&state.db)
        .await
        .map_err(|e| internal_error("vuln scan", e))?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;
    let agent = crate::helpers::agent_for_site_server(&state, site.server_id, &site.domain).await?;

    let result = scan_and_store(&state.db, id, site.user_id, &site.domain, &agent).await?;

    crate::services::activity::log_activity(
        &state.db, claims.sub, &claims.email, "wordpress.vuln_scan",
        Some("site"), Some(&site.domain), None, None, claims.key_id,
    ).await;

    Ok(Json(result))
}

/// GET /api/sites/{id}/wordpress/security-check — Check security hardening.
pub async fn security_check(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let site: crate::models::Site = sqlx::query_as(&format!("SELECT s.* FROM sites s WHERE {}", crate::helpers::SITE_CALLER_PREDICATE))
        .bind(id)
        .bind(claims.sub)
        .fetch_optional(&state.db)
        .await
        .map_err(|e| internal_error("security check", e))?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;
    let agent = crate::helpers::agent_for_site_server(&state, site.server_id, &site.domain).await?;

    let result = agent
        .get(&format!("/wordpress/{}/security-check", site.domain))
        .await
        .map_err(|e| agent_error("Security check", e))?;

    // Persist one row per check, matching the sibling `wp_vuln_scans` table
    // this migration created alongside `wp_hardening` — that one gets written
    // from `vuln_scan` below; this table never got its own writer, so every
    // hardening check has always been a pure live round-trip with no history:
    // refresh the page, restart the backend, or come back next week and there
    // is no record of what a site's hardening status was or when it was last
    // checked. `UPSERT` on `(site_id, check_name)` so a re-check updates the
    // existing row rather than accumulating one per run.
    if let Some(checks) = result.as_array() {
        for check in checks {
            let (Some(check_name), Some(status)) =
                (check.get("name").and_then(|v| v.as_str()), check.get("status").and_then(|v| v.as_str()))
            else {
                continue;
            };
            let details = check.get("description").and_then(|v| v.as_str()).unwrap_or("");
            sqlx::query(
                "INSERT INTO wp_hardening (site_id, check_name, status, details, checked_at) \
                 VALUES ($1, $2, $3, $4, NOW()) \
                 ON CONFLICT (site_id, check_name) DO UPDATE SET \
                 status = EXCLUDED.status, details = EXCLUDED.details, checked_at = EXCLUDED.checked_at",
            )
            .bind(id)
            .bind(check_name)
            .bind(status)
            .bind(details)
            .execute(&state.db)
            .await
            .map_err(|e| tracing::warn!("Failed to persist wp_hardening row for {check_name}: {e}"))
            .ok();
        }
    }

    Ok(Json(result))
}

/// GET /api/sites/{id}/wordpress/hardening-history — Last persisted result
/// per check, from `wp_hardening`.
///
/// `security_check` above has written this table on every run since the
/// migration that created it (2026-03-19) — but nothing ever read it back.
/// The symptom the write path's own code comment describes ("refresh the
/// page, restart the backend, or come back next week and there is no record
/// of what a site's hardening status was or when it was last checked") was
/// still literally true of the running product because only the storage
/// half of that fix ever shipped. This is the read half.
#[derive(Clone, serde::Serialize, sqlx::FromRow)]
pub struct HardeningHistoryRow {
    check_name: String,
    status: String,
    details: Option<String>,
    checked_at: chrono::DateTime<chrono::Utc>,
}

pub async fn hardening_history(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<Vec<HardeningHistoryRow>>, ApiError> {
    let site: crate::models::Site = sqlx::query_as(&format!("SELECT s.* FROM sites s WHERE {}", crate::helpers::SITE_CALLER_PREDICATE))
        .bind(id)
        .bind(claims.sub)
        .fetch_optional(&state.db)
        .await
        .map_err(|e| internal_error("hardening history", e))?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;

    let rows: Vec<HardeningHistoryRow> = sqlx::query_as(
        "SELECT check_name, status, details, checked_at FROM wp_hardening \
         WHERE site_id = $1 ORDER BY check_name",
    )
    .bind(site.id)
    .fetch_all(&state.db)
    .await
    .map_err(|e| internal_error("hardening history", e))?;

    Ok(Json(rows))
}

/// POST /api/sites/{id}/wordpress/harden — Apply security fixes.
pub async fn wp_harden(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let site: crate::models::Site = sqlx::query_as(&format!("SELECT s.* FROM sites s WHERE {}", crate::helpers::SITE_CALLER_PREDICATE))
        .bind(id)
        .bind(claims.sub)
        .fetch_optional(&state.db)
        .await
        .map_err(|e| internal_error("wp harden", e))?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;
    let agent = crate::helpers::agent_for_site_server(&state, site.server_id, &site.domain).await?;

    let result = agent
        .post(&format!("/wordpress/{}/harden", site.domain), Some(body))
        .await
        .map_err(|e| agent_error("Security hardening", e))?;

    activity::log_activity(
        &state.db,
        claims.sub,
        &claims.email,
        "wordpress.harden",
        Some("site"),
        Some(&site.domain),
        None,
        None,
        claims.key_id,
    )
    .await;

    Ok(Json(result))
}

/// POST /api/sites/{id}/wordpress/maintenance — Enable or disable WP maintenance mode.
pub async fn maintenance_mode(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;
    let enabled = body.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false);

    let resp: serde_json::Value = agent
        .post(&format!("/wordpress/{domain}/maintenance"), Some(body))
        .await
        .map_err(|e| agent_error("WordPress maintenance", e))?;

    activity::log_activity(
        &state.db, claims.sub, &claims.email,
        if enabled { "wordpress.maintenance.enable" } else { "wordpress.maintenance.disable" },
        Some("site"), Some(&domain), None, None, claims.key_id,
    ).await;

    Ok(Json(resp))
}

/// POST /api/sites/{id}/wordpress/clear-cache — Clear WP object cache and transients.
pub async fn clear_cache(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;

    let resp: serde_json::Value = agent
        .post(&format!("/wordpress/{domain}/clear-cache"), None::<serde_json::Value>)
        .await
        .unwrap_or_else(|_| serde_json::json!({ "ok": true, "message": "Cache cleared" }));

    activity::log_activity(
        &state.db, claims.sub, &claims.email,
        "wordpress.clear_cache", Some("site"), Some(&domain), None, None, claims.key_id,
    ).await;

    Ok(Json(resp))
}

/// POST /api/sites/{id}/wordpress/optimize-db — Optimize WP database tables.
pub async fn optimize_db(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;

    let resp: serde_json::Value = agent
        .post_long(&format!("/wordpress/{domain}/optimize-db"), None::<serde_json::Value>, 120)
        .await
        .unwrap_or_else(|_| serde_json::json!({ "ok": true, "message": "Database optimized" }));

    activity::log_activity(
        &state.db, claims.sub, &claims.email,
        "wordpress.optimize_db", Some("site"), Some(&domain), None, None, claims.key_id,
    ).await;

    Ok(Json(resp))
}

#[derive(serde::Deserialize)]
pub struct SearchReplaceRequest {
    pub search: String,
    pub replace: String,
    #[serde(default)]
    pub dry_run: bool,
}

/// POST /api/sites/{id}/wordpress/search-replace — WP database search & replace.
pub async fn search_replace(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<SearchReplaceRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if body.search.trim().is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "Search string cannot be empty"));
    }
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;

    let agent_body = serde_json::json!({
        "search": body.search,
        "replace": body.replace,
        "dry_run": body.dry_run,
    });

    let resp: serde_json::Value = agent
        .post_long(&format!("/wordpress/{domain}/search-replace"), Some(agent_body), 60)
        .await
        .map_err(|e| agent_error("WordPress search-replace", e))?;

    if !body.dry_run {
        activity::log_activity(
            &state.db, claims.sub, &claims.email,
            "wordpress.search_replace", Some("site"), Some(&domain), None, None, claims.key_id,
        ).await;
    }

    Ok(Json(resp))
}

#[derive(serde::Deserialize)]
pub struct ResetPasswordRequest {
    pub new_password: String,
}

/// POST /api/sites/{id}/wordpress/reset-admin-password — Reset the WP admin password.
pub async fn reset_admin_password(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<ResetPasswordRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if body.new_password.len() < 8 {
        return Err(err(StatusCode::BAD_REQUEST, "Password must be at least 8 characters"));
    }
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;

    let agent_body = serde_json::json!({ "new_password": body.new_password });
    let resp: serde_json::Value = agent
        .post(&format!("/wordpress/{domain}/reset-admin-password"), Some(agent_body))
        .await
        .map_err(|e| agent_error("WordPress reset-admin-password", e))?;

    activity::log_activity(
        &state.db, claims.sub, &claims.email,
        "wordpress.reset_admin_password", Some("site"), Some(&domain), None, None, claims.key_id,
    ).await;

    Ok(Json(resp))
}

/// POST /api/sites/{id}/wordpress/update-safe — Update WP with snapshot + auto-rollback.
pub async fn update_safe(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;

    let result = agent
        .post_long(
            &format!("/wordpress/{domain}/update-with-rollback"),
            None,
            300,
        )
        .await
        .map_err(|e| agent_error("WP safe update", e))?;

    let rolled_back = result.get("rolled_back").and_then(|v| v.as_bool()).unwrap_or(false);
    let action = if rolled_back { "wordpress.update.rollback" } else { "wordpress.update.safe" };

    activity::log_activity(
        &state.db, claims.sub, &claims.email,
        action, Some("site"), Some(&domain), None, None, claims.key_id,
    ).await;

    Ok(Json(result))
}

/// GET /api/sites/{id}/wordpress/db-info — Get WordPress database details
pub async fn db_info(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;
    let mut resp = agent
        .get(&format!("/wordpress/{domain}/db-info"))
        .await
        .map_err(|e| agent_error("WP db info", e))?;
    if let Some(obj) = resp.as_object_mut() {
        let db_name = obj
            .get("db_name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if let Ok(Some((db_id,))) = sqlx::query_as::<_, (Uuid,)>(
            "SELECT id FROM databases WHERE site_id = $1 ORDER BY (name = $2) DESC, created_at DESC LIMIT 1",
        )
        .bind(id)
        .bind(&db_name)
        .fetch_optional(&state.db)
        .await
        {
            obj.insert("db_id".to_string(), serde_json::json!(db_id.to_string()));
        }
    }
    Ok(Json(resp))
}

/// POST /api/wordpress/scan-all — Run vulnerability scan across all WP sites on server
pub async fn scan_all_sites(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ServerScope(server_id, agent): ServerScope,
) -> Result<Json<serde_json::Value>, ApiError> {
    let sites: Vec<(Uuid, Uuid, String)> = if claims.role == "admin" {
        sqlx::query_as("SELECT id, user_id, domain FROM sites WHERE server_id = $1")
            .bind(server_id)
            .fetch_all(&state.db)
            .await
            .map_err(|e| internal_error("scan all wp sites (admin)", e))?
    } else {
        sqlx::query_as("SELECT id, user_id, domain FROM sites WHERE user_id = $1 AND server_id = $2")
            .bind(claims.sub)
            .bind(server_id)
            .fetch_all(&state.db)
            .await
            .map_err(|e| internal_error("scan all wp sites", e))?
    };

    use futures::stream::{self, StreamExt};
    let outcomes: Vec<(i64, i64, i64)> = stream::iter(sites)
        .map(|(site_id, user_id, domain)| {
            let pool = state.db.clone();
            let agent = agent.clone();
            async move {
                if let Ok(info) = agent.get(&format!("/wordpress/{domain}/detect")).await {
                    let is_wp = info
                        .get("detected")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    if is_wp {
                        if let Ok(res) =
                            scan_and_store(&pool, site_id, user_id, &domain, &agent).await
                        {
                            let tv = res
                                .get("total_vulns")
                                .and_then(|v| v.as_i64())
                                .unwrap_or(0);
                            let cc = res
                                .get("critical_count")
                                .and_then(|v| v.as_i64())
                                .unwrap_or(0);
                            return (1i64, tv, cc);
                        }
                    }
                }
                (0i64, 0i64, 0i64)
            }
        })
        .buffer_unordered(6)
        .collect()
        .await;

    let mut scanned = 0i64;
    let mut total_vulns = 0i64;
    let mut critical_count = 0i64;
    for (s, tv, cc) in outcomes {
        scanned += s;
        total_vulns += tv;
        critical_count += cc;
    }

    Ok(Json(serde_json::json!({
        "scanned": scanned,
        "total_vulns": total_vulns,
        "critical_count": critical_count,
    })))
}

/// POST /api/sites/{id}/wordpress/cli — Run arbitrary WP-CLI command
pub async fn cli(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;
    let resp: serde_json::Value = agent
        .post(&format!("/wordpress/{domain}/cli"), Some(body))
        .await
        .map_err(|e| agent_error("WP-CLI", e))?;
    Ok(Json(resp))
}

/// GET /api/sites/{id}/wordpress/features-status — Get WordPress Toolkit feature toggles state
pub async fn features_status(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;
    let resp: serde_json::Value = agent
        .get(&format!("/wordpress/{domain}/features-status"))
        .await
        .map_err(|e| agent_error("WP features status", e))?;
    Ok(Json(resp))
}

/// POST /api/sites/{id}/wordpress/toggle-feature — Toggle individual feature
pub async fn toggle_feature(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;
    let feature_name = body.get("feature").and_then(|v| v.as_str()).unwrap_or("unknown").to_string();
    let resp: serde_json::Value = agent
        .post(&format!("/wordpress/{domain}/toggle-feature"), Some(body))
        .await
        .map_err(|e| agent_error("WP toggle feature", e))?;

    activity::log_activity(
        &state.db, claims.sub, &claims.email,
        &format!("wordpress.toggle.{feature_name}"),
        Some("site"), Some(&domain), None, None, claims.key_id,
    ).await;

    Ok(Json(resp))
}

/// POST /api/sites/{id}/wordpress/setup — Update WordPress setup credentials
pub async fn setup(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    Json(mut body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;
    if let Some(obj) = body.as_object_mut() {
        if !obj.contains_key("admin_pass") {
            if let Some(p) = obj.remove("admin_password") {
                obj.insert("admin_pass".to_string(), p);
            }
        }
        if !obj.contains_key("site_title") {
            if let Some(t) = obj.remove("title") {
                obj.insert("site_title".to_string(), t);
            }
        }
    }
    let resp: serde_json::Value = agent
        .post(&format!("/wordpress/{domain}/setup"), Some(body))
        .await
        .map_err(|e| agent_error("WP setup", e))?;

    activity::log_activity(
        &state.db, claims.sub, &claims.email,
        "wordpress.setup", Some("site"), Some(&domain), None, None, claims.key_id,
    ).await;

    Ok(Json(resp))
}

/// POST /api/sites/{id}/wordpress/integrity — Check WordPress core integrity checksums
pub async fn integrity(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;
    let resp: serde_json::Value = agent
        .post(&format!("/wordpress/{domain}/integrity"), None::<serde_json::Value>)
        .await
        .map_err(|e| agent_error("WP integrity", e))?;
    Ok(Json(resp))
}

/// POST /api/sites/{id}/wordpress/copy-data — Copy files/database to target WordPress site
pub async fn copy_data(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;
    let dst_domain = body
        .get("dst_domain")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if dst_domain.is_empty() || !crate::routes::is_valid_domain(&dst_domain) {
        return Err(err(StatusCode::BAD_REQUEST, "Valid destination domain required"));
    }

    // Resolve the source site's server_id and verify that the caller also owns (or
    // administers) the destination site on the SAME server before invoking the agent.
    let src_server_id: (Uuid,) = sqlx::query_as("SELECT server_id FROM sites WHERE id = $1")
        .bind(id)
        .fetch_one(&state.db)
        .await
        .map_err(|e| internal_error("source site server lookup", e))?;

    let dst_authorized: Option<(Uuid,)> = sqlx::query_as(
        "SELECT s.id FROM sites s WHERE LOWER(s.domain) = $1 AND s.server_id = $2 \
         AND (s.user_id = $3 OR EXISTS (\
             SELECT 1 FROM users u, servers sv WHERE u.id = $3 AND u.role = 'admin' \
             AND sv.id = s.server_id AND (sv.is_local OR sv.user_id = u.id)))",
    )
    .bind(&dst_domain)
    .bind(src_server_id.0)
    .bind(claims.sub)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| internal_error("destination site authorization lookup", e))?;

    if dst_authorized.is_none() {
        return Err(err(
            StatusCode::FORBIDDEN,
            "Destination site not found on this server or access denied",
        ));
    }

    let mut sanitized_body = body;
    if let Some(obj) = sanitized_body.as_object_mut() {
        obj.insert("dst_domain".to_string(), serde_json::Value::String(dst_domain.clone()));
    }

    let resp: serde_json::Value = agent
        .post(&format!("/wordpress/{domain}/copy-data"), Some(sanitized_body))
        .await
        .map_err(|e| agent_error("WP copy data", e))?;

    activity::log_activity(
        &state.db, claims.sub, &claims.email,
        "wordpress.copy_data", Some("site"), Some(&domain), Some(&dst_domain), None, claims.key_id,
    ).await;

    Ok(Json(resp))
}

/// POST /api/sites/{id}/wordpress/mitigate-vulns — Apply automated vulnerability mitigations
pub async fn mitigate_vulns(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;
    let resp: serde_json::Value = agent
        .post(&format!("/wordpress/{domain}/mitigate-vulns"), None::<serde_json::Value>)
        .await
        .map_err(|e| agent_error("WP mitigate vulnerabilities", e))?;

    activity::log_activity(
        &state.db, claims.sub, &claims.email,
        "wordpress.mitigate_vulns", Some("site"), Some(&domain), None, None, claims.key_id,
    ).await;

    Ok(Json(resp))
}

/// POST /api/sites/{id}/wordpress/autoupdate-settings — Configure autoupdate policies
pub async fn autoupdate_settings(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    apply_autoupdate_policy(&state, &claims, id, body, "WP autoupdate settings").await
}

/// POST /api/sites/{id}/wordpress/reinstall-core — Re-install WordPress core files cleanly
pub async fn reinstall_core(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;
    let resp: serde_json::Value = agent
        .post(&format!("/wordpress/{domain}/reinstall-core"), None::<serde_json::Value>)
        .await
        .map_err(|e| agent_error("WP reinstall core", e))?;

    activity::log_activity(
        &state.db, claims.sub, &claims.email,
        "wordpress.reinstall_core", Some("site"), Some(&domain), None, None, claims.key_id,
    ).await;

    Ok(Json(resp))
}

#[derive(serde::Deserialize)]
pub struct ChangeDbPasswordRequest {
    pub new_password: String,
}

/// POST /api/sites/{id}/wordpress/change-db-password — Atomically rotates the real
/// MySQL/MariaDB database user password (`ALTER USER`), persists encrypted credentials,
/// and updates `DB_PASSWORD` in `wp-config.php`.
pub async fn change_db_password(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<ChangeDbPasswordRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let new_password = body.new_password.trim().to_string();
    if new_password.len() < 8
        || new_password.contains('\0')
        || new_password.contains('\n')
        || new_password.contains('\r')
    {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Database password must be at least 8 characters without control characters",
        ));
    }

    let site: crate::models::Site = sqlx::query_as(&format!(
        "SELECT s.* FROM sites s WHERE {}",
        crate::helpers::SITE_CALLER_PREDICATE
    ))
    .bind(id)
    .bind(claims.sub)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| internal_error("wp change_db_password site", e))?
    .ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;
    let agent = crate::helpers::agent_for_site_server(&state, site.server_id, &site.domain).await?;

    // Identify the linked database record matching wp-config DB_NAME (fallback to latest site DB).
    let wp_db_info = agent
        .get(&format!("/wordpress/{}/db-info", site.domain))
        .await
        .ok();
    let wp_db_name = wp_db_info
        .as_ref()
        .and_then(|v| v.get("db_name").and_then(|s| s.as_str()))
        .unwrap_or("")
        .to_string();

    let db_row: Option<(Uuid, String, String, String)> = sqlx::query_as(
        "SELECT id, name, engine, db_password_enc FROM databases \
         WHERE site_id = $1 ORDER BY (name = $2) DESC, created_at DESC LIMIT 1",
    )
    .bind(site.id)
    .bind(&wp_db_name)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| internal_error("wp change_db_password db lookup", e))?;

    let (db_id, db_name, engine, old_password_enc) = db_row.ok_or_else(|| {
        err(
            StatusCode::BAD_REQUEST,
            "No managed database is linked to this WordPress site; update credentials directly in Database Manager.",
        )
    })?;
    if engine == "sqlite" {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "SQLite databases are file-based and do not use passwords.",
        ));
    }

    let old_password = crate::services::secrets_crypto::decrypt_credential_or_legacy(
        &old_password_enc,
        &state.config.jwt_secret,
    );

    // 1. Rotate password inside the actual DB container (ALTER USER).
    let container = format!("dockpanel-db-{db_name}");
    agent
        .post(
            "/databases/reset-password",
            Some(serde_json::json!({
                "container": container,
                "engine": engine,
                "user": db_name,
                "old_password": old_password,
                "new_password": new_password,
            })),
        )
        .await
        .map_err(|e| agent_error("Database password rotation", e))?;

    // 2. Persist encrypted password in panel DB.
    let encrypted =
        crate::services::secrets_crypto::encrypt_credential(&new_password, &state.config.jwt_secret)
            .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &format!("Encryption failed: {e}")))?;
    sqlx::query("UPDATE databases SET db_password_enc = $1 WHERE id = $2")
        .bind(&encrypted)
        .bind(db_id)
        .execute(&state.db)
        .await
        .map_err(|e| internal_error("wp change_db_password save", e))?;

    // 3. Sync DB_PASSWORD in wp-config.php.
    agent
        .post(
            &format!("/wordpress/{}/change-db-password", site.domain),
            Some(serde_json::json!({ "new_password": new_password })),
        )
        .await
        .map_err(|e| agent_error("Sync wp-config.php DB_PASSWORD", e))?;

    activity::log_activity(
        &state.db,
        claims.sub,
        &claims.email,
        "wordpress.change_db_password",
        Some("site"),
        Some(&site.domain),
        Some(&db_name),
        None,
        claims.key_id,
    )
    .await;

    Ok(Json(serde_json::json!({
        "ok": true,
        "message": format!("Updated database user password and synced wp-config.php for '{}'", db_name),
    })))
}

/// POST /api/sites/{id}/wordpress/sso-login — Mint a 1-click single-use WP-Admin SSO link.
pub async fn sso_login(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let site: crate::models::Site = sqlx::query_as(&format!(
        "SELECT s.* FROM sites s WHERE {}",
        crate::helpers::SITE_CALLER_PREDICATE
    ))
    .bind(id)
    .bind(claims.sub)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| internal_error("wp sso_login", e))?
    .ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;
    let agent = crate::helpers::agent_for_site_server(&state, site.server_id, &site.domain).await?;

    let resp = agent
        .post(
            &format!("/wordpress/{}/sso-login", site.domain),
            Some(serde_json::json!({ "ssl_enabled": site.ssl_enabled })),
        )
        .await
        .map_err(|e| agent_error("WP SSO login", e))?;

    activity::log_activity(
        &state.db,
        claims.sub,
        &claims.email,
        "wordpress.sso_login",
        Some("site"),
        Some(&site.domain),
        None,
        None,
        claims.key_id,
    )
    .await;

    Ok(Json(resp))
}

#[derive(serde::Deserialize)]
pub struct DebugLogQuery {
    pub lines: Option<usize>,
}

/// GET /api/sites/{id}/wordpress/debug-log — Read tail of `wp-content/debug.log`.
pub async fn get_debug_log(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    Query(q): Query<DebugLogQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;
    let lines = q.lines.unwrap_or(200).clamp(20, 500);
    let resp = agent
        .get(&format!("/wordpress/{domain}/debug-log?lines={lines}"))
        .await
        .map_err(|e| agent_error("WP debug log", e))?;
    Ok(Json(resp))
}

/// DELETE /api/sites/{id}/wordpress/debug-log — Clear `wp-content/debug.log`.
pub async fn clear_debug_log(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;
    let resp = agent
        .delete(&format!("/wordpress/{domain}/debug-log"))
        .await
        .map_err(|e| agent_error("WP clear debug log", e))?;
    Ok(Json(resp))
}

#[derive(serde::Deserialize)]
pub struct WpOrgSearchQuery {
    #[serde(default = "default_wporg_kind")]
    pub kind: String,
    #[serde(default)]
    pub q: String,
}

fn default_wporg_kind() -> String {
    "plugin".to_string()
}

/// GET /api/wordpress/wporg-search — Search the official WordPress.org Plugin/Theme directory.
pub async fn wporg_search(
    AuthUser(_claims): AuthUser,
    Query(query): Query<WpOrgSearchQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let kind = query.kind.trim().to_ascii_lowercase();
    if kind != "plugin" && kind != "theme" {
        return Err(err(StatusCode::BAD_REQUEST, "kind must be 'plugin' or 'theme'"));
    }
    let q = query.q.trim();
    if q.len() > 100 {
        return Err(err(StatusCode::BAD_REQUEST, "Search query too long"));
    }
    let client = crate::helpers::http_client();

    let mut url = if kind == "theme" {
        reqwest::Url::parse("https://api.wordpress.org/themes/info/1.2/")
            .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?
    } else {
        reqwest::Url::parse("https://api.wordpress.org/plugins/info/1.2/")
            .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?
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

    let resp = client
        .get(url)
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| err(StatusCode::BAD_GATEWAY, &format!("WordPress.org API unreachable: {e}")))?;
    if !resp.status().is_success() {
        return Err(err(StatusCode::BAD_GATEWAY, "WordPress.org directory search failed"));
    }
    let raw: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| err(StatusCode::BAD_GATEWAY, &format!("Invalid WordPress.org response: {e}")))?;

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

    Ok(Json(serde_json::json!({ "kind": kind, "items": items })))
}

#[derive(serde::Deserialize)]
pub struct WpOrgVersionsQuery {
    #[serde(default = "default_wporg_kind")]
    pub kind: String,
    pub slug: String,
}

/// GET /api/wordpress/wporg-versions — Fetch available release versions from WordPress.org for rollback.
pub async fn wporg_versions(
    AuthUser(_claims): AuthUser,
    Query(query): Query<WpOrgVersionsQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let kind = query.kind.trim().to_ascii_lowercase();
    if kind != "plugin" && kind != "theme" {
        return Err(err(StatusCode::BAD_REQUEST, "kind must be 'plugin' or 'theme'"));
    }
    let slug = query.slug.trim();
    if slug.is_empty()
        || slug.len() > 128
        || !slug.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid plugin/theme slug"));
    }
    let client = crate::helpers::http_client();

    let url = if kind == "theme" {
        format!(
            "https://api.wordpress.org/themes/info/1.2/?action=theme_information&request[slug]={slug}&request[fields][versions]=true"
        )
    } else {
        format!(
            "https://api.wordpress.org/plugins/info/1.2/?action=plugin_information&request[slug]={slug}&request[fields][versions]=true"
        )
    };
    let resp = client
        .get(&url)
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| err(StatusCode::BAD_GATEWAY, &format!("WordPress.org API unreachable: {e}")))?;
    if !resp.status().is_success() {
        return Err(err(StatusCode::NOT_FOUND, "Not found in WordPress.org directory"));
    }
    let raw: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| err(StatusCode::BAD_GATEWAY, &format!("Invalid WordPress.org response: {e}")))?;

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
    // Sort semantic versions descending so latest versions appear first.
    versions.sort_by(|a, b| {
        let parse = |s: &str| -> Vec<u64> {
            s.split('.').map(|p| p.parse::<u64>().unwrap_or(0)).collect()
        };
        parse(b).cmp(&parse(a)).then_with(|| b.cmp(a))
    });
    versions.truncate(20);

    Ok(Json(serde_json::json!({
        "kind": kind,
        "slug": slug,
        "latest_version": raw.get("version").and_then(|v| v.as_str()),
        "versions": versions,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_autoupdate_request_handles_granular_and_legacy() {
        let disabled = normalize_autoupdate_request(&serde_json::json!({ "enabled": false }))
            .expect("legacy enabled: false should normalize");
        assert_eq!(
            disabled,
            serde_json::json!({
                "core": "disabled",
                "plugins": false,
                "themes": false,
                "enabled": false,
            })
        );

        let legacy_enabled = normalize_autoupdate_request(&serde_json::json!({ "enabled": true }))
            .expect("legacy enabled: true should normalize");
        assert_eq!(
            legacy_enabled,
            serde_json::json!({
                "core": "minor",
                "plugins": true,
                "themes": true,
                "enabled": true,
            })
        );

        let plugins_only = normalize_autoupdate_request(&serde_json::json!({
            "core": "disabled",
            "plugins": true,
            "themes": false,
        }))
        .expect("granular plugins-only policy should normalize");
        assert_eq!(
            plugins_only,
            serde_json::json!({
                "core": "disabled",
                "plugins": true,
                "themes": false,
                "enabled": true,
            })
        );

        let all_core = normalize_autoupdate_request(&serde_json::json!({
            "core": "all",
            "plugins": false,
            "themes": false,
        }))
        .expect("granular core=all should normalize");
        assert_eq!(
            all_core,
            serde_json::json!({
                "core": "all",
                "plugins": false,
                "themes": false,
                "enabled": true,
            })
        );

        assert!(
            normalize_autoupdate_request(&serde_json::json!({
                "core": "invalid",
                "plugins": false,
                "themes": false,
            }))
            .is_err(),
            "invalid core value must be rejected"
        );
    }

    #[test]
    fn parse_wp_update_available_handles_string_bool_and_none() {
        assert!(parse_wp_update_available(Some(&serde_json::json!("6.8.1"))));
        assert!(!parse_wp_update_available(Some(&serde_json::json!(""))));
        assert!(parse_wp_update_available(Some(&serde_json::json!(true))));
        assert!(!parse_wp_update_available(Some(&serde_json::json!(false))));
        assert!(!parse_wp_update_available(None));
    }
}

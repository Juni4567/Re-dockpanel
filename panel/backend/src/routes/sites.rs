use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::sse::{Event, KeepAlive, Sse},
    Json,
};
use futures::stream::StreamExt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use std::collections::{HashMap, HashSet};
use tokio::sync::broadcast;
use tokio_stream::wrappers::BroadcastStream;
use uuid::Uuid;

use crate::auth::AdminUser;
use crate::auth::AuthUser;
use crate::auth::Claims;
use crate::auth::ServerScope;
use crate::error::{internal_error, err, agent_error, paginate, ApiError};
use crate::models::Site;

/// `SELECT s.*` over [`crate::helpers::SITE_CALLER_PREDICATE`] — the full-row read
/// used by every per-site handler in this module. Built once; the predicate itself
/// is shared with the five other modules that resolve a site by caller.
static SITE_FOR_CALLER_ALL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    format!("SELECT s.* FROM sites s WHERE {}", crate::helpers::SITE_CALLER_PREDICATE)
});
use crate::routes::is_valid_domain;
use crate::routes::reseller_dashboard::check_reseller_quota;
use crate::services::domain_claim;

/// Effective per-user site-creation ceiling per hour, shared by every handler
/// that writes a `sites` row so they cannot drift apart. `security_site_rate_limit`
/// holds the count; 0 means no limit. Absent row falls back to the seeded default of 10.
///
/// Visible to the crate since v2.110.0, when the staging module became the third
/// caller. It was private while two of the four site-creating handlers lived in
/// this file, which is precisely why the third one — in another module, and
/// therefore unable to call this even had its author looked — was written with a
/// ceiling of its own: none.
pub(crate) async fn site_rate_limit(pool: &sqlx::PgPool) -> i64 {
    match crate::services::security_hardening::get_setting_i64(pool, "security_site_rate_limit", 10)
        .await
    {
        n if n <= 0 => i64::MAX,
        n => n,
    }
}

/// Atomically reserve one site slot against the site owner's reseller quota. The
/// conditional UPDATE ... RETURNING closes the check-then-increment TOCTOU. Returns
/// Ok(true) if a slot was reserved (release it on a later failure), Ok(false) if the
/// user has no reseller (nothing to enforce), or Err(403) if the quota is exhausted.
/// Mirrors databases::reserve_reseller_db_slot.
async fn reserve_reseller_site_slot(state: &AppState, user_id: uuid::Uuid) -> Result<bool, ApiError> {
    let reserved: Option<i32> = sqlx::query_scalar(
        "UPDATE reseller_profiles SET used_sites = used_sites + 1, updated_at = NOW() \
         WHERE user_id = (SELECT reseller_id FROM users WHERE id = $1 AND reseller_id IS NOT NULL) \
           AND (max_sites IS NULL OR used_sites < max_sites) \
         RETURNING 1",
    )
    .bind(user_id)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| internal_error("reserve reseller site quota", e))?;

    if reserved.is_some() {
        return Ok(true);
    }
    let has_profile: Option<(uuid::Uuid,)> = sqlx::query_as(
        "SELECT rp.user_id FROM reseller_profiles rp \
         WHERE rp.user_id = (SELECT reseller_id FROM users WHERE id = $1 AND reseller_id IS NOT NULL)",
    )
    .bind(user_id)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| internal_error("reserve reseller site quota", e))?;

    if has_profile.is_some() {
        return Err(err(StatusCode::FORBIDDEN, "Reseller site quota exceeded"));
    }
    Ok(false)
}

/// Release a reserved site slot (compensating decrement) on a later failure.
async fn release_reseller_site_slot(state: &AppState, user_id: uuid::Uuid) {
    let _ = sqlx::query(
        "UPDATE reseller_profiles SET used_sites = GREATEST(used_sites - 1, 0), updated_at = NOW() \
         WHERE user_id = (SELECT reseller_id FROM users WHERE id = $1 AND reseller_id IS NOT NULL)",
    )
    .bind(user_id)
    .execute(&state.db)
    .await;
}
use crate::services::activity;
use crate::services::extensions::fire_event;
use crate::services::notifications;
use crate::services::security_hardening;
use crate::AppState;

/// The agent release in which a domain rename began carrying the site's backup
/// trees with it. Before it, the archives stayed on disk under the old name
/// while the panel kept listing rows that no longer resolved to a file.
const BACKUP_CARRY_MIN_AGENT: &str = "2.142.0";

/// A single provisioning step event.
#[derive(Clone, Debug, serde::Serialize)]
pub struct ProvisionStep {
    pub step: String,
    pub label: String,
    pub status: String, // "pending", "in_progress", "done", "error"
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Helper: emit a provisioning step to the broadcast channel + history.
fn emit_step(
    logs: &Arc<Mutex<HashMap<Uuid, (Vec<ProvisionStep>, broadcast::Sender<ProvisionStep>, Instant)>>>,
    site_id: Uuid,
    step: &str,
    label: &str,
    status: &str,
    message: Option<String>,
) {
    let ev = ProvisionStep {
        step: step.into(),
        label: label.into(),
        status: status.into(),
        message,
    };
    if let Ok(mut map) = logs.lock() {
        if let Some((history, tx, _)) = map.get_mut(&site_id) {
            history.push(ev.clone());
            let _ = tx.send(ev);
        }
    }
}

/// Store a credential DockPanel generated on the user's behalf into the site's
/// auto-created vault.
///
/// Encrypts with `secrets::get_encryption_key` — the same derivation the Secrets
/// Manager decrypts with, so the value is actually retrievable in the UI rather
/// than merely written somewhere.
///
/// Best-effort by design: provisioning must not fail because bookkeeping did.
/// But every failure is logged at error level, because the failure mode this
/// exists to kill (s252 F3) was a password generated, handed to wp-cli, and
/// dropped on the floor beside an empty vault — with nothing said anywhere.
pub(crate) async fn store_site_secret(
    pool: &sqlx::PgPool,
    jwt_secret: &str,
    vault_id: Uuid,
    key: &str,
    value: &str,
    description: &str,
) -> bool {
    let enc_key = crate::routes::secrets::get_encryption_key(jwt_secret);
    let encrypted = match crate::services::secrets_crypto::encrypt(value, &enc_key) {
        Ok(v) => v,
        Err(e) => {
            tracing::error!("Auto-vault: could not encrypt '{key}': {e}");
            return false;
        }
    };

    match sqlx::query(
        "INSERT INTO secrets (vault_id, key, encrypted_value, description, secret_type, updated_by) \
         VALUES ($1, $2, $3, $4, 'password', 'dockpanel') \
         ON CONFLICT (vault_id, key) DO UPDATE SET \
           encrypted_value = EXCLUDED.encrypted_value, \
           description = EXCLUDED.description, \
           version = secrets.version + 1, \
           updated_at = NOW()",
    )
    .bind(vault_id)
    .bind(key)
    .bind(&encrypted)
    .bind(description)
    .execute(pool)
    .await
    {
        Ok(_) => true,
        Err(e) => {
            tracing::error!("Auto-vault: could not store '{key}': {e}");
            false
        }
    }
}

#[derive(serde::Deserialize)]
pub struct ListQuery {
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(serde::Deserialize)]
pub struct CreateSiteRequest {
    pub domain: String,
    pub runtime: Option<String>,
    pub proxy_port: Option<i32>,
    pub php_version: Option<String>,
    pub php_preset: Option<String>,
    /// Optional customizable framework/server resource defaults
    pub max_upload_mb: Option<i32>,
    pub php_memory_mb: Option<i32>,
    pub php_max_workers: Option<i32>,
    /// Start command for node/python runtimes (e.g., "npm start", "gunicorn app:app")
    pub app_command: Option<String>,
    // One-click CMS install
    pub cms: Option<String>,
    pub cms_version: Option<String>,
    pub site_title: Option<String>,
    pub admin_email: Option<String>,
    pub admin_user: Option<String>,
    pub admin_password: Option<String>,
    // Optional scheduled backups
    pub enable_backup_schedule: Option<bool>,
    pub backup_frequency: Option<String>,
    pub backup_retention: Option<i32>,
}

/// GET /api/sites — List all sites for the current user.
///
/// Scoped to the caller, with no role branch, and every per-site read below is
/// the same. That is the single ownership axis the `client` role rests on — an
/// account that OWNS the row passes all of it natively. See `list_for_admin`
/// for the one read that is allowed to look past it, and why it had to exist.
pub async fn list(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ServerScope(server_id, _agent): ServerScope,
    Query(params): Query<ListQuery>,
) -> Result<Json<Vec<Site>>, ApiError> {
    let (limit, offset) = paginate(params.limit, params.offset);

    let sites: Vec<Site> = sqlx::query_as(
        "SELECT * FROM sites WHERE user_id = $1 AND server_id = $2 ORDER BY created_at DESC LIMIT $3 OFFSET $4",
    )
    .bind(claims.sub)
    .bind(server_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(&state.db)
    .await
    .map_err(|e| internal_error("list sites", e))?;

    Ok(Json(sites))
}

/// One site as an admin sees it on the all-sites view, with its owner resolved.
///
/// Deliberately NOT [`Site`]. `Site` is `#[derive(FromRow)]` over `SELECT *` and
/// is bound at three dozen call sites in this crate; a field with no matching
/// column breaks every one of them at runtime, and a struct that carried an
/// owner would sooner or later be handed to a per-site handler that must keep
/// asking "is this yours?". This projection holds only what the list renders,
/// so it cannot be mistaken for a site the caller may act on.
#[derive(serde::Serialize, sqlx::FromRow)]
pub struct AdminSiteRow {
    pub id: Uuid,
    pub domain: String,
    pub runtime: String,
    pub status: String,
    pub enabled: bool,
    pub ssl_enabled: bool,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub parent_site_id: Option<Uuid>,
    pub user_id: Uuid,
    pub owner_email: Option<String>,
    pub owner_role: Option<String>,
}

/// GET /api/admin/sites — every site on this server, with its owner. Admin only.
///
/// **This route exists because `transfer` was a one-way door.** Ownership is one
/// axis and `list` above is scoped to the caller with no role branch — so the
/// moment an admin handed a site to a client, the row left their list, `get_one`
/// answered 404, and the Transfer control, which is rendered only on the site's
/// own page, became unreachable. There was no way back through the panel at all,
/// while `docs/guides/roles-and-ownership.md` promised the opposite in print.
/// Reported from the field on #51 by the operator who had just used the feature.
///
/// It is a READ, and only a read — this route lists, and nothing more. What it is
/// no longer doing is standing in for the capability: when it shipped, seeing a
/// site and handing it back was the whole of what an administrator could do with
/// one they did not own, and the operator it was built for said that was not
/// enough on a server he is responsible for. Acting on those sites is now decided
/// by [`crate::helpers::SITE_CALLER_PREDICATE`], one predicate shared by every
/// per-site handler, which admits the owner or an administrator of the machine
/// the site runs on.
///
/// This read stays a narrow projection anyway. A caller that may act on a site
/// asks for it by id through the ordinary handlers; nothing needs a list row it
/// can mistake for an actionable site.
pub async fn list_for_admin(
    State(state): State<AppState>,
    AdminUser(_claims): AdminUser,
    ServerScope(server_id, _agent): ServerScope,
    Query(params): Query<ListQuery>,
) -> Result<Json<Vec<AdminSiteRow>>, ApiError> {
    let (limit, offset) = paginate(params.limit, params.offset);

    let sites: Vec<AdminSiteRow> = sqlx::query_as(
        "SELECT s.id, s.domain, s.runtime, s.status, s.enabled, s.ssl_enabled, \
                s.created_at, s.parent_site_id, s.user_id, \
                u.email AS owner_email, u.role AS owner_role \
         FROM sites s LEFT JOIN users u ON u.id = s.user_id \
         WHERE s.server_id = $1 ORDER BY s.created_at DESC LIMIT $2 OFFSET $3",
    )
    .bind(server_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(&state.db)
    .await
    .map_err(|e| internal_error("list sites for admin", e))?;

    Ok(Json(sites))
}

const DISK_USAGE_CACHE_TTL: Duration = Duration::from_secs(180);
const DISK_USAGE_CACHE_MAX_ENTRIES: usize = 256;

#[derive(Debug, Default, serde::Deserialize)]
pub struct MetricsOverviewQuery {
    #[serde(default)]
    pub refresh: Option<String>,
}

impl MetricsOverviewQuery {
    pub fn is_refresh(&self) -> bool {
        matches!(
            self.refresh
                .as_deref()
                .map(|s| s.trim().to_ascii_lowercase())
                .as_deref(),
            Some("1") | Some("true") | Some("yes")
        )
    }
}

struct DiskUsageInFlightGuard {
    cache: Arc<Mutex<crate::DiskUsageCache>>,
    server_id: Uuid,
}

impl Drop for DiskUsageInFlightGuard {
    fn drop(&mut self) {
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.in_flight.remove(&self.server_id);
    }
}

fn store_disk_usage_cache_entry(
    cache: &mut crate::DiskUsageCache,
    server_id: Uuid,
    expected_gen: u64,
    map: HashMap<String, u64>,
) {
    let current_gen = cache.generations.get(&server_id).copied().unwrap_or(0);
    if current_gen != expected_gen {
        return;
    }
    cache
        .entries
        .retain(|_, (ts, _)| ts.elapsed() < DISK_USAGE_CACHE_TTL);
    if !cache.entries.contains_key(&server_id)
        && cache.entries.len() >= DISK_USAGE_CACHE_MAX_ENTRIES
    {
        if let Some(oldest) = cache
            .entries
            .iter()
            .min_by_key(|(_, (ts, _))| *ts)
            .map(|(k, _)| *k)
        {
            cache.entries.remove(&oldest);
            cache.generations.remove(&oldest);
        }
    }
    if cache.generations.len() > DISK_USAGE_CACHE_MAX_ENTRIES * 2 {
        cache
            .generations
            .retain(|k, _| cache.entries.contains_key(k) || cache.in_flight.contains(k));
    }
    cache.entries.insert(server_id, (Instant::now(), map));
}

pub(crate) fn invalidate_disk_usage_cache(
    cache: &Arc<Mutex<crate::DiskUsageCache>>,
    server_id: Uuid,
) {
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    guard.entries.remove(&server_id);
    let generation = guard.generations.entry(server_id).or_insert(0);
    *generation = generation.wrapping_add(1);
}

/// Returns per-domain disk usage bytes for `server_id` using a 180s SWR cache.
/// Fresh hits return immediately; stale hits return cached data and trigger at most
/// one background refresh per `server_id`; cold misses or `force_refresh` fetch directly.
pub(crate) async fn get_cached_disk_usages(
    cache: &Arc<Mutex<crate::DiskUsageCache>>,
    server_id: Uuid,
    agent: &crate::services::agent::AgentHandle,
    force_refresh: bool,
) -> HashMap<String, u64> {
    let (stale_map, spawn_bg, started_gen) = {
        let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if force_refresh {
            let generation = guard.generations.entry(server_id).or_insert(0);
            *generation = generation.wrapping_add(1);
            (None, false, *generation)
        } else if let Some((ts, map)) = guard.entries.get(&server_id) {
            if ts.elapsed() < DISK_USAGE_CACHE_TTL {
                return map.clone();
            }
            let cloned = map.clone();
            let current_gen = guard.generations.get(&server_id).copied().unwrap_or(0);
            let should_spawn = guard.in_flight.insert(server_id);
            (Some(cloned), should_spawn, current_gen)
        } else {
            let current_gen = guard.generations.get(&server_id).copied().unwrap_or(0);
            (None, false, current_gen)
        }
    };

    if let Some(map) = stale_map {
        if spawn_bg {
            let guard = DiskUsageInFlightGuard {
                cache: cache.clone(),
                server_id,
            };
            let cache_bg = cache.clone();
            let agent_bg = agent.clone();
            tokio::spawn(async move {
                let _guard = guard;
                if let Ok(val) = agent_bg.get("/sites/disk-usages").await {
                    if let Ok(parsed) = serde_json::from_value::<HashMap<String, u64>>(val) {
                        let mut c = cache_bg.lock().unwrap_or_else(|e| e.into_inner());
                        store_disk_usage_cache_entry(&mut c, server_id, started_gen, parsed);
                    }
                }
            });
        }
        return map;
    }

    match agent.get("/sites/disk-usages").await {
        Ok(val) => {
            if let Ok(parsed) = serde_json::from_value::<HashMap<String, u64>>(val) {
                let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
                store_disk_usage_cache_entry(&mut guard, server_id, started_gen, parsed.clone());
                parsed
            } else {
                HashMap::new()
            }
        }
        Err(_) => HashMap::new(),
    }
}

/// GET /api/sites/metrics-overview — Returns disk usage, monthly traffic, server path, and DB/mail indicators for sites.
pub async fn metrics_overview(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ServerScope(server_id, agent): ServerScope,
    Query(q): Query<MetricsOverviewQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let sites: Vec<(Uuid, String, Option<String>)> = if claims.role == "admin" {
        sqlx::query_as("SELECT id, domain, root_path FROM sites WHERE server_id = $1 LIMIT 1000")
            .bind(server_id)
            .fetch_all(&state.db)
            .await
            .map_err(|e| internal_error("metrics_overview", e))?
    } else {
        sqlx::query_as("SELECT id, domain, root_path FROM sites WHERE user_id = $1 AND server_id = $2 LIMIT 1000")
            .bind(claims.sub)
            .bind(server_id)
            .fetch_all(&state.db)
            .await
            .map_err(|e| internal_error("metrics_overview", e))?
    };

    if sites.is_empty() {
        return Ok(Json(serde_json::json!({})));
    }

    let site_ids: Vec<Uuid> = sites.iter().map(|(id, _, _)| *id).collect();
    let lower_domains: Vec<String> = sites.iter().map(|(_, d, _)| d.trim().to_lowercase()).collect();
    let year_month = chrono::Utc::now().format("%Y-%m").to_string();
    let force_refresh = q.is_refresh();

    // Execute all 3 scoped DB reads and the SWR-cached agent disk-usage call concurrently
    let (traffic_rows, db_sites, mail_domains, disk_map) = tokio::join!(
        sqlx::query_as::<_, (Uuid, i64)>(
            "SELECT site_id, bytes_used FROM site_traffic_usage WHERE year_month = $1 AND site_id = ANY($2)",
        )
        .bind(&year_month)
        .bind(&site_ids)
        .fetch_all(&state.db),
        sqlx::query_as::<_, (Option<Uuid>,)>(
            "SELECT site_id FROM databases WHERE site_id = ANY($1)",
        )
        .bind(&site_ids)
        .fetch_all(&state.db),
        sqlx::query_as::<_, (String,)>(
            "SELECT LOWER(domain) FROM mail_domains WHERE LOWER(domain) = ANY($1)",
        )
        .bind(&lower_domains)
        .fetch_all(&state.db),
        get_cached_disk_usages(&state.disk_usage_cache, server_id, &agent, force_refresh),
    );

    let traffic_map: HashMap<Uuid, i64> = traffic_rows.unwrap_or_default().into_iter().collect();
    let db_site_set: HashSet<Uuid> = db_sites.unwrap_or_default().into_iter().filter_map(|(s,)| s).collect();
    let mail_domain_set: HashSet<String> = mail_domains.unwrap_or_default().into_iter().map(|(d,)| d).collect();

    let mut result = serde_json::Map::new();

    for (id, domain, root_path) in sites {
        let clean_domain = domain.trim();
        let server_location = if let Some(ref rp) = root_path {
            let trimmed = rp.trim();
            if trimmed.is_empty() || trimmed.trim_end_matches('/') == "/var/www" {
                format!("/var/www/{clean_domain}/public")
            } else if trimmed.starts_with('/') {
                trimmed.trim_end_matches('/').to_string()
            } else {
                format!("/var/www/{clean_domain}/{}", trimmed.trim_matches('/'))
            }
        } else {
            format!("/var/www/{clean_domain}/public")
        };

        let disk_bytes = disk_map.get(clean_domain).copied().unwrap_or(0);
        let traffic_bytes = traffic_map.get(&id).copied().unwrap_or(0);
        let has_database = db_site_set.contains(&id);
        let has_mail = mail_domain_set.contains(&clean_domain.to_lowercase());

        result.insert(
            id.to_string(),
            serde_json::json!({
                "disk_usage_bytes": disk_bytes,
                "traffic_bytes_this_month": traffic_bytes,
                "server_location": server_location,
                "has_database": has_database,
                "has_mail": has_mail,
            }),
        );
    }

    Ok(Json(serde_json::Value::Object(result)))
}

/// POST /api/sites — Create a new site.
pub async fn create(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ServerScope(server_id, agent): ServerScope,
    headers: HeaderMap,
    Json(body): Json<CreateSiteRequest>,
) -> Result<(StatusCode, Json<Site>), ApiError> {
    // Feature 9: Block site creation during lockdown
    if security_hardening::is_locked_down(&state.db).await {
        return Err(err(StatusCode::SERVICE_UNAVAILABLE, "System is in lockdown mode"));
    }

    // Feature 3: Rate limit site creation (max N per user per hour).
    // `security_site_rate_limit` is a COUNT, not a flag: the migration seeds it
    // '3', but until v2.46.0 it was read with get_setting_bool, so '3' != "true"
    // read as false and the limit became 999 — the seed disabled the very
    // feature it configures, on every install that ran the migration. 0 = off.
    {
        let max_sites: i64 = site_rate_limit(&state.db).await;
        let recent: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM sites WHERE user_id = $1 AND created_at > NOW() - INTERVAL '1 hour'"
        )
        .bind(claims.sub)
        .fetch_one(&state.db)
        .await
        .unwrap_or((0,));
        if recent.0 >= max_sites {
            // Feature 4: Record as suspicious event
            let _ = security_hardening::record_suspicious_event(
                &state.db, "site.rate_limit_hit", Some(&claims.email), None,
                Some(&format!("User tried to create site #{} in 1 hour", recent.0 + 1)),
            ).await;
            return Err(err(StatusCode::TOO_MANY_REQUESTS,
                &format!("Site creation rate limit: max {max_sites} sites per hour. \
                          An administrator can change this in Settings > Account > Security Hardening \
                          (\"Site Creation Rate Limit\"); set it to 0 to remove the limit.")));
        }
    }

    // Format, reserved and every ownership check, in one call — see
    // services::domain_claim. `body.domain` is not used past this point; the
    // normalised form is what gets stored and sent to the agent.
    let domain = domain_claim::ensure_claimable(
        &state.db,
        &state.agents,
        &body.domain,
        &headers,
        domain_claim::Holder::New,
        &claims.role,
    )
    .await?;

    let runtime = body.runtime.as_deref().unwrap_or("static");
    if !["static", "php", "proxy", "node", "python"].contains(&runtime) {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Runtime must be static, php, proxy, node, or python",
        ));
    }

    if runtime == "proxy" && body.proxy_port.is_none() {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "proxy_port is required for proxy runtime",
        ));
    }

    // Validate an explicitly-supplied proxy port. Unvalidated, it (a) renders as
    // `proxy_pass http://127.0.0.1:<port>` → loopback SSRF into internal
    // services, and (b) is fed to the auto-firewall `ufw deny <port>/tcp`, which
    // would clobber a global allow rule (e.g. deny 443 → box-wide outage).
    // Auto-allocated node/python ports (chosen below from a free 5000-5999 slot)
    // are inherently safe and skip this.
    if let Some(port) = body.proxy_port {
        if !is_safe_proxy_port(port) {
            return Err(err(StatusCode::BAD_REQUEST,
                "proxy_port must be between 1024 and 65535 and not a reserved/system port"));
        }
        let taken: Option<(Uuid,)> = sqlx::query_as(
            "SELECT id FROM sites WHERE proxy_port = $1 AND server_id = $2 AND user_id <> $3",
        )
        .bind(port)
        .bind(server_id)
        .bind(claims.sub)
        .fetch_optional(&state.db)
        .await
        .map_err(|e| internal_error("proxy port check", e))?;
        if taken.is_some() {
            return Err(err(StatusCode::CONFLICT,
                "That port is already in use by another site on this server"));
        }
    }

    // Node/Python require app_command
    if (runtime == "node" || runtime == "python") && body.app_command.as_ref().map_or(true, |c| c.trim().is_empty()) {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "app_command is required for node/python runtime",
        ));
    }

    // Validate app_command: reject shell injection, newlines, and non-whitelisted prefixes
    if let Some(ref cmd) = body.app_command {
        if cmd.contains('\n') || cmd.contains('\r') || cmd.contains('\0') {
            return Err(err(StatusCode::BAD_REQUEST, "app_command must not contain newlines or null bytes"));
        }
        let forbidden = ['`', '$', '|', ';', '&', '<', '>', '\\', '!', '{', '}'];
        if cmd.chars().any(|c| forbidden.contains(&c)) {
            return Err(err(StatusCode::BAD_REQUEST, "app_command contains forbidden characters"));
        }
        if cmd.contains("..") {
            return Err(err(StatusCode::BAD_REQUEST, "app_command must not contain '..'"));
        }
        if cmd.len() > 1024 {
            return Err(err(StatusCode::BAD_REQUEST, "app_command too long"));
        }
        // Whitelist allowed command prefixes per runtime
        if runtime == "node" {
            let valid = cmd.starts_with("node ") || cmd.starts_with("npm ")
                || cmd.starts_with("npx ") || cmd.starts_with("yarn ")
                || cmd.starts_with("pnpm ") || !cmd.contains(' ');
            if !valid {
                return Err(err(StatusCode::BAD_REQUEST,
                    "app_command for node must start with node/npm/npx/yarn/pnpm or be a bare filename"));
            }
        } else if runtime == "python" {
            let valid = cmd.starts_with("python") || cmd.starts_with("gunicorn ")
                || cmd.starts_with("uvicorn ") || cmd.starts_with("flask ")
                || cmd.starts_with("django") || !cmd.contains(' ');
            if !valid {
                return Err(err(StatusCode::BAD_REQUEST,
                    "app_command for python must start with python/gunicorn/uvicorn/flask/django or be a bare filename"));
            }
        }
    }

    if let Some(ref preset) = body.php_preset {
        if !["generic", "laravel", "wordpress", "drupal", "joomla", "symfony", "codeigniter", "magento"].contains(&preset.as_str()) {
            return Err(err(
                StatusCode::BAD_REQUEST,
                "php_preset must be one of: generic, laravel, wordpress, drupal, joomla, symfony, codeigniter, magento",
            ));
        }
    }

    // Domain uniqueness — sites, git deploys AND Docker apps — was checked by
    // `domain_claim::ensure_claimable` above, before any of this work started.

    // Check reseller quota before creating site
    check_reseller_quota(&state.db, claims.sub, "sites").await?;

    // Check reseller server isolation: user under a reseller can only use allocated servers
    let user_reseller: Option<(Option<uuid::Uuid>,)> = sqlx::query_as(
        "SELECT reseller_id FROM users WHERE id = $1"
    ).bind(claims.sub).fetch_optional(&state.db).await
        .map_err(|e| internal_error("reseller check", e))?;
    if let Some((Some(rid),)) = user_reseller {
        let allowed: Option<(uuid::Uuid,)> = sqlx::query_as(
            "SELECT id FROM reseller_servers WHERE reseller_id = $1 AND server_id = $2"
        ).bind(rid).bind(server_id).fetch_optional(&state.db).await
            .map_err(|e| internal_error("reseller server check", e))?;
        if allowed.is_none() {
            return Err(err(StatusCode::FORBIDDEN, "This server is not allocated to your reseller account"));
        }
    }

    // Insert site with status "creating" inside a transaction
    let mut tx = state.db.begin().await
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &format!("Transaction start failed: {e}")))?;

    // Auto-allocate port for node/python runtimes
    let effective_proxy_port = if (runtime == "node" || runtime == "python") && body.proxy_port.is_none() {
        // Find the first free port in the 5000-5999 range, on THIS server. The
        // uniqueness index behind it is `idx_sites_proxy_port_server`, scoped the
        // same way; while it was global, this first-fit picked 5000 on every
        // server whose own set was empty and the INSERT below rejected it as a
        // duplicate domain.
        let row: Option<(i32,)> = sqlx::query_as(
            "SELECT s.port FROM generate_series(5000, 5999) AS s(port) \
             WHERE s.port NOT IN (SELECT proxy_port FROM sites WHERE proxy_port IS NOT NULL AND server_id = $1) \
             LIMIT 1"
        )
        .bind(server_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| internal_error("create sites", e))?;
        row.map(|(p,)| p)
    } else {
        body.proxy_port
    };

    let preset_str = body.php_preset.as_deref().unwrap_or("generic");
    let (default_upload_mb, default_memory_mb, default_workers) = match (runtime, preset_str) {
        ("php", "wordpress") => (128, 256, 8),
        ("php", "laravel") => (64, 256, 8),
        ("php", "codeigniter") => (64, 128, 6),
        ("node", _) | ("proxy", _) => (64, 256, 5),
        _ => (64, 256, 5),
    };
    let effective_upload_mb = body.max_upload_mb.unwrap_or(default_upload_mb).clamp(1, 10240);
    let effective_memory_mb = body.php_memory_mb.unwrap_or(default_memory_mb).clamp(32, 4096);
    let effective_workers = body.php_max_workers.unwrap_or(default_workers).clamp(1, 64);

    let site: Site = sqlx::query_as(
        "INSERT INTO sites (user_id, server_id, domain, runtime, status, proxy_port, php_version, php_preset, app_command, max_upload_mb, php_memory_mb, php_max_workers) \
         VALUES ($1, $2, $3, $4, 'creating', $5, $6, $7, $8, $9, $10, $11) RETURNING *",
    )
    .bind(claims.sub)
    .bind(server_id)
    .bind(&domain)
    .bind(runtime)
    .bind(effective_proxy_port)
    .bind(&body.php_version)
    .bind(preset_str)
    .bind(&body.app_command)
    .bind(effective_upload_mb)
    .bind(effective_memory_mb)
    .bind(effective_workers)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        let msg = e.to_string();
        // Two unique indexes can reject this INSERT and they mean opposite things
        // to the operator. Collapsing both into "Domain already exists" sent
        // whoever hit the port one to go and look at DNS.
        if msg.contains("idx_sites_proxy_port_server") {
            err(
                StatusCode::CONFLICT,
                "That proxy port is already in use on this server",
            )
        } else if msg.contains("duplicate key") || msg.contains("unique") {
            err(StatusCode::CONFLICT, "Domain already exists")
        } else {
            err(StatusCode::INTERNAL_SERVER_ERROR, &msg)
        }
    })?;

    // Create provisioning log channel. This is the entry that carries the
    // generated CMS admin password on its "credentials" step, so the owner
    // recorded here is what keeps it from any other account.
    crate::helpers::register_provision_log(
        &state.provision_logs,
        &state.deploy_owners,
        site.id,
        claims.sub,
        64,
    );
    let logs = state.provision_logs.clone();
    let site_id = site.id;

    emit_step(&logs, site_id, "nginx", "Configuring web server", "in_progress", None);

    // Build agent request body
    let mut agent_body = serde_json::json!({
        "runtime": runtime,
    });

    if let Some(port) = effective_proxy_port {
        agent_body["proxy_port"] = serde_json::json!(port);
    }
    if let Some(ref cmd) = body.app_command {
        agent_body["app_command"] = serde_json::json!(cmd);
    }
    if let Some(ref php) = body.php_version {
        // Backend can't know the target server's distro; this Debian-shaped string is
        // a VERSION CARRIER, not a literal path — the agent resolves the real socket
        // (Debian or RHEL's unversioned one) via services::pkg::resolve_php_fpm_socket
        // before ever touching a filesystem path.
        agent_body["php_socket"] = serde_json::json!(format!("unix:/run/php/php{php}-fpm.sock"));
    }
    if let Some(ref preset) = body.php_preset {
        agent_body["php_preset"] = serde_json::json!(preset);
    }
    agent_body["max_upload_mb"] = serde_json::json!(effective_upload_mb);
    agent_body["php_memory_mb"] = serde_json::json!(effective_memory_mb);
    agent_body["php_max_workers"] = serde_json::json!(effective_workers);
    agent_body["fastcgi_cache"] = serde_json::json!(false);
    agent_body["redis_cache"] = serde_json::json!(false);
    agent_body["redis_db"] = serde_json::json!(0);
    agent_body["waf_enabled"] = serde_json::json!(false);
    agent_body["waf_mode"] = serde_json::json!("detection");

    // Atomically reserve the reseller site-quota slot BEFORE the agent creates the
    // nginx vhost — closes the check-then-increment TOCTOU without orphaning an nginx
    // config on a quota-race (the open tx below rolls back the uncommitted site row if
    // this rejects). The early check_reseller_quota above is a fast-path UX pre-check.
    let site_slot_reserved = reserve_reseller_site_slot(&state, claims.sub).await?;

    // Call agent to create nginx config (always using normalized `domain`)
    let agent_path = format!("/nginx/sites/{}", domain);
    match agent.put(&agent_path, agent_body).await {
        Ok(_) => {
            emit_step(&logs, site_id, "nginx", "Configuring web server", "done", None);

            // Agent succeeded — commit the transaction so the site record is persisted
            // (background tasks like monitors, backups, SSL need the site to exist)
            if let Err(e) = tx.commit().await {
                if site_slot_reserved {
                    release_reseller_site_slot(&state, claims.sub).await;
                }
                return Err(err(StatusCode::INTERNAL_SERVER_ERROR, &format!("Transaction commit failed: {e}")));
            }

            // Update status to active
            sqlx::query(
                "UPDATE sites SET status = 'active', updated_at = NOW() \
                 WHERE id = $1 AND status = 'creating'"
            )
                .bind(site.id)
                .execute(&state.db)
                .await
                .map_err(|e| internal_error("create sites", e))?;

            let updated: Site = sqlx::query_as("SELECT * FROM sites WHERE id = $1")
                .bind(site.id)
                .fetch_one(&state.db)
                .await
                .map_err(|e| internal_error("create sites", e))?;

            // GAP 50: Block direct external access to proxy port (only allow localhost via nginx)
            if let Some(port) = effective_proxy_port {
                let _ = agent.post("/security/firewall/rules", Some(serde_json::json!({
                    "port": port as u16,
                    "proto": "tcp",
                    "action": "deny",
                    "from": null
                }))).await;
                tracing::info!("Auto-firewall: blocked external access to port {port} for {}", domain);
            }

            tracing::info!("Site created: {} ({})", domain, runtime);
            let ip = crate::routes::client_ip(&headers);
            activity::log_activity(
                &state.db, claims.sub, &claims.email, "site.create",
                Some("site"), Some(&domain), Some(runtime), ip.as_deref(),
                claims.key_id,
            ).await;

            // Panel notification
            notifications::notify_panel(&state.db, Some(claims.sub), &format!("Site created: {}", domain), &format!("New {} site is now active", runtime), "info", "site", Some(&format!("/sites/{}", site.id))).await;

            fire_event(&state.db, "site.created", serde_json::json!({
                "site_id": site.id, "domain": site.domain, "runtime": site.runtime,
            }));

            // Reseller site counter already incremented atomically by the reserve above.

            // NOTE: Auto-monitor creation disabled — on fresh installs without DNS
            // configured, auto-created monitors immediately show "down" which confuses
            // new users. Users can create monitors manually when ready.
            // See: https://github.com/ovexro/dockpanel/issues/XX

            // Configure backup schedule only if user explicitly opted in
            if body.enable_backup_schedule == Some(true) {
                let backup_db = state.db.clone();
                let backup_site_id = site.id;
                let schedule_cron = match body.backup_frequency.as_deref() {
                    Some("hourly") => "0 * * * *".to_string(),
                    Some("weekly") => "0 3 * * 0".to_string(),
                    Some("monthly") => "0 3 1 * *".to_string(),
                    _ => "0 3 * * *".to_string(), // daily 3 AM
                };
                let retention = body.backup_retention.unwrap_or(7).clamp(1, 100);
                tokio::spawn(async move {
                    let _ = sqlx::query(
                        "INSERT INTO backup_schedules (site_id, schedule, retention_count, enabled) \
                         VALUES ($1, $2, $3, true) ON CONFLICT (site_id) DO UPDATE SET schedule = $2, retention_count = $3, enabled = true"
                    )
                    .bind(backup_site_id)
                    .bind(schedule_cron)
                    .bind(retention)
                    .execute(&backup_db)
                    .await;
                    tracing::info!("Scheduled backup configured for site {}", backup_site_id);
                });
            }

            // GAP 6: Auto-create secrets vault for the site.
            //
            // Created INLINE (not in a spawned task) so its id is available to the
            // CMS installer below. Until v2.28.0 this was fire-and-forget, and the
            // CMS task raced it — which is part of why the auto-generated admin
            // password was never stored anywhere and the vault sat empty (F3).
            let site_vault_id: Option<Uuid> = sqlx::query_scalar(
                "INSERT INTO secret_vaults (user_id, name, description, site_id) \
                 VALUES ($1, $2, $3, $4) RETURNING id"
            )
            .bind(claims.sub)
            .bind(format!("{} secrets", domain))
            .bind(format!("Auto-created vault for {}", domain))
            .bind(site.id)
            .fetch_optional(&state.db)
            .await
            .unwrap_or_else(|e| {
                tracing::warn!("Auto-vault: could not create vault for {}: {e}", domain);
                None
            });
            if site_vault_id.is_some() {
                tracing::info!("Auto-vault: created for {}", domain);
            }

            // GAP 15: Auto-create paused uptime monitor (activates after SSL provisioning)
            {
                let mon_db = state.db.clone();
                let mon_site_id = site.id;
                let mon_user_id = claims.sub;
                let mon_domain = domain.clone();
                tokio::spawn(async move {
                    let url = format!("https://{mon_domain}");
                    let _ = sqlx::query(
                        "INSERT INTO monitors (user_id, site_id, url, name, check_interval, status, enabled, monitor_type) \
                         VALUES ($1, $2, $3, $4, 60, 'pending', FALSE, 'http') ON CONFLICT DO NOTHING"
                    )
                    .bind(mon_user_id).bind(mon_site_id)
                    .bind(&url).bind(&mon_domain)
                    .execute(&mon_db).await;
                    tracing::info!("Auto-monitor: created (paused) for {mon_domain}");
                });
            }

            // GAP 4: Auto-create status page component if status page is enabled
            {
                let sp_db = state.db.clone();
                let _sp_site_id = site.id;
                let sp_user_id = claims.sub;
                let sp_domain = domain.clone();
                tokio::spawn(async move {
                    let enabled: Option<(bool,)> = match sqlx::query_as(
                        "SELECT enabled FROM status_page_config WHERE user_id = $1"
                    ).bind(sp_user_id).fetch_optional(&sp_db).await {
                        Ok(v) => v,
                        Err(e) => {
                            tracing::warn!("DB error checking status page config for auto-component: {e}");
                            None
                        }
                    };

                    if enabled.map(|(e,)| e).unwrap_or(false) {
                        let _ = sqlx::query(
                            "INSERT INTO status_page_components (user_id, name, description, group_name) \
                             VALUES ($1, $2, $3, 'Sites')"
                        )
                        .bind(sp_user_id).bind(&sp_domain)
                        .bind(format!("Auto-created for {sp_domain}"))
                        .execute(&sp_db).await;
                        tracing::info!("Auto-component: created status page component for {sp_domain}");
                    }
                });
            }

            // Auto-DNS: create A record if user has a DNS zone for this domain
            {
                let dns_domain = domain.clone();
                let dns_db = state.db.clone();
                let dns_logs = logs.clone();
                let dns_user_id = claims.sub;
                // The host this site is being created ON. Auto-DNS must publish
                // THIS machine's address, not the panel's — see
                // `helpers::public_ip_for_server`. Here the two agree only on a
                // single-box install; on a fleet the record used to point every
                // member's site at the panel, which made the site unreachable at
                // the very name the form had just claimed for it.
                let dns_server_id = server_id;
                tokio::spawn(async move {
                    // Extract parent domain
                    let parts: Vec<&str> = dns_domain.splitn(3, '.').collect();
                    let parent = if parts.len() >= 3 {
                        format!("{}.{}", parts[parts.len() - 2], parts[parts.len() - 1])
                    } else {
                        dns_domain.clone()
                    };

                    let zone: Option<(String, Option<String>, Option<String>, Option<String>)> = match sqlx::query_as(
                        "SELECT provider, cf_zone_id, cf_api_token, cf_api_email FROM dns_zones WHERE domain = $1 AND user_id = $2"
                    ).bind(&parent).bind(dns_user_id).fetch_optional(&dns_db).await {
                        Ok(v) => v,
                        Err(e) => {
                            tracing::warn!("DB error fetching DNS zone for auto-DNS on site create: {e}");
                            None
                        }
                    };

                    if let Some((provider, cf_zone_id, cf_api_token, cf_api_email)) = zone {
                        let Some(server_ip) =
                            crate::helpers::public_ip_for_server(&dns_db, Some(dns_server_id)).await
                        else {
                            // Refusing is the whole point: an A record naming the
                            // wrong machine is worse than no record, because it
                            // resolves and answers.
                            emit_step(&dns_logs, site_id, "dns", "Creating DNS record", "failed", Some("could not determine this server's public address".to_string()));
                            return;
                        };

                        if provider == "cloudflare" {
                            if let (Some(zid), Some(tok)) = (cf_zone_id, cf_api_token) {
                                let client = crate::helpers::http_client();
                                let headers = crate::helpers::cf_headers(&tok, cf_api_email.as_deref());
                                let _ = client.post(&format!("https://api.cloudflare.com/client/v4/zones/{zid}/dns_records"))
                                    .headers(headers)
                                    .json(&serde_json::json!({"type":"A","name":dns_domain,"content":server_ip,"proxied":true,"ttl":1}))
                                    .send().await;
                                tracing::info!("Auto-DNS: created A record {dns_domain} → {server_ip}");
                                emit_step(&dns_logs, site_id, "dns", "Creating DNS record", "done", None);
                            }
                        } else if provider == "powerdns" {
                            let pdns: Vec<(String, String)> = sqlx::query_as(
                                "SELECT key, value FROM settings WHERE key IN ('pdns_api_url', 'pdns_api_key')"
                            ).fetch_all(&dns_db).await.unwrap_or_default();
                            let purl = pdns.iter().find(|(k,_)| k == "pdns_api_url").map(|(_,v)| v.clone());
                            let pkey_enc = pdns.iter().find(|(k,_)| k == "pdns_api_key").map(|(_,v)| v.clone());
                            if let (Some(url), Some(key_enc)) = (purl, pkey_enc) {
                                let key = crate::services::secrets_crypto::decrypt_credential_from_env(&key_enc);
                                let zfqdn = if parent.ends_with('.') { parent.clone() } else { format!("{parent}.") };
                                let _ = crate::helpers::http_client()
                                    .patch(&format!("{url}/api/v1/servers/localhost/zones/{zfqdn}"))
                                    .header("X-API-Key", &key)
                                    .json(&serde_json::json!({"rrsets":[{"name":format!("{dns_domain}."),"type":"A","ttl":300,"changetype":"REPLACE","records":[{"content":server_ip,"disabled":false}]}]}))
                                    .send().await;
                                tracing::info!("Auto-DNS (PowerDNS): created A record {dns_domain} → {server_ip}");
                                emit_step(&dns_logs, site_id, "dns", "Creating DNS record", "done", None);
                            }
                        }
                    }
                });
            }

            // Decided up front because the SSL task's outcome channel below has to
            // be handed to whichever branch owns the terminal step.
            let cms_type = body.cms.as_deref().unwrap_or("");
            let needs_db = matches!(cms_type, "wordpress" | "laravel" | "drupal" | "joomla" | "codeigniter");
            let needs_install = matches!(cms_type, "wordpress" | "laravel" | "drupal" | "joomla" | "symfony" | "codeigniter");

            // Auto-SSL: try to provision Let's Encrypt cert in background.
            //
            // Resolve the ACME contact BEFORE spawning. A contact address in a
            // reserved TLD (the operator registered the panel as e.g.
            // admin@box.test) makes Let's Encrypt refuse the account, so every
            // order fails — and before s253 that failed four times in total
            // silence: nothing in the UI, nothing in journalctl, then a permanent
            // give-up. Resolving here lets the real reason become a visible step.
            let acme_contact =
                crate::routes::ssl::resolve_acme_contact(&state.db, &claims.email).await;
            let ssl_agent = agent.clone();
            let ssl_db = state.db.clone();
            let ssl_domain = domain.clone();
            let ssl_email = match acme_contact {
                Ok(addr) => addr,
                Err(reason) => {
                    tracing::warn!("Auto-SSL skipped for {}: {reason}", domain);
                    emit_step(&logs, site_id, "ssl", "SSL certificate", "error", Some(reason));
                    String::new()
                }
            };
            let ssl_runtime = runtime.to_string();
            // Version carrier, not a literal path — see the comment on the create-site call site.
            let ssl_php_socket = body.php_version.as_ref().map(|v| format!("unix:/run/php/php{v}-fpm.sock"));
            let ssl_proxy_port = effective_proxy_port;
            let ssl_php_preset = body.php_preset.clone();
            let ssl_root_path: Option<String> = None; // default root
            let ssl_logs = logs.clone();
            // Lets the terminal step below report what actually happened instead
            // of asserting success on a timer (s252 F2).
            let (ssl_tx, ssl_rx) = tokio::sync::oneshot::channel::<bool>();
            let mut ssl_tx = Some(ssl_tx);
            tokio::spawn(async move {
                // Empty means the contact could not be resolved above; the reason
                // has already been emitted as a step, so don't burn four retries
                // against an order the CA is certain to refuse.
                if ssl_email.is_empty() {
                    if let Some(tx) = ssl_tx.take() {
                        let _ = tx.send(false);
                    }
                    return;
                }
                // Retry SSL with backoff: 3s, 30s, 2m, 5m
                let delays = [3u64, 30, 120, 300];
                for (i, delay) in delays.iter().enumerate() {
                    tokio::time::sleep(Duration::from_secs(*delay)).await;
                    emit_step(&ssl_logs, site_id, "ssl", "Provisioning SSL certificate", "in_progress", None);
                    let mut ssl_body = serde_json::json!({
                        "email": ssl_email,
                        "runtime": ssl_runtime,
                        "php_socket": ssl_php_socket,
                        "proxy_port": ssl_proxy_port,
                    });
                    if let Some(ref preset) = ssl_php_preset {
                        ssl_body["php_preset"] = serde_json::json!(preset);
                    }
                    if let Some(ref root) = ssl_root_path {
                        ssl_body["root"] = serde_json::json!(root);
                    }
                    match ssl_agent.post(&format!("/ssl/provision/{ssl_domain}"), Some(ssl_body)).await {
                        Ok(result) => {
                            tracing::info!("Auto-SSL provisioned for {ssl_domain} (attempt {})", i + 1);
                            emit_step(&ssl_logs, site_id, "ssl", "Provisioning SSL certificate", "done", None);

                            // Parse cert details from agent response
                            let ssl_expiry = result
                                .get("expiry")
                                .and_then(|v| v.as_str())
                                .and_then(crate::helpers::parse_agent_cert_expiry);
                            let cert_path = result.get("cert_path").and_then(|v| v.as_str()).unwrap_or("").to_string();
                            let key_path = result.get("key_path").and_then(|v| v.as_str()).unwrap_or("").to_string();

                            // Update site DB record with SSL status.
                            //
                            // ⚠ This statement recorded FOUR columns while the two
                            // deliberate issuance doors record their provenance too, so a
                            // site whose certificate arrived automatically at creation
                            // carried a NULL profile that the cooldown and margin helpers
                            // then read. The set-comparison pin (ssl-controls C1/C3) exists
                            // to keep this path and the upload path in step, and it could
                            // not see the gap because it compares this statement against
                            // the upload, not against the doors in `routes/ssl.rs`.
                            //
                            // This door is always HTTP-01 (`/ssl/provision/{domain}`,
                            // one identifier), so the subject is the site's own domain and
                            // it is never a wildcard.
                            let _ = sqlx::query(
                                "UPDATE sites SET ssl_enabled = true, ssl_cert_path = $1, ssl_key_path = $2, \
                                 ssl_expiry = $3, ssl_profile = NULL, \
                                 ssl_challenge = 'http-01', ssl_cert_subject = $5, ssl_wildcard = FALSE, \
                                 ssl_dns_zone_id = NULL, updated_at = NOW() WHERE id = $4"
                            )
                            .bind(&cert_path)
                            .bind(&key_path)
                            .bind(ssl_expiry)
                            .bind(site_id)
                            .bind(&ssl_domain)
                            .execute(&ssl_db)
                            .await;

                            // Rebuild the full vhost AFTER updating the database record with ssl_enabled = true.
                            // The body above carries the runtime, the root and the
                            // PHP socket, but NOT the per-site limits or the
                            // hardening fields — and the agent re-renders the whole
                            // vhost from it. This task retries with delays, so a
                            // limit the operator sets between creation and a later
                            // attempt is published and then silently dropped.
                            // Cheaper to put the row back than to keep this body in
                            // step with every column `build_nginx_body` renders.
                            // Calling this after updating the DB ensures build_nginx_body
                            // sees ssl_enabled = true and renders the HTTPS virtual host.
                            crate::routes::ssl::rebuild_vhost_for_site(&ssl_db, &ssl_agent, site_id).await;

                            // Activate paused monitors now that SSL is working
                            let _ = sqlx::query(
                                "UPDATE monitors SET enabled = TRUE WHERE site_id = $1 AND enabled = FALSE AND status = 'pending'"
                            )
                            .bind(site_id)
                            .execute(&ssl_db)
                            .await;

                            if let Some(tx) = ssl_tx.take() {
                                let _ = tx.send(true);
                            }
                            return; // Success, stop retrying
                        }
                        Err(e) => {
                            if i == delays.len() - 1 {
                                // Last attempt failed. Say WHY — this used to read
                                // "Skipped", which described neither the four
                                // attempts that had just happened nor their cause.
                                tracing::info!("Auto-SSL failed for {ssl_domain} after {} attempts: {e}", i + 1);
                                emit_step(&ssl_logs, site_id, "ssl", "SSL certificate", "error",
                                    Some(format!(
                                        "Could not issue a certificate after {} attempts: {e}. \
                                         The site is served over HTTP; open the site's SSL section to retry.",
                                        i + 1
                                    )));
                                if let Some(tx) = ssl_tx.take() {
                                    let _ = tx.send(false);
                                }
                            } else {
                                tracing::info!("Auto-SSL attempt {} for {ssl_domain} failed, retrying in {}s", i + 1, delays[i + 1]);
                            }
                        }
                    }
                }

                // If no CMS install, this is the final step — emit complete
                // (For WordPress, the WP task emits complete)
            });

            // One-click CMS/framework install
            if needs_install {
                let cms_agent = agent.clone();
                let cms_domain = domain.clone();
                let cms_db = state.db.clone();
                let cms_name = cms_type.to_string();
                let cms_label = match cms_type {
                    "wordpress" => "WordPress",
                    "laravel" => "Laravel",
                    "drupal" => "Drupal",
                    "joomla" => "Joomla",
                    "symfony" => "Symfony",
                    "codeigniter" => "CodeIgniter",
                    _ => cms_type,
                }.to_string();
                let cms_title = body.site_title.clone().unwrap_or_else(|| domain.clone());
                let cms_php_version = body.php_version.clone();
                let cms_email = body.admin_email.clone().unwrap_or_else(|| "admin@example.com".to_string());
                let cms_user = body.admin_user.clone().unwrap_or_else(|| "admin".to_string());
                // Whether WE generated this password decides whether the user has
                // any other copy of it. If they typed one, don't echo it back.
                let cms_pass_generated = body.admin_password.is_none();
                let cms_pass = body.admin_password.clone().unwrap_or_else(|| {
                    use rand::Rng;
                    let mut rng = rand::rng();
                    (0..16).map(|_| rng.sample(rand::distr::Alphanumeric) as char).collect()
                });
                let cms_admin_user = cms_user.clone();
                let cms_vault_id = site_vault_id;
                let cms_logs = logs.clone();
                let cms_jwt_secret = state.config.jwt_secret.clone();

                tokio::spawn(async move {
                    let db_name = cms_domain.replace('.', "_").replace('-', "_");
                    let db_user_name = db_name.clone();
                    let db_password: String = {
                        use rand::Rng;
                        let mut rng = rand::rng();
                        (0..20).map(|_| rng.sample(rand::distr::Alphanumeric) as char).collect()
                    };

                    // 1. Create database (if needed)
                    let mut db_host = String::new();
                    if needs_db {
                        emit_step(&cms_logs, site_id, "database", "Creating MariaDB database", "in_progress", None);

                        let db_result = cms_agent.post("/databases", Some(serde_json::json!({
                            "engine": "mariadb",
                            "name": db_name,
                            "password": db_password,
                        }))).await;

                        let (host, db_port, db_container_id) = match db_result {
                            Ok(resp) => {
                                let port = resp.get("port").and_then(|v| v.as_u64()).unwrap_or(3306) as u16;
                                let cid = resp.get("container_id").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                emit_step(&cms_logs, site_id, "database", "Creating MariaDB database", "done", None);
                                (format!("127.0.0.1:{port}"), port as i32, cid)
                            }
                            Err(e) => {
                                tracing::error!("{cms_label} DB creation failed for {cms_domain}: {e}");
                                emit_step(&cms_logs, site_id, "database", "Creating MariaDB database", "error",
                                    Some(format!("Database creation failed: {e}")));
                                emit_step(&cms_logs, site_id, "complete", "Provisioning failed", "error", None);
                                tokio::time::sleep(Duration::from_secs(30)).await;
                                cms_logs.lock().unwrap_or_else(|e| e.into_inner()).remove(&site_id);
                                return;
                            }
                        };
                        db_host = host;

                        let encrypted_db_password = crate::services::secrets_crypto::encrypt_credential(&db_password, &cms_jwt_secret)
                            .unwrap_or_else(|_| db_password.clone());
                        // The site id is already in hand — this used to resolve it
                        // again from the domain, and `sites.domain` is unique only
                        // per server (`idx_sites_domain_server`). On a fleet holding
                        // the same domain twice the subquery could attach this
                        // database — credentials included — to the OTHER host's site
                        // row, i.e. to a different owner's account. If it matched no
                        // row at all the NOT NULL insert simply failed into the
                        // `let _`, leaving a running container with no row: an
                        // orphan the retention sweep can never see.
                        let _ = sqlx::query(
                            "INSERT INTO databases (site_id, engine, name, db_user, db_password_enc, container_id, port) \
                             VALUES ($1, 'mariadb', $2, $3, $4, $5, $6) \
                             ON CONFLICT DO NOTHING",
                        )
                        .bind(site_id)
                        .bind(&db_name)
                        .bind(&db_user_name)
                        .bind(&encrypted_db_password)
                        .bind(&db_container_id)
                        .bind(db_port)
                        .execute(&cms_db)
                        .await;

                        emit_step(&cms_logs, site_id, "db_init", "Waiting for database engine", "in_progress", None);
                        // Wait on the target agent host (works for both local and remote fleet servers,
                        // and does not require a `php` binary inside the panel backend container).
                        match cms_agent
                            .post(
                                "/databases/wait-ready",
                                Some(serde_json::json!({
                                    "container_id": db_container_id,
                                    "db_name": db_name,
                                    "db_user": db_user_name,
                                    "db_pass": db_password,
                                    "port": db_port,
                                    "timeout_secs": 40,
                                })),
                            )
                            .await
                        {
                            Ok(_) => {
                                emit_step(&cms_logs, site_id, "db_init", "Database engine ready", "done", None);
                            }
                            Err(e) => {
                                tracing::warn!("Database readiness probe failed for {cms_domain}: {e}");
                                emit_step(
                                    &cms_logs,
                                    site_id,
                                    "db_init",
                                    "Database engine readiness check timed out — continuing install",
                                    "done",
                                    None,
                                );
                            }
                        }
                    }

                    // 2. Install CMS/framework
                    let mut install_ok = true;
                    emit_step(&cms_logs, site_id, "install", &format!("Installing {cms_label}"), "in_progress", None);

                    // Install at the scheme the site can actually serve RIGHT NOW.
                    //
                    // Auto-SSL is still running in a task beside this one and may
                    // yet fail — DNS not pointed at the box is the ordinary first
                    // site. Committing WordPress to the secure URL regardless used
                    // to leave it 302ing to a scheme with no certificate, i.e.
                    // dead on both, while the panel called it active. Plain HTTP
                    // always works; the promotion below moves it across the moment
                    // there is a certificate to move it to.
                    let cms_ver = body.cms_version.clone();
                    let install_result = if cms_name == "wordpress" {
                        cms_agent.post(&format!("/wordpress/{cms_domain}/install"), Some(serde_json::json!({
                            "url": format!("http://{cms_domain}"),
                            "title": cms_title,
                            "admin_user": cms_user,
                            "admin_pass": cms_pass,
                            "admin_email": cms_email,
                            "db_name": db_name,
                            "db_user": db_user_name,
                            "db_pass": db_password,
                            "db_host": db_host,
                        }))).await
                    } else {
                        cms_agent.post(&format!("/cms/{cms_domain}/install"), Some(serde_json::json!({
                            "cms": cms_name,
                            "version": cms_ver,
                            "php_version": cms_php_version,
                            "title": cms_title,
                            "admin_user": cms_user,
                            "admin_pass": cms_pass,
                            "admin_email": cms_email,
                            "db_name": db_name,
                            "db_user": db_user_name,
                            "db_pass": db_password,
                            "db_host": db_host,
                        }))).await
                    };

                    match install_result {
                        Ok(_) => {
                            tracing::info!("{cms_label} installed on {cms_domain}");
                            emit_step(&cms_logs, site_id, "install", &format!("Installing {cms_label}"), "done", None);

                            // Take custody of the credentials we just generated.
                            // The form says "Auto-generated if blank", so a user who
                            // takes that at its word has no other copy — before
                            // v2.28.0 the password went to wp-cli and nowhere else,
                            // locking them out of the site they had just made.
                            if let Some(vault_id) = cms_vault_id {
                                let stored_pass = store_site_secret(
                                    &cms_db, &cms_jwt_secret, vault_id,
                                    &format!("{cms_name}_admin_password"),
                                    &cms_pass,
                                    &format!("{cms_label} admin password for {cms_domain}"),
                                ).await;
                                store_site_secret(
                                    &cms_db, &cms_jwt_secret, vault_id,
                                    &format!("{cms_name}_admin_user"),
                                    &cms_admin_user,
                                    &format!("{cms_label} admin username for {cms_domain}"),
                                ).await;
                                if needs_db {
                                    store_site_secret(
                                        &cms_db, &cms_jwt_secret, vault_id,
                                        "database_password", &db_password,
                                        &format!("Database password for {db_name}"),
                                    ).await;
                                }

                                // Reveal a password we generated exactly once, at
                                // the moment it is created. It is also in the vault,
                                // so this is convenience, not the system of record —
                                // and the provisioning stream is owner-scoped
                                // (provision_log checks user_id).
                                if stored_pass && cms_pass_generated {
                                    emit_step(
                                        &cms_logs, site_id, "credentials",
                                        &format!("{cms_label} admin credentials"), "done",
                                        Some(format!(
                                            "Username {cms_admin_user} · password {cms_pass} — \
                                             saved to the \"{cms_domain} secrets\" vault. \
                                             Copy it now; this is the only time it is shown here."
                                        )),
                                    );
                                } else if stored_pass {
                                    emit_step(
                                        &cms_logs, site_id, "credentials",
                                        &format!("{cms_label} admin credentials"), "done",
                                        Some(format!(
                                            "Saved to the \"{cms_domain} secrets\" vault."
                                        )),
                                    );
                                } else {
                                    emit_step(
                                        &cms_logs, site_id, "credentials",
                                        &format!("{cms_label} admin credentials"), "error",
                                        Some("Could not be saved to the site vault — \
                                              reset the admin password from the site's tools.".into()),
                                    );
                                }
                            }

                            // Auto-create WordPress system cron and sync it to the server's crontab
                            if cms_name == "wordpress" {
                                let cron_db = cms_db.clone();
                                let cron_agent = cms_agent.clone();
                                let cron_domain = cms_domain.clone();
                                let cron_site_id = site_id;
                                tokio::spawn(async move {
                                    // No `> /dev/null 2>&1`: the agent's cron
                                    // filter blocks "> /dev/", and this row is
                                    // INSERTed straight into the database
                                    // without passing through that filter — so
                                    // the product was writing a job its own
                                    // guard rejects, and every later cron sync
                                    // failed for the whole box. cron discards
                                    // output on its own when MAILTO is empty;
                                    // the redirect bought nothing.
                                    let command = format!("cd /var/www/{cron_domain}/public && php wp-cron.php");
                                    let inserted = sqlx::query(
                                        "INSERT INTO crons (site_id, label, command, schedule, enabled) \
                                         VALUES ($1, 'WordPress Cron', $2, '*/15 * * * *', true)"
                                    )
                                    .bind(cron_site_id)
                                    .bind(&command)
                                    .execute(&cron_db)
                                    .await;
                                    if inserted.is_ok() {
                                        if let Err(e) = crate::routes::crons::sync_crons_for_site(&cron_db, &cron_agent, cron_site_id).await {
                                            tracing::warn!("Auto-cron: inserted WordPress cron for {cron_domain} but crontab sync failed: {:?}", e);
                                        } else {
                                            tracing::info!("Auto-cron: created and synced WordPress cron for {cron_domain}");
                                        }
                                    }
                                });
                            }
                        }
                        Err(e) => {
                            tracing::error!("{cms_label} install failed for {cms_domain}: {e}");
                            install_ok = false;
                            emit_step(&cms_logs, site_id, "install", &format!("Installing {cms_label}"), "error",
                                Some(format!("{cms_label} install failed: {e}")));
                        }
                    }

                    // The terminal step must report what happened. It used to say
                    // "Site ready / done" unconditionally — including for an
                    // install that had just failed on the line above (s252 F2).
                    //
                    // It also has to account for SSL, which is the half of F2 that
                    // bites most often: the CMS installs fine, auto-SSL doesn't, and
                    // "Site ready" over a site with no HTTPS is the same false claim
                    // in a different costume. Bounded wait — the site is genuinely
                    // usable meanwhile, so past the bound we say HTTPS is still in
                    // progress rather than guessing either way.
                    let ssl_outcome = tokio::time::timeout(Duration::from_secs(45), ssl_rx).await;
                    if install_ok {
                        match ssl_outcome {
                            Ok(Ok(true)) => {
                                // The certificate can land while the install is
                                // still running, and at that moment there is no
                                // WordPress whose URL the agent could move. Ask
                                // again now that there is; it is a no-op if the
                                // agent already did it during provisioning.
                                let promoted = if cms_name == "wordpress" {
                                    cms_agent
                                        .post(&format!("/wordpress/{cms_domain}/promote-https"), None)
                                        .await
                                        .map_err(|e| e.to_string())
                                } else {
                                    Ok(serde_json::Value::Null)
                                };
                                match promoted {
                                    Ok(_) => {
                                        emit_step(&cms_logs, site_id, "complete", "Site ready", "done", None);
                                    }
                                    // HTTPS is live and nginx redirects to it, but
                                    // the site's own links still say HTTP. Saying
                                    // "ready" here would be the same false claim
                                    // this step was rebuilt to stop making.
                                    Err(e) => {
                                        tracing::warn!(
                                            "Canonical URL promotion failed for {cms_domain}: {e}"
                                        );
                                        emit_step(
                                            &cms_logs, site_id, "complete",
                                            &format!("{cms_label} installed — HTTPS live, site still set to HTTP"),
                                            "error",
                                            Some(format!(
                                                "The certificate is installed, but the site's address \
                                                 could not be switched to HTTPS: {e}. Update the site \
                                                 address in {cms_label} settings."
                                            )),
                                        );
                                    }
                                }
                            }
                            Ok(Ok(false)) => {
                                emit_step(
                                    &cms_logs, site_id, "complete",
                                    &format!("{cms_label} installed — HTTPS not configured"), "error",
                                    Some("The site is served over HTTP. See the SSL step above for \
                                          the reason, and retry from the site's SSL section.".into()),
                                );
                            }
                            _ => {
                                emit_step(
                                    &cms_logs, site_id, "complete",
                                    &format!("{cms_label} installed — HTTPS still in progress"), "done",
                                    Some("DockPanel is still trying to issue a certificate. \
                                          The site's SSL section shows the result.".into()),
                                );
                            }
                        }
                    } else {
                        emit_step(
                            &cms_logs, site_id, "complete",
                            &format!("Site created — {cms_label} install failed"), "error",
                            Some("The site and its database exist, but the application was not \
                                  installed. See the failed step above.".into()),
                        );
                    }
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    cms_logs.lock().unwrap_or_else(|e| e.into_inner()).remove(&site_id);
                });
            } else {
                // Non-CMS site: the terminal step reports the SSL outcome rather
                // than assuming it. This used to sleep a flat 12s and declare
                // "Site ready / done" — while Auto-SSL was still retrying at 30s,
                // 120s and 300s behind that success claim, and often never
                // succeeded at all (s252 F2).
                let final_logs = logs.clone();
                tokio::spawn(async move {
                    // Bound the wait: the full retry ladder runs ~7.5 minutes and
                    // nobody should watch a spinner that long for a site which is
                    // already serving. Past the bound we say HTTPS is still in
                    // progress, which is true, rather than that it is done.
                    match tokio::time::timeout(Duration::from_secs(75), ssl_rx).await {
                        Ok(Ok(true)) => {
                            emit_step(&final_logs, site_id, "complete", "Site ready", "done", None);
                        }
                        Ok(Ok(false)) => {
                            emit_step(
                                &final_logs, site_id, "complete",
                                "Site created — HTTPS not configured", "error",
                                Some("The site is served over HTTP. Open the site's SSL section \
                                      for the reason and to retry.".into()),
                            );
                        }
                        // Sender dropped, or we ran out of patience: SSL is still
                        // in flight or its task went away. Either way, unknown.
                        _ => {
                            emit_step(
                                &final_logs, site_id, "complete",
                                "Site created — HTTPS still in progress", "done",
                                Some("DockPanel is still trying to issue a certificate. \
                                      The site's SSL section shows the result.".into()),
                            );
                        }
                    }
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    final_logs.lock().unwrap_or_else(|e| e.into_inner()).remove(&site_id);
                });
            }

            invalidate_disk_usage_cache(&state.disk_usage_cache, server_id);
            Ok((StatusCode::CREATED, Json(updated)))
        }
        Err(e) => {
            // Agent call failed — roll back the transaction (INSERT is undone)
            tracing::error!("Agent error creating site {}: {e}", domain);

            crate::services::system_log::log_event(
                &state.db,
                "error",
                "api",
                &format!("Site creation failed: {}", domain),
                Some(&e.to_string()),
            ).await;

            // tx is dropped here, automatically rolling back the INSERT
            drop(tx);
            // Release the reseller quota slot reserved just before the agent call.
            if site_slot_reserved {
                release_reseller_site_slot(&state, claims.sub).await;
            }

            emit_step(&logs, site_id, "nginx", "Configuring web server", "error",
                Some(format!("Agent error: {e}")));
            emit_step(&logs, site_id, "complete", "Provisioning failed", "error", None);

            // Clean up provision log after delay
            let cleanup_logs = logs.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(30)).await;
                cleanup_logs.lock().unwrap_or_else(|e| e.into_inner()).remove(&site_id);
            });

            Err(agent_error("Site configuration", e))
        }
    }
}

/// GET /api/sites/{id}/provision-log — SSE stream of provisioning steps.
pub async fn provision_log(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Sse<impl futures::Stream<Item = Result<Event, axum::BoxError>>>, ApiError> {
    // Verify ownership
    let exists: Option<(Uuid,)> = sqlx::query_as(
        &format!("SELECT s.id FROM sites s WHERE {}", crate::helpers::SITE_CALLER_PREDICATE)
    )
    .bind(id).bind(claims.sub)
    .fetch_optional(&state.db).await
    .map_err(|e| internal_error("provision log", e))?;

    if exists.is_none() {
        return Err(err(StatusCode::NOT_FOUND, "Site not found"));
    }

    // The `sites` row check above is kept as well as the per-key owner check
    // below: this is the one stream that deliberately carries a credential, and
    // it is worth two independent reasons to refuse rather than one.
    let (snapshot, rx) = crate::helpers::open_provision_log(
        &state.provision_logs,
        &state.deploy_owners,
        id,
        claims.sub,
        "No active provisioning for this site",
    )?;

    // First yield snapshot events, then stream live updates
    let snapshot_stream = futures::stream::iter(
        snapshot.into_iter().map(|step| {
            let data = serde_json::to_string(&step).unwrap_or_default();
            Ok(Event::default().data(data))
        })
    );

    let live_stream = BroadcastStream::new(rx)
        .filter_map(|result| async {
            match result {
                Ok(step) => {
                    let data = serde_json::to_string(&step).ok()?;
                    Some(Ok(Event::default().data(data)))
                }
                Err(_) => None,
            }
        });

    // The underlying channel closes (and this stream ends) once the job
    // finishes and its map entry is dropped — but a job in progress at
    // shutdown time can still run well past the graceful-drain window, so
    // race it against the panel's own shutdown signal too.
    let stream = snapshot_stream
        .chain(live_stream)
        .take_until(crate::helpers::shutdown_signal_fut(&state));

    Ok(Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("ping"),
    ))
}

#[derive(serde::Serialize)]
pub struct SiteWithWordPress {
    #[serde(flatten)]
    pub site: Site,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_wordpress: Option<bool>,
}

const WP_DETECT_CACHE_TTL: Duration = Duration::from_secs(60);

fn check_preset_or_cached_wp(
    cache: &Arc<Mutex<crate::WpDetectCache>>,
    site: &Site,
) -> Option<Option<bool>> {
    if site.php_preset.as_deref() == Some("wordpress") {
        return Some(Some(true));
    }
    if site.runtime != "php" {
        return Some(Some(false));
    }
    let server_id = site.server_id?;
    let clean_domain = site.domain.trim().to_ascii_lowercase();
    if clean_domain.is_empty() {
        return Some(None);
    }
    let cache_key = (server_id, clean_domain);
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((ts, cached)) = guard.entries.get(&cache_key) {
        if ts.elapsed() < WP_DETECT_CACHE_TTL {
            return Some(Some(*cached));
        }
        guard.entries.remove(&cache_key);
    }
    None
}

async fn resolve_site_is_wordpress_with_agent(
    cache: &Arc<Mutex<crate::WpDetectCache>>,
    site: &Site,
    agent: Option<crate::services::agent::AgentHandle>,
) -> Option<bool> {
    if let Some(resolved) = check_preset_or_cached_wp(cache, site) {
        return resolved;
    }
    let server_id = site.server_id?;
    let clean_domain = site.domain.trim().to_ascii_lowercase();
    let cache_key = (server_id, clean_domain.clone());

    let agent = agent?;
    let resp = tokio::time::timeout(
        Duration::from_secs(3),
        agent.post(
            "/wordpress/sites/batch",
            Some(serde_json::json!({ "domains": [&site.domain] })),
        ),
    )
    .await
    .ok()?
    .ok()?;

    let items = resp
        .as_array()
        .or_else(|| resp.get("sites").and_then(|v| v.as_array()))?;

    let installed = items
        .iter()
        .find(|entry| {
            entry
                .get("domain")
                .and_then(|v| v.as_str())
                .is_some_and(|d| d.trim().eq_ignore_ascii_case(&clean_domain))
        })
        .and_then(|entry| entry.get("installed").and_then(|v| v.as_bool()))
        .unwrap_or(false);

    {
        let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if guard.entries.len() >= 512 {
            guard
                .entries
                .retain(|_, (ts, _)| ts.elapsed() < WP_DETECT_CACHE_TTL);
        }
        guard
            .entries
            .insert(cache_key, (Instant::now(), installed));
    }
    Some(installed)
}

/// GET /api/sites/{id} — Get site details.
pub async fn get_one(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<SiteWithWordPress>, ApiError> {
    // The two arms of [`crate::helpers::site_domain_for_caller`], for the whole
    // row rather than the domain. This is the read the site's own page makes, so
    // it is what decides whether an administrator can open a site at all — and
    // until now it could not, which left the operator who had just handed a site
    // to a client with a page that answered 404 and a control that lived only on
    // it (#51).
    let site: Site = sqlx::query_as(&SITE_FOR_CALLER_ALL)
        .bind(id)
        .bind(claims.sub)
        .fetch_optional(&state.db)
    .await
    .map_err(|e| internal_error("get_one sites", e))?
    .ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;

    let is_wordpress = match check_preset_or_cached_wp(&state.wp_detect_cache, &site) {
        Some(resolved) => resolved,
        None => {
            let agent_opt = match site.server_id {
                Some(sid) => state.agents.for_server(sid).await.ok(),
                None => None,
            };
            resolve_site_is_wordpress_with_agent(&state.wp_detect_cache, &site, agent_opt).await
        }
    };

    Ok(Json(SiteWithWordPress { site, is_wordpress }))
}

/// PHP versions this panel will accept from a client.
///
/// One list for both handlers below, where there were two identical literals.
/// It is still a second copy of the agent's own `ALLOWED_VERSIONS`, and
/// deliberately so — this side has to reject a bad version before it spawns
/// anything, and cannot ask an agent that may be a release behind. The
/// frontend no longer carries a third and fourth copy: both pickers read the
/// live list from `GET /api/php/versions`, which is the agent's answer for the
/// server the site actually runs on.
/// Baseline PHP versions documented/pinned by the panel (`const PHP_VERSIONS`
/// retained as the baseline suggestion set while format validation below admits
/// any canonical `major.minor` release such as `8.6` or `9.0` dynamically).
#[allow(dead_code)]
const PHP_VERSIONS: &[&str] = &["8.1", "8.2", "8.3", "8.4", "8.5"];

/// Canonical PHP `major.minor` validator (`7..=99`, `0..=99`, no leading zeros).
pub(crate) fn is_valid_php_version(v: &str) -> bool {
    let v = v.trim();
    let Some((maj_s, min_s)) = v.split_once('.') else {
        return false;
    };
    if maj_s.is_empty()
        || min_s.is_empty()
        || !maj_s.bytes().all(|b| b.is_ascii_digit())
        || !min_s.bytes().all(|b| b.is_ascii_digit())
        || (maj_s.len() > 1 && maj_s.starts_with('0'))
        || (min_s.len() > 1 && min_s.starts_with('0'))
    {
        return false;
    }
    match (maj_s.parse::<u32>(), min_s.parse::<u32>()) {
        (Ok(maj), Ok(min)) => (7..=99).contains(&maj) && min <= 99,
        _ => false,
    }
}

/// PUT /api/sites/{id}/php — Switch PHP version for a site.
#[derive(serde::Deserialize)]
pub struct SwitchPhpRequest {
    pub version: String,
}

pub async fn switch_php(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<SwitchPhpRequest>,
) -> Result<Json<Site>, ApiError> {
    let version = body.version.trim();

    if !is_valid_php_version(version) {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Invalid PHP version (expected major.minor e.g. 8.3)",
        ));
    }

    let site: Site = sqlx::query_as(
        SITE_FOR_CALLER_ALL.as_str(),
    )
    .bind(id)
    .bind(claims.sub)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| internal_error("switch php", e))?
    .ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;
    let agent = crate::helpers::agent_for_site_server(&state, site.server_id, &site.domain).await?;

    if site.runtime != "php" {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "PHP version can only be changed on PHP sites",
        ));
    }

    // Rebuild the FULL vhost from current config with only php_version changed.
    // A hand-rolled partial body would silently drop the site's WAF / CSP /
    // Permissions-Policy / bot-protection on every PHP switch.
    let mut updated_site = site.clone();
    updated_site.php_version = Some(version.to_string());
    let agent_body = build_nginx_body(&updated_site);

    let agent_path = format!("/nginx/sites/{}", site.domain);
    agent
        .put(&agent_path, agent_body)
        .await
        .map_err(|e| agent_error("Nginx update", e))?;

    let updated: Site = sqlx::query_as(
        "UPDATE sites SET php_version = $1, updated_at = NOW() WHERE id = $2 RETURNING *",
    )
    .bind(version)
    .bind(id)
    .fetch_one(&state.db)
    .await
    .map_err(|e| internal_error("switch php", e))?;

    tracing::info!("PHP version switched to {} for {}", version, site.domain);
    activity::log_activity(
        &state.db, claims.sub, &claims.email, "site.php_switch",
        Some("site"), Some(&site.domain), Some(version), None,
        claims.key_id,
    ).await;

    Ok(Json(updated))
}

/// The runtimes this switch will move a site BETWEEN — deliberately only two.
///
/// `proxy`, `node` and `python` are excluded, and not for caution's sake: they
/// are a different shape of change. Each needs a `proxy_port`, node/python
/// additionally need an `app_command` that `create_site` puts through a
/// per-runtime prefix whitelist, and — the part that actually bites — the agent's
/// `document_root_for` (`agent/src/services/nginx.rs:52`) maps those three to the
/// site directory itself while `static` and `php` BOTH map to `{site_dir}/public`.
/// So static⇄php is purely a vhost rebuild, whereas anything involving a proxying
/// runtime is a vhost rebuild PLUS moving the document root out from under files
/// the operator already put there. Issue #99 asked for html→PHP and was answered
/// with exactly this half; the other half is a separate feature, not a longer
/// version of this list.
const SWITCHABLE_RUNTIMES: &[&str] = &["static", "php"];

/// PUT /api/sites/{id}/runtime — Switch a site between the static and PHP runtimes.
#[derive(serde::Deserialize)]
pub struct SwitchRuntimeRequest {
    pub runtime: String,
    /// Required when switching TO php. Ignored when switching to static.
    pub php_version: Option<String>,
}

pub async fn switch_runtime(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<SwitchRuntimeRequest>,
) -> Result<Json<Site>, ApiError> {
    let target = body.runtime.trim();

    if !SWITCHABLE_RUNTIMES.contains(&target) {
        return Err(err(
            StatusCode::BAD_REQUEST,
            &format!(
                "Runtime can only be switched between {}. Changing to or from a proxying \
                 runtime moves the document root and is not supported here.",
                SWITCHABLE_RUNTIMES.join(" and ")
            ),
        ));
    }

    let site: Site = sqlx::query_as(SITE_FOR_CALLER_ALL.as_str())
        .bind(id)
        .bind(claims.sub)
        .fetch_optional(&state.db)
        .await
        .map_err(|e| internal_error("switch runtime", e))?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;
    let agent = crate::helpers::agent_for_site_server(&state, site.server_id, &site.domain).await?;

    if !SWITCHABLE_RUNTIMES.contains(&site.runtime.as_str()) {
        return Err(err(
            StatusCode::BAD_REQUEST,
            &format!(
                "This site runs the '{}' runtime. Only {} sites can be switched.",
                site.runtime,
                SWITCHABLE_RUNTIMES.join(" and ")
            ),
        ));
    }

    if site.runtime == target {
        return Err(err(
            StatusCode::BAD_REQUEST,
            &format!("Site is already running the '{target}' runtime"),
        ));
    }

    // A PHP target needs a version, and it must be stated rather than guessed: a
    // site that was PHP once still carries its old `php_version`, and silently
    // reusing it would switch the operator onto a version they never chose on
    // this trip through the control.
    let php_version = if target == "php" {
        let version = body
            .php_version
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| {
                err(
                    StatusCode::BAD_REQUEST,
                    "php_version is required when switching to the PHP runtime",
                )
            })?;
        if !is_valid_php_version(version) {
            return Err(err(
                StatusCode::BAD_REQUEST,
                "Invalid PHP version (expected major.minor e.g. 8.3)",
            ));
        }
        Some(version.to_string())
    } else {
        None
    };

    // Rebuild the FULL vhost with only the runtime (and its PHP version) changed,
    // for the same reason `switch_php` does: a hand-rolled partial body drops the
    // site's WAF / CSP / Permissions-Policy / bot-protection.
    //
    // The agent side needs no new code. `put_site` already refuses a PHP version
    // the server does not have (with the message that offers to install it),
    // writes the per-site FPM pool, reloads PHP-FPM, and only re-points nginx once
    // the pool socket actually exists — the fail-safe that stops a switch from
    // 502-ing the site, which is the failure the reporter had already hit by hand.
    let mut updated_site = site.clone();
    updated_site.runtime = target.to_string();
    updated_site.php_version = php_version.clone();
    let agent_body = build_nginx_body(&updated_site);

    let agent_path = format!("/nginx/sites/{}", site.domain);
    agent
        .put(&agent_path, agent_body)
        .await
        .map_err(|e| agent_error("Nginx update", e))?;

    // Only after the vhost is actually live. A failed agent write above leaves the
    // row describing what is really being served.
    let updated: Site = sqlx::query_as(
        "UPDATE sites SET runtime = $1, php_version = $2, updated_at = NOW() \
         WHERE id = $3 RETURNING *",
    )
    .bind(target)
    .bind(php_version.as_deref())
    .bind(id)
    .fetch_one(&state.db)
    .await
    .map_err(|e| internal_error("switch runtime", e))?;

    tracing::info!(
        "Runtime switched {} -> {} for {}",
        site.runtime,
        target,
        site.domain
    );
    activity::log_activity(
        &state.db,
        claims.sub,
        &claims.email,
        "site.runtime_switch",
        Some("site"),
        Some(&site.domain),
        Some(&match php_version.as_deref() {
            Some(v) => format!("{} -> {} {}", site.runtime, target, v),
            None => format!("{} -> {}", site.runtime, target),
        }),
        None,
        claims.key_id,
    )
    .await;

    Ok(Json(updated))
}

/// GET /api/php/versions — List available PHP versions (proxy to agent).
pub async fn php_versions(
    State(_state): State<AppState>,
    AuthUser(_claims): AuthUser,
    ServerScope(_server_id, agent): ServerScope,
) -> Result<Json<serde_json::Value>, ApiError> {
    let result = agent
        .get("/php/versions")
        .await
        .map_err(|e| agent_error("Site agent operation", e))?;

    Ok(Json(result))
}

/// POST /api/php/install — Install a PHP version (admin only).
///
/// Accepted, not performed: returns `202 { install_id }` and streams the outcome
/// over the same `/api/services/install/{id}/log` SSE the Services page already
/// uses. Installing a PHP version can mean adding deb.sury.org or a module
/// stream and then unpacking fifteen packages, which is minutes — comfortably
/// past the panel's own 300s `TimeoutLayer`, never mind Cloudflare — so holding
/// the request open could only ever produce a timeout for the installs that
/// needed the most time.
#[derive(serde::Deserialize)]
pub struct InstallPhpRequest {
    pub version: String,
}

pub async fn php_install(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ServerScope(_server_id, agent): ServerScope,
    Json(body): Json<InstallPhpRequest>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    if claims.role != "admin" {
        return Err(err(StatusCode::FORBIDDEN, "Admin only"));
    }

    // Reject here as well as on the agent. The agent is the authority, but this
    // side spawns and answers 202 before it has heard from anything, so an
    // unchecked version would be reported as "started" and only contradicted
    // later, inside a log the caller has to go and read.
    if !is_valid_php_version(&body.version) {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Invalid PHP version (expected major.minor e.g. 8.3)",
        ));
    }

    crate::routes::system::install_service_with_log(
        &state,
        agent,
        claims.sub,
        &claims.email,
        &format!("PHP {}", body.version),
        "/php/install",
        Some(serde_json::json!({ "version": body.version })),
    )
    .await
}

/// POST /api/php/uninstall — Uninstall a specific PHP version (admin only).
///
/// Accepted and logged, like the install: same 202 + `install_id`, same SSE.
pub async fn php_uninstall(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ServerScope(_server_id, agent): ServerScope,
    Json(body): Json<InstallPhpRequest>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    if claims.role != "admin" {
        return Err(err(StatusCode::FORBIDDEN, "Admin only"));
    }

    if !is_valid_php_version(&body.version) {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Invalid PHP version (expected major.minor e.g. 8.3)",
        ));
    }

    // Same inversion the install had, in the other direction: the agent budgets
    // 300s for the purge and its `apt-get autoremove` afterwards, and this side
    // was giving it 60. The purge is not cancelled by that — only the account of
    // it is, which is worse for a destructive operation than for an additive one.
    crate::routes::system::install_service_with_log(
        &state,
        agent,
        claims.sub,
        &claims.email,
        &format!("PHP {} (uninstall)", body.version),
        "/php/uninstall",
        Some(serde_json::json!({ "version": body.version })),
    )
    .await
}

/// PUT /api/sites/{id}/limits — Update per-site resource limits.
#[derive(serde::Deserialize)]
pub struct UpdateLimitsRequest {
    pub rate_limit: Option<i32>,
    pub max_upload_mb: Option<i32>,
    pub php_memory_mb: Option<i32>,
    pub php_max_workers: Option<i32>,
    pub custom_nginx: Option<String>,
    /// NULL = unlimited. Mirrors `rate_limit`'s convention: the settings form
    /// always echoes this back on save, so its absence means "unlimited" the
    /// same way an unset `rate_limit` means "no rate limit" — never "leave
    /// whatever was there".
    pub bandwidth_quota_mb: Option<i32>,
}

pub async fn update_limits(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<UpdateLimitsRequest>,
) -> Result<Json<Site>, ApiError> {
    let site: Site = sqlx::query_as(
        SITE_FOR_CALLER_ALL.as_str(),
    )
    .bind(id)
    .bind(claims.sub)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| internal_error("update limits", e))?
    .ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;
    let agent = crate::helpers::agent_for_site_server(&state, site.server_id, &site.domain).await?;

    if let Some(rl) = body.rate_limit {
        if rl < 1 || rl > 10000 {
            return Err(err(StatusCode::BAD_REQUEST, "Rate limit must be between 1 and 10000"));
        }
    }
    let max_upload = body.max_upload_mb.unwrap_or(site.max_upload_mb);
    if max_upload < 1 || max_upload > 10240 {
        return Err(err(StatusCode::BAD_REQUEST, "Max upload must be between 1 and 10240 MB"));
    }
    let php_memory = body.php_memory_mb.unwrap_or(site.php_memory_mb);
    if php_memory < 32 || php_memory > 4096 {
        return Err(err(StatusCode::BAD_REQUEST, "PHP memory must be between 32 and 4096 MB"));
    }
    let php_workers = body.php_max_workers.unwrap_or(site.php_max_workers);
    if php_workers < 1 || php_workers > 100 {
        return Err(err(StatusCode::BAD_REQUEST, "PHP workers must be between 1 and 100"));
    }

    if let Some(ref custom) = body.custom_nginx {
        if !custom.is_empty() {
            super::is_safe_nginx_config(custom)
                .map_err(|e| err(StatusCode::BAD_REQUEST, e))?;
        }
    }

    if let Some(q) = body.bandwidth_quota_mb
        && q < 1
    {
        return Err(err(StatusCode::BAD_REQUEST, "Bandwidth quota must be at least 1 MB"));
    }

    // A quota edit that lifts a site out of over-quota territory (raised the
    // cap, or removed it) shouldn't leave the site disabled until the
    // traffic_accounting_scheduler's next tick (up to 5 minutes) notices —
    // recover it here, in the same request, when that's now the case.
    let recovering = if site.bandwidth_suspended_at.is_some() {
        match body.bandwidth_quota_mb {
            None => true,
            Some(q) => {
                let year_month = chrono::Utc::now().format("%Y-%m").to_string();
                let used: i64 = sqlx::query_scalar(
                    "SELECT bytes_used FROM site_traffic_usage WHERE site_id = $1 AND year_month = $2",
                )
                .bind(id)
                .bind(&year_month)
                .fetch_optional(&state.db)
                .await
                .ok()
                .flatten()
                .unwrap_or(0);
                used <= (q as i64) * 1024 * 1024
            }
        }
    } else {
        false
    };
    let new_enabled = if recovering { true } else { site.enabled };
    let new_suspended_at: Option<chrono::DateTime<chrono::Utc>> =
        if recovering { None } else { site.bandwidth_suspended_at };

    let custom_nginx = body.custom_nginx.as_deref();
    let updated: Site = sqlx::query_as(
        "UPDATE sites SET rate_limit = $1, max_upload_mb = $2, php_memory_mb = $3, php_max_workers = $4, \
         custom_nginx = $5, bandwidth_quota_mb = $6, enabled = $7, bandwidth_suspended_at = $8, \
         updated_at = NOW() WHERE id = $9 RETURNING *",
    )
    .bind(body.rate_limit)
    .bind(max_upload)
    .bind(php_memory)
    .bind(php_workers)
    .bind(custom_nginx)
    .bind(body.bandwidth_quota_mb)
    .bind(new_enabled)
    .bind(new_suspended_at)
    .bind(id)
    .fetch_one(&state.db)
    .await
    .map_err(|e| internal_error("update limits", e))?;

    // Rebuild the FULL vhost from the post-update site (includes the new limits +
    // custom_nginx AND the site's WAF/CSP/Permissions-Policy/bot-protection that
    // a hand-rolled partial body used to drop).
    let agent_body = build_nginx_body(&updated);

    let agent_path = format!("/nginx/sites/{}", site.domain);
    agent
        .put(&agent_path, agent_body)
        .await
        .map_err(|e| agent_error("Resource limits", e))?;

    if recovering {
        if let Err(e) = agent.post(&format!("/nginx/sites/{}/enable", site.domain), None).await {
            tracing::warn!(
                "Bandwidth quota update: failed to re-enable {} at the agent after lifting suspension: {e}",
                site.domain
            );
        } else {
            activity::log_activity(
                &state.db, claims.sub, &claims.email, "site.bandwidth_suspension_lifted",
                Some("site"), Some(&site.domain), Some("quota raised or removed"), None,
                claims.key_id,
            ).await;
        }
    }

    tracing::info!("Resource limits updated for {}", site.domain);
    activity::log_activity(
        &state.db, claims.sub, &claims.email, "site.limits",
        Some("site"), Some(&site.domain), None, None,
        claims.key_id,
    ).await;

    Ok(Json(updated))
}

/// GET /api/sites/{id}/bandwidth-usage — current-month bytes used against
/// quota, suspension state, and up to 12 months of history for the usage chart.
pub async fn bandwidth_usage(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let site: Site = sqlx::query_as(SITE_FOR_CALLER_ALL.as_str())
        .bind(id)
        .bind(claims.sub)
        .fetch_optional(&state.db)
        .await
        .map_err(|e| internal_error("bandwidth usage", e))?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;

    let year_month = chrono::Utc::now().format("%Y-%m").to_string();
    let used_this_month: i64 = sqlx::query_scalar(
        "SELECT bytes_used FROM site_traffic_usage WHERE site_id = $1 AND year_month = $2",
    )
    .bind(id)
    .bind(&year_month)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| internal_error("bandwidth usage", e))?
    .unwrap_or(0i64);

    let history: Vec<(String, i64)> = sqlx::query_as(
        "SELECT year_month, bytes_used FROM site_traffic_usage WHERE site_id = $1 \
         ORDER BY year_month DESC LIMIT 12",
    )
    .bind(id)
    .fetch_all(&state.db)
    .await
    .map_err(|e| internal_error("bandwidth usage", e))?;

    Ok(Json(serde_json::json!({
        "quota_mb": site.bandwidth_quota_mb,
        "used_bytes_this_month": used_this_month,
        "suspended_at": site.bandwidth_suspended_at,
        "year_month": year_month,
        "history": history.into_iter()
            .map(|(ym, b)| serde_json::json!({ "year_month": ym, "bytes_used": b }))
            .collect::<Vec<_>>(),
    })))
}

/// DELETE /api/sites/{id} — Delete a site and all associated resources.
/// Supports `?keep_files=true` or `?delete_files=false` to unregister from DockPanel
/// while preserving files on disk in `/var/www/{domain}`.
pub async fn remove(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let keep_files = params
        .get("keep_files")
        .map(|v| v == "true" || v == "1")
        .unwrap_or(false)
        || params
            .get("delete_files")
            .map(|v| v == "false" || v == "0")
            .unwrap_or(false);
    let site: Site = sqlx::query_as(
        SITE_FOR_CALLER_ALL.as_str(),
    )
    .bind(id)
    .bind(claims.sub)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| internal_error("remove sites", e))?
    .ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;

    // Every destructive step below names this site by DOMAIN and runs on whichever host
    // this handle points at. Taking the handle from the caller's selection meant a site on
    // a fleet member had its databases, its firewall rule, its Redis index and its webroot
    // aimed at the panel host instead — and the firewall arm is the one step that is not
    // domain-namespaced, so it could match an unrelated rule there. The row names the host.
    let agent =
        crate::helpers::agent_for_site_server(&state, site.server_id, &site.domain).await?;

    // Pre-delete backup: snapshot the site BEFORE anything destructive runs.
    //
    // This used to sit forty lines further down, AFTER `DELETE /nginx/sites/{domain}`
    // — whose agent handler does `remove_dir_all("/var/www/{domain}")` — and after the
    // database containers were destroyed. `create_backup` opens with
    // `if !site_root.exists() { return Err(...) }`, so by the time it ran the site root
    // was always gone: the call returned an error 100% of the time, and `let _ =`
    // discarded it. The "backup before permanent deletion" had never written a byte on
    // this path, and the comment above it said it had.
    //
    // It is still best-effort — a failed snapshot must not strand a site the operator
    // asked to delete — but a failure is now LOGGED rather than swallowed, and the
    // databases are included, since they are still alive at this point.
    let predelete_dbs = crate::routes::backups::site_databases(&state, id).await;
    match agent
        .post(
            &format!("/backups/{}/create", site.domain),
            Some(serde_json::json!({
                "reason": "pre-delete",
                "databases": predelete_dbs.specs,
            })),
        )
        .await
    {
        Ok(info) => tracing::info!(
            "Pre-delete backup for {} created: {}",
            site.domain,
            info.get("filename").and_then(|v| v.as_str()).unwrap_or("(unnamed)")
        ),
        Err(e) => tracing::warn!(
            "Pre-delete backup for {} FAILED — continuing with deletion: {e}",
            site.domain
        ),
    }

    // Remove database containers before CASCADE deletes the records.
    //
    // The NAME is selected alongside the container id, and rows without a
    // container are carried too: a dump directory is keyed by the database name
    // and exists whether or not anything is still running. Selecting only the
    // container id meant this handler did not even hold the value the dump purge
    // needs, which is why site deletion left every dump on disk.
    let databases: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT name, container_id FROM databases WHERE site_id = $1",
    )
    .bind(id)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();

    for (_, container_id) in &databases {
        let Some(container_id) = container_id.as_deref().filter(|c| !c.is_empty()) else {
            continue;
        };
        if let Err(e) = agent.delete(&format!("/databases/{container_id}")).await {
            tracing::warn!("Failed to remove database container {container_id}: {e}");
        }
    }

    // GAP 50: Remove firewall rule for proxy port on site deletion
    if let Some(port) = site.proxy_port {
        // Get current firewall rules and find the matching rule number to delete
        if let Ok(fw_status) = agent.get("/security/firewall").await {
            if let Some(rules) = fw_status.get("rules").and_then(|v| v.as_array()) {
                for rule in rules {
                    let rule_port = rule.get("port").and_then(|v| v.as_str()).unwrap_or("");
                    let rule_action = rule.get("action").and_then(|v| v.as_str()).unwrap_or("");
                    if rule_port == format!("{port}/tcp") && rule_action.to_lowercase().contains("deny") {
                        if let Some(num) = rule.get("number").and_then(|v| v.as_u64()) {
                            let _ = agent.delete(&format!("/security/firewall/rules/{num}")).await;
                            tracing::info!("Auto-firewall: removed deny rule for port {port}");
                        }
                    }
                }
            }
        }
    }

    // Flush Redis DB for this site if Redis cache was enabled
    if site.redis_cache {
        agent.post(
            &format!("/nginx/sites/{}/redis/purge", site.domain),
            Some(serde_json::json!({ "redis_db": site.redis_db })),
        ).await.map_err(|e| tracing::warn!("Best-effort Redis purge failed for {}: {e}", site.domain)).ok();
    }

    // Tear down the SFTP account (if any) BEFORE the site directory itself is
    // removed below — detaching the bind mount and reverting ownership on a
    // directory that is about to be deleted anyway is redundant work, but it
    // keeps `deprovision`'s contract simple (it always leaves the box in a
    // fully-reverted state) rather than growing a delete-vs-disable branch.
    if site.sftp_enabled
        && let (Some(uid), Some(gid)) = (site.sftp_uid, site.sftp_gid)
    {
        let last_sftp_site: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM sites WHERE sftp_enabled = true AND id != $1",
        )
        .bind(id)
        .fetch_one(&state.db)
        .await
        .unwrap_or((1,)); // fail toward NOT removing the shared sshd drop-in
        if let Err(e) = agent.post(
            &format!("/sftp/sites/{}/disable", site.domain),
            Some(serde_json::json!({
                "uid": uid, "gid": gid, "last_sftp_site": last_sftp_site.0 == 0,
            })),
        ).await {
            tracing::warn!("SFTP teardown failed for {} during site deletion — continuing: {e}", site.domain);
        }
    }

    // Remove nginx config + SSL + PHP pool (+ site files unless keep_files=true) + logs
    let agent_path = if keep_files {
        format!("/nginx/sites/{}?keep_files=true", site.domain)
    } else {
        format!("/nginx/sites/{}", site.domain)
    };
    agent.delete(&agent_path).await
        .map_err(|e| agent_error("Site removal", e))?;

    // Remove cron entries from system crontab before CASCADE deletes DB records
    let crons: Vec<(Uuid,)> = sqlx::query_as(
        "SELECT id FROM crons WHERE site_id = $1",
    )
    .bind(id)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();

    for (cron_id,) in &crons {
        if let Err(e) = agent.delete(&format!("/crons/remove/{cron_id}")).await {
            tracing::warn!("Failed to remove crontab entry {cron_id}: {e}");
        }
    }

    // Delete monitors linked to this site (FK is SET NULL, not CASCADE)
    sqlx::query("DELETE FROM monitors WHERE site_id = $1")
        .bind(id)
        .execute(&state.db)
        .await
        .ok();

    // Clean up status page components matching this domain.
    //
    // Scoped to the owner. `status_page_components.name` is free text with no
    // unique constraint, and the owning module's own delete keys on
    // `id = $1 AND user_id = $2` (incidents.rs) — this statement had dropped
    // both, so deleting a site removed every OTHER account's component that
    // happened to carry the same name, taking its monitor links with it through
    // the ON DELETE CASCADE and logging nothing against the actor.
    sqlx::query("DELETE FROM status_page_components WHERE name = $1 AND user_id = $2")
        .bind(&site.domain)
        .bind(claims.sub)
        .execute(&state.db)
        .await
        .ok();

    // (The pre-delete backup used to be here — see the note above the version that
    // now runs before the destructive steps.)

    // Delete from DB (CASCADE removes databases, backups, crons, etc.)
    sqlx::query("DELETE FROM sites WHERE id = $1")
        .bind(id)
        .execute(&state.db)
        .await
        .map_err(|e| internal_error("remove sites", e))?;

    // Take each database's dumps with it, now that the cascade has removed the
    // rows that would otherwise answer the "is this name still in use" question
    // about themselves.
    //
    // ⛔ THE ORDER IS THE GUARD. Above this line every one of these names is
    // still claimed — by the very row being deleted — so the probe answers
    // "shared", nothing is purged, and the log reads like a correct decision.
    // There is no error, no failing request and no symptom; the only evidence
    // would be the dumps still on disk. This is pinned.
    for (name, _) in &databases {
        crate::routes::databases::purge_dumps_if_unclaimed(
            &state, &agent, name, site.server_id,
        ).await;
    }

    // Decrement reseller site counter
    let _ = sqlx::query(
        "UPDATE reseller_profiles SET used_sites = GREATEST(used_sites - 1, 0), updated_at = NOW() \
         WHERE user_id = (SELECT reseller_id FROM users WHERE id = $1 AND reseller_id IS NOT NULL)"
    ).bind(claims.sub).execute(&state.db).await;

    tracing::info!("Site deleted: {}", site.domain);
    let ip = crate::routes::client_ip(&headers);
    crate::services::audit::record_user(
        &state.db, claims.sub, &claims.email, "site.delete",
        Some("site"), Some(&site.domain), None, ip.as_deref(), "critical", claims.key_id,
    ).await;

    // Panel notification
    // Deliberately unlinked: every other site notification carries
    // `/sites/{id}`, but this one's subject no longer exists. `main.tsx`'s
    // catch-all route sends an unresolvable path to the Dashboard without
    // saying why, so a link here would be a control that silently lies about
    // where it is taking you. A notification with no link renders as plain text.
    notifications::notify_panel(
        &state.db,
        Some(claims.sub),
        &format!("{}: {}", if keep_files { "Site removed (files kept)" } else { "Site deleted" }, site.domain),
        if keep_files {
            "Site removed from DockPanel while preserving website files on disk"
        } else {
            "Site and all associated resources have been removed"
        },
        "info",
        "site",
        None,
    )
    .await;

    fire_event(&state.db, "site.deleted", serde_json::json!({
        "domain": &site.domain,
        "kept_files": keep_files,
    }));
    if let Some(sid) = site.server_id {
        invalidate_disk_usage_cache(&state.disk_usage_cache, sid);
    }

    // Auto-cleanup DNS record (best-effort, don't fail the delete)
    {
        let dns_domain = site.domain.clone();
        let dns_db = state.db.clone();
        let dns_user = claims.sub;
        // The host this site actually ran on. The cleanup below deletes a record
        // only when its content matches this address, so reading the PANEL's
        // address here meant a fleet member's record never matched and outlived
        // the site — a dangling A record still resolving to a machine that no
        // longer serves the name, which is a subdomain-takeover surface and not
        // merely untidy.
        let dns_server_id = site.server_id;
        tokio::spawn(async move {
            // Extract parent domain
            let parts: Vec<&str> = dns_domain.splitn(3, '.').collect();
            let parent = if parts.len() >= 3 {
                format!("{}.{}", parts[parts.len() - 2], parts[parts.len() - 1])
            } else {
                dns_domain.clone()
            };

            let zone: Option<(String, Option<String>, Option<String>, Option<String>)> = match sqlx::query_as(
                "SELECT provider, cf_zone_id, cf_api_token, cf_api_email FROM dns_zones WHERE domain = $1 AND user_id = $2"
            ).bind(&parent).bind(dns_user).fetch_optional(&dns_db).await {
                Ok(v) => v,
                Err(e) => {
                    tracing::warn!("DB error fetching DNS zone for auto-cleanup on site delete: {e}");
                    None
                }
            };

            if let Some((provider, cf_zone_id, cf_api_token, cf_api_email)) = zone {
                let Some(server_ip) =
                    crate::helpers::public_ip_for_server(&dns_db, dns_server_id).await
                else {
                    tracing::warn!("Auto-DNS cleanup: could not resolve the public address of the server {dns_domain} lived on — leaving the record in place rather than deleting one that may belong to another host");
                    return;
                };

                if provider == "cloudflare" {
                    if let (Some(zid), Some(tok)) = (cf_zone_id, cf_api_token) {
                        let client = crate::helpers::http_client();
                        let headers = crate::helpers::cf_headers(&tok, cf_api_email.as_deref());
                        // Find the A record for this domain
                        if let Ok(resp) = client.get(&format!("https://api.cloudflare.com/client/v4/zones/{zid}/dns_records?type=A&name={dns_domain}"))
                            .headers(headers.clone()).send().await {
                            if let Ok(data) = resp.json::<serde_json::Value>().await {
                                if let Some(records) = data.get("result").and_then(|r| r.as_array()) {
                                    for record in records {
                                        if let (Some(rid), Some(content)) = (record.get("id").and_then(|v| v.as_str()), record.get("content").and_then(|v| v.as_str())) {
                                            if content == server_ip {
                                                let _ = client.delete(&format!("https://api.cloudflare.com/client/v4/zones/{zid}/dns_records/{rid}"))
                                                    .headers(headers.clone()).send().await;
                                                tracing::info!("Auto-DNS cleanup: deleted A record {dns_domain}");
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                } else if provider == "powerdns" {
                    let pdns: Vec<(String, String)> = sqlx::query_as(
                        "SELECT key, value FROM settings WHERE key IN ('pdns_api_url', 'pdns_api_key')"
                    ).fetch_all(&dns_db).await.unwrap_or_default();
                    let purl = pdns.iter().find(|(k,_)| k == "pdns_api_url").map(|(_,v)| v.clone());
                    let pkey_enc = pdns.iter().find(|(k,_)| k == "pdns_api_key").map(|(_,v)| v.clone());
                    if let (Some(url), Some(key_enc)) = (purl, pkey_enc) {
                        let key = crate::services::secrets_crypto::decrypt_credential_from_env(&key_enc);
                        let zfqdn = if parent.ends_with('.') { parent } else { format!("{parent}.") };
                        let _ = crate::helpers::http_client()
                            .patch(&format!("{url}/api/v1/servers/localhost/zones/{zfqdn}"))
                            .header("X-API-Key", &key)
                            .json(&serde_json::json!({"rrsets":[{"name":format!("{dns_domain}."),"type":"A","ttl":300,"changetype":"DELETE","records":[]}]}))
                            .send().await;
                        tracing::info!("Auto-DNS cleanup (PowerDNS): deleted A record {dns_domain}");
                    }
                }
            }
        });
    }

    Ok(Json(serde_json::json!({ "ok": true, "domain": site.domain })))
}

// ──────────────────────────────────────────────────────────────
// Redirect Rules (proxy to agent)
// ──────────────────────────────────────────────────────────────

/// Helper: resolve a site this caller may act on, and return its domain.
///
/// Now one line over [`crate::helpers::site_domain_for_caller`], which is shared
/// with the five modules that each carried their own copy of this query. Read the
/// rules there — in particular why only the admin arm is scoped by server.
async fn site_domain(state: &AppState, site_id: Uuid, claims: &Claims) -> Result<String, ApiError> {
    crate::helpers::site_domain_for_caller(state, site_id, claims).await
}

/// GET /api/sites/{id}/redirects — List redirects.
pub async fn list_redirects(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;
    let result = agent
        .get(&format!("/nginx/redirects/{domain}"))
        .await
        .map_err(|e| agent_error("Redirects", e))?;
    Ok(Json(result))
}

#[derive(serde::Deserialize)]
pub struct AddRedirectBody {
    pub source: String,
    pub target: String,
    #[serde(default = "default_301")]
    pub redirect_type: String,
}

fn default_301() -> String {
    "301".to_string()
}

/// POST /api/sites/{id}/redirects — Add a redirect.
pub async fn add_redirect(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<AddRedirectBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    // Validate source: must start with / and contain no shell metacharacters
    if !body.source.starts_with('/') || body.source.contains(|c: char| matches!(c, ';' | '|' | '&' | '$' | '`' | '\'' | '"' | '\\' | '\n' | '\r' | '\0')) {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid redirect source: must start with / and contain no shell metacharacters"));
    }
    // Validate target: must be a valid URL (http/https) or a valid path (starts with /)
    if !(body.target.starts_with("http://") || body.target.starts_with("https://") || body.target.starts_with('/')) {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid redirect target: must be a URL (http/https) or path (starts with /)"));
    }
    if body.target.contains(|c: char| matches!(c, ';' | '|' | '&' | '$' | '`' | '\'' | '"' | '\\' | '\n' | '\r' | '\0')) {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid redirect target: contains shell metacharacters"));
    }

    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;
    let result = agent
        .post(
            "/nginx/redirects/add",
            Some(serde_json::json!({
                "domain": domain,
                "source": body.source,
                "target": body.target,
                "redirect_type": body.redirect_type,
            })),
        )
        .await
        .map_err(|e| agent_error("Redirects", e))?;
    Ok(Json(result))
}

/// POST /api/sites/{id}/redirects/remove — Remove a redirect.
pub async fn remove_redirect(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;
    let result = agent
        .post(
            &format!("/nginx/redirects/{domain}/remove"),
            Some(body),
        )
        .await
        .map_err(|e| agent_error("Redirects", e))?;
    Ok(Json(result))
}

// ──────────────────────────────────────────────────────────────
// Password Protection (proxy to agent)
// ──────────────────────────────────────────────────────────────

/// GET /api/sites/{id}/password-protect — List protected paths.
pub async fn list_protected(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;
    let result = agent
        .get(&format!("/nginx/password-protect/{domain}"))
        .await
        .map_err(|e| agent_error("Password protection", e))?;
    Ok(Json(result))
}

#[derive(serde::Deserialize)]
pub struct PasswordProtectBody {
    pub path: String,
    pub username: String,
    pub password: String,
}

/// POST /api/sites/{id}/password-protect — Enable password protection.
pub async fn add_password_protect(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<PasswordProtectBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    // Validate path: no directory traversal, no shell metacharacters
    if body.path.contains("..") || body.path.contains(|c: char| matches!(c, ';' | '|' | '&' | '$' | '`' | '\'' | '"' | '\\' | '\n' | '\r' | '\0')) {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid path: must not contain '..' or shell metacharacters"));
    }
    // Validate username: alphanumeric + underscore/hyphen only
    if body.username.is_empty() || !body.username.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-') {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid username: must be alphanumeric (underscores and hyphens allowed)"));
    }

    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;
    let result = agent
        .post(
            "/nginx/password-protect",
            Some(serde_json::json!({
                "domain": domain,
                "path": body.path,
                "username": body.username,
                "password": body.password,
            })),
        )
        .await
        .map_err(|e| agent_error("Password protection", e))?;
    Ok(Json(result))
}

/// POST /api/sites/{id}/password-protect/remove — Remove password protection.
pub async fn remove_password_protect(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;
    let result = agent
        .post(
            &format!("/nginx/password-protect/{domain}/remove"),
            Some(body),
        )
        .await
        .map_err(|e| agent_error("Password protection", e))?;
    Ok(Json(result))
}

// ──────────────────────────────────────────────────────────────
// Domain Aliases (proxy to agent)
// ──────────────────────────────────────────────────────────────

/// GET /api/sites/{id}/aliases — List domain aliases.
pub async fn list_aliases(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;
    let result = agent
        .get(&format!("/nginx/aliases/{domain}"))
        .await
        .map_err(|e| agent_error("Domain aliases", e))?;
    Ok(Json(result))
}

#[derive(serde::Deserialize)]
pub struct AddAliasBody {
    pub alias: String,
}

/// POST /api/sites/{id}/aliases — Add a domain alias.
pub async fn add_alias(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<AddAliasBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if !is_valid_domain(&body.alias) {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid alias: must be a valid domain name"));
    }

    // This handler needs the host as a VALUE, not just as a handle, so it reads both
    // from the row rather than going through the domain-only resolver. Taking the id
    // from the caller's selection meant the collision check below ran against one
    // machine while the alias was written on another.
    let (domain, site_server_id): (String, Option<Uuid>) = sqlx::query_as(&format!(
        "SELECT s.domain, s.server_id FROM sites s WHERE {}",
        crate::helpers::SITE_CALLER_PREDICATE
    ))
    .bind(id)
    .bind(claims.sub)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| internal_error("add alias", e))?
    .ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;

    let agent = crate::helpers::agent_for_site_server(&state, site_server_id, &domain).await?;
    // An alias becomes an nginx `server_name` on the caller's own vhost. Without
    // this guard any tenant could attach ANOTHER tenant's (or the panel's own)
    // live domain as an alias and hijack its traffic / intercept its ACME
    // HTTP-01 challenge. Reject reserved domains and any domain already served
    // by a site or git deployment on this server.
    let alias = ensure_domain_available(&state, &body.alias, &headers, &claims.role).await?;

    let result = agent
        .post(
            "/nginx/aliases/add",
            Some(serde_json::json!({
                "domain": domain,
                "alias": alias,
            })),
        )
        .await
        .map_err(|e| agent_error("Domain aliases", e))?;
    Ok(Json(result))
}

/// POST /api/sites/{id}/aliases/remove — Remove a domain alias.
pub async fn remove_alias(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;
    let result = agent
        .post(
            &format!("/nginx/aliases/{domain}/remove"),
            Some(body),
        )
        .await
        .map_err(|e| agent_error("Domain aliases", e))?;
    Ok(Json(result))
}

// ──────────────────────────────────────────────────────────────
// Access Logs, Traffic Stats, PHP Errors, Health Check
// ──────────────────────────────────────────────────────────────

/// GET /api/sites/{id}/access-logs — View nginx access/error logs for a site.
pub async fn access_logs(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;
    let lines = params.get("lines").unwrap_or(&"200".to_string()).clone();
    let log_type = params.get("type").unwrap_or(&"access".to_string()).clone();
    let path = format!(
        "/nginx/site-logs/{}?lines={}&log_type={}",
        domain, lines, log_type
    );
    let result = agent
        .get(&path)
        .await
        .map_err(|e| agent_error("Site logs", e))?;
    Ok(Json(result))
}

/// GET /api/sites/{id}/stats — Basic traffic stats from access log.
pub async fn site_stats(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;
    let result = agent
        .get(&format!("/nginx/site-stats/{domain}"))
        .await
        .map_err(|e| agent_error("Site stats", e))?;
    Ok(Json(result))
}

/// GET /api/sites/{id}/php-errors — View PHP-FPM error log for a site.
pub async fn php_errors(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;
    let result = agent
        .get(&format!("/nginx/php-errors/{domain}"))
        .await
        .map_err(|e| agent_error("PHP errors", e))?;
    Ok(Json(result))
}

/// GET /api/sites/{id}/health — Check if site is responding.
pub async fn health_check(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let domain = site_domain(&state, id, &claims).await?;

    // Check if site has SSL
    let ssl: Option<(bool,)> = sqlx::query_as("SELECT ssl_enabled FROM sites WHERE id = $1")
        .bind(id)
        .fetch_optional(&state.db)
        .await
        .ok()
        .flatten();
    let ssl_enabled = ssl.map(|(s,)| s).unwrap_or(false);

    let url = if ssl_enabled {
        format!("https://{domain}")
    } else {
        format!("http://{domain}")
    };

    if let Err(reason) = crate::helpers::validate_url_not_internal(&url).await {
        return Ok(Json(serde_json::json!({
            "healthy": false,
            "status": 0,
            "response_time_ms": 0,
            "error": reason,
            "url": url,
        })));
    }

    let start = std::time::Instant::now();
    let client = crate::helpers::http_client_no_redirect();

    match client.get(&url).timeout(std::time::Duration::from_secs(10)).send().await {
        Ok(resp) => {
            let elapsed = start.elapsed().as_millis() as u32;
            let status = resp.status().as_u16();
            Ok(Json(serde_json::json!({
                "healthy": status < 500,
                "status": status,
                "response_time_ms": elapsed,
                "url": url,
            })))
        }
        Err(e) => {
            let elapsed = start.elapsed().as_millis() as u32;
            Ok(Json(serde_json::json!({
                "healthy": false,
                "status": 0,
                "response_time_ms": elapsed,
                "error": format!("{e}"),
                "url": url,
            })))
        }
    }
}

// ──────────────────────────────────────────────────────────────
// Composite Health Summary
// ──────────────────────────────────────────────────────────────

/// GET /api/sites/{id}/health-summary — Composite site health score.
pub async fn health_summary(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let db = &state.db;

    // Verify ownership
    let site: Option<(String, bool, Option<chrono::DateTime<chrono::Utc>>)> = sqlx::query_as(
        &format!("SELECT s.domain, s.ssl_enabled, s.ssl_expiry FROM sites s WHERE {}", crate::helpers::SITE_CALLER_PREDICATE)
    ).bind(id).bind(claims.sub).fetch_optional(db).await
        .map_err(|e| internal_error("health summary", e))?;

    let (domain, ssl_enabled, ssl_expiry) = site.ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;

    let now = chrono::Utc::now();

    // SSL status
    let ssl_days_until_expiry = ssl_expiry.map(|exp| (exp - now).num_days());

    // Backup freshness
    let last_backup: Option<(chrono::DateTime<chrono::Utc>,)> = sqlx::query_as(
        "SELECT created_at FROM backups WHERE site_id = $1 ORDER BY created_at DESC LIMIT 1"
    ).bind(id).fetch_optional(db).await
        .map_err(|e| internal_error("health summary backup check", e))?;
    let backup_hours_since = last_backup.map(|(t,)| (now - t).num_hours());

    // Uptime: latest monitor status + response time
    let monitor: Option<(String, Option<i32>, bool)> = sqlx::query_as(
        "SELECT status, last_response_time, enabled FROM monitors WHERE site_id = $1 ORDER BY created_at DESC LIMIT 1"
    ).bind(id).fetch_optional(db).await
        .map_err(|e| internal_error("health summary monitor check", e))?;
    let (monitor_status, response_time, monitor_enabled) = monitor
        .map(|(s, r, e)| (Some(s), r, e))
        .unwrap_or((None, None, false));

    // Compute score 0-100
    let mut score: i32 = 100;

    // No SSL: -25
    if !ssl_enabled {
        score -= 25;
    } else if let Some(days) = ssl_days_until_expiry {
        // SSL expiring in <7 days: -15, <30 days: -5
        if days < 0 {
            score -= 25; // expired
        } else if days < 7 {
            score -= 15;
        } else if days < 30 {
            score -= 5;
        }
    }

    // Stale backup: no backup in 48h: -20, no backup at all: -30
    match backup_hours_since {
        None => score -= 30,
        Some(h) if h > 48 => score -= 20,
        Some(h) if h > 24 => score -= 10,
        _ => {}
    }

    // Monitor down: -20, slow response (>2s): -10
    if let Some(ref status) = monitor_status {
        if status == "down" {
            score -= 20;
        }
    }
    if let Some(rt) = response_time {
        if rt > 5000 {
            score -= 15;
        } else if rt > 2000 {
            score -= 10;
        } else if rt > 1000 {
            score -= 5;
        }
    }

    // No monitor at all or disabled: -5
    if monitor_status.is_none() || !monitor_enabled {
        score -= 5;
    }

    score = score.max(0);

    let ssl_points: i32 = if !ssl_enabled {
        0
    } else if let Some(days) = ssl_days_until_expiry {
        if days < 0 { 0 } else if days < 7 { 10 } else if days < 30 { 20 } else { 25 }
    } else {
        25
    };
    let backup_points: i32 = match backup_hours_since {
        None => 0,
        Some(h) if h > 48 => 10,
        Some(h) if h > 24 => 20,
        _ => 30,
    };
    let uptime_points: i32 = (score - ssl_points - backup_points).clamp(0, 45);
    let checks = vec![
        serde_json::json!({
            "id": "ssl",
            "label": "HTTPS / SSL Certificate",
            "category": "health",
            "passed": ssl_points == 25,
            "points": ssl_points,
            "max_points": 25,
            "detail": if !ssl_enabled {
                "SSL certificate is not configured.".to_string()
            } else if let Some(days) = ssl_days_until_expiry {
                if days < 0 {
                    "SSL certificate has expired — renew immediately.".to_string()
                } else {
                    format!("Certificate active ({days} days remaining).")
                }
            } else {
                "HTTPS certificate active.".to_string()
            },
            "fix_action": if ssl_points == 25 { serde_json::Value::Null } else { serde_json::json!("provision_ssl") },
            "fix_label": if ssl_points == 25 { serde_json::Value::Null } else { serde_json::json!("Secure Site") },
        }),
        serde_json::json!({
            "id": "backup",
            "label": "Backup Freshness",
            "category": "health",
            "passed": backup_points == 30,
            "points": backup_points,
            "max_points": 30,
            "detail": match backup_hours_since {
                None => "No backups recorded yet for this site.".to_string(),
                Some(h) if h <= 24 => format!("Fresh backup taken {h}h ago."),
                Some(h) => format!("Last backup was {h}h ago — consider refreshing."),
            },
            "fix_action": if backup_points == 30 { serde_json::Value::Null } else { serde_json::json!("open_backups") },
            "fix_label": if backup_points == 30 { serde_json::Value::Null } else { serde_json::json!("Open Backups") },
        }),
        serde_json::json!({
            "id": "uptime",
            "label": "Uptime & Latency",
            "category": "health",
            "passed": uptime_points >= 40,
            "points": uptime_points,
            "max_points": 45,
            "detail": match (&monitor_status, response_time, monitor_enabled) {
                (Some(st), Some(rt), true) => format!("Monitor status: {st} ({rt}ms)."),
                (Some(st), None, true) => format!("Monitor status: {st}."),
                _ => "No active uptime monitor configured for this site.".to_string(),
            },
            "fix_action": if monitor_enabled { serde_json::Value::Null } else { serde_json::json!("open_monitors") },
            "fix_label": if monitor_enabled { serde_json::Value::Null } else { serde_json::json!("Configure Monitor") },
        }),
    ];

    Ok(Json(serde_json::json!({
        "domain": domain,
        "ssl_status": {
            "enabled": ssl_enabled,
            "days_until_expiry": ssl_days_until_expiry,
        },
        "backup_freshness": {
            "last_backup": last_backup.map(|(t,)| t),
            "hours_since": backup_hours_since,
        },
        "uptime": {
            "status": monitor_status,
            "response_time_ms": response_time,
            "monitor_enabled": monitor_enabled,
        },
        "score": score,
        "checks": checks,
    })))
}

pub(crate) fn compute_cloud_settings_score(
    domain: &str,
    runtime: &str,
    php_version: Option<&str>,
    php_memory_mb: i32,
    max_upload_mb: i32,
    ssl_enabled: bool,
    fastcgi_cache: bool,
    redis_cache: bool,
    waf_enabled: bool,
    csp_policy: Option<&str>,
    has_schedule: bool,
) -> serde_json::Value {
    let is_php = runtime == "php";
    let php_ver = php_version.unwrap_or("8.3");
    let php_supported = !is_php || {
        let mut parts = php_ver.trim().split('.');
        let maj: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        let min: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        (maj, min) >= (8, 2)
    };
    let mem_ok = !is_php || php_memory_mb >= 256;
    let upload_ok = max_upload_mb >= 64;
    let cache_or_sec = if is_php {
        fastcgi_cache || redis_cache || waf_enabled
    } else {
        waf_enabled || csp_policy.map(|c| !c.trim().is_empty()).unwrap_or(false)
    };

    let checks = vec![
        serde_json::json!({
            "id": "php_version",
            "label": "PHP Runtime Currency",
            "category": "runtime",
            "passed": php_supported,
            "points": if php_supported { 20 } else { 5 },
            "max_points": 20,
            "detail": if !is_php {
                format!("Using {runtime} runtime.")
            } else if php_supported {
                format!("Running actively supported PHP {php_ver}.")
            } else {
                format!("PHP {php_ver} is End-of-Life — upgrade to PHP 8.2+.")
            },
            "fix_action": if php_supported { serde_json::Value::Null } else { serde_json::json!("open_config") },
            "fix_label": if php_supported { serde_json::Value::Null } else { serde_json::json!("Upgrade PHP") },
            "auto_fixable": false,
        }),
        serde_json::json!({
            "id": "php_memory",
            "label": "PHP Memory Limit",
            "category": "performance",
            "passed": mem_ok,
            "points": if mem_ok { 20 } else if php_memory_mb >= 128 { 10 } else { 0 },
            "max_points": 20,
            "detail": if !is_php {
                "Not applicable for non-PHP runtime.".to_string()
            } else if mem_ok {
                format!("PHP memory_limit is {php_memory_mb}MB.")
            } else {
                format!("PHP memory_limit is {php_memory_mb}MB — recommend >= 256MB.")
            },
            "fix_action": if mem_ok { serde_json::Value::Null } else { serde_json::json!("raise_memory") },
            "fix_label": if mem_ok { serde_json::Value::Null } else { serde_json::json!("Set 256MB") },
            "auto_fixable": !mem_ok,
        }),
        serde_json::json!({
            "id": "upload_limit",
            "label": "Upload & POST Limit",
            "category": "runtime",
            "passed": upload_ok,
            "points": if upload_ok { 15 } else if max_upload_mb >= 32 { 8 } else { 0 },
            "max_points": 15,
            "detail": if upload_ok {
                format!("Max upload limit is {max_upload_mb}MB.")
            } else {
                format!("Max upload limit is {max_upload_mb}MB — recommend >= 64MB.")
            },
            "fix_action": if upload_ok { serde_json::Value::Null } else { serde_json::json!("raise_upload") },
            "fix_label": if upload_ok { serde_json::Value::Null } else { serde_json::json!("Set 64MB") },
            "auto_fixable": !upload_ok,
        }),
        serde_json::json!({
            "id": "https_enabled",
            "label": "HTTPS / SSL Enabled",
            "category": "security",
            "passed": ssl_enabled,
            "points": if ssl_enabled { 20 } else { 0 },
            "max_points": 20,
            "detail": if ssl_enabled {
                format!("HTTPS is active for {domain}.")
            } else {
                "Site serves plain HTTP — enable Let's Encrypt SSL.".to_string()
            },
            "fix_action": if ssl_enabled { serde_json::Value::Null } else { serde_json::json!("provision_ssl") },
            "fix_label": if ssl_enabled { serde_json::Value::Null } else { serde_json::json!("Secure Site") },
            "auto_fixable": false,
        }),
        serde_json::json!({
            "id": "caching_security",
            "label": "Caching & Hardening",
            "category": "security",
            "passed": cache_or_sec,
            "points": if cache_or_sec { 15 } else { 0 },
            "max_points": 15,
            "detail": if cache_or_sec {
                "Page caching, WAF, or CSP security headers are configured.".to_string()
            } else {
                "Enable FastCGI/Redis cache or WAF/CSP headers for production resilience.".to_string()
            },
            "fix_action": if cache_or_sec { serde_json::Value::Null } else { serde_json::json!("open_security") },
            "fix_label": if cache_or_sec { serde_json::Value::Null } else { serde_json::json!("Configure") },
            "auto_fixable": false,
        }),
        serde_json::json!({
            "id": "backup_schedule",
            "label": "Automated Backup Schedule",
            "category": "resilience",
            "passed": has_schedule,
            "points": if has_schedule { 10 } else { 0 },
            "max_points": 10,
            "detail": if has_schedule {
                "Automated backup schedule is active.".to_string()
            } else {
                "No scheduled backups configured — add a daily or weekly backup rule.".to_string()
            },
            "fix_action": if has_schedule { serde_json::Value::Null } else { serde_json::json!("open_backups") },
            "fix_label": if has_schedule { serde_json::Value::Null } else { serde_json::json!("Set Schedule") },
            "auto_fixable": false,
        }),
    ];

    let score: i64 = checks
        .iter()
        .filter_map(|c| c.get("points").and_then(|v| v.as_i64()))
        .sum();
    let failing_count = checks
        .iter()
        .filter(|c| c.get("passed").and_then(|v| v.as_bool()) == Some(false))
        .count();
    let grade = match score {
        90..=100 => "A",
        75..=89 => "B",
        60..=74 => "C",
        40..=59 => "D",
        _ => "F",
    };

    serde_json::json!({
        "score": score,
        "grade": grade,
        "failing_count": failing_count,
        "checks": checks,
    })
}

pub(crate) fn compute_cloud_settings_fix_plan(
    site: &Site,
    action: &str,
) -> (i32, i32, Vec<&'static str>) {
    let mut applied = Vec::new();
    let mut new_mem = site.php_memory_mb;
    let mut new_upload = site.max_upload_mb;

    if (action == "raise_memory" || action == "php_memory" || action == "fix_all")
        && site.runtime == "php"
        && site.php_memory_mb < 256
    {
        new_mem = 256;
        applied.push("Raised PHP memory limit to 256MB");
    }
    if (action == "raise_upload" || action == "upload_limit" || action == "fix_all")
        && site.max_upload_mb < 64
    {
        new_upload = 64;
        applied.push("Raised max upload limit to 64MB");
    }

    (new_mem, new_upload, applied)
}

pub(crate) async fn push_cloud_settings_fix_to_agent(
    agent: &crate::services::agent::AgentHandle,
    site: &Site,
    new_mem: i32,
    new_upload: i32,
) -> Result<(), ApiError> {
    let mut candidate = site.clone();
    candidate.php_memory_mb = new_mem;
    candidate.max_upload_mb = new_upload;
    agent
        .put(&format!("/nginx/sites/{}", site.domain), build_nginx_body(&candidate))
        .await
        .map_err(|e| agent_error("Settings score fix", e))?;
    Ok(())
}

/// GET /api/sites/{id}/settings-score — Itemized Website Settings & Server Configuration Score (0-100).
pub async fn settings_score(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let db = &state.db;
    let row: Option<(
        String,
        String,
        Option<String>,
        i32,
        i32,
        bool,
        bool,
        bool,
        bool,
        Option<String>,
    )> = sqlx::query_as(&format!(
        "SELECT s.domain, s.runtime, s.php_version, s.php_memory_mb, s.max_upload_mb, \
         s.ssl_enabled, s.fastcgi_cache, s.redis_cache, s.waf_enabled, s.csp_policy \
         FROM sites s WHERE {}",
        crate::helpers::SITE_CALLER_PREDICATE
    ))
    .bind(id)
    .bind(claims.sub)
    .fetch_optional(db)
    .await
    .map_err(|e| internal_error("settings score", e))?;

    let (
        domain,
        runtime,
        php_version,
        php_memory_mb,
        max_upload_mb,
        ssl_enabled,
        fastcgi_cache,
        redis_cache,
        waf_enabled,
        csp_policy,
    ) = row.ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;

    let has_schedule: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM backup_schedules WHERE site_id = $1 AND enabled = true)",
    )
    .bind(id)
    .fetch_one(db)
    .await
    .unwrap_or(false);

    Ok(Json(compute_cloud_settings_score(
        &domain,
        &runtime,
        php_version.as_deref(),
        php_memory_mb,
        max_upload_mb,
        ssl_enabled,
        fastcgi_cache,
        redis_cache,
        waf_enabled,
        csp_policy.as_deref(),
        has_schedule,
    )))
}

/// POST /api/sites/{id}/settings-score/fix — Apply 1-click safe limit fixes for Cloud sites.
pub async fn settings_score_fix(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let action = body
        .get("action")
        .or_else(|| body.get("check_id"))
        .and_then(|v| v.as_str())
        .unwrap_or("fix_all");

    let site: Site = sqlx::query_as(SITE_FOR_CALLER_ALL.as_str())
        .bind(id)
        .bind(claims.sub)
        .fetch_optional(&state.db)
        .await
        .map_err(|e| internal_error("settings score fix", e))?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;
    let agent = crate::helpers::agent_for_site_server(&state, site.server_id, &site.domain).await?;

    let (new_mem, new_upload, applied) = compute_cloud_settings_fix_plan(&site, action);

    if !applied.is_empty() {
        // Apply to agent first so an unreachable agent leaves Postgres untouched
        // and never returns ok: true with an inflated score.
        push_cloud_settings_fix_to_agent(&agent, &site, new_mem, new_upload).await?;

        sqlx::query(
            "UPDATE sites SET php_memory_mb = $1, max_upload_mb = $2, updated_at = NOW() WHERE id = $3",
        )
        .bind(new_mem)
        .bind(new_upload)
        .bind(id)
        .execute(&state.db)
        .await
        .map_err(|e| internal_error("update settings score limits", e))?;
    }

    let fresh = settings_score(State(state), AuthUser(claims), Path(id)).await?;
    let mut obj = fresh.0;
    if let Some(map) = obj.as_object_mut() {
        map.insert("ok".into(), serde_json::json!(true));
        map.insert("applied".into(), serde_json::json!(applied));
    }
    Ok(Json(obj))
}

// ──────────────────────────────────────────────────────────────
// Site Cloning
// ──────────────────────────────────────────────────────────────

/// POST /api/sites/{id}/clone — Clone site to a new domain.
pub async fn clone_site(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ServerScope(server_id, agent): ServerScope,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<serde_json::Value>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    let target_domain = body.get("domain").and_then(|v| v.as_str())
        .ok_or_else(|| err(StatusCode::BAD_REQUEST, "Target domain required"))?;

    if !is_valid_domain(target_domain) {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid target domain format"));
    }

    // Get source site
    let source: Option<Site> = sqlx::query_as(SITE_FOR_CALLER_ALL.as_str())
        .bind(id).bind(claims.sub).fetch_optional(&state.db).await
        .map_err(|e| internal_error("clone site", e))?;
    let source = source.ok_or_else(|| err(StatusCode::NOT_FOUND, "Source site not found"))?;

    // A clone is ONE agent operation: `/nginx/clone-site` reads the source
    // docroot and writes the target docroot on the same box. So unlike the other
    // handlers in this family the fix is not "dispatch from the row" — the target
    // is genuinely a new site on the selected server, and the source is genuinely
    // wherever it already lives. When those differ there is no host that can do
    // the job, and the old code asked the SELECTED one, which has no such
    // docroot. Everything expensive is already committed by the time the agent
    // says so: the reseller quota slot is reserved and the `sites` row inserted
    // before the call, so the caller was left owning a registered,
    // quota-consuming site whose files never arrived.
    //
    // Refuse up front instead. Copying a docroot between machines is a feature
    // (it needs a transfer), not something to fake by pointing at the wrong disk.
    if source.server_id != Some(server_id) {
        return Err(err(
            StatusCode::CONFLICT,
            "This site lives on a different server. Select that server to clone it — \
             cloning across servers is not supported yet.",
        ));
    }

    // clone_site creates a brand-new site and must enforce the SAME admission
    // controls create() does — otherwise it is a create() with none of the
    // guards: it bypassed lockdown, the per-hour rate limit, the reseller quota,
    // the reserved-domain block, and the cross-table (git_deploys) uniqueness
    // check, letting a tenant mass-create sites during a lockdown and even
    // overwrite another tenant's git-deployed domain.
    if security_hardening::is_locked_down(&state.db).await {
        return Err(err(StatusCode::SERVICE_UNAVAILABLE, "System is in lockdown mode"));
    }
    {
        let max_sites: i64 = site_rate_limit(&state.db).await;
        let recent: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM sites WHERE user_id = $1 AND created_at > NOW() - INTERVAL '1 hour'",
        )
        .bind(claims.sub)
        .fetch_one(&state.db)
        .await
        .unwrap_or((0,));
        if recent.0 >= max_sites {
            return Err(err(StatusCode::TOO_MANY_REQUESTS,
                &format!("Site creation rate limit: max {max_sites} sites per hour. \
                          An administrator can change this in Settings > Account > Security Hardening \
                          (\"Site Creation Rate Limit\"); set it to 0 to remove the limit.")));
        }
    }
    let target_domain = &ensure_domain_available(&state, target_domain, &headers, &claims.role).await?;
    // Atomically reserve the reseller site-quota slot AFTER the (fallible) domain checks
    // so a rejected clone cannot leak a quota slot; this mirrors create(), where the
    // reserve is the last pre-check before the mutation. Release it if the INSERT fails;
    // if a later agent step fails the site row persists and legitimately holds the slot.
    let clone_slot_reserved = reserve_reseller_site_slot(&state, claims.sub).await?;

    // Allocate a unique proxy port on this server if the source site uses one so
    // cloned Node/Python/proxy sites never collide with the source port.
    let clone_proxy_port = if source.proxy_port.is_some()
        || matches!(source.runtime.as_str(), "node" | "python")
    {
        let row: Option<(i32,)> = sqlx::query_as(
            "SELECT s.port FROM generate_series(5000, 5999) AS s(port) \
             WHERE s.port NOT IN (SELECT proxy_port FROM sites WHERE proxy_port IS NOT NULL AND server_id = $1) \
             LIMIT 1",
        )
        .bind(server_id)
        .fetch_optional(&state.db)
        .await
        .map_err(|e| internal_error("clone site port allocation", e))?;
        match row.map(|(p,)| p) {
            Some(p) => Some(p),
            None => {
                if clone_slot_reserved {
                    release_reseller_site_slot(&state, claims.sub).await;
                }
                return Err(err(
                    StatusCode::CONFLICT,
                    "No free proxy port available on this server for the cloned site",
                ));
            }
        }
    } else {
        None
    };

    // Allocate an isolated Redis DB index if Redis cache is enabled on the source
    // site so flushing or mutating the clone never corrupts the source's cache.
    let (clone_redis_cache, clone_redis_db) = if source.redis_cache {
        let used: Vec<(i32,)> = sqlx::query_as(
            "SELECT redis_db FROM sites WHERE server_id = $1 AND redis_cache = true",
        )
        .bind(server_id)
        .fetch_all(&state.db)
        .await
        .unwrap_or_default();
        let used_set: std::collections::HashSet<i32> = used.into_iter().map(|(d,)| d).collect();
        match (1..=15).find(|d| !used_set.contains(d)) {
            Some(db_idx) => (true, db_idx),
            None => {
                tracing::warn!(
                    "No free Redis DB slots (1..=15) on server {server_id}; disabling Redis cache on cloned site {target_domain}"
                );
                (false, 0)
            }
        }
    } else {
        (false, 0)
    };

    // Create new site record with isolated proxy_port & redis_db
    let new_site: Site = match sqlx::query_as::<_, Site>(
        "INSERT INTO sites (user_id, server_id, domain, runtime, status, proxy_port, php_version, root_path, rate_limit, max_upload_mb, php_memory_mb, php_max_workers, php_preset, app_command, fastcgi_cache, redis_cache, redis_db, waf_enabled, waf_mode) \
         VALUES ($1, $2, $3, $4, 'active', $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18) RETURNING *"
    )
    .bind(claims.sub)
    .bind(server_id)
    .bind(target_domain)
    .bind(&source.runtime)
    .bind(clone_proxy_port)
    .bind(&source.php_version)
    .bind(&source.root_path)
    .bind(source.rate_limit)
    .bind(source.max_upload_mb)
    .bind(source.php_memory_mb)
    .bind(source.php_max_workers)
    .bind(&source.php_preset)
    .bind(&source.app_command)
    .bind(source.fastcgi_cache)
    .bind(clone_redis_cache)
    .bind(clone_redis_db)
    .bind(source.waf_enabled)
    .bind(&source.waf_mode)
    .fetch_one(&state.db).await
    {
        Ok(s) => s,
        Err(e) => {
            if clone_slot_reserved {
                release_reseller_site_slot(&state, claims.sub).await;
            }
            let msg = e.to_string();
            return Err(if msg.contains("duplicate") || msg.contains("unique") {
                err(StatusCode::CONFLICT, "A site with this domain already exists")
            } else {
                internal_error("clone site", e)
            });
        }
    };

    // Clone files via agent
    agent.post("/nginx/clone-site", Some(serde_json::json!({
        "source_domain": source.domain,
        "target_domain": target_domain,
    }))).await.map_err(|e| agent_error("Clone", e))?;

    // Set up nginx for new site using its own isolated proxy_port & redis_db and full limits
    let mut nginx_body = serde_json::json!({
        "runtime": source.runtime,
        "root": source.root_path.as_deref().unwrap_or("/var/www"),
        "max_upload_mb": source.max_upload_mb,
        "php_memory_mb": source.php_memory_mb,
        "php_max_workers": source.php_max_workers,
    });
    if let Some(port) = clone_proxy_port {
        nginx_body["proxy_port"] = serde_json::json!(port);
    }
    if let Some(rl) = source.rate_limit {
        nginx_body["rate_limit"] = serde_json::json!(rl);
    }
    if let Some(ref cmd) = source.app_command {
        nginx_body["app_command"] = serde_json::json!(cmd);
    }
    if let Some(ref php) = source.php_version {
        // Version carrier, not a literal path — see the comment on the create-site call site.
        nginx_body["php_socket"] = serde_json::json!(format!("unix:/run/php/php{php}-fpm.sock"));
    }
    if let Some(ref preset) = source.php_preset {
        nginx_body["php_preset"] = serde_json::json!(preset);
    }
    nginx_body["fastcgi_cache"] = serde_json::json!(source.fastcgi_cache);
    nginx_body["redis_cache"] = serde_json::json!(clone_redis_cache);
    nginx_body["redis_db"] = serde_json::json!(clone_redis_db);
    nginx_body["waf_enabled"] = serde_json::json!(source.waf_enabled);
    nginx_body["waf_mode"] = serde_json::json!(source.waf_mode);

    agent.put(&format!("/nginx/sites/{target_domain}"), nginx_body).await
        .map_err(|e| agent_error("Nginx config", e))?;

    activity::log_activity(&state.db, claims.sub, &claims.email, "site.clone",
        Some("site"), Some(target_domain), Some(&source.domain), None, claims.key_id).await;

    // Reseller site counter already incremented atomically by the reserve above.

    fire_event(&state.db, "site.created", serde_json::json!({
        "site_id": new_site.id, "domain": target_domain, "runtime": &source.runtime, "cloned_from": &source.domain,
    }));

    // Auto-create backup schedule for cloned site (daily 3 AM, 7 retention)
    {
        let backup_db = state.db.clone();
        let backup_site_id = new_site.id;
        tokio::spawn(async move {
            let _ = sqlx::query(
                "INSERT INTO backup_schedules (site_id, schedule, retention_count, enabled) \
                 VALUES ($1, '0 3 * * *', 7, true) ON CONFLICT (site_id) DO NOTHING"
            ).bind(backup_site_id).execute(&backup_db).await;
            tracing::info!("Auto-backup: created daily schedule for cloned site");
        });
    }

    // Auto-create secrets vault for the cloned site
    {
        let vault_db = state.db.clone();
        let vault_site_id = new_site.id;
        let vault_user_id = claims.sub;
        let vault_domain = target_domain.to_string();
        tokio::spawn(async move {
            let _ = sqlx::query(
                "INSERT INTO secret_vaults (user_id, name, description, site_id) \
                 VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING"
            )
            .bind(vault_user_id)
            .bind(format!("{vault_domain} secrets"))
            .bind(format!("Auto-created vault for {vault_domain}"))
            .bind(vault_site_id)
            .execute(&vault_db).await;
            tracing::info!("Auto-vault: created for cloned site {vault_domain}");
        });
    }

    // Auto-create status page component if status page is enabled
    {
        let sp_db = state.db.clone();
        let sp_user_id = claims.sub;
        let sp_domain = target_domain.to_string();
        tokio::spawn(async move {
            let enabled: Option<(bool,)> = match sqlx::query_as(
                "SELECT enabled FROM status_page_config WHERE user_id = $1"
            ).bind(sp_user_id).fetch_optional(&sp_db).await {
                Ok(v) => v,
                Err(e) => {
                    tracing::warn!("DB error checking status page config for cloned site auto-component: {e}");
                    None
                }
            };

            if enabled.map(|(e,)| e).unwrap_or(false) {
                let _ = sqlx::query(
                    "INSERT INTO status_page_components (user_id, name, description, group_name) \
                     VALUES ($1, $2, $3, 'Sites')"
                )
                .bind(sp_user_id).bind(&sp_domain)
                .bind(format!("Auto-created for {sp_domain}"))
                .execute(&sp_db).await;
                tracing::info!("Auto-component: created status page component for cloned site {sp_domain}");
            }
        });
    }

    if let Some(sid) = new_site.server_id {
        invalidate_disk_usage_cache(&state.disk_usage_cache, sid);
    }
    Ok((StatusCode::CREATED, Json(serde_json::json!({ "ok": true, "site_id": new_site.id, "domain": target_domain }))))
}

// ──────────────────────────────────────────────────────────────
// Custom SSL Upload
// ──────────────────────────────────────────────────────────────

/// POST /api/sites/{id}/ssl/upload — Upload custom SSL certificate.
pub async fn upload_ssl(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;

    let mut agent_body = body.clone();
    agent_body["domain"] = serde_json::json!(domain);

    let uploaded = agent.post("/ssl/upload", Some(agent_body)).await
        .map_err(|e| agent_error("SSL upload", e))?;

    // Record WHAT was installed, not merely THAT something was.
    //
    // This wrote `ssl_enabled = true` and nothing else, while the ACME path
    // (`provision`, above) writes `ssl_cert_path`, `ssl_key_path` and
    // `ssl_expiry` in one statement. The three columns it skipped are the only
    // ones anything downstream reads, and every one of those readers filters on
    // `ssl_expiry IS NOT NULL`: the Dashboard SSL tile, `alert_engine`'s
    // `check_ssl_expiry` ladder, and `auto_healer::auto_renew_ssl`. So an
    // operator-supplied certificate was invisible to the countdown, to the
    // pager and to the healer alike — and the certificate list, which reads
    // the same NULL, called it OK. An uploaded certificate is precisely the
    // kind nobody renews for you; it was the one class the panel watched least.
    //
    // The agent hands back the paths it wrote. The expiry needs one more
    // question, asked of the route every agent has carried since the beginning
    // rather than of a new field only a fresh agent would return — this fix has
    // to reach installs whose agent nobody has updated.
    let cert_path = uploaded.get("cert_path").and_then(|v| v.as_str()).map(str::to_string);
    let key_path = uploaded.get("key_path").and_then(|v| v.as_str()).map(str::to_string);
    // Prefer the expiry the upload itself reported: it describes the certificate
    // that was just written, needs no second round trip, and cannot fail
    // separately from the write it belongs to. The `/ssl/status` call behind it is
    // the compatibility path for an agent older than this release — every agent
    // has carried that route since the beginning, so the fix reaches installs
    // nobody has updated.
    let expiry = uploaded
        .get("expiry")
        .and_then(|v| v.as_str())
        .and_then(crate::helpers::parse_agent_cert_expiry);
    let expiry = match expiry {
        Some(e) => Some(e),
        None => match agent.get(&format!("/ssl/status/{domain}")).await {
            Ok(status) => status
                .get("not_after")
                .and_then(|v| v.as_str())
                .and_then(crate::helpers::parse_agent_cert_expiry),
            Err(e) => {
                tracing::warn!("Uploaded certificate for {domain} is installed, but its expiry could not be read back: {e}");
                None
            }
        },
    };
    if expiry.is_none() {
        tracing::warn!("Uploaded certificate for {domain} stored with no new expiry — the previous value is kept rather than cleared, so the site stays visible to the expiry ladder and the auto-healer");
    }

    // The profile column describes how the PANEL ordered the certificate that used
    // to be here, and this upload replaced it. Both renewal doors feed that value
    // back to the agent, and the auto-healer reads it for the renewal margin and
    // the ARI cooldown, so leaving it in place applies a retired certificate's
    // terms to whatever the operator just installed. Cleared, not preserved:
    // absent means the next order resolves its own profile, which is what an
    // uploaded certificate honestly implies. Unlike its three siblings this one
    // is NOT wrapped in COALESCE — for those, keeping a known value beats erasing
    // it, and here the stored value is precisely what has stopped being true.
    if let Err(e) = sqlx::query(
        "UPDATE sites SET ssl_enabled = true, ssl_cert_path = COALESCE($1, ssl_cert_path), \
         ssl_key_path = COALESCE($2, ssl_key_path), ssl_expiry = COALESCE($3, ssl_expiry), \
         ssl_profile = NULL, \
         ssl_challenge = NULL, ssl_cert_subject = NULL, ssl_wildcard = NULL, \
         ssl_dns_zone_id = NULL, \
         ssl_renewal_at = NULL, ssl_renewal_checked_at = NULL, updated_at = NOW() WHERE id = $4",
    )
        .bind(cert_path.as_deref())
        .bind(key_path.as_deref())
        .bind(expiry)
        .bind(id)
        .execute(&state.db)
        .await
    {
        tracing::warn!("Failed to record uploaded certificate for site {id}: {e}");
    }

    // Re-render the FULL vhost from the site's DB config — the same compensation
    // every other SSL path already performs.
    //
    // The agent's `/ssl/upload` handler receives only {domain, certificate,
    // private_key} and has to invent the other nineteen fields of the SiteConfig it
    // renders, so it writes a vhost with WAF off, bot-protection off, no CSP, no
    // Permissions-Policy, no custom_nginx, default rate limits — and, because it
    // cannot know the site's PHP version, an unversioned `php-fpm.sock` that exists
    // on no modern Debian or Ubuntu. So uploading a certificate did not merely strip
    // a hardened site's security directives (with the panel's own toggles still
    // reading ON, since the DB row is untouched): on a PHP site it took the site
    // OFF THE AIR with a 502.
    //
    // v2.18.0 introduced this compensation for exactly this reason and applied it to
    // provision, renew and force-renew. Upload is the fourth sibling and was missed —
    // a fix to one instance of a pattern owes a grep for the pattern.
    crate::routes::ssl::rebuild_vhost_after_ssl(&state, &agent, id).await;

    let ip = crate::routes::client_ip(&headers);
    crate::services::audit::record_user(
        &state.db, claims.sub, &claims.email, "ssl.upload",
        Some("site"), Some(&domain), None, ip.as_deref(), "warning", claims.key_id,
    ).await;

    Ok(Json(serde_json::json!({ "ok": true })))
}

// ──────────────────────────────────────────────────────────────
// PHP Extensions Manager
// ──────────────────────────────────────────────────────────────

/// GET /api/php/extensions/{version} — List PHP extensions.
pub async fn php_extensions(
    State(_state): State<AppState>,
    AuthUser(_claims): AuthUser,
    ServerScope(_server_id, agent): ServerScope,
    Path(version): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let result = agent.get(&format!("/php/extensions/{version}")).await
        .map_err(|e| agent_error("PHP extensions", e))?;
    Ok(Json(result))
}

/// POST /api/php/extensions/install — Install a PHP extension.
pub async fn install_php_extension(
    State(_state): State<AppState>,
    AuthUser(claims): AuthUser,
    ServerScope(_server_id, agent): ServerScope,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    // Installing a PHP extension is a system/package-level op on the shared server,
    // admin-only exactly like its version-management siblings php_install/php_uninstall.
    if claims.role != "admin" {
        return Err(err(StatusCode::FORBIDDEN, "Admin only"));
    }
    agent.post("/php/extensions/install", Some(body)).await
        .map_err(|e| agent_error("PHP extension", e))?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// POST /api/php/extensions/uninstall — Uninstall a PHP extension (admin only).
pub async fn uninstall_php_extension(
    State(_state): State<AppState>,
    AuthUser(claims): AuthUser,
    ServerScope(_server_id, agent): ServerScope,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if claims.role != "admin" {
        return Err(err(StatusCode::FORBIDDEN, "Admin only"));
    }
    agent.post("/php/extensions/uninstall", Some(body)).await
        .map_err(|e| agent_error("PHP extension", e))?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

// ──────────────────────────────────────────────────────────────
// Environment Variables
// ──────────────────────────────────────────────────────────────

/// GET /api/sites/{id}/env — Read environment variables.
pub async fn get_env_vars(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;
    let result = agent.get(&format!("/nginx/env/{domain}")).await
        .map_err(|e| agent_error("Env vars", e))?;
    Ok(Json(result))
}

/// PUT /api/sites/{id}/env — Write environment variables.
pub async fn set_env_vars(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;
    agent.put(&format!("/nginx/env/{domain}"), body).await
        .map_err(|e| agent_error("Env vars", e))?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// Allowlist of safe raster MIME types accepted from external thumbnail fetches.
/// Deliberately excludes `image/svg+xml` so untrusted remote SVGs can never execute
/// scripts in the panel origin.
fn allowed_thumbnail_raster_ct(raw: &str) -> Option<&'static str> {
    let media_type = raw.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    match media_type.as_str() {
        "image/png" => Some("image/png"),
        "image/jpeg" | "image/jpg" => Some("image/jpeg"),
        "image/webp" => Some("image/webp"),
        "image/gif" => Some("image/gif"),
        "image/x-icon" | "image/vnd.microsoft.icon" => Some("image/x-icon"),
        _ => None,
    }
}

fn thumbnail_cache_dir() -> std::path::PathBuf {
    #[cfg(unix)]
    {
        let preferred = std::env::var("DOCKPANEL_DATA_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::path::PathBuf::from("/var/lib/dockpanel"))
            .join("thumbnails");
        if std::fs::create_dir_all(&preferred).is_ok() {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&preferred, std::fs::Permissions::from_mode(0o700));
            return preferred;
        }
    }
    let fallback = std::env::temp_dir().join("dockpanel_thumbnails_private");
    let _ = std::fs::create_dir_all(&fallback);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&fallback, std::fs::Permissions::from_mode(0o700));
    }
    fallback
}

const MAX_CLOUD_THUMBNAIL_BYTES: usize = 2 * 1024 * 1024;
const CLOUD_THUMBNAIL_RASTER_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const CLOUD_THUMBNAIL_SVG_TTL: Duration = Duration::from_secs(24 * 60 * 60);

/// Returns `true` only for public DNS hostnames suitable for external thumbnail probes.
/// Rejects `localhost`, local/internal suffixes (`.local`, `.test`, `.internal`, `.lan`,
/// `.home.arpa`, `.localdomain`, `.arpa`), single-label names, and all IP literals.
pub(crate) fn is_public_thumbnail_domain(domain: &str) -> bool {
    let trimmed = domain.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return false;
    }
    let without_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);
    let authority = without_scheme.split('/').next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let host_part = if authority.starts_with('[') {
        authority
            .split(']')
            .next()
            .unwrap_or("")
            .trim_start_matches('[')
    } else if authority.matches(':').count() > 1 {
        // Bare IPv6 literal such as ::1
        authority
    } else {
        authority.split(':').next().unwrap_or("")
    };
    let lower = host_part.trim_end_matches('.').to_ascii_lowercase();
    if lower.is_empty() || !lower.contains('.') {
        return false;
    }
    if lower.parse::<std::net::IpAddr>().is_ok() {
        return false;
    }
    if lower == "localhost"
        || lower.ends_with(".localhost")
        || lower.ends_with(".local")
        || lower.ends_with(".test")
        || lower.ends_with(".internal")
        || lower.ends_with(".lan")
        || lower.ends_with(".home.arpa")
        || lower.ends_with(".localdomain")
        || lower.ends_with(".arpa")
    {
        return false;
    }
    is_valid_domain(&lower)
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
    !(lower.contains("<script")
        || lower.contains("javascript:")
        || lower.contains("<foreignobject")
        || lower.contains("<iframe")
        || lower.contains("<object")
        || lower.contains("<embed")
        || lower.contains("data:text/html")
        || has_inline_svg_event_handler(&lower))
}

fn is_thumb_meta_within_ttl(meta: &std::fs::Metadata, ttl: Duration) -> bool {
    meta.modified()
        .ok()
        .and_then(|m| m.elapsed().ok())
        .is_some_and(|age| age < ttl)
}

async fn read_cached_cloud_thumbnail(
    bin_path: &std::path::Path,
    ct_path: &std::path::Path,
) -> Option<(Vec<u8>, &'static str, &'static str)> {
    let (Ok(meta), Ok(bytes), Ok(raw_ct)) = (
        tokio::fs::metadata(bin_path).await,
        tokio::fs::read(bin_path).await,
        tokio::fs::read_to_string(ct_path).await,
    ) else {
        return None;
    };
    if bytes.is_empty() || bytes.len() > MAX_CLOUD_THUMBNAIL_BYTES {
        return None;
    }
    if let Some(ct) = allowed_thumbnail_raster_ct(&raw_ct) {
        if is_thumb_meta_within_ttl(&meta, CLOUD_THUMBNAIL_RASTER_TTL) {
            return Some((bytes, ct, "public, max-age=604800"));
        }
    } else if raw_ct.trim().eq_ignore_ascii_case("image/svg+xml")
        && is_safe_cached_fallback_svg(&bytes)
        && is_thumb_meta_within_ttl(&meta, CLOUD_THUMBNAIL_SVG_TTL)
    {
        return Some((bytes, "image/svg+xml", "public, max-age=86400"));
    }
    None
}

/// GET /api/sites/thumbnail?domain=...&refresh=0|1 — Fetch once & persistently cache a website thumbnail.
pub async fn thumbnail(
    AuthUser(_claims): AuthUser,
    Query(params): Query<HashMap<String, String>>,
) -> axum::response::Response {
    use axum::response::IntoResponse;

    const THUMB_CSP: &str = "default-src 'none'; sandbox";

    let raw_domain = params.get("domain").map(String::as_str).unwrap_or("").trim();
    if raw_domain.is_empty() || raw_domain.contains("..") {
        return (StatusCode::BAD_REQUEST, "Invalid domain").into_response();
    }
    let clean_key = thumbnail_clean_key(raw_domain);
    let force_refresh = params
        .get("refresh")
        .map(|v| {
            let t = v.trim();
            t == "1" || t.eq_ignore_ascii_case("true") || t.eq_ignore_ascii_case("yes")
        })
        .unwrap_or(false);

    let thumb_dir = thumbnail_cache_dir();
    let bin_path = thumb_dir.join(format!("{clean_key}.bin"));
    let ct_path = thumb_dir.join(format!("{clean_key}.ct"));

    if !force_refresh {
        if let Some((bytes, ct, max_age)) = read_cached_cloud_thumbnail(&bin_path, &ct_path).await {
            return (
                [
                    (axum::http::header::CONTENT_TYPE, ct.to_string()),
                    (axum::http::header::CACHE_CONTROL, max_age.to_string()),
                    (axum::http::header::CONTENT_SECURITY_POLICY, THUMB_CSP.to_string()),
                    (axum::http::header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
                ],
                bytes,
            )
                .into_response();
        }
    }

    let c = crate::helpers::http_client();
    let mut fetched: Option<(Vec<u8>, &'static str)> = None;
    if is_public_thumbnail_domain(raw_domain) && is_public_thumbnail_domain(&clean_key) {
        let candidates = [
            format!("https://api.microlink.io?url=https%3A%2F%2F{clean_key}&screenshot=true&meta=false&embed=screenshot.url"),
            format!("https://image.thum.io/get/width/600/crop/400/noanimate/https://{clean_key}"),
            format!("https://unavatar.io/{clean_key}?fallback=false"),
            format!("https://www.google.com/s2/favicons?domain={clean_key}&sz=128"),
        ];
        let mut set = tokio::task::JoinSet::new();
        for url in candidates {
            let client = c.clone();
            set.spawn(async move {
                let resp = client
                    .get(&url)
                    .header(reqwest::header::USER_AGENT, "DockPanel-ThumbnailFetcher/1.0")
                    .timeout(Duration::from_millis(2500))
                    .send()
                    .await
                    .ok()?;
                if !resp.status().is_success() {
                    return None;
                }
                if resp
                    .content_length()
                    .is_some_and(|len| len as usize > MAX_CLOUD_THUMBNAIL_BYTES)
                {
                    return None;
                }
                let ct = resp
                    .headers()
                    .get(reqwest::header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .and_then(allowed_thumbnail_raster_ct)?;
                let b = resp.bytes().await.ok()?;
                if b.len() > 256 && b.len() <= MAX_CLOUD_THUMBNAIL_BYTES {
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

    let (bytes, ct, max_age) = if let Some((b, ct)) = fetched {
        let _ = tokio::fs::write(&bin_path, &b).await;
        let _ = tokio::fs::write(&ct_path, ct).await;
        (b, ct, "public, max-age=604800")
    } else {
        let esc = |s: &str| {
            s.replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('"', "&quot;")
                .replace('\'', "&#39;")
        };
        let initial = esc(raw_domain.chars().next().map(|c| c.to_ascii_uppercase().to_string()).as_deref().unwrap_or("W"));
        let dom_esc = esc(raw_domain);
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="600" height="320" viewBox="0 0 600 320"><rect width="600" height="320" fill="#0f172a"/><rect x="34" y="64" width="62" height="62" rx="14" fill="#ea580c"/><text x="65" y="106" text-anchor="middle" font-family="sans-serif" font-size="30" font-weight="700" fill="#ffffff">{initial}</text><text x="114" y="102" font-family="sans-serif" font-size="22" font-weight="700" fill="#f8fafc">{dom_esc}</text></svg>"##
        );
        let svg_bytes = svg.into_bytes();
        let _ = tokio::fs::write(&bin_path, &svg_bytes).await;
        let _ = tokio::fs::write(&ct_path, "image/svg+xml").await;
        (svg_bytes, "image/svg+xml", "public, max-age=86400")
    };

    (
        [
            (axum::http::header::CONTENT_TYPE, ct.to_string()),
            (axum::http::header::CACHE_CONTROL, max_age.to_string()),
            (axum::http::header::CONTENT_SECURITY_POLICY, THUMB_CSP.to_string()),
            (axum::http::header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
        ],
        bytes,
    )
        .into_response()
}

/// Per-site RAII guard preventing concurrent domain renames on the same site.
pub(crate) struct RenameLockGuard {
    locks: Arc<Mutex<HashSet<Uuid>>>,
    site_id: Uuid,
}

impl RenameLockGuard {
    pub(crate) fn try_acquire(
        locks: &Arc<Mutex<HashSet<Uuid>>>,
        site_id: Uuid,
    ) -> Result<Self, ApiError> {
        let mut guard = locks.lock().unwrap_or_else(|e| e.into_inner());
        if !guard.insert(site_id) {
            return Err(err(
                StatusCode::CONFLICT,
                "A domain rename is already in progress for this site",
            ));
        }
        Ok(Self {
            locks: Arc::clone(locks),
            site_id,
        })
    }
}

impl Drop for RenameLockGuard {
    fn drop(&mut self) {
        let mut guard = self.locks.lock().unwrap_or_else(|e| e.into_inner());
        guard.remove(&self.site_id);
    }
}

fn thumbnail_clean_key(raw_domain: &str) -> String {
    raw_domain
        .to_ascii_lowercase()
        .trim_start_matches("http://")
        .trim_start_matches("https://")
        .split('/')
        .next()
        .unwrap_or("site")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn invalidate_wp_detect_cache(
    cache: &Arc<Mutex<crate::WpDetectCache>>,
    server_id: Option<Uuid>,
    domain: &str,
) {
    let Some(sid) = server_id else {
        return;
    };
    let clean = domain.trim().to_ascii_lowercase();
    if clean.is_empty() {
        return;
    }
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    guard.entries.remove(&(sid, clean));
}

async fn invalidate_cloud_thumbnails_for_domain(domain: &str) {
    let clean_key = thumbnail_clean_key(domain);
    let thumb_dir = thumbnail_cache_dir();
    let _ = tokio::fs::remove_file(thumb_dir.join(format!("{clean_key}.bin"))).await;
    let _ = tokio::fs::remove_file(thumb_dir.join(format!("{clean_key}.ct"))).await;
}

#[derive(Debug, Clone, serde::Serialize)]
struct RenameStepRecord {
    step: String,
    status: String,
    detail: String,
}

fn push_step(steps: &mut Vec<RenameStepRecord>, step: &str, status: &str, detail: impl Into<String>) {
    steps.push(RenameStepRecord {
        step: step.to_string(),
        status: status.to_string(),
        detail: detail.into(),
    });
}

#[derive(Debug, serde::Serialize)]
struct RenamePreflightImpacts {
    backups_count: i64,
    crons_count: i64,
    mail_domains_count: i64,
    dns_zones_count: i64,
    cdn_zones_count: i64,
    has_password_protection: bool,
    has_waf_modsec: bool,
    has_redirects: bool,
    has_wp_hardening: bool,
    has_fastcgi_cache: bool,
    has_systemd_unit: bool,
    has_sftp_chroot: bool,
    has_wp_auto_update_cron: bool,
    is_staging_site: bool,
    monitors_with_custom_paths: i64,
    ssl_challenge: Option<String>,
    ssl_cert_subject: Option<String>,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct AgentPreflightImpacts {
    wordpress_detected: bool,
    is_multisite: bool,
    env_file_detected: bool,
    has_wp_hardening: bool,
    has_modsecurity: bool,
    has_fastcgi_cache: bool,
    has_password_protection: bool,
    has_redirects: bool,
    has_app_service: bool,
    has_sftp_jail: bool,
    has_wp_auto_update_cron: bool,
}

fn parse_agent_preflight_impacts(imp: Option<&serde_json::Value>) -> AgentPreflightImpacts {
    let flag = |key: &str| {
        imp.and_then(|o| o.get(key))
            .and_then(|b| b.as_bool())
            .unwrap_or(false)
    };
    AgentPreflightImpacts {
        wordpress_detected: flag("wordpress_detected"),
        is_multisite: flag("is_multisite"),
        env_file_detected: flag("env_file_detected"),
        has_wp_hardening: flag("has_wp_hardening"),
        has_modsecurity: flag("has_modsecurity"),
        has_fastcgi_cache: flag("has_fastcgi_cache"),
        has_password_protection: flag("has_password_protection"),
        has_redirects: flag("has_redirects"),
        has_app_service: flag("has_app_service"),
        has_sftp_jail: flag("has_sftp_jail"),
        has_wp_auto_update_cron: flag("has_wp_auto_update_cron"),
    }
}

#[derive(Debug, serde::Serialize)]
struct RenamePreflightResponse {
    valid: bool,
    current_domain: String,
    normalized_domain: String,
    is_custom_root: bool,
    default_move_directory: bool,
    wordpress_detected: bool,
    is_multisite: bool,
    env_file_detected: bool,
    ssl_enabled: bool,
    blockers: Vec<String>,
    warnings: Vec<String>,
    impacts: RenamePreflightImpacts,
}

#[derive(Debug, serde::Serialize)]
struct RenameDomainResponse {
    #[serde(flatten)]
    site: Site,
    ok: bool,
    old_domain: String,
    new_domain: String,
    steps: Vec<RenameStepRecord>,
    backup_filename: Option<String>,
    warnings: Vec<String>,
    ssl_status: String,
}

#[derive(sqlx::FromRow)]
struct CronCommandRow {
    id: Uuid,
    command: String,
}

/// Normalize an optional site `root_path`, treating whitespace-only strings and
/// the default `/var/www` base (with or without trailing slashes) as `None`.
fn normalize_site_root_path(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim().trim_end_matches('/');
    if trimmed.is_empty() || trimmed == "/var/www" {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Resolve the site directory to persist and pass to the agent during a rename.
///
/// When a standard site (`root_path = None`) keeps its directory in place
/// (`move_directory = false`), pin it to `/var/www/{old_domain}` (the site
/// directory, not `/public`) so the agent renders `root` without double-appending
/// `/{new_domain}` and can still find `wp-config.php` / `.env` at either the
/// site root or `public/` (and `pub/` for Magento).
fn resolve_rename_root_path(
    existing_root: Option<&str>,
    old_domain: &str,
    move_directory: bool,
) -> Option<String> {
    let default_old_dir = format!("/var/www/{old_domain}");
    match normalize_site_root_path(existing_root) {
        Some(custom) => {
            if move_directory
                && (custom == default_old_dir
                    || custom == format!("{default_old_dir}/public")
                    || custom == format!("{default_old_dir}/pub"))
            {
                None
            } else {
                Some(custom)
            }
        }
        None if !move_directory => Some(default_old_dir),
        None => None,
    }
}

fn apply_root_to_nginx_body(body: &mut serde_json::Value, root: Option<&str>) {
    if let Some(r) = root {
        body["root"] = serde_json::json!(r);
    } else if let Some(obj) = body.as_object_mut() {
        obj.remove("root");
    }
}

fn build_rename_rollback_payload(
    site: &crate::models::Site,
    old_domain: &str,
    move_directory: bool,
    rewrite_urls: bool,
) -> serde_json::Value {
    let rollback_root =
        resolve_rename_root_path(site.root_path.as_deref(), old_domain, move_directory);
    let mut rollback_config = build_nginx_body(site);
    apply_root_to_nginx_body(&mut rollback_config, rollback_root.as_deref());
    serde_json::json!({
        "new_domain": old_domain,
        "move_directory": move_directory,
        "root_path": rollback_root,
        "site_config": rollback_config,
        "add_old_domain_redirect": false,
        "rewrite_urls": rewrite_urls,
    })
}

fn merge_agent_rename_feedback(
    agent_res: &serde_json::Value,
    steps: &mut Vec<RenameStepRecord>,
    warnings: &mut Vec<String>,
) {
    merge_agent_rename_feedback_with_prefix(agent_res, None, steps, warnings);
}

fn merge_agent_rename_feedback_with_prefix(
    agent_res: &serde_json::Value,
    step_prefix: Option<&str>,
    steps: &mut Vec<RenameStepRecord>,
    warnings: &mut Vec<String>,
) {
    if let Some(arr) = agent_res.get("steps").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(step_name) = item.get("step").and_then(|v| v.as_str()) {
                let status = item
                    .get("status")
                    .and_then(|v| v.as_str())
                    .unwrap_or("done");
                let detail = item
                    .get("detail")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                match step_prefix {
                    Some(prefix) => {
                        let prefixed = format!("{prefix}{step_name}");
                        push_step(steps, &prefixed, status, detail);
                    }
                    None => push_step(steps, step_name, status, detail),
                }
            }
        }
    }
    if let Some(arr) = agent_res.get("warnings").and_then(|v| v.as_array()) {
        for w in arr {
            if let Some(msg) = w.as_str() {
                if !msg.is_empty() && !warnings.iter().any(|existing| existing == msg) {
                    warnings.push(msg.to_string());
                }
            }
        }
    }
}

/// PUT /api/sites/{id}/domain — Rename a site's domain safely with locking, artifact sync & rollback.
pub async fn rename_domain(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if claims.role == "client" {
        return Err(err(
            StatusCode::FORBIDDEN,
            "Clients cannot rename site domains",
        ));
    }

    // Get current site
    let site: crate::models::Site = sqlx::query_as(
        SITE_FOR_CALLER_ALL.as_str(),
    )
    .bind(id)
    .bind(claims.sub)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| internal_error("rename domain", e))?
    .ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;

    let _rename_guard = RenameLockGuard::try_acquire(&state.rename_locks, id)?;

    // ⚠ The scope binding this replaces was spelled `_server_id` and was NOT unused —
    // the underscore silenced the warning while the value was still being passed to
    // the claim check below. Renaming a domain rewrites this site's vhost, so both
    // the check and the write have to name the host the row does.
    let agent =
        crate::helpers::agent_for_site_server(&state, site.server_id, &site.domain).await?;
    let requested = body
        .get("new_domain")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();

    // Format, reserved, and every owner — including Docker apps, whose domain the
    // panel could not see before and which the agent's 8-step rename below would
    // have walked straight over (it checks that the SOURCE vhost exists and never
    // that the DESTINATION is free).
    let new_domain = domain_claim::ensure_claimable(
        &state.db,
        &state.agents,
        &requested,
        &headers,
        domain_claim::Holder::Site(id),
        &claims.role,
    )
    .await?;

    if new_domain == domain_claim::normalise(&site.domain) {
        return Err(err(StatusCode::BAD_REQUEST, "New domain is the same as current domain"));
    }

    let is_custom_root = normalize_site_root_path(site.root_path.as_deref()).is_some();
    let create_backup = body
        .get("create_backup")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let move_directory = body
        .get("move_directory")
        .and_then(|v| v.as_bool())
        .unwrap_or(!is_custom_root);
    let rewrite_urls = body
        .get("rewrite_urls")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let reissue_ssl = body
        .get("reissue_ssl")
        .or_else(|| body.get("regenerate_ssl"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let add_old_domain_redirect = body
        .get("add_old_domain_redirect")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    // Call agent to rename nginx config, site dir, logs
    let old_domain = site.domain.clone();
    let mut steps: Vec<RenameStepRecord> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    push_step(
        &mut steps,
        "preflight",
        "done",
        format!("Validated target domain {new_domain}"),
    );

    let mut backup_filename: Option<String> = None;
    if create_backup {
        let created = crate::routes::backups::create_sync_backup_for_site(
            &state,
            &agent,
            id,
            &old_domain,
            "pre-rename",
        )
        .await?;
        push_step(
            &mut steps,
            "pre_rename_backup",
            "done",
            format!("Created pre-rename backup {created}"),
        );
        backup_filename = Some(created);
    }

    // An agent older than the carry release renames the vhost, the webroot, the
    // certificates, the logs, the pools and the jail — and silently leaves every
    // backup tree behind under the old name. It answers success either way, so
    // there is nothing in the response to notice. Refuse instead, and only for a
    // site that actually has archives to lose: a site with none renames on any
    // agent, which is what keeps a mid-upgrade fleet usable.
    let backup_rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM backups WHERE site_id = $1")
        .bind(id)
        .fetch_one(&state.db)
        .await
        .unwrap_or(0);
    let agent_carries_backups = if backup_rows > 0 {
        let reported = agent
            .get("/health")
            .await
            .ok()
            .and_then(|v| v.get("version").and_then(|s| s.as_str()).map(str::to_string));
        let carries = crate::services::panel_update::semver_key(reported.as_deref())
            >= crate::services::panel_update::semver_key(Some(BACKUP_CARRY_MIN_AGENT));
        if !carries {
            return Err(err(
                StatusCode::PRECONDITION_FAILED,
                &format!(
                    "This site has {backup_rows} backup(s) and the agent on its server reports \
                     {}, which does not move a site's archives when the domain changes — they \
                     would be left on disk under {old_domain} where nothing can restore them. \
                     Update that server's agent to {BACKUP_CARRY_MIN_AGENT} or later, then \
                     rename.",
                    reported.as_deref().unwrap_or("an unknown version"),
                ),
            ));
        }
        true
    } else {
        false
    };

    let mut preview_site = site.clone();
    preview_site.domain = new_domain.clone();
    let old_ssl_prefix = format!("/etc/dockpanel/ssl/{old_domain}/");
    let cert_was_site_own = preview_site
        .ssl_cert_path
        .as_deref()
        .is_some_and(|p| p.starts_with(&old_ssl_prefix));
    if cert_was_site_own {
        preview_site.ssl_cert_path =
            Some(format!("/etc/dockpanel/ssl/{new_domain}/fullchain.pem"));
        preview_site.ssl_key_path = Some(format!("/etc/dockpanel/ssl/{new_domain}/privkey.pem"));
    }
    let effective_root =
        resolve_rename_root_path(site.root_path.as_deref(), &old_domain, move_directory);
    let mut site_config = build_nginx_body(&preview_site);
    apply_root_to_nginx_body(&mut site_config, effective_root.as_deref());

    if add_old_domain_redirect && !site.enabled {
        warnings.push(
            "Skipped adding 301 redirect from old domain because the site is currently disabled"
                .to_string(),
        );
    }

    let agent_res = agent
        .post_long(
            &format!("/nginx/sites/{old_domain}/rename"),
            Some(serde_json::json!({
                "new_domain": new_domain,
                "move_directory": move_directory,
                "root_path": effective_root,
                "site_config": site_config,
                "add_old_domain_redirect": add_old_domain_redirect && site.enabled,
                "rewrite_urls": rewrite_urls,
            })),
            240,
        )
        .await
        .map_err(|e| agent_error("Domain rename", e))?;

    merge_agent_rename_feedback(&agent_res, &mut steps, &mut warnings);

    let new_root_path = effective_root;

    // Update site record.
    //
    // ⛔ `ssl_cert_path`/`ssl_key_path` MUST move with the domain. The agent has
    // just renamed `/etc/dockpanel/ssl/{old}` to `{new}` (or copied it, when the
    // directory is shared), and this statement used to write the domain alone —
    // so a renamed site kept a path naming a directory it no longer uses, for
    // ever, since no renewal door rewrites the column either. That is not
    // cosmetic: `build_nginx_body` sends `ssl_cert_path` verbatim to the agent on
    // the next full vhost rebuild, so an unrelated later edit re-pointed nginx at
    // a directory that is gone.
    //
    // ⚠ Scoped to the site's OWN directory on purpose. A site whose certificate
    // is a DNS-01 wildcard has `ssl_cert_path` naming the ZONE, which the agent
    // does not touch on rename and which must not be rewritten to the new name —
    // that path is correct exactly as it stands. The `LIKE` therefore matches
    // only a path under the OLD domain's own directory.
    let db_update = sqlx::query(
        "UPDATE sites SET domain = $1, \
         root_path = $5, \
         ssl_cert_path = CASE WHEN ssl_cert_path LIKE $3 \
             THEN '/etc/dockpanel/ssl/' || $1 || '/fullchain.pem' ELSE ssl_cert_path END, \
         ssl_key_path = CASE WHEN ssl_key_path LIKE $4 \
             THEN '/etc/dockpanel/ssl/' || $1 || '/privkey.pem' ELSE ssl_key_path END, \
         ssl_cert_subject = CASE WHEN ssl_cert_path LIKE $3 THEN NULL ELSE ssl_cert_subject END, \
         ssl_renewal_at = CASE WHEN ssl_cert_path LIKE $3 THEN NULL ELSE ssl_renewal_at END, \
         ssl_renewal_checked_at = CASE WHEN ssl_cert_path LIKE $3 THEN NULL ELSE ssl_renewal_checked_at END, \
         ssl_dns_zone_id = CASE WHEN ssl_cert_path LIKE $3 THEN NULL ELSE ssl_dns_zone_id END, \
         updated_at = NOW() WHERE id = $2",
    )
    .bind(&new_domain)
    .bind(id)
    .bind(format!("/etc/dockpanel/ssl/{old_domain}/%"))
    .bind(format!("/etc/dockpanel/ssl/{old_domain}/%"))
    .bind(&new_root_path)
    .execute(&state.db)
    .await;

    if let Err(db_err) = db_update {
        tracing::error!(
            "Rename {old_domain} -> {new_domain}: DB update failed ({db_err}); attempting agent rollback"
        );
        let rollback_payload =
            build_rename_rollback_payload(&site, &old_domain, move_directory, rewrite_urls);
        let rb_res = agent
            .post_long(
                &format!("/nginx/sites/{new_domain}/rename"),
                Some(rollback_payload),
                240,
            )
            .await;
        let (rolled_back, rollback_error) = match rb_res {
            Ok(rb_body) => {
                push_step(
                    &mut steps,
                    "rollback",
                    "done",
                    format!("Rolled back server artifacts from {new_domain} to {old_domain}"),
                );
                let steps_before_rb = steps.len();
                merge_agent_rename_feedback_with_prefix(
                    &rb_body,
                    Some("rollback_"),
                    &mut steps,
                    &mut warnings,
                );
                if rewrite_urls {
                    let rb_rewrite_warned = steps[steps_before_rb..].iter().any(|s| {
                        s.step.starts_with("rollback_rewrite_") && s.status != "done"
                    });
                    let url_warn = if rb_rewrite_warned {
                        "Database commit failed; URL rewrite reversal reported warnings — verify WordPress/app URLs."
                    } else {
                        "Database commit failed; URL rewrites were reversed — verify WordPress/app URLs if mixed strings existed."
                    };
                    warnings.push(url_warn.to_string());
                    push_step(&mut steps, "rollback_urls", "warn", url_warn);
                }
                (true, None)
            }
            Err(rb_e) => {
                let msg = format!("Automatic rollback failed: {rb_e}");
                push_step(&mut steps, "rollback", "error", &msg);
                tracing::error!(
                    "CRITICAL: rename DB update failed ({db_err}) and automatic rollback from {new_domain} to {old_domain} ALSO failed: {rb_e}"
                );
                (false, Some(msg))
            }
        };
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({
                "error": format!("Database update failed after rename: {db_err}"),
                "rolled_back": rolled_back,
                "rollback_error": rollback_error,
                "warnings": warnings,
                "steps": steps,
            })),
        ));
    }

    push_step(
        &mut steps,
        "db_commit",
        "done",
        format!("Updated site domain record to {new_domain}"),
    );

    if let Some(sid) = site.server_id {
        invalidate_disk_usage_cache(&state.disk_usage_cache, sid);
    }
    invalidate_wp_detect_cache(&state.wp_detect_cache, site.server_id, &old_domain);
    invalidate_wp_detect_cache(&state.wp_detect_cache, site.server_id, &new_domain);
    invalidate_cloud_thumbnails_for_domain(&old_domain).await;
    invalidate_cloud_thumbnails_for_domain(&new_domain).await;

    // The agent renamed each archive's `{old}-` prefix to `{new}-` as part of the
    // carry, so the rows have to follow or every filename in them names a file
    // that is no longer there. Both sides derive the same prefix from the same
    // two domains, so this is a mirror of the move rather than a guess about it.
    if agent_carries_backups {
        let renamed_rows = sqlx::query(
            "UPDATE backups SET filename = $1 || substring(filename from $3) \
             WHERE site_id = $2 AND filename LIKE $4",
        )
        .bind(format!("{new_domain}-"))
        .bind(id)
        .bind(old_domain.len() as i32 + 2)
        .bind(format!("{old_domain}-%"))
        .execute(&state.db)
        .await;
        match renamed_rows {
            Ok(r) => tracing::info!(
                "Rename {old_domain} to {new_domain}: re-prefixed {} backup row(s)",
                r.rows_affected()
            ),
            Err(e) => tracing::error!(
                "Rename {old_domain} to {new_domain}: the archives moved but their rows could \
                 not be re-prefixed ({e}). Every backup row for this site now names a file that \
                 is not there."
            ),
        }

        if let Some(ref prev_name) = backup_filename {
            let old_prefix = format!("{old_domain}-");
            if let Some(rest) = prev_name.strip_prefix(&old_prefix) {
                backup_filename = Some(format!("{new_domain}-{rest}"));
            }
        }

        // The carry is the one step of the rename whose success the panel can
        // check from the outside, and the check is version-independent: if
        // anything is still listed under the old name, something was left behind.
        match agent.get(&format!("/backups/{old_domain}/list")).await {
            Ok(v) => {
                // The agent answers this one with a bare array, not an object
                // wrapping a `backups` key. Reading a key that is not there
                // would make this check report "nothing left behind" for every
                // input it will ever see.
                let left = v.as_array().map(|a| a.len()).unwrap_or(0);
                if left > 0 {
                    tracing::error!(
                        "Rename {old_domain} to {new_domain} completed, but the agent still \
                         lists {left} backup(s) under {old_domain} — the carry did not take \
                         everything and those archives are unreachable from the panel."
                    );
                    warnings.push(format!(
                        "{left} backup archive(s) were still listed under {old_domain}"
                    ));
                }
            }
            Err(e) => tracing::warn!(
                "Could not confirm the backup carry for {old_domain}: {e}"
            ),
        }
    }

    let _ = sqlx::query("UPDATE wp_vuln_scans SET domain = $1 WHERE site_id = $2")
        .bind(&new_domain)
        .bind(id)
        .execute(&state.db)
        .await;

    // Update monitors linked to this site.
    //
    // Keep whatever scheme the monitor already had. This used to rebuild the URL
    // as `https://{new_domain}` unconditionally, which is not a rename — it also
    // switched the monitor onto a scheme nobody asked it to check. That is wrong
    // for a site with no certificate, and it is not recoverable from
    // `sites.ssl_enabled` either, because a monitor's URL is editable by hand
    // from the Monitors screen. A domain rename should change the domain.
    sqlx::query(
        "UPDATE monitors SET name = $1, \
         url = CASE WHEN url LIKE 'http://%' THEN 'http://' || $1 ELSE 'https://' || $1 END \
             || COALESCE(substring(url from '^https?://[^/?#]+([/?#].*)$'), '') \
         WHERE site_id = $2",
    )
    .bind(&new_domain)
    .bind(id)
    .execute(&state.db)
    .await
    .ok();

    // Update status page components — the mutating twin of the unscoped delete
    // in `remove`, and the same fix: without `user_id` a rename renamed every
    // other account's component that shared the old domain string.
    sqlx::query("UPDATE status_page_components SET name = $1 WHERE name = $2 AND user_id = $3")
        .bind(&new_domain)
        .bind(&old_domain)
        .bind(site.user_id)
        .execute(&state.db)
        .await
        .ok();

    if rewrite_urls && move_directory {
        let old_root = format!("/var/www/{old_domain}");
        let new_root = format!("/var/www/{new_domain}");
        let cron_rows: Vec<CronCommandRow> =
            sqlx::query_as("SELECT id, command FROM crons WHERE site_id = $1")
                .bind(id)
                .fetch_all(&state.db)
                .await
                .unwrap_or_default();
        let mut updated_crons = 0usize;
        for row in cron_rows {
            if row.command.contains(&old_root) {
                let updated_cmd = row.command.replace(&old_root, &new_root);
                if sqlx::query("UPDATE crons SET command = $1, updated_at = NOW() WHERE id = $2")
                    .bind(&updated_cmd)
                    .bind(row.id)
                    .execute(&state.db)
                    .await
                    .is_ok()
                {
                    updated_crons += 1;
                }
            }
        }
        if updated_crons > 0 {
            if let Err(e) = crate::routes::crons::sync_crons_for_site(&state.db, &agent, id).await {
                warnings.push(format!(
                    "Updated {updated_crons} cron job(s) in database but failed to sync crontab: {e:?}"
                ));
            }
            push_step(
                &mut steps,
                "crons_rewrite",
                "done",
                format!("Updated {updated_crons} cron job path(s)"),
            );
        } else {
            push_step(
                &mut steps,
                "crons_rewrite",
                "skipped",
                "No cron jobs referenced the old document root",
            );
        }
    }

    let updated_site: Site = sqlx::query_as("SELECT * FROM sites WHERE id = $1")
        .bind(id)
        .fetch_optional(&state.db)
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| preview_site.clone());

    let mut ssl_status = if !updated_site.ssl_enabled {
        "none".to_string()
    } else if matches!(
        updated_site.ssl_challenge.as_deref(),
        Some("dns-01") | Some("dns01")
    ) {
        "dns01_kept".to_string()
    } else {
        "kept_old_san".to_string()
    };

    if reissue_ssl
        && updated_site.ssl_enabled
        && !matches!(
            updated_site.ssl_challenge.as_deref(),
            Some("dns-01") | Some("dns01")
        )
    {
        match crate::routes::ssl::renew_for_site(&state, &updated_site, claims.sub, &claims.email)
            .await
        {
            Ok(_) => {
                ssl_status = "reissued".to_string();
                push_step(
                    &mut steps,
                    "reissue_ssl",
                    "done",
                    format!("Issued new HTTP-01 SSL certificate for {new_domain}"),
                );
            }
            Err((_st, Json(err_val))) => {
                let reason = err_val
                    .get("error")
                    .and_then(|v| v.as_str())
                    .unwrap_or("SSL re-issue failed");
                ssl_status = "reissue_failed".to_string();
                let warn_msg = format!(
                    "Domain renamed successfully, but SSL certificate re-issue for {new_domain} failed ({reason}). Once DNS points to this server, renew SSL from the site's SSL tab."
                );
                warnings.push(warn_msg.clone());
                push_step(&mut steps, "reissue_ssl", "warn", warn_msg);
            }
        }
    } else if updated_site.ssl_enabled && ssl_status == "kept_old_san" {
        warnings.push(format!(
            "Moved existing SSL certificate still only covers {old_domain} until re-issued for {new_domain}"
        ));
    }

    let final_site: Site = sqlx::query_as("SELECT * FROM sites WHERE id = $1")
        .bind(id)
        .fetch_optional(&state.db)
        .await
        .ok()
        .flatten()
        .unwrap_or(updated_site);

    tracing::info!("Domain renamed: {old_domain} → {new_domain}");
    activity::log_activity(
        &state.db, claims.sub, &claims.email, "site.rename_domain",
        Some("site"), Some(&new_domain), Some(&old_domain), None,
        claims.key_id,
    ).await;

    notifications::notify_panel(&state.db, Some(claims.sub),
        &format!("Domain renamed: {old_domain} → {new_domain}"),
        "Site domain has been updated", "info", "site", Some(&format!("/sites/{id}")),
    ).await;

    let response = RenameDomainResponse {
        site: final_site,
        ok: true,
        old_domain,
        new_domain,
        steps,
        backup_filename,
        warnings,
        ssl_status,
    };
    let value = serde_json::to_value(response)
        .map_err(|e| internal_error("serialize domain rename response", e))?;
    Ok(Json(value))
}

/// POST /api/sites/{id}/domain/preflight — Check blockers, warnings & impacts before domain rename.
pub async fn rename_domain_preflight(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if claims.role == "client" {
        return Err(err(
            StatusCode::FORBIDDEN,
            "Clients cannot rename site domains",
        ));
    }

    let site: crate::models::Site = sqlx::query_as(SITE_FOR_CALLER_ALL.as_str())
        .bind(id)
        .bind(claims.sub)
        .fetch_optional(&state.db)
        .await
        .map_err(|e| internal_error("rename preflight", e))?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;

    let agent =
        crate::helpers::agent_for_site_server(&state, site.server_id, &site.domain).await?;

    let requested = body
        .get("new_domain")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let mut normalized_domain = domain_claim::normalise(&requested);
    let is_custom_root = normalize_site_root_path(site.root_path.as_deref()).is_some();
    let default_move_directory = !is_custom_root;
    let move_directory = body
        .get("move_directory")
        .and_then(|v| v.as_bool())
        .unwrap_or(default_move_directory);

    let mut blockers: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    if normalized_domain.is_empty() {
        blockers.push("New domain is required".to_string());
    } else if normalized_domain == domain_claim::normalise(&site.domain) {
        blockers.push("New domain is the same as current domain".to_string());
    } else {
        match domain_claim::ensure_claimable(
            &state.db,
            &state.agents,
            &requested,
            &headers,
            domain_claim::Holder::Site(id),
            &claims.role,
        )
        .await
        {
            Ok(canon) => normalized_domain = canon,
            Err((_st, Json(err_val))) => {
                let msg = err_val
                    .get("error")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Target domain cannot be claimed")
                    .to_string();
                blockers.push(msg);
            }
        }
    }

    let backups_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM backups WHERE site_id = $1")
        .bind(id)
        .fetch_one(&state.db)
        .await
        .unwrap_or(0);
    if backups_count > 0 {
        let reported = agent
            .get("/health")
            .await
            .ok()
            .and_then(|v| v.get("version").and_then(|s| s.as_str()).map(str::to_string));
        let carries = crate::services::panel_update::semver_key(reported.as_deref())
            >= crate::services::panel_update::semver_key(Some(BACKUP_CARRY_MIN_AGENT));
        if !carries {
            blockers.push(format!(
                "This site has {backups_count} backup(s), and the server's agent ({}) is older than {BACKUP_CARRY_MIN_AGENT} so backup archives cannot be migrated yet.",
                reported.as_deref().unwrap_or("unknown"),
            ));
        }
    }

    let mail_domains_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM mail_domains WHERE lower(domain) = lower($1) AND ($2::uuid IS NULL OR server_id = $2)",
    )
    .bind(&site.domain)
    .bind(site.server_id)
    .fetch_one(&state.db)
    .await
    .unwrap_or(0);
    if mail_domains_count > 0 {
        warnings.push(format!(
            "Mail domain {} exists on this server. Non-admin mailbox owner access is keyed on the site's domain name and will be revoked after renaming {}.",
            site.domain, site.domain
        ));
    }

    let crons_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM crons WHERE site_id = $1 AND (command LIKE $2 OR command LIKE $3)",
    )
    .bind(id)
    .bind(format!("%/var/www/{}%", site.domain))
    .bind(format!("%{}%", site.domain))
    .fetch_one(&state.db)
    .await
    .unwrap_or(0);
    if crons_count > 0 {
        warnings.push(format!(
            "{crons_count} scheduled cron job(s) reference {} or its directory path; enable URL/path rewriting or review cron commands after rename.",
            site.domain
        ));
    }

    let dns_zones_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM dns_zones WHERE user_id = $1 AND lower(domain) = lower($2)",
    )
    .bind(site.user_id)
    .bind(&site.domain)
    .fetch_one(&state.db)
    .await
    .unwrap_or(0);
    if dns_zones_count > 0 {
        warnings.push(format!(
            "Cloudflare DNS zone for {} is configured in DNS Manager and will not be automatically renamed.",
            site.domain
        ));
    }

    let cdn_zones_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM cdn_zones WHERE user_id = $1 AND lower(domain) = lower($2)",
    )
    .bind(site.user_id)
    .bind(&site.domain)
    .fetch_one(&state.db)
    .await
    .unwrap_or(0);
    if cdn_zones_count > 0 {
        warnings.push(format!(
            "CDN zone configuration for {} will keep referencing the old hostname until updated.",
            site.domain
        ));
    }

    let monitors_with_custom_paths: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM monitors WHERE site_id = $1 AND length(COALESCE(substring(url from '^https?://[^/?#]+([/?#].*)$'), '')) > 1",
    )
    .bind(id)
    .fetch_one(&state.db)
    .await
    .unwrap_or(0);

    if site.parent_site_id.is_some() {
        warnings.push(
            "This is a staging site linked to a parent site; renaming it changes its domain while preserving its parent link."
                .to_string(),
        );
    }

    if site.ssl_enabled {
        if matches!(site.ssl_challenge.as_deref(), Some("dns-01") | Some("dns01")) {
            let subj = site
                .ssl_cert_subject
                .as_deref()
                .unwrap_or(site.domain.as_str());
            warnings.push(format!(
                "This site uses a DNS-01 certificate issued for {subj}; confirm whether it covers {normalized_domain} or issue a new certificate after rename."
            ));
        } else {
            warnings.push(format!(
                "Current SSL certificate only covers {} and will show a browser warning on {} until re-issued.",
                site.domain, normalized_domain
            ));
        }
    }

    let mut wordpress_detected = false;
    let mut is_multisite = false;
    let mut env_file_detected = false;
    let mut has_password_protection = false;
    let mut has_waf_modsec = false;
    let mut has_redirects = false;
    let mut has_wp_hardening = false;
    let mut has_fastcgi_cache = false;
    let mut has_systemd_unit = false;
    let mut has_sftp_chroot = site.sftp_enabled;
    let mut has_wp_auto_update_cron = false;

    if !normalized_domain.is_empty() && normalized_domain != domain_claim::normalise(&site.domain) {
        match agent
            .post(
                &format!("/nginx/sites/{}/rename-preflight", site.domain),
                Some(serde_json::json!({
                    "new_domain": normalized_domain,
                    "move_directory": move_directory,
                    "root_path": normalize_site_root_path(site.root_path.as_deref()),
                })),
            )
            .await
        {
            Ok(v) => {
                if let Some(arr) = v.get("blockers").and_then(|b| b.as_array()) {
                    for b in arr {
                        if let Some(msg) = b.as_str() {
                            if !msg.is_empty() && !blockers.iter().any(|x| x == msg) {
                                blockers.push(msg.to_string());
                            }
                        }
                    }
                }
                if let Some(arr) = v.get("warnings").and_then(|w| w.as_array()) {
                    for w in arr {
                        if let Some(msg) = w.as_str() {
                            if !msg.is_empty() && !warnings.iter().any(|x| x == msg) {
                                warnings.push(msg.to_string());
                            }
                        }
                    }
                }
                let parsed = parse_agent_preflight_impacts(v.get("impacts"));
                wordpress_detected = parsed.wordpress_detected;
                is_multisite = parsed.is_multisite;
                env_file_detected = parsed.env_file_detected;
                has_wp_hardening = parsed.has_wp_hardening;
                has_waf_modsec = parsed.has_modsecurity;
                has_fastcgi_cache = parsed.has_fastcgi_cache;
                has_password_protection = parsed.has_password_protection;
                has_redirects = parsed.has_redirects;
                has_systemd_unit = parsed.has_app_service;
                has_sftp_chroot = has_sftp_chroot || parsed.has_sftp_jail;
                has_wp_auto_update_cron = parsed.has_wp_auto_update_cron;
            }
            Err(crate::services::agent::AgentError::NotFound(_))
            | Err(crate::services::agent::AgentError::Status(404, _)) => {
                warnings.push(
                    "Server agent does not expose rename preflight yet; disk collision checks will run when renaming."
                        .to_string(),
                );
                wordpress_detected = resolve_site_is_wordpress_with_agent(
                    &state.wp_detect_cache,
                    &site,
                    Some(agent.clone()),
                )
                .await
                .unwrap_or(false);
            }
            Err(e) => {
                blockers.push(format!("Agent preflight check failed: {e}"));
            }
        }
    }

    let resp = RenamePreflightResponse {
        valid: blockers.is_empty(),
        current_domain: site.domain,
        normalized_domain,
        is_custom_root,
        default_move_directory,
        wordpress_detected,
        is_multisite,
        env_file_detected,
        ssl_enabled: site.ssl_enabled,
        blockers,
        warnings,
        impacts: RenamePreflightImpacts {
            backups_count,
            crons_count,
            mail_domains_count,
            dns_zones_count,
            cdn_zones_count,
            has_password_protection,
            has_waf_modsec,
            has_redirects,
            has_wp_hardening,
            has_fastcgi_cache,
            has_systemd_unit,
            has_sftp_chroot,
            has_wp_auto_update_cron,
            is_staging_site: site.parent_site_id.is_some(),
            monitors_with_custom_paths,
            ssl_challenge: site.ssl_challenge,
            ssl_cert_subject: site.ssl_cert_subject,
        },
    };
    let value = serde_json::to_value(resp)
        .map_err(|e| internal_error("serialize rename preflight response", e))?;
    Ok(Json(value))
}

/// PUT /api/sites/{id}/toggle — Enable or disable a site without deleting it.
pub async fn toggle_enabled(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let site: crate::models::Site = sqlx::query_as(
        SITE_FOR_CALLER_ALL.as_str(),
    )
    .bind(id)
    .bind(claims.sub)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| internal_error("toggle site", e))?
    .ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;
    let agent = crate::helpers::agent_for_site_server(&state, site.server_id, &site.domain).await?;

    let enabled = body.get("enabled")
        .and_then(|v| v.as_bool())
        .ok_or_else(|| err(StatusCode::BAD_REQUEST, "Missing 'enabled' boolean field"))?;

    if enabled == site.enabled {
        return Ok(Json(serde_json::json!({
            "ok": true,
            "enabled": enabled,
            "message": if enabled { "Site is already enabled" } else { "Site is already disabled" },
        })));
    }

    // Call agent to enable/disable the nginx config
    let action = if enabled { "enable" } else { "disable" };
    agent.post(
        &format!("/nginx/sites/{}/{action}", site.domain),
        None,
    ).await.map_err(|e| agent_error("Toggle site", e))?;

    // Update DB. A manual re-enable also clears bandwidth_suspended_at: without
    // this, `traffic_accounting_scheduler` would see a lingering suspended_at
    // and treat the site as still under active bandwidth suspension (never
    // re-checking its quota), even though a human just turned it back on. A
    // manual disable leaves the flag untouched — that path never sets it.
    sqlx::query(
        "UPDATE sites SET enabled = $1, bandwidth_suspended_at = CASE WHEN $1 THEN NULL ELSE bandwidth_suspended_at END, \
         updated_at = NOW() WHERE id = $2",
    )
        .bind(enabled)
        .bind(id)
        .execute(&state.db)
        .await
        .map_err(|e| internal_error("toggle site", e))?;

    let action_label = if enabled { "enabled" } else { "disabled" };
    tracing::info!("Site {} {action_label}", site.domain);
    activity::log_activity(
        &state.db, claims.sub, &claims.email,
        &format!("site.{action_label}"),
        Some("site"), Some(&site.domain), None, None,
        claims.key_id,
    ).await;

    notifications::notify_panel(&state.db, Some(claims.sub),
        &format!("Site {action_label}: {}", site.domain),
        &format!("Site has been {action_label}"), "info", "site", Some(&format!("/sites/{id}")),
    ).await;

    Ok(Json(serde_json::json!({
        "ok": true,
        "enabled": enabled,
    })))
}

/// PUT /api/sites/{id}/fastcgi-cache — Toggle FastCGI cache for a PHP site.
pub async fn toggle_fastcgi_cache(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let site: crate::models::Site = sqlx::query_as(
        SITE_FOR_CALLER_ALL.as_str(),
    )
    .bind(id)
    .bind(claims.sub)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| internal_error("toggle fastcgi cache", e))?
    .ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;
    let agent = crate::helpers::agent_for_site_server(&state, site.server_id, &site.domain).await?;

    if site.runtime != "php" {
        return Err(err(StatusCode::BAD_REQUEST, "FastCGI cache is only available for PHP sites"));
    }

    let enabled = body.get("enabled")
        .and_then(|v| v.as_bool())
        .ok_or_else(|| err(StatusCode::BAD_REQUEST, "Missing 'enabled' boolean field"))?;

    if enabled == site.fastcgi_cache {
        return Ok(Json(serde_json::json!({
            "ok": true,
            "fastcgi_cache": enabled,
            "message": if enabled { "FastCGI cache is already enabled" } else { "FastCGI cache is already disabled" },
        })));
    }

    // Rebuild the FULL vhost with only fastcgi_cache changed — a hand-rolled
    // partial body used to drop the site's WAF/CSP/Permissions-Policy/bot-protection.
    let mut updated_site = site.clone();
    updated_site.fastcgi_cache = enabled;
    agent.put(
        &format!("/nginx/sites/{}", site.domain),
        build_nginx_body(&updated_site),
    ).await.map_err(|e| agent_error("FastCGI cache", e))?;

    // Update DB
    sqlx::query("UPDATE sites SET fastcgi_cache = $1, updated_at = NOW() WHERE id = $2")
        .bind(enabled)
        .bind(id)
        .execute(&state.db)
        .await
        .map_err(|e| internal_error("toggle fastcgi cache", e))?;

    let action = if enabled { "enabled" } else { "disabled" };
    tracing::info!("FastCGI cache {action} for {}", site.domain);
    activity::log_activity(
        &state.db, claims.sub, &claims.email,
        &format!("site.fastcgi_cache.{action}"),
        Some("site"), Some(&site.domain), None, None,
        claims.key_id,
    ).await;

    notifications::notify_panel(&state.db, Some(claims.sub),
        &format!("FastCGI cache {action}: {}", site.domain),
        &format!("FastCGI cache has been {action}"), "info", "site", Some(&format!("/sites/{id}")),
    ).await;

    Ok(Json(serde_json::json!({
        "ok": true,
        "fastcgi_cache": enabled,
    })))
}

/// POST /api/sites/{id}/fastcgi-cache/purge — Purge FastCGI cache for a site.
pub async fn purge_fastcgi_cache(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let site: crate::models::Site = sqlx::query_as(
        SITE_FOR_CALLER_ALL.as_str(),
    )
    .bind(id)
    .bind(claims.sub)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| internal_error("purge fastcgi cache", e))?
    .ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;
    let agent = crate::helpers::agent_for_site_server(&state, site.server_id, &site.domain).await?;

    if !site.fastcgi_cache {
        return Err(err(StatusCode::BAD_REQUEST, "FastCGI cache is not enabled for this site"));
    }

    agent.post(
        &format!("/nginx/sites/{}/cache/purge", site.domain),
        None,
    ).await.map_err(|e| agent_error("Purge cache", e))?;

    tracing::info!("FastCGI cache purged for {}", site.domain);
    activity::log_activity(
        &state.db, claims.sub, &claims.email,
        "site.fastcgi_cache.purge",
        Some("site"), Some(&site.domain), None, None,
        claims.key_id,
    ).await;

    Ok(Json(serde_json::json!({
        "ok": true,
        "message": format!("FastCGI cache purged for {}", site.domain),
    })))
}

/// PUT /api/sites/{id}/redis-cache — Toggle Redis object cache for a PHP site.
pub async fn toggle_redis_cache(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let site: crate::models::Site = sqlx::query_as(
        SITE_FOR_CALLER_ALL.as_str(),
    )
    .bind(id)
    .bind(claims.sub)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| internal_error("toggle redis cache", e))?
    .ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;
    let agent = crate::helpers::agent_for_site_server(&state, site.server_id, &site.domain).await?;

    if site.runtime != "php" {
        return Err(err(StatusCode::BAD_REQUEST, "Redis object cache is only available for PHP sites"));
    }

    let enabled = body.get("enabled")
        .and_then(|v| v.as_bool())
        .ok_or_else(|| err(StatusCode::BAD_REQUEST, "Missing 'enabled' boolean field"))?;

    if enabled == site.redis_cache {
        return Ok(Json(serde_json::json!({
            "ok": true,
            "redis_cache": enabled,
            "message": if enabled { "Redis cache is already enabled" } else { "Redis cache is already disabled" },
        })));
    }

    // Assign unique Redis DB number (0-15) when enabling
    let redis_db = if enabled {
        let used: Vec<(i32,)> = sqlx::query_as(
            "SELECT redis_db FROM sites WHERE redis_cache = true AND id != $1"
        )
        .bind(id)
        .fetch_all(&state.db)
        .await
        .map_err(|e| internal_error("redis db allocation", e))?;

        let used_dbs: std::collections::HashSet<i32> = used.into_iter().map(|(db,)| db).collect();
        (1..=15).find(|n| !used_dbs.contains(n))
            .ok_or_else(|| err(StatusCode::CONFLICT, "All Redis DB slots (1-15) are in use"))?
    } else {
        0
    };

    // Configure Redis on the agent
    if enabled {
        agent.post(
            &format!("/nginx/sites/{}/redis/enable", site.domain),
            Some(serde_json::json!({
                "redis_db": redis_db,
                "php_preset": site.php_preset,
            })),
        ).await.map_err(|e| agent_error("Redis cache enable", e))?;
    } else {
        agent.post(
            &format!("/nginx/sites/{}/redis/disable", site.domain),
            None,
        ).await.map_err(|e| agent_error("Redis cache disable", e))?;
    }

    // Rebuild the FULL vhost with only redis settings changed — a hand-rolled
    // partial body used to drop the site's WAF/CSP/Permissions-Policy/bot-protection.
    let mut updated_site = site.clone();
    updated_site.redis_cache = enabled;
    updated_site.redis_db = redis_db;
    agent.put(
        &format!("/nginx/sites/{}", site.domain),
        build_nginx_body(&updated_site),
    ).await.map_err(|e| agent_error("Redis nginx config", e))?;

    // Update DB
    sqlx::query("UPDATE sites SET redis_cache = $1, redis_db = $2, updated_at = NOW() WHERE id = $3")
        .bind(enabled)
        .bind(redis_db)
        .bind(id)
        .execute(&state.db)
        .await
        .map_err(|e| internal_error("toggle redis cache", e))?;

    let action = if enabled { "enabled" } else { "disabled" };
    tracing::info!("Redis cache {action} for {} (db: {redis_db})", site.domain);
    activity::log_activity(
        &state.db, claims.sub, &claims.email,
        &format!("site.redis_cache.{action}"),
        Some("site"), Some(&site.domain), None, None,
        claims.key_id,
    ).await;

    notifications::notify_panel(&state.db, Some(claims.sub),
        &format!("Redis cache {action}: {}", site.domain),
        &format!("Redis object cache has been {action} (DB {redis_db})"), "info", "site", Some(&format!("/sites/{id}")),
    ).await;

    Ok(Json(serde_json::json!({
        "ok": true,
        "redis_cache": enabled,
        "redis_db": redis_db,
    })))
}

/// POST /api/sites/{id}/redis-cache/purge — Flush Redis cache for a site.
pub async fn purge_redis_cache(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let site: crate::models::Site = sqlx::query_as(
        SITE_FOR_CALLER_ALL.as_str(),
    )
    .bind(id)
    .bind(claims.sub)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| internal_error("purge redis cache", e))?
    .ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;
    let agent = crate::helpers::agent_for_site_server(&state, site.server_id, &site.domain).await?;

    if !site.redis_cache {
        return Err(err(StatusCode::BAD_REQUEST, "Redis cache is not enabled for this site"));
    }

    agent.post(
        &format!("/nginx/sites/{}/redis/purge", site.domain),
        Some(serde_json::json!({ "redis_db": site.redis_db })),
    ).await.map_err(|e| agent_error("Purge Redis", e))?;

    tracing::info!("Redis cache purged for {} (db: {})", site.domain, site.redis_db);
    activity::log_activity(
        &state.db, claims.sub, &claims.email,
        "site.redis_cache.purge",
        Some("site"), Some(&site.domain), None, None,
        claims.key_id,
    ).await;

    Ok(Json(serde_json::json!({
        "ok": true,
        "message": format!("Redis cache purged for {}", site.domain),
    })))
}

/// POST /api/sites/{id}/sftp/enable — Provision a per-site SFTP account.
///
/// The one explicit, operator-triggered step that re-owns an existing site's
/// content directory (see `panel/agent/src/services/sftp_accounts.rs`) — no
/// site is ever migrated without this being clicked. `sftp_uid`/`sftp_gid`
/// come from `sftp_id_seq`, an atomic Postgres sequence rather than a
/// `MAX(sftp_uid)+1` read (which races under concurrent enables).
pub async fn enable_sftp(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if crate::services::security_hardening::is_locked_down(&state.db).await {
        return Err(err(StatusCode::SERVICE_UNAVAILABLE, "System is in lockdown mode"));
    }

    let site: Site = sqlx::query_as(SITE_FOR_CALLER_ALL.as_str())
        .bind(id)
        .bind(claims.sub)
        .fetch_optional(&state.db)
        .await
        .map_err(|e| internal_error("enable sftp", e))?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;

    if site.sftp_enabled {
        return Ok(Json(serde_json::json!({
            "ok": true,
            "sftp_enabled": true,
            "message": "SFTP is already enabled for this site",
        })));
    }

    let agent = crate::helpers::agent_for_site_server(&state, site.server_id, &site.domain).await?;

    let (allocated,): (i32,) = sqlx::query_as("SELECT nextval('sftp_id_seq')::int")
        .fetch_one(&state.db)
        .await
        .map_err(|e| internal_error("allocate sftp uid", e))?;
    let (uid, gid) = (allocated, allocated);

    agent.post(
        &format!("/sftp/sites/{}/enable", site.domain),
        Some(serde_json::json!({ "uid": uid, "gid": gid })),
    ).await.map_err(|e| agent_error("SFTP enable", e))?;

    sqlx::query("UPDATE sites SET sftp_enabled = true, sftp_uid = $1, sftp_gid = $2, updated_at = NOW() WHERE id = $3")
        .bind(uid)
        .bind(gid)
        .bind(id)
        .execute(&state.db)
        .await
        .map_err(|e| internal_error("enable sftp", e))?;

    // Rebuild the vhost so the PHP-FPM pool picks up the new owner — mirrors
    // the redis toggle's own "rebuild the FULL vhost" step, for the same
    // reason (a hand-rolled partial body would drop WAF/CSP/bot-protection).
    let mut updated_site = site.clone();
    updated_site.sftp_enabled = true;
    updated_site.sftp_uid = Some(uid);
    updated_site.sftp_gid = Some(gid);
    agent.put(
        &format!("/nginx/sites/{}", site.domain),
        build_nginx_body(&updated_site),
    ).await.map_err(|e| agent_error("SFTP nginx/pool rebuild", e))?;

    let ip = crate::routes::client_ip(&headers);
    tracing::info!("SFTP enabled for {} (uid={uid})", site.domain);
    crate::services::audit::record_user(
        &state.db, claims.sub, &claims.email, "site.sftp.enabled",
        Some("site"), Some(&site.domain), None, ip.as_deref(), "warning", claims.key_id,
    ).await;

    Ok(Json(serde_json::json!({ "ok": true, "sftp_enabled": true })))
}

/// POST /api/sites/{id}/sftp/disable — Tear down a site's SFTP account and
/// revert its content directory back to the shared `www-data` identity.
pub async fn disable_sftp(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let site: Site = sqlx::query_as(SITE_FOR_CALLER_ALL.as_str())
        .bind(id)
        .bind(claims.sub)
        .fetch_optional(&state.db)
        .await
        .map_err(|e| internal_error("disable sftp", e))?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;

    if !site.sftp_enabled {
        return Ok(Json(serde_json::json!({
            "ok": true,
            "sftp_enabled": false,
            "message": "SFTP is already disabled for this site",
        })));
    }
    let (uid, gid) = (
        site.sftp_uid.ok_or_else(|| internal_error("disable sftp", sqlx::Error::RowNotFound))?,
        site.sftp_gid.ok_or_else(|| internal_error("disable sftp", sqlx::Error::RowNotFound))?,
    );

    let agent = crate::helpers::agent_for_site_server(&state, site.server_id, &site.domain).await?;

    let last_sftp_site: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM sites WHERE sftp_enabled = true AND id != $1",
    )
    .bind(id)
    .fetch_one(&state.db)
    .await
    .unwrap_or((1,)); // fail toward NOT removing the shared sshd drop-in

    // Revert the PHP-FPM pool (and reload it) BEFORE tearing down the SFTP
    // account — live-verified this ordering matters: `userdel` refuses to
    // remove a uid with a running process, and the OLD pool's workers are
    // still alive under the SFTP uid at this point. `php-fpm reload` starts
    // fresh www-data-owned workers and gracefully stops the old ones, so by
    // the time the agent's disable endpoint runs, nothing is running as the
    // uid it is about to delete. The other order (userdel first) silently
    // failed the account/group removal every time, with no error surfaced
    // anywhere — `deprovision()`'s userdel/groupdel calls are themselves
    // best-effort (matching every other cleanup step in that function), so
    // the failure produced a clean "disabled" response over a half-torn-down
    // box.
    let mut updated_site = site.clone();
    updated_site.sftp_enabled = false;
    agent.put(
        &format!("/nginx/sites/{}", site.domain),
        build_nginx_body(&updated_site),
    ).await.map_err(|e| agent_error("SFTP nginx/pool revert", e))?;

    agent.post(
        &format!("/sftp/sites/{}/disable", site.domain),
        Some(serde_json::json!({ "uid": uid, "gid": gid, "last_sftp_site": last_sftp_site.0 == 0 })),
    ).await.map_err(|e| agent_error("SFTP disable", e))?;

    sqlx::query("UPDATE sites SET sftp_enabled = false, updated_at = NOW() WHERE id = $1")
        .bind(id)
        .execute(&state.db)
        .await
        .map_err(|e| internal_error("disable sftp", e))?;

    let ip = crate::routes::client_ip(&headers);
    tracing::info!("SFTP disabled for {}", site.domain);
    crate::services::audit::record_user(
        &state.db, claims.sub, &claims.email, "site.sftp.disabled",
        Some("site"), Some(&site.domain), None, ip.as_deref(), "warning", claims.key_id,
    ).await;

    Ok(Json(serde_json::json!({ "ok": true, "sftp_enabled": false })))
}

/// POST /api/sites/{id}/sftp/reset-password — Generate a fresh SFTP password.
///
/// Always generates, never accepts an operator-supplied value — matching
/// `databases.rs::reset_password`'s pattern. No column stores it: a Linux
/// account's password can be set again with no prior knowledge, so once this
/// response leaves the panel, the plaintext is gone from every system that
/// isn't the operator's own clipboard.
pub async fn reset_sftp_password(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let site: Site = sqlx::query_as(SITE_FOR_CALLER_ALL.as_str())
        .bind(id)
        .bind(claims.sub)
        .fetch_optional(&state.db)
        .await
        .map_err(|e| internal_error("reset sftp password", e))?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;

    if !site.sftp_enabled {
        return Err(err(StatusCode::BAD_REQUEST, "SFTP is not enabled for this site"));
    }
    let uid = site.sftp_uid.ok_or_else(|| internal_error("reset sftp password", sqlx::Error::RowNotFound))?;

    let agent = crate::helpers::agent_for_site_server(&state, site.server_id, &site.domain).await?;
    let password = uuid::Uuid::new_v4().to_string();

    agent.post(
        &format!("/sftp/sites/{}/password", site.domain),
        Some(serde_json::json!({ "uid": uid, "password": password })),
    ).await.map_err(|e| agent_error("SFTP password reset", e))?;

    let ip = crate::routes::client_ip(&headers);
    tracing::info!("SFTP password reset for {}", site.domain);
    crate::services::audit::record_user(
        &state.db, claims.sub, &claims.email, "site.sftp.password_reset",
        Some("site"), Some(&site.domain), None, ip.as_deref(), "warning", claims.key_id,
    ).await;

    Ok(Json(serde_json::json!({ "ok": true, "password": password })))
}

/// PUT /api/sites/{id}/waf — Toggle WAF and set mode for a site.
pub async fn toggle_waf(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let site: crate::models::Site = sqlx::query_as(
        SITE_FOR_CALLER_ALL.as_str(),
    )
    .bind(id)
    .bind(claims.sub)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| internal_error("toggle waf", e))?
    .ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;
    let agent = crate::helpers::agent_for_site_server(&state, site.server_id, &site.domain).await?;

    let enabled = body.get("enabled").and_then(|v| v.as_bool())
        .ok_or_else(|| err(StatusCode::BAD_REQUEST, "Missing 'enabled' boolean"))?;
    let mode = body.get("mode").and_then(|v| v.as_str()).unwrap_or("detection");

    if mode != "detection" && mode != "prevention" {
        return Err(err(StatusCode::BAD_REQUEST, "Mode must be 'detection' or 'prevention'"));
    }

    // Configure WAF on agent
    if enabled {
        agent.post(
            &format!("/nginx/sites/{}/waf/configure", site.domain),
            Some(serde_json::json!({ "mode": mode })),
        ).await.map_err(|e| agent_error("WAF configure", e))?;
    }

    // Rebuild the FULL vhost with only WAF settings changed — a hand-rolled
    // partial body used to drop the site's CSP/Permissions-Policy/bot-protection.
    let mut updated_site = site.clone();
    updated_site.waf_enabled = enabled;
    updated_site.waf_mode = mode.to_string();
    agent.put(
        &format!("/nginx/sites/{}", site.domain),
        build_nginx_body(&updated_site),
    ).await.map_err(|e| agent_error("WAF nginx config", e))?;

    // Update DB
    sqlx::query("UPDATE sites SET waf_enabled = $1, waf_mode = $2, updated_at = NOW() WHERE id = $3")
        .bind(enabled)
        .bind(mode)
        .bind(id)
        .execute(&state.db)
        .await
        .map_err(|e| internal_error("toggle waf", e))?;

    let action = if enabled { format!("enabled ({mode})") } else { "disabled".to_string() };
    tracing::info!("WAF {action} for {}", site.domain);
    let ip = crate::routes::client_ip(&headers);
    crate::services::audit::record_user(
        &state.db, claims.sub, &claims.email, &format!("site.waf.{}", if enabled { "enabled" } else { "disabled" }),
        Some("site"), Some(&site.domain), None, ip.as_deref(), "warning", claims.key_id,
    ).await;

    notifications::notify_panel(&state.db, Some(claims.sub),
        &format!("WAF {action}: {}", site.domain),
        &format!("Web Application Firewall has been {action}"), "info", "site", Some(&format!("/sites/{id}")),
    ).await;

    Ok(Json(serde_json::json!({
        "ok": true,
        "waf_enabled": enabled,
        "waf_mode": mode,
    })))
}

/// GET /api/sites/{id}/waf/logs — Get recent WAF events for a site.
pub async fn waf_logs(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let site: crate::models::Site = sqlx::query_as(
        SITE_FOR_CALLER_ALL.as_str(),
    )
    .bind(id)
    .bind(claims.sub)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| internal_error("waf logs", e))?
    .ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;
    let agent = crate::helpers::agent_for_site_server(&state, site.server_id, &site.domain).await?;

    let result = agent
        .get(&format!("/nginx/sites/{}/waf/logs?limit=50", site.domain))
        .await
        .map_err(|e| agent_error("WAF logs", e))?;

    Ok(Json(result))
}

/// POST /api/sites/{id}/optimize-images — Convert site images to WebP/AVIF.
pub async fn optimize_images(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let site: crate::models::Site = sqlx::query_as(
        SITE_FOR_CALLER_ALL.as_str(),
    )
    .bind(id)
    .bind(claims.sub)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| internal_error("optimize images", e))?
    .ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;
    let agent = crate::helpers::agent_for_site_server(&state, site.server_id, &site.domain).await?;

    let format = body.get("format").and_then(|v| v.as_str()).unwrap_or("webp");
    let quality = body.get("quality").and_then(|v| v.as_u64()).unwrap_or(80);

    if format != "webp" && format != "avif" {
        return Err(err(StatusCode::BAD_REQUEST, "Format must be 'webp' or 'avif'"));
    }

    let result = agent
        .post_long(
            &format!("/nginx/sites/{}/optimize-images", site.domain),
            // The agent cannot know where this site's files are without the
            // runtime: node/python/proxy serve from the site root, static and php
            // from `public/`. Without it the scan hardcoded `public/`.
            Some(serde_json::json!({
                "format": format,
                "quality": quality,
                "runtime": site.runtime,
            })),
            300,
        )
        .await
        .map_err(|e| agent_error("Image optimization", e))?;

    activity::log_activity(
        &state.db, claims.sub, &claims.email,
        "site.optimize_images",
        Some("site"), Some(&site.domain), Some(format), None,
        claims.key_id,
    ).await;

    Ok(Json(result))
}

/// Reserved/system/panel ports a user-supplied `proxy_port` must never be.
/// Choosing one enables loopback SSRF (`proxy_pass http://127.0.0.1:<port>`)
/// into internal services AND lets the auto-firewall `ufw deny <port>/tcp`
/// clobber a global allow rule (e.g. deny 443 → box-wide HTTPS outage).
fn is_safe_proxy_port(port: i32) -> bool {
    const RESERVED: [i32; 20] = [
        22, 25, 53, 80, 110, 143, 443, 465, 587, 993, 995, 3306, 5432, 6379,
        27017, 11211, 3080, 8443, 9443, 2019,
    ];
    (1024..=65535).contains(&port) && !RESERVED.contains(&port)
}

/// Shared new-domain guard for clone_site and add_alias.
///
/// This used to hold the checks itself, with a comment saying it existed "so the
/// guard set create() enforces cannot drift" — while `create()` did not call it
/// and six other domain-introducing paths did not exist as far as it knew. The
/// checks now live in [`crate::services::domain_claim`], which every path calls,
/// and this is the thin adapter for the two callers that pass a `&AppState`.
async fn ensure_domain_available(
    state: &AppState,
    domain: &str,
    headers: &HeaderMap,
    claimant_role: &str,
) -> Result<String, ApiError> {
    domain_claim::ensure_claimable(
        &state.db,
        &state.agents,
        domain,
        headers,
        domain_claim::Holder::New,
        claimant_role,
    )
    .await
}

/// Build the full nginx agent body from a Site model. Shared by all config-rebuild paths.
pub(crate) fn build_nginx_body(site: &crate::models::Site) -> serde_json::Value {
    let mut body = serde_json::json!({
        "runtime": site.runtime,
        "fastcgi_cache": site.fastcgi_cache,
        "redis_cache": site.redis_cache,
        "redis_db": site.redis_db,
        "waf_enabled": site.waf_enabled,
        "waf_mode": site.waf_mode,
        "rate_limit": site.rate_limit,
        "max_upload_mb": site.max_upload_mb,
        "php_memory_mb": site.php_memory_mb,
        "php_max_workers": site.php_max_workers,
        "csp_policy": site.csp_policy,
        "permissions_policy": site.permissions_policy,
        "bot_protection": site.bot_protection,
    });
    if let Some(root) = normalize_site_root_path(site.root_path.as_deref()) {
        body["root"] = serde_json::json!(root);
    }
    if let Some(ref preset) = site.php_preset {
        body["php_preset"] = serde_json::json!(preset);
    }
    if let Some(ref custom) = site.custom_nginx {
        body["custom_nginx"] = serde_json::json!(custom);
    }
    if let Some(ref php) = site.php_version {
        // Version carrier, not a literal path — see the comment on the create-site call site.
        body["php_socket"] = serde_json::json!(format!("unix:/run/php/php{php}-fpm.sock"));
    }
    if site.ssl_enabled {
        body["ssl"] = serde_json::json!(true);
        if let Some(ref cert) = site.ssl_cert_path {
            body["ssl_cert"] = serde_json::json!(cert);
        }
        if let Some(ref key) = site.ssl_key_path {
            body["ssl_key"] = serde_json::json!(key);
        }
    }
    if site.runtime == "proxy" || site.runtime == "node" || site.runtime == "python" {
        body["proxy_port"] = serde_json::json!(site.proxy_port);
    }
    if site.sftp_enabled
        && let (Some(uid), Some(gid)) = (site.sftp_uid, site.sftp_gid)
    {
        // Backend and agent are separate binaries — this naming convention is
        // duplicated (not shared code) on the agent side in
        // `services::sftp_accounts::{sftp_username, sftp_groupname}`, which is
        // the one place that actually creates these Linux accounts. Keep the
        // two definitions byte-for-byte identical; a drift here means the
        // panel tells the wrong pool owner to a `write_php_pool_config` call
        // that already succeeded under a different name.
        body["pool_user"] = serde_json::json!(format!("sftp{uid}"));
        body["pool_group"] = serde_json::json!(format!("sftpg{gid}"));
    }
    body
}

/// PUT /api/sites/{id}/security-headers — Update CSP and Permissions-Policy.
pub async fn update_security_headers(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let site: crate::models::Site = sqlx::query_as(
        SITE_FOR_CALLER_ALL.as_str(),
    )
    .bind(id)
    .bind(claims.sub)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| internal_error("security headers", e))?
    .ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;
    let agent = crate::helpers::agent_for_site_server(&state, site.server_id, &site.domain).await?;

    let csp = body.get("csp_policy").and_then(|v| v.as_str()).map(|s| s.to_string());
    let perms = body.get("permissions_policy").and_then(|v| v.as_str()).map(|s| s.to_string());

    // Validate CSP (max 4KB, no nginx directive injection). Both values render
    // verbatim into `add_header ... "<value>" always;`, so a `"` (or `\`/brace)
    // would break out of the quoted argument and inject arbitrary root-run nginx
    // directives (location/alias/access_log/proxy_pass). is_safe_header_value
    // keeps `;` (a real CSP needs it) but rejects the break-out characters.
    if let Some(ref csp_val) = csp {
        if csp_val.len() > 4096 {
            return Err(err(StatusCode::BAD_REQUEST, "CSP policy must be under 4KB"));
        }
        if !crate::routes::is_safe_header_value(csp_val) {
            return Err(err(StatusCode::BAD_REQUEST, "CSP policy contains invalid characters"));
        }
    }
    if let Some(ref perms_val) = perms {
        if perms_val.len() > 2048 {
            return Err(err(StatusCode::BAD_REQUEST, "Permissions-Policy must be under 2KB"));
        }
        if !crate::routes::is_safe_header_value(perms_val) {
            return Err(err(StatusCode::BAD_REQUEST, "Permissions-Policy contains invalid characters"));
        }
    }

    // Update DB
    sqlx::query("UPDATE sites SET csp_policy = $1, permissions_policy = $2, updated_at = NOW() WHERE id = $3")
        .bind(&csp)
        .bind(&perms)
        .bind(id)
        .execute(&state.db)
        .await
        .map_err(|e| internal_error("security headers", e))?;

    // Rebuild nginx with updated headers
    let mut updated_site = site.clone();
    updated_site.csp_policy = csp.clone();
    updated_site.permissions_policy = perms.clone();
    let agent_body = build_nginx_body(&updated_site);

    agent.put(
        &format!("/nginx/sites/{}", site.domain),
        agent_body,
    ).await.map_err(|e| agent_error("Security headers nginx config", e))?;

    activity::log_activity(
        &state.db, claims.sub, &claims.email,
        "site.security_headers",
        Some("site"), Some(&site.domain), None, None,
        claims.key_id,
    ).await;

    Ok(Json(serde_json::json!({
        "ok": true,
        "csp_policy": csp,
        "permissions_policy": perms,
    })))
}

/// PUT /api/sites/{id}/bot-protection — Toggle bot protection mode.
pub async fn toggle_bot_protection(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let site: crate::models::Site = sqlx::query_as(
        SITE_FOR_CALLER_ALL.as_str(),
    )
    .bind(id)
    .bind(claims.sub)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| internal_error("bot protection", e))?
    .ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;
    let agent = crate::helpers::agent_for_site_server(&state, site.server_id, &site.domain).await?;

    let mode = body.get("mode").and_then(|v| v.as_str()).unwrap_or("off");
    if !["off", "rate-limit", "challenge", "block"].contains(&mode) {
        return Err(err(StatusCode::BAD_REQUEST, "Mode must be 'off', 'rate-limit', 'challenge', or 'block'"));
    }

    // Update DB
    sqlx::query("UPDATE sites SET bot_protection = $1, updated_at = NOW() WHERE id = $2")
        .bind(mode)
        .bind(id)
        .execute(&state.db)
        .await
        .map_err(|e| internal_error("bot protection", e))?;

    // Rebuild nginx with bot protection
    let mut updated_site = site.clone();
    updated_site.bot_protection = mode.to_string();
    let agent_body = build_nginx_body(&updated_site);

    agent.put(
        &format!("/nginx/sites/{}", site.domain),
        agent_body,
    ).await.map_err(|e| agent_error("Bot protection nginx config", e))?;

    let ip = crate::routes::client_ip(&headers);
    crate::services::audit::record_user(
        &state.db, claims.sub, &claims.email, &format!("site.bot_protection.{mode}"),
        Some("site"), Some(&site.domain), None, ip.as_deref(), "warning", claims.key_id,
    ).await;

    Ok(Json(serde_json::json!({
        "ok": true,
        "bot_protection": mode,
    })))
}

#[derive(serde::Deserialize)]
pub struct TransferSiteRequest {
    /// The new owner, by email. Email rather than id because the operator doing
    /// this is reading a list of people, not a list of UUIDs.
    pub email: String,
}

/// The tables that keep their own copy of `user_id` beside a `site_id`.
///
/// Derived, not remembered: these are every table in the schema carrying BOTH
/// columns. Everything else a site owns — `databases`, `crons`, `backups`,
/// `ssl_certificates` — reaches its owner THROUGH `site_id`, so it follows the
/// transfer with no statement of its own. Getting this list wrong is the failure
/// mode that matters: a row left behind keeps the previous owner able to see and
/// act on part of a site they no longer hold, and nothing would report it.
const OWNERSHIP_DENORMALIZED_TABLES: [&str; 4] =
    ["alerts", "monitors", "secret_vaults", "whmcs_service_map"];

/// POST /api/sites/{id}/transfer — hand a site to another account. Admin only.
///
/// The point of the whole `client` design (GitHub #51). DockPanel has exactly one
/// ownership axis, `sites.user_id`, and 108 ownership-scoped reads that all say
/// `WHERE user_id = $1`. Moving the row therefore moves the site completely, and
/// every one of those reads keeps working without being touched — which is why
/// this is a transfer rather than an access-control list. An ACL would have had
/// to widen all 108, keep 57 `claims.sub` INSERTs in step, and get two name-keyed
/// cleanups right whose own comments record that they already shipped a
/// cross-account delete once.
///
/// ⚠ Transfer is EXCLUSIVE: the previous owner loses the site, **including when
/// the previous owner is an admin**. This comment used to claim the role itself
/// kept an administrator's view of a transferred site, and that was never true:
/// `list` and every per-site read in this file are `WHERE user_id = $1` with no
/// role branch, so a transferring admin lost the row from their list and got 404
/// from `get_one`. Because the Transfer control was rendered only on the site's
/// own page, the handover had no way back through the panel at all.
/// `list_for_admin` is that way back; this handler needed no change, because its
/// own lookup below is by id and is deliberately not ownership-filtered.
///
/// One transaction, because a half-transferred site is worse than a failed one:
/// the row would answer to the new owner while its alerts and secret vaults still
/// answered to the old one.
pub async fn transfer(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<TransferSiteRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if claims.role != "admin" {
        return Err(err(StatusCode::FORBIDDEN, "Admin only"));
    }

    let site: Option<(Uuid, String, Uuid)> =
        sqlx::query_as("SELECT id, domain, user_id FROM sites WHERE id = $1")
            .bind(id)
            .fetch_optional(&state.db)
            .await
            .map_err(|e| internal_error("load site", e))?;
    let (site_id, domain, previous_owner) =
        site.ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;

    let email = body.email.trim().to_ascii_lowercase();
    let recipient: Option<(Uuid, String)> =
        sqlx::query_as("SELECT id, role FROM users WHERE lower(email) = $1")
            .bind(&email)
            .fetch_optional(&state.db)
            .await
            .map_err(|e| internal_error("load recipient", e))?;
    let (new_owner, new_owner_role) =
        recipient.ok_or_else(|| err(StatusCode::NOT_FOUND, "No account with that email"))?;

    if new_owner == previous_owner {
        return Err(err(
            StatusCode::CONFLICT,
            "That account already owns this site",
        ));
    }
    // A suspended account must not be handed a live site: `auth.rs` rejects its
    // every request, so the site would land somewhere nobody can reach.
    if new_owner_role == "suspended" {
        return Err(err(
            StatusCode::CONFLICT,
            "That account is suspended. Restore it before transferring a site to it.",
        ));
    }

    let mut tx = state
        .db
        .begin()
        .await
        .map_err(|e| internal_error("begin transfer", e))?;

    // ⚠ A STAGING ENVIRONMENT IS A SECOND `sites` ROW, AND IT USED TO STAY BEHIND.
    //
    // `staging::create` inserts one (`routes/staging.rs:168`) carrying
    // `parent_site_id` (20260312700000_staging_sites.sql:2) and the CREATOR's
    // `user_id`. This statement was `WHERE id = $2`, so the clone did not move with
    // its parent — and the previous owner kept, on a site they no longer hold: the
    // staging domain in their Sites list, a `www-data` shell inside a full copy of
    // the new owner's document root (`wp-config.php` and its database credentials
    // included), and the push-to-production control, which writes that copy OVER
    // the new owner's live site. A departed owner with a WRITE into the new owner's
    // production is the worst version of the failure this handler's own comment
    // names: "a row left behind keeps the previous owner able to see and act on
    // part of a site they no longer hold, and nothing would report it."
    //
    // Staging cannot nest — `staging::create` refuses a parent that is itself
    // staging (`staging.rs:106`) — so one `OR parent_site_id` is the whole tree,
    // not the first level of one.
    let moved_ids: Vec<Uuid> = sqlx::query_as::<_, (Uuid,)>(
        "UPDATE sites SET user_id = $1 WHERE id = $2 OR parent_site_id = $2 RETURNING id",
    )
    .bind(new_owner)
    .bind(site_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| internal_error("transfer site", e))?
    .into_iter()
    .map(|(id,)| id)
    .collect();

    let mut moved = serde_json::Map::new();
    for table in OWNERSHIP_DENORMALIZED_TABLES {
        // The table name comes from a const array in this file and never from a
        // request, so the format! cannot carry anything an caller supplied.
        //
        // Keyed on the ids the UPDATE above actually moved, not on `site_id = $2`:
        // the staging row's alerts, monitors and vaults belong to the staging site,
        // and scoping this to the parent alone would move the parent's dependents
        // while leaving the child's with the departed owner — the same split this
        // fix exists to close, one level down.
        let n = sqlx::query(&format!(
            "UPDATE {table} SET user_id = $1 WHERE site_id = ANY($2)"
        ))
        .bind(new_owner)
        .bind(&moved_ids)
        .execute(&mut *tx)
        .await
        .map_err(|e| internal_error("transfer dependent rows", e))?
        .rows_affected();
        moved.insert(table.to_string(), serde_json::json!(n));
    }

    tx.commit()
        .await
        .map_err(|e| internal_error("commit transfer", e))?;

    crate::services::audit::record_user(
        &state.db, claims.sub, &claims.email, "site.transfer",
        Some("site"), Some(&domain), Some(&format!("{previous_owner} -> {new_owner} ({email})")), crate::routes::client_ip(&headers).as_deref(), "critical", claims.key_id,
    ).await;

    Ok(Json(serde_json::json!({
        "ok": true,
        "domain": domain,
        "previous_owner": previous_owner,
        "new_owner": new_owner,
        "dependent_rows_moved": moved,
    })))
}

#[derive(serde::Deserialize)]
pub struct AppActionPayload {
    pub action: String,
}

#[derive(serde::Deserialize)]
pub struct AppLogsParams {
    pub lines: Option<u32>,
}

/// GET /api/sites/{id}/app/status — Check the status of a managed app process (Node/Python).
pub async fn app_status(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;

    let site: crate::models::Site = sqlx::query_as(SITE_FOR_CALLER_ALL.as_str())
        .bind(id)
        .bind(claims.sub)
        .fetch_optional(&state.db)
        .await
        .map_err(|e| internal_error("app status", e))?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Site not found"))?;

    let agent_res = agent
        .get(&format!("/nginx/sites/{domain}/app-process/status"))
        .await
        .unwrap_or_else(|_| serde_json::json!({ "exists": false }));

    let mut res = agent_res;
    if let Some(obj) = res.as_object_mut() {
        obj.insert("domain".into(), serde_json::json!(domain));
        obj.insert("runtime".into(), serde_json::json!(site.runtime));
        obj.insert("proxy_port".into(), serde_json::json!(site.proxy_port));
        obj.insert("app_command".into(), serde_json::json!(site.app_command));
    }

    Ok(Json(res))
}

/// POST /api/sites/{id}/app/action — Control a managed app process (start, stop, restart).
pub async fn app_action(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<AppActionPayload>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;

    let res = agent
        .post(
            &format!("/nginx/sites/{domain}/app-process/action"),
            Some(serde_json::json!({ "action": body.action })),
        )
        .await
        .map_err(|e| agent_error("app action", e))?;

    activity::log_activity(
        &state.db,
        claims.sub,
        &claims.email,
        "site.app_action",
        Some("site"),
        Some(&domain),
        Some(&body.action),
        None,
        claims.key_id,
    )
    .await;

    Ok(Json(res))
}

/// GET /api/sites/{id}/app/logs — Fetch recent console logs for a managed app process.
pub async fn app_logs(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(id): Path<Uuid>,
    Query(params): Query<AppLogsParams>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (domain, agent) = crate::helpers::site_agent_for_caller(&state, id, &claims).await?;

    let lines = params.lines.unwrap_or(100);
    let res = agent
        .get(&format!("/nginx/sites/{domain}/app-process/logs?lines={lines}"))
        .await
        .map_err(|e| agent_error("app logs", e))?;

    Ok(Json(res))
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── proxy_port validation — s241 H4 (SSRF + firewall-clobber DoS) ────

    #[test]
    fn proxy_port_rejects_reserved_and_out_of_range() {
        // Reserved / system / panel ports are rejected (would enable loopback
        // SSRF and let the auto-firewall `ufw deny` clobber a global allow).
        for p in [22, 25, 80, 443, 3306, 5432, 6379, 3080, 8443, 9443] {
            assert!(!is_safe_proxy_port(p), "port {p} must be rejected");
        }
        // Out-of-range rejected.
        assert!(!is_safe_proxy_port(80));
        assert!(!is_safe_proxy_port(1023));
        assert!(!is_safe_proxy_port(70000));
        assert!(!is_safe_proxy_port(-1));
        // Ordinary high app ports are accepted (incl. the 5000-5999 app range).
        assert!(is_safe_proxy_port(8080));
        assert!(is_safe_proxy_port(3000));
        assert!(is_safe_proxy_port(5001));
        assert!(is_safe_proxy_port(65535));
    }

    #[test]
    fn test_cloud_settings_check_auto_fixable_flags() {
        let weak = compute_cloud_settings_score(
            "example.com",
            "php",
            Some("8.3"),
            128,
            32,
            false,
            false,
            false,
            false,
            None,
            false,
        );
        let checks = weak["checks"].as_array().expect("checks array");
        assert_eq!(checks.len(), 6);
        for c in checks {
            assert!(
                c.get("auto_fixable").and_then(|v| v.as_bool()).is_some(),
                "check {} must carry boolean auto_fixable",
                c["id"]
            );
        }

        let raise_mem = checks
            .iter()
            .find(|c| c["fix_action"] == "raise_memory")
            .expect("raise_memory check");
        assert_eq!(raise_mem["auto_fixable"], true);

        let raise_upload = checks
            .iter()
            .find(|c| c["fix_action"] == "raise_upload")
            .expect("raise_upload check");
        assert_eq!(raise_upload["auto_fixable"], true);

        let provision_ssl = checks
            .iter()
            .find(|c| c["fix_action"] == "provision_ssl")
            .expect("provision_ssl check");
        assert_eq!(provision_ssl["auto_fixable"], false);

        for non_auto in ["open_security", "open_backups"] {
            let item = checks
                .iter()
                .find(|c| c["fix_action"] == non_auto)
                .unwrap_or_else(|| panic!("missing {non_auto}"));
            assert_eq!(item["auto_fixable"], false);
        }

        let passing = compute_cloud_settings_score(
            "example.com",
            "php",
            Some("8.4"),
            256,
            64,
            true,
            true,
            false,
            true,
            Some("default-src 'self'"),
            true,
        );
        assert_eq!(passing["score"], 100);
        assert_eq!(passing["grade"], "A");
        for c in passing["checks"].as_array().expect("passing checks") {
            assert_eq!(c["auto_fixable"], false);
        }
    }

    #[tokio::test]
    async fn test_cloud_settings_score_fix_pushes_candidate_and_fails_on_unreachable_agent() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let now = chrono::Utc::now();
        let site = Site {
            id: Uuid::new_v4(),
            user_id: Uuid::new_v4(),
            server_id: Some(Uuid::new_v4()),
            domain: "cloud.example.com".to_string(),
            runtime: "php".to_string(),
            status: "active".to_string(),
            proxy_port: None,
            php_version: Some("8.4".to_string()),
            root_path: None,
            ssl_enabled: true,
            ssl_cert_path: Some("/etc/ssl/cert.pem".to_string()),
            ssl_key_path: Some("/etc/ssl/key.pem".to_string()),
            ssl_expiry: None,
            ssl_profile: None,
            ssl_renewal_at: None,
            ssl_renewal_checked_at: None,
            ssl_challenge: None,
            ssl_cert_subject: None,
            ssl_wildcard: None,
            ssl_dns_zone_id: None,
            rate_limit: Some(120),
            max_upload_mb: 16,
            php_memory_mb: 128,
            php_max_workers: 5,
            custom_nginx: None,
            php_preset: Some("wordpress".to_string()),
            app_command: None,
            parent_site_id: None,
            synced_at: None,
            enabled: true,
            fastcgi_cache: true,
            redis_cache: false,
            redis_db: 0,
            waf_enabled: true,
            waf_mode: "on".to_string(),
            csp_policy: Some("default-src 'self'".to_string()),
            permissions_policy: None,
            bot_protection: "off".to_string(),
            bandwidth_quota_mb: None,
            bandwidth_suspended_at: None,
            sftp_enabled: false,
            sftp_uid: None,
            sftp_gid: None,
            created_at: now,
            updated_at: now,
        };

        let (new_mem, new_upload, applied) = compute_cloud_settings_fix_plan(&site, "fix_all");
        assert_eq!(new_mem, 256);
        assert_eq!(new_upload, 64);
        assert_eq!(applied.len(), 2);

        // Unreachable agent must return Err (502 Bad Gateway) before DB update.
        let closed_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed_port = closed_listener.local_addr().unwrap().port();
        drop(closed_listener);
        let dead_agent = crate::services::agent::AgentHandle::Remote(
            crate::services::agent::RemoteAgentClient::new_with_pin(
                format!("http://127.0.0.1:{closed_port}"),
                "tok".to_string(),
                None,
            ),
        );
        let err_res = push_cloud_settings_fix_to_agent(&dead_agent, &site, new_mem, new_upload).await;
        assert!(err_res.is_err(), "unreachable agent must abort before UPDATE sites");

        // Reachable mock agent must receive PUT /nginx/sites/{domain} with full candidate body.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server_task = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let mut collected = Vec::new();
            loop {
                let n = sock.read(&mut buf).await.unwrap();
                if n == 0 {
                    break;
                }
                collected.extend_from_slice(&buf[..n]);
                let s = String::from_utf8_lossy(&collected);
                if let Some(hdr_end) = s.find("\r\n\r\n") {
                    let headers = &s[..hdr_end];
                    let content_len: usize = headers
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            if k.eq_ignore_ascii_case("content-length") {
                                v.trim().parse().ok()
                            } else {
                                None
                            }
                        })
                        .unwrap_or(0);
                    if collected.len() >= hdr_end + 4 + content_len {
                        break;
                    }
                }
            }
            let body = r#"{"ok":true}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
            String::from_utf8_lossy(&collected).to_string()
        });

        let live_agent = crate::services::agent::AgentHandle::Remote(
            crate::services::agent::RemoteAgentClient::new_with_pin(
                format!("http://127.0.0.1:{port}"),
                "tok".to_string(),
                None,
            ),
        );
        push_cloud_settings_fix_to_agent(&live_agent, &site, new_mem, new_upload)
            .await
            .expect("live agent PUT should succeed");

        let raw_req = server_task.await.unwrap();
        assert!(raw_req.starts_with("PUT /nginx/sites/cloud.example.com "), "raw req: {raw_req}");
        let (_, req_body) = raw_req.split_once("\r\n\r\n").unwrap();
        let parsed: serde_json::Value = serde_json::from_str(req_body).unwrap();
        assert_eq!(parsed["php_memory_mb"], 256);
        assert_eq!(parsed["max_upload_mb"], 64);
        assert_eq!(parsed["waf_enabled"], true);
        assert_eq!(parsed["php_preset"], "wordpress");
    }

    #[test]
    fn test_is_public_thumbnail_domain_rejects_local_and_private() {
        assert!(is_public_thumbnail_domain("example.com"));
        assert!(is_public_thumbnail_domain("sub.dockpanel.dev"));
        assert!(!is_public_thumbnail_domain(""));
        assert!(!is_public_thumbnail_domain("localhost"));
        assert!(!is_public_thumbnail_domain("app.localhost"));
        assert!(!is_public_thumbnail_domain("mysite.test"));
        assert!(!is_public_thumbnail_domain("dev.local"));
        assert!(!is_public_thumbnail_domain("api.internal"));
        assert!(!is_public_thumbnail_domain("nas.lan"));
        assert!(!is_public_thumbnail_domain("intranet"));
        assert!(!is_public_thumbnail_domain("127.0.0.1"));
        assert!(!is_public_thumbnail_domain("10.0.0.1"));
        assert!(!is_public_thumbnail_domain("192.168.1.50"));
        assert!(!is_public_thumbnail_domain("172.16.5.4"));
        assert!(!is_public_thumbnail_domain("169.254.169.254"));
        assert!(!is_public_thumbnail_domain("::1"));
        assert!(!is_public_thumbnail_domain("[::1]"));
        assert!(!is_public_thumbnail_domain("8.8.8.8"));
    }

    #[tokio::test]
    async fn test_disk_usage_cache_swr_fresh_and_stale() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let hit_count = Arc::new(AtomicUsize::new(0));
        let hit_count_srv = hit_count.clone();

        let srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let hc = hit_count_srv.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = sock.read(&mut buf).await;
                    let n = hc.fetch_add(1, Ordering::SeqCst) + 1;
                    let body = if n == 1 {
                        r#"{"a.com":1000}"#
                    } else if n == 2 {
                        r#"{"a.com":2500}"#
                    } else {
                        r#"{"a.com":3000}"#
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let agent = crate::services::agent::AgentHandle::Remote(
            crate::services::agent::RemoteAgentClient::new_with_pin(
                format!("http://127.0.0.1:{port}"),
                "tok".to_string(),
                None,
            ),
        );
        let cache = Arc::new(Mutex::new(crate::DiskUsageCache::default()));
        let server_id = Uuid::new_v4();

        // 1. Cold miss -> fetches from agent (hit 1)
        let d1 = get_cached_disk_usages(&cache, server_id, &agent, false).await;
        assert_eq!(d1.get("a.com").copied(), Some(1000));
        assert_eq!(hit_count.load(Ordering::SeqCst), 1);

        // 2. Fresh hit (<180s) -> returns cached 1000 without calling agent
        let d2 = get_cached_disk_usages(&cache, server_id, &agent, false).await;
        assert_eq!(d2.get("a.com").copied(), Some(1000));
        assert_eq!(hit_count.load(Ordering::SeqCst), 1);

        // 3. Stale hit (>=180s) -> returns stale 1000 immediately and triggers 1 background refresh
        {
            let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((ts, _)) = guard.entries.get_mut(&server_id) {
                *ts = Instant::now() - Duration::from_secs(200);
            }
        }
        let d3 = get_cached_disk_usages(&cache, server_id, &agent, false).await;
        assert_eq!(d3.get("a.com").copied(), Some(1000));

        let mut updated = false;
        for _ in 0..40 {
            tokio::time::sleep(Duration::from_millis(25)).await;
            if hit_count.load(Ordering::SeqCst) >= 2 {
                let d4 = get_cached_disk_usages(&cache, server_id, &agent, false).await;
                if d4.get("a.com").copied() == Some(2500) {
                    updated = true;
                    break;
                }
            }
        }
        assert!(updated, "stale SWR background refresh must update cache to 2500");
        assert_eq!(hit_count.load(Ordering::SeqCst), 2);

        // 4. force_refresh=true bypasses fresh cache
        let d5 = get_cached_disk_usages(&cache, server_id, &agent, true).await;
        assert_eq!(d5.get("a.com").copied(), Some(3000));
        assert_eq!(hit_count.load(Ordering::SeqCst), 3);

        // 5. Stale background write with old generation must NOT overwrite newer generation,
        //    and cache hard-cap at 256 evicts oldest entry.
        {
            let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
            let old_gen = guard.generations.get(&server_id).copied().unwrap_or(0);
            drop(guard);
            invalidate_disk_usage_cache(&cache, server_id);
            let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
            store_disk_usage_cache_entry(
                &mut guard,
                server_id,
                old_gen,
                HashMap::from([("stale.com".to_string(), 999)]),
            );
            assert!(
                !guard.entries.contains_key(&server_id),
                "stale generation write must be discarded after invalidation"
            );

            let oldest_id = Uuid::new_v4();
            guard.entries.insert(
                oldest_id,
                (
                    Instant::now() - Duration::from_secs(60),
                    HashMap::from([("oldest.com".to_string(), 1)]),
                ),
            );
            for i in 0..DISK_USAGE_CACHE_MAX_ENTRIES {
                let id = Uuid::new_v4();
                store_disk_usage_cache_entry(
                    &mut guard,
                    id,
                    0,
                    HashMap::from([(format!("site{i}.com"), i as u64)]),
                );
            }
            assert!(guard.entries.len() <= DISK_USAGE_CACHE_MAX_ENTRIES);
            assert!(!guard.entries.contains_key(&oldest_id));
        }

        srv.abort();
    }

    #[tokio::test]
    async fn test_cloud_thumbnail_svg_ttl_and_poison_guard() {
        let tmp = std::env::temp_dir().join(format!("dockpanel_cloud_thumb_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let bin_path = tmp.join("site.test.bin");
        let ct_path = tmp.join("site.test.ct");

        // 1. Poisoned SVG must be rejected
        std::fs::write(&bin_path, b"<svg onload=alert(1)>POISON</svg>").unwrap();
        std::fs::write(&ct_path, "image/svg+xml").unwrap();
        assert!(read_cached_cloud_thumbnail(&bin_path, &ct_path).await.is_none());

        // 2. Valid locally-generated SVG within 24h TTL is served
        let safe_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="600" height="320" viewBox="0 0 600 320"><rect width="600" height="320" fill="#0f172a"/></svg>"##;
        std::fs::write(&bin_path, safe_svg).unwrap();
        let hit = read_cached_cloud_thumbnail(&bin_path, &ct_path).await;
        assert!(hit.is_some());
        let (bytes, ct, _) = hit.unwrap();
        assert_eq!(ct, "image/svg+xml");
        assert_eq!(bytes.as_slice(), safe_svg.as_slice());

        // 3. Expired (>24h) SVG is rejected so caller refreshes
        let expired = std::time::SystemTime::now() - Duration::from_secs(25 * 3600);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&bin_path)
            .unwrap()
            .set_modified(expired)
            .unwrap();
        assert!(read_cached_cloud_thumbnail(&bin_path, &ct_path).await.is_none());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn test_resolve_site_is_wordpress_presets_and_batch_fallback() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let now = chrono::Utc::now();
        let base_site = Site {
            id: Uuid::new_v4(),
            user_id: Uuid::new_v4(),
            server_id: Some(Uuid::new_v4()),
            domain: "wpcheck.example.com".to_string(),
            runtime: "php".to_string(),
            status: "active".to_string(),
            proxy_port: None,
            php_version: Some("8.4".to_string()),
            root_path: None,
            ssl_enabled: true,
            ssl_cert_path: None,
            ssl_key_path: None,
            ssl_expiry: None,
            ssl_profile: None,
            ssl_renewal_at: None,
            ssl_renewal_checked_at: None,
            ssl_challenge: None,
            ssl_cert_subject: None,
            ssl_wildcard: None,
            ssl_dns_zone_id: None,
            rate_limit: None,
            max_upload_mb: 64,
            php_memory_mb: 256,
            php_max_workers: 4,
            custom_nginx: None,
            php_preset: None,
            app_command: None,
            parent_site_id: None,
            synced_at: None,
            enabled: true,
            fastcgi_cache: false,
            redis_cache: false,
            redis_db: 0,
            waf_enabled: false,
            waf_mode: "off".to_string(),
            csp_policy: None,
            permissions_policy: None,
            bot_protection: "off".to_string(),
            bandwidth_quota_mb: None,
            bandwidth_suspended_at: None,
            sftp_enabled: false,
            sftp_uid: None,
            sftp_gid: None,
            created_at: now,
            updated_at: now,
        };
        let cache = Arc::new(Mutex::new(crate::WpDetectCache::default()));

        // 1. php_preset == wordpress -> Some(true) without agent call
        let mut preset_wp = base_site.clone();
        preset_wp.php_preset = Some("wordpress".to_string());
        assert_eq!(resolve_site_is_wordpress_with_agent(&cache, &preset_wp, None).await, Some(true));

        // 2. runtime != php -> Some(false) without agent call
        let mut node_site = base_site.clone();
        node_site.runtime = "node".to_string();
        assert_eq!(resolve_site_is_wordpress_with_agent(&cache, &node_site, None).await, Some(false));

        // 3. PHP non-preset calls POST /wordpress/sites/batch and caches for 60s
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits_srv = hits.clone();
        let srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { break; };
                let hc = hits_srv.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = sock.read(&mut buf).await;
                    let n = hc.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                    let (status, body) = if n == 1 {
                        (
                            "200 OK",
                            r#"[{"domain":"wpcheck.example.com","installed":true,"version":"6.7.1","update_available":null}]"#,
                        )
                    } else if n == 2 {
                        ("200 OK", r#"[]"#)
                    } else {
                        ("404 Not Found", r#"{"error":"not found"}"#)
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let agent = crate::services::agent::AgentHandle::Remote(
            crate::services::agent::RemoteAgentClient::new_with_pin(
                format!("http://127.0.0.1:{port}"),
                "tok".to_string(),
                None,
            ),
        );
        assert_eq!(
            resolve_site_is_wordpress_with_agent(&cache, &base_site, Some(agent.clone())).await,
            Some(true)
        );
        // Second call hits 60s cache (agent hit count remains 1)
        assert_eq!(
            resolve_site_is_wordpress_with_agent(&cache, &base_site, Some(agent.clone())).await,
            Some(true)
        );
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);

        // 4. Empty [] response for non-WP PHP domain -> returns Some(false) and caches it
        let mut non_wp = base_site.clone();
        non_wp.domain = "laravel.example.com".to_string();
        assert_eq!(
            resolve_site_is_wordpress_with_agent(&cache, &non_wp, Some(agent.clone())).await,
            Some(false)
        );
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 2);

        // 5. Different domain when agent returns 404 -> omits is_wordpress (None) so frontend falls back
        let mut site_other = base_site.clone();
        site_other.domain = "older-agent.example.com".to_string();
        assert_eq!(
            resolve_site_is_wordpress_with_agent(&cache, &site_other, Some(agent)).await,
            None
        );

        srv.abort();
    }

    #[test]
    fn test_is_valid_php_version_accepts_dynamic_and_rejects_junk() {
        for v in PHP_VERSIONS {
            assert!(is_valid_php_version(v), "baseline {v} must validate");
        }
        for v in ["7.4", "8.0", "8.6", "9.0", "10.0", "99.99"] {
            assert!(is_valid_php_version(v), "dynamic version {v} must be accepted");
        }
        for bad in [
            "",
            "6.9",
            "100.0",
            "8.100",
            "08.3",
            "8.03",
            "8",
            "8.3.1",
            "8.3-fpm",
            "8.3; id",
            "../8.3",
        ] {
            assert!(!is_valid_php_version(bad), "junk '{bad}' must be rejected");
        }
    }

    fn make_rename_test_state() -> AppState {
        let config = Arc::new(crate::config::Config {
            database_url: "postgres://mock:mock@127.0.0.1:5432/mock".into(),
            jwt_secret: "mock-jwt-secret-at-least-32-chars-long-security".into(),
            agent_socket: "/var/run/dockpanel/agent.sock".into(),
            agent_token: "mock-agent-token".into(),
            listen_addr: "127.0.0.1:3080".into(),
            db_max_connections: 1,
            base_url: String::new(),
            cors_origins: vec![],
        });
        let (notif_tx, _) = tokio::sync::broadcast::channel(4);
        let (shutdown_tx, _) = tokio::sync::broadcast::channel(1);
        let db = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .connect_lazy("postgres://mock:mock@127.0.0.1:5432/mock")
            .expect("lazy pool");
        let agent = crate::services::agent::AgentClient::new(
            config.agent_socket.clone(),
            config.agent_token.clone(),
        );
        let agents = crate::services::agent::AgentRegistry::new(
            agent.clone(),
            db.clone(),
            config.jwt_secret.clone(),
        );
        AppState {
            db,
            config,
            agent,
            agents,
            login_attempts: Arc::new(Mutex::new(HashMap::new())),
            token_blacklist: Arc::new(tokio::sync::RwLock::new(HashSet::new())),
            twofa_attempts: Arc::new(Mutex::new(HashMap::new())),
            webhook_attempts: Arc::new(Mutex::new(HashMap::new())),
            agent_rate_limits: Arc::new(Mutex::new(HashMap::new())),
            provision_logs: Arc::new(Mutex::new(HashMap::new())),
            oauth_states: Arc::new(Mutex::new(HashMap::new())),
            notif_tx,
            sessions_revoked_at: Arc::new(tokio::sync::RwLock::new(None)),
            deploy_owners: Arc::new(Mutex::new(HashMap::new())),
            shutdown_tx,
            passkey_challenges: crate::routes::passkeys::new_challenge_store(),
            panel_update_state: crate::services::panel_update::new_state_handle(),
            disk_usage_cache: Arc::new(Mutex::new(crate::DiskUsageCache::default())),
            wp_detect_cache: Arc::new(Mutex::new(crate::WpDetectCache::default())),
            rename_locks: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    #[tokio::test]
    async fn test_rename_domain_rejects_client_role() {
        let state = make_rename_test_state();
        let client_claims = Claims {
            sub: Uuid::new_v4(),
            email: "client@example.test".to_string(),
            role: "client".to_string(),
            exp: usize::MAX,
            iat: 0,
            jti: None,
            key_id: None,
        };
        let err_res = rename_domain(
            State(state.clone()),
            AuthUser(client_claims.clone()),
            Path(Uuid::new_v4()),
            HeaderMap::new(),
            Json(serde_json::json!({ "new_domain": "new-site.example.com" })),
        )
        .await
        .expect_err("client role must be rejected before querying or mutating site");
        assert_eq!(err_res.0, StatusCode::FORBIDDEN);

        let preflight_err = rename_domain_preflight(
            State(state),
            AuthUser(client_claims),
            Path(Uuid::new_v4()),
            HeaderMap::new(),
            Json(serde_json::json!({ "new_domain": "new-site.example.com" })),
        )
        .await
        .expect_err("client role must be rejected in preflight too");
        assert_eq!(preflight_err.0, StatusCode::FORBIDDEN);
    }

    #[test]
    fn test_rename_lock_guard_blocks_concurrent() {
        let locks: Arc<Mutex<HashSet<Uuid>>> = Arc::new(Mutex::new(HashSet::new()));
        let site_id = Uuid::new_v4();
        let other_id = Uuid::new_v4();

        let guard1 = RenameLockGuard::try_acquire(&locks, site_id)
            .expect("first acquire for site_id must succeed");

        let second = RenameLockGuard::try_acquire(&locks, site_id);
        match second {
            Err((status, _)) => assert_eq!(status, StatusCode::CONFLICT),
            Ok(_) => panic!("second concurrent lock acquisition for same site_id must fail with 409"),
        }

        // Different site_id can still be locked concurrently.
        let _other_guard = RenameLockGuard::try_acquire(&locks, other_id)
            .expect("acquire for distinct site_id must succeed");

        drop(guard1);
        let reacquired = RenameLockGuard::try_acquire(&locks, site_id);
        assert!(
            reacquired.is_ok(),
            "lock must be released automatically when RenameLockGuard is dropped"
        );
    }

    #[test]
    fn test_parse_agent_preflight_impacts_reads_exact_agent_keys() {
        let agent_impacts = serde_json::json!({
            "wordpress_detected": true,
            "is_multisite": false,
            "env_file_detected": true,
            "has_wp_hardening": true,
            "has_modsecurity": true,
            "has_fastcgi_cache": true,
            "has_password_protection": true,
            "has_redirects": true,
            "has_app_service": true,
            "has_sftp_jail": true,
            "has_wp_auto_update_cron": true,
        });
        assert_eq!(
            parse_agent_preflight_impacts(Some(&agent_impacts)),
            AgentPreflightImpacts {
                wordpress_detected: true,
                is_multisite: false,
                env_file_detected: true,
                has_wp_hardening: true,
                has_modsecurity: true,
                has_fastcgi_cache: true,
                has_password_protection: true,
                has_redirects: true,
                has_app_service: true,
                has_sftp_jail: true,
                has_wp_auto_update_cron: true,
            }
        );
        assert_eq!(
            parse_agent_preflight_impacts(None),
            AgentPreflightImpacts::default()
        );
    }

    #[test]
    fn test_rename_root_path_and_rollback_payload() {
        assert_eq!(normalize_site_root_path(None), None);
        assert_eq!(normalize_site_root_path(Some("   ")), None);
        assert_eq!(normalize_site_root_path(Some("/var/www")), None);
        assert_eq!(normalize_site_root_path(Some("/var/www/")), None);
        assert_eq!(
            normalize_site_root_path(Some("/var/www/old.example.com/")),
            Some("/var/www/old.example.com".to_string())
        );

        // Standard site keeping directory in place pins to site dir (not /public).
        assert_eq!(
            resolve_rename_root_path(None, "old.example.com", false),
            Some("/var/www/old.example.com".to_string())
        );
        assert_eq!(
            resolve_rename_root_path(Some("/var/www/"), "old.example.com", false),
            Some("/var/www/old.example.com".to_string())
        );
        // Moving a standard site (or one pinned to its own old dir) clears root_path.
        assert_eq!(resolve_rename_root_path(None, "old.example.com", true), None);
        assert_eq!(
            resolve_rename_root_path(Some("/var/www/old.example.com"), "old.example.com", true),
            None
        );
        assert_eq!(
            resolve_rename_root_path(
                Some("/var/www/old.example.com/public"),
                "old.example.com",
                true
            ),
            None
        );
        assert_eq!(
            resolve_rename_root_path(
                Some("/var/www/old.example.com/pub"),
                "old.example.com",
                true
            ),
            None
        );
        // Distinct custom root stays pinned.
        assert_eq!(
            resolve_rename_root_path(Some("/var/www/shared"), "old.example.com", false),
            Some("/var/www/shared".to_string())
        );
        assert_eq!(
            resolve_rename_root_path(Some("/var/www/shared"), "old.example.com", true),
            Some("/var/www/shared".to_string())
        );

        let now = chrono::Utc::now();
        let mut site = Site {
            id: Uuid::new_v4(),
            user_id: Uuid::new_v4(),
            server_id: None,
            domain: "old.example.com".to_string(),
            runtime: "php".to_string(),
            status: "active".to_string(),
            proxy_port: None,
            php_version: Some("8.4".to_string()),
            root_path: None,
            ssl_enabled: false,
            ssl_cert_path: None,
            ssl_key_path: None,
            ssl_expiry: None,
            ssl_profile: None,
            ssl_renewal_at: None,
            ssl_renewal_checked_at: None,
            ssl_challenge: None,
            ssl_cert_subject: None,
            ssl_wildcard: None,
            ssl_dns_zone_id: None,
            rate_limit: None,
            max_upload_mb: 64,
            php_memory_mb: 256,
            php_max_workers: 5,
            custom_nginx: None,
            php_preset: Some("wordpress".to_string()),
            app_command: None,
            parent_site_id: None,
            synced_at: None,
            enabled: true,
            fastcgi_cache: false,
            redis_cache: false,
            redis_db: 0,
            waf_enabled: false,
            waf_mode: "detection".to_string(),
            csp_policy: None,
            permissions_policy: None,
            bot_protection: "off".to_string(),
            bandwidth_quota_mb: None,
            bandwidth_suspended_at: None,
            sftp_enabled: false,
            sftp_uid: None,
            sftp_gid: None,
            created_at: now,
            updated_at: now,
        };

        // build_nginx_body omits root for default sites and emits it for custom roots.
        assert!(build_nginx_body(&site).get("root").is_none());
        site.root_path = Some("/var/www/pinned".to_string());
        assert_eq!(build_nginx_body(&site)["root"], "/var/www/pinned");
        site.root_path = None;

        // Rollback payload with move_directory=false and root_path=None preserves /var/www/old.example.com.
        let rb = build_rename_rollback_payload(&site, "old.example.com", false, true);
        assert_eq!(rb["new_domain"], "old.example.com");
        assert_eq!(rb["move_directory"], false);
        assert_eq!(rb["root_path"], "/var/www/old.example.com");
        assert_eq!(rb["site_config"]["root"], "/var/www/old.example.com");
        assert_eq!(rb["rewrite_urls"], true);
        assert_eq!(rb["add_old_domain_redirect"], false);

        // Rollback payload with move_directory=true leaves root_path null and omits site_config.root.
        let rb_move = build_rename_rollback_payload(&site, "old.example.com", true, false);
        assert!(rb_move["root_path"].is_null());
        assert!(rb_move["site_config"].get("root").is_none());

        // Prefixed feedback merging surfaces agent rollback warnings and deduplicates them.
        let mut steps = Vec::new();
        let mut warnings = vec!["existing".to_string()];
        let rb_body = serde_json::json!({
            "steps": [
                { "step": "rewrite_wp_config", "status": "warn", "detail": "read-only" }
            ],
            "warnings": ["existing", "Could not revert wp-config.php"]
        });
        merge_agent_rename_feedback_with_prefix(&rb_body, Some("rollback_"), &mut steps, &mut warnings);
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].step, "rollback_rewrite_wp_config");
        assert_eq!(steps[0].status, "warn");
        assert_eq!(warnings, vec!["existing", "Could not revert wp-config.php"]);
    }
}

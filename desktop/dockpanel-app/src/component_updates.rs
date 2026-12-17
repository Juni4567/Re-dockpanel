use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const CACHE_TTL_SECS: u64 = 24 * 60 * 60;

/// Fallback active/legacy PHP branches when offline and no cache exists yet.
/// Intentionally excludes unreleased future branches (such as 8.6) unless
/// upstream `windows.php.net/downloads/releases/releases.json` publishes them.
pub const FALLBACK_PHP_BRANCHES: &[(&str, bool)] = &[
    ("8.5", false),
    ("8.4", false),
    ("8.3", false),
    ("8.2", false),
    ("8.1", true),
    ("8.0", true),
    ("7.4", true),
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhpReleaseEntry {
    pub branch: String,
    pub latest_patch: String,
    pub download_url: Option<String>,
    #[serde(default)]
    pub sha256: Option<String>,
    pub eol: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhpCatalogCache {
    pub fetched_at_unix: u64,
    pub checked_at: String,
    pub entries: Vec<PhpReleaseEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComponentUpdateItem {
    pub id: String,
    pub name: String,
    pub category: String,
    #[serde(default)]
    pub description: String,
    pub installed: bool,
    pub installed_version: Option<String>,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub updatable: bool,
    pub detail: String,
    pub release_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_mb: Option<u64>,
    #[serde(default)]
    pub requires: Vec<String>,
    #[serde(default)]
    pub is_service: bool,
    #[serde(default)]
    pub running: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui_port: Option<u16>,
    #[serde(default)]
    pub removable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_use_reason: Option<String>,
}

pub type ComponentStatus = ComponentUpdateItem;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpstreamComponentsCatalog {
    pub fetched_at_unix: u64,
    pub checked_at: String,
    pub php_source: String,
    pub php_catalog: Vec<PhpReleaseEntry>,
    pub mariadb: Option<(String, String)>,
    pub redis: Option<(String, String)>,
    pub cloudflared: Option<(String, String)>,
    pub mkcert: Option<(String, String)>,
    pub wp_cli: Option<(String, String)>,
    pub composer: Option<(String, String)>,
    pub adminer: Option<(String, String)>,
    #[serde(default)]
    pub xdebug: Option<(String, String)>,
    #[serde(default)]
    pub portable: HashMap<String, (String, String)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComponentUpdatesSnapshot {
    pub checked_at: String,
    pub fetched_at_unix: u64,
    pub source: String,
    pub updates_available: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mail_catcher_port: Option<u16>,
    pub components: Vec<ComponentUpdateItem>,
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn cache_dir_for(config_dir: &Path) -> PathBuf {
    crate::cleanup::local_app_data_root(config_dir).join("cache")
}

/// Extract a numeric dotted version like `8.4.6` or `11.4.5` from arbitrary CLI/tag text.
pub fn extract_version(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            let mut dots = 0usize;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                if bytes[i] == b'.' {
                    dots += 1;
                }
                i += 1;
            }
            let cand = raw[start..i].trim_matches('.');
            if dots >= 1 && cand.split('.').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())) {
                return Some(cand.to_string());
            }
        } else {
            i += 1;
        }
    }
    None
}

/// Compare two dotted version strings numerically (e.g. `8.4.12` > `8.4.5`).
pub fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    let pa: Vec<u64> = a
        .trim()
        .trim_start_matches('v')
        .split('.')
        .map(|s| s.parse::<u64>().unwrap_or(0))
        .collect();
    let pb: Vec<u64> = b
        .trim()
        .trim_start_matches('v')
        .split('.')
        .map(|s| s.parse::<u64>().unwrap_or(0))
        .collect();
    let len = pa.len().max(pb.len());
    for i in 0..len {
        let av = *pa.get(i).unwrap_or(&0);
        let bv = *pb.get(i).unwrap_or(&0);
        match av.cmp(&bv) {
            std::cmp::Ordering::Equal => continue,
            ord => return ord,
        }
    }
    std::cmp::Ordering::Equal
}

pub fn is_newer_version(latest: &str, installed: &str) -> bool {
    compare_versions(latest, installed) == std::cmp::Ordering::Greater
}

/// Parse `https://windows.php.net/downloads/releases/releases.json` into structured x64 branches.
pub fn parse_windows_php_releases_json(raw: &serde_json::Value) -> Vec<PhpReleaseEntry> {
    let Some(obj) = raw.as_object() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (branch, val) in obj {
        // Branch keys look like "8.4", "8.3", "8.2", "8.5", etc.
        let mut parts = branch.split('.');
        let ok_branch = matches!(
            (
                parts.next().and_then(|s| s.parse::<u32>().ok()),
                parts.next().and_then(|s| s.parse::<u32>().ok()),
                parts.next()
            ),
            (Some(maj), Some(_), None) if maj >= 7
        );
        if !ok_branch {
            continue;
        }
        let latest_patch = val
            .get("version")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("{branch}.0"));

        // Prefer NTS x64 zip build for CGI/CLI workers, fallback to TS x64
        let mut download_url: Option<String> = None;
        let mut sha256: Option<String> = None;
        if let Some(map) = val.as_object() {
            let mut candidates: Vec<(&String, &serde_json::Value)> = map
                .iter()
                .filter(|(k, _)| (k.starts_with("nts-vs") || k.starts_with("ts-vs")) && k.ends_with("-x64"))
                .collect();
            candidates.sort_by(|a, b| a.0.cmp(b.0)); // "nts-" sorts before "ts-"
            for (_, build) in candidates {
                if let Some(zip_obj) = build.get("zip") {
                    if let Some(zip_path) = zip_obj.get("path").and_then(|p| p.as_str()) {
                        download_url = Some(format!("https://windows.php.net/downloads/releases/{zip_path}"));
                        sha256 = zip_obj
                            .get("sha256")
                            .and_then(|s| s.as_str())
                            .map(|s| s.trim().to_ascii_lowercase())
                            .filter(|s| s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit()));
                        break;
                    }
                }
            }
        }

        out.push(PhpReleaseEntry {
            branch: branch.clone(),
            latest_patch,
            download_url,
            sha256,
            eol: false,
        });
    }
    out.sort_by(|a, b| compare_versions(&b.branch, &a.branch));
    out
}

pub fn load_php_catalog_cache(data_dir: &Path) -> Option<PhpCatalogCache> {
    let path = cache_dir_for(data_dir).join("php_releases_catalog.json");
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

#[cfg(not(test))]
fn save_php_catalog_cache(data_dir: &Path, cache: &PhpCatalogCache) {
    let dir = cache_dir_for(data_dir);
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(json) = serde_json::to_string_pretty(cache) {
        let _ = std::fs::write(dir.join("php_releases_catalog.json"), json);
    }
}

/// Fetch live PHP Windows releases catalog (with 24h on-disk cache and graceful offline fallback).
pub async fn get_php_release_catalog(data_dir: &Path, force_refresh: bool) -> (Vec<PhpReleaseEntry>, String, String) {
    let now = now_unix();
    if !force_refresh {
        if let Some(cached) = load_php_catalog_cache(data_dir) {
            if now.saturating_sub(cached.fetched_at_unix) < CACHE_TTL_SECS && !cached.entries.is_empty() {
                return (cached.entries, "cache".to_string(), cached.checked_at);
            }
        }
    }

    #[cfg(not(test))]
    {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .user_agent(crate::downloads::desktop_user_agent())
            .build()
            .unwrap_or_default();

        if let Ok(resp) = client
            .get("https://windows.php.net/downloads/releases/releases.json")
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(val) = resp.json::<serde_json::Value>().await {
                    let entries = parse_windows_php_releases_json(&val);
                    if !entries.is_empty() {
                        let checked_at = chrono::Utc::now().to_rfc3339();
                        let cache = PhpCatalogCache {
                            fetched_at_unix: now,
                            checked_at: checked_at.clone(),
                            entries: entries.clone(),
                        };
                        save_php_catalog_cache(data_dir, &cache);
                        return (entries, "live".to_string(), checked_at);
                    }
                }
            }
        }
    }

    // Fallback to stale cache if available, otherwise conservative static fallback
    if let Some(stale) = load_php_catalog_cache(data_dir) {
        if !stale.entries.is_empty() {
            return (stale.entries, "stale_cache".to_string(), stale.checked_at);
        }
    }

    let fallback = FALLBACK_PHP_BRANCHES
        .iter()
        .map(|(b, eol)| PhpReleaseEntry {
            branch: (*b).to_string(),
            latest_patch: format!("{b}.0"),
            download_url: None,
            sha256: None,
            eol: *eol,
        })
        .collect();
    (fallback, "fallback".to_string(), chrono::Utc::now().to_rfc3339())
}

/// Detect the exact installed patch version (e.g. `8.4.5`) for a `php.exe` binary.
pub fn detect_installed_php_patch(php_exe: &Path) -> Option<String> {
    let mut cmd = std::process::Command::new(php_exe);
    cmd.args(["-r", "echo PHP_VERSION;"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    extract_version(&text)
}

fn detect_cli_version(exe: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = std::process::Command::new(exe);
    cmd.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let out = cmd.output().ok()?;
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    extract_version(&combined)
}

/// Discover all locally installed PHP branch folders (`php8.4`, `php8.3`, etc.) under USERPROFILE\DockPanel\bin\php.
pub fn discover_installed_php_branches() -> Vec<String> {
    let mut branches = Vec::new();
    if let Some(base) = crate::state::dockpanel_php_dir() {
        if let Ok(entries) = std::fs::read_dir(base) {
            for entry in entries.flatten() {
                if !entry.path().is_dir() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().to_lowercase();
                if let Some(ver) = name.strip_prefix("php") {
                    if crate::frameworks::validate_php_version(ver).is_ok()
                        && entry.path().join("php.exe").is_file()
                    {
                        branches.push(ver.to_string());
                    }
                }
            }
        }
    }
    branches.sort_by(|a, b| compare_versions(b, a));
    branches.dedup();
    branches
}

/// Merge upstream live PHP branches, fallback legacy branches, and locally installed PHP branches.
pub fn merge_php_versions_list(
    catalog: &[PhpReleaseEntry],
    include_patch_probe: bool,
) -> Vec<serde_json::Value> {
    let installed = discover_installed_php_branches();
    merge_php_versions_with_local(catalog, &installed, include_patch_probe)
}

pub fn merge_php_versions_with_local(
    catalog: &[PhpReleaseEntry],
    local_installed_branches: &[String],
    include_patch_probe: bool,
) -> Vec<serde_json::Value> {
    let mut by_branch: BTreeMap<String, (Option<String>, bool)> = BTreeMap::new();

    // 1. Live / cached upstream branches (always non-EOL when listed in releases.json)
    for entry in catalog {
        by_branch.insert(entry.branch.clone(), (Some(entry.latest_patch.clone()), entry.eol));
    }

    // 2. Keep known legacy branches available (marked EOL if not in active upstream list)
    for &(branch, eol) in FALLBACK_PHP_BRANCHES {
        by_branch
            .entry(branch.to_string())
            .or_insert((None, eol));
    }

    // 3. Always include any locally installed PHP branch folder
    for installed_branch in local_installed_branches {
        by_branch.entry(installed_branch.clone()).or_insert((None, false));
    }

    let mut ordered: Vec<(String, Option<String>, bool)> = by_branch
        .into_iter()
        .map(|(b, (latest, eol))| (b, latest, eol))
        .collect();
    ordered.sort_by(|a, b| compare_versions(&b.0, &a.0));

    let highest_installed = ordered
        .iter()
        .find(|(b, _, _)| crate::state::find_php_binary_exact(b).is_some())
        .map(|(b, _, _)| b.clone())
        .unwrap_or_else(|| "8.4".to_string());

    ordered
        .into_iter()
        .map(|(ver, latest_patch, eol)| {
            let exe = crate::state::find_php_binary_exact(&ver);
            let installed = exe.is_some();
            let installed_patch = if include_patch_probe {
                exe.as_deref().and_then(detect_installed_php_patch)
            } else {
                None
            };
            let update_available = match (installed_patch.as_deref(), latest_patch.as_deref()) {
                (Some(inst), Some(lat)) => is_newer_version(lat, inst),
                _ => false,
            };
            serde_json::json!({
                "version": ver,
                "installed": installed,
                "installed_patch": installed_patch,
                "latest_patch": latest_patch,
                "update_available": update_available,
                "eol": eol,
                "fpm_running": installed,
                "socket": exe.as_ref().map(|p| p.to_string_lossy().to_string()).unwrap_or_default(),
                "default": ver == highest_installed,
            })
        })
        .collect()
}

#[cfg(not(test))]
async fn fetch_github_latest_tag(client: &reqwest::Client, repo: &str) -> Option<(String, String)> {
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let resp = client.get(&url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let val: serde_json::Value = resp.json().await.ok()?;
    let tag = val.get("tag_name").and_then(|v| v.as_str())?;
    let ver = extract_version(tag)?;
    let html_url = val
        .get("html_url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    Some((ver, html_url))
}

#[cfg(not(test))]
async fn fetch_latest_mariadb_lts(client: &reqwest::Client) -> Option<(String, String)> {
    let resp = client
        .get("https://downloads.mariadb.org/rest-api/mariadb/")
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let val: serde_json::Value = resp.json().await.ok()?;
    let releases = val.get("major_releases")?.as_array()?;
    // Pick newest stable GA release
    for rel in releases {
        let status = rel.get("release_status").and_then(|v| v.as_str()).unwrap_or("");
        if status.eq_ignore_ascii_case("Stable") {
            if let Some(ver) = rel.get("release_id").and_then(|v| v.as_str()) {
                return Some((
                    ver.to_string(),
                    format!("https://mariadb.org/download/?t=mariadb&p=mariadb&r={ver}"),
                ));
            }
        }
    }
    None
}

#[cfg(not(test))]
async fn fetch_latest_composer(client: &reqwest::Client) -> Option<(String, String)> {
    let resp = client.get("https://getcomposer.org/versions").send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let val: serde_json::Value = resp.json().await.ok()?;
    let ver = val
        .get("stable")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|e| e.get("version"))
        .and_then(|v| v.as_str())?;
    Some((ver.to_string(), "https://getcomposer.org/changelog/".to_string()))
}

pub fn load_upstream_catalog_cache(data_dir: &Path) -> Option<UpstreamComponentsCatalog> {
    let path = cache_dir_for(data_dir).join("components_upstream_catalog.json");
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn save_upstream_catalog_cache(data_dir: &Path, catalog: &UpstreamComponentsCatalog) {
    let dir = cache_dir_for(data_dir);
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(json) = serde_json::to_string_pretty(catalog) {
        let _ = std::fs::write(dir.join("components_upstream_catalog.json"), json);
    }
}

async fn fetch_upstream_components_catalog(
    data_dir: &Path,
    force_refresh: bool,
    stale: Option<UpstreamComponentsCatalog>,
) -> (UpstreamComponentsCatalog, String) {
    #[cfg(test)]
    {
        let _ = (data_dir, force_refresh);
        if let Some(s) = stale {
            return (s, "cache".to_string());
        }
        let fallback_php = FALLBACK_PHP_BRANCHES
            .iter()
            .map(|(b, eol)| PhpReleaseEntry {
                branch: (*b).to_string(),
                latest_patch: format!("{b}.0"),
                download_url: None,
                sha256: None,
                eol: *eol,
            })
            .collect();
        return (
            UpstreamComponentsCatalog {
                fetched_at_unix: now_unix(),
                checked_at: chrono::Utc::now().to_rfc3339(),
                php_source: "fallback".to_string(),
                php_catalog: fallback_php,
                mariadb: None,
                redis: None,
                cloudflared: None,
                mkcert: None,
                wp_cli: None,
                composer: None,
                adminer: None,
                xdebug: None,
                portable: HashMap::new(),
            },
            "fallback".to_string(),
        );
    }

    #[cfg(not(test))]
    {
        let now = now_unix();
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .user_agent(crate::downloads::desktop_user_agent())
            .build()
            .unwrap_or_default();

        let (
            php_fut,
            mdb_fut,
            cf_fut,
            wp_fut,
            mkcert_fut,
            comp_fut,
            adminer_fut,
            redis_fut,
            xdebug_fut,
            portable_fut,
        ) = (
            get_php_release_catalog(data_dir, force_refresh),
            fetch_latest_mariadb_lts(&client),
            fetch_github_latest_tag(&client, "cloudflare/cloudflared"),
            fetch_github_latest_tag(&client, "wp-cli/wp-cli"),
            fetch_github_latest_tag(&client, "FiloSottile/mkcert"),
            fetch_latest_composer(&client),
            fetch_github_latest_tag(&client, "vrana/adminer"),
            fetch_github_latest_tag(&client, "redis-windows/redis-windows"),
            fetch_github_latest_tag(&client, "xdebug/xdebug"),
            crate::modules::fetch_portable_upstream_catalog(&client),
        );

        let (
            (php_catalog, php_source, checked_at),
            latest_mdb,
            latest_cf,
            latest_wp,
            latest_mkcert,
            latest_comp,
            latest_adminer,
            latest_redis,
            latest_xdebug,
            mut portable_live,
        ) = tokio::join!(
            php_fut,
            mdb_fut,
            cf_fut,
            wp_fut,
            mkcert_fut,
            comp_fut,
            adminer_fut,
            redis_fut,
            xdebug_fut,
            portable_fut
        );

        let any_tool_live = latest_mdb.is_some()
            || latest_cf.is_some()
            || latest_wp.is_some()
            || latest_mkcert.is_some()
            || latest_comp.is_some()
            || latest_adminer.is_some()
            || latest_redis.is_some()
            || latest_xdebug.is_some()
            || !portable_live.is_empty();

        if let Some(ref s) = stale {
            for (k, v) in &s.portable {
                portable_live.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }

        let catalog = UpstreamComponentsCatalog {
            fetched_at_unix: now,
            checked_at,
            php_source: php_source.clone(),
            php_catalog,
            mariadb: latest_mdb.or_else(|| stale.as_ref().and_then(|s| s.mariadb.clone())),
            redis: latest_redis.or_else(|| stale.as_ref().and_then(|s| s.redis.clone())),
            cloudflared: latest_cf.or_else(|| stale.as_ref().and_then(|s| s.cloudflared.clone())),
            mkcert: latest_mkcert.or_else(|| stale.as_ref().and_then(|s| s.mkcert.clone())),
            wp_cli: latest_wp.or_else(|| stale.as_ref().and_then(|s| s.wp_cli.clone())),
            composer: latest_comp.or_else(|| stale.as_ref().and_then(|s| s.composer.clone())),
            adminer: latest_adminer.or_else(|| stale.as_ref().and_then(|s| s.adminer.clone())),
            xdebug: latest_xdebug.or_else(|| stale.as_ref().and_then(|s| s.xdebug.clone())),
            portable: portable_live,
        };

        if php_source == "live" || any_tool_live {
            save_upstream_catalog_cache(data_dir, &catalog);
        }

        (catalog, php_source)
    }
}

struct LocalModuleProbeCtx {
    config_dir: PathBuf,
    default_php_version: Option<String>,
    sites: Vec<crate::state::LocalSite>,
    mariadb_port: Option<u16>,
    redis_port: Option<u16>,
    active_tunnel_count: usize,
    mail_catcher_smtp_port: Option<u16>,
    managed_modules: HashMap<String, (u16, Option<u16>)>,
}

fn build_component_items_from_local(
    ctx: &LocalModuleProbeCtx,
    catalog: &UpstreamComponentsCatalog,
) -> Vec<ComponentUpdateItem> {
    let mut components: Vec<ComponentUpdateItem> = Vec::new();
    let php_map: HashMap<String, PhpReleaseEntry> = catalog
        .php_catalog
        .iter()
        .cloned()
        .map(|e| (e.branch.clone(), e))
        .collect();

    // Ensure any legacy composer.phar is migrated cleanly to ~/DockPanel/bin/php/composer.phar
    let canonical_composer = crate::frameworks::ensure_canonical_composer_migrated();

    // 1. PHP branches (every installed branch + newest active upstream branch if not installed)
    let mut php_branches = discover_installed_php_branches();
    if let Some(newest) = catalog.php_catalog.first() {
        if !php_branches.contains(&newest.branch) {
            php_branches.insert(0, newest.branch.clone());
        }
    }
    if php_branches.is_empty() {
        php_branches.push("8.4".to_string());
    }
    for branch in php_branches {
        let exe = crate::state::find_php_binary_exact(&branch);
        let installed = exe.is_some();
        let installed_ver = exe.as_deref().and_then(detect_installed_php_patch);
        let latest_ver = php_map.get(&branch).map(|e| e.latest_patch.clone());
        let update_available = match (installed_ver.as_deref(), latest_ver.as_deref()) {
            (Some(inst), Some(lat)) => is_newer_version(lat, inst),
            _ => false,
        };
        let sites_using: Vec<String> = ctx
            .sites
            .iter()
            .filter(|s| s.runtime == "php" && s.php_version.trim() == branch)
            .map(|s| s.domain.clone())
            .collect();
        let is_default = ctx
            .default_php_version
            .as_deref()
            .is_some_and(|v| v.trim() == branch);
        let in_use_reason = if !installed {
            None
        } else if is_default {
            Some("Selected as Default PHP Version".to_string())
        } else if !sites_using.is_empty() {
            Some(format!("Used by {}", sites_using.join(", ")))
        } else {
            None
        };
        let removable = installed && in_use_reason.is_none();

        components.push(ComponentUpdateItem {
            id: format!("php:{branch}"),
            name: format!("PHP {branch}"),
            category: "runtimes".to_string(),
            description: "PHP CLI & FastCGI runtime for local websites and tools.".to_string(),
            installed,
            installed_version: installed_ver.clone(),
            latest_version: latest_ver.clone(),
            update_available,
            updatable: true,
            detail: if installed {
                if update_available {
                    format!(
                        "Patch update available ({} → {}).",
                        installed_ver.as_deref().unwrap_or(&branch),
                        latest_ver.as_deref().unwrap_or(&branch)
                    )
                } else {
                    format!("Installed ({}).", installed_ver.as_deref().unwrap_or(&branch))
                }
            } else {
                format!(
                    "Latest active PHP branch ({}) available for 1-click install.",
                    latest_ver.as_deref().unwrap_or(&branch)
                )
            },
            release_url: Some("https://windows.php.net/download/".to_string()),
            note: None,
            size_mb: Some(65),
            requires: Vec::new(),
            is_service: false,
            running: false,
            port: None,
            ui_port: None,
            removable,
            in_use_reason,
        });
    }

    // 2. MariaDB
    let mdb_exe = crate::mariadb::find_mariadbd_binary();
    let mdb_installed = mdb_exe.is_some();
    let mdb_managed = mdb_exe
        .as_deref()
        .map(crate::mariadb::is_managed_mariadb_binary)
        .unwrap_or(false);
    let mdb_ver = mdb_exe
        .as_deref()
        .and_then(|p| detect_cli_version(p, &["--version"]));
    let mdb_upd = match (mdb_ver.as_deref(), catalog.mariadb.as_ref().map(|x| x.0.as_str())) {
        (Some(inst), Some(lat)) => is_newer_version(lat, inst),
        _ => false,
    };
    components.push(ComponentUpdateItem {
        id: "mariadb".to_string(),
        name: "MariaDB Server".to_string(),
        category: "databases".to_string(),
        description: "Open-source MySQL-compatible local SQL database server.".to_string(),
        installed: mdb_installed,
        installed_version: mdb_ver,
        latest_version: catalog.mariadb.as_ref().map(|x| x.0.clone()),
        update_available: mdb_upd,
        updatable: !mdb_installed || mdb_managed,
        detail: if mdb_installed {
            if mdb_managed {
                "Bundled local SQL database server.".to_string()
            } else {
                format!(
                    "Using external MariaDB binary ({}).",
                    mdb_exe
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default()
                )
            }
        } else {
            "Not installed yet — click Install to enable local databases.".to_string()
        },
        release_url: catalog.mariadb.as_ref().map(|x| x.1.clone()),
        note: (mdb_installed && !mdb_managed).then(|| "Externally managed".to_string()),
        size_mb: Some(115),
        requires: Vec::new(),
        is_service: true,
        running: ctx.mariadb_port.is_some(),
        port: ctx.mariadb_port,
        ui_port: None,
        removable: mdb_installed && mdb_managed,
        in_use_reason: (mdb_installed && !mdb_managed)
            .then(|| "Externally managed MariaDB installation".to_string()),
    });

    // 3. Redis
    let redis_exe = crate::redis_service::find_redis_binary();
    let redis_installed = redis_exe.is_some();
    let redis_managed = redis_exe
        .as_deref()
        .map(crate::redis_service::is_managed_redis_binary)
        .unwrap_or(false);
    let redis_updatable = !redis_installed || redis_managed;
    let redis_note = if redis_installed && !redis_managed {
        Some("Externally managed".to_string())
    } else {
        None
    };
    let redis_ver = redis_exe
        .as_deref()
        .and_then(|p| detect_cli_version(p, &["--version"]));
    let redis_upd = match (redis_ver.as_deref(), catalog.redis.as_ref().map(|x| x.0.as_str())) {
        (Some(inst), Some(lat)) => is_newer_version(lat, inst),
        _ => false,
    };
    components.push(ComponentUpdateItem {
        id: "redis".to_string(),
        name: "Redis Cache".to_string(),
        category: "caching".to_string(),
        description: "In-memory object, session, and queue cache for WordPress & Laravel.".to_string(),
        installed: redis_installed,
        installed_version: redis_ver,
        latest_version: catalog.redis.as_ref().map(|x| x.0.clone()),
        update_available: redis_upd,
        updatable: redis_updatable,
        detail: if redis_installed {
            if redis_managed {
                "Local Redis object & queue cache.".to_string()
            } else {
                format!(
                    "Using external Redis binary ({}).",
                    redis_exe
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default()
                )
            }
        } else {
            "Optional in-memory cache for WordPress & Laravel.".to_string()
        },
        release_url: catalog.redis.as_ref().map(|x| x.1.clone()),
        note: redis_note,
        size_mb: Some(6),
        requires: Vec::new(),
        is_service: true,
        running: ctx.redis_port.is_some(),
        port: ctx.redis_port,
        ui_port: None,
        removable: redis_installed && redis_managed,
        in_use_reason: (redis_installed && !redis_managed)
            .then(|| "Externally managed Redis binary".to_string()),
    });

    // 4. cloudflared
    let cf_exe = crate::tunnels::find_cloudflared_binary();
    let cf_installed = cf_exe.is_some();
    let cf_managed = cf_exe
        .as_deref()
        .map(crate::tunnels::is_managed_cloudflared_binary)
        .unwrap_or(false);
    let cf_ver = cf_exe
        .as_deref()
        .and_then(|p| detect_cli_version(p, &["--version"]));
    let cf_upd = match (cf_ver.as_deref(), catalog.cloudflared.as_ref().map(|x| x.0.as_str())) {
        (Some(inst), Some(lat)) => is_newer_version(lat, inst),
        _ => false,
    };
    let cf_in_use = if cf_installed && !cf_managed {
        Some("Externally managed cloudflared binary".to_string())
    } else if ctx.active_tunnel_count > 0 {
        Some(format!("{} active Cloudflare tunnel running", ctx.active_tunnel_count))
    } else {
        None
    };
    components.push(ComponentUpdateItem {
        id: "cloudflared".to_string(),
        name: "Cloudflare Tunnel (cloudflared)".to_string(),
        category: "security".to_string(),
        description: "Cloudflare Quick Tunnel daemon for instant HTTPS Live Preview URLs.".to_string(),
        installed: cf_installed,
        installed_version: cf_ver,
        latest_version: catalog.cloudflared.as_ref().map(|x| x.0.clone()),
        update_available: cf_upd,
        updatable: !cf_installed || cf_managed,
        detail: "Powers 1-click Live Preview sharing URLs.".to_string(),
        release_url: catalog.cloudflared.as_ref().map(|x| x.1.clone()),
        note: (cf_installed && !cf_managed).then(|| "Externally managed".to_string()),
        size_mb: Some(38),
        requires: Vec::new(),
        is_service: false,
        running: ctx.active_tunnel_count > 0,
        port: None,
        ui_port: None,
        removable: cf_installed && cf_managed && ctx.active_tunnel_count == 0,
        in_use_reason: cf_in_use,
    });

    // 5. mkcert
    let mk_exe = crate::ssl::find_mkcert_binary();
    let mk_installed = mk_exe.is_some();
    let mk_managed = mk_exe
        .as_deref()
        .map(crate::ssl::is_managed_mkcert_binary)
        .unwrap_or(false);
    let mk_ver = mk_exe
        .as_deref()
        .and_then(|p| detect_cli_version(p, &["-version"]));
    let mk_upd = match (mk_ver.as_deref(), catalog.mkcert.as_ref().map(|x| x.0.as_str())) {
        (Some(inst), Some(lat)) => is_newer_version(lat, inst),
        _ => false,
    };
    components.push(ComponentUpdateItem {
        id: "mkcert".to_string(),
        name: "mkcert Local SSL CA".to_string(),
        category: "security".to_string(),
        description: "Local certificate authority issuing browser-trusted HTTPS certificates.".to_string(),
        installed: mk_installed,
        installed_version: mk_ver,
        latest_version: catalog.mkcert.as_ref().map(|x| x.0.clone()),
        update_available: mk_upd,
        updatable: !mk_installed || mk_managed,
        detail: "Issues browser-trusted local HTTPS certificates.".to_string(),
        release_url: catalog.mkcert.as_ref().map(|x| x.1.clone()),
        note: (mk_installed && !mk_managed).then(|| "Externally managed".to_string()),
        size_mb: Some(5),
        requires: Vec::new(),
        is_service: false,
        running: false,
        port: None,
        ui_port: None,
        removable: mk_installed && mk_managed,
        in_use_reason: (mk_installed && !mk_managed)
            .then(|| "Externally managed mkcert binary".to_string()),
    });

    let target_php = ctx
        .default_php_version
        .as_deref()
        .and_then(crate::state::find_php_binary_exact)
        .or_else(|| crate::state::find_php_binary(None));

    // 6. WP-CLI
    let wp_phar = crate::state::dockpanel_php_dir().map(|d| d.join("wp-cli.phar"));
    let wp_installed = wp_phar.as_ref().map(|p| p.is_file()).unwrap_or(false);
    let wp_ver = if wp_installed {
        target_php.as_deref().and_then(|php| {
            let phar = wp_phar.as_ref()?;
            detect_cli_version(php, &[&phar.to_string_lossy(), "--version"])
        })
    } else {
        None
    };
    let wp_upd = match (wp_ver.as_deref(), catalog.wp_cli.as_ref().map(|x| x.0.as_str())) {
        (Some(inst), Some(lat)) => is_newer_version(lat, inst),
        _ => false,
    };
    components.push(ComponentUpdateItem {
        id: "wp_cli".to_string(),
        name: "WP-CLI".to_string(),
        category: "devtools".to_string(),
        description: "Official WordPress command-line toolkit for updates, search-replace, and cron.".to_string(),
        installed: wp_installed,
        installed_version: wp_ver,
        latest_version: catalog.wp_cli.as_ref().map(|x| x.0.clone()),
        update_available: wp_upd,
        updatable: true,
        detail: "WordPress command-line toolkit for updates, search-replace, and cron.".to_string(),
        release_url: catalog.wp_cli.as_ref().map(|x| x.1.clone()),
        note: None,
        size_mb: Some(7),
        requires: vec!["php".to_string()],
        is_service: false,
        running: false,
        port: None,
        ui_port: None,
        removable: wp_installed,
        in_use_reason: None,
    });

    // 7. Composer (canonical ~/DockPanel/bin/php/composer.phar)
    let comp_phar = canonical_composer.filter(|p| p.is_file());
    let comp_installed = comp_phar.is_some();
    let comp_ver = if comp_installed {
        target_php.as_deref().and_then(|php| {
            let phar = comp_phar.as_ref()?;
            detect_cli_version(php, &[&phar.to_string_lossy(), "--version", "--no-ansi"])
        })
    } else {
        None
    };
    let comp_upd = match (comp_ver.as_deref(), catalog.composer.as_ref().map(|x| x.0.as_str())) {
        (Some(inst), Some(lat)) => is_newer_version(lat, inst),
        _ => false,
    };
    components.push(ComponentUpdateItem {
        id: "composer".to_string(),
        name: "Composer".to_string(),
        category: "devtools".to_string(),
        description: "PHP dependency manager used for Laravel, Symfony, and CodeIgniter installs.".to_string(),
        installed: comp_installed,
        installed_version: comp_ver,
        latest_version: catalog.composer.as_ref().map(|x| x.0.clone()),
        update_available: comp_upd,
        updatable: true,
        detail: "PHP dependency manager used for Laravel & CodeIgniter installs.".to_string(),
        release_url: catalog.composer.as_ref().map(|x| x.1.clone()),
        note: None,
        size_mb: Some(3),
        requires: vec!["php".to_string()],
        is_service: false,
        running: false,
        port: None,
        ui_port: None,
        removable: comp_installed,
        in_use_reason: None,
    });

    // 8. Xdebug
    let xdebug_installed = target_php
        .as_deref()
        .map(crate::xdebug::is_xdebug_installed_for_php)
        .unwrap_or(false);
    let xdebug_ver = if xdebug_installed {
        target_php
            .as_deref()
            .and_then(crate::xdebug::detect_xdebug_version)
    } else {
        None
    };
    let xdebug_upd = match (
        xdebug_ver.as_deref(),
        catalog.xdebug.as_ref().map(|x| x.0.as_str()),
    ) {
        (Some(inst), Some(lat)) => is_newer_version(lat, inst),
        _ => false,
    };
    components.push(ComponentUpdateItem {
        id: "xdebug".to_string(),
        name: "Xdebug".to_string(),
        category: "devtools".to_string(),
        description: "Step debugger and profiler extension (ext/php_xdebug.dll) for VS Code & IDEs.".to_string(),
        installed: xdebug_installed,
        installed_version: xdebug_ver,
        latest_version: catalog.xdebug.as_ref().map(|x| x.0.clone()),
        update_available: xdebug_upd,
        updatable: true,
        detail: if xdebug_installed {
            "ABI-matched Xdebug extension installed for active PHP runtime.".to_string()
        } else {
            "Step debugger & profiler DLL for PHP (auto-configures VS Code launch.json).".to_string()
        },
        release_url: catalog
            .xdebug
            .as_ref()
            .map(|x| x.1.clone())
            .or_else(|| Some("https://xdebug.org/".to_string())),
        note: None,
        size_mb: Some(2),
        requires: vec!["php".to_string()],
        is_service: false,
        running: false,
        port: None,
        ui_port: None,
        removable: xdebug_installed,
        in_use_reason: None,
    });

    // 9. Adminer
    let adminer_path = crate::adminer::adminer_php_path(&ctx.config_dir);
    let adminer_installed = adminer_path.is_file();
    let adminer_ver = if adminer_installed {
        std::fs::read_to_string(&adminer_path).ok().and_then(|txt| {
            txt.lines()
                .take(40)
                .find(|l| l.contains("@version") || l.contains("Adminer "))
                .and_then(extract_version)
        })
    } else {
        None
    };
    let adminer_upd = match (adminer_ver.as_deref(), catalog.adminer.as_ref().map(|x| x.0.as_str())) {
        (Some(inst), Some(lat)) => is_newer_version(lat, inst),
        _ => false,
    };
    components.push(ComponentUpdateItem {
        id: "adminer".to_string(),
        name: "Adminer SQL Manager".to_string(),
        category: "databases".to_string(),
        description: "Lightweight single-file SQL browser for MariaDB & SQLite databases.".to_string(),
        installed: adminer_installed,
        installed_version: adminer_ver,
        latest_version: catalog.adminer.as_ref().map(|x| x.0.clone()),
        update_available: adminer_upd,
        updatable: true,
        detail: "Lightweight web SQL browser for local MariaDB & SQLite databases.".to_string(),
        release_url: catalog.adminer.as_ref().map(|x| x.1.clone()),
        note: None,
        size_mb: Some(1),
        requires: vec!["php".to_string()],
        is_service: false,
        running: false,
        port: None,
        ui_port: None,
        removable: adminer_installed,
        in_use_reason: None,
    });

    crate::modules::append_portable_module_items(
        catalog,
        &ctx.managed_modules,
        ctx.mail_catcher_smtp_port,
        &mut components,
    );

    components
}

/// Inspect all managed Desktop modules (PHP branches, MariaDB, Redis, cloudflared, wp-cli, composer,
/// xdebug, mkcert, adminer) using a 24h cache for upstream release metadata while always probing local
/// binary/version status fresh inside `spawn_blocking`.
pub async fn check_all_component_updates(
    state: &crate::state::AppState,
    force_refresh: bool,
) -> ComponentUpdatesSnapshot {
    let now = now_unix();
    let stale = load_upstream_catalog_cache(&state.config_dir);
    let cached_fresh = (!force_refresh)
        .then_some(stale.as_ref())
        .flatten()
        .filter(|c| now.saturating_sub(c.fetched_at_unix) < CACHE_TTL_SECS)
        .cloned();
    let (catalog, source) = match cached_fresh {
        Some(cached) => {
            let src = if cached.php_source == "fallback" {
                "fallback".to_string()
            } else {
                "cache".to_string()
            };
            (cached, src)
        }
        None => fetch_upstream_components_catalog(&state.config_dir, force_refresh, stale).await,
    };

    let settings = state.get_settings();
    let active_tunnel_count = state
        .active_tunnels
        .lock()
        .map(|g| g.len())
        .unwrap_or(0);
    let mail_catcher_smtp_port = state.mail_catcher.smtp_port();
    let managed_modules = crate::modules::snapshot_running_managed_modules(state);
    let ctx = LocalModuleProbeCtx {
        config_dir: state.config_dir.clone(),
        default_php_version: settings.get("default_php_version").cloned(),
        sites: state.list_sites(),
        mariadb_port: state.get_mariadb_port(),
        redis_port: crate::redis_service::get_redis_port(state),
        active_tunnel_count,
        mail_catcher_smtp_port,
        managed_modules,
    };
    let checked_at = catalog.checked_at.clone();
    let fetched_at_unix = catalog.fetched_at_unix;
    let catalog_clone = catalog;
    let components = tokio::task::spawn_blocking(move || {
        build_component_items_from_local(&ctx, &catalog_clone)
    })
    .await
    .unwrap_or_default();

    let updates_available = components.iter().filter(|c| c.update_available).count();
    ComponentUpdatesSnapshot {
        checked_at,
        fetched_at_unix,
        source,
        updates_available,
        mail_catcher_port: mail_catcher_smtp_port,
        components,
    }
}

pub(crate) fn sibling_with_suffix(path: &Path, suffix: &str) -> Result<PathBuf, String> {
    let file_name = path
        .file_name()
        .ok_or_else(|| format!("Invalid path (missing final component): {}", path.display()))?;
    let parent = path
        .parent()
        .ok_or_else(|| format!("Invalid path (missing parent): {}", path.display()))?;
    let mut name = file_name.to_os_string();
    name.push(suffix);
    Ok(parent.join(name))
}

/// Atomically swaps `staging` into `live` on the same volume, backing up an existing `live`
/// directory to `<live>.bak`, restoring `<live>.bak` on activation failure, and deleting `<live>.bak`
/// on success. Cleanly handles first-time installs when `live` does not exist yet.
pub fn swap_dir_with_rollback(live: &Path, staging: &Path) -> Result<(), String> {
    if !staging.is_dir() {
        return Err(format!(
            "Staging directory does not exist: {}",
            staging.display()
        ));
    }
    if let Some(parent) = live.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed creating parent directory {}: {e}", parent.display()))?;
        }
    }
    let bak = sibling_with_suffix(live, ".bak")?;
    let had_live = live.exists();
    if had_live {
        if bak.exists() {
            std::fs::remove_dir_all(&bak)
                .map_err(|e| format!("Failed removing stale backup {}: {e}", bak.display()))?;
        }
        std::fs::rename(live, &bak)
            .map_err(|e| format!("Failed moving {} to backup: {e}", live.display()))?;
    }
    if let Err(e) = std::fs::rename(staging, live) {
        if had_live {
            if let Err(rb_err) = std::fs::rename(&bak, live) {
                return Err(format!(
                    "Failed activating staged directory {} ({e}); rollback from {} also failed ({rb_err})",
                    live.display(),
                    bak.display()
                ));
            }
        }
        return Err(format!("Failed activating staged directory {}: {e}", live.display()));
    }
    if had_live && bak.exists() {
        let _ = std::fs::remove_dir_all(&bak);
    }
    Ok(())
}

pub(crate) fn verify_executable_exits_zero(
    exe: &Path,
    args: &[&str],
    label: &str,
) -> Result<(), String> {
    if !exe.is_file() {
        return Err(format!("{label} was not found at {}", exe.display()));
    }
    let mut cmd = std::process::Command::new(exe);
    cmd.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let out = cmd
        .output()
        .map_err(|e| format!("Failed executing {} {}: {e}", exe.display(), args.join(" ")))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        return Err(format!(
            "{label} {} verification failed (exit {:?}): {}",
            args.join(" "),
            out.status.code(),
            detail
        ));
    }
    Ok(())
}

pub(crate) enum ExpectedChecksum {
    None,
    Sha256(String),
    Sha512(String),
}

pub(crate) enum SmokeCheck {
    PeExe { min_bytes: u64 },
    PhpOrPhar { min_bytes: u64 },
}

pub(crate) fn verify_pe_executable(path: &Path, min_bytes: u64) -> Result<(), String> {
    let meta = std::fs::metadata(path)
        .map_err(|e| format!("Failed inspecting downloaded executable {}: {e}", path.display()))?;
    if !meta.is_file() || meta.len() < min_bytes {
        return Err(format!(
            "Downloaded binary {} was unexpectedly small ({} bytes)",
            path.display(),
            meta.len()
        ));
    }
    let mut f = std::fs::File::open(path)
        .map_err(|e| format!("Failed opening {}: {e}", path.display()))?;
    use std::io::Read;
    let mut magic = [0u8; 2];
    if f.read_exact(&mut magic).is_err() || magic != *b"MZ" {
        return Err(format!(
            "Downloaded file {} failed Windows PE ('MZ') header check",
            path.display()
        ));
    }
    Ok(())
}

pub(crate) fn verify_php_or_phar_file(path: &Path, min_bytes: u64) -> Result<(), String> {
    let meta = std::fs::metadata(path)
        .map_err(|e| format!("Failed inspecting downloaded PHP/PHAR {}: {e}", path.display()))?;
    if !meta.is_file() || meta.len() < min_bytes {
        return Err(format!(
            "Downloaded file {} was unexpectedly small ({} bytes)",
            path.display(),
            meta.len()
        ));
    }
    let mut f = std::fs::File::open(path)
        .map_err(|e| format!("Failed opening {}: {e}", path.display()))?;
    use std::io::Read;
    let mut head = [0u8; 256];
    let n = f.read(&mut head).unwrap_or(0);
    let slice = &head[..n];
    let ok = slice.starts_with(b"<?php")
        || slice.starts_with(b"#!")
        || slice.starts_with(b"PK\x03\x04")
        || slice.windows(5).any(|w| w == b"<?php");
    if !ok {
        return Err(format!(
            "Downloaded file {} failed PHP/PHAR integrity verification",
            path.display()
        ));
    }
    Ok(())
}

/// Atomically replaces `target` with `staged_file` using `<target>.bak` rollback.
pub(crate) fn replace_file_with_rollback(target: &Path, staged_file: &Path) -> Result<(), String> {
    let bak = sibling_with_suffix(target, ".bak")?;
    let had_target = target.exists();
    if had_target {
        if bak.exists() {
            let _ = std::fs::remove_file(&bak);
        }
        if let Err(e) = std::fs::rename(target, &bak) {
            return Err(format!(
                "Failed backing up existing file {}: {e}",
                target.display()
            ));
        }
    }
    if let Err(e) = std::fs::rename(staged_file, target) {
        if had_target {
            let _ = std::fs::rename(&bak, target);
        }
        return Err(format!("Failed replacing target file {}: {e}", target.display()));
    }
    if had_target {
        let _ = std::fs::remove_file(&bak);
    }
    Ok(())
}

/// Streams a download to a temp file, runs disk preflight, checksum verification, and smoke
/// validation, and atomically replaces `target` with `.bak` rollback.
async fn download_replace_verified<F>(
    url: &str,
    target: &Path,
    preflight_bytes: u64,
    label: &str,
    checksum: ExpectedChecksum,
    smoke: SmokeCheck,
    cancel_flag: Option<&AtomicBool>,
    mut on_progress: F,
) -> Result<(), String>
where
    F: FnMut(crate::downloads::DownloadProgress),
{
    let parent = target
        .parent()
        .ok_or_else(|| format!("Invalid target path {}", target.display()))?;
    std::fs::create_dir_all(parent).map_err(|e| format!("Could not create directory: {e}"))?;
    crate::cleanup::preflight_disk_space(parent, preflight_bytes, label)?;

    let tmp = sibling_with_suffix(target, ".tmp.download")?;
    let _ = std::fs::remove_file(&tmp);

    if let Err(e) = crate::downloads::download_with_progress_cancellable(
        url,
        &tmp,
        180,
        cancel_flag,
        &mut on_progress,
    )
    .await
    {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }

    let tmp_verify = tmp.clone();
    let verify_res = tokio::task::spawn_blocking(move || -> Result<(), String> {
        match checksum {
            ExpectedChecksum::None => {}
            ExpectedChecksum::Sha256(ref exp) => {
                crate::downloads::verify_file_sha256(&tmp_verify, exp)?;
            }
            ExpectedChecksum::Sha512(ref exp) => {
                crate::downloads::verify_file_sha512(&tmp_verify, exp)?;
            }
        }
        match smoke {
            SmokeCheck::PeExe { min_bytes } => verify_pe_executable(&tmp_verify, min_bytes)?,
            SmokeCheck::PhpOrPhar { min_bytes } => verify_php_or_phar_file(&tmp_verify, min_bytes)?,
        }
        Ok(())
    })
    .await
    .map_err(|e| format!("Verification task failed: {e}"))?;

    if let Err(e) = verify_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }

    if let Err(e) = replace_file_with_rollback(target, &tmp) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

async fn fetch_optional_checksum_manifest(url: &str, filename: &str) -> Result<Option<String>, String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent(crate::downloads::desktop_user_agent())
        .build()
        .map_err(|e| e.to_string())?;
    let Ok(resp) = client.get(url).send().await else {
        return Ok(None);
    };
    if !resp.status().is_success() {
        return Ok(None);
    }
    let text = resp.text().await.map_err(|e| e.to_string())?;
    let parsed = crate::downloads::parse_checksum_manifest(&text, filename);
    if parsed.is_none() {
        return Err(format!("Upstream checksum manifest at {} was invalid", url));
    }
    Ok(parsed)
}

async fn fetch_cloudflared_release_sha256() -> Option<String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent(crate::downloads::desktop_user_agent())
        .build()
        .ok()?;
    let resp = client
        .get("https://api.github.com/repos/cloudflare/cloudflared/releases/latest")
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let val: serde_json::Value = resp.json().await.ok()?;
    let body = val.get("body").and_then(|v| v.as_str())?;
    if let Some(h) = crate::downloads::parse_checksum_manifest(body, "cloudflared-windows-amd64.exe")
        .filter(|s| s.len() == 64)
    {
        return Some(h);
    }
    for line in body.lines() {
        if line
            .to_ascii_lowercase()
            .contains("cloudflared-windows-amd64.exe")
        {
            for token in line.split(|c: char| !c.is_ascii_hexdigit()) {
                if token.len() == 64 {
                    return Some(token.to_ascii_lowercase());
                }
            }
        }
    }
    None
}

pub fn is_supported_module_id(id: &str) -> bool {
    if let Some(branch) = id.strip_prefix("php:") {
        return crate::frameworks::validate_php_version(branch).is_ok();
    }
    matches!(
        id,
        "mariadb" | "redis" | "cloudflared" | "mkcert" | "wp_cli" | "composer" | "adminer" | "xdebug"
    ) || crate::modules::is_portable_module_id(id)
}

pub fn module_display_name(id: &str) -> String {
    if let Some(branch) = id.strip_prefix("php:") {
        return format!("PHP {branch}");
    }
    if let Some(spec) = crate::modules::portable_module_spec(id) {
        return spec.name.to_string();
    }
    match id {
        "mariadb" => "MariaDB Server".to_string(),
        "redis" => "Redis Cache".to_string(),
        "cloudflared" => "Cloudflare Tunnel".to_string(),
        "mkcert" => "mkcert Local SSL CA".to_string(),
        "wp_cli" => "WP-CLI".to_string(),
        "composer" => "Composer".to_string(),
        "adminer" => "Adminer SQL Manager".to_string(),
        "xdebug" => "Xdebug".to_string(),
        other => other.to_string(),
    }
}

pub fn missing_module_dependencies(module_id: &str) -> Vec<&'static str> {
    let requires_php = matches!(module_id, "wp_cli" | "composer" | "adminer" | "xdebug")
        || crate::modules::portable_module_spec(module_id)
            .is_some_and(|s| s.requires.contains(&"php"));
    if requires_php && crate::state::find_php_binary(None).is_none() {
        vec!["php"]
    } else {
        Vec::new()
    }
}

pub fn target_php_for_tools(state: &crate::state::AppState) -> Option<PathBuf> {
    let default_ver = state
        .get_settings()
        .get("default_php_version")
        .cloned();
    default_ver
        .as_deref()
        .and_then(crate::state::find_php_binary_exact)
        .or_else(|| crate::state::find_php_binary(None))
}

fn collect_live_worker_sites(
    worker_processes: &std::sync::Mutex<HashMap<String, Vec<std::process::Child>>>,
    sites: &[crate::state::LocalSite],
) -> Vec<crate::state::LocalSite> {
    let Ok(mut guard) = worker_processes.lock() else {
        return Vec::new();
    };
    sites
        .iter()
        .filter(|s| {
            let key = s.domain.trim().to_lowercase();
            guard
                .get_mut(&key)
                .map(|children| children.iter_mut().any(|c| matches!(c.try_wait(), Ok(None))))
                .unwrap_or(false)
        })
        .cloned()
        .collect()
}

fn stop_adminer_if_running(state: &crate::state::AppState) -> bool {
    let running = state
        .adminer_worker
        .lock()
        .ok()
        .and_then(|mut guard| {
            let alive = guard
                .as_mut()
                .map(|w| matches!(w.child.try_wait(), Ok(None)))
                .unwrap_or(false);
            if !alive {
                *guard = None;
            }
            Some(alive)
        })
        .unwrap_or(false);
    if running {
        crate::adminer::stop_adminer_worker(state);
    }
    running
}

/// Perform an in-place install, update, or forced repair for a managed Desktop module with
/// live progress callbacks and cancellation support.
pub async fn install_or_update_module_with_progress<F>(
    state: &std::sync::Arc<crate::state::AppState>,
    component_id: &str,
    force: bool,
    cancel_flag: Option<&AtomicBool>,
    mut on_progress: F,
) -> Result<String, String>
where
    F: FnMut(&str, &str, &str, Option<u8>),
{
    if !missing_module_dependencies(component_id).is_empty() {
        return Err("Install PHP first".to_string());
    }
    if cancel_flag.is_some_and(|f| f.load(Ordering::SeqCst)) {
        return Err("Installation cancelled by user".to_string());
    }

    if crate::modules::is_portable_module_id(component_id) {
        return crate::modules::install_or_update_portable_module(
            state,
            component_id,
            force,
            cancel_flag,
            on_progress,
        )
        .await;
    }

    if let Some(branch) = component_id.strip_prefix("php:") {
        let clean = crate::frameworks::validate_php_version(branch)?;
        let base = crate::state::dockpanel_php_dir()
            .ok_or_else(|| "Could not determine DockPanel PHP runtimes directory".to_string())?;
        let dir = base.join(format!("php{clean}"));
        if !force && dir.join("php.exe").is_file() {
            on_progress(
                "download",
                &format!("PHP {} is already installed", clean),
                "done",
                Some(100),
            );
            return Ok(format!("PHP {clean} is already installed"));
        }
        let staging = sibling_with_suffix(&dir, ".staging")?;
        if staging.exists() {
            std::fs::remove_dir_all(&staging)
                .map_err(|e| format!("Failed clearing stale staging dir {}: {e}", staging.display()))?;
        }

        if let Err(e) = crate::frameworks::install_php_version_to_dir_cancellable(
            &clean,
            &staging,
            cancel_flag,
            |_, lbl, st, pct| {
                on_progress("download", lbl, st, pct);
            },
        )
        .await
        {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(e);
        }

        on_progress(
            "verify",
            &format!("Verifying PHP {clean} executable..."),
            "in_progress",
            Some(95),
        );
        let staging_php = staging.join("php.exe");
        let verify_res = tokio::task::spawn_blocking(move || {
            verify_executable_exits_zero(&staging_php, &["-v"], "php.exe")
        })
        .await
        .map_err(|e| format!("PHP verification task failed: {e}"))?;
        if let Err(e) = verify_res {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(e);
        }

        // Preserve existing php.ini across patch updates
        let existing_ini = dir.join("php.ini");
        if existing_ini.is_file() {
            if let Err(e) = std::fs::copy(&existing_ini, staging.join("php.ini")) {
                let _ = std::fs::remove_dir_all(&staging);
                return Err(format!("Failed preserving php.ini: {e}"));
            }
        }
        on_progress("verify", "PHP binary verified", "done", Some(97));
        on_progress("install", "Activating PHP runtime...", "in_progress", Some(98));

        // Stop active PHP workers (site HTTP workers, PHP site background processes, and Adminer)
        // so Windows unlocks php{clean}\php.exe and DLLs before swap, remembering which ones were
        // actually running so idle-slept on_demand sites are not woken afterward.
        let active_sites: Vec<crate::state::LocalSite> = state
            .list_sites()
            .into_iter()
            .filter(|s| s.runtime == "php" && s.php_version.trim() == clean)
            .collect();
        let live_worker_sites = collect_live_worker_sites(&state.worker_processes, &active_sites);
        for s in &active_sites {
            state.stop_domain_workers(&s.domain);
        }
        let stopped_bg_procs =
            crate::processes::stop_running_php_processes_for_branch(state, &clean);
        let adminer_was_running = stop_adminer_if_running(state);
        let pma_was_running =
            crate::modules::snapshot_running_managed_modules(state).contains_key("phpmyadmin");
        if pma_was_running {
            crate::modules::stop_managed_module(state, "phpmyadmin");
        }

        let swap_res = swap_dir_with_rollback(&dir, &staging);
        if swap_res.is_err() {
            let _ = std::fs::remove_dir_all(&staging);
        }
        crate::state::invalidate_php_binary_cache();

        let state_restart = state.clone();
        let _ = tokio::task::spawn_blocking(move || {
            for s in &live_worker_sites {
                if s.status == "active" && s.enabled {
                    state_restart.spawn_site_worker(s);
                }
            }
            for (site_id, proc_id) in &stopped_bg_procs {
                let _ = crate::processes::start_site_process(&state_restart, site_id, proc_id);
            }
            if adminer_was_running {
                let _ = crate::adminer::ensure_adminer_worker_port(&state_restart);
            }
        })
        .await;
        if pma_was_running {
            let _ = crate::modules::control_portable_module_service(state, "phpmyadmin", "start")
                .await;
        }
        swap_res?;
        on_progress("install", &format!("PHP {clean} activated"), "done", Some(100));
        return Ok(format!("PHP {clean} installed/updated to latest Windows build"));
    }

    let format_dl = |name: &str, p: &crate::downloads::DownloadProgress| -> String {
        match p.total_bytes.filter(|t| *t > 0) {
            Some(tot) => format!(
                "Downloading {name}: {} / {} ({}%)",
                crate::downloads::format_mb(p.downloaded_bytes),
                crate::downloads::format_mb(tot),
                p.percent.unwrap_or(0)
            ),
            None => format!(
                "Downloading {name}: {} downloaded",
                crate::downloads::format_mb(p.downloaded_bytes)
            ),
        }
    };

    match component_id {
        "wp_cli" => {
            let base = crate::state::dockpanel_php_dir()
                .ok_or_else(|| "Could not determine DockPanel PHP tools directory".to_string())?;
            let target = base.join("wp-cli.phar");
            if !force && target.is_file() {
                on_progress("download", "WP-CLI is already installed", "done", Some(100));
                return Ok("WP-CLI is already installed".to_string());
            }
            on_progress("prepare", "Fetching WP-CLI SHA-512 checksum...", "done", Some(10));
            let sha512 = fetch_optional_checksum_manifest(
                "https://raw.githubusercontent.com/wp-cli/builds/gh-pages/phar/wp-cli.phar.sha512",
                "wp-cli.phar",
            )
            .await?;
            let checksum = match sha512 {
                Some(h) if h.len() == 128 => ExpectedChecksum::Sha512(h),
                Some(_) => return Err("WP-CLI SHA-512 digest length was invalid".to_string()),
                None => ExpectedChecksum::None,
            };
            download_replace_verified(
                "https://raw.githubusercontent.com/wp-cli/builds/gh-pages/phar/wp-cli.phar",
                &target,
                50 * 1024 * 1024,
                "WP-CLI download",
                checksum,
                SmokeCheck::PhpOrPhar { min_bytes: 1_000_000 },
                cancel_flag,
                |p| on_progress("download", &format_dl("WP-CLI", &p), "in_progress", p.percent),
            )
            .await?;
            on_progress("download", "WP-CLI verified and installed", "done", Some(100));
            Ok("WP-CLI updated to latest release".to_string())
        }
        "composer" => {
            on_progress("prepare", "Fetching Composer SHA-256 checksum...", "done", Some(10));
            crate::frameworks::ensure_composer_phar_with_progress(
                force,
                cancel_flag,
                |p| on_progress("download", &format_dl("Composer", &p), "in_progress", p.percent),
            )
            .await?;
            on_progress("download", "Composer verified and installed", "done", Some(100));
            Ok("Composer updated to latest stable release".to_string())
        }
        "adminer" => {
            let target = crate::adminer::adminer_php_path(&state.config_dir);
            if !force && target.is_file() {
                on_progress("download", "Adminer is already installed", "done", Some(100));
                return Ok("Adminer is already installed".to_string());
            }
            on_progress("prepare", "Checking Adminer download path...", "done", Some(10));
            download_replace_verified(
                "https://www.adminer.org/latest.php",
                &target,
                50 * 1024 * 1024,
                "Adminer download",
                ExpectedChecksum::None,
                SmokeCheck::PhpOrPhar { min_bytes: 100_000 },
                cancel_flag,
                |p| on_progress("download", &format_dl("Adminer", &p), "in_progress", p.percent),
            )
            .await?;
            on_progress("download", "Adminer verified and installed", "done", Some(100));
            Ok("Adminer updated to latest release".to_string())
        }
        "xdebug" => {
            let php_exe = target_php_for_tools(state)
                .ok_or_else(|| "Install PHP first".to_string())?;
            on_progress("prepare", "Inspecting PHP ABI for Xdebug DLL...", "done", Some(15));
            crate::xdebug::ensure_xdebug_installed_cancellable(
                &php_exe,
                force,
                cancel_flag,
                |p| on_progress("download", &format_dl("Xdebug", &p), "in_progress", p.percent),
            )
            .await?;
            on_progress("download", "Xdebug DLL verified and installed", "done", Some(100));
            Ok("Xdebug installed/updated for PHP".to_string())
        }
        "cloudflared" => {
            if let Some(existing) = crate::tunnels::find_cloudflared_binary() {
                if !crate::tunnels::is_managed_cloudflared_binary(&existing) {
                    return Err(format!(
                        "cloudflared is externally managed at {} and cannot be modified by DockPanel",
                        existing.display()
                    ));
                }
                if !force {
                    on_progress("download", "cloudflared is already installed", "done", Some(100));
                    return Ok("cloudflared is already installed".to_string());
                }
            }
            on_progress("prepare", "Checking Cloudflare release checksum...", "done", Some(10));
            let sha = fetch_cloudflared_release_sha256().await;
            let checksum = sha
                .map(ExpectedChecksum::Sha256)
                .unwrap_or(ExpectedChecksum::None);

            let active_tunnels: Vec<(String, String)> = state
                .list_sites()
                .into_iter()
                .filter(|s| crate::tunnels::get_site_tunnel(state, &s.domain).is_some())
                .map(|s| (s.id, s.domain))
                .collect();
            if !active_tunnels.is_empty() {
                crate::tunnels::stop_all_tunnels(state);
            }
            let dir = crate::tunnels::tools_bin_dir();
            if let Err(e) = download_replace_verified(
                "https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-windows-amd64.exe",
                &dir.join("cloudflared.exe"),
                100 * 1024 * 1024,
                "cloudflared download",
                checksum,
                SmokeCheck::PeExe { min_bytes: 5 * 1024 * 1024 },
                cancel_flag,
                |p| on_progress("download", &format_dl("cloudflared", &p), "in_progress", p.percent),
            )
            .await
            {
                for (site_id, _) in &active_tunnels {
                    let _ = crate::tunnels::start_site_tunnel(state, site_id).await;
                }
                return Err(e);
            }
            let mut restart_failures = Vec::new();
            for (site_id, domain) in &active_tunnels {
                if let Err(e) = crate::tunnels::start_site_tunnel(state, site_id).await {
                    restart_failures.push(format!("{domain}: {e}"));
                }
            }
            on_progress("download", "cloudflared verified and installed", "done", Some(100));
            if restart_failures.is_empty() {
                Ok("cloudflared updated to latest release".to_string())
            } else {
                Ok(format!(
                    "cloudflared updated to latest release, but failed to restart tunnel(s): {}",
                    restart_failures.join("; ")
                ))
            }
        }
        "mkcert" => {
            if let Some(existing) = crate::ssl::find_mkcert_binary() {
                if !crate::ssl::is_managed_mkcert_binary(&existing) {
                    return Err(format!(
                        "mkcert is externally managed at {} and cannot be modified by DockPanel",
                        existing.display()
                    ));
                }
                if !force {
                    on_progress("download", "mkcert is already installed", "done", Some(100));
                    return Ok("mkcert is already installed".to_string());
                }
            }
            on_progress("prepare", "Preparing mkcert download...", "done", Some(10));
            let dir = crate::tunnels::tools_bin_dir();
            download_replace_verified(
                "https://dl.filippo.io/mkcert/latest?for=windows/amd64",
                &dir.join("mkcert.exe"),
                50 * 1024 * 1024,
                "mkcert download",
                ExpectedChecksum::None,
                SmokeCheck::PeExe { min_bytes: 500_000 },
                cancel_flag,
                |p| on_progress("download", &format_dl("mkcert", &p), "in_progress", p.percent),
            )
            .await?;
            on_progress("download", "mkcert verified and installed", "done", Some(100));
            Ok("mkcert updated to latest release".to_string())
        }
        "redis" => {
            if let Some(existing) = crate::redis_service::find_redis_binary() {
                if !crate::redis_service::is_managed_redis_binary(&existing) {
                    return Err(format!(
                        "Redis is externally managed at {} and cannot be updated by DockPanel",
                        existing.display()
                    ));
                }
            }
            let _ = crate::redis_service::install_or_update_redis_with_progress(
                state,
                force,
                cancel_flag,
                |step, lbl, pct| on_progress(step, lbl, "in_progress", pct),
            )
            .await?;
            on_progress("install", "Redis runtime verified and installed", "done", Some(100));
            Ok("Redis installed/updated to latest release".to_string())
        }
        "mariadb" => {
            let _ = crate::mariadb::install_mariadb_with_options(
                Some(state),
                force,
                cancel_flag,
                |step, lbl, pct, _| on_progress(step, lbl, "in_progress", pct),
            )
            .await?;
            on_progress("mariadb_extract", "MariaDB runtime verified", "done", Some(100));
            Ok("MariaDB installed/updated".to_string())
        }
        _ => Err(format!("Unsupported component id: {component_id}")),
    }
}

/// Perform an in-place install or update for a managed Desktop component.
pub async fn update_component(
    state: &std::sync::Arc<crate::state::AppState>,
    component_id: &str,
) -> Result<String, String> {
    install_or_update_module_with_progress(state, component_id, true, None, |_, _, _, _| {}).await
}

/// Safely uninstalls a DockPanel-managed module, stopping its background service first and
/// blocking with `409` if in use, selected as default, or externally managed.
pub async fn uninstall_module(
    state: &std::sync::Arc<crate::state::AppState>,
    component_id: &str,
) -> Result<(u64, String), (u16, String)> {
    uninstall_module_with_options(state, component_id, false).await
}

/// Safely uninstalls a DockPanel-managed module with optional persistent data purge.
pub async fn uninstall_module_with_options(
    state: &std::sync::Arc<crate::state::AppState>,
    component_id: &str,
    purge_data: bool,
) -> Result<(u64, String), (u16, String)> {
    if crate::modules::is_portable_module_id(component_id) {
        return crate::modules::uninstall_portable_module(state, component_id, purge_data).await;
    }

    if let Some(branch) = component_id.strip_prefix("php:") {
        let st = state.clone();
        let br = branch.to_string();
        let freed = tokio::task::spawn_blocking(move || crate::frameworks::uninstall_php_version(&st, &br))
            .await
            .map_err(|e| (500u16, e.to_string()))??;
        return Ok((freed, format!("Removed PHP {branch}")));
    }

    match component_id {
        "mariadb" => {
            let Some(bin) = crate::mariadb::find_mariadbd_binary() else {
                return Err((404, "MariaDB is not installed".to_string()));
            };
            if !crate::mariadb::is_managed_mariadb_binary(&bin) {
                return Err((
                    409,
                    "MariaDB is externally managed and cannot be uninstalled by DockPanel"
                        .to_string(),
                ));
            }
            let st = state.clone();
            let freed = tokio::task::spawn_blocking(move || -> Result<u64, (u16, String)> {
                st.stop_mariadb();
                let dir = crate::mariadb::mariadb_base_dir();
                if !dir.is_dir() {
                    return Err((404, "MariaDB directory not found".to_string()));
                }
                let size = crate::mariadb::dir_size_bytes(&dir);
                std::fs::remove_dir_all(&dir).map_err(|e| {
                    (
                        500,
                        format!("Failed removing MariaDB folder ({}): {}", dir.display(), e),
                    )
                })?;
                st.set_startup_phase(Some("not_installed"), None, None, None);
                let _ = st.sync_agent_exposure();
                Ok(size)
            })
            .await
            .map_err(|e| (500u16, e.to_string()))??;
            Ok((freed, "MariaDB binaries removed (database data preserved)".to_string()))
        }
        "redis" => {
            let Some(bin) = crate::redis_service::find_redis_binary() else {
                return Err((404, "Redis is not installed".to_string()));
            };
            if !crate::redis_service::is_managed_redis_binary(&bin) {
                return Err((
                    409,
                    "Redis is externally managed and cannot be uninstalled by DockPanel"
                        .to_string(),
                ));
            }
            let st = state.clone();
            let freed = tokio::task::spawn_blocking(move || -> Result<u64, (u16, String)> {
                crate::redis_service::stop_redis(&st);
                let dir = crate::redis_service::redis_base_dir();
                if !dir.is_dir() {
                    return Err((404, "Redis directory not found".to_string()));
                }
                let size = crate::mariadb::dir_size_bytes(&dir);
                std::fs::remove_dir_all(&dir).map_err(|e| {
                    (
                        500,
                        format!("Failed removing Redis folder ({}): {}", dir.display(), e),
                    )
                })?;
                let _ = st.sync_agent_exposure();
                Ok(size)
            })
            .await
            .map_err(|e| (500u16, e.to_string()))??;
            Ok((freed, "Removed Redis Cache".to_string()))
        }
        "wp_cli" => {
            let path = crate::state::dockpanel_php_dir()
                .map(|d| d.join("wp-cli.phar"))
                .ok_or_else(|| (500u16, "Could not locate DockPanel PHP tools directory".to_string()))?;
            if !path.is_file() {
                return Err((404, "WP-CLI is not installed".to_string()));
            }
            let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            std::fs::remove_file(&path).map_err(|e| (500, format!("Failed removing WP-CLI: {e}")))?;
            let _ = state.sync_agent_exposure();
            Ok((size, "Removed WP-CLI".to_string()))
        }
        "composer" => {
            let canonical = crate::frameworks::canonical_composer_phar_path()
                .ok_or_else(|| (500u16, "Could not locate DockPanel PHP tools directory".to_string()))?;
            let legacy = crate::frameworks::legacy_composer_phar_path();
            if !canonical.is_file() && !legacy.as_ref().is_some_and(|p| p.is_file()) {
                return Err((404, "Composer is not installed".to_string()));
            }
            let mut size = 0u64;
            if canonical.is_file() {
                size += std::fs::metadata(&canonical).map(|m| m.len()).unwrap_or(0);
                std::fs::remove_file(&canonical)
                    .map_err(|e| (500, format!("Failed removing Composer: {e}")))?;
            }
            if let Some(leg) = legacy {
                if leg.is_file() {
                    let _ = std::fs::remove_file(&leg);
                }
            }
            let _ = state.sync_agent_exposure();
            Ok((size, "Removed Composer".to_string()))
        }
        "adminer" => {
            crate::adminer::stop_adminer_worker(state);
            let path = crate::adminer::adminer_php_path(&state.config_dir);
            if !path.is_file() {
                return Err((404, "Adminer is not installed".to_string()));
            }
            let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            std::fs::remove_file(&path)
                .map_err(|e| (500, format!("Failed removing Adminer: {e}")))?;
            Ok((size, "Removed Adminer SQL Manager".to_string()))
        }
        "cloudflared" => {
            let active_count = state
                .active_tunnels
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .len();
            if active_count > 0 {
                return Err((
                    409,
                    "Stop active Cloudflare tunnels before uninstalling cloudflared".to_string(),
                ));
            }
            let managed = crate::tunnels::cloudflared_binary_path();
            if !managed.is_file() {
                if crate::tunnels::find_cloudflared_binary().is_some() {
                    return Err((
                        409,
                        "cloudflared is externally managed and cannot be uninstalled by DockPanel"
                            .to_string(),
                    ));
                }
                return Err((404, "cloudflared is not installed".to_string()));
            }
            let size = std::fs::metadata(&managed).map(|m| m.len()).unwrap_or(0);
            std::fs::remove_file(&managed)
                .map_err(|e| (500, format!("Failed removing cloudflared: {e}")))?;
            let _ = state.sync_agent_exposure();
            Ok((size, "Removed cloudflared".to_string()))
        }
        "mkcert" => {
            let managed = crate::tunnels::tools_bin_dir().join("mkcert.exe");
            if !managed.is_file() {
                if crate::ssl::find_mkcert_binary().is_some() {
                    return Err((
                        409,
                        "mkcert is externally managed and cannot be uninstalled by DockPanel"
                            .to_string(),
                    ));
                }
                return Err((404, "mkcert is not installed".to_string()));
            }
            let size = std::fs::metadata(&managed).map(|m| m.len()).unwrap_or(0);
            std::fs::remove_file(&managed)
                .map_err(|e| (500, format!("Failed removing mkcert: {e}")))?;
            let _ = state.sync_agent_exposure();
            Ok((size, "Removed mkcert".to_string()))
        }
        "xdebug" => {
            let Some(php_exe) = target_php_for_tools(state) else {
                return Err((404, "No PHP installation found".to_string()));
            };
            let Some(dll) = crate::xdebug::xdebug_dll_path_for_php(&php_exe) else {
                return Err((404, "Xdebug DLL path could not be resolved".to_string()));
            };
            if !dll.is_file() {
                return Err((404, "Xdebug is not installed".to_string()));
            }
            let size = std::fs::metadata(&dll).map(|m| m.len()).unwrap_or(0);
            std::fs::remove_file(&dll)
                .map_err(|e| (500, format!("Failed removing Xdebug DLL: {e}. Stop running PHP sites first.")))?;
            Ok((size, "Removed Xdebug".to_string()))
        }
        _ => Err((404, format!("Unsupported module id: {component_id}"))),
    }
}

/// Controls a managed background service module (`start` / `stop` / `restart`).
pub async fn control_module_service(
    state: &std::sync::Arc<crate::state::AppState>,
    component_id: &str,
    action: &str,
) -> Result<serde_json::Value, (u16, String)> {
    if crate::modules::is_portable_module_id(component_id) {
        return crate::modules::control_portable_module_service(state, component_id, action).await;
    }

    match (component_id, action) {
        ("mariadb", "start") => {
            let st = state.clone();
            let port = tokio::task::spawn_blocking(move || st.start_mariadb())
                .await
                .map_err(|e| (500u16, e.to_string()))?
                .map_err(|e| (400u16, e))?;
            Ok(serde_json::json!({ "ok": true, "running": true, "port": port }))
        }
        ("mariadb", "stop") => {
            let st = state.clone();
            tokio::task::spawn_blocking(move || st.stop_mariadb())
                .await
                .map_err(|e| (500u16, e.to_string()))?;
            Ok(serde_json::json!({ "ok": true, "running": false }))
        }
        ("mariadb", "restart") => {
            let st = state.clone();
            let port = tokio::task::spawn_blocking(move || -> Result<u16, String> {
                st.stop_mariadb();
                st.start_mariadb()
            })
            .await
            .map_err(|e| (500u16, e.to_string()))?
            .map_err(|e| (400u16, e))?;
            Ok(serde_json::json!({ "ok": true, "running": true, "port": port }))
        }
        ("redis", "start") => {
            let status = crate::redis_service::start_redis(state)
                .await
                .map_err(|e| (502u16, e))?;
            Ok(serde_json::json!({ "ok": true, "running": status.running, "port": status.port }))
        }
        ("redis", "stop") => {
            crate::redis_service::stop_redis(state);
            Ok(serde_json::json!({ "ok": true, "running": false }))
        }
        ("redis", "restart") => {
            crate::redis_service::stop_redis(state);
            let status = crate::redis_service::start_redis(state)
                .await
                .map_err(|e| (502u16, e))?;
            Ok(serde_json::json!({ "ok": true, "running": status.running, "port": status.port }))
        }
        _ => Err((
            400,
            format!("Module '{}' does not support service action '{}'", component_id, action),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_official_windows_php_releases_json_dynamically() {
        let sample = serde_json::json!({
            "8.3": {
                "version": "8.3.19",
                "nts-vs16-x64": { "zip": { "path": "php-8.3.19-nts-Win32-vs16-x64.zip" } },
                "ts-vs16-x64": { "zip": { "path": "php-8.3.19-Win32-vs16-x64.zip" } }
            },
            "8.4": {
                "version": "8.4.6",
                "nts-vs17-x64": { "zip": { "path": "php-8.4.6-nts-Win32-vs17-x64.zip" } }
            },
            "8.5": {
                "version": "8.5.1",
                "nts-vs17-x64": { "zip": { "path": "php-8.5.1-nts-Win32-vs17-x64.zip" } }
            }
        });

        let parsed = parse_windows_php_releases_json(&sample);
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].branch, "8.5");
        assert_eq!(parsed[0].latest_patch, "8.5.1");
        assert_eq!(parsed[1].branch, "8.4");
        assert!(parsed[1].download_url.as_deref().unwrap().contains("nts-Win32"));
        assert_eq!(parsed[2].branch, "8.3");
        assert!(parsed[2].download_url.as_deref().unwrap().contains("nts-Win32"));
    }

    #[test]
    fn compares_and_extracts_versions_numerically() {
        assert_eq!(extract_version("PHP 8.4.12 (cli)"), Some("8.4.12".to_string()));
        assert_eq!(extract_version("v1.4.4"), Some("1.4.4".to_string()));
        assert_eq!(extract_version("cloudflared version 2025.4.0 (built)"), Some("2025.4.0".to_string()));
        assert!(is_newer_version("8.4.12", "8.4.5"));
        assert!(!is_newer_version("8.4.5", "8.4.5"));
        assert!(!is_newer_version("8.4.4", "8.4.12"));
    }

    #[test]
    fn dynamic_catalog_includes_upstream_and_local_branches_without_hardcoding() {
        assert!(!FALLBACK_PHP_BRANCHES.iter().any(|(b, _)| *b == "9.0"));
        let merged = merge_php_versions_with_local(&[], &[], false);
        assert!(merged.iter().any(|v| v["version"] == "8.4"));
        assert!(merged.iter().any(|v| v["version"] == "8.5"));
        assert!(!merged.iter().any(|v| v["version"] == "9.0"));

        // When upstream releases.json publishes a brand-new branch (e.g. 9.0), it appears automatically!
        let live = vec![PhpReleaseEntry {
            branch: "9.0".to_string(),
            latest_patch: "9.0.0".to_string(),
            download_url: Some("https://windows.php.net/downloads/releases/php-9.0.0.zip".to_string()),
            sha256: None,
            eol: false,
        }];
        let merged_with_live = merge_php_versions_with_local(&live, &["8.6".to_string()], false);
        assert_eq!(merged_with_live[0]["version"], "9.0");
        assert_eq!(merged_with_live[0]["latest_patch"], "9.0.0");
        assert!(merged_with_live.iter().any(|v| v["version"] == "8.6"));
    }

    #[test]
    fn swap_dir_with_rollback_restores_previous_dir_on_missing_staging() {
        let tmp = std::env::temp_dir().join(format!("dockpanel_swap_rb_{}", uuid::Uuid::new_v4()));
        let live = tmp.join("php8.4");
        let staging = tmp.join("php8.4.staging");
        let bak = tmp.join("php8.4.bak");
        std::fs::create_dir_all(&live).unwrap();
        std::fs::write(live.join("php.exe"), b"old").unwrap();

        let res = swap_dir_with_rollback(&live, &staging);
        assert!(res.is_err());
        assert_eq!(std::fs::read(live.join("php.exe")).unwrap(), b"old");
        assert!(!bak.exists());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn swap_dir_with_rollback_succeeds_and_removes_backup() {
        let tmp = std::env::temp_dir().join(format!("dockpanel_swap_ok_{}", uuid::Uuid::new_v4()));
        let live = tmp.join("php8.4");
        let staging = tmp.join("php8.4.staging");
        let bak = tmp.join("php8.4.bak");
        std::fs::create_dir_all(&live).unwrap();
        std::fs::write(live.join("php.exe"), b"old").unwrap();
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::write(staging.join("php.exe"), b"new").unwrap();

        swap_dir_with_rollback(&live, &staging).unwrap();
        assert_eq!(std::fs::read(live.join("php.exe")).unwrap(), b"new");
        assert!(!staging.exists());
        assert!(!bak.exists());
        assert!(!tmp.join("php8.bak").exists());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn swap_dir_with_rollback_handles_first_time_install_when_live_missing() {
        let tmp = std::env::temp_dir().join(format!("dockpanel_swap_new_{}", uuid::Uuid::new_v4()));
        let live = tmp.join("redis");
        let staging = tmp.join("redis.staging");
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::write(staging.join("redis-server.exe"), b"fresh").unwrap();

        swap_dir_with_rollback(&live, &staging).unwrap();
        assert_eq!(std::fs::read(live.join("redis-server.exe")).unwrap(), b"fresh");
        assert!(!staging.exists());
        assert!(!tmp.join("redis.bak").exists());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn check_all_component_updates_reuses_upstream_cache_with_fresh_local_probing() {
        let tmp = std::env::temp_dir().join(format!("dockpanel_cache_fresh_{}", uuid::Uuid::new_v4()));
        let config_dir = tmp.join("config");
        let sites_dir = tmp.join("sites");
        let state = crate::state::AppState::new_with_dirs(config_dir.clone(), sites_dir);

        let catalog = UpstreamComponentsCatalog {
            fetched_at_unix: now_unix(),
            checked_at: "2026-12-17T00:00:00Z".to_string(),
            php_source: "live".to_string(),
            php_catalog: vec![PhpReleaseEntry {
                branch: "8.4".to_string(),
                latest_patch: "8.4.9".to_string(),
                download_url: None,
                sha256: None,
                eol: false,
            }],
            mariadb: Some(("11.8.1".to_string(), "https://mariadb.org/".to_string())),
            redis: Some(("8.0.0".to_string(), "https://github.com/redis-windows/redis-windows".to_string())),
            cloudflared: None,
            mkcert: None,
            wp_cli: None,
            composer: None,
            adminer: Some(("5.0.0".to_string(), "https://www.adminer.org/".to_string())),
            xdebug: None,
            portable: HashMap::new(),
        };
        save_upstream_catalog_cache(&config_dir, &catalog);

        // First call: adminer is NOT installed locally
        let adminer_path = crate::adminer::adminer_php_path(&config_dir);
        let _ = std::fs::remove_file(&adminer_path);
        let snap1 = check_all_component_updates(&state, false).await;
        assert_eq!(snap1.source, "cache");
        let adm1 = snap1.components.iter().find(|c| c.id == "adminer").unwrap();
        assert!(!adm1.installed);
        assert_eq!(adm1.installed_version, None);
        assert!(!adm1.update_available);
        assert_eq!(adm1.latest_version.as_deref(), Some("5.0.0"));

        // Install adminer locally WITHOUT force_refresh (still inside 24h TTL)
        std::fs::create_dir_all(adminer_path.parent().unwrap()).unwrap();
        std::fs::write(&adminer_path, "<?php // @version 4.8.1\n").unwrap();

        let snap2 = check_all_component_updates(&state, false).await;
        assert_eq!(snap2.source, "cache");
        let adm2 = snap2.components.iter().find(|c| c.id == "adminer").unwrap();
        assert!(adm2.installed);
        assert_eq!(adm2.installed_version.as_deref(), Some("4.8.1"));
        assert!(adm2.update_available);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    fn spawn_dummy_child(alive: bool) -> std::process::Child {
        let mut cmd = if cfg!(windows) {
            if alive {
                let mut c = std::process::Command::new("ping");
                c.args(["-n", "30", "127.0.0.1"]);
                c
            } else {
                let mut c = std::process::Command::new("cmd");
                c.args(["/C", "exit", "0"]);
                c
            }
        } else if alive {
            let mut c = std::process::Command::new("sleep");
            c.arg("30");
            c
        } else {
            std::process::Command::new("true")
        };
        cmd.stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let mut child = cmd.spawn().unwrap();
        if !alive {
            let _ = child.wait();
        }
        child
    }

    #[test]
    fn collect_live_worker_sites_returns_only_sites_with_running_workers() {
        let tmp = std::env::temp_dir().join(format!("dockpanel_live_workers_{}", uuid::Uuid::new_v4()));
        let state = crate::state::AppState::new_with_dirs(tmp.join("cfg"), tmp.join("sites"));

        let s_live = state.create_site("live-site.local", Some("8.4")).unwrap();
        let s_idle = state.create_site("idle-site.local", Some("8.4")).unwrap();
        let s_exited = state.create_site("exited-site.local", Some("8.4")).unwrap();

        {
            let mut procs = state.worker_processes.lock().unwrap();
            procs.insert("live-site.local".to_string(), vec![spawn_dummy_child(true)]);
            procs.insert("exited-site.local".to_string(), vec![spawn_dummy_child(false)]);
        }

        let candidates = vec![s_live.clone(), s_idle, s_exited];
        let live_only = collect_live_worker_sites(&state.worker_processes, &candidates);
        assert_eq!(live_only.len(), 1);
        assert_eq!(live_only[0].id, s_live.id);

        state.stop_domain_workers("live-site.local");
        state.stop_domain_workers("exited-site.local");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn stop_adminer_if_running_stops_live_worker_and_ignores_exited_or_missing() {
        let tmp = std::env::temp_dir().join(format!("dockpanel_adm_stop_{}", uuid::Uuid::new_v4()));
        let state = crate::state::AppState::new_with_dirs(tmp.join("cfg"), tmp.join("sites"));

        // Missing -> false
        assert!(!stop_adminer_if_running(&state));

        // Exited -> false and clears entry
        {
            let mut guard = state.adminer_worker.lock().unwrap();
            *guard = Some(crate::adminer::AdminerWorker {
                child: spawn_dummy_child(false),
                port: 19999,
            });
        }
        assert!(!stop_adminer_if_running(&state));
        assert!(state.adminer_worker.lock().unwrap().is_none());

        // Live -> true, kills child, and clears entry
        {
            let mut guard = state.adminer_worker.lock().unwrap();
            *guard = Some(crate::adminer::AdminerWorker {
                child: spawn_dummy_child(true),
                port: 19998,
            });
        }
        assert!(stop_adminer_if_running(&state));
        assert!(state.adminer_worker.lock().unwrap().is_none());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}

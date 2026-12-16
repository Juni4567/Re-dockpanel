use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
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
    pub installed: bool,
    pub installed_version: Option<String>,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub updatable: bool,
    pub detail: String,
    pub release_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComponentUpdatesSnapshot {
    pub checked_at: String,
    pub fetched_at_unix: u64,
    pub source: String,
    pub updates_available: usize,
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
        if let Some(map) = val.as_object() {
            let mut candidates: Vec<(&String, &serde_json::Value)> = map
                .iter()
                .filter(|(k, _)| (k.starts_with("nts-vs") || k.starts_with("ts-vs")) && k.ends_with("-x64"))
                .collect();
            candidates.sort_by(|a, b| a.0.cmp(b.0)); // "nts-" sorts before "ts-"
            for (_, build) in candidates {
                if let Some(zip_path) = build
                    .get("zip")
                    .and_then(|z| z.get("path"))
                    .and_then(|p| p.as_str())
                {
                    download_url = Some(format!("https://windows.php.net/downloads/releases/{zip_path}"));
                    break;
                }
            }
        }

        out.push(PhpReleaseEntry {
            branch: branch.clone(),
            latest_patch,
            download_url,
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

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent(format!("DockPanel-Desktop/{}", env!("CARGO_PKG_VERSION")))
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

/// Discover all locally installed PHP branch folders (`php8.4`, `php8.3`, etc.) under USERPROFILE\DockPanel\php.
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
                    if entry.path().join("php.exe").is_file() {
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

pub fn load_component_updates_cache(data_dir: &Path) -> Option<ComponentUpdatesSnapshot> {
    let path = cache_dir_for(data_dir).join("components_updates.json");
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn save_component_updates_cache(data_dir: &Path, snap: &ComponentUpdatesSnapshot) {
    let dir = cache_dir_for(data_dir);
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(json) = serde_json::to_string_pretty(snap) {
        let _ = std::fs::write(dir.join("components_updates.json"), json);
    }
}

/// Inspect all managed Desktop components (PHP branches, MariaDB, Redis, cloudflared, wp-cli, composer, mkcert, adminer)
/// against their live upstream release APIs (cached for 24h unless `force_refresh = true`).
pub async fn check_all_component_updates(
    state: &crate::state::AppState,
    force_refresh: bool,
) -> ComponentUpdatesSnapshot {
    let now = now_unix();
    if !force_refresh {
        if let Some(cached) = load_component_updates_cache(&state.config_dir) {
            if now.saturating_sub(cached.fetched_at_unix) < CACHE_TTL_SECS {
                return cached;
            }
        }
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent(format!("DockPanel-Desktop/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .unwrap_or_default();

    let (php_fut, mdb_fut, cf_fut, wp_fut, mkcert_fut, comp_fut, adminer_fut, redis_fut) = (
        get_php_release_catalog(&state.config_dir, force_refresh),
        fetch_latest_mariadb_lts(&client),
        fetch_github_latest_tag(&client, "cloudflare/cloudflared"),
        fetch_github_latest_tag(&client, "wp-cli/wp-cli"),
        fetch_github_latest_tag(&client, "FiloSottile/mkcert"),
        fetch_latest_composer(&client),
        fetch_github_latest_tag(&client, "vrana/adminer"),
        fetch_github_latest_tag(&client, "redis-windows/redis-windows"),
    );

    let ((php_catalog, php_source, checked_at), latest_mdb, latest_cf, latest_wp, latest_mkcert, latest_comp, latest_adminer, latest_redis) =
        tokio::join!(php_fut, mdb_fut, cf_fut, wp_fut, mkcert_fut, comp_fut, adminer_fut, redis_fut);

    let mut components: Vec<ComponentUpdateItem> = Vec::new();
    let php_map: HashMap<String, PhpReleaseEntry> = php_catalog
        .iter()
        .cloned()
        .map(|e| (e.branch.clone(), e))
        .collect();

    // 1. PHP branches (every installed branch + newest active upstream branch if not installed)
    let mut php_branches = discover_installed_php_branches();
    if let Some(newest) = php_catalog.first() {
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
        components.push(ComponentUpdateItem {
            id: format!("php:{branch}"),
            name: format!("PHP {branch}"),
            category: "runtime".to_string(),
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
        });
    }

    // 2. MariaDB
    let mdb_exe = crate::mariadb::find_mariadbd_binary();
    let mdb_installed = mdb_exe.is_some();
    let mdb_ver = mdb_exe.as_deref().and_then(|p| detect_cli_version(p, &["--version"]));
    let mdb_upd = match (mdb_ver.as_deref(), latest_mdb.as_ref().map(|x| x.0.as_str())) {
        (Some(inst), Some(lat)) => is_newer_version(lat, inst),
        _ => false,
    };
    components.push(ComponentUpdateItem {
        id: "mariadb".to_string(),
        name: "MariaDB Server".to_string(),
        category: "database".to_string(),
        installed: mdb_installed,
        installed_version: mdb_ver,
        latest_version: latest_mdb.as_ref().map(|x| x.0.clone()),
        update_available: mdb_upd,
        updatable: !mdb_installed,
        detail: if mdb_installed {
            "Bundled local SQL database server.".to_string()
        } else {
            "Not installed yet — click Install to enable local databases.".to_string()
        },
        release_url: latest_mdb.map(|x| x.1),
    });

    // 3. Redis
    let redis_exe = crate::redis_service::find_redis_binary();
    let redis_installed = redis_exe.is_some();
    let redis_ver = redis_exe.as_deref().and_then(|p| detect_cli_version(p, &["--version"]));
    let redis_upd = match (redis_ver.as_deref(), latest_redis.as_ref().map(|x| x.0.as_str())) {
        (Some(inst), Some(lat)) => is_newer_version(lat, inst),
        _ => false,
    };
    components.push(ComponentUpdateItem {
        id: "redis".to_string(),
        name: "Redis Cache".to_string(),
        category: "service".to_string(),
        installed: redis_installed,
        installed_version: redis_ver,
        latest_version: latest_redis.as_ref().map(|x| x.0.clone()),
        update_available: redis_upd,
        updatable: true,
        detail: if redis_installed {
            "Local Redis object & queue cache.".to_string()
        } else {
            "Optional in-memory cache for WordPress & Laravel.".to_string()
        },
        release_url: latest_redis.map(|x| x.1),
    });

    // 4. cloudflared
    let cf_exe = crate::tunnels::find_cloudflared_binary();
    let cf_installed = cf_exe.is_some();
    let cf_ver = cf_exe.as_deref().and_then(|p| detect_cli_version(p, &["--version"]));
    let cf_upd = match (cf_ver.as_deref(), latest_cf.as_ref().map(|x| x.0.as_str())) {
        (Some(inst), Some(lat)) => is_newer_version(lat, inst),
        _ => false,
    };
    components.push(ComponentUpdateItem {
        id: "cloudflared".to_string(),
        name: "Cloudflare Tunnel (cloudflared)".to_string(),
        category: "tool".to_string(),
        installed: cf_installed,
        installed_version: cf_ver,
        latest_version: latest_cf.as_ref().map(|x| x.0.clone()),
        update_available: cf_upd,
        updatable: true,
        detail: "Powers 1-click Live Preview sharing URLs.".to_string(),
        release_url: latest_cf.map(|x| x.1),
    });

    // 5. mkcert
    let mk_exe = crate::ssl::find_mkcert_binary();
    let mk_installed = mk_exe.is_some();
    let mk_ver = mk_exe.as_deref().and_then(|p| detect_cli_version(p, &["-version"]));
    let mk_upd = match (mk_ver.as_deref(), latest_mkcert.as_ref().map(|x| x.0.as_str())) {
        (Some(inst), Some(lat)) => is_newer_version(lat, inst),
        _ => false,
    };
    components.push(ComponentUpdateItem {
        id: "mkcert".to_string(),
        name: "mkcert Local SSL CA".to_string(),
        category: "tool".to_string(),
        installed: mk_installed,
        installed_version: mk_ver,
        latest_version: latest_mkcert.as_ref().map(|x| x.0.clone()),
        update_available: mk_upd,
        updatable: true,
        detail: "Issues browser-trusted local HTTPS certificates.".to_string(),
        release_url: latest_mkcert.map(|x| x.1),
    });

    // 6. WP-CLI
    let wp_phar = crate::state::dockpanel_php_dir().map(|d| d.join("wp-cli.phar"));
    let wp_installed = wp_phar.as_ref().map(|p| p.is_file()).unwrap_or(false);
    let wp_ver = if wp_installed {
        crate::state::find_php_binary(None)
            .and_then(|php| {
                let phar = wp_phar.as_ref()?;
                detect_cli_version(&php, &[&phar.to_string_lossy(), "--version"])
            })
    } else {
        None
    };
    let wp_upd = match (wp_ver.as_deref(), latest_wp.as_ref().map(|x| x.0.as_str())) {
        (Some(inst), Some(lat)) => is_newer_version(lat, inst),
        _ => false,
    };
    components.push(ComponentUpdateItem {
        id: "wp_cli".to_string(),
        name: "WP-CLI".to_string(),
        category: "tool".to_string(),
        installed: wp_installed,
        installed_version: wp_ver,
        latest_version: latest_wp.as_ref().map(|x| x.0.clone()),
        update_available: wp_upd,
        updatable: true,
        detail: "WordPress command-line toolkit for updates, search-replace, and cron.".to_string(),
        release_url: latest_wp.map(|x| x.1),
    });

    // 7. Composer
    let comp_phar = crate::state::dockpanel_php_dir().map(|d| d.join("composer.phar"));
    let comp_installed = comp_phar.as_ref().map(|p| p.is_file()).unwrap_or(false);
    let comp_ver = if comp_installed {
        crate::state::find_php_binary(None).and_then(|php| {
            let phar = comp_phar.as_ref()?;
            detect_cli_version(&php, &[&phar.to_string_lossy(), "--version", "--no-ansi"])
        })
    } else {
        None
    };
    let comp_upd = match (comp_ver.as_deref(), latest_comp.as_ref().map(|x| x.0.as_str())) {
        (Some(inst), Some(lat)) => is_newer_version(lat, inst),
        _ => false,
    };
    components.push(ComponentUpdateItem {
        id: "composer".to_string(),
        name: "Composer".to_string(),
        category: "tool".to_string(),
        installed: comp_installed,
        installed_version: comp_ver,
        latest_version: latest_comp.as_ref().map(|x| x.0.clone()),
        update_available: comp_upd,
        updatable: true,
        detail: "PHP dependency manager used for Laravel & CodeIgniter installs.".to_string(),
        release_url: latest_comp.map(|x| x.1),
    });

    // 8. Adminer
    let adminer_path = crate::adminer::adminer_php_path(&state.config_dir);
    let adminer_installed = adminer_path.is_file();
    let adminer_ver = if adminer_installed {
        std::fs::read_to_string(&adminer_path)
            .ok()
            .and_then(|txt| {
                txt.lines()
                    .take(40)
                    .find(|l| l.contains("@version") || l.contains("Adminer "))
                    .and_then(extract_version)
            })
    } else {
        None
    };
    let adminer_upd = match (adminer_ver.as_deref(), latest_adminer.as_ref().map(|x| x.0.as_str())) {
        (Some(inst), Some(lat)) => is_newer_version(lat, inst),
        _ => false,
    };
    components.push(ComponentUpdateItem {
        id: "adminer".to_string(),
        name: "Adminer SQL Manager".to_string(),
        category: "database".to_string(),
        installed: adminer_installed,
        installed_version: adminer_ver,
        latest_version: latest_adminer.as_ref().map(|x| x.0.clone()),
        update_available: adminer_upd,
        updatable: true,
        detail: "Lightweight web SQL browser for local MariaDB & SQLite databases.".to_string(),
        release_url: latest_adminer.map(|x| x.1),
    });

    let updates_available = components.iter().filter(|c| c.update_available).count();
    let snap = ComponentUpdatesSnapshot {
        checked_at,
        fetched_at_unix: now,
        source: php_source,
        updates_available,
        components,
    };
    save_component_updates_cache(&state.config_dir, &snap);
    snap
}

/// Download a file to a temp path and atomically replace `target`.
async fn download_replace(url: &str, target: &Path) -> Result<(), String> {
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Could not create directory: {e}"))?;
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(120))
        .user_agent(format!("DockPanel-Desktop/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client.get(url).send().await.map_err(|e| format!("Download failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Upstream returned HTTP {}", resp.status()));
    }
    let bytes = resp.bytes().await.map_err(|e| format!("Failed reading download body: {e}"))?;
    if bytes.len() < 1024 {
        return Err("Downloaded file was unexpectedly small".to_string());
    }
    let tmp = target.with_extension("tmp.download");
    std::fs::write(&tmp, &bytes).map_err(|e| format!("Failed writing temp file: {e}"))?;
    if target.exists() {
        let _ = std::fs::remove_file(target);
    }
    std::fs::rename(&tmp, target).map_err(|e| format!("Failed replacing target file: {e}"))?;
    Ok(())
}

/// Perform an in-place install or update for a managed Desktop component.
pub async fn update_component(
    state: &std::sync::Arc<crate::state::AppState>,
    component_id: &str,
) -> Result<String, String> {
    if let Some(branch) = component_id.strip_prefix("php:") {
        let clean = crate::frameworks::validate_php_version(branch)?;
        // Stop any workers currently running this PHP branch so Windows unlocks php.exe / DLLs.
        let active_sites: Vec<crate::state::LocalSite> = state
            .list_sites()
            .into_iter()
            .filter(|s| s.runtime == "php" && s.php_version == clean)
            .collect();
        for s in &active_sites {
            state.stop_domain_workers(&s.domain);
        }
        // Preserve php.ini across in-place patch update
        if let Some(base) = crate::state::dockpanel_php_dir() {
            let dir = base.join(format!("php{clean}"));
            let saved_ini = std::fs::read_to_string(dir.join("php.ini")).ok();
            let _ = std::fs::remove_dir_all(&dir);
            let res = crate::frameworks::ensure_php_version_installed(&clean, |_, _, _, _| {}).await;
            if let Some(ini) = saved_ini {
                let _ = std::fs::write(dir.join("php.ini"), ini);
            }
            for s in &active_sites {
                if s.status == "active" && s.enabled {
                    state.spawn_site_worker(s);
                }
            }
            res?;
        }
        return Ok(format!("PHP {clean} installed/updated to latest Windows build"));
    }

    match component_id {
        "wp_cli" => {
            let base = crate::state::dockpanel_php_dir()
                .ok_or_else(|| "Could not determine DockPanel PHP tools directory".to_string())?;
            download_replace(
                "https://raw.githubusercontent.com/wp-cli/builds/gh-pages/phar/wp-cli.phar",
                &base.join("wp-cli.phar"),
            )
            .await?;
            Ok("WP-CLI updated to latest release".to_string())
        }
        "composer" => {
            let base = crate::state::dockpanel_php_dir()
                .ok_or_else(|| "Could not determine DockPanel PHP tools directory".to_string())?;
            download_replace(
                "https://getcomposer.org/composer-stable.phar",
                &base.join("composer.phar"),
            )
            .await?;
            Ok("Composer updated to latest stable release".to_string())
        }
        "adminer" => {
            let target = crate::adminer::adminer_php_path(&state.config_dir);
            download_replace("https://www.adminer.org/latest.php", &target).await?;
            Ok("Adminer updated to latest release".to_string())
        }
        "cloudflared" => {
            let dir = crate::tunnels::tools_bin_dir();
            download_replace(
                "https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-windows-amd64.exe",
                &dir.join("cloudflared.exe"),
            )
            .await?;
            Ok("cloudflared updated to latest release".to_string())
        }
        "mkcert" => {
            let dir = crate::tunnels::tools_bin_dir();
            download_replace(
                "https://dl.filippo.io/mkcert/latest?for=windows/amd64",
                &dir.join("mkcert.exe"),
            )
            .await?;
            Ok("mkcert updated to latest release".to_string())
        }
        "redis" => {
            let _ = crate::redis_service::ensure_redis_installed().await?;
            Ok("Redis installed/updated".to_string())
        }
        "mariadb" => {
            let _ = crate::mariadb::install_mariadb_with_progress(|_, _, _, _| {}).await?;
            Ok("MariaDB installed".to_string())
        }
        _ => Err(format!("Unsupported component id: {component_id}")),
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
            eol: false,
        }];
        let merged_with_live = merge_php_versions_with_local(&live, &["8.6".to_string()], false);
        assert_eq!(merged_with_live[0]["version"], "9.0");
        assert_eq!(merged_with_live[0]["latest_patch"], "9.0.0");
        assert!(merged_with_live.iter().any(|v| v["version"] == "8.6"));
    }
}

use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::mariadb;
use crate::state::AppState;

const TEMP_PREFIXES: &[&str] = &[
    "dockpanel_",
    "dockpanel-",
    "dp_pull_",
    "dp_push_",
    "dp_sync_",
    "dp_cdp_",
    "dp_cloud_",
    "dp_rt_",
    "wp_cs_",
];

const MAX_ACTIVE_LOG_BYTES: u64 = 5 * 1024 * 1024;
const KEEP_LOG_TAIL_BYTES: usize = 256 * 1024;
pub const MAX_TOTAL_LOGS_BYTES: u64 = 20 * 1024 * 1024;
pub const LOW_DISK_WARNING_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub const MIN_DISK_SAFETY_FLOOR_BYTES: u64 = 1024 * 1024 * 1024;

const LEGACY_ROOT_LOGS: &[&str] = &[
    "desktop_activity.log",
    "desktop_activity.log.1",
    "php_errors.log",
    "php_errors.log.1",
];

/// Safe regenerable WebView2/Chromium cache & component directories (never touches Local Storage,
/// IndexedDB, Cookies, or app preferences).
const WEBVIEW_CACHE_REL_PATHS: &[&str] = &[
    "EBWebView/Default/Cache",
    "EBWebView/Default/Code Cache",
    "EBWebView/Default/GPUCache",
    "EBWebView/Default/DawnWebGPUCache",
    "EBWebView/Default/DawnGraphiteCache",
    "EBWebView/Default/Service Worker/CacheStorage",
    "EBWebView/Default/Service Worker/ScriptCache",
    "EBWebView/ShaderCache",
    "EBWebView/GrShaderCache",
    "EBWebView/BrowserMetrics",
    "EBWebView/Crashpad/reports",
    "EBWebView/component_crx_cache",
    "EBWebView/Subresource Filter",
    "EBWebView/Speech Recognition",
    "EBWebView/hyphen-data",
    "EBWebView/ZxcvbnData",
    "EBWebView/OriginTrials",
];

/// Canonical machine-local root (`%LOCALAPPDATA%\DockPanel` in production; isolated inside
/// `config_dir` during tests so unit tests never touch real user AppData).
pub fn local_app_data_root(config_dir: &Path) -> PathBuf {
    #[cfg(test)]
    {
        return config_dir.join(".local_data");
    }
    #[cfg(not(test))]
    {
        let _ = config_dir;
        let base = std::env::var("LOCALAPPDATA")
            .or_else(|_| std::env::var("APPDATA"))
            .unwrap_or_else(|_| std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into()));
        PathBuf::from(base).join("DockPanel")
    }
}

/// Canonical machine-local download cache directory for standalone callers without `AppState`.
pub fn canonical_download_cache_dir() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA")
        .or_else(|_| std::env::var("APPDATA"))
        .unwrap_or_else(|_| std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into()));
    PathBuf::from(base).join("DockPanel").join("cache")
}

/// Canonical machine-local updates installer cache directory for standalone callers.
pub fn canonical_updates_cache_dir() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA")
        .or_else(|_| std::env::var("TEMP"))
        .unwrap_or_else(|_| ".".into());
    PathBuf::from(base).join("DockPanel").join("updates")
}

fn push_unique_path(list: &mut Vec<PathBuf>, p: PathBuf) {
    if !list.iter().any(|existing| existing == &p) {
        list.push(p);
    }
}

pub fn download_cache_dir(config_dir: &Path) -> PathBuf {
    local_app_data_root(config_dir).join("cache")
}

/// Returns both the canonical (`%LOCALAPPDATA%\DockPanel\cache`) and legacy
/// (`%APPDATA%\DockPanel\cache`) download cache directories.
pub fn download_cache_dirs(config_dir: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    push_unique_path(&mut dirs, download_cache_dir(config_dir));
    push_unique_path(&mut dirs, config_dir.join("cache"));
    dirs
}

pub fn updates_cache_dir(config_dir: &Path) -> PathBuf {
    local_app_data_root(config_dir).join("updates")
}

/// Returns both canonical (`%LOCALAPPDATA%\DockPanel\updates`) and legacy
/// (`%APPDATA%\DockPanel\updates`) update installer directories.
pub fn updates_cache_dirs(config_dir: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    push_unique_path(&mut dirs, updates_cache_dir(config_dir));
    push_unique_path(&mut dirs, config_dir.join("updates"));
    dirs
}

pub fn thumbnails_cache_dir(config_dir: &Path) -> PathBuf {
    config_dir.join("thumbnails")
}

pub fn thumbnails_cache_dirs(config_dir: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    push_unique_path(&mut dirs, thumbnails_cache_dir(config_dir));
    push_unique_path(&mut dirs, local_app_data_root(config_dir).join("thumbnails"));
    dirs
}

pub fn logs_dir(config_dir: &Path) -> PathBuf {
    config_dir.join("logs")
}

/// Canonical machine-local WebView2 data directory (`%LOCALAPPDATA%\DockPanel\webview2`).
pub fn webview_data_dir(config_dir: &Path) -> PathBuf {
    local_app_data_root(config_dir).join("webview2")
}

/// Orphaned legacy WebView2 profile left behind by older bundle-id builds (`%LOCALAPPDATA%\com.dockpanel.desktop`).
pub fn orphaned_legacy_webview_dir() -> Option<PathBuf> {
    #[cfg(test)]
    {
        return None;
    }
    #[cfg(not(test))]
    {
        std::env::var("LOCALAPPDATA")
            .ok()
            .map(|p| PathBuf::from(p).join("com.dockpanel.desktop"))
    }
}

/// One-time safe migration moving the WebView2 profile out of Roaming `%APPDATA%\DockPanel\webview2`
/// into `%LOCALAPPDATA%\DockPanel\webview2`, and removing the orphaned `com.dockpanel.desktop` dir.
/// Must be called BEFORE WebView2 opens locks on the profile directory.
pub fn migrate_webview_profile_to_local(config_dir: &Path) -> PathBuf {
    let canonical = webview_data_dir(config_dir);
    let legacy = config_dir.join("webview2");

    if legacy != canonical && legacy.is_dir() {
        let canonical_has_profile = canonical.join("EBWebView").is_dir();
        if !canonical_has_profile {
            if let Some(parent) = canonical.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if canonical.exists() {
                let _ = fs::remove_dir_all(&canonical);
            }
            if fs::rename(&legacy, &canonical).is_err() {
                // Fallback if cross-volume or partially locked: create fresh local profile;
                // legacy cache subdirs will still be reclaimed by cleanup.
                let _ = fs::create_dir_all(&canonical);
            }
        } else {
            let _ = fs::remove_dir_all(&legacy);
        }
    }

    if let Some(orphan) = orphaned_legacy_webview_dir() {
        if orphan.is_dir() {
            let _ = fs::remove_dir_all(&orphan);
        }
    }

    let _ = fs::create_dir_all(&canonical);
    canonical
}

pub fn webview_cache_dirs(config_dir: &Path) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    push_unique_path(&mut roots, webview_data_dir(config_dir));
    push_unique_path(&mut roots, config_dir.join("webview2"));

    let mut out = Vec::new();
    for root in roots {
        for rel in WEBVIEW_CACHE_REL_PATHS {
            let mut p = root.clone();
            for seg in rel.split('/') {
                p.push(seg);
            }
            out.push(p);
        }
    }
    if let Some(orphan) = orphaned_legacy_webview_dir() {
        if orphan.is_dir() {
            out.push(orphan);
        }
    }
    out
}

/// Deterministic disk-space check helper (testable with synthetic `available` values).
pub fn preflight_disk_space_with_available(
    available: Option<u64>,
    required_bytes: u64,
    operation: &str,
) -> Result<(), String> {
    let Some(avail) = available else {
        return Ok(());
    };
    let needed = required_bytes.saturating_add(MIN_DISK_SAFETY_FLOOR_BYTES);
    if avail < needed {
        let avail_mb = avail / (1024 * 1024);
        let needed_mb = needed / (1024 * 1024);
        return Err(format!(
            "Insufficient free disk space for {} ({} MB free; at least {} MB required including 1 GB system safety floor). Free up space or run Storage Cleanup in Settings.",
            operation, avail_mb, needed_mb
        ));
    }
    Ok(())
}

/// Verifies that the target drive has enough free space for `operation` plus a 1 GB safety floor.
pub fn preflight_disk_space(target_dir: &Path, required_bytes: u64, operation: &str) -> Result<(), String> {
    #[cfg(test)]
    {
        let _ = (target_dir, required_bytes, operation);
        return Ok(());
    }
    #[cfg(not(test))]
    {
        let avail = mariadb::available_disk_bytes(target_dir);
        preflight_disk_space_with_available(avail, required_bytes, operation)
    }
}

fn is_dockpanel_temp_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    TEMP_PREFIXES.iter().any(|p| lower.starts_with(p))
}

fn entry_age(path: &Path) -> Option<Duration> {
    let meta = fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?;
    SystemTime::now().duration_since(modified).ok()
}

fn list_dockpanel_temp_entries(temp_root: &Path, min_age: Duration) -> Vec<(PathBuf, u64, bool)> {
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(temp_root) else {
        return out;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if !is_dockpanel_temp_name(&name) {
            continue;
        }
        let age = entry_age(&p).unwrap_or(Duration::ZERO);
        if age < min_age {
            continue;
        }
        let is_dir = p.is_dir();
        let bytes = if is_dir {
            mariadb::dir_size_bytes(&p)
        } else {
            entry.metadata().map(|m| m.len()).unwrap_or(0)
        };
        out.push((p, bytes, is_dir));
    }
    out
}

/// Recursively computes `(total_bytes, file_count)` inside `dir` (so nested caches like
/// `wp-vuln-cache/` are accurately accounted for).
fn dir_tree_stats(dir: &Path) -> (u64, usize) {
    if !dir.is_dir() {
        return (0, 0);
    }
    let mut bytes = 0u64;
    let mut count = 0usize;
    if let Ok(rd) = fs::read_dir(dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_dir() {
                let (sub_b, sub_c) = dir_tree_stats(&p);
                bytes = bytes.saturating_add(sub_b);
                count = count.saturating_add(sub_c);
            } else if p.is_file() {
                count += 1;
                bytes = bytes.saturating_add(entry.metadata().map(|m| m.len()).unwrap_or(0));
            }
        }
    }
    (bytes, count)
}

fn dirs_tree_stats(dirs: &[PathBuf]) -> (u64, usize) {
    let mut bytes = 0u64;
    let mut count = 0usize;
    for d in dirs {
        let (b, c) = dir_tree_stats(d);
        bytes = bytes.saturating_add(b);
        count = count.saturating_add(c);
    }
    (bytes, count)
}

fn active_site_log_domains(state: &AppState) -> HashSet<String> {
    state
        .list_sites()
        .into_iter()
        .map(|s| s.domain.to_ascii_lowercase())
        .collect()
}

fn is_orphan_log_file(filename: &str, active_domains: &HashSet<String>) -> bool {
    let lower = filename.to_ascii_lowercase();
    for suffix in crate::logging::SITE_LOG_SUFFIXES {
        if let Some(dom) = lower.strip_suffix(suffix) {
            return !active_domains.contains(dom);
        }
    }
    false
}

fn legacy_root_log_paths(config_dir: &Path) -> Vec<PathBuf> {
    LEGACY_ROOT_LOGS
        .iter()
        .map(|name| config_dir.join(name))
        .filter(|p| p.is_file())
        .collect()
}

fn log_reclaimable_bytes(state: &AppState) -> (u64, usize, u64) {
    let dir = logs_dir(&state.config_dir);
    let active_domains = active_site_log_domains(state);
    let mut total = 0u64;
    let mut count = 0usize;
    let mut reclaimable = 0u64;
    let mut remaining_after_basic = 0u64;

    // Legacy root log files in %APPDATA%\DockPanel are 100% reclaimable
    for leg in legacy_root_log_paths(&state.config_dir) {
        let len = fs::metadata(&leg).map(|m| m.len()).unwrap_or(0);
        count += 1;
        total = total.saturating_add(len);
        reclaimable = reclaimable.saturating_add(len);
    }

    if let Ok(rd) = fs::read_dir(&dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if !p.is_file() {
                continue;
            }
            count += 1;
            let len = entry.metadata().map(|m| m.len()).unwrap_or(0);
            total = total.saturating_add(len);
            let name = entry.file_name().to_string_lossy().to_string();
            if is_orphan_log_file(&name, &active_domains) {
                reclaimable = reclaimable.saturating_add(len);
            } else if len > MAX_ACTIVE_LOG_BYTES {
                let trim = len.saturating_sub(KEEP_LOG_TAIL_BYTES as u64);
                reclaimable = reclaimable.saturating_add(trim);
                remaining_after_basic = remaining_after_basic.saturating_add(KEEP_LOG_TAIL_BYTES as u64);
            } else {
                remaining_after_basic = remaining_after_basic.saturating_add(len);
            }
        }
    }

    // Account for total-log-directory cap overflow above 20 MB
    if remaining_after_basic > MAX_TOTAL_LOGS_BYTES {
        reclaimable = reclaimable.saturating_add(remaining_after_basic - MAX_TOTAL_LOGS_BYTES);
    }

    (total, count, reclaimable)
}

/// Lists installed DockPanel-managed PHP runtimes under `~/DockPanel/bin/php`, along with
/// their disk footprint and which sites depend on them.
pub fn list_php_runtime_usage(state: &AppState) -> Vec<serde_json::Value> {
    #[cfg(test)]
    {
        let _ = state;
        return Vec::new();
    }
    #[cfg(not(test))]
    {
        let Some(base) = crate::state::dockpanel_php_dir() else {
            return Vec::new();
        };
        list_php_runtime_usage_in_dir(state, &base)
    }
}

pub fn list_php_runtime_usage_in_dir(state: &AppState, php_base_dir: &Path) -> Vec<serde_json::Value> {
    if !php_base_dir.is_dir() {
        return Vec::new();
    }
    let settings = state.get_settings();
    let default_php = settings
        .get("default_php_version")
        .map(|s| s.trim().to_string())
        .unwrap_or_default();

    let mut sites_by_ver: HashMap<String, Vec<String>> = HashMap::new();
    for s in state.list_sites() {
        if s.runtime == "php" && !s.php_version.trim().is_empty() {
            sites_by_ver
                .entry(s.php_version.trim().to_string())
                .or_default()
                .push(s.domain);
        }
    }

    let mut out = Vec::new();
    if let Ok(rd) = fs::read_dir(php_base_dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if !p.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            let Some(ver) = name.strip_prefix("php").filter(|v| !v.is_empty()) else {
                continue;
            };
            let bytes = mariadb::dir_size_bytes(&p);
            let mut sites = sites_by_ver.remove(ver).unwrap_or_default();
            sites.sort();
            let is_default = default_php == ver;
            let removable = sites.is_empty() && !is_default;
            out.push(json!({
                "version": ver,
                "path": p.to_string_lossy().to_string(),
                "bytes": bytes,
                "sites": sites,
                "site_count": sites.len(),
                "is_default": is_default,
                "removable": removable,
            }));
        }
    }
    out.sort_by(|a, b| {
        b["version"]
            .as_str()
            .unwrap_or("")
            .cmp(a["version"].as_str().unwrap_or(""))
    });
    out
}

pub fn compute_storage_summary(state: &AppState) -> serde_json::Value {
    let sites_dir = state.get_default_sites_dir();
    let db_root = state.get_db_root_dir();
    let mdb_dir = state.get_mariadb_data_dir();
    let sqlite_dir = state.get_databases_dir();

    let mariadb_bytes = mariadb::dir_size_bytes(&mdb_dir);
    let sqlite_bytes = mariadb::dir_size_bytes(&sqlite_dir);

    #[cfg(not(test))]
    let (legacy_mdb_dir, legacy_mdb_bytes, legacy_db_dir, legacy_db_bytes) = {
        let lmdb = mariadb::legacy_mariadb_data_dir();
        let ldb = crate::databases::legacy_databases_dir();
        let lmdb_bytes = if lmdb != mdb_dir { mariadb::dir_size_bytes(&lmdb) } else { 0 };
        let ldb_bytes = if ldb != sqlite_dir { mariadb::dir_size_bytes(&ldb) } else { 0 };
        (lmdb, lmdb_bytes, ldb, ldb_bytes)
    };
    #[cfg(test)]
    let (legacy_mdb_dir, legacy_mdb_bytes, legacy_db_dir, legacy_db_bytes) =
        (PathBuf::new(), 0u64, PathBuf::new(), 0u64);

    let dl_dirs = download_cache_dirs(&state.config_dir);
    let (dl_bytes, dl_count) = dirs_tree_stats(&dl_dirs);

    let upd_dirs = updates_cache_dirs(&state.config_dir);
    let (upd_bytes, upd_count) = dirs_tree_stats(&upd_dirs);

    let thumb_dirs = thumbnails_cache_dirs(&state.config_dir);
    let (thumb_bytes, thumb_count) = dirs_tree_stats(&thumb_dirs);

    let temp_root = std::env::temp_dir();
    let temp_entries = list_dockpanel_temp_entries(&temp_root, Duration::from_secs(300));
    let temp_bytes: u64 = temp_entries.iter().map(|(_, b, _)| *b).sum();
    let temp_count = temp_entries.len();

    let (logs_total_bytes, logs_count, logs_reclaimable_bytes) = log_reclaimable_bytes(state);

    let wv_dirs = webview_cache_dirs(&state.config_dir);
    let webview_bytes: u64 = wv_dirs.iter().map(|d| mariadb::dir_size_bytes(d)).sum();

    let total_reclaimable_bytes = dl_bytes
        .saturating_add(upd_bytes)
        .saturating_add(thumb_bytes)
        .saturating_add(temp_bytes)
        .saturating_add(logs_reclaimable_bytes)
        .saturating_add(webview_bytes);

    let backups_dir = sites_dir.join(".dockpanel-backups");
    let backups_bytes = mariadb::dir_size_bytes(&backups_dir);
    #[cfg(not(test))]
    let (legacy_backups_dir, legacy_backups_bytes) = {
        let lb = crate::backups::backups_root_dir();
        let lb_bytes = if lb != backups_dir { mariadb::dir_size_bytes(&lb) } else { 0 };
        (lb, lb_bytes)
    };
    #[cfg(test)]
    let (legacy_backups_dir, legacy_backups_bytes) = (PathBuf::new(), 0u64);

    let backup_retention_count: usize = state
        .get_settings()
        .get("backup_retention_count")
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(5);

    let mail_inbox_bytes = fs::metadata(state.config_dir.join("mail_inbox.json"))
        .map(|m| m.len())
        .unwrap_or(0);

    let php_versions = list_php_runtime_usage(state);
    let php_bytes: u64 = php_versions
        .iter()
        .filter_map(|v| v["bytes"].as_u64())
        .sum();
    #[cfg(not(test))]
    let (mariadb_runtime_bytes, shims_bytes) = {
        let mdb_bin = mariadb::mariadb_base_dir();
        let shims = dockpanel_runtime::shims_dir_path(&state.agent_runtime_root());
        (
            mariadb::dir_size_bytes(&mdb_bin),
            dockpanel_runtime::shims_actual_disk_bytes(&shims),
        )
    };
    #[cfg(test)]
    let (mariadb_runtime_bytes, shims_bytes) = (0u64, 0u64);
    let runtimes_total_bytes = php_bytes
        .saturating_add(mariadb_runtime_bytes)
        .saturating_add(shims_bytes);

    let system_drive_free_bytes = mariadb::available_disk_bytes(&state.config_dir);
    let sites_drive_free_bytes = mariadb::available_disk_bytes(&sites_dir);
    let low_disk_space = system_drive_free_bytes
        .map(|b| b < LOW_DISK_WARNING_BYTES)
        .unwrap_or(false)
        || sites_drive_free_bytes
            .map(|b| b < LOW_DISK_WARNING_BYTES)
            .unwrap_or(false);

    json!({
        "default_sites_dir": sites_dir.to_string_lossy().to_string(),
        "db_storage_dir": db_root.to_string_lossy().to_string(),
        "mariadb_data_dir": mdb_dir.to_string_lossy().to_string(),
        "mariadb_bytes": mariadb_bytes,
        "databases_dir": sqlite_dir.to_string_lossy().to_string(),
        "sqlite_bytes": sqlite_bytes,
        "legacy_mariadb_dir": legacy_mdb_dir.to_string_lossy().to_string(),
        "legacy_mariadb_bytes": legacy_mdb_bytes,
        "legacy_databases_dir": legacy_db_dir.to_string_lossy().to_string(),
        "legacy_databases_bytes": legacy_db_bytes,
        "has_legacy_db_data": legacy_mdb_bytes > 0 || legacy_db_bytes > 0,
        "backups_dir": backups_dir.to_string_lossy().to_string(),
        "backups_bytes": backups_bytes,
        "legacy_backups_dir": legacy_backups_dir.to_string_lossy().to_string(),
        "legacy_backups_bytes": legacy_backups_bytes,
        "backup_retention_count": backup_retention_count,
        "mail_inbox_bytes": mail_inbox_bytes,
        "system_drive_free_bytes": system_drive_free_bytes,
        "sites_drive_free_bytes": sites_drive_free_bytes,
        "low_disk_space": low_disk_space,
        "runtimes": {
            "php_bytes": php_bytes,
            "mariadb_bytes": mariadb_runtime_bytes,
            "shims_bytes": shims_bytes,
            "total_bytes": runtimes_total_bytes,
            "php_versions": php_versions,
        },
        "total_reclaimable_bytes": total_reclaimable_bytes,
        "caches": {
            "download_cache": {
                "path": download_cache_dir(&state.config_dir).to_string_lossy().to_string(),
                "bytes": dl_bytes,
                "file_count": dl_count,
            },
            "temp_files": {
                "path": temp_root.to_string_lossy().to_string(),
                "bytes": temp_bytes,
                "file_count": temp_count,
            },
            "update_installers": {
                "path": updates_cache_dir(&state.config_dir).to_string_lossy().to_string(),
                "bytes": upd_bytes,
                "file_count": upd_count,
            },
            "thumbnails": {
                "path": thumbnails_cache_dir(&state.config_dir).to_string_lossy().to_string(),
                "bytes": thumb_bytes,
                "file_count": thumb_count,
            },
            "logs": {
                "path": logs_dir(&state.config_dir).to_string_lossy().to_string(),
                "bytes": logs_total_bytes,
                "reclaimable_bytes": logs_reclaimable_bytes,
                "file_count": logs_count,
            },
            "webview_cache": {
                "path": webview_data_dir(&state.config_dir).to_string_lossy().to_string(),
                "bytes": webview_bytes,
            }
        }
    })
}

fn clean_files_in_dir(dir: &Path, min_age: Duration) -> u64 {
    if !dir.is_dir() {
        return 0;
    }
    let mut cleared = 0u64;
    if let Ok(rd) = fs::read_dir(dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_dir() {
                cleared = cleared.saturating_add(clean_files_in_dir(&p, min_age));
                // Remove subdirectory if now empty
                let _ = fs::remove_dir(&p);
                continue;
            }
            if !p.is_file() {
                continue;
            }
            if !min_age.is_zero() {
                let age = entry_age(&p).unwrap_or(Duration::ZERO);
                if age < min_age {
                    continue;
                }
            }
            let len = entry.metadata().map(|m| m.len()).unwrap_or(0);
            if fs::remove_file(&p).is_ok() {
                cleared = cleared.saturating_add(len);
            }
        }
    }
    cleared
}

fn clean_files_in_dirs(dirs: &[PathBuf], min_age: Duration) -> u64 {
    let mut cleared = 0u64;
    for d in dirs {
        cleared = cleared.saturating_add(clean_files_in_dir(d, min_age));
    }
    cleared
}

fn trim_log_to_tail(path: &Path) -> u64 {
    if let Ok(bytes) = fs::read(path) {
        if bytes.len() > KEEP_LOG_TAIL_BYTES {
            let start = bytes.len() - KEEP_LOG_TAIL_BYTES;
            let tail = &bytes[start..];
            if fs::write(path, tail).is_ok() {
                return (bytes.len() - tail.len()) as u64;
            }
        }
    }
    0
}

fn clean_logs(state: &AppState) -> u64 {
    let mut cleared = 0u64;

    // 1. Delete legacy root log files (%APPDATA%\DockPanel\{desktop_activity,php_errors}.log*)
    for leg in legacy_root_log_paths(&state.config_dir) {
        let len = fs::metadata(&leg).map(|m| m.len()).unwrap_or(0);
        if fs::remove_file(&leg).is_ok() {
            cleared = cleared.saturating_add(len);
        }
    }

    let dir = logs_dir(&state.config_dir);
    if !dir.is_dir() {
        return cleared;
    }
    let active_domains = active_site_log_domains(state);
    let mut remaining: Vec<(PathBuf, u64, SystemTime, bool)> = Vec::new();

    if let Ok(rd) = fs::read_dir(&dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if !p.is_file() {
                continue;
            }
            let meta = match entry.metadata() {
                Ok(m) => m,
                Err(_) => continue,
            };
            let len = meta.len();
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            let name = entry.file_name().to_string_lossy().to_string();
            if is_orphan_log_file(&name, &active_domains) {
                if fs::remove_file(&p).is_ok() {
                    cleared = cleared.saturating_add(len);
                }
            } else if len > MAX_ACTIVE_LOG_BYTES {
                let saved = trim_log_to_tail(&p);
                cleared = cleared.saturating_add(saved);
                let new_len = len.saturating_sub(saved);
                remaining.push((p, new_len, modified, name.ends_with(".1")));
            } else {
                remaining.push((p, len, modified, name.ends_with(".1")));
            }
        }
    }

    // 2. Enforce total logs/ cap (20 MB): remove oldest rotated .1 files first, then trim largest logs
    let mut current_total: u64 = remaining.iter().map(|(_, l, _, _)| *l).sum();
    if current_total > MAX_TOTAL_LOGS_BYTES {
        remaining.sort_by(|a, b| {
            // Rotated `.1` files first, oldest first
            b.3.cmp(&a.3).then_with(|| a.2.cmp(&b.2))
        });
        for (p, len, _, is_rotated) in &mut remaining {
            if current_total <= MAX_TOTAL_LOGS_BYTES {
                break;
            }
            if *is_rotated {
                if fs::remove_file(&*p).is_ok() {
                    cleared = cleared.saturating_add(*len);
                    current_total = current_total.saturating_sub(*len);
                    *len = 0;
                }
            }
        }
        if current_total > MAX_TOTAL_LOGS_BYTES {
            remaining.sort_by(|a, b| b.1.cmp(&a.1));
            for (p, len, _, _) in &mut remaining {
                if current_total <= MAX_TOTAL_LOGS_BYTES {
                    break;
                }
                if *len > KEEP_LOG_TAIL_BYTES as u64 {
                    let saved = trim_log_to_tail(p);
                    cleared = cleared.saturating_add(saved);
                    current_total = current_total.saturating_sub(saved);
                    *len = len.saturating_sub(saved);
                }
            }
        }
    }

    cleared
}

fn remove_dir_contents_best_effort(dir: &Path) -> u64 {
    if !dir.is_dir() {
        return 0;
    }
    let mut cleared = 0u64;
    if let Ok(rd) = fs::read_dir(dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_dir() {
                cleared = cleared.saturating_add(remove_dir_contents_best_effort(&p));
                let _ = fs::remove_dir(&p);
            } else if p.is_file() {
                let len = entry.metadata().map(|m| m.len()).unwrap_or(0);
                if fs::remove_file(&p).is_ok() {
                    cleared = cleared.saturating_add(len);
                }
            }
        }
    }
    cleared
}

pub fn clean_safe_files(
    state: &AppState,
    categories: &[String],
    auto_mode: bool,
) -> serde_json::Value {
    let selected: HashSet<String> = if categories.is_empty() {
        ["download_cache", "temp_files", "update_installers", "thumbnails", "logs"]
            .iter()
            .map(|s| s.to_string())
            .collect()
    } else {
        categories.iter().map(|s| s.to_ascii_lowercase()).collect()
    };

    let mut breakdown = serde_json::Map::new();
    let mut total_cleared = 0u64;

    if selected.contains("download_cache") {
        let min_age = if auto_mode {
            Duration::from_secs(7 * 24 * 3600)
        } else {
            Duration::ZERO
        };
        let b = clean_files_in_dirs(&download_cache_dirs(&state.config_dir), min_age);
        total_cleared = total_cleared.saturating_add(b);
        breakdown.insert("download_cache".to_string(), json!(b));
    }

    if selected.contains("temp_files") {
        let min_age = if auto_mode {
            Duration::from_secs(2 * 3600)
        } else {
            Duration::from_secs(300)
        };
        let mut b = 0u64;
        for (p, bytes, is_dir) in list_dockpanel_temp_entries(&std::env::temp_dir(), min_age) {
            let ok = if is_dir {
                fs::remove_dir_all(&p).is_ok()
            } else {
                fs::remove_file(&p).is_ok()
            };
            if ok {
                b = b.saturating_add(bytes);
            }
        }
        total_cleared = total_cleared.saturating_add(b);
        breakdown.insert("temp_files".to_string(), json!(b));
    }

    if selected.contains("update_installers") {
        let min_age = if auto_mode {
            Duration::from_secs(24 * 3600)
        } else {
            Duration::ZERO
        };
        let b = clean_files_in_dirs(&updates_cache_dirs(&state.config_dir), min_age);
        total_cleared = total_cleared.saturating_add(b);
        breakdown.insert("update_installers".to_string(), json!(b));
    }

    if selected.contains("thumbnails") {
        let b = clean_files_in_dirs(&thumbnails_cache_dirs(&state.config_dir), Duration::ZERO);
        total_cleared = total_cleared.saturating_add(b);
        breakdown.insert("thumbnails".to_string(), json!(b));
    }

    if selected.contains("logs") {
        let b = clean_logs(state);
        total_cleared = total_cleared.saturating_add(b);
        breakdown.insert("logs".to_string(), json!(b));
    }

    if selected.contains("webview_cache") {
        let mut b = 0u64;
        for d in webview_cache_dirs(&state.config_dir) {
            b = b.saturating_add(remove_dir_contents_best_effort(&d));
            let _ = fs::remove_dir(&d);
        }
        total_cleared = total_cleared.saturating_add(b);
        breakdown.insert("webview_cache".to_string(), json!(b));
    }

    json!({
        "ok": true,
        "cleared_bytes": total_cleared,
        "breakdown": breakdown,
    })
}

fn auto_cleanup_categories(state: &AppState, include_webview: bool) -> Vec<String> {
    let settings = state.get_settings();
    let auto_safe = settings
        .get("auto_cleanup_safe_files")
        .map(|v| v != "false" && v != "0")
        .unwrap_or(true);
    let auto_dl = settings
        .get("auto_cleanup_download_cache")
        .map(|v| v != "false" && v != "0")
        .unwrap_or(true);
    let auto_wv = include_webview
        && settings
            .get("auto_cleanup_webview_cache")
            .map(|v| v == "true" || v == "1")
            .unwrap_or(false);

    let mut cats = Vec::new();
    if auto_safe {
        cats.push("temp_files".to_string());
        cats.push("update_installers".to_string());
        cats.push("logs".to_string());
    }
    if auto_dl {
        cats.push("download_cache".to_string());
    }
    if auto_wv {
        cats.push("webview_cache".to_string());
    }
    cats
}

/// Runs automatic safe-file cleanup on app startup (before WebView2 opens locks on cache files).
pub fn run_startup_auto_cleanup(state: &AppState) -> u64 {
    let cats = auto_cleanup_categories(state, true);
    if cats.is_empty() {
        return 0;
    }
    let res = clean_safe_files(state, &cats, true);
    res["cleared_bytes"].as_u64().unwrap_or(0)
}

/// Runs safe periodic background cleanup while the app stays resident in the system tray
/// (skips live WebView2 cache files to avoid fighting Chromium file locks).
pub fn run_periodic_auto_cleanup(state: &AppState) -> u64 {
    let cats = auto_cleanup_categories(state, false);
    if cats.is_empty() {
        return 0;
    }
    let res = clean_safe_files(state, &cats, true);
    res["cleared_bytes"].as_u64().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestTempGuard(PathBuf);
    impl Drop for TestTempGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn test_clean_safe_files_clears_canonical_and_legacy_caches_and_preserves_sites_and_db() {
        let tmp = std::env::temp_dir().join(format!("dockpanel_cleanup_test_{}", uuid::Uuid::new_v4()));
        let _guard = TestTempGuard(tmp.clone());
        let config_dir = tmp.join("config");
        let sites_dir = tmp.join("sites");
        let state = AppState::new_with_dirs(config_dir.clone(), sites_dir.clone());
        let site = state.create_site("active-site.local", Some("8.3")).unwrap();

        // Populate canonical AND legacy download caches + nested subfolder (wp-vuln-cache)
        let dl_dir = download_cache_dir(&config_dir);
        fs::create_dir_all(dl_dir.join("wp-vuln-cache")).unwrap();
        fs::write(dl_dir.join("wordpress-latest.zip"), vec![b'z'; 4096]).unwrap();
        fs::write(dl_dir.join("wp-vuln-cache").join("slug.json"), vec![b'v'; 512]).unwrap();
        let leg_dl_dir = config_dir.join("cache");
        fs::create_dir_all(&leg_dl_dir).unwrap();
        fs::write(leg_dl_dir.join("mariadb-legacy.zip"), vec![b'm'; 2048]).unwrap();

        let upd_dir = updates_cache_dir(&config_dir);
        fs::create_dir_all(&upd_dir).unwrap();
        fs::write(upd_dir.join("DockPanel-Desktop-Setup-2.250.0.exe"), vec![b'u'; 2048]).unwrap();

        let thumb_dir = thumbnails_cache_dir(&config_dir);
        fs::create_dir_all(&thumb_dir).unwrap();
        fs::write(thumb_dir.join("active-site.local.bin"), b"png").unwrap();

        // Populate logs (active oversized + orphan + rotated orphan + legacy root logs)
        fs::write(config_dir.join("desktop_activity.log"), vec![b'a'; 1024]).unwrap();
        fs::write(config_dir.join("php_errors.log"), vec![b'e'; 1024]).unwrap();
        let log_dir = logs_dir(&config_dir);
        fs::create_dir_all(&log_dir).unwrap();
        fs::write(log_dir.join("deleted-site.local.php_errors.log"), vec![b'x'; 1024]).unwrap();
        fs::write(log_dir.join("deleted-site.local.access.log.1"), vec![b'r'; 1024]).unwrap();
        fs::write(
            log_dir.join(format!("{}.php_errors.log", site.domain)),
            vec![b'y'; (MAX_ACTIVE_LOG_BYTES as usize) + 1024],
        )
        .unwrap();

        // Populate expanded WebView2 caches + Local Storage (must be preserved!)
        let wv_root = webview_data_dir(&config_dir).join("EBWebView");
        fs::create_dir_all(wv_root.join("Subresource Filter")).unwrap();
        fs::write(wv_root.join("Subresource Filter").join("rules.bin"), vec![b's'; 3072]).unwrap();
        fs::create_dir_all(wv_root.join("Default").join("DawnWebGPUCache")).unwrap();
        fs::write(wv_root.join("Default").join("DawnWebGPUCache").join("shader"), vec![b'g'; 1024]).unwrap();
        fs::create_dir_all(wv_root.join("Default").join("Local Storage")).unwrap();
        fs::write(wv_root.join("Default").join("Local Storage").join("prefs.ldb"), b"keep-me").unwrap();

        // Populate DB dir inside sites_dir to verify cleanup NEVER deletes it
        let db_file = state.get_mariadb_data_dir().join("mysql").join("user.frm");
        fs::create_dir_all(db_file.parent().unwrap()).unwrap();
        fs::write(&db_file, b"important-db").unwrap();

        let summary = compute_storage_summary(&state);
        assert_eq!(summary["caches"]["download_cache"]["bytes"].as_u64().unwrap(), 4096 + 512 + 2048);
        assert_eq!(summary["caches"]["update_installers"]["bytes"].as_u64().unwrap(), 2048);
        assert!(summary["caches"]["logs"]["reclaimable_bytes"].as_u64().unwrap() > 4096);
        assert_eq!(summary["caches"]["webview_cache"]["bytes"].as_u64().unwrap(), 4096);

        let cleaned = clean_safe_files(
            &state,
            &[
                "download_cache".to_string(),
                "update_installers".to_string(),
                "thumbnails".to_string(),
                "logs".to_string(),
                "webview_cache".to_string(),
            ],
            false,
        );
        assert_eq!(cleaned["ok"], true);
        assert!(!dl_dir.join("wordpress-latest.zip").exists());
        assert!(!dl_dir.join("wp-vuln-cache").join("slug.json").exists());
        assert!(!leg_dl_dir.join("mariadb-legacy.zip").exists());
        assert!(!upd_dir.join("DockPanel-Desktop-Setup-2.250.0.exe").exists());
        assert!(!thumb_dir.join("active-site.local.bin").exists());
        assert!(!config_dir.join("desktop_activity.log").exists());
        assert!(!config_dir.join("php_errors.log").exists());
        assert!(!log_dir.join("deleted-site.local.php_errors.log").exists());
        assert!(!log_dir.join("deleted-site.local.access.log.1").exists());
        assert!(!wv_root.join("Subresource Filter").join("rules.bin").exists());
        assert!(!wv_root.join("Default").join("DawnWebGPUCache").join("shader").exists());
        assert!(wv_root.join("Default").join("Local Storage").join("prefs.ldb").is_file());
        assert!(log_dir.join(format!("{}.php_errors.log", site.domain)).is_file());
        assert_eq!(
            fs::metadata(log_dir.join(format!("{}.php_errors.log", site.domain)))
                .unwrap()
                .len(),
            KEEP_LOG_TAIL_BYTES as u64
        );
        assert!(db_file.is_file());

        let _ = state.stop_site(&site.id);
    }

    #[test]
    fn test_migrate_webview_profile_moves_roaming_to_local() {
        let tmp = std::env::temp_dir().join(format!("dockpanel_wv_mig_{}", uuid::Uuid::new_v4()));
        let _guard = TestTempGuard(tmp.clone());
        let config_dir = tmp.join("config");
        let legacy_eb = config_dir.join("webview2").join("EBWebView").join("Default");
        fs::create_dir_all(&legacy_eb).unwrap();
        fs::write(legacy_eb.join("Preferences"), b"{}").unwrap();

        let dest = migrate_webview_profile_to_local(&config_dir);
        assert_eq!(dest, webview_data_dir(&config_dir));
        assert!(dest.join("EBWebView").join("Default").join("Preferences").is_file());
        assert!(!config_dir.join("webview2").exists());
    }

    #[test]
    fn test_preflight_disk_space_enforces_safety_floor() {
        let ok = preflight_disk_space_with_available(
            Some(2 * 1024 * 1024 * 1024),
            200 * 1024 * 1024,
            "PHP install",
        );
        assert!(ok.is_ok());

        let err = preflight_disk_space_with_available(
            Some(800 * 1024 * 1024),
            200 * 1024 * 1024,
            "PHP install",
        );
        assert!(err.is_err());
        assert!(err.unwrap_err().contains("Insufficient free disk space"));
    }

    #[test]
    fn test_total_logs_cap_prunes_rotated_archives_above_20mb() {
        let tmp = std::env::temp_dir().join(format!("dockpanel_logcap_{}", uuid::Uuid::new_v4()));
        let _guard = TestTempGuard(tmp.clone());
        let config_dir = tmp.join("config");
        let sites_dir = tmp.join("sites");
        let state = AppState::new_with_dirs(config_dir.clone(), sites_dir.clone());
        let log_dir = logs_dir(&config_dir);
        fs::create_dir_all(&log_dir).unwrap();

        // Create six 4 MB active/rotated log files = 24 MB (> 20 MB cap)
        for i in 0..6 {
            let fname = if i < 3 {
                format!("desktop_{}.log.1", i)
            } else {
                format!("desktop_{}.log", i)
            };
            fs::write(log_dir.join(fname), vec![b'l'; 4 * 1024 * 1024]).unwrap();
        }

        let res = clean_safe_files(&state, &["logs".to_string()], false);
        assert!(res["cleared_bytes"].as_u64().unwrap() >= 4 * 1024 * 1024);
        assert!(mariadb::dir_size_bytes(&log_dir) <= MAX_TOTAL_LOGS_BYTES);
    }

    #[test]
    fn test_php_runtime_usage_marks_unused_removable_and_in_use_protected() {
        let tmp = std::env::temp_dir().join(format!("dockpanel_phpuse_{}", uuid::Uuid::new_v4()));
        let _guard = TestTempGuard(tmp.clone());
        let config_dir = tmp.join("config");
        let sites_dir = tmp.join("sites");
        let php_base = tmp.join("php");
        fs::create_dir_all(php_base.join("php8.3")).unwrap();
        fs::write(php_base.join("php8.3").join("php.exe"), vec![0u8; 2048]).unwrap();
        fs::create_dir_all(php_base.join("php8.4")).unwrap();
        fs::write(php_base.join("php8.4").join("php.exe"), vec![0u8; 4096]).unwrap();

        let state = AppState::new_with_dirs(config_dir, sites_dir);
        let mut settings = HashMap::new();
        settings.insert("default_php_version".to_string(), "8.3".to_string());
        state.update_settings(settings);

        let usage = list_php_runtime_usage_in_dir(&state, &php_base);
        assert_eq!(usage.len(), 2);
        let v84 = usage.iter().find(|v| v["version"] == "8.4").unwrap();
        let v83 = usage.iter().find(|v| v["version"] == "8.3").unwrap();
        assert_eq!(v84["removable"], true);
        assert_eq!(v84["bytes"], 4096);
        assert_eq!(v83["removable"], false);
        assert_eq!(v83["is_default"], true);
    }
}

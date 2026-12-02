use serde_json::json;
use std::collections::HashSet;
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

pub fn download_cache_dir(config_dir: &Path) -> PathBuf {
    config_dir.join("cache")
}

pub fn updates_cache_dir(config_dir: &Path) -> PathBuf {
    config_dir.join("updates")
}

pub fn thumbnails_cache_dir(config_dir: &Path) -> PathBuf {
    config_dir.join("thumbnails")
}

pub fn logs_dir(config_dir: &Path) -> PathBuf {
    config_dir.join("logs")
}

pub fn webview_cache_dirs(config_dir: &Path) -> Vec<PathBuf> {
    let def = config_dir.join("webview2").join("EBWebView").join("Default");
    vec![
        def.join("Cache"),
        def.join("Code Cache"),
        def.join("GPUCache"),
    ]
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

fn dir_files_stats(dir: &Path) -> (u64, usize) {
    if !dir.is_dir() {
        return (0, 0);
    }
    let mut bytes = 0u64;
    let mut count = 0usize;
    if let Ok(rd) = fs::read_dir(dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_file() {
                count += 1;
                bytes = bytes.saturating_add(entry.metadata().map(|m| m.len()).unwrap_or(0));
            }
        }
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
    for suffix in [".access.log", ".php_errors.log", ".php_worker.log", ".app.log"] {
        if let Some(dom) = lower.strip_suffix(suffix) {
            return !active_domains.contains(dom);
        }
    }
    false
}

fn log_reclaimable_bytes(state: &AppState) -> (u64, usize, u64) {
    let dir = logs_dir(&state.config_dir);
    if !dir.is_dir() {
        return (0, 0, 0);
    }
    let active_domains = active_site_log_domains(state);
    let mut total = 0u64;
    let mut count = 0usize;
    let mut reclaimable = 0u64;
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
                reclaimable = reclaimable.saturating_add(len.saturating_sub(KEEP_LOG_TAIL_BYTES as u64));
            }
        }
    }
    (total, count, reclaimable)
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

    let dl_dir = download_cache_dir(&state.config_dir);
    let (dl_bytes, dl_count) = dir_files_stats(&dl_dir);

    let upd_dir = updates_cache_dir(&state.config_dir);
    let (upd_bytes, upd_count) = dir_files_stats(&upd_dir);

    let thumb_dir = thumbnails_cache_dir(&state.config_dir);
    let (thumb_bytes, thumb_count) = dir_files_stats(&thumb_dir);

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
        "total_reclaimable_bytes": total_reclaimable_bytes,
        "caches": {
            "download_cache": {
                "path": dl_dir.to_string_lossy().to_string(),
                "bytes": dl_bytes,
                "file_count": dl_count,
            },
            "temp_files": {
                "path": temp_root.to_string_lossy().to_string(),
                "bytes": temp_bytes,
                "file_count": temp_count,
            },
            "update_installers": {
                "path": upd_dir.to_string_lossy().to_string(),
                "bytes": upd_bytes,
                "file_count": upd_count,
            },
            "thumbnails": {
                "path": thumb_dir.to_string_lossy().to_string(),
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
                "path": state.config_dir.join("webview2").to_string_lossy().to_string(),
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

fn clean_logs(state: &AppState) -> u64 {
    let dir = logs_dir(&state.config_dir);
    if !dir.is_dir() {
        return 0;
    }
    let active_domains = active_site_log_domains(state);
    let mut cleared = 0u64;
    if let Ok(rd) = fs::read_dir(&dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if !p.is_file() {
                continue;
            }
            let len = entry.metadata().map(|m| m.len()).unwrap_or(0);
            let name = entry.file_name().to_string_lossy().to_string();
            if is_orphan_log_file(&name, &active_domains) {
                if fs::remove_file(&p).is_ok() {
                    cleared = cleared.saturating_add(len);
                }
            } else if len > MAX_ACTIVE_LOG_BYTES {
                if let Ok(bytes) = fs::read(&p) {
                    if bytes.len() > KEEP_LOG_TAIL_BYTES {
                        let start = bytes.len() - KEEP_LOG_TAIL_BYTES;
                        let tail = &bytes[start..];
                        if fs::write(&p, tail).is_ok() {
                            cleared = cleared.saturating_add((bytes.len() - tail.len()) as u64);
                        }
                    }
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
        ["download_cache", "temp_files", "update_installers", "thumbnails"]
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
        let b = clean_files_in_dir(&download_cache_dir(&state.config_dir), min_age);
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
        let b = clean_files_in_dir(&updates_cache_dir(&state.config_dir), min_age);
        total_cleared = total_cleared.saturating_add(b);
        breakdown.insert("update_installers".to_string(), json!(b));
    }

    if selected.contains("thumbnails") {
        let b = clean_files_in_dir(&thumbnails_cache_dir(&state.config_dir), Duration::ZERO);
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

/// Runs automatic safe-file cleanup on app startup according to user settings.
pub fn run_startup_auto_cleanup(state: &AppState) -> u64 {
    let settings = state.get_settings();
    let auto_safe = settings
        .get("auto_cleanup_safe_files")
        .map(|v| v != "false")
        .unwrap_or(true);
    let auto_dl = settings
        .get("auto_cleanup_download_cache")
        .map(|v| v == "true" || v == "1")
        .unwrap_or(false);
    let auto_wv = settings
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
    if cats.is_empty() {
        return 0;
    }
    let res = clean_safe_files(state, &cats, true);
    res["cleared_bytes"].as_u64().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_clean_safe_files_clears_caches_and_preserves_sites_and_db() {
        let tmp = std::env::temp_dir().join(format!("dockpanel_cleanup_test_{}", uuid::Uuid::new_v4()));
        let config_dir = tmp.join("config");
        let sites_dir = tmp.join("sites");
        let state = AppState::new_with_dirs(config_dir.clone(), sites_dir.clone());
        let site = state.create_site("active-site.local", Some("8.3")).unwrap();

        // Populate download cache, update installer, thumbnails, and logs (active + orphan + oversized)
        let dl_dir = download_cache_dir(&config_dir);
        fs::create_dir_all(&dl_dir).unwrap();
        fs::write(dl_dir.join("wordpress-latest.zip"), vec![b'z'; 4096]).unwrap();

        let upd_dir = updates_cache_dir(&config_dir);
        fs::create_dir_all(&upd_dir).unwrap();
        fs::write(upd_dir.join("DockPanel-Desktop-Setup-2.250.0.exe"), vec![b'u'; 2048]).unwrap();

        let thumb_dir = thumbnails_cache_dir(&config_dir);
        fs::create_dir_all(&thumb_dir).unwrap();
        fs::write(thumb_dir.join("active-site.local.bin"), b"png").unwrap();

        let log_dir = logs_dir(&config_dir);
        fs::create_dir_all(&log_dir).unwrap();
        fs::write(log_dir.join("deleted-site.local.php_errors.log"), vec![b'x'; 1024]).unwrap();
        fs::write(
            log_dir.join(format!("{}.php_errors.log", site.domain)),
            vec![b'y'; (MAX_ACTIVE_LOG_BYTES as usize) + 1024],
        )
        .unwrap();

        // Populate DB dir inside sites_dir to verify cleanup NEVER deletes it
        let db_file = state.get_mariadb_data_dir().join("mysql").join("user.frm");
        fs::create_dir_all(db_file.parent().unwrap()).unwrap();
        fs::write(&db_file, b"important-db").unwrap();

        let summary = compute_storage_summary(&state);
        assert!(summary["caches"]["download_cache"]["bytes"].as_u64().unwrap() >= 4096);
        assert!(summary["caches"]["update_installers"]["bytes"].as_u64().unwrap() >= 2048);
        assert!(summary["caches"]["logs"]["reclaimable_bytes"].as_u64().unwrap() > 1024);

        let cleaned = clean_safe_files(
            &state,
            &[
                "download_cache".to_string(),
                "update_installers".to_string(),
                "thumbnails".to_string(),
                "logs".to_string(),
            ],
            false,
        );
        assert_eq!(cleaned["ok"], true);
        assert!(cleaned["cleared_bytes"].as_u64().unwrap() > 4096);
        assert!(!dl_dir.join("wordpress-latest.zip").exists());
        assert!(!upd_dir.join("DockPanel-Desktop-Setup-2.250.0.exe").exists());
        assert!(!thumb_dir.join("active-site.local.bin").exists());
        assert!(!log_dir.join("deleted-site.local.php_errors.log").exists());
        assert!(log_dir.join(format!("{}.php_errors.log", site.domain)).is_file());
        assert_eq!(
            fs::metadata(log_dir.join(format!("{}.php_errors.log", site.domain)))
                .unwrap()
                .len(),
            KEEP_LOG_TAIL_BYTES as u64
        );
        assert!(db_file.is_file());

        let _ = state.stop_site(&site.id);
        let _ = fs::remove_dir_all(&tmp);
    }
}

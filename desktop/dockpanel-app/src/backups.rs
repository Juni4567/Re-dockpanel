use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub const DEFAULT_BACKUP_RETENTION_COUNT: usize = 5;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupEntry {
    pub id: String,
    pub site_id: String,
    pub filename: String,
    pub size_bytes: u64,
    pub created_at: String,
    pub databases_included: i32,
    pub databases_expected: i32,
}

/// Legacy backups root (`%USERPROFILE%\DockPanel\backups`) retained for read/restore/delete
/// compatibility with archives created by earlier versions.
pub fn backups_root_dir() -> PathBuf {
    let user_profile = std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into());
    PathBuf::from(user_profile).join("DockPanel").join("backups")
}

/// Canonical backups root stored alongside the user's websites (`<default_sites_dir>\.dockpanel-backups`)
/// so backups never fill up the system `C:` drive when sites live on another drive.
pub fn backups_root_for_sites_dir(sites_dir: &Path) -> PathBuf {
    sites_dir.join(".dockpanel-backups")
}

pub fn site_backups_dir(domain: &str) -> PathBuf {
    backups_root_dir().join(domain.trim().to_lowercase())
}

pub fn site_backups_dir_for(sites_dir: &Path, domain: &str) -> PathBuf {
    backups_root_for_sites_dir(sites_dir).join(domain.trim().to_lowercase())
}

/// Returns all distinct local backup directories for `domain` (canonical `<sites_dir>/.dockpanel-backups/<domain>`
/// plus legacy `%USERPROFILE%\DockPanel\backups/<domain>` outside unit tests).
pub fn backup_dirs_for_domain(sites_dir: &Path, domain: &str) -> Vec<PathBuf> {
    let canonical = site_backups_dir_for(sites_dir, domain);
    #[cfg_attr(test, allow(unused_mut))]
    let mut dirs = vec![canonical.clone()];
    #[cfg(not(test))]
    {
        let legacy = site_backups_dir(domain);
        if !crate::state::paths_equal(&legacy, &canonical) {
            dirs.push(legacy);
        }
    }
    dirs
}

fn validate_backup_filename(filename: &str) -> Result<&str, String> {
    let clean = filename.trim();
    if clean.is_empty()
        || clean.contains("..")
        || clean.contains('/')
        || clean.contains('\\')
        || !clean.to_ascii_lowercase().ends_with(".zip")
    {
        return Err("Invalid backup filename".to_string());
    }
    Ok(clean)
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct BackupSidecarMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site_id: Option<String>,
    pub databases_included: i32,
    pub databases_expected: i32,
}

/// Rewrites `"site_id"` inside a `.meta.json` sidecar if it matches `old_domain`, returning
/// `Some(updated_bytes)` only when a change occurred.
pub fn rewrite_meta_site_id_bytes(
    prev_bytes: &[u8],
    old_domain: &str,
    new_domain: &str,
) -> Option<Vec<u8>> {
    let mut val: serde_json::Value = serde_json::from_slice(prev_bytes).ok()?;
    let current = val.get("site_id")?.as_str()?;
    if !current.trim().eq_ignore_ascii_case(old_domain.trim()) {
        return None;
    }
    val["site_id"] = serde_json::Value::String(new_domain.trim().to_ascii_lowercase());
    serde_json::to_vec(&val).ok()
}

fn sidecar_meta_path(archive_path: &Path) -> PathBuf {
    let mut name = archive_path.as_os_str().to_os_string();
    name.push(".meta.json");
    PathBuf::from(name)
}

fn read_sidecar_meta(archive_path: &Path) -> BackupSidecarMeta {
    let meta_path = sidecar_meta_path(archive_path);
    fs::read_to_string(&meta_path)
        .ok()
        .and_then(|s| serde_json::from_str::<BackupSidecarMeta>(&s).ok())
        .unwrap_or_default()
}

pub fn remove_backup_sidecar(archive_path: &Path) {
    let _ = fs::remove_file(sidecar_meta_path(archive_path));
}

struct TempDirCleanup(PathBuf);

impl Drop for TempDirCleanup {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn collect_backups_in_dir(
    dir: &Path,
    site_id: &str,
    seen: &mut HashSet<String>,
    out: &mut Vec<BackupEntry>,
) {
    if !dir.is_dir() {
        return;
    }
    if let Ok(rd) = fs::read_dir(dir) {
        for entry in rd.flatten() {
            let path = entry.path();
            if path.is_file()
                && path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.eq_ignore_ascii_case("zip"))
                    .unwrap_or(false)
            {
                let filename = entry.file_name().to_string_lossy().to_string();
                if !seen.insert(filename.to_ascii_lowercase()) {
                    continue;
                }
                let meta = match entry.metadata() {
                    Ok(m) => m,
                    Err(_) => continue,
                };
                let created_at = meta
                    .modified()
                    .ok()
                    .map(|t| {
                        let dt: chrono::DateTime<chrono::Utc> = t.into();
                        dt.to_rfc3339()
                    })
                    .unwrap_or_else(|| chrono::Utc::now().to_rfc3339());
                let sidecar = read_sidecar_meta(&path);
                out.push(BackupEntry {
                    id: filename.clone(),
                    site_id: site_id.to_string(),
                    filename,
                    size_bytes: meta.len(),
                    created_at,
                    databases_included: sidecar.databases_included,
                    databases_expected: sidecar.databases_expected,
                });
            }
        }
    }
}

/// Lists backups for `domain` from `<sites_dir>/.dockpanel-backups/<domain>` as well as any
/// legacy backups still residing under `%USERPROFILE%\DockPanel\backups\<domain>`.
pub fn list_site_backups_for(sites_dir: &Path, site_id: &str, domain: &str) -> Vec<BackupEntry> {
    let mut seen = HashSet::new();
    let mut entries = Vec::new();
    let canonical = site_backups_dir_for(sites_dir, domain);
    collect_backups_in_dir(&canonical, site_id, &mut seen, &mut entries);
    #[cfg(not(test))]
    {
        let legacy = site_backups_dir(domain);
        if legacy != canonical {
            collect_backups_in_dir(&legacy, site_id, &mut seen, &mut entries);
        }
    }
    entries.sort_by(|a, b| b.created_at.cmp(&a.created_at).then_with(|| b.filename.cmp(&a.filename)));
    entries
}

/// Resolves a backup archive inside `<sites_dir>/.dockpanel-backups/<domain>`, falling back to
/// the legacy `%USERPROFILE%\DockPanel\backups\<domain>` folder if needed.
pub fn resolve_backup_file_for(
    sites_dir: &Path,
    domain: &str,
    id_or_name: &str,
) -> Result<PathBuf, String> {
    let clean = validate_backup_filename(id_or_name)?;
    let primary = site_backups_dir_for(sites_dir, domain).join(clean);
    if primary.is_file() {
        return Ok(primary);
    }
    #[cfg(not(test))]
    {
        let legacy = site_backups_dir(domain).join(clean);
        if legacy.is_file() {
            return Ok(legacy);
        }
    }
    Err("Backup archive not found".to_string())
}

/// Prunes older `.zip` backup archives (and their `.meta.json` sidecars) inside `domain_dir`
/// beyond `keep_count` newest archives. `keep_count == 0` disables pruning (unlimited).
pub fn enforce_backup_retention(domain_dir: &Path, keep_count: usize) -> (usize, u64) {
    if keep_count == 0 || !domain_dir.is_dir() {
        return (0, 0);
    }
    let mut archives: Vec<(PathBuf, SystemTime, String, u64)> = Vec::new();
    if let Ok(rd) = fs::read_dir(domain_dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.eq_ignore_ascii_case("zip"))
                    .unwrap_or(false)
            {
                let meta = match entry.metadata() {
                    Ok(m) => m,
                    Err(_) => continue,
                };
                let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                let name = entry.file_name().to_string_lossy().to_string();
                archives.push((p, modified, name, meta.len()));
            }
        }
    }
    if archives.len() <= keep_count {
        return (0, 0);
    }
    // Newest first (by mtime, then filename descending)
    archives.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.2.cmp(&a.2)));
    let mut deleted = 0usize;
    let mut freed = 0u64;
    for (path, _, _, len) in archives.into_iter().skip(keep_count) {
        if fs::remove_file(&path).is_ok() {
            remove_backup_sidecar(&path);
            deleted += 1;
            freed = freed.saturating_add(len);
        }
    }
    (deleted, freed)
}

/// Creates a space-efficient backup archive under `<sites_dir>/.dockpanel-backups/<domain>`
/// (excluding `node_modules/`, `vendor/`, `.git/`, caches, and logs) and applies retention pruning.
pub fn create_archive_for_sites_dir(
    sites_dir: &Path,
    site_dir: &Path,
    domain: &str,
    mariadb_port: Option<u16>,
    keep_count: usize,
) -> Result<(BackupEntry, PathBuf), String> {
    if !site_dir.is_dir() {
        return Err("Site directory does not exist".to_string());
    }
    let bdir = site_backups_dir_for(sites_dir, domain);
    fs::create_dir_all(&bdir).map_err(|e| format!("Failed creating backup folder: {e}"))?;
    crate::cleanup::preflight_disk_space(&bdir, 100 * 1024 * 1024, "site backup")?;

    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S");
    let base_name = format!("{}-{}", domain.replace(['/', '\\'], "_"), stamp);
    let mut filename = format!("{base_name}.zip");
    let mut archive_path = bdir.join(&filename);
    if archive_path.exists() {
        let suffix = &uuid::Uuid::new_v4().simple().to_string()[..6];
        filename = format!("{base_name}-{suffix}.zip");
        archive_path = bdir.join(&filename);
    }

    let wp_sqlite_count: i32 = if site_dir
        .join("wp-content")
        .join("database")
        .join(".ht.sqlite")
        .is_file()
    {
        1
    } else {
        0
    };
    let mariadb_dbs = crate::state::AppState::site_mariadb_db_names(site_dir);
    let databases_expected = wp_sqlite_count + mariadb_dbs.len() as i32;
    let mut databases_included = wp_sqlite_count;

    // Stage MariaDB SQL dumps in a temporary folder inside site_dir and guarantee cleanup on drop
    let dump_dir = site_dir.join(".dockpanel_backup_db");
    let _cleanup_guard = if !mariadb_dbs.is_empty() {
        if let Some(port) = mariadb_port {
            let _ = fs::remove_dir_all(&dump_dir);
            if fs::create_dir_all(&dump_dir).is_ok() {
                for db_name in &mariadb_dbs {
                    if let Ok(clean) = crate::mariadb::sanitize_mysql_ident(db_name) {
                        let sql_dest = dump_dir.join(format!("{clean}.sql"));
                        if crate::mariadb::export_mysql_dump(port, &clean, &sql_dest).is_ok() {
                            databases_included += 1;
                        }
                    }
                }
                Some(TempDirCleanup(dump_dir.clone()))
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    crate::files::zip_directory_contents_filtered_native(site_dir, &archive_path, true)
        .map_err(|e| format!("Backup compression failed: {e}"))?;

    let sidecar = BackupSidecarMeta {
        site_id: Some(domain.trim().to_ascii_lowercase()),
        databases_included,
        databases_expected,
    };
    if let Ok(json) = serde_json::to_string(&sidecar) {
        let _ = fs::write(sidecar_meta_path(&archive_path), json);
    }

    let _ = enforce_backup_retention(&bdir, keep_count);

    let size_bytes = fs::metadata(&archive_path).map(|m| m.len()).unwrap_or(0);
    Ok((
        BackupEntry {
            id: filename.clone(),
            site_id: domain.to_string(),
            filename,
            size_bytes,
            created_at: chrono::Utc::now().to_rfc3339(),
            databases_included,
            databases_expected,
        },
        archive_path,
    ))
}

pub fn restore_archive_with_db(
    site_dir: &Path,
    archive_path: &Path,
    mariadb_port: Option<u16>,
) -> Result<(), String> {
    if !archive_path.is_file() {
        return Err("Backup archive missing".to_string());
    }
    fs::create_dir_all(site_dir).map_err(|e| e.to_string())?;

    crate::files::unzip_to_dir_native(archive_path, site_dir)
        .map_err(|e| format!("Backup restore failed: {e}"))?;

    // If the archive contained MariaDB SQL dumps, import them and always clean up the staging folder
    let dump_dir = site_dir.join(".dockpanel_backup_db");
    if dump_dir.is_dir() {
        let _cleanup = TempDirCleanup(dump_dir.clone());
        let mut sql_files: Vec<PathBuf> = fs::read_dir(&dump_dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.extension()
                        .and_then(|e| e.to_str())
                        .map(|e| e.eq_ignore_ascii_case("sql"))
                        .unwrap_or(false)
            })
            .collect();
        sql_files.sort();
        if !sql_files.is_empty() {
            let Some(port) = mariadb_port else {
                return Err(
                    "Files restored, but MariaDB is not running so bundled database dumps could not be imported. Start MariaDB and restore again."
                        .to_string(),
                );
            };
            for sql_path in sql_files {
                let Some(stem) = sql_path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                let db_name = crate::mariadb::sanitize_mysql_ident(stem)?;
                crate::mariadb::create_database(port, &db_name)?;
                crate::mariadb::import_mysql_dump(port, &db_name, &sql_path)?;
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Guard(PathBuf);
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn test_backup_filename_validation() {
        assert!(validate_backup_filename("../evil.zip").is_err());
        assert!(validate_backup_filename("sub/file.zip").is_err());
        assert!(validate_backup_filename("not_a_zip.txt").is_err());
        assert_eq!(validate_backup_filename("site-2026.zip").unwrap(), "site-2026.zip");
    }

    #[test]
    fn test_backup_excludes_bloat_stores_in_sites_dir_and_enforces_retention() {
        let tmp = std::env::temp_dir().join(format!("dockpanel_bkp_test_{}", uuid::Uuid::new_v4()));
        let _g = Guard(tmp.clone());
        let sites_dir = tmp.join("sites");
        let site_dir = sites_dir.join("shop.local");
        fs::create_dir_all(site_dir.join("node_modules/pkg")).unwrap();
        fs::create_dir_all(site_dir.join("vendor/lib")).unwrap();
        fs::create_dir_all(site_dir.join(".git/objects")).unwrap();
        fs::create_dir_all(site_dir.join("wp-content/cache")).unwrap();
        fs::create_dir_all(site_dir.join("storage/logs")).unwrap();
        fs::write(site_dir.join("index.php"), b"<?php echo 'ok';").unwrap();
        fs::write(site_dir.join("node_modules/pkg/big.js"), vec![b'x'; 8192]).unwrap();
        fs::write(site_dir.join("vendor/lib/autoload.php"), vec![b'y'; 4096]).unwrap();
        fs::write(site_dir.join(".git/objects/pack"), vec![b'g'; 4096]).unwrap();
        fs::write(site_dir.join("wp-content/cache/page.html"), b"cached").unwrap();
        fs::write(site_dir.join("storage/logs/laravel.log"), b"log").unwrap();
        fs::write(site_dir.join("debug.log"), b"log").unwrap();

        // Seed 2 older archives first so create_archive_for_sites_dir(..., keep_count=2)
        // automatically prunes the oldest archive + sidecar!
        let bdir = site_backups_dir_for(&sites_dir, "shop.local");
        fs::create_dir_all(&bdir).unwrap();
        let oldest = bdir.join("shop.local-20200101-000001.zip");
        let second = bdir.join("shop.local-20200101-000002.zip");
        fs::write(&oldest, b"PKold1").unwrap();
        fs::write(sidecar_meta_path(&oldest), b"{}").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(25));
        fs::write(&second, b"PKold2").unwrap();
        fs::write(sidecar_meta_path(&second), b"{}").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(25));

        let (entry, archive_path) =
            create_archive_for_sites_dir(&sites_dir, &site_dir, "shop.local", None, 2).unwrap();
        assert!(archive_path.starts_with(sites_dir.join(".dockpanel-backups")));
        assert!(archive_path.is_file());

        // Inspect archive entries to guarantee bloat was excluded while index.php is kept
        let file = fs::File::open(&archive_path).unwrap();
        let mut zip = zip::ZipArchive::new(file).unwrap();
        let names: Vec<String> = (0..zip.len())
            .map(|i| zip.by_index(i).unwrap().name().to_string())
            .collect();
        assert!(names.iter().any(|n| n == "index.php"));
        assert!(!names.iter().any(|n| n.contains("node_modules")));
        assert!(!names.iter().any(|n| n.contains("vendor")));
        assert!(!names.iter().any(|n| n.contains(".git")));
        assert!(!names.iter().any(|n| n.contains("wp-content/cache")));
        assert!(!names.iter().any(|n| n.ends_with(".log")));

        // Verify oldest archive + sidecar were automatically pruned by retention=2
        assert!(!oldest.exists());
        assert!(!sidecar_meta_path(&oldest).exists());
        let listed = list_site_backups_for(&sites_dir, "id1", "shop.local");
        assert_eq!(listed.len(), 2);
        assert!(listed.iter().any(|e| e.filename == entry.filename));
        assert!(resolve_backup_file_for(&sites_dir, "shop.local", &entry.filename).is_ok());
    }
}

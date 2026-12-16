use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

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

pub fn backups_root_dir() -> PathBuf {
    let user_profile = std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into());
    PathBuf::from(user_profile).join("DockPanel").join("backups")
}

pub fn site_backups_dir(domain: &str) -> PathBuf {
    backups_root_dir().join(domain.trim().to_lowercase())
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
    pub databases_included: i32,
    pub databases_expected: i32,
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

pub fn list_site_backups(site_id: &str, domain: &str) -> Vec<BackupEntry> {
    let dir = site_backups_dir(domain);
    if !dir.is_dir() {
        return Vec::new();
    }
    let mut entries = Vec::new();
    if let Ok(rd) = fs::read_dir(&dir) {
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
                entries.push(BackupEntry {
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
    entries.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    entries
}

pub fn resolve_backup_file(domain: &str, id_or_name: &str) -> Result<PathBuf, String> {
    let clean = validate_backup_filename(id_or_name)?;
    let path = site_backups_dir(domain).join(clean);
    if !path.is_file() {
        return Err("Backup archive not found".to_string());
    }
    Ok(path)
}

pub fn create_archive_sync(site_dir: &Path, domain: &str) -> Result<BackupEntry, String> {
    create_archive_with_db(site_dir, domain, None)
}

pub fn create_archive_with_db(
    site_dir: &Path,
    domain: &str,
    mariadb_port: Option<u16>,
) -> Result<BackupEntry, String> {
    if !site_dir.is_dir() {
        return Err("Site directory does not exist".to_string());
    }
    let bdir = site_backups_dir(domain);
    fs::create_dir_all(&bdir).map_err(|e| format!("Failed creating backup folder: {e}"))?;

    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S");
    let filename = format!("{}-{}.zip", domain.replace(['/', '\\'], "_"), stamp);
    let archive_path = bdir.join(&filename);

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

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        const PS_COMPRESS: &str = "$items = Get-ChildItem -LiteralPath $env:DP_BACKUP_SRC -Force | Select-Object -ExpandProperty FullName; if (-not $items) { throw 'Site folder is empty' }; Compress-Archive -LiteralPath $items -DestinationPath $env:DP_BACKUP_DST -Force";
        let out = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", PS_COMPRESS])
            .env("DP_BACKUP_SRC", site_dir)
            .env("DP_BACKUP_DST", &archive_path)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("Failed starting Compress-Archive: {e}"))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(format!("Backup compression failed: {err}"));
        }
    }

    #[cfg(not(windows))]
    {
        fs::write(&archive_path, b"PK\x05\x06\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0")
            .map_err(|e| e.to_string())?;
    }

    let sidecar = BackupSidecarMeta {
        databases_included,
        databases_expected,
    };
    if let Ok(json) = serde_json::to_string(&sidecar) {
        let _ = fs::write(sidecar_meta_path(&archive_path), json);
    }

    let size_bytes = fs::metadata(&archive_path).map(|m| m.len()).unwrap_or(0);
    Ok(BackupEntry {
        id: filename.clone(),
        site_id: domain.to_string(),
        filename,
        size_bytes,
        created_at: chrono::Utc::now().to_rfc3339(),
        databases_included,
        databases_expected,
    })
}

pub fn restore_archive_sync(site_dir: &Path, archive_path: &Path) -> Result<(), String> {
    restore_archive_with_db(site_dir, archive_path, None)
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

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        const PS_RESTORE: &str = "Expand-Archive -LiteralPath $env:DP_RESTORE_SRC -DestinationPath $env:DP_RESTORE_DST -Force";
        let out = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", PS_RESTORE])
            .env("DP_RESTORE_SRC", archive_path)
            .env("DP_RESTORE_DST", site_dir)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("Failed starting Expand-Archive: {e}"))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(format!("Backup restore failed: {err}"));
        }
    }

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

    #[test]
    fn test_backup_filename_validation() {
        assert!(validate_backup_filename("../evil.zip").is_err());
        assert!(validate_backup_filename("sub/file.zip").is_err());
        assert!(validate_backup_filename("not_a_zip.txt").is_err());
        assert_eq!(validate_backup_filename("site-2026.zip").unwrap(), "site-2026.zip");
    }
}

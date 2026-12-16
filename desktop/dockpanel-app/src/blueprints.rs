use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

use crate::state::{AppState, LocalSite};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlueprintMeta {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub source_domain: String,
    pub runtime: String,
    pub php_version: String,
    #[serde(default)]
    pub php_preset: Option<String>,
    #[serde(default)]
    pub db_engine: String,
    pub created_at: String,
    pub size_bytes: u64,
}

struct TempDirCleanup(PathBuf);
impl Drop for TempDirCleanup {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn blueprints_root_for_sites_dir(sites_dir: &Path) -> PathBuf {
    sites_dir.join(".dockpanel-blueprints")
}

pub fn sanitize_blueprint_slug(name: &str) -> Result<String, String> {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if (ch == '-' || ch == '_' || ch.is_whitespace() || ch == '.') && !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    let slug = slug.trim_matches('-').to_string();
    if slug.is_empty() || slug.len() > 64 || slug.contains("..") {
        return Err("Blueprint name must contain letters or digits (max 64 chars)".to_string());
    }
    Ok(slug)
}

fn validate_blueprint_id(id: &str) -> Result<&str, String> {
    let clean = id.trim();
    if clean.is_empty()
        || clean.len() > 80
        || !clean.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err("Invalid blueprint identifier".to_string());
    }
    Ok(clean)
}

pub fn list_blueprints(sites_dir: &Path) -> Vec<BlueprintMeta> {
    let root = blueprints_root_for_sites_dir(sites_dir);
    if !root.is_dir() {
        return Vec::new();
    }
    let mut out = Vec::new();
    if let Ok(rd) = fs::read_dir(&root) {
        for entry in rd.flatten() {
            let p = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if p.is_file() && name.ends_with(".blueprint.json") {
                if let Ok(raw) = fs::read_to_string(&p) {
                    if let Ok(mut meta) = serde_json::from_str::<BlueprintMeta>(&raw) {
                        let zip_path = root.join(format!("{}.zip", meta.id));
                        if zip_path.is_file() {
                            meta.size_bytes = fs::metadata(&zip_path).map(|m| m.len()).unwrap_or(meta.size_bytes);
                            out.push(meta);
                        }
                    }
                }
            }
        }
    }
    out.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    out
}

/// Captures an existing site (bloat-filtered files + attached MariaDB/SQLite DB dump + metadata)
/// into `<default_sites_dir>/.dockpanel-blueprints/<slug>.zip`.
pub fn create_blueprint_from_site(
    state: &AppState,
    site_id: &str,
    name: &str,
    description: &str,
) -> Result<BlueprintMeta, String> {
    let site = state
        .get_site(site_id)
        .ok_or_else(|| "Site not found".to_string())?;
    let site_dir = state.site_dir(&site);
    if !site_dir.is_dir() {
        return Err("Site directory does not exist".to_string());
    }

    let base_slug = sanitize_blueprint_slug(name)?;
    let sites_dir = state.get_default_sites_dir();
    let root = blueprints_root_for_sites_dir(&sites_dir);
    fs::create_dir_all(&root).map_err(|e| format!("Failed creating blueprints dir: {e}"))?;
    crate::cleanup::preflight_disk_space(&root, 150 * 1024 * 1024, "site blueprint creation")?;

    let mut id = base_slug.clone();
    if root.join(format!("{id}.zip")).exists() {
        let suffix = &uuid::Uuid::new_v4().simple().to_string()[..6];
        id = format!("{base_slug}-{suffix}");
    }

    let mariadb_dbs = AppState::site_mariadb_db_names(&site_dir);
    let has_sqlite = site_dir
        .join("wp-content")
        .join("database")
        .join(".ht.sqlite")
        .is_file();
    let db_engine = if !mariadb_dbs.is_empty() {
        "mariadb"
    } else if has_sqlite {
        "sqlite"
    } else {
        "none"
    }
    .to_string();

    let dump_dir = site_dir.join(".dockpanel_backup_db");
    let _cleanup_guard = if !mariadb_dbs.is_empty() {
        if let Some(port) = state.get_mariadb_port() {
            let _ = fs::remove_dir_all(&dump_dir);
            if fs::create_dir_all(&dump_dir).is_ok() {
                for db_name in &mariadb_dbs {
                    if let Ok(clean) = crate::mariadb::sanitize_mysql_ident(db_name) {
                        let sql_dest = dump_dir.join(format!("{clean}.sql"));
                        let _ = crate::mariadb::export_mysql_dump(port, &clean, &sql_dest);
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

    let zip_path = root.join(format!("{id}.zip"));
    crate::files::zip_directory_contents_filtered_native(&site_dir, &zip_path, true)
        .map_err(|e| format!("Blueprint compression failed: {e}"))?;
    let size_bytes = fs::metadata(&zip_path).map(|m| m.len()).unwrap_or(0);

    let meta = BlueprintMeta {
        id: id.clone(),
        name: name.trim().to_string(),
        description: description.trim().to_string(),
        source_domain: site.domain.clone(),
        runtime: site.runtime.clone(),
        php_version: site.php_version.clone(),
        php_preset: site.php_preset.clone(),
        db_engine,
        created_at: chrono::Utc::now().to_rfc3339(),
        size_bytes,
    };

    let meta_path = root.join(format!("{id}.blueprint.json"));
    let json = serde_json::to_string_pretty(&meta).map_err(|e| e.to_string())?;
    fs::write(&meta_path, json).map_err(|e| format!("Failed saving blueprint metadata: {e}"))?;

    Ok(meta)
}

pub fn delete_blueprint(sites_dir: &Path, id: &str) -> Result<(), String> {
    let clean = validate_blueprint_id(id)?;
    let root = blueprints_root_for_sites_dir(sites_dir);
    let zip_path = root.join(format!("{clean}.zip"));
    let meta_path = root.join(format!("{clean}.blueprint.json"));
    if !zip_path.is_file() && !meta_path.is_file() {
        return Err("Blueprint not found".to_string());
    }
    let _ = fs::remove_file(&zip_path);
    let _ = fs::remove_file(&meta_path);
    Ok(())
}

fn rewrite_text_file_domain(path: &Path, old_domain: &str, new_domain: &str) {
    if !path.is_file() {
        return;
    }
    if let Ok(content) = fs::read_to_string(path) {
        if content.contains(old_domain) {
            let updated = crate::live_sync::rewrite_domains(&content, old_domain, new_domain);
            let _ = fs::write(path, updated);
        }
    }
}

/// Scaffolds a brand-new isolated site from an existing blueprint, rewriting domain URLs,
/// `.env` / `wp-config.php`, and importing any bundled MariaDB SQL dump into a fresh isolated DB.
pub fn provision_site_from_blueprint(
    state: &AppState,
    blueprint_id: &str,
    new_domain: &str,
    php_override: Option<&str>,
) -> Result<LocalSite, String> {
    let clean_id = validate_blueprint_id(blueprint_id)?;
    let sites_dir = state.get_default_sites_dir();
    let root = blueprints_root_for_sites_dir(&sites_dir);
    let zip_path = root.join(format!("{clean_id}.zip"));
    let meta_path = root.join(format!("{clean_id}.blueprint.json"));
    if !zip_path.is_file() || !meta_path.is_file() {
        return Err("Blueprint not found".to_string());
    }
    let meta: BlueprintMeta = serde_json::from_str(
        &fs::read_to_string(&meta_path).map_err(|e| format!("Failed reading blueprint metadata: {e}"))?,
    )
    .map_err(|e| format!("Corrupt blueprint metadata: {e}"))?;

    let php_ver = php_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&meta.php_version);
    crate::cleanup::preflight_disk_space(&sites_dir, meta.size_bytes.saturating_mul(3), "blueprint provisioning")?;

    let site = state.create_site_with_options(
        new_domain,
        Some(&meta.runtime),
        Some(php_ver),
        None,
        None,
        None,
    )?;
    if let Some(ref preset) = meta.php_preset {
        if !preset.trim().is_empty() && preset != "generic" {
            state.update_site_preset(&site.id, preset);
        }
    }

    let site_dir = state.site_dir(&site);
    if let Err(e) = crate::files::unzip_to_dir_native(&zip_path, &site_dir) {
        let _ = state.delete_site(&site.id);
        return Err(format!("Failed extracting blueprint archive: {e}"));
    }

    // Rewrite common config files from source_domain -> new_domain
    for rel in [".env", "wp-config.php", ".htaccess", "public/.htaccess"] {
        rewrite_text_file_domain(&site_dir.join(rel), &meta.source_domain, &site.domain);
    }

    // Import bundled MariaDB dump (if present) into a brand-new isolated database
    let dump_dir = site_dir.join(".dockpanel_backup_db");
    if dump_dir.is_dir() {
        let _guard = TempDirCleanup(dump_dir.clone());
        let sql_files: Vec<PathBuf> = fs::read_dir(&dump_dir)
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
        if let Some(first_sql) = sql_files.first() {
            if let Some(port) = state.get_mariadb_port().or_else(|| state.start_mariadb().ok()) {
                let old_db = first_sql.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                let target_db = crate::databases::derive_db_name_from_domain(old_db, &site.domain)
                    .unwrap_or_else(|_| "site_db".to_string());
                let rewritten_sql = dump_dir.join(format!("{target_db}_rewritten.sql"));
                let _ = crate::databases::rewrite_sql_file_for_domain_and_db(
                    first_sql,
                    &rewritten_sql,
                    Some(&meta.source_domain),
                    Some(&site.domain),
                    if old_db.is_empty() { None } else { Some(old_db) },
                    Some(&target_db),
                );
                let import_src = if rewritten_sql.is_file() {
                    rewritten_sql.as_path()
                } else {
                    first_sql.as_path()
                };
                if crate::mariadb::create_database(port, &target_db).is_ok()
                    && crate::mariadb::import_mysql_dump(port, &target_db, import_src).is_ok()
                {
                    let wp_cfg = site_dir.join("wp-config.php");
                    if wp_cfg.is_file() {
                        if let Ok(raw) = fs::read_to_string(&wp_cfg) {
                            let updated = crate::wordpress::upsert_wp_config_constant(
                                &raw,
                                "DB_NAME",
                                &format!("'{target_db}'"),
                            );
                            let _ = fs::write(&wp_cfg, updated);
                        }
                    }
                    let env_path = site_dir.join(".env");
                    if env_path.is_file() {
                        if let Ok(raw) = fs::read_to_string(&env_path) {
                            let updated: String = raw
                                .lines()
                                .map(|l| {
                                    if l.trim_start().starts_with("DB_DATABASE=") {
                                        format!("DB_DATABASE={target_db}")
                                    } else {
                                        l.to_string()
                                    }
                                })
                                .collect::<Vec<_>>()
                                .join("\n");
                            let _ = fs::write(&env_path, updated + "\n");
                        }
                    }
                }
            }
        }
    }

    let _ = state.ensure_site_ssl(&site.domain);
    let started = state.start_site(&site.id).unwrap_or(site);
    Ok(started)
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
    fn test_blueprint_create_list_provision_and_domain_rewrite() {
        let tmp = std::env::temp_dir().join(format!("dockpanel_bp_test_{}", uuid::Uuid::new_v4()));
        let _g = Guard(tmp.clone());
        let state = AppState::new_with_dirs(tmp.join("cfg"), tmp.join("sites"));
        let src = state.create_site("starter.local", Some("8.3")).unwrap();
        let src_dir = state.site_dir(&src);
        fs::create_dir_all(src_dir.join("node_modules/pkg")).unwrap();
        fs::write(src_dir.join("index.php"), b"<?php echo 'starter.local';").unwrap();
        fs::write(src_dir.join(".env"), b"APP_URL=http://starter.local\n").unwrap();
        fs::write(src_dir.join("node_modules/pkg/heavy.js"), vec![b'z'; 4096]).unwrap();

        let meta = create_blueprint_from_site(&state, &src.id, "Agency WP Starter", "Standard stack").unwrap();
        assert_eq!(meta.id, "agency-wp-starter");
        assert_eq!(meta.source_domain, "starter.local");
        assert_eq!(list_blueprints(&state.get_default_sites_dir()).len(), 1);

        let provisioned =
            provision_site_from_blueprint(&state, &meta.id, "client-one.local", None).unwrap();
        let dst_dir = state.site_dir(&provisioned);
        assert!(dst_dir.join("index.php").is_file());
        assert!(!dst_dir.join("node_modules").exists());
        let env_txt = fs::read_to_string(dst_dir.join(".env")).unwrap();
        assert!(env_txt.contains("APP_URL=http://client-one.local"));

        delete_blueprint(&state.get_default_sites_dir(), &meta.id).unwrap();
        assert!(list_blueprints(&state.get_default_sites_dir()).is_empty());

        let _ = state.stop_site(&src.id);
        let _ = state.stop_site(&provisioned.id);
    }
}

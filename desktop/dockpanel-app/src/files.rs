use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEntry {
    pub name: string_type::StringAlias,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: String,
    pub permissions: String,
    pub owner: String,
}

mod string_type {
    pub type StringAlias = String;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DirItem {
    pub name: String,
    pub path: String,
    pub has_subdirs: bool,
}

/// Resolves a relative path safely inside `base_dir`, blocking directory traversal (`..`) and root escapes.
pub fn resolve_safe_path(base_dir: &Path, rel_path: &str) -> Result<PathBuf, String> {
    let trimmed = rel_path.trim().trim_start_matches(['/', '\\']);
    let mut resolved = base_dir.to_path_buf();

    if !trimmed.is_empty() && trimmed != "." {
        for comp in Path::new(trimmed).components() {
            match comp {
                Component::Normal(part) => resolved.push(part),
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err("Invalid path: traversal outside site root is not allowed".to_string());
                }
            }
        }
    }

    if let Ok(canon_base) = base_dir.canonicalize() {
        // Walk up to the nearest existing ancestor so symlinks/junctions cannot bypass checks for new paths
        let mut probe = resolved.as_path();
        while !probe.exists() {
            match probe.parent() {
                Some(p) => probe = p,
                None => break,
            }
        }
        if let Ok(canon_probe) = probe.canonicalize() {
            if !canon_probe.starts_with(&canon_base) {
                return Err("Path escapes site directory".to_string());
            }
        }
    }
    Ok(resolved)
}

fn format_modified(meta: &fs::Metadata) -> String {
    meta.modified()
        .ok()
        .map(|t| {
            let dt: chrono::DateTime<chrono::Utc> = t.into();
            dt.to_rfc3339()
        })
        .unwrap_or_default()
}

pub fn list_dir(base_dir: &Path, rel_path: &str) -> Result<Vec<FileEntry>, String> {
    let dir = resolve_safe_path(base_dir, rel_path)?;
    if !dir.is_dir() {
        return Err("Directory not found".to_string());
    }

    let prefix = if rel_path.trim().is_empty() || rel_path.trim() == "." {
        String::new()
    } else {
        rel_path.trim().trim_matches('/').to_string()
    };

    let mut entries = Vec::new();
    let read = fs::read_dir(&dir).map_err(|e| format!("Failed to read directory: {}", e))?;
    for entry in read.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };
        let is_dir = meta.is_dir();
        let rel = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{}/{}", prefix, name)
        };
        entries.push(FileEntry {
            name,
            path: rel,
            is_dir,
            size: if is_dir { 0 } else { meta.len() },
            modified: format_modified(&meta),
            permissions: if is_dir { "0755".into() } else { "0644".into() },
            owner: "local".into(),
        });
    }

    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok(entries)
}

pub fn list_tree(base_dir: &Path, rel_path: &str) -> Result<Vec<DirItem>, String> {
    let dir = resolve_safe_path(base_dir, rel_path)?;
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let prefix = if rel_path.trim().is_empty() || rel_path.trim() == "." {
        String::new()
    } else {
        rel_path.trim().trim_matches('/').to_string()
    };

    let mut items = Vec::new();
    if let Ok(read) = fs::read_dir(&dir) {
        for entry in read.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let name = entry.file_name().to_string_lossy().to_string();
                let rel = if prefix.is_empty() {
                    name.clone()
                } else {
                    format!("{}/{}", prefix, name)
                };
                let has_subdirs = fs::read_dir(&path)
                    .map(|rd| rd.flatten().any(|e| e.path().is_dir()))
                    .unwrap_or(false);
                items.push(DirItem {
                    name,
                    path: rel,
                    has_subdirs,
                });
            }
        }
    }
    items.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(items)
}

pub fn read_file_content(base_dir: &Path, rel_path: &str) -> Result<String, String> {
    let path = resolve_safe_path(base_dir, rel_path)?;
    if !path.is_file() {
        return Err("File not found".to_string());
    }
    let bytes = fs::read(&path).map_err(|e| format!("Failed to read file: {}", e))?;
    Ok(String::from_utf8_lossy(&bytes).to_string())
}

pub fn write_file_content(base_dir: &Path, rel_path: &str, content: &str) -> Result<(), String> {
    let path = resolve_safe_path(base_dir, rel_path)?;
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    fs::write(&path, content).map_err(|e| format!("Failed to write file: {}", e))
}

pub fn create_entry(base_dir: &Path, rel_path: &str, entry_type: &str) -> Result<(), String> {
    let path = resolve_safe_path(base_dir, rel_path)?;
    if entry_type == "dir" {
        fs::create_dir_all(&path).map_err(|e| format!("Failed to create folder: {}", e))
    } else {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if path.exists() {
            return Err("File already exists".to_string());
        }
        fs::write(&path, "").map_err(|e| format!("Failed to create file: {}", e))
    }
}

pub fn rename_entry(base_dir: &Path, from: &str, to: &str) -> Result<(), String> {
    let src = resolve_safe_path(base_dir, from)?;
    let dst = resolve_safe_path(base_dir, to)?;
    if !src.exists() {
        return Err("Source path not found".to_string());
    }
    if let Some(parent) = dst.parent() {
        let _ = fs::create_dir_all(parent);
    }
    fs::rename(&src, &dst).map_err(|e| format!("Failed to rename: {}", e))
}

pub fn delete_entry(base_dir: &Path, rel_path: &str) -> Result<(), String> {
    let path = resolve_safe_path(base_dir, rel_path)?;
    if path == base_dir {
        return Err("Cannot delete site root directory".to_string());
    }
    if path.is_dir() {
        fs::remove_dir_all(&path).map_err(|e| format!("Failed to delete folder: {}", e))
    } else if path.exists() {
        fs::remove_file(&path).map_err(|e| format!("Failed to delete file: {}", e))
    } else {
        Err("Path not found".to_string())
    }
}

fn should_skip_clone_rel_path(rel_unix: &str, name: &str, is_dir: bool, skip_caches: bool) -> bool {
    let lower_name = name.to_ascii_lowercase();
    if is_dir
        && (lower_name == ".dockpanel-db"
            || lower_name == ".dockpanel-backups"
            || lower_name == ".dockpanel-blueprints")
    {
        return true;
    }
    if !skip_caches {
        return false;
    }
    let lower_rel = rel_unix.to_ascii_lowercase();
    if is_dir {
        const SKIP_DIR_SUFFIXES: &[&str] = &[
            "wp-content/cache",
            "wp-content/litespeed",
            "wp-content/wp-rocket-config",
            "wp-content/et-cache",
            "storage/framework/cache/data",
            "storage/framework/views",
            "storage/logs",
            ".next/cache",
            "node_modules/.cache",
        ];
        if SKIP_DIR_SUFFIXES.iter().any(|p| lower_rel == *p) {
            return true;
        }
    } else if lower_name.ends_with(".tmp")
        || lower_name.ends_with(".log")
        || lower_rel == "wp-content/debug.log"
    {
        return true;
    }
    false
}

fn copy_dir_filtered_inner(
    root: &Path,
    src: &Path,
    dst: &Path,
    skip_caches: bool,
) -> Result<(usize, u64), String> {
    fs::create_dir_all(dst).map_err(|e| format!("Failed creating '{}': {}", dst.display(), e))?;
    let mut files_copied = 0usize;
    let mut bytes_copied = 0u64;
    let entries = fs::read_dir(src).map_err(|e| format!("Failed reading '{}': {}", src.display(), e))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("Failed reading directory entry in '{}': {}", src.display(), e))?;
        let path = entry.path();
        let ftype = entry.file_type().map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().to_string();
        let rel_unix = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");

        let is_dir = ftype.is_dir();
        if should_skip_clone_rel_path(&rel_unix, &name, is_dir, skip_caches) {
            continue;
        }

        let target = dst.join(entry.file_name());
        if is_dir {
            let (sub_files, sub_bytes) = copy_dir_filtered_inner(root, &path, &target, skip_caches)?;
            files_copied += sub_files;
            bytes_copied = bytes_copied.saturating_add(sub_bytes);
        } else if ftype.is_file() {
            let n = fs::copy(&path, &target).map_err(|e| {
                format!("Failed copying '{}' -> '{}': {}", path.display(), target.display(), e)
            })?;
            files_copied += 1;
            bytes_copied = bytes_copied.saturating_add(n);
        }
    }
    Ok((files_copied, bytes_copied))
}

pub fn copy_dir_filtered(src: &Path, dst: &Path, skip_caches: bool) -> Result<(usize, u64), String> {
    copy_dir_filtered_inner(src, src, dst, skip_caches)
}

pub fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    copy_dir_filtered(src, dst, false).map(|_| ())
}

pub fn copy_or_move(base_dir: &Path, sources: &[String], dest_dir: &str, move_items: bool) -> Result<(), String> {
    let dst_parent = resolve_safe_path(base_dir, dest_dir)?;
    fs::create_dir_all(&dst_parent).map_err(|e| e.to_string())?;
    for s in sources {
        let src = resolve_safe_path(base_dir, s)?;
        let Some(name) = src.file_name() else { continue };
        let dst = dst_parent.join(name);
        if move_items {
            fs::rename(&src, &dst).map_err(|e| e.to_string())?;
        } else if src.is_dir() {
            copy_dir_recursive(&src, &dst)?;
        } else if src.is_file() {
            fs::copy(&src, &dst).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Compresses one or more paths inside `base_dir` into a ZIP archive at `dest_rel`.
pub fn compress_paths(base_dir: &Path, sources: &[String], dest_rel: &str) -> Result<String, String> {
    if sources.is_empty() {
        return Err("No source files selected".to_string());
    }
    let clean_dest = if dest_rel.to_ascii_lowercase().ends_with(".zip") {
        dest_rel.to_string()
    } else {
        format!("{}.zip", dest_rel)
    };
    let dst_path = resolve_safe_path(base_dir, &clean_dest)?;
    if let Some(parent) = dst_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed creating destination folder: {e}"))?;
    }

    let mut resolved_sources = Vec::new();
    for s in sources {
        let p = resolve_safe_path(base_dir, s)?;
        if !p.exists() {
            return Err(format!("Source path '{}' does not exist", s));
        }
        resolved_sources.push(p);
    }

    zip_paths_native(&resolved_sources, &dst_path)?;
    Ok(clean_dest)
}

/// Returns `true` for reproducible dependency folders, caches, and ephemeral files that should
/// be excluded from site backup archives to prevent multi-GB backup bloat.
pub fn should_skip_backup_rel_path(rel_unix: &str, name: &str, is_dir: bool) -> bool {
    let lower_name = name.to_ascii_lowercase();
    let lower_rel = rel_unix.to_ascii_lowercase();
    if is_dir {
        if matches!(
            lower_name.as_str(),
            "node_modules"
                | "vendor"
                | ".git"
                | ".dockpanel-db"
                | ".dockpanel-backups"
                | ".dockpanel-blueprints"
                | ".next"
                | ".nuxt"
                | ".cache"
        ) {
            return true;
        }
        const SKIP_BACKUP_SUBPATHS: &[&str] = &[
            "wp-content/cache",
            "wp-content/litespeed",
            "wp-content/wflogs",
            "wp-content/et-cache",
            "wp-content/wp-rocket-config",
            "storage/logs",
            "storage/framework/cache",
            "storage/framework/views",
        ];
        if SKIP_BACKUP_SUBPATHS.iter().any(|p| lower_rel == *p) {
            return true;
        }
    } else if lower_name.ends_with(".tmp")
        || lower_name.ends_with(".log")
        || lower_name == ".ds_store"
        || lower_name == "thumbs.db"
        || lower_rel == "wp-content/debug.log"
    {
        return true;
    }
    false
}

fn add_dir_to_zip<W: std::io::Write + std::io::Seek>(
    zip: &mut zip::ZipWriter<W>,
    root_dir: &Path,
    prefix: &str,
    options: zip::write::SimpleFileOptions,
    exclude_backup_bloat: bool,
) -> Result<usize, String> {
    let mut count = 0usize;
    let entries = fs::read_dir(root_dir)
        .map_err(|e| format!("Failed reading '{}': {e}", root_dir.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        let rel = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let is_dir = meta.is_dir();
        if exclude_backup_bloat && should_skip_backup_rel_path(&rel, &name, is_dir) {
            continue;
        }
        if is_dir {
            let dir_entry = format!("{rel}/");
            zip.add_directory(&dir_entry, options)
                .map_err(|e| format!("Failed adding zip dir '{dir_entry}': {e}"))?;
            count += add_dir_to_zip(zip, &path, &rel, options, exclude_backup_bloat)?;
        } else if meta.is_file() {
            zip.start_file(&rel, options)
                .map_err(|e| format!("Failed starting zip file '{rel}': {e}"))?;
            let mut f = fs::File::open(&path)
                .map_err(|e| format!("Failed opening '{}': {e}", path.display()))?;
            std::io::copy(&mut f, zip)
                .map_err(|e| format!("Failed compressing '{rel}': {e}"))?;
            count += 1;
        }
    }
    Ok(count)
}

/// Native Rust ZIP creator replacing slow PowerShell `Compress-Archive`.
pub fn zip_paths_native(sources: &[PathBuf], dst_zip: &Path) -> Result<usize, String> {
    if let Some(parent) = dst_zip.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed creating destination folder: {e}"))?;
    }
    let tmp_path = dst_zip.with_extension(format!("tmp.{}", uuid::Uuid::new_v4().simple()));
    let file = fs::File::create(&tmp_path)
        .map_err(|e| format!("Failed creating archive '{}': {e}", dst_zip.display()))?;
    let mut zip = zip::ZipWriter::new(std::io::BufWriter::new(file));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .compression_level(Some(6));

    let mut total_files = 0usize;
    let res: Result<(), String> = (|| {
        for src in sources {
            let name = src
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("item")
                .to_string();
            if src.is_dir() {
                let dir_entry = format!("{name}/");
                zip.add_directory(&dir_entry, options)
                    .map_err(|e| format!("Failed adding zip dir '{dir_entry}': {e}"))?;
                total_files += add_dir_to_zip(&mut zip, src, &name, options, false)?;
            } else if src.is_file() {
                zip.start_file(&name, options)
                    .map_err(|e| format!("Failed starting zip file '{name}': {e}"))?;
                let mut f = fs::File::open(src)
                    .map_err(|e| format!("Failed opening '{}': {e}", src.display()))?;
                std::io::copy(&mut f, &mut zip)
                    .map_err(|e| format!("Failed compressing '{name}': {e}"))?;
                total_files += 1;
            }
        }
        zip.finish().map_err(|e| format!("Failed finalizing archive: {e}"))?;
        Ok(())
    })();

    if let Err(e) = res {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }
    if dst_zip.exists() {
        let _ = fs::remove_file(dst_zip);
    }
    fs::rename(&tmp_path, dst_zip).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        format!("Failed committing archive '{}': {e}", dst_zip.display())
    })?;
    Ok(total_files)
}

/// Zips the direct contents of `src_dir` (without wrapping in the parent folder name).
#[allow(dead_code)]
pub fn zip_directory_contents_native(src_dir: &Path, dst_zip: &Path) -> Result<usize, String> {
    zip_directory_contents_filtered_native(src_dir, dst_zip, false)
}

/// Zips the direct contents of `src_dir`, optionally excluding reproducible dependency folders
/// (`node_modules`, `vendor`, `.git`) and caches/logs.
pub fn zip_directory_contents_filtered_native(
    src_dir: &Path,
    dst_zip: &Path,
    exclude_backup_bloat: bool,
) -> Result<usize, String> {
    if let Some(parent) = dst_zip.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed creating destination folder: {e}"))?;
    }
    let tmp_path = dst_zip.with_extension(format!("tmp.{}", uuid::Uuid::new_v4().simple()));
    let file = fs::File::create(&tmp_path)
        .map_err(|e| format!("Failed creating archive '{}': {e}", dst_zip.display()))?;
    let mut zip = zip::ZipWriter::new(std::io::BufWriter::new(file));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .compression_level(Some(6));

    let count_res = add_dir_to_zip(&mut zip, src_dir, "", options, exclude_backup_bloat);
    let total_files = match count_res {
        Ok(n) if n > 0 => n,
        Ok(_) => {
            drop(zip);
            let _ = fs::remove_file(&tmp_path);
            return Err("Site folder is empty".to_string());
        }
        Err(e) => {
            drop(zip);
            let _ = fs::remove_file(&tmp_path);
            return Err(e);
        }
    };
    if let Err(e) = zip.finish() {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed finalizing archive: {e}"));
    }
    if dst_zip.exists() {
        let _ = fs::remove_file(dst_zip);
    }
    fs::rename(&tmp_path, dst_zip).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        format!("Failed committing archive '{}': {e}", dst_zip.display())
    })?;
    Ok(total_files)
}

/// Native Rust ZIP extractor with Zip-Slip path traversal protection.
pub fn unzip_to_dir_native(src_zip: &Path, dst_dir: &Path) -> Result<usize, String> {
    fs::create_dir_all(dst_dir).map_err(|e| format!("Failed creating target folder: {e}"))?;
    let file = fs::File::open(src_zip)
        .map_err(|e| format!("Failed opening archive '{}': {e}", src_zip.display()))?;
    let mut archive = zip::ZipArchive::new(std::io::BufReader::new(file))
        .map_err(|e| format!("Corrupt or invalid ZIP archive: {e}"))?;

    let mut extracted = 0usize;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("Failed reading archive entry {i}: {e}"))?;
        let Some(rel_path) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
            return Err(format!(
                "Archive contains unsafe traversal path: '{}'",
                entry.name()
            ));
        };
        let out_path = dst_dir.join(&rel_path);
        if entry.is_dir() || entry.name().ends_with('/') {
            fs::create_dir_all(&out_path)
                .map_err(|e| format!("Failed creating dir '{}': {e}", out_path.display()))?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("Failed creating parent dir '{}': {e}", parent.display()))?;
            }
            let mut out_file = fs::File::create(&out_path)
                .map_err(|e| format!("Failed writing '{}': {e}", out_path.display()))?;
            std::io::copy(&mut entry, &mut out_file)
                .map_err(|e| format!("Failed extracting '{}': {e}", out_path.display()))?;
            extracted += 1;
        }
    }
    Ok(extracted)
}

/// Extracts a ZIP archive inside `base_dir` to `dest_rel`.
pub fn extract_archive(base_dir: &Path, archive_rel: &str, dest_rel: &str) -> Result<(), String> {
    let src_path = resolve_safe_path(base_dir, archive_rel)?;
    if !src_path.is_file() {
        return Err("Archive file not found".to_string());
    }
    let dst_dir = resolve_safe_path(base_dir, dest_rel)?;
    unzip_to_dir_native(&src_path, &dst_dir)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_file_manager_crud_and_traversal_block() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_files_test_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&temp_dir).unwrap();

        assert!(resolve_safe_path(&temp_dir, "../outside.txt").is_err());
        assert!(resolve_safe_path(&temp_dir, "sub/../../outside.txt").is_err());

        create_entry(&temp_dir, "hello.php", "file").unwrap();
        write_file_content(&temp_dir, "hello.php", "<?php echo 'ok';").unwrap();
        assert_eq!(read_file_content(&temp_dir, "hello.php").unwrap(), "<?php echo 'ok';");

        create_entry(&temp_dir, "assets", "dir").unwrap();
        let list = list_dir(&temp_dir, ".").unwrap();
        assert_eq!(list.len(), 2);
        assert!(list[0].is_dir);

        rename_entry(&temp_dir, "hello.php", "assets/index.php").unwrap();
        assert_eq!(read_file_content(&temp_dir, "assets/index.php").unwrap(), "<?php echo 'ok';");

        delete_entry(&temp_dir, "assets").unwrap();
        assert!(list_dir(&temp_dir, ".").unwrap().is_empty());

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_copy_dir_filtered_skips_caches_logs_and_internal_db_dir() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_copy_filter_{}", uuid::Uuid::new_v4()));
        let src = temp_dir.join("src");
        let dst = temp_dir.join("dst");
        fs::create_dir_all(src.join("wp-content/uploads/2026")).unwrap();
        fs::create_dir_all(src.join("wp-content/cache/page")).unwrap();
        fs::create_dir_all(src.join(".dockpanel-db/mariadb-data")).unwrap();

        fs::write(src.join("wp-config.php"), "<?php // cfg").unwrap();
        fs::write(src.join("wp-content/uploads/2026/hero.jpg"), b"imgbytes").unwrap();
        fs::write(src.join("wp-content/cache/page/cached.html"), "cached").unwrap();
        fs::write(src.join("wp-content/debug.log"), "noisy log").unwrap();
        fs::write(src.join(".dockpanel-db/mariadb-data/ibdata1"), "db").unwrap();

        let (count, bytes) = copy_dir_filtered(&src, &dst, true).unwrap();
        assert_eq!(count, 2);
        assert!(bytes > 0);
        assert!(dst.join("wp-config.php").is_file());
        assert!(dst.join("wp-content/uploads/2026/hero.jpg").is_file());
        assert!(!dst.join("wp-content/cache").exists());
        assert!(!dst.join("wp-content/debug.log").exists());
        assert!(!dst.join(".dockpanel-db").exists());

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_native_zip_compress_extract_and_zip_slip_rejection() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_native_zip_{}", uuid::Uuid::new_v4()));
        let src_dir = temp_dir.join("src");
        let out_dir = temp_dir.join("out");
        fs::create_dir_all(src_dir.join("sub")).unwrap();
        fs::write(src_dir.join("root.txt"), "hello root").unwrap();
        fs::write(src_dir.join("sub/nested.txt"), "hello nested").unwrap();

        let archive_rel = compress_paths(&src_dir, &["root.txt".to_string(), "sub".to_string()], "bundle.zip").unwrap();
        assert_eq!(archive_rel, "bundle.zip");
        assert!(src_dir.join("bundle.zip").is_file());

        unzip_to_dir_native(&src_dir.join("bundle.zip"), &out_dir).unwrap();
        assert_eq!(fs::read_to_string(out_dir.join("root.txt")).unwrap(), "hello root");
        assert_eq!(fs::read_to_string(out_dir.join("sub/nested.txt")).unwrap(), "hello nested");

        // Build a malicious ZIP with ../evil.txt and verify unzip_to_dir_native rejects it
        let evil_zip = temp_dir.join("evil.zip");
        {
            let f = fs::File::create(&evil_zip).unwrap();
            let mut z = zip::ZipWriter::new(f);
            z.start_file("../evil.txt", zip::write::SimpleFileOptions::default()).unwrap();
            use std::io::Write;
            z.write_all(b"pwned").unwrap();
            z.finish().unwrap();
        }
        let err = unzip_to_dir_native(&evil_zip, &out_dir).unwrap_err();
        assert!(err.contains("unsafe traversal path"));
        assert!(!temp_dir.join("evil.txt").exists());

        let _ = fs::remove_dir_all(&temp_dir);
    }
}

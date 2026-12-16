use axum::{
    body::Body,
    extract::{Path, Query},
    http::StatusCode,
    routing::{delete, get, post, put},
    Json, Router,
};
use serde::Deserialize;

use super::{is_valid_domain, AppState};
use crate::services::files;

#[derive(Deserialize)]
struct PathQuery {
    path: Option<String>,
}

#[derive(Deserialize)]
struct CreateQuery {
    path: Option<String>,
    r#type: Option<String>, // "file" or "dir"
}

#[derive(Deserialize)]
struct RenameBody {
    from: String,
    to: String,
}

#[derive(Deserialize)]
struct WriteBody {
    path: String,
    content: String,
}

#[derive(Deserialize)]
struct CompressRequest {
    sources: Vec<String>,
    destination: String,
    format: Option<String>,
}

#[derive(Deserialize)]
struct ExtractRequest {
    archive: String,
    destination: Option<String>,
}

#[derive(Deserialize)]
struct CopyRequest {
    from: Option<String>,
    to: Option<String>,
    sources: Option<Vec<String>>,
    destination_dir: Option<String>,
}

#[derive(Deserialize)]
struct MoveRequest {
    sources: Vec<String>,
    destination_dir: String,
}

#[derive(Deserialize)]
struct ChmodRequest {
    path: String,
    mode: String,
    recursive: Option<bool>,
}

#[derive(Deserialize)]
struct ChownRequest {
    path: String,
    owner: String,
    recursive: Option<bool>,
}

#[derive(Deserialize)]
struct DeleteBatchRequest {
    paths: Vec<String>,
}

#[derive(Deserialize, Default)]
struct ManifestRequest {
    #[serde(default)]
    exclude_uploads: bool,
}

type ApiErr = (StatusCode, Json<serde_json::Value>);

fn err(status: StatusCode, msg: &str) -> ApiErr {
    (status, Json(serde_json::json!({ "error": msg })))
}

/// GET /files/{domain}/list?path=
async fn list_dir(
    Path(domain): Path<String>,
    Query(q): Query<PathQuery>,
) -> Result<Json<Vec<files::FileEntry>>, ApiErr> {
    if !is_valid_domain(&domain) {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid domain format"));
    }
    let rel = q.path.as_deref().unwrap_or("/");
    let safe = files::resolve_safe_path(&domain, rel)
        .map_err(|e| err(StatusCode::BAD_REQUEST, &e))?;

    if !safe.is_dir() {
        return Err(err(StatusCode::BAD_REQUEST, "Not a directory"));
    }

    let site_root = std::path::PathBuf::from(format!("/var/www/{domain}"));
    let entries = files::list_directory(&safe, Some(&site_root))
        .await
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e))?;
    Ok(Json(entries))
}

/// Status for a file-service error: a refusal the operator can act on, or a
/// fault only an incident id should describe.
///
/// Every sentence below is a decision the service made deliberately — a size
/// cap, a text-vs-binary test, a name that is already taken, a path that is
/// already gone. The agent stat'd the file successfully and refused; nothing
/// broke. As 5xx the panel replaced all of them with "Operation failed.
/// Reference: {uuid}", so "New Folder" onto an existing name and a genuine agent
/// outage were the same screen, and opening a .png in the editor looked like
/// infrastructure failure. The path refusals four lines up were already 400 and
/// already survived — these are the ones that did not.
fn file_status(e: String) -> ApiErr {
    let status = if e.starts_with("File not found")
        || e == "Source does not exist"
        || e == "Path does not exist"
    {
        StatusCode::NOT_FOUND
    } else if e == "Path already exists" || e == "Destination already exists" {
        StatusCode::CONFLICT
    } else if e == "File too large (max 2MB)" {
        StatusCode::PAYLOAD_TOO_LARGE
    } else if e == "File is binary or not readable as text" {
        StatusCode::UNSUPPORTED_MEDIA_TYPE
    } else {
        StatusCode::INTERNAL_SERVER_ERROR
    };
    err(status, &e)
}

/// GET /files/{domain}/read?path=
async fn read_file(
    Path(domain): Path<String>,
    Query(q): Query<PathQuery>,
) -> Result<Json<files::FileContent>, ApiErr> {
    if !is_valid_domain(&domain) {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid domain format"));
    }
    let rel = q.path.as_deref().ok_or_else(|| err(StatusCode::BAD_REQUEST, "path required"))?;
    let safe = files::resolve_safe_path(&domain, rel)
        .map_err(|e| err(StatusCode::BAD_REQUEST, &e))?;

    let content = files::read_file(&safe)
        .await
        .map_err(file_status)?;
    Ok(Json(content))
}

/// PUT /files/{domain}/write
async fn write_file(
    Path(domain): Path<String>,
    Json(body): Json<WriteBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    if !is_valid_domain(&domain) {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid domain format"));
    }
    let safe = files::resolve_safe_path(&domain, &body.path)
        .map_err(|e| err(StatusCode::BAD_REQUEST, &e))?;

    files::write_file(&safe, &body.content)
        .await
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e))?;

    Ok(Json(serde_json::json!({ "success": true })))
}

/// POST /files/{domain}/create?path=&type=
async fn create_entry(
    Path(domain): Path<String>,
    Query(q): Query<CreateQuery>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    if !is_valid_domain(&domain) {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid domain format"));
    }
    let rel = q.path.as_deref().ok_or_else(|| err(StatusCode::BAD_REQUEST, "path required"))?;
    let is_dir = q.r#type.as_deref() == Some("dir");
    let safe = files::resolve_safe_path(&domain, rel)
        .map_err(|e| err(StatusCode::BAD_REQUEST, &e))?;

    files::create_entry(&safe, is_dir)
        .await
        .map_err(file_status)?;

    Ok(Json(serde_json::json!({ "success": true })))
}

/// POST /files/{domain}/rename
async fn rename_entry(
    Path(domain): Path<String>,
    Json(body): Json<RenameBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    if !is_valid_domain(&domain) {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid domain format"));
    }
    let from = files::resolve_safe_child(&domain, &body.from)
        .map_err(|e| err(StatusCode::BAD_REQUEST, &e))?;
    let to = files::resolve_safe_path(&domain, &body.to)
        .map_err(|e| err(StatusCode::BAD_REQUEST, &e))?;

    files::rename_entry(&from, &to)
        .await
        .map_err(file_status)?;

    Ok(Json(serde_json::json!({ "success": true })))
}

/// DELETE /files/{domain}/delete?path=
async fn delete_entry(
    Path(domain): Path<String>,
    Query(q): Query<PathQuery>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    if !is_valid_domain(&domain) {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid domain format"));
    }
    let rel = q.path.as_deref().ok_or_else(|| err(StatusCode::BAD_REQUEST, "path required"))?;
    let safe = files::resolve_safe_child(&domain, rel)
        .map_err(|e| err(StatusCode::BAD_REQUEST, &e))?;

    files::delete_entry(&safe)
        .await
        .map_err(file_status)?;

    Ok(Json(serde_json::json!({ "success": true })))
}

/// GET /files/{domain}/download?path= — Download a file as raw bytes.
///
/// Streamed, not read into memory whole: a site's own webroot routinely holds
/// files well past the file manager's 2MB text-editor cap (DB dumps, logs,
/// media) with no per-site disk quota (see `resolve_safe_path`'s own callers),
/// and this handler is reachable by the site's own non-admin owner. The
/// agent — the one process per box mediating deploys/backups/terminal/Docker
/// for every tenant — runs under a 512MB `MemoryMax` cgroup
/// (`dockpanel-agent.service`); `tokio::fs::read`-ing an arbitrarily large
/// file into a `Vec<u8>` before sending a single response byte let an
/// ordinary tenant OOM-kill it with one request.
async fn download_file(
    Path(domain): Path<String>,
    Query(q): Query<PathQuery>,
) -> Result<impl axum::response::IntoResponse, ApiErr> {
    if !is_valid_domain(&domain) {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid domain format"));
    }
    let rel = q.path.as_deref().ok_or_else(|| err(StatusCode::BAD_REQUEST, "path required"))?;
    let safe = files::resolve_safe_path(&domain, rel)
        .map_err(|e| err(StatusCode::BAD_REQUEST, &e))?;

    if safe.is_dir() {
        return Err(err(StatusCode::BAD_REQUEST, "Cannot download a directory"));
    }

    let file = tokio::fs::File::open(&safe)
        .await
        .map_err(|_| err(StatusCode::NOT_FOUND, "File not found"))?;
    let len = file
        .metadata()
        .await
        .map(|m| m.len())
        .map_err(|_| err(StatusCode::NOT_FOUND, "File not found"))?;

    let filename = safe
        .file_name()
        .and_then(|f| f.to_str())
        .unwrap_or("download");
    let safe_filename = filename.replace('"', "").replace(['\\', '\n', '\r'], "");

    let stream = tokio_util::io::ReaderStream::new(file);

    Ok((
        [
            (
                axum::http::header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{safe_filename}\""),
            ),
            (
                axum::http::header::CONTENT_TYPE,
                "application/octet-stream".to_string(),
            ),
            (axum::http::header::CONTENT_LENGTH, len.to_string()),
        ],
        Body::from_stream(stream),
    ))
}

/// GET /files/{domain}/tree?path=
async fn get_tree(
    Path(domain): Path<String>,
    Query(q): Query<PathQuery>,
) -> Result<Json<Vec<files::DirItem>>, ApiErr> {
    if !is_valid_domain(&domain) {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid domain format"));
    }
    let rel = q.path.as_deref().unwrap_or("/");
    let safe = files::resolve_safe_path(&domain, rel)
        .map_err(|e| err(StatusCode::BAD_REQUEST, &e))?;

    if !safe.is_dir() {
        return Err(err(StatusCode::BAD_REQUEST, "Not a directory"));
    }

    let site_root = std::path::PathBuf::from(format!("/var/www/{domain}"));
    let items = files::get_subdirectories(&safe, Some(&site_root))
        .await
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e))?;
    Ok(Json(items))
}

/// POST /files/{domain}/extract
async fn extract_archive(
    Path(domain): Path<String>,
    Json(body): Json<ExtractRequest>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    if !is_valid_domain(&domain) {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid domain format"));
    }
    let archive_safe = files::resolve_safe_path(&domain, &body.archive)
        .map_err(|e| err(StatusCode::BAD_REQUEST, &e))?;

    let dest_rel = body.destination.as_deref().unwrap_or(".");
    let dest_safe = files::resolve_safe_path(&domain, dest_rel)
        .map_err(|e| err(StatusCode::BAD_REQUEST, &e))?;

    let msg = files::extract_archive(&archive_safe, &dest_safe)
        .await
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e))?;

    Ok(Json(serde_json::json!({ "success": true, "message": msg })))
}

/// POST /files/{domain}/compress
async fn compress_entries(
    Path(domain): Path<String>,
    Json(body): Json<CompressRequest>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    if !is_valid_domain(&domain) {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid domain format"));
    }
    let dest_safe = files::resolve_safe_path(&domain, &body.destination)
        .map_err(|e| err(StatusCode::BAD_REQUEST, &e))?;

    let mut source_paths = Vec::new();
    for src in &body.sources {
        let p = files::resolve_safe_child(&domain, src)
            .map_err(|e| err(StatusCode::BAD_REQUEST, &e))?;
        source_paths.push(p);
    }

    let format = body.format.as_deref().unwrap_or("zip");
    let size = files::compress_entries(&source_paths, &dest_safe, format)
        .await
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e))?;

    Ok(Json(serde_json::json!({ "success": true, "size": size })))
}

/// POST /files/{domain}/copy
async fn copy_entry(
    Path(domain): Path<String>,
    Json(body): Json<CopyRequest>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    if !is_valid_domain(&domain) {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid domain format"));
    }
    if let (Some(from), Some(to)) = (&body.from, &body.to) {
        let safe_from = files::resolve_safe_child(&domain, from)
            .map_err(|e| err(StatusCode::BAD_REQUEST, &e))?;
        let safe_to = files::resolve_safe_path(&domain, to)
            .map_err(|e| err(StatusCode::BAD_REQUEST, &e))?;
        files::copy_entry(&safe_from, &safe_to)
            .await
            .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e))?;
    } else if let (Some(sources), Some(dest_dir)) = (&body.sources, &body.destination_dir) {
        let safe_dest_dir = files::resolve_safe_path(&domain, dest_dir)
            .map_err(|e| err(StatusCode::BAD_REQUEST, &e))?;
        for src in sources {
            let safe_from = files::resolve_safe_child(&domain, src)
                .map_err(|e| err(StatusCode::BAD_REQUEST, &e))?;
            let filename = safe_from
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| err(StatusCode::BAD_REQUEST, "Invalid filename"))?;
            let rel_dest = if dest_dir.trim().is_empty() || dest_dir.trim() == "/" || dest_dir.trim() == "." {
                filename.to_string()
            } else {
                format!("{}/{}", dest_dir.trim_end_matches('/'), filename)
            };
            let safe_to = files::resolve_safe_path(&domain, &rel_dest)
                .map_err(|e| err(StatusCode::BAD_REQUEST, &e))?;
            files::copy_entry(&safe_from, &safe_to)
                .await
                .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e))?;
        }
    } else {
        return Err(err(StatusCode::BAD_REQUEST, "Missing source or destination"));
    }

    Ok(Json(serde_json::json!({ "success": true })))
}

/// POST /files/{domain}/move
async fn move_entries(
    Path(domain): Path<String>,
    Json(body): Json<MoveRequest>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    if !is_valid_domain(&domain) {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid domain format"));
    }
    let safe_dest_dir = files::resolve_safe_path(&domain, &body.destination_dir)
        .map_err(|e| err(StatusCode::BAD_REQUEST, &e))?;

    for src in &body.sources {
        let safe_from = files::resolve_safe_child(&domain, src)
            .map_err(|e| err(StatusCode::BAD_REQUEST, &e))?;
        let filename = safe_from.file_name().ok_or_else(|| err(StatusCode::BAD_REQUEST, "Invalid filename"))?;
        let safe_to = safe_dest_dir.join(filename);
        files::rename_entry(&safe_from, &safe_to)
            .await
            .map_err(file_status)?;
    }

    Ok(Json(serde_json::json!({ "success": true })))
}

/// POST /files/{domain}/chmod
async fn chmod_entry(
    Path(domain): Path<String>,
    Json(body): Json<ChmodRequest>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    if !is_valid_domain(&domain) {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid domain format"));
    }
    let safe_path = files::resolve_safe_child(&domain, &body.path)
        .map_err(|e| err(StatusCode::BAD_REQUEST, &e))?;

    let recursive = body.recursive.unwrap_or(false);
    files::chmod_entry(&safe_path, &body.mode, recursive)
        .await
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e))?;

    Ok(Json(serde_json::json!({ "success": true })))
}

/// POST /files/{domain}/chown
async fn chown_entry(
    Path(domain): Path<String>,
    Json(body): Json<ChownRequest>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    if !is_valid_domain(&domain) {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid domain format"));
    }
    let safe_path = files::resolve_safe_child(&domain, &body.path)
        .map_err(|e| err(StatusCode::BAD_REQUEST, &e))?;

    let recursive = body.recursive.unwrap_or(false);
    files::chown_entry(&safe_path, &body.owner, recursive)
        .await
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e))?;

    Ok(Json(serde_json::json!({ "success": true })))
}

/// POST /files/{domain}/delete-batch
async fn delete_batch(
    Path(domain): Path<String>,
    Json(body): Json<DeleteBatchRequest>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    if !is_valid_domain(&domain) {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid domain format"));
    }
    for p in &body.paths {
        let safe = files::resolve_safe_child(&domain, p)
            .map_err(|e| err(StatusCode::BAD_REQUEST, &e))?;
        files::delete_entry(&safe)
            .await
            .map_err(file_status)?;
    }

    Ok(Json(serde_json::json!({ "success": true })))
}

/// POST /files/{domain}/manifest — Compute SHA-256 + size + mtime manifest for delta sync.
async fn file_manifest(
    Path(domain): Path<String>,
    body: Option<Json<ManifestRequest>>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    if !is_valid_domain(&domain) {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid domain format"));
    }
    let exclude_uploads = body.map(|Json(b)| b.exclude_uploads).unwrap_or(false);
    let root = files::resolve_safe_path(&domain, "/")
        .map_err(|e| err(StatusCode::BAD_REQUEST, &e))?;
    if !root.is_dir() {
        return Err(err(StatusCode::NOT_FOUND, "Site root not found"));
    }

    let manifest = tokio::task::spawn_blocking(move || -> Result<serde_json::Value, String> {
        use sha2::{Digest, Sha256};
        use std::collections::BTreeMap;
        use std::io::Read;

        let mut files_map: BTreeMap<String, serde_json::Value> = BTreeMap::new();
        let mut total_bytes: u64 = 0;

        fn walk(
            root: &std::path::Path,
            cur: &std::path::Path,
            exclude_uploads: bool,
            out: &mut BTreeMap<String, serde_json::Value>,
            total_bytes: &mut u64,
        ) -> Result<(), String> {
            let rd = std::fs::read_dir(cur).map_err(|e| e.to_string())?;
            for entry in rd.flatten() {
                let p = entry.path();
                let name = entry.file_name().to_string_lossy().to_string();
                let lower = name.to_ascii_lowercase();
                let rel = p
                    .strip_prefix(root)
                    .map_err(|e| e.to_string())?
                    .to_string_lossy()
                    .replace('\\', "/");
                let rel_lower = rel.to_ascii_lowercase();

                if matches!(lower.as_str(), ".git" | "node_modules" | ".ds_store" | "thumbs.db")
                    || lower.starts_with(".dockpanel_sync")
                    || lower.starts_with(".dockpanel_pull")
                    || (p.parent() == Some(root) && (lower == ".env" || lower == "wp-config.php"))
                    || rel_lower == "wp-content/cache"
                    || rel_lower.starts_with("wp-content/cache/")
                    || rel_lower == "storage/logs"
                    || rel_lower.starts_with("storage/logs/")
                    || (exclude_uploads
                        && (rel_lower == "wp-content/uploads"
                            || rel_lower.starts_with("wp-content/uploads/")))
                {
                    continue;
                }

                let Ok(meta) = std::fs::symlink_metadata(&p) else {
                    continue;
                };
                if meta.file_type().is_symlink() {
                    continue;
                }
                if meta.is_dir() {
                    walk(root, &p, exclude_uploads, out, total_bytes)?;
                } else if meta.is_file() {
                    let size = meta.len();
                    let mtime = meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_secs() as i64)
                        .unwrap_or(0);
                    let mut hasher = Sha256::new();
                    if let Ok(mut f) = std::fs::File::open(&p) {
                        let mut buf = [0u8; 65536];
                        while let Ok(n) = f.read(&mut buf) {
                            if n == 0 {
                                break;
                            }
                            hasher.update(&buf[..n]);
                        }
                    }
                    let sha256 = hex::encode(hasher.finalize());
                    *total_bytes = total_bytes.saturating_add(size);
                    out.insert(
                        rel,
                        serde_json::json!({
                            "size": size,
                            "mtime": mtime,
                            "sha256": sha256,
                        }),
                    );
                }
            }
            Ok(())
        }

        walk(&root, &root, exclude_uploads, &mut files_map, &mut total_bytes)?;
        Ok(serde_json::json!({
            "files": files_map,
            "total_files": files_map.len(),
            "total_bytes": total_bytes,
        }))
    })
    .await
    .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?
    .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e))?;

    Ok(Json(manifest))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/files/{domain}/list", get(list_dir))
        .route("/files/{domain}/tree", get(get_tree))
        .route("/files/{domain}/read", get(read_file))
        .route("/files/{domain}/download", get(download_file))
        .route("/files/{domain}/write", put(write_file))
        .route("/files/{domain}/create", post(create_entry))
        .route("/files/{domain}/rename", post(rename_entry))
        .route("/files/{domain}/delete", delete(delete_entry))
        .route("/files/{domain}/delete-batch", post(delete_batch))
        .route("/files/{domain}/extract", post(extract_archive))
        .route("/files/{domain}/compress", post(compress_entries))
        .route("/files/{domain}/manifest", post(file_manifest))
        .route("/files/{domain}/copy", post(copy_entry))
        .route("/files/{domain}/move", post(move_entries))
        .route("/files/{domain}/chmod", post(chmod_entry))
        .route("/files/{domain}/chown", post(chown_entry))
}

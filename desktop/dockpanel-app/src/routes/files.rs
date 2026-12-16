#![allow(unused_imports)]
use crate::{
    backups, cleanup, databases, downloads, files, frameworks, git_repo, hosts_manager,
    live_sync, logging, mail_catcher, mariadb, router, ssl, state, tray, updater, wordpress,
};
use crate::routes::*;
use crate::state::AppState;
use axum::{
    extract::{Path, Query, State},
    http::{header, StatusCode},
    response::{
        sse::{Event as SseEvent, KeepAlive, Sse},
        IntoResponse, Response,
    },
    routing::{delete, get, post, put},
    Json, Router,
};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(serde::Deserialize)]
pub struct FilePathQuery {
    pub path: Option<String>,
    #[serde(rename = "type")]
    pub entry_type: Option<String>,
}

pub(crate) async fn files_list_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(q): Query<FilePathQuery>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    match files::list_dir(&site_dir, q.path.as_deref().unwrap_or(".")) {
        Ok(entries) => Json(entries).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn files_tree_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(q): Query<FilePathQuery>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    match files::list_tree(&site_dir, q.path.as_deref().unwrap_or(".")) {
        Ok(items) => Json(items).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn files_read_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(q): Query<FilePathQuery>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    match files::read_file_content(&site_dir, q.path.as_deref().unwrap_or("")) {
        Ok(content) => Json(serde_json::json!({"content": content})).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn files_write_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let path = payload.get("path").and_then(|v| v.as_str()).unwrap_or("");
    let content = payload.get("content").and_then(|v| v.as_str()).unwrap_or("");
    let site_dir = state.site_dir(&site);
    match files::write_file_content(&site_dir, path, content) {
        Ok(()) => Json(serde_json::json!({"ok": true})).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn files_upload_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    use base64::Engine as _;
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let dir_rel = payload.get("path").and_then(|v| v.as_str()).unwrap_or(".");
    let filename = payload
        .get("filename")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if filename.is_empty()
        || filename == "."
        || filename == ".."
        || filename.contains('/')
        || filename.contains('\\')
        || filename.contains('\0')
    {
        return json_err(StatusCode::BAD_REQUEST, "Invalid filename");
    }
    let content_b64 = payload.get("content").and_then(|v| v.as_str()).unwrap_or("");
    let decoded = match base64::engine::general_purpose::STANDARD.decode(content_b64) {
        Ok(bytes) => bytes,
        Err(e) => {
            return json_err(StatusCode::BAD_REQUEST, format!("Invalid base64 upload content: {e}"));
        }
    };
    const MAX_UPLOAD_BYTES: usize = 100 * 1024 * 1024;
    if decoded.len() > MAX_UPLOAD_BYTES {
        return json_err(StatusCode::PAYLOAD_TOO_LARGE, "Uploaded file exceeds 100 MB limit");
    }
    let clean_dir = dir_rel.trim().trim_matches(['/', '\\']);
    let rel_target = if clean_dir.is_empty() || clean_dir == "." {
        filename.to_string()
    } else {
        format!("{}/{}", clean_dir, filename)
    };
    let site_dir = state.site_dir(&site);
    let rel_clone = rel_target.clone();
    let res = tokio::task::spawn_blocking(move || -> Result<usize, String> {
        let target = files::resolve_safe_path(&site_dir, &rel_clone)?;
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("Failed to create folder: {e}"))?;
        }
        let len = decoded.len();
        std::fs::write(&target, &decoded).map_err(|e| format!("Failed writing uploaded file: {e}"))?;
        Ok(len)
    })
    .await;
    match res {
        Ok(Ok(size)) => Json(serde_json::json!({"ok": true, "path": rel_target, "size": size})).into_response(),
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn files_create_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(q): Query<FilePathQuery>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    match files::create_entry(
        &site_dir,
        q.path.as_deref().unwrap_or(""),
        q.entry_type.as_deref().unwrap_or("file"),
    ) {
        Ok(()) => Json(serde_json::json!({"ok": true})).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn files_rename_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let from = payload.get("from").and_then(|v| v.as_str()).unwrap_or("");
    let to = payload.get("to").and_then(|v| v.as_str()).unwrap_or("");
    let site_dir = state.site_dir(&site);
    match files::rename_entry(&site_dir, from, to) {
        Ok(()) => Json(serde_json::json!({"ok": true})).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn files_delete_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(q): Query<FilePathQuery>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    match files::delete_entry(&site_dir, q.path.as_deref().unwrap_or("")) {
        Ok(()) => Json(serde_json::json!({"ok": true})).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn files_delete_batch_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    if let Some(paths) = payload.get("paths").and_then(|v| v.as_array()) {
        for p in paths.iter().filter_map(|v| v.as_str()) {
            let _ = files::delete_entry(&site_dir, p);
        }
    }
    Json(serde_json::json!({"ok": true})).into_response()
}

pub(crate) async fn files_copy_or_move_handler(
    state: Arc<AppState>,
    id: String,
    payload: serde_json::Value,
    move_items: bool,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    let dest = payload
        .get("destination_dir")
        .or_else(|| payload.get("destination"))
        .and_then(|v| v.as_str())
        .unwrap_or(".");
    let sources: Vec<String> = payload
        .get("sources")
        .or_else(|| payload.get("paths"))
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default();
    match files::copy_or_move(&site_dir, &sources, dest, move_items) {
        Ok(()) => Json(serde_json::json!({"ok": true})).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn files_compress_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    let sources: Vec<String> = payload
        .get("sources")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default();
    let dest = payload
        .get("destination")
        .and_then(|v| v.as_str())
        .unwrap_or("archive.zip")
        .to_string();
    let res = tokio::task::spawn_blocking(move || files::compress_paths(&site_dir, &sources, &dest)).await;
    match res {
        Ok(Ok(archive)) => {
            state.record_event(
                "files_compress",
                "file",
                &site.domain,
                "Files Compressed",
                &format!("Created {} in {}", archive, site.domain),
                "info",
            );
            Json(serde_json::json!({ "ok": true, "archive": archive })).into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn files_extract_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    let archive = payload.get("archive").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let dest = payload.get("destination").and_then(|v| v.as_str()).unwrap_or(".").to_string();
    let arch_cl = archive.clone();
    let dest_cl = dest.clone();
    let res = tokio::task::spawn_blocking(move || files::extract_archive(&site_dir, &arch_cl, &dest_cl)).await;
    match res {
        Ok(Ok(())) => {
            state.record_event(
                "files_extract",
                "file",
                &site.domain,
                "Archive Extracted",
                &format!("Extracted {} to {} in {}", archive, dest, site.domain),
                "info",
            );
            Json(serde_json::json!({ "ok": true })).into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn files_download_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(q): Query<FilePathQuery>,
) -> Response {
    let Some(site) = state.get_site(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Site not found");
    };
    let site_dir = state.site_dir(&site);
    let rel = q.path.as_deref().unwrap_or("");
    let Ok(target) = files::resolve_safe_path(&site_dir, rel) else {
        return json_err(StatusCode::BAD_REQUEST, "Invalid path");
    };
    let meta = match tokio::fs::metadata(&target).await {
        Ok(m) if m.is_file() => m,
        _ => return json_err(StatusCode::NOT_FOUND, "File not found"),
    };
    let file = match tokio::fs::File::open(&target).await {
        Ok(f) => f,
        Err(_) => return json_err(StatusCode::NOT_FOUND, "File not found"),
    };
    let raw_filename = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("download.bin");
    let safe_filename: String = raw_filename
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '"' | '\\' | '/' | ';'))
        .collect();
    let filename = if safe_filename.trim().is_empty() {
        "download.bin".to_string()
    } else {
        safe_filename
    };
    let stream = tokio_util::io::ReaderStream::with_capacity(file, 64 * 1024);
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CONTENT_LENGTH, meta.len())
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{}\"", filename),
        )
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(axum::body::Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}


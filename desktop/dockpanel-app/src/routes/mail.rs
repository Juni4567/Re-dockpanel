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
use base64::Engine;
use std::path::PathBuf;
use std::sync::Arc;

pub(crate) async fn desktop_mail_status_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    Json(state.mail_catcher.status())
}

pub(crate) async fn desktop_mail_list_handler(
    State(state): State<Arc<AppState>>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Json<serde_json::Value> {
    let search = q.get("q").map(|s| s.as_str());
    let domain = q.get("domain").map(|s| s.as_str());
    let messages = state.mail_catcher.list_summaries(search, domain);
    let folders = state.mail_catcher.folder_counts();
    Json(serde_json::json!({
        "messages": messages,
        "status": state.mail_catcher.status(),
        "folders": folders,
    }))
}

pub(crate) async fn desktop_mail_get_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    match state.mail_catcher.get_message(&id) {
        Some(msg) => {
            state.mail_catcher.mark_read(&id, true);
            let mut updated = msg;
            updated.read = true;
            for att in &mut updated.attachments {
                att.data_base64 = None;
            }
            Json(updated).into_response()
        }
        None => json_err(StatusCode::NOT_FOUND, "Message not found"),
    }
}

pub(crate) async fn desktop_mail_attachment_handler(
    State(state): State<Arc<AppState>>,
    Path((id, idx)): Path<(String, usize)>,
) -> Response {
    let Some(msg) = state.mail_catcher.get_message(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Message not found");
    };
    let Some(att) = msg.attachments.get(idx) else {
        return json_err(StatusCode::NOT_FOUND, "Attachment not found");
    };
    if !att.downloadable {
        return json_err(
            StatusCode::NOT_FOUND,
            "Attachment binary payload unavailable (exceeds storage cap)",
        );
    }
    let Some(ref b64) = att.data_base64 else {
        return json_err(StatusCode::NOT_FOUND, "Attachment binary payload unavailable");
    };
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64) else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "Failed decoding attachment");
    };
    let safe_name = mail_catcher::sanitize_attachment_filename(&att.filename);
    (
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{}\"", safe_name),
            ),
        ],
        bytes,
    )
        .into_response()
}

pub(crate) async fn desktop_mail_mark_read_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<Option<serde_json::Value>>,
) -> Response {
    let read = payload
        .as_ref()
        .and_then(|p| p.get("read"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    if state.mail_catcher.mark_read(&id, read) {
        Json(serde_json::json!({ "ok": true, "read": read })).into_response()
    } else {
        json_err(StatusCode::NOT_FOUND, "Message not found")
    }
}

pub(crate) async fn desktop_mail_read_all_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    state.mail_catcher.mark_all_read();
    Json(serde_json::json!({ "ok": true }))
}

pub(crate) async fn desktop_mail_delete_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    if state.mail_catcher.delete_message(&id) {
        Json(serde_json::json!({ "ok": true })).into_response()
    } else {
        json_err(StatusCode::NOT_FOUND, "Message not found")
    }
}

pub(crate) async fn desktop_mail_clear_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let cleared = state.mail_catcher.clear_messages();
    Json(serde_json::json!({ "ok": true, "cleared": cleared }))
}

pub(crate) async fn desktop_mail_test_handler(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<Option<serde_json::Value>>,
) -> Response {
    let Some(port) = state.mail_catcher.smtp_port() else {
        return json_err(StatusCode::SERVICE_UNAVAILABLE, "Local SMTP catcher is not running");
    };
    let site_domain = payload
        .as_ref()
        .and_then(|p| p.get("site_domain"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .or_else(|| state.list_sites().into_iter().next().map(|s| s.domain));
    let domain_label = site_domain.as_deref().unwrap_or("dockpanel.desktop");
    let from = payload
        .as_ref()
        .and_then(|p| p.get("from"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(String::from)
        .unwrap_or_else(|| format!("wordpress@{}", domain_label));
    let to = payload
        .as_ref()
        .and_then(|p| p.get("to"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("developer@localhost");
    let subject = payload
        .as_ref()
        .and_then(|p| p.get("subject"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(String::from)
        .unwrap_or_else(|| format!("Test email from {}", domain_label));
    let text = payload
        .as_ref()
        .and_then(|p| p.get("text"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(String::from)
        .unwrap_or_else(|| {
            format!(
                "This test email was captured locally by DockPanel Desktop on 127.0.0.1:{}.\nSite: {}",
                port, domain_label
            )
        });
    let html = format!(
        "<div style=\"font-family:sans-serif;padding:16px;\"><h2>DockPanel Local Mail Catcher</h2><p>Captured locally on <code>127.0.0.1:{}</code>.</p><p><strong>Site:</strong> {}</p></div>",
        port,
        domain_label
    );
    match mail_catcher::send_test_email_smtp(port, &from, to, &subject, &text, Some(&html)).await {
        Ok(()) => Json(serde_json::json!({ "ok": true, "smtp_port": port })).into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}


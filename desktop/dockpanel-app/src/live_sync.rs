use base64::{engine::general_purpose::STANDARD as B64, Engine};
use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use std::fs;
#[cfg(test)]
use std::io::Cursor;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use zip::write::SimpleFileOptions;

use crate::state::AppState;

struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreflightCheckRequest {
    pub remote_url: String,
    pub api_token: String,
    #[serde(default)]
    pub remote_site_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteSiteSummary {
    pub id: String,
    pub domain: String,
    #[serde(default)]
    pub runtime: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreflightCheckResponse {
    pub success: bool,
    pub message: String,
    #[serde(default)]
    pub remote_site_found: bool,
    #[serde(default)]
    pub remote_version: Option<String>,
    #[serde(default)]
    pub remote_domain: Option<String>,
    #[serde(default)]
    pub remote_site_id: Option<String>,
    #[serde(default)]
    pub remote_sites: Vec<RemoteSiteSummary>,
    #[serde(default)]
    pub can_push: bool,
    #[serde(default)]
    pub can_pull: bool,
}

fn default_true() -> bool {
    true
}

pub const WOOCOMMERCE_SAFE_EXCLUDE_TABLES: &[&str] = &[
    "wp_woocommerce_order_items",
    "wp_woocommerce_order_itemmeta",
    "wp_wc_orders",
    "wp_wc_order_addresses",
    "wp_wc_order_operational_data",
    "wp_wc_order_stats",
    "wp_wc_customer_lookup",
    "wp_wc_sessions",
    "wp_users",
    "wp_usermeta",
    "wp_comments",
    "wp_commentmeta",
    "wp_actionscheduler_actions",
    "wp_actionscheduler_logs",
];

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SyncRequest {
    pub remote_url: String,
    pub api_token: String,
    #[serde(default)]
    pub sync_files: bool,
    #[serde(default)]
    pub sync_db: bool,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub remote_site_id: Option<String>,
    #[serde(default = "default_true")]
    pub delta_mode: bool,
    #[serde(default)]
    pub exclude_uploads: bool,
    #[serde(default)]
    pub woocommerce_safe: bool,
    #[serde(default)]
    pub exclude_tables: Vec<String>,
    #[serde(default)]
    pub direction: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ManifestFileEntry {
    pub size: u64,
    #[serde(default)]
    pub mtime: i64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncDiffReport {
    pub direction: String,
    pub remote_domain: String,
    pub delta_supported: bool,
    pub files_to_add: Vec<String>,
    pub files_to_update: Vec<String>,
    pub files_to_delete: Vec<String>,
    pub bytes_to_transfer: u64,
    pub total_local_files: usize,
    pub total_remote_files: usize,
    pub excluded_tables: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncProgress {
    pub step: String,
    pub label: String,
    pub status: String,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncResponse {
    pub sync_id: String,
    pub message: String,
    pub status: String,
    #[serde(default)]
    pub progress: Vec<SyncProgress>,
}

/// Builds domain replacement pairs ordered longest-first so URLs with scheme match
/// before bare hostnames.
pub fn build_domain_pairs(source: &str, target: &str) -> Vec<(String, String)> {
    let mut pairs = vec![(source.to_string(), target.to_string())];

    let s_bare = source
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_start_matches("//")
        .trim_end_matches('/');
    let t_bare = target
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_start_matches("//")
        .trim_end_matches('/');

    if s_bare != source || t_bare != target {
        for scheme in ["https://", "http://"] {
            let s_url = format!("{scheme}{s_bare}");
            let t_url = format!("{scheme}{t_bare}");
            if !pairs.iter().any(|(s, _)| s == &s_url) {
                pairs.push((s_url, t_url));
            }
        }
        if !pairs.iter().any(|(s, _)| s == s_bare) {
            pairs.push((s_bare.to_string(), t_bare.to_string()));
        }
    }

    pairs.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
    pairs.dedup_by(|a, b| a.0 == b.0);
    pairs
}

/// Builds replacement pairs for site cloning, mapping both plain and JSON-escaped
/// `http://` / `https://` source URLs to the target site's active scheme & domain,
/// followed by bare domain replacement.
pub fn build_clone_domain_pairs(
    source_domain: &str,
    _source_ssl: bool,
    target_domain: &str,
    target_ssl: bool,
) -> Vec<(String, String)> {
    let s_bare = source_domain
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_start_matches("//")
        .trim_end_matches('/');
    let t_bare = target_domain
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_start_matches("//")
        .trim_end_matches('/');
    if s_bare.is_empty() || t_bare.is_empty() || s_bare.eq_ignore_ascii_case(t_bare) {
        return Vec::new();
    }
    let dst_scheme = if target_ssl { "https" } else { "http" };
    let mut pairs = vec![
        (format!("https://{s_bare}"), format!("{dst_scheme}://{t_bare}")),
        (format!("http://{s_bare}"), format!("{dst_scheme}://{t_bare}")),
        (format!("https:\\/\\/{s_bare}"), format!("{dst_scheme}:\\/\\/{t_bare}")),
        (format!("http:\\/\\/{s_bare}"), format!("{dst_scheme}:\\/\\/{t_bare}")),
        (s_bare.to_string(), t_bare.to_string()),
    ];
    pairs.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
    pairs.dedup_by(|a, b| a.0 == b.0);
    pairs
}

fn build_start_byte_table(pairs: &[(String, String)], include_serialized: bool) -> [bool; 256] {
    let mut table = [false; 256];
    if include_serialized {
        table[b's' as usize] = true;
    }
    for (src, _) in pairs {
        if let Some(&first) = src.as_bytes().first() {
            table[first as usize] = true;
        }
    }
    table
}

fn replace_domain_content_single_pass_bytes(
    content: &[u8],
    pairs: &[(String, String)],
) -> (Vec<u8>, bool) {
    let mut result = Vec::with_capacity(content.len() + 32);
    let total_len = content.len();
    let can_start = build_start_byte_table(pairs, false);
    let mut i = 0;
    let mut changed = false;

    while i < total_len {
        let mut matched = false;
        if can_start[content[i] as usize] {
            for (src, dst) in pairs {
                let src_bytes = src.as_bytes();
                if content[i..].starts_with(src_bytes) {
                    result.extend_from_slice(dst.as_bytes());
                    i += src_bytes.len();
                    matched = true;
                    changed = true;
                    break;
                }
            }
        }
        if !matched {
            let start = i;
            i += 1;
            while i < total_len && !can_start[content[i] as usize] {
                i += 1;
            }
            result.extend_from_slice(&content[start..i]);
        }
    }
    (result, changed)
}

fn try_parse_serialized_string_bytes(bytes: &[u8]) -> Option<(usize, &'static [u8], &[u8], usize)> {
    if !bytes.starts_with(b"s:") {
        return None;
    }
    let rest = &bytes[2..];
    let colon_pos = rest.iter().take(16).position(|&b| b == b':')?;
    if colon_pos == 0 || !rest[..colon_pos].iter().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let old_len = std::str::from_utf8(&rest[..colon_pos])
        .ok()?
        .parse::<usize>()
        .ok()?;
    let after_colon = &rest[colon_pos + 1..];
    let q_bytes: &'static [u8] = if after_colon.starts_with(b"\\\"") {
        b"\\\""
    } else if after_colon.starts_with(b"\"") {
        b"\""
    } else {
        return None;
    };

    let content_start = 2 + colon_pos + 1 + q_bytes.len();
    let expected_end = content_start.saturating_add(old_len);
    if expected_end <= bytes.len() && bytes[expected_end..].starts_with(q_bytes) {
        return Some((
            old_len,
            q_bytes,
            &bytes[content_start..expected_end],
            expected_end + q_bytes.len(),
        ));
    }

    let search_slice = &bytes[content_start..];
    let limit = search_slice.len().min(old_len.saturating_mul(2).max(4096));
    let mut offset = 0;
    while offset < limit {
        if search_slice[offset..].starts_with(q_bytes) {
            if q_bytes == b"\"" && offset > 0 && search_slice[offset - 1] == b'\\' {
                offset += 1;
                continue;
            }
            return Some((
                old_len,
                q_bytes,
                &search_slice[..offset],
                content_start + offset + q_bytes.len(),
            ));
        }
        offset += 1;
    }
    None
}

/// Byte-exact serialization-safe domain rewrite engine for explicit `(src, dst)` pairs.
/// Preserves arbitrary non-UTF-8/binary bytes while updating ASCII URLs and PHP `s:<len>:"..."` byte counts.
pub fn rewrite_domains_pairs_bytes_with_progress<F>(
    bytes: &[u8],
    pairs: &[(String, String)],
    mut on_progress: F,
) -> (Vec<u8>, usize)
where
    F: FnMut(usize, usize, usize),
{
    let total_len = bytes.len();
    if pairs.is_empty() {
        on_progress(total_len, total_len, 0);
        return (bytes.to_vec(), 0);
    }

    let can_start = build_start_byte_table(pairs, true);
    let mut result = Vec::with_capacity(total_len + 128);
    let mut i = 0;
    let mut replacements = 0usize;
    let mut last_reported_byte = 0usize;
    let report_step = (total_len / 20).max(262_144);

    while i < total_len {
        if i.saturating_sub(last_reported_byte) >= report_step {
            last_reported_byte = i;
            on_progress(i, total_len, replacements);
        }

        if bytes[i] == b's' && i + 2 < total_len && bytes[i + 1] == b':' {
            if let Some((old_len, q_bytes, content, match_len)) =
                try_parse_serialized_string_bytes(&bytes[i..])
            {
                let (new_content, changed) = replace_domain_content_single_pass_bytes(content, pairs);
                if changed {
                    let old_content_len = content.len();
                    let new_content_len = new_content.len();
                    let delta = new_content_len as isize - old_content_len as isize;
                    let new_len = if old_len == old_content_len {
                        new_content_len
                    } else {
                        (old_len as isize + delta).max(0) as usize
                    };
                    result.extend_from_slice(format!("s:{}:", new_len).as_bytes());
                    result.extend_from_slice(q_bytes);
                    result.extend_from_slice(&new_content);
                    result.extend_from_slice(q_bytes);
                    replacements += 1;
                } else {
                    result.extend_from_slice(&bytes[i..i + match_len]);
                }
                i += match_len;
                continue;
            }
        }

        let mut replaced_plain = false;
        if can_start[bytes[i] as usize] {
            for (src, dst) in pairs {
                let src_bytes = src.as_bytes();
                if bytes[i..].starts_with(src_bytes) {
                    result.extend_from_slice(dst.as_bytes());
                    i += src_bytes.len();
                    replacements += 1;
                    replaced_plain = true;
                    break;
                }
            }
        }
        if replaced_plain {
            continue;
        }

        let start = i;
        i += 1;
        while i < total_len && !can_start[bytes[i] as usize] {
            i += 1;
        }
        result.extend_from_slice(&bytes[start..i]);
    }
    on_progress(total_len, total_len, replacements);
    (result, replacements)
}

/// Byte-exact serialization-safe domain rewrite engine for SQL dumps.
pub fn rewrite_domains_bytes_with_progress<F>(
    bytes: &[u8],
    source_domain: &str,
    target_domain: &str,
    mut on_progress: F,
) -> (Vec<u8>, usize)
where
    F: FnMut(usize, usize, usize),
{
    if source_domain.is_empty() || source_domain == target_domain {
        let total_len = bytes.len();
        on_progress(total_len, total_len, 0);
        return (bytes.to_vec(), 0);
    }
    let pairs = build_domain_pairs(source_domain, target_domain);
    rewrite_domains_pairs_bytes_with_progress(bytes, &pairs, on_progress)
}

/// Streams a raw SQL file through `rewrite_domains_pairs_bytes_with_progress`
/// line/statement-by-statement so multi-GB dumps rewrite with bounded memory.
pub fn rewrite_domains_pairs_stream<R, W, F>(
    mut reader: R,
    mut writer: W,
    total_bytes: u64,
    pairs: &[(String, String)],
    mut on_progress: F,
) -> std::io::Result<usize>
where
    R: std::io::BufRead,
    W: std::io::Write,
    F: FnMut(u64, u64, usize),
{
    if pairs.is_empty() {
        let written = std::io::copy(&mut reader, &mut writer)?;
        on_progress(written, total_bytes.max(written), 0);
        return Ok(0);
    }

    const MAX_MULTILINE_BUF: usize = 64 * 1024 * 1024;
    let mut buf = Vec::with_capacity(256 * 1024);
    let mut line = Vec::with_capacity(64 * 1024);
    let mut processed: u64 = 0;
    let mut total_replacements: usize = 0;
    let mut last_report: u64 = 0;
    let report_step = (total_bytes / 20).max(1024 * 1024);

    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;

    loop {
        line.clear();
        let n = reader.read_until(b'\n', &mut line)?;
        if n == 0 {
            break;
        }
        for &b in &line {
            if escaped {
                escaped = false;
                continue;
            }
            if (in_single || in_double) && b == b'\\' {
                escaped = true;
                continue;
            }
            if !in_double && b == b'\'' {
                in_single = !in_single;
            } else if !in_single && b == b'"' {
                in_double = !in_double;
            }
        }
        buf.extend_from_slice(&line);
        processed += n as u64;

        if (!in_single && !in_double) || buf.len() >= MAX_MULTILINE_BUF {
            let (out, count) =
                rewrite_domains_pairs_bytes_with_progress(&buf, pairs, |_, _, _| {});
            writer.write_all(&out)?;
            total_replacements += count;
            buf.clear();
            if processed.saturating_sub(last_report) >= report_step {
                last_report = processed;
                on_progress(processed, total_bytes, total_replacements);
            }
        }
    }

    if !buf.is_empty() {
        let (out, count) =
            rewrite_domains_pairs_bytes_with_progress(&buf, pairs, |_, _, _| {});
        writer.write_all(&out)?;
        total_replacements += count;
    }
    writer.flush()?;
    on_progress(total_bytes.max(processed), total_bytes.max(processed), total_replacements);
    Ok(total_replacements)
}

/// Streams a raw SQL file through `rewrite_domains_bytes_with_progress` line/statement-by-statement
/// so multi-GB dumps rewrite with bounded memory and zero non-UTF-8 corruption.
pub fn rewrite_domains_stream<R, W, F>(
    reader: R,
    writer: W,
    total_bytes: u64,
    source_domain: &str,
    target_domain: &str,
    on_progress: F,
) -> std::io::Result<usize>
where
    R: std::io::BufRead,
    W: std::io::Write,
    F: FnMut(u64, u64, usize),
{
    let pairs = if source_domain.is_empty() || source_domain == target_domain {
        Vec::new()
    } else {
        build_domain_pairs(source_domain, target_domain)
    };
    rewrite_domains_pairs_stream(reader, writer, total_bytes, &pairs, on_progress)
}

/// Serialization-safe domain rewrite engine for SQL dumps (updates PHP `s:<len>:"..."` byte counts)
/// while reporting `(processed_bytes, total_bytes, replacement_count)` progress.
pub fn rewrite_domains_with_progress<F>(
    sql: &str,
    source_domain: &str,
    target_domain: &str,
    on_progress: F,
) -> (String, usize)
where
    F: FnMut(usize, usize, usize),
{
    let (out, replacements) =
        rewrite_domains_bytes_with_progress(sql.as_bytes(), source_domain, target_domain, on_progress);
    let text = String::from_utf8(out)
        .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
    (text, replacements)
}

/// Serialization-safe domain rewrite engine for SQL dumps (updates PHP `s:<len>:"..."` byte counts).
pub fn rewrite_domains(sql: &str, source_domain: &str, target_domain: &str) -> String {
    rewrite_domains_with_progress(sql, source_domain, target_domain, |_, _, _| {}).0
}

fn preflight_error(msg: impl Into<String>) -> PreflightCheckResponse {
    PreflightCheckResponse {
        success: false,
        message: msg.into(),
        remote_site_found: false,
        remote_version: None,
        remote_domain: None,
        remote_site_id: None,
        remote_sites: Vec::new(),
        can_push: false,
        can_pull: false,
    }
}

fn build_http_client(timeout_secs: u64) -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(timeout_secs))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap_or_default()
}

fn is_loopback_http_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let authority = rest.split('/').next().unwrap_or("");
    let host = if authority.starts_with('[') {
        authority.split(']').next().unwrap_or("").trim_start_matches('[')
    } else {
        authority.split(':').next().unwrap_or("")
    };
    matches!(host.to_ascii_lowercase().as_str(), "127.0.0.1" | "::1" | "localhost")
}

fn validate_desktop_remote_url(raw_url: &str) -> Result<String, String> {
    let trimmed = raw_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("Remote URL cannot be empty".to_string());
    }
    if trimmed.starts_with("https://") || is_loopback_http_url(trimmed) {
        Ok(trimmed.to_string())
    } else if trimmed.starts_with("http://") {
        Err("Remote URL must use https:// (plaintext http:// is only permitted for localhost/127.0.0.1)".to_string())
    } else {
        Err("Remote URL must start with https://".to_string())
    }
}

pub async fn check_preflight(
    req: &PreflightCheckRequest,
    local_domain: Option<&str>,
) -> PreflightCheckResponse {
    let base_url = match validate_desktop_remote_url(&req.remote_url) {
        Ok(u) => u,
        Err(msg) => return preflight_error(msg),
    };
    let token = req.api_token.trim();
    if token.is_empty() {
        return preflight_error("API token cannot be empty");
    }

    let client = build_http_client(15);

    let auth_res = match client
        .get(format!("{base_url}/api/auth/me"))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => return preflight_error(format!("Could not connect to remote panel: {e}")),
    };

    if !auth_res.status().is_success() {
        return preflight_error(format!(
            "Authentication failed: remote server responded with status {}",
            auth_res.status()
        ));
    }

    let sites_url = match &req.remote_site_id {
        Some(id) if !id.trim().is_empty() => format!("{base_url}/api/sites/{}", id.trim()),
        _ => format!("{base_url}/api/sites"),
    };

    let mut remote_site_found = false;
    let mut remote_domain = None;
    let mut remote_site_id = req.remote_site_id.clone().filter(|s| !s.trim().is_empty());
    let mut remote_sites: Vec<RemoteSiteSummary> = Vec::new();

    // Always list all remote sites so the UI can offer an explicit target picker
    // instead of ever falling back silently to `arr.first()`.
    if let Ok(list_res) = client
        .get(format!("{base_url}/api/sites"))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .await
    {
        if list_res.status().is_success() {
            if let Ok(serde_json::Value::Array(arr)) = list_res.json::<serde_json::Value>().await {
                for s in &arr {
                    if let (Some(id_str), Some(dom)) = (
                        s.get("id").and_then(|v| v.as_str()),
                        s.get("domain").and_then(|v| v.as_str()),
                    ) {
                        remote_sites.push(RemoteSiteSummary {
                            id: id_str.to_string(),
                            domain: dom.to_string(),
                            runtime: s.get("runtime").and_then(|v| v.as_str()).map(String::from),
                        });
                    }
                }
            }
        }
    }

    if let Some(ref explicit_id) = remote_site_id.clone() {
        if let Some(matched) = remote_sites.iter().find(|s| s.id == *explicit_id) {
            remote_site_found = true;
            remote_domain = Some(matched.domain.clone());
        } else if let Ok(site_res) = client
            .get(&sites_url)
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .await
        {
            if site_res.status().is_success() {
                if let Ok(body) = site_res.json::<serde_json::Value>().await {
                    if let Some(dom) = body.get("domain").and_then(|v| v.as_str()) {
                        remote_site_found = true;
                        remote_domain = Some(dom.to_string());
                        if let Some(id_str) = body.get("id").and_then(|v| v.as_str()) {
                            remote_site_id = Some(id_str.to_string());
                        }
                    }
                }
            }
        }
    } else {
        // Auto-match ONLY by domain stem (never `.first()`, which could target the wrong production site!).
        let target_stem = local_domain
            .map(|d| {
                d.trim_end_matches(".test")
                    .trim_end_matches(".local")
                    .trim_end_matches(".localhost")
                    .to_lowercase()
            })
            .unwrap_or_default();
        if !target_stem.is_empty() {
            if let Some(matched) = remote_sites.iter().find(|s| {
                let r_lower = s.domain.to_lowercase();
                r_lower == target_stem
                    || r_lower.starts_with(&format!("{target_stem}."))
                    || r_lower.contains(&target_stem)
            }) {
                remote_site_found = true;
                remote_domain = Some(matched.domain.clone());
                remote_site_id = Some(matched.id.clone());
            }
        }
    }

    let remote_version = client
        .get(format!("{base_url}/api/health"))
        .send()
        .await
        .ok()
        .and_then(|r| if r.status().is_success() { Some(r) } else { None })
        .and_then(|_| None::<String>);

    PreflightCheckResponse {
        success: true,
        message: if remote_site_found {
            "Connected to remote server and matched site".to_string()
        } else if !remote_sites.is_empty() {
            format!(
                "Connected ({} remote sites available) — select a target site explicitly",
                remote_sites.len()
            )
        } else {
            "Connected to remote server (no remote sites found)".to_string()
        },
        remote_site_found,
        remote_version,
        remote_domain,
        remote_site_id,
        remote_sites,
        can_push: remote_site_found,
        can_pull: remote_site_found,
    }
}

async fn resolve_remote_database(
    client: &reqwest::Client,
    base_url: &str,
    token: &str,
    remote_site_id: &str,
    remote_domain: &str,
) -> Option<String> {
    let url = format!("{base_url}/api/databases");
    let res = client
        .get(&url)
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .await
        .ok()?;
    if !res.status().is_success() {
        return None;
    }
    let arr = res.json::<serde_json::Value>().await.ok()?;
    let list = arr.as_array()?;
    let matched = list
        .iter()
        .find(|d| d.get("site_id").and_then(|v| v.as_str()) == Some(remote_site_id))
        .or_else(|| {
            let stem = remote_domain.split('.').next().unwrap_or(remote_domain);
            list.iter().find(|d| {
                d.get("name")
                    .and_then(|v| v.as_str())
                    .map(|n| n.contains(stem))
                    .unwrap_or(false)
            })
        });
    matched
        .and_then(|d| d.get("id").and_then(|v| v.as_str()))
        .map(String::from)
}

fn decode_maybe_gzip_sql(bytes: &[u8]) -> Result<String, String> {
    if bytes.starts_with(&[0x1f, 0x8b]) {
        let mut decoder = GzDecoder::new(bytes);
        let mut out = String::new();
        decoder
            .read_to_string(&mut out)
            .map_err(|e| format!("Failed decompressing gzipped SQL dump: {e}"))?;
        Ok(out)
    } else {
        Ok(String::from_utf8_lossy(bytes).to_string())
    }
}

fn find_local_mariadb_db_for_site(site_dir: &Path, mariadb_port: Option<u16>) -> Option<String> {
    if let Some(db_name) = crate::wordpress::read_wp_mysql_db_name(site_dir) {
        return Some(db_name);
    }
    let port = mariadb_port?;
    let user_dbs = crate::mariadb::list_user_databases(port).ok()?;
    let folder = site_dir.file_name()?.to_string_lossy().to_lowercase();
    let stem = folder.replace(['.', '-'], "_");
    user_dbs
        .into_iter()
        .find(|name| name.eq_ignore_ascii_case(&stem) || name.to_lowercase().contains(&stem))
}

fn find_local_sqlite_db_for_site(site_dir: &Path) -> Option<std::path::PathBuf> {
    let candidates = [
        site_dir.join("wp-content").join("database").join(".ht.sqlite"),
        site_dir.join("database").join("database.sqlite"),
    ];
    for c in candidates {
        if c.is_file() {
            return Some(c);
        }
    }
    if let Ok(rd) = fs::read_dir(site_dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_file() {
                if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
                    if ext.eq_ignore_ascii_case("sqlite") || ext.eq_ignore_ascii_case("sqlite3") {
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

/// Export a local SQLite database file to MySQL/MariaDB-compatible SQL statements
/// so Desktop SQLite sites (WordPress SQLite, Laravel SQLite) can push their DB to Cloud MariaDB.
fn export_sqlite_as_mysql_sql(sqlite_path: &Path) -> Result<String, String> {
    let php_exe = crate::state::find_php_binary(None)
        .ok_or_else(|| "PHP runtime with PDO_SQLite is required to export local SQLite database for push".to_string())?;
    let script = r#"<?php
$dbPath = $argv[1];
$outPath = $argv[2];
try {
    $pdo = new PDO('sqlite:' . $dbPath);
    $pdo->setAttribute(PDO::ATTR_ERRMODE, PDO::ERRMODE_EXCEPTION);
    $fh = fopen($outPath, 'wb');
    if (!$fh) { throw new RuntimeException('Cannot open output SQL file'); }
    fwrite($fh, "-- DockPanel Desktop SQLite-to-MariaDB Export\nSET NAMES utf8mb4;\nSET FOREIGN_KEY_CHECKS=0;\n\n");
    $tables = $pdo->query("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name")->fetchAll(PDO::FETCH_COLUMN);
    foreach ($tables as $t) {
        $escTable = str_replace('`', '``', $t);
        $colsInfo = $pdo->query("PRAGMA table_info(\"" . str_replace('"', '""', $t) . "\")")->fetchAll(PDO::FETCH_ASSOC);
        if (empty($colsInfo)) continue;
        $colDefs = [];
        $pks = [];
        foreach ($colsInfo as $c) {
            $cname = str_replace('`', '``', $c['name']);
            $rawType = strtoupper(trim((string)($c['type'] ?? '')));
            if (str_contains($rawType, 'INT')) $mtype = 'BIGINT';
            elseif (str_contains($rawType, 'REAL') || str_contains($rawType, 'FLOA') || str_contains($rawType, 'DOUB')) $mtype = 'DOUBLE';
            elseif (str_contains($rawType, 'BLOB')) $mtype = 'LONGBLOB';
            elseif (str_contains($rawType, 'CHAR') || str_contains($rawType, 'CLOB') || str_contains($rawType, 'TEXT')) $mtype = 'LONGTEXT';
            elseif (str_contains($rawType, 'DATETIME') || str_contains($rawType, 'TIMESTAMP')) $mtype = 'DATETIME';
            else $mtype = 'LONGTEXT';
            $notnull = !empty($c['notnull']) ? ' NOT NULL' : '';
            $auto = ((int)($c['pk'] ?? 0) === 1 && $mtype === 'BIGINT') ? ' AUTO_INCREMENT' : '';
            if (!empty($c['pk'])) $pks[(int)$c['pk']] = "`{$cname}`";
            $colDefs[] = "  `{$cname}` {$mtype}{$notnull}{$auto}";
        }
        if (!empty($pks)) {
            ksort($pks);
            $colDefs[] = "  PRIMARY KEY (" . implode(', ', $pks) . ")";
        }
        fwrite($fh, "DROP TABLE IF EXISTS `{$escTable}`;\nCREATE TABLE `{$escTable}` (\n" . implode(",\n", $colDefs) . "\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;\n");
        $stmt = $pdo->query("SELECT * FROM \"" . str_replace('"', '""', $t) . "\"");
        while ($row = $stmt->fetch(PDO::FETCH_ASSOC)) {
            $cols = array_map(fn($k) => '`' . str_replace('`', '``', $k) . '`', array_keys($row));
            $vals = array_map(function($v) {
                if ($v === null) return 'NULL';
                $s = str_replace(["\\", "\0", "\n", "\r", "'"], ["\\\\", "\\0", "\\n", "\\r", "\\'"], (string)$v);
                return "'{$s}'";
            }, array_values($row));
            fwrite($fh, "INSERT INTO `{$escTable}` (" . implode(',', $cols) . ") VALUES (" . implode(',', $vals) . ");\n");
        }
        fwrite($fh, "\n");
    }
    fwrite($fh, "SET FOREIGN_KEY_CHECKS=1;\n");
    fclose($fh);
    echo "OK";
} catch (Throwable $e) {
    fwrite(STDERR, $e->getMessage());
    exit(1);
}
"#;
    let tmp_php = std::env::temp_dir().join(format!("dp_sqlite_export_{}.php", uuid::Uuid::new_v4()));
    let tmp_sql = std::env::temp_dir().join(format!("dp_sqlite_export_{}.sql", uuid::Uuid::new_v4()));
    fs::write(&tmp_php, script).map_err(|e| e.to_string())?;
    let mut cmd = std::process::Command::new(&php_exe);
    cmd.arg(&tmp_php)
        .arg(sqlite_path.to_string_lossy().to_string())
        .arg(tmp_sql.to_string_lossy().to_string());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output().map_err(|e| format!("Failed running SQLite export: {e}"));
    let _ = fs::remove_file(&tmp_php);
    let output = out?;
    if !output.status.success() {
        let _ = fs::remove_file(&tmp_sql);
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!("SQLite export failed: {stderr}"));
    }
    let sql = fs::read_to_string(&tmp_sql).map_err(|e| e.to_string());
    let _ = fs::remove_file(&tmp_sql);
    sql
}

#[cfg(test)]
fn should_exclude_from_push(root: &Path, path: &Path, rel_slash: &str, name: &str, skip_wp_config: bool, has_local_sqlite: bool) -> bool {
    should_exclude_from_push_ex(root, path, rel_slash, name, skip_wp_config, has_local_sqlite, false)
}

fn should_exclude_from_push_ex(
    root: &Path,
    path: &Path,
    rel_slash: &str,
    name: &str,
    skip_wp_config: bool,
    has_local_sqlite: bool,
    exclude_uploads: bool,
) -> bool {
    let lower_name = name.to_ascii_lowercase();
    let lower_rel = rel_slash.to_ascii_lowercase();
    if matches!(
        lower_name.as_str(),
        ".git" | "node_modules" | ".ds_store" | "thumbs.db"
    ) || lower_name.starts_with(".dockpanel_sync")
        || lower_name.starts_with(".dockpanel_pull")
        || lower_name.starts_with(".ht.sqlite")
        || lower_name.ends_with(".sqlite")
        || lower_name.ends_with(".sqlite3")
        || lower_name.ends_with(".sqlite-wal")
        || lower_name.ends_with(".sqlite-shm")
    {
        return true;
    }
    if path.parent() == Some(root) && (lower_name == ".env" || (skip_wp_config && lower_name == "wp-config.php")) {
        return true;
    }
    if lower_rel == "wp-content/cache" || lower_rel.starts_with("wp-content/cache/")
        || lower_rel == "storage/logs" || lower_rel.starts_with("storage/logs/")
        || lower_rel == "wp-content/database" || lower_rel.starts_with("wp-content/database/")
    {
        return true;
    }
    if exclude_uploads && (lower_rel == "wp-content/uploads" || lower_rel.starts_with("wp-content/uploads/")) {
        return true;
    }
    // Never push local WordPress SQLite drop-in onto a remote MariaDB server.
    if has_local_sqlite && lower_rel == "wp-content/db.php" {
        return true;
    }
    false
}

pub fn effective_excluded_tables(req: &SyncRequest) -> Vec<String> {
    let mut set = std::collections::BTreeSet::new();
    if req.woocommerce_safe {
        for t in WOOCOMMERCE_SAFE_EXCLUDE_TABLES {
            set.insert((*t).to_string());
        }
    }
    for raw in &req.exclude_tables {
        let clean = raw.trim();
        if !clean.is_empty()
            && clean.len() <= 64
            && clean.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            set.insert(clean.to_string());
        }
    }
    set.into_iter().collect()
}

/// Filters out DDL/DML statements targeting any table in `excluded_tables` from a SQL dump
/// so live production tables (e.g. WooCommerce orders/users/comments) are never overwritten.
pub fn filter_sql_excluded_tables(sql: &str, excluded_tables: &[String]) -> String {
    if excluded_tables.is_empty() {
        return sql.to_string();
    }
    let lower_set: std::collections::HashSet<String> = excluded_tables
        .iter()
        .map(|t| t.trim().to_ascii_lowercase())
        .filter(|t| !t.is_empty())
        .collect();
    if lower_set.is_empty() {
        return sql.to_string();
    }

    let extract_table_name = |line: &str| -> Option<String> {
        let trimmed = line.trim();
        let upper = trimmed.to_ascii_uppercase();
        let rest = if upper.starts_with("DROP TABLE") {
            let after = trimmed[10..].trim_start();
            if after.to_ascii_uppercase().starts_with("IF EXISTS") {
                after[9..].trim_start()
            } else {
                after
            }
        } else if upper.starts_with("CREATE TABLE") {
            let after = trimmed[12..].trim_start();
            if after.to_ascii_uppercase().starts_with("IF NOT EXISTS") {
                after[13..].trim_start()
            } else {
                after
            }
        } else if upper.starts_with("INSERT INTO") {
            trimmed[11..].trim_start()
        } else if upper.starts_with("INSERT IGNORE INTO") {
            trimmed[18..].trim_start()
        } else if upper.starts_with("REPLACE INTO") {
            trimmed[12..].trim_start()
        } else if upper.starts_with("LOCK TABLES") {
            trimmed[11..].trim_start()
        } else if upper.starts_with("ALTER TABLE") {
            trimmed[11..].trim_start()
        } else {
            return None;
        };
        let token = rest
            .split(|c: char| c.is_whitespace() || c == '(' || c == ';')
            .next()
            .unwrap_or("")
            .trim_matches('`')
            .trim_matches('"');
        if token.is_empty() {
            None
        } else {
            Some(token.to_ascii_lowercase())
        }
    };

    let mut out = String::with_capacity(sql.len());
    let mut skipping_until_semicolon = false;
    let mut skipping_locked_table = false;

    for line in sql.lines() {
        let trimmed = line.trim();
        let upper = trimmed.to_ascii_uppercase();
        if skipping_until_semicolon {
            if trimmed.ends_with(';') {
                skipping_until_semicolon = false;
            }
            continue;
        }
        if skipping_locked_table {
            if upper.starts_with("UNLOCK TABLES") {
                skipping_locked_table = false;
            }
            continue;
        }
        if let Some(tbl) = extract_table_name(trimmed) {
            if lower_set.contains(&tbl) {
                if upper.starts_with("LOCK TABLES") {
                    skipping_locked_table = true;
                } else if !trimmed.ends_with(';') {
                    skipping_until_semicolon = true;
                }
                continue;
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

pub fn compute_local_file_manifest(
    site_dir: &Path,
    exclude_uploads: bool,
) -> Result<std::collections::HashMap<String, ManifestFileEntry>, String> {
    use sha2::{Digest, Sha256};

    let mut map = std::collections::HashMap::new();
    if !site_dir.is_dir() {
        return Ok(map);
    }
    let has_local_sqlite = site_dir.join("wp-content").join("database").join(".ht.sqlite").is_file();

    fn walk(
        root: &Path,
        cur: &Path,
        has_local_sqlite: bool,
        exclude_uploads: bool,
        out: &mut std::collections::HashMap<String, ManifestFileEntry>,
    ) -> Result<(), String> {
        for entry in fs::read_dir(cur).map_err(|e| e.to_string())?.flatten() {
            let p = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            let rel = p
                .strip_prefix(root)
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .replace('\\', "/");
            if should_exclude_from_push_ex(root, &p, &rel, &name, true, has_local_sqlite, exclude_uploads) {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(&p) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                walk(root, &p, has_local_sqlite, exclude_uploads, out)?;
            } else if meta.is_file() {
                let mut hasher = Sha256::new();
                if let Ok(mut f) = fs::File::open(&p) {
                    let mut buf = [0u8; 65536];
                    while let Ok(n) = f.read(&mut buf) {
                        if n == 0 {
                            break;
                        }
                        hasher.update(&buf[..n]);
                    }
                }
                let sha256 = hex::encode(hasher.finalize());
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                out.insert(
                    rel,
                    ManifestFileEntry {
                        size: meta.len(),
                        mtime,
                        sha256,
                    },
                );
            }
        }
        Ok(())
    }

    walk(site_dir, site_dir, has_local_sqlite, exclude_uploads, &mut map)?;
    Ok(map)
}

pub fn compute_manifest_diff(
    source: &std::collections::HashMap<String, ManifestFileEntry>,
    target: &std::collections::HashMap<String, ManifestFileEntry>,
    direction: &str,
    remote_domain: &str,
    total_local_files: usize,
    total_remote_files: usize,
    excluded_tables: Vec<String>,
) -> SyncDiffReport {
    let mut files_to_add = Vec::new();
    let mut files_to_update = Vec::new();
    let mut files_to_delete = Vec::new();
    let mut bytes_to_transfer = 0u64;

    for (path, src_entry) in source {
        match target.get(path) {
            None => {
                files_to_add.push(path.clone());
                bytes_to_transfer = bytes_to_transfer.saturating_add(src_entry.size);
            }
            Some(tgt_entry) => {
                if src_entry.sha256 != tgt_entry.sha256 || src_entry.size != tgt_entry.size {
                    files_to_update.push(path.clone());
                    bytes_to_transfer = bytes_to_transfer.saturating_add(src_entry.size);
                }
            }
        }
    }
    for path in target.keys() {
        if !source.contains_key(path) {
            files_to_delete.push(path.clone());
        }
    }

    files_to_add.sort();
    files_to_update.sort();
    files_to_delete.sort();

    SyncDiffReport {
        direction: direction.to_string(),
        remote_domain: remote_domain.to_string(),
        delta_supported: true,
        files_to_add,
        files_to_update,
        files_to_delete,
        bytes_to_transfer,
        total_local_files,
        total_remote_files,
        excluded_tables,
    }
}

fn collect_delta_zip_to_file(
    site_dir: &Path,
    rel_paths: &[String],
    dest_zip: &Path,
) -> Result<u64, String> {
    let file = fs::File::create(dest_zip).map_err(|e| e.to_string())?;
    let mut writer = zip::ZipWriter::new(std::io::BufWriter::new(file));
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for rel in rel_paths {
        let p = site_dir.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        if p.is_file() {
            writer.start_file(rel, opts).map_err(|e| e.to_string())?;
            let mut src = fs::File::open(&p).map_err(|e| e.to_string())?;
            std::io::copy(&mut src, &mut writer).map_err(|e| e.to_string())?;
        }
    }
    let mut inner = writer.finish().map_err(|e| e.to_string())?;
    inner.flush().map_err(|e| e.to_string())?;
    Ok(fs::metadata(dest_zip).map(|m| m.len()).unwrap_or(0))
}

async fn fetch_remote_manifest(
    client: &reqwest::Client,
    base_url: &str,
    token: &str,
    remote_site_id: &str,
    exclude_uploads: bool,
) -> Option<std::collections::HashMap<String, ManifestFileEntry>> {
    let res = client
        .post(format!("{base_url}/api/sites/{remote_site_id}/files/manifest"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({ "exclude_uploads": exclude_uploads }))
        .send()
        .await
        .ok()?;
    if !res.status().is_success() {
        return None;
    }
    let body: serde_json::Value = res.json().await.ok()?;
    let files_val = body.get("files")?;
    serde_json::from_value(files_val.clone()).ok()
}

/// Computes a dry-run diff report comparing local and remote site file manifests plus excluded DB tables.
pub async fn execute_diff(
    state: Arc<AppState>,
    site_id: &str,
    req: &SyncRequest,
) -> Result<SyncDiffReport, (u16, String)> {
    let site = state
        .get_site(site_id)
        .ok_or((404, "Site not found".to_string()))?;
    let local_domain = site.domain.clone();
    let site_dir = state.site_dir(&site);
    let direction = req.direction.as_deref().unwrap_or("push");
    let excluded_tables = effective_excluded_tables(req);

    let preflight = check_preflight(
        &PreflightCheckRequest {
            remote_url: req.remote_url.clone(),
            api_token: req.api_token.clone(),
            remote_site_id: req.remote_site_id.clone(),
        },
        Some(&local_domain),
    )
    .await;
    if !preflight.success {
        return Err((400, format!("Preflight check failed: {}", preflight.message)));
    }
    let remote_site_id = req
        .remote_site_id
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or(preflight.remote_site_id.clone())
        .ok_or((400, "No matching remote site found".to_string()))?;
    let remote_domain = preflight.remote_domain.unwrap_or_else(|| local_domain.clone());

    let sd_clone = site_dir.clone();
    let ex_up = req.exclude_uploads;
    let local_manifest = tokio::task::spawn_blocking(move || compute_local_file_manifest(&sd_clone, ex_up))
        .await
        .map_err(|e| (500, e.to_string()))?
        .map_err(|e| (500, e))?;

    let base_url = req.remote_url.trim().trim_end_matches('/');
    let token = req.api_token.trim();
    let client = build_http_client(120);
    let Some(remote_manifest) =
        fetch_remote_manifest(&client, base_url, token, &remote_site_id, req.exclude_uploads).await
    else {
        return Ok(SyncDiffReport {
            direction: direction.to_string(),
            remote_domain,
            delta_supported: false,
            files_to_add: Vec::new(),
            files_to_update: Vec::new(),
            files_to_delete: Vec::new(),
            bytes_to_transfer: 0,
            total_local_files: local_manifest.len(),
            total_remote_files: 0,
            excluded_tables,
        });
    };

    let report = if direction.eq_ignore_ascii_case("pull") {
        compute_manifest_diff(
            &remote_manifest,
            &local_manifest,
            "pull",
            &remote_domain,
            local_manifest.len(),
            remote_manifest.len(),
            excluded_tables,
        )
    } else {
        compute_manifest_diff(
            &local_manifest,
            &remote_manifest,
            "push",
            &remote_domain,
            local_manifest.len(),
            remote_manifest.len(),
            excluded_tables,
        )
    };
    Ok(report)
}

/// Streams `site_dir` into a disk-backed ZIP file at `dest_zip` with Push exclusions
/// and chunked `std::io::copy` so large sites never buffer every file in RAM.
fn collect_zip_to_file_ex(
    site_dir: &Path,
    dest_zip: &Path,
    skip_wp_config: bool,
    exclude_uploads: bool,
) -> Result<u64, String> {
    let file = fs::File::create(dest_zip).map_err(|e| e.to_string())?;
    let mut writer = zip::ZipWriter::new(std::io::BufWriter::new(file));
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let has_local_sqlite = site_dir.join("wp-content").join("database").join(".ht.sqlite").is_file();

    fn walk_dir<W: Write + std::io::Seek>(
        root: &Path,
        current: &Path,
        writer: &mut zip::ZipWriter<W>,
        opts: SimpleFileOptions,
        skip_wp_config: bool,
        has_local_sqlite: bool,
        exclude_uploads: bool,
    ) -> Result<(), String> {
        let entries = fs::read_dir(current).map_err(|e| e.to_string())?;
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            let rel = path
                .strip_prefix(root)
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .replace('\\', "/");
            if should_exclude_from_push_ex(root, &path, &rel, &name, skip_wp_config, has_local_sqlite, exclude_uploads) {
                continue;
            }
            if path.is_dir() {
                writer
                    .add_directory(format!("{rel}/"), opts)
                    .map_err(|e| e.to_string())?;
                walk_dir(root, &path, writer, opts, skip_wp_config, has_local_sqlite, exclude_uploads)?;
            } else if path.is_file() {
                writer.start_file(&rel, opts).map_err(|e| e.to_string())?;
                let mut src = fs::File::open(&path).map_err(|e| e.to_string())?;
                std::io::copy(&mut src, writer).map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    walk_dir(site_dir, site_dir, &mut writer, opts, skip_wp_config, has_local_sqlite, exclude_uploads)?;
    let mut inner = writer.finish().map_err(|e| e.to_string())?;
    inner.flush().map_err(|e| e.to_string())?;
    Ok(fs::metadata(dest_zip).map(|m| m.len()).unwrap_or(0))
}

/// Extracts a disk-backed ZIP into a sibling temp staging directory first so a
/// corrupt or truncated archive never leaves `site_dir` half-overwritten, preserves
/// local config files (`wp-config.php`, `.env`), and then swaps staged entries in.
fn extract_zip_file_staged(zip_path: &Path, site_dir: &Path) -> Result<usize, String> {
    fs::create_dir_all(site_dir).map_err(|e| e.to_string())?;

    let stage_parent = site_dir
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(std::env::temp_dir);
    let stage_dir = stage_parent.join(format!(".dockpanel_pull_stage_{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&stage_dir).map_err(|e| format!("Failed creating staging dir: {e}"))?;

    let extract_res: Result<usize, String> = (|| {
        let zip_file = fs::File::open(zip_path).map_err(|e| format!("Failed opening ZIP: {e}"))?;
        let mut archive =
            zip::ZipArchive::new(zip_file).map_err(|e| format!("Invalid ZIP: {e}"))?;
        let mut extracted = 0usize;

        for i in 0..archive.len() {
            let mut file = archive.by_index(i).map_err(|e| e.to_string())?;
            let Some(rel_path) = file.enclosed_name().map(|p| p.to_path_buf()) else {
                continue;
            };
            if rel_path
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with(".dockpanel_sync") || n.starts_with(".dockpanel_pull"))
                .unwrap_or(false)
            {
                continue;
            }
            let target = stage_dir.join(&rel_path);
            if file.is_dir() {
                fs::create_dir_all(&target).map_err(|e| e.to_string())?;
            } else {
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                let mut out = fs::File::create(&target).map_err(|e| e.to_string())?;
                std::io::copy(&mut file, &mut out).map_err(|e| e.to_string())?;
                extracted += 1;
            }
        }
        Ok(extracted)
    })();

    let extracted = match extract_res {
        Ok(n) => n,
        Err(e) => {
            let _ = fs::remove_dir_all(&stage_dir);
            return Err(e);
        }
    };

    // Preserve local dev configs (wp-config.php, .env) before applying staged tree.
    let preserved_files: Vec<(std::path::PathBuf, Vec<u8>)> = ["wp-config.php", ".env"]
        .iter()
        .filter_map(|rel| {
            let p = site_dir.join(rel);
            if p.is_file() {
                fs::read(&p).ok().map(|bytes| (p, bytes))
            } else {
                None
            }
        })
        .collect();

    fn merge_stage_into(src: &Path, dst: &Path) -> Result<(), String> {
        fs::create_dir_all(dst).map_err(|e| e.to_string())?;
        for entry in fs::read_dir(src).map_err(|e| e.to_string())?.flatten() {
            let sp = entry.path();
            let dp = dst.join(entry.file_name());
            if sp.is_dir() {
                merge_stage_into(&sp, &dp)?;
            } else {
                if dp.exists() {
                    let _ = fs::remove_file(&dp);
                }
                if fs::rename(&sp, &dp).is_err() {
                    fs::copy(&sp, &dp).map_err(|e| e.to_string())?;
                }
            }
        }
        Ok(())
    }

    let merge_res = merge_stage_into(&stage_dir, site_dir);
    let _ = fs::remove_dir_all(&stage_dir);
    merge_res?;

    for (path, bytes) in preserved_files {
        let _ = fs::write(&path, bytes);
    }

    Ok(extracted)
}

pub async fn execute_pull(
    state: Arc<AppState>,
    site_id: &str,
    req: &SyncRequest,
) -> Result<SyncResponse, (u16, String)> {
    let site = state
        .get_site(site_id)
        .ok_or((404, "Site not found".to_string()))?;
    let local_domain = site.domain.clone();
    let site_dir = state.site_dir(&site);

    let preflight = check_preflight(
        &PreflightCheckRequest {
            remote_url: req.remote_url.clone(),
            api_token: req.api_token.clone(),
            remote_site_id: req.remote_site_id.clone(),
        },
        Some(&local_domain),
    )
    .await;

    if !preflight.success {
        return Err((400, format!("Preflight check failed: {}", preflight.message)));
    }

    let remote_site_id = req
        .remote_site_id
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or(preflight.remote_site_id.clone())
        .ok_or((
            400,
            "No matching remote site found on server for pull".to_string(),
        ))?;

    let remote_domain = preflight
        .remote_domain
        .clone()
        .unwrap_or_else(|| local_domain.replace(".test", ".com").replace(".local", ".com"));
    let sync_id = uuid::Uuid::new_v4().to_string();

    if req.dry_run {
        let mut progress = vec![SyncProgress {
            step: "preflight".into(),
            label: "Remote server preflight verified".into(),
            status: "done".into(),
            message: Some(format!("Matched remote site {} ({})", remote_domain, remote_site_id)),
        }];
        if req.sync_db {
            progress.push(SyncProgress {
                step: "db_preview".into(),
                label: "Database domain rewrite preview".into(),
                status: "done".into(),
                message: Some(format!("Would export remote DB and rewrite {} -> {}", remote_domain, local_domain)),
            });
        }
        if req.sync_files {
            progress.push(SyncProgress {
                step: "files_preview".into(),
                label: "File synchronization preview".into(),
                status: "done".into(),
                message: Some(format!("Would download archive from {} into {}", remote_domain, site_dir.display())),
            });
        }
        progress.push(SyncProgress {
            step: "complete".into(),
            label: "Dry run pull simulation completed".into(),
            status: "done".into(),
            message: Some("No local or remote data modified".into()),
        });
        return Ok(SyncResponse {
            sync_id,
            message: "Dry run pull sync simulation completed".to_string(),
            status: "dry_run_completed".to_string(),
            progress,
        });
    }

    let base_url = req.remote_url.trim().trim_end_matches('/');
    let token = req.api_token.trim();
    let client = build_http_client(180);

    let mut progress = vec![SyncProgress {
        step: "preflight".into(),
        label: "Verified remote server connection".into(),
        status: "done".into(),
        message: Some(format!("Connected to {} ({})", remote_domain, remote_site_id)),
    }];

    // Automatic local pre-sync rollback snapshot before mutating local DB or files
    let snap_sites_dir = state.get_default_sites_dir();
    let snap_site_dir = site_dir.clone();
    let snap_domain = local_domain.clone();
    let snap_mdb = state.get_mariadb_port();
    let snap_keep = state
        .get_settings()
        .get("backup_retention_count")
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(crate::backups::DEFAULT_BACKUP_RETENTION_COUNT);
    if let Ok(Ok((entry, _))) = tokio::task::spawn_blocking(move || {
        crate::backups::create_archive_for_sites_dir(
            &snap_sites_dir,
            &snap_site_dir,
            &snap_domain,
            snap_mdb,
            snap_keep,
        )
    })
    .await
    {
        progress.push(SyncProgress {
            step: "local_snapshot".into(),
            label: "Created local pre-sync rollback snapshot".into(),
            status: "done".into(),
            message: Some(entry.filename),
        });
    }

    let excluded_tables = effective_excluded_tables(req);

    if req.sync_db {
        let r_db_id = resolve_remote_database(&client, base_url, token, &remote_site_id, &remote_domain)
            .await
            .ok_or((
                400,
                format!("No remote database found for site '{}'", remote_domain),
            ))?;

        let export_res = client
            .post(format!("{base_url}/api/databases/{r_db_id}/export"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({ "exclude_tables": excluded_tables }))
            .send()
            .await
            .map_err(|e| (502, format!("Failed triggering remote DB export: {e}")))?;
        if !export_res.status().is_success() {
            return Err((
                502,
                format!("Remote DB export failed (HTTP {})", export_res.status()),
            ));
        }

        let dumps_res = client
            .get(format!("{base_url}/api/databases/{r_db_id}/dumps"))
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .await
            .map_err(|e| (502, format!("Failed listing remote DB dumps: {e}")))?;
        let dumps_json: serde_json::Value = dumps_res
            .json()
            .await
            .map_err(|e| (502, format!("Invalid remote dumps response: {e}")))?;
        let filename = dumps_json
            .as_array()
            .and_then(|arr| arr.first())
            .and_then(|item| item.get("filename").or_else(|| item.get("name")))
            .and_then(|v| v.as_str())
            .ok_or((502, "Remote DB export completed but no dump file was returned".to_string()))?
            .to_string();

        let dl_res = client
            .get(format!("{base_url}/api/databases/{r_db_id}/dumps/{filename}/download"))
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .await
            .map_err(|e| (502, format!("Failed downloading remote DB dump: {e}")))?;
        if !dl_res.status().is_success() {
            return Err((
                502,
                format!("Failed downloading remote DB dump (HTTP {})", dl_res.status()),
            ));
        }
        let raw_bytes = dl_res
            .bytes()
            .await
            .map_err(|e| (502, format!("Failed reading remote DB dump body: {e}")))?;
        let raw_sql = decode_maybe_gzip_sql(&raw_bytes).map_err(|e| (500, e))?;

        progress.push(SyncProgress {
            step: "db_pull".into(),
            label: "Downloaded remote database dump".into(),
            status: "done".into(),
            message: Some(format!("Fetched {} ({} bytes)", filename, raw_sql.len())),
        });

        let filtered_sql = filter_sql_excluded_tables(&raw_sql, &excluded_tables);
        let rewritten_sql = rewrite_domains(&filtered_sql, &remote_domain, &local_domain);
        progress.push(SyncProgress {
            step: "domain_rewrite".into(),
            label: "Rewrote URLs & serialized PHP metadata".into(),
            status: "done".into(),
            message: Some(format!("{} -> {}", remote_domain, local_domain)),
        });

        let mdb_port = state.get_mariadb_port();
        let local_db = find_local_mariadb_db_for_site(&site_dir, mdb_port);
        if let (Some(port), Some(db_name)) = (mdb_port, local_db) {
            let tmp_sql = std::env::temp_dir().join(format!("dp_pull_{}.sql", uuid::Uuid::new_v4()));
            let _sql_guard = TempFileGuard(tmp_sql.clone());
            fs::write(&tmp_sql, &rewritten_sql).map_err(|e| (500, e.to_string()))?;
            let tmp_sql_cl = tmp_sql.clone();
            let import_res = tokio::task::spawn_blocking(move || {
                crate::mariadb::import_mysql_dump(port, &db_name, &tmp_sql_cl)
            })
            .await
            .map_err(|e| (500, e.to_string()))?;
            import_res.map_err(|e| (500, format!("Local MariaDB import failed: {e}")))?;
            progress.push(SyncProgress {
                step: "db_restore".into(),
                label: "Imported rewritten SQL into local MariaDB".into(),
                status: "done".into(),
                message: None,
            });
        } else {
            let staged_path = site_dir.join(".dockpanel_pull_sync.sql");
            let _ = fs::create_dir_all(&site_dir);
            fs::write(&staged_path, &rewritten_sql).map_err(|e| (500, e.to_string()))?;
            progress.push(SyncProgress {
                step: "db_restore".into(),
                label: "Staged rewritten SQL dump locally".into(),
                status: "done".into(),
                message: Some(format!(
                    "No active local MariaDB database linked; saved to {}",
                    staged_path.display()
                )),
            });
        }
    }

    if req.sync_files {
        crate::cleanup::preflight_disk_space(&site_dir, 250 * 1024 * 1024, "Live Sync file pull")
            .map_err(|e| (507, e))?;

        let mut delta_sources: Option<Vec<String>> = None;
        if req.delta_mode {
            if let Some(remote_manifest) =
                fetch_remote_manifest(&client, base_url, token, &remote_site_id, req.exclude_uploads).await
            {
                let sd_cl = site_dir.clone();
                let ex_up = req.exclude_uploads;
                if let Ok(Ok(local_manifest)) =
                    tokio::task::spawn_blocking(move || compute_local_file_manifest(&sd_cl, ex_up)).await
                {
                    let diff = compute_manifest_diff(
                        &remote_manifest,
                        &local_manifest,
                        "pull",
                        &remote_domain,
                        local_manifest.len(),
                        remote_manifest.len(),
                        Vec::new(),
                    );
                    let mut changed = diff.files_to_add;
                    changed.extend(diff.files_to_update);
                    if changed.len() <= 2000 {
                        delta_sources = Some(changed);
                    }
                }
            }
        }

        if let Some(ref changed) = delta_sources {
            if changed.is_empty() {
                progress.push(SyncProgress {
                    step: "file_sync".into(),
                    label: "Files already in sync (delta check)".into(),
                    status: "done".into(),
                    message: Some("0 changed files — skipped download".into()),
                });
            }
        }

        let need_transfer = delta_sources.as_ref().map(|v| !v.is_empty()).unwrap_or(true);
        if need_transfer {
            let sources_payload: Vec<String> = delta_sources.clone().unwrap_or_else(|| vec![".".to_string()]);
            let temp_archive = ".dockpanel_sync_pull.zip";
            let comp_res = client
                .post(format!("{base_url}/api/sites/{remote_site_id}/files/compress"))
                .header("Authorization", format!("Bearer {token}"))
                .json(&serde_json::json!({
                    "sources": sources_payload,
                    "destination": temp_archive,
                    "format": "zip"
                }))
                .send()
                .await
                .map_err(|e| (502, format!("Failed compressing remote site files: {e}")))?;
            if !comp_res.status().is_success() {
                return Err((
                    502,
                    format!("Remote file compression failed (HTTP {})", comp_res.status()),
                ));
            }

            let mut dl_res = client
                .get(format!(
                    "{base_url}/api/sites/{remote_site_id}/files/download?path={temp_archive}"
                ))
                .header("Authorization", format!("Bearer {token}"))
                .send()
                .await
                .map_err(|e| (502, format!("Failed downloading remote files archive: {e}")))?;
            if !dl_res.status().is_success() {
                let _ = client
                    .delete(format!(
                        "{base_url}/api/sites/{remote_site_id}/files?path={temp_archive}"
                    ))
                    .header("Authorization", format!("Bearer {token}"))
                    .send()
                    .await;
                return Err((
                    502,
                    format!("Remote file archive download failed (HTTP {})", dl_res.status()),
                ));
            }

            // Stream downloaded archive chunk-by-chunk directly to disk (bounded memory + guaranteed cleanup).
            let tmp_zip = std::env::temp_dir().join(format!("dp_pull_{}.zip", uuid::Uuid::new_v4()));
            let _zip_guard = TempFileGuard(tmp_zip.clone());
            {
                let mut out_file = fs::File::create(&tmp_zip).map_err(|e| (500, e.to_string()))?;
                while let Some(chunk) = dl_res
                    .chunk()
                    .await
                    .map_err(|e| (502, format!("Failed reading remote archive stream: {e}")))?
                {
                    out_file.write_all(&chunk).map_err(|e| (500, e.to_string()))?;
                }
                out_file.flush().map_err(|e| (500, e.to_string()))?;
            }

            let _ = client
                .delete(format!(
                    "{base_url}/api/sites/{remote_site_id}/files?path={temp_archive}"
                ))
                .header("Authorization", format!("Bearer {token}"))
                .send()
                .await;

            let target_dir = site_dir.clone();
            let zip_for_extract = tmp_zip.clone();
            let extracted_res = tokio::task::spawn_blocking(move || {
                let res = extract_zip_file_staged(&zip_for_extract, &target_dir);
                let _ = fs::remove_file(&zip_for_extract);
                res
            })
            .await
            .map_err(|e| (500, e.to_string()))?;
            let extracted = extracted_res.map_err(|e| (500, e))?;

            let mode_tag = if delta_sources.is_some() { "delta" } else { "full" };
            progress.push(SyncProgress {
                step: "file_sync".into(),
                label: format!("Synchronized remote site files locally ({mode_tag})"),
                status: "done".into(),
                message: Some(format!("Extracted {} files into {}", extracted, site_dir.display())),
            });
        }
    }

    progress.push(SyncProgress {
        step: "complete".into(),
        label: "Pull sync completed successfully".into(),
        status: "done".into(),
        message: Some(format!("{} synchronized from {}", local_domain, remote_domain)),
    });

    state.record_event(
        "live_sync_pull",
        "sync",
        &local_domain,
        "Pulled from Live Server",
        &format!("Synced {} <- {}", local_domain, remote_domain),
        "success",
    );

    Ok(SyncResponse {
        sync_id,
        message: "Pull sync completed successfully".to_string(),
        status: "completed".to_string(),
        progress,
    })
}

pub async fn execute_push(
    state: Arc<AppState>,
    site_id: &str,
    req: &SyncRequest,
) -> Result<SyncResponse, (u16, String)> {
    let site = state
        .get_site(site_id)
        .ok_or((404, "Site not found".to_string()))?;
    let local_domain = site.domain.clone();
    let site_dir = state.site_dir(&site);

    let preflight = check_preflight(
        &PreflightCheckRequest {
            remote_url: req.remote_url.clone(),
            api_token: req.api_token.clone(),
            remote_site_id: req.remote_site_id.clone(),
        },
        Some(&local_domain),
    )
    .await;

    if !preflight.success {
        return Err((400, format!("Preflight check failed: {}", preflight.message)));
    }

    let remote_site_id = req
        .remote_site_id
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or(preflight.remote_site_id.clone())
        .ok_or((
            400,
            "Remote site ID could not be resolved for safety snapshot. Aborting push.".to_string(),
        ))?;

    let remote_domain = preflight
        .remote_domain
        .clone()
        .unwrap_or_else(|| local_domain.replace(".test", ".com").replace(".local", ".com"));
    let sync_id = uuid::Uuid::new_v4().to_string();

    if req.dry_run {
        let mut progress = vec![
            SyncProgress {
                step: "preflight".into(),
                label: "Remote server preflight verified".into(),
                status: "done".into(),
                message: Some(format!("Matched remote site {} ({})", remote_domain, remote_site_id)),
            },
            SyncProgress {
                step: "safety_snapshot".into(),
                label: "Remote safety snapshot check".into(),
                status: "done".into(),
                message: Some("Would create pre-flight remote backup before any overwrite".into()),
            },
        ];
        if req.sync_db {
            progress.push(SyncProgress {
                step: "db_preview".into(),
                label: "Database domain rewrite preview".into(),
                status: "done".into(),
                message: Some(format!("Would rewrite {} -> {} and import remotely", local_domain, remote_domain)),
            });
        }
        if req.sync_files {
            progress.push(SyncProgress {
                step: "files_preview".into(),
                label: "File push preview".into(),
                status: "done".into(),
                message: Some(format!("Would package {} and extract remotely (preserving remote wp-config.php)", site_dir.display())),
            });
        }
        progress.push(SyncProgress {
            step: "complete".into(),
            label: "Dry run push simulation completed".into(),
            status: "done".into(),
            message: Some("No changes were made to remote server".into()),
        });
        return Ok(SyncResponse {
            sync_id,
            message: "Dry run push sync simulation completed".to_string(),
            status: "dry_run_completed".to_string(),
            progress,
        });
    }

    let base_url = req.remote_url.trim().trim_end_matches('/');
    let token = req.api_token.trim();
    let client = build_http_client(180);

    // 1. Mandatory pre-flight safety snapshot on remote server before overwriting anything
    let backup_res = client
        .post(format!("{base_url}/api/sites/{remote_site_id}/backups"))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .await
        .map_err(|e| {
            (
                502,
                format!("Failed creating remote pre-flight safety snapshot: {e}"),
            )
        })?;
    if !backup_res.status().is_success() {
        return Err((
            502,
            format!(
                "Remote safety snapshot failed (HTTP {}). Aborting push to prevent data loss.",
                backup_res.status()
            ),
        ));
    }

    let mut progress = vec![
        SyncProgress {
            step: "preflight".into(),
            label: "Verified remote server connection".into(),
            status: "done".into(),
            message: Some(format!("Connected to {}", remote_domain)),
        },
        SyncProgress {
            step: "safety_snapshot".into(),
            label: "Created remote pre-flight safety snapshot".into(),
            status: "done".into(),
            message: Some(format!("Snapshot created for remote site {}", remote_site_id)),
        },
    ];

    if req.sync_db {
        let mdb_port = state.get_mariadb_port();
        let local_db_name = find_local_mariadb_db_for_site(&site_dir, mdb_port);
        let local_sql = if let (Some(port), Some(db_name)) = (mdb_port, local_db_name) {
            let tmp_sql = std::env::temp_dir().join(format!("dp_push_{}.sql", uuid::Uuid::new_v4()));
            let _sql_guard = TempFileGuard(tmp_sql.clone());
            let out_path = tmp_sql.clone();
            let export_res = tokio::task::spawn_blocking(move || {
                crate::mariadb::export_mysql_dump(port, &db_name, &out_path)
            })
            .await
            .map_err(|e| (500, e.to_string()))?;
            export_res.map_err(|e| (500, format!("Local MariaDB export failed: {e}")))?;
            fs::read_to_string(&tmp_sql).map_err(|e| (500, e.to_string()))?
        } else if let Some(sqlite_path) = find_local_sqlite_db_for_site(&site_dir) {
            let sql_res = tokio::task::spawn_blocking(move || export_sqlite_as_mysql_sql(&sqlite_path))
                .await
                .map_err(|e| (500, e.to_string()))?;
            sql_res.map_err(|e| (500, e))?
        } else {
            return Err((
                400,
                "No local MariaDB or SQLite database found for this site to push. Uncheck 'Sync Database' to push files only."
                    .to_string(),
            ));
        };

        let excluded_tables = effective_excluded_tables(req);
        let filtered_sql = filter_sql_excluded_tables(&local_sql, &excluded_tables);
        let rewritten_sql = rewrite_domains(&filtered_sql, &local_domain, &remote_domain);
        progress.push(SyncProgress {
            step: "domain_rewrite".into(),
            label: "Rewrote URLs & serialized PHP metadata".into(),
            status: "done".into(),
            message: Some(if excluded_tables.is_empty() {
                format!("{} -> {}", local_domain, remote_domain)
            } else {
                format!(
                    "{} -> {} (protected {} live table(s))",
                    local_domain,
                    remote_domain,
                    excluded_tables.len()
                )
            }),
        });

        let r_db_id = resolve_remote_database(&client, base_url, token, &remote_site_id, &remote_domain)
            .await
            .ok_or((
                400,
                format!("No remote database found for site '{}'", remote_domain),
            ))?;

        let upload_res = client
            .post(format!("{base_url}/api/databases/{r_db_id}/upload-dump"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({
                "filename": "dockpanel_live_sync.sql",
                "content": B64.encode(rewritten_sql.as_bytes()),
                "auto_import": true,
            }))
            .send()
            .await
            .map_err(|e| (502, format!("Failed uploading database dump to remote server: {e}")))?;

        if !upload_res.status().is_success() {
            let err_text = upload_res.text().await.unwrap_or_default();
            return Err((502, format!("Remote database import failed: {err_text}")));
        }

        progress.push(SyncProgress {
            step: "db_restore".into(),
            label: "Uploaded & imported database to remote server".into(),
            status: "done".into(),
            message: Some(format!("Imported into remote database {}", r_db_id)),
        });
    }

    if req.sync_files {
        let mut delta_paths: Option<Vec<String>> = None;
        if req.delta_mode {
            if let Some(remote_manifest) =
                fetch_remote_manifest(&client, base_url, token, &remote_site_id, req.exclude_uploads).await
            {
                let sd_cl = site_dir.clone();
                let ex_up = req.exclude_uploads;
                if let Ok(Ok(local_manifest)) =
                    tokio::task::spawn_blocking(move || compute_local_file_manifest(&sd_cl, ex_up)).await
                {
                    let diff = compute_manifest_diff(
                        &local_manifest,
                        &remote_manifest,
                        "push",
                        &remote_domain,
                        local_manifest.len(),
                        remote_manifest.len(),
                        Vec::new(),
                    );
                    let mut changed = diff.files_to_add;
                    changed.extend(diff.files_to_update);
                    delta_paths = Some(changed);
                }
            }
        }

        if let Some(ref paths) = delta_paths {
            if paths.is_empty() {
                progress.push(SyncProgress {
                    step: "file_sync".into(),
                    label: "Remote files already up to date (delta check)".into(),
                    status: "done".into(),
                    message: Some("0 changed files — skipped upload".into()),
                });
            }
        }

        let need_upload = delta_paths.as_ref().map(|v| !v.is_empty()).unwrap_or(true);
        if need_upload {
            let src_dir = site_dir.clone();
            let tmp_zip = std::env::temp_dir().join(format!("dp_push_{}.zip", uuid::Uuid::new_v4()));
            let _zip_guard = TempFileGuard(tmp_zip.clone());
            let zip_out = tmp_zip.clone();
            let ex_up = req.exclude_uploads;
            let delta_cl = delta_paths.clone();
            let zip_size = tokio::task::spawn_blocking(move || {
                if let Some(paths) = delta_cl {
                    collect_delta_zip_to_file(&src_dir, &paths, &zip_out)
                } else {
                    collect_zip_to_file_ex(&src_dir, &zip_out, true, ex_up)
                }
            })
            .await
            .map_err(|e| (500, e.to_string()))?
            .map_err(|e| (500, e))?;

            let zip_bytes = fs::read(&tmp_zip).map_err(|e| (500, e.to_string()))?;
            drop(_zip_guard);

            let temp_archive = ".dockpanel_sync_push.zip";
            let upload_res = client
                .post(format!("{base_url}/api/sites/{remote_site_id}/files/upload"))
                .header("Authorization", format!("Bearer {token}"))
                .json(&serde_json::json!({
                    "path": ".",
                    "filename": temp_archive,
                    "content": B64.encode(&zip_bytes),
                }))
                .send()
                .await
                .map_err(|e| (502, format!("Failed uploading site archive: {e}")))?;

            if !upload_res.status().is_success() {
                let err_text = upload_res.text().await.unwrap_or_default();
                return Err((502, format!("Remote file upload failed: {err_text}")));
            }

            let extract_res = client
                .post(format!("{base_url}/api/sites/{remote_site_id}/files/extract"))
                .header("Authorization", format!("Bearer {token}"))
                .json(&serde_json::json!({
                    "archive": temp_archive,
                    "destination": "."
                }))
                .send()
                .await
                .map_err(|e| (502, format!("Failed extracting remote site archive: {e}")))?;

            let _ = client
                .delete(format!(
                    "{base_url}/api/sites/{remote_site_id}/files?path={temp_archive}"
                ))
                .header("Authorization", format!("Bearer {token}"))
                .send()
                .await;

            if !extract_res.status().is_success() {
                return Err((
                    502,
                    format!("Remote file extraction failed (HTTP {})", extract_res.status()),
                ));
            }

            let mode_label = match &delta_paths {
                Some(p) => format!("delta: {} file(s), {} bytes", p.len(), zip_size),
                None => format!("full archive: {} bytes", zip_size),
            };
            progress.push(SyncProgress {
                step: "file_sync".into(),
                label: "Pushed & extracted site files remotely".into(),
                status: "done".into(),
                message: Some(format!("Uploaded {} to {}", mode_label, remote_domain)),
            });
        }
    }

    progress.push(SyncProgress {
        step: "complete".into(),
        label: "Push sync completed successfully".into(),
        status: "done".into(),
        message: Some(format!("{} pushed to {}", local_domain, remote_domain)),
    });

    state.record_event(
        "live_sync_push",
        "sync",
        &local_domain,
        "Pushed to Live Server",
        &format!("Synced {} -> {}", local_domain, remote_domain),
        "success",
    );

    Ok(SyncResponse {
        sync_id,
        message: "Push sync completed successfully".to_string(),
        status: "completed".to_string(),
        progress,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{routing::{get, post}, Json, Router};
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn test_rewrite_domains_serialized_and_plain() {
        let sql = concat!(
            "INSERT INTO wp_options VALUES (1, 'siteurl', 'https://mysite.test');\n",
            "INSERT INTO wp_options VALUES (2, 'theme', 'a:1:{s:3:\"url\";s:19:\"https://mysite.test\";}');\n",
            "INSERT INTO wp_options VALUES (3, 'esc', 'a:1:{s:3:\\\"url\\\";s:19:\\\"https://mysite.test\\\";}');"
        );
        let out = rewrite_domains(sql, "https://mysite.test", "https://production.example.com");
        assert!(out.contains("'https://production.example.com'"));
        assert!(out.contains("s:30:\"https://production.example.com\""));
        assert!(out.contains("s:30:\\\"https://production.example.com\\\""));
    }

    #[test]
    fn test_rewrite_domains_no_double_replace_on_subdomain() {
        let sql = "s:19:\"https://example.com\";";
        let out = rewrite_domains(sql, "https://example.com", "https://sub.example.com");
        assert_eq!(out, "s:23:\"https://sub.example.com\";");
    }

    #[test]
    fn test_rewrite_domains_bytes_preserves_non_utf8_binary_keys() {
        let mut raw_sql = Vec::new();
        raw_sql.extend_from_slice(
            b"INSERT INTO `wp_options` VALUES (1, 'siteurl', 'https://test.onlinevignette.com');\n",
        );
        raw_sql.extend_from_slice(
            b"INSERT INTO `wp_options` VALUES (2, 'ser', 's:31:\"https://test.onlinevignette.com\";');\n",
        );
        // Two distinct BINARY(16) primary keys containing invalid UTF-8 bytes that from_utf8_lossy would collapse
        let row1 = b"INSERT INTO `wp_wfblocks7` VALUES ('f\x80\xd5\xb6*<\xfe\xd9\xb3z\x91');\n";
        let row2 = b"INSERT INTO `wp_wfblocks7` VALUES ('f\x81\xd5\xb6*<\xff\xd9\xb3z\x92');\n";
        raw_sql.extend_from_slice(row1);
        raw_sql.extend_from_slice(row2);

        let (out, count): (Vec<u8>, usize) = rewrite_domains_bytes_with_progress(
            &raw_sql,
            "https://test.onlinevignette.com",
            "https://local.test",
            |_, _, _| {},
        );
        assert!(count >= 2);
        assert!(out.windows(b"'https://local.test'".len()).any(|w| w == b"'https://local.test'"));
        assert!(out.windows(b"s:18:\"https://local.test\"".len()).any(|w| w == b"s:18:\"https://local.test\""));
        // Exact binary keys preserved without U+FFFD (\xEF\xBF\xBD) replacement
        assert!(!out.windows(3).any(|w| w == b"\xef\xbf\xbd"));
        assert!(out.windows(row1.len()).any(|w| w == row1));
        assert!(out.windows(row2.len()).any(|w| w == row2));
    }

    #[tokio::test]
    async fn test_preflight_and_push_safety_snapshot_enforcement() {
        let snapshot_called = Arc::new(AtomicBool::new(false));
        let fail_snapshot = Arc::new(AtomicBool::new(true));

        let snap_flag = snapshot_called.clone();
        let fail_flag = fail_snapshot.clone();

        let app = Router::new()
            .route(
                "/api/auth/me",
                get(|| async { Json(serde_json::json!({ "id": "u1", "role": "admin" })) }),
            )
            .route(
                "/api/sites",
                get(|| async {
                    Json(serde_json::json!([
                        { "id": "remote-1", "domain": "mysite.com" }
                    ]))
                }),
            )
            .route(
                "/api/sites/{id}/backups",
                post(move || {
                    let sf = snap_flag.clone();
                    let ff = fail_flag.clone();
                    async move {
                        sf.store(true, Ordering::SeqCst);
                        if ff.load(Ordering::SeqCst) {
                            (axum::http::StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({"error": "snap fail"})))
                        } else {
                            (axum::http::StatusCode::OK, Json(serde_json::json!({"ok": true})))
                        }
                    }
                }),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let base_url = format!("http://127.0.0.1:{}", addr.port());
        let pre = check_preflight(
            &PreflightCheckRequest {
                remote_url: base_url.clone(),
                api_token: "dp_pat_test".into(),
                remote_site_id: None,
            },
            Some("mysite.test"),
        )
        .await;
        assert!(pre.success);
        assert!(pre.remote_site_found);
        assert_eq!(pre.remote_domain.as_deref(), Some("mysite.com"));
        assert_eq!(pre.remote_site_id.as_deref(), Some("remote-1"));

        let tmp = std::env::temp_dir().join(format!("dp_sync_test_{}", uuid::Uuid::new_v4()));
        let state = Arc::new(AppState::new_with_dirs(tmp.join("cfg"), tmp.join("sites")));
        let created = state
            .create_site("mysite.test", Some("8.2"))
            .unwrap();

        // Push MUST abort when remote safety snapshot fails
        let push_err = execute_push(
            state.clone(),
            &created.id,
            &SyncRequest {
                remote_url: base_url.clone(),
                api_token: "dp_pat_test".into(),
                sync_files: false,
                sync_db: false,
                dry_run: false,
                remote_site_id: None,
                ..Default::default()
            },
        )
        .await;
        assert!(snapshot_called.load(Ordering::SeqCst));
        assert!(push_err.is_err());

        // Dry run pull & push succeed without modifying local/remote state
        let dry_pull = execute_pull(
            state.clone(),
            &created.id,
            &SyncRequest {
                remote_url: base_url.clone(),
                api_token: "dp_pat_test".into(),
                sync_files: true,
                sync_db: true,
                dry_run: true,
                remote_site_id: None,
                ..Default::default()
            },
        )
        .await
        .expect("dry run pull should succeed");
        assert_eq!(dry_pull.status, "dry_run_completed");

        fail_snapshot.store(false, Ordering::SeqCst);
        let dry_push = execute_push(
            state,
            &created.id,
            &SyncRequest {
                remote_url: base_url,
                api_token: "dp_pat_test".into(),
                sync_files: true,
                sync_db: true,
                dry_run: true,
                remote_site_id: None,
                ..Default::default()
            },
        )
        .await
        .expect("dry run push should succeed");
        assert_eq!(dry_push.status, "dry_run_completed");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn test_pull_and_push_files_roundtrip_preserves_wp_config() {
        let uploaded_zip_b64: Arc<std::sync::Mutex<Option<String>>> =
            Arc::new(std::sync::Mutex::new(None));
        let extracted = Arc::new(AtomicBool::new(false));

        // Build remote zip containing index.php + remote wp-config.php
        let remote_zip = {
            let buf = Vec::new();
            let mut w = zip::ZipWriter::new(Cursor::new(buf));
            let opts = SimpleFileOptions::default();
            w.start_file("index.php", opts).unwrap();
            w.write_all(b"<?php echo 'from remote';").unwrap();
            w.start_file("wp-config.php", opts).unwrap();
            w.write_all(b"<?php // REMOTE_PROD_CREDS").unwrap();
            w.finish().unwrap().into_inner()
        };

        let remote_zip_dl = remote_zip.clone();
        let up_store = uploaded_zip_b64.clone();
        let ext_flag = extracted.clone();

        let app = Router::new()
            .route(
                "/api/auth/me",
                get(|| async { Json(serde_json::json!({ "id": "u1", "role": "admin" })) }),
            )
            .route(
                "/api/sites",
                get(|| async {
                    Json(serde_json::json!([
                        { "id": "remote-1", "domain": "mysite.com" }
                    ]))
                }),
            )
            .route(
                "/api/sites/{id}/backups",
                post(|| async { Json(serde_json::json!({"ok": true})) }),
            )
            .route(
                "/api/sites/{id}/files/compress",
                post(|| async { Json(serde_json::json!({"ok": true})) }),
            )
            .route(
                "/api/sites/{id}/files/download",
                get(move || {
                    let bytes = remote_zip_dl.clone();
                    async move { bytes }
                }),
            )
            .route(
                "/api/sites/{id}/files",
                axum::routing::delete(|| async { Json(serde_json::json!({"ok": true})) }),
            )
            .route(
                "/api/sites/{id}/files/upload",
                post(move |Json(body): Json<serde_json::Value>| {
                    let store = up_store.clone();
                    async move {
                        if let Some(c) = body.get("content").and_then(|v| v.as_str()) {
                            *store.lock().unwrap() = Some(c.to_string());
                        }
                        Json(serde_json::json!({"ok": true}))
                    }
                }),
            )
            .route(
                "/api/sites/{id}/files/extract",
                post(move || {
                    let flag = ext_flag.clone();
                    async move {
                        flag.store(true, Ordering::SeqCst);
                        Json(serde_json::json!({"ok": true}))
                    }
                }),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let tmp = std::env::temp_dir().join(format!("dp_sync_rt_{}", uuid::Uuid::new_v4()));
        let state = Arc::new(AppState::new_with_dirs(tmp.join("cfg"), tmp.join("sites")));
        let created = state.create_site("mysite.test", Some("8.2")).unwrap();
        let site_dir = state.site_dir(&created);
        fs::write(site_dir.join("wp-config.php"), "<?php // LOCAL_DEV_CREDS").unwrap();

        let base_url = format!("http://127.0.0.1:{}", addr.port());
        let pull_res = execute_pull(
            state.clone(),
            &created.id,
            &SyncRequest {
                remote_url: base_url.clone(),
                api_token: "dp_pat_test".into(),
                sync_files: true,
                sync_db: false,
                dry_run: false,
                remote_site_id: None,
                ..Default::default()
            },
        )
        .await
        .expect("pull should succeed");
        assert_eq!(pull_res.status, "completed");
        assert_eq!(
            fs::read_to_string(site_dir.join("index.php")).unwrap(),
            "<?php echo 'from remote';"
        );
        // Local wp-config.php MUST be preserved on pull
        assert_eq!(
            fs::read_to_string(site_dir.join("wp-config.php")).unwrap(),
            "<?php // LOCAL_DEV_CREDS"
        );

        let push_res = execute_push(
            state,
            &created.id,
            &SyncRequest {
                remote_url: base_url,
                api_token: "dp_pat_test".into(),
                sync_files: true,
                sync_db: false,
                dry_run: false,
                remote_site_id: None,
                ..Default::default()
            },
        )
        .await
        .expect("push should succeed");
        assert_eq!(push_res.status, "completed");
        assert!(extracted.load(Ordering::SeqCst));

        // Verify pushed archive omitted local wp-config.php and included index.php
        let pushed_b64 = uploaded_zip_b64.lock().unwrap().clone().unwrap();
        let pushed_bytes = B64.decode(pushed_b64).unwrap();
        let archive = zip::ZipArchive::new(Cursor::new(pushed_bytes)).unwrap();
        let names: Vec<String> = archive.file_names().map(String::from).collect();
        assert!(names.iter().any(|n| n == "index.php"));
        assert!(!names.iter().any(|n| n == "wp-config.php"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_build_clone_domain_pairs_rewrites_scheme_json_and_serialized_php() {
        let pairs = build_clone_domain_pairs("parent.local", false, "clone-parent.local", true);
        let sample = br#"INSERT INTO `wp_options` VALUES (1,'home','http://parent.local'),(2,'meta','https:\/\/parent.local\/img.png'),(3,'ser','a:1:{s:3:"url";s:19:"http://parent.local";}');"#;
        let mut out = Vec::new();
        let count = rewrite_domains_pairs_stream(
            std::io::BufReader::new(std::io::Cursor::new(&sample[..])),
            &mut out,
            sample.len() as u64,
            &pairs,
            |_, _, _| {},
        )
        .unwrap();
        assert!(count >= 3);
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("'https://clone-parent.local'"));
        assert!(text.contains(r"https:\/\/clone-parent.local\/img.png"));
        // "https://clone-parent.local" is 26 chars (updated from s:19:"http://parent.local")
        assert!(text.contains(r#"s:26:"https://clone-parent.local";"#));
    }

    #[test]
    fn test_milestone3_push_exclusions_and_staged_pull_safety() {
        let root = Path::new("/site");
        let check = |rel: &str, skip_wp_cfg: bool, has_sqlite: bool| {
            let p = root.join(rel);
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            should_exclude_from_push(root, &p, rel, name, skip_wp_cfg, has_sqlite)
        };
        // 1. Push exclusions block dev artifacts, secrets, caches, SQLite DBs & root wp-config
        assert!(check(".git", true, true));
        assert!(check("node_modules", true, true));
        assert!(check(".env", true, true));
        assert!(check("wp-content/cache/page.html", true, true));
        assert!(check("storage/logs/laravel.log", true, true));
        assert!(check("wp-content/database/.ht.sqlite", true, true));
        assert!(check("database/database.sqlite-wal", true, true));
        assert!(check("wp-config.php", true, true));
        assert!(check("wp-content/db.php", true, true));
        assert!(!check("wp-content/db.php", true, false));
        assert!(!check("wp-content/themes/custom/functions.php", true, true));

        // 2. Staged pull leaves existing site untouched when archive is corrupt
        let tmp = std::env::temp_dir().join(format!("dockpanel_staged_{}", uuid::Uuid::new_v4()));
        let site_dir = tmp.join("site");
        fs::create_dir_all(&site_dir).unwrap();
        fs::write(site_dir.join("index.php"), "original").unwrap();
        let bad_zip = tmp.join("corrupt.zip");
        fs::write(&bad_zip, b"not a valid zip archive").unwrap();

        assert!(extract_zip_file_staged(&bad_zip, &site_dir).is_err());
        assert_eq!(fs::read_to_string(site_dir.join("index.php")).unwrap(), "original");
        // Verify no leftover staging directories remain
        let leftover = fs::read_dir(&tmp)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with(".dockpanel_pull_stage_"));
        assert!(!leftover, "staging directory must be cleaned up on error");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_manifest_diff_and_woocommerce_sql_table_filter() {
        let mut local = std::collections::HashMap::new();
        local.insert("index.php".into(), ManifestFileEntry { size: 100, mtime: 10, sha256: "aaa".into() });
        local.insert("theme.css".into(), ManifestFileEntry { size: 250, mtime: 20, sha256: "bbb-new".into() });
        local.insert("new.js".into(), ManifestFileEntry { size: 50, mtime: 30, sha256: "ccc".into() });

        let mut remote = std::collections::HashMap::new();
        remote.insert("index.php".into(), ManifestFileEntry { size: 100, mtime: 10, sha256: "aaa".into() });
        remote.insert("theme.css".into(), ManifestFileEntry { size: 240, mtime: 15, sha256: "bbb-old".into() });
        remote.insert("stale.php".into(), ManifestFileEntry { size: 80, mtime: 5, sha256: "ddd".into() });

        let diff = compute_manifest_diff(&local, &remote, "push", "shop.com", 3, 3, vec!["wp_wc_orders".into()]);
        assert_eq!(diff.files_to_add, vec!["new.js"]);
        assert_eq!(diff.files_to_update, vec!["theme.css"]);
        assert_eq!(diff.files_to_delete, vec!["stale.php"]);
        assert_eq!(diff.bytes_to_transfer, 300);

        let sql = concat!(
            "DROP TABLE IF EXISTS `wp_posts`;\n",
            "CREATE TABLE `wp_posts` (id INT);\n",
            "INSERT INTO `wp_posts` VALUES (1);\n",
            "DROP TABLE IF EXISTS `wp_wc_orders`;\n",
            "CREATE TABLE `wp_wc_orders` (\n  id BIGINT\n);\n",
            "LOCK TABLES `wp_wc_orders` WRITE;\n",
            "INSERT INTO `wp_wc_orders` VALUES (99);\n",
            "UNLOCK TABLES;\n",
            "INSERT INTO `wp_options` VALUES (1, 'home', 'https://shop.com');\n"
        );
        let req = SyncRequest {
            woocommerce_safe: true,
            ..Default::default()
        };
        let excluded = effective_excluded_tables(&req);
        assert!(excluded.iter().any(|t| t == "wp_wc_orders"));
        let filtered = filter_sql_excluded_tables(sql, &excluded);
        assert!(filtered.contains("wp_posts"));
        assert!(filtered.contains("wp_options"));
        assert!(!filtered.contains("wp_wc_orders"));
    }
}

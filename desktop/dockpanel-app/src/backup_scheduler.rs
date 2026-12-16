use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::Path;

use crate::state::AppState;

const S3_SETTING_PREFIX: &str = "s3_backup_";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct S3BackupConfig {
    pub enabled: bool,
    pub auto_upload: bool,
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    pub prefix: String,
    pub access_key_id: String,
    /// Masked on GET responses; encrypted via Windows DPAPI when persisted.
    #[serde(default)]
    pub secret_access_key: String,
    #[serde(default)]
    pub has_secret: bool,
}

/// RFC 2104 HMAC-SHA256 implemented directly over `sha2::Sha256` (zero extra crates).
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    const BLOCK_SIZE: usize = 64;
    let mut k_block = [0u8; BLOCK_SIZE];
    if key.len() > BLOCK_SIZE {
        let hashed = Sha256::digest(key);
        k_block[..32].copy_from_slice(&hashed);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }

    let mut ipad = [0x36u8; BLOCK_SIZE];
    let mut opad = [0x5cu8; BLOCK_SIZE];
    for i in 0..BLOCK_SIZE {
        ipad[i] ^= k_block[i];
        opad[i] ^= k_block[i];
    }

    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    outer.finalize().into()
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

/// Encrypts a secret string for local storage using Windows DPAPI (`CryptProtectData`),
/// prefixed with `dpapi:`. Falls back cleanly on non-Windows targets.
pub fn protect_secret(plain: &str) -> Result<String, String> {
    if plain.is_empty() {
        return Ok(String::new());
    }
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        #[repr(C)]
        struct DataBlob {
            cb_data: u32,
            pb_data: *mut u8,
        }
        #[link(name = "crypt32")]
        extern "system" {
            fn CryptProtectData(
                p_data_in: *const DataBlob,
                sz_data_descr: *const u16,
                p_optional_entropy: *const DataBlob,
                pv_reserved: *mut c_void,
                p_prompt_struct: *const c_void,
                dw_flags: u32,
                p_data_out: *mut DataBlob,
            ) -> i32;
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn LocalFree(h_mem: *mut c_void) -> *mut c_void;
        }

        let mut in_bytes = plain.as_bytes().to_vec();
        let blob_in = DataBlob {
            cb_data: in_bytes.len() as u32,
            pb_data: in_bytes.as_mut_ptr(),
        };
        let mut blob_out = DataBlob {
            cb_data: 0,
            pb_data: std::ptr::null_mut(),
        };
        const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;
        let ok = unsafe {
            CryptProtectData(
                &blob_in,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut blob_out,
            )
        };
        if ok == 0 || blob_out.pb_data.is_null() {
            return Err("Windows DPAPI CryptProtectData failed".to_string());
        }
        let protected = unsafe {
            let slice = std::slice::from_raw_parts(blob_out.pb_data, blob_out.cb_data as usize);
            let out = format!("dpapi:{}", B64.encode(slice));
            LocalFree(blob_out.pb_data as *mut c_void);
            out
        };
        Ok(protected)
    }
    #[cfg(not(windows))]
    {
        Ok(format!("plain:{}", B64.encode(plain.as_bytes())))
    }
}

/// Decrypts a secret stored via `protect_secret`.
pub fn unprotect_secret(stored: &str) -> Result<String, String> {
    let trimmed = stored.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if let Some(b64) = trimmed.strip_prefix("plain:") {
        let bytes = B64.decode(b64).map_err(|e| format!("Invalid encoded secret: {e}"))?;
        return String::from_utf8(bytes).map_err(|e| e.to_string());
    }
    if let Some(b64) = trimmed.strip_prefix("dpapi:") {
        #[cfg(windows)]
        {
            use std::ffi::c_void;
            #[repr(C)]
            struct DataBlob {
                cb_data: u32,
                pb_data: *mut u8,
            }
            #[link(name = "crypt32")]
            extern "system" {
                fn CryptUnprotectData(
                    p_data_in: *const DataBlob,
                    ppsz_data_descr: *mut *mut u16,
                    p_optional_entropy: *const DataBlob,
                    pv_reserved: *mut c_void,
                    p_prompt_struct: *const c_void,
                    dw_flags: u32,
                    p_data_out: *mut DataBlob,
                ) -> i32;
            }
            #[link(name = "kernel32")]
            extern "system" {
                fn LocalFree(h_mem: *mut c_void) -> *mut c_void;
            }
            let mut enc = B64
                .decode(b64)
                .map_err(|e| format!("Invalid DPAPI base64 payload: {e}"))?;
            let blob_in = DataBlob {
                cb_data: enc.len() as u32,
                pb_data: enc.as_mut_ptr(),
            };
            let mut blob_out = DataBlob {
                cb_data: 0,
                pb_data: std::ptr::null_mut(),
            };
            const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;
            let ok = unsafe {
                CryptUnprotectData(
                    &blob_in,
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut blob_out,
                )
            };
            if ok == 0 || blob_out.pb_data.is_null() {
                return Err("Windows DPAPI CryptUnprotectData failed".to_string());
            }
            let plain = unsafe {
                let slice = std::slice::from_raw_parts(blob_out.pb_data, blob_out.cb_data as usize);
                let s = String::from_utf8(slice.to_vec()).map_err(|e| e.to_string());
                LocalFree(blob_out.pb_data as *mut c_void);
                s
            }?;
            return Ok(plain);
        }
        #[cfg(not(windows))]
        {
            let _ = b64;
            return Err("DPAPI-protected secrets can only be decrypted on Windows".to_string());
        }
    }
    Ok(trimmed.to_string())
}

pub fn load_s3_config(state: &AppState, include_secret: bool) -> S3BackupConfig {
    let s = state.get_settings();
    let get = |k: &str| {
        s.get(&format!("{S3_SETTING_PREFIX}{k}"))
            .cloned()
            .unwrap_or_default()
    };
    let raw_secret = get("secret_access_key");
    let has_secret = !raw_secret.trim().is_empty();
    let secret_access_key = if include_secret && has_secret {
        unprotect_secret(&raw_secret).unwrap_or_default()
    } else {
        String::new()
    };
    S3BackupConfig {
        enabled: get("enabled").eq_ignore_ascii_case("true"),
        auto_upload: get("auto_upload").eq_ignore_ascii_case("true"),
        endpoint: get("endpoint"),
        region: {
            let r = get("region");
            if r.trim().is_empty() { "auto".to_string() } else { r }
        },
        bucket: get("bucket"),
        prefix: get("prefix"),
        access_key_id: get("access_key_id"),
        secret_access_key,
        has_secret,
    }
}

pub fn save_s3_config(state: &AppState, cfg: &S3BackupConfig) -> Result<S3BackupConfig, String> {
    let mut updates = HashMap::new();
    updates.insert(
        format!("{S3_SETTING_PREFIX}enabled"),
        if cfg.enabled { "true" } else { "false" }.to_string(),
    );
    updates.insert(
        format!("{S3_SETTING_PREFIX}auto_upload"),
        if cfg.auto_upload { "true" } else { "false" }.to_string(),
    );
    updates.insert(format!("{S3_SETTING_PREFIX}endpoint"), cfg.endpoint.trim().to_string());
    updates.insert(
        format!("{S3_SETTING_PREFIX}region"),
        if cfg.region.trim().is_empty() {
            "auto".to_string()
        } else {
            cfg.region.trim().to_string()
        },
    );
    updates.insert(format!("{S3_SETTING_PREFIX}bucket"), cfg.bucket.trim().to_string());
    updates.insert(format!("{S3_SETTING_PREFIX}prefix"), cfg.prefix.trim().to_string());
    updates.insert(
        format!("{S3_SETTING_PREFIX}access_key_id"),
        cfg.access_key_id.trim().to_string(),
    );
    if !cfg.secret_access_key.trim().is_empty() {
        let protected = protect_secret(cfg.secret_access_key.trim())?;
        updates.insert(format!("{S3_SETTING_PREFIX}secret_access_key"), protected);
    }
    state.update_settings(updates);
    Ok(load_s3_config(state, false))
}

fn uri_encode_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

/// Computes AWS Signature Version 4 headers (`Authorization`, `x-amz-date`, `x-amz-content-sha256`, `host`).
pub fn build_sigv4_headers(
    method: &str,
    endpoint: &str,
    canonical_uri: &str,
    region: &str,
    access_key: &str,
    secret_key: &str,
    payload_sha256: &str,
    amz_date: &str,
) -> Result<(String, Vec<(String, String)>), String> {
    let clean_ep = endpoint.trim().trim_end_matches('/');
    if !clean_ep.starts_with("https://") && !clean_ep.starts_with("http://") {
        return Err("S3 endpoint must start with https:// or http://".to_string());
    }
    let host = clean_ep
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap_or("")
        .to_string();
    if host.is_empty() {
        return Err("Invalid S3 endpoint URL".to_string());
    }
    let date_stamp = &amz_date[..8];
    let encoded_uri = uri_encode_path(canonical_uri);
    let canonical_headers = format!(
        "host:{host}\nx-amz-content-sha256:{payload_sha256}\nx-amz-date:{amz_date}\n"
    );
    let signed_headers = "host;x-amz-content-sha256;x-amz-date";
    let canonical_request = format!(
        "{method}\n{encoded_uri}\n\n{canonical_headers}\n{signed_headers}\n{payload_sha256}"
    );
    let credential_scope = format!("{date_stamp}/{region}/s3/aws4_request");
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{credential_scope}\n{}",
        sha256_hex(canonical_request.as_bytes())
    );

    let k_date = hmac_sha256(format!("AWS4{secret_key}").as_bytes(), date_stamp.as_bytes());
    let k_region = hmac_sha256(&k_date, region.as_bytes());
    let k_service = hmac_sha256(&k_region, b"s3");
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let signature = hex::encode(hmac_sha256(&k_signing, string_to_sign.as_bytes()));

    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential={access_key}/{credential_scope}, SignedHeaders={signed_headers}, Signature={signature}"
    );
    let url = format!("{clean_ep}{encoded_uri}");
    let headers = vec![
        ("Authorization".to_string(), authorization),
        ("x-amz-date".to_string(), amz_date.to_string()),
        ("x-amz-content-sha256".to_string(), payload_sha256.to_string()),
    ];
    Ok((url, headers))
}

pub async fn test_s3_connection(cfg: &S3BackupConfig) -> Result<String, String> {
    if cfg.endpoint.trim().is_empty()
        || cfg.bucket.trim().is_empty()
        || cfg.access_key_id.trim().is_empty()
        || cfg.secret_access_key.trim().is_empty()
    {
        return Err("Endpoint, bucket, access key, and secret key are required".to_string());
    }
    let amz_date = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    let empty_hash = sha256_hex(&[]);
    let canonical_uri = format!("/{}", cfg.bucket.trim().trim_matches('/'));
    let (url, hdrs) = build_sigv4_headers(
        "HEAD",
        &cfg.endpoint,
        &canonical_uri,
        &cfg.region,
        &cfg.access_key_id,
        &cfg.secret_access_key,
        &empty_hash,
        &amz_date,
    )?;
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?;
    let mut req = client.head(&url);
    for (k, v) in hdrs {
        req = req.header(k, v);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("Failed connecting to S3 endpoint: {e}"))?;
    if resp.status().is_success() {
        Ok(format!("Connected to bucket '{}'", cfg.bucket.trim()))
    } else {
        Err(format!("S3 HEAD bucket returned HTTP {}", resp.status()))
    }
}

pub async fn upload_backup_to_s3(
    cfg: &S3BackupConfig,
    domain: &str,
    file_path: &Path,
) -> Result<String, String> {
    if !cfg.enabled {
        return Err("Offsite S3/R2 backups are not enabled".to_string());
    }
    let bytes = tokio::fs::read(file_path)
        .await
        .map_err(|e| format!("Failed reading backup file: {e}"))?;
    let filename = file_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "Invalid backup filename".to_string())?;
    let prefix = cfg.prefix.trim().trim_matches('/');
    let key = if prefix.is_empty() {
        format!("{domain}/{filename}")
    } else {
        format!("{prefix}/{domain}/{filename}")
    };
    let canonical_uri = format!("/{}/{}", cfg.bucket.trim().trim_matches('/'), key);
    let payload_hash = sha256_hex(&bytes);
    let amz_date = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    let (url, hdrs) = build_sigv4_headers(
        "PUT",
        &cfg.endpoint,
        &canonical_uri,
        &cfg.region,
        &cfg.access_key_id,
        &cfg.secret_access_key,
        &payload_hash,
        &amz_date,
    )?;
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(300))
        .build()
        .map_err(|e| e.to_string())?;
    let mut req = client
        .put(&url)
        .header("Content-Type", "application/zip")
        .body(bytes);
    for (k, v) in hdrs {
        req = req.header(k, v);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("Failed uploading backup to S3: {e}"))?;
    if resp.status().is_success() {
        Ok(key)
    } else {
        let body = resp.text().await.unwrap_or_default();
        Err(format!("S3 PUT failed: {body}"))
    }
}

pub fn should_run_scheduled_backup(schedule: &str, last_run_iso: Option<&str>, now_unix: i64) -> bool {
    let interval_secs = match schedule.trim().to_ascii_lowercase().as_str() {
        "daily" => 24 * 3600,
        "weekly" => 7 * 24 * 3600,
        _ => return false,
    };
    let Some(last) = last_run_iso.filter(|s| !s.trim().is_empty()) else {
        return true;
    };
    let Ok(dt) = chrono::DateTime::parse_from_rfc3339(last) else {
        return true;
    };
    now_unix.saturating_sub(dt.timestamp()) >= interval_secs
}

pub async fn run_due_scheduled_backups(state: &AppState) -> usize {
    let now = chrono::Utc::now().timestamp();
    let due_sites: Vec<_> = state
        .list_sites()
        .into_iter()
        .filter(|s| {
            should_run_scheduled_backup(
                &s.backup_schedule,
                s.last_scheduled_backup_at.as_deref(),
                now,
            )
        })
        .collect();
    if due_sites.is_empty() {
        return 0;
    }
    let s3_cfg = load_s3_config(state, true);
    let keep_count: usize = state
        .get_settings()
        .get("backup_retention_count")
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(crate::backups::DEFAULT_BACKUP_RETENTION_COUNT);
    let sites_dir = state.get_default_sites_dir();
    let mdb_port = state.get_mariadb_port();

    let mut completed = 0usize;
    for site in due_sites {
        let sdir = state.site_dir(&site);
        let sroot = sites_dir.clone();
        let dom = site.domain.clone();
        let res = tokio::task::spawn_blocking(move || {
            crate::backups::create_archive_for_sites_dir(&sroot, &sdir, &dom, mdb_port, keep_count)
        })
        .await;
        if let Ok(Ok((entry, archive_path))) = res {
            let _ = state.mark_site_scheduled_backup_now(&site.id);
            completed += 1;
            let mut detail = format!("Created scheduled {} backup ({})", site.backup_schedule, entry.filename);
            if s3_cfg.enabled && s3_cfg.auto_upload {
                match upload_backup_to_s3(&s3_cfg, &site.domain, &archive_path).await {
                    Ok(key) => detail.push_str(&format!(" · uploaded to S3 ({key})")),
                    Err(e) => crate::logging::warn("s3-backup", &format!("Auto-upload failed for {}: {e}", site.domain)),
                }
            }
            state.record_event(
                "scheduled_backup",
                "backup",
                &site.domain,
                "Scheduled Backup Completed",
                &detail,
                "success",
            );
        }
    }
    completed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hmac_sha256_rfc4231_vector() {
        // RFC 4231 Test Case 2: Key = "Jefe", Data = "what do ya want for nothing?"
        let mac = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        assert_eq!(
            hex::encode(mac),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn test_sigv4_headers_and_schedule_logic() {
        let (url, hdrs) = build_sigv4_headers(
            "PUT",
            "https://acct.r2.cloudflarestorage.com",
            "/my-bucket/site.test/backup.zip",
            "auto",
            "AKIAEXAMPLE",
            "SECRETEXAMPLE",
            &sha256_hex(b"hello"),
            "20261216T120000Z",
        )
        .unwrap();
        assert_eq!(url, "https://acct.r2.cloudflarestorage.com/my-bucket/site.test/backup.zip");
        let auth = &hdrs.iter().find(|(k, _)| k == "Authorization").unwrap().1;
        assert!(auth.starts_with("AWS4-HMAC-SHA256 Credential=AKIAEXAMPLE/20261216/auto/s3/aws4_request,"));
        assert!(auth.contains("Signature="));

        assert!(!should_run_scheduled_backup("off", None, 100_000));
        assert!(should_run_scheduled_backup("daily", None, 100_000));
        assert!(!should_run_scheduled_backup("daily", Some("2026-12-16T00:00:00Z"), chrono::DateTime::parse_from_rfc3339("2026-12-16T12:00:00Z").unwrap().timestamp()));
        assert!(should_run_scheduled_backup("daily", Some("2026-12-15T00:00:00Z"), chrono::DateTime::parse_from_rfc3339("2026-12-16T12:00:00Z").unwrap().timestamp()));
    }

    #[test]
    fn test_dpapi_secret_roundtrip() {
        let enc = protect_secret("my-r2-super-secret-key").unwrap();
        assert_ne!(enc, "my-r2-super-secret-key");
        let dec = unprotect_secret(&enc).unwrap();
        assert_eq!(dec, "my-r2-super-secret-key");
    }
}

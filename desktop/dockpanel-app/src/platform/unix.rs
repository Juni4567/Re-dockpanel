use base64::{engine::general_purpose::STANDARD as B64, Engine};
use std::path::{Path, PathBuf};

pub fn hosts_file_path() -> PathBuf {
    PathBuf::from("/etc/hosts")
}

pub fn open_external_url(url: &str) -> bool {
    let cmd = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    std::process::Command::new(cmd).arg(url).spawn().is_ok()
}

pub fn open_folder(path: &Path) -> bool {
    let cmd = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    std::process::Command::new(cmd).arg(path).spawn().is_ok()
}

pub fn protect_secret(plain: &str) -> Result<String, String> {
    Ok(format!("plain:{}", B64.encode(plain.as_bytes())))
}

pub fn unprotect_secret(stored: &str) -> Result<String, String> {
    if let Some(b64) = stored.strip_prefix("plain:") {
        let bytes = B64.decode(b64).map_err(|e| format!("Invalid encoded secret: {e}"))?;
        return String::from_utf8(bytes).map_err(|e| e.to_string());
    }
    if stored.starts_with("dpapi:") {
        return Err("Windows DPAPI secrets cannot be decrypted on Unix".to_string());
    }
    Ok(stored.to_string())
}

pub fn available_disk_bytes(path: &Path) -> Option<u64> {
    let out = std::process::Command::new("df")
        .args(["-k", &path.to_string_lossy()])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().nth(1)?;
    let avail_kb: u64 = line.split_whitespace().nth(3)?.parse().ok()?;
    Some(avail_kb.saturating_mul(1024))
}

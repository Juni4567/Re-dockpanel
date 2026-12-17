use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::state::AppState;

const CLOUDFLARED_WIN_URL: &str =
    "https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-windows-amd64.exe";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TunnelInfo {
    pub domain: String,
    pub public_url: String,
    pub started_at: String,
    pub provider: String,
}

pub struct ActiveTunnel {
    pub child: Child,
    pub info: TunnelInfo,
}

pub fn tools_bin_dir() -> PathBuf {
    let base = std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into());
    PathBuf::from(base).join("DockPanel").join("bin").join("tools")
}

pub fn cloudflared_binary_path() -> PathBuf {
    tools_bin_dir().join("cloudflared.exe")
}

/// Returns `true` if `path` is the DockPanel-managed `cloudflared.exe` inside `tools_bin_dir()`.
pub fn is_managed_cloudflared_binary(path: &Path) -> bool {
    let managed = cloudflared_binary_path();
    if let (Ok(a), Ok(b)) = (path.canonicalize(), managed.canonicalize()) {
        return a == b;
    }
    path.to_string_lossy()
        .replace('/', "\\")
        .eq_ignore_ascii_case(&managed.to_string_lossy().replace('/', "\\"))
}

pub fn find_cloudflared_binary() -> Option<PathBuf> {
    let managed = cloudflared_binary_path();
    if managed.is_file() {
        return Some(managed);
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let cand = dir.join(if cfg!(windows) { "cloudflared.exe" } else { "cloudflared" });
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

fn is_valid_windows_pe(path: &Path, min_bytes: u64) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.len() < min_bytes {
        return false;
    }
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    use std::io::Read;
    let mut magic = [0u8; 2];
    f.read_exact(&mut magic).is_ok() && magic == *b"MZ"
}

/// Ensures `cloudflared.exe` is available locally, downloading the official Windows binary on
/// demand into `~/DockPanel/bin/tools/cloudflared.exe` if missing.
pub async fn ensure_cloudflared_installed() -> Result<PathBuf, String> {
    if let Some(existing) = find_cloudflared_binary() {
        return Ok(existing);
    }
    let dest = cloudflared_binary_path();
    let tools_dir = tools_bin_dir();
    std::fs::create_dir_all(&tools_dir)
        .map_err(|e| format!("Failed creating tools directory {}: {e}", tools_dir.display()))?;
    crate::cleanup::preflight_disk_space(&tools_dir, 100 * 1024 * 1024, "cloudflared download")?;

    crate::downloads::download_with_progress(CLOUDFLARED_WIN_URL, &dest, 180, |_| {}).await?;

    if cfg!(windows) && !is_valid_windows_pe(&dest, 5 * 1024 * 1024) {
        let _ = std::fs::remove_file(&dest);
        return Err("Downloaded cloudflared binary failed executable verification".to_string());
    }
    Ok(dest)
}

/// Extracts a `https://<slug>.trycloudflare.com` quick-tunnel URL from a line of cloudflared output.
pub fn parse_trycloudflare_url(line: &str) -> Option<String> {
    let idx = line.find("https://")?;
    let rest = &line[idx..];
    let raw: String = rest
        .chars()
        .take_while(|c| !c.is_whitespace() && !matches!(c, '|' | '"' | '\'' | '<' | '>' | ')' | ']'))
        .collect();
    let trimmed = raw.trim_end_matches(['.', ',', ';', '/']);
    let host = trimmed.strip_prefix("https://")?;
    if !host.ends_with(".trycloudflare.com") || host.contains('/') || host.len() <= ".trycloudflare.com".len() {
        return None;
    }
    let label = host.strip_suffix(".trycloudflare.com")?;
    if label
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-')
        && !label.starts_with('-')
        && !label.ends_with('-')
    {
        Some(trimmed.to_string())
    } else {
        None
    }
}

pub fn get_site_tunnel(state: &AppState, domain: &str) -> Option<TunnelInfo> {
    let key = domain.trim().to_ascii_lowercase();
    let mut guard = state.active_tunnels.lock().ok()?;
    if let Some(active) = guard.get_mut(&key) {
        match active.child.try_wait() {
            Ok(Some(_)) => {
                guard.remove(&key);
                return None;
            }
            Ok(None) | Err(_) => return Some(active.info.clone()),
        }
    }
    None
}

pub fn stop_site_tunnel(state: &AppState, domain: &str) -> bool {
    let key = domain.trim().to_ascii_lowercase();
    let removed = state
        .active_tunnels
        .lock()
        .ok()
        .and_then(|mut guard| guard.remove(&key));
    if let Some(mut active) = removed {
        let _ = active.child.kill();
        let _ = active.child.wait();
        true
    } else {
        false
    }
}

pub fn stop_all_tunnels(state: &AppState) {
    let drained: Vec<ActiveTunnel> = state
        .active_tunnels
        .lock()
        .ok()
        .map(|mut g| g.drain().map(|(_, v)| v).collect())
        .unwrap_or_default();
    for mut t in drained {
        let _ = t.child.kill();
        let _ = t.child.wait();
    }
}

/// Starts a public Cloudflare Quick Tunnel (`*.trycloudflare.com`) pointing at the local site router
/// with the site's `Host` header preserved.
pub async fn start_site_tunnel(state: &AppState, site_id: &str) -> Result<TunnelInfo, String> {
    let site = state
        .get_site(site_id)
        .ok_or_else(|| "Site not found".to_string())?;
    let domain = site.domain.clone();
    let key = domain.trim().to_ascii_lowercase();

    if let Some(existing) = get_site_tunnel(state, &domain) {
        return Ok(existing);
    }

    // Ensure site is active so incoming tunnel traffic works immediately
    let _ = state.start_site(&site.id);
    let router_port = state.get_router_config().active_port;
    let bin = ensure_cloudflared_installed().await?;

    let mut cmd = Command::new(&bin);
    cmd.args([
        "tunnel",
        "--no-autoupdate",
        "--url",
        &format!("http://127.0.0.1:{}", router_port),
        "--http-host-header",
        &domain,
    ])
    .stdout(Stdio::null())
    .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed launching cloudflared ({}): {}", bin.display(), e))?;
    state.attach_child_to_job(&child);

    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "Failed capturing cloudflared output stream".to_string())?;
    let log_path = crate::logging::logs_dir(&state.config_dir)
        .join(format!("{}.tunnel.log", key));

    let (tx, rx) = mpsc::channel::<Result<String, String>>();
    std::thread::Builder::new()
        .name(format!("tunnel-{}", key))
        .spawn(move || {
            let reader = BufReader::new(stderr);
            let mut sent = false;
            let mut recent = Vec::new();
            for line in reader.lines().map_while(Result::ok) {
                crate::logging::append_rotating_line(&log_path, &line, 2 * 1024 * 1024);
                if !sent {
                    if let Some(url) = parse_trycloudflare_url(&line) {
                        let _ = tx.send(Ok(url));
                        sent = true;
                    } else if recent.len() < 8 {
                        recent.push(line);
                    }
                }
            }
            if !sent {
                let _ = tx.send(Err(format!(
                    "cloudflared exited before publishing a tunnel URL ({})",
                    recent.join(" | ")
                )));
            }
        })
        .map_err(|e| format!("Failed spawning tunnel reader thread: {e}"))?;

    let public_url = tokio::task::spawn_blocking(move || {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                return Err("Timed out waiting for Cloudflare Quick Tunnel URL (20s)".to_string());
            }
            match rx.recv_timeout(rem.min(Duration::from_millis(250))) {
                Ok(res) => return res,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("Tunnel output stream closed unexpectedly".to_string());
                }
            }
        }
    })
    .await
    .map_err(|e| format!("Tunnel task error: {e}"))?;

    let public_url = match public_url {
        Ok(u) => u,
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
    };

    let info = TunnelInfo {
        domain: domain.clone(),
        public_url,
        started_at: chrono::Utc::now().to_rfc3339(),
        provider: "cloudflare-quick".to_string(),
    };

    if let Ok(mut guard) = state.active_tunnels.lock() {
        if let Some(mut prev) = guard.insert(
            key,
            ActiveTunnel {
                child,
                info: info.clone(),
            },
        ) {
            let _ = prev.child.kill();
            let _ = prev.child.wait();
        }
    }

    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_trycloudflare_url_from_box_output() {
        let line = "2026-12-16T20:00:00Z INF |  https://bright-river-42.trycloudflare.com   |";
        assert_eq!(
            parse_trycloudflare_url(line).as_deref(),
            Some("https://bright-river-42.trycloudflare.com")
        );
        assert_eq!(
            parse_trycloudflare_url("URL: https://demo-site.trycloudflare.com/.").as_deref(),
            Some("https://demo-site.trycloudflare.com")
        );
        assert_eq!(parse_trycloudflare_url("https://example.com/foo"), None);
        assert_eq!(parse_trycloudflare_url("https://.trycloudflare.com"), None);
        assert_eq!(parse_trycloudflare_url("INF Starting tunnel"), None);
    }
}

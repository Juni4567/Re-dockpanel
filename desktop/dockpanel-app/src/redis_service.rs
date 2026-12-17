use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::state::AppState;

const PORTABLE_REDIS_ZIP_URL: &str =
    "https://github.com/tporadowski/redis/releases/download/v5.0.14.1/Redis-x64-5.0.14.1.zip";
const REDIS_WINDOWS_LATEST_API: &str =
    "https://api.github.com/repos/redis-windows/redis-windows/releases/latest";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RedisStatus {
    pub installed: bool,
    pub running: bool,
    pub host: String,
    pub port: Option<u16>,
    pub binary_path: Option<String>,
    pub memory_used_human: Option<String>,
    pub keys_count: Option<u64>,
    pub maxmemory_mb: u32,
}

pub struct ActiveRedis {
    pub child: Child,
    pub port: u16,
}

pub fn redis_base_dir() -> PathBuf {
    let base = std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into());
    PathBuf::from(base).join("DockPanel").join("bin").join("redis")
}

pub fn find_redis_binary() -> Option<PathBuf> {
    let base = redis_base_dir();
    for cand in [
        base.join("redis-server.exe"),
        base.join("memurai.exe"),
        PathBuf::from(r"C:\Program Files\Memurai\memurai.exe"),
        PathBuf::from(r"C:\Program Files\Redis\redis-server.exe"),
    ] {
        if cand.is_file() {
            return Some(cand);
        }
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for exe in ["redis-server.exe", "memurai.exe", "valkey-server", "redis-server"] {
                let p = dir.join(exe);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    None
}

/// Selects the standalone `msys2` `.zip` asset from `redis-windows/redis-windows` release
/// assets, excluding `service`, `with-service`, `cygwin`, and `.sha256` checksum files.
pub fn select_redis_windows_asset(assets: &[(String, String)]) -> Option<(String, String)> {
    let all: Vec<&(String, String)> = assets
        .iter()
        .filter(|(name, _)| {
            let lower = name.to_ascii_lowercase();
            lower.ends_with(".zip")
                && lower.contains("msys2")
                && !lower.contains("service")
                && !lower.contains("cygwin")
                && !lower.contains("sha256")
        })
        .collect();
    if let Some(x64) = all.iter().find(|(name, _)| {
        let lower = name.to_ascii_lowercase();
        lower.contains("x64") || lower.contains("amd64")
    }) {
        return Some((*x64).clone());
    }
    all.first().map(|entry| (*entry).clone())
}

/// Selects the matching `.sha256` release asset for `zip_name` if published by `redis-windows`.
pub fn select_redis_checksum_asset(
    assets: &[(String, String)],
    zip_name: &str,
) -> Option<(String, String)> {
    let expected = format!("{zip_name}.sha256").to_ascii_lowercase();
    if let Some(exact) = assets
        .iter()
        .find(|(name, _)| name.to_ascii_lowercase() == expected)
    {
        return Some(exact.clone());
    }
    assets
        .iter()
        .find(|(name, _)| {
            let lower = name.to_ascii_lowercase();
            lower.ends_with(".sha256")
                && lower.contains("msys2")
                && (lower.contains("x64") || lower.contains("amd64"))
        })
        .cloned()
}

fn normalize_components(path: &Path) -> Option<Vec<String>> {
    let mut out = Vec::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => {
                let s = p.as_os_str().to_string_lossy();
                out.push(if cfg!(windows) {
                    s.to_ascii_lowercase()
                } else {
                    s.into_owned()
                });
            }
            Component::RootDir => out.push("/".to_string()),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop()?;
            }
            Component::Normal(s) => {
                let seg = s.to_string_lossy();
                out.push(if cfg!(windows) {
                    seg.to_ascii_lowercase()
                } else {
                    seg.into_owned()
                });
            }
        }
    }
    Some(out)
}

/// Returns `true` iff `path` resides inside DockPanel's managed `redis_base_dir()`.
pub fn is_managed_redis_binary(path: &Path) -> bool {
    let base = redis_base_dir();
    if let (Ok(canon_path), Ok(canon_base)) = (path.canonicalize(), base.canonicalize()) {
        return canon_path.starts_with(&canon_base);
    }
    let (Some(p_comps), Some(b_comps)) = (normalize_components(path), normalize_components(&base))
    else {
        return false;
    };
    !b_comps.is_empty() && p_comps.len() >= b_comps.len() && p_comps[..b_comps.len()] == b_comps[..]
}

async fn fetch_latest_redis_windows_release() -> Result<(String, String, Option<String>), String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent(crate::downloads::desktop_user_agent())
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))?;

    let resp = client
        .get(REDIS_WINDOWS_LATEST_API)
        .send()
        .await
        .map_err(|e| format!("Failed querying redis-windows latest release: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!(
            "GitHub API returned HTTP {} for redis-windows latest release",
            resp.status()
        ));
    }
    let val: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("Failed parsing redis-windows release JSON: {e}"))?;
    let assets: Vec<(String, String)> = val
        .get("assets")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let name = item.get("name").and_then(|v| v.as_str())?.to_string();
                    let url = item
                        .get("browser_download_url")
                        .and_then(|v| v.as_str())?
                        .to_string();
                    if url.trim().is_empty() {
                        None
                    } else {
                        Some((name, url))
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let (zip_name, zip_url) = select_redis_windows_asset(&assets).ok_or_else(|| {
        "No standalone msys2 .zip asset found in latest redis-windows release".to_string()
    })?;
    let sha_url = select_redis_checksum_asset(&assets, &zip_name).map(|(_, u)| u);
    Ok((zip_name, zip_url, sha_url))
}

/// Flattens a single nested top-level directory inside `dir` (so `redis-server.exe` and
/// companion runtime DLLs such as `msys-2.0.dll` sit directly at `dir/` root).
pub fn flatten_single_top_dir(dir: &Path) -> Result<(), String> {
    if dir.join("redis-server.exe").is_file() {
        return Ok(());
    }
    let entries: Vec<std::fs::DirEntry> = std::fs::read_dir(dir)
        .map_err(|e| format!("Failed reading {}: {e}", dir.display()))?
        .filter_map(Result::ok)
        .collect();
    if entries.len() != 1 || !entries[0].path().is_dir() {
        return Ok(());
    }
    let single_dir = entries[0].path();
    let tmp_holder = dir.join(format!("__dp_flatten_{}", uuid::Uuid::new_v4().simple()));
    std::fs::rename(&single_dir, &tmp_holder)
        .map_err(|e| format!("Failed flattening {}: {e}", single_dir.display()))?;
    for child in std::fs::read_dir(&tmp_holder)
        .map_err(|e| format!("Failed reading {}: {e}", tmp_holder.display()))?
        .filter_map(Result::ok)
    {
        let dest = dir.join(child.file_name());
        std::fs::rename(child.path(), &dest).map_err(|e| {
            format!(
                "Failed moving {} to {}: {e}",
                child.path().display(),
                dest.display()
            )
        })?;
    }
    let _ = std::fs::remove_dir(&tmp_holder);
    Ok(())
}

async fn download_and_stage_redis_cancellable<F>(
    force: bool,
    cancel_flag: Option<&AtomicBool>,
    mut on_progress: F,
) -> Result<PathBuf, String>
where
    F: FnMut(&str, &str, Option<u8>),
{
    if cancel_flag.is_some_and(|f| f.load(Ordering::SeqCst)) {
        return Err("Installation cancelled by user".to_string());
    }

    let dest = redis_base_dir();
    let parent = dest
        .parent()
        .ok_or_else(|| format!("Invalid Redis base directory: {}", dest.display()))?;
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("Failed creating Redis parent dir {}: {e}", parent.display()))?;
    crate::cleanup::preflight_disk_space(parent, 50 * 1024 * 1024, "Portable Redis installation")?;

    on_progress("resolve", "Resolving latest portable Redis Windows build...", Some(5));
    let (zip_name, download_url, checksum_url) = match fetch_latest_redis_windows_release().await {
        Ok(res) => res,
        Err(e) => {
            if force {
                return Err(e);
            }
            ("Redis-x64-5.0.14.1.zip".to_string(), PORTABLE_REDIS_ZIP_URL.to_string(), None)
        }
    };

    let staging = crate::component_updates::sibling_with_suffix(&dest, ".staging")?;
    if staging.exists() {
        std::fs::remove_dir_all(&staging)
            .map_err(|e| format!("Failed clearing stale staging dir {}: {e}", staging.display()))?;
    }

    let zip_path = crate::cleanup::canonical_download_cache_dir().join("dockpanel-redis-win64.zip");
    if let Err(e) = crate::downloads::download_with_progress_cancellable(
        &download_url,
        &zip_path,
        120,
        cancel_flag,
        |p| {
            let pct = p.percent.map(|v| ((v as u16 * 80) / 100).max(5) as u8);
            let txt = match p.total_bytes.filter(|t| *t > 0) {
                Some(tot) => format!(
                    "Downloading Redis: {} / {} ({}%)",
                    crate::downloads::format_mb(p.downloaded_bytes),
                    crate::downloads::format_mb(tot),
                    p.percent.unwrap_or(0)
                ),
                None => format!(
                    "Downloading Redis: {} downloaded",
                    crate::downloads::format_mb(p.downloaded_bytes)
                ),
            };
            on_progress("download", &txt, pct);
        },
    )
    .await
    {
        let _ = std::fs::remove_file(&zip_path);
        return Err(format!("Failed downloading portable Redis: {e}"));
    }

    if let Some(sha_url) = checksum_url {
        on_progress("verify", "Verifying Redis SHA-256 checksum...", Some(85));
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .user_agent(crate::downloads::desktop_user_agent())
            .build()
            .map_err(|e| format!("HTTP client error: {e}"))?;
        let resp = client.get(&sha_url).send().await.map_err(|e| {
            let _ = std::fs::remove_file(&zip_path);
            format!("Failed downloading Redis checksum asset: {e}")
        })?;
        if !resp.status().is_success() {
            let _ = std::fs::remove_file(&zip_path);
            return Err(format!(
                "Failed fetching Redis checksum asset: HTTP {}",
                resp.status()
            ));
        }
        let sha_txt = resp.text().await.map_err(|e| {
            let _ = std::fs::remove_file(&zip_path);
            format!("Failed reading Redis checksum asset: {e}")
        })?;
        let expected_sha = crate::downloads::parse_checksum_manifest(&sha_txt, &zip_name)
            .ok_or_else(|| {
                let _ = std::fs::remove_file(&zip_path);
                format!("Could not parse SHA-256 digest from Redis checksum file for {zip_name}")
            })?;
        let zc = zip_path.clone();
        let verify_res = tokio::task::spawn_blocking(move || {
            crate::downloads::verify_file_sha256(&zc, &expected_sha)
        })
        .await
        .map_err(|e| format!("Redis checksum verification failed: {e}"))?;
        if let Err(e) = verify_res {
            let _ = std::fs::remove_file(&zip_path);
            return Err(e);
        }
    }

    if cancel_flag.is_some_and(|f| f.load(Ordering::SeqCst)) {
        let _ = std::fs::remove_file(&zip_path);
        return Err("Installation cancelled by user".to_string());
    }

    on_progress("install", "Extracting and verifying Redis runtime...", Some(92));
    let zc = zip_path.clone();
    let sc = staging.clone();
    let prepare_res = tokio::task::spawn_blocking(move || -> Result<(), String> {
        crate::files::unzip_to_dir_native(&zc, &sc)
            .map_err(|e| format!("Failed extracting portable Redis: {e}"))?;
        flatten_single_top_dir(&sc)?;
        for junk in [
            "redis.windows-service.conf",
            "Windows Service Documentation.docx",
            "Redis on Windows.docx",
        ] {
            let _ = std::fs::remove_file(sc.join(junk));
        }
        crate::component_updates::verify_executable_exits_zero(
            &sc.join("redis-server.exe"),
            &["--version"],
            "redis-server.exe",
        )?;
        Ok(())
    })
    .await
    .map_err(|e| format!("Redis staging task failed: {e}"))?;
    let _ = std::fs::remove_file(&zip_path);

    if let Err(e) = prepare_res {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }
    Ok(staging)
}

/// Installs or updates DockPanel's managed Redis runtime from `redis-windows/redis-windows`,
/// staging and verifying the new binary (including `.sha256` verification when published) before
/// atomically swapping `redis_base_dir()`.
pub async fn install_or_update_redis_with_progress<F>(
    state: &Arc<AppState>,
    force: bool,
    cancel_flag: Option<&AtomicBool>,
    mut on_progress: F,
) -> Result<PathBuf, String>
where
    F: FnMut(&str, &str, Option<u8>),
{
    if let Some(existing) = find_redis_binary() {
        if !is_managed_redis_binary(&existing) {
            return Err(format!(
                "Redis is externally managed at {} and cannot be modified by DockPanel",
                existing.display()
            ));
        }
        if !force {
            return Ok(existing);
        }
    }

    let staging = download_and_stage_redis_cancellable(force, cancel_flag, &mut on_progress).await?;
    let dest = redis_base_dir();
    let was_running = get_redis_port(state).is_some();
    if was_running {
        stop_redis(state);
    }

    let swap_res = crate::component_updates::swap_dir_with_rollback(&dest, &staging);
    if let Err(e) = swap_res {
        let _ = std::fs::remove_dir_all(&staging);
        if was_running {
            let _ = start_redis(state).await;
        }
        return Err(e);
    }

    if was_running {
        start_redis(state)
            .await
            .map_err(|e| format!("Redis updated, but failed to restart: {e}"))?;
    }

    find_redis_binary().ok_or_else(|| "redis-server.exe was not found after installation".to_string())
}

/// Installs or updates DockPanel's managed Redis runtime from `redis-windows/redis-windows`,
/// staging and verifying the new binary before atomically swapping `redis_base_dir()`.
pub async fn install_or_update_redis(state: &Arc<AppState>, force: bool) -> Result<PathBuf, String> {
    install_or_update_redis_with_progress(state, force, None, |_, _, _| {}).await
}

/// Downloads & extracts a portable Windows Redis binary on demand,
/// deleting the installer ZIP immediately after extraction.
pub async fn ensure_redis_installed() -> Result<PathBuf, String> {
    if let Some(existing) = find_redis_binary() {
        return Ok(existing);
    }
    let staging = download_and_stage_redis_cancellable(false, None, |_, _, _| {}).await?;
    let dest = redis_base_dir();
    if let Err(e) = crate::component_updates::swap_dir_with_rollback(&dest, &staging) {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }
    find_redis_binary().ok_or_else(|| "redis-server.exe was not found after extraction".to_string())
}

fn pick_redis_port(preferred: u16) -> u16 {
    if TcpListener::bind(("127.0.0.1", preferred)).is_ok() {
        return preferred;
    }
    TcpListener::bind(("127.0.0.1", 0))
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .unwrap_or(preferred)
}

/// Sends a single RESP inline/array command over loopback TCP and returns raw response bytes.
pub fn send_resp_command(port: u16, args: &[&str]) -> Result<String, String> {
    let addr: SocketAddr = format!("127.0.0.1:{port}")
        .parse()
        .map_err(|e| format!("Invalid Redis address: {e}"))?;
    let mut stream =
        TcpStream::connect_timeout(&addr, Duration::from_millis(800)).map_err(|e| e.to_string())?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(1200)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(1200)));

    let mut payload = format!("*{}\r\n", args.len());
    for a in args {
        payload.push_str(&format!("${}\r\n{}\r\n", a.len(), a));
    }
    stream.write_all(payload.as_bytes()).map_err(|e| e.to_string())?;
    let _ = stream.flush();

    let mut buf = vec![0u8; 8192];
    let n = stream.read(&mut buf).map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&buf[..n]).to_string())
}

/// Parses `used_memory_human` and `keys` from Redis `INFO memory` / `DBSIZE` responses.
pub fn parse_redis_info_memory(resp: &str) -> Option<String> {
    for line in resp.lines() {
        if let Some(val) = line.trim().strip_prefix("used_memory_human:") {
            let clean = val.trim();
            if !clean.is_empty() {
                return Some(clean.to_string());
            }
        }
    }
    None
}

pub fn parse_resp_integer(resp: &str) -> Option<u64> {
    resp.lines()
        .next()?
        .trim()
        .strip_prefix(':')?
        .parse::<u64>()
        .ok()
}

pub fn get_redis_port(state: &AppState) -> Option<u16> {
    let mut guard = state.redis_process.lock().ok()?;
    if let Some(active) = guard.as_mut() {
        match active.child.try_wait() {
            Ok(Some(_)) => {
                *guard = None;
                None
            }
            Ok(None) | Err(_) => Some(active.port),
        }
    } else {
        None
    }
}

pub fn redis_status(state: &AppState) -> RedisStatus {
    let bin = find_redis_binary();
    let managed_port = get_redis_port(state);
    // Also detect externally running Redis on 6379 if not managed
    let active_port = managed_port.or_else(|| {
        send_resp_command(6379, &["PING"])
            .ok()
            .filter(|r| r.contains("PONG"))
            .map(|_| 6379)
    });
    let (memory_used_human, keys_count) = if let Some(p) = active_port {
        let mem = send_resp_command(p, &["INFO", "memory"])
            .ok()
            .and_then(|r| parse_redis_info_memory(&r));
        let keys = send_resp_command(p, &["DBSIZE"])
            .ok()
            .and_then(|r| parse_resp_integer(&r));
        (mem, keys)
    } else {
        (None, None)
    };

    RedisStatus {
        installed: bin.is_some(),
        running: active_port.is_some(),
        host: "127.0.0.1".to_string(),
        port: active_port,
        binary_path: bin.map(|p| p.to_string_lossy().to_string()),
        memory_used_human,
        keys_count,
        maxmemory_mb: 128,
    }
}

/// Starts local loopback-only Redis (`--save "" --appendonly no --maxmemory 128mb --maxmemory-policy allkeys-lru`).
pub async fn start_redis(state: &AppState) -> Result<RedisStatus, String> {
    if let Some(_) = get_redis_port(state) {
        return Ok(redis_status(state));
    }
    let bin = ensure_redis_installed().await?;
    let port = pick_redis_port(6379);

    let mut cmd = Command::new(&bin);
    cmd.args([
        "--bind",
        "127.0.0.1",
        "--port",
        &port.to_string(),
        "--save",
        "",
        "--appendonly",
        "no",
        "--maxmemory",
        "128mb",
        "--maxmemory-policy",
        "allkeys-lru",
    ])
    .stdout(Stdio::null())
    .stderr(Stdio::null());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed starting Redis ({}): {e}", bin.display()))?;
    state.attach_child_to_job(&child);

    let mut ready = false;
    for _ in 0..20 {
        if send_resp_command(port, &["PING"])
            .map(|r| r.contains("PONG"))
            .unwrap_or(false)
        {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }

    if !ready {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!("Redis started on 127.0.0.1:{port} but did not answer PING in time"));
    }

    if let Ok(mut guard) = state.redis_process.lock() {
        *guard = Some(ActiveRedis { child, port });
    }
    Ok(redis_status(state))
}

pub fn stop_redis(state: &AppState) -> bool {
    let taken = state.redis_process.lock().ok().and_then(|mut g| g.take());
    if let Some(mut active) = taken {
        let _ = active.child.kill();
        let _ = active.child.wait();
        true
    } else {
        false
    }
}

pub fn flush_redis(state: &AppState) -> Result<(), String> {
    let status = redis_status(state);
    let Some(port) = status.port else {
        return Err("Local Redis is not running".to_string());
    };
    let resp = send_resp_command(port, &["FLUSHALL"])?;
    if resp.starts_with("+OK") {
        Ok(())
    } else {
        Err(format!("Redis FLUSHALL returned unexpected response: {}", resp.trim()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_redis_info_and_integer() {
        let sample = "$120\r\n# Memory\r\nused_memory:1048576\r\nused_memory_human:1.00M\r\n";
        assert_eq!(parse_redis_info_memory(sample).as_deref(), Some("1.00M"));
        assert_eq!(parse_resp_integer(":42\r\n"), Some(42));
        assert_eq!(parse_resp_integer("+PONG\r\n"), None);
    }

    #[test]
    fn select_redis_windows_asset_picks_standalone_msys2_zip() {
        let assets = vec![
            (
                "Redis-8.0.0-Windows-x64-cygwin.zip".to_string(),
                "https://example.invalid/cygwin.zip".to_string(),
            ),
            (
                "Redis-8.0.0-Windows-x64-msys2-with-Service.zip".to_string(),
                "https://example.invalid/with-service.zip".to_string(),
            ),
            (
                "Redis-8.0.0-Windows-x64-msys2.zip".to_string(),
                "https://example.invalid/msys2.zip".to_string(),
            ),
            (
                "Redis-8.0.0-Windows-x64-msys2.zip.sha256".to_string(),
                "https://example.invalid/msys2.zip.sha256".to_string(),
            ),
        ];
        assert_eq!(
            select_redis_windows_asset(&assets),
            Some((
                "Redis-8.0.0-Windows-x64-msys2.zip".to_string(),
                "https://example.invalid/msys2.zip".to_string(),
            ))
        );

        let only_excluded = vec![
            (
                "Redis-8.0.0-Windows-x64-cygwin.zip".to_string(),
                "https://example.invalid/cygwin.zip".to_string(),
            ),
            (
                "Redis-8.0.0-Windows-x64-msys2-with-Service.zip".to_string(),
                "https://example.invalid/with-service.zip".to_string(),
            ),
        ];
        assert_eq!(select_redis_windows_asset(&only_excluded), None);
    }

    #[test]
    fn is_managed_redis_binary_checks_redis_base_dir() {
        let managed = redis_base_dir().join("redis-server.exe");
        assert!(is_managed_redis_binary(&managed));
        assert!(!is_managed_redis_binary(Path::new(r"C:\Program Files\Redis\redis-server.exe")));
        assert!(!is_managed_redis_binary(Path::new(r"C:\Program Files\Memurai\memurai.exe")));
        let sibling = redis_base_dir().parent().unwrap().join("redis-other").join("redis-server.exe");
        assert!(!is_managed_redis_binary(&sibling));
        let traversal = redis_base_dir().join("..").join("redis-other").join("redis-server.exe");
        assert!(!is_managed_redis_binary(&traversal));
    }

    #[test]
    fn flatten_single_top_dir_moves_nested_msys2_files_to_staging_root() {
        let tmp = std::env::temp_dir().join(format!("dockpanel_redis_flat_{}", uuid::Uuid::new_v4()));
        let nested = tmp.join("Redis-8.0.0-Windows-x64-msys2");
        std::fs::create_dir_all(nested.join("etc")).unwrap();
        std::fs::write(nested.join("redis-server.exe"), b"exe").unwrap();
        std::fs::write(nested.join("msys-2.0.dll"), b"dll").unwrap();
        std::fs::write(nested.join("etc").join("redis.conf"), b"port 6379").unwrap();

        flatten_single_top_dir(&tmp).unwrap();

        assert!(tmp.join("redis-server.exe").is_file());
        assert!(tmp.join("msys-2.0.dll").is_file());
        assert!(tmp.join("etc").join("redis.conf").is_file());
        assert!(!nested.exists());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}

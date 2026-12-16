use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use crate::state::AppState;

const PORTABLE_REDIS_ZIP_URL: &str =
    "https://github.com/tporadowski/redis/releases/download/v5.0.14.1/Redis-x64-5.0.14.1.zip";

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

/// Downloads & extracts a lightweight portable Windows Redis binary on demand (~4 MB),
/// deleting the installer ZIP immediately after extraction.
pub async fn ensure_redis_installed() -> Result<PathBuf, String> {
    if let Some(existing) = find_redis_binary() {
        return Ok(existing);
    }
    let dest = redis_base_dir();
    std::fs::create_dir_all(&dest)
        .map_err(|e| format!("Failed creating Redis dir {}: {e}", dest.display()))?;
    crate::cleanup::preflight_disk_space(&dest, 50 * 1024 * 1024, "Portable Redis installation")?;

    let zip_path = crate::cleanup::canonical_download_cache_dir().join("dockpanel-redis-win64.zip");
    if let Err(e) = crate::downloads::download_with_progress(PORTABLE_REDIS_ZIP_URL, &zip_path, 120, |_| {}).await {
        let _ = std::fs::remove_file(&zip_path);
        return Err(format!("Failed downloading portable Redis: {e}"));
    }

    let zc = zip_path.clone();
    let dc = dest.clone();
    let extract = tokio::task::spawn_blocking(move || crate::files::unzip_to_dir_native(&zc, &dc))
        .await
        .map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&zip_path);
    extract.map_err(|e| format!("Failed extracting portable Redis: {e}"))?;

    // Slim non-runtime docs/pdb files if present
    for junk in ["redis.windows-service.conf", "Windows Service Documentation.docx", "Redis on Windows.docx"] {
        let _ = std::fs::remove_file(dest.join(junk));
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
}

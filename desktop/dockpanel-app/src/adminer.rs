use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::state::AppState;

const ADMINER_PHP_URL: &str = "https://www.adminer.org/latest.php";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminerSessionPayload {
    pub engine: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub database: String,
    pub sqlite_path: Option<String>,
    pub expires_unix: i64,
}

pub struct AdminerWorker {
    pub child: Child,
    pub port: u16,
}

pub fn adminer_tools_dir(config_dir: &Path) -> PathBuf {
    crate::cleanup::local_app_data_root(config_dir).join("tools")
}

pub fn adminer_php_path(config_dir: &Path) -> PathBuf {
    adminer_tools_dir(config_dir).join("adminer.php")
}

pub fn adminer_sessions_dir(config_dir: &Path) -> PathBuf {
    adminer_tools_dir(config_dir).join("adminer-sessions")
}

/// Ensures official single-file `adminer.php` (~470 KB) is cached in `%LOCALAPPDATA%\DockPanel\tools\`.
pub async fn ensure_adminer_installed(config_dir: &Path) -> Result<PathBuf, String> {
    let dir = adminer_tools_dir(config_dir);
    fs::create_dir_all(&dir).map_err(|e| format!("Failed creating tools dir: {e}"))?;
    let path = adminer_php_path(config_dir);
    if path.is_file() && fs::metadata(&path).map(|m| m.len()).unwrap_or(0) > 100_000 {
        return Ok(path);
    }
    crate::cleanup::preflight_disk_space(&dir, 10 * 1024 * 1024, "Adminer download")?;
    crate::downloads::download_with_progress(ADMINER_PHP_URL, &path, 90, |_| {}).await?;
    let head = fs::read(&path).unwrap_or_default();
    if head.len() < 100_000 || !head.starts_with(b"<?php") {
        let _ = fs::remove_file(&path);
        return Err("Downloaded Adminer file failed integrity verification".to_string());
    }
    Ok(path)
}

fn ensure_adminer_wrapper(config_dir: &Path) -> Result<PathBuf, String> {
    let dir = adminer_tools_dir(config_dir);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let wrapper = dir.join("index.php");
    const WRAPPER_PHP: &str = r#"<?php
// DockPanel Desktop loopback-only Adminer auto-login wrapper
$GLOBALS['_dp_adminer_auto_login'] = false;
$sessionsDir = __DIR__ . DIRECTORY_SEPARATOR . 'adminer-sessions';
if (
    ($_SERVER['REQUEST_METHOD'] ?? 'GET') === 'GET'
    && !empty($_GET['dp_token'])
    && is_string($_GET['dp_token'])
    && preg_match('/^[a-f0-9]{32,64}$/', $_GET['dp_token'])
) {
    $sf = $sessionsDir . DIRECTORY_SEPARATOR . $_GET['dp_token'] . '.json';
    if (is_file($sf)) {
        $raw = @file_get_contents($sf);
        @unlink($sf); // One-time nonce consumption
        $data = json_decode((string)$raw, true);
        if (is_array($data) && isset($data['expires_unix']) && time() <= (int)$data['expires_unix']) {
            $engine = (string)($data['engine'] ?? '');
            $driver = ($engine === 'sqlite') ? 'sqlite' : 'server';
            $server = ($driver === 'sqlite') ? '' : ((string)($data['host'] ?? '') . ':' . (int)($data['port'] ?? 0));
            $db = ($driver === 'sqlite') ? (string)($data['sqlite_path'] ?? '') : (string)($data['database'] ?? '');
            $_POST = [
                'auth' => [
                    'driver' => $driver,
                    'server' => $server,
                    'username' => (string)($data['username'] ?? ''),
                    'password' => (string)($data['password'] ?? ''),
                    'db' => $db,
                ],
            ];
            $GLOBALS['_dp_adminer_auto_login'] = true;
        }
    }
}
function adminer_object() {
    if (class_exists(\Adminer\Adminer::class, false)) {
        // Adminer 5+ / 6+ defines Adminer in namespace Adminer and enforces verifyLoginToken().
        return new class extends \Adminer\Adminer {
            public function name() { return 'DockPanel Adminer'; }
            public function login($login, $password) { return true; }
            public function verifyLoginToken() { return empty($GLOBALS['_dp_adminer_auto_login']); }
        };
    }
    // Adminer 4.x fallback (global namespace).
    return new class extends \Adminer {
        public function name() { return 'DockPanel Adminer'; }
        public function login($login, $password) { return true; }
    };
}
require __DIR__ . DIRECTORY_SEPARATOR . 'adminer.php';
"#;
    let needs = fs::read_to_string(&wrapper)
        .map(|s| s != WRAPPER_PHP)
        .unwrap_or(true);
    if needs {
        fs::write(&wrapper, WRAPPER_PHP).map_err(|e| format!("Failed writing Adminer wrapper: {e}"))?;
    }
    Ok(wrapper)
}

/// Issues a short-lived one-time nonce file (5-minute TTL) for auto-authenticated Adminer launch.
pub fn issue_adminer_token(
    config_dir: &Path,
    payload: &AdminerSessionPayload,
) -> Result<String, String> {
    let dir = adminer_sessions_dir(config_dir);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    // Prune any expired session files opportunistically
    let now = chrono::Utc::now().timestamp();
    if let Ok(rd) = fs::read_dir(&dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_file() {
                let expired = fs::read_to_string(&p)
                    .ok()
                    .and_then(|s| serde_json::from_str::<AdminerSessionPayload>(&s).ok())
                    .map(|sess| now > sess.expires_unix)
                    .unwrap_or(true);
                if expired {
                    let _ = fs::remove_file(&p);
                }
            }
        }
    }

    let token = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
    let file = dir.join(format!("{token}.json"));
    let json = serde_json::to_string(payload).map_err(|e| e.to_string())?;
    fs::write(&file, json).map_err(|e| format!("Failed writing Adminer session token: {e}"))?;
    Ok(token)
}

pub fn ensure_adminer_worker_port(state: &AppState) -> Result<u16, String> {
    ensure_adminer_wrapper(&state.config_dir)?;
    {
        let mut guard = state
            .adminer_worker
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(w) = guard.as_mut() {
            if matches!(w.child.try_wait(), Ok(None)) {
                return Ok(w.port);
            }
            *guard = None;
        }
    }
    let php_exe = crate::state::find_php_binary(None)
        .ok_or_else(|| "No PHP runtime installed; install any PHP version to launch Adminer".to_string())?;
    let dir = adminer_tools_dir(&state.config_dir);

    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))
        .map_err(|e| format!("Failed reserving loopback port for Adminer: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    drop(listener);

    let mut cmd = Command::new(&php_exe);
    cmd.args([
        "-d",
        "upload_max_filesize=256M",
        "-d",
        "post_max_size=256M",
        "-d",
        "memory_limit=256M",
        "-S",
        &format!("127.0.0.1:{port}"),
        "-t",
        &dir.to_string_lossy(),
    ])
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }

    let child = cmd
        .spawn()
        .map_err(|e| format!("Failed starting Adminer PHP server: {e}"))?;
    state.attach_child_to_job(&child);

    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(80));
    }

    if let Ok(mut guard) = state.adminer_worker.lock() {
        *guard = Some(AdminerWorker { child, port });
    }
    Ok(port)
}

pub fn stop_adminer_worker(state: &AppState) {
    let taken = state.adminer_worker.lock().ok().and_then(|mut g| g.take());
    if let Some(mut w) = taken {
        let _ = w.child.kill();
        let _ = w.child.wait();
    }
}

pub async fn create_adminer_launch_url(
    state: &AppState,
    engine: &str,
    db_name: &str,
    sqlite_path: Option<String>,
) -> Result<String, String> {
    ensure_adminer_installed(&state.config_dir).await?;
    let port = ensure_adminer_worker_port(state)?;
    let mdb_port = state.get_mariadb_port().unwrap_or(3306);
    let payload = AdminerSessionPayload {
        engine: engine.to_string(),
        host: "127.0.0.1".to_string(),
        port: mdb_port,
        username: if engine == "sqlite" {
            String::new()
        } else {
            "root".to_string()
        },
        password: String::new(),
        database: db_name.to_string(),
        sqlite_path,
        expires_unix: chrono::Utc::now().timestamp() + 300,
    };
    let token = issue_adminer_token(&state.config_dir, &payload)?;
    Ok(format!("http://127.0.0.1:{port}/index.php?dp_token={token}"))
}

#[allow(dead_code)]
fn _unused_map_hint(_: HashMap<String, String>) {}

#[cfg(test)]
mod tests {
    use super::*;

    struct Guard(PathBuf);
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn test_issue_adminer_token_writes_and_prunes_expired() {
        let tmp = std::env::temp_dir().join(format!("dockpanel_adm_{}", uuid::Uuid::new_v4()));
        let _g = Guard(tmp.clone());
        let expired = AdminerSessionPayload {
            engine: "mariadb".into(),
            host: "127.0.0.1".into(),
            port: 3306,
            username: "root".into(),
            password: String::new(),
            database: "old_db".into(),
            sqlite_path: None,
            expires_unix: 1000,
        };
        let old_tok = issue_adminer_token(&tmp, &expired).unwrap();
        assert!(adminer_sessions_dir(&tmp).join(format!("{old_tok}.json")).is_file());

        let fresh = AdminerSessionPayload {
            expires_unix: chrono::Utc::now().timestamp() + 300,
            database: "fresh_db".into(),
            ..expired
        };
        let new_tok = issue_adminer_token(&tmp, &fresh).unwrap();
        assert!(!adminer_sessions_dir(&tmp).join(format!("{old_tok}.json")).exists());
        assert!(adminer_sessions_dir(&tmp).join(format!("{new_tok}.json")).is_file());
        assert_eq!(new_tok.len(), 64);
    }

    #[test]
    fn test_ensure_adminer_wrapper_supports_namespaced_and_legacy_adminer() {
        let tmp = std::env::temp_dir().join(format!("dockpanel_adm_wrap_{}", uuid::Uuid::new_v4()));
        let _g = Guard(tmp.clone());
        let dir = adminer_tools_dir(&tmp);
        fs::create_dir_all(&dir).unwrap();
        let wrapper = dir.join("index.php");
        fs::write(&wrapper, "<?php // stale wrapper\n").unwrap();

        let written = ensure_adminer_wrapper(&tmp).unwrap();
        assert_eq!(written, wrapper);
        let content = fs::read_to_string(&wrapper).unwrap();
        assert!(content.contains(r"class_exists(\Adminer\Adminer::class, false)"));
        assert!(content.contains(r"new class extends \Adminer\Adminer"));
        assert!(content.contains(r"new class extends \Adminer {"));
        assert!(content.contains("function verifyLoginToken()"));
        assert!(content.contains("_dp_adminer_auto_login"));
        assert!(!content.contains("extends Adminer {"));

        // Second call is idempotent and preserves contents.
        ensure_adminer_wrapper(&tmp).unwrap();
        assert_eq!(fs::read_to_string(&wrapper).unwrap(), content);
    }
}

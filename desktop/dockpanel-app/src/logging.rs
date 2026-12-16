//! Unified rotating logging pipeline for DockPanel Desktop.
//!
//! All Desktop log sinks live under `<config_dir>/logs/`:
//! - `desktop.log`          — Rust backend warnings/errors + forwarded frontend errors (`POST /api/client-logs`)
//! - `desktop_activity.log` — High-level user & lifecycle activity trail
//! - `webview_console.log`  — WebView IPC console/error channel
//! - `desktop_panic.log`    — Uncaught panic records (never written to CWD)
//! - `<domain>.{access,php_errors,php_worker,app}.log` — Per-site runtime logs
//!
//! Every writer uses size-based rotation (`<file>.log` -> `<file>.log.1`) and
//! uniform `[RFC3339-UTC] [LEVEL] [component] message` lines.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

pub const DEFAULT_MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;

/// Per-site log filename suffixes (including `.1` rotated archives) shared with `cleanup.rs`.
pub const SITE_LOG_SUFFIXES: &[&str] = &[
    ".access.log",
    ".php_errors.log",
    ".php_worker.log",
    ".app.log",
    ".tunnel.log",
    ".access.log.1",
    ".php_errors.log.1",
    ".php_worker.log.1",
    ".app.log.1",
    ".tunnel.log.1",
];

static CONFIG_DIR: OnceLock<Mutex<PathBuf>> = OnceLock::new();

pub fn default_config_dir() -> PathBuf {
    let app_data = std::env::var("APPDATA")
        .unwrap_or_else(|_| std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into()));
    PathBuf::from(app_data).join("DockPanel")
}

/// Initializes or updates the active Desktop config directory used by global `logging::{info,warn,error,log_panic}` calls.
pub fn init(config_dir: &Path) {
    let lock = CONFIG_DIR.get_or_init(|| Mutex::new(config_dir.to_path_buf()));
    if let Ok(mut guard) = lock.lock() {
        *guard = config_dir.to_path_buf();
    }
    let _ = fs::create_dir_all(logs_dir(config_dir));
}

pub fn active_config_dir() -> PathBuf {
    CONFIG_DIR
        .get()
        .and_then(|m| m.lock().ok().map(|g| g.clone()))
        .unwrap_or_else(default_config_dir)
}

pub fn logs_dir(config_dir: &Path) -> PathBuf {
    config_dir.join("logs")
}

pub fn desktop_log_path(config_dir: &Path) -> PathBuf {
    logs_dir(config_dir).join("desktop.log")
}

pub fn activity_log_path(config_dir: &Path) -> PathBuf {
    logs_dir(config_dir).join("desktop_activity.log")
}

pub fn webview_log_path(config_dir: &Path) -> PathBuf {
    logs_dir(config_dir).join("webview_console.log")
}

pub fn panic_log_path(config_dir: &Path) -> PathBuf {
    logs_dir(config_dir).join("desktop_panic.log")
}

/// Canonical registry of Desktop-level log files shared by `/api/logs/sizes`, `/api/logs/truncate`,
/// `/api/logs`, and storage cleanup accounting.
pub fn known_desktop_log_files(config_dir: &Path) -> Vec<(&'static str, PathBuf)> {
    vec![
        ("Desktop Runtime Log", desktop_log_path(config_dir)),
        ("Desktop Activity Log", activity_log_path(config_dir)),
        ("WebView Console Log", webview_log_path(config_dir)),
        ("Desktop Panic Log", panic_log_path(config_dir)),
    ]
}

/// Computes the single rotated backup path `<path>.1` (e.g. `desktop.log` -> `desktop.log.1`).
pub fn rotated_path(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".1");
    PathBuf::from(os)
}

/// Formats a single structured log line as `[RFC3339-UTC] [LEVEL] [component] message`.
pub fn format_log_line(level: &str, component: &str, message: &str) -> String {
    let ts = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let lvl = level.trim().to_ascii_uppercase();
    let comp = component.trim();
    let single_line = message.replace(['\r', '\n'], " ");
    format!("[{ts}] [{lvl}] [{comp}] {single_line}")
}

/// Opens `path` for appending, rotating `path` -> `path.1` when the file size reaches `max_bytes`.
pub fn open_rotating_append(path: &Path, max_bytes: u64) -> Option<fs::File> {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if max_bytes > 0 {
        if let Ok(meta) = fs::metadata(path) {
            if meta.len() >= max_bytes {
                let backup = rotated_path(path);
                let _ = fs::remove_file(&backup);
                if fs::rename(path, &backup).is_err() {
                    // Fallback when another handle momentarily holds the file on Windows
                    let _ = fs::write(path, "");
                }
            }
        }
    }
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .ok()
}

/// Appends one line to `path` using universal size rotation (`DEFAULT_MAX_LOG_BYTES` if `max_bytes == 0`).
pub fn append_rotating_line(path: &Path, line: &str, max_bytes: u64) {
    let limit = if max_bytes == 0 {
        DEFAULT_MAX_LOG_BYTES
    } else {
        max_bytes
    };
    if let Some(mut f) = open_rotating_append(path, limit) {
        let _ = writeln!(f, "{line}");
    }
}

/// Writes a formatted `[RFC3339-UTC] [LEVEL] [component] message` entry into `<config_dir>/logs/desktop.log`.
pub fn log_to(config_dir: &Path, level: &str, component: &str, message: &str) {
    let line = format_log_line(level, component, message);
    append_rotating_line(&desktop_log_path(config_dir), &line, DEFAULT_MAX_LOG_BYTES);
}

#[allow(dead_code)]
pub fn info(component: &str, message: &str) {
    log_to(&active_config_dir(), "INFO", component, message);
}

pub fn warn(component: &str, message: &str) {
    log_to(&active_config_dir(), "WARN", component, message);
}

pub fn error(component: &str, message: &str) {
    log_to(&active_config_dir(), "ERROR", component, message);
}

pub fn log_panic(message: &str) {
    let cfg = active_config_dir();
    let line = format_log_line("PANIC", "panic", message);
    append_rotating_line(&panic_log_path(&cfg), &line, DEFAULT_MAX_LOG_BYTES);
    append_rotating_line(&desktop_log_path(&cfg), &line, DEFAULT_MAX_LOG_BYTES);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_rfc3339_utc_structured_log_line() {
        let line = format_log_line("warn", "router", "port 80 busy\nretry");
        assert!(line.starts_with('['));
        assert!(line.contains("Z] [WARN] [router] port 80 busy retry"));
    }

    #[test]
    fn rotates_log_file_to_dot_1_without_losing_history() {
        let tmp = std::env::temp_dir().join(format!("dp_log_rot_{}", uuid::Uuid::new_v4()));
        let log_path = desktop_log_path(&tmp);
        append_rotating_line(&log_path, "first-chunk-of-bytes-0123456789", 24);
        assert!(log_path.is_file());
        assert!(!rotated_path(&log_path).exists());

        // Second write observes len >= 24 and rotates to desktop.log.1
        append_rotating_line(&log_path, "second-chunk", 24);
        let backup = rotated_path(&log_path);
        assert!(backup.is_file(), "expected rotated backup file {}", backup.display());
        assert!(fs::read_to_string(&backup).unwrap().contains("first-chunk-of-bytes"));
        assert!(fs::read_to_string(&log_path).unwrap().contains("second-chunk"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn known_desktop_log_registry_lives_under_logs_dir_without_dead_global_php_log() {
        let tmp = std::env::temp_dir().join(format!("dp_log_reg_{}", uuid::Uuid::new_v4()));
        let files = known_desktop_log_files(&tmp);
        assert_eq!(files.len(), 4);
        for (_, p) in &files {
            assert_eq!(p.parent(), Some(logs_dir(&tmp).as_path()));
            assert_ne!(
                p.file_name().and_then(|s| s.to_str()),
                Some("php_errors.log"),
                "legacy dead global php_errors.log must not appear in registry"
            );
        }
    }
}

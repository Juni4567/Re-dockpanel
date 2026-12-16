use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

use crate::state::AppState;

const MAX_PROCESS_LOG_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SiteProcessSpec {
    pub id: String,
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub cwd_rel: String,
    #[serde(default)]
    pub auto_start: bool,
    #[serde(default = "default_true")]
    pub restart_on_crash: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SiteProcessRuntimeView {
    pub id: String,
    pub name: String,
    pub command: String,
    pub cwd_rel: String,
    pub auto_start: bool,
    pub restart_on_crash: bool,
    pub status: String,
    pub pid: Option<u32>,
    pub started_at: Option<String>,
}

pub struct RunningSiteProcess {
    pub child: Child,
    pub pid: u32,
    pub started_at: String,
}

/// Validates a per-site background command (rejects shell chaining metacharacters).
pub fn validate_process_command(command: &str) -> Result<Vec<String>, String> {
    let trimmed = command.trim();
    if trimmed.is_empty() || trimmed.len() > 300 {
        return Err("Process command must be 1–300 characters".to_string());
    }
    if trimmed.contains([';', '|', '&', '`', '\n', '\r', '>', '<']) {
        return Err("Process command must not contain shell chaining/redirection operators (;, |, &, >, <)".to_string());
    }
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    for ch in trimmed.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            c if c.is_whitespace() && !in_quotes => {
                if !current.is_empty() {
                    parts.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        parts.push(current);
    }
    if parts.is_empty() {
        return Err("Process command is empty".to_string());
    }
    let bin = parts[0].to_ascii_lowercase();
    let allowed = [
        "php",
        "php.exe",
        "node",
        "node.exe",
        "npm",
        "npm.cmd",
        "npx",
        "npx.cmd",
        "pnpm",
        "yarn",
        "bun",
        "composer",
        "wp",
    ];
    if !allowed.iter().any(|a| *a == bin) {
        return Err(format!(
            "Unsupported process executable '{}'. Allowed: php, node, npm, npx, pnpm, yarn, bun, composer, wp",
            parts[0]
        ));
    }
    Ok(parts)
}

/// Returns framework-aware 1-click process presets for a site.
pub fn process_presets_for_site(runtime: &str, php_preset: Option<&str>) -> Vec<serde_json::Value> {
    match (runtime, php_preset) {
        ("php", Some("laravel")) => vec![
            serde_json::json!({ "name": "Laravel Queue Worker", "command": "php artisan queue:work --tries=3 --sleep=3" }),
            serde_json::json!({ "name": "Laravel Scheduler", "command": "php artisan schedule:work" }),
            serde_json::json!({ "name": "Vite Dev Server", "command": "npm run dev" }),
        ],
        ("php", Some("wordpress")) => vec![
            serde_json::json!({ "name": "WP Cron Runner", "command": "php wp-cron.php" }),
            serde_json::json!({ "name": "Theme Asset Watcher", "command": "npm run dev" }),
        ],
        ("node", _) => vec![
            serde_json::json!({ "name": "Dev Watcher", "command": "npm run dev" }),
            serde_json::json!({ "name": "Background Worker", "command": "npm run worker" }),
        ],
        _ => vec![
            serde_json::json!({ "name": "Dev Watcher", "command": "npm run dev" }),
        ],
    }
}

pub fn process_log_path(config_dir: &Path, domain: &str, proc_id: &str) -> PathBuf {
    let clean_dom = domain.trim().to_ascii_lowercase();
    let clean_id: String = proc_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    crate::logging::logs_dir(config_dir).join(format!("{}.proc-{}.log", clean_dom, clean_id))
}

fn map_key(domain: &str, proc_id: &str) -> String {
    format!("{}::{}", domain.trim().to_ascii_lowercase(), proc_id.trim())
}

pub fn list_site_processes(state: &AppState, site_id: &str) -> Result<Vec<SiteProcessRuntimeView>, String> {
    let site = state
        .get_site(site_id)
        .ok_or_else(|| "Site not found".to_string())?;
    let mut running_guard = state.site_bg_processes.lock().unwrap();
    let mut out = Vec::with_capacity(site.background_processes.len());

    for spec in &site.background_processes {
        let key = map_key(&site.domain, &spec.id);
        let mut status = "stopped".to_string();
        let mut pid = None;
        let mut started_at = None;
        if let Some(entry) = running_guard.get_mut(&key) {
            match entry.child.try_wait() {
                Ok(Some(exit)) => {
                    status = if exit.success() { "stopped" } else { "crashed" }.to_string();
                    running_guard.remove(&key);
                }
                Ok(None) | Err(_) => {
                    status = "running".to_string();
                    pid = Some(entry.pid);
                    started_at = Some(entry.started_at.clone());
                }
            }
        }
        out.push(SiteProcessRuntimeView {
            id: spec.id.clone(),
            name: spec.name.clone(),
            command: spec.command.clone(),
            cwd_rel: spec.cwd_rel.clone(),
            auto_start: spec.auto_start,
            restart_on_crash: spec.restart_on_crash,
            status,
            pid,
            started_at,
        });
    }
    Ok(out)
}

pub fn start_site_process(
    state: &AppState,
    site_id: &str,
    proc_id: &str,
) -> Result<SiteProcessRuntimeView, String> {
    let site = state
        .get_site(site_id)
        .ok_or_else(|| "Site not found".to_string())?;
    let spec = site
        .background_processes
        .iter()
        .find(|p| p.id == proc_id)
        .cloned()
        .ok_or_else(|| "Process definition not found".to_string())?;

    let parts = validate_process_command(&spec.command)?;
    let site_dir = state.site_dir(&site);
    let work_dir = if spec.cwd_rel.trim().is_empty() {
        site_dir.clone()
    } else {
        crate::files::resolve_safe_path(&site_dir, &spec.cwd_rel)?
    };
    if !work_dir.is_dir() {
        return Err(format!("Working directory '{}' does not exist", work_dir.display()));
    }

    // Stop any previous instance cleanly first
    let _ = stop_site_process(state, &site.id, proc_id);

    let bin_lower = parts[0].to_ascii_lowercase();
    let (program, args): (PathBuf, Vec<String>) = if bin_lower == "php" || bin_lower == "php.exe" {
        let php_exe = crate::state::find_php_binary_exact(&site.php_version)
            .or_else(|| crate::state::find_php_binary(Some(&site.php_version)))
            .ok_or_else(|| format!("PHP {} binary not found", site.php_version))?;
        (php_exe, parts[1..].to_vec())
    } else if matches!(bin_lower.as_str(), "npm" | "npx" | "pnpm" | "yarn") && cfg!(windows) {
        (PathBuf::from("cmd.exe"), {
            let mut v = vec!["/C".to_string()];
            v.extend(parts.iter().cloned());
            v
        })
    } else {
        (PathBuf::from(&parts[0]), parts[1..].to_vec())
    };

    let log_path = process_log_path(&state.config_dir, &site.domain, &spec.id);
    let (stdout_cfg, stderr_cfg) = match crate::logging::open_rotating_append(&log_path, MAX_PROCESS_LOG_BYTES) {
        Some(f) => {
            let err_f = f.try_clone().ok();
            (
                Stdio::from(f),
                err_f.map(Stdio::from).unwrap_or_else(Stdio::null),
            )
        }
        None => (Stdio::null(), Stdio::null()),
    };

    let mut cmd = Command::new(&program);
    cmd.args(&args)
        .current_dir(&work_dir)
        .stdout(stdout_cfg)
        .stderr(stderr_cfg);

    if let Some(rport) = crate::redis_service::get_redis_port(state) {
        cmd.env("REDIS_HOST", "127.0.0.1")
            .env("REDIS_PORT", rport.to_string());
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }

    let child = cmd
        .spawn()
        .map_err(|e| format!("Failed starting process '{}' ({}): {e}", spec.name, program.display()))?;
    state.attach_child_to_job(&child);
    let pid = child.id();
    let started_at = chrono::Utc::now().to_rfc3339();
    let key = map_key(&site.domain, &spec.id);
    if let Ok(mut guard) = state.site_bg_processes.lock() {
        guard.insert(
            key,
            RunningSiteProcess {
                child,
                pid,
                started_at: started_at.clone(),
            },
        );
    }

    Ok(SiteProcessRuntimeView {
        id: spec.id,
        name: spec.name,
        command: spec.command,
        cwd_rel: spec.cwd_rel,
        auto_start: spec.auto_start,
        restart_on_crash: spec.restart_on_crash,
        status: "running".to_string(),
        pid: Some(pid),
        started_at: Some(started_at),
    })
}

pub fn stop_site_process(state: &AppState, site_id: &str, proc_id: &str) -> Result<bool, String> {
    let site = state
        .get_site(site_id)
        .ok_or_else(|| "Site not found".to_string())?;
    let key = map_key(&site.domain, proc_id);
    let removed = state
        .site_bg_processes
        .lock()
        .ok()
        .and_then(|mut g| g.remove(&key));
    if let Some(mut entry) = removed {
        let _ = entry.child.kill();
        let _ = entry.child.wait();
        Ok(true)
    } else {
        Ok(false)
    }
}

pub fn stop_all_processes_for_domain(
    map: &Arc<Mutex<HashMap<String, RunningSiteProcess>>>,
    domain: &str,
) {
    let prefix = format!("{}::", domain.trim().to_ascii_lowercase());
    let drained: Vec<RunningSiteProcess> = map
        .lock()
        .ok()
        .map(|mut g| {
            let keys: Vec<String> = g.keys().filter(|k| k.starts_with(&prefix)).cloned().collect();
            keys.into_iter().filter_map(|k| g.remove(&k)).collect()
        })
        .unwrap_or_default();
    for mut p in drained {
        let _ = p.child.kill();
        let _ = p.child.wait();
    }
}

pub fn stop_all_background_processes(map: &Arc<Mutex<HashMap<String, RunningSiteProcess>>>) {
    let drained: Vec<RunningSiteProcess> = map
        .lock()
        .ok()
        .map(|mut g| g.drain().map(|(_, v)| v).collect())
        .unwrap_or_default();
    for mut p in drained {
        let _ = p.child.kill();
        let _ = p.child.wait();
    }
}

pub fn read_process_log_tail(config_dir: &Path, domain: &str, proc_id: &str, lines: usize) -> Vec<String> {
    let path = process_log_path(config_dir, domain, proc_id);
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let all: Vec<String> = raw.lines().map(String::from).collect();
    let keep = lines.clamp(1, 500);
    if all.len() <= keep {
        all
    } else {
        all[all.len() - keep..].to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_validate_process_command_blocks_shell_injection_and_allows_dev_runners() {
        assert!(validate_process_command("php artisan queue:work --tries=3").is_ok());
        assert!(validate_process_command("npm run dev").is_ok());
        assert!(validate_process_command("php artisan queue:work && calc.exe").is_err());
        assert!(validate_process_command("php artisan queue:work; rm -rf /").is_err());
        assert!(validate_process_command("powershell -Command whoami").is_err());
        assert!(validate_process_command("").is_err());
    }
}

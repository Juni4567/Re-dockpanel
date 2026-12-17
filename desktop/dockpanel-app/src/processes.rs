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

/// Returns `true` if `command` invokes `php` or `php.exe` (matching `start_site_process`).
pub fn is_php_process_command(command: &str) -> bool {
    validate_process_command(command)
        .ok()
        .and_then(|parts| parts.into_iter().next())
        .map(|bin| bin.eq_ignore_ascii_case("php") || bin.eq_ignore_ascii_case("php.exe"))
        .unwrap_or(false)
}

/// Stops all currently running `php`/`php.exe` site background processes configured for
/// `php_branch`, returning `(site_id, proc_id)` pairs for processes that were alive.
pub fn stop_running_php_processes_for_branch(
    state: &AppState,
    php_branch: &str,
) -> Vec<(String, String)> {
    let target_branch = php_branch.trim();
    let mut candidates = Vec::new();
    for site in state.list_sites() {
        if site.php_version.trim() != target_branch {
            continue;
        }
        for spec in &site.background_processes {
            if is_php_process_command(&spec.command) {
                candidates.push((site.id.clone(), site.domain.clone(), spec.id.clone()));
            }
        }
    }
    if candidates.is_empty() {
        return Vec::new();
    }

    let mut stopped = Vec::new();
    let mut children_to_kill = Vec::new();
    if let Ok(mut guard) = state.site_bg_processes.lock() {
        for (site_id, domain, proc_id) in candidates {
            let key = map_key(&domain, &proc_id);
            if let Some(mut entry) = guard.remove(&key) {
                let alive = matches!(entry.child.try_wait(), Ok(None));
                children_to_kill.push(entry);
                if alive {
                    stopped.push((site_id, proc_id));
                }
            }
        }
    }

    for mut entry in children_to_kill {
        let _ = entry.child.kill();
        let _ = entry.child.wait();
    }

    stopped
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
    let mut running_guard = state
        .site_bg_processes
        .lock()
        .unwrap_or_else(|e| e.into_inner());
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
    let _ = stop_running_processes_for_domain(map, domain);
}

/// Stops all background processes registered under `domain` and returns the `proc_id`s
/// that were alive right before termination so they can be restarted after a domain rename.
pub fn stop_running_processes_for_domain(
    map: &Arc<Mutex<HashMap<String, RunningSiteProcess>>>,
    domain: &str,
) -> Vec<String> {
    let prefix = format!("{}::", domain.trim().to_ascii_lowercase());
    let drained: Vec<(String, RunningSiteProcess)> = {
        let mut g = map.lock().unwrap_or_else(|e| e.into_inner());
        let keys: Vec<String> = g.keys().filter(|k| k.starts_with(&prefix)).cloned().collect();
        keys.into_iter()
            .filter_map(|k| g.remove(&k).map(|proc_entry| (k, proc_entry)))
            .collect()
    };
    let mut was_alive = Vec::new();
    for (key, mut p) in drained {
        if matches!(p.child.try_wait(), Ok(None)) {
            if let Some(proc_id) = key.strip_prefix(&prefix) {
                was_alive.push(proc_id.to_string());
            }
        }
        let _ = p.child.kill();
        let _ = p.child.wait();
    }
    was_alive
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

    fn spawn_test_child(alive: bool) -> Child {
        let mut cmd = if cfg!(windows) {
            if alive {
                let mut c = Command::new("ping");
                c.args(["-n", "30", "127.0.0.1"]);
                c
            } else {
                let mut c = Command::new("cmd");
                c.args(["/C", "exit", "0"]);
                c
            }
        } else if alive {
            let mut c = Command::new("sleep");
            c.arg("30");
            c
        } else {
            Command::new("true")
        };
        cmd.stdout(Stdio::null()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let mut child = cmd.spawn().unwrap();
        if !alive {
            let _ = child.wait();
        }
        child
    }

    #[test]
    fn is_php_process_command_matches_php_and_php_exe_only() {
        assert!(is_php_process_command("php artisan queue:work --tries=3"));
        assert!(is_php_process_command("php.exe wp-cron.php"));
        assert!(is_php_process_command("  PHP  artisan schedule:work"));
        assert!(is_php_process_command("\"php.exe\" script.php"));
        assert!(!is_php_process_command("npm run dev"));
        assert!(!is_php_process_command("node server.js"));
        assert!(!is_php_process_command("composer install"));
        assert!(!is_php_process_command("wp cron event run"));
    }

    #[test]
    fn stop_running_php_processes_for_branch_stops_only_matching_live_php_processes() {
        let tmp = std::env::temp_dir().join(format!("dockpanel_proc_php_{}", uuid::Uuid::new_v4()));
        let state = AppState::new_with_dirs(tmp.join("cfg"), tmp.join("sites"));

        let site_84 = state.create_site("app84.local", Some("8.4")).unwrap();
        let site_83 = state.create_site("app83.local", Some("8.3")).unwrap();

        let p_php_live = state
            .add_site_process(&site_84.id, "Queue", "php artisan queue:work", "", false, true)
            .unwrap();
        let p_npm_live = state
            .add_site_process(&site_84.id, "Vite", "npm run dev", "", false, true)
            .unwrap();
        let p_php_dead = state
            .add_site_process(&site_84.id, "Cron", "php.exe wp-cron.php", "", false, true)
            .unwrap();
        let p_other_branch = state
            .add_site_process(&site_83.id, "Queue83", "php artisan queue:work", "", false, true)
            .unwrap();

        {
            let mut guard = state.site_bg_processes.lock().unwrap();
            let c1 = spawn_test_child(true);
            let pid1 = c1.id();
            guard.insert(
                map_key(&site_84.domain, &p_php_live.id),
                RunningSiteProcess {
                    child: c1,
                    pid: pid1,
                    started_at: "2026-12-17T00:00:00Z".to_string(),
                },
            );
            let c2 = spawn_test_child(true);
            let pid2 = c2.id();
            guard.insert(
                map_key(&site_84.domain, &p_npm_live.id),
                RunningSiteProcess {
                    child: c2,
                    pid: pid2,
                    started_at: "2026-12-17T00:00:00Z".to_string(),
                },
            );
            let c3 = spawn_test_child(false);
            let pid3 = c3.id();
            guard.insert(
                map_key(&site_84.domain, &p_php_dead.id),
                RunningSiteProcess {
                    child: c3,
                    pid: pid3,
                    started_at: "2026-12-17T00:00:00Z".to_string(),
                },
            );
            let c4 = spawn_test_child(true);
            let pid4 = c4.id();
            guard.insert(
                map_key(&site_83.domain, &p_other_branch.id),
                RunningSiteProcess {
                    child: c4,
                    pid: pid4,
                    started_at: "2026-12-17T00:00:00Z".to_string(),
                },
            );
        }

        let stopped = stop_running_php_processes_for_branch(&state, "8.4");
        assert_eq!(stopped, vec![(site_84.id.clone(), p_php_live.id.clone())]);

        {
            let guard = state.site_bg_processes.lock().unwrap();
            assert!(!guard.contains_key(&map_key(&site_84.domain, &p_php_live.id)));
            assert!(!guard.contains_key(&map_key(&site_84.domain, &p_php_dead.id)));
            assert!(guard.contains_key(&map_key(&site_84.domain, &p_npm_live.id)));
            assert!(guard.contains_key(&map_key(&site_83.domain, &p_other_branch.id)));
        }

        stop_all_background_processes(&state.site_bg_processes);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}

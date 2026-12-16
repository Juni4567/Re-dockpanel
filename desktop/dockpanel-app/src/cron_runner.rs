use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::Command;

use crate::state::AppState;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalCronJob {
    pub hook: String,
    pub next_run_ts: i64,
    pub next_run_iso: String,
    pub overdue: bool,
    pub schedule: String,
    pub source: String,
}

/// Parses JSON array produced by the WordPress cron inspection snippet into typed jobs.
pub fn parse_wp_cron_json(raw_json: &str, now_unix: i64) -> Vec<LocalCronJob> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(raw_json) else {
        return Vec::new();
    };
    let Some(arr) = val.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in arr {
        let Some(hook) = item.get("hook").and_then(|v| v.as_str()) else {
            continue;
        };
        let ts = item.get("timestamp").and_then(|v| v.as_i64()).unwrap_or(0);
        let schedule = item
            .get("schedule")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("once")
            .to_string();
        let next_run_iso = chrono::DateTime::from_timestamp(ts, 0)
            .map(|dt| dt.to_rfc3339())
            .unwrap_or_default();
        out.push(LocalCronJob {
            hook: hook.to_string(),
            next_run_ts: ts,
            next_run_iso,
            overdue: ts > 0 && ts <= now_unix,
            schedule,
            source: "wp-cron".to_string(),
        });
    }
    out.sort_by_key(|j| j.next_run_ts);
    out
}

fn run_php_inline(php_exe: &Path, site_dir: &Path, code: &str) -> Result<String, String> {
    let mut cmd = Command::new(php_exe);
    cmd.args(["-d", "display_errors=0", "-r", code])
        .current_dir(site_dir);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let out = cmd
        .output()
        .map_err(|e| format!("Failed running PHP cron helper: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if out.status.success() {
        Ok(stdout)
    } else {
        Err(if !stderr.is_empty() { stderr } else { stdout })
    }
}

pub fn inspect_site_local_crons(state: &AppState, site_id: &str) -> Result<serde_json::Value, String> {
    let site = state
        .get_site(site_id)
        .ok_or_else(|| "Site not found".to_string())?;
    let site_dir = state.site_dir(&site);
    let php_exe = crate::state::find_php_binary_exact(&site.php_version)
        .or_else(|| crate::state::find_php_binary(Some(&site.php_version)));

    if site_dir.join("wp-load.php").is_file() {
        let Some(php) = php_exe else {
            return Ok(serde_json::json!({
                "kind": "wordpress",
                "enabled": site.local_cron_enabled,
                "jobs": [],
                "overdue_count": 0,
            }));
        };
        const INSPECT_WP_CRON: &str = r#"
define('WP_USE_THEMES', false);
@require_once getcwd() . '/wp-load.php';
$crons = function_exists('_get_cron_array') ? _get_cron_array() : [];
$out = [];
if (is_array($crons)) {
    foreach ($crons as $ts => $hooks) {
        if (!is_array($hooks)) continue;
        foreach ($hooks as $hook => $instances) {
            if (!is_array($instances)) continue;
            foreach ($instances as $sig => $meta) {
                $out[] = [
                    'hook' => (string)$hook,
                    'timestamp' => (int)$ts,
                    'schedule' => (string)($meta['schedule'] ?? 'once'),
                ];
            }
        }
    }
}
echo json_encode($out);
"#;
        let raw = run_php_inline(&php, &site_dir, INSPECT_WP_CRON).unwrap_or_else(|_| "[]".to_string());
        let jobs = parse_wp_cron_json(&raw, chrono::Utc::now().timestamp());
        let overdue_count = jobs.iter().filter(|j| j.overdue).count();
        return Ok(serde_json::json!({
            "kind": "wordpress",
            "enabled": site.local_cron_enabled,
            "jobs": jobs,
            "overdue_count": overdue_count,
        }));
    }

    if site_dir.join("artisan").is_file() {
        let mut jobs = Vec::new();
        if let Some(php) = php_exe {
            let mut cmd = Command::new(&php);
            cmd.args(["artisan", "schedule:list", "--no-ansi"])
                .current_dir(&site_dir);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x08000000);
            }
            if let Ok(out) = cmd.output() {
                let text = String::from_utf8_lossy(&out.stdout);
                for line in text.lines() {
                    let trimmed = line.trim();
                    if trimmed.is_empty() || trimmed.starts_with("No scheduled") {
                        continue;
                    }
                    jobs.push(LocalCronJob {
                        hook: trimmed.to_string(),
                        next_run_ts: 0,
                        next_run_iso: String::new(),
                        overdue: false,
                        schedule: "laravel".to_string(),
                        source: "artisan".to_string(),
                    });
                }
            }
        }
        return Ok(serde_json::json!({
            "kind": "laravel",
            "enabled": site.local_cron_enabled,
            "jobs": jobs,
            "overdue_count": 0,
        }));
    }

    Ok(serde_json::json!({
        "kind": "generic",
        "enabled": site.local_cron_enabled,
        "jobs": [],
        "overdue_count": 0,
    }))
}

/// Executes due WP-Cron hooks (or one named hook) or Laravel `artisan schedule:run`.
pub fn run_site_local_cron(
    state: &AppState,
    site_id: &str,
    hook: Option<&str>,
) -> Result<serde_json::Value, String> {
    let site = state
        .get_site(site_id)
        .ok_or_else(|| "Site not found".to_string())?;
    let site_dir = state.site_dir(&site);
    let php_exe = crate::state::find_php_binary_exact(&site.php_version)
        .or_else(|| crate::state::find_php_binary(Some(&site.php_version)))
        .ok_or_else(|| format!("PHP {} binary not found", site.php_version))?;

    if site_dir.join("wp-load.php").is_file() {
        let output = if let Some(h) = hook.map(str::trim).filter(|s| !s.is_empty()) {
            if !h.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '/' | '.')) {
                return Err("Invalid WP-Cron hook name".to_string());
            }
            let code = format!(
                "define('WP_USE_THEMES', false); require_once getcwd() . '/wp-load.php'; do_action('{}'); echo 'Ran hook {}';",
                h, h
            );
            run_php_inline(&php_exe, &site_dir, &code)?
        } else {
            let mut cmd = Command::new(&php_exe);
            cmd.arg(site_dir.join("wp-cron.php")).current_dir(&site_dir);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x08000000);
            }
            let out = cmd.output().map_err(|e| format!("Failed executing wp-cron.php: {e}"))?;
            let msg = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if msg.is_empty() {
                "Executed wp-cron.php for due WordPress events".to_string()
            } else {
                msg
            }
        };
        return Ok(serde_json::json!({ "ok": true, "output": output }));
    }

    if site_dir.join("artisan").is_file() {
        let mut cmd = Command::new(&php_exe);
        cmd.args(["artisan", "schedule:run", "--no-ansi"])
            .current_dir(&site_dir);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let out = cmd.output().map_err(|e| format!("Failed running artisan schedule:run: {e}"))?;
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        return Ok(serde_json::json!({ "ok": out.status.success(), "output": text }));
    }

    Err("No wp-cron.php or Laravel artisan scheduler found in this site".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_wp_cron_json_marks_overdue_and_sorts() {
        let raw = r#"[
            {"hook":"wp_scheduled_delete","timestamp":2000,"schedule":"daily"},
            {"hook":"wc_cleanup_sessions","timestamp":1000,"schedule":"hourly"}
        ]"#;
        let jobs = parse_wp_cron_json(raw, 1500);
        assert_eq!(jobs.len(), 2);
        assert_eq!(jobs[0].hook, "wc_cleanup_sessions");
        assert!(jobs[0].overdue);
        assert_eq!(jobs[1].hook, "wp_scheduled_delete");
        assert!(!jobs[1].overdue);
    }
}

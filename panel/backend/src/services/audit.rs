//! Unified audit trail recorder for DockPanel Cloud.
//!
//! Replaces back-to-back `activity::log_activity(...)` + `security_hardening::audit_log(...)`
//! call pairs across route handlers with a single concurrent write (`tokio::join!`) to both
//! `activity_logs` and the immutable `security_audit_log` (plus append-only daily file log),
//! and provides retention pruning for `/var/lib/dockpanel/audit/audit-YYYY-MM-DD.log`.

use chrono::NaiveDate;
use sqlx::PgPool;
use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use uuid::Uuid;

use crate::services::activity;
use crate::services::security_hardening::{self, GeoInfo};

pub const DEFAULT_AUDIT_DIR: &str = "/var/lib/dockpanel/audit";
pub const DEFAULT_AUDIT_RETENTION_DAYS: i64 = 90;

static LAST_PRUNE_EPOCH_DAY: AtomicI64 = AtomicI64::new(0);

/// Structured payload for recording an event into both the operational Activity feed
/// (`activity_logs`) and the immutable Security Audit trail (`security_audit_log` + file).
pub struct AuditRecord<'a> {
    pub user_id: Option<Uuid>,
    pub actor_email: &'a str,
    pub action: &'a str,
    pub audit_event_type: Option<&'a str>,
    pub target_type: Option<&'a str>,
    pub target_name: Option<&'a str>,
    pub details: Option<&'a str>,
    pub ip_address: Option<&'a str>,
    pub server_id: Option<Uuid>,
    pub geo: Option<&'a GeoInfo>,
    pub severity: &'a str,
    pub api_key_id: Option<Uuid>,
}

/// Records an event concurrently to `activity_logs` and `security_audit_log`.
pub async fn record(pool: &PgPool, ev: AuditRecord<'_>) {
    let audit_type = ev.audit_event_type.unwrap_or(ev.action);
    let email_opt = if ev.actor_email.is_empty() {
        None
    } else {
        Some(ev.actor_email)
    };

    let activity_fut = async {
        match ev.user_id {
            Some(uid) => {
                activity::log_activity_on_server(
                    pool,
                    uid,
                    ev.actor_email,
                    ev.action,
                    ev.target_type,
                    ev.target_name,
                    ev.details,
                    ev.ip_address,
                    ev.server_id,
                    ev.api_key_id,
                )
                .await;
            }
            None => {
                activity::log_activity_system(
                    pool,
                    ev.actor_email,
                    ev.action,
                    ev.target_type,
                    ev.target_name,
                    ev.details,
                    ev.ip_address,
                    ev.server_id,
                )
                .await;
            }
        }
    };

    let security_fut = security_hardening::audit_log(
        pool,
        audit_type,
        email_opt,
        ev.ip_address,
        ev.target_type,
        ev.target_name,
        ev.details,
        ev.geo,
        ev.severity,
        ev.api_key_id,
    );

    tokio::join!(activity_fut, security_fut);
}

/// Convenience helper for authenticated user actions replacing the common
/// `activity::log_activity(...)` + `security_hardening::audit_log(...)` pair.
#[allow(clippy::too_many_arguments)]
pub async fn record_user(
    pool: &PgPool,
    user_id: Uuid,
    user_email: &str,
    action: &str,
    target_type: Option<&str>,
    target_name: Option<&str>,
    details: Option<&str>,
    ip_address: Option<&str>,
    severity: &str,
    api_key_id: Option<Uuid>,
) {
    record(
        pool,
        AuditRecord {
            user_id: Some(user_id),
            actor_email: user_email,
            action,
            audit_event_type: None,
            target_type,
            target_name,
            details,
            ip_address,
            server_id: None,
            geo: None,
            severity,
            api_key_id,
        },
    )
    .await;
}

/// Parses the `YYYY-MM-DD` date stamp from an audit filename `audit-YYYY-MM-DD.log`.
pub fn parse_audit_log_date(filename: &str) -> Option<NaiveDate> {
    let inner = filename.strip_prefix("audit-")?.strip_suffix(".log")?;
    NaiveDate::parse_from_str(inner, "%Y-%m-%d").ok()
}

/// Removes daily `audit-YYYY-MM-DD.log` files in `dir` strictly older than `retention_days`
/// relative to `today`. Non-matching files and files within the retention window are untouched.
pub fn prune_old_audit_files_at(dir: &Path, today: NaiveDate, retention_days: i64) -> usize {
    if retention_days <= 0 {
        return 0;
    }
    let cutoff = today - chrono::Duration::days(retention_days);
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if let Some(file_date) = parse_audit_log_date(name) {
            if file_date < cutoff && std::fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
    }
    removed
}

/// Runs retention pruning on `/var/lib/dockpanel/audit` at most once per UTC day.
pub fn maybe_prune_default_audit_dir() {
    let now = chrono::Utc::now();
    let epoch_day = now.timestamp() / 86_400;
    let prev = LAST_PRUNE_EPOCH_DAY.load(Ordering::Relaxed);
    if prev == epoch_day {
        return;
    }
    if LAST_PRUNE_EPOCH_DAY
        .compare_exchange(prev, epoch_day, Ordering::AcqRel, Ordering::Relaxed)
        .is_err()
    {
        return;
    }
    let retention_days = std::env::var("AUDIT_LOG_RETENTION_DAYS")
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|&d| d > 0)
        .unwrap_or(DEFAULT_AUDIT_RETENTION_DAYS);
    let today = now.date_naive();
    let _ = prune_old_audit_files_at(Path::new(DEFAULT_AUDIT_DIR), today, retention_days);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_audit_log_filenames_strictly() {
        assert_eq!(
            parse_audit_log_date("audit-2026-09-10.log"),
            NaiveDate::from_ymd_opt(2026, 9, 10)
        );
        assert_eq!(parse_audit_log_date("audit-latest.log"), None);
        assert_eq!(parse_audit_log_date("other-2026-09-10.log"), None);
        assert_eq!(parse_audit_log_date("audit-2026-09-10.txt"), None);
    }

    #[test]
    fn prunes_only_audit_files_older_than_retention_window() {
        let tmp = std::env::temp_dir().join(format!("dp_audit_prune_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();

        let today = NaiveDate::from_ymd_opt(2026, 12, 16).unwrap();
        let old_file = tmp.join("audit-2026-06-01.log");
        let recent_file = tmp.join("audit-2026-11-20.log");
        let boundary_file = tmp.join("audit-2026-09-17.log"); // exactly 90 days old -> keep
        let unrelated_file = tmp.join("README.txt");

        for p in [&old_file, &recent_file, &boundary_file, &unrelated_file] {
            std::fs::write(p, "entry\n").unwrap();
        }

        let removed = prune_old_audit_files_at(&tmp, today, 90);
        assert_eq!(removed, 1);
        assert!(!old_file.exists());
        assert!(recent_file.exists());
        assert!(boundary_file.exists());
        assert!(unrelated_file.exists());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}

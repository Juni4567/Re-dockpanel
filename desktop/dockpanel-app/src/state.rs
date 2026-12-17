use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use crate::router::RouterConfig;

fn default_runtime() -> String {
    "php".to_string()
}

fn default_true() -> bool {
    true
}

fn default_upload_mb() -> i32 {
    64
}

fn default_php_memory_mb() -> i32 {
    256
}

fn default_php_workers() -> i32 {
    4
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SiteRedirect {
    pub source: String,
    pub target: String,
    #[serde(rename = "type", default = "default_redirect_type")]
    pub redirect_type: String,
}

fn default_redirect_type() -> String {
    "301".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalSite {
    pub id: String,
    pub domain: String,
    #[serde(default = "default_runtime")]
    pub runtime: String,
    pub php_version: String,
    pub document_root: String,
    pub status: String,
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
    pub ssl_enabled: bool,
    #[serde(default)]
    pub php_preset: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_upload_mb")]
    pub max_upload_mb: i32,
    #[serde(default = "default_php_memory_mb")]
    pub php_memory_mb: i32,
    #[serde(default = "default_php_workers")]
    pub php_max_workers: i32,
    #[serde(default)]
    pub app_command: Option<String>,
    #[serde(default)]
    pub proxy_port: Option<u16>,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub redirects: Vec<SiteRedirect>,
    #[serde(default = "default_xdebug_mode")]
    pub xdebug_mode: String,
    #[serde(default = "default_xdebug_port")]
    pub xdebug_port: u16,
    #[serde(default)]
    pub background_processes: Vec<crate::processes::SiteProcessSpec>,
    #[serde(default)]
    pub local_cron_enabled: bool,
    #[serde(default)]
    pub staging_safe_mode: bool,
    #[serde(default)]
    pub multisite_mode: Option<String>,
    #[serde(default = "default_backup_schedule")]
    pub backup_schedule: String,
    #[serde(default)]
    pub last_scheduled_backup_at: Option<String>,
}

fn default_backup_schedule() -> String {
    "off".to_string()
}

fn default_xdebug_mode() -> String {
    "off".to_string()
}

fn default_xdebug_port() -> u16 {
    crate::xdebug::DEFAULT_XDEBUG_PORT
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AppData {
    pub sites: Vec<LocalSite>,
    #[serde(default)]
    pub db_site_links: HashMap<String, String>,
    #[serde(default)]
    pub db_users: HashMap<String, String>,
}

#[derive(Debug, Clone, Default)]
pub struct PhpInstallJob {
    pub steps: Vec<serde_json::Value>,
    pub done: bool,
    pub updated_at: Option<std::time::Instant>,
}

/// RAII guard that holds an exclusive per-module install/update/uninstall lock
/// and cleans up the active set and cancel flag on drop.
pub struct ModuleInstallGuard {
    module_id: String,
    install_id: String,
    active_module_installs: Arc<Mutex<HashSet<String>>>,
    install_cancel_flags: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
}

impl ModuleInstallGuard {
    pub fn try_acquire(
        active_module_installs: Arc<Mutex<HashSet<String>>>,
        install_cancel_flags: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
        module_id: &str,
        install_id: &str,
    ) -> Result<(Self, Arc<AtomicBool>), String> {
        let cancel_flag = Arc::new(AtomicBool::new(false));
        {
            let mut active = active_module_installs
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if !active.insert(module_id.to_string()) {
                return Err(format!("Operation already in progress for {}", module_id));
            }
        }
        {
            let mut flags = install_cancel_flags
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            flags.insert(install_id.to_string(), cancel_flag.clone());
        }
        Ok((
            Self {
                module_id: module_id.to_string(),
                install_id: install_id.to_string(),
                active_module_installs,
                install_cancel_flags,
            },
            cancel_flag,
        ))
    }
}

impl Drop for ModuleInstallGuard {
    fn drop(&mut self) {
        let mut active = self
            .active_module_installs
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        active.remove(&self.module_id);
        drop(active);

        let mut flags = self
            .install_cancel_flags
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        flags.remove(&self.install_id);
    }
}

/// RAII guard that holds an exclusive per-site domain rename lock and releases it on drop.
pub struct RenameLockGuard {
    site_id: String,
    rename_locks: Arc<Mutex<HashSet<String>>>,
}

impl RenameLockGuard {
    pub fn try_acquire(
        rename_locks: Arc<Mutex<HashSet<String>>>,
        site_id: &str,
    ) -> Result<Self, String> {
        let mut guard = rename_locks.lock().unwrap_or_else(|e| e.into_inner());
        if !guard.insert(site_id.to_string()) {
            return Err("A domain rename is already in progress for this site".to_string());
        }
        drop(guard);
        Ok(Self {
            site_id: site_id.to_string(),
            rename_locks,
        })
    }
}

impl Drop for RenameLockGuard {
    fn drop(&mut self) {
        let mut guard = self.rename_locks.lock().unwrap_or_else(|e| e.into_inner());
        guard.remove(&self.site_id);
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct RenamePreflightRequest {
    #[serde(default)]
    pub new_domain: String,
    #[serde(default)]
    pub move_directory: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenamePreflightImpacts {
    pub backups_count: usize,
    pub logs_count: usize,
    pub mail_count: usize,
    pub has_password_protection: bool,
    pub active_tunnel: bool,
    pub active_bg_processes: usize,
    pub has_vscode_launch: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenamePreflightResult {
    pub valid: bool,
    pub current_domain: String,
    pub normalized_domain: String,
    pub is_custom_root: bool,
    pub default_move_directory: bool,
    pub wordpress_detected: bool,
    pub is_multisite: bool,
    pub env_file_detected: bool,
    pub ssl_enabled: bool,
    pub blockers: Vec<String>,
    pub warnings: Vec<String>,
    pub impacts: RenamePreflightImpacts,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct RenameSiteRequest {
    #[serde(default)]
    pub new_domain: String,
    #[serde(default)]
    pub create_backup: Option<bool>,
    #[serde(default)]
    pub move_directory: Option<bool>,
    #[serde(default)]
    pub rewrite_urls: Option<bool>,
    #[serde(default)]
    pub regenerate_ssl: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenameStepRecord {
    pub step: String,
    pub status: String,
    pub detail: String,
}

#[derive(Debug, Clone)]
pub struct RenameSiteOutcome {
    pub site: LocalSite,
    pub steps: Vec<RenameStepRecord>,
    pub backup_filename: Option<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RenameSiteResult {
    #[serde(flatten)]
    pub site: serde_json::Value,
    pub steps: Vec<RenameStepRecord>,
    pub backup_filename: Option<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenameErrorKind {
    NotFound,
    Conflict,
    BadRequest,
    Internal,
}

#[derive(Debug, Clone)]
pub struct RenameSiteError {
    pub kind: RenameErrorKind,
    pub message: String,
    pub rolled_back: bool,
    pub rollback_errors: Vec<String>,
    pub steps: Vec<RenameStepRecord>,
}

enum RollbackOp {
    MovePath {
        from: PathBuf,
        to: PathBuf,
    },
    WriteFile {
        path: PathBuf,
        previous: Option<Vec<u8>>,
    },
    RestoreMailDomain {
        from_domain: String,
        to_domain: String,
    },
    RestoreHosts {
        old_domain: String,
        new_domain: String,
        was_alias: bool,
    },
    RestoreCertResolver {
        old_domain: String,
        new_domain: String,
        old_aliases: Vec<String>,
        certs_dir: PathBuf,
        remove_new_cert_dir: bool,
    },
    ReverseWpSearchReplace {
        doc_root: PathBuf,
        search: String,
        replace: String,
    },
    RestoreSiteRecord {
        site: LocalSite,
        persist: bool,
    },
    RestartSite {
        site_id: String,
        proc_ids: Vec<String>,
    },
}

fn normalize_path_key(p: &Path) -> String {
    let resolved = fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let s = resolved.to_string_lossy().replace('/', "\\");
    let stripped = s.strip_prefix(r"\\?\").unwrap_or(&s);
    let trimmed = stripped.trim_end_matches('\\');
    if cfg!(windows) {
        trimmed.to_ascii_lowercase()
    } else {
        trimmed.to_string()
    }
}

pub fn paths_equal(a: &Path, b: &Path) -> bool {
    normalize_path_key(a) == normalize_path_key(b)
}

pub fn sanitize_thumb_domain_key(domain: &str) -> String {
    domain
        .trim()
        .to_ascii_lowercase()
        .trim_start_matches("http://")
        .trim_start_matches("https://")
        .split('/')
        .next()
        .unwrap_or("site")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' })
        .collect()
}

fn is_domain_boundary_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'.'
}

fn replace_domain_host_in_text(input: &str, old_domain: &str, new_domain: &str) -> String {
    let needle = old_domain.trim().to_ascii_lowercase();
    let new_clean = new_domain.trim();
    if needle.is_empty() || needle.eq_ignore_ascii_case(new_clean) {
        return input.to_string();
    }
    let lower = input.to_ascii_lowercase();
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0usize;
    while cursor < input.len() {
        if let Some(rel) = lower[cursor..].find(&needle) {
            let start = cursor + rel;
            let end = start + needle.len();
            let before_ok = start == 0 || !is_domain_boundary_char(bytes[start - 1]);
            let after_ok = end == bytes.len() || !is_domain_boundary_char(bytes[end]);
            if before_ok && after_ok {
                out.push_str(&input[cursor..start]);
                out.push_str(new_clean);
                cursor = end;
            } else {
                out.push_str(&input[cursor..start + 1]);
                cursor = start + 1;
            }
        } else {
            out.push_str(&input[cursor..]);
            break;
        }
    }
    out
}

fn find_site_env_path(doc_root: &Path) -> Option<PathBuf> {
    let direct = doc_root.join(".env");
    if direct.is_file() {
        return Some(direct);
    }
    let is_public_subdir = doc_root
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("public"));
    if is_public_subdir {
        if let Some(parent_env) = doc_root.parent().map(|p| p.join(".env")) {
            if parent_env.is_file() {
                return Some(parent_env);
            }
        }
    }
    None
}

fn rewrite_env_content_for_rename(
    content: &str,
    old_domain: &str,
    new_domain: &str,
    old_dir: &Path,
    new_dir: &Path,
    move_directory: bool,
) -> Option<String> {
    const URL_KEYS: &[&str] = &[
        "app_url",
        "app.baseurl",
        "site_url",
        "vite_app_url",
        "wp_home",
        "wp_siteurl",
        "next_public_site_url",
        "nuxt_public_site_url",
    ];
    let line_ending = if content.contains("\r\n") { "\r\n" } else { "\n" };
    let has_trailing_newline = content.ends_with('\n');
    let old_dir_raw = old_dir.to_string_lossy().to_string();
    let new_dir_raw = new_dir.to_string_lossy().to_string();
    let old_dir_slash = old_dir_raw.replace('\\', "/");
    let new_dir_slash = new_dir_raw.replace('\\', "/");

    let mut changed = false;
    let mut out_lines: Vec<String> = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            out_lines.push(line.to_string());
            continue;
        }
        let Some(eq_idx) = line.find('=') else {
            out_lines.push(line.to_string());
            continue;
        };
        let left = &line[..eq_idx];
        let after_eq = &line[eq_idx + 1..];
        let ws_len = after_eq.len() - after_eq.trim_start().len();
        let eq_sep = &after_eq[..ws_len];
        let raw_val = &after_eq[ws_len..];
        let key_clean = left
            .trim()
            .strip_prefix("export ")
            .unwrap_or(left.trim())
            .trim()
            .to_ascii_lowercase();

        if URL_KEYS.contains(&key_clean.as_str()) {
            let rewritten = replace_domain_host_in_text(raw_val, old_domain, new_domain);
            if rewritten != raw_val {
                changed = true;
                out_lines.push(format!("{left}={eq_sep}{rewritten}"));
            } else {
                out_lines.push(line.to_string());
            }
        } else if move_directory && key_clean == "db_database" && old_dir_raw != new_dir_raw {
            let rewritten = raw_val
                .replace(&old_dir_raw, &new_dir_raw)
                .replace(&old_dir_slash, &new_dir_slash);
            if rewritten != raw_val {
                changed = true;
                out_lines.push(format!("{left}={eq_sep}{rewritten}"));
            } else {
                out_lines.push(line.to_string());
            }
        } else {
            out_lines.push(line.to_string());
        }
    }

    if !changed {
        return None;
    }
    let mut joined = out_lines.join(line_ending);
    if has_trailing_newline {
        joined.push_str(line_ending);
    }
    Some(joined)
}

fn is_known_site_log_suffix(suffix: &str) -> bool {
    let lower = suffix.to_ascii_lowercase();
    if crate::logging::SITE_LOG_SUFFIXES.iter().any(|s| *s == lower) {
        return true;
    }
    if let Some(rest) = lower.strip_prefix(".proc-") {
        let stem = rest
            .strip_suffix(".log.1")
            .or_else(|| rest.strip_suffix(".log"));
        if let Some(id_part) = stem {
            return !id_part.is_empty()
                && id_part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        }
    }
    false
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct StartupReadiness {
    pub mariadb: String,
    pub mariadb_error: Option<String>,
    pub php_workers: String,
    pub mail_catcher: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalNotification {
    pub id: String,
    pub title: String,
    pub message: String,
    pub severity: String,
    pub read: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalActivity {
    pub id: String,
    pub action: String,
    pub target_type: String,
    pub target_name: String,
    pub details: String,
    pub user_email: String,
    pub created_at: String,
}

#[cfg(windows)]
#[derive(Debug)]
pub struct WorkerJobGuard(isize);

#[cfg(windows)]
impl Drop for WorkerJobGuard {
    fn drop(&mut self) {
        if self.0 != 0 {
            #[link(name = "kernel32")]
            extern "system" {
                fn CloseHandle(h: isize) -> i32;
            }
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

#[cfg(windows)]
fn create_kill_on_close_job() -> Option<Arc<WorkerJobGuard>> {
    use std::ffi::c_void;

    #[repr(C)]
    struct BasicLimitInfo {
        per_process_user_time_limit: i64,
        per_job_user_time_limit: i64,
        limit_flags: u32,
        minimum_working_set_size: usize,
        maximum_working_set_size: usize,
        active_process_limit: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }

    #[repr(C)]
    struct IoCounters {
        vals: [u64; 6],
    }

    #[repr(C)]
    struct ExtendedLimitInfo {
        basic: BasicLimitInfo,
        io: IoCounters,
        process_memory_limit: usize,
        job_memory_limit: usize,
        peak_process_memory_used: usize,
        peak_job_memory_used: usize,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateJobObjectW(attrs: *const c_void, name: *const u16) -> isize;
        fn SetInformationJobObject(job: isize, info_class: u32, info: *const c_void, len: u32) -> i32;
    }

    const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: u32 = 9;
    const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x2000;

    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job == 0 {
            return None;
        }
        let mut info: ExtendedLimitInfo = std::mem::zeroed();
        info.basic.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = SetInformationJobObject(
            job,
            JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
            &info as *const _ as *const c_void,
            std::mem::size_of::<ExtendedLimitInfo>() as u32,
        );
        if ok == 0 {
            Some(Arc::new(WorkerJobGuard(job)))
        } else {
            Some(Arc::new(WorkerJobGuard(job)))
        }
    }
}

#[cfg(windows)]
fn assign_child_to_job(job: &Option<Arc<WorkerJobGuard>>, child: &std::process::Child) {
    use std::os::windows::io::AsRawHandle;
    #[link(name = "kernel32")]
    extern "system" {
        fn AssignProcessToJobObject(job: isize, proc_handle: isize) -> i32;
    }
    if let Some(j) = job {
        if j.0 != 0 {
            unsafe {
                AssignProcessToJobObject(j.0, child.as_raw_handle() as isize);
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct SiteTrafficStats {
    pub requests: u64,
    pub bytes_sent: u64,
    pub status_codes: HashMap<String, u64>,
    pub top_paths: HashMap<String, u64>,
    pub unique_ips: std::collections::HashSet<String>,
}

#[derive(Default)]
pub struct MetricsOverviewCache {
    pub data: Option<(std::time::Instant, serde_json::Value)>,
    pub in_flight: bool,
    pub generation: u64,
}

#[derive(Default)]
pub struct HealthSummaryCache {
    pub entries: HashMap<String, (std::time::Instant, serde_json::Value)>,
    pub generation: u64,
}

#[derive(Default)]
pub struct PhpExtCache {
    pub entries: HashMap<(PathBuf, u64, Option<u64>), Vec<String>>,
    pub generation: u64,
}

#[derive(Clone)]
pub struct AppState {
    pub data: Arc<Mutex<AppData>>,
    pub router_config: Arc<Mutex<RouterConfig>>,
    pub worker_ports: Arc<Mutex<HashMap<String, Vec<u16>>>>,
    pub worker_processes: Arc<Mutex<HashMap<String, Vec<std::process::Child>>>>,
    pub worker_rr_cursor: Arc<std::sync::atomic::AtomicUsize>,
    pub site_last_activity: Arc<Mutex<HashMap<String, std::time::Instant>>>,
    pub wake_locks: Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
    pub router_handle: Arc<tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>>,
    pub ssl_router_handle: Arc<tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>>,
    pub ssl_port: Arc<Mutex<Option<u16>>>,
    pub api_port: Arc<Mutex<Option<u16>>>,
    pub cert_resolver: Arc<crate::ssl::DynamicCertResolver>,
    pub mail_catcher: Arc<crate::mail_catcher::MailCatcherStore>,
    pub active_tunnels: Arc<Mutex<HashMap<String, crate::tunnels::ActiveTunnel>>>,
    pub redis_process: Arc<Mutex<Option<crate::redis_service::ActiveRedis>>>,
    pub site_bg_processes: Arc<Mutex<HashMap<String, crate::processes::RunningSiteProcess>>>,
    pub adminer_worker: Arc<Mutex<Option<crate::adminer::AdminerWorker>>>,
    pub managed_module_processes: Arc<Mutex<HashMap<String, crate::modules::ManagedModuleProc>>>,
    pub mariadb_process: Arc<Mutex<Option<(std::process::Child, u16)>>>,
    pub php_installs: Arc<Mutex<HashMap<String, PhpInstallJob>>>,
    pub active_module_installs: Arc<Mutex<HashSet<String>>>,
    pub install_cancel_flags: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
    pub install_progress_notify: Arc<tokio::sync::Notify>,
    pub rename_locks: Arc<Mutex<HashSet<String>>>,
    pub notifications: Arc<Mutex<Vec<LocalNotification>>>,
    pub activity_log: Arc<Mutex<Vec<LocalActivity>>>,
    pub site_stats: Arc<Mutex<HashMap<String, SiteTrafficStats>>>,
    pub metrics_history: Arc<Mutex<Vec<serde_json::Value>>>,
    pub update_cache: Arc<Mutex<Option<(std::time::Instant, serde_json::Value)>>>,
    pub settings_cache: Arc<Mutex<Option<HashMap<String, String>>>>,
    pub site_security_cache: Arc<Mutex<HashMap<String, Option<(String, String)>>>>,
    pub wp_site_cache: Arc<Mutex<HashMap<String, (std::time::Instant, crate::wordpress::WpSiteSnapshot)>>>,
    pub wp_snapshot_locks: Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
    pub metrics_overview_cache: Arc<Mutex<MetricsOverviewCache>>,
    pub health_summary_cache: Arc<Mutex<HealthSummaryCache>>,
    pub php_ext_cache: Arc<Mutex<PhpExtCache>>,
    pub agent_sync_gen: Arc<std::sync::atomic::AtomicU64>,
    pub approved_db_scan_dirs: Arc<Mutex<Vec<PathBuf>>>,
    pub db_session_passwords: Arc<Mutex<HashMap<String, String>>>,
    pub startup_readiness: Arc<Mutex<StartupReadiness>>,
    pub notif_tx: tokio::sync::broadcast::Sender<serde_json::Value>,
    #[cfg(windows)]
    pub worker_job: Option<Arc<WorkerJobGuard>>,
    pub started_at: std::time::Instant,
    pub config_dir: PathBuf,
    pub sites_dir: PathBuf,
}

enum AccessLogMsg {
    Write { path: PathBuf, line: String },
    Flush(std::sync::mpsc::SyncSender<()>),
}

static ACCESS_LOG_TX: std::sync::OnceLock<std::sync::mpsc::Sender<AccessLogMsg>> =
    std::sync::OnceLock::new();

fn access_log_sender() -> &'static std::sync::mpsc::Sender<AccessLogMsg> {
    ACCESS_LOG_TX.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<AccessLogMsg>();
        let _ = std::thread::Builder::new()
            .name("dockpanel-access-log".to_string())
            .spawn(move || {
                use std::io::Write;
                while let Ok(first) = rx.recv() {
                    let mut batch: HashMap<PathBuf, String> = HashMap::new();
                    let mut flushers: Vec<std::sync::mpsc::SyncSender<()>> = Vec::new();
                    let mut handle = |msg: AccessLogMsg| match msg {
                        AccessLogMsg::Write { path, line } => {
                            let buf = batch.entry(path).or_default();
                            buf.push_str(&line);
                            buf.push('\n');
                        }
                        AccessLogMsg::Flush(ack) => flushers.push(ack),
                    };
                    let mut drained = 1usize;
                    handle(first);
                    while drained < 64 {
                        match rx.try_recv() {
                            Ok(more) => {
                                handle(more);
                                drained += 1;
                            }
                            Err(_) => break,
                        }
                    }
                    drop(handle);
                    for (path, payload) in batch {
                        if let Some(mut f) = open_log_file_append(&path, 5 * 1024 * 1024) {
                            let _ = f.write_all(payload.as_bytes());
                        }
                    }
                    for ack in flushers {
                        let _ = ack.send(());
                    }
                }
            });
        tx
    })
}

fn flush_access_logs_if_active() {
    if let Some(tx) = ACCESS_LOG_TX.get() {
        let (ack_tx, ack_rx) = std::sync::mpsc::sync_channel(1);
        if tx.send(AccessLogMsg::Flush(ack_tx)).is_ok() {
            let _ = ack_rx.recv_timeout(std::time::Duration::from_secs(2));
        }
    }
}

/// Opens a log file with size-based rotation (`rename .log -> .log.1`).
fn open_log_file_append(path: &Path, max_bytes: u64) -> Option<fs::File> {
    crate::logging::open_rotating_append(path, max_bytes)
}

pub fn find_available_loopback_port() -> Option<u16> {
    std::net::TcpListener::bind("127.0.0.1:0")
        .ok()
        .and_then(|l| l.local_addr().ok().map(|addr| addr.port()))
}

/// Returns the `%USERPROFILE%\DockPanel\bin\php` base directory.
pub fn dockpanel_php_dir() -> Option<PathBuf> {
    std::env::var("USERPROFILE").ok().map(|u| {
        PathBuf::from(u).join("DockPanel").join("bin").join("php")
    })
}

/// Collects `(dir_name, php_exe_path)` across versioned PHP install directories
/// (`%USERPROFILE%\DockPanel\bin\php` and `C:\wamp64\bin\php`), sorted descending by version name.
fn collect_versioned_php_dirs() -> Vec<(String, PathBuf)> {
    let mut dirs = Vec::new();
    let mut search_roots = Vec::new();
    if let Some(dp_dir) = dockpanel_php_dir() {
        search_roots.push(dp_dir);
    }
    search_roots.push(PathBuf::from(r"C:\wamp64\bin\php"));

    for root in search_roots {
        if root.is_dir() {
            if let Ok(entries) = fs::read_dir(&root) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        let exe = path.join("php.exe");
                        if exe.is_file() {
                            let name = path
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("")
                                .to_string();
                            dirs.push((name, exe));
                        }
                    }
                }
            }
        }
    }
    dirs.sort_by(|a, b| b.0.cmp(&a.0));
    dirs
}

/// Returns candidate standalone `php.exe` paths from PATH and common Windows locations.
fn collect_standalone_php_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        if let Ok(output) = std::process::Command::new("where.exe")
            .arg("php")
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            if output.status.success() {
                for line in String::from_utf8_lossy(&output.stdout).lines() {
                    let p = PathBuf::from(line.trim());
                    if p.is_file() {
                        paths.push(p);
                    }
                }
            }
        }
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("php.exe");
            if candidate.is_file() && !paths.contains(&candidate) {
                paths.push(candidate);
            }
        }
    }
    for common in [r"C:\php\php.exe", r"C:\tools\php\php.exe"] {
        let p = PathBuf::from(common);
        if p.is_file() && !paths.contains(&p) {
            paths.push(p);
        }
    }
    if let Some(dp_dir) = dockpanel_php_dir() {
        let p = dp_dir.join("php.exe");
        if p.is_file() && !paths.contains(&p) {
            paths.push(p);
        }
    }
    paths
}

/// Checks if a given directory name or path matches a major.minor version like `"8.3"`.
fn dir_matches_version(dir_name: &str, version: &str) -> bool {
    let lower = dir_name.to_lowercase();
    let v = version.trim().to_lowercase();
    lower.contains(&format!("php{v}")) || lower.contains(&format!("php-{v}")) || lower == v
}

/// Finds a PHP binary matching the exact requested `major.minor` version (without falling back to other versions).
/// Locate a locally installed Node.js binary on PATH, nvm-windows, or common Windows install locations.
pub fn find_node_binary() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;

        let is_node_exe = |p: &Path| -> bool {
            p.is_file() || (p.exists() && std::fs::metadata(p).map(|m| m.is_file()).unwrap_or(false))
        };

        // 0. Check DockPanel's managed portable Node.js LTS runtime first
        let managed_node = crate::modules::module_install_dir("nodejs").join("node.exe");
        if is_node_exe(&managed_node) {
            return Some(managed_node);
        }

        // 1. Check current process PATH
        if let Ok(path_var) = std::env::var("PATH") {
            for dir in std::env::split_paths(&path_var) {
                let candidate = dir.join("node.exe");
                if is_node_exe(&candidate) {
                    return Some(candidate);
                }
            }
        }

        // 2. Fallback to `where.exe node`
        if let Ok(out) = std::process::Command::new("where.exe")
            .arg("node")
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            if out.status.success() {
                for line in String::from_utf8_lossy(&out.stdout).lines() {
                    let p = PathBuf::from(line.trim());
                    if is_node_exe(&p) {
                        return Some(p);
                    }
                }
            }
        }

        // 3. Check standard install paths + nvm-windows (C:\nvm4w\nodejs, NVM_SYMLINK, NVM_HOME) + fnm/volta/scoop/choco
        let mut candidates = vec![
            PathBuf::from(r"C:\nvm4w\nodejs\node.exe"),
            PathBuf::from(r"C:\Program Files\nodejs\node.exe"),
            PathBuf::from(r"C:\Program Files (x86)\nodejs\node.exe"),
            PathBuf::from(r"C:\ProgramData\chocolatey\bin\node.exe"),
        ];
        if let Ok(nvm_sym) = std::env::var("NVM_SYMLINK") {
            candidates.push(PathBuf::from(nvm_sym).join("node.exe"));
        }
        if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
            candidates.push(PathBuf::from(&local_app).join("Programs").join("nodejs").join("node.exe"));
            candidates.push(PathBuf::from(&local_app).join("fnm_multishells").join("node.exe"));
            let nvm_dir = PathBuf::from(&local_app).join("nvm");
            if let Ok(rd) = fs::read_dir(&nvm_dir) {
                for entry in rd.flatten() {
                    let p = entry.path().join("node.exe");
                    if is_node_exe(&p) {
                        candidates.push(p);
                    }
                }
            }
        }
        if let Ok(app_data) = std::env::var("APPDATA") {
            let nvm_dir = PathBuf::from(&app_data).join("nvm");
            if let Ok(rd) = fs::read_dir(&nvm_dir) {
                for entry in rd.flatten() {
                    let p = entry.path().join("node.exe");
                    if is_node_exe(&p) {
                        candidates.push(p);
                    }
                }
            }
        }
        if let Ok(nvm_home) = std::env::var("NVM_HOME") {
            if let Ok(rd) = fs::read_dir(&nvm_home) {
                for entry in rd.flatten() {
                    let p = entry.path().join("node.exe");
                    if is_node_exe(&p) {
                        candidates.push(p);
                    }
                }
            }
        }
        if let Ok(user_prof) = std::env::var("USERPROFILE") {
            candidates.push(PathBuf::from(&user_prof).join(".volta").join("bin").join("node.exe"));
            candidates.push(PathBuf::from(&user_prof).join("scoop").join("shims").join("node.exe"));
        }
        for c in candidates {
            if is_node_exe(&c) {
                return Some(c);
            }
        }

        // 4. Query Windows Registry Machine & User Path in case app was launched with a stale PATH
        for reg_key in [
            r"HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
            r"HKCU\Environment",
        ] {
            if let Ok(out) = std::process::Command::new("reg")
                .args(["query", reg_key, "/v", "Path"])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
            {
                if out.status.success() {
                    let text = String::from_utf8_lossy(&out.stdout);
                    for line in text.lines() {
                        if let Some(idx) = line.find("REG_EXPAND_SZ").or_else(|| line.find("REG_SZ")) {
                            let val = line[idx..]
                                .splitn(2, char::is_whitespace)
                                .nth(1)
                                .unwrap_or("")
                                .trim();
                            for dir in val.split(';') {
                                let trimmed = dir.trim();
                                if trimmed.is_empty() {
                                    continue;
                                }
                                let candidate = PathBuf::from(trimmed).join("node.exe");
                                if is_node_exe(&candidate) {
                                    return Some(candidate);
                                }
                            }
                        }
                    }
                }
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        if let Ok(out) = std::process::Command::new("which").arg("node").output() {
            if out.status.success() {
                let p = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
                if p.is_file() {
                    return Some(p);
                }
            }
        }
        None
    }
}

/// Returns the installed Node.js version string (e.g. "v22.14.0") if available.
pub fn get_node_version() -> Option<String> {
    let node = find_node_binary()?;
    let mut cmd = std::process::Command::new(node);
    cmd.arg("--version");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let out = cmd.output().ok()?;
    if out.status.success() {
        let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !v.is_empty() {
            return Some(v);
        }
    }
    None
}

struct PhpBinaryCache {
    fetched_at: std::time::Instant,
    versioned_dirs: Vec<(String, PathBuf)>,
    exact_hits: HashMap<String, Option<PathBuf>>,
}

fn php_binary_cache() -> &'static Mutex<Option<PhpBinaryCache>> {
    static CACHE: std::sync::OnceLock<Mutex<Option<PhpBinaryCache>>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

/// Clears the cached PHP binary scan so newly installed or removed PHP versions appear immediately.
pub fn invalidate_php_binary_cache() {
    if let Ok(mut guard) = php_binary_cache().lock() {
        *guard = None;
    }
}

fn cached_versioned_php_dirs() -> Vec<(String, PathBuf)> {
    const TTL: std::time::Duration = std::time::Duration::from_secs(15);
    if let Ok(guard) = php_binary_cache().lock() {
        if let Some(entry) = guard.as_ref() {
            if entry.fetched_at.elapsed() < TTL {
                return entry.versioned_dirs.clone();
            }
        }
    }
    let dirs = collect_versioned_php_dirs();
    if let Ok(mut guard) = php_binary_cache().lock() {
        *guard = Some(PhpBinaryCache {
            fetched_at: std::time::Instant::now(),
            versioned_dirs: dirs.clone(),
            exact_hits: HashMap::new(),
        });
    }
    dirs
}

pub fn find_php_binary_exact(version: &str) -> Option<PathBuf> {
    const TTL: std::time::Duration = std::time::Duration::from_secs(15);
    let key = version.trim().to_string();
    if let Ok(guard) = php_binary_cache().lock() {
        if let Some(entry) = guard.as_ref() {
            if entry.fetched_at.elapsed() < TTL {
                if let Some(cached) = entry.exact_hits.get(&key) {
                    if cached.as_ref().map(|p| p.is_file()).unwrap_or(true) {
                        return cached.clone();
                    }
                }
            }
        }
    }

    let dirs = cached_versioned_php_dirs();
    let mut found = dirs
        .iter()
        .find(|(name, _)| dir_matches_version(name, &key))
        .map(|(_, exe)| exe.clone());

    if found.is_none() {
        for exe in collect_standalone_php_paths() {
            if let Some(parent) = exe.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()) {
                if dir_matches_version(parent, &key) {
                    found = Some(exe);
                    break;
                }
            }
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x08000000;
                if let Ok(out) = std::process::Command::new(&exe)
                    .args(["-r", "echo PHP_MAJOR_VERSION.'.'.PHP_MINOR_VERSION;"])
                    .creation_flags(CREATE_NO_WINDOW)
                    .output()
                {
                    if out.status.success() {
                        let ver = String::from_utf8_lossy(&out.stdout).trim().to_string();
                        if ver == key {
                            found = Some(exe);
                            break;
                        }
                    }
                }
            }
        }
    }

    if let Ok(mut guard) = php_binary_cache().lock() {
        let entry = guard.get_or_insert_with(|| PhpBinaryCache {
            fetched_at: std::time::Instant::now(),
            versioned_dirs: dirs,
            exact_hits: HashMap::new(),
        });
        entry.exact_hits.insert(key, found.clone());
    }
    found
}

/// Finds a PHP CLI binary on the host machine, preferring `version_hint` if installed,
/// and falling back to any installed PHP version on Windows.
pub fn find_php_binary(version_hint: Option<&str>) -> Option<PathBuf> {
    if let Some(hint) = version_hint {
        if let Some(exact) = find_php_binary_exact(hint) {
            return Some(exact);
        }
    }

    let dirs = cached_versioned_php_dirs();
    if let Some((_, exe)) = dirs.first() {
        return Some(exe.clone());
    }

    collect_standalone_php_paths().into_iter().next()
}

fn default_clone_db_mode() -> String {
    "clone".to_string()
}

fn default_true_clone() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloneSiteOptions {
    pub domain: String,
    #[serde(default = "default_clone_db_mode")]
    pub db_mode: String,
    #[serde(default = "default_true_clone")]
    pub rewrite_urls: bool,
    #[serde(default)]
    pub skip_caches: bool,
    #[serde(default)]
    pub custom_db_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloneSiteSummary {
    pub files_copied: usize,
    pub bytes_copied: u64,
    pub db_mode: String,
    pub db_type: Option<String>,
    pub source_db: Option<String>,
    pub target_db: Option<String>,
    pub urls_rewritten: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloneSiteResult {
    #[serde(flatten)]
    pub site: LocalSite,
    pub clone_summary: CloneSiteSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloneSitePreview {
    pub source_domain: String,
    pub files_bytes: u64,
    pub db_type: Option<String>,
    pub source_db: Option<String>,
    pub db_bytes: u64,
    pub mariadb_running: bool,
    pub available_disk_bytes: Option<u64>,
    pub suggested_domain: String,
    pub suggested_db_name: Option<String>,
}

/// Constant-time byte slice equality check.
pub fn constant_time_eq_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn hash_site_password_salted(password: &str) -> String {
    use sha2::{Digest, Sha256};
    let salt_hex = uuid::Uuid::new_v4().simple().to_string();
    let mut digest = Sha256::digest(format!("{salt_hex}:{password}").as_bytes());
    for _ in 0..50_000 {
        let mut h = Sha256::new();
        h.update(salt_hex.as_bytes());
        h.update(&digest);
        digest = h.finalize();
    }
    format!("salted-sha256${salt_hex}${}", hex::encode(digest))
}

/// Verify a site Basic Auth password against either the new iterated salted hash
/// (`salted-sha256$<salt>$<hex>`) or a legacy unsalted SHA-256 hex digest, always in
/// constant time.
pub fn verify_site_password(password: &str, stored_hash: &str) -> bool {
    use sha2::{Digest, Sha256};
    if let Some(rest) = stored_hash.strip_prefix("salted-sha256$") {
        let Some((salt_hex, expected_hex)) = rest.split_once('$') else {
            return false;
        };
        let mut digest = Sha256::digest(format!("{salt_hex}:{password}").as_bytes());
        for _ in 0..50_000 {
            let mut h = Sha256::new();
            h.update(salt_hex.as_bytes());
            h.update(&digest);
            digest = h.finalize();
        }
        let actual_hex = hex::encode(digest);
        return constant_time_eq_bytes(actual_hex.as_bytes(), expected_hex.as_bytes());
    }
    let legacy = crate::downloads::sha256_hex(password);
    constant_time_eq_bytes(legacy.as_bytes(), stored_hash.as_bytes())
}

/// Validate a Node.js startup command against shell metacharacter injection and restrict
/// the executable to known Node/JS ecosystem runners.
pub fn validate_node_app_command(raw: &str) -> Result<Vec<String>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("App command cannot be empty".to_string());
    }
    if trimmed.len() > 512 {
        return Err("App command is too long (max 512 characters)".to_string());
    }
    if trimmed.contains(|c: char| {
        matches!(
            c,
            '&' | '|' | ';' | '>' | '<' | '`' | '$' | '\r' | '\n' | '\0' | '^' | '%' | '!'
        )
    }) {
        return Err(
            "App command contains prohibited shell metacharacters (& | ; > < ` $ ^ % ! or newlines)"
                .to_string(),
        );
    }

    let tokens: Vec<String> = trimmed
        .split_whitespace()
        .map(|s| s.trim_matches('"').trim_matches('\'').to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if tokens.is_empty() {
        return Err("App command cannot be empty".to_string());
    }

    let runner = Path::new(&tokens[0])
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&tokens[0])
        .to_ascii_lowercase();
    let runner_stem = runner
        .strip_suffix(".exe")
        .or_else(|| runner.strip_suffix(".cmd"))
        .or_else(|| runner.strip_suffix(".bat"))
        .unwrap_or(&runner);

    const ALLOWED_RUNNERS: &[&str] = &[
        "node", "npm", "npx", "pnpm", "yarn", "bun", "tsx", "ts-node", "next", "vite", "nuxt",
        "astro", "nodemon",
    ];
    if !ALLOWED_RUNNERS.contains(&runner_stem) {
        return Err(format!(
            "Unsupported Node.js runner '{}'. Allowed commands: {}",
            tokens[0],
            ALLOWED_RUNNERS.join(", ")
        ));
    }

    Ok(tokens)
}

/// Validate a user-specified custom document root path, rejecting UNC/extended device paths,
/// parent traversal, drive roots, and Windows system or exact profile/AppData roots.
pub fn validate_custom_site_root(raw_root: &str) -> Result<PathBuf, String> {
    let trimmed = raw_root.trim();
    if trimmed.is_empty() {
        return Err("Custom site path cannot be empty".to_string());
    }
    if trimmed.starts_with(r"\\") || trimmed.starts_with("//") {
        return Err("UNC and extended device paths are not allowed for website roots".to_string());
    }
    let candidate = PathBuf::from(trimmed);
    if !candidate.is_absolute() || candidate.parent().is_none() {
        return Err("Custom site path must be a valid absolute non-root folder path".to_string());
    }
    for comp in candidate.components() {
        if matches!(comp, std::path::Component::ParentDir) {
            return Err("Custom site path must not contain '..' traversal segments".to_string());
        }
    }

    let norm = trimmed.replace('/', "\\").trim_end_matches('\\').to_ascii_lowercase();
    let blocked_prefixes: Vec<String> = [
        std::env::var("WINDIR").ok(),
        std::env::var("SystemRoot").ok(),
        std::env::var("ProgramFiles").ok(),
        std::env::var("ProgramFiles(x86)").ok(),
        std::env::var("ProgramData").ok(),
        Some(r"c:\windows".to_string()),
        Some(r"c:\program files".to_string()),
        Some(r"c:\program files (x86)".to_string()),
        Some(r"c:\programdata".to_string()),
    ]
    .into_iter()
    .flatten()
    .map(|p| p.replace('/', "\\").trim_end_matches('\\').to_ascii_lowercase())
    .filter(|p| !p.is_empty())
    .collect();

    for prefix in &blocked_prefixes {
        if norm == *prefix || norm.starts_with(&format!("{prefix}\\")) {
            return Err("Cannot place website files inside a system directory".to_string());
        }
    }

    let blocked_exact: Vec<String> = [
        std::env::var("USERPROFILE").ok(),
        std::env::var("APPDATA").ok(),
        std::env::var("LOCALAPPDATA").ok(),
    ]
    .into_iter()
    .flatten()
    .map(|p| p.replace('/', "\\").trim_end_matches('\\').to_ascii_lowercase())
    .filter(|p| !p.is_empty())
    .collect();

    for exact in &blocked_exact {
        if norm == *exact {
            return Err("Cannot use your user profile or AppData root directly as a website folder".to_string());
        }
    }

    Ok(candidate)
}

impl AppState {
    pub fn new() -> Self {
        let app_data = std::env::var("APPDATA")
            .unwrap_or_else(|_| std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into()));
        let config_dir = PathBuf::from(app_data).join("DockPanel");
        let user_profile = std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into());
        let sites_dir = PathBuf::from(user_profile).join("DockPanel").join("sites");

        Self::new_with_dirs(config_dir, sites_dir)
    }

    pub fn new_with_dirs(config_dir: PathBuf, sites_dir: PathBuf) -> Self {
        let _ = fs::create_dir_all(&config_dir);
        let _ = fs::create_dir_all(&sites_dir);
        #[cfg(not(test))]
        crate::logging::init(&config_dir);

        let data = Self::load_data(&config_dir);
        let router_config = Self::load_router_config(&config_dir);
        let (notif_tx, _) = tokio::sync::broadcast::channel(64);
        let cert_resolver = Arc::new(crate::ssl::DynamicCertResolver::new());
        cert_resolver.load_existing_certs(&config_dir.join("certs"));
        for site in &data.sites {
            if !site.aliases.is_empty() {
                cert_resolver.register_aliases(&site.domain, &site.aliases);
            }
        }
        let mail_catcher = crate::mail_catcher::MailCatcherStore::new(&config_dir);
        let initial_mariadb = if cfg!(not(test)) && crate::mariadb::find_mariadbd_binary().is_some() {
            "starting"
        } else if crate::mariadb::find_mariadbd_binary().is_some() {
            "stopped"
        } else {
            "not_installed"
        };
        let initial_workers = if cfg!(not(test))
            && data.sites.iter().any(|s| s.status.eq_ignore_ascii_case("active"))
        {
            "starting"
        } else {
            "ready"
        };
        Self {
            data: Arc::new(Mutex::new(data)),
            router_config: Arc::new(Mutex::new(router_config)),
            worker_ports: Arc::new(Mutex::new(HashMap::new())),
            worker_processes: Arc::new(Mutex::new(HashMap::new())),
            worker_rr_cursor: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            site_last_activity: Arc::new(Mutex::new(HashMap::new())),
            wake_locks: Arc::new(Mutex::new(HashMap::new())),
            router_handle: Arc::new(tokio::sync::Mutex::new(None)),
            ssl_router_handle: Arc::new(tokio::sync::Mutex::new(None)),
            ssl_port: Arc::new(Mutex::new(None)),
            api_port: Arc::new(Mutex::new(None)),
            cert_resolver,
            mail_catcher,
            active_tunnels: Arc::new(Mutex::new(HashMap::new())),
            redis_process: Arc::new(Mutex::new(None)),
            site_bg_processes: Arc::new(Mutex::new(HashMap::new())),
            adminer_worker: Arc::new(Mutex::new(None)),
            managed_module_processes: Arc::new(Mutex::new(HashMap::new())),
            mariadb_process: Arc::new(Mutex::new(None)),
            php_installs: Arc::new(Mutex::new(HashMap::new())),
            active_module_installs: Arc::new(Mutex::new(HashSet::new())),
            install_cancel_flags: Arc::new(Mutex::new(HashMap::new())),
            install_progress_notify: Arc::new(tokio::sync::Notify::new()),
            rename_locks: Arc::new(Mutex::new(HashSet::new())),
            notifications: Arc::new(Mutex::new(Vec::new())),
            activity_log: Arc::new(Mutex::new(Vec::new())),
            site_stats: Arc::new(Mutex::new(HashMap::new())),
            metrics_history: Arc::new(Mutex::new(Vec::new())),
            update_cache: Arc::new(Mutex::new(None)),
            settings_cache: Arc::new(Mutex::new(None)),
            site_security_cache: Arc::new(Mutex::new(HashMap::new())),
            wp_site_cache: Arc::new(Mutex::new(HashMap::new())),
            wp_snapshot_locks: Arc::new(Mutex::new(HashMap::new())),
            metrics_overview_cache: Arc::new(Mutex::new(MetricsOverviewCache::default())),
            health_summary_cache: Arc::new(Mutex::new(HealthSummaryCache::default())),
            php_ext_cache: Arc::new(Mutex::new(PhpExtCache::default())),
            agent_sync_gen: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            approved_db_scan_dirs: Arc::new(Mutex::new(Vec::new())),
            db_session_passwords: Arc::new(Mutex::new(HashMap::new())),
            startup_readiness: Arc::new(Mutex::new(StartupReadiness {
                mariadb: initial_mariadb.to_string(),
                mariadb_error: None,
                php_workers: initial_workers.to_string(),
                mail_catcher: "starting".to_string(),
            })),
            notif_tx,
            #[cfg(windows)]
            worker_job: create_kill_on_close_job(),
            started_at: std::time::Instant::now(),
            config_dir,
            sites_dir,
        }
    }

    fn load_data(config_dir: &Path) -> AppData {
        let file = config_dir.join("sites.json");
        if let Ok(content) = fs::read_to_string(file) {
            let mut data: AppData = serde_json::from_str(&content).unwrap_or_default();
            for site in &mut data.sites {
                if site.updated_at.trim().is_empty() {
                    site.updated_at = site.created_at.clone();
                }
            }
            data
        } else {
            AppData::default()
        }
    }

    fn save_data_checked(&self) -> Result<(), String> {
        let file = self.config_dir.join("sites.json");
        let serialized = {
            let data = self.data.lock().unwrap_or_else(|e| e.into_inner());
            serde_json::to_string_pretty(&*data)
                .map_err(|e| format!("Failed serializing sites.json: {e}"))?
        };
        let tmp = file.with_extension("json.tmp");
        if let Err(tmp_err) = fs::write(&tmp, &serialized) {
            fs::write(&file, &serialized)
                .map_err(|e| format!("Failed writing sites.json ({tmp_err}; fallback: {e})"))?;
        } else if let Err(rename_err) = fs::rename(&tmp, &file) {
            let write_res = fs::write(&file, &serialized);
            let _ = fs::remove_file(&tmp);
            write_res.map_err(|e| {
                format!("Failed replacing sites.json ({rename_err}; direct write: {e})")
            })?;
        }
        self.schedule_agent_exposure_sync();
        Ok(())
    }

    fn save_data(&self) {
        let _ = self.save_data_checked();
    }

    /// Debounces `sync_agent_exposure()` onto a background worker so rapid site mutations
    /// coalesce into a single manifest/shim write without blocking request handlers.
    pub fn schedule_agent_exposure_sync(&self) {
        use std::sync::atomic::Ordering;
        let gen = self.agent_sync_gen.fetch_add(1, Ordering::SeqCst).wrapping_add(1);
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let st = self.clone();
            handle.spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                if st.agent_sync_gen.load(Ordering::SeqCst) == gen {
                    let _ = tokio::task::spawn_blocking(move || {
                        let _ = st.sync_agent_exposure();
                    })
                    .await;
                }
            });
        }
    }

    fn load_router_config(config_dir: &Path) -> RouterConfig {
        let file = config_dir.join("router_config.json");
        if let Ok(content) = fs::read_to_string(file) {
            serde_json::from_str(&content).unwrap_or_default()
        } else {
            RouterConfig::default()
        }
    }

    #[allow(dead_code)]
    fn save_router_config(&self) {
        let file = self.config_dir.join("router_config.json");
        if let Ok(cfg) = self.router_config.lock() {
            if let Ok(json) = serde_json::to_string_pretty(&*cfg) {
                let _ = fs::write(file, json);
            }
        }
    }

    #[allow(dead_code)]
    pub fn get_router_config(&self) -> RouterConfig {
        self.router_config.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    #[allow(dead_code)]
    pub fn set_router_port(&self, port: u16) {
        {
            let mut cfg = self.router_config.lock().unwrap_or_else(|e| e.into_inner());
            cfg.active_port = port;
        }
        self.save_router_config();
    }

    pub fn list_sites(&self) -> Vec<LocalSite> {
        self.data.lock().unwrap_or_else(|e| e.into_inner()).sites.clone()
    }

    pub fn get_site(&self, id: &str) -> Option<LocalSite> {
        let clean = id.trim().to_lowercase();
        self.data
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sites
            .iter()
            .find(|s| s.id == id || s.domain.to_lowercase() == clean)
            .cloned()
    }

    pub fn resolve_site_by_host(&self, host: &str) -> Option<LocalSite> {
        let clean = host.trim().to_lowercase();
        let data = self.data.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(exact) = data.sites.iter().find(|s| {
            s.domain.to_lowercase() == clean
                || s.aliases.iter().any(|a| a.to_lowercase() == clean)
        }) {
            return Some(exact.clone());
        }
        // WordPress Multisite wildcard subdomain routing (*.domain)
        data.sites
            .iter()
            .find(|s| {
                s.multisite_mode
                    .as_deref()
                    .map(|m| m.eq_ignore_ascii_case("subdomain"))
                    .unwrap_or(false)
                    && {
                        let suffix = format!(".{}", s.domain.to_lowercase());
                        clean.len() > suffix.len() && clean.ends_with(&suffix)
                    }
            })
            .cloned()
    }

    pub fn add_site_alias(&self, id_or_domain: &str, alias: &str) -> Result<Vec<String>, String> {
        let validated = crate::hosts_manager::validate_domain(alias)?;
        let clean_alias = validated.to_lowercase();
        let clean_id = id_or_domain.trim().to_lowercase();

        let (site_domain, updated_aliases) = {
            let mut data = self.data.lock().map_err(|_| "State lock failed".to_string())?;
            if data.sites.iter().any(|s| {
                s.domain.to_lowercase() == clean_alias
                    || (s.id != id_or_domain
                        && s.domain.to_lowercase() != clean_id
                        && s.aliases.iter().any(|a| a.to_lowercase() == clean_alias))
            }) {
                return Err(format!("Domain '{}' is already assigned to a site", clean_alias));
            }
            let Some(site) = data
                .sites
                .iter_mut()
                .find(|s| s.id == id_or_domain || s.domain.to_lowercase() == clean_id)
            else {
                return Err("Site not found".to_string());
            };
            if !site.aliases.iter().any(|a| a.to_lowercase() == clean_alias) {
                site.aliases.push(clean_alias.clone());
            }
            (site.domain.clone(), site.aliases.clone())
        };

        self.save_data();
        let _ = crate::hosts_manager::sync_domain_to_hosts(&clean_alias);
        #[cfg(not(test))]
        {
            let _ = self.refresh_site_ssl_with_aliases(&site_domain, &updated_aliases);
        }
        let _ = site_domain;
        Ok(updated_aliases)
    }

    pub fn remove_site_alias(&self, id_or_domain: &str, alias: &str) -> Result<Vec<String>, String> {
        let clean_alias = alias.trim().to_lowercase();
        let clean_id = id_or_domain.trim().to_lowercase();

        let (site_domain, updated_aliases) = {
            let mut data = self.data.lock().map_err(|_| "State lock failed".to_string())?;
            let Some(site) = data
                .sites
                .iter_mut()
                .find(|s| s.id == id_or_domain || s.domain.to_lowercase() == clean_id)
            else {
                return Err("Site not found".to_string());
            };
            site.aliases.retain(|a| a.to_lowercase() != clean_alias);
            (site.domain.clone(), site.aliases.clone())
        };

        self.save_data();
        let _ = crate::hosts_manager::remove_domain_from_hosts(&clean_alias);
        #[cfg(not(test))]
        {
            let _ = self.refresh_site_ssl_with_aliases(&site_domain, &updated_aliases);
        }
        let _ = site_domain;
        Ok(updated_aliases)
    }

    pub fn add_site_redirect(
        &self,
        id_or_domain: &str,
        source: &str,
        target: &str,
        redirect_type: &str,
    ) -> Result<Vec<SiteRedirect>, String> {
        let clean_id = id_or_domain.trim().to_lowercase();
        let clean_source = source.trim();
        let clean_target = target.trim();
        if clean_source.is_empty() || !clean_source.starts_with('/') {
            return Err("Redirect source path must start with '/'".to_string());
        }
        if clean_target.is_empty() {
            return Err("Redirect target URL is required".to_string());
        }
        let rtype = if redirect_type.trim() == "302" { "302" } else { "301" };

        let updated = {
            let mut data = self.data.lock().map_err(|_| "State lock failed".to_string())?;
            let Some(site) = data
                .sites
                .iter_mut()
                .find(|s| s.id == id_or_domain || s.domain.to_lowercase() == clean_id)
            else {
                return Err("Site not found".to_string());
            };
            let entry = SiteRedirect {
                source: clean_source.to_string(),
                target: clean_target.to_string(),
                redirect_type: rtype.to_string(),
            };
            if let Some(existing) = site.redirects.iter_mut().find(|r| r.source == clean_source) {
                *existing = entry;
            } else {
                site.redirects.push(entry);
            }
            site.redirects.clone()
        };

        self.save_data();
        Ok(updated)
    }

    pub fn remove_site_redirect(
        &self,
        id_or_domain: &str,
        source: &str,
    ) -> Result<Vec<SiteRedirect>, String> {
        let clean_id = id_or_domain.trim().to_lowercase();
        let clean_source = source.trim();
        let updated = {
            let mut data = self.data.lock().map_err(|_| "State lock failed".to_string())?;
            let Some(site) = data
                .sites
                .iter_mut()
                .find(|s| s.id == id_or_domain || s.domain.to_lowercase() == clean_id)
            else {
                return Err("Site not found".to_string());
            };
            site.redirects.retain(|r| r.source != clean_source);
            site.redirects.clone()
        };
        self.save_data();
        Ok(updated)
    }

    pub fn touch_site_updated_at(&self, id_or_domain: &str) {
        let clean = id_or_domain.trim().to_lowercase();
        let mut updated = false;
        if let Ok(mut data) = self.data.lock() {
            if let Some(s) = data
                .sites
                .iter_mut()
                .find(|s| s.id == id_or_domain || s.domain.to_lowercase() == clean)
            {
                s.updated_at = chrono::Utc::now().to_rfc3339();
                updated = true;
            }
        }
        if updated {
            self.save_data();
        }
    }

    pub fn update_site_status(&self, id_or_domain: &str, status: &str) -> bool {
        let clean = id_or_domain.trim().to_lowercase();
        let mut data = self.data.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(s) = data.sites.iter_mut().find(|s| s.id == id_or_domain || s.domain.to_lowercase() == clean) {
            let sid = s.id.clone();
            s.status = status.to_string();
            s.updated_at = chrono::Utc::now().to_rfc3339();
            drop(data);
            self.save_data();
            self.invalidate_health_summary_cache(&sid);
            true
        } else {
            false
        }
    }

    pub fn update_site_preset(&self, id_or_domain: &str, preset: &str) -> bool {
        let clean = id_or_domain.trim().to_lowercase();
        let mut data = match self.data.lock() {
            Ok(d) => d,
            Err(_) => return false,
        };
        if let Some(s) = data.sites.iter_mut().find(|s| s.id == id_or_domain || s.domain.to_lowercase() == clean) {
            let sid = s.id.clone();
            s.php_preset = Some(preset.to_string());
            s.runtime = "php".to_string();
            s.updated_at = chrono::Utc::now().to_rfc3339();
            drop(data);
            self.save_data();
            self.invalidate_health_summary_cache(&sid);
            true
        } else {
            false
        }
    }

    pub fn update_site_php_version(&self, id_or_domain: &str, php_version: &str) -> Result<LocalSite, String> {
        let clean = id_or_domain.trim().to_lowercase();
        let site = {
            let mut data = self.data.lock().map_err(|_| "State lock failed".to_string())?;
            if let Some(s) = data.sites.iter_mut().find(|s| s.id == id_or_domain || s.domain.to_lowercase() == clean) {
                s.php_version = php_version.trim().to_string();
                s.runtime = "php".to_string();
                s.updated_at = chrono::Utc::now().to_rfc3339();
                s.clone()
            } else {
                return Err(format!("Site '{}' not found", id_or_domain));
            }
        };
        self.save_data();
        self.stop_domain_workers(&site.domain);
        if site.status == "active" {
            self.spawn_site_worker(&site);
        }
        self.invalidate_health_summary_cache(&site.id);
        Ok(site)
    }

    pub fn update_site_runtime(
        &self,
        id_or_domain: &str,
        runtime: &str,
        php_version: Option<&str>,
    ) -> Result<LocalSite, String> {
        let clean = id_or_domain.trim().to_lowercase();
        let site = {
            let mut data = self.data.lock().map_err(|_| "State lock failed".to_string())?;
            if let Some(s) = data.sites.iter_mut().find(|s| s.id == id_or_domain || s.domain.to_lowercase() == clean) {
                s.runtime = runtime.trim().to_string();
                if let Some(ver) = php_version {
                    s.php_version = ver.trim().to_string();
                }
                s.updated_at = chrono::Utc::now().to_rfc3339();
                s.clone()
            } else {
                return Err(format!("Site '{}' not found", id_or_domain));
            }
        };
        self.save_data();
        self.stop_domain_workers(&site.domain);
        if site.status == "active" {
            self.spawn_site_worker(&site);
        }
        self.invalidate_health_summary_cache(&site.id);
        Ok(site)
    }

    pub fn list_php_versions(&self) -> Vec<serde_json::Value> {
        let cached = crate::component_updates::load_php_catalog_cache(&self.config_dir)
            .map(|c| c.entries)
            .unwrap_or_default();
        crate::component_updates::merge_php_versions_list(&cached, false)
    }

    pub fn push_php_install_step(&self, install_id: &str, step: serde_json::Value, done: bool) {
        if let Ok(mut jobs) = self.php_installs.lock() {
            if jobs.len() > 32 {
                let cutoff = std::time::Duration::from_secs(600);
                jobs.retain(|k, v| {
                    k == install_id
                        || !v.done
                        || v.updated_at.map(|t| t.elapsed() < cutoff).unwrap_or(false)
                });
            }
            let job = jobs.entry(install_id.to_string()).or_default();
            if let Some(step_key) = step.get("step").and_then(|v| v.as_str()) {
                if let Some(existing) = job.steps.iter_mut().find(|s| {
                    s.get("step").and_then(|v| v.as_str()) == Some(step_key)
                }) {
                    *existing = step;
                } else {
                    job.steps.push(step);
                }
            } else {
                job.steps.push(step);
            }
            if done {
                job.done = true;
            }
            job.updated_at = Some(std::time::Instant::now());
        }
        self.install_progress_notify.notify_waiters();
    }

    pub fn try_acquire_module_install(
        &self,
        module_id: &str,
        install_id: &str,
    ) -> Result<(ModuleInstallGuard, Arc<AtomicBool>), String> {
        ModuleInstallGuard::try_acquire(
            self.active_module_installs.clone(),
            self.install_cancel_flags.clone(),
            module_id,
            install_id,
        )
    }

    /// Signals cancellation for an active install job.
    /// Returns `Some(true)` if an active flag was tripped, `Some(false)` if the job already completed,
    /// or `None` if `install_id` is unknown.
    pub fn cancel_module_install(&self, install_id: &str) -> Option<bool> {
        let flag = {
            let flags = self
                .install_cancel_flags
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            flags.get(install_id).cloned()
        };
        if let Some(f) = flag {
            f.store(true, Ordering::SeqCst);
            return Some(true);
        }
        let known_done = {
            let jobs = self
                .php_installs
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            jobs.get(install_id).map(|j| j.done)
        };
        known_done.map(|_| false)
    }

    pub fn push_install_progress(
        &self,
        install_id: &str,
        step: &str,
        label: &str,
        status: &str,
        progress: Option<u8>,
        message: Option<&str>,
        done: bool,
    ) {
        self.push_install_progress_with_meta(
            install_id,
            step,
            label,
            status,
            progress,
            message,
            None,
            done,
        );
    }

    pub fn push_install_progress_with_meta(
        &self,
        install_id: &str,
        step: &str,
        label: &str,
        status: &str,
        progress: Option<u8>,
        message: Option<&str>,
        extra: Option<serde_json::Value>,
        done: bool,
    ) {
        let mut obj = serde_json::json!({
            "step": step,
            "label": label,
            "status": status,
        });
        if let Some(p) = progress {
            obj["progress"] = serde_json::json!(p);
        }
        if let Some(m) = message {
            obj["message"] = serde_json::json!(m);
        }
        if let Some(serde_json::Value::Object(map)) = extra {
            if let Some(dst) = obj.as_object_mut() {
                for (k, v) in map {
                    dst.insert(k, v);
                }
            }
        }
        self.push_php_install_step(install_id, obj, done);
    }

    /// Updates a progress step in-place while preserving and appending timestamped log lines.
    pub fn append_install_progress(
        &self,
        install_id: &str,
        step: &str,
        label: &str,
        status: &str,
        progress: Option<u8>,
        log_line: Option<&str>,
        done: bool,
    ) {
        let mut merged_msg = String::new();
        if let Ok(jobs) = self.php_installs.lock() {
            if let Some(job) = jobs.get(install_id) {
                if let Some(existing) = job.steps.iter().find(|s| {
                    s.get("step").and_then(|v| v.as_str()) == Some(step)
                }) {
                    if let Some(prev) = existing.get("message").and_then(|v| v.as_str()) {
                        merged_msg = prev.to_string();
                    }
                }
            }
        }
        if let Some(line) = log_line.map(str::trim).filter(|s| !s.is_empty()) {
            let ts = chrono::Local::now().format("%H:%M:%S");
            let stamped = format!("[{}] {}", ts, line);
            if !merged_msg.lines().last().map(|l| l.ends_with(line)).unwrap_or(false) {
                if !merged_msg.is_empty() {
                    merged_msg.push('\n');
                }
                merged_msg.push_str(&stamped);
            }
        }
        self.push_install_progress(
            install_id,
            step,
            label,
            status,
            progress,
            if merged_msg.is_empty() { None } else { Some(merged_msg.as_str()) },
            done,
        );
    }

    pub fn certs_dir(&self) -> PathBuf {
        self.config_dir.join("certs")
    }

    pub fn get_default_sites_dir(&self) -> PathBuf {
        let saved_opt = self.get_cached_saved_settings();
        if let Some(custom) = saved_opt
            .get("default_sites_dir")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            let candidate = PathBuf::from(custom);
            if candidate.is_absolute() && candidate.parent().is_some() {
                return candidate;
            }
        }
        self.sites_dir.clone()
    }

    fn get_cached_saved_settings(&self) -> HashMap<String, String> {
        if let Ok(guard) = self.settings_cache.lock() {
            if let Some(cached) = guard.as_ref() {
                return cached.clone();
            }
        }
        let path = self.config_dir.join("desktop_settings.json");
        let saved = fs::read_to_string(path)
            .ok()
            .and_then(|content| serde_json::from_str::<HashMap<String, String>>(&content).ok())
            .unwrap_or_default();
        if let Ok(mut guard) = self.settings_cache.lock() {
            *guard = Some(saved.clone());
        }
        saved
    }

    pub fn site_dir(&self, site: &LocalSite) -> PathBuf {
        let trimmed = site.document_root.trim();
        if !trimmed.is_empty() {
            PathBuf::from(trimmed)
        } else {
            self.get_default_sites_dir().join(&site.domain)
        }
    }

    pub fn ensure_site_ssl(&self, domain: &str) -> Result<(), String> {
        let clean = domain.trim().to_lowercase();
        let aliases = self
            .get_site(&clean)
            .map(|s| s.aliases)
            .unwrap_or_default();
        let (cert, key) =
            crate::ssl::ensure_site_certificate_with_aliases(&self.certs_dir(), &clean, &aliases, false)?;
        let ck = crate::ssl::load_certified_key(&cert, &key)?;
        self.cert_resolver.insert_key(&clean, ck.clone());
        for alias in aliases {
            self.cert_resolver.insert_key(&alias, ck.clone());
        }
        self.invalidate_health_summary_cache(&clean);
        Ok(())
    }

    pub fn renew_site_ssl(&self, domain: &str) -> Result<(), String> {
        let clean = domain.trim().to_lowercase();
        let aliases = self
            .get_site(&clean)
            .map(|s| s.aliases)
            .unwrap_or_default();
        self.refresh_site_ssl_with_aliases(&clean, &aliases)
    }

    pub fn refresh_site_ssl_with_aliases(&self, domain: &str, aliases: &[String]) -> Result<(), String> {
        let clean = domain.trim().to_lowercase();
        let (cert, key) =
            crate::ssl::ensure_site_certificate_with_aliases(&self.certs_dir(), &clean, aliases, true)?;
        let ck = crate::ssl::load_certified_key(&cert, &key)?;
        self.cert_resolver.insert_key(&clean, ck.clone());
        for alias in aliases {
            self.cert_resolver.insert_key(alias, ck.clone());
        }
        self.invalidate_health_summary_cache(&clean);
        Ok(())
    }

    pub fn get_ssl_port(&self) -> Option<u16> {
        *self.ssl_port.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_ssl_port(&self, port: Option<u16>) {
        *self.ssl_port.lock().unwrap_or_else(|e| e.into_inner()) = port;
    }

    /// Formats the canonical browser URL for a local site using the active HTTP/HTTPS router ports.
    pub fn format_site_url(&self, site: &LocalSite) -> String {
        Self::format_site_url_with_ports(
            &site.domain,
            site.ssl_enabled,
            self.get_router_config().active_port,
            self.get_ssl_port(),
        )
    }

    /// Pure site URL formatter taking explicit router ports (avoids repeated lock lookups inside loops).
    pub fn format_site_url_with_ports(
        domain: &str,
        ssl_enabled: bool,
        active_port: u16,
        ssl_port: Option<u16>,
    ) -> String {
        if ssl_enabled {
            match ssl_port {
                Some(443) => format!("https://{}", domain),
                Some(p) => format!("https://{}:{}", domain, p),
                None if active_port == 80 => format!("http://{}", domain),
                None => format!("http://{}:{}", domain, active_port),
            }
        } else if active_port == 80 {
            format!("http://{}", domain)
        } else {
            format!("http://{}:{}", domain, active_port)
        }
    }

    fn site_security_path(&self, domain: &str) -> PathBuf {
        let clean = domain.trim().to_lowercase();
        self.config_dir.join("site_security").join(format!("{}.json", clean))
    }

    /// Returns `Some((username, sha256_password_hex))` when site password protection is active.
    pub fn get_site_pass_protect(&self, domain: &str) -> Option<(String, String)> {
        let clean = domain.trim().to_lowercase();
        if let Ok(cache) = self.site_security_cache.lock() {
            if let Some(cached) = cache.get(&clean) {
                return cached.clone();
            }
        }
        let path = self.site_security_path(&clean);
        let parsed = fs::read_to_string(path)
            .ok()
            .and_then(|content| serde_json::from_str::<serde_json::Value>(&content).ok())
            .and_then(|val| {
                if val.get("enabled").and_then(|v| v.as_bool()) != Some(true) {
                    return None;
                }
                let user = val.get("user").and_then(|v| v.as_str()).unwrap_or("admin").to_string();
                let hash = val.get("password_hash").and_then(|v| v.as_str())?.to_string();
                if hash.is_empty() {
                    return None;
                }
                Some((user, hash))
            });
        if let Ok(mut cache) = self.site_security_cache.lock() {
            cache.insert(clean, parsed.clone());
        }
        parsed
    }

    pub fn set_site_pass_protect(
        &self,
        domain: &str,
        enabled: bool,
        user: Option<&str>,
        password: Option<&str>,
    ) -> Result<(), String> {
        let clean = domain.trim().to_lowercase();
        let path = self.site_security_path(&clean);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut current: serde_json::Value = fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(|| serde_json::json!({}));

        current["enabled"] = serde_json::json!(enabled);
        if let Some(u) = user.map(str::trim).filter(|s| !s.is_empty()) {
            current["user"] = serde_json::json!(u);
        } else if current.get("user").is_none() {
            current["user"] = serde_json::json!("admin");
        }
        if let Some(p) = password.filter(|s| !s.is_empty()) {
            current["password_hash"] = serde_json::json!(hash_site_password_salted(p));
        } else if enabled && current.get("password_hash").and_then(|v| v.as_str()).unwrap_or("").is_empty() {
            return Err("A password is required to enable Password Protection".to_string());
        }

        let serialized = serde_json::to_string_pretty(&current).map_err(|e| e.to_string())?;
        fs::write(&path, serialized).map_err(|e| e.to_string())?;

        let cached_val = if enabled {
            let u = current.get("user").and_then(|v| v.as_str()).unwrap_or("admin").to_string();
            current
                .get("password_hash")
                .and_then(|v| v.as_str())
                .filter(|h| !h.is_empty())
                .map(|h| (u, h.to_string()))
        } else {
            None
        };
        if let Ok(mut cache) = self.site_security_cache.lock() {
            cache.insert(clean.clone(), cached_val);
        }
        self.invalidate_wp_cache(&clean);
        Ok(())
    }

    const WP_SITE_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(30);
    const WP_SITE_CACHE_MAX_ENTRIES: usize = 64;

    /// Returns a fresh (<30s) cached WordPress site snapshot for `key` if present.
    pub fn get_cached_wp_snapshot(&self, key: &str) -> Option<crate::wordpress::WpSiteSnapshot> {
        let mut cache = self.wp_site_cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((ts, snap)) = cache.get(key) {
            if ts.elapsed() < Self::WP_SITE_CACHE_TTL {
                return Some(snap.clone());
            }
            cache.remove(key);
        }
        None
    }

    /// Stores a bounded (max 64 entries) 30s WordPress site snapshot in memory.
    pub fn insert_cached_wp_snapshot(&self, key: &str, snapshot: crate::wordpress::WpSiteSnapshot) {
        let mut cache = self.wp_site_cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.retain(|_, (ts, _)| ts.elapsed() < Self::WP_SITE_CACHE_TTL);
        if !cache.contains_key(key) && cache.len() >= Self::WP_SITE_CACHE_MAX_ENTRIES {
            if let Some(oldest) = cache
                .iter()
                .min_by_key(|(_, (ts, _))| *ts)
                .map(|(k, _)| k.clone())
            {
                cache.remove(&oldest);
            }
        }
        cache.insert(key.to_string(), (std::time::Instant::now(), snapshot));
    }

    /// Invalidates cached WordPress site snapshot entries matching `key` (site id or domain).
    pub fn invalidate_wp_cache(&self, key: &str) {
        let clean = key.trim().to_lowercase();
        let matched = {
            let data = self.data.lock().unwrap_or_else(|e| e.into_inner());
            data.sites
                .iter()
                .find(|s| s.id == key || s.domain.to_lowercase() == clean)
                .map(|s| (s.id.clone(), s.domain.clone()))
        };
        let mut cache = self.wp_site_cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.remove(key);
        cache.remove(&clean);
        if let Some((sid, dom)) = matched {
            cache.remove(&sid);
            cache.remove(&dom);
            cache.remove(&dom.to_lowercase());
        }
    }

    /// Returns a per-site async mutex used to coalesce concurrent cold snapshot loads.
    pub fn wp_snapshot_lock(&self, key: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.wp_snapshot_locks.lock().unwrap_or_else(|e| e.into_inner());
        if locks.len() > 128 {
            locks.retain(|_, v| Arc::strong_count(v) > 1);
        }
        locks
            .entry(key.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    pub const METRICS_OVERVIEW_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(180);
    const HEALTH_SUMMARY_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(20);
    const HEALTH_SUMMARY_CACHE_MAX_ENTRIES: usize = 64;

    /// Invalidates the Desktop metrics-overview SWR cache and bumps generation so
    /// in-flight filesystem walks cannot repopulate stale data.
    pub fn invalidate_metrics_overview_cache(&self) {
        let mut cache = self
            .metrics_overview_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        cache.data = None;
        cache.generation = cache.generation.wrapping_add(1);
    }

    /// Returns `(current_generation, Some(cached))` if a fresh (<20s) health summary exists
    /// for `site_id`, or `(current_generation, None)` otherwise.
    pub fn get_cached_health_summary_or_gen(
        &self,
        site_id: &str,
    ) -> (u64, Option<serde_json::Value>) {
        let mut cache = self
            .health_summary_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let gen = cache.generation;
        if let Some((ts, val)) = cache.entries.get(site_id) {
            if ts.elapsed() < Self::HEALTH_SUMMARY_CACHE_TTL {
                return (gen, Some(val.clone()));
            }
            cache.entries.remove(site_id);
        }
        (gen, None)
    }

    /// Stores a bounded (max 64 entries) 20s health summary snapshot if no invalidation
    /// happened since `expected_gen` was observed.
    pub fn insert_cached_health_summary(
        &self,
        site_id: &str,
        expected_gen: u64,
        summary: serde_json::Value,
    ) {
        let mut cache = self
            .health_summary_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if cache.generation != expected_gen {
            return;
        }
        cache
            .entries
            .retain(|_, (ts, _)| ts.elapsed() < Self::HEALTH_SUMMARY_CACHE_TTL);
        if !cache.entries.contains_key(site_id)
            && cache.entries.len() >= Self::HEALTH_SUMMARY_CACHE_MAX_ENTRIES
        {
            if let Some(oldest) = cache
                .entries
                .iter()
                .min_by_key(|(_, (ts, _))| *ts)
                .map(|(k, _)| k.clone())
            {
                cache.entries.remove(&oldest);
            }
        }
        cache
            .entries
            .insert(site_id.to_string(), (std::time::Instant::now(), summary));
    }

    /// Invalidates cached health summary entries matching `id_or_domain` and bumps generation.
    pub fn invalidate_health_summary_cache(&self, id_or_domain: &str) {
        let clean = id_or_domain.trim().to_lowercase();
        let matched_id = {
            let data = self.data.lock().unwrap_or_else(|e| e.into_inner());
            data.sites
                .iter()
                .find(|s| s.id == id_or_domain || s.domain.to_lowercase() == clean)
                .map(|s| s.id.clone())
        };
        let mut cache = self
            .health_summary_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        cache.generation = cache.generation.wrapping_add(1);
        cache.entries.remove(id_or_domain);
        if let Some(sid) = matched_id {
            cache.entries.remove(&sid);
        }
    }

    /// Clears cached `php -m` extension lists (called after php.ini edits) and bumps generation.
    pub fn invalidate_php_ext_cache(&self) {
        let mut cache = self
            .php_ext_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        cache.entries.clear();
        cache.generation = cache.generation.wrapping_add(1);
    }

    /// Returns `true` if a worker port is currently registered for `domain_or_id`.
    /// Uses the same `worker_ports` map that `router.rs` checks before waking on-demand workers.
    pub fn is_site_worker_running(&self, domain_or_id: &str) -> bool {
        let clean_input = domain_or_id.trim().to_lowercase();
        if clean_input.is_empty() {
            return false;
        }
        let clean_domain = {
            let data = self.data.lock().unwrap_or_else(|e| e.into_inner());
            data.sites
                .iter()
                .find(|s| s.id == domain_or_id || s.domain.to_lowercase() == clean_input)
                .map(|s| s.domain.trim().to_lowercase())
                .unwrap_or(clean_input)
        };
        let ports = self.worker_ports.lock().unwrap_or_else(|e| e.into_inner());
        ports.get(&clean_domain).is_some_and(|list| !list.is_empty())
    }

    pub fn toggle_site_enabled(&self, id_or_domain: &str, enabled: bool) -> Result<LocalSite, String> {
        let clean = id_or_domain.trim().to_lowercase();
        {
            let mut data = self.data.lock().map_err(|_| "State lock failed".to_string())?;
            if let Some(s) = data.sites.iter_mut().find(|s| s.id == id_or_domain || s.domain.to_lowercase() == clean) {
                s.enabled = enabled;
            } else {
                return Err("Site not found".to_string());
            }
        }
        self.save_data();
        if enabled {
            self.start_site(id_or_domain)
        } else {
            self.stop_site(id_or_domain)
        }
    }

    pub fn try_acquire_rename_lock(&self, site_id: &str) -> Result<RenameLockGuard, String> {
        RenameLockGuard::try_acquire(self.rename_locks.clone(), site_id)
    }

    fn collect_site_log_files(&self, clean_domain: &str) -> Vec<(PathBuf, String)> {
        let dir = crate::logging::logs_dir(&self.config_dir);
        if !dir.is_dir() {
            return Vec::new();
        }
        let prefix = format!("{}.", clean_domain.trim().to_ascii_lowercase());
        let mut out = Vec::new();
        if let Ok(rd) = fs::read_dir(&dir) {
            for entry in rd.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let fname = entry.file_name().to_string_lossy().to_string();
                if fname.len() > prefix.len()
                    && fname[..prefix.len()].eq_ignore_ascii_case(&prefix)
                {
                    let suffix = &fname[prefix.len() - 1..];
                    if is_known_site_log_suffix(suffix) {
                        out.push((path, suffix.to_string()));
                    }
                }
            }
        }
        out.sort_by(|a, b| a.1.cmp(&b.1));
        out
    }

    fn count_active_bg_processes(&self, clean_domain: &str) -> usize {
        let prefix = format!("{}::", clean_domain.trim().to_ascii_lowercase());
        let mut guard = self
            .site_bg_processes
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut count = 0usize;
        for (k, entry) in guard.iter_mut() {
            if k.starts_with(&prefix) && matches!(entry.child.try_wait(), Ok(None)) {
                count += 1;
            }
        }
        count
    }

    fn preflight_rename_site_domain_internal(
        &self,
        site: &LocalSite,
        raw_new_domain: &str,
        move_directory_opt: Option<bool>,
    ) -> (RenamePreflightResult, bool) {
        let current_lower = site.domain.trim().to_lowercase();
        let trimmed_new = raw_new_domain.trim();
        let mut blockers = Vec::new();
        let mut warnings = Vec::new();
        let mut has_conflict = false;

        let (normalized_domain, syntax_ok) = match crate::hosts_manager::validate_domain(trimmed_new)
        {
            Ok(valid) => (valid.to_lowercase(), true),
            Err(err) => {
                blockers.push(err);
                (trimmed_new.to_lowercase(), false)
            }
        };

        if syntax_ok && normalized_domain == current_lower {
            blockers.push("New domain is the same as the current domain".to_string());
        }

        let doc_root = self.site_dir(site);
        let default_sites_dir = self.get_default_sites_dir();
        let default_root = default_sites_dir.join(&site.domain);
        let configured_sites_root = self.sites_dir.join(&site.domain);
        let is_custom_root = !paths_equal(&doc_root, &default_root)
            && !paths_equal(&doc_root, &configured_sites_root);
        let default_move_directory = !is_custom_root;
        let effective_move_directory = move_directory_opt.unwrap_or(default_move_directory);

        let unsafe_root = doc_root.parent().is_none()
            || paths_equal(&doc_root, &self.sites_dir)
            || paths_equal(&doc_root, &default_sites_dir)
            || paths_equal(&doc_root, &self.config_dir);
        if unsafe_root {
            blockers.push(
                "Site document root points to a protected or root directory and cannot be renamed safely"
                    .to_string(),
            );
        }

        if syntax_ok && normalized_domain != current_lower {
            let sites_snapshot = self.list_sites();
            for other in &sites_snapshot {
                if other.id == site.id {
                    continue;
                }
                if other.domain.eq_ignore_ascii_case(&normalized_domain) {
                    blockers.push(format!(
                        "Domain '{}' is already used by another site",
                        normalized_domain
                    ));
                    has_conflict = true;
                    break;
                }
                if other
                    .aliases
                    .iter()
                    .any(|a| a.eq_ignore_ascii_case(&normalized_domain))
                {
                    blockers.push(format!(
                        "Domain '{}' is already assigned as an alias on site '{}'",
                        normalized_domain, other.domain
                    ));
                    has_conflict = true;
                    break;
                }
            }

            if site
                .aliases
                .iter()
                .any(|a| a.eq_ignore_ascii_case(&normalized_domain))
            {
                warnings.push(format!(
                    "'{}' is currently an alias on this site and will be removed from aliases on commit.",
                    normalized_domain
                ));
            }

            if effective_move_directory && !unsafe_root {
                let target_dir = doc_root
                    .parent()
                    .map(|p| p.join(&normalized_domain))
                    .unwrap_or_else(|| default_sites_dir.join(&normalized_domain));
                if !paths_equal(&doc_root, &target_dir) && target_dir.exists() {
                    blockers.push(format!(
                        "Target directory '{}' already exists on disk",
                        target_dir.display()
                    ));
                    has_conflict = true;
                }
            }
        }

        if is_custom_root && !effective_move_directory {
            warnings.push(
                "Custom document root detected: the folder will remain at its current location unless you opt in to moving it."
                    .to_string(),
            );
        }

        let wordpress_detected = site.php_preset.as_deref() == Some("wordpress")
            || crate::wordpress::is_wp_installed(&doc_root);
        let wp_cfg_content = fs::read_to_string(doc_root.join("wp-config.php")).unwrap_or_default();
        let is_multisite = site.multisite_mode.is_some()
            || crate::wordpress::has_wp_config_constant(&wp_cfg_content, "MULTISITE")
            || crate::wordpress::has_wp_config_constant(&wp_cfg_content, "DOMAIN_CURRENT_SITE");
        if is_multisite {
            warnings.push(
                "WordPress Multisite detected: subdomain mappings and network database tables may need manual review after rename."
                    .to_string(),
            );
        }

        let env_file_detected = find_site_env_path(&doc_root).is_some();

        let backups_count =
            crate::backups::list_site_backups_for(&default_sites_dir, &site.id, &site.domain).len();
        let logs_count = self.collect_site_log_files(&current_lower).len();
        let mail_count = self.mail_catcher.count_for_site_domain(&current_lower);
        let has_password_protection = self.get_site_pass_protect(&current_lower).is_some();
        let active_tunnel = crate::tunnels::get_site_tunnel(self, &current_lower).is_some();
        let active_bg_processes = self.count_active_bg_processes(&current_lower);
        let has_vscode_launch = crate::xdebug::has_vscode_launch_config(&doc_root);

        if active_tunnel {
            warnings.push(format!(
                "Active Cloudflare Quick Tunnel (--http-host-header {}) will be stopped during rename.",
                site.domain
            ));
        }
        if active_bg_processes > 0 {
            warnings.push(format!(
                "{} active background process(es) will be stopped during rename and restarted afterwards if the site is active.",
                active_bg_processes
            ));
        }
        if site.ssl_enabled {
            warnings.push(
                "Local TLS certificate will be regenerated for the new domain.".to_string(),
            );
        }

        let s3_cfg = crate::backup_scheduler::load_s3_config(self, false);
        let s3_configured = s3_cfg.enabled
            && !s3_cfg.endpoint.trim().is_empty()
            && !s3_cfg.bucket.trim().is_empty()
            && !s3_cfg.access_key_id.trim().is_empty()
            && (s3_cfg.has_secret || !s3_cfg.secret_access_key.trim().is_empty());
        if !site.backup_schedule.eq_ignore_ascii_case("off") || s3_configured {
            warnings.push(
                "Remote S3 backups created before rename keep the previous domain prefix; future scheduled backups will use the new domain."
                    .to_string(),
            );
        }

        let remaining_aliases = site
            .aliases
            .iter()
            .filter(|a| !a.eq_ignore_ascii_case(&normalized_domain))
            .count();
        if remaining_aliases > 0 {
            warnings.push(format!(
                "Site has {} domain alias(es) that will remain configured after rename.",
                remaining_aliases
            ));
        }

        let result = RenamePreflightResult {
            valid: blockers.is_empty(),
            current_domain: site.domain.clone(),
            normalized_domain,
            is_custom_root,
            default_move_directory,
            wordpress_detected,
            is_multisite,
            env_file_detected,
            ssl_enabled: site.ssl_enabled,
            blockers,
            warnings,
            impacts: RenamePreflightImpacts {
                backups_count,
                logs_count,
                mail_count,
                has_password_protection,
                active_tunnel,
                active_bg_processes,
                has_vscode_launch,
            },
        };
        (result, has_conflict)
    }

    pub fn preflight_rename_site_domain(
        &self,
        id_or_domain: &str,
        req: RenamePreflightRequest,
    ) -> Result<RenamePreflightResult, String> {
        let site = self
            .get_site(id_or_domain)
            .ok_or_else(|| "Site not found".to_string())?;
        let (res, _) =
            self.preflight_rename_site_domain_internal(&site, &req.new_domain, req.move_directory);
        Ok(res)
    }

    fn execute_rename_rollback(&self, ops: Vec<RollbackOp>) -> Vec<String> {
        let mut errors = Vec::new();
        for op in ops.into_iter().rev() {
            match op {
                RollbackOp::MovePath { from, to } => {
                    if from.exists() && !paths_equal(&from, &to) {
                        if let Some(parent) = to.parent() {
                            let _ = fs::create_dir_all(parent);
                        }
                        if let Err(e) = fs::rename(&from, &to) {
                            let msg = format!(
                                "Failed moving {} back to {}: {}",
                                from.display(),
                                to.display(),
                                e
                            );
                            crate::logging::error("rename-rollback", &msg);
                            errors.push(msg);
                        }
                    }
                }
                RollbackOp::WriteFile { path, previous } => match previous {
                    Some(bytes) => {
                        if let Some(parent) = path.parent() {
                            let _ = fs::create_dir_all(parent);
                        }
                        if let Err(e) = fs::write(&path, &bytes) {
                            let msg = format!(
                                "Failed restoring file {}: {}",
                                path.display(),
                                e
                            );
                            crate::logging::error("rename-rollback", &msg);
                            errors.push(msg);
                        }
                    }
                    None => {
                        if path.exists() {
                            if let Err(e) = fs::remove_file(&path) {
                                let msg = format!(
                                    "Failed removing file {}: {}",
                                    path.display(),
                                    e
                                );
                                crate::logging::error("rename-rollback", &msg);
                                errors.push(msg);
                            }
                        }
                    }
                },
                RollbackOp::RestoreMailDomain {
                    from_domain,
                    to_domain,
                } => {
                    let _ = self
                        .mail_catcher
                        .rename_site_domain_in_inbox(&from_domain, &to_domain);
                }
                RollbackOp::RestoreHosts {
                    old_domain,
                    new_domain,
                    was_alias,
                } => {
                    #[cfg(not(test))]
                    {
                        if !was_alias {
                            if let Err(e) =
                                crate::hosts_manager::remove_domain_from_hosts(&new_domain)
                            {
                                let msg = format!(
                                    "Failed removing new domain '{}' from hosts during rollback: {}",
                                    new_domain, e
                                );
                                crate::logging::error("rename-rollback", &msg);
                                errors.push(msg);
                            }
                        }
                        if let Err(e) = crate::hosts_manager::sync_domain_to_hosts(&old_domain) {
                            let msg = format!(
                                "Failed restoring old domain '{}' to hosts during rollback: {}",
                                old_domain, e
                            );
                            crate::logging::error("rename-rollback", &msg);
                            errors.push(msg);
                        }
                    }
                    #[cfg(test)]
                    {
                        let _ = (&old_domain, &new_domain, was_alias);
                    }
                }
                RollbackOp::RestoreCertResolver {
                    old_domain,
                    new_domain,
                    old_aliases,
                    certs_dir,
                    remove_new_cert_dir,
                } => {
                    self.cert_resolver.remove_key(&new_domain);
                    if remove_new_cert_dir {
                        let new_cdir = certs_dir.join(&new_domain);
                        if new_cdir.is_dir() {
                            let _ = fs::remove_dir_all(&new_cdir);
                        }
                    }
                    let _ = self
                        .cert_resolver
                        .load_domain_from_dir(&certs_dir, &old_domain);
                    if !old_aliases.is_empty() {
                        self.cert_resolver.register_aliases(&old_domain, &old_aliases);
                    }
                }
                RollbackOp::ReverseWpSearchReplace {
                    doc_root,
                    search,
                    replace,
                } => {
                    if let Err(e) =
                        crate::wordpress::search_replace_wp(&doc_root, &search, &replace, false)
                    {
                        let msg = format!(
                            "Failed reversing WordPress search-replace ({} -> {}): {}",
                            search, replace, e
                        );
                        crate::logging::error("rename-rollback", &msg);
                        errors.push(msg);
                    }
                }
                RollbackOp::RestoreSiteRecord { site, persist } => {
                    {
                        let mut data = self.data.lock().unwrap_or_else(|e| e.into_inner());
                        if let Some(s) = data.sites.iter_mut().find(|s| s.id == site.id) {
                            *s = site.clone();
                        }
                    }
                    if persist {
                        if let Err(e) = self.save_data_checked() {
                            let msg = format!("Failed restoring sites.json during rollback: {}", e);
                            crate::logging::error("rename-rollback", &msg);
                            errors.push(msg);
                        }
                    }
                }
                RollbackOp::RestartSite { site_id, proc_ids } => {
                    let _ = self.start_site(&site_id);
                    for pid in proc_ids {
                        let _ = crate::processes::start_site_process(self, &site_id, &pid);
                    }
                }
            }
        }
        errors
    }

    pub fn rename_site_domain_safe(
        &self,
        id_or_domain: &str,
        req: RenameSiteRequest,
    ) -> Result<RenameSiteOutcome, RenameSiteError> {
        let initial_site = self.get_site(id_or_domain).ok_or_else(|| RenameSiteError {
            kind: RenameErrorKind::NotFound,
            message: "Site not found".to_string(),
            rolled_back: false,
            rollback_errors: Vec::new(),
            steps: Vec::new(),
        })?;

        let _lock_guard = self
            .try_acquire_rename_lock(&initial_site.id)
            .map_err(|msg| RenameSiteError {
                kind: RenameErrorKind::Conflict,
                message: msg,
                rolled_back: false,
                rollback_errors: Vec::new(),
                steps: Vec::new(),
            })?;

        let site = self.get_site(&initial_site.id).ok_or_else(|| RenameSiteError {
            kind: RenameErrorKind::NotFound,
            message: "Site not found".to_string(),
            rolled_back: false,
            rollback_errors: Vec::new(),
            steps: Vec::new(),
        })?;

        let (preflight, has_conflict) =
            self.preflight_rename_site_domain_internal(&site, &req.new_domain, req.move_directory);
        if !preflight.valid {
            return Err(RenameSiteError {
                kind: if has_conflict {
                    RenameErrorKind::Conflict
                } else {
                    RenameErrorKind::BadRequest
                },
                message: preflight.blockers.join("; "),
                rolled_back: false,
                rollback_errors: Vec::new(),
                steps: Vec::new(),
            });
        }

        let old_domain = site.domain.clone();
        let clean_old = old_domain.trim().to_lowercase();
        let clean_new = preflight.normalized_domain.clone();
        let site_id = site.id.clone();
        let old_dir = self.site_dir(&site);
        let move_directory = req.move_directory.unwrap_or(preflight.default_move_directory);
        let new_dir = if move_directory {
            old_dir
                .parent()
                .map(|p| p.join(&clean_new))
                .unwrap_or_else(|| self.get_default_sites_dir().join(&clean_new))
        } else {
            old_dir.clone()
        };
        let create_backup = req.create_backup.unwrap_or(false);
        let rewrite_urls = req.rewrite_urls.unwrap_or(false);
        let regenerate_ssl = req.regenerate_ssl.unwrap_or(site.ssl_enabled);
        let was_alias = site
            .aliases
            .iter()
            .any(|a| a.eq_ignore_ascii_case(&clean_new));
        let updated_aliases: Vec<String> = site
            .aliases
            .iter()
            .filter(|a| !a.eq_ignore_ascii_case(&clean_new))
            .cloned()
            .collect();

        let mut warnings = preflight.warnings;
        let mut steps = Vec::new();
        let mut rollback_ops: Vec<RollbackOp> = Vec::new();
        let mut backup_filename: Option<String> = None;

        let fail_with_rollback = |state: &AppState,
                                  kind: RenameErrorKind,
                                  msg: String,
                                  ops: Vec<RollbackOp>,
                                  mut steps: Vec<RenameStepRecord>,
                                  step_name: &str|
         -> RenameSiteError {
            steps.push(RenameStepRecord {
                step: step_name.to_string(),
                status: "error".to_string(),
                detail: msg.clone(),
            });
            let had_ops = !ops.is_empty();
            let rollback_errors = state.execute_rename_rollback(ops);
            RenameSiteError {
                kind,
                message: msg,
                rolled_back: had_ops && rollback_errors.is_empty(),
                rollback_errors,
                steps,
            }
        };

        steps.push(RenameStepRecord {
            step: "preflight".to_string(),
            status: "done".to_string(),
            detail: format!("Validated rename {} -> {}", clean_old, clean_new),
        });

        // Step 2: Optional pre-rename backup (runs before moving or mutating anything)
        if create_backup {
            let sites_dir = self.get_default_sites_dir();
            let keep_count: usize = self
                .get_settings()
                .get("backup_retention_count")
                .and_then(|v| v.trim().parse::<usize>().ok())
                .unwrap_or(crate::backups::DEFAULT_BACKUP_RETENTION_COUNT);
            match crate::backups::create_archive_for_sites_dir(
                &sites_dir,
                &old_dir,
                &clean_old,
                self.get_mariadb_port(),
                keep_count,
            ) {
                Ok((entry, _)) => {
                    backup_filename = Some(entry.filename.clone());
                    steps.push(RenameStepRecord {
                        step: "backup".to_string(),
                        status: "done".to_string(),
                        detail: format!("Created pre-rename backup {}", entry.filename),
                    });
                }
                Err(e) => {
                    return Err(fail_with_rollback(
                        self,
                        RenameErrorKind::Internal,
                        format!("Pre-rename backup failed: {e}"),
                        rollback_ops,
                        steps,
                        "backup",
                    ));
                }
            }
        } else {
            steps.push(RenameStepRecord {
                step: "backup".to_string(),
                status: "skipped".to_string(),
                detail: "Pre-rename backup skipped".to_string(),
            });
        }

        // Step 3: Stop running processes, tunnels, and site HTTP workers (even if !was_active)
        let was_active = site.status.eq_ignore_ascii_case("active");
        let running_proc_ids =
            crate::processes::stop_running_processes_for_domain(&self.site_bg_processes, &clean_old);
        let stopped_tunnel = crate::tunnels::stop_site_tunnel(self, &clean_old);
        if was_active {
            rollback_ops.push(RollbackOp::RestartSite {
                site_id: site_id.clone(),
                proc_ids: running_proc_ids.clone(),
            });
        }
        rollback_ops.push(RollbackOp::RestoreSiteRecord {
            site: site.clone(),
            persist: true,
        });
        if was_active {
            let _ = self.stop_site(&site_id);
        } else {
            self.stop_domain_workers(&clean_old);
        }
        steps.push(RenameStepRecord {
            step: "stop_services".to_string(),
            status: "done".to_string(),
            detail: format!(
                "Stopped site workers (active={}), tunnel={}, background_processes={}",
                was_active,
                stopped_tunnel,
                running_proc_ids.len()
            ),
        });

        // Step 4: Move site directory only when move_directory && old_dir.exists()
        let active_doc_root = if move_directory {
            if old_dir.exists() {
                if paths_equal(&old_dir, &new_dir) {
                    steps.push(RenameStepRecord {
                        step: "move_directory".to_string(),
                        status: "skipped".to_string(),
                        detail: format!("Site directory path unchanged ({})", old_dir.display()),
                    });
                    new_dir.clone()
                } else if new_dir.exists() {
                    return Err(fail_with_rollback(
                        self,
                        RenameErrorKind::Conflict,
                        format!("Target directory '{}' already exists on disk", new_dir.display()),
                        rollback_ops,
                        steps,
                        "move_directory",
                    ));
                } else {
                    if let Some(parent) = new_dir.parent() {
                        if let Err(e) = fs::create_dir_all(parent) {
                            return Err(fail_with_rollback(
                                self,
                                RenameErrorKind::Internal,
                                format!("Failed creating parent directory: {e}"),
                                rollback_ops,
                                steps,
                                "move_directory",
                            ));
                        }
                    }
                    let mut rename_res = fs::rename(&old_dir, &new_dir);
                    if rename_res.is_err() {
                        for _ in 0..2 {
                            std::thread::sleep(std::time::Duration::from_millis(90));
                            rename_res = fs::rename(&old_dir, &new_dir);
                            if rename_res.is_ok() {
                                break;
                            }
                        }
                    }
                    if let Err(e) = rename_res {
                        return Err(fail_with_rollback(
                            self,
                            RenameErrorKind::Internal,
                            format!(
                                "Failed moving site folder '{}' -> '{}': {}",
                                old_dir.display(),
                                new_dir.display(),
                                e
                            ),
                            rollback_ops,
                            steps,
                            "move_directory",
                        ));
                    }
                    rollback_ops.push(RollbackOp::MovePath {
                        from: new_dir.clone(),
                        to: old_dir.clone(),
                    });
                    steps.push(RenameStepRecord {
                        step: "move_directory".to_string(),
                        status: "done".to_string(),
                        detail: format!("Moved {} -> {}", old_dir.display(), new_dir.display()),
                    });
                    new_dir.clone()
                }
            } else {
                let w = format!(
                    "Source directory '{}' was not found on disk; updated document_root metadata to '{}'.",
                    old_dir.display(),
                    new_dir.display()
                );
                warnings.push(w.clone());
                steps.push(RenameStepRecord {
                    step: "move_directory".to_string(),
                    status: "warn".to_string(),
                    detail: w,
                });
                new_dir.clone()
            }
        } else {
            steps.push(RenameStepRecord {
                step: "move_directory".to_string(),
                status: "skipped".to_string(),
                detail: format!("Kept existing document root {}", old_dir.display()),
            });
            old_dir.clone()
        };

        // Step 5a: Move site_security/{old}.json -> {new}.json
        let old_sec = self.site_security_path(&clean_old);
        let new_sec = self.site_security_path(&clean_new);
        if old_sec.is_file() {
            if new_sec.exists() {
                return Err(fail_with_rollback(
                    self,
                    RenameErrorKind::Conflict,
                    format!(
                        "Target password-protection file '{}' already exists",
                        new_sec.display()
                    ),
                    rollback_ops,
                    steps,
                    "security",
                ));
            }
            if let Some(parent) = new_sec.parent() {
                if let Err(e) = fs::create_dir_all(parent) {
                    return Err(fail_with_rollback(
                        self,
                        RenameErrorKind::Internal,
                        format!("Failed creating site_security directory: {e}"),
                        rollback_ops,
                        steps,
                        "security",
                    ));
                }
            }
            if let Err(e) = fs::rename(&old_sec, &new_sec) {
                return Err(fail_with_rollback(
                    self,
                    RenameErrorKind::Internal,
                    format!("Failed moving password-protection file: {e}"),
                    rollback_ops,
                    steps,
                    "security",
                ));
            }
            rollback_ops.push(RollbackOp::MovePath {
                from: new_sec.clone(),
                to: old_sec,
            });
            steps.push(RenameStepRecord {
                step: "security".to_string(),
                status: "done".to_string(),
                detail: "Migrated password protection configuration".to_string(),
            });
        } else {
            steps.push(RenameStepRecord {
                step: "security".to_string(),
                status: "skipped".to_string(),
                detail: "No password protection configuration to move".to_string(),
            });
        }

        // Step 5b: Move logs/{old}.* -> {new}.*
        flush_access_logs_if_active();
        let logs_dir = crate::logging::logs_dir(&self.config_dir);
        let log_files = self.collect_site_log_files(&clean_old);
        let mut moved_logs = 0usize;
        for (old_log, suffix) in log_files {
            let new_log = logs_dir.join(format!("{}{}", clean_new, suffix));
            if new_log.exists() {
                return Err(fail_with_rollback(
                    self,
                    RenameErrorKind::Conflict,
                    format!("Target log file '{}' already exists", new_log.display()),
                    rollback_ops,
                    steps,
                    "logs",
                ));
            }
            if let Err(e) = fs::rename(&old_log, &new_log) {
                return Err(fail_with_rollback(
                    self,
                    RenameErrorKind::Internal,
                    format!(
                        "Failed renaming log file '{}' -> '{}': {}",
                        old_log.display(),
                        new_log.display(),
                        e
                    ),
                    rollback_ops,
                    steps,
                    "logs",
                ));
            }
            rollback_ops.push(RollbackOp::MovePath {
                from: new_log,
                to: old_log,
            });
            moved_logs += 1;
        }
        steps.push(RenameStepRecord {
            step: "logs".to_string(),
            status: if moved_logs > 0 { "done" } else { "skipped" }.to_string(),
            detail: if moved_logs > 0 {
                format!("Migrated {} site log file(s)", moved_logs)
            } else {
                "No site log files to migrate".to_string()
            },
        });

        // Step 5c: Move thumbnails/{sanitize(old)}.{bin,ct} -> {sanitize(new)}.{bin,ct}
        let thumb_dir = crate::cleanup::thumbnails_cache_dir(&self.config_dir);
        let old_thumb_key = sanitize_thumb_domain_key(&clean_old);
        let new_thumb_key = sanitize_thumb_domain_key(&clean_new);
        let mut moved_thumbs = 0usize;
        for ext in ["bin", "ct"] {
            let old_t = thumb_dir.join(format!("{}.{}", old_thumb_key, ext));
            let new_t = thumb_dir.join(format!("{}.{}", new_thumb_key, ext));
            if old_t.is_file() {
                if !new_t.exists() {
                    if let Err(e) = fs::rename(&old_t, &new_t) {
                        return Err(fail_with_rollback(
                            self,
                            RenameErrorKind::Internal,
                            format!("Failed moving thumbnail cache '{}': {}", old_t.display(), e),
                            rollback_ops,
                            steps,
                            "thumbnails",
                        ));
                    }
                    rollback_ops.push(RollbackOp::MovePath {
                        from: new_t,
                        to: old_t,
                    });
                } else {
                    let prev_bytes = fs::read(&old_t).ok();
                    if let Err(e) = fs::remove_file(&old_t) {
                        return Err(fail_with_rollback(
                            self,
                            RenameErrorKind::Internal,
                            format!("Failed removing stale thumbnail '{}': {}", old_t.display(), e),
                            rollback_ops,
                            steps,
                            "thumbnails",
                        ));
                    }
                    if let Some(bytes) = prev_bytes {
                        rollback_ops.push(RollbackOp::WriteFile {
                            path: old_t,
                            previous: Some(bytes),
                        });
                    }
                }
                moved_thumbs += 1;
            }
        }
        steps.push(RenameStepRecord {
            step: "thumbnails".to_string(),
            status: if moved_thumbs > 0 { "done" } else { "skipped" }.to_string(),
            detail: if moved_thumbs > 0 {
                format!("Migrated {} cached thumbnail file(s)", moved_thumbs)
            } else {
                "No cached thumbnail files to migrate".to_string()
            },
        });

        // Step 5d: Move local backup dirs & re-prefix archive + .meta.json files
        let default_sites_dir = self.get_default_sites_dir();
        let old_bdirs = crate::backups::backup_dirs_for_domain(&default_sites_dir, &clean_old);
        let new_bdirs = crate::backups::backup_dirs_for_domain(&default_sites_dir, &clean_new);
        let old_file_prefix = format!("{}-", clean_old.replace(['/', '\\'], "_"));
        let new_file_prefix = format!("{}-", clean_new.replace(['/', '\\'], "_"));
        let mut moved_backup_files = 0usize;
        for (old_bdir, new_bdir) in old_bdirs.into_iter().zip(new_bdirs.into_iter()) {
            if !old_bdir.is_dir() {
                continue;
            }
            if new_bdir.exists() {
                return Err(fail_with_rollback(
                    self,
                    RenameErrorKind::Conflict,
                    format!(
                        "Target backup directory '{}' already exists",
                        new_bdir.display()
                    ),
                    rollback_ops,
                    steps,
                    "backups",
                ));
            }
            if let Some(parent) = new_bdir.parent() {
                if let Err(e) = fs::create_dir_all(parent) {
                    return Err(fail_with_rollback(
                        self,
                        RenameErrorKind::Internal,
                        format!("Failed creating backup parent directory: {e}"),
                        rollback_ops,
                        steps,
                        "backups",
                    ));
                }
            }
            if let Err(e) = fs::rename(&old_bdir, &new_bdir) {
                return Err(fail_with_rollback(
                    self,
                    RenameErrorKind::Internal,
                    format!(
                        "Failed moving backup directory '{}' -> '{}': {}",
                        old_bdir.display(),
                        new_bdir.display(),
                        e
                    ),
                    rollback_ops,
                    steps,
                    "backups",
                ));
            }
            rollback_ops.push(RollbackOp::MovePath {
                from: new_bdir.clone(),
                to: old_bdir.clone(),
            });

            let entries: Vec<PathBuf> = match fs::read_dir(&new_bdir) {
                Ok(rd) => rd
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.is_file())
                    .collect(),
                Err(e) => {
                    return Err(fail_with_rollback(
                        self,
                        RenameErrorKind::Internal,
                        format!("Failed listing moved backup directory: {e}"),
                        rollback_ops,
                        steps,
                        "backups",
                    ));
                }
            };
            let mut entries = entries;
            entries.sort();

            for file_path in entries {
                let fname = match file_path.file_name().and_then(|s| s.to_str()) {
                    Some(n) => n.to_string(),
                    None => continue,
                };
                let mut current_path = file_path.clone();
                if fname.len() > old_file_prefix.len()
                    && fname[..old_file_prefix.len()].eq_ignore_ascii_case(&old_file_prefix)
                {
                    let new_fname =
                        format!("{}{}", new_file_prefix, &fname[old_file_prefix.len()..]);
                    let renamed_path = new_bdir.join(&new_fname);
                    if renamed_path.exists() {
                        return Err(fail_with_rollback(
                            self,
                            RenameErrorKind::Conflict,
                            format!(
                                "Target backup file '{}' already exists",
                                renamed_path.display()
                            ),
                            rollback_ops,
                            steps,
                            "backups",
                        ));
                    }
                    if let Err(e) = fs::rename(&current_path, &renamed_path) {
                        return Err(fail_with_rollback(
                            self,
                            RenameErrorKind::Internal,
                            format!(
                                "Failed renaming backup file '{}' -> '{}': {}",
                                current_path.display(),
                                renamed_path.display(),
                                e
                            ),
                            rollback_ops,
                            steps,
                            "backups",
                        ));
                    }
                    rollback_ops.push(RollbackOp::MovePath {
                        from: renamed_path.clone(),
                        to: current_path.clone(),
                    });
                    if backup_filename
                        .as_deref()
                        .is_some_and(|b| b.eq_ignore_ascii_case(&fname))
                    {
                        backup_filename = Some(new_fname.clone());
                    }
                    current_path = renamed_path;
                    moved_backup_files += 1;
                }

                if current_path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .map(|n| n.to_ascii_lowercase().ends_with(".meta.json"))
                    .unwrap_or(false)
                {
                    if let Ok(prev_bytes) = fs::read(&current_path) {
                        if let Some(updated_bytes) = crate::backups::rewrite_meta_site_id_bytes(
                            &prev_bytes,
                            &clean_old,
                            &clean_new,
                        ) {
                            if let Err(e) = fs::write(&current_path, &updated_bytes) {
                                return Err(fail_with_rollback(
                                    self,
                                    RenameErrorKind::Internal,
                                    format!(
                                        "Failed updating backup sidecar metadata '{}': {}",
                                        current_path.display(),
                                        e
                                    ),
                                    rollback_ops,
                                    steps,
                                    "backups",
                                ));
                            }
                            rollback_ops.push(RollbackOp::WriteFile {
                                path: current_path,
                                previous: Some(prev_bytes),
                            });
                        }
                    }
                }
            }
        }
        steps.push(RenameStepRecord {
            step: "backups".to_string(),
            status: if moved_backup_files > 0 {
                "done"
            } else {
                "skipped"
            }
            .to_string(),
            detail: if moved_backup_files > 0 {
                format!("Migrated & re-prefixed {} backup file(s)", moved_backup_files)
            } else {
                "No local backup archives to migrate".to_string()
            },
        });

        // Step 6: Windows hosts sync (errors recorded as structured warnings)
        let mut hosts_errs = Vec::new();
        if let Err(e) = crate::hosts_manager::remove_domain_from_hosts(&old_domain) {
            hosts_errs.push(format!("remove '{}': {}", old_domain, e));
        }
        if let Err(e) = crate::hosts_manager::sync_domain_to_hosts(&clean_new) {
            hosts_errs.push(format!("sync '{}': {}", clean_new, e));
        }
        rollback_ops.push(RollbackOp::RestoreHosts {
            old_domain: clean_old.clone(),
            new_domain: clean_new.clone(),
            was_alias,
        });
        if hosts_errs.is_empty() {
            steps.push(RenameStepRecord {
                step: "hosts".to_string(),
                status: "done".to_string(),
                detail: format!("Updated Windows hosts entry {} -> {}", clean_old, clean_new),
            });
        } else {
            let w = format!("Windows hosts update had warnings: {}", hosts_errs.join("; "));
            warnings.push(w.clone());
            steps.push(RenameStepRecord {
                step: "hosts".to_string(),
                status: "warn".to_string(),
                detail: w,
            });
        }

        // Step 7: Optional SSL certificate regeneration (old certs/{old}/ removed only AFTER commit)
        let certs_dir = self.certs_dir();
        let ssl_regenerated = if site.ssl_enabled && regenerate_ssl {
            #[cfg(test)]
            {
                let cert_path = certs_dir.join(&clean_new).join("cert.pem");
                let key_path = certs_dir.join(&clean_new).join("key.pem");
                if cert_path.is_file() && key_path.is_file() {
                    match crate::ssl::load_certified_key(&cert_path, &key_path) {
                        Ok(ck) => {
                            self.cert_resolver.insert_key(&clean_new, ck.clone());
                            for alias in &updated_aliases {
                                self.cert_resolver.insert_key(alias, ck.clone());
                            }
                            rollback_ops.push(RollbackOp::RestoreCertResolver {
                                old_domain: clean_old.clone(),
                                new_domain: clean_new.clone(),
                                old_aliases: site.aliases.clone(),
                                certs_dir: certs_dir.clone(),
                                remove_new_cert_dir: false,
                            });
                            steps.push(RenameStepRecord {
                                step: "ssl".to_string(),
                                status: "done".to_string(),
                                detail: format!("Loaded local TLS certificate for {}", clean_new),
                            });
                            true
                        }
                        Err(e) => {
                            let w = format!(
                                "Local TLS certificate load warning for {}: {}",
                                clean_new, e
                            );
                            warnings.push(w.clone());
                            steps.push(RenameStepRecord {
                                step: "ssl".to_string(),
                                status: "warn".to_string(),
                                detail: w,
                            });
                            false
                        }
                    }
                } else {
                    steps.push(RenameStepRecord {
                        step: "ssl".to_string(),
                        status: "skipped".to_string(),
                        detail: "Skipped external mkcert regeneration in test mode".to_string(),
                    });
                    false
                }
            }
            #[cfg(not(test))]
            {
                let new_cert_dir_existed = certs_dir.join(&clean_new).exists();
                match crate::ssl::ensure_site_certificate_with_aliases(
                    &certs_dir,
                    &clean_new,
                    &updated_aliases,
                    true,
                ) {
                    Ok((cert_path, key_path)) => {
                        match crate::ssl::load_certified_key(&cert_path, &key_path) {
                            Ok(ck) => {
                                self.cert_resolver.insert_key(&clean_new, ck.clone());
                                for alias in &updated_aliases {
                                    self.cert_resolver.insert_key(alias, ck.clone());
                                }
                                rollback_ops.push(RollbackOp::RestoreCertResolver {
                                    old_domain: clean_old.clone(),
                                    new_domain: clean_new.clone(),
                                    old_aliases: site.aliases.clone(),
                                    certs_dir: certs_dir.clone(),
                                    remove_new_cert_dir: !new_cert_dir_existed,
                                });
                                steps.push(RenameStepRecord {
                                    step: "ssl".to_string(),
                                    status: "done".to_string(),
                                    detail: format!(
                                        "Regenerated local TLS certificate for {}",
                                        clean_new
                                    ),
                                });
                                true
                            }
                            Err(e) => {
                                let w = format!(
                                    "Generated TLS certificate could not be loaded for {}: {}",
                                    clean_new, e
                                );
                                warnings.push(w.clone());
                                steps.push(RenameStepRecord {
                                    step: "ssl".to_string(),
                                    status: "warn".to_string(),
                                    detail: w,
                                });
                                false
                            }
                        }
                    }
                    Err(e) => {
                        let w = format!(
                            "SSL certificate regeneration skipped for {}: {}",
                            clean_new, e
                        );
                        warnings.push(w.clone());
                        steps.push(RenameStepRecord {
                            step: "ssl".to_string(),
                            status: "warn".to_string(),
                            detail: w,
                        });
                        false
                    }
                }
            }
        } else {
            steps.push(RenameStepRecord {
                step: "ssl".to_string(),
                status: "skipped".to_string(),
                detail: if site.ssl_enabled {
                    "SSL certificate regeneration disabled by request".to_string()
                } else {
                    "SSL is disabled for this site".to_string()
                },
            });
            false
        };

        // Step 8: Optional URL / config rewriting & MailCatcher domain update
        if rewrite_urls {
            // 8a. WordPress wp-config.php & database search-replace
            let wp_cfg_path = active_doc_root.join("wp-config.php");
            if wp_cfg_path.is_file() {
                let prev_bytes = match fs::read(&wp_cfg_path) {
                    Ok(b) => b,
                    Err(e) => {
                        return Err(fail_with_rollback(
                            self,
                            RenameErrorKind::Internal,
                            format!("Failed reading wp-config.php: {e}"),
                            rollback_ops,
                            steps,
                            "rewrite_wp_config",
                        ));
                    }
                };
                let prev_str = String::from_utf8_lossy(&prev_bytes).to_string();
                let mut next_cfg = prev_str.clone();
                for key in ["WP_HOME", "WP_SITEURL"] {
                    if crate::wordpress::has_wp_config_constant(&next_cfg, key) {
                        if let Some(cur_val) =
                            crate::wordpress::read_wp_config_string(&next_cfg, key)
                        {
                            let updated_val =
                                replace_domain_host_in_text(&cur_val, &clean_old, &clean_new);
                            if updated_val != cur_val {
                                let esc = updated_val.replace('\'', "\\'");
                                next_cfg = crate::wordpress::upsert_wp_config_constant(
                                    &next_cfg,
                                    key,
                                    &format!("'{}'", esc),
                                );
                            }
                        }
                    }
                }
                if crate::wordpress::has_wp_config_constant(&next_cfg, "DOMAIN_CURRENT_SITE") {
                    let esc_dom = clean_new.replace('\'', "\\'");
                    next_cfg = crate::wordpress::upsert_wp_config_constant(
                        &next_cfg,
                        "DOMAIN_CURRENT_SITE",
                        &format!("'{}'", esc_dom),
                    );
                }
                if crate::wordpress::has_wp_config_constant(&next_cfg, "WP_CACHE_KEY_SALT") {
                    if let Some(cur_val) =
                        crate::wordpress::read_wp_config_string(&next_cfg, "WP_CACHE_KEY_SALT")
                    {
                        let updated_val =
                            replace_domain_host_in_text(&cur_val, &clean_old, &clean_new);
                        if updated_val != cur_val {
                            let esc = updated_val.replace('\'', "\\'");
                            next_cfg = crate::wordpress::upsert_wp_config_constant(
                                &next_cfg,
                                "WP_CACHE_KEY_SALT",
                                &format!("'{}'", esc),
                            );
                        }
                    }
                }
                if next_cfg != prev_str {
                    if let Err(e) = fs::write(&wp_cfg_path, next_cfg.as_bytes()) {
                        return Err(fail_with_rollback(
                            self,
                            RenameErrorKind::Internal,
                            format!("Failed writing wp-config.php: {e}"),
                            rollback_ops,
                            steps,
                            "rewrite_wp_config",
                        ));
                    }
                    rollback_ops.push(RollbackOp::WriteFile {
                        path: wp_cfg_path,
                        previous: Some(prev_bytes),
                    });
                    steps.push(RenameStepRecord {
                        step: "rewrite_wp_config".to_string(),
                        status: "done".to_string(),
                        detail: "Updated WordPress wp-config.php domain constants".to_string(),
                    });
                }
            }

            if site.php_preset.as_deref() == Some("wordpress")
                || crate::wordpress::is_wp_installed(&active_doc_root)
            {
                match crate::wordpress::search_replace_wp(
                    &active_doc_root,
                    &clean_old,
                    &clean_new,
                    false,
                ) {
                    Ok(res) => {
                        let replaced_count =
                            res.get("total_replacements").and_then(|v| v.as_u64()).unwrap_or(0);
                        rollback_ops.push(RollbackOp::ReverseWpSearchReplace {
                            doc_root: active_doc_root.clone(),
                            search: clean_new.clone(),
                            replace: clean_old.clone(),
                        });
                        steps.push(RenameStepRecord {
                            step: "rewrite_wp_db".to_string(),
                            status: "done".to_string(),
                            detail: format!(
                                "Ran WordPress serialized-safe DB search-replace ({} replacement(s))",
                                replaced_count
                            ),
                        });
                    }
                    Err(e) => {
                        let w = format!("WordPress DB URL search-replace skipped: {}", e);
                        warnings.push(w.clone());
                        steps.push(RenameStepRecord {
                            step: "rewrite_wp_db".to_string(),
                            status: "warn".to_string(),
                            detail: w,
                        });
                    }
                }
            }

            // 8b. .env file rewriting
            if let Some(env_path) = find_site_env_path(&active_doc_root) {
                let prev_bytes = match fs::read(&env_path) {
                    Ok(b) => b,
                    Err(e) => {
                        return Err(fail_with_rollback(
                            self,
                            RenameErrorKind::Internal,
                            format!("Failed reading {}: {}", env_path.display(), e),
                            rollback_ops,
                            steps,
                            "rewrite_env",
                        ));
                    }
                };
                let prev_text = String::from_utf8_lossy(&prev_bytes).to_string();
                if let Some(updated_env) = rewrite_env_content_for_rename(
                    &prev_text,
                    &clean_old,
                    &clean_new,
                    &old_dir,
                    &active_doc_root,
                    move_directory,
                ) {
                    if let Err(e) = fs::write(&env_path, updated_env.as_bytes()) {
                        return Err(fail_with_rollback(
                            self,
                            RenameErrorKind::Internal,
                            format!("Failed writing {}: {}", env_path.display(), e),
                            rollback_ops,
                            steps,
                            "rewrite_env",
                        ));
                    }
                    rollback_ops.push(RollbackOp::WriteFile {
                        path: env_path,
                        previous: Some(prev_bytes),
                    });
                    steps.push(RenameStepRecord {
                        step: "rewrite_env".to_string(),
                        status: "done".to_string(),
                        detail: "Updated .env domain URLs".to_string(),
                    });
                } else {
                    steps.push(RenameStepRecord {
                        step: "rewrite_env".to_string(),
                        status: "skipped".to_string(),
                        detail: "No .env URL entries matched old domain".to_string(),
                    });
                }
            }
        } else {
            steps.push(RenameStepRecord {
                step: "rewrite_urls".to_string(),
                status: "skipped".to_string(),
                detail: "URL and config rewriting skipped".to_string(),
            });
        }

        // 8c. .vscode/launch.json update (sync Xdebug config name and pathMappings)
        if rewrite_urls || move_directory {
            match crate::xdebug::update_vscode_launch_config_for_rename(
                &active_doc_root,
                &clean_old,
                &clean_new,
                &old_dir,
                &active_doc_root,
            ) {
                Ok(Some(prev_bytes)) => {
                    let launch_path = active_doc_root.join(".vscode").join("launch.json");
                    rollback_ops.push(RollbackOp::WriteFile {
                        path: launch_path,
                        previous: Some(prev_bytes),
                    });
                    steps.push(RenameStepRecord {
                        step: "vscode_launch".to_string(),
                        status: "done".to_string(),
                        detail: "Updated .vscode/launch.json Xdebug configuration".to_string(),
                    });
                }
                Ok(None) => {}
                Err(e) => {
                    return Err(fail_with_rollback(
                        self,
                        RenameErrorKind::Internal,
                        format!("Failed updating .vscode/launch.json: {e}"),
                        rollback_ops,
                        steps,
                        "vscode_launch",
                    ));
                }
            }
        }

        // 8d. Update mail_inbox.json domain tag
        let mail_updated = self
            .mail_catcher
            .rename_site_domain_in_inbox(&clean_old, &clean_new);
        if mail_updated > 0 {
            rollback_ops.push(RollbackOp::RestoreMailDomain {
                from_domain: clean_new.clone(),
                to_domain: clean_old.clone(),
            });
            steps.push(RenameStepRecord {
                step: "mail_inbox".to_string(),
                status: "done".to_string(),
                detail: format!("Re-tagged {} captured local email(s)", mail_updated),
            });
        }

        // Step 9: Commit LocalSite metadata to sites.json (last-moment collision guard)
        let prev_site_snapshot = {
            let mut data = self.data.lock().unwrap_or_else(|e| e.into_inner());
            let collision = data.sites.iter().any(|other| {
                other.id != site_id
                    && (other.domain.eq_ignore_ascii_case(&clean_new)
                        || other
                            .aliases
                            .iter()
                            .any(|a| a.eq_ignore_ascii_case(&clean_new)))
            });
            if collision {
                drop(data);
                return Err(fail_with_rollback(
                    self,
                    RenameErrorKind::Conflict,
                    format!("Domain '{}' was claimed by another site", clean_new),
                    rollback_ops,
                    steps,
                    "commit",
                ));
            }
            let Some(s) = data.sites.iter_mut().find(|s| s.id == site_id) else {
                drop(data);
                return Err(fail_with_rollback(
                    self,
                    RenameErrorKind::NotFound,
                    "Site record disappeared before commit".to_string(),
                    rollback_ops,
                    steps,
                    "commit",
                ));
            };
            let prev = s.clone();
            s.domain = clean_new.clone();
            s.document_root = active_doc_root.to_string_lossy().to_string();
            s.updated_at = chrono::Utc::now().to_rfc3339();
            s.aliases.retain(|a| !a.eq_ignore_ascii_case(&clean_new));
            prev
        };

        if let Err(e) = self.save_data_checked() {
            // sites.json could not be written, so restore in-memory records without retrying disk writes.
            for op in &mut rollback_ops {
                if let RollbackOp::RestoreSiteRecord { persist, .. } = op {
                    *persist = false;
                }
            }
            rollback_ops.push(RollbackOp::RestoreSiteRecord {
                site: prev_site_snapshot,
                persist: false,
            });
            return Err(fail_with_rollback(
                self,
                RenameErrorKind::Internal,
                e,
                rollback_ops,
                steps,
                "commit",
            ));
        }

        // Commit succeeded -> DISARM rollback stack!
        rollback_ops.clear();
        steps.push(RenameStepRecord {
            step: "commit".to_string(),
            status: "done".to_string(),
            detail: format!("Committed domain rename to {}", clean_new),
        });

        // Post-commit cleanup: remove old cert dir, prune old runtime maps, refresh caches
        if ssl_regenerated {
            let old_cert_dir = certs_dir.join(&clean_old);
            if old_cert_dir.is_dir() {
                let _ = fs::remove_dir_all(&old_cert_dir);
            }
            self.cert_resolver.remove_key(&clean_old);
        }
        self.prune_site_runtime_maps(&clean_old);
        self.site_security_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&clean_new);
        let _ = self.get_site_pass_protect(&clean_new);
        self.invalidate_wp_cache(&site_id);
        self.invalidate_wp_cache(&clean_old);
        self.invalidate_wp_cache(&clean_new);
        self.wp_snapshot_locks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&clean_old);
        self.invalidate_metrics_overview_cache();
        self.invalidate_health_summary_cache(&site_id);
        self.invalidate_health_summary_cache(&clean_old);

        if was_active {
            match self.start_site(&site_id) {
                Ok(_) => {
                    steps.push(RenameStepRecord {
                        step: "restart".to_string(),
                        status: "done".to_string(),
                        detail: format!("Restarted active site {}", clean_new),
                    });
                }
                Err(e) => {
                    let w = format!("Site renamed, but failed restarting site worker: {}", e);
                    warnings.push(w.clone());
                    steps.push(RenameStepRecord {
                        step: "restart".to_string(),
                        status: "warn".to_string(),
                        detail: w,
                    });
                }
            }
            for proc_id in &running_proc_ids {
                if let Err(e) = crate::processes::start_site_process(self, &site_id, proc_id) {
                    warnings.push(format!(
                        "Failed restarting background process '{}': {}",
                        proc_id, e
                    ));
                }
            }
        }

        let final_site = self.get_site(&site_id).ok_or_else(|| RenameSiteError {
            kind: RenameErrorKind::NotFound,
            message: "Site not found after commit".to_string(),
            rolled_back: false,
            rollback_errors: Vec::new(),
            steps: steps.clone(),
        })?;

        Ok(RenameSiteOutcome {
            site: final_site,
            steps,
            backup_filename,
            warnings,
        })
    }

    pub fn rename_site_domain(
        &self,
        id_or_domain: &str,
        new_domain: &str,
    ) -> Result<LocalSite, String> {
        self.rename_site_domain_safe(
            id_or_domain,
            RenameSiteRequest {
                new_domain: new_domain.to_string(),
                ..Default::default()
            },
        )
        .map(|out| out.site)
        .map_err(|err| err.message)
    }

    /// Returns all MariaDB database names referenced by a site's `wp-config.php`
    /// or `.env` (`DB_DATABASE` when `DB_CONNECTION` is mysql/mariadb/empty).
    pub fn site_mariadb_db_names(doc_root: &Path) -> Vec<String> {
        let mut dbs = Vec::new();
        if let Some(wp_db) = crate::wordpress::read_wp_mysql_db_name(doc_root) {
            let trimmed = wp_db.trim().to_string();
            if !trimmed.is_empty() {
                dbs.push(trimmed);
            }
        }
        let env_vars = Self::load_site_env_vars(doc_root);
        let conn = env_vars
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("DB_CONNECTION"))
            .map(|(_, v)| v.trim().to_ascii_lowercase())
            .unwrap_or_default();
        let is_mysql_conn = conn.is_empty() || conn == "mysql" || conn == "mariadb";
        if is_mysql_conn {
            for (k, v) in &env_vars {
                if k.eq_ignore_ascii_case("DB_DATABASE") {
                    let trimmed = v.trim().to_string();
                    if !trimmed.is_empty()
                        && !dbs.iter().any(|d| d.eq_ignore_ascii_case(&trimmed))
                    {
                        dbs.push(trimmed);
                    }
                }
            }
        }
        dbs
    }

    pub fn is_mariadb_db_used_by_any_site(&self, db_name: &str) -> bool {
        let target = db_name.trim().to_ascii_lowercase();
        if target.is_empty() {
            return false;
        }
        for site in self.list_sites() {
            let doc_root = self.site_dir(&site);
            if Self::site_mariadb_db_names(&doc_root)
                .iter()
                .any(|d| d.trim().to_ascii_lowercase() == target)
            {
                return true;
            }
        }
        false
    }

    pub fn set_db_site_link(&self, db_id: &str, site_id: Option<&str>) {
        if let Ok(mut d) = self.data.lock() {
            match site_id.map(str::trim).filter(|s| !s.is_empty()) {
                Some(sid) => {
                    d.db_site_links.insert(db_id.to_string(), sid.to_string());
                }
                None => {
                    d.db_site_links.remove(db_id);
                }
            }
        }
        self.save_data();
    }

    pub fn get_db_site_links(&self) -> HashMap<String, String> {
        self.data
            .lock()
            .map(|d| d.db_site_links.clone())
            .unwrap_or_default()
    }

    pub fn set_db_user_and_session_password(&self, db_id: &str, username: &str, password: &str) {
        if let Ok(mut d) = self.data.lock() {
            d.db_users.insert(db_id.to_string(), username.to_string());
        }
        if let Ok(mut pw) = self.db_session_passwords.lock() {
            pw.insert(db_id.to_string(), password.to_string());
        }
        self.save_data();
    }

    pub fn get_db_user(&self, db_id: &str) -> Option<String> {
        self.data
            .lock()
            .ok()
            .and_then(|d| d.db_users.get(db_id).cloned())
    }

    pub fn get_db_users(&self) -> HashMap<String, String> {
        self.data
            .lock()
            .map(|d| d.db_users.clone())
            .unwrap_or_default()
    }

    pub fn get_db_session_password(&self, db_id: &str) -> Option<String> {
        self.db_session_passwords
            .lock()
            .ok()
            .and_then(|m| m.get(db_id).cloned())
    }

    pub fn clear_db_metadata(&self, db_id: &str) {
        let mut changed = false;
        if let Ok(mut d) = self.data.lock() {
            if d.db_site_links.remove(db_id).is_some() {
                changed = true;
            }
            if d.db_users.remove(db_id).is_some() {
                changed = true;
            }
        }
        if let Ok(mut pw) = self.db_session_passwords.lock() {
            pw.remove(db_id);
        }
        if changed {
            self.save_data();
        }
    }

    fn detect_wp_prefix_in_mariadb(port: u16, db_name: &str) -> Option<String> {
        let rows = crate::mariadb::run_mysql_query(
            port,
            Some(db_name),
            "SHOW FULL TABLES WHERE Table_type = 'BASE TABLE'",
        )
        .ok()
        .and_then(|v| v["rows"].as_array().cloned())?;
        let tables: Vec<String> = rows
            .into_iter()
            .filter_map(|r| r.as_array()?.first()?.as_str().map(|s| s.to_string()))
            .collect();
        let lower_set: std::collections::HashSet<String> =
            tables.iter().map(|t| t.to_ascii_lowercase()).collect();
        for t in &tables {
            let low = t.to_ascii_lowercase();
            if let Some(prefix) = low.strip_suffix("options") {
                if lower_set.contains(&format!("{}posts", prefix))
                    && lower_set.contains(&format!("{}postmeta", prefix))
                    && prefix.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                {
                    return Some(t[..prefix.len()].to_string());
                }
            }
        }
        None
    }

    fn sanitize_clone_db_name(raw: &str, suffix: &str) -> String {
        let mut clean: String = raw
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' })
            .collect();
        while clean.contains("__") {
            clean = clean.replace("__", "_");
        }
        let trimmed = clean.trim_matches('_');
        let base = if trimmed.is_empty() { "site" } else { trimmed };
        let max_prefix = 52usize;
        let prefix: String = base.chars().take(max_prefix).collect();
        let prefix = prefix.trim_matches('_');
        let prefix = if prefix.is_empty() { "site" } else { prefix };
        if suffix.is_empty() {
            prefix.to_string()
        } else {
            format!("{}_{}", prefix, suffix)
        }
    }

    fn pick_unique_mariadb_name(
        domain: &str,
        suffix: &str,
        custom: Option<&str>,
        existing: &[String],
    ) -> Result<String, String> {
        if let Some(req) = custom.map(|s| s.trim()).filter(|s| !s.is_empty()) {
            let clean = crate::mariadb::sanitize_mysql_ident(req)?;
            let reserved = ["mysql", "information_schema", "performance_schema", "sys"];
            if reserved.iter().any(|r| r.eq_ignore_ascii_case(&clean)) {
                return Err(format!("Database name '{}' is reserved", clean));
            }
            if existing.iter().any(|d| d.eq_ignore_ascii_case(&clean)) {
                return Err(format!("Target database '{}' already exists", clean));
            }
            return Ok(clean);
        }

        let base = Self::sanitize_clone_db_name(domain, suffix);
        let mut candidate = base.clone();
        let mut idx = 2usize;
        while existing.iter().any(|d| d.eq_ignore_ascii_case(&candidate)) {
            let tag = format!("_{}", idx);
            let stem: String = base.chars().take(64usize.saturating_sub(tag.len())).collect();
            candidate = format!("{}{}", stem, tag);
            idx += 1;
        }
        Ok(candidate)
    }

    fn rewrite_clone_env_file(
        env_path: &Path,
        old_db: Option<&str>,
        new_db: Option<&str>,
        src_dir: &Path,
        dst_dir: &Path,
        pairs: &[(String, String)],
        target_base_url: &str,
        rewrite_urls: bool,
    ) {
        let Ok(content) = fs::read_to_string(env_path) else {
            return;
        };
        let src_dir_str = src_dir.to_string_lossy().to_string();
        let dst_dir_str = dst_dir.to_string_lossy().to_string();
        let src_dir_slash = src_dir_str.replace('\\', "/");
        let dst_dir_slash = dst_dir_str.replace('\\', "/");

        let mut changed = false;
        let mut out_lines = Vec::new();
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                out_lines.push(line.to_string());
                continue;
            }
            let has_export = trimmed.starts_with("export ");
            let body = if has_export {
                trimmed.strip_prefix("export ").unwrap_or(trimmed).trim()
            } else {
                trimmed
            };
            let Some((raw_k, raw_v)) = body.split_once('=') else {
                out_lines.push(line.to_string());
                continue;
            };
            let key = raw_k.trim();
            let raw_v_trim = raw_v.trim();
            let quote = if raw_v_trim.len() >= 2
                && ((raw_v_trim.starts_with('"') && raw_v_trim.ends_with('"'))
                    || (raw_v_trim.starts_with('\'') && raw_v_trim.ends_with('\'')))
            {
                Some(raw_v_trim.chars().next().unwrap())
            } else {
                None
            };
            let mut val = quote
                .map(|_| raw_v_trim[1..raw_v_trim.len() - 1].to_string())
                .unwrap_or_else(|| raw_v_trim.to_string());

            let mut line_changed = false;
            if key.eq_ignore_ascii_case("DB_DATABASE") {
                if let Some(ndb) = new_db {
                    if old_db.map(|o| val.eq_ignore_ascii_case(o)).unwrap_or(true) && val != ndb {
                        val = ndb.to_string();
                        line_changed = true;
                    }
                } else if val.contains(&src_dir_str) || val.contains(&src_dir_slash) {
                    val = val
                        .replace(&src_dir_str, &dst_dir_str)
                        .replace(&src_dir_slash, &dst_dir_slash);
                    line_changed = true;
                }
            } else if rewrite_urls
                && (key.eq_ignore_ascii_case("APP_URL")
                    || key.eq_ignore_ascii_case("WP_HOME")
                    || key.eq_ignore_ascii_case("WP_SITEURL")
                    || key.eq_ignore_ascii_case("SITE_URL")
                    || key.eq_ignore_ascii_case("NEXT_PUBLIC_SITE_URL")
                    || key.eq_ignore_ascii_case("VITE_APP_URL")
                    || key.eq_ignore_ascii_case("NUXT_PUBLIC_SITE_URL"))
            {
                let mut next = val.clone();
                for (s, d) in pairs {
                    if next.contains(s) {
                        next = next.replace(s, d);
                    }
                }
                if next == val && (val.starts_with("http://") || val.starts_with("https://")) {
                    next = target_base_url.to_string();
                }
                if next != val {
                    val = next;
                    line_changed = true;
                }
            }

            if line_changed {
                changed = true;
                let formatted_val = match quote {
                    Some(q) => format!("{q}{val}{q}"),
                    None if val.contains(' ') => format!("\"{val}\""),
                    None => val,
                };
                if has_export {
                    out_lines.push(format!("export {key}={formatted_val}"));
                } else {
                    out_lines.push(format!("{key}={formatted_val}"));
                }
            } else {
                out_lines.push(line.to_string());
            }
        }
        if changed {
            let mut joined = out_lines.join("\n");
            if content.ends_with('\n') {
                joined.push('\n');
            }
            let _ = fs::write(env_path, joined);
        }
    }

    fn rewrite_clone_wp_config(
        cfg_path: &Path,
        new_db: Option<&str>,
        new_domain: &str,
        target_base_url: &str,
        rewrite_urls: bool,
    ) {
        let Ok(cfg) = fs::read_to_string(cfg_path) else {
            return;
        };
        let mut next_cfg = cfg.clone();
        if let Some(ndb) = new_db {
            next_cfg = crate::wordpress::upsert_wp_config_constant(
                &next_cfg,
                "DB_NAME",
                &format!("'{}'", ndb.replace('\'', "\\'")),
            );
        }
        if rewrite_urls {
            let escaped_url = target_base_url.replace('\'', "\\'");
            let escaped_dom = new_domain.replace('\'', "\\'");
            for (key, val) in [
                ("WP_HOME", format!("'{}'", escaped_url)),
                ("WP_SITEURL", format!("'{}'", escaped_url)),
                ("DOMAIN_CURRENT_SITE", format!("'{}'", escaped_dom)),
                ("WP_CACHE_KEY_SALT", format!("'{}:'", escaped_dom)),
            ] {
                if crate::wordpress::has_wp_config_constant(&next_cfg, key) {
                    next_cfg = crate::wordpress::upsert_wp_config_constant(&next_cfg, key, &val);
                }
            }
        }
        if next_cfg != cfg {
            let _ = fs::write(cfg_path, next_cfg);
        }
    }

    fn rewrite_clone_htaccess(
        doc_root: &Path,
        pairs: &[(String, String)],
        src_domain: &str,
        dst_domain: &str,
    ) {
        let htaccess = doc_root.join(".htaccess");
        let Ok(content) = fs::read_to_string(&htaccess) else {
            return;
        };
        let mut next = content.clone();
        for (s, d) in pairs {
            if next.contains(s) {
                next = next.replace(s, d);
            }
        }
        let escaped_src = src_domain.replace('.', "\\.");
        let escaped_dst = dst_domain.replace('.', "\\.");
        if escaped_src != src_domain && next.contains(&escaped_src) {
            next = next.replace(&escaped_src, &escaped_dst);
        }
        if next != content {
            let _ = fs::write(&htaccess, next);
        }
    }

    fn rewrite_clone_sqlite_wp(
        sqlite_path: &Path,
        target_base_url: &str,
        src_domain: &str,
        dst_domain: &str,
    ) -> Result<usize, String> {
        let tables_res = crate::databases::run_sqlite_query(
            sqlite_path,
            "SELECT name FROM sqlite_master WHERE type='table'",
        )?;
        let tables: Vec<String> = tables_res["rows"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|r| r.as_array()?.first()?.as_str().map(|s| s.to_string()))
            .collect();
        let lower_set: std::collections::HashSet<String> =
            tables.iter().map(|t| t.to_ascii_lowercase()).collect();
        let mut updated = 0usize;
        for t in &tables {
            let low = t.to_ascii_lowercase();
            if let Some(prefix) = low.strip_suffix("options") {
                if lower_set.contains(&format!("{}posts", prefix))
                    && prefix.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                {
                    let real_prefix = &t[..prefix.len()];
                    let esc_url = target_base_url.replace('\'', "''");
                    let esc_src = src_domain.replace('\'', "''");
                    let esc_dst = dst_domain.replace('\'', "''");
                    let opt_sql = format!(
                        "UPDATE \"{real_prefix}options\" SET option_value = '{esc_url}' WHERE option_name IN ('siteurl', 'home')"
                    );
                    if let Ok(r) = crate::databases::run_sqlite_query(sqlite_path, &opt_sql) {
                        updated += r["affected_rows"].as_u64().unwrap_or(0) as usize;
                    }
                    let guid_sql = format!(
                        "UPDATE \"{real_prefix}posts\" SET guid = REPLACE(guid, '{esc_src}', '{esc_dst}'), post_content = REPLACE(post_content, '{esc_src}', '{esc_dst}') WHERE guid LIKE '%{esc_src}%' OR post_content LIKE '%{esc_src}%'"
                    );
                    if let Ok(r) = crate::databases::run_sqlite_query(sqlite_path, &guid_sql) {
                        updated += r["affected_rows"].as_u64().unwrap_or(0) as usize;
                    }
                    break;
                }
            }
        }
        Ok(updated)
    }

    pub fn preview_clone_site(&self, id_or_domain: &str) -> Result<CloneSitePreview, String> {
        let src = self
            .get_site(id_or_domain)
            .ok_or_else(|| "Site not found".to_string())?;
        let src_dir = self.site_dir(&src);
        let files_bytes = if src_dir.is_dir() {
            crate::mariadb::dir_size_bytes(&src_dir)
        } else {
            0
        };

        let wp_sqlite = src_dir.join("wp-content").join("database").join(".ht.sqlite");
        let mariadb_dbs = Self::site_mariadb_db_names(&src_dir);
        let port = self.get_mariadb_port();
        let mariadb_running = port.is_some();

        let (db_type, source_db, db_bytes, suffix) = if !mariadb_dbs.is_empty() {
            let db_name = mariadb_dbs[0].clone();
            let bytes = if let Some(p) = port {
                crate::mariadb::run_mysql_query(
                    p,
                    None,
                    &format!(
                        "SELECT COALESCE(SUM(data_length + index_length), 0) FROM information_schema.TABLES WHERE table_schema='{}'",
                        db_name.replace('\'', "''")
                    ),
                )
                .ok()
                .and_then(|v| v["rows"][0][0].as_str().and_then(|s| s.parse::<u64>().ok()))
                .unwrap_or(0)
            } else {
                0
            };
            let is_wp = crate::wordpress::read_wp_mysql_db_name(&src_dir).is_some();
            (
                Some("mariadb".to_string()),
                Some(db_name),
                bytes,
                if is_wp { "wp" } else { "db" },
            )
        } else if wp_sqlite.is_file() {
            (
                Some("sqlite".to_string()),
                Some(format!("{} (SQLite)", src.domain)),
                fs::metadata(&wp_sqlite).map(|m| m.len()).unwrap_or(0),
                "wp",
            )
        } else {
            (None, None, 0, "db")
        };

        let suggested_domain = format!("clone-{}", src.domain);
        let suggested_db_name = if db_type.as_deref() == Some("mariadb") {
            let existing = port
                .and_then(|p| crate::mariadb::list_user_databases(p).ok())
                .unwrap_or_default();
            Self::pick_unique_mariadb_name(&suggested_domain, suffix, None, &existing).ok()
        } else {
            None
        };

        let default_base = self.get_default_sites_dir();
        let available_disk_bytes = crate::mariadb::available_disk_bytes(&default_base);

        Ok(CloneSitePreview {
            source_domain: src.domain,
            files_bytes,
            db_type,
            source_db,
            db_bytes,
            mariadb_running,
            available_disk_bytes,
            suggested_domain,
            suggested_db_name,
        })
    }

    pub fn clone_site(&self, id_or_domain: &str, new_domain: &str) -> Result<LocalSite, String> {
        let res = self.clone_site_with_options(
            id_or_domain,
            CloneSiteOptions {
                domain: new_domain.to_string(),
                db_mode: "clone".to_string(),
                rewrite_urls: true,
                skip_caches: false,
                custom_db_name: None,
            },
        )?;
        Ok(res.site)
    }

    pub fn clone_site_with_options(
        &self,
        id_or_domain: &str,
        opts: CloneSiteOptions,
    ) -> Result<CloneSiteResult, String> {
        let src = self
            .get_site(id_or_domain)
            .ok_or_else(|| "Site not found".to_string())?;
        let src_dir = self.site_dir(&src);
        if !src_dir.is_dir() {
            return Err(format!("Source site directory '{}' does not exist", src_dir.display()));
        }

        let db_mode = match opts.db_mode.trim().to_ascii_lowercase().as_str() {
            "fresh" => "fresh".to_string(),
            "none" | "files_only" => "none".to_string(),
            _ => "clone".to_string(),
        };

        let mariadb_dbs = Self::site_mariadb_db_names(&src_dir);
        let primary_src_db = mariadb_dbs.first().cloned();
        let is_wp = src_dir.join("wp-config.php").is_file();
        let wp_sqlite_rel = Path::new("wp-content").join("database").join(".ht.sqlite");
        let has_wp_sqlite = src_dir.join(&wp_sqlite_rel).is_file();

        // Check disk space before creating anything
        let default_base = self.get_default_sites_dir();
        let src_files_bytes = crate::mariadb::dir_size_bytes(&src_dir);
        let mut src_db_bytes = 0u64;
        let port_opt = self.get_mariadb_port();

        if let Some(ref src_db) = primary_src_db {
            if db_mode == "clone" {
                let port = port_opt.ok_or_else(|| {
                    format!(
                        "Cannot clone database '{}': local MariaDB is not running. Start MariaDB or choose 'Files Only' mode.",
                        src_db
                    )
                })?;
                src_db_bytes = crate::mariadb::run_mysql_query(
                    port,
                    None,
                    &format!(
                        "SELECT COALESCE(SUM(data_length + index_length), 0) FROM information_schema.TABLES WHERE table_schema='{}'",
                        src_db.replace('\'', "''")
                    ),
                )
                .ok()
                .and_then(|v| v["rows"][0][0].as_str().and_then(|s| s.parse::<u64>().ok()))
                .unwrap_or(0);
            } else if db_mode == "fresh" && port_opt.is_none() {
                return Err("Cannot create fresh isolated database: local MariaDB is not running.".to_string());
            }
        }

        if let Some(avail) = crate::mariadb::available_disk_bytes(&default_base) {
            let needed = src_files_bytes
                .saturating_add(src_db_bytes.saturating_mul(2))
                .saturating_add(32 * 1024 * 1024);
            if avail < needed {
                return Err(format!(
                    "Insufficient disk space in '{}': {:.1} MB available, ~{:.1} MB needed to safely clone files and isolate the database.",
                    default_base.display(),
                    avail as f64 / (1024.0 * 1024.0),
                    needed as f64 / (1024.0 * 1024.0),
                ));
            }
        }

        let cloned_proxy_port = if src.runtime == "proxy" {
            src.proxy_port
        } else {
            None
        };
        let cloned = self.create_site_with_options(
            &opts.domain,
            Some(&src.runtime),
            Some(&src.php_version),
            None,
            src.app_command.as_deref(),
            cloned_proxy_port,
        )?;
        let dst_dir = self.site_dir(&cloned);
        if let Some(preset) = src.php_preset.as_deref() {
            self.update_site_preset(&cloned.id, preset);
        }

        let rollback_site = |created_db: Option<&str>, err_msg: String| -> String {
            if let (Some(db), Some(p)) = (created_db, port_opt) {
                let _ = crate::mariadb::drop_database(p, db);
            }
            let _ = self.delete_site(&cloned.id);
            err_msg
        };

        let (files_copied, bytes_copied) =
            match crate::files::copy_dir_filtered(&src_dir, &dst_dir, opts.skip_caches) {
                Ok(counts) => counts,
                Err(e) => return Err(rollback_site(None, format!("Failed copying site files: {e}"))),
            };

        let scheme = if cloned.ssl_enabled { "https" } else { "http" };
        let target_base_url = format!("{}://{}", scheme, cloned.domain);
        let pairs = crate::live_sync::build_clone_domain_pairs(
            &src.domain,
            src.ssl_enabled,
            &cloned.domain,
            cloned.ssl_enabled,
        );

        let mut target_db: Option<String> = None;
        let mut db_type: Option<String> = None;
        let mut urls_rewritten = 0usize;
        let mut warnings: Vec<String> = Vec::new();

        if let Some(ref src_db) = primary_src_db {
            db_type = Some("mariadb".to_string());
            if db_mode == "clone" || db_mode == "fresh" {
                let port = match port_opt {
                    Some(p) => p,
                    None => {
                        return Err(rollback_site(
                            None,
                            "Local MariaDB became unavailable during clone.".to_string(),
                        ))
                    }
                };
                let existing = crate::mariadb::list_user_databases(port).unwrap_or_default();
                let suffix = if is_wp { "wp" } else { "db" };
                let candidate = match Self::pick_unique_mariadb_name(
                    &cloned.domain,
                    suffix,
                    opts.custom_db_name.as_deref(),
                    &existing,
                ) {
                    Ok(c) => c,
                    Err(e) => return Err(rollback_site(None, e)),
                };

                if db_mode == "clone" {
                    let src_exists = existing.iter().any(|d| d.eq_ignore_ascii_case(src_db));
                    if !src_exists {
                        return Err(rollback_site(
                            None,
                            format!(
                                "Configured source database '{}' was not found in local MariaDB. Aborted so clone does not reference a missing or shared DB.",
                                src_db
                            ),
                        ));
                    }

                    // Keep temporary SQL dumps inside <default_sites_dir>\.dockpanel-db\.clone-tmp so C: doesn't fill up
                    let tmp_root = default_base.join(".dockpanel-db").join(".clone-tmp");
                    let _ = fs::create_dir_all(&tmp_root);
                    let run_id = uuid::Uuid::new_v4();
                    let raw_dump = tmp_root.join(format!("clone_{}_raw.sql", run_id));
                    let rewritten_dump = tmp_root.join(format!("clone_{}_rewritten.sql", run_id));

                    let clone_db_res: Result<usize, String> = (|| {
                        crate::mariadb::export_mysql_dump(port, src_db, &raw_dump)?;
                        let import_path = if opts.rewrite_urls && !pairs.is_empty() {
                            let total_bytes = fs::metadata(&raw_dump).map(|m| m.len()).unwrap_or(0);
                            let r_file = fs::File::open(&raw_dump).map_err(|e| e.to_string())?;
                            let w_file = fs::File::create(&rewritten_dump).map_err(|e| e.to_string())?;
                            let reader = std::io::BufReader::with_capacity(256 * 1024, r_file);
                            let writer = std::io::BufWriter::with_capacity(256 * 1024, w_file);
                            let count = crate::live_sync::rewrite_domains_pairs_stream(
                                reader,
                                writer,
                                total_bytes,
                                &pairs,
                                |_, _, _| {},
                            )
                            .map_err(|e| format!("Failed rewriting SQL domains: {e}"))?;
                            urls_rewritten += count;
                            &rewritten_dump
                        } else {
                            &raw_dump
                        };

                        crate::mariadb::create_database(port, &candidate)?;
                        if let Err(e) = crate::mariadb::import_mysql_dump_with_compat(
                            port,
                            &candidate,
                            import_path,
                            Some(-1),
                            true,
                            |_, _, _| {},
                        ) {
                            let _ = crate::mariadb::drop_database(port, &candidate);
                            return Err(format!("Database import failed: {:?}", e));
                        }

                        // Explicitly update WordPress siteurl/home in case scheme/port or serialized edge cases differed
                        if opts.rewrite_urls {
                            if let Some(prefix) = Self::detect_wp_prefix_in_mariadb(port, &candidate) {
                                let esc_url = target_base_url.replace('\'', "''");
                                let upd = format!(
                                    "UPDATE `{prefix}options` SET option_value='{esc_url}' WHERE option_name IN ('siteurl', 'home')"
                                );
                                if crate::mariadb::run_mysql_query(port, Some(&candidate), &upd).is_ok() {
                                    urls_rewritten += 2;
                                }
                            }
                        }
                        Ok(urls_rewritten)
                    })();

                    let _ = fs::remove_file(&raw_dump);
                    let _ = fs::remove_file(&rewritten_dump);
                    let _ = fs::remove_dir(&tmp_root);

                    if let Err(e) = clone_db_res {
                        return Err(rollback_site(Some(&candidate), e));
                    }
                } else {
                    // Fresh empty isolated DB
                    if let Err(e) = crate::mariadb::create_database(port, &candidate) {
                        return Err(rollback_site(None, e));
                    }
                }

                Self::rewrite_clone_wp_config(
                    &dst_dir.join("wp-config.php"),
                    Some(&candidate),
                    &cloned.domain,
                    &target_base_url,
                    opts.rewrite_urls,
                );
                Self::rewrite_clone_env_file(
                    &dst_dir.join(".env"),
                    Some(src_db),
                    Some(&candidate),
                    &src_dir,
                    &dst_dir,
                    &pairs,
                    &target_base_url,
                    opts.rewrite_urls,
                );
                target_db = Some(candidate);
            } else {
                // Files only: keep source config intact, protect source DB via delete_site guard
                warnings.push(format!(
                    "Files-only clone keeps referencing parent database '{}'. Deleting this clone will never drop '{}'.",
                    src_db, src_db
                ));
            }
        } else if has_wp_sqlite {
            db_type = Some("sqlite".to_string());
            let dst_sqlite = dst_dir.join(&wp_sqlite_rel);
            if db_mode == "fresh" {
                let _ = fs::remove_file(&dst_sqlite);
                target_db = Some(format!("{} (fresh SQLite)", cloned.domain));
            } else {
                target_db = Some(format!("{} (SQLite)", cloned.domain));
                if opts.rewrite_urls && dst_sqlite.is_file() {
                    match Self::rewrite_clone_sqlite_wp(
                        &dst_sqlite,
                        &target_base_url,
                        &src.domain,
                        &cloned.domain,
                    ) {
                        Ok(n) => urls_rewritten += n,
                        Err(e) => warnings.push(format!("SQLite URL rewrite skipped: {e}")),
                    }
                }
            }
            Self::rewrite_clone_wp_config(
                &dst_dir.join("wp-config.php"),
                None,
                &cloned.domain,
                &target_base_url,
                opts.rewrite_urls,
            );
            Self::rewrite_clone_env_file(
                &dst_dir.join(".env"),
                None,
                None,
                &src_dir,
                &dst_dir,
                &pairs,
                &target_base_url,
                opts.rewrite_urls,
            );
        } else {
            // Static / generic PHP / Node / Laravel .env (e.g. external DB or standalone SQLite)
            let env_vars = Self::load_site_env_vars(&dst_dir);
            let sqlite_env_path = env_vars
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("DB_DATABASE"))
                .map(|(_, v)| v.trim().to_string())
                .filter(|v| !v.is_empty());
            let mut new_sqlite_path: Option<String> = None;
            if let Some(ref db_val) = sqlite_env_path {
                let p = Path::new(db_val);
                let db_dir = crate::databases::databases_dir_for(&default_base);
                if p.is_file() && p.starts_with(&db_dir) {
                    db_type = Some("sqlite".to_string());
                    let stem = Self::sanitize_clone_db_name(&cloned.domain, "db");
                    let mut cand = db_dir.join(format!("{}.sqlite", stem));
                    let mut idx = 2usize;
                    while cand.exists() {
                        cand = db_dir.join(format!("{}_{}.sqlite", stem, idx));
                        idx += 1;
                    }
                    if db_mode == "clone" {
                        if let Err(e) = fs::copy(p, &cand) {
                            return Err(rollback_site(None, format!("Failed cloning SQLite database: {e}")));
                        }
                        target_db = cand.file_name().map(|n| n.to_string_lossy().to_string());
                        new_sqlite_path = Some(cand.to_string_lossy().to_string());
                    } else if db_mode == "fresh" {
                        let _ = fs::write(&cand, b"");
                        target_db = cand.file_name().map(|n| n.to_string_lossy().to_string());
                        new_sqlite_path = Some(cand.to_string_lossy().to_string());
                    }
                }
            }
            Self::rewrite_clone_env_file(
                &dst_dir.join(".env"),
                sqlite_env_path.as_deref(),
                new_sqlite_path.as_deref(),
                &src_dir,
                &dst_dir,
                &pairs,
                &target_base_url,
                opts.rewrite_urls,
            );
        }

        if opts.rewrite_urls && !pairs.is_empty() {
            Self::rewrite_clone_htaccess(&dst_dir, &pairs, &src.domain, &cloned.domain);
        }

        let started = self.start_site(&cloned.id)?;
        Ok(CloneSiteResult {
            site: started,
            clone_summary: CloneSiteSummary {
                files_copied,
                bytes_copied,
                db_mode,
                db_type,
                source_db: primary_src_db.or_else(|| {
                    if has_wp_sqlite {
                        Some(format!("{} (SQLite)", src.domain))
                    } else {
                        None
                    }
                }),
                target_db,
                urls_rewritten,
                warnings,
            },
        })
    }

    pub fn update_site_limits(
        &self,
        id_or_domain: &str,
        max_upload_mb: Option<i32>,
        php_memory_mb: Option<i32>,
        php_max_workers: Option<i32>,
    ) -> Result<LocalSite, String> {
        let clean = id_or_domain.trim().to_lowercase();
        let site = {
            let mut data = self.data.lock().map_err(|_| "State lock failed".to_string())?;
            if let Some(s) = data.sites.iter_mut().find(|s| s.id == id_or_domain || s.domain.to_lowercase() == clean) {
                if let Some(v) = max_upload_mb {
                    s.max_upload_mb = v.clamp(1, 10240);
                }
                if let Some(v) = php_memory_mb {
                    s.php_memory_mb = v.clamp(32, 4096);
                }
                if let Some(v) = php_max_workers {
                    s.php_max_workers = v.clamp(1, 8);
                }
                s.clone()
            } else {
                return Err("Site not found".to_string());
            }
        };
        self.save_data();
        if site.status.eq_ignore_ascii_case("active") && site.runtime == "php" {
            self.stop_domain_workers(&site.domain);
            self.spawn_site_worker(&site);
        }
        self.invalidate_health_summary_cache(&site.id);
        Ok(site)
    }

    pub fn dir_size_bytes(dir: &Path) -> u64 {
        let mut total = 0u64;
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                if let Ok(meta) = entry.metadata() {
                    if meta.is_dir() {
                        total += Self::dir_size_bytes(&entry.path());
                    } else {
                        total += meta.len();
                    }
                }
            }
        }
        total
    }

    pub fn get_site_worker_port(&self, domain: &str) -> Option<u16> {
        let clean = domain.trim().to_lowercase();
        let ports = self.worker_ports.lock().unwrap_or_else(|e| e.into_inner());
        let list = ports.get(&clean)?;
        if list.is_empty() {
            None
        } else if list.len() == 1 {
            Some(list[0])
        } else {
            let idx = self
                .worker_rr_cursor
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Some(list[idx % list.len()])
        }
    }

    pub fn get_site_worker_ports(&self, domain: &str) -> Vec<u16> {
        let clean = domain.trim().to_lowercase();
        self.worker_ports
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&clean)
            .cloned()
            .unwrap_or_default()
    }

    pub fn set_site_worker_port(&self, domain: &str, port: u16) {
        self.set_site_worker_ports(domain, vec![port]);
    }

    pub fn set_site_worker_ports(&self, domain: &str, ports: Vec<u16>) {
        let clean = domain.trim().to_lowercase();
        if ports.is_empty() {
            self.worker_ports.lock().unwrap_or_else(|e| e.into_inner()).remove(&clean);
        } else {
            self.worker_ports.lock().unwrap_or_else(|e| e.into_inner()).insert(clean, ports);
        }
    }

    pub fn remove_site_worker_port(&self, domain: &str) {
        let clean = domain.trim().to_lowercase();
        self.worker_ports.lock().unwrap_or_else(|e| e.into_inner()).remove(&clean);
    }

    pub fn stop_domain_workers(&self, domain: &str) {
        let clean = domain.trim().to_lowercase();
        let children = self
            .worker_processes
            .lock()
            .ok()
            .and_then(|mut procs| procs.remove(&clean))
            .unwrap_or_default();
        self.remove_site_worker_port(&clean);
        self.invalidate_health_summary_cache(&clean);
        for mut child in children {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    pub fn restart_sites_for_php_version(&self, version: &str) {
        let target = version.trim();
        let matching: Vec<LocalSite> = self
            .list_sites()
            .into_iter()
            .filter(|s| {
                s.runtime == "php"
                    && s.status.eq_ignore_ascii_case("active")
                    && s.php_version.trim() == target
            })
            .collect();
        for site in matching {
            self.stop_domain_workers(&site.domain);
            self.spawn_site_worker(&site);
        }
    }

    pub fn create_site(&self, domain: &str, php_version: Option<&str>) -> Result<LocalSite, String> {
        self.create_site_with_root(domain, php_version, None)
    }

    pub fn create_site_with_root(
        &self,
        domain: &str,
        php_version: Option<&str>,
        custom_root: Option<&str>,
    ) -> Result<LocalSite, String> {
        self.create_site_with_options(domain, Some("php"), php_version, custom_root, None, None)
    }

    pub fn create_site_with_options(
        &self,
        domain: &str,
        runtime: Option<&str>,
        php_version: Option<&str>,
        custom_root: Option<&str>,
        app_command: Option<&str>,
        proxy_port: Option<u16>,
    ) -> Result<LocalSite, String> {
        let validated = crate::hosts_manager::validate_domain(domain)?;
        let clean_domain = validated.to_lowercase();
        {
            let data = self.data.lock().unwrap_or_else(|e| e.into_inner());
            if data
                .sites
                .iter()
                .any(|s| s.domain.eq_ignore_ascii_case(&clean_domain))
            {
                return Err(format!("Domain '{}' already exists", clean_domain));
            }
        }
        let id = uuid::Uuid::new_v4().to_string();

        let runtime_str = match runtime.map(str::trim).filter(|s| !s.is_empty()) {
            Some("static") => "static".to_string(),
            Some("node") => "node".to_string(),
            Some("proxy") => "proxy".to_string(),
            _ => "php".to_string(),
        };

        let effective_app_cmd = if runtime_str == "node" {
            let cmd = app_command
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("npm start")
                .to_string();
            validate_node_app_command(&cmd)?;
            Some(cmd)
        } else {
            None
        };

        let base_dir = self.get_default_sites_dir();
        let site_dir = if let Some(raw_root) = custom_root.map(str::trim).filter(|s| !s.is_empty()) {
            validate_custom_site_root(raw_root)?
        } else {
            let d = base_dir.join(&clean_domain);
            if d.parent() != Some(base_dir.as_path()) {
                return Err("Invalid domain path".to_string());
            }
            d
        };
        fs::create_dir_all(&site_dir)
            .map_err(|e| format!("Failed creating site directory '{}': {}", site_dir.display(), e))?;

        if runtime_str == "node" {
            let pkg_json = site_dir.join("package.json");
            let server_js = site_dir.join("server.js");
            let index_js = site_dir.join("index.js");
            let app_js = site_dir.join("app.js");
            if !pkg_json.exists() && !server_js.exists() && !index_js.exists() && !app_js.exists() {
                let pkg_name: String = clean_domain
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' })
                    .collect();
                let pkg_content = format!(
                    "{{\n  \"name\": \"{pkg_name}\",\n  \"version\": \"1.0.0\",\n  \"private\": true,\n  \"scripts\": {{\n    \"start\": \"node server.js\"\n  }}\n}}\n"
                );
                let _ = fs::write(&pkg_json, pkg_content);
                let server_content = format!(
                    r#"const http = require('http');

const port = Number(process.env.PORT) || 3000;
const server = http.createServer((req, res) => {{
  res.writeHead(200, {{ 'Content-Type': 'text/html; charset=utf-8' }});
  res.end(`<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="UTF-8">
  <title>{domain} - DockPanel Desktop</title>
  <style>
    body {{ font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; background: #0f172a; color: #f8fafc; display: flex; align-items: center; justify-content: center; height: 100vh; margin: 0; }}
    .card {{ background: #1e293b; padding: 2.5rem; border-radius: 1rem; border: 1px solid #334155; text-align: center; max-width: 520px; box-shadow: 0 10px 25px rgba(0,0,0,0.5); }}
    h1 {{ color: #38bdf8; margin-top: 0; }}
    p {{ color: #94a3b8; font-size: 1.05rem; line-height: 1.6; }}
    .badge {{ background: #059669; color: white; padding: 0.35rem 0.75rem; border-radius: 9999px; font-size: 0.875rem; font-weight: 600; display: inline-block; margin-top: 1rem; }}
  </style>
</head>
<body>
  <div class="card">
    <h1>{domain}</h1>
    <p>Your local Node.js app is running natively via <strong>DockPanel Desktop</strong> (Node ${{process.version}} on port ${{port}}).</p>
    <span class="badge">Node.js Runtime Active</span>
  </div>
</body>
</html>`);
}});

server.listen(port, '127.0.0.1', () => {{
  console.log(`Server listening on http://127.0.0.1:${{port}}`);
}});
"#,
                    domain = clean_domain
                );
                let _ = fs::write(&server_js, server_content);
            }
        } else {
            // Write starter index.html only if folder doesn't already have index.html or index.php
            let index_file = site_dir.join("index.html");
            let index_php = site_dir.join("index.php");
            if !index_file.exists() && !index_php.exists() {
                let html = format!(
                    r#"<!DOCTYPE html>
<html lang="en">
<head>
    <meta charset="UTF-8">
    <title>{domain} - DockPanel Desktop</title>
    <style>
        body {{ font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; background: #0f172a; color: #f8fafc; display: flex; align-items: center; justify-content: center; height: 100vh; margin: 0; }}
        .card {{ background: #1e293b; padding: 2.5rem; border-radius: 1rem; border: 1px solid #334155; text-align: center; max-width: 500px; box-shadow: 0 10px 25px rgba(0,0,0,0.5); }}
        h1 {{ color: #38bdf8; margin-top: 0; }}
        p {{ color: #94a3b8; font-size: 1.1rem; line-height: 1.6; }}
        .badge {{ background: #0284c7; color: white; padding: 0.35rem 0.75rem; border-radius: 9999px; font-size: 0.875rem; font-weight: 600; display: inline-block; margin-top: 1rem; }}
    </style>
</head>
<body>
    <div class="card">
        <h1>{domain}</h1>
        <p>Your local site is running natively on Windows via <strong>DockPanel Desktop</strong>.</p>
        <span class="badge">Local Development Active</span>
    </div>
</body>
</html>"#,
                    domain = clean_domain
                );
                let _ = fs::write(index_file, html);
            }
        }

        let now = chrono::Utc::now().to_rfc3339();
        let site = LocalSite {
            id,
            domain: clean_domain.clone(),
            runtime: runtime_str,
            php_version: php_version.unwrap_or("8.3").to_string(),
            document_root: site_dir.to_string_lossy().to_string(),
            status: "active".to_string(),
            created_at: now.clone(),
            updated_at: now,
            ssl_enabled: true,
            php_preset: None,
            enabled: true,
            max_upload_mb: 64,
            php_memory_mb: 256,
            php_max_workers: 4,
            app_command: effective_app_cmd,
            proxy_port,
            aliases: Vec::new(),
            redirects: Vec::new(),
            xdebug_mode: default_xdebug_mode(),
            xdebug_port: default_xdebug_port(),
            background_processes: Vec::new(),
            local_cron_enabled: false,
            staging_safe_mode: false,
            multisite_mode: None,
            backup_schedule: default_backup_schedule(),
            last_scheduled_backup_at: None,
        };

        {
            let mut data = self.data.lock().unwrap_or_else(|e| e.into_inner());
            if data
                .sites
                .iter()
                .any(|s| s.domain.eq_ignore_ascii_case(&clean_domain))
            {
                return Err(format!("Domain '{}' already exists", clean_domain));
            }
            data.sites.push(site.clone());
        }
        self.save_data();
        self.invalidate_metrics_overview_cache();

        // Provision local mkcert TLS certificate + register in Windows hosts (best-effort)
        #[cfg(not(test))]
        {
            let _ = self.ensure_site_ssl(&clean_domain);
        }
        let _ = crate::hosts_manager::sync_domain_to_hosts(&clean_domain);

        Ok(site)
    }

    pub fn delete_site(&self, id: &str) -> bool {
        let removed = {
            let mut data = self.data.lock().unwrap_or_else(|e| e.into_inner());
            let pos = data.sites.iter().position(|s| s.id == id || s.domain == id);
            pos.map(|idx| data.sites.remove(idx))
        };

        if let Some(site) = removed {
            let clean = site.domain.trim().to_lowercase();
            let doc_root = self.site_dir(&site);
            self.stop_domain_workers(&clean);
            self.save_data();
            let _ = crate::hosts_manager::remove_domain_from_hosts(&site.domain);
            for alias in &site.aliases {
                let _ = crate::hosts_manager::remove_domain_from_hosts(alias);
            }

            // Clean up any per-site MariaDB databases only if no remaining site still references them
            let site_dbs = Self::site_mariadb_db_names(&doc_root);
            if !site_dbs.is_empty() {
                if let Some(port) = self.get_mariadb_port() {
                    for db_name in site_dbs {
                        if !self.is_mariadb_db_used_by_any_site(&db_name) {
                            let _ = crate::mariadb::drop_database(port, &db_name);
                        }
                    }
                }
            }

            // Delete local site directory and all files to free disk space
            let default_base = self.get_default_sites_dir();
            let safe_to_remove = doc_root.exists()
                && doc_root.parent().is_some()
                && doc_root != self.sites_dir
                && doc_root != default_base
                && doc_root != self.config_dir;
            if safe_to_remove {
                for _ in 0..5 {
                    if fs::remove_dir_all(&doc_root).is_ok() || !doc_root.exists() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(120));
                }
            }

            let cert_dir = self.certs_dir().join(&clean);
            if cert_dir.is_dir() {
                let _ = fs::remove_dir_all(cert_dir);
            }
            let sec_file = self.site_security_path(&clean);
            if sec_file.is_file() {
                let _ = fs::remove_file(sec_file);
            }
            self.prune_site_runtime_maps(&clean);
            self.invalidate_metrics_overview_cache();
            self.invalidate_health_summary_cache(&site.id);
            true
        } else {
            false
        }
    }

    fn prune_site_runtime_maps(&self, clean_domain: &str) {
        self.site_stats
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(clean_domain);
        self.site_last_activity
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(clean_domain);
        self.wake_locks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(clean_domain);
        self.site_security_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(clean_domain);
    }

    /// Unregisters a site from DockPanel (stops workers, removes hosts entry & certs)
    /// WITHOUT removing any website files or directories from disk. Used when rolling
    /// back a failed existing-folder import so it returns to discoverable folders cleanly.
    pub fn unregister_site_keep_files(&self, id: &str) -> bool {
        let removed = {
            let mut data = self.data.lock().unwrap_or_else(|e| e.into_inner());
            let pos = data.sites.iter().position(|s| s.id == id || s.domain == id);
            pos.map(|idx| data.sites.remove(idx))
        };

        if let Some(site) = removed {
            let clean = site.domain.trim().to_lowercase();
            self.stop_domain_workers(&clean);
            self.save_data();
            let _ = crate::hosts_manager::remove_domain_from_hosts(&site.domain);
            for alias in &site.aliases {
                let _ = crate::hosts_manager::remove_domain_from_hosts(alias);
            }
            let cert_dir = self.certs_dir().join(&clean);
            if cert_dir.is_dir() {
                let _ = fs::remove_dir_all(cert_dir);
            }
            let sec_file = self.site_security_path(&clean);
            if sec_file.is_file() {
                let _ = fs::remove_file(sec_file);
            }
            self.prune_site_runtime_maps(&clean);
            self.invalidate_metrics_overview_cache();
            self.invalidate_health_summary_cache(&site.id);
            true
        } else {
            false
        }
    }

    /// Registers a directory that was explicitly scanned or picked by the user in the UI
    /// so database dumps selected from that directory can be imported cleanly without re-upload.
    pub fn approve_db_scan_dir(&self, dir: &Path) {
        if !dir.is_dir() {
            return;
        }
        let canon = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        if let Ok(mut guard) = self.approved_db_scan_dirs.lock() {
            if !guard.iter().any(|existing| existing == &canon) {
                if guard.len() >= 32 {
                    guard.remove(0);
                }
                guard.push(canon);
            }
        }
    }

    /// Checks whether a canonicalized local database file path resides inside the site directory,
    /// the Default Websites Directory, or an explicitly approved scanned directory.
    pub fn is_approved_db_path(&self, site: &LocalSite, canonical_file: &Path) -> bool {
        if let Ok(site_canon) = fs::canonicalize(self.site_dir(site)) {
            if canonical_file.starts_with(&site_canon) {
                return true;
            }
        }
        if let Ok(root_canon) = fs::canonicalize(self.get_default_sites_dir()) {
            if canonical_file.starts_with(&root_canon) {
                return true;
            }
        }
        if let Ok(guard) = self.approved_db_scan_dirs.lock() {
            if guard.iter().any(|dir| canonical_file.starts_with(dir)) {
                return true;
            }
        }
        false
    }

    pub fn load_site_env_vars(doc_root: &Path) -> Vec<(String, String)> {
        let env_path = doc_root.join(".env");
        let Ok(content) = fs::read_to_string(env_path) else {
            return Vec::new();
        };
        let mut vars = Vec::new();
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let stripped = trimmed.strip_prefix("export ").unwrap_or(trimmed).trim();
            if let Some((k, v)) = stripped.split_once('=') {
                let key = k.trim();
                if key.is_empty() {
                    continue;
                }
                let mut val = v.trim();
                if val.len() >= 2
                    && ((val.starts_with('"') && val.ends_with('"'))
                        || (val.starts_with('\'') && val.ends_with('\'')))
                {
                    val = &val[1..val.len() - 1];
                }
                vars.push((key.to_string(), val.to_string()));
            }
        }
        vars
    }

    pub fn spawn_php_worker(
        &self,
        domain: &str,
        doc_root: &str,
        php_version: Option<&str>,
    ) -> Option<u16> {
        let clean = domain.trim().to_lowercase();
        let (memory_mb, upload_mb, worker_count) = self
            .get_site(&clean)
            .map(|s| {
                (
                    s.php_memory_mb.clamp(32, 4096),
                    s.max_upload_mb.clamp(1, 10240),
                    s.php_max_workers.clamp(1, 8) as usize,
                )
            })
            .unwrap_or((256, 64, 4));

        // Reuse existing pool if all expected workers are still alive.
        {
            let mut procs = self.worker_processes.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(children) = procs.get_mut(&clean) {
                let all_alive = !children.is_empty()
                    && children.len() == worker_count
                    && children
                        .iter_mut()
                        .all(|child| matches!(child.try_wait(), Ok(None)));
                if all_alive {
                    if let Some(port) = self.get_site_worker_port(&clean) {
                        return Some(port);
                    }
                }
            }
        }

        self.stop_domain_workers(&clean);

        let php_exe = find_php_binary(php_version)?;

        #[cfg(windows)]
        use std::os::windows::process::CommandExt;
        #[cfg(windows)]
        const CREATE_NO_WINDOW: u32 = 0x08000000;

        let logs_dir = self.config_dir.join("logs");
        let _ = fs::create_dir_all(&logs_dir);

        let php_error_log = self.php_error_log_path(&clean);
        let error_log_arg = format!("error_log={}", php_error_log.to_string_lossy());
        let memory_arg = format!("memory_limit={}M", memory_mb);
        let upload_arg = format!("upload_max_filesize={}M", upload_mb);
        let post_max_arg = format!("post_max_size={}M", upload_mb.saturating_add(2));
        let shim_path = self.ensure_php_proxy_shim();
        let router_script_path = self.ensure_php_router_script();
        let smtp_port = self.mail_catcher.smtp_port();
        let worker_log_path = self.php_worker_log_path(&clean);
        let env_vars = Self::load_site_env_vars(Path::new(doc_root));
        let effective_doc_root = self
            .get_site(&clean)
            .map(|s| self.effective_php_doc_root(&s))
            .unwrap_or_else(|| PathBuf::from(doc_root));
        let effective_doc_root_str = effective_doc_root.to_string_lossy().to_string();

        let (xdebug_mode, xdebug_port) = self
            .get_site(&clean)
            .map(|s| (s.xdebug_mode, s.xdebug_port))
            .unwrap_or_else(|| ("off".to_string(), crate::xdebug::DEFAULT_XDEBUG_PORT));
        let xdebug_args = crate::xdebug::build_xdebug_php_args(
            &php_exe,
            &xdebug_mode,
            xdebug_port,
            &crate::xdebug::xdebug_profiles_dir(&self.config_dir),
        );

        let mut spawned_children = Vec::with_capacity(worker_count);
        let mut spawned_ports = Vec::with_capacity(worker_count);

        for _ in 0..worker_count {
            let Some(worker_port) = find_available_loopback_port() else {
                continue;
            };
            let mut cmd = std::process::Command::new(&php_exe);
            cmd.args([
                "-d",
                "log_errors=On",
                "-d",
                &error_log_arg,
                "-d",
                &memory_arg,
                "-d",
                &upload_arg,
                "-d",
                &post_max_arg,
                "-d",
                "max_execution_time=120",
            ]);
            if !xdebug_args.is_empty() {
                cmd.args(&xdebug_args);
            }
            if let Some(ref sp) = shim_path {
                cmd.args([
                    "-d",
                    &format!("auto_prepend_file={}", sp.to_string_lossy()),
                ]);
            }
            if let Some(port) = smtp_port {
                let from_addr = format!("wordpress@{}", clean);
                cmd.args([
                    "-d",
                    "SMTP=127.0.0.1",
                    "-d",
                    &format!("smtp_port={}", port),
                    "-d",
                    &format!("sendmail_from={}", from_addr),
                    "-d",
                    "sendmail_path=",
                ]);
            }
            for (k, v) in &env_vars {
                cmd.env(k, v);
            }
            if let Some(rport) = crate::redis_service::get_redis_port(self) {
                cmd.env("REDIS_HOST", "127.0.0.1")
                    .env("REDIS_PORT", rport.to_string());
            }
            let (stdout_cfg, stderr_cfg) =
                match open_log_file_append(&worker_log_path, 2 * 1024 * 1024) {
                    Some(f) => {
                        let err_f = f.try_clone().ok();
                        (
                            std::process::Stdio::from(f),
                            err_f
                                .map(std::process::Stdio::from)
                                .unwrap_or_else(std::process::Stdio::null),
                        )
                    }
                    None => (std::process::Stdio::null(), std::process::Stdio::null()),
                };
            cmd.args([
                "-S",
                &format!("127.0.0.1:{}", worker_port),
                "-t",
                &effective_doc_root_str,
            ]);
            if let Some(ref rp) = router_script_path {
                cmd.arg(rp);
            }
            if effective_doc_root.is_dir() {
                cmd.current_dir(&effective_doc_root);
            }
            cmd.stdout(stdout_cfg)
                .stderr(stderr_cfg);

            #[cfg(windows)]
            cmd.creation_flags(CREATE_NO_WINDOW);

            match cmd.spawn() {
                Ok(child) => {
                    #[cfg(windows)]
                    assign_child_to_job(&self.worker_job, &child);
                    spawned_children.push(child);
                    spawned_ports.push(worker_port);
                }
                Err(e) => {
                    crate::logging::error("php-worker", &format!("Failed to spawn PHP worker for {}: {}", clean, e));
                }
            }
        }

        if spawned_ports.is_empty() {
            return None;
        }
        let first_port = spawned_ports[0];
        self.worker_processes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(clean.clone(), spawned_children);
        self.set_site_worker_ports(&clean, spawned_ports);
        self.touch_site_activity(&clean);
        Some(first_port)
    }

    pub fn app_log_path(&self, domain: &str) -> PathBuf {
        let clean = domain.trim().to_lowercase();
        self.config_dir.join("logs").join(format!("{}.app.log", clean))
    }

    pub fn php_error_log_path(&self, domain: &str) -> PathBuf {
        let clean = domain.trim().to_lowercase();
        self.config_dir.join("logs").join(format!("{}.php_errors.log", clean))
    }

    pub fn php_worker_log_path(&self, domain: &str) -> PathBuf {
        let clean = domain.trim().to_lowercase();
        self.config_dir.join("logs").join(format!("{}.php_worker.log", clean))
    }

    pub fn access_log_path(&self, domain: &str) -> PathBuf {
        let clean = domain.trim().to_lowercase();
        self.config_dir.join("logs").join(format!("{}.access.log", clean))
    }

    pub fn append_site_access_log(&self, domain: &str, entry: &str) {
        let path = self.access_log_path(domain);
        let ts = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
        let line = format!("[{}] {}", ts, entry);
        let tx = access_log_sender();
        let _ = tx.send(AccessLogMsg::Write { path, line });
        #[cfg(test)]
        {
            let (ack_tx, ack_rx) = std::sync::mpsc::sync_channel(1);
            let _ = tx.send(AccessLogMsg::Flush(ack_tx));
            let _ = ack_rx.recv_timeout(std::time::Duration::from_secs(2));
        }
    }

    pub fn record_site_traffic(
        &self,
        domain: &str,
        path: &str,
        status: u16,
        bytes: u64,
        client_ip: &str,
    ) {
        let clean = domain.trim().to_lowercase();
        let mut guard = self.site_stats.lock().unwrap_or_else(|e| e.into_inner());
        let entry = guard.entry(clean).or_default();
        entry.requests = entry.requests.saturating_add(1);
        entry.bytes_sent = entry.bytes_sent.saturating_add(bytes);
        *entry.status_codes.entry(status.to_string()).or_insert(0) += 1;
        let norm_path = if path.trim().is_empty() { "/" } else { path.trim() };
        if entry.top_paths.len() < 200 || entry.top_paths.contains_key(norm_path) {
            *entry.top_paths.entry(norm_path.to_string()).or_insert(0) += 1;
        }
        if entry.unique_ips.len() < 1000 {
            entry.unique_ips.insert(client_ip.to_string());
        }
    }

    pub fn get_site_traffic_stats(&self, domain: &str) -> serde_json::Value {
        let clean = domain.trim().to_lowercase();
        let guard = self.site_stats.lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = guard.get(&clean) else {
            return serde_json::json!({
                "requests": 0,
                "unique_ips": 0,
                "bandwidth_mb": "0.00",
                "bytes_sent": 0,
                "top_pages": [],
                "status_codes": {},
            });
        };
        let mut pages: Vec<(&String, &u64)> = entry.top_paths.iter().collect();
        pages.sort_by(|a, b| b.1.cmp(a.1));
        let top_pages: Vec<serde_json::Value> = pages
            .into_iter()
            .take(10)
            .map(|(p, c)| serde_json::json!({ "path": p, "count": c }))
            .collect();
        let bw_mb = format!("{:.2}", entry.bytes_sent as f64 / (1024.0 * 1024.0));
        serde_json::json!({
            "requests": entry.requests,
            "unique_ips": entry.unique_ips.len(),
            "bandwidth_mb": bw_mb,
            "bytes_sent": entry.bytes_sent,
            "top_pages": top_pages,
            "status_codes": entry.status_codes,
        })
    }

    pub fn push_metrics_point(&self, point: serde_json::Value) {
        let mut hist = self.metrics_history.lock().unwrap_or_else(|e| e.into_inner());
        hist.push(point);
        if hist.len() > 120 {
            let excess = hist.len() - 120;
            hist.drain(0..excess);
        }
    }

    pub fn get_metrics_history(&self) -> Vec<serde_json::Value> {
        self.metrics_history.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Writes the shared PHP prepend shim so built-in `php -S` workers behind DockPanel's
    /// TLS-terminating router populate `$_SERVER['HTTPS'] = 'on'` and `SERVER_PORT = 443`
    /// whenever `X-Forwarded-Proto: https` is present (prevents WordPress HTTPS redirect loops).
    pub fn ensure_php_proxy_shim(&self) -> Option<PathBuf> {
        let _ = fs::create_dir_all(&self.config_dir);
        let shim_path = self.config_dir.join("dockpanel_proxy_env.php");
        const SHIM_CODE: &str = r#"<?php
if (isset($_SERVER['HTTP_X_FORWARDED_PROTO']) && strtolower((string)$_SERVER['HTTP_X_FORWARDED_PROTO']) === 'https') {
    $_SERVER['HTTPS'] = 'on';
    $_SERVER['REQUEST_SCHEME'] = 'https';
    $_SERVER['SERVER_PORT'] = '443';
}
if (!empty($_SERVER['HTTP_X_DOCKPANEL_TUNNEL_URL'])) {
    $__dp_tunnel = rtrim((string)$_SERVER['HTTP_X_DOCKPANEL_TUNNEL_URL'], '/');
    if (preg_match('#^https://[a-z0-9-]+\.trycloudflare\.com$#i', $__dp_tunnel)) {
        $_SERVER['HTTPS'] = 'on';
        $_SERVER['REQUEST_SCHEME'] = 'https';
        $_SERVER['SERVER_PORT'] = '443';
        $__dp_local_host = isset($_SERVER['HTTP_HOST']) ? strtolower(preg_replace('/:\d+$/', '', (string)$_SERVER['HTTP_HOST'])) : '';
        if (!defined('WP_HOME')) { define('WP_HOME', $__dp_tunnel); }
        if (!defined('WP_SITEURL')) { define('WP_SITEURL', $__dp_tunnel); }
        if ($__dp_local_host !== '') {
            ob_start(function ($buffer) use ($__dp_local_host, $__dp_tunnel) {
                return str_ireplace(
                    array('https://' . $__dp_local_host, 'http://' . $__dp_local_host),
                    $__dp_tunnel,
                    $buffer
                );
            });
        }
    }
}
"#;
        let needs_write = fs::read_to_string(&shim_path)
            .map(|c| c != SHIM_CODE)
            .unwrap_or(true);
        if needs_write && fs::write(&shim_path, SHIM_CODE).is_err() {
            return None;
        }
        Some(shim_path)
    }

    /// Resolves the effective PHP document root (`public/` for Laravel/CodeIgniter/Symfony,
    /// `web/` for Drupal, `pub/` for Magento).
    pub fn effective_php_doc_root(&self, site: &LocalSite) -> PathBuf {
        let base_root = self.site_dir(site);
        match site.php_preset.as_deref() {
            Some("laravel" | "codeigniter" | "symfony") => {
                let public_sub = base_root.join("public");
                if public_sub.is_dir() {
                    return public_sub;
                }
            }
            Some("drupal") => {
                let web_sub = base_root.join("web");
                if web_sub.is_dir() {
                    return web_sub;
                }
                let public_sub = base_root.join("public");
                if public_sub.is_dir() {
                    return public_sub;
                }
            }
            Some("magento") => {
                let pub_sub = base_root.join("pub");
                if pub_sub.is_dir() {
                    return pub_sub;
                }
            }
            _ => {}
        }
        base_root
    }

    /// Writes a lightweight PHP built-in server router script so front-controller
    /// frameworks (Laravel, CodeIgniter, WordPress, Symfony) handle pretty URLs.
    pub fn ensure_php_router_script(&self) -> Option<PathBuf> {
        let _ = fs::create_dir_all(&self.config_dir);
        let router_path = self.config_dir.join("dockpanel_php_router.php");
        const ROUTER_CODE: &str = r#"<?php
$uri = urldecode(parse_url($_SERVER['REQUEST_URI'] ?? '/', PHP_URL_PATH) ?: '/');
$docRoot = rtrim($_SERVER['DOCUMENT_ROOT'] ?? __DIR__, "/\\");
$rel = ltrim($uri, "/\\");
$filePath = $docRoot . DIRECTORY_SEPARATOR . str_replace('/', DIRECTORY_SEPARATOR, $rel);
if ($uri !== '/' && $rel !== '' && is_file($filePath)) {
    return false;
}
if ($rel !== '' && is_dir($filePath)) {
    $dirTrimmed = rtrim($filePath, "/\\");
    $dirIndex = $dirTrimmed . DIRECTORY_SEPARATOR . 'index.php';
    if (is_file($dirIndex)) {
        $scriptPath = '/' . trim(str_replace('\\', '/', $rel), '/') . '/index.php';
        $_SERVER['SCRIPT_FILENAME'] = $dirIndex;
        $_SERVER['SCRIPT_NAME'] = $scriptPath;
        $_SERVER['PHP_SELF'] = $scriptPath;
        chdir($dirTrimmed);
        require $dirIndex;
        return true;
    }
    if (is_file($dirTrimmed . DIRECTORY_SEPARATOR . 'index.html')) {
        return false;
    }
}
$indexFile = $docRoot . DIRECTORY_SEPARATOR . 'index.php';
if (is_file($indexFile)) {
    $_SERVER['SCRIPT_FILENAME'] = $indexFile;
    $_SERVER['SCRIPT_NAME'] = '/index.php';
    $_SERVER['PHP_SELF'] = '/index.php';
    require $indexFile;
    return true;
}
return false;
"#;
        let needs_write = fs::read_to_string(&router_path)
            .map(|c| c != ROUTER_CODE)
            .unwrap_or(true);
        if needs_write && fs::write(&router_path, ROUTER_CODE).is_err() {
            return None;
        }
        Some(router_path)
    }

    pub fn spawn_site_worker(&self, site: &LocalSite) {
        match site.runtime.as_str() {
            "node" => {
                self.spawn_node_worker(&site.domain, &site.document_root, site.app_command.as_deref());
            }
            "static" => {}
            "proxy" => {
                if let Some(p) = site.proxy_port {
                    self.set_site_worker_port(&site.domain, p);
                }
            }
            _ => {
                self.spawn_php_worker(&site.domain, &site.document_root, Some(&site.php_version));
            }
        }
    }

    pub fn spawn_node_worker(
        &self,
        domain: &str,
        doc_root: &str,
        app_command: Option<&str>,
    ) -> Option<u16> {
        let clean = domain.trim().to_lowercase();

        // Check if existing worker is still alive
        {
            let mut procs = self.worker_processes.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(children) = procs.get_mut(&clean) {
                if children
                    .iter_mut()
                    .any(|child| matches!(child.try_wait(), Ok(None)))
                {
                    if let Some(port) = self.get_site_worker_port(&clean) {
                        return Some(port);
                    }
                }
            }
        }
        self.stop_domain_workers(&clean);

        let listener = std::net::TcpListener::bind("127.0.0.1:0").ok()?;
        let worker_port = listener.local_addr().ok()?.port();
        drop(listener);

        let command_line = app_command
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("npm start");

        let tokens = match validate_node_app_command(command_line) {
            Ok(t) => t,
            Err(e) => {
                crate::logging::warn("node-worker", &format!("Refusing to spawn Node.js worker for '{}': {}", clean, e));
                return None;
            }
        };

        let log_path = self.app_log_path(&clean);
        if let Some(parent) = log_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let stdout_file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .ok();
        let stderr_file = stdout_file.as_ref().and_then(|f| f.try_clone().ok());

        #[cfg(windows)]
        let mut cmd = {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            let prog_lower = tokens[0].to_ascii_lowercase();
            let resolved_prog: PathBuf = if prog_lower == "node" || prog_lower == "node.exe" {
                find_node_binary().unwrap_or_else(|| PathBuf::from("node.exe"))
            } else if matches!(
                prog_lower.as_str(),
                "npm" | "npx" | "pnpm" | "yarn" | "tsx" | "ts-node" | "next" | "vite" | "nuxt" | "astro" | "nodemon"
            ) {
                let candidate = format!("{}.cmd", tokens[0]);
                find_node_binary()
                    .and_then(|n| n.parent().map(|d| d.join(&candidate)))
                    .filter(|p| p.is_file())
                    .unwrap_or_else(|| PathBuf::from(candidate))
            } else {
                PathBuf::from(&tokens[0])
            };
            let mut c = std::process::Command::new(&resolved_prog);
            c.args(&tokens[1..]);
            c.creation_flags(CREATE_NO_WINDOW);
            if let Some(node_exe) = find_node_binary() {
                if let Some(node_dir) = node_exe.parent() {
                    let current_path = std::env::var("PATH").unwrap_or_default();
                    c.env("PATH", format!("{};{}", node_dir.to_string_lossy(), current_path));
                }
            }
            c
        };
        #[cfg(not(windows))]
        let mut cmd = {
            let mut c = std::process::Command::new(&tokens[0]);
            c.args(&tokens[1..]);
            c
        };

        cmd.current_dir(doc_root);
        for (k, v) in Self::load_site_env_vars(Path::new(doc_root)) {
            cmd.env(k, v);
        }
        cmd.env("PORT", worker_port.to_string())
            .env("HOST", "127.0.0.1")
            .env("SITE_DOMAIN", &clean);
        if let Some(smtp_port) = self.mail_catcher.smtp_port() {
            cmd.env("SMTP_HOST", "127.0.0.1")
                .env("SMTP_PORT", smtp_port.to_string());
        }
        if let Some(rport) = crate::redis_service::get_redis_port(self) {
            cmd.env("REDIS_HOST", "127.0.0.1")
                .env("REDIS_PORT", rport.to_string());
        }

        if let Some(out) = stdout_file {
            cmd.stdout(std::process::Stdio::from(out));
        } else {
            cmd.stdout(std::process::Stdio::null());
        }
        if let Some(err) = stderr_file {
            cmd.stderr(std::process::Stdio::from(err));
        } else {
            cmd.stderr(std::process::Stdio::null());
        }

        match cmd.spawn() {
            Ok(child) => {
                #[cfg(windows)]
                assign_child_to_job(&self.worker_job, &child);

                self.worker_processes
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(clean.clone(), vec![child]);
                self.set_site_worker_port(&clean, worker_port);
                self.touch_site_activity(&clean);

                // Briefly wait up to 1.5s for Node.js to bind its port so immediate requests succeed.
                // Use connect_timeout + wall-clock deadline so Windows' ~2s SYN-retry on refused
                // loopback ports never turns 30 retries into a 60-second stall.
                let addr = std::net::SocketAddr::from(([127, 0, 0, 1], worker_port));
                let deadline = std::time::Instant::now() + std::time::Duration::from_millis(1500);
                while std::time::Instant::now() < deadline {
                    if std::net::TcpStream::connect_timeout(
                        &addr,
                        std::time::Duration::from_millis(100),
                    )
                    .is_ok()
                    {
                        break;
                    }
                    let exited = self
                        .worker_processes
                        .lock()
                        .ok()
                        .and_then(|mut m| {
                            m.get_mut(&clean).map(|kids| {
                                kids.iter_mut()
                                    .all(|c| !matches!(c.try_wait(), Ok(None)))
                            })
                        })
                        .unwrap_or(false);
                    if exited {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                Some(worker_port)
            }
            Err(e) => {
                crate::logging::error("node-worker", &format!("Failed to spawn Node.js worker for {}: {}", clean, e));
                None
            }
        }
    }

    pub fn start_site(&self, id_or_domain: &str) -> Result<LocalSite, String> {
        let clean = id_or_domain.trim().to_lowercase();
        let site = {
            let data = self.data.lock().unwrap_or_else(|e| e.into_inner());
            data.sites
                .iter()
                .find(|s| s.id == id_or_domain || s.domain.to_lowercase() == clean)
                .cloned()
        };

        let site = match site {
            Some(s) => s,
            None => return Err(format!("Site '{}' not found", id_or_domain)),
        };

        // Spawn runtime worker if applicable (PHP, Node.js, or Proxy)
        self.spawn_site_worker(&site);

        // Update status to active
        {
            let mut data = self.data.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(s) = data.sites.iter_mut().find(|s| s.id == site.id) {
                s.status = "active".to_string();
                s.updated_at = chrono::Utc::now().to_rfc3339();
            }
        }
        self.save_data();

        // Sync domain in Windows hosts file (best-effort; never fail site startup on permission errors)
        let _ = crate::hosts_manager::sync_domain_to_hosts(&site.domain);
        self.invalidate_health_summary_cache(&site.id);

        self.get_site(&site.id)
            .ok_or_else(|| "Failed to retrieve updated site".to_string())
    }

    pub fn stop_site(&self, id_or_domain: &str) -> Result<LocalSite, String> {
        let clean = id_or_domain.trim().to_lowercase();
        let site = {
            let data = self.data.lock().unwrap_or_else(|e| e.into_inner());
            data.sites
                .iter()
                .find(|s| s.id == id_or_domain || s.domain.to_lowercase() == clean)
                .cloned()
        };

        let site = match site {
            Some(s) => s,
            None => return Err(format!("Site '{}' not found", id_or_domain)),
        };

        // Terminate child worker processes if exist
        self.stop_domain_workers(&site.domain);
        crate::processes::stop_all_processes_for_domain(&self.site_bg_processes, &site.domain);

        // Update status to stopped
        {
            let mut data = self.data.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(s) = data.sites.iter_mut().find(|s| s.id == site.id) {
                s.status = "stopped".to_string();
                s.updated_at = chrono::Utc::now().to_rfc3339();
            }
        }
        self.save_data();
        self.invalidate_health_summary_cache(&site.id);

        self.get_site(&site.id)
            .ok_or_else(|| "Failed to retrieve updated site".to_string())
    }

    pub fn is_on_demand_mode(&self) -> bool {
        self.get_settings()
            .get("site_startup_mode")
            .map(|v| v.eq_ignore_ascii_case("on_demand"))
            .unwrap_or(cfg!(not(test)))
    }

    pub fn touch_site_activity(&self, domain: &str) {
        let clean = domain.trim().to_lowercase();
        if clean.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.site_last_activity.lock() {
            guard.insert(clean, std::time::Instant::now());
        }
    }

    pub fn domain_wake_lock(&self, domain: &str) -> Arc<tokio::sync::Mutex<()>> {
        let clean = domain.trim().to_lowercase();
        let mut guard = self.wake_locks.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .entry(clean)
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    pub fn sleep_domain_workers(&self, domain: &str) -> bool {
        let clean = domain.trim().to_lowercase();
        let had_worker = self
            .worker_processes
            .lock()
            .map(|m| m.contains_key(&clean))
            .unwrap_or(false)
            || self.get_site_worker_port(&clean).is_some();
        if had_worker {
            self.stop_domain_workers(&clean);
        }
        had_worker
    }

    pub fn sleep_idle_sites(&self, max_idle: std::time::Duration) -> Vec<String> {
        let now = std::time::Instant::now();
        let running_domains: Vec<String> = self
            .worker_processes
            .lock()
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default();
        let mut to_sleep = Vec::new();
        {
            let activity = self.site_last_activity.lock().unwrap_or_else(|e| e.into_inner());
            for dom in running_domains {
                let elapsed = activity
                    .get(&dom)
                    .map(|t| now.saturating_duration_since(*t))
                    .unwrap_or(max_idle);
                if elapsed >= max_idle {
                    to_sleep.push(dom);
                }
            }
        }
        let mut slept = Vec::new();
        for dom in to_sleep {
            if self.sleep_domain_workers(&dom) {
                slept.push(dom);
            }
        }
        slept
    }

    pub fn sleep_all_workers(&self) -> usize {
        let domains: Vec<String> = self
            .worker_processes
            .lock()
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default();
        let mut count = 0usize;
        for dom in domains {
            if self.sleep_domain_workers(&dom) {
                count += 1;
            }
        }
        count
    }

    pub fn count_running_worker_sites(&self) -> (usize, usize) {
        if let Ok(mut procs) = self.worker_processes.lock() {
            let mut sites = 0usize;
            let mut processes = 0usize;
            for children in procs.values_mut() {
                let mut alive = 0usize;
                for c in children.iter_mut() {
                    if matches!(c.try_wait(), Ok(None)) {
                        alive += 1;
                    }
                }
                if alive > 0 {
                    sites += 1;
                    processes += alive;
                }
            }
            (sites, processes)
        } else {
            (0, 0)
        }
    }

    pub fn reconcile_startup_sites(&self) {
        let on_demand = self.is_on_demand_mode();
        let active_sites: Vec<LocalSite> = {
            let data = self.data.lock().unwrap_or_else(|e| e.into_inner());
            data.sites
                .iter()
                .filter(|s| s.status.eq_ignore_ascii_case("active"))
                .cloned()
                .collect()
        };

        for site in active_sites {
            if !on_demand {
                self.spawn_site_worker(&site);
            }
            let _ = crate::hosts_manager::sync_domain_to_hosts(&site.domain);
            for alias in &site.aliases {
                let _ = crate::hosts_manager::sync_domain_to_hosts(alias);
            }
            #[cfg(not(test))]
            {
                let _ = self.ensure_site_ssl(&site.domain);
            }
        }
    }

    pub fn reconcile_active_sites(&self) {
        let active_sites: Vec<LocalSite> = {
            let data = self.data.lock().unwrap_or_else(|e| e.into_inner());
            data.sites
                .iter()
                .filter(|s| s.status.eq_ignore_ascii_case("active"))
                .cloned()
                .collect()
        };

        for site in active_sites {
            self.spawn_site_worker(&site);
            let _ = crate::hosts_manager::sync_domain_to_hosts(&site.domain);
            for alias in &site.aliases {
                let _ = crate::hosts_manager::sync_domain_to_hosts(alias);
            }
            #[cfg(not(test))]
            {
                let _ = self.ensure_site_ssl(&site.domain);
            }
        }
    }

    pub fn get_mariadb_port(&self) -> Option<u16> {
        if let Ok(mut guard) = self.mariadb_process.lock() {
            if let Some((child, port)) = guard.as_mut() {
                if matches!(child.try_wait(), Ok(None)) {
                    return Some(*port);
                }
                *guard = None;
            }
        }
        #[cfg(not(test))]
        if crate::mariadb::is_port_accepting_tcp(3306) {
            return Some(3306);
        }
        None
    }

    pub fn get_db_root_dir(&self) -> PathBuf {
        self.get_default_sites_dir().join(".dockpanel-db")
    }

    pub fn get_mariadb_data_dir(&self) -> PathBuf {
        crate::mariadb::mariadb_data_dir_for(&self.get_default_sites_dir())
    }

    pub fn get_databases_dir(&self) -> PathBuf {
        crate::databases::databases_dir_for(&self.get_default_sites_dir())
    }

    /// Migrates database storage (`mariadb-data` and `databases`) from `old_sites_dir`
    /// into `new_sites_dir\.dockpanel-db\`.
    pub fn migrate_db_storage_between(
        &self,
        old_sites_dir: &Path,
        new_sites_dir: &Path,
    ) -> Result<Vec<String>, String> {
        let mut migrated = Vec::new();
        let old_mdb = crate::mariadb::mariadb_data_dir_for(old_sites_dir);
        let new_mdb = crate::mariadb::mariadb_data_dir_for(new_sites_dir);
        if crate::mariadb::migrate_dir_safely(&old_mdb, &new_mdb, Some("mysql"))? {
            migrated.push(format!("{} -> {}", old_mdb.display(), new_mdb.display()));
        }

        let old_sqlite = crate::databases::databases_dir_for(old_sites_dir);
        let new_sqlite = crate::databases::databases_dir_for(new_sites_dir);
        if crate::mariadb::migrate_dir_safely(&old_sqlite, &new_sqlite, None)? {
            migrated.push(format!("{} -> {}", old_sqlite.display(), new_sqlite.display()));
        }

        // Remove empty legacy .dockpanel-db wrapper folder if everything moved out
        let old_wrapper = old_sites_dir.join(".dockpanel-db");
        if old_wrapper.is_dir() {
            let _ = fs::remove_dir(&old_wrapper);
        }
        Ok(migrated)
    }

    /// Migrates legacy `%USERPROFILE%\DockPanel\{mariadb-data,databases}` into the active
    /// Default Websites Directory (`<default_sites_dir>\.dockpanel-db\`) when the new location
    /// has not been initialized yet.
    pub fn migrate_legacy_db_storage(&self) -> Result<Vec<String>, String> {
        #[cfg(test)]
        {
            return Ok(Vec::new());
        }
        #[cfg(not(test))]
        {
            let mut migrated = Vec::new();
            let legacy_mdb = crate::mariadb::legacy_mariadb_data_dir();
            let target_mdb = self.get_mariadb_data_dir();
            if crate::mariadb::migrate_dir_safely(&legacy_mdb, &target_mdb, Some("mysql"))? {
                migrated.push(format!("{} -> {}", legacy_mdb.display(), target_mdb.display()));
            }

            let legacy_sqlite = crate::databases::legacy_databases_dir();
            let target_sqlite = self.get_databases_dir();
            if crate::mariadb::migrate_dir_safely(&legacy_sqlite, &target_sqlite, None)? {
                migrated.push(format!(
                    "{} -> {}",
                    legacy_sqlite.display(),
                    target_sqlite.display()
                ));
            }
            Ok(migrated)
        }
    }

    pub fn start_mariadb(&self) -> Result<u16, String> {
        if let Some(existing) = self.get_mariadb_port() {
            return Ok(existing);
        }
        let daemon = crate::mariadb::find_mariadbd_binary().ok_or_else(|| {
            "MariaDB is not installed yet. Install MariaDB from Settings -> PHP & Services or Databases."
                .to_string()
        })?;
        if let Ok(moved) = self.migrate_legacy_db_storage() {
            if !moved.is_empty() {
                self.record_event(
                    "migrate_db_storage",
                    "database",
                    "mariadb",
                    "Database Storage Moved",
                    &format!(
                        "Moved database files into Default Websites Directory ({})",
                        self.get_db_root_dir().display()
                    ),
                    "info",
                );
            }
        }
        let port = crate::mariadb::select_mariadb_port(3306);
        let data_dir = self.get_mariadb_data_dir();
        crate::mariadb::ensure_data_dir_initialized(&data_dir, port)?;

        let mut cmd = std::process::Command::new(&daemon);
        let mut args = vec![
            format!("--datadir={}", data_dir.to_string_lossy()),
            format!("--port={}", port),
            "--bind-address=127.0.0.1".to_string(),
            "--skip-log-bin".to_string(),
            "--innodb-file-per-table=1".to_string(),
            "--innodb-temp-data-file-path=ibtmp1:12M:autoextend:max:512M".to_string(),
            "--innodb-undo-log-truncate=ON".to_string(),
            "--console".to_string(),
        ];
        // Cap InnoDB redo log to 32 MB (instead of 96 MB default) on fresh data dirs or MariaDB 10.6+
        if !data_dir.join("ib_logfile0").exists()
            || crate::mariadb::supports_dynamic_redo_resize(&daemon)
        {
            args.push("--innodb-log-file-size=32M".to_string());
        }
        cmd.args(&args);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        cmd.stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());

        let child = cmd
            .spawn()
            .map_err(|e| format!("Failed starting MariaDB daemon: {}", e))?;

        #[cfg(windows)]
        assign_child_to_job(&self.worker_job, &child);

        for _ in 0..40 {
            if crate::mariadb::is_port_accepting_tcp(port) {
                if let Ok(mut guard) = self.mariadb_process.lock() {
                    *guard = Some((child, port));
                }
                self.set_startup_phase(Some("ready"), None, None, None);
                let _ = self.sync_agent_exposure();
                return Ok(port);
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }

        let _ = {
            let mut c = child;
            let _ = c.kill();
            let _ = c.wait();
        };
        let err_msg = format!("MariaDB daemon started but port {} did not become ready in time", port);
        self.set_startup_phase(Some("error"), Some(err_msg.clone()), None, None);
        Err(err_msg)
    }

    pub fn get_startup_readiness(&self) -> StartupReadiness {
        self.startup_readiness
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn set_startup_phase(
        &self,
        mariadb: Option<&str>,
        mariadb_error: Option<String>,
        php_workers: Option<&str>,
        mail_catcher: Option<&str>,
    ) {
        if let Ok(mut guard) = self.startup_readiness.lock() {
            if let Some(m) = mariadb {
                guard.mariadb = m.to_string();
                guard.mariadb_error = mariadb_error;
            }
            if let Some(p) = php_workers {
                guard.php_workers = p.to_string();
            }
            if let Some(mc) = mail_catcher {
                guard.mail_catcher = mc.to_string();
            }
        }
    }

    pub fn stop_mariadb(&self) {
        let active_port = self.get_mariadb_port();
        if let Some(port) = active_port {
            let _ = crate::mariadb::run_mysql_query(port, None, "SHUTDOWN;");
        }
        let taken = self
            .mariadb_process
            .lock()
            .ok()
            .and_then(|mut guard| guard.take());
        if let Some((mut child, _)) = taken {
            let mut exited = false;
            for _ in 0..32 {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    exited = true;
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            if !exited {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        crate::mariadb::clear_mysql_pools();
        let mdb_state = if crate::mariadb::find_mariadbd_binary().is_some() {
            "stopped"
        } else {
            "not_installed"
        };
        self.set_startup_phase(Some(mdb_state), None, None, None);
        self.schedule_agent_exposure_sync();
    }

    pub fn stop_all_workers(&self) {
        let drained: Vec<std::process::Child> = self
            .worker_processes
            .lock()
            .ok()
            .map(|mut procs| procs.drain().flat_map(|(_, v)| v).collect())
            .unwrap_or_default();
        if let Ok(mut ports) = self.worker_ports.lock() {
            ports.clear();
        }
        for mut child in drained {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.stop_mariadb();
        crate::tunnels::stop_all_tunnels(self);
        crate::redis_service::stop_redis(self);
        crate::processes::stop_all_background_processes(&self.site_bg_processes);
        crate::adminer::stop_adminer_worker(self);
        crate::modules::stop_all_managed_modules(self);
    }

    pub fn attach_child_to_job(&self, child: &std::process::Child) {
        #[cfg(windows)]
        assign_child_to_job(&self.worker_job, child);
        #[cfg(not(windows))]
        let _ = child;
    }

    pub fn get_active_tunnel_url(&self, domain: &str) -> Option<String> {
        crate::tunnels::get_site_tunnel(self, domain).map(|t| t.public_url)
    }

    pub fn update_site_xdebug(
        &self,
        id_or_domain: &str,
        mode: &str,
        port: u16,
    ) -> Result<LocalSite, String> {
        let clean_mode = crate::xdebug::validate_xdebug_mode(mode)?;
        let effective_port = if port == 0 {
            crate::xdebug::DEFAULT_XDEBUG_PORT
        } else {
            port
        };
        let updated = {
            let mut data = self.data.lock().unwrap_or_else(|e| e.into_inner());
            let Some(site) = data
                .sites
                .iter_mut()
                .find(|s| s.id == id_or_domain || s.domain.eq_ignore_ascii_case(id_or_domain))
            else {
                return Err("Site not found".to_string());
            };
            site.xdebug_mode = clean_mode;
            site.xdebug_port = effective_port;
            site.updated_at = chrono::Utc::now().to_rfc3339();
            site.clone()
        };
        self.save_data();
        if updated.status == "active" && updated.runtime == "php" {
            self.stop_domain_workers(&updated.domain);
            let _ = self.start_site(&updated.id);
        }
        self.invalidate_health_summary_cache(&updated.id);
        Ok(updated)
    }

    pub fn add_site_process(
        &self,
        id_or_domain: &str,
        name: &str,
        command: &str,
        cwd_rel: &str,
        auto_start: bool,
        restart_on_crash: bool,
    ) -> Result<crate::processes::SiteProcessSpec, String> {
        let clean_name = name.trim();
        if clean_name.is_empty() || clean_name.len() > 80 {
            return Err("Process name must be 1–80 characters".to_string());
        }
        crate::processes::validate_process_command(command)?;
        let spec = crate::processes::SiteProcessSpec {
            id: uuid::Uuid::new_v4().simple().to_string()[..12].to_string(),
            name: clean_name.to_string(),
            command: command.trim().to_string(),
            cwd_rel: cwd_rel.trim().to_string(),
            auto_start,
            restart_on_crash,
        };
        {
            let mut data = self.data.lock().unwrap_or_else(|e| e.into_inner());
            let Some(site) = data
                .sites
                .iter_mut()
                .find(|s| s.id == id_or_domain || s.domain.eq_ignore_ascii_case(id_or_domain))
            else {
                return Err("Site not found".to_string());
            };
            site.background_processes.push(spec.clone());
            site.updated_at = chrono::Utc::now().to_rfc3339();
        }
        self.save_data();
        Ok(spec)
    }

    pub fn remove_site_process(&self, id_or_domain: &str, proc_id: &str) -> Result<bool, String> {
        let _ = crate::processes::stop_site_process(self, id_or_domain, proc_id);
        let removed = {
            let mut data = self.data.lock().unwrap_or_else(|e| e.into_inner());
            let Some(site) = data
                .sites
                .iter_mut()
                .find(|s| s.id == id_or_domain || s.domain.eq_ignore_ascii_case(id_or_domain))
            else {
                return Err("Site not found".to_string());
            };
            let before = site.background_processes.len();
            site.background_processes.retain(|p| p.id != proc_id);
            let changed = site.background_processes.len() != before;
            if changed {
                site.updated_at = chrono::Utc::now().to_rfc3339();
            }
            changed
        };
        if removed {
            self.save_data();
        }
        Ok(removed)
    }

    pub fn set_site_local_cron_enabled(
        &self,
        id_or_domain: &str,
        enabled: bool,
    ) -> Result<LocalSite, String> {
        let updated = {
            let mut data = self.data.lock().unwrap_or_else(|e| e.into_inner());
            let Some(site) = data
                .sites
                .iter_mut()
                .find(|s| s.id == id_or_domain || s.domain.eq_ignore_ascii_case(id_or_domain))
            else {
                return Err("Site not found".to_string());
            };
            site.local_cron_enabled = enabled;
            site.updated_at = chrono::Utc::now().to_rfc3339();
            site.clone()
        };
        self.save_data();
        Ok(updated)
    }

    pub fn set_site_staging_safe_mode(
        &self,
        id_or_domain: &str,
        enabled: bool,
    ) -> Result<(LocalSite, serde_json::Value), String> {
        let site = self
            .get_site(id_or_domain)
            .ok_or_else(|| "Site not found".to_string())?;
        let site_dir = self.site_dir(&site);
        let guard_info = crate::wordpress::apply_staging_safe_mode(&site_dir, enabled)?;
        let updated = {
            let mut data = self.data.lock().unwrap_or_else(|e| e.into_inner());
            let Some(s) = data
                .sites
                .iter_mut()
                .find(|s| s.id == site.id)
            else {
                return Err("Site not found".to_string());
            };
            s.staging_safe_mode = enabled;
            s.updated_at = chrono::Utc::now().to_rfc3339();
            s.clone()
        };
        self.save_data();
        Ok((updated, guard_info))
    }

    pub fn set_site_multisite_mode(
        &self,
        id_or_domain: &str,
        mode: Option<String>,
    ) -> Result<LocalSite, String> {
        let normalized = match mode.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            None | Some("off") | Some("none") => None,
            Some("subdomain") => Some("subdomain".to_string()),
            Some("subdirectory") => Some("subdirectory".to_string()),
            Some(other) => {
                return Err(format!(
                    "Unsupported multisite mode '{}'. Use off, subdomain, or subdirectory",
                    other
                ))
            }
        };
        let updated = {
            let mut data = self.data.lock().unwrap_or_else(|e| e.into_inner());
            let Some(s) = data
                .sites
                .iter_mut()
                .find(|s| s.id == id_or_domain || s.domain.eq_ignore_ascii_case(id_or_domain))
            else {
                return Err("Site not found".to_string());
            };
            s.multisite_mode = normalized;
            s.updated_at = chrono::Utc::now().to_rfc3339();
            s.clone()
        };
        self.save_data();
        Ok(updated)
    }

    pub fn set_site_backup_schedule(
        &self,
        id_or_domain: &str,
        schedule: &str,
    ) -> Result<LocalSite, String> {
        let norm = match schedule.trim().to_ascii_lowercase().as_str() {
            "" | "off" | "none" | "disabled" => "off".to_string(),
            "daily" | "0 2 * * *" | "0 4 * * *" => "daily".to_string(),
            "weekly" | "0 2 * * 0" => "weekly".to_string(),
            other => {
                return Err(format!(
                    "Unsupported backup schedule '{}'. Use off, daily, or weekly",
                    other
                ))
            }
        };
        let updated = {
            let mut data = self.data.lock().unwrap_or_else(|e| e.into_inner());
            let Some(s) = data
                .sites
                .iter_mut()
                .find(|s| s.id == id_or_domain || s.domain.eq_ignore_ascii_case(id_or_domain))
            else {
                return Err("Site not found".to_string());
            };
            s.backup_schedule = norm;
            s.updated_at = chrono::Utc::now().to_rfc3339();
            s.clone()
        };
        self.save_data();
        self.invalidate_health_summary_cache(&updated.id);
        Ok(updated)
    }

    pub fn mark_site_scheduled_backup_now(&self, id_or_domain: &str) -> Result<(), String> {
        let site_id = {
            let mut data = self.data.lock().unwrap_or_else(|e| e.into_inner());
            let Some(s) = data
                .sites
                .iter_mut()
                .find(|s| s.id == id_or_domain || s.domain.eq_ignore_ascii_case(id_or_domain))
            else {
                return Err("Site not found".to_string());
            };
            s.last_scheduled_backup_at = Some(chrono::Utc::now().to_rfc3339());
            s.id.clone()
        };
        self.save_data();
        self.invalidate_health_summary_cache(&site_id);
        Ok(())
    }

    pub fn record_event(
        &self,
        action: &str,
        target_type: &str,
        target_name: &str,
        title: &str,
        message: &str,
        severity: &str,
    ) {
        let now = chrono::Utc::now().to_rfc3339();
        let entry = LocalActivity {
            id: uuid::Uuid::new_v4().to_string(),
            action: action.to_string(),
            target_type: target_type.to_string(),
            target_name: target_name.to_string(),
            details: message.to_string(),
            user_email: "local@dockpanel.desktop".to_string(),
            created_at: now.clone(),
        };
        if let Ok(mut act) = self.activity_log.lock() {
            act.insert(0, entry);
            act.truncate(100);
        }

        let notif = LocalNotification {
            id: uuid::Uuid::new_v4().to_string(),
            title: title.to_string(),
            message: message.to_string(),
            severity: severity.to_string(),
            read: false,
            created_at: now.clone(),
        };
        let _ = self.notif_tx.send(serde_json::json!({
            "id": notif.id,
            "title": notif.title,
            "message": notif.message,
            "severity": notif.severity,
            "category": target_type,
            "action": action,
            "target_type": target_type,
            "target_name": target_name,
            "details": format!("Event: {} | Target: {} ({})\n{}", action, target_type, target_name, notif.message),
            "link": serde_json::Value::Null,
            "read": false,
            "read_at": serde_json::Value::Null,
            "created_at": notif.created_at,
        }));
        if let Ok(mut notifs) = self.notifications.lock() {
            notifs.insert(0, notif);
            notifs.truncate(50);
        }

        let activity_line = crate::logging::format_log_line(
            severity,
            action,
            &format!("{}: {}", target_name, message),
        );
        crate::logging::append_rotating_line(
            &crate::logging::activity_log_path(&self.config_dir),
            &activity_line,
            crate::logging::DEFAULT_MAX_LOG_BYTES,
        );
    }

    pub fn get_settings(&self) -> HashMap<String, String> {
        let mut defaults = HashMap::new();
        let default_php = ["8.6", "8.5", "8.4", "8.3", "8.2", "8.1", "8.0", "7.4"]
            .into_iter()
            .find(|v| find_php_binary_exact(v).is_some())
            .unwrap_or("8.3");
        defaults.insert("panel_name".to_string(), "DockPanel Desktop".to_string());
        defaults.insert("base_url".to_string(), "http://127.0.0.1".to_string());
        defaults.insert("default_php_version".to_string(), default_php.to_string());
        defaults.insert("preferred_port".to_string(), self.get_router_config().preferred_port.to_string());
        defaults.insert(
            "default_sites_dir".to_string(),
            self.sites_dir.to_string_lossy().to_string(),
        );
        defaults.insert("minimize_to_tray".to_string(), "true".to_string());
        #[cfg(not(test))]
        let startup_default = if crate::tray::is_launch_at_startup_enabled() {
            "true"
        } else {
            "false"
        };
        #[cfg(test)]
        let startup_default = "false";
        defaults.insert("launch_at_startup".to_string(), startup_default.to_string());
        defaults.insert("expose_cli_in_path".to_string(), "true".to_string());
        defaults.insert("auto_cleanup_safe_files".to_string(), "true".to_string());
        defaults.insert("auto_cleanup_download_cache".to_string(), "true".to_string());
        defaults.insert("auto_cleanup_webview_cache".to_string(), "false".to_string());
        defaults.insert("backup_retention_count".to_string(), "5".to_string());
        defaults.insert(
            "site_startup_mode".to_string(),
            if cfg!(test) { "all_active" } else { "on_demand" }.to_string(),
        );
        defaults.insert("site_idle_sleep_minutes".to_string(), "15".to_string());

        for (k, v) in self.get_cached_saved_settings() {
            defaults.insert(k, v);
        }
        defaults
    }

    pub fn update_settings(&self, updates: HashMap<String, String>) -> HashMap<String, String> {
        let mut current = self.get_settings();
        for (k, v) in updates {
            current.insert(k, v);
        }
        let path = self.config_dir.join("desktop_settings.json");
        if let Ok(json) = serde_json::to_string_pretty(&current) {
            let _ = fs::write(path, json);
        }
        if let Ok(mut cache) = self.settings_cache.lock() {
            *cache = Some(current.clone());
        }
        let _ = self.sync_agent_exposure();
        current
    }

    pub fn set_api_port(&self, port: Option<u16>) {
        if let Ok(mut guard) = self.api_port.lock() {
            *guard = port;
        }
    }

    pub fn get_api_port(&self) -> Option<u16> {
        self.api_port.lock().ok().and_then(|g| *g)
    }

    pub fn agent_runtime_root(&self) -> PathBuf {
        #[cfg(test)]
        {
            return self
                .config_dir
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| self.config_dir.clone());
        }
        #[cfg(not(test))]
        {
            dockpanel_runtime::dockpanel_root_dir()
        }
    }

    pub fn find_dockpanel_cli_exe(&self) -> Option<PathBuf> {
        #[cfg(test)]
        {
            // Never copy the installed multi-MB dockpanel-cli.exe from Program Files into
            // temporary unit-test directories; tests use lightweight .cmd shims by default.
            let root = self.agent_runtime_root();
            let local_shim = dockpanel_runtime::shims_dir_path(&root).join("dockpanel.exe");
            return if local_shim.is_file() { Some(local_shim) } else { None };
        }
        #[cfg(not(test))]
        {
            let mut candidates = Vec::new();
            if let Ok(cur) = std::env::current_exe() {
                if let Some(dir) = cur.parent() {
                    candidates.push(dir.join("dockpanel-cli.exe"));
                }
            }
            candidates.push(PathBuf::from(r"C:\Program Files\DockPanel Desktop\dockpanel-cli.exe"));
            let root = self.agent_runtime_root();
            candidates.push(dockpanel_runtime::shims_dir_path(&root).join("dockpanel.exe"));
            candidates.into_iter().find(|p| p.is_file())
        }
    }

    pub fn build_runtime_manifest(&self) -> dockpanel_runtime::RuntimeManifest {
        use dockpanel_runtime::{
            MariadbRuntimeEntry, PhpRuntimeEntry, RuntimeManifest, SiteRuntimeEntry,
        };
        use std::collections::BTreeMap;

        let root = self.agent_runtime_root();
        let shims_dir = dockpanel_runtime::shims_dir_path(&root);
        let settings = self.get_settings();
        let path_exposed = settings
            .get("expose_cli_in_path")
            .map(|v| v != "false" && v != "0")
            .unwrap_or(true);

        let api_port = self.get_api_port();
        let api_url = api_port.map(|p| format!("http://127.0.0.1:{}/api", p));

        let mut php = BTreeMap::new();
        for v in self.list_php_versions() {
            if v.get("installed").and_then(|x| x.as_bool()) == Some(true) {
                if let (Some(ver), Some(exe)) = (
                    v.get("version").and_then(|x| x.as_str()),
                    v.get("socket").and_then(|x| x.as_str()),
                ) {
                    let exe_path = Path::new(exe);
                    let cgi = exe_path
                        .parent()
                        .map(|d| d.join("php-cgi.exe"))
                        .filter(|p| p.is_file())
                        .map(|p| p.to_string_lossy().to_string());
                    let ini = exe_path
                        .parent()
                        .map(|d| d.join("php.ini"))
                        .filter(|p| p.is_file())
                        .map(|p| p.to_string_lossy().to_string());
                    php.insert(
                        ver.to_string(),
                        PhpRuntimeEntry {
                            version: ver.to_string(),
                            php_exe: exe.to_string(),
                            php_cgi_exe: cgi,
                            php_ini: ini,
                        },
                    );
                }
            }
        }

        let default_php = settings
            .get("default_php_version")
            .cloned()
            .filter(|v| php.contains_key(v))
            .or_else(|| php.keys().next_back().cloned())
            .unwrap_or_else(|| "8.3".to_string());

        let mdb_installed = crate::mariadb::find_mariadbd_binary().is_some();
        let mdb_port = self.get_mariadb_port();
        let (client_bin, dump_bin) = crate::mariadb::find_mariadb_client_binaries();

        let mut tools = BTreeMap::new();
        if let Some(comp) = crate::frameworks::find_composer_binary().filter(|p| p.is_file()) {
            tools.insert("composer".to_string(), comp.to_string_lossy().to_string());
        }
        if let Some(wp) = dockpanel_php_dir().map(|d| d.join("wp-cli.phar")).filter(|p| p.is_file()) {
            tools.insert("wp".to_string(), wp.to_string_lossy().to_string());
        }
        if let Some(redis_srv) = crate::redis_service::find_redis_binary().filter(|p| p.is_file()) {
            tools.insert("redis-server".to_string(), redis_srv.to_string_lossy().to_string());
            let cli_cand = crate::redis_service::redis_base_dir().join("redis-cli.exe");
            let cli = if cli_cand.is_file() {
                Some(cli_cand)
            } else {
                redis_srv
                    .parent()
                    .map(|d| d.join("redis-cli.exe"))
                    .filter(|p| p.is_file())
            };
            if let Some(cli_bin) = cli {
                tools.insert("redis-cli".to_string(), cli_bin.to_string_lossy().to_string());
            }
        }
        if let Some(cf) = crate::tunnels::find_cloudflared_binary().filter(|p| p.is_file()) {
            tools.insert("cloudflared".to_string(), cf.to_string_lossy().to_string());
        }
        if let Some(mk) = crate::ssl::find_mkcert_binary().filter(|p| p.is_file()) {
            tools.insert("mkcert".to_string(), mk.to_string_lossy().to_string());
        }
        crate::modules::collect_installed_cli_shims(&mut tools);

        let active_port = self.get_router_config().active_port;
        let ssl_port = self.get_ssl_port();
        let sites_list = self.list_sites();
        let mut sites = Vec::with_capacity(sites_list.len());
        for s in sites_list {
            let s_dir = self.site_dir(&s);
            let db_name = crate::wordpress::read_wp_mysql_db_name(&s_dir);
            let url = Self::format_site_url_with_ports(&s.domain, s.ssl_enabled, active_port, ssl_port);
            sites.push(SiteRuntimeEntry {
                id: s.id,
                domain: s.domain,
                runtime: s.runtime,
                php_version: s.php_version,
                php_preset: s.php_preset,
                document_root: s_dir.to_string_lossy().to_string(),
                url,
                db_name,
            });
        }

        RuntimeManifest {
            schema_version: 1,
            updated_at: chrono::Utc::now().to_rfc3339(),
            dockpanel_dir: root.to_string_lossy().to_string(),
            shims_dir: shims_dir.to_string_lossy().to_string(),
            path_exposed,
            api_port,
            api_url,
            default_php_version: default_php,
            php,
            mariadb: MariadbRuntimeEntry {
                installed: mdb_installed,
                running: mdb_port.is_some(),
                host: "127.0.0.1".to_string(),
                port: mdb_port.unwrap_or(3306),
                user: "root".to_string(),
                password: String::new(),
                client_bin: client_bin.map(|p| p.to_string_lossy().to_string()),
                dump_bin: dump_bin.map(|p| p.to_string_lossy().to_string()),
                data_dir: self.get_mariadb_data_dir().to_string_lossy().to_string(),
            },
            tools,
            sites,
        }
    }

    pub fn sync_agent_exposure(&self) -> Result<(dockpanel_runtime::RuntimeManifest, Vec<String>), String> {
        let root = self.agent_runtime_root();
        let manifest_path = dockpanel_runtime::runtime_manifest_path(&root);
        let shims_dir = dockpanel_runtime::shims_dir_path(&root);
        let manifest = self.build_runtime_manifest();
        dockpanel_runtime::write_manifest(&manifest_path, &manifest)?;
        let _ = dockpanel_runtime::sync_agent_skill_file(
            &root,
            include_str!("../../../skills/dockpanel-cli/SKILL.md"),
        );
        let cli_exe = self.find_dockpanel_cli_exe();
        let created = dockpanel_runtime::sync_agent_shims(&shims_dir, cli_exe.as_deref(), &manifest)?;
        #[cfg(not(test))]
        {
            let _ = dockpanel_runtime::sync_windows_user_path(&shims_dir, manifest.path_exposed);
        }
        Ok((manifest, created))
    }

    /// Terminates stale PHP built-in server processes pointing at `sites_dir` left over from previous sessions.
    pub fn cleanup_orphan_php_workers(&self) {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            const PS_SCRIPT: &str = "Get-CimInstance Win32_Process -Filter \"Name='php.exe'\" -ErrorAction SilentlyContinue | Where-Object { $_.CommandLine -and $_.CommandLine.IndexOf($env:DP_SITES_DIR, [StringComparison]::OrdinalIgnoreCase) -ge 0 } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }";
            let _ = std::process::Command::new("powershell.exe")
                .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", PS_SCRIPT])
                .env("DP_SITES_DIR", &self.sites_dir)
                .creation_flags(CREATE_NO_WINDOW)
                .output();
        }
    }

    pub async fn restart_site_router(&self, port: u16) -> bool {
        let mut handle_guard = self.router_handle.lock().await;
        if let Some(old_handle) = handle_guard.take() {
            old_handle.abort();
            let _ = old_handle.await;
        }
        let (handle, rx) = crate::router::start_site_router_checked(Arc::new(self.clone()), port);
        let bound = rx.await.unwrap_or(false);
        if bound {
            *handle_guard = Some(handle);
        } else {
            handle.abort();
        }
        bound
    }

    pub async fn restart_ssl_router(&self, port: u16) -> bool {
        let mut handle_guard = self.ssl_router_handle.lock().await;
        if let Some(old_handle) = handle_guard.take() {
            old_handle.abort();
            let _ = old_handle.await;
        }
        let (handle, rx) = crate::router::start_ssl_site_router_checked(Arc::new(self.clone()), port);
        let bound = rx.await.unwrap_or(false);
        if bound {
            *handle_guard = Some(handle);
            self.set_ssl_port(Some(port));
        } else {
            handle.abort();
        }
        bound
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_router_config_state_lifecycle() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_test_{}", uuid::Uuid::new_v4()));
        let config_dir = temp_dir.join("config");
        let sites_dir = temp_dir.join("sites");
        let state = AppState::new_with_dirs(config_dir.clone(), sites_dir);

        // Default config
        let cfg = state.get_router_config();
        assert_eq!(cfg.preferred_port, 80);
        assert_eq!(cfg.active_port, 80);

        // Mutate port
        state.set_router_port(8080);
        let updated = state.get_router_config();
        assert_eq!(updated.preferred_port, 80);
        assert_eq!(updated.active_port, 8080);

        // Check persisted file
        let file = config_dir.join("router_config.json");
        assert!(file.exists());
        let content = fs::read_to_string(file).unwrap();
        let loaded: RouterConfig = serde_json::from_str(&content).unwrap();
        assert_eq!(loaded.active_port, 8080);

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_worker_port_state_lifecycle() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_worker_test_{}", uuid::Uuid::new_v4()));
        let config_dir = temp_dir.join("config");
        let sites_dir = temp_dir.join("sites");
        let state = AppState::new_with_dirs(config_dir, sites_dir);

        assert_eq!(state.get_site_worker_port("mysite.test"), None);

        state.set_site_worker_port("mysite.test", 9001);
        assert_eq!(state.get_site_worker_port("mysite.test"), Some(9001));
        // Case-insensitive check
        assert_eq!(state.get_site_worker_port("MYSITE.TEST"), Some(9001));

        state.remove_site_worker_port("mysite.test");
        assert_eq!(state.get_site_worker_port("mysite.test"), None);

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_site_start_stop_lifecycle() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_lifecycle_test_{}", uuid::Uuid::new_v4()));
        let config_dir = temp_dir.join("config");
        let sites_dir = temp_dir.join("sites");
        let state = AppState::new_with_dirs(config_dir, sites_dir);

        let site = state.create_site("lifecycle-test.local", Some("8.3")).unwrap();
        assert_eq!(site.status, "active");

        let stopped = state.stop_site(&site.id).expect("Should stop site");
        assert_eq!(stopped.status, "stopped");
        assert_eq!(state.get_site(&site.id).unwrap().status, "stopped");

        let started = state.start_site(&site.id).expect("Should start site");
        assert_eq!(started.status, "active");
        assert_eq!(state.get_site(&site.id).unwrap().status, "active");

        let _ = state.stop_site(&site.id);
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_find_php_binary() {
        let php = find_php_binary(Some("8.3"));
        if let Some(path) = php {
            assert!(path.exists());
            assert!(path.to_string_lossy().to_lowercase().contains("php"));
        }
    }

    #[test]
    fn test_reconcile_active_sites() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_reconcile_test_{}", uuid::Uuid::new_v4()));
        let config_dir = temp_dir.join("config");
        let sites_dir = temp_dir.join("sites");
        let state = AppState::new_with_dirs(config_dir, sites_dir);

        let site = state.create_site("reconcile-test.local", Some("8.3")).unwrap();
        assert_eq!(site.status, "active");

        // Stop worker manually without changing status
        state.stop_domain_workers("reconcile-test.local");
        assert_eq!(state.get_site_worker_port("reconcile-test.local"), None);

        // Reconcile should restart the worker if PHP is present
        state.reconcile_active_sites();
        if find_php_binary(Some("8.3")).is_some() {
            assert!(state.get_site_worker_port("reconcile-test.local").is_some());
        }

        let _ = state.stop_site(&site.id);
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_site_delete_lifecycle() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_delete_test_{}", uuid::Uuid::new_v4()));
        let config_dir = temp_dir.join("config");
        let sites_dir = temp_dir.join("sites");
        let state = AppState::new_with_dirs(config_dir, sites_dir);

        let site = state.create_site("delete-test.local", Some("8.3")).unwrap();
        assert!(state.get_site(&site.id).is_some());

        assert!(state.delete_site(&site.id));
        assert!(state.get_site(&site.id).is_none());
        assert!(!state.delete_site(&site.id));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_create_site_rejects_invalid_and_traversal_domains() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_domain_val_{}", uuid::Uuid::new_v4()));
        let config_dir = temp_dir.join("config");
        let sites_dir = temp_dir.join("sites");
        let state = AppState::new_with_dirs(config_dir, sites_dir.clone());

        for bad in ["../escape", "..\\escape", "foo/bar", "foo..bar", "", "bad domain.test", "-bad.test"] {
            assert!(state.create_site(bad, Some("8.3")).is_err(), "Expected error for {}", bad);
        }
        assert!(state.list_sites().is_empty());
        assert!(!temp_dir.join("escape").exists());
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_restart_site_router_returns_bind_status_and_releases_socket() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_router_restart_{}", uuid::Uuid::new_v4()));
        let config_dir = temp_dir.join("config");
        let sites_dir = temp_dir.join("sites");
        let state = AppState::new_with_dirs(config_dir, sites_dir);

        let p1 = find_available_loopback_port().unwrap();
        assert!(state.restart_site_router(p1).await);

        // Restarting onto the same port should cleanly release and rebind
        assert!(state.restart_site_router(p1).await);

        // Attempting to restart onto an occupied port should return false
        let occ = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let occ_port = occ.local_addr().unwrap().port();
        assert!(!state.restart_site_router(occ_port).await);
        drop(occ);

        if let Some(h) = state.router_handle.lock().await.take() {
            h.abort();
        }
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_local_site_defaults_runtime_and_enabled() {
        let legacy_json = r#"{"id":"1","domain":"domain.local","php_version":"8.3","document_root":"C:\\sites\\domain.local","status":"active","created_at":"2026-01-01T00:00:00Z","ssl_enabled":true}"#;
        let site: LocalSite = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(site.runtime, "php");
        assert!(site.enabled);
        assert_eq!(site.max_upload_mb, 64);
        assert_eq!(site.php_memory_mb, 256);
        assert_eq!(site.php_max_workers, 4);
    }

    #[test]
    fn test_custom_root_site_and_disk_cleanup() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_custom_root_{}", uuid::Uuid::new_v4()));
        let config_dir = temp_dir.join("config");
        let sites_dir = temp_dir.join("sites");
        let custom_root = temp_dir.join("custom_websites").join("my-custom.test");
        let state = AppState::new_with_dirs(config_dir, sites_dir);

        assert!(state.create_site_with_root("rel.test", Some("8.3"), Some("relative/folder")).is_err());

        let custom_str = custom_root.to_string_lossy().to_string();
        let site = state
            .create_site_with_root("my-custom.test", Some("8.3"), Some(&custom_str))
            .unwrap();
        assert_eq!(std::path::PathBuf::from(&site.document_root), custom_root);
        assert!(custom_root.join("index.php").exists() || custom_root.join("index.html").exists());

        std::fs::write(custom_root.join("extra.txt"), "cleanup-me").unwrap();
        assert!(state.delete_site(&site.id));
        assert!(!custom_root.exists(), "Deleting a site must remove its document root folder from disk");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_create_node_site_scaffolds_starter_app() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_node_site_{}", uuid::Uuid::new_v4()));
        let config_dir = temp_dir.join("config");
        let sites_dir = temp_dir.join("sites");
        let state = AppState::new_with_dirs(config_dir, sites_dir.clone());

        let site = state
            .create_site_with_options("mynode.test", Some("node"), None, None, Some("node server.js"), None)
            .unwrap();
        assert_eq!(site.runtime, "node");
        assert_eq!(site.app_command.as_deref(), Some("node server.js"));

        let site_dir = sites_dir.join("mynode.test");
        assert!(site_dir.join("package.json").is_file());
        assert!(site_dir.join("server.js").is_file());
        assert!(!site_dir.join("index.html").exists());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_php_proxy_shim_and_per_site_log_paths() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_shim_{}", uuid::Uuid::new_v4()));
        let config_dir = temp_dir.join("config");
        let sites_dir = temp_dir.join("sites");
        let state = AppState::new_with_dirs(config_dir.clone(), sites_dir);

        let shim = state.ensure_php_proxy_shim().expect("shim should be created");
        assert!(shim.is_file());
        let content = std::fs::read_to_string(&shim).unwrap();
        assert!(content.contains("HTTP_X_FORWARDED_PROTO"));
        assert!(content.contains("$_SERVER['HTTPS'] = 'on'"));
        assert!(content.contains("$_SERVER['SERVER_PORT'] = '443'"));

        assert_eq!(
            state.php_error_log_path("Example.Local"),
            config_dir.join("logs").join("example.local.php_errors.log")
        );
        assert_eq!(
            state.access_log_path("Example.Local"),
            config_dir.join("logs").join("example.local.access.log")
        );
        state.append_site_access_log("Example.Local", "HTTPS GET / -> 200 [3ms]");
        let access_txt = std::fs::read_to_string(state.access_log_path("Example.Local")).unwrap();
        assert!(access_txt.contains("HTTPS GET / -> 200 [3ms]"));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_round_robin_worker_ports_and_limits_clamping() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_rr_{}", uuid::Uuid::new_v4()));
        let state = AppState::new_with_dirs(temp_dir.join("config"), temp_dir.join("sites"));

        state.set_site_worker_ports("pool.test", vec![9001, 9002, 9003]);
        assert_eq!(state.get_site_worker_ports("pool.test"), vec![9001, 9002, 9003]);

        let picks: Vec<u16> = (0..6)
            .filter_map(|_| state.get_site_worker_port("pool.test"))
            .collect();
        assert_eq!(picks, vec![9001, 9002, 9003, 9001, 9002, 9003]);

        let site = state.create_site("limits.test", Some("8.3")).unwrap();
        let updated = state
            .update_site_limits(&site.id, Some(99999), Some(8), Some(99))
            .unwrap();
        assert_eq!(updated.max_upload_mb, 10240);
        assert_eq!(updated.php_memory_mb, 32);
        assert_eq!(updated.php_max_workers, 8);

        let _ = state.stop_site(&site.id);
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_load_site_env_vars_parses_comments_and_quotes() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_env_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        std::fs::write(
            temp_dir.join(".env"),
            "# Comment line\nAPP_ENV=local\nexport DB_PASS=\"s3cr3t=val\"\nSINGLE='quoted'\n\nEMPTY=\n",
        )
        .unwrap();

        let vars = AppState::load_site_env_vars(&temp_dir);
        assert_eq!(
            vars,
            vec![
                ("APP_ENV".to_string(), "local".to_string()),
                ("DB_PASS".to_string(), "s3cr3t=val".to_string()),
                ("SINGLE".to_string(), "quoted".to_string()),
                ("EMPTY".to_string(), "".to_string()),
            ]
        );
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_site_traffic_stats_and_metrics_history() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_stats_{}", uuid::Uuid::new_v4()));
        let state = AppState::new_with_dirs(temp_dir.join("config"), temp_dir.join("sites"));

        state.record_site_traffic("stats.test", "/", 200, 1024 * 512, "127.0.0.1");
        state.record_site_traffic("stats.test", "/about", 404, 1024 * 512, "127.0.0.2");
        state.record_site_traffic("stats.test", "/", 200, 1024, "127.0.0.1");

        let stats = state.get_site_traffic_stats("stats.test");
        assert_eq!(stats["requests"], 3);
        assert_eq!(stats["unique_ips"], 2);
        assert_eq!(stats["status_codes"]["200"], 2);
        assert_eq!(stats["status_codes"]["404"], 1);
        assert_eq!(stats["top_pages"][0]["path"], "/");
        assert_eq!(stats["top_pages"][0]["count"], 2);

        for i in 0..130 {
            state.push_metrics_point(serde_json::json!({ "cpu": i, "mem": 50, "disk": 40, "time": "12:00:00" }));
        }
        let hist = state.get_metrics_history();
        assert_eq!(hist.len(), 120);
        assert_eq!(hist[0]["cpu"], 10);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_shared_db_guard_protects_original_database_on_clone_delete() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_shared_db_{}", uuid::Uuid::new_v4()));
        let state = AppState::new_with_dirs(temp_dir.join("config"), temp_dir.join("sites"));

        let orig = state.create_site("orig.local", Some("8.3")).unwrap();
        let orig_dir = state.site_dir(&orig);
        fs::create_dir_all(orig_dir.join("wp-includes")).unwrap();
        fs::write(orig_dir.join("wp-includes/version.php"), "<?php $wp_version = '6.7';\n").unwrap();
        fs::write(
            orig_dir.join("wp-config.php"),
            "<?php\ndefine('DB_NAME', 'shared_wp_db');\n",
        )
        .unwrap();

        let clone = state.create_site("clone.local", Some("8.3")).unwrap();
        let clone_dir = state.site_dir(&clone);
        fs::create_dir_all(clone_dir.join("wp-includes")).unwrap();
        fs::write(clone_dir.join("wp-includes/version.php"), "<?php $wp_version = '6.7';\n").unwrap();
        fs::write(
            clone_dir.join("wp-config.php"),
            "<?php\ndefine('DB_NAME', 'shared_wp_db');\n",
        )
        .unwrap();

        assert!(state.is_mariadb_db_used_by_any_site("shared_wp_db"));
        // After deleting the clone, orig.local still references 'shared_wp_db'
        assert!(state.delete_site(&clone.id));
        assert!(state.is_mariadb_db_used_by_any_site("shared_wp_db"));

        // After deleting orig.local too, nothing references 'shared_wp_db'
        assert!(state.delete_site(&orig.id));
        assert!(!state.is_mariadb_db_used_by_any_site("shared_wp_db"));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_clone_site_db_naming_isolation_env_and_rollback_safety() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_clone_pow_{}", uuid::Uuid::new_v4()));
        let sites_root = temp_dir.join("sites");
        let state = AppState::new_with_dirs(temp_dir.join("config"), sites_root.clone());

        // 1. Validate 64-char MySQL identifier clamping & uniqueness
        let long_dom = "very-long-staging-subdomain-name.with-many-segments.example-local.test";
        let cand1 = AppState::pick_unique_mariadb_name(long_dom, "wp", None, &[]).unwrap();
        assert!(cand1.len() <= 64 && cand1.ends_with("_wp"));
        let cand2 = AppState::pick_unique_mariadb_name(long_dom, "wp", None, &[cand1.clone()]).unwrap();
        assert!(cand2.len() <= 64 && cand2.ends_with("_2"));
        assert!(AppState::pick_unique_mariadb_name(long_dom, "wp", Some("mysql"), &[]).is_err());

        // 2. Standalone SQLite + .env app cloning keeps files & DB completely independent
        let app = state.create_site("laravelapp.local", Some("8.3")).unwrap();
        let app_dir = state.site_dir(&app);
        let db_dir = crate::databases::databases_dir_for(&sites_root);
        fs::create_dir_all(&db_dir).unwrap();
        let src_sqlite = db_dir.join("laravel_main.sqlite");
        fs::write(&src_sqlite, b"SQLite format 3\0orig").unwrap();
        fs::create_dir_all(app_dir.join("storage/logs")).unwrap();
        fs::write(app_dir.join("storage/logs/laravel.log"), "ignore me").unwrap();
        fs::write(app_dir.join("index.php"), "<?php echo 'parent';").unwrap();
        fs::write(app_dir.join(".htaccess"), "RewriteCond %{HTTP_HOST} ^laravelapp\\.local$\n").unwrap();
        fs::write(
            app_dir.join(".env"),
            format!(
                "APP_URL=https://laravelapp.local\nDB_CONNECTION=sqlite\nDB_DATABASE=\"{}\"\n",
                src_sqlite.display()
            ),
        )
        .unwrap();

        let cloned = state
            .clone_site_with_options(
                &app.id,
                CloneSiteOptions {
                    domain: "clone-laravel.local".to_string(),
                    db_mode: "clone".to_string(),
                    rewrite_urls: true,
                    skip_caches: true,
                    custom_db_name: None,
                },
            )
            .expect("SQLite/.env clone should succeed");

        let clone_dir = state.site_dir(&cloned.site);
        let cloned_env = fs::read_to_string(clone_dir.join(".env")).unwrap();
        assert!(cloned_env.contains("clone-laravel.local"));
        assert!(!cloned_env.contains("laravel_main.sqlite"));
        assert!(cloned.clone_summary.target_db.is_some());
        let cloned_sqlite = db_dir.join(cloned.clone_summary.target_db.unwrap());
        assert!(cloned_sqlite.is_file());
        assert!(!clone_dir.join("storage/logs/laravel.log").exists());
        assert!(fs::read_to_string(clone_dir.join(".htaccess"))
            .unwrap()
            .contains("clone-laravel"));

        // Modifying & deleting clone must leave parent files & DB untouched
        fs::write(clone_dir.join("index.php"), "<?php echo 'mutated clone';").unwrap();
        assert_eq!(fs::read_to_string(app_dir.join("index.php")).unwrap(), "<?php echo 'parent';");
        assert!(state.delete_site(&cloned.site.id));
        assert!(app_dir.join(".env").is_file());
        assert!(src_sqlite.is_file());

        // 3. When a WP site uses MariaDB and MariaDB is unavailable, db_mode="clone"
        // MUST abort and roll back cleanly instead of leaving a clone linked to the parent DB.
        let wp = state.create_site("wp-parent.local", Some("8.3")).unwrap();
        let wp_dir = state.site_dir(&wp);
        fs::create_dir_all(wp_dir.join("wp-includes")).unwrap();
        fs::write(wp_dir.join("wp-includes/version.php"), "<?php $wp_version = '6.7';\n").unwrap();
        fs::write(wp_dir.join("wp-config.php"), "<?php\ndefine('DB_NAME', 'parent_live_wp');\n").unwrap();
        assert!(state.is_mariadb_db_used_by_any_site("parent_live_wp"));

        let err = state.clone_site("wp-parent.local", "wp-abort.local").unwrap_err();
        assert!(err.contains("MariaDB is not running") || err.contains("MariaDB"));
        assert!(state.get_site("wp-abort.local").is_none());
        assert!(!sites_root.join("wp-abort.local").exists());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_milestone3_duplicate_domain_docroot_clone_runtime_and_db_metadata() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_m3_{}", uuid::Uuid::new_v4()));
        let state = AppState::new_with_dirs(temp_dir.join("config"), temp_dir.join("sites"));

        // 1. Duplicate domain is rejected instead of overwriting existing site
        let first = state.create_site("dup-check.test", Some("8.3")).unwrap();
        let dup_err = state.create_site("dup-check.test", Some("8.4")).unwrap_err();
        assert!(dup_err.contains("already exists"), "unexpected error: {dup_err}");
        assert_eq!(state.get_site(&first.id).unwrap().php_version, "8.3");

        // 2. effective_php_doc_root resolves Drupal web/ and Magento pub/
        let mut drupal_site = state.create_site("drupal-doc.test", Some("8.3")).unwrap();
        drupal_site.php_preset = Some("drupal".to_string());
        let drupal_dir = state.site_dir(&drupal_site);
        fs::create_dir_all(drupal_dir.join("web")).unwrap();
        fs::write(drupal_dir.join("web/index.php"), "<?php").unwrap();
        assert_eq!(state.effective_php_doc_root(&drupal_site), drupal_dir.join("web"));

        let mut magento_site = state.create_site("magento-doc.test", Some("8.3")).unwrap();
        magento_site.php_preset = Some("magento".to_string());
        let magento_dir = state.site_dir(&magento_site);
        fs::create_dir_all(magento_dir.join("pub")).unwrap();
        fs::write(magento_dir.join("pub/index.php"), "<?php").unwrap();
        assert_eq!(state.effective_php_doc_root(&magento_site), magento_dir.join("pub"));

        // 3. clone_site_with_options preserves runtime & app_command
        let node_site = state
            .create_site_with_options(
                "node-src.test",
                Some("node"),
                Some("8.3"),
                None,
                Some("npm run start"),
                None,
            )
            .unwrap();
        let node_clone = state
            .clone_site_with_options(
                &node_site.id,
                CloneSiteOptions {
                    domain: "node-copy.test".to_string(),
                    db_mode: "none".to_string(),
                    rewrite_urls: false,
                    skip_caches: true,
                    custom_db_name: None,
                },
            )
            .unwrap();
        assert_eq!(node_clone.site.runtime, "node");
        assert_eq!(node_clone.site.app_command.as_deref(), Some("npm run start"));

        // 4. DB site link & user persist to sites.json, while session passwords stay memory-only
        state.set_db_site_link("mariadb:appdb", Some(&first.id));
        state.set_db_user_and_session_password("mariadb:appdb", "dp_appdb", "supersecret123456");
        assert_eq!(
            state.get_db_site_links().get("mariadb:appdb").map(String::as_str),
            Some(first.id.as_str())
        );
        assert_eq!(state.get_db_user("mariadb:appdb").as_deref(), Some("dp_appdb"));
        assert_eq!(
            state.get_db_session_password("mariadb:appdb").as_deref(),
            Some("supersecret123456")
        );
        let persisted = fs::read_to_string(temp_dir.join("config").join("sites.json")).unwrap();
        assert!(persisted.contains("dp_appdb"));
        assert!(!persisted.contains("supersecret123456"));

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_module_install_guard_prevents_concurrent_and_releases_on_drop() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_mod_guard_{}", uuid::Uuid::new_v4()));
        let state = AppState::new_with_dirs(temp_dir.join("config"), temp_dir.join("sites"));

        {
            let (guard, cancel_flag) = state
                .try_acquire_module_install("php:8.4", "job-1")
                .expect("first lock acquisition should succeed");
            assert!(!cancel_flag.load(Ordering::SeqCst));

            // Concurrent acquisition for the same module must fail
            let dup = state.try_acquire_module_install("php:8.4", "job-2");
            assert!(dup.is_err());
            assert!(dup.err().unwrap().contains("already in progress"));

            // Different module ID can run concurrently
            let (_other_guard, _) = state
                .try_acquire_module_install("redis", "job-3")
                .expect("different module should acquire cleanly");

            // Cancelling job-1 flips its AtomicBool
            assert_eq!(state.cancel_module_install("job-1"), Some(true));
            assert!(cancel_flag.load(Ordering::SeqCst));
            drop(guard);
        }

        // After drop, lock and cancel flag are released so re-acquisition succeeds
        assert_eq!(state.cancel_module_install("job-1"), None);
        let (_reacquired, _) = state
            .try_acquire_module_install("php:8.4", "job-4")
            .expect("lock should be released on Drop");

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_rename_site_updates_returned_pre_rename_backup_filename() {
        let temp_dir =
            std::env::temp_dir().join(format!("dockpanel_rename_bk_{}", uuid::Uuid::new_v4()));
        let sites_dir = temp_dir.join("sites");
        let state = AppState::new_with_dirs(temp_dir.join("config"), sites_dir.clone());

        let old_domain = "bk-old.test";
        let new_domain = "bk-new.test";
        let site = state.create_site(old_domain, Some("8.3")).unwrap();
        let site_dir = state.site_dir(&site);
        fs::write(site_dir.join("index.php"), "<?php echo 'ok';").unwrap();

        let outcome = state
            .rename_site_domain_safe(
                &site.id,
                RenameSiteRequest {
                    new_domain: new_domain.to_string(),
                    create_backup: Some(true),
                    move_directory: Some(true),
                    rewrite_urls: Some(false),
                    regenerate_ssl: Some(false),
                },
            )
            .expect("rename with pre-rename backup should succeed");

        let returned_name = outcome
            .backup_filename
            .expect("create_backup=true must return backup_filename");
        assert!(
            returned_name.starts_with(&format!("{new_domain}-")),
            "returned backup_filename '{returned_name}' must reflect renamed prefix '{new_domain}-'"
        );
        let new_backup_path =
            crate::backups::site_backups_dir_for(&sites_dir, new_domain).join(&returned_name);
        assert!(
            new_backup_path.is_file(),
            "renamed backup file must exist at {}",
            new_backup_path.display()
        );

        let _ = fs::remove_dir_all(&temp_dir);
    }
}


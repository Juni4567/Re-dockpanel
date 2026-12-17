use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::component_updates::{
    extract_version, is_newer_version, sibling_with_suffix, swap_dir_with_rollback,
    verify_executable_exits_zero, verify_pe_executable, verify_php_or_phar_file,
    ComponentUpdateItem, UpstreamComponentsCatalog,
};
use crate::downloads::{
    download_with_progress_cancellable, format_mb, parse_checksum_manifest, verify_file_sha256,
    DownloadProgress,
};
use crate::state::AppState;

const MODULE_LOG_MAX_BYTES: u64 = 5 * 1024 * 1024;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

/// Metadata describing one of DockPanel Desktop's portable Windows open-source modules.
#[derive(Debug, Clone, Copy)]
pub struct PortableModuleSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub category: &'static str,
    pub description: &'static str,
    pub size_mb: u64,
    pub requires: &'static [&'static str],
    pub is_service: bool,
    pub default_port: Option<u16>,
    pub has_web_ui: bool,
    pub release_url: &'static str,
}

/// Static registry of all 12 portable Windows tools managed by DockPanel Desktop.
pub const PORTABLE_MODULE_SPECS: &[PortableModuleSpec] = &[
    PortableModuleSpec {
        id: "nodejs",
        name: "Node.js LTS",
        category: "runtimes",
        description: "Portable Node.js LTS runtime with npm & npx for JS/TS apps and build tools.",
        size_mb: 32,
        requires: &[],
        is_service: false,
        default_port: None,
        has_web_ui: false,
        release_url: "https://nodejs.org/en/download",
    },
    PortableModuleSpec {
        id: "bun",
        name: "Bun",
        category: "runtimes",
        description: "All-in-one fast JavaScript & TypeScript runtime, bundler, and package manager.",
        size_mb: 36,
        requires: &[],
        is_service: false,
        default_port: None,
        has_web_ui: false,
        release_url: "https://github.com/oven-sh/bun/releases",
    },
    PortableModuleSpec {
        id: "git",
        name: "Git (MinGit)",
        category: "devtools",
        description: "Portable MinGit distribution for Git repositories, Composer, and deployments.",
        size_mb: 48,
        requires: &[],
        is_service: false,
        default_port: None,
        has_web_ui: false,
        release_url: "https://github.com/git-for-windows/git/releases",
    },
    PortableModuleSpec {
        id: "go",
        name: "Go",
        category: "runtimes",
        description: "Official portable Go compiler, toolchain, and standard library.",
        size_mb: 145,
        requires: &[],
        is_service: false,
        default_port: None,
        has_web_ui: false,
        release_url: "https://go.dev/dl/",
    },
    PortableModuleSpec {
        id: "uv",
        name: "uv (Python Manager)",
        category: "devtools",
        description: "Fast Python interpreter, virtualenv, pip, and uvx tool manager.",
        size_mb: 20,
        requires: &[],
        is_service: false,
        default_port: None,
        has_web_ui: false,
        release_url: "https://github.com/astral-sh/uv/releases",
    },
    PortableModuleSpec {
        id: "postgres",
        name: "PostgreSQL",
        category: "databases",
        description: "Portable PostgreSQL relational SQL database server with psql & pg_dump.",
        size_mb: 240,
        requires: &[],
        is_service: true,
        default_port: Some(5432),
        has_web_ui: false,
        release_url: "https://www.postgresql.org/download/windows/",
    },
    PortableModuleSpec {
        id: "meilisearch",
        name: "Meilisearch",
        category: "caching",
        description: "Fast full-text search engine with local HTTP dashboard and REST API.",
        size_mb: 45,
        requires: &[],
        is_service: true,
        default_port: Some(7700),
        has_web_ui: true,
        release_url: "https://github.com/meilisearch/meilisearch/releases",
    },
    PortableModuleSpec {
        id: "minio",
        name: "MinIO Object Storage",
        category: "devtools",
        description: "S3-compatible local object storage server with web console (dockpanel / dockpanel-local).",
        size_mb: 95,
        requires: &[],
        is_service: true,
        default_port: Some(9000),
        has_web_ui: true,
        release_url: "https://min.io/download",
    },
    PortableModuleSpec {
        id: "sqlite3",
        name: "SQLite3 CLI",
        category: "databases",
        description: "Official SQLite command-line shell for inspecting and managing .sqlite databases.",
        size_mb: 5,
        requires: &[],
        is_service: false,
        default_port: None,
        has_web_ui: false,
        release_url: "https://www.sqlite.org/download.html",
    },
    PortableModuleSpec {
        id: "mailpit",
        name: "Mailpit",
        category: "devtools",
        description: "Local email testing SMTP server and web inbox (SMTP :1026, Web UI :8025).",
        size_mb: 18,
        requires: &[],
        is_service: true,
        default_port: Some(8025),
        has_web_ui: true,
        release_url: "https://github.com/axllent/mailpit/releases",
    },
    PortableModuleSpec {
        id: "phpmyadmin",
        name: "phpMyAdmin",
        category: "devtools",
        description: "Web administration interface for local MariaDB databases (auto-configured for root).",
        size_mb: 15,
        requires: &["php"],
        is_service: true,
        default_port: Some(8090),
        has_web_ui: true,
        release_url: "https://www.phpmyadmin.net/downloads/",
    },
    PortableModuleSpec {
        id: "caddy",
        name: "Caddy",
        category: "devtools",
        description: "Portable Caddy reverse-proxy & static file server CLI binary.",
        size_mb: 42,
        requires: &[],
        is_service: false,
        default_port: None,
        has_web_ui: false,
        release_url: "https://github.com/caddyserver/caddy/releases",
    },
];

/// Tracks how a supervised module process should be stopped cleanly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManagedStopMode {
    KillChild,
    PostgresPgCtl { data_dir: PathBuf, pg_ctl: PathBuf },
}

/// Live process metadata for a DockPanel-managed portable service module.
pub struct ManagedModuleProc {
    pub pid: u32,
    pub port: u16,
    pub secondary_port: Option<u16>,
    pub started_at: String,
    pub log_path: PathBuf,
    pub child: Option<Child>,
    pub stop_mode: ManagedStopMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeReleaseInfo {
    pub tag: String,
    pub version: String,
    pub filename: String,
    pub zip_url: String,
    pub shasums_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoReleaseInfo {
    pub version: String,
    pub filename: String,
    pub download_url: String,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SqliteReleaseInfo {
    pub version: String,
    pub filename: String,
    pub download_url: String,
    pub expected_size: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhpMyAdminReleaseInfo {
    pub version: String,
    pub filename: String,
    pub download_url: String,
    pub sha256: Option<String>,
}

/// Returns `%USERPROFILE%\DockPanel\bin`.
pub fn dockpanel_bin_dir() -> PathBuf {
    let base = std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into());
    PathBuf::from(base).join("DockPanel").join("bin")
}

/// Returns the canonical install directory for a portable module (`~/DockPanel/bin/node` for
/// Node.js so `state::find_node_binary()` discovers it automatically, or `~/DockPanel/bin/modules/<id>`).
pub fn module_install_dir(id: &str) -> PathBuf {
    if id == "nodejs" {
        dockpanel_bin_dir().join("node")
    } else {
        dockpanel_bin_dir().join("modules").join(id)
    }
}

/// Returns the persistent data directory for a portable module (`<config_dir>/module-data/<id>`).
pub fn module_data_dir(config_dir: &Path, id: &str) -> PathBuf {
    config_dir.join("module-data").join(id)
}

/// Returns `true` if `id` is one of the 12 portable module IDs.
pub fn is_portable_module_id(id: &str) -> bool {
    portable_module_spec(id).is_some()
}

/// Looks up metadata for one of the 12 portable modules.
pub fn portable_module_spec(id: &str) -> Option<&'static PortableModuleSpec> {
    PORTABLE_MODULE_SPECS.iter().find(|spec| spec.id == id)
}

/// Picks an available loopback port starting at `preferred..preferred+20`, falling back to ephemeral `0`.
pub fn pick_available_local_port(preferred: u16) -> u16 {
    pick_available_local_port_excluding(preferred, &[])
}

fn pick_available_local_port_excluding(preferred: u16, exclude: &[u16]) -> u16 {
    for offset in 0..20u16 {
        let Some(cand) = preferred.checked_add(offset) else {
            break;
        };
        if cand == 0 || exclude.contains(&cand) {
            continue;
        }
        if let Ok(listener) = TcpListener::bind(("127.0.0.1", cand)) {
            drop(listener);
            return cand;
        }
    }
    if let Ok(listener) = TcpListener::bind(("127.0.0.1", 0)) {
        if let Ok(addr) = listener.local_addr() {
            let p = addr.port();
            if !exclude.contains(&p) {
                return p;
            }
        }
    }
    preferred
}

fn is_port_accepting_tcp(port: u16) -> bool {
    TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_millis(250),
    )
    .is_ok()
}

fn apply_no_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

/// Returns the expected primary binary or entry path inside DockPanel's managed folder for `id`.
pub fn managed_module_entry_path(id: &str) -> PathBuf {
    let dir = module_install_dir(id);
    match id {
        "nodejs" => dir.join("node.exe"),
        "bun" => dir.join("bun.exe"),
        "git" => dir.join("cmd").join("git.exe"),
        "go" => dir.join("bin").join("go.exe"),
        "uv" => dir.join("uv.exe"),
        "postgres" => dir.join("bin").join("pg_ctl.exe"),
        "meilisearch" => dir.join("meilisearch.exe"),
        "minio" => dir.join("minio.exe"),
        "sqlite3" => dir.join("sqlite3.exe"),
        "mailpit" => dir.join("mailpit.exe"),
        "phpmyadmin" => dir.join("index.php"),
        "caddy" => dir.join("caddy.exe"),
        _ => dir,
    }
}

/// Populates `tools` with installed portable module CLI paths for `dockpanel-runtime` shim generation.
pub fn collect_installed_cli_shims(tools: &mut std::collections::BTreeMap<String, String>) {
    let candidates: &[(&str, PathBuf)] = &[
        ("node", module_install_dir("nodejs").join("node.exe")),
        ("npm", module_install_dir("nodejs").join("npm.cmd")),
        ("npx", module_install_dir("nodejs").join("npx.cmd")),
        ("bun", module_install_dir("bun").join("bun.exe")),
        ("git", module_install_dir("git").join("cmd").join("git.exe")),
        ("go", module_install_dir("go").join("bin").join("go.exe")),
        ("uv", module_install_dir("uv").join("uv.exe")),
        ("uvx", module_install_dir("uv").join("uvx.exe")),
        (
            "psql",
            module_install_dir("postgres").join("bin").join("psql.exe"),
        ),
        (
            "pg_dump",
            module_install_dir("postgres")
                .join("bin")
                .join("pg_dump.exe"),
        ),
        ("sqlite3", module_install_dir("sqlite3").join("sqlite3.exe")),
        ("caddy", module_install_dir("caddy").join("caddy.exe")),
        (
            "meilisearch",
            module_install_dir("meilisearch").join("meilisearch.exe"),
        ),
        ("minio", module_install_dir("minio").join("minio.exe")),
        ("mailpit", module_install_dir("mailpit").join("mailpit.exe")),
    ];
    for (shim_name, path) in candidates {
        if path.is_file() {
            tools.insert((*shim_name).to_string(), path.to_string_lossy().to_string());
        }
    }
}

fn detect_external_binary_for_module(id: &str) -> Option<PathBuf> {
    let managed = managed_module_entry_path(id);
    if managed.is_file() {
        return None;
    }
    match id {
        "nodejs" => crate::state::find_node_binary(),
        "git" => crate::git_repo::find_git_binary(),
        _ => None,
    }
}

fn detect_cli_version(exe: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new(exe);
    cmd.args(args);
    apply_no_window(&mut cmd);
    let out = cmd.output().ok()?;
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    extract_version(&combined)
}

fn extract_minio_version(raw: &str) -> Option<String> {
    let marker = "RELEASE.";
    if let Some(pos) = raw.find(marker) {
        let rest = &raw[pos + marker.len()..];
        let date_part: String = rest.chars().take(10).collect();
        let parts: Vec<&str> = date_part.split('-').collect();
        if parts.len() == 3
            && parts
                .iter()
                .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
        {
            return Some(format!("{}.{}.{}", parts[0], parts[1], parts[2]));
        }
    }
    extract_version(raw)
}

fn detect_phpmyadmin_version(dir: &Path) -> Option<String> {
    if let Ok(pkg) = fs::read_to_string(dir.join("package.json")) {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&pkg) {
            if let Some(v) = val
                .get("version")
                .and_then(|s| s.as_str())
                .and_then(extract_version)
            {
                return Some(v);
            }
        }
    }
    if let Ok(readme) = fs::read_to_string(dir.join("README")) {
        for line in readme.lines().take(20) {
            if line.to_ascii_lowercase().contains("version") {
                if let Some(v) = extract_version(line) {
                    return Some(v);
                }
            }
        }
    }
    None
}

fn detect_installed_module_version(id: &str, entry: &Path) -> Option<String> {
    match id {
        "nodejs" => detect_cli_version(entry, &["--version"]),
        "bun" => detect_cli_version(entry, &["--version"]),
        "git" => detect_cli_version(entry, &["--version"]),
        "go" => detect_cli_version(entry, &["version"]),
        "uv" => detect_cli_version(entry, &["--version"]),
        "postgres" => detect_cli_version(entry, &["--version"]),
        "meilisearch" => detect_cli_version(entry, &["--version"]),
        "minio" => {
            let mut cmd = Command::new(entry);
            cmd.arg("--version");
            apply_no_window(&mut cmd);
            let out = cmd.output().ok()?;
            let combined = format!(
                "{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            extract_minio_version(&combined)
        }
        "sqlite3" => detect_cli_version(entry, &["--version"]),
        "mailpit" => detect_cli_version(entry, &["version"]),
        "phpmyadmin" => entry.parent().and_then(detect_phpmyadmin_version),
        "caddy" => detect_cli_version(entry, &["version"]),
        _ => None,
    }
}

/// Parses `https://nodejs.org/dist/index.json` and picks the latest LTS release with `win-x64-zip`.
pub fn parse_nodejs_index_json(val: &serde_json::Value) -> Option<NodeReleaseInfo> {
    let entries = val.as_array()?;
    let mut best: Option<NodeReleaseInfo> = None;
    for item in entries {
        let is_lts = match item.get("lts") {
            Some(serde_json::Value::String(s)) => !s.trim().is_empty(),
            Some(serde_json::Value::Bool(b)) => *b,
            _ => false,
        };
        if !is_lts {
            continue;
        }
        let has_win_x64_zip = item
            .get("files")
            .and_then(|v| v.as_array())
            .is_some_and(|files| files.iter().any(|f| f.as_str() == Some("win-x64-zip")));
        if !has_win_x64_zip {
            continue;
        }
        let raw_ver = item.get("version").and_then(|v| v.as_str())?.trim();
        if raw_ver.is_empty() {
            continue;
        }
        let clean_ver = raw_ver.trim_start_matches('v').to_string();
        if extract_version(&clean_ver).is_none() {
            continue;
        }
        let tag = if raw_ver.starts_with('v') {
            raw_ver.to_string()
        } else {
            format!("v{raw_ver}")
        };
        let filename = format!("node-{tag}-win-x64.zip");
        let cand = NodeReleaseInfo {
            zip_url: format!("https://nodejs.org/dist/{tag}/{filename}"),
            shasums_url: format!("https://nodejs.org/dist/{tag}/SHASUMS256.txt"),
            tag,
            version: clean_ver,
            filename,
        };
        if best
            .as_ref()
            .is_none_or(|b| is_newer_version(&cand.version, &b.version))
        {
            best = Some(cand);
        }
    }
    best
}

/// Parses `https://go.dev/dl/?mode=json` and picks the latest stable `windows`/`amd64` `.zip` archive.
pub fn parse_go_dl_json(val: &serde_json::Value) -> Option<GoReleaseInfo> {
    let releases = val.as_array()?;
    let mut best: Option<GoReleaseInfo> = None;
    for rel in releases {
        if rel.get("stable").and_then(|v| v.as_bool()) != Some(true) {
            continue;
        }
        let rel_ver = rel
            .get("version")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .trim_start_matches("go");
        let Some(clean_ver) = extract_version(rel_ver) else {
            continue;
        };
        let Some(files) = rel.get("files").and_then(|v| v.as_array()) else {
            continue;
        };
        for f in files {
            let os = f.get("os").and_then(|v| v.as_str()).unwrap_or("");
            let arch = f.get("arch").and_then(|v| v.as_str()).unwrap_or("");
            let kind = f.get("kind").and_then(|v| v.as_str()).unwrap_or("");
            let filename = f
                .get("filename")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let sha256 = f
                .get("sha256")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            if os == "windows"
                && arch == "amd64"
                && kind == "archive"
                && filename.ends_with(".zip")
                && !filename.contains('/')
                && !filename.contains("..")
                && sha256.len() == 64
                && sha256.chars().all(|c| c.is_ascii_hexdigit())
            {
                let cand = GoReleaseInfo {
                    version: clean_ver.clone(),
                    filename: filename.to_string(),
                    download_url: format!("https://go.dev/dl/{filename}"),
                    sha256,
                };
                if best
                    .as_ref()
                    .is_none_or(|b| is_newer_version(&cand.version, &b.version))
                {
                    best = Some(cand);
                }
                break;
            }
        }
    }
    best
}

/// Parses `https://www.sqlite.org/download.html` `PRODUCT` CSV lines for `sqlite-tools-win-x64-*.zip`.
pub fn parse_sqlite_download_html(html: &str) -> Option<SqliteReleaseInfo> {
    for raw_line in html.lines() {
        let line = raw_line.trim();
        if !line.starts_with("PRODUCT,") {
            continue;
        }
        let parts: Vec<&str> = line.split(',').collect();
        if parts.len() < 3 {
            continue;
        }
        let rel_path = parts[2].trim().trim_start_matches('/');
        let lower = rel_path.to_ascii_lowercase();
        if lower.contains("sqlite-tools-win-x64-") && lower.ends_with(".zip") {
            let ver = extract_version(parts[1].trim()).or_else(|| extract_version(rel_path))?;
            let filename = Path::new(rel_path)
                .file_name()
                .and_then(|n| n.to_str())?
                .to_string();
            let expected_size = parts
                .get(3)
                .and_then(|s| s.trim().parse::<u64>().ok())
                .filter(|n| *n > 0);
            return Some(SqliteReleaseInfo {
                version: ver,
                filename,
                download_url: format!("https://www.sqlite.org/{rel_path}"),
                expected_size,
            });
        }
    }
    None
}

/// Parses a Git for Windows GitHub release body Markdown table or checksum block for `asset_name`'s SHA-256.
pub fn parse_git_release_body_sha256(body: &str, asset_name: &str) -> Option<String> {
    if let Some(h) = parse_checksum_manifest(body, asset_name).filter(|s| s.len() == 64) {
        return Some(h);
    }
    let needle = asset_name.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return None;
    }
    for line in body.lines() {
        if line.to_ascii_lowercase().contains(&needle) {
            for token in line.split(|c: char| !c.is_ascii_hexdigit()) {
                if token.len() == 64 {
                    return Some(token.to_ascii_lowercase());
                }
            }
        }
    }
    None
}

/// Parses `https://www.postgresql.org/versions.json` and returns supported `major.minor` strings newest-first.
pub fn parse_postgres_versions_json(val: &serde_json::Value) -> Vec<String> {
    let Some(arr) = val.as_array() else {
        return Vec::new();
    };
    let mut parsed: Vec<(u32, String)> = Vec::new();
    for item in arr {
        let supported = item
            .get("supported")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
            || item
                .get("current")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
        if !supported {
            continue;
        }
        let major_str = match item.get("major") {
            Some(serde_json::Value::String(s)) => s.trim().to_string(),
            Some(serde_json::Value::Number(n)) => n.to_string(),
            _ => continue,
        };
        let minor_str = match item.get("latestMinor") {
            Some(serde_json::Value::String(s)) => s.trim().to_string(),
            Some(serde_json::Value::Number(n)) => n.to_string(),
            _ => continue,
        };
        if let (Ok(maj), Ok(_min)) = (major_str.parse::<u32>(), minor_str.parse::<u32>()) {
            parsed.push((maj, format!("{major_str}.{minor_str}")));
        }
    }
    parsed.sort_by(|a, b| b.0.cmp(&a.0));
    parsed.into_iter().map(|(_, v)| v).collect()
}

/// Parses `https://www.phpmyadmin.net/downloads/list.json` and picks the latest stable `all-languages.zip`.
pub fn parse_phpmyadmin_list_json(val: &serde_json::Value) -> Option<PhpMyAdminReleaseInfo> {
    let releases = val.get("releases").and_then(|v| v.as_array())?;
    for rel in releases {
        let raw_ver = rel
            .get("version")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let lower_ver = raw_ver.to_ascii_lowercase();
        if raw_ver.is_empty()
            || lower_ver.contains("alpha")
            || lower_ver.contains("beta")
            || lower_ver.contains("rc")
            || lower_ver.contains("dev")
        {
            continue;
        }
        let Some(clean_ver) = extract_version(raw_ver) else {
            continue;
        };
        let Some(files) = rel.get("files").and_then(|v| v.as_array()) else {
            continue;
        };
        for f in files {
            let name = f.get("name").and_then(|v| v.as_str()).unwrap_or("").trim();
            let url = f.get("url").and_then(|v| v.as_str()).unwrap_or("").trim();
            if name.to_ascii_lowercase().ends_with("-all-languages.zip") && !url.is_empty() {
                let sha256 = f
                    .get("sha256")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit()));
                return Some(PhpMyAdminReleaseInfo {
                    version: clean_ver,
                    filename: name.to_string(),
                    download_url: url.to_string(),
                    sha256,
                });
            }
        }
    }
    None
}

#[derive(Debug, Clone)]
struct GitHubReleaseData {
    #[cfg_attr(test, allow(dead_code))]
    tag_name: String,
    #[cfg_attr(test, allow(dead_code))]
    html_url: String,
    body: String,
    assets: Vec<(String, String)>,
}

async fn fetch_github_release(
    client: &reqwest::Client,
    repo: &str,
) -> Result<GitHubReleaseData, String> {
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let resp = client
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("Failed querying GitHub release for {repo}: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!(
            "GitHub API returned HTTP {} for {repo}",
            resp.status()
        ));
    }
    let val: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("Invalid GitHub release JSON for {repo}: {e}"))?;
    let tag_name = val
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let html_url = val
        .get("html_url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let body = val
        .get("body")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let assets = val
        .get("assets")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|a| {
                    let name = a.get("name").and_then(|v| v.as_str())?.to_string();
                    let dl = a
                        .get("browser_download_url")
                        .and_then(|v| v.as_str())?
                        .to_string();
                    (!dl.trim().is_empty()).then_some((name, dl))
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(GitHubReleaseData {
        tag_name,
        html_url,
        body,
        assets,
    })
}

async fn fetch_text(client: &reqwest::Client, url: &str) -> Result<String, String> {
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("HTTP request failed for {url}: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {} from {url}", resp.status()));
    }
    resp.text()
        .await
        .map_err(|e| format!("Failed reading text from {url}: {e}"))
}

async fn fetch_json(client: &reqwest::Client, url: &str) -> Result<serde_json::Value, String> {
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("HTTP request failed for {url}: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {} from {url}", resp.status()));
    }
    resp.json::<serde_json::Value>()
        .await
        .map_err(|e| format!("Invalid JSON from {url}: {e}"))
}

/// Fetches latest `(version, release_url)` metadata for all 12 portable tools concurrently.
/// In `#[cfg(test)]`, never performs outbound HTTP requests.
pub async fn fetch_portable_upstream_catalog(
    client: &reqwest::Client,
) -> HashMap<String, (String, String)> {
    #[cfg(test)]
    {
        let _ = client;
        return HashMap::new();
    }
    #[cfg(not(test))]
    {
        let node_fut = async {
            let val = fetch_json(client, "https://nodejs.org/dist/index.json")
                .await
                .ok()?;
            let info = parse_nodejs_index_json(&val)?;
            Some((info.version, "https://nodejs.org/en/download".to_string()))
        };
        let go_fut = async {
            let val = fetch_json(client, "https://go.dev/dl/?mode=json")
                .await
                .ok()?;
            let info = parse_go_dl_json(&val)?;
            Some((info.version, "https://go.dev/dl/".to_string()))
        };
        let sqlite_fut = async {
            let html = fetch_text(client, "https://www.sqlite.org/download.html")
                .await
                .ok()?;
            let info = parse_sqlite_download_html(&html)?;
            Some((
                info.version,
                "https://www.sqlite.org/download.html".to_string(),
            ))
        };
        let pg_fut = async {
            let val = fetch_json(client, "https://www.postgresql.org/versions.json")
                .await
                .ok()?;
            let ver = parse_postgres_versions_json(&val).into_iter().next()?;
            Some((
                ver,
                "https://www.postgresql.org/download/windows/".to_string(),
            ))
        };
        let pma_fut = async {
            let val = fetch_json(client, "https://www.phpmyadmin.net/downloads/list.json")
                .await
                .ok()?;
            let info = parse_phpmyadmin_list_json(&val)?;
            Some((
                info.version,
                "https://www.phpmyadmin.net/downloads/".to_string(),
            ))
        };
        let gh_ver = |repo: &'static str| async move {
            let rel = fetch_github_release(client, repo).await.ok()?;
            let ver = extract_version(&rel.tag_name)?;
            Some((ver, rel.html_url))
        };
        let minio_fut = async {
            let rel = fetch_github_release(client, "minio/minio").await.ok()?;
            let ver = extract_minio_version(&rel.tag_name)?;
            Some((ver, rel.html_url))
        };

        let (node, bun, git, go, uv, pg, meili, minio, sqlite, mailpit, pma, caddy) = tokio::join!(
            node_fut,
            gh_ver("oven-sh/bun"),
            gh_ver("git-for-windows/git"),
            go_fut,
            gh_ver("astral-sh/uv"),
            pg_fut,
            gh_ver("meilisearch/meilisearch"),
            minio_fut,
            sqlite_fut,
            gh_ver("axllent/mailpit"),
            pma_fut,
            gh_ver("caddyserver/caddy"),
        );

        let mut out = HashMap::new();
        for (id, entry) in [
            ("nodejs", node),
            ("bun", bun),
            ("git", git),
            ("go", go),
            ("uv", uv),
            ("postgres", pg),
            ("meilisearch", meili),
            ("minio", minio),
            ("sqlite3", sqlite),
            ("mailpit", mailpit),
            ("phpmyadmin", pma),
            ("caddy", caddy),
        ] {
            if let Some(pair) = entry {
                out.insert(id.to_string(), pair);
            }
        }
        out
    }
}

/// Returns a map of currently running managed portable service IDs -> `(port, secondary_port)`.
pub fn snapshot_running_managed_modules(state: &AppState) -> HashMap<String, (u16, Option<u16>)> {
    let mut guard = state
        .managed_module_processes
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut dead_keys = Vec::new();
    let mut running = HashMap::new();

    for (id, proc_entry) in guard.iter_mut() {
        let alive = match (&mut proc_entry.child, &proc_entry.stop_mode) {
            (Some(child), _) => matches!(child.try_wait(), Ok(None)),
            (None, ManagedStopMode::PostgresPgCtl { data_dir, .. }) => {
                data_dir.join("postmaster.pid").is_file() && is_port_accepting_tcp(proc_entry.port)
            }
            (None, ManagedStopMode::KillChild) => false,
        };
        if alive {
            running.insert(id.clone(), (proc_entry.port, proc_entry.secondary_port));
        } else {
            dead_keys.push(id.clone());
        }
    }
    for k in dead_keys {
        guard.remove(&k);
    }
    running
}

/// Appends status items for all 12 portable modules into `out`.
pub fn append_portable_module_items(
    catalog: &UpstreamComponentsCatalog,
    managed_running: &HashMap<String, (u16, Option<u16>)>,
    mail_catcher_smtp_port: Option<u16>,
    out: &mut Vec<ComponentUpdateItem>,
) {
    for spec in PORTABLE_MODULE_SPECS {
        let managed_entry = managed_module_entry_path(spec.id);
        let managed_installed = managed_entry.is_file();
        let external_bin = if managed_installed {
            None
        } else {
            detect_external_binary_for_module(spec.id)
        };
        let installed = managed_installed || external_bin.is_some();
        let managed = managed_installed || !installed;

        let installed_ver = if managed_installed {
            detect_installed_module_version(spec.id, &managed_entry)
        } else if let Some(ref ext) = external_bin {
            detect_installed_module_version(spec.id, ext)
        } else {
            None
        };

        let upstream = catalog.portable.get(spec.id);
        let latest_ver = upstream.map(|(v, _)| v.clone());
        let release_url = upstream
            .map(|(_, u)| u.clone())
            .filter(|u| !u.is_empty())
            .or_else(|| Some(spec.release_url.to_string()));
        let update_available = match (installed_ver.as_deref(), latest_ver.as_deref()) {
            (Some(inst), Some(lat)) => is_newer_version(lat, inst),
            _ => false,
        };

        let running_ports = managed_running.get(spec.id).copied();
        let running = running_ports.is_some();
        let port = running_ports.map(|(p, _)| p);
        let secondary_port = running_ports.and_then(|(_, s)| s);
        let ui_port = if spec.id == "minio" {
            secondary_port
        } else {
            None
        };

        let mut note = if installed && !managed {
            Some("Externally managed".to_string())
        } else {
            None
        };
        if spec.id == "mailpit" && mail_catcher_smtp_port == Some(1025) && note.is_none() {
            note = Some("Mail Catcher on :1025 · Mailpit SMTP :1026".to_string());
        }

        let detail = if installed && !managed {
            format!(
                "Using external binary ({}).",
                external_bin
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default()
            )
        } else if installed && running {
            match (spec.id, port, secondary_port) {
                ("minio", Some(api), Some(con)) => format!(
                    "S3 API 127.0.0.1:{api} · Console 127.0.0.1:{con} · Login: dockpanel / dockpanel-local"
                ),
                ("mailpit", Some(http), Some(smtp)) => {
                    format!("Web UI 127.0.0.1:{http} · SMTP 127.0.0.1:{smtp}")
                }
                (_, Some(p), _) => format!("Running on 127.0.0.1:{p}."),
                _ => "Running.".to_string(),
            }
        } else if installed {
            spec.description.to_string()
        } else {
            format!("{} Click Install for portable setup.", spec.description)
        };

        let in_use_reason = if installed && !managed {
            Some(format!("Externally managed {} installation", spec.name))
        } else {
            None
        };

        out.push(ComponentUpdateItem {
            id: spec.id.to_string(),
            name: spec.name.to_string(),
            category: spec.category.to_string(),
            description: spec.description.to_string(),
            installed,
            installed_version: installed_ver,
            latest_version: latest_ver,
            update_available,
            updatable: !installed || managed,
            detail,
            release_url,
            note,
            size_mb: Some(spec.size_mb),
            requires: spec.requires.iter().map(|s| (*s).to_string()).collect(),
            is_service: spec.is_service,
            running,
            port,
            ui_port,
            removable: installed && managed,
            in_use_reason,
        });
    }
}

fn flatten_single_top_dir_if_missing(dir: &Path, expected_rel: &str) -> Result<(), String> {
    if dir.join(expected_rel).is_file() {
        return Ok(());
    }
    let entries: Vec<fs::DirEntry> = fs::read_dir(dir)
        .map_err(|e| format!("Failed reading {}: {e}", dir.display()))?
        .filter_map(Result::ok)
        .collect();
    if entries.len() != 1 || !entries[0].path().is_dir() {
        return Ok(());
    }
    let single_dir = entries[0].path();
    let tmp_holder = dir.join(format!("__dp_flat_{}", uuid::Uuid::new_v4().simple()));
    fs::rename(&single_dir, &tmp_holder)
        .map_err(|e| format!("Failed flattening {}: {e}", single_dir.display()))?;
    for child in fs::read_dir(&tmp_holder)
        .map_err(|e| format!("Failed reading {}: {e}", tmp_holder.display()))?
        .filter_map(Result::ok)
    {
        let dest = dir.join(child.file_name());
        fs::rename(child.path(), &dest).map_err(|e| {
            format!(
                "Failed moving {} to {}: {e}",
                child.path().display(),
                dest.display()
            )
        })?;
    }
    let _ = fs::remove_dir(&tmp_holder);
    Ok(())
}

fn verify_zip_magic(path: &Path) -> Result<(), String> {
    let mut f =
        fs::File::open(path).map_err(|e| format!("Failed opening {}: {e}", path.display()))?;
    let mut magic = [0u8; 4];
    if f.read_exact(&mut magic).is_err() || magic != *b"PK\x03\x04" {
        return Err(format!(
            "Downloaded archive {} failed ZIP ('PK') header check",
            path.display()
        ));
    }
    Ok(())
}

fn format_dl(name: &str, p: &DownloadProgress) -> String {
    match p.total_bytes.filter(|t| *t > 0) {
        Some(tot) => format!(
            "Downloading {name}: {} / {} ({}%)",
            format_mb(p.downloaded_bytes),
            format_mb(tot),
            p.percent.unwrap_or(0)
        ),
        None => format!(
            "Downloading {name}: {} downloaded",
            format_mb(p.downloaded_bytes)
        ),
    }
}

fn ensure_https_url(url: &str, label: &str) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err(format!("{label} download URL must use HTTPS"));
    }
    Ok(())
}

async fn download_and_extract_verified_zip<F>(
    label: &str,
    zip_url: &str,
    expected_sha256: Option<&str>,
    expected_rel_entry: &str,
    staging: &Path,
    preflight_bytes: u64,
    cancel_flag: Option<&AtomicBool>,
    on_progress: F,
) -> Result<(), String>
where
    F: FnMut(&str, &str, Option<u8>),
{
    download_and_extract_verified_zip_with_expected_size(
        label,
        zip_url,
        expected_sha256,
        None,
        expected_rel_entry,
        staging,
        preflight_bytes,
        cancel_flag,
        on_progress,
    )
    .await
}

async fn download_and_extract_verified_zip_with_expected_size<F>(
    label: &str,
    zip_url: &str,
    expected_sha256: Option<&str>,
    expected_size_bytes: Option<u64>,
    expected_rel_entry: &str,
    staging: &Path,
    preflight_bytes: u64,
    cancel_flag: Option<&AtomicBool>,
    mut on_progress: F,
) -> Result<(), String>
where
    F: FnMut(&str, &str, Option<u8>),
{
    ensure_https_url(zip_url, label)?;
    let parent = staging
        .parent()
        .ok_or_else(|| format!("Invalid staging path {}", staging.display()))?;
    fs::create_dir_all(parent).map_err(|e| format!("Failed creating staging parent: {e}"))?;
    crate::cleanup::preflight_disk_space(parent, preflight_bytes, label)?;

    let archive_path = sibling_with_suffix(staging, ".archive.zip")?;
    let _ = fs::remove_file(&archive_path);
    if staging.exists() {
        let _ = fs::remove_dir_all(staging);
    }

    let downloaded_bytes = match download_with_progress_cancellable(
        zip_url,
        &archive_path,
        300,
        cancel_flag,
        |p| on_progress("download", &format_dl(label, &p), p.percent),
    )
    .await
    {
        Ok(n) => n,
        Err(e) => {
            let _ = fs::remove_file(&archive_path);
            return Err(e);
        }
    };

    if let Some(exp_bytes) = expected_size_bytes {
        if downloaded_bytes != exp_bytes {
            let _ = fs::remove_file(&archive_path);
            return Err(format!(
                "{label} archive byte size mismatch (expected {exp_bytes} bytes, got {downloaded_bytes} bytes)"
            ));
        }
    }

    on_progress(
        "verify",
        &format!("Verifying and extracting {label}..."),
        Some(90),
    );
    let arc_clone = archive_path.clone();
    let stg_clone = staging.to_path_buf();
    let sha_owned = expected_sha256.map(str::to_string);
    let rel_owned = expected_rel_entry.to_string();

    let res = tokio::task::spawn_blocking(move || -> Result<(), String> {
        if let Some(exp_bytes) = expected_size_bytes {
            let actual_len = fs::metadata(&arc_clone)
                .map_err(|e| format!("Failed inspecting {}: {e}", arc_clone.display()))?
                .len();
            if actual_len != exp_bytes {
                return Err(format!(
                    "Archive size mismatch on disk (expected {exp_bytes} bytes, got {actual_len} bytes)"
                ));
            }
        }
        verify_zip_magic(&arc_clone)?;
        if let Some(ref exp) = sha_owned {
            verify_file_sha256(&arc_clone, exp)?;
        }
        // unzip_to_dir_native validates entry.enclosed_name() on every entry (zip-slip safe).
        crate::files::unzip_to_dir_native(&arc_clone, &stg_clone)?;
        flatten_single_top_dir_if_missing(&stg_clone, &rel_owned)?;
        Ok(())
    })
    .await
    .map_err(|e| format!("{label} extraction task failed: {e}"))?;

    let _ = fs::remove_file(&archive_path);
    if let Err(e) = res {
        let _ = fs::remove_dir_all(staging);
        return Err(e);
    }
    Ok(())
}

async fn download_verified_binary_to_staging<F>(
    label: &str,
    url: &str,
    expected_sha256: Option<&str>,
    min_bytes: u64,
    exe_name: &str,
    staging: &Path,
    preflight_bytes: u64,
    cancel_flag: Option<&AtomicBool>,
    mut on_progress: F,
) -> Result<PathBuf, String>
where
    F: FnMut(&str, &str, Option<u8>),
{
    let parent = staging
        .parent()
        .ok_or_else(|| format!("Invalid staging path {}", staging.display()))?;
    fs::create_dir_all(parent).map_err(|e| format!("Failed creating staging parent: {e}"))?;
    crate::cleanup::preflight_disk_space(parent, preflight_bytes, label)?;
    if staging.exists() {
        let _ = fs::remove_dir_all(staging);
    }
    fs::create_dir_all(staging).map_err(|e| format!("Failed creating staging dir: {e}"))?;
    let exe_path = staging.join(exe_name);

    if let Err(e) = download_with_progress_cancellable(url, &exe_path, 300, cancel_flag, |p| {
        on_progress("download", &format_dl(label, &p), p.percent)
    })
    .await
    {
        let _ = fs::remove_dir_all(staging);
        return Err(e);
    }

    on_progress("verify", &format!("Verifying {label} binary..."), Some(92));
    let exe_clone = exe_path.clone();
    let sha_owned = expected_sha256.map(str::to_string);
    let verify_res = tokio::task::spawn_blocking(move || -> Result<(), String> {
        if let Some(ref exp) = sha_owned {
            verify_file_sha256(&exe_clone, exp)?;
        }
        verify_pe_executable(&exe_clone, min_bytes)?;
        Ok(())
    })
    .await
    .map_err(|e| format!("{label} verification task failed: {e}"))?;

    if let Err(e) = verify_res {
        let _ = fs::remove_dir_all(staging);
        return Err(e);
    }
    Ok(exe_path)
}

fn find_asset_exact_or_pred<'a>(
    assets: &'a [(String, String)],
    exact: Option<&str>,
    pred: impl Fn(&str) -> bool,
) -> Option<&'a (String, String)> {
    if let Some(name) = exact {
        if let Some(hit) = assets.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)) {
            return Some(hit);
        }
    }
    assets.iter().find(|(n, _)| pred(&n.to_ascii_lowercase()))
}

fn stop_live_node_sites(state: &AppState) -> Vec<crate::state::LocalSite> {
    let node_sites: Vec<crate::state::LocalSite> = state
        .list_sites()
        .into_iter()
        .filter(|s| s.runtime == "node")
        .collect();
    let mut live = Vec::new();
    {
        let mut procs = state
            .worker_processes
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for s in &node_sites {
            let key = s.domain.trim().to_ascii_lowercase();
            let alive = procs
                .get_mut(&key)
                .is_some_and(|v| v.iter_mut().any(|c| matches!(c.try_wait(), Ok(None))));
            if alive {
                live.push(s.clone());
            }
        }
    }
    for s in &node_sites {
        state.stop_domain_workers(&s.domain);
    }
    live
}

async fn resolve_meilisearch_sha256(
    client: &reqwest::Client,
    rel: &GitHubReleaseData,
    bin_name: &str,
) -> Result<String, String> {
    if let Some((_, sha_url)) = find_asset_exact_or_pred(
        &rel.assets,
        Some(&format!("{bin_name}.sha256")),
        |n| n.contains("sha256") || n.contains("checksum"),
    ) {
        let txt = fetch_text(client, sha_url).await?;
        return parse_checksum_manifest(&txt, bin_name)
            .filter(|s| s.len() == 64)
            .ok_or_else(|| {
                format!(
                    "SHA-256 checksum for {bin_name} was missing or invalid in {sha_url}"
                )
            });
    }
    parse_git_release_body_sha256(&rel.body, bin_name).ok_or_else(|| {
        format!(
            "Meilisearch SHA-256 checksum for {bin_name} was not found in release assets or release notes; refusing unverified download"
        )
    })
}

async fn resolve_phpmyadmin_sha256(
    client: &reqwest::Client,
    info: &PhpMyAdminReleaseInfo,
) -> Result<String, String> {
    if let Some(ref h) = info.sha256 {
        return Ok(h.clone());
    }
    let sha_url = format!("{}.sha256", info.download_url);
    let txt = fetch_text(client, &sha_url).await?;
    parse_checksum_manifest(&txt, &info.filename)
        .filter(|s| s.len() == 64)
        .ok_or_else(|| {
            format!(
                "SHA-256 checksum for {} was missing or invalid in {sha_url}",
                info.filename
            )
        })
}

async fn resolve_postgres_zip_url(client: &reqwest::Client) -> Result<(String, String), String> {
    let mut versions = fetch_json(client, "https://www.postgresql.org/versions.json")
        .await
        .ok()
        .map(|v| parse_postgres_versions_json(&v))
        .unwrap_or_default();
    for fb in ["17.4", "17.2", "16.8"] {
        if !versions.iter().any(|v| v == fb) {
            versions.push(fb.to_string());
        }
    }
    for ver in versions.into_iter().take(4) {
        for rev in ["1", "2", "3"] {
            let url = format!(
                "https://get.enterprisedb.com/postgresql/postgresql-{ver}-{rev}-windows-x64-binaries.zip"
            );
            if let Ok(resp) = client.head(&url).send().await {
                if resp.status().is_success() {
                    return Ok((ver, url));
                }
            }
        }
    }
    Err("Could not locate a reachable PostgreSQL Windows x64 portable archive".to_string())
}

fn ensure_postgres_data_initialized(pg_dir: &Path, data_dir: &Path) -> Result<(), String> {
    if data_dir.join("PG_VERSION").is_file() {
        return Ok(());
    }
    fs::create_dir_all(data_dir)
        .map_err(|e| format!("Failed creating PostgreSQL data directory: {e}"))?;
    let is_empty = fs::read_dir(data_dir)
        .map(|mut rd| rd.next().is_none())
        .unwrap_or(false);
    if !is_empty {
        return Err(format!(
            "PostgreSQL data directory '{}' is not empty and lacks PG_VERSION",
            data_dir.display()
        ));
    }
    let initdb = pg_dir.join("bin").join("initdb.exe");
    if !initdb.is_file() {
        return Err(format!("initdb.exe not found at {}", initdb.display()));
    }
    let mut cmd = Command::new(&initdb);
    cmd.arg("-D").arg(data_dir).args([
        "-U",
        "postgres",
        "--auth=trust",
        "--encoding=UTF8",
        "--locale=C",
    ]);
    if let Some(bin_dir) = initdb.parent() {
        let cur = std::env::var("PATH").unwrap_or_default();
        cmd.env("PATH", format!("{};{}", bin_dir.to_string_lossy(), cur));
    }
    apply_no_window(&mut cmd);
    let out = cmd
        .output()
        .map_err(|e| format!("Failed executing initdb.exe: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("PostgreSQL initdb failed: {err}"));
    }
    Ok(())
}

fn ensure_phpmyadmin_config(state: &AppState, pma_dir: &Path) -> Result<(), String> {
    let secret_dir = module_data_dir(&state.config_dir, "phpmyadmin");
    fs::create_dir_all(&secret_dir)
        .map_err(|e| format!("Failed creating phpMyAdmin data dir: {e}"))?;
    let secret_file = secret_dir.join("blowfish_secret");
    let existing = fs::read_to_string(&secret_file)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| s.len() == 32 && s.is_ascii());
    let secret = match existing {
        Some(s) => s,
        None => {
            let generated = uuid::Uuid::new_v4().simple().to_string();
            fs::write(&secret_file, &generated)
                .map_err(|e| format!("Failed persisting phpMyAdmin blowfish secret: {e}"))?;
            generated
        }
    };
    let mdb_port = state.get_mariadb_port().unwrap_or(3306);
    let cfg = format!(
        "<?php\n\
        declare(strict_types=1);\n\
        $cfg['blowfish_secret'] = '{secret}';\n\
        $i = 1;\n\
        $cfg['Servers'][$i]['auth_type'] = 'config';\n\
        $cfg['Servers'][$i]['host'] = '127.0.0.1';\n\
        $cfg['Servers'][$i]['port'] = '{mdb_port}';\n\
        $cfg['Servers'][$i]['connect_type'] = 'tcp';\n\
        $cfg['Servers'][$i]['user'] = 'root';\n\
        $cfg['Servers'][$i]['password'] = '';\n\
        $cfg['Servers'][$i]['AllowNoPassword'] = true;\n\
        $cfg['Servers'][$i]['compress'] = false;\n"
    );
    fs::write(pma_dir.join("config.inc.php"), cfg)
        .map_err(|e| format!("Failed writing phpMyAdmin config.inc.php: {e}"))?;
    Ok(())
}

/// Installs, updates, or forcibly reinstalls one of the 12 portable modules with SSE progress.
pub async fn install_or_update_portable_module<F>(
    state: &std::sync::Arc<AppState>,
    id: &str,
    force: bool,
    cancel_flag: Option<&AtomicBool>,
    mut on_progress: F,
) -> Result<String, String>
where
    F: FnMut(&str, &str, &str, Option<u8>),
{
    let spec =
        portable_module_spec(id).ok_or_else(|| format!("Unsupported portable module id: {id}"))?;
    if spec.requires.contains(&"php") && crate::state::find_php_binary(None).is_none() {
        return Err("Install PHP first".to_string());
    }
    if cancel_flag.is_some_and(|f| f.load(Ordering::SeqCst)) {
        return Err("Installation cancelled by user".to_string());
    }

    let live_dir = module_install_dir(id);
    let entry_path = managed_module_entry_path(id);
    if !force && entry_path.is_file() {
        on_progress(
            "download",
            &format!("{} is already installed", spec.name),
            "done",
            Some(100),
        );
        return Ok(format!("{} is already installed", spec.name));
    }

    let staging = sibling_with_suffix(&live_dir, ".staging")?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent(crate::downloads::desktop_user_agent())
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))?;

    on_progress(
        "prepare",
        &format!("Resolving latest {} release & checksum...", spec.name),
        "in_progress",
        Some(5),
    );

    let mut installed_msg = format!("{} installed and verified", spec.name);
    match id {
        "nodejs" => {
            let val = fetch_json(&client, "https://nodejs.org/dist/index.json").await?;
            let info = parse_nodejs_index_json(&val)
                .ok_or_else(|| "No Node.js LTS win-x64 release found in index.json".to_string())?;
            let shasums = fetch_text(&client, &info.shasums_url).await?;
            let sha = parse_checksum_manifest(&shasums, &info.filename).ok_or_else(|| {
                format!("SHA-256 missing for {} in SHASUMS256.txt", info.filename)
            })?;
            download_and_extract_verified_zip(
                spec.name,
                &info.zip_url,
                Some(&sha),
                "node.exe",
                &staging,
                150 * 1024 * 1024,
                cancel_flag,
                |s, l, p| on_progress(s, l, "in_progress", p),
            )
            .await?;
            let stg_node = staging.join("node.exe");
            tokio::task::spawn_blocking(move || {
                verify_pe_executable(&stg_node, 10_000_000)?;
                verify_executable_exits_zero(&stg_node, &["--version"], "node.exe")
            })
            .await
            .map_err(|e| e.to_string())?
            .inspect_err(|_| {
                let _ = fs::remove_dir_all(&staging);
            })?;
            installed_msg = format!("Node.js LTS {} installed", info.version);
        }
        "bun" => {
            let rel = fetch_github_release(&client, "oven-sh/bun").await?;
            let (zip_name, zip_url) =
                find_asset_exact_or_pred(&rel.assets, Some("bun-windows-x64.zip"), |n| {
                    n == "bun-windows-x64.zip"
                })
                .cloned()
                .ok_or_else(|| "bun-windows-x64.zip not found in latest Bun release".to_string())?;
            let (_, sha_url) = find_asset_exact_or_pred(&rel.assets, Some("SHASUMS256.txt"), |n| {
                n.contains("shasum")
            })
            .cloned()
            .ok_or_else(|| "SHASUMS256.txt not found in latest Bun release".to_string())?;
            let shasums = fetch_text(&client, &sha_url).await?;
            let sha = parse_checksum_manifest(&shasums, &zip_name)
                .ok_or_else(|| format!("SHA-256 missing for {zip_name}"))?;
            download_and_extract_verified_zip(
                spec.name,
                &zip_url,
                Some(&sha),
                "bun.exe",
                &staging,
                150 * 1024 * 1024,
                cancel_flag,
                |s, l, p| on_progress(s, l, "in_progress", p),
            )
            .await?;
            let stg_bun = staging.join("bun.exe");
            tokio::task::spawn_blocking(move || {
                verify_pe_executable(&stg_bun, 5_000_000)?;
                verify_executable_exits_zero(&stg_bun, &["--version"], "bun.exe")
            })
            .await
            .map_err(|e| e.to_string())?
            .inspect_err(|_| {
                let _ = fs::remove_dir_all(&staging);
            })?;
        }
        "git" => {
            let rel = fetch_github_release(&client, "git-for-windows/git").await?;
            let (zip_name, zip_url) = find_asset_exact_or_pred(&rel.assets, None, |n| {
                n.starts_with("mingit-") && n.ends_with("-64-bit.zip") && !n.contains("busybox")
            })
            .or_else(|| {
                find_asset_exact_or_pred(&rel.assets, None, |n| {
                    n.starts_with("mingit-") && n.ends_with("-64-bit.zip")
                })
            })
            .cloned()
            .ok_or_else(|| {
                "MinGit-*-64-bit.zip not found in latest Git for Windows release".to_string()
            })?;
            let sha = parse_git_release_body_sha256(&rel.body, &zip_name).ok_or_else(|| {
                format!("SHA-256 for {zip_name} was not found in Git for Windows release notes")
            })?;
            download_and_extract_verified_zip(
                spec.name,
                &zip_url,
                Some(&sha),
                "cmd/git.exe",
                &staging,
                200 * 1024 * 1024,
                cancel_flag,
                |s, l, p| on_progress(s, l, "in_progress", p),
            )
            .await?;
            let stg_git = staging.join("cmd").join("git.exe");
            tokio::task::spawn_blocking(move || {
                verify_pe_executable(&stg_git, 500_000)?;
                verify_executable_exits_zero(&stg_git, &["--version"], "git.exe")
            })
            .await
            .map_err(|e| e.to_string())?
            .inspect_err(|_| {
                let _ = fs::remove_dir_all(&staging);
            })?;
        }
        "go" => {
            let val = fetch_json(&client, "https://go.dev/dl/?mode=json").await?;
            let info = parse_go_dl_json(&val)
                .ok_or_else(|| "No stable Windows amd64 Go release found".to_string())?;
            download_and_extract_verified_zip(
                spec.name,
                &info.download_url,
                Some(&info.sha256),
                "bin/go.exe",
                &staging,
                400 * 1024 * 1024,
                cancel_flag,
                |s, l, p| on_progress(s, l, "in_progress", p),
            )
            .await?;
            let stg_go = staging.join("bin").join("go.exe");
            tokio::task::spawn_blocking(move || {
                verify_pe_executable(&stg_go, 1_000_000)?;
                verify_executable_exits_zero(&stg_go, &["version"], "go.exe")
            })
            .await
            .map_err(|e| e.to_string())?
            .inspect_err(|_| {
                let _ = fs::remove_dir_all(&staging);
            })?;
            installed_msg = format!("Go {} installed", info.version);
        }
        "uv" => {
            let rel = fetch_github_release(&client, "astral-sh/uv").await?;
            let (zip_name, zip_url) =
                find_asset_exact_or_pred(&rel.assets, Some("uv-x86_64-pc-windows-msvc.zip"), |n| {
                    n == "uv-x86_64-pc-windows-msvc.zip"
                })
                .cloned()
                .ok_or_else(|| {
                    "uv-x86_64-pc-windows-msvc.zip not found in uv release".to_string()
                })?;
            let sha_asset = format!("{zip_name}.sha256");
            let (_, sha_url) = find_asset_exact_or_pred(&rel.assets, Some(&sha_asset), |n| {
                n.contains("x86_64-pc-windows-msvc.zip.sha256")
            })
            .cloned()
            .ok_or_else(|| "uv .sha256 asset not found".to_string())?;
            let sha_txt = fetch_text(&client, &sha_url).await?;
            let sha = parse_checksum_manifest(&sha_txt, &zip_name)
                .ok_or_else(|| format!("Invalid .sha256 manifest for {zip_name}"))?;
            download_and_extract_verified_zip(
                spec.name,
                &zip_url,
                Some(&sha),
                "uv.exe",
                &staging,
                100 * 1024 * 1024,
                cancel_flag,
                |s, l, p| on_progress(s, l, "in_progress", p),
            )
            .await?;
            let stg_uv = staging.join("uv.exe");
            tokio::task::spawn_blocking(move || {
                verify_pe_executable(&stg_uv, 1_000_000)?;
                verify_executable_exits_zero(&stg_uv, &["--version"], "uv.exe")
            })
            .await
            .map_err(|e| e.to_string())?
            .inspect_err(|_| {
                let _ = fs::remove_dir_all(&staging);
            })?;
        }
        "postgres" => {
            let (pg_ver, zip_url) = resolve_postgres_zip_url(&client).await?;
            ensure_https_url(&zip_url, spec.name)?;
            on_progress(
                "prepare",
                "Upstream does not publish SHA-256; verified HTTPS download, archive/binary header, and version check",
                "in_progress",
                Some(10),
            );
            download_and_extract_verified_zip(
                spec.name,
                &zip_url,
                None,
                "bin/pg_ctl.exe",
                &staging,
                400 * 1024 * 1024,
                cancel_flag,
                |s, l, p| on_progress(s, l, "in_progress", p),
            )
            .await?;
            let stg_clone = staging.clone();
            let data_dir = module_data_dir(&state.config_dir, "postgres");
            tokio::task::spawn_blocking(move || -> Result<(), String> {
                let pg_ctl = stg_clone.join("bin").join("pg_ctl.exe");
                verify_pe_executable(&pg_ctl, 50_000)?;
                verify_executable_exits_zero(&pg_ctl, &["--version"], "pg_ctl.exe")?;
                ensure_postgres_data_initialized(&stg_clone, &data_dir)?;
                Ok(())
            })
            .await
            .map_err(|e| e.to_string())?
            .inspect_err(|_| {
                let _ = fs::remove_dir_all(&staging);
            })?;
            installed_msg = format!("PostgreSQL {pg_ver} installed");
        }
        "meilisearch" => {
            let rel = fetch_github_release(&client, "meilisearch/meilisearch").await?;
            let (bin_name, bin_url) =
                find_asset_exact_or_pred(&rel.assets, Some("meilisearch-windows-amd64.exe"), |n| {
                    n == "meilisearch-windows-amd64.exe"
                })
                .cloned()
                .ok_or_else(|| {
                    "meilisearch-windows-amd64.exe not found in latest release".to_string()
                })?;
            let sha = resolve_meilisearch_sha256(&client, &rel, &bin_name).await?;
            let exe = download_verified_binary_to_staging(
                spec.name,
                &bin_url,
                Some(&sha),
                5_000_000,
                "meilisearch.exe",
                &staging,
                150 * 1024 * 1024,
                cancel_flag,
                |s, l, p| on_progress(s, l, "in_progress", p),
            )
            .await?;
            tokio::task::spawn_blocking(move || {
                verify_executable_exits_zero(&exe, &["--version"], "meilisearch.exe")
            })
            .await
            .map_err(|e| e.to_string())?
            .inspect_err(|_| {
                let _ = fs::remove_dir_all(&staging);
            })?;
        }
        "minio" => {
            let sha_txt = fetch_text(
                &client,
                "https://dl.min.io/server/minio/release/windows-amd64/minio.exe.sha256sum",
            )
            .await?;
            let sha = parse_checksum_manifest(&sha_txt, "minio.exe")
                .ok_or_else(|| "Invalid MinIO .sha256sum manifest".to_string())?;
            let exe = download_verified_binary_to_staging(
                spec.name,
                "https://dl.min.io/server/minio/release/windows-amd64/minio.exe",
                Some(&sha),
                5_000_000,
                "minio.exe",
                &staging,
                200 * 1024 * 1024,
                cancel_flag,
                |s, l, p| on_progress(s, l, "in_progress", p),
            )
            .await?;
            tokio::task::spawn_blocking(move || {
                verify_executable_exits_zero(&exe, &["--version"], "minio.exe")
            })
            .await
            .map_err(|e| e.to_string())?
            .inspect_err(|_| {
                let _ = fs::remove_dir_all(&staging);
            })?;
        }
        "sqlite3" => {
            let html = fetch_text(&client, "https://www.sqlite.org/download.html").await?;
            let info = parse_sqlite_download_html(&html).ok_or_else(|| {
                "Could not find sqlite-tools-win-x64-*.zip in sqlite.org/download.html".to_string()
            })?;
            ensure_https_url(&info.download_url, spec.name)?;
            on_progress(
                "prepare",
                "Upstream does not publish SHA-256; verified HTTPS download, archive/binary header, and version check",
                "in_progress",
                Some(10),
            );
            download_and_extract_verified_zip_with_expected_size(
                spec.name,
                &info.download_url,
                None,
                info.expected_size,
                "sqlite3.exe",
                &staging,
                50 * 1024 * 1024,
                cancel_flag,
                |s, l, p| on_progress(s, l, "in_progress", p),
            )
            .await?;
            let stg_sql = staging.join("sqlite3.exe");
            tokio::task::spawn_blocking(move || {
                verify_pe_executable(&stg_sql, 100_000)?;
                verify_executable_exits_zero(&stg_sql, &["--version"], "sqlite3.exe")
            })
            .await
            .map_err(|e| e.to_string())?
            .inspect_err(|_| {
                let _ = fs::remove_dir_all(&staging);
            })?;
            installed_msg = format!("SQLite3 {} installed", info.version);
        }
        "mailpit" => {
            let rel = fetch_github_release(&client, "axllent/mailpit").await?;
            let (zip_name, zip_url) =
                find_asset_exact_or_pred(&rel.assets, Some("mailpit-windows-amd64.zip"), |n| {
                    n == "mailpit-windows-amd64.zip"
                })
                .cloned()
                .ok_or_else(|| {
                    "mailpit-windows-amd64.zip not found in latest Mailpit release".to_string()
                })?;
            let (_, sha_url) = find_asset_exact_or_pred(&rel.assets, Some("checksums.txt"), |n| {
                n.contains("checksum")
            })
            .cloned()
            .ok_or_else(|| "checksums.txt not found in Mailpit release".to_string())?;
            let txt = fetch_text(&client, &sha_url).await?;
            let sha = parse_checksum_manifest(&txt, &zip_name)
                .ok_or_else(|| format!("SHA-256 missing for {zip_name}"))?;
            download_and_extract_verified_zip(
                spec.name,
                &zip_url,
                Some(&sha),
                "mailpit.exe",
                &staging,
                80 * 1024 * 1024,
                cancel_flag,
                |s, l, p| on_progress(s, l, "in_progress", p),
            )
            .await?;
            let stg_mp = staging.join("mailpit.exe");
            tokio::task::spawn_blocking(move || {
                verify_pe_executable(&stg_mp, 500_000)?;
                verify_executable_exits_zero(&stg_mp, &["version"], "mailpit.exe")
            })
            .await
            .map_err(|e| e.to_string())?
            .inspect_err(|_| {
                let _ = fs::remove_dir_all(&staging);
            })?;
        }
        "phpmyadmin" => {
            let val = fetch_json(&client, "https://www.phpmyadmin.net/downloads/list.json").await?;
            let info = parse_phpmyadmin_list_json(&val).ok_or_else(|| {
                "No stable phpMyAdmin all-languages.zip release found".to_string()
            })?;
            let sha = resolve_phpmyadmin_sha256(&client, &info).await?;
            download_and_extract_verified_zip(
                spec.name,
                &info.download_url,
                Some(&sha),
                "index.php",
                &staging,
                80 * 1024 * 1024,
                cancel_flag,
                |s, l, p| on_progress(s, l, "in_progress", p),
            )
            .await?;
            let stg_idx = staging.join("index.php");
            tokio::task::spawn_blocking(move || verify_php_or_phar_file(&stg_idx, 100))
                .await
                .map_err(|e| e.to_string())?
                .inspect_err(|_| {
                    let _ = fs::remove_dir_all(&staging);
                })?;
            ensure_phpmyadmin_config(state, &staging).inspect_err(|_| {
                let _ = fs::remove_dir_all(&staging);
            })?;
            installed_msg = format!("phpMyAdmin {} installed", info.version);
        }
        "caddy" => {
            let rel = fetch_github_release(&client, "caddyserver/caddy").await?;
            let (zip_name, zip_url) = find_asset_exact_or_pred(&rel.assets, None, |n| {
                n.starts_with("caddy_") && n.ends_with("_windows_amd64.zip")
            })
            .cloned()
            .ok_or_else(|| {
                "caddy_*_windows_amd64.zip not found in latest Caddy release".to_string()
            })?;
            let (_, sha_url) = find_asset_exact_or_pred(&rel.assets, None, |n| {
                n.ends_with("checksums.txt") || n.contains("checksum")
            })
            .cloned()
            .ok_or_else(|| "checksums.txt not found in latest Caddy release".to_string())?;
            let txt = fetch_text(&client, &sha_url).await?;
            let sha = parse_checksum_manifest(&txt, &zip_name)
                .ok_or_else(|| format!("SHA-256 missing for {zip_name}"))?;
            download_and_extract_verified_zip(
                spec.name,
                &zip_url,
                Some(&sha),
                "caddy.exe",
                &staging,
                120 * 1024 * 1024,
                cancel_flag,
                |s, l, p| on_progress(s, l, "in_progress", p),
            )
            .await?;
            let stg_caddy = staging.join("caddy.exe");
            tokio::task::spawn_blocking(move || {
                verify_pe_executable(&stg_caddy, 5_000_000)?;
                verify_executable_exits_zero(&stg_caddy, &["version"], "caddy.exe")
            })
            .await
            .map_err(|e| e.to_string())?
            .inspect_err(|_| {
                let _ = fs::remove_dir_all(&staging);
            })?;
        }
        _ => return Err(format!("Unsupported module id: {id}")),
    }

    on_progress(
        "install",
        &format!("Activating {}...", spec.name),
        "in_progress",
        Some(97),
    );

    let was_running_svc = if spec.is_service {
        let running = snapshot_running_managed_modules(state).contains_key(id);
        if running {
            let st_stop = state.clone();
            let id_stop = id.to_string();
            let _ =
                tokio::task::spawn_blocking(move || stop_managed_module(&st_stop, &id_stop)).await;
        }
        running
    } else {
        false
    };

    let live_node_sites = if id == "nodejs" {
        let st_n = state.clone();
        tokio::task::spawn_blocking(move || stop_live_node_sites(&st_n))
            .await
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let swap_res = {
        let live_clone = live_dir.clone();
        let stg_clone = staging.clone();
        tokio::task::spawn_blocking(move || swap_dir_with_rollback(&live_clone, &stg_clone))
            .await
            .map_err(|e| e.to_string())?
    };
    if swap_res.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }

    if !live_node_sites.is_empty() {
        let st_r = state.clone();
        let _ = tokio::task::spawn_blocking(move || {
            for s in &live_node_sites {
                if s.status == "active" && s.enabled {
                    st_r.spawn_site_worker(s);
                }
            }
        })
        .await;
    }

    swap_res?;

    if was_running_svc {
        let _ = start_managed_module(state, id).await;
    }

    on_progress("install", &installed_msg, "done", Some(100));
    Ok(installed_msg)
}

/// Safely uninstalls a portable module, stopping its service first and keeping persistent data
/// unless `purge_data` is `true`.
pub async fn uninstall_portable_module(
    state: &std::sync::Arc<AppState>,
    id: &str,
    purge_data: bool,
) -> Result<(u64, String), (u16, String)> {
    let spec =
        portable_module_spec(id).ok_or_else(|| (404u16, format!("Unsupported module id: {id}")))?;
    let dir = module_install_dir(id);
    if !dir.exists() {
        if detect_external_binary_for_module(id).is_some() {
            return Err((
                409,
                format!(
                    "{} is externally managed and cannot be uninstalled by DockPanel",
                    spec.name
                ),
            ));
        }
        return Err((404, format!("{} is not installed", spec.name)));
    }

    let st = state.clone();
    let id_owned = id.to_string();
    let spec_name = spec.name;
    let freed = tokio::task::spawn_blocking(move || -> Result<u64, (u16, String)> {
        if id_owned == "nodejs" {
            for s in st.list_sites() {
                if s.runtime == "node" {
                    st.stop_domain_workers(&s.domain);
                }
            }
        }
        stop_managed_module(&st, &id_owned);

        let mut size = crate::mariadb::dir_size_bytes(&dir);
        fs::remove_dir_all(&dir).map_err(|e| {
            (
                500,
                format!(
                    "Failed removing {} folder ({}): {e}",
                    spec_name,
                    dir.display()
                ),
            )
        })?;

        if purge_data {
            let data = module_data_dir(&st.config_dir, &id_owned);
            if data.exists() {
                size = size.saturating_add(crate::mariadb::dir_size_bytes(&data));
                let _ = fs::remove_dir_all(&data);
            }
        }
        let _ = st.sync_agent_exposure();
        Ok(size)
    })
    .await
    .map_err(|e| (500u16, e.to_string()))??;

    let msg = if purge_data {
        format!("Removed {} and purged module data", spec.name)
    } else if matches!(id, "postgres" | "meilisearch" | "minio") {
        format!("Removed {} binaries (module-data preserved)", spec.name)
    } else {
        format!("Removed {}", spec.name)
    };
    Ok((freed, msg))
}

fn open_module_log_stdio(config_dir: &Path, id: &str) -> (PathBuf, Stdio, Stdio) {
    let log_path = crate::logging::logs_dir(config_dir).join(format!("module-{id}.log"));
    let (stdout_cfg, stderr_cfg) =
        match crate::logging::open_rotating_append(&log_path, MODULE_LOG_MAX_BYTES) {
            Some(f) => {
                let err_f = f.try_clone().ok();
                (
                    Stdio::from(f),
                    err_f.map(Stdio::from).unwrap_or_else(Stdio::null),
                )
            }
            None => (Stdio::null(), Stdio::null()),
        };
    (log_path, stdout_cfg, stderr_cfg)
}

async fn start_managed_module(
    state: &std::sync::Arc<AppState>,
    id: &str,
) -> Result<(u16, Option<u16>), String> {
    if let Some(ports) = snapshot_running_managed_modules(state).get(id).copied() {
        return Ok(ports);
    }

    let spec = portable_module_spec(id).ok_or_else(|| format!("Unknown module: {id}"))?;
    if !spec.is_service {
        return Err(format!(
            "Module '{}' is a CLI tool, not a background service",
            id
        ));
    }

    let entry = managed_module_entry_path(id);
    if !entry.is_file() {
        return Err(format!("{} is not installed", spec.name));
    }

    if id == "postgres" {
        let pg_dir = module_install_dir("postgres");
        let data_dir = module_data_dir(&state.config_dir, "postgres");
        let log_path = crate::logging::logs_dir(&state.config_dir).join("module-postgres.log");
        let port = pick_available_local_port(5432);
        let st_dir = pg_dir.clone();
        let d_dir = data_dir.clone();
        let l_path = log_path.clone();
        let st_job = state.clone();

        let (pg_ctl, pid) =
            tokio::task::spawn_blocking(move || -> Result<(PathBuf, u32), String> {
                ensure_postgres_data_initialized(&st_dir, &d_dir)?;
                if let Some(lp) = l_path.parent() {
                    let _ = fs::create_dir_all(lp);
                }
                let pg_ctl = st_dir.join("bin").join("pg_ctl.exe");
                let mut cmd = Command::new(&pg_ctl);
                cmd.arg("-D")
                    .arg(&d_dir)
                    .arg("-l")
                    .arg(&l_path)
                    .arg("-o")
                    .arg(format!("-h 127.0.0.1 -p {port}"))
                    .arg("start")
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped());
                if let Some(bin_dir) = pg_ctl.parent() {
                    let cur = std::env::var("PATH").unwrap_or_default();
                    cmd.env("PATH", format!("{};{}", bin_dir.to_string_lossy(), cur));
                }
                apply_no_window(&mut cmd);
                let child = cmd
                    .spawn()
                    .map_err(|e| format!("Failed launching pg_ctl.exe: {e}"))?;
                st_job.attach_child_to_job(&child);
                let out = child
                    .wait_with_output()
                    .map_err(|e| format!("pg_ctl start failed: {e}"))?;
                if !out.status.success() {
                    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                    return Err(format!("PostgreSQL failed to start: {err}"));
                }
                let pid = fs::read_to_string(d_dir.join("postmaster.pid"))
                    .ok()
                    .and_then(|s| s.lines().next()?.trim().parse::<u32>().ok())
                    .unwrap_or(0);
                Ok((pg_ctl, pid))
            })
            .await
            .map_err(|e| e.to_string())??;

        let started_at = chrono::Utc::now().to_rfc3339();
        let mut guard = state
            .managed_module_processes
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.insert(
            id.to_string(),
            ManagedModuleProc {
                pid,
                port,
                secondary_port: None,
                started_at,
                log_path,
                child: None,
                stop_mode: ManagedStopMode::PostgresPgCtl { data_dir, pg_ctl },
            },
        );
        return Ok((port, None));
    }

    let (port, secondary_port, program, args, envs, cwd): (
        u16,
        Option<u16>,
        PathBuf,
        Vec<String>,
        Vec<(String, String)>,
        Option<PathBuf>,
    ) = match id {
        "meilisearch" => {
            let port = pick_available_local_port(7700);
            let data_parent = module_data_dir(&state.config_dir, "meilisearch");
            fs::create_dir_all(&data_parent)
                .map_err(|e| format!("Failed creating Meilisearch data dir: {e}"))?;
            let db_path = data_parent.join("data.ms");
            (
                port,
                None,
                entry,
                vec![
                    "--http-addr".to_string(),
                    format!("127.0.0.1:{port}"),
                    "--db-path".to_string(),
                    db_path.to_string_lossy().to_string(),
                    "--no-analytics".to_string(),
                ],
                Vec::new(),
                Some(data_parent),
            )
        }
        "minio" => {
            let api_port = pick_available_local_port(9000);
            let console_port = pick_available_local_port_excluding(9001, &[api_port]);
            let data_dir = module_data_dir(&state.config_dir, "minio").join("data");
            fs::create_dir_all(&data_dir)
                .map_err(|e| format!("Failed creating MinIO data dir: {e}"))?;
            (
                api_port,
                Some(console_port),
                entry,
                vec![
                    "server".to_string(),
                    data_dir.to_string_lossy().to_string(),
                    "--address".to_string(),
                    format!("127.0.0.1:{api_port}"),
                    "--console-address".to_string(),
                    format!("127.0.0.1:{console_port}"),
                ],
                vec![
                    ("MINIO_ROOT_USER".to_string(), "dockpanel".to_string()),
                    (
                        "MINIO_ROOT_PASSWORD".to_string(),
                        "dockpanel-local".to_string(),
                    ),
                ],
                Some(data_dir),
            )
        }
        "mailpit" => {
            let smtp_port = pick_available_local_port(1026);
            let http_port = pick_available_local_port_excluding(8025, &[smtp_port]);
            (
                http_port,
                Some(smtp_port),
                entry,
                vec![
                    "--smtp".to_string(),
                    format!("127.0.0.1:{smtp_port}"),
                    "--listen".to_string(),
                    format!("127.0.0.1:{http_port}"),
                ],
                Vec::new(),
                None,
            )
        }
        "phpmyadmin" => {
            let php_exe = crate::component_updates::target_php_for_tools(state)
                .ok_or_else(|| "Install PHP first to start phpMyAdmin".to_string())?;
            let pma_dir = module_install_dir("phpmyadmin");
            ensure_phpmyadmin_config(state, &pma_dir)?;
            let port = pick_available_local_port(8090);
            (
                port,
                None,
                php_exe,
                vec![
                    "-d".to_string(),
                    "upload_max_filesize=256M".to_string(),
                    "-d".to_string(),
                    "post_max_size=256M".to_string(),
                    "-d".to_string(),
                    "memory_limit=256M".to_string(),
                    "-S".to_string(),
                    format!("127.0.0.1:{port}"),
                    "-t".to_string(),
                    pma_dir.to_string_lossy().to_string(),
                ],
                Vec::new(),
                Some(pma_dir),
            )
        }
        _ => return Err(format!("Unsupported service module: {id}")),
    };

    let (log_path, stdout_cfg, stderr_cfg) = open_module_log_stdio(&state.config_dir, id);
    let mut cmd = Command::new(&program);
    cmd.args(&args).stdout(stdout_cfg).stderr(stderr_cfg);
    if let Some(ref dir) = cwd {
        cmd.current_dir(dir);
    }
    for (k, v) in envs {
        cmd.env(k, v);
    }
    apply_no_window(&mut cmd);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed starting {} ({}): {e}", spec.name, program.display()))?;
    state.attach_child_to_job(&child);
    let pid = child.id();

    let deadline = Instant::now() + Duration::from_secs(8);
    let mut ready = false;
    while Instant::now() < deadline {
        if let Ok(Some(exit)) = child.try_wait() {
            return Err(format!(
                "{} exited unexpectedly (code {:?}); inspect {}",
                spec.name,
                exit.code(),
                log_path.display()
            ));
        }
        if is_port_accepting_tcp(port) {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(120)).await;
    }

    if !ready {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!(
            "{} started on 127.0.0.1:{port} but did not accept TCP connections in time",
            spec.name
        ));
    }

    let started_at = chrono::Utc::now().to_rfc3339();
    let mut guard = state
        .managed_module_processes
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    guard.insert(
        id.to_string(),
        ManagedModuleProc {
            pid,
            port,
            secondary_port,
            started_at,
            log_path,
            child: Some(child),
            stop_mode: ManagedStopMode::KillChild,
        },
    );
    Ok((port, secondary_port))
}

fn stop_single_entry(mut proc_entry: ManagedModuleProc) {
    match proc_entry.stop_mode {
        ManagedStopMode::PostgresPgCtl { data_dir, pg_ctl } => {
            if pg_ctl.is_file() && data_dir.join("postmaster.pid").is_file() {
                let mut cmd = Command::new(&pg_ctl);
                cmd.arg("-D")
                    .arg(&data_dir)
                    .args(["-m", "fast", "stop"])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                if let Some(bin_dir) = pg_ctl.parent() {
                    let cur = std::env::var("PATH").unwrap_or_default();
                    cmd.env("PATH", format!("{};{}", bin_dir.to_string_lossy(), cur));
                }
                apply_no_window(&mut cmd);
                let _ = cmd.output();
            }
            if data_dir.join("postmaster.pid").is_file() && proc_entry.pid > 0 {
                #[cfg(windows)]
                {
                    let mut tk = Command::new("taskkill.exe");
                    tk.args(["/PID", &proc_entry.pid.to_string(), "/T", "/F"])
                        .stdout(Stdio::null())
                        .stderr(Stdio::null());
                    apply_no_window(&mut tk);
                    let _ = tk.output();
                }
            }
        }
        ManagedStopMode::KillChild => {
            if let Some(ref mut child) = proc_entry.child {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

/// Stops one managed portable service module cleanly if currently running.
pub fn stop_managed_module(state: &AppState, id: &str) -> bool {
    let taken = {
        let mut guard = state
            .managed_module_processes
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.remove(id)
    };
    if let Some(entry) = taken {
        stop_single_entry(entry);
        true
    } else {
        false
    }
}

/// Stops all supervised portable module processes cleanly on graceful Desktop shutdown.
pub fn stop_all_managed_modules(state: &AppState) {
    let entries: Vec<ManagedModuleProc> = {
        let mut guard = state
            .managed_module_processes
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.drain().map(|(_, v)| v).collect()
    };
    for entry in entries {
        stop_single_entry(entry);
    }
}

/// Handles `start` / `stop` / `restart` for any managed portable service module.
pub async fn control_portable_module_service(
    state: &std::sync::Arc<AppState>,
    id: &str,
    action: &str,
) -> Result<serde_json::Value, (u16, String)> {
    let Some(spec) = portable_module_spec(id) else {
        return Err((404, format!("Unsupported module id: {id}")));
    };
    if !spec.is_service {
        return Err((
            400,
            format!(
                "Module '{}' does not support service action '{}'",
                id, action
            ),
        ));
    }

    match action {
        "start" => {
            let (port, secondary) = start_managed_module(state, id)
                .await
                .map_err(|e| (400u16, e))?;
            Ok(serde_json::json!({
                "ok": true,
                "running": true,
                "port": port,
                "ui_port": if id == "minio" { secondary } else { None::<u16> },
                "secondary_port": secondary,
            }))
        }
        "stop" => {
            let st = state.clone();
            let id_owned = id.to_string();
            let _ = tokio::task::spawn_blocking(move || stop_managed_module(&st, &id_owned)).await;
            Ok(serde_json::json!({ "ok": true, "running": false }))
        }
        "restart" => {
            let st = state.clone();
            let id_owned = id.to_string();
            let _ = tokio::task::spawn_blocking(move || stop_managed_module(&st, &id_owned)).await;
            let (port, secondary) = start_managed_module(state, id)
                .await
                .map_err(|e| (400u16, e))?;
            Ok(serde_json::json!({
                "ok": true,
                "running": true,
                "port": port,
                "ui_port": if id == "minio" { secondary } else { None::<u16> },
                "secondary_port": secondary,
            }))
        }
        _ => Err((400, format!("Unsupported service action '{}'", action))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn test_portable_module_catalog_has_12_unique_valid_entries() {
        assert_eq!(PORTABLE_MODULE_SPECS.len(), 12);
        let mut ids = HashSet::new();
        let valid_categories = ["runtimes", "databases", "caching", "devtools", "security"];
        for spec in PORTABLE_MODULE_SPECS {
            assert!(!spec.id.is_empty());
            assert!(ids.insert(spec.id), "Duplicate module id: {}", spec.id);
            assert_ne!(
                spec.id, "valkey",
                "Valkey must not be registered on Desktop"
            );
            assert!(
                valid_categories.contains(&spec.category),
                "Unexpected category '{}' for {}",
                spec.category,
                spec.id
            );
            assert!(!spec.name.is_empty());
            assert!(!spec.description.is_empty());
            assert!(spec.size_mb > 0);
            if spec.is_service {
                assert!(
                    spec.default_port.is_some(),
                    "Service {} needs default_port",
                    spec.id
                );
            }
        }
        assert!(ids.contains("nodejs"));
        assert!(ids.contains("bun"));
        assert!(ids.contains("git"));
        assert!(ids.contains("go"));
        assert!(ids.contains("uv"));
        assert!(ids.contains("postgres"));
        assert!(ids.contains("meilisearch"));
        assert!(ids.contains("minio"));
        assert!(ids.contains("sqlite3"));
        assert!(ids.contains("mailpit"));
        assert!(ids.contains("phpmyadmin"));
        assert!(ids.contains("caddy"));
    }

    #[test]
    fn test_parse_nodejs_index_json_picks_latest_lts_win_x64() {
        let sample = serde_json::json!([
            { "version": "v23.8.0", "lts": false, "files": ["win-x64-zip", "linux-x64"] },
            { "version": "v22.14.0", "lts": "Jod", "files": ["linux-x64"] },
            { "version": "v22.13.1", "lts": "Jod", "files": ["win-x64-zip", "win-x64-msi"] },
            { "version": "v20.18.3", "lts": "Iron", "files": ["win-x64-zip"] }
        ]);
        let parsed = parse_nodejs_index_json(&sample).expect("Should find LTS win-x64-zip");
        assert_eq!(parsed.tag, "v22.13.1");
        assert_eq!(parsed.version, "22.13.1");
        assert_eq!(parsed.filename, "node-v22.13.1-win-x64.zip");
        assert_eq!(
            parsed.zip_url,
            "https://nodejs.org/dist/v22.13.1/node-v22.13.1-win-x64.zip"
        );
        assert_eq!(
            parsed.shasums_url,
            "https://nodejs.org/dist/v22.13.1/SHASUMS256.txt"
        );
    }

    #[test]
    fn test_parse_go_dl_json_picks_stable_windows_amd64() {
        let sha_good = "a".repeat(64);
        let sha_rc = "b".repeat(64);
        let sample = serde_json::json!([
            {
                "version": "go1.25rc1",
                "stable": false,
                "files": [
                    {
                        "filename": "go1.25rc1.windows-amd64.zip",
                        "os": "windows",
                        "arch": "amd64",
                        "kind": "archive",
                        "sha256": sha_rc
                    }
                ]
            },
            {
                "version": "go1.24.1",
                "stable": true,
                "files": [
                    {
                        "filename": "go1.24.1.windows-amd64.msi",
                        "os": "windows",
                        "arch": "amd64",
                        "kind": "installer",
                        "sha256": "c".repeat(64)
                    },
                    {
                        "filename": "go1.24.1.windows-amd64.zip",
                        "os": "windows",
                        "arch": "amd64",
                        "kind": "archive",
                        "sha256": sha_good
                    }
                ]
            }
        ]);
        let parsed = parse_go_dl_json(&sample).expect("Should find stable windows-amd64 archive");
        assert_eq!(parsed.version, "1.24.1");
        assert_eq!(parsed.filename, "go1.24.1.windows-amd64.zip");
        assert_eq!(
            parsed.download_url,
            "https://go.dev/dl/go1.24.1.windows-amd64.zip"
        );
        assert_eq!(parsed.sha256, sha_good);
    }

    #[test]
    fn test_parse_sqlite_download_html_extracts_tools_zip() {
        let html = r#"
        <html><body>
        <!-- Download product data for scripts to read
        PRODUCT,3.49.1,2025/sqlite-amalgamation-3490100.zip,2841234,0123456789
        PRODUCT,3.49.1,2025/sqlite-tools-win-x64-3490100.zip,6123456,abcdef0123456789
        -->
        </body></html>
        "#;
        let parsed = parse_sqlite_download_html(html).expect("Should parse PRODUCT CSV line");
        assert_eq!(parsed.version, "3.49.1");
        assert_eq!(parsed.filename, "sqlite-tools-win-x64-3490100.zip");
        assert_eq!(
            parsed.download_url,
            "https://www.sqlite.org/2025/sqlite-tools-win-x64-3490100.zip"
        );
        assert_eq!(parsed.expected_size, Some(6123456));
    }

    #[tokio::test]
    async fn test_meilisearch_and_phpmyadmin_checksum_resolution_fail_closed() {
        let client = reqwest::Client::new();
        let rel_missing = GitHubReleaseData {
            tag_name: "v1.12.0".to_string(),
            html_url: "https://github.com/meilisearch/meilisearch/releases/tag/v1.12.0".to_string(),
            body: "Release notes without checksums".to_string(),
            assets: vec![(
                "meilisearch-windows-amd64.exe".to_string(),
                "https://example.invalid/meilisearch-windows-amd64.exe".to_string(),
            )],
        };
        let err = resolve_meilisearch_sha256(&client, &rel_missing, "meilisearch-windows-amd64.exe")
            .await
            .expect_err("missing meilisearch checksum must fail closed");
        assert!(err.contains("checksum"));

        let sha_good = "d".repeat(64);
        let rel_body = GitHubReleaseData {
            tag_name: "v1.12.0".to_string(),
            html_url: "https://github.com/meilisearch/meilisearch/releases/tag/v1.12.0".to_string(),
            body: format!("| `meilisearch-windows-amd64.exe` | `{sha_good}` |"),
            assets: vec![],
        };
        let ok_sha = resolve_meilisearch_sha256(&client, &rel_body, "meilisearch-windows-amd64.exe")
            .await
            .expect("meilisearch checksum in release notes should resolve");
        assert_eq!(ok_sha, sha_good);

        let pma_with_sha = PhpMyAdminReleaseInfo {
            version: "5.2.2".to_string(),
            filename: "phpMyAdmin-5.2.2-all-languages.zip".to_string(),
            download_url: "https://files.phpmyadmin.net/phpMyAdmin/5.2.2/phpMyAdmin-5.2.2-all-languages.zip".to_string(),
            sha256: Some(sha_good.clone()),
        };
        assert_eq!(
            resolve_phpmyadmin_sha256(&client, &pma_with_sha)
                .await
                .unwrap(),
            sha_good
        );

        let pma_missing_sha = PhpMyAdminReleaseInfo {
            version: "5.2.2".to_string(),
            filename: "phpMyAdmin-5.2.2-all-languages.zip".to_string(),
            download_url: "http://127.0.0.1:9/nonexistent.zip".to_string(),
            sha256: None,
        };
        assert!(
            resolve_phpmyadmin_sha256(&client, &pma_missing_sha)
                .await
                .is_err(),
            "missing/unreachable phpmyadmin .sha256 must fail closed"
        );
        assert!(ensure_https_url("http://example.com/a.zip", "SQLite3").is_err());
        assert!(ensure_https_url("https://example.com/a.zip", "SQLite3").is_ok());
    }

    #[test]
    fn test_parse_git_release_body_sha256() {
        let hash = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let other = "f".repeat(64);
        let body = format!(
            "## Checksums\n\
            Filename | SHA-256\n\
            -------- | -------\n\
            `Git-2.47.1-64-bit.exe` | `{other}`\n\
            `MinGit-2.47.1-64-bit.zip` | `{}`\n",
            hash.to_ascii_uppercase()
        );
        let got = parse_git_release_body_sha256(&body, "MinGit-2.47.1-64-bit.zip");
        assert_eq!(got.as_deref(), Some(hash));
        assert_eq!(
            parse_git_release_body_sha256(&body, "Missing-Asset.zip"),
            None
        );
    }
}

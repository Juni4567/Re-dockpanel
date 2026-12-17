pub mod hosts;

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct PhpRuntimeEntry {
    pub version: String,
    pub php_exe: String,
    #[serde(default)]
    pub php_cgi_exe: Option<String>,
    #[serde(default)]
    pub php_ini: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct MariadbRuntimeEntry {
    pub installed: bool,
    pub running: bool,
    pub host: String,
    pub port: u16,
    pub user: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub client_bin: Option<String>,
    #[serde(default)]
    pub dump_bin: Option<String>,
    #[serde(default)]
    pub data_dir: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct SiteRuntimeEntry {
    pub id: String,
    pub domain: String,
    pub runtime: String,
    pub php_version: String,
    #[serde(default)]
    pub php_preset: Option<String>,
    pub document_root: String,
    pub url: String,
    #[serde(default)]
    pub db_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct RuntimeManifest {
    pub schema_version: u32,
    pub updated_at: String,
    pub dockpanel_dir: String,
    pub shims_dir: String,
    pub path_exposed: bool,
    #[serde(default)]
    pub api_port: Option<u16>,
    #[serde(default)]
    pub api_url: Option<String>,
    pub default_php_version: String,
    #[serde(default)]
    pub php: BTreeMap<String, PhpRuntimeEntry>,
    pub mariadb: MariadbRuntimeEntry,
    #[serde(default)]
    pub tools: BTreeMap<String, String>,
    #[serde(default)]
    pub sites: Vec<SiteRuntimeEntry>,
}

pub fn dockpanel_root_dir() -> PathBuf {
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join("DockPanel")
}

pub fn runtime_manifest_path(root_dir: &Path) -> PathBuf {
    root_dir.join("runtime.json")
}

pub fn shims_dir_path(root_dir: &Path) -> PathBuf {
    root_dir.join("bin").join("shims")
}

/// Path to the synced AI-agent skill guide (`~/DockPanel/SKILL.md`).
pub fn agent_skill_path(root_dir: &Path) -> PathBuf {
    root_dir.join("SKILL.md")
}

/// Writes `SKILL.md` into `root_dir`, skipping disk writes when the content is already identical.
pub fn sync_agent_skill_file(root_dir: &Path, skill_markdown: &str) -> Result<PathBuf, String> {
    fs::create_dir_all(root_dir)
        .map_err(|e| format!("Failed creating runtime directory: {}", e))?;
    let path = agent_skill_path(root_dir);
    let unchanged = fs::read_to_string(&path)
        .map(|existing| existing == skill_markdown)
        .unwrap_or(false);
    if !unchanged {
        fs::write(&path, skill_markdown.as_bytes())
            .map_err(|e| format!("Failed writing agent SKILL.md: {}", e))?;
    }
    Ok(path)
}

/// Path to the per-session Desktop API bearer token file (`~/DockPanel/.api-token`).
/// Stored separately from `runtime.json` so `dockpanel env` and MCP `get_runtime_env`
/// never expose the live API session token.
pub fn api_token_path(root_dir: &Path) -> PathBuf {
    root_dir.join(".api-token")
}

/// Writes the active Desktop API bearer token so `dockpanel-cli` can authenticate
/// local API calls (e.g., `dockpanel wp`).
pub fn write_api_token(root_dir: &Path, token: &str) -> Result<(), String> {
    fs::create_dir_all(root_dir)
        .map_err(|e| format!("Failed creating runtime directory: {}", e))?;
    let path = api_token_path(root_dir);
    fs::write(&path, token.trim().as_bytes())
        .map_err(|e| format!("Failed writing API token file: {}", e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// Reads the active Desktop API bearer token from `DOCKPANEL_API_TOKEN` or `.api-token`.
pub fn read_api_token(root_dir: &Path) -> Option<String> {
    if let Ok(env_tok) = std::env::var("DOCKPANEL_API_TOKEN") {
        let t = env_tok.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    fs::read_to_string(api_token_path(root_dir))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Removes the per-session Desktop API bearer token file on clean shutdown.
pub fn remove_api_token(root_dir: &Path) {
    let _ = fs::remove_file(api_token_path(root_dir));
}

impl RuntimeManifest {
    /// Returns a copy safe to serialize to CLI/MCP output with secrets redacted.
    pub fn redacted_for_output(&self) -> Self {
        let mut copy = self.clone();
        if !copy.mariadb.password.is_empty() {
            copy.mariadb.password = "[REDACTED]".to_string();
        }
        copy
    }
}

/// Rejects Windows batch (`cmd.exe`) metacharacters before interpolating values into `.cmd` shims.
fn is_safe_cmd_value(val: &str) -> bool {
    !val.is_empty()
        && !val.contains(|c: char| {
            matches!(
                c,
                '&' | '|' | '<' | '>' | '^' | '%' | '!' | '"' | '\r' | '\n' | '\0'
            )
        })
}

/// Atomically writes `runtime.json` so external tools/agents never read a partial write.
pub fn write_manifest(path: &Path, manifest: &RuntimeManifest) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed creating runtime manifest directory: {}", e))?;
    }
    let json = serde_json::to_string_pretty(manifest)
        .map_err(|e| format!("Failed serializing runtime manifest: {}", e))?;
    let tmp_path = path.with_extension("json.tmp");
    fs::write(&tmp_path, json.as_bytes())
        .map_err(|e| format!("Failed writing runtime manifest temp file: {}", e))?;
    if let Err(rename_err) = fs::rename(&tmp_path, path) {
        // Fallback when destination is momentarily held open on Windows
        let fallback = fs::write(path, json.as_bytes());
        let _ = fs::remove_file(&tmp_path);
        fallback.map_err(|e| {
            format!(
                "Failed committing runtime manifest ({}): {}",
                rename_err, e
            )
        })?;
    }
    Ok(())
}

pub fn read_manifest(path: &Path) -> Result<RuntimeManifest, String> {
    let content = fs::read_to_string(path)
        .map_err(|e| format!("Failed reading '{}': {}", path.display(), e))?;
    serde_json::from_str(&content)
        .map_err(|e| format!("Invalid runtime manifest '{}': {}", path.display(), e))
}

/// Normalizes version strings such as `"8.3"`, `"php83"`, `"php-8.1.2"`, or `"v8.2.15"` -> `"8.3"`.
pub fn normalize_php_version_token(raw: &str) -> Option<String> {
    let mut s = raw.trim().to_ascii_lowercase();
    if let Some(rest) = s.strip_prefix("php") {
        s = rest.trim_start_matches(['-', '_']).to_string();
    }
    if let Some(rest) = s.strip_prefix('v') {
        s = rest.to_string();
    }
    let s = s.trim();
    if s.is_empty() || s == "auto" {
        return None;
    }
    if s.contains('.') {
        let mut parts = s.split('.');
        let major = parts.next()?.trim();
        let minor = parts.next()?.trim();
        if major.chars().all(|c| c.is_ascii_digit()) && minor.chars().all(|c| c.is_ascii_digit()) {
            return Some(format!("{}.{}", major, minor));
        }
    } else if s.len() == 2 && s.chars().all(|c| c.is_ascii_digit()) {
        return Some(format!("{}.{}", &s[..1], &s[1..2]));
    }
    None
}

fn find_php_entry<'a>(manifest: &'a RuntimeManifest, version: &str) -> Option<&'a PhpRuntimeEntry> {
    if let Some(exact) = manifest.php.get(version) {
        return Some(exact);
    }
    let norm = normalize_php_version_token(version)?;
    manifest.php.get(&norm)
}

fn normalize_path_for_prefix(p: &Path) -> String {
    let s = p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_string();
    #[cfg(windows)]
    {
        s.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        s
    }
}

fn path_is_within(child: &Path, root: &Path) -> bool {
    let c = normalize_path_for_prefix(child);
    let r = normalize_path_for_prefix(root);
    if r.is_empty() {
        return false;
    }
    if c == r {
        return true;
    }
    c.starts_with(&format!("{}\\", r)) || c.starts_with(&format!("{}/", r))
}

fn read_php_version_file(start_dir: &Path) -> Option<String> {
    let mut cur = Some(start_dir);
    while let Some(dir) = cur {
        let dotfile = dir.join(".php-version");
        if dotfile.is_file() {
            if let Ok(text) = fs::read_to_string(&dotfile) {
                if let Some(first_line) = text.lines().find(|l| !l.trim().is_empty()) {
                    if let Some(norm) = normalize_php_version_token(first_line) {
                        return Some(norm);
                    }
                }
            }
        }
        cur = dir.parent();
    }
    None
}

/// Resolves the best PHP entry using priority:
/// explicit version > `DOCKPANEL_PHP_VERSION` env > `.php-version` dotfile > matching site root > default > highest installed.
pub fn resolve_php_for_invocation<'a>(
    manifest: &'a RuntimeManifest,
    explicit_version: Option<&str>,
    env_version: Option<&str>,
    cwd: Option<&Path>,
) -> Option<&'a PhpRuntimeEntry> {
    if let Some(v) = explicit_version.and_then(normalize_php_version_token) {
        if let Some(entry) = find_php_entry(manifest, &v) {
            return Some(entry);
        }
    }
    if let Some(v) = env_version.and_then(normalize_php_version_token) {
        if let Some(entry) = find_php_entry(manifest, &v) {
            return Some(entry);
        }
    }
    if let Some(dir) = cwd {
        if let Some(v) = read_php_version_file(dir) {
            if let Some(entry) = find_php_entry(manifest, &v) {
                return Some(entry);
            }
        }
        // Match deepest registered site document_root containing cwd
        let mut best_site: Option<&SiteRuntimeEntry> = None;
        for site in &manifest.sites {
            let root = Path::new(&site.document_root);
            if path_is_within(dir, root) {
                let is_deeper = best_site
                    .map(|prev| site.document_root.len() > prev.document_root.len())
                    .unwrap_or(true);
                if is_deeper {
                    best_site = Some(site);
                }
            }
        }
        if let Some(site) = best_site {
            if let Some(entry) = find_php_entry(manifest, &site.php_version) {
                return Some(entry);
            }
        }
    }
    if !manifest.default_php_version.trim().is_empty() {
        if let Some(entry) = find_php_entry(manifest, &manifest.default_php_version) {
            return Some(entry);
        }
    }
    manifest.php.values().next_back()
}

fn has_cli_flag(args: &[String], short_flag: &str, long_prefix: &str) -> bool {
    args.iter().any(|a| {
        a == short_flag
            || (a.starts_with(short_flag) && a.len() > short_flag.len())
            || a == long_prefix.trim_end_matches('=')
            || a.starts_with(long_prefix)
    })
}

/// Prepends DockPanel MariaDB host/port/user defaults unless the caller overrode those flags.
pub fn build_mariadb_client_args(
    manifest: &RuntimeManifest,
    user_args: &[String],
) -> Vec<String> {
    let mut out = Vec::new();
    let host = if manifest.mariadb.host.trim().is_empty() {
        "127.0.0.1"
    } else {
        manifest.mariadb.host.trim()
    };
    let port = if manifest.mariadb.port == 0 {
        3306
    } else {
        manifest.mariadb.port
    };
    let user = if manifest.mariadb.user.trim().is_empty() {
        "root"
    } else {
        manifest.mariadb.user.trim()
    };

    if !has_cli_flag(user_args, "-h", "--host=") {
        out.push(format!("--host={}", host));
    }
    if !has_cli_flag(user_args, "-P", "--port=") {
        out.push(format!("--port={}", port));
    }
    if !has_cli_flag(user_args, "-u", "--user=") {
        out.push(format!("--user={}", user));
    }
    out.extend(user_args.iter().cloned());
    out
}

/// Returns `true` if `a` and `b` refer to the exact same underlying file (same NTFS hardlink
/// / inode) so alias shims consume zero extra bytes on disk.
pub fn are_same_file_hardlink(a: &Path, b: &Path) -> bool {
    file_identity_key(a)
        .zip(file_identity_key(b))
        .map(|(ka, kb)| ka == kb)
        .unwrap_or(false)
}

#[cfg(windows)]
fn file_identity_key(path: &Path) -> Option<(u32, u64)> {
    use std::os::windows::io::AsRawHandle;

    #[repr(C)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    #[repr(C)]
    struct ByHandleFileInformation {
        file_attributes: u32,
        creation_time: FileTime,
        last_access_time: FileTime,
        last_write_time: FileTime,
        volume_serial_number: u32,
        file_size_high: u32,
        file_size_low: u32,
        number_of_links: u32,
        file_index_high: u32,
        file_index_low: u32,
    }
    extern "system" {
        fn GetFileInformationByHandle(
            h_file: *mut std::ffi::c_void,
            lp_file_information: *mut ByHandleFileInformation,
        ) -> i32;
    }

    let file = fs::File::open(path).ok()?;
    let mut info = std::mem::MaybeUninit::<ByHandleFileInformation>::zeroed();
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) };
    if ok == 0 {
        return None;
    }
    let info = unsafe { info.assume_init() };
    let index = ((info.file_index_high as u64) << 32) | (info.file_index_low as u64);
    Some((info.volume_serial_number, index))
}

#[cfg(not(windows))]
fn file_identity_key(path: &Path) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = fs::metadata(path).ok()?;
        Some((m.dev(), m.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

/// Computes actual physical disk bytes used in `shims_dir`, counting NTFS-hardlinked alias shims
/// only once instead of N times.
pub fn shims_actual_disk_bytes(shims_dir: &Path) -> u64 {
    let Ok(rd) = fs::read_dir(shims_dir) else {
        return 0;
    };
    let mut seen = BTreeSet::new();
    let mut total = 0u64;
    for entry in rd.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let len = entry.metadata().map(|m| m.len()).unwrap_or(0);
        if let Some(key) = file_identity_key(&p) {
            if !seen.insert(key) {
                continue;
            }
        }
        total = total.saturating_add(len);
    }
    total
}

fn install_exe_shim(cli_exe: &Path, dst_exe: &Path) -> Result<(), String> {
    if are_same_file_hardlink(cli_exe, dst_exe) {
        return Ok(());
    }
    if let (Ok(src_meta), Ok(dst_meta)) = (fs::metadata(cli_exe), fs::metadata(dst_exe)) {
        if src_meta.len() == dst_meta.len()
            && src_meta.modified().ok() == dst_meta.modified().ok()
        {
            return Ok(());
        }
    }
    if dst_exe.exists() {
        let _ = fs::remove_file(dst_exe);
    }
    if fs::hard_link(cli_exe, dst_exe).is_err() {
        fs::copy(cli_exe, dst_exe).map_err(|e| {
            format!(
                "Failed copying '{}' to '{}': {}",
                cli_exe.display(),
                dst_exe.display(),
                e
            )
        })?;
    }
    Ok(())
}

pub const PORTABLE_TOOL_SHIMS: &[&str] = &[
    "composer",
    "wp",
    "redis-cli",
    "redis-server",
    "cloudflared",
    "mkcert",
    "node",
    "npm",
    "npx",
    "bun",
    "git",
    "go",
    "uv",
    "uvx",
    "psql",
    "pg_dump",
    "sqlite3",
    "caddy",
    "meilisearch",
    "minio",
    "mailpit",
];

fn write_cmd_shim(
    shims_dir: &Path,
    name: &str,
    target_exe: &str,
    manifest: &RuntimeManifest,
) -> Result<(), String> {
    if !is_safe_cmd_value(target_exe) {
        return Err(format!(
            "Refusing to write .cmd shim '{}': unsafe characters in executable path",
            name
        ));
    }
    let cmd_path = shims_dir.join(format!("{}.cmd", name));
    let body = if matches!(name, "mariadb" | "mysql" | "mariadb-dump" | "mysqldump") {
        let host = if manifest.mariadb.host.is_empty() {
            "127.0.0.1"
        } else {
            manifest.mariadb.host.as_str()
        };
        let port = if manifest.mariadb.port == 0 { 3306 } else { manifest.mariadb.port };
        let user = if manifest.mariadb.user.is_empty() { "root" } else { manifest.mariadb.user.as_str() };
        if !is_safe_cmd_value(host) || !is_safe_cmd_value(user) {
            return Err(format!(
                "Refusing to write .cmd shim '{}': unsafe characters in MariaDB host or user",
                name
            ));
        }
        format!(
            "@echo off\r\n\"{}\" --host={} --port={} --user={} %*\r\n",
            target_exe, host, port, user
        )
    } else if matches!(name, "composer" | "wp") {
        let php = resolve_php_for_invocation(manifest, None, None, None).ok_or_else(|| {
            format!("Cannot write .cmd shim '{}': no PHP runtime configured", name)
        })?;
        if !is_safe_cmd_value(&php.php_exe) {
            return Err(format!(
                "Refusing to write .cmd shim '{}': unsafe characters in PHP path",
                name
            ));
        }
        format!("@echo off\r\n\"{}\" \"{}\" %*\r\n", php.php_exe, target_exe)
    } else if target_exe.to_ascii_lowercase().ends_with(".cmd")
        || target_exe.to_ascii_lowercase().ends_with(".bat")
    {
        format!("@echo off\r\ncall \"{}\" %*\r\n", target_exe)
    } else {
        format!("@echo off\r\n\"{}\" %*\r\n", target_exe)
    };
    let unchanged = fs::read_to_string(&cmd_path)
        .map(|existing| existing == body)
        .unwrap_or(false);
    if !unchanged {
        fs::write(&cmd_path, body)
            .map_err(|e| format!("Failed writing shim '{}': {}", cmd_path.display(), e))?;
    }
    Ok(())
}

fn is_managed_shim_filename(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let stem = lower
        .strip_suffix(".exe")
        .or_else(|| lower.strip_suffix(".cmd"))
        .unwrap_or("");
    if stem.is_empty() {
        return false;
    }
    if matches!(
        stem,
        "dockpanel" | "php" | "mariadb" | "mysql" | "mariadb-dump" | "mysqldump"
    ) || PORTABLE_TOOL_SHIMS.contains(&stem)
    {
        return true;
    }
    if let Some(rest) = stem.strip_prefix("php") {
        return !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit() || c == '.');
    }
    false
}

/// Synchronizes CLI & versioned shims inside `shims_dir` and removes stale shims.
pub fn sync_agent_shims(
    shims_dir: &Path,
    cli_exe: Option<&Path>,
    manifest: &RuntimeManifest,
) -> Result<Vec<String>, String> {
    fs::create_dir_all(shims_dir)
        .map_err(|e| format!("Failed creating shims dir '{}': {}", shims_dir.display(), e))?;

    let mut desired: Vec<(String, String)> = Vec::new();
    let cli_available = cli_exe.filter(|p| p.is_file());

    if let Some(cli) = cli_available {
        desired.push(("dockpanel".to_string(), cli.to_string_lossy().to_string()));
    }

    let default_php_opt = resolve_php_for_invocation(manifest, None, None, None);
    if let Some(default_php) = default_php_opt {
        desired.push(("php".to_string(), default_php.php_exe.clone()));
    }
    for (ver, entry) in &manifest.php {
        let compact = ver.replace('.', "");
        desired.push((format!("php{}", compact), entry.php_exe.clone()));
    }
    if let Some(client) = manifest.mariadb.client_bin.as_deref().filter(|s| !s.is_empty()) {
        desired.push(("mariadb".to_string(), client.to_string()));
        desired.push(("mysql".to_string(), client.to_string()));
    }
    if let Some(dump) = manifest.mariadb.dump_bin.as_deref().filter(|s| !s.is_empty()) {
        desired.push(("mariadb-dump".to_string(), dump.to_string()));
        desired.push(("mysqldump".to_string(), dump.to_string()));
    }
    for &tool in PORTABLE_TOOL_SHIMS {
        if let Some(bin_path) = manifest.tools.get(tool).map(String::as_str).filter(|s| !s.trim().is_empty()) {
            if matches!(tool, "composer" | "wp") && default_php_opt.is_none() {
                continue;
            }
            desired.push((tool.to_string(), bin_path.to_string()));
        }
    }

    let mut desired_files = BTreeSet::new();
    let mut created_names = Vec::new();

    // Install ONE canonical copy of dockpanel.exe inside `shims_dir` first, then NTFS-hardlink
    // all alias shims (`php.exe`, `php83.exe`, `mysql.exe`, etc.) to that same-directory file
    // so all aliases consume ZERO extra bytes on disk (falling back to ~90-byte .cmd shims on
    // non-NTFS volumes instead of copying a multi-MB .exe N times).
    let canonical_shim_exe = if let Some(cli) = cli_available {
        let p = shims_dir.join("dockpanel.exe");
        install_exe_shim(cli, &p)?;
        Some(p)
    } else {
        None
    };

    for (name, target_exe) in &desired {
        if let Some(ref canonical_exe) = canonical_shim_exe {
            if name == "dockpanel" {
                desired_files.insert("dockpanel.exe".to_string());
            } else {
                let alias_exe = shims_dir.join(format!("{}.exe", name));
                let linked = if are_same_file_hardlink(canonical_exe, &alias_exe) {
                    true
                } else {
                    if alias_exe.exists() {
                        let _ = fs::remove_file(&alias_exe);
                    }
                    fs::hard_link(canonical_exe, &alias_exe).is_ok()
                };
                if linked {
                    desired_files.insert(format!("{}.exe", name).to_ascii_lowercase());
                } else {
                    write_cmd_shim(shims_dir, name, target_exe, manifest)?;
                    desired_files.insert(format!("{}.cmd", name).to_ascii_lowercase());
                }
            }
        } else {
            write_cmd_shim(shims_dir, name, target_exe, manifest)?;
            desired_files.insert(format!("{}.cmd", name).to_ascii_lowercase());
        }
        created_names.push(name.clone());
    }

    if let Ok(entries) = fs::read_dir(shims_dir) {
        for entry in entries.flatten() {
            let fname = entry.file_name().to_string_lossy().to_string();
            if is_managed_shim_filename(&fname) && !desired_files.contains(&fname.to_ascii_lowercase()) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }

    Ok(created_names)
}

/// Pure helper that adds or removes `entry` in a Windows `;`-separated PATH string idempotently.
pub fn merge_path_var(current_path: &str, entry: &Path, enable: bool) -> (String, bool) {
    let target_norm = entry
        .to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_string();
    let mut parts: Vec<String> = current_path
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect();

    let matches_target = |p: &str| {
        p.replace('/', "\\")
            .trim_end_matches('\\')
            .eq_ignore_ascii_case(&target_norm)
    };

    if enable {
        if parts.iter().any(|p| matches_target(p)) {
            return (current_path.to_string(), false);
        }
        parts.push(entry.to_string_lossy().to_string());
        (parts.join(";"), true)
    } else {
        let before = parts.len();
        parts.retain(|p| !matches_target(p));
        if parts.len() == before {
            return (current_path.to_string(), false);
        }
        (parts.join(";"), true)
    }
}

/// Adds or removes `shims_dir` from Windows `HKCU\Environment\Path` cleanly without spawning a console.
#[cfg(windows)]
pub fn sync_windows_user_path(shims_dir: &Path, enable: bool) -> Result<bool, String> {
    use std::ffi::c_void;

    const HKEY_CURRENT_USER: isize = -2147483647isize; // 0x80000001u32 as i32 as isize
    const KEY_READ: u32 = 0x20019;
    const KEY_WRITE: u32 = 0x20006;
    const REG_SZ: u32 = 1;
    const REG_EXPAND_SZ: u32 = 2;
    const ERROR_SUCCESS: i32 = 0;
    const ERROR_FILE_NOT_FOUND: i32 = 2;
    const HWND_BROADCAST: isize = 0xFFFF;
    const WM_SETTINGCHANGE: u32 = 0x001A;
    const SMTO_ABORTIFHUNG: u32 = 0x0002;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegOpenKeyExW(
            hkey: isize,
            sub_key: *const u16,
            options: u32,
            sam_desired: u32,
            phk_result: *mut isize,
        ) -> i32;
        fn RegQueryValueExW(
            hkey: isize,
            value_name: *const u16,
            reserved: *const u32,
            val_type: *mut u32,
            data: *mut u8,
            data_len: *mut u32,
        ) -> i32;
        fn RegSetValueExW(
            hkey: isize,
            value_name: *const u16,
            reserved: u32,
            val_type: u32,
            data: *const u8,
            data_len: u32,
        ) -> i32;
        fn RegCloseKey(hkey: isize) -> i32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn SendMessageTimeoutW(
            hwnd: isize,
            msg: u32,
            wparam: usize,
            lparam: isize,
            flags: u32,
            timeout: u32,
            result: *mut usize,
        ) -> isize;
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    let subkey = to_wide("Environment");
    let val_name = to_wide("Path");
    let mut hkey: isize = 0;
    let open_rc = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_READ | KEY_WRITE,
            &mut hkey,
        )
    };
    if open_rc != ERROR_SUCCESS {
        return Err(format!("RegOpenKeyExW(HKCU\\Environment) failed: {}", open_rc));
    }

    struct KeyGuard(isize);
    impl Drop for KeyGuard {
        fn drop(&mut self) {
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }
    let _guard = KeyGuard(hkey);

    let mut reg_type: u32 = REG_EXPAND_SZ;
    let mut byte_len: u32 = 0;
    let query_rc = unsafe {
        RegQueryValueExW(
            hkey,
            val_name.as_ptr(),
            std::ptr::null(),
            &mut reg_type,
            std::ptr::null_mut(),
            &mut byte_len,
        )
    };

    let current_path = if query_rc == ERROR_FILE_NOT_FOUND || byte_len == 0 {
        reg_type = REG_EXPAND_SZ;
        String::new()
    } else if query_rc != ERROR_SUCCESS {
        return Err(format!("RegQueryValueExW(Path) failed: {}", query_rc));
    } else {
        let mut buf: Vec<u16> = vec![0u16; (byte_len as usize / 2) + 1];
        let mut actual_len = (buf.len() * 2) as u32;
        let rc2 = unsafe {
            RegQueryValueExW(
                hkey,
                val_name.as_ptr(),
                std::ptr::null(),
                &mut reg_type,
                buf.as_mut_ptr() as *mut u8,
                &mut actual_len,
            )
        };
        if rc2 != ERROR_SUCCESS {
            return Err(format!("RegQueryValueExW(Path data) failed: {}", rc2));
        }
        let u16_len = (actual_len as usize) / 2;
        let trimmed = buf[..u16_len]
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(u16_len);
        String::from_utf16_lossy(&buf[..trimmed])
    };

    let (next_path, changed) = merge_path_var(&current_path, shims_dir, enable);
    if !changed {
        return Ok(false);
    }

    let write_type = if reg_type == REG_SZ { REG_SZ } else { REG_EXPAND_SZ };
    let wide_next = to_wide(&next_path);
    let set_rc = unsafe {
        RegSetValueExW(
            hkey,
            val_name.as_ptr(),
            0,
            write_type,
            wide_next.as_ptr() as *const u8,
            (wide_next.len() * 2) as u32,
        )
    };
    if set_rc != ERROR_SUCCESS {
        return Err(format!("RegSetValueExW(Path) failed: {}", set_rc));
    }

    let env_wide = to_wide("Environment");
    let mut msg_res: usize = 0;
    unsafe {
        let _ = SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            env_wide.as_ptr() as isize,
            SMTO_ABORTIFHUNG,
            250,
            &mut msg_res,
        );
    }
    let _ = std::ptr::null::<c_void>();
    Ok(true)
}

#[cfg(not(windows))]
pub fn sync_windows_user_path(_shims_dir: &Path, _enable: bool) -> Result<bool, String> {
    Ok(false)
}

/// Identifies shim dispatch role when the multi-call binary is invoked as `php.exe`, `php83.exe`, `mysql.exe`, etc.
pub fn detect_shim_role(argv0: &str) -> Option<String> {
    let fname = Path::new(argv0)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(argv0)
        .to_ascii_lowercase();
    let stem = fname
        .strip_suffix(".exe")
        .or_else(|| fname.strip_suffix(".cmd"))
        .unwrap_or(&fname);

    if matches!(
        stem,
        "php" | "mariadb" | "mysql" | "mariadb-dump" | "mysqldump"
    ) || PORTABLE_TOOL_SHIMS.contains(&stem)
    {
        return Some(stem.to_string());
    }
    if let Some(rest) = stem.strip_prefix("php") {
        if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit() || c == '.') {
            return Some(stem.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_manifest(root: &Path) -> RuntimeManifest {
        let mut php = BTreeMap::new();
        php.insert(
            "8.3".to_string(),
            PhpRuntimeEntry {
                version: "8.3".to_string(),
                php_exe: root.join("bin/php/8.3/php.exe").to_string_lossy().to_string(),
                php_cgi_exe: Some(root.join("bin/php/8.3/php-cgi.exe").to_string_lossy().to_string()),
                php_ini: Some(root.join("bin/php/8.3/php.ini").to_string_lossy().to_string()),
            },
        );
        php.insert(
            "8.1".to_string(),
            PhpRuntimeEntry {
                version: "8.1".to_string(),
                php_exe: root.join("bin/php/8.1/php.exe").to_string_lossy().to_string(),
                php_cgi_exe: None,
                php_ini: None,
            },
        );
        RuntimeManifest {
            schema_version: 1,
            updated_at: "2026-11-30T08:00:00Z".to_string(),
            dockpanel_dir: root.to_string_lossy().to_string(),
            shims_dir: shims_dir_path(root).to_string_lossy().to_string(),
            path_exposed: true,
            api_port: Some(54321),
            api_url: Some("http://127.0.0.1:54321/api".to_string()),
            default_php_version: "8.3".to_string(),
            php,
            mariadb: MariadbRuntimeEntry {
                installed: true,
                running: true,
                host: "127.0.0.1".to_string(),
                port: 3307,
                user: "root".to_string(),
                password: String::new(),
                client_bin: Some(root.join("bin/mariadb/11.4/bin/mariadb.exe").to_string_lossy().to_string()),
                dump_bin: Some(root.join("bin/mariadb/11.4/bin/mariadb-dump.exe").to_string_lossy().to_string()),
                data_dir: root.join("mariadb-data").to_string_lossy().to_string(),
            },
            tools: BTreeMap::new(),
            sites: vec![SiteRuntimeEntry {
                id: "site-1".to_string(),
                domain: "shop.local".to_string(),
                runtime: "php".to_string(),
                php_version: "8.1".to_string(),
                php_preset: Some("wordpress".to_string()),
                document_root: root.join("sites/shop.local").to_string_lossy().to_string(),
                url: "https://shop.local".to_string(),
                db_name: Some("shop_local_wp".to_string()),
            }],
        }
    }

    #[test]
    fn test_manifest_write_and_read_roundtrip() {
        let tmp = std::env::temp_dir().join(format!("dp_rt_rw_{}", chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)));
        std::fs::create_dir_all(&tmp).unwrap();
        let manifest = sample_manifest(&tmp);
        let path = runtime_manifest_path(&tmp);

        write_manifest(&path, &manifest).unwrap();
        let loaded = read_manifest(&path).unwrap();
        assert_eq!(loaded, manifest);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_resolve_php_binary_priority_explicit_env_dotfile_site_default() {
        let tmp = std::env::temp_dir().join(format!("dp_rt_res_{}", chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)));
        let site_dir = tmp.join("sites/shop.local");
        let sub_dir = site_dir.join("wp-content/plugins");
        let custom_dir = tmp.join("custom-proj");
        std::fs::create_dir_all(&sub_dir).unwrap();
        std::fs::create_dir_all(&custom_dir).unwrap();
        std::fs::write(custom_dir.join(".php-version"), "v8.1.27\n").unwrap();

        let manifest = sample_manifest(&tmp);

        assert_eq!(
            resolve_php_for_invocation(&manifest, Some("8.1"), Some("8.3"), Some(&site_dir)).map(|p| p.version.as_str()),
            Some("8.1")
        );
        assert_eq!(
            resolve_php_for_invocation(&manifest, None, Some("8.3"), Some(&custom_dir)).map(|p| p.version.as_str()),
            Some("8.3")
        );
        assert_eq!(
            resolve_php_for_invocation(&manifest, None, None, Some(&custom_dir)).map(|p| p.version.as_str()),
            Some("8.1")
        );
        assert_eq!(
            resolve_php_for_invocation(&manifest, None, None, Some(&sub_dir)).map(|p| p.version.as_str()),
            Some("8.1")
        );
        assert_eq!(
            resolve_php_for_invocation(&manifest, None, None, Some(&tmp)).map(|p| p.version.as_str()),
            Some("8.3")
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_mariadb_client_args_injects_connection_defaults_unless_overridden() {
        let tmp = std::env::temp_dir().join("dp_rt_mdb");
        let manifest = sample_manifest(&tmp);

        let args = build_mariadb_client_args(&manifest, &["-e".to_string(), "SHOW DATABASES;".to_string()]);
        assert!(args.contains(&"--host=127.0.0.1".to_string()));
        assert!(args.contains(&"--port=3307".to_string()));
        assert!(args.contains(&"--user=root".to_string()));
        assert_eq!(&args[args.len() - 2..], &["-e".to_string(), "SHOW DATABASES;".to_string()]);

        let custom = build_mariadb_client_args(&manifest, &["-P".to_string(), "3309".to_string()]);
        assert!(!custom.iter().any(|a| a.starts_with("--port=")));
        assert!(custom.contains(&"--host=127.0.0.1".to_string()));
    }

    #[test]
    fn test_sync_shims_creates_versioned_php_mysql_and_cleans_stale() {
        let tmp = std::env::temp_dir().join(format!("dp_rt_shims_{}", chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)));
        let shims = shims_dir_path(&tmp);
        std::fs::create_dir_all(&shims).unwrap();
        std::fs::write(shims.join("php74.cmd"), "stale").unwrap();
        std::fs::write(shims.join("php74.exe"), "stale").unwrap();

        let fake_cli = tmp.join("dockpanel-cli.exe");
        std::fs::write(&fake_cli, b"MZfakecli").unwrap();

        let manifest = sample_manifest(&tmp);
        let created = sync_agent_shims(&shims, Some(&fake_cli), &manifest).unwrap();

        assert!(shims.join("dockpanel.exe").is_file());
        assert!(shims.join("php.exe").is_file());
        assert!(shims.join("php83.exe").is_file());
        assert!(shims.join("php81.exe").is_file());
        assert!(shims.join("mariadb.exe").is_file());
        assert!(shims.join("mysql.exe").is_file());
        assert!(shims.join("mysqldump.exe").is_file());
        assert!(shims.join("mariadb-dump.exe").is_file());
        assert!(!shims.join("php74.exe").exists());
        assert!(!shims.join("php74.cmd").exists());
        assert!(created.iter().any(|c| c == "php83"));

        // Verify zero-byte hardlink deduplication across all alias shims
        assert!(are_same_file_hardlink(&shims.join("dockpanel.exe"), &shims.join("php.exe")));
        assert!(are_same_file_hardlink(&shims.join("dockpanel.exe"), &shims.join("php83.exe")));
        assert!(are_same_file_hardlink(&shims.join("dockpanel.exe"), &shims.join("mysql.exe")));
        assert_eq!(shims_actual_disk_bytes(&shims), b"MZfakecli".len() as u64);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_merge_path_var_is_idempotent_on_add_and_remove() {
        let entry = Path::new(r"C:\Users\alice\DockPanel\bin\shims");
        let (added, changed) = merge_path_var(r"C:\Windows\System32;C:\Tools\", entry, true);
        assert!(changed);
        assert_eq!(added, r"C:\Windows\System32;C:\Tools\;C:\Users\alice\DockPanel\bin\shims");

        let (again, changed_again) = merge_path_var(&added, entry, true);
        assert!(!changed_again);
        assert_eq!(again, added);

        let (removed, changed_rm) = merge_path_var(r"C:\Windows\System32;C:\Users\alice\DockPanel\bin\shims\", entry, false);
        assert!(changed_rm);
        assert_eq!(removed, r"C:\Windows\System32");
    }

    #[test]
    fn test_detect_shim_role_from_argv0() {
        assert_eq!(detect_shim_role(r"C:\Users\x\DockPanel\bin\shims\php.exe").as_deref(), Some("php"));
        assert_eq!(detect_shim_role(r"C:\Users\x\DockPanel\bin\shims\php83.exe").as_deref(), Some("php83"));
        assert_eq!(detect_shim_role("mysql.cmd").as_deref(), Some("mysql"));
        assert_eq!(detect_shim_role("mysqldump").as_deref(), Some("mysqldump"));
        assert_eq!(detect_shim_role("composer.exe").as_deref(), Some("composer"));
        assert_eq!(detect_shim_role("wp.cmd").as_deref(), Some("wp"));
        assert_eq!(detect_shim_role("redis-cli.exe").as_deref(), Some("redis-cli"));
        assert_eq!(detect_shim_role("redis-server").as_deref(), Some("redis-server"));
        assert_eq!(detect_shim_role("cloudflared.exe").as_deref(), Some("cloudflared"));
        assert_eq!(detect_shim_role("mkcert.exe").as_deref(), Some("mkcert"));
        assert_eq!(detect_shim_role("node.exe").as_deref(), Some("node"));
        assert_eq!(detect_shim_role("npm.cmd").as_deref(), Some("npm"));
        assert_eq!(detect_shim_role("npx.exe").as_deref(), Some("npx"));
        assert_eq!(detect_shim_role("bun.exe").as_deref(), Some("bun"));
        assert_eq!(detect_shim_role("git.exe").as_deref(), Some("git"));
        assert_eq!(detect_shim_role("go.exe").as_deref(), Some("go"));
        assert_eq!(detect_shim_role("uv.exe").as_deref(), Some("uv"));
        assert_eq!(detect_shim_role("uvx.exe").as_deref(), Some("uvx"));
        assert_eq!(detect_shim_role("psql.exe").as_deref(), Some("psql"));
        assert_eq!(detect_shim_role("pg_dump.exe").as_deref(), Some("pg_dump"));
        assert_eq!(detect_shim_role("sqlite3.exe").as_deref(), Some("sqlite3"));
        assert_eq!(detect_shim_role("caddy.exe").as_deref(), Some("caddy"));
        assert_eq!(detect_shim_role("meilisearch.exe").as_deref(), Some("meilisearch"));
        assert_eq!(detect_shim_role("minio.exe").as_deref(), Some("minio"));
        assert_eq!(detect_shim_role("mailpit.exe").as_deref(), Some("mailpit"));
        assert_eq!(detect_shim_role("dockpanel-cli.exe"), None);
    }

    #[test]
    fn test_sync_shims_creates_and_cleans_expanded_tool_shims() {
        let tmp = std::env::temp_dir().join(format!("dp_rt_tools_{}", chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)));
        let shims = shims_dir_path(&tmp);
        let mut manifest = sample_manifest(&tmp);
        manifest.tools.insert("composer".to_string(), tmp.join("bin/php/composer.phar").to_string_lossy().to_string());
        manifest.tools.insert("wp".to_string(), tmp.join("bin/php/wp-cli.phar").to_string_lossy().to_string());
        manifest.tools.insert("redis-cli".to_string(), tmp.join("bin/redis/redis-cli.exe").to_string_lossy().to_string());
        manifest.tools.insert("redis-server".to_string(), tmp.join("bin/redis/redis-server.exe").to_string_lossy().to_string());
        manifest.tools.insert("cloudflared".to_string(), tmp.join("bin/tools/cloudflared.exe").to_string_lossy().to_string());
        manifest.tools.insert("mkcert".to_string(), tmp.join("bin/tools/mkcert.exe").to_string_lossy().to_string());
        manifest.tools.insert("node".to_string(), tmp.join("bin/node/node.exe").to_string_lossy().to_string());
        manifest.tools.insert("npm".to_string(), tmp.join("bin/node/npm.cmd").to_string_lossy().to_string());
        manifest.tools.insert("npx".to_string(), tmp.join("bin/node/npx.cmd").to_string_lossy().to_string());
        manifest.tools.insert("bun".to_string(), tmp.join("bin/modules/bun/bun.exe").to_string_lossy().to_string());
        manifest.tools.insert("git".to_string(), tmp.join("bin/modules/git/cmd/git.exe").to_string_lossy().to_string());
        manifest.tools.insert("go".to_string(), tmp.join("bin/modules/go/bin/go.exe").to_string_lossy().to_string());
        manifest.tools.insert("uv".to_string(), tmp.join("bin/modules/uv/uv.exe").to_string_lossy().to_string());
        manifest.tools.insert("uvx".to_string(), tmp.join("bin/modules/uv/uvx.exe").to_string_lossy().to_string());
        manifest.tools.insert("psql".to_string(), tmp.join("bin/modules/postgres/bin/psql.exe").to_string_lossy().to_string());
        manifest.tools.insert("pg_dump".to_string(), tmp.join("bin/modules/postgres/bin/pg_dump.exe").to_string_lossy().to_string());
        manifest.tools.insert("sqlite3".to_string(), tmp.join("bin/modules/sqlite3/sqlite3.exe").to_string_lossy().to_string());
        manifest.tools.insert("caddy".to_string(), tmp.join("bin/modules/caddy/caddy.exe").to_string_lossy().to_string());
        manifest.tools.insert("meilisearch".to_string(), tmp.join("bin/modules/meilisearch/meilisearch.exe").to_string_lossy().to_string());
        manifest.tools.insert("minio".to_string(), tmp.join("bin/modules/minio/minio.exe").to_string_lossy().to_string());
        manifest.tools.insert("mailpit".to_string(), tmp.join("bin/modules/mailpit/mailpit.exe").to_string_lossy().to_string());

        let created = sync_agent_shims(&shims, None, &manifest).unwrap();
        for &name in PORTABLE_TOOL_SHIMS {
            assert!(shims.join(format!("{name}.cmd")).is_file(), "missing {name}.cmd");
            assert!(created.iter().any(|c| c == name));
        }
        let wp_cmd = fs::read_to_string(shims.join("wp.cmd")).unwrap();
        assert!(wp_cmd.contains("php.exe"));
        assert!(wp_cmd.contains("wp-cli.phar"));
        let npm_cmd = fs::read_to_string(shims.join("npm.cmd")).unwrap();
        assert!(npm_cmd.contains("call \""));

        // Removing tools from manifest cleans up stale shims
        manifest.tools.remove("wp");
        manifest.tools.remove("mkcert");
        manifest.tools.remove("uv");
        manifest.tools.remove("caddy");
        sync_agent_shims(&shims, None, &manifest).unwrap();
        assert!(!shims.join("wp.cmd").exists());
        assert!(!shims.join("mkcert.cmd").exists());
        assert!(!shims.join("uv.cmd").exists());
        assert!(!shims.join("caddy.cmd").exists());
        assert!(shims.join("composer.cmd").is_file());
        assert!(shims.join("node.cmd").is_file());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_sync_agent_skill_file_writes_and_skips_unchanged() {
        let tmp = std::env::temp_dir().join(format!("dp_rt_skill_{}", chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)));
        let md = "---\nname: dockpanel-cli\n---\n# Test\n";
        let path = sync_agent_skill_file(&tmp, md).unwrap();
        assert_eq!(path, agent_skill_path(&tmp));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), md);
        // Second call with identical content succeeds idempotently
        sync_agent_skill_file(&tmp, md).unwrap();
        let _ = std::fs::remove_dir_all(&tmp);
    }
}

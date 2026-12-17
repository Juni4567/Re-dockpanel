use std::process::Stdio;
use sha2::{Digest, Sha256};
use sha_crypt::{PasswordHasher, ShaCrypt};
use crate::safe_cmd::{safe_command, safe_command_sync, safe_command_unsandboxed};

const WP_CLI: &str = "/usr/local/bin/wp";
const WP_CLI_VERSION_URL: &str =
    "https://github.com/wp-cli/wp-cli/releases/download/v2.11.0/wp-cli-2.11.0.phar";
const WP_CLI_SHA256: &str =
    "a39021ac809530ea607580dbf93afbc46ba02f86b6cffd03de4b126ca53079f6";
const WP_ROOT: &str = "/var/www";
const WP_PRIVATE_TMP: &str = "/var/lib/dockpanel/wp-tmp";

/// Resolve the non-root `(uid, gid)` to run tenant PHP / WP-CLI commands under.
/// Prefers the site root's own non-root owner (supporting per-site SFTP isolation),
/// otherwise falls back to `www-data` (Debian/Ubuntu) or `nginx` (RHEL-family).
#[cfg(unix)]
fn resolve_tenant_uid_gid(root: &str) -> Option<(u32, u32)> {
    use std::os::unix::fs::MetadataExt;
    if let Ok(meta) = std::fs::metadata(root) {
        let uid = meta.uid();
        let gid = meta.gid();
        if uid != 0 {
            return Some((uid, gid));
        }
    }
    for name in ["www-data", "nginx"] {
        if let Ok(cname) = std::ffi::CString::new(name) {
            let pw = unsafe { libc::getpwnam(cname.as_ptr()) };
            if !pw.is_null() {
                return Some(unsafe { ((*pw).pw_uid, (*pw).pw_gid) });
            }
        }
    }
    None
}

/// Drop privileges of a child `Command` from root to the tenant's non-root UID/GID.
/// Returns `Ok(true)` when privilege drop was applied (callers must NOT pass `--allow-root`),
/// `Ok(false)` when already running unprivileged, or `Err` when running as root and no
/// non-root web user could be resolved (fail closed rather than running tenant code as root).
pub(crate) fn apply_tenant_drop(
    cmd: &mut tokio::process::Command,
    root: &str,
) -> Result<bool, String> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        if unsafe { libc::geteuid() } != 0 {
            return Ok(false);
        }
        let (uid, gid) = resolve_tenant_uid_gid(root).ok_or_else(|| {
            "Refusing to run tenant PHP/WP-CLI as root: neither www-data nor nginx user exists"
                .to_string()
        })?;
        cmd.as_std_mut().uid(uid).gid(gid);
        cmd.env("HOME", "/tmp");
        cmd.env("WP_CLI_CACHE_DIR", format!("/tmp/wp-cli-cache-{uid}"));
        Ok(true)
    }
    #[cfg(not(unix))]
    {
        let _ = (cmd, root);
        Ok(false)
    }
}

/// Validate an HTTP Basic Auth username (`^[A-Za-z0-9._-]{1,64}$`).
fn is_valid_htpasswd_user(user: &str) -> bool {
    !user.is_empty()
        && user.len() <= 64
        && user
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Hash a password in-process with salted SHA-512-crypt (`$6$`) for Nginx `auth_basic_user_file`.
/// Never passes plaintext passwords on subprocess command lines (`ps aux` exposure).
fn hash_htpasswd_password(plaintext: &str) -> Result<String, String> {
    let salt: [u8; 12] = {
        use rand::Rng;
        rand::rng().random()
    };
    let hash = ShaCrypt::default()
        .hash_password_with_salt(plaintext.as_bytes(), &salt)
        .map_err(|e| format!("Failed to hash password: {e}"))?;
    Ok(hash.as_str().to_string())
}

pub fn site_path(domain: &str) -> Result<String, String> {
    if domain.is_empty() || domain.contains("..") || domain.contains('/')
        || !domain.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
        return Err("Invalid domain".to_string());
    }
    let p1 = format!("{WP_ROOT}/{domain}/public");
    if std::path::Path::new(&p1).exists() {
        return Ok(p1);
    }
    let p2 = format!("{WP_ROOT}/{domain}");
    if std::path::Path::new(&format!("{p2}/wp-config.php")).exists() {
        return Ok(p2);
    }
    Ok(p1)
}

/// Ensure pinned wp-cli is installed at /usr/local/bin/wp and verified by SHA-256.
pub async fn ensure_cli() -> Result<(), String> {
    if std::path::Path::new(WP_CLI).exists() {
        return Ok(());
    }
    // Stage inside /var/lib/dockpanel (in the agent's ReadWritePaths) so we can verify
    // the SHA-256 digest in-process before installing to /usr/local/bin/wp.
    let stage_dir = "/var/lib/dockpanel/run";
    let _ = std::fs::create_dir_all(stage_dir);
    let tmp_path = format!("{stage_dir}/wp-cli-{}.phar.tmp", uuid::Uuid::new_v4().simple());

    let out = safe_command_unsandboxed("curl", &[])
        .args([
            "-fsSL",
            "--proto",
            "=https",
            "--tlsv1.2",
            "-o",
            &tmp_path,
            WP_CLI_VERSION_URL,
        ])
        .output()
        .await
        .map_err(|e| format!("Download failed: {e}"))?;
    if !out.status.success() {
        let _ = std::fs::remove_file(&tmp_path);
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("Failed to download wp-cli: {}", stderr.trim()));
    }

    let bytes = std::fs::read(&tmp_path)
        .map_err(|e| {
            let _ = std::fs::remove_file(&tmp_path);
            format!("Failed to read staged wp-cli binary: {e}")
        })?;
    let actual_sha = hex::encode(Sha256::digest(&bytes));
    if actual_sha != WP_CLI_SHA256 {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!(
            "wp-cli.phar SHA-256 mismatch: expected {WP_CLI_SHA256}, got {actual_sha}"
        ));
    }

    let install_out = safe_command_unsandboxed("install", &[])
        .args(["-m", "0755", &tmp_path, WP_CLI])
        .output()
        .await
        .map_err(|e| {
            let _ = std::fs::remove_file(&tmp_path);
            format!("Failed to install wp-cli: {e}")
        })?;
    let _ = std::fs::remove_file(&tmp_path);
    if !install_out.status.success() {
        let stderr = String::from_utf8_lossy(&install_out.stderr);
        return Err(format!("Failed to install verified wp-cli: {}", stderr.trim()));
    }
    Ok(())
}

/// Run a wp-cli command, return stdout on success.
/// Uses --skip-plugins --skip-themes by default to prevent RCE from compromised
/// plugins loading PHP during admin operations. Pass skip_safety=false only for
/// commands that explicitly need to interact with plugins/themes (list, activate).
async fn wp(domain: &str, args: &[&str]) -> Result<String, String> {
    wp_inner(domain, args, true).await
}

/// Run a wp-cli command that needs plugin/theme loading (e.g., plugin list, theme list).
async fn wp_with_plugins(domain: &str, args: &[&str]) -> Result<String, String> {
    wp_inner(domain, args, false).await
}

async fn wp_inner(domain: &str, args: &[&str], skip_plugins: bool) -> Result<String, String> {
    let path = site_path(domain)?;
    wp_at_root(&path, args, skip_plugins).await
}

/// Run a wp-cli command against an EXPLICIT filesystem root and return raw `Output`.
///
/// Centralizes binary path (`WP_CLI`), `ensure_cli`, privilege drop via `apply_tenant_drop`,
/// `--allow-root`, `--skip-plugins`/`--skip-themes`, timeout, and `kill_on_drop(true)`.
/// When `args` contains `"--"`, shared WP-CLI flags are placed before `"--"` so positional
/// operands (e.g. `search-replace`) stay after `"--"`.
async fn wp_output_at_root(
    root: &str,
    args: &[&str],
    skip_plugins: bool,
    timeout_secs: u64,
) -> Result<std::process::Output, (bool, String)> {
    ensure_cli().await.map_err(|e| (false, e))?;
    let mut cmd = safe_command(WP_CLI);
    let dropped = apply_tenant_drop(&mut cmd, root).map_err(|e| (false, e))?;
    let split_idx = args.iter().position(|a| *a == "--").unwrap_or(args.len());
    cmd.args(&args[..split_idx]).arg(format!("--path={root}"));
    if !dropped {
        cmd.arg("--allow-root");
    }
    if skip_plugins {
        cmd.arg("--skip-plugins").arg("--skip-themes");
    }
    if split_idx < args.len() {
        cmd.args(&args[split_idx..]);
    }
    // This is the crate's single wp-cli choke point (see the doc comment below),
    // bounding execution with a timeout and kill_on_drop(true) so cancelled or
    // stalled requests never orphan a running wp-cli child.
    tokio::time::timeout(
        std::time::Duration::from_secs(timeout_secs),
        cmd.stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| (true, "wp-cli timed out".to_string()))?
    .map_err(|e| (false, format!("wp-cli error: {e}")))
}

/// Run a wp-cli command against an EXPLICIT filesystem root.
///
/// `wp_inner` derives the root from the domain and always lands on `public/`;
/// the vulnerability scanner resolves its own root because a WordPress install
/// is not always under `public/`. It therefore needs this same invocation with
/// a different path — and hand-rolling a second one is exactly what went wrong:
/// that copy shelled out to `php` against a phar under the agent's private
/// tmp — a file nothing in this tree ever writes, and which `PrivateTmp=yes`
/// puts out of reach of anyone who might place one there — and it
/// omitted `--allow-root`, which the agent needs because it runs as root and
/// wp-cli refuses outright without it. Both arms failed, and the scan reported
/// a clean site.
///
/// So: every wp-cli invocation in this crate goes through here. One place
/// decides the binary, `ensure_cli`, `--allow-root` and the skip policy.
pub(crate) async fn wp_at_root(
    root: &str,
    args: &[&str],
    skip_plugins: bool,
) -> Result<String, String> {
    let out = wp_output_at_root(root, args, skip_plugins, 600)
        .await
        .map_err(|(_, e)| e)?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(stderr.trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Check if WordPress is installed at the site's document root.
pub fn detect(domain: &str) -> bool {
    match site_path(domain) {
        Ok(path) => {
            if std::path::Path::new(&format!("{path}/wp-config.php")).exists() {
                return true;
            }
            let p = std::path::Path::new(&path);
            p.file_name().and_then(|n| n.to_str()) == Some("public")
                && p.parent().is_some_and(|parent| {
                    parent.join("wp-config.php").exists()
                        && p.join("wp-includes").join("version.php").exists()
                })
        }
        Err(_) => false,
    }
}

/// Get WP version and update availability.
pub async fn info(domain: &str) -> Result<serde_json::Value, String> {
    let path = site_path(domain)?;
    let version = match tokio::fs::read_to_string(format!("{path}/wp-includes/version.php")).await {
        Ok(contents) => match parse_wp_version_php(&contents) {
            Some(v) => v,
            None => wp(domain, &["core", "version"]).await?,
        },
        Err(_) => wp(domain, &["core", "version"]).await?,
    };

    // Check for available updates
    let update_check = wp(domain, &["core", "check-update", "--format=json"])
        .await
        .unwrap_or_default();
    let updates: Vec<serde_json::Value> =
        serde_json::from_str(&update_check).unwrap_or_default();
    let update_available = updates
        .first()
        .and_then(|u| u.get("version").and_then(|v| v.as_str()))
        .map(String::from);

    Ok(serde_json::json!({
        "installed": true,
        "version": version,
        "update_available": update_available,
    }))
}

/// Static constants parsed from `wp-config.php` without executing PHP.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WpConfigConstants {
    pub db_name: Option<String>,
    pub db_user: Option<String>,
    pub db_host: Option<String>,
    pub db_password: Option<String>,
    pub table_prefix: Option<String>,
    pub wp_debug: Option<bool>,
    pub wp_debug_log: Option<bool>,
    pub wp_debug_display: Option<bool>,
    pub disable_wp_cron: Option<bool>,
    pub disallow_file_edit: Option<bool>,
    pub dynamic_keys: std::collections::BTreeSet<String>,
}

fn is_php_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn skip_ws_and_php_comments(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        if bytes[i].is_ascii_whitespace() {
            i += 1;
        } else if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if bytes[i] == b'#' {
            i += 1;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
        } else {
            break;
        }
    }
    i
}

/// Parse a single- or double-quoted PHP literal starting at byte offset `start`.
/// Returns `(decoded_value, has_double_quoted_interpolation, end_byte_offset)`.
fn parse_php_quoted_literal(content: &str, start: usize) -> Option<(String, bool, usize)> {
    let bytes = content.as_bytes();
    if start >= bytes.len() || (bytes[start] != b'\'' && bytes[start] != b'"') {
        return None;
    }
    let quote = bytes[start];
    let mut i = start + 1;
    let mut out = String::new();
    let mut has_interpolation = false;
    while i < bytes.len() {
        let b = bytes[i];
        if quote == b'\'' {
            if b == b'\\'
                && i + 1 < bytes.len()
                && (bytes[i + 1] == b'\\' || bytes[i + 1] == b'\'')
            {
                out.push(bytes[i + 1] as char);
                i += 2;
                continue;
            }
        } else if b == b'\\' && i + 1 < bytes.len() {
            let next_b = bytes[i + 1];
            match next_b {
                b'\\' | b'"' | b'$' => {
                    out.push(next_b as char);
                    i += 2;
                    continue;
                }
                b'n' => {
                    out.push('\n');
                    i += 2;
                    continue;
                }
                b'r' => {
                    out.push('\r');
                    i += 2;
                    continue;
                }
                b't' => {
                    out.push('\t');
                    i += 2;
                    continue;
                }
                _ => {
                    let next_ch = content[i + 1..].chars().next()?;
                    out.push('\\');
                    out.push(next_ch);
                    i += 1 + next_ch.len_utf8();
                    continue;
                }
            }
        }
        if b == quote {
            return Some((out, has_interpolation, i + 1));
        }
        if quote == b'"' && b == b'$' {
            has_interpolation = true;
        }
        let ch = content[i..].chars().next()?;
        out.push(ch);
        i += ch.len_utf8();
    }
    None
}

fn extract_static_php_string(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let start = skip_ws_and_php_comments(bytes, 0);
    let (val, has_interp, end_idx) = parse_php_quoted_literal(raw, start)?;
    if has_interp {
        return None;
    }
    let tail = skip_ws_and_php_comments(bytes, end_idx);
    if tail == bytes.len() {
        Some(val)
    } else {
        None
    }
}

fn extract_static_php_bool(raw: &str) -> Option<bool> {
    let bytes = raw.as_bytes();
    let start = skip_ws_and_php_comments(bytes, 0);
    let mut e = start;
    while e < bytes.len() && is_php_ident_byte(bytes[e]) {
        e += 1;
    }
    if e > start && skip_ws_and_php_comments(bytes, e) == bytes.len() {
        let token = &raw[start..e];
        if token.eq_ignore_ascii_case("true") || token == "1" {
            return Some(true);
        }
        if token.eq_ignore_ascii_case("false") || token == "0" {
            return Some(false);
        }
        return None;
    }
    if let Some(s) = extract_static_php_string(raw) {
        if s.eq_ignore_ascii_case("true") || s == "1" {
            return Some(true);
        }
        if s == "0" || s.is_empty() {
            return Some(false);
        }
    }
    None
}

fn has_conditional_syntax_between(slice: &str) -> bool {
    [
        "if(", "if (", "if\t(", "elseif", "} else", "else{", "else {", "else\n", "else\r",
        "switch(", "switch (",
    ]
    .iter()
    .any(|kw| slice.contains(kw))
}

/// Parse static `define('KEY', ...)` string/bool constants and `$table_prefix = '...';` from
/// `wp-config.php` without executing PHP. Dynamic expressions (such as `getenv(...)`, variables,
/// concatenation, or conditional re-definitions) leave the corresponding field `None` and add the
/// key to `dynamic_keys` so callers fall back to `wp-cli` safely.
pub fn parse_wp_config_constants(contents: &str) -> WpConfigConstants {
    let bytes = contents.as_bytes();
    let mut defines: std::collections::HashMap<String, Vec<(usize, String)>> =
        std::collections::HashMap::new();
    let mut prefix_hits: Vec<(usize, Option<String>)> = Vec::new();
    let mut i = 0usize;

    while i < bytes.len() {
        let next = skip_ws_and_php_comments(bytes, i);
        if next != i {
            i = next;
            continue;
        }
        if bytes[i] == b'\'' || bytes[i] == b'"' {
            if let Some((_, _, end_idx)) = parse_php_quoted_literal(contents, i) {
                i = end_idx;
            } else {
                break;
            }
            continue;
        }
        if i + 6 <= bytes.len()
            && bytes[i..i + 6].eq_ignore_ascii_case(b"define")
            && (i == 0 || !is_php_ident_byte(bytes[i - 1]))
            && (i + 6 == bytes.len() || !is_php_ident_byte(bytes[i + 6]))
        {
            let mut j = skip_ws_and_php_comments(bytes, i + 6);
            if j < bytes.len() && bytes[j] == b'(' {
                j = skip_ws_and_php_comments(bytes, j + 1);
                if let Some((arg_key, has_interp, after_key)) =
                    parse_php_quoted_literal(contents, j)
                {
                    if !has_interp {
                        j = skip_ws_and_php_comments(bytes, after_key);
                        if j < bytes.len() && bytes[j] == b',' {
                            let val_start = skip_ws_and_php_comments(bytes, j + 1);
                            let mut k = val_start;
                            let mut depth = 1usize;
                            while k < bytes.len() && depth > 0 {
                                let c_next = skip_ws_and_php_comments(bytes, k);
                                if c_next != k
                                    && bytes[k] != b'\n'
                                    && !bytes[k].is_ascii_whitespace()
                                {
                                    k = c_next;
                                    continue;
                                }
                                if bytes[k] == b'\'' || bytes[k] == b'"' {
                                    if let Some((_, _, str_end)) =
                                        parse_php_quoted_literal(contents, k)
                                    {
                                        k = str_end;
                                    } else {
                                        k = bytes.len();
                                    }
                                    continue;
                                }
                                if bytes[k] == b'(' {
                                    depth += 1;
                                } else if bytes[k] == b')' {
                                    depth -= 1;
                                    if depth == 0 {
                                        break;
                                    }
                                }
                                k += 1;
                            }
                            if depth == 0 && k < bytes.len() {
                                let raw_val = contents[val_start..k].trim().to_string();
                                defines.entry(arg_key).or_default().push((i, raw_val));
                                i = k + 1;
                                continue;
                            }
                        }
                    }
                }
            }
        }
        if contents[i..].starts_with("$table_prefix") {
            let after_var = i + "$table_prefix".len();
            if after_var == bytes.len() || !is_php_ident_byte(bytes[after_var]) {
                let mut j = skip_ws_and_php_comments(bytes, after_var);
                if j < bytes.len() && bytes[j] == b'=' {
                    j = skip_ws_and_php_comments(bytes, j + 1);
                    let mut parsed_prefix = None;
                    if let Some((val, has_interp, end_idx)) = parse_php_quoted_literal(contents, j)
                    {
                        if !has_interp {
                            let k = skip_ws_and_php_comments(bytes, end_idx);
                            let terminates = k >= bytes.len()
                                || bytes[k] == b';'
                                || (k + 1 < bytes.len() && &bytes[k..k + 2] == b"?>");
                            if terminates {
                                let clean = val.trim();
                                if !clean.is_empty() {
                                    parsed_prefix = Some(clean.to_string());
                                }
                            }
                        }
                    }
                    prefix_hits.push((i, parsed_prefix));
                    i = j;
                    continue;
                }
            }
        }
        let Some(ch) = contents[i..].chars().next() else {
            break;
        };
        i += ch.len_utf8();
    }

    let mut out = WpConfigConstants::default();

    out.db_name = resolve_wp_define(
        &defines,
        contents,
        &mut out.dynamic_keys,
        "DB_NAME",
        extract_static_php_string,
    );
    out.db_user = resolve_wp_define(
        &defines,
        contents,
        &mut out.dynamic_keys,
        "DB_USER",
        extract_static_php_string,
    );
    out.db_host = resolve_wp_define(
        &defines,
        contents,
        &mut out.dynamic_keys,
        "DB_HOST",
        extract_static_php_string,
    );
    out.db_password = resolve_wp_define(
        &defines,
        contents,
        &mut out.dynamic_keys,
        "DB_PASSWORD",
        extract_static_php_string,
    );
    out.wp_debug = resolve_wp_define(
        &defines,
        contents,
        &mut out.dynamic_keys,
        "WP_DEBUG",
        extract_static_php_bool,
    );
    out.wp_debug_log = resolve_wp_define(
        &defines,
        contents,
        &mut out.dynamic_keys,
        "WP_DEBUG_LOG",
        extract_static_php_bool,
    );
    out.wp_debug_display = resolve_wp_define(
        &defines,
        contents,
        &mut out.dynamic_keys,
        "WP_DEBUG_DISPLAY",
        extract_static_php_bool,
    );
    out.disable_wp_cron = resolve_wp_define(
        &defines,
        contents,
        &mut out.dynamic_keys,
        "DISABLE_WP_CRON",
        extract_static_php_bool,
    );
    out.disallow_file_edit = resolve_wp_define(
        &defines,
        contents,
        &mut out.dynamic_keys,
        "DISALLOW_FILE_EDIT",
        extract_static_php_bool,
    );

    if !prefix_hits.is_empty() {
        let any_dynamic = prefix_hits.iter().any(|(_, v)| v.is_none());
        let conditional = prefix_hits.len() > 1
            && has_conditional_syntax_between(
                &contents[prefix_hits[0].0..prefix_hits[prefix_hits.len() - 1].0],
            );
        if any_dynamic || conditional {
            out.dynamic_keys.insert("table_prefix".to_string());
        } else if let Some((_, Some(last_prefix))) = prefix_hits.last() {
            out.table_prefix = Some(last_prefix.clone());
        }
    }

    out
}

fn resolve_wp_define<T>(
    defines: &std::collections::HashMap<String, Vec<(usize, String)>>,
    contents: &str,
    dynamic_keys: &mut std::collections::BTreeSet<String>,
    key: &str,
    parse_val: fn(&str) -> Option<T>,
) -> Option<T> {
    let entries = defines.get(key)?;
    if entries.len() > 1 {
        let first = entries.first()?.0;
        let last = entries.last()?.0;
        if has_conditional_syntax_between(&contents[first..last]) {
            dynamic_keys.insert(key.to_string());
            return None;
        }
    }
    let raw = &entries.first()?.1;
    match parse_val(raw) {
        Some(v) => Some(v),
        None => {
            dynamic_keys.insert(key.to_string());
            None
        }
    }
}

/// Extract `$wp_version = '...';` from WordPress `wp-includes/version.php` without executing PHP.
pub fn parse_wp_version_php(contents: &str) -> Option<String> {
    let bytes = contents.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let next = skip_ws_and_php_comments(bytes, i);
        if next != i {
            i = next;
            continue;
        }
        if bytes[i] == b'\'' || bytes[i] == b'"' {
            if let Some((_, _, end_idx)) = parse_php_quoted_literal(contents, i) {
                i = end_idx;
            } else {
                break;
            }
            continue;
        }
        if contents[i..].starts_with("$wp_version") {
            let after_var = i + "$wp_version".len();
            if after_var == bytes.len() || !is_php_ident_byte(bytes[after_var]) {
                let mut j = skip_ws_and_php_comments(bytes, after_var);
                if j < bytes.len() && bytes[j] == b'=' {
                    j = skip_ws_and_php_comments(bytes, j + 1);
                    if let Some((val, has_interp, end_idx)) = parse_php_quoted_literal(contents, j)
                    {
                        if !has_interp {
                            let k = skip_ws_and_php_comments(bytes, end_idx);
                            let terminates = k >= bytes.len()
                                || bytes[k] == b';'
                                || (k + 1 < bytes.len() && &bytes[k..k + 2] == b"?>");
                            if terminates {
                                let clean = val.trim();
                                if !clean.is_empty() && !clean.contains('\0') {
                                    return Some(clean.to_string());
                                }
                            }
                        }
                    }
                }
            }
        }
        let ch = contents[i..].chars().next()?;
        i += ch.len_utf8();
    }
    None
}

fn parse_wp_semver(s: &str) -> Option<(Vec<u64>, bool)> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return None;
    }
    let no_build = trimmed.split('+').next().unwrap_or(trimmed);
    let (core, is_pre) = match no_build.split_once('-') {
        Some((c, rest)) => (c, !rest.is_empty()),
        None => (no_build, false),
    };
    if core.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    for p in core.split('.') {
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        parts.push(p.parse::<u64>().ok()?);
    }
    if parts.is_empty() {
        None
    } else {
        Some((parts, is_pre))
    }
}

fn is_wp_version_outdated(current: &str, latest: &str) -> bool {
    let (Some((va, a_pre)), Some((vb, b_pre))) = (parse_wp_semver(current), parse_wp_semver(latest))
    else {
        return false;
    };
    for i in 0..va.len().max(vb.len()) {
        let x = va.get(i).copied().unwrap_or(0);
        let y = vb.get(i).copied().unwrap_or(0);
        if x < y {
            return true;
        }
        if x > y {
            return false;
        }
    }
    a_pre && !b_pre
}

const WP_CORE_CACHE_TTL_SECS: u64 = 6 * 3600;
const WP_CORE_REFRESH_COOLDOWN_SECS: u64 = 120;

struct CoreVersionCacheState {
    cached: Option<(std::time::Instant, String)>,
    in_flight: bool,
    last_attempt: Option<std::time::Instant>,
}

fn core_version_cache() -> &'static std::sync::Mutex<CoreVersionCacheState> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<CoreVersionCacheState>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| {
        std::sync::Mutex::new(CoreVersionCacheState {
            cached: None,
            in_flight: false,
            last_attempt: None,
        })
    })
}

#[cfg(not(test))]
fn wp_core_http_client() -> Option<&'static reqwest::Client> {
    static CLIENT: std::sync::OnceLock<Option<reqwest::Client>> = std::sync::OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(5))
                .timeout(std::time::Duration::from_secs(5))
                .user_agent(concat!("DockPanel-Agent/", env!("CARGO_PKG_VERSION")))
                .build()
                .ok()
        })
        .as_ref()
}

/// Non-blocking 6h in-memory latest WP core version lookup with deduplicated background refresh.
fn get_cached_latest_wp_core_version() -> Option<String> {
    let (cached_ver, should_refresh) = {
        let mut guard = core_version_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (ver, stale) = match &guard.cached {
            Some((ts, v)) => (
                Some(v.clone()),
                ts.elapsed().as_secs() >= WP_CORE_CACHE_TTL_SECS,
            ),
            None => (None, true),
        };
        let can_spawn = stale
            && !guard.in_flight
            && guard
                .last_attempt
                .is_none_or(|t| t.elapsed().as_secs() >= WP_CORE_REFRESH_COOLDOWN_SECS);
        if can_spawn {
            guard.in_flight = true;
            guard.last_attempt = Some(std::time::Instant::now());
        }
        (ver, can_spawn)
    };

    #[cfg(not(test))]
    if should_refresh {
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                struct ResetInFlight;
                impl Drop for ResetInFlight {
                    fn drop(&mut self) {
                        let mut g = core_version_cache()
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        g.in_flight = false;
                    }
                }
                let _reset = ResetInFlight;
                let Some(client) = wp_core_http_client() else {
                    return;
                };
                let Ok(resp) = client
                    .get("https://api.wordpress.org/core/version-check/1.7/")
                    .send()
                    .await
                else {
                    return;
                };
                if !resp.status().is_success() {
                    return;
                }
                let Ok(body) = resp.json::<serde_json::Value>().await else {
                    return;
                };
                let latest = body
                    .get("offers")
                    .and_then(|v| v.as_array())
                    .and_then(|arr| {
                        arr.iter()
                            .find(|o| {
                                o.get("response").and_then(|r| r.as_str()) == Some("upgrade")
                            })
                            .or_else(|| arr.first())
                    })
                    .and_then(|o| {
                        o.get("version")
                            .or_else(|| o.get("current"))
                            .and_then(|v| v.as_str())
                    })
                    .map(str::trim)
                    .filter(|v| parse_wp_semver(v).is_some())
                    .map(String::from);
                if let Some(ver) = latest {
                    let mut g = core_version_cache()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    g.cached = Some((std::time::Instant::now(), ver));
                }
            });
        } else {
            let mut g = core_version_cache()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            g.in_flight = false;
        }
    }
    #[cfg(test)]
    if should_refresh {
        let mut g = core_version_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        g.in_flight = false;
    }

    cached_ver
}

/// Fast batch inspection of WordPress installations across `domains` (zero `wp-cli` spawns).
pub async fn batch_list_sites(domains: &[String]) -> Vec<serde_json::Value> {
    if domains.is_empty() {
        return Vec::new();
    }
    let latest_core = get_cached_latest_wp_core_version();
    let owned: Vec<String> = domains.to_vec();
    tokio::task::spawn_blocking(move || {
        batch_list_sites_in_root(WP_ROOT, &owned, latest_core.as_deref())
    })
    .await
    .unwrap_or_default()
}

fn batch_list_sites_in_root(
    base_root: &str,
    domains: &[String],
    latest_core: Option<&str>,
) -> Vec<serde_json::Value> {
    let mut out = Vec::new();
    for domain in domains {
        if !crate::routes::is_valid_domain(domain)
            || domain.contains('\\')
            || domain.contains('\0')
            || domain.contains("..")
            || domain.contains('/')
        {
            continue;
        }
        if base_root == WP_ROOT && site_path(domain).is_err() {
            continue;
        }
        let p1 = format!("{base_root}/{domain}/public");
        let p2 = format!("{base_root}/{domain}");
        let root = if std::path::Path::new(&p1).exists() {
            let has_cfg = std::path::Path::new(&format!("{p1}/wp-config.php")).is_file()
                || std::path::Path::new(&format!("{p2}/wp-config.php")).is_file();
            if !has_cfg {
                continue;
            }
            p1
        } else if std::path::Path::new(&format!("{p2}/wp-config.php")).is_file() {
            p2
        } else {
            continue;
        };

        let version_path = format!("{root}/wp-includes/version.php");
        let Ok(ver_contents) = std::fs::read_to_string(&version_path) else {
            continue;
        };
        let Some(version) = parse_wp_version_php(&ver_contents) else {
            continue;
        };
        let update_available = latest_core.and_then(|latest| {
            if is_wp_version_outdated(&version, latest) {
                Some(latest.to_string())
            } else {
                None
            }
        });

        out.push(serde_json::json!({
            "domain": domain,
            "installed": true,
            "version": version,
            "update_available": update_available,
        }));
    }
    out
}

async fn read_wp_config_for_root(root: &str) -> Result<String, String> {
    let direct = format!("{root}/wp-config.php");
    match tokio::fs::read_to_string(&direct).await {
        Ok(s) => Ok(s),
        Err(e) => {
            let p = std::path::Path::new(root);
            if p.file_name().and_then(|n| n.to_str()) == Some("public") {
                if let Some(parent) = p.parent() {
                    if let Ok(s) = tokio::fs::read_to_string(parent.join("wp-config.php")).await {
                        return Ok(s);
                    }
                }
            }
            Err(format!("Failed reading wp-config.php: {e}"))
        }
    }
}

/// Standalone Direct-DB PHP PDO helper that executes WordPress toolkit operations directly
/// against the database + plugin/theme file headers WITHOUT loading `wp-config.php` or `wp-load.php`.
async fn wp_direct_db_fallback(
    domain: &str,
    action: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let path = site_path(domain)?;
    let cfg = read_wp_config_for_root(&path).await?;
    let consts = parse_wp_config_constants(&cfg);
    if consts.dynamic_keys.contains("DB_NAME")
        || consts.dynamic_keys.contains("DB_USER")
        || consts.dynamic_keys.contains("DB_PASSWORD")
        || consts.dynamic_keys.contains("DB_HOST")
        || consts.dynamic_keys.contains("table_prefix")
    {
        return Err("Dynamic wp-config.php DB settings require wp-cli".to_string());
    }
    let db_name = consts
        .db_name
        .ok_or_else(|| "DB_NAME not found in wp-config.php".to_string())?;
    let db_user = consts.db_user.unwrap_or_else(|| "root".to_string());
    let db_pass = consts.db_password.unwrap_or_default();
    let raw_host = consts.db_host.unwrap_or_else(|| "127.0.0.1".to_string());
    let (db_host, db_port) = match raw_host.rsplit_once(':') {
        Some((h, p)) if !h.is_empty() && p.chars().all(|c| c.is_ascii_digit()) => {
            (h.to_string(), p.to_string())
        }
        _ => (raw_host, "3306".to_string()),
    };
    let prefix = consts.table_prefix.unwrap_or_else(|| "wp_".to_string());

    let php_script = r#"
error_reporting(E_ERROR | E_PARSE);
$siteDir = getenv('DP_SITE_DIR');
$dbName  = getenv('DP_DB_NAME');
$dbUser  = getenv('DP_DB_USER');
$dbPass  = getenv('DP_DB_PASS');
$dbHost  = getenv('DP_DB_HOST') ?: '127.0.0.1';
$dbPort  = (int)(getenv('DP_DB_PORT') ?: 3306);
$prefPfx = getenv('DP_DB_PREFIX') ?: 'wp_';
$action  = getenv('DP_WP_ACTION');
$params  = json_decode(getenv('DP_WP_PARAMS') ?: '{}', true) ?: [];

$pdo = new PDO("mysql:host={$dbHost};port={$dbPort};dbname={$dbName};charset=utf8mb4", $dbUser, $dbPass, [
    PDO::ATTR_ERRMODE => PDO::ERRMODE_EXCEPTION
]);

$clean = preg_replace('/[^A-Za-z0-9_]/', '', $prefPfx) ?: 'wp_';
$rows = $pdo->query("SHOW TABLES LIKE '%options'")->fetchAll(PDO::FETCH_COLUMN);
$prefix = '';
foreach ($rows as $t) {
    if ($t === $clean . 'options') { $prefix = $clean; break; }
}
if ($prefix === '' && !empty($rows)) {
    $prefix = substr((string)$rows[0], 0, -strlen('options'));
}
if ($prefix === '') {
    echo json_encode(['ok' => false, 'error' => 'WordPress options table not found']);
    exit;
}

$optTbl = '`' . preg_replace('/[^A-Za-z0-9_]/', '', $prefix . 'options') . '`';
$getOpt = function($name, $default = null) use ($pdo, $optTbl) {
    $st = $pdo->prepare("SELECT option_value FROM {$optTbl} WHERE option_name = ? LIMIT 1");
    $st->execute([$name]);
    $r = $st->fetch(PDO::FETCH_ASSOC);
    return $r ? $r['option_value'] : $default;
};
$setOpt = function($name, $val) use ($pdo, $optTbl) {
    $stored = (is_array($val) || is_object($val)) ? serialize($val) : (string)$val;
    $st = $pdo->prepare("SELECT option_id FROM {$optTbl} WHERE option_name = ? LIMIT 1");
    $st->execute([$name]);
    $r = $st->fetch(PDO::FETCH_ASSOC);
    if ($r) {
        $pdo->prepare("UPDATE {$optTbl} SET option_value = ? WHERE option_id = ?")->execute([$stored, $r['option_id']]);
    } else {
        $pdo->prepare("INSERT INTO {$optTbl} (option_name, option_value, autoload) VALUES (?, ?, 'yes')")->execute([$name, $stored]);
    }
};
$unser = function($raw) {
    if (!is_string($raw)) return $raw;
    $t = trim($raw);
    if ($t !== '' && (preg_match('/^(a|O|s|i|d|b|N):/', $t) || $t === 'b:0;')) {
        $u = @unserialize($raw, ['allowed_classes' => ['stdClass']]);
        if ($u !== false || $t === 'b:0;') return $u;
    }
    return $raw;
};
$headers = function($file, $map) {
    $fh = @fopen($file, 'rb');
    if (!$fh) return [];
    $d = str_replace("\r", "\n", (string)fread($fh, 8192));
    fclose($fh);
    $out = [];
    foreach ($map as $k => $h) {
        if (preg_match('/^(?:[ \t]*<\?php)?[ \t\/*#@]*' . preg_quote($h, '/') . ':(.*)$/mi', $d, $m)) {
            $v = trim(preg_replace('/\s*(?:\*\/|\?>).*/', '', $m[1]));
            if ($v !== '') $out[$k] = $v;
        }
    }
    return $out;
};
$scanPlugins = function() use ($siteDir, $headers) {
    $dir = $siteDir . '/wp-content/plugins';
    $out = [];
    foreach ((@scandir($dir) ?: []) as $e) {
        if ($e === '.' || $e === '..' || $e === 'index.php') continue;
        $p = $dir . '/' . $e;
        if (is_file($p) && str_ends_with(strtolower($e), '.php')) {
            $h = $headers($p, ['Name' => 'Plugin Name', 'Version' => 'Version']);
            if (!empty($h['Name'])) $out[$e] = $h;
        } elseif (is_dir($p)) {
            foreach ((@scandir($p) ?: []) as $s) {
                if (!str_ends_with(strtolower($s), '.php')) continue;
                $sp = $p . '/' . $s;
                if (!is_file($sp)) continue;
                $h = $headers($sp, ['Name' => 'Plugin Name', 'Version' => 'Version']);
                if (!empty($h['Name'])) { $out[$e . '/' . $s] = $h; break; }
            }
        }
    }
    ksort($out, SORT_NATURAL | SORT_FLAG_CASE);
    return $out;
};
$scanThemes = function() use ($siteDir, $headers) {
    $dir = $siteDir . '/wp-content/themes';
    $out = [];
    foreach ((@scandir($dir) ?: []) as $e) {
        if ($e === '.' || $e === '..') continue;
        $p = $dir . '/' . $e;
        $css = $p . '/style.css';
        if (is_dir($p)) {
            $out[$e] = is_file($css) ? $headers($css, ['Name' => 'Theme Name', 'Version' => 'Version', 'Template' => 'Template']) : ['Name' => $e, 'Version' => '1.0'];
        }
    }
    ksort($out, SORT_NATURAL | SORT_FLAG_CASE);
    return $out;
};

if ($action === 'plugins') {
    $all = $scanPlugins();
    $active = array_values(array_map('strval', (array)$unser($getOpt('active_plugins', 'a:0:{}'))));
    $auto = array_values(array_map('strval', (array)$unser($getOpt('auto_update_plugins', 'a:0:{}'))));
    $updRaw = $unser($getOpt('_site_transient_update_plugins', ''));
    $resp = (is_object($updRaw) && isset($updRaw->response) && is_array($updRaw->response))
        ? $updRaw->response
        : ((is_array($updRaw) && isset($updRaw['response']) && is_array($updRaw['response'])) ? $updRaw['response'] : []);
    $items = [];
    foreach ($all as $file => $h) {
        $slug = preg_replace('/\.php$/i', '', explode('/', $file)[0]);
        $hasUpdate = isset($resp[$file]);
        $newVer = null;
        if ($hasUpdate) {
            $entry = $resp[$file];
            if (is_object($entry) && !empty($entry->new_version)) {
                $newVer = (string)$entry->new_version;
            } elseif (is_array($entry) && !empty($entry['new_version'])) {
                $newVer = (string)$entry['new_version'];
            }
        }
        $row = [
            'name' => $slug,
            'title' => $h['Name'] ?? $slug,
            'version' => $h['Version'] ?? '1.0.0',
            'status' => in_array($file, $active, true) ? 'active' : 'inactive',
            'update' => $hasUpdate ? 'available' : 'none',
            'auto_update' => in_array($file, $auto, true) ? 'on' : 'off',
        ];
        if ($newVer !== null) {
            $row['update_version'] = $newVer;
        }
        $items[] = $row;
    }
    echo json_encode(['ok' => true, 'items' => $items]);
    exit;
}
if ($action === 'themes') {
    $all = $scanThemes();
    $sheet = trim((string)$getOpt('stylesheet', ''));
    $auto = array_values(array_map('strval', (array)$unser($getOpt('auto_update_themes', 'a:0:{}'))));
    $updRaw = $unser($getOpt('_site_transient_update_themes', ''));
    $resp = (is_object($updRaw) && isset($updRaw->response) && is_array($updRaw->response))
        ? $updRaw->response
        : ((is_array($updRaw) && isset($updRaw['response']) && is_array($updRaw['response'])) ? $updRaw['response'] : []);
    $items = [];
    foreach ($all as $slug => $h) {
        $hasUpdate = isset($resp[$slug]);
        $newVer = null;
        if ($hasUpdate) {
            $entry = $resp[$slug];
            if (is_object($entry) && !empty($entry->new_version)) {
                $newVer = (string)$entry->new_version;
            } elseif (is_array($entry) && !empty($entry['new_version'])) {
                $newVer = (string)$entry['new_version'];
            }
        }
        $row = [
            'name' => $slug,
            'title' => $h['Name'] ?? $slug,
            'version' => $h['Version'] ?? '1.0',
            'status' => ($slug === $sheet) ? 'active' : 'inactive',
            'update' => $hasUpdate ? 'available' : 'none',
            'auto_update' => in_array($slug, $auto, true) ? 'on' : 'off',
        ];
        if ($newVer !== null) {
            $row['update_version'] = $newVer;
        }
        $items[] = $row;
    }
    echo json_encode(['ok' => true, 'items' => $items]);
    exit;
}
if ($action === 'features_status') {
    $blogPublic = $getOpt('blog_public', '1');
    $blogName = (string)$getOpt('blogname', '');
    $usersTbl = '`' . preg_replace('/[^A-Za-z0-9_]/', '', $prefix . 'users') . '`';
    $metaTbl  = '`' . preg_replace('/[^A-Za-z0-9_]/', '', $prefix . 'usermeta') . '`';
    $st = $pdo->prepare("SELECT u.user_login, u.user_email FROM {$usersTbl} u INNER JOIN {$metaTbl} m ON m.user_id = u.ID WHERE m.meta_key = ? AND m.meta_value LIKE '%administrator%' ORDER BY u.ID ASC LIMIT 1");
    $st->execute([$prefix . 'capabilities']);
    $adminRow = $st->fetch(PDO::FETCH_ASSOC);
    echo json_encode([
        'ok' => true,
        'blog_public' => $blogPublic === null ? '1' : (string)$blogPublic,
        'blogname' => $blogName,
        'admin_user' => $adminRow ? (string)($adminRow['user_login'] ?? '') : '',
        'admin_email' => $adminRow ? (string)($adminRow['user_email'] ?? '') : '',
    ]);
    exit;
}
if ($action === 'plugin_action') {
    $act = (string)($params['action'] ?? '');
    $name = (string)($params['name'] ?? '');
    $all = $scanPlugins();
    $resolved = $name;
    if (!isset($all[$resolved])) {
        $slug = preg_replace('/\.php$/i', '', explode('/', $name)[0]);
        foreach ($all as $f => $_) {
            if ($f === $slug . '.php' || str_starts_with($f, $slug . '/')) { $resolved = $f; break; }
        }
    }
    $active = array_values(array_map('strval', (array)$unser($getOpt('active_plugins', 'a:0:{}'))));
    $auto = array_values(array_map('strval', (array)$unser($getOpt('auto_update_plugins', 'a:0:{}'))));
    if ($act === 'activate' || $act === 'enable') {
        if (!isset($all[$resolved])) { echo json_encode(['ok' => false, 'error' => "Plugin not found: {$name}"]); exit; }
        if (!in_array($resolved, $active, true)) { $active[] = $resolved; sort($active); }
        $setOpt('active_plugins', $active);
        echo json_encode(['ok' => true, 'output' => "Activated plugin '{$resolved}' directly in database"]);
    } elseif ($act === 'deactivate' || $act === 'disable') {
        $slug = explode('/', $resolved)[0];
        $active = array_values(array_filter($active, fn($x) => $x !== $resolved && $x !== $name && !str_starts_with($x, $slug . '/')));
        $setOpt('active_plugins', $active);
        echo json_encode(['ok' => true, 'output' => "Disabled plugin '{$resolved}' directly in database"]);
    } elseif ($act === 'enable-autoupdate') {
        if (!in_array($resolved, $auto, true)) $auto[] = $resolved;
        $setOpt('auto_update_plugins', $auto);
        echo json_encode(['ok' => true, 'output' => "Enabled auto-update for '{$resolved}' directly in database"]);
    } elseif ($act === 'disable-autoupdate') {
        $auto = array_values(array_diff($auto, [$resolved]));
        $setOpt('auto_update_plugins', $auto);
        echo json_encode(['ok' => true, 'output' => "Disabled auto-update for '{$resolved}' directly in database"]);
    } elseif ($act === 'enable-all-autoupdate') {
        $setOpt('auto_update_plugins', array_keys($all));
        echo json_encode(['ok' => true, 'output' => "Enabled all plugin auto-updates directly in database"]);
    } elseif ($act === 'disable-all-autoupdate') {
        $setOpt('auto_update_plugins', []);
        echo json_encode(['ok' => true, 'output' => "Disabled all plugin auto-updates directly in database"]);
    } else {
        echo json_encode(['ok' => false, 'error' => "Unsupported plugin DB fallback action: {$act}"]);
    }
    exit;
}
if ($action === 'theme_action') {
    $act = (string)($params['action'] ?? '');
    $name = (string)($params['name'] ?? '');
    $all = $scanThemes();
    $auto = array_values(array_map('strval', (array)$unser($getOpt('auto_update_themes', 'a:0:{}'))));
    $applyTheme = function($slug) use ($all, $setOpt) {
        $meta = $all[$slug] ?? ['Name' => $slug];
        $tpl = trim((string)($meta['Template'] ?? ''));
        $template = ($tpl !== '' && isset($all[$tpl])) ? $tpl : $slug;
        $setOpt('stylesheet', $slug);
        $setOpt('template', $template);
        $setOpt('current_theme', trim((string)($meta['Name'] ?? $slug)) ?: $slug);
        return $slug;
    };
    if ($act === 'activate' || $act === 'enable') {
        if (!isset($all[$name])) { echo json_encode(['ok' => false, 'error' => "Theme not found: {$name}"]); exit; }
        $applyTheme($name);
        echo json_encode(['ok' => true, 'output' => "Activated theme '{$name}' directly in database"]);
    } elseif ($act === 'deactivate' || $act === 'disable') {
        $fb = null;
        foreach (['twentytwentyfive','twentytwentyfour','twentytwentythree','twentytwentytwo','twentytwentyone'] as $c) {
            if (isset($all[$c]) && $c !== $name) { $fb = $c; break; }
        }
        if ($fb === null) {
            foreach ($all as $slug => $_) { if ($slug !== $name) { $fb = $slug; break; } }
        }
        if ($fb === null) { echo json_encode(['ok' => false, 'error' => "No fallback theme installed to replace '{$name}'"]); exit; }
        $applyTheme($fb);
        echo json_encode(['ok' => true, 'output' => "Disabled theme '{$name}' and switched to '{$fb}' directly in database"]);
    } elseif ($act === 'enable-autoupdate') {
        if (!in_array($name, $auto, true)) $auto[] = $name;
        $setOpt('auto_update_themes', $auto);
        echo json_encode(['ok' => true, 'output' => "Enabled auto-update for theme '{$name}' directly in database"]);
    } elseif ($act === 'disable-autoupdate') {
        $auto = array_values(array_diff($auto, [$name]));
        $setOpt('auto_update_themes', $auto);
        echo json_encode(['ok' => true, 'output' => "Disabled auto-update for theme '{$name}' directly in database"]);
    } elseif ($act === 'enable-all-autoupdate') {
        $setOpt('auto_update_themes', array_keys($all));
        echo json_encode(['ok' => true, 'output' => "Enabled all theme auto-updates directly in database"]);
    } elseif ($act === 'disable-all-autoupdate') {
        $setOpt('auto_update_themes', []);
        echo json_encode(['ok' => true, 'output' => "Disabled all theme auto-updates directly in database"]);
    } else {
        echo json_encode(['ok' => false, 'error' => "Unsupported theme DB fallback action: {$act}"]);
    }
    exit;
}
if ($action === 'set_blog_public') {
    $val = !empty($params['enabled']) ? '1' : '0';
    $setOpt('blog_public', $val);
    echo json_encode(['ok' => true, 'blog_public' => $val]);
    exit;
}
if ($action === 'setup_admin') {
    $title = trim((string)($params['site_title'] ?? ''));
    $user  = trim((string)($params['admin_user'] ?? ''));
    $email = trim((string)($params['admin_email'] ?? ''));
    $pass  = (string)($params['admin_pass'] ?? '');
    if ($title !== '') $setOpt('blogname', $title);
    if ($email !== '') $setOpt('admin_email', $email);
    $usersTbl = '`' . preg_replace('/[^A-Za-z0-9_]/', '', $prefix . 'users') . '`';
    $metaTbl  = '`' . preg_replace('/[^A-Za-z0-9_]/', '', $prefix . 'usermeta') . '`';
    $uid = null;
    if ($user !== '') {
        $st = $pdo->prepare("SELECT ID FROM {$usersTbl} WHERE user_login = ? LIMIT 1");
        $st->execute([$user]);
        $uid = $st->fetchColumn();
    }
    if (!$uid) {
        $st = $pdo->prepare("SELECT u.ID FROM {$usersTbl} u INNER JOIN {$metaTbl} m ON m.user_id = u.ID WHERE m.meta_key = ? AND m.meta_value LIKE '%administrator%' ORDER BY u.ID ASC LIMIT 1");
        $st->execute([$prefix . 'capabilities']);
        $uid = $st->fetchColumn();
    }
    if ($uid) {
        if ($email !== '') $pdo->prepare("UPDATE {$usersTbl} SET user_email = ? WHERE ID = ?")->execute([$email, $uid]);
        if ($pass !== '') {
            $hash = password_hash($pass, PASSWORD_BCRYPT);
            $phpass = $siteDir . '/wp-includes/class-phpass.php';
            if (is_file($phpass)) {
                require_once $phpass;
                if (class_exists('PasswordHash')) {
                    $hash = (new PasswordHash(8, true))->HashPassword($pass);
                }
            }
            $pdo->prepare("UPDATE {$usersTbl} SET user_pass = ? WHERE ID = ?")->execute([$hash, $uid]);
        }
    }
    echo json_encode(['ok' => true, 'output' => 'Updated setup credentials directly in database']);
    exit;
}
"#;

    let mut cmd = safe_command("php");
    let _ = apply_tenant_drop(&mut cmd, &path)?;
    cmd.args(["-r", php_script])
        .env("DP_SITE_DIR", &path)
        .env("DP_DB_NAME", &db_name)
        .env("DP_DB_USER", &db_user)
        .env("DP_DB_PASS", &db_pass)
        .env("DP_DB_HOST", &db_host)
        .env("DP_DB_PORT", &db_port)
        .env("DP_DB_PREFIX", &prefix)
        .env("DP_WP_ACTION", action)
        .env("DP_WP_PARAMS", serde_json::to_string(&params).unwrap_or_else(|_| "{}".to_string()));

    let out = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true).output(),
    )
    .await
    .map_err(|_| "Direct-DB helper timed out".to_string())?
    .map_err(|e| format!("Failed invoking Direct-DB helper: {e}"))?;

    let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let val: serde_json::Value = serde_json::from_str(&raw).map_err(|_| {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if stderr.is_empty() { format!("Unexpected Direct-DB output: {raw}") } else { stderr }
    })?;
    if val.get("ok").and_then(|v| v.as_bool()) == Some(false) {
        return Err(val["error"].as_str().unwrap_or("Direct-DB error").to_string());
    }
    Ok(val)
}

async fn list_extensions(domain: &str, refresh: bool, kind: &str) -> Result<serde_json::Value, String> {
    let cli_subcmd = if kind == "themes" { "theme" } else { "plugin" };
    if !refresh {
        if let Ok(fb) = wp_direct_db_fallback(domain, kind, serde_json::json!({})).await {
            return Ok(fb["items"].clone());
        }
        let out = wp(
            domain,
            &[
                cli_subcmd,
                "list",
                "--fields=name,title,status,update,version,auto_update",
                "--format=json",
            ],
        )
        .await?;
        return serde_json::from_str::<serde_json::Value>(&out)
            .map_err(|e| format!("Invalid {cli_subcmd} list JSON: {e}"));
    }

    if let Ok(out) = wp(
        domain,
        &[
            cli_subcmd,
            "list",
            "--fields=name,title,status,update,version,auto_update",
            "--format=json",
        ],
    )
    .await
    {
        if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&out) {
            return Ok(parsed);
        }
    }
    let fb = wp_direct_db_fallback(domain, kind, serde_json::json!({})).await?;
    Ok(fb["items"].clone())
}

/// List plugins with status and update info (Direct-DB PDO primary when `!refresh`, falling back to
/// `wp-cli` on error or when `refresh == true` to probe live WordPress.org updates).
pub async fn plugins(domain: &str, refresh: bool) -> Result<serde_json::Value, String> {
    list_extensions(domain, refresh, "plugins").await
}

/// List themes with status and update info (Direct-DB PDO primary when `!refresh`, falling back to
/// `wp-cli` on error or when `refresh == true` to probe live WordPress.org updates).
pub async fn themes(domain: &str, refresh: bool) -> Result<serde_json::Value, String> {
    list_extensions(domain, refresh, "themes").await
}

/// Update WordPress core.
pub async fn update_core(domain: &str) -> Result<String, String> {
    let result = wp(domain, &["core", "update"]).await?;
    // Fix ownership after update
    safe_command("chown")
        .args(["-R", "www-data:www-data", &site_path(domain)?])
        .output()
        .await
        .ok();
    Ok(result)
}

/// Update all plugins.
pub async fn update_all_plugins(domain: &str) -> Result<String, String> {
    let result = wp(domain, &["plugin", "update", "--all"]).await?;
    safe_command("chown")
        .args(["-R", "www-data:www-data", &site_path(domain)?])
        .output()
        .await
        .ok();
    Ok(result)
}

/// Update all themes.
pub async fn update_all_themes(domain: &str) -> Result<String, String> {
    let result = wp(domain, &["theme", "update", "--all"]).await?;
    safe_command("chown")
        .args(["-R", "www-data:www-data", &site_path(domain)?])
        .output()
        .await
        .ok();
    Ok(result)
}

/// Validate a WordPress plugin/theme slug: alphanumeric, hyphens, underscores only.
/// Rejects URLs, flags, and shell metacharacters.
fn is_valid_wp_slug(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && !name.starts_with('-')
        && !name.contains("://")
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Validate an optional WordPress plugin/theme version string (e.g. "6.2.1", "5.8.4").
fn is_valid_wp_version(ver: &str) -> bool {
    !ver.is_empty()
        && ver.len() <= 32
        && !ver.starts_with('-')
        && ver
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// Plugin action: activate, deactivate, enable, disable, update, delete, install, rollback.
pub async fn plugin_action(
    domain: &str,
    name: &str,
    action: &str,
    version: Option<&str>,
) -> Result<String, String> {
    if action == "enable-all-autoupdate" {
        return match wp(domain, &["plugin", "auto-updates", "enable", "--all"]).await {
            Ok(s) => Ok(s),
            Err(_) => Ok(wp_direct_db_fallback(domain, "plugin_action", serde_json::json!({ "action": action, "name": name })).await?["output"].as_str().unwrap_or("OK").to_string()),
        };
    }
    if action == "disable-all-autoupdate" {
        return match wp(domain, &["plugin", "auto-updates", "disable", "--all"]).await {
            Ok(s) => Ok(s),
            Err(_) => Ok(wp_direct_db_fallback(domain, "plugin_action", serde_json::json!({ "action": action, "name": name })).await?["output"].as_str().unwrap_or("OK").to_string()),
        };
    }
    if !is_valid_wp_slug(name) {
        return Err("Invalid plugin name. Only alphanumeric, hyphens, and underscores allowed.".into());
    }
    let clean_ver = version.map(str::trim).filter(|s| !s.is_empty());
    if let Some(v) = clean_ver {
        if !is_valid_wp_version(v) {
            return Err("Invalid plugin version string.".into());
        }
    }
    let normalized = match action {
        "enable" => "activate",
        "disable" => "deactivate",
        other => other,
    };
    let result = match normalized {
        "activate" | "deactivate" => match wp(domain, &["plugin", normalized, name]).await {
            Ok(s) => s,
            Err(_) => wp_direct_db_fallback(domain, "plugin_action", serde_json::json!({ "action": normalized, "name": name })).await?["output"].as_str().unwrap_or("OK").to_string(),
        },
        "update" | "delete" => wp(domain, &["plugin", normalized, name]).await?,
        "install" => {
            if let Some(v) = clean_ver {
                let ver_arg = format!("--version={v}");
                wp(domain, &["plugin", "install", name, &ver_arg, "--force", "--activate"]).await?
            } else {
                wp(domain, &["plugin", "install", name, "--activate"]).await?
            }
        }
        "rollback" => {
            let v = clean_ver.ok_or_else(|| "Target version is required for rollback".to_string())?;
            let ver_arg = format!("--version={v}");
            wp(domain, &["plugin", "install", name, &ver_arg, "--force"]).await?
        }
        "enable-autoupdate" => match wp(domain, &["plugin", "auto-updates", "enable", name]).await {
            Ok(s) => s,
            Err(_) => wp_direct_db_fallback(domain, "plugin_action", serde_json::json!({ "action": normalized, "name": name })).await?["output"].as_str().unwrap_or("OK").to_string(),
        },
        "disable-autoupdate" => match wp(domain, &["plugin", "auto-updates", "disable", name]).await {
            Ok(s) => s,
            Err(_) => wp_direct_db_fallback(domain, "plugin_action", serde_json::json!({ "action": normalized, "name": name })).await?["output"].as_str().unwrap_or("OK").to_string(),
        },
        _ => return Err(format!("Unknown action: {action}")),
    };
    if matches!(normalized, "install" | "update" | "rollback") {
        safe_command("chown")
            .args(["-R", "www-data:www-data", &site_path(domain)?])
            .output()
            .await
            .ok();
    }
    Ok(result)
}

/// Theme action: activate, deactivate, enable, disable, update, delete, install, rollback, autoupdates.
pub async fn theme_action(
    domain: &str,
    name: &str,
    action: &str,
    version: Option<&str>,
) -> Result<String, String> {
    if action == "enable-all-autoupdate" {
        return match wp(domain, &["theme", "auto-updates", "enable", "--all"]).await {
            Ok(s) => Ok(s),
            Err(_) => Ok(wp_direct_db_fallback(domain, "theme_action", serde_json::json!({ "action": action, "name": name })).await?["output"].as_str().unwrap_or("OK").to_string()),
        };
    }
    if action == "disable-all-autoupdate" {
        return match wp(domain, &["theme", "auto-updates", "disable", "--all"]).await {
            Ok(s) => Ok(s),
            Err(_) => Ok(wp_direct_db_fallback(domain, "theme_action", serde_json::json!({ "action": action, "name": name })).await?["output"].as_str().unwrap_or("OK").to_string()),
        };
    }
    if !is_valid_wp_slug(name) {
        return Err("Invalid theme name. Only alphanumeric, hyphens, and underscores allowed.".into());
    }
    let clean_ver = version.map(str::trim).filter(|s| !s.is_empty());
    if let Some(v) = clean_ver {
        if !is_valid_wp_version(v) {
            return Err("Invalid theme version string.".into());
        }
    }
    let normalized = match action {
        "enable" => "activate",
        "disable" => "deactivate",
        other => other,
    };
    let result = match normalized {
        "activate" => match wp(domain, &["theme", "activate", name]).await {
            Ok(s) => s,
            Err(_) => wp_direct_db_fallback(domain, "theme_action", serde_json::json!({ "action": "activate", "name": name })).await?["output"].as_str().unwrap_or("OK").to_string(),
        },
        "deactivate" => {
            wp_direct_db_fallback(domain, "theme_action", serde_json::json!({ "action": "deactivate", "name": name })).await?["output"]
                .as_str()
                .unwrap_or("Theme disabled directly in database")
                .to_string()
        }
        "update" | "delete" => wp(domain, &["theme", normalized, name]).await?,
        "install" => {
            if let Some(v) = clean_ver {
                let ver_arg = format!("--version={v}");
                wp(domain, &["theme", "install", name, &ver_arg, "--force"]).await?
            } else {
                wp(domain, &["theme", "install", name]).await?
            }
        }
        "rollback" => {
            let v = clean_ver.ok_or_else(|| "Target version is required for rollback".to_string())?;
            let ver_arg = format!("--version={v}");
            wp(domain, &["theme", "install", name, &ver_arg, "--force"]).await?
        }
        "enable-autoupdate" => match wp(domain, &["theme", "auto-updates", "enable", name]).await {
            Ok(s) => s,
            Err(_) => wp_direct_db_fallback(domain, "theme_action", serde_json::json!({ "action": normalized, "name": name })).await?["output"].as_str().unwrap_or("OK").to_string(),
        },
        "disable-autoupdate" => match wp(domain, &["theme", "auto-updates", "disable", name]).await {
            Ok(s) => s,
            Err(_) => wp_direct_db_fallback(domain, "theme_action", serde_json::json!({ "action": normalized, "name": name })).await?["output"].as_str().unwrap_or("OK").to_string(),
        },
        _ => return Err(format!("Unknown action: {action}")),
    };
    if matches!(normalized, "install" | "update" | "rollback") {
        safe_command("chown")
            .args(["-R", "www-data:www-data", &site_path(domain)?])
            .output()
            .await
            .ok();
    }
    Ok(result)
}

/// Install WordPress from scratch.
pub async fn install(
    domain: &str,
    url: &str,
    title: &str,
    admin_user: &str,
    admin_pass: &str,
    admin_email: &str,
    db_name: &str,
    db_user: &str,
    db_pass: &str,
    db_host: &str,
) -> Result<String, String> {
    ensure_cli().await?;
    let path = site_path(domain)?;

    // Ensure document root exists and is owned by www-data before dropped-privilege wp-cli writes to it.
    tokio::fs::create_dir_all(&path)
        .await
        .map_err(|e| format!("Failed to create site directory {path}: {e}"))?;
    let _ = safe_command("chown")
        .args(["-R", "www-data:www-data", &path])
        .output()
        .await;

    // Download WordPress core files
    wp(domain, &["core", "download", "--force"]).await?;

    // Wait briefly for a newly created MariaDB container to finish initializing
    // before invoking `wp config create` (returns immediately if already accepting TCP/MySQL).
    if db_host != "localhost" && !db_host.is_empty() {
        let (wait_host, wait_port) = match db_host.rsplit_once(':') {
            Some((h, p)) if !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()) => (h, p),
            _ => (db_host, "3306"),
        };
        for attempt in 0..25 {
            if attempt > 0 {
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            }
            let check = safe_command("php")
                .args([
                    "-r",
                    "mysqli_report(MYSQLI_REPORT_OFF); $c = @mysqli_connect(getenv('DB_H'), getenv('DB_U'), getenv('DB_P'), getenv('DB_N'), (int)getenv('DB_PORT')); if ($c) { mysqli_close($c); echo 'OK'; }",
                ])
                .env("DB_H", wait_host)
                .env("DB_PORT", wait_port)
                .env("DB_U", db_user)
                .env("DB_P", db_pass)
                .env("DB_N", db_name)
                .output()
                .await;
            if let Ok(o) = check {
                if String::from_utf8_lossy(&o.stdout).contains("OK") {
                    break;
                }
            }
        }
    }

    // Create wp-config.php (--skip-plugins --skip-themes for safety)
    //
    // These two calls predate `wp_at_root` — the file's own doc comment on that
    // function is what a hand-rolled second implementation already cost once —
    // and never got folded into it, so they kept its exact pre-fix shape: no
    // timeout, no kill_on_drop. Same fix, applied directly here rather than
    // rerouting through wp_at_root (whose signature assumes --skip-plugins
    // covers both plugins and themes together, which happens to match here, but
    // these two calls carry additional db-credential args wp_at_root's plain
    // `args: &[&str]` already accepts fine — kept separate only to avoid
    // widening this session's diff into a call-site migration).
    let mut cfg_cmd = safe_command(WP_CLI);
    let cfg_dropped = apply_tenant_drop(&mut cfg_cmd, &path)?;
    cfg_cmd.args([
        "config",
        "create",
        &format!("--dbname={db_name}"),
        &format!("--dbuser={db_user}"),
        &format!("--dbpass={db_pass}"),
        &format!("--dbhost={db_host}"),
        "--skip-plugins",
        "--skip-themes",
        &format!("--path={path}"),
    ]);
    if !cfg_dropped {
        cfg_cmd.arg("--allow-root");
    }
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(600),
        cfg_cmd
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| "wp config create timed out".to_string())?
    .map_err(|e| format!("wp config create: {e}"))?;

    if !out.status.success() {
        return Err(format!(
            "Config create failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }

    // Install WordPress (--skip-plugins --skip-themes for safety)
    let mut inst_cmd = safe_command(WP_CLI);
    let inst_dropped = apply_tenant_drop(&mut inst_cmd, &path)?;
    inst_cmd.args([
        "core",
        "install",
        &format!("--url={url}"),
        &format!("--title={title}"),
        &format!("--admin_user={admin_user}"),
        &format!("--admin_password={admin_pass}"),
        &format!("--admin_email={admin_email}"),
        "--skip-plugins",
        "--skip-themes",
        &format!("--path={path}"),
    ]);
    if !inst_dropped {
        inst_cmd.arg("--allow-root");
    }
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(600),
        inst_cmd
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| "wp core install timed out".to_string())?
    .map_err(|e| format!("wp core install: {e}"))?;

    if !out.status.success() {
        return Err(format!(
            "Core install failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }

    // Fix ownership
    safe_command("chown")
        .args(["-R", "www-data:www-data", &path])
        .output()
        .await
        .ok();

    // wp-cli's `config create` leaves wp-config.php at the process umask's default
    // (644 here) — tighten to 640, same fix wp_vulnerability.rs's "wp-config-perms"
    // hardening check already applies, but on a POST-INSTALL opt-in pass only.
    // This blocks reads from any OTHER local account on the box; it does not (and
    // via chmod alone cannot) isolate this site from another tenant's own PHP-FPM
    // pool or client-role shell, since every site currently shares the identical
    // www-data:www-data identity — that is the separate, already-tracked
    // per-site-OS-user architecture question (#85), unchanged by this fix.
    safe_command("chmod")
        .args(["640", &format!("{path}/wp-config.php")])
        .output()
        .await
        .ok();

    Ok("WordPress installed successfully".into())
}

/// What happened to a site's stored canonical URL when its certificate landed.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CanonicalUrlOutcome {
    /// There is no WordPress at this vhost, or its URL is not ours to change.
    Untouched,
    /// `siteurl`/`home` moved from plain HTTP to HTTPS.
    Promoted,
    /// wp-cli refused. The certificate is live and nginx now redirects to it,
    /// but the site still tells every visitor to use HTTP.
    Failed(String),
}

impl CanonicalUrlOutcome {
    pub fn failure(&self) -> Option<&str> {
        match self {
            Self::Failed(e) => Some(e),
            _ => None,
        }
    }
}

/// Decide whether a stored canonical URL should be moved to HTTPS.
///
/// Returns the replacement only when the stored value is exactly the plain-HTTP
/// form of this vhost's own domain — the state DockPanel itself creates when it
/// installs a site before the certificate exists. Any other value (a different
/// host, a sub-path, an already-secure URL) was chosen by the operator and is
/// left alone: promoting it would silently repoint someone's site.
pub fn https_promotion_target(current: &str, domain: &str) -> Option<String> {
    let current = current.trim().trim_end_matches('/');
    let plain = format!("http://{domain}");
    if current.eq_ignore_ascii_case(&plain) {
        Some(format!("https://{domain}"))
    } else {
        None
    }
}

/// Move a WordPress site's canonical URL from HTTP to HTTPS.
///
/// Called once a certificate is in place. A site installed before its
/// certificate is reachable and correct on HTTP, but the moment nginx starts
/// redirecting to HTTPS the stored URL is the thing that decides what every
/// generated link, redirect and asset reference says — so this is what finishes
/// the job, not a cosmetic tidy-up.
pub async fn promote_site_url_to_https(domain: &str) -> CanonicalUrlOutcome {
    if !detect(domain) {
        return CanonicalUrlOutcome::Untouched;
    }
    let mut changed = false;
    for option in ["siteurl", "home"] {
        let current = match wp(domain, &["option", "get", option]).await {
            Ok(v) => v,
            Err(e) => return CanonicalUrlOutcome::Failed(format!("read {option}: {e}")),
        };
        let Some(target) = https_promotion_target(&current, domain) else {
            continue;
        };
        if let Err(e) = wp(domain, &["option", "update", option, &target]).await {
            return CanonicalUrlOutcome::Failed(format!("update {option}: {e}"));
        }
        changed = true;
    }
    if changed {
        CanonicalUrlOutcome::Promoted
    } else {
        CanonicalUrlOutcome::Untouched
    }
}

/// The comment a site's auto-update cron line ends with.
///
/// Compared with [`line_marked_for`], never with `contains`. The marker embeds a
/// domain and sits at the end of the line, so an unanchored test let one site
/// answer for another whose domain merely EXTENDS it: `# wp-auto-update-example.com`
/// is a substring of `# wp-auto-update-example.community`. Toggling auto-update
/// on `example.com`, or simply deleting that site, therefore stripped
/// `example.community`'s line — silently ending core, plugin and theme security
/// updates for a site the actor did not own, with nothing logged against it.
fn auto_update_marker(domain: &str) -> String {
    format!("# wp-auto-update-{domain}")
}

/// Whether `line` is the auto-update cron line carrying exactly `marker`.
fn line_marked_for(line: &str, marker: &str) -> bool {
    line.trim_end().ends_with(marker)
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AutoUpdatePolicy {
    pub core: String,
    pub plugins: bool,
    pub themes: bool,
}

impl AutoUpdatePolicy {
    pub fn disabled() -> Self {
        Self {
            core: "disabled".to_string(),
            plugins: false,
            themes: false,
        }
    }

    pub fn is_enabled(&self) -> bool {
        matches!(self.core.as_str(), "minor" | "all") || self.plugins || self.themes
    }

    pub fn normalized(&self) -> Self {
        Self {
            core: match self.core.as_str() {
                "minor" => "minor".to_string(),
                "all" => "all".to_string(),
                _ => "disabled".to_string(),
            },
            plugins: self.plugins,
            themes: self.themes,
        }
    }
}

/// Render the daily root crontab entry for a site's auto-update policy,
/// or `None` when core, plugins, and themes are all disabled.
pub fn render_auto_update_cron_line(
    domain: &str,
    path: &str,
    policy: &AutoUpdatePolicy,
) -> Option<String> {
    let mut steps: Vec<String> = Vec::new();
    match policy.core.as_str() {
        "minor" => steps.push(format!(
            "{WP_CLI} core update --minor --skip-plugins --skip-themes --allow-root --path={path} > /dev/null 2>&1"
        )),
        "all" => steps.push(format!(
            "{WP_CLI} core update --skip-plugins --skip-themes --allow-root --path={path} > /dev/null 2>&1"
        )),
        _ => {}
    }
    if policy.plugins {
        steps.push(format!(
            "{WP_CLI} plugin update --all --skip-plugins --skip-themes --allow-root --path={path} > /dev/null 2>&1"
        ));
    }
    if policy.themes {
        steps.push(format!(
            "{WP_CLI} theme update --all --skip-plugins --skip-themes --allow-root --path={path} > /dev/null 2>&1"
        ));
    }
    if steps.is_empty() {
        return None;
    }
    Some(format!(
        "0 3 * * * {} {}",
        steps.join("; "),
        auto_update_marker(domain)
    ))
}

/// Parse a domain's auto-update policy from root's crontab contents.
/// Uses line-anchored marker matching so `example.com` cannot match `example.community`.
pub fn parse_auto_update_policy_from_crontab(crontab: &str, domain: &str) -> AutoUpdatePolicy {
    let marker = auto_update_marker(domain);
    let Some(line) = crontab.lines().find(|l| line_marked_for(l, &marker)) else {
        return AutoUpdatePolicy::disabled();
    };
    let core = if line.contains("core update --minor") {
        "minor".to_string()
    } else if line.contains("core update") {
        "all".to_string()
    } else {
        "disabled".to_string()
    };
    let plugins = line.contains("plugin update --all");
    let themes = line.contains("theme update --all");
    AutoUpdatePolicy {
        core,
        plugins,
        themes,
    }
}

/// Set or remove granular auto-update cron policy for a domain.
pub async fn set_auto_update_policy(
    domain: &str,
    policy: &AutoUpdatePolicy,
) -> Result<AutoUpdatePolicy, String> {
    let path = site_path(domain)?;
    let marker = auto_update_marker(domain);
    let normalized = policy.normalized();
    let cron_line = render_auto_update_cron_line(domain, &path, &normalized);

    // Get current crontab, FAIL-CLOSED.
    //
    // This used to be `.output().await.map(|o| …stdout…).unwrap_or_default()`,
    // which collapsed two different things into the same empty string: a spawn
    // failure (swallowed by `unwrap_or_default`) and a non-zero exit (the `map`
    // never looked at `o.status`). Either one produced `""`, and the twenty lines
    // below then hand `""` straight back to `crontab -` as root's COMPLETE new
    // content — so a transient failure here rewrote root's entire crontab, every
    // tenant's jobs and every system entry, down to at most this one WordPress
    // line. Reached from an ordinary authenticated request naming ONE site.
    let current = crate::services::crontab::read_crontab().await?;

    // Remove existing auto-update line for this domain — and ONLY this domain.
    let filtered: Vec<&str> = current
        .lines()
        .filter(|l| !line_marked_for(l, &marker))
        .collect();

    let mut new_crontab = filtered.join("\n");
    if !new_crontab.ends_with('\n') && !new_crontab.is_empty() {
        new_crontab.push('\n');
    }

    if let Some(line) = cron_line {
        new_crontab.push_str(&line);
        new_crontab.push('\n');
    }

    crate::services::crontab::write_crontab(&new_crontab).await?;
    Ok(normalized)
}

/// Set or remove auto-update cron.
pub async fn set_auto_update(domain: &str, enabled: bool) -> Result<(), String> {
    let policy = if enabled {
        AutoUpdatePolicy {
            core: "minor".to_string(),
            plugins: true,
            themes: true,
        }
    } else {
        AutoUpdatePolicy::disabled()
    };
    set_auto_update_policy(domain, &policy).await.map(|_| ())
}

/// Read auto-update cron policy for a domain from root's crontab.
///
/// Line-anchored for the same reason the removal is: the unanchored form
/// reported `example.com` as enabled off `example.community`'s line, and
/// `delete_site` used that answer to decide whether to run the strip — so the
/// mis-read and the destructive act were the same bug twice.
pub fn get_auto_update_policy(domain: &str) -> AutoUpdatePolicy {
    let crontab = match safe_command_sync("crontab").args(["-l", "-u", "root"]).output() {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).into_owned(),
        _ => return AutoUpdatePolicy::disabled(),
    };
    parse_auto_update_policy_from_crontab(&crontab, domain)
}

/// Check if auto-update cron is enabled for a domain.
pub fn is_auto_update_enabled(domain: &str) -> bool {
    get_auto_update_policy(domain).is_enabled()
}

/// Create a pre-update snapshot (files + DB) for rollback.
pub async fn create_update_snapshot(domain: &str) -> Result<String, String> {
    let _path = site_path(domain)?;
    let snapshot_dir = format!("/var/backups/dockpanel/wp-snapshots/{domain}");
    std::fs::create_dir_all(&snapshot_dir)
        .map_err(|e| format!("Create snapshot dir: {e}"))?;

    let timestamp = chrono::Utc::now().format("%Y%m%d_%H%M%S");
    let snapshot_path = format!("{snapshot_dir}/pre-update-{timestamp}.tar.gz");

    // Tar the site directory
    let tar = tokio::time::timeout(
        std::time::Duration::from_secs(120),
        safe_command("tar")
            .args(["czf", &snapshot_path, "-C", "/var/www", &format!("{domain}/public")])
            .kill_on_drop(true)
            .output()
    ).await
        .map_err(|_| "Snapshot tar timed out".to_string())?
        .map_err(|e| format!("Snapshot tar: {e}"))?;

    if !tar.status.success() {
        let stderr = String::from_utf8_lossy(&tar.stderr);
        return Err(format!("Snapshot failed: {}", stderr.chars().take(200).collect::<String>()));
    }

    // DB dump if WordPress has a database — fail closed so rollback never restores stale files over a mutated DB.
    let db_name_output = wp(domain, &["config", "get", "DB_NAME"]).await.unwrap_or_default();
    let db_name = db_name_output.trim();
    if !db_name.is_empty() {
        let db_path = format!("{snapshot_dir}/pre-update-{timestamp}.sql");
        if let Err(e) = wp(domain, &["db", "export", &db_path, "--quiet"]).await {
            std::fs::remove_file(&snapshot_path).ok();
            return Err(format!("Pre-update database snapshot failed: {e}"));
        }
    }

    // Cleanup old snapshots (keep last 5)
    if let Ok(entries) = std::fs::read_dir(&snapshot_dir) {
        let mut files: Vec<_> = entries
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tar.gz"))
            .collect();
        files.sort_by_key(|e| std::cmp::Reverse(e.file_name()));
        for old in files.iter().skip(5) {
            std::fs::remove_file(old.path()).ok();
            // Also remove matching .sql
            let sql = old.path().with_extension("").with_extension("sql");
            std::fs::remove_file(sql).ok();
        }
    }

    tracing::info!("WP update snapshot created for {domain}: {snapshot_path}");
    Ok(snapshot_path)
}

/// Rollback a WordPress site to a snapshot.
pub async fn rollback_from_snapshot(domain: &str, snapshot_path: &str) -> Result<(), String> {
    if !std::path::Path::new(snapshot_path).exists() {
        return Err("Snapshot file not found".to_string());
    }

    // Extract tar over site directory
    let restore = tokio::time::timeout(
        std::time::Duration::from_secs(120),
        safe_command("tar")
            .args(["xzf", snapshot_path, "-C", "/var/www"])
            .kill_on_drop(true)
            .output()
    ).await
        .map_err(|_| "Rollback timed out".to_string())?
        .map_err(|e| format!("Rollback tar: {e}"))?;

    if !restore.status.success() {
        return Err("Rollback tar extraction failed".to_string());
    }

    // Restore DB if SQL dump exists
    let sql_path = snapshot_path.replace(".tar.gz", ".sql");
    if std::path::Path::new(&sql_path).exists() {
        wp(domain, &["db", "import", &sql_path, "--quiet"])
            .await
            .map_err(|e| format!("Rollback DB import failed: {e}"))?;
    }

    // Fix ownership
    let _ = safe_command("chown")
        .args(["-R", "www-data:www-data", &format!("/var/www/{domain}/public")])
        .output()
        .await;

    tracing::info!("WP rollback completed for {domain} from {snapshot_path}");
    Ok(())
}

/// Run a health check on a WordPress site after update.
pub async fn health_check(domain: &str) -> bool {
    let path = match site_path(domain) {
        Ok(p) => p,
        Err(_) => return false,
    };
    let mut cmd = safe_command(WP_CLI);
    let dropped = match apply_tenant_drop(&mut cmd, &path) {
        Ok(d) => d,
        Err(_) => return false,
    };
    cmd.args([
        "core",
        "is-installed",
        "--skip-plugins",
        "--skip-themes",
        &format!("--path={path}"),
    ]);
    if !dropped {
        cmd.arg("--allow-root");
    }
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        cmd.kill_on_drop(true).output(),
    )
    .await;

    let wp_ok = match result {
        Ok(Ok(out)) => out.status.success(),
        _ => false,
    };
    if !wp_ok {
        return false;
    }

    // Also verify the live site renders without HTTP 5xx or a WordPress fatal error.
    let resolve_http = format!("{domain}:80:127.0.0.1");
    let resolve_https = format!("{domain}:443:127.0.0.1");
    let http_probe = tokio::time::timeout(
        std::time::Duration::from_secs(12),
        safe_command("curl")
            .args([
                "-sS",
                "-m",
                "10",
                "--max-redirs",
                "5",
                "-L",
                "--resolve",
                &resolve_http,
                "--resolve",
                &resolve_https,
                "-w",
                "\n__DP_HTTP_STATUS__%{http_code}",
                &format!("http://{domain}/"),
            ])
            .kill_on_drop(true)
            .output(),
    )
    .await;

    if let Ok(Ok(out)) = http_probe {
        let raw = String::from_utf8_lossy(&out.stdout);
        if let Some((body, code_str)) = raw.rsplit_once("\n__DP_HTTP_STATUS__") {
            if let Ok(status) = code_str.trim().parse::<u16>() {
                if status >= 500 || status == 0 {
                    tracing::warn!("WP health_check HTTP probe failed for {domain}: status={status}");
                    return false;
                }
                if body.contains("There has been a critical error on this website")
                    || body.contains("Fatal error:")
                    || body.contains("Parse error:")
                {
                    tracing::warn!("WP health_check detected PHP fatal error in response for {domain}");
                    return false;
                }
                return status == 200 || (300..400).contains(&status);
            }
        }
    }

    true
}

/// Update WordPress with snapshot + rollback on failure.
pub async fn update_with_rollback(domain: &str) -> Result<serde_json::Value, String> {
    // Held for the whole snapshot→update→rollback sequence: the snapshot at
    // step 2 is a point-in-time copy of the docroot, and a rollback at step 6
    // restores it unconditionally. Anything else that writes into this
    // site's files while that window is open (hardening, a backup restore, a
    // staging sync) would otherwise be silently discarded by the rollback, or
    // itself discard the update — see site_lock's module doc.
    let _guard = crate::site_lock::lock_site(domain).await;

    let mut log: Vec<String> = Vec::new();

    // 1. Health check before update
    if !health_check(domain).await {
        return Err("Site failed pre-update health check — skipping update".to_string());
    }
    log.push("Pre-update health check: passed".into());

    // 2. Create snapshot
    let snapshot = create_update_snapshot(domain).await?;
    log.push("Snapshot created".into());

    // 3. Get current versions
    let core_before = wp(domain, &["core", "version"]).await.unwrap_or_default().trim().to_string();

    // 4. Run updates
    let core_ok = wp(domain, &["core", "update"]).await.is_ok();
    let plugins_ok = wp(domain, &["plugin", "update", "--all"]).await.is_ok();
    let themes_ok = wp(domain, &["theme", "update", "--all"]).await.is_ok();
    log.push(format!("Updates: core={}, plugins={}, themes={}",
        if core_ok { "ok" } else { "failed" },
        if plugins_ok { "ok" } else { "failed" },
        if themes_ok { "ok" } else { "failed" }));

    // 5. Fix ownership
    let _ = safe_command("chown")
        .args(["-R", "www-data:www-data", &format!("/var/www/{domain}/public")])
        .output()
        .await;

    // 6. Post-update health check
    let healthy = health_check(domain).await;

    if !healthy {
        log.push("Post-update health check: FAILED — rolling back".into());
        match rollback_from_snapshot(domain, &snapshot).await {
            Ok(()) => {
                log.push("Rollback completed successfully".into());
                tracing::warn!("WP update for {domain} rolled back due to health check failure");
            }
            Err(e) => {
                log.push(format!("Rollback failed: {e}"));
                tracing::error!("WP rollback failed for {domain}: {e}");
            }
        }
    } else {
        log.push("Post-update health check: passed".into());
    }

    let core_after = wp(domain, &["core", "version"]).await.unwrap_or_default().trim().to_string();

    Ok(serde_json::json!({
        "domain": domain,
        "healthy": healthy,
        "rolled_back": !healthy,
        "core_before": core_before,
        "core_after": core_after,
        "snapshot": snapshot,
        "log": log,
    }))
}

/// Get database connection details from wp-config.php (pure-Rust parse, wp-cli fallback).
pub async fn db_info(domain: &str) -> Result<serde_json::Value, String> {
    let path = site_path(domain)?;
    if let Ok(cfg) = read_wp_config_for_root(&path).await {
        let consts = parse_wp_config_constants(&cfg);
        if let (Some(db_name), Some(db_user), Some(db_host), Some(table_prefix)) = (
            consts.db_name.as_deref().map(str::trim).filter(|s| !s.is_empty()),
            consts.db_user.as_deref().map(str::trim).filter(|s| !s.is_empty()),
            consts.db_host.as_deref().map(str::trim),
            consts.table_prefix.as_deref().map(str::trim).filter(|s| !s.is_empty()),
        ) {
            return Ok(serde_json::json!({
                "db_name": db_name,
                "db_user": db_user,
                "db_host": if db_host.is_empty() { "localhost:3306" } else { db_host },
                "table_prefix": table_prefix,
            }));
        }
    }

    let db_name = wp(domain, &["config", "get", "DB_NAME"]).await.unwrap_or_default();
    let db_user = wp(domain, &["config", "get", "DB_USER"]).await.unwrap_or_default();
    let db_host = wp(domain, &["config", "get", "DB_HOST"]).await.unwrap_or_default();
    let prefix = wp(domain, &["config", "get", "table_prefix"]).await.unwrap_or_else(|_| "wp_".into());
    Ok(serde_json::json!({
        "db_name": db_name.trim(),
        "db_user": db_user.trim(),
        "db_host": if db_host.trim().is_empty() { "localhost:3306" } else { db_host.trim() },
        "table_prefix": prefix.trim(),
    }))
}

/// Run a safe, allowlisted WP-CLI command in the site's directory.
/// Returns (success, output).
pub async fn run_cli(domain: &str, command: &str) -> Result<(bool, String), String> {
    let clean = command.trim();
    let clean = clean.strip_prefix("wp ").unwrap_or(clean).trim();
    if clean.is_empty() {
        return Err("Command is empty".to_string());
    }

    // Split shell arguments safely
    let parts: Vec<&str> = clean.split_whitespace().collect();
    if parts.is_empty() {
        return Err("Command is empty".to_string());
    }

    // Security: reject dangerous subcommands and flags that allow arbitrary PHP/shell/DB/file execution
    const ALLOWED_SUBCOMMANDS: &[&str] = &[
        "cache", "transient", "rewrite", "cron", "plugin", "theme", "option",
        "core", "user", "media", "post", "comment", "taxonomy", "term",
        "menu", "widget", "sidebar", "role", "cap", "maintenance-mode",
        "search-replace", "language",
    ];
    let subcmd = parts[0].to_ascii_lowercase();
    if !ALLOWED_SUBCOMMANDS.contains(&subcmd.as_str()) {
        return Err(format!(
            "WP-CLI subcommand '{}' is not permitted via the web terminal",
            parts[0]
        ));
    }
    for part in &parts {
        let lower = part.to_ascii_lowercase();
        if lower.starts_with("--require")
            || lower.starts_with("--exec")
            || lower.starts_with("--ssh")
            || lower.starts_with("--path")
            || lower.starts_with("--url")
            || lower == "--export"
            || lower.starts_with("--export=")
            || lower == "--allow-root"
        {
            return Err(format!("Flag '{}' is not permitted", part));
        }
    }

    // Prevent arbitrary remote ZIP / file installation via `wp plugin install` or `wp theme install`.
    if (subcmd == "plugin" || subcmd == "theme")
        && parts.get(1).is_some_and(|a| a.eq_ignore_ascii_case("install"))
    {
        for target in &parts[2..] {
            if target.starts_with('-') {
                continue;
            }
            if !is_valid_wp_slug(target) {
                return Err(format!(
                    "Only WordPress.org plugin/theme slugs are permitted for install (rejected '{}')",
                    target
                ));
            }
        }
    }

    ensure_cli().await?;
    let path = site_path(domain)?;
    let mut cmd = safe_command(WP_CLI);
    let dropped = apply_tenant_drop(&mut cmd, &path)?;
    cmd.args(&parts).arg(format!("--path={path}"));
    if !dropped {
        cmd.arg("--allow-root");
    }

    let out = tokio::time::timeout(
        std::time::Duration::from_secs(120),
        cmd.stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| "WP-CLI command timed out (120s limit)".to_string())?
    .map_err(|e| format!("Failed to execute WP-CLI: {e}"))?;

    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();

    let combined = if stderr.is_empty() {
        stdout
    } else if stdout.is_empty() {
        stderr
    } else {
        format!("{stdout}\n{stderr}")
    };

    Ok((out.status.success(), combined))
}

async fn wp_config_bool(domain: &str, key: &str) -> bool {
    let val = wp(domain, &["config", "get", key]).await.unwrap_or_default();
    val.trim().eq_ignore_ascii_case("true") || val.trim() == "1"
}

/// Get current feature status for Plesk-like WP Toolkit dashboard.
pub async fn get_features_status(domain: &str) -> Result<serde_json::Value, String> {
    let path = site_path(domain)?;

    // 1, 3, 8. Config flags from wp-config.php (fall back to wp-cli only when unreadable/dynamic)
    let (wp_debug, wp_debug_log, wp_debug_display, takeover_cron, vuln_protect) =
        if let Ok(cfg) = read_wp_config_for_root(&path).await {
            let consts = parse_wp_config_constants(&cfg);
            let wp_debug = if consts.dynamic_keys.contains("WP_DEBUG") {
                wp_config_bool(domain, "WP_DEBUG").await
            } else {
                consts.wp_debug.unwrap_or(false)
            };
            let wp_debug_log = if consts.dynamic_keys.contains("WP_DEBUG_LOG") {
                wp_config_bool(domain, "WP_DEBUG_LOG").await
            } else {
                consts.wp_debug_log.unwrap_or(false)
            };
            let wp_debug_display = if consts.dynamic_keys.contains("WP_DEBUG_DISPLAY") {
                wp_config_bool(domain, "WP_DEBUG_DISPLAY").await
            } else {
                consts.wp_debug_display.unwrap_or(false)
            };
            let takeover_cron = if consts.dynamic_keys.contains("DISABLE_WP_CRON") {
                wp_config_bool(domain, "DISABLE_WP_CRON").await
            } else {
                consts.disable_wp_cron.unwrap_or(false)
            };
            let vuln_protect = if consts.dynamic_keys.contains("DISALLOW_FILE_EDIT") {
                wp_config_bool(domain, "DISALLOW_FILE_EDIT").await
            } else {
                consts.disallow_file_edit.unwrap_or(false)
            };
            (
                wp_debug,
                wp_debug_log,
                wp_debug_display,
                takeover_cron,
                vuln_protect,
            )
        } else {
            (
                wp_config_bool(domain, "WP_DEBUG").await,
                wp_config_bool(domain, "WP_DEBUG_LOG").await,
                wp_config_bool(domain, "WP_DEBUG_DISPLAY").await,
                wp_config_bool(domain, "DISABLE_WP_CRON").await,
                wp_config_bool(domain, "DISALLOW_FILE_EDIT").await,
            )
        };

    // 4. Maintenance mode (.maintenance file or wp maintenance-mode)
    let maintenance_file = format!("{path}/.maintenance");
    let maintenance_mode = std::path::Path::new(&maintenance_file).exists();

    // 5. Hotlink protection marker
    let hotlink_flag = format!("/var/www/{domain}/.wp_hotlink");
    let hotlink_protect = std::path::Path::new(&hotlink_flag).exists();

    // 6. Password protection (check nginx auth config & htpasswd)
    let htpasswd_file = format!("/etc/nginx/htpasswd/{domain}");
    let legacy_file = format!("/var/www/{domain}/.htpasswd");
    let auth_conf = format!("/etc/nginx/auth/{domain}.conf");
    let auth_conf_active = std::fs::read_to_string(&auth_conf)
        .map(|c| c.contains("auth_basic \"Restricted Access\""))
        .unwrap_or(false);
    let pass_protect = auth_conf_active
        || (std::path::Path::new(&htpasswd_file).exists()
            && std::fs::read_to_string(&htpasswd_file).map(|s| !s.trim().is_empty()).unwrap_or(false))
        || std::path::Path::new(&legacy_file).exists();

    // 7. Caching
    let cache_flag = format!("/var/www/{domain}/.wp_nginx_cache");
    let nocache_flag = format!("/var/www/{domain}/.wp_nocache");
    let caching = std::path::Path::new(&cache_flag).exists() || !std::path::Path::new(&nocache_flag).exists();

    // 2, 9, 10. Search indexing, site title, and admin user/email via single Direct-DB PDO query (wp-cli fallback)
    let (search_indexing, site_title, first_admin, first_email) =
        if let Ok(db_res) = wp_direct_db_fallback(domain, "features_status", serde_json::json!({})).await {
            let public_val = db_res
                .get("blog_public")
                .and_then(|v| v.as_str())
                .unwrap_or("1");
            let search_indexing = public_val.trim() != "0";
            let site_title = db_res
                .get("blogname")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let first_admin = db_res
                .get("admin_user")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let first_email = db_res
                .get("admin_email")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            (search_indexing, site_title, first_admin, first_email)
        } else {
            let public_val = wp(domain, &["option", "get", "blog_public"]).await.unwrap_or_default();
            let search_indexing = public_val.trim() != "0";
            let site_title = wp(domain, &["option", "get", "blogname"]).await.unwrap_or_else(|_| domain.to_string());
            let admin_user = wp(domain, &["user", "list", "--role=administrator", "--field=user_login"]).await.unwrap_or_default();
            let first_admin = admin_user.lines().next().unwrap_or("admin").trim().to_string();
            let admin_email = wp(domain, &["user", "list", "--role=administrator", "--field=user_email"]).await.unwrap_or_default();
            let first_email = admin_email.lines().next().unwrap_or("").trim().to_string();
            (search_indexing, site_title, first_admin, first_email)
        };

    Ok(serde_json::json!({
        "wp_debug": wp_debug,
        "wp_debug_log": wp_debug_log,
        "wp_debug_display": wp_debug_display,
        "search_indexing": search_indexing,
        "takeover_cron": takeover_cron,
        "maintenance_mode": maintenance_mode,
        "hotlink_protect": hotlink_protect,
        "pass_protect": pass_protect,
        "caching": caching,
        "vuln_protect": vuln_protect,
        "site_title": if site_title.trim().is_empty() { domain.to_string() } else { site_title.trim().to_string() },
        "admin_user": if first_admin.is_empty() { "admin".to_string() } else { first_admin },
        "admin_email": first_email,
    }))
}

/// Toggle individual WordPress / Toolkit features.
pub async fn toggle_feature(domain: &str, feature: &str, enabled: bool, params: Option<serde_json::Value>) -> Result<serde_json::Value, String> {
    match feature {
        "wp_debug" => {
            let val = if enabled { "true" } else { "false" };
            wp(domain, &["config", "set", "WP_DEBUG", val, "--raw"]).await?;
            if let Some(p) = &params {
                if let Some(log) = p.get("debug_log").and_then(|v| v.as_bool()) {
                    let log_val = if log { "true" } else { "false" };
                    let _ = wp(domain, &["config", "set", "WP_DEBUG_LOG", log_val, "--raw"]).await;
                }
                if let Some(display) = p.get("debug_display").and_then(|v| v.as_bool()) {
                    let disp_val = if display { "true" } else { "false" };
                    let _ = wp(domain, &["config", "set", "WP_DEBUG_DISPLAY", disp_val, "--raw"]).await;
                }
            }
        }
        "search_indexing" => {
            let val = if enabled { "1" } else { "0" };
            if wp(domain, &["option", "update", "blog_public", val]).await.is_err() {
                wp_direct_db_fallback(domain, "set_blog_public", serde_json::json!({ "enabled": enabled })).await?;
            }
        }
        "takeover_cron" => {
            let val = if enabled { "true" } else { "false" };
            wp(domain, &["config", "set", "DISABLE_WP_CRON", val, "--raw"]).await?;
            let cron_marker = format!("# wp-cron-{domain}");
            let cron_line = format!("* * * * * curl -sS -L https://{domain}/wp-cron.php?doing_wp_cron >/dev/null 2>&1 {cron_marker}");
            let current = crate::services::crontab::read_crontab().await?;
            let filtered: Vec<&str> = current.lines().filter(|l| !l.trim_end().ends_with(&cron_marker)).collect();
            let mut new_crontab = filtered.join("\n");
            if !new_crontab.ends_with('\n') && !new_crontab.is_empty() {
                new_crontab.push('\n');
            }
            if enabled {
                new_crontab.push_str(&cron_line);
                new_crontab.push('\n');
            }
            crate::services::crontab::write_crontab(&new_crontab).await?;
        }
        "maintenance_mode" => {
            maintenance(domain, enabled).await?;
        }
        "hotlink_protection" => {
            let flag = format!("/var/www/{domain}/.wp_hotlink");
            if enabled {
                let _ = std::fs::write(&flag, "enabled");
            } else {
                let _ = std::fs::remove_file(&flag);
            }
        }
        "pass_protect" => {
            let htpasswd_dir = "/etc/nginx/htpasswd";
            let auth_conf_dir = "/etc/nginx/auth";
            let _ = std::fs::create_dir_all(htpasswd_dir);
            let _ = std::fs::create_dir_all(auth_conf_dir);

            let htpasswd_file = format!("{htpasswd_dir}/{domain}");
            let auth_file = format!("{auth_conf_dir}/{domain}.conf");
            let legacy_htpasswd = format!("/var/www/{domain}/.htpasswd");

            if enabled {
                let user = params
                    .as_ref()
                    .and_then(|p| p.get("user"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .unwrap_or("admin");
                if !is_valid_htpasswd_user(user) {
                    return Err("Invalid username: only alphanumeric, '.', '_', '-' (1-64 chars) allowed".into());
                }
                let pass = params
                    .as_ref()
                    .and_then(|p| p.get("pass"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if pass.is_empty() {
                    return Err("Password is required when enabling password protection".into());
                }
                let hash = hash_htpasswd_password(pass)?;
                let line = format!("{user}:{hash}\n");
                std::fs::write(&htpasswd_file, &line).map_err(|e| format!("Failed to write {htpasswd_file}: {e}"))?;
                let chgrp_ok = safe_command("chgrp")
                    .args(["www-data", &htpasswd_file])
                    .output()
                    .await
                    .is_ok_and(|o| o.status.success());
                if !chgrp_ok {
                    let _ = safe_command("chgrp").args(["nginx", &htpasswd_file]).output().await;
                }
                let _ = safe_command("chmod").args(["640", &htpasswd_file]).output().await;
                let _ = std::fs::remove_file(&legacy_htpasswd);

                // Write the nginx auth file
                let auth_content = format!(
                    "auth_basic \"Restricted Access\";\nauth_basic_user_file {htpasswd_file};\n"
                );
                std::fs::write(&auth_file, auth_content).map_err(|e| format!("Failed to write {auth_file}: {e}"))?;

                // Include in site's nginx config if not already included
                let site_conf = format!("{}/{}.conf", crate::services::nginx::sites_dir(), domain);
                let site_content = std::fs::read_to_string(&site_conf).unwrap_or_default();
                let include_stmt = format!("include {auth_file};");
                if !site_content.contains(&include_stmt) {
                    if let Some(pos) = site_content.rfind('}') {
                        let new_content = format!(
                            "{}\n    {}\n{}",
                            &site_content[..pos],
                            include_stmt,
                            &site_content[pos..]
                        );
                        std::fs::write(&site_conf, new_content).map_err(|e| format!("Failed to update site nginx config: {e}"))?;
                    }
                }

                // Verify and reload Nginx
                match crate::services::nginx::test_config().await {
                    Ok(out) if out.success => {
                        crate::services::nginx::reload().await?;
                    }
                    Ok(out) => return Err(format!("Nginx config test failed: {}", out.stderr)),
                    Err(e) => return Err(format!("Failed to run nginx config test: {e}")),
                }
            } else {
                let _ = std::fs::remove_file(&htpasswd_file);
                let _ = std::fs::remove_file(&legacy_htpasswd);
                std::fs::write(&auth_file, "# Password protection disabled\nauth_basic off;\n").ok();

                match crate::services::nginx::test_config().await {
                    Ok(out) if out.success => {
                        crate::services::nginx::reload().await?;
                    }
                    Ok(out) => return Err(format!("Nginx config test failed: {}", out.stderr)),
                    Err(e) => return Err(format!("Failed to run nginx config test: {e}")),
                }
            }
        }
        "caching" => {
            let flag = format!("/var/www/{domain}/.wp_nginx_cache");
            let nocache_flag = format!("/var/www/{domain}/.wp_nocache");
            let val = if enabled { "true" } else { "false" };
            let _ = wp(domain, &["config", "set", "WP_CACHE", val, "--raw"]).await;
            if enabled {
                let _ = std::fs::write(&flag, "enabled");
                let _ = std::fs::remove_file(&nocache_flag);
            } else {
                let _ = std::fs::remove_file(&flag);
                let _ = std::fs::write(&nocache_flag, "disabled");
            }
        }
        "vuln_protect" | "file_editing" => {
            let val = if enabled { "true" } else { "false" };
            let _ = wp(domain, &["config", "set", "DISALLOW_FILE_EDIT", val, "--raw"]).await;
            let _ = wp(domain, &["config", "set", "DISALLOW_FILE_MODS", val, "--raw"]).await;
        }
        _ => return Err(format!("Unknown feature: {feature}")),
    }
    Ok(serde_json::json!({ "feature": feature, "enabled": enabled, "ok": true }))
}

/// Enable or disable maintenance mode.
pub async fn maintenance(domain: &str, enabled: bool) -> Result<(), String> {
    let path = site_path(domain)?;
    let file = format!("{path}/.maintenance");
    if enabled {
        let _ = wp(domain, &["maintenance-mode", "activate"]).await;
        if !std::path::Path::new(&file).exists() {
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            let content = format!("<?php $upgrading = {ts}; ?>");
            std::fs::write(&file, content).map_err(|e| format!("Failed to create .maintenance: {e}"))?;
        }
    } else {
        let _ = wp(domain, &["maintenance-mode", "deactivate"]).await;
        if std::path::Path::new(&file).exists() {
            std::fs::remove_file(&file).map_err(|e| format!("Failed to remove .maintenance: {e}"))?;
        }
    }
    Ok(())
}

/// Verify WordPress core checksums.
pub async fn verify_integrity(domain: &str) -> Result<serde_json::Value, String> {
    let core_res = wp(domain, &["core", "verify-checksums"]).await;
    let core_clean = core_res.is_ok();
    let mut issues: Vec<serde_json::Value> = Vec::new();
    match &core_res {
        Ok(_) => {},
        Err(err) => {
            for line in err.lines() {
                let trimmed = line.trim();
                if trimmed.starts_with("Warning:") {
                    let msg = trimmed.trim_start_matches("Warning:").trim();
                    let (status, file) = if msg.starts_with("File doesn't exist:") {
                        ("Missing file", msg.trim_start_matches("File doesn't exist:").trim())
                    } else if msg.starts_with("File should not exist:") {
                        ("Unexpected file", msg.trim_start_matches("File should not exist:").trim())
                    } else if msg.starts_with("File doesn't verify against checksum:") {
                        ("Checksum mismatch", msg.trim_start_matches("File doesn't verify against checksum:").trim())
                    } else {
                        ("Notice", msg)
                    };
                    issues.push(serde_json::json!({
                        "file": file,
                        "status": status,
                        "message": msg,
                    }));
                } else if trimmed.starts_with("Error:") && !trimmed.contains("doesn't verify against checksums") {
                    issues.push(serde_json::json!({
                        "file": "WordPress Core",
                        "status": "Error",
                        "message": trimmed.trim_start_matches("Error:").trim(),
                    }));
                }
            }
            if issues.is_empty() {
                issues.push(serde_json::json!({
                    "file": "WordPress Core",
                    "status": "Verification notice",
                    "message": err,
                }));
            }
        }
    };
    Ok(serde_json::json!({
        "clean": core_clean && issues.is_empty(),
        "issues": issues,
        "message": if core_clean && issues.is_empty() {
            "WordPress core files checksums verified successfully. All core files match official release."
        } else {
            "Some files differ from the official WordPress release checksums."
        },
        "checked_at": chrono::Utc::now().to_rfc3339(),
    }))
}

/// Re-install WordPress core files cleanly from wordpress.org, preserving wp-content and wp-config.php.
pub async fn reinstall_core(domain: &str) -> Result<serde_json::Value, String> {
    let res = wp(domain, &["core", "download", "--skip-content", "--force"]).await?;
    let doc_root = format!("/var/www/{domain}/public");
    let _ = tokio::process::Command::new("chown")
        .args(&["-R", "www-data:www-data", &doc_root])
        .output()
        .await;
    Ok(serde_json::json!({
        "ok": true,
        "message": "WordPress core files re-installed successfully from official WordPress.org release.",
        "output": res
    }))
}

/// Update setup credentials (admin user, email, password, and site title).
pub async fn setup_admin(
    domain: &str,
    user: &str,
    email: &str,
    pass: Option<&str>,
    title: Option<&str>,
) -> Result<String, String> {
    if let Some(t) = title {
        if !t.trim().is_empty() {
            let _ = wp(domain, &["option", "update", "blogname", t.trim()]).await;
        }
    }

    let resolved_user = if user.trim().is_empty() {
        wp(domain, &["user", "list", "--role=administrator", "--field=user_login"])
            .await
            .ok()
            .and_then(|out| out.lines().next().map(|s| s.trim().to_string()))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "admin".to_string())
    } else {
        user.trim().to_string()
    };

    let mut args = vec!["user", "update", &resolved_user];
    let email_arg;
    if !email.trim().is_empty() {
        email_arg = format!("--user_email={}", email.trim());
        args.push(&email_arg);
    }
    let pass_arg;
    if let Some(p) = pass {
        if !p.is_empty() {
            pass_arg = format!("--user_pass={p}");
            args.push(&pass_arg);
        }
    }

    if wp(domain, &args).await.is_err() {
        let fb = wp_direct_db_fallback(
            domain,
            "setup_admin",
            serde_json::json!({
                "site_title": title.unwrap_or(""),
                "admin_user": &resolved_user,
                "admin_email": email.trim(),
                "admin_pass": pass.unwrap_or(""),
            }),
        )
        .await?;
        return Ok(fb["output"].as_str().unwrap_or("Updated in database").to_string());
    }
    Ok("WordPress setup credentials updated".into())
}

/// Copy WordPress data (files, database) to a target site.
pub async fn copy_data(
    src_domain: &str,
    dst_domain: &str,
    copy_files: bool,
    copy_db: bool,
) -> Result<String, String> {
    let src_path = site_path(src_domain)?;
    let dst_path = site_path(dst_domain)?;
    let mut messages = Vec::new();

    if copy_files {
        let src_content = format!("{src_path}/wp-content/");
        let dst_content = format!("{dst_path}/wp-content/");
        let out = safe_command("rsync")
            .args(["-avz", "--delete", &src_content, &dst_content])
            .output()
            .await
            .map_err(|e| format!("rsync failed: {e}"))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(format!("File sync failed: {err}"));
        }
        let _ = safe_command("chown")
            .args(["-R", "www-data:www-data", &dst_content])
            .output()
            .await;
        messages.push("WordPress files synced successfully");
    }

    if copy_db {
        std::fs::create_dir_all(WP_PRIVATE_TMP)
            .map_err(|e| format!("Failed to create private WP temp dir: {e}"))?;
        let _ = safe_command("chown")
            .args(["www-data:www-data", WP_PRIVATE_TMP])
            .output()
            .await;
        let _ = safe_command("chmod")
            .args(["700", WP_PRIVATE_TMP])
            .output()
            .await;

        let dump_file = format!("{WP_PRIVATE_TMP}/wp_copy_{}.sql", uuid::Uuid::new_v4().simple());
        let export_res = wp(src_domain, &["db", "export", &dump_file]).await;
        if let Err(e) = export_res {
            let _ = std::fs::remove_file(&dump_file);
            return Err(format!("Database export failed: {e}"));
        }
        let _ = safe_command("chmod").args(["600", &dump_file]).output().await;

        let import_res = wp(dst_domain, &["db", "import", &dump_file]).await;
        let _ = std::fs::remove_file(&dump_file);
        import_res.map_err(|e| format!("Database import failed: {e}"))?;

        let _ = wp(dst_domain, &["search-replace", "--all-tables", "--", src_domain, dst_domain]).await;
        messages.push("Database imported and domain migrated");
    }

    Ok(messages.join(". "))
}

/// Run automated mitigations: updates and security fixes.
pub async fn mitigate_vulns(domain: &str) -> Result<serde_json::Value, String> {
    let mut actions = Vec::new();
    match update_all_plugins(domain).await {
        Ok(res) => actions.push(format!("Plugins updated: {res}")),
        Err(e) => actions.push(format!("Plugin updates: {e}")),
    }
    let fixes = vec![
        "disable-file-editing".to_string(),
        "wp-config-perms".to_string(),
        "block-php-uploads".to_string(),
    ];
    match crate::services::wp_vulnerability::apply_hardening(domain, &fixes).await {
        Ok(res) => actions.push(format!("Applied {} security hardening measures", res.len())),
        Err(e) => actions.push(format!("Hardening: {e}")),
    }
    Ok(serde_json::json!({
        "ok": true,
        "actions": actions,
        "message": "Vulnerability mitigation completed"
    }))
}

/// Update `DB_PASSWORD` (and optionally `DB_USER`) inside `wp-config.php`.
pub async fn change_db_password(
    domain: &str,
    new_password: &str,
    db_user: Option<&str>,
) -> Result<(), String> {
    if new_password.is_empty() || new_password.contains('\0') || new_password.contains('\n') || new_password.contains('\r') {
        return Err("Invalid database password".into());
    }
    let path = site_path(domain)?;
    wp_at_root(&path, &["config", "set", "DB_PASSWORD", new_password], true).await?;
    if let Some(u) = db_user.map(str::trim).filter(|s| !s.is_empty()) {
        wp_at_root(&path, &["config", "set", "DB_USER", u], true).await?;
    }
    Ok(())
}

/// Mint a single-use, 60-second signed-token WP-Admin SSO login link.
/// Only the SHA-256 hash of the token is written to disk; the mu-plugin deletes
/// both the token state file and itself immediately upon redemption or expiry.
pub async fn create_sso_login(domain: &str, ssl_enabled: bool) -> Result<serde_json::Value, String> {
    let path = site_path(domain)?;
    let mu_dir = format!("{path}/wp-content/mu-plugins");
    std::fs::create_dir_all(&mu_dir).map_err(|e| format!("Failed creating mu-plugins dir: {e}"))?;

    let token = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let token_hash = hex::encode(Sha256::digest(token.as_bytes()));
    let expires_at = chrono::Utc::now().timestamp() + 60;

    // Resolve first administrator login if available (fallback to first admin user at runtime).
    let admin_login = wp_at_root(
        &path,
        &["user", "list", "--role=administrator", "--field=user_login"],
        true,
    )
    .await
    .ok()
    .and_then(|s| s.lines().next().map(|l| l.trim().to_string()))
    .unwrap_or_default();

    let state_path = format!("{path}/wp-content/.dp-sso-state.json");
    let state_json = serde_json::json!({
        "token_hash": token_hash,
        "user_login": admin_login,
        "expires_at": expires_at,
    });
    std::fs::write(&state_path, state_json.to_string())
        .map_err(|e| format!("Failed writing SSO state: {e}"))?;

    let mu_plugin_path = format!("{mu_dir}/dockpanel-sso-login.php");
    let mu_plugin_php = r#"<?php
/**
 * DockPanel Single-Use WP-Admin SSO Loader (auto-deletes on use or expiry).
 */
if (!defined('ABSPATH')) { exit; }

add_action('init', function () {
    $stateFile = WP_CONTENT_DIR . '/.dp-sso-state.json';
    if (!is_file($stateFile)) {
        @unlink(__FILE__);
        return;
    }
    $raw = @file_get_contents($stateFile);
    $state = is_string($raw) ? json_decode($raw, true) : null;
    if (!is_array($state) || time() > (int)($state['expires_at'] ?? 0)) {
        @unlink($stateFile);
        @unlink(__FILE__);
        return;
    }
    if (empty($_GET['dp_sso']) || !is_string($_GET['dp_sso'])) {
        return;
    }
    $provided = hash('sha256', $_GET['dp_sso']);
    $expected = (string)($state['token_hash'] ?? '');
    if ($expected === '' || !hash_equals($expected, $provided)) {
        return;
    }
    // Single-use: remove state and loader immediately before logging in.
    @unlink($stateFile);
    @unlink(__FILE__);

    $login = trim((string)($state['user_login'] ?? ''));
    $user = $login !== '' ? get_user_by('login', $login) : false;
    if (!$user) {
        $admins = get_users(['role' => 'administrator', 'number' => 1, 'orderby' => 'ID', 'order' => 'ASC']);
        $user = !empty($admins) ? $admins[0] : false;
    }
    if (!$user) {
        return;
    }
    wp_set_current_user($user->ID, $user->user_login);
    wp_set_auth_cookie($user->ID, false, is_ssl());
    do_action('wp_login', $user->user_login, $user);
    wp_safe_redirect(admin_url());
    exit;
}, 1);
"#;
    std::fs::write(&mu_plugin_path, mu_plugin_php)
        .map_err(|e| format!("Failed writing SSO mu-plugin: {e}"))?;

    // Ensure PHP-FPM tenant user can read & unlink both files.
    let _ = safe_command("chown")
        .args(["www-data:www-data", &mu_dir, &mu_plugin_path, &state_path])
        .output()
        .await;
    let _ = safe_command("chmod")
        .args(["600", &state_path])
        .output()
        .await;

    let scheme = if ssl_enabled { "https" } else { "http" };
    let login_url = format!("{scheme}://{domain}/?dp_sso={token}");
    Ok(serde_json::json!({
        "ok": true,
        "login_url": login_url,
        "expires_in": 60,
    }))
}

/// Read the tail of `wp-content/debug.log` (up to `max_lines`, capped at 128 KB).
pub fn read_debug_log(domain: &str, max_lines: usize) -> Result<serde_json::Value, String> {
    let path = site_path(domain)?;
    let log_path = format!("{path}/wp-content/debug.log");
    let p = std::path::Path::new(&log_path);
    if !p.is_file() {
        return Ok(serde_json::json!({
            "exists": false,
            "size_bytes": 0,
            "content": "",
            "path": log_path,
        }));
    }
    let meta = std::fs::metadata(p).map_err(|e| format!("Failed reading debug.log metadata: {e}"))?;
    let size_bytes = meta.len();
    let max_bytes: u64 = 128 * 1024;
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(p).map_err(|e| format!("Failed opening debug.log: {e}"))?;
    if size_bytes > max_bytes {
        let _ = file.seek(SeekFrom::Start(size_bytes - max_bytes));
    }
    let mut buf = Vec::new();
    let _ = file.read_to_end(&mut buf);
    let raw = String::from_utf8_lossy(&buf);
    let limit = max_lines.clamp(20, 500);
    let lines: Vec<&str> = raw.lines().collect();
    let tail = if lines.len() > limit {
        lines[lines.len() - limit..].join("\n")
    } else {
        lines.join("\n")
    };
    Ok(serde_json::json!({
        "exists": true,
        "size_bytes": size_bytes,
        "content": tail,
        "path": log_path,
    }))
}

/// Truncate/clear `wp-content/debug.log`.
pub fn clear_debug_log(domain: &str) -> Result<serde_json::Value, String> {
    let path = site_path(domain)?;
    let log_path = format!("{path}/wp-content/debug.log");
    if std::path::Path::new(&log_path).is_file() {
        std::fs::write(&log_path, "")
            .map_err(|e| format!("Failed clearing debug.log: {e}"))?;
    }
    Ok(serde_json::json!({ "ok": true, "message": "debug.log cleared" }))
}

/// Flush WordPress object cache, expired transients, and `wp-content/cache`.
pub async fn clear_cache(domain: &str) -> Result<serde_json::Value, String> {
    let path = site_path(domain)?;
    let cache_ok = wp_at_root(&path, &["cache", "flush"], true).await.is_ok();
    let transient_ok = wp_at_root(&path, &["transient", "delete", "--expired"], true)
        .await
        .is_ok();
    let cache_dir = std::path::Path::new(&path).join("wp-content").join("cache");
    if cache_dir.is_dir() {
        let _ = std::fs::remove_dir_all(&cache_dir);
    }
    Ok(serde_json::json!({
        "ok": true,
        "cache_flushed": cache_ok,
        "transients_cleared": transient_ok,
        "message": "Cache cleared successfully",
    }))
}

/// Run `wp db optimize` through the shared wp-cli choke point.
pub async fn optimize_db(domain: &str) -> Result<serde_json::Value, String> {
    let path = site_path(domain)?;
    let out = wp_output_at_root(&path, &["db", "optimize"], true, 600)
        .await
        .map_err(|(_, e)| format!("Failed to run db optimize: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    Ok(serde_json::json!({
        "ok": out.status.success(),
        "message": if out.status.success() {
            "Database optimized successfully"
        } else {
            "Optimization completed with warnings"
        },
        "details": stdout,
    }))
}

/// Run `wp search-replace` at an explicit WordPress filesystem root through the shared wp-cli choke point.
pub async fn search_replace_at_root(
    wp_root: &str,
    search: &str,
    replace: &str,
    dry_run: bool,
) -> Result<serde_json::Value, (bool, String)> {
    if search.trim().is_empty() {
        return Err((false, "Search string cannot be empty".to_string()));
    }
    if search.starts_with('-') || replace.starts_with('-') {
        return Err((
            false,
            "Search and replace values cannot start with '-'".to_string(),
        ));
    }
    let mut args = vec!["search-replace", "--report-changed-only"];
    if dry_run {
        args.push("--dry-run");
    }
    args.push("--");
    args.push(search);
    args.push(replace);

    let out = wp_output_at_root(wp_root, &args, true, 120)
        .await
        .map_err(|(timed_out, e)| {
            if timed_out {
                (true, "Search & replace timed out".to_string())
            } else {
                (false, format!("Failed to run search-replace: {e}"))
            }
        })?;

    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    Ok(serde_json::json!({
        "ok": out.status.success(),
        "dry_run": dry_run,
        "output": stdout,
        "stderr": if stderr.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::Value::String(stderr)
        },
        "message": if dry_run {
            "Dry run complete — no changes made"
        } else {
            "Search & replace completed"
        },
    }))
}

/// Run `wp search-replace` through the shared wp-cli choke point.
/// Returns `Err((true, msg))` on 120s timeout and `Err((false, msg))` on failure.
pub async fn search_replace(
    domain: &str,
    search: &str,
    replace: &str,
    dry_run: bool,
) -> Result<serde_json::Value, (bool, String)> {
    let path = site_path(domain).map_err(|e| (false, e))?;
    search_replace_at_root(&path, search, replace, dry_run).await
}

/// Reset the first WordPress administrator user's password via the shared wp-cli choke point.
/// Returns `Err((true, msg))` when no administrator user exists (HTTP 404)
/// and `Err((false, msg))` on execution failure (HTTP 500).
pub async fn reset_admin_password(
    domain: &str,
    new_password: &str,
) -> Result<serde_json::Value, (bool, String)> {
    let path = site_path(domain).map_err(|e| (false, e))?;
    let get_admin = wp_output_at_root(
        &path,
        &[
            "user",
            "list",
            "--role=administrator",
            "--fields=user_login",
            "--format=csv",
            "--limit=1",
        ],
        true,
        600,
    )
    .await
    .map_err(|(_, e)| (false, format!("Could not list users: {e}")))?;

    let output_str = String::from_utf8_lossy(&get_admin.stdout);
    let admin_login = output_str
        .lines()
        .nth(1)
        .unwrap_or("")
        .trim()
        .to_string();

    if admin_login.is_empty() {
        return Err((
            true,
            "No administrator user found on this WordPress site".to_string(),
        ));
    }

    let user_pass_arg = format!("--user_pass={new_password}");
    wp_at_root(&path, &["user", "update", &admin_login, &user_pass_arg], true)
        .await
        .map_err(|e| (false, format!("Failed to reset password: {e}")))?;

    Ok(serde_json::json!({
        "ok": true,
        "admin_login": admin_login,
        "message": format!("Password reset successfully for user '{admin_login}'"),
    }))
}

/// Check whether root's crontab contains a line-anchored `# wp-auto-update-{domain}` entry.
pub async fn has_auto_update_cron(domain: &str) -> bool {
    let Ok(crontab) = crate::services::crontab::read_crontab().await else {
        return false;
    };
    let marker = auto_update_marker(domain);
    crontab.lines().any(|l| line_marked_for(l, &marker))
}

/// Migrate a line-anchored `# wp-auto-update-{old_domain}` crontab entry to `new_domain`.
/// Returns `Ok(Some(previous_crontab))` if an entry was updated, `Ok(None)` if none existed.
pub async fn migrate_auto_update_cron(
    old_domain: &str,
    new_domain: &str,
    move_directory: bool,
) -> Result<Option<String>, String> {
    let current = crate::services::crontab::read_crontab().await?;
    let old_marker = auto_update_marker(old_domain);
    let new_marker = auto_update_marker(new_domain);

    if !current.lines().any(|l| line_marked_for(l, &old_marker)) {
        return Ok(None);
    }

    let old_public_arg = format!("--path=/var/www/{old_domain}/public");
    let new_public_arg = format!("--path=/var/www/{new_domain}/public");
    let old_root_arg = format!("--path=/var/www/{old_domain}");
    let new_root_arg = format!("--path=/var/www/{new_domain}");

    let updated_lines: Vec<String> = current
        .lines()
        .map(|line| {
            if line_marked_for(line, &old_marker) {
                let trimmed = line.trim_end();
                let prefix = trimmed.strip_suffix(&old_marker).unwrap_or(trimmed);
                let replaced = if move_directory {
                    prefix
                        .replace(&old_public_arg, &new_public_arg)
                        .replace(&old_root_arg, &new_root_arg)
                } else {
                    prefix.to_string()
                };
                format!("{replaced}{new_marker}")
            } else {
                line.to_string()
            }
        })
        .collect();

    let mut new_crontab = updated_lines.join("\n");
    if !new_crontab.is_empty() && !new_crontab.ends_with('\n') {
        new_crontab.push('\n');
    }
    crate::services::crontab::write_crontab(&new_crontab).await?;
    Ok(Some(current))
}

/// Restore root's crontab from a saved snapshot.
pub async fn restore_auto_update_crontab(previous: &str) -> Result<(), String> {
    crate::services::crontab::write_crontab(previous).await
}

/// Locate `wp-config.php` under `site_dir/public` or `site_dir`.
pub fn wp_config_path_in_dir(site_dir: &str) -> Option<std::path::PathBuf> {
    let public_cfg = std::path::Path::new(site_dir)
        .join("public")
        .join("wp-config.php");
    if public_cfg.is_file() {
        return Some(public_cfg);
    }
    let root_cfg = std::path::Path::new(site_dir).join("wp-config.php");
    if root_cfg.is_file() {
        return Some(root_cfg);
    }
    None
}

/// Locate `.env` under `site_dir/public` or `site_dir`.
pub fn env_path_in_dir(site_dir: &str) -> Option<std::path::PathBuf> {
    let public_env = std::path::Path::new(site_dir).join("public").join(".env");
    if public_env.is_file() {
        return Some(public_env);
    }
    let root_env = std::path::Path::new(site_dir).join(".env");
    if root_env.is_file() {
        return Some(root_env);
    }
    None
}

/// Detect whether `site_dir` holds a WordPress Multisite configuration.
pub fn is_multisite_in_dir(site_dir: &str) -> bool {
    let Some(cfg_path) = wp_config_path_in_dir(site_dir) else {
        return false;
    };
    let Ok(content) = std::fs::read_to_string(cfg_path) else {
        return false;
    };
    let lower = content.to_ascii_lowercase();
    lower.contains("domain_current_site")
        || (lower.contains("multisite") && lower.contains("true"))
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

fn rewrite_wp_config_for_rename(
    content: &str,
    old_domain: &str,
    new_domain: &str,
) -> Option<String> {
    let line_ending = if content.contains("\r\n") { "\r\n" } else { "\n" };
    let has_trailing_newline = content.ends_with('\n');
    let mut changed = false;
    let mut out_lines = Vec::new();

    for line in content.lines() {
        let lower = line.to_ascii_lowercase();
        let is_target_define = lower.contains("define")
            && (lower.contains("'wp_home'")
                || lower.contains("\"wp_home\"")
                || lower.contains("'wp_siteurl'")
                || lower.contains("\"wp_siteurl\"")
                || lower.contains("'domain_current_site'")
                || lower.contains("\"domain_current_site\""));
        if is_target_define {
            let rewritten = replace_domain_host_in_text(line, old_domain, new_domain);
            if rewritten != line {
                changed = true;
            }
            out_lines.push(rewritten);
        } else {
            out_lines.push(line.to_string());
        }
    }

    if !changed {
        return None;
    }
    let mut out = out_lines.join(line_ending);
    if has_trailing_newline && !out.ends_with('\n') {
        out.push_str(line_ending);
    }
    Some(out)
}

fn rewrite_env_for_rename(
    content: &str,
    old_domain: &str,
    new_domain: &str,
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
    let old_dir = format!("/var/www/{old_domain}");
    let new_dir = format!("/var/www/{new_domain}");

    let mut changed = false;
    let mut out_lines = Vec::new();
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
        } else if move_directory && key_clean == "db_database" && raw_val.contains(&old_dir) {
            let rewritten = raw_val.replace(&old_dir, &new_dir);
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
    let mut out = out_lines.join(line_ending);
    if has_trailing_newline && !out.ends_with('\n') {
        out.push_str(line_ending);
    }
    Some(out)
}

/// Outcome returned by [`rewrite_urls_for_rename`], including snapshots of modified files.
pub struct UrlRewriteOutcome {
    pub steps: Vec<(String, String, String)>,
    pub warnings: Vec<String>,
    pub saved_files: Vec<(std::path::PathBuf, Vec<u8>)>,
}

/// Update WordPress constants/DB URLs and `.env` URLs after a domain rename.
pub async fn rewrite_urls_for_rename(
    site_dir: &str,
    _content_domain: &str,
    old_domain: &str,
    new_domain: &str,
    move_directory: bool,
) -> UrlRewriteOutcome {
    let mut steps = Vec::new();
    let mut warnings = Vec::new();
    let mut saved_files = Vec::new();

    if let Some(wp_cfg_path) = wp_config_path_in_dir(site_dir) {
        let wp_root = {
            let cfg_dir = wp_cfg_path
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| std::path::PathBuf::from(site_dir));
            let public_dir = std::path::Path::new(site_dir).join("public");
            if !cfg_dir.join("wp-includes").is_dir() && public_dir.join("wp-includes").is_dir() {
                public_dir.to_string_lossy().to_string()
            } else {
                cfg_dir.to_string_lossy().to_string()
            }
        };
        match std::fs::read(&wp_cfg_path) {
            Ok(prev_bytes) => {
                let prev_text = String::from_utf8_lossy(&prev_bytes);
                if let Some(updated) =
                    rewrite_wp_config_for_rename(&prev_text, old_domain, new_domain)
                {
                    if let Err(e) = std::fs::write(&wp_cfg_path, updated.as_bytes()) {
                        let w = format!("Could not update wp-config.php URLs: {e}");
                        warnings.push(w.clone());
                        steps.push(("rewrite_wp_config".into(), "warn".into(), w));
                    } else {
                        saved_files.push((wp_cfg_path, prev_bytes));
                        steps.push((
                            "rewrite_wp_config".into(),
                            "done".into(),
                            "Updated wp-config.php domain constants".into(),
                        ));
                    }
                }
            }
            Err(e) => {
                let w = format!("Could not read wp-config.php: {e}");
                warnings.push(w.clone());
                steps.push(("rewrite_wp_config".into(), "warn".into(), w));
            }
        }

        match search_replace_at_root(&wp_root, old_domain, new_domain, false).await {
            Ok(res) if res.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) => {
                steps.push((
                    "rewrite_wp_db".into(),
                    "done".into(),
                    format!("Ran wp search-replace {old_domain} -> {new_domain}"),
                ));
            }
            Ok(res) => {
                let msg = res
                    .get("stderr")
                    .and_then(|v| v.as_str())
                    .unwrap_or("wp search-replace reported non-zero exit");
                let w = format!("WordPress DB URL search-replace warning: {msg}");
                warnings.push(w.clone());
                steps.push(("rewrite_wp_db".into(), "warn".into(), w));
            }
            Err((_, e)) => {
                let w = format!("WordPress DB URL search-replace skipped: {e}");
                warnings.push(w.clone());
                steps.push(("rewrite_wp_db".into(), "warn".into(), w));
            }
        }
    }

    if let Some(env_path) = env_path_in_dir(site_dir) {
        match std::fs::read(&env_path) {
            Ok(prev_bytes) => {
                let prev_text = String::from_utf8_lossy(&prev_bytes);
                if let Some(updated) =
                    rewrite_env_for_rename(&prev_text, old_domain, new_domain, move_directory)
                {
                    if let Err(e) = std::fs::write(&env_path, updated.as_bytes()) {
                        let w = format!("Could not update .env URLs: {e}");
                        warnings.push(w.clone());
                        steps.push(("rewrite_env".into(), "warn".into(), w));
                    } else {
                        saved_files.push((env_path, prev_bytes));
                        steps.push((
                            "rewrite_env".into(),
                            "done".into(),
                            "Updated .env URLs".into(),
                        ));
                    }
                } else {
                    steps.push((
                        "rewrite_env".into(),
                        "skipped".into(),
                        "No .env URL entries matched old domain".into(),
                    ));
                }
            }
            Err(e) => {
                let w = format!("Could not read .env: {e}");
                warnings.push(w.clone());
                steps.push(("rewrite_env".into(), "warn".into(), w));
            }
        }
    }

    UrlRewriteOutcome {
        steps,
        warnings,
        saved_files,
    }
}

#[cfg(test)]
mod canonical_url_tests {
    use super::{
        auto_update_marker, https_promotion_target, line_marked_for,
        parse_auto_update_policy_from_crontab, render_auto_update_cron_line, AutoUpdatePolicy,
    };

    #[test]
    fn promotes_this_vhost_own_plain_http_url() {
        assert_eq!(
            https_promotion_target("http://example.com", "example.com").as_deref(),
            Some("https://example.com")
        );
    }

    #[test]
    fn tolerates_a_trailing_slash_and_odd_casing() {
        // wp-cli prints what is stored, and what is stored has been through
        // however many admin screens and migrations.
        assert!(https_promotion_target("http://example.com/", "example.com").is_some());
        assert!(https_promotion_target("  http://example.com  ", "example.com").is_some());
        assert!(https_promotion_target("HTTP://EXAMPLE.COM", "example.com").is_some());
    }

    #[test]
    fn leaves_an_already_secure_url_alone() {
        assert_eq!(https_promotion_target("https://example.com", "example.com"), None);
    }

    #[test]
    fn never_repoints_a_url_the_operator_chose() {
        // Each of these is a working configuration somebody set on purpose.
        // Rewriting any of them would move a live site to an address the
        // operator never picked — a worse bug than the one being fixed.
        for stored in [
            "http://other-domain.com",       // headless / separate front end
            "http://example.com/blog",       // WordPress in a subdirectory
            "http://www.example.com",        // canonical host is the www one
            "http://sub.example.com",        // a different vhost entirely
            "",                              // nothing stored
        ] {
            assert_eq!(
                https_promotion_target(stored, "example.com"),
                None,
                "must not promote {stored:?}"
            );
        }
    }

    #[test]
    fn a_suffix_lookalike_is_not_this_domain() {
        // The comparison is whole-string, so a domain that merely starts with
        // ours cannot borrow the promotion.
        assert_eq!(
            https_promotion_target("http://example.com.attacker.net", "example.com"),
            None
        );
    }

    /// The prefix-collision that let one site strip another's security updates.
    /// `example.com` and `example.community` are separately registerable, and
    /// the marker sits at the END of the cron line, so the old `contains` test
    /// matched the longer domain's line from the shorter domain's marker.
    #[test]
    fn a_prefix_domain_cannot_match_a_longer_domains_cron_line() {
        let victim = format!(
            "0 3 * * * wp core update --path=/var/www/example.community/public {}",
            auto_update_marker("example.community")
        );
        assert!(line_marked_for(&victim, &auto_update_marker("example.community")));
        assert!(!line_marked_for(&victim, &auto_update_marker("example.com")));
        // The other direction is safe too: a longer marker cannot match a
        // shorter domain's line.
        let short = format!(
            "0 3 * * * wp core update --path=/var/www/a.co/public {}",
            auto_update_marker("a.co")
        );
        assert!(!line_marked_for(&short, &auto_update_marker("a.com")));
    }

    #[test]
    fn trailing_whitespace_does_not_hide_the_marker() {
        let line = format!("0 3 * * * wp core update {}   ", auto_update_marker("a.com"));
        assert!(line_marked_for(&line, &auto_update_marker("a.com")));
    }

    #[test]
    fn auto_update_cron_roundtrip_and_domain_boundary() {
        let minor_plugins = AutoUpdatePolicy {
            core: "minor".to_string(),
            plugins: true,
            themes: false,
        };
        assert!(minor_plugins.is_enabled());
        let line1 = render_auto_update_cron_line(
            "example.com",
            "/var/www/example.com/public",
            &minor_plugins,
        )
        .expect("minor + plugins must render cron line");
        assert!(line1.contains("core update --minor"));
        assert!(line1.contains("plugin update --all"));
        assert!(!line1.contains("theme update --all"));
        assert!(line1.ends_with(&auto_update_marker("example.com")));
        assert_eq!(
            parse_auto_update_policy_from_crontab(&line1, "example.com"),
            minor_plugins
        );

        let all_core = AutoUpdatePolicy {
            core: "all".to_string(),
            plugins: false,
            themes: false,
        };
        assert!(all_core.is_enabled());
        let line2 = render_auto_update_cron_line(
            "example.com",
            "/var/www/example.com/public",
            &all_core,
        )
        .expect("all + none must render cron line");
        assert!(line2.contains("core update --skip-plugins"));
        assert!(!line2.contains("--minor"));
        assert!(!line2.contains("plugin update --all"));
        assert!(!line2.contains("theme update --all"));
        assert_eq!(
            parse_auto_update_policy_from_crontab(&line2, "example.com"),
            all_core
        );

        let themes_only = AutoUpdatePolicy {
            core: "disabled".to_string(),
            plugins: false,
            themes: true,
        };
        assert!(themes_only.is_enabled());
        let line3 = render_auto_update_cron_line(
            "example.com",
            "/var/www/example.com/public",
            &themes_only,
        )
        .expect("disabled + themes must render cron line");
        assert!(!line3.contains("core update"));
        assert!(!line3.contains("plugin update --all"));
        assert!(line3.contains("theme update --all"));
        assert_eq!(
            parse_auto_update_policy_from_crontab(&line3, "example.com"),
            themes_only
        );

        let all_disabled = AutoUpdatePolicy {
            core: "disabled".to_string(),
            plugins: false,
            themes: false,
        };
        assert!(!all_disabled.is_enabled());
        assert_eq!(
            render_auto_update_cron_line(
                "example.com",
                "/var/www/example.com/public",
                &all_disabled,
            ),
            None
        );

        // Domain boundary: example.com must NOT match # wp-auto-update-example.community
        let community_line = render_auto_update_cron_line(
            "example.community",
            "/var/www/example.community/public",
            &minor_plugins,
        )
        .expect("community policy must render");
        assert_eq!(
            parse_auto_update_policy_from_crontab(&community_line, "example.com"),
            all_disabled
        );
        assert_eq!(
            parse_auto_update_policy_from_crontab(&community_line, "example.community"),
            minor_plugins
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{
        batch_list_sites, batch_list_sites_in_root, parse_wp_config_constants, parse_wp_version_php,
    };

    #[test]
    fn parse_wp_config_constants_handles_static_and_skips_dynamic() {
        let cfg = r#"<?php
// define( 'DB_NAME', 'commented_out' );
/* define( 'WP_DEBUG', true ); */
define( 'DB_NAME', 'prod_wp' );
define( "DB_USER", "wp_user" );
define('DB_HOST', '127.0.0.1:3307');
define( 'DB_PASSWORD', getenv('WP_DB_PASS') );
define( 'WP_DEBUG', false );
define(
    'WP_DEBUG_LOG',
    true
);
define( 'WP_DEBUG_DISPLAY', getenv('WP_DEBUG_DISPLAY') );
define( 'DISABLE_WP_CRON', 1 );
define( 'DISALLOW_FILE_EDIT', TRUE );
$table_prefix  =  "dp_" ;
"#;
        let parsed = parse_wp_config_constants(cfg);
        assert_eq!(parsed.db_name.as_deref(), Some("prod_wp"));
        assert_eq!(parsed.db_user.as_deref(), Some("wp_user"));
        assert_eq!(parsed.db_host.as_deref(), Some("127.0.0.1:3307"));
        assert_eq!(parsed.db_password, None);
        assert!(parsed.dynamic_keys.contains("DB_PASSWORD"));
        assert_eq!(parsed.table_prefix.as_deref(), Some("dp_"));
        assert_eq!(parsed.wp_debug, Some(false));
        assert_eq!(parsed.wp_debug_log, Some(true));
        assert_eq!(parsed.wp_debug_display, None);
        assert!(parsed.dynamic_keys.contains("WP_DEBUG_DISPLAY"));
        assert_eq!(parsed.disable_wp_cron, Some(true));
        assert_eq!(parsed.disallow_file_edit, Some(true));

        let dyn_prefix = "<?php\n$table_prefix = getenv('PREFIX');\n";
        let dyn_parsed = parse_wp_config_constants(dyn_prefix);
        assert_eq!(dyn_parsed.table_prefix, None);
        assert!(dyn_parsed.dynamic_keys.contains("table_prefix"));
    }

    #[test]
    fn parse_wp_version_php_extracts_version() {
        let content = r#"<?php
/**
 * The WordPress version string.
 * $wp_version = '0.0.0';
 */
// $wp_version = '1.0.0';
$wp_version = '6.8.1';
$wp_db_version = 58975;
"#;
        assert_eq!(parse_wp_version_php(content).as_deref(), Some("6.8.1"));
        assert_eq!(
            parse_wp_version_php("<?php\n$wp_version  =  \"6.7.2-RC1\" ;\n").as_deref(),
            Some("6.7.2-RC1")
        );
        assert_eq!(parse_wp_version_php("<?php\n$wp_version = $dyn;\n"), None);
    }

    #[tokio::test]
    async fn batch_list_sites_rejects_traversal_domains() {
        let bad_domains = vec![
            "".to_string(),
            "..".to_string(),
            "../etc/passwd".to_string(),
            "foo/bar.com".to_string(),
            "foo\\bar.com".to_string(),
            "bad\0.com".to_string(),
            "bad domain.com".to_string(),
            "-bad.com".to_string(),
        ];
        assert!(batch_list_sites(&bad_domains).await.is_empty());

        let tmp = std::env::temp_dir().join(format!(
            "dockpanel_wp_batch_test_{}",
            uuid::Uuid::new_v4().simple()
        ));
        let site_pub = tmp.join("good.example.com").join("public");
        std::fs::create_dir_all(site_pub.join("wp-includes")).unwrap();
        std::fs::write(tmp.join("good.example.com").join("wp-config.php"), "<?php\n").unwrap();
        std::fs::write(
            site_pub.join("wp-includes").join("version.php"),
            "<?php\n$wp_version = '6.7.1';\n",
        )
        .unwrap();

        let mut mixed = bad_domains;
        mixed.push("good.example.com".to_string());
        let rows = batch_list_sites_in_root(
            tmp.to_str().unwrap(),
            &mixed,
            Some("6.8.1"),
        );
        let _ = std::fs::remove_dir_all(&tmp);

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["domain"], "good.example.com");
        assert_eq!(rows[0]["installed"], true);
        assert_eq!(rows[0]["version"], "6.7.1");
        assert_eq!(rows[0]["update_available"], "6.8.1");
    }
}

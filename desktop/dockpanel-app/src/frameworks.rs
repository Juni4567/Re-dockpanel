use crate::{downloads, state};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

fn dockpanel_bin_dir() -> Result<PathBuf, String> {
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .ok_or_else(|| "Could not determine LOCALAPPDATA or USERPROFILE".to_string())?;
    let dir = base.join("DockPanel").join("bin");
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create {}: {}", dir.display(), e))?;
    Ok(dir)
}

/// Locates an installed Composer phar or executable without creating directories or spawning processes.
pub fn find_composer_binary() -> Option<PathBuf> {
    if let Some(php_dir) = state::dockpanel_php_dir() {
        let phar = php_dir.join("composer.phar");
        if phar.is_file() {
            return Some(phar);
        }
    }
    if let Some(base) = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
    {
        let phar = base.join("DockPanel").join("bin").join("composer.phar");
        if phar.is_file() {
            return Some(phar);
        }
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        let candidates: &[&str] = if cfg!(windows) {
            &["composer.bat", "composer.exe", "composer.phar", "composer"]
        } else {
            &["composer", "composer.phar"]
        };
        for dir in std::env::split_paths(&path_var) {
            for name in candidates {
                let cand = dir.join(name);
                if cand.is_file() {
                    return Some(cand);
                }
            }
        }
    }
    None
}

/// Strictly validate a requested PHP major.minor version string (e.g. "8.3").
/// Accepts `major.minor` where `7 <= major <= 99`, `0 <= minor <= 99`, digits only,
/// and no multi-digit leading zeros (e.g. `08.1` or `8.04`).
pub fn validate_php_version(version: &str) -> Result<String, String> {
    let clean = version.trim();
    let invalid = || {
        Err(format!(
            "Unsupported PHP version '{}'. Expected major.minor (7.0 through 99.99).",
            clean
        ))
    };
    let Some((maj_str, min_str)) = clean.split_once('.') else {
        return invalid();
    };
    let is_canonical_digits = |s: &str| -> bool {
        !s.is_empty()
            && s.bytes().all(|b| b.is_ascii_digit())
            && (s.len() == 1 || !s.starts_with('0'))
    };
    if !is_canonical_digits(maj_str) || !is_canonical_digits(min_str) {
        return invalid();
    }
    let Ok(major) = maj_str.parse::<u8>() else {
        return invalid();
    };
    let Ok(minor) = min_str.parse::<u8>() else {
        return invalid();
    };
    if (7..=99).contains(&major) && minor <= 99 {
        Ok(clean.to_string())
    } else {
        invalid()
    }
}

/// Downloads and extracts the requested PHP `major.minor` version directly into `target_dir`
/// without short-circuiting on existing installations.
pub async fn install_php_version_to_dir<F>(
    version: &str,
    target_dir: &Path,
    mut on_progress: F,
) -> Result<PathBuf, String>
where
    F: FnMut(&str, &str, &str, Option<u8>),
{
    let clean_ver = validate_php_version(version)?;
    let preflight_base = target_dir.parent().unwrap_or(target_dir);
    fs::create_dir_all(preflight_base)
        .map_err(|e| format!("Failed to create {}: {}", preflight_base.display(), e))?;
    crate::cleanup::preflight_disk_space(
        preflight_base,
        200 * 1024 * 1024,
        &format!("PHP {} installation", clean_ver),
    )?;

    on_progress(
        "php",
        &format!("Downloading & installing PHP {} x64 runtime...", clean_ver),
        "in_progress",
        Some(20),
    );

    const PS_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
$ver = $env:DP_PHP_VER
$dest = $env:DP_PHP_DEST
$zipPath = Join-Path $env:TEMP "dockpanel_php_$ver.zip"

$downloadUrl = $null
try {
    $releases = Invoke-RestMethod -Uri 'https://windows.php.net/downloads/releases/releases.json' -TimeoutSec 20
    $entry = $releases.$ver
    if ($entry) {
        $buildProp = $entry.PSObject.Properties | Where-Object { $_.Name -match '^(nts|ts)-vs\d+-x64$' } | Sort-Object Name | Select-Object -First 1
        if ($buildProp -and $buildProp.Value.zip.path) {
            $downloadUrl = 'https://windows.php.net/downloads/releases/' + $buildProp.Value.zip.path
        }
    }
} catch {}

if (-not $downloadUrl) {
    $archHtml = (Invoke-WebRequest -Uri 'https://windows.php.net/downloads/releases/archives/' -TimeoutSec 20 -UseBasicParsing).Content
    $escapedVer = [regex]::Escape($ver)
    $matches = [regex]::Matches($archHtml, "php-$escapedVer\.\d+(?:-nts)?-Win32-v[sc]\d+-x64\.zip") | ForEach-Object { $_.Value } | Sort-Object -Descending -Unique
    $picked = $matches | Select-Object -First 1
    if ($picked) {
        $downloadUrl = 'https://windows.php.net/downloads/releases/archives/' + $picked
    }
}

if (-not $downloadUrl) {
    throw "Could not find an official Windows x64 release package for PHP $ver on windows.php.net."
}

try {
    Invoke-WebRequest -Uri $downloadUrl -OutFile $zipPath -TimeoutSec 180 -UseBasicParsing
    New-Item -ItemType Directory -Force -Path $dest | Out-Null
    Expand-Archive -LiteralPath $zipPath -DestinationPath $dest -Force
} finally {
    Remove-Item -Force -LiteralPath $zipPath -ErrorAction SilentlyContinue
}

$devIni = Join-Path $dest 'php.ini-development'
$targetIni = Join-Path $dest 'php.ini'
if ((Test-Path -LiteralPath $devIni) -and -not (Test-Path -LiteralPath $targetIni)) {
    $ini = Get-Content -Raw -LiteralPath $devIni
    $ini = $ini -replace ';extension_dir = "ext"', 'extension_dir = "ext"'
    foreach ($ext in @('curl','fileinfo','gd','mbstring','mysqli','openssl','pdo_mysql','pdo_sqlite','sqlite3','zip')) {
        $ini = $ini -replace ";extension=$ext", "extension=$ext"
    }
    Set-Content -LiteralPath $targetIni -Value $ini -Encoding ASCII
}

$phpExe = Join-Path $dest 'php.exe'
if (-not (Test-Path -LiteralPath $phpExe)) {
    throw "php.exe was not found after extraction in $dest"
}
Write-Output $phpExe
"#;

    let env_ver = clean_ver.clone();
    let env_dest = target_dir.to_path_buf();
    let out = tokio::task::spawn_blocking(move || {
        let mut cmd = std::process::Command::new("powershell.exe");
        cmd.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", PS_SCRIPT])
            .env("DP_PHP_VER", &env_ver)
            .env("DP_PHP_DEST", &env_dest);
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd.output()
    })
    .await
    .map_err(|e| format!("PHP install task failed: {}", e))?
    .map_err(|e| format!("Failed to launch PowerShell for PHP install: {}", e))?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        return Err(if !stderr.is_empty() { stderr } else { stdout });
    }

    let exe_path = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    if !exe_path.is_file() {
        return Err(format!("Installed PHP binary not found at {}", exe_path.display()));
    }
    let _ = slim_php_installation(target_dir);
    on_progress(
        "php",
        &format!("PHP {} installed ({})", clean_ver, exe_path.display()),
        "done",
        Some(100),
    );
    Ok(exe_path)
}

/// Ensures the requested PHP major.minor version (e.g. "8.3") is installed locally,
/// downloading it from windows.php.net if missing.
pub async fn ensure_php_version_installed<F>(version: &str, mut on_progress: F) -> Result<PathBuf, String>
where
    F: FnMut(&str, &str, &str, Option<u8>),
{
    let clean_ver = validate_php_version(version)?;
    if let Some(existing) = state::find_php_binary_exact(&clean_ver) {
        on_progress(
            "php",
            &format!("PHP {} runtime ready ({})", clean_ver, existing.display()),
            "done",
            Some(100),
        );
        return Ok(existing);
    }

    let base_dir = state::dockpanel_php_dir()
        .ok_or_else(|| "Could not determine USERPROFILE directory for PHP runtime".to_string())?;
    let target_dir = base_dir.join(format!("php{}", clean_ver));
    let exe_path = install_php_version_to_dir(&clean_ver, &target_dir, on_progress).await?;
    state::invalidate_php_binary_cache();
    Ok(exe_path)
}

/// Removes developer-only static libraries, headers, and debug symbols from an extracted PHP
/// runtime directory (keeps `php.exe`, `php-cgi.exe`, `ext/`, `php.ini`, DLLs, and `license.txt`).
pub fn slim_php_installation(php_dir: &Path) -> u64 {
    if !php_dir.is_dir() {
        return 0;
    }
    let mut freed = 0u64;
    for dir_name in ["dev", "lib", "extras"] {
        let p = php_dir.join(dir_name);
        if p.is_dir() {
            freed = freed.saturating_add(crate::mariadb::dir_size_bytes(&p));
            let _ = fs::remove_dir_all(&p);
        }
    }
    if let Ok(rd) = fs::read_dir(php_dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if !p.is_file() {
                continue;
            }
            let lower = entry.file_name().to_string_lossy().to_ascii_lowercase();
            let remove = lower.ends_with(".pdb")
                || (lower.starts_with("php") && lower.ends_with("embed.lib"))
                || lower == "snapshot.txt"
                || lower == "news.txt";
            if remove {
                let len = entry.metadata().map(|m| m.len()).unwrap_or(0);
                if fs::remove_file(&p).is_ok() {
                    freed = freed.saturating_add(len);
                }
            }
        }
    }
    freed
}

/// Safely uninstalls an unused DockPanel-managed PHP runtime version from `php_base_dir`.
/// Refuses deletion (HTTP 409) if the version is set as default or assigned to any site.
pub fn uninstall_php_version_in_dir(
    state: &state::AppState,
    php_base_dir: &Path,
    version: &str,
) -> Result<u64, (u16, String)> {
    let clean_ver = validate_php_version(version).map_err(|e| (400, e))?;
    let settings = state.get_settings();
    if settings
        .get("default_php_version")
        .map(|v| v.trim() == clean_ver)
        .unwrap_or(false)
    {
        return Err((
            409,
            format!(
                "Cannot uninstall PHP {}: it is currently selected as your Default PHP Version. Change Default PHP Version first.",
                clean_ver
            ),
        ));
    }
    let in_use: Vec<String> = state
        .list_sites()
        .into_iter()
        .filter(|s| s.runtime == "php" && s.php_version.trim() == clean_ver)
        .map(|s| s.domain)
        .collect();
    if !in_use.is_empty() {
        return Err((
            409,
            format!(
                "Cannot uninstall PHP {}: still used by {} ({}). Switch those sites to another PHP version first.",
                clean_ver,
                if in_use.len() == 1 { "site" } else { "sites" },
                in_use.join(", ")
            ),
        ));
    }

    let target_dir = php_base_dir.join(format!("php{}", clean_ver));
    if !target_dir.is_dir() {
        return Err((
            404,
            format!("PHP {} is not installed in DockPanel's managed runtimes folder", clean_ver),
        ));
    }
    let freed = crate::mariadb::dir_size_bytes(&target_dir);
    fs::remove_dir_all(&target_dir).map_err(|e| {
        (
            500,
            format!(
                "Failed removing PHP {} folder ({}): {}. Stop any running PHP processes and retry.",
                clean_ver,
                target_dir.display(),
                e
            ),
        )
    })?;
    state::invalidate_php_binary_cache();
    let _ = state.sync_agent_exposure();
    Ok(freed)
}

/// Uninstalls an unused PHP runtime from `~/DockPanel/bin/php/php<version>`.
pub fn uninstall_php_version(state: &state::AppState, version: &str) -> Result<u64, (u16, String)> {
    let base_dir = state::dockpanel_php_dir()
        .ok_or_else(|| (500, "Could not locate DockPanel PHP runtimes directory".to_string()))?;
    uninstall_php_version_in_dir(state, &base_dir, version)
}

/// Ensures `composer.phar` is available locally with SHA-256 verification.
pub async fn ensure_composer_phar() -> Result<PathBuf, String> {
    let bin_dir = dockpanel_bin_dir()?;
    let phar_path = bin_dir.join("composer.phar");
    if phar_path.is_file() {
        return Ok(phar_path);
    }

    const COMPOSER_URL: &str = "https://getcomposer.org/download/latest-stable/composer.phar";
    const COMPOSER_SHA_URL: &str = "https://getcomposer.org/download/latest-stable/composer.phar.sha256";

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .build()
        .map_err(|e| format!("HTTP client error: {}", e))?;

    let expected_sha = client
        .get(COMPOSER_SHA_URL)
        .send()
        .await
        .map_err(|e| format!("Failed to fetch Composer SHA-256: {}", e))?
        .text()
        .await
        .map_err(|e| format!("Failed to read Composer SHA-256: {}", e))?;
    let expected = expected_sha.trim().to_ascii_lowercase();
    if expected.len() != 64 || !expected.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("Composer SHA-256 response was invalid".to_string());
    }

    let tmp_path = bin_dir.join("composer.phar.tmp");
    downloads::download_with_progress(COMPOSER_URL, &tmp_path, 180, |_| {}).await?;

    let bytes = fs::read(&tmp_path).map_err(|e| format!("Failed to read downloaded composer.phar: {}", e))?;
    let actual = hex::encode(Sha256::digest(&bytes));
    if actual != expected {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Composer SHA-256 mismatch (expected {}, got {})", expected, actual));
    }

    fs::rename(&tmp_path, &phar_path).map_err(|e| format!("Failed to save composer.phar: {}", e))?;
    Ok(phar_path)
}

fn clear_placeholder_files(site_dir: &Path) {
    for name in ["index.php", "index.html", "index.htm"] {
        let p = site_dir.join(name);
        if p.is_file() {
            let _ = fs::remove_file(p);
        }
    }
}

fn run_php_tool(php_exe: &Path, dir: &Path, args: &[&str], timeout_secs: u64) -> Result<String, String> {
    use std::io::Read;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let mut cmd = std::process::Command::new(php_exe);
    cmd.args(args)
        .current_dir(dir)
        .env("COMPOSER_ALLOW_SUPERUSER", "1")
        .env("COMPOSER_NO_INTERACTION", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to run {}: {}", php_exe.display(), e))?;

    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();
    let stdout_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut s) = stdout_pipe {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });
    let stderr_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut s) = stderr_pipe {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_handle.join();
                    let _ = stderr_handle.join();
                    return Err(format!(
                        "{} timed out after {}s",
                        php_exe.display(),
                        timeout_secs
                    ));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => {
                let _ = child.kill();
                return Err(format!("Failed waiting for {}: {}", php_exe.display(), e));
            }
        }
    };

    let stdout_bytes = stdout_handle.join().unwrap_or_default();
    let stderr_bytes = stderr_handle.join().unwrap_or_default();
    if !status.success() {
        let stderr = String::from_utf8_lossy(&stderr_bytes).trim().to_string();
        let stdout = String::from_utf8_lossy(&stdout_bytes).trim().to_string();
        return Err(if !stderr.is_empty() { stderr } else { stdout });
    }
    Ok(String::from_utf8_lossy(&stdout_bytes).trim().to_string())
}

fn derive_local_db_name(domain: &str) -> String {
    let mut s: String = domain
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    while s.contains("__") {
        s = s.replace("__", "_");
    }
    s.trim_matches('_').to_string()
}

fn configure_laravel_env(
    site_dir: &Path,
    domain: &str,
    title: Option<&str>,
    db_engine: &str,
    db_port: Option<u16>,
    ssl_enabled: bool,
) {
    // Ensure required writable directories exist
    for sub in [
        "storage/framework/sessions",
        "storage/framework/views",
        "storage/framework/cache/data",
        "storage/logs",
        "bootstrap/cache",
    ] {
        let _ = fs::create_dir_all(site_dir.join(sub));
    }

    let env_path = site_dir.join(".env");
    if !env_path.is_file() {
        let example = site_dir.join(".env.example");
        if example.is_file() {
            let _ = fs::copy(example, &env_path);
        }
    }
    if let Ok(mut content) = fs::read_to_string(&env_path) {
        let app_name = title.filter(|s| !s.trim().is_empty()).unwrap_or(domain);
        let scheme = if ssl_enabled { "https" } else { "http" };
        content = replace_env_line(&content, "APP_NAME", &format!("\"{}\"", app_name.replace('"', "")));
        content = replace_env_line(&content, "APP_URL", &format!("{}://{}", scheme, domain));
        content = replace_env_line(&content, "SESSION_DRIVER", "file");
        if db_engine == "mariadb" {
            if let Some(port) = db_port {
                let db_name = derive_local_db_name(domain);
                let _ = crate::mariadb::create_database(port, &db_name);
                content = replace_env_line(&content, "DB_CONNECTION", "mysql");
                content = replace_env_line(&content, "DB_HOST", "127.0.0.1");
                content = replace_env_line(&content, "DB_PORT", &port.to_string());
                content = replace_env_line(&content, "DB_DATABASE", &db_name);
                content = replace_env_line(&content, "DB_USERNAME", "root");
                content = replace_env_line(&content, "DB_PASSWORD", "");
            }
        } else {
            let db_file = site_dir.join("database").join("database.sqlite");
            if let Some(parent) = db_file.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if !db_file.exists() {
                let _ = fs::write(&db_file, b"");
            }
            content = replace_env_line(&content, "DB_CONNECTION", "sqlite");
            content = replace_env_line(
                &content,
                "DB_DATABASE",
                &db_file.to_string_lossy().replace('\\', "/"),
            );
        }
        let _ = fs::write(&env_path, content);
    }
}

fn set_ci4_env_line(content: &str, key: &str, value: &str) -> String {
    let mut found = false;
    let mut lines: Vec<String> = content
        .lines()
        .map(|line| {
            let trimmed = line.trim();
            let after_hash = trimmed.trim_start_matches('#').trim();
            if after_hash.starts_with(key)
                && after_hash[key.len()..].trim_start().starts_with('=')
            {
                if !found {
                    found = true;
                    return format!("{} = {}", key, value);
                }
            }
            line.to_string()
        })
        .collect();
    if !found {
        lines.push(format!("{} = {}", key, value));
    }
    lines.join("\n") + "\n"
}

fn configure_codeigniter_env(
    site_dir: &Path,
    domain: &str,
    db_engine: &str,
    db_port: Option<u16>,
    ssl_enabled: bool,
) {
    let env_path = site_dir.join(".env");
    if !env_path.is_file() {
        let example = site_dir.join("env");
        if example.is_file() {
            let _ = fs::copy(example, &env_path);
        }
    }
    if let Ok(mut content) = fs::read_to_string(&env_path) {
        let scheme = if ssl_enabled { "https" } else { "http" };
        content = set_ci4_env_line(&content, "CI_ENVIRONMENT", "development");
        content = set_ci4_env_line(&content, "app.baseURL", &format!("'{}://{}/'", scheme, domain));
        if db_engine == "mariadb" {
            if let Some(port) = db_port {
                let db_name = derive_local_db_name(domain);
                let _ = crate::mariadb::create_database(port, &db_name);
                content = set_ci4_env_line(&content, "database.default.hostname", "'127.0.0.1'");
                content = set_ci4_env_line(&content, "database.default.database", &format!("'{}'", db_name));
                content = set_ci4_env_line(&content, "database.default.username", "'root'");
                content = set_ci4_env_line(&content, "database.default.password", "''");
                content = set_ci4_env_line(&content, "database.default.DBDriver", "'MySQLi'");
                content = set_ci4_env_line(&content, "database.default.port", &port.to_string());
            }
        }
        let _ = fs::write(&env_path, content);
    }
}

fn replace_env_line(content: &str, key: &str, val: &str) -> String {
    let prefix = format!("{}=", key);
    let mut found = false;
    let mut lines: Vec<String> = content
        .lines()
        .map(|l| {
            let trimmed = l.trim_start();
            if trimmed.starts_with(&prefix) || trimmed.starts_with(&format!("# {}", prefix)) {
                if !found {
                    found = true;
                    return format!("{}={}", key, val);
                }
            }
            l.to_string()
        })
        .collect();
    if !found {
        lines.push(format!("{}={}", key, val));
    }
    lines.join("\n") + "\n"
}

/// Installs Laravel, CodeIgniter, Symfony, Drupal, or Joomla into `site_dir`.
pub async fn install_framework_with_progress<F>(
    cms: &str,
    cms_version: Option<&str>,
    site_dir: &Path,
    domain: &str,
    php_exe: &Path,
    title: Option<&str>,
    db_engine: &str,
    db_port: Option<u16>,
    ssl_enabled: bool,
    mut on_progress: F,
) -> Result<(), String>
where
    F: FnMut(&str, &str, &str, Option<u8>),
{
    let package = match cms {
        "laravel" => Some(("Laravel", "laravel/laravel")),
        "codeigniter" => Some(("CodeIgniter 4", "codeigniter4/appstarter")),
        "symfony" => Some(("Symfony", "symfony/skeleton")),
        "drupal" => Some(("Drupal", "drupal/recommended-project")),
        "joomla" => Some(("Joomla", "joomla/joomla-cms")),
        _ => None,
    };
    let Some((label, pkg)) = package else {
        return Err(format!("Unsupported framework preset: {}", cms));
    };

    let clean_version = cms_version
        .map(str::trim)
        .filter(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_alphanumeric() || ".-^~*".contains(c)))
        .map(|v| v.to_string());

    on_progress(
        "cms",
        &format!("Preparing Composer for {} installation...", label),
        "in_progress",
        Some(15),
    );
    let composer_phar = ensure_composer_phar().await?;

    let ver_label = clean_version
        .as_deref()
        .map(|v| format!(" ({})", v))
        .unwrap_or_default();
    on_progress(
        "cms",
        &format!("Installing {}{} via Composer ({})...", label, ver_label, pkg),
        "in_progress",
        Some(40),
    );

    let sd = site_dir.to_path_buf();
    let php = php_exe.to_path_buf();
    let phar = composer_phar.clone();
    let cms_owned = cms.to_string();
    let domain_owned = domain.to_string();
    let title_owned = title.map(|s| s.to_string());
    let db_engine_owned = db_engine.to_string();
    let version_owned = clean_version.clone();

    tokio::task::spawn_blocking(move || -> Result<(), String> {
        fs::create_dir_all(&sd).map_err(|e| format!("Failed to create site dir: {}", e))?;
        clear_placeholder_files(&sd);

        let phar_str = phar.to_string_lossy().to_string();
        let mut args = vec![phar_str.as_str(), "create-project", pkg, "."];
        if let Some(ref v) = version_owned {
            args.push(v.as_str());
        }
        args.extend(["--no-interaction", "--prefer-dist"]);
        run_php_tool(&php, &sd, &args, 300)?;

        if cms_owned == "laravel" {
            configure_laravel_env(
                &sd,
                &domain_owned,
                title_owned.as_deref(),
                &db_engine_owned,
                db_port,
                ssl_enabled,
            );
            let _ = run_php_tool(&php, &sd, &["artisan", "key:generate", "--force"], 90);
            if db_engine_owned != "mariadb" || db_port.is_some() {
                let _ = run_php_tool(&php, &sd, &["artisan", "migrate", "--force"], 120);
            }
        } else if cms_owned == "codeigniter" {
            configure_codeigniter_env(&sd, &domain_owned, &db_engine_owned, db_port, ssl_enabled);
        }

        Ok(())
    })
    .await
    .map_err(|e| format!("Framework installer task error: {}", e))??;

    on_progress(
        "cms",
        &format!("{} installed & configured", label),
        "done",
        Some(100),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    struct Guard(PathBuf);
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn test_slim_php_installation_removes_dev_bloat_and_keeps_runtime() {
        let tmp = std::env::temp_dir().join(format!("dockpanel_php_slim_{}", uuid::Uuid::new_v4()));
        let _g = Guard(tmp.clone());
        fs::create_dir_all(tmp.join("dev")).unwrap();
        fs::create_dir_all(tmp.join("lib")).unwrap();
        fs::create_dir_all(tmp.join("extras")).unwrap();
        fs::create_dir_all(tmp.join("ext")).unwrap();
        fs::write(tmp.join("dev").join("php8ts.lib"), vec![0u8; 4096]).unwrap();
        fs::write(tmp.join("lib").join("foo.lib"), vec![0u8; 2048]).unwrap();
        fs::write(tmp.join("extras").join("ssl.cnf"), b"cfg").unwrap();
        fs::write(tmp.join("php8embed.lib"), vec![0u8; 8192]).unwrap();
        fs::write(tmp.join("php.pdb"), vec![0u8; 4096]).unwrap();
        fs::write(tmp.join("php.exe"), b"exe").unwrap();
        fs::write(tmp.join("php-cgi.exe"), b"cgi").unwrap();
        fs::write(tmp.join("ext").join("php_curl.dll"), b"dll").unwrap();
        fs::write(tmp.join("license.txt"), b"PHP License").unwrap();

        let freed = slim_php_installation(&tmp);
        assert!(freed >= 18_432);
        assert!(!tmp.join("dev").exists());
        assert!(!tmp.join("lib").exists());
        assert!(!tmp.join("extras").exists());
        assert!(!tmp.join("php8embed.lib").exists());
        assert!(!tmp.join("php.pdb").exists());
        assert!(tmp.join("php.exe").is_file());
        assert!(tmp.join("php-cgi.exe").is_file());
        assert!(tmp.join("ext").join("php_curl.dll").is_file());
        assert!(tmp.join("license.txt").is_file());
    }

    #[test]
    fn test_uninstall_php_version_blocks_in_use_and_default_allows_unused() {
        let tmp = std::env::temp_dir().join(format!("dockpanel_php_rm_{}", uuid::Uuid::new_v4()));
        let _g = Guard(tmp.clone());
        let php_base = tmp.join("php");
        for v in ["8.2", "8.3", "8.4"] {
            let d = php_base.join(format!("php{}", v));
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join("php.exe"), vec![0u8; 1024]).unwrap();
        }
        let st = state::AppState::new_with_dirs(tmp.join("cfg"), tmp.join("sites"));
        let mut settings = HashMap::new();
        settings.insert("default_php_version".to_string(), "8.3".to_string());
        st.update_settings(settings);
        let site = st.create_site("php82-site.local", Some("8.2")).unwrap();

        // Default version blocked with 409
        assert_eq!(uninstall_php_version_in_dir(&st, &php_base, "8.3").unwrap_err().0, 409);
        // Site-used version blocked with 409
        assert_eq!(uninstall_php_version_in_dir(&st, &php_base, "8.2").unwrap_err().0, 409);
        // Unused version removed cleanly
        let freed = uninstall_php_version_in_dir(&st, &php_base, "8.4").unwrap();
        assert_eq!(freed, 1024);
        assert!(!php_base.join("php8.4").exists());
        // Second call returns 404
        assert_eq!(uninstall_php_version_in_dir(&st, &php_base, "8.4").unwrap_err().0, 404);

        let _ = st.stop_site(&site.id);
    }

    #[test]
    fn validate_php_version_accepts_future_branches_and_rejects_junk() {
        for ok_ver in ["7.4", "8.0", "8.4", "8.7", "9.0", "10.2", " 8.4 "] {
            assert_eq!(
                validate_php_version(ok_ver).as_deref(),
                Ok(ok_ver.trim()),
                "expected {ok_ver:?} to be valid"
            );
        }
        for bad_ver in ["5.6", "6.9", "8", "8.3.1", "8.04", "08.1", "../8.4", "8.4;calc", "", "100.0", "8.100"] {
            assert!(
                validate_php_version(bad_ver).is_err(),
                "expected {bad_ver:?} to be rejected"
            );
        }
    }
}

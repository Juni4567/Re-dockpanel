use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

pub const DEFAULT_XDEBUG_PORT: u16 = 9003;

pub fn validate_xdebug_mode(mode: &str) -> Result<String, String> {
    let clean = mode.trim().to_ascii_lowercase();
    match clean.as_str() {
        "" | "off" => Ok("off".to_string()),
        "debug" | "profile" | "develop" | "develop,debug" | "debug,profile" => Ok(clean),
        _ => Err(format!(
            "Invalid Xdebug mode '{}'. Allowed: off, debug, profile, develop, develop,debug, debug,profile",
            mode
        )),
    }
}

pub fn xdebug_dll_path_for_php(php_exe: &Path) -> Option<PathBuf> {
    php_exe.parent().map(|d| d.join("ext").join("php_xdebug.dll"))
}

pub fn is_xdebug_installed_for_php(php_exe: &Path) -> bool {
    xdebug_dll_path_for_php(php_exe)
        .map(|p| p.is_file())
        .unwrap_or(false)
}

/// Probes the installed Xdebug extension version for `php_exe` via `php -d zend_extension=...`.
pub fn detect_xdebug_version(php_exe: &Path) -> Option<String> {
    let dll = xdebug_dll_path_for_php(php_exe).filter(|p| p.is_file())?;
    let mut cmd = std::process::Command::new(php_exe);
    cmd.args([
        "-d",
        &format!("zend_extension={}", dll.to_string_lossy()),
        "-r",
        "echo phpversion('xdebug') ?: '';",
    ]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let out = cmd.output().ok()?;
    let txt = String::from_utf8_lossy(&out.stdout);
    crate::component_updates::extract_version(&txt)
}

pub fn xdebug_profiles_dir(config_dir: &Path) -> PathBuf {
    crate::cleanup::local_app_data_root(config_dir).join("xdebug-profiles")
}

/// Parses `(major.minor, is_zts, vs_tag)` from `php -i` output (e.g. `("8.3", false, "vs16")`).
pub fn parse_php_abi_from_info(php_info: &str) -> Option<(String, bool, String)> {
    let mut ver: Option<String> = None;
    let mut is_zts = false;
    let mut vs_tag: Option<String> = None;

    for line in php_info.lines() {
        let trimmed = line.trim();
        if ver.is_none() && trimmed.starts_with("PHP Version => ") {
            let v = trimmed.trim_start_matches("PHP Version => ").trim();
            let mut parts = v.split('.');
            if let (Some(maj), Some(min)) = (parts.next(), parts.next()) {
                let min_digits: String = min.chars().take_while(|c| c.is_ascii_digit()).collect();
                if !maj.is_empty() && !min_digits.is_empty() {
                    ver = Some(format!("{maj}.{min_digits}"));
                }
            }
        } else if trimmed.starts_with("Thread Safety => ") {
            is_zts = trimmed.to_ascii_lowercase().contains("enabled");
        } else if trimmed.starts_with("Compiler => ") {
            let lower = trimmed.to_ascii_lowercase();
            for tag in ["vs17", "vs16", "vc15", "vc14"] {
                if lower.contains(tag) {
                    vs_tag = Some(tag.to_string());
                    break;
                }
            }
        }
    }

    let v = ver?;
    let default_vs = match v.as_str() {
        "8.4" | "8.5" | "8.6" => "vs17",
        "8.0" | "8.1" | "8.2" | "8.3" => "vs16",
        _ => "vc15",
    };
    Some((v, is_zts, vs_tag.unwrap_or_else(|| default_vs.to_string())))
}

pub fn build_xdebug_download_urls(php_major_minor: &str, is_zts: bool, vs_tag: &str) -> Vec<String> {
    let ts_part = if is_zts { "" } else { "-nts" };
    let xdebug_versions: &[&str] = match php_major_minor {
        "8.4" | "8.5" => &["3.4.2", "3.4.1", "3.4.0"],
        "8.3" | "8.2" | "8.1" => &["3.4.2", "3.4.1", "3.3.2"],
        "8.0" => &["3.3.2", "3.2.2"],
        "7.4" => &["3.1.6"],
        _ => &["3.4.2", "3.4.1"],
    };
    let mut urls = Vec::new();
    for xv in xdebug_versions {
        // Official xdebug.org naming: php_xdebug-<xver>-<phpver>-<vs>-nts-x86_64.dll
        // or php_xdebug-<xver>-<phpver>-nts-<vs>-x86_64.dll
        urls.push(format!(
            "https://xdebug.org/files/php_xdebug-{xv}-{php_major_minor}-{vs_tag}{ts_part}-x86_64.dll"
        ));
        urls.push(format!(
            "https://xdebug.org/files/php_xdebug-{xv}-{php_major_minor}{ts_part}-{vs_tag}-x86_64.dll"
        ));
    }
    urls
}

/// Ensures `ext/php_xdebug.dll` exists alongside `php_exe`, downloading the ABI-matched Windows
/// DLL from `xdebug.org` on demand (or forcing a fresh replacement when `force` is true), with
/// streaming progress, cancellation, PE verification, and `.bak` rollback.
pub async fn ensure_xdebug_installed_cancellable<F>(
    php_exe: &Path,
    force: bool,
    cancel_flag: Option<&AtomicBool>,
    mut on_progress: F,
) -> Result<PathBuf, String>
where
    F: FnMut(crate::downloads::DownloadProgress),
{
    let dll_path = xdebug_dll_path_for_php(php_exe)
        .ok_or_else(|| "Invalid PHP executable path".to_string())?;
    if !force && dll_path.is_file() {
        return Ok(dll_path);
    }
    if cancel_flag.is_some_and(|f| f.load(Ordering::SeqCst)) {
        return Err("Installation cancelled by user".to_string());
    }

    let php_cl = php_exe.to_path_buf();
    let info_out = tokio::task::spawn_blocking(move || {
        let mut cmd = std::process::Command::new(&php_cl);
        cmd.arg("-i");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        cmd.output()
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("Failed inspecting PHP ABI via php -i: {e}"))?;

    let info_text = String::from_utf8_lossy(&info_out.stdout).to_string();
    let (ver, is_zts, vs_tag) = parse_php_abi_from_info(&info_text)
        .ok_or_else(|| "Could not determine PHP version/ABI from `php -i`".to_string())?;

    if let Some(ext_dir) = dll_path.parent() {
        fs::create_dir_all(ext_dir).map_err(|e| format!("Failed creating ext dir: {e}"))?;
        crate::cleanup::preflight_disk_space(ext_dir, 20 * 1024 * 1024, "Xdebug DLL download")?;
    }

    let tmp_dll = crate::component_updates::sibling_with_suffix(&dll_path, ".tmp.download")?;
    let mut last_err = String::from("No matching Xdebug DLL found");
    for url in build_xdebug_download_urls(&ver, is_zts, &vs_tag) {
        if cancel_flag.is_some_and(|f| f.load(Ordering::SeqCst)) {
            let _ = fs::remove_file(&tmp_dll);
            return Err("Installation cancelled by user".to_string());
        }
        let _ = fs::remove_file(&tmp_dll);
        match crate::downloads::download_with_progress_cancellable(
            &url,
            &tmp_dll,
            90,
            cancel_flag,
            &mut on_progress,
        )
        .await
        {
            Ok(bytes) if bytes > 50_000 => {
                if crate::component_updates::verify_pe_executable(&tmp_dll, 50_000).is_ok() {
                    if let Err(e) =
                        crate::component_updates::replace_file_with_rollback(&dll_path, &tmp_dll)
                    {
                        let _ = fs::remove_file(&tmp_dll);
                        return Err(e);
                    }
                    return Ok(dll_path);
                }
                let _ = fs::remove_file(&tmp_dll);
                last_err = format!("Downloaded file from {url} was not a valid Windows DLL");
            }
            Ok(_) => {
                let _ = fs::remove_file(&tmp_dll);
                last_err = format!("Downloaded Xdebug DLL from {url} was unexpectedly small");
            }
            Err(e) => {
                let _ = fs::remove_file(&tmp_dll);
                if cancel_flag.is_some_and(|f| f.load(Ordering::SeqCst)) {
                    return Err(e);
                }
                last_err = e;
            }
        }
    }
    Err(format!(
        "Could not auto-download Xdebug for PHP {} ({} {}): {}",
        ver,
        if is_zts { "ZTS" } else { "NTS" },
        vs_tag,
        last_err
    ))
}

/// Ensures `ext/php_xdebug.dll` exists alongside `php_exe`, downloading the ABI-matched Windows
/// DLL from `xdebug.org` on demand if missing.
pub async fn ensure_xdebug_installed(php_exe: &Path) -> Result<PathBuf, String> {
    ensure_xdebug_installed_cancellable(php_exe, false, None, |_| {}).await
}

/// Builds per-site PHP CLI `-d` arguments enabling Xdebug cleanly with ZERO overhead when `off`.
pub fn build_xdebug_php_args(
    php_exe: &Path,
    mode: &str,
    port: u16,
    profiles_dir: &Path,
) -> Vec<String> {
    let clean = mode.trim().to_ascii_lowercase();
    if clean.is_empty() || clean == "off" {
        return Vec::new();
    }
    let Some(dll) = xdebug_dll_path_for_php(php_exe).filter(|p| p.is_file()) else {
        return Vec::new();
    };
    let effective_port = if port == 0 { DEFAULT_XDEBUG_PORT } else { port };
    let mut args = vec![
        "-d".to_string(),
        format!("zend_extension={}", dll.to_string_lossy()),
        "-d".to_string(),
        format!("xdebug.mode={clean}"),
        "-d".to_string(),
        "xdebug.client_host=127.0.0.1".to_string(),
        "-d".to_string(),
        format!("xdebug.client_port={effective_port}"),
        "-d".to_string(),
        "xdebug.start_with_request=yes".to_string(),
    ];
    if clean.contains("profile") {
        let _ = fs::create_dir_all(profiles_dir);
        args.push("-d".to_string());
        args.push(format!("xdebug.output_dir={}", profiles_dir.to_string_lossy()));
    }
    args
}

/// Creates or non-destructively merges a VS Code Xdebug listener configuration into
/// `<site_dir>/.vscode/launch.json`.
pub fn write_vscode_launch_config(site_dir: &Path, domain: &str, port: u16) -> Result<PathBuf, String> {
    let vscode_dir = site_dir.join(".vscode");
    fs::create_dir_all(&vscode_dir)
        .map_err(|e| format!("Failed creating .vscode folder: {e}"))?;
    let launch_path = vscode_dir.join("launch.json");
    let effective_port = if port == 0 { DEFAULT_XDEBUG_PORT } else { port };
    let config_name = format!("Listen for Xdebug (DockPanel - {})", domain);
    let new_entry = serde_json::json!({
        "name": config_name,
        "type": "php",
        "request": "launch",
        "port": effective_port,
        "hostname": "127.0.0.1",
        "pathMappings": {
            site_dir.to_string_lossy().to_string(): "${workspaceFolder}"
        }
    });

    let mut root: serde_json::Value = if launch_path.is_file() {
        fs::read_to_string(&launch_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(|| serde_json::json!({ "version": "0.2.0", "configurations": [] }))
    } else {
        serde_json::json!({ "version": "0.2.0", "configurations": [] })
    };

    if !root.is_object() {
        root = serde_json::json!({ "version": "0.2.0", "configurations": [] });
    }
    let obj = root.as_object_mut().unwrap();
    obj.entry("version").or_insert_with(|| serde_json::json!("0.2.0"));
    let configs = obj
        .entry("configurations")
        .or_insert_with(|| serde_json::json!([]));
    if let Some(arr) = configs.as_array_mut() {
        if let Some(existing) = arr
            .iter_mut()
            .find(|c| c.get("name").and_then(|n| n.as_str()) == Some(&config_name))
        {
            *existing = new_entry;
        } else {
            arr.push(new_entry);
        }
    }

    let formatted = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
    fs::write(&launch_path, formatted + "\n")
        .map_err(|e| format!("Failed writing {}: {e}", launch_path.display()))?;
    Ok(launch_path)
}

pub fn has_vscode_launch_config(site_dir: &Path) -> bool {
    site_dir.join(".vscode").join("launch.json").is_file()
}

fn rewrite_launch_str_for_rename(
    s: &str,
    old_label: &str,
    new_label: &str,
    old_dir_raw: &str,
    new_dir_raw: &str,
    old_dir_slash: &str,
    new_dir_slash: &str,
) -> String {
    let mut out = s.replace(old_label, new_label);
    if old_dir_raw != new_dir_raw {
        out = out.replace(old_dir_raw, new_dir_raw);
    }
    if old_dir_slash != new_dir_slash {
        out = out.replace(old_dir_slash, new_dir_slash);
    }
    out
}

fn rewrite_launch_value_for_rename(
    val: &mut serde_json::Value,
    old_label: &str,
    new_label: &str,
    old_dir_raw: &str,
    new_dir_raw: &str,
    old_dir_slash: &str,
    new_dir_slash: &str,
) {
    match val {
        serde_json::Value::String(s) => {
            *s = rewrite_launch_str_for_rename(
                s,
                old_label,
                new_label,
                old_dir_raw,
                new_dir_raw,
                old_dir_slash,
                new_dir_slash,
            );
        }
        serde_json::Value::Array(arr) => {
            for item in arr {
                rewrite_launch_value_for_rename(
                    item,
                    old_label,
                    new_label,
                    old_dir_raw,
                    new_dir_raw,
                    old_dir_slash,
                    new_dir_slash,
                );
            }
        }
        serde_json::Value::Object(map) => {
            let existing = std::mem::take(map);
            for (k, mut v) in existing {
                let new_k = rewrite_launch_str_for_rename(
                    &k,
                    old_label,
                    new_label,
                    old_dir_raw,
                    new_dir_raw,
                    old_dir_slash,
                    new_dir_slash,
                );
                rewrite_launch_value_for_rename(
                    &mut v,
                    old_label,
                    new_label,
                    old_dir_raw,
                    new_dir_raw,
                    old_dir_slash,
                    new_dir_slash,
                );
                map.insert(new_k, v);
            }
        }
        _ => {}
    }
}

/// Updates `<site_dir>/.vscode/launch.json` references from `old_domain` / `old_dir` to
/// `new_domain` / `new_dir`, returning `Ok(Some(previous_bytes))` when modified.
pub fn update_vscode_launch_config_for_rename(
    site_dir: &Path,
    old_domain: &str,
    new_domain: &str,
    old_dir: &Path,
    new_dir: &Path,
) -> Result<Option<Vec<u8>>, String> {
    let launch_path = site_dir.join(".vscode").join("launch.json");
    if !launch_path.is_file() {
        return Ok(None);
    }
    let prev_bytes = fs::read(&launch_path)
        .map_err(|e| format!("Failed reading {}: {e}", launch_path.display()))?;
    let prev_text = String::from_utf8_lossy(&prev_bytes).to_string();
    let old_label = format!("DockPanel - {}", old_domain);
    let new_label = format!("DockPanel - {}", new_domain);
    let old_dir_raw = old_dir.to_string_lossy().to_string();
    let new_dir_raw = new_dir.to_string_lossy().to_string();
    let old_dir_slash = old_dir_raw.replace('\\', "/");
    let new_dir_slash = new_dir_raw.replace('\\', "/");

    let updated_text = if let Ok(mut root) = serde_json::from_str::<serde_json::Value>(&prev_text) {
        let before = root.clone();
        rewrite_launch_value_for_rename(
            &mut root,
            &old_label,
            &new_label,
            &old_dir_raw,
            &new_dir_raw,
            &old_dir_slash,
            &new_dir_slash,
        );
        if root == before {
            return Ok(None);
        }
        let formatted = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
        if prev_text.ends_with('\n') {
            formatted + "\n"
        } else {
            formatted
        }
    } else {
        let old_dir_escaped = old_dir_raw.replace('\\', "\\\\");
        let new_dir_escaped = new_dir_raw.replace('\\', "\\\\");
        let mut next = prev_text.replace(&old_label, &new_label);
        if old_dir_escaped != new_dir_escaped {
            next = next.replace(&old_dir_escaped, &new_dir_escaped);
        }
        if old_dir_raw != new_dir_raw {
            next = next.replace(&old_dir_raw, &new_dir_raw);
        }
        if old_dir_slash != new_dir_slash {
            next = next.replace(&old_dir_slash, &new_dir_slash);
        }
        if next == prev_text {
            return Ok(None);
        }
        next
    };

    fs::write(&launch_path, updated_text.as_bytes())
        .map_err(|e| format!("Failed updating {}: {e}", launch_path.display()))?;
    Ok(Some(prev_bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Guard(PathBuf);
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn test_parse_php_abi_and_build_xdebug_args() {
        let info = "PHP Version => 8.3.14\nCompiler => Visual C++ 2019 (VS16)\nThread Safety => disabled\n";
        assert_eq!(
            parse_php_abi_from_info(info),
            Some(("8.3".to_string(), false, "vs16".to_string()))
        );

        let tmp = std::env::temp_dir().join(format!("dockpanel_xdbg_{}", uuid::Uuid::new_v4()));
        let _g = Guard(tmp.clone());
        let php_exe = tmp.join("php.exe");
        let ext_dir = tmp.join("ext");
        fs::create_dir_all(&ext_dir).unwrap();
        fs::write(&php_exe, b"MZ").unwrap();
        fs::write(ext_dir.join("php_xdebug.dll"), b"MZdll").unwrap();

        assert!(build_xdebug_php_args(&php_exe, "off", 9003, &tmp.join("prof")).is_empty());
        let args = build_xdebug_php_args(&php_exe, "debug,profile", 9004, &tmp.join("prof"));
        assert!(args.iter().any(|a| a.starts_with("zend_extension=") && a.ends_with("php_xdebug.dll")));
        assert!(args.iter().any(|a| a == "xdebug.mode=debug,profile"));
        assert!(args.iter().any(|a| a == "xdebug.client_port=9004"));
        assert!(args.iter().any(|a| a.starts_with("xdebug.output_dir=")));
    }

    #[test]
    fn test_write_vscode_launch_config_merges_non_destructively() {
        let tmp = std::env::temp_dir().join(format!("dockpanel_vsc_{}", uuid::Uuid::new_v4()));
        let _g = Guard(tmp.clone());
        fs::create_dir_all(tmp.join(".vscode")).unwrap();
        fs::write(
            tmp.join(".vscode").join("launch.json"),
            r#"{"version":"0.2.0","configurations":[{"name":"Existing Node","type":"node","request":"launch"}]}"#,
        )
        .unwrap();

        let p = write_vscode_launch_config(&tmp, "shop.local", 9003).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&fs::read_to_string(&p).unwrap()).unwrap();
        let arr = parsed["configurations"].as_array().unwrap();
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[0]["name"], "Existing Node");
        assert_eq!(arr[1]["name"], "Listen for Xdebug (DockPanel - shop.local)");
        assert_eq!(arr[1]["port"], 9003);
    }
}

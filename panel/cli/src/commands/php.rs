use crate::client;
use serde_json::json;

pub async fn cmd_php_list(token: &str, output: &str) -> Result<(), String> {
    let result = client::agent_get("/php/versions", token).await?;

    if output == "json" {
        println!("{}", serde_json::to_string_pretty(&result).unwrap_or_default());
        return Ok(());
    }

    let versions = result["versions"]
        .as_array()
        .ok_or("Expected versions array from /php/versions")?;

    println!(
        "\x1b[1m{:<10} {:<12} {:<12} {:<30}\x1b[0m",
        "VERSION", "INSTALLED", "FPM", "SOCKET"
    );

    for v in versions {
        let version = v["version"].as_str().unwrap_or("-");
        let installed = v["installed"].as_bool().unwrap_or(false);
        let fpm = v["fpm_running"].as_bool().unwrap_or(false);
        let socket = v["socket"].as_str().unwrap_or("-");

        let inst_color = if installed { "\x1b[32m" } else { "\x1b[90m" };
        let fpm_color = if fpm { "\x1b[32m" } else { "\x1b[90m" };

        println!(
            "{:<10} {inst_color}{:<12}\x1b[0m {fpm_color}{:<12}\x1b[0m {:<30}",
            version,
            if installed { "yes" } else { "no" },
            if fpm { "running" } else { "stopped" },
            if installed { socket } else { "-" }
        );
    }

    Ok(())
}

fn validate_php_version(version: &str) -> Result<String, String> {
    let clean = version.trim();
    let invalid = || {
        Err(format!(
            "Invalid PHP version '{clean}'. Expected major.minor (7.0 through 99.99)."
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

pub async fn cmd_php_install(token: &str, version: &str) -> Result<(), String> {
    let clean_ver = validate_php_version(version)?;

    println!("Installing PHP {clean_ver}...");

    let body = json!({ "version": clean_ver });
    let result = client::agent_post("/php/install", &body, token).await?;

    if result["success"].as_bool() == Some(true) {
        let msg = result["message"].as_str().unwrap_or("Installed successfully");
        println!("\x1b[32m✓\x1b[0m {msg}");
    } else {
        let msg = result["message"].as_str().unwrap_or("Unknown error");
        return Err(format!("Failed to install PHP {clean_ver}: {msg}"));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::validate_php_version;

    #[test]
    fn validate_php_version_accepts_dynamic_major_minor_and_rejects_malformed() {
        for v in ["7.4", "8.1", "8.5", "8.6", "9.0", " 8.3 "] {
            assert!(validate_php_version(v).is_ok(), "{v} should be valid");
        }
        for v in ["", "8", "8.3.1", "6.9", "08.1", "8.04", "8.x", "8.3;id"] {
            assert!(validate_php_version(v).is_err(), "{v} should be rejected");
        }
    }
}

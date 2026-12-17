use crate::client;
use serde_json::json;

pub struct SiteInfo {
    pub domain: String,
    pub runtime: String,
    pub ssl: bool,
}

pub fn list_nginx_sites() -> Vec<SiteInfo> {
    let mut sites = Vec::new();
    let sites_dir = if std::path::Path::new("/etc/nginx/sites-enabled").is_dir() {
        std::path::Path::new("/etc/nginx/sites-enabled")
    } else {
        std::path::Path::new("/etc/nginx/conf.d")
    };

    let dir = match std::fs::read_dir(sites_dir) {
        Ok(d) => d,
        Err(_) => return sites,
    };

    for entry in dir.flatten() {
        let path = entry.path();
        let filename = path.file_name().and_then(|n| n.to_str()).unwrap_or("");

        if filename == "dockpanel-panel.conf"
            || filename == "dockpanel.dev.conf"
            || filename == "default"
        {
            continue;
        }

        if let Ok(content) = std::fs::read_to_string(&path) {
            let domain = content
                .lines()
                .find(|l| l.trim().starts_with("server_name"))
                .and_then(|l| l.trim().strip_prefix("server_name"))
                .and_then(|l| {
                    l.trim()
                        .trim_end_matches(';')
                        .split_whitespace()
                        .next()
                        .map(|s| s.to_string())
                })
                .unwrap_or_else(|| filename.replace(".conf", ""));

            if domain == "_" {
                continue;
            }

            let mut ssl = content.contains("ssl_certificate");
            if !ssl {
                let cert_path = format!("/etc/dockpanel/ssl/{domain}/fullchain.pem");
                let key_path = format!("/etc/dockpanel/ssl/{domain}/privkey.pem");
                if std::path::Path::new(&cert_path).exists() && std::path::Path::new(&key_path).exists() {
                    ssl = true;
                }
            }

            let runtime = if content.contains("proxy_pass") {
                "proxy"
            } else if content.contains("fastcgi_pass") || content.contains("php") {
                "php"
            } else {
                "static"
            };

            sites.push(SiteInfo {
                domain,
                runtime: runtime.to_string(),
                ssl,
            });
        }
    }

    sites.sort_by(|a, b| a.domain.cmp(&b.domain));
    sites.dedup_by(|a, b| a.domain == b.domain);
    sites
}

pub async fn cmd_sites_list(token: &str, output: &str, filter: Option<&str>) -> Result<(), String> {
    let info = client::agent_get("/system/info", token).await?;
    let _ = info;

    let mut sites = list_nginx_sites();

    // Apply filter
    if let Some(f) = filter {
        let f_lower = f.to_lowercase();
        sites.retain(|s| s.domain.to_lowercase().contains(&f_lower));
    }

    if output == "json" {
        let json_arr: Vec<serde_json::Value> = sites
            .iter()
            .map(|s| {
                json!({
                    "domain": s.domain,
                    "runtime": s.runtime,
                    "ssl": s.ssl,
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&json_arr).unwrap_or_default());
        return Ok(());
    }

    if sites.is_empty() {
        println!("No sites configured.");
        return Ok(());
    }

    println!(
        "\x1b[1m{:<30} {:<10} {:<6}\x1b[0m",
        "DOMAIN", "TYPE", "SSL"
    );

    for site in &sites {
        println!(
            "{:<30} {:<10} {:<6}",
            site.domain,
            site.runtime,
            if site.ssl { "yes" } else { "no" }
        );
    }

    println!("\n{} site(s)", sites.len());
    Ok(())
}

pub async fn cmd_sites_create(
    token: &str,
    domain: &str,
    runtime: &str,
    proxy_port: Option<u16>,
    ssl: bool,
    ssl_email: Option<&str>,
) -> Result<(), String> {
    if runtime == "proxy" && proxy_port.is_none() {
        return Err("--proxy-port is required for proxy runtime".to_string());
    }
    if ssl && ssl_email.is_none() {
        return Err("--ssl-email is required when using --ssl".to_string());
    }

    let mut body = json!({
        "runtime": runtime,
    });

    if let Some(port) = proxy_port {
        body["proxy_port"] = json!(port);
    }

    println!("Creating site {domain} ({runtime})...");
    let result = client::agent_put(&format!("/nginx/sites/{domain}"), &body, token).await?;

    if result["success"].as_bool() == Some(true) {
        println!("\x1b[32m✓\x1b[0m Site created: {domain}");
    } else {
        let msg = result["message"].as_str().unwrap_or("Unknown error");
        return Err(format!("Failed to create site: {msg}"));
    }

    if ssl {
        println!("Provisioning SSL certificate...");
        let mut ssl_body = json!({
            "email": ssl_email.unwrap(),
            "runtime": runtime,
        });
        if let Some(port) = proxy_port {
            ssl_body["proxy_port"] = json!(port);
        }
        match client::agent_post(&format!("/ssl/provision/{domain}"), &ssl_body, token).await {
            Ok(r) => {
                if r["success"].as_bool() == Some(true) {
                    let expiry = r["expiry"].as_str().unwrap_or("unknown");
                    println!("\x1b[32m✓\x1b[0m SSL provisioned (expires: {expiry})");
                }
            }
            Err(e) => {
                eprintln!("\x1b[33mwarning:\x1b[0m SSL provisioning failed: {e}");
                eprintln!("  Site created without SSL. Provision manually with:");
                eprintln!("  dockpanel ssl provision {domain} --email {}", ssl_email.unwrap_or("you@example.com"));
            }
        }
    }

    Ok(())
}

pub async fn cmd_sites_delete(token: &str, domain: &str) -> Result<(), String> {
    println!("Deleting site {domain}...");
    let result = client::agent_delete(&format!("/nginx/sites/{domain}"), token).await?;

    if result["success"].as_bool() == Some(true) {
        println!("\x1b[32m✓\x1b[0m Site deleted: {domain}");
    } else {
        let msg = result["message"].as_str().unwrap_or("Unknown error");
        return Err(format!("Failed to delete site: {msg}"));
    }

    Ok(())
}

pub async fn cmd_sites_info(token: &str, domain: &str) -> Result<(), String> {
    let info = client::agent_get(&format!("/nginx/sites/{domain}"), token).await?;

    println!("\x1b[1mSite: {domain}\x1b[0m");
    println!(
        "  Config:      {}",
        if info["config_exists"].as_bool() == Some(true) {
            "\x1b[32mexists\x1b[0m"
        } else {
            "\x1b[31mnot found\x1b[0m"
        }
    );
    println!(
        "  SSL:         {}",
        if info["ssl_enabled"].as_bool() == Some(true) {
            "\x1b[32menabled\x1b[0m"
        } else {
            "\x1b[90mdisabled\x1b[0m"
        }
    );

    if let Some(cert) = info["ssl_cert_path"].as_str() {
        println!("  Certificate: {cert}");
    }
    if let Some(expiry) = info["ssl_expiry"].as_str() {
        println!("  Expires:     {expiry}");
    }

    Ok(())
}

fn is_uuid_like(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    for (idx, &b) in bytes.iter().enumerate() {
        if matches!(idx, 8 | 13 | 18 | 23) {
            if b != b'-' {
                return false;
            }
        } else if !b.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

fn find_site_id_in_list(list: &serde_json::Value, selector: &str) -> Option<String> {
    list.as_array()?
        .iter()
        .find(|s| {
            s["id"].as_str() == Some(selector)
                || s["domain"]
                    .as_str()
                    .is_some_and(|d| d.eq_ignore_ascii_case(selector))
        })
        .and_then(|s| s["id"].as_str())
        .map(str::to_string)
}

async fn resolve_backend_site_id(id_or_domain: &str, backend_token: &str) -> Result<String, String> {
    let selector = id_or_domain.trim();
    if selector.is_empty() || selector.contains('/') || selector.contains("..") {
        return Err("Invalid site ID or domain".to_string());
    }
    if is_uuid_like(selector) {
        return Ok(selector.to_string());
    }

    let sites = crate::backend_client::get("/api/sites", backend_token).await?;
    if let Some(id) = find_site_id_in_list(&sites, selector) {
        return Ok(id);
    }

    if let Ok(admin_sites) = crate::backend_client::get("/api/admin/sites", backend_token).await
        && let Some(id) = find_site_id_in_list(&admin_sites, selector)
    {
        return Ok(id);
    }

    Err(format!(
        "Site '{selector}' not found via the panel API"
    ))
}

pub async fn cmd_sites_rename(
    id_or_domain: &str,
    new_domain: &str,
    dry_run: bool,
    backup: bool,
    rewrite_urls: bool,
    output: &str,
) -> Result<(), String> {
    let backend_token = crate::backend_client::load_token()?;
    let site_id = resolve_backend_site_id(id_or_domain, &backend_token).await?;

    if dry_run {
        let res = crate::backend_client::post(
            &format!("/api/sites/{site_id}/domain/preflight"),
            &json!({ "new_domain": new_domain }),
            &backend_token,
        )
        .await?;

        if output == "json" {
            println!("{}", serde_json::to_string_pretty(&res).unwrap_or_default());
            return Ok(());
        }

        let current = res["current_domain"].as_str().unwrap_or(id_or_domain);
        let normalized = res["normalized_domain"].as_str().unwrap_or(new_domain);
        let valid = res["valid"].as_bool().unwrap_or(false);
        println!("Pre-flight: {current} -> {normalized}");
        println!(
            "  Valid: {}",
            if valid { "\x1b[32myes\x1b[0m" } else { "\x1b[31mno\x1b[0m" }
        );
        if let Some(blockers) = res["blockers"].as_array() {
            for b in blockers.iter().filter_map(|v| v.as_str()) {
                println!("  \x1b[31m✗\x1b[0m Blocker: {b}");
            }
        }
        if let Some(warnings) = res["warnings"].as_array() {
            for w in warnings.iter().filter_map(|v| v.as_str()) {
                println!("  \x1b[33m!\x1b[0m Warning: {w}");
            }
        }
        let imp = &res["impacts"];
        println!(
            "  Impacts: backups={}, crons={}, mail_domains={}, dns_zones={}, cdn_zones={}",
            imp["backups_count"].as_i64().unwrap_or(0),
            imp["crons_count"].as_i64().unwrap_or(0),
            imp["mail_domains_count"].as_i64().unwrap_or(0),
            imp["dns_zones_count"].as_i64().unwrap_or(0),
            imp["cdn_zones_count"].as_i64().unwrap_or(0),
        );
        return Ok(());
    }

    let payload = json!({
        "new_domain": new_domain,
        "create_backup": backup,
        "rewrite_urls": rewrite_urls,
    });
    let res = crate::backend_client::put(
        &format!("/api/sites/{site_id}/domain"),
        &payload,
        &backend_token,
    )
    .await?;

    if output == "json" {
        println!("{}", serde_json::to_string_pretty(&res).unwrap_or_default());
        return Ok(());
    }

    let old_dom = res["old_domain"].as_str().unwrap_or(id_or_domain);
    let new_dom = res["new_domain"]
        .as_str()
        .or_else(|| res["domain"].as_str())
        .unwrap_or(new_domain);
    println!("\x1b[32m✓\x1b[0m Domain renamed: {old_dom} -> {new_dom}");
    if let Some(bf) = res["backup_filename"].as_str() {
        println!("  Safety backup: {bf}");
    }
    if let Some(steps) = res["steps"].as_array() {
        for s in steps {
            let step = s["step"].as_str().unwrap_or("step");
            let status = s["status"].as_str().unwrap_or("done");
            let detail = s["detail"].as_str().unwrap_or("");
            let icon = match status {
                "done" | "ok" => "\x1b[32m✓\x1b[0m",
                "warn" => "\x1b[33m!\x1b[0m",
                "error" => "\x1b[31m✗\x1b[0m",
                _ => "-",
            };
            println!("  {icon} {step}: {detail}");
        }
    }
    if let Some(warnings) = res["warnings"].as_array() {
        for w in warnings.iter().filter_map(|v| v.as_str()) {
            println!("  \x1b[33m!\x1b[0m Warning: {w}");
        }
    }

    Ok(())
}

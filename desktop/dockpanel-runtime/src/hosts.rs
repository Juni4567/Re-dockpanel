use std::fs;
use std::net::IpAddr;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

pub const DOCKPANEL_TAG: &str = "# dockpanel-desktop";
pub const DEFAULT_HOSTS_PATH: &str = r"C:\Windows\System32\drivers\etc\hosts";
pub const DEFAULT_IP: &str = "127.0.0.1";

pub const ALLOWED_LOCAL_DEV_SUFFIXES: &[&str] = &[
    ".test",
    ".local",
    ".localhost",
    ".internal",
    ".lan",
    ".home.arpa",
];

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Parses any valid IPv4 or IPv6 address.
pub fn validate_ip(ip: &str) -> Result<IpAddr, String> {
    let trimmed = ip.trim();
    if trimmed.is_empty() {
        return Err("IP address cannot be empty".to_string());
    }
    trimmed
        .parse::<IpAddr>()
        .map_err(|e| format!("Invalid IP address format: {e}"))
}

/// Parses an IP address and enforces that it is a loopback address (`127.0.0.1` / `::1`).
/// Used by privileged services (`dockpanel-host-helper`) to prevent hosts-file poisoning.
pub fn validate_loopback_ip(ip: &str) -> Result<IpAddr, String> {
    let parsed = validate_ip(ip)?;
    if !parsed.is_loopback() {
        return Err("Only loopback IP addresses (127.0.0.1 / ::1) are permitted".to_string());
    }
    Ok(parsed)
}

/// Validates a hostname according to RFC syntax rules (no whitespace, comments, slashes,
/// empty labels, leading/trailing hyphens, or labels exceeding 63 bytes).
pub fn validate_domain(domain: &str) -> Result<&str, String> {
    let d = domain.trim();
    if d.is_empty() {
        return Err("Domain cannot be empty".to_string());
    }
    if d.len() > 253 {
        return Err("Domain cannot exceed 253 characters".to_string());
    }
    if d.contains(|c: char| {
        c == '\r' || c == '\n' || c == '#' || c == '/' || c == '\\' || c == '\0' || c.is_whitespace()
    }) {
        return Err(
            "Domain contains prohibited characters (newlines, comments, slashes, null bytes, or whitespace)"
                .to_string(),
        );
    }
    if !d
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
    {
        return Err(
            "Domain contains invalid characters; only letters, digits, '.', and '-' are allowed"
                .to_string(),
        );
    }
    for label in d.split('.') {
        if label.is_empty() {
            return Err(
                "Domain cannot contain empty labels or consecutive/leading/trailing dots".to_string(),
            );
        }
        if label.len() > 63 {
            return Err("Domain label cannot exceed 63 characters".to_string());
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err("Domain label cannot start or end with a hyphen".to_string());
        }
    }
    Ok(d)
}

/// Validates a hostname AND restricts it to local development TLDs so privileged
/// hosts-file helpers can never hijack public domains (e.g., `google.com`, `github.com`).
pub fn validate_local_dev_domain(domain: &str) -> Result<&str, String> {
    let d = validate_domain(domain)?;
    let lower = d.to_ascii_lowercase();
    if !ALLOWED_LOCAL_DEV_SUFFIXES
        .iter()
        .any(|suffix| lower.ends_with(suffix))
    {
        return Err(
            "Only local development TLDs (.test, .local, .localhost, .internal, .lan, .home.arpa) are permitted in hosts entries"
                .to_string(),
        );
    }
    Ok(d)
}

/// Returns true if `domain` is a syntactically valid multi-label domain name (contains at least one `.`).
pub fn is_valid_fqdn(domain: &str) -> bool {
    domain.contains('.') && validate_domain(domain).is_ok()
}

pub fn is_dockpanel_line(line: &str) -> bool {
    line.to_ascii_lowercase().contains(DOCKPANEL_TAG)
}

pub fn line_matches_domain(line: &str, domain: &str) -> bool {
    let before_comment = match line.find('#') {
        Some(idx) => &line[..idx],
        None => line,
    };
    let tokens: Vec<&str> = before_comment.split_whitespace().collect();
    if tokens.len() >= 2 {
        tokens[1..].iter().any(|d| d.eq_ignore_ascii_case(domain))
    } else {
        false
    }
}

pub fn add_entry_with<'a, FD, FI>(
    hosts_content: &str,
    domain: &'a str,
    ip: &str,
    domain_check: FD,
    ip_check: FI,
) -> String
where
    FD: FnOnce(&'a str) -> Result<&'a str, String>,
    FI: FnOnce(&str) -> Result<IpAddr, String>,
{
    let Ok(domain) = domain_check(domain) else {
        return hosts_content.to_string();
    };
    if ip_check(ip).is_err() {
        return hosts_content.to_string();
    }

    let ip = ip.trim();
    let is_crlf = hosts_content.contains("\r\n");
    let newline = if is_crlf { "\r\n" } else { "\n" };

    let lines: Vec<String> = hosts_content.lines().map(|l| l.to_string()).collect();
    let new_entry = format!("{ip} {domain} {DOCKPANEL_TAG}");

    let mut updated_existing = false;
    let mut new_lines = Vec::with_capacity(lines.len() + 1);
    for line in lines {
        if is_dockpanel_line(&line) && line_matches_domain(&line, domain) {
            if !updated_existing {
                new_lines.push(new_entry.clone());
                updated_existing = true;
            }
        } else {
            new_lines.push(line);
        }
    }

    if !updated_existing {
        new_lines.push(new_entry);
    }

    let mut result = new_lines.join(newline);
    if !result.is_empty() {
        result.push_str(newline);
    }
    result
}

pub fn add_entry(hosts_content: &str, domain: &str, ip: &str) -> String {
    add_entry_with(hosts_content, domain, ip, validate_domain, validate_ip)
}

pub fn add_local_entry(hosts_content: &str, domain: &str, ip: &str) -> String {
    add_entry_with(
        hosts_content,
        domain,
        ip,
        validate_local_dev_domain,
        validate_loopback_ip,
    )
}

pub fn remove_entry_with<'a, FD>(
    hosts_content: &str,
    domain: &'a str,
    domain_check: FD,
) -> String
where
    FD: FnOnce(&'a str) -> Result<&'a str, String>,
{
    let Ok(domain) = domain_check(domain) else {
        return hosts_content.to_string();
    };

    let is_crlf = hosts_content.contains("\r\n");
    let newline = if is_crlf { "\r\n" } else { "\n" };

    let lines: Vec<String> = hosts_content
        .lines()
        .filter(|line| !(is_dockpanel_line(line) && line_matches_domain(line, domain)))
        .map(|l| l.to_string())
        .collect();

    let mut result = lines.join(newline);
    if !result.is_empty() && (hosts_content.ends_with('\n') || hosts_content.ends_with("\r\n")) {
        result.push_str(newline);
    }
    result
}

pub fn remove_entry(hosts_content: &str, domain: &str) -> String {
    remove_entry_with(hosts_content, domain, validate_domain)
}

pub fn remove_local_entry(hosts_content: &str, domain: &str) -> String {
    remove_entry_with(hosts_content, domain, validate_local_dev_domain)
}

pub fn list_dockpanel_entries(hosts_content: &str) -> Vec<(String, String)> {
    let mut entries = Vec::new();
    for line in hosts_content.lines() {
        if is_dockpanel_line(line) {
            let before_comment = match line.find('#') {
                Some(idx) => &line[..idx],
                None => line,
            };
            let tokens: Vec<&str> = before_comment.split_whitespace().collect();
            if tokens.len() >= 2 {
                let ip = tokens[0];
                for d in &tokens[1..] {
                    entries.push((d.to_string(), ip.to_string()));
                }
            }
        }
    }
    entries
}

pub fn read_hosts_file(path: Option<&Path>) -> std::io::Result<String> {
    let p = path.unwrap_or_else(|| Path::new(DEFAULT_HOSTS_PATH));
    fs::read_to_string(p)
}

pub fn write_hosts_file_atomic(path: Option<&Path>, content: &str) -> std::io::Result<()> {
    let target = path.unwrap_or_else(|| Path::new(DEFAULT_HOSTS_PATH));
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            fs::create_dir_all(parent)?;
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let temp_path = parent.join(format!(
            ".hosts.tmp.{}.{}.{}",
            std::process::id(),
            nanos,
            seq
        ));
        fs::write(&temp_path, content)?;
        if fs::rename(&temp_path, target).is_err() {
            fs::write(target, content)?;
            let _ = fs::remove_file(&temp_path);
        }
    } else {
        fs::write(target, content)?;
    }
    Ok(())
}

pub fn add_host_entry(path: Option<&Path>, domain: &str, ip: &str) -> std::io::Result<()> {
    validate_domain(domain)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let validated_ip = validate_ip(ip)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let ip_str = validated_ip.to_string();
    let current = read_hosts_file(path).unwrap_or_default();
    let updated = add_entry(&current, domain, &ip_str);
    write_hosts_file_atomic(path, &updated)
}

pub fn add_local_host_entry(path: Option<&Path>, domain: &str, ip: &str) -> std::io::Result<()> {
    validate_local_dev_domain(domain)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let validated_ip = validate_loopback_ip(ip)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let ip_str = validated_ip.to_string();
    let current = read_hosts_file(path).unwrap_or_default();
    let updated = add_local_entry(&current, domain, &ip_str);
    write_hosts_file_atomic(path, &updated)
}

pub fn remove_host_entry(path: Option<&Path>, domain: &str) -> std::io::Result<()> {
    validate_domain(domain)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let current = read_hosts_file(path)?;
    let updated = remove_entry(&current, domain);
    write_hosts_file_atomic(path, &updated)
}

pub fn remove_local_host_entry(path: Option<&Path>, domain: &str) -> std::io::Result<()> {
    validate_local_dev_domain(domain)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let current = read_hosts_file(path)?;
    let updated = remove_local_entry(&current, domain);
    write_hosts_file_atomic(path, &updated)
}

pub fn list_hosts_file_entries(path: Option<&Path>) -> std::io::Result<Vec<(String, String)>> {
    let current = read_hosts_file(path)?;
    Ok(list_dockpanel_entries(&current))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_hostnames_and_local_dev_suffixes() {
        assert!(validate_domain("app.test").is_ok());
        assert!(validate_domain("example.com").is_ok());
        assert!(validate_domain(&"a".repeat(64)).is_err());
        assert!(validate_domain("-bad.test").is_err());
        assert!(validate_domain("bad..test").is_err());
        assert!(validate_domain("bad/path.test").is_err());

        assert!(validate_local_dev_domain("shop.local").is_ok());
        assert!(validate_local_dev_domain("api.home.arpa").is_ok());
        assert!(validate_local_dev_domain("google.com").is_err());
        assert!(is_valid_fqdn("shop.local"));
        assert!(!is_valid_fqdn("localhost"));
    }

    #[test]
    fn validates_loopback_ips() {
        assert!(validate_ip("192.168.1.5").is_ok());
        assert!(validate_loopback_ip("127.0.0.1").is_ok());
        assert!(validate_loopback_ip("::1").is_ok());
        assert!(validate_loopback_ip("8.8.8.8").is_err());
    }

    #[test]
    fn deduplicates_and_preserves_crlf() {
        let initial = "127.0.0.1 localhost\r\n127.0.0.2 shop.test # dockpanel-desktop\r\n127.0.0.3 shop.test # dockpanel-desktop\r\n";
        let updated = add_local_entry(initial, "shop.test", "127.0.0.1");
        assert_eq!(
            updated,
            "127.0.0.1 localhost\r\n127.0.0.1 shop.test # dockpanel-desktop\r\n"
        );
        let removed = remove_local_entry(&updated, "shop.test");
        assert_eq!(removed, "127.0.0.1 localhost\r\n");
    }
}

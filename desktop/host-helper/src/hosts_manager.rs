//! Hosts-file manipulation for the privileged Windows Host Helper service.
//!
//! All parsing, formatting, and atomic I/O is shared via `dockpanel_runtime::hosts`;
//! this wrapper pins validation to local development TLDs and loopback IPs so a
//! non-elevated Desktop caller cannot hijack public domains or route to external IPs.

use std::net::IpAddr;
use std::path::Path;

pub use dockpanel_runtime::hosts::{
    is_dockpanel_line, line_matches_domain, list_dockpanel_entries, list_hosts_file_entries,
    read_hosts_file, write_hosts_file_atomic, DEFAULT_HOSTS_PATH, DEFAULT_IP, DOCKPANEL_TAG,
};

pub fn validate_ip(ip: &str) -> Result<IpAddr, String> {
    dockpanel_runtime::hosts::validate_loopback_ip(ip)
}

pub fn validate_domain(domain: &str) -> Result<&str, String> {
    dockpanel_runtime::hosts::validate_local_dev_domain(domain)
}

pub fn add_entry(hosts_content: &str, domain: &str, ip: &str) -> String {
    dockpanel_runtime::hosts::add_local_entry(hosts_content, domain, ip)
}

pub fn remove_entry(hosts_content: &str, domain: &str) -> String {
    dockpanel_runtime::hosts::remove_local_entry(hosts_content, domain)
}

pub fn add_host_entry(path: Option<&Path>, domain: &str, ip: &str) -> std::io::Result<()> {
    dockpanel_runtime::hosts::add_local_host_entry(path, domain, ip)
}

pub fn remove_host_entry(path: Option<&Path>, domain: &str) -> std::io::Result<()> {
    dockpanel_runtime::hosts::remove_local_host_entry(path, domain)
}

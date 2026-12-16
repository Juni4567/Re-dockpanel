//! Cross-platform OS abstraction layer for DockPanel Desktop.
//!
//! Isolates OS-specific primitives (hosts file location, browser/file-manager launch,
//! OS-level secret encryption, disk free space queries) behind a single surface so
//! future macOS and Linux Desktop builds implement `unix.rs` without touching route
//! or service modules.

use std::path::{Path, PathBuf};

#[cfg(windows)]
mod windows;
#[cfg(not(windows))]
mod unix;

#[cfg(windows)]
use self::windows as imp;
#[cfg(not(windows))]
use self::unix as imp;

/// Returns the system hosts file path (`C:\Windows\System32\drivers\etc\hosts` on Windows,
/// `/etc/hosts` on macOS/Linux).
pub fn hosts_file_path() -> PathBuf {
    imp::hosts_file_path()
}

/// Opens an `http://` or `https://` URL in the user's default system browser.
pub fn open_external_url(url: &str) -> bool {
    let trimmed = url.trim();
    if !trimmed.starts_with("http://") && !trimmed.starts_with("https://") {
        return false;
    }
    imp::open_external_url(trimmed)
}

/// Opens a local directory in the OS file manager (Explorer, Finder, or xdg-open).
#[allow(dead_code)]
pub fn open_folder(path: &Path) -> bool {
    imp::open_folder(path)
}

/// Encrypts a secret at rest using OS-native protection (Windows DPAPI on Windows).
pub fn protect_secret(plain: &str) -> Result<String, String> {
    if plain.is_empty() {
        return Ok(String::new());
    }
    imp::protect_secret(plain)
}

/// Decrypts a secret produced by `protect_secret`.
pub fn unprotect_secret(stored: &str) -> Result<String, String> {
    let trimmed = stored.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    imp::unprotect_secret(trimmed)
}

/// Queries free disk bytes available on the volume containing `path`.
#[allow(dead_code)]
pub fn available_disk_bytes(path: &Path) -> Option<u64> {
    imp::available_disk_bytes(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_platform_hosts_url_guard_and_secret_roundtrip() {
        let hosts = hosts_file_path();
        assert!(hosts.to_string_lossy().to_ascii_lowercase().contains("hosts"));

        // Non-HTTP URLs must be rejected before invoking OS shell
        assert!(!open_external_url("javascript:alert(1)"));
        assert!(!open_external_url("file:///etc/passwd"));

        let secret = "dockpanel-platform-test-secret-123";
        let protected = protect_secret(secret).unwrap();
        assert_ne!(protected, secret);
        assert_eq!(unprotect_secret(&protected).unwrap(), secret);

        // Free space on temp_dir should return a positive byte count on supported OSes
        let free = available_disk_bytes(&std::env::temp_dir());
        assert!(free.unwrap_or(0) > 0);
    }
}

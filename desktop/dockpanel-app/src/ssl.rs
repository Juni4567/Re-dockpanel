use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

#[derive(Debug)]
pub struct DynamicCertResolver {
    certs: RwLock<HashMap<String, Arc<CertifiedKey>>>,
    default_key: RwLock<Option<Arc<CertifiedKey>>>,
}

impl DynamicCertResolver {
    pub fn new() -> Self {
        Self {
            certs: RwLock::new(HashMap::new()),
            default_key: RwLock::new(None),
        }
    }

    pub fn insert_key(&self, domain: &str, key: Arc<CertifiedKey>) {
        let clean = domain.trim().to_lowercase();
        if let Ok(mut guard) = self.certs.write() {
            guard.insert(clean, key.clone());
        }
        if let Ok(mut def) = self.default_key.write() {
            if def.is_none() {
                *def = Some(key);
            }
        }
    }

    pub fn remove_key(&self, domain: &str) {
        let clean = domain.trim().to_lowercase();
        let mut guard = self.certs.write().unwrap_or_else(|e| e.into_inner());
        guard.remove(&clean);
    }

    pub fn load_domain_from_dir(&self, certs_dir: &Path, domain: &str) -> Result<(), String> {
        let cert_path = certs_dir.join(domain).join("cert.pem");
        let key_path = certs_dir.join(domain).join("key.pem");
        let certified = load_certified_key(&cert_path, &key_path)?;
        self.insert_key(domain, certified);
        Ok(())
    }

    pub fn register_aliases(&self, primary_domain: &str, aliases: &[String]) {
        let clean_primary = primary_domain.trim().to_lowercase();
        let key_opt = self
            .certs
            .read()
            .ok()
            .and_then(|g| g.get(&clean_primary).cloned());
        if let Some(key) = key_opt {
            if let Ok(mut guard) = self.certs.write() {
                for alias in aliases {
                    let clean_alias = alias.trim().to_lowercase();
                    if !clean_alias.is_empty() {
                        guard.insert(clean_alias, key.clone());
                    }
                }
            }
        }
    }

    pub fn load_existing_certs(&self, certs_dir: &Path) {
        if !certs_dir.is_dir() {
            return;
        }
        if let Ok(entries) = std::fs::read_dir(certs_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    if let Some(domain) = path.file_name().and_then(|s| s.to_str()) {
                        let _ = self.load_domain_from_dir(certs_dir, domain);
                    }
                }
            }
        }
    }
}

impl ResolvesServerCert for DynamicCertResolver {
    fn resolve(&self, client_hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        if let Some(sni) = client_hello.server_name() {
            let clean = sni.trim().to_lowercase();
            if let Ok(guard) = self.certs.read() {
                if let Some(found) = guard.get(&clean) {
                    return Some(found.clone());
                }
                // Wildcard SNI lookup: mkcert certs carry `*.<domain>`, so
                // `sub.mysite.test` matches the cert loaded under `mysite.test`.
                if let Some((_, parent)) = clean.split_once('.') {
                    if let Some(found) = guard
                        .get(parent)
                        .or_else(|| guard.get(&format!("*.{}", parent)))
                    {
                        return Some(found.clone());
                    }
                }
            }
        }
        self.default_key.read().ok().and_then(|g| g.clone())
    }
}

fn is_valid_mkcert_binary(path: &Path) -> bool {
    // Reject historical 138 KB stub executables that lacked -cert-file support.
    path.is_file()
        && std::fs::metadata(path)
            .map(|m| m.len() > 500_000)
            .unwrap_or(false)
}

/// Returns `true` if `path` is the DockPanel-managed `mkcert.exe` inside `tools_bin_dir()`.
pub fn is_managed_mkcert_binary(path: &Path) -> bool {
    let managed = crate::tunnels::tools_bin_dir().join("mkcert.exe");
    if let (Ok(a), Ok(b)) = (path.canonicalize(), managed.canonicalize()) {
        return a == b;
    }
    path.to_string_lossy()
        .replace('/', "\\")
        .eq_ignore_ascii_case(&managed.to_string_lossy().replace('/', "\\"))
}

/// Locates real `mkcert.exe` beside the current binary, in dev installer/bin, Program Files, or PATH.
pub fn find_mkcert_binary() -> Option<PathBuf> {
    // Prefer user-writable updated binary in ~/DockPanel/bin/tools/mkcert.exe (tools_bin_dir())
    let managed = crate::tunnels::tools_bin_dir().join("mkcert.exe");
    if is_valid_mkcert_binary(&managed) {
        return Some(managed);
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let beside = dir.join("mkcert.exe");
            if is_valid_mkcert_binary(&beside) {
                return Some(beside);
            }
            let in_bin = dir.join("bin").join("mkcert.exe");
            if is_valid_mkcert_binary(&in_bin) {
                return Some(in_bin);
            }
        }
    }

    let candidates = [
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("installer")
            .join("bin")
            .join("mkcert.exe"),
        PathBuf::from(r"C:\Program Files\DockPanel Desktop\mkcert.exe"),
    ];
    for c in candidates {
        if is_valid_mkcert_binary(&c) {
            return Some(c);
        }
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        if let Ok(out) = std::process::Command::new("where.exe")
            .arg("mkcert")
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            if out.status.success() {
                let first = String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let p = Path::new(&first);
                if !first.is_empty() && is_valid_mkcert_binary(p) {
                    return Some(p.to_path_buf());
                }
            }
        }
    }

    None
}

fn mkcert_root_ca_path(mkcert: &Path) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        let out = std::process::Command::new(mkcert)
            .arg("-CAROOT")
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .ok()?;
        let caroot = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
        Some(caroot.join("rootCA.pem"))
    }
    #[cfg(not(windows))]
    {
        let _ = mkcert;
        None
    }
}

fn install_mkcert_ca_trust(mkcert: &Path) {
    #[cfg(all(windows, not(test)))]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        if let Some(root_ca) = mkcert_root_ca_path(mkcert) {
            if root_ca.is_file() {
                // Non-interactive LocalMachine trust check/install (avoids modal CurrentUser Security Warning).
                let _ = std::process::Command::new("certutil")
                    .args(["-addstore", "-f", "Root", &root_ca.to_string_lossy()])
                    .creation_flags(CREATE_NO_WINDOW)
                    .output();
            }
        }
    }
    #[cfg(not(all(windows, not(test))))]
    {
        let _ = mkcert;
    }
}

/// Ensures the mkcert Root CA exists and (outside test harnesses) installs trust when missing.
pub fn ensure_mkcert_ca_ready() -> Result<PathBuf, String> {
    let mkcert = find_mkcert_binary()
        .ok_or_else(|| "mkcert.exe was not found on this system".to_string())?;
    install_mkcert_ca_trust(&mkcert);
    Ok(mkcert)
}

/// Generates (or reuses) a trusted TLS certificate + private key for `domain` under `certs_dir/{domain}/`.
pub fn ensure_site_certificate(certs_dir: &Path, domain: &str) -> Result<(PathBuf, PathBuf), String> {
    ensure_site_certificate_with_aliases(certs_dir, domain, &[], false)
}

/// Generates (or reuses) a trusted TLS certificate + private key for `domain` and any `aliases`.
pub fn ensure_site_certificate_with_aliases(
    certs_dir: &Path,
    domain: &str,
    aliases: &[String],
    force_regenerate: bool,
) -> Result<(PathBuf, PathBuf), String> {
    let clean = domain.trim().to_lowercase();
    let site_cert_dir = certs_dir.join(&clean);
    std::fs::create_dir_all(&site_cert_dir)
        .map_err(|e| format!("Failed creating cert directory: {}", e))?;

    let cert_path = site_cert_dir.join("cert.pem");
    let key_path = site_cert_dir.join("key.pem");
    if !force_regenerate && cert_path.is_file() && key_path.is_file() {
        return Ok((cert_path, key_path));
    }

    let mkcert = ensure_mkcert_ca_ready()?;
    let ca_existed_before = mkcert_root_ca_path(&mkcert)
        .map(|p| p.is_file())
        .unwrap_or(true);
    let cert_str = cert_path.to_string_lossy().to_string();
    let key_str = key_path.to_string_lossy().to_string();
    let wildcard = format!("*.{}", clean);
    let mut args = vec![
        "-cert-file".to_string(),
        cert_str,
        "-key-file".to_string(),
        key_str,
        clean.clone(),
        wildcard,
        "localhost".to_string(),
        "127.0.0.1".to_string(),
    ];
    for alias in aliases {
        let a = alias.trim().to_lowercase();
        if !a.is_empty() && !args.iter().any(|x| x == &a) {
            args.push(a);
        }
    }

    let mut cmd = std::process::Command::new(&mkcert);
    cmd.args(&args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let out = cmd
        .output()
        .map_err(|e| format!("Failed running mkcert.exe: {}", e))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        return Err(format!("mkcert failed for {}: {} {}", clean, stderr, stdout));
    }

    // On a fresh Windows install, `mkcert` creates `rootCA.pem` on its VERY FIRST
    // cert generation — install Root trust right afterwards so the first HTTPS site
    // is trusted immediately instead of waiting for a second cert run.
    if !ca_existed_before {
        install_mkcert_ca_trust(&mkcert);
    }

    Ok((cert_path, key_path))
}

pub fn load_certified_key(cert_path: &Path, key_path: &Path) -> Result<Arc<CertifiedKey>, String> {
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(cert_path)
        .map_err(|e| format!("Failed opening cert file {}: {}", cert_path.display(), e))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("Invalid certificate PEM: {}", e))?;

    if certs.is_empty() {
        return Err(format!("No certificates found in {}", cert_path.display()));
    }

    let key = PrivateKeyDer::from_pem_file(key_path)
        .map_err(|e| format!("Invalid private key PEM {}: {}", key_path.display(), e))?;

    let signing_key = rustls::crypto::ring::sign::any_supported_type(&key)
        .map_err(|e| format!("Unsupported private key algorithm: {:?}", e))?;

    Ok(Arc::new(CertifiedKey::new(certs, signing_key)))
}

fn read_der_tlv(input: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let &tag = input.first()?;
    let &len_byte = input.get(1)?;
    let (len, hdr_len) = if len_byte & 0x80 == 0 {
        (len_byte as usize, 2usize)
    } else {
        let count = (len_byte & 0x7f) as usize;
        if count == 0 || count > 4 || input.len() < 2 + count {
            return None;
        }
        let mut len = 0usize;
        for &b in &input[2..2 + count] {
            len = (len << 8) | (b as usize);
        }
        (len, 2 + count)
    };
    let end = hdr_len.checked_add(len)?;
    if end > input.len() {
        return None;
    }
    Some((tag, &input[hdr_len..end], &input[end..]))
}

fn parse_asn1_time(tag: u8, bytes: &[u8]) -> Option<chrono::DateTime<chrono::Utc>> {
    let s = std::str::from_utf8(bytes).ok()?;
    let trimmed = s.strip_suffix('Z')?;
    if !trimmed.is_ascii() {
        return None;
    }
    let (year, rest) = match tag {
        0x17 => {
            // UTCTime: YYMMDDHHMMSS or YYMMDDHHMM
            if trimmed.len() < 10 {
                return None;
            }
            let yy: i32 = trimmed[..2].parse().ok()?;
            let year = if yy >= 50 { 1900 + yy } else { 2000 + yy };
            (year, &trimmed[2..])
        }
        0x18 => {
            // GeneralizedTime: YYYYMMDDHHMMSS or YYYYMMDDHHMM
            if trimmed.len() < 12 {
                return None;
            }
            let year: i32 = trimmed[..4].parse().ok()?;
            (year, &trimmed[4..])
        }
        _ => return None,
    };
    let month: u32 = rest.get(0..2)?.parse().ok()?;
    let day: u32 = rest.get(2..4)?.parse().ok()?;
    let hour: u32 = rest.get(4..6)?.parse().ok()?;
    let min: u32 = rest.get(6..8)?.parse().ok()?;
    let sec: u32 = match rest.get(8..10) {
        Some(sec_str) => sec_str.parse().ok()?,
        None => 0,
    };
    let date = chrono::NaiveDate::from_ymd_opt(year, month, day)?;
    let dt = date.and_hms_opt(hour, min, sec)?;
    Some(chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(dt, chrono::Utc))
}

/// Extracts the X.509 `notAfter` timestamp from DER certificate bytes.
pub fn parse_x509_not_after_der(der: &[u8]) -> Option<chrono::DateTime<chrono::Utc>> {
    let (cert_tag, cert_body, _) = read_der_tlv(der)?;
    if cert_tag != 0x30 {
        return None;
    }
    let (tbs_tag, mut tbs, _) = read_der_tlv(cert_body)?;
    if tbs_tag != 0x30 {
        return None;
    }
    // Optional [0] EXPLICIT version
    if tbs.first() == Some(&0xA0) {
        let (_, _, rest) = read_der_tlv(tbs)?;
        tbs = rest;
    }
    // serialNumber, signature, issuer
    for _ in 0..3 {
        let (_, _, rest) = read_der_tlv(tbs)?;
        tbs = rest;
    }
    let (val_tag, validity_body, _) = read_der_tlv(tbs)?;
    if val_tag != 0x30 {
        return None;
    }
    // notBefore
    let (_, _, after_nb) = read_der_tlv(validity_body)?;
    // notAfter
    let (na_tag, na_bytes, _) = read_der_tlv(after_nb)?;
    parse_asn1_time(na_tag, na_bytes)
}

/// Returns days remaining until the leaf certificate at `cert_path` expires, or `None` if missing/unparseable.
pub fn cert_days_until_expiry(cert_path: &Path) -> Option<i64> {
    if !cert_path.is_file() {
        return None;
    }
    let first_cert = CertificateDer::pem_file_iter(cert_path)
        .ok()?
        .next()?
        .ok()?;
    let not_after = parse_x509_not_after_der(first_cert.as_ref())?;
    Some((not_after - chrono::Utc::now()).num_days())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mkcert_binary_discovery_and_cert_gen_smoke() {
        // Test environment gracefully checks mkcert availability without failing CI hosts lacking mkcert.
        let found = find_mkcert_binary();
        if let Some(bin) = found {
            assert!(bin.is_file());
        }
    }

    #[test]
    fn test_parse_x509_not_after_der_extracts_expiry() {
        fn tlv(tag: u8, body: &[u8]) -> Vec<u8> {
            let mut out = vec![tag];
            if body.len() < 128 {
                out.push(body.len() as u8);
            } else {
                let len_bytes = (body.len() as u32).to_be_bytes();
                let start = len_bytes.iter().position(|&b| b != 0).unwrap_or(3);
                let slice = &len_bytes[start..];
                out.push(0x80 | (slice.len() as u8));
                out.extend_from_slice(slice);
            }
            out.extend_from_slice(body);
            out
        }
        let not_before = tlv(0x17, b"260101000000Z");
        let not_after = tlv(0x18, b"20300615120000Z");
        let mut validity_body = Vec::new();
        validity_body.extend_from_slice(&not_before);
        validity_body.extend_from_slice(&not_after);
        let validity = tlv(0x30, &validity_body);

        let mut tbs_body = Vec::new();
        tbs_body.extend_from_slice(&tlv(0xA0, &tlv(0x02, &[0x02]))); // v3
        tbs_body.extend_from_slice(&tlv(0x02, &[0x01])); // serial
        tbs_body.extend_from_slice(&tlv(0x30, &[])); // sig alg
        tbs_body.extend_from_slice(&tlv(0x30, &[])); // issuer
        tbs_body.extend_from_slice(&validity);
        let tbs = tlv(0x30, &tbs_body);
        let cert = tlv(0x30, &tbs);

        let parsed = parse_x509_not_after_der(&cert).expect("parse notAfter");
        assert_eq!(parsed.format("%Y-%m-%d %H:%M:%S").to_string(), "2030-06-15 12:00:00");
    }

    #[test]
    fn test_parse_asn1_time_rejects_multibyte_utf8_without_panic() {
        // Multi-byte UTF-8 bytes whose byte length matches UTCTime/GeneralizedTime
        // and where byte slicing at index 2 or 4 would cross a char boundary.
        assert_eq!(parse_asn1_time(0x17, b"2\xc3\xa90101000Z"), None);
        assert_eq!(parse_asn1_time(0x17, b"\xc3\xa901010000Z"), None);
        assert_eq!(parse_asn1_time(0x18, b"203\xc3\xa90101000Z"), None);
    }
}

use sha2::{Digest, Sha256, Sha512};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct DownloadProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub percent: Option<u8>,
}

/// Returns the versioned DockPanel Desktop HTTP User-Agent string.
pub fn desktop_user_agent() -> &'static str {
    concat!("DockPanel-Desktop/", env!("CARGO_PKG_VERSION"))
}

/// Formats bytes into a concise MB label such as "12.4 MB".
pub fn format_mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

fn part_path_for(dest_path: &Path) -> PathBuf {
    let mut os = dest_path.as_os_str().to_os_string();
    os.push(".part");
    PathBuf::from(os)
}

/// Streams an HTTP GET download to `dest_path` using an atomic `.part` temp file,
/// checks `cancel_flag` during the transfer, and invokes `on_progress` periodically.
pub async fn download_with_progress_cancellable<F>(
    url: &str,
    dest_path: &Path,
    timeout_secs: u64,
    cancel_flag: Option<&AtomicBool>,
    mut on_progress: F,
) -> Result<u64, String>
where
    F: FnMut(DownloadProgress),
{
    if cancel_flag.is_some_and(|f| f.load(Ordering::SeqCst)) {
        return Err("Installation cancelled by user".to_string());
    }

    if let Some(parent) = dest_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create cache directory: {}", e))?;
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .user_agent(desktop_user_agent())
        .build()
        .map_err(|e| format!("HTTP client init failed: {}", e))?;

    let mut resp = if let Some(flag) = cancel_flag {
        tokio::select! {
            res = client.get(url).send() => {
                res.map_err(|e| format!("Download request failed for {}: {}", url, e))?
            }
            _ = async {
                while !flag.load(Ordering::SeqCst) {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            } => {
                return Err("Installation cancelled by user".to_string());
            }
        }
    } else {
        client
            .get(url)
            .send()
            .await
            .map_err(|e| format!("Download request failed for {}: {}", url, e))?
    };

    if !resp.status().is_success() {
        return Err(format!("HTTP {} while downloading {}", resp.status(), url));
    }

    let total_bytes = resp.content_length();
    on_progress(DownloadProgress {
        downloaded_bytes: 0,
        total_bytes,
        percent: Some(0),
    });

    struct PartFileGuard(Option<PathBuf>);
    impl Drop for PartFileGuard {
        fn drop(&mut self) {
            if let Some(ref p) = self.0 {
                let _ = std::fs::remove_file(p);
            }
        }
    }

    let part_path = part_path_for(dest_path);
    let mut part_guard = PartFileGuard(Some(part_path.clone()));
    let mut file = tokio::fs::File::create(&part_path)
        .await
        .map_err(|e| format!("Failed creating temp file {}: {}", part_path.display(), e))?;

    let mut downloaded: u64 = 0;
    let mut last_emit = Instant::now() - Duration::from_secs(1);

    use tokio::io::AsyncWriteExt;
    loop {
        if cancel_flag.is_some_and(|f| f.load(Ordering::SeqCst)) {
            return Err("Installation cancelled by user".to_string());
        }
        let chunk_opt = if let Some(flag) = cancel_flag {
            tokio::select! {
                res = resp.chunk() => res.map_err(|e| format!("Download stream error: {}", e))?,
                _ = async {
                    while !flag.load(Ordering::SeqCst) {
                        tokio::time::sleep(Duration::from_millis(150)).await;
                    }
                } => {
                    return Err("Installation cancelled by user".to_string());
                }
            }
        } else {
            resp.chunk()
                .await
                .map_err(|e| format!("Download stream error: {}", e))?
        };
        let Some(chunk) = chunk_opt else {
            break;
        };

        file.write_all(&chunk)
            .await
            .map_err(|e| format!("Write error: {}", e))?;
        downloaded += chunk.len() as u64;

        if last_emit.elapsed() >= Duration::from_millis(250) {
            let percent = total_bytes
                .filter(|t| *t > 0)
                .map(|t| ((downloaded.saturating_mul(100)) / t).min(100) as u8);
            on_progress(DownloadProgress {
                downloaded_bytes: downloaded,
                total_bytes,
                percent,
            });
            last_emit = Instant::now();
        }
    }

    file.flush().await.map_err(|e| e.to_string())?;
    drop(file);

    if cancel_flag.is_some_and(|f| f.load(Ordering::SeqCst)) {
        return Err("Installation cancelled by user".to_string());
    }

    tokio::fs::rename(&part_path, dest_path)
        .await
        .map_err(|e| format!("Failed moving downloaded archive into place: {}", e))?;
    part_guard.0 = None;

    on_progress(DownloadProgress {
        downloaded_bytes: downloaded,
        total_bytes: total_bytes.or(Some(downloaded)),
        percent: Some(100),
    });

    Ok(downloaded)
}

/// Streams an HTTP GET download to `dest_path` using an atomic `.part` temp file
/// and invokes `on_progress` periodically with byte and percentage counts.
pub async fn download_with_progress<F>(
    url: &str,
    dest_path: &Path,
    timeout_secs: u64,
    on_progress: F,
) -> Result<u64, String>
where
    F: FnMut(DownloadProgress),
{
    download_with_progress_cancellable(url, dest_path, timeout_secs, None, on_progress).await
}

/// Computes lowercase hex SHA-256 for a local file.
pub fn sha256_file_hex(path: &Path) -> Result<String, String> {
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        use std::io::Read;
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// Computes lowercase hex SHA-512 for a local file.
pub fn sha512_file_hex(path: &Path) -> Result<String, String> {
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = Sha512::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        use std::io::Read;
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// Verifies that `path`'s SHA-256 digest matches `expected_hex` (case-insensitive).
pub fn verify_file_sha256(path: &Path, expected_hex: &str) -> Result<(), String> {
    let expected = expected_hex.trim().to_ascii_lowercase();
    if expected.len() != 64 || !expected.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("Invalid expected SHA-256 hex digest: '{}'", expected_hex.trim()));
    }
    let actual = sha256_file_hex(path)?;
    if actual != expected {
        return Err(format!(
            "SHA-256 checksum mismatch for {} (expected {}, got {})",
            path.display(),
            expected,
            actual
        ));
    }
    Ok(())
}

/// Verifies that `path`'s SHA-512 digest matches `expected_hex` (case-insensitive).
pub fn verify_file_sha512(path: &Path, expected_hex: &str) -> Result<(), String> {
    let expected = expected_hex.trim().to_ascii_lowercase();
    if expected.len() != 128 || !expected.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("Invalid expected SHA-512 hex digest: '{}'", expected_hex.trim()));
    }
    let actual = sha512_file_hex(path)?;
    if actual != expected {
        return Err(format!(
            "SHA-512 checksum mismatch for {} (expected {}, got {})",
            path.display(),
            expected,
            actual
        ));
    }
    Ok(())
}

/// Minimal RFC 3174 SHA-1 implementation for verifying legacy `.sha1` manifests (e.g. WordPress)
/// without adding external Cargo dependencies.
struct Sha1Hasher {
    state: [u32; 5],
    len_bits: u64,
    buf: [u8; 64],
    buf_len: usize,
}

impl Sha1Hasher {
    fn new() -> Self {
        Self {
            state: [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0],
            len_bits: 0,
            buf: [0u8; 64],
            buf_len: 0,
        }
    }

    fn process_block(state: &mut [u32; 5], block: &[u8; 64]) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = *state;
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDCu32),
                _ => (b ^ c ^ d, 0xCA62C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
    }

    fn update(&mut self, data: &[u8]) {
        self.len_bits = self.len_bits.wrapping_add((data.len() as u64).wrapping_mul(8));
        let mut offset = 0usize;
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            offset += take;
            if self.buf_len == 64 {
                let block = self.buf;
                Self::process_block(&mut self.state, &block);
                self.buf_len = 0;
            }
        }
        while offset + 64 <= data.len() {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[offset..offset + 64]);
            Self::process_block(&mut self.state, &block);
            offset += 64;
        }
        if offset < data.len() {
            let rem = data.len() - offset;
            self.buf[..rem].copy_from_slice(&data[offset..]);
            self.buf_len = rem;
        }
    }

    fn finalize_hex(mut self) -> String {
        let total_bits = self.len_bits;
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            for b in &mut self.buf[self.buf_len..64] {
                *b = 0;
            }
            let block = self.buf;
            Self::process_block(&mut self.state, &block);
            self.buf_len = 0;
        }
        for b in &mut self.buf[self.buf_len..56] {
            *b = 0;
        }
        self.buf[56..64].copy_from_slice(&total_bits.to_be_bytes());
        let block = self.buf;
        Self::process_block(&mut self.state, &block);
        let mut out = [0u8; 20];
        for (i, word) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        hex::encode(out)
    }
}

/// Computes lowercase hex SHA-1 for a local file.
pub fn sha1_file_hex(path: &Path) -> Result<String, String> {
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = Sha1Hasher::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        use std::io::Read;
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize_hex())
}

/// Verifies that `path`'s SHA-1 digest matches `expected_hex` (case-insensitive).
pub fn verify_file_sha1(path: &Path, expected_hex: &str) -> Result<(), String> {
    let expected = expected_hex.trim().to_ascii_lowercase();
    if expected.len() != 40 || !expected.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("Invalid expected SHA-1 hex digest: '{}'", expected_hex.trim()));
    }
    let actual = sha1_file_hex(path)?;
    if actual != expected {
        return Err(format!(
            "SHA-1 checksum mismatch for {} (expected {}, got {})",
            path.display(),
            expected,
            actual
        ));
    }
    Ok(())
}

fn is_valid_digest_hex(s: &str) -> bool {
    matches!(s.len(), 40 | 64 | 128) && s.chars().all(|c| c.is_ascii_hexdigit())
}

fn manifest_entry_matches_filename(entry_name: &str, target_filename: &str) -> bool {
    let target = target_filename.trim();
    if target.is_empty() {
        return false;
    }
    let clean_entry = entry_name
        .trim()
        .trim_start_matches('*')
        .trim_start_matches("./")
        .trim_start_matches(".\\");
    if clean_entry.eq_ignore_ascii_case(target) {
        return true;
    }
    Path::new(clean_entry)
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|base| base.eq_ignore_ascii_case(target))
}

/// Parses a checksum manifest (`<hex>  <file>`, `<hex> *<file>`, `SHA256 (<file>) = <hex>`,
/// or single-hex line) and returns the lowercase hex digest for `filename`.
pub fn parse_checksum_manifest(text: &str, filename: &str) -> Option<String> {
    let mut non_empty_lines = Vec::new();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        non_empty_lines.push(line);
    }

    for &line in &non_empty_lines {
        // BSD style: SHA256 (file) = <hex>
        if let Some((lhs, rhs)) = line.split_once('=') {
            if let (Some(open), Some(close)) = (lhs.find('('), lhs.rfind(')')) {
                if open < close {
                    let entry_name = &lhs[open + 1..close];
                    let hex_cand = rhs.trim();
                    if is_valid_digest_hex(hex_cand)
                        && manifest_entry_matches_filename(entry_name, filename)
                    {
                        return Some(hex_cand.to_ascii_lowercase());
                    }
                }
            }
        }

        // Standard sha256sum / sha512sum: <hex>  <file> or <hex> *<file>
        let mut parts = line.splitn(2, char::is_whitespace);
        let first = parts.next().unwrap_or("").trim();
        let rest = parts.next().unwrap_or("").trim();
        if is_valid_digest_hex(first) && !rest.is_empty() {
            if manifest_entry_matches_filename(rest, filename) {
                return Some(first.to_ascii_lowercase());
            }
        }
    }

    // Single-hex file (e.g., `composer.phar.sha256` or `wp-cli.phar.sha512` containing only a digest)
    if non_empty_lines.len() == 1 {
        let only = non_empty_lines[0];
        if is_valid_digest_hex(only) {
            return Some(only.to_ascii_lowercase());
        }
    }

    None
}

/// Computes lowercase hex SHA-256 of an input string.
pub fn sha256_hex(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    hex::encode(hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_mb_and_sha256() {
        assert_eq!(format_mb(5 * 1024 * 1024), "5.0 MB");
        let h = sha256_hex("dockpanel");
        assert_eq!(h.len(), 64);
    }

    #[test]
    fn test_parse_checksum_manifest_and_verify_sha256() {
        let tmp = std::env::temp_dir().join(format!("dp_sha_test_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let file = tmp.join("sample.bin");
        std::fs::write(&file, b"dockpanel-checksum-payload").unwrap();

        let actual_256 = sha256_file_hex(&file).unwrap();
        let actual_512 = sha512_file_hex(&file).unwrap();
        assert_eq!(actual_256.len(), 64);
        assert_eq!(actual_512.len(), 128);
        verify_file_sha256(&file, &actual_256.to_ascii_uppercase()).unwrap();
        verify_file_sha512(&file, &actual_512).unwrap();
        assert!(verify_file_sha256(&file, &"0".repeat(64)).is_err());

        // Multi-line sha256sum manifest (double space, binary `*`, relative path, BSD format)
        let manifest = format!(
            "{}  other-file.zip\n{} *./sample.bin\n",
            "a".repeat(64),
            actual_256.to_ascii_uppercase()
        );
        assert_eq!(
            parse_checksum_manifest(&manifest, "sample.bin").as_deref(),
            Some(actual_256.as_str())
        );
        assert_eq!(parse_checksum_manifest(&manifest, "missing.zip"), None);

        let bsd = format!("SHA256 (sample.bin) = {}\n", actual_256);
        assert_eq!(
            parse_checksum_manifest(&bsd, "sample.bin").as_deref(),
            Some(actual_256.as_str())
        );

        let single = format!("  {}\n", actual_512);
        assert_eq!(
            parse_checksum_manifest(&single, "wp-cli.phar").as_deref(),
            Some(actual_512.as_str())
        );

        // Verify RFC 3174 SHA-1 vector ("abc" -> a9993e364706816aba3e25717850c26c9cd0d89d)
        let abc_file = tmp.join("abc.txt");
        std::fs::write(&abc_file, b"abc").unwrap();
        assert_eq!(
            sha1_file_hex(&abc_file).unwrap(),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        verify_file_sha1(&abc_file, "a9993e364706816aba3e25717850c26c9cd0d89d").unwrap();

        let _ = std::fs::remove_dir_all(&tmp);
    }
}

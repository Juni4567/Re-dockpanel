use dockpanel_runtime::{
    agent_skill_path, build_mariadb_client_args, detect_shim_role, dockpanel_root_dir,
    normalize_php_version_token, read_api_token, read_manifest, resolve_php_for_invocation,
    runtime_manifest_path, RuntimeManifest, SiteRuntimeEntry,
};
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

pub const EXIT_OK: i32 = 0;
pub const EXIT_ERROR: i32 = 1;
pub const EXIT_USAGE: i32 = 2;
pub const EXIT_UNREACHABLE: i32 = 3;
pub const EXIT_NOT_FOUND: i32 = 4;

pub const EMBEDDED_SKILL_MD: &str = include_str!("../../../skills/dockpanel-cli/SKILL.md");

#[derive(Debug, Clone)]
pub struct CliError {
    pub message: String,
    pub code: &'static str,
    pub exit_code: i32,
}

impl CliError {
    fn runtime(msg: impl Into<String>) -> Self {
        Self {
            message: msg.into(),
            code: "runtime_error",
            exit_code: EXIT_ERROR,
        }
    }

    fn usage(msg: impl Into<String>) -> Self {
        Self {
            message: msg.into(),
            code: "invalid_usage",
            exit_code: EXIT_USAGE,
        }
    }

    fn unreachable(msg: impl Into<String>) -> Self {
        Self {
            message: msg.into(),
            code: "desktop_unreachable",
            exit_code: EXIT_UNREACHABLE,
        }
    }

    fn not_found(msg: impl Into<String>) -> Self {
        Self {
            message: msg.into(),
            code: "not_found",
            exit_code: EXIT_NOT_FOUND,
        }
    }
}

fn http_client() -> Result<&'static reqwest::blocking::Client, CliError> {
    static CLIENT: OnceLock<Result<reqwest::blocking::Client, String>> = OnceLock::new();
    let res = CLIENT.get_or_init(|| {
        reqwest::blocking::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(3))
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .map_err(|e| format!("HTTP client error: {e}"))
    });
    res.as_ref().map_err(|e| CliError::runtime(e.clone()))
}

fn manifest_root_dir(manifest: &RuntimeManifest) -> PathBuf {
    if !manifest.dockpanel_dir.trim().is_empty() {
        PathBuf::from(&manifest.dockpanel_dir)
    } else {
        dockpanel_root_dir()
    }
}

fn load_runtime_manifest() -> Result<RuntimeManifest, CliError> {
    let root = dockpanel_root_dir();
    let path = runtime_manifest_path(&root);
    read_manifest(&path).map_err(|e| {
        CliError::unreachable(format!(
            "{}\nLaunch DockPanel Desktop once to generate {}.",
            e,
            path.display()
        ))
    })
}

pub fn build_mcp_config_snippet(cli_path: &str) -> Value {
    json!({
        "mcpServers": {
            "dockpanel": {
                "command": cli_path,
                "args": ["mcp"]
            }
        }
    })
}

fn spawn_inherit_and_exit(bin: &str, args: &[String], cwd: Option<&Path>) -> i32 {
    #[cfg(windows)]
    let mut cmd = {
        let lower = bin.to_ascii_lowercase();
        if lower.ends_with(".cmd") || lower.ends_with(".bat") {
            let mut c = Command::new("cmd.exe");
            c.arg("/C").arg(bin).args(args);
            c
        } else {
            let mut c = Command::new(bin);
            c.args(args);
            c
        }
    };
    #[cfg(not(windows))]
    let mut cmd = {
        let mut c = Command::new(bin);
        c.args(args);
        c
    };
    if let Some(bin_dir) = Path::new(bin).parent().filter(|p| !p.as_os_str().is_empty()) {
        let current_path = std::env::var("PATH").unwrap_or_default();
        let sep = if cfg!(windows) { ";" } else { ":" };
        cmd.env("PATH", format!("{}{sep}{current_path}", bin_dir.to_string_lossy()));
    }
    cmd.stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    match cmd.status() {
        Ok(status) => status.code().unwrap_or(1),
        Err(e) => {
            eprintln!("dockpanel: failed executing '{}': {}", bin, e);
            127
        }
    }
}

fn run_capture(
    bin: &str,
    args: &[String],
    cwd: Option<&Path>,
) -> Result<(String, String, i32), CliError> {
    let mut cmd = Command::new(bin);
    cmd.args(args);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let out = cmd
        .output()
        .map_err(|e| CliError::runtime(format!("Failed executing '{}': {}", bin, e)))?;
    Ok((
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
        out.status.code().unwrap_or(1),
    ))
}

fn exec_php(
    manifest: &RuntimeManifest,
    explicit_version: Option<&str>,
    args: &[String],
    cwd: Option<&Path>,
    capture: bool,
) -> Result<(String, String, i32), CliError> {
    let env_ver = std::env::var("DOCKPANEL_PHP_VERSION").ok();
    let entry = resolve_php_for_invocation(manifest, explicit_version, env_ver.as_deref(), cwd)
        .ok_or_else(|| {
            CliError::not_found(
                "No matching PHP version installed. Install PHP from DockPanel Desktop -> Settings -> PHP & Services.",
            )
        })?;
    if !Path::new(&entry.php_exe).is_file() {
        return Err(CliError::not_found(format!(
            "PHP binary missing at '{}'",
            entry.php_exe
        )));
    }
    if capture {
        run_capture(&entry.php_exe, args, cwd)
    } else {
        Ok((
            String::new(),
            String::new(),
            spawn_inherit_and_exit(&entry.php_exe, args, cwd),
        ))
    }
}

fn exec_mariadb_client(
    manifest: &RuntimeManifest,
    is_dump: bool,
    args: &[String],
    capture: bool,
) -> Result<(String, String, i32), CliError> {
    let bin = if is_dump {
        manifest.mariadb.dump_bin.as_deref()
    } else {
        manifest.mariadb.client_bin.as_deref()
    }
    .ok_or_else(|| {
        CliError::not_found(
            "MariaDB client binary is not configured. Install MariaDB from DockPanel Desktop -> Settings -> PHP & Services.",
        )
    })?;
    if !Path::new(bin).is_file() {
        return Err(CliError::not_found(format!(
            "MariaDB binary not found at '{}'",
            bin
        )));
    }
    let full_args = build_mariadb_client_args(manifest, args);
    if capture {
        run_capture(bin, &full_args, None)
    } else {
        Ok((
            String::new(),
            String::new(),
            spawn_inherit_and_exit(bin, &full_args, None),
        ))
    }
}

fn is_safe_url_path_segment(seg: &str) -> bool {
    !seg.is_empty()
        && seg.len() <= 253
        && !seg.contains("..")
        && seg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
}

fn url_encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

fn call_desktop_api(
    manifest: &RuntimeManifest,
    method: reqwest::Method,
    path: &str,
    body: Option<Value>,
) -> Result<Value, CliError> {
    let api_url = manifest.api_url.as_deref().ok_or_else(|| {
        CliError::unreachable(
            "DockPanel Desktop is not currently running (api_url unset in runtime.json).",
        )
    })?;
    let url = format!(
        "{}/{}",
        api_url.trim_end_matches('/'),
        path.trim_start_matches('/')
    );
    let client = http_client()?;
    let mut req = client.request(method, &url);
    let token_root = manifest_root_dir(manifest);
    if let Some(token) = read_api_token(&token_root) {
        req = req.header("Authorization", format!("Bearer {}", token));
    }
    if let Some(payload) = body {
        req = req.json(&payload);
    }
    let resp = req.send().map_err(|e| {
        CliError::unreachable(format!(
            "Failed connecting to DockPanel Desktop ({}): {}",
            url, e
        ))
    })?;
    let status = resp.status();
    let text = resp
        .text()
        .map_err(|e| CliError::runtime(format!("Failed reading API response ({}): {}", status, e)))?;
    let val: Value = if text.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(&text).unwrap_or_else(|_| json!({ "raw": text }))
    };
    if !status.is_success() {
        let msg = val
            .get("error")
            .and_then(|v| v.as_str())
            .or_else(|| val.get("message").and_then(|v| v.as_str()))
            .unwrap_or("DockPanel Desktop API error");
        let code_num = status.as_u16();
        return Err(match code_num {
            404 => CliError::not_found(format!("HTTP 404: {msg}")),
            400 | 409 | 422 => CliError {
                message: format!("HTTP {code_num}: {msg}"),
                code: "validation_error",
                exit_code: EXIT_USAGE,
            },
            _ => CliError {
                message: format!("HTTP {code_num}: {msg}"),
                code: "api_error",
                exit_code: EXIT_ERROR,
            },
        });
    }
    Ok(val)
}

fn resolve_site<'a>(manifest: &'a RuntimeManifest, selector: &str) -> Option<&'a SiteRuntimeEntry> {
    let clean = selector.trim().to_ascii_lowercase();
    manifest
        .sites
        .iter()
        .find(|s| s.id == selector || s.domain.to_ascii_lowercase() == clean)
}

fn resolve_site_id(manifest: &RuntimeManifest, selector: &str) -> Result<String, CliError> {
    if let Some(s) = resolve_site(manifest, selector) {
        return Ok(s.id.clone());
    }
    // Check live Desktop API in case runtime.json hasn't flushed a brand-new site yet
    if let Ok(Value::Array(sites)) = call_desktop_api(manifest, reqwest::Method::GET, "/sites", None)
    {
        let clean = selector.trim().to_ascii_lowercase();
        for site in sites {
            let id = site.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let domain = site.get("domain").and_then(|v| v.as_str()).unwrap_or("");
            if !id.is_empty() && (id == selector || domain.to_ascii_lowercase() == clean) {
                return Ok(id.to_string());
            }
        }
    }
    Err(CliError::not_found(format!(
        "Site '{}' not found in runtime manifest or running DockPanel Desktop",
        selector
    )))
}

fn resolve_database_id_via_api(
    manifest: &RuntimeManifest,
    database: Option<&str>,
    site: Option<&str>,
) -> Result<Option<String>, CliError> {
    let dbs = match call_desktop_api(manifest, reqwest::Method::GET, "/databases", None) {
        Ok(Value::Array(list)) => list,
        Ok(_) => return Ok(None),
        Err(e) if e.exit_code == EXIT_UNREACHABLE => return Ok(None),
        Err(e) => return Err(e),
    };
    if let Some(db_sel) = database.map(str::trim).filter(|s| !s.is_empty()) {
        for item in &dbs {
            let id = item.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let name = item.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if id == db_sel || name.eq_ignore_ascii_case(db_sel) {
                return Ok(Some(id.to_string()));
            }
        }
    }
    if let Some(site_sel) = site.map(str::trim).filter(|s| !s.is_empty()) {
        let site_id = resolve_site(manifest, site_sel).map(|s| s.id.as_str());
        let site_db = resolve_site(manifest, site_sel).and_then(|s| s.db_name.as_deref());
        for item in &dbs {
            let id = item.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let name = item.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let item_site_id = item.get("site_id").and_then(|v| v.as_str());
            if site_id.is_some() && (item_site_id == site_id || id == format!("wp:{}", site_id.unwrap()))
            {
                return Ok(Some(id.to_string()));
            }
            if let Some(expected_db) = site_db {
                if name.eq_ignore_ascii_case(expected_db) {
                    return Ok(Some(id.to_string()));
                }
            }
        }
    }
    Ok(None)
}

fn query_sqlite_via_php(
    manifest: &RuntimeManifest,
    sqlite_path: &Path,
    sql: &str,
) -> Result<Value, CliError> {
    let php_script = r#"
$dbPath = $argv[1];
$sql = $argv[2];
$pdo = new PDO('sqlite:' . $dbPath, null, null, [PDO::ATTR_ERRMODE => PDO::ERRMODE_EXCEPTION]);
$stmt = $pdo->query($sql);
if ($stmt === false) { echo json_encode(['columns' => [], 'rows' => [], 'row_count' => 0]); exit(0); }
$cols = [];
for ($i = 0; $i < $stmt->columnCount(); $i++) { $m = $stmt->getColumnMeta($i); $cols[] = $m['name'] ?? ('col_' . $i); }
$rows = $stmt->fetchAll(PDO::FETCH_NUM);
echo json_encode(['columns' => $cols, 'rows' => $rows, 'row_count' => count($rows)], JSON_UNESCAPED_SLASHES);
"#;
    let args = vec![
        "-r".to_string(),
        php_script.trim().to_string(),
        sqlite_path.to_string_lossy().to_string(),
        sql.to_string(),
    ];
    let (stdout, stderr, code) = exec_php(manifest, None, &args, None, true)?;
    if code != 0 {
        return Err(CliError::runtime(if stderr.trim().is_empty() {
            stdout
        } else {
            stderr
        }));
    }
    serde_json::from_str(&stdout).map_err(|e| CliError::runtime(format!("Invalid SQLite JSON: {e}")))
}

fn run_mariadb_query_raw(
    manifest: &RuntimeManifest,
    database: Option<&str>,
    sql: &str,
) -> Result<String, CliError> {
    let mut args = vec![
        "--batch".to_string(),
        "--raw".to_string(),
        "--default-character-set=utf8mb4".to_string(),
    ];
    if let Some(db) = database.filter(|d| !d.trim().is_empty()) {
        args.push(db.trim().to_string());
    }
    args.push("-e".to_string());
    args.push(sql.to_string());
    let (stdout, stderr, code) = exec_mariadb_client(manifest, false, &args, true)?;
    if code != 0 {
        return Err(CliError::runtime(if stderr.trim().is_empty() {
            stdout
        } else {
            stderr
        }));
    }
    Ok(stdout)
}

fn tsv_to_query_json(tsv: &str) -> Value {
    let mut lines = tsv.lines();
    let Some(header_line) = lines.next() else {
        return json!({ "columns": [], "rows": [], "row_count": 0 });
    };
    let columns: Vec<String> = header_line.split('\t').map(String::from).collect();
    let rows: Vec<Vec<String>> = lines
        .filter(|l| !l.is_empty())
        .map(|l| l.split('\t').map(String::from).collect())
        .collect();
    json!({
        "columns": columns,
        "rows": rows,
        "row_count": rows.len()
    })
}

fn execute_db_query_structured(
    manifest: &RuntimeManifest,
    database: Option<&str>,
    site: Option<&str>,
    sql: &str,
) -> Result<Value, CliError> {
    // 1. Prefer Desktop API's native Rust rusqlite / pooled mysql engine when Desktop is running
    if let Ok(Some(db_id)) = resolve_database_id_via_api(manifest, database, site) {
        let encoded = url_encode_query(&db_id);
        return call_desktop_api(
            manifest,
            reqwest::Method::POST,
            &format!("/databases/{encoded}/query"),
            Some(json!({ "sql": sql })),
        );
    }

    // 2. Standalone fallback when Desktop API is offline
    if let Some(site_ref) = site {
        if let Some(s) = resolve_site(manifest, site_ref) {
            let sqlite_file = Path::new(&s.document_root)
                .join("wp-content")
                .join("database")
                .join(".ht.sqlite");
            if sqlite_file.is_file() {
                return query_sqlite_via_php(manifest, &sqlite_file, sql);
            }
            if let Some(db_name) = database.or(s.db_name.as_deref()) {
                let raw = run_mariadb_query_raw(manifest, Some(db_name), sql)?;
                return Ok(tsv_to_query_json(&raw));
            }
        }
    }
    let raw = run_mariadb_query_raw(manifest, database, sql)?;
    Ok(tsv_to_query_json(&raw))
}

fn list_databases_structured(manifest: &RuntimeManifest) -> Result<Value, CliError> {
    if let Ok(val) = call_desktop_api(manifest, reqwest::Method::GET, "/databases", None) {
        return Ok(json!({
            "source": "api",
            "databases": val
        }));
    }
    let sqlite_sites: Vec<Value> = manifest
        .sites
        .iter()
        .filter_map(|s| {
            let sq = Path::new(&s.document_root).join("wp-content/database/.ht.sqlite");
            if sq.is_file() {
                Some(json!({
                    "site_id": s.id,
                    "domain": s.domain,
                    "engine": "sqlite",
                    "sqlite_path": sq.to_string_lossy()
                }))
            } else {
                None
            }
        })
        .collect();
    let mdb_dbs = run_mariadb_query_raw(manifest, None, "SHOW DATABASES;")
        .map(|out| {
            out.lines()
                .skip(1)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Ok(json!({
        "source": "standalone",
        "mariadb_host": manifest.mariadb.host,
        "mariadb_port": manifest.mariadb.port,
        "mariadb_databases": mdb_dbs,
        "sqlite_sites": sqlite_sites
    }))
}

fn db_tables_structured(
    manifest: &RuntimeManifest,
    database: Option<&str>,
    site: Option<&str>,
) -> Result<Value, CliError> {
    if let Ok(Some(db_id)) = resolve_database_id_via_api(manifest, database, site) {
        let encoded = url_encode_query(&db_id);
        return call_desktop_api(
            manifest,
            reqwest::Method::GET,
            &format!("/databases/{encoded}/tables"),
            None,
        );
    }
    if let Some(site_ref) = site {
        if let Some(s) = resolve_site(manifest, site_ref) {
            let sq = Path::new(&s.document_root).join("wp-content/database/.ht.sqlite");
            if sq.is_file() {
                return query_sqlite_via_php(
                    manifest,
                    &sq,
                    "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
                );
            }
            if let Some(db_name) = database.or(s.db_name.as_deref()) {
                let raw = run_mariadb_query_raw(manifest, Some(db_name), "SHOW TABLES;")?;
                return Ok(tsv_to_query_json(&raw));
            }
        }
    }
    let Some(db_name) = database else {
        return Err(CliError::usage(
            "Provide --db <name> or --site <domain|id> for 'db tables'",
        ));
    };
    let raw = run_mariadb_query_raw(manifest, Some(db_name), "SHOW TABLES;")?;
    Ok(tsv_to_query_json(&raw))
}

fn db_health_structured(
    manifest: &RuntimeManifest,
    database: Option<&str>,
    site: Option<&str>,
) -> Result<Value, CliError> {
    let db_id = resolve_database_id_via_api(manifest, database, site)?.ok_or_else(|| {
        if manifest.api_url.is_none() {
            CliError::unreachable("DockPanel Desktop must be running for 'db health'")
        } else {
            CliError::not_found("Database not found for 'db health'; check 'dockpanel db list --json'")
        }
    })?;
    let encoded = url_encode_query(&db_id);
    call_desktop_api(
        manifest,
        reqwest::Method::GET,
        &format!("/databases/{encoded}/health"),
        None,
    )
}

fn run_doctor_report(manifest_opt: Option<&RuntimeManifest>, root: &Path) -> (Value, i32) {
    let manifest_path = runtime_manifest_path(root);
    let mut checks: Vec<Value> = Vec::new();
    let mut hints: Vec<String> = Vec::new();
    let mut has_error = false;
    let mut api_unreachable = false;

    let Some(manifest) = manifest_opt else {
        checks.push(json!({
            "name": "runtime_manifest",
            "status": "fail",
            "detail": format!("Missing or unreadable {}", manifest_path.display())
        }));
        hints.push("Launch DockPanel Desktop once to initialize ~/DockPanel/runtime.json".to_string());
        return (
            json!({
                "healthy": false,
                "runtime_manifest_path": manifest_path.to_string_lossy(),
                "checks": checks,
                "hints": hints
            }),
            EXIT_UNREACHABLE,
        );
    };

    checks.push(json!({
        "name": "runtime_manifest",
        "status": "ok",
        "detail": format!("schema v{}, updated {}", manifest.schema_version, manifest.updated_at)
    }));

    let eff_root = manifest_root_dir(manifest);
    let has_token = read_api_token(&eff_root).is_some();
    checks.push(json!({
        "name": "api_token",
        "status": if has_token { "ok" } else { "warn" },
        "detail": if has_token { "API bearer token available" } else { "No .api-token or DOCKPANEL_API_TOKEN found" }
    }));

    match call_desktop_api(manifest, reqwest::Method::GET, "/health", None) {
        Ok(health) => {
            checks.push(json!({
                "name": "desktop_api",
                "status": "ok",
                "url": manifest.api_url,
                "detail": health
            }));
        }
        Err(e) => {
            api_unreachable = true;
            has_error = true;
            checks.push(json!({
                "name": "desktop_api",
                "status": "fail",
                "url": manifest.api_url,
                "detail": e.message
            }));
            hints.push("Start DockPanel Desktop so local API & site router are active.".to_string());
        }
    }

    let shims_exists = !manifest.shims_dir.is_empty() && Path::new(&manifest.shims_dir).is_dir();
    checks.push(json!({
        "name": "shims_and_path",
        "status": if shims_exists && manifest.path_exposed { "ok" } else { "warn" },
        "shims_dir": manifest.shims_dir,
        "path_exposed": manifest.path_exposed
    }));
    if !manifest.path_exposed {
        hints.push("Enable 'Expose PHP & MariaDB to PATH' in DockPanel Desktop Settings for direct shims.".to_string());
    }

    let missing_php: Vec<String> = manifest
        .php
        .iter()
        .filter(|(_, entry)| !Path::new(&entry.php_exe).is_file())
        .map(|(v, entry)| format!("{v} ({})", entry.php_exe))
        .collect();
    if !missing_php.is_empty() {
        has_error = true;
    }
    checks.push(json!({
        "name": "php_runtimes",
        "status": if manifest.php.is_empty() { "warn" } else if missing_php.is_empty() { "ok" } else { "fail" },
        "default": manifest.default_php_version,
        "installed_count": manifest.php.len(),
        "missing_binaries": missing_php
    }));

    let mdb_client_ok = manifest
        .mariadb
        .client_bin
        .as_deref()
        .map(|p| Path::new(p).is_file())
        .unwrap_or(false);
    let mdb_dump_ok = manifest
        .mariadb
        .dump_bin
        .as_deref()
        .map(|p| Path::new(p).is_file())
        .unwrap_or(false);
    checks.push(json!({
        "name": "mariadb",
        "status": if !manifest.mariadb.installed { "warn" } else if manifest.mariadb.running && mdb_client_ok { "ok" } else { "warn" },
        "installed": manifest.mariadb.installed,
        "running": manifest.mariadb.running,
        "port": manifest.mariadb.port,
        "client_bin_ok": mdb_client_ok,
        "dump_bin_ok": mdb_dump_ok
    }));

    let missing_roots: Vec<String> = manifest
        .sites
        .iter()
        .filter(|s| !Path::new(&s.document_root).is_dir())
        .map(|s| format!("{} ({})", s.domain, s.document_root))
        .collect();
    checks.push(json!({
        "name": "sites",
        "status": if missing_roots.is_empty() { "ok" } else { "warn" },
        "registered_count": manifest.sites.len(),
        "missing_document_roots": missing_roots
    }));

    let skill_path = agent_skill_path(&eff_root);
    checks.push(json!({
        "name": "agent_skill",
        "status": if skill_path.is_file() { "ok" } else { "warn" },
        "path": skill_path.to_string_lossy()
    }));

    let exit_code = if api_unreachable {
        EXIT_UNREACHABLE
    } else if has_error {
        EXIT_ERROR
    } else {
        EXIT_OK
    };

    (
        json!({
            "healthy": !has_error,
            "runtime_manifest_path": manifest_path.to_string_lossy(),
            "checks": checks,
            "hints": hints
        }),
        exit_code,
    )
}

fn call_wp_cli_api(
    manifest: &RuntimeManifest,
    site_ref: &str,
    command: &str,
) -> Result<Value, CliError> {
    let site_id = resolve_site_id(manifest, site_ref)?;
    if !is_safe_url_path_segment(&site_id) {
        return Err(CliError::usage(format!(
            "Invalid site identifier '{}'",
            site_ref
        )));
    }
    call_desktop_api(
        manifest,
        reqwest::Method::POST,
        &format!("/sites/{site_id}/wordpress/cli"),
        Some(json!({ "command": command })),
    )
}

pub fn mcp_tool_definitions() -> Value {
    json!([
        {
            "name": "get_runtime_env",
            "description": "Return redacted DockPanel Desktop runtime environment (installed PHP versions/binaries, MariaDB host/port/user/client paths, SHIMs dir, and registered local sites).",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        },
        {
            "name": "doctor",
            "description": "Run full environment diagnostics (runtime.json, Desktop API /health, PHP binaries, MariaDB daemon/client, shims PATH exposure, site document roots, SKILL.md).",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        },
        {
            "name": "list_php_versions",
            "description": "List all installed local PHP versions and executable/php.ini paths managed by DockPanel Desktop.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        },
        {
            "name": "run_php",
            "description": "Execute PHP code or a PHP script using a specific DockPanel PHP version (e.g. '8.3') or auto-resolved from working directory/.php-version/site.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "version": { "type": "string", "description": "Optional PHP major.minor version like '8.3' or '8.1'" },
                    "code": { "type": "string", "description": "Inline PHP code to pass to -r (without <?php tag)" },
                    "file": { "type": "string", "description": "Path to a PHP file to execute" },
                    "args": { "type": "array", "items": { "type": "string" }, "description": "Extra CLI arguments" },
                    "cwd": { "type": "string", "description": "Optional working directory" }
                }
            }
        },
        {
            "name": "list_sites",
            "description": "List registered local DockPanel websites, their domains, URLs, PHP versions, document roots, and DB names.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        },
        {
            "name": "site_info",
            "description": "Return detailed site configuration and live health summary for a local DockPanel site.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "site": { "type": "string", "description": "Site domain (e.g. 'demo.test') or site ID" }
                },
                "required": ["site"]
            }
        },
        {
            "name": "site_action",
            "description": "Start or stop a local DockPanel website via the running DockPanel Desktop API.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "site": { "type": "string", "description": "Site domain or site ID" },
                    "action": { "type": "string", "enum": ["start", "stop"], "description": "Lifecycle action to run" }
                },
                "required": ["site", "action"]
            }
        },
        {
            "name": "site_logs",
            "description": "Read recent access, error, or PHP log lines for a local DockPanel website.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "site": { "type": "string", "description": "Site domain or site ID" },
                    "type": { "type": "string", "enum": ["access", "error", "php"], "description": "Log stream type (default 'error')" },
                    "lines": { "type": "integer", "description": "Max lines to return (1..5000, default 100)" },
                    "filter": { "type": "string", "description": "Optional substring filter" }
                },
                "required": ["site"]
            }
        },
        {
            "name": "list_databases",
            "description": "List MariaDB databases on the active local instance plus any per-site SQLite databases.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        },
        {
            "name": "query_database",
            "description": "Run a SQL query against a local MariaDB database or a site's SQLite database.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "database": { "type": "string", "description": "MariaDB database name or Desktop database ID" },
                    "site": { "type": "string", "description": "Optional site domain or ID (uses site's WP DB or SQLite)" },
                    "sql": { "type": "string", "description": "SQL statement to execute" }
                },
                "required": ["sql"]
            }
        },
        {
            "name": "db_health",
            "description": "Inspect database health, table sizes, fragmentation, integrity check, and WordPress bloat metrics.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "database": { "type": "string", "description": "Database ID or name" },
                    "site": { "type": "string", "description": "Site domain or ID whose database to inspect" }
                }
            }
        },
        {
            "name": "wp_info",
            "description": "Return WordPress installation overview (core version, DB engine, table prefix, active theme, plugin/theme counts).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "site": { "type": "string", "description": "Site domain or site ID" }
                },
                "required": ["site"]
            }
        },
        {
            "name": "wp_security_check",
            "description": "Run WordPress hardening & security posture audit (debug mode, file editing, XML-RPC, uploads PHP execution, table prefix).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "site": { "type": "string", "description": "Site domain or site ID" }
                },
                "required": ["site"]
            }
        },
        {
            "name": "wp_vuln_scan",
            "description": "Run live vulnerability scan across installed WordPress core, plugins, and themes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "site": { "type": "string", "description": "Site domain or site ID" }
                },
                "required": ["site"]
            }
        },
        {
            "name": "wp_debug_log",
            "description": "Read recent lines from a WordPress site's wp-content/debug.log file.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "site": { "type": "string", "description": "Site domain or site ID" },
                    "lines": { "type": "integer", "description": "Number of trailing lines (default 200)" }
                },
                "required": ["site"]
            }
        },
        {
            "name": "wp_cli",
            "description": "Execute a WP-CLI command against a registered WordPress site via running DockPanel Desktop.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "site": { "type": "string", "description": "Site domain or site ID" },
                    "command": { "type": "string", "description": "WP-CLI command without leading 'wp' (e.g. 'plugin list')" }
                },
                "required": ["site", "command"]
            }
        },
        {
            "name": "diagnose_request",
            "description": "Closed-loop diagnostic: send an HTTP request to a local site and return exact status, latency, headers, body excerpt, and any PHP/worker errors produced during that exact request window.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "site": { "type": "string", "description": "Site domain or ID" },
                    "path": { "type": "string", "description": "Request path (default '/')" },
                    "method": { "type": "string", "description": "HTTP method (default 'GET')" },
                    "body": { "type": "string", "description": "Optional request body" }
                },
                "required": ["site"]
            }
        },
        {
            "name": "safe_checkpoint",
            "description": "Create a local files+DB rollback checkpoint archive before risky code or database edits.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "site": { "type": "string", "description": "Site domain or ID" }
                },
                "required": ["site"]
            }
        },
        {
            "name": "safe_rollback",
            "description": "Restore a site to a prior checkpoint archive created by safe_checkpoint and verify HTTP health.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "site": { "type": "string", "description": "Site domain or ID" },
                    "checkpoint_id": { "type": "string", "description": "Checkpoint archive filename returned by safe_checkpoint" },
                    "verify_path": { "type": "string", "description": "Optional HTTP path to verify after rollback (default '/')" }
                },
                "required": ["site", "checkpoint_id"]
            }
        },
        {
            "name": "tunnel_manage",
            "description": "Inspect, start, or stop a public Cloudflare Quick Tunnel preview URL for a local site.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "site": { "type": "string", "description": "Site domain or ID" },
                    "action": { "type": "string", "enum": ["status", "start", "stop"], "description": "Tunnel action" }
                },
                "required": ["site", "action"]
            }
        },
        {
            "name": "blueprint_manage",
            "description": "List, save, provision from, or delete reusable local site blueprints.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "create", "provision", "delete"] },
                    "site": { "type": "string", "description": "Source site domain/ID (for create)" },
                    "id": { "type": "string", "description": "Blueprint ID (for provision/delete)" },
                    "name": { "type": "string", "description": "Blueprint name (for create)" },
                    "domain": { "type": "string", "description": "New site domain (for provision)" }
                },
                "required": ["action"]
            }
        },
        {
            "name": "xdebug_toggle",
            "description": "Inspect or switch Xdebug mode (off, debug, profile, develop,debug) or generate .vscode/launch.json for a PHP site.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "site": { "type": "string", "description": "Site domain or ID" },
                    "action": { "type": "string", "enum": ["status", "set", "vscode_config"] },
                    "mode": { "type": "string", "description": "Xdebug mode when action='set'" },
                    "port": { "type": "integer", "description": "Xdebug port (default 9003)" }
                },
                "required": ["site", "action"]
            }
        },
        {
            "name": "process_manage",
            "description": "List, add, start, stop, tail logs, or remove per-site background worker processes (queue workers, Vite, watchers).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "site": { "type": "string", "description": "Site domain or ID" },
                    "action": { "type": "string", "enum": ["list", "add", "start", "stop", "logs", "remove"] },
                    "process_id": { "type": "string", "description": "Process ID (for start/stop/logs/remove)" },
                    "name": { "type": "string", "description": "Worker label (for add)" },
                    "command": { "type": "string", "description": "Command (for add)" }
                },
                "required": ["site", "action"]
            }
        },
        {
            "name": "cron_manage",
            "description": "Inspect WP-Cron hooks or Laravel scheduled tasks, trigger execution now, or toggle automatic 60s local cron execution.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "site": { "type": "string", "description": "Site domain or ID" },
                    "action": { "type": "string", "enum": ["list", "run", "toggle"] },
                    "hook": { "type": "string", "description": "Optional WP-Cron hook name (for run)" },
                    "enabled": { "type": "boolean", "description": "Auto-run enabled flag (for toggle)" }
                },
                "required": ["site", "action"]
            }
        }
    ])
}

pub fn build_cli_schema() -> Value {
    json!({
        "schema_version": 2,
        "cli_version": env!("CARGO_PKG_VERSION"),
        "binary": "dockpanel",
        "exit_codes": {
            "0": { "name": "EXIT_OK", "code": "ok", "meaning": "Success" },
            "1": { "name": "EXIT_ERROR", "code": "runtime_error", "meaning": "Runtime, SQL, or API failure" },
            "2": { "name": "EXIT_USAGE", "code": "invalid_usage", "meaning": "Invalid arguments, validation error, or missing --yes flag" },
            "3": { "name": "EXIT_UNREACHABLE", "code": "desktop_unreachable", "meaning": "DockPanel Desktop is not running or runtime.json is missing" },
            "4": { "name": "EXIT_NOT_FOUND", "code": "not_found", "meaning": "Site, database, binary, or resource not found" }
        },
        "envelope": {
            "flag": "--json",
            "success": { "ok": true, "data": "<payload>" },
            "error": { "ok": false, "error": "<message>", "code": "<error_code>", "exit_code": "<int>" },
            "notes": "When --json is passed, both success and error envelopes are written to stdout as valid JSON."
        },
        "commands": [
            {
                "name": "doctor",
                "syntax": "dockpanel doctor [--json]",
                "description": "Run environment & Desktop API health diagnostics with actionable hints.",
                "requires_desktop_api": false,
                "destructive": false
            },
            {
                "name": "env",
                "aliases": ["status"],
                "syntax": "dockpanel env [--json]",
                "description": "Show redacted runtime.json manifest (PHP versions, MariaDB port/binaries, shims, sites).",
                "requires_desktop_api": false,
                "destructive": false
            },
            {
                "name": "schema",
                "syntax": "dockpanel schema [--json]",
                "description": "Emit authoritative machine-readable catalog of CLI commands, exit codes, and MCP tools.",
                "requires_desktop_api": false,
                "destructive": false
            },
            {
                "name": "skill",
                "syntax": "dockpanel skill [--install [<dir>]] [--json]",
                "description": "Print the embedded SKILL.md agent skill or install it to <dir>/dockpanel-cli/SKILL.md (default .agents/skills).",
                "requires_desktop_api": false,
                "destructive": false
            },
            {
                "name": "sites",
                "subcommands": ["list", "info", "create", "rename", "start", "stop", "delete", "logs"],
                "syntax": "dockpanel sites <list|info|create|rename|start|stop|delete|logs> [args...] [--json]",
                "description": "Inspect, provision, rename, start/stop, delete (--yes required), and tail logs for local sites.",
                "requires_desktop_api": true,
                "destructive_subcommands": ["delete", "rename"]
            },
            {
                "name": "php",
                "subcommands": ["list", "<version|auto>"],
                "syntax": "dockpanel php list [--json] | dockpanel php <ver|auto> [--] [args...]",
                "description": "List installed PHP runtimes or run a pinned/auto-resolved PHP binary.",
                "requires_desktop_api": false,
                "destructive": false
            },
            {
                "name": "db",
                "subcommands": ["list", "query", "tables", "health", "dump", "shell"],
                "syntax": "dockpanel db <list|query|tables|health|dump|shell> [args...] [--json]",
                "description": "List, query, inspect tables/health, dump, or open an interactive shell on MariaDB/SQLite databases.",
                "requires_desktop_api": false,
                "destructive_subcommands": ["query"]
            },
            {
                "name": "wp",
                "subcommands": ["info", "plugins", "themes", "security", "vuln-scan", "sso", "debug-log", "search-replace", "cli"],
                "syntax": "dockpanel wp <domain|id> <info|plugins|themes|security|vuln-scan|sso|debug-log|search-replace|cli> [args...] [--json]",
                "description": "Manage local WordPress sites (search-replace defaults to --dry-run unless --apply is passed).",
                "requires_desktop_api": true,
                "destructive_subcommands": ["debug-log --clear", "search-replace --apply", "cli"]
            },
            {
                "name": "diagnose",
                "syntax": "dockpanel diagnose <domain|id> [--path /] [--method GET] [--json]",
                "description": "Fire a closed-loop HTTP request and return status, latency, body excerpt, and exact request-window PHP errors.",
                "requires_desktop_api": true,
                "destructive": false
            },
            {
                "name": "checkpoint",
                "syntax": "dockpanel checkpoint <domain|id> [--json]",
                "description": "Create a fast pre-edit files+DB rollback checkpoint archive for a local site.",
                "requires_desktop_api": true,
                "destructive": false
            },
            {
                "name": "rollback",
                "syntax": "dockpanel rollback <domain|id> <checkpoint_id> [--verify-path /] [--json]",
                "description": "Restore a site from a checkpoint archive and verify HTTP health.",
                "requires_desktop_api": true,
                "destructive": true
            },
            {
                "name": "tunnel",
                "subcommands": ["status", "start", "stop"],
                "syntax": "dockpanel tunnel <domain|id> <status|start|stop> [--json]",
                "description": "Manage public Cloudflare Quick Tunnel preview URLs for a local site.",
                "requires_desktop_api": true,
                "destructive": false
            },
            {
                "name": "blueprint",
                "subcommands": ["list", "create", "provision", "delete"],
                "syntax": "dockpanel blueprint <list|create|provision|delete> [args...] [--json]",
                "description": "Manage reusable site starter blueprints.",
                "requires_desktop_api": true,
                "destructive_subcommands": ["delete"]
            },
            {
                "name": "xdebug",
                "subcommands": ["status", "set", "vscode"],
                "syntax": "dockpanel xdebug <domain|id> <status|set <mode>|vscode> [--json]",
                "description": "Inspect/toggle per-site Xdebug mode or generate .vscode/launch.json.",
                "requires_desktop_api": true,
                "destructive": false
            },
            {
                "name": "process",
                "subcommands": ["list", "add", "start", "stop", "logs", "remove"],
                "syntax": "dockpanel process <domain|id> <list|add|start|stop|logs|remove> [args...] [--json]",
                "description": "Manage per-site background worker processes (queue workers, Vite, watchers).",
                "requires_desktop_api": true,
                "destructive_subcommands": ["remove"]
            },
            {
                "name": "cron",
                "subcommands": ["list", "run", "toggle"],
                "syntax": "dockpanel cron <domain|id> <list|run [hook]|toggle on|off> [--json]",
                "description": "Inspect/run WP-Cron hooks and Laravel scheduled tasks or toggle auto-run.",
                "requires_desktop_api": true,
                "destructive": false
            },
            {
                "name": "mcp",
                "syntax": "dockpanel mcp [--config]",
                "description": "Start the JSON-RPC 2.0 STDIO MCP server (24 tools) or print client mcpServers JSON config.",
                "requires_desktop_api": false,
                "destructive": false
            }
        ],
        "mcp_tools": mcp_tool_definitions()
    })
}

fn mcp_text_ok(text: String) -> Value {
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": false
    })
}

fn mcp_text_err(text: String) -> Value {
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": true
    })
}

fn pretty_json(v: &Value) -> Result<String, String> {
    serde_json::to_string_pretty(v).map_err(|e| e.to_string())
}

pub fn handle_mcp_request(req: &Value, manifest: &RuntimeManifest) -> Option<Value> {
    let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
    let id = req.get("id").cloned();

    // JSON-RPC notifications have no id -> no response emitted
    if id.is_none() || method.starts_with("notifications/") {
        return None;
    }

    let result = match method {
        "initialize" => Ok(json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {
                "tools": {}
            },
            "serverInfo": {
                "name": "dockpanel-desktop",
                "version": env!("CARGO_PKG_VERSION")
            }
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({
            "tools": mcp_tool_definitions()
        })),
        "tools/call" => {
            let params = req.get("params").unwrap_or(&Value::Null);
            let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = params.get("arguments").unwrap_or(&Value::Null);

            let tool_res: Result<String, String> = match name {
                "get_runtime_env" => pretty_json(&json!(manifest.redacted_for_output())),
                "doctor" => {
                    let root = manifest_root_dir(manifest);
                    let (report, _) = run_doctor_report(Some(manifest), &root);
                    pretty_json(&report)
                }
                "list_php_versions" => pretty_json(&json!({
                    "default": manifest.default_php_version,
                    "versions": manifest.php
                })),
                "list_sites" => match call_desktop_api(manifest, reqwest::Method::GET, "/sites", None)
                {
                    Ok(v) => pretty_json(&v),
                    Err(_) => pretty_json(&json!(manifest.sites)),
                },
                "site_info" => {
                    let site = args.get("site").and_then(|v| v.as_str()).unwrap_or("");
                    if site.is_empty() {
                        Err("Missing required argument 'site'".to_string())
                    } else {
                        fetch_site_info(manifest, site)
                            .map_err(|e| e.message)
                            .and_then(|v| pretty_json(&v))
                    }
                }
                "site_action" => {
                    let site = args.get("site").and_then(|v| v.as_str()).unwrap_or("");
                    let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("");
                    if site.is_empty() || !matches!(action, "start" | "stop") {
                        Err("Provide 'site' and 'action' ('start' or 'stop')".to_string())
                    } else {
                        resolve_site_id(manifest, site)
                            .and_then(|site_id| {
                                call_desktop_api(
                                    manifest,
                                    reqwest::Method::POST,
                                    &format!("/sites/{site_id}/{action}"),
                                    None,
                                )
                            })
                            .map_err(|e| e.message)
                            .and_then(|v| pretty_json(&v))
                    }
                }
                "site_logs" => {
                    let site = args.get("site").and_then(|v| v.as_str()).unwrap_or("");
                    let log_type = args.get("type").and_then(|v| v.as_str()).unwrap_or("error");
                    let lines = args.get("lines").and_then(|v| v.as_u64()).unwrap_or(100);
                    let filter = args.get("filter").and_then(|v| v.as_str());
                    if site.is_empty() {
                        Err("Missing required argument 'site'".to_string())
                    } else {
                        fetch_site_logs(manifest, site, log_type, lines, filter)
                            .map_err(|e| e.message)
                            .and_then(|v| pretty_json(&v))
                    }
                }
                "list_databases" => list_databases_structured(manifest)
                    .map_err(|e| e.message)
                    .and_then(|v| pretty_json(&v)),
                "query_database" => {
                    let sql = args.get("sql").and_then(|v| v.as_str()).unwrap_or("");
                    if sql.trim().is_empty() {
                        Err("Missing required argument 'sql'".to_string())
                    } else {
                        execute_db_query_structured(
                            manifest,
                            args.get("database").and_then(|v| v.as_str()),
                            args.get("site").and_then(|v| v.as_str()),
                            sql,
                        )
                        .map_err(|e| e.message)
                        .and_then(|v| pretty_json(&v))
                    }
                }
                "db_health" => db_health_structured(
                    manifest,
                    args.get("database").and_then(|v| v.as_str()),
                    args.get("site").and_then(|v| v.as_str()),
                )
                .map_err(|e| e.message)
                .and_then(|v| pretty_json(&v)),
                "run_php" => {
                    let ver = args.get("version").and_then(|v| v.as_str());
                    let cwd = args.get("cwd").and_then(|v| v.as_str()).map(PathBuf::from);
                    let mut php_args: Vec<String> = Vec::new();
                    if let Some(code) = args.get("code").and_then(|v| v.as_str()) {
                        php_args.push("-r".to_string());
                        php_args.push(code.to_string());
                    } else if let Some(file) = args.get("file").and_then(|v| v.as_str()) {
                        php_args.push(file.to_string());
                    }
                    if let Some(extra) = args.get("args").and_then(|v| v.as_array()) {
                        for item in extra {
                            if let Some(s) = item.as_str() {
                                php_args.push(s.to_string());
                            }
                        }
                    }
                    if php_args.is_empty() {
                        Err("Provide either 'code', 'file', or 'args' for run_php".to_string())
                    } else {
                        exec_php(manifest, ver, &php_args, cwd.as_deref(), true)
                            .map_err(|e| e.message)
                            .and_then(|(out, err, code)| {
                                let combined = if err.trim().is_empty() {
                                    out
                                } else {
                                    format!("{}\n[stderr]\n{}", out, err)
                                };
                                if code == 0 {
                                    Ok(combined)
                                } else {
                                    Err(format!("PHP exited with code {}:\n{}", code, combined))
                                }
                            })
                    }
                }
                "wp_info" => {
                    let site = args.get("site").and_then(|v| v.as_str()).unwrap_or("");
                    if site.is_empty() {
                        Err("Missing required argument 'site'".to_string())
                    } else {
                        resolve_site_id(manifest, site)
                            .and_then(|id| {
                                call_desktop_api(
                                    manifest,
                                    reqwest::Method::GET,
                                    &format!("/sites/{id}/wordpress/info"),
                                    None,
                                )
                            })
                            .map_err(|e| e.message)
                            .and_then(|v| pretty_json(&v))
                    }
                }
                "wp_security_check" => {
                    let site = args.get("site").and_then(|v| v.as_str()).unwrap_or("");
                    if site.is_empty() {
                        Err("Missing required argument 'site'".to_string())
                    } else {
                        resolve_site_id(manifest, site)
                            .and_then(|id| {
                                call_desktop_api(
                                    manifest,
                                    reqwest::Method::GET,
                                    &format!("/sites/{id}/wordpress/security-check"),
                                    None,
                                )
                            })
                            .map_err(|e| e.message)
                            .and_then(|v| pretty_json(&v))
                    }
                }
                "wp_vuln_scan" => {
                    let site = args.get("site").and_then(|v| v.as_str()).unwrap_or("");
                    if site.is_empty() {
                        Err("Missing required argument 'site'".to_string())
                    } else {
                        resolve_site_id(manifest, site)
                            .and_then(|id| {
                                call_desktop_api(
                                    manifest,
                                    reqwest::Method::POST,
                                    &format!("/sites/{id}/wordpress/vuln-scan"),
                                    None,
                                )
                            })
                            .map_err(|e| e.message)
                            .and_then(|v| pretty_json(&v))
                    }
                }
                "wp_debug_log" => {
                    let site = args.get("site").and_then(|v| v.as_str()).unwrap_or("");
                    let lines = args.get("lines").and_then(|v| v.as_u64()).unwrap_or(200);
                    if site.is_empty() {
                        Err("Missing required argument 'site'".to_string())
                    } else {
                        resolve_site_id(manifest, site)
                            .and_then(|id| {
                                call_desktop_api(
                                    manifest,
                                    reqwest::Method::GET,
                                    &format!("/sites/{id}/wordpress/debug-log?lines={lines}"),
                                    None,
                                )
                            })
                            .map_err(|e| e.message)
                            .and_then(|v| pretty_json(&v))
                    }
                }
                "wp_cli" => {
                    let site = args.get("site").and_then(|v| v.as_str()).unwrap_or("");
                    let cmd = args.get("command").and_then(|v| v.as_str()).unwrap_or("");
                    if site.is_empty() || cmd.is_empty() {
                        Err("Missing required 'site' or 'command'".to_string())
                    } else {
                        call_wp_cli_api(manifest, site, cmd)
                            .map_err(|e| e.message)
                            .and_then(|v| pretty_json(&v))
                    }
                }
                "diagnose_request" => {
                    let site = args.get("site").and_then(|v| v.as_str()).unwrap_or("");
                    if site.is_empty() {
                        Err("Missing required 'site'".to_string())
                    } else {
                        call_desktop_api(
                            manifest,
                            reqwest::Method::POST,
                            "/desktop/agent/diagnose-request",
                            Some(json!({
                                "site": site,
                                "path": args.get("path").and_then(|v| v.as_str()).unwrap_or("/"),
                                "method": args.get("method").and_then(|v| v.as_str()).unwrap_or("GET"),
                                "body": args.get("body").and_then(|v| v.as_str()),
                            })),
                        )
                        .map_err(|e| e.message)
                        .and_then(|v| pretty_json(&v))
                    }
                }
                "safe_checkpoint" => {
                    let site = args.get("site").and_then(|v| v.as_str()).unwrap_or("");
                    if site.is_empty() {
                        Err("Missing required 'site'".to_string())
                    } else {
                        call_desktop_api(
                            manifest,
                            reqwest::Method::POST,
                            "/desktop/agent/safe-checkpoint",
                            Some(json!({ "site": site })),
                        )
                        .map_err(|e| e.message)
                        .and_then(|v| pretty_json(&v))
                    }
                }
                "safe_rollback" => {
                    let site = args.get("site").and_then(|v| v.as_str()).unwrap_or("");
                    let cid = args.get("checkpoint_id").and_then(|v| v.as_str()).unwrap_or("");
                    if site.is_empty() || cid.is_empty() {
                        Err("Missing required 'site' or 'checkpoint_id'".to_string())
                    } else {
                        call_desktop_api(
                            manifest,
                            reqwest::Method::POST,
                            "/desktop/agent/safe-rollback",
                            Some(json!({
                                "site": site,
                                "checkpoint_id": cid,
                                "verify_path": args.get("verify_path").and_then(|v| v.as_str()).unwrap_or("/"),
                            })),
                        )
                        .map_err(|e| e.message)
                        .and_then(|v| pretty_json(&v))
                    }
                }
                "tunnel_manage" => {
                    let site = args.get("site").and_then(|v| v.as_str()).unwrap_or("");
                    let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("status");
                    if site.is_empty() {
                        Err("Missing required 'site'".to_string())
                    } else {
                        resolve_site_id(manifest, site)
                            .and_then(|id| match action {
                                "status" => call_desktop_api(manifest, reqwest::Method::GET, &format!("/sites/{id}/tunnel"), None),
                                "start" => call_desktop_api(manifest, reqwest::Method::POST, &format!("/sites/{id}/tunnel/start"), Some(json!({}))),
                                "stop" => call_desktop_api(manifest, reqwest::Method::POST, &format!("/sites/{id}/tunnel/stop"), Some(json!({}))),
                                _ => Err(CliError::usage("action must be status, start, or stop")),
                            })
                            .map_err(|e| e.message)
                            .and_then(|v| pretty_json(&v))
                    }
                }
                "blueprint_manage" => {
                    let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("list");
                    let res = match action {
                        "list" => call_desktop_api(manifest, reqwest::Method::GET, "/desktop/blueprints", None),
                        "create" => {
                            let site = args.get("site").and_then(|v| v.as_str()).unwrap_or("");
                            let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("");
                            resolve_site_id(manifest, site).and_then(|site_id| {
                                call_desktop_api(
                                    manifest,
                                    reqwest::Method::POST,
                                    "/desktop/blueprints",
                                    Some(json!({ "site_id": site_id, "name": name })),
                                )
                            })
                        }
                        "provision" => {
                            let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
                            let domain = args.get("domain").and_then(|v| v.as_str()).unwrap_or("");
                            call_desktop_api(
                                manifest,
                                reqwest::Method::POST,
                                &format!("/desktop/blueprints/{id}/provision"),
                                Some(json!({ "domain": domain })),
                            )
                        }
                        "delete" => {
                            let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
                            call_desktop_api(manifest, reqwest::Method::DELETE, &format!("/desktop/blueprints/{id}"), None)
                        }
                        _ => Err(CliError::usage("action must be list, create, provision, or delete")),
                    };
                    res.map_err(|e| e.message).and_then(|v| pretty_json(&v))
                }
                "xdebug_toggle" => {
                    let site = args.get("site").and_then(|v| v.as_str()).unwrap_or("");
                    let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("status");
                    if site.is_empty() {
                        Err("Missing required 'site'".to_string())
                    } else {
                        resolve_site_id(manifest, site)
                            .and_then(|id| match action {
                                "status" => call_desktop_api(manifest, reqwest::Method::GET, &format!("/sites/{id}/xdebug"), None),
                                "set" => call_desktop_api(
                                    manifest,
                                    reqwest::Method::PUT,
                                    &format!("/sites/{id}/xdebug"),
                                    Some(json!({
                                        "mode": args.get("mode").and_then(|v| v.as_str()).unwrap_or("off"),
                                        "port": args.get("port").and_then(|v| v.as_u64()).unwrap_or(9003),
                                        "auto_install": true,
                                    })),
                                ),
                                "vscode_config" => call_desktop_api(
                                    manifest,
                                    reqwest::Method::POST,
                                    &format!("/sites/{id}/xdebug/vscode-config"),
                                    Some(json!({})),
                                ),
                                _ => Err(CliError::usage("action must be status, set, or vscode_config")),
                            })
                            .map_err(|e| e.message)
                            .and_then(|v| pretty_json(&v))
                    }
                }
                "process_manage" => {
                    let site = args.get("site").and_then(|v| v.as_str()).unwrap_or("");
                    let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("list");
                    if site.is_empty() {
                        Err("Missing required 'site'".to_string())
                    } else {
                        resolve_site_id(manifest, site)
                            .and_then(|id| {
                                let pid = args.get("process_id").and_then(|v| v.as_str()).unwrap_or("");
                                match action {
                                    "list" => call_desktop_api(manifest, reqwest::Method::GET, &format!("/sites/{id}/processes"), None),
                                    "add" => call_desktop_api(
                                        manifest,
                                        reqwest::Method::POST,
                                        &format!("/sites/{id}/processes"),
                                        Some(json!({
                                            "name": args.get("name").and_then(|v| v.as_str()).unwrap_or("Worker"),
                                            "command": args.get("command").and_then(|v| v.as_str()).unwrap_or(""),
                                        })),
                                    ),
                                    "start" => call_desktop_api(manifest, reqwest::Method::POST, &format!("/sites/{id}/processes/{pid}/start"), Some(json!({}))),
                                    "stop" => call_desktop_api(manifest, reqwest::Method::POST, &format!("/sites/{id}/processes/{pid}/stop"), Some(json!({}))),
                                    "logs" => call_desktop_api(manifest, reqwest::Method::GET, &format!("/sites/{id}/processes/{pid}/logs?lines=100"), None),
                                    "remove" => call_desktop_api(manifest, reqwest::Method::DELETE, &format!("/sites/{id}/processes/{pid}"), None),
                                    _ => Err(CliError::usage("action must be list, add, start, stop, logs, or remove")),
                                }
                            })
                            .map_err(|e| e.message)
                            .and_then(|v| pretty_json(&v))
                    }
                }
                "cron_manage" => {
                    let site = args.get("site").and_then(|v| v.as_str()).unwrap_or("");
                    let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("list");
                    if site.is_empty() {
                        Err("Missing required 'site'".to_string())
                    } else {
                        resolve_site_id(manifest, site)
                            .and_then(|id| match action {
                                "list" => call_desktop_api(manifest, reqwest::Method::GET, &format!("/sites/{id}/crons/local"), None),
                                "run" => call_desktop_api(
                                    manifest,
                                    reqwest::Method::POST,
                                    &format!("/sites/{id}/crons/local/run"),
                                    Some(json!({ "hook": args.get("hook").and_then(|v| v.as_str()) })),
                                ),
                                "toggle" => call_desktop_api(
                                    manifest,
                                    reqwest::Method::PUT,
                                    &format!("/sites/{id}/crons/local/toggle"),
                                    Some(json!({ "enabled": args.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false) })),
                                ),
                                _ => Err(CliError::usage("action must be list, run, or toggle")),
                            })
                            .map_err(|e| e.message)
                            .and_then(|v| pretty_json(&v))
                    }
                }
                _ => Err(format!("Unknown tool '{}'", name)),
            };

            Ok(match tool_res {
                Ok(text) => mcp_text_ok(text),
                Err(err) => mcp_text_err(err),
            })
        }
        _ => Err((-32601, format!("Method not found: {}", method))),
    };

    match result {
        Ok(res_val) => Some(json!({
            "jsonrpc": "2.0",
            "id": id.unwrap(),
            "result": res_val
        })),
        Err((code, msg)) => Some(json!({
            "jsonrpc": "2.0",
            "id": id.unwrap(),
            "error": { "code": code, "message": msg }
        })),
    }
}

fn fetch_site_info(manifest: &RuntimeManifest, selector: &str) -> Result<Value, CliError> {
    let manifest_site = resolve_site(manifest, selector).cloned();
    if let Ok(site_id) = resolve_site_id(manifest, selector) {
        if let Ok(live) = call_desktop_api(
            manifest,
            reqwest::Method::GET,
            &format!("/sites/{site_id}"),
            None,
        ) {
            let health = call_desktop_api(
                manifest,
                reqwest::Method::GET,
                &format!("/sites/{site_id}/health-summary"),
                None,
            )
            .ok();
            return Ok(json!({
                "source": "api",
                "site": live,
                "health": health,
                "runtime_entry": manifest_site
            }));
        }
    }
    if let Some(entry) = manifest_site {
        return Ok(json!({
            "source": "manifest",
            "site": entry
        }));
    }
    Err(CliError::not_found(format!(
        "Site '{}' not found",
        selector
    )))
}

fn fetch_site_logs(
    manifest: &RuntimeManifest,
    selector: &str,
    log_type: &str,
    lines: u64,
    filter: Option<&str>,
) -> Result<Value, CliError> {
    if !matches!(log_type, "access" | "error" | "php") {
        return Err(CliError::usage(format!(
            "Invalid log type '{}' (expected: access, error, php)",
            log_type
        )));
    }
    let site_id = resolve_site_id(manifest, selector)?;
    let clamped = lines.clamp(1, 5000);
    let mut query = format!("type={}&lines={}", url_encode_query(log_type), clamped);
    if let Some(f) = filter.filter(|s| !s.is_empty()) {
        query.push_str(&format!("&filter={}", url_encode_query(f)));
    }
    let log_lines = call_desktop_api(
        manifest,
        reqwest::Method::GET,
        &format!("/sites/{site_id}/logs?{query}"),
        None,
    )?;
    Ok(json!({
        "site_id": site_id,
        "type": log_type,
        "lines": log_lines
    }))
}

fn run_mcp_stdio_loop() -> i32 {
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    for line in stdin.lock().lines() {
        let Ok(raw) = line else {
            break;
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let err = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("Parse error: {}", e) }
                });
                let _ = writeln!(stdout, "{}", err);
                let _ = stdout.flush();
                continue;
            }
        };
        let manifest = load_runtime_manifest().unwrap_or_default();
        if let Some(resp) = handle_mcp_request(&req, &manifest) {
            if writeln!(stdout, "{}", resp).is_err() {
                break;
            }
            let _ = stdout.flush();
        }
    }
    EXIT_OK
}

fn emit_success(data: Value, json_mode: bool) -> ! {
    let out = if json_mode {
        json!({ "ok": true, "data": data })
    } else {
        data
    };
    println!("{}", serde_json::to_string_pretty(&out).unwrap());
    std::process::exit(EXIT_OK);
}

fn emit_error(err: CliError, json_mode: bool) -> ! {
    if json_mode {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "ok": false,
                "error": err.message,
                "code": err.code,
                "exit_code": err.exit_code
            }))
            .unwrap()
        );
    } else {
        eprintln!("error [{}]: {}", err.code, err.message);
    }
    std::process::exit(err.exit_code);
}

fn strip_json_flag(args: &[String]) -> (Vec<String>, bool) {
    let mut out = Vec::with_capacity(args.len());
    let mut json_mode = false;
    for a in args {
        if a == "--json" {
            json_mode = true;
        } else {
            out.push(a.clone());
        }
    }
    (out, json_mode)
}

fn install_skill_to_dir(base_dir: &Path) -> Result<PathBuf, CliError> {
    let target_dir = if base_dir
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| s.eq_ignore_ascii_case("dockpanel-cli"))
        .unwrap_or(false)
    {
        base_dir.to_path_buf()
    } else {
        base_dir.join("dockpanel-cli")
    };
    std::fs::create_dir_all(&target_dir)
        .map_err(|e| CliError::runtime(format!("Failed creating '{}': {}", target_dir.display(), e)))?;
    let target_file = target_dir.join("SKILL.md");
    std::fs::write(&target_file, EMBEDDED_SKILL_MD.as_bytes()).map_err(|e| {
        CliError::runtime(format!(
            "Failed writing '{}': {}",
            target_file.display(),
            e
        ))
    })?;
    Ok(target_file)
}

fn print_usage() {
    println!(
        "DockPanel Desktop CLI & MCP Server (v{})\n\
Global flag: --json (emits structured {{ ok, data }} / {{ ok, error, code, exit_code }} JSON)\n\
Exit codes: 0=ok, 1=runtime/API error, 2=usage/validation, 3=Desktop unreachable, 4=not found\n\n\
Usage:\n\
  dockpanel doctor [--json]                            Check Desktop API, PHP, MariaDB, shims & sites\n\
  dockpanel env [--json]                               Show redacted runtime.json manifest\n\
  dockpanel schema [--json]                            Machine-readable CLI & MCP tool schema catalog\n\
  dockpanel skill [--install [<dir>]] [--json]         Print or install AI-agent SKILL.md\n\
  dockpanel sites list [--json]                        List local sites\n\
  dockpanel sites info <domain|id> [--json]            Show site config & health summary\n\
  dockpanel sites create <domain> [--runtime php|static|node|proxy] [--php <ver>]\n\
            [--preset wordpress|laravel|codeigniter|custom] [--cms <name>] [--cms-version <ver>]\n\
            [--proxy-port <port>] [--app-command <cmd>] [--json]\n\
  dockpanel sites rename <domain|id> <new-domain> [--dry-run] [--backup] [--rewrite-urls] [--json]\n\
  dockpanel sites start|stop <domain|id> [--json]      Start or stop a site\n\
  dockpanel sites delete <domain|id> [--keep-files] --yes [--json]\n\
  dockpanel sites logs <domain|id> [--type access|error|php] [--lines N] [--filter <txt>] [--json]\n\
  dockpanel php list [--json]                          List installed PHP versions\n\
  dockpanel php <ver|auto> [--] [args...]              Run pinned or auto-resolved PHP binary\n\
  dockpanel db list [--json]                           List MariaDB & SQLite databases\n\
  dockpanel db tables --db <n>|--site <s> [--json]     List tables in a database\n\
  dockpanel db health --db <n>|--site <s> [--json]     Inspect DB health, sizes & WP bloat\n\
  dockpanel db query --db <n>|--site <s> <sql> [--json]\n\
  dockpanel db shell [<db>] [args...]                  Open MariaDB interactive client\n\
  dockpanel db dump <db> [args...]                     Run mariadb-dump cleanly\n\
  dockpanel wp <domain|id> info|plugins|themes|security|vuln-scan|sso [--json]\n\
  dockpanel wp <domain|id> debug-log [--lines N] [--clear] [--json]\n\
  dockpanel wp <domain|id> search-replace <old> <new> [--dry-run|--apply] [--json]\n\
  dockpanel wp <domain|id> cli <cmd...> [--json]       Execute WP-CLI command\n\
  dockpanel mcp [--config]                             Start STDIO MCP server (16 tools) or print config",
        env!("CARGO_PKG_VERSION")
    );
}

fn handle_sites_cmd(manifest: &RuntimeManifest, args: &[String], json_mode: bool) -> ! {
    let op = args.first().map(String::as_str).unwrap_or("list");
    match op {
        "list" => {
            let val = match call_desktop_api(manifest, reqwest::Method::GET, "/sites", None) {
                Ok(v) => json!({ "source": "api", "sites": v }),
                Err(_) => json!({ "source": "manifest", "sites": manifest.sites }),
            };
            emit_success(val, json_mode);
        }
        "info" => {
            let Some(sel) = args.get(1) else {
                emit_error(
                    CliError::usage("Usage: dockpanel sites info <domain|id> [--json]"),
                    json_mode,
                );
            };
            match fetch_site_info(manifest, sel) {
                Ok(v) => emit_success(v, json_mode),
                Err(e) => emit_error(e, json_mode),
            }
        }
        "start" | "stop" => {
            let Some(sel) = args.get(1) else {
                emit_error(
                    CliError::usage(format!("Usage: dockpanel sites {op} <domain|id> [--json]")),
                    json_mode,
                );
            };
            let res = resolve_site_id(manifest, sel).and_then(|id| {
                call_desktop_api(
                    manifest,
                    reqwest::Method::POST,
                    &format!("/sites/{id}/{op}"),
                    None,
                )
            });
            match res {
                Ok(v) => emit_success(v, json_mode),
                Err(e) => emit_error(e, json_mode),
            }
        }
        "delete" => {
            let Some(sel) = args.get(1).filter(|a| !a.starts_with('-')) else {
                emit_error(
                    CliError::usage(
                        "Usage: dockpanel sites delete <domain|id> [--keep-files] --yes [--json]",
                    ),
                    json_mode,
                );
            };
            let keep_files = args.iter().any(|a| a == "--keep-files");
            let confirmed = args.iter().any(|a| a == "--yes" || a == "-y");
            if !confirmed {
                emit_error(
                    CliError::usage(
                        "Refusing to delete site without --yes safety flag (pass --keep-files to preserve site directory).",
                    ),
                    json_mode,
                );
            }
            let res = resolve_site_id(manifest, sel).and_then(|id| {
                let path = if keep_files {
                    format!("/sites/{id}?keep_files=true")
                } else {
                    format!("/sites/{id}")
                };
                call_desktop_api(manifest, reqwest::Method::DELETE, &path, None)
            });
            match res {
                Ok(v) => emit_success(v, json_mode),
                Err(e) => emit_error(e, json_mode),
            }
        }
        "logs" => {
            let Some(sel) = args.get(1).filter(|a| !a.starts_with('-')) else {
                emit_error(
                    CliError::usage(
                        "Usage: dockpanel sites logs <domain|id> [--type access|error|php] [--lines N] [--filter <txt>] [--json]",
                    ),
                    json_mode,
                );
            };
            let mut log_type = "access".to_string();
            let mut lines: u64 = 100;
            let mut filter: Option<String> = None;
            let mut idx = 2;
            while idx < args.len() {
                match args[idx].as_str() {
                    "--type" if idx + 1 < args.len() => {
                        log_type = args[idx + 1].clone();
                        idx += 2;
                    }
                    "--lines" if idx + 1 < args.len() => {
                        lines = args[idx + 1].parse().unwrap_or(100);
                        idx += 2;
                    }
                    "--filter" if idx + 1 < args.len() => {
                        filter = Some(args[idx + 1].clone());
                        idx += 2;
                    }
                    other => emit_error(
                        CliError::usage(format!("Unknown flag '{}' for 'sites logs'", other)),
                        json_mode,
                    ),
                }
            }
            match fetch_site_logs(manifest, sel, &log_type, lines, filter.as_deref()) {
                Ok(v) => emit_success(v, json_mode),
                Err(e) => emit_error(e, json_mode),
            }
        }
        "create" => {
            let Some(domain) = args.get(1).filter(|a| !a.starts_with('-')) else {
                emit_error(
                    CliError::usage(
                        "Usage: dockpanel sites create <domain> [--runtime php|static|node|proxy] [--php 8.3] [--preset wordpress|laravel|codeigniter|custom] [--cms <name>] [--cms-version <ver>] [--proxy-port N] [--app-command <cmd>] [--json]",
                    ),
                    json_mode,
                );
            };
            let mut payload = serde_json::Map::new();
            payload.insert("domain".to_string(), json!(domain));
            payload.insert("runtime".to_string(), json!("php"));
            let mut idx = 2;
            while idx < args.len() {
                match args[idx].as_str() {
                    "--runtime" if idx + 1 < args.len() => {
                        payload.insert("runtime".to_string(), json!(args[idx + 1]));
                        idx += 2;
                    }
                    "--php" if idx + 1 < args.len() => {
                        payload.insert("php_version".to_string(), json!(args[idx + 1]));
                        idx += 2;
                    }
                    "--preset" if idx + 1 < args.len() => {
                        payload.insert("php_preset".to_string(), json!(args[idx + 1]));
                        idx += 2;
                    }
                    "--cms" if idx + 1 < args.len() => {
                        payload.insert("cms".to_string(), json!(args[idx + 1]));
                        idx += 2;
                    }
                    "--cms-version" if idx + 1 < args.len() => {
                        payload.insert("cms_version".to_string(), json!(args[idx + 1]));
                        idx += 2;
                    }
                    "--proxy-port" if idx + 1 < args.len() => {
                        let Ok(port) = args[idx + 1].parse::<u16>() else {
                            emit_error(CliError::usage("Invalid --proxy-port value"), json_mode);
                        };
                        payload.insert("proxy_port".to_string(), json!(port));
                        idx += 2;
                    }
                    "--app-command" if idx + 1 < args.len() => {
                        payload.insert("app_command".to_string(), json!(args[idx + 1]));
                        idx += 2;
                    }
                    other => emit_error(
                        CliError::usage(format!("Unknown flag '{}' for 'sites create'", other)),
                        json_mode,
                    ),
                }
            }
            match call_desktop_api(
                manifest,
                reqwest::Method::POST,
                "/sites",
                Some(Value::Object(payload)),
            ) {
                Ok(v) => emit_success(v, json_mode),
                Err(e) => emit_error(e, json_mode),
            }
        }
        "rename" => {
            let Some(sel) = args.get(1).filter(|a| !a.starts_with('-')) else {
                emit_error(
                    CliError::usage(
                        "Usage: dockpanel sites rename <domain|id> <new-domain> [--dry-run] [--backup] [--rewrite-urls] [--json]",
                    ),
                    json_mode,
                );
            };
            let Some(new_domain) = args.get(2).filter(|a| !a.starts_with('-')) else {
                emit_error(
                    CliError::usage(
                        "Usage: dockpanel sites rename <domain|id> <new-domain> [--dry-run] [--backup] [--rewrite-urls] [--json]",
                    ),
                    json_mode,
                );
            };
            let mut dry_run = false;
            let mut backup = false;
            let mut rewrite_urls = false;
            for flag in &args[3..] {
                match flag.as_str() {
                    "--dry-run" => dry_run = true,
                    "--backup" => backup = true,
                    "--rewrite-urls" => rewrite_urls = true,
                    other => emit_error(
                        CliError::usage(format!("Unknown flag '{}' for 'sites rename'", other)),
                        json_mode,
                    ),
                }
            }
            let res = resolve_site_id(manifest, sel).and_then(|id| {
                if !is_safe_url_path_segment(&id) {
                    return Err(CliError::usage("Invalid site selector"));
                }
                if dry_run {
                    call_desktop_api(
                        manifest,
                        reqwest::Method::POST,
                        &format!("/sites/{id}/domain/preflight"),
                        Some(json!({ "new_domain": new_domain })),
                    )
                } else {
                    call_desktop_api(
                        manifest,
                        reqwest::Method::PUT,
                        &format!("/sites/{id}/domain"),
                        Some(json!({
                            "new_domain": new_domain,
                            "create_backup": backup,
                            "rewrite_urls": rewrite_urls,
                        })),
                    )
                }
            });
            match res {
                Ok(v) => emit_success(v, json_mode),
                Err(e) => emit_error(e, json_mode),
            }
        }
        other => emit_error(
            CliError::usage(format!(
                "Unknown 'sites' subcommand '{}' (expected: list, info, create, rename, start, stop, delete, logs)",
                other
            )),
            json_mode,
        ),
    }
}

fn handle_wp_cmd(manifest: &RuntimeManifest, args: &[String], json_mode: bool) -> ! {
    if args.len() < 2 {
        emit_error(
            CliError::usage(
                "Usage: dockpanel wp <domain|id> <info|plugins|themes|security|vuln-scan|sso|debug-log|search-replace|cli> [args...] [--json]",
            ),
            json_mode,
        );
    }
    let site_ref = &args[0];
    let op = args[1].as_str();
    let tail = &args[2..];

    let res = match op {
        "info" => resolve_site_id(manifest, site_ref).and_then(|id| {
            call_desktop_api(
                manifest,
                reqwest::Method::GET,
                &format!("/sites/{id}/wordpress/info"),
                None,
            )
        }),
        "plugins" => resolve_site_id(manifest, site_ref).and_then(|id| {
            call_desktop_api(
                manifest,
                reqwest::Method::GET,
                &format!("/sites/{id}/wordpress/plugins"),
                None,
            )
        }),
        "themes" => resolve_site_id(manifest, site_ref).and_then(|id| {
            call_desktop_api(
                manifest,
                reqwest::Method::GET,
                &format!("/sites/{id}/wordpress/themes"),
                None,
            )
        }),
        "security" => resolve_site_id(manifest, site_ref).and_then(|id| {
            call_desktop_api(
                manifest,
                reqwest::Method::GET,
                &format!("/sites/{id}/wordpress/security-check"),
                None,
            )
        }),
        "vuln-scan" => resolve_site_id(manifest, site_ref).and_then(|id| {
            call_desktop_api(
                manifest,
                reqwest::Method::POST,
                &format!("/sites/{id}/wordpress/vuln-scan"),
                None,
            )
        }),
        "sso" => resolve_site_id(manifest, site_ref).and_then(|id| {
            call_desktop_api(
                manifest,
                reqwest::Method::POST,
                &format!("/sites/{id}/wordpress/sso-login"),
                None,
            )
        }),
        "debug-log" => {
            let clear = tail.iter().any(|a| a == "--clear");
            let mut lines: u64 = 200;
            let mut idx = 0;
            while idx < tail.len() {
                if tail[idx] == "--lines" && idx + 1 < tail.len() {
                    lines = tail[idx + 1].parse().unwrap_or(200);
                    idx += 2;
                } else {
                    idx += 1;
                }
            }
            resolve_site_id(manifest, site_ref).and_then(|id| {
                if clear {
                    call_desktop_api(
                        manifest,
                        reqwest::Method::DELETE,
                        &format!("/sites/{id}/wordpress/debug-log"),
                        None,
                    )
                } else {
                    call_desktop_api(
                        manifest,
                        reqwest::Method::GET,
                        &format!("/sites/{id}/wordpress/debug-log?lines={lines}"),
                        None,
                    )
                }
            })
        }
        "search-replace" => {
            let mut positional: Vec<String> = Vec::new();
            let mut dry_run = true;
            for a in tail {
                match a.as_str() {
                    "--dry-run" => dry_run = true,
                    "--apply" => dry_run = false,
                    other if !other.starts_with('-') => positional.push(other.to_string()),
                    other => emit_error(
                        CliError::usage(format!(
                            "Unknown flag '{}' for 'wp search-replace' (use --dry-run or --apply)",
                            other
                        )),
                        json_mode,
                    ),
                }
            }
            if positional.len() < 2 {
                emit_error(
                    CliError::usage(
                        "Usage: dockpanel wp <domain|id> search-replace <search> <replace> [--dry-run|--apply] [--json]",
                    ),
                    json_mode,
                );
            }
            resolve_site_id(manifest, site_ref).and_then(|id| {
                call_desktop_api(
                    manifest,
                    reqwest::Method::POST,
                    &format!("/sites/{id}/wordpress/search-replace"),
                    Some(json!({
                        "search": positional[0],
                        "replace": positional[1],
                        "dry_run": dry_run
                    })),
                )
            })
        }
        "cli" => {
            let cmd = tail.join(" ");
            if cmd.trim().is_empty() {
                emit_error(
                    CliError::usage("Usage: dockpanel wp <domain|id> cli <command...> [--json]"),
                    json_mode,
                );
            }
            call_wp_cli_api(manifest, site_ref, &cmd)
        }
        _ => {
            // Backward-compatible passthrough: `dockpanel wp demo.local plugin list`
            let cmd = args[1..].join(" ");
            call_wp_cli_api(manifest, site_ref, &cmd)
        }
    };

    match res {
        Ok(v) => emit_success(v, json_mode),
        Err(e) => emit_error(e, json_mode),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let argv0 = args.first().map(String::as_str).unwrap_or("dockpanel");
    let rest = if args.len() > 1 { &args[1..] } else { &[] };

    // 1. Busybox shim dispatch (`php`, `php83`, `mariadb`, `mysql`, `mysqldump`, `mariadb-dump`)
    if let Some(role) = detect_shim_role(argv0) {
        let manifest = match load_runtime_manifest() {
            Ok(m) => m,
            Err(e) => {
                eprintln!("{}", e.message);
                std::process::exit(e.exit_code);
            }
        };
        let cwd = std::env::current_dir().ok();
        let res = match role.as_str() {
            "php" => exec_php(&manifest, None, rest, cwd.as_deref(), false),
            r if r.starts_with("php") => {
                let ver = normalize_php_version_token(r);
                exec_php(&manifest, ver.as_deref(), rest, cwd.as_deref(), false)
            }
            "mariadb" | "mysql" => exec_mariadb_client(&manifest, false, rest, false),
            "mariadb-dump" | "mysqldump" => exec_mariadb_client(&manifest, true, rest, false),
            "composer" | "wp" => {
                match manifest
                    .tools
                    .get(role.as_str())
                    .filter(|s| Path::new(s.as_str()).is_file())
                {
                    Some(phar) => {
                        let mut php_args = Vec::with_capacity(rest.len() + 1);
                        php_args.push(phar.clone());
                        php_args.extend(rest.iter().cloned());
                        exec_php(&manifest, None, &php_args, cwd.as_deref(), false)
                    }
                    None => Err(CliError::not_found(format!(
                        "{} is not installed. Install it from DockPanel Desktop -> System -> Modules.",
                        role
                    ))),
                }
            }
            "redis-cli"
            | "redis-server"
            | "cloudflared"
            | "mkcert"
            | "node"
            | "npm"
            | "npx"
            | "bun"
            | "git"
            | "go"
            | "uv"
            | "uvx"
            | "psql"
            | "pg_dump"
            | "sqlite3"
            | "caddy"
            | "meilisearch"
            | "minio"
            | "mailpit" => {
                match manifest
                    .tools
                    .get(role.as_str())
                    .filter(|s| Path::new(s.as_str()).is_file())
                {
                    Some(bin) => Ok((
                        String::new(),
                        String::new(),
                        spawn_inherit_and_exit(bin, rest, cwd.as_deref()),
                    )),
                    None => Err(CliError::not_found(format!(
                        "{} is not installed. Install it from DockPanel Desktop -> System -> Modules.",
                        role
                    ))),
                }
            }
            _ => Err(CliError::usage(format!("Unsupported shim role '{}'", role))),
        };
        match res {
            Ok((_, _, code)) => std::process::exit(code),
            Err(e) => {
                eprintln!("{}", e.message);
                std::process::exit(e.exit_code);
            }
        }
    }

    // 2. Direct `dockpanel` CLI / MCP subcommands
    let sub = rest.first().map(String::as_str).unwrap_or("");
    let sub_tail = if rest.len() > 1 { &rest[1..] } else { &[] };

    match sub {
        "" | "-h" | "--help" | "help" => {
            print_usage();
        }
        "-V" | "--version" | "version" => {
            let (_, json_mode) = strip_json_flag(sub_tail);
            if json_mode {
                emit_success(json!({ "version": env!("CARGO_PKG_VERSION") }), true);
            } else {
                println!("dockpanel {}", env!("CARGO_PKG_VERSION"));
            }
        }
        "mcp" => {
            if sub_tail.iter().any(|a| a == "--config") {
                let exe = std::env::current_exe()
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_else(|_| "dockpanel".to_string());
                println!(
                    "{}",
                    serde_json::to_string_pretty(&build_mcp_config_snippet(&exe)).unwrap()
                );
                return;
            }
            std::process::exit(run_mcp_stdio_loop());
        }
        "schema" => {
            let (_, json_mode) = strip_json_flag(sub_tail);
            emit_success(build_cli_schema(), json_mode);
        }
        "skill" => {
            let (clean, json_mode) = strip_json_flag(sub_tail);
            if let Some(pos) = clean.iter().position(|a| a == "--install") {
                let target_base = clean
                    .get(pos + 1)
                    .filter(|s| !s.starts_with('-'))
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from(".agents").join("skills"));
                match install_skill_to_dir(&target_base) {
                    Ok(installed) => {
                        if json_mode {
                            emit_success(
                                json!({
                                    "name": "dockpanel-cli",
                                    "installed_path": installed.to_string_lossy()
                                }),
                                true,
                            );
                        } else {
                            println!("Installed dockpanel-cli skill to {}", installed.display());
                        }
                    }
                    Err(e) => emit_error(e, json_mode),
                }
            } else if json_mode {
                emit_success(
                    json!({
                        "name": "dockpanel-cli",
                        "content": EMBEDDED_SKILL_MD
                    }),
                    true,
                );
            } else {
                print!("{}", EMBEDDED_SKILL_MD);
            }
        }
        "doctor" => {
            let (_, json_mode) = strip_json_flag(sub_tail);
            let root = dockpanel_root_dir();
            let manifest = load_runtime_manifest().ok();
            let (report, exit_code) = run_doctor_report(manifest.as_ref(), &root);
            let out = if json_mode {
                json!({ "ok": exit_code == EXIT_OK, "data": report, "exit_code": exit_code })
            } else {
                report
            };
            println!("{}", serde_json::to_string_pretty(&out).unwrap());
            std::process::exit(exit_code);
        }
        "env" | "status" => {
            let (_, json_mode) = strip_json_flag(sub_tail);
            let m = match load_runtime_manifest() {
                Ok(m) => m,
                Err(e) => emit_error(e, json_mode),
            };
            emit_success(json!(m.redacted_for_output()), json_mode);
        }
        "sites" => {
            let (clean, json_mode) = strip_json_flag(sub_tail);
            let m = match load_runtime_manifest() {
                Ok(m) => m,
                Err(e) => emit_error(e, json_mode),
            };
            handle_sites_cmd(&m, &clean, json_mode);
        }
        "php" => {
            let arg1 = sub_tail.first().map(String::as_str).unwrap_or("list");
            if arg1 == "list" {
                let (_, json_mode) = strip_json_flag(sub_tail);
                let m = match load_runtime_manifest() {
                    Ok(m) => m,
                    Err(e) => emit_error(e, json_mode),
                };
                emit_success(
                    json!({
                        "default": m.default_php_version,
                        "versions": m.php
                    }),
                    json_mode,
                );
            }
            let m = match load_runtime_manifest() {
                Ok(m) => m,
                Err(e) => {
                    eprintln!("{}", e.message);
                    std::process::exit(e.exit_code);
                }
            };
            let (ver, pass_args): (Option<&str>, &[String]) = if arg1 == "auto" {
                (None, if sub_tail.len() > 1 { &sub_tail[1..] } else { &[] })
            } else if normalize_php_version_token(arg1).is_some() {
                (
                    Some(arg1),
                    if sub_tail.len() > 1 { &sub_tail[1..] } else { &[] },
                )
            } else {
                (None, sub_tail)
            };
            let stripped = pass_args
                .strip_prefix(&["--".to_string()])
                .unwrap_or(pass_args);
            let cwd = std::env::current_dir().ok();
            match exec_php(&m, ver, stripped, cwd.as_deref(), false) {
                Ok((_, _, code)) => std::process::exit(code),
                Err(e) => {
                    eprintln!("{}", e.message);
                    std::process::exit(e.exit_code);
                }
            }
        }
        "db" => {
            let op = sub_tail.first().map(String::as_str).unwrap_or("list");
            if matches!(op, "shell" | "dump") {
                let m = match load_runtime_manifest() {
                    Ok(m) => m,
                    Err(e) => {
                        eprintln!("{}", e.message);
                        std::process::exit(e.exit_code);
                    }
                };
                let extra = if sub_tail.len() > 1 { &sub_tail[1..] } else { &[] };
                match exec_mariadb_client(&m, op == "dump", extra, false) {
                    Ok((_, _, code)) => std::process::exit(code),
                    Err(e) => {
                        eprintln!("{}", e.message);
                        std::process::exit(e.exit_code);
                    }
                }
            }
            let (clean, json_mode) = strip_json_flag(sub_tail);
            let m = match load_runtime_manifest() {
                Ok(m) => m,
                Err(e) => emit_error(e, json_mode),
            };
            let op_clean = clean.first().map(String::as_str).unwrap_or("list");
            match op_clean {
                "list" => match list_databases_structured(&m) {
                    Ok(v) => emit_success(v, json_mode),
                    Err(e) => emit_error(e, json_mode),
                },
                "tables" | "health" => {
                    let mut db: Option<String> = None;
                    let mut site: Option<String> = None;
                    let mut idx = 1;
                    while idx < clean.len() {
                        match clean[idx].as_str() {
                            "--db" if idx + 1 < clean.len() => {
                                db = Some(clean[idx + 1].clone());
                                idx += 2;
                            }
                            "--site" if idx + 1 < clean.len() => {
                                site = Some(clean[idx + 1].clone());
                                idx += 2;
                            }
                            other => emit_error(
                                CliError::usage(format!("Unknown flag '{}' for 'db {op_clean}'", other)),
                                json_mode,
                            ),
                        }
                    }
                    let res = if op_clean == "tables" {
                        db_tables_structured(&m, db.as_deref(), site.as_deref())
                    } else {
                        db_health_structured(&m, db.as_deref(), site.as_deref())
                    };
                    match res {
                        Ok(v) => emit_success(v, json_mode),
                        Err(e) => emit_error(e, json_mode),
                    }
                }
                "query" => {
                    let mut db: Option<String> = None;
                    let mut site: Option<String> = None;
                    let mut sql_parts: Vec<String> = Vec::new();
                    let mut idx = 1;
                    while idx < clean.len() {
                        match clean[idx].as_str() {
                            "--db" if idx + 1 < clean.len() => {
                                db = Some(clean[idx + 1].clone());
                                idx += 2;
                            }
                            "--site" if idx + 1 < clean.len() => {
                                site = Some(clean[idx + 1].clone());
                                idx += 2;
                            }
                            other => {
                                sql_parts.push(other.to_string());
                                idx += 1;
                            }
                        }
                    }
                    let sql = sql_parts.join(" ");
                    if sql.trim().is_empty() {
                        emit_error(
                            CliError::usage(
                                "Usage: dockpanel db query [--db <name>] [--site <domain|id>] <sql> [--json]",
                            ),
                            json_mode,
                        );
                    }
                    match execute_db_query_structured(&m, db.as_deref(), site.as_deref(), &sql) {
                        Ok(v) => emit_success(v, json_mode),
                        Err(e) => emit_error(e, json_mode),
                    }
                }
                other => emit_error(
                    CliError::usage(format!(
                        "Unknown 'db' subcommand '{}' (expected: list, tables, health, query, dump, shell)",
                        other
                    )),
                    json_mode,
                ),
            }
        }
        "wp" => {
            let (clean, json_mode) = strip_json_flag(sub_tail);
            let m = match load_runtime_manifest() {
                Ok(m) => m,
                Err(e) => emit_error(e, json_mode),
            };
            handle_wp_cmd(&m, &clean, json_mode);
        }
        "diagnose" => {
            let (clean, json_mode) = strip_json_flag(sub_tail);
            let m = match load_runtime_manifest() {
                Ok(m) => m,
                Err(e) => emit_error(e, json_mode),
            };
            let Some(site) = clean.first().map(String::as_str) else {
                emit_error(CliError::usage("Usage: dockpanel diagnose <domain|id> [--path /] [--method GET] [--json]"), json_mode);
            };
            let mut path = "/".to_string();
            let mut method = "GET".to_string();
            let mut idx = 1;
            while idx < clean.len() {
                match clean[idx].as_str() {
                    "--path" if idx + 1 < clean.len() => { path = clean[idx + 1].clone(); idx += 2; }
                    "--method" if idx + 1 < clean.len() => { method = clean[idx + 1].clone(); idx += 2; }
                    _ => idx += 1,
                }
            }
            match call_desktop_api(&m, reqwest::Method::POST, "/desktop/agent/diagnose-request", Some(json!({ "site": site, "path": path, "method": method }))) {
                Ok(v) => emit_success(v, json_mode),
                Err(e) => emit_error(e, json_mode),
            }
        }
        "checkpoint" => {
            let (clean, json_mode) = strip_json_flag(sub_tail);
            let m = match load_runtime_manifest() {
                Ok(m) => m,
                Err(e) => emit_error(e, json_mode),
            };
            let Some(site) = clean.first().map(String::as_str) else {
                emit_error(CliError::usage("Usage: dockpanel checkpoint <domain|id> [--json]"), json_mode);
            };
            match call_desktop_api(&m, reqwest::Method::POST, "/desktop/agent/safe-checkpoint", Some(json!({ "site": site }))) {
                Ok(v) => emit_success(v, json_mode),
                Err(e) => emit_error(e, json_mode),
            }
        }
        "rollback" => {
            let (clean, json_mode) = strip_json_flag(sub_tail);
            let m = match load_runtime_manifest() {
                Ok(m) => m,
                Err(e) => emit_error(e, json_mode),
            };
            if clean.len() < 2 {
                emit_error(CliError::usage("Usage: dockpanel rollback <domain|id> <checkpoint_id> [--verify-path /] [--json]"), json_mode);
            }
            let verify_path = clean.windows(2).find(|w| w[0] == "--verify-path").map(|w| w[1].as_str()).unwrap_or("/");
            match call_desktop_api(&m, reqwest::Method::POST, "/desktop/agent/safe-rollback", Some(json!({ "site": clean[0], "checkpoint_id": clean[1], "verify_path": verify_path }))) {
                Ok(v) => emit_success(v, json_mode),
                Err(e) => emit_error(e, json_mode),
            }
        }
        "tunnel" => {
            let (clean, json_mode) = strip_json_flag(sub_tail);
            let m = match load_runtime_manifest() {
                Ok(m) => m,
                Err(e) => emit_error(e, json_mode),
            };
            if clean.len() < 2 {
                emit_error(CliError::usage("Usage: dockpanel tunnel <domain|id> <status|start|stop> [--json]"), json_mode);
            }
            let res = resolve_site_id(&m, &clean[0]).and_then(|id| match clean[1].as_str() {
                "status" => call_desktop_api(&m, reqwest::Method::GET, &format!("/sites/{id}/tunnel"), None),
                "start" => call_desktop_api(&m, reqwest::Method::POST, &format!("/sites/{id}/tunnel/start"), Some(json!({}))),
                "stop" => call_desktop_api(&m, reqwest::Method::POST, &format!("/sites/{id}/tunnel/stop"), Some(json!({}))),
                other => Err(CliError::usage(format!("Unknown tunnel action '{other}'"))),
            });
            match res {
                Ok(v) => emit_success(v, json_mode),
                Err(e) => emit_error(e, json_mode),
            }
        }
        "blueprint" => {
            let (clean, json_mode) = strip_json_flag(sub_tail);
            let m = match load_runtime_manifest() {
                Ok(m) => m,
                Err(e) => emit_error(e, json_mode),
            };
            let action = clean.first().map(String::as_str).unwrap_or("list");
            let res = match action {
                "list" => call_desktop_api(&m, reqwest::Method::GET, "/desktop/blueprints", None),
                "create" if clean.len() >= 3 => resolve_site_id(&m, &clean[1]).and_then(|site_id| {
                    call_desktop_api(&m, reqwest::Method::POST, "/desktop/blueprints", Some(json!({ "site_id": site_id, "name": clean[2] })))
                }),
                "provision" if clean.len() >= 3 => call_desktop_api(&m, reqwest::Method::POST, &format!("/desktop/blueprints/{}/provision", clean[1]), Some(json!({ "domain": clean[2] }))),
                "delete" if clean.len() >= 2 => call_desktop_api(&m, reqwest::Method::DELETE, &format!("/desktop/blueprints/{}", clean[1]), None),
                _ => Err(CliError::usage("Usage: dockpanel blueprint <list|create <site> <name>|provision <id> <domain>|delete <id>> [--json]")),
            };
            match res {
                Ok(v) => emit_success(v, json_mode),
                Err(e) => emit_error(e, json_mode),
            }
        }
        "xdebug" => {
            let (clean, json_mode) = strip_json_flag(sub_tail);
            let m = match load_runtime_manifest() {
                Ok(m) => m,
                Err(e) => emit_error(e, json_mode),
            };
            if clean.len() < 2 {
                emit_error(CliError::usage("Usage: dockpanel xdebug <domain|id> <status|set <mode>|vscode> [--json]"), json_mode);
            }
            let res = resolve_site_id(&m, &clean[0]).and_then(|id| match clean[1].as_str() {
                "status" => call_desktop_api(&m, reqwest::Method::GET, &format!("/sites/{id}/xdebug"), None),
                "set" if clean.len() >= 3 => call_desktop_api(&m, reqwest::Method::PUT, &format!("/sites/{id}/xdebug"), Some(json!({ "mode": clean[2], "port": 9003, "auto_install": true }))),
                "vscode" => call_desktop_api(&m, reqwest::Method::POST, &format!("/sites/{id}/xdebug/vscode-config"), Some(json!({}))),
                _ => Err(CliError::usage("Usage: dockpanel xdebug <domain|id> <status|set <mode>|vscode> [--json]")),
            });
            match res {
                Ok(v) => emit_success(v, json_mode),
                Err(e) => emit_error(e, json_mode),
            }
        }
        "process" => {
            let (clean, json_mode) = strip_json_flag(sub_tail);
            let m = match load_runtime_manifest() {
                Ok(m) => m,
                Err(e) => emit_error(e, json_mode),
            };
            if clean.len() < 2 {
                emit_error(CliError::usage("Usage: dockpanel process <domain|id> <list|add <name> <cmd>|start <pid>|stop <pid>|logs <pid>|remove <pid>> [--json]"), json_mode);
            }
            let res = resolve_site_id(&m, &clean[0]).and_then(|id| match clean[1].as_str() {
                "list" => call_desktop_api(&m, reqwest::Method::GET, &format!("/sites/{id}/processes"), None),
                "add" if clean.len() >= 4 => call_desktop_api(&m, reqwest::Method::POST, &format!("/sites/{id}/processes"), Some(json!({ "name": clean[2], "command": clean[3..].join(" ") }))),
                "start" if clean.len() >= 3 => call_desktop_api(&m, reqwest::Method::POST, &format!("/sites/{id}/processes/{}/start", clean[2]), Some(json!({}))),
                "stop" if clean.len() >= 3 => call_desktop_api(&m, reqwest::Method::POST, &format!("/sites/{id}/processes/{}/stop", clean[2]), Some(json!({}))),
                "logs" if clean.len() >= 3 => call_desktop_api(&m, reqwest::Method::GET, &format!("/sites/{id}/processes/{}/logs?lines=100", clean[2]), None),
                "remove" if clean.len() >= 3 => call_desktop_api(&m, reqwest::Method::DELETE, &format!("/sites/{id}/processes/{}", clean[2]), None),
                _ => Err(CliError::usage("Invalid process subcommand")),
            });
            match res {
                Ok(v) => emit_success(v, json_mode),
                Err(e) => emit_error(e, json_mode),
            }
        }
        "cron" => {
            let (clean, json_mode) = strip_json_flag(sub_tail);
            let m = match load_runtime_manifest() {
                Ok(m) => m,
                Err(e) => emit_error(e, json_mode),
            };
            if clean.len() < 2 {
                emit_error(CliError::usage("Usage: dockpanel cron <domain|id> <list|run [hook]|toggle on|off> [--json]"), json_mode);
            }
            let res = resolve_site_id(&m, &clean[0]).and_then(|id| match clean[1].as_str() {
                "list" => call_desktop_api(&m, reqwest::Method::GET, &format!("/sites/{id}/crons/local"), None),
                "run" => call_desktop_api(&m, reqwest::Method::POST, &format!("/sites/{id}/crons/local/run"), Some(json!({ "hook": clean.get(2).cloned() }))),
                "toggle" if clean.len() >= 3 => call_desktop_api(&m, reqwest::Method::PUT, &format!("/sites/{id}/crons/local/toggle"), Some(json!({ "enabled": clean[2].eq_ignore_ascii_case("on") || clean[2].eq_ignore_ascii_case("true") }))),
                _ => Err(CliError::usage("Usage: dockpanel cron <domain|id> <list|run [hook]|toggle on|off> [--json]")),
            });
            match res {
                Ok(v) => emit_success(v, json_mode),
                Err(e) => emit_error(e, json_mode),
            }
        }
        other => {
            let (_, json_mode) = strip_json_flag(sub_tail);
            emit_error(
                CliError::usage(format!(
                    "Unknown subcommand '{}'. Run 'dockpanel --help' or 'dockpanel schema --json'.",
                    other
                )),
                json_mode,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dockpanel_runtime::{MariadbRuntimeEntry, PhpRuntimeEntry, SiteRuntimeEntry};
    use std::collections::BTreeMap;

    fn test_manifest() -> RuntimeManifest {
        let mut php = BTreeMap::new();
        php.insert(
            "8.3".to_string(),
            PhpRuntimeEntry {
                version: "8.3".to_string(),
                php_exe: r"C:\DockPanel\bin\php\8.3\php.exe".to_string(),
                php_cgi_exe: None,
                php_ini: None,
            },
        );
        RuntimeManifest {
            schema_version: 1,
            updated_at: "2026-11-30T08:00:00Z".to_string(),
            dockpanel_dir: r"C:\DockPanel".to_string(),
            shims_dir: r"C:\DockPanel\bin\shims".to_string(),
            path_exposed: true,
            api_port: Some(55123),
            api_url: Some("http://127.0.0.1:55123/api".to_string()),
            default_php_version: "8.3".to_string(),
            php,
            mariadb: MariadbRuntimeEntry {
                installed: true,
                running: true,
                host: "127.0.0.1".to_string(),
                port: 3306,
                user: "root".to_string(),
                password: String::new(),
                client_bin: Some(r"C:\DockPanel\bin\mariadb\11.4\bin\mariadb.exe".to_string()),
                dump_bin: Some(r"C:\DockPanel\bin\mariadb\11.4\bin\mariadb-dump.exe".to_string()),
                data_dir: r"C:\DockPanel\mariadb-data".to_string(),
            },
            tools: BTreeMap::new(),
            sites: vec![SiteRuntimeEntry {
                id: "s1".to_string(),
                domain: "demo.local".to_string(),
                runtime: "php".to_string(),
                php_version: "8.3".to_string(),
                php_preset: Some("wordpress".to_string()),
                document_root: r"C:\DockPanel\sites\demo.local".to_string(),
                url: "https://demo.local".to_string(),
                db_name: Some("demo_wp".to_string()),
            }],
        }
    }

    #[test]
    fn test_mcp_initialize_and_tools_list() {
        let m = test_manifest();
        let init_req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2024-11-05" }
        });
        let resp = handle_mcp_request(&init_req, &m).expect("initialize returns response");
        assert_eq!(resp["id"], 1);
        assert_eq!(resp["result"]["serverInfo"]["name"], "dockpanel-desktop");
        assert!(resp["result"]["capabilities"]["tools"].is_object());

        let tools_req = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list"
        });
        let tools_resp = handle_mcp_request(&tools_req, &m).expect("tools/list returns response");
        let tools = tools_resp["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 24);
        let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
        for expected in [
            "get_runtime_env",
            "doctor",
            "list_php_versions",
            "run_php",
            "list_sites",
            "site_info",
            "site_action",
            "site_logs",
            "list_databases",
            "query_database",
            "db_health",
            "wp_info",
            "wp_security_check",
            "wp_vuln_scan",
            "wp_debug_log",
            "wp_cli",
            "diagnose_request",
            "safe_checkpoint",
            "safe_rollback",
            "tunnel_manage",
            "blueprint_manage",
            "xdebug_toggle",
            "process_manage",
            "cron_manage",
        ] {
            assert!(names.contains(&expected), "missing MCP tool {}", expected);
        }
    }

    #[test]
    fn test_mcp_tools_call_get_runtime_env_and_list_php_versions() {
        let m = test_manifest();
        let call = json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "list_php_versions", "arguments": {} }
        });
        let resp = handle_mcp_request(&call, &m).unwrap();
        assert_eq!(resp["id"], 3);
        let text = resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("8.3"));
        assert!(text.contains("php.exe"));

        let env_call = json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "get_runtime_env", "arguments": {} }
        });
        let env_resp = handle_mcp_request(&env_call, &m).unwrap();
        let env_text = env_resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(env_text.contains("demo.local"));
        assert!(env_text.contains("3306"));
    }

    #[test]
    fn test_mcp_config_snippet_structure() {
        let cfg = build_mcp_config_snippet(r"C:\Users\dev\DockPanel\bin\shims\dockpanel.exe");
        assert_eq!(
            cfg["mcpServers"]["dockpanel"]["command"],
            r"C:\Users\dev\DockPanel\bin\shims\dockpanel.exe"
        );
        assert_eq!(cfg["mcpServers"]["dockpanel"]["args"][0], "mcp");
    }

    #[test]
    fn test_schema_and_skill_md_drift_guard() {
        let schema = build_cli_schema();
        assert_eq!(schema["schema_version"], 2);
        assert_eq!(schema["exit_codes"]["0"]["name"], "EXIT_OK");
        assert_eq!(schema["exit_codes"]["2"]["name"], "EXIT_USAGE");
        assert_eq!(schema["exit_codes"]["3"]["name"], "EXIT_UNREACHABLE");
        assert_eq!(schema["exit_codes"]["4"]["name"], "EXIT_NOT_FOUND");

        // Verify YAML frontmatter and every top-level command + MCP tool is documented in SKILL.md
        assert!(EMBEDDED_SKILL_MD.starts_with("---\nname: dockpanel-cli\n"));
        for cmd in schema["commands"].as_array().unwrap() {
            let name = cmd["name"].as_str().unwrap();
            assert!(
                EMBEDDED_SKILL_MD.contains(&format!("dockpanel {name}")),
                "SKILL.md is missing top-level command 'dockpanel {name}'"
            );
        }
        for tool in schema["mcp_tools"].as_array().unwrap() {
            let tool_name = tool["name"].as_str().unwrap();
            assert!(
                EMBEDDED_SKILL_MD.contains(tool_name),
                "SKILL.md is missing MCP tool '{tool_name}'"
            );
        }
    }

    #[test]
    fn test_install_skill_to_dir_writes_valid_skill_md() {
        let tmp = std::env::temp_dir().join(format!(
            "dp_cli_skill_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let installed = install_skill_to_dir(&tmp).unwrap();
        assert_eq!(installed, tmp.join("dockpanel-cli").join("SKILL.md"));
        assert_eq!(std::fs::read_to_string(&installed).unwrap(), EMBEDDED_SKILL_MD);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_tsv_to_query_json_and_strip_json_flag() {
        let parsed = tsv_to_query_json("id\tname\n1\talpha\n2\tbeta\n");
        assert_eq!(parsed["columns"], json!(["id", "name"]));
        assert_eq!(parsed["row_count"], 2);
        assert_eq!(parsed["rows"][1][1], "beta");

        let args = vec![
            "info".to_string(),
            "demo.local".to_string(),
            "--json".to_string(),
        ];
        let (clean, json_mode) = strip_json_flag(&args);
        assert!(json_mode);
        assert_eq!(clean, vec!["info", "demo.local"]);
    }
}

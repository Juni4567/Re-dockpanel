use dockpanel_runtime::{
    build_mariadb_client_args, detect_shim_role, dockpanel_root_dir, normalize_php_version_token,
    read_manifest, resolve_php_for_invocation, runtime_manifest_path, RuntimeManifest,
};
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn load_runtime_manifest() -> Result<RuntimeManifest, String> {
    let root = dockpanel_root_dir();
    let path = runtime_manifest_path(&root);
    read_manifest(&path).map_err(|e| {
        format!(
            "{}\nLaunch DockPanel Desktop once to generate {}.",
            e,
            path.display()
        )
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
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .stdin(Stdio::inherit())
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

fn run_capture(bin: &str, args: &[String], cwd: Option<&Path>) -> Result<(String, String, i32), String> {
    let mut cmd = Command::new(bin);
    cmd.args(args);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let out = cmd
        .output()
        .map_err(|e| format!("Failed executing '{}': {}", bin, e))?;
    Ok((
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
        out.code_or_default(),
    ))
}

trait StatusCodeExt {
    fn code_or_default(&self) -> i32;
}
impl StatusCodeExt for std::process::Output {
    fn code_or_default(&self) -> i32 {
        self.status.code().unwrap_or(1)
    }
}

fn exec_php(
    manifest: &RuntimeManifest,
    explicit_version: Option<&str>,
    args: &[String],
    cwd: Option<&Path>,
    capture: bool,
) -> Result<(String, String, i32), String> {
    let env_ver = std::env::var("DOCKPANEL_PHP_VERSION").ok();
    let entry = resolve_php_for_invocation(
        manifest,
        explicit_version,
        env_ver.as_deref(),
        cwd,
    )
    .ok_or_else(|| {
        "No matching PHP version installed. Install PHP from DockPanel Desktop -> Settings -> PHP & Services.".to_string()
    })?;
    if !Path::new(&entry.php_exe).is_file() {
        return Err(format!("PHP binary missing at '{}'", entry.php_exe));
    }
    if capture {
        run_capture(&entry.php_exe, args, cwd)
    } else {
        Ok((String::new(), String::new(), spawn_inherit_and_exit(&entry.php_exe, args, cwd)))
    }
}

fn exec_mariadb_client(
    manifest: &RuntimeManifest,
    is_dump: bool,
    args: &[String],
    capture: bool,
) -> Result<(String, String, i32), String> {
    let bin = if is_dump {
        manifest.mariadb.dump_bin.as_deref()
    } else {
        manifest.mariadb.client_bin.as_deref()
    }
    .ok_or_else(|| {
        "MariaDB client binary is not configured. Install MariaDB from DockPanel Desktop -> Settings -> PHP & Services.".to_string()
    })?;
    if !Path::new(bin).is_file() {
        return Err(format!("MariaDB binary not found at '{}'", bin));
    }
    let full_args = build_mariadb_client_args(manifest, args);
    if capture {
        run_capture(bin, &full_args, None)
    } else {
        Ok((String::new(), String::new(), spawn_inherit_and_exit(bin, &full_args, None)))
    }
}

fn query_sqlite_via_php(manifest: &RuntimeManifest, sqlite_path: &Path, sql: &str) -> Result<String, String> {
    let php_script = r#"
$dbPath = $argv[1];
$sql = $argv[2];
$pdo = new PDO('sqlite:' . $dbPath, null, null, [PDO::ATTR_ERRMODE => PDO::ERRMODE_EXCEPTION]);
$stmt = $pdo->query($sql);
if ($stmt === false) { echo json_encode(['ok' => true, 'rows' => []]); exit(0); }
$rows = $stmt->fetchAll(PDO::FETCH_ASSOC);
echo json_encode(['ok' => true, 'row_count' => count($rows), 'rows' => $rows], JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES);
"#;
    let args = vec![
        "-r".to_string(),
        php_script.trim().to_string(),
        sqlite_path.to_string_lossy().to_string(),
        sql.to_string(),
    ];
    let (stdout, stderr, code) = exec_php(manifest, None, &args, None, true)?;
    if code != 0 {
        return Err(if stderr.trim().is_empty() { stdout } else { stderr });
    }
    Ok(stdout)
}

fn resolve_site<'a>(manifest: &'a RuntimeManifest, selector: &str) -> Option<&'a dockpanel_runtime::SiteRuntimeEntry> {
    let clean = selector.trim().to_ascii_lowercase();
    manifest.sites.iter().find(|s| {
        s.id == selector || s.domain.to_ascii_lowercase() == clean
    })
}

fn execute_db_query(
    manifest: &RuntimeManifest,
    database: Option<&str>,
    site: Option<&str>,
    sql: &str,
) -> Result<String, String> {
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
                return run_mariadb_query(manifest, Some(db_name), sql);
            }
        }
    }
    run_mariadb_query(manifest, database, sql)
}

fn run_mariadb_query(
    manifest: &RuntimeManifest,
    database: Option<&str>,
    sql: &str,
) -> Result<String, String> {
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
        return Err(if stderr.trim().is_empty() { stdout } else { stderr });
    }
    Ok(stdout)
}

fn is_safe_url_path_segment(seg: &str) -> bool {
    !seg.is_empty()
        && seg.len() <= 253
        && !seg.contains("..")
        && seg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn call_wp_cli_api(manifest: &RuntimeManifest, site_ref: &str, command: &str) -> Result<Value, String> {
    let api_url = manifest
        .api_url
        .as_deref()
        .ok_or_else(|| "DockPanel Desktop is not currently running (api_url unset in runtime.json).".to_string())?;
    let site_id = resolve_site(manifest, site_ref)
        .map(|s| s.id.as_str())
        .unwrap_or(site_ref)
        .trim();
    if !is_safe_url_path_segment(site_id) {
        return Err(format!("Invalid site identifier '{}'", site_ref));
    }
    let url = format!("{}/sites/{}/wordpress/cli", api_url.trim_end_matches('/'), site_id);
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| format!("HTTP client error: {}", e))?;
    let mut req = client.post(&url).json(&json!({ "command": command }));
    let token_root = if !manifest.dockpanel_dir.trim().is_empty() {
        PathBuf::from(&manifest.dockpanel_dir)
    } else {
        dockpanel_root_dir()
    };
    if let Some(token) = dockpanel_runtime::read_api_token(&token_root) {
        req = req.header("Authorization", format!("Bearer {}", token));
    }
    let resp = req
        .send()
        .map_err(|e| format!("Failed connecting to DockPanel Desktop ({}): {}", url, e))?;
    let status = resp.status();
    let val: Value = resp
        .json()
        .map_err(|e| format!("Invalid API response ({}): {}", status, e))?;
    if !status.is_success() {
        let msg = val["error"].as_str().unwrap_or("WP-CLI request failed");
        return Err(format!("HTTP {}: {}", status, msg));
    }
    Ok(val)
}

fn mcp_tool_definitions() -> Value {
    json!([
        {
            "name": "get_runtime_env",
            "description": "Return active DockPanel Desktop runtime environment (installed PHP versions/binaries, MariaDB host/port/user/client paths, SHIMs dir, and registered local sites).",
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
                    "database": { "type": "string", "description": "MariaDB database name" },
                    "site": { "type": "string", "description": "Optional site domain or ID (uses site's WP DB or SQLite)" },
                    "sql": { "type": "string", "description": "SQL statement to execute" }
                },
                "required": ["sql"]
            }
        },
        {
            "name": "list_sites",
            "description": "List registered local DockPanel websites, their domains, URLs, PHP versions, document roots, and DB names.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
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
        }
    ])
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

            let tool_res = match name {
                "get_runtime_env" => serde_json::to_string_pretty(&manifest.redacted_for_output()).map_err(|e| e.to_string()),
                "list_php_versions" => serde_json::to_string_pretty(&json!({
                    "default": manifest.default_php_version,
                    "versions": manifest.php
                }))
                .map_err(|e| e.to_string()),
                "list_sites" => serde_json::to_string_pretty(&manifest.sites).map_err(|e| e.to_string()),
                "list_databases" => {
                    let mdb_out = run_mariadb_query(manifest, None, "SHOW DATABASES;");
                    let sqlite_sites: Vec<Value> = manifest
                        .sites
                        .iter()
                        .filter_map(|s| {
                            let sq = Path::new(&s.document_root).join("wp-content/database/.ht.sqlite");
                            if sq.is_file() {
                                Some(json!({ "domain": s.domain, "sqlite_path": sq.to_string_lossy() }))
                            } else {
                                None
                            }
                        })
                        .collect();
                    match mdb_out {
                        Ok(out) => serde_json::to_string_pretty(&json!({
                            "mariadb_host": manifest.mariadb.host,
                            "mariadb_port": manifest.mariadb.port,
                            "mariadb_databases_tsv": out,
                            "sqlite_sites": sqlite_sites
                        }))
                        .map_err(|e| e.to_string()),
                        Err(e) => Err(e),
                    }
                }
                "query_database" => {
                    let sql = args.get("sql").and_then(|v| v.as_str()).unwrap_or("");
                    if sql.trim().is_empty() {
                        Err("Missing required argument 'sql'".to_string())
                    } else {
                        execute_db_query(
                            manifest,
                            args.get("database").and_then(|v| v.as_str()),
                            args.get("site").and_then(|v| v.as_str()),
                            sql,
                        )
                    }
                }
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
                        exec_php(manifest, ver, &php_args, cwd.as_deref(), true).and_then(|(out, err, code)| {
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
                "wp_cli" => {
                    let site = args.get("site").and_then(|v| v.as_str()).unwrap_or("");
                    let cmd = args.get("command").and_then(|v| v.as_str()).unwrap_or("");
                    if site.is_empty() || cmd.is_empty() {
                        Err("Missing required 'site' or 'command'".to_string())
                    } else {
                        call_wp_cli_api(manifest, site, cmd)
                            .and_then(|v| serde_json::to_string_pretty(&v).map_err(|e| e.to_string()))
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
    0
}

fn print_usage() {
    println!(
        "DockPanel Desktop CLI & MCP Server\n\
Usage:\n\
  dockpanel env [--json]                 Show local PHP versions, MariaDB port/paths & sites\n\
  dockpanel php list [--json]            List installed PHP versions\n\
  dockpanel php <ver|auto> [args...]     Run specific PHP version (or auto-detect .php-version/site)\n\
  dockpanel sites list [--json]          List local sites\n\
  dockpanel db list [--json]             List MariaDB & SQLite databases\n\
  dockpanel db query --db <n>|--site <s> <sql>\n\
  dockpanel db shell [<db>] [args...]    Open MariaDB interactive client\n\
  dockpanel db dump <db> [args...]       Run mariadb-dump cleanly\n\
  dockpanel wp <domain> <cmd...>         Execute WP-CLI via DockPanel Desktop API\n\
  dockpanel mcp [--config]               Start STDIO MCP server (or print client config JSON)"
    );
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
                eprintln!("{}", e);
                std::process::exit(1);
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
            _ => Err(format!("Unsupported shim role '{}'", role)),
        };
        match res {
            Ok((_, _, code)) => std::process::exit(code),
            Err(e) => {
                eprintln!("{}", e);
                std::process::exit(1);
            }
        }
    }

    // 2. Direct `dockpanel` CLI / MCP subcommands
    let sub = rest.first().map(String::as_str).unwrap_or("");
    match sub {
        "" | "-h" | "--help" | "help" => {
            print_usage();
        }
        "mcp" => {
            if rest.iter().any(|a| a == "--config") {
                let exe = std::env::current_exe()
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_else(|_| "dockpanel".to_string());
                println!("{}", serde_json::to_string_pretty(&build_mcp_config_snippet(&exe)).unwrap());
                return;
            }
            std::process::exit(run_mcp_stdio_loop());
        }
        "env" | "status" => {
            let m = load_runtime_manifest().unwrap_or_else(|e| {
                eprintln!("{}", e);
                std::process::exit(1);
            });
            println!("{}", serde_json::to_string_pretty(&m.redacted_for_output()).unwrap());
        }
        "sites" => {
            let m = load_runtime_manifest().unwrap_or_else(|e| {
                eprintln!("{}", e);
                std::process::exit(1);
            });
            println!("{}", serde_json::to_string_pretty(&m.sites).unwrap());
        }
        "php" => {
            let m = load_runtime_manifest().unwrap_or_else(|e| {
                eprintln!("{}", e);
                std::process::exit(1);
            });
            let arg1 = rest.get(1).map(String::as_str).unwrap_or("list");
            if arg1 == "list" {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "default": m.default_php_version,
                        "versions": m.php
                    }))
                    .unwrap()
                );
                return;
            }
            let (ver, pass_args): (Option<&str>, &[String]) = if arg1 == "auto" {
                (None, if rest.len() > 2 { &rest[2..] } else { &[] })
            } else if normalize_php_version_token(arg1).is_some() {
                (Some(arg1), if rest.len() > 2 { &rest[2..] } else { &[] })
            } else {
                (None, &rest[1..])
            };
            let stripped = pass_args
                .strip_prefix(&["--".to_string()])
                .unwrap_or(pass_args);
            let cwd = std::env::current_dir().ok();
            match exec_php(&m, ver, stripped, cwd.as_deref(), false) {
                Ok((_, _, code)) => std::process::exit(code),
                Err(e) => {
                    eprintln!("{}", e);
                    std::process::exit(1);
                }
            }
        }
        "db" => {
            let m = load_runtime_manifest().unwrap_or_else(|e| {
                eprintln!("{}", e);
                std::process::exit(1);
            });
            let op = rest.get(1).map(String::as_str).unwrap_or("list");
            match op {
                "list" => match run_mariadb_query(&m, None, "SHOW DATABASES;") {
                    Ok(out) => print!("{}", out),
                    Err(e) => {
                        eprintln!("{}", e);
                        std::process::exit(1);
                    }
                },
                "shell" => {
                    let extra = if rest.len() > 2 { &rest[2..] } else { &[] };
                    match exec_mariadb_client(&m, false, extra, false) {
                        Ok((_, _, code)) => std::process::exit(code),
                        Err(e) => {
                            eprintln!("{}", e);
                            std::process::exit(1);
                        }
                    }
                }
                "dump" => {
                    let extra = if rest.len() > 2 { &rest[2..] } else { &[] };
                    match exec_mariadb_client(&m, true, extra, false) {
                        Ok((_, _, code)) => std::process::exit(code),
                        Err(e) => {
                            eprintln!("{}", e);
                            std::process::exit(1);
                        }
                    }
                }
                "query" => {
                    let mut db: Option<String> = None;
                    let mut site: Option<String> = None;
                    let mut sql_parts: Vec<String> = Vec::new();
                    let mut idx = 2;
                    while idx < rest.len() {
                        match rest[idx].as_str() {
                            "--db" if idx + 1 < rest.len() => {
                                db = Some(rest[idx + 1].clone());
                                idx += 2;
                            }
                            "--site" if idx + 1 < rest.len() => {
                                site = Some(rest[idx + 1].clone());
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
                        eprintln!("Usage: dockpanel db query [--db <name>] [--site <domain>] <sql>");
                        std::process::exit(1);
                    }
                    match execute_db_query(&m, db.as_deref(), site.as_deref(), &sql) {
                        Ok(out) => print!("{}", out),
                        Err(e) => {
                            eprintln!("{}", e);
                            std::process::exit(1);
                        }
                    }
                }
                _ => {
                    eprintln!("Unknown 'db' subcommand '{}'", op);
                    std::process::exit(1);
                }
            }
        }
        "wp" => {
            let m = load_runtime_manifest().unwrap_or_else(|e| {
                eprintln!("{}", e);
                std::process::exit(1);
            });
            if rest.len() < 3 {
                eprintln!("Usage: dockpanel wp <domain> <command...>");
                std::process::exit(1);
            }
            let site_ref = &rest[1];
            let cmd = rest[2..].join(" ");
            match call_wp_cli_api(&m, site_ref, &cmd) {
                Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap()),
                Err(e) => {
                    eprintln!("{}", e);
                    std::process::exit(1);
                }
            }
        }
        other => {
            eprintln!("Unknown subcommand '{}'\n", other);
            print_usage();
            std::process::exit(1);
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
        let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
        for expected in [
            "get_runtime_env",
            "list_php_versions",
            "run_php",
            "list_databases",
            "query_database",
            "list_sites",
            "wp_cli",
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
        assert_eq!(cfg["mcpServers"]["dockpanel"]["command"], r"C:\Users\dev\DockPanel\bin\shims\dockpanel.exe");
        assert_eq!(cfg["mcpServers"]["dockpanel"]["args"][0], "mcp");
    }
}

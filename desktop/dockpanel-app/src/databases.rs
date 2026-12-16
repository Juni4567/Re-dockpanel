use mysql::prelude::Queryable;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::fs;
use std::io::Write;
use std::path::PathBuf;

use crate::state::LocalSite;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalDatabase {
    pub id: String,
    pub site_id: Option<String>,
    pub stack_id: Option<String>,
    pub name: String,
    pub engine: String,
    pub db_user: String,
    pub container_id: Option<String>,
    pub port: Option<i32>,
    pub created_at: String,
    #[serde(skip)]
    pub file_path: PathBuf,
}

pub fn legacy_databases_dir() -> PathBuf {
    let user_profile = std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into());
    PathBuf::from(user_profile).join("DockPanel").join("databases")
}

pub fn databases_dir_for(sites_dir: &std::path::Path) -> PathBuf {
    sites_dir.join(".dockpanel-db").join("databases")
}

pub fn databases_dir() -> PathBuf {
    legacy_databases_dir()
}

pub fn sanitize_db_name(name: &str) -> Result<String, String> {
    let clean: String = name
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if clean.is_empty() {
        return Err("Database name must contain letters, digits, '-' or '_'".to_string());
    }
    Ok(clean)
}

pub fn discover_databases_with_mariadb(
    sites: &[LocalSite],
    sites_dir: &std::path::Path,
    mariadb_port: Option<u16>,
) -> Vec<LocalDatabase> {
    let mariadb_dir = crate::mariadb::mariadb_data_dir_for(sites_dir);
    let sqlite_root = databases_dir_for(sites_dir);
    let mut list = Vec::new();
    let mut wp_mariadb_map: std::collections::HashMap<String, (String, String)> =
        std::collections::HashMap::new();

    // 1. Auto-discover WordPress SQLite and MariaDB databases inside local sites
    for site in sites {
        let doc_root = if !site.document_root.trim().is_empty() {
            PathBuf::from(&site.document_root)
        } else {
            sites_dir.join(&site.domain)
        };
        let wp_sqlite = doc_root.join("wp-content").join("database").join(".ht.sqlite");
        if wp_sqlite.is_file() {
            list.push(LocalDatabase {
                id: format!("wp:{}", site.id),
                site_id: Some(site.id.clone()),
                stack_id: None,
                name: format!("{} (WordPress SQLite)", site.domain),
                engine: "sqlite".to_string(),
                db_user: "local".to_string(),
                container_id: None,
                port: None,
                created_at: site.created_at.clone(),
                file_path: wp_sqlite,
            });
        }
        for db_name in crate::state::AppState::site_mariadb_db_names(&doc_root) {
            wp_mariadb_map
                .entry(db_name)
                .or_insert_with(|| (site.id.clone(), site.created_at.clone()));
        }
    }

    // 2. Discover local MariaDB databases when MariaDB is active
    if let Some(port) = mariadb_port {
        if let Ok(names) = crate::mariadb::list_user_databases(port) {
            for db_name in names {
                let (site_id, created_at) = wp_mariadb_map
                    .get(&db_name)
                    .cloned()
                    .map(|(sid, ts)| (Some(sid), ts))
                    .unwrap_or_else(|| (None, chrono::Utc::now().to_rfc3339()));
                list.push(LocalDatabase {
                    id: format!("mariadb:{}", db_name),
                    site_id,
                    stack_id: None,
                    name: db_name,
                    engine: "mariadb".to_string(),
                    db_user: "root".to_string(),
                    container_id: None,
                    port: Some(port as i32),
                    created_at,
                    file_path: mariadb_dir.clone(),
                });
            }
        }
    }

    // 3. Discover standalone local SQLite databases in <sites_dir>\.dockpanel-db\databases
    if let Ok(rd) = fs::read_dir(&sqlite_root) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.eq_ignore_ascii_case("sqlite") || e.eq_ignore_ascii_case("db"))
                    .unwrap_or(false)
            {
                let stem = p
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("local")
                    .to_string();
                let fname = entry.file_name().to_string_lossy().to_string();
                list.push(LocalDatabase {
                    id: format!("local:{}", fname),
                    site_id: None,
                    stack_id: None,
                    name: stem,
                    engine: "sqlite".to_string(),
                    db_user: "local".to_string(),
                    container_id: None,
                    port: None,
                    created_at: chrono::Utc::now().to_rfc3339(),
                    file_path: p,
                });
            }
        }
    }

    list
}

#[allow(dead_code)]
pub fn discover_databases(sites: &[LocalSite], sites_dir: &std::path::Path) -> Vec<LocalDatabase> {
    discover_databases_with_mariadb(sites, sites_dir, None)
}

pub fn create_local_sqlite_db_in(root: &std::path::Path, name: &str) -> Result<LocalDatabase, String> {
    let clean = sanitize_db_name(name)?;
    fs::create_dir_all(root).map_err(|e| format!("Failed creating databases folder: {e}"))?;
    let file_name = format!("{clean}.sqlite");
    let path = root.join(&file_name);
    if path.exists() {
        return Err(format!("Database '{clean}' already exists"));
    }
    fs::write(&path, b"").map_err(|e| format!("Failed creating database file: {e}"))?;
    Ok(LocalDatabase {
        id: format!("local:{file_name}"),
        site_id: None,
        stack_id: None,
        name: clean,
        engine: "sqlite".to_string(),
        db_user: "local".to_string(),
        container_id: None,
        port: None,
        created_at: chrono::Utc::now().to_rfc3339(),
        file_path: path,
    })
}

#[allow(dead_code)]
pub fn create_local_sqlite_db(name: &str) -> Result<LocalDatabase, String> {
    create_local_sqlite_db_in(&databases_dir(), name)
}

/// Parses JSON emitted by PHP helper scripts even when row values contain `{...}`,
/// `\u0000`, or PHP warning prefixes before the JSON object.
pub fn parse_php_json_output(raw_stdout: &str) -> Result<serde_json::Value, String> {
    let trimmed = raw_stdout.trim();
    if let Some((_, after)) = trimmed.rsplit_once("__DOCKPANEL_JSON__") {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(after.trim()) {
            return Ok(v);
        }
    }
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed) {
        return Ok(v);
    }
    for (idx, _) in trimmed.match_indices('{') {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&trimmed[idx..]) {
            return Ok(v);
        }
    }
    for (idx, _) in trimmed.match_indices('[') {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&trimmed[idx..]) {
            return Ok(v);
        }
    }
    Err("Failed to parse PHP JSON output".to_string())
}

fn open_sqlite_conn(db_path: &std::path::Path) -> Result<rusqlite::Connection, String> {
    let conn = rusqlite::Connection::open(db_path)
        .map_err(|e| format!("Failed opening SQLite database: {e}"))?;
    let _ = conn.busy_timeout(std::time::Duration::from_secs(5));
    Ok(conn)
}

fn sqlite_value_to_string(v: rusqlite::types::ValueRef<'_>) -> String {
    match v {
        rusqlite::types::ValueRef::Null => "\\N".to_string(),
        rusqlite::types::ValueRef::Integer(i) => i.to_string(),
        rusqlite::types::ValueRef::Real(f) => f.to_string(),
        rusqlite::types::ValueRef::Text(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        rusqlite::types::ValueRef::Blob(bytes) => String::from_utf8_lossy(bytes).into_owned(),
    }
}

fn sqlite_value_to_sql_literal(v: rusqlite::types::ValueRef<'_>) -> String {
    match v {
        rusqlite::types::ValueRef::Null => "NULL".to_string(),
        rusqlite::types::ValueRef::Integer(i) => i.to_string(),
        rusqlite::types::ValueRef::Real(f) => {
            if f.is_finite() {
                f.to_string()
            } else {
                "NULL".to_string()
            }
        }
        rusqlite::types::ValueRef::Text(bytes) => {
            let s = String::from_utf8_lossy(bytes);
            format!("'{}'", s.replace('\'', "''"))
        }
        rusqlite::types::ValueRef::Blob(bytes) => {
            let mut out = String::with_capacity(bytes.len() * 2 + 3);
            out.push_str("X'");
            for b in bytes {
                use std::fmt::Write as _;
                let _ = write!(&mut out, "{b:02X}");
            }
            out.push('\'');
            out
        }
    }
}

/// Returns `true` when `sql` contains more than one statement separated by `;`
/// outside string literals, quoted identifiers, or SQL comments.
fn has_multiple_sql_statements(sql: &str) -> bool {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut in_line_comment = false;
    let mut in_block_comment = false;
    let mut saw_semicolon = false;

    while i < len {
        let b = bytes[i];
        let next = if i + 1 < len { Some(bytes[i + 1]) } else { None };

        if in_line_comment {
            if b == b'\n' {
                in_line_comment = false;
            }
            i += 1;
            continue;
        }
        if in_block_comment {
            if b == b'*' && next == Some(b'/') {
                in_block_comment = false;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if in_single {
            if b == b'\'' {
                if next == Some(b'\'') {
                    i += 2;
                } else {
                    in_single = false;
                    i += 1;
                }
            } else {
                i += 1;
            }
            continue;
        }
        if in_double {
            if b == b'"' {
                if next == Some(b'"') {
                    i += 2;
                } else {
                    in_double = false;
                    i += 1;
                }
            } else {
                i += 1;
            }
            continue;
        }

        if b == b'-' && next == Some(b'-') {
            in_line_comment = true;
            i += 2;
            continue;
        }
        if b == b'/' && next == Some(b'*') {
            in_block_comment = true;
            i += 2;
            continue;
        }
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if saw_semicolon {
            return true;
        }
        if b == b'\'' {
            in_single = true;
        } else if b == b'"' {
            in_double = true;
        } else if b == b';' {
            saw_semicolon = true;
        }
        i += 1;
    }
    false
}

fn sqlite_scalar_u64(conn: &rusqlite::Connection, sql: &str) -> u64 {
    conn.query_row(sql, [], |row| {
        match row.get_ref_unwrap(0) {
            rusqlite::types::ValueRef::Integer(i) => Ok(i.max(0) as u64),
            rusqlite::types::ValueRef::Real(f) => Ok(if f > 0.0 { f as u64 } else { 0 }),
            rusqlite::types::ValueRef::Text(b) => {
                Ok(String::from_utf8_lossy(b).trim().parse::<u64>().unwrap_or(0))
            }
            _ => Ok(0),
        }
    })
    .unwrap_or(0)
}

pub fn run_sqlite_query(db_path: &std::path::Path, sql: &str) -> Result<serde_json::Value, String> {
    let start = std::time::Instant::now();
    if sql.trim().is_empty() {
        return Ok(json!({
            "columns": [],
            "rows": [],
            "row_count": 0,
            "affected_rows": 0,
            "execution_time_ms": 0,
            "truncated": false
        }));
    }

    let conn = open_sqlite_conn(db_path)?;

    if has_multiple_sql_statements(sql) {
        conn.execute_batch(sql).map_err(|e| e.to_string())?;
        return Ok(json!({
            "columns": [],
            "rows": [],
            "row_count": 0,
            "affected_rows": 0,
            "execution_time_ms": start.elapsed().as_millis() as u64,
            "truncated": false
        }));
    }

    let mut stmt = conn.prepare(sql).map_err(|e| e.to_string())?;
    let col_count = stmt.column_count();

    if col_count > 0 {
        let cols: Vec<String> = (0..col_count)
            .map(|i| {
                stmt.column_name(i)
                    .map(|s| s.to_string())
                    .unwrap_or_else(|_| format!("col_{i}"))
            })
            .collect();
        let mut rows: Vec<Vec<String>> = Vec::new();
        let mut truncated = false;
        let mut rows_iter = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(row) = rows_iter.next().map_err(|e| e.to_string())? {
            if rows.len() >= 500 {
                truncated = true;
                break;
            }
            let vals: Vec<String> = (0..col_count)
                .map(|i| sqlite_value_to_string(row.get_ref_unwrap(i)))
                .collect();
            rows.push(vals);
        }
        return Ok(json!({
            "columns": cols,
            "rows": rows,
            "row_count": rows.len(),
            "affected_rows": 0,
            "execution_time_ms": start.elapsed().as_millis() as u64,
            "truncated": truncated
        }));
    }

    let affected = stmt.execute([]).map_err(|e| e.to_string())? as u64;
    Ok(json!({
        "columns": [],
        "rows": [],
        "row_count": 0,
        "affected_rows": affected,
        "execution_time_ms": start.elapsed().as_millis() as u64,
        "truncated": false
    }))
}

fn validate_dump_filename(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.contains("..")
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains(':')
    {
        return Err("Invalid dump filename".to_string());
    }
    Ok(trimmed.to_string())
}

pub fn database_dumps_dir(db: &LocalDatabase) -> PathBuf {
    let safe_id: String = db
        .id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    let base = if db.engine == "mariadb"
        && db.file_path.file_name().and_then(|n| n.to_str()) == Some("mariadb-data")
    {
        db.file_path
            .parent()
            .map(|p| p.join("databases"))
            .unwrap_or_else(databases_dir)
    } else if db.id.starts_with("local:") {
        db.file_path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(databases_dir)
    } else if db.id.starts_with("wp:") {
        // wp:<id> lives at <site_dir>/wp-content/database/.ht.sqlite -> store dumps inside
        // <site_dir>/wp-content/database/dumps or sibling .dockpanel-db if under sites_dir.
        db.file_path
            .parent()
            .map(|p| p.join("dumps"))
            .unwrap_or_else(databases_dir)
    } else {
        databases_dir()
    };
    if db.id.starts_with("wp:") {
        base.join(safe_id)
    } else {
        base.join("dumps").join(safe_id)
    }
}

pub fn list_dumps(db: &LocalDatabase) -> Vec<serde_json::Value> {
    let dir = database_dumps_dir(db);
    if !dir.is_dir() {
        return Vec::new();
    }
    let mut items = Vec::new();
    if let Ok(rd) = fs::read_dir(&dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_file() {
                if let Ok(meta) = entry.metadata() {
                    let filename = entry.file_name().to_string_lossy().to_string();
                    let created_at = meta
                        .modified()
                        .ok()
                        .map(|t| chrono::DateTime::<chrono::Utc>::from(t).to_rfc3339())
                        .unwrap_or_else(|| chrono::Utc::now().to_rfc3339());
                    items.push(json!({
                        "filename": filename,
                        "size_bytes": meta.len(),
                        "created_at": created_at,
                    }));
                }
            }
        }
    }
    items.sort_by(|a, b| {
        b["created_at"]
            .as_str()
            .unwrap_or("")
            .cmp(a["created_at"].as_str().unwrap_or(""))
    });
    items
}

pub fn export_sqlite_dump(db: &LocalDatabase) -> Result<String, String> {
    let dir = database_dumps_dir(db);
    fs::create_dir_all(&dir).map_err(|e| format!("Failed creating dumps folder: {e}"))?;

    let clean_name = sanitize_db_name(&db.name).unwrap_or_else(|_| "database".to_string());
    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S");
    let sql_filename = format!("{clean_name}_{stamp}.sql");
    let sql_path = dir.join(&sql_filename);

    let export_native = || -> Result<(), String> {
        let conn = open_sqlite_conn(&db.file_path)?;
        let file = fs::File::create(&sql_path)
            .map_err(|e| format!("Failed creating SQL dump file: {e}"))?;
        let mut writer = std::io::BufWriter::with_capacity(64 * 1024, file);
        writeln!(
            writer,
            "-- DockPanel Desktop SQLite Dump\nPRAGMA foreign_keys=OFF;\nBEGIN TRANSACTION;"
        )
        .map_err(|e| e.to_string())?;

        let tables: Vec<(String, Option<String>)> = {
            let mut stmt = conn
                .prepare("SELECT name, sql FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name")
                .map_err(|e| e.to_string())?;
            let mapped = stmt
                .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)))
                .map_err(|e| e.to_string())?;
            mapped.filter_map(|r| r.ok()).collect()
        };

        for (name, create_sql) in tables {
            let qname = format!("\"{}\"", name.replace('"', "\"\""));
            if let Some(ddl) = create_sql.filter(|s| !s.trim().is_empty()) {
                writeln!(writer, "DROP TABLE IF EXISTS {qname};").map_err(|e| e.to_string())?;
                writeln!(writer, "{ddl};").map_err(|e| e.to_string())?;
            }
            let mut row_stmt = conn
                .prepare(&format!("SELECT * FROM {qname}"))
                .map_err(|e| e.to_string())?;
            let col_count = row_stmt.column_count();
            let cols_header = (0..col_count)
                .map(|i| {
                    let c = row_stmt.column_name(i).unwrap_or("col");
                    format!("\"{}\"", c.replace('"', "\"\""))
                })
                .collect::<Vec<_>>()
                .join(",");
            let mut rows_iter = row_stmt.query([]).map_err(|e| e.to_string())?;
            while let Some(row) = rows_iter.next().map_err(|e| e.to_string())? {
                let vals = (0..col_count)
                    .map(|i| sqlite_value_to_sql_literal(row.get_ref_unwrap(i)))
                    .collect::<Vec<_>>()
                    .join(",");
                writeln!(writer, "INSERT INTO {qname} ({cols_header}) VALUES ({vals});")
                    .map_err(|e| e.to_string())?;
            }
        }

        // Preserve secondary indexes, views, and triggers
        {
            let mut idx_stmt = conn
                .prepare("SELECT sql FROM sqlite_master WHERE type IN ('index','trigger','view') AND sql IS NOT NULL AND name NOT LIKE 'sqlite_%' ORDER BY type, name")
                .map_err(|e| e.to_string())?;
            let mut idx_rows = idx_stmt.query([]).map_err(|e| e.to_string())?;
            while let Some(row) = idx_rows.next().map_err(|e| e.to_string())? {
                if let Ok(ddl) = row.get::<_, String>(0) {
                    if !ddl.trim().is_empty() {
                        writeln!(writer, "{ddl};").map_err(|e| e.to_string())?;
                    }
                }
            }
        }

        writeln!(writer, "COMMIT;").map_err(|e| e.to_string())?;
        writer.flush().map_err(|e| e.to_string())?;
        Ok(())
    };

    if export_native().is_ok() && sql_path.is_file() {
        return Ok(sql_filename);
    }
    let _ = fs::remove_file(&sql_path);

    let bin_filename = format!("{clean_name}_{stamp}.sqlite");
    fs::copy(&db.file_path, dir.join(&bin_filename))
        .map_err(|e| format!("Failed exporting database: {e}"))?;
    Ok(bin_filename)
}

fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;
    for b in input.bytes() {
        if b == b'=' || b.is_ascii_whitespace() {
            continue;
        }
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err("Invalid base64 character in upload".to_string()),
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    Ok(out)
}

pub fn upload_dump(
    db: &LocalDatabase,
    filename: &str,
    base64_content: &str,
    auto_import: bool,
) -> Result<String, String> {
    let clean = validate_dump_filename(filename)?;
    let bytes = decode_base64(base64_content)?;
    let dir = database_dumps_dir(db);
    fs::create_dir_all(&dir).map_err(|e| format!("Failed creating dumps folder: {e}"))?;
    let target = dir.join(&clean);
    fs::write(&target, bytes).map_err(|e| format!("Failed saving dump file: {e}"))?;
    if auto_import {
        import_dump(db, &clean)?;
    }
    Ok(clean)
}

pub fn import_dump(db: &LocalDatabase, filename: &str) -> Result<(), String> {
    let clean = validate_dump_filename(filename)?;
    let target = database_dumps_dir(db).join(&clean);
    if !target.is_file() {
        return Err("Dump file not found".to_string());
    }
    if clean.to_ascii_lowercase().ends_with(".sqlite") || clean.to_ascii_lowercase().ends_with(".db") {
        fs::copy(&target, &db.file_path).map_err(|e| format!("Failed restoring SQLite file: {e}"))?;
        return Ok(());
    }

    let sql = fs::read_to_string(&target)
        .map_err(|e| format!("Failed reading SQL dump: {e}"))?;
    let conn = open_sqlite_conn(&db.file_path)?;
    conn.execute_batch(&sql)
        .map_err(|e| format!("Import failed: {e}"))?;
    Ok(())
}

pub fn delete_dump(db: &LocalDatabase, filename: &str) -> Result<(), String> {
    let clean = validate_dump_filename(filename)?;
    let target = database_dumps_dir(db).join(&clean);
    if !target.is_file() {
        return Err("Dump file not found".to_string());
    }
    fs::remove_file(&target).map_err(|e| format!("Failed deleting dump: {e}"))
}

/// Derives a sanitized database identifier from a domain name, preserving a `_wp` suffix
/// when `current_db_name` uses DockPanel's WordPress naming convention.
pub fn derive_db_name_from_domain(current_db_name: &str, domain: &str) -> Result<String, String> {
    let bare = domain
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_start_matches("//");
    let host_only = bare.split('/').next().unwrap_or("").split(':').next().unwrap_or("");
    let mut normalized = String::with_capacity(host_only.len());
    let mut prev_underscore = false;
    for ch in host_only.chars() {
        if ch.is_ascii_alphanumeric() {
            normalized.push(ch.to_ascii_lowercase());
            prev_underscore = false;
        } else if !prev_underscore {
            normalized.push('_');
            prev_underscore = true;
        }
    }
    let trimmed = normalized.trim_matches('_').to_string();
    if trimmed.is_empty() {
        return Err("Invalid domain for database name derivation".to_string());
    }
    let has_wp_suffix = current_db_name.to_ascii_lowercase().ends_with("_wp");
    let mut candidate = if has_wp_suffix && !trimmed.ends_with("_wp") {
        let max_base = 64usize.saturating_sub(3);
        let base: String = trimmed.chars().take(max_base).collect();
        format!("{}_wp", base.trim_end_matches('_'))
    } else {
        trimmed.chars().take(64).collect()
    };
    if candidate.is_empty() {
        candidate = "database".to_string();
    }
    sanitize_db_name(&candidate)
}

/// Rewrites `CREATE DATABASE` and `USE` statements in a SQL dump from `old_db` to `new_db`.
pub fn rewrite_sql_db_name_references(sql: &str, old_db: &str, new_db: &str) -> String {
    let old_clean = old_db.trim();
    let new_clean = new_db.trim();
    if old_clean.is_empty() || new_clean.is_empty() || old_clean == new_clean {
        return sql.to_string();
    }
    let patterns = [
        (format!("`{old_clean}`"), format!("`{new_clean}`")),
        (format!("\"{old_clean}\""), format!("\"{new_clean}\"")),
    ];
    let mut out = String::with_capacity(sql.len());
    for line in sql.split_inclusive('\n') {
        let upper = line.trim_start().to_ascii_uppercase();
        let is_db_stmt = upper.starts_with("CREATE DATABASE ")
            || upper.starts_with("USE ")
            || upper.starts_with("DROP DATABASE ")
            || upper.starts_with("-- CURRENT DATABASE:");
        if is_db_stmt {
            let mut replaced = line.to_string();
            for (pat, rep) in &patterns {
                replaced = replaced.replace(pat, rep);
            }
            if upper.starts_with("USE ") && replaced == line {
                // Handle unquoted `USE old_db;`
                let trimmed = line.trim_start();
                let indent_len = line.len() - trimmed.len();
                let indent = &line[..indent_len];
                let rest = trimmed[4..].trim();
                let rest_no_semi = rest.trim_end_matches(';').trim();
                if rest_no_semi == old_clean {
                    let semi = if rest.ends_with(';') { ";" } else { "" };
                    let nl = if line.ends_with('\n') { "\n" } else { "" };
                    replaced = format!("{indent}USE `{new_clean}`{semi}{nl}");
                }
            }
            out.push_str(&replaced);
        } else {
            out.push_str(line);
        }
    }
    out
}

/// Stages a SQL dump to `dst_path`, optionally rewriting domain references (serialization-safe)
/// and database-level `CREATE DATABASE` / `USE` statements.
pub fn rewrite_sql_file_for_domain_and_db(
    src_path: &std::path::Path,
    dst_path: &std::path::Path,
    source_domain: Option<&str>,
    target_domain: Option<&str>,
    old_db: Option<&str>,
    new_db: Option<&str>,
) -> Result<usize, String> {
    let raw_bytes = fs::read(src_path).map_err(|e| format!("Failed reading dump file: {e}"))?;
    let fname = src_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("dump.sql");
    let (is_sqlite, sql_bytes, _) = crate::wordpress::unpack_uploaded_db_bytes(fname, &raw_bytes)?;
    if is_sqlite {
        return Err("Cannot rewrite SQL domains inside a binary SQLite file".to_string());
    }
    let src_dom = source_domain.map(str::trim).unwrap_or("");
    let dst_dom = target_domain.map(str::trim).unwrap_or("");
    let mut replacements = 0usize;

    let domain_rewritten_bytes = if !src_dom.is_empty() && !dst_dom.is_empty() && !src_dom.eq_ignore_ascii_case(dst_dom) {
        let mut out_buf = Vec::with_capacity(sql_bytes.len());
        let cursor = std::io::Cursor::new(&sql_bytes);
        replacements = crate::live_sync::rewrite_domains_stream(
            cursor,
            &mut out_buf,
            sql_bytes.len() as u64,
            src_dom,
            dst_dom,
            |_, _, _| {},
        )
        .map_err(|e| format!("Domain rewrite failed: {e}"))?;
        out_buf
    } else {
        sql_bytes
    };

    let old_d = old_db.map(str::trim).unwrap_or("");
    let new_d = new_db.map(str::trim).unwrap_or("");
    if !old_d.is_empty() && !new_d.is_empty() && old_d != new_d {
        let text = String::from_utf8_lossy(&domain_rewritten_bytes);
        let updated = rewrite_sql_db_name_references(&text, old_d, new_d);
        fs::write(dst_path, updated.as_bytes()).map_err(|e| format!("Failed writing rewritten dump: {e}"))?;
    } else {
        fs::write(dst_path, &domain_rewritten_bytes).map_err(|e| format!("Failed writing rewritten dump: {e}"))?;
    }

    Ok(replacements)
}

/// Renames a standalone SQLite database file (`local:<filename>`) to `<new_db_name>.sqlite`.
pub fn rename_sqlite_database_file(db: &LocalDatabase, new_db_name: &str) -> Result<PathBuf, String> {
    let clean = sanitize_db_name(new_db_name)?;
    let parent = db
        .file_path
        .parent()
        .ok_or_else(|| "Invalid SQLite database path".to_string())?;
    let target = parent.join(format!("{clean}.sqlite"));
    if target == db.file_path {
        return Ok(target);
    }
    if target.exists() {
        return Err(format!("Database '{clean}' already exists"));
    }
    fs::rename(&db.file_path, &target)
        .map_err(|e| format!("Failed renaming SQLite database file: {e}"))?;
    // Move WAL/SHM sidecars if present
    for ext in ["wal", "shm"] {
        let old_sidecar = PathBuf::from(format!("{}-{ext}", db.file_path.display()));
        if old_sidecar.is_file() {
            let new_sidecar = PathBuf::from(format!("{}-{ext}", target.display()));
            let _ = fs::rename(old_sidecar, new_sidecar);
        }
    }
    Ok(target)
}

// ── Database Health, Optimization & Pruning Tools ──────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DbTableHealth {
    pub name: String,
    pub rows: u64,
    pub data_bytes: u64,
    pub index_bytes: u64,
    pub overhead_bytes: u64,
    pub engine: String,
    pub dead_tuples: u64,
    pub needs_optimize: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WpBloatStats {
    pub detected: bool,
    pub table_prefix: String,
    pub revisions: u64,
    pub auto_drafts: u64,
    pub trashed_posts: u64,
    pub spam_comments: u64,
    pub trashed_comments: u64,
    pub orphaned_meta: u64,
    pub expired_transients: u64,
    pub total_transients: u64,
    pub autoload_bytes: u64,
    pub autoload_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DbHealthReport {
    pub database_id: String,
    pub database_name: String,
    pub engine: String,
    pub total_bytes: u64,
    pub data_bytes: u64,
    pub index_bytes: u64,
    pub overhead_bytes: u64,
    pub table_count: usize,
    pub fragmented_table_count: usize,
    pub dump_count: usize,
    pub dump_bytes: u64,
    pub integrity: String,
    pub tables: Vec<DbTableHealth>,
    pub wp_bloat: WpBloatStats,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DbOptimizeRequest {
    #[serde(default)]
    pub action: Option<String>,
    #[serde(default)]
    pub tables: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DbOptimizeTableResult {
    pub table: String,
    pub status: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DbOptimizeReport {
    pub ok: bool,
    pub action: String,
    pub engine: String,
    pub tables_processed: usize,
    pub size_before_bytes: u64,
    pub size_after_bytes: u64,
    pub reclaimed_bytes: u64,
    pub integrity_status: String,
    pub results: Vec<DbOptimizeTableResult>,
}

fn default_keep_recent_orders() -> u64 {
    100
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DbPruneRequest {
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub keep_dumps: Option<usize>,
    #[serde(default)]
    pub older_than_days: Option<u64>,
    #[serde(default)]
    pub optimize_after: bool,
    #[serde(default)]
    pub truncate_tables: Vec<String>,
    #[serde(default = "default_keep_recent_orders")]
    pub keep_recent_orders: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DbPruneReport {
    pub ok: bool,
    pub dry_run: bool,
    pub rows_deleted: u64,
    pub dumps_deleted: usize,
    pub reclaimed_bytes: u64,
    pub optimized: bool,
    pub breakdown: serde_json::Value,
}

fn is_safe_sql_ident(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn parse_u64_cell(v: Option<&serde_json::Value>) -> u64 {
    v.and_then(|x| {
        x.as_u64()
            .or_else(|| x.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
    })
    .unwrap_or(0)
}

fn detect_wp_prefix_from_tables(table_names: &[String]) -> Option<String> {
    let lower_set: std::collections::HashSet<String> =
        table_names.iter().map(|t| t.to_ascii_lowercase()).collect();
    for tbl in table_names {
        let lower = tbl.to_ascii_lowercase();
        if let Some(prefix) = lower.strip_suffix("options") {
            let has_posts = lower_set.contains(&format!("{}posts", prefix));
            let has_postmeta = lower_set.contains(&format!("{}postmeta", prefix));
            if (prefix.is_empty() || is_safe_sql_ident(prefix)) && has_posts && has_postmeta {
                return Some(tbl[..prefix.len()].to_string());
            }
        }
    }
    None
}

fn run_db_scalar_u64(db: &LocalDatabase, sql: &str) -> u64 {
    let res = if db.engine == "mariadb" {
        let Some(port) = db.port.and_then(|p| u16::try_from(p).ok()) else {
            return 0;
        };
        crate::mariadb::run_mysql_query(port, Some(&db.name), sql)
    } else {
        run_sqlite_query(&db.file_path, sql)
    };
    res.ok()
        .and_then(|v| v["rows"].as_array()?.first()?.as_array()?.first().cloned())
        .map(|cell| parse_u64_cell(Some(&cell)))
        .unwrap_or(0)
}

fn run_db_dml_count(db: &LocalDatabase, count_sql: &str, delete_sql: &str, dry_run: bool) -> Result<u64, String> {
    let count = run_db_scalar_u64(db, count_sql);
    if dry_run || count == 0 {
        return Ok(count);
    }
    if db.engine == "mariadb" {
        let port = db
            .port
            .and_then(|p| u16::try_from(p).ok())
            .ok_or_else(|| "MariaDB port unavailable".to_string())?;
        crate::mariadb::run_mysql_query(port, Some(&db.name), delete_sql)?;
    } else {
        let res = run_sqlite_query(&db.file_path, delete_sql)?;
        let affected = res["affected_rows"].as_u64().unwrap_or(count);
        return Ok(affected.max(count));
    }
    Ok(count)
}

fn collect_wp_bloat_with_runner<F>(
    is_mariadb: bool,
    table_names: &[String],
    mut run_scalar: F,
) -> WpBloatStats
where
    F: FnMut(&str) -> u64,
{
    let Some(prefix) = detect_wp_prefix_from_tables(table_names) else {
        return WpBloatStats::default();
    };
    let q = if is_mariadb { '`' } else { '"' };
    let posts = format!("{q}{}posts{q}", prefix);
    let postmeta = format!("{q}{}postmeta{q}", prefix);
    let comments = format!("{q}{}comments{q}", prefix);
    let commentmeta = format!("{q}{}commentmeta{q}", prefix);
    let options = format!("{q}{}options{q}", prefix);

    let has_comments = table_names
        .iter()
        .any(|t| t.eq_ignore_ascii_case(&format!("{}comments", prefix)));
    let has_commentmeta = table_names
        .iter()
        .any(|t| t.eq_ignore_ascii_case(&format!("{}commentmeta", prefix)));

    let revisions = run_scalar(&format!("SELECT COUNT(*) FROM {posts} WHERE post_type = 'revision'"));
    let auto_drafts = run_scalar(&format!("SELECT COUNT(*) FROM {posts} WHERE post_status = 'auto-draft'"));
    let trashed_posts = run_scalar(&format!("SELECT COUNT(*) FROM {posts} WHERE post_status = 'trash'"));
    let spam_comments = if has_comments {
        run_scalar(&format!("SELECT COUNT(*) FROM {comments} WHERE comment_approved = 'spam'"))
    } else {
        0
    };
    let trashed_comments = if has_comments {
        run_scalar(&format!("SELECT COUNT(*) FROM {comments} WHERE comment_approved = 'trash'"))
    } else {
        0
    };
    let orphaned_postmeta = run_scalar(&format!(
        "SELECT COUNT(*) FROM {postmeta} pm LEFT JOIN {posts} p ON p.ID = pm.post_id WHERE p.ID IS NULL"
    ));
    let orphaned_commentmeta = if has_comments && has_commentmeta {
        run_scalar(&format!(
            "SELECT COUNT(*) FROM {commentmeta} cm LEFT JOIN {comments} c ON c.comment_ID = cm.comment_id WHERE c.comment_ID IS NULL"
        ))
    } else {
        0
    };
    let total_transients = run_scalar(&format!(
        "SELECT COUNT(*) FROM {options} WHERE option_name LIKE '\\_transient\\_%' ESCAPE '\\' OR option_name LIKE '\\_site\\_transient\\_%' ESCAPE '\\'"
    ));
    let now_epoch = chrono::Utc::now().timestamp();
    let int_cast = if is_mariadb { "UNSIGNED" } else { "INTEGER" };
    let expired_transients = run_scalar(&format!(
        "SELECT COUNT(*) FROM {options} WHERE (option_name LIKE '\\_transient\\_timeout\\_%' ESCAPE '\\' OR option_name LIKE '\\_site\\_transient\\_timeout\\_%' ESCAPE '\\') AND CAST(option_value AS {int_cast}) < {now_epoch}"
    ));
    let autoload_count = run_scalar(&format!(
        "SELECT COUNT(*) FROM {options} WHERE autoload IN ('yes', 'on', 'auto', 'auto-on')"
    ));
    let autoload_bytes = if is_mariadb {
        run_scalar(&format!(
            "SELECT COALESCE(SUM(OCTET_LENGTH(option_value)), 0) FROM {options} WHERE autoload IN ('yes', 'on', 'auto', 'auto-on')"
        ))
    } else {
        run_scalar(&format!(
            "SELECT COALESCE(SUM(LENGTH(CAST(option_value AS BLOB))), 0) FROM {options} WHERE autoload IN ('yes', 'on', 'auto', 'auto-on')"
        ))
    };

    WpBloatStats {
        detected: true,
        table_prefix: prefix,
        revisions,
        auto_drafts,
        trashed_posts,
        spam_comments,
        trashed_comments,
        orphaned_meta: orphaned_postmeta + orphaned_commentmeta,
        expired_transients,
        total_transients,
        autoload_bytes,
        autoload_count,
    }
}

fn collect_wp_bloat(db: &LocalDatabase, table_names: &[String]) -> WpBloatStats {
    collect_wp_bloat_with_runner(db.engine == "mariadb", table_names, |sql| {
        run_db_scalar_u64(db, sql)
    })
}

pub fn database_dump_stats(db: &LocalDatabase) -> (usize, u64) {
    let dumps = list_dumps(db);
    let count = dumps.len();
    let bytes: u64 = dumps
        .iter()
        .filter_map(|d| d.get("size_bytes").and_then(|v| v.as_u64()))
        .sum();
    (count, bytes)
}

pub fn database_disk_size_bytes(db: &LocalDatabase) -> u64 {
    if db.engine == "mariadb" {
        if let Some(port) = db.port.and_then(|p| u16::try_from(p).ok()) {
            let sql = format!(
                "SELECT COALESCE(SUM(data_length + index_length + data_free), 0) FROM information_schema.TABLES WHERE table_schema='{}'",
                db.name.replace('\'', "''")
            );
            if let Ok(v) = crate::mariadb::run_mysql_query(port, None, &sql) {
                return parse_u64_cell(v["rows"][0].get(0));
            }
        }
        return 0;
    }
    let main = fs::metadata(&db.file_path).map(|m| m.len()).unwrap_or(0);
    let wal = fs::metadata(format!("{}-wal", db.file_path.display()))
        .map(|m| m.len())
        .unwrap_or(0);
    let journal = fs::metadata(format!("{}-journal", db.file_path.display()))
        .map(|m| m.len())
        .unwrap_or(0);
    main + wal + journal
}

pub fn inspect_database_health(db: &LocalDatabase) -> Result<DbHealthReport, String> {
    let (dump_count, dump_bytes) = database_dump_stats(db);

    if db.engine == "mariadb" {
        let port = db
            .port
            .and_then(|p| u16::try_from(p).ok())
            .ok_or_else(|| "MariaDB daemon is not running".to_string())?;
        let sql = format!(
            "SELECT table_name, COALESCE(engine, 'InnoDB'), COALESCE(table_rows, 0), COALESCE(data_length, 0), COALESCE(index_length, 0), COALESCE(data_free, 0) FROM information_schema.TABLES WHERE table_schema='{}' ORDER BY (data_length + index_length + data_free) DESC",
            db.name.replace('\'', "''")
        );
        let qr = crate::mariadb::run_mysql_query(port, None, &sql)?;
        let mut tables = Vec::new();
        let mut table_names = Vec::new();
        let mut data_bytes = 0u64;
        let mut index_bytes = 0u64;
        let mut overhead_bytes = 0u64;
        let mut fragmented = 0usize;

        if let Some(rows) = qr["rows"].as_array() {
            for r in rows {
                let Some(arr) = r.as_array() else { continue };
                let name = arr.first().and_then(|v| v.as_str()).unwrap_or("").to_string();
                if name.is_empty() {
                    continue;
                }
                let engine = arr.get(1).and_then(|v| v.as_str()).unwrap_or("InnoDB").to_string();
                let rows_cnt = parse_u64_cell(arr.get(2));
                let data_len = parse_u64_cell(arr.get(3));
                let idx_len = parse_u64_cell(arr.get(4));
                let free_len = parse_u64_cell(arr.get(5));
                let needs_opt = free_len >= 64 * 1024 || (data_len > 0 && free_len * 10 > data_len);
                if needs_opt {
                    fragmented += 1;
                }
                data_bytes += data_len;
                index_bytes += idx_len;
                overhead_bytes += free_len;
                table_names.push(name.clone());
                tables.push(DbTableHealth {
                    name,
                    rows: rows_cnt,
                    data_bytes: data_len,
                    index_bytes: idx_len,
                    overhead_bytes: free_len,
                    engine,
                    dead_tuples: 0,
                    needs_optimize: needs_opt,
                });
            }
        }

        let wp_bloat = collect_wp_bloat(db, &table_names);
        return Ok(DbHealthReport {
            database_id: db.id.clone(),
            database_name: db.name.clone(),
            engine: db.engine.clone(),
            total_bytes: data_bytes + index_bytes + overhead_bytes,
            data_bytes,
            index_bytes,
            overhead_bytes,
            table_count: tables.len(),
            fragmented_table_count: fragmented,
            dump_count,
            dump_bytes,
            integrity: "ok".to_string(),
            tables,
            wp_bloat,
        });
    }

    // SQLite inspection — single native rusqlite connection for all pragmas, table counts & WP bloat.
    let conn = open_sqlite_conn(&db.file_path)?;
    let page_count = sqlite_scalar_u64(&conn, "PRAGMA page_count");
    let page_size = sqlite_scalar_u64(&conn, "PRAGMA page_size").max(4096);
    let freelist_count = sqlite_scalar_u64(&conn, "PRAGMA freelist_count");
    let overhead_bytes = freelist_count.saturating_mul(page_size);
    let wal_bytes = fs::metadata(format!("{}-wal", db.file_path.display()))
        .map(|m| m.len())
        .unwrap_or(0);
    let total_bytes = database_disk_size_bytes(db).max(page_count.saturating_mul(page_size));
    let data_bytes = total_bytes.saturating_sub(overhead_bytes + wal_bytes);

    let integrity = conn
        .query_row("PRAGMA integrity_check(1)", [], |row| row.get::<_, String>(0))
        .map(|s| if s.eq_ignore_ascii_case("ok") { "ok".to_string() } else { s })
        .unwrap_or_else(|_| "unknown".to_string());

    let raw_names: Vec<String> = {
        let mut stmt = conn
            .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name")
            .map_err(|e| e.to_string())?;
        let mapped = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        mapped.filter_map(|r| r.ok()).collect()
    };
    let mut table_names = Vec::new();
    let mut tables = Vec::new();
    for name in raw_names {
        if !is_safe_sql_ident(&name) {
            continue;
        }
        let row_cnt = sqlite_scalar_u64(&conn, &format!("SELECT COUNT(*) FROM \"{}\"", name));
        table_names.push(name.clone());
        tables.push(DbTableHealth {
            name,
            rows: row_cnt,
            data_bytes: 0,
            index_bytes: 0,
            overhead_bytes: 0,
            engine: "SQLite".to_string(),
            dead_tuples: 0,
            needs_optimize: overhead_bytes > 4096,
        });
    }

    let wp_bloat = collect_wp_bloat_with_runner(false, &table_names, |sql| {
        sqlite_scalar_u64(&conn, sql)
    });
    Ok(DbHealthReport {
        database_id: db.id.clone(),
        database_name: db.name.clone(),
        engine: db.engine.clone(),
        total_bytes,
        data_bytes,
        index_bytes: 0,
        overhead_bytes: overhead_bytes + wal_bytes,
        table_count: tables.len(),
        fragmented_table_count: if overhead_bytes > 4096 { tables.len() } else { 0 },
        dump_count,
        dump_bytes,
        integrity,
        tables,
        wp_bloat,
    })
}

pub fn optimize_database(db: &LocalDatabase, req: &DbOptimizeRequest) -> Result<DbOptimizeReport, String> {
    let action = req
        .action
        .as_deref()
        .unwrap_or("optimize")
        .trim()
        .to_ascii_lowercase();
    if !matches!(action.as_str(), "optimize" | "analyze" | "repair" | "check") {
        return Err("Unsupported optimization action (expected optimize, analyze, repair, or check)".to_string());
    }

    let before = database_disk_size_bytes(db);

    if db.engine == "mariadb" {
        let port = db
            .port
            .and_then(|p| u16::try_from(p).ok())
            .ok_or_else(|| "MariaDB daemon is not running".to_string())?;
        let target_tables: Vec<String> = if let Some(ref requested) = req.tables {
            let mut valid = Vec::new();
            for t in requested {
                if !is_safe_sql_ident(t) {
                    return Err(format!("Invalid table name '{}'", t));
                }
                valid.push(t.clone());
            }
            valid
        } else {
            let qr = crate::mariadb::run_mysql_query(
                port,
                Some(&db.name),
                "SELECT table_name FROM information_schema.TABLES WHERE table_schema = DATABASE() ORDER BY table_name",
            )?;
            qr["rows"]
                .as_array()
                .map(|rows| {
                    rows.iter()
                        .filter_map(|r| r.as_array()?.first()?.as_str().map(String::from))
                        .filter(|t| is_safe_sql_ident(t))
                        .collect()
                })
                .unwrap_or_default()
        };

        let verb = match action.as_str() {
            "analyze" => "ANALYZE TABLE",
            "repair" => "REPAIR TABLE",
            "check" => "CHECK TABLE",
            _ => "OPTIMIZE TABLE",
        };

        let mut results = Vec::new();
        for tbl in &target_tables {
            let res = crate::mariadb::run_mysql_query(
                port,
                Some(&db.name),
                &format!("{} `{}`", verb, tbl),
            );
            match res {
                Ok(v) => {
                    let msg = v["rows"]
                        .as_array()
                        .and_then(|rows| rows.last())
                        .and_then(|r| r.get(3))
                        .and_then(|m| m.as_str())
                        .unwrap_or("OK")
                        .to_string();
                    results.push(DbOptimizeTableResult {
                        table: tbl.clone(),
                        status: "ok".to_string(),
                        message: msg,
                    });
                }
                Err(e) => {
                    results.push(DbOptimizeTableResult {
                        table: tbl.clone(),
                        status: "error".to_string(),
                        message: e,
                    });
                }
            }
        }

        let after = database_disk_size_bytes(db);
        return Ok(DbOptimizeReport {
            ok: true,
            action,
            engine: db.engine.clone(),
            tables_processed: results.len(),
            size_before_bytes: before,
            size_after_bytes: after,
            reclaimed_bytes: before.saturating_sub(after),
            integrity_status: "ok".to_string(),
            results,
        });
    }

    // SQLite optimization
    let _ = run_sqlite_query(&db.file_path, "PRAGMA wal_checkpoint(TRUNCATE)");
    let mut results = Vec::new();
    match action.as_str() {
        "check" => {
            let chk = run_sqlite_query(&db.file_path, "PRAGMA integrity_check")?;
            let msg = chk["rows"][0][0].as_str().unwrap_or("ok").to_string();
            results.push(DbOptimizeTableResult {
                table: db.name.clone(),
                status: if msg.eq_ignore_ascii_case("ok") { "ok" } else { "warn" }.to_string(),
                message: format!("integrity_check: {}", msg),
            });
        }
        "analyze" => {
            run_sqlite_query(&db.file_path, "ANALYZE")?;
            results.push(DbOptimizeTableResult {
                table: db.name.clone(),
                status: "ok".to_string(),
                message: "Query planner statistics updated (ANALYZE)".to_string(),
            });
        }
        _ => {
            run_sqlite_query(&db.file_path, "VACUUM")?;
            let _ = run_sqlite_query(&db.file_path, "PRAGMA optimize");
            let _ = run_sqlite_query(&db.file_path, "ANALYZE");
            results.push(DbOptimizeTableResult {
                table: db.name.clone(),
                status: "ok".to_string(),
                message: "Compacted free pages (VACUUM) & refreshed statistics".to_string(),
            });
        }
    }

    let integrity_q = run_sqlite_query(&db.file_path, "PRAGMA integrity_check(1)").ok();
    let integrity_status = integrity_q
        .as_ref()
        .and_then(|v| v["rows"][0][0].as_str())
        .unwrap_or("ok")
        .to_string();
    let after = database_disk_size_bytes(db);

    Ok(DbOptimizeReport {
        ok: true,
        action,
        engine: db.engine.clone(),
        tables_processed: results.len(),
        size_before_bytes: before,
        size_after_bytes: after,
        reclaimed_bytes: before.saturating_sub(after),
        integrity_status,
        results,
    })
}

pub fn prune_dumps(
    db: &LocalDatabase,
    keep_latest: Option<usize>,
    older_than_days: Option<u64>,
) -> Result<(usize, u64), String> {
    let dir = database_dumps_dir(db);
    if !dir.is_dir() {
        return Ok((0, 0));
    }

    let mut entries: Vec<(PathBuf, u64, std::time::SystemTime)> = Vec::new();
    if let Ok(rd) = fs::read_dir(&dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if !p.is_file() {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            let mtime = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
            entries.push((p, meta.len(), mtime));
        }
    }
    // Sort newest first
    entries.sort_by(|a, b| b.2.cmp(&a.2));

    let cutoff = older_than_days.and_then(|days| {
        std::time::SystemTime::now().checked_sub(std::time::Duration::from_secs(days * 86400))
    });

    let mut deleted = 0usize;
    let mut reclaimed = 0u64;
    for (idx, (path, len, mtime)) in entries.iter().enumerate() {
        let exceeds_keep = keep_latest.map(|k| idx >= k).unwrap_or(false);
        let exceeds_age = cutoff.map(|c| *mtime < c).unwrap_or(false);
        if exceeds_keep || exceeds_age {
            if fs::remove_file(path).is_ok() {
                deleted += 1;
                reclaimed += *len;
            }
        }
    }

    Ok((deleted, reclaimed))
}

pub fn prune_database(db: &LocalDatabase, req: &DbPruneRequest) -> Result<DbPruneReport, String> {
    let health_before = inspect_database_health(db)?;
    let size_before = database_disk_size_bytes(db);
    let mut breakdown = serde_json::Map::new();
    let mut rows_deleted = 0u64;
    let q = if db.engine == "mariadb" { '`' } else { '"' };

    if health_before.wp_bloat.detected {
        let prefix = &health_before.wp_bloat.table_prefix;
        let posts = format!("{q}{}posts{q}", prefix);
        let postmeta = format!("{q}{}postmeta{q}", prefix);
        let comments = format!("{q}{}comments{q}", prefix);
        let commentmeta = format!("{q}{}commentmeta{q}", prefix);
        let options = format!("{q}{}options{q}", prefix);
        let has_comments = health_before
            .tables
            .iter()
            .any(|t| t.name.eq_ignore_ascii_case(&format!("{}comments", prefix)));
        let has_commentmeta = health_before
            .tables
            .iter()
            .any(|t| t.name.eq_ignore_ascii_case(&format!("{}commentmeta", prefix)));

        for cat in &req.categories {
            let deleted = match cat.as_str() {
                "revisions" => run_db_dml_count(
                    db,
                    &format!("SELECT COUNT(*) FROM {posts} WHERE post_type = 'revision'"),
                    &format!("DELETE FROM {posts} WHERE post_type = 'revision'"),
                    req.dry_run,
                )?,
                "auto_drafts" => run_db_dml_count(
                    db,
                    &format!("SELECT COUNT(*) FROM {posts} WHERE post_status = 'auto-draft'"),
                    &format!("DELETE FROM {posts} WHERE post_status = 'auto-draft'"),
                    req.dry_run,
                )?,
                "trashed_posts" => run_db_dml_count(
                    db,
                    &format!("SELECT COUNT(*) FROM {posts} WHERE post_status = 'trash'"),
                    &format!("DELETE FROM {posts} WHERE post_status = 'trash'"),
                    req.dry_run,
                )?,
                "spam_comments" if has_comments => run_db_dml_count(
                    db,
                    &format!("SELECT COUNT(*) FROM {comments} WHERE comment_approved IN ('spam', 'trash')"),
                    &format!("DELETE FROM {comments} WHERE comment_approved IN ('spam', 'trash')"),
                    req.dry_run,
                )?,
                "orphaned_meta" => {
                    let pm = run_db_dml_count(
                        db,
                        &format!("SELECT COUNT(*) FROM {postmeta} pm LEFT JOIN {posts} p ON p.ID = pm.post_id WHERE p.ID IS NULL"),
                        &format!("DELETE FROM {postmeta} WHERE post_id NOT IN (SELECT ID FROM {posts})"),
                        req.dry_run,
                    )?;
                    let cm = if has_comments && has_commentmeta {
                        run_db_dml_count(
                            db,
                            &format!("SELECT COUNT(*) FROM {commentmeta} cm LEFT JOIN {comments} c ON c.comment_ID = cm.comment_id WHERE c.comment_ID IS NULL"),
                            &format!("DELETE FROM {commentmeta} WHERE comment_id NOT IN (SELECT comment_ID FROM {comments})"),
                            req.dry_run,
                        )?
                    } else {
                        0
                    };
                    pm + cm
                }
                "expired_transients" => {
                    let now_epoch = chrono::Utc::now().timestamp();
                    let int_cast = if db.engine == "mariadb" { "UNSIGNED" } else { "INTEGER" };
                    let expired_cnt = run_db_scalar_u64(
                        db,
                        &format!("SELECT COUNT(*) FROM {options} WHERE (option_name LIKE '\\_transient\\_timeout\\_%' ESCAPE '\\' OR option_name LIKE '\\_site\\_transient\\_timeout\\_%' ESCAPE '\\') AND CAST(option_value AS {int_cast}) < {now_epoch}"),
                    );
                    if !req.dry_run && expired_cnt > 0 {
                        if db.engine == "mariadb" {
                            let port = db.port.and_then(|p| u16::try_from(p).ok()).unwrap_or(3306);
                            let _ = crate::mariadb::run_mysql_query(
                                port,
                                Some(&db.name),
                                &format!("DELETE a, b FROM {options} a JOIN {options} b ON a.option_name = REPLACE(b.option_name, '_timeout_', '_') WHERE (b.option_name LIKE '\\_transient\\_timeout\\_%' ESCAPE '\\' OR b.option_name LIKE '\\_site\\_transient\\_timeout\\_%' ESCAPE '\\') AND CAST(b.option_value AS UNSIGNED) < {now_epoch}"),
                            );
                        } else {
                            let _ = run_sqlite_query(
                                &db.file_path,
                                &format!("DELETE FROM {options} WHERE option_name IN (SELECT REPLACE(option_name, '_timeout_', '_') FROM {options} WHERE (option_name LIKE '\\_transient\\_timeout\\_%' ESCAPE '\\' OR option_name LIKE '\\_site\\_transient\\_timeout\\_%' ESCAPE '\\') AND CAST(option_value AS INTEGER) < {now_epoch})"),
                            );
                        }
                        let _ = run_db_dml_count(
                            db,
                            &format!("SELECT COUNT(*) FROM {options} WHERE (option_name LIKE '\\_transient\\_timeout\\_%' ESCAPE '\\' OR option_name LIKE '\\_site\\_transient\\_timeout\\_%' ESCAPE '\\') AND CAST(option_value AS {int_cast}) < {now_epoch}"),
                            &format!("DELETE FROM {options} WHERE (option_name LIKE '\\_transient\\_timeout\\_%' ESCAPE '\\' OR option_name LIKE '\\_site\\_transient\\_timeout\\_%' ESCAPE '\\') AND CAST(option_value AS {int_cast}) < {now_epoch}"),
                            false,
                        );
                    }
                    expired_cnt
                }
                "all_transients" => run_db_dml_count(
                    db,
                    &format!("SELECT COUNT(*) FROM {options} WHERE option_name LIKE '\\_transient\\_%' ESCAPE '\\' OR option_name LIKE '\\_site\\_transient\\_%' ESCAPE '\\'"),
                    &format!("DELETE FROM {options} WHERE option_name LIKE '\\_transient\\_%' ESCAPE '\\' OR option_name LIKE '\\_site\\_transient\\_%' ESCAPE '\\'"),
                    req.dry_run,
                )?,
                "wc_cancelled_failed_orders" => prune_wc_orders(
                    db,
                    &health_before,
                    prefix,
                    &["wc-cancelled", "wc-failed", "wc-trash", "trash"],
                    0,
                    req.dry_run,
                )?,
                "wc_old_completed_orders" => prune_wc_orders(
                    db,
                    &health_before,
                    prefix,
                    &["wc-completed", "wc-refunded"],
                    req.keep_recent_orders,
                    req.dry_run,
                )?,
                "wc_order_notes" if has_comments => prune_wc_order_notes(
                    db,
                    prefix,
                    has_commentmeta,
                    req.dry_run,
                )?,
                "plugin_locks" => run_db_dml_count_chunked(
                    db,
                    &format!("SELECT COUNT(*) FROM {options} WHERE option_name LIKE '\\_updraft\\_lock\\_%' ESCAPE '\\' OR option_name LIKE 'updraft\\_lock\\_%' ESCAPE '\\'"),
                    &format!("DELETE FROM {options} WHERE option_name LIKE '\\_updraft\\_lock\\_%' ESCAPE '\\' OR option_name LIKE 'updraft\\_lock\\_%' ESCAPE '\\'"),
                    req.dry_run,
                )?,
                "action_scheduler" => prune_action_scheduler(db, &health_before, prefix, req.dry_run)?,
                "wc_sessions" => prune_wc_sessions(db, &health_before, prefix, req.dry_run)?,
                _ => 0,
            };
            rows_deleted += deleted;
            breakdown.insert(cat.clone(), serde_json::json!(deleted));
        }
    }

    // Explicit table truncation (if requested)
    if !req.truncate_tables.is_empty() {
        let mut trunc_rows = 0u64;
        for tbl in &req.truncate_tables {
            if !is_safe_sql_ident(tbl) {
                return Err(format!("Invalid table name '{}'", tbl));
            }
            let del = if db.engine == "mariadb" {
                run_db_dml_count(
                    db,
                    &format!("SELECT COUNT(*) FROM `{}`", tbl),
                    &format!("TRUNCATE TABLE `{}`", tbl),
                    req.dry_run,
                )?
            } else {
                run_db_dml_count(
                    db,
                    &format!("SELECT COUNT(*) FROM \"{}\"", tbl),
                    &format!("DELETE FROM \"{}\"", tbl),
                    req.dry_run,
                )?
            };
            trunc_rows += del;
            rows_deleted += del;
        }
        breakdown.insert("truncated_rows".to_string(), serde_json::json!(trunc_rows));
    }

    let mut dumps_deleted = 0usize;
    let mut dumps_reclaimed = 0u64;
    if !req.dry_run && (req.keep_dumps.is_some() || req.older_than_days.is_some()) {
        let (cnt, bytes) = prune_dumps(db, req.keep_dumps, req.older_than_days)?;
        dumps_deleted = cnt;
        dumps_reclaimed = bytes;
        breakdown.insert("dumps_deleted".to_string(), serde_json::json!(cnt));
    }

    let mut optimized = false;
    let mut reclaimed_bytes = dumps_reclaimed;
    if !req.dry_run && req.optimize_after {
        let opt = optimize_database(
            db,
            &DbOptimizeRequest {
                action: Some("optimize".to_string()),
                tables: None,
            },
        )?;
        optimized = opt.ok;
        reclaimed_bytes += size_before.saturating_sub(opt.size_after_bytes);
    } else if !req.dry_run {
        let after = database_disk_size_bytes(db);
        reclaimed_bytes += size_before.saturating_sub(after);
    }

    Ok(DbPruneReport {
        ok: true,
        dry_run: req.dry_run,
        rows_deleted,
        dumps_deleted,
        reclaimed_bytes,
        optimized,
        breakdown: serde_json::Value::Object(breakdown),
    })
}

fn has_table(health: &DbHealthReport, name: &str) -> bool {
    health.tables.iter().any(|t| t.name.eq_ignore_ascii_case(name))
}

fn run_db_dml_count_chunked(
    db: &LocalDatabase,
    count_sql: &str,
    delete_sql: &str,
    dry_run: bool,
) -> Result<u64, String> {
    let count = run_db_scalar_u64(db, count_sql);
    if dry_run || count == 0 {
        return Ok(count);
    }
    if db.engine == "mariadb" {
        let port = db
            .port
            .and_then(|p| u16::try_from(p).ok())
            .ok_or_else(|| "MariaDB port unavailable".to_string())?;
        let chunk_sql = format!("{delete_sql} LIMIT 25000");
        let total = crate::mariadb::with_mysql_conn(port, Some(&db.name), |conn| {
            let mut deleted = 0u64;
            loop {
                conn.query_drop(&chunk_sql)?;
                let affected = conn.affected_rows();
                if affected == 0 {
                    break;
                }
                deleted = deleted.saturating_add(affected);
                if affected < 25_000 {
                    break;
                }
            }
            Ok(deleted)
        })?;
        return Ok(if total > 0 { total } else { count });
    }
    run_db_dml_count(db, count_sql, delete_sql, false)
}

fn prune_wc_order_notes(
    db: &LocalDatabase,
    prefix: &str,
    has_commentmeta: bool,
    dry_run: bool,
) -> Result<u64, String> {
    let q = if db.engine == "mariadb" { '`' } else { '"' };
    let comments = format!("{q}{}comments{q}", prefix);
    let commentmeta = format!("{q}{}commentmeta{q}", prefix);
    let cnt = run_db_scalar_u64(
        db,
        &format!("SELECT COUNT(*) FROM {comments} WHERE comment_type = 'order_note'"),
    );
    if dry_run || cnt == 0 {
        return Ok(cnt);
    }
    let del_c = run_db_dml_count_chunked(
        db,
        &format!("SELECT COUNT(*) FROM {comments} WHERE comment_type = 'order_note'"),
        &format!("DELETE FROM {comments} WHERE comment_type = 'order_note'"),
        false,
    )?;
    if has_commentmeta {
        let _ = run_db_dml_count_chunked(
            db,
            &format!("SELECT COUNT(*) FROM {commentmeta} cm LEFT JOIN {comments} c ON c.comment_ID = cm.comment_id WHERE c.comment_ID IS NULL"),
            &format!("DELETE FROM {commentmeta} WHERE comment_id NOT IN (SELECT comment_ID FROM {comments})"),
            false,
        );
    }
    Ok(del_c)
}

fn prune_action_scheduler(
    db: &LocalDatabase,
    health: &DbHealthReport,
    prefix: &str,
    dry_run: bool,
) -> Result<u64, String> {
    let actions_tbl = format!("{}actionscheduler_actions", prefix);
    let logs_tbl = format!("{}actionscheduler_logs", prefix);
    let has_actions = has_table(health, &actions_tbl);
    let has_logs = has_table(health, &logs_tbl);
    if !has_actions && !has_logs {
        return Ok(0);
    }
    let q = if db.engine == "mariadb" { '`' } else { '"' };
    let mut total = 0u64;
    if has_actions {
        let a_q = format!("{q}{actions_tbl}{q}");
        let del = run_db_dml_count_chunked(
            db,
            &format!("SELECT COUNT(*) FROM {a_q} WHERE status IN ('complete', 'canceled', 'failed')"),
            &format!("DELETE FROM {a_q} WHERE status IN ('complete', 'canceled', 'failed')"),
            dry_run,
        )?;
        total += del;
    }
    if has_logs {
        let l_q = format!("{q}{logs_tbl}{q}");
        let del = if has_actions {
            let a_q = format!("{q}{actions_tbl}{q}");
            run_db_dml_count_chunked(
                db,
                &format!("SELECT COUNT(*) FROM {l_q} l LEFT JOIN {a_q} a ON a.action_id = l.action_id WHERE a.action_id IS NULL"),
                &format!("DELETE FROM {l_q} WHERE action_id NOT IN (SELECT action_id FROM {a_q})"),
                dry_run,
            )?
        } else {
            run_db_dml_count_chunked(
                db,
                &format!("SELECT COUNT(*) FROM {l_q}"),
                &format!("DELETE FROM {l_q}"),
                dry_run,
            )?
        };
        total += del;
    }
    Ok(total)
}

fn prune_wc_sessions(
    db: &LocalDatabase,
    health: &DbHealthReport,
    prefix: &str,
    dry_run: bool,
) -> Result<u64, String> {
    let sess_tbl = format!("{}woocommerce_sessions", prefix);
    if !has_table(health, &sess_tbl) {
        return Ok(0);
    }
    let q = if db.engine == "mariadb" { '`' } else { '"' };
    let s_q = format!("{q}{sess_tbl}{q}");
    run_db_dml_count(
        db,
        &format!("SELECT COUNT(*) FROM {s_q}"),
        if db.engine == "mariadb" {
            format!("TRUNCATE TABLE {s_q}")
        } else {
            format!("DELETE FROM {s_q}")
        }
        .as_str(),
        dry_run,
    )
}

fn prune_wc_orders(
    db: &LocalDatabase,
    health: &DbHealthReport,
    prefix: &str,
    statuses: &[&str],
    keep_recent: u64,
    dry_run: bool,
) -> Result<u64, String> {
    let q = if db.engine == "mariadb" { '`' } else { '"' };
    let posts = format!("{q}{}posts{q}", prefix);
    let status_list = statuses
        .iter()
        .map(|s| format!("'{}'", s.replace('\'', "''")))
        .collect::<Vec<_>>()
        .join(",");

    let cutoff_id: Option<u64> = if keep_recent > 0 {
        let min_kept = run_db_scalar_u64(
            db,
            &format!(
                "SELECT COALESCE(MIN(ID), 0) FROM (SELECT ID FROM {posts} WHERE post_type IN ('shop_order', 'shop_order_refund') AND post_status IN ({status_list}) ORDER BY ID DESC LIMIT {keep_recent}) t"
            ),
        );
        if min_kept == 0 {
            return Ok(0);
        }
        Some(min_kept)
    } else {
        None
    };

    let id_filter = cutoff_id
        .map(|cid| format!(" AND ID < {cid}"))
        .unwrap_or_default();
    let order_count = run_db_scalar_u64(
        db,
        &format!(
            "SELECT COUNT(*) FROM {posts} WHERE post_type IN ('shop_order', 'shop_order_refund') AND post_status IN ({status_list}){id_filter}"
        ),
    );
    if dry_run || order_count == 0 {
        return Ok(order_count);
    }

    if db.engine != "mariadb" {
        return run_db_dml_count(
            db,
            &format!(
                "SELECT COUNT(*) FROM {posts} WHERE post_type IN ('shop_order', 'shop_order_refund') AND post_status IN ({status_list}){id_filter}"
            ),
            &format!(
                "DELETE FROM {posts} WHERE post_type IN ('shop_order', 'shop_order_refund') AND post_status IN ({status_list}){id_filter}"
            ),
            false,
        );
    }

    let port = db
        .port
        .and_then(|p| u16::try_from(p).ok())
        .ok_or_else(|| "MariaDB port unavailable".to_string())?;

    let has_comments = has_table(health, &format!("{}comments", prefix));
    let has_commentmeta = has_table(health, &format!("{}commentmeta", prefix));
    let has_order_items = has_table(health, &format!("{}woocommerce_order_items", prefix));
    let has_order_itemmeta = has_table(health, &format!("{}woocommerce_order_itemmeta", prefix));
    let has_order_stats = has_table(health, &format!("{}wc_order_stats", prefix));
    let has_prod_lookup = has_table(health, &format!("{}wc_order_product_lookup", prefix));
    let has_tax_lookup = has_table(health, &format!("{}wc_order_tax_lookup", prefix));
    let has_coupon_lookup = has_table(health, &format!("{}wc_order_coupon_lookup", prefix));

    let id_cond = cutoff_id
        .filter(|&cid| cid > 0)
        .map(|cid| format!(" AND ID < {cid}"))
        .unwrap_or_default();

    let deleted = crate::mariadb::with_mysql_conn(port, Some(&db.name), |conn| {
        let mut total = 0u64;
        let select_sql = format!(
            "SELECT ID FROM `{prefix}posts` WHERE post_type IN ('shop_order','shop_order_refund') AND post_status IN ({status_list}){id_cond} ORDER BY ID ASC LIMIT 2000"
        );
        loop {
            let ids: Vec<u64> = conn.query(&select_sql)?;
            if ids.is_empty() {
                break;
            }
            let in_list = ids
                .iter()
                .map(|id| id.to_string())
                .collect::<Vec<_>>()
                .join(",");

            let mut run_del = |sql: String| -> Result<(), mysql::Error> {
                conn.query_drop(sql)?;
                total = total.saturating_add(conn.affected_rows());
                Ok(())
            };

            run_del(format!("DELETE FROM `{prefix}postmeta` WHERE post_id IN ({in_list})"))?;
            if has_comments {
                if has_commentmeta {
                    run_del(format!(
                        "DELETE cm FROM `{prefix}commentmeta` cm JOIN `{prefix}comments` c ON c.comment_ID = cm.comment_id WHERE c.comment_post_ID IN ({in_list})"
                    ))?;
                }
                run_del(format!(
                    "DELETE FROM `{prefix}comments` WHERE comment_post_ID IN ({in_list})"
                ))?;
            }
            if has_order_items {
                if has_order_itemmeta {
                    run_del(format!(
                        "DELETE oim FROM `{prefix}woocommerce_order_itemmeta` oim JOIN `{prefix}woocommerce_order_items` oi ON oi.order_item_id = oim.order_item_id WHERE oi.order_id IN ({in_list})"
                    ))?;
                }
                run_del(format!(
                    "DELETE FROM `{prefix}woocommerce_order_items` WHERE order_id IN ({in_list})"
                ))?;
            }
            if has_order_stats {
                run_del(format!(
                    "DELETE FROM `{prefix}wc_order_stats` WHERE order_id IN ({in_list})"
                ))?;
            }
            if has_prod_lookup {
                run_del(format!(
                    "DELETE FROM `{prefix}wc_order_product_lookup` WHERE order_id IN ({in_list})"
                ))?;
            }
            if has_tax_lookup {
                run_del(format!(
                    "DELETE FROM `{prefix}wc_order_tax_lookup` WHERE order_id IN ({in_list})"
                ))?;
            }
            if has_coupon_lookup {
                run_del(format!(
                    "DELETE FROM `{prefix}wc_order_coupon_lookup` WHERE order_id IN ({in_list})"
                ))?;
            }
            run_del(format!("DELETE FROM `{prefix}posts` WHERE ID IN ({in_list})"))?;
        }
        Ok(total)
    })?;
    Ok(if deleted > 0 { deleted } else { order_count })
}

pub fn analyze_database_deep_bloat(
    db: &LocalDatabase,
    keep_recent_orders: u64,
) -> Result<serde_json::Value, String> {
    let health = inspect_database_health(db)?;
    let top_tables: Vec<serde_json::Value> = health
        .tables
        .iter()
        .take(12)
        .map(|t| {
            json!({
                "name": t.name,
                "rows": t.rows,
                "total_bytes": t.data_bytes + t.index_bytes + t.overhead_bytes,
                "data_bytes": t.data_bytes,
                "index_bytes": t.index_bytes,
                "overhead_bytes": t.overhead_bytes,
            })
        })
        .collect();

    if !health.wp_bloat.detected {
        return Ok(json!({
            "database_id": db.id,
            "database_name": db.name,
            "engine": db.engine,
            "total_bytes": health.total_bytes,
            "wp_detected": false,
            "top_tables": top_tables,
            "post_types": [],
            "top_meta_keys": [],
            "categories": [],
        }));
    }

    let prefix = &health.wp_bloat.table_prefix;
    let q = if db.engine == "mariadb" { '`' } else { '"' };
    let posts = format!("{q}{}posts{q}", prefix);
    let postmeta = format!("{q}{}postmeta{q}", prefix);
    let comments = format!("{q}{}comments{q}", prefix);
    let options = format!("{q}{}options{q}", prefix);

    let run_q = |sql: &str| -> Vec<Vec<serde_json::Value>> {
        let res = if db.engine == "mariadb" {
            let Some(port) = db.port.and_then(|p| u16::try_from(p).ok()) else {
                return Vec::new();
            };
            crate::mariadb::run_mysql_query(port, Some(&db.name), sql)
        } else {
            run_sqlite_query(&db.file_path, sql)
        };
        res.ok()
            .and_then(|v| v["rows"].as_array().cloned())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|r| r.as_array().cloned())
            .collect()
    };

    let post_types: Vec<serde_json::Value> = run_q(&format!(
        "SELECT COALESCE(post_type, ''), COALESCE(post_status, ''), COUNT(*) AS cnt FROM {posts} GROUP BY post_type, post_status ORDER BY cnt DESC LIMIT 15"
    ))
    .into_iter()
    .map(|r| {
        json!({
            "post_type": r.first().and_then(|v| v.as_str()).unwrap_or(""),
            "post_status": r.get(1).and_then(|v| v.as_str()).unwrap_or(""),
            "count": parse_u64_cell(r.get(2)),
        })
    })
    .collect();

    let len_fn = if db.engine == "mariadb" { "OCTET_LENGTH" } else { "LENGTH" };
    let top_meta_keys: Vec<serde_json::Value> = run_q(&format!(
        "SELECT COALESCE(meta_key, ''), COUNT(*) AS cnt, COALESCE(SUM({len_fn}(meta_value)), 0) AS val_bytes FROM {postmeta} GROUP BY meta_key ORDER BY cnt DESC LIMIT 15"
    ))
    .into_iter()
    .map(|r| {
        json!({
            "meta_key": r.first().and_then(|v| v.as_str()).unwrap_or(""),
            "count": parse_u64_cell(r.get(1)),
            "value_bytes": parse_u64_cell(r.get(2)),
        })
    })
    .collect();

    let wc_cancelled_failed = run_db_scalar_u64(
        db,
        &format!("SELECT COUNT(*) FROM {posts} WHERE post_type IN ('shop_order', 'shop_order_refund') AND post_status IN ('wc-cancelled', 'wc-failed', 'wc-trash', 'trash')"),
    );
    let wc_completed = run_db_scalar_u64(
        db,
        &format!("SELECT COUNT(*) FROM {posts} WHERE post_type IN ('shop_order', 'shop_order_refund') AND post_status IN ('wc-completed', 'wc-refunded')"),
    );
    let wc_completed_excess = wc_completed.saturating_sub(keep_recent_orders);

    let wc_order_notes = if has_table(&health, &format!("{}comments", prefix)) {
        run_db_scalar_u64(
            db,
            &format!("SELECT COUNT(*) FROM {comments} WHERE comment_type = 'order_note'"),
        )
    } else {
        0
    };

    let updraft_locks = run_db_scalar_u64(
        db,
        &format!("SELECT COUNT(*) FROM {options} WHERE option_name LIKE '\\_updraft\\_lock\\_%' ESCAPE '\\' OR option_name LIKE 'updraft\\_lock\\_%' ESCAPE '\\'"),
    );

    let actions_tbl = format!("{}actionscheduler_actions", prefix);
    let logs_tbl = format!("{}actionscheduler_logs", prefix);
    let mut action_scheduler_cnt = 0u64;
    if has_table(&health, &actions_tbl) {
        action_scheduler_cnt += run_db_scalar_u64(
            db,
            &format!("SELECT COUNT(*) FROM {q}{actions_tbl}{q} WHERE status IN ('complete', 'canceled', 'failed')"),
        );
    }
    if has_table(&health, &logs_tbl) {
        action_scheduler_cnt += run_db_scalar_u64(
            db,
            &format!("SELECT COUNT(*) FROM {q}{logs_tbl}{q}"),
        );
    }

    let sess_tbl = format!("{}woocommerce_sessions", prefix);
    let wc_sessions = if has_table(&health, &sess_tbl) {
        run_db_scalar_u64(db, &format!("SELECT COUNT(*) FROM {q}{sess_tbl}{q}"))
    } else {
        0
    };

    let categories = vec![
        json!({
            "id": "wc_cancelled_failed_orders",
            "label": "Cancelled / Failed WooCommerce Orders (+ meta & order items)",
            "count": wc_cancelled_failed,
            "safe_for_local_dev": true,
            "description": "Cascades deletion across posts, postmeta, order items/meta, order notes, and WC lookup tables."
        }),
        json!({
            "id": "wc_old_completed_orders",
            "label": format!("Older Completed Orders (keep newest {})", keep_recent_orders),
            "count": wc_completed_excess,
            "total_completed": wc_completed,
            "safe_for_local_dev": true,
            "description": "Keeps your latest orders for local checkout/order testing and purges historical order rows & postmeta."
        }),
        json!({
            "id": "wc_order_notes",
            "label": "WooCommerce Order Notes (wp_comments)",
            "count": wc_order_notes,
            "safe_for_local_dev": true,
            "description": "Removes automated gateway/status order notes while preserving blog comments and reviews."
        }),
        json!({
            "id": "plugin_locks",
            "label": "Stale Plugin Backup Locks (updraft_lock_*)",
            "count": updraft_locks,
            "safe_for_local_dev": true,
            "description": "Removes accumulated UpdraftPlus lock rows from wp_options."
        }),
        json!({
            "id": "action_scheduler",
            "label": "Action Scheduler Completed Actions & Logs",
            "count": action_scheduler_cnt,
            "safe_for_local_dev": true,
            "description": "Clears finished/canceled/failed background task history."
        }),
        json!({
            "id": "wc_sessions",
            "label": "WooCommerce Visitor Sessions",
            "count": wc_sessions,
            "safe_for_local_dev": true,
            "description": "Clears transient cart/session rows in woocommerce_sessions."
        }),
    ];

    Ok(json!({
        "database_id": db.id,
        "database_name": db.name,
        "engine": db.engine,
        "total_bytes": health.total_bytes,
        "wp_detected": true,
        "table_prefix": prefix,
        "top_tables": top_tables,
        "post_types": post_types,
        "top_meta_keys": top_meta_keys,
        "categories": categories,
    }))
}

pub fn linked_database_names_and_ids(
    sites: &[LocalSite],
    sites_dir: &std::path::Path,
) -> (std::collections::HashSet<String>, std::collections::HashSet<String>) {
    let mut linked_names = std::collections::HashSet::new();
    let mut linked_ids = std::collections::HashSet::new();

    for site in sites {
        let doc_root = if !site.document_root.trim().is_empty() {
            PathBuf::from(&site.document_root)
        } else {
            sites_dir.join(&site.domain)
        };
        if doc_root.join("wp-content").join("database").join(".ht.sqlite").is_file() {
            linked_ids.insert(format!("wp:{}", site.id));
        }
        if let Some(db_name) = crate::wordpress::read_wp_mysql_db_name(&doc_root) {
            linked_names.insert(db_name.to_ascii_lowercase());
        }
        let env_path = doc_root.join(".env");
        if let Ok(raw) = fs::read_to_string(&env_path) {
            for line in raw.lines() {
                let trimmed = line.trim();
                if trimmed.starts_with("DB_DATABASE=") {
                    let val = trimmed["DB_DATABASE=".len()..]
                        .trim()
                        .trim_matches('"')
                        .trim_matches('\'');
                    if !val.is_empty() {
                        linked_names.insert(val.to_ascii_lowercase());
                    }
                }
            }
        }
        linked_names.insert(site.domain.replace(['.', '-'], "_").to_ascii_lowercase());
    }

    (linked_names, linked_ids)
}

pub fn delete_local_database(db: &LocalDatabase) -> Result<(), String> {
    if db.id.starts_with("wp:") {
        return Err("Cannot delete an active WordPress site's primary SQLite database directly; delete or switch the site instead".to_string());
    }
    if db.engine == "mariadb" {
        let port = db
            .port
            .and_then(|p| u16::try_from(p).ok())
            .ok_or_else(|| "MariaDB daemon is not running".to_string())?;
        return crate::mariadb::drop_database(port, &db.name);
    }
    if db.file_path.is_file() {
        fs::remove_file(&db.file_path).map_err(|e| format!("Failed deleting database file: {e}"))?;
        let _ = fs::remove_file(format!("{}-wal", db.file_path.display()));
        let _ = fs::remove_file(format!("{}-shm", db.file_path.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sanitize_db_name() {
        assert!(sanitize_db_name("../bad").is_ok()); // strips invalid chars -> "bad"
        assert!(sanitize_db_name("...").is_err());
        assert_eq!(sanitize_db_name("app_db-1").unwrap(), "app_db-1");
    }

    #[test]
    fn test_sqlite_query_null_update_delete_lifecycle() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_sqlite_crud_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&temp_dir).unwrap();
        let db_path = temp_dir.join("test.sqlite");
        fs::write(&db_path, b"").unwrap();

        run_sqlite_query(&db_path, "CREATE TABLE opts (id INTEGER PRIMARY KEY, k TEXT, v TEXT)").unwrap();
        run_sqlite_query(&db_path, "INSERT INTO opts (k, v) VALUES ('siteurl', NULL)").unwrap();

        let res = run_sqlite_query(&db_path, "-- test comment\nSELECT id, k, v FROM opts").unwrap();
        assert_eq!(res["rows"][0][2], "\\N");

        let upd = run_sqlite_query(&db_path, "UPDATE \"opts\" SET \"v\" = 'https://example.test' WHERE \"id\" = '1'").unwrap();
        assert_eq!(upd["affected_rows"], 1);
        let after = run_sqlite_query(&db_path, "SELECT v FROM opts WHERE id = 1").unwrap();
        assert_eq!(after["rows"][0][0], "https://example.test");

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_native_sqlite_truncation_and_sql_dump_roundtrip() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_sqlite_dump_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&temp_dir).unwrap();
        let db_path = temp_dir.join("src.sqlite");
        let dst_path = temp_dir.join("dst.sqlite");

        // Multi-statement batch + >500 rows to verify truncation flag
        let mut batch = String::from("CREATE TABLE items (id INTEGER PRIMARY KEY, label TEXT, raw BLOB);");
        for i in 1..=510 {
            batch.push_str(&format!("INSERT INTO items (id, label, raw) VALUES ({i}, 'it''s #{i}', X'DEADBEEF');"));
        }
        run_sqlite_query(&db_path, &batch).unwrap();

        let sel = run_sqlite_query(&db_path, "SELECT id, label FROM items ORDER BY id").unwrap();
        assert_eq!(sel["row_count"], 500);
        assert_eq!(sel["truncated"], true);
        assert_eq!(sel["rows"][0][1], "it's #1");

        let src_db = LocalDatabase {
            id: "local:src.sqlite".to_string(),
            site_id: None,
            stack_id: None,
            name: "src".to_string(),
            engine: "sqlite".to_string(),
            db_user: "local".to_string(),
            container_id: None,
            port: None,
            created_at: "2026-12-16T00:00:00Z".to_string(),
            file_path: db_path,
        };
        let dump_file = export_sqlite_dump(&src_db).unwrap();
        assert!(dump_file.ends_with(".sql"));

        let dst_db = LocalDatabase {
            id: "local:src.sqlite".to_string(),
            file_path: dst_path.clone(),
            ..src_db.clone()
        };
        import_dump(&dst_db, &dump_file).unwrap();

        let count_res = run_sqlite_query(&dst_path, "SELECT COUNT(*), MIN(label) FROM items").unwrap();
        assert_eq!(count_res["rows"][0][0], "510");

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_parse_php_json_with_nested_braces_and_null_bytes() {
        let noisy = "PHP Deprecated: something\n__DOCKPANEL_JSON__{\"ok\":true,\"rows\":[[\"{\\\"tasks_meta_id\\\":2}\",\"O:32:\\\"ActionScheduler_IntervalSchedule\\\":1:{s:22:\\\"\\u0000*\\u0000ts\\\";i:1;}\"]]}";
        let parsed = parse_php_json_output(noisy).unwrap();
        assert_eq!(parsed["ok"], true);
        assert_eq!(parsed["rows"][0][0], "{\"tasks_meta_id\":2}");

        let fallback = "Warning: foo\n{\"ok\":true,\"rows\":[[\"O:3:{s:1:{}}\"]]}";
        let parsed2 = parse_php_json_output(fallback).unwrap();
        assert_eq!(parsed2["ok"], true);
    }

    #[test]
    fn test_deep_bloat_analysis_and_wc_order_prune() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_deep_bloat_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&temp_dir).unwrap();
        let db_path = temp_dir.join("wc_test.sqlite");
        fs::write(&db_path, b"").unwrap();

        let schema = "
            CREATE TABLE wp_posts (ID INTEGER PRIMARY KEY, post_type TEXT, post_status TEXT);
            CREATE TABLE wp_postmeta (meta_id INTEGER PRIMARY KEY, post_id INTEGER, meta_key TEXT, meta_value TEXT);
            CREATE TABLE wp_comments (comment_ID INTEGER PRIMARY KEY, comment_post_ID INTEGER, comment_type TEXT, comment_approved TEXT);
            CREATE TABLE wp_commentmeta (meta_id INTEGER PRIMARY KEY, comment_id INTEGER, meta_key TEXT, meta_value TEXT);
            CREATE TABLE wp_options (option_id INTEGER PRIMARY KEY, option_name TEXT, option_value TEXT, autoload TEXT);
            INSERT INTO wp_posts VALUES (1,'page','publish'),(2,'shop_order','wc-cancelled'),(3,'shop_order','wc-failed'),(4,'shop_order','wc-completed'),(5,'shop_order','wc-completed');
            INSERT INTO wp_postmeta VALUES (1,2,'_order_total','10'),(2,3,'_order_total','20'),(3,4,'_order_total','30'),(4,5,'_order_total','40');
            INSERT INTO wp_comments VALUES (1,2,'order_note','1'),(2,1,'comment','1');
            INSERT INTO wp_options VALUES (1,'updraft_lock_123','1','no'),(2,'siteurl','https://demo.local','yes');
        ";
        run_sqlite_query(&db_path, schema).unwrap();

        let db = LocalDatabase {
            id: "local:wc_test.sqlite".to_string(),
            site_id: None,
            stack_id: None,
            name: "wc_test".to_string(),
            engine: "sqlite".to_string(),
            db_user: "local".to_string(),
            container_id: None,
            port: None,
            created_at: "2026-12-02T00:00:00Z".to_string(),
            file_path: db_path,
        };

        let analysis = analyze_database_deep_bloat(&db, 1).unwrap();
        assert_eq!(analysis["wp_detected"], true);
        let cats = analysis["categories"].as_array().unwrap();
        let get_cnt = |id: &str| {
            cats.iter()
                .find(|c| c["id"].as_str() == Some(id))
                .and_then(|c| c["count"].as_u64())
                .unwrap_or(0)
        };
        assert_eq!(get_cnt("wc_cancelled_failed_orders"), 2);
        assert_eq!(get_cnt("wc_old_completed_orders"), 1);
        assert_eq!(get_cnt("wc_order_notes"), 1);
        assert_eq!(get_cnt("plugin_locks"), 1);

        let prune_res = prune_database(
            &db,
            &DbPruneRequest {
                dry_run: false,
                categories: vec![
                    "wc_cancelled_failed_orders".to_string(),
                    "wc_old_completed_orders".to_string(),
                    "wc_order_notes".to_string(),
                    "plugin_locks".to_string(),
                ],
                keep_recent_orders: 1,
                optimize_after: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(prune_res.ok, true);
        assert!(prune_res.rows_deleted >= 5);

        let after_analysis = analyze_database_deep_bloat(&db, 1).unwrap();
        let after_cats = after_analysis["categories"].as_array().unwrap();
        let remaining_cancelled = after_cats
            .iter()
            .find(|c| c["id"].as_str() == Some("wc_cancelled_failed_orders"))
            .and_then(|c| c["count"].as_u64())
            .unwrap_or(99);
        assert_eq!(remaining_cancelled, 0);

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_derive_db_name_from_domain_and_rewrite_sql_db_refs() {
        assert_eq!(derive_db_name_from_domain("old_site_wp", "https://new-shop.example.com/").unwrap(), "new_shop_example_com_wp");
        assert_eq!(derive_db_name_from_domain("analytics", "Staging.App.io:8443").unwrap(), "staging_app_io");

        let sql = "CREATE DATABASE IF NOT EXISTS `old_db`;\nUSE `old_db`;\nINSERT INTO wp_options VALUES (1,'siteurl','https://old.test');\n";
        let out = rewrite_sql_db_name_references(sql, "old_db", "new_db");
        assert!(out.contains("CREATE DATABASE IF NOT EXISTS `new_db`;"));
        assert!(out.contains("USE `new_db`;"));
        assert!(out.contains("https://old.test"));
    }
}

#![allow(unused_imports)]
use crate::{
    backups, cleanup, databases, downloads, files, frameworks, git_repo, hosts_manager,
    live_sync, logging, mail_catcher, mariadb, router, ssl, state, tray, updater, wordpress,
};
use crate::routes::*;
use crate::state::AppState;
use axum::{
    extract::{Path, Query, State},
    http::{header, StatusCode},
    response::{
        sse::{Event as SseEvent, KeepAlive, Sse},
        IntoResponse, Response,
    },
    routing::{delete, get, post, put},
    Json, Router,
};
use std::path::PathBuf;
use std::sync::Arc;

pub(crate) fn enrich_desktop_databases(state: &AppState, mut dbs: Vec<databases::LocalDatabase>) -> Vec<databases::LocalDatabase> {
    let links = state.get_db_site_links();
    let users = state.get_db_users();
    for db in &mut dbs {
        if db.site_id.is_none() {
            if let Some(sid) = links.get(&db.id) {
                db.site_id = Some(sid.clone());
            }
        }
        if db.engine == "mariadb" {
            if let Some(u) = users.get(&db.id) {
                db.db_user = u.clone();
            }
        }
    }
    dbs
}

pub(crate) fn find_database_by_id(state: &AppState, id: &str) -> Option<databases::LocalDatabase> {
    let sites = state.list_sites();
    enrich_desktop_databases(
        state,
        databases::discover_databases_with_mariadb(
            &sites,
            &state.get_default_sites_dir(),
            state.get_mariadb_port(),
        ),
    )
    .into_iter()
    .find(|d| d.id == id)
}

pub(crate) async fn list_databases_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let sites = state.list_sites();
    let dbs = enrich_desktop_databases(
        &state,
        databases::discover_databases_with_mariadb(
            &sites,
            &state.get_default_sites_dir(),
            state.get_mariadb_port(),
        ),
    );
    Json(serde_json::json!(dbs))
}

pub(crate) async fn create_database_handler(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let name = payload.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let engine = payload
        .get("engine")
        .and_then(|v| v.as_str())
        .unwrap_or("sqlite");
    let linked_site_id = payload
        .get("site_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|sid| state.get_site(sid).map(|s| s.id));

    if engine.eq_ignore_ascii_case("mariadb") || engine.eq_ignore_ascii_case("mysql") {
        let port = match state.get_mariadb_port().ok_or(()).or_else(|_| state.start_mariadb().map_err(|_| ())) {
            Ok(p) => p,
            Err(_) => {
                return json_err(StatusCode::BAD_REQUEST, "MariaDB is not installed or running. Install MariaDB in Settings -> PHP & Services or use SQLite.");
            }
        };
        let nm = name.to_string();
        let res = tokio::task::spawn_blocking(move || mariadb::create_database(port, &nm)).await;
        return match res {
            Ok(Ok(clean)) => {
                let db_id = format!("mariadb:{}", clean);
                if linked_site_id.is_some() {
                    state.set_db_site_link(&db_id, linked_site_id.as_deref());
                }
                state.record_event(
                    "create_database",
                    "database",
                    &clean,
                    "MariaDB Database Created",
                    &format!("Created local MariaDB database '{}'", clean),
                    "success",
                );
                let db = databases::LocalDatabase {
                    id: db_id,
                    site_id: linked_site_id,
                    stack_id: None,
                    name: clean,
                    engine: "mariadb".to_string(),
                    db_user: "root".to_string(),
                    container_id: None,
                    port: Some(port as i32),
                    created_at: chrono::Utc::now().to_rfc3339(),
                    file_path: state.get_mariadb_data_dir(),
                };
                (StatusCode::CREATED, Json(db)).into_response()
            }
            Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
            Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
        };
    }

    match databases::create_local_sqlite_db_in(&state.get_databases_dir(), name) {
        Ok(mut db) => {
            if linked_site_id.is_some() {
                state.set_db_site_link(&db.id, linked_site_id.as_deref());
                db.site_id = linked_site_id;
            }
            state.record_event(
                "create_database",
                "database",
                &db.name,
                "SQLite Database Created",
                &format!("Created local SQLite database '{}'", db.name),
                "success",
            );
            (StatusCode::CREATED, Json(db)).into_response()
        }
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn delete_database_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(db) = find_database_by_id(&state, &id) else {
        return json_err(StatusCode::NOT_FOUND, "Database not found");
    };
    if id.starts_with("wp:") {
        return json_err(StatusCode::BAD_REQUEST, "Site WordPress SQLite databases cannot be deleted independently; delete the site instead.");
    }
    if db.engine == "mariadb" {
        let Some(port) = state.get_mariadb_port() else {
            return json_err(StatusCode::BAD_REQUEST, "MariaDB daemon is not running");
        };
        let db_name = db.name.clone();
        let nm_cl = db_name.clone();
        let res = tokio::task::spawn_blocking(move || mariadb::drop_database(port, &nm_cl)).await;
        return match res {
            Ok(Ok(())) => {
                state.clear_db_metadata(&id);
                state.record_event(
                    "delete_database",
                    "database",
                    &db_name,
                    "Database Deleted",
                    &format!("Dropped MariaDB database '{}'", db_name),
                    "info",
                );
                Json(serde_json::json!({"ok": true})).into_response()
            }
            Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
            Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
        };
    }
    match std::fs::remove_file(&db.file_path) {
        Ok(()) => {
            state.clear_db_metadata(&id);
            state.record_event(
                "delete_database",
                "database",
                &db.name,
                "Database Deleted",
                &format!("Deleted local SQLite database '{}'", db.name),
                "info",
            );
            Json(serde_json::json!({"ok": true})).into_response()
        }
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn databases_sizes_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let sites = state.list_sites();
    let mdb_port = state.get_mariadb_port();
    let dbs = databases::discover_databases_with_mariadb(
        &sites,
        &state.get_default_sites_dir(),
        mdb_port,
    );
    let mut sizes = serde_json::Map::new();
    for db in dbs {
        if db.engine == "mariadb" {
            let sz = mdb_port
                .and_then(|p| {
                    let sql = format!(
                        "SELECT COALESCE(SUM(data_length + index_length), 0) FROM information_schema.TABLES WHERE table_schema='{}'",
                        db.name.replace('\'', "''")
                    );
                    mariadb::run_mysql_query(p, None, &sql).ok()
                })
                .and_then(|v| v["rows"][0][0].as_str().and_then(|s| s.parse::<u64>().ok()))
                .unwrap_or(0);
            sizes.insert(db.id, serde_json::json!(sz));
        } else {
            let len = std::fs::metadata(&db.file_path).map(|m| m.len()).unwrap_or(0);
            sizes.insert(db.id, serde_json::json!(len));
            sizes.insert(db.name, serde_json::json!(len));
        }
    }
    Json(serde_json::json!({ "sizes": sizes }))
}

pub(crate) async fn database_credentials_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(db) = find_database_by_id(&state, &id) else {
        return json_err(StatusCode::NOT_FOUND, "Database not found");
    };
    if db.engine == "mariadb" {
        let port = db.port.unwrap_or(3306);
        let username = state
            .get_db_user(&db.id)
            .unwrap_or_else(|| "root".to_string());
        let session_pw = state.get_db_session_password(&db.id);
        let (password, conn_str) = if username == "root" {
            (
                String::new(),
                format!("mysql://root@127.0.0.1:{}/{}", port, db.name),
            )
        } else if let Some(pw) = session_pw {
            let cs = format!("mysql://{}:{}@127.0.0.1:{}/{}", username, pw, port, db.name);
            (pw, cs)
        } else {
            (
                "(reset password to reveal)".to_string(),
                format!("mysql://{}:<password>@127.0.0.1:{}/{}", username, port, db.name),
            )
        };
        return Json(serde_json::json!({
            "host": "127.0.0.1",
            "port": port,
            "database": db.name,
            "username": username,
            "password": password,
            "engine": "mariadb",
            "connection_string": conn_str,
            "internal_host": "127.0.0.1",
        }))
        .into_response();
    }
    let path_str = db.file_path.to_string_lossy().to_string();
    Json(serde_json::json!({
        "host": "localhost",
        "port": 0,
        "database": db.name,
        "username": "local",
        "password": "",
        "engine": "sqlite",
        "connection_string": format!("sqlite:{}", path_str),
        "internal_host": path_str,
    }))
    .into_response()
}

pub(crate) async fn database_schema_overview_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(db) = find_database_by_id(&state, &id) else {
        return json_err(StatusCode::NOT_FOUND, "Database not found");
    };
    if db.engine == "mariadb" {
        let Some(port) = state.get_mariadb_port() else {
            return json_err(StatusCode::BAD_REQUEST, "MariaDB daemon is not running");
        };
        let db_name = db.name.clone();
        let res = tokio::task::spawn_blocking(move || {
            let sql = format!(
                "SELECT table_name, engine, table_rows, ROUND((data_length + index_length)/1024, 1) AS size_kb FROM information_schema.tables WHERE table_schema='{}' ORDER BY table_name",
                db_name.replace('\'', "''")
            );
            mariadb::run_mysql_query(port, Some(&db_name), &sql)
        })
        .await;
        return match res {
            Ok(Ok(qr)) => Json(serde_json::json!({
                "tables": qr,
                "foreign_keys": {
                    "columns": ["table_name", "column_name", "referenced_table", "referenced_column"],
                    "rows": [],
                    "row_count": 0,
                    "execution_time_ms": 0,
                    "truncated": false
                }
            }))
            .into_response(),
            Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
            Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
        };
    }

    let res = tokio::task::spawn_blocking(move || {
        databases::run_sqlite_query(
            &db.file_path,
            "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE '_wp_sqlite_%' ORDER BY name",
        )
    })
    .await;

    match res {
        Ok(Ok(qr)) => {
            let empty = Vec::new();
            let src_rows = qr["rows"].as_array().unwrap_or(&empty);
            let mapped: Vec<serde_json::Value> = src_rows
                .iter()
                .filter_map(|r| r.as_array()?.first()?.as_str())
                .map(|name| serde_json::json!([name, "SQLite", "—", "—"]))
                .collect();
            let count = mapped.len();
            Json(serde_json::json!({
                "tables": {
                    "columns": ["table_name", "engine", "rows", "size_kb"],
                    "rows": mapped,
                    "row_count": count,
                    "execution_time_ms": qr["execution_time_ms"],
                    "truncated": false
                },
                "foreign_keys": {
                    "columns": ["table_name", "column_name", "referenced_table", "referenced_column"],
                    "rows": [],
                    "row_count": 0,
                    "execution_time_ms": 0,
                    "truncated": false
                }
            }))
            .into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn database_tables_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(db) = find_database_by_id(&state, &id) else {
        return json_err(StatusCode::NOT_FOUND, "Database not found");
    };
    let mdb_port = state.get_mariadb_port();
    let res = tokio::task::spawn_blocking(move || {
        if db.engine == "mariadb" {
            let port = mdb_port.ok_or_else(|| "MariaDB daemon is not running".to_string())?;
            mariadb::run_mysql_query(port, Some(&db.name), "SHOW TABLES")
        } else {
            databases::run_sqlite_query(
                &db.file_path,
                "SELECT name AS table_name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE '_wp_sqlite_%' ORDER BY name",
            )
        }
    })
    .await;
    match res {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn database_table_structure_handler(
    State(state): State<Arc<AppState>>,
    Path((id, table)): Path<(String, String)>,
) -> Response {
    let Some(db) = find_database_by_id(&state, &id) else {
        return json_err(StatusCode::NOT_FOUND, "Database not found");
    };
    let clean = match validate_sqlite_ident(&table) {
        Ok(t) => t.to_string(),
        Err(e) => return json_err(StatusCode::BAD_REQUEST, e),
    };
    let mdb_port = state.get_mariadb_port();
    let res = tokio::task::spawn_blocking(move || {
        if db.engine == "mariadb" {
            let port = mdb_port.ok_or_else(|| "MariaDB daemon is not running".to_string())?;
            mariadb::run_mysql_query(port, Some(&db.name), &format!("DESCRIBE `{}`", clean))
        } else {
            let raw = databases::run_sqlite_query(&db.file_path, &format!("PRAGMA table_info(\"{}\")", clean))?;
            let empty = Vec::new();
            let src_rows = raw["rows"].as_array().unwrap_or(&empty);
            let mapped: Vec<serde_json::Value> = src_rows
                .iter()
                .filter_map(|r| {
                    let arr = r.as_array()?;
                    let col_name = arr.get(1)?.as_str().unwrap_or("");
                    let col_type = arr.get(2).and_then(|v| v.as_str()).unwrap_or("");
                    let notnull = arr.get(3).and_then(|v| v.as_str()).unwrap_or("0");
                    let dflt = arr.get(4).and_then(|v| v.as_str()).unwrap_or("");
                    let pk = arr.get(5).and_then(|v| v.as_str()).unwrap_or("0");
                    let nullable = if notnull == "1" { "NO" } else { "YES" };
                    let key = if pk != "0" && !pk.is_empty() { "PRI" } else { "" };
                    let def_str = if dflt == "\\N" { "" } else { dflt };
                    Some(serde_json::json!([col_name, col_type, nullable, key, def_str, ""]))
                })
                .collect();
            let rc = mapped.len();
            Ok(serde_json::json!({
                "columns": ["Field", "Type", "Null", "Key", "Default", "Extra"],
                "rows": mapped,
                "row_count": rc,
                "execution_time_ms": raw["execution_time_ms"],
                "truncated": false
            }))
        }
    })
    .await;
    match res {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn database_table_indexes_handler(
    State(state): State<Arc<AppState>>,
    Path((id, table)): Path<(String, String)>,
) -> Response {
    let Some(db) = find_database_by_id(&state, &id) else {
        return json_err(StatusCode::NOT_FOUND, "Database not found");
    };
    let clean = match validate_sqlite_ident(&table) {
        Ok(t) => t.to_string(),
        Err(e) => return json_err(StatusCode::BAD_REQUEST, e),
    };
    let mdb_port = state.get_mariadb_port();
    let res = tokio::task::spawn_blocking(move || {
        if db.engine == "mariadb" {
            let port = mdb_port.ok_or_else(|| "MariaDB daemon is not running".to_string())?;
            mariadb::run_mysql_query(port, Some(&db.name), &format!("SHOW INDEX FROM `{}`", clean))
        } else {
            databases::run_sqlite_query(&db.file_path, &format!("PRAGMA index_list(\"{}\")", clean))
        }
    })
    .await;
    match res {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn database_query_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let Some(db) = find_database_by_id(&state, &id) else {
        return json_err(StatusCode::NOT_FOUND, "Database not found");
    };
    let sql = payload
        .get("sql")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if sql.trim().is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "SQL query is empty");
    }
    let mdb_port = state.get_mariadb_port();
    let res = tokio::task::spawn_blocking(move || {
        if db.engine == "mariadb" {
            let port = mdb_port.ok_or_else(|| "MariaDB daemon is not running".to_string())?;
            mariadb::run_mysql_query(port, Some(&db.name), &sql)
        } else {
            databases::run_sqlite_query(&db.file_path, &sql)
        }
    })
    .await;
    match res {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn database_list_dumps_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(db) = find_database_by_id(&state, &id) else {
        return json_err(StatusCode::NOT_FOUND, "Database not found");
    };
    Json(serde_json::json!(databases::list_dumps(&db))).into_response()
}

#[derive(Default)]
pub(crate) struct DbRewriteRenameOptions {
    source_domain: Option<String>,
    target_domain: Option<String>,
    target_db_name: String,
    rename_requested: bool,
}

pub(crate) fn parse_db_rewrite_rename_options(
    payload: Option<&serde_json::Value>,
    current_db_name: &str,
) -> Result<DbRewriteRenameOptions, String> {
    let source_domain = payload
        .and_then(|p| p.get("source_domain"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);
    let target_domain = payload
        .and_then(|p| p.get("target_domain"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);
    let rename_db = payload
        .and_then(|p| p.get("rename_db"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let explicit_new_db = payload
        .and_then(|p| p.get("new_db_name"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);

    let target_db_name = if let Some(explicit) = explicit_new_db {
        databases::sanitize_db_name(&explicit.replace(['.', '-'], "_"))?
    } else if rename_db {
        if let Some(ref dom) = target_domain {
            databases::derive_db_name_from_domain(current_db_name, dom)?
        } else {
            current_db_name.to_string()
        }
    } else {
        current_db_name.to_string()
    };

    let rename_requested = (rename_db || payload.and_then(|p| p.get("new_db_name")).and_then(|v| v.as_str()).map(str::trim).is_some_and(|s| !s.is_empty()))
        && target_db_name != current_db_name;

    Ok(DbRewriteRenameOptions {
        source_domain,
        target_domain,
        target_db_name,
        rename_requested,
    })
}

pub(crate) fn update_linked_wp_config_for_db_rename(
    state: &AppState,
    db: &databases::LocalDatabase,
    new_db_name: &str,
    target_domain: Option<&str>,
) {
    let Some(ref site_id) = db.site_id else {
        return;
    };
    let Some(site) = state.get_site(site_id) else {
        return;
    };
    let wp_cfg_path = state.site_dir(&site).join("wp-config.php");
    if !wp_cfg_path.is_file() {
        return;
    }
    let Ok(mut cfg) = std::fs::read_to_string(&wp_cfg_path) else {
        return;
    };
    let esc = new_db_name.replace('\\', "\\\\").replace('\'', "\\'");
    cfg = wordpress::upsert_wp_config_constant(&cfg, "DB_NAME", &format!("'{esc}'"));
    if let Some(dom) = target_domain {
        let clean_dom = dom
            .trim()
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .trim_end_matches('/');
        if !clean_dom.is_empty() && !clean_dom.eq_ignore_ascii_case(&site.domain) {
            let scheme = if site.ssl_enabled { "https" } else { "http" };
            let url = format!("{scheme}://{clean_dom}");
            let esc_url = url.replace('\\', "\\\\").replace('\'', "\\'");
            cfg = wordpress::upsert_wp_config_constant(&cfg, "WP_HOME", &format!("'{esc_url}'"));
            cfg = wordpress::upsert_wp_config_constant(&cfg, "WP_SITEURL", &format!("'{esc_url}'"));
        }
    }
    let _ = std::fs::write(&wp_cfg_path, cfg);
}

pub(crate) fn execute_local_db_import(
    state: &AppState,
    db: &databases::LocalDatabase,
    filename: &str,
    opts: &DbRewriteRenameOptions,
) -> Result<(String, String), String> {
    let dumps_dir = databases::database_dumps_dir(db);
    let src_path = dumps_dir.join(filename);
    if !src_path.is_file() {
        return Err("Dump file not found".to_string());
    }

    let has_domain_rewrite = opts
        .source_domain
        .as_deref()
        .zip(opts.target_domain.as_deref())
        .is_some_and(|(s, t)| !s.eq_ignore_ascii_case(t));

    let lower = filename.to_ascii_lowercase();
    let is_binary_sqlite = lower.ends_with(".sqlite") || lower.ends_with(".db");

    let mut staged_tmp: Option<std::path::PathBuf> = None;
    let effective_import_path = if !is_binary_sqlite && (has_domain_rewrite || opts.rename_requested) {
        let tmp = std::env::temp_dir().join(format!("dockpanel_imp_rw_{}.sql", uuid::Uuid::new_v4()));
        databases::rewrite_sql_file_for_domain_and_db(
            &src_path,
            &tmp,
            opts.source_domain.as_deref(),
            opts.target_domain.as_deref(),
            Some(&db.name),
            Some(&opts.target_db_name),
        )?;
        staged_tmp = Some(tmp.clone());
        tmp
    } else {
        src_path.clone()
    };

    let target_db_name = if opts.rename_requested {
        opts.target_db_name.clone()
    } else {
        db.name.clone()
    };

    let import_res: Result<String, String> = (|| {
        if db.engine == "mariadb" {
            let port = state
                .get_mariadb_port()
                .ok_or_else(|| "MariaDB daemon is not running".to_string())?;
            if opts.rename_requested && target_db_name != db.name {
                let actual = mariadb::reset_database(port, &target_db_name)?;
                mariadb::import_mysql_dump(port, &actual, &effective_import_path)?;
                let _ = mariadb::drop_database(port, &db.name);
                update_linked_wp_config_for_db_rename(
                    state,
                    db,
                    &actual,
                    opts.target_domain.as_deref(),
                );
                Ok(format!("mariadb:{actual}"))
            } else {
                mariadb::import_mysql_dump(port, &db.name, &effective_import_path)?;
                Ok(db.id.clone())
            }
        } else {
            if let Some(ref tmp) = staged_tmp {
                let tmp_name = format!("_rewritten_{}.sql", uuid::Uuid::new_v4());
                let tmp_in_dumps = dumps_dir.join(&tmp_name);
                std::fs::copy(tmp, &tmp_in_dumps)
                    .map_err(|e| format!("Failed staging rewritten SQLite dump: {e}"))?;
                let res = databases::import_dump(db, &tmp_name);
                let _ = std::fs::remove_file(&tmp_in_dumps);
                res?;
            } else {
                databases::import_dump(db, filename)?;
            }

            if opts.rename_requested && target_db_name != db.name {
                update_linked_wp_config_for_db_rename(
                    state,
                    db,
                    &target_db_name,
                    opts.target_domain.as_deref(),
                );
                if db.id.starts_with("local:") {
                    let new_path = databases::rename_sqlite_database_file(db, &target_db_name)?;
                    let new_fname = new_path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(&target_db_name);
                    return Ok(format!("local:{new_fname}"));
                }
            }
            Ok(db.id.clone())
        }
    })();

    if let Some(tmp) = staged_tmp {
        let _ = std::fs::remove_file(tmp);
    }

    let new_db_id = import_res?;
    Ok((target_db_name, new_db_id))
}

pub(crate) async fn database_export_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    payload: Option<Json<serde_json::Value>>,
) -> Response {
    let Some(db) = find_database_by_id(&state, &id) else {
        return json_err(StatusCode::NOT_FOUND, "Database not found");
    };
    let opts = match parse_db_rewrite_rename_options(payload.as_ref().map(|j| &j.0), &db.name) {
        Ok(o) => o,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, e),
    };
    let target_server = payload
        .as_ref()
        .and_then(|p| p.get("target_server"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("native"))
        .map(|s| s.to_ascii_lowercase());
    let target_server_resp = target_server.clone().unwrap_or_else(|| "native".to_string());
    let db_name = db.name.clone();
    let mdb_port = state.get_mariadb_port();
    let target_db_name = opts.target_db_name.clone();
    let target_db_name_resp = target_db_name.clone();
    let res = tokio::task::spawn_blocking(move || -> Result<(String, usize), String> {
        let dir = databases::database_dumps_dir(&db);
        let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S").to_string();
        let raw_filename = if db.engine == "mariadb" {
            let port = mdb_port.ok_or_else(|| "MariaDB daemon is not running".to_string())?;
            let fname = format!("{}_{}.sql", db.name, stamp);
            mariadb::export_mysql_dump(port, &db.name, &dir.join(&fname))?;
            fname
        } else {
            databases::export_sqlite_dump(&db)?
        };

        let has_domain_rewrite = opts
            .source_domain
            .as_deref()
            .zip(opts.target_domain.as_deref())
            .is_some_and(|(s, t)| !s.eq_ignore_ascii_case(t));

        let mut final_filename = raw_filename.clone();
        let mut replacements = 0usize;
        let ext = if raw_filename.to_ascii_lowercase().ends_with(".sqlite") {
            "sqlite"
        } else {
            "sql"
        };

        if has_domain_rewrite || opts.rename_requested {
            let src_path = dir.join(&raw_filename);
            if opts.rename_requested && target_db_name != db.name {
                final_filename = format!("{}_{}.{}", target_db_name, stamp, ext);
            }
            let dst_path = dir.join(&final_filename);
            if ext == "sql" {
                let tmp_path = dir.join(format!(".tmp_rw_{}.sql", uuid::Uuid::new_v4()));
                replacements = databases::rewrite_sql_file_for_domain_and_db(
                    &src_path,
                    &tmp_path,
                    opts.source_domain.as_deref(),
                    opts.target_domain.as_deref(),
                    Some(&db.name),
                    Some(&target_db_name),
                )?;
                if src_path != dst_path {
                    let _ = std::fs::remove_file(&src_path);
                }
                std::fs::rename(&tmp_path, &dst_path)
                    .map_err(|e| format!("Failed saving rewritten export: {e}"))?;
            } else if src_path != dst_path {
                std::fs::rename(&src_path, &dst_path)
                    .map_err(|e| format!("Failed renaming exported SQLite dump: {e}"))?;
            }
        }

        if ext == "sql" {
            if let Some(ref srv) = target_server {
                let final_path = dir.join(&final_filename);
                let sql_text = std::fs::read_to_string(&final_path)
                    .map_err(|e| format!("Failed reading exported SQL for compatibility pass: {e}"))?;
                let transformed = mariadb::transform_sql_dump_for_target_server(&sql_text, srv);
                std::fs::write(&final_path, transformed.as_bytes())
                    .map_err(|e| format!("Failed writing compatible SQL export: {e}"))?;
            }
        }

        Ok((final_filename, replacements))
    })
    .await;
    match res {
        Ok(Ok((filename, replacements))) => {
            state.record_event(
                "export_database",
                "database",
                &db_name,
                "Database Exported",
                &format!("Exported {} to {}", db_name, filename),
                "success",
            );
            Json(serde_json::json!({
                "ok": true,
                "filename": filename,
                "db_name": target_db_name_resp,
                "replacements": replacements,
                "target_server": target_server_resp,
            }))
            .into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn database_upload_dump_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let Some(db) = find_database_by_id(&state, &id) else {
        return json_err(StatusCode::NOT_FOUND, "Database not found");
    };
    let filename = payload.get("filename").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let content = payload.get("content").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let auto_import = payload.get("auto_import").and_then(|v| v.as_bool()).unwrap_or(false);
    let opts = match parse_db_rewrite_rename_options(Some(&payload), &db.name) {
        Ok(o) => o,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, e),
    };
    let db_name = db.name.clone();
    let st_clone = state.clone();
    let res = tokio::task::spawn_blocking(move || -> Result<(String, String, String), String> {
        let fname = databases::upload_dump(&db, &filename, &content, false)?;
        if auto_import {
            let (final_db_name, new_db_id) = execute_local_db_import(&st_clone, &db, &fname, &opts)?;
            Ok((fname, final_db_name, new_db_id))
        } else {
            Ok((fname, db.name.clone(), db.id.clone()))
        }
    })
    .await;
    match res {
        Ok(Ok((fname, final_db_name, new_db_id))) => {
            state.record_event(
                "upload_dump",
                "database",
                &db_name,
                "Database Dump Uploaded",
                &format!("Uploaded '{}'{}", fname, if auto_import { " and restored" } else { "" }),
                "success",
            );
            Json(serde_json::json!({
                "ok": true,
                "filename": fname,
                "db_name": final_db_name,
                "new_db_id": new_db_id,
            }))
            .into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn database_import_dump_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let Some(db) = find_database_by_id(&state, &id) else {
        return json_err(StatusCode::NOT_FOUND, "Database not found");
    };
    let filename = payload.get("filename").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let opts = match parse_db_rewrite_rename_options(Some(&payload), &db.name) {
        Ok(o) => o,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, e),
    };
    let fname_log = filename.clone();
    let db_name = db.name.clone();
    let st_clone = state.clone();
    let res = tokio::task::spawn_blocking(move || execute_local_db_import(&st_clone, &db, &filename, &opts)).await;
    match res {
        Ok(Ok((final_db_name, new_db_id))) => {
            state.record_event(
                "import_database",
                "database",
                &final_db_name,
                "Database Restored",
                &format!("Restored {} from dump '{}'{}", db_name, fname_log, if final_db_name != db_name { format!(" (renamed to {})", final_db_name) } else { String::new() }),
                "success",
            );
            Json(serde_json::json!({
                "ok": true,
                "db_name": final_db_name,
                "new_db_id": new_db_id,
            }))
            .into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn database_delete_dump_handler(
    State(state): State<Arc<AppState>>,
    Path((id, filename)): Path<(String, String)>,
) -> Response {
    let Some(db) = find_database_by_id(&state, &id) else {
        return json_err(StatusCode::NOT_FOUND, "Database not found");
    };
    match databases::delete_dump(&db, &filename) {
        Ok(()) => Json(serde_json::json!({ "ok": true })).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn database_reset_password_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(db) = find_database_by_id(&state, &id) else {
        return json_err(StatusCode::NOT_FOUND, "Database not found");
    };
    if db.engine != "mariadb" {
        return json_err(StatusCode::BAD_REQUEST, "SQLite databases are file-based and do not use passwords.");
    }
    let Some(port) = state.get_mariadb_port() else {
        return json_err(StatusCode::BAD_REQUEST, "MariaDB daemon is not running");
    };
    let new_password = uuid::Uuid::new_v4().simple().to_string();
    let db_name = db.name.clone();
    let pw_clone = new_password.clone();
    let res = tokio::task::spawn_blocking(move || {
        mariadb::reset_database_user_password(port, &db_name, &pw_clone)
    })
    .await;
    match res {
        Ok(Ok(username)) => {
            state.set_db_user_and_session_password(&db.id, &username, &new_password);
            state.record_event(
                "reset_db_password",
                "database",
                &db.name,
                "Database Password Reset",
                &format!("Rotated MariaDB user '{}' password for '{}'", username, db.name),
                "info",
            );
            Json(serde_json::json!({
                "ok": true,
                "username": username,
                "password": new_password
            }))
            .into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn database_download_dump_handler(
    State(state): State<Arc<AppState>>,
    Path((id, filename)): Path<(String, String)>,
) -> Response {
    let Some(db) = find_database_by_id(&state, &id) else {
        return json_err(StatusCode::NOT_FOUND, "Database not found");
    };
    if filename.trim().is_empty()
        || filename.contains("..")
        || filename.contains('/')
        || filename.contains('\\')
        || filename.contains(':')
    {
        return json_err(StatusCode::BAD_REQUEST, "Invalid dump filename");
    }
    let path = databases::database_dumps_dir(&db).join(filename.trim());
    let Ok(bytes) = tokio::fs::read(&path).await else {
        return json_err(StatusCode::NOT_FOUND, "Dump file not found");
    };
    let disp = format!("attachment; filename=\"{}\"", filename.replace('"', ""));
    Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "application/octet-stream")
        .header(axum::http::header::CONTENT_DISPOSITION, disp)
        .body(axum::body::Body::from(bytes))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

pub(crate) async fn database_analyze_bloat_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Response {
    let Some(db) = find_database_by_id(&state, &id) else {
        return json_err(StatusCode::NOT_FOUND, "Database not found");
    };
    let keep_recent = q
        .get("keep_recent_orders")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(100);
    let res = tokio::task::spawn_blocking(move || databases::analyze_database_deep_bloat(&db, keep_recent)).await;
    match res {
        Ok(Ok(report)) => Json(report).into_response(),
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn database_health_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(db) = find_database_by_id(&state, &id) else {
        return json_err(StatusCode::NOT_FOUND, "Database not found");
    };
    let res = tokio::task::spawn_blocking(move || databases::inspect_database_health(&db)).await;
    match res {
        Ok(Ok(report)) => Json(report).into_response(),
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn database_optimize_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    payload: Option<Json<databases::DbOptimizeRequest>>,
) -> Response {
    let Some(db) = find_database_by_id(&state, &id) else {
        return json_err(StatusCode::NOT_FOUND, "Database not found");
    };
    let db_name = db.name.clone();
    let req = payload.map(|Json(v)| v).unwrap_or_default();
    let res = tokio::task::spawn_blocking(move || databases::optimize_database(&db, &req)).await;
    match res {
        Ok(Ok(report)) => {
            state.record_event(
                "optimize_database",
                "database",
                &db_name,
                "Database Optimized",
                &format!(
                    "Ran '{}' on {} ({} table(s), reclaimed {} bytes)",
                    report.action, db_name, report.tables_processed, report.reclaimed_bytes
                ),
                "success",
            );
            Json(report).into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn database_prune_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    payload: Option<Json<databases::DbPruneRequest>>,
) -> Response {
    let Some(db) = find_database_by_id(&state, &id) else {
        return json_err(StatusCode::NOT_FOUND, "Database not found");
    };
    let db_name = db.name.clone();
    let req = payload.map(|Json(v)| v).unwrap_or_default();
    let res = tokio::task::spawn_blocking(move || databases::prune_database(&db, &req)).await;
    match res {
        Ok(Ok(report)) => {
            if !report.dry_run {
                state.record_event(
                    "prune_database",
                    "database",
                    &db_name,
                    "Database Pruned",
                    &format!(
                        "Pruned {} row(s) and {} dump(s) from {} (reclaimed {} bytes)",
                        report.rows_deleted, report.dumps_deleted, db_name, report.reclaimed_bytes
                    ),
                    "success",
                );
            }
            Json(report).into_response()
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub(crate) async fn databases_maintenance_summary_handler(State(state): State<Arc<AppState>>) -> Response {
    let sites = state.list_sites();
    let sites_dir = state.get_default_sites_dir();
    let mdb_port = state.get_mariadb_port();

    let summary = tokio::task::spawn_blocking(move || {
        let dbs = databases::discover_databases_with_mariadb(&sites, &sites_dir, mdb_port);
        let (linked_names, linked_ids) = databases::linked_database_names_and_ids(&sites, &sites_dir);

        let mut total_bytes = 0u64;
        let mut total_overhead_bytes = 0u64;
        let mut total_dumps = 0usize;
        let mut total_dump_bytes = 0u64;
        let mut orphan_databases = Vec::new();
        let mut items = Vec::new();

        for db in &dbs {
            let health = databases::inspect_database_health(db).ok();
            let size_bytes = health
                .as_ref()
                .map(|h| h.total_bytes)
                .unwrap_or_else(|| databases::database_disk_size_bytes(db));
            let overhead_bytes = health.as_ref().map(|h| h.overhead_bytes).unwrap_or(0);
            let table_count = health.as_ref().map(|h| h.table_count).unwrap_or(0);
            let (dump_count, dump_bytes) = databases::database_dump_stats(db);

            total_bytes += size_bytes;
            total_overhead_bytes += overhead_bytes;
            total_dumps += dump_count;
            total_dump_bytes += dump_bytes;

            let is_linked = db.site_id.is_some()
                || linked_ids.contains(&db.id)
                || linked_names.contains(&db.name.to_ascii_lowercase());

            if !is_linked {
                orphan_databases.push(serde_json::json!({
                    "id": db.id,
                    "name": db.name,
                    "engine": db.engine,
                    "size_bytes": size_bytes,
                    "table_count": table_count,
                    "reason": "Not referenced by any registered site (.env / wp-config.php)"
                }));
            }

            items.push(serde_json::json!({
                "id": db.id,
                "name": db.name,
                "engine": db.engine,
                "linked": is_linked,
                "size_bytes": size_bytes,
                "overhead_bytes": overhead_bytes,
                "table_count": table_count,
                "dump_count": dump_count,
                "dump_bytes": dump_bytes
            }));
        }

        serde_json::json!({
            "total_databases": dbs.len(),
            "total_bytes": total_bytes,
            "total_overhead_bytes": total_overhead_bytes,
            "total_dumps": total_dumps,
            "total_dump_bytes": total_dump_bytes,
            "orphan_databases": orphan_databases,
            "databases": items,
        })
    })
    .await
    .unwrap_or_else(|_| serde_json::json!({ "total_databases": 0, "orphan_databases": [], "databases": [] }));

    Json(summary).into_response()
}

#[derive(serde::Deserialize, Default)]
pub(crate) struct GlobalMaintenanceCleanupReq {
    #[serde(default)]
    optimize_all: bool,
    #[serde(default)]
    prune_dumps_keep: Option<usize>,
    #[serde(default)]
    prune_dumps_older_than_days: Option<u64>,
    #[serde(default)]
    delete_orphan_ids: Vec<String>,
}

pub(crate) async fn databases_maintenance_cleanup_handler(
    State(state): State<Arc<AppState>>,
    Json(req): Json<GlobalMaintenanceCleanupReq>,
) -> Response {
    let sites = state.list_sites();
    let sites_dir = state.get_default_sites_dir();
    let mdb_port = state.get_mariadb_port();

    let result = tokio::task::spawn_blocking(move || {
        let dbs = databases::discover_databases_with_mariadb(&sites, &sites_dir, mdb_port);
        let (linked_names, linked_ids) = databases::linked_database_names_and_ids(&sites, &sites_dir);
        let mut optimized_count = 0usize;
        let mut reclaimed_bytes = 0u64;
        let mut dumps_deleted = 0usize;
        let mut orphans_deleted = 0usize;
        let mut errors = Vec::new();

        for target_id in &req.delete_orphan_ids {
            if let Some(db) = dbs.iter().find(|d| d.id == *target_id) {
                let is_linked = db.site_id.is_some()
                    || linked_ids.contains(&db.id)
                    || linked_names.contains(&db.name.to_ascii_lowercase());
                if is_linked {
                    errors.push(format!("Skipped '{}': database is linked to an active site", db.name));
                    continue;
                }
                let sz = databases::database_disk_size_bytes(db);
                match databases::delete_local_database(db) {
                    Ok(()) => {
                        orphans_deleted += 1;
                        reclaimed_bytes += sz;
                    }
                    Err(e) => errors.push(format!("{}: {}", db.name, e)),
                }
            }
        }

        let surviving_dbs = databases::discover_databases_with_mariadb(&sites, &sites_dir, mdb_port);
        for db in &surviving_dbs {
            if req.prune_dumps_keep.is_some() || req.prune_dumps_older_than_days.is_some() {
                match databases::prune_dumps(db, req.prune_dumps_keep, req.prune_dumps_older_than_days) {
                    Ok((cnt, bytes)) => {
                        dumps_deleted += cnt;
                        reclaimed_bytes += bytes;
                    }
                    Err(e) => errors.push(format!("{} dumps: {}", db.name, e)),
                }
            }
            if req.optimize_all {
                match databases::optimize_database(
                    db,
                    &databases::DbOptimizeRequest {
                        action: Some("optimize".to_string()),
                        tables: None,
                    },
                ) {
                    Ok(rep) => {
                        optimized_count += 1;
                        reclaimed_bytes += rep.reclaimed_bytes;
                    }
                    Err(e) => errors.push(format!("{} optimize: {}", db.name, e)),
                }
            }
        }

        serde_json::json!({
            "ok": errors.is_empty(),
            "optimized_count": optimized_count,
            "reclaimed_bytes": reclaimed_bytes,
            "dumps_deleted": dumps_deleted,
            "orphans_deleted": orphans_deleted,
            "errors": errors,
        })
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "errors": [e.to_string()] }));

    state.record_event(
        "cleanup_databases",
        "database",
        "workspace",
        "Database Maintenance Completed",
        &format!(
            "Optimized {} database(s), pruned {} dump(s), removed {} orphan(s), reclaimed {} KB",
            result["optimized_count"].as_u64().unwrap_or(0),
            result["dumps_deleted"].as_u64().unwrap_or(0),
            result["orphans_deleted"].as_u64().unwrap_or(0),
            result["reclaimed_bytes"].as_u64().unwrap_or(0) / 1024
        ),
        "success",
    );

    Json(result).into_response()
}

pub(crate) async fn database_adminer_session_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(db) = find_database_by_id(&state, &id) else {
        return json_err(StatusCode::NOT_FOUND, "Database not found");
    };
    let sqlite_path = if db.engine.eq_ignore_ascii_case("sqlite") {
        Some(db.file_path.to_string_lossy().to_string())
    } else {
        None
    };
    match crate::adminer::create_adminer_launch_url(&state, &db.engine, &db.name, sqlite_path).await {
        Ok(url) => Json(serde_json::json!({
            "ok": true,
            "url": url,
            "engine": db.engine,
            "database": db.name,
        }))
        .into_response(),
        Err(e) => json_err(StatusCode::BAD_GATEWAY, e),
    }
}


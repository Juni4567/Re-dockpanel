#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

pub mod adminer;
pub mod backup_scheduler;
mod backups;
pub mod blueprints;
mod cleanup;
pub mod component_updates;
pub mod cron_runner;
mod databases;
mod downloads;
mod files;
mod frameworks;
mod git_repo;
mod hosts_manager;
pub mod live_sync;
mod logging;
pub mod mail_catcher;
pub mod mariadb;
pub mod modules;
pub mod platform;
pub mod processes;
pub mod redis_service;
pub mod router;
mod routes;
pub mod ssl;
mod state;
mod tray;
pub mod tunnels;
mod updater;
pub mod wordpress;
pub mod xdebug;

#[cfg(test)]
use axum::extract::{Path, State};
use axum::{
    http::{header, StatusCode},
    response::IntoResponse,
    Json, Router,
};
use rust_embed::RustEmbed;
use state::AppState;
use std::net::SocketAddr;
use std::sync::Arc;
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    window::WindowBuilder,
};
use tower_http::cors::CorsLayer;
use wry::WebViewBuilder;

#[derive(RustEmbed)]
#[folder = "../../panel/frontend/dist/"]
struct Assets;

pub fn open_external_url(url: &str) -> bool {
    platform::open_external_url(url)
}


pub use routes::build_api_router;
use routes::{resolve_desktop_path, resolve_vscode_binary};
#[cfg(windows)]
use routes::win_metrics;

async fn static_handler(uri: axum::http::Uri) -> impl IntoResponse {
    let mut path = uri.path().trim_start_matches('/');
    if path.is_empty() {
        path = "index.html";
    }

    match Assets::get(path) {
        Some(content) => {
            let mime = mime_guess::from_path(path).first_or_octet_stream();
            (
                StatusCode::OK,
                [(header::CONTENT_TYPE, mime.as_ref())],
                content.data.to_vec(),
            )
                .into_response()
        }
        None => {
            // SPA client-side fallback
            match Assets::get("index.html") {
                Some(content) => (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                    content.data.to_vec(),
                )
                    .into_response(),
                None => (StatusCode::NOT_FOUND, "Not Found").into_response(),
            }
        }
    }
}


fn select_startup_port_with<F>(cfg: &router::RouterConfig, mut is_bindable: F) -> u16
where
    F: FnMut(u16) -> bool,
{
    if is_bindable(cfg.preferred_port) {
        return cfg.preferred_port;
    }

    if cfg.active_port != 0
        && cfg.active_port != cfg.preferred_port
        && is_bindable(cfg.active_port)
    {
        return cfg.active_port;
    }

    for candidate in [8080u16, 8443, 3000, 0] {
        if is_bindable(candidate) {
            if candidate == 0 {
                if let Some(ephemeral) = std::net::TcpListener::bind(("0.0.0.0", 0))
                    .or_else(|_| std::net::TcpListener::bind(("127.0.0.1", 0)))
                    .ok()
                    .and_then(|l| l.local_addr().ok().map(|a| a.port()))
                {
                    return ephemeral;
                }
            } else {
                return candidate;
            }
        }
    }

    8080
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn start_embedded_server(state: Arc<AppState>) -> (u16, String) {
    let (port_tx, port_rx) = std::sync::mpsc::channel::<(u16, String)>();
    let session_token = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let token_for_thread = session_token.clone();

    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("Failed to create tokio runtime");

        rt.block_on(async move {
            // Honor preferred_port (80), then persisted active_port, then free alternatives
            let cfg = state.get_router_config();
            let mut active_port = select_startup_port_with(&cfg, router::is_port_bindable);
            if !state.restart_site_router(active_port).await {
                if let Some(fallback_port) = state::find_available_loopback_port() {
                    if state.restart_site_router(fallback_port).await {
                        active_port = fallback_port;
                    }
                }
            }
            state.set_router_port(active_port);

            // Start local HTTPS TLS router on 443 (or fallback 8443) for mkcert SSL sites
            for ssl_candidate in [443u16, 8443] {
                if ssl_candidate != active_port
                    && router::is_port_bindable(ssl_candidate)
                    && state.restart_ssl_router(ssl_candidate).await
                {
                    break;
                }
            }

            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("Failed to bind loopback TCP listener");
            let port = listener.local_addr().unwrap().port();
            state.set_api_port(Some(port));
            let _ = state.sync_agent_exposure();

            let expected_token = Arc::new(token_for_thread.clone());
            let auth_layer = axum::middleware::from_fn(
                move |req: axum::extract::Request, next: axum::middleware::Next| {
                    let expected = expected_token.clone();
                    async move {
                        let auth_ok = req
                            .headers()
                            .get(header::AUTHORIZATION)
                            .and_then(|v| v.to_str().ok())
                            .and_then(|s| s.strip_prefix("Bearer "))
                            .map(|tok| constant_time_eq(tok.as_bytes(), expected.as_bytes()))
                            .unwrap_or(false);
                        let query_ok = if !auth_ok {
                            req.uri()
                                .query()
                                .and_then(|q| {
                                    q.split('&').find_map(|pair| pair.strip_prefix("token="))
                                })
                                .map(|tok| constant_time_eq(tok.as_bytes(), expected.as_bytes()))
                                .unwrap_or(false)
                        } else {
                            false
                        };
                        if !auth_ok && !query_ok {
                            return (
                                StatusCode::UNAUTHORIZED,
                                Json(serde_json::json!({
                                    "error": "Unauthorized",
                                    "code": "session_invalid"
                                })),
                            )
                                .into_response();
                        }
                        next.run(req).await
                    }
                },
            );

            let api_routes = build_api_router(state.clone()).layer(auth_layer);

            let allowed_origin = format!("http://127.0.0.1:{}", port)
                .parse::<axum::http::HeaderValue>()
                .expect("valid loopback origin");
            let cors = CorsLayer::new()
                .allow_origin(allowed_origin)
                .allow_methods([
                    axum::http::Method::GET,
                    axum::http::Method::POST,
                    axum::http::Method::PUT,
                    axum::http::Method::DELETE,
                    axum::http::Method::OPTIONS,
                ])
                .allow_headers([
                    header::AUTHORIZATION,
                    header::CONTENT_TYPE,
                    header::HeaderName::from_static("x-requested-with"),
                    header::HeaderName::from_static("x-server-id"),
                ]);

            let app = Router::new()
                .nest("/api", api_routes)
                .fallback(static_handler)
                .layer(cors);

            let _ = port_tx.send((port, token_for_thread));

            // Sample local Windows CPU/RAM/disk metrics every 10s for Dashboard history charts
            {
                let metrics_state = state.clone();
                tokio::spawn(async move {
                    loop {
                        #[cfg(windows)]
                        let point = {
                            let s_dir = metrics_state.sites_dir.clone();
                            tokio::task::spawn_blocking(move || {
                                let m = win_metrics::collect(&s_dir);
                                serde_json::json!({
                                    "cpu": (m.cpu_usage * 10.0).round() / 10.0,
                                    "mem": (m.mem_usage_pct * 10.0).round() / 10.0,
                                    "disk": (m.disk_usage_pct * 10.0).round() / 10.0,
                                    "time": chrono::Local::now().format("%H:%M:%S").to_string(),
                                })
                            })
                            .await
                            .ok()
                        };
                        #[cfg(not(windows))]
                        let point: Option<serde_json::Value> = None;

                        if let Some(pt) = point {
                            metrics_state.push_metrics_point(pt);
                        }
                        tokio::time::sleep(std::time::Duration::from_secs(10)).await;
                    }
                });
            }

            // Start local SMTP Mail Catcher (127.0.0.1:1025 or fallback free port) before
            // spawning PHP/Node site workers so every worker receives the bound SMTP port.
            {
                let domains_state = state.clone();
                let event_state = state.clone();
                match mail_catcher::start_smtp_server(
                    state.mail_catcher.clone(),
                    1025,
                    move || {
                        domains_state
                            .list_sites()
                            .into_iter()
                            .map(|s| s.domain)
                            .collect()
                    },
                    move |email| {
                        event_state.record_event(
                            "mail_captured",
                            "mail",
                            email.site_domain.as_deref().unwrap_or("localhost"),
                            &format!("Email captured: {}", email.subject),
                            &format!("From {} to {}", email.from, email.to.join(", ")),
                            "info",
                        );
                    },
                )
                .await
                {
                    Ok(smtp_port) => {
                        state.set_startup_phase(None, None, None, Some("ready"));
                        println!("DockPanel Local Mail Catcher listening on 127.0.0.1:{}", smtp_port);
                    }
                    Err(e) => {
                        state.set_startup_phase(None, None, None, Some("error"));
                        logging::error("mail-catcher", &format!("Local Mail Catcher failed to start: {}", e));
                    }
                }
            }

            // Start MariaDB BEFORE active PHP/Node site workers so database-backed sites
            // never encounter connection errors when opened shortly after launch.
            let reconcile_state = state.clone();
            tokio::task::spawn_blocking(move || {
                reconcile_state.cleanup_orphan_php_workers();
                if mariadb::find_mariadbd_binary().is_some() {
                    reconcile_state.set_startup_phase(Some("starting"), None, None, None);
                    if let Err(e) = reconcile_state.start_mariadb() {
                        reconcile_state.set_startup_phase(Some("error"), Some(e), None, None);
                    }
                } else {
                    reconcile_state.set_startup_phase(Some("not_installed"), None, None, None);
                }
                reconcile_state.set_startup_phase(None, None, Some("starting"), None);
                reconcile_state.reconcile_startup_sites();
                reconcile_state.set_startup_phase(None, None, Some("ready"), None);
                let mdb_port = reconcile_state.get_mariadb_port();
                let r_port = reconcile_state.get_router_config().active_port;
                let smtp_port = reconcile_state.mail_catcher.smtp_port();
                reconcile_state.record_event(
                    "system_ready",
                    "system",
                    "DockPanel Desktop",
                    "System Services Ready",
                    &format!(
                        "All services online (HTTP :{} · {}{})",
                        r_port,
                        mdb_port.map(|p| format!("MariaDB :{} · ", p)).unwrap_or_default(),
                        smtp_port.map(|p| format!("Mail :{}", p)).unwrap_or_else(|| "Mail starting".into())
                    ),
                    "success",
                );
            });

            // Idle-sleep sweep: stop workers for active sites with no HTTP traffic within site_idle_sleep_minutes
            let idle_state = state.clone();
            tokio::spawn(async move {
                let mut ticker = tokio::time::interval(std::time::Duration::from_secs(60));
                loop {
                    ticker.tick().await;
                    let mins: u64 = idle_state
                        .get_settings()
                        .get("site_idle_sleep_minutes")
                        .and_then(|v| v.trim().parse::<u64>().ok())
                        .unwrap_or(15);
                    if mins == 0 {
                        continue;
                    }
                    let st_cl = idle_state.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        st_cl.sleep_idle_sites(std::time::Duration::from_secs(mins.saturating_mul(60)))
                    })
                    .await;
                }
            });

            // Periodic background janitor: clean expired caches, stale temp files, and oversized logs every 6 hours
            let janitor_state = state.clone();
            tokio::spawn(async move {
                let six_hours = std::time::Duration::from_secs(6 * 3600);
                let mut ticker = tokio::time::interval_at(
                    tokio::time::Instant::now() + six_hours,
                    six_hours,
                );
                loop {
                    ticker.tick().await;
                    let st_cl = janitor_state.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        cleanup::run_periodic_auto_cleanup(&st_cl)
                    })
                    .await;
                }
            });

            // Local Cron Scheduler tick: run WP-Cron / Laravel schedule:run every 60s for opted-in active sites
            let cron_state = state.clone();
            tokio::spawn(async move {
                let one_min = std::time::Duration::from_secs(60);
                let mut ticker = tokio::time::interval_at(
                    tokio::time::Instant::now() + one_min,
                    one_min,
                );
                loop {
                    ticker.tick().await;
                    let sites: Vec<String> = cron_state
                        .list_sites()
                        .into_iter()
                        .filter(|s| s.status.eq_ignore_ascii_case("active") && s.local_cron_enabled)
                        .map(|s| s.id)
                        .collect();
                    for site_id in sites {
                        let st_cl = cron_state.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            let _ = cron_runner::run_site_local_cron(&st_cl, &site_id, None);
                        })
                        .await;
                    }
                }
            });

            // Periodic Scheduled Backups tick: check hourly for sites with daily/weekly local backup schedule
            let sched_state = state.clone();
            tokio::spawn(async move {
                let one_hour = std::time::Duration::from_secs(3600);
                let mut ticker = tokio::time::interval_at(
                    tokio::time::Instant::now() + std::time::Duration::from_secs(120),
                    one_hour,
                );
                loop {
                    ticker.tick().await;
                    let _ = backup_scheduler::run_due_scheduled_backups(&sched_state).await;
                }
            });

            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        });
    });

    let (port, _token) = port_rx.recv().expect("Failed to receive port from server thread");
    (port, session_token)
}

fn main() {
    logging::init(&logging::default_config_dir());
    std::panic::set_hook(Box::new(|info| {
        logging::log_panic(&format!("{:?}", info));
    }));

    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--server-only") {
        let state = Arc::new(AppState::new());
        let (port, _token) = start_embedded_server(state);
        println!("DOCKPANEL_EMBEDDED_PORT={}", port);
        std::thread::park();
        return;
    }

    if let Err(e) = run_app() {
        logging::error("app", &format!("RUN_APP_ERROR: {:?}", e));
    }
}

#[cfg(windows)]
struct SingleInstanceGuard(isize);

#[cfg(windows)]
impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if self.0 != 0 {
            #[link(name = "kernel32")]
            extern "system" {
                fn CloseHandle(h: isize) -> i32;
            }
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

#[cfg(windows)]
fn acquire_single_instance_lock(mutex_name: &str) -> Option<SingleInstanceGuard> {
    const ERROR_ALREADY_EXISTS: u32 = 183;
    const SW_SHOW: i32 = 5;
    const SW_RESTORE: i32 = 9;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateMutexW(
            lp_mutex_attributes: *mut std::ffi::c_void,
            b_initial_owner: i32,
            lp_name: *const u16,
        ) -> isize;
        fn GetLastError() -> u32;
        fn CloseHandle(h: isize) -> i32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn FindWindowW(lp_class_name: *const u16, lp_window_name: *const u16) -> isize;
        fn ShowWindow(hwnd: isize, n_cmd_show: i32) -> i32;
        fn SetForegroundWindow(h_wnd: isize) -> i32;
        fn IsIconic(hwnd: isize) -> i32;
    }

    let wide_name: Vec<u16> = mutex_name.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let handle = CreateMutexW(std::ptr::null_mut(), 0, wide_name.as_ptr());
        if handle == 0 {
            return None;
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            CloseHandle(handle);
            let title: Vec<u16> = "DockPanel Desktop\0".encode_utf16().collect();
            let hwnd = FindWindowW(std::ptr::null(), title.as_ptr());
            if hwnd != 0 {
                ShowWindow(hwnd, SW_SHOW);
                if IsIconic(hwnd) != 0 {
                    ShowWindow(hwnd, SW_RESTORE);
                }
                SetForegroundWindow(hwnd);
            }
            return None;
        }
        Some(SingleInstanceGuard(handle))
    }
}

fn run_app() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(windows)]
    let Some(_instance_guard) = acquire_single_instance_lock("Local\\ReDockPanelDesktopSingleInstance") else {
        return Ok(());
    };

    let state = Arc::new(AppState::new());

    // Start in-memory embedded HTTP server
    let (port, session_token) = start_embedded_server(state.clone());
    let _ = dockpanel_runtime::write_api_token(&state.agent_runtime_root(), &session_token);

    // Ensure the embedded server is actively accepting connections before creating the webview
    let test_addr = format!("127.0.0.1:{}", port);
    for _ in 0..50 {
        if std::net::TcpStream::connect(&test_addr).is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }

    let event_loop = EventLoopBuilder::<tray::TrayAction>::with_user_event().build();
    let tray_handle = tray::start_tray(event_loop.create_proxy());
    let window = WindowBuilder::new()
        .with_title("DockPanel Desktop")
        .with_inner_size(LogicalSize::new(1280.0, 800.0))
        .with_min_inner_size(LogicalSize::new(1024.0, 600.0))
        .build(&event_loop)?;

    let expected_origin = format!("http://127.0.0.1:{}", port);
    let expected_ipc_prefix = format!("{}/", expected_origin);

    // JavaScript shim injecting window.__DOCKPANEL__, per-session token, and window.__TAURI__
    // ONLY when running on the trusted loopback panel origin.
    let init_script = format!(
        r#"
        if (window.location.origin === "{origin}") {{
            window.__DOCKPANEL__ = true;
            window.__DOCKPANEL_TOKEN__ = "{token}";
        }}"#,
        origin = expected_origin,
        token = session_token
    ) + r#"
        if (window.__DOCKPANEL__) {
        window.__TAURI__ = {
            invoke: function(cmd, args) {
                return new Promise(function(resolve, reject) {
                    try {
                        if (window.ipc) {
                            window.ipc.postMessage(JSON.stringify({ cmd: cmd, args: args || {} }));
                        }
                        resolve("ok");
                    } catch (e) {
                        reject(e);
                    }
                });
            },
            core: {
                invoke: function(cmd, args) {
                    return window.__TAURI__.invoke(cmd, args);
                }
            }
        };

        window.addEventListener('error', function(e) {
            try {
                if (window.ipc) {
                    window.ipc.postMessage(JSON.stringify({
                        cmd: "log_error",
                        args: { message: "WINDOW ERROR: " + (e.message || "unknown") + " at " + (e.filename || "unknown") + ":" + e.lineno + ":" + e.colno + " stack: " + (e.error ? e.error.stack : "") }
                    }));
                }
            } catch (_) {}
        });

        window.addEventListener('unhandledrejection', function(e) {
            try {
                if (window.ipc) {
                    window.ipc.postMessage(JSON.stringify({
                        cmd: "log_error",
                        args: { message: "UNHANDLED REJECTION: " + (e.reason ? (e.reason.stack || e.reason.message || e.reason) : e) }
                    }));
                }
            } catch (_) {}
        });

        var _origConsoleError = console.error;
        console.error = function() {
            try {
                var args = Array.prototype.slice.call(arguments);
                _origConsoleError.apply(console, args);
                if (window.ipc) {
                    window.ipc.postMessage(JSON.stringify({
                        cmd: "log_error",
                        args: { message: "CONSOLE ERROR: " + args.join(" ") }
                    }));
                }
            } catch (_) {}
        };

        console.log("DockPanel Desktop (Pure Rust Edition) connected to embedded engine.");
        }
    "#;
    let init_script = &init_script;

    let target_url = format!("http://127.0.0.1:{}/", port);

    // Migrate WebView2 profile from Roaming %APPDATA% to machine-local %LOCALAPPDATA% and run
    // safe auto-cleanup BEFORE WebView2 opens locks on cache files.
    let data_dir = cleanup::migrate_webview_profile_to_local(&state.config_dir);
    let _ = cleanup::run_startup_auto_cleanup(&state);
    std::fs::create_dir_all(&data_dir).ok();
    let mut web_context = wry::WebContext::new(Some(data_dir));

    #[cfg(windows)]
    let webview_builder = {
        use wry::WebViewBuilderExtWindows;
        WebViewBuilder::with_web_context(&mut web_context).with_additional_browser_args(
            "--disk-cache-size=33554432 --media-cache-size=8388608 --disable-component-update --disable-background-networking --disable-breakpad",
        )
    };
    #[cfg(not(windows))]
    let webview_builder = WebViewBuilder::with_web_context(&mut web_context);

    let _webview = webview_builder
        .with_devtools(cfg!(debug_assertions))
        .with_initialization_script(init_script)
        .with_new_window_req_handler(|uri| {
            open_external_url(&uri);
            false
        })
        .with_ipc_handler(move |request| {
            let req_uri = request.uri().to_string();
            if !req_uri.starts_with(&expected_ipc_prefix) && req_uri != expected_origin {
                return;
            }
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&request.body()) {
                let cmd = val.get("cmd").and_then(|v| v.as_str()).unwrap_or("");
                let args = val.get("args");
                match cmd {
                    "log_error" | "log_info" => {
                        if let Some(msg) = args.and_then(|a| a.get("message")).and_then(|m| m.as_str()) {
                            let level = if cmd == "log_error" { "ERROR" } else { "INFO" };
                            let line = logging::format_log_line(level, "webview", msg);
                            let cfg = logging::active_config_dir();
                            logging::append_rotating_line(
                                &logging::webview_log_path(&cfg),
                                &line,
                                logging::DEFAULT_MAX_LOG_BYTES,
                            );
                        }
                    }
                    "open_url" | "open_external" => {
                        if let Some(url) = args.and_then(|a| a.get("url")).and_then(|u| u.as_str()) {
                            open_external_url(url);
                        }
                    }
                    "open_folder" | "open_site_folder" => {
                        if let Some(path) = args.and_then(|a| a.get("path")).and_then(|p| p.as_str()) {
                            let resolved = resolve_desktop_path(path);
                            let _ = std::process::Command::new("explorer.exe").arg(&resolved).spawn();
                        }
                    }
                    "open_vscode" => {
                        if let Some(path) = args.and_then(|a| a.get("path")).and_then(|p| p.as_str()) {
                            let resolved = resolve_desktop_path(path);
                            if let Some(code_exe) = resolve_vscode_binary() {
                                let _ = std::process::Command::new(&code_exe).arg(&resolved).spawn();
                            }
                        }
                    }
                    _ => {}
                }
            }
        })
        .with_url(&target_url)
        .build(&window)?;

    let state_exit = state.clone();
    event_loop.run(move |event, _, control_flow| {
        let _ = &_webview;
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                let minimize = state_exit
                    .get_settings()
                    .get("minimize_to_tray")
                    .map(|v| v != "false")
                    .unwrap_or(true);
                if minimize && tray_handle.is_some() {
                    window.set_visible(false);
                } else {
                    dockpanel_runtime::remove_api_token(&state_exit.agent_runtime_root());
                    state_exit.set_api_port(None);
                    state_exit.stop_all_workers();
                    if let Some(ref th) = tray_handle {
                        th.shutdown();
                    }
                    *control_flow = ControlFlow::Exit;
                }
            }
            Event::UserEvent(action) => match action {
                tray::TrayAction::ShowWindow => {
                    window.set_visible(true);
                    window.set_focus();
                }
                tray::TrayAction::OpenSitesFolder => {
                    let dir = state_exit.get_default_sites_dir();
                    let _ = std::fs::create_dir_all(&dir);
                    #[cfg(windows)]
                    let _ = std::process::Command::new("explorer.exe").arg(&dir).spawn();
                }
                tray::TrayAction::QuitApp => {
                    dockpanel_runtime::remove_api_token(&state_exit.agent_runtime_root());
                    state_exit.set_api_port(None);
                    state_exit.stop_all_workers();
                    if let Some(ref th) = tray_handle {
                        th.shutdown();
                    }
                    *control_flow = ControlFlow::Exit;
                }
            },
            Event::LoopDestroyed => {
                state_exit.stop_all_workers();
            }
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routes::*;

    #[cfg(windows)]
    #[test]
    fn test_single_instance_guard_prevents_second_acquire() {
        let name = format!("Local\\DockPanelTestMutex_{}", uuid::Uuid::new_v4());
        let first = acquire_single_instance_lock(&name);
        assert!(first.is_some(), "First instance must acquire the named mutex");
        let second = acquire_single_instance_lock(&name);
        assert!(second.is_none(), "Second instance must be blocked while first is alive");
        drop(first);
        let third = acquire_single_instance_lock(&name);
        assert!(third.is_some(), "Lock must be acquirable again after first instance drops");
    }

    #[test]
    fn test_open_external_url_validation() {
        assert!(!open_external_url("file:///C:/Windows/System32/calc.exe"));
        assert!(!open_external_url("javascript:alert(1)"));
        assert!(!open_external_url(""));
        assert!(!open_external_url("   "));
        assert!(!open_external_url("cmd.exe /c calc"));
    }

    #[tokio::test]
    async fn test_static_handler_serves_assets() {
        let resp = static_handler("/".parse().unwrap()).await.into_response();
        assert_eq!(resp.status(), StatusCode::OK);
        let ct = resp.headers().get(header::CONTENT_TYPE).unwrap().to_str().unwrap();
        assert!(ct.contains("text/html"));

        // Extract the JS bundle path dynamically from index.html
        let body = axum::body::to_bytes(resp.into_body(), 1024 * 64).await.unwrap();
        let html = String::from_utf8_lossy(&body);
        let js_match = html
            .lines()
            .find(|l| l.contains("src=\"/assets/"))
            .and_then(|l| {
                let start = l.find("src=\"")? + 5;
                let end = l[start..].find('"')? + start;
                Some(&l[start..end])
            })
            .expect("index.html must reference a JS asset in /assets/");

        let uri: axum::http::Uri = js_match.parse().unwrap();
        let resp_js = static_handler(uri).await.into_response();
        assert_eq!(resp_js.status(), StatusCode::OK);
        let ct_js = resp_js.headers().get(header::CONTENT_TYPE).unwrap().to_str().unwrap();
        assert!(ct_js.contains("javascript"));
    }

    #[tokio::test]
    async fn test_api_sites_start_stop() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_api_test_{}", uuid::Uuid::new_v4()));
        let config_dir = temp_dir.join("config");
        let sites_dir = temp_dir.join("sites");
        let state = Arc::new(AppState::new_with_dirs(config_dir, sites_dir));

        let site = state.create_site("api-lifecycle-test.local", Some("8.3")).unwrap();

        // Stop site via stop_site_handler
        let resp = stop_site_handler(State(state.clone()), Path(site.id.clone())).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(state.get_site(&site.id).unwrap().status, "stopped");

        // Start site via start_site_handler
        let resp = start_site_handler(State(state.clone()), Path(site.id.clone())).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(state.get_site(&site.id).unwrap().status, "active");

        let _ = state.stop_site(&site.id);
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_create_site_handler_rejects_invalid_domain() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_bad_site_{}", uuid::Uuid::new_v4()));
        let config_dir = temp_dir.join("config");
        let sites_dir = temp_dir.join("sites");
        let state = Arc::new(AppState::new_with_dirs(config_dir, sites_dir));

        let resp = create_site_handler(
            State(state.clone()),
            Json(serde_json::json!({ "domain": "../evil", "php_version": "8.3" })),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert!(state.list_sites().is_empty());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_select_startup_port_logic() {
        let cfg = router::RouterConfig {
            preferred_port: 80,
            active_port: 8443,
        };
        // 1. Preferred port free -> chooses 80
        assert_eq!(select_startup_port_with(&cfg, |p| p == 80), 80);
        // 2. Preferred occupied, persisted active_port bindable -> keeps active_port
        assert_eq!(select_startup_port_with(&cfg, |p| p == 8443 || p == 8080), 8443);
        // 3. Both occupied -> probes [8080, 8443, 3000, 0] and picks first available
        assert_eq!(select_startup_port_with(&cfg, |p| p == 3000), 3000);
        // 4. All static alternatives occupied -> probes 0 and returns non-zero ephemeral port
        let eph = select_startup_port_with(&cfg, |p| p == 0);
        assert_ne!(eph, 0);
    }

    #[tokio::test]
    async fn test_api_port_conflict_and_resolve() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_port_test_{}", uuid::Uuid::new_v4()));
        let config_dir = temp_dir.join("config");
        let sites_dir = temp_dir.join("sites");
        let state = Arc::new(AppState::new_with_dirs(config_dir, sites_dir));

        // GET conflict
        let conflict_json = port_conflict_handler(
            State(state.clone()),
            axum::extract::Query(PortConflictQuery { port: Some(80) }),
        )
        .await;
        assert_eq!(conflict_json["preferred_port"], 80);
        assert!(conflict_json.get("alternatives").is_some());

        // Pick a guaranteed free port for testing use_port & no-op guard
        let free_probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let free_port = free_probe.local_addr().unwrap().port();
        drop(free_probe);

        // POST resolve use_port
        let resolve_resp = port_resolve_handler(
            State(state.clone()),
            Json(PortResolvePayload {
                action: "use_port".to_string(),
                port: Some(free_port),
                pid: None,
            }),
        )
        .await;
        assert_eq!(resolve_resp.status(), StatusCode::OK);
        assert_eq!(state.get_router_config().active_port, free_port);

        // No-op guard: calling use_port with already-active port succeeds without restart
        let noop_resp = port_resolve_handler(
            State(state.clone()),
            Json(PortResolvePayload {
                action: "use_port".to_string(),
                port: Some(free_port),
                pid: None,
            }),
        )
        .await;
        assert_eq!(noop_resp.status(), StatusCode::OK);
        let noop_body = axum::body::to_bytes(noop_resp.into_body(), 1024 * 64).await.unwrap();
        let noop_val: serde_json::Value = serde_json::from_slice(&noop_body).unwrap();
        assert_eq!(noop_val["success"], true);
        assert_eq!(noop_val["active_port"], free_port);

        // POST resolve use_port on an occupied port returns success: false
        let occupied_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let occupied_port = occupied_listener.local_addr().unwrap().port();

        let occ_resp = port_resolve_handler(
            State(state.clone()),
            Json(PortResolvePayload {
                action: "use_port".to_string(),
                port: Some(occupied_port),
                pid: None,
            }),
        )
        .await;
        assert_eq!(occ_resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(occ_resp.into_body(), 1024 * 64).await.unwrap();
        let val: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(val["success"], false);
        assert!(val["message"].as_str().unwrap().contains("already in use"));
        drop(occupied_listener);

        // POST resolve stop_process with mismatched PID returns 409 Conflict
        let mismatch_resp = port_resolve_handler(
            State(state.clone()),
            Json(PortResolvePayload {
                action: "stop_process".to_string(),
                port: Some(free_port),
                pid: Some(999_999),
            }),
        )
        .await;
        assert_eq!(mismatch_resp.status(), StatusCode::CONFLICT);

        // POST resolve stop_process self PID returns 400 Bad Request
        let self_pid_resp = port_resolve_handler(
            State(state.clone()),
            Json(PortResolvePayload {
                action: "stop_process".to_string(),
                port: Some(80),
                pid: Some(std::process::id()),
            }),
        )
        .await;
        assert_eq!(self_pid_resp.status(), StatusCode::BAD_REQUEST);

        // POST resolve stop_process system PID 4 returns 400 Bad Request
        let sys_pid_resp = port_resolve_handler(
            State(state.clone()),
            Json(PortResolvePayload {
                action: "stop_process".to_string(),
                port: Some(80),
                pid: Some(4),
            }),
        )
        .await;
        assert_eq!(sys_pid_resp.status(), StatusCode::BAD_REQUEST);

        // POST resolve unknown action returns 400 Bad Request
        let bad_resp = port_resolve_handler(
            State(state.clone()),
            Json(PortResolvePayload {
                action: "invalid_action".to_string(),
                port: None,
                pid: None,
            }),
        )
        .await;
        assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);

        // When checking a port held by current process, port_conflict_handler reports in_use == false
        let self_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let self_port = self_listener.local_addr().unwrap().port();
        let self_status = router::check_port_status(self_port);
        if self_status.pid == Some(std::process::id()) {
            let conflict_self = port_conflict_handler(
                State(state.clone()),
                axum::extract::Query(PortConflictQuery {
                    port: Some(self_port),
                }),
            )
            .await;
            assert_eq!(conflict_self["in_use"], false);
            assert!(conflict_self["process_name"].is_null());
        }
        drop(self_listener);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_api_wordpress_endpoints_lifecycle() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_wp_api_test_{}", uuid::Uuid::new_v4()));
        let config_dir = temp_dir.join("config");
        let sites_dir = temp_dir.join("sites");
        let state = Arc::new(AppState::new_with_dirs(config_dir, sites_dir));

        let site = state.create_site("wp-lifecycle.test", Some("8.3")).unwrap();

        // 1. Initial info: uninstalled
        let resp = get_wordpress_info_handler(State(state.clone()), Path(site.id.clone())).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), 1024 * 64).await.unwrap();
        let val: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(val["installed"], false);

        // 2. Install WordPress (verifies duplicate admin_pass + admin_password aliases do not 422)
        let req = serde_json::json!({
            "admin_user": "wpadmin",
            "admin_pass": "wpsecret999",
            "admin_password": "wpsecret999",
            "admin_email": "wpadmin@wp-lifecycle.test",
            "title": "Lifecycle Site",
            "site_title": "Lifecycle Site",
            "url": "http://wp-lifecycle.test"
        });
        let install_resp = install_wordpress_handler(State(state.clone()), Path(site.id.clone()), Json(req)).await;
        assert_eq!(install_resp.status(), StatusCode::CREATED);
        assert_eq!(state.get_site(&site.id).unwrap().php_preset.as_deref(), Some("wordpress"));

        // 3. Post-install info: installed
        let resp2 = get_wordpress_info_handler(State(state.clone()), Path(site.id.clone())).await;
        let body2 = axum::body::to_bytes(resp2.into_body(), 1024 * 64).await.unwrap();
        let val2: serde_json::Value = serde_json::from_slice(&body2).unwrap();
        assert_eq!(val2["installed"], true);
        assert_eq!(val2["version"], "6.7.1");

        // 4. Reinstall core
        let re_resp = reinstall_wordpress_core_handler(State(state.clone()), Path(site.id.clone()), None).await;
        assert_eq!(re_resp.status(), StatusCode::OK);

        // 5. DB & Features & Plugins & Themes
        let db_resp = wordpress_db_info_handler(
            State(state.clone()),
            Path(site.id.clone()),
            axum::extract::Query(routes::WpRefreshQuery::default()),
        )
        .await;
        assert_eq!(db_resp.status(), StatusCode::OK);

        let feat_resp = wordpress_features_status_handler(
            State(state.clone()),
            Path(site.id.clone()),
            axum::extract::Query(routes::WpRefreshQuery::default()),
        )
        .await;
        assert_eq!(feat_resp.status(), StatusCode::OK);

        let pl_resp = wordpress_plugins_handler(
            State(state.clone()),
            Path(site.id.clone()),
            axum::extract::Query(routes::WpRefreshQuery::default()),
        )
        .await;
        assert_eq!(pl_resp.status(), StatusCode::OK);

        let th_resp = wordpress_themes_handler(
            State(state.clone()),
            Path(site.id.clone()),
            axum::extract::Query(routes::WpRefreshQuery::default()),
        )
        .await;
        assert_eq!(th_resp.status(), StatusCode::OK);

        let _ = state.stop_site(&site.id);
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_php_versions_and_switch_endpoints() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_php_api_test_{}", uuid::Uuid::new_v4()));
        let config_dir = temp_dir.join("config");
        let sites_dir = temp_dir.join("sites");
        let state = Arc::new(AppState::new_with_dirs(config_dir, sites_dir));

        let Json(versions_val) = php_versions_handler(
            State(state.clone()),
            axum::extract::Query(routes::RefreshQuery::default()),
        )
        .await;
        let versions = versions_val["versions"].as_array().unwrap();
        assert!(versions.len() >= 8);
        for v in versions {
            // fpm_running must match installed so PhpVersionPicker never claims PHP-FPM is stopped when PHP is ready.
            assert_eq!(v["installed"], v["fpm_running"]);
        }

        // Unsupported PHP version should return 400 BAD_REQUEST
        let bad_install = php_install_handler(
            State(state.clone()),
            Json(serde_json::json!({ "version": "5.2" })),
        )
        .await;
        assert_eq!(bad_install.status(), StatusCode::BAD_REQUEST);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_full_desktop_e2e_workflows() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_e2e_test_{}", uuid::Uuid::new_v4()));
        let config_dir = temp_dir.join("config");
        let sites_dir = temp_dir.join("sites");
        let state = Arc::new(AppState::new_with_dirs(config_dir, sites_dir));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = Router::new()
            .nest("/api", build_api_router(state.clone()))
            .fallback(static_handler);
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let client = reqwest::Client::new();
        let base = format!("http://127.0.0.1:{}/api", addr.port());

        // 1. Create site
        let created_text = client
            .post(format!("{}/sites", base))
            .header("content-type", "application/json")
            .body(serde_json::json!({"domain": "e2e-wp.test", "php_version": "8.3"}).to_string())
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        let created: serde_json::Value = serde_json::from_str(&created_text).unwrap();
        let id = created["id"].as_str().unwrap().to_string();
        assert_eq!(created["runtime"], "php");
        assert_eq!(created["enabled"], true);

        // 2. Provision log SSE returns complete event without closing empty
        let sse_res = client
            .get(format!("{}/sites/{}/provision-log", base, id))
            .send()
            .await
            .unwrap();
        assert_eq!(sse_res.status(), StatusCode::OK);
        let sse_text = sse_res.text().await.unwrap();
        assert!(sse_text.contains("\"step\":\"complete\""), "SSE output: {}", sse_text);

        // 3. Metrics overview + health summary + env
        let metrics_text = client
            .get(format!("{}/sites/metrics-overview", base))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        let metrics: serde_json::Value = serde_json::from_str(&metrics_text).unwrap();
        assert!(metrics[&id]["disk_usage_bytes"].as_u64().is_some());

        let summary_text = client
            .get(format!("{}/sites/{}/health-summary", base, id))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        let summary: serde_json::Value = serde_json::from_str(&summary_text).unwrap();
        let health_score = summary["score"].as_u64().unwrap();
        assert!(health_score > 0 && health_score <= 100);
        assert!(summary["checks"].as_array().map(|a| a.len() == 4).unwrap_or(false));

        // 3b. Website Settings Score + 1-click optimization
        let settings_score_text = client
            .get(format!("{}/sites/{}/settings-score", base, id))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        let settings_score: serde_json::Value = serde_json::from_str(&settings_score_text).unwrap();
        assert!(settings_score["score"].as_u64().is_some());
        assert!(settings_score["checks"].as_array().map(|a| a.len() == 6).unwrap_or(false));

        let fix_text = client
            .post(format!("{}/sites/{}/settings-score/fix", base, id))
            .header("content-type", "application/json")
            .body(serde_json::json!({ "action": "enable_backup_schedule" }).to_string())
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        let fix_json: serde_json::Value = serde_json::from_str(&fix_text).unwrap();
        assert!(fix_json["score"].as_u64().unwrap() >= settings_score["score"].as_u64().unwrap());

        // 4. WordPress 1-click install (even with duplicate aliases) + features + toolkit list
        let wp_res = client
            .post(format!("{}/sites/{}/wordpress/install", base, id))
            .header("content-type", "application/json")
            .body(
                serde_json::json!({
                    "title": "E2E WP",
                    "admin_user": "admin",
                    "admin_pass": "pass1234",
                    "admin_password": "pass1234",
                    "admin_email": "admin@e2e-wp.test"
                })
                .to_string(),
            )
            .send()
            .await
            .unwrap();
        assert_eq!(wp_res.status(), StatusCode::CREATED);

        let wp_sites_text = client
            .get(format!("{}/wordpress/sites", base))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        let wp_sites: serde_json::Value = serde_json::from_str(&wp_sites_text).unwrap();
        assert_eq!(wp_sites.as_array().unwrap().len(), 1);

        let maint_res = client
            .post(format!("{}/sites/{}/wordpress/maintenance", base, id))
            .header("content-type", "application/json")
            .body(serde_json::json!({"enabled": true}).to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(maint_res.status(), StatusCode::OK);

        // 5. File manager create, write, read, delete
        let f_create = client
            .post(format!("{}/sites/{}/files/create?path=notes.txt&type=file", base, id))
            .send()
            .await
            .unwrap();
        assert_eq!(f_create.status(), StatusCode::OK);

        let f_write = client
            .put(format!("{}/sites/{}/files/write", base, id))
            .header("content-type", "application/json")
            .body(serde_json::json!({"path": "notes.txt", "content": "hello dockpanel"}).to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(f_write.status(), StatusCode::OK);

        let f_read_text = client
            .get(format!("{}/sites/{}/files/read?path=notes.txt", base, id))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        let f_read: serde_json::Value = serde_json::from_str(&f_read_text).unwrap();
        assert_eq!(f_read["content"], "hello dockpanel");

        // 6. Env get/put
        let env_put = client
            .put(format!("{}/sites/{}/env", base, id))
            .header("content-type", "application/json")
            .body(serde_json::json!({"vars": [{"key": "APP_ENV", "value": "local"}]}).to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(env_put.status(), StatusCode::OK);
        let env_get_text = client
            .get(format!("{}/sites/{}/env", base, id))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        let env_get: serde_json::Value = serde_json::from_str(&env_get_text).unwrap();
        assert_eq!(env_get["vars"][0]["key"], "APP_ENV");

        let _ = state.stop_site(&id);
        server.abort();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_audited_desktop_endpoints_and_events() {
        async fn req_json(
            client: &reqwest::Client,
            method: reqwest::Method,
            url: &str,
            body: Option<serde_json::Value>,
        ) -> (reqwest::StatusCode, serde_json::Value) {
            let mut builder = client.request(method, url);
            if let Some(b) = body {
                builder = builder
                    .header("content-type", "application/json")
                    .body(b.to_string());
            }
            let resp = builder.send().await.unwrap();
            let status = resp.status();
            let txt = resp.text().await.unwrap();
            let val = serde_json::from_str(&txt).unwrap_or(serde_json::json!(null));
            (status, val)
        }

        let temp_dir = std::env::temp_dir().join(format!("dockpanel_audit_e2e_{}", uuid::Uuid::new_v4()));
        let config_dir = temp_dir.join("config");
        let sites_dir = temp_dir.join("sites");
        let state = Arc::new(AppState::new_with_dirs(config_dir.clone(), sites_dir));

        let app = build_api_router(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let client = reqwest::Client::new();
        let base = format!("http://127.0.0.1:{}", port);
        let test_domain = format!("audit-{}.test", uuid::Uuid::new_v4().simple());

        // 1. Health, System Info, Settings & Branding
        let (st, health) = req_json(&client, reqwest::Method::GET, &format!("{}/settings/health", base), None).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(health["db"], "ok");
        assert_eq!(health["database"], true);

        let (st, sys_info) = req_json(&client, reqwest::Method::GET, &format!("{}/system/info", base), None).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(sys_info["os"], "Windows");

        let (st, _) = req_json(
            &client,
            reqwest::Method::PUT,
            &format!("{}/settings", base),
            Some(serde_json::json!({"panel_name": "Studio Local"})),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let (_, branding) = req_json(&client, reqwest::Method::GET, &format!("{}/branding", base), None).await;
        assert_eq!(branding["panel_name"], "Studio Local");

        // 2. Create Site -> Activity + Notifications populated
        let (st, created) = req_json(
            &client,
            reqwest::Method::POST,
            &format!("{}/sites", base),
            Some(serde_json::json!({ "domain": test_domain })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let site_id = created["id"].as_str().unwrap().to_string();

        let (_, unread_before) = req_json(&client, reqwest::Method::GET, &format!("{}/notifications/unread-count", base), None).await;
        assert!(unread_before["count"].as_u64().unwrap_or(0) >= 1);

        let (st, _) = req_json(&client, reqwest::Method::POST, &format!("{}/notifications/read-all", base), None).await;
        assert_eq!(st, StatusCode::OK);
        let (_, unread_after) = req_json(&client, reqwest::Method::GET, &format!("{}/notifications/unread-count", base), None).await;
        assert_eq!(unread_after["count"], 0);

        let (_, activity) = req_json(&client, reqwest::Method::GET, &format!("{}/activity", base), None).await;
        assert!(!activity.as_array().unwrap().is_empty());

        // 3. Desktop open-folder domain validation
        let (bad_st, _) = req_json(
            &client,
            reqwest::Method::POST,
            &format!("{}/desktop/open-folder", base),
            Some(serde_json::json!({"domain": "../evil"})),
        )
        .await;
        assert_eq!(bad_st, StatusCode::BAD_REQUEST);

        let (ok_st, _) = req_json(
            &client,
            reqwest::Method::POST,
            &format!("{}/desktop/open-folder", base),
            Some(serde_json::json!({"domain": test_domain})),
        )
        .await;
        assert_eq!(ok_st, StatusCode::OK);

        // 4. Streaming WordPress install -> poll state.php_installs until done
        let (wp_st, wp_body) = req_json(
            &client,
            reqwest::Method::POST,
            &format!("{}/sites/{}/wordpress/install", base, site_id),
            Some(serde_json::json!({
                "title": "Audit WP",
                "admin_user": "admin",
                "admin_pass": "StrongPass!123",
                "admin_email": format!("admin@{}", test_domain),
                "stream": true
            })),
        )
        .await;
        assert_eq!(wp_st, StatusCode::ACCEPTED);
        let iid = wp_body["install_id"].as_str().unwrap().to_string();

        let mut wp_done = false;
        for _ in 0..1200 {
            if let Ok(jobs) = state.php_installs.lock() {
                if jobs.get(&iid).map(|j| j.done).unwrap_or(false) {
                    wp_done = true;
                    break;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(wp_done, "Streaming WordPress install job must complete");

        let (_, wp_info) = req_json(&client, reqwest::Method::GET, &format!("{}/sites/{}/wordpress", base, site_id), None).await;
        assert_eq!(wp_info["installed"], true);

        // 5. Local SQLite database lifecycle & query
        let db_name = format!("auditdb_{}", uuid::Uuid::new_v4().simple());
        let (db_st, db_obj) = req_json(
            &client,
            reqwest::Method::POST,
            &format!("{}/databases", base),
            Some(serde_json::json!({ "name": db_name })),
        )
        .await;
        assert_eq!(db_st, StatusCode::CREATED);
        let db_id = db_obj["id"].as_str().unwrap().to_string();

        let (cred_st, _) = req_json(&client, reqwest::Method::GET, &format!("{}/databases/{}/credentials", base, db_id), None).await;
        assert_eq!(cred_st, StatusCode::OK);

        if state::find_php_binary(None).is_some() {
            let (ct_st, ct_body) = req_json(
                &client,
                reqwest::Method::POST,
                &format!("{}/databases/{}/query", base, db_id),
                Some(serde_json::json!({ "sql": "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT)" })),
            )
            .await;
            assert_eq!(ct_st, StatusCode::OK, "CREATE TABLE failed: {ct_body}");

            let (ins_st, _) = req_json(
                &client,
                reqwest::Method::POST,
                &format!("{}/databases/{}/query", base, db_id),
                Some(serde_json::json!({ "sql": "INSERT INTO items (name) VALUES ('hello')" })),
            )
            .await;
            assert_eq!(ins_st, StatusCode::OK);

            let (sel_st, sel) = req_json(
                &client,
                reqwest::Method::POST,
                &format!("{}/databases/{}/query", base, db_id),
                Some(serde_json::json!({ "sql": "SELECT name FROM items" })),
            )
            .await;
            assert_eq!(sel_st, StatusCode::OK);
            assert_eq!(sel["rows"][0][0], "hello");

            let (_, schema) = req_json(&client, reqwest::Method::GET, &format!("{}/databases/{}/schema-overview", base, db_id), None).await;
            assert_eq!(schema["tables"]["rows"][0][0], "items");

            let (exp_st, exp_body) = req_json(
                &client,
                reqwest::Method::POST,
                &format!("{}/databases/{}/export", base, db_id),
                Some(serde_json::json!({})),
            )
            .await;
            assert_eq!(exp_st, StatusCode::OK, "export failed: {exp_body}");
            let dump_name = exp_body["filename"].as_str().unwrap().to_string();

            let (dmps_st, dmps) = req_json(&client, reqwest::Method::GET, &format!("{}/databases/{}/dumps", base, db_id), None).await;
            assert_eq!(dmps_st, StatusCode::OK);
            assert!(!dmps.as_array().unwrap().is_empty());

            let (imp_st, _) = req_json(
                &client,
                reqwest::Method::POST,
                &format!("{}/databases/{}/import", base, db_id),
                Some(serde_json::json!({ "filename": dump_name })),
            )
            .await;
            assert_eq!(imp_st, StatusCode::OK);

            let (dd_st, _) = req_json(
                &client,
                reqwest::Method::DELETE,
                &format!("{}/databases/{}/dumps/{}", base, db_id, dump_name),
                None,
            )
            .await;
            assert_eq!(dd_st, StatusCode::OK);
        }

        // File compress/extract/copy test
        let (comp_st, comp_body) = req_json(
            &client,
            reqwest::Method::POST,
            &format!("{}/sites/{}/files/compress", base, site_id),
            Some(serde_json::json!({ "sources": ["wp-config.php"], "destination": "cfg.zip" })),
        )
        .await;
        assert_eq!(comp_st, StatusCode::OK, "compress failed: {comp_body}");

        let (ext_st, _) = req_json(
            &client,
            reqwest::Method::POST,
            &format!("{}/sites/{}/files/extract", base, site_id),
            Some(serde_json::json!({ "archive": "cfg.zip", "destination": "extracted" })),
        )
        .await;
        assert_eq!(ext_st, StatusCode::OK);

        let (db_del_st, _) = req_json(&client, reqwest::Method::DELETE, &format!("{}/databases/{}", base, db_id), None).await;
        assert_eq!(db_del_st, StatusCode::OK);

        // 6. Site backups lifecycle (create -> SSE done -> list -> download -> delete)
        let (bk_st, bk_body) = req_json(&client, reqwest::Method::POST, &format!("{}/sites/{}/backups", base, site_id), None).await;
        assert_eq!(bk_st, StatusCode::ACCEPTED);
        let bid = bk_body["backup_id"].as_str().unwrap().to_string();
        for _ in 0..120 {
            if let Ok(jobs) = state.php_installs.lock() {
                if jobs.get(&bid).map(|j| j.done).unwrap_or(false) {
                    break;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }

        let (_, bk_list) = req_json(&client, reqwest::Method::GET, &format!("{}/sites/{}/backups", base, site_id), None).await;
        let bk_arr = bk_list.as_array().unwrap();
        assert_eq!(bk_arr.len(), 1);
        let zip_id = bk_arr[0]["id"].as_str().unwrap().to_string();

        let dl = client
            .get(format!("{}/sites/{}/backups/{}/download", base, site_id, zip_id))
            .send()
            .await
            .unwrap();
        assert_eq!(dl.status(), StatusCode::OK);
        let dl_bytes = dl.bytes().await.unwrap();
        assert!(dl_bytes.starts_with(b"PK"), "Backup download must be a valid ZIP archive");

        let (bk_del_st, _) = req_json(&client, reqwest::Method::DELETE, &format!("{}/sites/{}/backups/{}", base, site_id, zip_id), None).await;
        assert_eq!(bk_del_st, StatusCode::OK);
        let _ = std::fs::remove_dir_all(backups::site_backups_dir(&test_domain));

        // 7. Logs & system logs endpoints
        let (_, log_sizes) = req_json(&client, reqwest::Method::GET, &format!("{}/logs/sizes", base), None).await;
        assert!(log_sizes["files"].as_array().unwrap().len() >= 3);

        let (_, sys_logs) = req_json(&client, reqwest::Method::GET, &format!("{}/system-logs", base), None).await;
        assert!(!sys_logs.as_array().unwrap().is_empty());

        let (del_site_st, _) = req_json(&client, reqwest::Method::DELETE, &format!("{}/sites/{}", base, site_id), None).await;
        assert_eq!(del_site_st, StatusCode::OK);
        server.abort();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_wordpress_setup_integrity_ssl_and_single_active_theme() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_wp_toolkit_{}", uuid::Uuid::new_v4()));
        let config_dir = temp_dir.join("config");
        let sites_dir = temp_dir.join("sites");
        let state = Arc::new(AppState::new_with_dirs(config_dir, sites_dir));

        let app = build_api_router(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let client = reqwest::Client::new();
        let base = format!("http://127.0.0.1:{}", port);
        let custom_dir = temp_dir.join("custom_wp").join("wptoolkit.test");

        // Create site with custom document_root
        let create_resp = client
            .post(format!("{}/sites", base))
            .json(&serde_json::json!({
                "domain": "wptoolkit.test",
                "document_root": custom_dir.to_string_lossy().to_string()
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(create_resp.status(), StatusCode::OK);
        let site_json: serde_json::Value = create_resp.json().await.unwrap();
        let site_id = site_json["id"].as_str().unwrap().to_string();

        // Install WordPress synchronously in temp custom dir
        let install_resp = client
            .post(format!("{}/sites/{}/wordpress/install", base, site_id))
            .json(&serde_json::json!({
                "title": "Toolkit Test",
                "admin_user": "admin",
                "admin_pass": "InitialPass!123",
                "admin_email": "admin@wptoolkit.test"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(install_resp.status(), StatusCode::CREATED);

        // Setup endpoint should succeed
        let setup_resp = client
            .post(format!("{}/sites/{}/wordpress/setup", base, site_id))
            .json(&serde_json::json!({
                "site_title": "Updated Title",
                "admin_user": "admin",
                "admin_password": "UpdatedPass!456",
                "admin_email": "admin@wptoolkit.test"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(setup_resp.status(), StatusCode::OK);

        // POST /wordpress/integrity must work and return { clean, issues, message }
        let int_resp = client
            .post(format!("{}/sites/{}/wordpress/integrity", base, site_id))
            .send()
            .await
            .unwrap();
        assert_eq!(int_resp.status(), StatusCode::OK);
        let int_json: serde_json::Value = int_resp.json().await.unwrap();
        assert!(int_json.get("issues").and_then(|v| v.as_array()).is_some());

        // Themes list must never have more than 1 active theme
        let themes_resp = client
            .get(format!("{}/sites/{}/wordpress/themes", base, site_id))
            .send()
            .await
            .unwrap();
        assert_eq!(themes_resp.status(), StatusCode::OK);
        let themes_json: serde_json::Value = themes_resp.json().await.unwrap();
        let active_count = themes_json
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t["status"] == "active")
            .count();
        assert!(active_count <= 1, "Only 1 WordPress theme can be active at a time, got {}", active_count);

        // SSL status + provision endpoint should respond cleanly
        let ssl_resp = client
            .post(format!("{}/sites/{}/ssl/provision", base, site_id))
            .send()
            .await
            .unwrap();
        let ssl_st = ssl_resp.status();
        let ssl_txt = ssl_resp.text().await.unwrap_or_default();
        assert_eq!(ssl_st, StatusCode::OK, "SSL provision failed: {}", ssl_txt);

        // Delete site removes custom folder on disk too
        let del_resp = client
            .delete(format!("{}/sites/{}", base, site_id))
            .send()
            .await
            .unwrap();
        assert_eq!(del_resp.status(), StatusCode::OK);
        assert!(!custom_dir.exists());

        server.abort();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_sse_emits_inplace_download_progress_updates() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_sse_prog_{}", uuid::Uuid::new_v4()));
        let state = Arc::new(AppState::new_with_dirs(temp_dir.join("config"), temp_dir.join("sites")));
        let app = build_api_router(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let job_id = "wp-prog-test";
        state.push_install_progress(job_id, "cms", "Starting download...", "in_progress", Some(0), None, false);

        let st_bg = state.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(80)).await;
            st_bg.push_install_progress(job_id, "cms", "Downloading WordPress Core: 13.0 MB / 26.0 MB (50%)", "in_progress", Some(50), None, false);
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            st_bg.push_install_progress(job_id, "cms", "WordPress Core ready", "done", Some(100), None, false);
            st_bg.push_install_progress(job_id, "complete", "Done", "done", Some(100), None, true);
        });

        let body = reqwest::Client::new()
            .get(format!("http://127.0.0.1:{}/services/install/{}/log", port, job_id))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();

        assert!(body.contains("50%") || body.contains("\"progress\":50"), "SSE missed in-place 50% progress update: {}", body);
        assert!(body.contains("\"progress\":100"), "SSE missed 100% update: {}", body);

        let c = reqwest::Client::new();
        assert_eq!(c.get(format!("http://127.0.0.1:{}/stacks", port)).send().await.unwrap().status(), StatusCode::OK);
        assert_eq!(c.get(format!("http://127.0.0.1:{}/databases", port)).send().await.unwrap().status(), StatusCode::OK);
        assert_eq!(c.get(format!("http://127.0.0.1:{}/databases/sizes", port)).send().await.unwrap().status(), StatusCode::OK);

        server.abort();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_inspect_folder_and_connect_existing_wordpress_db_import() {
        use base64::{engine::general_purpose::STANDARD as B64, Engine};

        let temp_dir = std::env::temp_dir().join(format!("dockpanel_wp_connect_{}", uuid::Uuid::new_v4()));
        let existing_wp = temp_dir.join("my_existing_wp");
        std::fs::create_dir_all(existing_wp.join("wp-includes")).unwrap();
        std::fs::write(
            existing_wp.join("wp-includes").join("version.php"),
            "<?php $wp_version = '6.6.2';",
        )
        .unwrap();
        std::fs::write(
            existing_wp.join("wp-config.php"),
            "<?php\ndefine( 'DB_NAME', 'old_prod' );\n$table_prefix = 'wp_prod_';\n",
        )
        .unwrap();

        let state = Arc::new(AppState::new_with_dirs(temp_dir.join("config"), temp_dir.join("sites")));
        let app = build_api_router(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let c = reqwest::Client::new();
        let base = format!("http://127.0.0.1:{}", port);

        // 1. Inspect existing WP folder
        let insp_res: serde_json::Value = c
            .post(format!("{}/desktop/inspect-folder", base))
            .json(&serde_json::json!({ "path": existing_wp.to_string_lossy() }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(insp_res["is_wordpress"], true);
        assert_eq!(insp_res["wp_version"], "6.6.2");
        assert_eq!(insp_res["wp_table_prefix"], "wp_prod_");

        // 2. Connect existing WP folder without overwriting wp-config.php
        let create_res: serde_json::Value = c
            .post(format!("{}/sites", base))
            .json(&serde_json::json!({
                "domain": "connected-wp.test",
                "runtime": "php",
                "php_preset": "wordpress",
                "document_root": existing_wp.to_string_lossy(),
                "connect_existing": true
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let site_id = create_res["id"].as_str().unwrap().to_string();
        assert_eq!(
            std::fs::read_to_string(existing_wp.join("wp-config.php")).unwrap(),
            "<?php\ndefine( 'DB_NAME', 'old_prod' );\n$table_prefix = 'wp_prod_';\n"
        );

        // 3. Import uploaded database and verify wp-config.php credentials/URL update
        let imp_res = c
            .post(format!("{}/sites/{}/wordpress/import-database", base, site_id))
            .json(&serde_json::json!({
                "filename": "backup.sqlite",
                "content_base64": B64.encode(b"SQLite format 3\0testdb"),
                "target_url": "https://connected-wp.test"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(imp_res.status(), StatusCode::OK);
        let updated_cfg = std::fs::read_to_string(existing_wp.join("wp-config.php")).unwrap();
        assert!(updated_cfg.contains("define( 'WP_HOME', 'https://connected-wp.test' )"));
        assert!(updated_cfg.contains("define( 'WP_SITEURL', 'https://connected-wp.test' )"));
        assert!(updated_cfg.contains("$table_prefix = 'wp_prod_';"));

        server.abort();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_streaming_connect_existing_and_import_database_sse() {
        use base64::{engine::general_purpose::STANDARD as B64, Engine};

        let temp_dir = std::env::temp_dir().join(format!("dockpanel_wp_stream_{}", uuid::Uuid::new_v4()));
        let existing_wp = temp_dir.join("stream_wp");
        std::fs::create_dir_all(existing_wp.join("wp-includes")).unwrap();
        std::fs::write(
            existing_wp.join("wp-includes").join("version.php"),
            "<?php $wp_version = '6.7.0';",
        )
        .unwrap();
        std::fs::write(
            existing_wp.join("wp-config.php"),
            "<?php\ndefine( 'DB_NAME', 'old_db' );\n$table_prefix = 'wp_old_';\n",
        )
        .unwrap();

        let state = Arc::new(AppState::new_with_dirs(temp_dir.join("config"), temp_dir.join("sites")));
        let app = build_api_router(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let c = reqwest::Client::new();
        let base = format!("http://127.0.0.1:{}", port);

        // 1. Connect existing folder with stream=true and verify provision-log emits folder/hosts/runtime/complete
        let create_res: serde_json::Value = c
            .post(format!("{}/sites", base))
            .json(&serde_json::json!({
                "domain": "stream-wp.test",
                "runtime": "php",
                "php_preset": "wordpress",
                "document_root": existing_wp.to_string_lossy(),
                "connect_existing": true,
                "stream": true
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let site_id = create_res["id"].as_str().unwrap().to_string();

        let prov_sse = c
            .get(format!("{}/sites/{}/provision-log", base, site_id))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(prov_sse.contains("\"step\":\"folder\""), "missing folder step: {}", prov_sse);
        assert!(prov_sse.contains("\"step\":\"hosts\""), "missing hosts step: {}", prov_sse);
        assert!(prov_sse.contains("\"step\":\"runtime\""), "missing runtime step: {}", prov_sse);
        assert!(prov_sse.contains("\"step\":\"complete\""), "missing complete step: {}", prov_sse);

        // 2. Import DB with stream=true and verify SSE import-log streams all steps & logs
        let imp_start: serde_json::Value = c
            .post(format!("{}/sites/{}/wordpress/import-database", base, site_id))
            .json(&serde_json::json!({
                "filename": "backup.sqlite",
                "content_base64": B64.encode(b"SQLite format 3\0streamdb"),
                "target_url": "https://stream-wp.test",
                "stream": true
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(imp_start["streaming"], true);
        let sse_path = imp_start["sse_url"].as_str().unwrap();
        assert!(sse_path.starts_with("/api/sites/"));
        let stripped = sse_path.strip_prefix("/api").unwrap();

        let imp_sse = c
            .get(format!("{}{}", base, stripped))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(imp_sse.contains("\"step\":\"site_connect\""), "missing site_connect: {}", imp_sse);
        assert!(imp_sse.contains("\"step\":\"upload\""), "missing upload: {}", imp_sse);
        assert!(imp_sse.contains("\"step\":\"unpack\""), "missing unpack: {}", imp_sse);
        assert!(imp_sse.contains("\"step\":\"db_import\""), "missing db_import: {}", imp_sse);
        assert!(imp_sse.contains("\"step\":\"wp_config\""), "missing wp_config: {}", imp_sse);
        assert!(imp_sse.contains("\"step\":\"ssl_start\""), "missing ssl_start: {}", imp_sse);
        assert!(imp_sse.contains("\"step\":\"complete\""), "missing complete: {}", imp_sse);

        // 3. Verify per-site PHP errors, access logs, and real-time logs/stream SSE
        std::fs::create_dir_all(state.config_dir.join("logs")).unwrap();
        std::fs::write(
            state.php_error_log_path("stream-wp.test"),
            "[27-Nov-2026 01:45:00 UTC] PHP Warning: test warning in index.php\n",
        )
        .unwrap();
        state.append_site_access_log("stream-wp.test", "HTTPS GET / -> 301 (Location: https://stream-wp.test/) [4ms]");

        let php_logs_res: serde_json::Value = c
            .get(format!("{}/sites/{}/php-errors", base, site_id))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(php_logs_res["logs"].as_str().unwrap().contains("PHP Warning: test warning"));

        let acc_logs_res: serde_json::Value = c
            .get(format!("{}/sites/{}/access-logs?type=access", base, site_id))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(acc_logs_res["logs"].as_str().unwrap().contains("301 (Location: https://stream-wp.test/)"));

        // Stream initial snapshot and ensure connection closes cleanly when aborted/timed out
        let mut stream_resp = c
            .get(format!("{}/sites/{}/logs/stream?type=php", base, site_id))
            .send()
            .await
            .unwrap();
        assert_eq!(stream_resp.status(), StatusCode::OK);
        let first_chunk = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            stream_resp.chunk(),
        )
        .await
        .unwrap()
        .unwrap()
        .unwrap();
        let sse_txt = String::from_utf8_lossy(&first_chunk);
        assert!(sse_txt.contains("PHP Warning: test warning"), "SSE stream missed PHP log line: {}", sse_txt);

        server.abort();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_toggle_php_extension_in_ini_text() {
        let base_ini = ";extension_dir = \"ext\"\n;extension=intl\nextension=curl\n;zend_extension=opcache\n";
        let enabled_intl = toggle_php_extension_in_ini_text(base_ini, "intl", true);
        assert!(enabled_intl.contains("extension_dir = \"ext\""));
        assert!(enabled_intl.contains("\nextension=intl") || enabled_intl.contains("\r\nextension=intl"));

        let enabled_opcache = toggle_php_extension_in_ini_text(&enabled_intl, "opcache", true);
        assert!(enabled_opcache.contains("zend_extension=opcache"));

        let disabled_curl = toggle_php_extension_in_ini_text(&enabled_opcache, "curl", false);
        assert!(disabled_curl.contains(";extension=curl"));

        let appended_soap = toggle_php_extension_in_ini_text(&disabled_curl, "soap", true);
        assert!(appended_soap.contains("extension=soap"));
    }

    #[test]
    fn test_set_php_extension_rejects_invalid_and_builtins() {
        assert!(set_php_extension_enabled("8.3", "../bad", true).is_err());
        assert!(set_php_extension_enabled("8.3", "", true).is_err());
        assert!(set_php_extension_enabled("8.3", "core", false).is_err());
        assert!(set_php_extension_enabled("8.3", "standard", false).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn test_win_metrics_cpu_processes_and_network() {
        let m = win_metrics::collect(std::path::Path::new("C:\\"));
        assert!(m.cpu_usage >= 0.0 && m.cpu_usage <= 100.0);
        assert!(m.mem_total_mb > 0);
        let (procs, total) = win_metrics::list_processes(10);
        assert!(total > 0);
        assert!(!procs.is_empty());
        assert!(procs[0]["mem_mb"].as_f64().unwrap_or(0.0) > 0.0);
        let _ifaces = win_metrics::list_network();
    }

    #[tokio::test]
    async fn test_batch3_wp_endpoints_and_telemetry_api() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_b3_{}", uuid::Uuid::new_v4()));
        let state = Arc::new(AppState::new_with_dirs(temp_dir.join("config"), temp_dir.join("sites")));
        let site = state.create_site("b3wp.test", Some("8.3")).unwrap();
        let site_dir = state.site_dir(&site);
        wordpress::install_site_wordpress(
            &site_dir,
            "b3wp.test",
            &wordpress::InstallWpRequest {
                admin_user: Some("admin".to_string()),
                admin_pass: Some("pass1234".to_string()),
                admin_email: Some("a@b3wp.test".to_string()),
                title: Some("B3".to_string()),
                url: Some("http://b3wp.test".to_string()),
                db_engine: Some("sqlite".to_string()),
                db_port: None,
                php_version: None,
            },
        )
        .unwrap();

        state.record_site_traffic("b3wp.test", "/", 200, 4096, "127.0.0.1");
        state.push_metrics_point(serde_json::json!({ "cpu": 12.3, "mem": 45.6, "disk": 30.0, "time": "12:00:00" }));

        let app = build_api_router(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let base = format!("http://127.0.0.1:{}", port);
        let c = reqwest::Client::new();

        let health: serde_json::Value = c.get(format!("{}/health", base)).send().await.unwrap().json().await.unwrap();
        assert_eq!(health["version"], env!("CARGO_PKG_VERSION"));

        let stats: serde_json::Value = c.get(format!("{}/sites/{}/stats", base, site.id)).send().await.unwrap().json().await.unwrap();
        assert_eq!(stats["requests"], 1);
        assert_eq!(stats["bytes_sent"], 4096);

        let bw: serde_json::Value = c.get(format!("{}/sites/{}/bandwidth-usage", base, site.id)).send().await.unwrap().json().await.unwrap();
        assert_eq!(bw["used_bytes_this_month"], 4096);

        let hist: serde_json::Value = c.get(format!("{}/dashboard/metrics-history", base)).send().await.unwrap().json().await.unwrap();
        assert_eq!(hist["points"].as_array().unwrap().len(), 1);

        let harden: serde_json::Value = c
            .post(format!("{}/sites/{}/wordpress/harden", base, site.id))
            .json(&serde_json::json!({ "fixes": ["disable-file-editing", "force-ssl"] }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(harden.as_array().unwrap().len(), 2);

        let sec: serde_json::Value = c
            .get(format!("{}/sites/{}/wordpress/security-check", base, site.id))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(sec["checks"].as_array().unwrap().len() >= 6);

        let scan: serde_json::Value = c
            .post(format!("{}/sites/{}/wordpress/vuln-scan", base, site.id))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(scan["domain"], "b3wp.test");

        srv.abort();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_discover_folders_and_site_database_import() {
        let temp_dir = std::env::temp_dir().join(format!(
            "dockpanel_discover_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let config_dir = temp_dir.join("cfg");
        let sites_dir = temp_dir.join("sites");
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::create_dir_all(&sites_dir).unwrap();

        // Registered site folder (should be skipped by discovery)
        let reg_dir = sites_dir.join("already.test");
        std::fs::create_dir_all(&reg_dir).unwrap();
        std::fs::write(reg_dir.join("index.html"), "ok").unwrap();

        // Unregistered WordPress folder with an .sql dump inside
        let wp_dir = sites_dir.join("myshop.com");
        std::fs::create_dir_all(&wp_dir).unwrap();
        std::fs::write(
            wp_dir.join("wp-config.php"),
            "<?php define('DB_NAME', 'shop_db'); $table_prefix = 'wp_';",
        )
        .unwrap();
        std::fs::write(wp_dir.join("backup.sql"), "CREATE TABLE wp_options (id INT);").unwrap();

        // Unregistered Node folder
        let node_dir = sites_dir.join("api_backend");
        std::fs::create_dir_all(&node_dir).unwrap();
        std::fs::write(node_dir.join("package.json"), r#"{"name":"api"}"#).unwrap();

        // Hidden folder (should be skipped)
        std::fs::create_dir_all(sites_dir.join(".git")).unwrap();

        let state = Arc::new(AppState::new_with_dirs(config_dir, sites_dir.clone()));
        let reg_site = state
            .create_site_with_options("already.test", Some("static"), None, None, None, None)
            .unwrap();
        assert_eq!(reg_site.domain, "already.test");

        let app = build_api_router(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let base = format!("http://127.0.0.1:{}", port);
        let c = reqwest::Client::new();

        let disc: serde_json::Value = c
            .get(format!("{}/desktop/discover-folders", base))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();

        let folders = disc["folders"].as_array().unwrap();
        assert_eq!(folders.len(), 2);
        assert_eq!(folders[0]["name"], "myshop.com");
        assert_eq!(folders[0]["suggested_domain"], "myshop.test");
        assert_eq!(folders[0]["suggested_runtime"], "php");
        assert_eq!(folders[0]["inspection"]["is_wordpress"], true);
        assert_eq!(folders[0]["detected_db_files"][0]["name"], "backup.sql");

        assert_eq!(folders[1]["name"], "api_backend");
        assert_eq!(folders[1]["suggested_domain"], "api-backend.test");
        assert_eq!(folders[1]["suggested_runtime"], "node");

        // Import api_backend and upload a SQLite DB payload to /sites/{id}/database/import
        let imported: serde_json::Value = c
            .post(format!("{}/sites", base))
            .json(&serde_json::json!({
                "domain": "api-backend.test",
                "runtime": "node",
                "document_root": node_dir.to_string_lossy().to_string(),
                "connect_existing": true
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let imported_id = imported["id"].as_str().unwrap();

        use base64::{engine::general_purpose::STANDARD as B64, Engine};
        let fake_sqlite = b"SQLite format 3\0test-db-bytes";
        let imp_db: serde_json::Value = c
            .post(format!("{}/sites/{}/database/import", base, imported_id))
            .json(&serde_json::json!({
                "filename": "local.sqlite",
                "content_base64": B64.encode(fake_sqlite)
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(imp_db["ok"], true);
        assert_eq!(imp_db["engine"], "sqlite");

        // Re-discovering should now only show myshop.com
        let disc2: serde_json::Value = c
            .get(format!("{}/desktop/discover-folders", base))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(disc2["folders"].as_array().unwrap().len(), 1);

        srv.abort();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_database_maintenance_health_optimize_and_prune() {
        let temp_dir = std::env::temp_dir().join(format!(
            "dockpanel_db_maint_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let config_dir = temp_dir.join("cfg");
        let sites_dir = temp_dir.join("sites");
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::create_dir_all(&sites_dir).unwrap();

        let state = Arc::new(AppState::new_with_dirs(config_dir, sites_dir.clone()));

        // Create a temporary WP SQLite database inside a registered site
        let site = state
            .create_site_with_options("wpclean.test", Some("php"), None, None, None, None)
            .unwrap();
        let db_dir = state.site_dir(&site).join("wp-content").join("database");
        std::fs::create_dir_all(&db_dir).unwrap();
        let sqlite_path = db_dir.join(".ht.sqlite");

        if state::find_php_binary(None).is_none() {
            let _ = std::fs::remove_dir_all(&temp_dir);
            return;
        }

        // Seed WP tables + bloat + free pages
        std::fs::write(&sqlite_path, b"").unwrap();
        databases::run_sqlite_query(
            &sqlite_path,
            "CREATE TABLE wp_posts (ID INTEGER PRIMARY KEY, post_type TEXT, post_status TEXT, post_title TEXT)",
        )
        .unwrap();
        databases::run_sqlite_query(
            &sqlite_path,
            "CREATE TABLE wp_postmeta (meta_id INTEGER PRIMARY KEY, post_id INTEGER, meta_key TEXT)",
        )
        .unwrap();
        databases::run_sqlite_query(
            &sqlite_path,
            "CREATE TABLE wp_options (option_id INTEGER PRIMARY KEY, option_name TEXT, option_value TEXT, autoload TEXT)",
        )
        .unwrap();
        databases::run_sqlite_query(
            &sqlite_path,
            "INSERT INTO wp_posts (ID, post_type, post_status, post_title) VALUES (1, 'post', 'publish', 'Hello'), (2, 'revision', 'inherit', 'Rev1'), (3, 'post', 'auto-draft', 'Draft')",
        )
        .unwrap();
        databases::run_sqlite_query(
            &sqlite_path,
            "INSERT INTO wp_postmeta (meta_id, post_id, meta_key) VALUES (1, 1, 'valid'), (2, 9999, 'orphan')",
        )
        .unwrap();
        databases::run_sqlite_query(
            &sqlite_path,
            "INSERT INTO wp_options (option_id, option_name, option_value, autoload) VALUES (1, '_transient_timeout_old', '100', 'no'), (2, '_transient_old', 'payload', 'no')",
        )
        .unwrap();

        let db_id = format!("wp:{}", site.id);
        let app = build_api_router(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let base = format!("http://127.0.0.1:{}", port);
        let c = reqwest::Client::new();

        // 1. Health endpoint detects WP bloat
        let health: serde_json::Value = c
            .get(format!("{}/databases/{}/health", base, db_id))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(health["wp_bloat"]["detected"], true);
        assert_eq!(health["wp_bloat"]["revisions"], 1);
        assert_eq!(health["wp_bloat"]["auto_drafts"], 1);
        assert_eq!(health["wp_bloat"]["orphaned_meta"], 1);
        assert_eq!(health["wp_bloat"]["expired_transients"], 1);

        // 2. Dry-run prune leaves data intact
        let dry: serde_json::Value = c
            .post(format!("{}/databases/{}/prune", base, db_id))
            .json(&serde_json::json!({
                "dry_run": true,
                "categories": ["revisions", "auto_drafts", "orphaned_meta", "expired_transients"]
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(dry["dry_run"], true);
        assert_eq!(dry["rows_deleted"], 4);

        // 3. Apply prune + optimize
        let pruned: serde_json::Value = c
            .post(format!("{}/databases/{}/prune", base, db_id))
            .json(&serde_json::json!({
                "dry_run": false,
                "categories": ["revisions", "auto_drafts", "orphaned_meta", "expired_transients"],
                "optimize_after": true
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(pruned["ok"], true);
        assert_eq!(pruned["optimized"], true);

        let health_after: serde_json::Value = c
            .get(format!("{}/databases/{}/health", base, db_id))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(health_after["wp_bloat"]["revisions"], 0);
        assert_eq!(health_after["wp_bloat"]["orphaned_meta"], 0);
        assert_eq!(health_after["wp_bloat"]["expired_transients"], 0);

        // 4. Direct optimize endpoint
        let opt: serde_json::Value = c
            .post(format!("{}/databases/{}/optimize", base, db_id))
            .json(&serde_json::json!({ "action": "optimize" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(opt["ok"], true);
        assert_eq!(opt["integrity_status"], "ok");

        // 5. Maintenance summary
        let summary: serde_json::Value = c
            .get(format!("{}/databases/maintenance/summary", base))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(summary["total_databases"].as_u64().unwrap() >= 1);

        srv.abort();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_failed_import_rollback_preserves_files_and_returns_to_discover_folders() {
        let temp_dir = std::env::temp_dir().join(format!(
            "dockpanel_rollback_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let config_dir = temp_dir.join("cfg");
        let sites_dir = temp_dir.join("sites");
        let folder_dir = sites_dir.join("client-shop");
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::create_dir_all(&folder_dir).unwrap();
        std::fs::write(folder_dir.join("index.php"), "<?php echo 'shop ok';").unwrap();

        let state = Arc::new(AppState::new_with_dirs(config_dir, sites_dir.clone()));
        let app = build_api_router(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let base = format!("http://127.0.0.1:{}", port);
        let c = reqwest::Client::new();

        // 1. Register folder as a site (simulating initial step of import)
        let site: serde_json::Value = c
            .post(format!("{}/sites", base))
            .json(&serde_json::json!({
                "domain": "client-shop.local",
                "runtime": "php",
                "document_root": folder_dir.to_string_lossy().to_string(),
                "connect_existing": true
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let site_id = site["id"].as_str().unwrap();

        // Discover should NOT list it while registered
        let disc1: serde_json::Value = c
            .get(format!("{}/desktop/discover-folders", base))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(disc1["folders"].as_array().unwrap().len(), 0);

        // 2. Database import fails (invalid ZIP / payload) with rollback_on_failure=true
        use base64::{engine::general_purpose::STANDARD as B64, Engine};
        let fail_resp = c
            .post(format!("{}/sites/{}/database/import", base, site_id))
            .json(&serde_json::json!({
                "filename": "broken.zip",
                "content_base64": B64.encode(b"not-a-valid-zip"),
                "rollback_on_failure": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(fail_resp.status(), StatusCode::BAD_REQUEST);

        // 3. Site registration was rolled back, files STILL EXIST on disk,
        // and discover-folders returns "client-shop" ready for retry!
        assert!(folder_dir.join("index.php").is_file());
        let disc2: serde_json::Value = c
            .get(format!("{}/desktop/discover-folders", base))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let folders = disc2["folders"].as_array().unwrap();
        assert_eq!(folders.len(), 1);
        assert_eq!(folders[0]["name"], "client-shop");

        // 4. Explicit keep_files=true delete also preserves disk files
        let site2: serde_json::Value = c
            .post(format!("{}/sites", base))
            .json(&serde_json::json!({
                "domain": "client-shop.local",
                "runtime": "php",
                "document_root": folder_dir.to_string_lossy().to_string(),
                "connect_existing": true
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let del: serde_json::Value = c
            .delete(format!("{}/sites/{}?keep_files=true", base, site2["id"].as_str().unwrap()))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(del["success"], true);
        assert_eq!(del["kept_files"], true);
        assert!(folder_dir.join("index.php").is_file());

        // 5. Verify workable memory limit suggestion message
        let hint = mariadb::suggest_memory_limit_hint(
            "Allowed memory size of 134217728 bytes exhausted",
            Some(512),
        )
        .unwrap();
        assert!(hint.contains("2048 MB"));

        srv.abort();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_recursive_subdir_sql_discovery_and_directory_db_selection() {
        let temp_dir = std::env::temp_dir().join(format!(
            "dockpanel_subdir_sql_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let config_dir = temp_dir.join("cfg");
        let sites_dir = temp_dir.join("sites");
        let site_folder = sites_dir.join("furniture-schools2");
        let external_dir = temp_dir.join("external_backups");
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::create_dir_all(site_folder.join("app").join("sql")).unwrap();
        std::fs::create_dir_all(site_folder.join("wp-content").join("exports")).unwrap();
        std::fs::create_dir_all(sites_dir.join("_shared_backups").join("nested")).unwrap();
        std::fs::create_dir_all(external_dir.join("client_archives")).unwrap();

        std::fs::write(
            site_folder.join("wp-config.php"),
            "<?php define('DB_NAME', 'furniture_db'); $table_prefix = 'wpl8_'; define('WP_SITEURL', 'https://furnitureforschools.co.uk');",
        )
        .unwrap();

        // Matching SQL dump inside nested subdirectory app/sql/
        std::fs::write(
            site_folder.join("app").join("sql").join("local.sql"),
            "-- Database: `furniture_db`\nCREATE TABLE `wpl8_options` (id INT);\nINSERT INTO `wpl8_options` VALUES (1, 'siteurl', 'https://furnitureforschools.co.uk');\n",
        )
        .unwrap();

        // Mismatched SQL dump (belongs to another site) inside wp-content/exports/
        std::fs::write(
            site_folder.join("wp-content").join("exports").join("other_blog.sql"),
            "-- Database: `unrelated_blog`\nCREATE TABLE `other_options` (id INT);\nINSERT INTO `other_options` VALUES (1, 'siteurl', 'https://unrelated-blog.com');\n",
        )
        .unwrap();

        // Sibling directory SQL dump under Default Websites Directory
        std::fs::write(
            sites_dir.join("_shared_backups").join("nested").join("furniture_alt.sql"),
            "CREATE TABLE `wpl8_options` (id INT);\nINSERT INTO `wpl8_options` VALUES (1, 'siteurl', 'https://furnitureforschools.co.uk');\n",
        )
        .unwrap();

        // External backup directory SQLite dump outside sites_dir
        let ext_sqlite = external_dir.join("client_archives").join("chosen_from_dir.sqlite");
        std::fs::write(&ext_sqlite, b"SQLite format 3\0dir-selected").unwrap();

        let state = Arc::new(AppState::new_with_dirs(config_dir, sites_dir.clone()));
        let app = build_api_router(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let base = format!("http://127.0.0.1:{}", port);
        let c = reqwest::Client::new();

        // 1. Discover folders searches arbitrary nested subdirectories recursively & scores match/mismatch
        let disc: serde_json::Value = c
            .get(format!("{}/desktop/discover-folders", base))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let folders = disc["folders"].as_array().unwrap();
        let folder = folders.iter().find(|f| f["name"] == "furniture-schools2").unwrap();
        let detected = folder["detected_db_files"].as_array().unwrap();
        assert_eq!(detected.len(), 2);
        // Matching SQL dump should rank first with matches_site = true and prefix/url populated
        assert_eq!(detected[0]["relative_path"], "app/sql/local.sql");
        assert_eq!(detected[0]["matches_site"], true);
        assert_eq!(detected[0]["detected_prefix"], "wpl8_");
        assert_eq!(detected[0]["detected_site_url"], "https://furnitureforschools.co.uk");
        // Mismatched dump from another website should be flagged matches_site = false
        assert_eq!(detected[1]["relative_path"], "wp-content/exports/other_blog.sql");
        assert_eq!(detected[1]["matches_site"], false);

        // Root/sibling directory scan also surfaces _shared_backups/nested/furniture_alt.sql
        let root_dumps = disc["root_db_files"].as_array().unwrap();
        assert!(root_dumps.iter().any(|d| d["name"] == "furniture_alt.sql"));

        // 2. Inspect folder endpoint also returns recursive detected_db_files & other_directory_db_files
        let insp: serde_json::Value = c
            .post(format!("{}/desktop/inspect-folder", base))
            .json(&serde_json::json!({ "path": site_folder.to_string_lossy().to_string() }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(insp["detected_db_files"].as_array().unwrap().len(), 2);
        assert!(insp["other_directory_db_files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["name"] == "furniture_alt.sql" && d["matches_site"] == true));

        // 3. Scanning an unpicked external directory via /desktop/scan-db-files finds nested dumps
        //    but MUST NOT auto-approve arbitrary unpicked paths for /database/import.
        let scan: serde_json::Value = c
            .post(format!("{}/desktop/scan-db-files", base))
            .json(&serde_json::json!({
                "dir": external_dir.to_string_lossy().to_string(),
                "site_dir": site_folder.to_string_lossy().to_string()
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let ext_files = scan["files"].as_array().unwrap();
        assert_eq!(ext_files.len(), 1);
        assert_eq!(ext_files[0]["relative_path"], "client_archives/chosen_from_dir.sqlite");

        // 4. Site cannot import from an unpicked external directory until explicitly approved
        //    (e.g. via OS folder picker `pick: true` -> `approve_db_scan_dir`).
        let created: serde_json::Value = c
            .post(format!("{}/sites", base))
            .json(&serde_json::json!({
                "domain": "furniture-schools2.test",
                "runtime": "php",
                "document_root": site_folder.to_string_lossy().to_string(),
                "connect_existing": true
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let unapproved_resp = c
            .post(format!("{}/sites/{}/database/import", base, created["id"].as_str().unwrap()))
            .json(&serde_json::json!({
                "filename": "chosen_from_dir.sqlite",
                "local_path": ext_files[0]["path"]
            }))
            .send()
            .await
            .unwrap();
        assert!(
            !unapproved_resp.status().is_success(),
            "Unpicked external directory must not be auto-approved for local_path DB import"
        );

        // Simulate interactive OS picker approval (`pick: true`)
        state.approve_db_scan_dir(&external_dir);
        let imp: serde_json::Value = c
            .post(format!("{}/sites/{}/database/import", base, created["id"].as_str().unwrap()))
            .json(&serde_json::json!({
                "filename": "chosen_from_dir.sqlite",
                "local_path": ext_files[0]["path"]
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(imp["ok"], true);
        assert_eq!(imp["engine"], "sqlite");

        srv.abort();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_site_git_endpoints_lifecycle() {
        if git_repo::find_git_binary().is_none() {
            return;
        }
        let temp_dir = std::env::temp_dir().join(format!(
            "dockpanel_site_git_api_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let config_dir = temp_dir.join("cfg");
        let sites_dir = temp_dir.join("sites");
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::create_dir_all(&sites_dir).unwrap();

        let state = Arc::new(AppState::new_with_dirs(config_dir, sites_dir));
        let site = state
            .create_site_with_options("git-admin.test", Some("php"), None, None, None, None)
            .unwrap();
        let app = build_api_router(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let base = format!("http://127.0.0.1:{}", port);
        let c = reqwest::Client::new();

        let st0: serde_json::Value = c
            .get(format!("{}/sites/{}/git/status", base, site.id))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(st0["git_available"], true);
        assert_eq!(st0["initialized"], false);

        let init_res: serde_json::Value = c
            .post(format!("{}/sites/{}/git/init", base, site.id))
            .json(&serde_json::json!({
                "branch": "main",
                "gitignore_preset": "php",
                "initial_commit": true,
                "commit_message": "Admin initial commit"
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(init_res["ok"], true);
        assert_eq!(init_res["status"]["initialized"], true);
        assert_eq!(init_res["status"]["branch"], "main");
        assert_eq!(init_res["status"]["has_gitignore"], true);

        let bad_url_resp = c
            .post(format!("{}/sites/{}/git/connect", base, site.id))
            .json(&serde_json::json!({ "repo_url": "file:///invalid/scheme" }))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_url_resp.status(), StatusCode::BAD_REQUEST);

        srv.abort();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_site_thumbnail_cache_and_keep_files_delete() {
        let temp_dir = std::env::temp_dir().join(format!(
            "dockpanel_thumb_keep_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let config_dir = temp_dir.join("cfg");
        let sites_dir = temp_dir.join("sites");
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::create_dir_all(&sites_dir).unwrap();

        let state = Arc::new(AppState::new_with_dirs(config_dir.clone(), sites_dir));
        let site = state
            .create_site_with_options("thumbcache.local", Some("php"), None, None, None, None)
            .unwrap();
        let site_dir = state.site_dir(&site);
        std::fs::write(site_dir.join("marker.txt"), "keep me").unwrap();

        let app = build_api_router(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let base = format!("http://127.0.0.1:{}", port);
        let c = reqwest::Client::new();

        // First fetch builds the locally-generated fallback SVG with strict sandbox CSP & nosniff
        let r1 = c
            .get(format!("{}/sites/thumbnail?domain=thumbcache.local", base))
            .send()
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::OK);
        assert_eq!(
            r1.headers().get("content-security-policy").and_then(|v| v.to_str().ok()),
            Some("default-src 'none'; sandbox")
        );
        assert_eq!(
            r1.headers().get("x-content-type-options").and_then(|v| v.to_str().ok()),
            Some("nosniff")
        );
        let body1 = r1.text().await.unwrap();
        assert!(body1.contains("thumbcache.local"));

        // Cached raster thumbnails (e.g. image/png) are served from disk cache; cached SVGs are rejected
        let bin_path = config_dir.join("thumbnails").join("thumbcache.local.bin");
        let ct_path = config_dir.join("thumbnails").join("thumbcache.local.ct");
        std::fs::write(&bin_path, b"<svg onload=alert(1)>POISON</svg>").unwrap();
        std::fs::write(&ct_path, "image/svg+xml").unwrap();
        let r_svg_rejected = c
            .get(format!("{}/sites/thumbnail?domain=thumbcache.local", base))
            .send()
            .await
            .unwrap();
        assert_ne!(r_svg_rejected.text().await.unwrap(), "<svg onload=alert(1)>POISON</svg>");

        let fake_png = b"\x89PNG\r\n\x1a\nCACHED_PNG_BYTES";
        std::fs::write(&bin_path, fake_png).unwrap();
        std::fs::write(&ct_path, "image/png").unwrap();

        let r2 = c
            .get(format!("{}/sites/thumbnail?domain=thumbcache.local", base))
            .send()
            .await
            .unwrap();
        assert_eq!(r2.headers().get("content-type").and_then(|v| v.to_str().ok()), Some("image/png"));
        assert_eq!(r2.bytes().await.unwrap().as_ref(), fake_png);

        // Manual refresh=1 bypasses cached PNG and returns fresh fallback preview
        let r3 = c
            .get(format!("{}/sites/thumbnail?domain=thumbcache.local&refresh=1", base))
            .send()
            .await
            .unwrap();
        assert_eq!(r3.status(), StatusCode::OK);
        let body3 = r3.text().await.unwrap();
        assert!(body3.contains("thumbcache.local"));

        // Deleting site with keep_files=true removes registration & thumb cache, keeps folder & marker.txt
        let del: serde_json::Value = c
            .delete(format!("{}/sites/{}?keep_files=true", base, site.id))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(del["success"], true);
        assert_eq!(del["kept_files"], true);
        assert!(site_dir.join("marker.txt").is_file());
        assert!(!bin_path.exists());

        srv.abort();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_system_services_status_and_startup_readiness() {
        let temp_dir = std::env::temp_dir().join(format!(
            "dockpanel_svc_status_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let config_dir = temp_dir.join("cfg");
        let sites_dir = temp_dir.join("sites");
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::create_dir_all(&sites_dir).unwrap();

        let state = Arc::new(AppState::new_with_dirs(config_dir, sites_dir));
        let app = build_api_router(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let base = format!("http://127.0.0.1:{}", port);
        let c = reqwest::Client::new();

        // Simulate startup in progress -> should report initializing=true, ready=false
        state.set_startup_phase(Some("starting"), None, Some("starting"), Some("ready"));
        let res1: serde_json::Value = c
            .get(format!("{}/system/services-status", base))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(res1["initializing"], true);
        assert_eq!(res1["ready"], false);
        let services1 = res1["services"].as_array().unwrap();
        assert!(services1.iter().any(|s| s["id"] == "php" && s["status"] == "starting"));
        assert!(services1.iter().any(|s| s["id"] == "http_router" && s["status"] == "ready"));
        assert!(services1.iter().any(|s| s["id"] == "mail_catcher"));

        // Finish startup phase -> ready=true, initializing=false
        state.set_startup_phase(Some("ready"), None, Some("ready"), Some("ready"));
        let res2: serde_json::Value = c
            .get(format!("{}/system/services-status", base))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(res2["initializing"], false);
        assert_eq!(res2["ready"], true);

        srv.abort();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_open_folder_does_not_emit_notification_event() {
        let temp_dir = std::env::temp_dir().join(format!(
            "dockpanel_open_folder_{}",
            uuid::Uuid::new_v4()
        ));
        let state = Arc::new(AppState::new_with_dirs(temp_dir.join("cfg"), temp_dir.join("sites")));
        let app = build_api_router(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let base = format!("http://127.0.0.1:{}", port);

        let res = reqwest::Client::new()
            .post(format!("{}/desktop/open-folder", base))
            .json(&serde_json::json!({ "domain": "quiet.local" }))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert!(state.notifications.lock().unwrap().is_empty());
        assert!(state.activity_log.lock().unwrap().is_empty());

        srv.abort();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_site_response_includes_non_empty_updated_at() {
        let temp_dir = std::env::temp_dir().join(format!(
            "dockpanel_updated_at_{}",
            uuid::Uuid::new_v4()
        ));
        let state = Arc::new(AppState::new_with_dirs(temp_dir.join("cfg"), temp_dir.join("sites")));
        let site = state.create_site("dated.local", Some("8.3")).unwrap();
        let app = build_api_router(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let base = format!("http://127.0.0.1:{}", port);

        let got: serde_json::Value = reqwest::Client::new()
            .get(format!("{}/sites/{}", base, site.id))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let updated_at = got["updated_at"].as_str().unwrap_or("");
        assert!(!updated_at.is_empty(), "site JSON should expose non-empty updated_at");
        assert_eq!(updated_at, got["created_at"].as_str().unwrap_or(""));

        let _ = state.stop_site(&site.id);
        srv.abort();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_agent_runtime_and_shims_sync_endpoints() {
        let temp_dir = std::env::temp_dir().join(format!(
            "dockpanel_agent_exp_{}",
            uuid::Uuid::new_v4()
        ));
        let state = Arc::new(AppState::new_with_dirs(temp_dir.join("cfg"), temp_dir.join("sites")));
        let site = state.create_site("agentwp.local", Some("8.3")).unwrap();
        let app = build_api_router(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        state.set_api_port(Some(port));
        let srv = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let base = format!("http://127.0.0.1:{}", port);
        let c = reqwest::Client::new();

        let sync_res: serde_json::Value = c
            .post(format!("{}/agent/shims/sync", base))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(sync_res["ok"], true);
        let m_path = sync_res["manifest_path"].as_str().unwrap();
        assert!(std::path::Path::new(m_path).is_file());
        assert_eq!(sync_res["manifest"]["api_port"], port);
        assert_eq!(sync_res["manifest"]["path_exposed"], true);
        assert_eq!(sync_res["manifest"]["sites"][0]["domain"], "agentwp.local");
        assert_eq!(sync_res["mcp_config"]["mcpServers"]["dockpanel"]["args"][0], "mcp");

        // Toggling expose_cli_in_path off via PUT /settings updates runtime.json immediately
        let put_res = c
            .put(format!("{}/settings", base))
            .json(&serde_json::json!({ "expose_cli_in_path": "false" }))
            .send()
            .await
            .unwrap();
        assert_eq!(put_res.status(), StatusCode::OK);

        let rt_res: serde_json::Value = c
            .get(format!("{}/agent/runtime", base))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(rt_res["manifest"]["path_exposed"], false);

        let _ = state.stop_site(&site.id);
        srv.abort();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_storage_summary_clear_cache_and_sites_dir_relocates_db() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_stor_test_{}", uuid::Uuid::new_v4()));
        let config_dir = temp_dir.join("config");
        let sites_a = temp_dir.join("sites_a");
        let sites_b = temp_dir.join("sites_b");
        std::fs::create_dir_all(&sites_a).unwrap();
        std::fs::create_dir_all(&sites_b).unwrap();

        let state = Arc::new(AppState::new_with_dirs(config_dir.clone(), sites_a.clone()));
        // Populate DB files inside sites_a/.dockpanel-db
        let mdb_a = state.get_mariadb_data_dir();
        std::fs::create_dir_all(mdb_a.join("mysql")).unwrap();
        std::fs::write(mdb_a.join("mysql").join("user.frm"), b"grant-row").unwrap();
        let sqlite_a = state.get_databases_dir();
        std::fs::create_dir_all(&sqlite_a).unwrap();
        std::fs::write(sqlite_a.join("app.sqlite"), b"sqlite-bytes").unwrap();

        // Populate download cache
        let dl_cache = config_dir.join("cache");
        std::fs::create_dir_all(&dl_cache).unwrap();
        std::fs::write(dl_cache.join("wordpress-latest.zip"), vec![b'a'; 2048]).unwrap();

        let app = build_api_router(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let base = format!("http://127.0.0.1:{}", port);
        let c = reqwest::Client::new();

        // 1. Check storage summary
        let sum: serde_json::Value = c
            .get(format!("{}/desktop/storage-summary", base))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(sum["mariadb_bytes"].as_u64().unwrap() > 0);
        assert!(sum["sqlite_bytes"].as_u64().unwrap() > 0);
        assert!(sum["caches"]["download_cache"]["bytes"].as_u64().unwrap() >= 2048);

        // 2. Clear download cache
        let clr: serde_json::Value = c
            .post(format!("{}/desktop/clear-cache", base))
            .json(&serde_json::json!({ "categories": ["download_cache"] }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(clr["ok"], true);
        assert!(clr["cleared_bytes"].as_u64().unwrap() >= 2048);
        assert!(!dl_cache.join("wordpress-latest.zip").exists());

        // 3. Updating default_sites_dir relocates .dockpanel-db into sites_b
        let upd = c
            .put(format!("{}/settings", base))
            .json(&serde_json::json!({ "default_sites_dir": sites_b.to_string_lossy().to_string() }))
            .send()
            .await
            .unwrap();
        assert_eq!(upd.status(), StatusCode::OK);
        assert!(sites_b.join(".dockpanel-db").join("mariadb-data").join("mysql").join("user.frm").is_file());
        assert!(sites_b.join(".dockpanel-db").join("databases").join("app.sqlite").is_file());
        assert!(!sites_a.join(".dockpanel-db").exists());

        // 4. Discover folders must ignore .dockpanel-db
        let disc: serde_json::Value = c
            .get(format!("{}/desktop/discover-folders", base))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let folders = disc["folders"].as_array().unwrap();
        assert!(!folders.iter().any(|f| f["name"].as_str() == Some(".dockpanel-db")));

        srv.abort();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_milestone3_duplicate_409_file_upload_and_db_site_link() {
        use base64::Engine as _;

        let temp_dir = std::env::temp_dir().join(format!("dockpanel_m3_api_{}", uuid::Uuid::new_v4()));
        let state = Arc::new(AppState::new_with_dirs(temp_dir.join("config"), temp_dir.join("sites")));
        let app = build_api_router(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let base = format!("http://127.0.0.1:{}", port);
        let c = reqwest::Client::new();

        // 1. Create a site, then verify duplicate domain returns 409 Conflict
        let r1 = c
            .post(format!("{}/sites", base))
            .json(&serde_json::json!({ "domain": "m3site.test", "runtime": "static" }))
            .send()
            .await
            .unwrap();
        assert!(r1.status().is_success(), "expected 2xx, got {}", r1.status());
        let created: serde_json::Value = r1.json().await.unwrap();
        let site_id = created["id"].as_str().unwrap().to_string();

        let r_dup = c
            .post(format!("{}/sites", base))
            .json(&serde_json::json!({ "domain": "m3site.test", "runtime": "static" }))
            .send()
            .await
            .unwrap();
        assert_eq!(r_dup.status(), StatusCode::CONFLICT);

        // 2. Upload file via POST /sites/{id}/files/upload and reject traversal filename
        let payload_b64 = base64::engine::general_purpose::STANDARD.encode(b"hello milestone 3");
        let up_ok = c
            .post(format!("{}/sites/{}/files/upload", base, site_id))
            .json(&serde_json::json!({
                "path": "assets",
                "filename": "hello.txt",
                "content": payload_b64,
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(up_ok.status(), StatusCode::OK);
        let site_row = state.get_site(&site_id).unwrap();
        let uploaded_path = state.site_dir(&site_row).join("assets").join("hello.txt");
        assert_eq!(std::fs::read_to_string(&uploaded_path).unwrap(), "hello milestone 3");

        let up_bad = c
            .post(format!("{}/sites/{}/files/upload", base, site_id))
            .json(&serde_json::json!({
                "path": ".",
                "filename": "../escape.txt",
                "content": payload_b64,
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(up_bad.status(), StatusCode::BAD_REQUEST);

        // 3. Create SQLite DB with site_id -> persisted in GET /databases, reset-password returns 400
        let db_res = c
            .post(format!("{}/databases", base))
            .json(&serde_json::json!({
                "name": "m3linked",
                "engine": "sqlite",
                "site_id": site_id,
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(db_res.status(), StatusCode::CREATED);
        let db_json: serde_json::Value = db_res.json().await.unwrap();
        let db_id = db_json["id"].as_str().unwrap().to_string();
        assert_eq!(db_json["site_id"].as_str(), Some(site_id.as_str()));

        let dbs: Vec<serde_json::Value> = c
            .get(format!("{}/databases", base))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let found = dbs.iter().find(|d| d["id"].as_str() == Some(db_id.as_str())).unwrap();
        assert_eq!(found["site_id"].as_str(), Some(site_id.as_str()));

        let pw_res = c
            .post(format!("{}/databases/{}/reset-password", base, db_id))
            .send()
            .await
            .unwrap();
        assert_eq!(pw_res.status(), StatusCode::BAD_REQUEST);

        srv.abort();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_milestone4_wp_parity_routes_and_uploads_php_blocking() {
        let temp_dir = std::env::temp_dir().join(format!("dockpanel_m4_api_{}", uuid::Uuid::new_v4()));
        let state = Arc::new(AppState::new_with_dirs(temp_dir.join("config"), temp_dir.join("sites")));
        let site = state.create_site("m4wp.test", Some("8.3")).unwrap();
        let site_dir = state.site_dir(&site);

        wordpress::install_site_wordpress(
            &site_dir,
            "m4wp.test",
            &wordpress::InstallWpRequest {
                admin_user: Some("admin".to_string()),
                admin_pass: Some("StrongPass123!".to_string()),
                admin_email: Some("admin@m4wp.test".to_string()),
                title: Some("M4 Parity".to_string()),
                url: Some("http://m4wp.test".to_string()),
                db_engine: Some("sqlite".to_string()),
                db_port: None,
                php_version: Some("8.3".to_string()),
            },
        )
        .unwrap();

        let app = build_api_router(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let base = format!("http://127.0.0.1:{}", port);
        let c = reqwest::Client::new();

        // 1. POST /wordpress/scan-all scans installed WordPress sites
        let scan_all: serde_json::Value = c
            .post(format!("{}/wordpress/scan-all", base))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(scan_all["scanned"], 1);

        // 2. POST /sites/{id}/wordpress/sso-login returns signed login_url
        let sso: serde_json::Value = c
            .post(format!("{}/sites/{}/wordpress/sso-login", base, site.id))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(sso["ok"], true);
        assert!(sso["login_url"].as_str().unwrap().contains("?dp_sso="));

        // 3. GET & DELETE /sites/{id}/wordpress/debug-log
        std::fs::write(site_dir.join("wp-content/debug.log"), "PHP Notice: m4 test\n").unwrap();
        let dbg: serde_json::Value = c
            .get(format!("{}/sites/{}/wordpress/debug-log?lines=50", base, site.id))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(dbg["exists"], true);
        assert!(dbg["content"].as_str().unwrap().contains("m4 test"));
        let dbg_del = c
            .delete(format!("{}/sites/{}/wordpress/debug-log", base, site.id))
            .send()
            .await
            .unwrap();
        assert_eq!(dbg_del.status(), StatusCode::OK);

        // 4. POST /sites/{id}/wordpress/change-db-password rejects SQLite with 400
        let ch_pw = c
            .post(format!("{}/sites/{}/wordpress/change-db-password", base, site.id))
            .json(&serde_json::json!({ "new_password": "ValidPassword1234" }))
            .send()
            .await
            .unwrap();
        assert_eq!(ch_pw.status(), StatusCode::BAD_REQUEST);

        // 5. Hardening block-php-uploads makes the Desktop site router return 403 on /wp-content/uploads/*.php
        let harden = c
            .post(format!("{}/sites/{}/wordpress/harden", base, site.id))
            .json(&serde_json::json!({ "fixes": ["block-php-uploads"] }))
            .send()
            .await
            .unwrap();
        assert_eq!(harden.status(), StatusCode::OK);

        let uploads_dir = site_dir.join("wp-content/uploads");
        std::fs::create_dir_all(&uploads_dir).unwrap();
        std::fs::write(uploads_dir.join("shell.php"), "<?php echo 'owned'; ?>").unwrap();

        let r_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let r_port = r_listener.local_addr().unwrap().port();
        drop(r_listener);
        let (r_srv, r_rx) = router::start_site_router_checked(state.clone(), r_port);
        assert!(r_rx.await.unwrap());

        let blocked = c
            .get(format!("http://127.0.0.1:{}/wp-content/uploads/shell.php", r_port))
            .header("Host", "m4wp.test")
            .send()
            .await
            .unwrap();
        assert_eq!(blocked.status(), StatusCode::FORBIDDEN);

        r_srv.abort();
        srv.abort();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_client_logs_endpoint_writes_unified_rotating_log() {
        let temp_dir = std::env::temp_dir().join(format!(
            "dockpanel_client_logs_{}",
            uuid::Uuid::new_v4()
        ));
        let config_dir = temp_dir.join("config");
        let sites_dir = temp_dir.join("sites");
        let state = Arc::new(AppState::new_with_dirs(config_dir.clone(), sites_dir));
        let app = build_api_router(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let base = format!("http://127.0.0.1:{}", port);
        let c = reqwest::Client::new();

        let resp = c
            .post(format!("{}/client-logs", base))
            .json(&serde_json::json!({
                "level": "error",
                "correlation_id": "cid-test-999",
                "message": "Unhandled modal crash",
                "route": "/sites",
                "stack": "Error: boom\n    at Sites.tsx:42"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        let log_path = logging::desktop_log_path(&config_dir);
        let content = std::fs::read_to_string(&log_path).expect("desktop.log written");
        assert!(content.contains("[ERROR] [frontend] [cid=cid-test-999] route=/sites Unhandled modal crash"));

        let sizes: serde_json::Value = c
            .get(format!("{}/logs/sizes", base))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(sizes["logrotate"], serde_json::json!(false));

        srv.abort();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}

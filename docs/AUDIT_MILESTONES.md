# Re-dockpanel Cloud & Desktop — Audit & High-Impact Milestone Roadmap

> **Baseline Version:** `v2.260.10`  
> **Scope:** Both **Cloud** (`panel/backend`, `panel/agent`, `panel/frontend`, `website/`, `docker-compose.yml`) and **Desktop** (`desktop/dockpanel-app`, `desktop/host-helper`, `desktop/dockpanel-runtime`, `desktop/dockpanel-cli`) across Security, Usability & UI/UX, Reactiveness, Duplicate Code, Duplicate Logging, Performance, Website Management, and WordPress Manager.

---

## Execution Decisions & Principles
- **Sequential Milestone Delivery:** Execute and verify one milestone at a time starting with Milestone 1.
- **Native Rust Desktop DB Drivers (Milestone 5):** Replace per-query `php.exe` spawns in `databases.rs` / `mariadb.rs` with native Rust drivers (`rusqlite` + `sqlx`/`mysql_async`) for `<1ms` SQL Studio queries and zero temp-file churn.
- **AI-Agent-First `dockpanel-cli` & Documentation:** Keep `dockpanel-cli` (and its MCP server/tool surface) powerful, structured, and feature-rich for AI coding agents, backed by comprehensive, unambiguous documentation (command reference, JSON schemas, exit codes, environment contracts, and troubleshooting recipes) so agents never have to guess.

---

## Milestone 1: Critical Security & Isolation Hardening (Cloud + Desktop + Infra)
**Status:** Completed

### Cloud Backend (`panel/backend/src/`)
- [x] `routes/auth.rs`: Enforce `ConnectInfo<SocketAddr>` loopback check on `desktop_bootstrap` (remove spoofable `X-Real-IP`/`X-Forwarded-For` trust) + constant-time `DESKTOP_BOOTSTRAP_SECRET` guard.
- [x] `auth.rs`: Delegate `ServerScope::from_request_parts` to `AuthUser::from_request_parts` (fixing revocation/suspension/CSRF bypass and `dp_` API key support with `X-Server-Id`).
- [x] `routes/wordpress.rs`: Verify destination `dst_domain` ownership & server match in `copy_data` (fixes P0 cross-tenant site & DB overwrite); fix `secrets_vaults` → `secret_vaults` table typo.
- [x] `routes/docker_apps.rs`: Stop persisting plaintext Basic Auth passwords into `system_logs`.
- [x] `services/live_sync.rs`: Enforce HTTPS-only, SSRF-guarded client with `redirect::Policy::none()`, and strict UUID validation on `remote_site_id`.
- [x] `routes/sites.rs`, `routes/deploy.rs`, `routes/git_deploys.rs`: Reject `image/svg+xml` in thumbnail responses (raster allowlist + `CSP: default-src 'none'; sandbox` + `nosniff` + 2 MB cap), move cache out of `/tmp`, remove `danger_accept_invalid_certs(true)` on external/unpinned probes, block SSRF redirects.
- [x] `routes/terminal.rs`: Raise public terminal share ID entropy from 48-bit to ≥128-bit.

### Cloud Agent (`panel/agent/src/`)
- [x] `routes/wordpress.rs` & `services/wordpress.rs`: Add `--` separator & reject leading `-` in `search_replace_route`; block URL/zip installs and `--export*` flags in `run_cli`; replace predictable `/tmp/wp_copy_{domain}.sql` with `0600` private temp file; pin & SHA-256 verify `wp-cli.phar`; drop privileges to `www-data` for tenant `wp`/`php` execution; harden `pass_protect` (in-process SHA-512-crypt `$6$`, strict user regex, `0640` group-readable) & `takeover_cron` (drop `curl -k`, abort on `crontab -l` error).
- [x] `services/git_build.rs`, `services/ssrf_guard.rs`, `services/docker_apps.rs`: Add `cap_drop: ["ALL"]`, `no-new-privileges:true`, `pids_limit: 256` to git-deploy containers; pass `-c http.followRedirects=false -c protocol.file.allow=never --` to `git`; block `0.0.0.0/8`, `198.18.0.0/15`, multicast, `240.0.0.0/4` in `ssrf_guard`; guard registry digest fetches.
- [x] `services/command_filter.rs` & `backend/routes/mod.rs`: Check `\x`/`\0` before stripping backslashes and collapse whitespace runs in `normalize_for_blocklist`.
- [x] `services/cms.rs`: Strip `\r`, `\n`, `\0` in Laravel/CodeIgniter `.env` quoting helpers.

### Desktop (`desktop/`)
- [x] `dockpanel-app/src/router.rs`: Return `403 Forbidden` for dotfiles/sensitive files (`.env`, `.git`, `.ht.sqlite`, `.htaccess`, `.sql`, `.bak`); upgrade site Basic Auth to salted hash + constant-time verify; harden `proxy_websocket_upgrade` (GET-only, strip `Transfer-Encoding` & CRLF).
- [x] `dockpanel-app/src/main.rs`, `state.rs`, `frameworks.rs`, `files.rs`, `backups.rs`: Eliminate PowerShell Unicode smart-quote injection by passing values via `$env:` variables; validate `php_version` strictly; eliminate `cmd.exe /c` in `open_vscode` and validate/restrict `spawn_node_worker` commands; harden `custom_root` validation; restrict `approve_db_scan_dir` to OS-picked folders or owned site roots; sanitize `Content-Disposition` filename; fix stored SVG XSS & SSRF in `site_thumbnail_handler`; gate `.with_devtools(cfg!(debug_assertions))` and check IPC/token origin.
- [x] `dockpanel-app/src/live_sync.rs`: Enforce HTTPS-only (except loopback).
- [x] `host-helper/src/hosts_manager.rs`: Restrict managed domains to local development TLDs (`.test`, `.local`, `.localhost`, `.internal`, `.lan`, `.home.arpa`).
- [x] `dockpanel-runtime/src/lib.rs` & `dockpanel-cli/src/main.rs`: Redact `mariadb.password` in MCP/env output, harden `.cmd` shims, URL-encode/validate `site_id` + pass Desktop Bearer token in `dockpanel-cli`.

### Frontend, Website & Docker Infra
- [x] `LiveSyncModal.tsx` & `AuthContext.tsx`: Stop persisting plaintext Cloud PAT in `localStorage`; `await` logout request inside `try/finally`.
- [x] `website/client/nginx.conf`, `website/server/src/index.ts`, `docker-compose.yml`, `panel/docker-compose.yml`, Dockerfiles: Add CSP + `server_tokens off;`, restrict CORS + add rate limiting + body limits + error handler + graceful shutdown, isolate `db` on `internal: true` networks, add `cap_drop: [ALL]` + `no-new-privileges:true`, fail-closed `:?` env guards, non-root containers.

---

## Milestone 2: Critical Frontend Breakages, Layout Unification & Reactiveness
**Status:** Completed

- [x] Promote `useLayoutState()` into a single `LayoutStateProvider` inside `LayoutShell` (fixes broken mobile sidebar in `CommandLayout` and cuts layout SSE/polling by 50%).
- [x] Fix `GlassLayout.tsx:51` auth guard (`!user.email`); delete dead `NexusLayout.tsx` (313 lines).
- [x] Bring `AtlasLayout` & `GlassLayout` to parity (`useBranding()`, `!isDesktopApp()` server selector gating, `end={item.to === "/"}`, click-to-pin/keyboard rail expand, remove duplicate UUID breadcrumbs, remove hardcoded `"Up to date"`).
- [x] Keep a single persistent `<Outlet key={activeServerId ?? "local"} />` so layout switches preserve form/editor/terminal state, and replace `window.location.href = "/"` server switching with SPA `navigate("/")`.
- [x] Fix all 17 Rules-of-Hooks early-return `<Navigate>` violations via `<RequireRole>` route wrapper; add per-route `PageErrorBoundary` distinct from `ChunkErrorBoundary`.
- [x] Un-hide the 5 Desktop panels accidentally wrapped in `{!desktop && ...}` in `SiteDetail.tsx:2225-3479` (Redirects, Password Protection, Domain Aliases, Live Site/PHP Logs, Traffic Stats).
- [x] Fix `SiteDetail.tsx` 3s log-wiping flicker, `Updates.tsx` leaked EventSource, `ConfirmDialog.tsx` focus-jump & light-theme `text-white`, `Dashboard.tsx` stale error recovery, `Alerts.tsx` `ApiError` extraction, `Files.tsx` unsaved-edits guard, download links `withDesktopToken`, and adopt `AbortController` + `useVisibilityInterval` (`document.hidden` pausing).

---

## Milestone 3: Website Management Reliability & Cloud/Desktop Parity
**Status:** Completed

- [x] **Cloud CMS & Frameworks:** Wire `version: Option<String>` into `agent/routes/cms.rs` & `services/cms.rs`; clear pre-created `public/index.html` before `composer create-project`; set `DB_CONNECTION=mysql` for Laravel; use site's selected PHP binary; fix Drupal `public -> web` symlink; normalize `domain` everywhere in `sites::create`; move DB readiness probe to agent; pass `effective_proxy_port` into auto-SSL; sync auto-created WP cron to crontab.
- [x] **Cloud Nginx, PHP-FPM & SSL:** Pass `max_upload_mb` into `write_php_pool_config`; fix RHEL `reload_php_fpm` & error propagation; clean orphaned FPM pools on PHP switch/runtime switch/delete; run `php{version} -m` in `GET /php/extensions/{version}`; fix `add_alias`/`remove_alias` & persist aliases/redirects/auth across vhost rebuilds; fix `rename_site` FPM pool rename & rollback; fix `enable_ssl_for_site` rollback, NAT `www.` SAN check, and per-token ACME cleanup; copy full preset/limits to Cloud staging & allocate unique `proxy_port`/`redis_db` on Cloud clones.
- [x] **Desktop Site Lifecycle, SSL & LiveSync:** Return `409 Conflict` on duplicate domain; extend `effective_php_doc_root` to Drupal `web/` & Magento `pub/`; support MariaDB auto-DB creation & `https://` `APP_URL` in Laravel/CodeIgniter; add timeout to `run_php_tool`; fix `ssl/renew` (`force_regenerate = true`), fresh-install `mkcert` CA trust ordering, wildcard SNI & startup alias certs; preserve `runtime` in `clone_site_with_options`; fix `LiveSyncModal` explicit remote site picker (remove `.first()` fallback), Push exclusions, temp-dir Pull staging, streaming archives, and SQLite Push support.
- [x] **Site Sub-Modules Parity:** Add `<Breadcrumbs>` + `<SiteSubNav isWordPress={...} />` across `Files`, `Backups`, `Crons`, `Deploy`; fix `Files.tsx` Desktop paths & missing routes; fix `Crons.tsx` `> /dev/null 2>&1` vs `command_filter.rs`; add MariaDB dumps to Desktop `backups.rs` & fix Cloud Custom schedule; link site domains in `Databases.tsx` & wire Desktop `site_id` + `reset-password`; hide WP admin inputs for non-WP frameworks in `Sites.tsx`.

---

## Milestone 4: WordPress Manager Overhaul (Cloud + Desktop)
**Status:** Completed

- [x] Fix `WordPressToolkit.tsx` broken API contracts (`name` vs `slug`, `update === "available"` vs `update_available`, Cloud `SecurityCheck[]` vs `{ checks }`, Search & Replace output/error display, `bulk_update("all")` 422, `isDesktopApp()` Visit URLs & actions, wire `handleScan`/`scanResults` UI, load Maintenance Mode state).
- [x] Fix `WordPress.tsx` broken/placebo controls: delete hardcoded fake substring vulnerability flags and wire real `vuln-scan`; fix inverted Hotlink toggle, `yoast-seo` → `wordpress-seo`, `mitigate_vulns` fix ID (`disable-file-editing`), `Change DB Password` (`ALTER USER` + hide on SQLite), Desktop `file_editing` polarity, broken WP-CLI pills, and `ProvisionLog` error toast handling.
- [x] Unify WordPress-in-Sites UX: redirect `/sites/:id/wordpress` → `/sites/:id?tab=wordpress`, update all 5 stale links, auto-detect WP on disk (not only `php_preset === "wordpress"`), and surface Security Audit, Optimize DB, Search & Replace, and live `wp-content/debug.log` viewer inside `WordPressPanel`.
- [x] Desktop & Cloud WP Reliability: pin `site.php_version` across all Desktop WP helpers; propagate real install errors (remove fake 6.7.1 fallback); generate 8 distinct CSPRNG salts; fix SQLite `LIKE '\_transient\_%' ESCAPE '\'` & `wp-content/db.php` on `.sqlite` import; read real `$table_prefix`; query wordpress.org API for updates & activate on Install; unify tokenized `wp-config.php` parser; replace stale 2023 CVE table & `.htaccess` checks with real feed + Nginx/router rules; fix Smart Update (`update-safe`) to snapshot files+DB and verify HTTP 200; add 1-click signed-token WP-Admin SSO & live WordPress.org search/rollback.

---

## Milestone 5: Full-Stack Performance Optimization + AI-Agent `dockpanel-cli` & Docs
**Status:** Completed

- [x] **Desktop Rust Performance:** Stream static files & downloads with `tokio::fs::File` + `ReaderStream` + `ETag`/`304`/`Range`; cache `desktop_settings.json`, `site_security`, and installed PHP binaries in memory; async buffered access logger; clone-before-write `save_data()` + debounced background `sync_agent_exposure()` skipping unchanged shims; release locks before `stop_mariadb`/`stop_domain_workers`; replace PowerShell ZIP with native `zip` crate; replace `netstat`/`tasklist` with `GetExtendedTcpTable` & `reg.exe` with `RegQueryValueExW`; wrap sync handlers in `spawn_blocking`; prune `php_installs` & deleted-site maps; replace 150ms SSE polling with `watch`/`broadcast`.
- [x] **Desktop Native Rust DB Engine:** Replace per-query `php.exe` spawns in `databases.rs`, `mariadb.rs`, and `wordpress.rs` with native Rust drivers (`rusqlite` + `sqlx`/`mysql_async`) for `<1ms` SQL queries, batched table/schema sizing, and zero temp `.php` disk churn.
- [x] **AI-Agent-First `dockpanel-cli`, `SKILL.md` & Documentation:** Keep and expand `dockpanel-cli` + MCP tools with structured JSON output, rich site/DB/WP/framework/log/doctor subcommands, deterministic exit codes, `dockpanel-cli skill` & `dockpanel-cli schema --json`, a concise Agent Skills `skills/dockpanel-cli/SKILL.md` (auto-discoverable + synced to Desktop agent exposure), and deep schema docs (`docs/AI_AGENT_CLI.md`) with drift tests so AI agents never have to guess.
- [x] **Cloud Backend & Agent Performance:** Stream `AgentClient::request_bytes_inner` & cap `RemoteAgentClient` responses + fix O(N²) NDJSON slicing; replace base64-in-JSON uploads with streaming multipart; share pooled `reqwest::Client` with timeouts across all 26+ sites; move `terminal.rs` `waitpid` & asciicast writes, `sites.rs` thumbnails, `nginx.rs` `remove_dir_all` off Tokio workers; eliminate N+1 DB & sequential agent loops (`all_wp_sites`, `bulk_update`, `traffic_accounting_scheduler`, `public_status_page`, `metrics_overview`, `dashboard::intelligence/timeline`, `metrics_collector`); tune `PgPool` & add `LIMIT` caps.
- [x] **Frontend Performance:** Lazy-load `Dashboard`/`Login`/`Setup` + `Monitoring` 5 tabs + `vite.config.ts` `manualChunks`; tier `Dashboard.tsx` polling & remove duplicate `/dashboard/docker`; replace `NotificationCard` 100ms timer with CSS animation; short-circuit `SiteFavicon` for `.local`/`.test`; memoize context providers & decompose monolith pages (`Settings`, `SiteDetail`, `Apps`, `Databases`, `WordPress`, `Sites`) into lazy tab subcomponents.

---

## Milestone 6: Duplicate Code Elimination & Architectural Consolidation
**Status:** Completed

- [x] Collapse `panel/agent/src/templates/nginx/{http,https,proxy}.conf` into `vhost.conf` + Tera partials (`_zones`, `_bot_protection` with domain-suffixed `$bad_bot_{{ domain_slug }}`, `_security_headers` preserving HSTS/CSP on asset locations, `_runtime_*`) + shared `/etc/nginx/conf.d/dockpanel-maps.conf`; fix Symfony dotfile deny & proxy WAF/gzip drift.
- [x] Deduplicate Desktop 70-line PHP installer script (`main.rs` → `frameworks.rs`), share `hosts_manager` core via `dockpanel-runtime`, unify 8 domain validators & `safe_cmd` via shared crate/modules, reuse `files::resolve_safe_path` in Desktop `router.rs`, add `ApiError`/`json_err` helpers (eliminating 475 inline JSON error tuples), and extract `AppState::format_site_url` + unified status HTML renderer.
- [x] Consolidate Frontend formatters (10 byte, 6 date, 3 uptime, 2 `safeHttpUrl`) into `utils/format.ts`; add `types/site.ts`, `hooks/useCopyToClipboard.ts`, `hooks/useDesktopPorts.ts`, `utils/password.ts` (CSPRNG), `services/wordpressApi.ts` + `<WpExtensionTable />`; replace inline WP install form in `WordPress.tsx` with `<InstallWordPressModal />`.

---

## Milestone 7: Unified Logging & Observability Pipeline (Cloud + Desktop + Frontend)
**Status:** Completed

- [x] **Frontend:** Single singleton `/api/notifications/stream` inside `NotificationContext.tsx`; unify `utils/logger.ts` to forward production Desktop errors to IPC with correlation IDs.
- [x] **Desktop Rust:** Create `desktop/dockpanel-app/src/logging.rs` consolidating all 9 sinks under `<config_dir>/logs/` (fixing CWD panic writes), universal size-rotating log writer (`rename .log → .log.1`), unified `[RFC3339-UTC] [LEVEL] [component]` format, replace all 7 `eprintln!`s, remove dead global `php_errors.log`, unify `known_log_files` + `cleanup.rs` registry.
- [x] **Cloud Backend:** Unify `activity::log_activity` + `security_hardening::audit_log` behind `services/audit.rs` (`audit::record`, deleting 103 duplicate pairs + adding retention for `/var/lib/dockpanel/audit/audit-*.log`); move `backup_storage` 1,440/day metrics out of `system_logs`; clarify `Logs.tsx` "Activity" vs "Security Audit" tabs.

---

## Milestone 8: UI/UX Polish, Responsiveness & WCAG Accessibility
**Status:** In Progress

- [x] Fix `index.css:2` Google Fonts `@import` order (move to `index.html` or local `@fontsource`), define missing `dark-850`/`animate-fade-in`/`animate-scale-in` tokens, replace overbroad `[class*="w-2"]` / `[class*="bg-dark-950"]` / `input !important` selectors with CSS custom properties, and fix light-theme (`arctic`/`clean`) contrast across `ConfirmDialog`, `PublicStatusPage`, `Settings`, `Databases`, and banners/modals.
- [ ] Create shared accessible `<Modal>` (portal, `role="dialog"`, `aria-modal`, Escape, backdrop click, focus trap, focus restore, responsive `max-h-[90vh]`) and WAI-ARIA `<Tabs>` (`tablist`/`tab`/`aria-selected`, Arrow keys, `?tab=` sync) and migrate 30+ custom modals & 6 tab bars.
- [ ] Make `Files.tsx` & `Databases.tsx` split views responsive (`flex-col lg:flex-row`), wrap 20+ overflowing `<table>`s in `overflow-x-auto`, fix `SiteDetail` `grid-cols-1 sm:grid-cols-3`, fix sticky `.page-header` collisions on mobile, associate 250+ `<label htmlFor>`s, add `aria-label`s to icon-only buttons/checkboxes & `role="switch"` + ≥24px hit targets to toggles, add keyboard nav to `Files.tsx` tree + Escape hatch for editor Tab trap, fix `CommandPalette.tsx` scroll indexing, standardize feedback on `NotificationContext`, and add empty search state in `Sites.tsx`.

# Re-dockpanel Public-Readiness Polish & Feature Completion — Design

**Date:** 2026-12-17  
**Baseline:** `v2.271.0` (`327958d8`)  
**Scope size:** Full project (4 independent, sequential tracks across Desktop, Cloud API/Agent, and Frontend)  
**Status:** Ready for user approval

---

## 1. Intent & Why

Today, only the repository author uses Re-dockpanel. The goal is to release it **free to the general public** in the future. Before external users install or deploy it, the product must be **trustworthy, honest, and visually consistent** across both Desktop (Windows) and Cloud (Linux):

- No silent data loss or destructive updaters (e.g., wiping a working PHP runtime when a download fails).
- No misleading UI or broken buttons (404 actions, "Fix All" raising a score without updating live Nginx/PHP-FPM configs, hidden schedules the user cannot disable, "Coming Soon" cards, or `501` dead routes).
- No broken themes, clipped info popovers, misaligned form controls, or accidental layout jumps.

Because there are no external production users yet, we can cleanly remove unfinished stubs, tighten schemas, and refine defaults without legacy migration baggage.

---

## 2. Decisions vs. Calls

### User-decided
1. **Audience & goal:** Solo user today, free public release later.
2. **Equal parity:** Polish **both Desktop and Cloud together** with equal weight — including Dovecot 2.4+ quotas, SFTP pruning, RPM security-update counts, and all Cloud pages.
3. **Heavy external stubs:** **Hide/remove all 4 cleanly** (PostgreSQL PITR `501`, AWS Route53 "Coming Soon", Plesk/HestiaCP stub parsers, App Migrations stub) rather than shipping broken or unverified implementations.
4. **Desktop portable Redis upstream:** **Switch downloads to `redis-windows/redis-windows`** (standalone `msys2` ZIP, no `.NET` service wrapper, downloaded on demand at runtime — never bundled in the installer), giving users modern Redis 7/8 with real one-click updates.

### Assistant's calls *(user said "pick as you deem fit" — explicitly flagged for verification)*
1. **Execution approach:** **Approach 1 (Fix-in-Place Across 4 Sequential Tracks: A → B → C → D)** rather than refactoring the 7 monolithic frontend pages (~23,000 lines total) or rewriting `index.css` first.
2. **Track ordering:** **A (Correctness & Parity) → B (Cloud Infrastructure & Stub Removal) → C (Design System, Themes & Layout) → D (Ergonomics, Safety & Explainability)** — eliminating destructive/404 trust-breakers before visual sweeps.
3. **Desktop Mail Catcher attachment storage:** Persist decoded/base64 attachment data inside `EmailAttachment` (capped at **1 MB per attachment** and **5 MB per message**, counted inside the existing `MAX_INBOX_TOTAL_BYTES = 25 MB` eviction budget) with a dedicated download route, rather than parsing truncated 512 KB `raw` MIME blobs or lifting the 25 MB inbox cap.
4. **MariaDB Desktop upgrade behavior:** Keep `mariadb` `updatable: !mdb_installed` (install-only, no automated in-place major/minor upgrade while data directory exists) to avoid risking user databases, and display `"Installed (manual upgrade)"` instead of claiming it is auto-updatable.
5. **Backend-driven `auto_fixable` on `settings-score`:** Each check emitted by `GET /sites/{id}/settings-score` includes `auto_fixable: bool`. On Cloud, `raise_memory` and `raise_upload` are `auto_fixable: true` while `provision_ssl` is `auto_fixable: false` (requires DNS/HTTP-01 propagation). On Desktop, `provision_ssl` remains `auto_fixable: true` (local `mkcert` cert, matching existing `fix_all` behavior in `desktop/dockpanel-app/src/routes/sites.rs:2401-2470`). Both `SiteHealthGaugeCard` and the secondary CTA in `SiteDetail.tsx` (`~1023`) gate **Fix All Settings** strictly on `checks.filter(c => !c.passed && c.auto_fixable).length > 0`.
6. **Desktop scheduled backups stay on global destination/retention:** Rather than adding per-site S3/retention overrides to `LocalSite` and `backup_scheduler.rs`, Desktop `Backups.tsx` renders a Desktop-specific schedule card exposing only `Off` / `Daily` / `Weekly` (matching `state.rs:4436-4446`), displays `last_run` plus read-only global `retention_count` and S3 auto-upload status (linking to `Settings → General`), and adds a per-row **Upload to S3** button.
7. **Dovecot 2.4+ quotas (self-healing drop-in):** Following `mail.rs`'s established `sync_config` pattern (`99-dockpanel-sni.conf`, `ensure_sender_login_enforcement`), write an idempotent `/etc/dovecot/conf.d/99-dockpanel-quota.conf` drop-in during `sync_config` (and include it in the fresh-install template), validated with `doveconf -n` *before* keeping it (rolling back the drop-in and logging a warning if `doveconf -n` rejects it, so existing servers can never break reload). Emit `userdb_quota_storage_size=<N>M` on Dovecot 2.4+ when `quota_mb > 0`, `userdb_quota_rule=*:storage=<N>M` on Dovecot 2.3 when `quota_mb > 0`, and **omit** the quota field when `quota_mb == 0` on both versions (unlimited).
8. **Cloud WordPress autoupdate keeps root `crontab`:** Instead of replacing the existing daily root `crontab` entry (`panel/agent/src/services/wordpress.rs:1143`) with `wp-config.php` + `mu-plugin` (which would break low-traffic / `DISABLE_WP_CRON` sites or conflict with the existing cron), rewrite the managed cron command itself to run only the enabled steps (`wp core update --minor` vs `wp core update`, conditional `wp plugin update --all`, conditional `wp theme update --all`, joined with `; ` so one failure doesn't skip the rest), preserving the exact line-anchored trailing marker `# wp-auto-update-{domain}` (`nginx.rs:586` cleanup stays intact). Response/request payload adds `core: "disabled" | "minor" | "all"`, `plugins: bool`, `themes: bool`, plus backwards-compatible `enabled: bool` (`core != "disabled" || plugins || themes`). Legacy callers sending `{ enabled: false }` disable all three; `{ enabled: true }` (without granular keys) sets `{ core: "minor", plugins: true, themes: true }`. Separate modal checkbox state from `WpExtensionTable`'s per-extension auto-update toggle state.
9. **Stub-removal boundary (PITR, App Migrations vs. WHMCS, DB tables):** Delete `GET/PUT/POST /api/databases/{id}/pitr*` (including `GET/PUT` intent-flag routes, which have zero callers and never enable WAL archiving). Keep the working `/api/whmcs/{config,webhook,services}` routes and `"WHMCS"` tab intact; delete **only** the 3 stuck `/api/migrations/apps*` routes/handlers (`whmcs.rs:455+`) and the `"App Migrations"` tab (`Integrations.tsx`). Leave `db_pitr_config` and `app_migrations` DB tables untouched (no destructive `DROP TABLE` migration).
10. **Sites create flow:** Extract/wrap the ~695-line inline create form in `Sites.tsx` into a `Modal.tsx`-based dialog (`CreateSiteModal.tsx`) triggered by **Add Site** so the site table stays above the fold, keeping the underlying provisioning payload unchanged.
11. **Linux verification on Windows host:** Do not silently install a Rust toolchain inside WSL `Ubuntu`. Audit `panel/agent` and Linux-only backend changes thoroughly, add pure Rust unit tests for every new parser/formatter, and leave final `cargo test --manifest-path panel/agent/Cargo.toml` for the user's Linux server (or WSL if they opt in).
12. **Monolith & Rust dead-code cleanup boundary:** Do *not* decompose the 7 large frontend pages (~2,000–3,850 lines) into dozens of files. Only extract `CreateSiteModal` and migrate `Apps.tsx`'s 11 hand-rolled modals onto `Modal.tsx`. Remove the clearly unused `setTransferFor` modal & stray Desktop 404 polls; defer the 9 `#![allow(unused_imports)]` attributes and broad Rust dead-code audit to a separate maintenance pass.

---

## 3. Goals, Non-Goals & Anti-Goals

### Goals
- Every visible button, link, tab, and modal on Desktop and Cloud performs its advertised action cleanly — no 404s, no silent no-ops, no dead stubs.
- Updating Desktop PHP, Redis, or `cloudflared` cannot destroy a working installation or fail silently on locked files.
- All themes (including `clean` and `arctic` light themes) meet legible contrast, align `<select>` controls consistently, and never clip `MetricInfoTip` popovers.
- Every site sub-page (`Overview`, `WordPress`, `Files`, `Backups`, `Deploy`, `Crons`) shares one accurate, consistent `SiteWorkspaceShell` (correct Desktop port/HTTPS, detected WordPress tab, single `<h1>`).
- Desktop stops polling Cloud-only endpoints and shows honest, accurate local status (real backup freshness, real onboarding steps, real Node.js process state).
- Cloud mail and backup primitives (`Dovecot 2.4+` quotas, `sync_config` reload errors, empty `sni_maps` cleanup, SFTP pruning, RPM security counts) are complete and covered by unit tests.
- Core safety & accessibility gaps are closed (confirmed **Clear Inbox**, keyboard-reachable Delete & logout, no nested `<main>`, no raw `confirm()`/`prompt()`, `Apps.tsx` modals using `Modal.tsx`).

### Non-Goals
- Implementing PostgreSQL PITR / WAL archiving, AWS Route53 DNS, Plesk/HestiaCP backup migration parsers, or WHMCS App Migrations.
- Splitting the 7 giant frontend pages into modular multi-file trees (beyond extracting the `Sites` create modal cleanly).
- Replacing `panel/frontend`'s Vitest + `react-dom/server` test harness with Playwright/browser E2E tests (we will add targeted unit/SSR tests matching existing conventions).
- Automated in-place MariaDB minor/major upgrades on Desktop.
- macOS/Linux Desktop implementation or `platform/unix.rs` keychain integration (Desktop target remains Windows; `platform/unix.rs` `plain:` secret encoding is out of scope for this release).
- Full semantic CSS token rewrite across all 50+ frontend files (only missing tokens, broken overrides, light-theme contrast fixes, and targeted border/radius harmonization).

### Anti-Goals *(what counts as failure even if tests pass)*
- Leaving any "Coming Soon", `501`, or 0%-stuck stub visible in the UI.
- Breaking existing `v2.271.0` `mail_inbox.json` or `sites` configs (all new fields must use `#[serde(default)]` and stay backwards-compatible).
- Introducing new polling loops on Desktop or breaking the 25 MB Mail Catcher storage cap.
- Breaking Cloud API response shapes expected by existing frontend pages or `dockpanel-cli` (only additive fields except where a dead stub route is explicitly removed).

---

## 4. Constraints

- **Host environment:** Windows 11/10 with Rust MSVC toolchain, Node/npm, Vitest 5.1.1 (`react-dom/server`, no `@testing-library/react`), and Inno Setup 6.
- **Linux-only crates/tests:** `panel/agent` cannot compile natively on Windows (`tikv-jemalloc-sys` invokes Unix `sh`). `panel/backend` compiles cleanly with `cargo check --lib` and runs `cargo test --lib` (496/497 pass; `services::panel_snapshot::tests::sha256_of_known_content_is_stable` expects Unix `sha256sum`). WSL `Ubuntu` exists on the machine without `cargo`/`gcc` installed.
- **Desktop binary & storage budget:** Keep `desktop/` size-optimized and `mail_inbox.json` bounded by `MAX_INBOX_MESSAGES = 200`, `MAX_INBOX_TOTAL_BYTES = 25 MB`, and `MAX_STORED_RAW_BYTES = 512 KB`.
- **Single-process Windows file locks:** Running `php-cgi.exe` / `php.exe`, `redis-server.exe`, and `cloudflared.exe` lock their executables on Windows; updaters must stop active workers/daemons/tunnels before swapping files and restart what was running afterward.
- **Repo conventions:** Keep commits small and focused per logical milestone; never commit `desktop/installer/DockPanel-Desktop-Setup.exe.sha256` or `panel/frontend/tsconfig.tsbuildinfo`; target `-R Juni4567/Re-dockpanel` for any GitHub release commands.

---

## 5. Approaches Considered

| Approach | Summary | Trade-offs |
| --- | --- | --- |
| **1. Fix-in-Place Across 4 Sequential Tracks *(Selected — assistant's call)*** | Keep existing page architecture; ship targeted fixes in 4 independent passes: **A → B → C → D** (extracting only `CreateSiteModal` and migrating `Apps.tsx` modals to `Modal.tsx`). | 7 large frontend files stay large; *wins* dramatically lower regression risk, surgical diffs, and fixes destructive bugs first. |
| **2. Modular Refactor + Polish Together** | Same 4 tracks plus decomposing all 7 monolithic pages (~23k lines) into sub-components and removing all unused Rust route/import suppressions. | Cleaner for outside contributors; *loses* ~2× churn and higher risk of state regressions without browser E2E tests. |
| **3. Design System Reset First, Then Features** | Rewrite `index.css` around strict semantic tokens and shared `Card`/`FormField`/`PageHeader` primitives first, then sweep all pages once. | Most uniform CSS across all 4 themes; *loses* delays fixing real data-loss/404 bugs until a ~50-file styling sweep lands. |

---

## 6. Detailed Design by Track

### Track A — Correctness & Feature Parity (Desktop + Cloud)

1. **Desktop Scheduled Backups & S3/R2 Upload UI**
   - `desktop/dockpanel-app/src/routes/backups.rs`: Enrich `GET /sites/{id}/backup-schedule` response with `s3_configured: bool` and `s3_auto_upload: bool` (alongside existing `schedule`, `enabled`, `retention_count`, `last_run`, `last_status`). Unify or keep `PUT /sites/{id}/backups/schedule` delegated to `site_backup_schedule_put_handler` (and check `dockpanel-cli` before removing the duplicate alias).
   - `panel/frontend/src/pages/Backups.tsx`: Remove the `!desktop` gate blocking schedule loading and render a **Desktop-specific Scheduled Backups** card exposing only `Off` / `Daily` / `Weekly` (matching `state.rs:4436-4446` — no unsupported `*/12` or `Custom` cron options), displaying `last_run` plus a read-only summary of global `retention_count` and S3 auto-upload status with a link to `/settings?tab=general` (no silent-ignored per-site destination/retention inputs). Keep the Cloud schedule card unchanged for `!desktop`. On each Desktop backup row, add an **Upload to S3** button (calling `POST /sites/{id}/backups/{bid}/upload-s3`) with in-flight spinner and clear feedback linking to `/settings?tab=general` when S3 is not configured.

2. **Desktop Node.js App Lifecycle Card**
   - `desktop/dockpanel-app/src/routes/mod.rs` & `routes/sites.rs`: Mount `POST /sites/{id}/app/action` accepting `{ "action": "start" | "stop" | "restart" }` (reusing existing Node/site worker start/stop/restart helpers and updating `site.status` / `site.enabled` appropriately).
   - Enrich `GET /sites/{id}/app/status` response to include `active_state` (`"active"` | `"inactive"`), `sub_state` (`"running"` | `"stopped"` | `"exited"`), `pid` (`Option<u32>`), and `exit_code` (`Option<i32>`) alongside existing fields (`active`, `status`, `port`, `worker_ports`, `worker_count`, `runtime`, `app_command`) so both Desktop and Cloud schemas work seamlessly.
   - Verify `SiteDetail.tsx` Start/Stop/Restart buttons and status badge react cleanly on Desktop Node sites.

3. **Cloud `settings-score/fix` Live Apply & Fix All Accuracy**
   - `panel/backend/src/routes/sites.rs`: In `settings_score_fix`, after updating `php_memory_mb` / `max_upload_mb` in Postgres (or ideally invoking the same helper/agent call used by `update_limits` *before* committing the final DB success / returning `agent_error` if the agent fails to reload Nginx/PHP-FPM), push the updated limits to the site's agent so live Nginx `client_max_body_size` and PHP-FPM `php_admin_value[memory_limit]` match the reported score. If the agent call fails, do not report `ok: true` with an inflated score — revert or update DB only after agent success.
   - `panel/backend/src/routes/sites.rs` & `desktop/dockpanel-app/src/routes/sites.rs`: Emit an explicit `auto_fixable: bool` on every check returned by `GET /sites/{id}/settings-score` (Cloud: `true` for `raise_memory`/`raise_upload`, `false` for `provision_ssl`; Desktop: `true` for all checks handled by `fix_all`, including local `mkcert` `provision_ssl`).
   - `panel/frontend/src/components/SiteHealthGaugeCard.tsx` & `panel/frontend/src/pages/SiteDetail.tsx` (`~1023`): Drive the **Fix All Settings** button count and enabled/visible state strictly from `checks.filter(c => !c.passed && c.auto_fixable).length > 0` so **Fix All** never appears as a no-op on Cloud when only SSL is failing (while inline **Provision SSL** CTA remains intact and Desktop keeps 1-click local SSL in Fix All).

4. **Safe Desktop PHP, Redis & `cloudflared` Updaters + Cache Freshness**
   - `desktop/dockpanel-app/src/component_updates.rs`:
     - **Atomic PHP update:** Instead of calling `remove_dir_all(&dir)` before downloading, install into a sibling staging path `php{clean}.staging` (or rename `php{clean}` → `php{clean}.bak` first, run `ensure_php_version_installed`, and on any error restore `php{clean}.bak` → `php{clean}` and delete the failed staging dir). Restore `php.ini` from `php{clean}.bak/php.ini`, restart active workers, and delete `php{clean}.bak` only after the new runtime succeeds and `php.exe -v` exits 0.
     - **Dynamic PHP allowlist:** Replace `ALLOWED_VERSIONS = &["7.4".."8.6"]` in `desktop/dockpanel-app/src/frameworks.rs` with strict `is_valid_php_minor_version` regex/shape validation (`major.minor`, `major >= 7 && major <= 99`, `minor <= 99`, e.g., `8.7`, `9.0`) matching Cloud Agent's dynamic guard.
     - **Real Redis updater (`redis-windows/redis-windows`, standalone `msys2` ZIP):** In `desktop/dockpanel-app/src/redis_service.rs`, expose `install_or_update_redis(state, force: bool)` using the GitHub Releases API for `redis-windows/redis-windows` (matching the version check in `component_updates.rs`). Select the standalone `msys2` `.zip` asset (case-insensitive filter: contains `msys2`, ends with `.zip`, excludes `service` / `cygwin` / `sha256` / `with-service`; add a pure unit test `select_redis_windows_asset`). Never bundle Redis in the installer; download on demand into `canonical_download_cache_dir()`, extract into a sibling staging folder (flattening a single top-level directory if present so `redis-server.exe` and its companion `msys-2.0.dll` / runtime DLLs sit directly inside `~/DockPanel/bin/redis`), verify `redis-server.exe` exists and `redis-server.exe --version` succeeds, stop any running Desktop-managed Redis process, swap via `redis.bak` (restoring on any failure), delete the ZIP and `redis.bak`, and restart Redis if it was running. Keep `tporadowski/redis` `v5.0.14.1` only as a last-resort fallback on initial install if the GitHub API is unreachable. If `find_redis_binary()` resolves outside `redis_base_dir()` (e.g., `C:\Program Files\Memurai\...` or `PATH`), mark `updatable: false` in `component_updates.rs` with a note explaining it is externally managed.
     - **Locked `cloudflared.exe`:** Before replacing `cloudflared.exe`, record and stop all active Quick Tunnels (via `tunnels` module), swap via `download_replace`, and restart any previously running tunnels (or inform the user clearly if any tunnel failed to stop).
     - **Cache freshness & non-blocking probes:** Cache only *upstream* release metadata for 24h; always compute local `installed`, `installed_version`, and `update_available` live on each request (using `tokio::task::spawn_blocking` for `--version` / `-v` `std::process::Command` probes). Also invalidate/update after `update_component` succeeds.
     - **MariaDB label:** Keep `updatable: !mdb_installed` and surface a clear status label (`"Installed (manual upgrade)"`) in `ComponentsUpdatePanel.tsx` when installed.
   - `desktop/dockpanel-app/src/routes/sites.rs`: Include `grade` in `POST /sites/{id}/settings-score/fix` response payload (matching `GET /sites/{id}/settings-score`).

5. **WordPress Panel Desktop 404s & Cloud Granular Autoupdate**
   - `panel/frontend/src/pages/WordPress.tsx`:
     - Hide **Copy Data** and **Autoupdate settings** on Desktop (`!desktop`), and wire **Clone** on Desktop to open `CloneSiteModal` directly (or navigate to `/sites/${id}?tab=overview&action=clone` instead of the `!desktop`-gated `#staging-section`).
     - On Cloud, use dedicated modal state (`modalAutoUpdateCore`, `modalAutoUpdatePlugins`, `modalAutoUpdateThemes`) separate from `WpExtensionTable`'s per-extension toggle state, fetched on modal open from `GET /api/sites/{id}/wordpress/auto-update`.
   - `panel/backend/src/routes/wordpress.rs` & `panel/agent/src/routes/wordpress.rs` & `panel/agent/src/services/wordpress.rs`:
     - Extend `GET` / `POST` autoupdate payload to `{ core: "disabled" | "minor" | "all", plugins: bool, themes: bool, enabled: bool }` (where `enabled = core != "disabled" || plugins || themes`). Legacy callers sending only `{ enabled: false }` disable all three; `{ enabled: true }` without granular keys sets `{ core: "minor", plugins: true, themes: true }`.
     - Rewrite the existing managed daily root `crontab` line (`0 3 * * * ...` in `services/wordpress.rs:1143`) using fail-closed `read_crontab`/`write_crontab` and preserving the exact line-anchored trailing marker `# wp-auto-update-{domain}` (so `nginx.rs:586` deletion cleanup and `DISABLE_WP_CRON` compatibility remain intact). Include only the enabled commands (`wp core update --minor` or `wp core update`, `wp plugin update --all`, `wp theme update --all`) joined with `; `; remove the line when all three are disabled. Parse those exact tokens back in `get_auto_update_policy(domain)`. Add pure unit tests for cron line rendering & parsing.

6. **Honest Desktop Dashboard Status, `SiteWorkspaceShell` Parity, `Crons` Guard & Mail Catcher Rail**
   - `desktop/dockpanel-app/src/routes/mod.rs`:
     - Compute real `stale_backups` in `GET /dashboard/intelligence` (sites with no backup in the last 7 days, or `0` if there are 0 sites) and real `{ has_schedule, has_backup }` in `GET /backup-setup-status` using `backups::list_site_backups_for` and site `backup_schedule`.
     - Replace hardcoded `health_score: 100` / `grade: "A+"` / fake `ssl_countdowns.days_left: 90` with actual site counts/average or `0` where unavailable; replace fake `/servers` specs (`8` cores / `16384` MB / `512` GB) with real `sysinfo` values already available to Desktop.
   - `panel/frontend/src/pages/{Backups,Crons,Deploy,Files}.tsx` & `SiteWorkspaceShell.tsx` & `SiteDetail.tsx`:
     - Pass `activePort` and `sslPort` (fetched via `useDesktopPorts()` hook, already in `panel/frontend/src/hooks/useDesktopPorts.ts`) into `SiteWorkspaceShell` on all 4 sub-pages, or read `useDesktopPorts()` directly inside `SiteWorkspaceShell` when props are omitted so **Visit Site** always uses the right scheme/port.
     - Determine `isWordPress` using `site?.php_preset === "wordpress" || wpDetected` consistently across all 4 sub-pages and `SiteDevToolsStrip.tsx` (check via `GET /sites/{id}/wordpress/info` or cached site flag `is_wordpress` — verify what `GET /sites/{id}` returns on Desktop/Cloud and include `is_wordpress` if absent).
   - `panel/frontend/src/pages/Crons.tsx`: When `isDesktopApp()` is true, render `SiteLocalCronPanel` inside `SiteWorkspaceShell` (reusing the existing local cron inspector) or redirect cleanly to `/sites/${id}?tab=config`, instead of showing Cloud-only create/edit/delete controls that 404/405.
   - `panel/frontend/src/components/DesktopMailCatcher.tsx` & `desktop/dockpanel-app/src/mail_catcher.rs` & `routes/mod.rs`:
     - Keep `allFolders` (or return `folders: [{ domain, total, unread }]` from `GET /desktop/mail/messages` computed over the *unfiltered* inbox) so clicking a site folder or searching never hides other site folders.
     - Do not overwrite global `status.unread_count` from the filtered slice in `openMessage` — decrement `prev.unread_count` by `1` only when the opened message was previously unread.
     - Add `#[serde(default, skip_serializing_if = "Option::is_none")] pub data_base64: Option<String>` and `pub downloadable: bool` on `EmailAttachment` (omitted from list summaries; capped at 1 MB per attachment / 5 MB per message, included in `estimated_email_storage_bytes` under the existing 25 MB cap). Expose `GET /desktop/mail/messages/{id}/attachments/{idx}` returning decoded bytes with `Content-Type: application/octet-stream` (or sanitized safe MIME + `X-Content-Type-Options: nosniff`) and `Content-Disposition: attachment; filename="<sanitized>"`. Render clickable download chips in `DesktopMailCatcher` (or a muted badge with `"Not stored (>1 MB)"` tooltip when absent).

---

### Track B — Cloud Infrastructure Completion & Honest Stub Removal

1. **Dovecot 2.4+ & 2.3 Quotas (`panel/agent/src/routes/mail.rs`)**
   - Emit `userdb_quota_storage_size={}M` on Dovecot 2.4+ and `userdb_quota_rule=*:storage={}M` on Dovecot 2.3 only when `a.quota_mb > 0`; omit the quota field when `a.quota_mb == 0` (unlimited — fixes existing 2.3 bug that wrote `0M`).
   - Add an idempotent `sync_dovecot_quota_conf(v24)` step called in `sync_config` (and fresh-install) that writes `/etc/dovecot/conf.d/99-dockpanel-quota.conf` (enabling the `quota` plugin + `count` backend in the appropriate 2.3/2.4 syntax). Run `doveconf -n` immediately after writing; if it fails, remove/restore the previous drop-in and log a warning so an existing server can never break `systemctl reload dovecot`.
2. **Mail Sync Reload Error Reporting & Empty SNI Cleanup (`panel/agent/src/routes/mail.rs`)**
   - In `sync_config`, collect reload failures for `postfix` and `dovecot` (and `postmap` failures). If any reload fails, return `500` (or `200` with `ok: false, warnings: [...]` — assistant's call: return `500` from `/mail/sync` with exact service stderr so the explicit **Re-Sync Mail Config** button displays the failure immediately, while keeping background best-effort `sync_mail_config` callers in `panel/backend` warning cleanly as documented).
   - In `sync_mail_tls_sni`, when `sni_entries` is empty, write an empty `/etc/postfix/sni_maps` (or run `postconf -X tls_server_sni_maps` and remove stale map) so Postfix does not keep referencing deleted domain certs; detect `postmap` table type (`hash:` vs `lmdb:` fallback on newer distros where BerkeleyDB is absent).
3. **SFTP Backup Pruning (`panel/agent/src/services/remote_backup.rs` & `routes/remote_backup.rs`)**
   - Add `list_sftp` and `delete_sftp` reusing existing `run_sftp`, `sftp_opts`, `sftp_quote`, `TempFileGuard`, and `SSHPASS_MISSING` helpers (`sftp -b -` batch mode with `ls -1` and `rm <quoted>`).
   - Wire `dtype == "sftp"` in `routes/remote_backup.rs::prune` to filter entries matching `{domain}-`, sort descending by timestamp/name (matching S3's exact rule), keep `keep_count` newest, delete older entries, and return `{ pruned, deleted, failed }`. Add pure unit tests for `parse_sftp_ls_output` and `select_files_to_prune`.
4. **RPM Security-Update Counts (`panel/agent/src/routes/updates.rs`)**
   - Replace hardcoded `0` with `dnf`/`yum updateinfo list --security --available -q` (or `check-update --security -q` fallback), parsing unique package lines via a pure helper `parse_rpm_security_update_count(stdout)` covered by unit tests (returning `0` cleanly only if the command returns no matches).
5. **Cleanly Remove / Hide the 4 Unfinished Stubs + Dead UI**
   - **PostgreSQL PITR:** Remove `GET/PUT /api/databases/{id}/pitr` and `POST /api/databases/{id}/pitr/restore` routes from `panel/backend/src/routes/mod.rs` and their handlers from `panel/backend/src/routes/databases.rs` (zero callers; `GET/PUT` only saved an intent flag without enabling WAL archiving). Leave the `db_pitr_config` table intact (no destructive `DROP TABLE` migration).
   - **AWS Route53:** Remove the disabled `"AWS Route53 — Coming Soon"` card from `panel/frontend/src/pages/Dns.tsx`.
   - **Plesk / HestiaCP migration stubs:** Remove `"plesk"` and `"hestiacp"` options and copy from `panel/frontend/src/pages/Migration.tsx`, restrict `source` validation in `panel/backend/src/routes/migration.rs` to `["auto", "cpanel"]` with a clear message, and remove the stub dispatch/branches in `panel/agent/src/services/migration.rs` (keeping `cpanel` intact; check any backend tests referencing `plesk`/`hestiacp` and update accordingly).
   - **App Migrations stub (keep working WHMCS):** Keep `/api/whmcs/{config,webhook,services}` routes and the `"WHMCS"` tab in `Integrations.tsx` untouched. Remove **only** the 3 stuck `/api/migrations/apps*` routes/handlers (`whmcs.rs:455+`) and the `"App Migrations"` tab (`MigrationsContent`) in `panel/frontend/src/pages/Integrations.tsx`. Leave the `app_migrations` table intact.
   - **Dead UI & stray Desktop polls:** Remove unreachable `setTransferFor` modal and unnecessary admin `/users` mount fetch from `panel/frontend/src/pages/Sites.tsx`. Guard `GET /security/canary-status` and `GET /settings/panel-domain` in `Settings.tsx` behind `!desktop`. Guard `/alerts/summary`, `/incidents/summary`, and `/auth/2fa/status` polls in `LayoutStateContext.tsx` behind `!desktop`, and hide/redirect the Desktop-irrelevant `/monitoring?tab=alerts` links in `CommandLayout.tsx` and `AtlasLayout.tsx` (also evaluate hiding `/notifications` and `/account` in `navItems.ts` on Desktop — assistant's call: keep `/notifications` only if Desktop notification center uses it; hide `/account` on Desktop since there is no multi-user login/2FA).

---

### Track C — Design System, Themes & Layout Consistency

1. **Missing `@theme` Tokens & Light-Theme Contrast (`panel/frontend/src/index.css`)**
   - Define `--color-warn-300`, `--color-dark-750`, `--color-danger-950`, and `--color-accent-950` in `@theme` (matching the existing harmonized palette & all theme overrides).
   - Fix `clean` light theme (`index.css`):
     - Exclude form controls (`input`, `select`, `textarea`) from `[class*="border-dark-"] { border-color: #e2e8f0 !important }` so they retain `--dp-input-border: #64748b` (≥ 3:1 WCAG 1.4.11 contrast).
     - Stop flattening selected/active buttons with blanket `button[class*="border-dark-"] { background: #fff !important }` (scope to non-active buttons or exclude `aria-pressed="true"`, `aria-selected="true"`, and tinted `bg-rust-*`/`bg-accent-*` classes).
     - Stop rounding `border-b`-only dividers/tab bars to `var(--radius-lg)`.
     - Fix the 5 dead double-escaped selectors (`\\/` / `\\[` at lines ~546, 859, 863, 869, 874).
   - Fix hardcoded dark-only colors that break `arctic`/`clean` (`text-white` on `bg-blue-500/5` in `Settings.tsx:951,953`, and `text-rust-200`/`text-accent-200` on light themes in `DesktopMailCatcher.tsx`, `Sites.tsx`, `DirectoryDbSelector.tsx`, plus high-visibility `text-emerald-300`/`text-amber-300`/`text-red-300` in light-theme CSS overrides so they darken cleanly for readability).
2. **Unlayered `<select>` & Missing Scrollbar Utilities (`panel/frontend/src/index.css`)**
   - Move `select`, `select:focus`, `input::placeholder`, and `textarea::placeholder` (`index.css:1251-1273`) inside `@layer base { ... }` so Tailwind v4 utility classes (`py-1.5`, `text-xs`, `rounded-r-lg`) win cleanly on all 113 `<select>` elements.
   - Define `.scrollbar-none` and `.no-scrollbar` utilities (`scrollbar-width: none; -ms-overflow-style: none;` + `::-webkit-scrollbar { display: none; }`).
3. **Portalled `MetricInfoTip` with Vertical Auto-Flip (`panel/frontend/src/components/FieldHelp.tsx`)**
   - Render the open `MetricInfoTip` popover via `createPortal(..., document.body)` using `position: fixed` coordinates computed from `getBoundingClientRect()` (with safe SSR guard `typeof document !== "undefined"`).
   - Flip horizontally when near the right viewport edge *and* vertically (above the trigger) when near the bottom viewport edge; reposition or close on scroll/resize. This eliminates clipping across all 6 `overflow-hidden` cards (`ComponentsUpdatePanel`, `SiteHealthGaugeCard`, `Settings`, `SiteDetail`) without stripping `overflow-hidden` from rounded containers.
4. **Shell, Header & Layout Glitches**
   - `Dashboard.tsx`: Move `.page-header` outside the `p-4 sm:p-6 lg:p-8` wrapper so the sticky header sits flush with viewport edges like `Sites`/`Mail`/`Databases`/`Settings`/`Security`/`Dns`.
   - `WordPress.tsx` & `SiteWorkspaceShell` sub-pages:
     - When `WordPress.tsx` renders standalone (`!embedded`), wrap it in `SiteWorkspaceShell` (matching `Files`/`Backups`/`Deploy`/`Crons`).
     - When `embedded` inside `SiteDetail`, remove the duplicated `SiteThumbnail`, second `<h1>`, and second **Visit Site** link (and convert the `<div onClick>` into an accessible `<button type="button">`).
     - Demote inner `<h1>` headings inside `Files.tsx`, `Backups.tsx`, `Deploy.tsx`, and `Crons.tsx` to `<h2>` so each page has strictly one `<h1>` (`SiteWorkspaceShell`). Also fix `Files.tsx`'s Desktop fallback path from `/var/www/${domain}` to the site's actual `root_path` (or `"Site root"`).
   - `GlassLayout.tsx`: Switch the hover-expanding desktop sidebar (`md:w-16` → `md:w-56`) from `md:relative` to `md:fixed` with a static `md:pl-16` spacer on `<main>` so hovering the rail overlays cleanly instead of shifting page content 160px. Hide/dot-compact monitoring count badges while collapsed so icons never clip.
   - `AtlasLayout.tsx`: Ensure the horizontal topbar `<nav>` uses the now-defined `.scrollbar-none` utility (and clean overflow padding/fade) so no scrollbar appears inside the 56px bar.
   - `ServiceReadinessBanner.tsx`: When collapsed/healthy, render as a compact unobtrusive overlay/inline chip integrated with the header (or `sticky`/floating corner chip) instead of reserving an empty ~34px full-width blank strip above `.page-header`.
   - **Header & loading-state consistency:** Standardize `Logs.tsx`, `System.tsx`, `WordPressToolkit.tsx`, and `DesktopMailCatcher.tsx` headers and loading skeletons (`Mail`, `Settings`, `Security`, `Dns`, `WordPressToolkit`) to share `.page-header` styling without flashing tiny mono headers. Normalize stray `border-dark-500/800` and `rounded-xl` cards inside the touched pages toward the repo's dominant `border-dark-600 rounded-lg` convention.

---

### Track D — Everyday Ergonomics, Safety & Explainability

1. **`DesktopMailCatcher` Safety, Accessibility & Responsive Sizing**
   - Wire **Clear Inbox** through `ConfirmDialog` (`tone="danger"`).
   - Make per-message **Delete** keyboard- and touch-reachable (`opacity-0 group-hover:opacity-100 group-focus-within:opacity-100 focus-visible:opacity-100` instead of `hidden group-hover:inline-flex`), and apply the same `focus-visible:opacity-100` fix to the sidebar logout button (`Sidebar.tsx:271`).
   - Replace the nested `<main>` (line ~648) with `<section aria-label="Email viewer">`.
   - Adjust the 3-pane breakpoints so narrow windows (~1024px–1279px beside the 256px sidebar) use a comfortable 2-pane layout (collapsible folder drawer/dropdown or `xl:grid-cols-12` for 3-pane) instead of crushing panes to 120px/240px/360px.
2. **Replace Native Browser Dialogs**
   - Replace `confirm()`/`window.confirm()` in `Alerts.tsx` and `WebhookGateway.tsx` with `ConfirmDialog`.
   - Replace `window.prompt()` clipboard fallbacks in `Mail.tsx` and `Prerequisite.tsx` with a small inline selectable copy box or shared `useCopyToClipboard` hook + toast feedback.
3. **`Sites` Create Flow & Desktop Onboarding Cleanup**
   - Extract/wrap the ~695-line inline site creation form in `Sites.tsx` into `CreateSiteModal.tsx` (using `Modal.tsx`) triggered by **Add Site**, keeping the sites table immediately visible above the fold.
   - Remove the duplicate Desktop `.test`/`.local` suffix `<select>` (keep the single suffix toggle), remove the duplicate **Scan Local Folders** button (keep one clear entry point), hide/guard the `"All sites"` bulk checkbox when the list is empty, and fix Desktop empty-state/runtime copy that mentions Python, PHP-FPM, or nginx.
   - Fix `Dashboard.tsx` Desktop onboarding card: update `"Manage local SQLite databases"` → MariaDB/local databases, link `"Manage PHP & Router settings"` to `/settings?tab=services` with an independent check (not duplicating `sites.total > 0`), link backups to `/backups` (or `/sites` with clear copy when no sites exist), use dynamic panel/brand name (`Re-DockPanel` / branding setting) instead of hardcoded `"Welcome to DockPanel"`, change `"set up your server"` → `"set up your local workspace"`, and replace sharp borders & `text-[8px]` step numbers with readable rounded cards.
4. **Live `CommandPalette` (`panel/frontend/src/components/CommandPalette.tsx`)**
   - Fetch cached/on-demand sites (`GET /sites`) and databases (`GET /databases`) when opened so users can jump straight to any site or database, plus key quick actions (e.g. **Add Site**, **Open Local Inbox**, **Components & Updates** on Desktop).
   - Make shortcut handling case-insensitive (`e.key.toLowerCase() === "k"`).
   - Detect macOS vs. Windows/Linux for the shortcut badge (`⌘K` vs. `Ctrl K`) via a tiny shared helper used by `CommandLayout`, `Sidebar`, `GlassLayout`, and `AtlasLayout`.
5. **`Apps.tsx` Modals, `Updates.tsx` Error State & `MetricInfoTip` Coverage**
   - Migrate `Apps.tsx`'s 11 hand-rolled `fixed inset-0` modals to the accessible `Modal.tsx` primitive (restoring focus trap, `Escape` stacking, and scroll lock).
   - Surface an error banner + **Retry** button in `Updates.tsx` when initial fetch fails instead of `.catch(() => {})`.
   - Add concise, accurate `MetricInfoTip` explanations on key metrics/controls in the 10 pages currently missing them: `WordPress`, `Databases`, `Security`, `Dns`, `Logs`, `Files`, `Backups`, `Deploy`, `Crons`, and `Updates`.

---

## 7. What's Left to the Builder

- Exact helper function names, internal module placement, and minor CSS spacing tweaks within the stated visual rules.
- Whether `CreateSiteModal` keeps a single scrollable form or a 2-step layout inside `Modal.tsx` (keep it fast and compact; avoid unnecessary wizard clicks for common static/WP/Laravel installs).
- Exact copy of the new `MetricInfoTip` bullets on the 10 pages, as long as each accurately describes what the underlying endpoint checks.
- Order of commits *inside* each track (keep commits small and scoped to one logical fix/feature).
- Removing duplicate `PUT /sites/{id}/backups/schedule` alias vs. keeping it delegated to the primary handler (check `dockpanel-cli` and `skills/dockpanel-cli/SKILL.md` first).

---

## 8. Verification Criteria

After each track (and once at completion before any release):
- **Frontend:** `npm --prefix panel/frontend test -- --run` (including new unit/SSR tests for portalled `MetricInfoTip`, `CommandPalette` case-insensitive search/actions, `DesktopMailCatcher` `ConfirmDialog` & attachment chips, `SiteHealthGaugeCard` Fix All excluding interactive-only SSL, and `SiteWorkspaceShell` port/WP defaults) + `npm --prefix panel/frontend run build` (`tsc -b && vite build`).
- **Desktop Rust:** `cargo test --workspace --manifest-path desktop/Cargo.toml` (including new unit tests for atomic PHP update rollback, dynamic `validate_php_version` accepting `8.7`/`9.0` & rejecting junk, Redis external-binary detection, Node `/app/action` + enriched `/app/status`, real `stale_backups` / `backup-setup-status`, `settings-score/fix` `grade`, and `mail_catcher` attachment size cap + download route).
- **Cloud Backend Rust:** `cargo check --lib --manifest-path panel/backend/Cargo.toml` + `cargo test --lib --manifest-path panel/backend/Cargo.toml` (expecting all tests to pass except the known pre-existing Linux-only `services::panel_snapshot::tests::sha256_of_known_content_is_stable` on Windows), including new unit tests for Cloud `settings-score/fix`, `migration` rejecting `plesk`/`hestiacp`, and WordPress autoupdate payload forwarding.
- **Cloud Agent Rust (Linux-only):** Pure Rust unit tests added for Dovecot 2.4+/2.3 userdb quota line (including `quota_mb == 0` omitted), `parse_sftp_ls_output` + prune selection, `parse_rpm_security_update_count`, WordPress cron-line autoupdate rendering/parsing, and empty `sni_maps` handling. Document explicitly in the completion report that `cargo test --manifest-path panel/agent/Cargo.toml` must be executed on Linux (or WSL once `cargo`/`gcc` are installed) prior to production Cloud deployment.

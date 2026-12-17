# Track A — Correctness & Feature Parity (Desktop + Cloud) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Eliminate every trust-breaking bug, 404 button, silent no-op, and destructive updater across Desktop and Cloud before the visual sweep.

**Architecture:** Fix in place across Desktop Rust (`desktop/dockpanel-app`), Cloud API (`panel/backend`), Cloud Agent (`panel/agent`), and Frontend (`panel/frontend/src`) in 6 independently testable, committable tasks. Every task preserves `v2.271.0` persisted state backwards-compatibility (`#[serde(default)]`) and follows TDD (failing test → minimal fix → green test → commit).

**Tech Stack:** Rust (Axum 0.8, Tokio, `serde_json`, `reqwest`/`rustls`, `sqlx`), React + TypeScript + Vite, Vitest 5.1.1 (`react-dom/server`, no `@testing-library/react`).

**Spec:** `docs/superpowers/specs/2026-12-17-public-readiness-polish-design.md` (§6 Track A)

## Global Constraints

- Preserve backwards-compatibility with existing `v2.271.0` `mail_inbox.json` and site records (`#[serde(default)]` on all added fields).
- Keep Desktop `mail_inbox.json` strictly bounded by `MAX_INBOX_MESSAGES = 200`, `MAX_INBOX_TOTAL_BYTES = 25 * 1024 * 1024`, and `MAX_STORED_RAW_BYTES = 512 * 1024`.
- Stop active Windows processes (`php*.exe`, `redis-server.exe`, `cloudflared.exe`) before swapping binaries and restart previously running ones afterward.
- `panel/agent` cannot compile natively on Windows (`tikv-jemalloc-sys` invokes Unix `sh`); add pure Rust unit tests and record Linux `cargo test --manifest-path panel/agent/Cargo.toml` as required before Cloud deploy.
- Never commit `desktop/installer/DockPanel-Desktop-Setup.exe.sha256` or `panel/frontend/tsconfig.tsbuildinfo`.
- Frontend tests run under Vitest + `react-dom/server` (no `@testing-library/react`). On Windows `pwsh`, never use bash heredocs (`<<'EOF'`).

## Review Focus

1. **Failed PHP/Redis update on a locked or offline host** — must leave the previous working directory intact (`.bak` restored) and never delete the runtime before extraction verifies. *(Pinned in Task 4)*
2. **Oversized or path-traversal email attachment filename (`../../evil.exe`)** — >1 MB attachment must be stored without `data_base64` (`downloadable: false`), total inbox stays ≤25 MB, and download `Content-Disposition` strips directory separators/quotes/newlines. *(Pinned in Task 6)*
3. **Cloud `settings-score/fix` when the agent is unreachable** — must return an error without leaving `sites.php_memory_mb` / `max_upload_mb` silently incremented or claiming `ok: true`. *(Pinned in Task 3)*
4. **WordPress autoupdate prefix-domain collision (`example.com` vs `example.community`) and legacy `{ enabled: false }` callers** — cron parsing/removal stays strictly line-anchored on `# wp-auto-update-{domain}`, and `{ enabled: false }` disables all three flags. *(Pinned in Task 5)*
5. **Desktop Mail Catcher opening an already-read message while filtered** — `status.unread_count` must not decrement below real unread count or overwrite with the filtered slice count. *(Pinned in Task 6)*

## File Structure

- `desktop/dockpanel-app/src/routes/backups.rs` — enrich `GET /sites/{id}/backup-schedule` with `s3_configured` / `s3_auto_upload`.
- `desktop/dockpanel-app/src/routes/mod.rs` — mount `POST /sites/{id}/app/action`, `GET /desktop/mail/messages/{id}/attachments/{idx}`; return real `stale_backups`, `backup-setup-status`, and `/servers` host specs; unify schedule alias.
- `desktop/dockpanel-app/src/routes/sites.rs` — add `site_app_action_handler`, enrich `site_app_status_handler`, add `auto_fixable: bool` on `settings-score` checks, add `grade` to `site_settings_score_fix_handler`.
- `desktop/dockpanel-app/src/frameworks.rs` — replace hardcoded `ALLOWED_VERSIONS` with dynamic `major.minor` validator.
- `desktop/dockpanel-app/src/redis_service.rs` — add `select_redis_windows_asset`, `is_managed_redis_binary`, and `install_or_update_redis` with `.bak` rollback.
- `desktop/dockpanel-app/src/component_updates.rs` — atomic PHP update (`.bak` staging + rollback), Redis updater integration, `cloudflared` tunnel stop/restart, upstream-only 24h cache with `spawn_blocking` live version probes.
- `desktop/dockpanel-app/src/mail_catcher.rs` — unfiltered `folders` summary, bounded attachment `data_base64` / `downloadable` (1 MB / 5 MB), attachment retrieval + sanitized filename.
- `panel/backend/src/routes/sites.rs` — emit `auto_fixable` in `settings_score`; push `build_nginx_body` to agent in `settings_score_fix` before finalizing DB.
- `panel/backend/src/routes/wordpress.rs`, `panel/agent/src/routes/wordpress.rs`, `panel/agent/src/services/wordpress.rs` — granular `AutoUpdatePolicy` (`core`, `plugins`, `themes`, `enabled`) persisted via managed root `crontab` line.
- `panel/frontend/src/pages/Backups.tsx` — Desktop-specific `Off`/`Daily`/`Weekly` schedule card + read-only global retention/S3 summary + per-row **Upload to S3**.
- `panel/frontend/src/components/SiteHealthGaugeCard.tsx`, `panel/frontend/src/pages/SiteDetail.tsx` — drive **Fix All Settings** from `auto_fixable`; fix Desktop Node status/actions integration.
- `panel/frontend/src/components/ComponentsUpdatePanel.tsx` — show `"Installed (manual upgrade)"` for installed MariaDB and external-managed note for Redis.
- `panel/frontend/src/pages/WordPress.tsx` — hide Copy Data & Autoupdate on Desktop; fix Desktop Clone link; split modal autoupdate state from extension table and fetch on open.
- `panel/frontend/src/components/SiteWorkspaceShell.tsx`, `panel/frontend/src/pages/{Files,Backups,Deploy,Crons}.tsx`, `panel/frontend/src/components/SiteDevToolsStrip.tsx` — default Desktop ports via `useDesktopPorts`, propagate detected WordPress flag, render `SiteLocalCronPanel` on Desktop `Crons`.
- `panel/frontend/src/components/DesktopMailCatcher.tsx` — unfiltered folder rail, safe unread decrement, downloadable attachment chips.

---

### Task 1: Desktop Scheduled Backups & S3/R2 Upload UI

**Files:**
- Modify: `desktop/dockpanel-app/src/routes/backups.rs:270-325`
- Modify: `desktop/dockpanel-app/src/routes/mod.rs:288-305` (verify duplicate `PUT /sites/{id}/backups/schedule` delegates to `site_backup_schedule_put_handler`)
- Modify: `panel/frontend/src/pages/Backups.tsx:125-150,300-415,525-605`
- Test: `desktop/dockpanel-app/src/routes/backups.rs` (unit test) and `panel/frontend/src/__tests__/Backups.test.tsx` (create)

**Interfaces:**
- Produces: `GET /sites/{id}/backup-schedule` → `{ id, schedule: "off"|"daily"|"weekly", enabled: bool, retention_count: usize, s3_configured: bool, s3_auto_upload: bool, last_run: Option<String>, last_status: Option<String> }`.
- Consumes: existing `PUT /sites/{id}/backup-schedule`, `POST /sites/{id}/backups/{bid}/upload-s3`, `backup_scheduler::load_s3_config(&state)`.

- [ ] **Step 1: Write failing Desktop Rust test**
  In `desktop/dockpanel-app/src/routes/backups.rs` `#[cfg(test)]`, add `test_schedule_response_includes_s3_flags` asserting that `GET /sites/{id}/backup-schedule` (via `build_schedule_payload` helper) includes `s3_configured` and `s3_auto_upload` booleans matching saved S3 config (default `false`/`false`, `true`/`true` when bucket+endpoint+keys+`auto_upload` are set).
- [ ] **Step 2: Run test to verify it fails**
  Run: `cargo test --manifest-path desktop/Cargo.toml -p dockpanel-app test_schedule_response_includes_s3_flags`
  Expected: FAIL (function/fields not defined).
- [ ] **Step 3: Enrich Desktop schedule handler & verify alias**
  In `desktop/dockpanel-app/src/routes/backups.rs`, extract `build_schedule_payload(site, retention_count, s3_configured, s3_auto_upload) -> serde_json::Value` and populate `s3_configured` / `s3_auto_upload` from `backup_scheduler` settings inside `site_backup_schedule_get_handler`. Check `dockpanel-cli` for `/backups/schedule`; keep both aliases delegating to `site_backup_schedule_put_handler` if referenced, else remove the duplicate.
- [ ] **Step 4: Write failing frontend test for Desktop `Backups.tsx`**
  Create `panel/frontend/src/__tests__/Backups.test.tsx` setting `(window as any).__TAURI__ = {}` and asserting `Backups` renders `"Scheduled Backups"`, `"Off"`, `"Daily"`, `"Weekly"`, and a link to `/settings?tab=general` without rendering Cloud-only `"Custom"` or `"Destination"` select.
- [ ] **Step 5: Run frontend test to verify it fails**
  Run: `npm --prefix panel/frontend test -- --run src/__tests__/Backups.test.tsx`
  Expected: FAIL (`"Scheduled Backups"` absent on Desktop).
- [ ] **Step 6: Update `panel/frontend/src/pages/Backups.tsx`**
  Remove the `!desktop` gate blocking `GET /sites/{id}/backup-schedule` fetch (still gate Cloud `/backup-destinations/selectable` behind `!desktop`). When `desktop === true`, render a Desktop **Scheduled Backups** card with `Off` / `Daily` / `Weekly` buttons or `<select>` calling `PUT /sites/{id}/backup-schedule`, showing `last_run` plus read-only global retention count (`Keep latest N`) and S3 auto-upload status (`Enabled` / `Disabled` / `Not configured`) linking to `/settings?tab=general`. On each Desktop backup row, add an **Upload to S3** button calling `POST /sites/{id}/backups/{bid}/upload-s3` with loading state and clear feedback (linking to `/settings?tab=general` when S3 isn't configured).
- [ ] **Step 7: Verify both tests + frontend build**
  Run: `cargo test --manifest-path desktop/Cargo.toml -p dockpanel-app test_schedule_response_includes_s3_flags && npm --prefix panel/frontend test -- --run src/__tests__/Backups.test.tsx && npm --prefix panel/frontend run build`
  Expected: PASS, exit code 0.
- [ ] **Step 8: Commit**
  ```bash
  git add desktop/dockpanel-app/src/routes/backups.rs desktop/dockpanel-app/src/routes/mod.rs panel/frontend/src/pages/Backups.tsx panel/frontend/src/__tests__/Backups.test.tsx
  git commit -m "feat(backups): expose Desktop scheduled backups card and S3 upload action"
  ```

---

### Task 2: Desktop Node.js App Lifecycle Card (`/app/action` + Status Schema)

**Files:**
- Modify: `desktop/dockpanel-app/src/routes/mod.rs:180-185`
- Modify: `desktop/dockpanel-app/src/routes/sites.rs:1290-1340`
- Test: `desktop/dockpanel-app/src/routes/sites.rs` (unit/handler test)

**Interfaces:**
- Produces:
  - `POST /sites/{id}/app/action` body `{ "action": "start" | "stop" | "restart" }` → `200 { ok: true, action, status, active_state, sub_state, pid, exit_code, site }` (or `400` on unknown action, `404` on unknown site).
  - `GET /sites/{id}/app/status` → adds `active_state: "active" | "inactive"`, `sub_state: "running" | "stopped" | "exited"`, `pid: Option<u32>`, `exit_code: Option<i32>` while retaining `active`, `status`, `port`, `worker_ports`, `worker_count`, `runtime`, `app_command`.

- [ ] **Step 1: Write failing Rust tests**
  In `desktop/dockpanel-app/src/routes/sites.rs` `#[cfg(test)]`, add `test_app_status_payload_includes_systemd_compat_fields` (verifying `active_state`, `sub_state`, `pid`, `exit_code` for running and stopped states) and `test_validate_app_action_rejects_unknown` (accepts `start`/`stop`/`restart`, rejects `reload`/empty).
- [ ] **Step 2: Run tests to verify failure**
  Run: `cargo test --manifest-path desktop/Cargo.toml -p dockpanel-app test_app_status_payload_includes_systemd_compat_fields test_validate_app_action_rejects_unknown`
  Expected: FAIL.
- [ ] **Step 3: Implement `site_app_action_handler` & enrich `site_app_status_handler`**
  In `desktop/dockpanel-app/src/routes/sites.rs`, capture `pid = child.id()` and optional `exit_code` from `child.try_wait()` inside the existing worker inspection loop; extract `build_app_status_json(...)` adding `active_state`, `sub_state`, `pid`, `exit_code`. Add `site_app_action_handler` dispatching `start` → `state.start_site`, `stop` → `state.stop_site`, `restart` → `stop_site` + `start_site`, returning `400` for other actions and `404` for missing sites. Mount `.route("/sites/{id}/app/action", post(site_app_action_handler))` in `routes/mod.rs`. Confirm `SiteDetail.tsx:1929-1995` reads those exact fields without modification (adjust only if a field name differs).
- [ ] **Step 4: Run tests to verify pass**
  Run: `cargo test --manifest-path desktop/Cargo.toml -p dockpanel-app app_status app_action`
  Expected: PASS.
- [ ] **Step 5: Commit**
  ```bash
  git add desktop/dockpanel-app/src/routes/mod.rs desktop/dockpanel-app/src/routes/sites.rs
  git commit -m "fix(desktop): mount Node /app/action and return full app status fields"
  ```

---

### Task 3: Backend-Driven `auto_fixable`, Cloud Live Limit Apply & Desktop Fix `grade`

**Files:**
- Modify: `panel/backend/src/routes/sites.rs:2970-3290`
- Modify: `desktop/dockpanel-app/src/routes/sites.rs:2150-2255,2365-2515`
- Modify: `panel/frontend/src/components/SiteHealthGaugeCard.tsx:5-16,145-210`
- Modify: `panel/frontend/src/pages/SiteDetail.tsx:1015-1035`
- Test: `desktop/dockpanel-app/src/routes/sites.rs`, `panel/backend/src/routes/sites.rs`, `panel/frontend/src/__tests__/SiteHealthGaugeCard.test.tsx`

**Interfaces:**
- Produces: Every element in `settings-score.checks` carries `auto_fixable: bool` (`true` for Cloud `raise_memory`/`raise_upload`, `false` for Cloud `provision_ssl`; `true` on Desktop for every check handled by `fix_all`, including local `mkcert` `provision_ssl`).
- Produces: Desktop `POST /sites/{id}/settings-score/fix` includes `grade: "A"|"B"|"C"|"D"|"F"`.
- Consumes: `panel/backend/src/routes/sites.rs::build_nginx_body(&Site)` and `agent.put(&format!("/nginx/sites/{}", domain), body)`.

- [ ] **Step 1: Write failing tests (Desktop, Cloud backend, Frontend)**
  - In `desktop/dockpanel-app/src/routes/sites.rs`, add `test_settings_score_fix_returns_grade_and_auto_fixable` asserting `auto_fixable` is `true` for failing Desktop checks (including `provision_ssl`) and `score_grade(score)` matches `A..F` and is emitted in fix response.
  - In `panel/backend/src/routes/sites.rs`, add `test_cloud_settings_check_auto_fixable_flags` asserting `raise_memory`/`raise_upload` have `auto_fixable: true` and `provision_ssl` has `auto_fixable: false`.
  - In `panel/frontend/src/__tests__/SiteHealthGaugeCard.test.tsx`, add a test where only `provision_ssl` is failing with `auto_fixable: false` and assert `"Fix All Settings"` is NOT rendered (while `"Provision SSL"` IS rendered); and another where `raise_memory` (`auto_fixable: true`) is failing and `"Fix All Settings"` IS rendered.
- [ ] **Step 2: Run tests to verify failure**
  Run: `cargo test --manifest-path desktop/Cargo.toml -p dockpanel-app test_settings_score_fix_returns_grade_and_auto_fixable && npm --prefix panel/frontend test -- --run src/__tests__/SiteHealthGaugeCard.test.tsx`
  Expected: FAIL.
- [ ] **Step 3: Implement Cloud live apply + `auto_fixable` + Desktop `grade`**
  - `panel/backend/src/routes/sites.rs`: Add `"auto_fixable"` to every check object in `settings_score` (`true` for `raise_memory`/`raise_upload`, `false` for `provision_ssl`). In `settings_score_fix`, load full `Site` row + caller's `AgentHandle` (via `crate::helpers::site_agent_for_caller` or `site_with_agent`). Build `candidate = site.clone()` with updated `php_memory_mb` / `max_upload_mb`. When `!applied.is_empty()`, call `agent.put(&format!("/nginx/sites/{}", site.domain), build_nginx_body(&candidate)).await.map_err(|e| agent_error("Settings score fix", e))?` **before** executing `UPDATE sites` — so an unreachable agent leaves Postgres untouched and never returns `ok: true` with a fake score. *(Also check if `update_limits` triggers PHP-FPM pool reload on the agent; reuse the exact same call sequence.)*
  - `desktop/dockpanel-app/src/routes/sites.rs`: Add `pub auto_fixable: bool` to the Desktop check struct (set `true` whenever `fix_action.is_some()` and handled by `fix_all`, `false` for already-passed/non-fixable). Extract `score_grade(score: u32) -> &'static str` and insert `"grade": score_grade(score)` in `site_settings_score_fix_handler`.
  - `panel/frontend/src/components/SiteHealthGaugeCard.tsx` & `SiteDetail.tsx`: Add `auto_fixable?: boolean` to `ScoreCheckItem`. Compute `autoFixableCount = checks.filter(c => !c.passed && Boolean(c.auto_fixable)).length` (treating `undefined` as `false` or checking `c.auto_fixable === true` so Cloud SSL never sneaks in). Gate **Fix All Settings** on `autoFixableCount > 0` in both `SiteHealthGaugeCard` and `SiteDetail.tsx:1023-1026`.
- [ ] **Step 4: Run tests to verify pass**
  Run: `cargo test --manifest-path desktop/Cargo.toml -p dockpanel-app health_settings_score_tests test_settings_score_fix && cargo test --lib --manifest-path panel/backend/Cargo.toml test_cloud_settings_check_auto_fixable_flags && npm --prefix panel/frontend test -- --run src/__tests__/SiteHealthGaugeCard.test.tsx`
  Expected: PASS.
- [ ] **Step 5: Commit**
  ```bash
  git add panel/backend/src/routes/sites.rs desktop/dockpanel-app/src/routes/sites.rs panel/frontend/src/components/SiteHealthGaugeCard.tsx panel/frontend/src/pages/SiteDetail.tsx panel/frontend/src/__tests__/SiteHealthGaugeCard.test.tsx
  git commit -m "fix(health): apply Cloud settings-score limits live, add auto_fixable flag and Desktop grade"
  ```

---

### Task 4: Safe Atomic PHP/Redis/`cloudflared` Updaters, Dynamic PHP Validator & Live Cache

**Files:**
- Modify: `desktop/dockpanel-app/src/frameworks.rs:22-36`
- Modify: `desktop/dockpanel-app/src/redis_service.rs:10-95`
- Modify: `desktop/dockpanel-app/src/component_updates.rs:245-290,455-605,770-860`
- Modify: `panel/frontend/src/components/ComponentsUpdatePanel.tsx`
- Test: `desktop/dockpanel-app/src/frameworks.rs`, `redis_service.rs`, `component_updates.rs`

**Interfaces:**
- Produces:
  - `frameworks::validate_php_version(version: &str) -> Result<String, String>` accepting `major.minor` (`7 <= major <= 99`, `0 <= minor <= 99`, digits only, no leading zeros like `08.1` or `8.04`).
  - `redis_service::select_redis_windows_asset(assets: &[(String, String)]) -> Option<(String, String)>` (standalone `msys2` `.zip`, excluding `service`, `with-service`, `cygwin`, `sha256`).
  - `redis_service::is_managed_redis_binary(path: &Path) -> bool` (true iff inside `redis_base_dir()`).
  - `redis_service::install_or_update_redis(state: &Arc<AppState>, force: bool) -> Result<PathBuf, String>`.
  - `component_updates::swap_dir_with_rollback(live: &Path, staging: &Path) -> Result<(), String>` (atomic rename `live` → `live.bak`, `staging` → `live`, restoring `live.bak` on error).

- [ ] **Step 1: Write failing Rust unit tests**
  - `frameworks.rs`: `validate_php_version_accepts_future_branches_and_rejects_junk` (`8.4`, `8.7`, `9.0`, `7.4` ok; `5.6`, `8`, `8.3.1`, `8.04`, `../8.4`, `8.4;calc` err).
  - `redis_service.rs`: `select_redis_windows_asset_picks_standalone_msys2_zip` (given `Redis-8.0.0-Windows-x64-cygwin.zip`, `Redis-8.0.0-Windows-x64-msys2-with-Service.zip`, `Redis-8.0.0-Windows-x64-msys2.zip`, `Redis-8.0.0-Windows-x64-msys2.zip.sha256`, picks `Redis-8.0.0-Windows-x64-msys2.zip`; returns `None` if only `cygwin`/`with-Service` present).
  - `component_updates.rs`: `swap_dir_with_rollback_restores_previous_dir_on_missing_staging` (creates tempdir `live/php.exe` = `"old"`, calls swap with nonexistent `staging`, asserts `Err` AND `live/php.exe` still `"old"` and no leftover `live.bak`); plus `swap_dir_with_rollback_succeeds_and_removes_backup`.
- [ ] **Step 2: Run tests to verify failure**
  Run: `cargo test --manifest-path desktop/Cargo.toml -p dockpanel-app validate_php_version_accepts select_redis_windows_asset swap_dir_with_rollback`
  Expected: FAIL.
- [ ] **Step 3: Implement dynamic PHP validation, Redis `msys2` updater, atomic swaps, `cloudflared` tunnel stop/restart & non-blocking live probe**
  - `frameworks.rs`: Replace `ALLOWED_VERSIONS` in `validate_php_version` with strict `major.minor` check (`split_once('.')`, ASCII digits, no multi-digit leading zero, `7..=99` and `0..=99`).
  - `redis_service.rs`: Implement `select_redis_windows_asset`, `is_managed_redis_binary`, and `install_or_update_redis(state, force)`. Fetch latest release JSON from `https://api.github.com/repos/redis-windows/redis-windows/releases/latest` (User-Agent `DockPanel-Desktop`), pick asset via `select_redis_windows_asset` (fallback to `PORTABLE_REDIS_ZIP_URL` only when `!force` and GitHub API fails). Download to `canonical_download_cache_dir()`, extract to sibling `redis.staging`, flatten a single nested top-level folder if present so `redis-server.exe` and companion `msys-2.0.dll` sit at `redis.staging/` root, verify `redis-server.exe --version` exits 0, stop Desktop-managed Redis (remembering `was_running`), call `swap_dir_with_rollback(&redis_base_dir(), &staging)`, delete ZIP, and restart Redis if `was_running`.
  - `component_updates.rs`:
    - In `update_component("php:<branch>")`: stop active branch workers; copy existing `php{clean}` to backup via `php{clean}.bak` (rename `dir` → `bak`, never `remove_dir_all` first); run `ensure_php_version_installed`; verify `php.exe -v` exits 0. On any failure, remove partial `dir`, rename `bak` → `dir`, restart workers, and return `Err`. On success, restore `bak/php.ini`, restart workers, delete `bak`.
    - In `update_component("redis")`: reject if `find_redis_binary()` is outside `redis_base_dir()`; otherwise call `redis_service::install_or_update_redis(state, true)`.
    - In `update_component("cloudflared")`: collect `site_id`s of sites with active tunnels via `tunnels::get_site_tunnel`, call `tunnels::stop_all_tunnels(state)`, run `download_replace`, then restart those tunnels via `tunnels::start_site_tunnel` (collect any restart failure as a clear message).
    - Separate upstream catalog cache (24h TTL) from local `installed` / `installed_version` / `update_available` probing so local status is always computed fresh; move blocking `std::process::Command` probes into `tokio::task::spawn_blocking`. Mark `redis` `updatable: false` with `note: "Externally managed"` when `find_redis_binary()` is not managed.
  - `ComponentsUpdatePanel.tsx`: Render `note` when present, and show `"Installed (manual upgrade)"` badge for installed `mariadb` when `!updatable`.
- [ ] **Step 4: Run tests + frontend build**
  Run: `cargo test --manifest-path desktop/Cargo.toml -p dockpanel-app component_updates redis_service validate_php_version && npm --prefix panel/frontend test -- --run src/__tests__/ComponentsUpdatePanel.test.tsx && npm --prefix panel/frontend run build`
  Expected: PASS.
- [ ] **Step 5: Commit**
  ```bash
  git add desktop/dockpanel-app/src/frameworks.rs desktop/dockpanel-app/src/redis_service.rs desktop/dockpanel-app/src/component_updates.rs panel/frontend/src/components/ComponentsUpdatePanel.tsx
  git commit -m "fix(updates): make PHP/Redis/cloudflared updates atomic, switch Redis to redis-windows msys2, fix cache freshness"
  ```

---

### Task 5: WordPress Panel Desktop 404s & Cloud Granular Autoupdate (Managed Crontab)

**Files:**
- Modify: `panel/agent/src/services/wordpress.rs:1133-1205`
- Modify: `panel/agent/src/routes/wordpress.rs:360-395`
- Modify: `panel/backend/src/routes/mod.rs:1468-1472` (mount `get(wordpress::get_auto_update).post(wordpress::set_auto_update)`)
- Modify: `panel/backend/src/routes/wordpress.rs:525-545,1305-1325`
- Modify: `panel/frontend/src/pages/WordPress.tsx:175-190,250-270,1270-1298,2075-2090,2900-2960`
- Test: `panel/agent/src/services/wordpress.rs` (pure unit tests for Linux CI), `panel/backend/src/routes/wordpress.rs` (payload helper test)

**Interfaces:**
- Produces: `GET /api/sites/{id}/wordpress/auto-update` & `POST /api/sites/{id}/wordpress/autoupdate-settings` (and agent `/wordpress/{domain}/auto-update`):
  - Response: `{ core: "disabled" | "minor" | "all", plugins: bool, themes: bool, enabled: bool }` where `enabled = core != "disabled" || plugins || themes`.
  - Request accepts `{ core?, plugins?, themes?, enabled? }`. Legacy `{ enabled: false }` (without `core`/`plugins`/`themes`) → `{ core: "disabled", plugins: false, themes: false }`; legacy `{ enabled: true }` (without granular keys) → `{ core: "minor", plugins: true, themes: true }`.
- Produces (agent): `render_auto_update_cron_line(domain: &str, path: &str, policy: &AutoUpdatePolicy) -> Option<String>` and `parse_auto_update_policy_from_crontab(crontab: &str, domain: &str) -> AutoUpdatePolicy`.

- [ ] **Step 1: Write failing backend & agent pure unit tests**
  - `panel/agent/src/services/wordpress.rs` `#[cfg(test)]`: add `auto_update_cron_roundtrip_and_domain_boundary` testing `minor`+plugins, `all`+none, `disabled`+themes (`enabled == true`), all disabled (`None`), and verifying `example.com` does NOT match `# wp-auto-update-example.community`.
  - `panel/backend/src/routes/wordpress.rs` `#[cfg(test)]`: add `normalize_autoupdate_request_handles_granular_and_legacy` verifying legacy `{ enabled: false }`, legacy `{ enabled: true }`, and granular `{ core: "disabled", plugins: true, themes: false }`.
- [ ] **Step 2: Run backend test to verify failure**
  Run: `cargo test --lib --manifest-path panel/backend/Cargo.toml normalize_autoupdate_request`
  Expected: FAIL.
- [ ] **Step 3: Implement agent cron rewrite, backend forwarding & frontend modal fix**
  - `panel/agent/src/services/wordpress.rs`: Define `AutoUpdatePolicy { core: String, plugins: bool, themes: bool }` with `is_enabled(&self) -> bool`. Implement `render_auto_update_cron_line` joining only enabled WP-CLI steps (`core update --minor`, `core update`, `plugin update --all`, `theme update --all`, all with `--skip-plugins --skip-themes --allow-root --path={path} > /dev/null 2>&1`) with `; `, ending with exact `auto_update_marker(domain)` (`# wp-auto-update-{domain}`). Implement `parse_auto_update_policy_from_crontab` matching via existing `line_marked_for`. Update `set_auto_update_policy` (keeping fail-closed `read_crontab`/`write_crontab`) and `get_auto_update_policy`.
  - `panel/agent/src/routes/wordpress.rs`, `panel/backend/src/routes/mod.rs:1469`, & `panel/backend/src/routes/wordpress.rs`: Mount `GET` alongside `POST` on `/api/sites/{id}/wordpress/auto-update` (`get_auto_update` forwarding `GET /wordpress/{domain}/auto-update`). Update `set_auto_update` and `autoupdate_settings` handlers to accept/forward granular policy using `normalize_autoupdate_request` and return `{ core, plugins, themes, enabled }`.
  - `panel/frontend/src/pages/WordPress.tsx`: Guard **Copy Data** (L1274–1282) and **Autoupdate settings** (L2080–2085) with `!desktop`. On Desktop, wire **Clone** (L1284–1292) to open `CloneSiteModal` directly (or navigate to `/sites/${id}?tab=overview&action=clone` — handle `action=clone` in `SiteDetail.tsx` or reuse `CloneSiteModal` inside `WordPress.tsx`). On Cloud, replace shared `autoUpdatePlugins`/`autoUpdateThemes` inside the Autoupdate modal with dedicated `modalAutoUpdatePlugins`/`modalAutoUpdateThemes` state, fetched from `GET /sites/${id}/wordpress/auto-update` when opening the modal, and POST `{ core, plugins, themes }` on Save.
- [ ] **Step 4: Run tests + build**
  Run: `cargo test --lib --manifest-path panel/backend/Cargo.toml normalize_autoupdate_request && npm --prefix panel/frontend test -- --run && npm --prefix panel/frontend run build`
  Expected: PASS.
- [ ] **Step 5: Commit**
  ```bash
  git add panel/agent/src/services/wordpress.rs panel/agent/src/routes/wordpress.rs panel/backend/src/routes/wordpress.rs panel/frontend/src/pages/WordPress.tsx
  git commit -m "fix(wordpress): remove Desktop 404 WP buttons, fix Clone link, and persist granular Cloud autoupdate cron"
  ```

---

### Task 6: Honest Desktop Dashboard, `SiteWorkspaceShell` Parity, `Crons` Guard & Mail Catcher Rail/Attachments

**Files:**
- Modify: `desktop/dockpanel-app/src/routes/mod.rs:145-170,515-545,764-817`
- Modify: `desktop/dockpanel-app/src/mail_catcher.rs:28-96,120-260`
- Modify: `panel/frontend/src/components/SiteWorkspaceShell.tsx:69-96`
- Modify: `panel/frontend/src/pages/{Files,Backups,Deploy,Crons}.tsx` & `panel/frontend/src/pages/SiteDetail.tsx:1848-1860`
- Modify: `panel/frontend/src/components/DesktopMailCatcher.tsx:120-215,720-735`
- Test: `desktop/dockpanel-app/src/mail_catcher.rs`, `panel/frontend/src/__tests__/SiteWorkspaceShell.test.tsx`, `panel/frontend/src/__tests__/DesktopMailCatcher.test.tsx`

**Interfaces:**
- Produces:
  - `GET /desktop/mail/messages` → adds `folders: [{ domain: String, total: usize, unread: usize }]` computed over the *unfiltered* inbox.
  - `EmailAttachment` adds `#[serde(default, skip_serializing_if = "Option::is_none")] pub data_base64: Option<String>` and `#[serde(default)] pub downloadable: bool` (stored only when `size_bytes <= 1_048_576` and cumulative per-message stored attachment bytes `<= 5_242_880`, counted in `estimated_email_storage_bytes`).
  - `GET /desktop/mail/messages/{id}/attachments/{idx}` → decoded bytes with `Content-Type: application/octet-stream`, `X-Content-Type-Options: nosniff`, `Content-Disposition: attachment; filename="<sanitized>"`.
  - `mail_catcher::sanitize_attachment_filename(name: &str) -> String`.
  - `SiteWorkspaceShell` calls `useDesktopPorts(activePort === undefined && sslPort === undefined)` when port props are omitted.

- [ ] **Step 1: Write failing Rust & frontend tests**
  - `mail_catcher.rs`: `test_attachment_cap_and_filename_sanitization` (1.5 MB attachment sets `downloadable: false, data_base64: None`; 100 KB attachment sets `downloadable: true`; `../../evil"\r\n.exe` sanitizes to `evil.exe` with no `/`, `\`, `..`, quotes, or CR/LF; 25 MB `enforce_inbox_limits` accounts for `data_base64.len()`) and `test_unfiltered_folder_counts_unaffected_by_query`.
  - `SiteWorkspaceShell.test.tsx`: assert `isWordPress` stays true when `site.php_preset !== "wordpress"` if `site.is_wordpress === true` or `isWordPress={true}`, and `Visit Site` uses `activePort`/`sslPort` when provided.
  - `DesktopMailCatcher.test.tsx`: assert helper `nextUnreadCountAfterOpen(current, wasRead)` returns `current - 1` when `wasRead === false` (clamped at 0) and `current` when `wasRead === true`.
- [ ] **Step 2: Run tests to verify failure**
  Run: `cargo test --manifest-path desktop/Cargo.toml -p dockpanel-app test_attachment_cap test_unfiltered_folder_counts && npm --prefix panel/frontend test -- --run src/__tests__/SiteWorkspaceShell.test.tsx src/__tests__/DesktopMailCatcher.test.tsx`
  Expected: FAIL.
- [ ] **Step 3: Implement Desktop intelligence, shell parity, `Crons` guard & Mail Catcher upgrades**
  - `desktop/dockpanel-app/src/routes/mod.rs`: Compute real `stale_backups` (sites with no backup within 7 days via `backups::list_site_backups_for`) in `/dashboard/intelligence`, real `{ has_schedule, has_backup }` in `/backup-setup-status`, and real `sysinfo` CPU/RAM/disk totals in `/servers`. Replace hardcoded `health_score: 100`/`grade: "A+"`/`days_left: 90` with honest defaults (`null`/omitted or real cert expiry / average). Mount `GET /desktop/mail/messages/{id}/attachments/{idx}`.
  - `mail_catcher.rs`: Add `data_base64` (omitted from summary and serialized detail JSON unless needed — better: `#[serde(default, skip_serializing)]` on API detail DTO or strip `data_base64` before returning JSON from `GET /desktop/mail/messages/{id}` so large payloads only transfer on download!) and `downloadable: bool`, enforcing 1 MB / attachment, 5 MB / message, and adding `data_base64` bytes to `estimated_email_storage_bytes`. Return unfiltered `folders` from `GET /desktop/mail/messages`. Implement `sanitize_attachment_filename` and the download handler.
  - `SiteWorkspaceShell.tsx`: Change `activePort` / `sslPort` defaults from `80` / `null` to `undefined`; call `useDesktopPorts(activePort === undefined && sslPort === undefined)` and fall back to its values. Also accept `site?.is_wordpress` in `wpFlag`.
  - `Files.tsx`, `Backups.tsx`, `Deploy.tsx`, `Crons.tsx`, `SiteDetail.tsx`: Check `site?.php_preset === "wordpress" || Boolean(site?.is_wordpress) || wpDetected` for `isWordPress` and `SiteDevToolsStrip` (also detect `wp-config.php` or expose `is_wordpress` from Desktop `GET /sites/{id}` if missing). In `Crons.tsx`, when `isDesktopApp()` is true, render `SiteLocalCronPanel` inside `SiteWorkspaceShell` instead of Cloud cron CRUD controls.
  - `DesktopMailCatcher.tsx`: Render `siteFolders` from server-returned unfiltered `folders` (falling back to current `messages` only if absent). In `openMessage`, use `nextUnreadCountAfterOpen(prev.unread_count, target?.read ?? true)` instead of counting the filtered slice. Render clickable `<a href="/api/desktop/mail/messages/${selected.id}/attachments/${idx}" download>` chips when `att.downloadable`, else muted badge with `title="Attachment exceeds 1 MB inline storage cap"`.
- [ ] **Step 4: Run full Track A verification**
  Run: `cargo test --workspace --manifest-path desktop/Cargo.toml && cargo check --lib --manifest-path panel/backend/Cargo.toml && npm --prefix panel/frontend test -- --run && npm --prefix panel/frontend run build`
  Expected: PASS (0 failures).
- [ ] **Step 5: Commit**
  ```bash
  git add desktop/dockpanel-app/src/routes/mod.rs desktop/dockpanel-app/src/mail_catcher.rs panel/frontend/src/components/SiteWorkspaceShell.tsx panel/frontend/src/pages/Files.tsx panel/frontend/src/pages/Backups.tsx panel/frontend/src/pages/Deploy.tsx panel/frontend/src/pages/Crons.tsx panel/frontend/src/pages/SiteDetail.tsx panel/frontend/src/components/DesktopMailCatcher.tsx panel/frontend/src/__tests__/SiteWorkspaceShell.test.tsx panel/frontend/src/__tests__/DesktopMailCatcher.test.tsx
  git commit -m "fix(desktop): real backup freshness, shell port/WP parity, Crons fallback, and Mail Catcher rail/attachments"
  ```

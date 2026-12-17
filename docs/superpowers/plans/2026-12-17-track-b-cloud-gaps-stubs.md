# Track B — Cloud Infrastructure Completion & Honest Stub Removal Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Complete Cloud's unfinished mail, SFTP backup pruning, and RPM security-count logic, and cleanly remove the 4 unfinished external stubs plus stray Desktop 404 polls.

**Architecture:** 4 self-contained tasks touching `panel/agent`, `panel/backend`, and `panel/frontend/src`. Every Linux-only agent parser/renderer is extracted as a pure function with unit tests so logic is pinned cleanly and ready for Linux `cargo test --manifest-path panel/agent/Cargo.toml`.

**Tech Stack:** Rust (Axum 0.8, Tokio, `safe_command`), React + TypeScript + Vite, Vitest 5.1.1.

**Spec:** `docs/superpowers/specs/2026-12-17-public-readiness-polish-design.md` (§6 Track B)

## Global Constraints

- `panel/agent` cannot compile natively on Windows (`tikv-jemalloc-sys` invokes Unix `sh`); audit every diff line carefully and add pure unit tests. Record `cargo test --manifest-path panel/agent/Cargo.toml` on Linux as a deploy gate.
- `panel/backend` uses `cargo check --lib` and `cargo test --lib` on Windows (the single pre-existing failure `services::panel_snapshot::tests::sha256_of_known_content_is_stable` expects Unix `sha256sum`).
- Do **not** drop `db_pitr_config` or `app_migrations` tables (no destructive DB migration).
- Keep the working `/api/whmcs/{config,webhook,services}` integration and `"WHMCS"` tab completely intact.
- Never commit `panel/frontend/tsconfig.tsbuildinfo`.

## Review Focus

1. **Dovecot `quota` plugin absent on an existing Linux server** — `sync_dovecot_quota_conf` runs `doveconf -n` and immediately rolls back `99-dockpanel-quota.conf` if invalid, so an existing mail server's reload is never broken. *(Pinned in Task 1)*
2. **Unlimited mailbox (`quota_mb == 0`) on Dovecot 2.3 and 2.4** — must omit the quota extra field entirely (never write `0M`). *(Pinned in Task 1)*
3. **SFTP `ls -1` output containing `.`, `..`, subdirectories, spaces, or sibling domains (`foo.com-1.tar` vs `foo.com.br-1.tar`)** — `parse_sftp_ls_output` + `select_files_to_prune` must ignore `.`/`..`, require exact `{domain}-` prefix, and never delete the newest `keep_count` files. *(Pinned in Task 2)*
4. **RPM `updateinfo list` exit code / headers / duplicate advisories for one package** — `parse_rpm_security_update_count` skips banner lines and deduplicates by package name so security count is never inflated. *(Pinned in Task 3)*
5. **Removing `/api/migrations/apps*` without breaking WHMCS billing or `credential_reencrypt`** — verify `sites.rs`, `credential_reencrypt.rs`, and `/api/whmcs/*` still compile and pass tests. *(Pinned in Task 4)*

## File Structure

- `panel/agent/src/routes/mail.rs` — `format_dovecot_user_line`, `render_dovecot_quota_conf`, `sync_dovecot_quota_conf` (`doveconf -n` guarded), reload error reporting in `sync_config`, empty `sni_maps` cleanup + `hash:`/`lmdb:` detection.
- `panel/agent/src/services/remote_backup.rs`, `panel/agent/src/routes/remote_backup.rs` — `parse_sftp_ls_output`, `select_files_to_prune`, `list_sftp`, `delete_sftp`, wire `dtype == "sftp"` in `prune`.
- `panel/agent/src/routes/updates.rs` — `parse_rpm_security_update_count` + `dnf`/`yum updateinfo list --security --available -q` in `update_count`.
- `panel/backend/src/routes/{mod.rs,databases.rs,migration.rs,whmcs.rs}`, `panel/agent/src/services/migration.rs`, `panel/frontend/src/pages/{Dns.tsx,Migration.tsx,Integrations.tsx,Sites.tsx,Settings.tsx}`, `panel/frontend/src/context/LayoutStateContext.tsx`, `panel/frontend/src/components/{CommandLayout.tsx,AtlasLayout.tsx}`, `panel/frontend/src/data/navItems.ts` — remove the 4 stubs, dead `setTransferFor` modal, and stray Desktop 404 polls.

---

### Task 1: Dovecot 2.4+/2.3 Quotas, Reload Error Reporting & Empty SNI Cleanup

**Files:**
- Modify: `panel/agent/src/routes/mail.rs:420-520,1020-1075,1330-1390,3155-3195`

**Interfaces:**
- Produces (agent):
  - `format_dovecot_user_line(email: &str, password_hash: &str, maildir: &str, quota_mb: i32, v24: bool) -> String`.
  - `render_dovecot_quota_conf(v24: bool) -> &'static str`.
  - `POST /mail/sync` returns `500` with exact stderr when `postmap`, `systemctl reload postfix`, or `systemctl reload dovecot` fails.

- [ ] **Step 1: Add pure unit tests in `panel/agent/src/routes/mail.rs::tests`**
  Add `dovecot_user_line_handles_v23_v24_and_unlimited_quota` (`quota_mb = 1024` → `userdb_quota_rule=*:storage=1024M` on v2.3, `userdb_quota_storage_size=1024M` on v2.4; `quota_mb = 0` → ends with `::` on both) and `dovecot_quota_conf_renders_valid_v23_and_v24_blocks` (checks `quota` plugin and `count` backend in both blocks).
- [ ] **Step 2: Implement `format_dovecot_user_line`, `render_dovecot_quota_conf`, and `sync_dovecot_quota_conf`**
  Replace inline formatting at line ~1340 with `format_dovecot_user_line`. Add `sync_dovecot_quota_conf(v24)` writing `/etc/dovecot/conf.d/99-dockpanel-quota.conf` (saving any previous contents first), then running `doveconf -n`; if `doveconf -n` exits non-zero, restore previous contents (or remove the new file) and log a warning without failing sync. Call it during both fresh install and `sync_config`.
- [ ] **Step 3: Report reload failures & handle empty SNI / `lmdb:` fallback**
  In `sync_config`, collect errors from `postmap` and `systemctl reload postfix`/`dovecot`; return `Err(err(StatusCode::INTERNAL_SERVER_ERROR, &errors.join("; ")))` if any fail (background `sync_mail_config` in `panel/backend` already logs warnings, while explicit `POST /api/mail/domains/{id}/sync` surfaces the error). In `sync_mail_tls_sni`, when `sni_entries.is_empty()`, clear `/etc/postfix/sni_maps` (remove map files if present) and run `postconf -X tls_server_sni_maps`; detect supported Postfix map type (`postconf -m` contains `hash` → `hash`, else `lmdb`) via helper `postfix_map_type()`.
- [ ] **Step 4: Audit full diff of `panel/agent/src/routes/mail.rs`**
  Run: `git diff panel/agent/src/routes/mail.rs`
  Verify all imports, types (`i32` vs `i64` for `quota_mb`), borrow lifetimes, and balanced braces/quotes.
- [ ] **Step 5: Commit**
  ```bash
  git add panel/agent/src/routes/mail.rs
  git commit -m "fix(mail-agent): add Dovecot 2.4/2.3 quota drop-in, report sync reload errors, clean empty SNI map"
  ```

---

### Task 2: SFTP Backup Pruning

**Files:**
- Modify: `panel/agent/src/services/remote_backup.rs:600-660,880-939`
- Modify: `panel/agent/src/routes/remote_backup.rs:191-260`

**Interfaces:**
- Produces:
  - `remote_backup::parse_sftp_ls_output(stdout: &str) -> Vec<String>`
  - `remote_backup::select_files_to_prune(files: &[String], domain: &str, keep_count: usize) -> Vec<String>`
  - `remote_backup::list_sftp(host, port, username, password, key_path, remote_dir) -> Result<Vec<String>, String>`
  - `remote_backup::delete_sftp(host, port, username, password, key_path, remote_dir, filenames: &[String]) -> Result<usize, String>`
- Consumes: existing `run_sftp`, `sftp_opts`, `sftp_quote`, `TempFileGuard`, `SSHPASS_MISSING`.

- [ ] **Step 1: Add pure unit tests in `panel/agent/src/services/remote_backup.rs::tests`**
  Add `parse_sftp_ls_output_skips_prompts_and_dots` (strips `sftp> ls -1`, `.`, `..`, blank lines, extracts basenames) and `select_files_to_prune_respects_domain_and_keep_count` (verifies `foo.com-2026-01.tar.gz`, `foo.com-2026-02.tar.gz`, `foo.com-2026-03.tar.gz` with `keep_count = 2` returns only `["foo.com-2026-01.tar.gz"]`, leaving `foo.com.br-2025-01.tar.gz` and `other.tar.gz` untouched).
- [ ] **Step 2: Implement `list_sftp` & `delete_sftp` and wire into `routes/remote_backup.rs::prune`**
  Reuse `run_sftp` with `sftp -b <batch_file>` (created via `TempFileGuard` with `0o600`): `list_sftp` runs `cd <quoted_dir>\nls -1\n`; `delete_sftp` runs `cd <quoted_dir>` + `-rm <quoted_filename>` for each file in `filenames`. In `routes/remote_backup.rs::prune`, handle `dtype == "sftp"` (matching `S3`'s exact `{domain}-` sort/keep logic via `select_files_to_prune`, mapping `SSHPASS_MISSING` to `424 FAILED_DEPENDENCY`), returning `{ pruned, deleted, message }`. Keep unknown `dtype` returning `400`.
- [ ] **Step 3: Audit diff**
  Run: `git diff panel/agent/src/services/remote_backup.rs panel/agent/src/routes/remote_backup.rs`
  Verify exact signatures match existing `upload_sftp`/`test_sftp` and `PruneRequest` fields.
- [ ] **Step 4: Commit**
  ```bash
  git add panel/agent/src/services/remote_backup.rs panel/agent/src/routes/remote_backup.rs
  git commit -m "feat(backup-agent): implement SFTP remote backup pruning"
  ```

---

### Task 3: RPM Security-Update Counts

**Files:**
- Modify: `panel/agent/src/routes/updates.rs:346-368,450-487`

**Interfaces:**
- Produces: `parse_rpm_security_update_count(stdout: &str) -> usize`.

- [ ] **Step 1: Add pure unit test in `panel/agent/src/routes/updates.rs::tests`**
  Add `parse_rpm_security_update_count_deduplicates_and_skips_headers` with sample `dnf updateinfo list --security --available -q` output (2 advisories for `openssl-3.0.7.x86_64` + 1 for `curl-7.76.1.x86_64` + `Last metadata expiration check:` line) asserting count `2`.
- [ ] **Step 2: Wire RPM security check into `update_count`**
  In `panel/agent/src/routes/updates.rs`, run `safe_command(b).args(["updateinfo", "list", "--security", "--available", "-q"]).output().await` (with `kill_on_drop(true)` and timeout), passing stdout to `parse_rpm_security_update_count` (extracting the 3rd whitespace-separated column package name on valid 3-column advisory lines, skipping `Last metadata...` / `Updateinfo` headers, deduplicating in a `HashSet`). Cap `security` at `total`.
- [ ] **Step 3: Audit diff & commit**
  Run: `git diff panel/agent/src/routes/updates.rs`
  ```bash
  git add panel/agent/src/routes/updates.rs
  git commit -m "feat(updates-agent): count RPM security advisories via dnf/yum updateinfo"
  ```

---

### Task 4: Remove the 4 Unfinished Stubs, Dead `Sites` Modal & Stray Desktop Polls

**Files:**
- Modify: `panel/backend/src/routes/mod.rs:1245-1252,1688-1698`
- Modify: `panel/backend/src/routes/databases.rs:1230-1358`
- Modify: `panel/backend/src/routes/whmcs.rs:450+` (only `/api/migrations/apps*` handlers; keep `/api/whmcs/*`)
- Modify: `panel/backend/src/routes/migration.rs:205-220`
- Modify: `panel/agent/src/services/migration.rs:400-510` (and its dispatcher)
- Modify: `panel/frontend/src/pages/Dns.tsx:660-672`
- Modify: `panel/frontend/src/pages/Migration.tsx:315-355`
- Modify: `panel/frontend/src/pages/Integrations.tsx:180-240` (and tab definition removing `"App Migrations"`, keeping `"WHMCS"`)
- Modify: `panel/frontend/src/pages/Sites.tsx:98-106,380-390,2380-2425`
- Modify: `panel/frontend/src/pages/Settings.tsx:518-530`
- Modify: `panel/frontend/src/context/LayoutStateContext.tsx:105-128,185-205`
- Modify: `panel/frontend/src/components/{CommandLayout.tsx,AtlasLayout.tsx}` (guard `/monitoring?tab=alerts` links behind `!desktop`)
- Modify: `panel/frontend/src/data/navItems.ts` (hide `/account` on Desktop)
- Test: `panel/backend/src/routes/migration.rs` (unit test), plus grep + full backend/frontend verification.

- [ ] **Step 1: Verify zero stray callers before removing**
  Run: `git grep -n "pitr\|migrations/apps\|setTransferFor" -- panel/ desktop/`
  Confirm only the targeted definitions/handlers/UI tabs match.
- [ ] **Step 2: Write failing backend unit test for migration source validation**
  In `panel/backend/src/routes/migration.rs` `#[cfg(test)]`, add `migration_source_rejects_plesk_and_hestiacp` asserting `is_supported_migration_source("auto")` and `("cpanel")` are `true`, while `("plesk")` and `("hestiacp")` are `false`.
- [ ] **Step 3: Remove the 4 stubs & stray Desktop polls**
  - Remove `GET/PUT /api/databases/{id}/pitr` and `POST /api/databases/{id}/pitr/restore` routes and handlers (leave `db_pitr_config` table untouched).
  - Remove `/api/migrations/apps` and `/api/migrations/apps/{id}` routes from `mod.rs`, their handlers from `whmcs.rs`, and the `"App Migrations"` tab/`MigrationsContent` from `Integrations.tsx` (leave `/api/whmcs/*`, `"WHMCS"` tab, and `app_migrations` table untouched).
  - Remove AWS Route53 `"Coming Soon"` card from `Dns.tsx`.
  - Remove Plesk/HestiaCP options and copy from `Migration.tsx`, restrict `migration.rs` source validation to `["auto", "cpanel"]` with message `"Source must be auto or cpanel"`, and remove `parse_plesk`/`parse_hestiacp` stub dispatch in `panel/agent/src/services/migration.rs`.
  - Remove unreachable `transferFor`/`setTransferFor` modal & admin `/users` mount fetch from `Sites.tsx`.
  - Guard `GET /security/canary-status` and `GET /settings/panel-domain` in `Settings.tsx` behind `!desktop`.
  - Guard `/alerts/summary`, `/incidents/summary`, and `/auth/2fa/status` polls in `LayoutStateContext.tsx` behind `!desktop`.
  - Guard `/monitoring?tab=alerts` links in `CommandLayout.tsx` and `AtlasLayout.tsx` behind `!desktop`. Add `/account` to `SERVER_ONLY_NAV_PATHS` in `navItems.ts` (and check `/notifications` — keep only if used by Desktop notification history).
- [ ] **Step 4: Run verification**
  Run: `cargo check --lib --manifest-path panel/backend/Cargo.toml && cargo test --lib --manifest-path panel/backend/Cargo.toml migration && npm --prefix panel/frontend test -- --run && npm --prefix panel/frontend run build`
  Expected: PASS (0 errors). Note any existing backend tests in `migration.rs` or `whmcs.rs` or `databases.rs` that referenced removed stubs and update them cleanly.
- [ ] **Step 5: Commit**
  ```bash
  git add panel/backend/src/routes/mod.rs panel/backend/src/routes/databases.rs panel/backend/src/routes/whmcs.rs panel/backend/src/routes/migration.rs panel/agent/src/services/migration.rs panel/frontend/src/pages/Dns.tsx panel/frontend/src/pages/Migration.tsx panel/frontend/src/pages/Integrations.tsx panel/frontend/src/pages/Sites.tsx panel/frontend/src/pages/Settings.tsx panel/frontend/src/context/LayoutStateContext.tsx panel/frontend/src/components/CommandLayout.tsx panel/frontend/src/components/AtlasLayout.tsx panel/frontend/src/data/navItems.ts
  git commit -m "chore: remove unfinished PITR/Route53/Plesk/Hestia/AppMigrations stubs and stray Desktop polls"
  ```

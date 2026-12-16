# Re-dockpanel Next-Generation Feature Roadmap

> **Baseline Version:** `v2.260.11`  
> **Scope:** Desktop (`desktop/`) & Cloud (`panel/`)  
> **Execution Rule:** Small focused feature commits, full automated verification after every milestone, zero regression on existing 273+ tests.

---

## Milestone 1 — Architectural Foundation & Binary Slimming
- [x] **1A. Ring-Only Desktop TLS:** Standardize `rustls`, `tokio-rustls`, and `reqwest` on `ring` across `desktop/`, eliminating duplicate `aws-lc-rs`/`aws-lc-sys`/`cmake`/`bindgen` (~3–4 MB smaller `dockpanel.exe`, faster builds, zero `ServerConfig::builder` deprecation warning).
- [x] **1B. Modularize `desktop/dockpanel-app/src/main.rs`:** Split the 14,000-line / 223-route monolith into clean domain route modules (`routes/{mod,sites,wordpress,databases,backups,sync,mail,desktop,system}.rs`) with zero API behavior changes.

## Milestone 2 — Instant Client Sharing, Blueprints & Zero-Config Xdebug
- [x] **2A. One-Click Public Preview Tunnels (`cloudflared`):** On-demand verified `cloudflared.exe` Quick Tunnels (`*.trycloudflare.com`), router/PHP dynamic URL rewriting, job-object cleanup, and Site Detail Share Bar + QR code.
- [x] **2B. Site Blueprints / Starter Templates:** Save any site (bloat-excluded files + DB dump + metadata) under `<default_sites_dir>\.dockpanel-blueprints\` and scaffold new isolated sites from blueprints with automatic domain/serialized-PHP rewriting.
- [x] **2C. Zero-Config Xdebug & Profiling:** Auto-install matching Windows `php_xdebug.dll` per PHP version, per-site `off`/`debug`/`profile`/`develop,debug` `-d` injection (zero overhead when off), and 1-click `.vscode/launch.json` generator.

## Milestone 3 — Full-Stack Local Runtime (Redis, Processes, DB Admin & Local Cron)
- [x] **3A. Optional Local Redis Service:** Auto-detect existing Memurai/Redis or download verified portable Windows Redis (~4 MB) on demand, loopback-only `--save "" --maxmemory 128mb`, pure-Rust RESP status/flush client, auto-inject `REDIS_HOST`/`REDIS_PORT`.
- [x] **3B. Per-Site Background Process Supervisor:** Framework presets (`queue:work`, `schedule:work`, `npm run dev`, custom commands) running under `worker_job` with auto-restart backoff, rotating 2 MB logs, and Site Detail **Processes** tab.
- [x] **3C. Embedded Adminer + Inline DB Quick-Edit:** 1-click nonce-authenticated single-file Adminer (~480 KB) plus inline cell quick-edit, JSON viewer, and saved SQL snippets inside `AdvancedDatabaseManager`.
- [x] **3D. Local Cron & WP-Cron Inspector:** Inspect WordPress cron hooks / Laravel scheduled tasks, highlight overdue jobs, 1-click "Run Now", and optional background local cron runner.

## Milestone 4 — Production-Safe Delta Sync, Staging Safe Mode, Multisite & Scheduled Backups
- [x] **4A. Delta File Sync + Selective Table Sync + Dry-Run Diff:** Manifest-based delta sync endpoints on Cloud Agent/API & Desktop, optional `exclude_uploads`, WooCommerce Production-Safe table preset (protects live orders/users/comments), Dry-Run Diff Preview, and automatic pre-sync rollback snapshot.
- [x] **4B. WooCommerce/WordPress Staging Safe Mode & Multisite:** 1-click Staging Safe Mode mu-plugin (blocks outbound external webhooks/payments, routes all mail to Mail Catcher, disables indexing) + WordPress Multisite wildcard subdomain routing & hosts/SSL sync.
- [x] **4C. Desktop Scheduled Backups & Offsite S3/R2 Sync:** Per-site `off`/`daily`/`weekly` automatic backups respecting retention policy + pure-Rust SigV4 S3/Cloudflare R2/B2 upload with DPAPI-encrypted credentials.

## Milestone 5 — Closed-Loop AI-Agent MCP Upgrade & `SKILL.md` v2
- [x] **5A. Closed-Loop Agent Diagnostics & Safe Rollback:** `diagnose_request` (HTTP status + exact request-window PHP errors + latency) and `safe_checkpoint` / `safe_rollback` (pre-edit snapshot + health check + auto-rollback).
- [x] **5B. Extended CLI, MCP Tools & `SKILL.md` v2:** Add `tunnel`, `blueprint`, `xdebug`, `process`, and `cron` CLI commands & MCP tools with schema + `SKILL.md` drift-guard verification.

## Milestone 6 — Automated Windows Release CI & Cross-Platform OS Layer
- [x] **6A. Automated Windows Release CI (`.github/workflows/desktop-release.yml`):** Automated frontend build, Rust test/release build, Inno Setup installer compilation, optional Azure Trusted Signing hook, and SHA-256 asset attachment on `v*` tags.
- [x] **6B. Cross-Platform `platform/` OS Abstraction Layer:** Extract Windows-specific OS hooks (hosts, disk space, job/process groups, open URL/folder, DPAPI secrets) into `platform/{mod,windows,unix}.rs` for macOS/Linux readiness.

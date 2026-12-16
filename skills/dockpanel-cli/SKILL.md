---
name: dockpanel-cli
description: Operate Re-dockpanel Desktop (local PHP, WordPress, Laravel, CodeIgniter, Node.js sites, MariaDB/SQLite databases, WP-CLI, logs, and STDIO MCP) and Cloud servers via dockpanel-cli without guessing commands, flags, exit codes, or response schemas.
---

# DockPanel CLI — Agent Skill

Use this skill whenever managing local Re-dockpanel Desktop sites/databases/WordPress/PHP runtimes or inspecting Re-dockpanel Cloud servers via CLI or MCP.

## Desktop vs Cloud — Know Which Target You Are Operating

| Target | Binary | Transport & Auth | Machine Output | MCP Server |
| --- | --- | --- | --- | --- |
| **Desktop (Windows local)** | `dockpanel` (`desktop/dockpanel-cli`) | `~/DockPanel/runtime.json` + Bearer token in `~/DockPanel/.api-token` (or `DOCKPANEL_API_TOKEN`) | Global `--json` flag (`{ "ok", "data" }` / `{ "ok": false, "error", "code", "exit_code" }`) | `dockpanel mcp` (STDIO, 24 tools) |
| **Cloud (Linux remote)** | `dockpanel` (`panel/cli`) | Remote Panel API / local agent socket | `--output json` | `dockpanel-mcp` (`panel/mcp`, Streamable HTTP, read-only) |

If `~/DockPanel/runtime.json` exists or you are on Windows managing `.test`/`.local` sites, you are using **Desktop `dockpanel-cli`**.

## Zero-Guessing Protocol (Mandatory Rules)

1. **Always start with `dockpanel doctor --json`** when diagnosing an environment or after any connection error.
2. **Always pass `--json`** on non-interactive commands. With `--json`, stdout is **always** valid JSON even on failure:
   - Success: `{ "ok": true, "data": ... }`
   - Error: `{ "ok": false, "error": "...", "code": "...", "exit_code": <n> }`
3. **Branch on deterministic exit codes** instead of scraping stderr strings:
   - `0` — Success (`ok`)
   - `1` — Runtime / API / query execution error (`runtime_error` / `api_error`)
   - `2` — Invalid CLI arguments, missing safety flag, or validation error (`invalid_usage` / `validation_error`)
   - `3` — DockPanel Desktop is not running or API is unreachable (`desktop_unreachable`)
   - `4` — Requested site, database, or resource not found (`not_found`)
4. **Never guess a flag or tool schema.** Run `dockpanel schema --json` to get the authoritative live JSON catalog of every CLI command, flag, exit code, and MCP tool.
5. **Never print secrets.** Never read or echo `~/DockPanel/.api-token` or database passwords into logs or user output; `dockpanel env --json` automatically redacts secrets.
6. **Protect against destructive changes:**
   - `dockpanel sites delete <domain>` requires `--yes` (and supports `--keep-files` to unregister without deleting files).
   - `dockpanel wp <domain> search-replace <old> <new>` **defaults to `--dry-run`**; pass `--apply` only after inspecting dry-run counts.
   - Export a dump (`dockpanel db dump <db> > backup.sql`) before destructive SQL writes.

## Desktop Command Cheat Sheet

### Discovery & Health
```bash
dockpanel doctor --json                        # Check runtime.json, Desktop API, PHP, MariaDB, shims, sites
dockpanel env --json                           # Redacted runtime manifest (PHP versions, MariaDB port, sites)
dockpanel schema --json                        # Authoritative JSON catalog of all commands & MCP tools
dockpanel skill                                # Print this SKILL.md
dockpanel skill --install .agents/skills       # Install SKILL.md into a project skills folder
```

### Sites Lifecycle & Logs
```bash
dockpanel sites list --json
dockpanel sites info <domain|id> --json
dockpanel sites create <domain> --runtime php --php 8.3 --preset wordpress --json
dockpanel sites create <domain> --runtime php --php 8.3 --preset laravel --cms laravel --json
dockpanel sites create <domain> --runtime node --proxy-port 3000 --json
dockpanel sites start <domain|id> --json
dockpanel sites stop <domain|id> --json
dockpanel sites delete <domain|id> --keep-files --yes --json
dockpanel sites logs <domain|id> --type error --lines 100 --filter Fatal --json
```
Log types: `access`, `error`, `php`.

### PHP Runtimes (Auto-Resolved & Pinned)
Resolution order: explicit `<ver>` > `DOCKPANEL_PHP_VERSION` > `.php-version` > deepest matching site `document_root` > default > highest installed.
```bash
dockpanel php list --json
dockpanel php 8.3 -- -v
dockpanel php auto -- artisan migrate --force
```
Busybox shims in `~/DockPanel/bin/shims` (when exposed on `PATH`): `php`, `php81`, `php82`, `php83`, `php84`, `mariadb`, `mysql`, `mariadb-dump`, `mysqldump`.

### Databases (Native Rust SQLite & MariaDB via Desktop API + Standalone Fallback)
```bash
dockpanel db list --json
dockpanel db tables --site <domain> --json
dockpanel db tables --db <dbname> --json
dockpanel db health --site <domain> --json
dockpanel db query --site <domain> "SELECT option_name, option_value FROM wp_options LIMIT 10" --json
dockpanel db query --db <dbname> "SHOW TABLES" --json
dockpanel db dump <dbname> > backup.sql        # Streams mariadb-dump to stdout
dockpanel db shell <dbname>                    # Interactive MariaDB client
```

### WordPress Management & WP-CLI
```bash
dockpanel wp <domain> info --json
dockpanel wp <domain> plugins --json
dockpanel wp <domain> themes --json
dockpanel wp <domain> security --json
dockpanel wp <domain> vuln-scan --json
dockpanel wp <domain> sso --json
dockpanel wp <domain> debug-log --lines 200 --json
dockpanel wp <domain> debug-log --clear --json
dockpanel wp <domain> search-replace "http://old.test" "https://new.test" --json          # Dry run by default
dockpanel wp <domain> search-replace "http://old.test" "https://new.test" --apply --json  # Live write
dockpanel wp <domain> cli cache flush --json
```

### Closed-Loop Diagnostics, Safe Rollback & Dev Runtime Automation
```bash
dockpanel diagnose <domain|id> --path / --method GET --json      # Exact HTTP status, latency, and PHP errors during that request
dockpanel checkpoint <domain|id> --json                          # Create pre-edit files+DB rollback checkpoint
dockpanel rollback <domain|id> <checkpoint_id> --verify-path / --json
dockpanel tunnel <domain|id> status|start|stop --json            # Cloudflare Quick Tunnel preview URL
dockpanel blueprint list|create|provision|delete [args...] --json
dockpanel xdebug <domain|id> status|set <mode>|vscode --json     # Toggle Xdebug (off/debug/profile/develop,debug) & VS Code launch.json
dockpanel process <domain|id> list|add|start|stop|logs|remove [args...] --json
dockpanel cron <domain|id> list|run [hook]|toggle on|off --json
```

### MCP Server (STDIO)
```bash
dockpanel mcp --config    # Print ready-to-paste mcpServers JSON snippet
dockpanel mcp             # Start JSON-RPC 2.0 STDIO MCP server (24 tools)
```
MCP tools: `get_runtime_env`, `doctor`, `list_php_versions`, `run_php`, `list_sites`, `site_info`, `site_action`, `site_logs`, `list_databases`, `query_database`, `db_health`, `wp_info`, `wp_security_check`, `wp_vuln_scan`, `wp_debug_log`, `wp_cli`, `diagnose_request`, `safe_checkpoint`, `safe_rollback`, `tunnel_manage`, `blueprint_manage`, `xdebug_toggle`, `process_manage`, `cron_manage`.

## Standard Agent Playbooks

### 0. Closed-Loop Safe Edit & Verification Loop (Recommended Default)
1. `dockpanel checkpoint <domain> --json` (or MCP `safe_checkpoint`) — capture a clean files+DB rollback point.
2. Apply code, plugin, or database edits.
3. `dockpanel diagnose <domain> --path / --json` (or MCP `diagnose_request`) — inspect HTTP status, body excerpt, and exact PHP errors from that request window.
4. If `has_php_errors == true` or status >= 500, fix immediately or restore cleanly with `dockpanel rollback <domain> <checkpoint_id> --json` (MCP `safe_rollback`).

### 1. Debug a Broken Local Website
1. `dockpanel doctor --json` — confirm Desktop API + MariaDB are up (exit `0`).
2. `dockpanel sites info <domain> --json` — inspect PHP version, runtime, port, document root, and health summary.
3. `dockpanel sites logs <domain> --type error --lines 100 --json` and `--type php`.
4. For WordPress: `dockpanel wp <domain> debug-log --lines 100 --json` and `dockpanel wp <domain> info --json`.

### 2. Safe WordPress Audit & Domain Migration
1. `dockpanel wp <domain> info --json`
2. `dockpanel wp <domain> security --json` and `dockpanel wp <domain> vuln-scan --json`
3. `dockpanel db health --site <domain> --json`
4. `dockpanel wp <domain> search-replace "http://old.test" "https://new.test" --json` (dry run first!)
5. Only after confirming row counts: re-run with `--apply --json`.

## Full Reference

For full JSON response shapes, Cloud `panel/cli` & `panel/mcp` documentation, and advanced workflows, see `docs/AI_AGENT_CLI.md` or run `dockpanel schema --json`.

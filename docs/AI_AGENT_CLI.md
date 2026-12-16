# Re-dockpanel AI Agent CLI & MCP Reference

This manual is the authoritative reference for AI coding agents, automation scripts, and MCP clients interacting with **Re-dockpanel Desktop** (`desktop/dockpanel-cli`) and **Re-dockpanel Cloud** (`panel/cli` & `panel/mcp`).

> **Quick Agent Skill:** For a concise prompt-ready skill file that follows the open Agent Skills specification, load [`skills/dockpanel-cli/SKILL.md`](../skills/dockpanel-cli/SKILL.md) or run `dockpanel skill` / `dockpanel skill --install <dir>`.
> **Live Machine Schema:** Never guess flags or tool schemas — run `dockpanel schema --json` to retrieve the exact runtime catalog generated from the compiled CLI binary.

---

## 1. Architecture & Discovery

Re-dockpanel ships two distinct CLI + MCP stacks tailored to their environments:

| Capability | Desktop (`desktop/dockpanel-cli`) | Cloud (`panel/cli` + `panel/mcp`) |
| --- | --- | --- |
| **Target** | Local Windows developer stack managed by DockPanel Desktop | Remote Linux server fleet managed by DockPanel Backend + Agent |
| **Discovery** | `~/DockPanel/runtime.json` (atomically updated by Desktop) | Remote panel URL + API key (`DOCKPANEL_URL`, `DOCKPANEL_TOKEN`) or local Linux agent socket |
| **Authentication** | `~/DockPanel/.api-token` (or `DOCKPANEL_API_TOKEN` env var), sent as `Authorization: Bearer <token>` | API key / panel token |
| **JSON Flag** | Global `--json` (envelope `{ ok, data }` / `{ ok: false, error, code, exit_code }`) | `--output json` (or `-o json`) |
| **MCP Server** | Built into CLI: `dockpanel mcp` (STDIO JSON-RPC 2.0, **16 tools**, read + safe operational tools) | Dedicated binary: `panel/mcp` (Streamable HTTP via `rmcp`, **39 read-only tools**) |
| **Synced Agent Skill** | Auto-synced to `~/DockPanel/SKILL.md` on Desktop startup/settings sync | Repo `skills/dockpanel-cli/SKILL.md` |

### `~/DockPanel/runtime.json` Schema (Desktop)

```json
{
  "schema_version": 1,
  "updated_at": "2026-12-16T14:00:00Z",
  "dockpanel_dir": "C:\\Users\\dev\\DockPanel",
  "shims_dir": "C:\\Users\\dev\\DockPanel\\bin\\shims",
  "path_exposed": true,
  "api_port": 55123,
  "api_url": "http://127.0.0.1:55123/api",
  "default_php_version": "8.3",
  "php": {
    "8.3": {
      "version": "8.3",
      "php_exe": "C:\\Users\\dev\\DockPanel\\bin\\php\\8.3\\php.exe",
      "php_cgi_exe": "C:\\Users\\dev\\DockPanel\\bin\\php\\8.3\\php-cgi.exe",
      "php_ini": "C:\\Users\\dev\\DockPanel\\bin\\php\\8.3\\php.ini"
    }
  },
  "mariadb": {
    "installed": true,
    "running": true,
    "host": "127.0.0.1",
    "port": 3306,
    "user": "root",
    "password": "[REDACTED]",
    "client_bin": "C:\\Users\\dev\\DockPanel\\bin\\mariadb\\11.4\\bin\\mariadb.exe",
    "dump_bin": "C:\\Users\\dev\\DockPanel\\bin\\mariadb\\11.4\\bin\\mariadb-dump.exe",
    "data_dir": "C:\\Users\\dev\\DockPanel\\sites\\.dockpanel-db\\mariadb-data"
  },
  "sites": [
    {
      "id": "site-uuid",
      "domain": "demo.test",
      "runtime": "php",
      "php_version": "8.3",
      "php_preset": "wordpress",
      "document_root": "C:\\Users\\dev\\DockPanel\\sites\\demo.test",
      "url": "https://demo.test",
      "db_name": "demo_test_wp"
    }
  ]
}
```

### Security & Secret Handling
- The live Desktop session token is stored in `~/DockPanel/.api-token` (never inside `runtime.json`).
- `dockpanel env --json` and MCP `get_runtime_env` always call `RuntimeManifest::redacted_for_output()`, replacing non-empty database passwords with `"[REDACTED]"`.
- Agents should **never** read `~/DockPanel/.api-token` directly; `dockpanel-cli` loads it automatically.

---

## 2. Deterministic Exit Codes & JSON Envelope (Desktop CLI)

Every structured command supports `--json` anywhere after the subcommand (except raw passthrough invocations like `php <ver> [args]`, `db shell`, `db dump`, and `mcp`).

### Success Envelope (`--json`)
```json
{
  "ok": true,
  "data": { }
}
```

### Error Envelope (`--json`, printed to **stdout** so `json.loads(stdout)` always parses)
```json
{
  "ok": false,
  "error": "Site 'missing.test' not found in runtime manifest or Desktop API",
  "code": "not_found",
  "exit_code": 4
}
```

### Exit Code Contract

| Code | Constant | `code` Field | Meaning & Agent Recovery Action |
| --- | --- | --- | --- |
| `0` | `EXIT_OK` | `ok` | Command succeeded. |
| `1` | `EXIT_ERROR` | `runtime_error` / `api_error` | Execution failed (SQL error, WP-CLI error, HTTP 5xx, degraded doctor check). Inspect `error`. |
| `2` | `EXIT_USAGE` | `invalid_usage` / `validation_error` | Missing/invalid flags, invalid domain/path, HTTP 400/422, or missing `--yes` confirmation on destructive action. Run `dockpanel schema --json`. |
| `3` | `EXIT_UNREACHABLE` | `desktop_unreachable` | `runtime.json` missing `api_url` or Desktop HTTP API unreachable/timed out. Launch DockPanel Desktop and re-run `dockpanel doctor --json`. |
| `4` | `EXIT_NOT_FOUND` | `not_found` | Site, database, or HTTP 404 resource does not exist. Run `dockpanel sites list --json` or `dockpanel db list --json`. |

---

## 3. Desktop CLI Command Reference

### 3.1 `dockpanel doctor [--json]`
Runs a full environment diagnostic:
- `runtime_manifest`: existence & validity of `~/DockPanel/runtime.json`
- `api_token`: presence of `~/DockPanel/.api-token` or `DOCKPANEL_API_TOKEN`
- `desktop_api`: live `GET /api/health` probe against `manifest.api_url`
- `shims_and_path`: existence of `shims_dir` & whether Windows user `PATH` exposure is enabled
- `php_runtimes`: verifies every registered `php_exe` exists on disk
- `mariadb`: verifies `installed`, `running`, `client_bin`, and `dump_bin`
- `sites`: counts registered sites and flags any missing `document_root`
- `agent_skill`: checks whether `~/DockPanel/SKILL.md` is present

Returns exit `0` when healthy, exit `3` if Desktop API is unreachable, or exit `1` if any required check fails.

### 3.2 `dockpanel env [--json]` / `dockpanel status [--json]`
Returns the redacted `RuntimeManifest`. With `--json`, wraps it in `{ "ok": true, "data": ... }`.

### 3.3 `dockpanel schema [--json]`
Emits the machine-readable schema catalog containing:
- `schema_version`, `cli_version`
- `exit_codes` map
- `envelope` specification
- `commands[]` (name, syntax, description, flags, requires_desktop_api, destructive)
- `mcp_tools[]` (identical to MCP `tools/list`)

### 3.4 `dockpanel skill [--install [<dir>]] [--json]`
- `dockpanel skill` — prints the embedded `SKILL.md` markdown to stdout.
- `dockpanel skill --json` — returns `{ "ok": true, "data": { "name": "dockpanel-cli", "content": "..." } }`.
- `dockpanel skill --install` — writes `./.agents/skills/dockpanel-cli/SKILL.md`.
- `dockpanel skill --install <dir>` — writes `<dir>/dockpanel-cli/SKILL.md`.

### 3.5 `dockpanel sites <subcommand>`

| Command | Flags | API Endpoint | Notes |
| --- | --- | --- | --- |
| `sites list` | `--json` | `GET /api/sites` (falls back to `runtime.json`) | Returns array of sites and `source` (`"api"` or `"manifest"`). |
| `sites info <domain\|id>` | `--json` | `GET /api/sites/{id}` + `GET /api/sites/{id}/health-summary` | Resolves by domain or UUID. |
| `sites create <domain>` | `--runtime <php\|static\|node\|proxy>` `--php <ver>` `--preset <wordpress\|laravel\|codeigniter\|custom>` `--cms <wordpress\|laravel\|codeigniter>` `--cms-version <ver>` `--proxy-port <u16>` `--app-command <cmd>` `--json` | `POST /api/sites` | Creates & provisions site cleanly. |
| `sites start <domain\|id>` | `--json` | `POST /api/sites/{id}/start` | Starts site workers/router registration. |
| `sites stop <domain\|id>` | `--json` | `POST /api/sites/{id}/stop` | Stops site workers. |
| `sites delete <domain\|id>` | `--keep-files` `--yes` `--json` | `DELETE /api/sites/{id}?keep_files=...` | **Requires `--yes`** (exits `2` without it). |
| `sites logs <domain\|id>` | `--type <access\|error\|php>` `--lines <1..5000>` `--filter <substr>` `--json` | `GET /api/sites/{id}/logs` | Default `--type access --lines 100`. |

### 3.6 `dockpanel php`
- `dockpanel php list [--json]` — lists default PHP version and installed versions (`php_exe`, `php_cgi_exe`, `php_ini`).
- `dockpanel php <ver|auto> [--] [args...]` — executes PHP directly (inherits stdin/stdout/stderr & child exit code).

**PHP Version Resolution Precedence:**
1. Explicit version argument (`8.3`, `php83`, `v8.2`)
2. `DOCKPANEL_PHP_VERSION` environment variable
3. Nearest `.php-version` file walking upward from CWD
4. Deepest registered site `document_root` containing CWD
5. `manifest.default_php_version`
6. Highest installed PHP version

**Busybox Shims** (installed into `~/DockPanel/bin/shims` when PATH exposure is enabled):
`dockpanel.exe`, `php.exe`, `php81.exe`, `php82.exe`, `php83.exe`, `php84.exe`, `mariadb.exe`, `mysql.exe`, `mariadb-dump.exe`, `mysqldump.exe`.

### 3.7 `dockpanel db <subcommand>`

| Command | Flags | Behavior |
| --- | --- | --- |
| `db list` | `--json` | Uses `GET /api/databases` when Desktop API is live; falls back to MariaDB `SHOW DATABASES` + per-site SQLite scan. |
| `db query <sql>` | `--db <name>` `--site <domain\|id>` `--json` | Routes through Desktop API's native Rust `rusqlite` / pooled `mysql` engine (`POST /api/databases/{id}/query`) when running; falls back to `mariadb.exe` / PHP SQLite when Desktop is stopped. |
| `db tables` | `--db <name>` `--site <domain\|id>` `--json` | Lists all tables in the target MariaDB or SQLite database. |
| `db health` | `--db <id\|name>` `--site <domain\|id>` `--json` | Calls `GET /api/databases/{id}/health` (table sizes, fragmentation, integrity check, WordPress bloat stats). |
| `db dump <db> [args...]` | Passthrough | Executes `mariadb-dump` with host/port/user auto-populated unless overridden. |
| `db shell [<db>] [args...]` | Passthrough | Opens interactive `mariadb` client. |

### 3.8 `dockpanel wp <domain|id> <subcommand>`

| Subcommand | Flags | API Endpoint | Notes |
| --- | --- | --- | --- |
| `info` | `--json` | `GET /api/sites/{id}/wordpress/info` | Core version, URL, DB engine, table prefix, active theme, plugin/theme counts. |
| `plugins` | `--json` | `GET /api/sites/{id}/wordpress/plugins` | Installed plugins with active state & available updates. |
| `themes` | `--json` | `GET /api/sites/{id}/wordpress/themes` | Installed themes with active state & available updates. |
| `security` | `--json` | `GET /api/sites/{id}/wordpress/security-check` | Hardening audit (debug, file editing, XML-RPC, uploads PHP execution, table prefix). |
| `vuln-scan` | `--json` | `POST /api/sites/{id}/wordpress/vuln-scan` | Live vulnerability scan against installed core/plugins/themes. |
| `sso` | `--json` | `POST /api/sites/{id}/wordpress/sso-login` | Generates one-time signed WP-Admin login URL. |
| `debug-log` | `--lines <N>` `--clear` `--json` | `GET` or `DELETE /api/sites/{id}/wordpress/debug-log` | Reads or truncates `wp-content/debug.log`. |
| `search-replace <old> <new>` | `--dry-run` (default!) / `--apply` `--json` | `POST /api/sites/{id}/wordpress/search-replace` | Serialization-safe search & replace. **Defaults to dry-run** unless `--apply` is explicitly passed. |
| `cli <cmd...>` | `--json` | `POST /api/sites/{id}/wordpress/cli` | Executes arbitrary WP-CLI subcommand (without leading `wp`). |
| `<raw wp-cli args...>` | `--json` | `POST /api/sites/{id}/wordpress/cli` | Backward-compatible shorthand when `<subcommand>` is not one of the structured operations above. |

---

## 4. Desktop STDIO MCP Server (`dockpanel mcp`)

Generate client configuration automatically:
```bash
dockpanel mcp --config
```
Example output (drop into Claude Desktop, Cursor, Windsurf, or Antigravity MCP config):
```json
{
  "mcpServers": {
    "dockpanel": {
      "command": "C:\\Users\\dev\\DockPanel\\bin\\shims\\dockpanel.exe",
      "args": ["mcp"]
    }
  }
}
```

### Registered Desktop MCP Tools (16)

| Tool | Required Args | Optional Args | Purpose |
| --- | --- | --- | --- |
| `get_runtime_env` | — | — | Redacted `runtime.json` (PHP, MariaDB, shims, sites). |
| `doctor` | — | — | Structured environment health report + actionable hints. |
| `list_php_versions` | — | — | Installed PHP versions and `php.exe` / `php.ini` paths. |
| `run_php` | one of `code`, `file`, `args` | `version`, `cwd`, `args` | Execute PHP with pinned or auto-resolved version. |
| `list_sites` | — | — | Registered local sites (live API or manifest fallback). |
| `site_info` | `site` | — | Detailed site record + health summary. |
| `site_action` | `site`, `action` (`start`\|`stop`) | — | Start or stop a local site. |
| `site_logs` | `site` | `type`, `lines`, `filter` | Tail site `access`, `error`, or `php` logs. |
| `list_databases` | — | — | List MariaDB & per-site SQLite databases. |
| `query_database` | `sql` | `database`, `site` | Run SQL against MariaDB or SQLite. |
| `db_health` | `database` or `site` | — | Table sizes, integrity check, fragmentation & WP bloat stats. |
| `wp_info` | `site` | — | WordPress core, DB, theme & plugin overview. |
| `wp_security_check` | `site` | — | WordPress hardening audit. |
| `wp_vuln_scan` | `site` | — | Live CVE/vulnerability scan for core, plugins & themes. |
| `wp_debug_log` | `site` | `lines` | Read recent lines from `wp-content/debug.log`. |
| `wp_cli` | `site`, `command` | — | Execute WP-CLI command against a local WordPress site. |

---

## 5. Cloud CLI (`panel/cli`) & Cloud MCP (`panel/mcp`)

When managing remote Linux DockPanel servers:

### Cloud CLI (`panel/cli`)
Pass `-o json` / `--output json` for structured output:
- `dockpanel status -o json` — server CPU, memory, disk, uptime
- `dockpanel sites [-f <substr>] -o json` / `sites info <domain>` / `sites create <domain> --runtime <static|php|proxy>` / `sites delete <domain>`
- `dockpanel db [-f <substr>] -o json` / `db create <name> --engine <mysql|mariadb|postgres> --port <p> --password-stdin`
- `dockpanel apps [-f <substr>] -o json` / `apps deploy` / `apps start|stop|restart|logs|remove`
- `dockpanel services -o json` / `dockpanel php` / `dockpanel ssl status|provision`
- `dockpanel logs -d <domain> -t <syslog|nginx|auth|php|mysql> -n 100 -o json`
- `dockpanel diagnose -o json` — multi-layer server diagnostics
- `dockpanel export` / `dockpanel apply <file.yaml> --dry-run` — Infrastructure-as-Code YAML workflow

### Cloud MCP (`panel/mcp`)
`dockpanel-mcp` exposes a **read-only Streamable HTTP MCP server** backed by panel API keys (all actions recorded in the panel security audit log). Key tool groups:
- **Sites & Apps:** `list_sites`, `get_site`, `list_apps`, `get_app_logs`, `get_app_stats`, `list_crons`, `list_site_backups`, `list_wordpress_sites`
- **Databases:** `list_databases`, `get_database_tables`
- **Fleet & Metrics:** `list_servers`, `get_server_metrics`, `get_fleet_dashboard`
- **Monitoring & Alerts:** `list_monitors`, `get_monitor_uptime`, `get_status_page`, `list_alerts`, `get_alerts_summary`, `list_on_call_schedules`, `list_escalation_policies`, `list_incidents`
- **Security & Audit:** `get_security_overview`, `get_security_audit_log`, `get_security_posture`
- **DNS, Backups, Mail, Logs & Ops:** `list_dns_zones`, `list_dns_records`, `get_backup_orchestrator_health`, `list_db_backups`, `get_mail_status`, `list_mail_domains`, `get_system_logs`, `list_activity`, `get_update_status`, `list_webhook_endpoints`, `list_git_deploys`, `list_stacks`, `list_users`, `get_settings`, `list_resellers`, `get_telemetry_stats`

---

## 6. End-to-End Agent Recipes

### Recipe A: Inspect & Fix a WordPress 500 Error Locally
```bash
dockpanel doctor --json
dockpanel sites info shop.test --json
dockpanel sites logs shop.test --type php --lines 100 --json
dockpanel wp shop.test debug-log --lines 100 --json
dockpanel wp shop.test plugins --json
dockpanel wp shop.test cli plugin deactivate faulty-plugin --json
```

### Recipe B: Safe Local URL Migration on WordPress
```bash
# 1. Inspect current DB health and export backup
dockpanel db health --site shop.test --json
dockpanel db dump shop_test_wp > shop_test_wp_before.sql

# 2. Dry-run search-replace (default)
dockpanel wp shop.test search-replace "http://shop.old" "https://shop.test" --json

# 3. Apply only after verifying table/row counts
dockpanel wp shop.test search-replace "http://shop.old" "https://shop.test" --apply --json
dockpanel wp shop.test cli cache flush --json
```

### Recipe C: Provision a Fresh Laravel Site & Run Migrations
```bash
dockpanel sites create api.test --runtime php --php 8.3 --preset laravel --cms laravel --json
dockpanel sites info api.test --json
cd ~/DockPanel/sites/api.test
dockpanel php auto -- artisan migrate --force
```

/** Shared Site interfaces used across pages (Sites, SiteDetail, Files, Databases, Backups, Crons, Logs, Terminal, WordPress). */

export interface SiteSummary {
  id: string;
  domain: string;
  runtime?: string;
  status?: string;
  ssl_enabled?: boolean;
  php_version?: string | null;
  php_preset?: string | null;
  is_wordpress?: boolean;
  root_path?: string | null;
  document_root?: string | null;
}

export interface SiteRecord {
  id: string;
  domain: string;
  runtime: string;
  status: string;
  proxy_port: number | null;
  php_version: string | null;
  php_preset?: string | null;
  is_wordpress?: boolean;
  ssl_enabled: boolean;
  ssl_cert_path?: string | null;
  ssl_key_path?: string | null;
  ssl_expiry: string | null;
  ssl_issuer?: string | null;
  root_path?: string | null;
  document_root?: string | null;
  php_memory_mb?: number | null;
  php_max_workers?: number | null;
  max_upload_mb?: number | null;
  app_command?: string | null;
  rate_limit?: number | null;
  max_upload_mb_nginx?: number | null;
  custom_nginx?: string | null;
  parent_site_id?: string | null;
  created_at: string;
  updated_at?: string;
}

export interface HardeningHistoryRow {
  check_name: string;
  status: string;
  details?: string | null;
  checked_at: string;
}

export interface WpSiteSummary {
  site_id: string;
  domain: string;
  wp_version: string;
  ssl_enabled?: boolean;
  update_available: boolean;
  vulns: number;
  critical_vulns: number;
  hardening_history?: HardeningHistoryRow[];
}

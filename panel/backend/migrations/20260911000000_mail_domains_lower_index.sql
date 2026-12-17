-- Speed up case-insensitive mail domain lookups in sites::metrics_overview
-- (`SELECT LOWER(domain) FROM mail_domains WHERE LOWER(domain) = ANY($1)`).
CREATE INDEX IF NOT EXISTS idx_mail_domains_lower_domain ON mail_domains (LOWER(domain));

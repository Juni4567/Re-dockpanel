-- Dedicated daily time-series table for backup storage growth tracking.
-- Replaces the 1,440/day inserts into system_logs (source = 'backup_storage')
-- so system_logs contains genuine operational events instead of periodic metrics.
CREATE TABLE IF NOT EXISTS backup_storage_metrics (
    recorded_date DATE PRIMARY KEY,
    total_bytes BIGINT NOT NULL,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- Backfill the last 30 days of historical daily readings from system_logs if present.
INSERT INTO backup_storage_metrics (recorded_date, total_bytes, recorded_at)
SELECT DISTINCT ON (DATE(created_at))
    DATE(created_at) AS recorded_date,
    message::BIGINT AS total_bytes,
    created_at AS recorded_at
FROM system_logs
WHERE source = 'backup_storage'
  AND created_at > NOW() - INTERVAL '30 days'
  AND message ~ '^[0-9]+$'
ORDER BY DATE(created_at), created_at DESC
ON CONFLICT (recorded_date) DO NOTHING;

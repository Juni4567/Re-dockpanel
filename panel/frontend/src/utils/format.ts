/** Format bytes to human-readable size (B, KB, MB, GB, TB). */
export function formatSize(bytes: number, zeroLabel = "0 B"): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return zeroLabel;
  const k = 1024;
  const sizes = ["B", "KB", "MB", "GB", "TB"];
  const i = Math.min(Math.floor(Math.log(bytes) / Math.log(k)), sizes.length - 1);
  return `${(bytes / Math.pow(k, i)).toFixed(i === 0 ? 0 : 1)} ${sizes[i]}`;
}

/** Alias for {@link formatSize} used by byte-oriented displays (mail, CDN, DB, storage). */
export function formatBytes(bytes: number, zeroLabel = "0 B"): string {
  return formatSize(bytes, zeroLabel);
}

/** Parse a timestamp safely, returning null for empty or invalid values. */
function parseValidDate(dateStr?: string | null): Date | null {
  if (!dateStr || typeof dateStr !== "string" || !dateStr.trim()) {
    return null;
  }
  const date = new Date(dateStr);
  return Number.isNaN(date.getTime()) ? null : date;
}

/** Format a date string as relative time (e.g., "5m ago", "2h ago"). */
export function timeAgo(dateStr?: string | null, fallback = "—"): string {
  const date = parseValidDate(dateStr);
  if (!date) return fallback;
  const seconds = Math.floor((Date.now() - date.getTime()) / 1000);

  if (seconds < 60) return "just now";
  if (seconds < 3600) return `${Math.floor(seconds / 60)}m ago`;
  if (seconds < 86400) return `${Math.floor(seconds / 3600)}h ago`;
  if (seconds < 604800) return `${Math.floor(seconds / 86400)}d ago`;
  return date.toLocaleDateString();
}

/** Format a date string to a consistent locale string. */
export function formatDate(
  dateStr?: string | null,
  options?: Intl.DateTimeFormatOptions,
  fallback = "—",
): string {
  const date = parseValidDate(dateStr);
  if (!date) return fallback;
  return date.toLocaleString(
    undefined,
    options ?? {
      year: "numeric",
      month: "short",
      day: "numeric",
      hour: "2-digit",
      minute: "2-digit",
    },
  );
}

/** Format bytes/sec to human-readable rate string. */
export function formatRate(bytesPerSec: number): string {
  if (!Number.isFinite(bytesPerSec) || bytesPerSec <= 0) return "0 B/s";
  if (bytesPerSec < 1024) return `${bytesPerSec.toFixed(0)} B/s`;
  if (bytesPerSec < 1024 * 1024) return `${(bytesPerSec / 1024).toFixed(1)} KB/s`;
  if (bytesPerSec < 1024 * 1024 * 1024) return `${(bytesPerSec / (1024 * 1024)).toFixed(1)} MB/s`;
  return `${(bytesPerSec / (1024 * 1024 * 1024)).toFixed(1)} GB/s`;
}

/** Format uptime in seconds to human-readable string. */
export function formatUptime(
  seconds?: number | null,
  opts?: { includeMinutesWithDays?: boolean; fallback?: string },
): string {
  if (seconds == null || !Number.isFinite(seconds) || seconds < 0) {
    return opts?.fallback ?? "—";
  }
  const d = Math.floor(seconds / 86400);
  const h = Math.floor((seconds % 86400) / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  if (d > 0) {
    return opts?.includeMinutesWithDays ? `${d}d ${h}h ${m}m` : `${d}d ${h}h`;
  }
  if (h > 0) return `${h}h ${m}m`;
  return `${m}m`;
}

/** Validate that a URL uses http(s) before rendering in <a href>. */
export function safeHttpUrl(url?: string | null): string | undefined {
  if (!url) return undefined;
  const trimmed = url.trim();
  if (/^https?:\/\//i.test(trimmed)) return trimmed;
  return undefined;
}

/** Validate that an external URL strictly uses https:// with a valid hostname before rendering. */
export function safeHttpsUrl(url?: string | null): string | null {
  if (!url) return null;
  const trimmed = url.trim();
  return /^https:\/\/[a-z0-9.-]+\//i.test(trimmed) ? trimmed : null;
}

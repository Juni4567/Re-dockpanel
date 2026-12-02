import { useEffect, useState, FormEvent } from "react";
import { api } from "../api";
import { isDesktopApp } from "../utils/desktop";
import { formatSize } from "../utils/format";

export interface CloneSitePreview {
  source_domain: string;
  files_bytes: number;
  db_type: string | null;
  source_db: string | null;
  db_bytes: number;
  mariadb_running: boolean;
  available_disk_bytes: number | null;
  suggested_domain: string;
  suggested_db_name: string | null;
}

export interface CloneSiteSummary {
  files_copied: number;
  bytes_copied: number;
  db_mode: string;
  db_type: string | null;
  source_db: string | null;
  target_db: string | null;
  urls_rewritten: number;
  warnings: string[];
}

export interface CloneSiteResponse {
  id?: string;
  site_id?: string;
  domain: string;
  clone_summary?: CloneSiteSummary;
}

export interface CloneSiteModalProps {
  isOpen: boolean;
  onClose: () => void;
  siteId: string;
  domain: string;
  onCloned: (res: CloneSiteResponse) => void;
}

export function deriveTargetDbPreview(targetDomain: string, suffix = "wp"): string {
  const clean = targetDomain
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "_")
    .replace(/_+/g, "_")
    .replace(/^_+|_+$/g, "");
  const base = (clean || "site").slice(0, 52).replace(/_+$/, "") || "site";
  return suffix ? `${base}_${suffix}` : base;
}

export default function CloneSiteModal({
  isOpen,
  onClose,
  siteId,
  domain,
  onCloned,
}: CloneSiteModalProps) {
  const desktop = isDesktopApp();
  const [targetDomain, setTargetDomain] = useState(`clone-${domain}`);
  const [dbMode, setDbMode] = useState<"clone" | "fresh" | "none">("clone");
  const [rewriteUrls, setRewriteUrls] = useState(true);
  const [skipCaches, setSkipCaches] = useState(true);
  const [customDbName, setCustomDbName] = useState("");
  const [preview, setPreview] = useState<CloneSitePreview | null>(null);
  const [previewLoading, setPreviewLoading] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => {
    if (!isOpen) return;
    setTargetDomain(`clone-${domain}`);
    setDbMode("clone");
    setRewriteUrls(true);
    setSkipCaches(true);
    setCustomDbName("");
    setError("");
    if (!desktop) {
      setPreview(null);
      return;
    }
    setPreviewLoading(true);
    api
      .get<CloneSitePreview>(`/sites/${siteId}/clone-preview`)
      .then((res) => {
        setPreview(res);
        if (res?.suggested_domain) {
          setTargetDomain(res.suggested_domain);
        }
      })
      .catch(() => setPreview(null))
      .finally(() => setPreviewLoading(false));
  }, [isOpen, siteId, domain, desktop]);

  if (!isOpen) return null;

  const autoDbName = deriveTargetDbPreview(targetDomain);
  const hasMariaDb = preview?.db_type === "mariadb";
  const hasSqlite = preview?.db_type === "sqlite";
  const mariaDownWarning =
    desktop && hasMariaDb && !preview?.mariadb_running && dbMode !== "none";

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    const cleanDomain = targetDomain.trim().toLowerCase();
    if (!cleanDomain) {
      setError("Target domain is required");
      return;
    }
    setSubmitting(true);
    setError("");
    try {
      const payload = desktop
        ? {
            domain: cleanDomain,
            db_mode: dbMode,
            rewrite_urls: rewriteUrls,
            skip_caches: skipCaches,
            ...(customDbName.trim() ? { custom_db_name: customDbName.trim() } : {}),
          }
        : { domain: cleanDomain };

      const res = await api.post<CloneSiteResponse>(`/sites/${siteId}/clone`, payload);
      onCloned(res);
      onClose();
    } catch (err) {
      setError(err instanceof Error ? err.message : "Clone failed");
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 p-4">
      <div className="bg-dark-800 border border-dark-500 rounded-xl shadow-2xl max-w-lg w-full overflow-hidden">
        <div className="px-6 py-4 border-b border-dark-600 flex items-center justify-between">
          <div>
            <h2 className="text-base font-semibold text-dark-50">Clone Website</h2>
            <p className="text-xs text-dark-300 mt-0.5 font-mono">{domain}</p>
          </div>
          <button
            type="button"
            disabled={submitting}
            onClick={onClose}
            className="text-dark-300 hover:text-dark-50 p-1 rounded disabled:opacity-40"
            aria-label="Close clone dialog"
          >
            <svg className="w-5 h-5" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
              <path strokeLinecap="round" strokeLinejoin="round" d="M6 18 18 6M6 6l12 12" />
            </svg>
          </button>
        </div>

        <form onSubmit={handleSubmit} className="p-6 space-y-4">
          {desktop && (
            <div className="rounded-lg bg-dark-900 border border-dark-600 px-3.5 py-2.5 text-xs space-y-1">
              {previewLoading ? (
                <p className="text-dark-300">Inspecting site files &amp; database...</p>
              ) : preview ? (
                <>
                  <div className="flex items-center justify-between text-dark-200">
                    <span>Site files</span>
                    <span className="font-mono text-dark-100">{formatSize(preview.files_bytes)}</span>
                  </div>
                  <div className="flex items-center justify-between text-dark-200">
                    <span>Detected database</span>
                    {preview.source_db ? (
                      <span className="font-mono text-dark-100">
                        {preview.source_db} ({preview.db_type?.toUpperCase()} &middot; {formatSize(preview.db_bytes)})
                      </span>
                    ) : (
                      <span className="text-dark-300">None detected (files/config only)</span>
                    )}
                  </div>
                  {preview.available_disk_bytes !== null && (
                    <div className="flex items-center justify-between text-dark-300">
                      <span>Free disk space</span>
                      <span className="font-mono">{formatSize(preview.available_disk_bytes)}</span>
                    </div>
                  )}
                </>
              ) : (
                <p className="text-dark-300">Full independent clone with database isolation.</p>
              )}
            </div>
          )}

          <div>
            <label className="block text-xs font-medium text-dark-200 mb-1.5">
              Target Domain
            </label>
            <input
              type="text"
              value={targetDomain}
              onChange={(e) => setTargetDomain(e.target.value)}
              disabled={submitting}
              autoFocus
              placeholder={`clone-${domain}`}
              className="w-full px-3 py-2 bg-dark-900 border border-dark-500 rounded-lg text-sm font-mono text-dark-100 focus:ring-2 focus:ring-accent-500 outline-none disabled:opacity-60"
            />
          </div>

          {desktop && (
            <>
              <div className="space-y-2">
                <label className="block text-xs font-medium text-dark-200">
                  Database Isolation Mode
                </label>
                <div className="grid grid-cols-1 gap-2">
                  {[
                    {
                      id: "clone" as const,
                      title: "Clone & Isolate Database (Recommended)",
                      desc: hasSqlite
                        ? "Copies SQLite file independently and rewrites domain URLs."
                        : "Duplicates all tables into a dedicated MariaDB database and updates config so deleting either site never touches the other.",
                    },
                    {
                      id: "fresh" as const,
                      title: "Fresh Empty Database",
                      desc: "Creates a clean empty database and points wp-config.php / .env to it.",
                    },
                    {
                      id: "none" as const,
                      title: "Files Only",
                      desc: "Copies only files. Delete safety guard still prevents dropping shared parent DBs.",
                    },
                  ].map((opt) => (
                    <label
                      key={opt.id}
                      className={`flex items-start gap-2.5 p-2.5 rounded-lg border cursor-pointer transition-colors ${
                        dbMode === opt.id
                          ? "border-rust-500/60 bg-rust-500/10"
                          : "border-dark-600 bg-dark-900/60 hover:border-dark-500"
                      }`}
                    >
                      <input
                        type="radio"
                        name="clone-db-mode"
                        checked={dbMode === opt.id}
                        disabled={submitting}
                        onChange={() => setDbMode(opt.id)}
                        className="mt-0.5 accent-rust-500"
                      />
                      <div className="text-xs">
                        <div className="font-medium text-dark-100">{opt.title}</div>
                        <div className="text-dark-300 mt-0.5">{opt.desc}</div>
                      </div>
                    </label>
                  ))}
                </div>
              </div>

              {dbMode !== "none" && hasMariaDb && (
                <div>
                  <label className="block text-xs font-medium text-dark-200 mb-1">
                    Target Database Name{" "}
                    <span className="text-dark-400 font-normal">(optional, auto: {autoDbName})</span>
                  </label>
                  <input
                    type="text"
                    value={customDbName}
                    onChange={(e) => setCustomDbName(e.target.value)}
                    disabled={submitting}
                    placeholder={autoDbName}
                    className="w-full px-3 py-1.5 bg-dark-900 border border-dark-500 rounded-lg text-xs font-mono text-dark-100 focus:ring-2 focus:ring-accent-500 outline-none disabled:opacity-60"
                  />
                </div>
              )}

              <div className="space-y-2 pt-1">
                <label className="flex items-start gap-2.5 text-xs text-dark-200 cursor-pointer">
                  <input
                    type="checkbox"
                    checked={rewriteUrls}
                    disabled={submitting}
                    onChange={(e) => setRewriteUrls(e.target.checked)}
                    className="mt-0.5 rounded accent-rust-500"
                  />
                  <span>
                    <span className="font-medium text-dark-100">
                      Rewrite domain &amp; URLs across database and config
                    </span>
                    <span className="block text-dark-300">
                      Updates serialized PHP lengths, JSON URLs, wp_options (siteurl/home), wp-config.php, .env, and .htaccess.
                    </span>
                  </span>
                </label>
                <label className="flex items-start gap-2.5 text-xs text-dark-200 cursor-pointer">
                  <input
                    type="checkbox"
                    checked={skipCaches}
                    disabled={submitting}
                    onChange={(e) => setSkipCaches(e.target.checked)}
                    className="mt-0.5 rounded accent-rust-500"
                  />
                  <span>
                    <span className="font-medium text-dark-100">
                      Skip cache, log &amp; temporary bloat during file copy
                    </span>
                    <span className="block text-dark-300">
                      Excludes wp-content/cache, LiteSpeed/WP-Rocket caches, framework logs, and .tmp files while preserving all themes, plugins, and uploads.
                    </span>
                  </span>
                </label>
              </div>
            </>
          )}

          {mariaDownWarning && (
            <div className="px-3 py-2 rounded-lg bg-warn-500/10 border border-warn-500/30 text-xs text-warn-300">
              Local MariaDB is currently stopped. Start MariaDB first (or choose Files Only) so the database can be cloned &amp; isolated.
            </div>
          )}

          {error && (
            <div className="px-3 py-2 rounded-lg bg-danger-500/10 border border-danger-500/30 text-xs text-danger-400">
              {error}
            </div>
          )}

          <div className="flex items-center justify-end gap-2 pt-2 border-t border-dark-600">
            <button
              type="button"
              disabled={submitting}
              onClick={onClose}
              className="px-4 py-2 bg-dark-700 text-dark-200 rounded-lg text-xs font-medium hover:bg-dark-600 disabled:opacity-50"
            >
              Cancel
            </button>
            <button
              type="submit"
              disabled={submitting || !targetDomain.trim() || mariaDownWarning}
              className="px-4 py-2 bg-rust-500 text-white rounded-lg text-xs font-medium hover:bg-rust-600 disabled:opacity-50"
            >
              {submitting ? "Cloning Files & DB..." : "Create Independent Clone"}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}

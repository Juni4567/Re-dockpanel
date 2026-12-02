import { useState, useEffect, useCallback } from "react";
import { api, ApiError } from "../api";
import DirectoryDbSelector, { type DetectedDbFile } from "./DirectoryDbSelector";
import { MEMORY_LIMIT_OPTIONS } from "./DiscoveredFoldersPanel";
import ProvisionLog, { ProvisionCompatMeta } from "./ProvisionLog";
import ConfirmDialog from "./ConfirmDialog";
import { showGlobalNotification } from "../context/NotificationContext";
import { isDesktopApp, pickDefaultSourceUrl, deriveDbNameFromDomain } from "../utils/desktop";

export interface DatabaseImportPanelProps {
  siteId: string;
  domain: string;
  isWordPress: boolean;
  targetUrl?: string;
  initialDetectedDbs?: DetectedDbFile[];
  initialOtherDbs?: DetectedDbFile[];
  initialSiteDir?: string;
  initialSitesRootDir?: string;
  onImported?: () => void | Promise<void>;
  compact?: boolean;
}

/**
 * Reusable panel for importing or replacing a site's database (with automatic
 * URL reference & PHP serialized-length replacement on WordPress sites) without
 * deleting and re-importing the website.
 */
export default function DatabaseImportPanel({
  siteId,
  domain,
  isWordPress,
  targetUrl,
  initialDetectedDbs,
  initialOtherDbs,
  initialSiteDir = "",
  initialSitesRootDir = "",
  onImported,
  compact = false,
}: DatabaseImportPanelProps) {
  const desktop = isDesktopApp();
  const [detectedDbs, setDetectedDbs] = useState<DetectedDbFile[]>(initialDetectedDbs || []);
  const [otherDbs, setOtherDbs] = useState<DetectedDbFile[]>(initialOtherDbs || []);
  const [siteDir, setSiteDir] = useState(initialSiteDir);
  const [sitesRootDir, setSitesRootDir] = useState(initialSitesRootDir);
  const [scanning, setScanning] = useState(false);

  const [selectedLocalDb, setSelectedLocalDb] = useState<DetectedDbFile | null>(
    () => initialDetectedDbs?.[0] || null
  );
  const [uploadFile, setUploadFile] = useState<File | null>(null);
  const [sourceUrl, setSourceUrl] = useState<string>(() =>
    initialDetectedDbs?.[0]?.detected_site_url ||
    (initialDetectedDbs ? pickDefaultSourceUrl(undefined, initialDetectedDbs[0]?.detected_site_url, domain) : "")
  );
  const [sourceUrlEdited, setSourceUrlEdited] = useState(false);
  const [targetDomainOverride, setTargetDomainOverride] = useState<string>(domain);
  const [renameDbToDomain, setRenameDbToDomain] = useState<boolean>(false);
  const [dbNameOverride, setDbNameOverride] = useState("");
  const [dbNameEdited, setDbNameEdited] = useState(false);
  const [memoryLimitMb, setMemoryLimitMb] = useState<number>(1024);
  const [importing, setImporting] = useState(false);
  const [sseUrl, setSseUrl] = useState<string | null>(null);
  const [compatPrompt, setCompatPrompt] = useState<{
    error: string;
    fixes: string[];
    targetVersion?: string;
  } | null>(null);

  const refreshDetectedDbs = useCallback(async () => {
    if (!desktop || !siteId) return;
    setScanning(true);
    try {
      const res = await api.post<{
        dir?: string;
        sites_dir?: string;
        files?: DetectedDbFile[];
        sites_dir_files?: DetectedDbFile[];
      }>("/desktop/scan-db-files", { site_id: siteId });
      if (res?.dir) setSiteDir(res.dir);
      if (res?.sites_dir) setSitesRootDir(res.sites_dir);
      if (Array.isArray(res?.files)) setDetectedDbs(res.files);
      if (Array.isArray(res?.sites_dir_files)) setOtherDbs(res.sites_dir_files);
    } catch {
      // Non-fatal; manual upload or folder browse still works
    } finally {
      setScanning(false);
    }
  }, [desktop, siteId]);

  useEffect(() => {
    if (desktop && siteId && initialDetectedDbs === undefined) {
      refreshDetectedDbs();
    }
  }, [desktop, siteId, initialDetectedDbs, refreshDetectedDbs]);

  const cleanTargetDomain = targetDomainOverride
    .trim()
    .replace(/^https?:\/\//i, "")
    .replace(/^\/\//, "")
    .split("/")[0];
  const effectiveTargetUrl = (() => {
    if (cleanTargetDomain && cleanTargetDomain.toLowerCase() !== domain.toLowerCase()) {
      const scheme = targetUrl?.startsWith("http://") ? "http" : "https";
      return `${scheme}://${cleanTargetDomain}`;
    }
    return targetUrl || `https://${domain}`;
  })();

  const handleTargetDomainChange = (val: string) => {
    setTargetDomainOverride(val);
    if (!dbNameEdited) {
      const baseName = isWordPress ? `${domain}_wp` : domain;
      const derived = deriveDbNameFromDomain(baseName, val);
      setDbNameOverride(derived);
      if (derived && val.trim() && val.trim().toLowerCase() !== domain.toLowerCase()) {
        setRenameDbToDomain(true);
      }
    }
  };

  const handleSelectLocalDb = (dbItem: DetectedDbFile | null) => {
    setSelectedLocalDb(dbItem);
    if (dbItem) {
      setUploadFile(null);
      if (!sourceUrlEdited) {
        setSourceUrl(
          dbItem.detected_site_url ||
            pickDefaultSourceUrl(undefined, dbItem.detected_site_url, domain) ||
            ""
        );
      }
    }
  };

  const handleImportDatabase = async (applyCompatFixes = false) => {
    if (!siteId || (!selectedLocalDb && !uploadFile)) return;
    setImporting(true);
    setSseUrl(null);
    try {
      let basePayload: Record<string, unknown>;
      if (uploadFile) {
        const contentBase64 = await new Promise<string>((resolve, reject) => {
          const reader = new FileReader();
          reader.onload = () => {
            const raw = typeof reader.result === "string" ? reader.result : "";
            const idx = raw.indexOf(",");
            resolve(idx >= 0 ? raw.slice(idx + 1) : raw);
          };
          reader.onerror = () => reject(new Error("Failed reading database file"));
          reader.readAsDataURL(uploadFile);
        });
        basePayload = {
          filename: uploadFile.name,
          content_base64: contentBase64,
        };
      } else {
        basePayload = {
          filename: selectedLocalDb!.name,
          local_path: selectedLocalDb!.path,
        };
      }

      const payload: Record<string, unknown> = {
        ...basePayload,
        memory_limit_mb: memoryLimitMb,
        apply_compat_fixes: applyCompatFixes,
        stream: true,
      };

      if (isWordPress) {
        payload.target_url = effectiveTargetUrl;
        if (cleanTargetDomain) {
          payload.target_domain = cleanTargetDomain;
        }
        if (sourceUrl.trim()) {
          payload.source_url = sourceUrl.trim();
        }
        if (renameDbToDomain && dbNameOverride.trim()) {
          payload.db_name = dbNameOverride.trim();
          payload.rename_db = true;
        }
      } else {
        if (sourceUrl.trim()) {
          payload.source_domain = sourceUrl.trim();
        }
        if (cleanTargetDomain) {
          payload.target_domain = cleanTargetDomain;
        }
        if (renameDbToDomain) {
          payload.rename_db = true;
        }
        if (dbNameOverride.trim()) {
          payload.db_name = dbNameOverride.trim();
        }
      }

      const endpoint = isWordPress
        ? `/sites/${siteId}/wordpress/import-database`
        : `/sites/${siteId}/import-database`;

      const res = await api.post<{ ok?: boolean; sse_url?: string }>(endpoint, payload);
      if (res?.sse_url) {
        setSseUrl(res.sse_url);
      } else {
        showGlobalNotification("success", `Database imported cleanly for ${domain}`, "Database Imported", undefined, {
          category: "site",
          target: domain,
          dedupeKey: `wp-import-db:${domain}`,
        });
        await onImported?.();
      }
    } catch (e) {
      const body = e instanceof ApiError ? (e.body as Record<string, unknown>) : null;
      if (body?.requires_compat_confirm) {
        setCompatPrompt({
          error:
            (body.error as string) ||
            (e instanceof Error ? e.message : "Database compatibility confirmation required"),
          fixes: Array.isArray(body.compat_fixes) ? (body.compat_fixes as string[]) : [],
          targetVersion: typeof body.target_version === "string" ? body.target_version : undefined,
        });
      } else {
        showGlobalNotification(
          "error",
          e instanceof Error ? e.message : "Failed importing database",
          "Database Import Failed",
          undefined,
          { category: "site", target: domain }
        );
      }
    } finally {
      setImporting(false);
    }
  };

  return (
    <div className={compact ? "space-y-2.5" : "space-y-3"}>
      <div className="flex items-start justify-between gap-2 flex-wrap">
        <div>
          <h3 className="text-sm font-semibold text-dark-100">
            Import / Replace Database
          </h3>
          <p className="text-xs text-dark-300 mt-0.5">
            {isWordPress
              ? `Import another .sql, .sql.gz, .zip, or .sqlite dump and rewrite URL references to ${effectiveTargetUrl} automatically.`
              : "Import or replace a database dump from your computer or project subdirectories."}
          </p>
        </div>
        {desktop && (
          <button
            type="button"
            disabled={scanning || importing}
            onClick={refreshDetectedDbs}
            className="px-2.5 py-1 rounded bg-dark-700 hover:bg-dark-600 border border-dark-600 text-[11px] font-mono text-dark-200 disabled:opacity-50"
          >
            {scanning ? "Scanning..." : "Rescan Folders"}
          </button>
        )}
      </div>

      <div className="flex items-center gap-2 flex-wrap">
        <input
          type="file"
          accept=".sql,.gz,.sql.gz,.zip,.sqlite,.db"
          disabled={importing}
          onChange={(e) => {
            const f = e.target.files?.[0] || null;
            setUploadFile(f);
            if (f) {
              setSelectedLocalDb(null);
            }
          }}
          className="text-xs text-dark-300 file:mr-2.5 file:py-1 file:px-2.5 file:rounded-md file:border file:border-dark-600 file:text-xs file:font-medium file:bg-dark-700 file:text-dark-100 hover:file:bg-dark-600"
        />
        {uploadFile && (
          <span className="text-[11px] font-mono text-emerald-300">
            {uploadFile.name}
          </span>
        )}
      </div>

      {(desktop || detectedDbs.length > 0 || otherDbs.length > 0) && (
        <DirectoryDbSelector
          detectedDbFiles={detectedDbs}
          otherDirectoryDbFiles={otherDbs}
          selectedLocalDb={selectedLocalDb}
          uploadedFile={uploadFile}
          siteId={siteId}
          siteDir={siteDir}
          sitesRootDir={sitesRootDir}
          disabled={importing}
          onSelectLocalDb={handleSelectLocalDb}
        />
      )}

      {(selectedLocalDb || uploadFile) && (
        <div className="space-y-2 pt-1">
          <div className="flex flex-wrap items-center gap-2">
            <input
              type="text"
              value={sourceUrl}
              onChange={(e) => {
                setSourceUrl(e.target.value);
                setSourceUrlEdited(true);
              }}
              placeholder={isWordPress ? "Source URL / domain (auto-detected if blank)" : "Current / source domain (optional)"}
              className="flex-1 min-w-[180px] px-2.5 py-1.5 bg-dark-900 border border-dark-600 rounded text-xs font-mono text-dark-100 focus:outline-none focus:border-accent-500"
            />
            <input
              type="text"
              value={targetDomainOverride}
              onChange={(e) => handleTargetDomainChange(e.target.value)}
              placeholder={`Target domain (default: ${domain})`}
              className="flex-1 min-w-[180px] px-2.5 py-1.5 bg-dark-900 border border-dark-600 rounded text-xs font-mono text-dark-100 focus:outline-none focus:border-accent-500"
            />
          </div>

          <div className="flex flex-wrap items-center gap-2">
            <label className="flex items-center gap-1.5 text-xs text-dark-200 cursor-pointer">
              <input
                type="checkbox"
                checked={renameDbToDomain}
                onChange={(e) => {
                  const checked = e.target.checked;
                  setRenameDbToDomain(checked);
                  if (checked && !dbNameOverride && cleanTargetDomain) {
                    const baseName = isWordPress ? `${domain}_wp` : domain;
                    setDbNameOverride(deriveDbNameFromDomain(baseName, cleanTargetDomain));
                  }
                }}
                className="rounded border-dark-600 text-rust-500 focus:ring-0 bg-dark-900"
              />
              Rename DB to match domain
            </label>

            {(renameDbToDomain || !isWordPress) && (
              <input
                type="text"
                value={dbNameOverride}
                onChange={(e) => {
                  setDbNameOverride(e.target.value);
                  setDbNameEdited(true);
                }}
                placeholder="Database name override (optional)"
                className="flex-1 min-w-[180px] px-2.5 py-1.5 bg-dark-900 border border-dark-600 rounded text-xs font-mono text-dark-100 focus:outline-none focus:border-accent-500"
              />
            )}

            <select
              value={memoryLimitMb}
              onChange={(e) => setMemoryLimitMb(parseInt(e.target.value, 10))}
              className="px-2.5 py-1.5 bg-dark-900 border border-dark-600 rounded text-xs font-mono text-dark-100 focus:outline-none focus:border-accent-500"
            >
              {MEMORY_LIMIT_OPTIONS.map((opt) => (
                <option key={opt.value} value={opt.value}>
                  {`Memory: ${opt.label}`}
                </option>
              ))}
            </select>

            <button
              type="button"
              disabled={importing}
              onClick={() => handleImportDatabase(false)}
              className="px-3.5 py-1.5 rounded bg-rust-500 hover:bg-rust-600 text-white text-xs font-medium disabled:opacity-50"
            >
              {importing ? "Importing..." : "Import Selected Database"}
            </button>
          </div>
        </div>
      )}

      {sseUrl && (
        <ProvisionLog
          sseUrl={sseUrl}
          title={`Importing Database for ${domain}...`}
          defaultShowLogs={true}
          onComplete={(ok, errDetail, compatMeta: ProvisionCompatMeta | undefined) => {
            if (ok === false && compatMeta?.requiresCompatConfirm) {
              setCompatPrompt({
                error: compatMeta.errorDetail || errDetail || "Compatibility fixes required",
                fixes: compatMeta.compatFixes || [],
                targetVersion: compatMeta.targetVersion,
              });
              return;
            }
            if (ok !== false) {
              onImported?.();
            }
          }}
          onDismiss={() => setSseUrl(null)}
        />
      )}

      {compatPrompt && (
        <ConfirmDialog
          title="Database Compatibility Adjustment Required"
          label={`Error on target server${compatPrompt.targetVersion ? ` (${compatPrompt.targetVersion})` : ""}: ${compatPrompt.error}`}
          consequences={[
            ...compatPrompt.fixes,
            "Applies ONLY when importing to match local MariaDB. Source dump remains untouched.",
          ]}
          confirmLabel="Apply Fixes & Re-Import"
          onConfirm={() => {
            setCompatPrompt(null);
            handleImportDatabase(true);
          }}
          onCancel={() => setCompatPrompt(null)}
        />
      )}
    </div>
  );
}

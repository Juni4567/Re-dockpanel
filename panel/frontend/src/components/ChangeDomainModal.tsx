import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import { api, ApiError } from "../api";
import { showGlobalNotification } from "../context/NotificationContext";
import Modal from "./Modal";

export interface ChangeDomainSite {
  id: string;
  domain: string;
  ssl_enabled?: boolean;
}

export interface RenamePreflightImpacts {
  backups_count?: number;
  logs_count?: number;
  mail_count?: number;
  has_password_protection?: boolean;
  active_tunnel?: boolean;
  active_bg_processes?: number;
  has_vscode_launch?: boolean;
  crons_count?: number;
  mail_domains_count?: number;
  dns_zones_count?: number;
  cdn_zones_count?: number;
  has_waf_modsec?: boolean;
  has_redirects?: boolean;
  has_wp_hardening?: boolean;
  has_fastcgi_cache?: boolean;
  has_systemd_unit?: boolean;
  has_sftp_chroot?: boolean;
  has_wp_auto_update_cron?: boolean;
  is_staging_site?: boolean;
  monitors_with_custom_paths?: number;
  ssl_challenge?: string | null;
  ssl_cert_subject?: string | null;
}

export interface RenamePreflightResult {
  valid: boolean;
  current_domain: string;
  normalized_domain: string;
  is_custom_root: boolean;
  default_move_directory: boolean;
  wordpress_detected: boolean;
  is_multisite: boolean;
  env_file_detected: boolean;
  ssl_enabled: boolean;
  blockers: string[];
  warnings: string[];
  impacts: RenamePreflightImpacts;
}

export interface RenameStepRecord {
  step: string;
  status: string;
  detail: string;
}

export interface RenameDomainResponse {
  id?: string;
  domain?: string;
  old_domain?: string;
  new_domain?: string;
  ssl_enabled?: boolean;
  steps?: RenameStepRecord[];
  backup_filename?: string | null;
  warnings?: string[];
  ssl_status?: string;
}

export interface RenameErrorDetails {
  message: string;
  rolledBack?: boolean;
  rollbackErrors: string[];
  steps: RenameStepRecord[];
}

export interface ImpactChecklistItem {
  key: string;
  label: string;
  detail: string;
  active: boolean;
}

export interface ChangeDomainModalProps {
  isOpen: boolean;
  onClose: () => void;
  site: ChangeDomainSite;
  isDesktop: boolean;
  onRenamed: () => Promise<void> | void;
  activePort?: number | null;
  sslPort?: number | null;
}

export function normalizeDomainInput(raw: string): string {
  return raw.trim().toLowerCase();
}

export function canConfirmRename(confirmInput: string, expectedDomain: string): boolean {
  const expected = normalizeDomainInput(expectedDomain);
  return Boolean(expected) && normalizeDomainInput(confirmInput) === expected;
}

export function buildNewDomainUrl(
  domain: string,
  isDesktop: boolean,
  sslEnabled: boolean,
  activePort?: number | null,
  sslPort?: number | null
): string {
  const protocol = sslEnabled ? "https" : "http";
  const targetPort = sslEnabled ? sslPort : activePort;
  const portSuffix =
    isDesktop && targetPort && targetPort !== 80 && targetPort !== 443 ? `:${targetPort}` : "";
  return `${protocol}://${domain}${portSuffix}`;
}

export function buildRenamePayload(params: {
  newDomain: string;
  isDesktop: boolean;
  createBackup: boolean;
  moveDirectory: boolean;
  rewriteUrls: boolean;
  sslEnabled: boolean;
  regenerateSsl: boolean;
  reissueSsl: boolean;
  addOldDomainRedirect: boolean;
}): Record<string, unknown> {
  if (params.isDesktop) {
    return {
      new_domain: params.newDomain,
      create_backup: params.createBackup,
      move_directory: params.moveDirectory,
      rewrite_urls: params.rewriteUrls,
      ...(params.sslEnabled ? { regenerate_ssl: params.regenerateSsl } : {}),
    };
  }
  return {
    new_domain: params.newDomain,
    create_backup: params.createBackup,
    move_directory: params.moveDirectory,
    rewrite_urls: params.rewriteUrls,
    ...(params.sslEnabled ? { reissue_ssl: params.reissueSsl } : {}),
    add_old_domain_redirect: params.addOldDomainRedirect,
  };
}

export function extractRollbackInfo(err: unknown): RenameErrorDetails {
  if (err instanceof ApiError && err.body && typeof err.body === "object") {
    const body = err.body as Record<string, unknown>;
    const message =
      (typeof body.error === "string" && body.error.trim()) ||
      err.message ||
      "Failed to change site domain";
    const rolledBack = typeof body.rolled_back === "boolean" ? body.rolled_back : undefined;
    const rollbackErrors: string[] = [];
    if (Array.isArray(body.rollback_errors)) {
      for (const item of body.rollback_errors) {
        if (typeof item === "string" && item.trim()) rollbackErrors.push(item);
      }
    }
    if (typeof body.rollback_error === "string" && body.rollback_error.trim()) {
      rollbackErrors.push(body.rollback_error);
    }
    const steps: RenameStepRecord[] = [];
    if (Array.isArray(body.steps)) {
      for (const item of body.steps) {
        if (item && typeof item === "object") {
          const rec = item as Record<string, unknown>;
          steps.push({
            step: typeof rec.step === "string" ? rec.step : "step",
            status: typeof rec.status === "string" ? rec.status : "error",
            detail: typeof rec.detail === "string" ? rec.detail : "",
          });
        }
      }
    }
    return { message, rolledBack, rollbackErrors, steps };
  }
  return {
    message: err instanceof Error ? err.message : "Failed to change site domain",
    rollbackErrors: [],
    steps: [],
  };
}

export function buildImpactChecklist(
  preflight: RenamePreflightResult,
  isDesktop: boolean
): ImpactChecklistItem[] {
  const imp = preflight.impacts || {};
  const items: ImpactChecklistItem[] = [
    {
      key: "vhost",
      label: isDesktop ? "Hosts & local router" : "Nginx vhost & site config",
      detail: `${preflight.current_domain} -> ${preflight.normalized_domain}`,
      active: true,
    },
    {
      key: "backups",
      label: "Backups",
      detail: `${imp.backups_count ?? 0} archive(s) carried & re-indexed`,
      active: (imp.backups_count ?? 0) > 0,
    },
    {
      key: "ssl",
      label: "SSL / HTTPS",
      detail: preflight.ssl_enabled
        ? isDesktop
          ? "Local certificate configured"
          : imp.ssl_cert_subject
            ? `Enabled (${imp.ssl_cert_subject})`
            : "Enabled"
        : "Not enabled",
      active: preflight.ssl_enabled,
    },
    {
      key: "urls",
      label: "WP / Laravel URLs",
      detail:
        preflight.wordpress_detected && preflight.env_file_detected
          ? `WordPress${preflight.is_multisite ? " (Multisite)" : ""} & .env detected`
          : preflight.wordpress_detected
            ? `WordPress${preflight.is_multisite ? " (Multisite)" : ""} detected`
            : preflight.env_file_detected
              ? ".env file detected"
              : "None detected",
      active: preflight.wordpress_detected || preflight.env_file_detected,
    },
    {
      key: "password",
      label: "Password protection",
      detail: imp.has_password_protection ? "htpasswd / auth paths updated" : "Not configured",
      active: Boolean(imp.has_password_protection),
    },
  ];

  if (isDesktop || imp.logs_count !== undefined) {
    const logsCount = imp.logs_count ?? 0;
    items.push({
      key: "logs",
      label: "Logs",
      detail: `${logsCount} log file(s)`,
      active: logsCount > 0,
    });
  }

  if (!isDesktop || imp.has_sftp_chroot !== undefined) {
    items.push({
      key: "sftp",
      label: "SFTP",
      detail: imp.has_sftp_chroot ? "Chroot mount & home updated" : "Not enabled",
      active: Boolean(imp.has_sftp_chroot),
    });
  }

  if (!isDesktop || imp.has_systemd_unit !== undefined) {
    items.push({
      key: "systemd",
      label: "Systemd",
      detail: imp.has_systemd_unit ? "App service unit migrated" : "No app unit",
      active: Boolean(imp.has_systemd_unit),
    });
  }

  if (!isDesktop || imp.crons_count !== undefined || imp.has_wp_auto_update_cron) {
    const cronsCount = imp.crons_count ?? 0;
    const hasAuto = Boolean(imp.has_wp_auto_update_cron);
    items.push({
      key: "crons",
      label: "Crons",
      detail:
        cronsCount > 0 || hasAuto
          ? `${cronsCount} scheduled job(s)${hasAuto ? " + WP auto-update cron" : ""}`
          : "0 jobs",
      active: cronsCount > 0 || hasAuto,
    });
  }

  if (isDesktop || imp.mail_count !== undefined) {
    const mailCount = imp.mail_count ?? 0;
    items.push({
      key: "mail_catcher",
      label: "Mail catcher",
      detail: `${mailCount} captured message(s)`,
      active: mailCount > 0,
    });
  } else if (imp.mail_domains_count !== undefined) {
    items.push({
      key: "mail_domains",
      label: "Mail domains",
      detail: `${imp.mail_domains_count} domain(s)`,
      active: imp.mail_domains_count > 0,
    });
  }

  if (isDesktop || imp.has_vscode_launch !== undefined) {
    items.push({
      key: "vscode",
      label: "VS Code launch",
      detail: imp.has_vscode_launch ? "launch.json mapping updated" : "Not present",
      active: Boolean(imp.has_vscode_launch),
    });
  }

  if ((imp.active_bg_processes ?? 0) > 0) {
    items.push({
      key: "bg_processes",
      label: "Background processes",
      detail: `${imp.active_bg_processes} running (restarted post-rename)`,
      active: true,
    });
  }

  if (imp.active_tunnel) {
    items.push({
      key: "tunnel",
      label: "Active tunnel",
      detail: "Quick tunnel will be stopped during rename",
      active: true,
    });
  }

  if (imp.has_waf_modsec) {
    items.push({
      key: "waf_modsec",
      label: "WAF (ModSecurity)",
      detail: "Per-site ModSecurity config migrated",
      active: true,
    });
  }

  if (imp.has_redirects) {
    items.push({
      key: "redirects",
      label: "Redirect rules",
      detail: "Nginx redirect config migrated",
      active: true,
    });
  }

  if (imp.has_wp_hardening) {
    items.push({
      key: "wp_hardening",
      label: "WP Hardening",
      detail: "WordPress hardening config migrated",
      active: true,
    });
  }

  if (imp.has_fastcgi_cache) {
    items.push({
      key: "fastcgi_cache",
      label: "FastCGI cache",
      detail: "Nginx FastCGI cache directory migrated",
      active: true,
    });
  }

  if ((imp.dns_zones_count ?? 0) > 0 || (imp.cdn_zones_count ?? 0) > 0) {
    items.push({
      key: "dns_cdn",
      label: "DNS & CDN",
      detail: `${imp.dns_zones_count ?? 0} DNS zone(s), ${imp.cdn_zones_count ?? 0} CDN zone(s)`,
      active: true,
    });
  }

  return items;
}

function stepMarker(status: string): { symbol: string; cls: string } {
  if (status === "done" || status === "ok") {
    return { symbol: "✓", cls: "text-rust-400" };
  }
  if (status === "warn") {
    return { symbol: "⚠", cls: "text-warn-400" };
  }
  if (status === "error") {
    return { symbol: "✗", cls: "text-danger-400" };
  }
  return { symbol: "•", cls: "text-dark-400" };
}

export default function ChangeDomainModal({
  isOpen,
  onClose,
  site,
  isDesktop,
  onRenamed,
  activePort,
  sslPort,
}: ChangeDomainModalProps) {
  const newDomainInputRef = useRef<HTMLInputElement>(null);

  const [newDomain, setNewDomain] = useState("");
  const [preflightLoading, setPreflightLoading] = useState(false);
  const [preflight, setPreflight] = useState<RenamePreflightResult | null>(null);
  const [preflightError, setPreflightError] = useState("");
  const [moveDirOverride, setMoveDirOverride] = useState<boolean | null>(null);

  const [createBackup, setCreateBackup] = useState(true);
  const [rewriteUrls, setRewriteUrls] = useState(false);
  const [moveDirectory, setMoveDirectory] = useState(true);
  const [regenerateSsl, setRegenerateSsl] = useState(true);
  const [reissueSsl, setReissueSsl] = useState(false);
  const [addOldDomainRedirect, setAddOldDomainRedirect] = useState(false);

  const [confirmDomain, setConfirmDomain] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const [submitError, setSubmitError] = useState<RenameErrorDetails | null>(null);
  const [result, setResult] = useState<RenameDomainResponse | null>(null);

  const resetForm = useCallback(() => {
    setNewDomain("");
    setPreflightLoading(false);
    setPreflight(null);
    setPreflightError("");
    setMoveDirOverride(null);
    setCreateBackup(true);
    setRewriteUrls(false);
    setMoveDirectory(true);
    setRegenerateSsl(true);
    setReissueSsl(false);
    setAddOldDomainRedirect(false);
    setConfirmDomain("");
    setSubmitting(false);
    setSubmitError(null);
    setResult(null);
  }, []);

  useEffect(() => {
    if (!isOpen) {
      resetForm();
    }
  }, [isOpen, resetForm]);

  useEffect(() => {
    resetForm();
  }, [site.id, resetForm]);

  const normalizedPreview = normalizeDomainInput(newDomain);

  const runPreflight = async (overrideMoveDir?: boolean | null) => {
    const target = normalizeDomainInput(newDomain);
    if (!target) {
      setPreflightError("Enter a target domain name first.");
      return;
    }

    setPreflightLoading(true);
    setPreflightError("");
    setSubmitError(null);

    try {
      const payload: { new_domain: string; move_directory?: boolean } = {
        new_domain: target,
      };
      if (overrideMoveDir !== undefined && overrideMoveDir !== null) {
        payload.move_directory = overrideMoveDir;
      }

      const res = await api.post<RenamePreflightResult>(
        `/sites/${site.id}/domain/preflight`,
        payload
      );
      setPreflight(res);

      if (overrideMoveDir === undefined || overrideMoveDir === null) {
        setCreateBackup(true);
        setRewriteUrls(Boolean(res.wordpress_detected || res.env_file_detected));
        setMoveDirectory(res.default_move_directory ?? true);
        setRegenerateSsl(Boolean(res.ssl_enabled));
        setReissueSsl(false);
        setAddOldDomainRedirect(false);
        setMoveDirOverride(null);
        setConfirmDomain("");
      } else {
        setMoveDirectory(overrideMoveDir);
        setMoveDirOverride(overrideMoveDir);
      }
    } catch (err) {
      setPreflightError(err instanceof Error ? err.message : "Pre-flight check failed");
      if (overrideMoveDir === undefined || overrideMoveDir === null) {
        setPreflight(null);
      }
    } finally {
      setPreflightLoading(false);
    }
  };

  const handlePreflightSubmit = (e: FormEvent) => {
    e.preventDefault();
    if (!preflightLoading && !submitting) {
      void runPreflight(null);
    }
  };

  const handleMoveDirectoryToggle = (checked: boolean) => {
    setMoveDirectory(checked);
    void runPreflight(checked);
  };

  const preflightPassed = Boolean(
    preflight && preflight.valid && preflight.blockers.length === 0
  );
  const showOptions = Boolean(
    preflight && (preflightPassed || moveDirOverride !== null)
  );
  const expectedCurrentDomain = preflight?.current_domain || site.domain;
  const confirmReady = canConfirmRename(confirmDomain, expectedCurrentDomain);
  const canExecute =
    preflightPassed && confirmReady && !preflightLoading && !submitting && !result;

  const handleExecuteRename = async () => {
    if (!preflightPassed || !confirmReady || submitting) return;
    const targetDomain = preflight?.normalized_domain || normalizedPreview;
    if (!targetDomain) return;

    setSubmitting(true);
    setSubmitError(null);

    try {
      const payload = buildRenamePayload({
        newDomain: targetDomain,
        isDesktop,
        createBackup,
        moveDirectory,
        rewriteUrls,
        sslEnabled: Boolean(preflight?.ssl_enabled),
        regenerateSsl,
        reissueSsl,
        addOldDomainRedirect,
      });

      const res = await api.put<RenameDomainResponse>(`/sites/${site.id}/domain`, payload);
      setResult(res);

      const finalDomain = res.new_domain || res.domain || targetDomain;
      const hasWarnings =
        (res.warnings?.length ?? 0) > 0 ||
        (res.steps?.some((s) => s.status === "warn") ?? false);

      showGlobalNotification(
        hasWarnings ? "warn" : "success",
        hasWarnings
          ? `Renamed ${expectedCurrentDomain} to ${finalDomain} with warnings`
          : `Renamed ${expectedCurrentDomain} to ${finalDomain}`,
        hasWarnings ? "Domain Changed with Warnings" : "Domain Changed",
        [
          res.backup_filename ? `Safety backup: ${res.backup_filename}` : "",
          ...(res.warnings || []),
        ]
          .filter(Boolean)
          .join("\n") || undefined,
        {
          category: "site",
          target: finalDomain,
          endpoint: `/sites/${site.id}/domain`,
          method: "PUT",
          statusCode: 200,
        }
      );

      await onRenamed();
    } catch (err) {
      setSubmitError(extractRollbackInfo(err));
    } finally {
      setSubmitting(false);
    }
  };

  const completedDomain = result?.new_domain || result?.domain || preflight?.normalized_domain || "";
  const completedFrom = result?.old_domain || preflight?.current_domain || site.domain;
  const completedSslEnabled =
    result?.ssl_enabled !== undefined
      ? Boolean(result.ssl_enabled)
      : Boolean(preflight?.ssl_enabled ?? site.ssl_enabled);
  const newDomainUrl = completedDomain
    ? buildNewDomainUrl(completedDomain, isDesktop, completedSslEnabled, activePort, sslPort)
    : "";

  return (
    <Modal
      isOpen={isOpen}
      onClose={onClose}
      title="Change Site Domain"
      subtitle={<span className="font-mono">{site.domain}</span>}
      size="lg"
      preventClose={submitting}
      initialFocusRef={newDomainInputRef}
      footer={
        result ? (
          <>
            {newDomainUrl && (
              <a
                href={newDomainUrl}
                target="_blank"
                rel="noopener noreferrer"
                className="px-3.5 py-2 bg-dark-700 hover:bg-dark-600 text-dark-100 rounded-lg text-xs font-medium transition-colors"
              >
                Open new domain
              </a>
            )}
            <button
              type="button"
              onClick={onClose}
              className="px-4 py-2 bg-rust-500 hover:bg-rust-600 text-white rounded-lg text-xs font-medium transition-colors"
            >
              Done
            </button>
          </>
        ) : (
          <>
            <button
              type="button"
              disabled={submitting}
              onClick={onClose}
              className="px-4 py-2 bg-dark-700 hover:bg-dark-600 text-dark-200 rounded-lg text-xs font-medium transition-colors disabled:opacity-50"
            >
              Cancel
            </button>
            {preflightPassed && (
              <button
                type="button"
                disabled={!canExecute}
                onClick={() => void handleExecuteRename()}
                className="px-4 py-2 bg-rust-500 hover:bg-rust-600 text-white rounded-lg text-xs font-medium transition-colors disabled:opacity-50"
              >
                {submitting ? "Changing Domain..." : "Change Domain"}
              </button>
            )}
          </>
        )
      }
    >
      {result ? (
        <div className="space-y-4">
          <div className="rounded-lg bg-rust-500/10 border border-rust-500/30 px-4 py-3 text-xs text-rust-400">
            <div className="font-semibold text-rust-300">
              Domain updated: <span className="font-mono">{completedFrom}</span> &rarr;{" "}
              <span className="font-mono">{completedDomain}</span>
            </div>
            {result.backup_filename && (
              <div className="mt-1 text-dark-200">
                Safety backup created:{" "}
                <span className="font-mono text-dark-100">{result.backup_filename}</span>
              </div>
            )}
          </div>

          {result.steps && result.steps.length > 0 && (
            <div className="space-y-1.5">
              <div className="text-xs font-semibold text-dark-200 uppercase font-mono tracking-wider">
                Completed Steps
              </div>
              <div className="rounded-lg bg-dark-900/70 border border-dark-700 divide-y divide-dark-700/70">
                {result.steps.map((s, idx) => {
                  const marker = stepMarker(s.status);
                  return (
                    <div key={`${s.step}-${idx}`} className="px-3 py-2 text-xs flex items-start gap-2.5">
                      <span className={`font-mono font-bold shrink-0 ${marker.cls}`} aria-hidden="true">
                        {marker.symbol}
                      </span>
                      <div className="min-w-0 flex-1">
                        <span className="font-mono text-dark-100">{s.step}</span>
                        {s.detail && <p className="text-dark-300 mt-0.5 break-words">{s.detail}</p>}
                      </div>
                    </div>
                  );
                })}
              </div>
            </div>
          )}

          {result.warnings && result.warnings.length > 0 && (
            <div
              role="status"
              className="rounded-lg bg-warn-500/10 border border-warn-500/30 px-3.5 py-2.5 text-xs text-warn-400 space-y-1"
            >
              <div className="font-semibold">Warnings</div>
              <ul className="list-disc pl-4 space-y-0.5">
                {result.warnings.map((w, i) => (
                  <li key={i}>{w}</li>
                ))}
              </ul>
            </div>
          )}

          <div className="rounded-lg bg-dark-900/70 border border-dark-700 px-3.5 py-2.5 text-xs text-dark-200 space-y-1">
            <div className="font-semibold text-dark-100">Next steps</div>
            {isDesktop ? (
              <p className="text-dark-300">
                Local router and hosts entries were updated. Click{" "}
                <span className="text-dark-100 font-medium">Open new domain</span> below to verify{" "}
                <span className="font-mono">{completedDomain}</span> in your browser.
              </p>
            ) : (
              <p className="text-dark-300">
                Update DNS A/AAAA records so <span className="font-mono">{completedDomain}</span>{" "}
                points to this server, then verify SSL certificate status in the Overview tab.
              </p>
            )}
          </div>
        </div>
      ) : (
        <div className="space-y-5">
          {/* Step 1 — New domain input & Pre-flight check */}
          <form onSubmit={handlePreflightSubmit} className="space-y-3">
            <div>
              <label
                htmlFor="change-domain-new-input"
                className="block text-xs font-medium text-dark-200 mb-1.5"
              >
                Step 1 &mdash; New Domain
              </label>
              <div className="flex items-center gap-2">
                <input
                  ref={newDomainInputRef}
                  id="change-domain-new-input"
                  type="text"
                  value={newDomain}
                  onChange={(e) => {
                    setNewDomain(e.target.value);
                    setPreflight(null);
                    setPreflightError("");
                    setMoveDirOverride(null);
                    setConfirmDomain("");
                    setSubmitError(null);
                  }}
                  autoComplete="off"
                  spellCheck={false}
                  disabled={submitting || preflightLoading}
                  placeholder={isDesktop ? "new-site.test" : "new-domain.com"}
                  className="flex-1 px-3 py-2 bg-dark-900 border border-dark-500 rounded-lg text-sm font-mono text-dark-100 focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none disabled:opacity-60"
                />
                <button
                  type="submit"
                  disabled={!normalizedPreview || preflightLoading || submitting}
                  className="px-3.5 py-2 bg-dark-700 hover:bg-dark-600 text-dark-100 border border-dark-500 rounded-lg text-xs font-medium transition-colors disabled:opacity-50 shrink-0"
                >
                  {preflightLoading ? "Checking..." : "Check Impact"}
                </button>
              </div>
              {newDomain && newDomain !== normalizedPreview && (
                <p className="mt-1 text-[11px] text-dark-300 font-mono">
                  Normalized preview: {normalizedPreview}
                </p>
              )}
            </div>
          </form>

          {preflightError && (
            <div
              role="alert"
              className="rounded-lg bg-danger-500/10 border border-danger-500/30 px-3.5 py-2.5 text-xs text-danger-400"
            >
              {preflightError}
            </div>
          )}

          {preflight && (
            <div className="space-y-4">
              {preflight.blockers.length > 0 && (
                <div
                  role="alert"
                  className="rounded-lg bg-danger-500/10 border border-danger-500/30 px-3.5 py-2.5 text-xs text-danger-400 space-y-1"
                >
                  <div className="font-semibold">Cannot rename &mdash; blockers found</div>
                  <ul className="list-disc pl-4 space-y-0.5">
                    {preflight.blockers.map((b, idx) => (
                      <li key={idx}>{b}</li>
                    ))}
                  </ul>
                </div>
              )}

              {preflight.warnings.length > 0 && (
                <div className="rounded-lg bg-warn-500/10 border border-warn-500/30 px-3.5 py-2.5 text-xs text-warn-400 space-y-1">
                  <div className="font-semibold">Warnings</div>
                  <ul className="list-disc pl-4 space-y-0.5">
                    {preflight.warnings.map((w, idx) => (
                      <li key={idx}>{w}</li>
                    ))}
                  </ul>
                </div>
              )}

              <div className="space-y-1.5">
                <div className="text-xs font-semibold text-dark-200 uppercase font-mono tracking-wider">
                  What will be updated
                </div>
                <div className="grid grid-cols-1 sm:grid-cols-2 gap-2">
                  {buildImpactChecklist(preflight, isDesktop).map((item) => (
                    <div
                      key={item.key}
                      className="rounded-lg bg-dark-900/70 border border-dark-700 px-3 py-2 text-xs flex items-start justify-between gap-2"
                    >
                      <div className="min-w-0">
                        <div className="font-medium text-dark-100">{item.label}</div>
                        <div className="text-dark-300 text-[11px] truncate" title={item.detail}>
                          {item.detail}
                        </div>
                      </div>
                      <span
                        className={`text-[10px] font-mono px-1.5 py-0.5 rounded shrink-0 ${
                          item.active
                            ? "bg-rust-500/15 text-rust-300 border border-rust-500/30"
                            : "bg-dark-800 text-dark-400 border border-dark-700"
                        }`}
                      >
                        {item.active ? "impacted" : "none"}
                      </span>
                    </div>
                  ))}
                </div>
              </div>
            </div>
          )}

          {/* Step 2 — Safe Options toggles */}
          {showOptions && preflight && (
            <div className="space-y-2.5 pt-2 border-t border-dark-700">
              <div className="text-xs font-medium text-dark-200">
                Step 2 &mdash; Safe Options
              </div>

              <label className="flex items-start gap-2.5 text-xs text-dark-200 cursor-pointer">
                <input
                  type="checkbox"
                  checked={createBackup}
                  disabled={submitting}
                  onChange={(e) => setCreateBackup(e.target.checked)}
                  className="mt-0.5 rounded accent-rust-500"
                />
                <span>
                  <span className="font-medium text-dark-100">
                    Create safety backup before renaming
                  </span>
                  <span className="block text-dark-300">
                    Saves a pre-rename snapshot so you can recover files and config if needed.
                  </span>
                </span>
              </label>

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
                    Rewrite WordPress &amp; .env URLs
                  </span>
                  <span className="block text-dark-300">
                    {preflight.is_multisite
                      ? "WordPress Multisite detected — review network domain tables after renaming."
                      : "Updates wp-config.php, .env APP_URL/SITE_URL, and site URL references."}
                  </span>
                </span>
              </label>

              <label className="flex items-start gap-2.5 text-xs text-dark-200 cursor-pointer">
                <input
                  type="checkbox"
                  checked={moveDirectory}
                  disabled={submitting || preflightLoading}
                  onChange={(e) => handleMoveDirectoryToggle(e.target.checked)}
                  className="mt-0.5 rounded accent-rust-500"
                />
                <span>
                  <span className="font-medium text-dark-100">
                    Move site folder on disk
                  </span>
                  {preflight.is_custom_root ? (
                    <span className="block text-warn-400">
                      Custom document root detected — the folder stays put unless you toggle this on. Toggling on re-checks target folder availability.
                    </span>
                  ) : (
                    <span className="block text-dark-300">
                      Moves site files from the old domain directory to the new domain directory.
                    </span>
                  )}
                </span>
              </label>

              {preflight.ssl_enabled && isDesktop && (
                <label className="flex items-start gap-2.5 text-xs text-dark-200 cursor-pointer">
                  <input
                    type="checkbox"
                    checked={regenerateSsl}
                    disabled={submitting}
                    onChange={(e) => setRegenerateSsl(e.target.checked)}
                    className="mt-0.5 rounded accent-rust-500"
                  />
                  <span>
                    <span className="font-medium text-dark-100">
                      Regenerate local HTTPS certificate
                    </span>
                    <span className="block text-dark-300">
                      Issues a fresh trusted local certificate for {preflight.normalized_domain}.
                    </span>
                  </span>
                </label>
              )}

              {preflight.ssl_enabled && !isDesktop && (
                <label className="flex items-start gap-2.5 text-xs text-dark-200 cursor-pointer">
                  <input
                    type="checkbox"
                    checked={reissueSsl}
                    disabled={submitting}
                    onChange={(e) => setReissueSsl(e.target.checked)}
                    className="mt-0.5 rounded accent-rust-500"
                  />
                  <span>
                    <span className="font-medium text-dark-100">
                      Re-issue SSL certificate automatically
                    </span>
                    <span className="block text-dark-300">
                      Only enable if DNS A/AAAA already points to this server.
                    </span>
                  </span>
                </label>
              )}

              {!isDesktop && (
                <label className="flex items-start gap-2.5 text-xs text-dark-200 cursor-pointer">
                  <input
                    type="checkbox"
                    checked={addOldDomainRedirect}
                    disabled={submitting}
                    onChange={(e) => setAddOldDomainRedirect(e.target.checked)}
                    className="mt-0.5 rounded accent-rust-500"
                  />
                  <span>
                    <span className="font-medium text-dark-100">
                      Keep 301 redirect from old domain
                    </span>
                    <span className="block text-dark-300">
                      Serves a permanent 301 redirect from {preflight.current_domain} to{" "}
                      {preflight.normalized_domain}.
                    </span>
                  </span>
                </label>
              )}
            </div>
          )}

          {/* Step 3 — Typed Confirmation */}
          {preflightPassed && preflight && (
            <div className="space-y-2 pt-2 border-t border-dark-700">
              <label
                htmlFor="change-domain-confirm-input"
                className="block text-xs font-medium text-dark-200"
              >
                Step 3 &mdash; Confirm by typing{" "}
                <span className="font-mono text-dark-100">{expectedCurrentDomain}</span>
              </label>
              <input
                id="change-domain-confirm-input"
                type="text"
                value={confirmDomain}
                onChange={(e) => setConfirmDomain(e.target.value)}
                autoComplete="off"
                spellCheck={false}
                disabled={submitting}
                placeholder={expectedCurrentDomain}
                className="w-full px-3 py-2 bg-dark-900 border border-dark-500 rounded-lg text-sm font-mono text-dark-100 focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none disabled:opacity-60"
              />
            </div>
          )}

          {submitError && (
            <div
              role="alert"
              className="rounded-lg bg-danger-500/10 border border-danger-500/30 px-3.5 py-3 text-xs text-danger-400 space-y-2"
            >
              <div className="font-semibold">{submitError.message}</div>
              {submitError.rolledBack !== undefined && (
                <div className="text-dark-200">
                  Rollback status:{" "}
                  <span className="font-medium text-dark-100">
                    {submitError.rolledBack
                      ? "Automatically rolled back to the previous domain"
                      : "Rollback incomplete — inspect steps below"}
                  </span>
                </div>
              )}
              {submitError.rollbackErrors.length > 0 && (
                <ul className="list-disc pl-4 space-y-0.5 text-danger-300">
                  {submitError.rollbackErrors.map((re, i) => (
                    <li key={i}>{re}</li>
                  ))}
                </ul>
              )}
              {submitError.steps.length > 0 && (
                <div className="rounded bg-dark-900/70 border border-dark-700 divide-y divide-dark-700/70">
                  {submitError.steps.map((s, idx) => {
                    const marker = stepMarker(s.status);
                    return (
                      <div key={`${s.step}-${idx}`} className="px-2.5 py-1.5 flex items-start gap-2">
                        <span className={`font-mono font-bold shrink-0 ${marker.cls}`}>
                          {marker.symbol}
                        </span>
                        <div className="min-w-0">
                          <span className="font-mono text-dark-100">{s.step}</span>
                          {s.detail && <p className="text-dark-300 break-words">{s.detail}</p>}
                        </div>
                      </div>
                    );
                  })}
                </div>
              )}
            </div>
          )}
        </div>
      )}
    </Modal>
  );
}

import { useState, useEffect, useCallback, useRef, lazy, Suspense } from "react";
import { useParams, useNavigate, Link, useSearchParams } from "react-router-dom";
import { api, ApiError, withDesktopToken } from "../api";
import { formatDate } from "../utils/format";
import { statusColors, runtimeLabelsDetailed as runtimeLabels } from "../constants";
import { PrereqCallout, useDnsPrereq, prereqBlocks } from "../components/Prerequisite";
import PhpVersionPicker from "../components/PhpVersionPicker";
import ConfirmDialog from "../components/ConfirmDialog";
import SiteThumbnail from "../components/SiteThumbnail";
import type { CloneSiteResponse } from "../components/CloneSiteModal";
import DesktopSiteActions from "../components/DesktopSiteActions";
import SiteTunnelCard from "../components/SiteTunnelCard";
import SiteDevToolsStrip from "../components/SiteDevToolsStrip";
import SiteProcessesPanel from "../components/SiteProcessesPanel";
import SiteLocalCronPanel from "../components/SiteLocalCronPanel";
import { buildSiteExternalUrl } from "../components/PortConflictModal";
import { isDesktopApp } from "../utils/desktop";
import { useAuth } from "../context/AuthContext";
import { showGlobalNotification, buildAlertDetails } from "../context/NotificationContext";
import { Breadcrumbs, SiteSubNav } from "../components/Breadcrumbs";
import { useVisibilityInterval } from "../hooks/useVisibilityInterval";
import { useCopyToClipboard } from "../hooks/useCopyToClipboard";
import { useDesktopPorts } from "../hooks/useDesktopPorts";

const WordPressPanel = lazy(() => import("./WordPress").then((m) => ({ default: m.WordPressPanel })));
const InstallWordPressModal = lazy(() => import("../components/InstallWordPressModal"));
const CloneSiteModal = lazy(() => import("../components/CloneSiteModal"));
const DatabaseImportPanel = lazy(() => import("../components/DatabaseImportPanel"));

interface Site {
  id: string;
  domain: string;
  runtime: string;
  status: string;
  proxy_port: number | null;
  app_command: string | null;
  php_version: string | null;
  ssl_enabled: boolean;
  ssl_expiry: string | null;
  rate_limit: number | null;
  max_upload_mb: number;
  bandwidth_quota_mb: number | null;
  bandwidth_suspended_at: string | null;
  php_memory_mb: number;
  php_max_workers: number;
  custom_nginx: string | null;
  php_preset: string | null;
  parent_site_id: string | null;
  synced_at: string | null;
  enabled: boolean;
  fastcgi_cache: boolean;
  redis_cache: boolean;
  redis_db: number;
  waf_enabled: boolean;
  waf_mode: string;
  csp_policy: string | null;
  permissions_policy: string | null;
  bot_protection: string;
  sftp_enabled: boolean;
  sftp_uid: number | null;
  created_at: string;
  updated_at: string;
}

interface StagingInfo {
  exists: boolean;
  site?: Site;
  disk_usage_bytes?: number;
}

interface AppStatus {
  exists: boolean;
  service_name?: string;
  active_state?: string;
  sub_state?: string;
  pid?: number;
  exit_code?: number;
  memory_bytes?: number;
  cpu_usage_ns?: number;
  started_at?: string;
  domain?: string;
  runtime?: string;
  proxy_port?: number;
  app_command?: string;
}

export default function SiteDetail() {
  const { id } = useParams<{ id: string }>();
  const navigate = useNavigate();
  const { user } = useAuth();
  const desktop = isDesktopApp();
  const { activePort, sslPort, setSslPort } = useDesktopPorts(true);
  const [provisioningLocalSsl, setProvisioningLocalSsl] = useState(false);
  /** Holds sites, cannot claim a new domain — see `domain_claim::ensure_claimable`. */
  const isClient = user?.role === "client";
  const [site, setSite] = useState<Site | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [deleting, setDeleting] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [deleteFilesOnDisk, setDeleteFilesOnDisk] = useState(true);
  const [showInstallWpModal, setShowInstallWpModal] = useState(false);
  const [wpDetected, setWpDetected] = useState(false);

  // App Process management
  const [appStatus, setAppStatus] = useState<AppStatus | null>(null);
  const [appActionLoading, setAppActionLoading] = useState<string | null>(null);
  const [appLogs, setAppLogs] = useState<string>("");
  const [showAppLogs, setShowAppLogs] = useState(false);
  const [appLogsLoading, setAppLogsLoading] = useState(false);
  const [autoRefreshLogs, setAutoRefreshLogs] = useState(false);
  const [provisioning, setProvisioning] = useState(false);
  const [sslMessage, setSslMessage] = useState("");
  const [sslMessageIsError, setSslMessageIsError] = useState(false);
  // Set only by the agent's `foreign_certificate` refusal — never inferred
  // from any other 4xx, so a DNS 412 or a rate limit never grows a "replace
  // it anyway" button that has no business next to it. `retry` re-issues the
  // exact same provision call with `force: true`, the only way this reaches
  // the wire (mirrors the CLI's `--force`).
  const [foreignCertRefusal, setForeignCertRefusal] = useState<{
    message: string;
    retry: () => Promise<void>;
  } | null>(null);
  const [forcingSsl, setForcingSsl] = useState(false);
  const [renewingSsl, setRenewingSsl] = useState(false);
  // Only run the DNS prerequisite while SSL is still unconfigured; a live cert
  // is proof enough that the domain resolves here. autoPoll covers propagation:
  // a blocking gate opens by itself once the record goes live.
  const {
    prereq: dnsPrereq,
    checking: dnsChecking,
    recheck: recheckDns,
  } = useDnsPrereq(!desktop && site && !site.ssl_enabled ? site.domain : "", { autoPoll: true, debounceMs: 0 });
  const [switchingPhp, setSwitchingPhp] = useState(false);
  const [phpMessage, setPhpMessage] = useState("");
  // What the picker is showing, which is not the same as what the site runs:
  // an uninstalled version stays selected while its install callout is up, and
  // only becomes the site's version once the switch actually goes through.
  const [phpChoice, setPhpChoice] = useState("");
  // #99: which runtime the operator is proposing to switch to, or null when the
  // row is just displaying. Held separately from `phpChoice` so an abandoned
  // runtime switch cannot leave the PHP Version picker on a version the site is
  // not running.
  const [runtimeTarget, setRuntimeTarget] = useState<"static" | "php" | null>(null);
  const [runtimePhpChoice, setRuntimePhpChoice] = useState("8.3");
  // The picker reports whether the chosen version is actually installed AND its
  // FPM socket is running. Holding the switch back on `false` mirrors what the
  // PHP Version control already does for an existing PHP site; without it the
  // button fires a switch the agent then refuses. Defaults true, matching the
  // picker's own permissive fallback for a version it has no record of.
  const [runtimePhpReady, setRuntimePhpReady] = useState(true);
  const [switchingRuntime, setSwitchingRuntime] = useState(false);
  const [runtimeMessage, setRuntimeMessage] = useState("");
  const [savingLimits, setSavingLimits] = useState(false);
  const [limitsMessage, setLimitsMessage] = useState("");
  const [rateLimit, setRateLimit] = useState<string>("");
  const [maxUpload, setMaxUpload] = useState("64");
  const [bandwidthQuota, setBandwidthQuota] = useState<string>("");
  const [bandwidthUsage, setBandwidthUsage] = useState<{
    used_bytes_this_month: number;
    year_month: string;
  } | null>(null);
  const [phpMemory, setPhpMemory] = useState("256");
  const [phpWorkers, setPhpWorkers] = useState("5");
  const [customNginx, setCustomNginx] = useState("");
  const [staging, setStaging] = useState<StagingInfo | null>(null);
  const [stagingLoading, setStagingLoading] = useState(false);
  const [stagingMessage, setStagingMessage] = useState("");
  const [stagingDomain, setStagingDomain] = useState("");
  const [pendingConfirm, setPendingConfirm] = useState<{ type: string; label: string } | null>(null);
  const [showStagingForm, setShowStagingForm] = useState(false);

  // Redirects
  const [redirects, setRedirects] = useState<{ source: string; target: string; type: string }[]>([]);
  const [redirectSource, setRedirectSource] = useState("");
  const [redirectTarget, setRedirectTarget] = useState("");
  const [redirectType, setRedirectType] = useState("301");
  const [redirectMsg, setRedirectMsg] = useState("");
  const [showRedirects, setShowRedirects] = useState(false);

  // Password Protection
  const [protectedPaths, setProtectedPaths] = useState<string[]>([]);
  const [protectedUsers, setProtectedUsers] = useState<string[]>([]);
  const [protectPath, setProtectPath] = useState("/");
  const [protectUser, setProtectUser] = useState("");
  const [protectPass, setProtectPass] = useState("");
  const [protectMsg, setProtectMsg] = useState("");
  const [showProtect, setShowProtect] = useState(false);

  // Domain Aliases
  const [aliases, setAliases] = useState<string[]>([]);
  const [newAlias, setNewAlias] = useState("");
  const [aliasMsg, setAliasMsg] = useState("");
  const [showAliases, setShowAliases] = useState(false);

  // Access Logs
  const [accessLogs, setAccessLogs] = useState("");
  const [errorLogs, setErrorLogs] = useState("");
  const [phpErrors, setPhpErrors] = useState("");
  const [logsLoading, setLogsLoading] = useState(false);
  const [showAccessLogs, setShowAccessLogs] = useState(false);
  const [logType, setLogType] = useState<"access" | "error" | "php">(isDesktopApp() ? "php" : "access");
  const [liveLogs, setLiveLogs] = useState<boolean>(isDesktopApp());
  const logPreRef = useRef<HTMLPreElement | null>(null);

  // Traffic Stats
  interface TrafficStats {
    requests: number;
    unique_ips: number;
    bandwidth_mb: string;
    top_pages?: { path: string; count: number }[];
    status_codes?: Record<string, number>;
  }
  const [stats, setStats] = useState<TrafficStats | null>(null);
  const [statsLoading, setStatsLoading] = useState(false);
  const [showStats, setShowStats] = useState(false);

  // Health Check
  const [health, setHealth] = useState<{ healthy: boolean; status: number; response_time_ms: number } | null>(null);
  const [checkingHealth, setCheckingHealth] = useState(false);
  const [healthSummary, setHealthSummary] = useState<{
    ssl_status: { enabled: boolean; days_until_expiry: number | null };
    backup_freshness: { last_backup: string | null; hours_since: number | null };
    uptime: { status: string | null; response_time_ms: number | null; monitor_enabled: boolean };
    score: number;
  } | null>(null);

  // Site Cloning
  const [cloneMsg, setCloneMsg] = useState("");
  const [clonedTargetId, setClonedTargetId] = useState<string | null>(null);
  const [showCloneModal, setShowCloneModal] = useState(false);
  const [showTransfer, setShowTransfer] = useState(false);
  const [transferEmail, setTransferEmail] = useState("");
  const [transferring, setTransferring] = useState(false);
  const [transferMsg, setTransferMsg] = useState("");
  const [transferTargets, setTransferTargets] = useState<{ id: string; email: string; role: string }[]>([]);

  // WHO ISSUED THE CERTIFICATE THIS SITE IS SERVING.
  //
  // The row used to name one specific CA for every enabled site — see the badge
  // below for the wording — including a site carrying a certificate the operator
  // uploaded from a commercial CA, and including one the panel had already
  // DECLINED to renew for precisely that reason. The backend has been able to answer this since
  // `foreign_cert_issuer` shipped; nothing ever asked it on the operator's
  // behalf.
  //
  // ⛔ "unknown" is a real answer and is rendered as the neutral "Enabled",
  // never as a CA name. An unreachable agent lands here, and so does a site
  // served by a zone WILDCARD (the agent reports `has_cert:false` for the
  // site's own name while the certificate sits under the zone's). Both hold a
  // real certificate; neither is evidence about who issued it.
  const [sslProvenance, setSslProvenance] = useState<{
    provenance: "foreign" | "dockpanel" | "unknown";
    issuer: string | null;
  } | null>(null);

  // Custom SSL Upload
  const [showSslUpload, setShowSslUpload] = useState(false);
  // The three specialist certificate routes stay behind a disclosure. Offering
  // four flat choices — one of them the bare protocol acronym "DNS-01 (CF)" —
  // asks the operator to pick between mechanisms at exactly the moment they
  // cannot know which applies (s252 F12).
  const [showSslOptions, setShowSslOptions] = useState(false);
  const [sslCert, setSslCert] = useState("");
  const [sslKey, setSslKey] = useState("");
  const [uploadingSsl, setUploadingSsl] = useState(false);

  // Site toggle (disable/enable)
  const [toggling, setToggling] = useState(false);

  // Domain rename
  const [showRename, setShowRename] = useState(false);
  const [newDomain, setNewDomain] = useState("");
  const [renaming, setRenaming] = useState(false);
  const [renameMsg, setRenameMsg] = useState("");

  // FastCGI Cache
  const [cacheToggling, setCacheToggling] = useState(false);
  const [cachePurging, setCachePurging] = useState(false);
  const [cacheMsg, setCacheMsg] = useState("");

  // Redis Cache
  const [redisToggling, setRedisToggling] = useState(false);
  const [redisPurging, setRedisPurging] = useState(false);
  const [redisMsg, setRedisMsg] = useState("");
  const [sftpToggling, setSftpToggling] = useState(false);
  const [sftpResetting, setSftpResetting] = useState(false);
  const [sftpMsg, setSftpMsg] = useState("");
  const [sftpPassword, setSftpPassword] = useState<string | null>(null);
  const { copiedKey: copied, copy: copyToClipboard } = useCopyToClipboard();

  // WAF
  const [wafToggling, setWafToggling] = useState(false);
  const [wafMsg, setWafMsg] = useState("");

  // Security Headers (CSP)
  const [cspPolicy, setCspPolicy] = useState("");
  const [permsPolicy, setPermsPolicy] = useState("");
  const [headersSaving, setHeadersSaving] = useState(false);
  const [headersMsg, setHeadersMsg] = useState("");

  // Bot Protection
  const [botMode, setBotMode] = useState("off");
  const [botSaving, setBotSaving] = useState(false);
  const [botMsg, setBotMsg] = useState("");

  // Image Optimization
  const [imgOptRunning, setImgOptRunning] = useState(false);
  const [imgOptResult, setImgOptResult] = useState<{ converted?: number; total_images?: number; saved_mb?: string; format?: string } | null>(null);
  const [wafLogs, setWafLogs] = useState<{ timestamp: string; client_ip: string; uri: string; rule_message: string; severity: string; action: string }[] | null>(null);
  const [wafLogsLoading, setWafLogsLoading] = useState(false);

  // PHP Extensions
  const [phpExts, setPhpExts] = useState<{ installed: string[]; available: string[] } | null>(null);
  const [phpExtsLoading, setPhpExtsLoading] = useState(false);
  const [showPhpExts, setShowPhpExts] = useState(false);
  const [installingExt, setInstallingExt] = useState<string | null>(null);
  // Rendered beside the extension list rather than reusing `phpMessage`, which
  // paints ~1500 lines higher up next to the PHP VERSION control. A message the
  // operator has to scroll to find is the defect #120 was filed for.
  const [extMessage, setExtMessage] = useState("");

  // Environment Variables
  const [envVars, setEnvVars] = useState<{ key: string; value: string }[]>([]);
  const [showEnvVars, setShowEnvVars] = useState(false);
  const [savingEnv, setSavingEnv] = useState(false);
  const [envMsg, setEnvMsg] = useState("");

  const fetchStaging = () => {
    api.get<StagingInfo>(`/sites/${id}/staging`).then(setStaging).catch(() => { /* no staging */ });
  };

  const executeConfirm = async () => {
    if (!pendingConfirm) return;
    const { type } = pendingConfirm;
    setPendingConfirm(null);
    setStagingLoading(true);
    setStagingMessage("");
    try {
      if (type === "staging_push") {
        await api.post(`/sites/${id}/staging/push`);
        setStagingMessage("Staging pushed to production");
      } else if (type === "staging_delete") {
        await api.delete(`/sites/${id}/staging`);
        setStaging({ exists: false });
        setStagingMessage("Staging deleted");
      } else if (type === "staging_create_db_ack") {
        await api.post(`/sites/${id}/staging`, {
          domain: stagingDomain || undefined,
          acknowledge_shared_database: true,
        });
        fetchStaging();
        setShowStagingForm(false);
        setStagingMessage("Staging environment created");
      }
    } catch (e) {
      setStagingMessage(e instanceof Error ? e.message : "Action failed");
    } finally {
      setStagingLoading(false);
    }
  };

  const logsAbortRef = useRef<AbortController | null>(null);
  const appStatusAbortRef = useRef<AbortController | null>(null);
  const appLogsAbortRef = useRef<AbortController | null>(null);

  const loadRedirects = useCallback((signal?: AbortSignal) => {
    api.get<{ redirects: { source: string; target: string; type: string }[] }>(`/sites/${id}/redirects`, { signal })
      .then((d) => setRedirects(d.redirects || []))
      .catch(() => {});
  }, [id]);

  const loadProtected = useCallback((signal?: AbortSignal) => {
    api.get<{ paths: string[]; users: string[] }>(`/sites/${id}/password-protect`, { signal })
      .then((d) => { setProtectedPaths(d.paths || []); setProtectedUsers(d.users || []); })
      .catch(() => {});
  }, [id]);

  const loadAliases = useCallback((signal?: AbortSignal) => {
    api.get<{ aliases: string[] }>(`/sites/${id}/aliases`, { signal })
      .then((d) => setAliases(d.aliases || []))
      .catch(() => {});
  }, [id]);

  const [searchParams, setSearchParams] = useSearchParams();
  const activeSiteTab: "overview" | "wordpress" =
    searchParams.get("tab") === "wordpress" && site?.php_preset === "wordpress"
      ? "wordpress"
      : "overview";

  useEffect(() => {
    const tab = searchParams.get("tab");
    if (tab === "staging") {
      setTimeout(() => {
        document.getElementById("staging-section")?.scrollIntoView({ behavior: "smooth" });
      }, 300);
    } else if (tab === "logs") {
      setShowAccessLogs(true);
      loadLogs("access");
      setTimeout(() => {
        document.getElementById("logs-section")?.scrollIntoView({ behavior: "smooth" });
      }, 300);
    }
  }, [searchParams]);

  const loadLogs = useCallback(async (type: "access" | "error", silent = false) => {
    logsAbortRef.current?.abort();
    const ac = new AbortController();
    logsAbortRef.current = ac;
    if (!silent) setLogsLoading(true);
    try {
      const data = await api.get<{ logs: string }>(`/sites/${id}/access-logs?type=${type}&lines=200`, {
        signal: ac.signal,
      });
      if (ac.signal.aborted) return;
      if (type === "access") setAccessLogs(data.logs);
      else setErrorLogs(data.logs);
    } catch (e) {
      if (e instanceof DOMException && e.name === "AbortError") return;
    } finally {
      if (!silent && logsAbortRef.current === ac) setLogsLoading(false);
    }
  }, [id]);

  const loadPhpErrors = useCallback(async (silent = false) => {
    logsAbortRef.current?.abort();
    const ac = new AbortController();
    logsAbortRef.current = ac;
    if (!silent) setLogsLoading(true);
    try {
      const data = await api.get<{ logs: string }>(`/sites/${id}/php-errors`, {
        signal: ac.signal,
      });
      if (ac.signal.aborted) return;
      setPhpErrors(data.logs);
    } catch (e) {
      if (e instanceof DOMException && e.name === "AbortError") return;
      if (!silent) setPhpErrors("");
    } finally {
      if (!silent && logsAbortRef.current === ac) setLogsLoading(false);
    }
  }, [id]);

  useEffect(() => {
    return () => {
      logsAbortRef.current?.abort();
      appStatusAbortRef.current?.abort();
      appLogsAbortRef.current?.abort();
    };
  }, []);

  useEffect(() => {
    if (!id || !site) return;
    if (site.php_preset === "wordpress") {
      setWpDetected(true);
      return;
    }
    if (site.runtime !== "php" && site.runtime !== "static") {
      setWpDetected(false);
      return;
    }
    let cancelled = false;
    api
      .get<{ installed?: boolean }>(`/sites/${id}/wordpress`)
      .then((res) => {
        if (!cancelled) setWpDetected(Boolean(res?.installed));
      })
      .catch(() => {
        if (!cancelled) setWpDetected(false);
      });
    return () => {
      cancelled = true;
    };
  }, [id, site?.id, site?.php_preset, site?.runtime]);

  // Desktop live-tail via SSE (pauses cleanly while tab is hidden).
  useEffect(() => {
    if (!showAccessLogs || !liveLogs || !id || !desktop) return;

    let es: EventSource | null = null;
    const applyLines = (text: string) => {
      if (logType === "access") setAccessLogs(text);
      else if (logType === "error") setErrorLogs(text);
      else setPhpErrors(text);
    };

    const connect = () => {
      if (es || (typeof document !== "undefined" && document.hidden)) return;
      es = new EventSource(withDesktopToken(`/api/sites/${id}/logs/stream?type=${logType}&lines=200`));
      es.onmessage = (ev) => {
        try {
          const payload = JSON.parse(ev.data) as { mode?: string; lines?: string[] };
          const incoming = Array.isArray(payload.lines) ? payload.lines : [];
          if (payload.mode === "append") {
            const appendText = incoming.join("\n");
            if (!appendText) return;
            const updater = (prev: string) => (prev ? `${prev}\n${appendText}` : appendText);
            if (logType === "access") setAccessLogs(updater);
            else if (logType === "error") setErrorLogs(updater);
            else setPhpErrors(updater);
          } else {
            applyLines(incoming.join("\n"));
          }
          setLogsLoading(false);
        } catch {
          // ignore malformed event
        }
      };
      es.onerror = () => {
        setLogsLoading(false);
      };
    };

    const disconnect = () => {
      if (es) {
        es.close();
        es = null;
      }
    };

    const onVis = () => {
      if (document.hidden) disconnect();
      else connect();
    };

    connect();
    document.addEventListener("visibilitychange", onVis);
    return () => {
      document.removeEventListener("visibilitychange", onVis);
      disconnect();
    };
  }, [showAccessLogs, liveLogs, logType, id, desktop]);

  // Cloud live-tail polling — silent background refresh paused on hidden tabs.
  useVisibilityInterval(
    () => {
      if (logType === "php") void loadPhpErrors(true);
      else void loadLogs(logType, true);
    },
    showAccessLogs && liveLogs && id && !desktop ? 3000 : null,
    { refreshOnVisible: true }
  );

  useEffect(() => {
    if (showAccessLogs && liveLogs && logPreRef.current) {
      logPreRef.current.scrollTop = logPreRef.current.scrollHeight;
    }
  }, [accessLogs, errorLogs, phpErrors, showAccessLogs, liveLogs]);

  const loadAppStatus = useCallback(async () => {
    appStatusAbortRef.current?.abort();
    const ac = new AbortController();
    appStatusAbortRef.current = ac;
    try {
      const data = await api.get<AppStatus>(`/sites/${id}/app/status`, { signal: ac.signal });
      if (!ac.signal.aborted) setAppStatus(data);
    } catch {
      // ignore
    }
  }, [id]);

  const loadAppLogs = useCallback(async (silent = false) => {
    appLogsAbortRef.current?.abort();
    const ac = new AbortController();
    appLogsAbortRef.current = ac;
    if (!silent) setAppLogsLoading(true);
    try {
      const res = await api.get<{ logs: string }>(`/sites/${id}/app/logs?lines=100`, { signal: ac.signal });
      if (!ac.signal.aborted) {
        setAppLogs(res.logs || "No logs recorded for this service.");
      }
    } catch (e) {
      if (e instanceof DOMException && e.name === "AbortError") return;
      if (!silent) {
        setAppLogs(e instanceof Error ? `Failed to load logs: ${e.message}` : "Failed to load logs");
      }
    } finally {
      if (!silent && appLogsAbortRef.current === ac) setAppLogsLoading(false);
    }
  }, [id]);

  const handleAppAction = async (action: "start" | "stop" | "restart") => {
    const startedAt = typeof performance !== "undefined" ? performance.now() : Date.now();
    setAppActionLoading(action);
    try {
      const updated = await api.post<AppStatus>(`/sites/${id}/app/action`, { action });
      const durationMs = Math.max(1, Math.round((typeof performance !== "undefined" ? performance.now() : Date.now()) - startedAt));
      setAppStatus(updated);
      showGlobalNotification(
        "success",
        `App ${action}ed successfully for ${site?.domain || id}`,
        "App Process",
        `Site:    ${site?.domain || id}\nAction:  ${action}\nElapsed: ${durationMs}ms`,
        {
          category: "site",
          target: site?.domain,
          endpoint: `/sites/${id}/app/action`,
          method: "POST",
          statusCode: 200,
          durationMs,
        }
      );
      if (showAppLogs) loadAppLogs();
    } catch (e) {
      const info = buildAlertDetails(e, {
        context: `App ${action} for ${site?.domain || id}`,
        fallback: `Failed to ${action} app`,
        category: "site",
        target: site?.domain,
      });
      showGlobalNotification("error", info.message, "App Process Failed", info.details, info.meta);
    } finally {
      setAppActionLoading(null);
    }
  };

  const loadStats = async () => {
    setStatsLoading(true);
    try {
      const data = await api.get<TrafficStats>(`/sites/${id}/stats`);
      setStats(data);
    } catch {
      setStats(null);
    } finally {
      setStatsLoading(false);
    }
  };

  const loadPhpExtensions = async () => {
    if (!site?.php_version) return;
    setPhpExtsLoading(true);
    try {
      const data = await api.get<{ installed: string[]; available: string[] }>(`/php/extensions/${site.php_version}`);
      setPhpExts(data);
    } catch {
      setPhpExts(null);
    } finally {
      setPhpExtsLoading(false);
    }
  };

  const loadEnvVars = async () => {
    try {
      const data = await api.get<{ vars: { key: string; value: string }[] }>(`/sites/${id}/env`);
      setEnvVars(data.vars);
    } catch { setEnvVars([]); }
  };

  // Accounts a site can be handed to. Admin-only endpoint, and Transfer is
  // admin-only too, so this exposes nothing the caller could not already read.
  useEffect(() => {
    if (user?.role !== "admin") return;
    api
      .get<{ id: string; email: string; role: string }[]>("/users")
      .then((rows) => setTransferTargets(rows.filter((u) => u.role !== "suspended" && u.id !== user?.id)))
      .catch(() => setTransferTargets([]));
  }, [user?.role, user?.id]);

  // Ask WHO issued it, and only when there is something to ask about.
  //
  // ⚠ This costs an agent hop (`GET /api/sites/{id}/ssl` reaches the box), so it
  // is fired only for an SSL-enabled site and it NEVER blocks the row: until it
  // answers, `sslProvenance` is null and the badge renders the neutral wording.
  // A failure is left as null for the same reason — a page that cannot reach the
  // agent must not therefore start asserting a CA.
  const loadSslProvenance = useCallback(() => {
    api
      .get<{ provenance: "foreign" | "dockpanel" | "unknown"; issuer: string | null }>(
        `/sites/${id}/ssl`,
      )
      .then((r) => setSslProvenance({ provenance: r.provenance, issuer: r.issuer }))
      .catch(() => setSslProvenance(null));
  }, [id]);

  useEffect(() => {
    if (!site?.ssl_enabled) {
      setSslProvenance(null);
      return;
    }
    loadSslProvenance();
  }, [site?.ssl_enabled, site?.domain, loadSslProvenance]);

  // Composite score augmenting the plain up/down Health Check button above —
  // computed server-side from SSL expiry + backup freshness + monitor uptime,
  // not a replacement for the on-demand check.
  useEffect(() => {
    api
      .get<{
        ssl_status: { enabled: boolean; days_until_expiry: number | null };
        backup_freshness: { last_backup: string | null; hours_since: number | null };
        uptime: { status: string | null; response_time_ms: number | null; monitor_enabled: boolean };
        score: number;
      }>(`/sites/${id}/health-summary`)
      .then(setHealthSummary)
      .catch(() => setHealthSummary(null));
  }, [id]);

  const fetchSite = useCallback(() => {
    if (!id) return;
    api
      .get<Site>(`/sites/${id}`)
      .then((s) => {
        setSite(s);
        setRateLimit(s.rate_limit != null ? String(s.rate_limit) : "");
        setMaxUpload(String(s.max_upload_mb));
        setPhpMemory(String(s.php_memory_mb));
        setPhpWorkers(String(s.php_max_workers));
        setCustomNginx(s.custom_nginx || "");
        setCspPolicy(s.csp_policy || "");
        setPermsPolicy(s.permissions_policy || "");
        setBotMode(s.bot_protection || "off");
        setBandwidthQuota(s.bandwidth_quota_mb != null ? String(s.bandwidth_quota_mb) : "");
      })
      .catch((e) => setError(e.message))
      .finally(() => setLoading(false));
  }, [id]);

  useEffect(() => {
    const ac = new AbortController();
    fetchSite();
    loadRedirects(ac.signal);
    loadProtected(ac.signal);
    loadAliases(ac.signal);
    if (desktop) {
      return () => ac.abort();
    }
    fetchStaging();
    api
      .get<{ used_bytes_this_month: number; year_month: string }>(`/sites/${id}/bandwidth-usage`, { signal: ac.signal })
      .then(setBandwidthUsage)
      .catch(() => setBandwidthUsage(null));
    return () => ac.abort();
  }, [id, fetchSite, loadRedirects, loadProtected, loadAliases, desktop]);

  const hasAppProcess = Boolean(
    site && (site.runtime === "node" || site.runtime === "python" || site.runtime === "proxy" || site.app_command)
  );

  useVisibilityInterval(
    () => {
      void loadAppStatus();
    },
    hasAppProcess ? 5000 : null,
    { immediate: true }
  );

  useVisibilityInterval(
    () => {
      void loadAppLogs(true);
    },
    showAppLogs && autoRefreshLogs ? 3000 : null
  );

  const handleDelete = async () => {
    setDeleting(true);
    try {
      await api.delete(deleteFilesOnDisk ? `/sites/${id}` : `/sites/${id}?keep_files=true`);
      showGlobalNotification(
        "info",
        deleteFilesOnDisk
          ? `Site ${site?.domain || id} and its files have been deleted`
          : `Removed ${site?.domain || id} from DockPanel (website folder & files kept on disk)`,
        deleteFilesOnDisk ? "Site Deleted" : "Site Unregistered",
        `Domain: ${site?.domain || id}\nFiles on disk: ${deleteFilesOnDisk ? "Deleted" : "Preserved"}`,
        {
          category: "site",
          target: site?.domain || id,
          dedupeKey: `site-delete:${site?.domain || id}`,
        }
      );
      navigate("/sites");
    } catch (err) {
      setError(err instanceof Error ? err.message : "Delete failed");
      setDeleting(false);
      setConfirmDelete(false);
    }
  };

  const handleProvisionSSL = async (force = false) => {
    if (!site) return;
    if (force) setForcingSsl(true); else setProvisioning(true);
    setSslMessage("");
    setForeignCertRefusal(null);
    try {
      await api.post(`/sites/${id}/ssl${force ? "?force=true" : ""}`);
      const updated = await api.get<Site>(`/sites/${id}`);
      setSite(updated);
      setSslMessage("SSL certificate provisioned successfully!");
      setSslMessageIsError(false);
    } catch (err) {
      if (err instanceof ApiError && err.code === "foreign_certificate") {
        setForeignCertRefusal({
          message: err.message,
          retry: () => handleProvisionSSL(true),
        });
      } else {
        setSslMessage(
          err instanceof Error ? err.message : "SSL provisioning failed"
        );
        setSslMessageIsError(true);
        // The server may have refused on a prerequisite (a 412 naming the DNS
        // problem). Refresh it so the callout beside the button reflects why.
        recheckDns();
      }
    } finally {
      if (force) setForcingSsl(false); else setProvisioning(false);
    }
  };

  const handleRenewSSL = async () => {
    if (!site) return;
    setRenewingSsl(true);
    setSslMessage("");
    setForeignCertRefusal(null);
    try {
      try {
        await api.post(`/ssl/${id}/renew`);
      } catch {
        await api.post(`/sites/${id}/ssl?force=true`);
      }
      const updated = await api.get<Site>(`/sites/${id}`);
      setSite(updated);
      const successText = `SSL certificate for ${site.domain} renewed successfully! New expiry: ${updated.ssl_expiry ? new Date(updated.ssl_expiry).toLocaleDateString() : 'Active'}`;
      setSslMessage(successText);
      setSslMessageIsError(false);
      showGlobalNotification("success", successText, "SSL Certificate Renewed");
    } catch (err) {
      const info = buildAlertDetails(err, {
        context: `Renew SSL certificate for ${site.domain}`,
        fallback: "SSL renewal failed",
        category: "ssl",
        target: site.domain,
      });
      setSslMessage(info.message);
      setSslMessageIsError(true);
      showGlobalNotification("error", info.message, "SSL Renewal Failed", info.details, info.meta);
    } finally {
      setRenewingSsl(false);
    }
  };

  const [dns01Loading, setDns01Loading] = useState(false);

  const handleProvisionDns01 = async (wildcard: boolean, force = false) => {
    if (!site) return;
    if (force) setForcingSsl(true); else setDns01Loading(true);
    setSslMessage("");
    setForeignCertRefusal(null);
    try {
      await api.post(`/sites/${id}/ssl/dns01`, { wildcard, force });
      const updated = await api.get<Site>(`/sites/${id}`);
      setSite(updated);
      setSslMessage(wildcard
        ? "Wildcard SSL certificate provisioned via DNS-01!"
        : "SSL certificate provisioned via DNS-01!"
      );
      setSslMessageIsError(false);
    } catch (err) {
      if (err instanceof ApiError && err.code === "foreign_certificate") {
        setForeignCertRefusal({
          message: err.message,
          retry: () => handleProvisionDns01(wildcard, true),
        });
      } else {
        setSslMessage(err instanceof Error ? err.message : "DNS-01 provisioning failed");
        setSslMessageIsError(true);
      }
    } finally {
      if (force) setForcingSsl(false); else setDns01Loading(false);
    }
  };

  if (loading) {
    return (
      <div className="p-6 lg:p-8">
        <div className="bg-dark-800 rounded-lg border border-dark-500 p-6 animate-pulse">
          <div className="h-6 bg-dark-700 rounded w-64 mb-4" />
          <div className="h-4 bg-dark-700 rounded w-32" />
        </div>
      </div>
    );
  }

  if (error || !site) {
    return (
      <div className="p-6 lg:p-8">
        <div className="bg-danger-500/10 text-danger-400 px-4 py-3 rounded-lg border border-danger-500/20">
          {error || "Site not found"}
        </div>
        <Link to="/sites" className="text-sm text-rust-400 hover:text-rust-300 mt-4 inline-block">
          &larr; Back to sites
        </Link>
      </div>
    );
  }

  return (
    <div className="p-6 lg:p-8">
      <Breadcrumbs
        items={[
          { label: "Sites", to: "/sites" },
          { label: site.domain, mono: true },
          ...(activeSiteTab === "wordpress" ? [{ label: "WordPress" }] : []),
        ]}
      />

      {/* Header */}
      <div className="flex items-start justify-between mb-6">
        <div className="flex items-start gap-4">
          <div className="w-20 h-14 rounded-lg border border-dark-600 bg-dark-800 shrink-0 overflow-hidden relative shadow-md group/thumb">
            <SiteThumbnail domain={site.domain} showRefresh className="w-full h-full" w={400} />
            <a
              href={
                desktop
                  ? (sslPort && site.ssl_enabled
                      ? buildSiteExternalUrl(site.domain, sslPort, true)
                      : buildSiteExternalUrl(site.domain, activePort, false))
                  : `${site.ssl_enabled ? "https" : "http"}://${site.domain}`
              }
              target="_blank"
              rel="noreferrer"
              className="absolute inset-0 bg-black/65 opacity-0 group-hover/thumb:opacity-100 flex items-center justify-center transition-opacity text-white text-xs font-medium gap-1"
              title="Open site in new tab"
            >
              <span>Visit</span>
              <svg className="w-3.5 h-3.5" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
                <path strokeLinecap="round" strokeLinejoin="round" d="M13.5 6H5.25A2.25 2.25 0 003 8.25v10.5A2.25 2.25 0 005.25 21h10.5A2.25 2.25 0 0018 18.75V10.5m-10.5 6L21 3m0 0h-5.25M21 3v5.25" />
              </svg>
            </a>
          </div>
          <div>
            <div className="flex items-center gap-2">
              <h1 className="text-base font-semibold text-dark-50 font-mono tracking-tight">{site.domain}</h1>
              <a
                href={
                  desktop
                    ? (sslPort && site.ssl_enabled
                        ? buildSiteExternalUrl(site.domain, sslPort, true)
                        : buildSiteExternalUrl(site.domain, activePort, false))
                    : `${site.ssl_enabled ? "https" : "http"}://${site.domain}`
                }
                target="_blank"
                rel="noreferrer"
                className="text-dark-400 hover:text-rust-400 transition-colors"
                title="Open site in new tab"
              >
                <svg className="w-3.5 h-3.5" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
                  <path strokeLinecap="round" strokeLinejoin="round" d="M13.5 6H5.25A2.25 2.25 0 003 8.25v10.5A2.25 2.25 0 005.25 21h10.5A2.25 2.25 0 0018 18.75V10.5m-10.5 6L21 3m0 0h-5.25M21 3v5.25" />
                </svg>
              </a>
            </div>
            <div className="flex items-center gap-3 mt-1.5 flex-wrap">
              <span className={`inline-flex px-2.5 py-0.5 rounded-full text-xs font-medium ${
                site.enabled === false ? "bg-warn-500/10 text-warn-400" : statusColors[site.status] || "bg-dark-700 text-dark-200"
              }`}>
                {site.enabled === false ? "disabled" : site.status}
              </span>
              <span className="text-sm text-dark-200">
                {runtimeLabels[site.runtime] || site.runtime}
              </span>
              <button disabled={checkingHealth} onClick={async () => {
                setCheckingHealth(true);
                try { const data = await api.get<{ healthy: boolean; status: number; response_time_ms: number }>(`/sites/${id}/health`); setHealth(data); }
                catch { setHealth({ healthy: false, status: 0, response_time_ms: 0 }); }
                finally { setCheckingHealth(false); }
              }} className="px-3 py-1 bg-dark-700 text-dark-100 rounded text-xs font-medium hover:bg-dark-600 disabled:opacity-50 transition-colors">
                {checkingHealth ? "Checking..." : "Health Check"}
              </button>
              {health && (
                <span className={`text-xs font-mono ${health.healthy ? "text-rust-400" : "text-danger-400"}`}>
                  {health.status > 0 ? `${health.status}` : "Down"} · {health.response_time_ms}ms
                </span>
              )}
              {healthSummary && (
                <span
                  title={[
                    `SSL: ${healthSummary.ssl_status.enabled ? (healthSummary.ssl_status.days_until_expiry != null ? `expires in ${healthSummary.ssl_status.days_until_expiry}d` : "enabled") : "not enabled"}`,
                    `Backup: ${healthSummary.backup_freshness.hours_since != null ? `${healthSummary.backup_freshness.hours_since}h ago` : "none on record"}`,
                    `Uptime: ${healthSummary.uptime.monitor_enabled ? (healthSummary.uptime.status || "unknown") : "not monitored"}`,
                  ].join(" · ")}
                  className={`inline-flex items-center gap-1 px-2 py-0.5 rounded text-xs font-mono ${
                    healthSummary.score >= 80
                      ? "bg-rust-500/10 text-rust-400"
                      : healthSummary.score >= 50
                        ? "bg-warn-500/10 text-warn-400"
                        : "bg-danger-500/10 text-danger-400"
                  }`}
                >
                  Health {healthSummary.score}
                </span>
              )}
            </div>
          </div>
        </div>
        <div>
          <div className="flex items-center gap-2 flex-wrap justify-end">
              {desktop && site && (
                <DesktopSiteActions
                  domain={site.domain}
                  siteId={site.id}
                  status={site.status}
                  onStatusChange={(newStatus) =>
                    setSite((s) => (s ? { ...s, status: newStatus } : s))
                  }
                  onError={(msg) => setError(msg)}
                />
              )}
              {/* Enable/Disable toggle */}
              <button disabled={toggling} onClick={async () => {
                setToggling(true);
                try {
                  const nextEnabled = !site?.enabled;
                  await api.put(`/sites/${id}/toggle`, { enabled: nextEnabled });
                  setSite(s => s ? { ...s, enabled: nextEnabled } : s);
                  showGlobalNotification(
                    "success",
                    `${site?.domain || "Site"} ${nextEnabled ? "enabled" : "disabled"}`,
                    nextEnabled ? "Site Enabled" : "Site Disabled",
                    `Domain: ${site?.domain || id}\nStatus: ${nextEnabled ? "Active" : "Disabled"}`,
                    { category: "site", target: site?.domain, endpoint: `/sites/${id}/toggle`, method: "PUT", statusCode: 200 }
                  );
                } catch (e) {
                  const info = buildAlertDetails(e, { context: `Toggle site ${site?.domain || id}`, fallback: "Toggle failed", category: "site", target: site?.domain });
                  setError(info.message);
                  showGlobalNotification("error", info.message, "Site Toggle Failed", info.details, info.meta);
                }
                finally { setToggling(false); }
              }} className={`px-4 py-2 rounded-lg text-sm font-medium transition-colors disabled:opacity-50 ${
                site?.enabled !== false
                  ? "bg-warn-500/10 text-warn-400 hover:bg-warn-500/20"
                  : "bg-rust-500/10 text-rust-400 hover:bg-rust-500/20"
              }`}>
                {toggling ? "..." : site?.enabled !== false ? "Disable" : "Enable"}
              </button>
              {/* Rename */}
              <button onClick={() => { setNewDomain(site?.domain || ""); setShowRename(true); setRenameMsg(""); }}
                className="px-4 py-2 bg-dark-700 text-dark-100 rounded-lg text-sm font-medium hover:bg-dark-600 transition-colors">
                Rename
              </button>
              {/* Install / Manage WordPress */}
              {(!site?.runtime || site.runtime === "php" || site.runtime === "static") && (
                site?.php_preset === "wordpress" ? (
                  <button
                    type="button"
                    onClick={() => setSearchParams(activeSiteTab === "wordpress" ? {} : { tab: "wordpress" })}
                    className={`px-4 py-2 rounded-lg text-sm font-medium transition-colors flex items-center gap-1.5 shadow-sm ${
                      activeSiteTab === "wordpress"
                        ? "bg-dark-700 text-dark-50 hover:bg-dark-600"
                        : "bg-[#0073aa] hover:bg-[#005177] text-white"
                    }`}
                    title={activeSiteTab === "wordpress" ? "Back to Site Overview" : "Manage WordPress inside this site"}
                  >
                    <svg className="w-4 h-4" viewBox="0 0 24 24" fill="currentColor">
                      <path d="M12 2C6.486 2 2 6.486 2 12s4.486 10 10 10 10-4.486 10-10S17.514 2 12 2zm0 2c1.67 0 3.214.52 4.488 1.401L5.401 16.488A7.957 7.957 0 0 1 4 12c0-4.411 3.589-8 8-8zm0 16c-1.67 0-3.214-.52-4.488-1.401L18.599 7.512A7.957 7.957 0 0 1 20 12c0 4.411-3.589 8-8 8z" />
                    </svg>
                    {activeSiteTab === "wordpress" ? "Site Overview" : "WordPress"}
                  </button>
                ) : (
                  <button
                    onClick={() => setShowInstallWpModal(true)}
                    className="px-4 py-2 bg-[#0073aa] hover:bg-[#005177] text-white rounded-lg text-sm font-medium transition-colors flex items-center gap-1.5 shadow-sm"
                    title="Install WordPress on this site"
                  >
                    <svg className="w-4 h-4" viewBox="0 0 24 24" fill="currentColor">
                      <path d="M12 2C6.486 2 2 6.486 2 12s4.486 10 10 10 10-4.486 10-10S17.514 2 12 2zm0 2c1.67 0 3.214.52 4.488 1.401L5.401 16.488A7.957 7.957 0 0 1 4 12c0-4.411 3.589-8 8-8zm0 16c-1.67 0-3.214-.52-4.488-1.401L18.599 7.512A7.957 7.957 0 0 1 20 12c0 4.411-3.589 8-8 8z" />
                    </svg>
                    Install WordPress
                  </button>
                )
              )}
              {/* Clone */}
              {
                /* Clone, Create Staging and Add Alias all end in
                   `domain_claim::ensure_claimable`, so all three are refusals for a
                   `client` — on the site they DO own, which is what made them read
                   as a fault rather than a rule. Hidden rather than disabled: a
                   disabled control still says "this is for you, later", and for
                   this role there is no later. */
                !isClient && (
                  <button
                    onClick={() => {
                      setCloneMsg("");
                      setClonedTargetId(null);
                      setShowCloneModal(true);
                    }}
                    className="px-4 py-2 bg-dark-700 text-dark-100 rounded-lg text-sm font-medium hover:bg-dark-600 transition-colors"
                  >
                    Clone
                  </button>
                )
              }
              {!desktop && user?.role === "admin" && (
                showTransfer ? (
                  <div className="flex items-center gap-2">
                    {/* Picked, not typed. The endpoint answers 404 "No account
                        with that email" on a typo, so a text field could only
                        fail late — and an operator does not carry their clients'
                        addresses in their head. */}
                    <select
                      value={transferEmail}
                      onChange={(e) => setTransferEmail(e.target.value)}
                      autoFocus
                      className="w-64 px-3 py-2 bg-dark-900 border border-dark-500 rounded-lg text-sm text-dark-100"
                    >
                      <option value="">Choose an account…</option>
                      {transferTargets.map((u) => (
                        <option key={u.id} value={u.email}>{u.email} ({u.role})</option>
                      ))}
                    </select>
                    <button
                      disabled={!transferEmail || transferring}
                      onClick={() => {
                        setTransferring(true);
                        setTransferMsg("");
                        api.post(`/sites/${id}/transfer`, { email: transferEmail })
                          .then(() => {
                            setShowTransfer(false);
                            setTransferMsg(
                              `Transferred to ${transferEmail}. You no longer own this site — ` +
                              `find it again under Sites → "All sites on this server".`
                            );
                          })
                          .catch((err) => setTransferMsg(err instanceof Error ? err.message : "Transfer failed"))
                          .finally(() => setTransferring(false));
                      }}
                      className="px-3 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium disabled:opacity-50"
                    >
                      {transferring ? "Transferring..." : "Transfer"}
                    </button>
                    <button onClick={() => setShowTransfer(false)} className="px-3 py-2 bg-dark-600 text-dark-200 rounded-lg text-sm font-medium">Cancel</button>
                  </div>
                ) : (
                  <button
                    onClick={() => setShowTransfer(true)}
                    title="Hand this site to another account. Ownership is exclusive — the current owner loses access."
                    className="px-4 py-2 bg-dark-700 text-dark-100 rounded-lg text-sm font-medium hover:bg-dark-600 transition-colors"
                  >
                    Transfer
                  </button>
                )
              )}
              <button
                onClick={() => {
                  setDeleteFilesOnDisk(true);
                  setConfirmDelete(true);
                }}
                className="px-4 py-2 bg-danger-500/10 text-danger-400 rounded-lg text-sm font-medium hover:bg-danger-500/20 transition-colors"
              >
                Delete
              </button>
            </div>
        </div>
        {confirmDelete && (
          <ConfirmDialog
            title={`Remove "${site?.domain}"?`}
            label={
              deleteFilesOnDisk
                ? `You are about to permanently delete ${site?.domain} and its files on disk.`
                : `You are about to unregister ${site?.domain} from DockPanel while keeping its folder and files on disk.`
            }
            consequences={
              desktop
                ? [
                    deleteFilesOnDisk
                      ? `Local site files for ${site?.domain} will be permanently deleted.`
                      : `Website folder & files for ${site?.domain} will be kept intact on disk (available under Discovered Folders if you scan again).`,
                    "The local hosts entry and router mapping for this domain will be removed.",
                    deleteFilesOnDisk
                      ? "Any attached local database records for this site will be cleaned up."
                      : "Site registration will be removed from DockPanel.",
                  ]
                : [
                    deleteFilesOnDisk
                      ? `All web files and directories located in /var/www/${site?.domain} will be permanently wiped.`
                      : `Website files in /var/www/${site?.domain} will be kept intact on disk.`,
                    "Nginx reverse proxy virtual host configuration will be removed and Nginx reloaded.",
                    "Active background application services (Node.js, Python, or PHP-FPM pools) will be stopped and deleted.",
                    "All SSL/TLS certificates, environment variables (.env), and associated staging clones will be removed.",
                  ]
            }
            checkbox={{
              label: "Delete website folder and files from disk",
              description: deleteFilesOnDisk
                ? "Uncheck this box if you want to remove the site from DockPanel but keep all website files and folders."
                : "Checked OFF — DockPanel will preserve your website folder and files on disk.",
              checked: deleteFilesOnDisk,
              onChange: setDeleteFilesOnDisk,
            }}
            confirmLabel={
              deleting
                ? "Deleting Site..."
                : deleteFilesOnDisk
                ? "Permanently Delete Site & Files"
                : "Remove Site (Keep Files)"
            }
            tone={deleteFilesOnDisk ? "danger" : "warn"}
            onConfirm={handleDelete}
            onCancel={() => setConfirmDelete(false)}
          />
        )}
      </div>

      <SiteSubNav
        siteId={id!}
        isWordPress={site.php_preset === "wordpress" || wpDetected}
        activeSection={activeSiteTab}
        onSelectTab={(tab) => setSearchParams(tab === "wordpress" ? { tab: "wordpress" } : {})}
      />

      {activeSiteTab === "wordpress" ? (
        <Suspense fallback={<div className="py-12 text-center text-xs font-mono text-dark-300">Loading WordPress Manager...</div>}>
          <WordPressPanel siteId={id} embedded />
        </Suspense>
      ) : (
        <>
      {/* Disabled banner */}
      {site.enabled === false && (
        <div className="mb-4 px-4 py-3 rounded-lg text-sm bg-warn-500/10 text-warn-500 border border-warn-500/20 flex items-center justify-between">
          <span>
            {site.bandwidth_suspended_at
              ? `This site was automatically disabled on ${formatDate(site.bandwidth_suspended_at)} for exceeding its monthly bandwidth quota (${site.bandwidth_quota_mb} MB). Visitors see a 503 maintenance page. Raise the quota below to restore it immediately, or it restores automatically next month.`
              : "This site is currently disabled. Visitors see a 503 maintenance page."}
          </span>
          <button disabled={toggling} onClick={async () => {
            setToggling(true);
            try {
              await api.put(`/sites/${id}/toggle`, { enabled: true });
              setSite(s => s ? { ...s, enabled: true, bandwidth_suspended_at: null } : s);
            } catch (e) { setError(e instanceof Error ? e.message : "Enable failed"); }
            finally { setToggling(false); }
          }} className="px-3 py-1 bg-rust-500 text-white rounded text-xs font-medium hover:bg-rust-600 disabled:opacity-50 shrink-0 ml-3">
            {toggling ? "..." : "Enable Now"}
          </button>
        </div>
      )}

      {/* Rename modal */}
      {showRename && (
        <div className="mb-4 p-4 rounded-lg bg-dark-800 border border-dark-600">
          <h3 className="text-sm font-medium text-dark-100 mb-3">Rename Domain</h3>
          <div className="flex items-center gap-3">
            <input type="text" value={newDomain} onChange={e => setNewDomain(e.target.value)}
              placeholder="new-domain.com"
              className="flex-1 bg-dark-700 text-dark-50 border border-dark-500 rounded-lg px-3 py-2 text-sm font-mono focus:ring-1 focus:ring-rust-500 focus:border-rust-500 outline-none" />
            <button disabled={renaming || !newDomain || newDomain === site.domain} onClick={async () => {
              setRenaming(true);
              setRenameMsg("");
              try {
                await api.put(`/sites/${id}/domain`, { new_domain: newDomain });
                setRenameMsg(`Domain renamed to ${newDomain}`);
                setSite(s => s ? { ...s, domain: newDomain } : s);
                setShowRename(false);
              } catch (e) { setRenameMsg(e instanceof Error ? e.message : "Rename failed"); }
              finally { setRenaming(false); }
            }} className="px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600 disabled:opacity-50">
              {renaming ? "Renaming..." : "Rename"}
            </button>
            <button onClick={() => setShowRename(false)} className="px-4 py-2 bg-dark-600 text-dark-100 rounded-lg text-sm hover:bg-dark-500">
              Cancel
            </button>
          </div>
          {renameMsg && (
            <p className={`mt-2 text-xs ${renameMsg.includes("renamed") ? "text-rust-400" : "text-danger-400"}`}>{renameMsg}</p>
          )}
        </div>
      )}

      {cloneMsg && (
        <div className={`mb-4 px-4 py-3 rounded-lg text-sm flex items-center justify-between gap-3 ${
          cloneMsg.includes("cloned") ? "bg-rust-500/10 text-rust-400 border border-rust-500/20" : "bg-danger-500/10 text-danger-400 border border-danger-500/20"
        }`}>
          <span>{cloneMsg}</span>
          {clonedTargetId && (
            <button
              onClick={() => navigate(`/sites/${clonedTargetId}`)}
              className="px-3 py-1 bg-rust-500 text-white rounded text-xs font-medium hover:bg-rust-600 shrink-0"
            >
              Open Cloned Site &rarr;
            </button>
          )}
        </div>
      )}
      {transferMsg && (
        <div className={`mb-4 px-4 py-3 rounded-lg text-sm ${
          transferMsg.includes("Transferred") ? "bg-rust-500/10 text-rust-400 border border-rust-500/20" : "bg-danger-500/10 text-danger-400 border border-danger-500/20"
        }`}>{transferMsg}</div>
      )}

      {/* Desktop Live Preview Tunnel & Dev Tools (Xdebug / Blueprints) */}
      {desktop && site && (
        <>
          <SiteTunnelCard siteId={site.id} domain={site.domain} />
          <SiteDevToolsStrip siteId={site.id} domain={site.domain} runtime={site.runtime} phpPreset={site.php_preset} />
        </>
      )}

      {/* Details */}
      <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
        <dl className="divide-y divide-dark-600">
          <div className="px-5 py-4 grid grid-cols-1 sm:grid-cols-3 gap-1 sm:gap-4">
            <dt className="text-sm font-medium text-dark-200">Domain</dt>
            <dd className="text-sm text-dark-50 sm:col-span-2 font-mono">{site.domain}</dd>
          </div>
          <div className="px-5 py-4 grid grid-cols-1 sm:grid-cols-3 gap-1 sm:gap-4">
            <dt className="text-sm font-medium text-dark-200">Runtime</dt>
            <dd className="text-sm text-dark-50 sm:col-span-2">
              <div className="space-y-2">
                <div className="flex items-center gap-3 flex-wrap">
                  <span>{runtimeLabels[site.runtime] || site.runtime}</span>
                  {/* #99: the reporter's workaround was deleting the site and
                      recreating it, because there was no control here at all.
                      Offered only between static and PHP — the proxying runtimes
                      move the document root, which is a different change. */}
                  {(site.runtime === "static" || site.runtime === "php") && !runtimeTarget && (
                    <button
                      type="button"
                      onClick={() => {
                        setRuntimeMessage("");
                        setRuntimePhpChoice(site.php_version || "8.3");
                        setRuntimeTarget(site.runtime === "static" ? "php" : "static");
                      }}
                      className="text-xs px-2 py-1 rounded-lg border border-dark-600 text-dark-100 hover:text-dark-50 hover:border-dark-500"
                    >
                      {site.runtime === "static" ? "Switch to PHP" : "Switch to static"}
                    </button>
                  )}
                  {switchingRuntime && <span className="text-xs text-dark-200">Switching...</span>}
                  {runtimeMessage && (
                    <span className={`text-xs ${runtimeMessage.startsWith("Switched") ? "text-rust-400" : "text-danger-400"}`}>
                      {runtimeMessage}
                    </span>
                  )}
                </div>

                {runtimeTarget === "php" && (
                  <div className="rounded-lg border border-dark-600 p-3 space-y-3">
                    <p className="text-xs text-dark-200">
                      The document root does not move — <span className="font-mono">public/</span> keeps
                      serving the files that are already there. Existing <span className="font-mono">.html</span>{" "}
                      files keep working; <span className="font-mono">.php</span> files start executing.
                    </p>
                    <PhpVersionPicker
                      className="max-w-xs"
                      value={runtimePhpChoice}
                      canInstall={user?.role === "admin"}
                      disabled={switchingRuntime}
                      onChange={(v, ready) => { setRuntimePhpChoice(v); setRuntimePhpReady(ready); }}
                    />
                    <div className="flex items-center gap-2">
                      <button
                        type="button"
                        disabled={switchingRuntime || !runtimePhpReady}
                        title={runtimePhpReady ? undefined : `PHP ${runtimePhpChoice} is not installed on this server yet — install it above first.`}
                        onClick={async () => {
                          setSwitchingRuntime(true);
                          setRuntimeMessage("");
                          try {
                            const updated = await api.put<Site>(`/sites/${id}/runtime`, {
                              runtime: "php",
                              php_version: runtimePhpChoice,
                            });
                            setSite(updated);
                            setRuntimeTarget(null);
                            setRuntimeMessage(`Switched to PHP ${runtimePhpChoice}`);
                          } catch (err) {
                            setRuntimeMessage(err instanceof Error ? err.message : "Switch failed");
                          } finally {
                            setSwitchingRuntime(false);
                          }
                        }}
                        className="text-xs px-3 py-1.5 rounded-lg bg-rust-600 text-white hover:bg-rust-500 disabled:opacity-50"
                      >
                        Switch to PHP {runtimePhpChoice}
                      </button>
                      <button
                        type="button"
                        disabled={switchingRuntime}
                        onClick={() => { setRuntimeTarget(null); setRuntimeMessage(""); }}
                        className="text-xs px-3 py-1.5 rounded-lg border border-dark-600 text-dark-100 hover:text-dark-50"
                      >
                        Cancel
                      </button>
                    </div>
                  </div>
                )}

                {runtimeTarget === "static" && (
                  <div className="rounded-lg border border-dark-600 p-3 space-y-3">
                    <p className="text-xs text-dark-200">
                      PHP stops executing on this site. Your files are not touched, and switching back
                      restores execution — but anything the PHP vhost was hiding is a static file from
                      now on, so the static vhost refuses <span className="font-mono">.php</span> source
                      and dotfiles (<span className="font-mono">.env</span>,{" "}
                      <span className="font-mono">.git/</span>) outright rather than serving them.
                      Anything else in <span className="font-mono">public/</span> — database dumps,
                      backups, <span className="font-mono">composer.json</span> — becomes publicly
                      downloadable. Move it out before switching.
                    </p>
                    <div className="flex items-center gap-2">
                      <button
                        type="button"
                        disabled={switchingRuntime}
                        onClick={async () => {
                          setSwitchingRuntime(true);
                          setRuntimeMessage("");
                          try {
                            const updated = await api.put<Site>(`/sites/${id}/runtime`, { runtime: "static" });
                            setSite(updated);
                            setRuntimeTarget(null);
                            setRuntimeMessage("Switched to static");
                          } catch (err) {
                            setRuntimeMessage(err instanceof Error ? err.message : "Switch failed");
                          } finally {
                            setSwitchingRuntime(false);
                          }
                        }}
                        className="text-xs px-3 py-1.5 rounded-lg bg-danger-600 text-white hover:bg-danger-500 disabled:opacity-50"
                      >
                        Switch to static
                      </button>
                      <button
                        type="button"
                        disabled={switchingRuntime}
                        onClick={() => { setRuntimeTarget(null); setRuntimeMessage(""); }}
                        className="text-xs px-3 py-1.5 rounded-lg border border-dark-600 text-dark-100 hover:text-dark-50"
                      >
                        Cancel
                      </button>
                    </div>
                  </div>
                )}
              </div>
            </dd>
          </div>
          {site.proxy_port && (
            <div className="px-5 py-4 grid grid-cols-1 sm:grid-cols-3 gap-1 sm:gap-4">
              <dt className="text-sm font-medium text-dark-200">Proxy Port</dt>
              <dd className="text-sm text-dark-50 sm:col-span-2 font-mono">{site.proxy_port}</dd>
            </div>
          )}
          {site.runtime === "php" && (
            <div className="px-5 py-4 grid grid-cols-1 sm:grid-cols-3 gap-1 sm:gap-4">
              <dt className="text-sm font-medium text-dark-200">PHP Version</dt>
              <dd className="text-sm sm:col-span-2">
                <div className="space-y-2">
                  <div className="flex items-center gap-3">
                    {/* Picking a version this server does not have used to fire
                        the switch anyway and surface the agent's refusal. The
                        picker now knows, holds the selection back, and offers the
                        install — then switches once the version really works. */}
                    <PhpVersionPicker
                      className="max-w-xs"
                      value={phpChoice || site.php_version || "8.3"}
                      canInstall={user?.role === "admin"}
                      disabled={switchingPhp}
                      onChange={async (newVersion, ready) => {
                        setPhpChoice(newVersion);
                        if (!ready || newVersion === site.php_version) return;
                        const startedAt = typeof performance !== "undefined" ? performance.now() : Date.now();
                        setSwitchingPhp(true);
                        setPhpMessage("");
                        try {
                          const updated = await api.put<Site>(`/sites/${id}/php`, { version: newVersion });
                          const durationMs = Math.max(1, Math.round((typeof performance !== "undefined" ? performance.now() : Date.now()) - startedAt));
                          setSite(updated);
                          setPhpMessage(`Switched to PHP ${newVersion}`);
                          showGlobalNotification(
                            "success",
                            `Switched ${site.domain} to PHP ${newVersion}`,
                            "PHP Version Updated",
                            `Site:     ${site.domain}\nRuntime:  PHP ${newVersion} (previous: PHP ${site.php_version})\nElapsed:  ${durationMs}ms`,
                            {
                              category: "php",
                              target: site.domain,
                              endpoint: `/sites/${id}/php`,
                              method: "PUT",
                              statusCode: 200,
                              durationMs,
                            }
                          );
                        } catch (err) {
                          const info = buildAlertDetails(err, {
                            context: `Switch ${site.domain} to PHP ${newVersion}`,
                            fallback: "Switch failed",
                            category: "php",
                            target: site.domain,
                          });
                          setPhpMessage(info.message);
                          showGlobalNotification("error", info.message, "PHP Switch Failed", info.details, info.meta);
                          // Put the control back on what the site is actually
                          // running. Leaving it on the version that just failed
                          // states the switch happened, and — because the guard
                          // above short-circuits when the selection already
                          // equals the current version — makes retrying the same
                          // version impossible without picking a third one first.
                          setPhpChoice(site.php_version || "");
                        } finally {
                          setSwitchingPhp(false);
                        }
                      }}
                    />
                    {switchingPhp && (
                      <span className="text-xs text-dark-200">Switching...</span>
                    )}
                    {phpMessage && (
                      <span className={`text-xs ${phpMessage.includes("Switched") ? "text-rust-400" : "text-danger-400"}`}>
                        {phpMessage}
                      </span>
                    )}
                  </div>
                </div>
              </dd>
            </div>
          )}
          {site.runtime === "php" && site.php_preset && site.php_preset !== "generic" && (
            <div className="px-5 py-4 grid grid-cols-1 sm:grid-cols-3 gap-1 sm:gap-4">
              <dt className="text-sm font-medium text-dark-200">Framework</dt>
              <dd className="text-sm text-dark-50 sm:col-span-2 capitalize">{site.php_preset}</dd>
            </div>
          )}
          {desktop && (
          <div className="px-5 py-4 grid grid-cols-1 sm:grid-cols-3 gap-1 sm:gap-4 items-start sm:items-center">
            <dt className="text-sm font-medium text-dark-200">Local SSL (HTTPS)</dt>
            <dd className="text-sm sm:col-span-2 flex items-center gap-3 flex-wrap">
              {sslPort ? (
                <a
                  href={buildSiteExternalUrl(site.domain, sslPort, true)}
                  target="_blank"
                  rel="noreferrer"
                  className="inline-flex items-center gap-1.5 text-rust-400 hover:underline font-mono text-xs"
                >
                  <span>✓ HTTPS Active ({sslPort === 443 ? "Port 443" : `Port ${sslPort}`}) — mkcert Local CA</span>
                </a>
              ) : (
                <span className="text-xs text-warn-400">HTTPS listener inactive — click Provision Local SSL</span>
              )}
              <button
                type="button"
                disabled={provisioningLocalSsl}
                onClick={async () => {
                  const startedAt = typeof performance !== "undefined" ? performance.now() : Date.now();
                  setProvisioningLocalSsl(true);
                  try {
                    const res = await api.post<{ ssl_port?: number | null; message?: string }>(`/sites/${id}/ssl/provision`, {});
                    const durationMs = Math.max(1, Math.round((typeof performance !== "undefined" ? performance.now() : Date.now()) - startedAt));
                    if (typeof res?.ssl_port === "number") setSslPort(res.ssl_port);
                    showGlobalNotification(
                      "success",
                      res?.message || `Local SSL enabled for ${site.domain}`,
                      "Local SSL Issued",
                      `Domain:   ${site.domain}\nHTTPS:    ${res?.ssl_port ? `Port ${res.ssl_port}` : "Active"}\nElapsed:  ${durationMs}ms`,
                      {
                        category: "ssl",
                        target: site.domain,
                        endpoint: `/sites/${id}/ssl/provision`,
                        method: "POST",
                        statusCode: 200,
                        durationMs,
                      }
                    );
                  } catch (err) {
                    const info = buildAlertDetails(err, {
                      context: `Provision Local SSL for ${site.domain}`,
                      fallback: "Failed to enable local SSL",
                      category: "ssl",
                      target: site.domain,
                    });
                    showGlobalNotification("error", info.message, "Local SSL Failed", info.details, info.meta);
                  } finally {
                    setProvisioningLocalSsl(false);
                  }
                }}
                className="px-2.5 py-1 bg-dark-700 hover:bg-dark-600 text-dark-100 rounded text-xs font-medium disabled:opacity-50"
              >
                {provisioningLocalSsl ? "Issuing Cert..." : "Issue / Refresh SSL"}
              </button>
            </dd>
          </div>
          )}
          {!desktop && (
          <div className="px-5 py-4 grid grid-cols-1 sm:grid-cols-3 gap-1 sm:gap-4">
            <dt className="text-sm font-medium text-dark-200">SSL</dt>
            <dd className="text-sm sm:col-span-2">
              {site.ssl_enabled ? (
                <div className="space-y-1">
                  <span className="inline-flex items-center gap-1 text-rust-400">
                    <svg className="w-4 h-4" fill="currentColor" viewBox="0 0 20 20">
                      <path fillRule="evenodd" d="M10 1a4.5 4.5 0 0 0-4.5 4.5V9H5a2 2 0 0 0-2 2v6a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2v-6a2 2 0 0 0-2-2h-.5V5.5A4.5 4.5 0 0 0 10 1Zm3 8V5.5a3 3 0 1 0-6 0V9h6Z" clipRule="evenodd" />
                    </svg>
                    {sslProvenance?.provenance === "foreign" && sslProvenance.issuer
                      ? `Enabled (${sslProvenance.issuer})`
                      : sslProvenance?.provenance === "dockpanel"
                        ? "Enabled (Let's Encrypt)"
                        : "Enabled"}
                  </span>
                  {site.ssl_expiry && (
                    <p className="text-xs text-dark-200">
                      Expires: {new Date(site.ssl_expiry).toLocaleDateString()}
                    </p>
                  )}
                  {sslProvenance?.provenance === "foreign" && (
                    <p className="text-xs text-dark-300">
                      DockPanel did not issue this certificate and will not renew it. Renew it
                      wherever it was issued, then install the replacement here.
                    </p>
                  )}
                  {/* ⛔ THE CONTROL THAT WAS MISSING. Three separate refusals in
                      this product tell the operator to "install a replacement
                      under the site's SSL tab" — the renew door, the security
                      scanner's declined-renewal alert and the DNS-01 renewal
                      plan. Every SSL control, the upload form included, used to
                      live in the `else` branch below, so once SSL was on there
                      was nothing on this page to act on. Revoke is admin-only
                      and the certificate list's controls are admin-only too, so
                      a site's own non-admin owner holding a commercial
                      certificate had NO reachable path at all: the panel
                      correctly declined to renew, then named a control that did
                      not exist. The form itself is shared with the `else`
                      branch — see below the ternary — so this is a disclosure,
                      not a second copy. */}
                  {site.status === "active" && (
                    <div className="pt-2 flex flex-col gap-2">
                      <div className="flex items-center gap-3 flex-wrap">
                        <button
                          type="button"
                          onClick={handleRenewSSL}
                          disabled={renewingSsl || provisioning}
                          className="inline-flex items-center gap-1.5 px-3 py-1.5 bg-rust-500/15 border border-rust-500/30 text-rust-400 hover:bg-rust-500/25 rounded-md text-xs font-medium disabled:opacity-50 transition-colors"
                        >
                          {renewingSsl ? (
                            <>
                              <div className="w-3.5 h-3.5 border-2 border-rust-400/30 border-t-rust-400 rounded-full animate-spin" />
                              Renewing Certificate...
                            </>
                          ) : (
                            <>
                              <svg className="w-3.5 h-3.5" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
                                <path strokeLinecap="round" strokeLinejoin="round" d="M16.023 9.348h4.992v-.001M2.985 19.644v-4.992m0 0h4.992m-4.993 0 3.181 3.183a8.25 8.25 0 0 0 13.803-3.7M4.031 9.865a8.25 8.25 0 0 1 13.803-3.7l3.181 3.182m0-4.991v4.99" />
                              </svg>
                              Renew Certificate (Let's Encrypt)
                            </>
                          )}
                        </button>
                        <button
                          type="button"
                          onClick={() => setShowSslUpload(!showSslUpload)}
                          aria-expanded={showSslUpload}
                          className="text-xs text-dark-300 hover:text-dark-100 underline decoration-dotted underline-offset-2 transition-colors"
                        >
                          {showSslUpload ? "Hide certificate upload" : "Replace certificate"}
                        </button>
                      </div>
                      <p className="text-xs text-dark-400">
                        Renew automatically from Let's Encrypt or paste a custom certificate & private key.
                      </p>
                    </div>
                  )}
                </div>
              ) : (
                <div>
                  <div className="flex items-center gap-3 flex-wrap">
                    <span className="text-dark-300">Not configured</span>
                    {site.status === "active" && (
                      <>
                        <button
                          onClick={() => handleProvisionSSL()}
                          disabled={provisioning || prereqBlocks(dnsPrereq)}
                          title={prereqBlocks(dnsPrereq) ? dnsPrereq?.title : undefined}
                          className="px-3 py-1 bg-rust-500 text-white rounded-md text-xs font-medium hover:bg-rust-600 disabled:opacity-50 transition-colors"
                        >
                          {provisioning ? "Securing..." : "Secure this site"}
                        </button>
                        <button
                          type="button"
                          onClick={() => {
                            const next = !showSslOptions;
                            setShowSslOptions(next);
                            // Collapsing the section must also close the upload
                            // form it opened, or the textareas stay on screen
                            // with nothing visible explaining them.
                            if (!next) setShowSslUpload(false);
                          }}
                          aria-expanded={showSslOptions}
                          className="text-xs text-dark-300 hover:text-dark-100 underline decoration-dotted underline-offset-2 transition-colors"
                        >
                          Other options
                        </button>
                      </>
                    )}
                  </div>
                  {site.status === "active" && !showSslOptions && (
                    <p className="mt-1.5 text-xs text-dark-400">
                      Issues a free Let&apos;s Encrypt certificate and renews it automatically.
                    </p>
                  )}
                  {site.status === "active" && showSslOptions && (
                    <div className="mt-3 space-y-2 border-l-2 border-dark-600 pl-3">
                      <div>
                        <button
                          onClick={() => handleProvisionDns01(false)}
                          disabled={dns01Loading || provisioning}
                          className="px-3 py-1 bg-accent-500/20 text-accent-400 rounded-md text-xs font-medium hover:bg-accent-500/30 disabled:opacity-50 transition-colors"
                        >
                          {dns01Loading ? "Provisioning..." : "Verify via Cloudflare DNS"}
                        </button>
                        <p className="mt-1 text-xs text-dark-400">
                          For when port 80 cannot be reached from the internet. Needs a Cloudflare
                          API token (DNS-01 challenge).
                        </p>
                      </div>
                      <div>
                        <button
                          onClick={() => handleProvisionDns01(true)}
                          disabled={dns01Loading || provisioning}
                          className="px-3 py-1 bg-accent-500/10 text-accent-300 rounded-md text-xs font-medium hover:bg-accent-500/20 disabled:opacity-50 transition-colors"
                        >
                          {dns01Loading ? "..." : "Wildcard certificate"}
                        </button>
                        <p className="mt-1 text-xs text-dark-400">
                          Covers every subdomain (<span className="font-mono">*.{site.domain}</span>).
                          Also via Cloudflare DNS.
                        </p>
                      </div>
                      <div>
                        <button
                          onClick={() => setShowSslUpload(!showSslUpload)}
                          className="px-3 py-1 bg-dark-700 text-dark-100 rounded-md text-xs font-medium hover:bg-dark-600 transition-colors"
                        >
                          Upload my own certificate
                        </button>
                        <p className="mt-1 text-xs text-dark-400">
                          Paste a certificate and private key you already hold. You renew it yourself.
                        </p>
                      </div>
                    </div>
                  )}
                  {/* The prerequisite itself: what is wrong, what we expected,
                      what we saw, and the exact record to create. */}
                  {site.status === "active" && (
                    <PrereqCallout
                      prereq={dnsPrereq}
                      onRecheck={recheckDns}
                      checking={dnsChecking}
                      className="mt-3"
                    />
                  )}
                </div>
              )}

              {/* ⛔ SHARED BY BOTH BRANCHES, WHICH IS THE WHOLE POINT — hoisted
                  out of the `else` above rather than copied into the `true`
                  side. Two instances would mean two `showSslUpload` reads of one
                  state and a second success handler to drift, and a duplicated
                  form is exactly what a later reader deletes "as dead code" from
                  whichever branch they happened to be looking at. Every piece of
                  state it touches was already declared at component scope, so
                  the move needs no lifting and no props. */}
              {showSslUpload && (
                <div className="mt-3 space-y-3">
                  <textarea value={sslCert} onChange={e => setSslCert(e.target.value)}
                    placeholder={"-----BEGIN CERTIFICATE-----\n...\n-----END CERTIFICATE-----"}
                    rows={4} className="w-full px-3 py-2 bg-dark-900 border border-dark-500 rounded-lg text-xs font-mono text-dark-100 focus:ring-2 focus:ring-accent-500 outline-none" />
                  <textarea value={sslKey} onChange={e => setSslKey(e.target.value)}
                    placeholder={"-----BEGIN PRIVATE KEY-----\n...\n-----END PRIVATE KEY-----"}
                    rows={4} className="w-full px-3 py-2 bg-dark-900 border border-dark-500 rounded-lg text-xs font-mono text-dark-100 focus:ring-2 focus:ring-accent-500 outline-none" />
                  <button disabled={uploadingSsl || !sslCert || !sslKey} onClick={async () => {
                    setUploadingSsl(true);
                    setSslMessage("");
                    try {
                      await api.post(`/sites/${id}/ssl/upload`, { certificate: sslCert, private_key: sslKey });
                      setSslMessage("Custom SSL certificate installed successfully!");
                      setSslMessageIsError(false);
                      setSslCert(""); setSslKey(""); setShowSslUpload(false);
                      const updated = await api.get<Site>(`/sites/${id}`);
                      setSite(updated);
                      // The badge names the issuer, so replacing the certificate
                      // must re-ask who issued it. `ssl_enabled` was already true
                      // on a replace, so the effect keyed on it does NOT re-run.
                      loadSslProvenance();
                    } catch (e) {
                      setSslMessage(e instanceof Error ? e.message : "Upload failed");
                      setSslMessageIsError(true);
                    }
                    finally { setUploadingSsl(false); }
                  }} className="px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600 disabled:opacity-50">
                    {uploadingSsl ? "Installing..." : "Install Certificate"}
                  </button>
                </div>
              )}

              {/* The refusal that used to be a dead end. The agent's
                  provision writer declines by default over a certificate
                  this product did not issue — correct, since a purchased
                  wildcard or an Origin CA cert is a paid asset nobody asked
                  to have replaced — but until this control existed the only
                  way past it was `dockpanel ssl provision --force` on the
                  CLI, with the panel's own button offering no path forward
                  at all. This asks the SAME confirmation the CLI's `--force`
                  requires: read what would be lost, then say so explicitly. */}
              {foreignCertRefusal && (
                <div
                  role="alert"
                  className="mt-3 px-3 py-2 rounded text-xs bg-warn-500/10 text-warn-400 border border-warn-500/20 space-y-2"
                >
                  <p>{foreignCertRefusal.message}</p>
                  <div className="flex items-center gap-3">
                    <button
                      type="button"
                      disabled={forcingSsl}
                      onClick={foreignCertRefusal.retry}
                      className="px-3 py-1 bg-danger-500/20 text-danger-400 rounded-md text-xs font-medium hover:bg-danger-500/30 disabled:opacity-50 transition-colors"
                    >
                      {forcingSsl ? "Replacing..." : "Replace it anyway"}
                    </button>
                    <button
                      type="button"
                      disabled={forcingSsl}
                      onClick={() => setForeignCertRefusal(null)}
                      className="text-xs text-dark-300 hover:text-dark-100 underline decoration-dotted underline-offset-2 transition-colors"
                    >
                      Cancel
                    </button>
                  </div>
                </div>
              )}

              {/* The result of the button the user just pressed, BESIDE that
                  button. This used to render ~1400 lines further down the
                  page, at the very bottom of the document — so a perfectly
                  good 412 explaining the DNS problem was on screen but
                  nowhere the user would ever look, and clicking "Let's
                  Encrypt" appeared to do nothing at all (s252 F1). */}
              {sslMessage && (
                <div
                  role="alert"
                  className={`mt-3 px-3 py-2 rounded text-xs ${
                    sslMessageIsError
                      ? "bg-danger-500/10 text-danger-400 border border-danger-500/20"
                      : "bg-rust-500/10 text-rust-400 border border-rust-500/20"
                  }`}
                >
                  {sslMessage}
                </div>
              )}
            </dd>
          </div>
          )}
          <div className="px-5 py-4 grid grid-cols-1 sm:grid-cols-3 gap-1 sm:gap-4">
            <dt className="text-sm font-medium text-dark-200">Status</dt>
            <dd className="text-sm sm:col-span-2">
              <span className={`inline-flex px-2.5 py-0.5 rounded-full text-xs font-medium ${statusColors[site.status] || "bg-dark-700 text-dark-200"}`}>
                {site.status}
              </span>
            </dd>
          </div>
          <div className="px-5 py-4 grid grid-cols-1 sm:grid-cols-3 gap-1 sm:gap-4">
            <dt className="text-sm font-medium text-dark-200">Created</dt>
            <dd className="text-sm text-dark-50 sm:col-span-2">
              {formatDate(site.created_at)}
            </dd>
          </div>
          <div className="px-5 py-4 grid grid-cols-1 sm:grid-cols-3 gap-1 sm:gap-4">
            <dt className="text-sm font-medium text-dark-200">Last Updated</dt>
            <dd className="text-sm text-dark-50 sm:col-span-2">
              {formatDate(site.updated_at || site.created_at)}
            </dd>
          </div>
        </dl>
      </div>

      {/* Quick actions */}
      <div className="grid grid-cols-2 sm:grid-cols-3 lg:grid-cols-6 gap-4 mt-6">
        <Link
          to={`/sites/${id}/files`}
          className="bg-dark-800 rounded-lg border border-dark-500 p-5 hover:border-accent-400 hover:shadow-sm transition-all group"
        >
          <div className="flex items-center gap-3">
            <div className="p-2 bg-warn-500/10 rounded-lg text-warn-400 group-hover:bg-warn-500/20 transition-colors">
              <svg className="w-5 h-5" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={1.5}>
                <path strokeLinecap="round" strokeLinejoin="round" d="M2.25 12.75V12A2.25 2.25 0 0 1 4.5 9.75h15A2.25 2.25 0 0 1 21.75 12v.75m-8.69-6.44-2.12-2.12a1.5 1.5 0 0 0-1.061-.44H4.5A2.25 2.25 0 0 0 2.25 6v12a2.25 2.25 0 0 0 2.25 2.25h15A2.25 2.25 0 0 0 21.75 18V9a2.25 2.25 0 0 0-2.25-2.25h-5.379a1.5 1.5 0 0 1-1.06-.44Z" />
              </svg>
            </div>
            <div>
              <p className="text-sm font-medium text-dark-50">File Manager</p>
              <p className="text-xs text-dark-200">Browse & edit files</p>
            </div>
          </div>
        </Link>
        {!desktop && (
        <Link
          to={`/terminal?site=${id}`}
          className="bg-dark-800 rounded-lg border border-dark-500 p-5 hover:border-accent-400 hover:shadow-sm transition-all group"
        >
          <div className="flex items-center gap-3">
            <div className="p-2 bg-dark-500/10 rounded-lg text-dark-400 group-hover:bg-dark-500/20 transition-colors">
              <svg className="w-5 h-5" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={1.5}>
                <path strokeLinecap="round" strokeLinejoin="round" d="m6.75 7.5 3 2.25-3 2.25m4.5 0h3m-9 8.25h13.5A2.25 2.25 0 0 0 21 18V6a2.25 2.25 0 0 0-2.25-2.25H5.25A2.25 2.25 0 0 0 3 6v12a2.25 2.25 0 0 0 2.25 2.25Z" />
              </svg>
            </div>
            <div>
              <p className="text-sm font-medium text-dark-50">Terminal</p>
              <p className="text-xs text-dark-200">SSH-like access</p>
            </div>
          </div>
        </Link>
        )}
        <Link
          to={`/sites/${id}/backups`}
          className="bg-dark-800 rounded-lg border border-dark-500 p-5 hover:border-accent-400 hover:shadow-sm transition-all group"
        >
          <div className="flex items-center gap-3">
            <div className="p-2 bg-rust-500/10 rounded-lg text-rust-500 group-hover:bg-accent-500/20 transition-colors">
              <svg className="w-5 h-5" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={1.5}>
                <path strokeLinecap="round" strokeLinejoin="round" d="M20.25 7.5l-.625 10.632a2.25 2.25 0 0 1-2.247 2.118H6.622a2.25 2.25 0 0 1-2.247-2.118L3.75 7.5m8.25 3v6.75m0 0-3-3m3 3 3-3M3.375 7.5h17.25c.621 0 1.125-.504 1.125-1.125v-1.5c0-.621-.504-1.125-1.125-1.125H3.375c-.621 0-1.125.504-1.125 1.125v1.5c0 .621.504 1.125 1.125 1.125Z" />
              </svg>
            </div>
            <div>
              <p className="text-sm font-medium text-dark-50">Backups</p>
              <p className="text-xs text-dark-200">Create & restore</p>
            </div>
          </div>
        </Link>
        {!desktop && (
        <Link
          to={`/sites/${id}/crons`}
          className="bg-dark-800 rounded-lg border border-dark-500 p-5 hover:border-accent-400 hover:shadow-sm transition-all group"
        >
          <div className="flex items-center gap-3">
            <div className="p-2 bg-accent-600/10 rounded-lg text-accent-400 group-hover:bg-accent-600/20 transition-colors">
              <svg className="w-5 h-5" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={1.5}>
                <path strokeLinecap="round" strokeLinejoin="round" d="M12 6v6h4.5m4.5 0a9 9 0 1 1-18 0 9 9 0 0 1 18 0Z" />
              </svg>
            </div>
            <div>
              <p className="text-sm font-medium text-dark-50">Cron Jobs</p>
              <p className="text-xs text-dark-200">Scheduled tasks</p>
            </div>
          </div>
        </Link>
        )}
        <Link
          to={`/sites/${id}/deploy`}
          className="bg-dark-800 rounded-lg border border-dark-500 p-5 hover:border-accent-400 hover:shadow-sm transition-all group"
        >
          <div className="flex items-center gap-3">
            <div className="p-2 bg-rust-500/10 rounded-lg text-rust-400 group-hover:bg-rust-500/20 transition-colors">
              <svg className="w-5 h-5" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={1.5}>
                <path strokeLinecap="round" strokeLinejoin="round" d="M17.25 6.75 22.5 12l-5.25 5.25m-10.5 0L1.5 12l5.25-5.25m7.5-3-4.5 16.5" />
              </svg>
            </div>
            <div>
              <p className="text-sm font-medium text-dark-50">{desktop ? "Git Repository" : "Git & Deploy"}</p>
              <p className="text-xs text-dark-200">{desktop ? "Init & connect repo" : "Init repo & deploy"}</p>
            </div>
          </div>
        </Link>
        {(!site.runtime || site.runtime === "php" || site.runtime === "static" || site.php_preset === "wordpress") && (
          site.php_preset === "wordpress" ? (
            <button
              type="button"
              onClick={() => setSearchParams({ tab: "wordpress" })}
              className="bg-dark-800 rounded-lg border border-dark-500 p-5 hover:border-accent-400 hover:shadow-sm transition-all group text-left"
            >
              <div className="flex items-center gap-3">
                <div className="p-2 bg-accent-500/10 rounded-lg text-accent-400 group-hover:bg-accent-500/20 transition-colors">
                  <svg className="w-5 h-5" viewBox="0 0 24 24" fill="currentColor">
                    <path d="M12 2C6.486 2 2 6.486 2 12s4.486 10 10 10 10-4.486 10-10S17.514 2 12 2zm0 2c1.67 0 3.214.52 4.488 1.401L5.401 16.488A7.957 7.957 0 0 1 4 12c0-4.411 3.589-8 8-8zm0 16c-1.67 0-3.214-.52-4.488-1.401L18.599 7.512A7.957 7.957 0 0 1 20 12c0 4.411-3.589 8-8 8z" />
                  </svg>
                </div>
                <div>
                  <p className="text-sm font-medium text-dark-50">WordPress</p>
                  <p className="text-xs text-dark-200">Manage WP</p>
                </div>
              </div>
            </button>
          ) : (
            <button
              onClick={() => setShowInstallWpModal(true)}
              className="bg-dark-800 rounded-lg border border-dashed border-dark-500 hover:border-accent-400 p-5 hover:shadow-sm transition-all group text-left"
            >
              <div className="flex items-center gap-3">
                <div className="p-2 bg-accent-500/10 rounded-lg text-accent-400 group-hover:bg-accent-500/20 transition-colors">
                  <svg className="w-5 h-5" viewBox="0 0 24 24" fill="currentColor">
                    <path d="M12 2C6.486 2 2 6.486 2 12s4.486 10 10 10 10-4.486 10-10S17.514 2 12 2zm0 2c1.67 0 3.214.52 4.488 1.401L5.401 16.488A7.957 7.957 0 0 1 4 12c0-4.411 3.589-8 8-8zm0 16c-1.67 0-3.214-.52-4.488-1.401L18.599 7.512A7.957 7.957 0 0 1 20 12c0 4.411-3.589 8-8 8z" />
                  </svg>
                </div>
                <div>
                  <p className="text-sm font-medium text-dark-50">Install WordPress</p>
                  <p className="text-xs text-accent-400 font-medium">1-Click Setup</p>
                </div>
              </div>
            </button>
          )
        )}
      </div>

      {/* Application Process & Lifecycle (Node/Python/Proxy apps) */}
      {(site.runtime === "node" || site.runtime === "python" || site.runtime === "proxy" || site.app_command) && (
        <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden mt-6 shadow-md">
          <div className="px-5 py-4 border-b border-dark-600 flex items-center justify-between flex-wrap gap-3">
            <div className="flex items-center gap-3">
              <div className="p-2 bg-rust-500/10 rounded-lg text-rust-400">
                <svg className="w-5 h-5" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={1.5}>
                  <path strokeLinecap="round" strokeLinejoin="round" d="M5.25 14.25h13.5m-13.5 0a3 3 0 0 1-3-3m3 3a3 3 0 1 0 0 6h13.5a3 3 0 1 0 0-6m-16.5-3a3 3 0 0 1 3-3h13.5a3 3 0 0 1 3 3m-19.5 0a4.5 4.5 0 0 1 .9-2.7L5.75 5.1a4.5 4.5 0 0 1 3.6-1.85h5.3a4.5 4.5 0 0 1 3.6 1.85l2.1 3.45a4.5 4.5 0 0 1 .9 2.7" />
                </svg>
              </div>
              <div>
                <h2 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">
                  Application Process & Service ({site.runtime.toUpperCase()})
                </h2>
                <div className="flex items-center gap-2 mt-0.5">
                  {appStatus?.active_state === "active" && appStatus?.sub_state === "running" ? (
                    <span className="flex items-center gap-1.5 text-xs text-rust-400 font-medium font-mono">
                      <span className="w-2 h-2 rounded-full bg-rust-400 animate-pulse" />
                      Running (PID: {appStatus.pid})
                    </span>
                  ) : appStatus?.active_state === "active" ? (
                    <span className="flex items-center gap-1.5 text-xs text-warn-400 font-medium font-mono">
                      <span className="w-2 h-2 rounded-full bg-warn-400 animate-pulse" />
                      Restarting / {appStatus.sub_state}
                    </span>
                  ) : appStatus?.active_state === "failed" ? (
                    <span className="flex items-center gap-1.5 text-xs text-danger-400 font-medium font-mono">
                      <span className="w-2 h-2 rounded-full bg-danger-400" />
                      Failed / Crashed (exit code: {appStatus.exit_code ?? 1})
                    </span>
                  ) : appStatus?.active_state === "inactive" ? (
                    <span className="flex items-center gap-1.5 text-xs text-dark-400 font-medium font-mono">
                      <span className="w-2 h-2 rounded-full bg-dark-500" />
                      Stopped
                    </span>
                  ) : (
                    <span className="text-xs text-dark-400 font-mono">Checking service...</span>
                  )}
                </div>
              </div>
            </div>

            {/* Action Controls */}
            <div className="flex items-center gap-2">
              <button
                type="button"
                onClick={() => handleAppAction("start")}
                disabled={appActionLoading !== null || (appStatus?.active_state === "active" && appStatus?.sub_state === "running")}
                className="px-3 py-1.5 bg-rust-500/10 text-rust-400 hover:bg-rust-500/20 disabled:opacity-40 text-xs font-semibold rounded-lg transition-colors flex items-center gap-1"
              >
                {appActionLoading === "start" ? "Starting..." : "▶ Start"}
              </button>
              <button
                type="button"
                onClick={() => handleAppAction("restart")}
                disabled={appActionLoading !== null}
                className="px-3 py-1.5 bg-dark-700 hover:bg-dark-600 text-dark-100 disabled:opacity-40 text-xs font-semibold rounded-lg transition-colors flex items-center gap-1"
              >
                {appActionLoading === "restart" ? "Restarting..." : "↻ Restart"}
              </button>
              <button
                type="button"
                onClick={() => handleAppAction("stop")}
                disabled={appActionLoading !== null || appStatus?.active_state !== "active"}
                className="px-3 py-1.5 bg-danger-500/10 text-danger-400 hover:bg-danger-500/20 disabled:opacity-40 text-xs font-semibold rounded-lg transition-colors flex items-center gap-1"
              >
                {appActionLoading === "stop" ? "Stopping..." : "⏹ Stop"}
              </button>
              <Link
                to={`/sites/${id}/deploy`}
                className="px-3 py-1.5 bg-rust-500 hover:bg-rust-600 text-white text-xs font-semibold rounded-lg transition-colors flex items-center gap-1 ml-1"
              >
                🚀 Git Deploy
              </Link>
            </div>
          </div>

          <div className="p-5">
            <div className="grid grid-cols-2 sm:grid-cols-4 gap-4 text-xs font-mono">
              <div className="p-3 bg-dark-900 rounded-lg border border-dark-700">
                <span className="text-dark-400 block mb-1">Service Unit</span>
                <span className="text-dark-100 font-semibold truncate block" title={appStatus?.service_name}>
                  {appStatus?.service_name || `dockpanel-app-${site.domain.replace(/\./g, "-")}`}
                </span>
              </div>
              <div className="p-3 bg-dark-900 rounded-lg border border-dark-700">
                <span className="text-dark-400 block mb-1">Internal Target</span>
                <span className="text-rust-400 font-semibold block">
                  127.0.0.1:{site.proxy_port || appStatus?.proxy_port || "5000"}
                </span>
              </div>
              <div className="p-3 bg-dark-900 rounded-lg border border-dark-700">
                <span className="text-dark-400 block mb-1">Exec Command</span>
                <span className="text-dark-100 font-semibold truncate block" title={site.app_command || "npm start"}>
                  {site.app_command || "npm start"}
                </span>
              </div>
              <div className="p-3 bg-dark-900 rounded-lg border border-dark-700">
                <span className="text-dark-400 block mb-1">Memory Usage</span>
                <span className="text-dark-100 font-semibold block">
                  {appStatus?.memory_bytes ? `${(appStatus.memory_bytes / 1024 / 1024).toFixed(1)} MB` : "—"}
                </span>
              </div>
            </div>

            {/* Live Logs Collapsible */}
            <div className="mt-4 pt-4 border-t border-dark-700">
              <div className="flex items-center justify-between">
                <button
                  type="button"
                  onClick={() => {
                    const next = !showAppLogs;
                    setShowAppLogs(next);
                    if (next) loadAppLogs();
                  }}
                  className="text-xs font-mono text-dark-200 hover:text-dark-50 flex items-center gap-1.5 font-medium"
                >
                  <span>{showAppLogs ? "▲ Hide Service Console Logs" : "▼ View Live Service Console Logs"}</span>
                </button>

                {showAppLogs && (
                  <div className="flex items-center gap-3">
                    <label className="flex items-center gap-1.5 text-xs text-dark-300 font-mono cursor-pointer">
                      <input
                        type="checkbox"
                        checked={autoRefreshLogs}
                        onChange={(e) => setAutoRefreshLogs(e.target.checked)}
                        className="rounded border-dark-600"
                      />
                      Auto-refresh (3s)
                    </label>
                    <button
                      type="button"
                      onClick={() => void loadAppLogs(false)}
                      disabled={appLogsLoading}
                      className="text-xs text-dark-300 hover:text-dark-100 font-mono underline"
                    >
                      {appLogsLoading ? "Refreshing..." : "Refresh"}
                    </button>
                  </div>
                )}
              </div>

              {showAppLogs && (
                <div className="mt-3 bg-dark-950 border border-dark-700 rounded-lg p-3 overflow-hidden shadow-inner">
                  <pre className="text-xs font-mono text-dark-200 max-h-64 overflow-y-auto whitespace-pre-wrap break-words leading-relaxed select-text">
                    {appLogs || (appLogsLoading ? "Fetching logs from journalctl..." : "No logs available.")}
                  </pre>
                </div>
              )}
            </div>
          </div>
        </div>
      )}

      {/* Resource Limits */}
      {desktop && site && (
        <>
          <SiteProcessesPanel siteId={site.id} />
          <SiteLocalCronPanel siteId={site.id} />
        </>
      )}

      {site.status === "active" && (
        <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden mt-6">
          <div className="px-5 py-4 border-b border-dark-600">
            <h2 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Resource Limits</h2>
          </div>
          <div className="p-5 space-y-4">
            <div className="grid grid-cols-2 sm:grid-cols-4 gap-4">
              {!desktop && (
              <div>
                <label htmlFor="dp-sitedetail-1" className="block text-xs font-medium text-dark-200 mb-1">Rate Limit (req/s per IP)</label>
                <input id="dp-sitedetail-1"
                  type="number"
                  value={rateLimit}
                  onChange={(e) => setRateLimit(e.target.value)}
                  placeholder="Unlimited"
                  min="1"
                  max="10000"
                  className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none"
                />
              </div>
              )}
              <div>
                <label htmlFor="dp-sitedetail-2" className="block text-xs font-medium text-dark-200 mb-1">Max Upload (MB)</label>
                <input id="dp-sitedetail-2"
                  type="number"
                  value={maxUpload}
                  onChange={(e) => setMaxUpload(e.target.value)}
                  min="1"
                  max="10240"
                  className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none"
                />
              </div>
              {!desktop && (
              <div>
                <label htmlFor="dp-sitedetail-3" className="block text-xs font-medium text-dark-200 mb-1">Bandwidth Quota (MB/mo)</label>
                <input id="dp-sitedetail-3"
                  type="number"
                  value={bandwidthQuota}
                  onChange={(e) => setBandwidthQuota(e.target.value)}
                  placeholder="Unlimited"
                  min="1"
                  className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none"
                />
              </div>
              )}
              {site.runtime === "php" && (
                <>
                  <div>
                    <label htmlFor="dp-sitedetail-4" className="block text-xs font-medium text-dark-200 mb-1">PHP Memory (MB)</label>
                    <input id="dp-sitedetail-4"
                      type="number"
                      value={phpMemory}
                      onChange={(e) => setPhpMemory(e.target.value)}
                      min="32"
                      max="4096"
                      className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none"
                    />
                  </div>
                  <div>
                    <label htmlFor="dp-sitedetail-5" className="block text-xs font-medium text-dark-200 mb-1">PHP Workers</label>
                    <input id="dp-sitedetail-5"
                      type="number"
                      value={phpWorkers}
                      onChange={(e) => setPhpWorkers(e.target.value)}
                      min="1"
                      max={desktop ? 8 : 100}
                      className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none"
                    />
                  </div>
                </>
              )}
            </div>
            {/* Custom Nginx Directives */}
            {!desktop && (
            <div>
              <label htmlFor="dp-sitedetail-6" className="block text-xs font-medium text-dark-200 mb-1">
                Custom Nginx Directives <span className="text-dark-300 font-normal">(injected into server block)</span>
              </label>
              <textarea id="dp-sitedetail-6"
                value={customNginx}
                onChange={(e) => setCustomNginx(e.target.value)}
                rows={4}
                placeholder={"# Example:\n# add_header X-Custom-Header \"value\";\n# location /api { proxy_pass http://localhost:3000; }"}
                spellCheck={false}
                className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm font-mono focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none resize-y"
              />
              <p className="text-[10px] text-dark-300 mt-1">
                Config is validated before applying. Invalid directives will be rejected.
              </p>
            </div>
            )}

            {!desktop && bandwidthUsage && (
              <div>
                <div className="flex items-center justify-between text-xs text-dark-300 mb-1">
                  <span>
                    Bandwidth this month ({bandwidthUsage.year_month}):{" "}
                    {(bandwidthUsage.used_bytes_this_month / 1024 / 1024).toFixed(1)} MB
                    {site.bandwidth_quota_mb ? ` of ${site.bandwidth_quota_mb} MB` : " (unlimited)"}
                  </span>
                </div>
                {site.bandwidth_quota_mb != null && (
                  <div className="w-full h-1.5 bg-dark-700 rounded-full overflow-hidden">
                    <div
                      className={`h-full rounded-full ${
                        bandwidthUsage.used_bytes_this_month / 1024 / 1024 > site.bandwidth_quota_mb
                          ? "bg-danger-500"
                          : bandwidthUsage.used_bytes_this_month / 1024 / 1024 > site.bandwidth_quota_mb * 0.8
                          ? "bg-warn-500"
                          : "bg-rust-500"
                      }`}
                      style={{
                        width: `${Math.min(
                          100,
                          (bandwidthUsage.used_bytes_this_month / 1024 / 1024 / site.bandwidth_quota_mb) * 100
                        )}%`,
                      }}
                    />
                  </div>
                )}
              </div>
            )}

            <div className="flex items-center justify-between">
              <p className="text-xs text-dark-300">
                {!desktop ? `${rateLimit ? `${rateLimit} req/s per IP` : "No rate limit"} · ` : ""}
                {maxUpload} MB uploads
                {site.runtime === "php" ? ` · ${phpMemory} MB memory · ${phpWorkers} workers` : ""}
                {!desktop ? (bandwidthQuota ? ` · ${bandwidthQuota} MB/mo bandwidth` : " · Unlimited bandwidth") : ""}
              </p>
              <div className="flex items-center gap-3">
                {limitsMessage && (
                  <span className={`text-xs ${limitsMessage.includes("saved") ? "text-rust-400" : "text-danger-400"}`}>
                    {limitsMessage}
                  </span>
                )}
                <button
                  disabled={savingLimits}
                  onClick={async () => {
                    setSavingLimits(true);
                    setLimitsMessage("");
                    try {
                      const updated = await api.put<Site>(`/sites/${id}/limits`, {
                        rate_limit: rateLimit ? parseInt(rateLimit) : null,
                        max_upload_mb: parseInt(maxUpload) || 64,
                        php_memory_mb: parseInt(phpMemory) || 256,
                        php_max_workers: parseInt(phpWorkers) || (desktop ? 4 : 5),
                        custom_nginx: customNginx || null,
                        bandwidth_quota_mb: bandwidthQuota ? parseInt(bandwidthQuota) : null,
                      });
                      setSite(updated);
                      setLimitsMessage(
                        updated.enabled && site.enabled === false
                          ? "Limits saved — site re-enabled"
                          : "Limits saved"
                      );
                    } catch (err) {
                      setLimitsMessage(err instanceof Error ? err.message : "Save failed");
                    } finally {
                      setSavingLimits(false);
                    }
                  }}
                  className="px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600 disabled:opacity-50 transition-colors"
                >
                  {savingLimits ? "Saving..." : "Apply Limits"}
                </button>
              </div>
            </div>
          </div>
        </div>
      )}

      {!desktop && (
      <>
      {/* FastCGI Cache — PHP sites only */}
      {site.runtime === "php" && site.status === "active" && (
        <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden mt-6">
          <div className="px-5 py-4 border-b border-dark-600 flex items-center justify-between">
            <h2 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">FastCGI Cache</h2>
            <span className={`inline-flex px-2.5 py-0.5 rounded-full text-xs font-medium ${
              site.fastcgi_cache ? "bg-rust-500/10 text-rust-400" : "bg-dark-700 text-dark-300"
            }`}>
              {site.fastcgi_cache ? "Enabled" : "Disabled"}
            </span>
          </div>
          <div className="p-5 space-y-4">
            <p className="text-sm text-dark-200">
              Caches PHP responses at the Nginx level. Dramatically improves page load times for WordPress, Laravel, and other PHP applications. Logged-in users and POST requests bypass the cache automatically.
            </p>
            <div className="flex items-center gap-3">
              <button
                disabled={cacheToggling}
                onClick={async () => {
                  setCacheToggling(true);
                  setCacheMsg("");
                  try {
                    await api.put(`/sites/${id}/fastcgi-cache`, { enabled: !site.fastcgi_cache });
                    setSite(s => s ? { ...s, fastcgi_cache: !s.fastcgi_cache } : s);
                    setCacheMsg(site.fastcgi_cache ? "Cache disabled" : "Cache enabled");
                  } catch (e) {
                    setCacheMsg(e instanceof Error ? e.message : "Toggle failed");
                  } finally {
                    setCacheToggling(false);
                  }
                }}
                className={`px-4 py-2 rounded-lg text-sm font-medium transition-colors disabled:opacity-50 ${
                  site.fastcgi_cache
                    ? "bg-warn-500/10 text-warn-400 hover:bg-warn-500/20"
                    : "bg-rust-500 text-white hover:bg-rust-600"
                }`}
              >
                {cacheToggling ? "..." : site.fastcgi_cache ? "Disable Cache" : "Enable Cache"}
              </button>
              {site.fastcgi_cache && (
                <button
                  disabled={cachePurging}
                  onClick={async () => {
                    setCachePurging(true);
                    setCacheMsg("");
                    try {
                      await api.post(`/sites/${id}/fastcgi-cache/purge`);
                      setCacheMsg("Cache purged");
                    } catch (e) {
                      setCacheMsg(e instanceof Error ? e.message : "Purge failed");
                    } finally {
                      setCachePurging(false);
                    }
                  }}
                  className="px-4 py-2 bg-dark-700 text-dark-100 rounded-lg text-sm font-medium hover:bg-dark-600 disabled:opacity-50 transition-colors"
                >
                  {cachePurging ? "Purging..." : "Purge Cache"}
                </button>
              )}
              {cacheMsg && (
                <span className={`text-xs ${cacheMsg.includes("failed") || cacheMsg.includes("Failed") ? "text-danger-400" : "text-rust-400"}`}>
                  {cacheMsg}
                </span>
              )}
            </div>
          </div>
        </div>
      )}

      {/* Redis Object Cache — PHP sites only */}
      {site.runtime === "php" && site.status === "active" && (
        <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden mt-6">
          <div className="px-5 py-4 border-b border-dark-600 flex items-center justify-between">
            <h2 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Redis Object Cache</h2>
            <div className="flex items-center gap-2">
              {site.redis_cache && (
                <span className="text-[10px] font-mono text-dark-400">DB {site.redis_db}</span>
              )}
              <span className={`inline-flex px-2.5 py-0.5 rounded-full text-xs font-medium ${
                site.redis_cache ? "bg-rust-500/10 text-rust-400" : "bg-dark-700 text-dark-300"
              }`}>
                {site.redis_cache ? "Enabled" : "Disabled"}
              </span>
            </div>
          </div>
          <div className="p-5 space-y-4">
            <p className="text-sm text-dark-200">
              Caches database queries and PHP objects in Redis for dramatically faster page loads. Essential for WordPress + WooCommerce. Each site uses an isolated Redis database.
            </p>
            <div className="flex items-center gap-3">
              <button
                disabled={redisToggling}
                onClick={async () => {
                  setRedisToggling(true);
                  setRedisMsg("");
                  try {
                    const result = await api.put<{ redis_cache: boolean; redis_db?: number }>(`/sites/${id}/redis-cache`, { enabled: !site.redis_cache });
                    setSite(s => s ? { ...s, redis_cache: result.redis_cache, redis_db: result.redis_db ?? s.redis_db } : s);
                    setRedisMsg(site.redis_cache ? "Redis cache disabled" : "Redis cache enabled");
                  } catch (e) {
                    setRedisMsg(e instanceof Error ? e.message : "Toggle failed");
                  } finally {
                    setRedisToggling(false);
                  }
                }}
                className={`px-4 py-2 rounded-lg text-sm font-medium transition-colors disabled:opacity-50 ${
                  site.redis_cache
                    ? "bg-warn-500/10 text-warn-400 hover:bg-warn-500/20"
                    : "bg-rust-500 text-white hover:bg-rust-600"
                }`}
              >
                {redisToggling ? "..." : site.redis_cache ? "Disable Redis" : "Enable Redis"}
              </button>
              {site.redis_cache && (
                <button
                  disabled={redisPurging}
                  onClick={async () => {
                    setRedisPurging(true);
                    setRedisMsg("");
                    try {
                      await api.post(`/sites/${id}/redis-cache/purge`);
                      setRedisMsg("Redis cache flushed");
                    } catch (e) {
                      setRedisMsg(e instanceof Error ? e.message : "Flush failed");
                    } finally {
                      setRedisPurging(false);
                    }
                  }}
                  className="px-4 py-2 bg-dark-700 text-dark-100 rounded-lg text-sm font-medium hover:bg-dark-600 disabled:opacity-50 transition-colors"
                >
                  {redisPurging ? "Flushing..." : "Flush Cache"}
                </button>
              )}
              {redisMsg && (
                <span className={`text-xs ${redisMsg.includes("failed") || redisMsg.includes("Failed") ? "text-danger-400" : "text-rust-400"}`}>
                  {redisMsg}
                </span>
              )}
            </div>
          </div>
        </div>
      )}

      {/* SFTP Access */}
      {site.status === "active" && (
        <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden mt-6">
          <div className="px-5 py-4 border-b border-dark-600 flex items-center justify-between">
            <h2 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">SFTP Access</h2>
            <span className={`inline-flex px-2.5 py-0.5 rounded-full text-xs font-medium ${
              site.sftp_enabled ? "bg-rust-500/10 text-rust-400" : "bg-dark-700 text-dark-300"
            }`}>
              {site.sftp_enabled ? "Enabled" : "Disabled"}
            </span>
          </div>
          <div className="p-5 space-y-4">
            <p className="text-sm text-dark-200">
              Gives this site its own Linux account, chrooted to its own files — nothing outside this
              site is ever reachable over the connection. Enabling it re-owns the site's existing
              content directory; this only happens once, when you click Enable.
            </p>
            {site.sftp_enabled && site.sftp_uid != null && (
              <div className="grid grid-cols-2 gap-3 text-xs font-mono">
                <div>
                  <div className="text-dark-400 uppercase tracking-wide mb-1">Username</div>
                  <div className="text-dark-100">sftp{site.sftp_uid}</div>
                </div>
                <div>
                  <div className="text-dark-400 uppercase tracking-wide mb-1">Host / Port</div>
                  <div className="text-dark-100">{site.domain} / 22</div>
                </div>
              </div>
            )}
            <div className="flex items-center gap-3">
              <button
                disabled={sftpToggling}
                onClick={async () => {
                  setSftpToggling(true);
                  setSftpMsg("");
                  setSftpPassword(null);
                  try {
                    const path = site.sftp_enabled ? "disable" : "enable";
                    const result = await api.post<{ sftp_enabled: boolean }>(`/sites/${id}/sftp/${path}`);
                    // sftp_uid isn't in this response — the toggle endpoints only
                    // confirm the new state; re-fetching the site is what picks up
                    // the allocated uid after an enable.
                    setSite(s => s ? { ...s, sftp_enabled: result.sftp_enabled } : s);
                    if (result.sftp_enabled) {
                      const fresh = await api.get<Site>(`/sites/${id}`);
                      setSite(fresh);
                    }
                    setSftpMsg(site.sftp_enabled ? "SFTP disabled" : "SFTP enabled");
                  } catch (e) {
                    setSftpMsg(e instanceof Error ? e.message : "Toggle failed");
                  } finally {
                    setSftpToggling(false);
                  }
                }}
                className={`px-4 py-2 rounded-lg text-sm font-medium transition-colors disabled:opacity-50 ${
                  site.sftp_enabled
                    ? "bg-warn-500/10 text-warn-400 hover:bg-warn-500/20"
                    : "bg-rust-500 text-white hover:bg-rust-600"
                }`}
              >
                {sftpToggling ? "..." : site.sftp_enabled ? "Disable SFTP" : "Enable SFTP"}
              </button>
              {site.sftp_enabled && (
                <button
                  disabled={sftpResetting}
                  onClick={async () => {
                    setSftpResetting(true);
                    setSftpMsg("");
                    try {
                      const result = await api.post<{ password: string }>(`/sites/${id}/sftp/reset-password`);
                      setSftpPassword(result.password);
                    } catch (e) {
                      setSftpMsg(e instanceof Error ? e.message : "Reset failed");
                    } finally {
                      setSftpResetting(false);
                    }
                  }}
                  className="px-4 py-2 bg-dark-700 text-dark-100 rounded-lg text-sm font-medium hover:bg-dark-600 disabled:opacity-50 transition-colors"
                >
                  {sftpResetting ? "Resetting..." : "Reset Password"}
                </button>
              )}
              {sftpMsg && (
                <span className={`text-xs ${sftpMsg.includes("failed") || sftpMsg.includes("Failed") ? "text-danger-400" : "text-rust-400"}`}>
                  {sftpMsg}
                </span>
              )}
            </div>
            {sftpPassword && (
              <div className="bg-dark-900 rounded-lg border border-accent-500/30 p-4">
                <div className="flex items-center justify-between mb-2">
                  <h3 className="text-xs font-medium text-accent-400 uppercase font-mono tracking-widest">
                    Password Reset Successful
                  </h3>
                  <button
                    onClick={() => setSftpPassword(null)}
                    className="text-dark-400 hover:text-dark-200 text-sm"
                    aria-label="Dismiss"
                  >
                    &times;
                  </button>
                </div>
                <p className="text-xs text-dark-300 mb-2">Save this password now — it will not be shown again after you leave this page.</p>
                <div className="flex items-center gap-2">
                  <code className="flex-1 bg-dark-800 border border-dark-500 rounded-lg px-3 py-2 text-sm font-mono text-dark-50">
                    {sftpPassword}
                  </code>
                  <button
                    onClick={() => copyToClipboard(sftpPassword, "sftp_password")}
                    className="shrink-0 px-3 py-2 bg-dark-700 text-dark-200 rounded-lg text-xs hover:bg-dark-600 transition-colors"
                  >
                    {copied === "sftp_password" ? "Copied!" : "Copy"}
                  </button>
                </div>
              </div>
            )}
          </div>
        </div>
      )}

      {/* WAF (ModSecurity) */}
      {site.status === "active" && (
        <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden mt-6">
          <div className="px-5 py-4 border-b border-dark-600 flex items-center justify-between">
            <h2 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Web Application Firewall</h2>
            <div className="flex items-center gap-2">
              {site.waf_enabled && (
                <span className={`text-[10px] font-mono ${site.waf_mode === "prevention" ? "text-danger-400" : "text-warn-400"}`}>
                  {site.waf_mode === "prevention" ? "Blocking" : "Detection"}
                </span>
              )}
              <span className={`inline-flex px-2.5 py-0.5 rounded-full text-xs font-medium ${
                site.waf_enabled ? "bg-rust-500/10 text-rust-400" : "bg-dark-700 text-dark-300"
              }`}>
                {site.waf_enabled ? "Active" : "Off"}
              </span>
            </div>
          </div>
          <div className="p-5 space-y-4">
            <p className="text-sm text-dark-200">
              ModSecurity WAF with OWASP Core Rule Set. Protects against SQL injection, XSS, RCE, and other OWASP Top 10 attacks. Start in Detection mode to monitor without blocking.
            </p>
            <div className="flex items-center gap-3 flex-wrap">
              <button
                disabled={wafToggling}
                onClick={async () => {
                  setWafToggling(true);
                  setWafMsg("");
                  try {
                    const result = await api.put<{ waf_enabled: boolean; waf_mode: string }>(`/sites/${id}/waf`, {
                      enabled: !site.waf_enabled,
                      mode: site.waf_enabled ? "detection" : "detection",
                    });
                    setSite(s => s ? { ...s, waf_enabled: result.waf_enabled, waf_mode: result.waf_mode } : s);
                    setWafMsg(site.waf_enabled ? "WAF disabled" : "WAF enabled (detection mode)");
                  } catch (e) {
                    setWafMsg(e instanceof Error ? e.message : "Toggle failed");
                  } finally {
                    setWafToggling(false);
                  }
                }}
                className={`px-4 py-2 rounded-lg text-sm font-medium transition-colors disabled:opacity-50 ${
                  site.waf_enabled
                    ? "bg-warn-500/10 text-warn-400 hover:bg-warn-500/20"
                    : "bg-rust-500 text-white hover:bg-rust-600"
                }`}
              >
                {wafToggling ? "..." : site.waf_enabled ? "Disable WAF" : "Enable WAF"}
              </button>
              {site.waf_enabled && (
                <>
                  <button
                    disabled={wafToggling}
                    onClick={async () => {
                      setWafToggling(true);
                      setWafMsg("");
                      const newMode = site.waf_mode === "prevention" ? "detection" : "prevention";
                      try {
                        const result = await api.put<{ waf_enabled: boolean; waf_mode: string }>(`/sites/${id}/waf`, {
                          enabled: true,
                          mode: newMode,
                        });
                        setSite(s => s ? { ...s, waf_mode: result.waf_mode } : s);
                        setWafMsg(`Switched to ${newMode} mode`);
                      } catch (e) {
                        setWafMsg(e instanceof Error ? e.message : "Mode switch failed");
                      } finally {
                        setWafToggling(false);
                      }
                    }}
                    className={`px-4 py-2 rounded-lg text-sm font-medium transition-colors disabled:opacity-50 ${
                      site.waf_mode === "prevention"
                        ? "bg-danger-500/10 text-danger-400 hover:bg-danger-500/20"
                        : "bg-warn-500/10 text-warn-400 hover:bg-warn-500/20"
                    }`}
                  >
                    {site.waf_mode === "prevention" ? "Switch to Detection" : "Switch to Prevention"}
                  </button>
                  <button
                    disabled={wafLogsLoading}
                    onClick={async () => {
                      setWafLogsLoading(true);
                      try {
                        const result = await api.get<{ events: typeof wafLogs }>(`/sites/${id}/waf/logs`);
                        setWafLogs(result.events || []);
                      } catch { setWafLogs(null); }
                      finally { setWafLogsLoading(false); }
                    }}
                    className="px-4 py-2 bg-dark-700 text-dark-100 rounded-lg text-sm font-medium hover:bg-dark-600 disabled:opacity-50 transition-colors"
                  >
                    {wafLogsLoading ? "Loading..." : "View Events"}
                  </button>
                </>
              )}
              {wafMsg && (
                <span className={`text-xs ${wafMsg.includes("failed") || wafMsg.includes("Failed") ? "text-danger-400" : "text-rust-400"}`}>
                  {wafMsg}
                </span>
              )}
            </div>
            {!wafLogsLoading && wafLogs !== null && wafLogs.length === 0 && (
              <p className="text-xs text-dark-300 mt-2">No WAF events recorded. Events appear when the firewall detects suspicious requests.</p>
            )}
            {wafLogs && wafLogs.length > 0 && (
              <div className="mt-3 bg-dark-900 rounded-lg border border-dark-600 overflow-x-auto max-h-64 overflow-y-auto">
                <table className="w-full text-xs">
                  <thead className="sticky top-0 bg-dark-900">
                    <tr className="border-b border-dark-600">
                      <th className="text-left px-3 py-2 text-dark-300 font-mono">Time</th>
                      <th className="text-left px-3 py-2 text-dark-300 font-mono">IP</th>
                      <th className="text-left px-3 py-2 text-dark-300 font-mono">URI</th>
                      <th className="text-left px-3 py-2 text-dark-300 font-mono">Rule</th>
                      <th className="text-left px-3 py-2 text-dark-300 font-mono">Action</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-dark-700">
                    {wafLogs.map((evt, i) => (
                      <tr key={i} className="hover:bg-dark-800/50">
                        <td className="px-3 py-1.5 text-dark-200 font-mono whitespace-nowrap">{evt.timestamp?.slice(0, 19) || "-"}</td>
                        <td className="px-3 py-1.5 text-dark-200 font-mono">{evt.client_ip || "-"}</td>
                        <td className="px-3 py-1.5 text-dark-200 font-mono truncate max-w-[200px]">{evt.uri || "-"}</td>
                        <td className="px-3 py-1.5 text-warn-400 truncate max-w-[250px]">{evt.rule_message || "-"}</td>
                        <td className="px-3 py-1.5">
                          <span className={`px-1.5 py-0.5 rounded text-[10px] font-medium ${
                            evt.action === "blocked" ? "bg-danger-500/15 text-danger-400" : "bg-dark-600 text-dark-200"
                          }`}>{evt.action}</span>
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </div>
        </div>
      )}

      {/* Security Headers (CSP) */}
      <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden mt-6">
        <div className="px-5 py-4 border-b border-dark-600">
          <h2 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Security Headers</h2>
          <p className="text-xs text-dark-200 mt-1">Content-Security-Policy and Permissions-Policy headers per site</p>
        </div>
        <div className="p-5 space-y-4">
          <div>
            <label htmlFor="dp-sitedetail-7" className="block text-sm font-medium text-dark-100 mb-1">Content-Security-Policy</label>
            <textarea id="dp-sitedetail-7"
              value={cspPolicy}
              onChange={(e) => setCspPolicy(e.target.value)}
              placeholder="default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: https:;"
              rows={3}
              className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm font-mono focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none"
            />
            <div className="flex flex-wrap gap-2 mt-2">
              {[
                { label: "WordPress", value: "default-src 'self'; script-src 'self' 'unsafe-inline' 'unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' data: https:; font-src 'self' data:; connect-src 'self';" },
                { label: "SPA", value: "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: https:; connect-src 'self' https:; font-src 'self';" },
                { label: "Strict", value: "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; font-src 'self'; connect-src 'self'; base-uri 'self'; form-action 'self';" },
              ].map(preset => (
                <button key={preset.label} onClick={() => setCspPolicy(preset.value)}
                  className="px-2 py-1 bg-dark-700 text-dark-200 rounded text-xs hover:bg-dark-600 transition-colors"
                >{preset.label}</button>
              ))}
              {cspPolicy && <button onClick={() => setCspPolicy("")} className="px-2 py-1 bg-dark-700 text-dark-200 rounded text-xs hover:bg-dark-600">Clear</button>}
            </div>
          </div>
          <div>
            <label htmlFor="dp-sitedetail-8" className="block text-sm font-medium text-dark-100 mb-1">Permissions-Policy</label>
            <input id="dp-sitedetail-8"
              type="text"
              value={permsPolicy}
              onChange={(e) => setPermsPolicy(e.target.value)}
              placeholder="camera=(), microphone=(), geolocation=()"
              className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm font-mono focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none"
            />
          </div>
          {headersMsg && <p className={`text-xs ${headersMsg.includes("Saved") ? "text-rust-400" : "text-danger-400"}`}>{headersMsg}</p>}
          <button
            onClick={async () => {
              setHeadersSaving(true); setHeadersMsg("");
              try {
                await api.put(`/sites/${id}/security-headers`, {
                  csp_policy: cspPolicy || null,
                  permissions_policy: permsPolicy || null,
                });
                setSite(s => s ? { ...s, csp_policy: cspPolicy || null, permissions_policy: permsPolicy || null } : s);
                setHeadersMsg("Saved — nginx reloaded");
              } catch (e) { setHeadersMsg(e instanceof Error ? e.message : "Failed"); }
              finally { setHeadersSaving(false); }
            }}
            disabled={headersSaving}
            className="px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600 disabled:opacity-50 transition-colors"
          >{headersSaving ? "Saving..." : "Save Headers"}</button>
        </div>
      </div>

      {/* Bot Protection */}
      <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden mt-6">
        <div className="px-5 py-4 border-b border-dark-600 flex items-center justify-between">
          <div>
            <h2 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Bot Protection</h2>
            <p className="text-xs text-dark-200 mt-1">Block scrapers and bad bots. Legitimate search engines (Google, Bing) are always allowed.</p>
          </div>
          <span className={`inline-flex px-2.5 py-0.5 rounded-full text-xs font-medium ${
            botMode !== "off" ? "bg-rust-500/10 text-rust-400" : "bg-dark-700 text-dark-300"
          }`}>
            {botMode === "off" ? "Off" : botMode === "rate-limit" ? "Rate Limit" : botMode === "challenge" ? "JS Challenge" : "Block"}
          </span>
        </div>
        <div className="p-5 space-y-3">
          <div className="grid grid-cols-2 sm:grid-cols-4 gap-2">
            {[
              { mode: "off", label: "Off", desc: "No bot protection" },
              { mode: "rate-limit", label: "Rate Limit", desc: "5 req/s per IP for all traffic" },
              { mode: "challenge", label: "JS Challenge", desc: "Browser verification via cookie" },
              { mode: "block", label: "Block", desc: "Block known bad bot user-agents" },
            ].map(opt => (
              <button
                key={opt.mode}
                onClick={async () => {
                  setBotSaving(true); setBotMsg("");
                  try {
                    await api.put(`/sites/${id}/bot-protection`, { mode: opt.mode });
                    setBotMode(opt.mode);
                    setSite(s => s ? { ...s, bot_protection: opt.mode } : s);
                    setBotMsg(`Bot protection: ${opt.label}`);
                  } catch (e) { setBotMsg(e instanceof Error ? e.message : "Failed"); }
                  finally { setBotSaving(false); }
                }}
                disabled={botSaving}
                className={`p-3 rounded-lg border text-left transition-colors ${
                  botMode === opt.mode
                    ? "border-rust-500 bg-rust-500/10"
                    : "border-dark-500 hover:border-dark-400"
                }`}
              >
                <div className="text-sm font-medium text-dark-50">{opt.label}</div>
                <div className="text-xs text-dark-300 mt-0.5">{opt.desc}</div>
              </button>
            ))}
          </div>
          {botMsg && <p className="text-xs text-rust-400">{botMsg}</p>}
        </div>
      </div>

      {/* Image Optimization */}
      {site.status === "active" && (site.runtime === "php" || site.runtime === "static") && (
        <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden mt-6">
          <div className="px-5 py-4 border-b border-dark-600">
            <h2 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Image Optimization</h2>
          </div>
          <div className="p-5 space-y-4">
            <p className="text-sm text-dark-200">
              Convert images to WebP or AVIF for smaller file sizes and faster page loads. Original files are preserved — optimized versions are served automatically by nginx.
            </p>
            <div className="flex items-center gap-3 flex-wrap">
              <button
                disabled={imgOptRunning}
                onClick={async () => {
                  setImgOptRunning(true);
                  setImgOptResult(null);
                  try {
                    const result = await api.post<typeof imgOptResult>(`/sites/${id}/optimize-images`, { format: "webp", quality: 80 });
                    setImgOptResult(result);
                  } catch (e) {
                    setImgOptResult({ converted: 0, total_images: 0, saved_mb: "0", format: "error" });
                  } finally {
                    setImgOptRunning(false);
                  }
                }}
                className="px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600 disabled:opacity-50 transition-colors"
              >
                {imgOptRunning ? "Converting..." : "Convert to WebP"}
              </button>
              <button
                disabled={imgOptRunning}
                onClick={async () => {
                  setImgOptRunning(true);
                  setImgOptResult(null);
                  try {
                    const result = await api.post<typeof imgOptResult>(`/sites/${id}/optimize-images`, { format: "avif", quality: 70 });
                    setImgOptResult(result);
                  } catch (e) {
                    setImgOptResult({ converted: 0, total_images: 0, saved_mb: "0", format: "error" });
                  } finally {
                    setImgOptRunning(false);
                  }
                }}
                className="px-4 py-2 bg-dark-700 text-dark-100 rounded-lg text-sm font-medium hover:bg-dark-600 disabled:opacity-50 transition-colors"
              >
                {imgOptRunning ? "..." : "Convert to AVIF"}
              </button>
              {imgOptResult && imgOptResult.format !== "error" && (
                <span className="text-xs text-rust-400">
                  {imgOptResult.converted}/{imgOptResult.total_images} converted, {imgOptResult.saved_mb}MB saved ({imgOptResult.format?.toUpperCase()})
                </span>
              )}
            </div>
          </div>
        </div>
      )}

      {/* Staging Environment */}
      {site.status === "active" && !site.parent_site_id && (
        <div id="staging-section" className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden mt-6">
          <div className="px-5 py-4 border-b border-dark-600 flex items-center justify-between">
            <h2 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Staging Environment</h2>
            {staging?.exists && staging.site && (
              <span className={`inline-flex px-2.5 py-0.5 rounded-full text-xs font-medium ${statusColors[staging.site.status] || "bg-dark-700 text-dark-200"}`}>
                {staging.site.status}
              </span>
            )}
          </div>
          <div className="p-5">
            {staging?.exists && staging.site ? (
              <div className="space-y-4">
                {/* Staging info */}
                <div className="grid grid-cols-2 sm:grid-cols-4 gap-4">
                  <div>
                    <p className="text-xs font-medium text-dark-200 mb-1">Domain</p>
                    <a
                      href={`http://${staging.site.domain}`}
                      target="_blank"
                      rel="noopener noreferrer"
                      className="text-sm text-rust-400 hover:text-rust-300 font-mono"
                    >
                      {staging.site.domain}
                    </a>
                  </div>
                  <div>
                    <p className="text-xs font-medium text-dark-200 mb-1">Last Synced</p>
                    <p className="text-sm text-dark-50">
                      {staging.site.synced_at ? formatDate(staging.site.synced_at) : "Never"}
                    </p>
                  </div>
                  <div>
                    <p className="text-xs font-medium text-dark-200 mb-1">Disk Usage</p>
                    <p className="text-sm text-dark-50">
                      {staging.disk_usage_bytes != null
                        ? staging.disk_usage_bytes < 1048576
                          ? `${Math.round(staging.disk_usage_bytes / 1024)} KB`
                          : `${(staging.disk_usage_bytes / 1048576).toFixed(1)} MB`
                        : "—"}
                    </p>
                  </div>
                  <div>
                    <p className="text-xs font-medium text-dark-200 mb-1">Created</p>
                    <p className="text-sm text-dark-50">{formatDate(staging.site.created_at)}</p>
                  </div>
                </div>

                {/* Inline staging confirmation bar */}
                {pendingConfirm && (
                  <div className={`px-4 py-3 rounded-lg border flex items-center justify-between ${
                    pendingConfirm.type === "staging_delete" ? "border-danger-500/30 bg-danger-500/5" : "border-warn-500/30 bg-warn-500/5"
                  }`}>
                    <span className={`text-xs font-mono ${pendingConfirm.type === "staging_delete" ? "text-danger-400" : "text-warn-400"}`}>
                      {pendingConfirm.label}
                    </span>
                    <div className="flex items-center gap-2 shrink-0 ml-4">
                      <button onClick={executeConfirm} className="px-3 py-1.5 bg-danger-500 text-white text-xs font-bold uppercase tracking-wider hover:bg-danger-600 transition-colors">
                        Confirm
                      </button>
                      <button onClick={() => setPendingConfirm(null)} className="px-3 py-1.5 bg-dark-600 text-dark-200 text-xs font-bold uppercase tracking-wider hover:bg-dark-500 transition-colors">
                        Cancel
                      </button>
                    </div>
                  </div>
                )}

                {/* Staging actions */}
                <div className="flex items-center gap-2 pt-2 border-t border-dark-600">
                  <button
                    disabled={stagingLoading}
                    onClick={async () => {
                      setStagingLoading(true);
                      setStagingMessage("");
                      try {
                        await api.post(`/sites/${id}/staging/sync`);
                        setStagingMessage("Files synced from production");
                        fetchStaging();
                      } catch (e) {
                        setStagingMessage(e instanceof Error ? e.message : "Sync failed");
                      } finally {
                        setStagingLoading(false);
                      }
                    }}
                    className="px-3 py-1.5 bg-rust-500 text-white rounded-lg text-xs font-medium hover:bg-rust-600 disabled:opacity-50 transition-colors"
                  >
                    {stagingLoading ? "Working..." : "Sync from Prod"}
                  </button>
                  <button
                    disabled={stagingLoading}
                    onClick={() => setPendingConfirm({ type: "staging_push", label: "This will overwrite production files with staging files. Continue?" })}
                    className="px-3 py-1.5 bg-warn-600 text-white rounded-lg text-xs font-medium hover:bg-warn-600 disabled:opacity-50 transition-colors"
                  >
                    Push to Prod
                  </button>
                  <Link
                    to={`/sites/${staging.site.id}/files`}
                    className="px-3 py-1.5 bg-dark-700 text-dark-100 rounded-lg text-xs font-medium hover:bg-dark-600 transition-colors"
                  >
                    Files
                  </Link>
                  <Link
                    to={`/terminal?site=${staging.site.id}`}
                    className="px-3 py-1.5 bg-dark-700 text-dark-100 rounded-lg text-xs font-medium hover:bg-dark-600 transition-colors"
                  >
                    Terminal
                  </Link>
                  <div className="flex-1" />
                  <button
                    disabled={stagingLoading}
                    onClick={() => setPendingConfirm({ type: "staging_delete", label: "Delete this staging environment? This cannot be undone." })}
                    className="px-3 py-1.5 bg-danger-500/10 text-danger-400 rounded-lg text-xs font-medium hover:bg-danger-500/20 transition-colors"
                  >
                    Delete Staging
                  </button>
                </div>

                {stagingMessage && (
                  <p className={`text-xs ${stagingMessage.includes("failed") || stagingMessage.includes("Failed") ? "text-danger-400" : "text-rust-400"}`}>
                    {stagingMessage}
                  </p>
                )}
              </div>
            ) : (
              <div className="space-y-3">
                <p className="text-sm text-dark-200">
                  Create a staging copy of this site's files to test changes before going live.
                  Only files are cloned — if this site has a database attached, staging reads
                  and writes that SAME live database; it is not isolated.
                </p>
                {pendingConfirm && pendingConfirm.type === "staging_create_db_ack" && (
                  <div className="px-4 py-3 rounded-lg border border-warn-500/30 bg-warn-500/5 flex items-center justify-between">
                    <span className="text-xs font-mono text-warn-400">{pendingConfirm.label}</span>
                    <div className="flex items-center gap-2 shrink-0 ml-4">
                      <button onClick={executeConfirm} className="px-3 py-1.5 bg-warn-600 text-white text-xs font-bold uppercase tracking-wider hover:bg-warn-600 transition-colors">
                        Continue Anyway
                      </button>
                      <button onClick={() => setPendingConfirm(null)} className="px-3 py-1.5 bg-dark-600 text-dark-200 text-xs font-bold uppercase tracking-wider hover:bg-dark-500 transition-colors">
                        Cancel
                      </button>
                    </div>
                  </div>
                )}
                {showStagingForm ? (
                  <div className="flex items-end gap-3">
                    <div className="flex-1">
                      <label htmlFor="dp-sitedetail-9" className="block text-xs font-medium text-dark-200 mb-1">
                        Staging Domain
                      </label>
                      <input id="dp-sitedetail-9"
                        type="text"
                        value={stagingDomain}
                        onChange={(e) => setStagingDomain(e.target.value)}
                        placeholder={`staging.${site.domain}`}
                        className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none"
                      />
                    </div>
                    <button
                      disabled={stagingLoading}
                      onClick={async () => {
                        setStagingLoading(true);
                        setStagingMessage("");
                        try {
                          await api.post(`/sites/${id}/staging`, {
                            domain: stagingDomain || undefined,
                          });
                          fetchStaging();
                          setShowStagingForm(false);
                          setStagingMessage("Staging environment created");
                        } catch (e) {
                          const message = e instanceof Error ? e.message : "Creation failed";
                          if (message.includes("attached database")) {
                            setPendingConfirm({ type: "staging_create_db_ack", label: `${message} Continue anyway?` });
                          } else {
                            setStagingMessage(message);
                          }
                        } finally {
                          setStagingLoading(false);
                        }
                      }}
                      className="px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600 disabled:opacity-50 transition-colors"
                    >
                      {stagingLoading ? "Creating..." : "Create"}
                    </button>
                    <button
                      onClick={() => setShowStagingForm(false)}
                      className="px-4 py-2 bg-dark-700 text-dark-100 rounded-lg text-sm font-medium hover:bg-dark-600 transition-colors"
                    >
                      Cancel
                    </button>
                  </div>
                ) : (
                  /* See the Clone control above — a staging environment is a new
                     domain and `ensure_claimable` refuses it for a client. */
                  !isClient && (
                    <button
                      onClick={() => setShowStagingForm(true)}
                      className="px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600 transition-colors"
                    >
                      Create Staging
                    </button>
                  )
                )}
                {stagingMessage && (
                  <p className={`text-xs ${stagingMessage.includes("failed") || stagingMessage.includes("Failed") ? "text-danger-400" : "text-rust-400"}`}>
                    {stagingMessage}
                  </p>
                )}
              </div>
            )}
          </div>
        </div>
      )}
      </>
      )}

      {/* Redirect Rules */}
      {site.status === "active" && (
        <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden mt-6">
          <button
            onClick={() => setShowRedirects(!showRedirects)}
            className="w-full px-5 py-4 border-b border-dark-600 flex items-center justify-between text-left"
          >
            <h2 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Redirect Rules</h2>
            <div className="flex items-center gap-2">
              {redirects.length > 0 && (
                <span className="text-xs text-dark-200">{redirects.length} rule{redirects.length !== 1 ? "s" : ""}</span>
              )}
              <svg className={`w-4 h-4 text-dark-300 transition-transform ${showRedirects ? "rotate-180" : ""}`} fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
                <path strokeLinecap="round" strokeLinejoin="round" d="M19.5 8.25l-7.5 7.5-7.5-7.5" />
              </svg>
            </div>
          </button>
          {showRedirects && (
            <div className="p-5 space-y-4">
              {/* Existing redirects */}
              {redirects.length > 0 && (
                <div className="space-y-2">
                  {redirects.map((r, i) => (
                    <div key={i} className="flex items-center justify-between bg-dark-900 rounded-lg px-4 py-3">
                      <div className="flex items-center gap-3 text-sm">
                        <span className={`px-2 py-0.5 rounded text-xs font-medium ${r.type === "301" ? "bg-rust-500/10 text-rust-400" : "bg-warn-500/10 text-warn-400"}`}>
                          {r.type}
                        </span>
                        <span className="text-dark-100 font-mono">{r.source}</span>
                        <svg className="w-4 h-4 text-dark-300" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={1.5}>
                          <path strokeLinecap="round" strokeLinejoin="round" d="M13.5 4.5L21 12m0 0l-7.5 7.5M21 12H3" />
                        </svg>
                        <span className="text-dark-200 font-mono truncate max-w-[300px]">{r.target}</span>
                      </div>
                      <button
                        onClick={async () => {
                          try {
                            await api.post(`/sites/${id}/redirects/remove`, { source: r.source });
                            loadRedirects();
                            setRedirectMsg("Redirect removed");
                          } catch (e) {
                            setRedirectMsg(e instanceof Error ? e.message : "Failed");
                          }
                        }}
                        className="p-1 text-dark-300 hover:text-danger-500 transition-colors"
                        title="Remove"
                      >
                        <svg className="w-4 h-4" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={1.5}>
                          <path strokeLinecap="round" strokeLinejoin="round" d="M6 18L18 6M6 6l12 12" />
                        </svg>
                      </button>
                    </div>
                  ))}
                </div>
              )}

              {/* Add redirect form */}
              <div className="flex items-end gap-3">
                <div className="flex-1">
                  <label htmlFor="dp-sitedetail-10" className="block text-xs font-medium text-dark-200 mb-1">Source Path</label>
                  <input id="dp-sitedetail-10"
                    type="text"
                    value={redirectSource}
                    onChange={(e) => setRedirectSource(e.target.value)}
                    placeholder="/old-page"
                    className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none"
                  />
                </div>
                <div className="flex-1">
                  <label htmlFor="dp-sitedetail-11" className="block text-xs font-medium text-dark-200 mb-1">Target URL</label>
                  <input id="dp-sitedetail-11"
                    type="text"
                    value={redirectTarget}
                    onChange={(e) => setRedirectTarget(e.target.value)}
                    placeholder="https://example.com/new-page"
                    className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none"
                  />
                </div>
                <div className="w-24">
                  <label htmlFor="dp-sitedetail-12" className="block text-xs font-medium text-dark-200 mb-1">Type</label>
                  <select id="dp-sitedetail-12"
                    value={redirectType}
                    onChange={(e) => setRedirectType(e.target.value)}
                    className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm bg-dark-800 focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none"
                  >
                    <option value="301">301</option>
                    <option value="302">302</option>
                  </select>
                </div>
                <button
                  onClick={async () => {
                    if (!redirectSource || !redirectTarget) return;
                    setRedirectMsg("");
                    try {
                      await api.post(`/sites/${id}/redirects`, {
                        source: redirectSource,
                        target: redirectTarget,
                        redirect_type: redirectType,
                      });
                      setRedirectSource("");
                      setRedirectTarget("");
                      loadRedirects();
                      setRedirectMsg("Redirect added");
                    } catch (e) {
                      setRedirectMsg(e instanceof Error ? e.message : "Failed");
                    }
                  }}
                  className="px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600 transition-colors"
                >
                  Add
                </button>
              </div>

              {redirectMsg && (
                <p className={`text-xs ${redirectMsg.includes("Failed") || redirectMsg.includes("failed") ? "text-danger-400" : "text-rust-400"}`}>
                  {redirectMsg}
                </p>
              )}
            </div>
          )}
        </div>
      )}

      {/* Password Protection */}
      {site.status === "active" && (
        <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden mt-6">
          <button
            onClick={() => setShowProtect(!showProtect)}
            className="w-full px-5 py-4 border-b border-dark-600 flex items-center justify-between text-left"
          >
            <h2 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Password Protection</h2>
            <div className="flex items-center gap-2">
              {protectedPaths.length > 0 && (
                <span className="text-xs text-dark-200">{protectedPaths.length} path{protectedPaths.length !== 1 ? "s" : ""}</span>
              )}
              <svg className={`w-4 h-4 text-dark-300 transition-transform ${showProtect ? "rotate-180" : ""}`} fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
                <path strokeLinecap="round" strokeLinejoin="round" d="M19.5 8.25l-7.5 7.5-7.5-7.5" />
              </svg>
            </div>
          </button>
          {showProtect && (
            <div className="p-5 space-y-4">
              {/* Current protection */}
              {protectedPaths.length > 0 && (
                <div className="space-y-2">
                  <div className="flex items-center gap-4 text-xs text-dark-200 mb-2">
                    <span>Protected paths: {protectedPaths.join(", ")}</span>
                    <span>Users: {protectedUsers.join(", ")}</span>
                  </div>
                  {protectedPaths.map((p, i) => (
                    <div key={i} className="flex items-center justify-between bg-dark-900 rounded-lg px-4 py-3">
                      <div className="flex items-center gap-2 text-sm">
                        <svg className="w-4 h-4 text-warn-400" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={1.5}>
                          <path strokeLinecap="round" strokeLinejoin="round" d="M16.5 10.5V6.75a4.5 4.5 0 1 0-9 0v3.75m-.75 11.25h10.5a2.25 2.25 0 0 0 2.25-2.25v-6.75a2.25 2.25 0 0 0-2.25-2.25H6.75a2.25 2.25 0 0 0-2.25 2.25v6.75a2.25 2.25 0 0 0 2.25 2.25Z" />
                        </svg>
                        <span className="text-dark-100 font-mono">{p}</span>
                      </div>
                      <button
                        onClick={async () => {
                          try {
                            await api.post(`/sites/${id}/password-protect/remove`, { path: p });
                            loadProtected();
                            setProtectMsg("Protection removed");
                          } catch (e) {
                            setProtectMsg(e instanceof Error ? e.message : "Failed");
                          }
                        }}
                        className="p-1 text-dark-300 hover:text-danger-500 transition-colors"
                        title="Remove"
                      >
                        <svg className="w-4 h-4" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={1.5}>
                          <path strokeLinecap="round" strokeLinejoin="round" d="M6 18L18 6M6 6l12 12" />
                        </svg>
                      </button>
                    </div>
                  ))}
                </div>
              )}

              {/* Add protection form */}
              <div className="flex items-end gap-3">
                <div>
                  <label htmlFor="dp-sitedetail-13" className="block text-xs font-medium text-dark-200 mb-1">Path</label>
                  <input id="dp-sitedetail-13"
                    type="text"
                    value={protectPath}
                    onChange={(e) => setProtectPath(e.target.value)}
                    placeholder="/"
                    className="w-32 px-3 py-2 border border-dark-500 rounded-lg text-sm focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none"
                  />
                </div>
                <div>
                  <label htmlFor="dp-sitedetail-14" className="block text-xs font-medium text-dark-200 mb-1">Username</label>
                  <input id="dp-sitedetail-14"
                    type="text"
                    value={protectUser}
                    onChange={(e) => setProtectUser(e.target.value)}
                    placeholder="admin"
                    className="w-36 px-3 py-2 border border-dark-500 rounded-lg text-sm focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none"
                  />
                </div>
                <div>
                  <label htmlFor="dp-sitedetail-15" className="block text-xs font-medium text-dark-200 mb-1">Password</label>
                  <input id="dp-sitedetail-15"
                    type="password"
                    value={protectPass}
                    onChange={(e) => setProtectPass(e.target.value)}
                    className="w-36 px-3 py-2 border border-dark-500 rounded-lg text-sm focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none"
                  />
                </div>
                <button
                  onClick={async () => {
                    if (!protectUser || !protectPass) return;
                    setProtectMsg("");
                    try {
                      await api.post(`/sites/${id}/password-protect`, {
                        path: protectPath || "/",
                        username: protectUser,
                        password: protectPass,
                      });
                      setProtectUser("");
                      setProtectPass("");
                      loadProtected();
                      setProtectMsg("Protection enabled");
                    } catch (e) {
                      setProtectMsg(e instanceof Error ? e.message : "Failed");
                    }
                  }}
                  className="px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600 transition-colors"
                >
                  Protect
                </button>
              </div>

              {protectMsg && (
                <p className={`text-xs ${protectMsg.includes("Failed") || protectMsg.includes("failed") ? "text-danger-400" : "text-rust-400"}`}>
                  {protectMsg}
                </p>
              )}
            </div>
          )}
        </div>
      )}

      {/* Domain Aliases */}
      {site.status === "active" && (
        <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden mt-6">
          <button
            onClick={() => setShowAliases(!showAliases)}
            className="w-full px-5 py-4 border-b border-dark-600 flex items-center justify-between text-left"
          >
            <h2 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Domain Aliases</h2>
            <div className="flex items-center gap-2">
              {aliases.length > 0 && (
                <span className="text-xs text-dark-200">{aliases.length} alias{aliases.length !== 1 ? "es" : ""}</span>
              )}
              <svg className={`w-4 h-4 text-dark-300 transition-transform ${showAliases ? "rotate-180" : ""}`} fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
                <path strokeLinecap="round" strokeLinejoin="round" d="M19.5 8.25l-7.5 7.5-7.5-7.5" />
              </svg>
            </div>
          </button>
          {showAliases && (
            <div className="p-5 space-y-4">
              <p className="text-xs text-dark-300">
                Additional domains that serve the same site content. {desktop ? "Local hosts entries are updated automatically." : "DNS must point to this server."}
              </p>

              {/* Current aliases */}
              {aliases.length > 0 && (
                <div className="space-y-2">
                  {aliases.map((alias, i) => (
                    <div key={i} className="flex items-center justify-between bg-dark-900 rounded-lg px-4 py-3">
                      <span className="text-sm text-dark-100 font-mono">{alias}</span>
                      <button
                        onClick={async () => {
                          try {
                            await api.post(`/sites/${id}/aliases/remove`, { alias });
                            loadAliases();
                            setAliasMsg("Alias removed");
                          } catch (e) {
                            setAliasMsg(e instanceof Error ? e.message : "Failed");
                          }
                        }}
                        className="p-1 text-dark-300 hover:text-danger-500 transition-colors"
                        title="Remove"
                      >
                        <svg className="w-4 h-4" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={1.5}>
                          <path strokeLinecap="round" strokeLinejoin="round" d="M6 18L18 6M6 6l12 12" />
                        </svg>
                      </button>
                    </div>
                  ))}
                </div>
              )}

              {/* Add alias form — an alias IS a new domain
                  (`ensure_claimable`), so it is not a client's to add. Existing
                  aliases stay listed above: they are part of the site they hold. */}
              {!isClient && (
              <div className="flex items-end gap-3">
                <div className="flex-1">
                  <label htmlFor="dp-sitedetail-16" className="block text-xs font-medium text-dark-200 mb-1">Domain Alias</label>
                  <input id="dp-sitedetail-16"
                    type="text"
                    value={newAlias}
                    onChange={(e) => setNewAlias(e.target.value)}
                    placeholder="www.example.com"
                    className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none"
                  />
                </div>
                <button
                  onClick={async () => {
                    if (!newAlias.trim()) return;
                    setAliasMsg("");
                    try {
                      await api.post(`/sites/${id}/aliases`, { alias: newAlias.trim() });
                      setNewAlias("");
                      loadAliases();
                      setAliasMsg("Alias added");
                    } catch (e) {
                      setAliasMsg(e instanceof Error ? e.message : "Failed");
                    }
                  }}
                  disabled={!newAlias.trim()}
                  className="px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600 transition-colors disabled:opacity-50 disabled:cursor-not-allowed"
                >
                  Add Alias
                </button>
              </div>
              )}

              {aliasMsg && (
                <p className={`text-xs ${aliasMsg.includes("Failed") || aliasMsg.includes("failed") ? "text-danger-400" : "text-rust-400"}`}>
                  {aliasMsg}
                </p>
              )}
            </div>
          )}
        </div>
      )}

      {/* Access & PHP Logs */}
      {site.status === "active" && (
        <div id="logs-section" className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden mt-6">
          <button onClick={() => {
            const next = !showAccessLogs;
            setShowAccessLogs(next);
            if (next) {
              if (logType === "php") void loadPhpErrors();
              else void loadLogs(logType);
            }
          }}
            className="w-full px-5 py-4 flex items-center justify-between hover:bg-dark-700/30 transition-colors">
            <div className="flex items-center gap-2">
              <h2 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Site &amp; PHP Logs</h2>
              {showAccessLogs && liveLogs && (
                <span className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded bg-emerald-500/15 text-emerald-400 text-[10px] font-mono">
                  <span className="w-1.5 h-1.5 rounded-full bg-emerald-400 animate-pulse" />
                  LIVE
                </span>
              )}
            </div>
            <svg className={`w-4 h-4 text-dark-300 transition-transform ${showAccessLogs ? "rotate-180" : ""}`} fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
              <path strokeLinecap="round" strokeLinejoin="round" d="m19.5 8.25-7.5 7.5-7.5-7.5" />
            </svg>
          </button>
          {showAccessLogs && (
            <div className="border-t border-dark-600">
              <div className="flex items-center justify-between px-5 py-2 bg-dark-900">
                <div className="flex gap-2">
                  <button onClick={() => { setLogType("access"); loadLogs("access"); }}
                    className={`px-2 py-1 rounded text-xs font-medium ${logType === "access" ? "bg-rust-500/15 text-rust-400" : "text-dark-300 hover:text-dark-100"}`}>Access</button>
                  <button onClick={() => { setLogType("error"); loadLogs("error"); }}
                    className={`px-2 py-1 rounded text-xs font-medium ${logType === "error" ? "bg-danger-400/15 text-danger-400" : "text-dark-300 hover:text-dark-100"}`}>Error</button>
                  {site.runtime === "php" && (
                    <button onClick={() => { setLogType("php"); loadPhpErrors(); }}
                      className={`px-2 py-1 rounded text-xs font-medium ${logType === "php" ? "bg-warn-500/15 text-warn-400" : "text-dark-300 hover:text-dark-100"}`}>PHP Errors</button>
                  )}
                </div>
                <div className="flex items-center gap-3">
                  <button
                    type="button"
                    onClick={() => setLiveLogs((v) => !v)}
                    className={`inline-flex items-center gap-1.5 px-2 py-1 rounded text-xs font-mono border transition-colors ${
                      liveLogs
                        ? "border-emerald-500/40 bg-emerald-500/10 text-emerald-400"
                        : "border-dark-600 bg-dark-800 text-dark-300 hover:text-dark-100"
                    }`}
                  >
                    <span className={`w-1.5 h-1.5 rounded-full ${liveLogs ? "bg-emerald-400 animate-pulse" : "bg-dark-500"}`} />
                    {liveLogs ? "Live Tail On" : "Live Tail Off"}
                  </button>
                  <button onClick={() => logType === "php" ? loadPhpErrors() : loadLogs(logType as "access" | "error")} className="text-xs text-rust-400 hover:text-rust-300">
                    {logsLoading ? "Loading..." : "Refresh"}
                  </button>
                </div>
              </div>
              <pre ref={logPreRef} className="p-4 text-[11px] font-mono text-dark-200 bg-dark-950 max-h-80 overflow-y-auto overflow-x-auto whitespace-pre-wrap">
                {(() => {
                  const content = logType === "access" ? accessLogs : logType === "error" ? errorLogs : phpErrors;
                  if (!content && logsLoading) return "Loading logs...";
                  return content || "No logs available";
                })()}
              </pre>
            </div>
          )}
        </div>
      )}

      {/* Traffic Stats */}
      {site.status === "active" && (
        <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden mt-6">
          <button onClick={() => { setShowStats(!showStats); if (!showStats) loadStats(); }}
            className="w-full px-5 py-4 flex items-center justify-between hover:bg-dark-700/30 transition-colors">
            <h2 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Traffic Stats</h2>
            <svg className={`w-4 h-4 text-dark-300 transition-transform ${showStats ? "rotate-180" : ""}`} fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
              <path strokeLinecap="round" strokeLinejoin="round" d="m19.5 8.25-7.5 7.5-7.5-7.5" />
            </svg>
          </button>
          {showStats && statsLoading && (
            <div className="border-t border-dark-600 p-5">
              <div className="animate-pulse space-y-3">
                <div className="grid grid-cols-1 sm:grid-cols-3 gap-4">
                  <div className="h-12 bg-dark-700 rounded" />
                  <div className="h-12 bg-dark-700 rounded" />
                  <div className="h-12 bg-dark-700 rounded" />
                </div>
              </div>
            </div>
          )}
          {showStats && !statsLoading && stats && (
            <div className="border-t border-dark-600 p-5">
              <div className="grid grid-cols-1 sm:grid-cols-3 gap-4 mb-4">
                <div className="text-center">
                  <p className="text-2xl font-bold text-dark-50">{stats.requests.toLocaleString()}</p>
                  <p className="text-xs text-dark-300">Requests</p>
                </div>
                <div className="text-center">
                  <p className="text-2xl font-bold text-dark-50">{stats.unique_ips.toLocaleString()}</p>
                  <p className="text-xs text-dark-300">Unique IPs</p>
                </div>
                <div className="text-center">
                  <p className="text-2xl font-bold text-dark-50">{stats.bandwidth_mb} MB</p>
                  <p className="text-xs text-dark-300">Bandwidth</p>
                </div>
              </div>
              {stats.top_pages && stats.top_pages.length > 0 && (
                <div>
                  <h4 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest mb-2">Top Pages</h4>
                  <div className="space-y-1">
                    {stats.top_pages.map((p, i) => (
                      <div key={i} className="flex items-center justify-between text-xs">
                        <span className="text-dark-100 font-mono truncate flex-1">{p.path}</span>
                        <span className="text-dark-300 ml-2 font-mono">{p.count}</span>
                      </div>
                    ))}
                  </div>
                </div>
              )}
              {stats.status_codes && Object.keys(stats.status_codes).length > 0 && (
                <div className="mt-4">
                  <h4 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest mb-2">Status Codes</h4>
                  <div className="flex gap-3 flex-wrap">
                    {Object.entries(stats.status_codes).sort().map(([code, count]) => (
                      <div key={code} className={`px-2 py-1 rounded text-xs font-mono ${code.startsWith("2") ? "bg-rust-500/15 text-rust-400" : code.startsWith("3") ? "bg-accent-500/15 text-accent-400" : code.startsWith("4") ? "bg-warn-500/15 text-warn-400" : "bg-danger-500/15 text-danger-400"}`}>
                        {code}: {count}
                      </div>
                    ))}
                  </div>
                </div>
              )}
            </div>
          )}
        </div>
      )}

      {/* PHP Extensions */}
      {site?.runtime === "php" && (
        <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden mt-6">
          <button onClick={() => { setShowPhpExts(!showPhpExts); if (!showPhpExts) loadPhpExtensions(); }}
            className="w-full px-5 py-4 flex items-center justify-between hover:bg-dark-700/30 transition-colors">
            <h2 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">PHP Extensions</h2>
            <svg className={`w-4 h-4 text-dark-300 transition-transform ${showPhpExts ? "rotate-180" : ""}`} fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
              <path strokeLinecap="round" strokeLinejoin="round" d="m19.5 8.25-7.5 7.5-7.5-7.5" />
            </svg>
          </button>
          {showPhpExts && phpExtsLoading && (
            <div className="border-t border-dark-600 p-5">
              <div className="animate-pulse space-y-3">
                <div className="h-4 bg-dark-700 rounded w-32" />
                <div className="flex flex-wrap gap-1.5">
                  {[1,2,3,4,5].map(i => <div key={i} className="h-6 w-16 bg-dark-700 rounded" />)}
                </div>
              </div>
            </div>
          )}
          {showPhpExts && !phpExtsLoading && phpExts && (
            <div className="border-t border-dark-600 p-5">
              <div className="mb-4">
                <h4 className="text-xs text-dark-300 uppercase font-mono mb-2">Installed ({phpExts.installed.length})</h4>
                <div className="flex flex-wrap gap-1.5">
                  {phpExts.installed.map(ext => {
                    const isCoreBuiltin = [
                      "core", "standard", "pcre", "spl", "reflection", "date",
                      "json", "hash", "filter", "ctype", "tokenizer", "session", "random",
                    ].includes(ext.toLowerCase());
                    return (
                      <span key={ext} className="inline-flex items-center gap-1 px-2 py-0.5 bg-rust-500/10 text-rust-400 rounded text-xs font-mono">
                        {ext}
                        {desktop && !isCoreBuiltin && (
                          <button
                            type="button"
                            title={`Disable ${ext}`}
                            disabled={installingExt === ext}
                            onClick={async () => {
                              setInstallingExt(ext);
                              setExtMessage("");
                              try {
                                await api.post("/php/extensions/disable", { version: site?.php_version, extension: ext });
                                loadPhpExtensions();
                              } catch (e) {
                                setExtMessage(e instanceof Error ? e.message : `Could not disable ${ext}`);
                              } finally {
                                setInstallingExt(null);
                              }
                            }}
                            className="text-rust-300/70 hover:text-danger-400 ml-0.5 disabled:opacity-50"
                          >
                            ×
                          </button>
                        )}
                      </span>
                    );
                  })}
                </div>
              </div>
              <div>
                <h4 className="text-xs text-dark-300 uppercase font-mono mb-2">Available to install</h4>
                <div className="flex flex-wrap gap-1.5">
                  {phpExts.available.filter(e => !phpExts.installed.includes(e)).map(ext => (
                    <button key={ext} disabled={installingExt === ext} onClick={async () => {
                      setInstallingExt(ext);
                      setExtMessage("");
                      try {
                        await api.post("/php/extensions/install", { version: site?.php_version, extension: ext });
                        loadPhpExtensions();
                      } catch (e) {
                        // Without this the spinner simply stopped and the
                        // extension stayed in "Available" — the operator's only
                        // clue that anything had gone wrong.
                        setExtMessage(e instanceof Error ? e.message : `Could not install ${ext}`);
                      }
                      finally { setInstallingExt(null); }
                    }} className="px-2 py-0.5 bg-dark-700 text-dark-200 rounded text-xs font-mono hover:bg-dark-600 disabled:opacity-50">
                      {installingExt === ext ? "..." : ext}
                    </button>
                  ))}
                </div>
                {extMessage && <p className="text-xs text-danger-400 mt-2">{extMessage}</p>}
              </div>
            </div>
          )}
        </div>
      )}

      {desktop && (site.runtime === "php" || site.runtime === "static" || site.php_preset === "wordpress") && (
        <div className="bg-dark-800 rounded-lg border border-dark-500 p-5 mt-6">
          <Suspense fallback={<div className="py-4 text-xs font-mono text-dark-300">Loading database import panel...</div>}>
            <DatabaseImportPanel
              siteId={id!}
              domain={site.domain}
              isWordPress={site.php_preset === "wordpress" || wpDetected}
              targetUrl={buildSiteExternalUrl(site.domain, sslPort || activePort, Boolean(sslPort || site.ssl_enabled))}
              onImported={fetchSite}
              compact={true}
            />
          </Suspense>
        </div>
      )}

      {/* Environment Variables */}
      <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden mt-6">
        <button onClick={() => { setShowEnvVars(!showEnvVars); if (!showEnvVars) loadEnvVars(); }}
          className="w-full px-5 py-4 flex items-center justify-between hover:bg-dark-700/30 transition-colors">
          <h2 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Environment Variables</h2>
          <svg className={`w-4 h-4 text-dark-300 transition-transform ${showEnvVars ? "rotate-180" : ""}`} fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
            <path strokeLinecap="round" strokeLinejoin="round" d="m19.5 8.25-7.5 7.5-7.5-7.5" />
          </svg>
        </button>
        {showEnvVars && (
          <div className="border-t border-dark-600 p-5 space-y-2">
            {envVars.map((v, i) => (
              <div key={i} className="flex gap-2">
                <input value={v.key} onChange={e => { const n = [...envVars]; n[i] = { ...n[i], key: e.target.value }; setEnvVars(n); }}
                  placeholder="KEY" className="w-1/3 px-2 py-1.5 bg-dark-900 border border-dark-500 rounded text-xs font-mono text-dark-100 focus:ring-2 focus:ring-accent-500 outline-none" />
                <input value={v.value} onChange={e => { const n = [...envVars]; n[i] = { ...n[i], value: e.target.value }; setEnvVars(n); }}
                  placeholder="value" className="flex-1 px-2 py-1.5 bg-dark-900 border border-dark-500 rounded text-xs font-mono text-dark-100 focus:ring-2 focus:ring-accent-500 outline-none" />
                <button onClick={() => setEnvVars(envVars.filter((_, j) => j !== i))} className="text-danger-400 hover:text-danger-300 text-sm px-1">x</button>
              </div>
            ))}
            <div className="flex gap-2 items-center">
              <button onClick={() => setEnvVars([...envVars, { key: "", value: "" }])} className="text-xs text-rust-400 hover:text-rust-300">+ Add variable</button>
              <button disabled={savingEnv} onClick={async () => {
                setSavingEnv(true);
                setEnvMsg("");
                try {
                  const cleanVars = envVars.filter(v => v.key);
                  await api.put(`/sites/${id}/env`, { vars: cleanVars });
                  setEnvMsg("Environment variables saved");
                  showGlobalNotification(
                    "success",
                    `Saved ${cleanVars.length} environment variable${cleanVars.length === 1 ? "" : "s"} for ${site?.domain || id}`,
                    "Environment Updated",
                    `File:      .env\nVariables: ${cleanVars.length}\nSite:      ${site?.domain || id}`,
                    { category: "env", target: site?.domain, endpoint: `/sites/${id}/env`, method: "PUT", statusCode: 200 }
                  );
                } catch (e) {
                  const info = buildAlertDetails(e, { context: `Save .env for ${site?.domain || id}`, fallback: "Save failed", category: "env", target: site?.domain });
                  setEnvMsg(info.message);
                  showGlobalNotification("error", info.message, "Environment Save Failed", info.details, info.meta);
                }
                finally { setSavingEnv(false); }
              }} className="px-3 py-1 bg-rust-500 text-white rounded text-xs font-medium hover:bg-rust-600 disabled:opacity-50">
                {savingEnv ? "Saving..." : "Save"}
              </button>
              {envMsg && (
                <span className={`text-xs ${envMsg.includes("saved") ? "text-rust-400" : "text-danger-400"}`}>{envMsg}</span>
              )}
            </div>
            <p className="text-xs text-dark-300">Saves to .env file in the site root. Node.js/Python apps are auto-restarted.</p>
          </div>
        )}
      </div>
        </>
      )}

      {/* The SSL message used to render here — at the bottom of the whole page,
          far below the SSL card whose buttons produce it. It now renders inside
          that card instead (see the "SSL" row above). */}

      {site && showInstallWpModal && (
        <Suspense fallback={null}>
          <InstallWordPressModal
            isOpen={showInstallWpModal}
            onClose={() => setShowInstallWpModal(false)}
            siteId={id!}
            domain={site.domain}
            onSuccess={() => {
              fetchSite();
              setSearchParams({ tab: "wordpress" });
            }}
          />
        </Suspense>
      )}
      {site && showCloneModal && (
        <Suspense fallback={null}>
          <CloneSiteModal
            isOpen={showCloneModal}
            onClose={() => setShowCloneModal(false)}
            siteId={id!}
            domain={site.domain}
            onCloned={(res: CloneSiteResponse) => {
            const sum = res.clone_summary;
            const newId = res.id || res.site_id || null;
            setClonedTargetId(newId);
            if (sum) {
              const dbPart = sum.target_db
                ? ` with isolated DB "${sum.target_db}"`
                : sum.db_mode === "none"
                ? " (files only)"
                : "";
              const urlPart =
                sum.urls_rewritten > 0 ? `, ${sum.urls_rewritten} URLs updated` : "";
              setCloneMsg(
                `Site cloned to ${res.domain}${dbPart} (${sum.files_copied} files${urlPart}).`
              );
            } else {
              setCloneMsg(`Site cloned to ${res.domain}`);
            }
          }}
        />
        </Suspense>
      )}
    </div>
  );
}

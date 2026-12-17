import { useState, useEffect, type ReactNode } from "react";
import { useParams, Link } from "react-router-dom";
import { api, ApiError } from "../api";
import SiteThumbnail from "../components/SiteThumbnail";
import SiteWorkspaceShell from "../components/SiteWorkspaceShell";
import { showGlobalNotification, buildAlertDetails } from "../context/NotificationContext";
import ProvisionLog from "../components/ProvisionLog";
import DatabaseImportPanel from "../components/DatabaseImportPanel";
import { buildSiteExternalUrl } from "../components/PortConflictModal";
import { isDesktopApp } from "../utils/desktop";
import { generateStrongPassword } from "../utils/password";
import { useDesktopPorts } from "../hooks/useDesktopPorts";
import InstallWordPressModal from "../components/InstallWordPressModal";
import CloneSiteModal, { type CloneSiteResponse } from "../components/CloneSiteModal";
import Modal from "../components/Modal";
import Tabs from "../components/Tabs";
import { MetricInfoTip } from "../components/FieldHelp";
import WpExtensionTable from "../components/WpExtensionTable";
import { wordpressApi, type WpExtensionAction } from "../services/wordpressApi";
import type { SiteSummary } from "../types/site";
import {
  buildWpSiteUrl,
  formatSearchReplaceOutcome,
  type NormalizedSearchReplaceOutcome,
  type NormalizedSecurityCheck,
  type NormalizedWpItem,
} from "../utils/wordpress";

type Site = SiteSummary & {
  runtime: string;
  status: string;
  ssl_enabled: boolean;
};

interface WpInfo {
  installed: boolean;
  version?: string;
  update_available?: string | null;
  auto_update?: boolean;
}

interface WpDbInfo {
  db_id?: string;
  db_name: string;
  db_user: string;
  db_host: string;
  db_engine?: string;
  table_prefix: string;
}

type WpPlugin = NormalizedWpItem;
type WpTheme = NormalizedWpItem;

interface KnownVuln {
  title: string;
  severity: string;
  fixed_in?: string | null;
  vuln_type?: string;
}

interface PluginVulnEntry {
  slug: string;
  name: string;
  installed_version: string;
  latest_version?: string | null;
  outdated?: boolean;
  vulnerabilities: KnownVuln[];
}

interface VulnScanResponse {
  domain: string;
  plugin_vulns: PluginVulnEntry[];
  total_vulns: number;
  critical_count: number;
  high_count: number;
  scanned_at: string;
}

interface WpOrgDirectoryItem {
  slug: string;
  name: string;
  version: string;
  author: string;
  rating: number;
  active_installs: number;
  short_description: string;
}

interface WpFeaturesStatus {
  wp_debug: boolean;
  debug_log?: boolean;
  wp_debug_log?: boolean;
  debug_display?: boolean;
  wp_debug_display?: boolean;
  search_indexing: boolean;
  takeover_cron: boolean;
  maintenance_mode: boolean;
  hotlink_protect: boolean;
  pass_protect: boolean;
  caching: boolean;
  vuln_protect: boolean;
  site_title: string;
  admin_user: string;
  admin_email: string;
}

interface CliHistoryItem {
  cmd: string;
  output: string;
  time: string;
  success: boolean;
}

export function WordPressPanel({
  siteId,
  embedded = false,
  initialSite,
}: {
  siteId?: string;
  embedded?: boolean;
  initialSite?: Site | null;
}) {
  const { id: routeId } = useParams<{ id: string }>();
  const id = siteId ?? routeId;
  const matchingInitialSite = initialSite && initialSite.id === id ? initialSite : null;
  const [site, setSite] = useState<Site | null>(() => matchingInitialSite);
  const [info, setInfo] = useState<WpInfo | null>(null);
  const [dbInfo, setDbInfo] = useState<WpDbInfo | null>(null);
  const [plugins, setPlugins] = useState<WpPlugin[]>([]);
  const [themes, setThemes] = useState<WpTheme[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [tab, setTab] = useState<"dashboard" | "plugins" | "themes" | "database" | "security">("dashboard");
  const [busy, setBusy] = useState("");

  // Live vulnerability scan state (replaces legacy hardcoded heuristics)
  const [vulnScan, setVulnScan] = useState<VulnScanResponse | null>(null);
  const [scanningVulns, setScanningVulns] = useState(false);

  // One-click WP-Admin SSO login state
  const [ssoLoggingIn, setSsoLoggingIn] = useState(false);

  // Live WordPress.org directory search for Install Plugin / Theme modals
  const [wpOrgQuery, setWpOrgQuery] = useState("");
  const [wpOrgResults, setWpOrgResults] = useState<WpOrgDirectoryItem[]>([]);
  const [wpOrgSearching, setWpOrgSearching] = useState(false);

  // Version rollback modal state
  const [rollbackTarget, setRollbackTarget] = useState<{
    kind: "plugin" | "theme";
    slug: string;
    title: string;
    currentVersion: string;
  } | null>(null);
  const [rollbackVersions, setRollbackVersions] = useState<string[]>([]);
  const [rollbackSelected, setRollbackSelected] = useState("");
  const [rollbackLoading, setRollbackLoading] = useState(false);
  const [rollbackApplying, setRollbackApplying] = useState(false);

  // Security & Tools tab state
  const [securityChecks, setSecurityChecks] = useState<NormalizedSecurityCheck[]>([]);
  const [securityLoading, setSecurityLoading] = useState(false);
  const [hardeningBusy, setHardeningBusy] = useState(false);
  const [optimizingDb, setOptimizingDb] = useState(false);
  const [optimizeDbMsg, setOptimizeDbMsg] = useState("");
  const [srSearch, setSrSearch] = useState("");
  const [srReplace, setSrReplace] = useState("");
  const [srDryRun, setSrDryRun] = useState(true);
  const [srRunning, setSrRunning] = useState(false);
  const [srOutcome, setSrOutcome] = useState<NormalizedSearchReplaceOutcome | null>(null);
  const [debugLogState, setDebugLogState] = useState<{
    exists: boolean;
    size_bytes: number;
    content: string;
    path?: string;
  } | null>(null);
  const [debugLogLoading, setDebugLogLoading] = useState(false);
  const [debugLogClearing, setDebugLogClearing] = useState(false);

  // Plesk dashboard toggle switches state
  const [siteTitle, setSiteTitle] = useState(() => matchingInitialSite?.domain || "WordPress Site");
  const [isEditingTitle, setIsEditingTitle] = useState(false);
  const [wpDebug, setWpDebug] = useState(false);
  const [passProtect, setPassProtect] = useState(false);
  const [vulnProtect, setVulnProtect] = useState(true);
  const [hotlinkProtect, setHotlinkProtect] = useState(false);
  const [searchIndexing, setSearchIndexing] = useState(true);
  const [nginxCache, setNginxCache] = useState(true);
  const [takeoverCron, setTakeoverCron] = useState(false);
  const [smartUpdate, setSmartUpdate] = useState(true);
  const [maintenanceMode, setMaintenanceMode] = useState(false);
  const [autoUpdatePlugins, setAutoUpdatePlugins] = useState(false);
  const [autoUpdateThemes, setAutoUpdateThemes] = useState(false);

  // Setup / Admin credentials
  const [setupUser, setSetupUser] = useState("admin");
  const [setupPassword, setSetupPassword] = useState("");
  const [setupEmail, setSetupEmail] = useState("");

  // Modals state
  const [showSetupModal, setShowSetupModal] = useState(false);
  const [showWpCliModal, setShowWpCliModal] = useState(false);
  const [showIntegrityModal, setShowIntegrityModal] = useState(false);
  const [showMitigateModal, setShowMitigateModal] = useState(false);
  const [showCopyDataModal, setShowCopyDataModal] = useState(false);
  const [showCloneModal, setShowCloneModal] = useState(false);
  const [showPassModal, setShowPassModal] = useState(false);
  const [showDebugModal, setShowDebugModal] = useState(false);
  const [showCacheModal, setShowCacheModal] = useState(false);
  const [showAutoupdateModal, setShowAutoupdateModal] = useState(false);
  const [showHotlinkModal, setShowHotlinkModal] = useState(false);
  const [showInstallPluginModal, setShowInstallPluginModal] = useState(false);
  const [showInstallThemeModal, setShowInstallThemeModal] = useState(false);
  const [showDbUserModal, setShowDbUserModal] = useState(false);
  const [showWpToolkitModal, setShowWpToolkitModal] = useState(false);
  const [showPluginUpdatesModal, setShowPluginUpdatesModal] = useState(false);
  const [showThemeUpdatesModal, setShowThemeUpdatesModal] = useState(false);
  const [selectedPluginUpdates, setSelectedPluginUpdates] = useState<Set<string>>(new Set());
  const [selectedThemeUpdates, setSelectedThemeUpdates] = useState<Set<string>>(new Set());
  const [batchUpdating, setBatchUpdating] = useState(false);
  const [batchProgress, setBatchProgress] = useState<{ current: number; total: number; item: string }>({ current: 0, total: 0, item: "" });

  // WP-CLI Console
  const [cliCmd, setCliCmd] = useState("core version");
  const [cliRunning, setCliRunning] = useState(false);
  const [cliHistory, setCliHistory] = useState<CliHistoryItem[]>([]);

  // Integrity Check
  const [integrityLoading, setIntegrityLoading] = useState(false);
  const [reinstallingCore, setReinstallingCore] = useState(false);
  const [reinstallInstallId, setReinstallInstallId] = useState<string | null>(null);
  const [integrityResult, setIntegrityResult] = useState<{
    clean: boolean;
    issues: Array<{ file: string; status: string; message?: string }>;
    message: string;
    checked_at: string;
  } | null>(null);

  // Mitigate Vulnerabilities
  const [mitigating, setMitigating] = useState(false);
  const [mitigateResult, setMitigateResult] = useState<{
    ok: boolean;
    actions: string[];
    message: string;
  } | null>(null);

  // Copy Data
  const [allSites, setAllSites] = useState<Array<{ id: string; domain: string }>>([]);
  const [copyDstDomain, setCopyDstDomain] = useState("");
  const [copyFiles, setCopyFiles] = useState(true);
  const [copyDb, setCopyDb] = useState(true);
  const [copying, setCopying] = useState(false);

  // Password Protection modal
  const [passUser, setPassUser] = useState("admin");
  const [passPassword, setPassPassword] = useState("");

  // Debug settings modal
  const [debugEnabledDraft, setDebugEnabledDraft] = useState(false);
  const [debugLog, setDebugLog] = useState(true);
  const [debugDisplay, setDebugDisplay] = useState(false);

  // Caching modal
  const [cacheClearing, setCacheClearing] = useState(false);

  // Autoupdate settings (Cloud-only modal state, separate from WpExtensionTable toggles)
  const [autoUpdateCore, setAutoUpdateCore] = useState<"minor" | "all" | "disabled">("minor");
  const [modalAutoUpdatePlugins, setModalAutoUpdatePlugins] = useState(false);
  const [modalAutoUpdateThemes, setModalAutoUpdateThemes] = useState(false);
  const [loadingAutoupdate, setLoadingAutoupdate] = useState(false);
  const [savingAutoupdate, setSavingAutoupdate] = useState(false);

  // Selected plugins / themes for bulk action
  const [selectedPlugins, setSelectedPlugins] = useState<Set<string>>(new Set());
  const [selectedThemes, setSelectedThemes] = useState<Set<string>>(new Set());

  // Search/Filters in tables
  const [pluginFilter, setPluginFilter] = useState("");
  const [themeFilter, setThemeFilter] = useState("");
  const [pluginPage, setPluginPage] = useState(1);
  const pageSize = 10;

  // New Plugin / Theme install input
  const [newPluginSlug, setNewPluginSlug] = useState("");
  const [newThemeSlug, setNewThemeSlug] = useState("");
  const [installingItem, setInstallingItem] = useState(false);

  // Change DB user password
  const [newDbPassword, setNewDbPassword] = useState("");
  const [changingDbPass, setChangingDbPass] = useState(false);

  // Install modal state (for uninstalled sites — delegates to shared <InstallWordPressModal />)
  const [showInstall, setShowInstall] = useState(false);

  const loadData = async () => {
    if (!id) {
      setLoading(false);
      return;
    }
    try {
      const initial = initialSite && initialSite.id === id ? initialSite : null;
      const shouldSpeculateWp = Boolean(
        initial?.is_wordpress === true || initial?.php_preset === "wordpress"
      );

      let speculativeValid = shouldSpeculateWp;
      if (shouldSpeculateWp) {
        const canCommit = () => speculativeValid;
        void loadPlugins(canCommit);
        void loadThemes(canCommit);
        void loadDbInfo(initial?.domain, canCommit);
        void loadFeaturesStatus(canCommit);
      }

      const [siteData, wpData] = await Promise.all([
        initial ? Promise.resolve(initial) : api.get<Site>(`/sites/${id}`),
        api.get<WpInfo>(`/sites/${id}/wordpress`),
      ]);
      setSite(siteData);
      setSiteTitle((prev) => (prev === "WordPress Site" ? siteData.domain : prev));
      setInfo(wpData);
      setError("");

      if (wpData.installed) {
        if (!shouldSpeculateWp) {
          void Promise.all([
            loadPlugins(),
            loadThemes(),
            loadDbInfo(siteData.domain),
            loadFeaturesStatus(),
          ]);
        }
      } else if (shouldSpeculateWp) {
        speculativeValid = false;
        setPlugins([]);
        setThemes([]);
        setDbInfo(null);
      }
    } catch (e) {
      setError(e instanceof Error ? e.message : "Failed to load WordPress status");
    } finally {
      setLoading(false);
    }
  };

  const loadFeaturesStatus = async (shouldCommit: () => boolean = () => true) => {
    try {
      const feat = await api.get<WpFeaturesStatus>(`/sites/${id}/wordpress/features-status`);
      if (!shouldCommit()) return;
      setWpDebug(Boolean(feat.wp_debug));
      setDebugEnabledDraft(Boolean(feat.wp_debug));
      setDebugLog(Boolean(feat.debug_log ?? feat.wp_debug_log));
      setDebugDisplay(Boolean(feat.debug_display ?? feat.wp_debug_display));
      setSearchIndexing(feat.search_indexing);
      setTakeoverCron(feat.takeover_cron);
      setMaintenanceMode(feat.maintenance_mode);
      setHotlinkProtect(feat.hotlink_protect);
      setPassProtect(feat.pass_protect);
      setNginxCache(feat.caching);
      setVulnProtect(feat.vuln_protect);
      if (feat.site_title) setSiteTitle(feat.site_title);
      if (feat.admin_user) setSetupUser(feat.admin_user);
      if (feat.admin_email) setSetupEmail(feat.admin_email);
    } catch {
      // defaults preserved
    }
  };

  const loadDbInfo = async (domainHint?: string, shouldCommit: () => boolean = () => true) => {
    try {
      const data = await api.get<WpDbInfo>(`/sites/${id}/wordpress/db-info`);
      if (shouldCommit()) setDbInfo(data);
    } catch {
      if (!shouldCommit()) return;
      const fallbackDomain = domainHint || site?.domain || "";
      setDbInfo({
        db_name: `wp_${fallbackDomain.replace(/[^a-zA-Z0-9]/g, "_").slice(0, 8) || "db"}`,
        db_user: "wp_user",
        db_host: "localhost:3306",
        table_prefix: "wp_",
      });
    }
  };

  const loadPlugins = async (shouldCommit: () => boolean = () => true) => {
    if (!id) return;
    try {
      const items = await wordpressApi.listExtensions(id, "plugin");
      if (shouldCommit()) setPlugins(items);
    } catch {
      if (shouldCommit()) setPlugins([]);
    }
  };

  const loadThemes = async (shouldCommit: () => boolean = () => true) => {
    if (!id) return;
    try {
      const items = await wordpressApi.listExtensions(id, "theme");
      if (shouldCommit()) setThemes(items);
    } catch {
      if (shouldCommit()) setThemes([]);
    }
  };

  const loadSecurityChecks = async () => {
    if (!id) return;
    setSecurityLoading(true);
    try {
      setSecurityChecks(await wordpressApi.getSecurityChecks(id));
    } catch (e) {
      showGlobalNotification("error", e instanceof Error ? e.message : "Security check failed");
    } finally {
      setSecurityLoading(false);
    }
  };

  const runVulnScan = async (silent = false) => {
    if (!id) return;
    setScanningVulns(true);
    try {
      const res = await api.post<VulnScanResponse>(`/sites/${id}/wordpress/vuln-scan`, {});
      setVulnScan(res);
      if (!silent) {
        showGlobalNotification(
          res.total_vulns > 0 ? "warn" : "success",
          res.total_vulns > 0
            ? `Found ${res.total_vulns} known vulnerability finding(s) (${res.critical_count} critical)`
            : "Vulnerability scan clean — no known CVEs found"
        );
      }
    } catch (e) {
      if (!silent) {
        showGlobalNotification("error", e instanceof Error ? e.message : "Vulnerability scan failed");
      }
    } finally {
      setScanningVulns(false);
    }
  };

  const loadDebugLog = async () => {
    if (!id) return;
    setDebugLogLoading(true);
    try {
      const res = await api.get<{ exists: boolean; size_bytes: number; content: string; path?: string }>(
        `/sites/${id}/wordpress/debug-log?lines=200`
      );
      setDebugLogState(res);
    } catch (e) {
      showGlobalNotification("error", e instanceof Error ? e.message : "Failed to read debug.log");
    } finally {
      setDebugLogLoading(false);
    }
  };

  const clearDebugLog = async () => {
    if (!id) return;
    setDebugLogClearing(true);
    try {
      await api.delete(`/sites/${id}/wordpress/debug-log`);
      showGlobalNotification("success", "Cleared wp-content/debug.log");
      await loadDebugLog();
    } catch (e) {
      showGlobalNotification("error", e instanceof Error ? e.message : "Failed to clear debug.log");
    } finally {
      setDebugLogClearing(false);
    }
  };

  const applyHardeningFixes = async (fixes: string[]) => {
    if (!id || fixes.length === 0) return;
    setHardeningBusy(true);
    try {
      const res = await api.post<Array<{ name: string; applied: boolean; message: string }>>(
        `/sites/${id}/wordpress/harden`,
        { fixes }
      );
      const list = Array.isArray(res) ? res : [];
      const applied = list.filter((r) => r.applied).length;
      const failed = list.filter((r) => !r.applied);
      if (failed.length === 0) {
        showGlobalNotification("success", `Applied ${applied} security hardening fix(es)`);
      } else {
        showGlobalNotification(
          "warn",
          `Applied ${applied}/${list.length} fixes. Failed: ${failed.map((f) => `${f.name} (${f.message})`).join("; ")}`
        );
      }
      await loadSecurityChecks();
      await loadFeaturesStatus();
    } catch (e) {
      showGlobalNotification("error", e instanceof Error ? e.message : "Hardening failed");
    } finally {
      setHardeningBusy(false);
    }
  };

  const handleOptimizeDb = async () => {
    if (!id) return;
    setOptimizingDb(true);
    setOptimizeDbMsg("");
    try {
      const res = await api.post<{ message?: string; tables_optimized?: number }>(`/sites/${id}/wordpress/optimize-db`, {});
      const msg = res?.message || `Optimized ${res?.tables_optimized ?? 0} database table(s)`;
      setOptimizeDbMsg(msg);
      showGlobalNotification("success", msg);
    } catch (e) {
      showGlobalNotification("error", e instanceof Error ? e.message : "Failed to optimize database");
    } finally {
      setOptimizingDb(false);
    }
  };

  const handleSearchReplace = async () => {
    if (!id || !srSearch.trim()) return;
    setSrRunning(true);
    setSrOutcome(null);
    try {
      const raw = await api.post<Record<string, unknown>>(`/sites/${id}/wordpress/search-replace`, {
        search: srSearch,
        replace: srReplace,
        dry_run: srDryRun,
      });
      const outcome = formatSearchReplaceOutcome(raw, srDryRun);
      setSrOutcome(outcome);
      if (!outcome.ok) {
        showGlobalNotification("error", outcome.error || "Search & replace failed");
      } else {
        showGlobalNotification(srDryRun ? "info" : "success", outcome.message);
      }
    } catch (e) {
      showGlobalNotification("error", e instanceof Error ? e.message : "Search & replace failed");
    } finally {
      setSrRunning(false);
    }
  };

  const searchWpOrg = async (kind: "plugin" | "theme", q: string) => {
    setWpOrgSearching(true);
    try {
      const res = await api.get<{ items?: WpOrgDirectoryItem[] }>(
        `/wordpress/wporg-search?kind=${kind}&q=${encodeURIComponent(q.trim())}`
      );
      setWpOrgResults(Array.isArray(res?.items) ? res.items : []);
    } catch (e) {
      showGlobalNotification("error", e instanceof Error ? e.message : "WordPress.org search failed");
      setWpOrgResults([]);
    } finally {
      setWpOrgSearching(false);
    }
  };

  const openRollbackModal = async (kind: "plugin" | "theme", item: WpPlugin | WpTheme) => {
    setRollbackTarget({
      kind,
      slug: item.slug || item.name,
      title: item.title || item.name,
      currentVersion: item.version,
    });
    setRollbackVersions([]);
    setRollbackSelected("");
    setRollbackLoading(true);
    try {
      const res = await api.get<{ versions?: string[] }>(
        `/wordpress/wporg-versions?kind=${kind}&slug=${encodeURIComponent(item.slug || item.name)}`
      );
      const versions = Array.isArray(res?.versions) ? res.versions : [];
      setRollbackVersions(versions);
      const firstOther = versions.find((v) => v !== item.version) || versions[0] || "";
      setRollbackSelected(firstOther);
    } catch (e) {
      showGlobalNotification("error", e instanceof Error ? e.message : "Could not load available versions from WordPress.org");
    } finally {
      setRollbackLoading(false);
    }
  };

  const handleApplyRollback = async () => {
    if (!id || !rollbackTarget || !rollbackSelected) return;
    setRollbackApplying(true);
    try {
      await api.post(`/sites/${id}/wordpress/${rollbackTarget.kind}/rollback`, {
        name: rollbackTarget.slug,
        version: rollbackSelected,
      });
      showGlobalNotification(
        "success",
        `Rolled back ${rollbackTarget.title} to v${rollbackSelected}`
      );
      setRollbackTarget(null);
      if (rollbackTarget.kind === "plugin") loadPlugins();
      else loadThemes();
    } catch (e) {
      showGlobalNotification("error", e instanceof Error ? e.message : "Version rollback failed");
    } finally {
      setRollbackApplying(false);
    }
  };

  const handleSsoLogin = async () => {
    if (!id || !site) return;
    setSsoLoggingIn(true);
    const fallbackUrl = `${buildWpSiteUrl(site.domain, { desktop, sslEnabled: site.ssl_enabled, activePort, sslPort })}/wp-admin/`;
    try {
      const res = await api.post<{ login_url?: string }>(`/sites/${id}/wordpress/sso-login`, {});
      window.open(res?.login_url || fallbackUrl, "_blank", "noopener,noreferrer");
    } catch (e) {
      showGlobalNotification("warn", e instanceof Error ? e.message : "SSO unavailable; opening standard wp-admin");
      window.open(fallbackUrl, "_blank", "noopener,noreferrer");
    } finally {
      setSsoLoggingIn(false);
    }
  };

  const desktop = isDesktopApp();
  const { activePort, sslPort } = useDesktopPorts(true);

  useEffect(() => {
    if (initialSite && initialSite.id === id) {
      setSite(initialSite);
    }
  }, [initialSite, id]);

  useEffect(() => {
    loadData();
  }, [id, desktop]);

  useEffect(() => {
    if (tab === "security" && info?.installed) {
      if (securityChecks.length === 0) loadSecurityChecks();
      if (!debugLogState) loadDebugLog();
    }
  }, [tab, info?.installed]);

  const handleUpdate = async (target: string) => {
    setBusy(`update-${target}`);
    try {
      if (smartUpdate) {
        await api.post(`/sites/${id}/wordpress/update-safe`, { target });
        showGlobalNotification("success", `Smart Update: ${target.toUpperCase()} updated with verified health check`);
      } else {
        await api.post(`/sites/${id}/wordpress/update/${target}`, {});
        showGlobalNotification("success", `${target.toUpperCase()} updated successfully`);
      }
      loadData();
    } catch (e) {
      showGlobalNotification("error", e instanceof Error ? e.message : "Update failed");
    } finally {
      setBusy("");
    }
  };

  const handlePluginAction = async (name: string, action: string) => {
    if (!id) return;
    setBusy(`plugin-${action}-${name}`);
    const siteDom = site?.domain || id || "";
    try {
      const res = await wordpressApi.runExtensionAction(id, "plugin", action as WpExtensionAction, name);
      showGlobalNotification(
        "success",
        res?.message || `Plugin ${action}d: ${name}`,
        "WordPress Plugin Action",
        `Site: ${siteDom}\nPlugin: ${name}\nAction: ${action}`,
        { category: "site", target: siteDom, dedupeKey: `wp-plugin:${siteDom}:${name}:${action}` }
      );
      loadPlugins();
    } catch (e) {
      const info = buildAlertDetails(e, {
        context: `Plugin ${action} (${name})`,
        category: "site",
        target: siteDom,
        dedupeKey: `wp-plugin:${siteDom}:${name}:${action}`,
      });
      showGlobalNotification("error", info.message, "WordPress Plugin Error", info.details, info.meta);
    } finally {
      setBusy("");
    }
  };

  const handleThemeAction = async (name: string, action: string) => {
    if (!id) return;
    setBusy(`theme-${action}-${name}`);
    const siteDom = site?.domain || id || "";
    try {
      const res = await wordpressApi.runExtensionAction(id, "theme", action as WpExtensionAction, name);
      showGlobalNotification(
        "success",
        res?.message || `Theme ${action}d: ${name}`,
        "WordPress Theme Action",
        `Site: ${siteDom}\nTheme: ${name}\nAction: ${action}`,
        { category: "site", target: siteDom, dedupeKey: `wp-theme:${siteDom}:${name}:${action}` }
      );
      loadThemes();
    } catch (e) {
      const info = buildAlertDetails(e, {
        context: `Theme ${action} (${name})`,
        category: "site",
        target: siteDom,
        dedupeKey: `wp-theme:${siteDom}:${name}:${action}`,
      });
      showGlobalNotification("error", info.message, "WordPress Theme Error", info.details, info.meta);
    } finally {
      setBusy("");
    }
  };

  // Open Plugin Updates Selection Modal
  const openPluginUpdatesModal = () => {
    const updatable = plugins.filter(
      (p) => p.update_available || isPluginVulnerable(p)
    );
    const candidates = updatable.length > 0 ? updatable : plugins;
    setSelectedPluginUpdates(new Set(candidates.map((p) => p.name)));
    setShowPluginUpdatesModal(true);
  };

  // Open Theme Updates Selection Modal
  const openThemeUpdatesModal = () => {
    const updatable = themes.filter(
      (t) => t.update_available || t.vulnerable
    );
    const candidates = updatable.length > 0 ? updatable : themes;
    setSelectedThemeUpdates(new Set(candidates.map((t) => t.name)));
    setShowThemeUpdatesModal(true);
  };

  // Execute batch plugin update on selected plugins
  const handleRunBatchPluginUpdates = async () => {
    const items = Array.from(selectedPluginUpdates);
    if (items.length === 0) return;
    setBatchUpdating(true);
    let successCount = 0;
    for (let i = 0; i < items.length; i++) {
      const name = items[i];
      setBatchProgress({ current: i + 1, total: items.length, item: name });
      try {
        await api.post(`/sites/${id}/wordpress/plugin/update`, { name });
        successCount++;
      } catch (e) {
        showGlobalNotification("error", `Failed to update plugin ${name}: ${e instanceof Error ? e.message : "Error"}`);
      }
    }
    setBatchUpdating(false);
    setShowPluginUpdatesModal(false);
    showGlobalNotification("success", `Updated ${successCount} of ${items.length} plugins`);
    loadPlugins();
    loadData();
  };

  // Execute batch theme update on selected themes
  const handleRunBatchThemeUpdates = async () => {
    const items = Array.from(selectedThemeUpdates);
    if (items.length === 0) return;
    setBatchUpdating(true);
    let successCount = 0;
    for (let i = 0; i < items.length; i++) {
      const name = items[i];
      setBatchProgress({ current: i + 1, total: items.length, item: name });
      try {
        await api.post(`/sites/${id}/wordpress/theme/update`, { name });
        successCount++;
      } catch (e) {
        showGlobalNotification("error", `Failed to update theme ${name}: ${e instanceof Error ? e.message : "Error"}`);
      }
    }
    setBatchUpdating(false);
    setShowThemeUpdatesModal(false);
    showGlobalNotification("success", `Updated ${successCount} of ${items.length} themes`);
    loadThemes();
    loadData();
  };

  // Toggle Features with Backend API
  const handleToggleFeature = async (feature: string, targetVal?: boolean, params?: Record<string, unknown>) => {
    let nextVal: boolean;
    if (typeof targetVal === "boolean") {
      nextVal = targetVal;
    } else {
      if (feature === "wp_debug") nextVal = !wpDebug;
      else if (feature === "search_indexing") nextVal = !searchIndexing;
      else if (feature === "takeover_cron") nextVal = !takeoverCron;
      else if (feature === "hotlink_protection") nextVal = !hotlinkProtect;
      else if (feature === "pass_protect") nextVal = !passProtect;
      else if (feature === "caching") nextVal = !nginxCache;
      else if (feature === "vuln_protect") nextVal = !vulnProtect;
      else nextVal = true;
    }
    try {
      await api.post(`/sites/${id}/wordpress/toggle-feature`, {
        feature,
        enabled: nextVal,
        params,
      });
      if (feature === "wp_debug") setWpDebug(nextVal);
      if (feature === "search_indexing") setSearchIndexing(nextVal);
      if (feature === "takeover_cron") setTakeoverCron(nextVal);
      if (feature === "hotlink_protection") setHotlinkProtect(nextVal);
      if (feature === "pass_protect") setPassProtect(nextVal);
      if (feature === "caching") setNginxCache(nextVal);
      if (feature === "vuln_protect") setVulnProtect(nextVal);
      await loadFeaturesStatus();
      showGlobalNotification(
        "success",
        `${feature.replace(/_/g, " ")} ${nextVal ? "enabled" : "disabled"}`,
        "WordPress Feature Updated",
        undefined,
        { category: "site", target: site?.domain, dedupeKey: `wp-feature:${site?.domain || id}:${feature}` }
      );
    } catch (e) {
      showGlobalNotification(
        "error",
        e instanceof Error ? e.message : `Failed to toggle ${feature}`,
        "WordPress Feature Error",
        undefined,
        { category: "site", target: site?.domain }
      );
    }
  };

  const handleToggleMaintenance = async () => {
    const nextVal = !maintenanceMode;
    try {
      await api.post(`/sites/${id}/wordpress/maintenance`, { enabled: nextVal });
      setMaintenanceMode(nextVal);
      showGlobalNotification("success", `Maintenance mode ${nextVal ? "enabled" : "disabled"}`, "Maintenance Mode Updated", undefined, {
        category: "site",
        target: site?.domain,
        dedupeKey: `wp-maintenance:${site?.domain || id}`,
      });
    } catch (e) {
      showGlobalNotification("error", e instanceof Error ? e.message : "Failed to toggle maintenance mode", "Maintenance Mode Error", undefined, {
        category: "site",
        target: site?.domain,
      });
    }
  };

  const handleSetupSave = async () => {
    try {
      await api.post(`/sites/${id}/wordpress/setup`, {
        admin_user: setupUser,
        admin_email: setupEmail,
        admin_pass: setupPassword || undefined,
        site_title: siteTitle,
      });
      showGlobalNotification("success", "WordPress access & setup updated successfully");
      setShowSetupModal(false);
      setSetupPassword("");
      loadFeaturesStatus();
    } catch (e) {
      showGlobalNotification("error", e instanceof Error ? e.message : "Failed to update setup credentials");
    }
  };

  // WP-CLI interactive console runner
  const handleRunCli = async (cmdToRun?: string) => {
    const command = (cmdToRun !== undefined ? cmdToRun : cliCmd).trim();
    if (!command) return;
    setCliRunning(true);
    try {
      const res = await api.post<{ ok: boolean; output: string }>(`/sites/${id}/wordpress/cli`, {
        command,
      });
      const isSuccess = res.ok !== false;
      const output = res.output || (isSuccess ? "Success: Command completed with no output." : "Error: Command exited with error.");
      setCliHistory((prev) => [
        ...prev,
        { cmd: command, output, time: new Date().toLocaleTimeString(), success: isSuccess },
      ]);
      setCliCmd("");
    } catch (e) {
      const err = e instanceof Error ? e.message : "Execution failed";
      setCliHistory((prev) => [
        ...prev,
        { cmd: command, output: err, time: new Date().toLocaleTimeString(), success: false },
      ]);
    } finally {
      setCliRunning(false);
    }
  };

  // Integrity Check
  const handleCheckIntegrity = async () => {
    setShowIntegrityModal(true);
    setIntegrityLoading(true);
    try {
      const res = await api.post<{
        clean: boolean;
        issues: Array<{ file: string; status: string; message?: string }>;
        message: string;
        checked_at: string;
      }>(`/sites/${id}/wordpress/integrity`);
      setIntegrityResult(res);
    } catch (e) {
      showGlobalNotification("error", e instanceof Error ? e.message : "Failed to verify integrity");
    } finally {
      setIntegrityLoading(false);
    }
  };

  // Re-install WordPress Core Files safely
  const handleReinstallCore = async () => {
    setReinstallingCore(true);
    setReinstallInstallId(null);
    try {
      const res = await api.post<{ ok: boolean; message?: string; install_id?: string }>(
        `/sites/${id}/wordpress/reinstall-core`,
        desktop ? { stream: true } : {}
      );
      if (res?.install_id) {
        setReinstallInstallId(res.install_id);
        return;
      }
      showGlobalNotification("success", res.message || "WordPress core files re-installed successfully!");
      await handleCheckIntegrity();
      loadData();
      setReinstallingCore(false);
    } catch (e) {
      showGlobalNotification("error", e instanceof Error ? e.message : "Failed to re-install WordPress core");
      setReinstallingCore(false);
    }
  };

  // Mitigate Vulnerabilities
  const handleMitigateVulns = async () => {
    setMitigating(true);
    try {
      const res = await api.post<{
        ok: boolean;
        actions: string[];
        message: string;
      }>(`/sites/${id}/wordpress/mitigate-vulns`);
      setMitigateResult(res);
      showGlobalNotification("success", res.message || "Mitigations applied");
      loadPlugins();
      loadThemes();
      runVulnScan(true);
    } catch (e) {
      showGlobalNotification("error", e instanceof Error ? e.message : "Mitigation failed");
    } finally {
      setMitigating(false);
    }
  };

  const openAutoupdateModal = async () => {
    setShowAutoupdateModal(true);
    if (!id || desktop) return;
    setLoadingAutoupdate(true);
    try {
      const policy = await api.get<{
        core?: "disabled" | "minor" | "all";
        plugins?: boolean;
        themes?: boolean;
        enabled?: boolean;
      }>(`/sites/${id}/wordpress/auto-update`);
      if (policy.core === "disabled" || policy.core === "minor" || policy.core === "all") {
        setAutoUpdateCore(policy.core);
      } else {
        setAutoUpdateCore(policy.enabled ? "minor" : "disabled");
      }
      setModalAutoUpdatePlugins(Boolean(policy.plugins));
      setModalAutoUpdateThemes(Boolean(policy.themes));
    } catch {
      // Keep existing draft values if read fails
    } finally {
      setLoadingAutoupdate(false);
    }
  };

  // Open Copy Data Modal & fetch destination sites
  const openCopyDataModal = async () => {
    setShowCopyDataModal(true);
    try {
      const sitesList = await api.get<Array<{ id: string; domain: string }>>("/sites");
      const others = sitesList.filter((s) => s.id !== id);
      setAllSites(others);
      if (others.length > 0 && !copyDstDomain) {
        setCopyDstDomain(others[0].domain);
      }
    } catch {
      setAllSites([]);
    }
  };

  const handleCopyData = async () => {
    if (!copyDstDomain) {
      showGlobalNotification("error", "Please select a destination site");
      return;
    }
    setCopying(true);
    try {
      const res = await api.post<{ ok: boolean; message: string }>(`/sites/${id}/wordpress/copy-data`, {
        dst_domain: copyDstDomain,
        copy_files: copyFiles,
        copy_db: copyDb,
      });
      showGlobalNotification("success", res.message || "WordPress data copied successfully");
      setShowCopyDataModal(false);
    } catch (e) {
      showGlobalNotification("error", e instanceof Error ? e.message : "Copy failed");
    } finally {
      setCopying(false);
    }
  };

  const handlePurgeCache = async () => {
    setCacheClearing(true);
    try {
      await api.post(`/sites/${id}/wordpress/clear-cache`);
      showGlobalNotification("success", "Nginx & WordPress cache purged successfully");
      setShowCacheModal(false);
    } catch (e) {
      showGlobalNotification("error", e instanceof Error ? e.message : "Cache purge failed");
    } finally {
      setCacheClearing(false);
    }
  };

  // Install custom plugin via slug (from manual slug or WordPress.org search)
  const handleInstallCustomPlugin = async (overrideSlug?: string) => {
    const slug = (overrideSlug ?? newPluginSlug).trim().toLowerCase();
    if (!slug) return;
    setInstallingItem(true);
    try {
      await api.post(`/sites/${id}/wordpress/plugin/install`, { name: slug });
      showGlobalNotification("success", `Plugin "${slug}" installed and activated!`);
      setNewPluginSlug("");
      setWpOrgQuery("");
      setWpOrgResults([]);
      setShowInstallPluginModal(false);
      loadPlugins();
    } catch (e) {
      showGlobalNotification("error", e instanceof Error ? e.message : "Failed to install plugin");
    } finally {
      setInstallingItem(false);
    }
  };

  // Install custom theme via slug (from manual slug or WordPress.org search)
  const handleInstallCustomTheme = async (overrideSlug?: string) => {
    const slug = (overrideSlug ?? newThemeSlug).trim().toLowerCase();
    if (!slug) return;
    setInstallingItem(true);
    try {
      await api.post(`/sites/${id}/wordpress/theme/install`, { name: slug });
      showGlobalNotification("success", `Theme "${slug}" installed successfully!`);
      setNewThemeSlug("");
      setWpOrgQuery("");
      setWpOrgResults([]);
      setShowInstallThemeModal(false);
      loadThemes();
    } catch (e) {
      showGlobalNotification("error", e instanceof Error ? e.message : "Failed to install theme");
    } finally {
      setInstallingItem(false);
    }
  };

  // Change DB user password (real ALTER USER + wp-config.php sync)
  const handleChangeDbPassword = async () => {
    const trimmed = newDbPassword.trim();
    if (!trimmed || !dbInfo?.db_name) return;
    if (trimmed.length < 12) {
      showGlobalNotification("error", "Database password must be at least 12 characters");
      return;
    }
    setChangingDbPass(true);
    try {
      const res = await api.post<{ message?: string }>(`/sites/${id}/wordpress/change-db-password`, {
        new_password: trimmed,
      });
      showGlobalNotification("success", res?.message || "Database password rotated and synced in wp-config.php");
      setShowDbUserModal(false);
      setNewDbPassword("");
      loadDbInfo();
    } catch (e) {
      showGlobalNotification("error", e instanceof Error ? e.message : "Failed to update database password");
    } finally {
      setChangingDbPass(false);
    }
  };

  const vulnBySlug: Record<string, KnownVuln[]> = {};
  for (const entry of vulnScan?.plugin_vulns ?? []) {
    if (entry.vulnerabilities?.length) {
      vulnBySlug[entry.slug.toLowerCase()] = entry.vulnerabilities;
    }
  }
  const getPluginVulns = (p: WpPlugin): KnownVuln[] =>
    vulnBySlug[(p.slug || p.name).toLowerCase()] ?? [];
  const isPluginVulnerable = (p: WpPlugin): boolean =>
    Boolean(p.vulnerable) || getPluginVulns(p).length > 0;
  const vulnerablePluginsCount = plugins.filter(isPluginVulnerable).length;

  const wrapStandalone = (content: ReactNode) => {
    if (embedded) return content;
    return (
      <SiteWorkspaceShell
        siteId={id || ""}
        site={site}
        activeSection="wordpress"
        isWordPress
        activePort={activePort}
        sslPort={sslPort}
        onSiteStatusChange={(s) => setSite((prev) => (prev ? { ...prev, status: s } : prev))}
      >
        {content}
      </SiteWorkspaceShell>
    );
  };

  if (loading) {
    return wrapStandalone(
      <div className="animate-fade-up">
        <div className="h-6 bg-dark-700 rounded w-48 mb-6" />
        <div className="bg-dark-800 rounded-lg border border-dark-600 p-8 animate-pulse">
          <div className="h-8 bg-dark-700 rounded w-64 mb-4" />
          <div className="h-4 bg-dark-700 rounded w-32" />
        </div>
      </div>
    );
  }

  const domain = site?.domain || "";

  // Filtered plugins
  const filteredPlugins = plugins.filter((p) => {
    if (!pluginFilter) return true;
    const q = pluginFilter.toLowerCase();
    return (
      p.name.toLowerCase().includes(q) ||
      (p.title && p.title.toLowerCase().includes(q)) ||
      p.version.toLowerCase().includes(q)
    );
  });
  const totalPluginPages = Math.ceil(filteredPlugins.length / pageSize) || 1;
  const paginatedPlugins = filteredPlugins.slice((pluginPage - 1) * pageSize, pluginPage * pageSize);

  // Filtered themes
  const filteredThemes = themes.filter((t) => {
    if (!themeFilter) return true;
    const q = themeFilter.toLowerCase();
    return (
      t.name.toLowerCase().includes(q) ||
      (t.title && t.title.toLowerCase().includes(q)) ||
      t.version.toLowerCase().includes(q)
    );
  });

  return wrapStandalone(
    <div className={embedded ? "space-y-6" : "animate-fade-up space-y-6"}>
      {error ? (
        <div className="bg-dark-800 rounded-lg border border-dark-500 p-8 text-center max-w-md mx-auto">
          <div className="w-16 h-16 bg-danger-500/15 rounded-2xl flex items-center justify-center mx-auto mb-4">
            <svg className="w-8 h-8 text-danger-400" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
              <path strokeLinecap="round" strokeLinejoin="round" d="M12 9v3.75m9-.75a9 9 0 1 1-18 0 9 9 0 0 1 18 0Zm-9 3.75h.008v.008H12v-.008Z" />
            </svg>
          </div>
          <h2 className="text-lg font-semibold text-dark-50 mb-2">Could Not Load WordPress Status</h2>
          <p className="text-sm text-dark-200 mb-6">{error}</p>
          <button
            onClick={() => { setLoading(true); loadData(); }}
            className="px-5 py-2.5 bg-rust-500 hover:bg-rust-600 text-white rounded-lg text-sm font-medium transition-colors"
          >
            Retry
          </button>
        </div>
      ) : !info?.installed ? (
        /* WordPress Not Installed */
        <div className="bg-dark-800 rounded-lg border border-dark-500 p-8 max-w-2xl mx-auto">
          <div className="text-center mb-6">
            <div className="w-16 h-16 bg-accent-500/15 rounded-2xl flex items-center justify-center mx-auto mb-4">
              <svg className="w-8 h-8 text-accent-400" viewBox="0 0 24 24" fill="currentColor">
                <path d="M12 2C6.486 2 2 6.486 2 12s4.486 10 10 10 10-4.486 10-10S17.514 2 12 2zm0 2c1.67 0 3.214.52 4.488 1.401L5.401 16.488A7.957 7.957 0 0 1 4 12c0-4.411 3.589-8 8-8zm0 16c-1.67 0-3.214-.52-4.488-1.401L18.599 7.512A7.957 7.957 0 0 1 20 12c0 4.411-3.589 8-8 8z" />
              </svg>
            </div>
            <h2 className="text-lg font-semibold text-dark-50 mb-2">WordPress Not Detected</h2>
            <p className="text-sm text-dark-200 mb-6">
              No wp-config.php found in this site's document root. Install WordPress with one click.
            </p>
            <button
              onClick={() => setShowInstall(true)}
              className="px-5 py-2.5 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600 transition-colors"
            >
              Install WordPress
            </button>
          </div>

          <InstallWordPressModal
            isOpen={showInstall}
            onClose={() => setShowInstall(false)}
            siteId={id || ""}
            domain={domain}
            onSuccess={() => {
              setShowInstall(false);
              loadData();
            }}
          />
        </div>
      ) : (
        /* WordPress Installed: Exact Plesk Reference Layout with Persistent Sidebar & Bottom Bar */
        <div className="space-y-6">
          {/* TWO-COLUMN GRID: Left Sidebar starts from the top, matching Plesk Screenshots 1, 2, 3, 4 */}
          <div className="grid grid-cols-1 lg:grid-cols-4 gap-6 items-start">
            {/* Left Column: Persistent Site Screenshot Preview & WP Toolkit Access Box */}
            <div className="lg:col-span-1 space-y-4">
              {/* Screenshot Box with Refresh Button on bottom-right corner */}
              {!embedded && (
                <div className="bg-dark-800 rounded-lg border border-dark-600 p-1.5 overflow-hidden shadow-sm">
                  <div className="relative group">
                    <SiteThumbnail domain={domain} className="w-full h-44 rounded object-cover" showRefresh={true} />
                  </div>
                </div>
              )}

              {/* WP Toolkit access Card */}
              <div className="bg-dark-800 rounded-lg border border-dark-600 p-4 space-y-3">
                <div className="text-xs font-bold text-dark-100">
                  WP Toolkit access
                </div>
                <button
                  type="button"
                  onClick={() => setShowWpToolkitModal(true)}
                  className="text-[11px] text-accent-400 hover:underline cursor-pointer text-left"
                >
                  Get WP Toolkit plugin for WordPress
                </button>

                <div className="flex items-center gap-3 pt-1">
                  <button
                    type="button"
                    onClick={handleSsoLogin}
                    disabled={ssoLoggingIn}
                    className="py-1.5 px-4 bg-accent-600 hover:bg-accent-700 disabled:opacity-50 text-white text-xs font-semibold rounded flex items-center justify-center gap-1.5 shadow transition-colors"
                    title="One-click single-use WP-Admin SSO login"
                  >
                    <svg className="w-3.5 h-3.5" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                      <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M15 7a2 2 0 012 2m4 0a6 6 0 01-7.743 5.743L11 17H9v2H7v2H4a1 1 0 01-1-1v-2.586a1 1 0 01.293-.707l5.964-5.964A6 6 0 1121 9z" />
                    </svg>
                    {ssoLoggingIn ? "Signing in..." : "Log in"}
                  </button>
                  <button
                    onClick={() => setShowSetupModal(true)}
                    className="text-xs text-accent-400 hover:underline font-medium"
                  >
                    Setup
                  </button>
                </div>

                <div className="pt-2 border-t border-dark-700/60 space-y-2 text-xs">
                  <div className="flex items-center gap-2 text-dark-200">
                    <svg className="w-4 h-4 text-dark-400 shrink-0" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                      <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M16 7a4 4 0 11-8 0 4 4 0 018 0zM12 14a7 7 0 00-7 7h14a7 7 0 00-7-7z" />
                    </svg>
                    <span className="font-mono">{setupUser}</span>
                  </div>
                  <div className="flex items-center gap-2">
                    <svg className="w-4 h-4 text-dark-400 shrink-0" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                      <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M21 12a9 9 0 01-9 9m9-9a9 9 0 00-9-9m9 9H3m9 9a9 9 0 01-9-9m9 9c1.657 0 3-4.03 3-9s-1.343-9-3-9m0 18c-1.657 0-3-4.03-3-9s1.343-9 3-9m-9 9a9 9 0 019-9" />
                    </svg>
                    <Link to={`/sites/${id}`} className="text-accent-400 hover:underline font-mono">
                      Manage domain
                    </Link>
                  </div>
                </div>
              </div>
            </div>

            {/* Right Column: Title, Tabs, and Dynamic Content by Active Tab */}
            <div className="lg:col-span-3 space-y-4">
              {/* Site Title Row with Inline Edit & Visit Site */}
              {!embedded && (
                <div className="flex items-center justify-between gap-4">
                  <div className="flex items-center gap-3">
                    <Link
                      to={`/sites/${id}`}
                      className="p-1 text-dark-400 hover:text-dark-100 rounded hover:bg-dark-700 transition-colors"
                      title="Back to site overview"
                      aria-label="Back to site overview"
                    >
                      <svg className="w-4 h-4" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
                        <path strokeLinecap="round" strokeLinejoin="round" d="M15.75 19.5 8.25 12l7.5-7.5" />
                      </svg>
                    </Link>
                    {isEditingTitle ? (
                      <input
                        type="text"
                        value={siteTitle}
                        onChange={(e) => setSiteTitle(e.target.value)}
                        onBlur={() => {
                          setIsEditingTitle(false);
                          handleSetupSave();
                        }}
                        onKeyDown={(e) => {
                          if (e.key === "Enter") {
                            setIsEditingTitle(false);
                            handleSetupSave();
                          }
                        }}
                        autoFocus
                        className="text-base font-semibold text-dark-50 bg-dark-700 border border-dark-500 rounded px-2 py-0.5 outline-none focus:border-rust-500"
                      />
                    ) : (
                      <h2 className="text-base font-semibold text-dark-50 flex items-center gap-2">
                        {siteTitle || domain}
                        <button
                          type="button"
                          aria-label="Edit site title"
                          onClick={() => setIsEditingTitle(true)}
                          className="text-dark-400 hover:text-dark-200 transition-colors"
                          title="Edit site title"
                        >
                          <svg className="w-4 h-4" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                            <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M15.232 5.232l3.536 3.536m-2.036-5.036a2.5 2.5 0 113.536 3.536L6.5 21.036H3v-3.572L16.732 3.732z" />
                          </svg>
                        </button>
                      </h2>
                    )}
                  </div>

                  <a
                    href={desktop ? buildSiteExternalUrl(domain, sslPort || activePort, Boolean(sslPort)) : (site?.ssl_enabled ? `https://${domain}` : `http://${domain}`)}
                    target="_blank"
                    rel="noopener noreferrer"
                    className="px-2.5 py-1 bg-dark-700 hover:bg-dark-600 text-dark-200 hover:text-dark-50 text-xs font-mono rounded transition-colors flex items-center gap-1.5"
                  >
                    <span>Visit Site</span>
                    <svg className="w-3.5 h-3.5" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                      <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M10 6H6a2 2 0 00-2 2v10a2 2 0 002 2h10a2 2 0 002-2v-4M14 4h6m0 0v6m0-6L10 14" />
                    </svg>
                  </a>
                </div>
              )}

              {/* 5 Navigation Tabs under Title */}
              <Tabs
                ariaLabel="WordPress management sections"
                className="border-b border-dark-600"
                activeKey={tab}
                onChange={setTab}
                items={[
                  { key: "dashboard" as const, label: "Dashboard" },
                  { key: "plugins" as const, label: `Plugins (${plugins.length})` },
                  { key: "themes" as const, label: `Themes (${themes.length})` },
                  { key: "database" as const, label: "Database" },
                  { key: "security" as const, label: "Security & Tools" },
                ]}
              />

              {/* Tab 1: DASHBOARD (Matches Plesk Screenshot 1) */}
              {tab === "dashboard" && (
                <div className="space-y-5">
                  {/* Top Action Toolbar */}
                  <div className="flex items-center gap-5 flex-wrap text-xs font-medium text-dark-200 border-b border-dark-700/60 pb-3">
                    <Link
                      to={`/files/${domain}`}
                      className="flex items-center gap-1.5 hover:text-dark-50 transition-colors"
                    >
                      <svg className="w-4 h-4 text-dark-400" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                        <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M3 7v10a2 2 0 002 2h14a2 2 0 002-2V9a2 2 0 00-2-2h-6l-2-2H5a2 2 0 00-2 2z" />
                      </svg>
                      File Manager
                    </Link>

                    {!desktop && (
                      <button
                        onClick={openCopyDataModal}
                        className="flex items-center gap-1.5 hover:text-dark-50 transition-colors"
                      >
                        <svg className="w-4 h-4 text-dark-400" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                          <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M8 7h12m0 0l-4-4m4 4l-4 4m0 6H4m0 0l4 4m-4-4l4-4" />
                        </svg>
                        Copy Data
                      </button>
                    )}

                    {desktop ? (
                      <button
                        type="button"
                        onClick={() => setShowCloneModal(true)}
                        className="flex items-center gap-1.5 hover:text-dark-50 transition-colors"
                      >
                        <svg className="w-4 h-4 text-dark-400" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                          <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M8 16H6a2 2 0 01-2-2V6a2 2 0 012-2h8a2 2 0 012 2v2m-6 12h8a2 2 0 002-2v-8a2 2 0 00-2-2h-8a2 2 0 00-2 2v8a2 2 0 002 2z" />
                        </svg>
                        Clone
                      </button>
                    ) : (
                      <Link
                        to={`/sites/${id}?tab=staging`}
                        className="flex items-center gap-1.5 hover:text-dark-50 transition-colors"
                      >
                        <svg className="w-4 h-4 text-dark-400" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                          <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M8 16H6a2 2 0 01-2-2V6a2 2 0 012-2h8a2 2 0 012 2v2m-6 12h8a2 2 0 002-2v-8a2 2 0 00-2-2h-8a2 2 0 00-2 2v8a2 2 0 002 2z" />
                        </svg>
                        Clone
                      </Link>
                    )}

                    <Link
                      to={`/sites/${id}/backups`}
                      className="flex items-center gap-1.5 hover:text-dark-50 transition-colors"
                    >
                      <svg className="w-4 h-4 text-dark-400" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                        <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M4 16v1a3 3 0 003 3h10a3 3 0 003-3v-1m-4-8l-4-4m0 0L8 8m4-4v12" />
                      </svg>
                      Back Up / Restore
                    </Link>

                    <Link
                      to={`/sites/${id}?tab=logs`}
                      className="flex items-center gap-1.5 hover:text-dark-50 transition-colors"
                    >
                      <svg className="w-4 h-4 text-dark-400" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                        <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M4 6h16M4 10h16M4 14h16M4 18h16" />
                      </svg>
                      Logs
                    </Link>

                    <button
                      onClick={() => setShowWpCliModal(true)}
                      className="flex items-center gap-1.5 hover:text-dark-50 transition-colors"
                    >
                      <svg className="w-4 h-4 text-dark-400" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                        <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M8 9l3 3-3 3m5 0h3M5 20h14a2 2 0 002-2V6a2 2 0 00-2-2H5a2 2 0 00-2 2v12a2 2 0 002 2z" />
                      </svg>
                      WP-CLI
                    </button>
                  </div>

                  {reinstallInstallId && !showIntegrityModal && (
                    <ProvisionLog
                      sseUrl={`/api/services/install/${reinstallInstallId}/log`}
                      title="Re-installing WordPress Core..."
                      onComplete={(ok, errorDetail) => {
                        setReinstallInstallId(null);
                        setReinstallingCore(false);
                        if (ok === false) {
                          showGlobalNotification("error", errorDetail || "WordPress core re-install failed.");
                          return;
                        }
                        showGlobalNotification("success", "WordPress core files re-installed cleanly!");
                        loadData();
                      }}
                    />
                  )}

                  {/* 4 Feature Boxes Grid (Updates, Tools, Security, Performance) */}
                  <div className="grid grid-cols-1 md:grid-cols-2 gap-5">
                    {/* Card 1: Updates */}
                    <div className="bg-dark-800 rounded-lg border border-dark-600 p-5 space-y-3.5">
                      <div className="flex items-center gap-1.5">
                        <h3 className="text-sm font-bold text-dark-50">Updates</h3>
                        <MetricInfoTip
                          label="WordPress Updates"
                          description="Tracks WordPress core, plugin, and theme versions and flags available updates or known vulnerabilities via WP-CLI."
                          items={[
                            "Re-install Core replaces official WordPress core files without overwriting wp-content or wp-config.php.",
                            "Open the Plugins or Themes tabs for bulk updates, rollbacks, and auto-update toggles.",
                          ]}
                        />
                      </div>
                      <div className="space-y-3 text-xs">
                        <div className="flex items-center justify-between">
                          <span className="text-dark-300">WordPress</span>
                          <div className="flex items-center gap-2">
                            <span className="font-mono text-dark-100">{info?.version || "7.1.5"}</span>
                            <button
                              onClick={handleReinstallCore}
                              disabled={reinstallingCore}
                              className="text-[11px] text-accent-400 hover:underline font-medium transition-colors"
                              title="Safely re-install pristine official WordPress core files"
                            >
                              {reinstallingCore ? "Re-installing..." : "[Re-install Core]"}
                            </button>
                          </div>
                        </div>
                        <div className="flex items-center justify-between">
                          <span className="text-dark-300">Plugins</span>
                          {plugins.some((p) => p.update_available || isPluginVulnerable(p)) ? (
                            <button
                              onClick={openPluginUpdatesModal}
                              className="text-warn-400 hover:underline flex items-center gap-1 font-medium"
                            >
                              <svg className="w-3.5 h-3.5 shrink-0" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                                <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M12 9v2m0 4h.01m-6.938 4h13.856c1.54 0 2.502-1.667 1.732-3L13.732 4c-.77-1.333-2.694-1.333-3.464 0L3.34 16c-.77 1.333.192 3 1.732 3z" />
                              </svg>
                              Install plugin updates
                            </button>
                          ) : (
                            <span className="text-dark-300">Up-to-date</span>
                          )}
                        </div>
                        <div className="flex items-center justify-between">
                          <span className="text-dark-300">Themes</span>
                          {themes.some((t) => t.update_available || t.vulnerable) ? (
                            <button
                              onClick={openThemeUpdatesModal}
                              className="text-warn-400 hover:underline flex items-center gap-1 font-medium"
                            >
                              <svg className="w-3.5 h-3.5 shrink-0" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                                <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M12 9v2m0 4h.01m-6.938 4h13.856c1.54 0 2.502-1.667 1.732-3L13.732 4c-.77-1.333-2.694-1.333-3.464 0L3.34 16c-.77 1.333.192 3 1.732 3z" />
                              </svg>
                              Install theme updates
                            </button>
                          ) : (
                            <span className="text-dark-300">Up-to-date</span>
                          )}
                        </div>
                      </div>
                    </div>

                    {/* Card 2: Tools */}
                    <div className="bg-dark-800 rounded-lg border border-dark-600 p-5 space-y-3.5">
                      <h3 className="text-sm font-bold text-dark-50">Tools</h3>
                      <div className="space-y-3 text-xs">
                        <div className="flex items-center justify-between">
                          <span className="text-dark-300">PHP</span>
                          <span className="text-dark-100">
                            {site?.php_version || "8.3.37"}{" "}
                            <Link to={`/sites/${id}`} className="text-accent-400 hover:underline ml-1">
                              Details
                            </Link>
                          </span>
                        </div>

                        {/* Debugging row with toggle on left */}
                        <div className="flex items-center gap-2">
                          <button
                            type="button"
                            role="switch"
                            aria-checked={wpDebug}
                            aria-label="WordPress debugging (WP_DEBUG)"
                            onClick={() => handleToggleFeature("wp_debug", !wpDebug)}
                            className={`relative inline-flex h-6 w-11 shrink-0 items-center rounded-full transition-colors ${
                              wpDebug ? "bg-accent-600" : "bg-dark-600"
                            }`}
                          >
                            <span className={`inline-block h-4 w-4 rounded-full bg-white transition-transform ${wpDebug ? "translate-x-6" : "translate-x-1"}`} />
                          </button>
                          <span className="text-dark-200">Debugging</span>
                          <span className="text-dark-400 hover:text-dark-200 cursor-pointer text-xs" title="WP_DEBUG directives">ⓘ</span>
                          <button aria-label="Debugging settings"
                            onClick={() => {
                              setDebugEnabledDraft(wpDebug);
                              setShowDebugModal(true);
                            }}
                            className="text-dark-400 hover:text-dark-200 transition-colors"
                            title="Debugging settings"
                          >
                            <svg className="w-3.5 h-3.5" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                              <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={1.8} d="M12 6V4m0 2a2 2 0 100 4m0-4a2 2 0 110 4m-6 8a2 2 0 100-4m0 4a2 2 0 110-4m0 4v2m0-6V4m6 6v10m6-2a2 2 0 100-4m0 4a2 2 0 110-4m0 4v2m0-6V4" />
                            </svg>
                          </button>
                        </div>

                        {/* Password protection row with toggle on left */}
                        <div className="flex items-center gap-2">
                          <button
                            type="button"
                            role="switch"
                            aria-checked={passProtect}
                            aria-label="Password protection"
                            onClick={() => {
                              if (!passProtect) setShowPassModal(true);
                              else handleToggleFeature("pass_protect", false);
                            }}
                            className={`relative inline-flex h-6 w-11 shrink-0 items-center rounded-full transition-colors ${
                              passProtect ? "bg-accent-600" : "bg-dark-600"
                            }`}
                          >
                            <span className={`inline-block h-4 w-4 rounded-full bg-white transition-transform ${passProtect ? "translate-x-6" : "translate-x-1"}`} />
                          </button>
                          <span className="text-dark-200">Password protection</span>
                          <span className="text-dark-400 hover:text-dark-200 cursor-pointer text-xs" title="HTTP Basic Authentication">ⓘ</span>
                          <button aria-label="Password protection settings"
                            onClick={() => setShowPassModal(true)}
                            className="text-dark-400 hover:text-dark-200 transition-colors"
                            title="Password protection settings"
                          >
                            <svg className="w-3.5 h-3.5" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                              <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={1.8} d="M12 6V4m0 2a2 2 0 100 4m0-4a2 2 0 110 4m-6 8a2 2 0 100-4m0 4a2 2 0 110-4m0 4v2m0-6V4m6 6v10m6-2a2 2 0 100-4m0 4a2 2 0 110-4m0 4v2m0-6V4" />
                            </svg>
                          </button>
                        </div>
                      </div>
                    </div>

                    {/* Card 3: Security */}
                    <div className="bg-dark-800 rounded-lg border border-dark-600 p-5 space-y-3.5">
                      <div className="flex items-center gap-1.5">
                        <h3 className="text-sm font-bold text-dark-50">Security</h3>
                        <MetricInfoTip
                          label="WordPress Security & Scans"
                          description={
                            desktop
                              ? "Displays local HTTPS status (mkcert Local CA or HTTP) and checks installed extensions against live CVE advisories."
                              : "Displays HTTPS status and checks installed plugins and themes against live CVE advisories."
                          }
                          items={[
                            "Scan Vulnerabilities refreshes CVE matches for installed plugins and themes.",
                            "Security Audit inspects and applies hardening rules such as file editing and xmlrpc controls.",
                          ]}
                        />
                      </div>
                      <div className="space-y-3 text-xs">
                        <div className="flex items-center gap-1.5 text-rust-400 font-medium">
                          <svg className="w-3.5 h-3.5 shrink-0" fill="currentColor" viewBox="0 0 20 20">
                            <path fillRule="evenodd" d="M10 1a4.5 4.5 0 0 0-4.5 4.5V9H5a2 2 0 0 0-2 2v6a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2v-6a2 2 0 0 0-2-2h-.5V5.5A4.5 4.5 0 0 0 10 1Zm3 8V5.5a3 3 0 1 0-6 0V9h6Z" clipRule="evenodd" />
                          </svg>
                          <span>{desktop ? (sslPort ? "mkcert Local CA (HTTPS Active)" : "Local HTTP") : "Let's Encrypt"}</span>
                        </div>

                        <div className="space-y-1.5">
                          <div className="flex items-center gap-3 flex-wrap">
                            <button
                              onClick={() => runVulnScan(false)}
                              disabled={scanningVulns}
                              className="text-accent-400 hover:underline flex items-center gap-1 text-xs font-medium disabled:opacity-50"
                            >
                              {scanningVulns ? "Scanning CVEs..." : "Scan Vulnerabilities"}
                            </button>
                            <button
                              onClick={() => setTab("security")}
                              className="text-dark-300 hover:text-dark-100 hover:underline text-xs"
                            >
                              Security Audit →
                            </button>
                          </div>
                          <button
                            onClick={() => setShowMitigateModal(true)}
                            className="text-warn-400 hover:underline flex items-center gap-1 text-xs"
                          >
                            <svg className="w-3.5 h-3.5 shrink-0" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                              <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M12 9v2m0 4h.01m-6.938 4h13.856c1.54 0 2.502-1.667 1.732-3L13.732 4c-.77-1.333-2.694-1.333-3.464 0L3.34 16c-.77 1.333.192 3 1.732 3z" />
                            </svg>
                            Mitigate vulnerabilities {vulnerablePluginsCount > 0 ? `(${vulnerablePluginsCount})` : ""}
                          </button>
                        </div>

                        {/* Vulnerability Protection row with toggle on left */}
                        <div className="flex items-center gap-2">
                          <button
                            type="button"
                            role="switch"
                            aria-checked={vulnProtect}
                            aria-label="Vulnerability protection"
                            onClick={() => handleToggleFeature("vuln_protect", !vulnProtect)}
                            className={`relative inline-flex h-6 w-11 shrink-0 items-center rounded-full transition-colors ${
                              vulnProtect ? "bg-accent-600" : "bg-dark-600"
                            }`}
                          >
                            <span className={`inline-block h-4 w-4 rounded-full bg-white transition-transform ${vulnProtect ? "translate-x-6" : "translate-x-1"}`} />
                          </button>
                          <span className="text-dark-400 text-xs">🔒</span>
                          <span className="text-dark-200">Vulnerability Protection</span>
                          <span className="text-dark-400 hover:text-dark-200 cursor-pointer text-xs" title="Real-time patch management">ⓘ</span>
                        </div>

                        {/* Hotlink protection row with toggle on left */}
                        <div className="flex items-center gap-2">
                          <button
                            type="button"
                            role="switch"
                            aria-checked={hotlinkProtect}
                            aria-label="Hotlink protection"
                            onClick={() => handleToggleFeature("hotlink_protection", !hotlinkProtect)}
                            className={`relative inline-flex h-6 w-11 shrink-0 items-center rounded-full transition-colors ${
                              hotlinkProtect ? "bg-accent-600" : "bg-dark-600"
                            }`}
                          >
                            <span className={`inline-block h-4 w-4 rounded-full bg-white transition-transform ${hotlinkProtect ? "translate-x-6" : "translate-x-1"}`} />
                          </button>
                          <span className="text-dark-200">Hotlink protection</span>
                          <span className="text-dark-400 hover:text-dark-200 cursor-pointer text-xs" title="Blocks hotlink image embedding">ⓘ</span>
                          <button aria-label="Hotlink protection settings"
                            onClick={() => setShowHotlinkModal(true)}
                            className="text-dark-400 hover:text-dark-200 transition-colors"
                            title="Hotlink protection settings"
                          >
                            <svg className="w-3.5 h-3.5" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                              <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={1.8} d="M12 6V4m0 2a2 2 0 100 4m0-4a2 2 0 110 4m-6 8a2 2 0 100-4m0 4a2 2 0 110-4m0 4v2m0-6V4m6 6v10m6-2a2 2 0 100-4m0 4a2 2 0 110-4m0 4v2m0-6V4" />
                            </svg>
                          </button>
                        </div>
                      </div>
                    </div>

                    {/* Card 4: Performance */}
                    <div className="bg-dark-800 rounded-lg border border-dark-600 p-5 space-y-3.5">
                      <h3 className="text-sm font-bold text-dark-50">Performance</h3>
                      <div className="space-y-3 text-xs">
                        {/* Search engine indexing with toggle on left */}
                        <div className="flex items-center gap-2">
                          <button
                            type="button"
                            role="switch"
                            aria-checked={searchIndexing}
                            aria-label="Search engine indexing"
                            onClick={() => handleToggleFeature("search_indexing", !searchIndexing)}
                            className={`relative inline-flex h-6 w-11 shrink-0 items-center rounded-full transition-colors ${
                              searchIndexing ? "bg-accent-600" : "bg-dark-600"
                            }`}
                          >
                            <span className={`inline-block h-4 w-4 rounded-full bg-white transition-transform ${searchIndexing ? "translate-x-6" : "translate-x-1"}`} />
                          </button>
                          <span className="text-dark-200">Search engine indexing</span>
                          <span className="text-dark-400 hover:text-dark-200 cursor-pointer text-xs" title="Controls WordPress blog_public setting">ⓘ</span>
                        </div>

                        {/* Caching (nginx) with toggle on left */}
                        <div className="flex items-center gap-2">
                          <button
                            type="button"
                            role="switch"
                            aria-checked={nginxCache}
                            aria-label="Nginx page caching"
                            onClick={() => handleToggleFeature("caching", !nginxCache)}
                            className={`relative inline-flex h-6 w-11 shrink-0 items-center rounded-full transition-colors ${
                              nginxCache ? "bg-accent-600" : "bg-dark-600"
                            }`}
                          >
                            <span className={`inline-block h-4 w-4 rounded-full bg-white transition-transform ${nginxCache ? "translate-x-6" : "translate-x-1"}`} />
                          </button>
                          <span className="text-dark-200">Caching (WP / Local)</span>
                          <span className="text-dark-400 hover:text-dark-200 cursor-pointer text-xs" title="WP_CACHE & page caching">ⓘ</span>
                          <button aria-label="Cache settings & purge"
                            onClick={() => setShowCacheModal(true)}
                            className="text-dark-400 hover:text-dark-200 transition-colors"
                            title="Cache settings & purge"
                          >
                            <svg className="w-3.5 h-3.5" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                              <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={1.8} d="M12 6V4m0 2a2 2 0 100 4m0-4a2 2 0 110 4m-6 8a2 2 0 100-4m0 4a2 2 0 110-4m0 4v2m0-6V4m6 6v10m6-2a2 2 0 100-4m0 4a2 2 0 110-4m0 4v2m0-6V4" />
                            </svg>
                          </button>
                        </div>

                        {/* Take over wp-cron.php with toggle on left */}
                        <div className="flex items-center gap-2">
                          <button
                            type="button"
                            role="switch"
                            aria-checked={takeoverCron}
                            aria-label="Take over wp-cron.php"
                            onClick={() => handleToggleFeature("takeover_cron", !takeoverCron)}
                            className={`relative inline-flex h-6 w-11 shrink-0 items-center rounded-full transition-colors ${
                              takeoverCron ? "bg-accent-600" : "bg-dark-600"
                            }`}
                          >
                            <span className={`inline-block h-4 w-4 rounded-full bg-white transition-transform ${takeoverCron ? "translate-x-6" : "translate-x-1"}`} />
                          </button>
                          <span className="text-dark-200">Take over wp-cron.php</span>
                          <span className="text-dark-400 hover:text-dark-200 cursor-pointer text-xs" title="Executes cron via system crontab instead of visitor requests">ⓘ</span>
                        </div>
                      </div>
                    </div>
                  </div>
                </div>
              )}

              {/* Tab 2: PLUGINS */}
              {tab === "plugins" && (
                <WpExtensionTable
                  kind="plugin"
                  items={paginatedPlugins}
                  allFilteredCount={filteredPlugins.length}
                  selected={selectedPlugins}
                  onToggleSelect={(name, checked) => {
                    const next = new Set(selectedPlugins);
                    if (checked) next.add(name);
                    else next.delete(name);
                    setSelectedPlugins(next);
                  }}
                  onToggleSelectAll={(checked) => {
                    if (checked) setSelectedPlugins(new Set(filteredPlugins.map((p) => p.name)));
                    else setSelectedPlugins(new Set());
                  }}
                  busy={busy.startsWith("plugin-")}
                  filter={pluginFilter}
                  onFilterChange={(val) => {
                    setPluginFilter(val);
                    setPluginPage(1);
                  }}
                  autoUpdateAll={autoUpdatePlugins}
                  onToggleAutoUpdateAll={async () => {
                    const next = !autoUpdatePlugins;
                    setAutoUpdatePlugins(next);
                    await handlePluginAction("all", next ? "enable-all-autoupdate" : "disable-all-autoupdate");
                    loadPlugins();
                  }}
                  onInstallClick={() => setShowInstallPluginModal(true)}
                  onBulkDelete={async () => {
                    for (const name of Array.from(selectedPlugins)) {
                      await handlePluginAction(name, "delete");
                    }
                    setSelectedPlugins(new Set());
                  }}
                  onToggleActive={(p) => handlePluginAction(p.name, p.status === "active" ? "deactivate" : "activate")}
                  onToggleAutoUpdate={async (p) => {
                    await handlePluginAction(p.name, p.auto_update === "on" ? "disable-autoupdate" : "enable-autoupdate");
                    loadPlugins();
                  }}
                  onUpdate={(p) => handlePluginAction(p.name, "update")}
                  onRollback={(p) => openRollbackModal("plugin", p)}
                  onDelete={(p) => handlePluginAction(p.name, "delete")}
                  getVulnBadge={(p) => {
                    const vulns = getPluginVulns(p);
                    if (!p.vulnerable && vulns.length === 0) return null;
                    const critical = vulns.some((v) => v.severity === "critical" || v.severity === "high");
                    const tooltip = vulns
                      .map((v) => `[${v.severity.toUpperCase()}] ${v.title}${v.fixed_in ? ` (fixed in ${v.fixed_in})` : ""}`)
                      .join("\n") || "Known vulnerability detected";
                    return { count: vulns.length, critical, tooltip };
                  }}
                  page={pluginPage}
                  totalPages={totalPluginPages}
                  onPageChange={setPluginPage}
                />
              )}

              {/* Tab 3: THEMES */}
              {tab === "themes" && (
                <WpExtensionTable
                  kind="theme"
                  items={filteredThemes}
                  allFilteredCount={filteredThemes.length}
                  selected={selectedThemes}
                  onToggleSelect={(name, checked) => {
                    const next = new Set(selectedThemes);
                    if (checked) next.add(name);
                    else next.delete(name);
                    setSelectedThemes(next);
                  }}
                  onToggleSelectAll={(checked) => {
                    if (checked) setSelectedThemes(new Set(filteredThemes.map((t) => t.name)));
                    else setSelectedThemes(new Set());
                  }}
                  busy={busy.startsWith("theme-")}
                  filter={themeFilter}
                  onFilterChange={setThemeFilter}
                  autoUpdateAll={autoUpdateThemes}
                  onToggleAutoUpdateAll={async () => {
                    const next = !autoUpdateThemes;
                    setAutoUpdateThemes(next);
                    await handleThemeAction("all", next ? "enable-all-autoupdate" : "disable-all-autoupdate");
                    loadThemes();
                  }}
                  onInstallClick={() => setShowInstallThemeModal(true)}
                  onBulkDelete={async () => {
                    for (const name of Array.from(selectedThemes)) {
                      await handleThemeAction(name, "delete");
                    }
                    setSelectedThemes(new Set());
                  }}
                  onToggleActive={(t) => {
                    if (t.status !== "active") {
                      handleThemeAction(t.name, "activate");
                    } else if (themes.length > 1) {
                      handleThemeAction(t.name, "deactivate");
                    }
                  }}
                  onToggleAutoUpdate={async (t) => {
                    await handleThemeAction(t.name, t.auto_update === "on" ? "disable-autoupdate" : "enable-autoupdate");
                    loadThemes();
                  }}
                  onUpdate={(t) => handleThemeAction(t.name, "update")}
                  onRollback={(t) => openRollbackModal("theme", t)}
                  onDelete={(t) => handleThemeAction(t.name, "delete")}
                />
              )}

              {/* Tab 4: DATABASE (Matches Plesk Screenshot 4) */}
              {tab === "database" && (
                <div className="bg-dark-800 rounded-lg border border-dark-600 p-6 space-y-5">
                  <h2 className="text-base font-bold text-dark-50">Database</h2>

                  <div className="space-y-4 text-xs">
                    <div className="grid grid-cols-3 py-2.5 border-b border-dark-700/60 items-center">
                      <span className="text-dark-300">Database name</span>
                      <div className="col-span-2 flex items-center gap-2">
                        <Link
                          to={dbInfo?.db_id ? `/databases?dbId=${encodeURIComponent(dbInfo.db_id)}&search=${encodeURIComponent(dbInfo.db_name || "")}&autoOpen=true` : `/databases?search=${encodeURIComponent(dbInfo?.db_name || "")}&autoOpen=true`}
                          className="font-mono text-accent-400 hover:text-accent-300 hover:underline font-medium"
                        >
                          {dbInfo?.db_name || "wp_db"}
                        </Link>
                        <Link
                          to={dbInfo?.db_id ? `/databases?dbId=${encodeURIComponent(dbInfo.db_id)}&search=${encodeURIComponent(dbInfo.db_name || "")}&autoOpen=true` : `/databases?search=${encodeURIComponent(dbInfo?.db_name || "")}&autoOpen=true`}
                          className="text-xs text-accent-400 hover:underline"
                        >
                          [open in Database Manager]
                        </Link>
                      </div>
                    </div>

                    <div className="grid grid-cols-3 py-2.5 border-b border-dark-700/60 items-center">
                      <span className="text-dark-300">Database table prefix</span>
                      <div className="col-span-2">
                        <span className="font-mono text-dark-100">{dbInfo?.table_prefix || "wp_"}</span>
                      </div>
                    </div>

                    <div className="grid grid-cols-3 py-2.5 border-b border-dark-700/60 items-center">
                      <span className="text-dark-300">Database user name</span>
                      <div className="col-span-2 flex items-center gap-2">
                        <span className="font-mono text-dark-100">{dbInfo?.db_user || "wp_user"}</span>
                        {dbInfo?.db_engine === "sqlite" ? (
                          <span className="text-[11px] text-dark-400 font-mono">(SQLite — file-based, no password)</span>
                        ) : (
                          <button
                            onClick={() => setShowDbUserModal(true)}
                            className="text-xs text-accent-400 hover:underline"
                          >
                            [change]
                          </button>
                        )}
                      </div>
                    </div>

                    <div className="grid grid-cols-3 py-2.5 items-center">
                      <span className="text-dark-300">Database server</span>
                      <div className="col-span-2">
                        <span className="font-mono text-dark-100">{dbInfo?.db_host || "localhost:3306"}</span>
                      </div>
                    </div>
                  </div>

                  <div className="pt-4 border-t border-dark-700/80">
                    <DatabaseImportPanel
                      siteId={id!}
                      domain={site?.domain || ""}
                      isWordPress={true}
                      targetUrl={
                        desktop
                          ? buildSiteExternalUrl(site?.domain || "", sslPort || activePort, Boolean(sslPort))
                          : site?.ssl_enabled
                          ? `https://${site?.domain}`
                          : `http://${site?.domain}`
                      }
                      onImported={() => {
                        loadData();
                        loadDbInfo();
                      }}
                    />
                  </div>
                </div>
              )}

              {/* Tab 5: SECURITY & TOOLS */}
              {tab === "security" && (
                <div className="space-y-5">
                  {/* Security Hardening Audit */}
                  <div className="bg-dark-800 rounded-lg border border-dark-600 p-5 space-y-4">
                    <div className="flex items-center justify-between flex-wrap gap-2">
                      <div>
                        <h2 className="text-sm font-bold text-dark-50">Security Hardening Audit</h2>
                        <p className="text-xs text-dark-400 mt-0.5">
                          Inspect wp-config.php, upload PHP blocking, file permissions, and auto-updates.
                        </p>
                      </div>
                      <div className="flex items-center gap-2">
                        {securityChecks.some((c) => c.status !== "pass" && c.auto_fixable) && (
                          <button
                            onClick={() =>
                              applyHardeningFixes(
                                securityChecks
                                  .filter((c) => c.status !== "pass" && c.auto_fixable)
                                  .map((c) => c.name)
                              )
                            }
                            disabled={hardeningBusy}
                            className="px-3 py-1.5 bg-accent-600 hover:bg-accent-700 text-white rounded text-xs font-medium disabled:opacity-50"
                          >
                            {hardeningBusy ? "Applying..." : "Fix All Auto-Fixable"}
                          </button>
                        )}
                        <button
                          onClick={loadSecurityChecks}
                          disabled={securityLoading}
                          className="px-3 py-1.5 bg-dark-700 hover:bg-dark-600 text-dark-100 rounded text-xs font-medium disabled:opacity-50"
                        >
                          {securityLoading ? "Checking..." : "Re-check"}
                        </button>
                      </div>
                    </div>

                    {securityLoading && securityChecks.length === 0 ? (
                      <div className="text-xs text-dark-400 py-4 text-center">Running security audit...</div>
                    ) : securityChecks.length === 0 ? (
                      <div className="text-xs text-dark-400 py-4 text-center">No security checks loaded yet.</div>
                    ) : (
                      <div className="divide-y divide-dark-700 border border-dark-700 rounded-lg overflow-hidden">
                        {securityChecks.map((check) => (
                          <div key={check.name} className="flex items-center gap-3 px-3.5 py-2.5 bg-dark-900/40">
                            <span
                              className={`text-xs font-mono uppercase px-1.5 py-0.5 rounded shrink-0 ${
                                check.status === "pass"
                                  ? "bg-rust-500/15 text-rust-400"
                                  : check.status === "warning"
                                  ? "bg-warn-500/15 text-warn-400"
                                  : "bg-danger-500/15 text-danger-400"
                              }`}
                            >
                              {check.status}
                            </span>
                            <div className="flex-1 min-w-0">
                              <div className="text-xs font-medium text-dark-100">{check.label}</div>
                              {check.description && (
                                <div className="text-[11px] text-dark-400">{check.description}</div>
                              )}
                            </div>
                            {check.status !== "pass" && check.auto_fixable && (
                              <button
                                onClick={() => applyHardeningFixes([check.name])}
                                disabled={hardeningBusy}
                                className="px-2.5 py-1 bg-accent-600 hover:bg-accent-700 text-white rounded text-xs font-medium disabled:opacity-50 shrink-0"
                              >
                                Fix
                              </button>
                            )}
                          </div>
                        ))}
                      </div>
                    )}
                  </div>

                  {/* Live Plugin Vulnerability Scanner */}
                  <div className="bg-dark-800 rounded-lg border border-dark-600 p-5 space-y-3">
                    <div className="flex items-center justify-between flex-wrap gap-2">
                      <div>
                        <h2 className="text-sm font-bold text-dark-50">Live Plugin Vulnerability Scan</h2>
                        <p className="text-xs text-dark-400 mt-0.5">
                          Queries the live WPVulnerability CVE feed against installed plugin versions.
                        </p>
                      </div>
                      <button
                        onClick={() => runVulnScan(false)}
                        disabled={scanningVulns}
                        className="px-3 py-1.5 bg-rust-500 hover:bg-rust-600 text-white rounded text-xs font-medium disabled:opacity-50"
                      >
                        {scanningVulns ? "Scanning..." : "Run CVE Scan"}
                      </button>
                    </div>
                    {vulnScan && (
                      <div className="space-y-2">
                        {vulnScan.total_vulns === 0 ? (
                          <div className="px-3 py-2 bg-rust-500/10 border border-rust-500/20 rounded text-xs text-rust-400 font-mono">
                            ✓ Clean — 0 known vulnerabilities across installed plugins.
                          </div>
                        ) : (
                          <div className="space-y-1.5">
                            {vulnScan.plugin_vulns
                              .filter((p) => p.vulnerabilities?.length > 0)
                              .map((p) => (
                                <div key={p.slug} className="p-3 bg-danger-500/10 border border-danger-500/20 rounded space-y-1">
                                  <div className="text-xs font-semibold text-dark-50 font-mono">
                                    {p.name || p.slug} v{p.installed_version}
                                  </div>
                                  {p.vulnerabilities.map((v, i) => (
                                    <div key={i} className="text-xs text-danger-300 flex items-center gap-2 flex-wrap">
                                      <span className="uppercase font-mono text-[10px] px-1.5 py-0.5 rounded bg-danger-500/20 text-danger-300">
                                        {v.severity}
                                      </span>
                                      <span>{v.title}</span>
                                      {v.fixed_in && (
                                        <span className="text-dark-400 font-mono text-[11px]">
                                          (fixed in {v.fixed_in})
                                        </span>
                                      )}
                                    </div>
                                  ))}
                                </div>
                              ))}
                          </div>
                        )}
                      </div>
                    )}
                  </div>

                  {/* Optimize DB + Search & Replace */}
                  <div className="grid grid-cols-1 md:grid-cols-2 gap-4">
                    <div className="bg-dark-800 rounded-lg border border-dark-600 p-5 space-y-3">
                      <h3 className="text-sm font-bold text-dark-50">Optimize Database</h3>
                      <p className="text-xs text-dark-400">
                        Defragments and compacts WordPress tables (OPTIMIZE TABLE / SQLite VACUUM).
                      </p>
                      {optimizeDbMsg && (
                        <div className="px-3 py-2 bg-rust-500/10 border border-rust-500/20 rounded text-xs font-mono text-rust-300">
                          {optimizeDbMsg}
                        </div>
                      )}
                      <button
                        onClick={handleOptimizeDb}
                        disabled={optimizingDb}
                        className="px-4 py-2 bg-rust-500 hover:bg-rust-600 text-white rounded text-xs font-medium disabled:opacity-50"
                      >
                        {optimizingDb ? "Optimizing..." : "Optimize Database Tables"}
                      </button>
                    </div>

                    <div className="bg-dark-800 rounded-lg border border-dark-600 p-5 space-y-3">
                      <h3 className="text-sm font-bold text-dark-50">Search & Replace (Serialized-Safe)</h3>
                      <div className="space-y-2">
                        <input
                          type="text"
                          value={srSearch}
                          onChange={(e) => setSrSearch(e.target.value)}
                          placeholder="Search string (e.g. http://old.test)"
                          className="w-full px-3 py-1.5 bg-dark-900 border border-dark-600 rounded text-xs text-dark-100 font-mono outline-none focus:border-rust-500"
                        />
                        <input
                          type="text"
                          value={srReplace}
                          onChange={(e) => setSrReplace(e.target.value)}
                          placeholder="Replace with (e.g. https://new.com)"
                          className="w-full px-3 py-1.5 bg-dark-900 border border-dark-600 rounded text-xs text-dark-100 font-mono outline-none focus:border-rust-500"
                        />
                        <label className="flex items-center gap-2 text-xs text-dark-200 cursor-pointer">
                          <input
                            type="checkbox"
                            checked={srDryRun}
                            onChange={(e) => setSrDryRun(e.target.checked)}
                            className="rounded border-dark-500 bg-dark-800 text-rust-500"
                          />
                          Dry run (preview without modifying database)
                        </label>
                      </div>
                      {srOutcome && (
                        <div
                          className={`p-2.5 rounded border text-xs font-mono space-y-1 ${
                            srOutcome.ok
                              ? "bg-dark-900/70 border-dark-700 text-dark-200"
                              : "bg-danger-500/10 border-danger-500/20 text-danger-400"
                          }`}
                        >
                          <div>{srOutcome.message}</div>
                          {srOutcome.output && (
                            <pre className="whitespace-pre-wrap max-h-36 overflow-y-auto text-[11px] text-dark-300">
                              {srOutcome.output}
                            </pre>
                          )}
                        </div>
                      )}
                      <button
                        onClick={handleSearchReplace}
                        disabled={srRunning || !srSearch.trim()}
                        className="px-4 py-2 bg-rust-500 hover:bg-rust-600 text-white rounded text-xs font-medium disabled:opacity-50"
                      >
                        {srRunning ? "Running..." : srDryRun ? "Preview (Dry Run)" : "Run Search & Replace"}
                      </button>
                    </div>
                  </div>

                  {/* Live wp-content/debug.log Viewer */}
                  <div className="bg-dark-800 rounded-lg border border-dark-600 p-5 space-y-3">
                    <div className="flex items-center justify-between flex-wrap gap-2">
                      <div>
                        <h3 className="text-sm font-bold text-dark-50">wp-content/debug.log</h3>
                        <p className="text-xs text-dark-400 mt-0.5">
                          {debugLogState?.exists
                            ? `Showing latest 200 lines (${Math.max(1, Math.round((debugLogState.size_bytes || 0) / 1024))} KB)`
                            : "No wp-content/debug.log file exists yet (enable WP_DEBUG_LOG to record PHP errors)."}
                        </p>
                      </div>
                      <div className="flex items-center gap-2">
                        <button
                          onClick={loadDebugLog}
                          disabled={debugLogLoading}
                          className="px-3 py-1.5 bg-dark-700 hover:bg-dark-600 text-dark-100 rounded text-xs font-medium disabled:opacity-50"
                        >
                          {debugLogLoading ? "Loading..." : "Refresh"}
                        </button>
                        <button
                          onClick={clearDebugLog}
                          disabled={debugLogClearing || !debugLogState?.exists}
                          className="px-3 py-1.5 bg-danger-500/15 hover:bg-danger-500/25 text-danger-400 border border-danger-500/20 rounded text-xs font-medium disabled:opacity-40"
                        >
                          {debugLogClearing ? "Clearing..." : "Clear Log"}
                        </button>
                      </div>
                    </div>
                    <pre className="bg-dark-950 border border-dark-700 rounded-lg p-3 text-[11px] font-mono text-dark-200 max-h-64 overflow-y-auto whitespace-pre-wrap">
                      {debugLogState?.content
                        ? debugLogState.content
                        : debugLogLoading
                        ? "Reading wp-content/debug.log..."
                        : "(debug.log is empty)"}
                    </pre>
                  </div>
                </div>
              )}
            </div>
          </div>

          {/* PERSISTENT BOTTOM BAR: Matches all 4 Plesk screenshots */}
          <div className="pt-4 border-t border-dark-600 flex items-center justify-between flex-wrap gap-4 text-xs text-dark-300 bg-dark-850 p-4 rounded-lg border">
            <div className="flex items-center gap-4 flex-wrap">
              <button
                onClick={() => {
                  loadData();
                  showGlobalNotification("info", "Refreshed updates");
                }}
                className="hover:text-dark-100 flex items-center gap-1 transition-colors"
              >
                <svg className="w-3.5 h-3.5" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                  <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M4 4v5h.582m15.356 2A8.001 8.001 0 004.582 9m0 0H9m11 11v-5h-.581m0 0a8.003 8.003 0 01-15.357-2m15.357 2H15" />
                </svg>
                Updates
              </button>
              {!desktop && (
                <button
                  type="button"
                  onClick={openAutoupdateModal}
                  className="text-accent-400 hover:underline transition-colors"
                >
                  Autoupdate settings
                </button>
              )}
              <div className="flex items-center gap-1.5">
                <button
                  type="button"
                  role="switch"
                  aria-checked={smartUpdate}
                  aria-label="Smart Update"
                  onClick={() => {
                    setSmartUpdate(!smartUpdate);
                    showGlobalNotification("info", `Smart Update ${!smartUpdate ? "enabled" : "disabled"}`);
                  }}
                  className={`relative inline-flex h-6 w-11 shrink-0 items-center rounded-full transition-colors ${
                    smartUpdate ? "bg-accent-600" : "bg-dark-600"
                  }`}
                >
                  <span className={`inline-block h-4 w-4 rounded-full bg-white transition-transform ${smartUpdate ? "translate-x-6" : "translate-x-1"}`} />
                </button>
                <span className="text-[10px]" aria-hidden="true">🔒</span>
                <span className="text-dark-200">Smart Update</span>
                <span className="text-dark-400 hover:text-dark-200 cursor-pointer text-xs" title="Snapshots files + database before updating and automatically rolls back if HTTP health checks fail">ⓘ</span>
              </div>
              <button
                onClick={() => handleUpdate("all")}
                disabled={busy.startsWith("update-")}
                className="px-2.5 py-1 bg-rust-500/20 hover:bg-rust-500/30 text-rust-400 rounded text-xs font-medium disabled:opacity-50 transition-colors"
              >
                {busy === "update-all"
                  ? "Updating..."
                  : smartUpdate
                  ? "Run Smart Update"
                  : "Update All"}
              </button>
            </div>

            <div className="flex items-center gap-4 flex-wrap">
              <button
                onClick={handleCheckIntegrity}
                className="text-accent-400 hover:underline flex items-center gap-1.5 transition-colors"
              >
                <svg className="w-4 h-4" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                  <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M9 12l2 2 4-4m5.618-4.016A11.955 11.955 0 0112 2.944a11.955 11.955 0 01-8.618 3.04A12.02 12.02 0 003 9c0 5.591 3.824 10.29 9 11.622 5.176-1.332 9-6.03 9-11.622 0-1.042-.133-2.052-.382-3.016z" />
                </svg>
                Check WordPress Integrity
              </button>
              <div className="flex items-center gap-2">
                <button
                  type="button"
                  role="switch"
                  aria-checked={maintenanceMode}
                  aria-label="Maintenance mode"
                  onClick={handleToggleMaintenance}
                  className={`relative inline-flex h-6 w-11 shrink-0 items-center rounded-full transition-colors ${
                    maintenanceMode ? "bg-warn-500" : "bg-dark-600"
                  }`}
                >
                  <span className={`inline-block h-4 w-4 rounded-full bg-white transition-transform ${maintenanceMode ? "translate-x-6" : "translate-x-1"}`} />
                </button>
                <span className={maintenanceMode ? "text-warn-400 font-medium" : "text-dark-200"}>Maintenance mode</span>
                <span className="text-dark-400 hover:text-dark-200 cursor-pointer text-xs" title="Enables temporary 503 maintenance splash">ⓘ</span>
                <button aria-label="Maintenance mode settings"
                  onClick={() => {
                    setCliCmd("maintenance-mode status");
                    setShowWpCliModal(true);
                  }}
                  className="text-dark-400 hover:text-dark-200 transition-colors"
                  title="Maintenance mode settings"
                >
                  <svg className="w-3.5 h-3.5" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                    <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={1.8} d="M12 6V4m0 2a2 2 0 100 4m0-4a2 2 0 110 4m-6 8a2 2 0 100-4m0 4a2 2 0 110-4m0 4v2m0-6V4m6 6v10m6-2a2 2 0 100-4m0 4a2 2 0 110-4m0 4v2m0-6V4" />
                  </svg>
                </button>
              </div>
            </div>
          </div>
        </div>
      )}

      {/* Setup / Admin Credentials Modal */}
      <Modal
        isOpen={showSetupModal}
        onClose={() => setShowSetupModal(false)}
        size="md"
        title="WordPress Toolkit Access Setup"
        subtitle="Configure Administrator credentials and site title for automatic login and management."
        bodyClassName="p-6 space-y-3"
        footer={
          <>
            <button
              type="button"
              onClick={() => setShowSetupModal(false)}
              className="px-4 py-2 bg-dark-700 hover:bg-dark-600 text-dark-200 rounded text-xs transition-colors"
            >
              Close
            </button>
            <button
              type="button"
              onClick={handleSetupSave}
              className="px-4 py-2 bg-rust-500 hover:bg-rust-600 text-white rounded text-xs font-medium transition-colors"
            >
              Save Changes
            </button>
          </>
        }
      >
        <div>
          <label htmlFor="wp-setup-title" className="block text-xs font-medium text-dark-200 mb-1">Site Title</label>
          <input
            id="wp-setup-title"
            type="text"
            value={siteTitle}
            onChange={(e) => setSiteTitle(e.target.value)}
            className="w-full px-3 py-2 bg-dark-900 border border-dark-600 rounded text-sm text-dark-100 focus:border-rust-500 outline-none"
          />
        </div>
        <div>
          <label htmlFor="wp-setup-user" className="block text-xs font-medium text-dark-200 mb-1">Admin Username</label>
          <input
            id="wp-setup-user"
            type="text"
            value={setupUser}
            onChange={(e) => setSetupUser(e.target.value)}
            className="w-full px-3 py-2 bg-dark-900 border border-dark-600 rounded text-sm text-dark-100 focus:border-rust-500 outline-none"
          />
        </div>
        <div>
          <label htmlFor="wp-setup-email" className="block text-xs font-medium text-dark-200 mb-1">Admin Email</label>
          <input
            id="wp-setup-email"
            type="email"
            value={setupEmail}
            onChange={(e) => setSetupEmail(e.target.value)}
            placeholder="admin@example.com"
            className="w-full px-3 py-2 bg-dark-900 border border-dark-600 rounded text-sm text-dark-100 focus:border-rust-500 outline-none"
          />
        </div>
        <div>
          <div className="flex items-center justify-between mb-1">
            <label htmlFor="wp-setup-pass" className="block text-xs font-medium text-dark-200">New Password (optional)</label>
            <button
              type="button"
              onClick={() => setSetupPassword(generateStrongPassword(16))}
              className="text-[11px] text-accent-400 hover:underline"
            >
              Generate Strong Password
            </button>
          </div>
          <input
            id="wp-setup-pass"
            type="text"
            value={setupPassword}
            onChange={(e) => setSetupPassword(e.target.value)}
            placeholder="Leave empty to keep current password"
            className="w-full px-3 py-2 bg-dark-900 border border-dark-600 rounded text-sm text-dark-100 font-mono focus:border-rust-500 outline-none"
          />
        </div>
      </Modal>

      {/* WP-CLI Interactive Runner Modal */}
      <Modal
        isOpen={showWpCliModal}
        onClose={() => setShowWpCliModal(false)}
        size="3xl"
        title={
          <span className="flex items-center gap-2">
            <svg className="w-5 h-5 text-rust-400" fill="none" viewBox="0 0 24 24" stroke="currentColor" aria-hidden="true">
              <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M8 9l3 3-3 3m5 0h3M5 20h14a2 2 0 002-2V6a2 2 0 00-2-2H5a2 2 0 00-2 2v12a2 2 0 002 2z" />
            </svg>
            WP-CLI Terminal Console
          </span>
        }
        bodyClassName="p-6 space-y-4"
      >
            {/* Quick command pills */}
            <div className="flex items-center gap-1.5 flex-wrap text-xs">
              <span className="text-dark-400 text-[11px] font-mono mr-1">Quick:</span>
              {[
                "core version",
                "core check-update",
                "plugin list",
                "theme list",
                "cache flush",
                "transient delete --all",
                "option get siteurl",
                "user list",
                "core verify-checksums",
              ].map((cmd) => (
                <button
                  type="button"
                  key={cmd}
                  onClick={() => {
                    setCliCmd(cmd);
                    handleRunCli(cmd);
                  }}
                  disabled={cliRunning}
                  className="px-2 py-1 bg-dark-700/80 hover:bg-dark-700 text-dark-300 hover:text-dark-100 rounded font-mono text-[11px] transition-colors"
                >
                  {cmd}
                </button>
              ))}
              {cliHistory.length > 0 && (
                <button
                  type="button"
                  onClick={() => setCliHistory([])}
                  className="ml-auto text-xs text-dark-400 hover:text-dark-200 px-2 py-1 bg-dark-700 rounded"
                >
                  Clear Screen
                </button>
              )}
            </div>

            {/* Terminal Output Window */}
            <div className="flex-1 bg-dark-950 border border-dark-700 rounded-lg p-4 font-mono text-xs text-dark-100 overflow-y-auto space-y-3 min-h-[240px] max-h-[380px]">
              <div className="text-dark-400 border-b border-dark-800 pb-2">
                WordPress CLI Environment connected to {desktop ? "site root" : `/var/www/${domain}/public`}
                Type any WP-CLI command below (wp prefix is automatic).
              </div>
              {cliHistory.map((item, idx) => (
                <div key={idx} className="space-y-1">
                  <div className="flex items-center justify-between text-dark-400 text-[11px]">
                    <span className="text-accent-400 font-semibold">$ wp {item.cmd}</span>
                    <span>{item.time}</span>
                  </div>
                  <pre
                    className={`whitespace-pre-wrap rounded p-2 text-xs font-mono ${
                      item.success ? "text-dark-100 bg-dark-900/60" : "text-danger-400 bg-danger-500/10"
                    }`}
                  >
                    {item.output}
                  </pre>
                </div>
              ))}
              {cliRunning && (
                <div className="flex items-center gap-2 text-accent-400 py-1">
                  <svg className="w-4 h-4 animate-spin" fill="none" viewBox="0 0 24 24">
                    <circle className="opacity-25" cx="12" cy="12" r="10" stroke="currentColor" strokeWidth="4" />
                    <path className="opacity-75" fill="currentColor" d="M4 12a8 8 0 018-8v8H4z" />
                  </svg>
                  <span>Executing wp-cli...</span>
                </div>
              )}
            </div>

            {/* Input prompt */}
            <div className="flex gap-2">
              <span className="px-3 py-2 bg-dark-900 border border-dark-600 rounded-l text-xs font-mono text-dark-300 flex items-center">
                wp
              </span>
              <input
                aria-label="WP-CLI command"
                type="text"
                value={cliCmd}
                onChange={(e) => setCliCmd(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") handleRunCli();
                }}
                placeholder="plugin list, option get siteurl, cache flush..."
                className="flex-1 px-3 py-2 bg-dark-900 border border-dark-600 rounded-r text-xs font-mono text-dark-100 focus:border-rust-500 outline-none"
              />
              <button
                type="button"
                onClick={() => handleRunCli()}
                disabled={cliRunning || !cliCmd.trim()}
                className="px-5 py-2 bg-rust-500 hover:bg-rust-600 text-white rounded text-xs font-medium disabled:opacity-50 transition-colors"
              >
                {cliRunning ? "Running..." : "Run"}
              </button>
            </div>
      </Modal>

      {/* WordPress Integrity Check Modal */}
      <Modal
        isOpen={showIntegrityModal}
        onClose={() => setShowIntegrityModal(false)}
        preventClose={reinstallingCore}
        size="2xl"
        title={
          <span className="flex items-center gap-2">
            <svg className="w-5 h-5 text-rust-400" fill="none" viewBox="0 0 24 24" stroke="currentColor" aria-hidden="true">
              <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M9 12l2 2 4-4m5.618-4.016A11.955 11.955 0 0112 2.944a11.955 11.955 0 01-8.618 3.04A12.02 12.02 0 003 9c0 5.591 3.824 10.29 9 11.622 5.176-1.332 9-6.03 9-11.622 0-1.042-.133-2.052-.382-3.016z" />
            </svg>
            WordPress Core Integrity Check
          </span>
        }
        subtitle="Verifies official WordPress.org cryptographic checksums for every core file in this installation."
        bodyClassName="p-6 space-y-4"
        footer={
          <div className="w-full flex justify-between items-center gap-2">
            <button
              type="button"
              onClick={handleReinstallCore}
              disabled={reinstallingCore}
              className="px-3 py-1.5 bg-dark-700 hover:bg-dark-600 text-dark-200 hover:text-dark-50 rounded text-xs transition-colors flex items-center gap-1.5"
              title="Safely re-install pristine official WordPress core files"
            >
              {reinstallingCore ? "Re-installing..." : "⟳ Re-install Core"}
            </button>
            <div className="flex gap-2">
              <button
                type="button"
                onClick={handleCheckIntegrity}
                disabled={integrityLoading || reinstallingCore}
                className="px-4 py-2 bg-dark-700 hover:bg-dark-600 text-dark-100 rounded text-xs font-medium transition-colors"
              >
                Re-check
              </button>
              <button
                type="button"
                onClick={() => setShowIntegrityModal(false)}
                disabled={reinstallingCore}
                className="px-4 py-2 bg-rust-500 hover:bg-rust-600 text-white rounded text-xs font-medium transition-colors"
              >
                Close
              </button>
            </div>
          </div>
        }
      >
            {integrityLoading ? (
              <div className="py-8 text-center text-dark-300 space-y-2">
                <div className="w-8 h-8 border-2 border-rust-500 border-t-transparent rounded-full animate-spin mx-auto" />
                <p className="text-xs">Computing cryptographic checksums against official WordPress repository...</p>
              </div>
            ) : integrityResult ? (
              <div className="space-y-4">
                <div
                  className={`p-4 rounded-lg border text-sm flex items-center gap-3 ${
                    integrityResult.clean
                      ? "bg-rust-500/10 border-rust-500/30 text-rust-300"
                      : "bg-warn-500/10 border-warn-500/30 text-warn-300"
                  }`}
                >
                  <span className="text-xl">{integrityResult.clean ? "✓" : "⚠"}</span>
                  <div>
                    <div className="font-semibold">
                      {integrityResult.clean ? "Integrity Clean: All Core Files Verified" : "Checksum Differences Detected"}
                    </div>
                    <div className="text-xs text-dark-300 mt-0.5">{integrityResult.message}</div>
                  </div>
                </div>

                {!integrityResult.clean && (
                  <div className="p-4 bg-warn-500/10 border border-warn-500/30 rounded-lg space-y-3">
                    <div className="flex items-start gap-3">
                      <span className="text-xl text-warn-400">⚠</span>
                      <div className="space-y-1">
                        <div className="font-semibold text-warn-300">
                          Integrity Mismatch Detected — Suggested Action: Re-install WordPress Core
                        </div>
                        <p className="text-xs text-dark-200 leading-relaxed">
                          Core files do not match the official WordPress.org cryptographic release. You can safely re-install pristine official core files with a single click. This replaces corrupted or modified system files while keeping your uploads, plugins, themes, database, and configuration completely untouched.
                        </p>
                      </div>
                    </div>
                    <div className="flex justify-end pt-1">
                      <button
                        type="button"
                        onClick={handleReinstallCore}
                        disabled={reinstallingCore}
                        className="px-4 py-2 bg-rust-500 hover:bg-rust-600 disabled:opacity-50 text-white rounded text-xs font-semibold flex items-center gap-2 shadow transition-colors"
                      >
                        {reinstallingCore ? (
                          <>
                            <svg className="w-3.5 h-3.5 animate-spin" fill="none" viewBox="0 0 24 24">
                              <circle className="opacity-25" cx="12" cy="12" r="10" stroke="currentColor" strokeWidth="4" />
                              <path className="opacity-75" fill="currentColor" d="M4 12a8 8 0 018-8v8H4z" />
                            </svg>
                            Re-installing Official Core...
                          </>
                        ) : (
                          <>
                            <svg className="w-3.5 h-3.5" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                              <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M4 4v5h.582m15.356 2A8.001 8.001 0 004.582 9m0 0H9m11 11v-5h-.581m0 0a8.003 8.003 0 01-15.357-2m15.357 2H15" />
                            </svg>
                            Re-install WordPress Core Files
                          </>
                        )}
                      </button>
                    </div>
                  </div>
                )}

                {(integrityResult.issues || []).length > 0 ? (
                  <div className="max-h-60 overflow-auto border border-dark-700 rounded bg-dark-900 p-2">
                    <table className="w-full text-xs text-left">
                      <thead className="border-b border-dark-700 text-dark-400">
                        <tr>
                          <th className="p-2">File</th>
                          <th className="p-2">Status</th>
                          <th className="p-2">Details</th>
                        </tr>
                      </thead>
                      <tbody className="divide-y divide-dark-800 font-mono">
                        {(integrityResult.issues || []).map((issue, idx) => (
                          <tr key={idx}>
                            <td className="p-2 text-dark-100">{issue.file}</td>
                            <td className="p-2 text-warn-400">{issue.status}</td>
                            <td className="p-2 text-dark-300">{issue.message || "Checksum mismatch"}</td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  </div>
                ) : (
                  <div className="p-3 bg-dark-900 rounded text-xs text-dark-300 font-mono text-center">
                    All core files match the official release without any modifications.
                  </div>
                )}
              </div>
            ) : null}

            {reinstallInstallId && (
              <ProvisionLog
                sseUrl={`/api/services/install/${reinstallInstallId}/log`}
                title="Re-installing WordPress Core..."
                onComplete={(ok, errorDetail) => {
                  setReinstallInstallId(null);
                  setReinstallingCore(false);
                  if (ok === false) {
                    showGlobalNotification("error", errorDetail || "WordPress core re-install failed.");
                    return;
                  }
                  showGlobalNotification("success", "WordPress core files re-installed cleanly!");
                  handleCheckIntegrity();
                  loadData();
                }}
              />
            )}
      </Modal>

      {/* Mitigate Vulnerabilities Modal */}
      <Modal
        isOpen={showMitigateModal}
        onClose={() => setShowMitigateModal(false)}
        preventClose={mitigating}
        size="xl"
        title={
          <span className="flex items-center gap-2">
            <svg className="w-5 h-5 text-warn-400" fill="none" viewBox="0 0 24 24" stroke="currentColor" aria-hidden="true">
              <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M12 9v2m0 4h.01m-6.938 4h13.856c1.54 0 2.502-1.667 1.732-3L13.732 4c-.77-1.333-2.694-1.333-3.464 0L3.34 16c-.77 1.333.192 3 1.732 3z" />
            </svg>
            Vulnerability Mitigations & Hardening
          </span>
        }
        subtitle="Apply automated mitigation fixes, patch vulnerable plugins, restrict file execution in wp-content/uploads, and lockdown file modifications."
        bodyClassName="p-6 space-y-2 text-xs"
        footer={
          <>
            <button
              type="button"
              onClick={() => setShowMitigateModal(false)}
              disabled={mitigating}
              className="px-4 py-2 bg-dark-700 hover:bg-dark-600 text-dark-200 rounded text-xs transition-colors"
            >
              Cancel
            </button>
            <button
              type="button"
              onClick={handleMitigateVulns}
              disabled={mitigating}
              className="px-5 py-2 bg-rust-500 hover:bg-rust-600 text-white rounded text-xs font-medium disabled:opacity-50 transition-colors flex items-center gap-1.5"
            >
              {mitigating ? "Applying Mitigations..." : "Apply All Mitigations Now"}
            </button>
          </>
        }
      >
            <div className="p-3 bg-dark-900 border border-dark-700 rounded space-y-1.5">
              <div className="font-semibold text-dark-100">Included Mitigation Actions:</div>
              <div className="text-dark-300 flex items-center gap-2">
                <span className="text-rust-400">✓</span> Auto-update all vulnerable plugins to latest patched versions
              </div>
              <div className="text-dark-300 flex items-center gap-2">
                <span className="text-rust-400">✓</span> Block direct PHP execution inside /wp-content/uploads
              </div>
              <div className="text-dark-300 flex items-center gap-2">
                <span className="text-rust-400">✓</span> Restrict wp-config.php filesystem permissions to 640
              </div>
              <div className="text-dark-300 flex items-center gap-2">
                <span className="text-rust-400">✓</span> Lock down dashboard file editors (DISALLOW_FILE_EDIT)
              </div>
            </div>

            {mitigateResult && (
              <div className="p-3 bg-rust-500/10 border border-rust-500/30 rounded text-xs text-rust-300 space-y-1">
                <div className="font-semibold">{mitigateResult.message}</div>
                <ul className="list-disc pl-4 space-y-0.5 text-dark-200">
                  {mitigateResult.actions.map((act, i) => (
                    <li key={i}>{act}</li>
                  ))}
                </ul>
              </div>
            )}
      </Modal>

      {/* Copy Data Modal */}
      {!desktop && (
      <Modal
        isOpen={showCopyDataModal}
        onClose={() => setShowCopyDataModal(false)}
        preventClose={copying}
        size="md"
        title={
          <span className="flex items-center gap-2">
            <svg className="w-5 h-5 text-rust-400" fill="none" viewBox="0 0 24 24" stroke="currentColor" aria-hidden="true">
              <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M8 7h12m0 0l-4-4m4 4l-4 4m0 6H4m0 0l4 4m-4-4l4-4" />
            </svg>
            Copy WordPress Data
          </span>
        }
        subtitle={
          <>
            Copy files and database from <strong className="text-dark-100">{domain}</strong> to another destination site with automatic domain migration.
          </>
        }
        bodyClassName="p-6 space-y-3 text-xs"
        footer={
          <>
            <button
              type="button"
              onClick={() => setShowCopyDataModal(false)}
              disabled={copying}
              className="px-4 py-2 bg-dark-700 hover:bg-dark-600 text-dark-200 rounded text-xs transition-colors"
            >
              Cancel
            </button>
            <button
              type="button"
              onClick={handleCopyData}
              disabled={copying || !copyDstDomain || (!copyFiles && !copyDb)}
              className="px-5 py-2 bg-rust-500 hover:bg-rust-600 text-white rounded text-xs font-medium disabled:opacity-50 transition-colors"
            >
              {copying ? "Copying Data..." : "Start Copy"}
            </button>
          </>
        }
      >
            <div>
              <label htmlFor="wp-copy-dst" className="block font-medium text-dark-200 mb-1">Destination Site</label>
              <select
                id="wp-copy-dst"
                value={copyDstDomain}
                onChange={(e) => setCopyDstDomain(e.target.value)}
                className="w-full px-3 py-2 bg-dark-900 border border-dark-600 rounded text-sm text-dark-100 focus:border-rust-500 outline-none"
              >
                {allSites.map((s) => (
                  <option key={s.id} value={s.domain}>
                    {s.domain}
                  </option>
                ))}
                {allSites.length === 0 && <option value="">No other sites available</option>}
              </select>
            </div>

            <div className="p-3 bg-dark-900 border border-dark-700 rounded space-y-2">
              <label className="flex items-center gap-2 cursor-pointer text-dark-100">
                <input
                  type="checkbox"
                  checked={copyFiles}
                  onChange={(e) => setCopyFiles(e.target.checked)}
                  className="rounded border-dark-500 bg-dark-800 text-rust-500"
                />
                <span>Copy WordPress Files (themes, plugins, uploads)</span>
              </label>
              <label className="flex items-center gap-2 cursor-pointer text-dark-100">
                <input
                  type="checkbox"
                  checked={copyDb}
                  onChange={(e) => setCopyDb(e.target.checked)}
                  className="rounded border-dark-500 bg-dark-800 text-rust-500"
                />
                <span>Copy WordPress Database (with search-and-replace migration)</span>
              </label>
            </div>
      </Modal>
      )}

      {/* Password Protection Modal */}
      <Modal
        isOpen={showPassModal}
        onClose={() => setShowPassModal(false)}
        size="sm"
        title="Password Protection"
        subtitle="Restrict public access to this site with HTTP Basic Authentication (.htpasswd)."
        bodyClassName="p-6 space-y-3 text-xs"
        footer={
          <div className="w-full flex justify-between gap-2">
            {passProtect ? (
              <button
                type="button"
                onClick={async () => {
                  await handleToggleFeature("pass_protect", false);
                  setShowPassModal(false);
                }}
                className="px-3 py-1.5 bg-danger-500/20 text-danger-300 hover:bg-danger-500/30 rounded text-xs transition-colors"
              >
                Disable Protection
              </button>
            ) : <div />}
            <div className="flex gap-2">
              <button
                type="button"
                onClick={() => setShowPassModal(false)}
                className="px-3 py-1.5 bg-dark-700 text-dark-200 rounded text-xs transition-colors"
              >
                Cancel
              </button>
              <button
                type="button"
                onClick={async () => {
                  await handleToggleFeature("pass_protect", true, { user: passUser, pass: passPassword });
                  setShowPassModal(false);
                }}
                disabled={!passPassword}
                className="px-4 py-1.5 bg-rust-500 hover:bg-rust-600 text-white rounded text-xs font-medium disabled:opacity-50 transition-colors"
              >
                {passProtect ? "Update Password" : "Enable"}
              </button>
            </div>
          </div>
        }
      >
            <div>
              <label htmlFor="wp-pass-user" className="block text-dark-200 mb-1">Username</label>
              <input
                id="wp-pass-user"
                type="text"
                value={passUser}
                onChange={(e) => setPassUser(e.target.value)}
                className="w-full px-3 py-2 bg-dark-900 border border-dark-600 rounded text-dark-100 outline-none focus:border-rust-500"
              />
            </div>
            <div>
              <label htmlFor="wp-pass-password" className="block text-dark-200 mb-1">Password</label>
              <input
                id="wp-pass-password"
                type="password"
                value={passPassword}
                onChange={(e) => setPassPassword(e.target.value)}
                className="w-full px-3 py-2 bg-dark-900 border border-dark-600 rounded text-dark-100 outline-none focus:border-rust-500"
              />
            </div>
      </Modal>

      {/* WP Toolkit Server Integration Modal */}
      <Modal
        isOpen={showWpToolkitModal}
        onClose={() => setShowWpToolkitModal(false)}
        size="md"
        title={
          <span className="flex items-center gap-2">
            <svg className="w-5 h-5 text-accent-400" fill="none" viewBox="0 0 24 24" stroke="currentColor" aria-hidden="true">
              <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M13 16h-1v-4h-1m1-4h.01M21 12a9 9 0 11-18 0 9 9 0 0118 0z" />
            </svg>
            WP Toolkit Server Integration
          </span>
        }
        bodyClassName="p-6 space-y-3 text-xs text-dark-200 leading-relaxed"
        footer={
          <>
            <button
              type="button"
              onClick={() => {
                setShowWpToolkitModal(false);
                setShowWpCliModal(true);
              }}
              className="px-3.5 py-1.5 bg-dark-700 hover:bg-dark-600 text-dark-100 rounded text-xs font-medium transition-colors"
            >
              Open WP-CLI Terminal
            </button>
            <button
              type="button"
              onClick={() => setShowWpToolkitModal(false)}
              className="px-4 py-1.5 bg-rust-500 hover:bg-rust-600 text-white rounded text-xs font-medium transition-colors"
            >
              Close
            </button>
          </>
        }
      >
            <p>
              <strong className="text-dark-50">DockPanel WP Toolkit</strong> manages WordPress directly at the server level via native WP-CLI and Nginx integrations without requiring third-party plugins installed on your WordPress site.
            </p>
            <div className="p-3 bg-dark-900 border border-dark-700 rounded space-y-1.5">
              <div className="text-dark-100 font-semibold">Active Server-Side Capabilities:</div>
              <div className="flex items-center gap-2 text-dark-300">
                <span className="text-rust-400">✓</span> 1-Click WordPress Core Reinstallation & Checksum Verification
              </div>
              <div className="flex items-center gap-2 text-dark-300">
                <span className="text-rust-400">✓</span> HTTP Basic Authentication (.htpasswd) & Hotlink Defense
              </div>
              <div className="flex items-center gap-2 text-dark-300">
                <span className="text-rust-400">✓</span> FastCGI Nginx Microcaching & WP-Cron Crontab Offloading
              </div>
              <div className="flex items-center gap-2 text-dark-300">
                <span className="text-rust-400">✓</span> Interactive WP-CLI Terminal Console
              </div>
            </div>
            <p className="text-dark-400">
              Because all operations are performed outside the PHP runtime, your site remains faster, more secure, and completely unbloated.
            </p>
      </Modal>

      {/* Debugging Settings Modal */}
      <Modal
        isOpen={showDebugModal}
        onClose={() => setShowDebugModal(false)}
        size="sm"
        title="Debugging Settings"
        subtitle="Configure WordPress debugging directives in wp-config.php."
        bodyClassName="p-6 space-y-3 text-xs"
        footer={
          <>
            <button
              type="button"
              onClick={() => setShowDebugModal(false)}
              className="px-3 py-1.5 bg-dark-700 text-dark-200 rounded text-xs transition-colors"
            >
              Close
            </button>
            <button
              type="button"
              onClick={async () => {
                await handleToggleFeature("wp_debug", debugEnabledDraft, { debug_log: debugLog, debug_display: debugDisplay });
                setShowDebugModal(false);
              }}
              className="px-4 py-1.5 bg-rust-500 hover:bg-rust-600 text-white rounded text-xs font-medium transition-colors"
            >
              Save
            </button>
          </>
        }
      >
            <label className="flex items-center justify-between p-2 bg-dark-900 rounded border border-dark-700 cursor-pointer">
              <div>
                <div className="font-semibold text-dark-100">WP_DEBUG</div>
                <div className="text-[11px] text-dark-400">Enable or disable WordPress debug mode in wp-config.php</div>
              </div>
              <input
                type="checkbox"
                checked={debugEnabledDraft}
                onChange={(e) => setDebugEnabledDraft(e.target.checked)}
                className="rounded border-dark-500 bg-dark-800 text-rust-500"
              />
            </label>
            <label className="flex items-center justify-between p-2 bg-dark-900 rounded border border-dark-700 cursor-pointer">
              <div>
                <div className="font-semibold text-dark-100">WP_DEBUG_LOG</div>
                <div className="text-[11px] text-dark-400">Save notices & errors to /wp-content/debug.log</div>
              </div>
              <input
                type="checkbox"
                checked={debugLog}
                onChange={(e) => setDebugLog(e.target.checked)}
                className="rounded border-dark-500 bg-dark-800 text-rust-500"
              />
            </label>
            <label className="flex items-center justify-between p-2 bg-dark-900 rounded border border-dark-700 cursor-pointer">
              <div>
                <div className="font-semibold text-dark-100">WP_DEBUG_DISPLAY</div>
                <div className="text-[11px] text-dark-400">Display errors on webpage directly (disable in prod)</div>
              </div>
              <input
                type="checkbox"
                checked={debugDisplay}
                onChange={(e) => setDebugDisplay(e.target.checked)}
                className="rounded border-dark-500 bg-dark-800 text-rust-500"
              />
            </label>
      </Modal>

      {/* Caching Modal */}
      <Modal
        isOpen={showCacheModal}
        onClose={() => setShowCacheModal(false)}
        preventClose={cacheClearing}
        size="sm"
        title="Nginx & WordPress Caching"
        subtitle="FastCGI caching and object cache management for maximum performance."
        bodyClassName="p-6 space-y-3 text-xs"
        footer={
          <button
            type="button"
            onClick={() => setShowCacheModal(false)}
            className="px-4 py-1.5 bg-dark-700 text-dark-200 rounded text-xs transition-colors"
          >
            Close
          </button>
        }
      >
        <div className="p-3 bg-dark-900 rounded border border-dark-700">
          <div className="font-semibold text-dark-100 mb-1">Status: {nginxCache ? "Active" : "Disabled"}</div>
          <div className="text-dark-400">Page caching accelerates HTML delivery directly from Nginx RAM cache.</div>
        </div>
        <button
          type="button"
          onClick={handlePurgeCache}
          disabled={cacheClearing}
          className="w-full py-2 bg-rust-500 hover:bg-rust-600 text-white rounded text-xs font-medium disabled:opacity-50 transition-colors flex items-center justify-center gap-2"
        >
          {cacheClearing ? "Purging..." : "Purge All Caches Now"}
        </button>
      </Modal>

      {/* Autoupdate Settings Modal */}
      {!desktop && (
        <Modal
          isOpen={showAutoupdateModal}
          onClose={() => setShowAutoupdateModal(false)}
          preventClose={savingAutoupdate}
          size="sm"
          title="Autoupdate Settings"
          subtitle="Set automated security update policies for WordPress Core, Plugins, and Themes."
          bodyClassName="p-6 space-y-3 text-xs"
          footer={
            <>
              <button
                type="button"
                onClick={() => setShowAutoupdateModal(false)}
                disabled={savingAutoupdate}
                className="px-3 py-1.5 bg-dark-700 text-dark-200 rounded text-xs transition-colors disabled:opacity-50"
              >
                Cancel
              </button>
              <button
                type="button"
                disabled={loadingAutoupdate || savingAutoupdate}
                onClick={async () => {
                  setSavingAutoupdate(true);
                  try {
                    const saved = await api.post<{
                      core: "disabled" | "minor" | "all";
                      plugins: boolean;
                      themes: boolean;
                      enabled: boolean;
                    }>(`/sites/${id}/wordpress/autoupdate-settings`, {
                      core: autoUpdateCore,
                      plugins: modalAutoUpdatePlugins,
                      themes: modalAutoUpdateThemes,
                    });
                    setAutoUpdateCore(saved.core);
                    setModalAutoUpdatePlugins(saved.plugins);
                    setModalAutoUpdateThemes(saved.themes);
                    setInfo((prev) => (prev ? { ...prev, auto_update: saved.enabled } : prev));
                    showGlobalNotification("success", "Autoupdate settings saved");
                    setShowAutoupdateModal(false);
                  } catch (e) {
                    showGlobalNotification("error", e instanceof Error ? e.message : "Failed to save autoupdate settings");
                  } finally {
                    setSavingAutoupdate(false);
                  }
                }}
                className="px-4 py-1.5 bg-rust-500 hover:bg-rust-600 text-white rounded text-xs font-medium transition-colors disabled:opacity-50"
              >
                {savingAutoupdate ? "Saving..." : "Save"}
              </button>
            </>
          }
        >
          <div>
            <label htmlFor="wp-autoupdate-core" className="block text-dark-200 mb-1 font-medium">Core Updates</label>
            <select
              id="wp-autoupdate-core"
              value={autoUpdateCore}
              disabled={loadingAutoupdate || savingAutoupdate}
              onChange={(e) => setAutoUpdateCore(e.target.value as "minor" | "all" | "disabled")}
              className="w-full px-3 py-2 bg-dark-900 border border-dark-600 rounded text-dark-100 outline-none disabled:opacity-50"
            >
              <option value="minor">Minor updates only (Recommended)</option>
              <option value="all">Major & minor updates</option>
              <option value="disabled">Disable automatic core updates</option>
            </select>
          </div>
          <div className="p-3 bg-dark-900 rounded border border-dark-700 space-y-2">
            <label className="flex items-center justify-between cursor-pointer">
              <span className="text-dark-100">Plugins Autoupdate</span>
              <input
                type="checkbox"
                checked={modalAutoUpdatePlugins}
                disabled={loadingAutoupdate || savingAutoupdate}
                onChange={(e) => setModalAutoUpdatePlugins(e.target.checked)}
                className="rounded border-dark-500 bg-dark-800 text-rust-500"
              />
            </label>
            <label className="flex items-center justify-between cursor-pointer">
              <span className="text-dark-100">Themes Autoupdate</span>
              <input
                type="checkbox"
                checked={modalAutoUpdateThemes}
                disabled={loadingAutoupdate || savingAutoupdate}
                onChange={(e) => setModalAutoUpdateThemes(e.target.checked)}
                className="rounded border-dark-500 bg-dark-800 text-rust-500"
              />
            </label>
          </div>
        </Modal>
      )}

      {desktop && site && showCloneModal && (
        <CloneSiteModal
          isOpen={showCloneModal}
          onClose={() => setShowCloneModal(false)}
          siteId={id!}
          domain={domain}
          onCloned={(res: CloneSiteResponse) => {
            const sum = res.clone_summary;
            const msg = sum
              ? `Site cloned to ${res.domain}${sum.target_db ? ` with isolated DB "${sum.target_db}"` : ""} (${sum.files_copied} files).`
              : `Site cloned to ${res.domain}`;
            showGlobalNotification("success", msg);
          }}
        />
      )}

      {/* Hotlink Protection Modal */}
      <Modal
        isOpen={showHotlinkModal}
        onClose={() => setShowHotlinkModal(false)}
        size="sm"
        title="Hotlink Protection"
        subtitle="Prevents other websites from embedding your images, saving server bandwidth and preventing content scraping."
        bodyClassName="p-6"
        footer={
          <>
            <button
              type="button"
              onClick={() => setShowHotlinkModal(false)}
              className="px-3 py-1.5 bg-dark-700 text-dark-200 rounded text-xs transition-colors"
            >
              Close
            </button>
            <button
              type="button"
              onClick={() => {
                handleToggleFeature("hotlink_protection", !hotlinkProtect);
                setShowHotlinkModal(false);
              }}
              className="px-4 py-1.5 bg-rust-500 hover:bg-rust-600 text-white rounded text-xs font-medium transition-colors"
            >
              {hotlinkProtect ? "Disable Hotlink Protection" : "Enable Hotlink Protection"}
            </button>
          </>
        }
      >
        <div className="p-3 bg-dark-900 rounded border border-dark-700 text-xs text-dark-200">
          <div>Protected Extensions: .jpg, .jpeg, .png, .gif, .webp, .svg</div>
          <div className="mt-1 text-dark-400">Allowed Referrers: {domain}, google.com, bing.com</div>
        </div>
      </Modal>

      {/* Install Plugin Modal */}
      <Modal
        isOpen={showInstallPluginModal}
        onClose={() => setShowInstallPluginModal(false)}
        preventClose={installingItem}
        size="lg"
        title="Install WordPress Plugin"
        subtitle="Search the WordPress.org Plugin Directory or enter a plugin slug directly."
        bodyClassName="p-6 space-y-4"
        footer={
          <>
            <button
              type="button"
              onClick={() => setShowInstallPluginModal(false)}
              disabled={installingItem}
              className="px-4 py-2 bg-dark-700 text-dark-200 rounded text-xs transition-colors"
            >
              Cancel
            </button>
            <button
              type="button"
              onClick={() => handleInstallCustomPlugin()}
              disabled={installingItem || !newPluginSlug.trim()}
              className="px-5 py-2 bg-rust-500 hover:bg-rust-600 text-white rounded text-xs font-medium disabled:opacity-50 transition-colors"
            >
              {installingItem ? "Installing..." : "Install & Activate"}
            </button>
          </>
        }
      >
        <div className="flex gap-2">
          <input
            aria-label="Search WordPress.org plugins"
            type="text"
            value={wpOrgQuery}
            onChange={(e) => setWpOrgQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") searchWpOrg("plugin", wpOrgQuery);
            }}
            placeholder="Search WordPress.org plugins (e.g. seo, cache, forms)..."
            className="flex-1 px-3 py-2 bg-dark-900 border border-dark-600 rounded text-xs text-dark-100 outline-none focus:border-rust-500"
          />
          <button
            type="button"
            onClick={() => searchWpOrg("plugin", wpOrgQuery)}
            disabled={wpOrgSearching}
            className="px-3 py-2 bg-dark-700 hover:bg-dark-600 text-dark-100 rounded text-xs font-medium disabled:opacity-50"
          >
            {wpOrgSearching ? "Searching..." : "Search"}
          </button>
        </div>
        {wpOrgResults.length > 0 && (
          <div className="max-h-52 overflow-y-auto divide-y divide-dark-700 border border-dark-700 rounded bg-dark-900/60">
            {wpOrgResults.map((item) => (
              <div key={item.slug} className="p-2.5 flex items-center justify-between gap-2">
                <div className="min-w-0">
                  <div className="text-xs font-medium text-dark-100 truncate">
                    {item.name} <span className="font-mono text-dark-400">v{item.version}</span>
                  </div>
                  <div className="text-[11px] text-dark-400 truncate">{item.short_description || item.slug}</div>
                </div>
                <button
                  type="button"
                  disabled={installingItem}
                  onClick={() => handleInstallCustomPlugin(item.slug)}
                  className="shrink-0 px-2.5 py-1 bg-rust-500 hover:bg-rust-600 text-white rounded text-xs font-medium disabled:opacity-50"
                >
                  Install
                </button>
              </div>
            ))}
          </div>
        )}
        <div>
          <label htmlFor="wp-plugin-slug" className="block text-xs font-medium text-dark-200 mb-1">Or Install by Plugin Slug</label>
          <input
            id="wp-plugin-slug"
            type="text"
            value={newPluginSlug}
            onChange={(e) => setNewPluginSlug(e.target.value)}
            placeholder="e.g. classic-editor, contact-form-7, woocommerce"
            className="w-full px-3 py-2 bg-dark-900 border border-dark-600 rounded text-sm text-dark-100 font-mono outline-none focus:border-rust-500"
          />
        </div>
        <div className="space-y-1.5">
          <div className="text-[11px] text-dark-400 font-mono">Popular suggestions:</div>
          <div className="flex flex-wrap gap-1.5">
            {["classic-editor", "contact-form-7", "woocommerce", "elementor", "wordpress-seo", "wordfence"].map((s) => (
              <button
                key={s}
                type="button"
                onClick={() => setNewPluginSlug(s)}
                className="px-2 py-0.5 bg-dark-700 hover:bg-dark-600 text-dark-200 rounded text-[11px] font-mono transition-colors"
              >
                {s}
              </button>
            ))}
          </div>
        </div>
      </Modal>

      {/* Install Theme Modal */}
      <Modal
        isOpen={showInstallThemeModal}
        onClose={() => setShowInstallThemeModal(false)}
        preventClose={installingItem}
        size="lg"
        title="Install WordPress Theme"
        subtitle="Search the WordPress.org Theme Directory or enter a theme slug directly."
        bodyClassName="p-6 space-y-4"
        footer={
          <>
            <button
              type="button"
              onClick={() => setShowInstallThemeModal(false)}
              disabled={installingItem}
              className="px-4 py-2 bg-dark-700 text-dark-200 rounded text-xs transition-colors"
            >
              Cancel
            </button>
            <button
              type="button"
              onClick={() => handleInstallCustomTheme()}
              disabled={installingItem || !newThemeSlug.trim()}
              className="px-5 py-2 bg-rust-500 hover:bg-rust-600 text-white rounded text-xs font-medium disabled:opacity-50 transition-colors"
            >
              {installingItem ? "Installing..." : "Install Theme"}
            </button>
          </>
        }
      >
        <div className="flex gap-2">
          <input
            aria-label="Search WordPress.org themes"
            type="text"
            value={wpOrgQuery}
            onChange={(e) => setWpOrgQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") searchWpOrg("theme", wpOrgQuery);
            }}
            placeholder="Search WordPress.org themes (e.g. astra, starter, blog)..."
            className="flex-1 px-3 py-2 bg-dark-900 border border-dark-600 rounded text-xs text-dark-100 outline-none focus:border-rust-500"
          />
          <button
            type="button"
            onClick={() => searchWpOrg("theme", wpOrgQuery)}
            disabled={wpOrgSearching}
            className="px-3 py-2 bg-dark-700 hover:bg-dark-600 text-dark-100 rounded text-xs font-medium disabled:opacity-50"
          >
            {wpOrgSearching ? "Searching..." : "Search"}
          </button>
        </div>
        {wpOrgResults.length > 0 && (
          <div className="max-h-52 overflow-y-auto divide-y divide-dark-700 border border-dark-700 rounded bg-dark-900/60">
            {wpOrgResults.map((item) => (
              <div key={item.slug} className="p-2.5 flex items-center justify-between gap-2">
                <div className="min-w-0">
                  <div className="text-xs font-medium text-dark-100 truncate">
                    {item.name} <span className="font-mono text-dark-400">v{item.version}</span>
                  </div>
                  <div className="text-[11px] text-dark-400 truncate">{item.short_description || item.slug}</div>
                </div>
                <button
                  type="button"
                  disabled={installingItem}
                  onClick={() => handleInstallCustomTheme(item.slug)}
                  className="shrink-0 px-2.5 py-1 bg-rust-500 hover:bg-rust-600 text-white rounded text-xs font-medium disabled:opacity-50"
                >
                  Install
                </button>
              </div>
            ))}
          </div>
        )}
        <div>
          <label htmlFor="wp-theme-slug" className="block text-xs font-medium text-dark-200 mb-1">Or Install by Theme Slug</label>
          <input
            id="wp-theme-slug"
            type="text"
            value={newThemeSlug}
            onChange={(e) => setNewThemeSlug(e.target.value)}
            placeholder="e.g. astra, generatepress, twentytwentyfour"
            className="w-full px-3 py-2 bg-dark-900 border border-dark-600 rounded text-sm text-dark-100 font-mono outline-none focus:border-rust-500"
          />
        </div>
        <div className="space-y-1.5">
          <div className="text-[11px] text-dark-400 font-mono">Popular suggestions:</div>
          <div className="flex flex-wrap gap-1.5">
            {["astra", "generatepress", "twentytwentyfour", "oceanwp", "neve", "hello-elementor"].map((s) => (
              <button
                key={s}
                type="button"
                onClick={() => setNewThemeSlug(s)}
                className="px-2 py-0.5 bg-dark-700 hover:bg-dark-600 text-dark-200 rounded text-[11px] font-mono transition-colors"
              >
                {s}
              </button>
            ))}
          </div>
        </div>
      </Modal>

      {/* Version Rollback Modal */}
      <Modal
        isOpen={Boolean(rollbackTarget)}
        onClose={() => setRollbackTarget(null)}
        preventClose={rollbackApplying}
        size="md"
        title={
          rollbackTarget
            ? `Rollback ${rollbackTarget.kind === "plugin" ? "Plugin" : "Theme"} Version`
            : "Rollback Version"
        }
        bodyClassName="p-6 space-y-4"
        footer={
          <>
            <button
              type="button"
              onClick={() => setRollbackTarget(null)}
              disabled={rollbackApplying}
              className="px-4 py-2 bg-dark-700 text-dark-200 rounded text-xs"
            >
              Cancel
            </button>
            <button
              type="button"
              onClick={handleApplyRollback}
              disabled={rollbackApplying || !rollbackSelected || rollbackVersions.length === 0}
              className="px-4 py-2 bg-rust-500 hover:bg-rust-600 text-white rounded text-xs font-medium disabled:opacity-50"
            >
              {rollbackApplying ? "Rolling back..." : `Install v${rollbackSelected || "..."}`}
            </button>
          </>
        }
      >
        {rollbackTarget && (
          <>
            <div className="text-xs text-dark-300 space-y-1">
              <div>
                Target: <span className="font-mono text-dark-100">{rollbackTarget.title}</span> ({rollbackTarget.slug})
              </div>
              <div>
                Currently installed: <span className="font-mono text-dark-100">v{rollbackTarget.currentVersion}</span>
              </div>
            </div>
            {rollbackLoading ? (
              <div className="py-4 text-center text-xs text-dark-400">
                Fetching release versions from WordPress.org...
              </div>
            ) : rollbackVersions.length === 0 ? (
              <div className="py-4 text-center text-xs text-warn-400">
                No WordPress.org release history found for this slug (custom/premium package).
              </div>
            ) : (
              <div>
                <label htmlFor="wp-rollback-version" className="block text-xs font-medium text-dark-200 mb-1">Select Target Version</label>
                <select
                  id="wp-rollback-version"
                  value={rollbackSelected}
                  onChange={(e) => setRollbackSelected(e.target.value)}
                  className="w-full px-3 py-2 bg-dark-900 border border-dark-600 rounded text-sm text-dark-100 font-mono outline-none focus:border-rust-500"
                >
                  {rollbackVersions.map((ver) => (
                    <option key={ver} value={ver}>
                      v{ver}{ver === rollbackTarget.currentVersion ? " (installed)" : ""}
                    </option>
                  ))}
                </select>
              </div>
            )}
          </>
        )}
      </Modal>

      {/* Change Database User Password Modal */}
      <Modal
        isOpen={showDbUserModal}
        onClose={() => setShowDbUserModal(false)}
        preventClose={changingDbPass}
        size="md"
        title="Database User Settings"
        bodyClassName="p-6 space-y-4"
        footer={
          <div className="w-full flex justify-between items-center gap-2">
            <Link
              to={dbInfo?.db_id ? `/databases?dbId=${encodeURIComponent(dbInfo.db_id)}&search=${encodeURIComponent(dbInfo.db_name || "")}&autoOpen=true` : `/databases?search=${encodeURIComponent(dbInfo?.db_name || "")}&autoOpen=true`}
              className="text-xs text-accent-400 hover:underline flex items-center gap-1"
            >
              Manage in Database Manager →
            </Link>
            <div className="flex gap-2">
              <button
                type="button"
                onClick={() => setShowDbUserModal(false)}
                disabled={changingDbPass}
                className="px-3 py-1.5 bg-dark-700 text-dark-200 rounded text-xs transition-colors"
              >
                Cancel
              </button>
              <button
                type="button"
                onClick={handleChangeDbPassword}
                disabled={changingDbPass || !newDbPassword}
                className="px-4 py-1.5 bg-rust-500 hover:bg-rust-600 text-white rounded text-xs font-medium disabled:opacity-50 transition-colors"
              >
                {changingDbPass ? "Updating..." : "Update Password"}
              </button>
            </div>
          </div>
        }
      >
        <div className="text-xs text-dark-300 space-y-2">
          <div className="flex justify-between py-1 border-b border-dark-700">
            <span>Database User:</span>
            <span className="font-mono text-dark-100">{dbInfo?.db_user || "wp_user"}</span>
          </div>
          <div className="flex justify-between py-1 border-b border-dark-700">
            <span>Database Name:</span>
            <span className="font-mono text-dark-100">{dbInfo?.db_name || "wp_db"}</span>
          </div>
        </div>
        <div>
          <label htmlFor="wp-db-new-pass" className="block text-xs font-medium text-dark-200 mb-1">
            New Database Password <span className="text-dark-400 font-normal">(min 12 chars: letters, digits, - or _)</span>
          </label>
          <input
            id="wp-db-new-pass"
            type="password"
            value={newDbPassword}
            onChange={(e) => setNewDbPassword(e.target.value)}
            placeholder="At least 12 characters"
            className="w-full px-3 py-2 bg-dark-900 border border-dark-600 rounded text-sm text-dark-100 font-mono outline-none focus:border-rust-500"
          />
        </div>
      </Modal>

      {/* Install Plugin Updates Selection Modal */}
      <Modal
        isOpen={showPluginUpdatesModal}
        onClose={() => !batchUpdating && setShowPluginUpdatesModal(false)}
        preventClose={batchUpdating}
        size="xl"
        title={
          <span className="flex items-center gap-2">
            <svg className="w-5 h-5 text-warn-400" fill="none" viewBox="0 0 24 24" stroke="currentColor" aria-hidden="true">
              <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M4 4v5h.582m15.356 2A8.001 8.001 0 004.582 9m0 0H9m11 11v-5h-.581m0 0a8.003 8.003 0 01-15.357-2m15.357 2H15" />
            </svg>
            Install Plugin Updates
          </span>
        }
        subtitle="Select which plugins to update. All plugins requiring updates or security patches are selected by default."
        bodyClassName="p-6 space-y-4"
        footer={
          <>
            <button
              type="button"
              onClick={() => setShowPluginUpdatesModal(false)}
              disabled={batchUpdating}
              className="px-4 py-2 bg-dark-700 hover:bg-dark-600 text-dark-200 rounded text-xs transition-colors disabled:opacity-40"
            >
              Cancel
            </button>
            <button
              type="button"
              onClick={handleRunBatchPluginUpdates}
              disabled={batchUpdating || selectedPluginUpdates.size === 0}
              className="px-5 py-2 bg-rust-500 hover:bg-rust-600 text-white rounded text-xs font-medium disabled:opacity-50 transition-colors flex items-center gap-2"
            >
              {batchUpdating ? (
                <>
                  <span className="w-3.5 h-3.5 border-2 border-white/30 border-t-white rounded-full animate-spin" />
                  Updating Selected...
                </>
              ) : (
                `Update Selected (${selectedPluginUpdates.size})`
              )}
            </button>
          </>
        }
      >
            {batchUpdating && (
              <div className="p-3 bg-dark-900 border border-dark-700 rounded-lg space-y-2">
                <div className="flex items-center justify-between text-xs text-dark-200">
                  <span className="flex items-center gap-2 font-medium">
                    <span className="w-3.5 h-3.5 border-2 border-rust-500/30 border-t-rust-500 rounded-full animate-spin" />
                    Updating ({batchProgress.current} of {batchProgress.total}): {batchProgress.item}
                  </span>
                  <span className="font-mono text-dark-400">
                    {Math.round((batchProgress.current / (batchProgress.total || 1)) * 100)}%
                  </span>
                </div>
                <div className="w-full bg-dark-800 h-1.5 rounded-full overflow-hidden">
                  <div
                    className="bg-rust-500 h-full transition-all duration-300 rounded-full"
                    style={{ width: `${Math.round((batchProgress.current / (batchProgress.total || 1)) * 100)}%` }}
                  />
                </div>
              </div>
            )}

            {/* Plugin candidate list */}
            {(() => {
              const updatable = plugins.filter(
                (p) => p.update_available || isPluginVulnerable(p)
              );
              const displayList = updatable.length > 0 ? updatable : plugins;
              const allChecked = displayList.length > 0 && displayList.every((p) => selectedPluginUpdates.has(p.name));
              return (
                <div className="space-y-3">
                  <div className="flex items-center justify-between text-xs text-dark-300 px-1">
                    <label className="flex items-center gap-2 cursor-pointer font-medium select-none">
                      <input
                        type="checkbox"
                        checked={allChecked}
                        disabled={batchUpdating}
                        onChange={(e) => {
                          if (e.target.checked) setSelectedPluginUpdates(new Set(displayList.map((p) => p.name)));
                          else setSelectedPluginUpdates(new Set());
                        }}
                        className="rounded border-dark-500 bg-dark-800 text-rust-500"
                      />
                      <span>Select All ({selectedPluginUpdates.size} of {displayList.length})</span>
                    </label>
                    <span className="text-dark-400 text-[11px]">
                      {displayList.filter(isPluginVulnerable).length} vulnerable
                    </span>
                  </div>

                  <div className="max-h-60 overflow-y-auto space-y-1.5 border border-dark-700 rounded-lg p-2 bg-dark-900/60 divide-y divide-dark-800">
                    {displayList.map((p) => {
                      const isChecked = selectedPluginUpdates.has(p.name);
                      const isVuln = isPluginVulnerable(p);
                      return (
                        <label
                          key={p.name}
                          className={`flex items-center justify-between p-2 rounded cursor-pointer transition-colors ${
                            isChecked ? "bg-dark-800/80" : "hover:bg-dark-800/40"
                          }`}
                        >
                          <div className="flex items-center gap-3">
                            <input
                              type="checkbox"
                              checked={isChecked}
                              disabled={batchUpdating}
                              onChange={(e) => {
                                const next = new Set(selectedPluginUpdates);
                                if (e.target.checked) next.add(p.name);
                                else next.delete(p.name);
                                setSelectedPluginUpdates(next);
                              }}
                              className="rounded border-dark-500 bg-dark-800 text-rust-500"
                            />
                            <div>
                              <div className="text-xs font-medium text-dark-100 flex items-center gap-2">
                                <span>{p.title || p.name}</span>
                                {isVuln && (
                                  <span className="inline-flex items-center gap-1 text-[10px] px-1.5 py-0.5 rounded bg-danger-500/15 text-danger-400 font-medium">
                                    <span className="w-1.5 h-1.5 rounded-full bg-danger-500" />
                                    Vulnerable
                                  </span>
                                )}
                              </div>
                              <div className="text-[11px] text-dark-400 font-mono">
                                slug: {p.name}
                              </div>
                            </div>
                          </div>
                          <div className="text-right text-xs">
                            <span className="font-mono text-dark-300">v{p.version}</span>
                            {(p as any).update_version && (
                              <span className="text-accent-400 font-mono ml-1.5">→ v{(p as any).update_version}</span>
                            )}
                          </div>
                        </label>
                      );
                    })}
                  </div>
                </div>
              );
            })()}
      </Modal>

      {/* Install Theme Updates Selection Modal */}
      <Modal
        isOpen={showThemeUpdatesModal}
        onClose={() => !batchUpdating && setShowThemeUpdatesModal(false)}
        preventClose={batchUpdating}
        size="xl"
        title={
          <span className="flex items-center gap-2">
            <svg className="w-5 h-5 text-warn-400" fill="none" viewBox="0 0 24 24" stroke="currentColor" aria-hidden="true">
              <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M4 4v5h.582m15.356 2A8.001 8.001 0 004.582 9m0 0H9m11 11v-5h-.581m0 0a8.003 8.003 0 01-15.357-2m15.357 2H15" />
            </svg>
            Install Theme Updates
          </span>
        }
        subtitle="Select which themes to update. All themes requiring updates or security patches are selected by default."
        bodyClassName="p-6 space-y-4"
        footer={
          <>
            <button
              type="button"
              onClick={() => setShowThemeUpdatesModal(false)}
              disabled={batchUpdating}
              className="px-4 py-2 bg-dark-700 hover:bg-dark-600 text-dark-200 rounded text-xs transition-colors disabled:opacity-40"
            >
              Cancel
            </button>
            <button
              type="button"
              onClick={handleRunBatchThemeUpdates}
              disabled={batchUpdating || selectedThemeUpdates.size === 0}
              className="px-5 py-2 bg-rust-500 hover:bg-rust-600 text-white rounded text-xs font-medium disabled:opacity-50 transition-colors flex items-center gap-2"
            >
              {batchUpdating ? (
                <>
                  <span className="w-3.5 h-3.5 border-2 border-white/30 border-t-white rounded-full animate-spin" />
                  Updating Selected...
                </>
              ) : (
                `Update Selected (${selectedThemeUpdates.size})`
              )}
            </button>
          </>
        }
      >
            {batchUpdating && (
              <div className="p-3 bg-dark-900 border border-dark-700 rounded-lg space-y-2">
                <div className="flex items-center justify-between text-xs text-dark-200">
                  <span className="flex items-center gap-2 font-medium">
                    <span className="w-3.5 h-3.5 border-2 border-rust-500/30 border-t-rust-500 rounded-full animate-spin" />
                    Updating ({batchProgress.current} of {batchProgress.total}): {batchProgress.item}
                  </span>
                  <span className="font-mono text-dark-400">
                    {Math.round((batchProgress.current / (batchProgress.total || 1)) * 100)}%
                  </span>
                </div>
                <div className="w-full bg-dark-800 h-1.5 rounded-full overflow-hidden">
                  <div
                    className="bg-rust-500 h-full transition-all duration-300 rounded-full"
                    style={{ width: `${Math.round((batchProgress.current / (batchProgress.total || 1)) * 100)}%` }}
                  />
                </div>
              </div>
            )}

            {/* Theme candidate list */}
            {(() => {
              const updatable = themes.filter(
                (t) => t.update_available || t.vulnerable
              );
              const displayList = updatable.length > 0 ? updatable : themes;
              const allChecked = displayList.length > 0 && displayList.every((t) => selectedThemeUpdates.has(t.name));
              return (
                <div className="space-y-3">
                  <div className="flex items-center justify-between text-xs text-dark-300 px-1">
                    <label className="flex items-center gap-2 cursor-pointer font-medium select-none">
                      <input
                        type="checkbox"
                        checked={allChecked}
                        disabled={batchUpdating}
                        onChange={(e) => {
                          if (e.target.checked) setSelectedThemeUpdates(new Set(displayList.map((t) => t.name)));
                          else setSelectedThemeUpdates(new Set());
                        }}
                        className="rounded border-dark-500 bg-dark-800 text-rust-500"
                      />
                      <span>Select All ({selectedThemeUpdates.size} of {displayList.length})</span>
                    </label>
                    <span className="text-dark-400 text-[11px]">
                      {displayList.filter((t) => t.vulnerable).length} vulnerable
                    </span>
                  </div>

                  <div className="max-h-60 overflow-y-auto space-y-1.5 border border-dark-700 rounded-lg p-2 bg-dark-900/60 divide-y divide-dark-800">
                    {displayList.map((t) => {
                      const isChecked = selectedThemeUpdates.has(t.name);
                      const isVuln = Boolean(t.vulnerable);
                      return (
                        <label
                          key={t.name}
                          className={`flex items-center justify-between p-2 rounded cursor-pointer transition-colors ${
                            isChecked ? "bg-dark-800/80" : "hover:bg-dark-800/40"
                          }`}
                        >
                          <div className="flex items-center gap-3">
                            <input
                              type="checkbox"
                              checked={isChecked}
                              disabled={batchUpdating}
                              onChange={(e) => {
                                const next = new Set(selectedThemeUpdates);
                                if (e.target.checked) next.add(t.name);
                                else next.delete(t.name);
                                setSelectedThemeUpdates(next);
                              }}
                              className="rounded border-dark-500 bg-dark-800 text-rust-500"
                            />
                            <div>
                              <div className="text-xs font-medium text-dark-100 flex items-center gap-2">
                                <span>{t.title || t.name}</span>
                                {isVuln && (
                                  <span className="inline-flex items-center gap-1 text-[10px] px-1.5 py-0.5 rounded bg-warn-500/15 text-warn-400 font-medium">
                                    Vulnerable
                                  </span>
                                )}
                              </div>
                              <div className="text-[11px] text-dark-400 font-mono">
                                slug: {t.name}
                              </div>
                            </div>
                          </div>
                          <div className="text-right text-xs">
                            <span className="font-mono text-dark-300">v{t.version}</span>
                            {(t as any).update_version && (
                              <span className="text-accent-400 font-mono ml-1.5">→ v{(t as any).update_version}</span>
                            )}
                          </div>
                        </label>
                      );
                    })}
                  </div>
                </div>
              );
            })()}
      </Modal>
    </div>
  );
}

export default function WordPress() {
  return <WordPressPanel />;
}

import { useState, useEffect, useRef, lazy, Suspense } from "react";
import { useActionFeedback } from "../hooks/useActionFeedback";
import { Link, useSearchParams } from "react-router-dom";
import { useAuth } from "../context/AuthContext";
import { api } from "../api";
import ProvisionLog from "../components/ProvisionLog";
import PhpVersionPicker from "../components/PhpVersionPicker";
import AgentExposureCard from "../components/AgentExposureCard";
import DesktopStorageCard from "../components/DesktopStorageCard";
import DesktopRedisCard from "../components/DesktopRedisCard";
import DesktopS3BackupCard from "../components/DesktopS3BackupCard";
import { isDesktopApp } from "../utils/desktop";
import { timeAgo } from "../utils/format";
import { applyTheme, readStoredTheme, THEME_CHANGE_EVENT } from "../hooks/useLayoutState";
import { BRAND_ACCENT_PRESETS, BRANDING_CHANGE_EVENT } from "../context/BrandingContext";
import { useVisibilityInterval } from "../hooks/useVisibilityInterval";
import ConfirmDialog from "../components/ConfirmDialog";
import Tabs from "../components/Tabs";
import { MetricInfoTip } from "../components/FieldHelp";
import {
  TwoFactorCard,
  PasskeysCard,
  ChangePasswordCard,
  SessionsCard,
  ApiKeysCard,
  ExportMyDataCard,
} from "../components/AccountSecurity";

const SSHKeys = lazy(() => import("./settings/SettingsAdminCards").then((m) => ({ default: m.SSHKeys })));
const AutoUpdates = lazy(() => import("./settings/SettingsAdminCards").then((m) => ({ default: m.AutoUpdates })));
const CredentialEncryptionCard = lazy(() =>
  import("./settings/SettingsAdminCards").then((m) => ({ default: m.CredentialEncryptionCard }))
);
const SettingsServicesCards = lazy(() =>
  import("./settings/SettingsAdminCards").then((m) => ({ default: m.SettingsServicesCards }))
);

// Every alert type the panel can suppress from external channels, in the order
// the grid renders them. This list is the frontend half of a pair: the backend
// rejects a stored value naming anything outside it, so the two must agree
// exactly, and a pin arm compares them.
//
// It was ten entries while the panel had grown to twenty producers, so half the
// alert types that page an operator had no control here at all — including
// every certificate-renewal failure. Adding a producer means adding it here.
//
// No exemptions: a pin arm compares this list against the alert types the
// backend actually raises, reading the call sites rather than either list.
const SUPPRESSIBLE_ALERT_TYPES: { key: string; label: string }[] = [
  { key: "cpu", label: "CPU" },
  { key: "memory", label: "Memory" },
  { key: "disk", label: "Disk" },
  { key: "disk_forecast", label: "Disk forecast" },
  { key: "memory_leak", label: "Memory leak" },
  { key: "offline", label: "Offline" },
  { key: "service_down", label: "Service" },
  { key: "container_down", label: "Container down" },
  { key: "container_crashloop", label: "Container crashloop" },
  { key: "container_unhealthy", label: "Container unhealthy" },
  { key: "gpu_utilization", label: "GPU Util" },
  { key: "gpu_temperature", label: "GPU Temp" },
  { key: "gpu_vram", label: "GPU VRAM" },
  { key: "backup_failure", label: "Backup" },
  { key: "backup_verification_failed", label: "Backup verification" },
  { key: "cron_failure", label: "Cron" },
  { key: "ssl_expiry", label: "SSL expiry" },
  { key: "ssl_renewal_failure", label: "SSL renewal" },
  { key: "security", label: "Security scan" },
  { key: "image_scan", label: "Image scan" },
  { key: "wp_vuln_scan", label: "WordPress vuln scan" },
  { key: "slow_response", label: "Slow response" },
];

/** Which `alert_rules` column governs whether a type is RECORDED at all.
 *
 * Distinct from muting, and the distinction is the whole point of the two
 * columns in the grid below. `muted_types` suppresses the external send while
 * the `alerts` row and the admin bell still happen; these columns are read by
 * `is_alert_enabled` BEFORE the INSERT, so the event never exists — no row, no
 * bell, no status-page incident. A type absent from this map has no such
 * column and is always recorded.
 *
 * The three GPU types deliberately share ONE column: the backend maps
 * gpu_utilization / gpu_temperature / gpu_vram all to `alert_gpu`, so those
 * three checkboxes move together and the GPU Alert Thresholds card further
 * down edits the same value.
 */
const RECORD_COLUMN_BY_TYPE: Record<string, string> = {
  cpu: "alert_cpu",
  memory: "alert_memory",
  disk: "alert_disk",
  offline: "alert_offline",
  service_down: "alert_service_health",
  backup_failure: "alert_backup_failure",
  ssl_expiry: "alert_ssl_expiry",
  gpu_utilization: "alert_gpu",
  gpu_temperature: "alert_gpu",
  gpu_vram: "alert_gpu",
};


/** Preview colours for the theme picker and the layout thumbnails.
 *
 *  Hand-copied out of index.css, field for field:
 *    bg → --color-dark-900 · sidebar → --color-dark-950 · card → --color-dark-800
 *    bar → --color-dark-700 · text → --color-dark-500 (preview lines only)
 *    labelText → --color-dark-100 · mutedText → --color-dark-300 (AA text on sidebar & bar)
 *    accent → --color-rust-400 · secondary → --color-accent-400 · ctaBg → --color-rust-500
 *
 *  It is a copy on purpose: a getComputedStyle probe cannot work while terminal's
 *  ramp lives in @theme on :root with no [data-theme="terminal"] block, because a
 *  probe element inherits the CURRENT theme and would report ember's colours for
 *  Terminal while you are on ember. A pin asserts these stay in step with
 *  index.css — update both together, or the pin goes red. */
const THEME_SWATCHES = [
  { id: "terminal", name: "Terminal", mode: "dark", desc: "Hacker aesthetic", bg: "#111113", sidebar: "#09090b", accent: "#22c55e", secondary: "#818cf8", ctaBg: "#15803d", ctaText: "#ffffff", card: "#18181b", text: "#52525b", labelText: "#e4e4e7", mutedText: "#a1a1aa", bar: "#27272a" },
  { id: "midnight", name: "Midnight", mode: "dark", desc: "Deep navy, modern", bg: "#0a1628", sidebar: "#050a18", accent: "#5b9bf8", secondary: "#a78bfa", ctaBg: "#2563eb", ctaText: "#ffffff", card: "#0f1f3a", text: "#3a5785", labelText: "#dae6f4", mutedText: "#8ba6c8", bar: "#182d50" },
  { id: "ember", name: "Ember", mode: "dark", desc: "Warm & premium", bg: "#1c1917", sidebar: "#100e0d", accent: "#fb923c", secondary: "#fb7185", ctaBg: "#ea580c", ctaText: "#100e0d", card: "#292524", text: "#78716c", labelText: "#ebe2d9", mutedText: "#d6d3d1", bar: "#3b3533" },
  { id: "clean-dark", name: "Clean Dark", mode: "dark", desc: "GitHub-dark, rounded", bg: "#161b22", sidebar: "#0d1117", accent: "#5b9bf8", secondary: "#60a5fa", ctaBg: "#2563eb", ctaText: "#ffffff", card: "#1c2333", text: "#636e7b", labelText: "#e6edf3", mutedText: "#b1bac4", bar: "#2d333b" },
  { id: "graphite", name: "Graphite", mode: "dark", desc: "Neutral obsidian slate", bg: "#121417", sidebar: "#0b0c0e", accent: "#818cf8", secondary: "#38bdf8", ctaBg: "#4f46e5", ctaText: "#ffffff", card: "#181b20", text: "#555e6e", labelText: "#e8ecf1", mutedText: "#aeb7c4", bar: "#242830" },
  { id: "nordic", name: "Nordic", mode: "dark", desc: "Matte frosted blue-slate", bg: "#222833", sidebar: "#1b2029", accent: "#67c4d0", secondary: "#8fb3e8", ctaBg: "#0e7490", ctaText: "#ffffff", card: "#29303d", text: "#687790", labelText: "#e6ebf2", mutedText: "#b8c3d4", bar: "#343d4d" },
  { id: "forest", name: "Forest", mode: "dark", desc: "Low-glare deep pine", bg: "#141b18", sidebar: "#0e1311", accent: "#52c48c", secondary: "#60b8b0", ctaBg: "#157f4b", ctaText: "#ffffff", card: "#1b2420", text: "#5b7067", labelText: "#e5ede9", mutedText: "#b0c3ba", bar: "#26322d" },
  { id: "rosewood", name: "Rosewood", mode: "dark", desc: "Muted plum charcoal", bg: "#191724", sidebar: "#13111c", accent: "#e0869a", secondary: "#a99cf0", ctaBg: "#a83353", ctaText: "#ffffff", card: "#211e2f", text: "#676186", labelText: "#eae8f2", mutedText: "#bbb6d1", bar: "#2d2940" },
  { id: "arctic", name: "Arctic", mode: "light", desc: "Teal & light", bg: "#f7f9fc", sidebar: "#ffffff", accent: "#0c6b63", secondary: "#066594", ctaBg: "#0d7970", ctaText: "#ffffff", card: "#edf1f7", text: "#8d9bb0", labelText: "#172030", mutedText: "#3e5068", bar: "#dce3ed" },
  { id: "clean", name: "Clean Light", mode: "light", desc: "Modern SaaS, blue", bg: "#f8fafc", sidebar: "#ffffff", accent: "#1555e1", secondary: "#1555e1", ctaBg: "#2563eb", ctaText: "#ffffff", card: "#f1f5f9", text: "#94a3b8", labelText: "#1e293b", mutedText: "#475569", bar: "#e2e8f0" },
  { id: "sandstone", name: "Sandstone", mode: "light", desc: "Warm editorial paper", bg: "#f3efe9", sidebar: "#faf8f5", accent: "#9a3c1a", secondary: "#2f5e56", ctaBg: "#8c3415", ctaText: "#ffffff", card: "#ebe5dc", text: "#7c7265", labelText: "#1d1a16", mutedText: "#433c33", bar: "#ddd5c9" },
  { id: "paper", name: "Paper", mode: "light", desc: "Crisp monochrome ink", bg: "#fafafa", sidebar: "#ffffff", accent: "#27272a", secondary: "#3730a3", ctaBg: "#18181b", ctaText: "#ffffff", card: "#f3f3f4", text: "#6e6e77", labelText: "#18181b", mutedText: "#3a3a42", bar: "#e4e4e7" },
] as const;

const DEFAULT_SWATCH = THEME_SWATCHES[1]; // midnight — the default theme

interface HealthStatus {
  db: string;
  agent: string;
  uptime: string;
  database: boolean; // computed
  agentOk: boolean;  // computed
}

interface ExportConfig {
  settings: Record<string, string>;
  [key: string]: unknown;
}

interface CleanupResult {
  cleaned?: string[];
}

/**
 * `PUT /settings` when SMTP keys were among them.
 *
 * The setting is panel-global, so the push is fleet-wide: `smtp` says where the
 * config actually landed, host by host, and `warning` is the API's own sentence
 * for the partial case. Everything below `ok` is absent when the save touched no
 * SMTP key or when no host was configured — hence every field optional.
 */
interface SmtpSaveResult {
  ok: boolean;
  /** Present only on a partial push. Complete sentence, safe to render as-is. */
  warning?: string;
  smtp?: {
    /** Hosts that took the configuration. */
    configured: string[];
    /** Hosts that were asked and refused. */
    failed: { server: string; error: string }[];
    /** Registered hosts no agent could be resolved for — never asked at all. */
    not_asked: { server: string; status: string }[];
  };
}

/** WebAuthn PublicKeyCredentialCreationOptions as returned by the server (base64url-encoded) */
interface OAuthRedirects {
  base_url: string;
  base_url_configured: boolean;
  redirect_uris: Record<string, string>;
}

/** Must stay the set routes/oauth.rs::OAUTH_PROVIDERS accepts — a card for a
 *  provider `get_provider` does not know is a control that cannot work. */
const OAUTH_PROVIDERS = [
  { id: "google", label: "Google", console: "https://console.cloud.google.com/apis/credentials" },
  { id: "github", label: "GitHub", console: "https://github.com/settings/developers" },
  { id: "gitlab", label: "GitLab", console: "https://gitlab.com/-/user_settings/applications" },
] as const;

/** The four channels services/notifications.rs looks up a template for. */
const NOTIF_CHANNELS = [
  { id: "email", label: "Email", hint: "HTML body. Replaces the default alert email entirely.", rows: 5 },
  { id: "slack", label: "Slack", hint: "Sent as the `text` field. Default: *{{title}}* then the message.", rows: 3 },
  { id: "discord", label: "Discord", hint: "Sent as `content`. Default: **{{title}}** then the message.", rows: 3 },
  { id: "webhook", label: "Generic webhook", hint: "Becomes the `message` field of the JSON payload.", rows: 3 },
] as const;

/** Placeholders services/notifications.rs::format_message substitutes. Anything
 *  else is passed through verbatim — an operator typing {{host}} gets "{{host}}". */
const NOTIF_PLACEHOLDERS = ["{{title}}", "{{message}}", "{{severity}}", "{{timestamp}}"] as const;

export default function Settings() {
  const { user } = useAuth();
  const desktop = isDesktopApp();
  const [settings, setSettings] = useState<Record<string, string>>({});
  const [defaultPhp, setDefaultPhp] = useState("8.3");
  const [defaultSitesDir, setDefaultSitesDir] = useState("");
  const [mariadbInstallId, setMariadbInstallId] = useState<string | null>(null);
  const [stoppingMariadb, setStoppingMariadb] = useState(false);
  const [desktopSvcStatus, setDesktopSvcStatus] = useState<{
    php?: { installed?: boolean; running?: boolean; version?: string };
    mariadb?: { installed?: boolean; running?: boolean; port?: number };
    host_helper?: { installed?: boolean; running?: boolean };
  } | null>(null);
  const [desktopPortInfo, setDesktopPortInfo] = useState<{
    preferred_port: number;
    active_port: number;
    in_use: boolean;
    process_name?: string | null;
    display_name?: string | null;
  } | null>(null);
  const [minimizeToTray, setMinimizeToTray] = useState(true);
  const [launchAtStartup, setLaunchAtStartup] = useState(false);
  const [autoCleanupSafeFiles, setAutoCleanupSafeFiles] = useState(true);
  const [autoCleanupDownloadCache, setAutoCleanupDownloadCache] = useState(true);
  const [autoCleanupWebviewCache, setAutoCleanupWebviewCache] = useState(false);
  const [backupRetentionCount, setBackupRetentionCount] = useState(5);
  const [storageRefreshTrigger, setStorageRefreshTrigger] = useState(0);
  const [siteStartupMode, setSiteStartupMode] = useState("on_demand");
  const [siteIdleSleepMinutes, setSiteIdleSleepMinutes] = useState("15");
  const [sleepingWorkers, setSleepingWorkers] = useState(false);
  const [desktopUpdateInfo, setDesktopUpdateInfo] = useState<{
    current_version?: string;
    update_available?: boolean;
    update_available_version?: string | null;
    update_release_url?: string;
    check_error?: string;
  } | null>(null);
  const [checkingDesktopUpdate, setCheckingDesktopUpdate] = useState(false);
  const [installingDesktopUpdate, setInstallingDesktopUpdate] = useState(false);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState<string | null>(null);
  const [health, setHealth] = useState<HealthStatus | null>(null);
  const [healthLoading, setHealthLoading] = useState(true);
  const [message, setMessage] = useActionFeedback("settings");
  // Servers whose agent predates the recording gate and so keep recording no
  // matter what the toggle says. Empty on a single-server install.
  const [recordingLagging, setRecordingLagging] = useState<{ name: string; agent_version: string }[]>([]);

  // Form state
  const [panelName, setPanelName] = useState("");
  const [baseUrl, setBaseUrl] = useState("");
  const [panelIps, setPanelIps] = useState("");
  const [smtpProvider, setSmtpProvider] = useState("custom");
  const [smtpHost, setSmtpHost] = useState("");
  const [smtpPort, setSmtpPort] = useState("");
  const [smtpUser, setSmtpUser] = useState("");
  const [smtpPass, setSmtpPass] = useState("");
  const [smtpFrom, setSmtpFrom] = useState("");
  const [smtpFromName, setSmtpFromName] = useState("");
  const [smtpEncryption, setSmtpEncryption] = useState("starttls");
  const [testingEmail, setTestingEmail] = useState(false);

  // Update count for tab badge
  const [updateCount, setUpdateCount] = useState(0);

  // Auto-healing
  const [autoHealEnabled, setAutoHealEnabled] = useState(false);
  const [autoHealReclaim, setAutoHealReclaim] = useState(false);
  const [reverseProxy, setReverseProxy] = useState("nginx");
  const [traefikInstalling, setTraefikInstalling] = useState(false);
  const [showTraefikEmail, setShowTraefikEmail] = useState(false);
  const [traefikEmail, setTraefikEmail] = useState("admin@example.com");

  // PowerDNS
  const [pdnsApiUrl, setPdnsApiUrl] = useState("");
  const [pdnsApiKey, setPdnsApiKey] = useState("");
  const [showPdnsGuide, setShowPdnsGuide] = useState(false);

  // Notification channels
  const [notifySlackUrl, setNotifySlackUrl] = useState("");
  const [notifyDiscordUrl, setNotifyDiscordUrl] = useState("");
  const [notifyPagerdutyKey, setNotifyPagerdutyKey] = useState("");
  const [notifyEmail, setNotifyEmail] = useState(true);
  const [testingWebhook, setTestingWebhook] = useState<string | null>(null);
  const [webhookResult, setWebhookResult] = useState<{ type: string; msg: string }>({ type: "", msg: "" });
  const [mutedTypes, setMutedTypes] = useState<string[]>([]);
  // Defaults mirror the schema, which declares every one of these NOT NULL
  // DEFAULT TRUE — so an unsaved page shows what the backend would do.
  const [recordTypes, setRecordTypes] = useState<Record<string, boolean>>({
    alert_cpu: true,
    alert_memory: true,
    alert_disk: true,
    alert_offline: true,
    alert_backup_failure: true,
    alert_ssl_expiry: true,
    alert_service_health: true,
  });
  // The Alerts page builds escalation policies and then tells the operator, in its own
  // words, to "attach a policy to an alert rule from the alert-rules editor". This is
  // that editor, and until now it had no such control: the attach endpoint had zero
  // callers, so every rule kept escalation_policy_id NULL and every alert fell back to
  // the hardcoded cadence no matter how many chains had been built.
  const [alertRuleId, setAlertRuleId] = useState<string | null>(null);
  const [escalationPolicyId, setEscalationPolicyId] = useState("");
  const [escalationPolicies, setEscalationPolicies] = useState<{ id: string; name: string }[]>([]);
  // GPU alert thresholds
  const [gpuAlertEnabled, setGpuAlertEnabled] = useState(true);
  const [gpuUtilThreshold, setGpuUtilThreshold] = useState(95);
  const [gpuUtilDuration, setGpuUtilDuration] = useState(5);
  const [gpuTempThreshold, setGpuTempThreshold] = useState(85);
  const [gpuVramThreshold, setGpuVramThreshold] = useState(95);

  // Hostname
  const [hostname, setHostname] = useState("");

  // Theme. Read through readStoredTheme so a legacy stored id ("nexus", "dark")
  // resolves to the theme actually on screen — this used to be the one reader
  // that skipped the migration, so such a user saw NO swatch marked active.
  const [currentTheme, setCurrentTheme] = useState(readStoredTheme);
  const [currentLayout, setCurrentLayout] = useState(() => localStorage.getItem("dp-layout") || "command");
  const [showHeader, setShowHeader] = useState(() => localStorage.getItem("dp-show-header") === "true");
  const [flatNav, setFlatNav] = useState(() => localStorage.getItem("dp-flat-nav") === "true");

  useEffect(() => {
    const syncTheme = () => setCurrentTheme(readStoredTheme());
    const syncLayout = () => setCurrentLayout(localStorage.getItem("dp-layout") || "command");
    window.addEventListener(THEME_CHANGE_EVENT, syncTheme);
    window.addEventListener("dp-layout-change", syncLayout);
    return () => {
      window.removeEventListener(THEME_CHANGE_EVENT, syncTheme);
      window.removeEventListener("dp-layout-change", syncLayout);
    };
  }, []);

  const [pendingConfirm, setPendingConfirm] = useState<{ type: string; label: string; data?: Record<string, unknown> } | null>(null);

  // Panel Domain & SSL Configuration
  const [panelDomainData, setPanelDomainData] = useState<{
    configured_domain?: string;
    public_ip?: string;
    ssl_configured?: boolean;
    base_url?: string;
  } | null>(null);
  const [panelDomainInput, setPanelDomainInput] = useState("");
  const [configuringDomain, setConfiguringDomain] = useState(false);
  const [domainConfigMsg, setDomainConfigMsg] = useState<{ text: string; type: "success" | "error" } | null>(null);
  const [copiedIp, setCopiedIp] = useState(false);

  // OAuth sign-in providers. The keys behind these were writable through the
  // settings API and read by routes/oauth.rs since the feature shipped, with no
  // control anywhere — so the panel's only unconfigurable door was an
  // authentication one. Same shape as the s275 note on OAuth Auto-Registration
  // below: the switch existed, the operator could not see it.
  const [oauthCreds, setOauthCreds] = useState<Record<string, { id: string; secret: string }>>(
    Object.fromEntries(OAUTH_PROVIDERS.map(p => [p.id, { id: "", secret: "" }]))
  );
  const [oauthRedirects, setOauthRedirects] = useState<OAuthRedirects | null>(null);
  const [copiedRedirect, setCopiedRedirect] = useState<string | null>(null);

  // Notification templates (Gap #70) — read by services/notifications.rs.
  const [notifTemplates, setNotifTemplates] = useState<Record<string, string>>(
    Object.fromEntries(NOTIF_CHANNELS.map(c => [c.id, ""]))
  );

  const [canary, setCanary] = useState<{ enabled: boolean; watching: number; total: number; armable: number; paths: { path: string; state: string; plantable: boolean; detail: string | null }[] } | null>(null);
  const [canaryErr, setCanaryErr] = useState<string | null>(null);
  const [arming, setArming] = useState(false);

  const loadSettings = async () => {
    try {
      const data = await api.get<Record<string, string>>("/settings");
      setSettings(data);
      if (data.default_php_version) setDefaultPhp(data.default_php_version);
      if (data.default_sites_dir) setDefaultSitesDir(data.default_sites_dir);
      if (desktop) {
        setMinimizeToTray(data.minimize_to_tray !== "false");
        setLaunchAtStartup(data.launch_at_startup === "true");
        setAutoCleanupSafeFiles(data.auto_cleanup_safe_files !== "false");
        setAutoCleanupDownloadCache(data.auto_cleanup_download_cache !== "false");
        setAutoCleanupWebviewCache(data.auto_cleanup_webview_cache === "true");
        const parsedRetention = Number.parseInt(data.backup_retention_count ?? "5", 10);
        setBackupRetentionCount(Number.isFinite(parsedRetention) && parsedRetention >= 0 ? parsedRetention : 5);
        if (data.site_startup_mode) setSiteStartupMode(data.site_startup_mode);
        if (data.site_idle_sleep_minutes) setSiteIdleSleepMinutes(data.site_idle_sleep_minutes);
        api.get<typeof desktopSvcStatus>("/services/install-status").then(setDesktopSvcStatus).catch(() => {});
        api.get<typeof desktopPortInfo>("/system/ports/conflict").then(setDesktopPortInfo).catch(() => {});
        api.get<typeof desktopUpdateInfo>("/telemetry/update-status").then(setDesktopUpdateInfo).catch(() => {});
      }
      setPanelName(data.panel_name || "");
      setBaseUrl(data.base_url || "");
      setPanelIps(data.allowed_panel_ips || "");
      setSmtpHost(data.smtp_host || "");
      setSmtpPort(data.smtp_port || "");
      setSmtpUser(data.smtp_username || "");
      setSmtpPass(data.smtp_password || "");
      setSmtpFrom(data.smtp_from || "");
      setSmtpFromName(data.smtp_from_name || "");
      setSmtpEncryption(data.smtp_encryption || "starttls");
      setAutoHealEnabled(data.auto_heal_enabled === "true");
      setAutoHealReclaim(data.auto_heal_docker_reclaim === "true");
      setReverseProxy(data.reverse_proxy || "nginx");
      setPdnsApiUrl(data.pdns_api_url || "");
      setPdnsApiKey(data.pdns_api_key || "");
      setOauthCreds(Object.fromEntries(OAUTH_PROVIDERS.map(p => [p.id, {
        id: data[`oauth_${p.id}_client_id`] || "",
        // Arrives as the mask when stored; the backend skips that sentinel on
        // write, so an untouched field cannot blank a configured secret.
        secret: data[`oauth_${p.id}_client_secret`] || "",
      }])));
      setNotifTemplates(Object.fromEntries(
        NOTIF_CHANNELS.map(c => [c.id, data[`notif_template_${c.id}`] || ""])
      ));
    } catch (e) {
      setMessage({
        text: e instanceof Error ? e.message : "Failed to load settings",
        type: "error",
      });
    } finally {
      setLoading(false);
    }
  };

  const loadHealth = async () => {
    try {
      const raw = await api.get<{ db: string; agent: string; uptime: string }>("/settings/health");
      setHealth({ ...raw, database: raw.db === "ok", agentOk: raw.agent === "ok" });
    } catch {
      setHealth(null);
    } finally {
      setHealthLoading(false);
    }
  };

  const executeConfirm = async () => {
    if (!pendingConfirm) return;
    const { type, data } = pendingConfirm;
    setPendingConfirm(null);
    try {
      switch (type) {
        case "traefik_uninstall": {
          setTraefikInstalling(true);
          await api.post("/traefik/uninstall");
          setReverseProxy("nginx");
          setMessage({ text: "Switched to nginx", type: "success" });
          setTraefikInstalling(false);
          break;
        }
        case "import_config": {
          if (!data) break;
          await api.post("/settings/import", data.config);
          setMessage({ text: "Config imported", type: "success" });
          window.location.reload();
          break;
        }
        case "revoke_sessions": {
          await api.post("/auth/revoke-all");
          setMessage({ text: "All sessions revoked", type: "success" });
          setTimeout(() => { window.location.href = "/login"; }, 2000);
          break;
        }
      }
    } catch (e) {
      setMessage({ text: e instanceof Error ? e.message : "Action failed", type: "error" });
      if (type === "traefik_uninstall") setTraefikInstalling(false);
    }
  };

  // What the canary tripwire is ACTUALLY watching, as opposed to whether its
  // setting is on. The row below rendered "on" from the setting alone, and the
  // setting is seeded true, so a panel watching zero files looked identical to a
  // panel watching all of them.
  type CanaryPath = { path: string; state: string; plantable: boolean; detail: string | null };
  type CanaryStatus = { enabled: boolean; watching: number; total: number; armable: number; paths: CanaryPath[] };
  const loadCanary = async () => {
    try {
      setCanary(await api.get<CanaryStatus>("/security/canary-status"));
      setCanaryErr(null);
    } catch (e) {
      // Deliberately NOT a silent catch: a status this screen cannot read is the
      // one state the row must never paint as protected.
      setCanary(null);
      setCanaryErr(e instanceof Error ? e.message : "unavailable");
    }
  };

  const loadNotifyChannels = async () => {
    if (desktop) return;
    try {
      const rules = await api.get<{ id?: string; escalation_policy_id?: string | null; notify_email?: boolean; notify_slack_url?: string; notify_discord_url?: string; notify_pagerduty_key?: string; muted_types?: string; alert_cpu?: boolean; alert_memory?: boolean; alert_disk?: boolean; alert_offline?: boolean; alert_backup_failure?: boolean; alert_ssl_expiry?: boolean; alert_service_health?: boolean; alert_gpu?: boolean; gpu_util_threshold?: number; gpu_util_duration?: number; gpu_temp_threshold?: number; gpu_vram_threshold?: number }[]>("/alert-rules");
      if (rules.length > 0) {
        const r = rules[0];
        setAlertRuleId(r.id ?? null);
        setEscalationPolicyId(r.escalation_policy_id ?? "");
        setNotifyEmail(r.notify_email !== false);
        setNotifySlackUrl(r.notify_slack_url || "");
        setNotifyDiscordUrl(r.notify_discord_url || "");
        setNotifyPagerdutyKey(r.notify_pagerduty_key || "");
        if (r.muted_types) {
          // Drop tokens this build cannot suppress before they reach the
          // checkboxes. A stale one would otherwise survive every Save — it
          // round-trips through the payload untouched — and the backend now
          // refuses the write, so a settings page carrying one could never be
          // saved again. Filtering here lets the next Save heal the row.
          const known = new Set(SUPPRESSIBLE_ALERT_TYPES.map(t => t.key));
          setMutedTypes(r.muted_types.split(',').map((t: string) => t.trim()).filter((t: string) => known.has(t)));
        }
        // `!== false` so an absent column reads as the schema default (TRUE)
        // rather than as "switched off" — the reassuring direction here is the
        // WRONG one: showing a box ticked for a type the operator had silenced
        // would invite them to save it back on without noticing.
        setRecordTypes({
          alert_cpu: r.alert_cpu !== false,
          alert_memory: r.alert_memory !== false,
          alert_disk: r.alert_disk !== false,
          alert_offline: r.alert_offline !== false,
          alert_backup_failure: r.alert_backup_failure !== false,
          alert_ssl_expiry: r.alert_ssl_expiry !== false,
          alert_service_health: r.alert_service_health !== false,
        });
        if (r.alert_gpu !== undefined) setGpuAlertEnabled(r.alert_gpu);
        if (r.gpu_util_threshold) setGpuUtilThreshold(r.gpu_util_threshold);
        if (r.gpu_util_duration) setGpuUtilDuration(r.gpu_util_duration);
        if (r.gpu_temp_threshold) setGpuTempThreshold(r.gpu_temp_threshold);
        if (r.gpu_vram_threshold) setGpuVramThreshold(r.gpu_vram_threshold);
      }
    } catch { /* ignore */ }
    // A missing policy list must not break the notification tab — the picker just has
    // nothing to offer, which is also the honest state when no policies exist yet.
    try {
      const policies = await api.get<{ id: string; name: string }[]>("/escalation-policies");
      setEscalationPolicies(policies.map(({ id, name }) => ({ id, name })));
    } catch { setEscalationPolicies([]); }
  };

  useEffect(() => {
    loadSettings();
    loadHealth();
    if (!desktop) {
      loadNotifyChannels();
      loadCanary();
      loadPanelDomain();
      api.get<{ count: number }>("/system/updates/count")
        .then((d) => setUpdateCount(d.count))
        .catch(() => {});
      api.get<{ lagging: { name: string; agent_version: string }[] }>("/settings/recording-coverage")
        .then((d) => setRecordingLagging(d.lagging || []))
        .catch(() => {});
      api.get<OAuthRedirects>("/settings/oauth-redirects")
        .then(setOauthRedirects)
        .catch(() => {});
    }
    api.get<{ hostname?: string }>("/system/info")
      .then((d) => { if (d.hostname) setHostname(d.hostname); })
      .catch(() => {});
  }, []);

  useVisibilityInterval(() => {
    void loadHealth();
  }, 30000);

  const loadPanelDomain = async () => {
    try {
      const res = await api.get<{
        base_url?: string;
        agent_info?: {
          configured_domain?: string;
          public_ip?: string;
          ssl_configured?: boolean;
        };
      }>("/settings/panel-domain");
      const agentInfo = res?.agent_info;
      setPanelDomainData({
        configured_domain: agentInfo?.configured_domain,
        public_ip: agentInfo?.public_ip,
        ssl_configured: agentInfo?.ssl_configured,
        base_url: res?.base_url,
      });
      if (agentInfo?.configured_domain) {
        setPanelDomainInput(agentInfo.configured_domain);
      }
    } catch {
      // ignore
    }
  };

  const handleConfigurePanelDomain = async (e?: React.FormEvent) => {
    if (e) e.preventDefault();
    if (!panelDomainInput.trim()) return;
    setConfiguringDomain(true);
    setDomainConfigMsg(null);
    try {
      const res = await api.post<{
        success: boolean;
        domain: string;
        panel_url: string;
        message: string;
      }>("/settings/panel-domain", { domain: panelDomainInput.trim() });
      setDomainConfigMsg({
        text: res.message || `Successfully attached domain ${res.domain} and configured SSL!`,
        type: "success",
      });
      await loadPanelDomain();
    } catch (err) {
      setDomainConfigMsg({
        text: err instanceof Error ? err.message : "Failed to configure panel domain",
        type: "error",
      });
    } finally {
      setConfiguringDomain(false);
    }
  };

  const saveGeneral = async () => {
    setSaving("general");
    setMessage({ text: "", type: "" });
    try {
      const payload: Record<string, string> = {
        panel_name: panelName,
        base_url: baseUrl.trim(),
      };
      if (desktop && defaultSitesDir.trim()) {
        payload.default_sites_dir = defaultSitesDir.trim();
      }
      await api.put("/settings", payload);
      if (desktop) {
        setStorageRefreshTrigger((n) => n + 1);
      }
      setMessage({ text: "General settings saved", type: "success" });
    } catch (e) {
      setMessage({
        text: e instanceof Error ? e.message : "Failed to save settings",
        type: "error",
      });
    } finally {
      setSaving(null);
    }
  };

  const saveSMTP = async () => {
    setSaving("smtp");
    setMessage({ text: "", type: "" });
    try {
      // Saving SMTP pushes the config at EVERY member of the fleet, and the
      // write to `settings` succeeding says nothing about whether it landed.
      // `warning` is a complete sentence from the API naming the hosts that
      // rejected it and the hosts that were never asked — the ones whose mail
      // will keep using stale credentials until SMTP is saved again. Same
      // response shape and same handling as BackupOrchestrator's deleteDest.
      const res = await api.put<SmtpSaveResult>("/settings", {
        smtp_host: smtpHost,
        smtp_port: smtpPort,
        smtp_username: smtpUser,
        smtp_password: smtpPass,
        smtp_from: smtpFrom,
        smtp_from_name: smtpFromName,
        smtp_encryption: smtpEncryption,
      });
      const configured = res?.smtp?.configured ?? [];
      setMessage(
        res?.warning
          ? { text: res.warning, type: "warning" }
          : {
              // Name the hosts on the way through: "saved" on its own is the
              // claim that let one box's success stand for the fleet's.
              text: configured.length > 1
                ? `SMTP settings saved and pushed to all ${configured.length} servers (${configured.join(", ")})`
                : "SMTP settings saved",
              type: "success",
            },
      );
    } catch (e) {
      setMessage({
        text: e instanceof Error ? e.message : "Failed to save SMTP settings",
        type: "error",
      });
    } finally {
      setSaving(null);
    }
  };

  const handleTestEmail = async () => {
    setTestingEmail(true);
    setMessage({ text: "", type: "" });
    try {
      const result = await api.post<{ message: string }>("/settings/smtp/test", {});
      setMessage({ text: result.message || "Test email sent!", type: "success" });
    } catch (e) {
      setMessage({ text: e instanceof Error ? e.message : "Test email failed", type: "error" });
    } finally {
      setTestingEmail(false);
    }
  };

  const SMTP_PRESETS: Record<string, { host: string; port: string; encryption: string }> = {
    custom: { host: "", port: "", encryption: "starttls" },
    mailgun: { host: "smtp.mailgun.org", port: "587", encryption: "starttls" },
    ses: { host: "email-smtp.us-east-1.amazonaws.com", port: "587", encryption: "starttls" },
    sendgrid: { host: "smtp.sendgrid.net", port: "587", encryption: "starttls" },
    resend: { host: "smtp.resend.com", port: "465", encryption: "tls" },
    gmail: { host: "smtp.gmail.com", port: "587", encryption: "starttls" },
    outlook: { host: "smtp-mail.outlook.com", port: "587", encryption: "starttls" },
    zoho: { host: "smtp.zoho.com", port: "465", encryption: "tls" },
  };

  const applyPreset = (provider: string) => {
    setSmtpProvider(provider);
    const preset = SMTP_PRESETS[provider];
    if (preset && provider !== "custom") {
      setSmtpHost(preset.host);
      setSmtpPort(preset.port);
      setSmtpEncryption(preset.encryption);
    }
  };

  // Deep-linkable tab, the same shape Monitoring.tsx and Security.tsx already
  // use. Without it this page always opened on "general", so every control
  // anywhere in the panel that said "configure X in Settings" landed the
  // operator one tab short of X and left them to find it — and there was no way
  // to write a correct link even if you wanted to, because nothing here read the
  // URL. "Configure alert channels →" on the notifications page was the instance
  // that surfaced it; there are several more.
  const SETTINGS_TABS: readonly string[] = desktop
    ? ["general", "services"]
    : ["general", "email", "account", "channels", "services"];
  const [searchParams, setSearchParams] = useSearchParams();
  const resolveSettingsTab = (raw: string | null): string =>
    raw && SETTINGS_TABS.includes(raw) ? raw : "general";
  const [tab, setTab] = useState(() => resolveSettingsTab(searchParams.get("tab")));
  useEffect(() => {
    setTab(resolveSettingsTab(searchParams.get("tab")));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [searchParams]);

  const selectTab = (next: string) => {
    setTab(next);
    const nextParams = new URLSearchParams(searchParams);
    nextParams.set("tab", next);
    setSearchParams(nextParams, { replace: true });
  };

  if (loading) {
    return (
      <div className="animate-fade-up">
        <div className="page-header">
          <div>
            <h1 className="page-header-title">Settings</h1>
            <p className="page-header-subtitle">Manage panel configuration</p>
          </div>
        </div>
        <div className="p-6 lg:p-8">
          <div className="space-y-4">
            {[...Array(3)].map((_, i) => (
              <div key={i} className="bg-dark-800 rounded-lg border border-dark-600 p-6 animate-pulse">
                <div className="h-5 bg-dark-700 rounded w-40 mb-4" />
                <div className="h-10 bg-dark-700 rounded w-full" />
              </div>
            ))}
          </div>
        </div>
      </div>
    );
  }

  return (
    <div>
      <div className="page-header">
        <div>
          <h1 className="page-header-title">Settings</h1>
          <p className="page-header-subtitle">Manage panel configuration</p>
        </div>
      </div>

      <div className="p-6 lg:p-8">
      <Tabs
        ariaLabel="Settings sections"
        className="mb-6 border-b border-dark-600"
        activeKey={tab}
        onChange={selectTab}
        items={
          desktop
            ? [
                { key: "general", label: "General" },
                { key: "services", label: "PHP & Services" },
              ]
            : [
                { key: "general", label: "General" },
                { key: "email", label: "Email" },
                { key: "account", label: "Account" },
                { key: "channels", label: "Alert Channels" },
                { key: "services", label: "Services" },
              ]
        }
      />

      {message.text && (
        <div
          className={`mb-4 px-4 py-3 rounded-lg text-sm border ${
            message.type === "success"
              ? "bg-rust-500/10 text-rust-400 border-rust-500/20"
              : message.type === "warning"
                // A fleet operation that partly landed is neither. Red would say
                // the save failed; green would say every host has the new config.
                ? "bg-warn-500/10 text-warn-400 border-warn-500/20"
                : "bg-danger-500/10 text-danger-400 border-danger-500/20"
          }`}
        >
          {message.text}
        </div>
      )}

      {/* Issue #120: this used to be an inline bar rendered here, at the top of
          the page. The Reverse Proxy control that arms it sits near the bottom,
          so switching back to nginx looked like it did nothing at all. It is a
          portalled dialog now — see components/ConfirmDialog. */}
      {pendingConfirm && (
        <ConfirmDialog
          label={pendingConfirm.label}
          tone={pendingConfirm.type === "revoke_sessions" ? "danger" : "warn"}
          onConfirm={executeConfirm}
          onCancel={() => setPendingConfirm(null)}
        />
      )}

      <div className="space-y-6">
        {/* General Settings */}
        {tab === "general" && (<>
        <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
          <div className="px-5 py-3 border-b border-dark-600">
            <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">General Settings</h3>
          </div>
          <div className="p-5 space-y-4">
            <div>
              <label htmlFor="panel_name" className="block text-sm font-medium text-dark-100 mb-1">Panel Name</label>
              <input
                id="panel_name"
                type="text"
                value={panelName}
                onChange={(e) => setPanelName(e.target.value)}
                className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm focus:ring-2 focus:ring-accent-500 focus:border-accent-500"
                placeholder="DockPanel"
              />
            </div>
            {!desktop && (
            <div>
              <label htmlFor="base_url" className="block text-sm font-medium text-dark-100 mb-1">Panel URL</label>
              <input
                id="base_url"
                type="url"
                value={baseUrl}
                onChange={(e) => setBaseUrl(e.target.value)}
                className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm focus:ring-2 focus:ring-accent-500 focus:border-accent-500"
                placeholder="https://panel.example.com"
              />
              <p className="text-xs text-dark-200 mt-1">
                Where this panel is reachable. Alert notifications use it to link to the
                matching runbook — leave it empty and alerts are still delivered, but
                without the link.
              </p>
            </div>
            )}
            {desktop && (
              <div>
                <label htmlFor="default_sites_dir" className="block text-sm font-medium text-dark-100 mb-1">
                  Default Websites Directory
                </label>
                <input
                  id="default_sites_dir"
                  type="text"
                  value={defaultSitesDir}
                  onChange={(e) => setDefaultSitesDir(e.target.value)}
                  className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm font-mono focus:ring-2 focus:ring-accent-500 focus:border-accent-500"
                  placeholder="C:\Users\...\DockPanel\sites"
                />
                <p className="text-xs text-dark-300 mt-1">
                  Default parent folder where local websites and all database files (<code>.dockpanel-db</code>) are stored. Changing this folder moves your databases automatically.
                </p>
              </div>
            )}
            <div className="flex justify-end">
              <button
                onClick={saveGeneral}
                disabled={saving === "general"}
                className="px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600 disabled:opacity-50"
              >
                {saving === "general" ? "Saving..." : "Save"}
              </button>
            </div>
          </div>
        </div>

        {!desktop && (<>
        {/* Panel Domain & SSL Configuration */}
        <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
          <div className="px-5 py-3 border-b border-dark-600 flex items-center justify-between">
            <div>
              <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Panel Domain & SSL</h3>
              <p className="text-xs text-dark-200 mt-0.5">Attach a custom domain and get trusted Let's Encrypt SSL certificates for DockPanel</p>
            </div>
            {panelDomainData?.ssl_configured ? (
              <span className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-xs font-medium bg-rust-500/10 text-rust-400 border border-rust-500/20">
                <span className="w-1.5 h-1.5 rounded-full bg-rust-400" />
                SSL Secured
              </span>
            ) : (
              <span className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-xs font-medium bg-warn-500/10 text-warn-400 border border-warn-500/20">
                <span className="w-1.5 h-1.5 rounded-full bg-warn-400" />
                Direct IP / HTTP
              </span>
            )}
          </div>
          <div className="p-5 space-y-5">
            {domainConfigMsg && (
              <div
                className={`p-3 rounded-lg text-sm border flex items-center justify-between ${
                  domainConfigMsg.type === "success"
                    ? "bg-rust-500/10 text-rust-400 border-rust-500/20"
                    : "bg-danger-500/10 text-danger-400 border-danger-500/20"
                }`}
              >
                <span>{domainConfigMsg.text}</span>
                <button
                  type="button"
                  aria-label="Dismiss domain configuration message"
                  onClick={() => setDomainConfigMsg(null)}
                  className="text-xs font-semibold px-2 py-0.5 rounded hover:bg-dark-700 ml-3"
                >
                  ✕
                </button>
              </div>
            )}

            <div className="grid grid-cols-1 md:grid-cols-2 gap-4">
              <div className="bg-dark-900/60 p-4 rounded-lg border border-dark-700">
                <div className="text-xs text-dark-400 uppercase font-mono mb-1">Server Public IP</div>
                <div className="flex items-center justify-between">
                  <span className="font-mono text-sm text-dark-100 font-semibold">
                    {panelDomainData?.public_ip || window.location.hostname}
                  </span>
                  <button
                    type="button"
                    onClick={() => {
                      const ip = panelDomainData?.public_ip || window.location.hostname;
                      navigator.clipboard.writeText(ip);
                      setCopiedIp(true);
                      setTimeout(() => setCopiedIp(false), 2000);
                    }}
                    className="text-xs px-2.5 py-1 bg-dark-700 hover:bg-dark-600 text-dark-200 hover:text-dark-50 rounded transition-colors"
                  >
                    {copiedIp ? "Copied!" : "Copy IP"}
                  </button>
                </div>
              </div>

              <div className="bg-dark-900/60 p-4 rounded-lg border border-dark-700">
                <div className="text-xs text-dark-400 uppercase font-mono mb-1">Current Panel Access</div>
                <div className="flex items-center justify-between">
                  <span className="font-mono text-sm text-dark-100 truncate max-w-[200px]">
                    {panelDomainData?.configured_domain || panelDomainData?.base_url || window.location.origin}
                  </span>
                  {panelDomainData?.configured_domain && (
                    <a
                      href={`https://${panelDomainData.configured_domain}`}
                      target="_blank"
                      rel="noopener noreferrer"
                      className="text-xs px-2.5 py-1 bg-rust-500/20 text-rust-400 hover:bg-rust-500/30 rounded transition-colors"
                    >
                      Open ↗
                    </a>
                  )}
                </div>
              </div>
            </div>

            <div className="bg-accent-500/5 border border-accent-500/20 rounded-lg p-4 text-xs space-y-1.5 text-dark-200">
              <p className="font-medium text-accent-400">How to attach a custom domain:</p>
              <ol className="list-decimal list-inside space-y-1 text-dark-200">
                <li>Create an <span className="font-mono text-accent-400 font-semibold">A</span> DNS record pointing your domain (e.g., <span className="font-mono text-dark-50">panel.yourdomain.com</span>) to server IP <span className="font-mono text-rust-400 font-semibold">{panelDomainData?.public_ip || window.location.hostname}</span>.</li>
                <li>Ensure ports 80 and 443 are open and reachable from the internet.</li>
                <li>Enter the domain name below and click <span className="font-medium text-dark-50">Configure Domain & Issue SSL</span>. DockPanel will automatically set up Nginx and generate trusted Let's Encrypt SSL certificates.</li>
              </ol>
            </div>

            <form onSubmit={handleConfigurePanelDomain} className="space-y-3">
              <div>
                <label htmlFor="panel_domain_input" className="block text-sm font-medium text-dark-100 mb-1">
                  Panel Domain
                </label>
                <div className="flex flex-col sm:flex-row gap-2">
                  <input
                    id="panel_domain_input"
                    type="text"
                    value={panelDomainInput}
                    onChange={(e) => setPanelDomainInput(e.target.value)}
                    placeholder="panel.example.com"
                    className="flex-1 px-3 py-2 border border-dark-500 rounded-lg text-sm focus:ring-2 focus:ring-accent-500 focus:border-accent-500 bg-dark-900/50 text-dark-50 placeholder-dark-400"
                  />
                  <button
                    type="submit"
                    disabled={configuringDomain || !panelDomainInput.trim()}
                    className="px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600 disabled:opacity-50 transition-colors flex items-center justify-center gap-2 whitespace-nowrap"
                  >
                    {configuringDomain ? (
                      <>
                        <span className="w-4 h-4 border-2 border-white/20 border-t-white rounded-full animate-spin" />
                        Configuring SSL...
                      </>
                    ) : (
                      "Configure Domain & Issue SSL"
                    )}
                  </button>
                </div>
              </div>
            </form>

            <div className="pt-2 border-t border-dark-700/60 text-xs text-dark-400 flex items-center justify-between">
              <span>CLI Alternative: <code className="bg-dark-900 px-1.5 py-0.5 rounded text-dark-300 font-mono">PANEL_DOMAIN=panel.yourdomain.com bash /opt/dockpanel/scripts/setup.sh</code></span>
            </div>
          </div>
        </div>

        {/* Auto-Healing — part of General tab */}
        <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
          <div className="px-5 py-3 border-b border-dark-600">
            <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Auto-Healing</h3>
            <p className="text-xs text-dark-200 mt-0.5">Automatically fix common issues when detected</p>
          </div>
          <div className="p-5 space-y-4">
            <div className="flex items-center justify-between">
              <div>
                <p className="text-sm text-dark-100">Enable auto-healing</p>
                <p className="text-xs text-dark-300 mt-0.5">
                  Auto-restarts crashed services, frees disk space on the server whose disk alert is firing, renews expiring SSL certs
                </p>
              </div>
              <button
                onClick={async () => {
                  const newVal = !autoHealEnabled;
                  try {
                    await api.put("/settings", { auto_heal_enabled: newVal ? "true" : "false" });
                    setAutoHealEnabled(newVal);
                    setMessage({ text: `Auto-healing ${newVal ? "enabled" : "disabled"}`, type: "success" });
                  } catch (e) {
                    setMessage({ text: e instanceof Error ? e.message : "Failed", type: "error" });
                  }
                }}
                role="switch"
                aria-checked={autoHealEnabled}
                aria-label="Enable auto-healing"
                className={`relative inline-flex h-6 w-11 items-center rounded-full transition-colors ${autoHealEnabled ? "bg-rust-500" : "bg-dark-600"}`}
              >
                <span className={`inline-block h-4 w-4 transform rounded-full bg-white transition-transform ${autoHealEnabled ? "translate-x-6" : "translate-x-1"}`} />
              </button>
            </div>
            {autoHealEnabled && (
              <>
                <div className="text-xs text-dark-300 space-y-1 pl-4 border-l-2 border-dark-600">
                  <p>Crashed services are restarted (max once per 10 minutes)</p>
                  <p>Oversized logs and <span className="font-mono">/tmp</span> files older than 7 days are cleaned when a server crosses its disk threshold (default 85%) — on that server, at most once per hour</p>
                  <p>SSL certs are renewed on the CA's ACME Renewal Information (ARI) schedule, or a profile-aware fallback (2d for shortlived, 15d for tlsserver, 30d for classic). Max once per 6 hours per domain.</p>
                  <p>All actions are logged in the Audit Log page</p>
                </div>

                {/* Docker reclamation is a SEPARATE consent. Until v2.56.0 this ran as
                    part of "cleans logs" and was `docker system prune -af --volumes`. */}
                <div className="flex items-center justify-between pt-2">
                  <div className="pr-4">
                    <p className="text-sm text-dark-100">Also reclaim unused Docker resources</p>
                    <p className="text-xs text-dark-300 mt-0.5">
                      When a disk alert triggers cleanup, additionally remove <span className="font-medium">dangling images, build cache and unattached networks that DockPanel does not manage</span>.
                      Containers, volumes and images belonging to your apps are never touched — including apps that are only sleeping.
                    </p>
                  </div>
                  <button
                    onClick={async () => {
                      const newVal = !autoHealReclaim;
                      try {
                        await api.put("/settings", { auto_heal_docker_reclaim: newVal ? "true" : "false" });
                        setAutoHealReclaim(newVal);
                        setMessage({ text: `Docker reclamation ${newVal ? "enabled" : "disabled"}`, type: "success" });
                      } catch (e) {
                        setMessage({ text: e instanceof Error ? e.message : "Failed", type: "error" });
                      }
                    }}
                    role="switch"
                    aria-checked={autoHealReclaim}
                    aria-label="Reclaim unused Docker resources during disk cleanup"
                    className={`relative shrink-0 inline-flex h-6 w-11 items-center rounded-full transition-colors ${autoHealReclaim ? "bg-rust-500" : "bg-dark-600"}`}
                  >
                    <span className={`inline-block h-4 w-4 transform rounded-full bg-white transition-transform ${autoHealReclaim ? "translate-x-6" : "translate-x-1"}`} />
                  </button>
                </div>
              </>
            )}
          </div>
        </div>

        {/* Reverse Proxy — Traefik option */}
        <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
          <div className="px-5 py-3 border-b border-dark-600">
            <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Reverse Proxy</h3>
            <p className="text-xs text-dark-200 mt-0.5">Choose nginx or Traefik for Docker app routing</p>
          </div>
          <div className="p-5 space-y-4">
            <div className="flex items-center gap-4">
              <button
                onClick={async () => {
                  if (reverseProxy === "traefik") {
                    setPendingConfirm({ type: "traefik_uninstall", label: "Switch back to nginx? Existing Docker apps with domains will need redeployment." });
                  }
                }}
                className={`flex-1 px-4 py-3 rounded-lg border text-sm font-mono text-center transition-colors ${reverseProxy === "nginx" ? "border-rust-500 bg-rust-500/10 text-rust-400" : "border-dark-600 bg-dark-900 text-dark-300 hover:border-dark-400 cursor-pointer"}`}
              >
                <div className="font-bold">nginx</div>
                <div className="text-xs text-dark-400 mt-1">Default, serves PHP/static + proxy</div>
              </button>
              <button
                onClick={() => {
                  if (reverseProxy === "nginx") {
                    setShowTraefikEmail(true);
                    setTraefikEmail("admin@example.com");
                  }
                }}
                disabled={traefikInstalling || showTraefikEmail}
                className={`flex-1 px-4 py-3 rounded-lg border text-sm font-mono text-center transition-colors ${reverseProxy === "traefik" ? "border-rust-500 bg-rust-500/10 text-rust-400" : "border-dark-600 bg-dark-900 text-dark-300 hover:border-dark-400 cursor-pointer"} disabled:opacity-50`}
              >
                <div className="font-bold">{traefikInstalling ? "Installing..." : "Traefik"}</div>
                <div className="text-xs text-dark-400 mt-1">Docker-native, auto-SSL, dashboard</div>
              </button>
            </div>
            {showTraefikEmail && (
              <div className="flex items-center gap-2 mt-3 px-1">
                <label htmlFor="dp-settings-1" className="text-xs text-dark-300">ACME email for Let's Encrypt:</label>
                <input id="dp-settings-1"
                  type="email"
                  value={traefikEmail}
                  onChange={(e) => setTraefikEmail(e.target.value)}
                  onKeyDown={async (e) => {
                    if (e.key === "Enter") {
                      if (!traefikEmail.includes("@") || !traefikEmail.includes(".")) { setMessage({ text: "Invalid email address", type: "error" }); return; }
                      setShowTraefikEmail(false);
                      setTraefikInstalling(true);
                      try {
                        await api.post("/traefik/install", { acme_email: traefikEmail });
                        setReverseProxy("traefik");
                        setMessage({ text: "Traefik installed and active", type: "success" });
                      } catch (err) { setMessage({ text: err instanceof Error ? err.message : "Failed", type: "error" }); }
                      finally { setTraefikInstalling(false); }
                    }
                    if (e.key === "Escape") setShowTraefikEmail(false);
                  }}
                  autoFocus
                  className="flex-1 px-3 py-1.5 bg-dark-900 border border-dark-500 rounded text-sm text-dark-100"
                  placeholder="you@example.com"
                />
                <button
                  onClick={async () => {
                    if (!traefikEmail.includes("@") || !traefikEmail.includes(".")) { setMessage({ text: "Invalid email address", type: "error" }); return; }
                    setShowTraefikEmail(false);
                    setTraefikInstalling(true);
                    try {
                      await api.post("/traefik/install", { acme_email: traefikEmail });
                      setReverseProxy("traefik");
                      setMessage({ text: "Traefik installed and active", type: "success" });
                    } catch (err) { setMessage({ text: err instanceof Error ? err.message : "Failed", type: "error" }); }
                    finally { setTraefikInstalling(false); }
                  }}
                  className="px-3 py-1.5 bg-rust-500 text-white rounded text-xs font-medium"
                >Install</button>
                <button onClick={() => setShowTraefikEmail(false)} className="px-3 py-1.5 bg-dark-600 text-dark-200 rounded text-xs font-medium">Cancel</button>
              </div>
            )}
            {reverseProxy === "traefik" && (
              <div className="text-xs text-dark-300 space-y-1 pl-4 border-l-2 border-rust-500/30">
                <p>Traefik handles Docker app routing via container labels</p>
                <p>Auto-SSL via Let's Encrypt (no manual cert provisioning)</p>
                <p>Dashboard: <a href="http://127.0.0.1:8080" target="_blank" rel="noreferrer" className="text-rust-400 hover:text-rust-300">http://127.0.0.1:8080</a></p>
                <p>Sites (PHP/static) still use nginx</p>
              </div>
            )}
          </div>
        </div>

        {/* Public Status Page — part of General tab */}
        <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
          <div className="px-5 py-3 border-b border-dark-600">
            <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Public Status Page</h3>
            <p className="text-xs text-dark-200 mt-0.5">The master switch for everything served publicly at /status — off by default</p>
          </div>
          <div className="p-5">
            <div className="flex items-center justify-between">
              <div>
                <p className="text-sm text-dark-100">Enable public status page</p>
                <p className="text-xs text-dark-300 mt-0.5">
                  Publishes, to anyone on the internet with no login: every enabled monitor's name and
                  status, your status-page components, and any incident marked visible on the status page —
                  including the ones the alert engine files for you, whose titles name your servers and
                  services. Appearance and history are configured under Incidents.
                </p>
              </div>
              <button
                onClick={async () => {
                  const newVal = settings.status_page_enabled !== "true";
                  try {
                    await api.put("/settings", { status_page_enabled: newVal ? "true" : "false" });
                    setSettings({ ...settings, status_page_enabled: newVal ? "true" : "false" });
                    setMessage({ text: `Status page ${newVal ? "enabled" : "disabled"}`, type: "success" });
                  } catch (e) {
                    setMessage({ text: e instanceof Error ? e.message : "Failed", type: "error" });
                  }
                }}
                role="switch"
                aria-checked={settings.status_page_enabled === "true"}
                aria-label="Enable public status page"
                className={`relative inline-flex h-6 w-11 items-center rounded-full transition-colors ${settings.status_page_enabled === "true" ? "bg-rust-500" : "bg-dark-600"}`}
              >
                <span className={`inline-block h-4 w-4 transform rounded-full bg-white transition-transform ${settings.status_page_enabled === "true" ? "translate-x-6" : "translate-x-1"}`} />
              </button>
            </div>
          </div>
        </div>
        </>)}

        {/* A timezone selector lived here until v2.46.0, claiming to "affect
            displayed timestamps throughout the panel". Nothing read the key —
            not the backend, not this frontend — so every timestamp stayed UTC.
            Removed rather than left lying; re-add it together with the
            formatting it promises, not before. */}

        {/* Feature #2: Branding & Feature #5: Config Backup (Cloud server only) */}
        {!desktop && (<>
        <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
          <div className="px-5 py-3 border-b border-dark-600">
            <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Branding</h3>
          </div>
          <div className="p-5 space-y-3">
            <div>
              <label htmlFor="dp-settings-2" className="block text-sm font-medium text-dark-100 mb-1">Logo URL</label>
              <input id="dp-settings-2" type="url" value={settings.logo_url || ""} onChange={e => setSettings({ ...settings, logo_url: e.target.value })}
                placeholder="https://example.com/logo.png — or upload below" className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm focus:ring-2 focus:ring-accent-500 outline-none" />
              <div className="mt-2 flex items-center gap-3">
                <label className="px-3 py-1.5 bg-dark-700 hover:bg-dark-600 border border-dark-500 rounded-lg text-xs font-medium cursor-pointer">
                  Upload image…
                  <input type="file" accept="image/png,image/jpeg,image/webp" className="hidden" onChange={async (e) => {
                    const file = e.target.files?.[0];
                    if (!file) return;
                    if (file.size > 2 * 1024 * 1024) {
                      setMessage({ text: "Image too large (max 2 MB)", type: "error" });
                      return;
                    }
                    try {
                      const buf = await file.arrayBuffer();
                      const res = await fetch("/api/branding/logo", {
                        method: "POST",
                        credentials: "same-origin",
                        headers: { "Content-Type": file.type, "X-Requested-With": "DockPanel" },
                        body: buf,
                      });
                      const data = await res.json().catch(() => ({}));
                      if (!res.ok) throw new Error(data.error || `Upload failed (${res.status})`);
                      const newUrl = data.logo_url as string;
                      setSettings({ ...settings, logo_url: newUrl });
                      await api.put("/settings", { logo_url: newUrl });
                      setMessage({ text: "Logo uploaded", type: "success" });
                    } catch (err) {
                      setMessage({ text: err instanceof Error ? err.message : "Upload failed", type: "error" });
                    } finally {
                      e.target.value = "";
                    }
                  }} />
                </label>
                <span className="text-xs text-dark-300">PNG, JPEG, or WebP — up to 2 MB</span>
              </div>
            </div>
            <div>
              <label className="block text-sm font-medium text-dark-100 mb-1">Accent Color</label>
              <div className="flex flex-wrap items-center gap-2">
                <button
                  type="button"
                  aria-label="Theme default accent color"
                  aria-pressed={!settings.accent_color}
                  onClick={() => setSettings({ ...settings, accent_color: "" })}
                  className={`px-3 h-8 rounded-full border text-xs font-medium transition-colors ${
                    !settings.accent_color
                      ? "bg-rust-500/15 text-rust-300 border-rust-500/50 ring-2 ring-rust-500/30"
                      : "bg-dark-900 text-dark-200 border-dark-600 hover:border-dark-400"
                  }`}
                >
                  Theme default
                </button>
                {BRAND_ACCENT_PRESETS.map((preset) => {
                  const active =
                    settings.accent_color?.toLowerCase() === preset.id.toLowerCase() ||
                    settings.accent_color?.toLowerCase() === preset.swatch.toLowerCase();
                  return (
                    <button
                      key={preset.id}
                      type="button"
                      title={preset.name}
                      aria-label={`Select accent color ${preset.name}`}
                      aria-pressed={active}
                      onClick={() => setSettings({ ...settings, accent_color: preset.id })}
                      className={`w-8 h-8 rounded-full border-2 transition-transform ${
                        active
                          ? "border-dark-50 ring-2 ring-dark-50/40 scale-105"
                          : "border-transparent hover:scale-105"
                      }`}
                      style={{ backgroundColor: preset.swatch }}
                    />
                  );
                })}
              </div>
            </div>
            {/* hide_branding was the third key in this card's own family with no
                control: GET /api/branding returns it, and NexusLayout,
                CommandLayout and Login all hide the DockPanel mark when it is
                set — a white-label switch every consumer honoured and nobody
                could throw. Default is closed (an absent row reads false), so
                this compares === "true", unlike the default-open toggles in the
                Security Hardening card. */}
            <div className="flex items-center justify-between pt-1">
              <div>
                <p className="text-sm text-dark-100">Hide DockPanel Branding</p>
                <p className="text-xs text-dark-400">Remove the DockPanel name from the sidebar, header and login page</p>
              </div>
              <button
                type="button"
                role="switch"
                aria-checked={settings.hide_branding === "true"}
                aria-label="Hide DockPanel Branding"
                onClick={() => setSettings({ ...settings, hide_branding: settings.hide_branding === "true" ? "false" : "true" })}
                className={`relative w-11 h-6 rounded-full transition-colors shrink-0 ${settings.hide_branding === "true" ? "bg-rust-500" : "bg-dark-600"}`}>
                <div className={`absolute top-0.5 w-5 h-5 bg-white rounded-full transition-transform ${settings.hide_branding === "true" ? "translate-x-5 left-0.5" : "left-0.5"}`} />
              </button>
            </div>
            <button onClick={async () => {
              try {
                await api.put("/settings", {
                  logo_url: settings.logo_url || "",
                  accent_color: settings.accent_color || "",
                  hide_branding: settings.hide_branding === "true" ? "true" : "false",
                });
                window.dispatchEvent(new Event(BRANDING_CHANGE_EVENT));
                setMessage({ text: "Branding saved", type: "success" });
              } catch (err) { setMessage({ text: err instanceof Error ? err.message : "Failed", type: "error" }); }
            }} className="px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600 disabled:opacity-50">Save Branding</button>
          </div>
        </div>


        {/* Feature #5: Configuration Backup */}
        <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
          <div className="px-5 py-3 border-b border-dark-600">
            <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Configuration Backup</h3>
          </div>
          <div className="p-5 flex gap-3">
            <button onClick={async () => {
              try {
                const data = await api.get<ExportConfig>("/settings/export");
                const blob = new Blob([JSON.stringify(data, null, 2)], { type: "application/json" });
                const url = URL.createObjectURL(blob);
                const a = document.createElement("a"); a.href = url; a.download = "dockpanel-config.json"; a.click();
                URL.revokeObjectURL(url);
              } catch (err) { setMessage({ text: err instanceof Error ? err.message : "Export failed", type: "error" }); }
            }} className="px-4 py-2 bg-dark-700 text-dark-100 rounded-lg text-sm font-medium hover:bg-dark-600">Export Config</button>
            <label className="px-4 py-2 bg-dark-700 text-dark-100 rounded-lg text-sm font-medium hover:bg-dark-600 cursor-pointer">
              Import Config
              <input type="file" accept=".json" className="hidden" onChange={async (e) => {
                const file = e.target.files?.[0];
                if (!file) return;
                const text = await file.text();
                try {
                  const data = JSON.parse(text);
                  setPendingConfirm({
                    type: "import_config",
                    label: `Import ${Object.keys(data.settings || {}).length} settings? This will overwrite existing values.`,
                    data: { config: data }
                  });
                } catch { setMessage({ text: "Invalid config file", type: "error" }); }
                e.target.value = "";
              }} />
            </label>
          </div>
        </div>
        </>)}

        {/* Feature #9: Disk Cleanup / Desktop Storage, Cache & Auto-Cleanup */}
        {desktop ? (
        <>
        <div className="bg-dark-800 rounded-lg border border-dark-500 p-4 flex flex-wrap items-center justify-between gap-3">
          <div>
            <h3 className="text-xs font-medium text-dark-200 uppercase font-mono tracking-widest">
              Local Modules &amp; Runtimes
            </h3>
            <p className="text-xs text-dark-300 mt-0.5">
              Install, update, repair, or remove PHP branches, MariaDB, Redis, WP-CLI, Composer, Xdebug, mkcert, and cloudflared.
            </p>
          </div>
          <Link
            to="/system?tab=modules"
            className="px-3.5 py-1.5 bg-rust-500 hover:bg-rust-600 text-white rounded-lg text-xs font-medium transition-colors shrink-0"
          >
            Manage all modules &rarr;
          </Link>
        </div>
        <DesktopRedisCard onMessage={setMessage} />
        <DesktopStorageCard
          autoCleanupSafeFiles={autoCleanupSafeFiles}
          autoCleanupDownloadCache={autoCleanupDownloadCache}
          autoCleanupWebviewCache={autoCleanupWebviewCache}
          backupRetentionCount={backupRetentionCount}
          refreshTrigger={storageRefreshTrigger}
          onMessage={setMessage}
          onChangeBackupRetention={async (count) => {
            const prev = backupRetentionCount;
            setBackupRetentionCount(count);
            try {
              await api.put("/settings", { backup_retention_count: String(count) });
              setMessage({ text: "Backup retention policy saved", type: "success" });
            } catch (err) {
              setBackupRetentionCount(prev);
              setMessage({
                text: err instanceof Error ? err.message : "Failed saving backup retention",
                type: "error",
              });
            }
          }}
          onToggleSetting={async (key, next) => {
            const setters: Record<string, (v: boolean) => void> = {
              auto_cleanup_safe_files: setAutoCleanupSafeFiles,
              auto_cleanup_download_cache: setAutoCleanupDownloadCache,
              auto_cleanup_webview_cache: setAutoCleanupWebviewCache,
            };
            const apply = setters[key];
            apply?.(next);
            try {
              await api.put("/settings", { [key]: next ? "true" : "false" });
              setMessage({ text: "Auto-cleanup preference saved", type: "success" });
            } catch (err) {
              apply?.(!next);
              setMessage({
                text: err instanceof Error ? err.message : "Failed saving preference",
                type: "error",
              });
            }
          }}
        />
        <DesktopS3BackupCard onMessage={setMessage} />
        </>
        ) : (<>
        {/* Feature #9: Disk Cleanup */}
        <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
          <div className="px-5 py-3 border-b border-dark-600">
            <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Disk Cleanup</h3>
          </div>
          <div className="p-5 flex items-center justify-between">
            <div>
              <p className="text-sm text-dark-100">Free disk space</p>
              <p className="text-xs text-dark-300 mt-0.5">Clears apt cache, old logs, temp files, dangling Docker images</p>
            </div>
            <button onClick={async () => {
              try {
                const result = await api.post<CleanupResult>("/system/cleanup");
                setMessage({ text: `Cleaned: ${result.cleaned?.join(", ") || "done"}`, type: "success" });
              } catch (e) { setMessage({ text: e instanceof Error ? e.message : "Failed", type: "error" }); }
            }} className="px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600">Clean Up</button>
          </div>
        </div>

        {/* Feature #10: Hostname */}
        <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
          <div className="px-5 py-3 border-b border-dark-600">
            <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Server Hostname</h3>
          </div>
          <div className="p-5">
            <div className="flex gap-2">
              <input type="text" value={hostname} onChange={e => setHostname(e.target.value)}
                placeholder="server.example.com" className="flex-1 px-3 py-2 border border-dark-500 rounded-lg text-sm font-mono focus:ring-2 focus:ring-accent-500 outline-none" />
              <button onClick={async () => {
                try {
                  await api.post("/system/hostname", { hostname });
                  setMessage({ text: "Hostname updated", type: "success" });
                } catch (e) { setMessage({ text: e instanceof Error ? e.message : "Failed", type: "error" }); }
              }} className="px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600 shrink-0">Save</button>
            </div>
            <p className="text-xs text-dark-300 mt-1">Only alphanumeric characters, hyphens, and dots allowed</p>
          </div>
        </div>
        </>)}

        {/* Feature #11: Theme Picker */}
        <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
          <div className="px-5 py-3 border-b border-dark-600">
            <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Appearance</h3>
          </div>
          <div className="p-5 space-y-6">
            {/* Layout selector */}
            <div>
              <p className="text-sm text-dark-100 mb-3">Layout</p>
              <div className="grid grid-cols-3 gap-3">
                {([
                  { id: "command", name: "Sidebar", desc: "Full sidebar, grouped nav",
                    preview: (c: { bg: string; bar: string; accent: string; text: string }) => (
                      <div className="flex gap-1" style={{ height: "44px" }}>
                        <div style={{ background: c.bar, width: "22%", borderRadius: "2px" }} className="flex flex-col gap-0.5 p-1">
                          <div style={{ background: c.accent, height: "2px", width: "80%" }} />
                          <div style={{ background: c.text, height: "1.5px", opacity: 0.4 }} />
                          <div style={{ background: c.text, height: "1.5px", width: "70%", opacity: 0.4 }} />
                          <div style={{ background: c.text, height: "1.5px", width: "85%", opacity: 0.4 }} />
                        </div>
                        <div style={{ width: "78%" }} className="flex flex-col gap-0.5 p-0.5">
                          <div style={{ background: c.bar, height: "14px", borderRadius: "1px" }} />
                          <div style={{ background: c.bar, flex: 1, borderRadius: "1px" }} />
                        </div>
                      </div>
                    )},
                  { id: "glass", name: "Compact", desc: "Collapsible icon sidebar",
                    preview: (c: { bg: string; bar: string; accent: string; text: string }) => (
                      <div className="flex gap-1" style={{ height: "44px" }}>
                        <div style={{ background: c.bar, width: "10%", borderRadius: "2px", opacity: 0.6 }} className="flex flex-col items-center gap-1.5 pt-1.5">
                          <div style={{ background: c.accent, width: "5px", height: "5px", borderRadius: "1px" }} />
                          <div style={{ background: c.text, width: "4px", height: "4px", borderRadius: "1px", opacity: 0.4 }} />
                          <div style={{ background: c.text, width: "4px", height: "4px", borderRadius: "1px", opacity: 0.4 }} />
                        </div>
                        <div style={{ width: "90%" }} className="flex flex-col gap-0.5 p-0.5">
                          <div style={{ background: c.bar, height: "14px", borderRadius: "1px" }} />
                          <div style={{ background: c.bar, flex: 1, borderRadius: "1px" }} />
                        </div>
                      </div>
                    )},
                  { id: "atlas", name: "Topbar", desc: "Horizontal navbar, breadcrumbs",
                    preview: (c: { bg: string; bar: string; accent: string; text: string }) => (
                      <div className="flex flex-col gap-0.5" style={{ height: "44px" }}>
                        <div style={{ background: c.bar, height: "10px", borderRadius: "1px" }} className="flex items-center gap-1 px-1">
                          <div style={{ background: c.accent, width: "8px", height: "3px", borderRadius: "1px" }} />
                          <div style={{ background: c.text, width: "6px", height: "2px", opacity: 0.4 }} />
                          <div style={{ background: c.text, width: "6px", height: "2px", opacity: 0.4 }} />
                          <div style={{ background: c.text, width: "6px", height: "2px", opacity: 0.4 }} />
                        </div>
                        <div style={{ background: c.bar, height: "5px", borderRadius: "1px", opacity: 0.5 }} />
                        <div style={{ background: c.bar, flex: 1, borderRadius: "1px" }} />
                      </div>
                    )},
                ] as const).map(l => {
                  const isActive = currentLayout === l.id;
                  const sw = THEME_SWATCHES.find(s => s.id === currentTheme) ?? DEFAULT_SWATCH;
                  const { accent, bg, bar, text, labelText, mutedText } = sw;
                  return (
                    <button key={l.id} type="button" aria-pressed={isActive} onClick={() => {
                      localStorage.setItem("dp-layout", l.id);
                      document.documentElement.setAttribute("data-layout", l.id);
                      setCurrentLayout(l.id);
                      window.dispatchEvent(new Event("dp-layout-change"));
                    }}
                      className="text-left transition-all duration-150"
                      style={{
                        borderRadius: "8px",
                        border: isActive ? `2px solid ${accent}` : "2px solid transparent",
                        boxShadow: isActive ? `0 0 12px ${accent}33` : "0 0 0 1px var(--color-dark-600)",
                      }}
                    >
                      <div style={{ background: bg, borderRadius: "6px 6px 0 0", overflow: "hidden", padding: "6px" }} aria-hidden="true">
                        {l.preview({ bg, bar, accent, text })}
                      </div>
                      <div style={{ background: bar, borderRadius: "0 0 6px 6px", padding: "6px 10px" }}>
                        <div style={{ color: isActive ? accent : labelText, fontSize: "12px", fontWeight: 600, fontFamily: "'Inter', sans-serif" }}>{l.name}</div>
                        <div style={{ color: mutedText, fontSize: "10px", fontFamily: "'Inter', sans-serif" }}>{l.desc}</div>
                      </div>
                    </button>
                  );
                })}
              </div>
            </div>

            {/* Layout options */}
            <div className="flex gap-6 text-sm">
              <label className="flex items-center gap-2 text-dark-100 cursor-pointer">
                <input type="checkbox"
                  checked={showHeader}
                  onChange={e => {
                    const val = e.target.checked;
                    setShowHeader(val);
                    localStorage.setItem("dp-show-header", val ? "true" : "false");
                    window.dispatchEvent(new Event("dp-layout-options-change"));
                  }}
                />
                Show top header bar
              </label>
              <label className="flex items-center gap-2 text-dark-100 cursor-pointer">
                <input type="checkbox"
                  checked={flatNav}
                  onChange={e => {
                    const val = e.target.checked;
                    setFlatNav(val);
                    localStorage.setItem("dp-flat-nav", val ? "true" : "false");
                    window.dispatchEvent(new Event("dp-layout-options-change"));
                  }}
                />
                Flat navigation (no groups)
              </label>
            </div>

            {/* Theme selector */}
            <div className="space-y-5">
              <p className="text-sm text-dark-100">Color Theme</p>
              {([
                { label: "Dark Themes (8)", items: THEME_SWATCHES.filter(t => t.mode === "dark") },
                { label: "Light Themes (4)", items: THEME_SWATCHES.filter(t => t.mode === "light") },
              ] as const).map(group => (
                <div key={group.label}>
                  <p className="text-xs font-medium text-dark-300 mb-2.5">{group.label}</p>
                  <div className="grid grid-cols-2 sm:grid-cols-4 gap-3">
                    {group.items.map(t => {
                      const active = currentTheme === t.id;
                      return (
                        <button
                          key={t.id}
                          type="button"
                          aria-pressed={active}
                          onClick={() => {
                            // Goes through applyTheme so the layout's LayoutStateContext
                            // re-seeds and updates header cycle order immediately.
                            applyTheme(t.id);
                            setCurrentTheme(t.id);
                          }}
                          className="group text-left transition-all duration-150"
                          style={{
                            borderRadius: "8px",
                            border: active ? `2px solid ${t.accent}` : "2px solid transparent",
                            boxShadow: active ? `0 0 12px ${t.accent}33` : "0 0 0 1px var(--color-dark-600)",
                          }}
                        >
                          {/* Mini preview */}
                          <div style={{ background: t.bg, borderRadius: "6px 6px 0 0", overflow: "hidden" }} className="p-1.5 relative" aria-hidden="true">
                            {active && (
                              <span
                                className="absolute top-1.5 right-1.5 w-4 h-4 rounded-full flex items-center justify-center"
                                style={{ background: t.ctaBg, color: t.ctaText }}
                              >
                                <svg className="w-2.5 h-2.5" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={3}>
                                  <path strokeLinecap="round" strokeLinejoin="round" d="M5 13l4 4L19 7" />
                                </svg>
                              </span>
                            )}
                            <div className="flex gap-1" style={{ height: "54px" }}>
                              {/* Mini sidebar strip */}
                              <div style={{ background: t.sidebar, width: "22%", borderRadius: "3px" }} className="flex flex-col gap-1 p-1">
                                <div style={{ background: t.accent, height: "3px", borderRadius: "1px", width: "80%" }} />
                                <div style={{ background: t.bar, height: "2px", borderRadius: "1px" }} />
                                <div style={{ background: t.bar, height: "2px", borderRadius: "1px", width: "70%" }} />
                                <div style={{ background: t.bar, height: "2px", borderRadius: "1px", width: "85%" }} />
                              </div>
                              {/* Mini main surface */}
                              <div style={{ width: "78%" }} className="flex flex-col gap-1">
                                {/* Top bar */}
                                <div style={{ background: t.card, height: "10px", borderRadius: "2px" }} className="flex items-center justify-between px-1.5">
                                  <div style={{ background: t.text, height: "2px", borderRadius: "1px", width: "42%" }} />
                                  <div style={{ background: t.secondary, width: "5px", height: "5px", borderRadius: "9999px" }} />
                                </div>
                                {/* Cards */}
                                <div className="flex gap-1 flex-1">
                                  <div style={{ background: t.card, borderRadius: "2px", flex: 1 }} className="p-1 flex flex-col justify-between">
                                    <div className="space-y-1">
                                      <div style={{ background: t.text, height: "2px", borderRadius: "1px", width: "72%" }} />
                                      <div style={{ background: t.bar, height: "2px", borderRadius: "1px", width: "50%" }} />
                                    </div>
                                    <div style={{ background: t.ctaBg, height: "4px", borderRadius: "9999px", width: "16px" }} />
                                  </div>
                                  <div style={{ background: t.card, borderRadius: "2px", width: "32%" }} className="p-1 flex flex-col gap-1">
                                    <div style={{ background: t.accent, height: "3px", borderRadius: "1px", width: "55%" }} />
                                    <div style={{ background: t.bar, height: "2px", borderRadius: "1px", width: "80%" }} />
                                  </div>
                                </div>
                              </div>
                            </div>
                          </div>
                          {/* Label */}
                          <div style={{ background: t.sidebar, borderRadius: "0 0 6px 6px", padding: "7px 10px" }}>
                            <div style={{ color: active ? t.accent : t.labelText, fontSize: "12px", fontWeight: 600, fontFamily: "'Inter', sans-serif" }}>{t.name}</div>
                            <div style={{ color: t.mutedText, fontSize: "10px", fontFamily: "'Inter', sans-serif" }}>{t.desc}</div>
                          </div>
                        </button>
                      );
                    })}
                  </div>
                </div>
              ))}
            </div>
          </div>
        </div>
        </>)}

        {/* SMTP Configuration */}
        {tab === "email" && (
        <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
          <div className="px-5 py-3 border-b border-dark-600">
            <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">SMTP Configuration</h3>
            <p className="text-xs text-dark-200 mt-0.5">Configure outgoing email for all sites on this server</p>
          </div>
          <div className="p-5 space-y-4">
            {/* Provider Preset */}
            <div>
              <label htmlFor="smtp-provider" className="block text-sm font-medium text-dark-100 mb-1">Provider</label>
              <select
                id="smtp-provider"
                value={smtpProvider}
                onChange={(e) => applyPreset(e.target.value)}
                className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm bg-dark-800 focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none"
              >
                <option value="custom">Custom SMTP</option>
                <option value="mailgun">Mailgun</option>
                <option value="ses">Amazon SES</option>
                <option value="sendgrid">SendGrid</option>
                <option value="resend">Resend</option>
                <option value="gmail">Gmail</option>
                <option value="outlook">Outlook / Microsoft 365</option>
                <option value="zoho">Zoho Mail</option>
              </select>
            </div>
            <div className="grid grid-cols-1 md:grid-cols-3 gap-4">
              <div>
                <label htmlFor="smtp_host" className="block text-sm font-medium text-dark-100 mb-1">Host</label>
                <input
                  id="smtp_host"
                  type="text"
                  value={smtpHost}
                  onChange={(e) => setSmtpHost(e.target.value)}
                  className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none font-mono"
                  placeholder="smtp.example.com"
                />
              </div>
              <div>
                <label htmlFor="smtp_port" className="block text-sm font-medium text-dark-100 mb-1">Port</label>
                <input
                  id="smtp_port"
                  type="text"
                  value={smtpPort}
                  onChange={(e) => setSmtpPort(e.target.value)}
                  className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none font-mono"
                  placeholder="587"
                />
              </div>
              <div>
                <label htmlFor="smtp-encryption" className="block text-sm font-medium text-dark-100 mb-1">Encryption</label>
                <select
                  id="smtp-encryption"
                  value={smtpEncryption}
                  onChange={(e) => setSmtpEncryption(e.target.value)}
                  className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm bg-dark-800 focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none"
                >
                  <option value="starttls">STARTTLS (port 587)</option>
                  <option value="tls">TLS/SSL (port 465)</option>
                  <option value="none">None (port 25)</option>
                </select>
              </div>
            </div>
            <div className="grid grid-cols-1 md:grid-cols-2 gap-4">
              <div>
                <label htmlFor="smtp_user" className="block text-sm font-medium text-dark-100 mb-1">Username</label>
                <input
                  id="smtp_user"
                  type="text"
                  value={smtpUser}
                  onChange={(e) => setSmtpUser(e.target.value)}
                  className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none"
                  placeholder="user@example.com"
                />
              </div>
              <div>
                <label htmlFor="smtp_pass" className="block text-sm font-medium text-dark-100 mb-1">Password</label>
                <input
                  id="smtp_pass"
                  type="password"
                  value={smtpPass}
                  onChange={(e) => setSmtpPass(e.target.value)}
                  className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none"
                  placeholder="Enter password or API key"
                />
              </div>
            </div>
            <div className="grid grid-cols-1 md:grid-cols-2 gap-4">
              <div>
                <label htmlFor="smtp_from" className="block text-sm font-medium text-dark-100 mb-1">From Address</label>
                <input
                  id="smtp_from"
                  type="text"
                  value={smtpFrom}
                  onChange={(e) => setSmtpFrom(e.target.value)}
                  className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none"
                  placeholder="noreply@example.com"
                />
              </div>
              <div>
                <label htmlFor="smtp_from_name" className="block text-sm font-medium text-dark-100 mb-1">From Name</label>
                <input
                  id="smtp_from_name"
                  type="text"
                  value={smtpFromName}
                  onChange={(e) => setSmtpFromName(e.target.value)}
                  className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none"
                  placeholder="DockPanel"
                />
              </div>
            </div>
            <div className="flex justify-end gap-2">
              <button
                onClick={handleTestEmail}
                disabled={testingEmail || !smtpHost}
                className="px-4 py-2 text-sm font-medium text-dark-100 bg-dark-700 rounded-lg hover:bg-dark-600 disabled:opacity-50"
              >
                {testingEmail ? "Sending..." : "Send Test Email"}
              </button>
              <button
                onClick={saveSMTP}
                disabled={saving === "smtp"}
                className="px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600 disabled:opacity-50"
              >
                {saving === "smtp" ? "Saving..." : "Save"}
              </button>
            </div>
          </div>
        </div>

        )}

        {/* The self-service cards below are SHARED with `pages/Account.tsx`, the
            non-adminOnly door every role can reach. One implementation, two
            callers — a copy here would drift the moment either side changed. */}
        {tab === "account" && (<>
        <TwoFactorCard />

        {/* 2FA Enforcement. The "(admin only)" in this comment was the ONLY
            thing asserting it — no role check existed, so the toggle rendered
            for every account that reached /settings by URL. `PUT /api/settings`
            is `AdminUser`, so it always refused; a control that refuses is a
            broken promise rather than a leak, which is why it survived. */}
        {user?.role === "admin" && (
        <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden mt-4">
          <div className="px-5 py-3 border-b border-dark-600">
            <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">2FA Enforcement</h3>
          </div>
          <div className="p-5 flex items-center justify-between">
            <div>
              <p className="text-sm text-dark-100">Require 2FA for all users</p>
              <p className="text-xs text-dark-300 mt-0.5">Users without 2FA will see a warning banner on every page</p>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={settings.enforce_2fa === "true"}
              aria-label="Enforce 2FA for all users"
              onClick={async () => {
                const newVal = settings.enforce_2fa !== "true";
                try {
                  await api.put("/settings", { enforce_2fa: newVal ? "true" : "false" });
                  setSettings({ ...settings, enforce_2fa: newVal ? "true" : "false" });
                  setMessage({ text: `2FA enforcement ${newVal ? "enabled" : "disabled"}`, type: "success" });
                } catch (e) { setMessage({ text: e instanceof Error ? e.message : "Failed", type: "error" }); }
              }}
              className={`relative w-11 h-6 rounded-full transition-colors shrink-0 ${settings.enforce_2fa === "true" ? "bg-rust-500" : "bg-dark-600"}`}
            >
              <span className={`absolute top-0.5 left-0.5 w-5 h-5 bg-white rounded-full transition-transform ${settings.enforce_2fa === "true" ? "translate-x-5" : ""}`} />
            </button>
          </div>
        </div>
        )}

        <PasskeysCard />

        {/* SSH Keys & Auto-Updates — Security tab (lazy-loaded) */}
        <Suspense
          fallback={
            <div className="space-y-3 py-4" aria-label="Loading security controls">
              <div className="h-6 w-44 bg-dark-700/60 rounded animate-pulse" />
              <div className="h-24 bg-dark-700/60 rounded animate-pulse" />
            </div>
          }
        >
          <SSHKeys />
          <AutoUpdates />
        </Suspense>

        {/* The "Panel IP Whitelist" card that stood here was removed in v2.90.0: it
            wrote a file on the agent host that nothing read, while telling the operator
            "Whitelist saved (N IPs)". The control that actually restricts panel access
            is Panel IP Allowlist, in Security Hardening further down this tab. */}

        <ChangePasswordCard />

        <SessionsCard />

        {/* Revoke every session PANEL-WIDE. Its own copy said "Admin only." and
            nothing enforced it: the row rendered for anyone who reached
            /settings, and only `POST /api/auth/revoke-all` (an `AdminUser`
            route writing a global `sessions_revoked_at`) refused them. A client
            revoking their OWN sessions is `SessionsCard` above; this is the
            different, panel-wide capability, so it stays here and is gated. */}
        {user?.role === "admin" && (
        <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
          <div className="px-5 py-3 border-b border-dark-600">
            <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Panel-Wide Sessions</h3>
          </div>
          <div className="p-5 flex items-center justify-between gap-4">
            <div>
              <p className="text-sm text-dark-100">Revoke every session, panel-wide</p>
              <p className="text-xs text-dark-300 mt-0.5">
                Logs out <span className="text-warn-400">every user of this panel</span>, not just you.
              </p>
            </div>
            <button onClick={() => setPendingConfirm({ type: "revoke_sessions", label: "Revoke all sessions? All users (including you) will be logged out." })}
              className="shrink-0 px-3 py-1.5 bg-danger-500/10 text-danger-400 rounded text-xs font-medium hover:bg-danger-500/20">Revoke All Sessions</button>
          </div>
        </div>
        )}

        <ExportMyDataCard />

        <ApiKeysCard />

        {/* Security Hardening Settings (admin only) */}
        {user?.role === "admin" && (
        <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden mt-4">
          <div className="px-5 py-3 border-b border-dark-600">
            <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Security Hardening</h3>
            <p className="text-xs text-dark-200 mt-0.5">Post-incident security features</p>
          </div>
          <div className="divide-y divide-dark-700">
            {/* Self-Registration */}
            <div className="px-5 py-3 flex items-center justify-between">
              <div>
                <p className="text-sm text-dark-100">Self-Registration</p>
                <p className="text-xs text-dark-400">Allow new users to register accounts</p>
              </div>
              <button
                type="button"
                role="switch"
                aria-checked={settings.self_registration_enabled === "true"}
                aria-label="Self-Registration"
                onClick={async () => {
                const current = settings.self_registration_enabled === "true";
                const newVal = !current;
                try {
                  await api.put("/settings", { self_registration_enabled: newVal ? "true" : "false" });
                  setSettings(prev => ({ ...prev, self_registration_enabled: newVal ? "true" : "false" }));
                  setMessage({ text: `Registration ${newVal ? "enabled" : "disabled"}`, type: "success" });
                } catch (e) { setMessage({ text: e instanceof Error ? e.message : "Failed", type: "error" }); }
              }} className={`relative w-11 h-6 rounded-full transition-colors shrink-0 ${settings.self_registration_enabled === "true" ? "bg-rust-500" : "bg-dark-600"}`}>
                <div className={`absolute top-0.5 w-5 h-5 bg-white rounded-full transition-transform ${settings.self_registration_enabled === "true" ? "translate-x-5.5 left-0.5" : "left-0.5"}`} />
              </button>
            </div>
            {/* OAuth Auto-Registration.
                Surfaced at s275. This setting existed and was writable through
                the settings API, but had NO control anywhere in the panel — so
                an operator could turn Self-Registration off above and still have
                new accounts created by anyone who could reach a configured OAuth
                provider, through a switch they could not see.

                Note the comparison: `!== "false"`, not `=== "true"`. The backend
                default for this key is OPEN (an absent row means allowed), which
                is the opposite of the toggle above it. Rendering it the same way
                would show OFF while the server still said yes — a control that
                lies in the reassuring direction. */}
            <div className="px-5 py-3 flex items-center justify-between">
              <div>
                <p className="text-sm text-dark-100">OAuth Auto-Registration</p>
                <p className="text-xs text-dark-400">Create an account on first OAuth sign-in. Turning Self-Registration off also blocks this.</p>
              </div>
              <button
                type="button"
                role="switch"
                aria-checked={settings.oauth_auto_create !== "false"}
                aria-label="OAuth Auto-Registration"
                onClick={async () => {
                const current = settings.oauth_auto_create !== "false";
                const newVal = !current;
                try {
                  await api.put("/settings", { oauth_auto_create: newVal ? "true" : "false" });
                  setSettings(prev => ({ ...prev, oauth_auto_create: newVal ? "true" : "false" }));
                  setMessage({ text: `OAuth auto-registration ${newVal ? "enabled" : "disabled"}`, type: "success" });
                } catch (e) { setMessage({ text: e instanceof Error ? e.message : "Failed", type: "error" }); }
              }} className={`relative w-11 h-6 rounded-full transition-colors shrink-0 ${settings.oauth_auto_create !== "false" ? "bg-rust-500" : "bg-dark-600"}`}>
                <div className={`absolute top-0.5 w-5 h-5 bg-white rounded-full transition-transform ${settings.oauth_auto_create !== "false" ? "translate-x-5.5 left-0.5" : "left-0.5"}`} />
              </button>
            </div>
            {/* Registration Approval */}
            <div className="px-5 py-3 flex items-center justify-between">
              <div>
                <p className="text-sm text-dark-100">Require Approval for New Users</p>
                <p className="text-xs text-dark-400">New registrations need admin approval before login</p>
              </div>
              <button
                type="button"
                role="switch"
                aria-checked={settings.security_approval_required === "true"}
                aria-label="Require Approval for New Users"
                onClick={async () => {
                const current = settings.security_approval_required === "true";
                const newVal = !current;
                try {
                  await api.put("/settings", { security_approval_required: newVal ? "true" : "false" });
                  setSettings(prev => ({ ...prev, security_approval_required: newVal ? "true" : "false" }));
                  setMessage({ text: `Approval mode ${newVal ? "enabled" : "disabled"}`, type: "success" });
                } catch (e) { setMessage({ text: e instanceof Error ? e.message : "Failed", type: "error" }); }
              }} className={`relative w-11 h-6 rounded-full transition-colors shrink-0 ${settings.security_approval_required === "true" ? "bg-rust-500" : "bg-dark-600"}`}>
                <div className={`absolute top-0.5 w-5 h-5 bg-white rounded-full transition-transform ${settings.security_approval_required === "true" ? "translate-x-5.5 left-0.5" : "left-0.5"}`} />
              </button>
            </div>
            {/* Geo-IP Alerts */}
            <div className="px-5 py-3 flex items-center justify-between">
              <div>
                <p className="text-sm text-dark-100">Geo-IP Login Alerts</p>
                <p className="text-xs text-dark-400">Alert on login from new IPs, VPNs, or datacenters</p>
              </div>
              <button
                type="button"
                role="switch"
                aria-checked={settings.security_geo_alert_enabled !== "false"}
                aria-label="Geo-IP Login Alerts"
                onClick={async () => {
                const current = settings.security_geo_alert_enabled !== "false";
                const newVal = !current;
                try {
                  await api.put("/settings", { security_geo_alert_enabled: newVal ? "true" : "false" });
                  setSettings(prev => ({ ...prev, security_geo_alert_enabled: newVal ? "true" : "false" }));
                  setMessage({ text: `Geo-IP alerts ${newVal ? "enabled" : "disabled"}`, type: "success" });
                } catch (e) { setMessage({ text: e instanceof Error ? e.message : "Failed", type: "error" }); }
              }} className={`relative w-11 h-6 rounded-full transition-colors shrink-0 ${settings.security_geo_alert_enabled !== "false" ? "bg-rust-500" : "bg-dark-600"}`}>
                <div className={`absolute top-0.5 w-5 h-5 bg-white rounded-full transition-transform ${settings.security_geo_alert_enabled !== "false" ? "translate-x-5.5 left-0.5" : "left-0.5"}`} />
              </button>
            </div>
            {/* Session Recording */}
            <div className="px-5 py-3 flex items-center justify-between">
              <div>
                <p className="text-sm text-dark-100">Terminal Session Recording</p>
                <p className="text-xs text-dark-400">Record all terminal sessions for forensic replay</p>
                {/* The toggle is one row in settings, but each server's agent enforces
                    it. An agent older than the gate release ignores the signed claim
                    and records regardless — so without this, switching recording off
                    reports a fleet-wide success that is false for those members. */}
                {recordingLagging.length > 0 && (
                  <p className="text-xs text-warn-400 mt-1">
                    {settings.security_session_recording === "false"
                      ? "Still recording on "
                      : "Not controlled by this toggle on "}
                    {recordingLagging.map((s) => `${s.name} (agent ${s.agent_version})`).join(", ")}
                    {" — update the agent there for this setting to apply."}
                  </p>
                )}
              </div>
              <button
                type="button"
                role="switch"
                aria-checked={settings.security_session_recording !== "false"}
                aria-label="Terminal Session Recording"
                onClick={async () => {
                const current = settings.security_session_recording !== "false";
                const newVal = !current;
                try {
                  await api.put("/settings", { security_session_recording: newVal ? "true" : "false" });
                  setSettings(prev => ({ ...prev, security_session_recording: newVal ? "true" : "false" }));
                  setMessage({ text: `Session recording ${newVal ? "enabled" : "disabled"}`, type: "success" });
                } catch (e) { setMessage({ text: e instanceof Error ? e.message : "Failed", type: "error" }); }
              }} className={`relative w-11 h-6 rounded-full transition-colors shrink-0 ${settings.security_session_recording !== "false" ? "bg-rust-500" : "bg-dark-600"}`}>
                <div className={`absolute top-0.5 w-5 h-5 bg-white rounded-full transition-transform ${settings.security_session_recording !== "false" ? "translate-x-5.5 left-0.5" : "left-0.5"}`} />
              </button>
            </div>
            {/* DB Auto-Backup */}
            <div className="px-5 py-3 flex items-center justify-between">
              <div>
                <p className="text-sm text-dark-100">Panel Database Auto-Backup</p>
                <p className="text-xs text-dark-400">Daily PostgreSQL backup with 7-day retention</p>
              </div>
              <button
                type="button"
                role="switch"
                aria-checked={settings.security_db_backup_enabled !== "false"}
                aria-label="Panel Database Auto-Backup"
                onClick={async () => {
                const current = settings.security_db_backup_enabled !== "false";
                const newVal = !current;
                try {
                  await api.put("/settings", { security_db_backup_enabled: newVal ? "true" : "false" });
                  setSettings(prev => ({ ...prev, security_db_backup_enabled: newVal ? "true" : "false" }));
                  setMessage({ text: `DB auto-backup ${newVal ? "enabled" : "disabled"}`, type: "success" });
                } catch (e) { setMessage({ text: e instanceof Error ? e.message : "Failed", type: "error" }); }
              }} className={`relative w-11 h-6 rounded-full transition-colors shrink-0 ${settings.security_db_backup_enabled !== "false" ? "bg-rust-500" : "bg-dark-600"}`}>
                <div className={`absolute top-0.5 w-5 h-5 bg-white rounded-full transition-transform ${settings.security_db_backup_enabled !== "false" ? "translate-x-5.5 left-0.5" : "left-0.5"}`} />
              </button>
            </div>
            {/* Canary Files */}
            <div className="px-5 py-3">
              <div className="flex items-center justify-between">
                <div>
                  <p className="text-sm text-dark-100">Canary File Monitoring</p>
                  <p className="text-xs text-dark-400">Detect unauthorized filesystem exploration</p>
                </div>
                <button
                  type="button"
                  role="switch"
                  aria-checked={settings.security_canary_enabled !== "false"}
                  aria-label="Canary File Monitoring"
                  onClick={async () => {
                  const current = settings.security_canary_enabled !== "false";
                  const newVal = !current;
                  try {
                    await api.put("/settings", { security_canary_enabled: newVal ? "true" : "false" });
                    setSettings(prev => ({ ...prev, security_canary_enabled: newVal ? "true" : "false" }));
                    setMessage({ text: `Canary monitoring ${newVal ? "enabled" : "disabled"}`, type: "success" });
                  } catch (e) { setMessage({ text: e instanceof Error ? e.message : "Failed", type: "error" }); }
                }} className={`relative w-11 h-6 rounded-full transition-colors shrink-0 ${settings.security_canary_enabled !== "false" ? "bg-rust-500" : "bg-dark-600"}`}>
                  <div className={`absolute top-0.5 w-5 h-5 bg-white rounded-full transition-transform ${settings.security_canary_enabled !== "false" ? "translate-x-5.5 left-0.5" : "left-0.5"}`} />
                </button>
              </div>
              {/* The switch above reports the SETTING. This reports the TRIPWIRE.
                  They were the same control until v2.132.0, and because nothing in
                  the product planted a canary, "on" meant "watching nothing" on
                  every install — an intrusion detector whose only observable
                  behaviour was silence, which is what a working one looks like. */}
              {settings.security_canary_enabled !== "false" && (
                <div className="mt-2.5">
                  {canaryErr ? (
                    <p className="text-xs text-warn-400">Armed state unavailable ({canaryErr}) — this screen cannot confirm anything is being watched.</p>
                  ) : canary ? (
                    <>
                      <div className="flex items-center justify-between gap-3">
                        <p className={`text-xs ${canary.watching === 0 ? "text-danger-400" : "text-dark-300"}`}>
                          {canary.watching === 0
                            ? "NOT ARMED — no canary file is being watched, so no alert can ever fire."
                            : `Watching ${canary.watching} of ${canary.total} canary paths.`}
                        </p>
                        {canary.armable > 0 && (
                          <button
                            disabled={arming}
                            onClick={async () => {
                              setArming(true);
                              try {
                                const r = await api.post<{ armed: number; total: number; refused: { path: string; reason: string }[] }>("/security/canary/arm", {});
                                await loadCanary();
                                // Report the refusals too. The agent endpoint used to
                                // drop them, which is how three of its four paths went
                                // unplanted without anyone being told.
                                setMessage(
                                  r.refused && r.refused.length > 0
                                    ? { text: `Armed ${r.armed} of ${r.total}. Refused: ${r.refused.map(f => `${f.path} (${f.reason})`).join("; ")}`, type: "error" }
                                    : { text: `Armed ${r.armed} of ${r.total} canary files`, type: "success" }
                                );
                              } catch (e) {
                                setMessage({ text: e instanceof Error ? e.message : "Failed to arm canary files", type: "error" });
                              } finally { setArming(false); }
                            }}
                            className="shrink-0 px-2 py-1 rounded text-xs font-medium bg-rust-500/20 text-rust-400 hover:bg-rust-500/30 disabled:opacity-50"
                          >
                            {arming ? "Arming..." : `Arm ${canary.armable} canary file${canary.armable === 1 ? "" : "s"}`}
                          </button>
                        )}
                      </div>
                      <ul className="mt-1.5 space-y-0.5">
                        {canary.paths.map(p => (
                          <li key={p.path} className="text-xs font-mono flex items-baseline gap-2">
                            <span className={
                              p.state === "watching" ? "text-rust-400"
                                : p.state === "masked" ? "text-dark-400"
                                : "text-warn-400"
                            }>{p.state === "watching" ? "watching" : p.state}</span>
                            <span className="text-dark-300">{p.path}</span>
                            {p.detail && <span className="text-dark-400 font-sans">— {p.detail}</span>}
                          </li>
                        ))}
                      </ul>
                    </>
                  ) : (
                    <p className="text-xs text-dark-400">Checking what is armed...</p>
                  )}
                </div>
              )}
            </div>
            {/* Lockdown Threshold */}
            <div className="px-5 py-3 flex items-center justify-between">
              <div>
                <p className="text-sm text-dark-100">Auto-Lockdown Threshold</p>
                <p className="text-xs text-dark-400">Suspicious events before auto-lockdown triggers (default: 5 in 10 min)</p>
              </div>
              <input type="number" min="2" max="50" value={settings.security_lockdown_threshold || "5"}
                onChange={async (e) => {
                  try {
                    await api.put("/settings", { security_lockdown_threshold: e.target.value });
                    setSettings(prev => ({ ...prev, security_lockdown_threshold: e.target.value }));
                    setMessage({ text: "Threshold updated", type: "success" });
                  } catch (err) { setMessage({ text: err instanceof Error ? err.message : "Failed to save", type: "error" }); }
                }}
                className="w-16 px-2 py-1 border border-dark-500 rounded text-sm text-center focus:ring-2 focus:ring-accent-500 outline-none bg-dark-700"
              />
            </div>
            {/* Lockdown window — the other half of the threshold rule. It had no
                control at all until v2.46.0, so the sentence "5 in 10 min" was
                only half adjustable. Default mirrors the server's own (10). */}
            <div className="px-5 py-3 flex items-center justify-between">
              <div>
                <p className="text-sm text-dark-100">Auto-Lockdown Window</p>
                <p className="text-xs text-dark-400">Minutes those suspicious events must fall within (default: 10)</p>
              </div>
              <input type="number" min="1" max="1440" value={settings.security_lockdown_window_minutes || "10"}
                onChange={async (e) => {
                  try {
                    await api.put("/settings", { security_lockdown_window_minutes: e.target.value });
                    setSettings(prev => ({ ...prev, security_lockdown_window_minutes: e.target.value }));
                    setMessage({ text: "Lockdown window updated", type: "success" });
                  } catch (err) { setMessage({ text: err instanceof Error ? err.message : "Failed to save", type: "error" }); }
                }}
                className="w-16 px-2 py-1 border border-dark-500 rounded text-sm text-center focus:ring-2 focus:ring-accent-500 outline-none bg-dark-700"
              />
            </div>
            <div className="px-5 py-3 flex items-center justify-between">
              <div>
                <p className="text-sm text-dark-100">Site Creation Rate Limit</p>
                <p className="text-xs text-dark-400">Max sites one user may create per hour (default: 10, 0 = no limit)</p>
              </div>
              <input type="number" min="0" max="999" value={settings.security_site_rate_limit || "10"}
                onChange={async (e) => {
                  try {
                    await api.put("/settings", { security_site_rate_limit: e.target.value });
                    setSettings(prev => ({ ...prev, security_site_rate_limit: e.target.value }));
                    setMessage({ text: "Rate limit updated", type: "success" });
                  } catch (err) { setMessage({ text: err instanceof Error ? err.message : "Failed to save", type: "error" }); }
                }}
                className="w-16 px-2 py-1 border border-dark-500 rounded text-sm text-center focus:ring-2 focus:ring-accent-500 outline-none bg-dark-700"
              />
            </div>
            {/* Server terminal kill switch. The stored key is INVERTED
                (`server_terminal_disabled`) and the server treats an absent row as
                "not disabled", so the toggle reads `!== "true"` — writing it the
                other way round would draw this OFF on every fresh install while
                the terminal was in fact open. */}
            <div className="px-5 py-3 flex items-center justify-between">
              <div>
                <p className="text-sm text-dark-100">Server Terminal</p>
                <p className="text-xs text-dark-400">Full-server shell for admins. Off leaves per-site terminals working.</p>
              </div>
              <button
                type="button"
                role="switch"
                aria-checked={settings.server_terminal_disabled !== "true"}
                aria-label="Server Terminal"
                onClick={async () => {
                const enabled = settings.server_terminal_disabled !== "true";
                const next = enabled ? "true" : "false";
                try {
                  await api.put("/settings", { server_terminal_disabled: next });
                  setSettings(prev => ({ ...prev, server_terminal_disabled: next }));
                  setMessage({ text: `Server terminal ${enabled ? "disabled" : "enabled"}`, type: "success" });
                } catch (e) { setMessage({ text: e instanceof Error ? e.message : "Failed", type: "error" }); }
              }} className={`relative w-11 h-6 rounded-full transition-colors shrink-0 ${settings.server_terminal_disabled !== "true" ? "bg-rust-500" : "bg-dark-600"}`}>
                <div className={`absolute top-0.5 w-5 h-5 bg-white rounded-full transition-transform ${settings.server_terminal_disabled !== "true" ? "translate-x-5.5 left-0.5" : "left-0.5"}`} />
              </button>
            </div>
            <div className="px-5 py-3">
              <p className="text-sm text-dark-100">Panel IP Allowlist</p>
              <p className="text-xs text-dark-400 mb-2">
                Comma-separated IPs or CIDR ranges that may log in. Empty allows every address.
                Requires your reverse proxy to send <code className="font-mono">X-Real-IP</code>; if it does not,
                a non-empty list locks everyone out and only a database edit restores access.
              </p>
              <div className="flex gap-2">
                <input type="text" value={panelIps} onChange={e => setPanelIps(e.target.value)}
                  placeholder="203.0.113.4, 10.0.0.0/8, 2001:db8::/32"
                  className="flex-1 px-3 py-2 border border-dark-500 rounded-lg text-sm font-mono focus:ring-2 focus:ring-accent-500 outline-none" />
                <button onClick={async () => {
                  try {
                    await api.put("/settings", { allowed_panel_ips: panelIps });
                    setSettings(prev => ({ ...prev, allowed_panel_ips: panelIps }));
                    setMessage({ text: panelIps.trim() ? "IP allowlist saved" : "IP allowlist cleared — all addresses allowed", type: "success" });
                  } catch (e) { setMessage({ text: e instanceof Error ? e.message : "Failed", type: "error" }); }
                }} className="px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600">Save</button>
              </div>
            </div>
          </div>
        </div>
        )}

        {/* Data retention windows. The reader (auto_healer.rs's run_retention_cleanup,
            GAP 67) has existed for a while but had no ALLOWED_KEYS entry and no
            control here — every install was stuck at the hardcoded defaults with no
            way to change them. Found by the first dockpanel loose-ends audit. */}
        {user?.role === "admin" && (
        <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden mt-4">
          <div className="px-5 py-3 border-b border-dark-600">
            <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Data Retention</h3>
            <p className="text-xs text-dark-200 mt-0.5">How long each log/history table keeps rows before the nightly cleanup deletes them.</p>
          </div>
          <div className="divide-y divide-dark-700">
            <div className="px-5 py-3 flex items-center justify-between">
              <div>
                <p className="text-sm text-dark-100">Activity Log</p>
                <p className="text-xs text-dark-400">Days to keep (default: 365)</p>
              </div>
              <input type="number" min="1" max="3650" value={settings.retention_activity_days || "365"}
                onChange={async (e) => {
                  try {
                    await api.put("/settings", { retention_activity_days: e.target.value });
                    setSettings(prev => ({ ...prev, retention_activity_days: e.target.value }));
                    setMessage({ text: "Activity Log retention updated", type: "success" });
                  } catch (err) { setMessage({ text: err instanceof Error ? err.message : "Failed to save", type: "error" }); }
                }}
                className="w-20 px-2 py-1 border border-dark-500 rounded text-sm text-center focus:ring-2 focus:ring-accent-500 outline-none bg-dark-700"
              />
            </div>
            <div className="px-5 py-3 flex items-center justify-between">
              <div>
                <p className="text-sm text-dark-100">System Logs</p>
                <p className="text-xs text-dark-400">Days to keep (default: 30)</p>
              </div>
              <input type="number" min="1" max="3650" value={settings.retention_system_log_days || "30"}
                onChange={async (e) => {
                  try {
                    await api.put("/settings", { retention_system_log_days: e.target.value });
                    setSettings(prev => ({ ...prev, retention_system_log_days: e.target.value }));
                    setMessage({ text: "System Logs retention updated", type: "success" });
                  } catch (err) { setMessage({ text: err instanceof Error ? err.message : "Failed to save", type: "error" }); }
                }}
                className="w-20 px-2 py-1 border border-dark-500 rounded text-sm text-center focus:ring-2 focus:ring-accent-500 outline-none bg-dark-700"
              />
            </div>
            <div className="px-5 py-3 flex items-center justify-between">
              <div>
                <p className="text-sm text-dark-100">Alert History</p>
                <p className="text-xs text-dark-400">Days to keep (default: 90)</p>
              </div>
              <input type="number" min="1" max="3650" value={settings.retention_alert_days || "90"}
                onChange={async (e) => {
                  try {
                    await api.put("/settings", { retention_alert_days: e.target.value });
                    setSettings(prev => ({ ...prev, retention_alert_days: e.target.value }));
                    setMessage({ text: "Alert History retention updated", type: "success" });
                  } catch (err) { setMessage({ text: err instanceof Error ? err.message : "Failed to save", type: "error" }); }
                }}
                className="w-20 px-2 py-1 border border-dark-500 rounded text-sm text-center focus:ring-2 focus:ring-accent-500 outline-none bg-dark-700"
              />
            </div>
            <div className="px-5 py-3 flex items-center justify-between">
              <div>
                <p className="text-sm text-dark-100">Security Scan History</p>
                <p className="text-xs text-dark-400">Days to keep (default: 90)</p>
              </div>
              <input type="number" min="1" max="3650" value={settings.retention_scan_days || "90"}
                onChange={async (e) => {
                  try {
                    await api.put("/settings", { retention_scan_days: e.target.value });
                    setSettings(prev => ({ ...prev, retention_scan_days: e.target.value }));
                    setMessage({ text: "Security Scan History retention updated", type: "success" });
                  } catch (err) { setMessage({ text: err instanceof Error ? err.message : "Failed to save", type: "error" }); }
                }}
                className="w-20 px-2 py-1 border border-dark-500 rounded text-sm text-center focus:ring-2 focus:ring-accent-500 outline-none bg-dark-700"
              />
            </div>
            <div className="px-5 py-3 flex items-center justify-between">
              <div>
                <p className="text-sm text-dark-100">Webhook Delivery Log</p>
                <p className="text-xs text-dark-400">Days to keep (default: 7)</p>
              </div>
              <input type="number" min="1" max="3650" value={settings.retention_webhook_days || "7"}
                onChange={async (e) => {
                  try {
                    await api.put("/settings", { retention_webhook_days: e.target.value });
                    setSettings(prev => ({ ...prev, retention_webhook_days: e.target.value }));
                    setMessage({ text: "Webhook Delivery Log retention updated", type: "success" });
                  } catch (err) { setMessage({ text: err instanceof Error ? err.message : "Failed to save", type: "error" }); }
                }}
                className="w-20 px-2 py-1 border border-dark-500 rounded text-sm text-center focus:ring-2 focus:ring-accent-500 outline-none bg-dark-700"
              />
            </div>
            <div className="px-5 py-3 flex items-center justify-between">
              <div>
                <p className="text-sm text-dark-100">Notification History</p>
                <p className="text-xs text-dark-400">Days to keep (default: 30)</p>
              </div>
              <input type="number" min="1" max="3650" value={settings.retention_notification_days || "30"}
                onChange={async (e) => {
                  try {
                    await api.put("/settings", { retention_notification_days: e.target.value });
                    setSettings(prev => ({ ...prev, retention_notification_days: e.target.value }));
                    setMessage({ text: "Notification History retention updated", type: "success" });
                  } catch (err) { setMessage({ text: err instanceof Error ? err.message : "Failed to save", type: "error" }); }
                }}
                className="w-20 px-2 py-1 border border-dark-500 rounded text-sm text-center focus:ring-2 focus:ring-accent-500 outline-none bg-dark-700"
              />
            </div>
            <div className="px-5 py-3 flex items-center justify-between">
              <div>
                <p className="text-sm text-dark-100">Monitor Check History</p>
                <p className="text-xs text-dark-400">Days to keep (default: 7)</p>
              </div>
              <input type="number" min="1" max="3650" value={settings.retention_monitor_days || "7"}
                onChange={async (e) => {
                  try {
                    await api.put("/settings", { retention_monitor_days: e.target.value });
                    setSettings(prev => ({ ...prev, retention_monitor_days: e.target.value }));
                    setMessage({ text: "Monitor Check History retention updated", type: "success" });
                  } catch (err) { setMessage({ text: err instanceof Error ? err.message : "Failed to save", type: "error" }); }
                }}
                className="w-20 px-2 py-1 border border-dark-500 rounded text-sm text-center focus:ring-2 focus:ring-accent-500 outline-none bg-dark-700"
              />
            </div>
          </div>
        </div>
        )}

        {user?.role === "admin" && (
          <Suspense fallback={null}>
            <CredentialEncryptionCard setMessage={setMessage} />
          </Suspense>
        )}

        {/* OAuth Sign-In Providers.
            The six oauth_*_client_id/_client_secret keys were in ALLOWED_KEYS,
            masked on read, encrypted on write and consumed by routes/oauth.rs —
            every part of the path built except the screen. So the panel's one
            unconfigurable setting was a login door, which s277 had just finished
            putting the IP allowlist and lockdown gates on.

            The redirect URI below is fetched from the server, not composed from
            window.location: it is built from BASE_URL, and a panel reached at an
            address other than its configured one would otherwise print a URI the
            server never sends. */}
        {user?.role === "admin" && (
        <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden mt-4">
          <div className="px-5 py-3 border-b border-dark-600">
            <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">OAuth Sign-In</h3>
            <p className="text-xs text-dark-200 mt-0.5">Let users sign in with an external provider. Each configured provider adds a button to the login page.</p>
          </div>
          {oauthRedirects && !oauthRedirects.base_url_configured && (
            <div className="px-5 py-3 border-b border-dark-600 bg-danger-500/5">
              <p className="text-xs text-danger-400">
                <span className="font-medium">BASE_URL is not set</span> in <code className="font-mono">/etc/dockpanel/api.env</code>.
                Redirect URIs are relative without it and no provider will accept one, so sign-in fails after the operator
                has already registered the app. Set it and restart <code className="font-mono">dockpanel-api</code> before configuring below.
              </p>
            </div>
          )}
          <div className="divide-y divide-dark-700">
            {OAUTH_PROVIDERS.map(p => {
              const creds = oauthCreds[p.id] || { id: "", secret: "" };
              const idSet = creds.id.trim() !== "";
              const secretSet = creds.secret.trim() !== "";
              const status = idSet && secretSet ? "active" : idSet || secretSet ? "incomplete" : "unset";
              const redirect = oauthRedirects?.redirect_uris?.[p.id] || "";
              return (
                <div key={p.id} className="px-5 py-4 space-y-3">
                  <div className="flex items-center justify-between">
                    <div className="flex items-center gap-2">
                      <p className="text-sm text-dark-100">{p.label}</p>
                      <span className={`px-1.5 py-0.5 rounded text-[10px] font-mono uppercase tracking-wider ${
                        status === "active" ? "bg-rust-500/10 text-rust-400"
                        : status === "incomplete" ? "bg-danger-500/10 text-danger-400"
                        : "bg-dark-700 text-dark-400"
                      }`}>
                        {status === "active" ? "Active" : status === "incomplete" ? "Incomplete" : "Not configured"}
                      </span>
                    </div>
                    <a href={p.console} target="_blank" rel="noreferrer" className="text-xs text-rust-400 hover:text-rust-300">
                      {p.label} console →
                    </a>
                  </div>
                  <div className="grid grid-cols-1 md:grid-cols-2 gap-3">
                    <div>
                      <label htmlFor={`oauth-${p.id}-id`} className="block text-xs font-medium text-dark-300 mb-1">Client ID</label>
                      <input
                        id={`oauth-${p.id}-id`}
                        type="text"
                        value={creds.id}
                        onChange={e => setOauthCreds(prev => ({ ...prev, [p.id]: { ...prev[p.id], id: e.target.value } }))}
                        className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm font-mono focus:ring-2 focus:ring-accent-500 outline-none"
                      />
                    </div>
                    <div>
                      <label htmlFor={`oauth-${p.id}-secret`} className="block text-xs font-medium text-dark-300 mb-1">Client Secret</label>
                      <input
                        id={`oauth-${p.id}-secret`}
                        type="password"
                        value={creds.secret}
                        onChange={e => setOauthCreds(prev => ({ ...prev, [p.id]: { ...prev[p.id], secret: e.target.value } }))}
                        className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm font-mono focus:ring-2 focus:ring-accent-500 outline-none"
                      />
                    </div>
                  </div>
                  {redirect && (
                    <div>
                      <p className="text-xs text-dark-400 mb-1">Register this redirect URI at {p.label}:</p>
                      <div className="flex gap-2">
                        <code className="flex-1 px-2 py-1.5 bg-dark-900 rounded text-xs font-mono text-dark-100 break-all">{redirect}</code>
                        <button
                          onClick={() => { navigator.clipboard.writeText(redirect); setCopiedRedirect(p.id); }}
                          className="px-2 py-1 bg-dark-700 rounded text-xs text-dark-200 shrink-0 hover:bg-dark-600"
                        >{copiedRedirect === p.id ? "Copied" : "Copy"}</button>
                      </div>
                    </div>
                  )}
                  <div className="flex justify-end">
                    <button
                      onClick={async () => {
                        const id = creds.id.trim();
                        const secret = creds.secret.trim();
                        // A client ID alone is the trap worth refusing: the public
                        // branding endpoint lists a provider as soon as its
                        // client_id is non-empty, so a half-save puts a working
                        // button on the login page that dead-ends at the callback
                        // with "OAuth not fully configured" — visible to every
                        // logged-out visitor, diagnosable by nobody.
                        if (id && !secret) {
                          setMessage({ text: `${p.label}: a client secret is required — with only a client ID the button appears on the login page and sign-in fails at the callback`, type: "error" });
                          return;
                        }
                        if (!id && secret && secret !== "********") {
                          setMessage({ text: `${p.label}: a client ID is required to use this secret`, type: "error" });
                          return;
                        }
                        const body: Record<string, string> = { [`oauth_${p.id}_client_id`]: id };
                        // The mask means "unchanged" — the backend skips it. Send
                        // the secret only when it is a real new value, and clear
                        // it explicitly when the ID is being removed, so disabling
                        // a provider does not leave its secret behind.
                        if (!id) {
                          body[`oauth_${p.id}_client_secret`] = "";
                        } else if (secret && secret !== "********") {
                          body[`oauth_${p.id}_client_secret`] = secret;
                        }
                        try {
                          await api.put("/settings", body);
                          setSettings(prev => ({ ...prev, ...body }));
                          if (!id) {
                            setOauthCreds(prev => ({ ...prev, [p.id]: { id: "", secret: "" } }));
                            setMessage({ text: `${p.label} sign-in disabled`, type: "success" });
                          } else {
                            setOauthCreds(prev => ({ ...prev, [p.id]: { ...prev[p.id], secret: "********" } }));
                            setMessage({ text: `${p.label} sign-in configured`, type: "success" });
                          }
                        } catch (e) { setMessage({ text: e instanceof Error ? e.message : "Failed", type: "error" }); }
                      }}
                      className="px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600 disabled:opacity-50"
                    >{idSet ? "Save" : "Save / Disable"}</button>
                  </div>
                </div>
              );
            })}
          </div>
        </div>
        )}
        </>)}

        {/* Notification Channels */}
        {tab === "channels" && (<>
        <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
          <div className="px-5 py-3 border-b border-dark-600">
            <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Notification Channels</h3>
            <p className="text-xs text-dark-200 mt-0.5">Where to send alert notifications</p>
          </div>
          <div className="p-5 space-y-4">
            <div className="flex items-center gap-3">
              <input
                type="checkbox"
                id="notify-email"
                checked={notifyEmail}
                onChange={(e) => setNotifyEmail(e.target.checked)}
                className="rounded border-dark-500 text-rust-500 focus:ring-accent-500"
              />
              <label htmlFor="notify-email" className="text-sm text-dark-100">Email notifications</label>
            </div>
            <div>
              <label htmlFor="notify-slack" className="block text-sm font-medium text-dark-100 mb-1">Slack Webhook URL</label>
              <div className="flex gap-2">
                <input
                  id="notify-slack"
                  type="url"
                  value={notifySlackUrl}
                  onChange={(e) => setNotifySlackUrl(e.target.value)}
                  className="flex-1 px-3 py-2 border border-dark-500 rounded-lg text-sm focus:ring-2 focus:ring-accent-500 outline-none font-mono"
                  placeholder="https://hooks.slack.com/services/..."
                />
                <button
                  disabled={!notifySlackUrl || testingWebhook === "slack"}
                  onClick={async () => {
                    setTestingWebhook("slack");
                    setWebhookResult({ type: "", msg: "" });
                    try {
                      await api.post("/settings/test-webhook", { url: notifySlackUrl, service: "slack" });
                      setWebhookResult({ type: "slack-ok", msg: "Sent!" });
                    } catch (e) {
                      setWebhookResult({ type: "slack-err", msg: e instanceof Error ? e.message : "Failed" });
                    } finally {
                      setTestingWebhook(null);
                    }
                  }}
                  className="px-3 py-2 bg-dark-700 text-dark-100 rounded-lg text-xs font-medium hover:bg-dark-600 disabled:opacity-50 shrink-0"
                >
                  {testingWebhook === "slack" ? "Testing..." : "Test"}
                </button>
              </div>
              {webhookResult.type === "slack-ok" && <p className="text-xs text-rust-400 mt-1">{webhookResult.msg}</p>}
              {webhookResult.type === "slack-err" && <p className="text-xs text-danger-400 mt-1">{webhookResult.msg}</p>}
            </div>
            <div>
              <label htmlFor="notify-discord" className="block text-sm font-medium text-dark-100 mb-1">Discord Webhook URL</label>
              <div className="flex gap-2">
                <input
                  id="notify-discord"
                  type="url"
                  value={notifyDiscordUrl}
                  onChange={(e) => setNotifyDiscordUrl(e.target.value)}
                  className="flex-1 px-3 py-2 border border-dark-500 rounded-lg text-sm focus:ring-2 focus:ring-accent-500 outline-none font-mono"
                  placeholder="https://discord.com/api/webhooks/..."
                />
                <button
                  disabled={!notifyDiscordUrl || testingWebhook === "discord"}
                  onClick={async () => {
                    setTestingWebhook("discord");
                    setWebhookResult({ type: "", msg: "" });
                    try {
                      await api.post("/settings/test-webhook", { url: notifyDiscordUrl, service: "discord" });
                      setWebhookResult({ type: "discord-ok", msg: "Sent!" });
                    } catch (e) {
                      setWebhookResult({ type: "discord-err", msg: e instanceof Error ? e.message : "Failed" });
                    } finally {
                      setTestingWebhook(null);
                    }
                  }}
                  className="px-3 py-2 bg-dark-700 text-dark-100 rounded-lg text-xs font-medium hover:bg-dark-600 disabled:opacity-50 shrink-0"
                >
                  {testingWebhook === "discord" ? "Testing..." : "Test"}
                </button>
              </div>
              {webhookResult.type === "discord-ok" && <p className="text-xs text-rust-400 mt-1">{webhookResult.msg}</p>}
              {webhookResult.type === "discord-err" && <p className="text-xs text-danger-400 mt-1">{webhookResult.msg}</p>}
            </div>
            <div>
              <label htmlFor="notify-pagerduty" className="block text-sm font-medium text-dark-100 mb-1">PagerDuty Integration Key</label>
              <input
                id="notify-pagerduty"
                type="text"
                value={notifyPagerdutyKey}
                onChange={(e) => setNotifyPagerdutyKey(e.target.value)}
                className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm focus:ring-2 focus:ring-accent-500 outline-none font-mono"
                placeholder="Integration key from PagerDuty service"
              />
              <p className="text-xs text-dark-300 mt-1">Events API v2 integration key. Get it from PagerDuty &gt; Services &gt; Integrations.</p>
            </div>
            {/* Escalation policy — attached through its own admin-only endpoint, so it
                applies the moment it is picked rather than waiting on Save below. */}
            <div className="bg-dark-800 rounded-lg border border-dark-600 p-5 space-y-2">
              <label htmlFor="escalation-policy" className="block text-sm font-medium text-dark-100">Escalation Policy</label>
              <select
                id="escalation-policy"
                value={escalationPolicyId}
                disabled={!alertRuleId}
                onChange={async (e) => {
                  const next = e.target.value;
                  const previous = escalationPolicyId;
                  setEscalationPolicyId(next);
                  try {
                    await api.put(`/alert-rules/${alertRuleId}/escalation-policy`, { policy_id: next || null });
                    setMessage({ text: next ? "Escalation policy attached" : "Escalation policy removed", type: "success" });
                  } catch (err) {
                    // Put the picker back where it was — leaving it showing a policy the
                    // rule does not carry is the same lie this release is about.
                    setEscalationPolicyId(previous);
                    setMessage({ text: err instanceof Error ? err.message : "Failed to attach policy", type: "error" });
                  }
                }}
                className="w-full px-3 py-2 bg-dark-900 border border-dark-500 rounded-lg text-sm text-dark-50 outline-none disabled:opacity-50"
              >
                <option value="">No escalation (default cadence)</option>
                {escalationPolicies.map(p => <option key={p.id} value={p.id}>{p.name}</option>)}
              </select>
              <p className="text-xs text-dark-300">
                {!alertRuleId
                  ? "Save your notification settings once to create an alert rule, then choose a policy."
                  : escalationPolicies.length === 0
                    ? "No policies yet — build one on the Alerts page under Escalation."
                    : "Unacknowledged alerts follow this chain instead of the built-in reminder cadence, then keep re-paging its last step every 30 minutes until acknowledged."}
              </p>
            </div>
            {/* Alert Behaviour — one row per type, Record and Notify side by side.
                These are two different switches and were previously two different
                shapes: a checkbox grid for muting, and nothing at all for the
                record columns, which were reachable only through Export/Import
                Config. A single row per type is what makes the difference
                legible — the alternative on the table was a second grid beside
                the first, one meaning "don't page me" and the other "don't
                record it".
                Both columns read positively: ticked = it happens. The mute grid
                this replaces was inverted (ticked = suppressed), which could not
                survive sitting next to a Record column without misreading. */}
            <div className="bg-dark-800 rounded-lg border border-dark-600 p-5 space-y-3">
              <h3 className="text-sm font-medium text-dark-100 font-mono">Alert Behaviour</h3>
              <p className="text-xs text-dark-400">
                <span className="text-dark-200">Record</span> keeps the alert inside the panel — the alert row, the
                bell, and any status-page incident. Switched off, the event is never created at all.{" "}
                <span className="text-dark-200">Notify</span> governs only the external send — Slack, Discord,
                PagerDuty, webhooks. Switched off, the alert is still recorded; you just are not paged for it.
              </p>
              <div className="overflow-x-auto">
                <table className="w-full text-sm">
                  <thead>
                    <tr className="text-xs font-mono uppercase tracking-widest text-dark-400">
                      <th className="text-left font-normal py-2">Type</th>
                      <th className="text-center font-normal py-2 w-24">Record</th>
                      <th className="text-center font-normal py-2 w-24">Notify</th>
                    </tr>
                  </thead>
                  <tbody>
                    {SUPPRESSIBLE_ALERT_TYPES.map(({ key, label }) => {
                      const column = RECORD_COLUMN_BY_TYPE[key];
                      const recorded = column === "alert_gpu" ? gpuAlertEnabled : column ? recordTypes[column] : true;
                      return (
                        <tr key={key} className="border-t border-dark-700">
                          <td className="py-2 text-dark-200">{label}</td>
                          <td className="py-2 text-center">
                            {column ? (
                              <input
                                type="checkbox"
                                aria-label={`Record ${label} alerts`}
                                checked={recorded}
                                onChange={e => {
                                  if (column === "alert_gpu") setGpuAlertEnabled(e.target.checked);
                                  else setRecordTypes({ ...recordTypes, [column]: e.target.checked });
                                }}
                                className="rounded border-dark-500 bg-dark-900 text-rust-500 focus:ring-rust-500"
                              />
                            ) : (
                              <span className="text-dark-400" title="Always recorded — this type has no record switch">&mdash;</span>
                            )}
                          </td>
                          <td className="py-2 text-center">
                            <input
                              type="checkbox"
                              aria-label={`Notify externally for ${label} alerts`}
                              checked={!mutedTypes.includes(key)}
                              onChange={e => setMutedTypes(
                                e.target.checked ? mutedTypes.filter(t => t !== key) : [...mutedTypes, key]
                              )}
                              className="rounded border-dark-500 bg-dark-900 text-rust-500 focus:ring-rust-500"
                            />
                          </td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              </div>
              <p className="text-xs text-dark-400">
                &mdash; means the type is always recorded and has no switch. The three GPU rows share a single
                switch, the same one the GPU card below uses.
              </p>
            </div>
            {/* GPU Alert Thresholds */}
            <div className="bg-dark-800 rounded-lg border border-dark-600 p-5 space-y-4">
              <div className="flex items-center justify-between">
                <div>
                  <h3 className="text-sm font-medium text-dark-100 font-mono">GPU Alert Thresholds</h3>
                  <p className="text-xs text-dark-400 mt-0.5">Configure when GPU alerts fire. Only applies to servers with NVIDIA GPUs. The Enabled box is the same switch as the three GPU rows in the grid above &mdash; one value, shown in both places.</p>
                </div>
                <label className="flex items-center gap-2 text-sm text-dark-200 cursor-pointer">
                  <input type="checkbox" checked={gpuAlertEnabled} onChange={e => setGpuAlertEnabled(e.target.checked)}
                    className="rounded border-dark-500 bg-dark-900 text-rust-500 focus:ring-rust-500" />
                  Enabled
                </label>
              </div>
              {gpuAlertEnabled && (
                <div className="grid grid-cols-1 sm:grid-cols-2 gap-4">
                  <div>
                    <label htmlFor="dp-settings-3" className="block text-xs font-mono text-dark-300 uppercase tracking-widest mb-1">Utilization threshold</label>
                    <div className="flex items-center gap-2">
                      <input id="dp-settings-3" type="range" min="50" max="100" value={gpuUtilThreshold} onChange={e => setGpuUtilThreshold(Number(e.target.value))}
                        className="flex-1 accent-rust-500" />
                      <span className="text-sm text-dark-100 font-mono w-12 text-right">{gpuUtilThreshold}%</span>
                    </div>
                  </div>
                  <div>
                    <label htmlFor="dp-settings-4" className="block text-xs font-mono text-dark-300 uppercase tracking-widest mb-1">Utilization duration</label>
                    <div className="flex items-center gap-2">
                      <input id="dp-settings-4" type="range" min="1" max="30" value={gpuUtilDuration} onChange={e => setGpuUtilDuration(Number(e.target.value))}
                        className="flex-1 accent-rust-500" />
                      <span className="text-sm text-dark-100 font-mono w-16 text-right">{gpuUtilDuration} min</span>
                    </div>
                  </div>
                  <div>
                    <label htmlFor="dp-settings-5" className="block text-xs font-mono text-dark-300 uppercase tracking-widest mb-1">Temperature threshold</label>
                    <div className="flex items-center gap-2">
                      <input id="dp-settings-5" type="range" min="60" max="110" value={gpuTempThreshold} onChange={e => setGpuTempThreshold(Number(e.target.value))}
                        className="flex-1 accent-rust-500" />
                      <span className="text-sm text-dark-100 font-mono w-12 text-right">{gpuTempThreshold}°C</span>
                    </div>
                  </div>
                  <div>
                    <label htmlFor="dp-settings-6" className="block text-xs font-mono text-dark-300 uppercase tracking-widest mb-1">VRAM threshold</label>
                    <div className="flex items-center gap-2">
                      <input id="dp-settings-6" type="range" min="50" max="100" value={gpuVramThreshold} onChange={e => setGpuVramThreshold(Number(e.target.value))}
                        className="flex-1 accent-rust-500" />
                      <span className="text-sm text-dark-100 font-mono w-12 text-right">{gpuVramThreshold}%</span>
                    </div>
                  </div>
                </div>
              )}
            </div>
            <div className="flex justify-end">
              <button
                onClick={async () => {
                  setSaving("notify");
                  setMessage({ text: "", type: "" });
                  try {
                    // Send the field exactly as the operator left it, empty included.
                    // Substituting a null for an empty box made clearing a destination
                    // impossible: the handler COALESCEs a null onto the stored value, so
                    // the old webhook survived, alerts kept being posted to it, and the
                    // save still answered "Notification channels saved". An empty string
                    // is the safe sentinel at both ends — the SSRF validators skip a
                    // blank field rather than rejecting it, and every sender guards on
                    // the value being non-empty before it delivers.
                    await api.put("/alert-rules", {
                      notify_email: notifyEmail,
                      notify_slack_url: notifySlackUrl,
                      notify_discord_url: notifyDiscordUrl,
                      notify_pagerduty_key: notifyPagerdutyKey,
                      muted_types: mutedTypes.join(','),
                      // Explicit booleans, never omitted: upsert_rules COALESCEs
                      // a null onto the stored value, so a missing field would
                      // make switching a type OFF silently impossible.
                      alert_cpu: recordTypes.alert_cpu,
                      alert_memory: recordTypes.alert_memory,
                      alert_disk: recordTypes.alert_disk,
                      alert_offline: recordTypes.alert_offline,
                      alert_backup_failure: recordTypes.alert_backup_failure,
                      alert_ssl_expiry: recordTypes.alert_ssl_expiry,
                      alert_service_health: recordTypes.alert_service_health,
                      alert_gpu: gpuAlertEnabled,
                      gpu_util_threshold: gpuUtilThreshold,
                      gpu_util_duration: gpuUtilDuration,
                      gpu_temp_threshold: gpuTempThreshold,
                      gpu_vram_threshold: gpuVramThreshold,
                    });
                    setMessage({ text: "Notification channels saved", type: "success" });
                    // Re-read so the escalation picker learns the rule id on the first
                    // save, when the row is created rather than updated.
                    await loadNotifyChannels();
                  } catch (e) {
                    setMessage({ text: e instanceof Error ? e.message : "Failed", type: "error" });
                  } finally {
                    setSaving(null);
                  }
                }}
                disabled={saving === "notify"}
                className="px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600 disabled:opacity-50"
              >
                {saving === "notify" ? "Saving..." : "Save"}
              </button>
            </div>
          </div>
        </div>

        {/* An "Additional Settings" card lived here until v2.46.0 with two inputs:
            an email footer "appended to notification emails" and an events webhook
            that "receives POST for site.create, app.deploy, security.scan". Both
            saved successfully and neither was ever read — no code appends the
            footer, and nothing POSTs anywhere. Removed rather than left lying;
            they come back with the code that honours them. */}

        {/* Notification Templates (Gap #70).
            The mirror image of the card removed above: these four keys ARE read
            — services/notifications.rs::format_message looks up
            notif_template_{channel} on every alert and substitutes into it — and
            had no control, so the feature existed only for whoever could reach
            the settings API by hand. */}
        {user?.role === "admin" && (
        <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden mt-4">
          <div className="px-5 py-3 border-b border-dark-600">
            <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Notification Templates</h3>
            <p className="text-xs text-dark-200 mt-0.5">Custom message format per channel. Leave a field empty to use the built-in format.</p>
          </div>
          <div className="p-5 space-y-4">
            <div className="flex items-center gap-2 flex-wrap">
              <span className="text-xs text-dark-400">Placeholders:</span>
              {NOTIF_PLACEHOLDERS.map(ph => (
                <code key={ph} className="px-1.5 py-0.5 bg-dark-900 rounded text-xs font-mono text-rust-400">{ph}</code>
              ))}
              <span className="text-xs text-dark-400">— anything else is sent literally.</span>
            </div>
            {NOTIF_CHANNELS.map(c => (
              <div key={c.id}>
                <label htmlFor={`notif-tmpl-${c.id}`} className="block text-sm font-medium text-dark-100 mb-1">{c.label}</label>
                <p className="text-xs text-dark-400 mb-1">{c.hint}</p>
                <textarea
                  id={`notif-tmpl-${c.id}`}
                  rows={c.rows}
                  value={notifTemplates[c.id] || ""}
                  onChange={e => setNotifTemplates(prev => ({ ...prev, [c.id]: e.target.value }))}
                  placeholder="Leave empty for the default format"
                  className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm font-mono focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none"
                />
              </div>
            ))}
            <div className="flex justify-end">
              <button
                onClick={async () => {
                  setSaving("templates");
                  try {
                    const body = Object.fromEntries(
                      NOTIF_CHANNELS.map(c => [`notif_template_${c.id}`, notifTemplates[c.id] || ""])
                    );
                    await api.put("/settings", body);
                    setSettings(prev => ({ ...prev, ...body }));
                    setMessage({ text: "Notification templates saved", type: "success" });
                  } catch (e) {
                    setMessage({ text: e instanceof Error ? e.message : "Failed", type: "error" });
                  } finally {
                    setSaving(null);
                  }
                }}
                disabled={saving === "templates"}
                className="px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600 disabled:opacity-50"
              >{saving === "templates" ? "Saving..." : "Save Templates"}</button>
            </div>
          </div>
        </div>
        )}
        </>)}

        {/* Services tab: Desktop Runtimes on Windows, Service Installers on Server */}
        {tab === "services" && (<>
        {desktop ? (
        <div className="space-y-6">
          <div className="bg-dark-800 rounded-lg border border-dark-500 p-4 flex flex-wrap items-center justify-between gap-3">
            <div>
              <div className="flex items-center gap-1.5">
                <h3 className="text-xs font-medium text-dark-200 uppercase font-mono tracking-widest">Modules &amp; Runtimes</h3>
                <MetricInfoTip
                  label="Unified Modules & Runtimes"
                  description="Check upstream releases and install, update, or remove PHP patches, MariaDB, Redis, Xdebug, Cloudflared, mkcert, WP-CLI, Composer, and Adminer."
                />
              </div>
              <p className="text-xs text-dark-300 mt-0.5">
                Keep local PHP branches, MariaDB, Redis, WP-CLI, Composer, Xdebug, Cloudflared, mkcert, and Adminer up to date.
              </p>
            </div>
            <Link
              to="/system?tab=modules"
              className="px-3.5 py-1.5 bg-rust-500 hover:bg-rust-600 text-white rounded-lg text-xs font-medium transition-colors shrink-0"
            >
              Manage all modules &rarr;
            </Link>
          </div>

          <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
            <div className="px-5 py-3 border-b border-dark-600">
              <div className="flex items-center gap-1.5">
                <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">PHP Runtimes &amp; Installer</h3>
                <MetricInfoTip
                  label="Dynamic PHP Discovery"
                  description="Discovers live Windows PHP builds directly from windows.php.net so you are never locked to shipped versions."
                  ctaLabel="Manage all modules"
                  ctaTo="/system?tab=modules"
                />
              </div>
              <p className="text-xs text-dark-200 mt-0.5">Check available Windows PHP versions, install new ones with live logs, or set your default version for new sites</p>
            </div>
            <div className="p-5 space-y-3">
              <PhpVersionPicker
                value={defaultPhp}
                canInstall={true}
                onChange={(ver, ready) => {
                  const prevPhp = defaultPhp;
                  setDefaultPhp(ver);
                  if (ready) {
                    api.put("/settings", { default_php_version: ver })
                      .then(() => setMessage({ text: `Default PHP version set to PHP ${ver}`, type: "success" }))
                      .catch((e) => {
                        setDefaultPhp(prevPhp);
                        setMessage({
                          text: e instanceof Error ? e.message : "Failed to update default PHP version",
                          type: "error",
                        });
                      });
                  }
                }}
              />
            </div>
          </div>

          <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
            <div className="px-5 py-3 border-b border-dark-600 flex items-center justify-between gap-3 flex-wrap">
              <div>
                <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Background Mode & App Updates</h3>
                <p className="text-xs text-dark-200 mt-0.5">System tray behavior, Windows startup, and release updates</p>
              </div>
              <span className="text-xs font-mono text-dark-300">
                {desktopUpdateInfo?.current_version ? `v${desktopUpdateInfo.current_version}` : "Desktop"}
              </span>
            </div>
            <div className="p-5 space-y-4">
              <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
                <label className="border border-dark-500 bg-dark-900/50 p-4 rounded-lg flex items-center justify-between gap-3 cursor-pointer">
                  <div>
                    <div className="text-sm font-medium text-dark-50">Minimize to System Tray</div>
                    <p className="text-[11px] text-dark-300 mt-0.5">Keep local sites, MariaDB, and Mail Catcher running when window is closed</p>
                  </div>
                  <input
                    type="checkbox"
                    aria-label="Minimize to system tray when closed"
                    checked={minimizeToTray}
                    onChange={async (e) => {
                      const next = e.target.checked;
                      setMinimizeToTray(next);
                      try {
                        await api.put("/settings", { minimize_to_tray: next ? "true" : "false" });
                        setMessage({ text: next ? "Minimize to system tray enabled" : "Closing window will quit DockPanel Desktop", type: "success" });
                      } catch (err) {
                        setMinimizeToTray(!next);
                        setMessage({ text: err instanceof Error ? err.message : "Failed saving preference", type: "error" });
                      }
                    }}
                    className="h-4 w-4 accent-rust-500"
                  />
                </label>
                <label className="border border-dark-500 bg-dark-900/50 p-4 rounded-lg flex items-center justify-between gap-3 cursor-pointer">
                  <div>
                    <div className="text-sm font-medium text-dark-50">Launch at Windows Startup</div>
                    <p className="text-[11px] text-dark-300 mt-0.5">Automatically start DockPanel Desktop when signing in to Windows</p>
                  </div>
                  <input
                    type="checkbox"
                    aria-label="Launch DockPanel Desktop at Windows startup"
                    checked={launchAtStartup}
                    onChange={async (e) => {
                      const next = e.target.checked;
                      setLaunchAtStartup(next);
                      try {
                        await api.put("/settings", { launch_at_startup: next ? "true" : "false" });
                        setMessage({ text: next ? "Added DockPanel Desktop to Windows startup" : "Removed from Windows startup", type: "success" });
                      } catch (err) {
                        setLaunchAtStartup(!next);
                        setMessage({ text: err instanceof Error ? err.message : "Failed updating Windows startup", type: "error" });
                      }
                    }}
                    className="h-4 w-4 accent-rust-500"
                  />
                </label>
              </div>
              <div className="border border-dark-500 bg-dark-900/50 p-4 rounded-lg flex items-center justify-between gap-3 flex-wrap">
                <div>
                  <div className="text-sm font-medium text-dark-50">
                    {desktopUpdateInfo?.update_available && desktopUpdateInfo.update_available_version
                      ? `Update Available: v${desktopUpdateInfo.update_available_version}`
                      : "DockPanel Desktop Updates"}
                  </div>
                  <p className="text-[11px] text-dark-300 mt-0.5">
                    {desktopUpdateInfo?.check_error
                      ? `Could not reach GitHub Releases (${desktopUpdateInfo.check_error})`
                      : desktopUpdateInfo?.update_available
                      ? "SHA-256 verified Windows installer ready to download and launch."
                      : `Up to date${desktopUpdateInfo?.current_version ? ` (v${desktopUpdateInfo.current_version})` : ""}`}
                  </p>
                </div>
                <div className="flex items-center gap-2">
                  <button
                    type="button"
                    disabled={checkingDesktopUpdate}
                    onClick={async () => {
                      setCheckingDesktopUpdate(true);
                      try {
                        const info = await api.get<typeof desktopUpdateInfo>("/telemetry/update-status?force=1");
                        setDesktopUpdateInfo(info);
                        if (info?.update_available) {
                          setMessage({ text: `DockPanel Desktop v${info.update_available_version} is available`, type: "success" });
                        } else if (!info?.check_error) {
                          setMessage({ text: `You are running the latest version${info?.current_version ? ` (v${info.current_version})` : ""}`, type: "success" });
                        }
                      } catch (e) {
                        setMessage({ text: e instanceof Error ? e.message : "Update check failed", type: "error" });
                      } finally {
                        setCheckingDesktopUpdate(false);
                      }
                    }}
                    className="px-3 py-1.5 bg-dark-700 hover:bg-dark-600 text-dark-100 rounded-lg text-xs font-medium disabled:opacity-50"
                  >
                    {checkingDesktopUpdate ? "Checking..." : "Check for Updates"}
                  </button>
                  {desktopUpdateInfo?.update_available && (
                    <button
                      type="button"
                      disabled={installingDesktopUpdate}
                      onClick={async () => {
                        setInstallingDesktopUpdate(true);
                        try {
                          await api.post("/desktop/update/install", {});
                          setMessage({ text: "Installer downloaded, verified, and launched.", type: "success" });
                        } catch (e) {
                          setMessage({ text: e instanceof Error ? e.message : "Failed installing update", type: "error" });
                        } finally {
                          setInstallingDesktopUpdate(false);
                        }
                      }}
                      className="px-3 py-1.5 bg-rust-500 hover:bg-rust-600 text-white rounded-lg text-xs font-medium disabled:opacity-50"
                    >
                      {installingDesktopUpdate ? "Downloading..." : "Download & Install"}
                    </button>
                  )}
                </div>
              </div>
            </div>
          </div>

          <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
            <div className="px-5 py-3 border-b border-dark-600">
              <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Local Windows Services</h3>
              <p className="text-xs text-dark-200 mt-0.5">Background components managed by DockPanel Desktop</p>
            </div>
            <div className="p-5 grid grid-cols-1 sm:grid-cols-2 gap-3">
              <div className="border border-dark-500 bg-dark-900/50 p-4 rounded-lg flex items-center justify-between">
                <div>
                  <div className="text-sm font-medium text-dark-50">DockPanel Host Helper</div>
                  <p className="text-[11px] text-dark-300 mt-0.5">Syncs local .test / .local domains to Windows hosts without UAC prompts</p>
                </div>
                <span className={`px-2 py-0.5 rounded-full text-[10px] font-medium ${desktopSvcStatus?.host_helper?.installed ? "bg-rust-500/15 text-rust-400" : "bg-warn-500/15 text-warn-400"}`}>
                  {desktopSvcStatus?.host_helper?.installed ? "Installed" : "Checking"}
                </span>
              </div>
              <div className="border border-dark-500 bg-dark-900/50 p-4 rounded-lg flex items-center justify-between">
                <div>
                  <div className="text-sm font-medium text-dark-50">Local PHP Engine</div>
                  <p className="text-[11px] text-dark-300 mt-0.5">
                    {desktopSvcStatus?.php?.installed ? `Active (${desktopSvcStatus.php.version ? `PHP ${desktopSvcStatus.php.version}` : "Ready"})` : "No PHP binary installed yet"}
                  </p>
                </div>
                <span className={`px-2 py-0.5 rounded-full text-[10px] font-medium ${desktopSvcStatus?.php?.installed ? "bg-rust-500/15 text-rust-400" : "bg-danger-500/15 text-danger-400"}`}>
                  {desktopSvcStatus?.php?.installed ? "Running" : "Missing"}
                </span>
              </div>
              <div className="border border-dark-500 bg-dark-900/50 p-4 rounded-lg flex items-center justify-between sm:col-span-2 gap-3 flex-wrap">
                <div>
                  <div className="text-sm font-medium text-dark-50">Local MariaDB (Open-Source MySQL Server)</div>
                  <p className="text-[11px] text-dark-300 mt-0.5">
                    {desktopSvcStatus?.mariadb?.installed
                      ? desktopSvcStatus.mariadb.running
                        ? `Running locally on 127.0.0.1:${desktopSvcStatus.mariadb.port ?? 3306}`
                        : "Installed locally (stopped)"
                      : "Optional portable MySQL-compatible server for WordPress & PHP apps"}
                  </p>
                </div>
                <div className="flex items-center gap-2">
                  {desktopSvcStatus?.mariadb?.installed ? (
                    desktopSvcStatus.mariadb.running ? (
                      <button
                        type="button"
                        disabled={stoppingMariadb}
                        onClick={async () => {
                          setStoppingMariadb(true);
                          try {
                            await api.post("/mariadb/stop", {});
                            api.get<typeof desktopSvcStatus>("/services/install-status").then(setDesktopSvcStatus).catch(() => {});
                            setMessage({ text: "MariaDB stopped", type: "success" });
                          } catch (e) {
                            setMessage({
                              text: e instanceof Error ? e.message : "Failed to stop MariaDB",
                              type: "error",
                            });
                          } finally {
                            setStoppingMariadb(false);
                          }
                        }}
                        className="px-3 py-1.5 bg-dark-700 hover:bg-dark-600 text-dark-100 rounded-lg text-xs font-medium disabled:opacity-50"
                      >
                        {stoppingMariadb ? "Stopping..." : "Stop"}
                      </button>
                    ) : (
                      <button
                        type="button"
                        onClick={async () => {
                          try {
                            const r = await api.post<{ port?: number }>("/mariadb/start", {});
                            api.get<typeof desktopSvcStatus>("/services/install-status").then(setDesktopSvcStatus).catch(() => {});
                            setMessage({ text: `MariaDB started on 127.0.0.1:${r?.port ?? 3306}`, type: "success" });
                          } catch (e) {
                            setMessage({ text: e instanceof Error ? e.message : "Failed to start MariaDB", type: "error" });
                          }
                        }}
                        className="px-3 py-1.5 bg-rust-500 hover:bg-rust-600 text-white rounded-lg text-xs font-medium"
                      >
                        Start MariaDB
                      </button>
                    )
                  ) : (
                    <button
                      type="button"
                      disabled={!!mariadbInstallId}
                      onClick={async () => {
                        try {
                          const r = await api.post<{ install_id?: string }>("/mariadb/install", {});
                          if (r?.install_id) setMariadbInstallId(r.install_id);
                        } catch (e) {
                          setMessage({ text: e instanceof Error ? e.message : "MariaDB install failed", type: "error" });
                        }
                      }}
                      className="px-3 py-1.5 bg-rust-500 hover:bg-rust-600 text-white rounded-lg text-xs font-medium disabled:opacity-50"
                    >
                      {mariadbInstallId ? "Installing..." : "Install MariaDB"}
                    </button>
                  )}
                </div>
              </div>
            </div>
            {mariadbInstallId && (
              <div className="px-5 pb-5">
                <ProvisionLog
                  sseUrl={`/api/services/install/${mariadbInstallId}/log`}
                  title="Installing portable MariaDB Server..."
                  onComplete={() => {
                    setMariadbInstallId(null);
                    api.get<typeof desktopSvcStatus>("/services/install-status").then(setDesktopSvcStatus).catch(() => {});
                  }}
                />
              </div>
            )}
          </div>

          <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
            <div className="px-5 py-3 border-b border-dark-600">
              <div className="flex items-center gap-1.5">
                <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Site Router Port</h3>
                <MetricInfoTip
                  label="Local Site Router"
                  description="Routes .test and .local domains to your PHP workers and static roots. Port 80 gives clean URLs without a port number; if another app holds port 80, DockPanel automatically falls back to an available port."
                />
              </div>
              <p className="text-xs text-dark-200 mt-0.5">Port used to serve local .test / .local websites</p>
            </div>
            <div className="p-5 flex flex-wrap items-center justify-between gap-3">
              <div>
                <p className="text-sm text-dark-50 font-mono">
                  Active Port: <span className="text-rust-400 font-semibold">{desktopPortInfo?.active_port ?? 80}</span>
                  {desktopPortInfo?.in_use && desktopPortInfo.preferred_port !== desktopPortInfo.active_port && (
                    <span className="ml-2 text-xs text-warn-400">
                      (Port {desktopPortInfo.preferred_port} used by {desktopPortInfo.display_name || desktopPortInfo.process_name || "another app"})
                    </span>
                  )}
                </p>
                <p className="text-xs text-dark-300 mt-0.5">
                  Switch between port 80 and fallback ports (8080, 8443, 3000) without restarting DockPanel.
                </p>
              </div>
              <div className="flex items-center gap-2">
                {[80, 8080, 8443, 3000].map((p) => (
                  <button
                    key={p}
                    type="button"
                    onClick={async () => {
                      try {
                        const res = await api.post<{ success?: boolean; active_port?: number; message?: string }>("/system/ports/resolve", { action: "use_port", port: p });
                        if (res?.success === false) {
                          setMessage({ text: res.message || `Port ${p} is unavailable`, type: "error" });
                          return;
                        }
                        const updatedPort = res?.active_port ?? p;
                        setDesktopPortInfo((prev) => prev ? { ...prev, active_port: updatedPort } : { preferred_port: 80, active_port: updatedPort, in_use: false });
                        setMessage({ text: `Site router switched to port ${updatedPort}`, type: "success" });
                      } catch (e) {
                        setMessage({ text: e instanceof Error ? e.message : "Failed to switch port", type: "error" });
                      }
                    }}
                    className={`px-3 py-1.5 rounded-lg text-xs font-mono border transition-colors ${
                      (desktopPortInfo?.active_port ?? 80) === p
                        ? "bg-rust-500 text-white border-rust-500"
                        : "bg-dark-900 text-dark-200 border-dark-500 hover:border-dark-300"
                    }`}
                  >
                    :{p}
                  </button>
                ))}
              </div>
            </div>
          </div>

          <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
            <div className="px-5 py-3 border-b border-dark-600 flex items-center justify-between gap-2 flex-wrap">
              <div>
                <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Site Workers &amp; Resource Optimization</h3>
                <p className="text-xs text-dark-200 mt-0.5">Save CPU &amp; RAM by starting PHP/Node workers only when visited and sleeping idle sites automatically</p>
              </div>
              <button
                type="button"
                disabled={sleepingWorkers}
                onClick={async () => {
                  setSleepingWorkers(true);
                  try {
                    const res = await api.post<{ slept_sites?: number }>("/desktop/sleep-workers", {});
                    setMessage({
                      text: `Put ${res?.slept_sites ?? 0} running site(s) to sleep (auto-wakes on next visit)`,
                      type: "success",
                    });
                  } catch (e) {
                    setMessage({ text: e instanceof Error ? e.message : "Failed sleeping workers", type: "error" });
                  } finally {
                    setSleepingWorkers(false);
                  }
                }}
                className="px-3 py-1.5 bg-dark-700 hover:bg-dark-600 text-dark-100 rounded-lg text-xs font-medium disabled:opacity-50"
              >
                {sleepingWorkers ? "Sleeping..." : "Sleep All Workers Now"}
              </button>
            </div>
            <div className="p-5 grid grid-cols-1 sm:grid-cols-2 gap-4">
              <div className="border border-dark-500 bg-dark-900/50 p-4 rounded-lg space-y-1.5">
                <label htmlFor="site_startup_mode" className="block text-sm font-medium text-dark-50">
                  Site Startup Mode
                </label>
                <select
                  id="site_startup_mode"
                  value={siteStartupMode}
                  onChange={async (e) => {
                    const next = e.target.value;
                    setSiteStartupMode(next);
                    try {
                      await api.put("/settings", { site_startup_mode: next });
                      setMessage({
                        text:
                          next === "on_demand"
                            ? "On-demand mode enabled: sites wake automatically on first visit"
                            : "All-active mode enabled: active sites start at app launch",
                        type: "success",
                      });
                    } catch (err) {
                      setMessage({ text: err instanceof Error ? err.message : "Failed saving startup mode", type: "error" });
                    }
                  }}
                  className="w-full px-3 py-1.5 bg-dark-800 border border-dark-600 rounded-lg text-xs text-dark-100"
                >
                  <option value="on_demand">On-Demand (Recommended — 0 idle RAM at launch)</option>
                  <option value="all_active">Start All Active Sites at Launch</option>
                </select>
                <p className="text-[11px] text-dark-300">
                  On-demand launches PHP/Node processes only when a site is requested in your browser.
                </p>
              </div>
              <div className="border border-dark-500 bg-dark-900/50 p-4 rounded-lg space-y-1.5">
                <label htmlFor="site_idle_sleep_minutes" className="block text-sm font-medium text-dark-50">
                  Auto-Sleep Idle Sites After
                </label>
                <select
                  id="site_idle_sleep_minutes"
                  value={siteIdleSleepMinutes}
                  onChange={async (e) => {
                    const next = e.target.value;
                    setSiteIdleSleepMinutes(next);
                    try {
                      await api.put("/settings", { site_idle_sleep_minutes: next });
                      setMessage({
                        text:
                          next === "0"
                            ? "Idle auto-sleep disabled"
                            : `Idle sites will auto-sleep after ${next} minutes`,
                        type: "success",
                      });
                    } catch (err) {
                      setMessage({ text: err instanceof Error ? err.message : "Failed saving idle timeout", type: "error" });
                    }
                  }}
                  className="w-full px-3 py-1.5 bg-dark-800 border border-dark-600 rounded-lg text-xs text-dark-100"
                >
                  <option value="5">5 minutes</option>
                  <option value="15">15 minutes (Recommended)</option>
                  <option value="30">30 minutes</option>
                  <option value="60">60 minutes</option>
                  <option value="0">Never</option>
                </select>
                <p className="text-[11px] text-dark-300">
                  Frees PHP/Node worker RAM when idle without stopping the site (wakes automatically on visit).
                </p>
              </div>
            </div>
          </div>

          <AgentExposureCard onStatusMessage={setMessage} />
        </div>
        ) : (
        <Suspense
          fallback={
            <div className="space-y-4 py-4" aria-label="Loading service cards">
              <div className="h-20 bg-dark-700/60 rounded animate-pulse" />
              <div className="h-20 bg-dark-700/60 rounded animate-pulse" />
            </div>
          }
        >
          <SettingsServicesCards
            pdnsApiUrl={pdnsApiUrl}
            setPdnsApiUrl={setPdnsApiUrl}
            pdnsApiKey={pdnsApiKey}
            setPdnsApiKey={setPdnsApiKey}
            showPdnsGuide={showPdnsGuide}
            setShowPdnsGuide={setShowPdnsGuide}
            saving={saving}
            setSaving={setSaving}
            setMessage={setMessage}
            onManageKeys={() => setTab("account")}
          />
        </Suspense>
        )}

        {/* System Health */}
        <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
          <div className="px-5 py-3 border-b border-dark-600 flex items-center justify-between">
            <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">System Health</h3>
            <button
              onClick={() => {
                setHealthLoading(true);
                loadHealth();
              }}
              className="px-3 py-1 bg-rust-500 text-white rounded-md text-xs font-medium hover:bg-rust-600"
            >
              Check Now
            </button>
          </div>
          <div className="p-5">
            {healthLoading && !health ? (
              <div className="text-center text-sm text-dark-300 py-4">Checking health...</div>
            ) : !health ? (
              <div className="text-center text-sm text-danger-400 py-4">Could not reach health endpoint</div>
            ) : (
              <div className="space-y-4">
                <div className="flex items-center justify-between">
                  <div className="flex items-center gap-3">
                    <div className={`w-3 h-3 rounded-full ${health.database ? "bg-rust-500" : "bg-danger-500"}`} />
                    <span className="text-sm text-dark-50">Database</span>
                  </div>
                  <span className={`text-sm font-medium ${health.database ? "text-rust-400" : "text-danger-400"}`}>
                    {health.database ? "Connected" : "Error"}
                  </span>
                </div>
                {!desktop && (
                  <div className="flex items-center justify-between">
                    <div className="flex items-center gap-3">
                      <div className={`w-3 h-3 rounded-full ${health.agentOk ? "bg-rust-500" : "bg-danger-500"}`} />
                      <span className="text-sm text-dark-50">Agent</span>
                    </div>
                    <span className={`text-sm font-medium ${health.agentOk ? "text-rust-400" : "text-danger-400"}`}>
                      {health.agentOk ? "Connected" : "Error"}
                    </span>
                  </div>
                )}
                <div className="flex items-center justify-between">
                  <div className="flex items-center gap-3">
                    <div className="w-3 h-3 rounded-full bg-accent-500" />
                    <span className="text-sm text-dark-50">Uptime</span>
                  </div>
                  <span className="text-sm font-medium text-dark-200 font-mono">{health.uptime}</span>
                </div>
              </div>
            )}
          </div>
        </div>
        </>)}

      </div>
      </div>
    </div>
  );
}


import { useState, useEffect, useRef, useCallback, useMemo } from "react";
import { useNavigate } from "react-router-dom";
import { api } from "../api";
import { useAuth } from "../context/AuthContext";
import { useServer } from "../context/ServerContext";
import { useLayoutState, THEME_OPTIONS } from "../context/LayoutStateContext";
import { isNavVisible, navFlagsFor } from "../data/navItems";
import { isDesktopApp } from "../utils/desktop";
import { useDialogA11y } from "./Modal";

/**
 * Matches Ctrl+K or Cmd+K regardless of key case.
 */
export function isCommandPaletteShortcut(e: {
  key: string;
  metaKey: boolean;
  ctrlKey: boolean;
}): boolean {
  return e.key.toLowerCase() === "k" && (e.ctrlKey || e.metaKey);
}

interface LiveSiteItem {
  id: string;
  domain: string;
  runtime?: string;
}

interface LiveDbItem {
  id: string;
  name: string;
  engine?: string;
}

interface LiveCache {
  fetchedAt: number;
  serverId: string | null;
  sites: LiveSiteItem[];
  databases: LiveDbItem[];
}

const LIVE_CACHE_TTL_MS = 30_000;
const RECENT_COMMANDS_KEY = "dp-cmd-recent";
const MAX_RECENT_COMMANDS = 5;

function readRecentCommandIds(): string[] {
  if (typeof window === "undefined" || typeof localStorage === "undefined") return [];
  try {
    const raw = localStorage.getItem(RECENT_COMMANDS_KEY);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    return Array.isArray(parsed)
      ? parsed.filter((x): x is string => typeof x === "string").slice(0, MAX_RECENT_COMMANDS)
      : [];
  } catch {
    return [];
  }
}

function recordRecentCommandId(id: string): string[] {
  const next = [id, ...readRecentCommandIds().filter((x) => x !== id)].slice(0, MAX_RECENT_COMMANDS);
  if (typeof window !== "undefined" && typeof localStorage !== "undefined") {
    try {
      localStorage.setItem(RECENT_COMMANDS_KEY, JSON.stringify(next));
    } catch {
      // ignore storage quota/privacy-mode errors
    }
  }
  return next;
}

interface Command {
  id: string;
  label: string;
  description?: string;
  icon: string;
  /** Declarative, so the same role filter the sidebar uses can be applied to it.
   *  While these were opaque `() => go("/users")` closures, nothing could tell
   *  that this palette was offering every admin page to every account. */
  path?: string;
  action?: () => void;
  category: string;
  keywords?: string;
}

const LAYOUT_SWITCH_OPTIONS = [
  { id: "command", name: "Sidebar", description: "Full sidebar" },
  { id: "glass", name: "Compact", description: "Collapsible icon rail" },
  { id: "atlas", name: "Topbar", description: "Horizontal navbar" },
] as const;

export default function CommandPalette() {
  const { user } = useAuth();
  const { activeServerId } = useServer();
  const { theme, setTheme, layout } = useLayoutState();
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [selectedIndex, setSelectedIndex] = useState(0);
  const [liveSites, setLiveSites] = useState<LiveSiteItem[]>([]);
  const [liveDatabases, setLiveDatabases] = useState<LiveDbItem[]>([]);
  const [recentIds, setRecentIds] = useState<string[]>(readRecentCommandIds);
  const cacheRef = useRef<LiveCache | null>(null);
  const lastServerIdRef = useRef<string | null | undefined>(undefined);
  const inputRef = useRef<HTMLInputElement>(null);
  const dialogRef = useRef<HTMLDivElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const navigate = useNavigate();

  const closePalette = useCallback(() => setOpen(false), []);
  useDialogA11y(open, dialogRef, closePalette, inputRef);

  const go = useCallback((path: string) => {
    navigate(path);
    setOpen(false);
  }, [navigate]);

  const setLayout = useCallback((nextLayout: string) => {
    localStorage.setItem("dp-layout", nextLayout);
    document.documentElement.setAttribute("data-layout", nextLayout);
    window.dispatchEvent(new Event("dp-layout-change"));
  }, []);

  const executeCommand = useCallback((cmd: Command) => {
    setRecentIds(recordRecentCommandId(cmd.id));
    if (cmd.action) {
      cmd.action();
      setOpen(false);
      return;
    }
    if (cmd.path) {
      go(cmd.path);
    }
  }, [go]);

  const icon = "M3.75 6.75h16.5M3.75 12h16.5m-16.5 5.25h16.5"; // generic nav icon

  const commands: Command[] = [
    // Hosting
    { id: "dashboard", label: "Dashboard", icon: "M2.25 12l8.954-8.955c.44-.439 1.152-.439 1.591 0L21.75 12M4.5 9.75v10.125c0 .621.504 1.125 1.125 1.125H9.75v-4.875c0-.621.504-1.125 1.125-1.125h2.25c.621 0 1.125.504 1.125 1.125V21h4.125c.621 0 1.125-.504 1.125-1.125V9.75M8.25 21h8.25", path: "/", category: "Hosting", keywords: "home overview health metrics" },
    { id: "sites", label: "Sites", icon: "M12 21a9.004 9.004 0 008.716-6.747M12 21a9.004 9.004 0 01-8.716-6.747M12 21c2.485 0 4.5-4.03 4.5-9S14.485 3 12 3m0 18c-2.485 0-4.5-4.03-4.5-9S9.515 3 12 3", path: "/sites", category: "Hosting", keywords: "websites domains nginx php laravel wordpress static reverse proxy" },
    { id: "databases", label: "Databases", icon: "M20.25 6.375c0 2.278-3.694 4.125-8.25 4.125S3.75 8.653 3.75 6.375m16.5 0c0-2.278-3.694-4.125-8.25-4.125S3.75 4.097 3.75 6.375m16.5 0v11.25c0 2.278-3.694 4.125-8.25 4.125s-8.25-1.847-8.25-4.125V6.375", path: "/databases", category: "Hosting", keywords: "mysql postgres sql schema browser query" },
    { id: "wp-toolkit", label: "WP Toolkit", icon, path: "/wordpress-toolkit", category: "Hosting", keywords: "wordpress bulk updates vulnerabilities hardening" },
    { id: "apps", label: "Docker Apps", icon: "M21 7.5l-2.25-1.313M21 7.5v2.25m0-2.25l-2.25 1.313M3 7.5l2.25-1.313M3 7.5l2.25 1.313M3 7.5v2.25m9 3l2.25-1.313M12 12.75l-2.25-1.313M12 12.75V15", path: "/apps", category: "Hosting", keywords: "containers docker deploy template compose images registries" },
    { id: "git-deploys", label: "Git Deploy", icon, path: "/git-deploys", category: "Hosting", keywords: "git webhook preview deploy rollback zero-downtime" },
    { id: "migration", label: "Migration", icon, path: "/migration", category: "Hosting", keywords: "cpanel import migrate backup" },

    // Operations
    { id: "dns", label: "DNS", icon: "M5.25 14.25h13.5m-13.5 0a3 3 0 01-3-3m3 3a3 3 0 100 6h13.5a3 3 0 100-6m-16.5-3a3 3 0 013-3h13.5a3 3 0 013 3", path: "/dns", category: "Operations", keywords: "records a cname mx cloudflare powerdns zones" },
    { id: "cdn", label: "CDN", icon, path: "/cdn", category: "Operations", keywords: "bunnycdn cloudflare cache purge bandwidth" },
    { id: "mail", label: "Mail", icon, path: "/mail", category: "Operations", keywords: "email postfix dovecot smtp mailbox alias domain" },
    { id: "backup-orchestrator", label: "Backup Manager", icon, path: "/backup-orchestrator", category: "Operations", keywords: "backup restore schedule retention s3 encryption" },
    { id: "monitoring", label: "Monitoring", icon: "M3.75 3v11.25A2.25 2.25 0 006 16.5h2.25M3.75 3h-1.5m1.5 0h16.5m0 0h1.5m-1.5 0v11.25A2.25 2.25 0 0118 16.5h-2.25m-7.5 0h7.5", path: "/monitoring", category: "Operations", keywords: "uptime ping http alerts certificates maintenance status page incidents" },
    { id: "notifications", label: "Notifications", icon, path: "/notifications", category: "Operations", keywords: "alerts email slack webhook telegram discord pagerduty" },
    { id: "logs", label: "Logs", icon: "M19.5 14.25v-2.625a3.375 3.375 0 00-3.375-3.375h-1.5A1.125 1.125 0 0113.5 7.125v-1.5a3.375 3.375 0 00-3.375-3.375H8.25m0 12.75h7.5m-7.5 3H12M10.5 2.25H5.625c-.621 0-1.125.504-1.125 1.125v17.25c0 .621.504 1.125 1.125 1.125h12.75c.621 0 1.125-.504 1.125-1.125V11.25a9 9 0 00-9-9z", path: "/logs", category: "Operations", keywords: "system access error nginx audit activity events" },
    { id: "terminal", label: "Terminal", icon: "M6.75 7.5l3 2.25-3 2.25m4.5 0h3m-9 8.25h13.5A2.25 2.25 0 0021 18V6a2.25 2.25 0 00-2.25-2.25H5.25A2.25 2.25 0 003 6v12a2.25 2.25 0 002.25 2.25z", path: "/terminal", category: "Operations", keywords: "ssh console shell bash command" },

    // Admin
    { id: "servers", label: "Servers", icon, path: "/servers", category: "Admin", keywords: "multi-server agent fleet remote" },
    { id: "users", label: "Users", icon, path: "/users", category: "Admin", keywords: "accounts roles permissions suspend reset password" },
    { id: "container-policies", label: "Container Policies", icon, path: "/container-policies", category: "Admin", keywords: "isolation limits quotas docker user policy network" },
    { id: "integrations", label: "Integrations", icon, path: "/integrations", category: "Admin", keywords: "webhooks extensions whmcs terraform billing api" },
    { id: "secrets", label: "Secrets", icon, path: "/secrets", category: "Admin", keywords: "vault encrypted credentials aes keys" },
    { id: "security", label: "Security", icon: "M9 12.75L11.25 15 15 9.75m-3-7.036A11.959 11.959 0 013.598 6 11.99 11.99 0 003 9.749c0 5.592 3.824 10.29 9 11.623 5.176-1.332 9-6.03 9-11.622 0-1.31-.21-2.571-.598-3.751h-.152c-3.196 0-6.1-1.248-8.25-3.285z", path: "/security", category: "Admin", keywords: "firewall fail2ban ssh hardening diagnostics scan lockdown recordings audit" },
    { id: "system", label: "System", icon, path: "/system", category: "Admin", keywords: "health updates services processes network info" },
    { id: "telemetry", label: "Telemetry", icon, path: "/telemetry", category: "Admin", keywords: "events diagnostics update checker reports" },
    { id: "settings", label: "Settings", icon: "M9.594 3.94c.09-.542.56-.94 1.11-.94h2.593c.55 0 1.02.398 1.11.94l.213 1.281c.063.374.313.686.645.87.074.04.147.083.22.127.325.196.72.257 1.075.124l1.217-.456a1.125 1.125 0 011.37.49l1.296 2.247a1.125 1.125 0 01-.26 1.431l-1.003.827c-.293.241-.438.613-.43.992a7.723 7.723 0 010 .255c-.008.378.137.75.43.991l1.004.827c.424.35.534.955.26 1.43l-1.298 2.247a1.125 1.125 0 01-1.369.491l-1.217-.456c-.355-.133-.75-.072-1.076.124a6.47 6.47 0 01-.22.128c-.331.183-.581.495-.644.869l-.213 1.281c-.09.543-.56.941-1.11.941h-2.594c-.55 0-1.019-.398-1.11-.94l-.213-1.281c-.062-.374-.312-.686-.644-.87a6.52 6.52 0 01-.22-.127c-.325-.196-.72-.257-1.076-.124l-1.217.456a1.125 1.125 0 01-1.369-.49l-1.297-2.247a1.125 1.125 0 01.26-1.431l1.004-.827c.292-.24.437-.613.43-.991a6.932 6.932 0 010-.255c.007-.38-.138-.751-.43-.992l-1.004-.827a1.125 1.125 0 01-.26-1.43l1.297-2.247a1.125 1.125 0 011.37-.491l1.216.456c.356.133.751.072 1.076-.124.072-.044.146-.087.22-.128.332-.183.582-.495.644-.869l.214-1.28z M15 12a3 3 0 11-6 0 3 3 0 016 0z", path: "/settings", category: "Admin", keywords: "config smtp 2fa totp branding theme layout auto-heal reverse proxy" },

    // Account — the one category every role can reach
    { id: "account", label: "My Account", icon, path: "/account", category: "Account", keywords: "password 2fa totp passkey sessions api keys profile me security export" },

    // Reseller
    { id: "reseller", label: "Reseller Panel", icon, path: "/reseller", category: "Reseller", keywords: "reseller white-label" },
    { id: "reseller-users", label: "My Users", icon, path: "/reseller/users", category: "Reseller", keywords: "reseller clients" },
    { id: "resellers", label: "Resellers", icon, path: "/resellers", category: "Reseller", keywords: "reseller quota white-label allocate" },
  ];

  // Fetch live sites & databases when opened, with a 30s cache per server.
  useEffect(() => {
    const currentServerId = activeServerId ?? null;
    if (lastServerIdRef.current !== currentServerId) {
      lastServerIdRef.current = currentServerId;
      setLiveSites((prev) => (prev.length === 0 ? prev : []));
      setLiveDatabases((prev) => (prev.length === 0 ? prev : []));
      if (cacheRef.current && cacheRef.current.serverId !== currentServerId) {
        cacheRef.current = null;
      }
    }

    if (!open) return;

    const cached = cacheRef.current;
    if (
      cached &&
      cached.serverId === currentServerId &&
      Date.now() - cached.fetchedAt < LIVE_CACHE_TTL_MS
    ) {
      setLiveSites(cached.sites);
      setLiveDatabases(cached.databases);
      return;
    }

    const controller = new AbortController();
    let cancelled = false;

    Promise.allSettled([
      api.get<LiveSiteItem[] | { sites?: LiveSiteItem[] }>("/sites", {
        signal: controller.signal,
      }),
      api.get<LiveDbItem[] | { databases?: LiveDbItem[] }>("/databases", {
        signal: controller.signal,
      }),
    ]).then(([sitesRes, dbsRes]) => {
      if (cancelled || controller.signal.aborted) return;

      const parsedSites =
        sitesRes.status === "fulfilled"
          ? Array.isArray(sitesRes.value)
            ? sitesRes.value
            : Array.isArray(sitesRes.value?.sites)
              ? sitesRes.value.sites
              : []
          : null;

      const parsedDbs =
        dbsRes.status === "fulfilled"
          ? Array.isArray(dbsRes.value)
            ? dbsRes.value
            : Array.isArray(dbsRes.value?.databases)
              ? dbsRes.value.databases
              : []
          : null;

      if (parsedSites !== null) setLiveSites(parsedSites);
      if (parsedDbs !== null) setLiveDatabases(parsedDbs);

      // Only cache when both succeeded so transient/offline failures recover on reopen.
      if (parsedSites !== null && parsedDbs !== null) {
        cacheRef.current = {
          fetchedAt: Date.now(),
          serverId: currentServerId,
          sites: parsedSites,
          databases: parsedDbs,
        };
      }
    });

    return () => {
      cancelled = true;
      controller.abort();
    };
  }, [open, activeServerId]);

  const desktop = isDesktopApp();

  const allCommands = useMemo<Command[]>(() => {
    const siteIcon = "M12 21a9.004 9.004 0 008.716-6.747M12 21a9.004 9.004 0 01-8.716-6.747M12 21c2.485 0 4.5-4.03 4.5-9S14.485 3 12 3m0 18c-2.485 0-4.5-4.03-4.5-9S9.515 3 12 3";
    const dbIcon = "M20.25 6.375c0 2.278-3.694 4.125-8.25 4.125S3.75 8.653 3.75 6.375m16.5 0c0-2.278-3.694-4.125-8.25-4.125S3.75 4.097 3.75 6.375m16.5 0v11.25c0 2.278-3.694 4.125-8.25 4.125s-8.25-1.847-8.25-4.125V6.375";
    const actionIcon = "M12 4.5v15m7.5-7.5h-15";

    const quickActions: Command[] = [];
    if (user?.role !== "client") {
      quickActions.push({
        id: "action-add-site",
        label: "Add Site",
        description: "Create a new site",
        icon: actionIcon,
        path: "/sites?create=1",
        category: "Quick Actions",
        keywords: "new create site domain website wordpress",
      });
    }
    if (desktop) {
      quickActions.push(
        {
          id: "action-local-inbox",
          label: "Open Local Inbox",
          description: "Mail catcher",
          icon: "M21.75 6.75v10.5a2.25 2.25 0 01-2.25 2.25h-15a2.25 2.25 0 01-2.25-2.25V6.75m19.5 0A2.25 2.25 0 0019.5 4.5h-15a2.25 2.25 0 00-2.25 2.25m19.5 0v.243a2.25 2.25 0 01-1.07 1.916l-7.5 4.615a2.25 2.25 0 01-2.36 0L3.32 8.91a2.25 2.25 0 01-1.07-1.916V6.75",
          path: "/mail",
          category: "Quick Actions",
          keywords: "mail inbox mailpit mailcatcher email local",
        },
        {
          id: "action-components-updates",
          label: "Components & Updates",
          description: "Local runtimes & services",
          icon: "M16.023 9.348h4.992v-.001M2.985 19.644v-4.992m0 0h4.992m-4.993 0l3.181 3.183a8.25 8.25 0 0013.803-3.7M4.031 9.865a8.25 8.25 0 0113.803-3.7l3.181 3.182m0-4.991v4.99",
          path: "/system?tab=updates",
          category: "Quick Actions",
          keywords: "components updates php mariadb nginx mailpit versions",
        },
      );
    }

    const siteCommands: Command[] = liveSites.map((s) => ({
      id: `site-${s.id}`,
      label: s.domain,
      description: s.runtime || undefined,
      icon: siteIcon,
      path: `/sites/${s.id}`,
      category: "Sites",
      keywords: `site domain ${s.domain} ${s.runtime ?? ""}`.trim(),
    }));

    const dbCommands: Command[] = liveDatabases.map((db) => ({
      id: `db-${db.id}`,
      label: db.name,
      description: db.engine || undefined,
      icon: dbIcon,
      path: "/databases",
      category: "Databases",
      keywords: `database ${db.name} ${db.engine ?? ""}`.trim(),
    }));

    const themeIcon = "M4.098 19.902a3.75 3.75 0 005.304 0l6.401-6.402M6.75 21A3.75 3.75 0 013 17.25V4.125C3 3.504 3.504 3 4.125 3h5.25c.621 0 1.125.504 1.125 1.125v4.072M6.75 21a3.75 3.75 0 003.75-3.75V8.197M6.75 21h13.125c.621 0 1.125-.504 1.125-1.125v-5.25c0-.621-.504-1.125-1.125-1.125h-4.072M10.5 8.197l2.88-2.88c.438-.439 1.15-.439 1.59 0l3.712 3.713c.44.44.44 1.152 0 1.59l-2.879 2.88M6.75 17.25h.008v.008H6.75v-.008z";
    const layoutIcon = "M3.75 6A2.25 2.25 0 016 3.75h2.25A2.25 2.25 0 0110.5 6v2.25a2.25 2.25 0 01-2.25 2.25H6a2.25 2.25 0 01-2.25-2.25V6zM3.75 15.75A2.25 2.25 0 016 13.5h2.25a2.25 2.25 0 012.25 2.25V18a2.25 2.25 0 01-2.25 2.25H6A2.25 2.25 0 013.75 18v-2.25zM13.5 6a2.25 2.25 0 012.25-2.25H18A2.25 2.25 0 0120.25 6v2.25A2.25 2.25 0 0118 10.5h-2.25a2.25 2.25 0 01-2.25-2.25V6zM13.5 15.75a2.25 2.25 0 012.25-2.25H18a2.25 2.25 0 012.25 2.25V18A2.25 2.25 0 0118 20.25h-2.25A2.25 2.25 0 0113.5 18v-2.25z";

    const themeCommands: Command[] = THEME_OPTIONS.map((t) => ({
      id: `theme-${t.id}`,
      label: `Switch theme: ${t.name}`,
      description: `${theme === t.id ? "Active · " : ""}${t.mode === "dark" ? "Dark" : "Light"}`,
      icon: themeIcon,
      action: () => setTheme(t.id),
      category: "Appearance",
      keywords: `theme: ${t.name} color scheme appearance ${t.id} ${t.mode} ${t.description}`,
    }));

    const layoutCommands: Command[] = LAYOUT_SWITCH_OPTIONS.map((l) => ({
      id: `layout-${l.id}`,
      label: `Switch layout: ${l.name}`,
      description: `${layout === l.id ? "Active · " : ""}${l.description}`,
      icon: layoutIcon,
      action: () => setLayout(l.id),
      category: "Appearance",
      keywords: `layout: ${l.name} navigation chrome ${l.id} ${l.description}`,
    }));

    const subTabIcon = "M3.75 6.75h16.5M3.75 12h16.5m-16.5 5.25h16.5";
    const subTabCommands: Command[] = [
      { id: "subtab-system-health", label: desktop ? "System → Host Health" : "System → Health", icon: subTabIcon, path: "/system?tab=health", category: "Sub-tabs", keywords: "cpu memory disk uptime gpu health host" },
      { id: "subtab-system-updates", label: desktop ? "System → Components & Updates" : "System → Updates", icon: subTabIcon, path: "/system?tab=updates", category: "Sub-tabs", keywords: "updates modules components services packages" },
      { id: "subtab-settings-general", label: "Settings → Appearance & General", icon: subTabIcon, path: "/settings?tab=general", category: "Sub-tabs", keywords: "appearance theme layout branding panel name domain" },
      { id: "subtab-settings-services", label: "Settings → PHP & Services", icon: subTabIcon, path: "/settings?tab=services", category: "Sub-tabs", keywords: "php services powerdns traefik nginx mariadb workers" },
      ...(!desktop
        ? [
            { id: "subtab-settings-email", label: "Settings → Email (SMTP)", icon: subTabIcon, path: "/settings?tab=email", category: "Sub-tabs", keywords: "smtp email mail server" },
            { id: "subtab-settings-channels", label: "Settings → Alert Channels", icon: subTabIcon, path: "/settings?tab=channels", category: "Sub-tabs", keywords: "slack discord pagerduty alert webhook templates" },
            { id: "subtab-settings-account", label: "Settings → Account", icon: subTabIcon, path: "/settings?tab=account", category: "Sub-tabs", keywords: "2fa passkeys password sessions api keys" },
          ]
        : []),
      { id: "subtab-security-firewall", label: "Security → Firewall & Overview", icon: subTabIcon, path: "/security?tab=overview", category: "Sub-tabs", keywords: "firewall ufw rules fail2ban ssh overview" },
      { id: "subtab-security-scans", label: "Security → Scan History", icon: subTabIcon, path: "/security?tab=scans", category: "Sub-tabs", keywords: "vulnerability scan cve posture" },
      { id: "subtab-security-diagnostics", label: "Security → Diagnostics", icon: subTabIcon, path: "/security?tab=diagnostics", category: "Sub-tabs", keywords: "diagnostics health check autofix" },
      { id: "subtab-security-audit", label: "Security → Login Audit", icon: subTabIcon, path: "/security?tab=audit", category: "Sub-tabs", keywords: "login audit ssh history" },
      { id: "subtab-security-lockdown", label: "Security → Lockdown", icon: subTabIcon, path: "/security?tab=lockdown", category: "Sub-tabs", keywords: "lockdown hardening panic" },
      { id: "subtab-monitoring-alerts", label: "Monitoring → Alerts", icon: subTabIcon, path: "/monitoring?tab=alerts", category: "Sub-tabs", keywords: "firing alerts rules" },
      { id: "subtab-monitoring-certs", label: "Monitoring → Certificates", icon: subTabIcon, path: "/monitoring?tab=certificates", category: "Sub-tabs", keywords: "ssl tls certificates expiry" },
      { id: "subtab-logs-system", label: "Logs → System Logs", icon: subTabIcon, path: "/logs?tab=system", category: "Sub-tabs", keywords: "journald syslog nginx logs" },
      { id: "subtab-logs-audit", label: "Logs → Audit Log", icon: subTabIcon, path: "/logs?tab=audit", category: "Sub-tabs", keywords: "activity audit trail events" },
    ];

    return [...commands, ...subTabCommands, ...siteCommands, ...dbCommands, ...quickActions, ...themeCommands, ...layoutCommands];
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [liveSites, liveDatabases, desktop, user?.role, theme, layout, setTheme, setLayout]);

  // Same predicate, same registry as the sidebar. A command whose path has no
  // nav row (none today) is treated as unrestricted — this is a menu, and every
  // destination still enforces its own access on arrival. Action-only commands
  // (such as theme/layout switching) have no path and are available to all users.
  const allowed = useMemo(
    () => allCommands.filter((c) => (c.path ? isNavVisible(navFlagsFor(c.path), user?.role ?? "") : true)),
    [allCommands, user?.role],
  );

  const filtered = useMemo(() => {
    if (!query) return allowed;
    const q = query.toLowerCase();
    return allowed.filter((c) => (
      c.label.toLowerCase().includes(q) ||
      c.category.toLowerCase().includes(q) ||
      (c.keywords && c.keywords.toLowerCase().includes(q)) ||
      (c.description && c.description.toLowerCase().includes(q))
    ));
  }, [allowed, query]);

  const sections = useMemo(() => {
    const out: Array<{ category: string; items: Array<{ renderKey: string; cmd: Command }> }> = [];
    if (!query && recentIds.length > 0) {
      const recentItems = recentIds
        .map((id) => allowed.find((c) => c.id === id))
        .filter((c): c is Command => Boolean(c))
        .map((cmd) => ({ renderKey: `recent-${cmd.id}`, cmd }));
      if (recentItems.length > 0) {
        out.push({ category: "Recent", items: recentItems });
      }
    }
    const grouped = filtered.reduce<Record<string, Command[]>>((acc, cmd) => {
      (acc[cmd.category] ??= []).push(cmd);
      return acc;
    }, {});
    for (const [category, items] of Object.entries(grouped)) {
      out.push({
        category,
        items: items.map((cmd) => ({ renderKey: cmd.id, cmd })),
      });
    }
    return out;
  }, [allowed, filtered, query, recentIds]);

  const renderedOptions = useMemo(
    () => sections.flatMap((section) => section.items),
    [sections],
  );
  const activeItemId = renderedOptions[selectedIndex]
    ? `cmd-opt-${renderedOptions[selectedIndex].renderKey}`
    : undefined;

  // Reset selected index when results change
  useEffect(() => {
    setSelectedIndex(0);
  }, [query]);

  // Scroll selected option into view (query the active option directly instead of
  // indexing `listRef.current.children`, which are category wrapper divs).
  useEffect(() => {
    if (listRef.current) {
      const el = listRef.current.querySelector<HTMLElement>(
        '[role="option"][aria-selected="true"]',
      );
      if (el && typeof el.scrollIntoView === "function") {
        el.scrollIntoView({ block: "nearest" });
      }
    }
  }, [selectedIndex, query, open]);

  // Keyboard shortcut to open/toggle (Escape, scroll lock, focus trap & focus restore handled by useDialogA11y)
  useEffect(() => {
    const handler = (e: KeyboardEvent) => {
      if (isCommandPaletteShortcut(e)) {
        e.preventDefault();
        setOpen((prev) => !prev);
        setQuery("");
        setSelectedIndex(0);
      }
    };
    window.addEventListener("keydown", handler);
    return () => window.removeEventListener("keydown", handler);
  }, []);

  const handleKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === "ArrowDown") {
      e.preventDefault();
      setSelectedIndex((i) => Math.max(0, Math.min(i + 1, renderedOptions.length - 1)));
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      setSelectedIndex((i) => Math.max(i - 1, 0));
    } else if (e.key === "Enter" && renderedOptions[selectedIndex]) {
      executeCommand(renderedOptions[selectedIndex].cmd);
    }
  };

  if (!open) return null;

  let globalIdx = -1;

  return (
    <div
      className="fixed inset-0 z-[100] flex items-start justify-center pt-[15vh]"
      onClick={() => setOpen(false)}
    >
      <div className="fixed inset-0 bg-black/60 backdrop-blur-sm" />
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-label="Command palette"
        tabIndex={-1}
        className="relative w-full max-w-lg mx-4 bg-dark-800 rounded-lg shadow-xl border border-dark-600 overflow-hidden focus:outline-none"
        onClick={(e) => e.stopPropagation()}
      >
        {/* Search input */}
        <div className="flex items-center gap-3 px-4 border-b border-dark-600">
          <svg className="w-5 h-5 text-dark-300 shrink-0" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
            <circle cx="11" cy="11" r="8" />
            <path d="M21 21l-4.35-4.35" />
          </svg>
          <input
            ref={inputRef}
            type="text"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={handleKeyDown}
            placeholder="Search pages, actions..."
            aria-label="Search commands"
            role="combobox"
            aria-expanded={true}
            aria-controls="command-palette-listbox"
            aria-activedescendant={activeItemId}
            className="w-full py-3.5 bg-transparent text-sm text-dark-50 placeholder-dark-300 outline-none ring-0 focus:outline-none focus:ring-0"
          />
          <kbd className="hidden sm:inline-flex items-center gap-0.5 px-1.5 py-0.5 text-[10px] text-dark-300 border border-dark-500 rounded bg-dark-700/50 shrink-0">
            ESC
          </kbd>
        </div>

        {/* Results */}
        <div
          id="command-palette-listbox"
          role="listbox"
          aria-label="Navigation commands"
          ref={listRef}
          className="max-h-80 overflow-y-auto py-2"
        >
          {renderedOptions.length === 0 ? (
            <div className="px-4 py-8 text-center text-sm text-dark-300">
              No results for &ldquo;{query}&rdquo;
            </div>
          ) : (
            sections.map((section) => (
              <div key={section.category}>
                <div className="px-4 pt-2 pb-1 text-[10px] font-semibold uppercase tracking-wider text-dark-300">
                  {section.category}
                </div>
                {section.items.map(({ renderKey, cmd }) => {
                  globalIdx++;
                  const idx = globalIdx;
                  return (
                    <button
                      key={renderKey}
                      id={`cmd-opt-${renderKey}`}
                      role="option"
                      aria-selected={selectedIndex === idx}
                      onClick={() => executeCommand(cmd)}
                      onMouseEnter={() => setSelectedIndex(idx)}
                      className={`w-full flex items-center gap-3 px-4 py-2.5 text-left text-sm transition-colors ${
                        selectedIndex === idx
                          ? "bg-rust-500/10 text-dark-50"
                          : "text-dark-200 hover:bg-dark-700/50"
                      }`}
                    >
                      <svg className="w-4 h-4 shrink-0 text-dark-300" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={1.5}>
                        <path strokeLinecap="round" strokeLinejoin="round" d={cmd.icon} />
                      </svg>
                      <span className="flex-1 truncate">{cmd.label}</span>
                      {cmd.description && (
                        <span className="text-xs text-dark-400 shrink-0">{cmd.description}</span>
                      )}
                      {selectedIndex === idx && (
                        <kbd className="text-[10px] text-dark-300">
                          Enter
                        </kbd>
                      )}
                    </button>
                  );
                })}
              </div>
            ))
          )}
        </div>

        {/* Footer */}
        <div className="flex items-center gap-4 px-4 py-2 border-t border-dark-600 text-[10px] text-dark-300">
          <span className="flex items-center gap-1">
            <kbd className="px-1 py-0.5 border border-dark-500 rounded bg-dark-700/50">&uarr;&darr;</kbd>
            Navigate
          </span>
          <span className="flex items-center gap-1">
            <kbd className="px-1 py-0.5 border border-dark-500 rounded bg-dark-700/50">Enter</kbd>
            Open
          </span>
          <span className="flex items-center gap-1">
            <kbd className="px-1 py-0.5 border border-dark-500 rounded bg-dark-700/50">Esc</kbd>
            Close
          </span>
        </div>
      </div>
    </div>
  );
}

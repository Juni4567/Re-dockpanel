import {
  createContext,
  useContext,
  useState,
  useEffect,
  useCallback,
  useMemo,
  type ReactNode,
} from "react";
import { useAuth } from "./AuthContext";
import { api } from "../api";
import { navGroups, isNavVisible, type NavGroup } from "../data/navItems";
import { isDesktopApp, isServerOnlyPath } from "../utils/desktop";
import { useVisibilityInterval } from "../hooks/useVisibilityInterval";
import { subscribeNotificationStream } from "./NotificationContext";

export const themeOrder = ["terminal", "midnight", "ember", "clean-dark", "graphite", "nordic", "forest", "rosewood", "arctic", "clean", "sandstone", "paper"] as const;

export type ThemeId = (typeof themeOrder)[number];

export interface ThemeOption {
  id: ThemeId;
  name: string;
  description: string;
  mode: "dark" | "light";
  metaColor: string;
}

export const THEME_OPTIONS: readonly ThemeOption[] = [
  { id: "terminal", name: "Terminal", description: "Hacker aesthetic", mode: "dark", metaColor: "#09090b" },
  { id: "midnight", name: "Midnight", description: "Deep navy, modern", mode: "dark", metaColor: "#050a18" },
  { id: "ember", name: "Ember", description: "Warm & premium", mode: "dark", metaColor: "#100e0d" },
  { id: "clean-dark", name: "Clean Dark", description: "GitHub-dark, rounded", mode: "dark", metaColor: "#0d1117" },
  { id: "graphite", name: "Graphite", description: "Neutral obsidian slate", mode: "dark", metaColor: "#0b0c0e" },
  { id: "nordic", name: "Nordic", description: "Matte frosted blue-slate", mode: "dark", metaColor: "#1b2029" },
  { id: "forest", name: "Forest", description: "Low-glare deep pine", mode: "dark", metaColor: "#0e1311" },
  { id: "rosewood", name: "Rosewood", description: "Muted plum charcoal", mode: "dark", metaColor: "#13111c" },
  { id: "arctic", name: "Arctic", description: "Teal & light", mode: "light", metaColor: "#ffffff" },
  { id: "clean", name: "Clean Light", description: "Modern SaaS, blue", mode: "light", metaColor: "#ffffff" },
  { id: "sandstone", name: "Sandstone", description: "Warm editorial paper", mode: "light", metaColor: "#faf8f5" },
  { id: "paper", name: "Paper", description: "Crisp monochrome ink", mode: "light", metaColor: "#ffffff" },
];

export const LIGHT_THEMES = new Set<string>(
  THEME_OPTIONS.filter((t) => t.mode === "light").map((t) => t.id)
);

export function isLightTheme(theme: string): boolean {
  return LIGHT_THEMES.has(theme);
}

export const THEME_META_COLOR: Record<string, string> = Object.fromEntries(
  THEME_OPTIONS.map((t) => [t.id, t.metaColor])
);

export function updateMetaThemeColor(theme: string): void {
  if (typeof document === "undefined") return;
  const meta = document.querySelector('meta[name="theme-color"]');
  if (meta) {
    meta.setAttribute("content", THEME_META_COLOR[theme] || (isLightTheme(theme) ? "#ffffff" : "#050a18"));
  }
}

export const THEME_CHANGE_EVENT = "dp-theme-change";
export const NOTIF_CHANGE_EVENT = "dp-notif-change";

export function badgeCount(n: number): string {
  return n > 99 ? "99+" : String(n);
}

export function readStoredTheme(): string {
  if (typeof localStorage === "undefined") return "midnight";
  const stored = localStorage.getItem("dp-theme");
  if (!stored || stored === "dark") return "midnight";
  if (stored === "light") return "arctic";
  if (stored === "nexus") return "clean";
  if (stored === "nexus-dark") return "clean-dark";
  return stored;
}

export function applyTheme(t: string): void {
  localStorage.setItem("dp-theme", t);
  const root = document.documentElement;
  root.setAttribute("data-theme", t);
  root.setAttribute("data-color-scheme", isLightTheme(t) ? "light" : "dark");
  updateMetaThemeColor(t);
  window.dispatchEvent(new Event(THEME_CHANGE_EVENT));
}

export interface LayoutState {
  user: { email: string; role: string };
  logout: () => Promise<void> | void;
  loading: boolean;
  theme: string;
  setTheme: (t: string) => void;
  cycleTheme: () => void;
  layout: string;
  firingCount: number;
  incidentCount: number;
  notifCount: number;
  apiHealthy: boolean | null;
  canSeeHealth: boolean;
  twoFaEnforced: boolean;
  twoFaEnabled: boolean;
  sidebarOpen: boolean;
  setSidebarOpen: (v: boolean) => void;
  visibleGroups: NavGroup[];
}

const LayoutStateContext = createContext<LayoutState | null>(null);

export function LayoutStateProvider({
  layout,
  children,
}: {
  layout: string;
  children: ReactNode;
}) {
  const { user, logout, loading } = useAuth();
  const [sidebarOpen, setSidebarOpen] = useState(false);
  const [firingCount, setFiringCount] = useState(0);
  const [incidentCount, setIncidentCount] = useState(0);
  const [notifCount, setNotifCount] = useState(0);
  const [apiHealthy, setApiHealthy] = useState<boolean | null>(null);
  const [twoFaEnforced, setTwoFaEnforced] = useState(false);
  const [twoFaEnabled, setTwoFaEnabled] = useState(true);
  const [theme, setThemeRaw] = useState(readStoredTheme);

  const setTheme = useCallback((t: string) => {
    setThemeRaw(t);
    applyTheme(t);
  }, []);

  const cycleTheme = useCallback(() => {
    setThemeRaw((prev) => {
      const idx = themeOrder.indexOf(prev as (typeof themeOrder)[number]);
      const next = themeOrder[(idx + 1) % themeOrder.length];
      applyTheme(next);
      return next;
    });
  }, []);

  useEffect(() => {
    const onThemeChange = () => setThemeRaw(readStoredTheme());
    window.addEventListener(THEME_CHANGE_EVENT, onThemeChange);
    return () => window.removeEventListener(THEME_CHANGE_EVENT, onThemeChange);
  }, []);

  const isAuthed = Boolean(user?.email);
  const isAdmin = user?.role === "admin";
  const isDesktop = isDesktopApp();

  const fetchCounts = useCallback((signal?: AbortSignal) => {
    if (!isAuthed) return;
    if (!isDesktop) {
      api
        .get<{ firing: number }>("/alerts/summary", { signal })
        .then((s) => {
          if (!signal?.aborted) setFiringCount(s.firing);
        })
        .catch(() => {});
      api
        .get<{ open: number }>("/incidents/summary", { signal })
        .then((s) => {
          if (!signal?.aborted) setIncidentCount(s.open ?? 0);
        })
        .catch(() => {});
    }
    api
      .get<{ count: number }>("/notifications/unread-count", { signal })
      .then((d) => {
        if (!signal?.aborted) setNotifCount(d.count);
      })
      .catch(() => {});
  }, [isAuthed, isDesktop]);

  // Initial fetch + mark-read event listener
  useEffect(() => {
    if (!isAuthed) return;
    const controller = new AbortController();
    fetchCounts(controller.signal);

    const onNotifChange = () => {
      api
        .get<{ count: number }>("/notifications/unread-count", { signal: controller.signal })
        .then((d) => {
          if (!controller.signal.aborted) setNotifCount(d.count);
        })
        .catch(() => {});
    };
    window.addEventListener(NOTIF_CHANGE_EVENT, onNotifChange);

    return () => {
      controller.abort();
      window.removeEventListener(NOTIF_CHANGE_EVENT, onNotifChange);
    };
  }, [fetchCounts, isAuthed]);

  // Visibility-aware 60s fallback poll (pauses when tab is hidden)
  useVisibilityInterval(() => fetchCounts(), isAuthed ? 60_000 : null);

  // Subscribe to the singleton notification SSE stream owned by NotificationProvider
  useEffect(() => {
    if (!isAuthed) return;
    return subscribeNotificationStream(() => {
      api
        .get<{ count: number }>("/notifications/unread-count")
        .then((d) => setNotifCount(d.count))
        .catch(() => {});
    });
  }, [isAuthed]);

  // Health check polling (admins only, visibility-aware 30s)
  const checkHealth = useCallback((signal?: AbortSignal) => {
    if (!isAdmin) return;
    api
      .get<{ db: string; agent: string }>("/settings/health", { signal })
      .then((h) => {
        if (!signal?.aborted) setApiHealthy(h.db === "ok" && h.agent === "ok");
      })
      .catch(() => {
        if (!signal?.aborted) setApiHealthy(false);
      });
  }, [isAdmin]);

  useEffect(() => {
    if (!isAdmin) return;
    const controller = new AbortController();
    checkHealth(controller.signal);
    return () => controller.abort();
  }, [checkHealth, isAdmin]);

  useVisibilityInterval(() => checkHealth(), isAdmin ? 30_000 : null);

  // 2FA status & enforcement banner (Cloud server only)
  useEffect(() => {
    if (!isAuthed || isDesktop) return;
    const controller = new AbortController();
    api
      .get<{ enabled: boolean; enforced?: boolean }>("/auth/2fa/status", {
        signal: controller.signal,
      })
      .then((d) => {
        if (!controller.signal.aborted) {
          setTwoFaEnabled(d.enabled);
          setTwoFaEnforced(!!d.enforced);
        }
      })
      .catch(() => {});
    return () => controller.abort();
  }, [isAuthed, isDesktop]);

  const visibleGroups = useMemo(() => {
    if (!user) return [];
    return navGroups
      .map((g) => ({
        ...g,
        items: g.items.filter(
          (item) =>
            isNavVisible(item, user.role) &&
            !(isDesktop && (item.serverOnly || isServerOnlyPath(item.to)))
        ),
      }))
      .filter((g) => g.items.length > 0);
  }, [user, isDesktop]);

  const value = useMemo<LayoutState>(
    () => ({
      user: user || { email: "", role: "" },
      logout,
      loading,
      theme,
      setTheme,
      cycleTheme,
      layout,
      firingCount,
      incidentCount,
      notifCount,
      apiHealthy,
      canSeeHealth: !!isAdmin,
      twoFaEnforced,
      twoFaEnabled,
      sidebarOpen,
      setSidebarOpen,
      visibleGroups,
    }),
    [
      user,
      logout,
      loading,
      theme,
      setTheme,
      cycleTheme,
      layout,
      firingCount,
      incidentCount,
      notifCount,
      apiHealthy,
      isAdmin,
      twoFaEnforced,
      twoFaEnabled,
      sidebarOpen,
      visibleGroups,
    ]
  );

  return (
    <LayoutStateContext.Provider value={value}>
      {children}
    </LayoutStateContext.Provider>
  );
}

export function useLayoutState(): LayoutState {
  const ctx = useContext(LayoutStateContext);
  if (!ctx) {
    throw new Error("useLayoutState must be used within LayoutStateProvider");
  }
  return ctx;
}

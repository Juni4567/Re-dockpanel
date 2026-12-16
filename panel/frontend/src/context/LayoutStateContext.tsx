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
import { api, withDesktopToken } from "../api";
import { navGroups, isNavVisible, type NavGroup } from "../data/navItems";
import { isDesktopApp, isServerOnlyPath } from "../utils/desktop";
import { useVisibilityInterval } from "../hooks/useVisibilityInterval";

const themeOrder = ["terminal", "midnight", "ember", "arctic", "clean", "clean-dark"] as const;

export const THEME_CHANGE_EVENT = "dp-theme-change";
export const NOTIF_CHANGE_EVENT = "dp-notif-change";

export function badgeCount(n: number): string {
  return n > 99 ? "99+" : String(n);
}

export function readStoredTheme(): string {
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
  root.setAttribute("data-color-scheme", t === "clean" || t === "arctic" ? "light" : "dark");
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

  const fetchCounts = useCallback((signal?: AbortSignal) => {
    if (!isAuthed) return;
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
    api
      .get<{ count: number }>("/notifications/unread-count", { signal })
      .then((d) => {
        if (!signal?.aborted) setNotifCount(d.count);
      })
      .catch(() => {});
  }, [isAuthed]);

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

  // Single SSE connection shared across the entire layout chrome
  useEffect(() => {
    if (!isAuthed) return;
    const es = new EventSource(withDesktopToken("/api/notifications/stream"));
    es.onmessage = (event) => {
      api
        .get<{ count: number }>("/notifications/unread-count")
        .then((d) => setNotifCount(d.count))
        .catch(() => {});

      if (!event?.data || event.data === "keepalive") return;
      try {
        const payload = JSON.parse(event.data) as {
          id?: string;
          title?: string;
          message?: string;
          severity?: string;
          category?: string;
          action?: string;
          target_type?: string;
          target_name?: string;
          details?: string;
          created_at?: string;
        };
        if (!payload.message && !payload.title) return;
        const sev = (payload.severity || "info").toLowerCase();
        const type =
          sev === "critical" || sev === "error" || sev === "danger"
            ? "error"
            : sev === "warning" || sev === "warn"
            ? "warn"
            : sev === "success" || sev === "ok"
            ? "success"
            : "info";

        window.dispatchEvent(
          new CustomEvent("dp:global-notify", {
            detail: {
              type,
              message: payload.message || payload.title || "Notification received",
              title: payload.title || undefined,
              details: payload.details || undefined,
              meta: {
                source: "live-sse",
                live: true,
                category: payload.category || payload.target_type || undefined,
                target: payload.target_name || undefined,
                code: payload.action || undefined,
                timestamp: payload.created_at || new Date().toISOString(),
                eventId: payload.id || undefined,
              },
            },
          })
        );
      } catch {
        // Ignore malformed/non-JSON SSE frames
      }
    };
    es.onerror = () => {
      // Browser auto-reconnects EventSource on error
    };
    return () => es.close();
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

  // 2FA status & enforcement banner
  useEffect(() => {
    if (!isAuthed) return;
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
  }, [isAuthed]);

  const isDesktop = isDesktopApp();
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

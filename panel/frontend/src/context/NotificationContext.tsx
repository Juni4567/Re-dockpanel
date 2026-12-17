import {
  createContext,
  useContext,
  useState,
  useEffect,
  ReactNode,
  useCallback,
  useMemo,
  useRef,
} from "react";
import { ApiError, withDesktopToken } from "../api";
import { useOptionalAuth } from "./AuthContext";
import { isDesktopApp } from "../utils/desktop";

export type LiveNotificationEvent = Record<string, unknown> & {
  id?: string;
  title?: string;
  message?: string;
  severity?: string;
  category?: string;
  action?: string;
  target_type?: string;
  target_name?: string;
  details?: string;
  link?: string | null;
  read_at?: string | null;
  created_at?: string;
};

type StreamListener = (event: LiveNotificationEvent) => void;
const streamListeners = new Set<StreamListener>();

/**
 * Subscribe to the single shared `/api/notifications/stream` SSE connection owned by
 * `NotificationProvider`. Returns an unsubscribe callback.
 */
export function subscribeNotificationStream(listener: StreamListener): () => void {
  streamListeners.add(listener);
  return () => {
    streamListeners.delete(listener);
  };
}

/** Dispatch a parsed SSE payload to all registered listeners (exported for unit testing). */
export function emitNotificationStreamEvent(payload: LiveNotificationEvent): void {
  for (const listener of Array.from(streamListeners)) {
    try {
      listener(payload);
    } catch {
      // Isolate listener failures so other subscribers still receive live updates
    }
  }
}

export type NotificationType = "success" | "error" | "warn" | "info";

export interface NotificationMeta {
  source?: "live-sse" | "action" | "system" | string;
  category?: string;
  target?: string;
  endpoint?: string;
  method?: string;
  statusCode?: number;
  durationMs?: number;
  code?: string;
  dedupeKey?: string;
  eventId?: string;
  autoDismissMs?: number;
  live?: boolean;
  timestamp?: string;
  confirmedByServer?: boolean;
}

export interface GlobalNotification {
  id: string;
  type: NotificationType;
  message: string;
  title?: string;
  details?: string;
  logs?: string[];
  meta?: NotificationMeta;
  createdAt: number;
  updatedAt?: number;
  autoDismissMs: number;
  pinned?: boolean;
}

interface NotificationContextValue {
  notification: GlobalNotification | null;
  notifications: GlobalNotification[];
  notify: {
    success: (message: string, title?: string, details?: string, meta?: NotificationMeta) => void;
    error: (message: string, title?: string, details?: string, meta?: NotificationMeta) => void;
    warn: (message: string, title?: string, details?: string, meta?: NotificationMeta) => void;
    info: (message: string, title?: string, details?: string, meta?: NotificationMeta) => void;
    dismiss: (id: string) => void;
    pin: (id: string, pinned?: boolean) => void;
    clear: () => void;
  };
}

const NotificationContext = createContext<NotificationContextValue | null>(null);

const MAX_ACTIVE_ALERTS = 4;

export function defaultAutoDismissMs(type: NotificationType, meta?: NotificationMeta): number {
  if (meta?.autoDismissMs !== undefined) return meta.autoDismissMs;
  if (type === "error") return 0; // Errors remain pinned until user dismisses
  if (type === "warn") return 12000;
  return 8000;
}

/**
 * Extract structured message + technical diagnostic details from ApiError / Error.
 */
export function buildAlertDetails(
  err: unknown,
  extra?: Partial<NotificationMeta> & { context?: string; fallback?: string }
): { message: string; details?: string; meta: NotificationMeta } {
  const meta: NotificationMeta = {
    source: "action",
    timestamp: new Date().toISOString(),
    ...extra,
  };

  if (err instanceof ApiError || (err && typeof err === "object" && "status" in err && err instanceof Error)) {
    const apiErr = err as ApiError;
    meta.statusCode = apiErr.status || meta.statusCode;
    meta.code = apiErr.code || meta.code;
    meta.method = apiErr.method || meta.method;
    meta.endpoint = apiErr.endpoint || meta.endpoint;
    meta.durationMs = apiErr.durationMs ?? meta.durationMs;
    if (apiErr.timestamp) meta.timestamp = apiErr.timestamp;

    const lines: string[] = [];
    if (extra?.context) lines.push(`Operation: ${extra.context}`);
    if (meta.target) lines.push(`Target:    ${meta.target}`);
    if (meta.endpoint) {
      lines.push(
        `Request:   ${meta.method || "API"} /api${meta.endpoint}${
          meta.durationMs ? ` (${meta.durationMs}ms)` : ""
        }`
      );
    }
    if (meta.statusCode !== undefined) {
      lines.push(`HTTP Code: ${meta.statusCode}${meta.code ? ` [${meta.code}]` : ""}`);
    }
    lines.push(`Timestamp: ${meta.timestamp}`);
    if (apiErr.body && Object.keys(apiErr.body).length > 0) {
      try {
        lines.push(`Response:\n${JSON.stringify(apiErr.body, null, 2)}`);
      } catch {
        // Ignore serialization issues
      }
    }
    return {
      message: apiErr.message || extra?.fallback || "Request failed",
      details: lines.length > 0 ? lines.join("\n") : undefined,
      meta,
    };
  }

  if (err instanceof Error) {
    const lines: string[] = [];
    if (extra?.context) lines.push(`Operation: ${extra.context}`);
    if (meta.target) lines.push(`Target:    ${meta.target}`);
    lines.push(`Timestamp: ${meta.timestamp}`);
    lines.push(`Error:     ${err.name}: ${err.message}`);
    if (err.stack) {
      const topFrames = err.stack.split("\n").slice(1, 4).join("\n").trim();
      if (topFrames) lines.push(`Trace:\n${topFrames}`);
    }
    return {
      message: err.message || extra?.fallback || "Unexpected error",
      details: lines.join("\n"),
      meta,
    };
  }

  return {
    message: typeof err === "string" && err.trim() ? err : extra?.fallback || "Unexpected error",
    details: extra?.context ? `Operation: ${extra.context}\nTimestamp: ${meta.timestamp}` : undefined,
    meta,
  };
}

/**
 * Dispatch a notification from anywhere in the application (even outside React).
 */
export function showGlobalNotification(
  type: NotificationType,
  message: string,
  title?: string,
  details?: string,
  meta?: NotificationMeta
) {
  if (typeof window === "undefined") return;
  window.dispatchEvent(
    new CustomEvent("dp:global-notify", {
      detail: { type, message, title, details, meta },
    })
  );
}

function normalizeMatchText(s?: string): string {
  return (s || "").toLowerCase().replace(/[^a-z0-9]+/g, " ").trim();
}

function formatClockTime(ms: number): string {
  try {
    return new Date(ms).toLocaleTimeString([], {
      hour12: false,
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
    });
  } catch {
    return "";
  }
}

function formatRelativeAge(createdAt: number, nowMs: number): string {
  const diffSec = Math.max(0, Math.floor((nowMs - createdAt) / 1000));
  if (diffSec < 3) return "just now";
  if (diffSec < 60) return `${diffSec}s ago`;
  const mins = Math.floor(diffSec / 60);
  if (mins < 60) return `${mins}m ago`;
  return `${Math.floor(mins / 60)}h ago`;
}

function appendUniqueLog(existing: string[], line: string): string[] {
  const clean = line.trim();
  if (!clean) return existing;
  const msgPart = clean.replace(/^\[\d{2}:\d{2}:\d{2}\]\s*/, "").toLowerCase();
  if (
    existing.some((e) => {
      const prevPart = e.replace(/^\[\d{2}:\d{2}:\d{2}\]\s*/, "").toLowerCase();
      return prevPart === msgPart;
    })
  ) {
    return existing;
  }
  return [...existing, clean].slice(-25);
}

function buildInitialLogs(
  nowMs: number,
  message: string,
  details?: string,
  meta?: NotificationMeta
): string[] {
  const clock = formatClockTime(nowMs);
  const stamp = clock ? `[${clock}] ` : "";
  let logs: string[] = [];
  if (details) {
    for (const rawLine of details.split("\n")) {
      const t = rawLine.trim();
      if (!t || t.startsWith("──")) continue;
      if (/^\[?\d{2}:\d{2}:\d{2}\]?/.test(t)) {
        logs = appendUniqueLog(logs, t);
      } else if (
        t.startsWith("Operation:") ||
        t.startsWith("Target:") ||
        t.startsWith("Request:") ||
        t.startsWith("HTTP Code:") ||
        t.startsWith("Action:") ||
        t.startsWith("Folder:") ||
        t.startsWith("Dump:") ||
        t.startsWith("Error:")
      ) {
        logs = appendUniqueLog(logs, `${stamp}${t}`);
      }
    }
  }
  if (meta?.endpoint && !logs.some((l) => l.includes(meta.endpoint!))) {
    logs = appendUniqueLog(
      logs,
      `${stamp}${meta.method || "API"} /api${meta.endpoint}${
        meta.statusCode !== undefined ? ` -> HTTP ${meta.statusCode}` : ""
      }${meta.durationMs !== undefined ? ` (${meta.durationMs}ms)` : ""}`
    );
  }
  if (message.trim()) {
    logs = appendUniqueLog(logs, `${stamp}${message.trim()}`);
  }
  return logs;
}

function mergeSeverity(prevType: NotificationType, nextType: NotificationType): NotificationType {
  if (prevType === "error" || nextType === "error") return "error";
  if (nextType === "warn" || prevType === "warn") return "warn";
  if (nextType === "success" || prevType === "success") return "success";
  return nextType;
}

function extractActionTokens(text?: string, dedupeKey?: string): string[] {
  const tokens = new Set<string>();
  if (text) {
    const quoted = text.match(/['"]([^'"]{2,80})['"]/g) || [];
    for (const q of quoted) {
      const clean = q.slice(1, -1).trim().toLowerCase();
      if (clean && !clean.includes(" ")) tokens.add(clean);
    }
    const slugs = text.match(/\b[a-z0-9][a-z0-9._-]*\/[a-z0-9._-]+\.php\b|\b[a-z0-9][a-z0-9_-]*\.php\b/gi) || [];
    for (const sl of slugs) {
      tokens.add(sl.toLowerCase());
    }
  }
  if (dedupeKey) {
    const parts = dedupeKey.split(":").map((p) => p.trim().toLowerCase()).filter(Boolean);
    const last = parts[parts.length - 1];
    if (last && (last.includes("/") || last.endsWith(".php") || parts.length >= 3)) {
      tokens.add(last);
    }
  }
  return Array.from(tokens);
}

const ACTION_TOPIC_GROUPS: string[][] = [
  ["plugin"],
  ["theme"],
  ["maintenance"],
  ["wp_debug", "wp debug", "debug", "caching", "search indexing", "takeover cron", "hotlink", "pass protect", "vuln protect", "feature"],
  ["database", "db", "sql", "import"],
  ["backup", "restore"],
  ["started", "stopped", "start", "stop", "runtime"],
  ["ssl", "certificate"],
  ["sync", "pulled", "pushed", "pull", "push"],
  ["wordpress installed", "wordpress"],
];

function shareActionTopic(a: string, b: string): boolean {
  for (const grp of ACTION_TOPIC_GROUPS) {
    if (grp.some((k) => a.includes(k)) && grp.some((k) => b.includes(k))) {
      return true;
    }
  }
  return false;
}

export interface IncomingNotificationPayload {
  type: NotificationType;
  message: string;
  title?: string;
  details?: string;
  meta?: NotificationMeta;
  now?: number;
}

/**
 * Pure coalescing reducer used by NotificationProvider so action alerts and
 * asynchronous backend SSE confirmations merge cleanly into one card marked Verified.
 */
export function coalesceNotificationList(
  prev: GlobalNotification[],
  incoming: IncomingNotificationPayload
): GlobalNotification[] {
  const { type, message, title, details, meta } = incoming;
  const now = incoming.now ?? Date.now();
  const autoDismissMs = defaultAutoDismissMs(type, meta);

  const incomingTarget = normalizeMatchText(meta?.target);
  const incomingCat = normalizeMatchText(meta?.category);
  const incomingMsg = normalizeMatchText(message);
  const incomingTitle = normalizeMatchText(title);
  const incomingCombined = `${incomingTitle} ${incomingMsg}`.trim();
  const incomingTokens = extractActionTokens(`${message} ${details || ""}`, meta?.dedupeKey);
  const incomingIsLive = Boolean(meta?.live || meta?.source === "live-sse");

  let matchIdx = -1;
  if (meta?.dedupeKey) {
    matchIdx = prev.findIndex((n) => n.meta?.dedupeKey === meta.dedupeKey);
  }
  if (matchIdx < 0 && meta?.eventId) {
    matchIdx = prev.findIndex((n) => n.meta?.eventId === meta.eventId);
  }

  if (matchIdx < 0) {
    let bestScore = 0;
    prev.forEach((n, idx) => {
      const ageMs = now - (n.updatedAt || n.createdAt);
      if (ageMs > 15000) return;

      const prevIsLive = Boolean(n.meta?.live || n.meta?.source === "live-sse");
      const isCrossSourceStreamPair = incomingIsLive !== prevIsLive;

      // Two explicit non-live actions with distinct dedupeKeys remain separate cards
      if (
        !isCrossSourceStreamPair &&
        meta?.dedupeKey &&
        n.meta?.dedupeKey &&
        meta.dedupeKey !== n.meta.dedupeKey
      ) {
        return;
      }

      const prevTarget = normalizeMatchText(n.meta?.target);
      const prevCat = normalizeMatchText(n.meta?.category);
      const prevMsg = normalizeMatchText(n.message);
      const prevTitle = normalizeMatchText(n.title);
      const prevCombined = `${prevTitle} ${prevMsg}`.trim();
      const prevTokens = extractActionTokens(`${n.message} ${n.details || ""}`, n.meta?.dedupeKey);

      if (
        incomingTokens.length > 0 &&
        prevTokens.length > 0 &&
        !incomingTokens.some((t) => prevTokens.includes(t))
      ) {
        return;
      }

      const compatibleCategory =
        !incomingCat || !prevCat || incomingCat === prevCat || incomingCat === "site" || prevCat === "site";
      const sameTarget = Boolean(incomingTarget && prevTarget && incomingTarget === prevTarget);
      const targetInMsg =
        (incomingTarget && prevMsg.includes(incomingTarget) && ageMs <= 8000) ||
        (prevTarget && incomingMsg.includes(prevTarget) && ageMs <= 8000);

      let score = 0;
      if (incomingMsg && prevMsg === incomingMsg && (!incomingTarget || !prevTarget || sameTarget)) {
        score = 100;
      } else if (sameTarget && compatibleCategory) {
        const sharedToken = incomingTokens.some((t) => prevTokens.includes(t));
        const sameTitle = Boolean(incomingTitle && prevTitle && incomingTitle === prevTitle);
        const sameTopic = shareActionTopic(incomingCombined, prevCombined);

        if (sharedToken) score = 95;
        else if (sameTitle && isCrossSourceStreamPair) score = 80;
        else if (sameTopic && isCrossSourceStreamPair) score = 65;
        else if (n.type === "info" && type !== "info") score = 55;
        else if (sameTitle) score = 50;
      } else if (targetInMsg && isCrossSourceStreamPair) {
        score = 40;
      }

      if (score > bestScore) {
        bestScore = score;
        matchIdx = idx;
      }
    });
  }

  if (matchIdx >= 0) {
    const existing = prev[matchIdx];
    const nextType = mergeSeverity(existing.type, type);
    const mergedAutoDismissMs =
      nextType === "error"
        ? 0
        : Math.max(existing.autoDismissMs || 0, defaultAutoDismissMs(nextType, meta));

    let mergedLogs = existing.logs ? [...existing.logs] : [];
    for (const l of buildInitialLogs(now, message, details, meta)) {
      mergedLogs = appendUniqueLog(mergedLogs, l);
    }

    const mergedDetails =
      details && existing.details && details !== existing.details
        ? existing.details.includes(details)
          ? existing.details
          : `${existing.details}\n\n── ${meta?.live ? "Server Event Stream" : "Action Update"} ──\n${details}`
        : details || existing.details;

    const nextMessage =
      nextType === "error"
        ? type === "error"
          ? message
          : existing.message
        : meta?.source === "live-sse" && existing.meta?.source === "action" && existing.type === type
        ? existing.message
        : message || existing.message;

    const copy = [...prev];
    copy[matchIdx] = {
      ...existing,
      type: nextType,
      title:
        nextType === "error" && type === "error"
          ? title || existing.title
          : existing.meta?.source === "action" && existing.type === nextType
          ? existing.title || title
          : title || existing.title,
      message: nextMessage,
      details: mergedDetails,
      logs: mergedLogs,
      updatedAt: now,
      autoDismissMs: mergedAutoDismissMs,
      pinned: nextType === "error" ? true : existing.pinned,
      meta: {
        ...existing.meta,
        ...meta,
        category: meta?.category || existing.meta?.category,
        target: meta?.target || existing.meta?.target,
        confirmedByServer: Boolean(
          existing.meta?.confirmedByServer ||
            (existing.meta?.source === "action" && incomingIsLive) ||
            (existing.meta?.live && meta?.source === "action")
        ),
        live: Boolean(existing.meta?.live || meta?.live),
        dedupeKey: existing.meta?.dedupeKey || meta?.dedupeKey,
        eventId: meta?.eventId || existing.meta?.eventId,
      },
    };
    return copy;
  }

  const initialLogs = buildInitialLogs(now, message, details, meta);
  const randSuffix =
    typeof globalThis.crypto?.randomUUID === "function"
      ? globalThis.crypto.randomUUID().slice(0, 8)
      : `${now.toString(36)}-${prev.length}`;
  const next: GlobalNotification = {
    id: `${now.toString(36)}-${randSuffix}`,
    type,
    message,
    title,
    details,
    logs: initialLogs,
    meta: {
      timestamp: new Date(now).toISOString(),
      ...meta,
    },
    createdAt: now,
    autoDismissMs,
    pinned: autoDismissMs === 0,
  };

  return [next, ...prev].slice(0, MAX_ACTIVE_ALERTS);
}

export function NotificationProvider({ children }: { children: ReactNode }) {
  const [notifications, setNotifications] = useState<GlobalNotification[]>([]);
  const auth = useOptionalAuth();
  const isAuthed = Boolean(auth?.user);

  const pushNotification = useCallback(
    (
      type: NotificationType,
      message: string,
      title?: string,
      details?: string,
      meta?: NotificationMeta
    ) => {
      const now = Date.now();

      setNotifications((prev) =>
        coalesceNotificationList(prev, { type, message, title, details, meta, now })
      );
    },
    []
  );

  // Singleton SSE stream for `/api/notifications/stream` shared across the entire app
  // (bell badge, Notifications page, and live toast banners all consume this one connection).
  useEffect(() => {
    if (!isAuthed || typeof EventSource === "undefined") return;
    const es = new EventSource(withDesktopToken("/api/notifications/stream"));
    es.onmessage = (event) => {
      if (!event?.data || event.data === "keepalive") return;
      let payload: LiveNotificationEvent;
      try {
        payload = JSON.parse(event.data) as LiveNotificationEvent;
      } catch {
        return;
      }
      emitNotificationStreamEvent(payload);

      if (!payload.message && !payload.title) return;
      const sev = (payload.severity || "info").toLowerCase();
      const type: NotificationType =
        sev === "critical" || sev === "error" || sev === "danger"
          ? "error"
          : sev === "warning" || sev === "warn"
          ? "warn"
          : sev === "success" || sev === "ok"
          ? "success"
          : "info";

      pushNotification(
        type,
        payload.message || payload.title || "Notification received",
        payload.title || undefined,
        payload.details || undefined,
        {
          source: "live-sse",
          live: true,
          category: payload.category || payload.target_type || undefined,
          target: payload.target_name || undefined,
          code: payload.action || undefined,
          timestamp: payload.created_at || new Date().toISOString(),
          eventId: payload.id || undefined,
        },
      );
    };
    es.onerror = () => {
      // Browser auto-reconnects EventSource on transient network errors
    };
    return () => es.close();
  }, [isAuthed, pushNotification]);

  // Handle custom window events
  useEffect(() => {
    const handler = (e: Event) => {
      const custom = e as CustomEvent<{
        type: NotificationType;
        message: string;
        title?: string;
        details?: string;
        meta?: NotificationMeta;
      }>;
      if (custom.detail) {
        pushNotification(
          custom.detail.type,
          custom.detail.message,
          custom.detail.title,
          custom.detail.details,
          custom.detail.meta
        );
      }
    };
    window.addEventListener("dp:global-notify", handler);
    return () => window.removeEventListener("dp:global-notify", handler);
  }, [pushNotification]);

  const dismiss = useCallback((id: string) => {
    setNotifications((prev) => prev.filter((n) => n.id !== id));
  }, []);

  const pin = useCallback((id: string, pinned = true) => {
    setNotifications((prev) =>
      prev.map((n) => (n.id === id ? { ...n, pinned } : n))
    );
  }, []);

  const clear = useCallback(() => {
    setNotifications([]);
  }, []);

  const notifySuccess = useCallback(
    (message: string, title?: string, details?: string, meta?: NotificationMeta) =>
      pushNotification("success", message, title, details, meta),
    [pushNotification]
  );
  const notifyError = useCallback(
    (message: string, title?: string, details?: string, meta?: NotificationMeta) =>
      pushNotification("error", message, title, details, meta),
    [pushNotification]
  );
  const notifyWarn = useCallback(
    (message: string, title?: string, details?: string, meta?: NotificationMeta) =>
      pushNotification("warn", message, title, details, meta),
    [pushNotification]
  );
  const notifyInfo = useCallback(
    (message: string, title?: string, details?: string, meta?: NotificationMeta) =>
      pushNotification("info", message, title, details, meta),
    [pushNotification]
  );

  const notify = useMemo(
    () => ({
      success: notifySuccess,
      error: notifyError,
      warn: notifyWarn,
      info: notifyInfo,
      dismiss,
      pin,
      clear,
    }),
    [notifySuccess, notifyError, notifyWarn, notifyInfo, dismiss, pin, clear]
  );

  const contextValue = useMemo(
    () => ({
      notification: notifications[0] ?? null,
      notifications,
      notify,
    }),
    [notifications, notify]
  );

  return (
    <NotificationContext.Provider value={contextValue}>
      {children}
    </NotificationContext.Provider>
  );
}

export function useNotify() {
  const ctx = useContext(NotificationContext);
  if (!ctx) {
    return {
      notification: null,
      notifications: [] as GlobalNotification[],
      notify: {
        success: (msg: string, title?: string, details?: string, meta?: NotificationMeta) =>
          showGlobalNotification("success", msg, title, details, meta),
        error: (msg: string, title?: string, details?: string, meta?: NotificationMeta) =>
          showGlobalNotification("error", msg, title, details, meta),
        warn: (msg: string, title?: string, details?: string, meta?: NotificationMeta) =>
          showGlobalNotification("warn", msg, title, details, meta),
        info: (msg: string, title?: string, details?: string, meta?: NotificationMeta) =>
          showGlobalNotification("info", msg, title, details, meta),
        dismiss: () => {},
        pin: () => {},
        clear: () => {},
      },
    };
  }
  return ctx;
}

function getTypeStyle(type: NotificationType) {
  switch (type) {
    case "success":
      return {
        border: "border-l-rust-400 border-rust-500/35",
        badge: "bg-rust-500/20 text-rust-300 border-rust-500/40",
        bar: "bg-rust-400",
        iconColor: "text-rust-400",
        dot: "bg-rust-400",
        defaultTitle: "Action Successful",
        icon: (
          <svg className="w-5 h-5" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth="2.2">
            <path strokeLinecap="round" strokeLinejoin="round" d="M9 12.75 11.25 15 15 9.75M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0Z" />
          </svg>
        ),
      };
    case "error":
      return {
        border: "border-l-danger-400 border-danger-500/45",
        badge: "bg-danger-500/20 text-danger-300 border-danger-500/40",
        bar: "bg-danger-400",
        iconColor: "text-danger-400",
        dot: "bg-danger-400",
        defaultTitle: "Action Failed",
        icon: (
          <svg className="w-5 h-5" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth="2.2">
            <path strokeLinecap="round" strokeLinejoin="round" d="M12 9v3.75m9-.75a9 9 0 1 1-18 0 9 9 0 0 1 18 0Zm-9 3.75h.008v.008H12v-.008Z" />
          </svg>
        ),
      };
    case "warn":
      return {
        border: "border-l-warn-400 border-warn-500/40",
        badge: "bg-warn-500/20 text-warn-400 border-warn-500/40",
        bar: "bg-warn-400",
        iconColor: "text-warn-400",
        dot: "bg-warn-400",
        defaultTitle: "Warning",
        icon: (
          <svg className="w-5 h-5" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth="2.2">
            <path strokeLinecap="round" strokeLinejoin="round" d="M12 9v3.75m-9.303 3.376c-.866 1.5.217 3.374 1.948 3.374h14.71c1.73 0 2.813-1.874 1.948-3.374L13.949 3.378c-.866-1.5-3.032-1.5-3.898 0L2.697 16.126ZM12 15.75h.007v.008H12v-.008Z" />
          </svg>
        ),
      };
    case "info":
    default:
      return {
        border: "border-l-accent-400 border-accent-500/40",
        badge: "bg-accent-500/20 text-accent-300 border-accent-500/40",
        bar: "bg-accent-400",
        iconColor: "text-accent-400",
        dot: "bg-accent-400",
        defaultTitle: "Live Notice",
        icon: (
          <svg className="w-5 h-5" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth="2.2">
            <path strokeLinecap="round" strokeLinejoin="round" d="m11.25 11.25.041-.02a.75.75 0 0 1 1.063.852l-.708 2.836a.75.75 0 0 0 1.063.853l.041-.021M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0Zm-9-3.75h.008v.008H12V8.25Z" />
          </svg>
        ),
      };
  }
}

export function NotificationCard({
  item,
  nowMs,
  onDismiss,
  onTogglePin,
}: {
  item: GlobalNotification;
  nowMs: number;
  onDismiss: (id: string) => void;
  onTogglePin: (id: string, pinned: boolean) => void;
}) {
  const [expanded, setExpanded] = useState(false);
  const [hovered, setHovered] = useState(false);
  const [copied, setCopied] = useState(false);
  // Zero-interval auto-dismiss: single setTimeout paused cleanly on hover/sticky,
  // while the visual countdown bar animates purely on the GPU via CSS keyframes.
  const remainingRef = useRef<number>(item.autoDismissMs);
  const startedAtRef = useRef<number>(Date.now());

  const isSticky = Boolean(item.pinned || expanded || item.autoDismissMs <= 0);
  const styles = getTypeStyle(item.type);

  // Reset countdown when card is updated in-place by SSE confirmation
  useEffect(() => {
    remainingRef.current = item.autoDismissMs;
    startedAtRef.current = Date.now();
  }, [item.updatedAt, item.autoDismissMs]);

  useEffect(() => {
    if (isSticky || hovered || remainingRef.current <= 0) {
      return;
    }

    startedAtRef.current = Date.now();
    const timer = setTimeout(() => {
      remainingRef.current = 0;
      onDismiss(item.id);
    }, remainingRef.current);

    return () => {
      clearTimeout(timer);
      const elapsed = Date.now() - startedAtRef.current;
      remainingRef.current = Math.max(0, remainingRef.current - elapsed);
    };
  }, [isSticky, hovered, item.id, item.updatedAt, item.autoDismissMs, onDismiss]);

  const diagnosticDump = (() => {
    const metaLines: string[] = [];
    metaLines.push(`Title:     ${item.title || styles.defaultTitle}`);
    metaLines.push(`Status:    ${item.type.toUpperCase()}`);
    metaLines.push(`Message:   ${item.message}`);
    metaLines.push(`Time:      ${item.meta?.timestamp || new Date(item.createdAt).toISOString()}`);
    if (item.meta?.target) metaLines.push(`Target:    ${item.meta.target}`);
    if (item.meta?.endpoint) {
      metaLines.push(
        `Endpoint:  ${item.meta.method || "API"} /api${item.meta.endpoint}${
          item.meta.statusCode !== undefined ? ` -> HTTP ${item.meta.statusCode}` : ""
        }${item.meta.durationMs !== undefined ? ` (${item.meta.durationMs}ms)` : ""}`
      );
    } else if (item.meta?.statusCode !== undefined) {
      metaLines.push(`HTTP Code: ${item.meta.statusCode}`);
    }
    if (item.meta?.confirmedByServer) {
      metaLines.push(`Stream:    Confirmed via real-time SSE event`);
    } else if (item.meta?.live) {
      metaLines.push(`Stream:    Real-time SSE event`);
    }
    if (item.details) {
      metaLines.push("");
      metaLines.push(item.details);
    }
    if (item.logs && item.logs.length > 0) {
      metaLines.push("");
      metaLines.push("── Event Log ──");
      for (const l of item.logs) metaLines.push(l);
    }
    return metaLines.join("\n");
  })();

  const fullDetailsText = item.details
    ? item.meta?.endpoint && !item.details.includes("Request:")
      ? `${item.details}\n\n── Request Telemetry ──\n${item.meta.method || "API"} /api${item.meta.endpoint}${item.meta.statusCode !== undefined ? ` -> HTTP ${item.meta.statusCode}` : ""}${item.meta.durationMs !== undefined ? ` (${item.meta.durationMs}ms)` : ""}`
      : item.details
    : diagnosticDump;

  const hasRichDetails = Boolean(
    item.details ||
      (item.logs && item.logs.length > 0) ||
      item.meta?.endpoint ||
      item.meta?.statusCode !== undefined ||
      item.meta?.durationMs !== undefined
  );

  const handleCopy = async () => {
    try {
      await navigator.clipboard.writeText(diagnosticDump);
      setCopied(true);
      setTimeout(() => setCopied(false), 1800);
    } catch {
      // Clipboard API may be unavailable in headless tests
    }
  };

  const ageLabel = formatRelativeAge(item.updatedAt || item.createdAt, nowMs);
  const clockLabel = formatClockTime(item.updatedAt || item.createdAt);
  const isFresh = nowMs - (item.updatedAt || item.createdAt) < 4000;

  return (
    <div
      role={item.type === "error" ? "alert" : "status"}
      onMouseEnter={() => setHovered(true)}
      onMouseLeave={() => setHovered(false)}
      className={`pointer-events-auto relative overflow-hidden rounded-xl border border-l-4 bg-dark-800/95 text-dark-100 backdrop-blur-md shadow-2xl transition-all animate-alert-in ${styles.border}`}
    >
      <div className="p-2.5 pr-2">
        <div className="flex items-start justify-between gap-2">
          <div className="flex items-start gap-2 min-w-0 flex-1">
            <div className={`mt-0.5 shrink-0 ${styles.iconColor}`}>{styles.icon}</div>

            <div className="min-w-0 flex-1">
              <div className="flex items-center justify-between gap-2 flex-wrap">
                <div className="flex items-center gap-1.5 flex-wrap">
                  <span
                    className={`inline-flex items-center gap-1.5 text-[10px] uppercase font-bold tracking-wider px-2 py-0.5 rounded-full border ${styles.badge}`}
                  >
                    {isFresh && (
                      <span className={`w-1.5 h-1.5 rounded-full animate-ping ${styles.dot}`} />
                    )}
                    {item.title || styles.defaultTitle}
                  </span>

                  {item.meta?.live && (
                    <span className="inline-flex items-center gap-1 text-[10px] font-mono uppercase px-1.5 py-0.5 rounded bg-emerald-500/15 text-emerald-300 border border-emerald-500/30">
                      <span className="w-1.5 h-1.5 rounded-full bg-emerald-400 animate-pulse" />
                      {item.meta.confirmedByServer ? "Verified" : "Live"}
                    </span>
                  )}

                  {item.meta?.category && (
                    <span className="text-[10px] font-mono uppercase px-1.5 py-0.5 rounded bg-dark-700/80 text-dark-300 border border-dark-600/60">
                      {item.meta.category}
                    </span>
                  )}
                </div>

                <span
                  className="text-[10px] font-mono text-dark-400 shrink-0 tabular-nums"
                  title={item.meta?.timestamp}
                >
                  {clockLabel} · {ageLabel}
                </span>
              </div>

              <p className={`text-xs leading-snug font-medium text-dark-50 mt-1 break-words ${expanded ? "" : "line-clamp-2"}`}>
                {item.message}
              </p>

              {/* Inline telemetry / metadata chips (visible when expanded) */}
              {expanded && (item.meta?.target ||
                item.meta?.endpoint ||
                item.meta?.statusCode !== undefined ||
                item.meta?.durationMs !== undefined) && (
                <div className="mt-2 flex items-center gap-1.5 flex-wrap text-[11px] font-mono">
                  {item.meta?.target && (
                    <span className="px-1.5 py-0.5 rounded bg-dark-900/80 border border-dark-700 text-dark-200 truncate max-w-[200px]">
                      {item.meta.target}
                    </span>
                  )}
                  {item.meta?.statusCode !== undefined && (
                    <span
                      className={`px-1.5 py-0.5 rounded border ${
                        item.meta.statusCode >= 400
                          ? "bg-danger-500/15 border-danger-500/30 text-danger-300"
                          : "bg-rust-500/15 border-rust-500/30 text-rust-300"
                      }`}
                    >
                      HTTP {item.meta.statusCode}
                    </span>
                  )}
                  {item.meta?.durationMs !== undefined && (
                    <span className="px-1.5 py-0.5 rounded bg-dark-900/80 border border-dark-700 text-dark-300 tabular-nums">
                      {item.meta.durationMs}ms
                    </span>
                  )}
                  {item.meta?.endpoint && (
                    <span className="px-1.5 py-0.5 rounded bg-dark-900/80 border border-dark-700 text-dark-300 truncate max-w-[240px]">
                      {item.meta.method ? `${item.meta.method} ` : ""}
                      {item.meta.endpoint}
                    </span>
                  )}
                </div>
              )}

              {/* Actions bar: concise toggle while minimized; Copy/Keep Open shown when expanded */}
              {(hasRichDetails || item.autoDismissMs > 0) && (
                <div className="mt-1 flex items-center gap-3 flex-wrap">
                  {hasRichDetails && (
                    <button
                      type="button"
                      onClick={() => setExpanded((v) => !v)}
                      className="text-[11px] font-mono text-dark-300 hover:text-dark-50 underline underline-offset-2 transition-colors"
                    >
                      {expanded
                        ? "Hide Details"
                        : item.logs && item.logs.length > 1
                        ? `Expand Details (${item.logs.length} logs)`
                        : "Expand Details"}
                    </button>
                  )}

                  {expanded && hasRichDetails && (
                    <button
                      type="button"
                      onClick={handleCopy}
                      className="text-[11px] font-mono text-dark-400 hover:text-dark-100 transition-colors"
                    >
                      {copied ? "Copied ✓" : "Copy Log"}
                    </button>
                  )}

                  {expanded && item.autoDismissMs > 0 && (
                    <button
                      type="button"
                      onClick={() => onTogglePin(item.id, !item.pinned)}
                      className="text-[11px] font-mono text-dark-400 hover:text-dark-100 transition-colors"
                    >
                      {item.pinned ? "Unpin" : hovered ? "Paused" : "Keep Open"}
                    </button>
                  )}
                </div>
              )}

              {expanded && hasRichDetails && (
                <pre className="mt-2 p-2.5 bg-dark-950/90 text-dark-200 border border-dark-700/80 rounded-lg text-[11px] leading-relaxed font-mono overflow-x-auto max-h-56 whitespace-pre-wrap break-words select-text">
                  {fullDetailsText}
                  {item.logs && item.logs.length > 0 && !fullDetailsText.includes(item.logs[0])
                    ? `\n\n── Timeline Logs (${item.logs.length}) ──\n${item.logs.join("\n")}`
                    : ""}
                </pre>
              )}
            </div>
          </div>

          <button
            type="button"
            onClick={() => onDismiss(item.id)}
            className="p-1 rounded-lg text-dark-400 hover:text-dark-50 hover:bg-dark-700/60 transition-colors shrink-0"
            title="Dismiss notification"
            aria-label="Dismiss notification"
          >
            <svg className="w-4 h-4" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth="2.2">
              <path strokeLinecap="round" strokeLinejoin="round" d="M6 18 18 6M6 6l12 12" />
            </svg>
          </button>
        </div>
      </div>

      {/* Live auto-dismiss countdown progress strip (pure CSS animation, zero JS timer re-renders) */}
      {!isSticky && item.autoDismissMs > 0 && (
        <div className="h-0.5 w-full bg-dark-700/60 overflow-hidden">
          <div
            key={`${item.id}-${item.updatedAt}-${item.autoDismissMs}`}
            className={`h-full w-full origin-left ${styles.bar}`}
            style={{
              animationName: "dp-toast-countdown",
              animationDuration: `${item.autoDismissMs}ms`,
              animationTimingFunction: "linear",
              animationFillMode: "forwards",
              animationPlayState: hovered ? "paused" : "running",
            }}
          />
        </div>
      )}
    </div>
  );
}

/**
 * Live floating real-time alert stack rendered across page layouts.
 */
export function GlobalNotificationBanner() {
  const { notifications, notify } = useNotify();
  const [nowMs, setNowMs] = useState<number>(() => Date.now());

  useEffect(() => {
    if (notifications.length === 0) return;
    setNowMs(Date.now());
    const id = setInterval(() => setNowMs(Date.now()), 1000);
    return () => clearInterval(id);
  }, [notifications.length]);

  if (notifications.length === 0) return null;

  return (
    <div
      aria-live="polite"
      className={`fixed ${isDesktopApp() ? "bottom-14" : "bottom-5"} right-5 z-[60] w-[min(94vw,430px)] flex flex-col gap-2.5 pointer-events-none`}
    >
      {notifications.length > 1 && (
        <div className="pointer-events-auto flex items-center justify-between px-3 py-1.5 rounded-lg bg-dark-900/90 border border-dark-700/80 backdrop-blur-md text-[11px] font-mono text-dark-300 shadow-lg">
          <span className="inline-flex items-center gap-1.5">
            <span className="w-2 h-2 rounded-full bg-rust-400 animate-pulse" />
            {notifications.length} active alerts
          </span>
          <button
            type="button"
            onClick={() => notify.clear()}
            className="text-dark-200 hover:text-dark-50 underline underline-offset-2"
          >
            Dismiss All
          </button>
        </div>
      )}

      {notifications.map((item) => (
        <NotificationCard
          key={item.id}
          item={item}
          nowMs={nowMs}
          onDismiss={notify.dismiss}
          onTogglePin={notify.pin}
        />
      ))}
    </div>
  );
}

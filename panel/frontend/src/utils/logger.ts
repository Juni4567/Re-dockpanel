import { getDesktopAuthHeaders } from "../api";
import { isDesktopApp } from "./desktop";

export type LogLevel = "error" | "warn" | "info";

let sessionCorrelationId: string | null = null;
let forwardingInFlight = false;
let windowStartMs = 0;
let sentInWindow = 0;
let globalHandlersInstalled = false;

const MAX_FORWARDS_PER_MINUTE = 30;
const MAX_MESSAGE_CHARS = 2000;
const MAX_STACK_CHARS = 4000;

/** Returns a stable correlation ID for the current browser/WebView session. */
export function getSessionCorrelationId(): string {
  if (!sessionCorrelationId) {
    sessionCorrelationId =
      typeof globalThis.crypto?.randomUUID === "function"
        ? globalThis.crypto.randomUUID()
        : `dp-${Date.now().toString(36)}`;
  }
  return sessionCorrelationId;
}

function serializeArgs(args: unknown[]): { message: string; stack?: string } {
  let stack: string | undefined;
  const parts = args.map((arg) => {
    if (arg instanceof Error) {
      if (!stack && arg.stack) stack = arg.stack.slice(0, MAX_STACK_CHARS);
      return `${arg.name}: ${arg.message}`;
    }
    if (typeof arg === "string") return arg;
    try {
      return JSON.stringify(arg);
    } catch {
      return String(arg);
    }
  });
  return {
    message: parts.join(" ").slice(0, MAX_MESSAGE_CHARS),
    stack,
  };
}

function shouldForwardDesktopLog(): boolean {
  if (!isDesktopApp()) return false;
  if (typeof fetch !== "function") return false;
  if (forwardingInFlight) return false;
  const now = Date.now();
  if (now - windowStartMs >= 60_000) {
    windowStartMs = now;
    sentInWindow = 0;
  }
  if (sentInWindow >= MAX_FORWARDS_PER_MINUTE) return false;
  sentInWindow += 1;
  return true;
}

function forwardToDesktop(level: LogLevel, args: unknown[]): void {
  if (!shouldForwardDesktopLog()) return;
  const { message, stack } = serializeArgs(args);
  if (!message) return;

  const payload = {
    level,
    correlation_id: getSessionCorrelationId(),
    message,
    stack: stack ?? null,
    route: typeof window !== "undefined" && window.location ? window.location.pathname : null,
    timestamp: new Date().toISOString(),
  };

  forwardingInFlight = true;
  try {
    void fetch("/api/client-logs", {
      method: "POST",
      credentials: "same-origin",
      keepalive: true,
      headers: {
        "Content-Type": "application/json",
        ...getDesktopAuthHeaders(),
      },
      body: JSON.stringify(payload),
    })
      .catch(() => {})
      .finally(() => {
        forwardingInFlight = false;
      });
  } catch {
    forwardingInFlight = false;
  }
}

/**
 * Structured frontend logger:
 * - Emits to browser console in DEV builds tagged with the session correlation ID.
 * - Forwards production Desktop errors/warnings to `POST /api/client-logs` so WebView2
 *   failures are captured inside `<config_dir>/logs/desktop.log` instead of disappearing.
 */
export const logger = {
  error: (...args: unknown[]) => {
    const cid = getSessionCorrelationId();
    if (import.meta.env.DEV) {
      console.error(`[cid=${cid.slice(0, 8)}]`, ...args);
    }
    forwardToDesktop("error", args);
  },
  warn: (...args: unknown[]) => {
    const cid = getSessionCorrelationId();
    if (import.meta.env.DEV) {
      console.warn(`[cid=${cid.slice(0, 8)}]`, ...args);
    }
    forwardToDesktop("warn", args);
  },
  info: (...args: unknown[]) => {
    const cid = getSessionCorrelationId();
    if (import.meta.env.DEV) {
      console.info(`[cid=${cid.slice(0, 8)}]`, ...args);
    }
  },
};

/** Attaches once-per-window unhandled error & promise rejection listeners routed to `logger`. */
export function installGlobalErrorLogger(): void {
  if (globalHandlersInstalled || typeof window === "undefined" || typeof window.addEventListener !== "function") {
    return;
  }
  globalHandlersInstalled = true;
  window.addEventListener("error", (event) => {
    logger.error("Unhandled window error:", event.error ?? event.message);
  });
  window.addEventListener("unhandledrejection", (event) => {
    logger.error("Unhandled promise rejection:", event.reason);
  });
}

/** Test-only helper to reset rate-limiter state between assertions. */
export function __resetLoggerStateForTests(): void {
  forwardingInFlight = false;
  windowStartMs = 0;
  sentInWindow = 0;
}

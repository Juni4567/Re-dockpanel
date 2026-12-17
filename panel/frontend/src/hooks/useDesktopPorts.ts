import { useCallback, useEffect, useState } from "react";
import { api } from "../api";
import { isDesktopApp } from "../utils/desktop";
import { buildSiteExternalUrl } from "../components/PortConflictModal";

export interface DesktopPortsState {
  activePort: number;
  sslPort: number | null;
  setSslPort: (port: number | null) => void;
  loading: boolean;
  refresh: () => Promise<void>;
  buildSiteUrl: (domain: string, sslEnabled?: boolean) => string;
}

interface CachedDesktopPorts {
  activePort: number;
  sslPort: number | null;
}

let cachedDesktopPorts: CachedDesktopPorts | null = null;
let inFlightDesktopPorts: Promise<CachedDesktopPorts> | null = null;
const portListeners = new Set<(ports: CachedDesktopPorts) => void>();

function notifyDesktopPortListeners(ports: CachedDesktopPorts): void {
  for (const listener of portListeners) {
    listener(ports);
  }
}

/** Resets shared module-level desktop port cache & in-flight state (for tests). */
export function resetDesktopPortsCache(): void {
  cachedDesktopPorts = null;
  inFlightDesktopPorts = null;
}

async function fetchSharedDesktopPorts(forceRefresh = false): Promise<CachedDesktopPorts> {
  if (!forceRefresh && cachedDesktopPorts) {
    return cachedDesktopPorts;
  }
  if (!forceRefresh && inFlightDesktopPorts) {
    return inFlightDesktopPorts;
  }

  let req!: Promise<CachedDesktopPorts>;
  req = api
    .get<{ active_port?: number; ssl_port?: number | null }>("/health")
    .then((h) => {
      const next: CachedDesktopPorts = {
        activePort: typeof h?.active_port === "number" && h.active_port > 0 ? h.active_port : 80,
        sslPort: typeof h?.ssl_port === "number" && h.ssl_port > 0 ? h.ssl_port : null,
      };
      cachedDesktopPorts = next;
      notifyDesktopPortListeners(next);
      return next;
    })
    .catch(() => ({
      activePort: cachedDesktopPorts?.activePort ?? 80,
      sslPort: cachedDesktopPorts?.sslPort ?? null,
    }))
    .finally(() => {
      if (inFlightDesktopPorts === req) {
        inFlightDesktopPorts = null;
      }
    });

  inFlightDesktopPorts = req;
  return req;
}

/**
 * Fetches the active Desktop HTTP & local HTTPS router ports from `/health`
 * with a shared module-level subscription so multiple consumers reuse one call.
 * In Cloud mode, returns standard ports (80 / null) without network calls.
 */
export function useDesktopPorts(enabled = true): DesktopPortsState {
  const desktop = isDesktopApp();
  const [activePort, setActivePort] = useState<number>(() =>
    desktop && cachedDesktopPorts ? cachedDesktopPorts.activePort : 80,
  );
  const [sslPort, setSslPortState] = useState<number | null>(() =>
    desktop && cachedDesktopPorts ? cachedDesktopPorts.sslPort : null,
  );
  const [loading, setLoading] = useState<boolean>(
    desktop && enabled && cachedDesktopPorts === null,
  );

  useEffect(() => {
    if (!desktop) return;
    const listener = (ports: CachedDesktopPorts) => {
      setActivePort(ports.activePort);
      setSslPortState(ports.sslPort);
    };
    portListeners.add(listener);
    return () => {
      portListeners.delete(listener);
    };
  }, [desktop]);

  const fetchPorts = useCallback(
    async (forceRefresh = false, isCancelled?: () => boolean) => {
      if (!desktop || !enabled) {
        setLoading(false);
        return;
      }
      if (!forceRefresh && cachedDesktopPorts) {
        setActivePort(cachedDesktopPorts.activePort);
        setSslPortState(cachedDesktopPorts.sslPort);
        setLoading(false);
        return;
      }
      setLoading(true);
      try {
        const next = await fetchSharedDesktopPorts(forceRefresh);
        if (!isCancelled?.()) {
          setActivePort(next.activePort);
          setSslPortState(next.sslPort);
        }
      } finally {
        if (!isCancelled?.()) setLoading(false);
      }
    },
    [desktop, enabled],
  );

  useEffect(() => {
    if (!desktop || !enabled) {
      setLoading(false);
      return;
    }
    if (cachedDesktopPorts) {
      setActivePort(cachedDesktopPorts.activePort);
      setSslPortState(cachedDesktopPorts.sslPort);
      setLoading(false);
      return;
    }
    let cancelled = false;
    void fetchPorts(false, () => cancelled);
    return () => {
      cancelled = true;
    };
  }, [desktop, enabled, fetchPorts]);

  const setSslPort = useCallback(
    (port: number | null) => {
      setSslPortState(port);
      if (desktop) {
        const next: CachedDesktopPorts = {
          activePort: cachedDesktopPorts?.activePort ?? activePort,
          sslPort: port,
        };
        cachedDesktopPorts = next;
        notifyDesktopPortListeners(next);
      }
    },
    [desktop, activePort],
  );

  const buildSiteUrl = useCallback(
    (domain: string, sslEnabled = false): string => {
      if (desktop) {
        return sslEnabled && sslPort
          ? buildSiteExternalUrl(domain, sslPort, true)
          : buildSiteExternalUrl(domain, activePort, false);
      }
      return buildSiteExternalUrl(domain, undefined, sslEnabled);
    },
    [desktop, activePort, sslPort],
  );

  return {
    activePort,
    sslPort,
    setSslPort,
    loading,
    refresh: () => fetchPorts(true),
    buildSiteUrl,
  };
}

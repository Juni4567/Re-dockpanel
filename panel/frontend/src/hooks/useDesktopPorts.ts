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

/**
 * Fetches the active Desktop HTTP & local HTTPS router ports from `/health`
 * with abort safety. In Cloud mode, returns standard ports (80 / null) without network calls.
 */
export function useDesktopPorts(enabled = true): DesktopPortsState {
  const desktop = isDesktopApp();
  const [activePort, setActivePort] = useState<number>(80);
  const [sslPort, setSslPort] = useState<number | null>(null);
  const [loading, setLoading] = useState<boolean>(desktop && enabled);

  const fetchPorts = useCallback(
    async (signal?: AbortSignal) => {
      if (!desktop || !enabled) {
        setLoading(false);
        return;
      }
      setLoading(true);
      try {
        const h = await api.get<{ active_port?: number; ssl_port?: number | null }>(
          "/health",
          signal ? { signal } : undefined,
        );
        if (typeof h?.active_port === "number" && h.active_port > 0) {
          setActivePort(h.active_port);
        }
        if (typeof h?.ssl_port === "number" && h.ssl_port > 0) {
          setSslPort(h.ssl_port);
        } else {
          setSslPort(null);
        }
      } catch {
        // Keep safe defaults on abort or offline health check
      } finally {
        if (!signal?.aborted) setLoading(false);
      }
    },
    [desktop, enabled],
  );

  useEffect(() => {
    if (!desktop || !enabled) return;
    const ac = new AbortController();
    fetchPorts(ac.signal);
    return () => ac.abort();
  }, [desktop, enabled, fetchPorts]);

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
    refresh: () => fetchPorts(),
    buildSiteUrl,
  };
}

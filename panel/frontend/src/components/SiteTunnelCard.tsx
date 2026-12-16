import { useState, useEffect, useCallback } from "react";
import { api } from "../api";
import { openExternalUrl } from "../utils/desktop";

export interface TunnelStatusResponse {
  active: boolean;
  cloudflared_installed?: boolean;
  tunnel?: {
    domain: string;
    public_url: string;
    started_at: string;
    provider: string;
  } | null;
}

interface SiteTunnelCardProps {
  siteId: string;
  domain: string;
  initialStatus?: TunnelStatusResponse;
  onMessage?: (msg: { text: string; type: "success" | "error" }) => void;
}

export async function startSiteTunnel(siteId: string): Promise<TunnelStatusResponse> {
  return api.post<TunnelStatusResponse>(`/sites/${siteId}/tunnel/start`, {});
}

export async function stopSiteTunnel(siteId: string): Promise<TunnelStatusResponse> {
  return api.post<TunnelStatusResponse>(`/sites/${siteId}/tunnel/stop`, {});
}

export default function SiteTunnelCard({
  siteId,
  domain,
  initialStatus,
  onMessage,
}: SiteTunnelCardProps) {
  const [status, setStatus] = useState<TunnelStatusResponse | null>(initialStatus ?? null);
  const [busy, setBusy] = useState(false);
  const [copied, setCopied] = useState(false);
  const [error, setError] = useState("");

  const loadStatus = useCallback(async () => {
    try {
      const data = await api.get<TunnelStatusResponse>(`/sites/${siteId}/tunnel`);
      setStatus(data);
    } catch {
      // Non-fatal
    }
  }, [siteId]);

  useEffect(() => {
    if (!initialStatus) {
      loadStatus();
    }
  }, [loadStatus, initialStatus]);

  const handleToggle = async () => {
    setBusy(true);
    setError("");
    try {
      if (status?.active) {
        const res = await stopSiteTunnel(siteId);
        setStatus(res);
        onMessage?.({ text: `Stopped live share tunnel for ${domain}`, type: "success" });
      } else {
        const res = await startSiteTunnel(siteId);
        setStatus(res);
        onMessage?.({
          text: `Public preview live at ${res.tunnel?.public_url || "Cloudflare Tunnel"}`,
          type: "success",
        });
      }
    } catch (e) {
      const msg = e instanceof Error ? e.message : "Tunnel action failed";
      setError(msg);
      onMessage?.({ text: msg, type: "error" });
    } finally {
      setBusy(false);
    }
  };

  const handleCopy = async () => {
    const url = status?.tunnel?.public_url;
    if (!url) return;
    try {
      await navigator.clipboard.writeText(url);
      setCopied(true);
      setTimeout(() => setCopied(false), 1800);
    } catch {
      // Non-fatal
    }
  };

  const publicUrl = status?.tunnel?.public_url;

  return (
    <div className="mb-4 bg-dark-800 rounded-lg border border-dark-500 px-4 py-3 flex items-center justify-between gap-3 flex-wrap">
      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-2 flex-wrap">
          <span
            className={`inline-block w-2 h-2 rounded-full ${
              status?.active ? "bg-emerald-400 animate-pulse" : "bg-dark-400"
            }`}
          />
          <span className="text-xs font-mono uppercase tracking-wider text-dark-200 font-semibold">
            Live Share Tunnel
          </span>
          <span className="text-[11px] text-dark-400">
            {status?.active
              ? "Public HTTPS preview active via Cloudflare Quick Tunnel"
              : "Share this local site publicly for client review or webhook testing (no account required)"}
          </span>
        </div>
        {publicUrl && (
          <div className="mt-1.5 flex items-center gap-2 flex-wrap">
            <button
              type="button"
              onClick={() => openExternalUrl(publicUrl)}
              className="text-xs font-mono text-emerald-300 hover:underline break-all text-left"
            >
              {publicUrl}
            </button>
            <button
              type="button"
              onClick={handleCopy}
              className="px-2 py-0.5 bg-dark-700 hover:bg-dark-600 text-dark-100 rounded text-[11px] font-medium"
            >
              {copied ? "Copied!" : "Copy URL"}
            </button>
          </div>
        )}
        {error && <p className="mt-1 text-xs text-danger-400">{error}</p>}
      </div>
      <button
        type="button"
        disabled={busy}
        onClick={handleToggle}
        className={`px-3.5 py-1.5 rounded-lg text-xs font-medium shrink-0 disabled:opacity-50 ${
          status?.active
            ? "bg-danger-500/15 hover:bg-danger-500/25 text-danger-300 border border-danger-500/30"
            : "bg-rust-500 hover:bg-rust-600 text-white"
        }`}
      >
        {busy
          ? status?.active
            ? "Stopping..."
            : "Starting Tunnel..."
          : status?.active
          ? "Stop Live Link"
          : "Share Live Link"}
      </button>
    </div>
  );
}

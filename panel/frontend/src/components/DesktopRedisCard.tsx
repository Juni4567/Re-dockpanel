import { useState, useEffect, useCallback } from "react";
import { api } from "../api";

export interface RedisStatus {
  installed: boolean;
  running: boolean;
  host: string;
  port: number | null;
  binary_path: string | null;
  memory_used_human: string | null;
  keys_count: number | null;
  maxmemory_mb: number;
}

interface DesktopRedisCardProps {
  initialStatus?: RedisStatus;
  onMessage?: (msg: { text: string; type: "success" | "error" }) => void;
}

export async function startLocalRedis(): Promise<RedisStatus> {
  return api.post<RedisStatus>("/desktop/redis/start", {});
}

export async function stopLocalRedis(): Promise<{ ok: boolean; status?: RedisStatus }> {
  return api.post<{ ok: boolean; status?: RedisStatus }>("/desktop/redis/stop", {});
}

export async function flushLocalRedis(): Promise<{ ok: boolean }> {
  return api.post<{ ok: boolean }>("/desktop/redis/flush", {});
}

export default function DesktopRedisCard({ initialStatus, onMessage }: DesktopRedisCardProps) {
  const [status, setStatus] = useState<RedisStatus | null>(initialStatus ?? null);
  const [busy, setBusy] = useState<"start" | "stop" | "flush" | null>(null);

  const refresh = useCallback(async () => {
    try {
      const data = await api.get<RedisStatus>("/desktop/redis/status");
      setStatus(data);
    } catch {
      // Non-fatal
    }
  }, []);

  useEffect(() => {
    if (!initialStatus) {
      refresh();
    }
  }, [refresh, initialStatus]);

  const handleStart = async () => {
    setBusy("start");
    try {
      const next = await api.post<RedisStatus>("/desktop/redis/start", {});
      setStatus(next);
      onMessage?.({
        text: `Local Redis running on 127.0.0.1:${next.port ?? 6379} (auto-injected into site workers)`,
        type: "success",
      });
    } catch (e) {
      onMessage?.({ text: e instanceof Error ? e.message : "Failed to start Redis", type: "error" });
    } finally {
      setBusy(null);
    }
  };

  const handleStop = async () => {
    setBusy("stop");
    try {
      const res = await api.post<{ status?: RedisStatus }>("/desktop/redis/stop", {});
      if (res.status) setStatus(res.status);
      else await refresh();
      onMessage?.({ text: "Local Redis stopped", type: "success" });
    } catch (e) {
      onMessage?.({ text: e instanceof Error ? e.message : "Failed to stop Redis", type: "error" });
    } finally {
      setBusy(null);
    }
  };

  const handleFlush = async () => {
    setBusy("flush");
    try {
      await api.post("/desktop/redis/flush", {});
      await refresh();
      onMessage?.({ text: "Flushed all keys in local Redis (FLUSHALL)", type: "success" });
    } catch (e) {
      onMessage?.({ text: e instanceof Error ? e.message : "Failed to flush Redis", type: "error" });
    } finally {
      setBusy(null);
    }
  };

  const running = Boolean(status?.running);

  return (
    <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
      <div className="px-5 py-3 border-b border-dark-600 flex items-center justify-between gap-3">
        <div>
          <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">
            Local Redis Cache &amp; Queue
          </h3>
          <p className="text-xs text-dark-300 mt-0.5">
            On-demand loopback Redis (maxmemory {status?.maxmemory_mb ?? 128} MB, zero RDB/AOF disk writes). Automatically injects <code className="font-mono text-dark-200">REDIS_HOST</code> &amp; <code className="font-mono text-dark-200">REDIS_PORT</code> into PHP/Node workers.
          </p>
        </div>
        <span
          className={`px-2 py-0.5 rounded text-[11px] font-mono font-semibold ${
            running
              ? "bg-emerald-500/15 text-emerald-300 border border-emerald-500/30"
              : "bg-dark-700 text-dark-300 border border-dark-600"
          }`}
        >
          {running ? `RUNNING :${status?.port ?? 6379}` : status?.installed ? "STOPPED" : "NOT INSTALLED"}
        </span>
      </div>

      <div className="p-5 flex flex-wrap items-center justify-between gap-4">
        <div className="flex flex-wrap items-center gap-4 text-xs font-mono text-dark-300">
          <div>
            <span className="text-dark-400">Endpoint: </span>
            <span className="text-dark-100">{status?.host ?? "127.0.0.1"}:{status?.port ?? 6379}</span>
          </div>
          {running && (
            <>
              <div>
                <span className="text-dark-400">Memory: </span>
                <span className="text-dark-100">{status?.memory_used_human ?? "—"}</span>
              </div>
              <div>
                <span className="text-dark-400">Keys: </span>
                <span className="text-dark-100">{status?.keys_count ?? 0}</span>
              </div>
            </>
          )}
        </div>

        <div className="flex items-center gap-2">
          {!running ? (
            <button
              type="button"
              onClick={handleStart}
              disabled={busy !== null}
              className="px-3.5 py-1.5 rounded-lg bg-rust-500 text-white hover:bg-rust-600 disabled:opacity-50 text-xs font-medium transition-colors"
            >
              {busy === "start"
                ? status?.installed
                  ? "Starting Redis..."
                  : "Downloading & Starting (~4 MB)..."
                : status?.installed
                ? "Start Redis"
                : "Install & Start Redis"}
            </button>
          ) : (
            <>
              <button
                type="button"
                onClick={handleFlush}
                disabled={busy !== null}
                className="px-3 py-1.5 rounded-lg bg-warn-500/15 text-warn-300 border border-warn-500/30 hover:bg-warn-500/25 disabled:opacity-50 text-xs font-medium transition-colors"
              >
                {busy === "flush" ? "Flushing..." : "Flush All Keys"}
              </button>
              <button
                type="button"
                onClick={handleStop}
                disabled={busy !== null}
                className="px-3 py-1.5 rounded-lg bg-danger-500/15 text-danger-300 border border-danger-500/30 hover:bg-danger-500/25 disabled:opacity-50 text-xs font-medium transition-colors"
              >
                {busy === "stop" ? "Stopping..." : "Stop Redis"}
              </button>
            </>
          )}
        </div>
      </div>
    </div>
  );
}

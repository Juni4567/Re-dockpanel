import { useState, useEffect, useCallback } from "react";
import { api } from "../api";
import { isDesktopApp } from "../utils/desktop";
import { showGlobalNotification } from "../context/NotificationContext";

export interface AgentRuntimeResponse {
  manifest_path: string;
  manifest: {
    schema_version: number;
    updated_at: string;
    dockpanel_dir: string;
    shims_dir: string;
    path_exposed: boolean;
    api_port?: number | null;
    api_url?: string | null;
    default_php_version: string;
    php: Record<string, { version: string; php_exe: string; php_ini?: string | null }>;
    mariadb: {
      installed: boolean;
      running: boolean;
      host: string;
      port: number;
      user: string;
      client_bin?: string | null;
      dump_bin?: string | null;
    };
    sites: Array<{ domain: string; php_version: string }>;
  };
  mcp_config: {
    mcpServers: {
      dockpanel: {
        command: string;
        args: string[];
      };
    };
  };
}

interface AgentExposureCardProps {
  initialRuntime?: AgentRuntimeResponse;
  onStatusMessage?: (msg: { text: string; type: "success" | "error" }) => void;
}

export default function AgentExposureCard({
  initialRuntime,
  onStatusMessage,
}: AgentExposureCardProps) {
  const desktop = isDesktopApp();
  const [data, setData] = useState<AgentRuntimeResponse | null>(initialRuntime ?? null);
  const [busy, setBusy] = useState(false);
  const [copiedMcp, setCopiedMcp] = useState(false);
  const [showMcpJson, setShowMcpJson] = useState(false);

  const loadRuntime = useCallback(async () => {
    if (!desktop) return;
    try {
      const res = await api.get<AgentRuntimeResponse>("/agent/runtime");
      setData(res);
    } catch {
      // Non-fatal
    }
  }, [desktop]);

  useEffect(() => {
    if (desktop && !initialRuntime) {
      loadRuntime();
    }
  }, [desktop, initialRuntime, loadRuntime]);

  if (!desktop) return null;

  const manifest = data?.manifest;
  const phpVersions = manifest ? Object.keys(manifest.php).sort((a, b) => b.localeCompare(a)) : [];
  const pathExposed = manifest ? manifest.path_exposed : true;
  const mcpJson = data?.mcp_config ? JSON.stringify(data.mcp_config, null, 2) : "";

  const handleTogglePath = async (next: boolean) => {
    setBusy(true);
    try {
      await api.put("/settings", { expose_cli_in_path: next ? "true" : "false" });
      const synced = await api.post<AgentRuntimeResponse>("/agent/shims/sync", {});
      setData(synced);
      const msg = next
        ? `Added ${synced.manifest.shims_dir} to Windows User PATH`
        : "Removed DockPanel shims from Windows User PATH";
      showGlobalNotification("success", msg, "Agent CLI Exposure Updated", undefined, {
        category: "settings",
        target: "desktop",
      });
      onStatusMessage?.({ text: msg, type: "success" });
    } catch (e) {
      const errMsg = e instanceof Error ? e.message : "Failed updating PATH exposure";
      showGlobalNotification("error", errMsg, "Agent Exposure Error");
      onStatusMessage?.({ text: errMsg, type: "error" });
    } finally {
      setBusy(false);
    }
  };

  const handleResync = async () => {
    setBusy(true);
    try {
      const synced = await api.post<AgentRuntimeResponse>("/agent/shims/sync", {});
      setData(synced);
      const msg = "Runtime manifest (runtime.json) and CLI shims synchronized";
      showGlobalNotification("success", msg, "Agent Shims Synchronized", undefined, {
        category: "settings",
        target: "desktop",
      });
      onStatusMessage?.({ text: msg, type: "success" });
    } catch (e) {
      const errMsg = e instanceof Error ? e.message : "Failed syncing CLI shims";
      showGlobalNotification("error", errMsg, "Shim Sync Error");
      onStatusMessage?.({ text: errMsg, type: "error" });
    } finally {
      setBusy(false);
    }
  };

  const handleCopyMcp = async () => {
    if (!mcpJson) return;
    try {
      await navigator.clipboard.writeText(mcpJson);
      setCopiedMcp(true);
      setTimeout(() => setCopiedMcp(false), 1800);
    } catch {
      setShowMcpJson(true);
    }
  };

  return (
    <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
      <div className="px-5 py-3 border-b border-dark-600 flex items-center justify-between gap-2 flex-wrap">
        <div>
          <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">
            Local CLI &amp; AI Agent Exposure
          </h3>
          <p className="text-xs text-dark-200 mt-0.5">
            Expose PHP versions, MariaDB, CLI shims, runtime.json manifest, and MCP server for local coding agents
          </p>
        </div>
        <div className="flex items-center gap-2">
          <button
            type="button"
            disabled={busy || !mcpJson}
            onClick={handleCopyMcp}
            className="px-2.5 py-1.5 bg-dark-700 hover:bg-dark-600 text-dark-100 rounded-lg text-xs font-medium disabled:opacity-50"
          >
            {copiedMcp ? "Copied MCP ✓" : "Copy MCP Config"}
          </button>
          <button
            type="button"
            disabled={busy}
            onClick={handleResync}
            className="px-2.5 py-1.5 bg-rust-500 hover:bg-rust-600 text-white rounded-lg text-xs font-medium disabled:opacity-50"
          >
            {busy ? "Syncing..." : "Resync Shims"}
          </button>
        </div>
      </div>

      <div className="p-5 space-y-3 text-xs">
        <label className="flex items-center justify-between gap-3 p-3 rounded-lg bg-dark-900/60 border border-dark-600 cursor-pointer">
          <div>
            <div className="text-sm font-medium text-dark-50">
              Expose PHP versions, MariaDB &amp; dockpanel CLI in Windows PATH
            </div>
            <p className="text-dark-300 mt-0.5">
              Provides <code className="text-dark-100">php</code> (honors <code className="text-dark-100">.php-version</code> &amp; site folders), versioned binaries (<code className="text-dark-100">php83</code>, …), <code className="text-dark-100">mysql</code>/<code className="text-dark-100">mariadb</code>, <code className="text-dark-100">mysqldump</code>, and <code className="text-dark-100">dockpanel</code> in User PATH
            </p>
          </div>
          <input
            type="checkbox"
            checked={pathExposed}
            disabled={busy}
            onChange={(e) => handleTogglePath(e.target.checked)}
            className="h-4 w-4 rounded border-dark-500 bg-dark-800 text-rust-500"
          />
        </label>

        {data && (
          <div className="grid grid-cols-1 sm:grid-cols-2 gap-2.5 font-mono text-[11px]">
            <div className="p-2.5 rounded bg-dark-900/70 border border-dark-700">
              <div className="text-dark-400 uppercase text-[10px] mb-1">Shims Directory (User PATH)</div>
              <div className="text-dark-100 break-all">{manifest?.shims_dir}</div>
              <div className="text-dark-300 mt-1 flex flex-wrap gap-1">
                <span className="px-1.5 py-0.5 rounded bg-dark-800 border border-dark-600 text-dark-200">dockpanel</span>
                <span className="px-1.5 py-0.5 rounded bg-dark-800 border border-dark-600 text-dark-200">php</span>
                {phpVersions.map((v) => (
                  <span key={v} className="px-1.5 py-0.5 rounded bg-dark-800 border border-dark-600 text-rust-300">
                    {`php${v.replace(".", "")}`}
                  </span>
                ))}
              </div>
            </div>

            <div className="p-2.5 rounded bg-dark-900/70 border border-dark-700">
              <div className="text-dark-400 uppercase text-[10px] mb-1">Runtime Discovery Manifest &amp; DB</div>
              <div className="text-dark-100 break-all">{data.manifest_path}</div>
              <div className="text-dark-300 mt-1">
                {manifest?.mariadb.installed
                  ? `MariaDB ${manifest.mariadb.host}:${manifest.mariadb.port} (user: ${manifest.mariadb.user}${manifest.mariadb.running ? ", running" : ", stopped"})`
                  : "MariaDB not installed"}
              </div>
            </div>
          </div>
        )}

        {mcpJson && (
          <div>
            <button
              type="button"
              onClick={() => setShowMcpJson((v) => !v)}
              className="text-[11px] font-mono text-dark-300 hover:text-dark-100 underline underline-offset-2"
            >
              {showMcpJson ? "Hide MCP Client JSON" : "Show MCP Client JSON (Claude / Cursor / Antigravity)"}
            </button>
            {showMcpJson && (
              <pre className="mt-2 p-2.5 rounded bg-dark-950 border border-dark-700 text-[11px] font-mono text-dark-200 overflow-x-auto select-text">
                {mcpJson}
              </pre>
            )}
          </div>
        )}
      </div>
    </div>
  );
}

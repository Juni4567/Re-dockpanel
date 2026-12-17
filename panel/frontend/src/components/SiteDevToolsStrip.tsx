import { useState, useEffect, useCallback } from "react";
import { api } from "../api";

export interface XdebugStatusResponse {
  mode: string;
  port: number;
  php_version: string;
  installed: boolean;
  dll_path?: string | null;
  profiles_dir?: string;
}

interface SiteDevToolsStripProps {
  siteId: string;
  domain: string;
  runtime: string;
  phpPreset?: string | null;
  isWordPress?: boolean;
  initialXdebug?: XdebugStatusResponse;
  initialStagingSafeMode?: boolean;
  initialMultisiteMode?: string | null;
  onMessage?: (msg: { text: string; type: "success" | "error" }) => void;
}

export async function setSiteStagingSafeMode(
  siteId: string,
  enabled: boolean
): Promise<{ ok?: boolean; staging_safe_mode?: boolean }> {
  return api.put(`/sites/${siteId}/staging-safe-mode`, { enabled });
}

export async function setSiteMultisiteMode(
  siteId: string,
  mode: string | null
): Promise<{ ok?: boolean; mode?: string | null }> {
  return api.put(`/sites/${siteId}/multisite`, { mode });
}

export async function syncSiteMultisiteHosts(
  siteId: string
): Promise<{ ok?: boolean; synced_domains?: string[] }> {
  return api.post(`/sites/${siteId}/multisite/sync-hosts`, {});
}

export async function updateSiteXdebugMode(
  siteId: string,
  mode: string,
  port = 9003
): Promise<{ ok?: boolean; mode?: string; port?: number }> {
  return api.put(`/sites/${siteId}/xdebug`, { mode, port, auto_install: true });
}

export async function generateVscodeXdebugConfig(
  siteId: string
): Promise<{ ok?: boolean; path?: string; port?: number }> {
  return api.post(`/sites/${siteId}/xdebug/vscode-config`, {});
}

export async function saveSiteAsBlueprint(
  siteId: string,
  name: string,
  description = ""
): Promise<{ id: string; name: string; size_bytes?: number }> {
  return api.post("/desktop/blueprints", { site_id: siteId, name, description });
}

const XDEBUG_MODES = [
  { value: "off", label: "Off (Fastest)" },
  { value: "debug", label: "Step Debug" },
  { value: "profile", label: "Profiler" },
  { value: "develop,debug", label: "Develop + Debug" },
  { value: "debug,profile", label: "Debug + Profile" },
];

export default function SiteDevToolsStrip({
  siteId,
  domain,
  runtime,
  phpPreset,
  isWordPress: isWordPressProp,
  initialXdebug,
  initialStagingSafeMode,
  initialMultisiteMode,
  onMessage,
}: SiteDevToolsStripProps) {
  const [xdebug, setXdebug] = useState<XdebugStatusResponse | null>(initialXdebug ?? null);
  const [xdebugBusy, setXdebugBusy] = useState(false);
  const [vscodeBusy, setVscodeBusy] = useState(false);
  const [stagingSafe, setStagingSafe] = useState(Boolean(initialStagingSafeMode));
  const [stagingBusy, setStagingBusy] = useState(false);
  const [multisiteMode, setMultisiteMode] = useState<string>(initialMultisiteMode || "off");
  const [multisiteBusy, setMultisiteBusy] = useState(false);
  const [showBlueprintForm, setShowBlueprintForm] = useState(false);
  const [bpName, setBpName] = useState(`${domain.replace(/\.[a-z]+$/i, "")} Starter`);
  const [bpDesc, setBpDesc] = useState("");
  const [bpBusy, setBpBusy] = useState(false);
  const [statusNote, setStatusNote] = useState("");

  const isPhp = !runtime || runtime === "php";
  const isWordPress = Boolean(isWordPressProp || phpPreset === "wordpress");

  const loadXdebug = useCallback(async () => {
    if (!isPhp) return;
    const xdebugPromise = api.get<XdebugStatusResponse>(`/sites/${siteId}/xdebug`);
    if (!isWordPress) {
      const [xdebugRes] = await Promise.allSettled([xdebugPromise]);
      if (xdebugRes.status === "fulfilled") {
        setXdebug(xdebugRes.value);
      }
      return;
    }

    const multisitePromise = api.get<{ mode?: string | null; staging_safe_mode?: boolean }>(
      `/sites/${siteId}/multisite`
    );
    const [xdebugRes, multisiteRes] = await Promise.allSettled([xdebugPromise, multisitePromise]);
    if (xdebugRes.status === "fulfilled") {
      setXdebug(xdebugRes.value);
    }
    if (multisiteRes.status === "fulfilled") {
      const ms = multisiteRes.value;
      if (typeof ms.staging_safe_mode === "boolean") setStagingSafe(ms.staging_safe_mode);
      setMultisiteMode(ms.mode || "off");
    }
  }, [siteId, isPhp, isWordPress]);

  useEffect(() => {
    if (!initialXdebug && isPhp) {
      loadXdebug();
    }
  }, [loadXdebug, initialXdebug, isPhp]);

  const handleXdebugChange = async (nextMode: string) => {
    setXdebugBusy(true);
    setStatusNote("");
    try {
      const res = await updateSiteXdebugMode(siteId, nextMode, xdebug?.port ?? 9003);
      setXdebug((prev) =>
        prev
          ? { ...prev, mode: res.mode ?? nextMode, installed: nextMode !== "off" ? true : prev.installed }
          : { mode: nextMode, port: 9003, php_version: "8.3", installed: nextMode !== "off" }
      );
      const msg =
        nextMode === "off"
          ? `Xdebug disabled for ${domain}`
          : `Xdebug enabled (${nextMode}) on port ${res.port ?? 9003}`;
      setStatusNote(msg);
      onMessage?.({ text: msg, type: "success" });
    } catch (e) {
      const msg = e instanceof Error ? e.message : "Failed updating Xdebug";
      setStatusNote(msg);
      onMessage?.({ text: msg, type: "error" });
    } finally {
      setXdebugBusy(false);
    }
  };

  const handleVscodeConfig = async () => {
    setVscodeBusy(true);
    setStatusNote("");
    try {
      const res = await generateVscodeXdebugConfig(siteId);
      const msg = `Wrote VS Code Xdebug config to ${res.path || ".vscode/launch.json"}`;
      setStatusNote(msg);
      onMessage?.({ text: msg, type: "success" });
    } catch (e) {
      const msg = e instanceof Error ? e.message : "Failed writing VS Code config";
      setStatusNote(msg);
      onMessage?.({ text: msg, type: "error" });
    } finally {
      setVscodeBusy(false);
    }
  };

  const handleSaveBlueprint = async () => {
    if (!bpName.trim()) return;
    setBpBusy(true);
    setStatusNote("");
    try {
      const res = await saveSiteAsBlueprint(siteId, bpName.trim(), bpDesc.trim());
      setShowBlueprintForm(false);
      const msg = `Saved blueprint "${res.name}" — ready for instant new sites`;
      setStatusNote(msg);
      onMessage?.({ text: msg, type: "success" });
    } catch (e) {
      const msg = e instanceof Error ? e.message : "Failed saving blueprint";
      setStatusNote(msg);
      onMessage?.({ text: msg, type: "error" });
    } finally {
      setBpBusy(false);
    }
  };

  const handleToggleStagingSafe = async () => {
    setStagingBusy(true);
    setStatusNote("");
    try {
      const next = !stagingSafe;
      await setSiteStagingSafeMode(siteId, next);
      setStagingSafe(next);
      const msg = next
        ? "Staging Safe Mode ON — external webhooks/payments blocked & indexing disabled"
        : "Staging Safe Mode OFF";
      setStatusNote(msg);
      onMessage?.({ text: msg, type: "success" });
    } catch (e) {
      const msg = e instanceof Error ? e.message : "Failed toggling Staging Safe Mode";
      setStatusNote(msg);
      onMessage?.({ text: msg, type: "error" });
    } finally {
      setStagingBusy(false);
    }
  };

  const handleMultisiteChange = async (next: string) => {
    setMultisiteBusy(true);
    setStatusNote("");
    try {
      await setSiteMultisiteMode(siteId, next === "off" ? null : next);
      setMultisiteMode(next);
      const msg =
        next === "off"
          ? "WordPress Multisite routing disabled"
          : `WordPress Multisite (${next}) routing enabled`;
      setStatusNote(msg);
      onMessage?.({ text: msg, type: "success" });
    } catch (e) {
      const msg = e instanceof Error ? e.message : "Failed updating multisite mode";
      setStatusNote(msg);
      onMessage?.({ text: msg, type: "error" });
    } finally {
      setMultisiteBusy(false);
    }
  };

  const handleSyncMultisiteHosts = async () => {
    setMultisiteBusy(true);
    setStatusNote("");
    try {
      const res = await syncSiteMultisiteHosts(siteId);
      const count = res.synced_domains?.length ?? 0;
      const msg = `Synced ${count} multisite domain(s) to hosts & local SSL`;
      setStatusNote(msg);
      onMessage?.({ text: msg, type: "success" });
    } catch (e) {
      const msg = e instanceof Error ? e.message : "Failed syncing multisite hosts";
      setStatusNote(msg);
      onMessage?.({ text: msg, type: "error" });
    } finally {
      setMultisiteBusy(false);
    }
  };

  return (
    <div className="mb-4 bg-dark-800 rounded-lg border border-dark-500 px-4 py-3 space-y-2.5">
      <div className="flex items-center justify-between gap-3 flex-wrap">
        <div className="flex items-center gap-3 flex-wrap">
          {isPhp && (
            <>
              <label className="flex items-center gap-2 text-xs text-dark-200">
                <span className="font-mono uppercase tracking-wider text-dark-300 font-semibold">
                  Xdebug
                </span>
                <select
                  aria-label="Xdebug mode"
                  disabled={xdebugBusy}
                  value={xdebug?.mode || "off"}
                  onChange={(e) => handleXdebugChange(e.target.value)}
                  className="bg-dark-900 border border-dark-500 rounded px-2.5 py-1 text-xs text-dark-100 focus:outline-none focus:border-rust-500 disabled:opacity-50"
                >
                  {XDEBUG_MODES.map((m) => (
                    <option key={m.value} value={m.value}>
                      {m.label}
                    </option>
                  ))}
                </select>
              </label>
              <button
                type="button"
                disabled={vscodeBusy}
                onClick={handleVscodeConfig}
                className="px-2.5 py-1 bg-dark-700 hover:bg-dark-600 text-dark-100 rounded text-xs font-medium disabled:opacity-50"
              >
                {vscodeBusy ? "Writing..." : "Generate VS Code Debug"}
              </button>
            </>
          )}
          {isWordPress && (
            <>
              <button
                type="button"
                disabled={stagingBusy}
                onClick={handleToggleStagingSafe}
                className={`px-2.5 py-1 rounded text-xs font-medium border transition-colors ${
                  stagingSafe
                    ? "bg-emerald-500/15 text-emerald-300 border-emerald-500/40"
                    : "bg-dark-700 hover:bg-dark-600 text-dark-200 border-dark-600"
                }`}
                title="Blocks outbound external HTTP webhooks & payment gateways and disables search indexing via mu-plugin"
              >
                {stagingBusy
                  ? "Updating..."
                  : stagingSafe
                  ? "🛡 Staging Safe Mode: ON"
                  : "Staging Safe Mode: Off"}
              </button>
              <label className="flex items-center gap-1.5 text-xs text-dark-200">
                <span className="font-mono uppercase tracking-wider text-dark-400 text-[11px]">
                  Multisite
                </span>
                <select
                  aria-label="WordPress Multisite mode"
                  disabled={multisiteBusy}
                  value={multisiteMode}
                  onChange={(e) => handleMultisiteChange(e.target.value)}
                  className="bg-dark-900 border border-dark-500 rounded px-2 py-1 text-xs text-dark-100 focus:outline-none focus:border-rust-500 disabled:opacity-50"
                >
                  <option value="off">Off</option>
                  <option value="subdomain">Subdomain (*.{domain})</option>
                  <option value="subdirectory">Subdirectory</option>
                </select>
              </label>
              {multisiteMode === "subdomain" && (
                <button
                  type="button"
                  disabled={multisiteBusy}
                  onClick={handleSyncMultisiteHosts}
                  className="px-2 py-1 bg-dark-700 hover:bg-dark-600 text-dark-200 rounded text-xs"
                >
                  Sync Subsites Hosts
                </button>
              )}
            </>
          )}
        </div>
        <button
          type="button"
          onClick={() => setShowBlueprintForm((v) => !v)}
          className="px-3 py-1 bg-dark-700 hover:bg-dark-600 text-dark-100 rounded text-xs font-medium border border-dark-500"
        >
          {showBlueprintForm ? "Cancel Blueprint" : "Save as Blueprint"}
        </button>
      </div>

      {showBlueprintForm && (
        <div className="pt-2.5 border-t border-dark-700 flex items-center gap-2 flex-wrap">
          <input
            type="text"
            aria-label="Blueprint name"
            value={bpName}
            onChange={(e) => setBpName(e.target.value)}
            placeholder="Blueprint name (e.g. Agency WP Starter)"
            className="flex-1 min-w-[180px] bg-dark-900 border border-dark-500 rounded px-2.5 py-1 text-xs text-dark-50"
          />
          <input
            type="text"
            aria-label="Blueprint description"
            value={bpDesc}
            onChange={(e) => setBpDesc(e.target.value)}
            placeholder="Optional description"
            className="flex-1 min-w-[180px] bg-dark-900 border border-dark-500 rounded px-2.5 py-1 text-xs text-dark-50"
          />
          <button
            type="button"
            disabled={bpBusy || !bpName.trim()}
            onClick={handleSaveBlueprint}
            className="px-3 py-1 bg-rust-500 hover:bg-rust-600 text-white rounded text-xs font-medium disabled:opacity-50"
          >
            {bpBusy ? "Saving..." : "Save Blueprint"}
          </button>
        </div>
      )}

      {statusNote && (
        <p className="text-[11px] text-dark-300 font-mono">{statusNote}</p>
      )}
    </div>
  );
}

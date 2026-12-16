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
  initialXdebug?: XdebugStatusResponse;
  onMessage?: (msg: { text: string; type: "success" | "error" }) => void;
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
  initialXdebug,
  onMessage,
}: SiteDevToolsStripProps) {
  const [xdebug, setXdebug] = useState<XdebugStatusResponse | null>(initialXdebug ?? null);
  const [xdebugBusy, setXdebugBusy] = useState(false);
  const [vscodeBusy, setVscodeBusy] = useState(false);
  const [showBlueprintForm, setShowBlueprintForm] = useState(false);
  const [bpName, setBpName] = useState(`${domain.replace(/\.[a-z]+$/i, "")} Starter`);
  const [bpDesc, setBpDesc] = useState("");
  const [bpBusy, setBpBusy] = useState(false);
  const [statusNote, setStatusNote] = useState("");

  const isPhp = !runtime || runtime === "php";

  const loadXdebug = useCallback(async () => {
    if (!isPhp) return;
    try {
      const data = await api.get<XdebugStatusResponse>(`/sites/${siteId}/xdebug`);
      setXdebug(data);
    } catch {
      // Non-fatal
    }
  }, [siteId, isPhp]);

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

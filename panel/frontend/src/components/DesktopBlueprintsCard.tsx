import { useState, useEffect, useCallback } from "react";
import { api } from "../api";
import { formatSize } from "../utils/format";

export interface BlueprintItem {
  id: string;
  name: string;
  description: string;
  source_domain: string;
  runtime: string;
  php_version: string;
  php_preset?: string | null;
  db_engine: string;
  created_at: string;
  size_bytes: number;
}

interface DesktopBlueprintsCardProps {
  onProvisioned?: (site: { id: string; domain: string }) => void;
}

export default function DesktopBlueprintsCard({ onProvisioned }: DesktopBlueprintsCardProps) {
  const [blueprints, setBlueprints] = useState<BlueprintItem[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [newDomain, setNewDomain] = useState("");
  const [busyId, setBusyId] = useState<string | null>(null);
  const [message, setMessage] = useState<{ text: string; type: "success" | "error" } | null>(null);

  const load = useCallback(async () => {
    try {
      const res = await api.get<{ blueprints: BlueprintItem[] }>("/desktop/blueprints");
      setBlueprints(res.blueprints || []);
    } catch {
      // Non-fatal
    }
  }, []);

  useEffect(() => {
    load();
  }, [load]);

  if (blueprints.length === 0) return null;

  const handleProvision = async (bp: BlueprintItem) => {
    const clean = newDomain.trim();
    if (!clean) return;
    setBusyId(bp.id);
    setMessage(null);
    try {
      const site = await api.post<{ id: string; domain: string }>(
        `/desktop/blueprints/${encodeURIComponent(bp.id)}/provision`,
        { domain: clean }
      );
      setSelectedId(null);
      setNewDomain("");
      setMessage({ text: `Created ${site.domain} from blueprint "${bp.name}"`, type: "success" });
      onProvisioned?.(site);
    } catch (e) {
      setMessage({
        text: e instanceof Error ? e.message : "Failed provisioning site from blueprint",
        type: "error",
      });
    } finally {
      setBusyId(null);
    }
  };

  const handleDelete = async (bp: BlueprintItem) => {
    setBusyId(bp.id);
    try {
      await api.delete(`/desktop/blueprints/${encodeURIComponent(bp.id)}`);
      await load();
    } catch (e) {
      setMessage({
        text: e instanceof Error ? e.message : "Failed deleting blueprint",
        type: "error",
      });
    } finally {
      setBusyId(null);
    }
  };

  return (
    <div className="mb-4 bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
      <div className="px-4 py-2.5 border-b border-dark-600 flex items-center justify-between gap-2">
        <div className="text-xs font-mono uppercase tracking-wider text-dark-200 font-semibold">
          Saved Site Blueprints ({blueprints.length})
        </div>
        <span className="text-[11px] text-dark-400">
          1-click isolated site scaffolding with automatic DB &amp; domain rewrite
        </span>
      </div>
      {message && (
        <div
          className={`px-4 py-2 text-xs border-b border-dark-700 ${
            message.type === "success" ? "text-emerald-300 bg-emerald-500/10" : "text-danger-300 bg-danger-500/10"
          }`}
        >
          {message.text}
        </div>
      )}
      <div className="divide-y divide-dark-700">
        {blueprints.map((bp) => (
          <div key={bp.id} className="px-4 py-2.5 space-y-2">
            <div className="flex items-center justify-between gap-3 flex-wrap">
              <div className="min-w-0">
                <div className="text-xs font-medium text-dark-50 flex items-center gap-2 flex-wrap">
                  <span>{bp.name}</span>
                  <span className="px-1.5 py-0.5 rounded bg-dark-700 text-dark-200 text-[10px] font-mono">
                    {bp.runtime.toUpperCase()} {bp.php_version}
                  </span>
                  {bp.php_preset && (
                    <span className="px-1.5 py-0.5 rounded bg-rust-500/15 text-rust-300 text-[10px] font-mono">
                      {bp.php_preset}
                    </span>
                  )}
                  <span className="text-[11px] font-mono text-dark-400">
                    {formatSize(bp.size_bytes)}
                  </span>
                </div>
                {bp.description && (
                  <p className="text-[11px] text-dark-400 mt-0.5">{bp.description}</p>
                )}
              </div>
              <div className="flex items-center gap-2 shrink-0">
                <button
                  type="button"
                  disabled={busyId === bp.id}
                  onClick={() => {
                    setSelectedId(selectedId === bp.id ? null : bp.id);
                    setNewDomain("");
                  }}
                  className="px-2.5 py-1 bg-rust-500 hover:bg-rust-600 text-white rounded text-xs font-medium disabled:opacity-50"
                >
                  Use Blueprint
                </button>
                <button
                  type="button"
                  disabled={busyId === bp.id}
                  onClick={() => handleDelete(bp)}
                  className="px-2 py-1 bg-dark-700 hover:bg-danger-500/20 text-dark-300 hover:text-danger-300 rounded text-xs disabled:opacity-50"
                >
                  Delete
                </button>
              </div>
            </div>
            {selectedId === bp.id && (
              <div className="flex items-center gap-2 pt-1 flex-wrap">
                <input
                  type="text"
                  value={newDomain}
                  onChange={(e) => setNewDomain(e.target.value)}
                  placeholder="new-client.test"
                  className="flex-1 min-w-[200px] bg-dark-900 border border-dark-500 rounded px-2.5 py-1 text-xs font-mono text-dark-50"
                />
                <button
                  type="button"
                  disabled={busyId === bp.id || !newDomain.trim()}
                  onClick={() => handleProvision(bp)}
                  className="px-3 py-1 bg-emerald-600 hover:bg-emerald-500 text-white rounded text-xs font-medium disabled:opacity-50"
                >
                  {busyId === bp.id ? "Creating..." : "Create Site"}
                </button>
              </div>
            )}
          </div>
        ))}
      </div>
    </div>
  );
}

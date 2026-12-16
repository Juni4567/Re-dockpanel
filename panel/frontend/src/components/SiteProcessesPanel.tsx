import { useState, useEffect, useCallback } from "react";
import { api } from "../api";

export interface SiteProcessView {
  id: string;
  name: string;
  command: string;
  cwd_rel: string;
  auto_start: boolean;
  restart_on_crash: boolean;
  status: string;
  pid: number | null;
  started_at: string | null;
}

export interface ProcessPreset {
  name: string;
  command: string;
}

interface SiteProcessesPanelProps {
  siteId: string;
  initialProcesses?: SiteProcessView[];
  initialPresets?: ProcessPreset[];
}

export async function addSiteProcess(
  siteId: string,
  name: string,
  command: string,
  startNow = false
) {
  return api.post(`/sites/${siteId}/processes`, { name, command, start_now: startNow });
}

export async function startSiteProcess(siteId: string, procId: string) {
  return api.post(`/sites/${siteId}/processes/${procId}/start`, {});
}

export async function stopSiteProcess(siteId: string, procId: string) {
  return api.post(`/sites/${siteId}/processes/${procId}/stop`, {});
}

export default function SiteProcessesPanel({
  siteId,
  initialProcesses,
  initialPresets,
}: SiteProcessesPanelProps) {
  const [processes, setProcesses] = useState<SiteProcessView[]>(initialProcesses ?? []);
  const [presets, setPresets] = useState<ProcessPreset[]>(initialPresets ?? []);
  const [name, setName] = useState("");
  const [command, setCommand] = useState("");
  const [busyId, setBusyId] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  const [error, setError] = useState("");
  const [openLogId, setOpenLogId] = useState<string | null>(null);
  const [logLines, setLogLines] = useState<string[]>([]);

  const loadProcesses = useCallback(async () => {
    try {
      const data = await api.get<{ processes: SiteProcessView[]; presets: ProcessPreset[] }>(
        `/sites/${siteId}/processes`
      );
      setProcesses(data.processes || []);
      setPresets(data.presets || []);
    } catch {
      // Non-fatal
    }
  }, [siteId]);

  useEffect(() => {
    if (!initialProcesses) {
      loadProcesses();
    }
  }, [loadProcesses, initialProcesses]);

  const handleAdd = async (procName: string, procCommand: string, startNow = false) => {
    if (!procName.trim() || !procCommand.trim()) return;
    setAdding(true);
    setError("");
    try {
      await api.post(`/sites/${siteId}/processes`, {
        name: procName.trim(),
        command: procCommand.trim(),
        start_now: startNow,
      });
      setName("");
      setCommand("");
      await loadProcesses();
    } catch (e) {
      setError(e instanceof Error ? e.message : "Failed adding process");
    } finally {
      setAdding(false);
    }
  };

  const handleToggleRun = async (p: SiteProcessView) => {
    setBusyId(p.id);
    setError("");
    try {
      if (p.status === "running") {
        await api.post(`/sites/${siteId}/processes/${p.id}/stop`, {});
      } else {
        await api.post(`/sites/${siteId}/processes/${p.id}/start`, {});
      }
      await loadProcesses();
    } catch (e) {
      setError(e instanceof Error ? e.message : "Process action failed");
    } finally {
      setBusyId(null);
    }
  };

  const handleDelete = async (pid: string) => {
    setBusyId(pid);
    try {
      await api.delete(`/sites/${siteId}/processes/${pid}`);
      if (openLogId === pid) setOpenLogId(null);
      await loadProcesses();
    } catch (e) {
      setError(e instanceof Error ? e.message : "Failed removing process");
    } finally {
      setBusyId(null);
    }
  };

  const handleShowLogs = async (pid: string) => {
    if (openLogId === pid) {
      setOpenLogId(null);
      return;
    }
    setOpenLogId(pid);
    try {
      const data = await api.get<{ lines: string[] }>(`/sites/${siteId}/processes/${pid}/logs?lines=100`);
      setLogLines(data.lines || []);
    } catch {
      setLogLines(["(Unable to read logs)"]);
    }
  };

  return (
    <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden mt-6">
      <div className="px-5 py-3.5 border-b border-dark-600 flex flex-wrap items-center justify-between gap-2">
        <div>
          <h2 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">
            Background Workers &amp; Dev Processes
          </h2>
          <p className="text-xs text-dark-400 mt-0.5">
            Run Laravel queue workers, Vite dev servers, or watchers tied to this site&apos;s lifecycle.
          </p>
        </div>
        {presets.length > 0 && (
          <div className="flex flex-wrap items-center gap-1.5">
            {presets.map((pr) => (
              <button
                key={pr.name}
                type="button"
                disabled={adding}
                onClick={() => handleAdd(pr.name, pr.command, true)}
                className="px-2.5 py-1 rounded text-[11px] font-mono bg-dark-700 hover:bg-dark-600 text-dark-200 border border-dark-600 transition-colors"
                title={`Add & start: ${pr.command}`}
              >
                + {pr.name}
              </button>
            ))}
          </div>
        )}
      </div>

      <div className="p-5 space-y-4">
        {error && (
          <div className="px-3 py-2 rounded bg-danger-500/10 border border-danger-500/30 text-xs text-danger-300">
            {error}
          </div>
        )}

        <form
          onSubmit={(e) => {
            e.preventDefault();
            void handleAdd(name, command, false);
          }}
          className="flex flex-wrap items-center gap-2"
        >
          <input
            type="text"
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder="Worker name (e.g. Queue Worker)"
            className="w-48 bg-dark-900 border border-dark-600 rounded-lg px-3 py-1.5 text-xs text-dark-100 placeholder-dark-500 focus:outline-none focus:border-rust-500"
          />
          <input
            type="text"
            value={command}
            onChange={(e) => setCommand(e.target.value)}
            placeholder="php artisan queue:work --tries=3"
            className="flex-1 min-w-[220px] bg-dark-900 border border-dark-600 rounded-lg px-3 py-1.5 text-xs font-mono text-dark-100 placeholder-dark-500 focus:outline-none focus:border-rust-500"
          />
          <button
            type="submit"
            disabled={adding || !name.trim() || !command.trim()}
            className="px-3.5 py-1.5 rounded-lg bg-rust-500 text-white hover:bg-rust-600 disabled:opacity-50 text-xs font-medium"
          >
            {adding ? "Adding..." : "Add Process"}
          </button>
        </form>

        {processes.length === 0 ? (
          <p className="text-xs text-dark-400">
            No background workers configured yet. Pick a preset above or add a custom command.
          </p>
        ) : (
          <div className="space-y-2">
            {processes.map((p) => {
              const isRunning = p.status === "running";
              return (
                <div key={p.id} className="rounded-lg border border-dark-600 bg-dark-900/60 p-3">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="min-w-0">
                      <div className="flex items-center gap-2">
                        <span
                          className={`w-2 h-2 rounded-full ${
                            isRunning
                              ? "bg-emerald-400 animate-pulse"
                              : p.status === "crashed"
                              ? "bg-danger-400"
                              : "bg-dark-500"
                          }`}
                        />
                        <span className="text-xs font-semibold text-dark-100">{p.name}</span>
                        <span className="text-[11px] font-mono text-dark-400">
                          {isRunning ? `PID ${p.pid}` : p.status}
                        </span>
                      </div>
                      <p className="text-[11px] font-mono text-dark-400 mt-0.5 truncate">{p.command}</p>
                    </div>

                    <div className="flex items-center gap-1.5">
                      <button
                        type="button"
                        disabled={busyId === p.id}
                        onClick={() => handleToggleRun(p)}
                        className={`px-2.5 py-1 rounded text-xs font-medium border transition-colors ${
                          isRunning
                            ? "bg-warn-500/15 text-warn-300 border-warn-500/30 hover:bg-warn-500/25"
                            : "bg-emerald-500/15 text-emerald-300 border-emerald-500/30 hover:bg-emerald-500/25"
                        }`}
                      >
                        {busyId === p.id ? "..." : isRunning ? "Stop" : "Start"}
                      </button>
                      <button
                        type="button"
                        onClick={() => handleShowLogs(p.id)}
                        className="px-2.5 py-1 rounded text-xs font-medium bg-dark-700 hover:bg-dark-600 text-dark-200"
                      >
                        {openLogId === p.id ? "Hide Logs" : "Logs"}
                      </button>
                      <button
                        type="button"
                        disabled={busyId === p.id}
                        onClick={() => handleDelete(p.id)}
                        className="px-2 py-1 rounded text-xs text-danger-400 hover:bg-danger-500/10"
                      >
                        Remove
                      </button>
                    </div>
                  </div>

                  {openLogId === p.id && (
                    <pre className="mt-2.5 p-2.5 rounded bg-dark-950 border border-dark-700 text-[11px] font-mono text-dark-200 max-h-48 overflow-y-auto whitespace-pre-wrap break-words">
                      {logLines.length > 0 ? logLines.join("\n") : "(No output yet)"}
                    </pre>
                  )}
                </div>
              );
            })}
          </div>
        )}
      </div>
    </div>
  );
}

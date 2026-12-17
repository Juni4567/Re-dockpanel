import { useState, useEffect, useCallback } from "react";
import { api } from "../api";

export interface LocalCronJob {
  hook: string;
  next_run_ts: number;
  next_run_iso: string;
  overdue: boolean;
  schedule: string;
  source: string;
}

export interface LocalCronResponse {
  kind: "wordpress" | "laravel" | "generic" | string;
  enabled: boolean;
  jobs: LocalCronJob[];
  overdue_count: number;
}

interface SiteLocalCronPanelProps {
  siteId: string;
  initialData?: LocalCronResponse;
}

export async function runSiteLocalCron(siteId: string, hook?: string) {
  return api.post<{ ok: boolean; output?: string }>(
    `/sites/${siteId}/crons/local/run`,
    hook ? { hook } : {}
  );
}

export async function toggleSiteLocalCron(siteId: string, enabled: boolean) {
  return api.put(`/sites/${siteId}/crons/local/toggle`, { enabled });
}

export default function SiteLocalCronPanel({ siteId, initialData }: SiteLocalCronPanelProps) {
  const [data, setData] = useState<LocalCronResponse | null>(initialData ?? null);
  const [loading, setLoading] = useState(!initialData);
  const [runningHook, setRunningHook] = useState<string | null>(null);
  const [toggling, setToggling] = useState(false);
  const [output, setOutput] = useState("");
  const [error, setError] = useState("");

  const load = useCallback(async () => {
    setLoading(true);
    try {
      const res = await api.get<LocalCronResponse>(`/sites/${siteId}/crons/local`);
      setData(res);
    } catch {
      // Non-fatal
    } finally {
      setLoading(false);
    }
  }, [siteId]);

  useEffect(() => {
    if (!initialData) {
      load();
    }
  }, [load, initialData]);

  const handleToggle = async () => {
    if (!data) return;
    setToggling(true);
    setError("");
    try {
      const next = !data.enabled;
      await api.put(`/sites/${siteId}/crons/local/toggle`, { enabled: next });
      setData({ ...data, enabled: next });
    } catch (e) {
      setError(e instanceof Error ? e.message : "Failed toggling local cron scheduler");
    } finally {
      setToggling(false);
    }
  };

  const handleRun = async (hook?: string) => {
    setRunningHook(hook ?? "__all__");
    setError("");
    setOutput("");
    try {
      const res = await api.post<{ ok: boolean; output?: string }>(
        `/sites/${siteId}/crons/local/run`,
        hook ? { hook } : {}
      );
      setOutput(res.output || "Executed successfully");
      await load();
    } catch (e) {
      setError(e instanceof Error ? e.message : "Cron execution failed");
    } finally {
      setRunningHook(null);
    }
  };

  if (!loading && data && data.kind === "generic") {
    return null;
  }

  return (
    <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden mt-6">
      <div className="px-5 py-3.5 border-b border-dark-600 flex flex-wrap items-center justify-between gap-3">
        <div className="flex items-center gap-2.5">
          <div>
            <div className="flex items-center gap-2">
              <h2 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">
                {data?.kind === "wordpress"
                  ? "WP-Cron Inspector & Local Scheduler"
                  : "Laravel Local Scheduler"}
              </h2>
              {data && data.overdue_count > 0 && (
                <span className="px-2 py-0.5 rounded text-[10px] font-mono font-semibold bg-warn-500/15 text-warn-300 border border-warn-500/30">
                  {data.overdue_count} overdue
                </span>
              )}
            </div>
            <p className="text-xs text-dark-400 mt-0.5">
              Run scheduled hooks on demand or enable automatic 60-second background execution while DockPanel Desktop is open.
            </p>
          </div>
        </div>

        <div className="flex items-center gap-2">
          <label className="flex items-center gap-2 text-xs text-dark-200 cursor-pointer select-none">
            <input
              type="checkbox"
              checked={Boolean(data?.enabled)}
              disabled={toggling || !data}
              onChange={handleToggle}
              className="rounded border-dark-600 text-rust-500 bg-dark-900"
            />
            <span>Auto-run every minute</span>
          </label>
          <button
            type="button"
            disabled={runningHook !== null}
            onClick={() => handleRun()}
            className="px-3 py-1.5 rounded-lg bg-rust-500 text-white hover:bg-rust-600 disabled:opacity-50 text-xs font-medium transition-colors"
          >
            {runningHook === "__all__" ? "Running..." : "Run Due Now"}
          </button>
          <button
            type="button"
            disabled={loading}
            onClick={load}
            className="px-2.5 py-1.5 rounded-lg bg-dark-700 hover:bg-dark-600 text-dark-200 text-xs"
          >
            Refresh
          </button>
        </div>
      </div>

      <div className="p-5 space-y-3">
        {error && (
          <div className="px-3 py-2 rounded bg-danger-500/10 border border-danger-500/30 text-xs text-danger-300">
            {error}
          </div>
        )}
        {output && (
          <pre data-surface="terminal" className="px-3 py-2 rounded bg-emerald-500/10 border border-emerald-500/30 text-xs font-mono text-emerald-300 whitespace-pre-wrap break-words">
            {output}
          </pre>
        )}

        {loading && !data ? (
          <p className="text-xs text-dark-400">Inspecting local cron jobs...</p>
        ) : data && data.jobs.length > 0 ? (
          <div className="overflow-x-auto">
            <table className="w-full text-left text-xs font-mono">
              <thead>
                <tr className="border-b border-dark-600 text-dark-400 text-[11px]">
                  <th className="py-1.5 pr-3">Hook / Task</th>
                  <th className="py-1.5 pr-3">Schedule</th>
                  <th className="py-1.5 pr-3">Next Run</th>
                  <th className="py-1.5 text-right">Action</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-dark-700/60">
                {data.jobs.slice(0, 25).map((job, idx) => (
                  <tr key={`${job.hook}-${idx}`} className="hover:bg-dark-700/30">
                    <td className="py-2 pr-3 text-dark-100">
                      {job.hook}
                      {job.overdue && (
                        <span className="ml-2 px-1.5 py-0.5 rounded bg-warn-500/15 text-warn-300 text-[10px]">
                          overdue
                        </span>
                      )}
                    </td>
                    <td className="py-2 pr-3 text-dark-400">{job.schedule}</td>
                    <td className="py-2 pr-3 text-dark-400">
                      {job.next_run_iso ? new Date(job.next_run_iso).toLocaleString() : "—"}
                    </td>
                    <td className="py-2 text-right">
                      {data.kind === "wordpress" && (
                        <button
                          type="button"
                          disabled={runningHook !== null}
                          onClick={() => handleRun(job.hook)}
                          className="px-2 py-0.5 rounded bg-dark-700 hover:bg-dark-600 text-dark-200 text-[11px]"
                        >
                          {runningHook === job.hook ? "Running..." : "Run Now"}
                        </button>
                      )}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        ) : (
          <p className="text-xs text-dark-400">No scheduled events detected.</p>
        )}
      </div>
    </div>
  );
}

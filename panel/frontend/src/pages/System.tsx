import { useState, useEffect } from "react";
import { Navigate, useSearchParams } from "react-router-dom";
import { useAuth } from "../context/AuthContext";
import { api } from "../api";
import { isDesktopApp } from "../utils/desktop";
import { formatUptime as formatUptimeShared } from "../utils/format";
import Tabs from "../components/Tabs";
import { MetricInfoTip } from "../components/FieldHelp";
import UpdatesContent from "./Updates";
import ComponentsUpdatePanel from "../components/ComponentsUpdatePanel";

export default function System() {
  const { user } = useAuth();
  const desktop = isDesktopApp();
  const [searchParams, setSearchParams] = useSearchParams();
  const resolveTab = (raw: string | null): "updates" | "health" => {
    if (desktop) return raw === "updates" || raw === "modules" ? "updates" : "health";
    return raw === "health" ? "health" : "updates";
  };
  const [tab, setTab] = useState<"updates" | "health">(() => resolveTab(searchParams.get("tab")));

  useEffect(() => {
    setTab(resolveTab(searchParams.get("tab")));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [searchParams, desktop]);

  const selectTab = (next: "updates" | "health") => {
    setTab(next);
    const nextParams = new URLSearchParams(searchParams);
    nextParams.set("tab", desktop && next === "updates" ? "modules" : next);
    setSearchParams(nextParams, { replace: true });
  };

  if (!user || user.role !== "admin") return <Navigate to="/" replace />;

  return (
    <div className="animate-fade-up">
      <div className="page-header">
        <div>
          <h1 className="page-header-title">System</h1>
          <p className="page-header-subtitle">
            {desktop ? "Local Windows host health, modules, runtimes, and telemetry" : "System updates, services, and health monitoring"}
          </p>
        </div>
      </div>
      <div className="p-6 lg:p-8">
        <Tabs
          ariaLabel="System sections"
          className="mb-6"
          activeKey={tab}
          onChange={selectTab}
          items={
            desktop
              ? [
                  { key: "health" as const, label: "Host Health" },
                  { key: "updates" as const, label: "Modules" },
                ]
              : [
                  { key: "updates" as const, label: "Updates" },
                  { key: "health" as const, label: "Health" },
                ]
          }
        />
        {!desktop && tab === "updates" && <UpdatesContent />}
        {desktop && tab === "updates" && <ComponentsUpdatePanel />}
        {tab === "health" && <HealthContent desktop={desktop} onOpenUpdates={() => selectTab("updates")} />}
      </div>
    </div>
  );
}

interface HealthData {
  status: string;
  service: string;
  version: string;
  db?: string;
}

interface SystemInfoData {
  hostname: string;
  os: string;
  kernel: string;
  uptime_secs: number;
  cpu_count: number;
  cpu_usage: number;
  cpu_model: string;
  mem_total_mb: number;
  mem_used_mb: number;
  mem_usage_pct: number;
  disk_total_gb: number;
  disk_used_gb: number;
  disk_usage_pct: number;
  load_avg_1: number;
  load_avg_5: number;
  load_avg_15: number;
  process_count: number;
}

interface GpuData {
  index: number;
  name: string;
  memory_total_mb: number;
  memory_used_mb: number;
  memory_free_mb: number;
  utilization_gpu_pct: number;
  utilization_memory_pct: number;
  temperature_c: number | null;
  power_draw_w: number | null;
  power_limit_w: number | null;
  fan_speed_pct: number | null;
  driver_version: string;
  performance_state: string;
}

interface GpuProcess {
  pid: number;
  gpu_uuid: string;
  vram_used_mb: number;
  process_name: string;
  container_name: string | null;
}

interface GpuInfoData {
  available: boolean;
  gpus: GpuData[];
  gpu_count: number;
  nvidia_toolkit_installed: boolean;
  processes: GpuProcess[];
}

const formatUptime = (secs: number) =>
  formatUptimeShared(secs, { includeMinutesWithDays: true });

function HealthContent({ desktop, onOpenUpdates }: { desktop: boolean; onOpenUpdates: () => void }) {
  const [health, setHealth] = useState<HealthData | null>(null);
  const [sysInfo, setSysInfo] = useState<SystemInfoData | null>(null);
  const [gpuInfo, setGpuInfo] = useState<GpuInfoData | null>(null);
  const [loading, setLoading] = useState(true);
  const [refreshing, setRefreshing] = useState(false);
  const [error, setError] = useState("");

  const loadHealth = (isRefresh = false) => {
    if (isRefresh) setRefreshing(true);
    setError("");
    Promise.all([
      api.get<HealthData>("/health").catch(() => null),
      api.get<SystemInfoData>("/system/info").catch(() => null),
      desktop ? Promise.resolve(null) : api.get<GpuInfoData>("/apps/gpu-info").catch(() => null),
    ])
      .then(([h, s, g]) => {
        if (h) setHealth(h);
        if (s) setSysInfo(s);
        if (g) setGpuInfo(g);
        if (!h && !s) setError("Failed to fetch health data");
      })
      .finally(() => {
        setLoading(false);
        setRefreshing(false);
      });
  };

  useEffect(() => {
    loadHealth(false);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [desktop]);

  if (loading) {
    return (
      <div className="grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3 gap-4">
        {[1, 2, 3, 4, 5, 6].map((i) => (
          <div key={i} className="h-24 bg-dark-700 rounded-lg animate-pulse" />
        ))}
      </div>
    );
  }

  if (error) {
    return (
      <div className="bg-dark-800 rounded-lg border border-danger-500/30 p-5 flex items-center justify-between gap-4">
        <p className="text-sm text-danger-400">{error}</p>
        <button
          type="button"
          onClick={() => loadHealth(true)}
          className="px-3 py-1.5 bg-dark-700 hover:bg-dark-600 text-dark-100 rounded text-xs font-medium"
        >
          Retry
        </button>
      </div>
    );
  }

  const summaryCards: { label: string; value: string; sub?: string; color?: string }[] = [];

  if (health) {
    summaryCards.push({
      label: "Engine Status",
      value: health.status === "ok" ? "Healthy" : "Degraded",
      sub: health.service,
      color: health.status === "ok" ? "text-rust-400" : "text-warn-400",
    });
    summaryCards.push({
      label: "Version",
      value: health.version.startsWith("v") ? health.version : `v${health.version}`,
      sub: desktop ? "DockPanel Desktop" : "DockPanel Server",
    });
    summaryCards.push({
      label: "Database",
      value: health.db === "unreachable" ? "Unreachable" : "Connected",
      sub: desktop ? "Local SQLite / MariaDB" : "PostgreSQL",
      color: health.db === "unreachable" ? "text-danger-400" : "text-rust-400",
    });
  }

  if (sysInfo) {
    summaryCards.push({
      label: "Hostname",
      value: sysInfo.hostname,
      sub: sysInfo.os,
    });
    summaryCards.push({
      label: "Uptime",
      value: formatUptime(sysInfo.uptime_secs),
      sub: `${sysInfo.process_count} running processes`,
    });
  }

  const resourceGauges = sysInfo
    ? [
        {
          label: "CPU Utilization",
          pct: sysInfo.cpu_usage,
          sub: `${sysInfo.cpu_count} cores${!desktop ? ` · load ${sysInfo.load_avg_1.toFixed(2)}` : ""}`,
          detail: sysInfo.cpu_model,
          warnAt: 70,
          critAt: 90,
          description: "Live processor usage across all logical CPU cores.",
          items: ["Healthy: < 70%", "Elevated: 70%–90%", "High load: > 90%"],
        },
        {
          label: "Memory Usage",
          pct: sysInfo.mem_usage_pct,
          sub: `${sysInfo.mem_used_mb.toLocaleString()} / ${sysInfo.mem_total_mb.toLocaleString()} MB`,
          detail: `${Math.max(0, sysInfo.mem_total_mb - sysInfo.mem_used_mb).toLocaleString()} MB available`,
          warnAt: 70,
          critAt: 90,
          description: "Active system RAM currently allocated by host processes and local services.",
          items: ["Healthy: < 70%", "Elevated: 70%–90%", "Memory pressure: > 90%"],
        },
        {
          label: "Disk Usage",
          pct: sysInfo.disk_usage_pct,
          sub: `${sysInfo.disk_used_gb.toFixed(1)} / ${sysInfo.disk_total_gb.toFixed(1)} GB`,
          detail: `${Math.max(0, sysInfo.disk_total_gb - sysInfo.disk_used_gb).toFixed(1)} GB free`,
          warnAt: 80,
          critAt: 90,
          description: desktop
            ? "Primary drive usage. Reclaim cached downloads, logs, and old backups in Settings."
            : "Root filesystem capacity used by sites, databases, logs, and container images.",
          items: ["Healthy: < 80%", "Warning: 80%–90%", "Critical: > 90%"],
          ctaLabel: desktop ? "Open Storage Cleanup" : undefined,
          ctaTo: desktop ? "/settings?tab=general" : undefined,
        },
      ]
    : [];

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-1.5">
          <h2 className="text-xs font-mono uppercase tracking-widest text-dark-300">Host Telemetry</h2>
          <MetricInfoTip
            label="Host Health Telemetry"
            description="Live snapshot of the local engine, database connectivity, and host CPU, memory, and disk utilization."
          />
        </div>
        <div className="flex items-center gap-2">
          {desktop && (
            <button
              type="button"
              onClick={onOpenUpdates}
              className="px-3 py-1.5 bg-dark-800 hover:bg-dark-700 border border-dark-600 text-dark-100 rounded-lg text-xs font-medium"
            >
              Modules &amp; Runtimes &rarr;
            </button>
          )}
          <button
            type="button"
            disabled={refreshing}
            onClick={() => loadHealth(true)}
            className="px-3 py-1.5 bg-dark-800 hover:bg-dark-700 border border-dark-600 text-dark-200 rounded-lg text-xs font-medium disabled:opacity-50"
          >
            {refreshing ? "Refreshing..." : "Refresh"}
          </button>
        </div>
      </div>

      {/* Resource Gauges with Visual Progress Bars */}
      {resourceGauges.length > 0 && (
        <div className="grid grid-cols-1 md:grid-cols-3 gap-4">
          {resourceGauges.map((g) => {
            const pct = Math.max(0, Math.min(100, g.pct));
            const tone = pct > g.critAt ? "danger" : pct > g.warnAt ? "warn" : "ok";
            const textTone =
              tone === "danger" ? "text-danger-400" : tone === "warn" ? "text-warn-400" : "text-rust-400";
            const barTone =
              tone === "danger" ? "bg-danger-500" : tone === "warn" ? "bg-warn-500" : "bg-rust-500";
            return (
              <div key={g.label} className="bg-dark-800 rounded-lg border border-dark-600 p-4 space-y-2.5">
                <div className="flex items-center justify-between gap-2">
                  <div className="flex items-center gap-1.5">
                    <span className="text-xs text-dark-300 font-mono uppercase tracking-wider">{g.label}</span>
                    <MetricInfoTip
                      label={g.label}
                      description={g.description}
                      items={g.items}
                      ctaLabel={g.ctaLabel}
                      ctaTo={g.ctaTo}
                    />
                  </div>
                  <span className={`text-lg font-bold font-mono ${textTone}`}>{pct.toFixed(1)}%</span>
                </div>
                <div className="h-2 bg-dark-700 rounded-full overflow-hidden">
                  <div className={`h-full rounded-full transition-all duration-300 ${barTone}`} style={{ width: `${pct}%` }} />
                </div>
                <div className="flex items-center justify-between gap-2 text-xs text-dark-300">
                  <span className="truncate">{g.sub}</span>
                  <span className="text-[11px] text-dark-400 truncate max-w-[50%]" title={g.detail}>{g.detail}</span>
                </div>
              </div>
            );
          })}
        </div>
      )}

      {/* Runtime & Host Summary */}
      <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-5 gap-3">
        {summaryCards.map((c) => (
          <div key={c.label} className="bg-dark-800 rounded-lg border border-dark-600 p-4">
            <p className="text-[11px] text-dark-400 font-mono uppercase tracking-wider mb-1">{c.label}</p>
            <p className={`text-base font-semibold truncate ${c.color || "text-dark-50"}`} title={c.value}>{c.value}</p>
            {c.sub && <p className="text-xs text-dark-400 mt-0.5 truncate" title={c.sub}>{c.sub}</p>}
          </div>
        ))}
      </div>

      {!desktop && gpuInfo && gpuInfo.available && gpuInfo.gpus.length > 0 && (
        <GpuMonitor gpuInfo={gpuInfo} />
      )}
    </div>
  );
}

interface GpuHistoryPoint {
  gpu_index: number;
  utilization: number;
  vram_pct: number;
  vram_used_mb: number;
  vram_total_mb: number;
  temperature: number | null;
  power: number | null;
  time: string;
}

function GpuHistoryChart({ gpuIndex, gpuName }: { gpuIndex: number; gpuName: string }) {
  const [points, setPoints] = useState<GpuHistoryPoint[]>([]);
  const [metric, setMetric] = useState<"utilization" | "vram_pct" | "temperature" | "power">("utilization");

  useEffect(() => {
    api.get<{ points: GpuHistoryPoint[] }>("/dashboard/gpu-metrics-history")
      .then(d => setPoints(d.points.filter(p => p.gpu_index === gpuIndex)))
      .catch(() => {});
  }, [gpuIndex]);

  if (points.length === 0) return null;

  const values = points.map(p => {
    switch (metric) {
      case "utilization": return p.utilization;
      case "vram_pct": return p.vram_pct;
      case "temperature": return p.temperature ?? 0;
      case "power": return p.power ?? 0;
    }
  });

  const max = Math.max(...values, 1);
  const chartMax = metric === "temperature" ? Math.max(max, 100) : metric === "power" ? max * 1.1 : 100;
  const unit = metric === "utilization" || metric === "vram_pct" ? "%" : metric === "temperature" ? "°C" : "W";
  const labels: Record<string, string> = {
    utilization: "Utilization",
    vram_pct: "VRAM",
    temperature: "Temperature",
    power: "Power Draw",
  };

  return (
    <div className="bg-dark-800 rounded-lg border border-dark-600 p-5">
      <div className="flex items-center justify-between mb-3">
        <h3 className="text-xs text-dark-400 font-mono uppercase tracking-wider">
          GPU {gpuIndex} History — {gpuName}
        </h3>
        <div className="flex gap-1">
          {(["utilization", "vram_pct", "temperature", "power"] as const).map(m => (
            <button key={m} onClick={() => setMetric(m)}
              className={`px-2 py-0.5 rounded text-xs font-mono ${metric === m ? "bg-rust-500/20 text-rust-400" : "text-dark-400 hover:text-dark-200"}`}>
              {labels[m]}
            </button>
          ))}
        </div>
      </div>
      <div className="relative h-32">
        <svg viewBox={`0 0 ${points.length} 100`} preserveAspectRatio="none" className="w-full h-full">
          <defs>
            <linearGradient id={`gpu-grad-${gpuIndex}`} x1="0" y1="0" x2="0" y2="1">
              <stop offset="0%" stopColor="var(--color-rust-400)" stopOpacity="0.3" />
              <stop offset="100%" stopColor="var(--color-rust-400)" stopOpacity="0" />
            </linearGradient>
          </defs>
          <path
            d={`M0,${100 - (values[0] / chartMax) * 100} ${values.map((v, i) => `L${i},${100 - (v / chartMax) * 100}`).join(" ")} L${values.length - 1},100 L0,100 Z`}
            fill={`url(#gpu-grad-${gpuIndex})`}
          />
          <polyline
            points={values.map((v, i) => `${i},${100 - (v / chartMax) * 100}`).join(" ")}
            fill="none" stroke="var(--color-rust-400)" strokeWidth="1.5" vectorEffect="non-scaling-stroke"
          />
        </svg>
        <div className="absolute top-0 right-0 text-xs text-dark-400 font-mono">{chartMax.toFixed(0)}{unit}</div>
        <div className="absolute bottom-0 right-0 text-xs text-dark-400 font-mono">0{unit}</div>
      </div>
      <div className="flex justify-between mt-1">
        <span className="text-xs text-dark-400">{points[0]?.time}</span>
        <span className="text-xs text-dark-400">
          Avg: {(values.reduce((a, b) => a + b, 0) / values.length).toFixed(1)}{unit}
          {" · "}Peak: {Math.max(...values).toFixed(1)}{unit}
        </span>
        <span className="text-xs text-dark-400">{points[points.length - 1]?.time}</span>
      </div>
    </div>
  );
}

function GpuMonitor({ gpuInfo }: { gpuInfo: GpuInfoData }) {
  const vramColor = (used: number, total: number) => {
    if (total === 0) return "text-dark-300";
    const pct = (used / total) * 100;
    return pct > 90 ? "text-danger-400" : pct > 70 ? "text-warn-400" : "text-rust-400";
  };
  const tempColor = (t: number | null) => {
    if (t === null) return "text-dark-300";
    return t > 85 ? "text-danger-400" : t > 70 ? "text-warn-400" : "text-rust-400";
  };
  const utilColor = (pct: number) => {
    return pct > 90 ? "text-danger-400" : pct > 70 ? "text-warn-400" : "text-rust-400";
  };

  return (
    <div>
      <div className="flex items-center gap-2 mb-4">
        <h2 className="text-sm font-medium text-dark-300 uppercase font-mono tracking-widest">GPU Monitoring</h2>
        <span className="text-xs text-dark-400">
          {gpuInfo.gpu_count} GPU{gpuInfo.gpu_count !== 1 ? "s" : ""}
          {gpuInfo.nvidia_toolkit_installed ? " \u00b7 Container Toolkit installed" : ""}
        </span>
      </div>

      {gpuInfo.gpus.map((gpu) => {
        const vramPct = gpu.memory_total_mb > 0 ? (gpu.memory_used_mb / gpu.memory_total_mb) * 100 : 0;
        return (
          <div key={gpu.index} className="bg-dark-800 rounded-lg border border-dark-600 p-5 mb-4">
            <div className="flex items-center justify-between mb-4">
              <div>
                <h3 className="text-sm font-semibold text-dark-50">GPU {gpu.index}: {gpu.name}</h3>
                <p className="text-xs text-dark-400 mt-0.5">Driver {gpu.driver_version} \u00b7 {gpu.performance_state}</p>
              </div>
            </div>

            <div className="grid grid-cols-2 md:grid-cols-4 gap-4 mb-4">
              <div>
                <p className="text-xs text-dark-400 font-mono uppercase tracking-wider mb-1">GPU Utilization</p>
                <p className={`text-lg font-semibold ${utilColor(gpu.utilization_gpu_pct)}`}>{gpu.utilization_gpu_pct}%</p>
              </div>
              <div>
                <p className="text-xs text-dark-400 font-mono uppercase tracking-wider mb-1">VRAM</p>
                <p className={`text-lg font-semibold ${vramColor(gpu.memory_used_mb, gpu.memory_total_mb)}`}>
                  {gpu.memory_used_mb.toLocaleString()} / {gpu.memory_total_mb.toLocaleString()} MB
                </p>
              </div>
              <div>
                <p className="text-xs text-dark-400 font-mono uppercase tracking-wider mb-1">Temperature</p>
                <p className={`text-lg font-semibold ${tempColor(gpu.temperature_c)}`}>
                  {gpu.temperature_c !== null ? `${gpu.temperature_c}\u00b0C` : "N/A"}
                </p>
              </div>
              <div>
                <p className="text-xs text-dark-400 font-mono uppercase tracking-wider mb-1">Power</p>
                <p className="text-lg font-semibold text-dark-50">
                  {gpu.power_draw_w !== null ? `${gpu.power_draw_w.toFixed(0)}W` : "N/A"}
                  {gpu.power_limit_w !== null ? <span className="text-dark-400 text-sm"> / {gpu.power_limit_w.toFixed(0)}W</span> : ""}
                </p>
              </div>
            </div>

            {/* VRAM usage bar */}
            <div className="h-2 bg-dark-700 rounded-full overflow-hidden">
              <div
                className={`h-full rounded-full transition-all ${vramPct > 90 ? "bg-danger-500" : vramPct > 70 ? "bg-warn-500" : "bg-rust-500"}`}
                style={{ width: `${Math.min(vramPct, 100)}%` }}
              />
            </div>
            <div className="flex justify-between mt-1">
              <span className="text-xs text-dark-400">{vramPct.toFixed(1)}% VRAM used</span>
              <span className="text-xs text-dark-400">{gpu.memory_free_mb.toLocaleString()} MB free</span>
            </div>

            {gpu.fan_speed_pct !== null && (
              <p className="text-xs text-dark-400 mt-2">Fan: {gpu.fan_speed_pct}%</p>
            )}
          </div>
        );
      })}

      {/* GPU Processes */}
      {gpuInfo.processes.length > 0 && (
        <div className="bg-dark-800 rounded-lg border border-dark-600 p-5">
          <h3 className="text-xs text-dark-400 font-mono uppercase tracking-wider mb-3">GPU Processes</h3>
          <div className="overflow-x-auto">
            <table className="w-full text-sm">
              <thead>
                <tr className="border-b border-dark-600">
                  <th className="text-left text-xs text-dark-400 font-mono uppercase pb-2">PID</th>
                  <th className="text-left text-xs text-dark-400 font-mono uppercase pb-2">Process</th>
                  <th className="text-left text-xs text-dark-400 font-mono uppercase pb-2">Container</th>
                  <th className="text-right text-xs text-dark-400 font-mono uppercase pb-2">VRAM</th>
                </tr>
              </thead>
              <tbody>
                {gpuInfo.processes.map((proc) => (
                  <tr key={proc.pid} className="border-b border-dark-700/50">
                    <td className="py-1.5 text-dark-200 font-mono text-xs">{proc.pid}</td>
                    <td className="py-1.5 text-dark-200 text-xs truncate max-w-[200px]" title={proc.process_name}>
                      {proc.process_name.split("/").pop()}
                    </td>
                    <td className="py-1.5 text-xs">
                      {proc.container_name ? (
                        <span className="text-rust-400">{proc.container_name}</span>
                      ) : (
                        <span className="text-dark-400">host</span>
                      )}
                    </td>
                    <td className="py-1.5 text-right text-dark-200 font-mono text-xs">{proc.vram_used_mb} MB</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </div>
      )}

      {/* Historical GPU Charts */}
      <div className="flex items-center gap-2 mb-4 mt-6">
        <h2 className="text-sm font-medium text-dark-300 uppercase font-mono tracking-widest">GPU History</h2>
        <span className="text-xs text-dark-400">Last 24 hours</span>
      </div>
      {gpuInfo.gpus.map(gpu => (
        <div key={`hist-${gpu.index}`} className="mb-4">
          <GpuHistoryChart gpuIndex={gpu.index} gpuName={gpu.name} />
        </div>
      ))}
    </div>
  );
}

import { useState } from "react";
import { Link } from "react-router-dom";
import { MetricInfoTip } from "./FieldHelp";

export interface ScoreCheckItem {
  id: string;
  label: string;
  category?: string;
  passed: boolean;
  points: number;
  max_points: number;
  detail: string;
  fix_action?: string | null;
  fix_label?: string | null;
}

export interface SiteHealthSummaryData {
  ssl_status: { enabled: boolean; days_until_expiry: number | null };
  backup_freshness: { last_backup: string | null; hours_since: number | null };
  uptime: {
    status: string | null;
    http_status?: number;
    response_time_ms: number | null;
    monitor_enabled: boolean;
  };
  php_errors_recent?: number;
  score: number;
  checks?: ScoreCheckItem[];
}

export interface SiteSettingsScoreData {
  score: number;
  grade?: string;
  failing_count?: number;
  checks: ScoreCheckItem[];
}

function RadialScoreGauge({
  score,
  label,
  subtitle,
  infoTitle,
  infoDescription,
  infoItems,
}: {
  score: number | null;
  label: string;
  subtitle: string;
  infoTitle: string;
  infoDescription: string;
  infoItems: string[];
}) {
  const safeScore = score == null ? 0 : Math.max(0, Math.min(100, Math.round(score)));
  const radius = 34;
  const circumference = 2 * Math.PI * radius;
  const offset = circumference - (safeScore / 100) * circumference;

  const strokeColor =
    score == null
      ? "stroke-dark-600"
      : safeScore >= 85
        ? "stroke-emerald-400"
        : safeScore >= 60
          ? "stroke-amber-400"
          : "stroke-danger-400";

  const textColor =
    score == null
      ? "text-dark-400"
      : safeScore >= 85
        ? "text-emerald-400"
        : safeScore >= 60
          ? "text-amber-300"
          : "text-danger-400";

  return (
    <div className="bg-dark-900/65 border border-dark-700/80 rounded-xl p-3.5 flex items-center gap-3.5">
      <div className="relative w-20 h-20 shrink-0">
        <svg className="w-20 h-20 -rotate-90" viewBox="0 0 84 84" aria-hidden="true">
          <circle
            cx="42"
            cy="42"
            r={radius}
            fill="none"
            strokeWidth="7"
            className="stroke-dark-700/80"
          />
          <circle
            cx="42"
            cy="42"
            r={radius}
            fill="none"
            strokeWidth="7"
            strokeLinecap="round"
            strokeDasharray={circumference}
            strokeDashoffset={offset}
            className={`${strokeColor} transition-all duration-500`}
          />
        </svg>
        <div className="absolute inset-0 flex flex-col items-center justify-center">
          <span className={`text-lg font-bold font-mono leading-none ${textColor}`}>
            {score == null ? "—" : safeScore}
          </span>
          <span className="text-[9px] font-mono text-dark-400 mt-0.5">/ 100</span>
        </div>
      </div>

      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-1.5">
          <span className="text-xs font-semibold text-dark-100 truncate">{label}</span>
          <MetricInfoTip
            label={infoTitle}
            description={infoDescription}
            items={infoItems}
          />
        </div>
        <p className="text-[11px] text-dark-400 mt-1 leading-snug">{subtitle}</p>
      </div>
    </div>
  );
}

export interface SiteHealthGaugeCardProps {
  siteId: string;
  healthSummary: SiteHealthSummaryData | null;
  settingsScore: SiteSettingsScoreData | null;
  liveProbe: { healthy: boolean; status: number; response_time_ms: number } | null;
  probing: boolean;
  fixingAction: string | null;
  onRunProbe: () => void;
  onFixSetting: (action: string) => void;
  onNavigateTab: (tab: "config" | "security" | "logs") => void;
}

export default function SiteHealthGaugeCard({
  siteId,
  healthSummary,
  settingsScore,
  liveProbe,
  probing,
  fixingAction,
  onRunProbe,
  onFixSetting,
  onNavigateTab,
}: SiteHealthGaugeCardProps) {
  const [activeView, setActiveView] = useState<"settings" | "health">("settings");

  const settingsChecks = settingsScore?.checks ?? [];
  const healthChecks = healthSummary?.checks ?? [];
  const settingsFailing = settingsChecks.filter((c) => !c.passed);
  const healthFailing = healthChecks.filter((c) => !c.passed);

  const activeChecks = activeView === "settings" ? settingsChecks : healthChecks;
  const hasAutoFixableSettings = settingsFailing.some(
    (c) =>
      c.fix_action &&
      !["open_backups", "open_config", "open_security", "view_logs", "open_monitors"].includes(
        c.fix_action
      )
  );

  const handleAction = (action: string) => {
    if (action === "view_logs") {
      onNavigateTab("logs");
      return;
    }
    if (action === "open_config") {
      onNavigateTab("config");
      return;
    }
    if (action === "open_security") {
      onNavigateTab("security");
      return;
    }
    onFixSetting(action);
  };

  return (
    <div className="bg-dark-800/80 rounded-xl border border-dark-600/80 overflow-hidden">
      <div className="px-5 py-3.5 border-b border-dark-700 flex items-center justify-between gap-2 flex-wrap">
        <div className="flex items-center gap-2">
          <h2 className="text-xs font-semibold text-dark-200 uppercase font-mono tracking-wider">
            Site Health &amp; Settings Score
          </h2>
          <MetricInfoTip
            label="Site Health vs Settings Score"
            description="Two complementary 0–100 scores so you can spot both live outages and suboptimal server defaults at a glance."
            items={[
              "Site Health measures runtime reality: HTTP response, valid HTTPS cert, backup recency, and fatal PHP errors.",
              "Settings Score audits server config: active PHP branch, memory_limit (>=256MB), upload limit (>=64MB), HTTPS, Xdebug/caching, and backup schedules.",
              "Use inline Fix buttons or Fix All to remediate server settings immediately.",
            ]}
          />
        </div>
        <div className="flex items-center gap-2">
          {hasAutoFixableSettings && (
            <button
              type="button"
              disabled={fixingAction !== null}
              onClick={() => onFixSetting("fix_all")}
              className="px-2.5 py-1 rounded-md bg-rust-500 hover:bg-rust-600 text-white text-xs font-semibold transition-colors disabled:opacity-50"
            >
              {fixingAction === "fix_all" ? "Optimizing..." : "Fix All Settings"}
            </button>
          )}
          <button
            type="button"
            disabled={probing}
            onClick={onRunProbe}
            className="px-2.5 py-1 bg-dark-700 text-dark-100 rounded-md text-xs font-medium hover:bg-dark-600 disabled:opacity-50 transition-colors"
          >
            {probing ? "Probing..." : "Run Probe"}
          </button>
        </div>
      </div>

      <div className="p-4 space-y-4">
        {/* Dual Radial Score Gauges */}
        <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <RadialScoreGauge
            score={healthSummary ? healthSummary.score : null}
            label="Site Health"
            subtitle={
              liveProbe
                ? `${liveProbe.status > 0 ? `HTTP ${liveProbe.status}` : "Down"} · ${liveProbe.response_time_ms}ms`
                : healthFailing.length === 0 && healthSummary
                  ? "All live health checks passing"
                  : `${healthFailing.length} health item${healthFailing.length === 1 ? "" : "s"} need attention`
            }
            infoTitle="How Site Health is Scored (100 pts)"
            infoDescription="Live operational health measured against your running site and backups."
            infoItems={[
              "HTTP Reachability (35 pts): Live response code & latency.",
              "HTTPS / SSL (25 pts): Valid certificate active.",
              "Backup Freshness (25–30 pts): Recent snapshot on record.",
              "Error Hygiene / Uptime (15 pts): Clean error logs & monitor health.",
            ]}
          />

          <RadialScoreGauge
            score={settingsScore ? settingsScore.score : null}
            label="Settings Score"
            subtitle={
              settingsScore
                ? settingsFailing.length === 0
                  ? `Grade ${settingsScore.grade || "A"} · Server config optimal`
                  : `Grade ${settingsScore.grade || "—"} · ${settingsFailing.length} config check${settingsFailing.length === 1 ? "" : "s"} to improve`
                : "Evaluating server configuration..."
            }
            infoTitle="How Settings Score is Calculated (100 pts)"
            infoDescription="Measures how cleanly this site's PHP, upload, security, and backup settings match best practices."
            infoItems={[
              "PHP Runtime Currency (20 pts): Active non-EOL PHP 8.2+.",
              "PHP Memory Limit (20 pts): >= 256MB recommended.",
              "Upload & POST Limit (15 pts): >= 64MB recommended.",
              "HTTPS Active (20 pts), Xdebug/Caching (15 pts), Backup Schedule (10 pts).",
            ]}
          />
        </div>

        {/* Checklist Switcher */}
        <div className="flex items-center justify-between gap-2 border-b border-dark-700/80 pb-2">
          <div className="flex items-center gap-1.5">
            <button
              type="button"
              onClick={() => setActiveView("settings")}
              className={`px-2.5 py-1 rounded text-xs font-medium transition-colors ${
                activeView === "settings"
                  ? "bg-rust-500/15 text-rust-300 border border-rust-500/30"
                  : "text-dark-300 hover:text-dark-100"
              }`}
            >
              Settings Checks ({settingsChecks.filter((c) => c.passed).length}/{settingsChecks.length})
            </button>
            <button
              type="button"
              onClick={() => setActiveView("health")}
              className={`px-2.5 py-1 rounded text-xs font-medium transition-colors ${
                activeView === "health"
                  ? "bg-rust-500/15 text-rust-300 border border-rust-500/30"
                  : "text-dark-300 hover:text-dark-100"
              }`}
            >
              Health Checks ({healthChecks.filter((c) => c.passed).length}/{healthChecks.length})
            </button>
          </div>
          {liveProbe && (
            <span className={`text-[11px] font-mono ${liveProbe.healthy ? "text-emerald-400" : "text-danger-400"}`}>
              Probe: {liveProbe.status > 0 ? liveProbe.status : "ERR"} · {liveProbe.response_time_ms}ms
            </span>
          )}
        </div>

        {/* Itemized Checks with 1-Click Fix CTAs */}
        {activeChecks.length === 0 ? (
          <p className="text-xs text-dark-400 py-2">Loading itemized diagnostic checks...</p>
        ) : (
          <div className="divide-y divide-dark-700/60">
            {activeChecks.map((chk) => {
              const isLinkBackups = chk.fix_action === "open_backups";
              const isLinkMonitors = chk.fix_action === "open_monitors";
              return (
                <div key={chk.id} className="py-2.5 flex items-start justify-between gap-3">
                  <div className="flex items-start gap-2.5 min-w-0">
                    <span
                      aria-hidden="true"
                      className={`mt-0.5 w-4 h-4 rounded-full flex items-center justify-center text-[10px] font-bold shrink-0 ${
                        chk.passed
                          ? "bg-emerald-500/15 text-emerald-400 border border-emerald-500/30"
                          : "bg-amber-500/15 text-amber-300 border border-amber-500/30"
                      }`}
                    >
                      {chk.passed ? "✓" : "!"}
                    </span>
                    <div className="min-w-0">
                      <div className="flex items-center gap-2 flex-wrap">
                        <span className="text-xs font-medium text-dark-100">{chk.label}</span>
                        <span className="text-[10px] font-mono text-dark-400">
                          {chk.points}/{chk.max_points} pts
                        </span>
                      </div>
                      <p className="text-[11px] text-dark-300 mt-0.5 leading-snug">{chk.detail}</p>
                    </div>
                  </div>
                  {!chk.passed && chk.fix_action && (
                    <div className="shrink-0">
                      {isLinkBackups ? (
                        <Link
                          to={`/sites/${siteId}/backups`}
                          className="inline-flex items-center px-2.5 py-1 rounded-md bg-dark-700 hover:bg-dark-600 text-dark-100 text-[11px] font-medium transition-colors"
                        >
                          {chk.fix_label || "Open Backups"}
                        </Link>
                      ) : isLinkMonitors ? (
                        <Link
                          to="/monitoring?tab=monitors"
                          className="inline-flex items-center px-2.5 py-1 rounded-md bg-dark-700 hover:bg-dark-600 text-dark-100 text-[11px] font-medium transition-colors"
                        >
                          {chk.fix_label || "Configure"}
                        </Link>
                      ) : (
                        <button
                          type="button"
                          disabled={fixingAction !== null}
                          onClick={() => handleAction(chk.fix_action!)}
                          className="px-2.5 py-1 rounded-md bg-rust-500/15 hover:bg-rust-500/25 border border-rust-500/30 text-rust-300 text-[11px] font-semibold transition-colors disabled:opacity-50"
                        >
                          {fixingAction === chk.fix_action ? "Fixing..." : chk.fix_label || "Fix Now"}
                        </button>
                      )}
                    </div>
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

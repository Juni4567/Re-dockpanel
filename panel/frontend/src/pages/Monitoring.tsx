import { useState, useEffect, lazy, Suspense } from "react";
import { useSearchParams } from "react-router-dom";
import { useAuth } from "../context/AuthContext";
import Tabs from "../components/Tabs";
import { MetricInfoTip } from "../components/FieldHelp";

const MonitorsContent = lazy(() => import("./Monitors"));
const AlertsContent = lazy(() => import("./Alerts"));
const CertificatesContent = lazy(() => import("./Certificates"));
const MaintenanceContent = lazy(() => import("./Maintenance"));
const IncidentManagementContent = lazy(() => import("./IncidentManagement"));

type MonitoringTab = "monitors" | "alerts" | "certificates" | "maintenance" | "statuspage";
const MONITORING_TABS: readonly string[] = ["monitors", "alerts", "certificates", "maintenance", "statuspage"];

export default function Monitoring() {
  const { user } = useAuth();
  const isAdmin = user?.role === "admin";
  const [searchParams, setSearchParams] = useSearchParams();

  // Deep-linkable tab (e.g. /monitoring?tab=alerts from the dashboard). Non-admins
  // can't see the Status Page tab, so clamp it back to Monitors for them.
  const resolveTab = (raw: string | null): MonitoringTab => {
    if (raw && MONITORING_TABS.includes(raw)) {
      if (raw === "statuspage" && !isAdmin) return "monitors";
      return raw as MonitoringTab;
    }
    return "monitors";
  };
  const [tab, setTab] = useState<MonitoringTab>(() => resolveTab(searchParams.get("tab")));
  useEffect(() => {
    setTab(resolveTab(searchParams.get("tab")));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [searchParams, isAdmin]);

  const selectTab = (next: MonitoringTab) => {
    setTab(next);
    const nextParams = new URLSearchParams(searchParams);
    nextParams.set("tab", next);
    setSearchParams(nextParams, { replace: true });
  };

  return (
    <div>
      <div className="page-header">
        <div>
          <div className="flex items-center gap-2">
            <h1 className="page-header-title">Monitoring</h1>
            <MetricInfoTip
              label="Monitoring & Alerting"
              description="Track endpoint uptime, SSL certificate expirations, alert escalation chains, maintenance windows, and your public status page from one workspace."
              items={[
                "Monitors run HTTP(S), TCP port, ICMP ping, and dead-man's-switch heartbeat checks.",
                "Schedule maintenance windows before upgrades to silence expected alert paging.",
              ]}
            />
          </div>
          <p className="page-header-subtitle">Uptime monitors, certificates, alerts, and status page</p>
        </div>
      </div>
      <div className="p-6 lg:p-8">
        <Tabs
          ariaLabel="Monitoring sections"
          className="mb-6"
          activeKey={tab}
          onChange={selectTab}
          items={[
            { key: "monitors" as const, label: "Monitors" },
            { key: "alerts" as const, label: "Alerts" },
            { key: "certificates" as const, label: "Certificates" },
            { key: "maintenance" as const, label: "Maintenance" },
            ...(isAdmin ? [{ key: "statuspage" as const, label: "Status Page" }] : []),
          ]}
        />
        <Suspense
          fallback={
            <div className="space-y-4">
              <div className="h-24 bg-dark-700/60 rounded animate-pulse" />
              <div className="h-40 bg-dark-700/60 rounded animate-pulse" />
            </div>
          }
        >
          {tab === "monitors" && <MonitorsContent embedded />}
          {tab === "alerts" && <AlertsContent embedded />}
          {tab === "certificates" && <CertificatesContent />}
          {tab === "maintenance" && <MaintenanceContent />}
          {tab === "statuspage" && isAdmin && <IncidentManagementContent embedded />}
        </Suspense>
      </div>
    </div>
  );
}

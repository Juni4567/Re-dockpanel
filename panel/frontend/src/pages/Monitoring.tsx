import { useState, useEffect, lazy, Suspense } from "react";
import { useSearchParams } from "react-router-dom";
import { useAuth } from "../context/AuthContext";
import Tabs from "../components/Tabs";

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
    <div className="p-6 lg:p-8">
      <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-3 mb-6 pb-4 border-b border-dark-600">
        <div>
          <h1 className="text-sm font-medium text-dark-300 uppercase font-mono tracking-widest">Monitoring</h1>
          <p className="text-sm text-dark-200 mt-1">Uptime monitors, certificates, alerts, and status page</p>
        </div>
      </div>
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
      <Suspense fallback={<div className="py-12 text-center text-xs font-mono text-dark-300">Loading...</div>}>
        {tab === "monitors" && <MonitorsContent />}
        {tab === "alerts" && <AlertsContent />}
        {tab === "certificates" && <CertificatesContent />}
        {tab === "maintenance" && <MaintenanceContent />}
        {tab === "statuspage" && isAdmin && <IncidentManagementContent />}
      </Suspense>
    </div>
  );
}

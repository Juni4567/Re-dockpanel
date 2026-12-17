import { StrictMode, Suspense, lazy, Component, useEffect, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { BrowserRouter, Routes, Route, Navigate, useParams, useNavigate, useSearchParams } from "react-router-dom";
import { api } from "./api";
import { AuthProvider } from "./context/AuthContext";
import { ServerProvider } from "./context/ServerContext";
import { BrandingProvider } from "./context/BrandingContext";
import { NotificationProvider } from "./context/NotificationContext";
import LayoutShell from "./components/LayoutShell";
import RequireRole from "./components/RequireRole";
import { installGlobalErrorLogger, logger } from "./utils/logger";
import { isLightTheme, updateMetaThemeColor } from "./context/LayoutStateContext";
import "./index.css";

installGlobalErrorLogger();

// Theme + layout attributes. This is a `<script type="module">` (index.html), so
// it is DEFERRED — public/theme-init.js, a render-blocking classic script, has
// already set data-theme and data-color-scheme before first paint. The writes
// below are an idempotent backstop for those two, and the only setter for
// data-layout.
//
// It deliberately does NOT persist the resolved theme. Writing dp-theme here on
// every load turned "the user never chose a theme" into "the user chose
// midnight" after a single page view, which is why no prefers-color-scheme
// default could ever be added. Persistence belongs to the user-initiated path
// only (applyTheme in hooks/useLayoutState.ts).
(() => {
  const stored = localStorage.getItem("dp-theme");
  let theme = stored || "midnight";
  if (theme === "dark") theme = "midnight";
  if (theme === "light") theme = "arctic";
  if (theme === "nexus") theme = "clean";
  if (theme === "nexus-dark") theme = "clean-dark";
  // Layout initialization
  const layout = localStorage.getItem("dp-layout") || "command";
  document.documentElement.setAttribute("data-theme", theme);
  document.documentElement.setAttribute("data-layout", layout);
  document.documentElement.setAttribute("data-color-scheme", isLightTheme(theme) ? "light" : "dark");
  updateMetaThemeColor(theme);
})();

// Retry lazy import — handles stale chunks after deploy
function lazyRetry(importFn: () => Promise<{ default: React.ComponentType }>) {
  return lazy(() =>
    importFn()
      .then((mod) => {
        sessionStorage.removeItem("chunk_reload");
        return mod;
      })
      .catch(() => {
        // Chunk failed to load (likely stale hash after deploy) — reload once
        const key = "chunk_reload";
        if (!sessionStorage.getItem(key)) {
          sessionStorage.setItem(key, "1");
          window.location.reload();
        }
        return importFn(); // return promise anyway to satisfy types
      })
  );
}

// Error boundary — catches chunk load failures and shows reload button
class ChunkErrorBoundary extends Component<{ children: ReactNode }, { hasError: boolean }> {
  constructor(props: { children: ReactNode }) {
    super(props);
    this.state = { hasError: false };
  }
  static getDerivedStateFromError() {
    return { hasError: true };
  }
  componentDidCatch(error: Error, info: { componentStack?: string | null }) {
    logger.error("React boundary error:", error, info.componentStack ?? "");
  }
  render() {
    if (this.state.hasError) {
      return (
        <div className="flex flex-col items-center justify-center h-screen gap-4 bg-dark-900">
          <p className="text-dark-200 text-sm font-mono">Page failed to load — a new version may have been deployed.</p>
          <button
            onClick={() => window.location.reload()}
            className="px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600"
          >
            Reload
          </button>
        </div>
      );
    }
    return this.props.children;
  }
}

const Login = lazyRetry(() => import("./pages/Login"));
const Setup = lazyRetry(() => import("./pages/Setup"));
const Dashboard = lazyRetry(() => import("./pages/Dashboard"));
const Register = lazyRetry(() => import("./pages/Register"));
const ForgotPassword = lazyRetry(() => import("./pages/ForgotPassword"));
const ResetPassword = lazyRetry(() => import("./pages/ResetPassword"));
const VerifyEmail = lazyRetry(() => import("./pages/VerifyEmail"));
const Monitoring = lazyRetry(() => import("./pages/Monitoring"));

// Lazy-loaded pages (split into separate chunks)
const Sites = lazyRetry(() => import("./pages/Sites"));
const SiteDetail = lazyRetry(() => import("./pages/SiteDetail"));
const Databases = lazyRetry(() => import("./pages/Databases"));
const Files = lazyRetry(() => import("./pages/Files"));
const Terminal = lazyRetry(() => import("./pages/Terminal"));
const Backups = lazyRetry(() => import("./pages/Backups"));
const Crons = lazyRetry(() => import("./pages/Crons"));
const Deploy = lazyRetry(() => import("./pages/Deploy"));
const GitDeploys = lazyRetry(() => import("./pages/GitDeploys"));
const Cdn = lazyRetry(() => import("./pages/Cdn"));
const Dns = lazyRetry(() => import("./pages/Dns"));
const WordPressToolkit = lazyRetry(() => import("./pages/WordPressToolkit"));
const Logs = lazyRetry(() => import("./pages/Logs"));
const Apps = lazyRetry(() => import("./pages/Apps"));
const Security = lazyRetry(() => import("./pages/Security"));
const Settings = lazyRetry(() => import("./pages/Settings"));
const Account = lazyRetry(() => import("./pages/Account"));
const Mail = lazyRetry(() => import("./pages/Mail"));
const Servers = lazyRetry(() => import("./pages/Servers"));
const ResellerDashboard = lazyRetry(() => import("./pages/ResellerDashboard"));
const MigrationWizard = lazyRetry(() => import("./pages/Migration"));
const ResellerUsers = lazyRetry(() => import("./pages/ResellerUsers"));
const Resellers = lazyRetry(() => import("./pages/Resellers"));
const BackupOrchestrator = lazyRetry(() => import("./pages/BackupOrchestrator"));
const PublicStatusPage = lazyRetry(() => import("./pages/PublicStatusPage"));
const SecretsManager = lazyRetry(() => import("./pages/SecretsManager"));
const Notifications = lazyRetry(() => import("./pages/Notifications"));
const Integrations = lazyRetry(() => import("./pages/Integrations"));
const Users = lazyRetry(() => import("./pages/Users"));
const ContainerPolicies = lazyRetry(() => import("./pages/ContainerPolicies"));
const System = lazyRetry(() => import("./pages/System"));
const Telemetry = lazyRetry(() => import("./pages/Telemetry"));

function WordPressSiteRedirect() {
  const { id } = useParams<{ id: string }>();
  if (!id) return <Navigate to="/wordpress-toolkit" replace />;
  return <Navigate to={`/sites/${id}?tab=wordpress`} replace />;
}

function FilesRedirect() {
  const { domainOrId } = useParams<{ domainOrId: string }>();
  const navigate = useNavigate();
  useEffect(() => {
    if (!domainOrId) {
      navigate("/sites", { replace: true });
      return;
    }
    api.get<Array<{ id: string; domain: string }>>("/sites").then((sites) => {
      const match = sites.find(
        (s) => s.id === domainOrId || s.domain.toLowerCase() === domainOrId.toLowerCase()
      );
      if (match) {
        navigate(`/sites/${match.id}/files`, { replace: true });
      } else {
        navigate("/sites", { replace: true });
      }
    }).catch(() => {
      navigate("/sites", { replace: true });
    });
  }, [domainOrId, navigate]);

  return (
    <div className="flex items-center justify-center h-screen bg-dark-900">
      <div className="w-6 h-6 border-2 border-dark-600 border-t-rust-500 rounded-full animate-spin" />
    </div>
  );
}

function BackupsRedirect() {
  const [searchParams] = useSearchParams();
  const navigate = useNavigate();
  const siteId = searchParams.get("site");

  useEffect(() => {
    if (siteId) {
      navigate(`/sites/${siteId}/backups`, { replace: true });
      return;
    }
    api.get<Array<{ id: string }>>("/sites").then((sites) => {
      if (sites.length > 0) {
        navigate(`/sites/${sites[0].id}/backups`, { replace: true });
      } else {
        navigate("/sites", { replace: true });
      }
    }).catch(() => {
      navigate("/sites", { replace: true });
    });
  }, [siteId, navigate]);

  return (
    <div className="flex items-center justify-center h-screen bg-dark-900">
      <div className="w-6 h-6 border-2 border-dark-600 border-t-rust-500 rounded-full animate-spin" />
    </div>
  );
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <BrandingProvider>
    <AuthProvider>
      <ServerProvider>
      <BrowserRouter>
        <NotificationProvider>
        <ChunkErrorBoundary>
        <Suspense fallback={<div className="flex items-center justify-center h-screen bg-dark-900"><div className="w-6 h-6 border-2 border-dark-600 border-t-rust-500 rounded-full animate-spin" /></div>}>
          <Routes>
            <Route path="/login" element={<Login />} />
            <Route path="/setup" element={<Setup />} />
            <Route path="/register" element={<Register />} />
            <Route path="/forgot-password" element={<ForgotPassword />} />
            <Route path="/reset-password" element={<ResetPassword />} />
            <Route path="/verify-email" element={<VerifyEmail />} />
            <Route element={<LayoutShell />}>
              <Route path="/" element={<Dashboard />} />
              <Route path="/sites" element={<Sites />} />
              <Route path="/sites/:id" element={<SiteDetail />} />
              <Route path="/sites/:id/files" element={<Files />} />
              <Route path="/files/:domainOrId" element={<FilesRedirect />} />
              <Route path="/files" element={<Navigate to="/sites" replace />} />
              <Route path="/sites/:id/backups" element={<Backups />} />
              <Route path="/backups" element={<BackupsRedirect />} />
              <Route path="/sites/:id/crons" element={<Crons />} />
              <Route path="/sites/:id/deploy" element={<Deploy />} />
              <Route path="/sites/:id/wordpress" element={<WordPressSiteRedirect />} />
              <Route path="/wordpress" element={<Navigate to="/wordpress-toolkit" replace />} />
              <Route path="/wordpress-toolkit" element={<WordPressToolkit />} />
              <Route path="/cdn" element={<Cdn />} />
              <Route path="/dns" element={<Dns />} />
              <Route path="/databases" element={<Databases />} />
              <Route path="/terminal" element={<Terminal />} />
              <Route path="/logs" element={<RequireRole roles={["admin"]}><Logs /></RequireRole>} />
              <Route path="/apps" element={<RequireRole roles={["admin"]}><Apps /></RequireRole>} />
              <Route path="/git-deploys" element={<RequireRole roles={["admin"]}><GitDeploys /></RequireRole>} />
              <Route path="/extensions" element={<Navigate to="/integrations" replace />} />
              <Route path="/security" element={<RequireRole roles={["admin"]}><Security /></RequireRole>} />
              <Route path="/diagnostics" element={<Navigate to="/security?tab=diagnostics" replace />} />
              <Route path="/settings" element={<Settings />} />
              <Route path="/account" element={<Account />} />
              <Route path="/updates" element={<Navigate to="/system" replace />} />
              <Route path="/activity" element={<Navigate to="/logs?tab=audit" replace />} />
              <Route path="/system-logs" element={<Navigate to="/logs?tab=system" replace />} />
              <Route path="/mail" element={<Mail />} />
              <Route path="/servers" element={<RequireRole roles={["admin"]}><Servers /></RequireRole>} />
              <Route path="/migration" element={<RequireRole roles={["admin"]}><MigrationWizard /></RequireRole>} />
              <Route path="/reseller" element={<RequireRole roles={["reseller"]} redirectAdminTo="/resellers"><ResellerDashboard /></RequireRole>} />
              <Route path="/reseller/users" element={<RequireRole roles={["reseller"]} redirectAdminTo="/users"><ResellerUsers /></RequireRole>} />
              <Route path="/resellers" element={<RequireRole roles={["admin"]}><Resellers /></RequireRole>} />
              <Route path="/users" element={<RequireRole roles={["admin"]}><Users /></RequireRole>} />
              <Route path="/container-policies" element={<RequireRole roles={["admin"]}><ContainerPolicies /></RequireRole>} />
              <Route path="/backup-orchestrator" element={<RequireRole roles={["admin"]}><BackupOrchestrator /></RequireRole>} />
              {/* Incidents live in Monitoring's Status Page tab, so land there
                  rather than on the default Monitors tab. `resolveTab` clamps a
                  non-admin back to Monitors, so this is safe for both roles. */}
              <Route path="/incidents" element={<Navigate to="/monitoring?tab=statuspage" replace />} />
              <Route path="/secrets" element={<RequireRole roles={["admin"]}><SecretsManager /></RequireRole>} />
              <Route path="/integrations" element={<RequireRole roles={["admin"]}><Integrations /></RequireRole>} />
              <Route path="/webhooks" element={<Navigate to="/integrations" replace />} />
              <Route path="/notifications" element={<Notifications />} />
              <Route path="/monitoring" element={<Monitoring />} />
              <Route path="/system" element={<RequireRole roles={["admin"]}><System /></RequireRole>} />
              <Route path="/telemetry" element={<RequireRole roles={["admin"]}><Telemetry /></RequireRole>} />
              <Route path="/security-hardening" element={<Navigate to="/security?tab=lockdown" replace />} />
              <Route path="/monitors" element={<Navigate to="/monitoring" replace />} />
              <Route path="/alerts" element={<Navigate to="/monitoring?tab=alerts" replace />} />
            </Route>
            <Route path="/status" element={<PublicStatusPage />} />
            <Route path="*" element={<Navigate to="/" replace />} />
          </Routes>
        </Suspense>
        </ChunkErrorBoundary>
        </NotificationProvider>
      </BrowserRouter>
      </ServerProvider>
    </AuthProvider>
    </BrandingProvider>
  </StrictMode>
);

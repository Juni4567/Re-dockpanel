import { useState, FormEvent } from "react";
import { showGlobalNotification } from "../context/NotificationContext";
import ProvisionLog from "./ProvisionLog";
import Modal from "./Modal";
import { isDesktopApp } from "../utils/desktop";
import { generateStrongPassword } from "../utils/password";
import { useDesktopPorts } from "../hooks/useDesktopPorts";
import { wordpressApi } from "../services/wordpressApi";

export interface InstallWordPressModalProps {
  isOpen: boolean;
  onClose: () => void;
  siteId: string;
  domain: string;
  onSuccess?: () => void;
}

export function generateRandomPassword(length = 16): string {
  return generateStrongPassword(length);
}

export default function InstallWordPressModal({
  isOpen,
  onClose,
  siteId,
  domain,
  onSuccess,
}: InstallWordPressModalProps) {
  const [title, setTitle] = useState("My WordPress Site");
  const [adminUser, setAdminUser] = useState("admin");
  const [adminPass, setAdminPass] = useState(() => generateRandomPassword(16));
  const [adminEmail, setAdminEmail] = useState(() => `admin@${domain}`);
  const [showPassword, setShowPassword] = useState(false);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const [installId, setInstallId] = useState<string | null>(null);
  const [completed, setCompleted] = useState(false);
  const [dbEngine, setDbEngine] = useState<"sqlite" | "mariadb">("sqlite");
  const desktop = isDesktopApp();
  const { sslPort, buildSiteUrl } = useDesktopPorts(isOpen);

  if (!isOpen) return null;

  const siteBaseUrl = buildSiteUrl(domain, Boolean(desktop && sslPort));

  const handleClose = () => {
    if (loading) return;
    setInstallId(null);
    setCompleted(false);
    setError("");
    onClose();
  };

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    if (!adminUser.trim()) {
      setError("Admin username is required.");
      return;
    }
    if (!adminPass) {
      setError("Admin password is required.");
      return;
    }

    setError("");
    setLoading(true);
    setInstallId(null);
    setCompleted(false);

    try {
      const res = await wordpressApi.install(siteId, {
        title: title.trim() || "My WordPress Site",
        admin_user: adminUser.trim(),
        admin_pass: adminPass,
        admin_email: adminEmail.trim() || `admin@${domain}`,
        url: `http://${domain}`,
        ...(desktop ? { stream: true, db_engine: dbEngine } : {}),
      });

      if (res?.install_id) {
        setInstallId(res.install_id);
        return;
      }

      showGlobalNotification("success", `WordPress successfully installed for ${domain}!`);
      if (onSuccess) onSuccess();
      setLoading(false);
      handleClose();
    } catch (err) {
      const msg = err instanceof Error ? err.message : "Failed to install WordPress";
      setError(msg);
      showGlobalNotification("error", msg);
      setLoading(false);
    }
  };

  return (
    <Modal
      isOpen={isOpen}
      onClose={handleClose}
      preventClose={loading}
      size="md"
      titleId="install-wp-title"
      title={
        <span className="flex items-center gap-3">
          <span className="w-9 h-9 rounded-lg bg-accent-500/15 border border-accent-500/30 flex items-center justify-center text-accent-400 shrink-0">
            <svg className="w-5 h-5" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
              <path d="M12 2C6.486 2 2 6.486 2 12s4.486 10 10 10 10-4.486 10-10S17.514 2 12 2zm0 2c1.67 0 3.214.52 4.488 1.401L5.401 16.488A7.957 7.957 0 0 1 4 12c0-4.411 3.589-8 8-8zm0 16c-1.67 0-3.214-.52-4.488-1.401L18.599 7.512A7.957 7.957 0 0 1 20 12c0 4.411-3.589 8-8 8z" />
            </svg>
          </span>
          <span>
            <span className="block text-base font-semibold text-dark-50">Install WordPress</span>
            <span className="block text-xs font-normal text-dark-400">{domain}</span>
          </span>
        </span>
      }
      bodyClassName="p-6"
    >
        {error && (
          <div role="alert" className="mb-4 p-3 bg-danger-500/10 border border-danger-500/30 rounded-lg text-danger-400 text-xs">
            {error}
          </div>
        )}

        {installId ? (
          <div className="mt-4 space-y-4">
            <ProvisionLog
              sseUrl={`/api/services/install/${installId}/log`}
              title={`Installing WordPress on ${domain}...`}
              onComplete={() => {
                setLoading(false);
                setCompleted(true);
                showGlobalNotification("success", `WordPress is ready at http://${domain}`);
                if (onSuccess) onSuccess();
              }}
            />
            {completed && (
              <div className="flex flex-wrap items-center justify-end gap-2 pt-2 border-t border-dark-700">
                <a
                  href={`${siteBaseUrl}/`}
                  target="_blank"
                  rel="noreferrer"
                  className="px-3 py-2 rounded-lg text-xs font-medium bg-dark-800 border border-dark-600 text-dark-100 hover:bg-dark-700 transition-colors"
                >
                  Open Site
                </a>
                <a
                  href={`${siteBaseUrl}/wp-admin/`}
                  target="_blank"
                  rel="noreferrer"
                  className="px-3 py-2 rounded-lg text-xs font-medium bg-[#0073aa] hover:bg-[#005a87] text-white transition-colors"
                >
                  Open WP Admin
                </a>
                <button
                  type="button"
                  onClick={handleClose}
                  className="px-4 py-2 rounded-lg text-xs font-medium bg-rust-500 hover:bg-rust-600 text-white transition-colors"
                >
                  Done
                </button>
              </div>
            )}
          </div>
        ) : (
        <form onSubmit={handleSubmit} className="space-y-4">
          <div>
            <label htmlFor="wp-install-title" className="block text-xs font-medium text-dark-300 mb-1">Site Title</label>
            <input
              id="wp-install-title"
              type="text"
              value={title}
              onChange={(e) => setTitle(e.target.value)}
              className="w-full px-3 py-2 bg-dark-900 border border-dark-600 rounded-lg text-sm text-dark-50 focus:outline-none focus:border-accent-500"
              placeholder="My WordPress Site"
              disabled={loading}
            />
          </div>

          <div>
            <label htmlFor="wp-install-user" className="block text-xs font-medium text-dark-300 mb-1">Admin Username</label>
            <input
              id="wp-install-user"
              type="text"
              value={adminUser}
              onChange={(e) => setAdminUser(e.target.value)}
              className="w-full px-3 py-2 bg-dark-900 border border-dark-600 rounded-lg text-sm text-dark-50 focus:outline-none focus:border-accent-500"
              placeholder="admin"
              required
              disabled={loading}
            />
          </div>

          <div>
            <div className="flex items-center justify-between mb-1">
              <label htmlFor="wp-install-pass" className="block text-xs font-medium text-dark-300">Admin Password</label>
              <button
                type="button"
                onClick={() => setAdminPass(generateRandomPassword(16))}
                className="text-[11px] text-accent-400 hover:text-accent-300 transition-colors"
                disabled={loading}
              >
                Generate strong password
              </button>
            </div>
            <div className="relative">
              <input
                id="wp-install-pass"
                type={showPassword ? "text" : "password"}
                value={adminPass}
                onChange={(e) => setAdminPass(e.target.value)}
                className="w-full px-3 py-2 pr-12 bg-dark-900 border border-dark-600 rounded-lg text-sm text-dark-50 focus:outline-none focus:border-accent-500 font-mono"
                required
                disabled={loading}
              />
              <button
                type="button"
                onClick={() => setShowPassword(!showPassword)}
                className="absolute right-2 top-1/2 -translate-y-1/2 text-dark-400 hover:text-dark-200 text-xs p-1"
                aria-label={showPassword ? "Hide password" : "Show password"}
                disabled={loading}
              >
                {showPassword ? "Hide" : "Show"}
              </button>
            </div>
          </div>

          <div>
            <label htmlFor="wp-install-email" className="block text-xs font-medium text-dark-300 mb-1">Admin Email</label>
            <input
              id="wp-install-email"
              type="email"
              value={adminEmail}
              onChange={(e) => setAdminEmail(e.target.value)}
              className="w-full px-3 py-2 bg-dark-900 border border-dark-600 rounded-lg text-sm text-dark-50 focus:outline-none focus:border-accent-500"
              placeholder="admin@example.com"
              required
              disabled={loading}
            />
          </div>

          {desktop && (
            <div>
              <label htmlFor="wp-install-db" className="block text-xs font-medium text-dark-300 mb-1">Database Engine</label>
              <select
                id="wp-install-db"
                value={dbEngine}
                onChange={(e) => setDbEngine(e.target.value as "sqlite" | "mariadb")}
                disabled={loading}
                className="w-full px-3 py-2 bg-dark-900 border border-dark-600 rounded-lg text-sm text-dark-50 focus:outline-none focus:border-accent-500"
              >
                <option value="sqlite">SQLite (Zero-config embedded)</option>
                <option value="mariadb">MariaDB (Open-source MySQL Server)</option>
              </select>
            </div>
          )}

          <div className="pt-2 flex justify-end gap-3 border-t border-dark-700">
            <button
              type="button"
              onClick={handleClose}
              disabled={loading}
              className="px-4 py-2 rounded-lg text-sm font-medium text-dark-300 hover:bg-dark-700 transition-colors"
            >
              Cancel
            </button>
            <button
              type="submit"
              disabled={loading}
              className="px-4 py-2 rounded-lg text-sm font-medium bg-[#0073aa] hover:bg-[#005a87] text-white transition-colors flex items-center gap-2"
            >
              {loading ? (
                <>
                  <div className="w-4 h-4 border-2 border-white/30 border-t-white rounded-full animate-spin" />
                  <span>Installing...</span>
                </>
              ) : (
                <span>Install WordPress</span>
              )}
            </button>
          </div>
        </form>
        )}
    </Modal>
  );
}

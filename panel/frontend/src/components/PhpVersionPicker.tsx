import { useState, useEffect, useCallback } from "react";
import { api, ApiError } from "../api";
import { isDesktopApp } from "../utils/desktop";
import ProvisionLog from "./ProvisionLog";
import { MetricInfoTip } from "./FieldHelp";

export interface PhpVersion {
  version: string;
  installed: boolean;
  installed_patch?: string | null;
  latest_patch?: string | null;
  update_available?: boolean;
  eol?: boolean;
  fpm_running: boolean;
  socket: string;
}

interface Props {
  value: string;
  onChange: (version: string, ready: boolean) => void;
  disabled?: boolean;
  canInstall?: boolean;
  id?: string;
  className?: string;
}

export default function PhpVersionPicker({
  value,
  onChange,
  disabled,
  canInstall,
  id,
  className,
}: Props) {
  const desktop = isDesktopApp();
  const [versions, setVersions] = useState<PhpVersion[]>([]);
  const [catalogSource, setCatalogSource] = useState<string>("");
  const [loadFailed, setLoadFailed] = useState(false);
  const [checkingVersions, setCheckingVersions] = useState(false);
  const [installId, setInstallId] = useState<string | null>(null);
  const [installing, setInstalling] = useState<string | null>(null);
  const [updatingPatch, setUpdatingPatch] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");

  const load = useCallback(async (forceRefresh = false): Promise<PhpVersion[] | null> => {
    setCheckingVersions(true);
    setError("");
    try {
      const endpoint = forceRefresh ? "/php/versions?refresh=true" : "/php/versions";
      const res = await api.get<{ versions: PhpVersion[]; source?: string }>(endpoint);
      const list = res.versions ?? [];
      setVersions(list);
      setCatalogSource(res.source || "");
      setLoadFailed(list.length === 0);
      if (forceRefresh && list.length > 0) {
        setNotice(`Catalog refreshed (${list.length} PHP branches available)`);
        setTimeout(() => setNotice(""), 3500);
      }
      return list;
    } catch {
      setLoadFailed(true);
      return null;
    } finally {
      setCheckingVersions(false);
    }
  }, []);

  useEffect(() => {
    void load(false);
  }, [load]);

  useEffect(() => {
    if (!installing) return;
    const started = Date.now();
    const t = window.setInterval(async () => {
      const fresh = await load(false);
      const now = fresh?.find((x) => x.version === installing);
      if (now && now.installed && now.fpm_running) {
        window.clearInterval(t);
        const version = installing;
        setInstalling(null);
        setInstallId(null);
        onChange(version, true);
      } else if (Date.now() - started > 20 * 60 * 1000) {
        window.clearInterval(t);
        setInstalling(null);
        setError(
          `PHP ${installing} has not appeared after 20 minutes. Check the server's package manager and systemd logs.`,
        );
      }
    }, 10000);
    return () => window.clearInterval(t);
  }, [installing, load, onChange]);

  const known = (v: string) => versions.find((x) => x.version === v);
  const isReady = (v: string) => {
    const found = known(v);
    return found ? found.installed && found.fpm_running : true;
  };

  const selected = known(value);
  const needsInstall = !loadFailed && !isReady(value);

  const handleInstall = async () => {
    setError("");
    setInstalling(value);
    try {
      const res = await api.post<{ install_id: string }>("/php/install", { version: value });
      setInstallId(res.install_id);
    } catch (e) {
      setError(e instanceof ApiError ? e.message : "Could not start the install");
      setInstalling(null);
    }
  };

  const handleUpdatePatch = async () => {
    if (!desktop || !selected) return;
    setError("");
    setUpdatingPatch(true);
    try {
      const res = await api.post<{ install_id?: string; message?: string }>(
        `/desktop/modules/${encodeURIComponent(`php:${selected.version}`)}/update`,
        {},
      );
      if (res?.install_id) {
        setInstallId(res.install_id);
      } else {
        setNotice(res?.message || `Updated PHP ${selected.version}`);
        await load(true);
        setUpdatingPatch(false);
      }
    } catch (e) {
      setError(e instanceof Error ? e.message : `Failed to update PHP ${selected.version}`);
      setUpdatingPatch(false);
    }
  };

  const handleInstalled = async (okArg?: boolean, errDetail?: string) => {
    if (updatingPatch) {
      setUpdatingPatch(false);
      setInstallId(null);
      if (okArg === false) {
        setError(errDetail || `Failed to update PHP ${value}`);
      } else {
        setNotice(`Updated PHP ${value}`);
        await load(true);
      }
      return;
    }
    const fresh = await load(false);
    if (fresh === null) return;
    const now = fresh.find((x) => x.version === installing);
    const ok = !!now && now.installed && now.fpm_running;
    const version = installing;
    setInstalling(null);
    if (ok) {
      setInstallId(null);
      if (version) onChange(version, true);
      return;
    }
  };

  const label = (v: PhpVersion) => {
    const patchNote = v.installed_patch ? ` (${v.installed_patch})` : "";
    const eolNote = v.eol ? " · EOL" : "";
    const updNote = v.update_available && v.latest_patch ? ` → ${v.latest_patch} available` : "";
    if (!v.installed) {
      const availPatch = v.latest_patch ? ` (${v.latest_patch})` : "";
      return `PHP ${v.version}${availPatch}${eolNote} — installable`;
    }
    if (!v.fpm_running) return `PHP ${v.version}${patchNote} — installed, FPM stopped`;
    return `PHP ${v.version}${patchNote}${eolNote}${updNote}`;
  };

  const base: PhpVersion[] = loadFailed
    ? ["8.5", "8.4", "8.3", "8.2", "8.1"].map((version) => ({
        version,
        installed: true,
        fpm_running: true,
        socket: "",
      }))
    : [...versions];
  if (value && !base.some((v) => v.version === value)) {
    base.push({ version: value, installed: false, fpm_running: false, socket: "" });
  }
  const offered = base.sort((a, b) =>
    b.version.localeCompare(a.version, undefined, { numeric: true }),
  );

  return (
    <div className={className}>
      <div className="flex items-center gap-2">
        <select
          id={id}
          value={value}
          onChange={(e) => onChange(e.target.value, isReady(e.target.value))}
          disabled={disabled || !!installing || updatingPatch}
          className="flex-1 px-3 py-2 border border-dark-500 rounded-lg focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none text-sm bg-dark-800 disabled:opacity-50"
        >
          {offered.map((v) => (
            <option key={v.version} value={v.version}>
              {loadFailed ? `PHP ${v.version}` : label(v)}
            </option>
          ))}
        </select>
        <button
          type="button"
          onClick={() => void load(true)}
          disabled={checkingVersions || !!installing || updatingPatch}
          title="Check upstream for newly published PHP versions & patch updates"
          className="px-2.5 py-2 bg-dark-700 hover:bg-dark-600 border border-dark-500 text-dark-200 hover:text-dark-50 rounded-lg text-xs font-medium transition-colors disabled:opacity-50 shrink-0 flex items-center gap-1"
        >
          <svg
            className={`w-3.5 h-3.5 ${checkingVersions ? "animate-spin" : ""}`}
            fill="none"
            viewBox="0 0 24 24"
            stroke="currentColor"
            strokeWidth={2}
          >
            <path strokeLinecap="round" strokeLinejoin="round" d="M4 4v5h.582m15.356 2A8.001 8.001 0 004.582 9m0 0H9m11 11v-5h-.581m0 0a8.003 8.003 0 01-15.357-2m15.357 2H15" />
          </svg>
          <span className="hidden sm:inline">{checkingVersions ? "Checking…" : "Check"}</span>
        </button>
        <MetricInfoTip
          label="Dynamic PHP Catalog"
          description={
            desktop
              ? "Click Check to query windows.php.net live for new PHP minor releases and patch updates without waiting for a DockPanel release."
              : "Click Check to query your server's package repositories (ondrej/php, sury, or Remi) for available PHP-FPM branches."
          }
          items={[
            catalogSource ? `Catalog source: ${catalogSource}` : "Supports 1-click install of any listed branch.",
            "Installed branches show their exact patch release and flag available security updates.",
          ]}
          ctaLabel={desktop ? "Manage all modules" : undefined}
          ctaTo={desktop ? "/system?tab=modules" : undefined}
        />
      </div>

      {notice && <p className="mt-1.5 text-xs text-rust-400">{notice}</p>}

      {desktop && selected?.installed && selected.update_available && selected.latest_patch && !installing && (
        <div className="mt-2 px-3 py-2 bg-rust-500/10 border border-rust-500/30 rounded-lg flex items-center justify-between gap-2 flex-wrap">
          <span className="text-xs text-rust-300">
            PHP {selected.version} patch update available:{" "}
            <strong className="font-mono">{selected.installed_patch} → {selected.latest_patch}</strong>
          </span>
          <button
            type="button"
            disabled={updatingPatch}
            onClick={() => void handleUpdatePatch()}
            className="px-2.5 py-1 rounded bg-rust-500 hover:bg-rust-600 text-white text-xs font-semibold transition-colors disabled:opacity-50"
          >
            {updatingPatch ? "Updating..." : `Update to ${selected.latest_patch}`}
          </button>
        </div>
      )}

      {selected?.eol && (
        <p className="mt-1.5 text-[11px] text-warn-400">
          PHP {selected.version} is End-of-Life and no longer receives upstream security fixes. Consider upgrading to PHP 8.3 or 8.4.
        </p>
      )}

      {needsInstall && !installing && (
        <div className="mt-2 px-3 py-2.5 bg-warn-500/10 border border-warn-500/30 rounded-lg">
          <p className="text-xs text-warn-400">
            {desktop
              ? (selected && !selected.installed
                  ? `PHP ${value} is not installed locally yet.`
                  : `PHP ${value} worker is not ready yet.`)
              : (selected && !selected.installed
                  ? `PHP ${value} is not installed on this server.`
                  : `PHP ${value} is installed, but php${value}-fpm is not running.`)}
            {!canInstall && " Ask an administrator to install it."}
          </p>
          {canInstall && (
            <button
              type="button"
              onClick={handleInstall}
              className="mt-2 px-3 py-1 bg-rust-500 text-white rounded text-xs font-medium hover:bg-rust-600 transition-colors"
            >
              {selected && selected.installed ? `Start PHP ${value}-FPM` : `Install PHP ${value}`}
            </button>
          )}
        </div>
      )}

      {error && <p className="mt-2 text-xs text-danger-400">{error}</p>}

      {installId && (
        <div className="mt-2">
          <ProvisionLog
            sseUrl={`/api/services/install/${installId}/log`}
            title={updatingPatch ? `Updating PHP ${value}...` : undefined}
            onComplete={(ok, errDetail) => void handleInstalled(ok, errDetail)}
          />
        </div>
      )}
    </div>
  );
}

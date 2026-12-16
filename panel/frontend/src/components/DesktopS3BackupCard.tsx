import { useState, useEffect, useCallback } from "react";
import { api } from "../api";

export interface S3BackupConfig {
  enabled: boolean;
  auto_upload: boolean;
  endpoint: string;
  region: string;
  bucket: string;
  prefix: string;
  access_key_id: string;
  secret_access_key: string;
  has_secret: boolean;
}

interface DesktopS3BackupCardProps {
  initialConfig?: S3BackupConfig;
  onMessage?: (msg: { text: string; type: "success" | "error" }) => void;
}

export async function saveDesktopS3Config(cfg: S3BackupConfig): Promise<S3BackupConfig> {
  return api.put<S3BackupConfig>("/desktop/backups/s3-config", cfg);
}

export async function testDesktopS3Config(
  cfg: S3BackupConfig
): Promise<{ ok: boolean; message?: string }> {
  return api.post<{ ok: boolean; message?: string }>("/desktop/backups/s3-test", cfg);
}

export default function DesktopS3BackupCard({
  initialConfig,
  onMessage,
}: DesktopS3BackupCardProps) {
  const [cfg, setCfg] = useState<S3BackupConfig>(
    initialConfig ?? {
      enabled: false,
      auto_upload: false,
      endpoint: "",
      region: "auto",
      bucket: "",
      prefix: "dockpanel-desktop",
      access_key_id: "",
      secret_access_key: "",
      has_secret: false,
    }
  );
  const [saving, setSaving] = useState(false);
  const [testing, setTesting] = useState(false);

  const load = useCallback(async () => {
    try {
      const data = await api.get<S3BackupConfig>("/desktop/backups/s3-config");
      setCfg(data);
    } catch {
      // Non-fatal
    }
  }, []);

  useEffect(() => {
    if (!initialConfig) {
      load();
    }
  }, [load, initialConfig]);

  const handleSave = async () => {
    setSaving(true);
    try {
      const saved = await saveDesktopS3Config(cfg);
      setCfg({ ...saved, secret_access_key: "" });
      onMessage?.({
        text: "Offsite S3/R2 backup settings saved (secret encrypted via Windows DPAPI)",
        type: "success",
      });
    } catch (e) {
      onMessage?.({ text: e instanceof Error ? e.message : "Failed saving S3 config", type: "error" });
    } finally {
      setSaving(false);
    }
  };

  const handleTest = async () => {
    setTesting(true);
    try {
      const res = await testDesktopS3Config(cfg);
      onMessage?.({ text: res.message || "S3/R2 connection succeeded", type: "success" });
    } catch (e) {
      onMessage?.({ text: e instanceof Error ? e.message : "S3/R2 connection failed", type: "error" });
    } finally {
      setTesting(false);
    }
  };

  return (
    <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
      <div className="px-5 py-3 border-b border-dark-600 flex items-center justify-between gap-3">
        <div>
          <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">
            Scheduled &amp; Offsite Backups (S3 / Cloudflare R2 / Backblaze B2)
          </h3>
          <p className="text-xs text-dark-300 mt-0.5">
            Upload local site archives via native AWS SigV4. Secret access keys are encrypted at rest with Windows DPAPI.
          </p>
        </div>
        <label className="flex items-center gap-2 text-xs text-dark-200 cursor-pointer">
          <input
            type="checkbox"
            checked={cfg.enabled}
            onChange={(e) => setCfg({ ...cfg, enabled: e.target.checked })}
            className="rounded border-dark-600 text-rust-500 bg-dark-900"
          />
          <span>Enable Offsite S3/R2</span>
        </label>
      </div>

      <div className="p-5 space-y-3">
        <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <div>
            <label className="block text-[11px] text-dark-400 mb-1">Endpoint URL</label>
            <input
              type="url"
              value={cfg.endpoint}
              onChange={(e) => setCfg({ ...cfg, endpoint: e.target.value })}
              placeholder="https://<account>.r2.cloudflarestorage.com"
              className="w-full px-3 py-1.5 bg-dark-900 border border-dark-600 rounded text-xs font-mono text-dark-100"
            />
          </div>
          <div className="grid grid-cols-2 gap-2">
            <div>
              <label className="block text-[11px] text-dark-400 mb-1">Bucket</label>
              <input
                type="text"
                value={cfg.bucket}
                onChange={(e) => setCfg({ ...cfg, bucket: e.target.value })}
                placeholder="my-backups"
                className="w-full px-3 py-1.5 bg-dark-900 border border-dark-600 rounded text-xs font-mono text-dark-100"
              />
            </div>
            <div>
              <label className="block text-[11px] text-dark-400 mb-1">Region</label>
              <input
                type="text"
                value={cfg.region}
                onChange={(e) => setCfg({ ...cfg, region: e.target.value })}
                placeholder="auto"
                className="w-full px-3 py-1.5 bg-dark-900 border border-dark-600 rounded text-xs font-mono text-dark-100"
              />
            </div>
          </div>
          <div>
            <label className="block text-[11px] text-dark-400 mb-1">Access Key ID</label>
            <input
              type="text"
              value={cfg.access_key_id}
              onChange={(e) => setCfg({ ...cfg, access_key_id: e.target.value })}
              placeholder="AKIA..."
              className="w-full px-3 py-1.5 bg-dark-900 border border-dark-600 rounded text-xs font-mono text-dark-100"
            />
          </div>
          <div>
            <label className="block text-[11px] text-dark-400 mb-1">
              Secret Access Key {cfg.has_secret ? "(stored securely — leave blank to keep)" : ""}
            </label>
            <input
              type="password"
              value={cfg.secret_access_key}
              onChange={(e) => setCfg({ ...cfg, secret_access_key: e.target.value })}
              placeholder={cfg.has_secret ? "••••••••••••" : "Enter secret key"}
              className="w-full px-3 py-1.5 bg-dark-900 border border-dark-600 rounded text-xs font-mono text-dark-100"
            />
          </div>
        </div>

        <div className="flex flex-wrap items-center justify-between gap-3 pt-1">
          <label className="flex items-center gap-2 text-xs text-dark-200 cursor-pointer">
            <input
              type="checkbox"
              checked={cfg.auto_upload}
              onChange={(e) => setCfg({ ...cfg, auto_upload: e.target.checked })}
              className="rounded border-dark-600 text-rust-500 bg-dark-900"
            />
            <span>Automatically upload scheduled daily/weekly site backups</span>
          </label>

          <div className="flex items-center gap-2">
            <button
              type="button"
              disabled={testing || !cfg.endpoint || !cfg.bucket}
              onClick={handleTest}
              className="px-3 py-1.5 rounded-lg bg-dark-700 hover:bg-dark-600 text-dark-100 text-xs font-medium disabled:opacity-50"
            >
              {testing ? "Testing..." : "Test Bucket"}
            </button>
            <button
              type="button"
              disabled={saving}
              onClick={handleSave}
              className="px-3.5 py-1.5 rounded-lg bg-rust-500 hover:bg-rust-600 text-white text-xs font-medium disabled:opacity-50"
            >
              {saving ? "Saving..." : "Save Offsite Config"}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}

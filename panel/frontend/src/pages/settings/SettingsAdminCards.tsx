import { useState, useEffect } from "react";
import { api } from "../../api";
import ProvisionLog from "../../components/ProvisionLog";
import ConfirmDialog from "../../components/ConfirmDialog";
import { timeAgo } from "../../utils/format";

type ServiceStatus = Record<string, { installed?: boolean; running?: boolean; active?: boolean; version?: string | null }>;

// ── Service Installers Component ────────────────────────────────────────

export function ServiceInstallers({ pdnsApiUrl, setPdnsApiUrl, pdnsApiKey, setPdnsApiKey, showPdnsGuide, setShowPdnsGuide, saving, setSaving, setMessage }: {
  pdnsApiUrl: string;
  setPdnsApiUrl: (v: string) => void;
  pdnsApiKey: string;
  setPdnsApiKey: (v: string) => void;
  showPdnsGuide: boolean;
  setShowPdnsGuide: (v: boolean) => void;
  saving: string | null;
  setSaving: (v: string | null) => void;
  setMessage: (v: { text: string; type: string }) => void;
}) {
  const [status, setStatus] = useState<ServiceStatus | null>(null);
  const [mailStatus, setMailStatus] = useState<{ installed: boolean; running: boolean } | null>(null);
  const [installing, setInstalling] = useState<string | null>(null);
  const [installId, setInstallId] = useState<string | null>(null);
  const [uninstalling, setUninstalling] = useState<string | null>(null);
  const [msg, setMsg] = useState({ text: "", type: "" });
  const [showGuide, setShowGuide] = useState(false);
  const [svcPendingConfirm, setSvcPendingConfirm] = useState<{ service: string; label: string } | null>(null);

  const refreshStatus = () => {
    api.get<ServiceStatus>("/services/install-status")
      .then((d) => setStatus(d))
      .catch(() => {});
    api.get<{ installed: boolean; running: boolean }>("/mail/status")
      .then((d) => setMailStatus(d))
      .catch(() => setMailStatus({ installed: false, running: false }));
  };

  useEffect(refreshStatus, []);

  const [pdnsBackend, setPdnsBackend] = useState<"sqlite" | "pgsql">("sqlite");
  const [nodeStream, setNodeStream] = useState<"20" | "22" | "24">("22");

  const install = async (service: string, _label: string, body?: Record<string, unknown>) => {
    setInstalling(service);
    setInstallId(null);
    setMsg({ text: "", type: "" });
    try {
      const endpoint = service === "mail" ? "/mail/install" : `/services/install/${service}`;
      const result = await api.post<{ install_id?: string }>(endpoint, body ?? {});
      if (result.install_id) {
        setInstallId(result.install_id);
      } else {
        setMsg({ text: `${_label} installed successfully`, type: "success" });
        refreshStatus();
        setInstalling(null);
      }
    } catch (e) {
      setMsg({ text: e instanceof Error ? e.message : "Installation failed", type: "error" });
      setInstalling(null);
    }
  };

  const uninstall = (service: string, label: string) => {
    setSvcPendingConfirm({ service, label });
  };

  const executeUninstall = async () => {
    if (!svcPendingConfirm) return;
    const { service, label } = svcPendingConfirm;
    setSvcPendingConfirm(null);
    setUninstalling(service);
    setMsg({ text: "", type: "" });
    try {
      const endpoint = service === "mail" ? "/mail/uninstall" : `/services/uninstall/${service}`;
      await api.post(endpoint, {});
      setMsg({ text: `${label} uninstalled successfully`, type: "success" });
      refreshStatus();
    } catch (e) {
      setMsg({ text: e instanceof Error ? e.message : "Uninstall failed", type: "error" });
    } finally {
      setUninstalling(null);
    }
  };

  const services = [
    { id: "php", label: "PHP", desc: "PHP-FPM for dynamic websites (WordPress, Laravel, etc.)", field: "php", checkInstalled: (s: ServiceStatus) => s?.php?.installed, checkRunning: (s: ServiceStatus) => s?.php?.running, extra: (s: ServiceStatus) => s?.php?.version ? `v${s.php.version}` : null },
    { id: "certbot", label: "Certbot", desc: "Let's Encrypt SSL certificates with auto-renewal", field: "certbot", checkInstalled: (s: ServiceStatus) => s?.certbot?.installed, checkRunning: () => true, extra: () => null },
    { id: "ufw", label: "UFW Firewall", desc: "Firewall with default rules (SSH, HTTP, HTTPS, mail ports)", field: "ufw", checkInstalled: (s: ServiceStatus) => s?.ufw?.installed, checkRunning: (s: ServiceStatus) => s?.ufw?.active, extra: () => null },
    { id: "fail2ban", label: "Fail2Ban", desc: "Intrusion prevention with SSH, Nginx, Postfix jails", field: "fail2ban", checkInstalled: (s: ServiceStatus) => s?.fail2ban?.installed, checkRunning: (s: ServiceStatus) => s?.fail2ban?.running, extra: () => null },
    { id: "powerdns", label: "PowerDNS", desc: "Self-hosted authoritative DNS server with HTTP API", field: "powerdns", checkInstalled: (s: ServiceStatus) => s?.powerdns?.installed, checkRunning: (s: ServiceStatus) => s?.powerdns?.running, extra: () => null },
    { id: "mail", label: "Mail Server", desc: "Postfix + Dovecot + OpenDKIM for email hosting", field: "mail", checkInstalled: () => mailStatus?.installed ?? null, checkRunning: () => mailStatus?.running ?? false, extra: () => null },
    { id: "redis", label: "Redis", desc: "In-memory cache and data store for PHP applications", field: "redis", checkInstalled: (s: ServiceStatus) => s?.redis?.installed, checkRunning: (s: ServiceStatus) => s?.redis?.running, extra: () => null },
    { id: "nodejs", label: "Node.js", desc: "JavaScript runtime for builds, SSR, and npm packages", field: "nodejs", checkInstalled: (s: ServiceStatus) => s?.nodejs?.installed, checkRunning: () => null, extra: () => null },
    { id: "composer", label: "Composer", desc: "PHP dependency manager for Laravel, Symfony, Drupal", field: "composer", checkInstalled: (s: ServiceStatus) => s?.composer?.installed, checkRunning: () => null, extra: () => null },
    { id: "waf", label: "WAF (ModSecurity)", desc: "Web Application Firewall with OWASP CRS — blocks SQL injection, XSS, and OWASP Top 10", field: "waf", checkInstalled: (s: ServiceStatus) => s?.waf?.installed, checkRunning: () => null, extra: () => null },
    { id: "cloudflared", label: "Cloudflare Tunnel", desc: "Expose sites without port forwarding — zero-trust access via Cloudflare's network", field: "cloudflared", checkInstalled: (s: ServiceStatus) => s?.cloudflared?.installed, checkRunning: (s: ServiceStatus) => s?.cloudflared?.running, extra: () => null },
    { id: "sshpass", label: "sshpass", desc: "Required for password-authenticated SFTP backup destinations — not needed for SSH-key or S3 destinations", field: "sshpass", checkInstalled: (s: ServiceStatus) => s?.sshpass?.installed, checkRunning: () => null, extra: () => null },
    { id: "supervisor", label: "Supervisor", desc: "Process control daemon for managing background queue workers and long-running scripts", field: "supervisor", checkInstalled: (s: ServiceStatus) => s?.supervisor?.installed, checkRunning: (s: ServiceStatus) => s?.supervisor?.running, extra: () => null },
    { id: "ffmpeg", label: "FFmpeg", desc: "Audio and video transcoding toolkit for media pipelines and thumbnails", field: "ffmpeg", checkInstalled: (s: ServiceStatus) => s?.ffmpeg?.installed, checkRunning: () => null, extra: () => null },
    { id: "postgresql", label: "PostgreSQL", desc: "Native host PostgreSQL database server and psql client", field: "postgresql", checkInstalled: (s: ServiceStatus) => s?.postgresql?.installed, checkRunning: (s: ServiceStatus) => s?.postgresql?.running, extra: () => null },
    { id: "valkey", label: "Valkey", desc: "Open-source Redis-compatible in-memory key-value store", field: "valkey", checkInstalled: (s: ServiceStatus) => s?.valkey?.installed, checkRunning: (s: ServiceStatus) => s?.valkey?.running, extra: () => null },
    { id: "clamav", label: "ClamAV", desc: "Open-source antivirus engine and signature scanner for host malware checks", field: "clamav", checkInstalled: (s: ServiceStatus) => s?.clamav?.installed, checkRunning: (s: ServiceStatus) => s?.clamav?.running, extra: () => null },
    { id: "lynis", label: "Lynis", desc: "Host security auditing and compliance hardening scanner", field: "lynis", checkInstalled: (s: ServiceStatus) => s?.lynis?.installed, checkRunning: () => null, extra: () => null },
    { id: "crowdsec-bouncer", label: "CrowdSec Bouncer", desc: "Firewall bouncer enforcing CrowdSec blocklists (requires CrowdSec installed)", field: "crowdsec_bouncer", checkInstalled: (s: ServiceStatus) => s?.crowdsec_bouncer?.installed, checkRunning: (s: ServiceStatus) => s?.crowdsec_bouncer?.running, extra: () => null },
  ];

  return (
    <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
      <div className="px-5 py-3 border-b border-dark-600">
        <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Services</h3>
        <p className="text-xs text-dark-200 mt-0.5">One-click install for common server software</p>
      </div>
      <div className="p-5 space-y-4">
        {installId && (
          <ProvisionLog
            sseUrl={`/api/services/install/${installId}/log`}
            onComplete={() => {
              setInstallId(null);
              setInstalling(null);
              refreshStatus();
            }}
          />
        )}

        {msg.text && (
          <div className={`px-4 py-2 rounded-lg text-sm border ${msg.type === "success" ? "bg-rust-500/10 text-rust-400 border-rust-500/20" : "bg-danger-500/10 text-danger-400 border-danger-500/20"}`}>
            {msg.text}
          </div>
        )}

        {/* Issue #120: this detached uninstall bar rendered here, above the
            service list, while the Uninstall buttons that arm it sit in the rows
            below. It is a portalled dialog now — see components/ConfirmDialog. */}
        {svcPendingConfirm && (
          <ConfirmDialog
            label={`Uninstall ${svcPendingConfirm.label}?`}
            tone="danger"
            onConfirm={executeUninstall}
            onCancel={() => setSvcPendingConfirm(null)}
          />
        )}

        <button
          onClick={() => setShowGuide(!showGuide)}
          className="flex items-center gap-2 text-sm text-accent-400 hover:text-accent-300 transition-colors"
        >
          <svg className="w-4 h-4" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
            <path strokeLinecap="round" strokeLinejoin="round" d="M11.25 11.25l.041-.02a.75.75 0 011.063.852l-.708 2.836a.75.75 0 001.063.853l.041-.021M21 12a9 9 0 11-18 0 9 9 0 0118 0zm-9-3.75h.008v.008H12V8.25z" />
          </svg>
          {showGuide ? "Hide details" : "What do these install?"}
          <svg className={`w-3 h-3 transition-transform ${showGuide ? "rotate-180" : ""}`} fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2.5}>
            <path strokeLinecap="round" strokeLinejoin="round" d="M19.5 8.25l-7.5 7.5-7.5-7.5" />
          </svg>
        </button>

        {showGuide && (
          <div className="bg-dark-900 border border-dark-500 p-4 text-xs text-dark-200 space-y-2">
            <p><span className="text-dark-100 font-medium">PHP</span> — Installs PHP-FPM + common extensions (mysql, curl, gd, mbstring, xml, zip, opcache). Required for WordPress and PHP sites.</p>
            <p><span className="text-dark-100 font-medium">Certbot</span> — Installs Let's Encrypt certbot with nginx plugin. Enables auto-renewal timer. Required for free SSL certificates.</p>
            <p><span className="text-dark-100 font-medium">UFW</span> — Installs firewall, opens SSH/HTTP/HTTPS/SMTP/IMAPS ports, enables with deny-by-default policy.</p>
            <p><span className="text-dark-100 font-medium">Fail2Ban</span> — Installs intrusion prevention. Creates jails for SSH brute-force, nginx auth failures, Postfix, and Dovecot.</p>
            <p><span className="text-dark-100 font-medium">PowerDNS</span> — Installs an authoritative DNS server with your choice of SQLite (no database server required) or PostgreSQL backend. Auto-configures the HTTP API and saves credentials to Settings.</p>
            <p><span className="text-dark-100 font-medium">Mail Server</span> — Installs Postfix (SMTP), Dovecot (IMAP/POP3), and OpenDKIM (DKIM signing). Creates vmail user, configures virtual mailbox hosting with SASL auth and submission port (587). Manage domains and mailboxes from the Mail page.</p>
            <p><span className="text-dark-100 font-medium">Redis</span> — Installs Redis in-memory data store. Used as cache backend for PHP applications (WordPress object cache, Laravel, Drupal). Runs as a systemd service on port 6379.</p>
            <p><span className="text-dark-100 font-medium">Node.js</span> — Installs selected Node.js LTS (20/22/24) and npm via NodeSource. Used for build tools, SSR frameworks (Next.js, Nuxt), and running JavaScript/TypeScript applications.</p>
            <p><span className="text-dark-100 font-medium">Composer</span> — Installs Composer globally at /usr/local/bin. The standard PHP dependency manager used by Laravel, Symfony, Drupal, and most PHP frameworks.</p>
            <p><span className="text-dark-100 font-medium">Supervisor</span> — Installs the Supervisor process control daemon for monitoring and automatically restarting background workers and queue consumers.</p>
            <p><span className="text-dark-100 font-medium">FFmpeg</span> — Installs the FFmpeg media transcoding CLI for video, audio, and thumbnail processing pipelines.</p>
            <p><span className="text-dark-100 font-medium">PostgreSQL</span> — Installs the native host PostgreSQL database server and psql client alongside systemd management.</p>
            <p><span className="text-dark-100 font-medium">Valkey</span> — Installs Valkey, an open-source Redis-compatible in-memory data store and object cache daemon.</p>
            <p><span className="text-dark-100 font-medium">ClamAV</span> — Installs the ClamAV antivirus engine and signature scanner for host malware checks.</p>
            <p><span className="text-dark-100 font-medium">Lynis</span> — Installs Lynis, a security auditing and system compliance scanner.</p>
            <p><span className="text-dark-100 font-medium">CrowdSec Bouncer</span> — Installs the CrowdSec firewall bouncer to enforce active blocklists (requires CrowdSec engine installed).</p>
          </div>
        )}

        <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
          {services.map((svc) => {
            const installed = status ? svc.checkInstalled(status) : null;
            const running = status ? svc.checkRunning(status) : null;
            const extra = status ? svc.extra(status) : null;

            return (
              <div key={svc.id} className="border border-dark-500 bg-dark-900/50 p-4 flex items-center justify-between">
                <div className="min-w-0">
                  <div className="flex items-center gap-2">
                    <span className="text-sm font-medium text-dark-50">{svc.label}</span>
                    {extra && <span className="text-[10px] text-dark-300">{extra}</span>}
                    {installed === true && running !== null && (
                      <span className={`w-2 h-2 rounded-full ${running ? "bg-rust-400" : "bg-warn-400"}`} title={running ? "Running" : "Installed but not running"} />
                    )}
                  </div>
                  <p className="text-[10px] text-dark-300 mt-0.5">{svc.desc}</p>
                  {svc.id === "powerdns" && !installed && (
                    <div className="flex items-center gap-1.5 mt-2">
                      <span className="text-[10px] text-dark-400 uppercase tracking-wider">Backend</span>
                      <div className="flex items-center rounded-lg border border-dark-600 overflow-hidden text-[10px] font-medium" title="SQLite needs no database server and is recommended for most setups.">
                        <button
                          type="button"
                          onClick={() => setPdnsBackend("sqlite")}
                          className={`px-2 py-1 ${pdnsBackend === "sqlite" ? "bg-dark-600 text-dark-50" : "bg-dark-800 text-dark-400 hover:text-dark-200"}`}
                        >SQLite</button>
                        <button
                          type="button"
                          onClick={() => setPdnsBackend("pgsql")}
                          className={`px-2 py-1 ${pdnsBackend === "pgsql" ? "bg-dark-600 text-dark-50" : "bg-dark-800 text-dark-400 hover:text-dark-200"}`}
                        >PostgreSQL</button>
                      </div>
                    </div>
                  )}
                  {svc.id === "nodejs" && !installed && (
                    <div className="flex items-center gap-1.5 mt-2">
                      <label htmlFor="dp-nodejs-stream" className="text-[10px] text-dark-400 uppercase tracking-wider">Stream</label>
                      <select
                        id="dp-nodejs-stream"
                        value={nodeStream}
                        onChange={(e) => setNodeStream(e.target.value as "20" | "22" | "24")}
                        className="bg-dark-800 border border-dark-600 rounded-lg px-2 py-0.5 text-[10px] font-medium text-dark-100 focus:outline-none focus:border-accent-500"
                      >
                        <option value="20">Node 20 LTS</option>
                        <option value="22">Node 22 LTS</option>
                        <option value="24">Node 24 LTS</option>
                      </select>
                    </div>
                  )}
                </div>
                {installed ? (
                  <div className="flex items-center gap-2 shrink-0 ml-3">
                    <span className="text-[10px] text-dark-300 uppercase tracking-wider">Installed</span>
                    {(
                      <button
                        onClick={() => uninstall(svc.id, svc.label)}
                        disabled={uninstalling !== null || installing !== null}
                        className="px-2.5 py-1 bg-danger-500/10 text-danger-400 border border-danger-500/20 rounded-lg text-[10px] font-medium hover:bg-danger-500/20 disabled:opacity-50"
                      >
                        {uninstalling === svc.id ? "Removing..." : "Uninstall"}
                      </button>
                    )}
                  </div>
                ) : (
                  <button
                    onClick={() => install(
                      svc.id,
                      svc.label,
                      svc.id === "powerdns"
                        ? { backend: pdnsBackend }
                        : svc.id === "nodejs"
                          ? { version: nodeStream }
                          : undefined
                    )}
                    disabled={installing !== null}
                    className="px-3 py-1.5 bg-rust-500 text-white rounded-lg text-xs font-medium hover:bg-rust-600 disabled:opacity-50 shrink-0 ml-3"
                  >
                    {installing === svc.id ? "Installing..." : "Install"}
                  </button>
                )}
              </div>
            );
          })}
        </div>

        {/* PowerDNS API Configuration */}
        <div className="border-t border-dark-600 pt-4 mt-2 space-y-3">
          <div className="flex items-center justify-between">
            <h4 className="text-xs font-medium text-dark-200 uppercase font-mono tracking-widest">PowerDNS API Configuration</h4>
            <button
              onClick={() => setShowPdnsGuide(!showPdnsGuide)}
              className="flex items-center gap-1.5 text-xs text-accent-400 hover:text-accent-300 transition-colors"
            >
              <svg className="w-3.5 h-3.5" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
                <path strokeLinecap="round" strokeLinejoin="round" d="M11.25 11.25l.041-.02a.75.75 0 011.063.852l-.708 2.836a.75.75 0 001.063.853l.041-.021M21 12a9 9 0 11-18 0 9 9 0 0118 0zm-9-3.75h.008v.008H12V8.25z" />
              </svg>
              {showPdnsGuide ? "Hide guide" : "Setup guide"}
            </button>
          </div>

          {showPdnsGuide && (
            <div className="bg-dark-900 border border-dark-500 p-4 space-y-3 text-sm">
              <p className="text-dark-200">The one-click <span className="text-dark-100 font-medium">Install</span> button above does all of this for you — choose <span className="text-dark-100 font-mono">SQLite</span> (no database server needed, recommended for most setups) or <span className="text-dark-100 font-mono">PostgreSQL</span>, and the API URL + key are generated and saved automatically.</p>
              <p className="text-dark-200 font-medium">Prefer to set it up by hand? SQLite backend:</p>
              <pre className="bg-dark-950 border border-dark-600 p-3 text-xs text-dark-100 font-mono overflow-x-auto whitespace-pre">{`# Install PowerDNS with the SQLite backend
apt install pdns-server pdns-backend-sqlite3 sqlite3

# Create the database from the bundled schema
mkdir -p /var/lib/powerdns
sqlite3 /var/lib/powerdns/pdns.sqlite3 < /usr/share/doc/pdns-backend-sqlite3/schema.sqlite3.sql
chown -R pdns:pdns /var/lib/powerdns`}</pre>
              <p className="text-dark-200 font-medium">Configure <span className="text-dark-100 font-mono">/etc/powerdns/pdns.conf</span>:</p>
              <pre className="bg-dark-950 border border-dark-600 p-3 text-xs text-dark-100 font-mono overflow-x-auto whitespace-pre">{`launch=gsqlite3
gsqlite3-database=/var/lib/powerdns/pdns.sqlite3

# Enable HTTP API
api=yes
api-key=your-secret-key-here
webserver=yes
webserver-address=127.0.0.1
webserver-port=8081
webserver-allow-from=127.0.0.1`}</pre>
              <p className="text-xs text-dark-300">On Ubuntu (and anywhere <span className="font-mono text-dark-200">systemd-resolved</span> is running) port 53 is already taken by the stub resolver on <span className="font-mono text-dark-200">127.0.0.53</span>, so PowerDNS's default wildcard bind fails with <span className="font-mono text-dark-200">Address already in use</span> and the service restart-loops. Add a <span className="font-mono text-dark-200">local-address</span> line listing your real IPs — the one-click installer detects this and does it for you:</p>
              <pre className="bg-dark-950 border border-dark-600 p-3 text-xs text-dark-100 font-mono overflow-x-auto whitespace-pre">{`local-address=YOUR.PUBLIC.IP.HERE,127.0.0.1`}</pre>
              <p className="text-xs text-dark-300">Prefer PostgreSQL? DockPanel's database runs in the <span className="font-mono text-dark-200">dockpanel-postgres</span> container, not on localhost — so <span className="font-mono text-dark-200">sudo -u postgres createdb pdns</span> won't work. Use the one-click installer's PostgreSQL option (it creates the <span className="font-mono text-dark-200">pdns</span> database inside the container for you).</p>
              <p className="text-dark-200 font-medium">Then restart and verify:</p>
              <pre className="bg-dark-950 border border-dark-600 p-3 text-xs text-dark-100 font-mono overflow-x-auto whitespace-pre">{`systemctl restart pdns
curl -s -H "X-API-Key: your-secret-key-here" \\
  http://127.0.0.1:8081/api/v1/servers/localhost | jq .`}</pre>
              <p className="text-xs text-dark-300">After setup, enter the API URL and key below, then create zones from the DNS page.</p>
            </div>
          )}

          <div className="grid grid-cols-1 md:grid-cols-2 gap-3">
            <div>
              <label htmlFor="pdns-url" className="block text-xs font-medium text-dark-100 mb-1">API URL</label>
              <input
                id="pdns-url"
                type="url"
                value={pdnsApiUrl}
                onChange={(e) => setPdnsApiUrl(e.target.value)}
                className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm focus:ring-2 focus:ring-accent-500 outline-none font-mono"
                placeholder="http://127.0.0.1:8081"
              />
            </div>
            <div>
              <label htmlFor="pdns-key" className="block text-xs font-medium text-dark-100 mb-1">API Key</label>
              <input
                id="pdns-key"
                type="password"
                value={pdnsApiKey}
                onChange={(e) => setPdnsApiKey(e.target.value)}
                className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm focus:ring-2 focus:ring-accent-500 outline-none font-mono"
              />
              <p className="text-xs text-dark-300 mt-1">The api-key value from /etc/powerdns/pdns.conf</p>
            </div>
          </div>
          <div className="flex justify-end">
            <button
              onClick={async () => {
                setSaving("pdns");
                setMessage({ text: "", type: "" });
                try {
                  const body: Record<string, string> = { pdns_api_url: pdnsApiUrl };
                  if (pdnsApiKey && pdnsApiKey !== "********") {
                    body.pdns_api_key = pdnsApiKey;
                  }
                  await api.put("/settings", body);
                  setMessage({ text: "PowerDNS settings saved", type: "success" });
                } catch (e) {
                  setMessage({ text: e instanceof Error ? e.message : "Failed", type: "error" });
                } finally {
                  setSaving(null);
                }
              }}
              disabled={saving === "pdns"}
              className="px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600 disabled:opacity-50"
            >
              {saving === "pdns" ? "Saving..." : "Save PowerDNS Config"}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}

// ── AI Build/Deploy Diagnosis (BYO API key, default off) ───────────────

const AI_DIAGNOSIS_PROVIDERS = [
  { id: "anthropic", label: "Anthropic", placeholder: "claude-sonnet-5" },
  { id: "openai", label: "OpenAI", placeholder: "gpt-4o" },
  { id: "gemini", label: "Gemini", placeholder: "gemini-2.0-flash" },
  { id: "grok", label: "Grok (xAI)", placeholder: "grok-2-latest" },
];

export function AiDiagnosisSettings({ setMessage }: { setMessage: (m: { text: string; type: string }) => void }) {
  const [enabled, setEnabled] = useState(false);
  const [provider, setProvider] = useState("anthropic");
  const [model, setModel] = useState("");
  const [apiKey, setApiKey] = useState("");
  const [loaded, setLoaded] = useState(false);
  const [saving, setSaving] = useState(false);

  const load = () => {
    api.get<Record<string, string>>("/settings")
      .then((data) => {
        setEnabled(data.ai_diagnosis_enabled === "true");
        setProvider(data.ai_diagnosis_provider || "anthropic");
        setModel(data.ai_diagnosis_model || "");
        setApiKey(data.ai_diagnosis_api_key || "");
        setLoaded(true);
      })
      .catch(() => setLoaded(true));
  };

  useEffect(() => { load(); }, []);

  const save = async () => {
    setSaving(true);
    try {
      const body: Record<string, string> = {
        ai_diagnosis_enabled: enabled ? "true" : "false",
        ai_diagnosis_provider: provider,
        ai_diagnosis_model: model.trim(),
      };
      // Don't overwrite a stored key with the mask placeholder — same guard as PowerDNS.
      if (apiKey && apiKey !== "********") {
        body.ai_diagnosis_api_key = apiKey;
      }
      await api.put("/settings", body);
      setMessage({ text: "AI diagnosis settings saved", type: "success" });
      load();
    } catch (e) {
      setMessage({ text: e instanceof Error ? e.message : "Failed to save AI diagnosis settings", type: "error" });
    } finally {
      setSaving(false);
    }
  };

  const activeProvider = AI_DIAGNOSIS_PROVIDERS.find((p) => p.id === provider) ?? AI_DIAGNOSIS_PROVIDERS[0];

  return (
    <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
      <div className="px-5 py-3 border-b border-dark-600">
        <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">AI Build/Deploy Diagnosis</h3>
        <p className="text-xs text-dark-200 mt-0.5">
          Bring your own API key to get an AI-generated root-cause explanation for a failed Git Deploy, on demand from its history entry.
        </p>
        <p className="text-[10px] text-dark-300 mt-1 italic">
          Off by default. Nothing is ever sent automatically — this only fires when enabled here AND you click "Explain with AI" on a specific failed deploy.
        </p>
      </div>
      <div className="p-5 space-y-4">
        <div className="flex items-center justify-between border border-dark-600 bg-dark-900/50 rounded p-4">
          <div>
            <div className="text-sm font-medium text-dark-50">Enable AI diagnosis</div>
            <p className="text-[10px] text-dark-300 mt-0.5">Requires a provider, model, and API key below.</p>
          </div>
          <button
            type="button"
            onClick={() => setEnabled(!enabled)}
            className={`px-3 py-1.5 text-xs font-medium rounded-md ${enabled ? "bg-rust-500 text-white hover:bg-rust-600" : "bg-dark-600 text-dark-100 hover:bg-dark-500"}`}
          >
            {enabled ? "Enabled" : "Disabled"}
          </button>
        </div>

        <div className="grid grid-cols-1 md:grid-cols-2 gap-3">
          <div>
            <label htmlFor="ai-diag-provider" className="block text-xs font-medium text-dark-100 mb-1">Provider</label>
            <select
              id="ai-diag-provider"
              value={provider}
              onChange={(e) => setProvider(e.target.value)}
              className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm focus:ring-2 focus:ring-accent-500 outline-none bg-dark-900"
            >
              {AI_DIAGNOSIS_PROVIDERS.map((p) => (
                <option key={p.id} value={p.id}>{p.label}</option>
              ))}
            </select>
          </div>
          <div>
            <label htmlFor="ai-diag-model" className="block text-xs font-medium text-dark-100 mb-1">Model</label>
            <input
              id="ai-diag-model"
              type="text"
              value={model}
              onChange={(e) => setModel(e.target.value)}
              className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm focus:ring-2 focus:ring-accent-500 outline-none font-mono"
              placeholder={activeProvider.placeholder}
            />
          </div>
        </div>

        <div>
          <label htmlFor="ai-diag-key" className="block text-xs font-medium text-dark-100 mb-1">API Key</label>
          <input
            id="ai-diag-key"
            type="password"
            value={apiKey}
            onChange={(e) => setApiKey(e.target.value)}
            className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm focus:ring-2 focus:ring-accent-500 outline-none font-mono"
            placeholder={`Your ${activeProvider.label} API key`}
          />
          <p className="text-xs text-dark-300 mt-1">Stored encrypted at rest. Failure output is redacted for obvious secrets (passwords, tokens, private keys) before it's sent, and truncated to the last ~8000 characters.</p>
        </div>

        <div className="flex justify-end">
          <button
            onClick={save}
            disabled={saving || !loaded}
            className="px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600 disabled:opacity-50"
          >
            {saving ? "Saving..." : "Save AI Diagnosis Settings"}
          </button>
        </div>
      </div>
    </div>
  );
}

// ── MCP Server Component ─────────────────────────────────────────────────

export function McpServerSettings({ setMessage, onManageKeys }: { setMessage: (m: { text: string; type: string }) => void; onManageKeys: () => void }) {
  const [enabled, setEnabled] = useState(false);
  const [bindMode, setBindMode] = useState("loopback");
  const [loaded, setLoaded] = useState(false);
  const [saving, setSaving] = useState(false);

  const load = () => {
    api.get<Record<string, string>>("/settings")
      .then((data) => {
        setEnabled(data.mcp_server_enabled === "true");
        setBindMode(data.mcp_bind_mode || "loopback");
        setLoaded(true);
      })
      .catch(() => setLoaded(true));
  };

  useEffect(() => { load(); }, []);

  const save = async () => {
    setSaving(true);
    try {
      await api.put("/settings", {
        mcp_server_enabled: enabled ? "true" : "false",
        mcp_bind_mode: bindMode,
      });
      setMessage({ text: "MCP server record saved", type: "success" });
      load();
    } catch (e) {
      setMessage({ text: e instanceof Error ? e.message : "Failed to save MCP server settings", type: "error" });
    } finally {
      setSaving(false);
    }
  };

  const endpoint = bindMode === "direct"
    ? "Whatever address you set in /etc/dockpanel/mcp.env's LISTEN_ADDR — not proxied by nginx in this mode."
    : `${window.location.origin}/mcp`;

  return (
    <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
      <div className="px-5 py-3 border-b border-dark-600">
        <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">MCP Server</h3>
        <p className="text-xs text-dark-200 mt-0.5">
          Read-only DockPanel introspection for AI agents (list sites, read logs/metrics, check security posture) over the Model Context Protocol.
        </p>
        <p className="text-[10px] text-dark-300 mt-1 italic">
          The toggle and bind mode below are a record for this Settings page to display — they don't start, stop, or
          reconfigure the <code>dockpanel-mcp</code> systemd service themselves. Set them to match what you've actually
          done on the host.
        </p>
      </div>
      <div className="p-5 space-y-4">
        <div className="flex items-center justify-between border border-dark-600 bg-dark-900/50 rounded p-4">
          <div>
            <div className="text-sm font-medium text-dark-50">MCP server enabled</div>
            <p className="text-[10px] text-dark-300 mt-0.5">Reflects whether you've run <code>systemctl enable --now dockpanel-mcp</code> on the host.</p>
          </div>
          <button
            type="button"
            onClick={() => setEnabled(!enabled)}
            className={`px-3 py-1.5 text-xs font-medium rounded-md ${enabled ? "bg-rust-500 text-white hover:bg-rust-600" : "bg-dark-600 text-dark-100 hover:bg-dark-500"}`}
          >
            {enabled ? "Enabled" : "Disabled"}
          </button>
        </div>

        <div>
          <label htmlFor="mcp-bind-mode" className="block text-xs font-medium text-dark-100 mb-1">Bind mode</label>
          <select
            id="mcp-bind-mode"
            value={bindMode}
            onChange={(e) => setBindMode(e.target.value)}
            className="w-full px-3 py-2 border border-dark-500 rounded-lg text-sm focus:ring-2 focus:ring-accent-500 outline-none bg-dark-900"
          >
            <option value="loopback">Loopback, proxied by nginx (recommended)</option>
            <option value="direct">Direct bind (advanced — bypasses nginx and TLS)</option>
          </select>
          <p className="text-xs text-dark-300 mt-1">
            Endpoint once running: <code className="font-mono text-dark-100">{endpoint}</code>
          </p>
        </div>

        <div className="border border-dark-600 bg-dark-900/50 rounded p-4 space-y-1.5">
          <p className="text-xs font-medium text-dark-100">Setup, if you haven't already</p>
          <ol className="text-[10px] text-dark-300 list-decimal list-inside space-y-0.5">
            <li>Mint an API key named "MCP server" — <button type="button" onClick={onManageKeys} className="text-rust-400 hover:text-rust-300 underline">manage API keys</button>.</li>
            <li>Save it to <code>/etc/dockpanel/mcp.token</code> on the host (root:root, mode 600).</li>
            <li>Run <code>systemctl enable --now dockpanel-mcp</code>.</li>
          </ol>
        </div>

        <div className="flex justify-end">
          <button
            onClick={save}
            disabled={saving || !loaded}
            className="px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600 disabled:opacity-50"
          >
            {saving ? "Saving..." : "Save MCP Server Record"}
          </button>
        </div>
      </div>
    </div>
  );
}

// ── SSH Keys Component ──────────────────────────────────────────────────

export function SSHKeys() {
  const [keys, setKeys] = useState<{ type: string; fingerprint: string; comment: string; key: string }[]>([]);
  const [newKey, setNewKey] = useState("");
  const [adding, setAdding] = useState(false);
  const [msg, setMsg] = useState({ text: "", type: "" });

  useEffect(() => {
    api.get<{ keys: typeof keys }>("/ssh-keys").then(d => setKeys(d.keys || [])).catch(() => {});
  }, []);

  return (
    <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
      <div className="px-5 py-3 border-b border-dark-600">
        <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">SSH Keys</h3>
        <p className="text-xs text-dark-200 mt-0.5">Manage authorized SSH keys for root access</p>
      </div>
      <div className="p-5 space-y-3">
        {msg.text && <div className={`px-3 py-2 rounded text-xs ${msg.type === "success" ? "bg-rust-500/10 text-rust-400" : "bg-danger-500/10 text-danger-400"}`}>{msg.text}</div>}
        {keys.length === 0 && (
          <p className="text-xs text-dark-400 text-center py-2">No SSH keys configured</p>
        )}
        {keys.map((k) => (
          <div key={k.fingerprint} className="flex items-center justify-between bg-dark-900 border border-dark-500 px-4 py-2">
            <div className="min-w-0">
              <span className="text-xs text-dark-50 font-mono block truncate">{k.comment || k.key}</span>
              <span className="text-[10px] text-dark-300 font-mono">{k.fingerprint}</span>
            </div>
            <button type="button" aria-label={`Remove SSH key ${k.comment || k.fingerprint}`} onClick={async () => {
              try { await api.delete(`/ssh-keys/${encodeURIComponent(k.fingerprint)}`); setKeys(keys.filter(x => x.fingerprint !== k.fingerprint)); setMsg({ text: "Key removed", type: "success" }); }
              catch (e) { setMsg({ text: e instanceof Error ? e.message : "Failed to remove key", type: "error" }); }
            }} className="p-1 text-dark-300 hover:text-danger-400 shrink-0 ml-2">
              <svg className="w-4 h-4" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={1.5}><path strokeLinecap="round" strokeLinejoin="round" d="M6 18L18 6M6 6l12 12" /></svg>
            </button>
          </div>
        ))}
        <div className="flex gap-2">
          <input type="text" value={newKey} onChange={(e) => setNewKey(e.target.value)} placeholder="ssh-ed25519 AAAA... user@host" className="flex-1 px-3 py-2 border border-dark-500 rounded-lg text-xs font-mono focus:ring-2 focus:ring-accent-500 outline-none" />
          <button disabled={adding || !newKey.startsWith("ssh-")} onClick={async () => {
            setAdding(true); setMsg({ text: "", type: "" });
            try { await api.post("/ssh-keys", { key: newKey }); setNewKey(""); const d = await api.get<{ keys: typeof keys }>("/ssh-keys"); setKeys(d.keys || []); setMsg({ text: "Key added", type: "success" }); }
            catch (e) { setMsg({ text: e instanceof Error ? e.message : "Failed", type: "error" }); }
            finally { setAdding(false); }
          }} className="px-3 py-2 bg-rust-500 text-white rounded-lg text-xs font-medium hover:bg-rust-600 disabled:opacity-50 shrink-0">
            {adding ? "Adding..." : "Add Key"}
          </button>
        </div>
      </div>
    </div>
  );
}

// ── Auto-Updates Component ──────────────────────────────────────────────

export function AutoUpdates() {
  const [status, setStatus] = useState<{ installed: boolean; enabled: boolean } | null>(null);
  const [toggling, setToggling] = useState(false);
  // Local, and rendered under the toggle on purpose. A page-level banner on a
  // page this long is a message the operator never sees next to the control
  // they clicked — the #120 shape. Keep the answer where the question was.
  const [error, setError] = useState("");

  useEffect(() => {
    api.get<{ installed: boolean; enabled: boolean }>("/auto-updates/status").then(setStatus).catch(() => {});
  }, []);

  const toggle = async () => {
    if (!status) return;
    setToggling(true);
    setError("");
    try {
      await api.post(status.enabled ? "/auto-updates/disable" : "/auto-updates/enable", {});
      setStatus({ ...status, installed: true, enabled: !status.enabled });
    } catch (e) {
      // The switch used to slide back with no explanation, which on a host
      // family where unattended-upgrades is not the mechanism is the ONLY
      // outcome it can have. Silence there reads as "done".
      setError(e instanceof Error ? e.message : "Could not change automatic security updates");
    }
    finally { setToggling(false); }
  };

  return (
    <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
      <div className="px-5 py-3 border-b border-dark-600">
        <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Auto-Updates</h3>
        <p className="text-xs text-dark-200 mt-0.5">Automatically install security patches</p>
      </div>
      <div className="p-5">
        <div className="flex items-center justify-between">
          <div>
            <p className="text-sm text-dark-100">Automatic security updates</p>
            <p className="text-xs text-dark-300 mt-0.5">Uses unattended-upgrades to apply security patches automatically</p>
          </div>
          <button type="button" role="switch" aria-checked={Boolean(status?.enabled)} aria-label="Automatic security updates" onClick={toggle} disabled={toggling} className={`relative inline-flex h-6 w-11 items-center rounded-full transition-colors shrink-0 ${status?.enabled ? "bg-rust-500" : "bg-dark-600"}`}>
            <span className={`inline-block h-4 w-4 transform rounded-full bg-white transition-transform ${status?.enabled ? "translate-x-6" : "translate-x-1"}`} />
          </button>
        </div>
        {error && <p className="text-xs text-danger-400 mt-3">{error}</p>}
      </div>
    </div>
  );
}

// ── Image Vulnerability Scanning ────────────────────────────────────────

interface ImageScanSettingsState {
  enabled: boolean;
  on_deploy: boolean;
  deploy_gate: string;
  interval_hours: number;
  installed: boolean;
}

export function ImageScanSettings({ setMessage }: { setMessage: (m: { text: string; type: string }) => void }) {
  const [s, setS] = useState<ImageScanSettingsState | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [installing, setInstalling] = useState(false);
  const [uninstallConfirm, setUninstallConfirm] = useState(false);
  const [lastSweep, setLastSweep] = useState<{ scanned_at: string; image_count: number } | null>(null);

  const load = () => {
    setLoadError(null);
    api.get<ImageScanSettingsState>("/image-scan/settings")
      .then(setS)
      .catch((e: unknown) => {
        setS(null);
        setLoadError(e instanceof Error ? e.message : "Failed to load settings");
      });
    api.get<{ image: string; scanned_at: string }[]>("/image-scan/recent")
      .then(scans => {
        if (!scans || scans.length === 0) { setLastSweep(null); return; }
        const newest = scans.reduce((acc, x) =>
          new Date(x.scanned_at).getTime() > new Date(acc.scanned_at).getTime() ? x : acc
        );
        setLastSweep({ scanned_at: newest.scanned_at, image_count: scans.length });
      })
      .catch(() => setLastSweep(null));
  };

  useEffect(() => { load(); }, []);

  const update = async (patch: Partial<ImageScanSettingsState>) => {
    if (!s) return;
    const next = { ...s, ...patch };
    setS(next);
    setSaving(true);
    try {
      await api.put("/image-scan/settings", {
        enabled: next.enabled,
        on_deploy: next.on_deploy,
        deploy_gate: next.deploy_gate,
        interval_hours: next.interval_hours,
      });
      setMessage({ text: "Image scan settings saved", type: "success" });
    } catch (e) {
      setMessage({ text: `Save failed: ${(e as Error).message || "unknown"}`, type: "error" });
      load();
    } finally {
      setSaving(false);
    }
  };

  const install = async () => {
    setInstalling(true);
    try {
      await api.post("/image-scan/install", {});
      setMessage({ text: "Scanner installed (grype)", type: "success" });
      load();
    } catch (e) {
      setMessage({ text: `Install failed: ${(e as Error).message || "unknown"}`, type: "error" });
    } finally {
      setInstalling(false);
    }
  };

  const uninstall = async () => {
    setInstalling(true);
    try {
      await api.post("/image-scan/uninstall", {});
      setMessage({ text: "Scanner removed", type: "success" });
      load();
    } catch (e) {
      setMessage({ text: `Uninstall failed: ${(e as Error).message || "unknown"}`, type: "error" });
    } finally {
      setInstalling(false);
      setUninstallConfirm(false);
    }
  };

  if (!s) {
    return (
      <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
        <div className="px-5 py-3 border-b border-dark-600">
          <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Image Vulnerability Scanning</h3>
        </div>
        {loadError ? (
          <div className="p-5 flex items-center justify-between gap-3">
            <p className="text-sm text-danger-400">Could not load scanner settings: {loadError}</p>
            <button type="button" onClick={load} className="px-3 py-1.5 bg-dark-600 text-dark-50 rounded-lg text-xs font-medium hover:bg-dark-500 shrink-0">Retry</button>
          </div>
        ) : (
          <div className="p-5 space-y-3">
            <div className="h-14 bg-dark-700/60 rounded animate-pulse" />
            <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
              <div className="h-16 bg-dark-700/60 rounded animate-pulse" />
              <div className="h-16 bg-dark-700/60 rounded animate-pulse" />
            </div>
          </div>
        )}
      </div>
    );
  }

  return (
    <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
      <div className="px-5 py-3 border-b border-dark-600">
        <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Image Vulnerability Scanning</h3>
        <p className="text-xs text-dark-200 mt-0.5">Scan deployed Docker images for known CVEs (grype). Per-app badges appear on the Apps page.</p>
      </div>
      <div className="p-5 space-y-4">
        <div className="flex items-center justify-between border border-dark-600 bg-dark-900/50 rounded p-4">
          <div>
            <div className="text-sm font-medium text-dark-50 flex items-center gap-2">
              Scanner (grype)
              <span
                className={`w-2 h-2 rounded-full ${s.installed ? "bg-rust-400" : "bg-dark-500"}`}
                role="img"
                aria-label={s.installed ? "Scanner installed" : "Scanner not installed"}
                title={s.installed ? "Installed" : "Not installed"}
              />
            </div>
            <p className="text-[10px] text-dark-300 mt-0.5">~70MB binary + vulnerability database. Required for any scanning.</p>
            {s.installed && (
              <p className="text-[10px] text-dark-300 mt-1">
                {lastSweep
                  ? <>Last scan <span title={new Date(lastSweep.scanned_at).toLocaleString()} className="text-dark-200">{timeAgo(lastSweep.scanned_at)}</span> · {lastSweep.image_count} image{lastSweep.image_count === 1 ? "" : "s"} on file</>
                  : <>No scans recorded yet.</>}
              </p>
            )}
          </div>
          {s.installed ? (
            uninstallConfirm ? (
              <div className="flex gap-2">
                <button type="button" onClick={uninstall} disabled={installing} className="px-2.5 py-1 bg-danger-500 text-white rounded-lg text-[10px] font-medium hover:bg-danger-600 disabled:opacity-50">
                  {installing ? "Removing..." : "Confirm uninstall"}
                </button>
                <button type="button" onClick={() => setUninstallConfirm(false)} className="px-2.5 py-1 bg-dark-600 text-dark-200 rounded-lg text-[10px] font-medium hover:bg-dark-500">
                  Cancel
                </button>
              </div>
            ) : (
              <button type="button" onClick={() => setUninstallConfirm(true)} aria-label="Uninstall image scanner" className="px-2.5 py-1 bg-danger-500/10 text-danger-400 border border-danger-500/20 rounded-lg text-[10px] font-medium hover:bg-danger-500/20">
                Uninstall
              </button>
            )
          ) : (
            <button type="button" onClick={install} disabled={installing} className="px-3 py-1.5 bg-rust-500 text-white rounded-lg text-xs font-medium hover:bg-rust-600 disabled:opacity-50">
              {installing ? "Installing..." : "Install Scanner"}
            </button>
          )}
        </div>

        {!s.installed && (
          <p className="text-[11px] text-dark-300 -mt-2 ml-1">Install the scanner above to enable scheduled scans and the deploy gate.</p>
        )}

        <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <label className="flex items-start gap-3 border border-dark-600 bg-dark-900/50 rounded p-4 cursor-pointer hover:bg-dark-900">
            <input
              type="checkbox"
              checked={s.enabled}
              disabled={!s.installed || saving}
              onChange={e => update({ enabled: e.target.checked })}
              className="mt-1"
            />
            <div>
              <div className="text-sm font-medium text-dark-50">Enable scheduled scans</div>
              <p className="text-[10px] text-dark-300 mt-0.5">Background sweep rescans every running app's image at the interval below.</p>
            </div>
          </label>

          <label className="flex items-start gap-3 border border-dark-600 bg-dark-900/50 rounded p-4 cursor-pointer hover:bg-dark-900">
            <input
              type="checkbox"
              checked={s.on_deploy}
              disabled={!s.installed || saving}
              onChange={e => update({ on_deploy: e.target.checked })}
              className="mt-1"
            />
            <div>
              <div className="text-sm font-medium text-dark-50">Gate deploys on scan results</div>
              <p className="text-[10px] text-dark-300 mt-0.5">Refuse an image whose last scan exceeds the threshold below &mdash; on deploys, image changes, compose and stacks. Updating an app is exempt: it re-pulls the same reference, so the scan on file describes the image being replaced.</p>
            </div>
          </label>
        </div>

        <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <div className="border border-dark-600 bg-dark-900/50 rounded p-4">
            <label htmlFor="dp-settingsadmincards-1" className="block text-xs font-mono text-dark-300 uppercase tracking-widest mb-2">Deploy gate threshold</label>
            <select id="dp-settingsadmincards-1"
              value={s.deploy_gate}
              disabled={saving}
              onChange={e => update({ deploy_gate: e.target.value })}
              className="w-full px-3 py-2 bg-dark-800 border border-dark-500 rounded text-sm text-dark-50"
            >
              <option value="none">None — never block</option>
              <option value="critical">Critical only</option>
              <option value="high">High or Critical</option>
              <option value="medium">Medium, High, or Critical</option>
            </select>
            <p className="text-[10px] text-dark-300 mt-2">Only enforced when "Gate deploys" is on.</p>
          </div>

          <div className="border border-dark-600 bg-dark-900/50 rounded p-4">
            <label htmlFor="dp-settingsadmincards-2" className="block text-xs font-mono text-dark-300 uppercase tracking-widest mb-2">Rescan interval (hours)</label>
            <input id="dp-settingsadmincards-2"
              type="number"
              min={1}
              max={720}
              value={s.interval_hours}
              disabled={saving}
              onChange={e => {
                const v = parseInt(e.target.value, 10);
                if (!Number.isNaN(v)) update({ interval_hours: v });
              }}
              className="w-full px-3 py-2 bg-dark-800 border border-dark-500 rounded text-sm text-dark-50 font-mono"
            />
            <p className="text-[10px] text-dark-300 mt-2">Background sweep skips images scanned within this window.</p>
          </div>
        </div>
      </div>
    </div>
  );
}

// ── WordPress vulnerability scanning ────────────────────────────────────
// Direct peer of ImageScanSettings above — same shape, same "off by
// default" posture. Before this, a critically-vulnerable plugin stayed
// invisible until an operator manually reopened a site's toolkit and
// clicked Scan; there was no schedule and no alert.

interface WpScanSettingsState {
  enabled: boolean;
  interval_hours: number;
}

export function WpVulnScanSettings({ setMessage }: { setMessage: (m: { text: string; type: string }) => void }) {
  const [s, setS] = useState<WpScanSettingsState | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  const load = () => {
    setLoadError(null);
    api.get<WpScanSettingsState>("/wordpress/vuln-scan-settings")
      .then(setS)
      .catch((e: unknown) => {
        setS(null);
        setLoadError(e instanceof Error ? e.message : "Failed to load settings");
      });
  };

  useEffect(() => { load(); }, []);

  const update = async (patch: Partial<WpScanSettingsState>) => {
    if (!s) return;
    const next = { ...s, ...patch };
    setS(next);
    setSaving(true);
    try {
      await api.put("/wordpress/vuln-scan-settings", {
        enabled: next.enabled,
        interval_hours: next.interval_hours,
      });
      setMessage({ text: "WordPress vulnerability scan settings saved", type: "success" });
    } catch (e) {
      setMessage({ text: `Save failed: ${(e as Error).message || "unknown"}`, type: "error" });
      load();
    } finally {
      setSaving(false);
    }
  };

  if (!s) {
    return (
      <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
        <div className="px-5 py-3 border-b border-dark-600">
          <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">WordPress Vulnerability Scanning</h3>
        </div>
        {loadError ? (
          <div className="p-5 flex items-center justify-between gap-3">
            <p className="text-sm text-danger-400">Could not load scanner settings: {loadError}</p>
            <button type="button" onClick={load} className="px-3 py-1.5 bg-dark-600 text-dark-50 rounded-lg text-xs font-medium hover:bg-dark-500 shrink-0">Retry</button>
          </div>
        ) : (
          <div className="p-5 space-y-3">
            <div className="h-14 bg-dark-700/60 rounded animate-pulse" />
            <div className="h-14 bg-dark-700/60 rounded animate-pulse" />
          </div>
        )}
      </div>
    );
  }

  return (
    <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
      <div className="px-5 py-3 border-b border-dark-600">
        <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">WordPress Vulnerability Scanning</h3>
        <p className="text-xs text-dark-200 mt-0.5">Scan every WordPress site's plugins for known CVEs on a schedule. Manual scans (site toolkit &rarr; Vuln Scan) are unaffected either way.</p>
      </div>
      <div className="p-5 space-y-4">
        <label className="flex items-start gap-3 border border-dark-600 bg-dark-900/50 rounded p-4 cursor-pointer hover:bg-dark-900">
          <input
            type="checkbox"
            checked={s.enabled}
            disabled={saving}
            onChange={e => update({ enabled: e.target.checked })}
            className="mt-1"
          />
          <div>
            <div className="text-sm font-medium text-dark-50">Enable scheduled scans</div>
            <p className="text-[10px] text-dark-300 mt-0.5">Background sweep rescans every WordPress site at the interval below and alerts on critical or high severity findings.</p>
          </div>
        </label>

        <div className="border border-dark-600 bg-dark-900/50 rounded p-4 max-w-xs">
          <label htmlFor="dp-settingsadmincards-3" className="block text-xs font-mono text-dark-300 uppercase tracking-widest mb-2">Rescan interval (hours)</label>
          <input id="dp-settingsadmincards-3"
            type="number"
            min={1}
            max={720}
            value={s.interval_hours}
            disabled={saving}
            onChange={e => {
              const v = parseInt(e.target.value, 10);
              if (!Number.isNaN(v)) update({ interval_hours: v });
            }}
            className="w-full px-3 py-2 bg-dark-800 border border-dark-500 rounded text-sm text-dark-50 font-mono"
          />
          <p className="text-[10px] text-dark-300 mt-2">Background sweep skips sites scanned within this window.</p>
        </div>
      </div>
    </div>
  );
}

// ── SBOM (syft) ─────────────────────────────────────────────────────────

interface SbomSettingsState {
  installed: boolean;
}

export function SbomSettings({ setMessage }: { setMessage: (m: { text: string; type: string }) => void }) {
  const [s, setS] = useState<SbomSettingsState | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [installing, setInstalling] = useState(false);
  const [uninstallConfirm, setUninstallConfirm] = useState(false);

  const load = () => {
    setLoadError(null);
    api.get<SbomSettingsState>("/sbom/settings")
      .then(setS)
      .catch((e: unknown) => {
        setS(null);
        setLoadError(e instanceof Error ? e.message : "Failed to load settings");
      });
  };

  useEffect(() => { load(); }, []);

  const install = async () => {
    setInstalling(true);
    try {
      await api.post("/sbom/install", {});
      setMessage({ text: "SBOM generator installed (syft)", type: "success" });
      load();
    } catch (e) {
      setMessage({ text: `Install failed: ${(e as Error).message || "unknown"}`, type: "error" });
    } finally {
      setInstalling(false);
    }
  };

  const uninstall = async () => {
    setInstalling(true);
    try {
      await api.post("/sbom/uninstall", {});
      setMessage({ text: "SBOM generator removed", type: "success" });
      load();
    } catch (e) {
      setMessage({ text: `Uninstall failed: ${(e as Error).message || "unknown"}`, type: "error" });
    } finally {
      setInstalling(false);
      setUninstallConfirm(false);
    }
  };

  if (!s) {
    return (
      <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
        <div className="px-5 py-3 border-b border-dark-600">
          <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">SBOM Generation</h3>
        </div>
        {loadError ? (
          <div className="p-5 flex items-center justify-between gap-3">
            <p className="text-sm text-danger-400">Could not load SBOM settings: {loadError}</p>
            <button type="button" onClick={load} className="px-3 py-1.5 bg-dark-600 text-dark-50 rounded-lg text-xs font-medium hover:bg-dark-500 shrink-0">Retry</button>
          </div>
        ) : (
          <div className="p-5">
            <div className="h-14 bg-dark-700/60 rounded animate-pulse" />
          </div>
        )}
      </div>
    );
  }

  return (
    <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
      <div className="px-5 py-3 border-b border-dark-600">
        <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">SBOM Generation</h3>
        <p className="text-xs text-dark-200 mt-0.5">Generate SPDX 2.3 SBOMs for deployed images on demand (syft). Use the "Download SBOM" button on any app's scan drawer.</p>
        <p className="text-[10px] text-dark-300 mt-1 italic">On-demand only — no schedule, no deploy gate. Install or uninstall is the only configuration.</p>
      </div>
      <div className="p-5 space-y-4">
        <div className="flex items-center justify-between border border-dark-600 bg-dark-900/50 rounded p-4">
          <div>
            <div className="text-sm font-medium text-dark-50 flex items-center gap-2">
              Generator (syft)
              <span
                className={`w-2 h-2 rounded-full ${s.installed ? "bg-rust-400" : "bg-dark-500"}`}
                role="img"
                aria-label={s.installed ? "Generator installed" : "Generator not installed"}
                title={s.installed ? "Installed" : "Not installed"}
              />
            </div>
            <p className="text-[10px] text-dark-300 mt-0.5">~80MB binary. Required to generate SBOMs from container images.</p>
          </div>
          {s.installed ? (
            uninstallConfirm ? (
              <div className="flex gap-2">
                <button type="button" onClick={uninstall} disabled={installing} className="px-2.5 py-1 bg-danger-500 text-white rounded-lg text-[10px] font-medium hover:bg-danger-600 disabled:opacity-50">
                  {installing ? "Removing..." : "Confirm uninstall"}
                </button>
                <button type="button" onClick={() => setUninstallConfirm(false)} className="px-2.5 py-1 bg-dark-600 text-dark-200 rounded-lg text-[10px] font-medium hover:bg-dark-500">
                  Cancel
                </button>
              </div>
            ) : (
              <button type="button" onClick={() => setUninstallConfirm(true)} aria-label="Uninstall SBOM generator" className="px-2.5 py-1 bg-danger-500/10 text-danger-400 border border-danger-500/20 rounded-lg text-[10px] font-medium hover:bg-danger-500/20">
                Uninstall
              </button>
            )
          ) : (
            <button type="button" onClick={install} disabled={installing} className="px-3 py-1.5 bg-rust-500 text-white rounded-lg text-xs font-medium hover:bg-rust-600 disabled:opacity-50">
              {installing ? "Installing..." : "Install Generator"}
            </button>
          )}
        </div>
      </div>
    </div>
  );
}

// ── Prometheus scrape endpoint ──────────────────────────────────────────

interface PromSettingsState {
  enabled: boolean;
  token_configured: boolean;
  token_prefix: string | null;
}

export function PrometheusSettings({ setMessage }: { setMessage: (m: { text: string; type: string }) => void }) {
  const [s, setS] = useState<PromSettingsState | null>(null);
  const [saving, setSaving] = useState(false);
  const [newToken, setNewToken] = useState<string | null>(null);
  const [rotateConfirm, setRotateConfirm] = useState(false);

  const load = () => {
    api.get<PromSettingsState>("/prometheus/settings")
      .then(setS)
      .catch(() => setS(null));
  };

  useEffect(() => { load(); }, []);

  const save = async (enabled: boolean, rotate: boolean) => {
    setSaving(true);
    try {
      const res = await api.post<{ token: string | null; message: string }>("/prometheus/settings", {
        enabled,
        rotate_token: rotate,
      });
      if (res.token) setNewToken(res.token);
      setMessage({ text: res.message, type: "success" });
      load();
    } catch (e) {
      setMessage({ text: `Failed: ${(e as Error).message || "unknown"}`, type: "error" });
    } finally {
      setSaving(false);
      setRotateConfirm(false);
    }
  };

  const copy = (text: string) => {
    navigator.clipboard.writeText(text).then(
      () => setMessage({ text: "Copied to clipboard", type: "success" }),
      () => setMessage({ text: "Copy failed", type: "error" }),
    );
  };

  if (!s) {
    return (
      <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
        <div className="px-5 py-3 border-b border-dark-600">
          <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Prometheus Metrics</h3>
        </div>
        <div className="p-5 space-y-3">
          <div className="h-12 bg-dark-700/60 rounded animate-pulse" />
          <div className="h-16 bg-dark-700/60 rounded animate-pulse" />
        </div>
      </div>
    );
  }

  const scrapeUrl = `${window.location.origin}/api/metrics`;
  const scrapeConfig = `scrape_configs:
  - job_name: 'dockpanel'
    metrics_path: /api/metrics
    scheme: ${window.location.protocol.replace(":", "")}
    bearer_token: ${newToken ?? "<your-scrape-token>"}
    static_configs:
      - targets: ['${window.location.host}']`;

  return (
    <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
      <div className="px-5 py-3 border-b border-dark-600">
        <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Prometheus Metrics</h3>
        <p className="text-xs text-dark-200 mt-0.5">
          Expose CPU, memory, disk, GPU, sites, and alerts in Prometheus exposition format at <span className="font-mono text-dark-50">/api/metrics</span> for external monitoring stacks to scrape.
        </p>
      </div>
      <div className="p-5 space-y-4">
        <div className="flex items-center justify-between border border-dark-600 bg-dark-900/50 rounded p-4">
          <div>
            <div className="text-sm font-medium text-dark-50 flex items-center gap-2">
              Scrape endpoint
              <span className={`w-2 h-2 rounded-full ${s.enabled ? "bg-rust-400" : "bg-dark-500"}`} title={s.enabled ? "Enabled" : "Disabled"} />
            </div>
            <p className="text-[10px] text-dark-300 mt-0.5">
              {s.enabled
                ? "Active. Scrapers need the bearer token below."
                : "Disabled. When disabled, /api/metrics returns 404 (hides the endpoint)."}
            </p>
          </div>
          <button
            onClick={() => save(!s.enabled, false)}
            disabled={saving}
            className={`px-3 py-1.5 text-xs font-medium rounded-md disabled:opacity-50 ${
              s.enabled
                ? "bg-danger-500/10 text-danger-400 border border-danger-500/20 hover:bg-danger-500/20"
                : "bg-rust-500 text-white hover:bg-rust-600"
            }`}
          >
            {saving ? "..." : s.enabled ? "Disable" : "Enable"}
          </button>
        </div>

        {s.enabled && (
          <>
            <div className="border border-dark-600 bg-dark-900/50 rounded p-4 space-y-3">
              <div className="flex items-center justify-between">
                <div>
                  <div className="text-sm font-medium text-dark-50">Scrape token</div>
                  <p className="text-[10px] text-dark-300 mt-0.5">
                    {s.token_configured
                      ? <>Active token starts with <span className="font-mono text-dark-50">{s.token_prefix ?? "dpms_…"}</span>. Rotate invalidates the old one immediately.</>
                      : "No token configured."}
                  </p>
                </div>
                <button
                  type="button"
                  onClick={() => setRotateConfirm(true)}
                  disabled={saving}
                  className="px-2.5 py-1 bg-dark-600 text-dark-100 border border-dark-500 rounded-lg text-[10px] font-medium hover:bg-dark-500 disabled:opacity-50"
                >
                  Rotate
                </button>
                {rotateConfirm && (
                  <ConfirmDialog
                    title="Rotate Scrape Token"
                    label="Rotate the Prometheus scrape token? The existing bearer token will be invalidated immediately."
                    confirmLabel="Rotate Token"
                    tone="danger"
                    onConfirm={() => {
                      setRotateConfirm(false);
                      void save(s.enabled, true);
                    }}
                    onCancel={() => setRotateConfirm(false)}
                  />
                )}
              </div>

              {newToken && (
                <div className="border border-warn-500/30 bg-warn-500/5 rounded p-3">
                  <div className="text-[10px] font-medium text-warn-400 uppercase tracking-wider mb-1">Save this token — it won't be shown again</div>
                  <div className="flex items-center gap-2">
                    <code className="flex-1 text-xs font-mono text-dark-50 break-all">{newToken}</code>
                    <button
                      onClick={() => copy(newToken)}
                      className="px-2 py-1 bg-dark-700 border border-dark-500 text-dark-100 rounded text-[10px] hover:bg-dark-600 shrink-0"
                    >
                      Copy
                    </button>
                  </div>
                </div>
              )}
            </div>

            <div className="border border-dark-600 bg-dark-900/50 rounded p-4 space-y-2">
              <div className="flex items-center justify-between">
                <div className="text-sm font-medium text-dark-50">Endpoint URL</div>
                <button
                  onClick={() => copy(scrapeUrl)}
                  className="px-2 py-1 bg-dark-700 border border-dark-500 text-dark-100 rounded text-[10px] hover:bg-dark-600"
                >
                  Copy URL
                </button>
              </div>
              <code className="block text-xs font-mono text-dark-100 break-all">{scrapeUrl}</code>
            </div>

            <div className="border border-dark-600 bg-dark-900/50 rounded p-4 space-y-2">
              <div className="flex items-center justify-between">
                <div className="text-sm font-medium text-dark-50">Prometheus scrape config</div>
                <button
                  onClick={() => copy(scrapeConfig)}
                  className="px-2 py-1 bg-dark-700 border border-dark-500 text-dark-100 rounded text-[10px] hover:bg-dark-600"
                >
                  Copy YAML
                </button>
              </div>
              <pre className="text-[11px] font-mono text-dark-100 whitespace-pre-wrap break-all">{scrapeConfig}</pre>
              <p className="text-[10px] text-dark-300">
                Drop this block under <span className="font-mono">scrape_configs:</span> in your <span className="font-mono">prometheus.yml</span>.
              </p>
            </div>
          </>
        )}
      </div>
    </div>
  );
}

// ── ACME contact address ──────────────────────────────────────────────
//
// The panel hands an email to Let's Encrypt as the account contact. Until
// v2.28.0 that was silently the operator's panel login address, unvalidated —
// so registering the panel as e.g. admin@box.test made the CA refuse the
// contact and EVERY certificate fail, with no reason in the UI and none in
// journalctl either. This card makes the address visible, says plainly whether
// it works, and lets an admin set a usable one without changing their login.

interface AcmeContactResp {
  contact_email: string | null;
  login_email: string;
  login_email_usable: boolean;
  effective_contact: string | null;
  contact_problem: string | null;
}

export function AcmeContactSettings({ setMessage }: { setMessage: (m: { text: string; type: string }) => void }) {
  const [s, setS] = useState<AcmeContactResp | null>(null);
  const [draft, setDraft] = useState("");
  const [saving, setSaving] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);

  const load = () => {
    api.get<AcmeContactResp>("/ssl/contact-email")
      .then((r) => { setS(r); setDraft(r.contact_email ?? ""); setLoadError(null); })
      .catch((e) => setLoadError((e as Error).message || "failed to load"));
  };

  useEffect(load, []);

  const save = async (email: string | null) => {
    setSaving(true);
    try {
      await api.post("/ssl/contact-email", { email });
      load();
      setMessage({
        text: email ? `ACME contact address set to ${email}` : "ACME contact address cleared",
        type: "success",
      });
    } catch (e) {
      setMessage({ text: `Failed: ${(e as Error).message || "unknown"}`, type: "error" });
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
      <div className="px-5 py-3 border-b border-dark-600">
        <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">ACME Contact</h3>
        <p className="text-xs text-dark-200 mt-0.5">
          The address DockPanel registers with Let's Encrypt. Certificates cannot be issued without one the CA accepts.
        </p>
      </div>
      <div className="p-5 space-y-3">
        {loadError && (
          <div role="alert" className="text-sm text-danger-400">Couldn't load the ACME contact ({loadError}).</div>
        )}
        {!s && !loadError && (
          <div className="space-y-3">
            <div className="h-16 bg-dark-700/60 rounded animate-pulse" />
            <div className="h-14 bg-dark-700/60 rounded animate-pulse" />
          </div>
        )}
        {s && (
          <>
            {s.contact_problem ? (
              <div role="alert" className="border border-danger-500/30 bg-danger-500/10 rounded p-4">
                <div className="text-sm font-medium text-danger-400 mb-1">SSL cannot be issued right now</div>
                <p className="text-xs text-danger-400/90">{s.contact_problem}</p>
              </div>
            ) : (
              <div className="border border-dark-600 bg-dark-900/50 rounded p-4">
                <div className="text-sm font-medium text-dark-50 mb-1">Certificates are requested as</div>
                <p className="text-xs font-mono text-rust-400">{s.effective_contact}</p>
                <p className="text-[10px] text-dark-300 mt-2">
                  {s.contact_email
                    ? "From the panel-wide contact address below."
                    : <>Your login address (<span className="font-mono">{s.login_email}</span>). Set an override below to use a different one.</>}
                </p>
              </div>
            )}

            {!s.login_email_usable && (
              <p className="text-xs text-warn-400">
                Your login address <span className="font-mono">{s.login_email}</span> can't be used as a Let's Encrypt
                contact, so the panel-wide address below is required.
              </p>
            )}

            <div className="border border-dark-600 bg-dark-900/50 rounded p-4">
              <label htmlFor="acme-contact" className="block text-sm font-medium text-dark-50 mb-2">
                Panel-wide contact address
              </label>
              <div className="flex items-center gap-2">
                <input
                  id="acme-contact"
                  type="email"
                  value={draft}
                  onChange={(e) => setDraft(e.target.value)}
                  placeholder={s.login_email_usable ? s.login_email : "you@yourdomain.com"}
                  className="flex-1 bg-dark-900 border border-dark-500 text-dark-50 rounded px-3 py-1.5 text-sm disabled:opacity-50"
                  disabled={saving}
                />
                <button
                  type="button"
                  onClick={() => save(draft.trim() || null)}
                  disabled={saving || draft.trim() === (s.contact_email ?? "")}
                  className="px-3 py-1.5 bg-rust-500 text-white rounded text-sm font-medium hover:bg-rust-600 disabled:opacity-50"
                >
                  {saving ? "Saving..." : "Save"}
                </button>
                {s.contact_email && (
                  <button
                    type="button"
                    onClick={() => { setDraft(""); save(null); }}
                    disabled={saving}
                    className="px-3 py-1.5 bg-dark-700 text-dark-100 rounded text-sm font-medium hover:bg-dark-600 disabled:opacity-50"
                  >
                    Clear
                  </button>
                )}
              </div>
              <p className="text-[10px] text-dark-300 mt-2">
                Leave empty to use each user's own login address. Reserved domains
                (<span className="font-mono">.test</span>, <span className="font-mono">.local</span>,
                {" "}<span className="font-mono">.internal</span>, …) are rejected — Let's Encrypt refuses them.
              </p>
            </div>
          </>
        )}
      </div>
    </div>
  );
}

// ── ACME profile selection ────────────────────────────────────────────
//
// Lets the admin pick the default Let's Encrypt profile new certs use.
// Maps to RFC 8555 + RFC 9773 "profiles" extension. LE currently exposes:
//   classic     — 90-day certs, default
//   tlsserver   — 90-day today; flips to 45-day on 2026-05-13 (opt-in)
//   shortlived  — ~6-day certs, for the highest-automation subscribers
//
// When the CA doesn't advertise profiles, the card hides itself.

interface ProfileMeta { name: string; description: string }
interface AcmeProfilesResp { profiles: ProfileMeta[]; default: string | null }

export function AcmeSettings({ setMessage }: { setMessage: (m: { text: string; type: string }) => void }) {
  const [s, setS] = useState<AcmeProfilesResp | null>(null);
  const [saving, setSaving] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);

  useEffect(() => {
    api.get<AcmeProfilesResp>("/ssl/profiles")
      .then((r) => { setS(r); setLoadError(null); })
      .catch((e) => setLoadError((e as Error).message || "failed to load"));
  }, []);

  const setProfile = async (profile: string | null) => {
    setSaving(true);
    try {
      await api.post("/ssl/default-profile", { profile });
      setS((prev) => prev ? { ...prev, default: profile } : prev);
      setMessage({ text: profile ? `Default ACME profile: ${profile}` : "Default ACME profile cleared", type: "success" });
    } catch (e) {
      setMessage({ text: `Failed: ${(e as Error).message || "unknown"}`, type: "error" });
    } finally {
      setSaving(false);
    }
  };

  if (loadError) {
    return (
      <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
        <div className="px-5 py-3 border-b border-dark-600">
          <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">ACME Profile</h3>
        </div>
        <div className="p-5 text-sm text-dark-300">
          Couldn't reach the ACME directory ({loadError}). The CA's profile list is only available once an admin has an ACME account — this loads after your first SSL issuance.
        </div>
      </div>
    );
  }

  if (!s) {
    return (
      <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
        <div className="px-5 py-3 border-b border-dark-600">
          <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">ACME Profile</h3>
        </div>
        <div className="p-5 space-y-3">
          <div className="h-12 bg-dark-700/60 rounded animate-pulse" />
          <div className="h-12 bg-dark-700/60 rounded animate-pulse" />
        </div>
      </div>
    );
  }

  if (s.profiles.length === 0) {
    return (
      <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
        <div className="px-5 py-3 border-b border-dark-600">
          <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">ACME Profile</h3>
        </div>
        <div className="p-5 text-sm text-dark-300">
          The configured CA doesn't advertise the ACME profiles extension — DockPanel will request its default profile.
        </div>
      </div>
    );
  }

  return (
    <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
      <div className="px-5 py-3 border-b border-dark-600">
        <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">ACME Profile</h3>
        <p className="text-xs text-dark-200 mt-0.5">
          Default profile for new Let's Encrypt certificates. Renewal uses the CA's ARI (RFC 9773) hints, falling back to a profile-aware threshold.
        </p>
      </div>
      <div className="p-5 space-y-3">
        <div className="border border-dark-600 bg-dark-900/50 rounded p-4">
          <div className="text-sm font-medium text-dark-50 mb-2">Default for new certificates</div>
          <div className="flex items-center gap-2">
            <select
              value={s.default ?? ""}
              onChange={(e) => setProfile(e.target.value || null)}
              disabled={saving}
              className="flex-1 bg-dark-900 border border-dark-500 text-dark-50 rounded px-3 py-1.5 text-sm disabled:opacity-50"
            >
              <option value="">CA default</option>
              {s.profiles.map((p) => (
                <option key={p.name} value={p.name}>{p.name}</option>
              ))}
            </select>
          </div>
          <p className="text-[10px] text-dark-300 mt-2">
            "CA default" lets Let's Encrypt pick — today that's <span className="font-mono">classic</span> (90-day).
            Existing certs keep their current profile until renewal.
          </p>
        </div>
        <div className="border border-dark-600 bg-dark-900/50 rounded p-4">
          <div className="text-sm font-medium text-dark-50 mb-2">Available profiles</div>
          <div className="space-y-2">
            {s.profiles.map((p) => (
              <div key={p.name} className="flex items-start gap-2 text-xs">
                <span className="font-mono text-rust-400 min-w-20 shrink-0">{p.name}</span>
                <span className="text-dark-200">{p.description}</span>
              </div>
            ))}
          </div>
        </div>
      </div>
    </div>
  );
}

interface ReencryptSubject {
  subject: string;
  examined: number;
  rewritten: number;
  already_current: number;
  unreadable: number;
  raced: number;
}

interface ReencryptResult {
  examined: number;
  rewritten: number;
  unreadable: number;
  raced: number;
  subjects: ReencryptSubject[];
  covered_modules: string[];
}

/// The operator half of SECRETS_ENCRYPTION_KEY.
///
/// Shipping the endpoint without this card would have reproduced the exact
/// shape this session spent its verification budget criticising elsewhere in
/// the panel: a complete, authz-scoped backend reachable only by hand-crafted
/// HTTP, with nothing in the UI able to run it.
export function CredentialEncryptionCard({ setMessage }: { setMessage: (m: { text: string; type: string }) => void }) {
  const [running, setRunning] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const [result, setResult] = useState<ReencryptResult | null>(null);

  const run = async () => {
    setConfirming(false);
    setRunning(true);
    try {
      const r = await api.post<ReencryptResult>("/settings/credentials/reencrypt", {});
      setResult(r);
      if (r.unreadable > 0) {
        setMessage({
          text: `${r.rewritten} re-encrypted, but ${r.unreadable} value(s) could not be read and were left untouched`,
          type: "error",
        });
      } else if (r.raced > 0) {
        setMessage({
          text: `${r.rewritten} re-encrypted, but ${r.raced} value(s) changed while this ran and were safely skipped — run it again to pick them up`,
          type: "error",
        });
      } else if (r.rewritten === 0) {
        setMessage({ text: "Everything is already under the current key — nothing to do", type: "success" });
      } else {
        setMessage({ text: `${r.rewritten} credential(s) re-encrypted under the current key`, type: "success" });
      }
    } catch (e) {
      setMessage({ text: e instanceof Error ? e.message : "Re-encryption failed", type: "error" });
    } finally {
      setRunning(false);
    }
  };

  return (
    <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden mt-4">
      <div className="px-5 py-3 border-b border-dark-600">
        <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">Credential Encryption</h3>
        <p className="text-xs text-dark-200 mt-0.5">Rewrite stored credentials under the current encryption key</p>
      </div>
      <div className="px-5 py-4 space-y-3">
        <p className="text-xs text-dark-300">
          Stored credentials and Secrets Manager values are encrypted with a key derived from{" "}
          <code className="text-dark-100">JWT_SECRET</code>, or from{" "}
          <code className="text-dark-100">SECRETS_ENCRYPTION_KEY</code> when you set one. After changing
          either, run this once so every value is rewritten under the new key — until you do, the panel
          is reading old values through a fallback and the previous key still has to be derivable.
        </p>
        <p className="text-xs text-dark-400">
          Safe to re-run. A value the panel cannot read is reported and left untouched rather than
          overwritten.
        </p>

        {!confirming ? (
          <button
            type="button"
            onClick={() => setConfirming(true)}
            disabled={running}
            className="px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600 disabled:opacity-50"
          >
            {running ? "Re-encrypting…" : "Re-encrypt credentials"}
          </button>
        ) : (
          <div className="flex items-center gap-2">
            <span className="text-xs text-dark-200">Rewrite every stored credential now?</span>
            <button
              type="button"
              onClick={run}
              className="px-3 py-1.5 bg-rust-500 text-white rounded-lg text-xs font-medium hover:bg-rust-600"
            >
              Yes, re-encrypt
            </button>
            <button
              type="button"
              onClick={() => setConfirming(false)}
              className="px-3 py-1.5 bg-dark-700 text-dark-200 rounded-lg text-xs font-medium hover:bg-dark-600"
            >
              Cancel
            </button>
          </div>
        )}

        {result && (
          <div className="mt-2 border border-dark-600 rounded-lg overflow-hidden">
            <div className="overflow-x-auto">
            <table className="w-full text-xs">
              <thead className="bg-dark-900 text-dark-400">
                <tr>
                  <th className="text-left px-3 py-2 font-medium">Store</th>
                  <th className="text-right px-3 py-2 font-medium">Examined</th>
                  <th className="text-right px-3 py-2 font-medium">Rewritten</th>
                  <th className="text-right px-3 py-2 font-medium">Already current</th>
                  <th className="text-right px-3 py-2 font-medium">Unreadable</th>
                  <th className="text-right px-3 py-2 font-medium">Raced</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-dark-700">
                {result.subjects.map((s) => (
                  <tr key={s.subject}>
                    <td className="px-3 py-2 font-mono text-dark-200">{s.subject}</td>
                    <td className="px-3 py-2 text-right text-dark-300">{s.examined}</td>
                    <td className="px-3 py-2 text-right text-dark-100">{s.rewritten}</td>
                    <td className="px-3 py-2 text-right text-dark-400">{s.already_current}</td>
                    <td className={`px-3 py-2 text-right ${s.unreadable > 0 ? "text-danger-400" : "text-dark-400"}`}>
                      {s.unreadable}
                    </td>
                    <td className={`px-3 py-2 text-right ${s.raced > 0 ? "text-warn-400" : "text-dark-400"}`}>
                      {s.raced}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}

export interface SettingsServicesCardsProps {
  pdnsApiUrl: string;
  setPdnsApiUrl: (v: string) => void;
  pdnsApiKey: string;
  setPdnsApiKey: (v: string) => void;
  showPdnsGuide: boolean;
  setShowPdnsGuide: (v: boolean) => void;
  saving: string | null;
  setSaving: (v: string | null) => void;
  setMessage: (v: { text: string; type: string }) => void;
  onManageKeys: () => void;
}

export function SettingsServicesCards({
  pdnsApiUrl,
  setPdnsApiUrl,
  pdnsApiKey,
  setPdnsApiKey,
  showPdnsGuide,
  setShowPdnsGuide,
  saving,
  setSaving,
  setMessage,
  onManageKeys,
}: SettingsServicesCardsProps) {
  return (
    <>
      <ServiceInstallers
        pdnsApiUrl={pdnsApiUrl}
        setPdnsApiUrl={setPdnsApiUrl}
        pdnsApiKey={pdnsApiKey}
        setPdnsApiKey={setPdnsApiKey}
        showPdnsGuide={showPdnsGuide}
        setShowPdnsGuide={setShowPdnsGuide}
        saving={saving}
        setSaving={setSaving}
        setMessage={setMessage}
      />
      <ImageScanSettings setMessage={setMessage} />
      <WpVulnScanSettings setMessage={setMessage} />
      <SbomSettings setMessage={setMessage} />
      <PrometheusSettings setMessage={setMessage} />
      <AcmeContactSettings setMessage={setMessage} />
      <AcmeSettings setMessage={setMessage} />
      <AiDiagnosisSettings setMessage={setMessage} />
      <McpServerSettings setMessage={setMessage} onManageKeys={onManageKeys} />
    </>
  );
}

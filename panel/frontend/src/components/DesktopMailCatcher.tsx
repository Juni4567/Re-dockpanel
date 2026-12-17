import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useSearchParams } from "react-router-dom";
import { api, withDesktopToken } from "../api";
import { useVisibilityInterval } from "../hooks/useVisibilityInterval";
import { formatBytes, formatDate, timeAgo } from "../utils/format";
import { MetricInfoTip } from "./FieldHelp";
import ConfirmDialog from "./ConfirmDialog";

interface MailCatcherStatus {
  running: boolean;
  smtp_host: string;
  smtp_port: number | null;
  message_count: number;
  unread_count: number;
}

interface CapturedEmailSummary {
  id: string;
  from: string;
  to: string[];
  subject: string;
  snippet: string;
  has_html: boolean;
  attachment_count: number;
  size_bytes: number;
  read: boolean;
  site_domain?: string | null;
  received_at: string;
}

interface EmailAttachment {
  filename: string;
  content_type: string;
  size_bytes: number;
  downloadable?: boolean;
}

interface MailFolderCount {
  domain: string;
  total: number;
  unread: number;
}

interface CapturedEmailDetail {
  id: string;
  from: string;
  to: string[];
  cc: string[];
  subject: string;
  text_body: string;
  html_body: string;
  raw: string;
  headers: Record<string, string>;
  attachments: EmailAttachment[];
  size_bytes: number;
  read: boolean;
  site_domain?: string | null;
  received_at: string;
}

const AVATAR_TONES = [
  "bg-rust-500/20 text-rust-300 border-rust-500/30",
  "bg-accent-500/20 text-accent-300 border-accent-500/30",
  "bg-emerald-500/20 text-emerald-300 border-emerald-500/30",
  "bg-sky-500/20 text-sky-300 border-sky-500/30",
  "bg-amber-500/20 text-amber-300 border-amber-500/30",
  "bg-violet-500/20 text-violet-300 border-violet-500/30",
];

function senderDisplay(from: string): { label: string; email: string; initials: string; tone: string } {
  const raw = (from || "unknown").trim();
  const angleMatch = raw.match(/^(.*?)\s*<([^>]+)>$/);
  const namePart = angleMatch ? angleMatch[1].replace(/^["']|["']$/g, "").trim() : "";
  const emailPart = angleMatch ? angleMatch[2].trim() : raw;
  const label = namePart || emailPart.split("@")[0] || emailPart;
  const words = label.split(/[\s._-]+/).filter(Boolean);
  const initials =
    words.length >= 2
      ? `${words[0][0]}${words[1][0]}`.toUpperCase()
      : label.slice(0, 2).toUpperCase() || "?";
  let hash = 0;
  for (let i = 0; i < emailPart.length; i++) {
    hash = (hash * 31 + emailPart.charCodeAt(i)) | 0;
  }
  const tone = AVATAR_TONES[Math.abs(hash) % AVATAR_TONES.length];
  return { label, email: emailPart, initials, tone };
}

function inferSiteFolder(msg: CapturedEmailSummary): string {
  if (msg.site_domain && msg.site_domain.trim()) return msg.site_domain.trim().toLowerCase();
  const match = (msg.from || "").match(/@([a-zA-Z0-9.-]+)/);
  return match ? match[1].toLowerCase() : "local";
}

function formatTimestamp(iso: string): string {
  return formatDate(iso, undefined, iso);
}

export function nextUnreadCountAfterOpen(current: number, wasRead: boolean): number {
  return wasRead ? Math.max(0, current) : Math.max(0, current - 1);
}

export default function DesktopMailCatcher() {
  const [searchParams, setSearchParams] = useSearchParams();
  const initialDomain = searchParams.get("domain") || "";

  const [status, setStatus] = useState<MailCatcherStatus | null>(null);
  const [messages, setMessages] = useState<CapturedEmailSummary[]>([]);
  const [folders, setFolders] = useState<MailFolderCount[] | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [selected, setSelected] = useState<CapturedEmailDetail | null>(null);
  const [viewTab, setViewTab] = useState<"html" | "text" | "headers" | "raw">("html");
  const [previewWidth, setPreviewWidth] = useState<"desktop" | "mobile">("desktop");
  const [listFilter, setListFilter] = useState<"all" | "unread" | "attachments">("all");
  const [search, setSearch] = useState("");
  const [domainFilter, setDomainFilter] = useState(initialDomain);
  const [showSmtpInfo, setShowSmtpInfo] = useState(false);
  const [loading, setLoading] = useState(true);
  const [sendingTest, setSendingTest] = useState(false);
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const [confirmClear, setConfirmClear] = useState(false);
  const [feedback, setFeedback] = useState<{ text: string; type: "success" | "error" } | null>(null);
  const abortRef = useRef<AbortController | null>(null);

  useEffect(() => {
    const paramDomain = searchParams.get("domain") || "";
    if (paramDomain !== domainFilter) {
      setDomainFilter(paramDomain);
    }
  }, [searchParams]);

  const loadMessages = useCallback(async () => {
    abortRef.current?.abort();
    const ac = new AbortController();
    abortRef.current = ac;
    try {
      const params = new URLSearchParams();
      if (search.trim()) params.set("q", search.trim());
      if (domainFilter.trim()) params.set("domain", domainFilter.trim());
      const qs = params.toString();
      const res = await api.get<{
        messages: CapturedEmailSummary[];
        status: MailCatcherStatus;
        folders?: MailFolderCount[];
      }>(
        `/desktop/mail/messages${qs ? `?${qs}` : ""}`,
        { signal: ac.signal },
      );
      if (ac.signal.aborted) return;
      setMessages(res.messages || []);
      if (res.status) setStatus(res.status);
      if (Array.isArray(res.folders)) setFolders(res.folders);
    } catch (err: unknown) {
      if (err instanceof DOMException && err.name === "AbortError") return;
      const msg = err instanceof Error ? err.message : "Failed loading local inbox";
      setFeedback({ text: msg, type: "error" });
    } finally {
      if (abortRef.current === ac) setLoading(false);
    }
  }, [search, domainFilter]);

  useEffect(() => {
    void loadMessages();
    return () => abortRef.current?.abort();
  }, [loadMessages]);

  useVisibilityInterval(() => {
    void loadMessages();
  }, 3000);

  const siteFolders = useMemo(() => {
    const map = new Map<string, MailFolderCount>();
    if (folders) {
      for (const f of folders) {
        const domain = f.domain.trim().toLowerCase();
        if (!domain) continue;
        map.set(domain, { domain, total: f.total, unread: f.unread });
      }
    } else {
      for (const m of messages) {
        const domain = inferSiteFolder(m);
        const entry = map.get(domain) || { domain, total: 0, unread: 0 };
        entry.total += 1;
        if (!m.read) entry.unread += 1;
        map.set(domain, entry);
      }
    }
    if (domainFilter.trim() && !map.has(domainFilter.trim().toLowerCase())) {
      const d = domainFilter.trim().toLowerCase();
      map.set(d, { domain: d, total: 0, unread: 0 });
    }
    return Array.from(map.values()).sort((a, b) => b.total - a.total || a.domain.localeCompare(b.domain));
  }, [folders, messages, domainFilter]);

  const visibleMessages = useMemo(() => {
    if (listFilter === "unread") return messages.filter((m) => !m.read);
    if (listFilter === "attachments") return messages.filter((m) => m.attachment_count > 0);
    return messages;
  }, [messages, listFilter]);

  const unreadCount = status?.unread_count ?? messages.filter((m) => !m.read).length;
  const attachmentCount = messages.filter((m) => m.attachment_count > 0).length;
  const smtpPort = status?.smtp_port ?? 1025;
  const smtpHost = status?.smtp_host || "127.0.0.1";

  const copyValue = async (key: string, text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      setCopiedId(key);
      setTimeout(() => setCopiedId((prev) => (prev === key ? null : prev)), 1500);
    } catch {
      setFeedback({ text: "Clipboard unavailable", type: "error" });
    }
  };

  const selectDomainFolder = (domain: string) => {
    setDomainFilter(domain);
    const next = new URLSearchParams(searchParams);
    if (domain) next.set("domain", domain);
    else next.delete("domain");
    setSearchParams(next);
  };

  const openMessage = async (id: string) => {
    setSelectedId(id);
    const target = messages.find((m) => m.id === id);
    const wasRead = target?.read ?? true;
    try {
      const detail = await api.get<CapturedEmailDetail>(`/desktop/mail/messages/${id}`);
      setSelected(detail);
      setViewTab(detail.html_body.trim() ? "html" : "text");
      setMessages((prev) => prev.map((m) => (m.id === id ? { ...m, read: true } : m)));
      setStatus((prev) =>
        prev
          ? {
              ...prev,
              unread_count: nextUnreadCountAfterOpen(prev.unread_count, wasRead),
            }
          : prev,
      );
      if (!wasRead && target) {
        const folderDomain = inferSiteFolder(target);
        setFolders((prev) =>
          prev
            ? prev.map((f) =>
                f.domain.toLowerCase() === folderDomain
                  ? { ...f, unread: Math.max(0, f.unread - 1) }
                  : f,
              )
            : prev,
        );
      }
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : "Failed reading email";
      setFeedback({ text: msg, type: "error" });
    }
  };

  const handleSendTest = async () => {
    setSendingTest(true);
    setFeedback(null);
    try {
      const res = await api.post<{ ok: boolean; smtp_port: number }>("/desktop/mail/test", {
        site_domain: domainFilter.trim() || undefined,
      });
      setFeedback({
        text: `Test email sent & captured on 127.0.0.1:${res.smtp_port}`,
        type: "success",
      });
      await loadMessages();
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : "Failed sending test email";
      setFeedback({ text: msg, type: "error" });
    } finally {
      setSendingTest(false);
    }
  };

  const handleMarkAllRead = async () => {
    try {
      await api.post("/desktop/mail/messages/read-all", {});
      setMessages((prev) => prev.map((m) => ({ ...m, read: true })));
      if (selected) setSelected({ ...selected, read: true });
      setStatus((prev) => (prev ? { ...prev, unread_count: 0 } : prev));
      setFolders((prev) => (prev ? prev.map((f) => ({ ...f, unread: 0 })) : prev));
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : "Failed marking all read";
      setFeedback({ text: msg, type: "error" });
    }
  };

  const handleDeleteMessage = async (id: string) => {
    try {
      await api.delete(`/desktop/mail/messages/${id}`);
      if (selectedId === id) {
        setSelectedId(null);
        setSelected(null);
      }
      await loadMessages();
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : "Failed deleting email";
      setFeedback({ text: msg, type: "error" });
    }
  };

  const handleClearAll = async () => {
    setConfirmClear(false);
    try {
      await api.delete("/desktop/mail/messages");
      setSelectedId(null);
      setSelected(null);
      await loadMessages();
      setFeedback({ text: "Local inbox cleared", type: "success" });
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : "Failed clearing inbox";
      setFeedback({ text: msg, type: "error" });
    }
  };

  const handleDownloadEml = () => {
    if (!selected) return;
    const blob = new Blob([selected.raw || selected.text_body || ""], { type: "message/rfc822" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    const safeSubject = (selected.subject || "email").replace(/[^a-zA-Z0-9_-]+/g, "_").slice(0, 48);
    a.href = url;
    a.download = `${safeSubject || "email"}.eml`;
    a.click();
    URL.revokeObjectURL(url);
  };

  const activeSender = selected ? senderDisplay(selected.from) : null;

  return (
    <div className="animate-fade-up">
      {/* Compact Inbox Header */}
      <div className="page-header">
        <div>
          <div className="flex flex-wrap items-center gap-2.5">
            <h1 className="page-header-title">Local Mail Catcher</h1>
            <MetricInfoTip
              label="Built-in Local SMTP Inbox"
              description="Captures outgoing PHP mail(), WordPress wp_mail(), and Laravel/Node SMTP emails safely on your machine — nothing ever leaves your computer."
              items={[
                `SMTP Host: ${smtpHost}, Port: ${smtpPort} (no auth or TLS required).`,
                "Emails are grouped automatically by site domain in the left sidebar.",
                "Toggle Desktop / Mobile preview inside HTML emails to check responsive layouts.",
              ]}
            />
            <span
              className={`inline-flex items-center gap-1.5 px-2.5 py-0.5 rounded-full text-[11px] font-mono border ${
                status?.running
                  ? "bg-emerald-950/40 text-emerald-300 border-emerald-800/50"
                  : "bg-dark-800 text-dark-400 border-dark-700"
              }`}
            >
              <span className={`w-1.5 h-1.5 rounded-full ${status?.running ? "bg-emerald-400" : "bg-dark-500"}`} />
              {status?.running && status.smtp_port ? `SMTP ${smtpHost}:${smtpPort}` : "SMTP Offline"}
            </span>
            {unreadCount > 0 && (
              <span className="px-2 py-0.5 rounded-full text-[11px] font-medium bg-rust-500/20 text-rust-300 border border-rust-500/30">
                {unreadCount} unread
              </span>
            )}
          </div>
          <p className="page-header-subtitle">
            Local SMTP inbox capturing outgoing emails from your sites without sending externally
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            onClick={handleSendTest}
            disabled={sendingTest}
            className="px-3 py-1.5 bg-rust-500 hover:bg-rust-600 text-white text-xs font-medium rounded-lg transition-colors disabled:opacity-50"
          >
            {sendingTest ? "Sending..." : "Send Test Email"}
          </button>
          <button
            type="button"
            onClick={handleMarkAllRead}
            disabled={unreadCount === 0}
            className="px-2.5 py-1.5 bg-dark-800 hover:bg-dark-700 text-dark-200 text-xs font-medium rounded-lg border border-dark-700 transition-colors disabled:opacity-40"
          >
            Mark All Read
          </button>
          <button
            type="button"
            onClick={() => setConfirmClear(true)}
            disabled={messages.length === 0}
            className="px-2.5 py-1.5 bg-dark-800 hover:bg-red-950/50 text-dark-200 hover:text-red-300 text-xs font-medium rounded-lg border border-dark-700 transition-colors disabled:opacity-40"
          >
            Clear Inbox
          </button>
          <button
            type="button"
            onClick={() => void loadMessages()}
            className="px-2.5 py-1.5 bg-dark-800 hover:bg-dark-700 text-dark-200 text-xs font-medium rounded-lg border border-dark-700 transition-colors"
          >
            Refresh
          </button>
        </div>
      </div>

      <div className="p-4 sm:p-6 max-w-[1600px] mx-auto space-y-4">
      {feedback && (
        <div
          className={`px-3.5 py-2 rounded-lg text-xs border flex items-center justify-between ${
            feedback.type === "success"
              ? "bg-emerald-950/40 border-emerald-800/40 text-emerald-300"
              : "bg-red-950/40 border-red-800/40 text-red-300"
          }`}
        >
          <span>{feedback.text}</span>
          <button type="button" onClick={() => setFeedback(null)} className="text-[11px] opacity-75 hover:opacity-100 ml-3">
            Dismiss
          </button>
        </div>
      )}

      {/* Compact Folder Bar on <xl viewports */}
      <div className="xl:hidden bg-dark-900 border border-dark-600 rounded-lg px-3 py-2 flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2 min-w-0 flex-1">
          <label
            htmlFor="mail-catcher-folder-select"
            className="text-[11px] font-mono uppercase tracking-wider text-dark-400 shrink-0"
          >
            Folder
          </label>
          <select
            id="mail-catcher-folder-select"
            aria-label="Mailbox folder"
            value={domainFilter ? `site:${domainFilter.toLowerCase()}` : listFilter}
            onChange={(e) => {
              const val = e.target.value;
              if (val.startsWith("site:")) {
                selectDomainFolder(val.slice(5));
                setListFilter("all");
              } else {
                selectDomainFolder("");
                setListFilter(val as "all" | "unread" | "attachments");
              }
            }}
            className="px-2.5 py-1 bg-dark-950 border border-dark-700 rounded-lg text-xs text-dark-100 focus:outline-none focus:border-accent-500 min-w-0 max-w-full"
          >
            <option value="all">All Mail ({status?.message_count ?? messages.length})</option>
            <option value="unread">Unread ({unreadCount})</option>
            <option value="attachments">Attachments ({attachmentCount})</option>
            {siteFolders.map((folder) => (
              <option key={folder.domain} value={`site:${folder.domain}`}>
                {folder.domain} ({folder.unread > 0 ? `${folder.unread}/${folder.total}` : folder.total})
              </option>
            ))}
          </select>
        </div>
        <button
          type="button"
          onClick={() => setShowSmtpInfo((prev) => !prev)}
          className="px-2 py-1 bg-dark-800 hover:bg-dark-700 text-dark-200 rounded border border-dark-700 text-[11px] font-medium shrink-0"
        >
          SMTP {smtpHost}:{smtpPort}
        </button>
        {showSmtpInfo && (
          <div className="w-full mt-1 p-2.5 rounded-lg bg-dark-950 border border-dark-800 flex flex-wrap items-center justify-between gap-2 text-[11px] font-mono text-dark-300">
            <span>
              Host: <strong className="text-dark-100">{smtpHost}</strong> · Port:{" "}
              <strong className="text-dark-100">{smtpPort}</strong> · Auth:{" "}
              <strong className="text-dark-100">None</strong>
            </span>
            <button
              type="button"
              onClick={() =>
                copyValue(
                  "smtp-env",
                  `MAIL_MAILER=smtp\nMAIL_HOST=${smtpHost}\nMAIL_PORT=${smtpPort}\nMAIL_ENCRYPTION=null`,
                )
              }
              className="px-2 py-1 bg-dark-800 hover:bg-dark-700 text-dark-200 rounded text-[10px] font-sans font-medium"
            >
              {copiedId === "smtp-env" ? "Copied .env snippet" : "Copy .env snippet"}
            </button>
          </div>
        )}
      </div>

      {/* 3-Pane Email Client */}
      <div className="bg-dark-900 border border-dark-600 rounded-lg overflow-hidden grid grid-cols-1 md:grid-cols-12 xl:grid-cols-12 min-h-[620px]">
        {/* Pane 1: Folders & Site Rail */}
        <aside className="hidden xl:flex xl:col-span-2 bg-dark-950/50 border-r border-dark-800 flex-col justify-between p-3 gap-4">
          <div className="space-y-4">
            <div className="space-y-0.5">
              <div className="px-2 pb-1 text-[10px] font-mono uppercase tracking-widest text-dark-400">
                Mailbox
              </div>
              <button
                type="button"
                onClick={() => {
                  selectDomainFolder("");
                  setListFilter("all");
                }}
                className={`w-full flex items-center justify-between px-2.5 py-1.5 rounded-lg text-xs font-medium transition-colors ${
                  !domainFilter && listFilter === "all"
                    ? "bg-rust-500/15 text-rust-400 border border-rust-500/25"
                    : "text-dark-200 hover:bg-dark-800/70 border border-transparent"
                }`}
              >
                <span>All Mail</span>
                <span className="text-[11px] font-mono text-dark-400">{status?.message_count ?? messages.length}</span>
              </button>
              <button
                type="button"
                onClick={() => setListFilter("unread")}
                className={`w-full flex items-center justify-between px-2.5 py-1.5 rounded-lg text-xs font-medium transition-colors ${
                  listFilter === "unread"
                    ? "bg-rust-500/15 text-rust-400 border border-rust-500/25"
                    : "text-dark-200 hover:bg-dark-800/70 border border-transparent"
                }`}
              >
                <span>Unread</span>
                {unreadCount > 0 && (
                  <span className="px-1.5 py-0.2 rounded-full bg-rust-500 text-white text-[10px] font-mono">
                    {unreadCount}
                  </span>
                )}
              </button>
              <button
                type="button"
                onClick={() => setListFilter("attachments")}
                className={`w-full flex items-center justify-between px-2.5 py-1.5 rounded-lg text-xs font-medium transition-colors ${
                  listFilter === "attachments"
                    ? "bg-rust-500/15 text-rust-400 border border-rust-500/25"
                    : "text-dark-200 hover:bg-dark-800/70 border border-transparent"
                }`}
              >
                <span>Attachments</span>
                <span className="text-[11px] font-mono text-dark-400">{attachmentCount}</span>
              </button>
            </div>

            <div className="space-y-0.5">
              <div className="px-2 pb-1 text-[10px] font-mono uppercase tracking-widest text-dark-400">
                Sites
              </div>
              {siteFolders.length === 0 ? (
                <p className="px-2.5 py-1 text-[11px] text-dark-400">No sites yet</p>
              ) : (
                siteFolders.map((folder) => {
                  const active = domainFilter.toLowerCase() === folder.domain.toLowerCase();
                  return (
                    <button
                      key={folder.domain}
                      type="button"
                      onClick={() => selectDomainFolder(active ? "" : folder.domain)}
                      className={`w-full flex items-center justify-between gap-1.5 px-2.5 py-1.5 rounded-lg text-xs transition-colors ${
                        active
                          ? "bg-accent-500/15 text-accent-400 border border-accent-500/25"
                          : "text-dark-300 hover:bg-dark-800/70 hover:text-dark-100 border border-transparent"
                      }`}
                    >
                      <span className="truncate font-mono text-[11px]" title={folder.domain}>
                        {folder.domain}
                      </span>
                      <span className="text-[10px] font-mono text-dark-400 shrink-0">
                        {folder.unread > 0 ? `${folder.unread}/${folder.total}` : folder.total}
                      </span>
                    </button>
                  );
                })
              )}
            </div>
          </div>

          {/* Collapsible SMTP Connection Snippet */}
          <div className="border-t border-dark-800 pt-2.5">
            <button
              type="button"
              onClick={() => setShowSmtpInfo((prev) => !prev)}
              className="w-full flex items-center justify-between px-2 py-1 text-[11px] font-medium text-dark-300 hover:text-dark-100"
            >
              <span>SMTP Config</span>
              <span className="font-mono text-[10px]">{showSmtpInfo ? "−" : "+"}</span>
            </button>
            {showSmtpInfo && (
              <div className="mt-1.5 p-2 rounded-lg bg-dark-900 border border-dark-800 space-y-1.5 text-[10px] font-mono text-dark-300">
                <div className="flex justify-between">
                  <span className="text-dark-400">Host</span>
                  <span className="text-dark-100">{smtpHost}</span>
                </div>
                <div className="flex justify-between">
                  <span className="text-dark-400">Port</span>
                  <span className="text-dark-100">{smtpPort}</span>
                </div>
                <div className="flex justify-between">
                  <span className="text-dark-400">Auth</span>
                  <span className="text-dark-100">None</span>
                </div>
                <button
                  type="button"
                  onClick={() => copyValue("smtp-env", `MAIL_MAILER=smtp\nMAIL_HOST=${smtpHost}\nMAIL_PORT=${smtpPort}\nMAIL_ENCRYPTION=null`)}
                  className="w-full mt-1 py-1 bg-dark-800 hover:bg-dark-700 text-dark-200 rounded text-[10px] font-sans font-medium"
                >
                  {copiedId === "smtp-env" ? "Copied .env snippet" : "Copy .env snippet"}
                </button>
              </div>
            )}
          </div>
        </aside>

        {/* Pane 2: Searchable Message List */}
        <section className="md:col-span-5 xl:col-span-4 border-b md:border-b-0 md:border-r border-dark-800 flex flex-col min-w-0">
          <div className="p-3 border-b border-dark-800 space-y-2">
            <input
              type="text"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              placeholder="Search inbox..."
              className="w-full px-3 py-1.5 bg-dark-950 border border-dark-700 rounded-lg text-xs text-dark-100 placeholder-dark-400 focus:outline-none focus:border-accent-500"
            />
            <div className="flex flex-wrap items-center justify-between gap-1.5">
              <div className="flex items-center gap-1">
                {(
                  [
                    { id: "all", label: "All" },
                    { id: "unread", label: "Unread" },
                    { id: "attachments", label: "Files" },
                  ] as const
                ).map((pill) => (
                  <button
                    key={pill.id}
                    type="button"
                    onClick={() => setListFilter(pill.id)}
                    className={`px-2 py-0.5 rounded-full text-[11px] font-medium transition-colors ${
                      listFilter === pill.id
                        ? "bg-dark-700 text-dark-50"
                        : "text-dark-400 hover:text-dark-200 hover:bg-dark-800/60"
                    }`}
                  >
                    {pill.label}
                  </button>
                ))}
              </div>
              {domainFilter && (
                <span className="inline-flex items-center gap-1 px-2 py-0.5 rounded-full bg-accent-500/15 text-accent-300 border border-accent-500/30 text-[10px] font-mono">
                  {domainFilter}
                  <button
                    type="button"
                    aria-label="Clear domain filter"
                    onClick={() => selectDomainFolder("")}
                    className="hover:text-dark-50 ml-0.5"
                  >
                    ×
                  </button>
                </span>
              )}
            </div>
          </div>

          <div className="flex-1 overflow-y-auto divide-y divide-dark-800/70 max-h-[640px]">
            {loading ? (
              <div className="p-8 text-center text-xs text-dark-400">Loading captured emails...</div>
            ) : visibleMessages.length === 0 ? (
              <div className="p-8 text-center space-y-2.5">
                <p className="text-sm text-dark-200 font-medium">
                  {messages.length > 0 ? "No matching emails" : "Your local inbox is empty"}
                </p>
                <p className="text-xs text-dark-400 leading-relaxed">
                  {messages.length > 0 ? (
                    "Try switching the filter back to All or clearing the search box."
                  ) : (
                    <>
                      Outgoing PHP, WordPress, and SMTP mail routes to{" "}
                      <code className="text-dark-200 font-mono">
                        {smtpHost}:{smtpPort}
                      </code>
                      . Click <strong>Send Test Email</strong> to verify capture.
                    </>
                  )}
                </p>
              </div>
            ) : (
              visibleMessages.map((m) => {
                const isActive = m.id === selectedId;
                const sender = senderDisplay(m.from);
                return (
                  <div
                    key={m.id}
                    className={`group relative transition-colors ${
                      isActive
                        ? "bg-dark-800/90 border-l-2 border-l-rust-500"
                        : "hover:bg-dark-800/45 border-l-2 border-l-transparent"
                    }`}
                  >
                    <button
                      type="button"
                      onClick={() => void openMessage(m.id)}
                      className="w-full text-left px-3.5 py-3 flex items-start gap-2.5"
                    >
                      <div
                        className={`w-8 h-8 rounded-full border flex items-center justify-center text-[11px] font-semibold shrink-0 mt-0.5 ${sender.tone}`}
                      >
                        {sender.initials}
                      </div>
                      <div className="min-w-0 flex-1">
                        <div className="flex items-center justify-between gap-2">
                          <div className="flex items-center gap-1.5 min-w-0">
                            {!m.read && <span className="w-1.5 h-1.5 rounded-full bg-rust-400 shrink-0" />}
                            <span
                              className={`text-xs truncate ${
                                m.read ? "text-dark-300 font-normal" : "text-dark-50 font-semibold"
                              }`}
                            >
                              {sender.label}
                            </span>
                          </div>
                          <span className="text-[10px] text-dark-400 shrink-0 group-hover:hidden group-focus-within:hidden">
                            {timeAgo(m.received_at, formatBytes(m.size_bytes))}
                          </span>
                        </div>
                        <div
                          className={`text-xs truncate mt-0.5 ${
                            m.read ? "text-dark-200 font-normal" : "text-dark-50 font-semibold"
                          }`}
                        >
                          {m.subject || "(No subject)"}
                        </div>
                        {m.snippet && (
                          <p className="text-[11px] text-dark-400 truncate mt-0.5">{m.snippet}</p>
                        )}
                        {(m.site_domain || m.attachment_count > 0) && (
                          <div className="flex items-center gap-1.5 mt-1.5">
                            {m.site_domain && (
                              <span className="px-1.5 py-0.2 rounded bg-dark-800 text-accent-300 text-[10px] font-mono truncate max-w-[160px]">
                                {m.site_domain}
                              </span>
                            )}
                            {m.attachment_count > 0 && (
                              <span className="px-1.5 py-0.2 rounded bg-dark-800 text-dark-300 text-[10px]">
                                {m.attachment_count} file{m.attachment_count !== 1 ? "s" : ""}
                              </span>
                            )}
                          </div>
                        )}
                      </div>
                    </button>
                    <button
                      type="button"
                      aria-label={`Delete ${m.subject || "email"}`}
                      onClick={() => void handleDeleteMessage(m.id)}
                      className="inline-flex opacity-0 pointer-events-none group-hover:opacity-100 group-hover:pointer-events-auto group-focus-within:opacity-100 group-focus-within:pointer-events-auto focus-visible:opacity-100 focus-visible:pointer-events-auto items-center justify-center absolute top-2.5 right-2.5 px-1.5 py-0.5 rounded bg-dark-900/90 hover:bg-red-950 text-dark-300 hover:text-red-300 border border-dark-700 text-[10px]"
                    >
                      Delete
                    </button>
                  </div>
                );
              })
            )}
          </div>
        </section>

        {/* Pane 3: Reading Pane */}
        <section aria-label="Email viewer" className="md:col-span-7 xl:col-span-6 flex flex-col min-w-0 bg-dark-900">
          {!selected ? (
            <div className="flex-1 flex flex-col items-center justify-center p-10 text-center text-dark-400 space-y-2">
              <div className="w-11 h-11 rounded-full bg-dark-800 border border-dark-700 flex items-center justify-center text-dark-300 text-lg">
                @
              </div>
              <p className="text-sm text-dark-200 font-medium">Select an email to read</p>
              <p className="text-xs max-w-sm leading-relaxed">
                Inspect responsive HTML previews, plain text, SMTP headers, attachments, and raw MIME source captured locally.
              </p>
            </div>
          ) : (
            <>
              {/* Subject & Action Bar */}
              <div className="px-5 py-4 border-b border-dark-800 space-y-3">
                <div className="flex flex-wrap items-start justify-between gap-3">
                  <h2 className="text-base font-semibold text-dark-50 break-words leading-snug">
                    {selected.subject || "(No subject)"}
                  </h2>
                  <div className="flex items-center gap-1.5 shrink-0">
                    {selected.html_body.trim() && (
                      <button
                        type="button"
                        onClick={() => copyValue("html-body", selected.html_body)}
                        className="px-2 py-1 text-[11px] bg-dark-800 hover:bg-dark-700 text-dark-200 rounded border border-dark-700"
                      >
                        {copiedId === "html-body" ? "Copied HTML" : "Copy HTML"}
                      </button>
                    )}
                    <button
                      type="button"
                      onClick={handleDownloadEml}
                      className="px-2 py-1 text-[11px] bg-dark-800 hover:bg-dark-700 text-dark-200 rounded border border-dark-700"
                    >
                      .eml
                    </button>
                    <button
                      type="button"
                      onClick={() => void handleDeleteMessage(selected.id)}
                      className="px-2 py-1 text-[11px] bg-dark-800 hover:bg-red-950/60 text-dark-300 hover:text-red-300 rounded border border-dark-700"
                    >
                      Delete
                    </button>
                  </div>
                </div>

                {/* Envelope Metadata */}
                <div className="flex items-start gap-3">
                  {activeSender && (
                    <div
                      className={`w-9 h-9 rounded-full border flex items-center justify-center text-xs font-semibold shrink-0 ${activeSender.tone}`}
                    >
                      {activeSender.initials}
                    </div>
                  )}
                  <div className="min-w-0 flex-1 grid grid-cols-1 sm:grid-cols-2 gap-1 text-xs">
                    <div className="truncate" title={selected.from}>
                      <span className="text-dark-400">From: </span>
                      <span className="font-mono text-dark-100">{selected.from}</span>
                    </div>
                    <div className="sm:text-right text-[11px] text-dark-400">
                      {formatTimestamp(selected.received_at)} · {formatBytes(selected.size_bytes)}
                    </div>
                    <div className="sm:col-span-2 truncate" title={selected.to.join(", ")}>
                      <span className="text-dark-400">To: </span>
                      <span className="font-mono text-dark-200">{selected.to.join(", ")}</span>
                    </div>
                    {selected.cc.length > 0 && (
                      <div className="sm:col-span-2 truncate" title={selected.cc.join(", ")}>
                        <span className="text-dark-400">Cc: </span>
                        <span className="font-mono text-dark-200">{selected.cc.join(", ")}</span>
                      </div>
                    )}
                  </div>
                </div>

                {selected.attachments.length > 0 && (
                  <div className="flex flex-wrap gap-1.5 pt-1">
                    {selected.attachments.map((att, idx) =>
                      att.downloadable ? (
                        <a
                          key={idx}
                          href={withDesktopToken(
                            `/api/desktop/mail/messages/${encodeURIComponent(selected.id)}/attachments/${idx}`,
                          )}
                          download={att.filename}
                          className="inline-flex items-center gap-1.5 px-2.5 py-0.5 bg-dark-800 hover:bg-dark-700 border border-dark-600 hover:border-rust-500/40 rounded text-[11px] font-mono text-dark-100 transition-colors"
                          title={`Download ${att.filename} (${formatBytes(att.size_bytes)})`}
                        >
                          <span>{att.filename}</span>
                          <span className="text-dark-400">· {formatBytes(att.size_bytes)}</span>
                        </a>
                      ) : (
                        <span
                          key={idx}
                          title="Attachment exceeds 1 MB inline storage cap"
                          className="inline-flex items-center gap-1.5 px-2 py-0.5 bg-dark-900/60 border border-dark-800 rounded text-[11px] font-mono text-dark-400 cursor-not-allowed"
                        >
                          <span>{att.filename}</span>
                          <span>· {formatBytes(att.size_bytes)}</span>
                        </span>
                      ),
                    )}
                  </div>
                )}
              </div>

              {/* View Mode Tabs + Responsive Viewport Switcher */}
              <div className="px-5 py-2 border-b border-dark-800 flex flex-wrap items-center justify-between gap-2 bg-dark-950/40">
                <div className="flex items-center gap-1">
                  {(
                    [
                      { id: "html", label: "HTML Preview", disabled: !selected.html_body.trim() },
                      { id: "text", label: "Plain Text", disabled: !selected.text_body.trim() },
                      { id: "headers", label: "Headers", disabled: false },
                      { id: "raw", label: "Raw", disabled: false },
                    ] as const
                  ).map((t) => (
                    <button
                      key={t.id}
                      type="button"
                      disabled={t.disabled}
                      onClick={() => setViewTab(t.id)}
                      className={`px-2.5 py-1 rounded text-xs font-medium transition-colors disabled:opacity-35 ${
                        viewTab === t.id
                          ? "bg-accent-600 text-white"
                          : "text-dark-300 hover:text-dark-100 hover:bg-dark-800"
                      }`}
                    >
                      {t.label}
                    </button>
                  ))}
                </div>
                {viewTab === "html" && selected.html_body.trim() && (
                  <div className="inline-flex items-center rounded border border-dark-700 bg-dark-900 p-0.5 text-[11px]">
                    <button
                      type="button"
                      onClick={() => setPreviewWidth("desktop")}
                      className={`px-2 py-0.5 rounded transition-colors ${
                        previewWidth === "desktop" ? "bg-dark-700 text-dark-50" : "text-dark-400 hover:text-dark-200"
                      }`}
                    >
                      Desktop
                    </button>
                    <button
                      type="button"
                      onClick={() => setPreviewWidth("mobile")}
                      className={`px-2 py-0.5 rounded transition-colors ${
                        previewWidth === "mobile" ? "bg-dark-700 text-dark-50" : "text-dark-400 hover:text-dark-200"
                      }`}
                    >
                      Mobile
                    </button>
                  </div>
                )}
              </div>

              {/* Message Body */}
              <div className="flex-1 overflow-auto p-4 bg-dark-950/30">
                {viewTab === "html" && selected.html_body.trim() && (
                  <div
                    className={`transition-all duration-200 ${
                      previewWidth === "mobile" ? "max-w-[390px] mx-auto shadow-2xl" : "w-full"
                    }`}
                  >
                    <iframe
                      title="Captured Email HTML Preview"
                      sandbox=""
                      srcDoc={selected.html_body}
                      className="w-full h-[460px] rounded-lg bg-white border border-dark-700"
                    />
                  </div>
                )}
                {viewTab === "text" && (
                  <pre className="text-xs font-mono text-dark-100 whitespace-pre-wrap break-words leading-relaxed bg-dark-900 border border-dark-800 rounded-lg p-4">
                    {selected.text_body || "(No plain text part)"}
                  </pre>
                )}
                {viewTab === "headers" && (
                  <div className="space-y-1.5 text-xs font-mono bg-dark-900 border border-dark-800 rounded-lg p-4">
                    {Object.entries(selected.headers).map(([k, v]) => (
                      <div key={k} className="grid grid-cols-12 gap-2 border-b border-dark-800/60 pb-1 last:border-b-0">
                        <span className="col-span-4 text-accent-300 break-all">{k}</span>
                        <span className="col-span-8 text-dark-100 break-all">{v}</span>
                      </div>
                    ))}
                  </div>
                )}
                {viewTab === "raw" && (
                  <pre className="text-xs font-mono text-dark-200 whitespace-pre-wrap break-all leading-relaxed bg-dark-900 border border-dark-800 rounded-lg p-4">
                    {selected.raw}
                  </pre>
                )}
              </div>
            </>
          )}
        </section>
      </div>
      </div>

      {confirmClear && (
        <ConfirmDialog
          title="Clear Local Inbox?"
          label="This permanently deletes all captured local emails."
          confirmLabel="Clear Inbox"
          tone="danger"
          onConfirm={handleClearAll}
          onCancel={() => setConfirmClear(false)}
        />
      )}
    </div>
  );
}

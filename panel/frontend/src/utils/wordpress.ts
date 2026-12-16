export interface NormalizedWpItem {
  slug: string;
  name: string;
  title: string;
  version: string;
  status: "active" | "inactive";
  update: string;
  update_available: boolean;
  latest_version?: string;
  update_version?: string;
  auto_update?: string;
  author?: string;
  description?: string;
  vulnerable?: boolean;
}

export interface NormalizedSecurityCheck {
  name: string;
  label: string;
  description?: string;
  status: string;
  auto_fixable: boolean;
  severity?: string;
}

export interface NormalizedSearchReplaceOutcome {
  ok: boolean;
  dry_run: boolean;
  matches?: number;
  replacements?: number;
  output: string;
  message: string;
  error?: string;
}

/**
 * Normalizes a plugin or theme object across Cloud WP-CLI JSON and Desktop JSON shapes.
 * Cloud WP-CLI emits `{ name: slug, title, update: "available" | "none", update_version }`,
 * whereas Desktop emits `{ name: slug, slug, title, update, update_available, latest_version }`.
 */
export function normalizeWpItem(raw: Record<string, unknown>): NormalizedWpItem {
  const rawSlug = typeof raw.slug === "string" && raw.slug.trim() ? raw.slug.trim() : "";
  const rawName = typeof raw.name === "string" && raw.name.trim() ? raw.name.trim() : "";
  const rawTitle = typeof raw.title === "string" && raw.title.trim() ? raw.title.trim() : "";
  const slug = rawSlug || rawName || rawTitle;
  const title = rawTitle || rawName || rawSlug;
  const version = typeof raw.version === "string" ? raw.version : "";
  const rawStatus = typeof raw.status === "string" ? raw.status.toLowerCase() : "inactive";
  const status: "active" | "inactive" =
    rawStatus === "active" || rawStatus === "active-network" || rawStatus === "must-use"
      ? "active"
      : "inactive";

  const latestVersion =
    (typeof raw.latest_version === "string" && raw.latest_version.trim()) ||
    (typeof raw.update_version === "string" && raw.update_version.trim()) ||
    undefined;
  const rawUpdate = typeof raw.update === "string" ? raw.update.toLowerCase() : "";
  const updateAvailable =
    Boolean(raw.update_available) ||
    rawUpdate === "available" ||
    Boolean(latestVersion && latestVersion !== version);

  return {
    slug,
    name: slug,
    title,
    version,
    status,
    update: updateAvailable ? "available" : "none",
    update_available: updateAvailable,
    latest_version: latestVersion,
    update_version: latestVersion,
    auto_update: typeof raw.auto_update === "string" ? raw.auto_update : undefined,
    author: typeof raw.author === "string" ? raw.author : undefined,
    description: typeof raw.description === "string" ? raw.description : undefined,
    vulnerable: typeof raw.vulnerable === "boolean" ? raw.vulnerable : undefined,
  };
}

export function normalizeWpItems(rawList: unknown): NormalizedWpItem[] {
  if (!Array.isArray(rawList)) return [];
  return rawList
    .filter((item): item is Record<string, unknown> => Boolean(item && typeof item === "object"))
    .map(normalizeWpItem);
}

/**
 * Normalizes security-check responses across Cloud (bare array `SecurityCheck[]`)
 * and Desktop (`{ score, checks: SecurityCheck[] }`).
 */
export function normalizeSecurityChecks(raw: unknown): NormalizedSecurityCheck[] {
  const arr = Array.isArray(raw)
    ? raw
    : raw && typeof raw === "object" && Array.isArray((raw as { checks?: unknown }).checks)
      ? (raw as { checks: unknown[] }).checks
      : [];
  return arr
    .filter((item): item is Record<string, unknown> => Boolean(item && typeof item === "object"))
    .map((c) => ({
      name: String(c.name ?? ""),
      label: String(c.label ?? c.name ?? ""),
      description: typeof c.description === "string" ? c.description : undefined,
      status: String(c.status ?? "warning"),
      auto_fixable: Boolean(c.auto_fixable),
      severity: typeof c.severity === "string" ? c.severity : undefined,
    }));
}

/**
 * Normalizes search-replace responses across Cloud WP-CLI (`{ ok, dry_run, output, stderr, message }`)
 * and Desktop Direct-DB (`{ ok, dry_run, matches, replacements, output, message }`).
 */
export function formatSearchReplaceOutcome(
  raw: Record<string, unknown> | null | undefined,
  requestedDryRun: boolean
): NormalizedSearchReplaceOutcome {
  if (!raw || typeof raw !== "object") {
    return {
      ok: false,
      dry_run: requestedDryRun,
      output: "",
      message: "Empty response from search & replace",
      error: "Empty response from search & replace",
    };
  }
  const ok = raw.ok !== false;
  const dryRun = typeof raw.dry_run === "boolean" ? raw.dry_run : requestedDryRun;
  const matches = typeof raw.matches === "number" ? raw.matches : undefined;
  const replacements = typeof raw.replacements === "number" ? raw.replacements : undefined;
  const output = typeof raw.output === "string" ? raw.output.trim() : "";
  const stderr = typeof raw.stderr === "string" ? raw.stderr.trim() : "";
  const rawMessage = typeof raw.message === "string" ? raw.message.trim() : "";

  if (!ok) {
    const errText = stderr || rawMessage || output || "Search & replace failed";
    return {
      ok: false,
      dry_run: dryRun,
      matches,
      replacements,
      output,
      message: errText,
      error: errText,
    };
  }

  let message = rawMessage;
  if (!message) {
    if (dryRun && typeof matches === "number") {
      message = `Dry run complete — ${matches} match(es) found`;
    } else if (!dryRun && typeof replacements === "number") {
      message = `Search & replace complete — ${replacements} replacement(s) made`;
    } else {
      message = dryRun ? "Dry run completed" : "Search & replace completed";
    }
  }

  return {
    ok: true,
    dry_run: dryRun,
    matches,
    replacements,
    output,
    message,
  };
}

/**
 * Builds the clickable external URL for a WordPress site in both Cloud and Desktop modes.
 */
export function buildWpSiteUrl(
  domain: string,
  opts: {
    desktop: boolean;
    sslEnabled?: boolean;
    activePort?: number;
    sslPort?: number | null;
  }
): string {
  if (opts.desktop) {
    const useHttps = Boolean(opts.sslPort && opts.sslEnabled !== false);
    const port = useHttps ? (opts.sslPort as number) : opts.activePort || 80;
    const protocol = useHttps ? "https" : "http";
    const portSuffix = port !== 80 && port !== 443 ? `:${port}` : "";
    return `${protocol}://${domain}${portSuffix}`;
  }
  return `${opts.sslEnabled === false ? "http" : "https"}://${domain}`;
}

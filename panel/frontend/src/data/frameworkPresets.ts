export type FrameworkPresetId = "wordpress" | "laravel" | "codeigniter" | "node";

export interface FrameworkPresetProfile {
  id: FrameworkPresetId;
  label: string;
  tagline: string;
  runtime: "php" | "node";
  phpPreset?: "wordpress" | "laravel" | "codeigniter";
  documentRootSubdir: string;
  maxUploadMb: number;
  phpMemoryMb?: number;
  phpMaxWorkers?: number;
  phpExecutionTimeSec?: number;
  defaultAppCommand?: string;
  rewriteSummary: string;
  securitySummary: string;
  versions?: { value: string; label: string }[];
}

export const FRAMEWORK_PRESETS: Record<FrameworkPresetId, FrameworkPresetProfile> = {
  wordpress: {
    id: "wordpress",
    label: "WordPress",
    tagline: "CMS & WooCommerce ready",
    runtime: "php",
    phpPreset: "wordpress",
    documentRootSubdir: "public",
    maxUploadMb: 128,
    phpMemoryMb: 256,
    phpMaxWorkers: 8,
    phpExecutionTimeSec: 120,
    rewriteSummary: "try_files $uri $uri/ /index.php?$args",
    securitySummary: "Blocks xmlrpc.php, wp-config.php & PHP execution in uploads/",
  },
  laravel: {
    id: "laravel",
    label: "Laravel",
    tagline: "Modern PHP MVC (public/ root)",
    runtime: "php",
    phpPreset: "laravel",
    documentRootSubdir: "public",
    maxUploadMb: 64,
    phpMemoryMb: 256,
    phpMaxWorkers: 8,
    phpExecutionTimeSec: 60,
    rewriteSummary: "try_files $uri $uri/ /index.php?$query_string",
    securitySummary: "Serves public/, blocks .env & PHP execution in storage/",
    versions: [
      { value: "", label: "Latest (12.x)" },
      { value: "^12.0", label: "Laravel 12.x (PHP 8.2+)" },
      { value: "^11.0", label: "Laravel 11.x (PHP 8.2+)" },
      { value: "^10.0", label: "Laravel 10.x (PHP 8.1+)" },
    ],
  },
  codeigniter: {
    id: "codeigniter",
    label: "CodeIgniter",
    tagline: "Lightweight PHP MVC (public/ root)",
    runtime: "php",
    phpPreset: "codeigniter",
    documentRootSubdir: "public",
    maxUploadMb: 64,
    phpMemoryMb: 128,
    phpMaxWorkers: 6,
    phpExecutionTimeSec: 60,
    rewriteSummary: "try_files $uri $uri/ /index.php?$query_string",
    securitySummary: "Serves public/, blocks writable/ & dotfiles",
    versions: [
      { value: "", label: "Latest (4.x)" },
      { value: "^4.6", label: "CodeIgniter 4.6" },
      { value: "^4.5", label: "CodeIgniter 4.5" },
    ],
  },
  node: {
    id: "node",
    label: "Node.js",
    tagline: "Managed process + reverse proxy",
    runtime: "node",
    documentRootSubdir: "",
    maxUploadMb: 64,
    defaultAppCommand: "npm start",
    rewriteSummary: "HTTP/1.1 reverse proxy with WebSocket Upgrade & $PORT",
    securitySummary: "X-Forwarded-* headers, proxy_buffering off & body size limit",
  },
};

export function resolveFrameworkPreset(
  runtime: string,
  phpPreset?: string | null,
): FrameworkPresetProfile | null {
  if (runtime === "node") return FRAMEWORK_PRESETS.node;
  if (runtime === "php" && phpPreset) {
    if (phpPreset === "wordpress") return FRAMEWORK_PRESETS.wordpress;
    if (phpPreset === "laravel") return FRAMEWORK_PRESETS.laravel;
    if (phpPreset === "codeigniter") return FRAMEWORK_PRESETS.codeigniter;
  }
  return null;
}

import { createContext, useContext, useEffect, useState, type ReactNode } from "react";
import { THEME_CHANGE_EVENT } from "./LayoutStateContext";

export interface Branding {
  panelName: string;
  logoUrl: string;
  accentColor: string;
  hideBranding: boolean;
  oauthProviders: string[];
}

export interface AccentPreset {
  id: string;
  name: string;
  swatch: string;
  dark: { 400: string; 500: string; 600: string };
  light: { 400: string; 500: string; 600: string };
}

export const BRAND_ACCENT_PRESETS: readonly AccentPreset[] = [
  {
    id: "#22c55e",
    name: "Emerald",
    swatch: "#16a34a",
    dark: { 400: "#4ade80", 500: "#15803d", 600: "#166534" },
    light: { 400: "#166534", 500: "#15803d", 600: "#166534" },
  },
  {
    id: "#3b82f6",
    name: "Blue",
    swatch: "#2563eb",
    dark: { 400: "#60a5fa", 500: "#2563eb", 600: "#1d4ed8" },
    light: { 400: "#1d4ed8", 500: "#2563eb", 600: "#1d4ed8" },
  },
  {
    id: "#8b5cf6",
    name: "Violet",
    swatch: "#7c3aed",
    dark: { 400: "#a78bfa", 500: "#7c3aed", 600: "#6d28d9" },
    light: { 400: "#6d28d9", 500: "#7c3aed", 600: "#6d28d9" },
  },
  {
    id: "#ec4899",
    name: "Rose",
    swatch: "#db2777",
    dark: { 400: "#f472b6", 500: "#be185d", 600: "#9d174d" },
    light: { 400: "#be185d", 500: "#be185d", 600: "#9d174d" },
  },
  {
    id: "#f59e0b",
    name: "Amber",
    swatch: "#d97706",
    dark: { 400: "#fbbf24", 500: "#b45309", 600: "#92400e" },
    light: { 400: "#92400e", 500: "#b45309", 600: "#92400e" },
  },
  {
    id: "#ef4444",
    name: "Crimson",
    swatch: "#dc2626",
    dark: { 400: "#f87171", 500: "#dc2626", 600: "#b91c1c" },
    light: { 400: "#b91c1c", 500: "#dc2626", 600: "#b91c1c" },
  },
];

export const BRANDING_CHANGE_EVENT = "dp-branding-change";

export function applyBrandAccent(accentColor?: string | null): void {
  if (typeof document === "undefined") return;
  const root = document.documentElement;
  const normalized = (accentColor || "").trim().toLowerCase();
  if (!normalized) {
    root.removeAttribute("data-accent");
    root.style.removeProperty("--brand-accent");
    root.style.removeProperty("--color-rust-400");
    root.style.removeProperty("--color-rust-500");
    root.style.removeProperty("--color-rust-600");
    return;
  }

  const preset = BRAND_ACCENT_PRESETS.find(
    (p) => p.id.toLowerCase() === normalized || p.swatch.toLowerCase() === normalized
  );
  root.setAttribute("data-accent", preset ? preset.name.toLowerCase() : normalized);
  root.style.setProperty("--brand-accent", preset ? preset.swatch : normalized);
  if (preset) {
    const scheme = root.getAttribute("data-color-scheme") === "light" ? "light" : "dark";
    const triple = preset[scheme];
    root.style.setProperty("--color-rust-400", triple[400]);
    root.style.setProperty("--color-rust-500", triple[500]);
    root.style.setProperty("--color-rust-600", triple[600]);
  } else {
    root.style.removeProperty("--color-rust-400");
    root.style.removeProperty("--color-rust-500");
    root.style.removeProperty("--color-rust-600");
  }
}

const defaultBranding: Branding = {
  panelName: "DockPanel",
  logoUrl: "",
  accentColor: "",
  hideBranding: false,
  oauthProviders: [],
};

const BrandingContext = createContext<Branding>(defaultBranding);

export function BrandingProvider({ children }: { children: ReactNode }) {
  const [branding, setBranding] = useState<Branding>(defaultBranding);

  useEffect(() => {
    const loadBranding = () => {
      fetch("/api/branding")
        .then((r) => r.json())
        .then((data) => {
          setBranding({
            panelName: data.panel_name || "DockPanel",
            logoUrl: data.logo_url || "",
            accentColor: data.accent_color || "",
            hideBranding: data.hide_branding || false,
            oauthProviders: data.oauth_providers || [],
          });
        })
        .catch(() => {});
    };
    loadBranding();
    window.addEventListener(BRANDING_CHANGE_EVENT, loadBranding);
    return () => window.removeEventListener(BRANDING_CHANGE_EVENT, loadBranding);
  }, []);

  // Apply accent color as CSS custom properties and re-sync on light/dark theme change
  useEffect(() => {
    applyBrandAccent(branding.accentColor);
    const onThemeChange = () => applyBrandAccent(branding.accentColor);
    window.addEventListener(THEME_CHANGE_EVENT, onThemeChange);
    return () => window.removeEventListener(THEME_CHANGE_EVENT, onThemeChange);
  }, [branding.accentColor]);

  return (
    <BrandingContext.Provider value={branding}>
      {children}
    </BrandingContext.Provider>
  );
}

export function useBranding() {
  return useContext(BrandingContext);
}

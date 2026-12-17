import { useState } from "react";

interface SiteFaviconProps {
  domain: string;
  className?: string;
  size?: number;
}

export function isLocalOrNonPublicHost(host: string): boolean {
  const bare = host.split(":")[0].trim().toLowerCase();
  if (!bare || !bare.includes(".")) return true;
  if (
    bare === "localhost" ||
    bare.endsWith(".local") ||
    bare.endsWith(".test") ||
    bare.endsWith(".localhost") ||
    bare.endsWith(".internal") ||
    bare.endsWith(".lan") ||
    bare.endsWith(".home.arpa") ||
    bare.endsWith(".example") ||
    bare.endsWith(".invalid")
  ) {
    return true;
  }
  // Skip IPv4 / IPv6 literals
  if (/^(\d{1,3}\.){3}\d{1,3}$/.test(bare) || bare.includes(":")) return true;
  return false;
}

export default function SiteFavicon({
  domain,
  className = "w-4 h-4 rounded-sm flex-shrink-0",
  size = 32,
}: SiteFaviconProps) {
  const cleanDomain = domain.trim().toLowerCase().replace(/^(https?:\/\/)?(www\.)?/, "").split("/")[0];
  const localHost = isLocalOrNonPublicHost(cleanDomain);
  const [stage, setStage] = useState<"unavatar" | "direct" | "google" | "monogram">(
    localHost ? "monogram" : "unavatar"
  );
  const initial = cleanDomain.charAt(0).toUpperCase() || "W";

  // Stage 1: Unavatar (aggregates high-res touch-icons, web manifests, and favicons)
  const unavatarUrl = `https://unavatar.io/${cleanDomain}?fallback=false`;
  // Stage 2: Direct site /favicon.ico
  const directUrl = `https://${cleanDomain}/favicon.ico`;
  // Stage 3: Google Favicon service
  const googleUrl = `https://www.google.com/s2/favicons?domain=${cleanDomain}&sz=${size}`;

  const colors = [
    "linear-gradient(to bottom right, #2563eb, #4338ca)",
    "linear-gradient(to bottom right, #047857, #0f766e)",
    "linear-gradient(to bottom right, #b45309, #9a3412)",
    "linear-gradient(to bottom right, #9333ea, #be185d)",
    "linear-gradient(to bottom right, #e11d48, #b91c1c)",
    "linear-gradient(to bottom right, #0e7490, #1d4ed8)",
  ];
  const colorIndex = (cleanDomain.charCodeAt(0) + cleanDomain.length) % colors.length;
  const bgGradient = colors[colorIndex];

  if (localHost || stage === "monogram") {
    return (
      <div
        className={`text-white font-mono text-[9px] font-bold flex items-center justify-center select-none uppercase shadow-xs ${className}`}
        style={{ backgroundImage: bgGradient }}
        title={domain}
      >
        {initial}
      </div>
    );
  }

  let currentUrl = unavatarUrl;
  if (stage === "direct") currentUrl = directUrl;
  else if (stage === "google") currentUrl = googleUrl;

  const handleNextStage = () => {
    if (stage === "unavatar") setStage("direct");
    else if (stage === "direct") setStage("google");
    else setStage("monogram");
  };

  return (
    <img
      src={currentUrl}
      alt=""
      loading="lazy"
      onError={handleNextStage}
      className={`object-contain ${className}`}
    />
  );
}

import { useBranding } from "../context/BrandingContext";

interface AuthBrandHeaderProps {
  title?: string;
  subtitle?: string;
}

export default function AuthBrandHeader({ title, subtitle }: AuthBrandHeaderProps) {
  const branding = useBranding();
  const brandTitle =
    title ??
    (branding.panelName && branding.panelName !== "DockPanel"
      ? branding.panelName
      : "Re-DockPanel");

  return (
    <div className="text-center mb-8">
      {branding.logoUrl ? (
        <img
          src={branding.logoUrl}
          alt={brandTitle}
          className="h-14 mx-auto mb-4 object-contain"
        />
      ) : (
        <div className="inline-flex items-center justify-center w-14 h-14 bg-rust-500 rounded-xl mb-4">
          <svg
            className="w-8 h-8 text-white"
            viewBox="0 0 32 32"
            fill="currentColor"
            aria-hidden="true"
          >
            <rect x="4" y="4" width="10" height="10" rx="2" opacity="0.9" />
            <rect x="18" y="4" width="10" height="10" rx="2" opacity="0.7" />
            <rect x="4" y="18" width="10" height="10" rx="2" opacity="0.7" />
            <rect x="18" y="18" width="10" height="10" rx="2" opacity="0.5" />
          </svg>
        </div>
      )}
      {!branding.hideBranding && (
        <h1 className="text-base font-bold text-rust-400 uppercase font-mono tracking-widest">
          {brandTitle}
        </h1>
      )}
      {subtitle && <p className="text-dark-200 text-sm mt-1">{subtitle}</p>}
    </div>
  );
}

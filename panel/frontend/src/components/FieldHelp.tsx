import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Link } from "react-router-dom";
import { FIELD_GUIDANCE, type FieldGuidanceId } from "../content/guidance.generated";

// The passive tier of the guidance layer.
//
// `Prerequisite.tsx` renders the two loud tiers — the amber callout and the red
// gate — from PrereqResults the backend computes. This renders the quiet one:
// the line under a field, and the longer explanation behind its (i).
//
// The three are one content system, not three (brief §3.9). Every string here
// comes from `content/guidance.generated.ts`, which is emitted from the same
// Rust registry the callouts are rendered from, so a field's calm explanation
// and the loud version of the same concern cannot describe different products.
// That file is generated — edit `services/prerequisites/copy.rs` instead, and a
// backend test will fail until it is regenerated.

/**
 * The line under a form field, plus an (i) when there is more worth saying.
 *
 * `id` is checked against the generated registry at compile time: a typo, or a
 * field whose entry was removed, is a type error rather than a silently blank
 * hint.
 */
export function FieldHelp({ id, className = "" }: { id: FieldGuidanceId; className?: string }) {
  const guidance = FIELD_GUIDANCE[id];

  // A tooltip-only entry: the standing line for this field is computed from the
  // form's own state, so the component renders it and this renders nothing.
  // Reach for `<InfoTip>` directly in that case.
  if (!guidance.help) return null;

  return (
    <p className={`text-xs text-dark-400 mt-1.5 ${className}`}>
      {guidance.help}
      {guidance.more && <InfoTip id={id} />}
    </p>
  );
}

/**
 * The (i) itself, for the cases where a field's label needs it but its helper
 * line is rendered by something else.
 *
 * Click, not hover. Hover tooltips are unreachable on a touch screen and
 * unreadable to anyone who needs more than a second with the text — and this
 * content exists precisely for the person who is not sure.
 */
export function InfoTip({ id, className = "" }: { id: FieldGuidanceId; className?: string }) {
  const guidance = FIELD_GUIDANCE[id];
  const { open, setOpen, pos, wrapRef, btnRef, panelRef } = usePortalledPopover<HTMLSpanElement>(288, 160);
  const panelId = useId();

  if (!guidance.more) return null;

  return (
    <span ref={wrapRef} className={`relative inline-block align-middle ml-1.5 ${className}`}>
      <button
        ref={btnRef}
        type="button"
        aria-label={`More about ${guidance.label}`}
        aria-expanded={open}
        aria-controls={open ? panelId : undefined}
        onClick={(e) => {
          e.stopPropagation();
          setOpen((v) => !v);
        }}
        // `normal-case` because several call sites sit inside uppercase
        // headings, where the glyph would otherwise render as a bare "I".
        className="w-4 h-4 rounded-full border border-dark-500 text-dark-300 text-[10px] leading-none font-medium normal-case hover:border-dark-400 hover:text-dark-100 transition-colors"
      >
        i
      </button>
      {open &&
        typeof document !== "undefined" &&
        createPortal(
          <span
            ref={panelRef}
            id={panelId}
            role="note"
            onClick={(e) => e.stopPropagation()}
            style={{
              position: "fixed",
              top: pos?.top ?? 0,
              left: pos?.left ?? 0,
              zIndex: 60,
              visibility: pos ? "visible" : "hidden",
            }}
            className="w-72 max-w-[calc(100vw-24px)] max-h-[calc(100vh-24px)] overflow-y-auto p-3 rounded border border-dark-600 bg-dark-900 shadow-lg text-xs text-dark-100 font-normal normal-case tracking-normal"
          >
            {guidance.more}
          </span>,
          document.body
        )}
    </span>
  );
}

export interface MetricInfoTipProps {
  /** Short accessible label and optional heading inside the popover. */
  label: string;
  /** Primary explanation shown inside the popover. */
  description: string;
  /** Optional bulleted breakdown (e.g. scoring formula or thresholds). */
  items?: string[];
  /** Optional CTA button label inside the popover. */
  ctaLabel?: string;
  /** Route path for CTA link (mutually exclusive with onCtaClick). */
  ctaTo?: string;
  /** Click callback for CTA action (mutually exclusive with ctaTo). */
  onCtaClick?: () => void;
  className?: string;
}

const useIsomorphicLayoutEffect = typeof window !== "undefined" ? useLayoutEffect : useEffect;

/**
 * Shared positioning + dismissal state for portalled `(i)` help popovers.
 * Ignores scroll events on unrelated containers (such as auto-scrolling log viewers)
 * and scrolling inside the popover itself.
 */
function usePortalledPopover<PanelEl extends HTMLElement>(fallbackWidth: number, fallbackHeight: number) {
  const [open, setOpen] = useState(false);
  const [pos, setPos] = useState<{ top: number; left: number; placement: "bottom" | "top" } | null>(null);
  const wrapRef = useRef<HTMLSpanElement>(null);
  const btnRef = useRef<HTMLButtonElement>(null);
  const panelRef = useRef<PanelEl>(null);

  useIsomorphicLayoutEffect(() => {
    if (!open) {
      setPos(null);
      return;
    }
    if (!btnRef.current) return;
    const rect = btnRef.current.getBoundingClientRect();
    const panelWidth = panelRef.current?.offsetWidth || fallbackWidth;
    const panelHeight = panelRef.current?.offsetHeight || fallbackHeight;
    setPos(
      computePopoverPosition(
        rect,
        { width: window.innerWidth, height: window.innerHeight },
        { width: panelWidth, height: panelHeight }
      )
    );
  }, [open, fallbackWidth, fallbackHeight]);

  useEffect(() => {
    if (!open || typeof document === "undefined") return;
    const onDown = (e: MouseEvent) => {
      const target = e.target as Node | null;
      if (target && (wrapRef.current?.contains(target) || panelRef.current?.contains(target))) return;
      setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(false);
    };
    const onScroll = (e: Event) => {
      const target = e.target;
      if (
        target === document ||
        target === window ||
        (typeof Node !== "undefined" &&
          target instanceof Node &&
          !panelRef.current?.contains(target) &&
          btnRef.current !== null &&
          target.contains(btnRef.current))
      ) {
        setOpen(false);
      }
    };
    const onResize = () => setOpen(false);
    document.addEventListener("mousedown", onDown);
    document.addEventListener("keydown", onKey);
    window.addEventListener("scroll", onScroll, true);
    window.addEventListener("resize", onResize);
    return () => {
      document.removeEventListener("mousedown", onDown);
      document.removeEventListener("keydown", onKey);
      window.removeEventListener("scroll", onScroll, true);
      window.removeEventListener("resize", onResize);
    };
  }, [open]);

  return { open, setOpen, pos, wrapRef, btnRef, panelRef };
}

/**
 * Compute viewport-clamped fixed coordinates for a portalled popover,
 * preferring placement below the trigger and flipping above when bottom
 * space is insufficient and more room exists above.
 */
export function computePopoverPosition(
  rect: { top: number; bottom: number; left: number; right: number },
  viewport: { width: number; height: number },
  panelSize: { width: number; height: number }
): { top: number; left: number; placement: "bottom" | "top" } {
  const MARGIN = 12;
  const GAP = 8;
  const overflowsBottom = rect.bottom + panelSize.height + 16 > viewport.height;
  const hasRoomAbove = rect.top > viewport.height - rect.bottom;
  const placement: "bottom" | "top" = overflowsBottom && hasRoomAbove ? "top" : "bottom";

  const top =
    placement === "top"
      ? Math.max(MARGIN, rect.top - panelSize.height - GAP)
      : rect.bottom + GAP;

  const maxLeft = Math.max(MARGIN, viewport.width - panelSize.width - MARGIN);
  const left = Math.max(MARGIN, Math.min(rect.left, maxLeft));

  return { top, left, placement };
}

/**
 * Click-to-open `(i)` explanation popover for KPI cards, health/settings gauges,
 * and system controls where users benefit from transparent formulas and quick CTAs.
 */
export function MetricInfoTip({
  label,
  description,
  items,
  ctaLabel,
  ctaTo,
  onCtaClick,
  className = "",
}: MetricInfoTipProps) {
  const { open, setOpen, pos, wrapRef, btnRef, panelRef } = usePortalledPopover<HTMLDivElement>(304, 180);
  const panelId = useId();

  return (
    <span ref={wrapRef} className={`relative inline-flex items-center align-middle ${className}`}>
      <button
        ref={btnRef}
        type="button"
        aria-label={`Explain ${label}`}
        aria-expanded={open}
        aria-controls={open ? panelId : undefined}
        onClick={(e) => {
          e.stopPropagation();
          setOpen((v) => !v);
        }}
        className="w-4 h-4 rounded-full border border-dark-500/90 text-dark-300 text-[10px] leading-none font-semibold normal-case inline-flex items-center justify-center hover:border-rust-400 hover:text-rust-300 transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-rust-500"
      >
        i
      </button>
      {open &&
        typeof document !== "undefined" &&
        createPortal(
          <div
            ref={panelRef}
            id={panelId}
            role="dialog"
            aria-label={label}
            onClick={(e) => e.stopPropagation()}
            style={{
              position: "fixed",
              top: pos?.top ?? 0,
              left: pos?.left ?? 0,
              zIndex: 60,
              visibility: pos ? "visible" : "hidden",
            }}
            className="w-76 max-w-[calc(100vw-24px)] max-h-[calc(100vh-24px)] overflow-y-auto p-3.5 rounded-lg border border-dark-600 bg-dark-900 shadow-2xl text-left font-normal normal-case tracking-normal space-y-2"
          >
            <div className="flex items-center justify-between gap-2">
              <span className="text-xs font-semibold text-dark-50">{label}</span>
              <button
                type="button"
                onClick={() => setOpen(false)}
                aria-label="Close explanation"
                className="text-dark-400 hover:text-dark-100 text-xs px-1"
              >
                ×
              </button>
            </div>
            <p className="text-xs text-dark-200 leading-relaxed">{description}</p>
            {items && items.length > 0 && (
              <ul className="space-y-1 pt-1 border-t border-dark-700/80">
                {items.map((item, idx) => (
                  <li key={idx} className="text-[11px] text-dark-300 flex items-start gap-1.5 leading-snug">
                    <span className="text-rust-400 mt-0.5 shrink-0">•</span>
                    <span>{item}</span>
                  </li>
                ))}
              </ul>
            )}
            {ctaLabel && ctaTo && (
              <div className="pt-1.5 border-t border-dark-700/80">
                <Link
                  to={ctaTo}
                  onClick={() => setOpen(false)}
                  className="inline-flex items-center gap-1 text-[11px] font-semibold text-rust-400 hover:text-rust-300"
                >
                  {ctaLabel} →
                </Link>
              </div>
            )}
            {ctaLabel && onCtaClick && !ctaTo && (
              <div className="pt-1.5 border-t border-dark-700/80">
                <button
                  type="button"
                  onClick={() => {
                    setOpen(false);
                    onCtaClick();
                  }}
                  className="inline-flex items-center gap-1 px-2.5 py-1 rounded bg-rust-500/15 hover:bg-rust-500/25 border border-rust-500/30 text-[11px] font-semibold text-rust-300 transition-colors"
                >
                  {ctaLabel}
                </button>
              </div>
            )}
          </div>,
          document.body
        )}
    </span>
  );
}

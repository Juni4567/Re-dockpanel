import { useId, useRef, type KeyboardEvent, type ReactNode } from "react";

export interface TabItem<T extends string = string> {
  key: T;
  label: ReactNode;
  badge?: ReactNode;
  disabled?: boolean;
}

export interface TabsProps<T extends string = string> {
  items: ReadonlyArray<TabItem<T>>;
  activeKey: T;
  onChange: (key: T) => void;
  ariaLabel: string;
  variant?: "underline" | "pill" | "segmented";
  idPrefix?: string;
  className?: string;
}

/**
 * Pure keyboard index resolver for WAI-ARIA tablists (ArrowLeft/ArrowRight/Home/End),
 * skipping disabled tabs cleanly. Exported for unit testing.
 */
export function resolveNextTabIndex(
  currentIndex: number,
  key: string,
  items: ReadonlyArray<{ disabled?: boolean }>,
): number | null {
  const len = items.length;
  if (len === 0) return null;

  const findNextEnabled = (start: number, step: 1 | -1): number | null => {
    for (let i = 0; i < len; i++) {
      const idx = (start + step * i + len) % len;
      if (!items[idx]?.disabled) return idx;
    }
    return null;
  };

  if (key === "ArrowRight") return findNextEnabled((currentIndex + 1) % len, 1);
  if (key === "ArrowLeft") return findNextEnabled((currentIndex - 1 + len) % len, -1);
  if (key === "Home") return findNextEnabled(0, 1);
  if (key === "End") return findNextEnabled(len - 1, -1);
  return null;
}

/**
 * Shared WAI-ARIA `<Tabs>` tablist primitive with roving tabindex and Arrow/Home/End keyboard navigation.
 */
export default function Tabs<T extends string = string>({
  items,
  activeKey,
  onChange,
  ariaLabel,
  variant = "underline",
  idPrefix,
  className = "",
}: TabsProps<T>) {
  const autoId = useId();
  const prefix = idPrefix ?? autoId;
  const tabRefs = useRef<Array<HTMLButtonElement | null>>([]);

  const handleKeyDown = (e: KeyboardEvent<HTMLButtonElement>, index: number) => {
    const nextIdx = resolveNextTabIndex(index, e.key, items);
    if (nextIdx === null) return;
    e.preventDefault();
    const target = items[nextIdx];
    if (target) {
      onChange(target.key);
      tabRefs.current[nextIdx]?.focus();
    }
  };

  const containerClasses =
    variant === "pill"
      ? `flex gap-1.5 flex-wrap ${className}`
      : variant === "segmented"
        ? `inline-flex gap-1 bg-dark-700 rounded-lg p-1 max-w-full overflow-x-auto ${className}`
        : `flex gap-6 text-sm font-mono overflow-x-auto pb-px ${className}`;

  return (
    <div role="tablist" aria-label={ariaLabel} className={containerClasses}>
      {items.map((item, idx) => {
        const selected = item.key === activeKey;
        const btnClasses =
          variant === "pill"
            ? `px-4 py-2 rounded-lg text-sm font-medium transition-colors whitespace-nowrap flex items-center gap-1.5 ${
                selected
                  ? "bg-rust-500 text-white"
                  : "bg-dark-700 text-dark-200 hover:bg-dark-600"
              }`
            : variant === "segmented"
              ? `px-4 py-1.5 rounded-md text-sm font-medium transition-colors whitespace-nowrap flex items-center gap-1.5 ${
                  selected
                    ? "bg-dark-800 text-dark-50 shadow-sm"
                    : "text-dark-200 hover:text-dark-100"
                }`
              : `whitespace-nowrap pb-2 transition-colors flex items-center gap-1.5 ${
                  selected
                    ? "border-b-2 border-rust-500 text-dark-50"
                    : "text-dark-300 hover:text-dark-100"
                }`;

        return (
          <button
            key={item.key}
            ref={(el) => {
              tabRefs.current[idx] = el;
            }}
            id={`${prefix}-tab-${item.key}`}
            type="button"
            role="tab"
            aria-selected={selected}
            aria-controls={`${prefix}-panel-${item.key}`}
            tabIndex={selected ? 0 : -1}
            disabled={item.disabled}
            onClick={() => onChange(item.key)}
            onKeyDown={(e) => handleKeyDown(e, idx)}
            className={`${btnClasses} disabled:opacity-40 disabled:cursor-not-allowed`}
          >
            {item.label}
            {item.badge}
          </button>
        );
      })}
    </div>
  );
}

export function TabPanel({
  idPrefix,
  tabKey,
  active,
  className = "",
  children,
}: {
  idPrefix: string;
  tabKey: string;
  active: boolean;
  className?: string;
  children: ReactNode;
}) {
  if (!active) return null;
  return (
    <div
      id={`${idPrefix}-panel-${tabKey}`}
      role="tabpanel"
      aria-labelledby={`${idPrefix}-tab-${tabKey}`}
      tabIndex={0}
      className={className}
    >
      {children}
    </div>
  );
}

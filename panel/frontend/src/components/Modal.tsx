import { useEffect, useId, useRef, type ReactNode, type RefObject } from "react";
import { createPortal } from "react-dom";

export type ModalSize = "sm" | "md" | "lg" | "xl" | "2xl" | "3xl" | "5xl";

const SIZE_CLASSES: Record<ModalSize, string> = {
  sm: "max-w-sm",
  md: "max-w-md",
  lg: "max-w-lg",
  xl: "max-w-xl",
  "2xl": "max-w-2xl",
  "3xl": "max-w-3xl",
  "5xl": "max-w-5xl",
};

const FOCUSABLE_SELECTOR = [
  'a[href]:not([tabindex="-1"])',
  'button:not([disabled]):not([tabindex="-1"])',
  'input:not([disabled]):not([type="hidden"]):not([tabindex="-1"])',
  'select:not([disabled]):not([tabindex="-1"])',
  'textarea:not([disabled]):not([tabindex="-1"])',
  '[tabindex]:not([tabindex="-1"])',
].join(", ");

const modalStack: string[] = [];
let savedBodyOverflow: string | null = null;

export interface ModalProps {
  isOpen: boolean;
  onClose: () => void;
  title?: ReactNode;
  subtitle?: ReactNode;
  titleId?: string;
  ariaLabel?: string;
  role?: "dialog" | "alertdialog";
  size?: ModalSize;
  preventClose?: boolean;
  closeOnBackdrop?: boolean;
  closeOnEscape?: boolean;
  showCloseButton?: boolean;
  initialFocusRef?: RefObject<HTMLElement | null>;
  footer?: ReactNode;
  className?: string;
  bodyClassName?: string;
  children: ReactNode;
}

/**
 * Shared accessible modal dialog primitive:
 * - Portals into `document.body` (falls back to inline render during SSR/tests)
 * - Enforces `role="dialog"|"alertdialog"`, `aria-modal="true"`, and `aria-labelledby`
 * - Tracks nested modal stacking so Escape/Tab/scroll-lock only apply to the topmost dialog
 * - Traps keyboard Tab / Shift+Tab focus within the dialog and restores prior focus on close
 * - Supports Escape key and backdrop click dismissal (guardable via `preventClose`)
 * - Constrains height to `max-h-[90vh]` with scrollable body for mobile & short viewports
 */
export default function Modal({
  isOpen,
  onClose,
  title,
  subtitle,
  titleId: customTitleId,
  ariaLabel,
  role = "dialog",
  size = "lg",
  preventClose = false,
  closeOnBackdrop = true,
  closeOnEscape = true,
  showCloseButton = true,
  initialFocusRef,
  footer,
  className = "",
  bodyClassName = "",
  children,
}: ModalProps) {
  const generatedId = useId();
  const titleId = customTitleId ?? generatedId;
  const dialogRef = useRef<HTMLDivElement>(null);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  useEffect(() => {
    if (!isOpen || typeof document === "undefined") return;

    const previouslyFocused = document.activeElement as HTMLElement | null;
    if (modalStack.length === 0) {
      savedBodyOverflow = document.body.style.overflow;
      document.body.style.overflow = "hidden";
    }
    modalStack.push(generatedId);

    // Move focus into the dialog (preferred ref first, else first focusable element, else dialog container)
    const focusTimer = setTimeout(() => {
      if (modalStack[modalStack.length - 1] !== generatedId) return;
      if (initialFocusRef?.current) {
        initialFocusRef.current.focus();
      } else if (dialogRef.current) {
        const focusables = dialogRef.current.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR);
        if (focusables.length > 0) {
          focusables[0].focus();
        } else {
          dialogRef.current.focus();
        }
      }
    }, 0);

    const handleKeyDown = (e: KeyboardEvent) => {
      // Only the topmost modal in the stack handles Escape and Tab trapping
      if (modalStack[modalStack.length - 1] !== generatedId) return;

      if (e.key === "Escape" && closeOnEscape && !preventClose) {
        e.stopPropagation();
        onCloseRef.current();
        return;
      }
      if (e.key === "Tab" && dialogRef.current) {
        const focusables = Array.from(
          dialogRef.current.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR),
        ).filter((el) => el.offsetParent !== null || el === document.activeElement);
        if (focusables.length === 0) {
          e.preventDefault();
          return;
        }
        const first = focusables[0];
        const last = focusables[focusables.length - 1];
        if (e.shiftKey) {
          if (document.activeElement === first || !dialogRef.current.contains(document.activeElement)) {
            e.preventDefault();
            last.focus();
          }
        } else if (document.activeElement === last || !dialogRef.current.contains(document.activeElement)) {
          e.preventDefault();
          first.focus();
        }
      }
    };

    document.addEventListener("keydown", handleKeyDown);
    return () => {
      clearTimeout(focusTimer);
      document.removeEventListener("keydown", handleKeyDown);
      const stackIdx = modalStack.lastIndexOf(generatedId);
      if (stackIdx !== -1) modalStack.splice(stackIdx, 1);
      if (modalStack.length === 0 && savedBodyOverflow !== null) {
        document.body.style.overflow = savedBodyOverflow;
        savedBodyOverflow = null;
      }
      if (previouslyFocused && typeof previouslyFocused.focus === "function") {
        previouslyFocused.focus();
      }
    };
  }, [isOpen, closeOnEscape, preventClose, initialFocusRef, generatedId]);

  if (!isOpen) return null;

  const content = (
    <div
      className="fixed inset-0 bg-black/60 backdrop-blur-sm flex items-center justify-center z-50 p-4 dp-modal-overlay animate-fade-in"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget && closeOnBackdrop && !preventClose) {
          onClose();
        }
      }}
    >
      <div
        ref={dialogRef}
        role={role}
        aria-modal="true"
        aria-labelledby={title ? titleId : undefined}
        aria-label={!title ? ariaLabel : undefined}
        tabIndex={-1}
        className={`bg-dark-800 rounded-xl shadow-2xl border border-dark-600 w-full ${SIZE_CLASSES[size]} max-h-[90vh] flex flex-col overflow-hidden dp-modal animate-scale-in focus:outline-none ${className}`}
      >
        {title !== undefined && (
          <div className="px-6 py-4 border-b border-dark-700/80 flex items-start justify-between gap-3 shrink-0">
            <div className="min-w-0">
              <h2 id={titleId} className="text-base font-semibold text-dark-50 tracking-tight">
                {title}
              </h2>
              {subtitle && <p className="text-xs text-dark-300 mt-0.5">{subtitle}</p>}
            </div>
            {showCloseButton && (
              <button
                type="button"
                onClick={() => {
                  if (!preventClose) onClose();
                }}
                disabled={preventClose}
                aria-label="Close modal"
                className="text-dark-400 hover:text-dark-100 p-1.5 rounded-lg hover:bg-dark-700/60 transition-colors disabled:opacity-40 shrink-0"
              >
                <svg className="w-4 h-4" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2} aria-hidden="true">
                  <path strokeLinecap="round" strokeLinejoin="round" d="M6 18L18 6M6 6l12 12" />
                </svg>
              </button>
            )}
          </div>
        )}

        <div className={`overflow-y-auto flex-1 ${bodyClassName || (title !== undefined ? "p-6" : "")}`}>
          {children}
        </div>

        {footer && (
          <div className="px-6 py-3.5 border-t border-dark-700/80 bg-dark-850 flex items-center justify-end gap-2 shrink-0">
            {footer}
          </div>
        )}
      </div>
    </div>
  );

  return typeof document !== "undefined" ? createPortal(content, document.body) : content;
}

import { useCallback, useEffect, useRef, useState } from "react";

export interface UseCopyToClipboardOptions {
  timeoutMs?: number;
  onCopied?: (text: string, key?: string) => void;
  onError?: (err: unknown) => void;
}

/**
 * Copies text to the clipboard and tracks a transient copied indicator (boolean or keyed),
 * cleaning up timers automatically on unmount.
 */
export function useCopyToClipboard(options: UseCopyToClipboardOptions = {}) {
  const { timeoutMs = 2000, onCopied, onError } = options;
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    return () => {
      if (timerRef.current) clearTimeout(timerRef.current);
    };
  }, []);

  const copy = useCallback(
    async (text: string, key = "default"): Promise<boolean> => {
      try {
        if (navigator.clipboard?.writeText) {
          await navigator.clipboard.writeText(text);
        } else {
          const textarea = document.createElement("textarea");
          textarea.value = text;
          textarea.style.position = "fixed";
          textarea.style.opacity = "0";
          document.body.appendChild(textarea);
          textarea.select();
          document.execCommand("copy");
          document.body.removeChild(textarea);
        }
        setCopiedKey(key);
        if (timerRef.current) clearTimeout(timerRef.current);
        timerRef.current = setTimeout(() => setCopiedKey(null), timeoutMs);
        onCopied?.(text, key);
        return true;
      } catch (err) {
        onError?.(err);
        return false;
      }
    },
    [timeoutMs, onCopied, onError],
  );

  return {
    copied: copiedKey !== null,
    copiedKey,
    isCopied: (key = "default") => copiedKey === key,
    copy,
  };
}

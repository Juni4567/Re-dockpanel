import { useCallback, useEffect, useRef, useState } from "react";

export interface UseCopyToClipboardOptions {
  timeoutMs?: number;
  onCopied?: (text: string, key?: string) => void;
  onError?: (err: unknown) => void;
}

/**
 * Writes text to the clipboard using `navigator.clipboard.writeText` when available,
 * falling back to an off-screen textarea and `document.execCommand("copy")` over plain HTTP.
 * Returns `false` if the browser rejects or `execCommand("copy")` returns `false`.
 */
export async function copyTextToClipboard(
  text: string,
  onError?: (err: unknown) => void,
): Promise<boolean> {
  try {
    if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
    if (typeof document === "undefined" || !document.body) {
      throw new Error("Clipboard unavailable");
    }
    const textarea = document.createElement("textarea");
    textarea.value = text;
    textarea.style.position = "fixed";
    textarea.style.opacity = "0";
    document.body.appendChild(textarea);
    try {
      textarea.select();
      const ok = document.execCommand("copy");
      if (!ok) {
        throw new Error("document.execCommand('copy') returned false");
      }
      return true;
    } finally {
      document.body.removeChild(textarea);
    }
  } catch (err) {
    onError?.(err);
    return false;
  }
}

/**
 * Copies text to the clipboard and tracks a transient copied indicator (boolean or keyed),
 * cleaning up timers automatically on unmount.
 */
export function useCopyToClipboard(options: UseCopyToClipboardOptions = {}) {
  const { timeoutMs = 2000, onCopied, onError } = options;
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const clearTimer = useCallback(() => {
    if (timerRef.current) {
      clearTimeout(timerRef.current);
      timerRef.current = null;
    }
  }, []);

  useEffect(() => clearTimer, [clearTimer]);

  const copy = useCallback(
    async (text: string, key = "default"): Promise<boolean> => {
      const ok = await copyTextToClipboard(text, onError);
      clearTimer();
      if (!ok) {
        setCopiedKey(null);
        return false;
      }
      setCopiedKey(key);
      timerRef.current = setTimeout(() => {
        timerRef.current = null;
        setCopiedKey(null);
      }, timeoutMs);
      onCopied?.(text, key);
      return true;
    },
    [timeoutMs, onCopied, onError, clearTimer],
  );

  return {
    copied: copiedKey !== null,
    copiedKey,
    isCopied: (key = "default") => copiedKey === key,
    copy,
  };
}

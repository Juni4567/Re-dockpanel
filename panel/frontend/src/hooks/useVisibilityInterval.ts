import { useEffect, useRef } from "react";

/**
 * Runs `callback` on an interval ONLY while the browser tab is visible
 * (`!document.hidden`). When the tab becomes visible again after being hidden,
 * fires one immediate catch-up tick (if `refreshOnVisible` is true, default).
 *
 * Pass `delayMs = null` to pause/disable the interval.
 */
export function useVisibilityInterval(
  callback: () => void,
  delayMs: number | null,
  options?: { immediate?: boolean; refreshOnVisible?: boolean }
) {
  const savedCallback = useRef(callback);
  savedCallback.current = callback;

  const immediate = options?.immediate ?? false;
  const refreshOnVisible = options?.refreshOnVisible ?? true;

  useEffect(() => {
    if (delayMs === null || delayMs <= 0) return;

    if (immediate && (typeof document === "undefined" || !document.hidden)) {
      savedCallback.current();
    }

    let timer: ReturnType<typeof setInterval> | null = null;

    const start = () => {
      if (timer !== null) return;
      timer = setInterval(() => {
        if (typeof document === "undefined" || !document.hidden) {
          savedCallback.current();
        }
      }, delayMs);
    };

    const stop = () => {
      if (timer !== null) {
        clearInterval(timer);
        timer = null;
      }
    };

    const onVisibilityChange = () => {
      if (typeof document === "undefined") return;
      if (document.hidden) {
        stop();
      } else {
        if (refreshOnVisible) {
          savedCallback.current();
        }
        start();
      }
    };

    if (typeof document === "undefined" || !document.hidden) {
      start();
    }

    if (typeof document !== "undefined") {
      document.addEventListener("visibilitychange", onVisibilityChange);
    }

    return () => {
      stop();
      if (typeof document !== "undefined") {
        document.removeEventListener("visibilitychange", onVisibilityChange);
      }
    };
  }, [delayMs, immediate, refreshOnVisible]);
}

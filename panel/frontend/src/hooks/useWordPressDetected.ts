import { useEffect, useState } from "react";
import { api } from "../api";

export interface WordPressDetectableSite {
  id?: string;
  runtime?: string;
  php_preset?: string | null;
  is_wordpress?: boolean;
}

/**
 * Resolves whether a site is WordPress via `php_preset`, Desktop's
 * `is_wordpress` flag, or probing `GET /sites/:id/wordpress` when unset.
 */
export function useWordPressDetected(
  site: WordPressDetectableSite | null | undefined,
): boolean {
  const siteId = site?.id;
  const runtime = site?.runtime;
  const phpPreset = site?.php_preset;
  const siteWpFlag = site?.is_wordpress;
  const [probed, setProbed] = useState(false);

  useEffect(() => {
    if (!siteId || phpPreset === "wordpress" || siteWpFlag === true || siteWpFlag === false) {
      setProbed(false);
      return;
    }
    if (runtime && runtime !== "php" && runtime !== "static") {
      setProbed(false);
      return;
    }
    let cancelled = false;
    api
      .get<{ installed?: boolean }>(`/sites/${siteId}/wordpress`)
      .then((res) => {
        if (!cancelled) setProbed(Boolean(res?.installed));
      })
      .catch(() => {
        if (!cancelled) setProbed(false);
      });
    return () => {
      cancelled = true;
    };
  }, [siteId, runtime, phpPreset, siteWpFlag]);

  if (!site) return false;
  if (phpPreset === "wordpress" || siteWpFlag === true) return true;
  if (siteWpFlag === false) return false;
  return probed;
}

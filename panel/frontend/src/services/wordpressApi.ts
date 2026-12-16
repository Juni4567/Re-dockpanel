import { api } from "../api";
import {
  normalizeSecurityChecks,
  normalizeWpItems,
  type NormalizedSecurityCheck,
  type NormalizedWpItem,
} from "../utils/wordpress";

export type WpExtensionKind = "plugin" | "theme";

export type WpExtensionAction =
  | "activate"
  | "deactivate"
  | "update"
  | "delete"
  | "install"
  | "rollback"
  | "enable-autoupdate"
  | "disable-autoupdate"
  | "enable-all-autoupdate"
  | "disable-all-autoupdate";

export interface WpInstallPayload {
  title: string;
  admin_user: string;
  admin_pass: string;
  admin_email: string;
  url: string;
  stream?: boolean;
  db_engine?: "sqlite" | "mariadb";
}

/** Shared API client for WordPress endpoints used across WordPress.tsx, WordPressToolkit.tsx, and InstallWordPressModal.tsx. */
export const wordpressApi = {
  async listExtensions(siteId: string, kind: WpExtensionKind): Promise<NormalizedWpItem[]> {
    const endpoint = kind === "plugin" ? "plugins" : "themes";
    const data = await api.get<unknown>(`/sites/${siteId}/wordpress/${endpoint}`);
    return normalizeWpItems(data);
  },

  async runExtensionAction(
    siteId: string,
    kind: WpExtensionKind,
    action: WpExtensionAction,
    name: string,
    extra?: Record<string, unknown>,
  ): Promise<{ message?: string; output?: string }> {
    return api.post<{ message?: string; output?: string }>(
      `/sites/${siteId}/wordpress/${kind}/${action}`,
      { name, ...extra },
    );
  },

  async updateAllExtensions(siteId: string, kind: WpExtensionKind): Promise<unknown> {
    const endpoint = kind === "plugin" ? "plugins" : "themes";
    return api.post(`/sites/${siteId}/wordpress/update/${endpoint}`, {});
  },

  async install(
    siteId: string,
    payload: WpInstallPayload,
  ): Promise<{ install_id?: string; message?: string }> {
    return api.post<{ install_id?: string; message?: string }>(
      `/sites/${siteId}/wordpress/install`,
      payload,
    );
  },

  async getSecurityChecks(siteId: string): Promise<NormalizedSecurityCheck[]> {
    const data = await api.get<unknown>(`/sites/${siteId}/wordpress/security-check`);
    return normalizeSecurityChecks(data);
  },

  async ssoLogin(siteId: string): Promise<{ url?: string; login_url?: string }> {
    return api.post<{ url?: string; login_url?: string }>(
      `/sites/${siteId}/wordpress/sso-login`,
      {},
    );
  },
};

const BASE = "/api";

// Routes the SPA serves to unauthenticated users. A 401 from a background
// API call (e.g. ServerProvider's /servers fetch on mount) must NOT bounce
// the user off these pages — the user got here on purpose, usually with a
// time-limited token in the URL that doesn't survive a full navigation.
//
// ⚠ "/status" belongs to that description and was missing from it until
// v2.87.0. The public status page is the one page whose entire purpose is to
// be readable by someone with no account, during the outage that made them
// look — and ServerProvider mounts OUTSIDE BrowserRouter, so its /servers
// fetch runs on that route too, took a 401 and navigated the visitor to
// /login before the page could render. The page was public and unreachable.
const PUBLIC_PATHS = new Set([
  "/login",
  "/setup",
  "/register",
  "/forgot-password",
  "/reset-password",
  "/verify-email",
  "/status",
]);

// The backend's marker for "you have no usable session". It is minted in
// exactly one place — the AuthUser extractor — and it is the ONLY thing that
// entitles this module to navigate someone to /login.
const CODE_SESSION_INVALID = "session_invalid";

export class ApiError extends Error {
  status: number;
  /// Stable marker the backend sends alongside the status, for the cases where
  /// the status alone cannot say what happened.
  code?: string;
  body?: Record<string, unknown>;
  method?: string;
  endpoint?: string;
  durationMs?: number;
  timestamp?: string;
  constructor(
    status: number,
    message: string,
    code?: string,
    body?: Record<string, unknown>,
    method?: string,
    endpoint?: string,
    durationMs?: number,
    timestamp?: string
  ) {
    super(message);
    this.status = status;
    this.code = code;
    this.body = body;
    this.method = method;
    this.endpoint = endpoint;
    this.durationMs = durationMs;
    this.timestamp = timestamp;
  }
}

export function getDesktopAuthHeaders(): Record<string, string> {
  if (typeof window !== "undefined") {
    const token = (window as unknown as { __DOCKPANEL_TOKEN__?: string }).__DOCKPANEL_TOKEN__;
    if (token) {
      return { Authorization: `Bearer ${token}` };
    }
  }
  return {};
}

/** Appends ?token=... for EventSource/SSE endpoints in Desktop mode. */
export function withDesktopToken(url: string): string {
  if (typeof window !== "undefined") {
    const token = (window as unknown as { __DOCKPANEL_TOKEN__?: string }).__DOCKPANEL_TOKEN__;
    if (token) {
      const sep = url.includes("?") ? "&" : "?";
      return `${url}${sep}token=${encodeURIComponent(token)}`;
    }
  }
  return url;
}

async function request<T = unknown>(
  path: string,
  options?: RequestInit
): Promise<T> {
  const startedAt = typeof performance !== "undefined" ? performance.now() : Date.now();
  const method = (options?.method || "GET").toUpperCase();
  const headers: Record<string, string> = {
    "X-Requested-With": "DockPanel",
    ...getDesktopAuthHeaders(),
  };
  if (options?.body !== undefined) headers["Content-Type"] = "application/json";

  // Multi-server: attach X-Server-Id header if a server is selected
  const serverId = localStorage.getItem("dp-active-server");
  if (serverId) headers["X-Server-Id"] = serverId;

  const res = await fetch(`${BASE}${path}`, {
    ...options,
    credentials: "same-origin",
    headers: { ...headers, ...(options?.headers as Record<string, string>) },
  });

  const durationMs = Math.max(
    1,
    Math.round((typeof performance !== "undefined" ? performance.now() : Date.now()) - startedAt)
  );
  const timestamp = new Date().toISOString();
  const data = await res.json().catch(() => ({}));

  if (res.status === 401) {
    // The body is parsed ABOVE this branch on purpose. Until v2.87.0 the 401
    // case returned first, so every sentence written at a 401 site in this
    // codebase was discarded unread — "Invalid credentials" on the login form,
    // "Current password is incorrect" on the account card, and "Two-factor
    // authentication is no longer set up on this account. Sign in again.",
    // which is the one message an administrator whose 2FA was reset needs. All
    // of them reached the user as the fixed word "Unauthorized".
    //
    // Redirecting is likewise not something a status code can justify. Only the
    // backend knows whether a 401 means "your session is gone" or "the
    // credential you just typed was wrong", and it says so with a marker minted
    // in one place. A 401 from a handler is proof the session was ACCEPTED —
    // the extractor let the request through — so bouncing the user to /login
    // for one answers a question nobody asked, and destroys the explanation on
    // the way out.
    if (
      (data as { code?: string }).code === CODE_SESSION_INVALID &&
      !PUBLIC_PATHS.has(window.location.pathname)
    ) {
      localStorage.removeItem("dockpanel-sync-token");
      localStorage.removeItem("dockpanel-sync-url");
      window.location.href = "/login";
    }
    throw new ApiError(
      401,
      (data as { error?: string }).error || "Unauthorized",
      (data as { code?: string }).code,
      data as Record<string, unknown>,
      method,
      path,
      durationMs,
      timestamp
    );
  }

  if (!res.ok) {
    const d = data as { error?: string; message?: string; detail?: string };
    let message = d.error || d.message || d.detail || `Request failed (${res.status})`;
    // Provide a helpful suffix for 422 (Unprocessable Entity) which is the
    // status the agent returns for caller-fixable errors like corrupt dumps,
    // wrong SQL file format, or restore failures — tell the user it is their
    // file/input, not an internal server error.
    if (res.status === 422 && !d.error && !d.message && !d.detail) {
      message = `The server could not process this request (422). Check the file format and try again.`;
    }
    // Only the backend can tell "the agent never answered" apart from "the
    // agent answered and something failed inside it" — both arrive as 502.
    // Keying this off the bare status is what reported a working agent as
    // offline whenever it refused a request (issues #90, #91, #92), and did
    // the same for a Stripe or Cloudflare failure that never involved it.
    if ((data as { code?: string }).code === "agent_unreachable") {
      message = "Agent offline — the DockPanel agent is not responding.";
    }
    throw new ApiError(
      res.status,
      message,
      (data as { code?: string }).code,
      data as Record<string, unknown>,
      method,
      path,
      durationMs,
      timestamp
    );
  }

  return data as T;
}

function uploadWithProgress<T = unknown>(
  path: string,
  body: unknown,
  onProgress?: (loaded: number, total: number) => void
): Promise<T> {
  return new Promise((resolve, reject) => {
    const startedAt = typeof performance !== "undefined" ? performance.now() : Date.now();
    const xhr = new XMLHttpRequest();
    xhr.open("POST", `${BASE}${path}`, true);
    xhr.setRequestHeader("Content-Type", "application/json");
    xhr.setRequestHeader("X-Requested-With", "DockPanel");
    const desktopHeaders = getDesktopAuthHeaders();
    if (desktopHeaders.Authorization) {
      xhr.setRequestHeader("Authorization", desktopHeaders.Authorization);
    }

    const serverId = localStorage.getItem("dp-active-server");
    if (serverId) xhr.setRequestHeader("X-Server-Id", serverId);

    xhr.withCredentials = true;

    if (onProgress && xhr.upload) {
      xhr.upload.onprogress = (event) => {
        if (event.lengthComputable) {
          onProgress(event.loaded, event.total);
        }
      };
    }

    xhr.onload = () => {
      const durationMs = Math.max(
        1,
        Math.round((typeof performance !== "undefined" ? performance.now() : Date.now()) - startedAt)
      );
      const timestamp = new Date().toISOString();
      let data: any = {};
      try {
        data = JSON.parse(xhr.responseText);
      } catch {}

      if (xhr.status === 401) {
        if (
          data.code === CODE_SESSION_INVALID &&
          !PUBLIC_PATHS.has(window.location.pathname)
        ) {
          window.location.href = "/login";
        }
        reject(
          new ApiError(
            401,
            data.error || "Unauthorized",
            data.code,
            data,
            "POST",
            path,
            durationMs,
            timestamp
          )
        );
        return;
      }

      if (xhr.status >= 200 && xhr.status < 300) {
        resolve(data as T);
      } else {
        let message = data.error || data.message || data.detail || `Request failed (${xhr.status})`;
        if (xhr.status === 422 && !data.error && !data.message && !data.detail) {
          message = `The server could not process this request (422). Check the file format and try again.`;
        }
        if (data.code === "agent_unreachable") {
          message = "Agent offline — the DockPanel agent is not responding.";
        }
        reject(new ApiError(xhr.status, message, data.code, data, "POST", path, durationMs, timestamp));
      }
    };

    xhr.onerror = () => {
      const durationMs = Math.max(
        1,
        Math.round((typeof performance !== "undefined" ? performance.now() : Date.now()) - startedAt)
      );
      reject(new ApiError(0, "Network error during upload", undefined, undefined, "POST", path, durationMs, new Date().toISOString()));
    };

    xhr.ontimeout = () => {
      const durationMs = Math.max(
        1,
        Math.round((typeof performance !== "undefined" ? performance.now() : Date.now()) - startedAt)
      );
      reject(new ApiError(408, "Upload timed out", undefined, undefined, "POST", path, durationMs, new Date().toISOString()));
    };

    xhr.send(JSON.stringify(body));
  });
}

export const api = {
  get: <T = unknown>(path: string, options?: { signal?: AbortSignal }) =>
    request<T>(path, { signal: options?.signal }),
  post: <T = unknown>(path: string, body?: unknown, options?: { signal?: AbortSignal }) =>
    request<T>(path, {
      method: "POST",
      body: body !== undefined ? JSON.stringify(body) : undefined,
      signal: options?.signal,
    }),
  put: <T = unknown>(path: string, body?: unknown, options?: { signal?: AbortSignal }) =>
    request<T>(path, {
      method: "PUT",
      body: body !== undefined ? JSON.stringify(body) : undefined,
      signal: options?.signal,
    }),
  delete: <T = unknown>(path: string, options?: { signal?: AbortSignal }) =>
    request<T>(path, { method: "DELETE", signal: options?.signal }),
  upload: <T = unknown>(
    path: string,
    body: unknown,
    onProgress?: (loaded: number, total: number) => void
  ) => uploadWithProgress<T>(path, body, onProgress),
};

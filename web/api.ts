export interface Page<T> {
  items: T[];
  next_cursor: string | null;
}

export interface Identity {
  user_id: string;
  device: { device_id: string };
}

export class ApiError extends Error {
  constructor(readonly status: number, readonly code: string, message: string, readonly retryAfter: number, readonly reason = "", readonly limit?: number, readonly requestId?: string) {
    super(message);
  }
}

export async function request<T>(path: string, method = "GET", data?: object, key?: string,
    signal?: AbortSignal, onErrorResponse?: (response: Response) => void, ifMatch?: string): Promise<T> {
  const headers = new Headers();
  if (ifMatch) headers.set("If-Match", ifMatch);
  if (data) headers.set("Content-Type", "application/json");
  if (key) headers.set("Idempotency-Key", key);
  const timeout = AbortSignal.timeout(path === "/admin/smtp/test" ? 20000 : 7000);
  const privateRequest = /^\/(?:auth\/|(?:me|admin)\/(?:membership-points|renew-membership)(?:\/|$)|admin\/users\/[^/]+\/(?:points|extend-membership)$|me\/email(?:\/|$)|admin\/(?:smtp|mail-templates|plugins|plugin-packages)(?:\/|$))/.test(path);
  const response = await fetch(`/api/v1${path}`, {
    method,
    credentials: "same-origin",
    ...(privateRequest ? { cache: "no-store", redirect: "error" } : {}),
    headers,
    body: data ? JSON.stringify(data) : undefined,
    signal: signal ? AbortSignal.any([timeout, signal]) : timeout,
  });
  if (!response.ok) {
    onErrorResponse?.(response);
    throw await responseError(response);
  }
  return method.toUpperCase() === "HEAD" || response.status === 204 ? undefined as T : response.json();
}

async function responseError(response: Response): Promise<ApiError> {
  const error = await response.json().catch(() => null);
  return new ApiError(response.status, error?.code ?? "", error?.message ?? `请求失败（${response.status}）`,
    Number(response.headers.get("Retry-After")) || 0, error?.details?.reason ?? "",
    error?.details?.limit, response.headers.get("X-Request-ID") ?? undefined);
}

export function sameIdentity(a: Identity, b: Identity): boolean {
  return a.user_id === b.user_id && a.device.device_id === b.device.device_id;
}

export const identityKey = "audiobook:active-identity";

export function identityScope(identity: Identity): string {
  return `${identity.user_id}:${identity.device.device_id}`;
}

function assertIdentity(identity: Identity): void {
  if (localStorage.getItem(identityKey) !== identityScope(identity)) {
    throw new ApiError(401, "UNAUTHENTICATED", "登录身份已变化", 0);
  }
}

let refreshing: Promise<Identity> | undefined;
export function refreshIdentity(): Promise<Identity> {
  refreshing ??= navigator.locks.request("audiobook-auth-refresh", () => request<Identity>("/auth/refresh", "POST"))
    .then(identity => identity)
    .finally(() => { refreshing = undefined; });
  return refreshing;
}

export function authorized<T>(identity: Identity, path: string, method = "GET", data?: object,
    key?: string, signal?: AbortSignal, onErrorResponse?: (response: Response) => void, ifMatch?: string): Promise<T> {
  return withIdentity(identity, () => request<T>(path, method, data, key, signal, onErrorResponse, ifMatch), signal);
}

export function attachmentReady(identity: Identity, path: string, signal?: AbortSignal): Promise<void> {
  const timeout = AbortSignal.timeout(7000);
  const deadline = signal ? AbortSignal.any([signal, timeout]) : timeout;
  return withIdentity(identity, async () => {
    const response = await fetch(path, {
      method: "HEAD", credentials: "same-origin", cache: "no-store", redirect: "error", signal: deadline,
    });
    if (response.status === 403) {
      throw new ApiError(403, response.headers.get("X-Error-Code") ?? "", "此账号没有该文件的下载权限", 0);
    }
    if (!response.ok) throw await responseError(response);
    if (!/^attachment(?:\s*;|\s*$)/i.test(response.headers.get("Content-Disposition") ?? "")) {
      throw new ApiError(502, "INVALID_DOWNLOAD_FILE", "下载服务未提供附件，请稍后重试", 0);
    }
  }, deadline);
}

async function withIdentity<T>(identity: Identity, operation: () => Promise<T>, signal?: AbortSignal): Promise<T> {
  const check = (result: T): T => {
    try {
      signal?.throwIfAborted();
      assertIdentity(identity);
      return result;
    } catch (error) {
      if (result instanceof Response) void result.body?.cancel().catch(() => undefined);
      throw error;
    }
  };
  signal?.throwIfAborted();
  assertIdentity(identity);
  try {
    return check(await operation());
  } catch (error) {
    if (!(error instanceof ApiError) || error.status !== 401) throw error;
    signal?.throwIfAborted();
    assertIdentity(identity);
    try {
      const refreshed = await refreshIdentity();
      if (!sameIdentity(refreshed, identity)) throw error;
      signal?.throwIfAborted();
      return check(await operation());
    } catch (retryError) {
      if (!signal?.aborted && retryError instanceof ApiError && retryError.status === 401) {
        window.dispatchEvent(new CustomEvent("audiobook-identity-invalid", { detail: identityScope(identity) }));
      }
      throw retryError;
    }
  }
}

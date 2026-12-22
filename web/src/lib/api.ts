import { withLock } from "./browser.ts";
import { anySignal, timeoutSignal, checkAbort } from "./abort.ts";
import type { Identity } from "./types";

export class ApiError extends Error {
  readonly status: number;
  readonly code: string;
  readonly retryAfter: number;
  readonly reason: string;
  readonly limit?: number;
  readonly requestId?: string;

  constructor(
    status: number,
    code: string,
    message: string,
    retryAfter: number,
    reason = "",
    limit?: number,
    requestId?: string,
  ) {
    super(message);
    this.name = "ApiError";
    this.status = status;
    this.code = code;
    this.retryAfter = retryAfter;
    this.reason = reason;
    this.limit = limit;
    this.requestId = requestId;
  }
}

const quotaNames: Record<string, string> = {
  collection_limit: "此服务器的书单数量已达上限",
  devices: "设备数已达上限，请撤销旧设备后重试",
  active_playback: "活跃播放已达上限，请结束其他播放后重试",
  active_downloads: "同时下载已达上限，请等待下载名额释放",
  sync_batch: "同步批次超出上限，请缩小批次后重试",
  export_queue: "导出队列已满，请稍后重试",
  admin_batch: "管理批次超出上限，请缩小本次选择",
  batch_previews: "预览次数已达上限，请等待旧预览到期",
  batch_queue: "批量任务队列已满，请等待任务完成或取消不用的任务",
  scan_queue: "全站扫描队列已满，请稍后重试",
  transcode_queue: "全站转码队列已满，请稍后重试",
  notification_queue: "外发通知队列已满，请等待积压减轻后再试",
  authentication_rate: "认证频率过高，请稍后重试",
};

export function describeError(error: unknown): string {
  if (!(error instanceof ApiError)) {
    if (error instanceof DOMException && error.name === "QuotaExceededError")
      return "浏览器存储空间不足，请释放空间后重试";
    if (error instanceof DOMException && error.name === "TimeoutError") return "请求超时，请检查网络后重试";
    if (error instanceof DOMException && error.name === "AbortError") return "请求已取消";
    if (error instanceof DOMException && error.name === "NotAllowedError")
      return "浏览器未允许此操作，请检查权限";
    if (error instanceof SyntaxError) return "无法读取服务端响应，请稍后重试";
    if (error instanceof Error && !(error instanceof TypeError) && /\p{Script=Han}/u.test(error.message))
      return error.message;
    return "连接失败，请稍后重试";
  }
  if (error.status === 429 && error.limit) {
    const n = error.limit;
    switch (error.reason) {
      case "devices":
        return `此账号最多绑定 ${n} 台设备，请先撤销旧设备`;
      case "active_playback":
        return `此账号最多同时播放 ${n} 路，请先结束其他播放`;
      case "active_downloads":
        return `此账号最多同时下载 ${n} 项，请等待下载名额释放`;
      case "scan_queue":
        return `此账号最多可排队 ${n} 项扫描任务，请稍后再提交`;
      case "transcode_queue":
        return `此账号最多可排队 ${n} 项转码任务，请稍后再提交`;
      case "sync_batch":
        return `一次最多同步 ${n} 条记录，请缩小批次后重试`;
      case "admin_batch":
        return `一次最多处理 ${n} 项，请减少选择后重试`;
    }
  }
  if (quotaNames[error.reason]) return quotaNames[error.reason];
  if (error.status === 429)
    return error.retryAfter ? `操作频繁，请在 ${error.retryAfter} 秒后重试` : "操作频繁，请稍后重试";
  if (
    error.status === 503 &&
    error.code !== "SITE_MAINTENANCE" &&
    !error.code.startsWith("TELEGRAM_") &&
    !error.code.startsWith("GEETEST_")
  )
    return "服务暂不可用，请稍后重试";
  if (error.status === 413) return "提交的内容过大，请减少内容后重试";
  if (error.message && /\p{Script=Han}/u.test(error.message)) return error.message;
  if (error.status === 401) return "登录已失效，请重新登录";
  if (error.status === 403) return "当前账号没有执行此操作的权限";
  if (error.status === 404) return "暂时找不到所需内容";
  return "请求失败，请稍后重试（" + error.status + "）";
}

// The grant must travel in a header, never in the URL or image contents.
export class AvatarUpload {
  readonly jpeg: Blob;
  readonly token: string | null;

  constructor(jpeg: Blob, token: string | null) {
    this.jpeg = jpeg;
    this.token = token;
  }
}

export async function request<T>(
  path: string,
  method = "GET",
  data?: object,
  key?: string,
  signal?: AbortSignal,
  onErrorResponse?: (response: Response) => void,
  ifMatch?: string,
): Promise<T> {
  const headers = new Headers();
  if (ifMatch) headers.set("If-Match", ifMatch);
  if (data instanceof AvatarUpload) {
    if (path !== "/me/avatar" || method !== "PUT") throw new Error("头像上传请求无效");
    if (data.token) headers.set("X-Avatar-Upload", data.token);
    data = data.jpeg;
  }
  if (data && !(data instanceof Blob)) headers.set("Content-Type", "application/json");
  if (key) headers.set("Idempotency-Key", key);
  const timeout = timeoutSignal(
    path === "/admin/smtp/test" ||
      path === "/admin/version/check" ||
      path.startsWith("/admin/telegram") ||
      path === "/admin/plugin-packages/inspect/link" ||
      path === "/auth/registration-code" ||
      path.endsWith("/avatar/search")
      ? 20000
      : 7000,
  );
  // These small, replay-safe writes may begin during pagehide. Preserve their
  // original method, identity, idempotency key and JSON content type.
  const keepalive =
    method === "POST" &&
    (path === "/sync/batches" ||
      path === "/playback/sessions/cancel-creation" ||
      (path.startsWith("/playback/sessions/") && path.endsWith("/close")));
  const response = await fetch(`/api/v1${path}`, {
    method,
    keepalive,
    priority:
      path === "/me/presence" ? "low" : method === "GET" && path.startsWith("/items/") ? "high" : "auto",
    credentials: "same-origin",
    cache: "no-store",
    redirect: "error",
    headers,
    body: data instanceof Blob ? data : data ? JSON.stringify(data) : undefined,
    signal: signal ? anySignal([timeout, signal]) : timeout,
  });
  if (!response.ok) {
    onErrorResponse?.(response);
    throw await responseError(response);
  }
  return method.toUpperCase() === "HEAD" || response.status === 204 ? (undefined as T) : response.json();
}

async function responseError(response: Response): Promise<ApiError> {
  const error = await response.json().catch(() => null);
  return new ApiError(
    response.status,
    error?.code ?? "",
    error?.message ?? `请求失败（${response.status}）`,
    Number(response.headers.get("Retry-After")) || 0,
    error?.details?.reason ?? "",
    error?.details?.limit,
    response.headers.get("X-Request-ID") ?? undefined,
  );
}

export function sameIdentity(a: Identity, b: Identity): boolean {
  return a.user_id === b.user_id && a.device.device_id === b.device.device_id;
}

export const identityKey = "audiobook:active-identity";

export function identityScope(identity: Identity): string {
  return `${identity.user_id}:${identity.device.device_id}`;
}

export function assertIdentity(identity: Identity): void {
  if (localStorage.getItem(identityKey) !== identityScope(identity)) {
    throw new ApiError(401, "UNAUTHENTICATED", "登录身份已变化", 0);
  }
}

let refreshing: Promise<Identity> | undefined;
export function refreshIdentity(): Promise<Identity> {
  refreshing ??= withLock("audiobook-auth-refresh", () => request<Identity>("/auth/refresh", "POST"))
    .then((identity) => identity)
    .finally(() => {
      refreshing = undefined;
    });
  return refreshing;
}

export function authorized<T>(
  identity: Identity,
  path: string,
  method = "GET",
  data?: object,
  key?: string,
  signal?: AbortSignal,
  onErrorResponse?: (response: Response) => void,
  ifMatch?: string,
): Promise<T> {
  return withIdentity(
    identity,
    () => request<T>(path, method, data, key, signal, onErrorResponse, ifMatch),
    signal,
  );
}

export function openAttachment(
  identity: Identity,
  path: string,
  method: "HEAD" | "GET",
  signal: AbortSignal,
): Promise<Response> {
  return withIdentity(
    identity,
    async () => {
      const response = await fetch(path, {
        method,
        credentials: "same-origin",
        cache: "no-store",
        redirect: "error",
        signal,
      });
      if (response.status === 403) {
        void response.body?.cancel().catch(() => undefined);
        throw new ApiError(403, response.headers.get("X-Error-Code") ?? "", "此账号没有该文件的下载权限", 0);
      }
      if (!response.ok) throw await responseError(response);
      if (!/^attachment(?:\s*;|\s*$)/i.test(response.headers.get("Content-Disposition") ?? "")) {
        void response.body?.cancel().catch(() => undefined);
        throw new ApiError(502, "INVALID_DOWNLOAD_FILE", "下载服务未提供附件，请稍后重试", 0);
      }
      return response;
    },
    signal,
  );
}

async function withIdentity<T>(
  identity: Identity,
  operation: () => Promise<T>,
  signal?: AbortSignal,
): Promise<T> {
  const check = (result: T): T => {
    try {
      checkAbort(signal);
      assertIdentity(identity);
      return result;
    } catch (error) {
      if (result instanceof Response) void result.body?.cancel().catch(() => undefined);
      throw error;
    }
  };
  checkAbort(signal);
  assertIdentity(identity);
  try {
    return check(await operation());
  } catch (error) {
    if (!(error instanceof ApiError) || error.status !== 401) throw error;
    checkAbort(signal);
    assertIdentity(identity);
    try {
      const refreshed = await refreshIdentity();
      if (!sameIdentity(refreshed, identity)) throw error;
      checkAbort(signal);
      // Another tab can log out or switch users while the lock is pending.
      assertIdentity(identity);
      return check(await operation());
    } catch (retryError) {
      if (!signal?.aborted && retryError instanceof ApiError && retryError.status === 401) {
        window.dispatchEvent(
          new CustomEvent("audiobook-identity-invalid", { detail: identityScope(identity) }),
        );
      }
      throw retryError;
    }
  }
}

export function isUnauthorized(error: unknown): boolean {
  return error instanceof ApiError && error.status === 401;
}

// Clear stale results when the server denies access or removes the item.
export function shouldDiscardData(error: unknown): boolean {
  return error instanceof ApiError && [401, 403, 404, 410].includes(error.status);
}

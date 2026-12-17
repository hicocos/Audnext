import { checkAbort } from "./abort.ts";
import { ApiError } from "./api.ts";

export function delay(ms: number, signal: AbortSignal): Promise<void> {
  checkAbort(signal);
  return new Promise((resolve, reject) => {
    const abort = () => {
      clearTimeout(timer);
      reject(signal.reason);
    };
    const timer = setTimeout(() => {
      signal.removeEventListener("abort", abort);
      resolve();
    }, ms);
    signal.addEventListener("abort", abort, { once: true });
  });
}

export function isTransientMediaError(error: unknown): boolean {
  return (
    error instanceof TypeError ||
    error instanceof SyntaxError ||
    // Android Chrome may report a timeout while reading the response body
    // as AbortError. The caller's own cancellation is checked separately.
    (error instanceof DOMException && (error.name === "TimeoutError" || error.name === "AbortError")) ||
    (error instanceof ApiError &&
      [408, 502, 503, 504].includes(error.status) &&
      !error.retryAfter &&
      error.code !== "SITE_MAINTENANCE")
  );
}

// Only reads and idempotent playback selections are safe to repeat here.
// In particular the server may have committed a selection before the phone
// loses the response body. Keep its key and let a user action cancel the wait.
export async function retryMediaRequest<T>(request: () => Promise<T>, signal: AbortSignal): Promise<T> {
  checkAbort(signal);
  try {
    return await request();
  } catch (error) {
    checkAbort(signal);
    if (!isTransientMediaError(error)) throw error;
    await delay(300, signal);
    checkAbort(signal);
    return request();
  }
}

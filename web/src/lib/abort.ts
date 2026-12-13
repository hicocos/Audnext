/** WebKit shipped Web Locks and native dialogs before AbortSignal.any.
 * Preserve the first abort reason and detach listeners from the other inputs. */
export function anySignal(signals: AbortSignal[]): AbortSignal {
  if (typeof AbortSignal.any === "function") return AbortSignal.any(signals);
  const controller = new AbortController();
  const abort = (e: Event) => {
    for (const signal of signals) signal.removeEventListener("abort", abort);
    controller.abort((e.target as AbortSignal).reason);
  };
  const stopped = signals.find((signal) => signal.aborted);
  if (stopped) controller.abort(stopped.reason);
  else for (const signal of signals) signal.addEventListener("abort", abort, { once: true });
  return controller.signal;
}

export function timeoutSignal(ms: number) {
  if (typeof AbortSignal.timeout === "function") return AbortSignal.timeout(ms);
  const controller = new AbortController();
  setTimeout(() => controller.abort(new DOMException("操作超时", "TimeoutError")), ms);
  return controller.signal;
}

export function checkAbort(signal?: AbortSignal | null) {
  if (signal?.aborted) throw signal.reason ?? new DOMException("操作已取消", "AbortError");
}

import { useEffect, useEffectEvent } from "react";

/** Skip hidden/offline polls and coalesce rapid tab switches. A scope key
 * starts a fresh interval when the signed-in user changes. */
export function useVisibleRefresh(
  enabled: boolean | string,
  reload: () => void,
  interval = 30_000,
  {
    immediate = false,
    minInterval = 0,
    onFocus = false,
  }: { immediate?: boolean; minInterval?: number; onFocus?: boolean } = {},
) {
  const refresh = useEffectEvent(reload);
  useEffect(() => {
    if (!enabled) return;
    let timer: number | undefined;
    let last = immediate ? -Infinity : performance.now();
    function schedule(force = false) {
      window.clearTimeout(timer);
      if (document.visibilityState !== "visible" || !navigator.onLine) return;
      const now = performance.now();
      if (now - last >= interval || (force && now - last >= minInterval)) {
        last = now;
        refresh();
      }
      timer = window.setTimeout(() => schedule(true), interval - (now - last));
    }
    const visibility = () => schedule(onFocus || performance.now() - last >= Math.min(10_000, interval));
    const reconnect = () => schedule(true);
    schedule();
    document.addEventListener("visibilitychange", visibility);
    if (onFocus) window.addEventListener("focus", reconnect);
    window.addEventListener("online", reconnect);
    window.addEventListener("offline", visibility);
    return () => {
      window.clearTimeout(timer);
      document.removeEventListener("visibilitychange", visibility);
      if (onFocus) window.removeEventListener("focus", reconnect);
      window.removeEventListener("online", reconnect);
      window.removeEventListener("offline", visibility);
    };
  }, [enabled, interval, immediate, minInterval, onFocus]);
}

import { useEffect, useEffectEvent } from "react";

/** Refresh persisted progress once after a pause or stop has been acknowledged.
 * A seek can send several batches, and every audio timeupdate is local. */
export function useListeningRefresh(reload: (savedItem: string) => void, itemId?: string) {
  const refreshLatest = useEffectEvent(reload);
  useEffect(() => {
    let timer: number | undefined;
    function refresh(event: Event) {
      if (itemId && (event as CustomEvent<string>).detail !== itemId) return;
      window.clearTimeout(timer);
      timer = window.setTimeout(() => refreshLatest((event as CustomEvent<string>).detail), 160);
    }
    window.addEventListener("audnext:progress-saved", refresh);
    window.addEventListener("audnext:progress-resolved", refresh);
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener("audnext:progress-saved", refresh);
      window.removeEventListener("audnext:progress-resolved", refresh);
    };
  }, [itemId]);
}

import { useEffect, useEffectEvent } from "react";
import { useApp } from "@/contexts/AppContext";
import { identityScope } from "@/lib/api";
import type { TrackChange } from "@/lib/trackFavorites";

const eventName = "audnext:track-favorite";

export function announceTrackFavorite(scope: string, change: TrackChange) {
  window.dispatchEvent(new CustomEvent(eventName, { detail: { scope, change } }));
}

/** A player can cover an already mounted favorites page. Refresh on return
 * from other devices/tabs, and apply confirmed writes in this tab immediately. */
export function useTrackFavoriteChanges(reload: () => void, apply: (change: TrackChange) => void) {
  const { identity } = useApp();
  const changed = useEffectEvent((event: Event) => {
    const { scope, change } = (event as CustomEvent<{ scope: string; change: TrackChange }>).detail;
    if (identity && scope === identityScope(identity)) apply(change);
  });
  useEffect(() => {
    const receive = (event: Event) => changed(event);
    const refresh = () => {
      if (!document.hidden) reload();
    };
    window.addEventListener(eventName, receive);
    document.addEventListener("visibilitychange", refresh);
    return () => {
      window.removeEventListener(eventName, receive);
      document.removeEventListener("visibilitychange", refresh);
    };
  }, [reload]);
}

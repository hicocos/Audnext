import { useCallback, useRef, useState } from "react";
import { useApp } from "@/contexts/AppContext";
import { anySignal, timeoutSignal } from "@/lib/abort";
import { requestSkipSettings, type SkipSettings } from "@/lib/chapterSkip";
import { useVisibleRefresh } from "./useVisibleRefresh";

/** The signed-in player owns one rule. Its media listeners live longer than
 * React renders. Keep them on the same revision as the visible controls. */
export function useChapterSkips(item: string | undefined) {
  const { accountRequest } = useApp();
  const active = useRef<string>(undefined);
  const current = useRef<SkipSettings>(undefined);
  const [settings, setSettings] = useState<SkipSettings>();
  const initial = useRef<Promise<void>>(undefined);

  const accept = useCallback((next: SkipSettings) => {
    if (next.item_id !== active.current || next.revision <= (current.current?.revision ?? -1)) return;
    current.current = next;
    setSettings(next);
  }, []);

  const refresh = useCallback(
    async (id: string, signal?: AbortSignal) => {
      try {
        const deadline = timeoutSignal(2500);
        const result = await requestSkipSettings(
          accountRequest,
          id,
          signal ? anySignal([signal, deadline]) : deadline,
        );
        if (!signal?.aborted) accept(result);
      } catch {
        // A slow or older server must not block playback. The editor reports
        // request failures separately and never writes an unconfirmed revision.
      }
    },
    [accountRequest, accept],
  );

  const open = useCallback(
    (id: string, signal: AbortSignal) => {
      active.current = id;
      current.current = undefined;
      setSettings(undefined);
      initial.current = refresh(id, signal);
    },
    [refresh],
  );

  useVisibleRefresh(
    item ?? false,
    () => {
      if (item) void refresh(item);
    },
    60_000,
    { onFocus: true, minInterval: 1000 },
  );

  return { current, initial, settings, accept, open };
}

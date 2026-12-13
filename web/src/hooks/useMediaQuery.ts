import { useMemo, useSyncExternalStore } from "react";

export function useMediaQuery(query: string) {
  const source = useMemo(() => {
    const media = window.matchMedia(query);
    return {
      get: () => media.matches,
      subscribe: (notify: () => void) => {
        media.addEventListener("change", notify);
        return () => media.removeEventListener("change", notify);
      },
    };
  }, [query]);
  return useSyncExternalStore(source.subscribe, source.get);
}

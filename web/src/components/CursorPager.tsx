import { Navigate, useLocation, useSearchParams } from "react-router";
import type { Page } from "@/lib/types";
import { Pager } from "./Pager";

/** Cursors are opaque and tied to the entire query. Keep their trail only
 * in this navigation entry, never in the query sent to the server. */
export function CursorPager({ data, busy }: { data?: Page<unknown>; busy: boolean }) {
  const { state } = useLocation();
  const [search, setSearch] = useSearchParams();
  const cursor = search.get("page");
  const next = data?.next_cursor;
  const trail: string[] = cursor && Array.isArray(state?.trail) ? state.trail : [];
  const repeated = !!next && (next === cursor || trail.includes(next));
  function paramsFor(page: string) {
    const params = new URLSearchParams(search);
    if (page) params.set("page", page);
    else params.delete("page");
    return params;
  }
  function go(page: string, previous: string[]) {
    setSearch(paramsFor(page), { state: { trail: previous } });
  }
  // Deleting the last row can remove a page. Recover the last valid
  // cursor from this navigation entry, or restart a shared link.
  if (cursor && !busy && data?.items.length === 0 && data.total_pages != null && !next) {
    const index = Math.max(0, data.total_pages - 1);
    const previous = trail[0] === "" && index < trail.length ? index : 0;
    return (
      <Navigate
        replace
        to={{ search: paramsFor(previous ? trail[previous] : "").toString() }}
        state={{ trail: trail.slice(0, previous) }}
      />
    );
  }
  // An external link has no history. Use the server's position and let
  // the reader return directly to the start instead of guessing a cursor.
  const home = !!cursor && !trail.length;
  return (
    <Pager
      label="结果翻页"
      busy={busy}
      current={data?.current_page ?? (data?.items.length && !home ? trail.length + 1 : undefined)}
      total={data?.total_pages}
      first={trail.length > 1 ? () => go("", []) : undefined}
      previousLabel={home ? "回到首页" : "上一页"}
      previous={cursor ? () => go(trail.at(-1) || "", trail.slice(0, -1)) : undefined}
      next={next ? () => go(next, [...trail, cursor || ""]) : undefined}
      repeated={repeated}
    />
  );
}

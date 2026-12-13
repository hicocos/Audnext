import { useLocation, useSearchParams } from "react-router";
import { ArrowLeft, ArrowRight } from "lucide-react";
import { GlassButton } from "./glass";

/** Cursors are opaque and tied to the entire query. Keep their trail only
 * in this navigation entry, never in the query sent to the server. */
export function CursorPager({ next, busy = false }: { next?: string | null; busy?: boolean }) {
  const { state } = useLocation();
  const [search, setSearch] = useSearchParams();
  const cursor = search.get("page");
  if (!cursor && !next) return null;
  const trail: string[] = cursor && Array.isArray(state?.trail) ? state.trail : [];
  const repeated = !!next && (next === cursor || trail.includes(next));
  function go(page: string, previous: string[]) {
    const params = new URLSearchParams(search);
    if (page) params.set("page", page);
    else params.delete("page");
    setSearch(params, { state: { trail: previous } });
  }
  return (
    <nav aria-label="结果翻页" className="flex flex-wrap items-center justify-center gap-2 sm:gap-4">
      {trail.length > 1 && (
        <GlassButton variant="ghost" size="sm" onClick={() => go("", [])}>
          首页
        </GlassButton>
      )}
      <GlassButton disabled={!cursor || busy} onClick={() => go(trail.at(-1) || "", trail.slice(0, -1))}>
        <ArrowLeft size={15} />
        {cursor && !trail.length ? "回到首页" : "上一页"}
      </GlassButton>
      {(!cursor || trail.length > 0) && (
        <span className="text-sm tabular-nums text-[var(--ink-muted)]">第 {trail.length + 1} 页</span>
      )}
      <GlassButton
        disabled={!next || busy || repeated}
        onClick={() => next && go(next, [...trail, cursor || ""])}
      >
        下一页
        <ArrowRight size={15} />
      </GlassButton>
      {repeated && (
        <span role="alert" className="text-sm text-[var(--danger)]">
          分页未更新，请刷新重试
        </span>
      )}
    </nav>
  );
}

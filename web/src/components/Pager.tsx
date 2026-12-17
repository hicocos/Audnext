import { ChevronLeft, ChevronRight, ChevronsLeft } from "lucide-react";
import "@/styles/pager.css";

interface PagerProps {
  label: string;
  current?: number;
  total?: number;
  busy?: boolean;
  first?: () => void;
  previous?: () => void;
  next?: () => void;
  previousLabel?: string;
  nextLabel?: string;
  repeated?: boolean;
}

export function Pager({
  label,
  current,
  total,
  busy,
  first,
  previous,
  next,
  previousLabel = "上一页",
  nextLabel = "下一页",
  repeated,
}: PagerProps) {
  if (!previous && !next) return null;
  const known = total != null && total > 0;
  const page = current && (!known || current <= total) ? current : undefined;
  const status = [page && `第 ${page} 页`, known && `共 ${total} 页`].filter(Boolean).join("，");
  const Back = previousLabel === "回到首页" ? ChevronsLeft : ChevronLeft;
  return (
    <nav aria-label={label} aria-busy={busy} className="page-nav">
      {first && (
        <button type="button" aria-label="首页" title="首页" disabled={busy} onClick={first} className="page-first">
          <ChevronsLeft size={18} aria-hidden="true" />
        </button>
      )}
      <div className="page-pill">
        <button
          type="button"
          title={previousLabel}
          aria-label={previousLabel}
          disabled={busy || !previous}
          onClick={previous}
        >
          <Back size={21} aria-hidden="true" />
        </button>
        <span className="page-count" role="status" aria-atomic="true">
          <span className="sr-only">{status}</span>
          <span aria-hidden="true">
            {page ? (
              <>
                <span className="page-word">第 </span>
                <strong>{page}</strong>
                {known && (
                  <>
                    <span className="page-slash"> / </span>
                    {total}
                  </>
                )}
              </>
            ) : known ? (
              <>共 {total}</>
            ) : (
              "…"
            )}
            {(page || known) && <span className="page-word"> 页</span>}
          </span>
        </span>
        <button
          type="button"
          title={nextLabel}
          aria-label={nextLabel}
          disabled={busy || !next || repeated}
          onClick={next}
        >
          <ChevronRight size={21} aria-hidden="true" />
        </button>
      </div>
      {repeated && (
        <span role="alert" className="text-sm text-[var(--danger)]">
          分页未更新，请刷新重试
        </span>
      )}
    </nav>
  );
}

interface TrailProps<T> {
  label: string;
  trail: T[];
  setTrail: (trail: T[]) => void;
  next?: T | null;
  busy?: boolean;
  total?: number;
  current?: number;
}

/** Dialogs and embedded lists keep the next-page cursors locally. */
export function TrailPager<T extends string | number>({ trail, setTrail, next, current, ...props }: TrailProps<T>) {
  return (
    <Pager
      {...props}
      current={current ?? trail.length + 1}
      first={trail.length > 1 ? () => setTrail([]) : undefined}
      previous={trail.length ? () => setTrail(trail.slice(0, -1)) : undefined}
      next={next != null ? () => setTrail([...trail, next]) : undefined}
      repeated={next != null && trail.includes(next)}
    />
  );
}

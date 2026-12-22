import { RefreshButton } from "@/components/glass";
import { useEffect, useState } from "react";
import { Link } from "react-router";
import { useAccountData } from "@/hooks/useAccountData";
import type { BookDetail, Page, SyncConflict } from "@/lib/types";
import { GlassButton, GlassCard, BookCover } from "@/components/glass";
import { LoadError } from "@/components/ReaderState";
import { ProgressChoiceForm } from "@/components/book/ProgressChoiceForm";

// The conflict endpoint returns positions and identifiers, not public book titles.
// Load only the record that is being reviewed, even for long queues.
export function PendingProgress() {
  const [trail, setTrail] = useState<string[]>([]);
  const params = new URLSearchParams({ state: "pending", limit: "1" });
  if (trail.length) params.set("cursor", trail.at(-1)!);
  const pending = useAccountData<Page<SyncConflict>>("/sync/conflicts?" + params);
  const row = pending.data?.items[0];
  const book = useAccountData<BookDetail>(row ? "/items/" + row.item_id : null);
  const next = pending.data?.next_cursor;
  const refresh = () => {
    pending.reload();
    book.reload();
  };
  const { reload } = pending;
  useEffect(() => {
    const reset = () => {
      setTrail([]);
      reload();
    };
    window.addEventListener("audnext:progress-resolved", reset);
    return () => window.removeEventListener("audnext:progress-resolved", reset);
  }, [reload]);
  return (
    <GlassCard className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2>多设备续播</h2>
        <RefreshButton
          failed={!!(pending.error || book.error)}
          variant="ghost"
          size="sm"
          onClick={refresh}
          loading={pending.loading || book.loading}
        >
          检查进度
        </RefreshButton>
      </div>
      {pending.error && <LoadError message={pending.error} retry={refresh} />}
      {pending.error && !pending.data ? null : pending.loading && !pending.data ? (
        <p role="status" className="text-sm text-[var(--ink-muted)]">
          正在检查续播位置…
        </p>
      ) : !row ? (
        <p className="text-sm text-[var(--ink-muted)]">
          {trail.length ? "后面没有待处理的进度了" : "暂无需要确认的续播位置。"}
        </p>
      ) : (
        <div className="space-y-4">
          {book.error && <LoadError message={book.error} retry={refresh} />}
          {book.data && (
            <Link
              className="flex items-center gap-3 hover:text-[var(--accent)]"
              to={"/reader/book/" + row.item_id}
            >
              <BookCover size="xs" title={book.data.title} url={book.data.cover?.url} />
              <h3 className="line-clamp-2 font-semibold">{book.data.title}</h3>
            </Link>
          )}
          {book.data && (
            <fieldset disabled={pending.loading || book.loading || !!pending.error || !!book.error}>
              <ProgressChoiceForm
                key={row.conflict_id + ":" + row.current.revision}
                record={row}
                timeline={book.data?.timeline}
                refresh={refresh}
              />
            </fieldset>
          )}
        </div>
      )}
      {(trail.length > 0 || next) && (
        <div className="flex flex-wrap justify-end gap-2">
          {trail.length > 0 && (
            <GlassButton size="sm" onClick={() => setTrail(trail.slice(0, -1))}>
              上一条
            </GlassButton>
          )}
          {next && (
            <GlassButton size="sm" onClick={() => setTrail([...trail, next])}>
              下一条
            </GlassButton>
          )}
        </div>
      )}
    </GlassCard>
  );
}

import { memo, useLayoutEffect, useMemo, useRef, useState } from "react";
import {
  ArrowDownWideNarrow,
  ArrowUpWideNarrow,
  AudioLines,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  LocateFixed,
  Play,
  X,
} from "lucide-react";
import { GlassButton, GlassInput } from "@/components/glass";
import { chapterTitle } from "@/lib/books";
import { chapterIndexAt } from "@/lib/position";
import { formatClock } from "@/lib/format";
import type { Chapter } from "@/lib/types";
import "@/styles/chapters.css";

const size = 40;

interface ChapterListProps {
  chapters: Chapter[];
  current?: number;
  shown?: boolean;
  detail?: boolean;
  onSelect?: (ms: number) => void;
  label?: string;
}

// The audio clock advances several times a second. Only the active chapter
// matters to the directory, even when it contains thousands of entries.
export function ChapterList({ current = -1, ...props }: ChapterListProps) {
  const active = chapterIndexAt(props.chapters, current);
  return <ChapterTable {...props} activeNumber={active + 1} hasPosition={current >= 0} />;
}

const ChapterTable = memo(function ChapterTable({
  chapters,
  activeNumber,
  hasPosition,
  shown = true,
  detail = false,
  onSelect,
  label = "章节目录",
}: Omit<ChapterListProps, "current"> & { activeNumber: number; hasPosition: boolean }) {
  const [descending, setDescending] = useState(false);
  const [query, setQuery] = useState("");
  const [page, setPage] = useState<number>();
  const term = query.trim().toLowerCase();
  const rows = useMemo(() => chapters.map((chapter, i) => ({ chapter, number: i + 1 })), [chapters]);
  const matches = useMemo(() => {
    const number = Number(term);
    // A precise chapter ordinal should not get buried under partial title hits.
    if (/^\d+$/.test(term) && number >= 1 && number <= rows.length) return [rows[number - 1]];
    const filtered = term ? rows.filter(({ chapter }) => chapter.title.toLowerCase().includes(term)) : rows;
    return descending ? [...filtered].reverse() : filtered;
  }, [rows, term, descending]);
  function reset() {
    setQuery("");
    setPage(undefined);
  }
  const active = matches.findIndex((i) => activeNumber === i.number);
  const pages = Math.ceil(matches.length / size);
  const index = Math.max(0, Math.min(pages - 1, page ?? Math.floor(active / size)));
  const visible = matches.slice(index * size, (index + 1) * size);
  const list = useRef<HTMLOListElement>(null);
  const sort = detail && chapters.length > 1 && (
    <GlassButton
      variant="ghost"
      size="sm"
      className="chapter-order"
      aria-label={descending ? "切换至正序" : "切换至倒序"}
      onClick={() => {
        setDescending(!descending);
        setPage(0);
      }}
    >
      {descending ? <ArrowUpWideNarrow size={16} /> : <ArrowDownWideNarrow size={16} />}
      {descending ? "正序" : "倒序"}
    </GlassButton>
  );
  useLayoutEffect(() => {
    const root = list.current;
    if (!shown || !root || query || page !== undefined) return;
    const row = root.querySelector<HTMLElement>('[aria-current="true"]');
    if (!row) return;
    const rowRect = row.getBoundingClientRect();
    const bounds = root.getBoundingClientRect();
    if (rowRect.top < bounds.top || rowRect.bottom > bounds.bottom) {
      // Scroll just the chapter list, without moving the page or the dialog.
      root.scrollTop += rowRect.top - bounds.top - (root.clientHeight - row.clientHeight) / 2;
    }
  }, [active, index, page, query, shown]);
  return (
    <section className="chapters">
      <div
        className={
          detail && chapters.length > 10 && pages <= 1
            ? "sr-only"
            : "flex flex-wrap items-center justify-between gap-2"
        }
      >
        <h2 className="font-semibold">
          {label}
          <span className="ml-2 text-sm font-normal text-[var(--ink-muted)]" role="status">
            {term ? matches.length + " / " : ""}
            {chapters.length}
          </span>
        </h2>
        {chapters.length <= 10 && sort}
        {pages > 1 && (
          <div className="flex items-center gap-1">
            <GlassButton
              size="sm"
              className="px-2"
              aria-label="上一组章节"
              disabled={index === 0}
              onClick={() => setPage(index - 1)}
            >
              <ChevronLeft size={15} />
            </GlassButton>
            <label className="chapter-jump">
              <span aria-hidden="true">
                {index + 1} / {pages}
              </span>
              <ChevronDown size={14} aria-hidden="true" />
              <select aria-label="跳到章节组" value={index} onChange={(e) => setPage(Number(e.target.value))}>
                {Array.from({ length: pages }, (_, i) => (
                  <option value={i} key={i}>
                    {matches[i * size].number}–{matches[Math.min(matches.length, (i + 1) * size) - 1].number}
                  </option>
                ))}
              </select>
            </label>
            <GlassButton
              size="sm"
              className="px-2"
              aria-label="下一组章节"
              disabled={index + 1 >= pages}
              onClick={() => setPage(index + 1)}
            >
              <ChevronRight size={15} />
            </GlassButton>
          </div>
        )}
      </div>
      {chapters.length > 10 && (
        <div className="chapter-filter">
          <div className="relative min-w-0 flex-1">
            <GlassInput
              type="search"
              className="pr-11"
              onKeyDown={(event) => {
                if (event.key === "Escape" && query && !event.nativeEvent.isComposing) {
                  event.preventDefault();
                  event.stopPropagation();
                  reset();
                }
              }}
              aria-label="查找章节"
              placeholder="查找章节名或序号"
              value={query}
              onChange={(e) => {
                setQuery(e.target.value);
                setPage(e.target.value ? 0 : undefined);
              }}
            />
            {!!query && (
              <button
                className="chapter-clear"
                type="button"
                aria-label="清空章节搜索"
                onClick={(event) => {
                  event.currentTarget.parentElement?.querySelector("input")?.focus({ preventScroll: true });
                  reset();
                }}
              >
                <X size={16} />
              </button>
            )}
          </div>
          {hasPosition && (page !== undefined || term) && (
            <GlassButton size="icon" title="回到当前章节" aria-label="回到当前章节" onClick={reset}>
              <LocateFixed size={18} />
            </GlassButton>
          )}
          {sort}
        </div>
      )}
      {matches.length ? (
        <ol
          key={index + "-" + descending}
          ref={list}
          tabIndex={onSelect ? undefined : 0}
          aria-label={label}
          className="chapter-scroll glass-scroll"
        >
          {visible.map(({ chapter: ch, number }, i) => {
            const here = i + index * size === active;
            const parts = (
              <>
                {here ? (
                  <AudioLines size={16} />
                ) : (
                  <span className="chapter-no">{String(number).padStart(2, "0")}</span>
                )}
                <span className="min-w-0 flex-1 truncate" title={ch.title}>
                  {chapterTitle(ch.title, number)}
                </span>
                <span className="chapter-clock">
                  {detail && <span className="sr-only">时长 </span>}
                  {formatClock(detail ? ch.end_ms - ch.start_ms : ch.start_ms)}
                </span>
                {onSelect && <Play size={14} className="chapter-play" />}
              </>
            );
            return (
              <li key={ch.chapter_id}>
                {onSelect ? (
                  <button
                    type="button"
                    className="chapter"
                    aria-current={here || undefined}
                    onClick={() => onSelect(ch.start_ms)}
                  >
                    {parts}
                  </button>
                ) : (
                  <div className="chapter" aria-current={here || undefined}>
                    {parts}
                  </div>
                )}
              </li>
            );
          })}
        </ol>
      ) : (
        <p className="p-3 text-center text-sm text-[var(--ink-muted)]">没有匹配的章节</p>
      )}
    </section>
  );
});

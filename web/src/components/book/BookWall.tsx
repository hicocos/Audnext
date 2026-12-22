import {
  memo,
  useCallback,
  useEffect,
  useEffectEvent,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { Link, useLocation } from "react-router";
import { ArrowUp, Columns3, LoaderCircle } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useListeningRefresh } from "@/hooks/useListeningRefresh";
import { ApiError, describeError, shouldDiscardData } from "@/lib/api";
import { coverSrcSet, formatClock } from "@/lib/format";
import { progressPercent, withFavorite } from "@/lib/books";
import type { Book, Identity, Page } from "@/lib/types";
import { positionCovers, uniqueBooks, wallRange, type WallCell } from "@/lib/wall";
import { BookCover, GlassButton } from "../glass";
import { LoadError } from "../ReaderState";
import { FavoriteButton } from "./FavoriteButton";
import "@/styles/wall.css";

type Batch = Page<Book> & { cursor: string };
type Failure = { message: string; restart: boolean; cursor: string };
type FavoriteChange = (id: string, favorite: boolean) => void;

// Only keep the number of pages, never a response or credentials. A back
// navigation rechecks the current reader's permissions for every page.
const depths = new WeakMap<Identity, Map<string, number>>();
function useWallPages(first: Page<Book>, query: string, onFavorite: FavoriteChange) {
  const { accountRequest, identity } = useApp();
  const location = useLocation();
  const key = JSON.stringify([location.key, location.pathname, query]);
  const [restore] = useState(() => Math.min((identity && depths.get(identity)?.get(key)) || 0, 12));
  const [pages, setPages] = useState<Batch[]>([]);
  const [pending, setPending] = useState<string>();
  const [failure, setFailure] = useState<Failure>();
  const pendingFavorites = useRef<Map<string, boolean>>(undefined);
  const sentinel = useRef<HTMLDivElement>(null);
  const next = pages.length ? pages[pages.length - 1].next_cursor : first.next_cursor;
  const books = useMemo(() => uniqueBooks(first.items.concat(...pages.map((p) => p.items))), [first, pages]);
  const favoriteChanged = useCallback(
    (id: string, saved: boolean) => {
      onFavorite(id, saved);
      pendingFavorites.current?.set(id, saved);
      setPages((prev) => (prev.length ? prev.map((page) => withFavorite(page, id, saved)) : prev));
    },
    [onFavorite],
  );

  useEffect(() => {
    if (!identity) return;
    const entries = depths.get(identity) ?? new Map<string, number>();
    entries.set(key, pages.length);
    if (entries.size > 64) entries.delete(entries.keys().next().value!);
    depths.set(identity, entries);
  }, [key, identity, pages.length]);

  const refresh = useCallback(
    (item: string) => {
      const changed = pages.find((page) => page.items.some((book) => book.item_id === item));
      if (changed && !failure) setPending((current) => current ?? changed.cursor);
    },
    [pages, failure],
  );
  useListeningRefresh(refresh);

  // A changed cursor belongs to the same wall. Keep the loaded covers mounted
  // while rebuilding the affected part of the chain against the new cursor.
  const previousFirst = useRef(first.next_cursor);
  useLayoutEffect(() => {
    if (previousFirst.current === first.next_cursor) return;
    previousFirst.current = first.next_cursor;
    setFailure(undefined);
    if (!first.next_cursor) setPages([]);
    setPending(first.next_cursor || undefined);
  }, [first.next_cursor]);

  const planRead = useEffectEvent((cursor: string) => {
    const match = pages.findIndex((page) => page.cursor === cursor);
    const start = cursor === first.next_cursor ? 0 : match < 0 ? pages.length : match;
    const prefix = pages.slice(0, start);
    return {
      start,
      previous: pages.slice(start),
      seen: new Set(prefix.map((page) => page.cursor)),
      visible: new Set(books.map((book) => book.item_id)),
    };
  });

  useEffect(() => {
    if (!pending) return;
    const controller = new AbortController();
    const { signal } = controller;
    const favorites = new Map<string, boolean>();
    pendingFavorites.current = favorites;
    const { start, previous, seen, visible } = planRead(pending);
    async function read(cursor: string) {
      const batch: Batch[] = [];
      const params = new URLSearchParams(query);
      do {
        seen.add(cursor);
        params.set("cursor", cursor);
        const page = await accountRequest<Page<Book>>(
          "/items?" + params,
          "GET",
          undefined,
          undefined,
          signal,
        );
        if (signal.aborted) return;
        if (
          page.next_cursor &&
          (seen.has(page.next_cursor) ||
            (!previous.length && page.items.every((book) => visible.has(book.item_id))))
        ) {
          throw new Error("书架内容有变化，请刷新后重试。");
        }
        batch.push({ ...page, cursor });
        if (!page.next_cursor) break;
        // Unchanged cursor means the existing suffix still lines up.
        if (previous[batch.length - 1]?.next_cursor === page.next_cursor) break;
        cursor = page.next_cursor;
      } while (batch.length < previous.length);
      const keepRest =
        !!batch.at(-1)?.next_cursor && previous[batch.length - 1]?.next_cursor === batch.at(-1)?.next_cursor;
      setPages((current) => {
        const received = batch.map((page) => {
          let updated: Page<Book> = page;
          for (const [id, saved] of favorites) updated = withFavorite(updated, id, saved);
          return { ...updated, cursor: page.cursor };
        });
        return [
          ...current.slice(0, start),
          ...received,
          ...(keepRest ? current.slice(start + batch.length) : []),
        ];
      });
      setPending(undefined);
    }
    void read(pending).catch((error) => {
      if (signal.aborted) return;
      const restart = shouldDiscardData(error) || (error instanceof ApiError && error.status === 400);
      if (restart) setPages([]);
      setFailure({ message: describeError(error), cursor: pending, restart });
      setPending(undefined);
    });
    return () => {
      pendingFavorites.current = undefined;
      controller.abort();
    };
  }, [accountRequest, pending, query]);

  useEffect(() => {
    if (!next || pending || failure || !sentinel.current) return;
    if (pages.length < restore) {
      setPending(next);
      return;
    }
    if (typeof IntersectionObserver === "undefined") return;
    const observer = new IntersectionObserver(
      ([entry]) => {
        if (entry.isIntersecting) setPending(next);
      },
      { rootMargin: "480px 0px" },
    );
    observer.observe(sentinel.current);
    return () => observer.disconnect();
  }, [failure, next, pages.length, pending, restore]);

  const load = () => {
    if (pending) return;
    setFailure(undefined);
    setPending(failure?.cursor ?? next ?? undefined);
  };
  return { books, next, loading: !!pending, load, failure, sentinel, favoriteChanged };
}

function useWallWindow(count: number) {
  const root = useRef<HTMLUListElement>(null);
  const heading = useRef<HTMLElement>(null);
  const [size, setSize] = useState({ width: 0, em: 16 });
  const [range, setRange] = useState<readonly [number, number]>([0, 0]);
  const layout = useMemo(() => positionCovers(count, size.width, size.em), [count, size]);
  const virtual = count > 60;
  const updateRange = useEffectEvent(() => {
    if (!virtual || !root.current) return;
    const offset = -root.current.getBoundingClientRect().top;
    const next = wallRange(layout.cells, layout.tallest, offset, window.innerHeight);
    setRange((prev) => (prev[0] === next[0] && prev[1] === next[1] ? prev : next));
  });
  useLayoutEffect(() => {
    updateRange();
  }, [layout, virtual]);
  useLayoutEffect(() => {
    const element = root.current;
    const header = heading.current;
    if (!element || !header) return;
    const measure = () => {
      const width = element.clientWidth;
      const em = parseFloat(getComputedStyle(document.documentElement).fontSize);
      setSize((prev) => (prev.width === width && prev.em === em ? prev : { width, em }));
    };
    let frame = 0;
    const schedule = () => {
      if (frame) return;
      frame = requestAnimationFrame(() => {
        frame = 0;
        updateRange();
      });
    };
    const resize = () => {
      measure();
      if (virtual) schedule();
    };
    measure();
    // The heading shares the available width and rem scale, but its height
    // doesn't depend on tile layout. Observing the list or document would
    // feed our height change back to ResizeObserver in WebKit.
    const observer = new ResizeObserver(resize);
    observer.observe(header);
    if (virtual) window.addEventListener("scroll", schedule, { passive: true });
    window.addEventListener("resize", resize);
    return () => {
      cancelAnimationFrame(frame);
      observer.disconnect();
      window.removeEventListener("scroll", schedule);
      window.removeEventListener("resize", resize);
    };
  }, [virtual]);
  const [start, end] = virtual ? [Math.min(count, range[0]), Math.min(count, range[1])] : [0, count];
  return { root, heading, ...layout, start: size.width ? start : 0, end: size.width ? end : 0 };
}

function caption(book: Book) {
  const { card } = book;
  if (book.availability === "processing") return "处理中";
  if (book.media_version_id === null || card?.has_audio === false) return "暂无音频";
  if (book.availability !== "available") return "暂不可用";
  if (card?.completed) return "已听完";
  if (card?.progress_ms && book.duration_ms)
    return "已听 " + Math.floor(progressPercent(card.progress_ms, book.duration_ms)) + "%";
  return book.duration_ms ? formatClock(book.duration_ms) : "";
}

const WallTile = memo(function WallTile({
  book,
  cell,
  index,
  total,
  focus,
  onFavorite,
}: {
  book: Book;
  cell: WallCell;
  index: number;
  total: number;
  focus: (index: number) => void;
  onFavorite: FavoriteChange;
}) {
  const { style, left, top, width, height, artHeight } = cell;
  const { item_id, title, cover, card } = book;
  // Both layers use one thumbnail candidate, including on high-DPI screens.
  const sizes = Math.ceil(style === "cover" ? width : artHeight * 0.82 * 0.72) + "px";
  const byline =
    card?.authors.join("、") || (card?.narrators.length ? "演播 · " + card.narrators.join("、") : "");
  const status = caption(book);
  const detail = [byline, status].filter(Boolean).join(" · ");
  return (
    <li
      aria-posinset={index + 1}
      aria-setsize={total}
      onFocus={() => focus(index)}
      className="wall-tile"
      data-frame={style}
      style={{ left, top, width, height }}
    >
      <Link to={"/reader/book/" + item_id} title={title}>
        <div className="wall-art" style={{ height: artHeight }}>
          {style !== "cover" && cover && (
            <img
              key={cover.url}
              className="wall-tones"
              alt=""
              loading="lazy"
              src={cover.url + "/240"}
              srcSet={coverSrcSet(cover.url)}
              sizes={sizes}
              decoding="async"
              onError={(e) => {
                e.currentTarget.hidden = true;
              }}
            />
          )}
          <BookCover url={cover?.url} title={title} sizes={sizes} />
        </div>
        <div className="wall-caption">
          <h3 className="truncate">{title}</h3>
          <p title={detail} className="tabular-nums">
            {byline && <span className="truncate">{byline}</span>}
            {status && <span className="truncate">{status}</span>}
          </p>
        </div>
      </Link>
      {card?.progress_ms && book.duration_ms && !card.completed && card.has_audio ? (
        <span className="wall-progress" style={{ top: artHeight }} aria-hidden="true">
          <span
            style={{
              transform: `scaleX(${progressPercent(card.progress_ms, book.duration_ms) / 100})`,
            }}
          />
        </span>
      ) : null}
      {card && (
        <FavoriteButton book={book} title={title} compact onChange={(value) => onFavorite(item_id, value)} />
      )}
    </li>
  );
});

export function BookWall({
  first,
  query,
  reload,
  onFavorite,
}: {
  first: Page<Book>;
  query: string;
  reload: () => void;
  onFavorite: FavoriteChange;
}) {
  const { books, failure, loading, load, next, sentinel, favoriteChanged } = useWallPages(
    first,
    query,
    onFavorite,
  );
  const { root, heading, cells, height, start, end } = useWallWindow(books.length);
  const [focused, setFocused] = useState<number>();
  const indices = Array.from({ length: end - start }, (_, i) => i + start);
  // Do not unmount the focused link when the reader scrolls with the keyboard.
  if (focused !== undefined && cells[focused]) {
    if (focused < start) indices.unshift(focused);
    else if (focused >= end) indices.push(focused);
  }

  if (failure?.restart) return <LoadError message={failure.message} retry={reload} />;
  return (
    <section className="book-wall" aria-label="封面墙">
      <header ref={heading} className="wall-heading">
        <h2>
          <Columns3 size={17} aria-hidden="true" />
          封面墙
        </h2>
        <span className="tabular-nums">
          {next && !failure && typeof IntersectionObserver !== "undefined" && "向下滚动加载更多 · "}
          {books.length.toLocaleString("zh-CN")} 本
        </span>
      </header>
      <ul
        role="list"
        ref={root}
        style={{ height }}
        className="wall-items"
        aria-busy={loading}
        onBlur={() => setFocused(undefined)}
      >
        {indices.map((index) => (
          <WallTile
            key={books[index].item_id}
            book={books[index]}
            cell={cells[index]}
            index={index}
            total={next ? -1 : books.length}
            focus={setFocused}
            onFavorite={favoriteChanged}
          />
        ))}
      </ul>
      {failure ? <LoadError message={failure.message} retry={load} /> : null}
      <div ref={sentinel} className="wall-end">
        <span role="status">
          {loading && <LoaderCircle size={16} className="animate-spin" aria-hidden="true" />}
          {loading ? "加载中…" : (next ? "已加载 " : "共 ") + books.length + " 本"}
        </span>
        {!failure && next && (
          <GlassButton size="sm" onClick={load} disabled={loading}>
            加载更多
          </GlassButton>
        )}
        <GlassButton
          size="sm"
          variant="ghost"
          onClick={() => {
            const control = Array.from(
              document.querySelectorAll<HTMLElement>(
                ".layout-switcher :is([aria-pressed=true],.layout-picker)",
              ),
            ).find((button) => button.offsetWidth);
            control?.focus({ preventScroll: true });
            window.scrollTo({ top: 0 });
          }}
        >
          <ArrowUp size={16} />
          回到顶部
        </GlassButton>
      </div>
    </section>
  );
}

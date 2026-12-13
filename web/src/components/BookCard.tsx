import { Link } from "react-router";
import { BookOpen, Check, ChevronRight, Headphones } from "lucide-react";
import clsx from "clsx";
import type { Book } from "@/lib/types";
import { formatClock } from "@/lib/format";
import { BookCover } from "@/components/glass";
import { progressPercent } from "@/lib/books";
import { FavoriteButton } from "./book/FavoriteButton";

interface BookCardProps {
  book: Book;
  layout?: "grid" | "list";
  metaLines?: string[];
  className?: string;
  onFavorite?: (saved: boolean) => void;
}

export function BookCard({ book, layout = "grid", metaLines = [], className, onFavorite }: BookCardProps) {
  const list = layout === "list";
  const duration = book.duration_ms && book.duration_ms >= 1000 ? formatClock(book.duration_ms) : "";
  const { card } = book;
  const status =
    book.availability === "processing"
      ? "处理中"
      : book.media_version_id === null || card?.has_audio === false
        ? "暂无录音"
        : book.availability !== "available"
          ? "暂不可用"
          : "";
  const people =
    card &&
    [card.authors.join("、"), card.narrators.length ? card.narrators.join("、") + " 演播" : ""]
      .filter(Boolean)
      .join(" · ");
  const current = progressPercent(card?.progress_ms || 0, book.duration_ms || 0);
  const indicator = card?.completed ? "已听完" : current > 0 ? "已听 " + Math.floor(current) + "%" : "";
  const link = (
    <Link
      to={"/reader/book/" + book.item_id}
      title={book.title}
      className={clsx("book-card", list && "book-list-item", className)}
    >
      <BookCover url={book.cover?.url} title={book.title} size={list ? "sm" : "md"} />
      <div className="book-caption">
        <h3>
          {card?.series_volume != null && <span className="volume-label">第 {card.series_volume} 卷 · </span>}
          {book.title}
        </h3>
        {people && (
          <p title={people}>
            {card?.authors.length && card.narrators.length ? (
              <>
                {card.authors.join("、")}
                <span className="book-voices"> · {card.narrators.join("、")} 演播</span>
              </>
            ) : (
              people
            )}
          </p>
        )}
        {metaLines.filter(Boolean).map((line, i) => (
          <p key={i} title={line}>
            {line}
          </p>
        ))}
        {card ? (
          <p className="book-stats tabular-nums">
            {status ? (
              <>
                <BookOpen size={14} />
                {status}
              </>
            ) : (
              <>
                {card.completed ? <Check size={15} /> : <Headphones size={14} />}
                <span>
                  {indicator || duration}
                  {indicator && duration && <span className="book-duration"> · {duration}</span>}
                </span>
              </>
            )}
          </p>
        ) : status ? (
          <p>{status}</p>
        ) : (
          (list || !metaLines.some(Boolean)) &&
          duration && (
            <p className="flex items-center gap-1 tabular-nums">
              <Headphones size={13} />
              {duration}
            </p>
          )
        )}
      </div>
      {list && !card && <ChevronRight className="text-[var(--ink-muted)]" size={17} />}
    </Link>
  );
  if (!card) return link;
  return (
    <div className={clsx("book-tile", list && "tile-row")}>
      {link}
      <FavoriteButton
        book={book}
        title={book.title}
        compact
        onChange={onFavorite}
      />
    </div>
  );
}

export function ShelfLoading({ count = 6 }: { count?: number }) {
  return (
    <div className="shelf-grid animate-pulse" role="status">
      <span className="sr-only">正在加载书目…</span>
      {Array.from({ length: count }, (_, i) => (
        <div key={i}>
          <div className="aspect-[.7] rounded-lg bg-[var(--glass-border-subtle)]" />
          <div className="mt-3 h-4 w-2/3 rounded bg-[var(--glass-border-subtle)]" />
        </div>
      ))}
    </div>
  );
}

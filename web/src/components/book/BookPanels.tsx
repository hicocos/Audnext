import { useCallback, useId, useLayoutEffect, useRef, useState, type KeyboardEvent } from "react";
import { Link } from "react-router";
import { ChevronDown, Library } from "lucide-react";
import { usePlayer } from "@/contexts/PlayerContext";
import { useClampedText } from "@/hooks/useClampedText";
import { linkToEntity } from "@/lib/catalog";
import type { BookDetail, Chapter } from "@/lib/types";
import { BookProgressSection } from "./BookProgressSection";
import { ChapterList } from "./ChapterList";

type PanelsProps = {
  book: BookDetail;
  chapters: Chapter[];
  current: number;
  playable: boolean;
  library?: string;
  scopeLink: () => void;
};

export function BookPanels({ book, chapters, current, playable, library, scopeLink }: PanelsProps) {
  const [pane, setPane] = useState<"initial" | "about" | "chapters">("initial");
  const inChapters = pane === "chapters";
  const id = useId();
  const bar = useRef<HTMLDivElement>(null);
  const hasChapters = chapters.length > 0;
  const select = (index: number) => {
    if (index !== Number(inChapters)) setPane(index === 0 ? "about" : "chapters");
  };
  useLayoutEffect(() => {
    const node = bar.current;
    if (!node || pane === "initial") return;
    const top = node.getBoundingClientRect().top;
    // Leave the play controls in reach while showing the new panel.
    if (top > innerHeight * 0.45) {
      node.scrollIntoView({ block: "start", behavior: "instant" });
    }
  }, [pane]);
  const keys = (event: KeyboardEvent<HTMLDivElement>) => {
    const i =
      event.key === "Home"
        ? 0
        : event.key === "End"
          ? 1
          : ["ArrowLeft", "ArrowRight"].includes(event.key)
            ? Number(!inChapters)
            : -1;
    if (i < 0) return;
    event.preventDefault();
    bar.current?.querySelectorAll<HTMLButtonElement>("button")[i].focus({ preventScroll: true });
    select(i);
  };
  return (
    <div className="detail-panels">
      {hasChapters && (
        <div className="detail-tabs" role="tablist" aria-label="书目内容" ref={bar} onKeyDown={keys}>
          {["详情", "章节"].map((name, i) => {
            const selected = Number(inChapters) === i;
            return (
              <button
                type="button"
                key={name}
                id={id + "-tab-" + i}
                role="tab"
                aria-selected={selected}
                aria-controls={id + "-panel-" + i}
                tabIndex={selected ? 0 : -1}
                onClick={() => select(i)}
              >
                {name}
                {i === 1 && <span aria-hidden="true">{chapters.length}</span>}
              </button>
            );
          })}
        </div>
      )}
      <div
        className="detail-about"
        hidden={inChapters}
        {...(hasChapters
          ? { role: "tabpanel", id: id + "-panel-0", "aria-labelledby": id + "-tab-0", tabIndex: 0 }
          : {})}
      >
        <About book={book} library={library} scopeLink={scopeLink} />
        {hasChapters && <BookProgressSection book={book} playable={playable} />}
      </div>
      {hasChapters && (
        <div
          hidden={!inChapters}
          className="detail-index"
          role="tabpanel"
          id={id + "-panel-1"}
          aria-labelledby={id + "-tab-1"}
          tabIndex={0}
        >
          {pane !== "initial" && (
            <Chapters
              book={book}
              playable={playable}
              chapters={chapters}
              current={current}
              shown={inChapters}
            />
          )}
        </div>
      )}
    </div>
  );
}

function Chapters({
  book,
  playable,
  chapters,
  current,
  shown,
}: Pick<PanelsProps, "book" | "playable" | "chapters" | "current"> & { shown: boolean }) {
  const player = usePlayer();
  const { playBook } = player;
  const select = useCallback((ms: number) => playBook(book, ms), [playBook, book]);
  const layout = book.timeline!;
  const point =
    player.book?.item_id === book.item_id && player.position?.media_version_id === layout.media_version_id
      ? player.position.book_ms
      : current;
  return (
    <ChapterList
      chapters={chapters}
      current={point}
      shown={shown}
      detail
      label={layout.chapters.length ? "章节目录" : "音轨目录"}
      onSelect={playable ? select : undefined}
    />
  );
}

function Synopsis({ text }: { text: string }) {
  const { ref, expanded, canExpand, toggle } = useClampedText<HTMLParagraphElement>(text);
  return (
    <section className="detail-description">
      <h2>内容简介</h2>
      <p ref={ref} className={expanded ? "" : "detail-clamp"}>
        {text}
      </p>
      {canExpand && (
        <button className="detail-expand" type="button" aria-expanded={expanded} onClick={toggle}>
          {expanded ? "收起简介" : "展开全文"}
          <ChevronDown size={16} aria-hidden="true" />
        </button>
      )}
    </section>
  );
}

function About({ book, library, scopeLink }: Pick<PanelsProps, "book" | "library" | "scopeLink">) {
  const info = book.bibliography;
  const publication = [
    ["出版时间", info?.publishedDate || info?.publishedYear],
    ["出版社", info?.publisher],
    ["语言", info?.language],
    ["分类", info?.genres?.filter((g) => !book.tags.includes(g)).join("、")],
    ["ISBN", info?.isbn],
    ["ASIN", info?.asin],
    ["版本", info?.abridged == null ? undefined : info.abridged ? "删节版" : "完整版"],
  ].filter((entry) => entry[1]);
  return (
    <>
      {book.description && <Synopsis key={book.description} text={book.description} />}
      {book.aliases.length > 0 && <p className="detail-alias">又名《{book.aliases.join("》《")}》</p>}
      {book.series.length > 0 && (
        <div className="detail-series">
          <span>系列</span>
          {book.series.map((s) => (
            <Link key={s.id} to={linkToEntity("series_id", s.id, s.name)} onClick={scopeLink}>
              {s.name}
              {(s.volume != null || s.sequence) && " · 第 " + (s.volume ?? s.sequence) + " 卷"}
            </Link>
          ))}
        </div>
      )}
      {(!!book.tags.length || library) && (
        <div className="detail-tags">
          {library && (
            <span>
              <Library size={15} aria-hidden="true" />
              {library}
            </span>
          )}
          {book.tags.map((tag) => (
            <Link key={tag} to={"/reader/search?" + new URLSearchParams({ q: tag })} onClick={scopeLink}>
              {tag}
            </Link>
          ))}
        </div>
      )}
      {publication.length > 0 && (
        <details className="detail-publication">
          <summary>
            出版信息
            <ChevronDown size={18} />
          </summary>
          <dl>
            {publication.map(([label, value]) => (
              <div key={label}>
                <dt>{label}</dt>
                <dd>{value}</dd>
              </div>
            ))}
          </dl>
        </details>
      )}
    </>
  );
}

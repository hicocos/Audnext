import { lazy, Suspense, useEffect, useMemo, useRef, useState } from "react";
import { Link, useNavigate, useParams, useSearchParams } from "react-router";
import {
  ArrowRight,
  AudioLines,
  ChevronDown,
  ChevronLeft,
  Clock3,
  Download,
  Ellipsis,
  EyeOff,
  Headphones,
  ListPlus,
  Mic,
  Play,
} from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { usePlayer, usePlayerControls } from "@/contexts/PlayerContext";
import { useAccountData } from "@/hooks/useAccountData";
import { useClampedText } from "@/hooks/useClampedText";
import { useListeningRefresh } from "@/hooks/useListeningRefresh";
import { formatClock, UUID_RE } from "@/lib/format";
import { playbackBlock, progressPercent, sections, withBookFavorite } from "@/lib/books";
import { sharedPosition } from "@/lib/position";
import { linkToEntity } from "@/lib/catalog";
import type { Book, BookDetail, Entity, Page, Position } from "@/lib/types";
import { GlassButton, GlassModal } from "@/components/glass";
import { BookCard } from "@/components/BookCard";
import { BookPanels } from "@/components/book/BookPanels";
import { BookArtwork } from "@/components/book/BookArtwork";
import { BookMore, type BookSheet } from "@/components/book/BookMore";
import { FavoriteButton } from "@/components/book/FavoriteButton";
import { ReaderAppLinks } from "@/components/book/ReaderAppLinks";
import { EmptyState, LoadError } from "@/components/ReaderState";
import { ShelfRail } from "@/components/ShelfRail";
import "@/styles/detail.css";

const BookManager = lazy(() => import("@/components/book/BookManager"));

function BackButton() {
  const navigate = useNavigate();
  const back = window.history.state?.idx > 0;
  const label = back ? "返回" : "返回书架";
  return (
    <GlassButton
      variant="ghost"
      size="icon"
      className="detail-round"
      title={label}
      aria-label={label}
      onClick={() => (back ? navigate(-1) : navigate("/reader/catalog", { replace: true }))}
    >
      <ChevronLeft size={25} aria-hidden="true" />
    </GlassButton>
  );
}

export function BookDetailPage() {
  const { itemId = "" } = useParams();
  return <BookView key={itemId} itemId={itemId} />;
}

function BookView({ itemId }: { itemId: string }) {
  const valid = UUID_RE.test(itemId);
  const [managing, setManaging] = useState(false);
  const [unpublished, setUnpublished] = useState("");
  // The reader endpoint no longer serves hidden books. Keep the authorized
  // inspector open so a publisher can undo a change without leaving this URL.
  const {
    data: book,
    error,
    reload,
    update,
  } = useAccountData<BookDetail>(valid && !unpublished ? "/items/" + itemId : null);
  const manage = () => setManaging(true);
  const close = () => setManaging(false);
  function refresh(publication?: string) {
    if (publication) setUnpublished(publication === "published" ? "" : publication);
    reload();
  }
  return (
    <>
      {book ? (
        <div className="detail-page">
          {error && <LoadError message={error} retry={reload} />}
          <Detail
            book={book}
            reload={reload}
            onManage={manage}
            onFavorite={(favorite) => update((value) => withBookFavorite(value, favorite))}
          />
        </div>
      ) : valid && !unpublished && !error ? (
        <div className="detail-page">
          <div className="detail-stage">
            <div className="detail-toolbar">
              <BackButton />
            </div>
            <div className="book-art animate-pulse" aria-hidden="true">
              <div className="book-standin book-cover" />
            </div>
            <div className="detail-reading animate-pulse space-y-4" role="status">
              <span className="sr-only">正在加载书目…</span>
              <div className="h-9 w-2/3 rounded-lg bg-[var(--glass-border-subtle)]" />
              <div className="h-4 w-1/2 rounded-lg bg-[var(--glass-border-subtle)]" />
              <div className="h-12 rounded-full bg-[var(--glass-border-subtle)]" />
            </div>
          </div>
        </div>
      ) : (
        <div className="detail-wait">
          <BackButton />
          {unpublished ? (
            <EmptyState
              icon={<EyeOff size={23} />}
              title={
                unpublished === "hidden"
                  ? "书目已隐藏"
                  : unpublished === "removed"
                    ? "书目已移出书库"
                    : "书目待发布"
              }
            >
              <GlassButton variant="tinted" onClick={manage} aria-haspopup="dialog">
                管理此书目
              </GlassButton>
            </EmptyState>
          ) : (
            <LoadError
              message={error || "书目链接无效，请从书架重新选择。"}
              retry={valid ? reload : undefined}
            />
          )}
        </div>
      )}
      {managing && (
        <Suspense
          fallback={
            <GlassModal open title="管理此书目" onClose={close}>
              <p role="status">正在加载书目…</p>
            </GlassModal>
          }
        >
          <BookManager itemId={itemId} onClose={close} onChange={refresh} />
        </Suspense>
      )}
    </>
  );
}

function Detail({
  book,
  reload,
  onManage,
  onFavorite,
}: {
  book: BookDetail;
  reload: () => void;
  onManage: () => void;
  onFavorite: (saved: boolean) => void;
}) {
  const { site, libraries, activeLibrary, setActiveLibrary } = useApp();
  const [sheet, setSheet] = useState<BookSheet>();
  // A policy change can also restore a book permission masked on the last GET.
  const channels = site && [site.web_playback, site.web_download !== false].join();
  const lastChannels = useRef(channels);
  useEffect(() => {
    if (!channels) return;
    if (lastChannels.current && lastChannels.current !== channels) {
      setSheet((current) => (current === "download" ? undefined : current));
      reload();
    }
    lastChannels.current = channels;
  }, [channels, reload]);
  const layout = book.timeline;
  const hasAudio = !!layout?.tracks?.length;
  const chapters = useMemo(() => (layout && hasAudio ? sections(layout) : []), [layout, hasAudio]);
  const version = book.media_version_id || layout?.media_version_id;
  const downloadVersion =
    hasAudio &&
    book.permissions.download &&
    site &&
    site.web_download !== false &&
    !site.maintenance &&
    book.availability === "available"
      ? version
      : undefined;
  const block = playbackBlock(book, site);
  const notice =
    site && !site.maintenance && !site.web_playback && book.availability === "available" && hasAudio
      ? site.media_notice
      : undefined;
  const links = notice && (notice.download_url || notice.open_url || notice.ios_url || notice.android_url);
  const library = libraries.find((l) => l.library_id === book.library_id);
  const scopeLink = () => {
    if (activeLibrary !== "all" && activeLibrary !== book.library_id) setActiveLibrary(book.library_id);
  };
  const player = usePlayerControls();
  const active =
    player.book?.item_id === book.item_id &&
    player.book.timeline.media_version_id === layout?.media_version_id;
  const saved = useAccountData<{ position: Position | null }>(
    hasAudio && !active && (!block || notice) ? "/items/" + book.item_id + "/progress" : null,
  );
  useListeningRefresh(saved.reload, book.item_id);
  const position = saved.data?.position;
  const current = position && position.media_version_id === layout?.media_version_id ? position.book_ms : -1;
  return (
    <>
      <div className="detail-stage">
        <div className="detail-toolbar">
          <BackButton />
          <GlassButton
            variant="ghost"
            size="icon"
            className="detail-round"
            aria-label="更多操作"
            title="更多操作"
            aria-haspopup="dialog"
            onClick={() => setSheet("more")}
          >
            <Ellipsis size={24} aria-hidden="true" />
          </GlassButton>
        </div>
        <BookArtwork key={book.cover?.url} url={book.cover?.url} title={book.title} />
        <div className="detail-reading">
          <header className="detail-intro">
            <Credits
              book={book}
              scopeLink={scopeLink}
              duration={hasAudio ? layout?.duration_ms : undefined}
            />
            <SharedMoment book={book} playable={!block} />
            {block && (
              <p className="detail-notice">
                <Headphones size={16} aria-hidden="true" />
                <span className="min-w-0 [overflow-wrap:anywhere]">{block}</span>
                {notice && current > 0 && <span className="tabular-nums">已听 {formatClock(current)}</span>}
              </p>
            )}
            {notice?.description && (
              <p className="detail-help-text text-sm leading-relaxed text-[var(--ink-secondary)] [overflow-wrap:anywhere]">
                {notice.description}
              </p>
            )}
            {saved.error && (
              <p className="detail-notice" role="status">
                暂时无法确认收听进度
                <button type="button" className="text-link" onClick={saved.reload}>
                  重试读取进度
                </button>
              </p>
            )}
            <div className="detail-actions" role="group" aria-label="书目操作">
              <FavoriteButton book={book} compact={!block || !!links} onChange={onFavorite} />
              {links ? (
                <ReaderAppLinks notice={notice} itemId={book.item_id} />
              ) : block ? (
                <GlassButton onClick={() => setSheet("list")}>
                  <ListPlus size={19} aria-hidden="true" />
                  加入书单
                </GlassButton>
              ) : (
                <PlayButton book={book} active={active} saved={saved.data ? current : undefined} />
              )}
              {downloadVersion && (
                <GlassButton
                  className="detail-download"
                  size="icon"
                  aria-label="下载音轨"
                  title="下载音轨"
                  aria-haspopup="dialog"
                  onClick={() => setSheet("download")}
                >
                  <Download size={20} aria-hidden="true" />
                </GlassButton>
              )}
            </div>
          </header>
          <BookPanels
            key={version}
            book={book}
            chapters={chapters}
            playable={!block}
            current={current}
            library={library?.name}
            scopeLink={scopeLink}
          />
        </div>
      </div>
      <Related book={book} scopeLink={scopeLink} />
      {sheet && (
        <BookMore
          book={book}
          sheet={sheet}
          setSheet={setSheet}
          reload={reload}
          onManage={onManage}
          downloadVersion={downloadVersion}
        />
      )}
    </>
  );
}

function durationLabel(ms: number) {
  const hours = Math.floor(ms / 3600000);
  const minutes = Math.floor(ms / 60000) % 60;
  if (hours) return hours + " 小时" + (minutes ? " " + minutes + " 分" : "");
  if (minutes >= 10) return minutes + " 分钟";
  const seconds = Math.floor(ms / 1000) % 60;
  if (minutes) return minutes + " 分" + (seconds ? " " + seconds + " 秒" : "钟");
  return seconds ? seconds + " 秒" : "不足 1 秒";
}

function Credits({
  book,
  duration,
  scopeLink,
}: {
  book: BookDetail;
  duration?: number;
  scopeLink: () => void;
}) {
  const subtitle = book.bibliography?.subtitle;
  const { ref, expanded, canExpand, toggle } = useClampedText<HTMLDivElement>(book, {
    selector: ".detail-title,.detail-subtitle,a",
    defaultExpanded: true,
  });
  const lengthy = canExpand || book.authors.length > 1 || book.narrators.length > 1;
  function names(entries: Entity[], field: "author_id" | "narrator_id") {
    return entries.slice(0, expanded ? undefined : 1).map((entity) => (
      <Link
        key={entity.id}
        to={linkToEntity(field, entity.id, entity.name)}
        title={entity.name}
        onClick={scopeLink}
      >
        {entity.name}
      </Link>
    ));
  }
  return (
    <div ref={ref} className="detail-credits" data-expanded={expanded || undefined}>
      <h1 className="detail-title" title={book.title}>
        {book.title}
      </h1>
      {subtitle && <p className="detail-subtitle">{subtitle}</p>}
      {!!book.authors.length && (
        <div className="detail-authors">
          <span className="sr-only">作者</span>
          {names(book.authors, "author_id")}
          {!expanded && book.authors.length > 1 && <span>等 {book.authors.length} 人</span>}
        </div>
      )}
      {(!!duration || !!book.narrators.length) && (
        <div className="detail-facts">
          {!!duration && (
            <span>
              <Clock3 size={16} aria-hidden="true" />
              {durationLabel(duration)}
            </span>
          )}
          {!!book.narrators.length && (
            <div className="detail-narrators">
              <Mic size={16} aria-hidden="true" />
              <span className="sr-only">演播者</span>
              {names(book.narrators, "narrator_id")}
              {!expanded && book.narrators.length > 1 && <span>等 {book.narrators.length} 人</span>}
            </div>
          )}
        </div>
      )}
      {lengthy && (
        <button className="detail-expand" type="button" aria-expanded={expanded} onClick={toggle}>
          {expanded ? "收起" : "展开全部信息"}
          <ChevronDown size={16} aria-hidden="true" />
        </button>
      )}
    </div>
  );
}

function PlayButton({ book, active, saved }: { book: BookDetail; active: boolean; saved?: number }) {
  const player = usePlayer();
  const total = book.timeline!.duration_ms;
  const current = active ? player.position?.book_ms || 0 : (saved ?? 0);
  const finished = current >= total && total > 0;
  const playing = active && (player.isPlaying || player.isBusy);
  const partial = current > 0 && !finished;
  const percent = Math.floor(progressPercent(current, total));
  // The playback session can still resolve the saved position independently.
  // Avoid promising a fresh start before a slow or failed progress read returns.
  const label = playing
    ? "打开播放器"
    : !active && saved == null
      ? "播放本书"
      : finished
        ? "重新收听"
        : current > 0
          ? "继续收听"
          : "开始收听";
  return (
    <GlassButton
      variant="tinted"
      className="detail-play"
      aria-description={partial ? "已听到 " + formatClock(current) : undefined}
      onClick={() => {
        if (!playing) player.playBook(book, finished ? { chapter: 0 } : undefined);
        player.setExpanded(true);
      }}
    >
      {playing ? <AudioLines size={19} /> : <Play size={18} fill="currentColor" />}
      <span>{label}</span>
      {partial && <span className="detail-percent">{percent || "<1"}%</span>}
    </GlassButton>
  );
}

function SharedMoment({ book, playable }: { book: BookDetail; playable: boolean }) {
  const [params, setParams] = useSearchParams();
  const player = usePlayerControls();
  const start = sharedPosition(params, book.timeline);
  if (start === null) return null;
  const dismiss = () => {
    const next = new URLSearchParams(params);
    next.delete("at_ms");
    next.delete("version");
    setParams(next, { replace: true });
  };
  return (
    <aside aria-label="分享的收听位置" className="shared-moment">
      {typeof start === "number" ? (
        playable ? (
          <GlassButton
            size="sm"
            variant="subtle"
            onClick={() => {
              player.playBook(book, start);
              player.setExpanded(true);
            }}
          >
            <Play size={14} fill="currentColor" />从 {formatClock(start)} 收听
          </GlassButton>
        ) : (
          <span>分享位置 · {formatClock(start)}</span>
        )
      ) : (
        <span>{start === "stale" ? "分享时的音频版本已不可用" : "分享的收听位置无效"}</span>
      )}
      <button type="button" className="text-link" onClick={dismiss}>
        忽略此位置
      </button>
    </aside>
  );
}

function Related({ book, scopeLink }: { book: BookDetail; scopeLink: () => void }) {
  const series = book.series[0];
  const author = book.authors[0];
  const params = new URLSearchParams({
    library_id: book.library_id,
    sort: series ? "volume" : "title",
    limit: "9",
    cards: "true",
  });
  if (series) params.set("series_id", series.id);
  else if (author) params.set("author_id", author.id);
  const { data } = useAccountData<Page<Book>>("/items?" + params);
  const items = data?.items.filter((i) => i.item_id !== book.item_id);
  if (!items?.length) return null;
  const link = series
    ? linkToEntity("series_id", series.id, series.name)
    : author
      ? linkToEntity("author_id", author.id, author.name)
      : "/reader/catalog";
  return (
    <ShelfRail
      title={series ? "同系列书目" : author ? "同作者书目" : "同书库书目"}
      action={
        <Link to={link} onClick={scopeLink} className="text-link">
          查看全部
          <ArrowRight size={15} />
        </Link>
      }
    >
      {items.map((i) => (
        <BookCard key={i.item_id} book={i} />
      ))}
    </ShelfRail>
  );
}

import { Waveform } from "@/components/Waveform";
import { historyScope, rememberQuery } from "@/lib/searchHistory";
import { RefreshButton } from "@/components/glass";
import { useListeningRefresh } from "@/hooks/useListeningRefresh";
import { lazy, Suspense, useEffect, useLayoutEffect, useRef, useState } from "react";
import { Link, useNavigate } from "react-router";
import { ArrowRight, AudioLines, BookOpen, ChevronRight, Pause, Play, Repeat2, Search } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { usePlayer } from "@/contexts/PlayerContext";
import { useAccountData, useLibraryScope } from "@/hooks/useAccountData";
import { formatClock } from "@/lib/format";
import { playbackBlock, progressPercent, withBookFavorite } from "@/lib/books";
import type { Book, BookDetail, LibraryHome, Page, RecentItem } from "@/lib/types";
import { BookCover, GlassButton } from "@/components/glass";
import { BookCard, ShelfLoading } from "@/components/BookCard";
import { FavoriteButton } from "@/components/book/FavoriteButton";
import { SynopsisPreview } from "@/components/book/Synopsis";
import { Announcement } from "@/components/SiteInfo";
import { EmptyState, LibraryState, LoadError } from "@/components/ReaderState";
import { ShelfRail } from "@/components/ShelfRail";
import { ErrorBoundary } from "@/components/ErrorBoundary";
import { ReaderAppLinks } from "@/components/book/ReaderAppLinks";
import "@/styles/home.css";

const SHELF_SIZE = 12;
// Reserve a candidate for the spotlight so removing it still leaves a full grid.
const HOME_BOOK_LIMIT = SHELF_SIZE + 1;

const SearchExplorer = lazy(() =>
  import("@/components/SearchExplorer").then((m) => ({ default: m.SearchExplorer })),
);

function HomeSearch() {
  const { identity, activeLibrary } = useApp();
  const navigate = useNavigate();
  const slot = useRef<HTMLDivElement>(null);
  const [visible, setVisible] = useState(false);
  // The compact field is hidden by a container query on phones. Only load
  // autocomplete when the layout actually has room for it.
  useLayoutEffect(() => {
    const node = slot.current!;
    if (node.clientWidth) {
      setVisible(true);
      return;
    }
    const observer = new ResizeObserver(([entry]) => {
      if (entry.contentRect.width > 0) {
        setVisible(true);
        observer.disconnect();
      }
    });
    observer.observe(node);
    return () => observer.disconnect();
  }, []);
  const remember = (term: string) => rememberQuery(historyScope(identity, activeLibrary), term);
  const fallback = (failed: boolean) => (
    <Link to={failed ? "/reader/catalog" : "/reader/search"} className="library-search">
      <Search size={18} />
      {failed ? "在书架搜索" : "搜索书目"}
    </Link>
  );
  return (
    <div ref={slot} className="home-search">
      <ErrorBoundary fallback={fallback(true)}>
        <Suspense fallback={fallback(false)}>
          {visible && (
            <SearchExplorer
              compact
              onChoose={remember}
              onSearch={(q) => {
                if (q) remember(q);
                navigate("/reader/search" + (q ? "?" + new URLSearchParams({ q }) : ""));
              }}
            />
          )}
        </Suspense>
      </ErrorBoundary>
    </div>
  );
}

export function HomePage() {
  const { activeLibrary } = useApp();
  return <Home key={activeLibrary} />;
}

function Home() {
  const { profile } = useApp();
  const { allowed, params } = useLibraryScope();
  const scope = params.size ? "&" + params : "";
  const home = useAccountData<LibraryHome>(
    allowed ? "/me/library-home?recent_limit=" + HOME_BOOK_LIMIT + scope : null,
  );
  const recent = useAccountData<Page<RecentItem>>(
    allowed ? "/me/continue?limit=10&preview=true" + scope : null,
  );
  useListeningRefresh(home.reload);
  useListeningRefresh(recent.reload);
  const data = home.data;
  // A catalog can contain visible records before the first media import.
  const fallback = useAccountData<Page<Book>>(
    data?.counts.readable_items && !data.recently_added.length
      ? "/items?cards=true&limit=" + HOME_BOOK_LIMIT + "&sort=title" + scope
      : null,
  );
  const books = data?.recently_added.length ? data.recently_added : fallback.data?.items || [];
  const inProgress = recent.data?.items || [];
  const candidates = inProgress.length
    ? inProgress
    : [...books].sort((a, b) => Number(!!b.cover) - Number(!!a.cover));
  const [picked, setPicked] = useState<string>();
  const index = Math.max(
    0,
    candidates.findIndex((book) => book.item_id === picked),
  );
  // Never start fetching or offer playback for a provisional new arrival
  // while a higher-priority continue-listening result is still outstanding.
  const choosing = recent.loading && !recent.data;
  const pick = choosing ? undefined : candidates[index];
  const detail = useAccountData<BookDetail>(pick ? "/items/" + pick.item_id : null);
  const shelf = choosing ? [] : books.filter((b) => b.item_id !== pick?.item_id).slice(0, SHELF_SIZE);
  const shelfTitle = data?.recently_added.length ? "最近入库" : "馆藏书目";
  const retry = () => {
    home.reload();
    recent.reload();
    fallback.reload();
    detail.reload();
  };
  const error = home.error || recent.error || fallback.error;
  const loading = home.loading || fallback.loading || recent.loading || detail.loading;

  return (
    <div className="reader-home">
      <div className="home-heading">
        <div className="min-w-0">
          <h1>听书首页</h1>
          {allowed && (
            <div className="library-counts">
              <Link to="/reader/catalog">
                馆藏 <b>{data?.counts.readable_items.toLocaleString("zh-CN") ?? "—"}</b> 本
              </Link>
              <span>
                <Link to="/reader/catalog?listening=in_progress">
                  在听 <b>{data?.counts.in_progress_items ?? "—"}</b>
                </Link>
              </span>
              <span>
                <Link to="/reader/catalog?listening=completed">
                  听完 <b>{data?.counts.completed_items ?? "—"}</b>
                </Link>
              </span>
              <RefreshButton
                variant="ghost"
                size="icon"
                aria-label="刷新书库"
                title="刷新书库"
                onClick={retry}
                loading={loading}
                failed={!!error || !!detail.error}
              />
            </div>
          )}
        </div>
        {allowed && <HomeSearch />}
      </div>
      {!allowed ? (
        <>
          <Announcement />
          <LibraryState />
        </>
      ) : (
        <>
          {error && <LoadError message={error} retry={retry} />}
          <div className="home-lead">
            {pick ? (
              <Spotlight
                key={pick.item_id}
                item={pick}
                detail={detail}
                onNext={
                  candidates.length > 1
                    ? () => setPicked(candidates[(index + 1) % candidates.length].item_id)
                    : undefined
                }
              />
            ) : (
              loading && (
                <div role="status" className="spotlight spot-loading animate-pulse">
                  <span className="sr-only">正在读取书目…</span>
                  <div className="spot-cover" />
                </div>
              )
            )}
            <Announcement />
          </div>
          {choosing ? (
            <div className="animate-pulse" aria-hidden="true">
              <div className="shelf-heading">
                <span className="h-5 w-24 rounded-md bg-[var(--glass-bg-subtle)]" />
              </div>
              <div className="recent-row">
                <div className="h-[4.625rem] rounded-2xl bg-[var(--glass-bg-subtle)]" />
                <div className="h-[4.625rem] rounded-2xl bg-[var(--glass-bg-subtle)]" />
              </div>
            </div>
          ) : (
            inProgress.length > 1 && (
              <section>
                <div className="shelf-heading">
                  <h2>最近收听</h2>
                  <Link to="/reader/collections?tab=recent" className="text-link">
                    全部记录
                    <ArrowRight size={15} />
                  </Link>
                </div>
                <div className="recent-row">
                  {inProgress
                    .filter((i) => i.item_id !== pick?.item_id)
                    .slice(0, 3)
                    .map((i) => (
                      <Link key={i.item_id} to={"/reader/book/" + i.item_id}>
                        <AudioLines size={21} className="text-[var(--accent)]" />
                        <div className="min-w-0 flex-1">
                          <h3 className="truncate text-sm font-semibold">{i.title}</h3>
                          <p className="mt-1 text-xs tabular-nums text-[var(--ink-muted)]">
                            听至 {formatClock(i.position.book_ms)}
                          </p>
                        </div>
                        <ChevronRight size={16} className="text-[var(--ink-muted)]" />
                      </Link>
                    ))}
                </div>
              </section>
            )
          )}
          {shelf.length > 0 ? (
            <section aria-label={shelfTitle}>
              <div className="shelf-heading">
                <h2>{shelfTitle}</h2>
                <Link to="/reader/catalog" className="text-link">
                  全部 {data?.counts.readable_items.toLocaleString("zh-CN")} 本
                  <ArrowRight size={15} />
                </Link>
              </div>
              <div className="shelf-grid home-grid">
                {shelf.map(({ card, ...book }) => (
                  <BookCard
                    key={book.item_id}
                    book={book}
                    metaLines={[
                      "authors" in book && Array.isArray(book.authors)
                        ? book.authors.map((a) => a.name).join("、")
                        : card?.authors.join("、") || "",
                    ]}
                  />
                ))}
              </div>
            </section>
          ) : choosing || (home.loading && !home.data) || (fallback.loading && !fallback.data) ? (
            <ShelfLoading count={SHELF_SIZE} />
          ) : (
            !pick &&
            !error && (
              <EmptyState title="书库暂时是空的" icon={<BookOpen />}>
                {profile?.can_scan ? (
                  <Link className="text-link" to="/admin/jobs">
                    绑定目录并扫描
                    <ArrowRight size={15} />
                  </Link>
                ) : (
                  <p>新书入库后将在这里显示。</p>
                )}
              </EmptyState>
            )
          )}
          {data && data.continue_series.length > 0 && (
            <ShelfRail title="接着听同系列">
              {data.continue_series.map((book) => (
                <BookCard
                  key={book.series_id + book.item_id}
                  book={book}
                  metaLines={[book.series_name + " · 第 " + book.series_volume + " 卷"]}
                />
              ))}
            </ShelfRail>
          )}
        </>
      )}
    </div>
  );
}

function Spotlight({
  item,
  detail: { data: book, error, reload, update },
  onNext,
}: {
  item: Book | RecentItem;
  detail: ReturnType<typeof useAccountData<BookDetail>>;
  onNext?: () => void;
}) {
  const { site } = useApp();
  const player = usePlayer();
  const previousPlayback = useRef(site?.web_playback);
  useEffect(() => {
    // Re-read the book grant after a restriction is removed while Home is open.
    if (previousPlayback.current === false && site?.web_playback) reload();
    previousPlayback.current = site?.web_playback;
  }, [site?.web_playback, reload]);
  const preview = "preview" in item ? item.preview : undefined;
  const url = "/reader/book/" + item.item_id;
  const same =
    player.book?.item_id === item.item_id &&
    player.book.timeline.media_version_id === book?.timeline?.media_version_id;
  const pause = same && player.isPlaying;
  const unavailable = book && playbackBlock(book, site);
  const playable = book && !unavailable;
  const notice =
    site &&
    !site.maintenance &&
    !site.web_playback &&
    book?.availability === "available" &&
    book.timeline?.tracks?.length
      ? site.media_notice
      : undefined;
  const app =
    notice?.home_action === "app" &&
    (notice.open_url || notice.download_url || notice.ios_url || notice.android_url);
  const detailsButton = (
    <Link to={url} className="glass-button button-tinted button-md">
      <BookOpen size={16} />
      查看详情
    </Link>
  );
  const position = same ? player.position : "position" in item ? item.position : null;
  const matches = book
    ? position?.media_version_id === book.timeline?.media_version_id
    : preview?.version_matches;
  const current = position && matches ? position.book_ms : 0;
  const total =
    book?.timeline?.duration_ms ??
    preview?.duration_ms ??
    ("duration_ms" in item ? item.duration_ms : null) ??
    0;
  const resume = current > 0 && current < total;
  const authors =
    book?.authors.map((a) => a.name).join("、") ||
    ("card" in item ? item.card?.authors.join("、") : undefined);
  const narrators = book?.narrators.map((a) => a.name).join("、");
  return (
    <section className="spotlight" data-glint="">
      <Waveform />
      <span className="sound-disc" aria-hidden="true" />
      <Link to={url} className="spot-cover" aria-label={"查看" + item.title}>
        <BookCover
          url={book?.cover?.url ?? preview?.cover_url ?? ("cover" in item ? item.cover?.url : null)}
          title={item.title}
          size="lg"
          priority
        />
      </Link>
      <div className="spot-summary">
        <div className="spot-edition">
          <span className="edition-mark" />
          <span className="truncate">
            {notice ? (resume ? "最近收听" : "推荐书目") : resume ? "继续收听" : "随便听听"}
          </span>
          {onNext && (
            <button type="button" onClick={onNext} title="换一本" aria-label="换一本">
              <Repeat2 size={16} />
              <span>换一本</span>
            </button>
          )}
        </div>
        <h2 aria-live="polite" title={item.title}>
          <Link to={url}>{book?.title ?? item.title}</Link>
        </h2>
        <div className="spot-authors">
          {authors && <span title={authors}>{authors} 著</span>}
          {narrators && <span title={narrators}>{narrators} 演播</span>}
          {book && total >= 1000 && <span className="spot-time">{formatClock(total)}</span>}
          {unavailable === "暂无音频" && <span>暂无音频</span>}
        </div>
        {resume || (!book && !error && position && preview?.version_matches !== false) ? (
          <div className="spot-progress" aria-hidden={!resume || undefined}>
            <div>
              <span style={{ transform: `scaleX(${progressPercent(current, total) / 100})` }} />
            </div>
            <p>{resume ? `已听 ${formatClock(current)} / ${formatClock(total)}` : "确认收听位置…"}</p>
          </div>
        ) : book?.description ? (
          <SynopsisPreview text={book.description} />
        ) : null}
        {error && (
          <button type="button" className="text-xs text-[var(--danger)]" onClick={reload}>
            书目信息加载失败，点击重试
          </button>
        )}
      </div>
      <div className="spot-actions">
        {!book && !error ? (
          <GlassButton variant="tinted" loading pendingLabel="读取中">
            读取书目
          </GlassButton>
        ) : playable ? (
          <GlassButton
            variant="tinted"
            loading={same && player.isBusy}
            onClick={() => (same ? player.togglePlay() : player.playBook(book))}
          >
            {pause ? <Pause size={15} fill="currentColor" /> : <Play size={15} fill="currentColor" />}
            {pause ? "暂停播放" : resume ? "继续收听" : "开始收听"}
          </GlassButton>
        ) : app && notice ? (
          <ReaderAppLinks notice={notice} itemId={item.item_id} primaryOnly fallback={detailsButton} />
        ) : (
          detailsButton
        )}
        {book && (
          <FavoriteButton
            book={book}
            compact
            onChange={(favorite) => update((value) => withBookFavorite(value, favorite))}
          />
        )}
      </div>
    </section>
  );
}

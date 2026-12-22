import { RemoveRecords } from "@/components/RemoveRecords";
import { useListeningRefresh } from "@/hooks/useListeningRefresh";
import { useState } from "react";
import { Link, Navigate, useSearchParams } from "react-router";
import {
  ArrowDown,
  ArrowRight,
  ArrowUp,
  AudioLines,
  BookOpen,
  Check,
  Edit3,
  Heart,
  History,
  ListOrdered,
  Play,
  Plus,
  Search,
  Trash2,
  X,
} from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { usePlayerControls } from "@/contexts/PlayerContext";
import { useToast } from "@/contexts/ToastContext";
import { useAccountData } from "@/hooks/useAccountData";
import { ApiError, describeError } from "@/lib/api";
import { publicAsset } from "@/lib/assets";
import { formatClock, formatMonthDay } from "@/lib/format";
import { playbackBlock } from "@/lib/books";
import { AudioFavorites, PlayAllFavorites, trackFavoritesLink } from "@/components/book/AudioFavorites";
import { listPlayback } from "@/lib/listPlayback";
import { trackLabel } from "@/lib/trackFavorites";
import { entryKey, isNamedList, listGroups, listSize, nextPlayable, saveCollection, type Collections, type NamedList } from "@/lib/collections";
import type { Book, BookDetail, CollectionEntry, Page, RecentItem } from "@/lib/types";
import { BookCover, GlassButton, GlassCard, GlassInput, GlassModal } from "@/components/glass";
import { EmptyState, LoadError } from "@/components/ReaderState";
import { BookCard, ShelfLoading } from "@/components/BookCard";
import { SelectionLens } from "@/components/glass/SelectionLens";
import { CursorPager } from "@/components/CursorPager";
import { Pager } from "@/components/Pager";
import { AddBooks } from "@/components/book/AddBooks";
import { NewList } from "@/components/book/CollectionPicker";
import "@/styles/collections.css";

const categories = [
  { id: "favorites", label: "收藏", Icon: Heart },
  { id: "lists", label: "书单", Icon: ListOrdered },
  { id: "recent", label: "最近收听", Icon: History },
];

export function CollectionsPage() {
  const { site } = useApp();
  const [params, setParams] = useSearchParams();
  const tab = categories.find((c) => c.id === params.get("tab"))?.id || "favorites";
  const tracks = tab === "favorites" && params.get("type") === "tracks";
  const lists = useAccountData<Collections>(
    tab === "lists" ? "/me/collections?summary=true&named_only=true&include_tracks=true" : null,
  );
  const named = lists.data?.items.filter(isNamedList) || [];
  const selectedId = (named.find((row) => row.collection_id === params.get("list")) || named[0])?.collection_id;
  const details = useAccountData<Collections>(
    selectedId ? "/me/collections?preview=true&include_tracks=true&collection_id=" + selectedId : null,
  );
  const detail = details.data?.items.find((row) => row.collection_id === selectedId);
  const selected = detail && isNamedList(detail) ? detail : undefined;
  const reload = () => {
    lists.reload();
    details.reload();
  };
  const [creating, setCreating] = useState(false);
  if (params.get("tab") === "queue") return <Navigate replace to="?tab=lists" />;
  if (tracks && site && !site.track_favorites) return <Navigate replace to="?tab=favorites" />;
  return (
    <div className="collection-page">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h1 className="page-heading">收藏与书单</h1>
        {tracks && site?.track_favorites && (
          <PlayAllFavorites albumId={params.get("album") || undefined} />
        )}
        {tab === "favorites" && !tracks && (
          <Link className="text-link px-2" to="/reader/search">
            <Search size={16} />
            找书
          </Link>
        )}
        {tab === "lists" && lists.data && named.length > 0 && (
          <GlassButton variant="tinted" onClick={() => setCreating(true)}>
            <Plus size={16} />
            新建书单
          </GlassButton>
        )}
      </div>
      <nav className="collection-nav" aria-label="我的收藏">
        {categories.map(({ id, label, Icon }) => (
          <Link to={"?tab=" + id} key={id} aria-current={tab === id ? "page" : undefined}>
            <Icon size={16} />
            {label}
          </Link>
        ))}
      </nav>
      {tab === "favorites" ? (
        site?.track_favorites ? <Favorites tracks={tracks} /> : <FavoriteAlbums />
      ) : tab === "recent" ? (
        <Recent />
      ) : (
        <>
          {lists.error && <LoadError message={lists.error} retry={lists.reload} />}
          {details.error && <LoadError message={details.error} retry={reload} />}
          {((lists.loading && !lists.data) || (details.loading && !details.data)) && <Loading />}
          {details.data && !details.error && !selected && (
            <LoadError message="这份书单已变更，请刷新列表。" retry={reload} />
          )}
          {lists.data && !named.length && (
            <EmptyState title="还没有书单" icon={<ListOrdered size={22} />}>
              <p>创建书单后，可以加入整本专辑或单集，调整顺序并连续播放。</p>
              <GlassButton variant="tinted" onClick={() => setCreating(true)}>
                创建第一份书单
              </GlassButton>
            </EmptyState>
          )}
          {selected && (
            <div className="collection-manager">
              <nav className="list-index glass-scroll" aria-label="选择书单">
                {named.map((item) => (
                  <Link
                    key={item.collection_id}
                    aria-current={selected.collection_id === item.collection_id ? "page" : undefined}
                    to={"?tab=lists&list=" + item.collection_id}
                  >
                    <span className="min-w-0 flex-1 truncate" title={item.name}>
                      {item.name}
                    </span>
                    <span className="text-xs tabular-nums">{listSize(item)}</span>
                  </Link>
                ))}
              </nav>
              <ListEditor
                list={selected}
                key={selected.collection_id}
                busy={lists.loading || details.loading}
                reload={reload}
                onDelete={() => {
                  lists.reload();
                  setParams({ tab: "lists" }, { replace: true });
                }}
              />
            </div>
          )}
        </>
      )}
      <GlassModal open={creating} onClose={() => setCreating(false)} title="创建书单" size="sm">
        <NewList
          onCreated={(list) => {
            setCreating(false);
            lists.reload();
            setParams({ tab: "lists", list });
          }}
        />
      </GlassModal>
    </div>
  );
}

function Loading() {
  return (
    <div role="status" className="h-52 animate-pulse rounded-2xl bg-[var(--glass-border-subtle)]">
      <span className="sr-only">正在加载…</span>
    </div>
  );
}

function Browse() {
  return (
    <Link className="text-link" to="/reader/catalog">
      浏览书架
      <ArrowRight size={15} />
    </Link>
  );
}

function usePagePath(path: string, extra?: Record<string, string>) {
  const [search] = useSearchParams();
  const params = new URLSearchParams({ limit: "24", include_total: "true", ...extra });
  const cursor = search.get("page");
  if (cursor && cursor.length <= 1024) params.set("cursor", cursor);
  return path + "?" + params;
}

function FavoriteSuggestions({ onChange }: { onChange: () => void }) {
  const { data, error, loading, reload } = useAccountData<Page<Book>>("/items?cards=true&limit=6&sort=title");
  return (
    <section className="space-y-5">
      <div className="collection-intro">
        <Heart size={20} aria-hidden="true" />
        <div>
          <h2 className="font-semibold">还没有收藏专辑</h2>
          <p className="mt-1 text-[.8125rem] text-[var(--ink-secondary)]">
            点击专辑详情页的爱心，收藏整张专辑。
          </p>
        </div>
      </div>
      {error && <LoadError message={error} retry={reload} />}
      {loading && !data && <ShelfLoading />}
      {data && (
        <>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <h2 className="text-lg font-semibold">从书架挑选</h2>
            <Browse />
          </div>
          {data.items.length ? (
            <div className="shelf-grid">
              {data.items.map((book) => (
                <BookCard key={book.item_id} book={book} onFavorite={onChange} />
              ))}
            </div>
          ) : (
            <p className="text-sm text-[var(--ink-muted)]">暂时没有可收藏的书目。</p>
          )}
        </>
      )}
    </section>
  );
}

function Favorites({ tracks }: { tracks: boolean }) {
  const [params] = useSearchParams();
  const albumId = params.get("album") || undefined;
  const all = !albumId && params.get("view") === "all";
  const grouped = !all && !albumId;
  const path = usePagePath(
    grouped ? "/me/track-favorites/albums" : "/me/track-favorites",
    albumId ? { item_id: albumId } : undefined,
  );
  return (
    <>
      <div className="favorite-switches">
        <nav className="choice-strip" aria-label="收藏分类">
          <SelectionLens variant="tabs" value={Number(tracks)} />
          <Link to="?tab=favorites" aria-current={!tracks ? "page" : undefined}>
            <BookOpen size={16} /> 专辑
          </Link>
          <Link to={trackFavoritesLink} aria-current={tracks ? "page" : undefined}>
            <AudioLines size={16} /> 音频
          </Link>
        </nav>
        {tracks && (
          <nav className="audio-views" aria-label="音频分类">
            <Link to={trackFavoritesLink} aria-current={!all ? "page" : undefined}>按专辑</Link>
            <Link to={trackFavoritesLink + "&view=all"} aria-current={all ? "page" : undefined}>全部音频</Link>
          </nav>
        )}
      </div>
      {tracks ? <AudioFavorites path={path} grouped={grouped} albumId={albumId} /> : <FavoriteAlbums />}
    </>
  );
}

function FavoriteAlbums() {
  const [params] = useSearchParams();
  const { data, loading, error, reload, update } = useAccountData<Page<{ item: Book; added_at: string }>>(
    usePagePath("/me/shelf", { cards: "true", recent: "true" }),
  );
  return (
    <>
      {error && <LoadError message={error} retry={reload} />}
      {!data && loading && <ShelfLoading />}
      {data &&
        !data.items.length &&
        (params.get("page") ? <p>这一页的收藏已移除。</p> : <FavoriteSuggestions onChange={reload} />)}
      {!!data?.items.length && (
        <div className="shelf-grid">
          <h2 className="sr-only">已收藏的专辑</h2>
          {data.items.map(({ item, added_at }) => (
            <BookCard
              key={item.item_id}
              book={item}
              metaLines={[formatMonthDay(added_at) + " 收藏"]}
              onFavorite={(saved) => {
                if (!saved) update((page) => ({
                  ...page,
                  items: page.items.filter((row) => row.item.item_id !== item.item_id),
                }));
                // Refill the trailing row only when another page exists.
                if (saved || data.next_cursor) reload();
              }}
            />
          ))}
        </div>
      )}
      <CursorPager data={data} busy={loading} />
    </>
  );
}

function Recent() {
  const [params, setParams] = useSearchParams();
  const done = params.get("finished") === "1";
  const shelf = done ? "completed" : "in_progress";
  const { accountRequest, site } = useApp();
  const url = usePagePath(
    done ? "/items" : "/me/continue",
    done ? { cards: "true", listening: "completed_history", sort: "title" } : { preview: "true" },
  );
  const { data, loading, error, reload } = useAccountData<Page<Book | RecentItem>>(url);
  useListeningRefresh(reload);
  const items = data?.items || [];
  const status = done ? "已听完" : "在听";
  function removed(all = false) {
    if (params.get("page") && (all || (items.length === 1 && !data?.next_cursor))) {
      const next = new URLSearchParams(params);
      next.delete("page");
      setParams(next, { replace: true });
    }
    reload();
  }
  function remove(row: Book | RecentItem) {
    const revision = "position" in row ? row.revision : row.card?.completion_revision;
    if (revision == null) return null;
    return (
      <RemoveRecords
        title={"移除" + status + "记录"}
        label={"移除《" + row.title + "》的" + status + "记录"}
        disabled={loading}
        remove={() =>
          accountRequest("/me/recent/" + row.item_id + "?shelf=" + shelf + "&revision=" + revision, "DELETE")
        }
        onRemoved={() => removed()}
      >
        将《{row.title}》从「{status}」移除？保留收听进度、书签、听完标记和收听统计。
      </RemoveRecords>
    );
  }
  return (
    <>
      <div className="flex flex-wrap items-center justify-between gap-2">
        <nav className="choice-strip min-w-[min(100%,11rem)] max-w-sm flex-1" aria-label="收听状态">
          <SelectionLens variant="tabs" value={Number(done)} />
          <Link to="?tab=recent" aria-current={!done ? "page" : undefined}>
            在听
          </Link>
          <Link to="?tab=recent&finished=1" aria-current={done ? "page" : undefined}>
            已听完
          </Link>
        </nav>
        <RemoveRecords
          label={"清理" + status + "记录"}
          text="清理"
          title={"清理" + status + "记录"}
          cleanup={{ path: "/me/recent/cleanup", scope: { shelf } }}
          disabled={loading || !items.length || !!error}
          onRemoved={() => removed(true)}
        >
          清理「{status}」列表中的全部记录，包括其他页。收听进度、书签、听完标记和统计均保留。
        </RemoveRecords>
      </div>
      {error && <LoadError message={error} retry={reload} />}
      {!data && loading && <Loading />}
      {done && data && !items.length && (
        <EmptyState title="暂无已听完记录" icon={<Check size={22} />}>
          <p>在书目详情中标记听完，就能在这里找到。</p>
          <Browse />
        </EmptyState>
      )}
      {!done && data && !items.length && <RecentIntro />}
      {!!items.length && (
        <GlassCard className="mx-auto w-full max-w-4xl">
          <h2 className="sr-only">{done ? "已听完的书" : "正在收听的书"}</h2>
          <ol className="list-entries recent-entries">
            {items.map((row) => (
              <li key={row.item_id}>
                {"position" in row ? (
                  <>
                    <EntryLink item={row} progress={row.position.book_ms} />
                    {site?.web_playback && !site.maintenance && row.preview?.playable !== false && (
                      <StartListening item={row} />
                    )}
                  </>
                ) : (
                  <BookCard book={row} layout="list" className="min-w-0 flex-1" />
                )}
                {remove(row)}
              </li>
            ))}
          </ol>
        </GlassCard>
      )}
      <CursorPager data={data} busy={loading} />
    </>
  );
}

function RecentIntro() {
  return (
    <section className="listening-intro">
      <picture aria-hidden="true">
        <source
          media="(max-width: 700px)"
          type="image/avif"
          srcSet={publicAsset("images/listening-small.avif")}
        />
        <source media="(max-width: 700px)" srcSet={publicAsset("images/listening-small.webp")} />
        <source type="image/avif" srcSet={publicAsset("images/listening.avif")} />
        <img src={publicAsset("images/listening.webp")} loading="lazy" decoding="async" alt="" />
      </picture>
      <div>
        <h2>还没有可续听的书</h2>
        <p>正在听的书会自动出现在这里。</p>
        <Link to="/reader/catalog" className="glass-button button-tinted button-md">
          浏览书架 <ArrowRight size={16} aria-hidden="true" />
        </Link>
      </div>
    </section>
  );
}

function EntryLink({ item, progress }: { item: CollectionEntry; progress?: number }) {
  const { preview } = item;
  const duration = preview?.duration_ms ? formatClock(preview.duration_ms) : "";
  const label =
    item.track_current === false
      ? "音频已更换，请重新选集"
      : preview && !preview.has_audio
      ? "暂无音频"
      : preview && !preview.playable
        ? "暂不可播放"
        : preview?.version_matches === false
          ? "音频已更新"
          : progress != null
            ? "已听至 " + formatClock(progress) + (duration ? " / " + duration : "")
            : duration;
  return (
    <Link to={"/reader/book/" + item.item_id} title={item.title} className="entry-book">
      <BookCover title={item.title} url={preview?.cover_url} size="xs" />
      <span className="min-w-0 flex-1">
        <span className="line-clamp-2">{item.track ? trackLabel(item.track) : item.title}</span>
        {item.track && (
          <span className="mt-1 block truncate text-xs font-normal text-[var(--ink-secondary)]" title={item.title}>
            {item.title}
          </span>
        )}
        {label && (
          <span className="mt-1 block text-xs font-normal tabular-nums text-[var(--ink-muted)]">
            {item.track?.label && item.track.label.replace(/\s/g, "") !== "第" + item.track.ordinal + "集" && item.track_current !== false ? "第 " + item.track.ordinal + " 集 · " : ""}{label}
          </span>
        )}
      </span>
    </Link>
  );
}

function StartListening({ item, list, compact }: { item: CollectionEntry; list?: NamedList; compact?: boolean }) {
  const { accountRequest, site } = useApp();
  const { playBook, setExpanded } = usePlayerControls();
  const { notify } = useToast();
  const [busy, setBusy] = useState(false);
  const start = async () => {
    if (busy) return;
    setBusy(true);
    try {
      const book = await accountRequest<BookDetail>("/items/" + item.item_id);
      const reason = playbackBlock(book, site);
      if (reason) {
        notify(reason, "info");
        return;
      }
      playBook(book, undefined, list ? listPlayback(list, item, book) : undefined);
      setExpanded(true);
    } catch (e) {
      notify(describeError(e), "error");
    } finally {
      setBusy(false);
    }
  };
  if (compact) return (
    <GlassButton variant="ghost" size="icon" onClick={start} loading={busy}
      aria-label={"从这里播放 · " + (item.track ? trackLabel(item.track) : item.title)} title="从这里播放">
      <Play size={15} fill="currentColor" />
    </GlassButton>
  );
  return (
    <GlassButton variant={list ? "tinted" : "glass"} size="sm" onClick={start} loading={busy}>
      <Play size={14} fill="currentColor" />
      {list ? "顺序播放" : "继续收听"}
    </GlassButton>
  );
}

function ListEditor({
  list,
  busy,
  reload,
  onDelete,
}: {
  list: NamedList;
  busy: boolean;
  reload: () => void;
  onDelete: () => void;
}) {
  const { accountRequest, site } = useApp();
  const { notify } = useToast();
  const [name, setName] = useState(list.name);
  const [dialog, setDialog] = useState<"rename" | "delete" | CollectionEntry>();
  const [saving, setSaving] = useState(false);
  const [adding, setAdding] = useState(false);
  const first = nextPlayable(list.items);
  const skipped = list.items.filter((row) => row.preview?.playable === false).length;
  const title = list.name;
  const disabled = busy || saving;
  const mutate = async (task: () => Promise<unknown>, message: string, deleting = false) => {
    if (disabled) return;
    setSaving(true);
    try {
      await task();
      setDialog(undefined);
      if (deleting) onDelete();
      else reload();
      notify(message, "success");
    } catch (e) {
      if (e instanceof ApiError && (e.code === "REVISION_MISMATCH" || e.status === 404)) {
        notify("书单已在其他设备更新，已重新加载", "info");
        setDialog(undefined);
        reload();
      } else notify(describeError(e), "error");
    } finally {
      setSaving(false);
    }
  };
  const ids = list.items.map(entryKey);
  const groups = listGroups(list.items);
  const heads = new Map(groups.map((group, index) => [entryKey(group[0]), index]));
  const [requestedPage, setPage] = useState(0);
  const pageSize = 50;
  const last = Math.max(0, Math.ceil(ids.length / pageSize) - 1);
  const page = Math.min(requestedPage, last);
  const offset = page * pageSize;
  const move = (from: number, to: number) => {
    const next = groups.slice();
    next.splice(to, 0, ...next.splice(from, 1));
    void mutate(async () => {
      const ordered = next.flat().map(entryKey);
      await saveCollection(accountRequest, list, ordered);
      setPage(Math.floor(ordered.indexOf(entryKey(groups[from][0])) / pageSize));
    }, "顺序已保存");
  };
  const rename = () => {
    if (!name.trim() || name.trim() === list.name) return;
    void mutate(() => saveCollection(accountRequest, list, ids, name.trim()), "书单已重命名");
  };
  const remove = () => {
    if (dialog === "delete") {
      void mutate(
        () =>
          accountRequest(
            "/me/collections/" + list.collection_id + "?expected_revision=" + list.revision +
              (list.track_count !== undefined ? "&include_tracks=true" : ""),
            "DELETE",
          ),
        "书单已删除",
        true,
      );
    } else if (typeof dialog === "object") {
      void mutate(
        () =>
          saveCollection(
            accountRequest,
            list,
            ids.filter((id) => id !== entryKey(dialog)),
          ),
        "已从书单移除",
      );
    }
  };
  return (
    <GlassCard className="mx-auto w-full max-w-4xl space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="min-w-0">
          <h2 className="text-lg font-semibold">{title}</h2>
          <p className="mt-1 text-[.8125rem] text-[var(--ink-muted)]">
            共 {listSize(list)}{groups.length < ids.length && " · 同专辑按集序排列"}
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-1">
          <GlassButton
            variant="ghost"
            size="sm"
            disabled={disabled}
            onClick={() => {
              setName(title);
              setDialog("rename");
            }}
          >
            <Edit3 size={15} />
            重命名
          </GlassButton>
          <GlassButton
            variant="ghost"
            size="icon"
            className="text-[var(--danger)]"
            disabled={disabled}
            aria-label="删除书单"
            title="删除书单"
            onClick={() => setDialog("delete")}
          >
            <Trash2 size={16} />
          </GlassButton>
        </div>
      </div>
      {list.items.length ? (
        <>
          <div className="flex flex-wrap items-center gap-2">
            {site?.web_playback && !site.maintenance && first && (
              <StartListening item={first} list={list} />
            )}
            <GlassButton size="sm" onClick={() => setAdding(true)} disabled={disabled}>
              <Plus size={16} />
              添加书目
            </GlassButton>
            {!!skipped && (
              <p className="text-xs text-[var(--ink-muted)]">
                {first ? "连播会跳过 " + skipped + " 项暂不可播放的内容" : "暂无可播放的音频"}
              </p>
            )}
          </div>
          <Pager
            label="书单翻页"
            busy={disabled}
            current={page + 1}
            total={last + 1}
            first={page > 1 ? () => setPage(0) : undefined}
            previous={page ? () => setPage(page - 1) : undefined}
            next={page < last ? () => setPage(page + 1) : undefined}
          />
          <ol className="list-entries" start={offset + 1}>
            {list.items.slice(offset, offset + pageSize).map((row, index) => {
              const i = offset + index;
              const group = heads.get(entryKey(row));
              return (
                <li key={entryKey(row)}>
                  <span className="list-number">{String(i + 1).padStart(2, "0")}</span>
                  <EntryLink item={row} />
                  <div className="entry-buttons">
                    {site?.web_playback && !site.maintenance && row.preview?.playable !== false && row.track_current !== false && (
                      <StartListening item={row} list={list} compact />
                    )}
                    {group !== undefined && groups.length > 1 && (
                      <>
                        <GlassButton
                          variant="ghost"
                          size="icon"
                          aria-label={"上移《" + row.title + "》" + (row.track ? "的选集" : "")}
                          title={row.track ? "上移专辑选集" : "上移"}
                          disabled={disabled || group === 0}
                          onClick={() => move(group, group - 1)}
                        >
                          <ArrowUp size={16} />
                        </GlassButton>
                        <GlassButton
                          variant="ghost"
                          size="icon"
                          aria-label={"下移《" + row.title + "》" + (row.track ? "的选集" : "")}
                          title={row.track ? "下移专辑选集" : "下移"}
                          disabled={disabled || group === groups.length - 1}
                          onClick={() => move(group, group + 1)}
                        >
                          <ArrowDown size={16} />
                        </GlassButton>
                      </>
                    )}
                    <GlassButton
                      variant="ghost"
                      size="icon"
                      aria-label={"移除《" + (row.track ? trackLabel(row.track) : row.title) + "》"}
                      title="移除"
                      disabled={disabled}
                      onClick={() => setDialog(row)}
                    >
                      <X size={16} />
                    </GlassButton>
                  </div>
                </li>
              );
            })}
          </ol>
        </>
      ) : (
        <EmptyState title="这份书单还是空的" icon={<ListOrdered size={22} />}>
          <p>先选择专辑，再勾选单集或选择整本。</p>
          <GlassButton variant="tinted" onClick={() => setAdding(true)} disabled={disabled}>
            <Plus size={16} />
            添加书目
          </GlassButton>
        </EmptyState>
      )}
      {adding && (
        <AddBooks
          list={list}
          onClose={() => setAdding(false)}
          onSaved={() => {
            setAdding(false);
            reload();
          }}
        />
      )}
      <GlassModal
        open={!!dialog}
        size="sm"
        onClose={() => setDialog(undefined)}
        title={dialog === "rename" ? "重命名书单" : dialog === "delete" ? "删除书单" : "移除书目"}
        footer={
          <>
            <GlassButton disabled={saving} onClick={() => setDialog(undefined)}>
              取消
            </GlassButton>
            {dialog === "rename" ? (
              <GlassButton
                variant="tinted"
                form="rename-list"
                type="submit"
                disabled={!name.trim() || name.trim() === list.name}
                loading={saving}
              >
                <Check size={16} />
                保存
              </GlassButton>
            ) : (
              <GlassButton variant="danger" loading={saving} onClick={remove}>
                {dialog === "delete" ? "确认删除" : "确认移除"}
              </GlassButton>
            )}
          </>
        }
      >
        {dialog === "rename" ? (
          <form
            id="rename-list"
            onSubmit={(e) => {
              e.preventDefault();
              rename();
            }}
          >
            <GlassInput
              label="书单名称"
              maxLength={100}
              required
              value={name}
              onChange={(e) => setName(e.target.value)}
            />
          </form>
        ) : dialog === "delete" ? (
          <p>删除书单“{title}”后无法恢复。书库和收藏里的书会保留。</p>
        ) : (
          typeof dialog === "object" && (
            <p>
              将《{dialog.track ? trackLabel(dialog.track) : dialog.title}》从“{title}”中移除？
            </p>
          )
        )}
      </GlassModal>
    </GlassCard>
  );
}

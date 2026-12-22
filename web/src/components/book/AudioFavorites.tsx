import { useEffect, useRef, useState } from "react";
import { Link } from "react-router";
import { ArrowLeft, AudioLines, ChevronRight, Play } from "lucide-react";
import { CursorPager } from "@/components/CursorPager";
import { BookCover, GlassButton, GlassCard } from "@/components/glass";
import { EmptyState, LoadError } from "@/components/ReaderState";
import { useApp } from "@/contexts/AppContext";
import { usePlayerControls } from "@/contexts/PlayerContext";
import { useToast } from "@/contexts/ToastContext";
import { useAccountData } from "@/hooks/useAccountData";
import { useTrackFavoriteChanges } from "@/hooks/useTrackFavorites";
import { describeError } from "@/lib/api";
import { formatClock, formatMonthDay } from "@/lib/format";
import { trackLabel, type TrackFavorite, type TrackFavoriteAlbum } from "@/lib/trackFavorites";
import type { Page } from "@/lib/types";
import { TrackFavoriteButton } from "./FavoriteButton";

export const trackFavoritesLink = "?tab=favorites&type=tracks";
const albumLink = (id: string) => trackFavoritesLink + "&album=" + encodeURIComponent(id);

function usePlayFavorites(albumId?: string) {
  const { playFavorites } = usePlayerControls();
  const { notify } = useToast();
  const pending = useRef<AbortController | null>(null);
  const [starting, setStarting] = useState<string>();
  useEffect(() => () => pending.current?.abort(), [albumId]);

  async function play(trackId?: string) {
    pending.current?.abort();
    const controller = new AbortController();
    pending.current = controller;
    setStarting(trackId ?? "all");
    try {
      await playFavorites(controller.signal, albumId, trackId);
    } catch (error) {
      if (!controller.signal.aborted && !(error instanceof DOMException && error.name === "AbortError"))
        notify(describeError(error), "error");
    } finally {
      if (pending.current === controller) {
        pending.current = null;
        setStarting(undefined);
      }
    }
  }
  return { play, starting };
}

export function PlayAllFavorites({ albumId }: { albumId?: string }) {
  const { play, starting } = usePlayFavorites(albumId);
  const { site } = useApp();
  return (
    <GlassButton
      variant="tinted"
      loading={!!starting}
      disabled={!site?.web_playback || site.maintenance}
      title={albumId ? "播放这张专辑里收藏的音频" : "播放所有收藏的音频"}
      onClick={() => play()}
    >
      <Play size={15} fill="currentColor" />
      全部播放
    </GlassButton>
  );
}

export function AudioFavorites({
  path,
  grouped,
  albumId,
}: {
  path: string;
  grouped: boolean;
  albumId?: string;
}) {
  return grouped ? <AudioAlbums path={path} /> : <FavoriteTracks path={path} albumId={albumId} />;
}

function AudioEmpty({ inAlbum = false }: { inAlbum?: boolean }) {
  return (
    <EmptyState title={inAlbum ? "这张专辑下没有收藏的音频" : "还没有收藏音频"} icon={<AudioLines size={22} />}>
      <p>播放时点击播放器里的爱心，收藏正在收听的音频。</p>
      <Link className="text-link" to={inAlbum ? trackFavoritesLink : "/reader/catalog"}>
        {inAlbum ? "返回专辑分组" : "浏览书架"}
        <ChevronRight size={15} />
      </Link>
    </EmptyState>
  );
}

function AudioAlbums({ path }: { path: string }) {
  const { data, loading, error, reload } = useAccountData<Page<TrackFavoriteAlbum>>(path);
  useTrackFavoriteChanges(reload, reload);
  return (
    <>
      {error && <LoadError message={error} retry={reload} />}
      {!data && loading && <p role="status">正在读取音频收藏…</p>}
      {data && !data.items.length && !loading && <AudioEmpty />}
      {!!data?.items.length && (
        <ul aria-label="按专辑查看收藏的音频" className="track-albums">
          {data.items.map(({ item, track_count }) => (
            <li key={item.item_id}>
              <Link className="glass-surface glass-interactive" to={albumLink(item.item_id)}>
                <BookCover title={item.title} url={item.cover?.url} size="sm" />
                <div className="min-w-0 flex-1">
                  <h2 title={item.title}>{item.title}</h2>
                  <span>已收藏 {track_count} 条音频</span>
                </div>
                <ChevronRight size={18} aria-hidden="true" />
              </Link>
            </li>
          ))}
        </ul>
      )}
      <CursorPager data={data} busy={loading} />
    </>
  );
}

function FavoriteTracks({ path, albumId }: { path: string; albumId?: string }) {
  const { data, loading, error, reload, update } = useAccountData<Page<TrackFavorite>>(path);
  const album = albumId ? data?.items[0]?.item : undefined;
  const { site } = useApp();
  const { play, starting } = usePlayFavorites(albumId);
  useTrackFavoriteChanges(reload, ({ itemId, trackId, saved }) => {
    if (albumId && albumId !== itemId) return;
    if (!saved) {
      update((page) => ({
        ...page,
        items: page.items.filter((entry) => entry.track.track_id !== trackId),
      }));
    }
    reload();
  });
  return (
    <>
      {error && <LoadError message={error} retry={reload} />}
      {!data && loading && <p role="status">正在读取音频收藏…</p>}
      {data && !data.items.length && !loading && <AudioEmpty inAlbum={!!albumId} />}
      {album && (
        <div className="track-album-heading">
          <Link to={trackFavoritesLink} aria-label="返回专辑分组" className="text-link">
            <ArrowLeft size={20} />
          </Link>
          <BookCover title={album.title} url={album.cover?.url} size="xs" />
          <h2 className="min-w-0 flex-1 truncate font-semibold" title={album.title}>{album.title}</h2>
          <Link to={"/reader/book/" + album.item_id} className="text-link">专辑详情</Link>
        </div>
      )}
      {!!data?.items.length && (
        <GlassCard className="track-favorites">
          <h2 className="sr-only">已收藏的音频</h2>
          <ol>
            {data.items.map((entry) => {
              const { item, track, media_version_id, added_at } = entry;
              const label = trackLabel(track);
              const stale = media_version_id !== item.media_version_id;
              const blocked = stale
                ? "旧版音频"
                : !entry.playable || !site?.web_playback || site.maintenance
                  ? "暂不可播放"
                  : "";
              const busy = starting === track.track_id;
              const to = albumLink(item.item_id);
              return (
                <li key={track.track_id}>
                  {!albumId && (
                    <Link to={to} aria-label={"查看《" + item.title + "》下收藏的音频"}>
                      <BookCover title={item.title} url={item.cover?.url} size="sm" />
                    </Link>
                  )}
                  <div className="min-w-0 flex-1">
                    <button
                      type="button"
                      className="track-title"
                      title={label}
                      disabled={!!blocked || busy}
                      onClick={() => play(track.track_id)}
                    >
                      {label}
                    </button>
                    <div className="track-meta">
                      {!albumId && <Link to={to} title={item.title}>{item.title}</Link>}
                      <span>{blocked || formatClock(track.duration_ms)}</span>
                      <span className={albumId ? "" : "track-added"}>{formatMonthDay(added_at)} 收藏</span>
                    </div>
                  </div>
                  <GlassButton
                    size="icon"
                    variant="tinted"
                    aria-label={"播放音频《" + label + "》"}
                    disabled={!!blocked}
                    loading={busy}
                    onClick={() => play(track.track_id)}
                  >
                    <Play size={16} fill="currentColor" />
                  </GlassButton>
                  <TrackFavoriteButton
                    itemId={item.item_id}
                    version={media_version_id}
                    trackId={track.track_id}
                    title={label}
                    saved
                  />
                </li>
              );
            })}
          </ol>
        </GlassCard>
      )}
      <CursorPager data={data} busy={loading} />
    </>
  );
}

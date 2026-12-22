import { checkAbort } from "./abort.ts";
import { ApiError } from "./api.ts";
import { playbackBlock } from "./books.ts";
import { favoriteTrackStart, trackLabel, type FavoriteTracks, type TrackFavorite } from "./trackFavorites.ts";
import type { AccountRequestFn, BookDetail, Chapter, Page, SiteInfo, Timeline, Track } from "./types";

export interface FavoriteAudio {
  itemId: string;
  album: string;
  version: string;
  track: Track;
}

export interface FavoriteOrder {
  // A list can use bounded audio playback without changing the reader's hearts.
  list?: { id: string; keys: string[] };
  entries: FavoriteAudio[];
  index: number;
}

// Start at the first page even if the button was pressed on a later page.
// Keep only lightweight pointers: each album is authorized again at playback.
export async function loadFavoriteOrder(
  request: AccountRequestFn,
  signal: AbortSignal,
  albumId?: string,
  trackId?: string,
): Promise<FavoriteOrder> {
  const entries: FavoriteAudio[] = [];
  const cursors = new Set<string>();
  const seen = new Set<string>();
  const query = new URLSearchParams({ limit: "100" });
  if (albumId) query.set("item_id", albumId);
  for (;;) {
    checkAbort(signal);
    const page = await request<Page<TrackFavorite>>(
      "/me/track-favorites?" + query, "GET", undefined, undefined, signal,
    );
    checkAbort(signal);
    for (const { item, media_version_id, track, playable } of page.items) {
      if (
        !playable || item.availability !== "available" || item.card?.has_audio === false ||
        item.media_version_id !== media_version_id || track.duration_ms <= 0 ||
        (albumId && albumId !== item.item_id) || seen.has(track.track_id)
      ) continue;
      seen.add(track.track_id);
      entries.push({ itemId: item.item_id, album: item.title, version: media_version_id, track });
    }
    if (!page.next_cursor) break;
    if (cursors.has(page.next_cursor)) throw new Error("收藏列表已变化，请刷新后重试");
    cursors.add(page.next_cursor);
    query.set("cursor", page.next_cursor);
  }
  const index = trackId ? entries.findIndex((entry) => entry.track.track_id === trackId) : 0;
  if (index < 0) throw new Error("这条音频已移除或暂不可播放");
  if (!entries.length) throw new Error("没有可播放的收藏音频");
  return { entries, index };
}

export function favoriteChapter(order: FavoriteOrder): Chapter {
  const { track } = order.entries[order.index];
  return {
    chapter_id: track.track_id,
    title: trackLabel(track),
    start_ms: track.offset_ms,
    end_ms: track.offset_ms + track.duration_ms,
  };
}

// Seeks, system skips, decoder recovery and playback position updates use
// book time. The exact end of a track belongs to the following track.
export function favoritePosition(order: FavoriteOrder, ms: number) {
  const { track } = order.entries[order.index];
  return Math.max(track.offset_ms, Math.min(ms, track.offset_ms + track.duration_ms - 1));
}

export function matchesFavorite(entry: FavoriteAudio, timeline: Timeline | null) {
  return favoriteTrackStart({ track: entry.track, media_version_id: entry.version }, timeline) !== undefined;
}

// Recheck membership before each change of track. A single lookup can skip
// multiple removed tracks from an album, but is never reused on a later change.
export async function resolveFavorite(
  request: AccountRequestFn,
  signal: AbortSignal,
  site: SiteInfo | null | undefined,
  order: FavoriteOrder,
  direction: 1 | -1,
  cached: BookDetail | null,
  exact = false,
) {
  const { entries } = order;
  const albums = new Map<string, Set<string>>();
  for (let index = order.index; index >= 0 && index < entries.length; index += direction) {
    checkAbort(signal);
    if (exact && index !== order.index) break;
    const entry = entries[index];
    const { itemId, version } = entry;
    try {
      let saved = albums.get(itemId);
      if (!saved) {
        const result = await request<FavoriteTracks>(
          "/me/track-favorites/" + itemId, "GET", undefined, undefined, signal,
        );
        checkAbort(signal);
        saved = new Set(result.media_version_id === version ? result.track_ids : []);
        albums.set(itemId, saved);
      }
      if (!saved.has(entry.track.track_id)) continue;
      const detail = cached?.item_id === itemId && cached.media_version_id === version
        ? cached
        : await request<BookDetail>("/items/" + itemId, "GET", undefined, undefined, signal);
      checkAbort(signal);
      if (detail.item_id !== itemId || detail.media_version_id !== version || playbackBlock(detail, site)) {
        saved.clear();
        continue;
      }
      cached = detail;
      if (matchesFavorite(entry, detail.timeline)) return { detail, order: { entries, index } };
    } catch (error) {
      checkAbort(signal);
      if (!(error instanceof ApiError && [403, 404, 410].includes(error.status))) throw error;
      albums.set(itemId, new Set());
    }
  }
  return null;
}

// Only the directory uses cumulative queue time. No such value is sent to
// playback, bookmarks or progress synchronization.
export function favoriteDirectory(entries: FavoriteAudio[]): Chapter[] {
  let end = 0;
  return entries.map(({ track, album }) => {
    const start = end;
    end += track.duration_ms;
    return {
      chapter_id: track.track_id,
      title: trackLabel(track) + " · " + album,
      start_ms: start,
      end_ms: end,
    };
  });
}

import { BOOK_STATUS_LABELS } from "./format.ts";
import type { Book, BookDetail, Page, SiteInfo, Timeline } from "./types";

/** Detail records carry the flag directly and list records carry it on the card. */
export function withBookFavorite<T extends Book>(book: T, favorite: boolean): T {
  const card = book.card && book.card.favorite !== favorite;
  const detail = "favorite" in book && book.favorite !== favorite;
  if (!card && !detail) return book;
  return {
    ...book,
    ...(card && { card: { ...book.card, favorite } }),
    ...(detail && { favorite }),
  };
}

/** Reuse the same result and unchanged books when a different page owns the tile. */
export function withFavorite<T extends Page<Book>>(page: T, id: string, favorite: boolean): T {
  const index = page.items.findIndex((item) => item.item_id === id);
  const book = page.items[index];
  if (!book) return page;
  const updated = withBookFavorite(book, favorite);
  if (updated === book) return page;
  const items = page.items.slice();
  items[index] = updated;
  return { ...page, items };
}

export function playbackBlock(book: BookDetail, site?: SiteInfo | null) {
  if (site?.maintenance) return "站点维护中，暂时无法播放";
  if (!site) return "未能读取站点播放设置，请刷新后重试";
  if (book.availability === "processing") return "音频处理中";
  if (!book.media_version_id && !book.timeline?.tracks?.length) return "暂无音频";
  if (book.availability !== "available") return BOOK_STATUS_LABELS[book.status_reason] || "音频暂不可用";
  if (!book.timeline?.tracks?.length) return "暂无音频";
  if (!site.web_playback) return site.media_notice?.message || "本站暂未开放网页播放";
  if (!book.permissions.play) return "当前账号没有收听权限";
  return "";
}

export function progressPercent(ms: number, total: number) {
  return total > 0 ? Math.max(0, Math.min(100, (ms / total) * 100)) : 0;
}

/** Keep a useful index even when no embedded chapters are present. */
export function sections(timeline: Timeline) {
  if (timeline.chapters.length) return timeline.chapters;
  return (timeline.tracks || []).map((track) => ({
    chapter_id: track.track_id,
    title: track.label || "音轨 " + track.ordinal,
    start_ms: track.offset_ms,
    end_ms: track.offset_ms + track.duration_ms,
  }));
}

// The directory already has an ordinal column. Only shorten a matching,
// zero-padded filename prefix. Keep the original label for search and hover.
export function chapterTitle(title: string, ordinal: number) {
  const match = /^(0\d{1,7})[\s._、-]+(\S.*)$/u.exec(title);
  return match && Number(match[1]) === ordinal ? match[2] : title;
}

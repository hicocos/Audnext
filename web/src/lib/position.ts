import type { Chapter, Position, Timeline } from "./types";

// For a sorted timeline, return the first matching index or the array length.
function lowerBound<T>(items: readonly T[], reached: (item: T) => boolean) {
  let low = 0;
  let high = items.length;
  while (low < high) {
    const mid = Math.floor((low + high) / 2);
    if (reached(items[mid])) high = mid;
    else low = mid + 1;
  }
  return low;
}

// The API orders chapters by start time. Embedded chapters may overlap, so
// their end times alone are not ordered. A running maximum preserves the
// first matching chapter and is shared by the dock and both directories.
const chapterEnds = new WeakMap<readonly Chapter[], number[]>();
export function chapterIndexAt(chapters: readonly Chapter[], ms: number) {
  if (ms < 0 || !chapters.length) return -1;
  let ends = chapterEnds.get(chapters);
  if (!ends) {
    let end = 0;
    ends = chapters.map((chapter) => (end = Math.max(end, chapter.end_ms)));
    chapterEnds.set(chapters, ends);
  }
  const index = lowerBound(ends, (end) => end > ms);
  return index < chapters.length && chapters[index].start_ms <= ms ? index : -1;
}

/** The transport shows chapter time. Playback, bookmarks and sync use book time. */
export function chapterProgressAt(chapters: readonly Chapter[], bookMs: number, durationMs: number) {
  // Chapter intervals are half-open. At the book's end keep the last chapter at 100%.
  const index = chapterIndexAt(chapters, Math.min(bookMs, durationMs - 1));
  const chapter = index < 0 ? undefined : chapters[index];
  // Unmarked introductions and gaps still need a seekable timeline.
  const start = chapter?.start_ms ?? 0;
  const end = Math.min(chapter?.end_ms ?? durationMs, durationMs);
  return {
    chapter,
    elapsedMs: bookMs - start,
    durationMs: end - start,
    toBookMs(elapsedMs: number) {
      // Dragging to the right edge while paused must not select the next chapter.
      const last = end < durationMs ? end - 1 : end;
      return Math.max(start, Math.min(start + elapsedMs, last));
    },
  };
}

export function chapterTargetAt(chapters: readonly Chapter[], ms: number, direction: -1 | 1) {
  if (direction === 1) {
    const next = lowerBound(chapters, (ch) => ch.start_ms > ms + 100);
    return chapters[next]?.start_ms;
  }
  const current = lowerBound(chapters, (ch) => ch.start_ms >= ms - 1200);
  return chapters[current - 1]?.start_ms ?? 0;
}

export function positionAt(timeline: Timeline, ms: number): Position {
  if (!timeline.tracks?.length || !Number.isFinite(ms)) throw new Error("请先选择有效的音频位置");
  const book_ms = Math.max(0, Math.min(timeline.duration_ms, Math.round(ms)));
  const index = lowerBound(timeline.tracks, (track) => track.offset_ms + track.duration_ms > book_ms);
  const track = timeline.tracks[Math.min(index, timeline.tracks.length - 1)];
  return {
    media_version_id: timeline.media_version_id,
    track_id: track.track_id,
    track_ms: book_ms - track.offset_ms,
    book_ms,
  };
}

/** Sharing never forwards the current query, device or playback credentials.
 * The recipient still needs access and must explicitly choose to play. */
export function bookLink(
  page: Pick<Location, "origin" | "pathname">,
  itemId: string,
  position?: Position,
): string {
  const path = page.origin + page.pathname + "#/reader/book/" + encodeURIComponent(itemId);
  if (!position) return path;
  const query = new URLSearchParams({
    at_ms: String(position.book_ms),
    version: position.media_version_id,
  });
  return path + "?" + query;
}

export function sharedPosition(
  query: URLSearchParams,
  timeline: Timeline | null,
): number | null | "invalid" | "stale" {
  const raw = query.get("at_ms");
  if (raw === null) return null;
  if (!/^\d{1,16}$/.test(raw) || query.getAll("at_ms").length !== 1 || query.getAll("version").length !== 1)
    return "invalid";
  if (!timeline?.tracks?.length || query.get("version") !== timeline.media_version_id) return "stale";
  const ms = Number(raw);
  return Number.isSafeInteger(ms) && ms < timeline.duration_ms ? ms : "invalid";
}

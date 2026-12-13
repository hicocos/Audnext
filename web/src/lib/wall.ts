import type { Book } from "./types.ts";

export type Layout = "grid" | "list" | "wall";
export function readLayout(): Layout {
  try {
    const saved = localStorage.getItem("audnext:layout");
    if (saved === "list" || saved === "wall") return saved;
  } catch {
    // An embedded browser may block persistent storage.
  }
  return "grid";
}

export interface WallCell {
  top: number;
  left: number;
  width: number;
  height: number;
  artHeight: number;
  style: "cover" | "sleeve" | "shelf";
}

// All covers share the same aspect ratio. Vary the framing instead of
// stretching the artwork or cutting the title off to fill a shorter tile.
const frames = [
  "cover",
  "shelf",
  "sleeve",
  "cover",
  "sleeve",
  "cover",
  "shelf",
  "cover",
  "sleeve",
  "shelf",
  "cover",
] as const;
const ratios = { cover: 600 / 432, sleeve: 1.14, shelf: 0.94 };

export function positionCovers(count: number, width: number, em: number) {
  const gap = Math.min(width < 550 ? 12 : 20, Math.round(em * 1.125));
  const minimum = width < Math.min(300, em * 15) ? 1 : 2;
  const columns = Math.max(minimum, Math.min(5, Math.floor((width + gap) / (Math.min(em * 12, 240) + gap))));
  const cellWidth = (width - gap * (columns - 1)) / columns;
  const caption = Math.max(62, Math.ceil(em * 4.5));
  const ends = new Array<number>(columns).fill(0);
  const cells: WallCell[] = [];
  let tallest = 0;
  for (let i = 0; i < count; i++) {
    const top = Math.min(...ends);
    const column = ends.indexOf(top);
    const style = frames[i % frames.length];
    const artHeight = Math.round(ratios[style] * cellWidth);
    const height = artHeight + caption;
    cells.push({ style, left: column * (cellWidth + gap), top, width: cellWidth, height, artHeight });
    ends[column] += height + gap;
    tallest = Math.max(tallest, height);
  }
  return { cells, height: count ? Math.max(...ends) - gap : 0, tallest, columns };
}

// Shortest-column placement guarantees nondecreasing tops. Keep a screen
// above/below mounted so keyboard navigation and a fast flick stay seamless.
export function wallRange(cells: WallCell[], tallest: number, offset: number, viewport: number) {
  function lowerBound(y: number) {
    let lo = 0;
    let hi = cells.length;
    while (lo < hi) {
      const mid = Math.floor((lo + hi) / 2);
      if (cells[mid].top < y) lo = mid + 1;
      else hi = mid;
    }
    return lo;
  }
  return [lowerBound(offset - tallest - viewport), lowerBound(offset + viewport * 2)] as const;
}

export function uniqueBooks(books: Book[]) {
  const seen = new Set<string>();
  return books.filter(({ item_id }) => {
    if (seen.has(item_id)) return false;
    seen.add(item_id);
    return true;
  });
}

import { entryKey, type NamedList } from "./collections.ts";
import { matchesFavorite, type FavoriteAudio, type FavoriteOrder } from "./favoritePlayback.ts";
import type { BookDetail, CollectionEntry } from "./types";

export interface ListeningList {
  id: string;
  name: string;
  key: string;
  order?: FavoriteOrder;
}

// The player uses real album offsets. A run of individual tracks has chapter
// controls of its own. A whole book between two runs retains its own timeline.
export function listPlayback(list: NamedList, row: CollectionEntry, detail: BookDetail): ListeningList {
  if (row.item_id !== detail.item_id || row.preview?.playable === false || row.track_current === false)
    throw new Error("这项内容暂不可播放，请刷新书单");
  const key = entryKey(row);
  const sequence = { id: list.collection_id, name: list.name, key };
  if (!row.track && !row.source_track_id) return sequence;
  const at = list.items.findIndex((entry) => entryKey(entry) === key);
  let first = at;
  while (first > 0 && list.items[first - 1].track) first--;
  const entries: FavoriteAudio[] = [];
  const keys: string[] = [];
  for (let i = first; i >= 0 && i < list.items.length; i++) {
    const entry = list.items[i];
    if (!entry.track) break;
    if (!entry.media_version_id || entry.track_current === false || entry.preview?.playable === false) continue;
    keys.push(entryKey(entry));
    entries.push({ itemId: entry.item_id, album: entry.title, version: entry.media_version_id, track: entry.track });
  }
  const index = keys.indexOf(key);
  if (index < 0 || !matchesFavorite(entries[index], detail.timeline))
    throw new Error("单集版本已变化，请刷新书单");
  return { ...sequence, order: { entries, index, list: { id: list.collection_id, keys } } };
}

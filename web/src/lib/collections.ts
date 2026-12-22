import { randomUUID } from "./browser.ts";
import { ApiError } from "./api.ts";
import type { AccountRequestFn, Collection, CollectionEntry, Track } from "./types";

export type Collections = { items: Collection[] };
export type NamedList = Collection & { name: string };

// Older servers ignore named_only and include a reserved, unnamed entry.
export function isNamedList(row: Collection): row is NamedList {
  return !!row.name?.trim() && row.collection_id !== "00000000-0000-0000-0000-000000000000";
}

// The original track identifies an editable slot. The current track may
// have a new UUID after an album is extended and is used for playback only.
export function entryKey(row: CollectionEntry) {
  const track = row.source_track_id || row.track?.track_id;
  return track ? row.item_id + "/" + track : row.item_id;
}

export function currentKey(row: CollectionEntry) {
  return row.track ? row.item_id + "/" + row.track.track_id : row.item_id;
}

export function member(key: string) {
  const [item_id, track_id] = key.split("/");
  return track_id ? { item_id, track_id } : { item_id };
}

export function listSize(list: Collection) {
  const count = list.item_count ?? list.items.length;
  const tracks = list.track_count ?? list.items.filter((i) => i.track).length;
  return [count > tracks ? (count - tracks) + " 本" : "", tracks ? tracks + " 集" : ""]
    .filter(Boolean).join(" · ") || "0 本";
}

export function episodeSelection(tracks: Track[]) {
  if (!tracks.length) return "整本专辑";
  const ranges: string[] = [];
  for (let i = 0; i < tracks.length; i++) {
    const start = tracks[i].ordinal;
    while (tracks[i + 1]?.ordinal === tracks[i].ordinal + 1) i++;
    ranges.push(start === tracks[i].ordinal ? String(start) : start + "–" + tracks[i].ordinal);
  }
  return "第 " + ranges.join("、") + " 集";
}

export function matchesEpisode(track: Track, text: string) {
  const value = text.trim().toLowerCase();
  if (!value) return true;
  const range = /^(\d+)\s*[-~至–]\s*(\d+)$/.exec(value);
  if (range) return track.ordinal >= Number(range[1]) && track.ordinal <= Number(range[2]);
  if (/^\d+$/.test(value)) return track.ordinal === Number(value);
  return track.label?.toLowerCase().includes(value) || false;
}

export async function saveCollection(
  request: AccountRequestFn,
  source: NamedList,
  itemIds: string[],
  name = source.name,
) {
  // Omitted members are retained by the API, including hidden entries.
  // Editing a long list must not require posting every UUID twice.
  const prior = source.items.map(entryKey);
  let start = 0;
  while (start < prior.length && prior[start] === itemIds[start]) start++;
  let end = prior.length;
  let nextEnd = itemIds.length;
  // Extra replacements are appended by the server, so an insertion in
  // the middle must include the tail. Removals and swaps can omit it.
  if (itemIds.length <= prior.length) {
    while (end > start && nextEnd > start && prior[end - 1] === itemIds[nextEnd - 1]) {
      end--;
      nextEnd--;
    }
  }
  const base = prior.slice(start, end);
  const changed = itemIds.slice(start, nextEnd);
  const withTracks = source.track_count !== undefined || prior.some((id) => id.includes("/")) ||
    changed.some((id) => id.includes("/"));
  return request<{ revision: number }>(
    "/me/collections/" + source.collection_id,
    "PUT",
    {
      name,
      expected_revision: source.revision,
      ...(withTracks
        ? { base_entries: base.map(member), entries: changed.map(member) }
        : { base_item_ids: base, item_ids: changed }),
    },
    randomUUID(),
  );
}

export async function appendBooks(request: AccountRequestFn, listId: string, itemIds: string[]) {
  const remaining = new Set(itemIds);
  let added = 0;
  let batch = itemIds.some((id) => id.includes("/")) ? 384 : 1024;
  let retried = false;
  try {
    while (remaining.size) {
      const { items } = await request<Collections>("/me/collections?include_tracks=true&collection_id=" + listId);
      const list = items.find((row) => row.collection_id === listId);
      if (!list || !isNamedList(list)) throw new Error("书单已删除，请重新选择");
      for (const row of list.items) {
        remaining.delete(entryKey(row));
        remaining.delete(currentKey(row));
      }
      let revision = list.revision;
      while (remaining.size) {
        const chunk: string[] = [];
        for (const id of remaining) {
          chunk.push(id);
          if (chunk.length === batch) break;
        }
        try {
          const saved = await saveCollection(request, { ...list, items: [], revision }, chunk);
          for (const id of chunk) remaining.delete(id);
          added += chunk.length;
          retried = false;
          if (remaining.size) revision = saved.revision;
        } catch (error) {
          if (error instanceof ApiError && error.status === 413 && chunk.length > 1) {
            batch = Math.floor(chunk.length / 2);
            continue;
          }
          // Only an append can be safely rebased after a concurrent edit.
          if (retried || !(error instanceof ApiError && error.code === "REVISION_MISMATCH")) throw error;
          retried = true;
          break;
        }
      }
    }
  } catch (error) {
    if (added) throw new Error("已加入 " + added + " 项，其余内容未确认。重试会跳过已添加的内容。", { cause: error });
    throw error;
  }
  return added;
}

export async function appendBook(request: AccountRequestFn, listId: string, itemId: string) {
  return (await appendBooks(request, listId, [itemId])) > 0;
}

export function nextPlayable(items: Collection["items"], currentId?: string) {
  const index = currentId === undefined ? -1 : items.findIndex((row) => entryKey(row) === currentId);
  if (currentId !== undefined && index === -1) return;
  return items.slice(index + 1).find((row) => row.preview?.playable !== false && row.track_current !== false);
}

// Only album groups move. Within a group the media timeline is authoritative.
export function listGroups(rows: CollectionEntry[]) {
  const groups: CollectionEntry[][] = [];
  for (const row of rows) {
    const prior = groups.at(-1)?.[0];
    if (row.track && prior?.track && prior.item_id === row.item_id) groups.at(-1)!.push(row);
    else groups.push([row]);
  }
  return groups;
}

import { randomUUID } from "./browser.ts";
import { ApiError } from "./api.ts";
import type { AccountRequestFn, Collection } from "./types";

export type Collections = { items: Collection[] };

export async function saveCollection(
  request: AccountRequestFn,
  source: Collection,
  itemIds: string[],
  name = source.name,
) {
  // Omitted members are retained by the API, including hidden entries.
  // Editing a long queue must not require posting every UUID twice.
  const prior = source.items.map((i) => i.item_id);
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
  return request<{ revision: number }>(
    "/me/collections/" + source.collection_id,
    "PUT",
    {
      name,
      expected_revision: source.revision,
      base_item_ids: prior.slice(start, end),
      item_ids: itemIds.slice(start, nextEnd),
    },
    randomUUID(),
  );
}

export async function appendBooks(request: AccountRequestFn, listId: string, itemIds: string[]) {
  const remaining = new Set(itemIds);
  let added = 0;
  let batch = 1024;
  let retried = false;
  try {
    while (remaining.size) {
      const { items } = await request<Collections>("/me/collections?collection_id=" + listId);
      const list = items.find((row) => row.collection_id === listId);
      if (!list) throw new Error("书单已删除，请重新选择");
      for (const row of list.items) remaining.delete(row.item_id);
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
    if (added) throw new Error("已加入 " + added + " 本，其余书目未确认。可重试，已加入的书会自动跳过。", { cause: error });
    throw error;
  }
  return added;
}

export async function appendBook(request: AccountRequestFn, listId: string, itemId: string) {
  return (await appendBooks(request, listId, [itemId])) > 0;
}

export function nextPlayable(items: Collection["items"], currentId?: string) {
  const index = currentId === undefined ? -1 : items.findIndex((row) => row.item_id === currentId);
  if (currentId !== undefined && index === -1) return;
  return items.slice(index + 1).find((row) => row.preview?.playable !== false);
}

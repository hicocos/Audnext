import { ApiError } from "./api.ts";
import type { AccountRequestFn, Collection } from "./types";

export const listLimit = 20;
export const bookLimit = 100;
export type Collections = { items: Collection[] };

export async function saveCollection(
  request: AccountRequestFn,
  source: Collection,
  itemIds: string[],
  name = source.name,
) {
  // base_item_ids names only the entries the account could see. The service
  // preserves hidden entries, and can reject a concurrent change safely.
  return request<{ revision: number }>(
    "/me/collections/" + source.collection_id,
    "PUT",
    {
      name,
      expected_revision: source.revision,
      base_item_ids: source.items.map((i) => i.item_id),
      item_ids: itemIds,
    },
    crypto.randomUUID(),
  );
}

export async function appendBooks(request: AccountRequestFn, listId: string, itemIds: string[]) {
  for (let attempt = 0; ; attempt++) {
    const { items } = await request<Collections>("/me/collections");
    const list = items.find((row) => row.collection_id === listId);
    if (!list) throw new Error("书单已删除，请重新选择");
    const ids = list.items.map((i) => i.item_id);
    const additions = [...new Set(itemIds)].filter((id) => !ids.includes(id));
    if (!additions.length) return 0;
    if (ids.length + additions.length > bookLimit) throw new Error("每个书单或队列最多可放入 100 本书");
    try {
      await saveCollection(request, list, [...ids, ...additions]);
      return additions.length;
    } catch (error) {
      // Only a commutative append can be rebased automatically.
      if (attempt || !(error instanceof ApiError && error.code === "REVISION_MISMATCH")) throw error;
    }
  }
}

export async function appendBook(request: AccountRequestFn, listId: string, itemId: string) {
  return (await appendBooks(request, listId, [itemId])) > 0;
}

export function nextPlayable(items: Collection["items"], currentId?: string) {
  const index = currentId === undefined ? -1 : items.findIndex((row) => row.item_id === currentId);
  if (currentId !== undefined && index === -1) return;
  return items.slice(index + 1).find((row) => row.preview?.playable !== false);
}

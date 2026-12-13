import type { AccountRequestFn, Library, Page } from "./types";

/** A selector needs the complete set of libraries. Never publish a partial
 * permission list or follow a cursor cycle when an upstream page is stale. */
export async function collectLibraries<T extends { library_id: string }>(
  read: (cursor?: string) => Promise<Page<T>>,
) {
  const libraries = new Map<string, T>();
  const seen = new Set<string>();
  let cursor: string | undefined;
  for (;;) {
    const { items, next_cursor: next } = await read(cursor);
    if (!Array.isArray(items) || items.some((row) => !row?.library_id)) {
      throw new Error("书库列表格式异常，请刷新重试");
    }
    const before = libraries.size;
    for (const row of items) libraries.set(row.library_id, row);
    if (next == null) return [...libraries.values()];
    if (typeof next !== "string" || !next || seen.has(next) || libraries.size === before) {
      throw new Error("书库分页未更新，请刷新重试");
    }
    seen.add(next);
    cursor = next;
  }
}

export function readLibraries(
  request: AccountRequestFn,
  path: "/libraries" | "/admin/libraries",
  signal?: AbortSignal,
) {
  return collectLibraries((cursor) => {
    const params = new URLSearchParams({ limit: "100" });
    if (cursor) params.set("cursor", cursor);
    return request<Page<Library>>(path + "?" + params, "GET", undefined, undefined, signal);
  });
}

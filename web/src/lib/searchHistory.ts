import { identityScope } from "./api.ts";
import type { Identity } from "./types.ts";

export function historyScope(identity: Identity | null, library: string) {
  return "audnext:search:" + (identity ? identityScope(identity) : "guest") + ":" + library;
}

export function readQueries(key: string): string[] {
  try {
    const list: unknown = JSON.parse(sessionStorage.getItem(key) || "[]");
    if (!Array.isArray(list)) return [];
    const items = new Set<string>();
    for (const value of list) {
      if (typeof value !== "string") continue;
      const term = value.trim();
      if (term && term.length <= 128) items.add(term);
      if (items.size === 8) break;
    }
    return [...items];
  } catch {
    return [];
  }
}

// End every library's search history in this tab when its session ends.
export function clearSearchHistory(identity: Identity) {
  const prefix = historyScope(identity, "");
  try {
    for (let index = sessionStorage.length - 1; index >= 0; index--) {
      const key = sessionStorage.key(index);
      if (key?.startsWith(prefix)) sessionStorage.removeItem(key);
    }
  } catch {
    // Browsers in private mode can deny access even to the storage object.
  }
}

export function writeQueries(key: string, items: string[]) {
  try {
    if (items.length) sessionStorage.setItem(key, JSON.stringify(items));
    else sessionStorage.removeItem(key);
  } catch {
    // Search continues to work when the browser blocks storage.
  }
}

export function rememberQuery(key: string, term: string, previous = readQueries(key)) {
  const query = term.trim();
  if (!query || query.length > 128) return previous;
  const items = [query, ...previous.filter((value) => query !== value)].slice(0, 8);
  writeQueries(key, items);
  return items;
}

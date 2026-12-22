import { useCallback, useLayoutEffect, useRef, useState, type SetStateAction } from "react";
import type { Page } from "@/lib/types";
import { useApp } from "@/contexts/AppContext";
import { describeError, identityScope, shouldDiscardData } from "@/lib/api";

/** Feedback and audit lists use the last ID. Device lists supply an opaque next_cursor. */
export function useArrayPages<T>(
  path: string | null,
  field: keyof T,
  direction: "after" | "before" | "cursor" = "after",
) {
  const { accountRequest, identity } = useApp();
  const key = identity && path ? JSON.stringify([identityScope(identity), field, direction, path]) : "";
  const [loadedKey, setLoadedKey] = useState("");
  const active = useRef("");
  const controller = useRef<AbortController | null>(null);
  const anchors = useRef(new Set<string>());
  const writes = useRef<SetStateAction<T[]>[]>([]);
  const [rows, replaceRows] = useState<T[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [nextCursor, setNextCursor] = useState<string>();
  const loadedPages = useRef(0);

  // A stale read must not undo a confirmed edit, read marker or deletion.
  const setRows = useCallback(
    (change: SetStateAction<T[]>) => {
      if (!key || key !== active.current) return;
      if (controller.current) writes.current.push(change);
      replaceRows(change);
    },
    [key],
  );

  const load = useCallback(
    async (cursor?: string) => {
      if (active.current !== key) return;
      controller.current?.abort();
      setError("");
      if (!key || !path) {
        setLoading(false);
        return;
      }
      const request = new AbortController();
      controller.current = request;
      const changes: SetStateAction<T[]>[] = [];
      writes.current = changes;
      setLoading(true);
      try {
        // Replace the entire loaded range in one commit, preserving deep scroll anchors.
        const seen = new Set(cursor ? anchors.current : []);
        const depth = cursor ? 1 : Math.max(1, loadedPages.current);
        const batch: T[] = [];
        let after = cursor;
        let count = 0;
        for (let page = 0; page < depth; page++) {
          const url = after
            ? path + (path.includes("?") ? "&" : "?") + direction + "=" + encodeURIComponent(after)
            : path;
          const response = await accountRequest<T[] | Page<T>>(
            url,
            "GET",
            undefined,
            undefined,
            request.signal,
          );
          if (request.signal.aborted) return;
          const result = Array.isArray(response) ? response : response?.items;
          const expectsArray = direction !== "cursor";
          if (
            Array.isArray(response) !== expectsArray ||
            !Array.isArray(result) ||
            result.some((row) => row?.[field] == null)
          ) {
            throw new Error("列表格式异常，请刷新后重试");
          }
          const last = Array.isArray(response)
            ? result.length === 50
              ? String(result.at(-1)![field])
              : undefined
            : response.next_cursor || undefined;
          if (last !== undefined && (typeof last !== "string" || last === after || seen.has(last))) {
            setNextCursor(undefined);
            throw new Error("分页未更新，请刷新列表后重试");
          }
          if (last !== undefined) seen.add(last);
          batch.push(...result);
          count++;
          after = last;
          if (!after) break;
        }
        anchors.current = seen;
        replaceRows((prev) => {
          const unique = new Map((cursor ? prev : []).map((row) => [row[field], row]));
          for (const row of batch) unique.set(row[field], row);
          // Appending to prev already incorporates writes to existing rows.
          const merged = [...unique.values()];
          return cursor
            ? merged
            : changes.reduce<T[]>(
                (rows, change) => (typeof change === "function" ? change(rows) : change),
                merged,
              );
        });
        loadedPages.current = cursor ? loadedPages.current + count : count;
        setNextCursor(after);
      } catch (e) {
        if (request.signal.aborted) return;
        if (shouldDiscardData(e)) {
          anchors.current.clear();
          replaceRows([]);
          loadedPages.current = 0;
          setNextCursor(undefined);
        }
        setError(describeError(e));
      } finally {
        if (!request.signal.aborted) {
          controller.current = null;
          writes.current = [];
          setLoading(false);
        }
      }
    },
    [path, key, field, direction, accountRequest],
  );
  useLayoutEffect(() => {
    if (active.current !== key) {
      active.current = key;
      anchors.current.clear();
      setLoadedKey(key);
      replaceRows([]);
      loadedPages.current = 0;
      setNextCursor(undefined);
    }
    void load();
    return () => controller.current?.abort();
  }, [load, key]);
  const next = () => {
    if (!loading && nextCursor) void load(nextCursor);
  };
  const reload = useCallback(() => load(), [load]);
  if (loadedKey !== key)
    return { rows: [] as T[], setRows, loading: !!key, error: "", more: false, next: () => {}, reload };
  return { rows, setRows, loading, error, more: !!nextCursor, next, reload };
}

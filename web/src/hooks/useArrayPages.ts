import { useCallback, useEffect, useRef, useState } from "react";
import { useApp } from "@/contexts/AppContext";
import { describeError, identityScope, shouldDiscardData } from "@/lib/api";

/** Feedback, accounts and audit lists use the final row's ID as the cursor
 * and return a bare JSON array, unlike the library's Page<T> endpoints. */
export function useArrayPages<T>(
  path: string | null,
  field: keyof T,
  direction: "after" | "before" = "after",
) {
  const { accountRequest, identity } = useApp();
  const key = identity && path ? identityScope(identity) + ":" + direction + ":" + path : "";
  const [loadedKey, setLoadedKey] = useState("");
  const controller = useRef<AbortController | null>(null);
  const anchors = useRef(new Set<string>());
  const [rows, setRows] = useState<T[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [more, setMore] = useState(false);
  const load = useCallback(
    async (cursor?: string) => {
      controller.current?.abort();
      if (!key || !path) {
        setLoading(false);
        setError("");
        return;
      }
      const request = new AbortController();
      controller.current = request;
      setLoading(true);
      setError("");
      try {
        const url = cursor
          ? path + (path.includes("?") ? "&" : "?") + direction + "=" + encodeURIComponent(cursor)
          : path;
        const result = await accountRequest<T[]>(url, "GET", undefined, undefined, request.signal);
        if (request.signal.aborted) return;
        // A proxy or an older server can return a successful response with a
        // different envelope. Keep the error in this list, preserving any
        // existing rows and the user's position instead of breaking the page.
        if (!Array.isArray(result) || result.some((row) => row?.[field] == null)) {
          throw new Error("列表格式异常，请刷新后重试");
        }
        const last = result.length ? String(result.at(-1)![field]) : undefined;
        if (cursor && last !== undefined && (last === cursor || anchors.current.has(last))) {
          setMore(false);
          throw new Error("分页未更新，请刷新列表后重试");
        }
        if (!cursor) anchors.current.clear();
        if (last !== undefined) anchors.current.add(last);
        setRows((prev) => {
          const unique = new Map((cursor ? prev : []).map((row) => [row[field], row]));
          for (const row of result) unique.set(row[field], row);
          return [...unique.values()];
        });
        setMore(result.length === 50);
      } catch (e) {
        if (request.signal.aborted) return;
        if (shouldDiscardData(e)) {
          anchors.current.clear();
          setRows([]);
          setMore(false);
        }
        setError(describeError(e));
      } finally {
        if (!request.signal.aborted) setLoading(false);
      }
    },
    [path, key, field, direction, accountRequest],
  );
  useEffect(() => {
    anchors.current.clear();
    setLoadedKey(key);
    setRows([]);
    setMore(false);
    void load();
    return () => controller.current?.abort();
  }, [load, key]);
  const next = () => {
    const row = rows.at(-1);
    if (!loading && more && row) void load(String(row[field]));
  };
  // Hide old controls immediately when the filter, list direction or account changes.
  if (loadedKey !== key)
    return {
      rows: [] as T[],
      setRows,
      loading: !!key,
      error: "",
      more: false,
      next: () => {},
      reload: () => load(),
    };
  return { rows, setRows, loading, error, more, next, reload: () => load() };
}

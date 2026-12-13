import { useCallback, useLayoutEffect, useRef, useState } from "react";
import { useApp } from "@/contexts/AppContext";
import { describeError, identityScope, shouldDiscardData } from "@/lib/api";

interface Result<T> {
  key: string;
  revision: number;
  data?: T;
  error?: string;
}

/** A response belongs to exactly one account, device and request path.
 * Retain the current page on refresh, but never on scope changes. */
export function useAccountData<T>(path?: string | null, options?: { keepQueryPlaceholder?: boolean }) {
  const { identity, accountRequest } = useApp();
  const key = identity && path ? identityScope(identity) + path : "";
  const [revision, setRevision] = useState(0);
  const [result, setResult] = useState<Result<T>>();
  const pending = useRef<{ key: string; changes: ((data: T) => T)[] }>(undefined);
  const reload = useCallback(() => setRevision((r) => r + 1), []);
  // Reflect a confirmed write in this mounted query only. A response for a
  // different account, library or filter must not inherit the change.
  const update = useCallback(
    (change: (data: T) => T) => {
      // The GET may already contain an older snapshot. Carry only writes
      // confirmed during this read, then trust the next refresh normally.
      if (pending.current?.key === key) pending.current.changes.push(change);
      setResult((previous) => {
        if (previous?.key !== key || previous.data === undefined) return previous;
        const data = change(previous.data);
        return data === previous.data ? previous : { ...previous, data };
      });
    },
    [key],
  );
  // Restarting an invalid cursor must discard its old first page as well.
  const restart = useCallback(() => {
    setResult(undefined);
    reload();
  }, [reload]);

  // Start the non-blocking GET before layout queues the next set of CJK
  // font subsets. A congested connection otherwise delays the play action.
  useLayoutEffect(() => {
    if (!key || !path) {
      setResult(undefined);
      return;
    }
    const controller = new AbortController();
    const { signal } = controller;
    const changes: ((data: T) => T)[] = [];
    pending.current = { key, changes };
    void accountRequest<T>(path, "GET", undefined, undefined, signal).then(
      (data) => {
        if (signal.aborted) return;
        pending.current = undefined;
        setResult({ key, revision, data: changes.reduce((value, change) => change(value), data) });
      },
      (error) => {
        if (signal.aborted) return;
        pending.current = undefined;
        // Never keep a formerly visible book on screen after access is revoked.
        const denied = shouldDiscardData(error);
        setResult((prev) => ({
          key,
          revision,
          data: !denied && prev?.key === key ? prev.data : undefined,
          error: describeError(error),
        }));
      },
    );
    return () => {
      pending.current = undefined;
      controller.abort();
    };
  }, [accountRequest, key, path, revision]);

  const current = result?.key === key ? result : undefined;
  // Only for inert placeholders while switching filters on the same endpoint.
  // Never reuse a previous identity's data, or return it as a new query result.
  const placeholder =
    options?.keepQueryPlaceholder && !current && key && result?.key.split("?")[0] === key.split("?")[0]
      ? result.data
      : undefined;
  return {
    data: current?.data,
    placeholder,
    loading: !!key && current?.revision !== revision,
    error: current?.revision === revision ? current?.error : undefined,
    reload,
    restart,
    update,
  };
}

export function useLibraryScope() {
  const { activeLibrary, librariesLoaded, libraries, libraryError } = useApp();
  const allowed =
    librariesLoaded &&
    !libraryError &&
    libraries.length > 0 &&
    (activeLibrary === "all" || libraries.some((l) => l.library_id === activeLibrary));
  const params = new URLSearchParams();
  if (activeLibrary !== "all") params.set("library_id", activeLibrary);
  return { allowed, activeLibrary, params };
}

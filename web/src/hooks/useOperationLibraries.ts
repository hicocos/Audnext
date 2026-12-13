import { useEffect, useState } from "react";
import { useApp } from "@/contexts/AppContext";
import { adminLibraries, operationLibraries } from "@/lib/admin";
import { describeError, shouldDiscardData } from "@/lib/api";
import type { AccountRequestFn } from "@/lib/types";

function useLibraryList<T>(load: (request: AccountRequestFn, signal?: AbortSignal) => Promise<T[]>) {
  const { accountRequest } = useApp();
  const [libraries, setLibraries] = useState<T[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [revision, retry] = useState(0);
  useEffect(() => {
    const controller = new AbortController();
    const { signal } = controller;
    setLoading(true);
    setError("");
    void load(accountRequest, signal)
      .then(
        (result) => {
          if (!signal.aborted) setLibraries(result);
        },
        (e) => {
          if (signal.aborted) return;
          if (shouldDiscardData(e)) setLibraries([]);
          setError(describeError(e));
        },
      )
      .finally(() => {
        if (!signal.aborted) setLoading(false);
      });
    return () => controller.abort();
  }, [accountRequest, revision, load]);
  return { libraries, setLibraries, loading, error, reload: () => retry((previous) => previous + 1) };
}

export function useOperationLibraries() {
  return useLibraryList(operationLibraries);
}

export function useAdminLibraries() {
  return useLibraryList(adminLibraries);
}

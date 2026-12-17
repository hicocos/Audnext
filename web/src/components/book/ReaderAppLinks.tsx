import { lazy, Suspense, type ReactNode } from "react";
import { ErrorBoundary } from "@/components/ErrorBoundary";
import type { MediaNotice } from "@/lib/types";

const AppLinks = lazy(() => import("./AppLinks").then((module) => ({ default: module.AppLinks })));

interface Props {
  notice: MediaNotice;
  itemId?: string;
  primaryOnly?: boolean;
  fallback?: ReactNode;
}

// A missing optional chunk should leave the reader's book and progress visible.
export function ReaderAppLinks({ fallback, ...props }: Props) {
  const unavailable = (
    <p role="status" className="text-sm text-[var(--ink-secondary)]">
      App 入口加载失败。
      <button type="button" className="text-link" onClick={() => location.reload()}>
        重新加载
      </button>
    </p>
  );
  return (
    <ErrorBoundary fallback={fallback ?? unavailable}>
      <Suspense fallback={fallback ?? null}>
        <AppLinks {...props} />
      </Suspense>
    </ErrorBoundary>
  );
}

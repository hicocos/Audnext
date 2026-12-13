import { Suspense, useEffect, type ReactNode } from "react";
import { Outlet, useLocation } from "react-router";
import { useApp } from "@/contexts/AppContext";
import { siteTitle } from "@/components/Brand";
import { LoadError } from "@/components/ReaderState";
import { ErrorBoundary } from "@/components/ErrorBoundary";

// A stale or unreachable page chunk should leave the player and navigation
// usable. React.lazy remembers failed imports, so retry with the new entry.
export function PageBoundary({ children }: { children: ReactNode }) {
  const failure = (
    <LoadError
      message="页面加载失败。你可以切换到其他页面，或检查网络后重新加载。"
      retry={() => window.location.reload()}
    />
  );
  return <ErrorBoundary fallback={failure}>{children}</ErrorBoundary>;
}

export function PageOutlet() {
  const { pathname } = useLocation();
  const { site } = useApp();
  useEffect(() => {
    const main = document.querySelector("main");
    if (!main) return;
    let heading: HTMLHeadingElement | null;
    const update = (records?: MutationRecord[]) => {
      if (heading?.isConnected && !records?.some((r) => heading?.contains(r.target))) return;
      heading = main.querySelector("h1");
      const title = [heading?.textContent?.trim(), siteTitle(site?.name)].filter(Boolean).join(" · ");
      if (title !== document.title) document.title = title;
    };
    update();
    const observer = new MutationObserver(update);
    observer.observe(main, { childList: true, subtree: true, characterData: true });
    return () => observer.disconnect();
  }, [pathname, site?.name]);

  return (
    <PageBoundary key={pathname}>
      <Suspense fallback={<PageLoading />}>
        <Outlet />
      </Suspense>
    </PageBoundary>
  );
}

export function PageLoading() {
  return (
    <div className="animate-pulse space-y-4" role="status">
      <span className="sr-only">正在加载页面…</span>
      <div className="h-9 w-36 rounded-lg bg-[var(--glass-bg-subtle)]" />
      <div className="h-56 rounded-2xl bg-[var(--glass-bg-subtle)]" />
    </div>
  );
}

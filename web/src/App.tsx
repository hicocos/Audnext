import { lazy, Suspense, useEffect, type ReactNode } from "react";
import { RefreshCw } from "lucide-react";
import { ToastProvider } from "@/contexts/ToastContext";
import { AppProvider, useApp } from "@/contexts/AppContext";
import { GlassButton } from "@/components/glass/GlassButton";
import { GlassEnvironment } from "@/components/glass/GlassEnvironment";
import { BrandMark } from "@/components/Brand";
import { ErrorBoundary } from "@/components/ErrorBoundary";
import { AuthPage } from "@/pages/AuthPage";
import { loadModuleOnce } from "@/lib/assets";
import { identityScope } from "@/lib/api";

const loadSignedIn = loadModuleOnce(() => import("./SignedInApp"));
const SignedInApp = lazy(loadSignedIn);

function Loading() {
  return (
    <div role="status" className="app-opening">
      <span>正在打开书库…</span>
    </div>
  );
}

function Recovery({ message, children }: { message: string; children?: ReactNode }) {
  return (
    <main className="mx-auto flex min-h-[100dvh] max-w-md flex-col items-center justify-center gap-5 px-5 text-center">
      <BrandMark className="w-11 text-[var(--accent)]" />
      <p role="alert" className="text-sm leading-relaxed text-[var(--ink-secondary)]">
        {message}
      </p>
      <div className="flex flex-wrap justify-center gap-2">
        {children ?? (
          <GlassButton variant="tinted" onClick={() => window.location.reload()}>
            <RefreshCw size={16} />
            重新加载
          </GlassButton>
        )}
      </div>
    </main>
  );
}

function AppRoutes() {
  const {
    authReady,
    site,
    sitePending,
    identity,
    sessionError,
    retrySession,
    showLogin,
    profile,
    profileError,
    refreshProfile,
    logout,
  } = useApp();
  // Overlap the signed-in bundle with /me and /libraries. A saved device ID
  // alone is not a session and must not trigger the download on the login page.
  useEffect(() => {
    if (identity && !profile) void loadSignedIn().catch(() => undefined);
  }, [identity, profile]);
  if (identity && !profile && profileError) {
    return (
      <Recovery message={`无法加载账号信息。${profileError}`}>
        <GlassButton variant="tinted" onClick={() => void refreshProfile().catch(() => undefined)}>
          重新加载
        </GlassButton>
        <GlassButton onClick={() => void logout()}>退出登录</GlassButton>
      </Recovery>
    );
  }
  if (!authReady || (identity && !profile) || (!identity && !site && sitePending)) return <Loading />;
  if (!identity && sessionError) {
    return (
      <Recovery message={`暂时无法确认登录状态。${sessionError}`}>
        <GlassButton variant="tinted" onClick={retrySession}>
          <RefreshCw size={16} />
          重新连接
        </GlassButton>
        <GlassButton onClick={showLogin}>前往登录</GlassButton>
      </Recovery>
    );
  }
  return (
    <>
      <GlassEnvironment signedIn={!!identity} />
      {identity ? (
        <Suspense fallback={<Loading />}>
          <SignedInApp key={identityScope(identity)} />
        </Suspense>
      ) : (
        <AuthPage />
      )}
    </>
  );
}

function browserIssue() {
  if (!window.crypto?.getRandomValues || !window.HTMLDialogElement || (!navigator.locks && !window.indexedDB))
    return "浏览器缺少账号和进度同步所需的功能，请使用较新版本的浏览器。";
  try {
    localStorage.getItem("audnext:theme");
  } catch {
    return "浏览器阻止了本地存储。请允许本站使用 Cookie 与网站数据后重试。";
  }
  return null;
}

export function App() {
  const issue = browserIssue();
  if (issue) return <Recovery message={issue} />;
  return (
    <ErrorBoundary fallback={<Recovery message="页面载入失败。请检查网络连接，重新加载以获取最新版本。" />}>
      <ToastProvider>
        <AppProvider>
          <AppRoutes />
        </AppProvider>
      </ToastProvider>
    </ErrorBoundary>
  );
}
